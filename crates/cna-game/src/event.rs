//! Events: what an accepted order did, and why a rejected one was
//! rejected. Events are derived from the state and the order; the log
//! keeps orders, not events.

use crate::clock::Clock;
use crate::combat::{RetreatReason, SealedStep};
use crate::order::{Assignment, Fire};
use crate::piece::{Location, PieceId, Reserve};
use crate::state::Weather;
use crate::victory::VictoryReport;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_rules::barrage::BarrageResult;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    /// Something the Air Game did (`air_game`).
    Air(crate::air::AirEvent),
    /// The clock reached a phase that waits for a player.
    PhaseStarted {
        clock: Clock,
    },
    /// A phase this mission does not model, passed through.
    PhaseSkipped {
        clock: Clock,
    },
    DieRolled {
        purpose: String,
        value: u8,
    },
    /// The holder for the Game-Turn: fixed by the scenario, or the higher
    /// die plus rating (7.1x).
    InitiativeDetermined {
        holder: Side,
        rolled: bool,
    },
    /// A 12 on 31.0's roll: Rommel is in Germany this Game-Turn.
    RommelRecalled,
    /// A raider entered an enemy-controlled hex and rolled one die
    /// (27.41): a 6 spots and eliminates it.
    RaiderSpotted {
        piece: PieceId,
        hex: HexId,
        roll: u8,
        eliminated: bool,
    },
    /// Enemy combat units entered `hex`, where a raider of the other side
    /// stands (27.42). The raider is not named; `pieces` may each try to
    /// spot it there, and when any may the move stopped so they can.
    RaiderAnnounced {
        hex: HexId,
        pieces: Vec<PieceId>,
    },
    /// `piece` spent 1 CP trying to spot the raiders in `hex` (27.43):
    /// one die each, in id order; a 6 eliminates (`eliminated`).
    SpotTried {
        piece: PieceId,
        hex: HexId,
        rolls: Vec<u8>,
        eliminated: Vec<PieceId>,
    },
    /// An LRDG raided Rommel (27.6x): two dice on the Raid on Rommel
    /// Table (27.92).
    RommelRaided {
        piece: PieceId,
        hex: HexId,
        roll: u8,
        result: cna_data::raid::RaidResult,
        /// The LRDG did not survive the result.
        lrdg_eliminated: bool,
    },
    /// A raider counter was formed from one of `from`'s TOE points, in
    /// its hex (27.13).
    RaiderFormed {
        piece: PieceId,
        from: PieceId,
        hex: HexId,
    },
    /// A raider raided enemy supply unit `target` at `hex` as a supply
    /// dump (27.55, R-149). Guarded (enemy combat units in the hex), two
    /// dice `guard_roll` against the guards' raw close-assault defence
    /// `guard_strength` first: below it the raider is eliminated and no
    /// `roll` is made. On `roll` 1–2 a real unit loses `ammo_lost` and
    /// `fuel_lost` (10 % of each, rounded up); a 6 at a guarded dump
    /// eliminates the raider. A dummy is revealed (`dummy`) and removed;
    /// a real unit left empty is removed (`removed`, 32.11).
    /// Fire at a fortification (12.51, 41.37): a level goes when
    /// `reduced`; `level` is what it has now.
    FortificationBombarded {
        side: Side,
        firers: Vec<PieceId>,
        hex: HexId,
        points: u32,
        reading: u8,
        level: u8,
        reduced: bool,
    },
    /// Fire at a supply dump (12.54): `percent` of each supply goes.
    DumpBombarded {
        side: Side,
        firers: Vec<PieceId>,
        dump: PieceId,
        points: u32,
        reading: u8,
        percent: u32,
    },
    /// What a bombarded dump of `side` lost (41.35): its owner's alone.
    DumpBurnt {
        side: Side,
        dump: PieceId,
        lost: crate::logistics::Stock,
        trucks: crate::logistics::TruckPoints,
    },
    /// Guns firing at a ship (30.35): `damage` gun points go.
    ShipShelled {
        side: Side,
        firers: Vec<PieceId>,
        ship: PieceId,
        points: u32,
        reading: u8,
        damage: u32,
        sunk: bool,
    },
    DumpRaided {
        piece: PieceId,
        target: PieceId,
        hex: HexId,
        guard_roll: Option<u8>,
        guard_strength: Option<u32>,
        roll: Option<u8>,
        dummy: bool,
        ammo_lost: u32,
        fuel_lost: u32,
        removed: bool,
        raider_eliminated: bool,
    },
    /// Who is Player A this OpStage.
    InitiativeDeclared {
        player_a: Side,
    },
    WeatherSet {
        weather: Weather,
    },
    Placed {
        piece: PieceId,
        hex: HexId,
    },
    /// A placed piece taken back to wait again (59.2).
    Unplaced {
        piece: PieceId,
    },
    /// Every piece is on the map; play begins.
    SetUpComplete,
    /// Reinforcements landed in phase D (20.1x).
    Arrived {
        pieces: Vec<PieceId>,
        at: Location,
    },
    /// An OpStage of off-map movement (8.8x): where the piece now is.
    MovedOffMap {
        piece: PieceId,
        location: Location,
    },
    /// One step of a move: what it cost each piece (8.3x).
    Moved {
        pieces: Vec<PieceId>,
        from: HexId,
        to: HexId,
        cost: Cp,
    },
    /// CP over the CPA earned DP at once (6.21); the level after.
    Disorganised {
        piece: PieceId,
        dp: u32,
        level: i32,
    },
    /// A move stopped at `at` before entering `before`, until the
    /// non-phasing player says whether `declare` exert a ZOC (10.16).
    MoveInterrupted {
        pieces: Vec<PieceId>,
        at: HexId,
        before: HexId,
        declare: Vec<HexId>,
    },
    ZocDeclared {
        hex: HexId,
        exerts: bool,
    },
    /// A move stopped at `at`, next to non-phasing units that may react
    /// (8.5x); the mover may go on once they have answered.
    ReactionOffered {
        pieces: Vec<PieceId>,
        at: HexId,
    },
    /// A unit in contact or engaged paid to leave (8.6x).
    ContactBroken {
        piece: PieceId,
        cost: Cp,
    },
    ReserveDesignated {
        pieces: Vec<PieceId>,
    },
    /// Released from Reserve I or II (18.2x).
    ReserveReleased {
        pieces: Vec<PieceId>,
        from: Reserve,
    },
    /// Still in Reserve I as the first release segment closed: now
    /// Reserve II (18.2x).
    ReserveFlipped {
        pieces: Vec<PieceId>,
    },
    /// A sealed combat answer was accepted; its content waits for the
    /// other side's (11.0).
    Sealed {
        side: Side,
        step: SealedStep,
    },
    /// Step 1 revealed: this side's forward guns (12.1x).
    GunPositionsSet {
        side: Side,
        forward: Vec<PieceId>,
    },
    /// Step 2 revealed: this side's barrages (12.2x).
    BarragePlotted {
        side: Side,
        fires: Vec<Fire>,
    },
    /// One barrage rolled (12.4x): the firers' points pooled against one
    /// target, after the terrain shift.
    Barrage {
        side: Side,
        firers: Vec<PieceId>,
        target: PieceId,
        /// Actual barrage points, before the shift.
        points: u32,
        shift: i32,
        reading: u8,
        result: BarrageResult,
    },
    /// A non-phasing stack retreated before assault (13.2x).
    RetreatedBeforeAssault {
        pieces: Vec<PieceId>,
        to: HexId,
    },
    /// One anti-armour attack rolled (14.0): phasing fire at a hex, or
    /// non-phasing fire at the armour assaulting `target`.
    AntiArmour {
        side: Side,
        target: HexId,
        points: u32,
        shift: i32,
        reading: u8,
        damage: u32,
    },
    /// Anti-armour points aimed at a hex with no armour moved to the
    /// close assault on it (14.23).
    AntiArmourReleased {
        side: Side,
        piece: PieceId,
        target: HexId,
        points: u32,
    },
    /// One close assault or probe resolved (15.x).
    Assault {
        target: HexId,
        attackers: Vec<PieceId>,
        probe: bool,
        attacker_raw: u32,
        defender_raw: u32,
        basic: i32,
        /// Column shifts applied: terrain, size, morale and the rest.
        shifts: i32,
        column: String,
        attacker: AssaultRoll,
        defender: AssaultRoll,
    },
    /// A side's losses were partly prisoners (15.89).
    Prisoners {
        side: Side,
        points: u32,
    },
    /// A unit's morale training raised its rating a point (17.34).
    Trained {
        piece: PieceId,
        morale: i32,
    },
    /// Pieces that surrendered when assaulted (15.88, E-009).
    Surrendered {
        pieces: Vec<PieceId>,
    },
    /// Units locked to the enemy by an assault (15.81).
    Engaged {
        pieces: Vec<PieceId>,
    },
    /// A stack must retreat (15.82, 15.29, 10.36).
    RetreatOrdered {
        pieces: Vec<PieceId>,
        hexes: u32,
        reason: RetreatReason,
    },
    /// A forced retreat stood (or stopped) `short` hexes short, at 10 %
    /// of its raw points per hex (15.82, R-012).
    RetreatBoughtOut {
        pieces: Vec<PieceId>,
        short: u32,
    },
    /// TOE points destroyed; `toe` is what is left. `motorisation`:
    /// the motorisation points that carried lost halftrack points, gone
    /// with them (14.48, R-177).
    Losses {
        piece: PieceId,
        points: u32,
        toe: u32,
        #[serde(default, skip_serializing_if = "crate::raiders::is_zero")]
        motorisation: u32,
    },
    /// A supply unit paid fuel for a piece's land move (32.22).
    FuelSpent {
        piece: PieceId,
        from: PieceId,
        fuel: u32,
    },
    /// A supply unit paid ammunition for a piece's fire or assault
    /// (32.21).
    AmmunitionSpent {
        piece: PieceId,
        from: PieceId,
        ammo: u32,
    },
    /// A committed defender that no supply unit in range could pay is
    /// out of ammunition and does not defend (32.21, R-120).
    AmmunitionShort {
        piece: PieceId,
    },
    /// Logistics Game: `piece` drew `points` of a supply (49.16, 50.15).
    SupplyDrawn {
        piece: PieceId,
        from: crate::logistics::Source,
        supply: crate::logistics::Supply,
        points: u32,
    },
    /// Logistics Game: supplies that went with lost TOE points, units or
    /// trucks.
    SupplyLost {
        piece: PieceId,
        stock: crate::logistics::Stock,
    },
    /// Logistics Game: supplies moved from one holder to another (53.24).
    SupplyTransferred {
        from: crate::logistics::Source,
        to: PieceId,
        supply: crate::logistics::Supply,
        points: u32,
    },
    /// Logistics Game: trucks passed between a unit and a convoy (53.11).
    TrucksMoved {
        from: PieceId,
        to: PieceId,
        trucks: crate::logistics::TruckPoints,
        cargo: crate::logistics::Stock,
    },
    /// Logistics Game: a dump, real or dummy, was laid out (54.11).
    DumpBuilt {
        piece: PieceId,
        hex: cna_data::map::HexId,
    },
    /// Logistics Game: a stack's trucks checked for breakdown; `trucks`
    /// of `piece`'s are left standing (21.3x).
    TrucksBrokeDown {
        piece: PieceId,
        reading: u8,
        percent: u32,
        trucks: crate::logistics::TruckPoints,
    },
    /// Logistics Game: trucks left in a salt marsh (53.31).
    TrucksAbandoned {
        piece: PieceId,
        hex: cna_data::map::HexId,
        trucks: crate::logistics::TruckPoints,
    },
    /// Logistics Game: an engineer unit took abandoned trucks on (53.32).
    TrucksRecovered {
        piece: PieceId,
        hex: cna_data::map::HexId,
        trucks: crate::logistics::TruckPoints,
        cargo: crate::logistics::Stock,
    },
    /// Logistics Game: field repair of trucks (22.23).
    TrucksRepaired {
        side: Side,
        hex: cna_data::map::HexId,
        trucks: crate::logistics::TruckPoints,
    },
    /// Logistics Game: a unit giving itself up left its trucks to the
    /// captor's convoy `by` (32.56).
    TrucksCaptured {
        piece: PieceId,
        by: PieceId,
        trucks: crate::logistics::TruckPoints,
    },
    /// Logistics Game: broken-down trucks changed hands (21.5x).
    TruckWrecksCaptured {
        side: Side,
        hex: cna_data::map::HexId,
        trucks: crate::logistics::TruckPoints,
    },
    /// Logistics Game: a unit had no stores this Game-Turn (51.21).
    Unfed {
        piece: PieceId,
    },
    /// Logistics Game: `points` of a unit lost to hunger (51.22).
    Starved {
        piece: PieceId,
        points: u32,
    },
    /// Logistics Game: an Italian battalion without its pasta (52.6).
    NoPasta {
        piece: PieceId,
    },
    /// Logistics Game: rations ordered (51.23).
    RationsSet {
        piece: PieceId,
        half: bool,
    },
    /// Logistics Game: prisoners or guards short of stores (51.12, 51.17).
    CampUnfed {
        side: Side,
        hex: cna_data::map::HexId,
        short: u32,
    },
    /// Logistics Game: a side's fuel and water lost to the sun (49.3).
    Evaporated {
        side: Side,
        stock: crate::logistics::Stock,
    },
    /// Logistics Game: a unit on foot loses a TOE point to thirst (52.53).
    Thirst {
        piece: PieceId,
    },
    /// Logistics Game: a well drawn, giving `points` (52.13).
    WellDrawn {
        piece: PieceId,
        hex: cna_data::map::HexId,
        points: u32,
    },
    /// Logistics Game: an attempt to poison a well (52.16).
    WellPoisoned {
        piece: PieceId,
        hex: cna_data::map::HexId,
        success: bool,
    },
    /// Logistics Game: an attempt to sweeten one (52.17).
    WellSweetened {
        piece: PieceId,
        hex: cna_data::map::HexId,
        success: bool,
    },
    /// Logistics Game: `percent` of a dump was blown up (54.17).
    DumpBlown {
        piece: PieceId,
        percent: u32,
        lost: crate::logistics::Stock,
    },
    /// Logistics Game: a lot was loaded free at set-up (59.45).
    TrucksLoaded {
        piece: PieceId,
        cargo: crate::logistics::Stock,
    },
    /// Logistics Game: a dump was taken, `lost` of it unusable to the
    /// captor (49.19, 50.16, 51.16).
    DumpCaptured {
        piece: PieceId,
        hex: cna_data::map::HexId,
        lost: crate::logistics::Stock,
    },
    /// A supply unit with no ammunition and no fuel left was removed
    /// (32.1x).
    SupplyUnitSpent {
        piece: PieceId,
    },
    /// A supply unit its own side destroyed (32.1x).
    SupplyDestroyed {
        piece: PieceId,
    },
    /// A breakdown check (21.3x): `points` of `weapon` broke down on a
    /// reading of `reading` at `percent` %.
    BrokeDown {
        piece: PieceId,
        weapon: String,
        reading: u8,
        percent: u32,
        points: u32,
    },
    /// A battalion took the enemy's broken-down vehicles at `hex` (21.5x).
    WrecksCaptured {
        by: PieceId,
        hex: HexId,
        points: u32,
    },
    /// A field-repair roll (22.2x): `repaired` of `attempted` points of
    /// `weapon` at `hex` come back as replacement points.
    FieldRepaired {
        hex: HexId,
        weapon: String,
        attempted: u32,
        die: u8,
        repaired: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fuel_from: Option<PieceId>,
    },
    /// A facility-repair roll (22.3x): `repaired` of `attempted` points of
    /// `weapon` at `hex`, on the `kind` facility's column, come back as
    /// replacement points.
    FacilityRepaired {
        hex: HexId,
        weapon: String,
        kind: cna_data::scenario::FacilityKind,
        attempted: u32,
        die: u8,
        repaired: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fuel_from: Option<PieceId>,
    },
    /// `points` of `piece`'s `weapon` tanks destroyed in combat stay at
    /// `hex` as a destroyed-tank marker (14.5x).
    TanksDestroyed {
        piece: PieceId,
        hex: HexId,
        weapon: String,
        points: u32,
    },
    /// A battalion entering `hex` took the enemy's destroyed tanks there
    /// (14.52, R-014).
    DestroyedTanksCaptured {
        by: PieceId,
        hex: HexId,
        points: u32,
    },
    /// Destroyed-tank repair (22.4x): `attempted` points of `weapon` at
    /// `hex` rolled one die each (`dice`, before a temporary facility's
    /// one is added); `repaired` come back as replacement points,
    /// `junked` are gone for good, the rest stay.
    DestroyedTanksRepaired {
        hex: HexId,
        weapon: String,
        kind: cna_data::scenario::FacilityKind,
        attempted: u32,
        dice: Vec<u8>,
        repaired: u32,
        junked: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fuel_from: Option<PieceId>,
    },
    /// `side`'s broken-down `weapon` points towed from `from` to `to`
    /// (21.6x); they may not be repaired this phase (22.13).
    Towed {
        side: Side,
        from: HexId,
        to: HexId,
        weapon: String,
        points: u32,
    },
    /// A warship placed at sea for this OpStage (30.1x).
    Stationed {
        ship: PieceId,
        hex: HexId,
    },
    /// Warships back in Alexandria, not placed this OpStage (30.1x).
    InPort {
        ships: Vec<PieceId>,
    },
    /// The Axis rolled for its strikes on the fleet (32.72): its secret.
    FleetStrikesRolled {
        strikes: u8,
    },
    /// An Axis strike on the ships in Alexandria (32.73, 32.74): the
    /// column die picked `column` (1 the leftmost) of the Air Bombardment
    /// Table, two dice read `reading` in it for `damage` gun points, laid
    /// on the ships in `hits`; those in `sunk` went to the bottom.
    FleetStruck {
        column: u8,
        reading: u8,
        damage: u32,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        hits: BTreeMap<PieceId, u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sunk: Vec<PieceId>,
    },
    /// The Axis noted a chariot raid on Alexandria for the seventh
    /// OpStage after this one (30.41): its secret.
    ChariotRaidPlanned {
        game_turn: u8,
        stage: u8,
    },
    /// `side` noted a dummy tank formation in `hex` (16.42): its secret.
    DummyTankPlaced {
        side: Side,
        hex: HexId,
    },
    /// `side`'s dummy in `hex` lost its formation and is gone: its
    /// secret still.
    DummyTankLost {
        side: Side,
        hex: HexId,
    },
    /// `side`'s dummy in `hex` was close-assaulted or left with no real
    /// armour under anti-armour fire, and dies in the open (16.44).
    DummyTankExposed {
        side: Side,
        hex: HexId,
    },
    /// The chariot raid on Alexandria (30.4x): `roll` on the Chariot
    /// Raid Table gave `dice` dice of damage, totalling `damage` gun
    /// points, laid on the ships in harbour in `hits`; those in `sunk`
    /// went to the bottom.
    ChariotRaid {
        roll: u8,
        dice: u8,
        damage: u32,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        hits: BTreeMap<PieceId, u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sunk: Vec<PieceId>,
    },
    /// A damaged ship got a gun point back after six OpStages in
    /// Alexandria (30.37).
    ShipRepaired {
        ship: PieceId,
        guns: u32,
    },
    /// A patrol's three rolls and what came of them (16.x).
    Patrolled(Box<crate::patrol::PatrolReport>),
    /// The Axis set the lanes its convoys sail by (32.63).
    ConvoyLanesSet {
        lanes: Vec<u8>,
    },
    /// No Axis convoy sails on `lane` this turn: its port is in
    /// Commonwealth hands (56.15); its share waits for the next.
    ConvoyCancelled {
        lane: u8,
    },
    /// Logistics Game: the Axis's tonnage for Game-Turn `turn` (56.21).
    ConvoyAllowance {
        side: Side,
        turn: u8,
        die: u8,
        tons: u32,
    },
    /// The Axis's cargo plan (56.25).
    ConvoysPlanned {
        side: Side,
        turn: u8,
        shipments: Vec<crate::logistics::Shipment>,
    },
    /// The abstract attack on a lane's convoy (58.1).
    ConvoyCargoBombed {
        lane: u8,
        bomb_points: u32,
        reading: u8,
        percent: u32,
        lost: crate::logistics::Stock,
        #[serde(
            default,
            skip_serializing_if = "crate::logistics::TruckPoints::is_empty"
        )]
        trucks_lost: crate::logistics::TruckPoints,
    },
    /// Logistics Game: truck points planned to sail in Game-Turn `turn`
    /// (20.63).
    TrucksScheduled {
        side: Side,
        turn: u8,
        trucks: crate::logistics::TruckPoints,
    },
    /// Truck points came ashore, `lost` of them to the air facilities
    /// (58.43).
    TrucksLanded {
        side: Side,
        port: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        convoy: Option<PieceId>,
        trucks: crate::logistics::TruckPoints,
        lost: crate::logistics::TruckPoints,
    },
    /// Cargo came ashore; `fuel_lost` of its fuel went at once (58.3).
    CargoLanded {
        side: Side,
        port: String,
        dump: PieceId,
        stock: crate::logistics::Stock,
        fuel_lost: u32,
    },
    /// The month's abstract truck losses (58.42).
    TruckPointsLost {
        side: Side,
        percent: u32,
        of: u32,
        trucks: crate::logistics::TruckPoints,
    },
    /// A coastal ship took on supplies (56.34).
    ShipLoaded {
        side: Side,
        ship: String,
        port: String,
        supply: crate::logistics::Supply,
        points: u32,
    },
    /// A coastal ship sailed, `left` sea hexes short of `to` (56.31).
    ShipSailed {
        side: Side,
        ship: String,
        to: String,
        left: u32,
    },
    ShipUnloaded {
        side: Side,
        ship: String,
        port: String,
        supply: crate::logistics::Supply,
        points: u32,
    },
    /// Commonwealth tactical shipping (56.3).
    SupplyShipped {
        side: Side,
        from: String,
        to: String,
        supply: crate::logistics::Supply,
        points: u32,
    },
    /// A harbour lost, or won back, a level (55.2x).
    PortBlocked {
        port: String,
        level: u32,
    },
    PortCleared {
        port: String,
        level: u32,
    },
    /// Supplies went by rail (54.3x).
    SupplyRailed {
        side: Side,
        from: HexId,
        to: HexId,
        supply: crate::logistics::Supply,
        points: u32,
    },
    /// The month's water run (54.34).
    RailwayHaulsWater {
        side: Side,
    },
    /// The Axis rolled 12 and may sail to Bizerta from now on (55.17).
    BizertaOpened,
    /// A supply unit flown in phase C, `fuel_from` paying 12 fuel (32.37).
    AirLifted {
        piece: PieceId,
        from: crate::piece::Location,
        to: crate::piece::Location,
        fuel_from: PieceId,
    },
    /// Supply units ran along the railway (8.7x, 32.3x).
    Railed {
        pieces: Vec<PieceId>,
        from: HexId,
        to: HexId,
    },
    /// A unit merged into another's counter, or standing on its own
    /// again (19.4x).
    Attached {
        piece: PieceId,
        to: PieceId,
    },
    Detached {
        piece: PieceId,
        from: PieceId,
    },
    /// A unit's parent was eliminated: it is independent now (19.2x).
    Unassigned {
        piece: PieceId,
        from: PieceId,
    },
    /// A unit is assigned to a new parent (19.2x); `from` is the
    /// one it left, none for an independent unit.
    Reassigned {
        piece: PieceId,
        to: Option<PieceId>,
        from: Option<PieceId>,
    },
    /// Motorisation points attached to a supply unit (32.31).
    MotorisationAttached {
        piece: PieceId,
        points: u32,
    },
    /// A supply unit's motorisation points back in its hex's pool.
    /// The Commonwealth bombed an Axis convoy on `lane` (32.6x): the
    /// lowest `bomb_points` of the chart's band for its westernmost
    /// division HQ, the two dice read in order, the percentage lost and
    /// the supply units `sunk` of the `units` aboard.
    ConvoyBombed {
        lane: u8,
        bomb_points: u32,
        reading: u8,
        percent: u32,
        units: u32,
        sunk: u32,
    },
    /// A planning roll (32.4x): `units` real supply units for `side`
    /// arriving in Game-Turn `arrives`.
    SupplyPlanned {
        side: Side,
        die: u8,
        units: u32,
        arrives: u8,
    },
    /// The month's abstract motorisation losses (32.5x): `percent` of
    /// the side's `of` points, `points` removed from the pools of its
    /// rear map (E, or A and the boxes).
    MotorisationLost {
        side: Side,
        percent: u32,
        of: u32,
        points: u32,
    },
    MotorisationDetached {
        piece: PieceId,
        points: u32,
    },
    /// Ammunition and fuel moved between supply units in one hex (32.1x).
    LoadTransferred {
        from: PieceId,
        to: PieceId,
        ammo: u32,
        fuel: u32,
    },
    /// A withdrawal due this OpStage left the game from Cairo or
    /// Alexandria, taking `motorisation` points with it (20.8x, R-155).
    Withdrawn {
        pieces: Vec<PieceId>,
        motorisation: u32,
    },
    /// A withdrawal not ready at its check: every unit in it is
    /// eliminated, and none returns (20.83, R-156).
    WithdrawalFailed {
        pieces: Vec<PieceId>,
        reason: String,
    },
    /// The Commonwealth withdrew a unit voluntarily from Cairo or
    /// Alexandria (20.9, 64.75).
    WithdrawnVoluntarily {
        piece: PieceId,
    },
    /// A voluntarily withdrawn unit came back to Cairo (64.75).
    ReturnedFromWithdrawal {
        piece: PieceId,
    },
    /// The Commonwealth chose the units of a `pick` withdrawal (20.82).
    WithdrawalPicked {
        fills: String,
        pieces: Vec<PieceId>,
    },
    /// A piece whose last TOE point went.
    Eliminated {
        piece: PieceId,
    },
    /// Step 4 revealed: this side's roles (14.1x).
    ForcesAssigned {
        side: Side,
        assignments: Vec<Assignment>,
    },
    /// Combat CP charged to a unit by its hex's role this segment (11.2x).
    CombatCp {
        piece: PieceId,
        cost: Cp,
    },
    /// CP given back to a defender of a bad attack (6.3's dagger), and
    /// the DP that CP had earned over the CPA, taken back with it.
    CombatCpRefunded {
        piece: PieceId,
        cp: Cp,
        dp: u32,
    },
    /// A non-combat unit alone in an enemy ZOC was taken (10.29), or a
    /// supply unit alone in a hex an enemy combat unit entered (32.1x).
    Captured {
        piece: PieceId,
        hex: HexId,
    },
    /// Prisoner points taken by `side` (the captor), standing in `hex`
    /// (28.11).
    PrisonersTaken {
        side: Side,
        hex: HexId,
        points: u32,
    },
    /// `side` (the captor) took `points` replacement points of a captured
    /// class (`weapon`, e.g. `captured tank`) in `hex` (28.3, R-152).
    EquipmentCaptured {
        side: Side,
        hex: HexId,
        weapon: String,
        points: u32,
    },
    /// `side`'s prisoners marched along `path` (28.13).
    PrisonersMarched {
        side: Side,
        path: Vec<HexId>,
        points: u32,
        cp: Cp,
    },
    /// `side`'s prisoners left the map for the Tripolitania box, which
    /// they reach after `stages` more of the captor's phase Hs (R-132).
    PrisonersLeftMap {
        side: Side,
        points: u32,
        stages: u8,
    },
    /// `side`'s prisoners left play at a departure hex (28.15).
    PrisonersGone {
        side: Side,
        hex: HexId,
        points: u32,
    },
    /// `side`'s `builders` began `item` in `hex` (24.1x).
    ConstructionBegun {
        side: Side,
        item: crate::construction::Item,
        hex: HexId,
        builders: Vec<PieceId>,
    },
    /// `side`'s project in `hex` was lost: a builder left (24.1x).
    ConstructionLost {
        side: Side,
        item: crate::construction::Item,
        hex: HexId,
    },
    /// `side` finished a fortification in `hex`, now at `level` (24.4x).
    FortificationBuilt {
        side: Side,
        hex: HexId,
        level: u8,
    },
    /// `side` laid a minefield in `hex`, real or dummy as its secret
    /// (24.3x).
    MinefieldLaid {
        side: Side,
        hex: HexId,
    },
    /// An enemy entered the minefield in `hex`, turning it face up
    /// (26.11).
    MinefieldRevealed {
        hex: HexId,
        real: bool,
    },
    /// The minefield in `hex` was taken off: a dummy an enemy paid to
    /// enter, or a field an engineer cleared (26.11).
    MinefieldRemoved {
        hex: HexId,
    },
    /// A set-up work `side` chose `hex` for stood in an enemy ZOC once
    /// both sides had set up, so it is taken off and `side` places it
    /// again (R-162): a fortification level, or a minefield.
    SetUpWorkVoided {
        side: Side,
        hex: HexId,
        minefield: bool,
    },
    /// `piece`'s owner set the order its weapon entries lose points in
    /// (`Order::SetLossOrder`); empty when cleared.
    LossOrderSet {
        piece: PieceId,
        weapons: Vec<String>,
    },
    /// `piece` turned `points` infantry TOE points into guards in `hex`
    /// (28.21).
    GuardsDetailed {
        piece: PieceId,
        hex: HexId,
        points: u32,
    },
    /// `points` guards in `hex` rejoined `piece` (28.22).
    GuardsReleased {
        piece: PieceId,
        hex: HexId,
        points: u32,
    },
    /// `side`'s men held prisoner in `hex` got away (28.23): `rejoined`
    /// left play to come back to their side (28.24); the rest wait there
    /// as escapees (28.25).
    PrisonersEscaped {
        side: Side,
        hex: HexId,
        rejoined: u32,
        escapees: u32,
    },
    /// `side`'s units entered `hex` and freed `points` of their own men
    /// held prisoner there (28.24, 28.26).
    PrisonersFreed {
        side: Side,
        hex: HexId,
        points: u32,
    },
    /// `piece` absorbed `points` repaired `weapon` points for `cp` CP
    /// (19.61, 20.41).
    Absorbed {
        piece: PieceId,
        weapon: String,
        points: u32,
        cp: Cp,
    },
    /// Replacement points planned (20.63, 20.72).
    ReplacementsPlanned {
        side: Side,
        name: String,
        points: u32,
        turn: u8,
        port: String,
    },
    /// Planned points ashore, with OpStages still to train (20.43).
    ReplacementsArrived {
        side: Side,
        hex: HexId,
        name: String,
        points: u32,
        training: u8,
    },
    /// Points that have finished training (20.43).
    ReplacementsTrained {
        side: Side,
        hex: HexId,
        name: String,
        points: u32,
    },
    ReplacementsMoved {
        side: Side,
        path: Vec<HexId>,
        name: String,
        points: u32,
    },
    /// The Commonwealth's production dice (20.73, 20.78).
    ProductionRolled {
        side: Side,
        turn: u8,
        trucks: crate::logistics::TruckPoints,
        infantry: u32,
    },
    /// Produced trucks reach Cairo (20.76, 58.43).
    ProductionTrucks {
        side: Side,
        hex: HexId,
        trucks: crate::logistics::TruckPoints,
    },
    SquadronMoved {
        side: Side,
        squadron: u8,
        path: Vec<HexId>,
        /// Tank points taken in tow.
        towed: u32,
    },
    SquadronReserve {
        side: Side,
        squadron: u8,
        name: String,
        points: u32,
        load: bool,
    },
    SquadronRepaired {
        side: Side,
        squadron: u8,
        hex: HexId,
        weapon: String,
        dice: Vec<u8>,
        repaired: u32,
    },
    /// A squadron caught alone by the enemy (22.63).
    SquadronEliminated {
        side: Side,
        squadron: u8,
        hex: HexId,
        returns: u8,
    },
    /// A raider's roll against a pipeline, field or convoy (27.91).
    TargetRaided {
        side: Side,
        piece: PieceId,
        hex: HexId,
        target: crate::raids::RaidKind,
        roll: u8,
        hit: bool,
    },
    WorkBegun {
        side: Side,
        work: crate::works::Work,
        hex: HexId,
    },
    /// Built, or lost because its builders left (24.11).
    WorkEnded {
        side: Side,
        work: crate::works::Work,
        hex: HexId,
        built: bool,
    },
    /// What construction spent in a logistics game (24.12).
    WorksSupplied {
        side: Side,
        hex: HexId,
        stock: crate::logistics::Stock,
    },
    /// A barrage's roll against a road or railway (12.53).
    LineShelled {
        side: Side,
        firers: Vec<PieceId>,
        hex: HexId,
        rail: bool,
        points: u32,
        reading: u8,
        cut: bool,
    },
    /// The scenario's last OpStage is over (60.22): each side's level
    /// and what was checked (60.8).
    GameOver {
        report: VictoryReport,
    },
}

/// One side's reading of the Close Assault CRT (15.7x).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssaultRoll {
    pub reading: u8,
    pub pct: u8,
    /// Raw points lost, before absorption.
    pub raw_lost: u32,
    /// TOE points removed.
    pub toe_lost: u32,
    pub engaged: bool,
    pub retreat: u32,
    pub captured: bool,
}

/// A rejected order: the case (or case group) it breaks and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Illegal {
    pub case: &'static str,
    pub reason: String,
}

impl Illegal {
    pub fn new(case: &'static str, reason: impl Into<String>) -> Illegal {
        Illegal {
            case,
            reason: reason.into(),
        }
    }
}

impl fmt::Display for Illegal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "illegal ({}): {}", self.case, self.reason)
    }
}

impl std::error::Error for Illegal {}
