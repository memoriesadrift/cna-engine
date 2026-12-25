//! The Commonwealth Tank Delivery Squadrons (22.6) and the German Mobile
//! Tank Repair Squad (22.7), and the separate repair rolls by nation
//! (22.14). All behind the `tank_delivery` module.
//!
//! A squadron has no combat ratings and no stacking points (22.63), so it
//! is kept here and not among the pieces. It moves only in the truck
//! convoy phase (R-016).

use crate::breakdown::Wreck;
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::Location;
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::oa::Nation;
use cna_data::scenario::{OffMapBox, Side};
use cna_data::weapons::WeaponClass;
use cna_rules::movement::Mobility;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A squadron's CPA, and what it may spend while towing (22.63, 22.65).
pub const CPA: u32 = 25;
pub const TOWING_CPA: u32 = 20;
/// The tank TOE points it may hold in reserve, and tow (22.64, 22.65).
pub const HOLDS: u32 = 3;
/// Game-Turns an eliminated squadron is away (22.63).
pub const AWAY: u8 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Squadron {
    pub id: u8,
    pub side: Side,
    pub at: Location,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reserve: BTreeMap<String, u32>,
    /// The Game-Turn it comes back after elimination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns: Option<u8>,
    /// It has moved in this truck convoy phase.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    /// It towed this OpStage, so makes no field repair (22.65).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub towed: bool,
}

impl Squadron {
    pub fn hex(&self) -> Option<&HexId> {
        match &self.at {
            Location::Hex(h) if self.returns.is_none() => Some(h),
            _ => None,
        }
    }

    /// Whether it may repair tanks of `nation` (22.62, 22.7).
    fn repairs(&self, nation: Option<Nation>) -> bool {
        match self.side {
            Side::Cw => nation == Some(Nation::Cw),
            Side::Axis => nation == Some(Nation::De),
        }
    }
}

/// Tank points a squadron takes in tow, by the weapon broken down or
/// destroyed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tow {
    pub weapon: String,
    pub points: u32,
    /// A destroyed-tank marker, not broken-down points.
    #[serde(default)]
    pub destroyed: bool,
}

fn is_tank(data: &Data, nation: Option<Nation>, weapon: &str) -> bool {
    nation
        .and_then(|n| data.weapons.resolve(n, weapon))
        .is_some_and(|w| w.class == WeaponClass::Tank)
}

/// The squadrons a scenario sets up (61.41, 62.31, 62.41, 63.31, 63.41).
/// The other scenarios list none.
pub(crate) fn set_up(data: &Data) -> Vec<Squadron> {
    let place = |id: &str| data.map.place(id).map(|p| Location::Hex(p.hex.clone()));
    let (cw, german) = match data.slug() {
        "rommels-arrival" | "desert-fox-campaign" => (0, Some(Location::Box(OffMapBox::Tripoli))),
        "operation-crusader" | "the-last-chance" | "the-long-retreat" => (3, place("benghazi")),
        _ => (0, None),
    };
    let mut out = Vec::new();
    let mut add = |side, at| {
        let id = u8::try_from(out.len() + 1).unwrap_or(u8::MAX);
        out.push(Squadron {
            id,
            side,
            at,
            reserve: BTreeMap::new(),
            returns: None,
            moved: false,
            towed: false,
        });
    };
    if let Some(at) = place("cairo") {
        (0..cw).for_each(|_| add(Side::Cw, at.clone()));
    }
    if let Some(at) = german {
        add(Side::Axis, at);
    }
    out
}

impl GameState {
    fn squadron(&self, side: Side, id: u8) -> Result<&Squadron, Illegal> {
        self.squadrons
            .iter()
            .find(|s| s.id == id && s.side == side && s.returns.is_none())
            .ok_or_else(|| Illegal::new("22.61", format!("{side} has no squadron {id} in play")))
    }

    fn squadron_mut(&mut self, id: u8) -> &mut Squadron {
        self.squadrons
            .iter_mut()
            .find(|s| s.id == id)
            .expect("checked")
    }

    /// Whether a field roll for `side`'s `weapon` in `hex` has a squadron
    /// beside it, which takes one off the die (22.62).
    pub(crate) fn squadron_helps(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        nation: Option<Nation>,
        weapon: &str,
    ) -> bool {
        is_tank(data, nation, weapon)
            && self
                .squadrons
                .iter()
                .any(|s| s.side == side && s.hex() == Some(hex) && s.repairs(nation) && !s.towed)
    }

