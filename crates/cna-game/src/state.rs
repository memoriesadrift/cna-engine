//! The game state: everything that changes during a game, and `apply`,
//! the only way it changes. An order is validated in full before anything
//! moves; a rejected order leaves the state as it was and never enters
//! the log.

use crate::clock::Clock;
use crate::combat::{CombatSegment, RetreatReason, SealedStep};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::order::{LoggedOrder, Order};
use crate::piece::{Piece, PieceId};
use crate::rng::GameRng;
use crate::setup;
use crate::training::untrain;
use crate::victory::VictoryReport;
use anyhow::Result;
use cna_data::map::HexId;
use cna_data::scenario::{Side, Status};
use cna_rules::ruleset::Ruleset;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The OpStage's weather (29.6): the result and, for a storm, the sheets
/// it covers (29.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Weather {
    Normal,
    Hot,
    Sandstorm { sheets: Vec<char> },
    Rainstorm { sheets: Vec<char> },
}

/// A decision one player owes before anything else may happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pending {
    /// This side has pieces with a free placement to make (59.2).
    SetUp { side: Side },
    /// This side has arriving units to place in their arrival's area
    /// before play goes on (20.1x).
    PlaceArrivals { side: Side },
    /// The non-phasing side must say which of these hexes exert a ZOC
    /// (10.16); `at_start` when asked as a movement segment opens, so
    /// contact is fixed once it answers (R-003).
    DeclareZoc {
        side: Side,
        hexes: Vec<HexId>,
        at_start: bool,
    },
    /// The non-phasing side may react with these units (8.5x).
    Reaction { side: Side, eligible: Vec<PieceId> },
    /// A combat step both players answer in secret (11.0): the sides
    /// still to answer, in order; nothing is revealed until the last.
    Sealed {
        step: SealedStep,
        waiting: Vec<Side>,
    },
    /// Combat step 3: the non-phasing side may retreat before assault
    /// (13.x) until it passes.
    RetreatBeforeAssault { side: Side },
    /// The Logistics Game: the Axis plans the cargo of the Game-Turn's
    /// convoys (56.2), or passes and ships nothing.
    ConvoyPlan { side: Side },
    /// The captor may move prisoners it has just taken (28.12).
    ShiftPrisoners { side: Side, hex: HexId, points: u32 },
    /// A step of the Land Support Air Phase (33.0, `air_game`): the sides
    /// still to answer, in order.
    Air {
        step: crate::air::AirStep,
        waiting: Vec<Side>,
    },
    /// A stack must retreat `hexes` hexes from `from` (15.82, 10.36),
    /// or stand and pay where the ruleset lets it (R-012).
    ForcedRetreat {
        side: Side,
        pieces: Vec<PieceId>,
        hexes: u32,
        from: Vec<HexId>,
        reason: RetreatReason,
        /// The raw points the 10 % per hex short is taken of (15.82).
        #[serde(default)]
        raw: u32,
        /// An overrun result: the loss rounds up, not down (15.83).
        #[serde(default)]
        overrun: bool,
    },
}

impl Pending {
    pub fn side(&self) -> Side {
        match self {
            Pending::SetUp { side }
            | Pending::PlaceArrivals { side }
            | Pending::DeclareZoc { side, .. }
            | Pending::Reaction { side, .. }
            | Pending::RetreatBeforeAssault { side }
            | Pending::ConvoyPlan { side }
            | Pending::ShiftPrisoners { side, .. }
            | Pending::ForcedRetreat { side, .. } => *side,
            Pending::Sealed { waiting, .. } | Pending::Air { waiting, .. } => waiting[0],
        }
    }
}

/// Rules modules a game opts into. Off, a game plays as it did before
/// the module existed, so older logs and saves replay unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modules {
    /// Supply units carry loads and motorisation points exist (§32, 60.92).
    #[serde(default)]
    pub abstract_supply: bool,
    /// Vehicles collect breakdown points as they move (§21).
    #[serde(default)]
    pub breakdown: bool,
    /// Engineers build in phase C (§24).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub construction: bool,
    /// The Commonwealth fleet: ships arrive and phase E opens (§30).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fleet: bool,
    /// Phase L opens for patrols (§16).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub patrols: bool,
    /// Surrendered guns and tanks become the captor's replacement points
    /// (28.3, R-152).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub captured_equipment: bool,
    /// Tanks destroyed in combat leave destroyed-tank markers, which a
    /// battalion may capture and a repair facility may repair (14.5x,
    /// 22.4x).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destroyed_tanks: bool,
    /// Phase K opens for broken-down vehicles that may be towed toward a
    /// repair facility, not only for repair rolls (21.6x).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub towing: bool,
    /// The Commonwealth railway runs from the scenario's railhead
    /// (`construction.railroad_ends`, 59.12), not always Mersa Matruh.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rail_ends: bool,
    /// The scenario's set-up fortifications are placed (59.12).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_up_works: bool,
    /// Group One's Axis convoys for Game-Turns 1 and 2 are planned
    /// before play, the first unbombed (60.37, R-097).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pre_play_convoys: bool,
    /// Commonwealth withdrawals leave from Cairo or Alexandria, or are
    /// eliminated, at the end of their OpStage (20.8x, R-154–R-157).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdrawals: bool,
    /// The scenario's tanks that start broken down are placed, held from
    /// repair until their printed OpStage (61.38, 62.32, 63.42).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub broken_down_starts: bool,
    /// Units in the scenario's release cities at the start leave them
    /// only as its release schedule allows (61.38, R-159).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub release_schedule: bool,
    /// The tanks a scenario's `all_tanks` row names start broken down
    /// with their units, which repair returns them to (61.38).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tanks_with_units: bool,
    /// The set-up works a player places (a fortification row with a
    /// `side`, the minefield sets): its set-up waits for them (59.12,
    /// 61.6, 63.76–63.77).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub placed_works: bool,
    /// The campaign games' victory (64.71–64.73): the automatic wins and
    /// occupation's end-of-game supply test, under §32's supply units.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub campaign_victory: bool,
    /// The scenario's roads and railroads built at set-up are finished
    /// (`construction.road_hexsides_built`, `railroad_hexsides_built`),
    /// and the railway is cut where it starts destroyed
    /// (`railroad_destroyed`; 61.6, 62.5, 63.72).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub roads_built: bool,
    /// The scenario's unattached motorisation points (61.72) are placed
    /// by their owner at set-up among the hexes R-160 lists, under §32.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattached_motorisation: bool,
    /// A combat unit with no TOE points left (its tanks broken down
    /// with it, 61.38) is a non-combat unit until it absorbs one: no
    /// ZOC, no holding off, no entering an unoccupied enemy ZOC, and
    /// captured alone in one (R-164).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub zero_toe: bool,
    /// A non-combat unit alone in an enemy ZOC is captured at the
    /// moments R-138 gives Rommel (an enemy combat unit's arrival, a
    /// reaction declined or made, the end of retreat before assault),
    /// not only when the enemy's movement segment opens (10.29).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub capture_on_move: bool,
    /// Assignment changes (19.2x): an eliminated parent's survivors
    /// become independent; in phase C an independent unit attached to
    /// a parent with a free Formation Organisation Chart slot may be
    /// assigned to it, and the Commonwealth may swap battalions between
    /// brigades.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reassignment: bool,
    /// The Commonwealth armour's chart limits tighten in play (19.2x):
    /// at turns 19, 71 and 92 the units a parent's new row excludes
    /// become independent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub armour_limits: bool,
    /// A hex fired on with anti-armour that turns out to hold no armour
    /// frees up to half (rounded down) of the points aimed at it for a
    /// close assault on it this segment (14.23).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_armour_release: bool,
    /// Historical shifts of parent (19.24, R-176): in phase C a unit
    /// whose O/A notes date a change of parent this month may make it,
    /// within 19.21; a shift not made in its month is never made. Needs
    /// `reassignment` on too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parent_shifts: bool,
    /// Halftracks (14.48, E-004, R-177): a `halftrack` row's unit is
    /// infantry class, armoured only while wholly carried by motorisation
    /// points; alone under anti-armour fire its protection doubles, at
    /// most two of its points are lost to that fire a segment, and each
    /// takes a motorisation point with it. Units ride motorisation
    /// points only with `abstract_supply` on (§32), so without it a
    /// halftrack is never armoured.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub halftracks: bool,
    /// The chariot raid (30.4x): once in a campaign game, from July 1941,
    /// the Axis secretly plans a raid on Alexandria in phase C, which
    /// strikes the ships in harbour as phase E closes seven OpStages
    /// later. Needs `fleet` on too, and a phase C to plan in, which
    /// opens only with `abstract_supply` or `construction` on (or
    /// replacements waiting): phase C is not opened for the raid alone,
    /// as that would tell the Commonwealth whether one is still to come.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chariot_raid: bool,
    /// Dummy tank formations (16.4, R-178): each player notes up to
    /// three, one a hex and none in an Italian formation, in phase C's
    /// construction segment, at no cost under §32; secret until a close
    /// assault or anti-armour fire shows one up.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dummy_tanks: bool,
    /// Barrage of fortifications and, in the Logistics Game, of supply
    /// dumps (12.5, 30.12), and coastal guns against ships (30.35).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bombardment: bool,
    /// A retreat of *n* hexes moves at least *n* as well as ending *n*
    /// from the enemy, each hex not retreated costing 10 % (15.82).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_retreat: bool,
    /// Motorisation points carried in the off-map boxes count toward the
    /// month's losses (32.57).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub boxed_motorisation: bool,
    /// Machine-gun and heavy-weapons units (`infantry_type`, R-179) count
    /// toward a parent's Maximum Attachment Chart total but not against
    /// its infantry limit (19.5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub infantry_types: bool,
    /// A substitute stands in only while the unit it replaces is missing
    /// (R-180): once that unit is in play and assigned to the parent, the
    /// substitute counts against the parent's 19.5 row, and what no
    /// longer fits is detached, free, as the owner's next phase C opens.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub substitute_arrival: bool,
    /// A scenario's own arrivals (R-181): units it names in
    /// `sides.<side>.arrivals` land at its OpStage and place, with
    /// motorisation points for their trucks, instead of by the schedule.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scenario_arrivals: bool,
    /// A return printed "Tpt: See ..." brings back the motorisation
    /// points that left on the withdrawals it names (R-157).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub returning_transport: bool,
    /// Under the Logistics Game, a withdrawal takes truck points worth
    /// the row's `truck_value` out of Cairo and Alexandria, and a return
    /// printed "Tpt: See ..." brings the same trucks back (R-157).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdrawal_trucks: bool,
    /// A return leaves out what its row prints as "Less" or "HQ" (4.43),
    /// and a row naming a replacement counter means the counter it
    /// replaces where that one is still the counter in play.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub schedule_exceptions: bool,
    /// The Commonwealth may withdraw units voluntarily in the campaign
    /// games, for withdrawal points (20.9, 64.75, R-109).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voluntary_withdrawals: bool,
    /// A unit's standing loss order (`Order::SetLossOrder`) also picks
    /// the points that absorb damage by rating: anti-armour damage
    /// (14.4x), close assault and retreat losses (15.83) and gun
    /// vulnerability (15.84).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absorb_by_loss_order: bool,
    /// Captured broken-down vehicles: taken from a next hex only by a
    /// unit that could step into it (21.51), and once repaired the
    /// captor's captured-equipment points of their class (R-152), not
    /// points of a model none of its units has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub captured_wrecks: bool,
    /// Blind barrage (12.22–12.24, R-182): a barrage names an enemy
    /// unit only once patrol or close assault has identified it;
    /// otherwise it fires at a class and a number the owner's side
    /// assigned for the step (`blind:<hex>:<class>:<n>`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blind_barrage: bool,
    /// Set-up stacking (R-189): a placement counts the formations it
    /// completes (9.2x), a group set up in a place of several hexes
    /// (Cairo) is spread over them, and a hex the set-up still leaves
    /// over its ceiling may lose stacking points but never regain them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup_stacking: bool,
    /// The land-combat cases the engine got wrong or left out:
    /// ammunition budgeted hex by hex as forces are assigned (32.21);
    /// the Surrender column, the ±3 cap and averaged largest units
    /// (17.23, 17.25, 17.26, 6.27); major cities and one-hex retreats
    /// (15.82); following into a vacated hex (10.24); parenthesised
    /// ratings (15.18), terrain-barred assaults (15.34) and recce
    /// probes (15.95).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub land_combat: bool,
    /// A step into an enemy ZOC pays its terrain and hexside (8.31): the
    /// ZOC itself adds nothing (10.22). Off, such a step costs no CP.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub zoc_terrain_cost: bool,
    /// Land-game cases the engine got wrong or left out after
    /// `land_combat`: arrivals at Tunis and Tripoli move at once (8.86, as
    /// corrected in 2021); no reorganisation points for a unit that rode
    /// the railway (8.73); an HQ with no strength caught in a ZOC is a
    /// Prisoner Point (3.36); unmotorised 0+ CPA units take no stacking
    /// points (9.16c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub land_gaps: bool,
    /// Commonwealth morale training (17.3): units whose sheet prints an
    /// untrained rating start at it, and train up to their assigned
    /// rating in Cairo, Helwan or Alexandria.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub training: bool,
    /// A player may surrender a hex's units to an adjacent enemy (17.5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voluntary_surrender: bool,
    /// Replacement points planned from the Axis pool and the
    /// Commonwealth production tables (20.6, 20.7), and 64.74.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub production: bool,
    /// The Tank Delivery Squadrons, the German repair squad and separate
    /// repair rolls by nation (22.6, 22.7, 22.14).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tank_delivery: bool,
    /// Roads, railway, pipeline, air and repair facilities built in play
    /// and paid for in a logistics game, and barrage of roads and
    /// railways (24.5–24.8, 36.x, 52.24, 12.53).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub works_in_play: bool,
    /// No more than five unattached companies or batteries of no
    /// stacking value in a hex outside a major city (9.25).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub small_units: bool,
    /// The Logistics Game (48.0): supply points held by units, trucks and
    /// dumps in place of §32's supply units. Never with
    /// `abstract_supply`, and not in [`Modules::ALL`]: it is unfinished.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub logistics_game: bool,
    /// The captor's three-hex shift, 40 prisoners to a hex and escapees
    /// walking home (28.12, 28.14, 28.24).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prisoner_rules: bool,
    /// Layforce and the SAS, naval transport, supply units by sea and the
    /// other second-round land rules (`land2`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub land_rules_2: bool,
    /// Malta's fields counted in planes, not squadrons (44.14).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub air_extras: bool,
    /// The later Air Game rules: bombing Tripoli and Tunisia (41.8), air
    /// transport of supplies and airdrops (42.3, 42.4), night scrambles
    /// (40.9x), Malta's guns and fields (44.15, 44.18) and what goes
    /// with them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub air_rules_2: bool,
    /// Infantry and 0+ guns carried in their first-line trucks (8.92,
    /// 54.2); of no effect without the Logistics Game.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truck_infantry: bool,
    /// The Air Game (§33–47) with abstract logistics: aircraft,
    /// squadrons and air facilities; unfinished, so not in `ALL`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub air_game: bool,
}

