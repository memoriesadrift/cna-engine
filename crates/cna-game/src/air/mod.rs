//! The Air Game (SPI §33–46) as played with abstract logistics (§47):
//! the `air_game` module. Aircraft, squadrons, SGSUs and air facilities;
//! set-up (60.x); the Land Support Air Phase of each OpStage (33.0),
//! whose missions both sides commit in secret; and tactical maintenance
//! (38.x). Slices 1 and 2 of the Air Game: no air combat, no flak and no
//! strategic air war yet (`NOT_SIMULATED.md`).

mod ashore;
mod airdrop;
mod airlift;
mod malta_extras;
mod offmap;
mod tripoli;
mod combat;
mod effects;
mod flak;
pub mod flight;
mod ground;
mod joint;
mod maintenance;
mod malta;
mod mission;
mod reinforce;
pub(crate) mod setup;
mod strategic;
pub(crate) mod view;

mod mediterranean;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod tests_ashore;
#[cfg(test)]
mod tests_combat;
#[cfg(test)]
mod tests_ground;
#[cfg(test)]
mod tests_joint;
#[cfg(test)]
mod tests_reinforce;
#[cfg(test)]
mod tests_review;
#[cfg(test)]
mod tests_rules2;
#[cfg(test)]
mod tests_scenarios;
#[cfg(test)]
mod tests_strategic;

pub use combat::{Abort, Intercept, Scramble, Sky, air_path};
pub use effects::PinLevel;
pub use ground::Port;
pub use joint::FacilityStores;
pub use malta::Raid;
pub use reinforce::OwedWithdrawal;
pub use strategic::{Convoy, DEPOT_AMMO, DEPOT_FUEL, lane_distance};

use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::PieceId;
use crate::state::{GameState, Modules, Pending};
use cna_data::air::{AircraftClass, AircraftType, FacilityType};
use cna_data::map::HexId;
use cna_data::oa::Nation;
use cna_data::scenario::Side;
use cna_data::time::GameTime;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The scenarios and campaigns whose air set-up is built.
pub const SUPPORTED_SCENARIOS: [&str; 9] = [
    "grazianis-offensive",
    "rommels-arrival",
    "operation-crusader",
    "the-last-chance",
    "italian-campaign",
    "desert-fox-campaign",
    "short-campaign-game",
    "the-long-retreat",
    "campaign-game",
];

/// Refuses `air_game` where it is not built: without a supply system
/// (§47's `abstract_supply`, or the Logistics Game it stands in for,
/// 33.0), or in a scenario with no air set-up.
pub(crate) fn check_modules(data: &Data, modules: Modules) -> anyhow::Result<()> {
    if !modules.air_game {
        return Ok(());
    }
    anyhow::ensure!(
        modules.abstract_supply || modules.logistics_game,
        "33.0: air_game is played with abstract logistics (§47), which needs abstract_supply, \
         or with the Logistics Game"
    );
    anyhow::ensure!(
        SUPPORTED_SCENARIOS.contains(&data.slug()),
        "33.0: air_game is not built for {}: no air set-up is known for it",
        data.slug()
    );
    Ok(())
}

/// Where an air facility is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Site {
    /// On the map.
    Hex(HexId),
    /// Off it: a place or box of the Air Distance Chart, a Commonwealth
    /// base beyond map E (36.5), or `malta`.
    Away(String),
}

impl Site {
    pub fn hex(&self) -> Option<&HexId> {
        match self {
            Site::Hex(h) => Some(h),
            Site::Away(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facility {
    /// Who holds it now (36.15).
    pub side: Side,
    pub name: String,
    pub kind: FacilityType,
    pub at: Site,
    /// Squadrons it can ready or fly in an OpStage (36.11, 37.24); 0 is
    /// destroyed (36.14).
    pub level: u32,
    /// The squadrons that have used that capacity this OpStage.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub busy: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Squadron {
    pub side: Side,
    pub nation: Nation,
    /// Pilots by rating (34.23, 35.24).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pilots: BTreeMap<u8, u32>,
    /// Its one refit roll of this OpStage is made (38.34).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refit_tried: bool,
    /// Planes of it that have flown this OpStage, against its ready
    /// capacity (35.23, 35.26).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sorties: u32,
}

/// A Squadron Ground Support Unit (35.1x): a squadron's base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sgsu {
    pub side: Side,
    pub facility: String,
    pub squadron: Option<String>,
    /// Planes it has refuelled, armed and refitted this OpStage, each
    /// limited to its full complement (38.22–38.25).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refuelled: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub armed: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refitted: u32,
    /// Where it stands when it is at no facility (35.12); `facility` is
    /// empty then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<HexId>,
    /// Driven this OpStage.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    /// What its owner has it do when the enemy comes (35.12); none, the
    /// nearest safety.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Fallback>,
}

/// A ground crew's standing order for when an enemy combat unit comes
/// next to it (35.12: it may react).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fallback {
    /// Stay: it is lost only when the enemy enters its hex.
    Hold,
    /// Drive there, if it can and it is clear; else to the nearest safety.
    To(HexId),
}

/// Where a side's spare fighters go once every defender is covered
/// (45.23).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Surplus {
    /// On the defender with the lowest TacAir rating.
    #[default]
    Weakest,
    Strongest,
    /// One more to each in turn, the weakest first.
    Spread,
}

/// How its spare fighters go at screened planes (45.32, 45.33).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Screened {
    /// One to each in turn, the weakest first.
    #[default]
    Spread,
    /// All on the weakest.
    Concentrate,
    /// Not at all, after a fight with fighters (45.31).
    Leave,
}

