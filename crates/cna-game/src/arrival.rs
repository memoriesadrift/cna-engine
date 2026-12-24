//! Reinforcements (SPI 20.1x, 4.42): in phase D of the OpStage the
//! schedule names, a listed unit lands with its sheet subtree, the
//! Commonwealth at Cairo and the Axis in the Tripoli box, paying nothing
//! to land or for its first hex. Stacking does not bind an arrival
//! (only returning withdrawn units, out of scope). A unit withdrawn
//! under the `withdrawals` module returns as it left. The Benghazi
//! diversion (55.1) waits for the Logistics Game. With the
//! `scenario_arrivals` module on, a scenario's own `arrivals` rows land
//! their units at their OpStage and place, with motorisation points for
//! their trucks, and a unit named there does not arrive by the schedule
//! (R-181). With `returning_transport` on, a return printed "Tpt: See
//! ..." brings back the motorisation points that left on the withdrawals
//! it names (R-157).

use crate::data::Data;
use crate::event::Event;
use crate::logistics::TruckPoints;
use crate::piece::Location;
use crate::piece::PieceId;
use crate::setup;
use crate::state::GameState;
use cna_data::oa::{Arrival, UnitId};
use cna_data::scenario::{Locator, OffMapBox, Side};
use cna_data::schedule::Row;
use cna_data::time::GameTime;

fn truck_points(t: cna_data::scenario::Trucks) -> TruckPoints {
    TruckPoints {
        light: t.light,
        medium: t.medium,
        heavy: t.heavy,
    }
}

