//! The scenario features a one-page training scenario needs, on Operation
//! Brevity's data: a restricted sequence of play, its own modules, a play
//! area, a checked set-up, owner-placed arrivals with cohesion, and
//! victory by the hexes each side last occupied. The page's rules are
//! paraphrased beside each test.

use crate::clock::{Half, Phase};
use crate::data::Data;
use crate::event::Event;
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
use crate::reach::Purpose;
use crate::state::test_support::{first_arrival, pass_stage, place_pieces, set_up};
use crate::state::{GameState, Modules, Pending};
use crate::victory::evaluate;
use crate::view::{Aliases, leaks, view_for};
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::{Side, VictoryLevel};

const BARDIA: &str = "C4321";
const SOLLUM: &str = "C4021";
const CAPUZZO: &str = "C4020";
const HALFAYA: &str = "C3922";

fn data() -> Data {
    Data::load("operation-brevity").unwrap()
}

fn hex(s: &str) -> HexId {
    HexId::parse(s).unwrap()
}

fn pid(s: &str) -> PieceId {
    serde_json::from_value(serde_json::Value::String(s.into())).unwrap()
}

fn new(data: &Data) -> GameState {
    GameState::with_modules(data, 1, Modules::ALL).unwrap()
}

fn place(piece: &str, at: &str) -> Order {
    Order::Place {
        piece: pid(piece),
        hex: hex(at),
    }
}

/// Every unit of the page resolves; only II/62 is fixed on the Axis side
/// and only the anti-tank regiment is free on the Commonwealth's.
#[test]
fn the_scenario_loads_and_every_unit_resolves() {
    let data = data();
    let state = new(&data);
    let count = |side, pending| {
        state
            .pieces
            .values()
            .filter(|p| p.side == side && p.is_pending() == pending)
            .count()
    };
    assert_eq!((count(Side::Axis, false), count(Side::Axis, true)), (1, 8));
    assert_eq!((count(Side::Cw, false), count(Side::Cw, true)), (13, 1));
    for p in state
        .pieces
        .values()
        .filter(|p| p.kind == PieceKind::Combat)
    {
        assert!(p.toe > 0, "{}: no strength", p.id);
        assert_eq!(p.cohesion.level, 0, "{}", p.id);
    }
    assert_eq!(state.pending, Some(Pending::SetUp { side: Side::Axis }));
    for h in [BARDIA, SOLLUM, CAPUZZO, HALFAYA] {
        assert_eq!(state.control[&hex(h)], Side::Axis);
    }
}

/// The page plays no air or supply rules, whoever starts the game.
#[test]
fn the_scenario_turns_its_modules_off_however_it_starts() {
    let data = data();
    let state = new(&data);
    assert!(!state.modules.abstract_supply && !state.modules.breakdown);
    assert!(state.modules.land_combat && state.modules.zoc_terrain_cost);
    // A log carries the modules it was played with: replaying them is
    // the same game.
    let again = GameState::with_modules(&data, 1, state.modules).unwrap();
    assert_eq!(again.modules, state.modules);
    assert!(Modules::ALL.without(&["no-such".to_owned()]).is_err());
}