/// A side's standing choices as attacker in air combat. The defender's
/// pilots are not known to it (45.22).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tactics {
    #[serde(default)]
    pub surplus: Surplus,
    #[serde(default)]
    pub screened: Screened,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// What has become of an aircraft. Records are never removed, so every
/// plane a scenario gives is accounted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Condition {
    Active,
    /// Crash-landed and repairable: back at the start of the next
    /// OpStage (37.23).
    Down,
    Destroyed,
    /// Taken on the ground (35.27).
    Captured,
    /// Sent out of the theatre (34.85).
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aircraft {
    pub type_id: String,
    pub squadron: String,
    pub facility: String,
    pub condition: Condition,
    pub refitted: bool,
    pub fuelled: bool,
    pub armed: bool,
    /// A repaired plane flies no sooner than this stage (45.62).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub until: u32,
    /// Limped back from being shot down: the stores and fuel of its
    /// repair are still to be paid (45.62, 45.64).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owes_repair: bool,
}

/// A pilot who survived a crash landing and is on the way back (37.23).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovering {
    pub squadron: String,
    pub rating: u8,
    /// The first stage, counted from the game's first, he may fly.
    pub until: u32,
}

/// A target of a bombing mission (41.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BombTarget {
    /// Pin units (41.31). The bombing player names which first (12.23);
    /// the engine fills any remainder.
    Troops {
        hex: HexId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        units: Vec<PieceId>,
    },
    /// Motorisation points (41.32, 47.5).
    Trucks { hex: HexId },
    /// Supply units (41.35).
    Dump { hex: HexId },
    /// An air facility (41.36).
    Facility { facility: String },
    /// A fortification or major city (41.37).
    Fortification { hex: HexId },
    /// A Commonwealth ship (41.34).
    Ship { ship: PieceId },
    /// A port's efficiency (41.39B).
    Port { hex: HexId },
    /// Mines laid in a port (41.39A).
    Mine { hex: HexId },
    /// A road hex (41.38).
    Road { hex: HexId },
    /// A railway hex (41.38).
    Railway { hex: HexId },
    /// The anti-aircraft guns in a hex (41.33).
    Flak { hex: HexId },
    /// The port in a Tripoli or Tunisia box, by the box (41.81, 41.83).
    BoxPort { facility: String },
}

/// A target of a strafing mission (40.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StrafeTarget {
    Infantry {
        hex: HexId,
    },
    Trucks {
        hex: HexId,
    },
    Dump {
        hex: HexId,
    },
    /// A water pipeline hex (40.67).
    Pipeline {
        hex: HexId,
    },
    /// Aircraft on the ground at a facility.
    Aircraft {
        facility: String,
    },
    /// A port, adding to a bombing raid on it (40.66).
    Port {
        hex: HexId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mission {
    /// To another friendly facility, at double range (42.1).
    Transfer {
        to: String,
    },
    Bomb {
        target: BombTarget,
    },
    Strafe {
        target: StrafeTarget,
    },
    /// Over a hex with enemy units (42.2).
    Recon {
        hex: HexId,
    },
    /// Carry a unit to a friendly facility (42.3).
    Transport {
        to: String,
        unit: PieceId,
    },
    /// Combat air patrol over a hex (40.2x).
    Cap {
        hex: HexId,
        #[serde(default)]
        offensive: bool,
    },
    /// Fighters drawing the guns' fire (40.7x).
    FlakSuppression {
        hex: HexId,
    },
    /// Looking for the convoy in a lane (42.5).
    ConvoyRecon {
        lane: u8,
    },
    /// Combat air patrol over a convoy lane (41.63).
    ConvoyCap {
        lane: u8,
    },
    /// Bombing the convoy found in a lane (41.6, 41.7).
    ConvoyBomb {
        lane: u8,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        torpedoes: bool,
    },
    /// Drop an airborne unit into a hex from the field it stands at
    /// (42.4).
    Airdrop {
        hex: HexId,
        unit: PieceId,
    },
    /// Drop Ammunition and Stores (42.46).
    SupplyDrop {
        hex: HexId,
        load: crate::logistics::Stock,
    },
    /// Fighters drawing the fire of a convoy's guns (41.65 E, 40.7).
    ConvoySuppress {
        lane: u8,
    },
    /// Combat air patrol over Malta, either side's (44.0).
    MaltaCap,
    /// Fly supply points from the dumps at the field to another (42.3),
    /// in a game with the Logistics Game.
    Supply {
        to: String,
        load: crate::logistics::Stock,
    },
    /// Axis fighters over a Tripoli or Tunisia box, covering every target
    /// in it (41.85).
    BoxCap {
        facility: String,
    },
}

/// `count` planes of one squadron from one facility on one mission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sortie {
    pub squadron: String,
    pub from: String,
    pub count: u32,
    pub mission: Mission,
    /// Flown after the day's missions (39.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub night: bool,
}