impl Modules {
    /// Every module on: what a new game of the app plays.
    pub const ALL: Modules = Modules {
        abstract_supply: true,
        breakdown: true,
        construction: true,
        fleet: true,
        patrols: true,
        captured_equipment: true,
        destroyed_tanks: true,
        towing: true,
        rail_ends: true,
        set_up_works: true,
        pre_play_convoys: true,
        withdrawals: true,
        broken_down_starts: true,
        release_schedule: true,
        tanks_with_units: true,
        placed_works: true,
        campaign_victory: true,
        roads_built: true,
        unattached_motorisation: true,
        zero_toe: true,
        capture_on_move: true,
        reassignment: true,
        armour_limits: true,
        no_armour_release: true,
        parent_shifts: true,
        halftracks: true,
        chariot_raid: true,
        dummy_tanks: true,
        bombardment: true,
        full_retreat: true,
        boxed_motorisation: true,
        infantry_types: true,
        substitute_arrival: true,
        scenario_arrivals: true,
        returning_transport: true,
        withdrawal_trucks: true,
        schedule_exceptions: true,
        voluntary_withdrawals: true,
        absorb_by_loss_order: true,
        captured_wrecks: true,
        blind_barrage: true,
        setup_stacking: true,
        land_combat: true,
        zoc_terrain_cost: true,
        land_gaps: true,
        training: true,
        voluntary_surrender: true,
        production: true,
        works_in_play: true,
        small_units: true,
        tank_delivery: true,
        prisoner_rules: true,
        land_rules_2: true,
        air_extras: true,
        air_rules_2: true,
        truck_infantry: true,
        logistics_game: false,
        // Unfinished: a game opts in (`--air`).
        air_game: false,
    };

    /// What a new game with the Logistics Game plays: every module built
    /// for it, in place of abstract supply (48.0).
    pub const LOGISTICS: Modules = Modules {
        abstract_supply: false,
        logistics_game: true,
        unattached_motorisation: false,
        returning_transport: false,
        ..Modules::ALL
    };

    pub(crate) fn is_default(&self) -> bool {
        *self == Modules::default()
    }

    /// `self` with the modules named in `off` turned off, by their field
    /// names (a scenario's `modules_off`). An unknown name is an error.
    pub fn without(self, off: &[String]) -> Result<Modules> {
        if off.is_empty() {
            return Ok(self);
        }
        let known = serde_json::to_value(Modules::ALL)?;
        let mut map = serde_json::to_value(self)?;
        for name in off {
            if known.get(name).is_none() {
                anyhow::bail!("no rules module is named {name:?}");
            }
            map[name.as_str()] = false.into();
        }
        Ok(serde_json::from_value(map)?)
    }
}

/// Replacement points from repair by side, hex and weapon system.
pub type Repaired = BTreeMap<Side, BTreeMap<HexId, BTreeMap<String, u32>>>;

