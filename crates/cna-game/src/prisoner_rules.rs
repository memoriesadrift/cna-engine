//! Prisoners beyond the march (§28): the captor's three-hex shift on
//! taking them (28.12), which also keeps a hex to 40 points (28.14), and
//! escaped prisoners walking home (28.24). Behind the `prisoner_rules`
//! module.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use cna_data::cp::Cp;
use cna_data::map::{HexId, Settlement};
use cna_data::scenario::Side;
use cna_rules::movement::Mobility;

use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceKind};
use crate::prisoners::{MAX_PER_HEX, PRISONER_CPA, add, departure_hexes, held, take};
use crate::state::{GameState, Pending};
use crate::zoc::Zoc;

/// How far the captor may move prisoners it has just taken (28.12).
const SHIFT: usize = 3;

impl GameState {
    /// After an order: asks a captor to place prisoners just taken. A
    /// hex with nowhere for them to go is passed over.
    pub(crate) fn raise_prisoner_shift(&mut self, data: &Data) {
        while self.pending.is_none() && !self.is_over() && !self.fresh_prisoners.is_empty() {
            let (side, hex, fresh) = self.fresh_prisoners.remove(0);
            let there = held(&self.prisoners, side, &hex);
            let points = fresh.min(there).max(there.saturating_sub(MAX_PER_HEX));
            if points == 0 || self.shift_from(data, side, &hex).is_empty() {
                continue;
            }
            self.pending = Some(Pending::ShiftPrisoners { side, hex, points });
        }
    }

    /// Why `side`'s prisoners may not be moved from `at` into `next`
    /// (28.12).
    fn shift_step(&self, data: &Data, side: Side, at: &HexId, next: &HexId) -> Result<(), Illegal> {
        let no = |why: String| Err(Illegal::new("28.12", why));
        if !data.map.adjacent(at, next) {
            return no(format!("{next} is not adjacent to {at}"));
        }
        if self
            .pieces
            .values()
            .any(|q| q.side != side && q.kind.holds_ground() && q.hex() == Some(next))
        {
            return no(format!("{next} is enemy-occupied"));
        }
        if !self.friendly_combat_in(next, side, &[]) && self.zoc_at(data, next, side) != Zoc::Clear
        {
            return no(format!("{next} is enemy-controlled"));
        }
        if self
            .trace_step(data, Mobility::Foot, &Default::default(), at, next)
            .is_none()
        {
            return no(format!("{next} is impassable from {at}"));
        }
        Ok(())
    }

    /// The hexes prisoners in `from` may be moved to, each by a shortest
    /// path, those with no room left out (28.14).
    fn shift_from(&self, data: &Data, side: Side, from: &HexId) -> Vec<Vec<HexId>> {
        let departures = departure_hexes(data, side);
        let mut paths: BTreeMap<HexId, Vec<HexId>> = BTreeMap::new();
        let mut edge = vec![(from.clone(), Vec::new())];
        for _ in 0..SHIFT {
            let mut further = Vec::new();
            for (at, path) in &edge {
                for next in data.map.neighbours(at) {
                    if next == *from
                        || paths.contains_key(&next)
                        || self.shift_step(data, side, at, &next).is_err()
                    {
                        continue;
                    }
                    let mut way: Vec<HexId> = path.clone();
                    way.push(next.clone());
                    paths.insert(next.clone(), way.clone());
                    if !departures.contains(&next) {
                        further.push((next, way));
                    }
                }
            }
            edge = further;
        }
        paths
            .into_iter()
            .filter(|(to, _)| {
                departures.contains(to) || held(&self.prisoners, side, to) < MAX_PER_HEX
            })
            .map(|(_, way)| way)
            .collect()
    }

    /// The hexes `side`'s pending prisoner shift may go to, each with its
    /// path (28.12).
    pub fn shift_options(&self, data: &Data, side: Side) -> Vec<Vec<HexId>> {
        match &self.pending {
            Some(Pending::ShiftPrisoners { side: s, hex, .. }) if *s == side => {
                self.shift_from(data, side, hex)
            }
            _ => Vec::new(),
        }
    }