/// Everything a player can tell the Air Game. `Order::Pass` means
/// "nothing more" in every air step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AirOrder {
    /// Set-up: a squadron, its planes and SGSU, to a facility (59.33,
    /// 59.35).
    Base {
        squadron: String,
        facility: String,
    },
    /// Set-up: move `count` pilots of one rating between fighter
    /// squadrons (59.34).
    Pilots {
        from: String,
        to: String,
        rating: u8,
        count: u32,
    },
    /// The Land Support Air Phase's missions, committed in secret (39.x).
    Fly {
        sorties: Vec<Sortie>,
    },
    /// Strategic air planning (41.65 A, B): the squadrons held for
    /// strategic missions this Game-Turn, and their convoy
    /// reconnaissance.
    Plan {
        #[serde(default)]
        squadrons: BTreeSet<String>,
        #[serde(default)]
        recon: Vec<Sortie>,
        /// The Axis's availability level for a raid on Malta (44.24).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raid: Option<u8>,
    },
    /// Tactical maintenance (38.x) of one squadron's planes, by the SGSUs
    /// where they stand.
    Refuel {
        squadron: String,
    },
    Arm {
        squadron: String,
    },
    Refit {
        squadron: String,
    },
    /// All the maintenance that can be done, squadron by squadron.
    MaintainAll,
    /// What a side does about the missions it can see in the air: its
    /// patrols' interceptions and its scrambles (40.27, 40.3x).
    Respond {
        #[serde(default)]
        intercepts: Vec<Intercept>,
        #[serde(default)]
        scrambles: Vec<Scramble>,
    },
    /// Where it asks to fight, and which missions it turns back (45.14,
    /// 39.3).
    Engage {
        #[serde(default)]
        fight: Vec<HexId>,
        #[serde(default)]
        abort: Vec<Abort>,
    },
    /// How this side's fighters are allocated when they attack (45.2,
    /// 45.3): it stands until changed.
    Tactics(Tactics),
    /// Ammunition this side's guns leave in each supply unit rather than
    /// fire it at aircraft (46.27, 47.21): it stands until changed.
    FlakReserve {
        ammo: u32,
    },
    /// Where this side's aircraft reinforcements land (34.81); none, the
    /// engine's choice. It stands until changed.
    ArrivalBase {
        #[serde(default)]
        facility: Option<String>,
    },
    /// The squadrons to leave first when the chart next withdraws (34.85):
    /// it stands until changed.
    NominateWithdrawal {
        squadrons: BTreeSet<String>,
    },
    /// Call in a ground crew (34.82).
    CallSgsu {
        facility: String,
    },
    /// What a ground crew does when the enemy comes (35.12).
    Fallback {
        sgsu: String,
        #[serde(default)]
        to: Option<Fallback>,
    },
    /// One waiting anti-aircraft replacement point of the Commonwealth's
    /// goes to Malta's guns (44.18).
    MaltaGuns {
        item: String,
    },
    /// Planes moved between Malta's fields without flying (44.15).
    MaltaMove {
        squadron: String,
        from: String,
        to: String,
        count: u32,
    },
    /// A truck convoy in a ground crew's hex becomes its first-line
    /// transport, or stops being it (35.15).
    CrewTrucks {
        sgsu: String,
        convoy: PieceId,
        attach: bool,
    },
    /// An SGSU drives, in the truck convoy phase (35.12).
    MoveSgsu {
        sgsu: String,
        to: HexId,
    },
    /// A raider attacks a facility, or its planes (27.53, 27.54).
    Raid {
        raider: PieceId,
        facility: String,
        #[serde(default)]
        planes: bool,
    },
}

/// The step of the air phase a side is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AirStep {
    /// Sealed, once a Game-Turn: which squadrons fly strategic missions,
    /// and the convoy reconnaissance (41.65).
    Strategic,
    /// Sealed: cover and strikes over the convoy lanes.
    Convoy,
    /// Both sides commit missions in secret.
    Missions,
    /// Sealed: interception and scramble, once the missions are up.
    Respond,
    /// Sealed: whether to fight, and aborts.
    Engage,
    /// Tactical maintenance, one side at a time.
    Maintenance,
}