    /// The nations among `side`'s broken-down `weapon` in `hex`, each with
    /// its points: one roll each (22.14).
    pub(crate) fn repair_groups(
        &self,
        side: Side,
        hex: &HexId,
        weapon: &str,
        settled: bool,
    ) -> Vec<(Option<Nation>, u32)> {
        let mut out: Vec<(Option<Nation>, u32)> = Vec::new();
        for w in self.broken_down.get(hex).into_iter().flatten() {
            if w.side != side || w.weapon != weapon {
                continue;
            }
            let n = w.points - if settled { w.this_stage } else { w.towed };
            if n == 0 {
                continue;
            }
            let nation = w.nation;
            match out
                .iter_mut()
                .find(|(x, _)| !self.modules.tank_delivery || *x == nation)
            {
                Some((_, total)) => *total += n,
                None => out.push((nation, n)),
            }
        }
        out
    }

    /// Runs `f` with only `nation`'s wrecks of `weapon` in `hex` in view,
    /// for a roll that is theirs alone (22.14).
    pub(crate) fn with_nation<R>(
        &mut self,
        side: Side,
        hex: &HexId,
        weapon: &str,
        nation: Option<Nation>,
        f: impl FnOnce(&mut GameState) -> R,
    ) -> R {
        let mut aside: Vec<Wreck> = Vec::new();
        if self.modules.tank_delivery
            && let Some(wrecks) = self.broken_down.get_mut(hex)
        {
            wrecks.retain(|w| {
                let other = w.side == side && w.weapon == weapon && w.nation != nation;
                if other {
                    aside.push(w.clone());
                }
                !other
            });
        }
        let out = f(self);
        if !aside.is_empty() {
            self.broken_down
                .entry(hex.clone())
                .or_default()
                .extend(aside);
        }
        out
    }

    /// The path's CP, refused where a squadron may not go (22.63).
    fn squadron_path(
        &self,
        data: &Data,
        side: Side,
        from: &HexId,
        path: &[HexId],
        cpa: u32,
    ) -> Result<(), Illegal> {
        let none = Default::default();
        let mut cp = Cp::ZERO;
        let mut at = from;
        for step in path {
            if !data.map.adjacent(at, step) {
                return Err(Illegal::new(
                    "8.1x",
                    format!("{step} is not adjacent to {at}"),
                ));
            }
            if self.zoc_at(data, step, side) != crate::zoc::Zoc::Clear
                || self
                    .pieces
                    .values()
                    .any(|q| q.side != side && q.kind.holds_ground() && q.hex() == Some(step))
            {
                return Err(Illegal::new(
                    "22.63",
                    format!("a squadron does not move into {step}, which the enemy controls"),
                ));
            }
            let Some(c) = self.trace_step(data, Mobility::Vehicle, &none, at, step) else {
                return Err(Illegal::new(
                    "8.37",
                    format!("vehicles may not move from {at} into {step}"),
                ));
            };
            cp += c;
            if cp > Cp::whole(cpa) {
                return Err(Illegal::new(
                    "22.63",
                    format!("the move costs {cp} CP by {step}: the squadron has {cpa}"),
                ));
            }
            at = step;
        }
        Ok(())
    }

    /// Where a squadron waiting in an off-map box enters the map.
    fn box_exit(data: &Data, side: Side) -> Option<HexId> {
        let id = match side {
            Side::Axis => "benghazi",
            Side::Cw => "cairo",
        };
        data.map.place(id).map(|p| p.hex.clone())
    }