/// `GameState.repaired`, or nothing for a save from when the points were
/// pooled by side with no hex.
fn repaired_by_hex<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Repaired, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Shape {
        ByHex(Repaired),
        /// Anything else: the old pooled shape.
        Pooled(#[allow(dead_code)] serde::de::IgnoredAny),
    }
    Ok(match Shape::deserialize(d)? {
        Shape::ByHex(mut r) => {
            // Empty entries would open phase C for nothing.
            for hexes in r.values_mut() {
                hexes.retain(|_, weapons| {
                    weapons.retain(|_, n| *n > 0);
                    !weapons.is_empty()
                });
            }
            r.retain(|_, hexes| !hexes.is_empty());
            r
        }
        Shape::Pooled(_) => Repaired::new(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameState {
    pub scenario: String,
    /// The `vendor/cna` commit the game was made from.
    pub rules_commit: String,
    pub ruleset: Ruleset,
    #[serde(default, skip_serializing_if = "Modules::is_default")]
    pub modules: Modules,
    /// The Air Game's aircraft, squadrons and facilities (`air_game`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<Box<crate::air::AirState>>,
    pub clock: Clock,
    /// Each side's motorisation points by where they stand: a hex id or
    /// a box name (32.5x). Secret to their owner (3.61).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub motorisation: BTreeMap<Side, BTreeMap<String, u32>>,
    /// Points of a free-placement deployment, by its first piece: they
    /// join `motorisation` in the hex that piece is placed in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_motorisation: BTreeMap<PieceId, u32>,
    /// Pieces withdrawn from the game (20.8x), kept as they left for a
    /// schedule row that brings them back.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub withdrawn: BTreeMap<PieceId, Piece>,
    /// Motorisation points that left with each OpStage's withdrawals,
    /// until a return brings them back (R-157, `returning_transport`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transport_out: Vec<crate::withdraw::TransportOut>,
    /// Truck Points that left with withdrawals (R-157), until a return
    /// brings them back: the Commonwealth's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn_trucks: Vec<crate::withdraw::TrucksOut>,
    /// Each unit's voluntary withdrawals and the points they earned
    /// (20.9, 64.75, `voluntary_withdrawals`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub voluntary: BTreeMap<PieceId, crate::voluntary::Voluntary>,
    /// The Commonwealth's choice for this OpStage's `pick` withdrawal
    /// (20.82, R-154), by the row's slot kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub withdrawal_picks: BTreeMap<String, Vec<PieceId>>,
    /// Who holds initiative this Game-Turn (7.1x).
    pub initiative: Option<Side>,
    /// Rommel recalled to Germany for this Game-Turn (31.0).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rommel_recalled: bool,
    /// Raids on Rommel made so far (27.6x): four in a campaign game, one
    /// in a shorter scenario.
    #[serde(default, skip_serializing_if = "crate::raiders::is_zero")]
    pub rommel_raids: u32,
    /// Raiders and the hexes they raided this OpStage, cleared as phase G
    /// ends: no raider makes the same raid in a hex twice in a stage
    /// (27.91's general notes).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub raided: BTreeSet<(PieceId, HexId)>,
    /// With `setup_stacking` on, each hex the set-up left over its 9.14
    /// ceiling and the stacking points it may still hold (R-189): lowered
    /// to what the hex holds at each movement segment's close, dropped
    /// once it is within the ceiling.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stack_allowance: BTreeMap<HexId, u32>,
    /// Phasing combat units told of an enemy raider in the hex they
    /// entered, and that hex (27.42): each may try to spot it there
    /// (`Order::TrySpot`). Cleared as phase G ends.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spot_chances: BTreeMap<PieceId, HexId>,
    /// Phasing units that have tried to spot a raider this OpStage, once
    /// each (27.44). Cleared as phase G ends.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub spot_tried: BTreeSet<PieceId>,
    /// The last Game-Turn a raid on Rommel's 2 pins the Axis initiative
    /// rating at 3 through (27.92).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_initiative_pinned_through: Option<u8>,
    /// When each raider counter was last eliminated, for 27.16's wait.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub raiders_lost: BTreeMap<PieceId, cna_data::time::GameTime>,
    /// What the `land_rules_2` cases remember.
    #[serde(default, skip_serializing_if = "crate::land2::Land2State::is_empty")]
    pub land2: crate::land2::Land2State,
    /// Who acts first this OpStage.
    pub player_a: Option<Side>,
    /// Supply units planned and on their way (32.4x).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planned: Vec<crate::convoy::Planned>,
    /// Supply units their side tried to destroy this movement segment
    /// (32.1x: one attempt each).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub scuttled: BTreeSet<PieceId>,
    /// Units detached this movement segment, with the parent they left:
    /// both stop unless they go on together (19.4x).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub split: BTreeMap<PieceId, PieceId>,
    /// Broken-down vehicles by hex (21.4x): what each marker stands for.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub broken_down: BTreeMap<HexId, Vec<crate::breakdown::Wreck>>,
    /// Hexes whose broken-down vehicles no repair may touch before the
    /// OpStage given (62.32): set at set-up, never cleared.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repair_holds: BTreeMap<HexId, cna_data::time::GameTime>,
    /// The release schedule's held units and this stage's count (61.38).
    #[serde(default, skip_serializing_if = "crate::release::Release::is_empty")]
    pub release: crate::release::Release,
    /// The first OpStage from whose start the Axis has held every hex of
    /// Alexandria and Cairo in supply, unbroken (64.71, R-109).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_held_since: Option<cna_data::time::GameTime>,
    /// Broken-down vehicle types tried in the field or at a facility this
    /// OpStage, by side, hex and weapon system (22.23: one roll each per
    /// phase K).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub field_rolled: BTreeSet<(Side, HexId, String)>,
    /// Destroyed-tank markers by hex (14.5x): what each stands for, and
    /// whose it is now.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub destroyed_tanks: BTreeMap<HexId, Vec<crate::breakdown::Wreck>>,
    /// Destroyed tank types tried at a facility this OpStage, by side, hex
    /// and weapon system: one attempt each per phase K (22.4x).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub destroyed_rolled: BTreeSet<(Side, HexId, String)>,
    /// Repaired TOE points by side, hex and weapon system: replacement
    /// points waiting where they were repaired for a unit to absorb them
    /// (22.5, 20.41). A save from before they stood in a hex loses them.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "repaired_by_hex"
    )]
    pub repaired: Repaired,
    /// What play has built and broken (24.5x–24.8x).
    #[serde(default, skip_serializing_if = "crate::works::Works::is_empty")]
    pub works: crate::works::Works,
    /// The repair squadrons (22.6, 22.7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub squadrons: Vec<crate::squadrons::Squadron>,
    /// Planned replacement points and those in training (20.6, 20.7).
    #[serde(
        default,
        skip_serializing_if = "crate::production::Production::is_empty"
    )]
    pub production: crate::production::Production,
    /// Pieces that rode the railway this OpStage: once each (8.7x), and
    /// two supply units at most (32.3x).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub railed: BTreeSet<PieceId>,
    /// Operations Stages of training each unit has done toward its next
    /// point of morale (17.34).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub training: BTreeMap<PieceId, u32>,
    /// The Game-Turn each side last flew a supply unit (32.37).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub air_lifted: BTreeMap<Side, u8>,
    /// The Axis's convoy lanes, in the order it fills them (32.63);
    /// empty sails everything by the Tripoli lane.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub convoy_lanes: Vec<u8>,
    /// Whether the Axis has made its roll to open Bizerta (55.17).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bizerta_open: bool,
    /// Prisoner points by captor and hex (28.1x): open information.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prisoners: BTreeMap<Side, BTreeMap<HexId, u32>>,
    /// Prisoner points each captor has sent out of play (28.15).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prisoners_out: BTreeMap<Side, u32>,
    /// Axis prisoner points on their way off map A to the Tripolitania
    /// box (R-132): points and the captor's phase Hs still to go.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prisoners_off_map: BTreeMap<Side, Vec<(u32, u8)>>,
    /// Fortification levels changed from what the map gives (25.1x):
    /// built, reduced or rebuilt. A major city absent here is at its own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fortifications: BTreeMap<HexId, u8>,
    /// Minefields by hex (26.1x); whether one is real is its owner's
    /// secret until revealed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub minefields: BTreeMap<HexId, crate::construction::Minefield>,
    /// Set-up works each side still places (`placed_works` module).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub works_to_place: Vec<crate::placed_works::WorkQuota>,
    /// A set-up reopened only to place again works the finished set-up
    /// put in an enemy ZOC (R-162): pieces stay where they are.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub works_reopened: bool,
    /// Unattached motorisation points each side still places
    /// (`unattached_motorisation` module, 61.72). Secret to their owner.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub motorisation_to_place: BTreeMap<Side, Vec<crate::unattached::MotorisationQuota>>,
    /// Projects under way by hex (24.1x): open information.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<HexId, crate::construction::Project>,
    /// Guard points by owner and hex (28.21): open information.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub guards: BTreeMap<Side, BTreeMap<HexId, u32>>,
    /// Escapees by their own side and hex (28.25): too far from friends
    /// to rejoin, waiting to be recaptured.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub escapees: BTreeMap<Side, BTreeMap<HexId, u32>>,
    /// Prisoner points each side has had back by escape or liberation
    /// (28.24).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub escaped: BTreeMap<Side, u32>,
    /// Hexes prisoners marched into this phase H: they go no further
    /// (28.13).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub marched: BTreeSet<HexId>,
    /// Prisoners just taken, still to be placed by their captor (28.12).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fresh_prisoners: Vec<(Side, HexId, u32)>,
    /// Each warship's port record (30.1x), with the fleet module on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fleet: BTreeMap<PieceId, crate::fleet::PortRecord>,
    /// Strikes on the fleet the Axis has left (32.72), once rolled: its
    /// secret (3.61).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fleet_strikes: BTreeMap<Side, u8>,
    /// Each side's chariot raid (30.4x), once planned: the Axis's secret
    /// (30.41) until the raid is made.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chariot_raid: BTreeMap<Side, crate::chariot_raid::Raid>,
    /// Each side's dummy tank formations by hex (16.4): its secret.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dummy_tanks: BTreeMap<Side, BTreeSet<HexId>>,
    /// The enemy units each side has identified, by patrol (16.51) or
    /// close assault, so its barrages may name them (12.24, R-182).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub identified: BTreeMap<Side, BTreeSet<PieceId>>,
    /// The *San Giorgio* has fired this OpStage (R-151).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blockship_fired: bool,
    /// What fire at facilities and ships has done this OpStage (41.37,
    /// 30.35).
    #[serde(
        default,
        skip_serializing_if = "crate::combat::bombard::StageRecord::is_empty"
    )]
    pub stage_fire: crate::combat::bombard::StageRecord,
    /// This OpStage's anti-armour fire, close assaults and barraged
    /// hexes, for patrols (16.21, 16.22).
    #[serde(default, skip_serializing_if = "crate::patrol::StageRecord::is_empty")]
    pub stage_record: crate::patrol::StageRecord,
    /// The ways a rail stack has run this OpStage: one each (8.7x, R-005).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rail_runs: BTreeSet<crate::rail::RailWay>,
    /// The way this OpStage's supply went by rail: all one (32.3x).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail_supply_way: Option<crate::rail::RailWay>,
    /// Phase C under abstract supply: Player A has passed and Player B
    /// is organising.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub organised: bool,
    /// Whether pieces' `attached_to` is kept (slice 6); a save from
    /// before it reads its units stacked with their parent as attached.
    #[serde(default)]
    pub attachment_tracked: bool,
    /// The Logistics Game's supplies and trucks (`logistics_game`).
    #[serde(default, skip_serializing_if = "crate::logistics::Logistics::is_empty")]
    pub logistics: crate::logistics::Logistics,
    pub weather: Weather,
    pub pieces: BTreeMap<PieceId, Piece>,
    /// A search's index of `pieces` by hex (`occupancy`); never saved.
    #[serde(skip)]
    pub(crate) hex_index: crate::occupancy::HexIndex,
    pub pending: Option<Pending>,
    /// Movement segments completed in the current phase G (8.2x).
    #[serde(default)]
    pub cycle: u8,
    /// Pieces that have moved this movement segment: the hexes they
    /// stand in when it ends are where the stacking ceiling binds (9.14,
    /// 9.31).
    #[serde(default)]
    pub moved: BTreeSet<PieceId>,
    /// This movement segment's escorts: the combat units each supply
    /// unit has moved with (32.31).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub escorts: BTreeMap<PieceId, BTreeSet<PieceId>>,
    /// The non-phasing player's ZOC declarations this movement segment,
    /// by its hex (10.16).
    #[serde(default)]
    pub zoc: BTreeMap<HexId, bool>,
    /// Phasing pieces that ended the last movement segment within two
    /// hexes of an enemy combat unit, or were just released from
    /// reserve: the only ones that may move in a later segment of this
    /// phase (8.2x, 18.25).
    #[serde(default)]
    pub continuing: BTreeSet<PieceId>,
    /// Hexes an enemy vacated through combat, retreat before assault or
    /// reaction, by the side that may follow into one (10.24), waiting
    /// for that side's next movement segment.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub vacated: BTreeSet<(Side, HexId)>,
    /// Those of `vacated` the phasing side may follow into in this
    /// movement segment.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub advance_open: BTreeSet<(Side, HexId)>,
    /// Reserve I pieces that made their one-hex shift this movement
    /// segment (18.2x).
    #[serde(default)]
    pub shifted: BTreeSet<PieceId>,
    /// The combat segment under way (11.0).
    #[serde(default)]
    pub combat: CombatSegment,
    /// The scenario's last OpStage is over (60.22): the victory report
    /// (60.8), and nothing more is legal.
    pub over: Option<VictoryReport>,
    /// A `control` victory's hexes, each with the side that controls it:
    /// the last whose combat units occupied it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub control: BTreeMap<HexId, Side>,
    pub rng: GameRng,
    pub log: Vec<LoggedOrder>,
}

impl GameState {
    /// A new game: the set-up expanded to pieces, the Axis to place its
    /// free pieces first (our choice: 59 and 60 do not say who sets up
    /// first), then the Commonwealth; then GT1 OpStage 1 phase A.
    pub fn new(data: &Data, seed: u64) -> Result<GameState> {
        GameState::with_modules(data, seed, Modules::default())
    }

