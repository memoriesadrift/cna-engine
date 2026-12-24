//! Victory (SPI 60.8, 60.81; R-110): at the scenario's end, each side's
//! highest level whose every objective it holds with a combat unit that
//! can trace a route to the level's source. The report says what was
//! checked and what the data could only state in prose.

use crate::data::Data;
use crate::event::Event;
use crate::piece::PieceId;
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::scenario::{
    Control, Level, Locator, Objective, Side, SupplyTrace, Victory, VictoryKind, VictoryLevel,
};
use cna_rules::movement::{Mobility, Step, Weather, step_cost};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// What the end of the game found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VictoryReport {
    pub axis: Option<VictoryLevel>,
    pub cw: Option<VictoryLevel>,
    /// Every objective of every level, as it stood.
    pub checked: Vec<Condition>,
    /// Conditions the data states only in prose, which nothing checked.
    pub unchecked: Vec<String>,
    /// A points victory's places, each with the side that scored it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scored: Vec<Scored>,
    /// A points victory's totals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Points>,
    /// An automatic win that ended the game early (64.71, 64.72): the
    /// rule and what was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<String>,
}

/// One place of a points victory at the end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scored {
    /// The place id, or the hexes, as the scenario names them.
    pub objective: String,
    pub hexes: Vec<HexId>,
    /// The side whose combat units alone occupy any of its hexes.
    pub holder: Option<Side>,
    pub points: i32,
    /// The holder's units there, none of which passed the end-of-game
    /// supply test (64.73), so the place scored nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupplied: Vec<PieceId>,
}

/// Each side's points total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Points {
    pub axis: i32,
    pub cw: i32,
}

impl VictoryReport {
    /// A win at once for `side` at `level`, for the reason given.
    pub(crate) fn automatic(side: Side, level: VictoryLevel, reason: String) -> VictoryReport {
        let (axis, cw) = match side {
            Side::Axis => (Some(level), None),
            Side::Cw => (None, Some(level)),
        };
        VictoryReport {
            axis,
            cw,
            checked: Vec::new(),
            unchecked: Vec::new(),
            scored: Vec::new(),
            points: None,
            automatic: Some(reason),
        }
    }

    pub fn level(&self, side: Side) -> Option<VictoryLevel> {
        match side {
            Side::Axis => self.axis,
            Side::Cw => self.cw,
        }
    }
}

/// One objective of one level at the end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub side: Side,
    pub level: VictoryLevel,
    /// The place id, or the hexes, as the scenario names them.
    pub objective: String,
    pub hexes: Vec<HexId>,
    pub any_hex: bool,
    /// The objective's hexes held by this side's combat units that trace
    /// to the level's source.
    pub held: Vec<HexId>,
    /// Holding combat units with no route to the source (R-110).
    pub unsupplied: Vec<PieceId>,
    pub met: bool,
}

/// Each side's level at the end of `state`, with everything checked.
pub fn evaluate(data: &Data, state: &GameState) -> VictoryReport {
    let mut report = VictoryReport {
        axis: None,
        cw: None,
        checked: Vec::new(),
        unchecked: Vec::new(),
        scored: Vec::new(),
        points: None,
        automatic: None,
    };
    let Some(victory) = &data.scenario.victory else {
        report
            .unchecked
            .push("the scenario has no victory block".into());
        return report;
    };
    if victory.kind == VictoryKind::Points {
        points(data, state, victory, &mut report);
        return report;
    }
    if victory.kind == VictoryKind::Control {
        if let Some(c) = &victory.control {
            control(data, state, c, &mut report);
        }
        return report;
    }
    for level in &victory.levels {
        let trace = Tracer::new(data, state, level.side);
        if level.supply_trace.is_none()
            && let Some(prose) = &level.supply
        {
            report
                .unchecked
                .push(format!("{} {}: {prose}", level.side, level.level));
        }
        let mut check = |objective: &Objective| -> bool {
            if let Some(c) = &objective.hold.constraint {
                report
                    .unchecked
                    .push(format!("{} {}: {c}", level.side, level.level));
            }
            let condition = trace.condition(level, objective);
            let met = condition.met;
            report.checked.push(condition);
            met
        };
        // Every objective is checked and reported, met or not.
        let all: Vec<bool> = level.all_of.iter().map(&mut check).collect();
        let any: Vec<bool> = level.any_of.iter().map(&mut check).collect();
        if all.iter().all(|m| *m) && (any.is_empty() || any.contains(&true)) {
            let slot = match level.side {
                Side::Axis => &mut report.axis,
                Side::Cw => &mut report.cw,
            };
            if slot.is_none_or(|l| l < level.level) {
                *slot = Some(level.level);
            }
        }
    }
    if report.axis.is_none()
        && report.cw.is_none()
        && let Some(t) = &victory.toe_on_sheet
    {
        let axis = toe_on_sheet(data, state, t, Side::Axis);
        let cw = toe_on_sheet(data, state, t, Side::Cw);
        let winner = match axis.cmp(&cw) {
            std::cmp::Ordering::Greater => Some(Side::Axis),
            std::cmp::Ordering::Less => Some(Side::Cw),
            std::cmp::Ordering::Equal => match t.tie.as_deref() {
                Some("axis") => Some(Side::Axis),
                Some("cw") => Some(Side::Cw),
                _ => None,
            },
        };
        match winner {
            Some(Side::Axis) => report.axis = Some(t.level),
            Some(Side::Cw) => report.cw = Some(t.level),
            None => {}
        }
        report.points = Some(Points { axis, cw });
    }
    report
}

/// `side`'s TOE strength points of land units in hexes of its sheet
/// (R-183): combat units, HQs if `hq`, less gun points unless `guns`,
/// less `exclude`'s units, plus broken-down points there assigned to no
/// unit if `broken_down`.
fn toe_on_sheet(
    data: &Data,
    state: &GameState,
    t: &cna_data::scenario::ToeOnSheet,
    side: Side,
) -> i32 {
    use crate::combat::strength::Class;
    use crate::piece::PieceKind;
    let sheet = match side {
        Side::Axis => t.sheets.axis,
        Side::Cw => t.sheets.cw,
    };
    let on_sheet = |h: &HexId| h.sheet() == sheet;
    let mut total: u32 = 0;
    for p in state.pieces.values() {
        if p.side != side
            || !p.hex().is_some_and(on_sheet)
            || t.exclude.iter().any(|x| x == p.id.as_str())
        {
            continue;
        }
        match p.kind {
            PieceKind::Combat => {}
            PieceKind::Hq if t.hq => {}
            _ => continue,
        }
        total += if t.guns {
            p.toe
        } else {
            let guns: u32 = state
                .parts(data, p)
                .iter()
                .filter(|part| part.class == Class::Gun)
                .map(|part| part.points)
                .sum();
            p.toe.saturating_sub(guns)
        };
    }
    if t.broken_down {
        total += state
            .broken_down
            .iter()
            .filter(|(h, _)| on_sheet(h))
            .flat_map(|(_, ws)| ws.iter())
            .filter(|w| w.side == side && w.unit.is_none())
            .map(|w| w.points)
            .sum::<u32>();
    }
    i32::try_from(total).unwrap_or(i32::MAX)
}

