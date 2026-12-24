//! A scenario (`data/scenarios/<slug>.json`, SPI 59): its clock, initiative,
//! victory block and each side's set-up. A child scenario `extends` another
//! and takes every top-level block it does not give. `land_only` applies the
//! Land-Game-only abstraction (60.92 for Group One).

use crate::map::{Country, HexId};
use crate::oa::{ToeEntry, UnitId};
use crate::source::{Fs, Source};
use crate::time::GameTime;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

/// A player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Axis,
    Cw,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Axis => Side::Cw,
            Side::Cw => Side::Axis,
        }
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Side::Axis => "axis",
            Side::Cw => "cw",
        })
    }
}

/// An off-map holding box (8.8x).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OffMapBox {
    Tripoli,
    Tunisia,
    Tripolitania,
    Malta,
    ItalySicily,
    Crete,
}

/// One of the schema's locators. A placement holds one or more; a hex
/// must satisfy every one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Locator {
    /// Any of these hexes, divided as the owner likes (59.2).
    Hexes(Vec<HexId>),
    /// `places.json` ids: any of them, divided as the owner likes.
    Place(Vec<String>),
    Box(OffMapBox),
    Within {
        of: HexId,
        hexes: u32,
    },
    Region(Country),
    Sheets(Vec<char>),
    /// West of this hex: an earlier sheet, or its sheet with a lower
    /// column (a column bound; the same column is not west).
    WestOf(HexId),
    AirFacility,
    /// A hex holding a unit of this kind once the rest of the side's
    /// set-up is placed (R-135, Rommel).
    StackedWith(StackedWith),
    /// A rectangle of one sheet's hex numbers, each bound inclusive: the
    /// rows run south to north and the columns west to east.
    Bounds(Bounds),
}

/// The bounds of a `bounds` locator; a bound not given is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub sheet: char,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_row: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_row: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_col: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_col: Option<u8>,
}

impl Bounds {
    pub fn contains(&self, hex: &HexId) -> bool {
        hex.sheet() == self.sheet
            && self.min_row.is_none_or(|v| hex.row() >= v)
            && self.max_row.is_none_or(|v| hex.row() <= v)
            && self.min_col.is_none_or(|v| hex.col() >= v)
            && self.max_col.is_none_or(|v| hex.col() <= v)
    }
}

/// What a `stacked_with` locator stacks with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StackedWith {
    GermanUnit,
    /// Any other unit of the same side.
    FriendlyUnit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotWithin {
    /// Only `enemy-unit` today.
    pub of: String,
    pub hexes: u32,
}

/// A placement: one or more locators (a hex must satisfy every one, in
/// schema order), narrowed by `not_within`, by `apart`, by `together` and
/// by `constraint`, a sentence the grammar cannot check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "PlacementRaw", into = "PlacementRaw")]
pub struct Placement {
    pub locators: Vec<Locator>,
    pub not_within: Option<NotWithin>,
    /// Each entry of the block (a listed unit with everything it brings)
    /// at least this many hexes from every other entry (R-136).
    pub apart: Option<u32>,
    /// Every unit, dump or supply unit of the block goes into one hex.
    pub together: bool,
    pub constraint: Option<String>,
}

impl Placement {
    /// A placement with a single locator and nothing narrowing it.
    pub fn of(locator: Locator) -> Placement {
        Placement {
            locators: vec![locator],
            not_within: None,
            apart: None,
            together: false,
            constraint: None,
        }
    }

    /// The only locator, where there is exactly one.
    pub fn sole(&self) -> Option<&Locator> {
        match self.locators.as_slice() {
            [l] => Some(l),
            _ => None,
        }
    }
}

/// A place locator: one id or a choice of several.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum PlaceRaw {
    One(String),
    Any(Vec<String>),
}

/// The JSON shape: locator keys side by side with the narrowing fields.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlacementRaw {
    #[serde(skip_serializing_if = "Option::is_none")]
    hexes: Option<Vec<HexId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<PlaceRaw>,
    #[serde(rename = "box", skip_serializing_if = "Option::is_none")]
    off_map_box: Option<OffMapBox>,
    #[serde(skip_serializing_if = "Option::is_none")]
    within: Option<Within>,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<Country>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheets: Option<Vec<char>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    west_of: Option<HexId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    air_facility: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stacked_with: Option<StackedWith>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    not_within: Option<NotWithin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    apart: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    together: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    constraint: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Within {
    of: HexId,
    hexes: u32,
}

impl TryFrom<PlacementRaw> for Placement {
    type Error = anyhow::Error;
    fn try_from(r: PlacementRaw) -> Result<Placement> {
        let mut found = Vec::new();
        if let Some(h) = r.hexes {
            if h.is_empty() {
                bail!("placement: empty hexes");
            }
            found.push(Locator::Hexes(h));
        }
        if let Some(p) = r.place {
            let ids = match p {
                PlaceRaw::One(id) => vec![id],
                PlaceRaw::Any(ids) if ids.len() >= 2 => ids,
                PlaceRaw::Any(ids) => {
                    bail!("placement: a place list needs two or more, has {ids:?}")
                }
            };
            found.push(Locator::Place(ids));
        }
        if let Some(b) = r.off_map_box {
            found.push(Locator::Box(b));
        }
        if let Some(w) = r.within {
            found.push(Locator::Within {
                of: w.of,
                hexes: w.hexes,
            });
        }
        if let Some(c) = r.region {
            found.push(Locator::Region(c));
        }
        if let Some(s) = r.sheets {
            if s.is_empty() || s.iter().any(|c| !('A'..='E').contains(c)) {
                bail!("placement: bad sheets {s:?}");
            }
            found.push(Locator::Sheets(s));
        }
        if let Some(h) = r.west_of {
            found.push(Locator::WestOf(h));
        }
        if r.air_facility == Some(true) {
            found.push(Locator::AirFacility);
        }
        if let Some(w) = r.stacked_with {
            found.push(Locator::StackedWith(w));
        }
        if let Some(b) = r.bounds {
            if !('A'..='E').contains(&b.sheet) {
                bail!("placement: bad bounds sheet {:?}", b.sheet);
            }
            found.push(Locator::Bounds(b));
        }
        if found.is_empty() {
            bail!("placement: needs a locator");
        }
        Ok(Placement {
            locators: found,
            not_within: r.not_within,
            apart: r.apart,
            together: r.together == Some(true),
            constraint: r.constraint,
        })
    }
}

