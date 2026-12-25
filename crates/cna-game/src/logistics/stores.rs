//! Stores and the turn's accounting (49.3, 51.x, 52.6): at the start of a
//! Game-Turn the unfed are counted, supplies evaporate, and prisoners,
//! guards and units eat; prisoners eat again each Operations Stage.

use super::{Stock, Supply};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::oa::Nation;
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A unit's stores for a Game-Turn: 4 a TOE point, 2 on half rations
/// (51.11, 51.23); an HQ or engineers 1 (51.13); a guard point 2 (51.17).
const PER_TOE: u32 = 4;
const HALF_PER_TOE: u32 = 2;
const HQ_STORES: u32 = 1;
const PER_GUARD: u32 = 2;
/// Prisoners to one Store Point an Operations Stage (51.12, R-053).
const PRISONERS_PER_STORE: u32 = 5;
/// The cohesion level an Italian unit without its pasta acts at (52.6).
const PASTA_LEVEL: i32 = -26;
const PASTA_THRESHOLD: i32 = -10;

/// What the Logistics Game keeps about feeding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rations {
    /// Units ordered to take half rations when short (51.23).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub half: BTreeSet<PieceId>,
    /// Units that are on half rations this Game-Turn.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub on_half: BTreeSet<PieceId>,
    /// Game-Turns running each unit has had nothing (51.21, 51.22).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unfed: BTreeMap<PieceId, u8>,
    /// Italian battalions whose pasta water failed this Game-Turn
    /// (52.6, R-060).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub no_pasta: BTreeSet<PieceId>,
    /// The cohesion level each disorganised for want of pasta goes back
    /// to when it gets it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sulking: BTreeMap<PieceId, i32>,
}

impl GameState {
    /// The start of a Game-Turn (Stage IV).
    pub(crate) fn stores_stage(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.logistics_game {
            return;
        }
        self.hunger_attrition(data, events);
        self.evaporate(data, events);
        self.feed_guards(data, events);
        self.feed_units(data, events);
    }

    /// 51.22, R-052: at the end of the second, fourth, sixth unfed turn a
    /// unit of infantry loses 2%, 4%, 6% of its strength, to the nearest
    /// point.
    fn hunger_attrition(&mut self, data: &Data, events: &mut Vec<Event>) {
        let due: Vec<(PieceId, u32)> = self
            .logistics
            .rations
            .unfed
            .iter()
            .filter(|(_, n)| **n > 0 && **n % 2 == 0)
            .filter_map(|(id, n)| {
                let p = self.pieces.get(id)?;
                if self.foot_water(data, p) == 0 {
                    return None;
                }
                let points = (p.toe * u32::from(*n) + 50) / 100;
                (points > 0).then(|| (id.clone(), points))
            })
            .collect();
        for (id, points) in due {
            events.push(Event::Starved {
                piece: id.clone(),
                points,
            });
            self.take_loss(&id, points, events);
        }
    }

    /// 49.3, R-042: a share of all fuel and water standing about is lost,
    /// rounded down for each holder.
    fn evaporate(&mut self, data: &Data, events: &mut Vec<Event>) {
        let rates = data.logistics.evaporation;
        let week = data.calendar.week(u32::from(self.clock.game_turn));
        let desert_war =
            week.is_some_and(|w| w.year == 1940 && w.month >= 9 || w.year == 1941 && w.month <= 8);
        for side in [Side::Axis, Side::Cw] {
            let percent = if side == Side::Cw && desert_war {
                rates.commonwealth
            } else {
                rates.standard
            };
            let lost = self.lose_share(side, percent, true);
            if !lost.is_empty() {
                events.push(Event::Evaporated { side, stock: lost });
            }
        }
    }

    /// Hot weather takes a further share of what is in dumps and trucks,
    /// not in tanks (29.34, R-040).
    pub(crate) fn hot_weather_evaporation(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.logistics_game {
            return;
        }
        for side in [Side::Axis, Side::Cw] {
            let lost = self.lose_share(side, data.logistics.evaporation.hot, false);
            if !lost.is_empty() {
                events.push(Event::Evaporated { side, stock: lost });
            }
        }
    }