    /// `Order::MoveSquadron` (22.63, 22.65, R-016).
    pub(crate) fn move_squadron(
        &mut self,
        data: &Data,
        player: Side,
        id: u8,
        path: &[HexId],
        tow: &[Tow],
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.tank_delivery {
            return Err(Illegal::new("22.6", "the squadrons are not in play"));
        }
        if self.clock.phase != Phase::TruckConvoy || self.phasing() != Some(player) {
            return Err(Illegal::new(
                "22.63",
                format!(
                    "a squadron moves in its owner's truck convoy phase, not at {}",
                    self.clock
                ),
            ));
        }
        let s = self.squadron(player, id)?;
        if s.moved {
            return Err(Illegal::new("22.63", "it has moved this phase"));
        }
        let Some(to) = path.last().cloned() else {
            return Err(Illegal::new("22.63", "a move needs a path"));
        };
        let Some(from) = s.hex().cloned() else {
            // From a box it takes the phase to reach the map.
            if path.len() != 1
                || Self::box_exit(data, player).as_ref() != Some(&to)
                || !tow.is_empty()
            {
                return Err(Illegal::new(
                    "22.63",
                    "a squadron off the map comes on at its home port, towing nothing",
                ));
            }
            if player == Side::Axis && self.port_holder("benghazi") != Side::Axis {
                return Err(Illegal::new("22.63", "Benghazi is not in Axis hands"));
            }
            let s = self.squadron_mut(id);
            s.at = Location::Hex(to.clone());
            s.moved = true;
            return Ok(vec![Event::SquadronMoved {
                side: player,
                squadron: id,
                path: vec![to],
                towed: 0,
            }]);
        };
        let total: u32 = tow.iter().map(|t| t.points).sum();
        if total > HOLDS {
            return Err(Illegal::new(
                "22.65",
                format!("a squadron tows at most {HOLDS} tank points"),
            ));
        }
        let cpa = if total > 0 { TOWING_CPA } else { CPA };
        self.squadron_path(data, player, &from, path, cpa)?;
        let mut taken: BTreeSet<(&str, bool)> = BTreeSet::new();
        for t in tow {
            let map = if t.destroyed {
                &self.destroyed_tanks
            } else {
                &self.broken_down
            };
            let there: u32 = map
                .get(&from)
                .into_iter()
                .flatten()
                .filter(|w| w.side == player && w.weapon == t.weapon)
                .filter(|w| is_tank(data, w.nation, &w.weapon))
                .map(|w| w.points - if t.destroyed { 0 } else { w.towed })
                .sum();
            if t.points == 0 || t.points > there || !taken.insert((&t.weapon, t.destroyed)) {
                return Err(Illegal::new(
                    "22.65",
                    format!("{there} {} tank points may be towed from {from}", t.weapon),
                ));
            }
        }
        for t in tow {
            self.haul(&from, &to, player, t);
        }
        let s = self.squadron_mut(id);
        s.at = Location::Hex(to);
        s.moved = true;
        s.towed |= total > 0;
        Ok(vec![Event::SquadronMoved {
            side: player,
            squadron: id,
            path: std::iter::once(from).chain(path.iter().cloned()).collect(),
            towed: total,
        }])
    }

    /// Takes towed points from `from` to `to`.
    fn haul(&mut self, from: &HexId, to: &HexId, side: Side, tow: &Tow) {
        let map = if tow.destroyed {
            &mut self.destroyed_tanks
        } else {
            &mut self.broken_down
        };
        let Some(wrecks) = map.get_mut(from) else {
            return;
        };
        let mut left = tow.points;
        let mut moved = Vec::new();
        for w in wrecks
            .iter_mut()
            .filter(|w| w.side == side && w.weapon == tow.weapon)
        {
            let n = left.min(w.points - if tow.destroyed { 0 } else { w.towed });
            if n == 0 {
                continue;
            }
            w.points -= n;
            w.this_stage = w.this_stage.min(w.points);
            left -= n;
            let mut hauled = w.clone();
            hauled.points = n;
            // Towed broken-down points wait a phase for any repair (22.13).
            hauled.this_stage = if tow.destroyed { 0 } else { n };
            hauled.towed = 0;
            moved.push(hauled);
        }
        wrecks.retain(|w| w.points > 0);
        if wrecks.is_empty() {
            map.remove(from);
        }
        map.entry(to.clone()).or_default().extend(moved);
    }