impl GameState {
    /// Phase D: every arrival the schedule names for this OpStage. True
    /// when anything landed.
    pub(crate) fn arrive(&mut self, data: &Data, events: &mut Vec<Event>) -> bool {
        let now = GameTime::new(self.clock.game_turn, self.clock.stage);
        let mut any = false;
        for side in [Side::Axis, Side::Cw] {
            let at = match side {
                Side::Cw => Location::Hex(
                    data.map
                        .place("cairo")
                        .expect("places.json has Cairo")
                        .hex
                        .clone(),
                ),
                Side::Axis => Location::Box(OffMapBox::Tripoli),
            };
            let own = &data.scenario.side(side).arrivals;
            // A scenario with its own sequence of play has no saves from
            // before its arrivals: they need no module.
            let own = if self.modules.scenario_arrivals || data.scenario.sequence.is_some() {
                own.as_slice()
            } else {
                &[]
            };
            let scheduled = data
                .scenario
                .sequence
                .as_ref()
                .is_none_or(|s| s.scheduled_arrivals);
            // A unit a scenario arrival names, or one under it on its OA
            // sheet, comes only by that arrival.
            let named = |unit: &UnitId| {
                let mut at = Some(unit.clone());
                let mut steps = 0;
                while let Some(u) = at {
                    if own.iter().any(|a| a.units.contains(&u)) {
                        return true;
                    }
                    steps += 1;
                    if steps > 16 {
                        break;
                    }
                    at = data.oa.unit(&u).and_then(|r| r.parent.clone());
                }
                false
            };
            // (head, where, motorisation points, OA arrival cut-off, by
            // the scenario's own row, cohesion, the schedule's row)
            type Landing<'a> = (
                &'a UnitId,
                Location,
                u32,
                GameTime,
                bool,
                i32,
                Option<&'a Row>,
            );
            let mut landings: Vec<Landing> = Vec::new();
            // Logistics Game: the first-line trucks a row brings, shared
            // among all it lands (59.42).
            let mut brought: Vec<(Vec<&UnitId>, TruckPoints)> = Vec::new();
            for row in data.schedule.arrivals(side, now).filter(|_| scheduled) {
                // A return brings back the transport that left on the
                // withdrawals it names (R-157), with its first unit.
                let mut points = self.transport_back(row);
                if let Some(t) = row.trucks.filter(|_| self.modules.logistics_game) {
                    let heads = row.units.iter().filter(|h| !named(h)).collect();
                    brought.push((heads, truck_points(t)));
                }
                let back = self.trucks_back(row);
                if back.total() > 0 {
                    let heads = row.units.iter().filter(|h| !named(h)).collect();
                    brought.push((heads, back));
                }
                for head in &row.units {
                    if !named(head) {
                        landings.push((head, at.clone(), points, now, false, 0, Some(row)));
                        points = 0;
                    }
                }
            }
            for a in own.iter().filter(|a| a.at == now) {
                let place = setup::resolve(&a.placement, &data.map)
                    .expect("cna's arrival placements are on the map");
                // A rectangle of hexes is the owner's to choose in (the
                // pending pieces are placed by order); anything else is
                // one hex or box.
                assert!(
                    !matches!(place, Location::Pending(_))
                        || matches!(a.placement.sole(), Some(Locator::Bounds(_))),
                    "an arrival lands in one hex or box, or within bounds: {:?}",
                    a.placement
                );
                // The motorisation points come once, with the first unit.
                let mut points = if self.modules.abstract_supply {
                    setup::motorising_points(&data.scenario, a.trucks, self.modules.air_game)
                } else {
                    0
                };
                if let Some(t) = a.trucks.filter(|_| self.modules.logistics_game) {
                    brought.push((a.units.iter().collect(), truck_points(t)));
                }
                for head in &a.units {
                    // Landing ahead of its OA date, a unit still brings
                    // the units its sheet gives it by then (R-181).
                    let cut = match data.oa.unit(head).and_then(|u| u.arrives) {
                        Some(Arrival::At(t)) => t.max(now),
                        _ => now,
                    };
                    landings.push((head, place.clone(), points, cut, true, a.cohesion, None));
                    points = 0;
                }
            }
            let mut landed: Vec<(&UnitId, Vec<PieceId>)> = Vec::new();
            for (head, at, points, cut, by_row, cohesion, row) in landings {
                // What goes back under the old counter comes back under it.
                let landing = self.replaced_in_play(data, head).unwrap_or(head);
                let mut pieces =
                    setup::reinforcement(side, landing, &data.oa, &data.chars, cut, at.clone())
                        .expect("the schedule names units of the OA sheets");
                // "Less" and "HQ" units stay away (4.43).
                if let Some(row) = row.filter(|r| {
                    self.modules.schedule_exceptions
                        && (!r.less.is_empty() || r.hq_only.contains(head))
                }) {
                    let mut with = std::collections::BTreeSet::new();
                    if row.hq_only.contains(head) {
                        with.insert(landing.clone());
                    } else {
                        crate::withdraw::subtree(&data.oa, landing, &row.less, &mut with);
                    }
                    pieces.retain(|p| p.id.unit().is_some_and(|u| with.contains(&u)));
                }
                let mut ids = Vec::new();
                for mut p in pieces {
                    // A voluntary withdrawal comes back only by order.
                    if self.pieces.contains_key(&p.id)
                        || self
                            .voluntary
                            .get(&p.id)
                            .is_some_and(|v| v.away_since.is_some())
                        || (!by_row && p.id.unit().is_some_and(|u| named(&u)))
                    {
                        continue;
                    }
                    // A withdrawn unit comes back as it left (R-157).
                    if let Some(back) = self.withdrawn.remove(&p.id) {
                        p = back;
                        p.location = at.clone();
                    } else if self.modules.training {
                        crate::training::untrain(data, &mut p);
                    }
                    p.landed = true;
                    if by_row {
                        p.cohesion.level = cohesion;
                    }
                    if data.scenario.motorised_infantry {
                        crate::organisation::motorise_by_scenario(&mut p);
                    }
                    ids.push(p.id.clone());
                    self.pieces.insert(p.id.clone(), p);
                }
                self.attach_where_stacked(Some(&ids));
                landed.push((head, ids.clone()));
                if points > 0
                    && !ids.is_empty()
                    && let Some(key) = at.key()
                {
                    *self
                        .motorisation
                        .entry(side)
                        .or_default()
                        .entry(key)
                        .or_default() += points;
                }
                // An owner-placed unit's `Arrived` comes as it is placed.
                if !ids.is_empty() {
                    any = true;
                    if !matches!(at, Location::Pending(_)) {
                        events.push(Event::Arrived {
                            pieces: ids,
                            at: at.clone(),
                        });
                    }
                }
            }
            for (heads, trucks) in brought {
                let ids: Vec<PieceId> = landed
                    .iter()
                    .filter(|(h, _)| heads.contains(h))
                    .flat_map(|(_, ids)| ids.iter().cloned())
                    .collect();
                self.share_trucks(&ids, trucks);
            }
            // Trucks the schedule brings with no counter (4.43).
            if scheduled && self.modules.logistics_game && self.modules.schedule_exceptions {
                for t in data.schedule.loose_trucks(side, now) {
                    self.arrive_trucks(data, side, at.clone(), truck_points(t));
                    any = true;
                }
            }
        }
        if self.supply_arrivals(data, events) {
            any = true;
        }
        any
    }
}

impl GameState {
    /// The Truck Points that left on the withdrawals `row` names in
    /// `transport_from`, taken off the record (R-157). A return that
    /// prints its own truck figures brings those instead.
    fn trucks_back(&mut self, row: &Row) -> TruckPoints {
        let mut back = TruckPoints::default();
        self.withdrawn_trucks.retain(|t| {
            let due = row.transport_from.contains(&t.at);
            if due && row.trucks.is_none() {
                back.add(t.trucks);
            }
            !due
        });
        back
    }