/// What the Air Game did. Public events name only what both sides would
/// see from the ground; the rest go to their own side (3.61).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AirEvent {
    Based {
        side: Side,
        squadron: String,
        facility: String,
    },
    SetUpConfirmed {
        side: Side,
    },
    /// A side's missions are in; not what they are.
    Committed {
        side: Side,
    },
    Transferred {
        side: Side,
        squadron: String,
        from: String,
        to: String,
        planes: u32,
    },
    Bombed {
        side: Side,
        hex: Option<HexId>,
        target: String,
        points: u32,
        reading: u8,
        result: String,
    },
    Strafed {
        side: Side,
        hex: Option<HexId>,
        target: String,
        points: u32,
        reading: u8,
        result: u32,
    },
    /// What a reconnaissance learned: each unit's type and TOE strength
    /// (42.24), never its name.
    Reconnoitred {
        side: Side,
        hex: HexId,
        found: Vec<(String, u32)>,
    },
    Serviced {
        side: Side,
        squadron: String,
        service: String,
        planes: u32,
        reading: Option<u8>,
    },
    CrashLanded {
        side: Side,
        squadron: String,
        planes_saved: u32,
        planes_lost: u32,
        pilots_lost: u32,
    },
    EmergencyFlight {
        side: Side,
        facility: String,
        escaped: u32,
        caught: u32,
    },
    /// A bombed road or railway hex rebuilt (24.5x, 24.6x).
    Repaired {
        side: Side,
        hex: HexId,
        railway: bool,
    },
    /// An SGSU drove, or reacted away from the enemy (35.12).
    SgsuMoved {
        side: Side,
        sgsu: String,
        to: HexId,
    },
    /// An SGSU caught was eliminated, its planes captured (35.27).
    SgsuLost {
        side: Side,
        sgsu: String,
        planes: u32,
    },
    /// A unit flown to a facility (42.3).
    Carried {
        side: Side,
        unit: PieceId,
        to: HexId,
    },
    /// A desert raid on an air facility (27.53, 27.54).
    Raided {
        side: Side,
        raider: PieceId,
        facility: String,
        die: u8,
        levels: u32,
        planes: u32,
        raider_lost: bool,
    },
    /// An air combat; `side` attacks (45.16).
    Dogfight {
        side: Side,
        hex: HexId,
    },
    /// A plane brought down, by fighters or flak.
    ShotDown {
        side: Side,
        aircraft: String,
        cause: String,
    },
    /// An enemy mission met on its way (40.27).
    Intercepted {
        side: Side,
        hex: HexId,
    },
    Scrambled {
        side: Side,
        squadron: String,
        hex: HexId,
        success: bool,
    },
    Aborted {
        side: Side,
        squadron: String,
        hex: HexId,
        allowed: bool,
    },
    /// Neither side would fight, and every mission there went home
    /// (45.14).
    Cancelled {
        hex: HexId,
    },
    /// Anti-aircraft fire; `side` fired. Its strength is not told.
    Flak {
        side: Side,
        hex: HexId,
        destroyed: u32,
        aborted: u32,
    },
    /// A facility has been occupied (36.15); `side` is who lost it.
    Overrun {
        side: Side,
        facility: String,
    },
    /// Convoy reconnaissance over a lane: whether there is a convoy
    /// (42.53).
    Scouted {
        side: Side,
        lane: u8,
        found: bool,
    },
    /// What a successful reconnaissance learns (47.63), its side's only.
    ConvoySighted {
        side: Side,
        lane: u8,
        supply: u32,
        depots: u32,
        motorisation: u32,
    },
    /// The attack and its result, which is all the Commonwealth learns
    /// (R-144).
    ConvoyStruck {
        side: Side,
        lane: u8,
        bomb_points: u32,
        reading: u32,
        percent: u32,
    },
    /// What the Axis lost by it (47.65, R-127).
    ConvoyLost {
        side: Side,
        lane: u8,
        supply: u32,
        depots: u32,
        motorisation: u32,
    },
    /// The raid's level and what its two dice gave (44.25).
    MaltaLevel {
        side: Side,
        level: u8,
        dice: u8,
        in_play: u32,
        outside: u32,
    },
    MaltaRaided {
        side: Side,
        facilities: Vec<String>,
    },
    MaltaFlak {
        side: Side,
        facility: String,
        destroyed: u32,
        aborted: u32,
    },
    /// A Maltese field's level after construction (44.13).
    /// Supplies flown in, and what went down with transports lost on the
    /// way (42.3).
    Airlifted {
        side: Side,
        from: String,
        to: String,
        stock: crate::logistics::Stock,
        lost: crate::logistics::Stock,
    },
    /// The printed guns of a Tripoli or Tunisia box fired (41.85).
    BoxFlak {
        side: Side,
        facility: String,
        destroyed: u32,
        aborted: u32,
    },
    MaltaBuilt {
        side: Side,
        facility: String,
        level: u32,
    },
    /// Aircraft arrived from the schedule (34.84).
    Reinforced {
        side: Side,
        squadron: String,
        facility: String,
        planes: u32,
    },
    /// A ground crew arrived (34.82).
    SgsuArrived {
        side: Side,
        sgsu: String,
        facility: String,
    },
    /// A rated pilot arrived (34.83).
    PilotArrived {
        side: Side,
        squadron: String,
        rating: u8,
    },
    /// A squadron left the theatre (34.85).
    Withdrawn {
        side: Side,
        squadron: String,
        planes: u32,
        pilots: u32,
    },
    /// Supplies a ground crew or facility used (36.17, 38.x).
    Drawn {
        side: Side,
        facility: String,
        stock: crate::logistics::Stock,
    },
    /// A ground crew left short (35.14).
    Unsupplied {
        side: Side,
        sgsu: String,
    },
    /// Truck Points destroyed from the air (41.32).
    TrucksDestroyed {
        side: Side,
        piece: PieceId,
        points: u32,
    },
    /// A convoy's own anti-aircraft fire (56.16); `side` fired.
    ConvoyFlak {
        side: Side,
        lane: u8,
        destroyed: u32,
        aborted: u32,
    },
    /// The tonnage a successful reconnaissance finds (42.53), the
    /// scout's side's only.
    ConvoyWeighed {
        side: Side,
        lane: u8,
        tons: u32,
    },
    /// What the Axis lost of a tonnage convoy (41.67).
    ConvoyCargoLost {
        side: Side,
        lane: u8,
        stock: crate::logistics::Stock,
        trucks: crate::logistics::TruckPoints,
    },
    /// Motorisation points landed (47.53).
    Motorised {
        side: Side,
        points: u32,
        at: String,
    },
}

impl AirEvent {
    pub fn side(&self) -> Side {
        match self {
            AirEvent::Based { side, .. }
            | AirEvent::SetUpConfirmed { side }
            | AirEvent::Committed { side }
            | AirEvent::Transferred { side, .. }
            | AirEvent::Bombed { side, .. }
            | AirEvent::Strafed { side, .. }
            | AirEvent::Reconnoitred { side, .. }
            | AirEvent::Serviced { side, .. }
            | AirEvent::CrashLanded { side, .. }
            | AirEvent::EmergencyFlight { side, .. }
            | AirEvent::Overrun { side, .. }
            | AirEvent::Repaired { side, .. }
            | AirEvent::SgsuMoved { side, .. }
            | AirEvent::SgsuLost { side, .. }
            | AirEvent::Carried { side, .. }
            | AirEvent::Raided { side, .. }
            | AirEvent::Dogfight { side, .. }
            | AirEvent::ShotDown { side, .. }
            | AirEvent::Intercepted { side, .. }
            | AirEvent::Scrambled { side, .. }
            | AirEvent::Aborted { side, .. }
            | AirEvent::Flak { side, .. }
            | AirEvent::Scouted { side, .. }
            | AirEvent::ConvoySighted { side, .. }
            | AirEvent::ConvoyStruck { side, .. }
            | AirEvent::ConvoyLost { side, .. }
            | AirEvent::Motorised { side, .. }
            | AirEvent::ConvoyFlak { side, .. }
            | AirEvent::Drawn { side, .. }
            | AirEvent::Unsupplied { side, .. }
            | AirEvent::TrucksDestroyed { side, .. }
            | AirEvent::ConvoyWeighed { side, .. }
            | AirEvent::ConvoyCargoLost { side, .. }
            | AirEvent::Reinforced { side, .. }
            | AirEvent::SgsuArrived { side, .. }
            | AirEvent::PilotArrived { side, .. }
            | AirEvent::Withdrawn { side, .. }
            | AirEvent::MaltaLevel { side, .. }
            | AirEvent::MaltaRaided { side, .. }
            | AirEvent::MaltaFlak { side, .. }
            | AirEvent::BoxFlak { side, .. }
            | AirEvent::Airlifted { side, .. }
            | AirEvent::MaltaBuilt { side, .. } => *side,
            AirEvent::Cancelled { .. } => Side::Axis,
        }
    }