    /// `Order::SquadronReserve` (22.64): in phase C, waiting tank points
    /// in its hex go into a squadron's reserve, or come out of it.
    pub(crate) fn squadron_reserve(
        &mut self,
        data: &Data,
        player: Side,
        id: u8,
        name: &str,
        points: u32,
        load: bool,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.tank_delivery || self.clock.phase != Phase::Organisation {
            return Err(Illegal::new("22.64", "reserves change hands in phase C"));
        }
        let s = self.squadron(player, id)?;
        let Some(hex) = s.hex().cloned() else {
            return Err(Illegal::new("22.64", "the squadron is off the map"));
        };
        let tank = [Nation::Cw, Nation::De, Nation::It]
            .iter()
            .any(|n| is_tank(data, Some(*n), name));
        if !tank {
            return Err(Illegal::new(
                "22.64",
                "only tank points are held in reserve",
            ));
        }
        let held: u32 = s.reserve.values().sum();
        let in_hex = self
            .repaired
            .get(&player)
            .and_then(|m| m.get(&hex))
            .and_then(|m| m.get(name))
            .copied()
            .unwrap_or(0);
        let have = if load {
            in_hex.min(HOLDS.saturating_sub(held))
        } else {
            s.reserve.get(name).copied().unwrap_or(0)
        };
        if points == 0 || points > have {
            return Err(Illegal::new(
                "22.64",
                format!("{have} {name} points may move, not {points}"),
            ));
        }
        if load {
            let mine = self.repaired.get_mut(&player).expect("checked");
            let here = mine.get_mut(&hex).expect("checked");
            *here.get_mut(name).expect("checked") -= points;
            here.retain(|_, n| *n > 0);
            mine.retain(|_, m| !m.is_empty());
            *self
                .squadron_mut(id)
                .reserve
                .entry(name.to_string())
                .or_default() += points;
        } else {
            let reserve = &mut self.squadron_mut(id).reserve;
            *reserve.get_mut(name).expect("checked") -= points;
            reserve.retain(|_, n| *n > 0);
            *self
                .repaired
                .entry(player)
                .or_default()
                .entry(hex.clone())
                .or_default()
                .entry(name.to_string())
                .or_default() += points;
        }
        Ok(vec![Event::SquadronReserve {
            side: player,
            squadron: id,
            name: name.to_string(),
            points,
            load,
        }])
    }

    /// The destroyed tanks squadron `id` may try where it stands.
    fn squadron_wrecks(&self, data: &Data, s: &Squadron) -> Vec<(String, u32)> {
        let Some(hex) = s.hex().filter(|_| !s.towed) else {
            return Vec::new();
        };
        let mut out: BTreeMap<String, u32> = BTreeMap::new();
        for w in self.destroyed_tanks.get(hex).into_iter().flatten() {
            let key = (s.side, hex.clone(), w.weapon.clone());
            if w.side == s.side
                && s.repairs(w.nation)
                && is_tank(data, w.nation, &w.weapon)
                && !self.destroyed_rolled.contains(&key)
            {
                *out.entry(w.weapon.clone()).or_default() += w.points;
            }
        }
        out.into_iter().collect()
    }

    /// `Order::SquadronRepair` (22.62): a die for each destroyed tank
    /// point of its nation in its hex; a 1 repairs it and none junks it.
    pub(crate) fn squadron_repair(
        &mut self,
        data: &Data,
        player: Side,
        id: u8,
        weapon: &str,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.tank_delivery
            || self.clock.phase != Phase::Repair
            || self.phasing() != Some(player)
        {
            return Err(Illegal::new(
                "22.62",
                "a squadron repairs in its owner's repair phase",
            ));
        }
        let s = self.squadron(player, id)?.clone();
        let Some((_, points)) = self
            .squadron_wrecks(data, &s)
            .into_iter()
            .find(|(w, _)| w == weapon)
        else {
            return Err(Illegal::new(
                "22.62",
                format!("squadron {id} has no destroyed {weapon} it may try now"),
            ));
        };
        let hex = s.hex().cloned().expect("it has wrecks");
        self.destroyed_rolled
            .insert((player, hex.clone(), weapon.to_string()));
        let dice: Vec<u8> = (0..points).map(|_| self.rng.d6()).collect();
        let repaired = dice.iter().filter(|d| **d == 1).count();
        let repaired = u32::try_from(repaired).unwrap_or(0);
        if repaired > 0 {
            let wrecks = self.destroyed_tanks.get_mut(&hex).expect("checked");
            let mut left = repaired;
            for w in wrecks
                .iter_mut()
                .filter(|w| w.side == player && w.weapon == weapon && s.repairs(w.nation))
            {
                let n = left.min(w.points);
                w.points -= n;
                left -= n;
            }
            wrecks.retain(|w| w.points > 0);
            if wrecks.is_empty() {
                self.destroyed_tanks.remove(&hex);
            }
            *self
                .repaired
                .entry(player)
                .or_default()
                .entry(hex.clone())
                .or_default()
                .entry(weapon.to_string())
                .or_default() += repaired;
        }
        Ok(vec![Event::SquadronRepaired {
            side: player,
            squadron: id,
            hex,
            weapon: weapon.to_string(),
            dice,
            repaired,
        }])
    }