    /// Takes `percent` of the fuel and water `side` has in dumps, trucks
    /// and, with `tanks`, its vehicles' tanks.
    fn lose_share(&mut self, side: Side, percent: u32, tanks: bool) -> Stock {
        let mine: BTreeSet<PieceId> = self
            .pieces
            .values()
            .filter(|p| p.side == side)
            .map(|p| p.id.clone())
            .collect();
        let mut lost = Stock::default();
        let cut = |v: &mut u32, total: &mut u32| {
            let n = (u64::from(*v) * u64::from(percent) / 100) as u32;
            *v -= n;
            *total += n;
        };
        let l = &mut self.logistics;
        for (id, s) in &mut l.dumps {
            if mine.contains(id) {
                cut(&mut s.fuel, &mut lost.fuel);
                cut(&mut s.water, &mut lost.water);
            }
        }
        for (id, lot) in &mut l.lots {
            if mine.contains(id) {
                cut(&mut lot.cargo.fuel, &mut lost.fuel);
                cut(&mut lot.cargo.water, &mut lost.water);
            }
        }
        for w in l.wrecks.values_mut().flatten() {
            if w.side == side {
                cut(&mut w.cargo.fuel, &mut lost.fuel);
                cut(&mut w.cargo.water, &mut lost.water);
                if tanks {
                    cut(&mut w.tanks, &mut lost.fuel);
                }
            }
        }
        if tanks {
            for (id, h) in &mut l.held {
                if mine.contains(id) {
                    cut(&mut h.fuel, &mut lost.fuel);
                }
            }
        }
        self.ledger_mut(side).lost.add(lost);
        lost
    }

    /// Whether `piece` can take `n` of `what` from its hex, and does.
    fn draw_all(&mut self, data: &Data, id: &PieceId, what: Supply, n: u32) -> bool {
        let side = self.pieces[id].side;
        let sources = self.sources(data, id, what);
        let at_hand = sources
            .iter()
            .fold(0u32, |t, s| t.saturating_add(self.has(id, s, what)));
        if at_hand < n {
            return false;
        }
        let mut left = n;
        for s in sources {
            let k = self.has(id, &s, what).min(left);
            if k > 0 {
                self.take(id, &s, what, k);
                left -= k;
            }
        }
        *self.ledger_mut(side).spent.get_mut(what) += n;
        true
    }

    /// The stores `piece` needs for a turn on full and on half rations.
    pub(crate) fn rations_of(&self, data: &Data, piece: &Piece) -> (u32, u32) {
        // 27.74, 27.84: a commando just landed has its stores with it.
        if self.commando_supplied(&piece.id) {
            return (0, 0);
        }
        if !Self::holds_supply(piece) || piece.toe == 0 {
            return (0, 0);
        }
        if piece.kind == PieceKind::Hq || self.engineer_capable(data, piece) {
            return (HQ_STORES, HQ_STORES);
        }
        (piece.toe * PER_TOE, piece.toe * HALF_PER_TOE)
    }

    /// 51.1x, 51.23: each unit on the map eats from its hex, those
    /// longest without first; full rations if they are there, half if it
    /// is ordered to and only they are, else nothing and a Disorganisation
    /// Point (51.21).
    fn feed_units(&mut self, data: &Data, events: &mut Vec<Event>) {
        self.logistics.rations.on_half.clear();
        self.logistics.rations.no_pasta.clear();
        let mut due: Vec<(PieceId, u32, u32)> = self
            .pieces
            .values()
            .filter(|p| matches!(p.location, Location::Hex(_)))
            .filter_map(|p| {
                let (full, half) = self.rations_of(data, p);
                (full > 0).then(|| (p.id.clone(), full, half))
            })
            .collect();
        let unfed = &self.logistics.rations.unfed;
        due.sort_by_key(|(id, ..)| {
            (
                std::cmp::Reverse(unfed.get(id).copied().unwrap_or(0)),
                id.clone(),
            )
        });
        for (id, full, half) in due {
            let fed = self.draw_all(data, &id, Supply::Stores, full);
            let halved = !fed
                && self.logistics.rations.half.contains(&id)
                && self.draw_all(data, &id, Supply::Stores, half);
            if halved {
                self.logistics.rations.on_half.insert(id.clone());
            }
            if fed || halved {
                self.logistics.rations.unfed.remove(&id);
                self.pasta(data, &id, events);
                continue;
            }
            let n = self.logistics.rations.unfed.entry(id.clone()).or_default();
            *n = n.saturating_add(1);
            let p = self.pieces.get_mut(&id).expect("listed");
            p.cohesion.earn_dp(1);
            events.push(Event::Unfed { piece: id });
        }
    }

    /// Whether `id` is an Italian battalion, which wants water with its
    /// stores (52.6).
    fn wants_pasta(&self, data: &Data, id: &PieceId) -> bool {
        let p = &self.pieces[id];
        p.nation == Some(Nation::It)
            && p.kind == PieceKind::Combat
            && self.largest(data, std::iter::once(id.clone())) == Some("battalion")
    }

    fn pasta(&mut self, data: &Data, id: &PieceId, events: &mut Vec<Event>) {
        if !self.wants_pasta(data, id) {
            return;
        }
        if self.draw_all(data, id, Supply::Water, 1) {
            self.forgive(id);
            return;
        }
        self.logistics.rations.no_pasta.insert(id.clone());
        let level = self.pieces[id].cohesion.level;
        if level <= PASTA_THRESHOLD && !self.logistics.rations.sulking.contains_key(id) {
            self.logistics.rations.sulking.insert(id.clone(), level);
            self.pieces.get_mut(id).expect("listed").cohesion.level = level.min(PASTA_LEVEL);
        }
        events.push(Event::NoPasta { piece: id.clone() });
    }