    /// Whether the enemy sees it too.
    pub fn is_public(&self) -> bool {
        matches!(
            self,
            AirEvent::SetUpConfirmed { .. }
                | AirEvent::Committed { .. }
                | AirEvent::Bombed { .. }
                | AirEvent::Strafed { .. }
                | AirEvent::Overrun { .. }
                | AirEvent::Repaired { .. }
                | AirEvent::SgsuLost { .. }
                | AirEvent::Raided { .. }
                | AirEvent::Dogfight { .. }
                | AirEvent::ShotDown { .. }
                | AirEvent::Intercepted { .. }
                | AirEvent::Cancelled { .. }
                | AirEvent::Flak { .. }
                | AirEvent::Scouted { .. }
                | AirEvent::ConvoyStruck { .. }
                | AirEvent::ConvoyFlak { .. }
                | AirEvent::MaltaRaided { .. }
                | AirEvent::MaltaFlak { .. }
                | AirEvent::BoxFlak { .. }
        )
    }
}

/// The Air Game's part of a game's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AirState {
    pub facilities: BTreeMap<String, Facility>,
    pub squadrons: BTreeMap<String, Squadron>,
    pub sgsus: BTreeMap<String, Sgsu>,
    pub aircraft: BTreeMap<u32, Aircraft>,
    /// Sides still to confirm their air set-up.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unconfirmed: BTreeSet<Side>,
    /// The first OpStage a side may refit (59.36, 60.32).
    pub refit_from: BTreeMap<Side, GameTime>,
    /// The last OpStage whose air phase has opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_opened: Option<GameTime>,
    /// Committed missions, secret until both sides have answered.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub committed: BTreeMap<Side, Vec<Sortie>>,
    /// Units pinned by bombing for this OpStage (41.9).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pinned: BTreeSet<PieceId>,
    /// Fortifications bombing has already lowered this OpStage (41.37).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub forts_hit: BTreeSet<HexId>,
    /// Facilities that have made their emergency flight this OpStage.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub scrambled_out: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovering: Vec<Recovering>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pilots_lost: BTreeMap<Side, u32>,
    /// The missions in the air, between launch and return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<Sky>,
    /// Units flown this OpStage, which move no further (42.34).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub flown_in: BTreeSet<PieceId>,
    /// Facilities raided this Game-Turn, and whether for their planes
    /// (27.53, 27.54).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub raided: BTreeSet<(String, bool)>,
    /// What bombing and mining have done to ports (41.39).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ports: BTreeMap<HexId, Port>,
    /// Road hexes bombed out, tracks until rebuilt (24.52).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub roads_cut: BTreeSet<HexId>,
    /// Railway hexes destroyed (24.66).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rail_cut: BTreeSet<HexId>,
    /// What bombing has done to the ports of the Tripoli and Tunisia
    /// boxes (41.83), by port.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub box_ports: BTreeMap<String, Port>,
    /// Supplies set down by air this stage, to be distributed in the
    /// next Organisation Phase (42.35).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub freight_down: Vec<(Side, HexId, crate::logistics::Stock)>,
    /// The month a replacement point last went to Malta (44.18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub malta_diverted: Option<(u16, u8)>,
    /// Truck convoys serving as a ground crew's first-line transport
    /// (35.15).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub crew_trucks: BTreeMap<PieceId, String>,
    /// The stage, from the game's first, in which each unit was last
    /// airdropped (42.47, 42.48).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dropped: BTreeMap<PieceId, u32>,
    /// Malta's anti-aircraft points (60.46); they fire from slice 3.
    pub malta_aa: u32,
    /// Each side's choices as attacker, its own secret (45.23, 45.33).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tactics: BTreeMap<Side, Tactics>,
    /// The Game-Turn whose reinforcements have arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reinforced_turn: Option<u8>,
    /// Aircraft and rated pilots added by reinforcement, and pilots taken
    /// by withdrawal, so that every one is accounted for.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reinforced: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pilots_arrived: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pilots_withdrawn: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marseille: bool,
    /// Each side's chosen arrival base (34.81), its own secret.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arrival_base: BTreeMap<Side, String>,
    /// Squadrons the Commonwealth would see go first (34.85), its secret.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub withdraw_named: BTreeSet<String>,
    /// Squadron withdrawals not yet met for want of planes in reach
    /// (34.85), taken as soon as there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owed: Vec<OwedWithdrawal>,
    /// Ground crews called and due in the next Naval Convoy Arrival
    /// Phase (34.82), by side and facility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub called: Vec<(Side, String)>,
    /// Ground crews lost to the enemy, by side and Game-Turn (34.82).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sgsus_lost: Vec<(Side, u8)>,
    /// What each side's guns keep back from anti-aircraft fire (47.21),
    /// its own secret.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub flak_reserve: BTreeMap<Side, u32>,
    /// Squadrons held for strategic missions this Game-Turn (41.65).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub strategic: BTreeSet<String>,
    /// The Axis convoys at sea this Game-Turn, by lane (47.6), its own
    /// secret.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub convoys: Vec<Convoy>,
    /// Lanes where reconnaissance has found a convoy (41.64).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub found: BTreeSet<u8>,
    /// Supply units that arrived as depots (47.14).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub depots: BTreeSet<PieceId>,
    /// Motorisation points planned and on their way (47.53).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trucks_due: Vec<(Side, u8, u32)>,
    /// This Game-Turn's raid on Malta, the Axis's secret until flown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raid: Option<Raid>,
    /// Air facility supplies and trucks still to be placed (59.52).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores_due: Vec<joint::FacilityStores>,
    /// Ground crews left short of their own supplies (35.14).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unsupplied: BTreeSet<String>,
    /// Ground crews yet to draw this Game-Turn's Store Point.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub stores_owed: BTreeSet<String>,
    /// The strategic air stage waits for the Axis's convoy plan (48.0).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strategic_due: bool,
    /// How often each availability level has been used (44.24).
    #[serde(default, skip_serializing_if = "unused")]
    pub levels_used: [u8; 4],
}