impl From<Placement> for PlacementRaw {
    fn from(p: Placement) -> PlacementRaw {
        let mut r = PlacementRaw {
            not_within: p.not_within,
            apart: p.apart,
            together: p.together.then_some(true),
            constraint: p.constraint,
            ..PlacementRaw::default()
        };
        for l in p.locators {
            match l {
                Locator::Hexes(h) => r.hexes = Some(h),
                Locator::Place(mut ids) => {
                    r.place = Some(if ids.len() == 1 {
                        PlaceRaw::One(ids.remove(0))
                    } else {
                        PlaceRaw::Any(ids)
                    })
                }
                Locator::Box(b) => r.off_map_box = Some(b),
                Locator::Within { of, hexes } => r.within = Some(Within { of, hexes }),
                Locator::Region(c) => r.region = Some(c),
                Locator::Sheets(s) => r.sheets = Some(s),
                Locator::WestOf(h) => r.west_of = Some(h),
                Locator::AirFacility => r.air_facility = Some(true),
                Locator::StackedWith(w) => r.stacked_with = Some(w),
                Locator::Bounds(b) => r.bounds = Some(b),
            }
        }
        r
    }
}

/// What a set-up entry names: one OA unit (with what its sheet assigns to
/// it) or a whole sheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Subject {
    Unit(UnitId),
    /// `<nation>:<formation id>`.
    Formation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    InTraining,
    BrokenDown,
}

