//! The Air Game's data (SPI §33–47): the aircraft characteristics chart,
//! the air tables slices 1 and 2 read, the fixed and off-map facilities,
//! and each scenario's `sides.*.air` block. None of these charts is in
//! the rulebook PDFs: they are cna's transcriptions, taken as they are.

use crate::errata::load_table;
use crate::map::HexId;
use crate::oa::Nation;
use crate::scenario::Placement;
use crate::source::Source;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The chart sub-table a type is listed in: fighters and fighter-bombers
/// (each flies with a pilot, 34.23) or everything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AircraftClass {
    Fighter,
    Bomber,
}

/// What a type may do (34.18, 39.15), from the chart's mission letters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub strafe: bool,
    pub bomb: bool,
    /// May bomb by night (41.41).
    pub night: bool,
    /// Strafes and bombs on one mission (39.2): the D column.
    pub dual: bool,
    pub recon: bool,
    pub transport: bool,
    /// May fly combat air patrol (40.21): the F column.
    pub cap: bool,
    /// May patrol by night (40.9x, 41.46).
    pub night_cap: bool,
    /// May be held to scramble (40.31): the S column.
    pub scramble: bool,
    /// By night alone: marked `*` or `0` there.
    pub night_scramble_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AircraftType {
    pub id: String,
    pub nation: Nation,
    pub name: String,
    pub class: AircraftClass,
    /// Hexes each way (34.11).
    pub range: u32,
    /// The range is for transfers only (the chart's `**`).
    pub transfer_only: bool,
    /// Air-to-air rating; `initiates` false where the chart brackets it.
    pub tac_air: u32,
    pub initiates: bool,
    pub maneuver: u32,
    /// Bomb points (34.14).
    pub bomb: u32,
    pub torpedo: u32,
    /// Fuel points a flight in the full game (34.17); §47 charges by
    /// squadron instead.
    pub fuel: u32,
    pub can: Capability,
    /// What the plane lifts, in quarters of a TOE point (the chart's
    /// Transport column, 42.31).
    pub lift: u32,
    /// What it lifts instead in supplies, in 24ths of a ton (42.31).
    pub hold: u32,
    /// The same aircraft in another configuration (34.12).
    pub alternative_of: Option<String>,
}

fn leading_number(s: &str) -> u32 {
    let digits: String = s
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(0)
}

fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The TOE points of a Transport entry, before its tonnage, in quarters.
fn lift(mark: &str) -> u32 {
    let points = mark
        .split(" or ")
        .next()
        .unwrap_or("")
        .trim_end_matches('P');
    match points {
        "1/4" => 1,
        "1/2" | "½" => 2,
        n => 4 * n.parse().unwrap_or(0),
    }
}

/// The tonnage of a Transport entry, after its TOE points, in 24ths.
fn hold(mark: &str) -> u32 {
    let Some((_, tons)) = mark.split_once(" or ") else {
        return 0;
    };
    let tons = tons.trim_end_matches("tons").trim();
    let whole: u32 = leading_number(tons);
    let half = if tons.ends_with('\u{bd}') || tons.ends_with("1/2") {
        12
    } else {
        0
    };
    if tons == "1/2" { 12 } else { whole * 24 + half }
}