fn unused(levels: &[u8; 4]) -> bool {
    *levels == [0; 4]
}

impl AirState {
    /// A squadron's ready and full complement (35.23, E-039).
    pub fn complement(nation: Nation, turn: u8) -> (u32, u32) {
        match nation {
            Nation::It => (9, 12),
            Nation::De => (12, 16),
            // 12+4 until June 1941, then 18+6 (R-193).
            _ if turn < JULY_1941 => (12, 16),
            _ => (18, 24),
        }
    }

    pub fn flyable(
        &self,
        squadron: &str,
        facility: &str,
    ) -> impl Iterator<Item = (&u32, &Aircraft)> {
        self.aircraft.iter().filter(move |(_, a)| {
            a.condition == Condition::Active && a.squadron == squadron && a.facility == facility
        })
    }

    /// The pilots a squadron can still put up this OpStage.
    pub fn pilots_of(&self, squadron: &str) -> u32 {
        self.squadrons
            .get(squadron)
            .map_or(0, |s| s.pilots.values().sum())
    }

    /// Whether `squadron` may use `facility`'s capacity now (37.24).
    pub fn has_room(&self, facility: &str, squadron: &str) -> bool {
        self.facilities.get(facility).is_some_and(|f| {
            f.level > 0 && (f.busy.contains(squadron) || (f.busy.len() as u32) < f.level)
        })
    }
}

/// The Game-Turn July 1941 begins (June I is Game-Turn 35).
const JULY_1941: u8 = 39;

impl GameState {
    pub(crate) fn air_ref(&self) -> &AirState {
        self.air.as_deref().expect("an Air Game")
    }

    pub(crate) fn air_mut(&mut self) -> &mut AirState {
        self.air.as_deref_mut().expect("an Air Game")
    }