    /// What `side`'s squadrons may repair now.
    pub fn squadron_repairs(&self, data: &Data, side: Side) -> Vec<(u8, String, u32)> {
        if self.clock.phase != Phase::Repair || self.phasing() != Some(side) {
            return Vec::new();
        }
        self.squadrons
            .iter()
            .filter(|s| s.side == side)
            .flat_map(|s| {
                self.squadron_wrecks(data, s)
                    .into_iter()
                    .map(|(w, n)| (s.id, w, n))
            })
            .collect()
    }

    /// Where `side`'s squadrons may move now, without a tow.
    pub fn squadron_moves(&self, data: &Data, side: Side) -> Vec<(u8, Vec<Vec<HexId>>)> {
        self.squadron_reach(data, side, CPA)
    }

    /// Where they may move while towing, which is less far (22.65).
    pub fn squadron_tow_moves(&self, data: &Data, side: Side) -> Vec<(u8, Vec<Vec<HexId>>)> {
        self.squadron_reach(data, side, TOWING_CPA)
    }

    fn squadron_reach(&self, data: &Data, side: Side, cpa: u32) -> Vec<(u8, Vec<Vec<HexId>>)> {
        if !self.modules.tank_delivery
            || self.pending.is_some()
            || self.clock.phase != Phase::TruckConvoy
            || self.phasing() != Some(side)
        {
            return Vec::new();
        }
        let none = Default::default();
        // Hexes the enemy closes, asked of once each.
        let mut barred: BTreeMap<HexId, bool> = BTreeMap::new();
        let mut out = Vec::new();
        for s in self.squadrons.iter().filter(|s| s.side == side && !s.moved) {
            if s.returns.is_some() {
                continue;
            }
            let Some(from) = s.hex() else {
                if let Some(exit) = Self::box_exit(data, side)
                    && (side == Side::Cw || self.port_holder("benghazi") == Side::Axis)
                {
                    out.push((s.id, vec![vec![exit]]));
                }
                continue;
            };
            let mut best: BTreeMap<HexId, (Cp, Vec<HexId>)> = BTreeMap::new();
            best.insert(from.clone(), (Cp::ZERO, Vec::new()));
            // Cheapest first, so that no hex is gone through twice.
            let mut open = BTreeSet::from([(Cp::ZERO, from.clone())]);
            while let Some((_, at)) = open.pop_first() {
                let (spent, path) = best[&at].clone();
                for next in data.map.neighbours(&at) {
                    let Some(c) = self.trace_step(data, Mobility::Vehicle, &none, &at, &next)
                    else {
                        continue;
                    };
                    let mut total = spent;
                    total += c;
                    if total > Cp::whole(cpa)
                        || best.get(&next).is_some_and(|(b, _)| *b <= total)
                        || *barred.entry(next.clone()).or_insert_with(|| {
                            self.zoc_at(data, &next, side) != crate::zoc::Zoc::Clear
                                || self.pieces.values().any(|q| {
                                    q.side != side
                                        && q.kind.holds_ground()
                                        && q.hex() == Some(&next)
                                })
                        })
                    {
                        continue;
                    }
                    let mut way = path.clone();
                    way.push(next.clone());
                    if let Some((was, _)) = best.insert(next.clone(), (total, way)) {
                        open.remove(&(was, next.clone()));
                    }
                    open.insert((total, next));
                }
            }
            best.remove(from);
            out.push((s.id, best.into_values().map(|(_, p)| p).collect()));
        }
        out
    }

    /// Whether the phasing side has a squadron that may still move.
    pub(crate) fn squadrons_to_move(&self) -> bool {
        self.modules.tank_delivery
            && self.phasing().is_some_and(|side| {
                self.squadrons
                    .iter()
                    .any(|s| s.side == side && !s.moved && s.returns.is_none())
            })
    }