fn aircraft(row: &Value) -> Result<AircraftType> {
    let id = row["id"].as_str().context("aircraft row without id")?;
    let class: AircraftClass =
        serde_json::from_value(row["table"].clone()).with_context(|| format!("{id}: table"))?;
    let mark = |k: &str| row["missions"][k].as_str().filter(|m| *m != ".");
    let bomb = text(&row["bomb"]);
    let (bombs, torpedo) = match bomb.split_once('/') {
        Some((b, t)) => (leading_number(b), leading_number(t)),
        None => (leading_number(&bomb), 0),
    };
    let tac = text(&row["tac_air"]);
    let range = text(&row["range"]);
    // F is "combat air patrol and strafing", D "strafing and any
    // bombing" (`S`: strafing only, the Lysander), B bombing.
    let dual = mark("D").is_some_and(|m| m != "S");
    let strafe = mark("D").is_some() || mark("F").is_some();
    let can = Capability {
        strafe,
        bomb: (dual || mark("B").is_some()) && bombs > 0,
        night: mark("B") == Some("N") || mark("D") == Some("N"),
        dual: dual && bombs > 0,
        recon: mark("R").is_some(),
        transport: mark("Transport").is_some(),
        cap: mark("F").is_some(),
        night_cap: mark("F") == Some("N"),
        scramble: mark("S").is_some(),
        night_scramble_only: matches!(mark("S"), Some("*" | "0")),
    };
    Ok(AircraftType {
        id: id.to_owned(),
        nation: serde_json::from_value(row["nation"].clone())
            .with_context(|| format!("{id}: nation"))?,
        name: row["aircraft"].as_str().unwrap_or(id).to_owned(),
        class,
        range: leading_number(&range),
        transfer_only: range.ends_with("**"),
        tac_air: leading_number(&tac),
        initiates: !tac.starts_with('('),
        maneuver: leading_number(&text(&row["maneuver"])),
        bomb: bombs,
        torpedo,
        fuel: leading_number(&text(&row["fuel"])),
        can,
        hold: mark("Transport").map_or(0, hold),
        lift: mark("Transport").map_or(0, lift),
        alternative_of: row["alternative_of"].as_str().map(str::to_owned),
    })
}

/// A dice range read in order (11–66) or a plain span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub from: u32,
    pub to: Option<u32>,
}

impl Span {
    pub fn holds(&self, n: u32) -> bool {
        n >= self.from && self.to.is_none_or(|t| n <= t)
    }
}

/// The Aircraft Refit Table (38.38), by squadron.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RefitTable {
    pub by_squadron: Vec<RefitRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RefitRow {
    pub die: Span,
    pub percent_refitted: u32,
}

impl RefitTable {
    /// The percentage refitted on a modified roll; past the table's end,
    /// its last row.
    pub fn percent(&self, roll: u32) -> u32 {
        self.by_squadron
            .iter()
            .find(|r| r.die.holds(roll))
            .or(self.by_squadron.last())
            .map_or(0, |r| r.percent_refitted)
    }
}