    /// The motorisation points that left on the withdrawals `row` names
    /// in `transport_from` and have not come back yet, taken off the
    /// record (R-157); none without `returning_transport` and §32.
    fn transport_back(&mut self, row: &Row) -> u32 {
        if !self.modules.returning_transport || !self.modules.abstract_supply {
            return 0;
        }
        let mut points = 0;
        self.transport_out.retain(|t| {
            let back = row.transport_from.contains(&t.at);
            if back {
                points += t.points;
            }
            !back
        });
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movement::test_support::{hex, mv, pid};
    use crate::order::Order;
    use crate::piece::PieceKind;
    use crate::state::test_support::{pass_stage, set_up};
    use cna_data::cp::Cp;
    use cna_data::schedule::Row;

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    #[test]
    fn every_scenario_arrival_lands_in_one_hex_or_box_r_181() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/cna/data/scenarios");
        let mut n = 0;
        for f in std::fs::read_dir(dir).unwrap() {
            let path = f.unwrap().path();
            let slug = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let Ok(data) = Data::load(&slug) else {
                continue;
            };
            for side in [Side::Axis, Side::Cw] {
                for a in &data.scenario.side(side).arrivals {
                    let at = setup::resolve(&a.placement, &data.map).unwrap();
                    // A rectangle of hexes is the owner's to choose in
                    // (the pieces wait and are placed by order).
                    assert!(
                        !matches!(at, Location::Pending(_))
                            || matches!(a.placement.sole(), Some(Locator::Bounds(_))),
                        "{slug}: {a:?}"
                    );
                    for head in &a.units {
                        let pieces = setup::reinforcement(
                            side,
                            head,
                            &data.oa,
                            &data.chars,
                            a.at,
                            at.clone(),
                        )
                        .unwrap();
                        assert!(!pieces.is_empty(), "{slug}: {head}");
                        n += 1;
                    }
                }
            }
        }
        assert!(n >= 1, "Rommel's Arrival lands the 18th Australian");
    }

    #[test]
    fn every_arrival_of_the_scenario_resolves_to_pieces() {
        let data = graziani();
        let mut n = 0;
        for row in data.schedule.rows().filter(|r| r.at <= data.scenario.end) {
            for head in &row.units {
                let pieces = setup::reinforcement(
                    row.side,
                    head,
                    &data.oa,
                    &data.chars,
                    row.at,
                    Location::Box(OffMapBox::Tripoli),
                )
                .unwrap();
                assert!(!pieces.is_empty(), "{head}");
                assert_eq!(pieces[0].id, pid(head.as_str()));
                n += pieces.len();
            }
        }
        assert!(n > 8, "{n} pieces over six Game-Turns");
    }

    #[test]
    fn the_polish_brigade_lands_at_cairo_in_game_turn_one_opstage_three() {
        let data = graziani();
        let mut state = set_up(&data, 3);
        let polish = pid("unit:cw:polish-hq");
        pass_stage(&data, &mut state);
        pass_stage(&data, &mut state);
        assert_eq!((state.clock.game_turn, state.clock.stage), (1, 3));
        assert!(!state.pieces.contains_key(&polish));
        let before = state.pieces.len();
        let events = state
            .apply(
                &data,
                Side::Axis,
                Order::DeclareInitiative { player_a: Side::Cw },
            )
            .unwrap();
        let arrived = events
            .iter()
            .find_map(|e| match e {
                Event::Arrived { pieces, at } => Some((pieces.clone(), at.clone())),
                _ => None,
            })
            .expect("an arrival in phase D");
        assert_eq!(arrived.1, Location::Hex(hex("E1730")));
        assert_eq!(arrived.0[0], polish);
        assert!(arrived.0.len() > 1);
        assert_eq!(state.pieces.len(), before + arrived.0.len());
        for id in &arrived.0 {
            let p = &state.pieces[id];
            assert_eq!(p.location, Location::Hex(hex("E1730")));
            assert!(p.landed);
            assert_eq!(p.side, Side::Cw);
        }
        // Its first hex costs nothing (20.1x); after that it is an
        // ordinary unit.
        let bn = arrived
            .0
            .iter()
            .find(|id| {
                let p = &state.pieces[*id];
                p.kind == PieceKind::Combat && state.cpa(p).is_some()
            })
            .expect("a Polish combat unit")
            .clone();
        let out = data
            .map
            .neighbours(&hex("E1730"))
            .into_iter()
            .find(|h| data.map.hex(h).unwrap().terrain != cna_data::map::Terrain::Sea)
            .unwrap();
        state.apply(&data, Side::Cw, Order::Pass).unwrap();
        state.stand_alone(&bn);
        let events = state
            .apply(&data, Side::Cw, mv(&[bn.as_str()], &[out.as_str()]))
            .unwrap();
        assert!(matches!(&events[0], Event::Moved { cost, .. } if *cost == Cp::ZERO));
        assert_eq!(state.pieces[&bn].cp_spent, Cp::ZERO);
        assert!(!state.pieces[&bn].landed);
        // The next stage forgets the landing for the rest.
        pass_stage(&data, &mut state);
        assert!(!state.pieces[&polish].landed);
    }