/// The set-up area: row 37 or higher and column 22 or lower on Map C,
/// with a unit in each of Halfaya, Sollum and Capuzzo, and I/62 only
/// with another unit.
#[test]
fn an_illegal_deployment_is_refused() {
    let data = data();
    let mut state = new(&data);
    let refused =
        |state: &mut GameState, order: Order| state.apply(&data, Side::Axis, order).unwrap_err();
    // South of Sidi Suleiman's row, east of Halfaya's column.
    refused(&mut state, place("unit:de:ii-5-pz-bn", "C3621"));
    refused(&mut state, place("unit:de:ii-5-pz-bn", "C3723"));
    // I/62 goes with Axis forces, never alone.
    let e = refused(&mut state, place("unit:it:i-62-bn", "C3720"));
    assert!(e.reason.contains("another unit"), "{}", e.reason);
    // Seven units can fill the three required hexes; five of them spent
    // elsewhere leave two for three.
    for (unit, at) in [
        ("unit:de:ii-5-pz-bn", "C3721"),
        ("unit:de:3-aufkl-bn", "C3721"),
        ("unit:de:i-75-arty-bn", "C3720"),
        ("unit:de:33-aufkl-bn", "C3720"),
    ] {
        state.apply(&data, Side::Axis, place(unit, at)).unwrap();
    }
    let e = refused(&mut state, place("unit:de:15-krad-bn", "C3719"));
    assert!(e.reason.contains(HALFAYA), "{}", e.reason);
    assert!(
        !state
            .placements(&data, &pid("unit:de:15-krad-bn"))
            .contains(&hex("C3719"))
    );
    for (unit, at) in [
        ("unit:de:15-krad-bn", HALFAYA),
        ("unit:it:ii-20-infantry-bn", SOLLUM),
        ("unit:it:i-62-bn", "C3721"),
    ] {
        state.apply(&data, Side::Axis, place(unit, at)).unwrap();
    }
    // The last unit free must take Capuzzo.
    assert_eq!(
        state.placements(&data, &pid("unit:it:57th-artillery-regt")),
        vec![hex(CAPUZZO)]
    );
}

#[test]
fn a_unit_needing_company_is_not_left_alone_by_taking_another_back() {
    let data = data();
    let mut state = new(&data);
    for unit in ["unit:de:ii-5-pz-bn", "unit:it:i-62-bn"] {
        state
            .apply(&data, Side::Axis, place(unit, "C3721"))
            .unwrap();
    }
    let back = |p: &str| Order::Unplace { piece: pid(p) };
    let e = state
        .apply(&data, Side::Axis, back("unit:de:ii-5-pz-bn"))
        .unwrap_err();
    assert!(e.reason.contains("i-62"), "{}", e.reason);
    state
        .apply(&data, Side::Axis, back("unit:it:i-62-bn"))
        .unwrap();
    state
        .apply(&data, Side::Axis, back("unit:de:ii-5-pz-bn"))
        .unwrap();
}

/// Only step G of each Operations Stage is played, the Commonwealth
/// first; two stages, then the end.
#[test]
fn only_movement_and_combat_is_played_twice_over() {
    let data = data();
    let mut state = new(&data);
    let mut events = Vec::new();
    for side in [Side::Axis, Side::Cw] {
        for o in place_pieces(&data, &mut state, side) {
            let _ = o;
        }
    }
    assert_eq!(state.clock.phase, Phase::MovementCombat);
    assert_eq!((state.clock.game_turn, state.clock.stage), (32, 1));
    assert_eq!(state.clock.half, Some(Half::A));
    assert_eq!(state.to_act(), Some(Side::Cw));
    while !state.is_over() {
        events.extend(pass_stage(&data, &mut state));
    }
    let mut played = Vec::new();
    for e in &events {
        match e {
            Event::PhaseStarted { clock } => {
                assert!(
                    clock.phase == Phase::MovementCombat || clock.phase == Phase::Arrival,
                    "{clock}"
                );
                played.push((clock.stage, clock.phase, clock.half));
            }
            Event::PhaseSkipped { .. } | Event::DieRolled { .. } => {
                panic!("nothing is rolled or skipped with nobody fighting: {e:?}")
            }
            _ => {}
        }
    }
    assert!(played.contains(&(1, Phase::MovementCombat, Some(Half::B))));
    assert!(played.contains(&(2, Phase::Arrival, None)));
    assert!(played.contains(&(2, Phase::MovementCombat, Some(Half::B))));
}

