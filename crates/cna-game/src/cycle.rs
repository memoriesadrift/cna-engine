//! The movement-combat cycle of phase G (SPI 8.2x, 9.14, 18.1x): the
//! phasing player ends a movement segment with `EndSegment`, which
//! enforces the stacking ceiling (9.14), walks the clock through the
//! segments this slice does not model to reserve release, and from there
//! `EndSegment` opens the next cycle while `Pass` ends the phase.

use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::characteristics::Equivalent;
use cna_data::map::HexId;
use cna_data::oa::UnitId;
use cna_data::scenario::Side;
use std::collections::BTreeSet;

/// SP of a formation stacked with its HQ (9.4): a division, or a
/// brigade equivalent.
const DIVISION_SP: u32 = 5;
const BRIGADE_SP: u32 = 2;

impl GameState {
    /// The unit this piece is attached to, as a piece, if that piece is
    /// on `hex`.
    fn parent_on<'a>(&'a self, piece: &Piece, hex: &HexId) -> Option<&'a Piece> {
        let parent = piece.attached_to.as_ref()?;
        let p = self.pieces.get(&PieceId::from(parent))?;
        (p.hex() == Some(hex)).then_some(p)
    }

    /// The topmost HQ on `hex` that `piece` is attached under, if any.
    fn top_parent<'a>(&'a self, piece: &'a Piece, hex: &HexId) -> Option<&'a Piece> {
        let mut top = None;
        let mut cur = piece;
        while let Some(parent) = self.parent_on(cur, hex) {
            top = Some(parent);
            cur = parent;
        }
        top
    }

    /// The formation `piece` counts as part of on `hex` (9.2x, 15.55):
    /// the topmost HQ there it is attached under, or itself if it is an
    /// HQ with something attached there.
    pub(crate) fn top_formation<'a>(&'a self, piece: &'a Piece, hex: &HexId) -> Option<&'a Piece> {
        self.top_parent(piece, hex).or_else(|| {
            let unit = piece.id.unit()?;
            (piece.kind == PieceKind::Hq
                && self
                    .pieces
                    .values()
                    .any(|q| q.attached_to.as_ref() == Some(&unit) && q.hex() == Some(hex)))
            .then_some(piece)
        })
    }

    /// Whether any HQ is under this unit (a division has brigades or
    /// regiments under it; a brigade has only battalions, 9.21–9.24).
    pub(crate) fn has_sub_formation(&self, unit: &UnitId) -> bool {
        let mut heads = vec![unit.clone()];
        while let Some(head) = heads.pop() {
            for q in self.pieces.values() {
                if q.parent.as_ref() == Some(&head) {
                    if q.kind == PieceKind::Hq {
                        return true;
                    }
                    if let Some(u) = q.id.unit() {
                        heads.push(u);
                    }
                }
            }
        }
        false
    }

    /// A unit that takes no stacking space here (9.16): a garrison unit
    /// in the hex it garrisons, an anti-air unit in a major city, or with
    /// `land_gaps` on an unmotorised "0+" CPA unit.
    fn stacks_free(&self, data: &Data, piece: &Piece, hex: &HexId) -> bool {
        // Raiders have no stacking points (27.12).
        if piece.kind == PieceKind::Raider {
            return true;
        }
        if piece.garrison_of.as_ref() == Some(hex) {
            return true;
        }
        // 9.16c: a "0+" CPA unit not carried by motorisation points.
        if self.modules.land_gaps
            && crate::organisation::carriable(piece) == Some(cna_rules::supply::Carrying::Gun)
            && crate::organisation::riding(piece).is_none()
            && !self.carries_men(&piece.id)
        {
            return true;
        }
        let major_city = data
            .map
            .hex(hex)
            .is_some_and(|h| h.terrain == cna_data::map::Terrain::MajorCity);
        major_city
            && piece
                .nation
                .zip(piece.id_code.as_deref())
                .and_then(|(n, code)| data.chars.row(n, code))
                .is_some_and(|r| r.unit_type.contains("Anti-air"))
    }

    /// Stacking points in a hex (9.1x): a unit attached to an HQ in the
    /// hex counts as part of that HQ's formation, a division 5 SP and a
    /// brigade equivalent 2 (9.13, 9.21, 9.4); an HQ alone is 0 (9.25);
    /// anything else its equivalent's value, or nothing by 9.16. A shell
    /// formation counts one level smaller (9.28).
    pub(crate) fn stacked(&self, data: &Data, hex: &HexId) -> u32 {
        let in_hex: Vec<&Piece> = self
            .pieces
            .values()
            .filter(|p| p.hex() == Some(hex) && !self.stacks_free(data, p, hex))
            .collect();
        let mut formations: BTreeSet<PieceId> = BTreeSet::new();
        let mut sp = 0;
        let free = self.free_at_facilities(data, hex, &in_hex);
        for p in in_hex.iter().filter(|p| !free.contains(&p.id)) {
            match self.top_parent(p, hex) {
                Some(hq) => {
                    formations.insert(hq.id.clone());
                }
                None if p.kind == PieceKind::Hq => {}
                None => sp += cna_rules::stacking::points(&data.stacking, p.equivalent),
            }
        }
        for hq in formations {
            let unit = self.pieces[&hq]
                .id
                .unit()
                .expect("an HQ comes from a sheet");
            // A shell stacks one level smaller (9.28).
            let shell = self.is_shell(data, &hq);
            sp += match (self.has_sub_formation(&unit), shell) {
                (true, false) => DIVISION_SP,
                (true, true) | (false, false) => BRIGADE_SP,
                (false, true) => {
                    cna_rules::stacking::points(&data.stacking, Some(Equivalent::Battalion))
                }
            };
        }
        sp
    }

    /// Whether a hex outside a major city holds more than five companies
    /// or batteries of no stacking value that are under no parent (9.25).
    fn over_small_units(&self, data: &Data, hex: &HexId) -> Option<Illegal> {
        if !self.modules.small_units
            || data
                .map
                .hex(hex)
                .is_some_and(|h| h.terrain == cna_data::map::Terrain::MajorCity)
        {
            return None;
        }
        let n = self
            .pieces
            .values()
            .filter(|p| {
                p.hex() == Some(hex)
                    && p.kind == PieceKind::Combat
                    && p.parent.is_none()
                    && p.attached_to.is_none()
                    && p.equivalent.is_some()
                    && cna_rules::stacking::points(&data.stacking, p.equivalent) == 0
            })
            .count();
        (n > 5).then(|| {
            Illegal::new(
                "9.25",
                format!("{hex} holds {n} independent companies and batteries, over five"),
            )
        })
    }

    /// Whether a hex is over its terrain's ceiling (9.14), or over a
    /// set-up overfill's allowance where that is higher (R-189). With §32 on, no
    /// road or track stacking limit applies (32.9), and the engine has
    /// none to switch off: the ceiling binds only where a move ends.
    pub fn over_ceiling_at(&self, data: &Data, hex: &HexId) -> Option<Illegal> {
        let terrain = data.map.hex(hex).expect("pieces stand on hexes").terrain;
        let ceiling = data.terrain.ceiling(terrain.name()).unwrap_or(0);
        if let Some(over) = self.over_small_units(data, hex) {
            return Some(over);
        }
        let sp = self.stacked(data, hex);
        // A hex the set-up overfilled holds up to its allowance (R-189).
        let allowed = self.stack_allowance.get(hex).copied().unwrap_or(0);
        (sp > ceiling.max(allowed)).then(|| {
            Illegal::new(
                "9.14",
                format!(
                    "{hex} holds {sp} SP, over the {} ceiling of {ceiling}",
                    terrain.name()
                ),
            )
        })
    }

    /// The first hex, in id order, that a piece moved this segment now
    /// stands in and that is over its ceiling (9.14). The ceiling never
    /// applies mid-move (9.31), so hexes only passed through are not
    /// looked at. A hex the set-up overfilled holds up to its allowance
    /// with `setup_stacking` on (R-189); past that, or with it off, a hex
    /// over its ceiling binds only once the pieces moved into it raise
    /// its stacking points, so Rommel, an HQ alone or a raider stopping
    /// there is no violation.
    pub(crate) fn over_ceiling(&self, data: &Data) -> Option<Illegal> {
        let mut ends: std::collections::BTreeMap<&HexId, Vec<&PieceId>> = Default::default();
        for id in &self.moved {
            if let Some(hex) = self.pieces.get(id).and_then(Piece::hex) {
                ends.entry(hex).or_default().push(id);
            }
        }
        // Nor may a gun that got into its trucks there stay (9.16c).
        let phasing = self.phasing();
        for id in self.logistics.boarded.keys() {
            if let Some(p) = self.pieces.get(id).filter(|p| Some(p.side) == phasing)
                && let Some(hex) = p.hex()
            {
                ends.entry(hex).or_default().push(id);
            }
        }
        ends.into_iter().find_map(|(hex, movers)| {
            let over = self.over_ceiling_at(data, hex)?;
            let mut without = self.clone();
            for id in movers {
                if self.moved.contains(id) {
                    without.pieces.get_mut(id).unwrap().location = Location::Eliminated;
                } else {
                    without.logistics.riding.remove(id);
                }
            }
            (self.stacked(data, hex) > without.stacked(data, hex)).then_some(over)
        })
    }

    /// As play starts, with `setup_stacking` on: each hex the set-up
    /// left over its ceiling may hold what it holds now (R-189).
    pub(crate) fn allow_set_up_overfills(&mut self, data: &Data) {
        if !self.modules.setup_stacking {
            return;
        }
        let hexes: BTreeSet<HexId> = self
            .pieces
            .values()
            .filter_map(Piece::hex)
            .cloned()
            .collect();
        for hex in hexes {
            if self.over_ceiling_at(data, &hex).is_some() {
                let sp = self.stacked(data, &hex);
                self.stack_allowance.insert(hex, sp);
            }
        }
    }

    /// As a movement segment opens and closes, each allowance falls to what its
    /// hex holds, and goes once the hex is within its ceiling: a stack
    /// over the ceiling never regains what it lost (R-189).
    pub(crate) fn lower_allowances(&mut self, data: &Data) {
        let allowances = std::mem::take(&mut self.stack_allowance);
        for (hex, allowed) in allowances {
            let terrain = data.map.hex(&hex).expect("pieces stand on hexes").terrain;
            let ceiling = data.terrain.ceiling(terrain.name()).unwrap_or(0);
            let sp = self.stacked(data, &hex);
            if sp > ceiling {
                self.stack_allowance.insert(hex, sp.min(allowed));
            }
        }
    }

    /// With `setup_stacking` on, a group the scenario sets up in a place
    /// of several hexes (Cairo's five) is divided among them within the
    /// ceiling (59.2, R-189), where the scenario's data puts it all in the
    /// place's first hex. Each formation (an HQ with what is attached to
    /// it there) and each other piece moves whole, in id order, to the
    /// first of the place's hexes it fits, the first hex first; one that
    /// fits nowhere stays in the first hex.
    pub(crate) fn spread_places(&mut self, data: &Data) {
        if !self.modules.setup_stacking {
            return;
        }
        for place in data.map.places() {
            if place.hexes.len() < 2 || self.over_ceiling_at(data, &place.hex).is_none() {
                continue;
            }
            let mut bodies: std::collections::BTreeMap<PieceId, Vec<PieceId>> = Default::default();
            for p in self.pieces.values().filter(|p| p.hex() == Some(&place.hex)) {
                let head = self.top_parent(p, &place.hex).unwrap_or(p);
                bodies
                    .entry(head.id.clone())
                    .or_default()
                    .push(p.id.clone());
            }
            for ids in bodies.values() {
                for id in ids {
                    self.pieces.get_mut(id).expect("in the hex").location = Location::Eliminated;
                }
            }
            let order: Vec<&HexId> = std::iter::once(&place.hex)
                .chain(place.hexes.iter().filter(|h| **h != place.hex))
                .collect();
            for ids in bodies.values() {
                let fits = order.iter().find(|hex| {
                    for id in ids {
                        self.pieces.get_mut(id).expect("in the hex").location =
                            Location::Hex((**hex).clone());
                    }
                    self.over_ceiling_at(data, hex).is_none()
                });
                let to = fits.copied().unwrap_or(&place.hex).clone();
                for id in ids {
                    self.pieces.get_mut(id).expect("in the hex").location =
                        Location::Hex(to.clone());
                }
            }
        }
    }

    /// Every hex over its ceiling, for tests.
    #[cfg(test)]
    pub(crate) fn overfilled(&self, data: &Data) -> Vec<HexId> {
        let hexes: BTreeSet<&HexId> = self.pieces.values().filter_map(Piece::hex).collect();
        hexes
            .into_iter()
            .filter(|h| self.over_ceiling_at(data, h).is_some())
            .cloned()
            .collect()
    }

    /// Whether an enemy combat unit of `side` stands within two hexes of
    /// `hex` (8.2x).
    fn enemy_combat_within_two(&self, data: &Data, hex: &HexId, side: Side) -> bool {
        let near = data.map.within(hex, 2);
        self.pieces.values().any(|p| {
            p.side != side && self.is_combatant(p) && p.hex().is_some_and(|h| near.contains(h))
        })
    }

    /// What ending a movement segment requires and records: the ceiling
    /// (9.14), and who may move in a later segment (8.2x).
    fn close_movement_segment(&mut self, data: &Data) -> Result<(), Illegal> {
        if let Some(e) = self.over_ceiling(data) {
            return Err(e);
        }
        self.lower_allowances(data);
        let phasing = self.phasing();
        self.continuing = self
            .pieces
            .values()
            .filter(|p| Some(p.side) == phasing)
            .filter(|p| {
                p.hex()
                    .is_some_and(|h| self.enemy_combat_within_two(data, h, p.side))
            })
            .map(|p| p.id.clone())
            .collect();
        self.cycle += 1;
        self.moved.clear();
        self.escorts.clear();
        Ok(())
    }

    /// Whether a piece may move in this movement segment under the
    /// two-hex rule (8.2x): always in the first segment of the phase,
    /// later only if it ended the last one within two hexes of an enemy
    /// combat unit.
    pub(crate) fn may_continue(&self, id: &PieceId) -> bool {
        self.cycle == 0 || self.continuing.contains(id)
    }

    /// `Order::EndSegment` in phase G.
    pub(crate) fn end_segment(&mut self, data: &Data) -> Result<Vec<Event>, Illegal> {
        let mut events = Vec::new();
        match (self.clock.phase, self.clock.segment) {
            (Phase::MovementCombat, Some(Segment::Movement)) => {
                self.close_movement_segment(data)?;
                self.open_combat(data, &mut events);
            }
            (Phase::MovementCombat, Some(Segment::CloseAssault)) => {
                return self.end_close_assault_step(data);
            }
            (Phase::MovementCombat, Some(Segment::ReserveRelease)) => {
                self.close_release_segment(&mut events);
                self.clock.segment = Some(Segment::Movement);
                events.push(Event::PhaseStarted { clock: self.clock });
                self.open_movement_segment(data, &mut events);
            }
            _ => {
                return Err(Illegal::new(
                    "5.2",
                    format!("no segment to end at {}", self.clock),
                ));
            }
        }
        Ok(events)
    }

    /// What `Pass` must settle before phase G ends: from a movement
    /// segment the same as ending it; from a release segment the flip
    /// to Reserve II (18.2x).
    pub(crate) fn before_leaving_g(
        &mut self,
        data: &Data,
        events: &mut Vec<Event>,
    ) -> Result<(), Illegal> {
        match (self.clock.phase, self.clock.segment) {
            (Phase::MovementCombat, Some(Segment::Movement)) => {
                if let Some(e) = self.over_ceiling(data) {
                    return Err(e);
                }
                if self.sides_adjacent(data) {
                    return Err(Illegal::new(
                        "11.0",
                        "units stand next to the enemy: the combat segment follows (EndSegment)",
                    ));
                }
                self.close_movement_segment(data)?;
            }
            (Phase::MovementCombat, Some(Segment::ReserveRelease)) => {
                self.close_release_segment(events);
            }
            (Phase::MovementCombat, Some(s)) if s != Segment::CloseAssault => {
                return Err(Illegal::new(
                    "11.0",
                    format!("the combat segment is under way at {}", self.clock),
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movement::test_support::{hex, moving, mv, pid};
    use crate::order::Order;
    use crate::piece::Location;
    use cna_data::scenario::Side;

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    #[test]
    fn six_independent_companies_may_not_share_a_hex_9_25() {
        let data = graziani();
        let mut state = GameState::with_modules(&data, 1, crate::state::Modules::ALL).unwrap();
        let model = state
            .pieces
            .values()
            .find(|p| p.kind == crate::piece::PieceKind::Combat)
            .unwrap()
            .clone();
        let at = hex("B1010");
        state.pieces.clear();
        for i in 0..6 {
            let mut p = model.clone();
            p.id = crate::piece::PieceId::from(format!("company-{i}"));
            p.equivalent = Some(cna_data::characteristics::Equivalent::Company);
            p.parent = None;
            p.attached_to = None;
            p.location = Location::Hex(at.clone());
            if i < 5 {
                state.pieces.insert(p.id.clone(), p);
                continue;
            }
            assert!(state.over_ceiling_at(&data, &at).is_none());
            state.pieces.insert(p.id.clone(), p);
        }
        assert_eq!(state.over_ceiling_at(&data, &at).unwrap().case, "9.25");
        state.modules.small_units = false;
        assert!(state.over_ceiling_at(&data, &at).is_none());
    }

    fn snapshot(state: &GameState) -> String {
        serde_json::to_string(state).unwrap()
    }

    #[test]
    fn a_division_with_its_hq_is_five_sp_and_an_hq_alone_is_nothing() {
        let data = graziani();
        let state = moving(&data, 3, Side::Axis);
        // Gruppo Maletti at C3617: a division HQ, three regiment HQs, eight
        // battalions, two artillery battalions: 5 SP as a formation.
        assert_eq!(state.stacked(&data, &hex("C3617")), 5);
        // The 1st CCNN at C4218 with its attached tank battalion: 5.
        assert_eq!(state.stacked(&data, &hex("C4218")), 5);
        // The 16th Infantry Brigade at E1829: 2.
        assert_eq!(state.stacked(&data, &hex("E1829")), 2);
        // Four independent battalions at C3922: 4.
        assert_eq!(state.stacked(&data, &hex("C3922")), 4);
        // Bardia (major city, ceiling 8): the Trivioli regiment, one of
        // its chart row's five tank battalions attached, is a shell and
        // stacks as a battalion (9.28, R-141): 1; its garrison sheet and
        // the AA group take no space there (9.16).
        assert_eq!(state.stacked(&data, &hex("C4321")), 1);
        // The Fort Maddalena garrison battalion is from the minor-garrison
        // sheet, which names no hex: 1 SP like any battalion.
        assert_eq!(state.stacked(&data, &hex("C3019")), 1);
        // The set-up overfills Cairo (the 6th Australian Division and four
        // battalions, 9 in a major city's 8) and nothing else; that binds
        // only once a piece ends a move there (9.31).
        assert_eq!(state.overfilled(&data), [hex("E1730")]);
        assert_eq!(state.stacked(&data, &hex("E1730")), 9);
    }

    #[test]
    fn a_hex_over_the_ceiling_blocks_the_end_of_the_segment() {
        let data = graziani();
        let mut state = moving(&data, 3, Side::Cw);
        // The four battalions at C3922 (4 SP) join 1 RNF and 3 RHA at
        // C3721 (2 SP): 6, the clear ceiling. Mid-move nothing is checked.
        let stack = [
            "unit:cw:3-cldgds",
            "unit:cw:1-krrc",
            "unit:cw:4-rha",
            "unit:cw:7-med",
        ];
        state
            .apply(&data, Side::Cw, mv(&stack, &["C3821", "C3721"]))
            .unwrap();
        assert_eq!(state.stacked(&data, &hex("C3721")), 6);
        // 1 RTR (1 SP) from C3520 by track: 7.
        state
            .apply(&data, Side::Cw, mv(&["unit:cw:1-rtr"], &["C3620", "C3721"]))
            .unwrap();
        assert_eq!(state.stacked(&data, &hex("C3721")), 7);
        let before = snapshot(&state);
        let err = state.apply(&data, Side::Cw, Order::EndSegment).unwrap_err();
        assert_eq!(err.case, "9.14");
        assert!(err.reason.contains("C3721"), "{}", err.reason);
        let err = state.apply(&data, Side::Cw, Order::Pass).unwrap_err();
        assert_eq!(err.case, "9.14");
        assert_eq!(snapshot(&state), before);
        // Back out and the segment can end.
        state
            .apply(&data, Side::Cw, mv(&["unit:cw:1-rtr"], &["C3620"]))
            .unwrap();
        crate::state::test_support::through_combat(&data, &mut state);
    }

    #[test]
    fn the_ceiling_binds_only_where_a_move_ends() {
        let data = graziani();
        let mut state = moving(&data, 3, Side::Cw);
        // Cairo (E1730) starts over its ceiling. 1 KRRC passes through it
        // from E1629 to E1731: never a violation (9.31).
        let krrc = pid("unit:cw:1-krrc");
        state.put(&krrc, Location::Hex(hex("E1629")));
        state
            .apply(
                &data,
                Side::Cw,
                mv(&["unit:cw:1-krrc"], &["E1730", "E1731"]),
            )
            .unwrap();
        assert_eq!(state.stacked(&data, &hex("E1730")), 9);
        state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
    }

    #[test]
    fn a_stop_that_adds_no_stacking_points_to_an_overfilled_hex_is_no_violation() {
        // Desert Fox's set-up overfills Axis hexes; Rommel stacks free
        // (R-135), so his stop adds nothing and the segment ends, where a
        // battalion's stop binds the ceiling (9.31).
        let data = Data::load("desert-fox-campaign").unwrap();
        let mut state = moving(&data, 3, Side::Axis);
        let full = state
            .overfilled(&data)
            .into_iter()
            .find(|h| {
                state
                    .pieces
                    .values()
                    .any(|p| p.side == Side::Axis && p.hex() == Some(h))
            })
            .expect("an overfilled Axis hex");
        let next = data
            .map
            .neighbours(&full)
            .into_iter()
            .find(|h| {
                !state.pieces.values().any(|p| p.hex() == Some(h))
                    && data
                        .map
                        .hex(h)
                        .is_some_and(|x| x.terrain != cna_data::map::Terrain::Sea)
            })
            .expect("an empty neighbour");
        let rommel = pid("unit:de:rommel");
        state.put(&rommel, Location::Hex(next.clone()));
        let mut with_rommel = state.clone();
        with_rommel
            .apply(&data, Side::Axis, mv(&["unit:de:rommel"], &[full.as_str()]))
            .unwrap();
        assert!(with_rommel.over_ceiling_at(&data, &full).is_some());
        with_rommel
            .apply(&data, Side::Axis, Order::EndSegment)
            .unwrap();

        // An HQ arriving with nothing attached to it there stacks as
        // nothing (9.25): the same.
        let hq = state
            .pieces
            .values()
            .find(|p| {
                p.side == Side::Axis
                    && p.kind == crate::piece::PieceKind::Hq
                    && p.attached_to.is_none()
                    && p.hex().is_some_and(|h| h != &full)
                    && !state.pieces.values().any(|q| {
                        q.hex() == Some(&full)
                            && q.attached_to.is_some()
                            && q.attached_to == p.id.unit()
                    })
            })
            .expect("a lone Axis HQ")
            .id
            .clone();
        let mut with_hq = state.clone();
        with_hq.put(&hq, Location::Hex(next.clone()));
        with_hq
            .apply(&data, Side::Axis, mv(&[hq.as_str()], &[full.as_str()]))
            .unwrap();
        assert_eq!(with_hq.stacked(&data, &full), state.stacked(&data, &full));
        with_hq.apply(&data, Side::Axis, Order::EndSegment).unwrap();

        let battalion = state
            .pieces
            .values()
            .find(|p| {
                p.side == Side::Axis
                    && p.kind == crate::piece::PieceKind::Combat
                    && p.attached_to.is_none()
                    && p.equivalent
                        .is_some_and(|e| cna_rules::stacking::points(&data.stacking, Some(e)) > 0)
                    && p.hex().is_some_and(|h| h != &full)
            })
            .unwrap()
            .id
            .clone();
        state.put(&battalion, Location::Hex(next));
        state
            .apply(
                &data,
                Side::Axis,
                mv(&[battalion.as_str()], &[full.as_str()]),
            )
            .unwrap();
        let err = state
            .apply(&data, Side::Axis, Order::EndSegment)
            .unwrap_err();
        assert_eq!(err.case, "9.14");
    }

    #[test]
    fn a_stop_over_the_ceiling_is_cleared_by_moving_on() {
        let data = graziani();
        let mut state = moving(&data, 3, Side::Cw);
        let krrc = pid("unit:cw:1-krrc");
        state.put(&krrc, Location::Hex(hex("E1629")));
        state
            .apply(&data, Side::Cw, mv(&["unit:cw:1-krrc"], &["E1730"]))
            .unwrap();
        let err = state.apply(&data, Side::Cw, Order::EndSegment).unwrap_err();
        assert_eq!(err.case, "9.14");
        assert!(err.reason.contains("E1730"), "{}", err.reason);
        state
            .apply(&data, Side::Cw, mv(&["unit:cw:1-krrc"], &["E1731"]))
            .unwrap();
        state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
    }

    #[test]
    fn end_segment_walks_to_reserve_release_and_opens_the_next_cycle() {
        let data = graziani();
        let mut state = moving(&data, 3, Side::Cw);
        assert_eq!(state.cycle, 0);
        // 11 Hussars at C3020 stand next to the Fort Maddalena garrison
        // battalion: the combat segment opens. Neither is a gun unit, so
        // step 1 is passed; the garrison has barrage points, so step 2
        // waits on both players, the phasing player first; then retreat
        // before assault waits on the Axis.
        let events = state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
        let skipped: Vec<Segment> = events
            .iter()
            .filter_map(|e| match e {
                Event::PhaseSkipped { clock } => clock.segment,
                _ => None,
            })
            .collect();
        assert_eq!(
            skipped,
            [Segment::Breakdown, Segment::PositionDetermination]
        );
        assert_eq!(state.clock.segment, Some(Segment::Barrage));
        assert_eq!(state.to_act(), Some(Side::Cw));
        state
            .apply(&data, Side::Cw, Order::Barrage { fires: vec![] })
            .unwrap();
        state
            .apply(&data, Side::Axis, Order::Barrage { fires: vec![] })
            .unwrap();
        assert_eq!(state.clock.segment, Some(Segment::RetreatBeforeAssault));
        assert_eq!(
            state.pending,
            Some(crate::state::Pending::RetreatBeforeAssault { side: Side::Axis })
        );
        assert_eq!(state.cycle, 1);
        assert_eq!(state.to_act(), Some(Side::Axis));
        // No moving in a combat step.
        let err = state
            .apply(&data, Side::Cw, mv(&["unit:cw:1-krrc"], &["C3923"]))
            .unwrap_err();
        assert_eq!(err.case, "5.2");
        state.apply(&data, Side::Axis, Order::Pass).unwrap();
        // Force assignment: the phasing player first, then the Axis; with
        // nothing assigned anti-armour and close assault are passed.
        assert_eq!(state.to_act(), Some(Side::Cw));
        state
            .apply(
                &data,
                Side::Cw,
                Order::AssignForces {
                    assignments: vec![],
                },
            )
            .unwrap();
        let events = state
            .apply(
                &data,
                Side::Axis,
                Order::AssignForces {
                    assignments: vec![],
                },
            )
            .unwrap();
        let skipped: Vec<Segment> = events
            .iter()
            .filter_map(|e| match e {
                Event::PhaseSkipped { clock } => clock.segment,
                _ => None,
            })
            .collect();
        assert_eq!(skipped, [Segment::AntiArmour, Segment::CloseAssault]);
        assert_eq!(state.clock.segment, Some(Segment::ReserveRelease));
        assert_eq!(state.to_act(), Some(Side::Cw));
        let err = state
            .apply(&data, Side::Cw, mv(&["unit:cw:1-krrc"], &["C3923"]))
            .unwrap_err();
        assert_eq!(err.case, "8.1x");
        // Another cycle.
        let events = state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
        assert_eq!(events, [Event::PhaseStarted { clock: state.clock }]);
        assert_eq!(state.clock.segment, Some(Segment::Movement));
        assert_eq!(state.clock.half, Some(crate::clock::Half::A));
        assert_eq!(state.cycle, 1);
        // Pass from a movement segment is refused while units stand next
        // to the enemy: the combat segment is the enemy's too. From
        // reserve release it ends the phase; Player B's F follows.
        let err = state.apply(&data, Side::Cw, Order::Pass).unwrap_err();
        assert_eq!(err.case, "11.0");
        crate::state::test_support::through_combat(&data, &mut state);
        state.apply(&data, Side::Cw, Order::Pass).unwrap();
        assert_eq!(state.clock.phase, Phase::ReserveDesignation);
        assert_eq!(state.clock.half, Some(crate::clock::Half::B));
        assert_eq!(state.cycle, 0);
        // EndSegment outside G is nothing.
        let err = state
            .apply(&data, Side::Axis, Order::EndSegment)
            .unwrap_err();
        assert_eq!(err.case, "5.2");
        let _ = pid;
    }

    /// Movement, every combat step with something in it, reserve
    /// release, and the next movement segment with the slate clean.
    #[test]
    fn a_full_g_cycle_with_a_fight() {
        use crate::combat::segment::test_support::at_sollum;
        use crate::order::{Allocation, Assignment, Fire};
        use cna_data::cp::Cp;
        let data = Data::load("grazianis-offensive").unwrap();
        let mut state = at_sollum(&data);
        assert_eq!(state.cycle, 1);
        let rha = pid("unit:cw:4-rha");
        let krrc = pid("unit:cw:1-krrc");
        let c4020 = hex("C4020");
        let orders = [
            (
                Side::Cw,
                Order::GunPositions {
                    forward: vec![rha.clone()],
                },
            ),
            (Side::Axis, Order::GunPositions { forward: vec![] }),
            (
                Side::Cw,
                Order::Barrage {
                    fires: vec![Fire {
                        piece: rha.clone(),
                        points: 6,
                        target: pid("unit:it:viii-libyan-bn"),
                    }],
                },
            ),
            (Side::Axis, Order::Barrage { fires: vec![] }),
            (Side::Axis, Order::Pass),
            (
                Side::Cw,
                Order::AssignForces {
                    assignments: vec![Assignment {
                        piece: krrc.clone(),
                        anti_armour: vec![],
                        close_assault: vec![Allocation {
                            target: Some(c4020.clone()),
                            points: 6,
                        }],
                    }],
                },
            ),
            (
                Side::Axis,
                Order::AssignForces {
                    assignments: vec![],
                },
            ),
            (
                Side::Cw,
                Order::Assault {
                    target: c4020.clone(),
                },
            ),
        ];
        let mut all = Vec::new();
        for (side, order) in orders {
            all.extend(state.apply(&data, side, order).unwrap());
        }
        assert!(all.iter().any(|e| matches!(e, Event::Barrage { .. })));
        assert!(all.iter().any(|e| matches!(e, Event::Assault { .. })));
        assert!(state.combat.assaults.contains_key(&c4020));
        assert_eq!(state.combat.barraged[&c4020], 5);
        if matches!(
            state.pending,
            Some(crate::state::Pending::ForcedRetreat { .. })
        ) {
            state.apply(&data, Side::Axis, Order::Pass).unwrap();
        }
        // The step ends; reserve release; the next movement segment.
        state.apply(&data, Side::Cw, Order::Pass).unwrap();
        assert_eq!(state.clock.segment, Some(Segment::ReserveRelease));
        assert_eq!(state.combat, crate::combat::CombatSegment::default());
        let events = state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
        assert_eq!(state.clock.segment, Some(Segment::Movement));
        assert_eq!(state.cycle, 1);
        // Both sides paid for the fight; the CP stand into the next cycle.
        assert_eq!(state.pieces[&krrc].cp_spent, Cp::whole(5));
        assert!(state.pieces[&pid("unit:it:ix-libyan-bn")].cp_spent >= Cp::whole(1));
        // The Axis is asked about its ZOC again as the segment opens.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::PhaseStarted { .. }))
        );
        assert!(matches!(
            state.pending,
            Some(crate::state::Pending::DeclareZoc {
                side: Side::Axis,
                ..
            })
        ));
    }

    /// Hexes holding more stacking points than their terrain allows,
    /// allowances aside.
    fn raw_overfilled(state: &GameState, data: &Data) -> BTreeSet<HexId> {
        let hexes: BTreeSet<&HexId> = state.pieces.values().filter_map(Piece::hex).collect();
        hexes
            .into_iter()
            .filter(|h| {
                let terrain = data.map.hex(h).unwrap().terrain;
                state.stacked(data, h) > data.terrain.ceiling(terrain.name()).unwrap_or(0)
            })
            .cloned()
            .collect()
    }

    #[test]
    fn set_up_overfills_only_a_hex_the_scenario_names_alone_r189() {
        let dir = cna_data::repo_root().join("vendor/cna/data/scenarios");
        let mut slugs: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let name = e.unwrap().file_name().into_string().unwrap();
                name.strip_suffix(".json").unwrap().to_owned()
            })
            .collect();
        slugs.sort();
        for slug in slugs {
            let data = Data::load(&slug).unwrap();
            let mut state = GameState::with_modules(&data, 1, crate::state::Modules::ALL).unwrap();
            crate::state::test_support::auto_place(&data, &mut state);
            // Whatever is still over its ceiling is the set-up's own doing
            // and carries an allowance of what it holds.
            let over = raw_overfilled(&state, &data);
            let allowed: BTreeSet<HexId> = state.stack_allowance.keys().cloned().collect();
            assert_eq!(over, allowed, "{slug}");
            for (h, sp) in &state.stack_allowance {
                assert_eq!(*sp, state.stacked(&data, h), "{slug} {h}");
            }
            match slug.as_str() {
                // Crusader puts seven Italian artillery units in El Adem,
                // one clear hex of 6 SP: forced, so allowed (59.65 read
                // across).
                "operation-crusader" => {
                    assert_eq!(state.stack_allowance.get(&hex("C4507")), Some(&7));
                }
                // Graziani's Cairo group fills the first Cairo hex and
                // spills into the next (59.2).
                "grazianis-offensive" => {
                    assert!(state.stacked(&data, &hex("E1730")) <= 8);
                    assert!(state.stacked(&data, &hex("E1829")) > 0);
                }
                _ => {}
            }
        }
    }

    /// Desert Fox set up as before R-189 (A1716 7 SP of 6, Cairo's E1730
    /// 10 of 8), then under it.
    fn overfilled_desert_fox() -> (Data, GameState) {
        let data = Data::load("desert-fox-campaign").unwrap();
        let mut state = moving(&data, 3, Side::Axis);
        state.modules.setup_stacking = true;
        state.allow_set_up_overfills(&data);
        assert_eq!(state.stack_allowance.get(&hex("A1716")), Some(&7));
        assert_eq!(state.stack_allowance.get(&hex("E1730")), Some(&10));
        (data, state)
    }

    fn one_sp_unit(state: &GameState, data: &Data, at: &HexId) -> PieceId {
        let in_hex: Vec<&Piece> = state
            .pieces
            .values()
            .filter(|p| p.hex() == Some(at))
            .collect();
        let before = state.stacked(data, at);
        in_hex
            .iter()
            .find(|p| {
                p.kind == PieceKind::Combat && {
                    let mut t = state.clone();
                    t.pieces.get_mut(&p.id).unwrap().location = Location::Eliminated;
                    t.stacked(data, at) + 1 == before
                }
            })
            .expect("a 1 SP unit")
            .id
            .clone()
    }

    #[test]
    fn an_overfilled_hex_never_regains_what_it_loses_r189() {
        let (data, mut state) = overfilled_desert_fox();
        let cairo = hex("E1730");
        assert!(state.over_ceiling_at(&data, &cairo).is_none());
        // One unit leaves: 9 SP, still over 8, and 9 is all it may hold.
        let gone = one_sp_unit(&state, &data, &cairo);
        state.pieces.get_mut(&gone).unwrap().location = Location::Eliminated;
        state.lower_allowances(&data);
        assert_eq!(state.stack_allowance.get(&cairo), Some(&9));
        state.pieces.get_mut(&gone).unwrap().location = Location::Hex(cairo.clone());
        assert!(state.over_ceiling_at(&data, &cairo).is_some());

        // A1716 falls to its ceiling: the allowance goes for good.
        let a1716 = hex("A1716");
        let gone = one_sp_unit(&state, &data, &a1716);
        state.pieces.get_mut(&gone).unwrap().location = Location::Eliminated;
        state.lower_allowances(&data);
        assert!(!state.stack_allowance.contains_key(&a1716));
        state.pieces.get_mut(&gone).unwrap().location = Location::Hex(a1716.clone());
        assert!(state.over_ceiling_at(&data, &a1716).is_some());
    }

    #[test]
    fn an_allowance_falls_with_losses_outside_movement_r189() {
        // Everything in Cairo is lost (combat, say): as the next movement
        // segment opens the allowance is gone, and no one, the enemy
        // least of all, may fill the hex past its ceiling.
        let (data, mut state) = overfilled_desert_fox();
        let cairo = hex("E1730");
        for p in state.pieces.values_mut() {
            if p.hex() == Some(&cairo) {
                p.location = Location::Eliminated;
            }
        }
        state.open_movement_segment(&data, &mut Vec::new());
        assert!(!state.stack_allowance.contains_key(&cairo));
        assert_eq!(state.stack_allowance.get(&hex("A1716")), Some(&7));
    }

    #[test]
    fn a_stop_in_an_allowed_hex_binds_only_if_it_adds_stacking_points_r189() {
        let (data, state) = overfilled_desert_fox();
        let full = hex("A1716");
        let next = data
            .map
            .neighbours(&full)
            .into_iter()
            .find(|h| {
                !state.pieces.values().any(|p| p.hex() == Some(h))
                    && data
                        .map
                        .hex(h)
                        .is_some_and(|x| x.terrain != cna_data::map::Terrain::Sea)
            })
            .expect("an empty neighbour");
        let mut with_rommel = state.clone();
        with_rommel.put(&pid("unit:de:rommel"), Location::Hex(next.clone()));
        with_rommel
            .apply(&data, Side::Axis, mv(&["unit:de:rommel"], &[full.as_str()]))
            .unwrap();
        with_rommel
            .apply(&data, Side::Axis, Order::EndSegment)
            .unwrap();
        assert_eq!(with_rommel.stack_allowance.get(&full), Some(&7));

        let mut with_bn = state.clone();
        let bn = with_bn
            .pieces
            .values()
            .find(|p| {
                p.side == Side::Axis
                    && p.kind == PieceKind::Combat
                    && p.attached_to.is_none()
                    && p.equivalent
                        .is_some_and(|e| cna_rules::stacking::points(&data.stacking, Some(e)) > 0)
                    && p.hex().is_some_and(|h| h != &full)
            })
            .unwrap()
            .id
            .clone();
        with_bn.put(&bn, Location::Hex(next));
        with_bn
            .apply(&data, Side::Axis, mv(&[bn.as_str()], &[full.as_str()]))
            .unwrap();
        let err = with_bn
            .apply(&data, Side::Axis, Order::EndSegment)
            .unwrap_err();
        assert_eq!(err.case, "9.14");
    }
}