    /// `new` with the rules modules named.
    pub fn with_modules(data: &Data, seed: u64, modules: Modules) -> Result<GameState> {
        let modules = modules.without(&data.scenario.modules_off)?;
        crate::air::check_modules(data, modules)?;
        crate::logistics::refusals(data.slug(), modules)?;
        let mut setup = setup::expand(&data.scenario, &data.oa, &data.chars, &data.map, modules)?;
        // 32.8x stands with the Logistics Game; it thins AA only while
        // the air is abstract (R-114).
        if (modules.abstract_supply || modules.logistics_game) && !modules.air_game {
            setup::thin_anti_air(&mut setup, &data.weapons)?;
        }
        let mut motorisation: BTreeMap<Side, BTreeMap<String, u32>> = BTreeMap::new();
        let mut pending_motorisation = BTreeMap::new();
        for m in setup.motorisation.clone() {
            match (m.location.key(), m.pieces.into_iter().next()) {
                (Some(key), _) => {
                    *motorisation
                        .entry(m.side)
                        .or_default()
                        .entry(key)
                        .or_default() += m.points
                }
                (None, Some(anchor)) => {
                    pending_motorisation.insert(anchor, m.points);
                }
                (None, None) => {}
            }
        }
        // Set-up units of a later scenario have been in Egypt for some
        // time, so only the opening Game-Turn's and those the scenario
        // marks as training start untrained.
        if modules.training {
            let opening = data.scenario.start.game_turn == 1;
            for p in &mut setup.pieces {
                if opening || p.status == Some(Status::InTraining) {
                    untrain(data, p);
                }
            }
        }
        if data.scenario.motorised_infantry {
            setup
                .pieces
                .iter_mut()
                .for_each(crate::organisation::motorise_by_scenario);
        }
        let air = match modules.air_game {
            true => Some(Box::new(crate::air::setup::build(data, &setup.pieces)?)),
            false => None,
        };
        if let Some(air) = &air {
            crate::air::setup::resolve_facility_placements(air, &mut setup.pieces);
        }
        let pieces = setup
            .pieces
            .iter()
            .map(|p| (p.id.clone(), p.clone()))
            .collect();
        let mut state = GameState {
            scenario: data.slug().to_owned(),
            rules_commit: data.rules_commit.clone(),
            air,
            ruleset: Ruleset::default(),
            modules,
            clock: Clock::opening(data.scenario.start),
            motorisation,
            pending_motorisation,
            withdrawn: BTreeMap::new(),
            transport_out: Vec::new(),
            withdrawn_trucks: Vec::new(),
            voluntary: BTreeMap::new(),
            withdrawal_picks: BTreeMap::new(),
            initiative: None,
            rommel_recalled: false,
            rommel_raids: 0,
            raided: BTreeSet::new(),
            stack_allowance: BTreeMap::new(),
            spot_chances: BTreeMap::new(),
            spot_tried: BTreeSet::new(),
            axis_initiative_pinned_through: None,
            raiders_lost: BTreeMap::new(),
            land2: Default::default(),
            player_a: None,
            organised: false,
            attachment_tracked: false,
            planned: Vec::new(),
            scuttled: BTreeSet::new(),
            split: BTreeMap::new(),
            broken_down: BTreeMap::new(),
            repair_holds: BTreeMap::new(),
            release: crate::release::Release::default(),
            axis_held_since: None,
            field_rolled: BTreeSet::new(),
            destroyed_tanks: BTreeMap::new(),
            destroyed_rolled: BTreeSet::new(),
            repaired: BTreeMap::new(),
            production: Default::default(),
            works: Default::default(),
            squadrons: if modules.tank_delivery {
                crate::squadrons::set_up(data)
            } else {
                Vec::new()
            },
            railed: BTreeSet::new(),
            training: BTreeMap::new(),
            prisoners: BTreeMap::new(),
            prisoners_out: BTreeMap::new(),
            prisoners_off_map: BTreeMap::new(),
            fortifications: BTreeMap::new(),
            projects: BTreeMap::new(),
            minefields: BTreeMap::new(),
            works_to_place: Vec::new(),
            works_reopened: false,
            motorisation_to_place: BTreeMap::new(),
            guards: BTreeMap::new(),
            escapees: BTreeMap::new(),
            escaped: BTreeMap::new(),
            marched: BTreeSet::new(),
            fresh_prisoners: Vec::new(),
            fleet: BTreeMap::new(),
            fleet_strikes: BTreeMap::new(),
            chariot_raid: BTreeMap::new(),
            dummy_tanks: BTreeMap::new(),
            stage_fire: Default::default(),
            identified: BTreeMap::new(),
            blockship_fired: false,
            stage_record: Default::default(),
            air_lifted: BTreeMap::new(),
            convoy_lanes: Vec::new(),
            bizerta_open: false,
            rail_runs: BTreeSet::new(),
            rail_supply_way: None,
            logistics: Default::default(),
            weather: Weather::Normal,
            pieces,
            hex_index: Default::default(),
            pending: None,
            cycle: 0,
            moved: BTreeSet::new(),
            escorts: BTreeMap::new(),
            zoc: BTreeMap::new(),
            continuing: BTreeSet::new(),
            vacated: BTreeSet::new(),
            advance_open: BTreeSet::new(),
            shifted: BTreeSet::new(),
            combat: CombatSegment::default(),
            over: None,
            control: BTreeMap::new(),
            rng: GameRng::new(seed),
            log: Vec::new(),
        };
        state.check_weapons(data)?;
        if modules.logistics_game {
            state.set_up_logistics(data, &setup);
            state.air_keep_stores(&setup);
        }
        state.air_opening_rolls(data);
        state.place_blockship(data)?;
        state.place_set_up_works(data);
        state.start_placed_works(data)?;
        state.start_unattached_motorisation(data)?;
        state.place_broken_down_starts(data);
        state.attach_where_stacked(None);
        state.spread_places(data);
        state.start_control(data);
        state.pending = state.next_set_up_with(data);
        if state.pending.is_none() {
            state.start_play(data);
        }
        Ok(state)
    }

    pub fn is_over(&self) -> bool {
        self.over.is_some()
    }

    /// The player the engine is waiting on, or none when the game is over.
    pub fn to_act(&self) -> Option<Side> {
        if self.is_over() {
            return None;
        }
        if let Some(p) = &self.pending {
            return Some(p.side());
        }
        if self.clock.phase == crate::clock::Phase::CwFleet {
            return Some(Side::Cw);
        }
        // 32.36: with nothing to place, the arrival phase waits for none
        // but the Commonwealth's supply unit.
        if self.clock.phase == crate::clock::Phase::Arrival && self.modules.land_rules_2 {
            return Some(Side::Cw);
        }
        if self.clock.phase == crate::clock::Phase::Organisation {
            return self
                .player_a
                .map(|a| if self.organised { a.other() } else { a });
        }
        match self.clock.half {
            None => self.initiative,
            Some(crate::clock::Half::A) => self.player_a,
            Some(crate::clock::Half::B) => self.player_a.map(Side::other),
        }
    }

    /// Applies one order from `player`. Fully validated first: on `Err`
    /// nothing has changed.
    pub fn apply(
        &mut self,
        data: &Data,
        player: Side,
        order: Order,
    ) -> Result<Vec<Event>, Illegal> {
        self.check(data).expect("the Data is this game's");
        match self.to_act() {
            None => return Err(Illegal::new("60.22", "the game is over")),
            Some(s) if s != player => {
                return Err(Illegal::new(
                    "5.2",
                    format!("{player} may not act: waiting on {s} at {}", self.clock),
                ));
            }
            Some(_) => {}
        }
        let released = self.release_check(data, player, &order)?;
        let turn = self.clock.game_turn;
        let mut events = self.apply_checked(data, player, &order)?;
        self.release_commit(released);
        self.part_from_rommel(&mut events);
        self.unassign_orphans(&mut events);
        self.drop_orphan_dummy_tanks(&mut events);
        self.tighten_limits(data, turn, &mut events);
        self.air_after_order(data, &mut events);
        self.catch_squadrons(data, &mut events);
        self.air_open_due(data, &mut events);
        self.record_control(&events);
        self.land2_after(data);
        self.settle_logistics(data, &mut events);
        self.raise_prisoner_shift(data);
        self.log.push(LoggedOrder { player, order });
        Ok(events)
    }

    /// Why an order of any other kind is refused while something is
    /// pending: the case and reason `apply` gives for it.
    pub(crate) fn pending_refusal(&self) -> Option<Illegal> {
        Some(match self.pending.as_ref()? {
            Pending::SetUp { side } => {
                Illegal::new("59.2", format!("{side} still has pieces to place"))
            }
            Pending::PlaceArrivals { side } => Illegal::new(
                "20.1x",
                format!("{side} must first place its arriving units"),
            ),
            Pending::ShiftPrisoners { side, hex, .. } => Illegal::new(
                "28.12",
                format!("{side} must first place the prisoners taken in {hex}"),
            ),
            Pending::DeclareZoc { side, hexes, .. } => Illegal::new(
                "10.16",
                format!("{side} must first say whether {hexes:?} exert a ZOC"),
            ),
            Pending::Reaction { side, .. } => {
                Illegal::new("8.5x", format!("{side} is reacting: only React or Pass"))
            }
            Pending::Sealed { step, waiting } => Illegal::new(
                "11.0",
                format!("{} must first give its {step:?}", waiting[0]),
            ),
            Pending::Air { step, waiting } => Illegal::new(
                "33.0",
                format!("{} must first answer the air phase: {step:?}", waiting[0]),
            ),
            Pending::RetreatBeforeAssault { side } => Illegal::new(
                "13.1",
                format!("{side} is retreating before assault: only RetreatBeforeAssault or Pass"),
            ),
            Pending::ConvoyPlan { side } => Illegal::new(
                "56.21",
                format!("{side} must first plan its convoys: PlanConvoys or Pass"),
            ),
            Pending::ForcedRetreat { side, hexes, .. } => Illegal::new(
                "15.82",
                format!("{side} must retreat {hexes} hexes: only Retreat or Pass"),
            ),
        })
    }