/// Play up to the second stage's arrivals.
fn at_arrivals(data: &Data) -> (GameState, Vec<Event>) {
    let mut state = set_up(data, 1);
    let mut events = Vec::new();
    while !matches!(state.pending, Some(Pending::PlaceArrivals { .. })) {
        let side = state.to_act().unwrap();
        events.extend(state.apply(data, side, Order::Pass).unwrap());
    }
    (state, events)
}

/// The reinforcements land in the second stage anywhere in column 14
/// from Gabr Saleh (row 37) to the coast, at -11 cohesion, where their
/// owner puts them.
#[test]
fn the_owner_places_the_reinforcements_at_minus_eleven() {
    let data = data();
    let (mut state, _) = at_arrivals(&data);
    assert_eq!(
        state.pending,
        Some(Pending::PlaceArrivals { side: Side::Axis })
    );
    assert_eq!((state.clock.stage, state.clock.phase), (2, Phase::Arrival));
    let new: Vec<PieceId> = state
        .pieces
        .values()
        .filter(|p| p.is_pending())
        .map(|p| p.id.clone())
        .collect();
    assert_eq!(new, [pid("unit:de:33-pzjg-bn"), pid("unit:de:i-8-pz-bn")]);
    for id in &new {
        assert_eq!(state.pieces[id].cohesion.level, -11);
        let area = state.placements(&data, id);
        assert!(area.contains(&hex("C3714")) && area.iter().all(|h| h.col() == 14));
        assert!(area.iter().all(|h| h.row() >= 37 && h.sheet() == 'C'));
    }
    assert!(state.apply(&data, Side::Axis, Order::Pass).is_err());
    assert!(
        state
            .apply(&data, Side::Axis, place("unit:de:i-8-pz-bn", "C3614"))
            .is_err()
    );
    // Nothing of the units still to land shows to the Commonwealth.
    let aliases = Aliases::new([1; 32]);
    let view = view_for(&state, &data, &aliases, Some(Side::Cw), false).unwrap();
    assert_eq!(leaks(&state, &view, Side::Axis), Vec::<String>::new());
    assert!(state.placements(&data, &new[0]).len() > 1);
    let order = first_arrival(&data, &state);
    state.apply(&data, Side::Axis, order).unwrap();
    assert!(state.pending.is_some());
    let order = first_arrival(&data, &state);
    let events = state.apply(&data, Side::Axis, order).unwrap();
    assert!(events.iter().any(|e| matches!(e, Event::Arrived { .. })));
    assert_eq!(state.pending, None);
    assert_eq!(state.clock.phase, Phase::MovementCombat);
}

#[test]
fn an_arrival_keeps_out_of_enemy_hexes() {
    let data = data();
    let (mut state, _) = at_arrivals(&data);
    state.put(&pid("unit:cw:11-hus"), Location::Hex(hex("C3814")));
    let area = state.placements(&data, &pid("unit:de:i-8-pz-bn"));
    assert!(!area.contains(&hex("C3814")));
    assert!(
        state
            .apply(&data, Side::Axis, place("unit:de:i-8-pz-bn", "C3814"))
            .is_err()
    );
}

/// Every unit rests between the two stages if it spent nothing (6.24).
#[test]
fn units_rest_between_the_stages() {
    let data = data();
    let mut state = set_up(&data, 1);
    let tired = pid("unit:cw:8-fld");
    state.pieces.get_mut(&tired).unwrap().cohesion.level = -6;
    pass_stage(&data, &mut state);
    assert_eq!(state.clock.stage, 2);
    assert!(state.pieces[&tired].cohesion.level > -6);
}