/// One line of a set-up, with the 59.2 indicators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "UnitEntryRaw")]
pub struct UnitEntry {
    pub subject: Subject,
    /// Not present (arrives elsewhere or later).
    pub less: Vec<UnitId>,
    /// Reassigned to this entry.
    pub assigned: Vec<UnitId>,
    /// Present, but placed by another entry.
    pub detached: Vec<UnitId>,
    /// Attached to this entry from another sheet.
    pub attached: Vec<UnitId>,
    /// The entry is the named unit and exactly these.
    pub consists_of: Option<Vec<UnitId>>,
    /// The unit the entry's head starts under where that is not its OA
    /// parent (a brigade a roster puts in another division).
    pub under: Option<UnitId>,
    /// The counter only, not its subordinates.
    pub alone: bool,
    pub status: Option<Status>,
    /// A TOE other than the sheet's.
    pub toe: Option<Vec<ToeEntry>>,
    pub notes: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnitEntryRaw {
    unit: Option<UnitId>,
    formation: Option<String>,
    #[serde(default)]
    less: Vec<UnitId>,
    #[serde(default)]
    assigned: Vec<UnitId>,
    #[serde(default)]
    detached: Vec<UnitId>,
    #[serde(default)]
    attached: Vec<UnitId>,
    consists_of: Option<Vec<UnitId>>,
    under: Option<UnitId>,
    #[serde(default)]
    alone: bool,
    status: Option<Status>,
    toe: Option<Vec<ToeEntry>>,
    #[serde(default)]
    notes: Vec<String>,
}

impl TryFrom<UnitEntryRaw> for UnitEntry {
    type Error = anyhow::Error;
    fn try_from(r: UnitEntryRaw) -> Result<UnitEntry> {
        let subject = match (r.unit, r.formation) {
            (Some(u), None) => Subject::Unit(u),
            (None, Some(f)) => Subject::Formation(f),
            _ => bail!("unit entry: needs exactly one of unit and formation"),
        };
        Ok(UnitEntry {
            subject,
            less: r.less,
            assigned: r.assigned,
            detached: r.detached,
            attached: r.attached,
            consists_of: r.consists_of,
            under: r.under,
            alone: r.alone,
            status: r.status,
            toe: r.toe,
            notes: r.notes,
        })
    }
}

/// A block of second- and third-line truck points and where it sets up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruckBlock {
    pub placement: Placement,
    #[serde(default)]
    pub trucks: Trucks,
    /// `any`, or what the points are for (59.61: `air-facility`).
    #[serde(default, rename = "use")]
    pub purpose: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trucks {
    #[serde(default)]
    pub light: u32,
    #[serde(default)]
    pub medium: u32,
    #[serde(default)]
    pub heavy: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployment {
    pub placement: Placement,
    pub units: Vec<UnitEntry>,
    pub trucks: Option<Trucks>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SupplyKind {
    Dump,
    DummyDump,
    AirFacilities,
    SupplyUnit,
    DummySupplyUnit,
}

fn one() -> u32 {
    1
}

/// A supply block: `count` dumps or supply units of one kind in one place.
/// Unless `pooled`, `ammo`, `fuel`, `stores` and `water` are each dump's
/// or supply unit's own (scenario schema, `supplyBlock.count`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplyBlock {
    pub placement: Placement,
    #[serde(default = "one")]
    pub count: u32,
    pub kind: Option<SupplyKind>,
    /// The figures are one pool for the whole block.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pooled: bool,
    pub ammo: Option<u32>,
    pub fuel: Option<u32>,
    pub stores: Option<u32>,
    pub water: Option<u32>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A repair facility the scenario sets up (22.31, R-099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FacilityKind {
    Temporary,
    Major,
}

/// A repair block: a facility of `kind` at `placement` (22.31).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairBlock {
    pub placement: Placement,
    pub kind: FacilityKind,
}

/// One side's set-up. The air and truck blocks are not read: the
/// engine plays the Land Game only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideSetup {
    #[serde(default)]
    pub deployments: Vec<Deployment>,
    #[serde(default)]
    pub supply: Vec<SupplyBlock>,
    /// Second- and third-line truck points (59.44): the Logistics Game's.
    #[serde(default)]
    pub trucks: Vec<TruckBlock>,
    /// The repair facilities that exist at the start; none listed means
    /// 22.31's own list (R-099).
    #[serde(default)]
    pub repair: Vec<RepairBlock>,
    #[serde(default)]
    pub reinforcements: Vec<String>,
    #[serde(default)]
    pub special: Vec<String>,
    /// The Commonwealth fleet's block; only `first_sail` is read.
    #[serde(default)]
    pub fleet: Option<FleetSetup>,
    /// Tanks that start the scenario broken down (61.38, 62.32, 63.42).
    #[serde(default)]
    pub broken_down: Vec<BrokenDown>,
    /// The units held in a city at the start and let out a few a stage
    /// (61.38, R-159).
    #[serde(default)]
    pub release: Option<Release>,
    /// Arrivals the scenario sets in place of the Reinforcement
    /// Schedule's (R-181): a unit named here comes by this row, and its
    /// schedule rows do not apply in this scenario.
    #[serde(default)]
    pub arrivals: Vec<ScenarioArrival>,
    /// Hexes that must each hold a unit of this side once it has set up.
    #[serde(default)]
    pub must_occupy: Vec<HexId>,
}

/// Units that enter play at `at` in the placement's hexes, each with its
/// OA sheet, in phase D like a schedule row (R-181).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioArrival {
    pub at: GameTime,
    pub units: Vec<UnitId>,
    pub placement: Placement,
    /// First-line trucks that come with them.
    #[serde(default)]
    pub trucks: Option<Trucks>,
    /// The cohesion level the arriving units start at (6.2x).
    #[serde(default)]
    pub cohesion: i32,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A release schedule (61.38, R-159): units in `from` at the start may not
/// leave before `first`, then `per_opstage` a stage, each non-HQ counter
/// one; a `counts_as_one` unit with everything attached to it counts once,
/// and a `formations` row adds its own allowance on top.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub from: Placement,
    pub first: GameTime,
    pub per_opstage: u32,
    #[serde(default)]
    pub counts_as_one: Vec<UnitId>,
    #[serde(default)]
    pub free: Vec<ReleaseFree>,
    #[serde(default)]
    pub formations: Vec<ReleaseFormation>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A unit outside the limit from `from` on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseFree {
    pub unit: UnitId,
    pub from: GameTime,
}

/// A formation's own allowance, from `from` on: `tank_battalions` and
/// `other_battalions` a stage, over and above `per_opstage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseFormation {
    /// The formation's HQ.
    pub unit: UnitId,
    pub from: GameTime,
    pub tank_battalions: ReleaseAllowance,
    pub other_battalions: ReleaseAllowance,
}

/// So many a stage; tanks only once `min_repaired` (a share, kept in
/// hundredths) of the formation's tank TOE points are repaired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseAllowance {
    pub per_opstage: u32,
    #[serde(default, rename = "min_repaired", with = "hundredths")]
    pub min_repaired_pct: Option<u32>,
}

/// A share in [0, 1] as whole hundredths, so the set-up stays `Eq`.
mod hundredths {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<u32>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(p) => s.serialize_f64(f64::from(*p) / 100.0),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
        let v = Option::<f64>::deserialize(d)?;
        Ok(v.map(|f| (f * 100.0).round() as u32))
    }
}

/// One `broken_down` row: either `weapon` × `points` loose at
/// `placement`, assigned to no unit, or (`all_tanks`) every tank TOE
/// point `units` and what is assigned to them start with. No repair of
/// them may begin before `repair_from`; `None`: at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokenDown {
    #[serde(default)]
    pub placement: Option<Placement>,
    /// A `weapon-systems.json` row id.
    #[serde(default)]
    pub weapon: Option<String>,
    #[serde(default)]
    pub points: Option<u32>,
    #[serde(default)]
    pub units: Vec<UnitId>,
    #[serde(default)]
    pub all_tanks: bool,
    pub repair_from: Option<GameTime>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A scenario's fleet block (`sides.cw.fleet`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetSetup {
    /// No warship sails before this OpStage; `None` sets no bar.
    #[serde(default)]
    pub first_sail: Option<GameTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Initiative {
    pub side: Side,
    /// Held until the end of this OpStage; then the normal rule (7.0).
    pub through: GameTime,
}

/// The blocks an abstraction gives a side; only `supply` is read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideOverride {
    pub supply: Option<Vec<SupplyBlock>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Abstraction {
    #[serde(default)]
    pub replaces: BTreeMap<Side, SideOverride>,
    #[serde(default)]
    pub adds: BTreeMap<Side, SideOverride>,
    pub motorisation: Option<Motorisation>,
}

/// A truck class (59.63).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TruckClass {
    Light,
    Medium,
    Heavy,
}

/// How truck points become motorisation points (32.5, 59.63): each truck
/// point of a class in `from` is one motorisation point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Motorisation {
    pub from: Vec<TruckClass>,
    /// Printed unattached starting points (61.72), placed by their owner
    /// at set-up within `placement` (R-160).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unattached: Vec<Unattached>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A side's unattached motorisation points at the start (61.72): `count`