    /// After every order: a squadron alone where the enemy stands or
    /// exerts a ZOC is eliminated (22.63).
    pub(crate) fn catch_squadrons(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.tank_delivery
            || matches!(
                self.pending,
                Some(
                    crate::state::Pending::SetUp { .. }
                        | crate::state::Pending::PlaceArrivals { .. }
                )
            )
        {
            return;
        }
        let caught: Vec<(u8, Side, HexId)> = self
            .squadrons
            .iter()
            .filter_map(|s| {
                let hex = s.hex()?;
                let enemy_here = self
                    .pieces
                    .values()
                    .any(|q| q.side != s.side && self.is_combatant(q) && q.hex() == Some(hex));
                let alone = !self.friendly_combat_in(hex, s.side, &[]);
                (alone && (enemy_here || self.zoc_at(data, hex, s.side) != crate::zoc::Zoc::Clear))
                    .then(|| (s.id, s.side, hex.clone()))
            })
            .collect();
        for (id, side, hex) in caught {
            let back = self.clock.game_turn.saturating_add(AWAY);
            let home = data
                .map
                .place(match side {
                    Side::Cw => "cairo",
                    Side::Axis => "benghazi",
                })
                .map(|p| Location::Hex(p.hex.clone()));
            let s = self.squadron_mut(id);
            s.returns = Some(back);
            s.reserve.clear();
            if let Some(home) = home {
                s.at = home;
            }
            events.push(Event::SquadronEliminated {
                side,
                squadron: id,
                hex,
                returns: back,
            });
        }
    }