/// Only Map C is used: nothing steps off it.
#[test]
fn no_unit_leaves_map_c() {
    let data = data();
    let mut state = set_up(&data, 1);
    let scout = pid("unit:cw:11-hus");
    // The westernmost hex of Map C with a land neighbour on Map B.
    let (edge, off) = data
        .map
        .hexes()
        .filter(|h| h.id.sheet() == 'C' && h.terrain.name() == "clear")
        .find_map(|h| {
            data.map
                .neighbours(&h.id)
                .into_iter()
                .find(|n| {
                    n.sheet() == 'B' && data.map.hex(n).is_some_and(|x| x.terrain.name() == "clear")
                })
                .map(|n| (h.id.clone(), n))
        })
        .expect("Map C has a seam with Map B");
    state.put(&scout, Location::Hex(edge));
    let reached = state
        .reachable(&data, Side::Cw, std::slice::from_ref(&scout), Purpose::Move)
        .unwrap();
    assert!(!reached.is_empty());
    assert!(reached.iter().all(|r| r.hex.sheet() == 'C'));
    let e = state
        .apply(
            &data,
            Side::Cw,
            Order::Move {
                pieces: vec![scout],
                path: vec![off],
                assault: false,
                fuel_from: None,
            },
        )
        .unwrap_err();
    assert!(e.reason.contains("plays on"), "{}", e.reason);
}

/// An empty victory hex stays with the last side to occupy it, passing
/// through included.
#[test]
fn the_last_side_through_a_victory_hex_controls_it() {
    let data = data();
    let mut state = set_up(&data, 1);
    let scout = pid("unit:cw:11-hus");
    let capuzzo = hex(CAPUZZO);
    // Clear the Axis out of the way, then drive through Capuzzo.
    for p in state.pieces.values_mut().filter(|p| p.side == Side::Axis) {
        p.location = Location::Eliminated;
    }
    let from = data.map.neighbours(&capuzzo)[0].clone();
    let to = data
        .map
        .neighbours(&capuzzo)
        .into_iter()
        .find(|n| *n != from && !data.map.adjacent(n, &from))
        .unwrap();
    state.put(&scout, Location::Hex(from));
    state
        .apply(
            &data,
            Side::Cw,
            Order::Move {
                pieces: vec![scout.clone()],
                path: vec![capuzzo.clone(), to.clone()],
                assault: false,
                fuel_from: None,
            },
        )
        .unwrap();
    assert_eq!(state.pieces[&scout].hex(), Some(&to));
    assert_eq!(state.control[&capuzzo], Side::Cw);
    assert!(state.pieces[&scout].cp_spent > Cp::ZERO);
}

/// All four is a decisive Allied win, three tactical, two marginal, and
/// fewer an Axis win of no grade.
#[test]
fn every_victory_level_is_reached_by_its_end_state() {
    let data = data();
    let hexes = [BARDIA, SOLLUM, CAPUZZO, HALFAYA];
    let wanted = [
        (Some(VictoryLevel::Victory), None),
        (Some(VictoryLevel::Victory), None),
        (None, Some(VictoryLevel::Marginal)),
        (None, Some(VictoryLevel::Tactical)),
        (None, Some(VictoryLevel::Decisive)),
    ];
    for (held, (axis, cw)) in wanted.into_iter().enumerate() {
        let mut state = set_up(&data, 1);
        for h in &hexes[..held] {
            state.control.insert(hex(h), Side::Cw);
        }
        let report = evaluate(&data, &state);
        assert_eq!((report.axis, report.cw), (axis, cw), "{held} held");
        assert_eq!(report.scored.len(), 4);
        assert_eq!(report.points.unwrap().cw, held as i32);
    }
}

/// The page does not say whether the infantry ride: the scenario may.
#[test]
fn motorised_infantry_is_scenario_data() {
    let mut data = data();
    let foot = pid("unit:it:ii-20-infantry-bn");
    let on_foot = new(&data);
    let slow = on_foot.pieces[&foot].cpa.clone().unwrap().value.unwrap();
    assert!(slow <= 10, "{slow}");
    data.scenario.motorised_infantry = true;
    let riding = new(&data);
    assert_eq!(riding.pieces[&foot].cpa.as_ref().unwrap().value, Some(20));
}