/// points its owner divides among the hexes of `placement` (R-160).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unattached {
    pub side: Side,
    pub count: u32,
    pub placement: Placement,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Abstractions {
    pub air: Option<Abstraction>,
    pub air_and_logistics: Option<Abstraction>,
    pub logistics: Option<Abstraction>,
}

/// How a scenario is won: a ladder of levels, or points for places held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VictoryKind {
    Levels,
    Points,
    /// Levels by how many of a list of hexes one side controls, control
    /// being the last occupation.
    Control,
}

/// A `control` victory: `counted` wins the highest level whose `min` hexes
/// it controls at the end, else `otherwise` happens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub hexes: Vec<HexId>,
    /// Who controls a hex nobody has occupied yet.
    pub initial: Side,
    pub counted: Side,
    pub levels: Vec<ControlLevel>,
    pub otherwise: ControlResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlLevel {
    pub min: usize,
    pub level: VictoryLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlResult {
    pub side: Side,
    pub level: VictoryLevel,
}

/// A level of victory, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VictoryLevel {
    /// A win the scenario gives no grade to.
    Victory,
    Marginal,
    Tactical,
    Decisive,
    Strategic,
}

impl fmt::Display for VictoryLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            VictoryLevel::Victory => "victory",
            VictoryLevel::Marginal => "marginal",
            VictoryLevel::Tactical => "tactical",
            VictoryLevel::Decisive => "decisive",
            VictoryLevel::Strategic => "strategic",
        })
    }
}

/// A place to hold at the end: a placement (its `constraint` is a
/// sentence the engine cannot check); `any_hex` means one hex of it is
/// enough.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Objective {
    pub hold: Placement,
    #[serde(default)]
    pub any_hex: bool,
    /// Hold this many whole places of `place_kinds` in the region (R-187).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub place_kinds: Vec<crate::map::PlaceKind>,
    /// Groups of place ids that count once between them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counted_once: Vec<Vec<String>>,
}

/// Where a holding unit's route must reach (R-110): any hex of these
/// places, these hexes, or this sheet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplyTrace {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hexes: Vec<HexId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<char>,
}

/// One rung of a levels ladder: every `all_of` objective, at least one
/// `any_of` if any are listed, by units meeting the supply condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    pub side: Side,
    pub level: VictoryLevel,
    pub all_of: Vec<Objective>,
    #[serde(default)]
    pub any_of: Vec<Objective>,
    /// The supply sentence as cna wrote it.
    pub supply: Option<String>,
    pub supply_trace: Option<SupplyTrace>,
}

/// A place scored in a points victory, by whichever side holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointsObjective {
    pub place: Option<String>,
    #[serde(default)]
    pub hexes: Vec<HexId>,
    pub axis: i32,
    pub cw: i32,
}

/// A points victory's level by margin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Margin {
    pub min: i32,
    pub level: String,
    /// The side that wins this band whoever is ahead (R-184).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
}

/// Failing every levels row, each side's TOE points of land units on its
/// named sheet decide `level` (R-183).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToeOnSheet {
    pub level: VictoryLevel,
    pub sheets: SheetsBySide,
    /// OA units whose points are not counted.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// An HQ's own TOE points count.
    #[serde(default)]
    pub hq: bool,
    /// Gun TOE points count beside infantry and armour.
    #[serde(default)]
    pub guns: bool,
    /// Broken-down points on the sheet, assigned to no unit, count for
    /// their owner.
    #[serde(default)]
    pub broken_down: bool,
    /// Equal totals: `draw` (no victory), or the side that wins.
    #[serde(default)]
    pub tie: Option<String>,
}

/// Judged at the end, before the points: if no combat unit of `side` on
/// the map has `trace`, `winner` wins `level` (R-185).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutOff {
    pub side: Side,
    pub winner: Side,
    pub level: VictoryLevel,
    pub trace: SupplyTrace,
}

/// Under abstract supply, the test each scoring side's holders meet at
/// the end (R-186).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointsSupply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<SupplyTest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cw: Option<SupplyTest>,
}

impl PointsSupply {
    pub fn side(&self, side: Side) -> Option<&SupplyTest> {
        match side {
            Side::Axis => self.axis.as_ref(),
            Side::Cw => self.cw.as_ref(),
        }
    }
}

/// One side's end-of-game supply test: draw on a friendly supply unit
/// (32.16), or an R-110 route.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplyTest {
    #[serde(default)]
    pub draw: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<SupplyTrace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetsBySide {
    pub axis: char,
    pub cw: char,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Victory {
    pub kind: VictoryKind,
    #[serde(default)]
    pub levels: Vec<Level>,
    #[serde(default)]
    pub points: Vec<PointsObjective>,
    /// The hexes and ladder of a `control` victory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<Control>,
    #[serde(default)]
    pub margins: Vec<Margin>,
    /// Levels by the ratio of the larger total to the smaller (64.76),
    /// highest `over` first in the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ratios: Vec<Ratio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toe_on_sheet: Option<ToeOnSheet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_off: Option<CutOff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points_supply: Option<PointsSupply>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One rung of a ratio ladder: a ratio strictly above `over` reaches
/// `level` (`draw` names no victory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratio {
    /// The threshold in hundredths (2.5 → 250), so the type stays `Eq`.
    #[serde(serialize_with = "ser_hundredths", deserialize_with = "de_hundredths")]
    pub over: u32,
    pub level: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed: Option<String>,
}

fn de_hundredths<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let x = f64::deserialize(d)?;
    if x.is_nan() || x < 0.0 {
        return Err(serde::de::Error::custom("a ratio below zero"));
    }
    Ok((x * 100.0).round() as u32)
}