    /// The full campaign with everything withdrawable standing in play,
    /// at the OpStage given.
    fn campaign(data: &Data, game_turn: u8, stage: u8) -> GameState {
        let mut state = GameState::with_modules(data, 1, crate::state::Modules::LOGISTICS).unwrap();
        crate::state::test_support::auto_place(data, &mut state);
        state.clock.game_turn = game_turn;
        state.clock.stage = stage;
        state
    }

    fn land(data: &Data, state: &mut GameState, game_turn: u8, stage: u8) {
        state.clock.game_turn = game_turn;
        state.clock.stage = stage;
        state.arrive(data, &mut Vec::new());
    }

    fn withdraw(data: &Data, state: &mut GameState, game_turn: u8, stage: u8) {
        state.clock.game_turn = game_turn;
        state.clock.stage = stage;
        let cairo = Location::Hex(data.map.place("cairo").unwrap().hex.clone());
        let now = GameTime::new(game_turn, stage);
        let rows: Vec<Row> = data.schedule.withdrawals(Side::Cw, now).cloned().collect();
        assert!(!rows.is_empty(), "a withdrawal at {game_turn}/{stage}");
        for row in &rows {
            for id in state.withdrawal_members(data, row) {
                state.pieces.get_mut(&id).unwrap().location = cairo.clone();
            }
            // Whether the trucks can be found is another test's matter.
            state.modules.logistics_game = false;
            state.check_withdrawal(data, row, None, &mut Vec::new());
            state.modules.logistics_game = true;
        }
    }

    #[test]
    fn a_return_leaves_out_what_the_row_prints_as_less() {
        let data = Data::load("campaign-game").unwrap();
        let mut state = campaign(&data, 5, 1);
        land(&data, &mut state, 5, 1);
        withdraw(&data, &mut state, 14, 3);
        withdraw(&data, &mut state, 15, 2);
        let seventh = pid("unit:cw:7-in-hq");
        assert!(!state.pieces.contains_key(&seventh));
        // "4 In, less 7 and 11": those two come back later by their own rows.
        land(&data, &mut state, 28, 3);
        assert!(state.pieces.contains_key(&pid("unit:cw:4-in-hq")));
        assert!(!state.pieces.contains_key(&seventh));
        assert!(!state.pieces.contains_key(&pid("unit:cw:11-in-hq")));
        land(&data, &mut state, 30, 2);
        assert!(state.pieces.contains_key(&seventh));
    }

    #[test]
    fn the_32nd_army_tank_brigade_is_the_3rd_armoured_renamed() {
        let data = Data::load("campaign-game").unwrap();
        let mut state = campaign(&data, 15, 1);
        land(&data, &mut state, 15, 1);
        let old = [pid("unit:cw:3-armd-bde-hq"), pid("unit:cw:5-rtr")];
        assert!(old.iter().all(|id| state.pieces.contains_key(id)));
        // The errata's withdrawal at 64/2 takes the brigade, under the
        // counter still in play; the return at 76/2 brings it back.
        withdraw(&data, &mut state, 64, 2);
        assert!(old.iter().all(|id| !state.pieces.contains_key(id)));
        land(&data, &mut state, 76, 2);
        assert!(old.iter().all(|id| state.pieces.contains_key(id)));
        assert!(
            !state
                .pieces
                .contains_key(&pid("unit:cw:32-army-tank-bde-hq"))
        );
    }

    #[test]
    fn the_schedule_s_trucks_without_a_unit_land_as_a_convoy() {
        let data = Data::load("campaign-game").unwrap();
        let mut state = campaign(&data, 27, 3);
        let trucks = |state: &GameState| -> u32 {
            state
                .pieces
                .values()
                .filter(|p| p.side == Side::Axis && p.location == Location::Box(OffMapBox::Tripoli))
                .map(|p| state.truck_points(&p.id).medium)
                .sum()
        };
        let before = trucks(&state);
        land(&data, &mut state, 27, 3);
        // 4.43b: 40 medium truck points for the 15th Panzer Division.
        assert_eq!(trucks(&state), before + 40);
    }
}