/// A points victory: each place scores for the side whose combat units
/// occupy any of its hexes with no enemy combat unit in any; the higher
/// total wins by the margin, whose level is the highest `min` it reaches
/// (a level cna names that is not a victory level, as Crusader's draw,
/// gives none). The data's notes, which hold the occupation's supply
/// conditions in prose, are reported unchecked.
///
/// Under the `campaign_victory` module a campaign game's place scores only
/// if one of its holder's units there passes the end-of-game supply test
/// (64.73, `GameState::passes_end_supply`).
fn points(data: &Data, state: &GameState, victory: &Victory, report: &mut VictoryReport) {
    let campaign = state.campaign_rules(data);
    let mut totals = Points { axis: 0, cw: 0 };
    for o in &victory.points {
        let hexes: Vec<HexId> = o
            .place
            .iter()
            .filter_map(|id| data.map.place(id))
            .flat_map(|p| p.hexes.iter().cloned())
            .chain(o.hexes.iter().cloned())
            .collect();
        let sides: BTreeSet<Side> = state
            .pieces
            .values()
            .filter(|p| state.is_combatant(p) && p.hex().is_some_and(|h| hexes.contains(h)))
            .map(|p| p.side)
            .collect();
        let holder = (sides.len() == 1).then(|| *sides.first().unwrap());
        let mut unsupplied = Vec::new();
        // A scenario's own end-of-game test: under abstract supply a
        // unit draws on a supply unit (R-186); under the Logistics Game
        // it has the supplies by it (62.8, 63.92).
        let logistics = state.modules.logistics_game;
        let test = holder
            .filter(|_| state.modules.abstract_supply || logistics)
            .and_then(|h| victory.points_supply.as_ref()?.side(h));
        let holding = crate::logistics::holding_test(data.slug());
        if let Some(side) = holder
            && (campaign || test.is_some())
        {
            let ids: Vec<&PieceId> = state
                .pieces
                .values()
                .filter(|p| state.is_combatant(p) && p.hex().is_some_and(|h| hexes.contains(h)))
                .map(|p| &p.id)
                .collect();
            let tracer = Tracer::new(data, state, side);
            let passes = |id: &PieceId| match test {
                Some(t) => {
                    (t.draw
                        && if logistics {
                            state.passes_holding(data, id, holding)
                        } else {
                            state.passes_end_supply(data, id)
                        })
                        || t.trace.as_ref().is_some_and(|tr| {
                            state.pieces[id].hex().is_some_and(|h| tracer.traces(h, tr))
                        })
                }
                None => state.passes_end_supply(data, id),
            };
            // 63.92 asks it of every unit in the place.
            let passed = if logistics && holding.all && test.is_some_and(|t| t.draw) {
                ids.iter().all(|id| passes(id))
            } else {
                ids.iter().any(|id| passes(id))
            };
            if !passed {
                unsupplied = ids.into_iter().cloned().collect();
            }
        }
        let points = match holder {
            _ if !unsupplied.is_empty() => 0,
            Some(Side::Axis) => o.axis,
            Some(Side::Cw) => o.cw,
            None => 0,
        };
        match holder {
            Some(Side::Axis) => totals.axis += points,
            Some(Side::Cw) => totals.cw += points,
            None => {}
        }
        let objective = o.place.clone().unwrap_or_else(|| {
            o.hexes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        });
        report.scored.push(Scored {
            objective,
            hexes,
            holder,
            points,
            unsupplied,
        });
    }
    // Voluntary withdrawals' points, kept in halves (64.75): the ratio
    // is judged on doubled totals so a half point counts; the reported
    // total rounds it down.
    let halves = state.withdrawal_halves();
    let doubled = Points {
        axis: totals.axis * 2,
        cw: totals.cw * 2 + halves,
    };
    totals.cw += halves.div_euclid(2);
    // 64.74: a point for each Replacement Point allotted and never used.
    let (mut doubled, unused) = (
        doubled,
        if campaign && state.modules.production {
            (
                state.unused_replacements(data, Side::Axis),
                state.unused_replacements(data, Side::Cw),
            )
        } else {
            (0, 0)
        },
    );
    let unused = (unused.0 as i32, unused.1 as i32);
    totals.axis += unused.0;
    totals.cw += unused.1;
    doubled.axis += unused.0 * 2;
    doubled.cw += unused.1 * 2;
    let (winner, margin) = if doubled.axis >= doubled.cw {
        (Side::Axis, totals.axis - totals.cw)
    } else {
        (Side::Cw, totals.cw - totals.axis)
    };
    let band = victory
        .margins
        .iter()
        .filter(|m| victory.ratios.is_empty() && margin >= m.min)
        .max_by_key(|m| m.min);
    let level = if victory.ratios.is_empty() {
        band.and_then(|m| named(&m.level))
    } else {
        ratio_level(&victory.ratios, &doubled)
    };
    // A band that names its side wins for it whoever is ahead (R-184:
    // The Long Retreat's 0 Axis points); otherwise anyone ahead, by half
    // a point or more, wins at the level found.
    let winner = band
        .and_then(|m| m.side)
        .or((doubled.axis != doubled.cw).then_some(winner));
    match winner {
        Some(Side::Axis) => report.axis = level,
        Some(Side::Cw) => report.cw = level,
        None => {}
    }
    // R-185: a side none of whose combat units can trace to its source
    // loses, whatever the points.
    if let Some(c) = &victory.cut_off {
        let tracer = Tracer::new(data, state, c.side);
        let cut = !state
            .pieces
            .values()
            .filter(|p| p.side == c.side && state.is_combatant(p))
            .filter_map(|p| p.hex())
            .any(|h| tracer.traces(h, &c.trace));
        if cut {
            report.axis = None;
            report.cw = None;
            match c.winner {
                Side::Axis => report.axis = Some(c.level),
                Side::Cw => report.cw = Some(c.level),
            }
        }
    }
    if victory.margins.is_empty() && victory.ratios.is_empty() {
        report
            .unchecked
            .push("the scenario gives no margins: no level".into());
    }
    // The module checks 64.71–64.73; the notes stating them are not
    // left unchecked.
    report.unchecked.extend(
        victory
            .notes
            .iter()
            .filter(|n| !(campaign && ["64.71", "64.72", "64.73"].iter().any(|c| n.contains(c))))
            .cloned(),
    );
    report.points = Some(totals);
}