fn ser_hundredths<S: serde::Serializer>(over: &u32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f64(f64::from(*over) / 100.0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scenario {
    pub id: String,
    pub name: String,
    pub group: u8,
    pub extends: Option<String>,
    pub start: GameTime,
    pub end: GameTime,
    pub initiative: Option<Initiative>,
    /// Typed by the slice that reads it.
    pub construction: Option<Value>,
    pub victory: Option<Victory>,
    #[serde(default)]
    pub sides: BTreeMap<Side, SideSetup>,
    pub abstractions: Option<Abstractions>,
    /// The part of the sequence of play the scenario runs; none, all of it.
    #[serde(default)]
    pub sequence: Option<Sequence>,
    /// Rules modules the scenario leaves out, by the engine's names.
    #[serde(default)]
    pub modules_off: Vec<String>,
    /// The only map sheets in play; empty, all of them.
    #[serde(default)]
    pub playable_sheets: Vec<char>,
    /// Foot infantry and 0+ guns move as motorised (R-123's allowances).
    #[serde(default)]
    pub motorised_infantry: bool,
}

/// A phase of the OpStage a `sequence` may list, by the clock's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlayedPhase {
    InitiativeDeclaration,
    Weather,
    Organisation,
    Arrival,
    CwFleet,
    ReserveDesignation,
    MovementCombat,
    TruckConvoy,
    Rail,
    Repair,
    Patrol,
}

/// A restricted sequence of play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sequence {
    /// The phases that are played; the rest are passed over. The
    /// scenario's own arrivals land whether or not `arrival` is listed.
    pub phases: Vec<PlayedPhase>,
    /// Who is Player A every OpStage where no initiative is declared.
    pub player_a: Side,
    /// Whether the Reinforcement Schedule's rows arrive.
    #[serde(default)]
    pub scheduled_arrivals: bool,
}

/// The scenario's set-up works (`construction`, 59.12): its fortification
/// rows and its minefield sets, typed. Other keys of the block are read
/// where they are used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Works {
    #[serde(default)]
    pub fortifications: Vec<FortRow>,
    #[serde(default)]
    pub minefield_sets: Vec<MinefieldSet>,
}

/// A fortification row: `count` levels at `level`. With a `side`, that
/// player places them in the placement's area during its set-up; without,
/// the row fills the land hexes next to a place. An `up_to` row's count
/// is a maximum: its side may place fewer, or none (R-161).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FortRow {
    pub placement: Placement,
    pub level: u8,
    pub count: u32,
    #[serde(default)]
    pub side: Option<Side>,
    #[serde(default)]
    pub up_to: bool,
}

/// A side's set-up minefields (63.76–63.77): every `hexes` entry, `more`
/// of its choice, or (with no list) any in `placement` and `beyond`; of
/// them `real` real and `dummy` dummy, the owner choosing which. An
/// `up_to` set is optional: at most so many of each.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MinefieldSet {
    pub side: Side,
    #[serde(default)]
    pub hexes: Vec<HexId>,
    #[serde(default)]
    pub more: Option<MoreMinefields>,
    #[serde(default)]
    pub placement: Option<Placement>,
    /// Farther than `hexes` from `of`.
    #[serde(default)]
    pub beyond: Option<Beyond>,
    pub real: u32,
    pub dummy: u32,
    #[serde(default)]
    pub up_to: bool,
}

/// Fields beyond a set's list, of the owner's choice.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MoreMinefields {
    pub count: u32,
    pub placement: Placement,
}

/// More than `hexes` hexes from `of`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Beyond {
    pub of: HexId,
    pub hexes: u32,
}

fn read_value(src: &dyn Source, slug: &str) -> Result<Value> {
    crate::source::read_json(src, &format!("scenarios/{slug}.json"))
}

/// The file as a JSON object with its parent's blocks filled in.
pub(crate) fn read_merged(src: &dyn Source, slug: &str, depth: u8) -> Result<Value> {
    if depth > 8 {
        bail!("scenario {slug}: extends chain too deep");
    }
    let mut v = read_value(src, slug)?;
    if let Some(parent) = v.get("extends").and_then(Value::as_str) {
        let parent_slug = parent
            .strip_prefix("scenario:")
            .with_context(|| format!("scenario {slug}: bad extends {parent:?}"))?
            .to_owned();
        let base = read_merged(src, &parent_slug, depth + 1)?;
        let (Some(obj), Some(base)) = (v.as_object_mut(), base.as_object()) else {
            bail!("scenario {slug}: not an object");
        };
        for (k, val) in base {
            match (obj.get_mut(k), val) {
                // A child's `sides` names only the side blocks it changes
                // (The Long Retreat gives its reinforcements and keeps The
                // Last Chance's deployments): merge them side by side.
                (Some(Value::Object(mine)), Value::Object(theirs)) if k == "sides" => {
                    for (side, blocks) in theirs {
                        match (mine.get_mut(side), blocks) {
                            (Some(Value::Object(m)), Value::Object(t)) => {
                                for (b, bv) in t {
                                    m.entry(b.clone()).or_insert_with(|| bv.clone());
                                }
                            }
                            (None, _) => {
                                mine.insert(side.clone(), blocks.clone());
                            }
                            _ => {}
                        }
                    }
                }
                (None, _) => {
                    obj.insert(k.clone(), val.clone());
                }
                _ => {}
            }
        }
    }
    Ok(v)
}

impl Scenario {
    /// The `construction` block's fortification rows and minefield sets;
    /// none where the scenario has no block.
    pub fn works(&self) -> Result<Works> {
        match &self.construction {
            Some(c) => Works::deserialize(c).context("construction"),
            None => Ok(Works::default()),
        }
    }