    /// `Order::ShiftPrisoners`.
    pub(crate) fn shift_prisoners(
        &mut self,
        data: &Data,
        player: Side,
        path: &[HexId],
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        let Some(Pending::ShiftPrisoners {
            hex: from,
            points: waiting,
            ..
        }) = self.pending.clone()
        else {
            return Err(Illegal::new("28.12", "no prisoners wait to be moved"));
        };
        if path.is_empty() || path.len() > SHIFT {
            return Err(Illegal::new(
                "28.12",
                format!("prisoners just taken move one to {SHIFT} hexes"),
            ));
        }
        let waiting = waiting.min(held(&self.prisoners, player, &from));
        if points == 0 || points > waiting {
            return Err(Illegal::new(
                "28.12",
                format!("{waiting} prisoner points wait in {from}, not {points}"),
            ));
        }
        let departures = departure_hexes(data, player);
        let mut at = &from;
        for (i, next) in path.iter().enumerate() {
            if *next == from {
                return Err(Illegal::new("28.12", "the move comes back to its start"));
            }
            self.shift_step(data, player, at, next)?;
            if departures.contains(next) && i + 1 < path.len() {
                return Err(Illegal::new("28.15", "prisoners leave play there"));
            }
            at = next;
        }
        let to = at.clone();
        let total = held(&self.prisoners, player, &to) + points;
        if !departures.contains(&to) && total > MAX_PER_HEX {
            return Err(Illegal::new(
                "28.14",
                format!("{to} would hold {total} prisoner points: at most {MAX_PER_HEX}"),
            ));
        }
        take(&mut self.prisoners, player, &from, points);
        let mut events = vec![Event::PrisonersShifted {
            side: player,
            from: from.clone(),
            to: to.clone(),
            points,
        }];
        self.add_prisoners(data, player, &to, points, &mut events);
        self.pending = (waiting > points).then_some(Pending::ShiftPrisoners {
            side: player,
            hex: from,
            points: waiting - points,
        });
        Ok(events)
    }

    /// The Pass that ends a shift.
    pub(crate) fn end_prisoner_shift(&mut self, data: &Data) -> Result<Vec<Event>, Illegal> {
        if let Some(Pending::ShiftPrisoners { side, hex, .. }) = &self.pending {
            let there = held(&self.prisoners, *side, hex);
            if there > MAX_PER_HEX && !self.shift_from(data, *side, hex).is_empty() {
                return Err(Illegal::new(
                    "28.14",
                    format!(
                        "{hex} holds {there} prisoner points: move some on, {MAX_PER_HEX} may stay"
                    ),
                ));
            }
        }
        self.pending = None;
        Ok(Vec::new())
    }

    /// Whether escapees of `side` standing in `hex` have water (28.24): a
    /// place with water without limit, or a village or bir whose well
    /// gives.
    pub(crate) fn has_water_to_hand(&self, data: &Data, side: Side, hex: &HexId) -> bool {
        self.unlimited_water(data, side, &Location::Hex(hex.clone()))
            || matches!(
                data.map.hex(hex).and_then(|h| h.settlement),
                Some(Settlement::Village | Settlement::Bir)
            ) && !self
                .logistics
                .water
                .wells
                .get(hex)
                .is_some_and(|w| w.depleted || w.poisoned)
    }

    /// `side`'s escapees walk 8 CP as foot toward the nearest friendly
    /// unit or major city at the start of its truck convoy phase, and
    /// rejoin on reaching it; in a logistics game those that end without
    /// water lose a tenth, rounded up (28.24).
    pub(crate) fn walk_escapees(&mut self, data: &Data, side: Side, events: &mut Vec<Event>) {
        if !self.modules.prisoner_rules {
            return;
        }
        let Some(groups) = self.escapees.remove(&side) else {
            return;
        };
        for (from, points) in groups {
            let to = self.escape_walk(data, side, &from);
            let rejoined = self.safe_for(data, side, &to);
            let lost = if !rejoined
                && self.modules.logistics_game
                && !self.has_water_to_hand(data, side, &to)
            {
                points.div_ceil(10)
            } else {
                0
            };
            let left = points - lost;
            if rejoined {
                *self.escaped.entry(side).or_default() += left;
            } else {
                add(&mut self.escapees, side, &to, left);
            }
            events.push(Event::EscapeesWalked {
                side,
                from,
                to,
                points: left,
                lost,
                rejoined,
            });
        }
    }