    /// The pasta has come: the unit has its own cohesion back (52.6).
    fn forgive(&mut self, id: &PieceId) {
        if let Some(level) = self.logistics.rations.sulking.remove(id)
            && let Some(p) = self.pieces.get_mut(id)
        {
            p.cohesion.level = level;
        }
    }

    /// Water reaching a unit sulking for want of pasta ends that at once
    /// (R-060); the limit on its movement lasts the turn.
    pub(crate) fn settle_pasta(&mut self, data: &Data) {
        let waiting: Vec<PieceId> = self.logistics.rations.sulking.keys().cloned().collect();
        for id in waiting {
            let here = self
                .pieces
                .get(&id)
                .is_some_and(|p| matches!(p.location, Location::Hex(_)));
            if here && self.draw_all(data, &id, Supply::Water, 1) {
                self.forgive(&id);
            }
        }
    }

    /// Guards eat with their captor's stores (51.17): from the hex, else
    /// from the nearest dump.
    fn feed_guards(&mut self, data: &Data, events: &mut Vec<Event>) {
        for (side, hex, points) in camps(&self.guards) {
            self.feed_camp(data, side, &hex, points * PER_GUARD, events);
        }
    }

    /// Prisoners eat first each Operations Stage, one Store Point to five
    /// or part of five, from the nearest dump at any distance (51.12,
    /// R-053).
    pub(crate) fn feed_prisoners(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.logistics_game {
            return;
        }
        for (side, hex, points) in camps(&self.prisoners) {
            self.feed_camp(
                data,
                side,
                &hex,
                points.div_ceil(PRISONERS_PER_STORE),
                events,
            );
        }
    }

    fn feed_camp(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        need: u32,
        events: &mut Vec<Event>,
    ) {
        let mut dumps: Vec<(u32, PieceId)> = self
            .logistics
            .dumps
            .iter()
            .filter(|(id, s)| s.stores > 0 && self.pieces.get(*id).is_some_and(|p| p.side == side))
            .filter_map(|(id, _)| {
                let at = self.pieces[id].hex()?;
                Some((data.map.distance(hex, at, u32::MAX)?, id.clone()))
            })
            .collect();
        dumps.sort();
        let mut left = need;
        for (_, id) in dumps {
            let stock = self.logistics.dumps.get_mut(&id).expect("listed");
            let n = stock.stores.min(left);
            stock.stores -= n;
            left -= n;
        }
        self.ledger_mut(side).spent.stores += need - left;
        if left > 0 {
            events.push(Event::CampUnfed {
                side,
                hex: hex.clone(),
                short: left,
            });
        }
    }

    /// Whether any of a stack is on half rations and so may not walk into
    /// an enemy zone (51.23).
    pub(crate) fn hungry_stack(&self, pieces: &[PieceId]) -> bool {
        self.modules.logistics_game
            && pieces
                .iter()
                .any(|id| self.logistics.rations.on_half.contains(id))
    }

    /// `Order::SetRations`: whether these units take half rations when
    /// there are not enough for full (51.23).
    pub(crate) fn set_rations(
        &mut self,
        player: Side,
        pieces: &[PieceId],
        half: bool,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "51.23";
        if !self.modules.logistics_game || self.clock.phase != crate::clock::Phase::Organisation {
            return Err(Illegal::new(case, "rations are ordered in phase C"));
        }
        if pieces.is_empty() {
            return Err(Illegal::new(case, "no unit is named"));
        }
        for id in pieces {
            if !Self::holds_supply(self.own_at(player, id, case)?) {
                return Err(Illegal::new(case, format!("{id} draws no rations")));
            }
        }
        let mut events = Vec::new();
        for id in pieces {
            if half {
                self.logistics.rations.half.insert(id.clone());
            } else {
                self.logistics.rations.half.remove(id);
            }
            events.push(Event::RationsSet {
                piece: id.clone(),
                half,
            });
        }
        Ok(events)
    }
}

fn camps(of: &BTreeMap<Side, BTreeMap<HexId, u32>>) -> Vec<(Side, HexId, u32)> {
    of.iter()
        .flat_map(|(side, hexes)| hexes.iter().map(move |(h, n)| (*side, h.clone(), *n)))
        .filter(|(.., n)| *n > 0)
        .collect()
}

/// Keeps to each viewer its own hunger.
pub(super) fn redact(rations: &mut serde_json::Value, enemy_piece: &dyn Fn(&str) -> bool) {
    let Some(r) = rations.as_object_mut() else {
        return;
    };
    for value in r.values_mut() {
        if let Some(a) = value.as_array_mut() {
            a.retain(|id| !id.as_str().is_some_and(enemy_piece));
        }
        if let Some(m) = value.as_object_mut() {
            m.retain(|id, _| !enemy_piece(id));
        }
    }
}