    /// Loads `data/scenarios/<slug>.json`, following `extends`.
    pub fn load(slug: &str) -> Result<Scenario> {
        Scenario::load_from(&Fs, slug)
    }

    /// The same, from any `Source`.
    pub fn load_from(src: &dyn Source, slug: &str) -> Result<Scenario> {
        serde_json::from_value(read_merged(src, slug, 0)?)
            .with_context(|| format!("scenario {slug}"))
    }

    /// A side's set-up, empty if the file gives none.
    pub fn side(&self, side: Side) -> &SideSetup {
        static EMPTY: SideSetup = SideSetup {
            deployments: Vec::new(),
            supply: Vec::new(),
            trucks: Vec::new(),
            repair: Vec::new(),
            reinforcements: Vec::new(),
            special: Vec::new(),
            fleet: None,
            broken_down: Vec::new(),
            release: None,
            arrivals: Vec::new(),
            must_occupy: Vec::new(),
        };
        self.sides.get(&side).unwrap_or(&EMPTY)
    }

    /// The scenario as the Land Game alone plays it: each side block in
    /// `abstractions.air_and_logistics.replaces` replaces that side's block
    /// of the same name, and `adds` appends. Only `supply` is such a block
    /// today. A scenario with no such abstraction is returned unchanged.
    pub fn land_only(&self) -> Scenario {
        self.abstracted(false)
    }

    /// `land_only` for the game played with the Air Game (`air_game`):
    /// `abstractions.logistics` then, the Land and Air Games without the
    /// Logistics Game (33.0, 47.0), in place of
    /// `abstractions.air_and_logistics`.
    pub fn abstracted(&self, air_game: bool) -> Scenario {
        let mut s = self.clone();
        let Some(abs) = self.abstraction(air_game) else {
            return s;
        };
        for (side, over) in &abs.replaces {
            if let Some(supply) = &over.supply {
                s.sides.entry(*side).or_default().supply = supply.clone();
            }
        }
        for (side, over) in &abs.adds {
            if let Some(supply) = &over.supply {
                s.sides
                    .entry(*side)
                    .or_default()
                    .supply
                    .extend(supply.iter().cloned());
            }
        }
        s
    }