    pub(crate) fn air_type<'d>(&self, data: &'d Data, id: u32) -> &'d AircraftType {
        &data.air.types[&self.air_ref().aircraft[&id].type_id]
    }

    pub(crate) fn squadron_class(&self, data: &Data, squadron: &str) -> AircraftClass {
        self.air_ref()
            .aircraft
            .values()
            .find(|a| a.squadron == squadron)
            .map_or(AircraftClass::Bomber, |a| data.air.types[&a.type_id].class)
    }

    /// Whether `side` still owes its air set-up and nothing else at it.
    pub(crate) fn air_unconfirmed(&self, side: Side) -> bool {
        self.air
            .as_ref()
            .is_some_and(|a| a.unconfirmed.contains(&side))
    }

    /// Whether a `Pass` at set-up confirms `side`'s air set-up: its land
    /// set-up is finished.
    pub(crate) fn air_confirm_due(&self, data: &Data, side: Side) -> bool {
        self.air_unconfirmed(side)
            && self.pending == Some(Pending::SetUp { side })
            && !self
                .pieces
                .values()
                .any(|p| p.side == side && p.is_pending())
            && !self.motorisation_to_place.contains_key(&side)
            && !self.works_required(data, side)
    }

    /// Opens this OpStage's Land Support Air Phase (33.0) if it has not
    /// run: true when a player must now answer.
    pub(crate) fn open_air_phase(&mut self) -> bool {
        let now = GameTime::new(self.clock.game_turn, self.clock.stage);
        if self.air.is_none() || self.air_ref().phase_opened == Some(now) {
            return false;
        }
        self.air_mut().phase_opened = Some(now);
        self.air_sandstorm();
        let waiting = self.air_sides();
        if !waiting.is_empty() {
            self.pending = Some(Pending::Air {
                step: AirStep::Missions,
                waiting,
            });
            return true;
        }
        false
    }

    /// The sides with aircraft left. Both air steps ask exactly these, so
    /// who is asked says nothing of what their planes can do (3.61).
    pub(super) fn air_sides(&self) -> Vec<Side> {
        let air = self.air_ref();
        [Side::Axis, Side::Cw]
            .into_iter()
            .filter(|&side| {
                air.aircraft.values().any(|a| {
                    a.condition == Condition::Active && air.squadrons[&a.squadron].side == side
                })
            })
            .collect()
    }

    /// Asks for tactical maintenance: none in a scenario's first OpStage
    /// (59.36).
    fn open_maintenance(&mut self, data: &Data) -> bool {
        let now = GameTime::new(self.clock.game_turn, self.clock.stage);
        self.air_pay_repairs(data);
        let waiting = self.air_sides();
        if now <= data.scenario.start || waiting.is_empty() {
            return false;
        }
        self.pending = Some(Pending::Air {
            step: AirStep::Maintenance,
            waiting,
        });
        true
    }

    /// The new OpStage's bookkeeping.
    pub(crate) fn air_start_stage(&mut self) {
        let stage = self.clock.stage;
        let now = self.air_now_stage();
        let Some(air) = self.air.as_deref_mut() else {
            return;
        };
        for a in air.aircraft.values_mut() {
            if a.condition == Condition::Down && a.until <= now && !a.owes_repair {
                a.condition = Condition::Active;
                a.refitted = false;
            }
        }
        for s in air.squadrons.values_mut() {
            s.refit_tried = false;
            s.sorties = 0;
        }
        for g in air.sgsus.values_mut() {
            g.refuelled = 0;
            g.armed = 0;
            g.refitted = 0;
        }
        for f in air.facilities.values_mut() {
            f.busy.clear();
        }
        air.recover_ports();
        air.flown_in.clear();
        self.air_distribute_freight();
        let air = self.air_mut();
        if stage == 1 {
            air.raided.clear();
        }
        for g in air.sgsus.values_mut() {
            g.moved = false;
        }
        air.pinned.clear();
        air.forts_hit.clear();
        air.scrambled_out.clear();
        let back: Vec<Recovering> = air
            .recovering
            .iter()
            .filter(|r| r.until <= now)
            .cloned()
            .collect();
        air.recovering.retain(|r| r.until > now);
        for r in back {
            if let Some(s) = air.squadrons.get_mut(&r.squadron) {
                *s.pilots.entry(r.rating).or_default() += 1;
            }
        }
    }

    /// Any air order, and `Pass` while an air step is pending.
    /// The air orders given outside the air phase.
    pub(crate) fn air_now(
        &mut self,
        data: &Data,
        player: Side,
        order: &AirOrder,
    ) -> Result<Vec<Event>, Illegal> {
        if self.air.is_none() {
            return Err(Illegal::new("33.0", "this game has no Air Game"));
        }
        match order {
            AirOrder::Tactics(t) => {
                self.air_mut().tactics.insert(player, *t);
                Ok(Vec::new())
            }
            AirOrder::FlakReserve { ammo } => {
                let air = self.air_mut();
                if *ammo == 0 {
                    air.flak_reserve.remove(&player);
                } else {
                    air.flak_reserve.insert(player, *ammo);
                }
                Ok(Vec::new())
            }
            AirOrder::ArrivalBase { facility } => {
                self.air_choose_arrival(data, player, facility.as_deref())
            }
            AirOrder::NominateWithdrawal { squadrons } => self.air_nominate(player, squadrons),
            AirOrder::CallSgsu { facility } => self.air_call_sgsu(data, player, facility),
            AirOrder::Fallback { sgsu, to } => self.air_fallback(data, player, sgsu, to.as_ref()),
            AirOrder::MoveSgsu { sgsu, to } => self.air_move_sgsu(data, player, sgsu, to),
            AirOrder::CrewTrucks {
                sgsu,
                convoy,
                attach,
            } => self.air_crew_trucks(player, sgsu, convoy, *attach),
            AirOrder::MaltaGuns { item } => self.air_malta_guns(data, player, item),
            AirOrder::MaltaMove {
                squadron,
                from,
                to,
                count,
            } => self.air_malta_move(player, squadron, from, to, *count),
            AirOrder::Raid {
                raider,
                facility,
                planes,
            } => {
                let mut events = Vec::new();
                self.air_raid(data, player, raider, facility, *planes, &mut events)?;
                Ok(events)
            }
            _ => Err(Illegal::new("33.0", "no air step is pending")),
        }
    }

    pub(crate) fn air_order(
        &mut self,
        data: &Data,
        player: Side,
        order: Option<&AirOrder>,
    ) -> Result<Vec<Event>, Illegal> {
        if self.air.is_none() {
            return Err(Illegal::new("33.0", "this game has no Air Game"));
        }
        let mut events = Vec::new();
        match &self.pending {
            Some(Pending::SetUp { side }) if *side == player => match order {
                Some(AirOrder::Base { squadron, facility }) => {
                    self.air_base(data, player, squadron, facility, &mut events)?
                }
                Some(AirOrder::Pilots {
                    from,
                    to,
                    rating,
                    count,
                }) => self.air_pilots(data, player, from, to, *rating, *count)?,
                None => {
                    self.air_place_stores(data, player);
                    self.air_mut().unconfirmed.remove(&player);
                    events.push(Event::Air(AirEvent::SetUpConfirmed { side: player }));
                    events.extend(self.advance_set_up(data));
                }
                Some(_) => return Err(Illegal::new("59.2", "set-up is not over")),
            },
            Some(Pending::Air { step, waiting }) => {
                let (step, mut waiting) = (*step, waiting.clone());
                if waiting.first() != Some(&player) {
                    return Err(Illegal::new(
                        "33.0",
                        format!("the air phase waits for {}", waiting[0]),
                    ));
                }
                match (step, order) {
                    // Standing choices: given in any step, which goes on.
                    (
                        _,
                        Some(
                            o @ (AirOrder::Tactics(_)
                            | AirOrder::Fallback { .. }
                            | AirOrder::FlakReserve { .. }
                            | AirOrder::ArrivalBase { .. }
                            | AirOrder::NominateWithdrawal { .. }
                            | AirOrder::CallSgsu { .. }
                            | AirOrder::CrewTrucks { .. }
                            | AirOrder::MaltaGuns { .. }
                            | AirOrder::MaltaMove { .. }),
                        ),
                    ) => {
                        return self.air_now(data, player, o);
                    }
                    (
                        AirStep::Strategic,
                        Some(AirOrder::Plan {
                            squadrons,
                            recon,
                            raid,
                        }),
                    ) => {
                        self.air_plan(data, player, squadrons, recon, *raid)?;
                    }
                    (AirStep::Convoy, Some(AirOrder::Fly { sorties })) => {
                        self.check_strikes(data, player, sorties)?;
                        self.air_mut().committed.insert(player, sorties.clone());
                    }
                    (AirStep::Strategic | AirStep::Convoy, None) => {}
                    (AirStep::Strategic | AirStep::Convoy, Some(_)) => {
                        return Err(Illegal::new("41.65", "plan the strategic air war, or pass"));
                    }
                    (AirStep::Missions, Some(AirOrder::Fly { sorties })) => {
                        self.check_land_support(data, player, sorties)?;
                        self.check_sorties(data, player, sorties)?;
                        self.air_mut().committed.insert(player, sorties.clone());
                    }
                    (AirStep::Missions, None) => {}
                    (
                        AirStep::Missions,
                        Some(AirOrder::Pilots {
                            from,
                            to,
                            rating,
                            count,
                        }),
                    ) => {
                        self.air_move_pilots(data, player, from, to, *rating, *count)?;
                        return Ok(events);
                    }
                    (
                        AirStep::Respond,
                        Some(AirOrder::Respond {
                            intercepts,
                            scrambles,
                        }),
                    ) => {
                        let open = self.air_intercepts(data, player);
                        if let Some(i) = intercepts.iter().find(|i| !open.contains(i)) {
                            return Err(Illegal::new(
                                "40.27",
                                format!("{}: no path to intercept there", i.squadron),
                            ));
                        }
                        self.air_scrambles(data, player, scrambles)?;
                        let answer = (intercepts.clone(), scrambles.clone());
                        let sky = self.air_mut().sky.as_mut().expect("missions up");
                        sky.respond.insert(player, answer);
                    }
                    (AirStep::Engage, Some(AirOrder::Engage { fight, abort })) => {
                        if let Some(a) = abort.iter().find(|a| self.air_has_fought(player, a)) {
                            return Err(Illegal::new(
                                "39.31",
                                format!("{} has been in combat and cannot turn back", a.squadron),
                            ));
                        }
                        let sky = self.air_mut().sky.as_mut().expect("missions up");
                        sky.fight.extend(fight.iter().cloned());
                        sky.abort.insert(player, abort.iter().cloned().collect());
                    }
                    (AirStep::Respond | AirStep::Engage, None) => {}
                    (AirStep::Respond | AirStep::Engage, Some(_)) => {
                        return Err(Illegal::new("39.0", "answer the missions, or pass"));
                    }
                    (AirStep::Missions, Some(_)) => {
                        return Err(Illegal::new("39.0", "commit missions, or pass"));
                    }
                    (AirStep::Maintenance, Some(order)) => {
                        self.maintain(data, player, order, &mut events)?;
                        return Ok(events);
                    }
                    (AirStep::Maintenance, None) => {}
                }
                if step == AirStep::Missions {
                    events.push(Event::Air(AirEvent::Committed { side: player }));
                }
                waiting.remove(0);
                if !waiting.is_empty() {
                    self.pending = Some(Pending::Air { step, waiting });
                    return Ok(events);
                }
                self.pending = None;
                match step {
                    AirStep::Strategic => {
                        self.air_roll_raid(data, &mut events);
                        self.air_reconnoitre_convoys(data, &mut events);
                        self.air_ask(AirStep::Convoy);
                        return Ok(events);
                    }
                    AirStep::Convoy => {
                        // 41.65 G: back to phase A, which waits.
                        self.air_strike_convoys(data, &mut events);
                        return Ok(events);
                    }
                    AirStep::Missions => {
                        // With nothing up there is nothing to answer.
                        if self.air_launch(data, &mut events) {
                            self.air_ask(AirStep::Respond);
                            return Ok(events);
                        }
                    }
                    AirStep::Respond => {
                        self.air_respond(data, &mut events);
                        self.air_ask(AirStep::Engage);
                        return Ok(events);
                    }
                    AirStep::Engage | AirStep::Maintenance => {}
                }
                if step != AirStep::Maintenance {
                    self.air_resolve(data, &mut events);
                    if self.open_maintenance(data) {
                        return Ok(events);
                    }
                }
                self.advance(data, &mut events);
            }
            _ => return Err(Illegal::new("33.0", "no air step is pending")),
        }
        Ok(events)
    }

    /// Every record's invariants, for tests.
    pub fn air_check(&self) -> Result<(), String> {
        let Some(air) = &self.air else {
            return Ok(());
        };
        for (id, a) in &air.aircraft {
            let s = air
                .squadrons
                .get(&a.squadron)
                .ok_or_else(|| format!("aircraft {id}: no squadron"))?;
            let f = air
                .facilities
                .get(&a.facility)
                .ok_or_else(|| format!("aircraft {id}: no facility"))?;
            if a.condition == Condition::Active && f.side != s.side {
                return Err(format!("aircraft {id} stands at an enemy facility"));
            }
        }
        for (id, g) in &air.sgsus {
            let held = if g.facility.is_empty() {
                g.at.is_some()
            } else {
                g.at.is_none() && air.facilities.contains_key(&g.facility)
            };
            if !held {
                return Err(format!("{id}: no facility"));
            }
        }
        Ok(())
    }
}