    fn apply_checked(
        &mut self,
        data: &Data,
        player: Side,
        order: &Order,
    ) -> Result<Vec<Event>, Illegal> {
        match (&self.pending, order) {
            (Some(Pending::SetUp { .. }), Order::Place { .. } | Order::Unplace { .. })
                if self.works_reopened =>
            {
                Err(Illegal::new(
                    "59.2",
                    "set-up is reopened only to place works again: pieces stay where they are (R-162)",
                ))
            }
            (Some(Pending::SetUp { .. }), Order::Place { piece, hex }) => {
                self.place(data, player, piece, hex)
            }
            (Some(Pending::SetUp { .. }), Order::Unplace { piece }) => {
                self.unplace(data, player, piece)
            }
            (Some(Pending::SetUp { .. }), Order::PlaceWork { item, hex }) => {
                self.place_work(data, player, *item, hex)
            }
            (Some(Pending::SetUp { .. }), Order::PlaceMotorisation { hex, points }) => {
                self.place_motorisation(data, player, hex, *points)
            }
            (
                None,
                Order::TransferSupply {
                    from,
                    to,
                    supply,
                    points,
                },
            ) => self.transfer_supply(data, player, from, to, *supply, *points),
            (
                None,
                Order::DetachTrucks {
                    piece,
                    trucks,
                    cargo,
                },
            ) => self.detach_trucks(data, player, piece, *trucks, *cargo),
            (None, Order::AttachTrucks { convoy, piece }) => {
                self.attach_trucks(data, player, convoy, piece)
            }
            (None, Order::CarryInfantry { piece, riding }) => {
                self.carry_infantry(data, player, piece, *riding)
            }
            (None, Order::BuildDump { piece, dummy }) => {
                self.build_dump(data, player, piece, *dummy)
            }
            (None, Order::BlowDump { piece, dump, extra }) => {
                self.blow_dump(data, player, piece, dump, *extra)
            }
            (None, Order::RetreatAndBlow { .. }) => Err(Illegal::new(
                "54.14",
                "a dump is blown this way only in a retreat before assault",
            )),
            (None, Order::SetRations { pieces, half }) => self.set_rations(player, pieces, *half),
            (None, Order::DrawWater { piece }) => self.draw_water(data, player, piece),
            (None, Order::PoisonWell { piece }) => self.poison_well(data, player, piece),
            (None, Order::SweetenWell { piece }) => self.sweeten_well(data, player, piece),
            (None, Order::RepairTrucks { hex }) => self.repair_trucks(data, player, hex),
            (None, Order::RecoverTrucks { piece, hex }) => {
                self.recover_trucks(data, player, piece, hex)
            }
            (
                Some(Pending::RetreatBeforeAssault { .. }),
                Order::RetreatAndBlow {
                    pieces,
                    path,
                    blower,
                    dump,
                    fuel_from,
                },
            ) => {
                self.retreat_and_blow(data, player, pieces, path, blower, dump, fuel_from.as_ref())
            }
            (Some(Pending::ConvoyPlan { .. }), Order::PlanConvoys { turn, shipments }) => {
                self.plan_convoys(data, player, *turn, shipments)
            }
            (_, Order::ScheduleTrucks { trucks }) => self.schedule_trucks(data, player, *trucks),
            (Some(Pending::ConvoyPlan { .. }), Order::Pass) => self.decline_convoys(),
            (Some(Pending::ConvoyPlan { .. }), _) => Err(self.pending_refusal().expect("pending")),
            (
                None,
                Order::LoadShip {
                    ship,
                    supply,
                    points,
                },
            ) => self.load_ship(data, player, ship, *supply, *points),
            (None, Order::SailShip { ship, port }) => self.sail_ship(data, player, ship, port),
            (None, Order::UnloadShip { ship }) => self.unload_ship(data, player, ship),
            (
                None,
                Order::ShipSupplies {
                    from,
                    to,
                    supply,
                    points,
                },
            ) => self.ship_supplies(data, player, from, to, *supply, *points),
            (None, Order::BlockPort { piece }) => self.block_port(data, player, piece),
            (None, Order::ClearPort { piece }) => self.clear_port(data, player, piece),
            (
                None,
                Order::RailSupplies {
                    from,
                    to,
                    supply,
                    points,
                },
            ) => self.rail_supplies(data, player, from, to, *supply, *points),
            (None, Order::RailWater) => self.rail_water(data, player),
            (_, Order::PlanConvoys { turn, shipments }) => {
                self.plan_convoys(data, player, *turn, shipments)
            }
            (_, Order::LoadTrucks { piece, cargo }) => {
                self.load_trucks(data, player, piece, *cargo)
            }
            (None, Order::Land(o)) => self.land_order(data, player, o),
            (Some(Pending::ForcedRetreat { .. }), Order::Land(o)) => {
                self.land_order(data, player, o)
            }
            (Some(Pending::SetUp { .. }), Order::Air(a)) => self.air_order(data, player, Some(a)),
            (Some(Pending::SetUp { .. }), Order::Pass) if self.air_confirm_due(data, player) => {
                self.air_order(data, player, None)
            }
            (Some(Pending::SetUp { .. }), Order::Pass) => self.decline_works(data, player),
            (Some(Pending::SetUp { .. }), _) => Err(self.pending_refusal().expect("pending")),
            (Some(Pending::PlaceArrivals { .. }), Order::Place { piece, hex }) => {
                self.place_arrival(data, player, piece, hex)
            }
            (Some(Pending::PlaceArrivals { .. }), _) => {
                Err(self.pending_refusal().expect("pending"))
            }
            (Some(Pending::Air { .. }), Order::Air(a)) => self.air_order(data, player, Some(a)),
            (Some(Pending::Air { .. }), Order::Pass) => self.air_order(data, player, None),
            (Some(Pending::Air { .. }), _) => Err(self.pending_refusal().expect("pending")),
            (None, Order::Air(a)) => self.air_now(data, player, a),
            (_, Order::Air(_)) => Err(Illegal::new("33.0", "no air step is pending")),
            (
                None,
                Order::PlanReplacements {
                    nation,
                    item,
                    points,
                    stage,
                    port,
                },
            ) => self.plan_replacements(data, player, nation, item, *points, *stage, port),
            (
                None,
                Order::MoveReplacements {
                    from,
                    path,
                    name,
                    points,
                },
            ) => self.move_replacements(data, player, from, path, name, *points),
            (
                None,
                Order::MoveSquadron {
                    squadron,
                    path,
                    tow,
                },
            ) => self.move_squadron(data, player, *squadron, path, tow),
            (
                None,
                Order::SquadronReserve {
                    squadron,
                    name,
                    points,
                    load,
                },
            ) => self.squadron_reserve(data, player, *squadron, name, *points, *load),
            (None, Order::SquadronRepair { squadron, weapon }) => {
                self.squadron_repair(data, player, *squadron, weapon)
            }
            (
                None,
                Order::StartWork {
                    work,
                    hex,
                    builders,
                },
            ) => self.start_work(data, player, *work, hex, builders),
            (Some(Pending::DeclareZoc { .. }), Order::DeclareZoc { exerting }) => {
                self.declare_zoc(data, player, exerting)
            }
            (Some(Pending::DeclareZoc { .. }), _) => Err(self.pending_refusal().expect("pending")),
            (None, Order::DeclareZoc { .. }) => {
                Err(Illegal::new("10.16", "no ZOC declaration is pending"))
            }
            (
                Some(Pending::Reaction { .. }),
                Order::React {
                    pieces,
                    path,
                    fuel_from,
                },
            ) => self.react(data, player, pieces, path, fuel_from.as_ref()),
            (Some(Pending::Reaction { .. }), Order::Pass) => Ok(self.decline_reaction(data)),
            (Some(Pending::Reaction { .. }), _) => Err(self.pending_refusal().expect("pending")),
            (None, Order::React { .. }) => Err(Illegal::new("8.5x", "no reaction is pending")),
            (
                None,
                Order::Place { .. }
                | Order::Unplace { .. }
                | Order::PlaceWork { .. }
                | Order::PlaceMotorisation { .. },
            ) => Err(Illegal::new("59.2", "set-up is over; nothing is pending")),
            (Some(Pending::Sealed { step, .. }), order) if step.matches(order) => {
                self.sealed(data, player, order)
            }
            (Some(Pending::Sealed { .. }), _) => Err(self.pending_refusal().expect("pending")),
            (
                None,
                Order::GunPositions { .. } | Order::Barrage { .. } | Order::AssignForces { .. },
            ) => Err(Illegal::new("11.0", "no sealed combat step is pending")),
            (
                Some(Pending::RetreatBeforeAssault { .. }),
                Order::RetreatBeforeAssault {
                    pieces,
                    path,
                    fuel_from,
                },
            ) => self.retreat_before_assault(data, player, pieces, path, fuel_from.as_ref()),
            (Some(Pending::RetreatBeforeAssault { .. }), Order::Pass) => {
                self.end_retreat_before_assault(data)
            }
            (Some(Pending::RetreatBeforeAssault { .. }), _) => {
                Err(self.pending_refusal().expect("pending"))
            }
            (None, Order::RetreatBeforeAssault { .. }) => {
                Err(Illegal::new("13.1", "no retreat before assault is pending"))
            }
            (Some(Pending::ForcedRetreat { .. }), Order::Retreat { path, fuel_from }) => {
                self.forced_retreat(data, player, Some(path), fuel_from.as_ref())
            }
            (Some(Pending::ForcedRetreat { .. }), Order::Pass) => {
                self.forced_retreat(data, player, None, None)
            }
            (Some(Pending::ForcedRetreat { .. }), _) => {
                Err(self.pending_refusal().expect("pending"))
            }
            (None, Order::Retreat { .. }) => Err(Illegal::new("15.82", "no retreat is pending")),
            (None, Order::Assault { target }) => self.assault(data, player, target),
            (
                None,
                Order::ReleaseAntiArmour {
                    piece,
                    target,
                    points,
                },
            ) => self.release_anti_armour(data, player, piece, target, *points),
            (None, Order::DeclareInitiative { player_a }) => {
                self.declare_initiative(data, *player_a)
            }
            (
                None,
                Order::Move {
                    pieces,
                    path,
                    assault,
                    fuel_from,
                },
            ) => self.move_pieces(data, player, pieces, path, *assault, fuel_from.as_ref()),
            (None, Order::MoveOffMap { pieces, to }) => {
                self.move_off_map(data, player, pieces, *to)
            }
            (None, Order::DesignateReserve { pieces }) => self.designate_reserve(player, pieces),
            (None, Order::ReleaseReserve { pieces }) => self.release_reserve(player, pieces),
            (None, Order::Attach { piece, to }) => self.attach(data, player, piece, to),
            (None, Order::Detach { piece }) => self.detach(player, piece),
            (None, Order::Reassign { piece }) => self.reassign(data, player, piece),
            (None, Order::ShiftParent { piece, to }) => {
                self.shift_parent(data, player, piece, to.as_ref())
            }
            (None, Order::SwapBattalions { piece, with }) => {
                self.swap_battalions(data, player, piece, with)
            }
            (None, Order::AttachMotorisation { piece }) => self.attach_motorisation(player, piece),
            (None, Order::DetachMotorisation { piece }) => self.detach_motorisation(player, piece),
            (
                None,
                Order::TransferLoad {
                    from,
                    to,
                    ammo,
                    fuel,
                },
            ) => self.transfer_load(player, from, to, *ammo, *fuel),
            (
                None,
                Order::AirLift {
                    piece,
                    to,
                    fuel_from,
                },
            ) => self.air_lift(data, player, piece, to, fuel_from.as_ref()),
            (None, Order::ConvoyLanes { lanes }) => self.set_convoy_lanes(data, player, lanes),
            (None, Order::DestroySupply { hex }) => self.destroy_supply(data, player, hex),
            (
                None,
                Order::Rail {
                    pieces,
                    path,
                    stops,
                },
            ) => self.rail(data, pieces, path, stops),
            (
                None,
                Order::Repair {
                    hex,
                    weapon,
                    fuel_from,
                    unit,
                },
            ) => self.field_repair(data, player, hex, weapon, fuel_from.as_ref(), unit.as_ref()),
            (
                None,
                Order::FacilityRepair {
                    hex,
                    weapon,
                    fuel_from,
                    unit,
                },
            ) => self.facility_repair(data, player, hex, weapon, fuel_from.as_ref(), unit.as_ref()),
            (
                None,
                Order::RepairDestroyedTanks {
                    hex,
                    weapon,
                    points,
                    fuel_from,
                },
            ) => {
                self.repair_destroyed_tanks(data, player, hex, weapon, *points, fuel_from.as_ref())
            }
            (
                None,
                Order::Tow {
                    hex,
                    weapon,
                    points,
                    path,
                },
            ) => self.tow(data, player, hex, weapon, *points, path),
            (None, Order::Station { ship, hex }) => self.station(data, player, ship, hex),
            (None, Order::PlanChariotRaid) => self.plan_chariot_raid(data, player),
            (None, Order::PlaceDummyTank { hex }) => self.place_dummy_tank(data, player, hex),
            (
                None,
                Order::Patrol {
                    sources,
                    target,
                    exclude,
                },
            ) => self.patrol(data, player, sources, target, exclude),
            (Some(Pending::ShiftPrisoners { .. }), Order::ShiftPrisoners { path, points }) => {
                self.shift_prisoners(data, player, path, *points)
            }
            (Some(Pending::ShiftPrisoners { .. }), Order::Pass) => self.end_prisoner_shift(data),
            (Some(Pending::ShiftPrisoners { .. }), _) => {
                Err(self.pending_refusal().expect("pending"))
            }
            (_, Order::ShiftPrisoners { .. }) => {
                Err(Illegal::new("28.12", "no prisoners wait to be moved"))
            }
            (None, Order::MarchPrisoners { from, path, points }) => {
                self.march_prisoners(data, player, from, path, *points)
            }
            (
                None,
                Order::Build {
                    item,
                    hex,
                    builders,
                },
            ) => self.build(data, player, *item, hex, builders),
            (None, Order::DetailGuards { piece, points }) => {
                self.detail_guards(data, player, piece, *points)
            }
            (None, Order::ReleaseGuards { piece, points }) => {
                self.release_guards(data, player, piece, *points)
            }
            (
                None,
                Order::Absorb {
                    piece,
                    weapon,
                    points,
                },
            ) => self.absorb_replacements(data, player, piece, weapon, *points),
            (None, Order::RaidRommel { piece }) => self.raid_rommel(data, player, piece),
            (None, Order::PickWithdrawal { fills, pieces }) => {
                self.pick_withdrawal(data, player, fills, pieces)
            }
            (None, Order::WithdrawVoluntarily { piece }) => {
                self.withdraw_voluntarily(data, player, piece)
            }
            (None, Order::ReturnWithdrawn { piece }) => self.return_withdrawn(data, player, piece),
            (None, Order::FormRaider { raider, from }) => {
                self.form_raider(data, player, raider, from)
            }
            (None, Order::RaidDump { piece, target }) => {
                self.raid_dump(data, player, piece, target)
            }
            (None, Order::Raid { piece, hex, target }) => {
                self.raid(data, player, piece, hex, *target)
            }
            (None, Order::TrySpot { piece }) => self.try_spot(data, player, piece),
            (None, Order::Surrender { hex, into, destroy }) => {
                self.voluntary_surrender(data, player, hex, into, *destroy)
            }
            (None, Order::SetLossOrder { piece, weapons }) => {
                self.set_loss_order(player, piece, weapons)
            }
            (None, Order::EndSegment) => self.end_segment(data),
            (None, Order::Pass) => self.pass(data),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::piece::Location;
    use cna_data::scenario::Locator;

    /// Hexes a pending piece's placement allows, in id order (the
    /// placement area only; stacking and `not_within` are the engine's),
    /// narrowed by two hand filters that keep the scripted games tidy.
    /// `GameState::placements` is the real query; this stays test-only
    /// so the scripted games' pins do not move.
    pub fn candidates(data: &Data, piece: &Piece) -> Vec<HexId> {
        let Location::Pending(p) = &piece.location else {
            return Vec::new();
        };
        let map = &data.map;
        let mut v = crate::place::area(data, p);
        // The `constraint` sentences the grammar cannot check, honoured by
        // hand: Axis supply on sheet C stays in Libya where it can (later
        // scenarios set the Axis up in Egypt); the Commonwealth's on sheet
        // D goes next to Mersa Matruh (D3714).
        // A scenario that says which hexes must be held keeps the Axis
        // where its area puts them.
        if piece.side == Side::Axis
            && data.scenario.side(Side::Axis).must_occupy.is_empty()
            && v.iter()
                .any(|h| map.country(h) == Some(cna_data::map::Country::Libya))
        {
            v.retain(|h| map.country(h) == Some(cna_data::map::Country::Libya));
        }
        if piece.side == Side::Cw && p.locators.contains(&Locator::Sheets(vec!['D'])) {
            let matruh = HexId::parse("D3714").unwrap();
            v.retain(|h| map.adjacent(h, &matruh));
        }
        v.sort();
        v
    }

    /// A game with every piece placed, waiting on GT1 OpStage 1 phase A.
    pub fn set_up(data: &Data, seed: u64) -> GameState {
        let mut state = GameState::new(data, seed).unwrap();
        auto_place(data, &mut state);
        state
    }

    /// The holder declares itself Player A, then both players pass
    /// through F and G (the combat steps answered with nothing), until
    /// the OpStage changes; the events of every order, in order.
    pub fn pass_stage(data: &Data, state: &mut GameState) -> Vec<Event> {
        let (gt, stage) = (state.clock.game_turn, state.clock.stage);
        pass_until(data, state, |s| {
            (s.clock.game_turn, s.clock.stage) != (gt, stage)
        })
    }

    /// Plays on as [`pass_stage`] does until `stop` holds or the game ends.
    pub fn pass_until(
        data: &Data,
        state: &mut GameState,
        stop: impl Fn(&GameState) -> bool,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        while !state.is_over() && !stop(state) {
            let player = state.to_act().unwrap();
            if state.clock.phase == crate::clock::Phase::MovementCombat
                && state.clock.segment == Some(crate::clock::Segment::Movement)
                && state.pending.is_none()
                && state.sides_adjacent(data)
            {
                events.extend(through_combat(data, state));
                continue;
            }
            let order = match &state.pending {
                Some(Pending::PlaceArrivals { .. }) => first_arrival(data, state),
                Some(Pending::DeclareZoc { .. }) => Order::DeclareZoc { exerting: vec![] },
                // The Logistics Game: the suggested convoys sail.
                Some(Pending::ConvoyPlan { .. }) => {
                    let turn = *state.logistics.sea.open.keys().next().expect("open");
                    Order::PlanConvoys {
                        turn,
                        shipments: state.suggested_convoys(data, turn),
                    }
                }
                _ if state.clock.phase == crate::clock::Phase::InitiativeDeclaration => {
                    Order::DeclareInitiative { player_a: player }
                }
                _ => Order::Pass,
            };
            events.extend(state.apply(data, player, order).unwrap());
        }
        events
    }

    /// The next arriving unit onto the first hex it may take.
    pub fn first_arrival(data: &Data, state: &GameState) -> Order {
        let side = state.to_act().unwrap();
        state
            .pieces
            .values()
            .filter(|p| p.side == side && p.is_pending())
            .find_map(|p| {
                let hex = state.placements(data, &p.id).into_iter().next()?;
                Some(Order::Place {
                    piece: p.id.clone(),
                    hex,
                })
            })
            .expect("an arriving unit with somewhere to go")
    }

    /// Ends the movement segment and answers every combat step that
    /// opens with nothing, to reserve release; the events, in order.
    pub fn through_combat(data: &Data, state: &mut GameState) -> Vec<Event> {
        let player = state.to_act().unwrap();
        let mut events = state.apply(data, player, Order::EndSegment).unwrap();
        events.extend(drain_combat(data, state));
        events
    }

    /// Answers every pending combat step with nothing until reserve
    /// release opens.
    pub fn drain_combat(data: &Data, state: &mut GameState) -> Vec<Event> {
        use crate::combat::SealedStep;
        let mut events = Vec::new();
        loop {
            let player = state.to_act().unwrap();
            let order = match &state.pending {
                Some(Pending::Sealed { step, .. }) => match step {
                    SealedStep::GunPositions => Order::GunPositions { forward: vec![] },
                    SealedStep::Barrage => Order::Barrage { fires: vec![] },
                    SealedStep::AssignForces => Order::AssignForces {
                        assignments: vec![],
                    },
                },
                Some(Pending::RetreatBeforeAssault { .. })
                | Some(Pending::ForcedRetreat { .. }) => Order::Pass,
                None if state.clock.segment == Some(crate::clock::Segment::CloseAssault) => {
                    Order::Pass
                }
                _ => return events,
            };
            events.extend(state.apply(data, player, order).unwrap());
        }
    }

    /// Places every pending piece on the first hex the engine accepts,
    /// then each side's set-up works on the first hexes it accepts
    /// (fortifications, real fields, dummies), passing on the optional
    /// rest; returns the orders it took.
    pub fn auto_place(data: &Data, state: &mut GameState) -> Vec<LoggedOrder> {
        let mut orders = Vec::new();
        while let Some(Pending::SetUp { side }) = state.pending.clone() {
            orders.extend(place_pieces(data, state, side));
            if state.pending != Some(Pending::SetUp { side }) {
                continue;
            }
            let item = [
                crate::construction::Item::Fortification,
                crate::construction::Item::RealMinefield,
                crate::construction::Item::DummyMinefield,
            ]
            .into_iter()
            .find_map(|item| {
                state
                    .work_placements(data, side, item)
                    .into_iter()
                    .next()
                    .map(|hex| Order::PlaceWork { item, hex })
            });
            let order = item.unwrap_or(Order::Pass);
            state
                .apply(data, side, order.clone())
                .unwrap_or_else(|e| panic!("{order:?}: {e:?}"));
            orders.push(LoggedOrder {
                player: side,
                order,
            });
        }
        orders
    }

    /// Places `side`'s pending pieces on the first hexes the engine
    /// accepts, then its unattached motorisation points, each quota's
    /// all in its first hex (61.72), while that side is setting up.
    pub fn place_pieces(data: &Data, state: &mut GameState, side: Side) -> Vec<LoggedOrder> {
        let mut orders = place_only_pieces(data, state, side);
        while state.pending == Some(Pending::SetUp { side }) {
            let Some(q) = state
                .motorisation_to_place
                .get(&side)
                .and_then(|qs| qs.first())
            else {
                break;
            };
            let order = Order::PlaceMotorisation {
                hex: q.hexes[0].clone(),
                points: q.points,
            };
            state
                .apply(data, side, order.clone())
                .unwrap_or_else(|e| panic!("{order:?}: {e:?}"));
            orders.push(LoggedOrder {
                player: side,
                order,
            });
        }
        orders
    }

    /// Places `side`'s pending pieces on the first hexes the engine
    /// accepts, while that side is setting up.
    pub fn place_only_pieces(data: &Data, state: &mut GameState, side: Side) -> Vec<LoggedOrder> {
        let mut orders = Vec::new();
        while state.pending == Some(Pending::SetUp { side }) {
            let Some(piece) = state
                .pieces
                .values()
                .find(|p| p.side == side && p.is_pending())
                .cloned()
            else {
                break;
            };
            let mut placed = false;
            for hex in candidates(data, &piece) {
                let order = Order::Place {
                    piece: piece.id.clone(),
                    hex,
                };
                if state.apply(data, side, order.clone()).is_ok() {
                    orders.push(LoggedOrder {
                        player: side,
                        order,
                    });
                    placed = true;
                    break;
                }
            }
            assert!(placed, "no legal hex for {}", piece.id);
        }
        orders
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Phase;
    use crate::order::Order;
    use crate::piece::Location;

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    // 32.8x: without the Air Game the Commonwealth loses every AA unit
    // and AA point; the Italians their AA units (ss, tt, uu), the AA
    // points of emplaced guns (pp) and the heavy AA of artillery that may
    // hold it (kk). Light AA on kk artillery and on other units stays.
    #[test]
    fn anti_air_is_thinned_at_set_up() {
        let data = graziani();
        let state = GameState::with_modules(&data, 1, Modules::ALL).unwrap();
        let old = GameState::new(&data, 1).unwrap();
        let unit = |s: &str| -> PieceId {
            serde_json::from_value(serde_json::json!(format!("unit:{s}"))).unwrap()
        };
        for gone in [
            "cw:15-laa",
            "cw:57-laa",
            "cw:9-haa",
            "it:tobruk-light-aa-bn",
            "it:xvii-anti-air-group",
            "it:vii-coastal-defense-arty-aa-group",
            "it:xv-coastal-def-aa-group",
            "it:benina-aa-battery",
            "it:giariabub-oasis-anti-air-bty",
        ] {
            assert!(old.pieces.contains_key(&unit(gone)), "{gone}");
            assert!(!state.pieces.contains_key(&unit(gone)), "{gone}");
        }
        let aa = |st: &GameState, id: &str| -> Vec<String> {
            st.pieces[&unit(id)]
                .weapons
                .iter()
                .map(|w| w.weapon.clone())
                .filter(|w| w.contains("AA"))
                .collect()
        };
        // Emplaced guns lose all their AA; kk artillery its heavy AA only.
        for id in [
            "it:2nd-tobruk-cd-arty-group",
            "it:4th-tobruk-cd-arty-group",
            "it:201st-artillery-regt",
        ] {
            assert!(!aa(&old, id).is_empty(), "{id}");
            assert!(aa(&state, id).is_empty(), "{id}");
            let lost: u32 = old.pieces[&unit(id)]
                .weapons
                .iter()
                .filter(|w| w.weapon.contains("AA"))
                .map(|w| w.points)
                .sum();
            assert_eq!(
                state.pieces[&unit(id)].toe,
                old.pieces[&unit(id)].toe - lost,
                "{id}"
            );
        }
        for id in ["it:203rd-artillery-regt", "it:saharan-artillery-battery"] {
            assert_eq!(aa(&state, id), aa(&old, id), "{id}");
            assert!(!aa(&state, id).is_empty(), "{id}");
        }
        // The Italian machine-gun battalions share German AA's bb code.
        assert!(state.pieces.contains_key(&unit("it:201st-machinegun-bn")));
        state.check_invariants(&data).unwrap();
    }

    // 60.92, 32.5x: each side starts with its medium truck points as
    // motorisation points, where the deployments stood; light and heavy
    // give none; a game without the module has none.
    #[test]
    fn medium_trucks_become_motorisation_points_where_they_stand() {
        let data = graziani();
        for side in [Side::Axis, Side::Cw] {
            let medium: u32 = data
                .scenario
                .side(side)
                .deployments
                .iter()
                .filter_map(|d| d.trucks)
                .map(|t| t.medium)
                .sum();
            let state = GameState::with_modules(&data, 1, Modules::ALL).unwrap();
            let held: u32 = state.motorisation[&side].values().sum();
            let pending: u32 = state
                .pending_motorisation
                .keys()
                .filter(|id| state.pieces[*id].side == side)
                .map(|id| state.pending_motorisation[id])
                .sum();
            assert_eq!(held + pending, medium, "{side}");
        }
        let state = GameState::with_modules(&data, 1, Modules::ALL).unwrap();
        let axis = &state.motorisation[&Side::Axis];
        assert_eq!(axis["C4120"], 45); // medium 45, heavy 5
        assert_eq!(axis["C4218"], 25); // light and heavy ignored
        let bardia = data.map.place("bardia").unwrap().hex.to_string();
        assert_eq!(axis[&bardia], 20);
        assert_eq!(state.motorisation[&Side::Cw]["C3922"], 15);
        // The Alexandria deployment (E3613 or E3714, the owner's choice)
        // waits for its pieces to be placed.
        assert_eq!(state.pending_motorisation.values().sum::<u32>(), 15);
        assert!(GameState::new(&data, 1).unwrap().motorisation.is_empty());
    }

    // 59.2: the points of a free-placement deployment follow its pieces.
    #[test]
    fn pending_points_land_with_the_piece_placed() {
        let data = graziani();
        let mut state = GameState::with_modules(&data, 1, Modules::ALL).unwrap();
        let piece = state
            .pieces
            .values()
            .find(|p| p.side == Side::Axis && p.is_pending())
            .unwrap()
            .id
            .clone();
        state.pending_motorisation.insert(piece.clone(), 7);
        let at = state.placements(&data, &piece)[0].clone();
        let before = state.motorisation[&Side::Axis]
            .get(&at.to_string())
            .copied()
            .unwrap_or(0);
        state
            .apply(
                &data,
                Side::Axis,
                Order::Place {
                    piece: piece.clone(),
                    hex: at.clone(),
                },
            )
            .unwrap();
        assert!(!state.pending_motorisation.contains_key(&piece));
        assert_eq!(state.motorisation[&Side::Axis][&at.to_string()], before + 7);
    }

    fn pid(s: &str) -> PieceId {
        PieceId::from(cna_data::oa::UnitId::parse(s).unwrap())
    }

    fn hex(s: &str) -> HexId {
        HexId::parse(s).unwrap()
    }

    fn place(piece: &str, hex_id: &str) -> Order {
        Order::Place {
            piece: pid(piece),
            hex: hex(hex_id),
        }
    }

    #[test]
    fn a_new_game_waits_on_the_axis_set_up() {
        let data = graziani();
        let state = GameState::new(&data, 1).unwrap();
        assert_eq!(state.pending, Some(Pending::SetUp { side: Side::Axis }));
        assert_eq!(state.pieces.values().filter(|p| p.is_pending()).count(), 59);
        assert_eq!(state.clock, Clock::start(1));
        assert_eq!(state.to_act(), Some(Side::Axis));
    }

    #[test]
    fn a_new_game_records_the_data_s_rules_commit() {
        // The commit comes with the data; the engine never asks git.
        let mut data = graziani();
        data.rules_commit = "0".repeat(40);
        let state = GameState::new(&data, 1).unwrap();
        assert_eq!(state.rules_commit, data.rules_commit);
    }

    #[test]
    fn a_place_outside_the_placement_area_is_illegal() {
        let data = graziani();
        let mut state = GameState::new(&data, 1).unwrap();
        let before = serde_json::to_string(&state).unwrap();
        // The Saharan Detachment: within 3 hexes of C0716. C0716 itself is
        // in; C0720 is four hexes away; D0101 is another sheet.
        let err = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:saharan-detachment-hq", "C0720"),
            )
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        let err = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:saharan-detachment-hq", "D0101"),
            )
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        // "Anywhere in Libya": an Egyptian hex is out.
        let err = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:xxi-corps-artillery-regt", "D3714"),
            )
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        // A hex not on the map at all.
        let err = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:xxi-corps-artillery-regt", "C9999"),
            )
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        // A piece that is not pending, or not the player's.
        let err = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:63rd-cirene-div-hq", "C4321"),
            )
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        let err = state
            .apply(&data, Side::Axis, place("unit:cw:8-med", "D3714"))
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
        let events = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:saharan-detachment-hq", "C0716"),
            )
            .unwrap();
        assert_eq!(
            events,
            [Event::Placed {
                piece: pid("unit:it:saharan-detachment-hq"),
                hex: hex("C0716")
            }]
        );
        assert_eq!(
            state.pieces[&pid("unit:it:saharan-detachment-hq")].location,
            Location::Hex(hex("C0716"))
        );
        assert_eq!(state.log.len(), 1);
    }

    #[test]
    fn a_place_over_the_stacking_ceiling_is_illegal() {
        let data = graziani();
        let mut state = GameState::new(&data, 1).unwrap();
        // C4218 (clear, ceiling 6) holds the 1st CCNN division with its
        // HQ: 5 SP (9.13). One "anywhere in Libya" battalion (1 SP) fits;
        // a second does not.
        let target = hex("C4218");
        assert_eq!(state.stacked(&data, &target), 5);
        state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:1st-bn-1-arty-rgppmnto", "C4218"),
            )
            .unwrap();
        let before = serde_json::to_string(&state).unwrap();
        let err = state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:2nd-bn-1-arty-rgppmnto", "C4218"),
            )
            .unwrap_err();
        assert_eq!(err.case, "9.14");
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
        // The same battalion onto an empty Libyan hex is fine.
        state
            .apply(
                &data,
                Side::Axis,
                place("unit:it:2nd-bn-1-arty-rgppmnto", "C4219"),
            )
            .unwrap();
    }

    #[test]
    fn not_within_an_enemy_unit_is_checked() {
        let data = graziani();
        let mut state = GameState::new(&data, 1).unwrap();
        // Axis supply units: sheet C, not within 4 hexes of an enemy unit.
        // The Commonwealth starts at C3922 (1 KRRC and others).
        let supply = PieceId::supply(Side::Axis, 16);
        assert!(state.pieces[&supply].is_pending());
        let near = |h: &str| Order::Place {
            piece: supply.clone(),
            hex: hex(h),
        };
        let before = serde_json::to_string(&state).unwrap();
        // The nearest Libyan hex to the Commonwealth: in the area, but
        // within 4 hexes of an enemy unit.
        let libyan_near = data
            .map
            .within(&hex("C3922"), 4)
            .into_iter()
            .find(|h| data.map.country(h) == Some(cna_data::map::Country::Libya))
            .expect("Libya within 4 of C3922");
        let err = state
            .apply(&data, Side::Axis, near(libyan_near.as_str()))
            .unwrap_err();
        assert_eq!(err.case, "59.2");
        assert!(err.reason.contains("enemy"), "{}", err.reason);
        // Egypt is outside the area (the Libyan part of sheet C).
        let err = state.apply(&data, Side::Axis, near("C3922")).unwrap_err();
        assert!(err.reason.contains("outside"), "{}", err.reason);
        let err = state.apply(&data, Side::Axis, near("C3722")).unwrap_err();
        assert_eq!(err.case, "59.2");
        assert!(data.map.within(&hex("C3922"), 4).contains(&hex("C3722")));
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
        // Well clear of every Commonwealth unit (C3410 is Libya, sheet C).
        state.apply(&data, Side::Axis, near("C3410")).unwrap();
    }

    #[test]
    fn a_place_on_a_hex_with_no_ceiling_is_illegal() {
        let data = graziani();
        let mut state = GameState::new(&data, 1).unwrap();
        // Axis units on sheets A or B; A5001's sea has no stacking column
        // (8.37), and is far from the Commonwealth.
        let supply = state
            .pieces
            .values()
            .find(|p| {
                p.side == Side::Axis
                    && matches!(&p.location, Location::Pending(pl)
                        if pl.locators == [cna_data::scenario::Locator::Sheets(vec!['A', 'B'])])
            })
            .expect("an Axis piece for sheets A or B")
            .id
            .clone();
        let sea = data
            .map
            .hexes()
            .find(|h| h.id.sheet() == 'A' && h.terrain.name() == "sea")
            .expect("sea on sheet A")
            .id
            .clone();
        let before = serde_json::to_string(&state).unwrap();
        let err = state
            .apply(
                &data,
                Side::Axis,
                Order::Place {
                    piece: supply,
                    hex: sea,
                },
            )
            .unwrap_err();
        assert_eq!(err.case, "8.37", "{}", err.reason);
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
    }

    fn skipped(events: &[Event]) -> Vec<char> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::PhaseSkipped { clock } => Some(clock.phase.letter()),
                _ => None,
            })
            .collect()
    }

    fn started(events: &[Event]) -> Vec<Clock> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::PhaseStarted { clock } => Some(*clock),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn in_game_turn_one_only_the_axis_declares_initiative() {
        let data = graziani();
        let mut state = test_support::set_up(&data, 3);
        assert_eq!(state.initiative, Some(Side::Axis));
        assert_eq!(state.to_act(), Some(Side::Axis));
        let before = serde_json::to_string(&state).unwrap();
        let err = state
            .apply(
                &data,
                Side::Cw,
                Order::DeclareInitiative { player_a: Side::Cw },
            )
            .unwrap_err();
        assert_eq!(err.case, "5.2");
        let err = state.apply(&data, Side::Axis, Order::Pass).unwrap_err();
        assert_eq!(err.case, "7.1x");
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
        let events = state
            .apply(
                &data,
                Side::Axis,
                Order::DeclareInitiative { player_a: Side::Cw },
            )
            .unwrap();
        assert_eq!(state.player_a, Some(Side::Cw));
        assert_eq!(events[0], Event::InitiativeDeclared { player_a: Side::Cw });
        // Weather in B, then C, D, E skipped, then Player A's phase F.
        assert!(events.iter().any(|e| matches!(e, Event::WeatherSet { .. })));
        assert_eq!(skipped(&events), ['C', 'D', 'E']);
        let f = started(&events);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].phase, Phase::ReserveDesignation);
        assert_eq!(f[0].half, Some(crate::clock::Half::A));
        assert_eq!(state.clock, f[0]);
        assert_eq!(state.to_act(), Some(Side::Cw));
    }

    #[test]
    fn weather_is_rolled_in_phase_b_and_logged() {
        let data = graziani();
        // Seed 3's first weather reading, pinned: the dice are the first
        // two draws after set-up (set-up draws none).
        let mut state = test_support::set_up(&data, 3);
        let mut rng = state.rng.clone();
        let reading = rng.two_dice_sequential();
        let kind = data.weather.roll(1, reading).unwrap();
        let events = state
            .apply(
                &data,
                Side::Axis,
                Order::DeclareInitiative {
                    player_a: Side::Axis,
                },
            )
            .unwrap();
        let dice: Vec<u8> = events
            .iter()
            .filter_map(|e| match e {
                Event::DieRolled { purpose, value } if purpose == "weather" => Some(*value),
                _ => None,
            })
            .collect();
        assert_eq!(dice[..2], [reading / 10, reading % 10]);
        let set = events
            .iter()
            .find_map(|e| match e {
                Event::WeatherSet { weather } => Some(weather.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(set, state.weather);
        match (kind, &set) {
            (cna_data::weather::WeatherKind::Normal, Weather::Normal)
            | (cna_data::weather::WeatherKind::Hot, Weather::Hot) => assert_eq!(dice.len(), 2),
            (cna_data::weather::WeatherKind::Sandstorm, Weather::Sandstorm { sheets })
            | (cna_data::weather::WeatherKind::Rainstorm, Weather::Rainstorm { sheets }) => {
                assert_eq!(dice.len(), 3);
                assert_eq!(sheets, data.weather.storm_sheets(dice[2]).unwrap());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_storm_names_its_sheets() {
        // Search seeds for an autumn storm in GT1 OpStage 1 and pin one.
        let data = graziani();
        let base = test_support::set_up(&data, 0);
        let mut found = None;
        for seed in 0..200u64 {
            let mut rng = GameRng::new(seed);
            let reading = rng.two_dice_sequential();
            if reading >= 55 {
                found = Some(seed);
                break;
            }
        }
        let seed = found.expect("a storm within 200 seeds");
        assert_eq!(seed, 1, "pinned");
        let mut state = base.clone();
        state.rng = GameRng::new(seed);
        state
            .apply(
                &data,
                Side::Axis,
                Order::DeclareInitiative {
                    player_a: Side::Axis,
                },
            )
            .unwrap();
        match &state.weather {
            Weather::Sandstorm { sheets } | Weather::Rainstorm { sheets } => {
                assert!(!sheets.is_empty());
                assert!(sheets.iter().all(|s| ('A'..='E').contains(s)));
            }
            w => panic!("expected a storm, got {w:?}"),
        }
    }

    #[test]
    fn pass_ends_f_and_g_and_the_rest_is_skipped() {
        let data = graziani();
        let mut state = test_support::set_up(&data, 3);
        state
            .apply(
                &data,
                Side::Axis,
                Order::DeclareInitiative {
                    player_a: Side::Axis,
                },
            )
            .unwrap();
        // F: Pass moves to G, movement segment.
        let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
        assert_eq!(skipped(&events), []);
        assert_eq!(state.clock.phase, Phase::MovementCombat);
        assert_eq!(state.clock.segment, Some(crate::clock::Segment::Movement));
        assert_eq!(state.to_act(), Some(Side::Axis));
        // G: with units next to the enemy the combat segment is walked
        // first; from reserve release Pass ends the phase; H, J, K, L
        // are skipped; Player B's F.
        test_support::through_combat(&data, &mut state);
        let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
        assert_eq!(skipped(&events), ['H', 'J', 'K', 'L']);
        assert_eq!(state.clock.phase, Phase::ReserveDesignation);
        assert_eq!(state.clock.half, Some(crate::clock::Half::B));
        assert_eq!(state.to_act(), Some(Side::Cw));
        state.apply(&data, Side::Cw, Order::Pass).unwrap();
        test_support::through_combat(&data, &mut state);
        let events = state.apply(&data, Side::Cw, Order::Pass).unwrap();
        assert_eq!(skipped(&events), ['H', 'J', 'K', 'L']);
        // Then OpStage 2's phase A, the Axis still holding initiative.
        assert_eq!(state.clock.stage, 2);
        assert_eq!(state.clock.phase, Phase::InitiativeDeclaration);
        assert_eq!(state.initiative, Some(Side::Axis));
        assert_eq!(state.to_act(), Some(Side::Axis));
    }

    #[test]
    fn from_game_turn_two_initiative_is_rolled_with_the_ratings() {
        let data = graziani();
        // GT1 OpStage 3, Player B's phase G: the next Pass opens GT2.
        let base = {
            let mut s = test_support::set_up(&data, 0);
            for _ in 0..2 {
                test_support::pass_stage(&data, &mut s);
            }
            while (s.clock.phase, s.clock.half)
                != (Phase::MovementCombat, Some(crate::clock::Half::B))
            {
                if s.clock.phase == Phase::MovementCombat && s.sides_adjacent(&data) {
                    test_support::through_combat(&data, &mut s);
                }
                let player = s.to_act().unwrap();
                let order = if s.clock.phase == Phase::InitiativeDeclaration {
                    Order::DeclareInitiative { player_a: player }
                } else {
                    Order::Pass
                };
                s.apply(&data, player, order).unwrap();
            }
            assert_eq!((s.clock.game_turn, s.clock.stage), (1, 3));
            test_support::through_combat(&data, &mut s);
            s
        };
        // Seeds were searched for a tie on the first pair (Commonwealth 3
        // + die equals Axis 1 + die): seed 2 is the first, pinned.
        let mut tie_seed = None;
        for seed in 0..100u64 {
            let mut rng = GameRng::new(seed);
            if 1 + rng.d6() == 3 + rng.d6() {
                tie_seed = Some(seed);
                break;
            }
        }
        let seed = tie_seed.unwrap();
        assert_eq!(seed, 2, "pinned");
        for seed in [seed, 0] {
            let mut state = base.clone();
            state.rng = GameRng::new(seed);
            let events = state.apply(&data, Side::Cw, Order::Pass).unwrap();
            assert_eq!(state.clock, Clock::start(2));
            let dice: Vec<u8> = events
                .iter()
                .filter_map(|e| match e {
                    Event::DieRolled { purpose, value } if purpose == "initiative" => Some(*value),
                    _ => None,
                })
                .collect();
            let mut rng = GameRng::new(seed);
            let (mut axis, mut cw) = (rng.d6(), rng.d6());
            let mut expect = vec![axis, cw];
            while axis + 1 == cw + 3 {
                axis = rng.d6();
                cw = rng.d6();
                expect.extend([axis, cw]);
            }
            assert_eq!(dice, expect);
            let holder = if axis + 1 > cw + 3 {
                Side::Axis
            } else {
                Side::Cw
            };
            assert_eq!(state.initiative, Some(holder));
            assert!(events.contains(&Event::InitiativeDetermined {
                holder,
                rolled: true
            }));
            assert_eq!(state.to_act(), Some(holder));
        }
    }

    #[test]
    fn the_game_ends_after_game_turn_six() {
        let data = graziani();
        let mut state = test_support::set_up(&data, 11);
        let mut stages = 0;
        assert_eq!(state.over, None);
        while !state.is_over() {
            let events = test_support::pass_stage(&data, &mut state);
            stages += 1;
            if state.is_over() {
                let report = crate::victory::evaluate(&data, &state);
                assert_eq!(events.last(), Some(&Event::GameOver { report }));
            }
        }
        assert_eq!(stages, 18);
        assert_eq!(state.clock, Clock::start(7));
        assert_eq!(state.to_act(), None);
        // The state carries the report (60.8): nobody moved, so nobody
        // holds a level, and every objective was checked.
        let report = state.over.clone().unwrap();
        assert_eq!(report, crate::victory::evaluate(&data, &state));
        assert_eq!((report.axis, report.cw), (None, None));
        assert_eq!(report.checked.len(), 16);
        // Nothing more is legal (60.22), whoever asks.
        let before = serde_json::to_string(&state).unwrap();
        for side in [Side::Axis, Side::Cw] {
            let err = state.apply(&data, side, Order::Pass).unwrap_err();
            assert_eq!(err.case, "60.22");
            let err = state
                .apply(&data, side, Order::DeclareInitiative { player_a: side })
                .unwrap_err();
            assert_eq!(err.case, "60.22");
        }
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
        let json = serde_json::to_string(&state).unwrap();
        let back: GameState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["over"]["checked"].is_array());
    }

    #[test]
    fn play_starts_when_nothing_is_pending() {
        let data = graziani();
        let mut state = GameState::new(&data, 1).unwrap();
        let orders = test_support::auto_place(&data, &mut state);
        assert_eq!(orders.len(), 59);
        assert!(state.pieces.values().all(|p| !p.is_pending()));
        assert_eq!(state.pending, None);
        assert_eq!(state.clock, Clock::start(1));
        assert_eq!(state.clock.phase, Phase::InitiativeDeclaration);
        assert_eq!(state.initiative, Some(Side::Axis));
        assert_eq!(state.to_act(), Some(Side::Axis));
        assert_eq!(state.log.len(), 59);
        // The Axis placed first, then the Commonwealth.
        let first_cw = orders.iter().position(|o| o.player == Side::Cw).unwrap();
        assert!(orders[..first_cw].iter().all(|o| o.player == Side::Axis));
        assert!(orders[first_cw..].iter().all(|o| o.player == Side::Cw));
    }

    #[test]
    fn an_order_from_the_wrong_player_is_illegal_and_changes_nothing() {
        let data = graziani();
        let mut state = GameState::new(&data, 7).unwrap();
        assert_eq!(state.to_act(), Some(Side::Axis));
        let before = serde_json::to_string(&state).unwrap();
        let err = state.apply(&data, Side::Cw, Order::Pass).unwrap_err();
        assert_eq!(err.case, "5.2");
        assert_eq!(serde_json::to_string(&state).unwrap(), before);
        assert!(state.log.is_empty());
    }

    #[test]
    fn a_state_with_pieces_round_trips_through_json() {
        let data = graziani();
        let state = GameState::new(&data, 7).unwrap();
        assert_eq!(state.pieces.len(), 331);
        let json = serde_json::to_string(&state).unwrap();
        let back: GameState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["scenario"], "grazianis-offensive");
        assert_eq!(v["rules_commit"].as_str().unwrap().len(), 40);
        assert_eq!(v["ruleset"]["R-001"], 1);
        assert_eq!(v["rng"]["seed"], 7);
    }
}