    /// Whether `hex` ends an escape: a friendly unit, or a major city no
    /// enemy stands in.
    fn safe_for(&self, data: &Data, side: Side, hex: &HexId) -> bool {
        let mut enemy = false;
        for p in self.pieces.values().filter(|p| p.hex() == Some(hex)) {
            if p.side == side {
                if matches!(
                    p.kind,
                    PieceKind::Combat | PieceKind::Hq | PieceKind::SupplyUnit
                ) {
                    return true;
                }
            } else if p.kind.holds_ground() {
                enemy = true;
            }
        }
        !enemy
            && data
                .map
                .hex(hex)
                .is_some_and(|h| h.settlement == Some(Settlement::MajorCity))
    }

    /// Where the escapees in `from` are after one walk.
    fn escape_walk(&self, data: &Data, side: Side, from: &HexId) -> HexId {
        let blocked = self.trace_blocked(data, side);
        let mut best: BTreeMap<HexId, (Cp, HexId)> =
            BTreeMap::from([(from.clone(), (Cp::ZERO, from.clone()))]);
        let mut queue = BinaryHeap::from([Reverse((Cp::ZERO, from.clone()))]);
        while let Some(Reverse((cp, at))) = queue.pop() {
            if best[&at].0 < cp {
                continue;
            }
            if self.safe_for(data, side, &at) {
                // Back along the way to the last hex within 8 CP.
                let mut here = at;
                while best[&here].0 > Cp::whole(PRISONER_CPA) {
                    here = best[&here].1.clone();
                }
                return here;
            }
            for n in data.map.neighbours(&at) {
                let Some(c) = self.trace_step(data, Mobility::Foot, &blocked, &at, &n) else {
                    continue;
                };
                let next = cp + c;
                if best.get(&n).is_some_and(|(b, _)| *b <= next) {
                    continue;
                }
                best.insert(n.clone(), (next, at.clone()));
                queue.push(Reverse((next, n)));
            }
        }
        from.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Phase;
    use crate::movement::test_support::{hex, moving};
    use crate::order::Order;
    use crate::state::Modules;

    fn data() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    /// The Commonwealth's movement, every module on and no piece within
    /// reach of the hex prisoners are taken in.
    fn board(data: &Data) -> (GameState, HexId) {
        let mut state = moving(data, 3, Side::Cw);
        state.modules = Modules::ALL;
        state.pieces.clear();
        (state, hex("C3511"))
    }

    fn take(state: &mut GameState, data: &Data, at: &HexId, points: u32) {
        let mut events = Vec::new();
        state.capture_prisoners(data, Side::Cw, at, points, &mut events);
        state.raise_prisoner_shift(data);
    }

    fn held(state: &GameState, at: &HexId) -> u32 {
        state
            .prisoners
            .get(&Side::Cw)
            .and_then(|m| m.get(at))
            .copied()
            .unwrap_or(0)
    }

    #[test]
    fn the_captor_moves_fresh_prisoners_up_to_three_hexes_28_12() {
        let data = data();
        let (mut state, at) = board(&data);
        take(&mut state, &data, &at, 7);
        assert!(matches!(
            state.pending,
            Some(Pending::ShiftPrisoners {
                side: Side::Cw,
                points: 7,
                ..
            })
        ));
        let options = state.shift_options(&data, Side::Cw);
        assert!(options.iter().all(|p| (1..=3).contains(&p.len())));
        let path = options.iter().find(|p| p.len() == 3).unwrap().clone();
        let to = path.last().unwrap().clone();
        // A fourth hex is refused.
        let mut four = path.clone();
        four.push(
            data.map
                .neighbours(&to)
                .into_iter()
                .find(|n| !path.contains(n) && *n != at)
                .unwrap(),
        );
        let order = |path: Vec<HexId>, points| Order::ShiftPrisoners { path, points };
        let e = state.apply(&data, Side::Cw, order(four, 7)).unwrap_err();
        assert_eq!(e.case, "28.12");
        state.apply(&data, Side::Cw, order(path, 7)).unwrap();
        assert_eq!((held(&state, &at), held(&state, &to)), (0, 7));
        assert!(state.pending.is_none());
    }

    #[test]
    fn a_hex_is_brought_down_to_forty_28_14() {
        let data = data();
        let (mut state, at) = board(&data);
        take(&mut state, &data, &at, 55);
        let e = state.apply(&data, Side::Cw, Order::Pass).unwrap_err();
        assert_eq!(e.case, "28.14");
        let path = state.shift_options(&data, Side::Cw)[0].clone();
        let to = path.last().unwrap().clone();
        let order = |points| Order::ShiftPrisoners {
            path: path.clone(),
            points,
        };
        let e = state.apply(&data, Side::Cw, order(41)).unwrap_err();
        assert_eq!(e.case, "28.14");
        state.apply(&data, Side::Cw, order(15)).unwrap();
        state.apply(&data, Side::Cw, Order::Pass).unwrap();
        assert_eq!((held(&state, &at), held(&state, &to)), (40, 15));
        assert!(state.pending.is_none());
    }

    #[test]
    fn without_the_module_nothing_is_asked() {
        let data = data();
        let (mut state, at) = board(&data);
        state.modules.prisoner_rules = false;
        take(&mut state, &data, &at, 55);
        assert!(state.pending.is_none());
    }

    /// The Commonwealth's escapees in `at` as its phase H opens.
    fn walking(data: &Data, at: &HexId, friend: Option<&HexId>, points: u32) -> GameState {
        let mut state = moving(data, 3, Side::Cw);
        state.modules = Modules::ALL;
        state.clock.phase = Phase::TruckConvoy;
        state.clock.segment = None;
        let mut unit = state.pieces[&crate::movement::test_support::pid("unit:cw:1-krrc")].clone();
        state.pieces.clear();
        if let Some(h) = friend {
            unit.location = Location::Hex(h.clone());
            state.pieces.insert(unit.id.clone(), unit);
        }
        state
            .escapees
            .entry(Side::Cw)
            .or_default()
            .insert(at.clone(), points);
        state
    }

    fn escapees(state: &GameState) -> Vec<(HexId, u32)> {
        state
            .escapees
            .get(&Side::Cw)
            .map(|m| m.iter().map(|(h, n)| (h.clone(), *n)).collect())
            .unwrap_or_default()
    }

    #[test]
    fn escapees_walk_to_a_friendly_unit_and_rejoin_28_24() {
        let data = data();
        let (at, friend) = (hex("C3511"), hex("C3521"));
        let mut state = walking(&data, &at, Some(&friend), 20);
        let apart = |a: &HexId| data.map.distance(a, &friend, 100).unwrap();
        state.walk_escapees(&data, Side::Cw, &mut Vec::new());
        let now = escapees(&state);
        assert_eq!(now.len(), 1);
        assert!(apart(&now[0].0) < apart(&at), "{now:?}");
        for _ in 0..10 {
            state.walk_escapees(&data, Side::Cw, &mut Vec::new());
        }
        assert!(escapees(&state).is_empty());
        assert_eq!(state.escaped[&Side::Cw], 20);
    }

    #[test]
    fn escapees_without_water_lose_a_tenth_rounded_up_28_24() {
        let data = data();
        let at = hex("C3511");
        let mut state = walking(&data, &at, None, 21);
        state.modules.abstract_supply = false;
        state.modules.logistics_game = true;
        state.walk_escapees(&data, Side::Cw, &mut Vec::new());
        let now = escapees(&state);
        let (end, left) = now.first().expect("still walking").clone();
        assert!(!state.has_water_to_hand(&data, Side::Cw, &end), "desert");
        assert_eq!(left, 18);
    }
}