/// A `control` victory: the hexes each side controls, and the level the
/// counted side's number reaches.
fn control(data: &Data, state: &GameState, c: &Control, report: &mut VictoryReport) {
    let mut totals = Points { axis: 0, cw: 0 };
    for hex in &c.hexes {
        let holder = state.control.get(hex).copied().unwrap_or(c.initial);
        match holder {
            Side::Axis => totals.axis += 1,
            Side::Cw => totals.cw += 1,
        }
        let name = data
            .map
            .places()
            .find(|p| p.hexes.contains(hex))
            .map_or_else(|| hex.to_string(), |p| p.id.clone());
        report.scored.push(Scored {
            objective: name,
            hexes: vec![hex.clone()],
            holder: Some(holder),
            // Each row is a hex for its holder, so the rows add up to the totals.
            points: 1,
            unsupplied: Vec::new(),
        });
    }
    let held = c
        .hexes
        .iter()
        .filter(|h| state.control.get(h).copied().unwrap_or(c.initial) == c.counted)
        .count();
    let (side, level) = c
        .levels
        .iter()
        .filter(|l| held >= l.min)
        .max_by_key(|l| l.min)
        .map_or((c.otherwise.side, c.otherwise.level), |l| {
            (c.counted, l.level)
        });
    match side {
        Side::Axis => report.axis = Some(level),
        Side::Cw => report.cw = Some(level),
    }
    report.points = Some(totals);
}

impl GameState {
    /// The control hexes at the start of play.
    pub(crate) fn start_control(&mut self, data: &Data) {
        let Some(c) = data
            .scenario
            .victory
            .as_ref()
            .and_then(|v| v.control.as_ref())
        else {
            return;
        };
        self.control = c.hexes.iter().map(|h| (h.clone(), c.initial)).collect();
        self.record_control(&[]);
    }

    /// Takes note of who occupies each control hex: a combat unit that
    /// moved into it during the order, then the side standing there.
    pub(crate) fn record_control(&mut self, events: &[Event]) {
        if self.control.is_empty() {
            return;
        }
        for e in events {
            if let Event::Moved { pieces, to, .. } = e
                && self.control.contains_key(to)
                && let Some(p) = pieces
                    .iter()
                    .filter_map(|id| self.pieces.get(id))
                    .find(|p| self.is_combatant(p))
            {
                let side = p.side;
                self.control.insert(to.clone(), side);
            }
        }
        let mut here: BTreeMap<HexId, BTreeSet<Side>> = BTreeMap::new();
        for p in self.pieces.values() {
            if let Some(h) = p.hex()
                && self.control.contains_key(h)
                && self.is_combatant(p)
            {
                here.entry(h.clone()).or_default().insert(p.side);
            }
        }
        for (h, sides) in here {
            if sides.len() == 1 {
                self.control.insert(h, *sides.first().expect("one"));
            }
        }
    }
}

/// A level cna names, or none (a draw).
fn named(level: &str) -> Option<VictoryLevel> {
    match level {
        "marginal" => Some(VictoryLevel::Marginal),
        "tactical" => Some(VictoryLevel::Tactical),
        "decisive" => Some(VictoryLevel::Decisive),
        "strategic" => Some(VictoryLevel::Strategic),
        _ => None,
    }
}

/// The level a ratio ladder gives the larger total (64.76 by R-109):
/// the highest rung whose `over` the ratio, larger to smaller, strictly
/// passes; a positive larger total over a smaller one of zero or less
/// reaches the top rung; equal totals or nothing positive, none.
fn ratio_level(ratios: &[cna_data::scenario::Ratio], totals: &Points) -> Option<VictoryLevel> {
    let (larger, smaller) = (
        i64::from(totals.axis.max(totals.cw)),
        i64::from(totals.axis.min(totals.cw)),
    );
    ratios
        .iter()
        .filter(|r| larger > 0 && (smaller <= 0 || larger * 100 > i64::from(r.over) * smaller))
        .max_by_key(|r| r.over)
        .and_then(|r| named(&r.level))
}

/// An objective's name and hexes, as the scenario names them.
pub fn objective_hexes(data: &Data, objective: &Objective) -> (String, Vec<HexId>) {
    match objective.hold.sole() {
        Some(Locator::Place(ids)) => (
            ids.join(" or "),
            ids.iter()
                .filter_map(|id| data.map.place(id))
                .flat_map(|p| p.hexes.iter().cloned())
                .collect(),
        ),
        Some(Locator::Hexes(h)) => (
            h.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" "),
            h.clone(),
        ),
        _ => (format!("{:?}", objective.hold.locators), Vec::new()),
    }
}

/// The route trace of R-110 for one side: as a medium truck in normal
/// weather, through no hex holding an enemy combat unit and no enemy-ZOC
/// hex without a friendly combat unit in it. Every enemy hex that could
/// exert a ZOC does: 10.16's declarations belong to a movement segment,
/// and the game is over. Supply units, real or dummy, and HQs are not
/// units here (R-119): they block, deny and lift nothing.
struct Tracer<'a> {
    data: &'a Data,
    state: &'a GameState,
    side: Side,
    blocked: BTreeSet<HexId>,
}