    /// A new stage or truck convoy phase for the squadrons; an eliminated
    /// one comes back on its Game-Turn.
    pub(crate) fn squadrons_new_stage(&mut self) {
        let turn = self.clock.game_turn;
        // An Axis squad waits while its Benghazi is in enemy hands.
        let waits = self.port_holder("benghazi") == Side::Cw;
        for s in &mut self.squadrons {
            s.moved = false;
            s.towed = false;
            if s.returns.is_some_and(|t| turn >= t) && !(waits && s.side == Side::Axis) {
                s.returns = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::Order;
    use crate::state::Modules;

    const TANK: &str = "Pz III H";

    fn data() -> Data {
        Data::load("operation-crusader").unwrap()
    }

    /// An empty board with the German squad at Benghazi, the Axis to
    /// move in `phase`.
    fn board(data: &Data, phase: Phase) -> (GameState, u8, HexId) {
        let mut state = GameState::with_modules(data, 5, Modules::ALL).unwrap();
        state.pending = None;
        state.pieces.clear();
        state.clock.phase = phase;
        state.clock.half = Some(crate::clock::Half::A);
        state.player_a = Some(Side::Axis);
        let squad = state
            .squadrons
            .iter()
            .find(|s| s.side == Side::Axis)
            .unwrap();
        let (id, hex) = (squad.id, squad.hex().unwrap().clone());
        (state, id, hex)
    }

    fn wreck(nation: Nation, points: u32) -> Wreck {
        Wreck {
            side: Side::Axis,
            nation: Some(nation),
            weapon: TANK.into(),
            points,
            this_stage: 0,
            towed: 0,
            unit: None,
        }
    }

    #[test]
    fn the_scenario_cases_place_the_squadrons_62_31_62_41() {
        let data = data();
        let state = GameState::with_modules(&data, 1, Modules::ALL).unwrap();
        let cairo = data.map.place("cairo").unwrap().hex.clone();
        let cw: Vec<_> = state
            .squadrons
            .iter()
            .filter(|s| s.side == Side::Cw)
            .collect();
        assert_eq!(cw.len(), 3);
        assert!(cw.iter().all(|s| s.hex() == Some(&cairo)));
        assert_eq!(state.squadrons.len(), 4);
    }

    #[test]
    fn a_squad_moves_in_the_truck_convoy_phase_towing_three_22_63_22_65() {
        let data = data();
        let (mut state, id, from) = board(&data, Phase::Repair);
        state
            .broken_down
            .insert(from.clone(), vec![wreck(Nation::De, 5)]);
        let to = state.squadron_moves(&data, Side::Axis);
        assert!(to.is_empty(), "not the truck convoy phase");
        state.clock.phase = Phase::TruckConvoy;
        let path = state.squadron_moves(&data, Side::Axis)[0]
            .1
            .iter()
            .min_by_key(|p| p.len())
            .unwrap()
            .clone();
        let order = |points| Order::MoveSquadron {
            squadron: id,
            path: path.clone(),
            tow: vec![Tow {
                weapon: TANK.into(),
                points,
                destroyed: false,
            }],
        };
        assert_eq!(
            state.apply(&data, Side::Axis, order(4)).unwrap_err().case,
            "22.65"
        );
        state.apply(&data, Side::Axis, order(3)).unwrap();
        let end = path.last().unwrap();
        assert_eq!(state.broken_down[end][0].points, 3);
        assert_eq!(state.broken_down[&from][0].points, 2);
    }

    #[test]
    fn a_squad_takes_one_off_a_german_tank_s_field_die_22_62_22_7() {
        let data = data();
        let (state, _, hex) = board(&data, Phase::Repair);
        assert!(state.squadron_helps(&data, Side::Axis, &hex, Some(Nation::De), TANK));
        assert!(!state.squadron_helps(&data, Side::Axis, &hex, Some(Nation::It), "M 13/40"));
    }

    #[test]
    fn a_squad_repairs_destroyed_german_tanks_on_a_one_and_junks_none_22_62() {
        let data = data();
        let (mut state, id, hex) = board(&data, Phase::Repair);
        state
            .destroyed_tanks
            .insert(hex.clone(), vec![wreck(Nation::De, 30)]);
        let events = state
            .apply(
                &data,
                Side::Axis,
                Order::SquadronRepair {
                    squadron: id,
                    weapon: TANK.into(),
                },
            )
            .unwrap();
        let Some(Event::SquadronRepaired { dice, repaired, .. }) = events.first() else {
            panic!("{events:?}");
        };
        assert_eq!(*repaired as usize, dice.iter().filter(|d| **d == 1).count());
        let left = state.destroyed_tanks.get(&hex).map_or(0, |w| w[0].points);
        assert_eq!(left + repaired, 30);
    }

    #[test]
    fn german_and_italian_wrecks_are_rolled_for_apart_22_14() {
        let data = data();
        let (mut state, _, hex) = board(&data, Phase::Repair);
        let mut cars = vec![wreck(Nation::De, 2), wreck(Nation::It, 3)];
        cars.iter_mut()
            .for_each(|w| w.weapon = "armoured-car".into());
        state.broken_down.insert(hex.clone(), cars);
        let groups = state.repair_groups(Side::Axis, &hex, "armoured-car", false);
        assert_eq!(groups, vec![(Some(Nation::De), 2), (Some(Nation::It), 3)]);
    }

    #[test]
    fn a_squad_alone_in_an_enemy_zoc_is_eliminated_for_eight_turns_22_63() {
        let data = data();
        let set = GameState::with_modules(&data, 5, Modules::ALL).unwrap();
        let (mut state, id, hex) = board(&data, Phase::TruckConvoy);
        let mut enemy = set
            .pieces
            .values()
            .find(|p| p.side == Side::Cw && set.is_combatant(p) && p.toe > 0)
            .unwrap()
            .clone();
        enemy.location = Location::Hex(hex.clone());
        state.pieces.insert(enemy.id.clone(), enemy);
        let mut events = Vec::new();
        state.catch_squadrons(&data, &mut events);
        let s = state.squadrons.iter().find(|s| s.id == id).unwrap();
        assert_eq!(s.returns, Some(state.clock.game_turn + AWAY));
        assert!(matches!(events[..], [Event::SquadronEliminated { .. }]));
    }

    #[test]
    fn every_towing_destination_offered_is_accepted_22_65() {
        let data = data();
        let (mut state, id, from) = board(&data, Phase::TruckConvoy);
        state.broken_down.insert(from, vec![wreck(Nation::De, 5)]);
        let paths = state.squadron_tow_moves(&data, Side::Axis)[0].1.clone();
        assert!(!paths.is_empty());
        for path in paths {
            let order = Order::MoveSquadron {
                squadron: id,
                path,
                tow: vec![Tow {
                    weapon: TANK.into(),
                    points: 1,
                    destroyed: false,
                }],
            };
            state.clone().apply(&data, Side::Axis, order).unwrap();
        }
    }
}