    /// The abstraction block a game without the Logistics Game applies.
    pub fn abstraction(&self, air_game: bool) -> Option<&Abstraction> {
        let abs = self.abstractions.as_ref()?;
        if air_game {
            abs.logistics.as_ref()
        } else {
            abs.air_and_logistics.as_ref()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::Country;
    use crate::time::GameTime;

    fn graziani() -> Scenario {
        Scenario::load("grazianis-offensive").unwrap()
    }

    #[test]
    fn graziani_loads() {
        let s = graziani();
        assert_eq!(s.id, "scenario:grazianis-offensive");
        assert_eq!(s.start, GameTime::new(1, 1));
        assert_eq!(s.end, GameTime::new(6, 3));
        let init = s.initiative.as_ref().unwrap();
        assert_eq!((init.side, init.through), (Side::Axis, GameTime::new(1, 3)));
        assert_eq!(s.side(Side::Axis).deployments.len(), 26);
        assert_eq!(s.side(Side::Cw).deployments.len(), 16);
        let entries =
            |side| -> usize { s.side(side).deployments.iter().map(|d| d.units.len()).sum() };
        assert_eq!(entries(Side::Axis), 48);
        assert_eq!(entries(Side::Cw), 32);
        assert_eq!(s.side(Side::Axis).supply.len(), 10);
        assert_eq!(s.side(Side::Cw).supply.len(), 5);
    }

    #[test]
    fn repair_blocks_name_each_side_s_facilities_22_31() {
        let s = graziani();
        let axis = &s.side(Side::Axis).repair;
        assert_eq!(axis.len(), 3);
        assert_eq!(
            axis[0].placement.sole(),
            Some(&Locator::Box(OffMapBox::Tripoli))
        );
        assert_eq!(axis[0].kind, FacilityKind::Major);
        assert_eq!(
            axis[1].placement.sole(),
            Some(&Locator::Place(vec!["tobruk".into()]))
        );
        assert_eq!(axis[1].kind, FacilityKind::Temporary);
        assert_eq!(s.side(Side::Cw).repair.len(), 2);
        // Rommel's Arrival lists none for the Axis: 22.31's own list
        // holds (R-099).
        let rommel = Scenario::load("rommels-arrival").unwrap();
        assert!(rommel.side(Side::Axis).repair.is_empty());
        assert_eq!(rommel.side(Side::Cw).repair.len(), 4);
    }

    #[test]
    fn the_long_retreat_keeps_the_last_chance_s_set_up_and_its_own_reinforcements() {
        let child = Scenario::load("the-long-retreat").unwrap();
        let parent = Scenario::load("the-last-chance").unwrap();
        for side in [Side::Cw, Side::Axis] {
            let (c, p) = (child.side(side), parent.side(side));
            assert!(!p.deployments.is_empty(), "{side:?}");
            assert_eq!(c.deployments.len(), p.deployments.len(), "{side:?}");
            assert_eq!(c.supply.len(), p.supply.len(), "{side:?}");
            assert_ne!(c.reinforcements, p.reinforcements, "{side:?}");
        }
    }

    #[test]
    fn italian_campaign_extends_graziani() {
        let s = Scenario::load("italian-campaign").unwrap();
        let g = graziani();
        assert_eq!(s.id, "scenario:italian-campaign");
        assert_eq!(s.extends.as_deref(), Some("scenario:grazianis-offensive"));
        assert_eq!(s.end, GameTime::new(20, 3));
        assert_eq!(s.sides, g.sides);
        assert_eq!(s.initiative, g.initiative);
        assert_eq!(s.abstractions, g.abstractions);
        assert_eq!(s.victory.as_ref().unwrap().kind, VictoryKind::Points);
        assert_eq!(g.victory.as_ref().unwrap().kind, VictoryKind::Levels);
    }

    #[test]
    fn graziani_victory_levels_are_typed() {
        let v = graziani().victory.unwrap();
        assert_eq!(v.kind, VictoryKind::Levels);
        assert_eq!(v.levels.len(), 6);
        let axis_strategic = &v.levels[0];
        assert_eq!(
            (axis_strategic.side, axis_strategic.level),
            (Side::Axis, VictoryLevel::Strategic)
        );
        assert_eq!(axis_strategic.all_of.len(), 1);
        assert!(axis_strategic.all_of[0].any_hex);
        assert!(matches!(
            &axis_strategic.all_of[0].hold.locators[0],
            Locator::Hexes(h) if h.len() == 7
        ));
        assert_eq!(
            axis_strategic.supply_trace,
            Some(SupplyTrace {
                places: vec![],
                hexes: vec![],
                sheet: Some('D'),
            })
        );
        let cw_tactical = &v.levels[3];
        assert_eq!(
            (cw_tactical.side, cw_tactical.level),
            (Side::Cw, VictoryLevel::Tactical)
        );
        assert_eq!(cw_tactical.all_of.len(), 3);
        assert!(!cw_tactical.all_of[0].any_hex);
        assert_eq!(
            cw_tactical.all_of[0].hold.locators[0],
            Locator::Place(vec!["sollum".into()])
        );
        assert_eq!(
            cw_tactical.supply_trace,
            Some(SupplyTrace {
                places: vec!["cairo".into()],
                hexes: vec![
                    HexId::parse("E3613").unwrap(),
                    HexId::parse("E3714").unwrap()
                ],
                sheet: None,
            })
        );
        assert!(cw_tactical.supply.is_some());
        assert!(VictoryLevel::Strategic > VictoryLevel::Decisive);
        assert!(VictoryLevel::Decisive > VictoryLevel::Tactical);
        // Rommel's Arrival: the Egyptian hold is a region (its count,
        // R-187, is not read yet).
        let r = Scenario::load("rommels-arrival").unwrap().victory.unwrap();
        let region = &r.levels[2].all_of[3].hold;
        assert_eq!(region.locators[0], Locator::Region(Country::Egypt));
        assert_eq!(r.levels[2].supply_trace, None);
    }

    #[test]
    fn the_italian_divisions_go_two_hexes_apart() {
        // 61.41 by R-136: the hexes between Ras el Ali and Nofilia, listed.
        let s = Scenario::load("rommels-arrival").unwrap();
        let p = &s.side(Side::Axis).deployments[2].placement;
        assert_eq!(p.apart, Some(2));
        let Some(Locator::Hexes(hexes)) = p.sole() else {
            panic!("{p:?}")
        };
        assert!(hexes.len() > 20, "{hexes:?}");
    }

    #[test]
    fn the_18th_australian_brigade_lands_at_alexandria_r_181() {
        let s = Scenario::load("rommels-arrival").unwrap();
        let [a] = s.side(Side::Cw).arrivals.as_slice() else {
            panic!("{:?}", s.side(Side::Cw).arrivals)
        };
        assert_eq!(a.at, GameTime::new(27, 1));
        assert_eq!(a.units.len(), 1);
        assert_eq!(a.units[0].as_str(), "unit:cw:18-aus");
        let Some(Locator::Place(ids)) = a.placement.sole() else {
            panic!("{:?}", a.placement)
        };
        assert_eq!(ids, &["alexandria-east", "alexandria-west"]);
        let t = a.trucks.unwrap();
        assert_eq!((t.light, t.medium, t.heavy), (12, 30, 10));
    }

    #[test]
    fn every_scenario_file_deserialises() {
        for slug in [
            "campaign-game",
            "desert-fox-campaign",
            "italian-campaign",
            "operation-crusader",
            "rommels-arrival",
            "short-campaign-game",
            "the-last-chance",
            "the-long-retreat",
        ] {
            Scenario::load(slug).unwrap_or_else(|e| panic!("{slug}: {e:#}"));
        }
        assert!(Scenario::load("no-such-scenario").is_err());
    }

    #[test]
    fn land_only_swaps_supply_for_supply_units() {
        let g = graziani();
        let s = g.land_only();
        let axis = &s.side(Side::Axis).supply;
        assert_eq!(axis.len(), 10);
        let count = |blocks: &[SupplyBlock], kind| -> u32 {
            blocks
                .iter()
                .filter(|b| b.kind == Some(kind))
                .map(|b| b.count)
                .sum()
        };
        assert_eq!(count(axis, SupplyKind::SupplyUnit), 22);
        assert_eq!(count(axis, SupplyKind::DummySupplyUnit), 6);
        let cw = &s.side(Side::Cw).supply;
        assert_eq!(cw.len(), 6);
        assert_eq!(count(cw, SupplyKind::SupplyUnit), 15);
        assert_eq!(count(cw, SupplyKind::DummySupplyUnit), 3);
        // The two `adds` blocks come last.
        assert!(matches!(cw[4].placement.locators[0], Locator::Hexes(ref h) if h.len() == 2));
        assert_eq!(
            cw[5].placement.locators[0],
            Locator::Place(vec!["cairo".into()])
        );
        // Everything else is untouched.
        assert_eq!(
            s.sides[&Side::Axis].deployments,
            g.sides[&Side::Axis].deployments
        );
        assert_eq!(s.start, g.start);
    }

    #[test]
    fn every_placement_variant_in_the_file_deserialises() {
        let s = graziani();
        let mut seen = std::collections::HashSet::new();
        for side in [Side::Axis, Side::Cw] {
            for d in &s.side(side).deployments {
                seen.insert(std::mem::discriminant(&d.placement.locators[0]));
            }
        }
        assert_eq!(seen.len(), 6, "hexes, place, box, within, region, sheets");
        let axis = &s.side(Side::Axis).deployments;
        assert_eq!(
            axis[22].placement.locators[0],
            Locator::Within {
                of: HexId::parse("C0716").unwrap(),
                hexes: 3
            }
        );
        assert_eq!(
            axis[21].placement.locators[0],
            Locator::Region(Country::Libya)
        );
        assert_eq!(
            axis[23].placement.locators[0],
            Locator::Sheets(vec!['A', 'B'])
        );
        assert_eq!(
            axis[25].placement.locators[0],
            Locator::Box(OffMapBox::Tripolitania)
        );
        let dump = &s.side(Side::Axis).supply[5];
        assert_eq!(dump.placement.not_within.as_ref().unwrap().hexes, 4);
        // Typed now (cna bd108b6): the Libyan part of sheet C.
        assert_eq!(
            dump.placement.locators,
            vec![Locator::Region(Country::Libya), Locator::Sheets(vec!['C'])]
        );
        assert_eq!(dump.placement.constraint, None);
        assert_eq!(dump.kind, Some(SupplyKind::Dump));
        // A supply-unit group in one hex, west of Mersa Matruh.
        let land = s.land_only();
        let west = land
            .side(Side::Cw)
            .supply
            .iter()
            .find(|b| {
                b.placement
                    .locators
                    .contains(&Locator::WestOf(HexId::parse("D3714").unwrap()))
            })
            .expect("a west-of block");
        assert!(west.placement.together);
        assert!(
            west.placement
                .locators
                .contains(&Locator::Sheets(vec!['D']))
        );
    }

    #[test]
    fn unit_entry_indicators() {
        let s = graziani();
        let cw = &s.side(Side::Cw).deployments;
        let aus = &cw[12].units[0];
        assert_eq!(
            aus.subject,
            Subject::Unit(UnitId::parse("unit:cw:6-aus-hq").unwrap())
        );
        assert_eq!(aus.status, Some(Status::InTraining));
        assert_eq!(aus.less.len(), 3);
        assert_eq!(
            cw[12].placement.locators,
            vec![Locator::Place(vec!["cairo".into(), "helwan".into()])]
        );
        let nz = &cw[11].units[0];
        assert!(nz.alone);
        let bardia = &s.side(Side::Axis).deployments[9].units[1];
        assert_eq!(
            bardia.subject,
            Subject::Formation("it:bardia-garrison-hex-c4321".into())
        );
        let trucks = s.side(Side::Axis).deployments[0].trucks.as_ref().unwrap();
        assert_eq!((trucks.light, trucks.medium, trucks.heavy), (10, 25, 10));
    }

    #[test]
    fn placement_round_trips_through_json() {
        let p = Placement {
            locators: vec![
                Locator::Place(vec!["a".into(), "b".into()]),
                Locator::Region(Country::Libya),
                Locator::Sheets(vec!['C']),
                Locator::WestOf(HexId::parse("C3714").unwrap()),
            ],
            not_within: Some(NotWithin {
                of: "enemy-unit".into(),
                hexes: 4,
            }),
            apart: Some(2),
            together: true,
            constraint: Some("x".into()),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Placement>(&json).unwrap(), p);
        let one = serde_json::from_str::<Placement>(r#"{"place":"a"}"#).unwrap();
        assert_eq!(one, Placement::of(Locator::Place(vec!["a".into()])));
        assert_eq!(serde_json::to_string(&one).unwrap(), r#"{"place":"a"}"#);
        let rommel =
            serde_json::from_str::<Placement>(r#"{"stacked_with":"german-unit"}"#).unwrap();
        assert_eq!(
            rommel,
            Placement::of(Locator::StackedWith(StackedWith::GermanUnit))
        );
        assert!(serde_json::from_str::<Placement>(r#"{"place":["a"]}"#).is_err());
        assert!(serde_json::from_str::<Placement>(r#"{"constraint":"x"}"#).is_err());
    }

    #[test]
    fn set_up_works_are_typed_63_76_63_77() {
        let lc = Scenario::load("the-last-chance").unwrap().works().unwrap();
        let axis_forts: Vec<&FortRow> = lc
            .fortifications
            .iter()
            .filter(|r| r.side == Some(Side::Axis))
            .collect();
        assert_eq!(axis_forts.len(), 1);
        assert_eq!((axis_forts[0].level, axis_forts[0].count), (1, 3));
        let sets = &lc.minefield_sets;
        assert_eq!(sets.len(), 4);
        assert_eq!((sets[0].side, sets[0].hexes.len()), (Side::Cw, 10));
        assert_eq!(sets[0].more.as_ref().unwrap().count, 5);
        assert_eq!((sets[1].real, sets[1].dummy, sets[1].up_to), (11, 3, false));
        assert!(sets[2].up_to && sets[2].placement.is_some());
        assert_eq!(sets[3].beyond.as_ref().unwrap().hexes, 5);
        let ra = Scenario::load("rommels-arrival").unwrap().works().unwrap();
        assert_eq!(ra.fortifications[0].side, Some(Side::Cw));
        assert!(ra.minefield_sets.is_empty());
        for slug in ["grazianis-offensive", "operation-crusader", "campaign-game"] {
            Scenario::load(slug).unwrap().works().unwrap();
        }
    }
}