/// The Air Bombardment Table (41.5) with E-056 applied.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AirBombardment {
    pub columns: Vec<Value>,
    pub groups: Vec<BombardmentTargets>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BombardmentTargets {
    pub id: String,
    pub targets: Vec<String>,
    pub rows: Vec<BombardmentRow>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BombardmentRow {
    pub result: Value,
    pub dice: Vec<Option<Span>>,
}

impl AirBombardment {
    /// The column `points` bomb points enter, or none for no points.
    pub fn column(&self, points: u32) -> Option<usize> {
        self.columns.iter().position(|c| {
            serde_json::from_value::<Span>(c["bomb"].clone()).is_ok_and(|s| s.holds(points))
        })
    }

    /// The result against `target` in `column` on the two-dice reading.
    pub fn result(&self, target: &str, column: usize, reading: u32) -> Option<&Value> {
        let group = self
            .groups
            .iter()
            .find(|g| g.targets.iter().any(|t| t == target))?;
        group
            .rows
            .iter()
            .find(|r| {
                r.dice
                    .get(column)
                    .copied()
                    .flatten()
                    .is_some_and(|s| s.holds(reading))
            })
            .map(|r| &r.result)
    }
}

/// The Strafing Table (40.8).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Strafing {
    pub columns: Vec<Span>,
    pub rows: Vec<StrafingRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StrafingRow {
    pub result: u32,
    pub dice: Vec<Option<Span>>,
}

impl Strafing {
    /// The result for `tac_air` points shifted `shift` columns; none
    /// where no points strafe or the shift runs off the left.
    pub fn result(&self, tac_air: u32, shift: i32, reading: u32) -> Option<u32> {
        let at = self.columns.iter().position(|c| c.holds(tac_air))?;
        let column = i32::try_from(at).ok()? + shift;
        if column < 0 {
            return None;
        }
        let column = (column as usize).min(self.columns.len() - 1);
        self.rows
            .iter()
            .find(|r| {
                r.dice
                    .get(column)
                    .copied()
                    .flatten()
                    .is_some_and(|s| s.holds(reading))
            })
            .map(|r| r.result)
    }
}

/// The Air Reconnaissance of Land Units Table (42.27).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Reconnaissance {
    pub planes_per_plus_one: u32,
    pub rows: Vec<ReconRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReconRow {
    pub roll: Span,
    pub reveal: Option<u32>,
    pub all: bool,
}

impl Reconnaissance {
    /// How many battalion-equivalents are revealed on a die of `die`
    /// with `planes` over the hex; none means every unit.
    pub fn reveal(&self, die: u32, planes: u32) -> Option<u32> {
        let roll = die + planes / self.planes_per_plus_one.max(1);
        match self.rows.iter().find(|r| r.roll.holds(roll)) {
            Some(r) if r.all => None,
            Some(r) => Some(r.reveal.unwrap_or(0)),
            None => Some(0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FacilityType {
    Airfield,
    #[serde(alias = "air-landing-strip")]
    LandingStrip,
    FlyingBoatBasin,
    FlyingBoatAlightingArea,
}

impl FacilityType {
    /// Maximum capacity in squadrons (36.12, 36.2–36.4).
    pub fn max_capacity(self) -> u32 {
        match self {
            FacilityType::Airfield => 6,
            FacilityType::LandingStrip | FacilityType::FlyingBoatAlightingArea => 1,
            FacilityType::FlyingBoatBasin => 3,
        }
    }

    pub fn takes_flying_boats(self) -> bool {
        matches!(
            self,
            FacilityType::FlyingBoatBasin | FacilityType::FlyingBoatAlightingArea
        )
    }
}

/// A facility printed on the map or a box (36.5, 44.12).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FixedFacility {
    pub id: String,
    pub name: String,
    /// `malta`, `off-map` or `mediterranean`.
    pub area: String,
    pub kind: FacilityType,
    #[serde(rename = "box")]
    pub box_id: Option<String>,
    pub max_capacity: Option<u32>,
}

/// A Commonwealth base beyond map E (36.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CwBase {
    pub id: String,
    pub name: String,
    pub flying_boat_basin: bool,
    pub entry_hex: HexId,
    pub hexes: u32,
    pub max_squadrons: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DistancePlace {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub hexes: Vec<HexId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DistanceRow {
    pub a: String,
    pub b: String,
    /// None: the chart's P, no direct flight (R-168).
    pub hexes: Option<u32>,
}

/// The Air Distance Chart (37.4) and the off-map facilities' chart.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OffMapAir {
    pub places: Vec<DistancePlace>,
    pub rows: Vec<DistanceRow>,
    pub commonwealth_bases: Vec<CwBase>,
}

impl OffMapAir {
    /// The row joining two chart points, whichever way round.
    pub fn row(&self, a: &str, b: &str) -> Option<&DistanceRow> {
        self.rows
            .iter()
            .find(|r| (r.a == a && r.b == b) || (r.a == b && r.b == a))
    }
}

/// A port of the Port Capacity and Efficiency Level Chart (55.3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Port {
    pub port: String,
    pub efficiency_level: u32,
}

/// A row of the Mining Harbor by Plane Table (41.52): the die at or under
/// which six planes of this average bomb load lay a mine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct MiningRow {
    pub bombload: Span,
    pub mined: u32,
}

/// A span of a signed number; an open end is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Signed {
    pub from: Option<i32>,
    pub to: Option<i32>,
}

impl Signed {
    pub fn holds(&self, n: i32) -> bool {
        self.from.is_none_or(|f| n >= f) && self.to.is_none_or(|t| n <= t)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ScrambleRow {
    pub distance: Span,
    pub scramble: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct KillRow {
    pub differential: Signed,
    pub kill_max: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ManeuverRow {
    pub differential: Span,
    pub adjustment: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FlakRow {
    pub result: u32,
    pub dice: Vec<Option<Span>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FlakOther {
    pub destroyed: Vec<FlakRow>,
    pub aborted: Vec<FlakRow>,
}

/// The Anti-Aircraft Results Table (46.3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Flak {
    pub columns: Vec<Span>,
    pub fighter_missions: Vec<FlakRow>,
    pub other_missions: FlakOther,
}

impl Flak {
    pub fn read(&self, rows: &[FlakRow], column: usize, dice: u32) -> u32 {
        rows.iter()
            .find(|r| {
                r.dice
                    .get(column)
                    .copied()
                    .flatten()
                    .is_some_and(|s| s.holds(dice))
            })
            .map_or(0, |r| r.result)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShotDown {
    pub plane: String,
    pub pilot: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecoveryRow {
    pub die: Span,
    pub shot_down: ShotDown,
}

impl AirData {
    /// 40.4: the die at or under which a scramble over `distance` hexes
    /// finds the enemy; none past the table.
    pub fn scramble_need(&self, distance: u32) -> u32 {
        self.scramble
            .iter()
            .find(|r| r.distance.holds(distance))
            .map_or(0, |r| r.scramble)
    }

    /// 45.5: the highest two-dice reading that kills.
    pub fn kill_max(&self, differential: i32) -> Option<u32> {
        self.kill
            .iter()
            .find(|r| r.differential.holds(differential))
            .and_then(|r| r.kill_max)
    }

    /// 45.4: the Tacair points a difference in manoeuvre is worth.
    pub fn maneuver_adjustment(&self, difference: u32) -> u32 {
        self.maneuver
            .iter()
            .find(|r| r.differential.holds(difference))
            .map_or(0, |r| r.adjustment)
    }

    /// 45.63, 45.66: for a fighter shot down, whether the plane and the
    /// pilot come back.
    pub fn recovery(&self, die: u32) -> (bool, bool) {
        self.recovery
            .iter()
            .find(|r| r.die.holds(die))
            .map_or((false, false), |r| {
                (
                    r.shot_down.plane == "repairable",
                    r.shot_down.pilot == "survives",
                )
            })
    }
}

/// A starting facility: at a hex, or a fixed one by id.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum FacilityEntry {
    /// Facilities the owner places anywhere the placement allows.
    Placed {
        kind: FacilityType,
        count: u32,
        placement: Placement,
        #[serde(default)]
        name: Option<String>,
    },
    Fixed {
        fixed: String,
        /// Where the scenario has it reduced.
        #[serde(default)]
        capacity: Option<u32>,
    },
    AtHex {
        kind: FacilityType,
        hex: HexId,
        name: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlaneRow {
    #[serde(rename = "type")]
    pub printed: String,
    pub aircraft_id: String,
    #[serde(alias = "count")]
    pub available: u32,
    /// None where the block says all are (`all_refitted`).
    #[serde(default)]
    pub refitted: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MaltaPlaneRow {
    #[serde(rename = "type")]
    pub printed: String,
    pub aircraft_id: String,
    #[serde(alias = "available")]
    pub count: u32,
    /// Planes ready and refitted; none where the block says all are.
    #[serde(default, alias = "refitted")]
    pub ready: Option<u32>,
}

/// Pilots by rating (40.15).
pub type PilotCounts = BTreeMap<u8, u32>;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MaltaAir {
    pub planes: Vec<MaltaPlaneRow>,
    #[serde(default, deserialize_with = "pilots")]
    pub pilots: PilotCounts,
    pub aa_points: u32,
    /// The fields' capacity in all; none for their standard levels.
    #[serde(deserialize_with = "number_or_words")]
    pub facility_levels: Option<u32>,
    #[serde(default)]
    pub all_refitted: bool,
}

/// A figure, or the words a scenario prints instead ("as per the Air
/// Game rules"), read as none.
fn number_or_words<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    Ok(Value::deserialize(d)?
        .as_u64()
        .and_then(|n| u32::try_from(n).ok()))
}

/// Pilots by rating, none where the scenario has them rolled for.
fn pilots_or_words<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<PilotCounts>, D::Error> {
    let v = Value::deserialize(d)?;
    let Some(map) = v.as_object() else {
        return Ok(None);
    };
    map.iter()
        .map(|(k, n)| {
            Ok((
                k.parse().map_err(serde::de::Error::custom)?,
                n.as_u64().unwrap_or(0) as u32,
            ))
        })
        .collect::<Result<_, D::Error>>()
        .map(Some)
}

/// Planes listed, or none where the scenario names them by the
/// reinforcement chart.
fn planes_or_words<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<PlaneRow>>, D::Error> {
    let v = Value::deserialize(d)?;
    if !v.is_array() {
        return Ok(None);
    }
    serde_json::from_value(v)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

/// Planes of one type in a squadron the scenario stations.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StationedPlanes {
    pub aircraft_id: String,
    pub count: u32,
}

/// Planes the scenario stations at one place: one type, or several.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Stationed {
    #[serde(default)]
    pub hex: Option<HexId>,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub aircraft_id: Option<String>,
    #[serde(default)]
    pub available: Option<u32>,
    #[serde(default)]
    pub planes: Vec<StationedPlanes>,
    #[serde(default)]
    pub sgsu: Option<u32>,
}

fn pilots<'de, D: serde::Deserializer<'de>>(d: D) -> Result<PilotCounts, D::Error> {
    let raw = BTreeMap::<String, u32>::deserialize(d)?;
    raw.into_iter()
        .map(|(k, v)| Ok((k.parse().map_err(serde::de::Error::custom)?, v)))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RefitFrom {
    pub game_turn: u8,
    pub opstage: u8,
}

/// One side's air forces in one theatre.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Force {
    #[serde(default)]
    pub planes: Vec<PlaneRow>,
    #[serde(default, deserialize_with = "pilots")]
    pub pilots: PilotCounts,
    /// None where the Air Game's own limit (34.82) says.
    #[serde(default, deserialize_with = "number_or_words")]
    pub sgsu: Option<u32>,
    #[serde(default)]
    pub free_french_same_squadron: Vec<String>,
    /// Planes stationed by place rather than divided freely.
    #[serde(default)]
    pub squadrons: Vec<Stationed>,
    #[serde(default)]
    pub all_refitted: bool,
    #[serde(default)]
    pub one_sgsu_per_squadron: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SideAir {
    #[serde(default)]
    pub facilities: Vec<FacilityEntry>,
    /// The Axis writes its force at the top level.
    #[serde(flatten)]
    pub force: Force,
    pub north_africa: Option<Force>,
    pub malta: Option<MaltaAir>,
    pub refit_from: Option<RefitFrom>,
    /// The German force beside the Italian, listed or by the chart.
    #[serde(default)]
    pub german_planes: Vec<PlaneRow>,
    #[serde(default, deserialize_with = "planes_or_words")]
    pub german: Option<Vec<PlaneRow>>,
    #[serde(default, deserialize_with = "pilots_or_words")]
    pub german_pilots: Option<PilotCounts>,
    #[serde(default, deserialize_with = "number_or_words")]
    pub german_sgsu: Option<u32>,
    /// German bombers standing on Crete.
    #[serde(default)]
    pub crete: Vec<PlaneRow>,
}

impl SideAir {
    /// The force based in North Africa.
    pub fn africa(&self) -> &Force {
        self.north_africa.as_ref().unwrap_or(&self.force)
    }
}

/// Truck points a scenario lists at air facilities, its second and third
/// line (47.52).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FacilityTrucks {
    pub medium: u32,
    pub heavy: u32,
}

/// A Game-Turn or a run of them, as the reinforcement charts print it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Turns {
    pub from: u8,
    pub to: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Arrival {
    pub aircraft_id: String,
    /// None where the printed figure is unreadable: none are delivered.
    pub count: Option<u32>,
}

/// Squadrons to be withdrawn (34.85): `role` is `cap`, `bombing` or
/// `reconnaissance`; `mark` the chart's footnote sign.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Withdrawal {
    pub squadrons: u32,
    pub role: String,
    #[serde(default)]
    pub mark: Option<String>,
}

/// One period of a reinforcement chart (34.86, 34.87).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ScheduleRow {
    pub game_turns: Turns,
    pub arrivals: Vec<Arrival>,
    #[serde(default)]
    pub withdrawals: Vec<Withdrawal>,
}

/// One nation's Pilot Arrival Table (34.88, 34.89).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PilotTable {
    pub nation: Nation,
    /// The first and last month it covers, `YYYY-MM`.
    pub from: String,
    pub to: String,
    pub rows: Vec<PilotRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PilotRow {
    pub dice: u8,
    /// How many of ratings 1 to 4.
    pub pilots: Vec<u32>,
}

/// Everything the Air Game reads besides the land game's own data.
#[derive(Debug, Clone, PartialEq)]
pub struct AirData {
    /// The Axis Truck Production Chart (20.66a), for 47.53.
    pub axis_trucks: Vec<TruckRow>,
    /// The Commonwealth Truck Production Table (20.78), for 47.53.
    pub cw_trucks: CwTrucks,
    /// Malta: the raid tables (44.25, 44.29) and construction (44.13).
    pub malta: Malta,
    /// Convoy reconnaissance (42.53): planes on a lane and the two-dice
    /// reading at or under which the Axis must answer.
    pub convoy_recon: Vec<ConvoyReconRow>,
    pub types: BTreeMap<String, AircraftType>,
    pub refit: RefitTable,
    pub bombardment: AirBombardment,
    pub strafing: Strafing,
    pub recon: Reconnaissance,
    pub ports: Vec<Port>,
    pub mining: Vec<MiningRow>,
    pub scramble: Vec<ScrambleRow>,
    pub kill: Vec<KillRow>,
    pub maneuver: Vec<ManeuverRow>,
    pub flak: Flak,
    pub recovery: Vec<RecoveryRow>,
    pub fixed: Vec<FixedFacility>,
    pub off_map: OffMapAir,
    /// The Commonwealth's aircraft due and squadrons withdrawn (34.86).
    pub cw_schedule: Vec<ScheduleRow>,
    /// The Axis's aircraft due (34.87).
    pub axis_schedule: Vec<ScheduleRow>,
    pub pilot_arrival: Vec<PilotTable>,
    /// `sides.*.air`, for the sides the scenario gives one.
    pub sides: BTreeMap<String, SideAir>,
    /// The anti-aircraft points printed in the Tripoli and Tunisia boxes
    /// (41.85), by box.
    pub printed_flak: BTreeMap<String, u32>,
    /// Second- and third-line trucks at air facilities, by side.
    pub facility_trucks: BTreeMap<String, FacilityTrucks>,
}

impl AirData {
    /// The tables, and `scenario`'s air blocks.
    pub fn load_from(src: &dyn Source, scenario: &str) -> Result<AirData> {
        let table = |name: &str| load_table(src, name);
        let parse = |name: &str| -> Result<Value> { table(name) };
        let mut types = BTreeMap::new();
        for row in parse("aircraft-characteristics")?["rows"]
            .as_array()
            .context("aircraft-characteristics: rows")?
        {
            let t = aircraft(row)?;
            types.insert(t.id.clone(), t);
        }
        fn typed<T: serde::de::DeserializeOwned>(src: &dyn Source, name: &str) -> Result<T> {
            serde_json::from_value(load_table(src, name)?).with_context(|| name.to_owned())
        }
        let fixed = serde_json::from_value(table("fixed-air-facilities")?["rows"].clone())
            .context("fixed-air-facilities")?;
        let merged = crate::scenario::read_merged(src, scenario, 0)?;
        let mut sides = BTreeMap::new();
        let mut facility_trucks = BTreeMap::new();
        for side in ["axis", "cw"] {
            let block = &merged["sides"][side];
            if !block["air"].is_null() {
                let air: SideAir = serde_json::from_value(block["air"].clone())
                    .with_context(|| format!("{scenario}: sides.{side}.air"))?;
                sides.insert(side.to_owned(), air);
            }
            let mut trucks = FacilityTrucks::default();
            for row in block["trucks"].as_array().into_iter().flatten() {
                if row["use"] == "air-facility" {
                    trucks.medium += row["trucks"]["medium"].as_u64().unwrap_or(0) as u32;
                    trucks.heavy += row["trucks"]["heavy"].as_u64().unwrap_or(0) as u32;
                }
            }
            facility_trucks.insert(side.to_owned(), trucks);
        }
        let printed_flak = table("printed-flak")?["rows"]
            .as_array()
            .context("printed-flak: rows")?
            .iter()
            .filter_map(|r| {
                Some((
                    r["box"].as_str()?.to_owned(),
                    u32::try_from(r["aa_points"].as_u64()?).ok()?,
                ))
            })
            .collect();
        Ok(AirData {
            printed_flak,
            axis_trucks: serde_json::from_value(
                load_table(src, "axis-replacement-pool")?["trucks"]["rows"].clone(),
            )
            .context("axis-replacement-pool trucks")?,
            cw_trucks: serde_json::from_value(load_table(src, "cw-production")?["trucks"].clone())
                .context("cw-production trucks")?,
            convoy_recon: serde_json::from_value(
                load_table(src, "convoy-reconnaissance")?["rows"].clone(),
            )
            .context("convoy-reconnaissance")?,
            malta: Malta {
                availability: serde_json::from_value(
                    load_table(src, "axis-malta-availability")?["rows"].clone(),
                )
                .context("axis-malta-availability")?,
                commitment: serde_json::from_value(
                    load_table(src, "axis-malta-commitment")?["rows"].clone(),
                )
                .context("axis-malta-commitment")?,
                construction: serde_json::from_value(
                    load_table(src, "malta-construction")?["rows"].clone(),
                )
                .context("malta-construction")?,
            },
            types,
            refit: typed(src, "aircraft-refit")?,
            bombardment: typed(src, "air-bombardment")?,
            strafing: typed(src, "strafing")?,
            recon: typed(src, "air-reconnaissance")?,
            ports: serde_json::from_value(load_table(src, "port-capacity")?["rows"].clone())
                .context("port-capacity")?,
            mining: serde_json::from_value(load_table(src, "harbour-mining")?["rows"].clone())
                .context("harbour-mining")?,
            scramble: serde_json::from_value(load_table(src, "scramble")?["rows"].clone())
                .context("scramble")?,
            kill: serde_json::from_value(load_table(src, "tacair-kill")?["rows"].clone())
                .context("tacair-kill")?,
            maneuver: serde_json::from_value(
                load_table(src, "maneuver-adjustment")?["rows"].clone(),
            )
            .context("maneuver-adjustment")?,
            flak: typed(src, "anti-aircraft-results")?,
            recovery: serde_json::from_value(
                load_table(src, "pilot-plane-recovery")?["rows"].clone(),
            )
            .context("pilot-plane-recovery")?,
            fixed,
            off_map: typed(src, "air-off-map-distances")?,
            cw_schedule: serde_json::from_value(
                load_table(src, "air-reinforcement-schedule")?["rows"].clone(),
            )
            .context("air-reinforcement-schedule")?,
            axis_schedule: serde_json::from_value(
                load_table(src, "axis-air-reinforcement-schedule")?["rows"].clone(),
            )
            .context("axis-air-reinforcement-schedule")?,
            pilot_arrival: serde_json::from_value(
                load_table(src, "pilot-arrival")?["nations"].clone(),
            )
            .context("pilot-arrival")?,
            sides,
            facility_trucks,
        })
    }
}

/// One truck class of the Axis chart (20.66a).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct TruckRow {
    pub item: String,
    pub periods: Vec<TruckPeriod>,
}

/// The most points a turn while the period lasts.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct TruckPeriod {
    pub max: u32,
    pub from_turn: u8,
    pub to_turn: Option<u8>,
}

/// The Commonwealth's die roll for trucks (20.78).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CwTrucks {
    pub arrive_turns_later: u8,
    pub rows: Vec<CwTruckRow>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CwTruckRow {
    pub die: u8,
    pub turns_1_30: TruckDraw,
    pub turns_31_107: TruckDraw,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct TruckDraw {
    pub medium: u32,
    pub heavy: u32,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ConvoyReconRow {
    pub planes: OpenSpan,
    pub respond: u32,
}

/// `to` none for "and more".
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct OpenSpan {
    pub from: u32,
    pub to: Option<u32>,
}

impl AirData {
    /// Whether `planes` over a lane get an answer on `reading` (42.53).
    pub fn convoy_answers(&self, planes: u32, reading: u32) -> bool {
        self.convoy_recon.iter().any(|r| {
            planes >= r.planes.from
                && r.planes.to.is_none_or(|t| planes <= t)
                && reading <= r.respond
        })
    }
}

/// The Axis's raid tables and Malta's construction table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Malta {
    pub availability: Vec<AvailabilityRow>,
    pub commitment: Vec<CommitmentRow>,
    pub construction: Vec<ConstructionRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AvailabilityRow {
    pub dice: u8,
    /// Levels I to IV; none is the chart's dash.
    pub levels: Vec<Option<Share>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Share {
    pub in_play: u32,
    pub strategic: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CommitmentRow {
    pub scenarios: Vec<String>,
    /// `"unlimited"`, a number of Game-Turns, or none.
    pub levels: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConstructionRow {
    pub die: OpenSpan,
    pub levels: u32,
}

/// How often a scenario lets a level be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowed {
    Unlimited,
    Times(u32),
}

impl Malta {
    /// Level `level` (0 for I) in `scenario`, by its slug or scenario id.
    pub fn commitment(&self, scenario: &str, level: usize) -> Allowed {
        let slug = scenario.trim_start_matches("scenario:");
        let cell = self
            .commitment
            .iter()
            .find(|r| {
                r.scenarios
                    .iter()
                    .any(|s| s.trim_start_matches("scenario:") == slug)
            })
            .and_then(|r| r.levels.get(level));
        match cell {
            Some(v) if v.as_str() == Some("unlimited") => Allowed::Unlimited,
            Some(v) => Allowed::Times(v.as_u64().unwrap_or(0) as u32),
            None => Allowed::Times(0),
        }
    }

    /// The in-play and outside percentages for two dice at `level`.
    pub fn availability(&self, dice: u8, level: usize) -> (u32, u32) {
        self.availability
            .iter()
            .find(|r| r.dice == dice)
            .and_then(|r| r.levels.get(level).copied().flatten())
            .map_or((0, 0), |s| (s.in_play, s.strategic))
    }

    /// Levels built on a construction die.
    pub fn built(&self, die: u8) -> u32 {
        let die = u32::from(die);
        self.construction
            .iter()
            .find(|r| die >= r.die.from && r.die.to.is_none_or(|t| die <= t))
            .map_or(0, |r| r.levels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Fs;

    #[test]
    fn every_scenario_still_loads() {
        for slug in ["rommels-arrival", "operation-crusader", "the-last-chance"] {
            AirData::load_from(&Fs, slug).unwrap();
        }
    }

    fn data() -> AirData {
        AirData::load_from(&Fs, "grazianis-offensive").unwrap()
    }

    #[test]
    fn every_graziani_aircraft_names_a_chart_row_34_6() {
        let d = data();
        for air in d.sides.values() {
            for p in &air.africa().planes {
                assert!(d.types.contains_key(&p.aircraft_id), "{}", p.printed);
            }
            for p in air.malta.iter().flat_map(|m| &m.planes) {
                assert!(d.types.contains_key(&p.aircraft_id), "{}", p.printed);
            }
        }
    }

    #[test]
    fn graziani_air_totals_60_32_60_42() {
        let d = data();
        let total = |s: &str| {
            d.sides[s]
                .africa()
                .planes
                .iter()
                .map(|p| p.available)
                .sum::<u32>()
        };
        // The PDF's 60.32 and 60.42 columns.
        assert_eq!(total("axis"), 394);
        assert_eq!(total("cw"), 143);
        assert_eq!(d.sides["axis"].africa().sgsu, Some(39));
        assert_eq!(d.sides["cw"].africa().sgsu, Some(14));
    }

    #[test]
    fn a_bracketed_rating_never_initiates_34_13() {
        let d = data();
        let sm79 = &d.types["aircraft:it:s-m-79-sparviero"];
        assert!(!sm79.initiates && sm79.can.bomb && sm79.bomb == 12 && sm79.torpedo == 6);
        let cr42 = &d.types["aircraft:it:c-r-42-falco"];
        assert!(cr42.initiates && cr42.can.strafe && !cr42.can.bomb);
        assert_eq!(d.types["aircraft:cw:sunderland"].range, 238);
    }

    #[test]
    fn e_056_moves_the_barrage_headings_41_5() {
        let d = data();
        assert_eq!(d.bombardment.column(20), Some(0));
        assert_eq!(d.bombardment.column(21), Some(1));
        assert_eq!(d.bombardment.column(1000), Some(10));
        assert_eq!(d.bombardment.column(0), None);
    }

    #[test]
    fn the_refit_table_reads_rows_38_38() {
        let d = data();
        assert_eq!(d.refit.percent(1), 100);
        assert_eq!(d.refit.percent(7), 40);
        assert_eq!(d.refit.percent(10), 33);
    }
}