impl<'a> Tracer<'a> {
    fn new(data: &'a Data, state: &'a GameState, side: Side) -> Tracer<'a> {
        let blocked = state.trace_blocked(data, side);
        Tracer {
            data,
            state,
            side,
            blocked,
        }
    }

    /// R-187: `n` whole places of the objective's kinds in its regions,
    /// each held in every hex, a `counted_once` group counting once.
    fn counted(&self, level: &Level, objective: &Objective, n: u32) -> Condition {
        let (name, _) = self.hexes_of(objective);
        let countries: Vec<_> = objective
            .hold
            .locators
            .iter()
            .filter_map(|l| match l {
                Locator::Region(c) => Some(*c),
                _ => None,
            })
            .collect();
        let mut hexes = Vec::new();
        let mut held = Vec::new();
        let mut unsupplied = Vec::new();
        let mut counted: BTreeSet<String> = BTreeSet::new();
        for place in self.data.map.places().filter(|p| {
            objective.place_kinds.contains(&p.kind)
                && self
                    .data
                    .map
                    .country(&p.hex)
                    .is_some_and(|c| countries.contains(&c))
        }) {
            let mut whole = true;
            for h in &place.hexes {
                hexes.push(h.clone());
                let mut supplied = false;
                for id in self.holders(h) {
                    match &level.supply_trace {
                        Some(t) if !self.traces(h, t) => unsupplied.push(id),
                        _ => supplied = true,
                    }
                }
                if supplied {
                    held.push(h.clone());
                } else {
                    whole = false;
                }
            }
            if whole {
                let key = objective
                    .counted_once
                    .iter()
                    .position(|g| g.contains(&place.id))
                    .map_or_else(|| place.id.clone(), |i| format!("group {i}"));
                counted.insert(key);
            }
        }
        Condition {
            side: level.side,
            level: level.level,
            objective: name,
            hexes,
            any_hex: false,
            held,
            unsupplied,
            met: counted.len() >= n as usize,
        }
    }

    fn hexes_of(&self, objective: &Objective) -> (String, Vec<HexId>) {
        objective_hexes(self.data, objective)
    }

    /// Combat units of this side in a hex, with no enemy combat unit
    /// there (R-119).
    fn holders(&self, hex: &HexId) -> Vec<PieceId> {
        let mut ids: Vec<PieceId> = Vec::new();
        for p in self.state.pieces.values() {
            if p.hex() != Some(hex) || !self.state.is_combatant(p) {
                continue;
            }
            if p.side != self.side {
                return Vec::new();
            }
            ids.push(p.id.clone());
        }
        ids.sort();
        ids
    }

    fn condition(&self, level: &Level, objective: &Objective) -> Condition {
        if let Some(n) = objective.count {
            return self.counted(level, objective, n);
        }
        let (name, hexes) = self.hexes_of(objective);
        let mut held = Vec::new();
        let mut unsupplied = Vec::new();
        for h in &hexes {
            let holders = self.holders(h);
            if holders.is_empty() {
                continue;
            }
            let mut supplied = false;
            for id in holders {
                match &level.supply_trace {
                    Some(t) if !self.traces(h, t) => unsupplied.push(id),
                    _ => supplied = true,
                }
            }
            if supplied {
                held.push(h.clone());
            }
        }
        let met = !hexes.is_empty()
            && if objective.any_hex {
                !held.is_empty()
            } else {
                held.len() == hexes.len()
            };
        Condition {
            side: level.side,
            level: level.level,
            objective: name,
            hexes,
            any_hex: objective.any_hex,
            held,
            unsupplied,
            met,
        }
    }

    fn is_source(&self, hex: &HexId, trace: &SupplyTrace) -> bool {
        trace.sheet == Some(hex.sheet())
            || trace.hexes.contains(hex)
            || trace
                .places
                .iter()
                .filter_map(|id| self.data.map.place(id))
                .any(|p| p.hexes.contains(hex))
    }

    /// Whether a route runs from `from` to any hex of `trace`.
    fn traces(&self, from: &HexId, trace: &SupplyTrace) -> bool {
        let map = &self.data.map;
        let mut seen = BTreeSet::from([from.clone()]);
        let mut queue = VecDeque::from([from.clone()]);
        while let Some(h) = queue.pop_front() {
            if self.is_source(&h, trace) {
                return true;
            }
            let Some(here) = map.hex(&h) else { continue };
            for n in map.neighbours(&h) {
                if seen.contains(&n) || self.blocked.contains(&n) {
                    continue;
                }
                let Some(to) = map.hex(&n) else { continue };
                let hexside = map.hexside(&h, &n);
                let step = Step {
                    from: here,
                    to,
                    hexside,
                    climbs: hexside.is_some_and(|hs| hs.climbs(&h, &n)),
                    weather: Weather::Normal,
                };
                if step_cost(&self.data.terrain, Mobility::Vehicle, &step).is_err() {
                    continue;
                }
                seen.insert(n.clone());
                queue.push_back(n);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::piece::Location;
    use crate::piece::PieceKind;
    use crate::state::test_support::set_up;

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    fn pid(s: &str) -> PieceId {
        PieceId::from(cna_data::oa::UnitId::parse(s).unwrap())
    }

    fn hex(s: &str) -> HexId {
        HexId::parse(s).unwrap()
    }

    /// The set-up with one side's pieces all taken off the map.
    fn without(data: &Data, side: Side) -> GameState {
        let mut state = set_up(data, 5);
        for p in state.pieces.values_mut() {
            if p.side == side {
                p.location = Location::Eliminated;
            }
        }
        state
    }

    fn put(state: &mut GameState, id: &str, h: &str) {
        state.put(&pid(id), Location::Hex(hex(h)));
    }

    fn condition<'a>(
        r: &'a VictoryReport,
        side: Side,
        level: VictoryLevel,
        obj: &str,
    ) -> &'a Condition {
        r.checked
            .iter()
            .find(|c| c.side == side && c.level == level && c.objective == obj)
            .unwrap_or_else(|| panic!("no condition {side} {level} {obj}"))
    }

    fn crusader() -> Data {
        Data::load("operation-crusader").unwrap()
    }

    /// A points scenario's set-up, every piece placed.
    fn crusader_set_up(data: &Data) -> GameState {
        let mut state = GameState::with_modules(data, 5, crate::state::Modules::ALL).unwrap();
        crate::state::test_support::auto_place(data, &mut state);
        state
    }

    /// A campaign game with nothing on the map but one Axis combat unit
    /// in Mersa Matruh, and a supply unit holding `load` there.
    fn matruh_alone(load: Option<crate::piece::Load>) -> (Data, GameState, PieceId) {
        let data = Data::load("campaign-game").unwrap();
        let mut state = crusader_set_up(&data);
        // 64.74's points have their own test below.
        state.modules.production = false;
        for p in state.pieces.values_mut() {
            if p.hex().is_some() {
                p.location = Location::Eliminated;
            }
        }
        let matruh = data.map.place("mersa-matruh").unwrap().hex.clone();
        let unit = state
            .pieces
            .values()
            .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe >= 1)
            .unwrap()
            .id
            .clone();
        state.put(&unit, Location::Hex(matruh.clone()));
        if let Some(load) = load {
            let su = state
                .pieces
                .values()
                .find(|p| p.side == Side::Axis && p.kind == PieceKind::SupplyUnit)
                .unwrap()
                .id
                .clone();
            state.put(&su, Location::Hex(matruh));
            state.pieces.get_mut(&su).unwrap().load = Some(load);
        }
        (data, state, unit)
    }

    fn matruh(r: &VictoryReport) -> &Scored {
        r.scored
            .iter()
            .find(|s| s.objective == "mersa-matruh")
            .unwrap()
    }

    #[test]
    fn replacement_points_never_used_score_in_a_campaign_64_74() {
        let (data, mut state, _) = matruh_alone(None);
        state.modules.production = true;
        let without = i32::try_from(state.unused_replacements(&data, Side::Axis)).unwrap();
        assert!(without > 0);
        assert_eq!(evaluate(&data, &state).points.unwrap().axis, without);
    }

    #[test]
    fn a_place_scores_only_for_a_unit_passing_the_end_of_game_supply_test_64_73() {
        let fed = crate::piece::Load { ammo: 5, fuel: 5 };
        let (data, state, _) = matruh_alone(Some(fed));
        let r = evaluate(&data, &state);
        assert_eq!(
            (matruh(&r).holder, matruh(&r).points),
            (Some(Side::Axis), 100)
        );
        assert_eq!(r.points.unwrap().axis, 100);
        assert!(
            !r.unchecked.iter().any(|n| n.contains("64.73")),
            "{:?}",
            r.unchecked
        );

        // No supply unit, or an empty one: the place scores nothing.
        let empty = crate::piece::Load { ammo: 0, fuel: 0 };
        for load in [None, Some(empty)] {
            let (data, state, unit) = matruh_alone(load);
            let r = evaluate(&data, &state);
            let m = matruh(&r);
            assert_eq!((m.holder, m.points), (Some(Side::Axis), 0), "{load:?}");
            assert_eq!(m.unsupplied, vec![unit]);
            assert_eq!(r.points.unwrap().axis, 0);
        }

        // Off the module the old reading stands: occupation alone scores.
        let (data, mut state, _) = matruh_alone(None);
        state.modules.campaign_victory = false;
        let r = evaluate(&data, &state);
        assert_eq!(matruh(&r).points, 100);
        assert!(r.unchecked.iter().any(|n| n.contains("64.73")));
    }

    #[test]
    fn the_campaign_games_rank_a_points_win_by_ratio_64_76_r_109() {
        for slug in [
            "campaign-game",
            "desert-fox-campaign",
            "short-campaign-game",
        ] {
            let data = Data::load(slug).unwrap();
            let ratios = &data.scenario.victory.as_ref().unwrap().ratios;
            assert_eq!(ratios.len(), 4, "{slug}");
            let at = |axis, cw| ratio_level(ratios, &Points { axis, cw });
            assert_eq!(at(100, 100), None, "equal is a draw");
            assert_eq!(at(101, 100), Some(VictoryLevel::Tactical));
            assert_eq!(
                at(150, 100),
                Some(VictoryLevel::Tactical),
                "up to 1½ is marginal"
            );
            assert_eq!(at(100, 151), Some(VictoryLevel::Decisive));
            assert_eq!(
                at(250, 100),
                Some(VictoryLevel::Decisive),
                "up to 2½ is decisive"
            );
            assert_eq!(at(251, 100), Some(VictoryLevel::Strategic));
            assert_eq!(
                at(5, 0),
                Some(VictoryLevel::Strategic),
                "over nothing: smashing"
            );
            assert_eq!(at(0, 0), None);
            assert_eq!(at(3, -2), Some(VictoryLevel::Strategic));
        }
    }

    #[test]
    fn a_points_victory_scores_each_place_for_its_sole_holder() {
        let data = crusader();
        let mut state = crusader_set_up(&data);
        // Holding alone, with no supply test: R-186's applies only under
        // abstract supply (its own test below).
        state.modules.abstract_supply = false;
        // Empty every objective, then give Tobruk (6 Axis, 4 CW) to the
        // Commonwealth and Bardia (2 Axis, 3 CW) to the Axis.
        let objective_hexes: Vec<HexId> = data
            .scenario
            .victory
            .as_ref()
            .unwrap()
            .points
            .iter()
            .flat_map(|o| {
                o.place
                    .iter()
                    .filter_map(|id| data.map.place(id))
                    .flat_map(|p| p.hexes.clone())
                    .chain(o.hexes.clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        for p in state.pieces.values_mut() {
            if p.hex().is_some_and(|h| objective_hexes.contains(h)) {
                p.location = Location::Eliminated;
            }
        }
        let r = evaluate(&data, &state);
        assert_eq!(r.points, Some(Points { axis: 0, cw: 0 }));
        // Margin 0 is Crusader's draw: no level either way.
        assert_eq!((r.axis, r.cw), (None, None));
        let cw = state
            .pieces
            .values()
            .find(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.hex().is_some())
            .unwrap()
            .id
            .clone();
        let axis = state
            .pieces
            .values()
            .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.hex().is_some())
            .unwrap()
            .id
            .clone();
        let tobruk = data.map.place("tobruk").unwrap().hexes[0].clone();
        let bardia = data.map.place("bardia").unwrap().hexes[0].clone();
        state.put(&cw, Location::Hex(tobruk));
        state.put(&axis, Location::Hex(bardia.clone()));
        let r = evaluate(&data, &state);
        assert_eq!(r.points, Some(Points { axis: 2, cw: 4 }));
        let scored = |obj: &str| r.scored.iter().find(|s| s.objective == obj).unwrap();
        assert_eq!(scored("tobruk").holder, Some(Side::Cw));
        assert_eq!(scored("bardia").holder, Some(Side::Axis));
        assert_eq!(scored("sollum").holder, None);
        // CW by 2: tactical (1+).
        assert_eq!((r.axis, r.cw), (None, Some(VictoryLevel::Tactical)));
        // An enemy combat unit in the place denies it to both.
        let other_cw = state
            .pieces
            .values()
            .find(|p| {
                p.side == Side::Cw && p.kind == PieceKind::Combat && p.id != cw && p.hex().is_some()
            })
            .unwrap()
            .id
            .clone();
        state.put(&other_cw, Location::Hex(bardia));
        let r = evaluate(&data, &state);
        assert_eq!(r.points, Some(Points { axis: 0, cw: 4 }));
        assert_eq!((r.axis, r.cw), (None, Some(VictoryLevel::Tactical)));
        // The occupation's supply conditions are prose: reported unchecked.
        assert!(!r.unchecked.is_empty());
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<VictoryReport>(&json).unwrap(), r);
    }

    #[test]
    fn the_set_up_gives_neither_side_a_level() {
        let data = graziani();
        let state = set_up(&data, 5);
        let r = evaluate(&data, &state);
        assert_eq!((r.axis, r.cw), (None, None));
        assert_eq!(r.checked.len(), 1 + 2 + 4 + 3 + 5 + 1);
        assert!(r.unchecked.is_empty());
        // The Axis holds Fort Maddalena and Giarabub with a route to
        // Tobruk, but not Sidi Barrani (Commonwealth) nor Sollum (empty).
        let fm = condition(&r, Side::Axis, VictoryLevel::Tactical, "fort-maddalena");
        assert_eq!((fm.met, &fm.held[..]), (true, &[hex("C3019")][..]));
        assert!(fm.unsupplied.is_empty());
        assert!(condition(&r, Side::Axis, VictoryLevel::Tactical, "giarabub").met);
        let sb = condition(&r, Side::Axis, VictoryLevel::Tactical, "sidi-barrani");
        assert_eq!((sb.met, sb.held.len()), (false, 0));
        assert!(!condition(&r, Side::Axis, VictoryLevel::Tactical, "sollum").met);
        // The Commonwealth holds Tobruk's objective nowhere, Halfaya yes.
        assert!(!condition(&r, Side::Cw, VictoryLevel::Strategic, "tobruk").met);
        assert!(condition(&r, Side::Cw, VictoryLevel::Tactical, "C3922").met);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<VictoryReport>(&json).unwrap(), r);
    }

    #[test]
    fn each_axis_level_is_the_highest_met() {
        let data = graziani();
        let mut state = without(&data, Side::Cw);
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, None);
        // Tactical: Sidi Barrani and Sollum besides the garrisons.
        put(&mut state, "unit:it:xvii-libyan-bn", "C4131");
        put(&mut state, "unit:it:xix-libyan-bn", "C4021");
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, Some(VictoryLevel::Tactical));
        assert_eq!(r.cw, None);
        // Decisive: Mersa Matruh and Siwa, traced to Tobruk.
        put(&mut state, "unit:it:ii-libyan-bn", "D3714");
        put(&mut state, "unit:it:vi-libyan-bn", "C0127");
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, Some(VictoryLevel::Decisive));
        let mm = condition(&r, Side::Axis, VictoryLevel::Decisive, "mersa-matruh");
        assert_eq!(mm.held, [hex("D3714")]);
        // An HQ alone holds nothing (60.81: a combat unit).
        put(&mut state, "unit:it:ii-libyan-bn", "C0101");
        put(&mut state, "unit:it:1st-libyan-infantry-hq", "D3714");
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, Some(VictoryLevel::Tactical));
        // A Commonwealth unit in Tobruk cuts the source (R-110).
        put(&mut state, "unit:it:ii-libyan-bn", "D3714");
        put(&mut state, "unit:cw:1-krrc", "C4807");
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, None);
        let mm = condition(&r, Side::Axis, VictoryLevel::Decisive, "mersa-matruh");
        assert_eq!(mm.unsupplied, [pid("unit:it:ii-libyan-bn")]);
        assert!(mm.held.is_empty());
        put(&mut state, "unit:cw:1-krrc", "E0101");
        // Strategic: any one hex of Alexandria or Cairo, traced to sheet D.
        for h in ["E3613", "E3714", "E1730"] {
            let mut s = state.clone();
            put(&mut s, "unit:it:vii-libyan-bn", h);
            let r = evaluate(&data, &s);
            assert_eq!(r.axis, Some(VictoryLevel::Strategic), "{h}");
            let c = condition(
                &r,
                Side::Axis,
                VictoryLevel::Strategic,
                "E3613 E3714 E1730 E1829 E1830 E1930 E1931",
            );
            assert!(c.any_hex);
            assert_eq!(c.held, [hex(h)]);
        }
    }

    #[test]
    fn each_commonwealth_level_is_the_highest_met() {
        let data = graziani();
        let mut state = without(&data, Side::Axis);
        let r = evaluate(&data, &state);
        assert_eq!(r.cw, None);
        // Tactical: Sollum, Halfaya (held already) and Siwa.
        put(&mut state, "unit:cw:1-buffs", "C4021");
        put(&mut state, "unit:cw:1-essex", "C0127");
        let r = evaluate(&data, &state);
        assert_eq!((r.axis, r.cw), (None, Some(VictoryLevel::Tactical)));
        // Decisive: Bardia, Fort Maddalena and Sidi Omar as well.
        put(&mut state, "unit:cw:1-hamp", "C4321");
        put(&mut state, "unit:cw:1-sostff", "C3019");
        put(&mut state, "unit:cw:1-dur-lt", "C3618");
        let r = evaluate(&data, &state);
        assert_eq!(r.cw, Some(VictoryLevel::Decisive));
        // Strategic: Tobruk, traced to Cairo or Alexandria.
        put(&mut state, "unit:cw:1-rtr", "C4807");
        let r = evaluate(&data, &state);
        assert_eq!(r.cw, Some(VictoryLevel::Strategic));
        let t = condition(&r, Side::Cw, VictoryLevel::Strategic, "tobruk");
        assert_eq!(t.held, [hex("C4807")]);
        assert!(t.unsupplied.is_empty());
    }

    #[test]
    fn a_holder_cut_off_by_enemy_zoc_does_not_count_until_a_friend_opens_a_way() {
        let data = graziani();
        let mut state = without(&data, Side::Cw);
        put(&mut state, "unit:it:xvii-libyan-bn", "C4131");
        put(&mut state, "unit:it:xix-libyan-bn", "C4021");
        assert_eq!(evaluate(&data, &state).axis, Some(VictoryLevel::Tactical));
        // Two Commonwealth stacks north and south of Fort Maddalena
        // (C3019): their ZOCs cover every other neighbour.
        for (id, h) in [
            ("unit:cw:1-krrc", "C3018"),
            ("unit:cw:3-cldgds", "C3018"),
            ("unit:cw:1-buffs", "C3020"),
            ("unit:cw:1-essex", "C3020"),
        ] {
            put(&mut state, id, h);
        }
        assert!(state.could_exert(&data, &hex("C3018")));
        assert!(state.could_exert(&data, &hex("C3020")));
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, None);
        let fm = condition(&r, Side::Axis, VictoryLevel::Tactical, "fort-maddalena");
        assert!(!fm.met);
        assert_eq!(fm.unsupplied, [pid("unit:it:fort-maddalenna-garrison-bn")]);
        // A friendly unit in C2919 lifts the ZOC there (R-110, 32.17):
        // the route goes out through it.
        put(&mut state, "unit:it:sceferzen-oasis-garrison-bn", "C2919");
        let r = evaluate(&data, &state);
        assert_eq!(r.axis, Some(VictoryLevel::Tactical));
        let fm = condition(&r, Side::Axis, VictoryLevel::Tactical, "fort-maddalena");
        assert!(fm.met);
        assert!(fm.unsupplied.is_empty());
        // Enemy units on the hex itself, and it is not held at all.
        put(&mut state, "unit:cw:1-rtr", "C3019");
        let fm_r = evaluate(&data, &state);
        let fm = condition(&fm_r, Side::Axis, VictoryLevel::Tactical, "fort-maddalena");
        assert!(!fm.met && fm.held.is_empty() && fm.unsupplied.is_empty());
    }

    #[test]
    fn supply_units_real_or_dummy_are_not_units_in_the_trace_or_the_hold() {
        // R-119: only combat units block a route, deny a hold or lift an
        // enemy ZOC; a supply unit or a dummy does none of these.
        let data = graziani();
        let mut state = without(&data, Side::Cw);
        put(&mut state, "unit:it:xvii-libyan-bn", "C4131");
        put(&mut state, "unit:it:xix-libyan-bn", "C4021");
        assert_eq!(evaluate(&data, &state).axis, Some(VictoryLevel::Tactical));
        let place = |state: &mut GameState, id: &PieceId, h: &str| {
            state.put(id, Location::Hex(hex(h)));
        };
        let cw_supply = PieceId::supply(Side::Cw, 1);
        let cw_dummy = PieceId::dummy_supply(Side::Cw, 1);
        let axis_supply = PieceId::supply(Side::Axis, 1);
        let axis_dummy = PieceId::dummy_supply(Side::Axis, 1);
        for id in [&cw_supply, &cw_dummy, &axis_supply, &axis_dummy] {
            assert!(state.pieces.contains_key(id), "{id}");
        }
        // A Commonwealth supply unit or dummy in Tobruk, the source, cuts
        // nothing; a combat unit there does.
        for id in [&cw_supply, &cw_dummy] {
            let mut s = state.clone();
            place(&mut s, id, "C4807");
            assert_eq!(
                evaluate(&data, &s).axis,
                Some(VictoryLevel::Tactical),
                "{id}"
            );
        }
        // One in Fort Maddalena beside the garrison denies no hold
        // (contrived: the capture of 10.29 would have taken it).
        for id in [&cw_supply, &cw_dummy] {
            let mut s = state.clone();
            place(&mut s, id, "C3019");
            let r = evaluate(&data, &s);
            assert_eq!(r.axis, Some(VictoryLevel::Tactical), "{id}");
            let fm = condition(&r, Side::Axis, VictoryLevel::Tactical, "fort-maddalena");
            assert_eq!(fm.held, [hex("C3019")]);
        }
        // Two Commonwealth stacks blanket Fort Maddalena with ZOC; an
        // Axis supply unit or dummy in C2919 lifts none of it, an Axis
        // combat unit does.
        for (id, h) in [
            ("unit:cw:1-krrc", "C3018"),
            ("unit:cw:3-cldgds", "C3018"),
            ("unit:cw:1-buffs", "C3020"),
            ("unit:cw:1-essex", "C3020"),
        ] {
            put(&mut state, id, h);
        }
        assert_eq!(evaluate(&data, &state).axis, None);
        for id in [&axis_supply, &axis_dummy] {
            let mut s = state.clone();
            place(&mut s, id, "C2919");
            assert_eq!(evaluate(&data, &s).axis, None, "{id}");
        }
        put(&mut state, "unit:it:sceferzen-oasis-garrison-bn", "C2919");
        assert_eq!(evaluate(&data, &state).axis, Some(VictoryLevel::Tactical));
    }

    #[test]
    fn no_axis_points_in_the_long_retreat_is_a_commonwealth_win_r_184() {
        let data = Data::load("the-long-retreat").unwrap();
        let mut state = set_up(&data, 5);
        // Nobody holds anything: 0 to 0.
        for p in state.pieces.values_mut() {
            p.location = Location::Eliminated;
        }
        let r = evaluate(&data, &state);
        assert_eq!(r.points, Some(Points { axis: 0, cw: 0 }));
        assert_eq!((r.axis, r.cw), (None, Some(VictoryLevel::Tactical)));
    }

    #[test]
    fn the_last_chance_s_tactical_win_is_the_larger_toe_on_the_enemy_s_sheet_r_183() {
        let data = Data::load("the-last-chance").unwrap();
        let state = set_up(&data, 5);
        let r = evaluate(&data, &state);
        let Points { axis, cw } = r.points.expect("the TOE totals");
        // The Axis has no brigade in Alexandria at set-up, so the count
        // decides: the larger total wins tactical.
        let expected = match axis.cmp(&cw) {
            std::cmp::Ordering::Greater => (Some(VictoryLevel::Tactical), None),
            std::cmp::Ordering::Less => (None, Some(VictoryLevel::Tactical)),
            std::cmp::Ordering::Equal => (None, None),
        };
        assert_eq!((r.axis, r.cw), expected, "axis {axis}, cw {cw}");
        // Layforce is not counted: moving it changes nothing.
        let t = data
            .scenario
            .victory
            .as_ref()
            .unwrap()
            .toe_on_sheet
            .as_ref()
            .unwrap();
        let only = |state: &GameState, side| toe_on_sheet(&data, state, t, side);
        let on_d = state
            .pieces
            .values()
            .find(|p| {
                p.side == Side::Cw
                    && p.kind == PieceKind::Combat
                    && p.toe > 0
                    && p.hex().is_some_and(|h| h.sheet() == 'D')
            })
            .cloned()
            .expect("a Commonwealth combat unit on sheet D");
        // A copy of it under Layforce's id counts nothing; under any
        // other id, its points.
        let with = |id: &str| {
            let mut s = state.clone();
            let mut p = on_d.clone();
            p.id = PieceId::from(id.to_string());
            s.pieces.insert(p.id.clone(), p);
            only(&s, Side::Cw)
        };
        assert_eq!(with(&t.exclude[0]), cw);
        assert_eq!(with("unit:cw:not-excluded"), cw + on_d.toe as i32);
        // With nothing on the sheets, equal totals: no victory.
        let mut empty = state.clone();
        for p in empty.pieces.values_mut() {
            p.location = Location::Eliminated;
        }
        let r = evaluate(&data, &empty);
        assert_eq!((r.axis, r.cw), (None, None));
        assert_eq!(r.points, Some(Points { axis: 0, cw: 0 }));
    }

    #[test]
    fn italians_cut_off_from_nofilia_lose_the_italian_campaign_r_185() {
        let data = Data::load("italian-campaign").unwrap();
        let state = set_up(&data, 5);
        // At set-up the Italians trace home: the points decide.
        let r = evaluate(&data, &state);
        assert_ne!(r.cw, Some(VictoryLevel::Strategic), "{r:?}");
        // With no Italian combat unit on the map, nobody traces.
        let mut gone = state.clone();
        for p in gone.pieces.values_mut() {
            if p.side == Side::Axis {
                p.location = Location::Eliminated;
            }
        }
        let r = evaluate(&data, &gone);
        assert_eq!((r.axis, r.cw), (None, Some(VictoryLevel::Strategic)));
    }

    #[test]
    fn italians_on_the_map_but_ringed_by_zoc_are_cut_off_r_185() {
        let data = Data::load("italian-campaign").unwrap();
        let mut state = set_up(&data, 5);
        // One Italian combat unit left, at Fort Maddalena (C3019).
        let garrison = "unit:it:fort-maddalenna-garrison-bn";
        for p in state.pieces.values_mut() {
            if p.side == Side::Cw || (p.side == Side::Axis && p.id != pid(garrison)) {
                p.location = Location::Eliminated;
            }
        }
        put(&mut state, garrison, "C3019");
        let r = evaluate(&data, &state);
        assert_ne!(r.cw, Some(VictoryLevel::Strategic), "it traces: {r:?}");
        // Two Commonwealth stacks north and south: their ZOCs cover
        // every other neighbour, so the garrison cannot reach Nofilia
        // though it is on the map.
        for (id, h) in [
            ("unit:cw:1-krrc", "C3018"),
            ("unit:cw:3-cldgds", "C3018"),
            ("unit:cw:1-buffs", "C3020"),
            ("unit:cw:1-essex", "C3020"),
        ] {
            put(&mut state, id, h);
        }
        assert!(state.could_exert(&data, &hex("C3018")));
        assert!(state.could_exert(&data, &hex("C3020")));
        let r = evaluate(&data, &state);
        assert_eq!(
            (r.axis, r.cw),
            (None, Some(VictoryLevel::Strategic)),
            "{r:?}"
        );
        // A friend in C2919 lifts the ZOC there (R-110): a way opens.
        put(&mut state, "unit:it:sceferzen-oasis-garrison-bn", "C2919");
        let r = evaluate(&data, &state);
        assert_ne!(r.cw, Some(VictoryLevel::Strategic), "{r:?}");
    }

    #[test]
    fn crusader_s_places_score_only_for_holders_that_can_draw_supply_r_186() {
        let data = Data::load("operation-crusader").unwrap();
        let mut state =
            crate::state::GameState::with_modules(&data, 5, crate::state::Modules::ALL).unwrap();
        crate::state::test_support::auto_place(&data, &mut state);
        let scored = |state: &GameState| -> Vec<(String, Option<Side>, i32)> {
            evaluate(&data, state)
                .scored
                .into_iter()
                .map(|s| (s.objective, s.holder, s.points))
                .collect()
        };
        let before = scored(&state);
        assert!(
            before.iter().any(|(_, h, n)| h.is_some() && *n > 0),
            "{before:?}"
        );
        // Every supply unit gone: a held place scores nothing.
        let mut dry = state.clone();
        for p in dry.pieces.values_mut() {
            if p.kind == crate::piece::PieceKind::SupplyUnit {
                p.location = Location::Eliminated;
            }
        }
        for (place, holder, points) in scored(&dry) {
            assert!(
                holder.is_none() || points == 0,
                "{place} scored {points} unsupplied"
            );
        }
        // Without abstract supply, the data's test does not apply.
        dry.modules.abstract_supply = false;
        assert_eq!(scored(&dry), before);
    }

    #[test]
    fn rommel_s_egyptian_hold_is_two_whole_villages_or_cities_r_187() {
        let data = Data::load("rommels-arrival").unwrap();
        let victory = data.scenario.victory.as_ref().unwrap();
        let (level, objective) = victory
            .levels
            .iter()
            .flat_map(|l| l.all_of.iter().map(move |o| (l, o)))
            .find(|(_, o)| o.count.is_some())
            .expect("the counted hold");
        let mut state = set_up(&data, 5);
        // Sweep the Commonwealth away; then hold Egyptian places one by one.
        for p in state.pieces.values_mut() {
            if p.side == Side::Cw {
                p.location = Location::Eliminated;
            }
        }
        let axis: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.hex().is_some())
            .map(|p| p.id.clone())
            .collect();
        let place = |id: &str| data.map.place(id).unwrap().clone();
        let met = |state: &GameState| {
            Tracer::new(&data, state, Side::Axis)
                .condition(level, objective)
                .met
        };
        assert!(!met(&state));
        // Alexandria's two hexes are one place between them (counted once).
        let (ae, aw) = (place("alexandria-east"), place("alexandria-west"));
        state.put(&axis[0], Location::Hex(ae.hex.clone()));
        state.put(&axis[1], Location::Hex(aw.hex.clone()));
        assert!(!met(&state), "Alexandria counts once");
        // A second Egyptian village makes two.
        let village = data
            .map
            .places()
            .find(|p| {
                p.kind == cna_data::map::PlaceKind::Village
                    && p.hexes.len() == 1
                    && data.map.country(&p.hex) == Some(cna_data::map::Country::Egypt)
            })
            .expect("an Egyptian village")
            .clone();
        state.put(&axis[2], Location::Hex(village.hex.clone()));
        assert!(met(&state));
    }

    #[test]
    fn a_hold_the_grammar_cannot_check_is_reported_unchecked() {
        let mut data = graziani();
        data.scenario = cna_data::scenario::Scenario::load("rommels-arrival").unwrap();
        let state = set_up(&graziani(), 5);
        let r = evaluate(&data, &state);
        // R-187 types the Egyptian towns, so no prose is left; until the
        // count is read the region hold asks for all of Egypt.
        assert!(r.unchecked.is_empty(), "{:?}", r.unchecked);
        // The Axis holds Tobruk and Bardia at set-up: decisive there; the
        // strategic rung needs Benghazi and the Egyptian towns.
        assert_eq!(r.axis, Some(VictoryLevel::Decisive));
        assert_eq!(r.cw, None);
    }
}
