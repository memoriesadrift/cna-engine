//! The land-game cases `Modules::land_gaps` puts right, each cited.

use crate::data::Data;
use crate::event::Event;
use crate::movement::test_support::{hex, moving, pid};
use crate::order::Order;
use crate::piece::Location;
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::off_map::OffMapPlace;
use cna_data::scenario::{OffMapBox, Side};

fn graziani() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

// 8.86 as the 2021 edition corrects it: reinforcements arriving in Tunis or
// Tripoli may move in the stage they arrive.
#[test]
fn a_unit_landed_at_tripoli_may_leave_at_once_8_86() {
    let data = graziani();
    for (on, legal) in [(true, true), (false, false)] {
        let mut state = moving(&data, 3, Side::Axis);
        state.modules.land_gaps = on;
        let tanks = pid("unit:it:lxiil-tank-bn");
        state.put(&tanks, Location::Box(OffMapBox::Tripoli));
        state.pieces.get_mut(&tanks).unwrap().landed = true;
        let done = state.apply(
            &data,
            Side::Axis,
            Order::MoveOffMap {
                pieces: vec![tanks],
                to: OffMapPlace::Tripolitania,
            },
        );
        assert_eq!(done.is_ok(), legal, "{done:?}");
    }
}

// 8.73 as the 2021 edition adds: a unit that travels by rail earns no
// reorganisation points that stage.
#[test]
fn a_unit_that_rode_the_railway_does_not_rest_8_73() {
    let data = graziani();
    let krrc = pid("unit:cw:1-krrc");
    let other = pid("unit:cw:3-cldgds");
    for (on, level) in [(true, -8), (false, -3)] {
        let mut state = moving(&data, 3, Side::Cw);
        state.modules.land_gaps = on;
        for id in [&krrc, &other] {
            let p = state.pieces.get_mut(id).unwrap();
            p.cp_spent = Cp::ZERO;
            p.cohesion.level = -8;
        }
        state.railed.insert(krrc.clone());
        state.start_stage();
        assert_eq!(state.pieces[&krrc].cohesion.level, level);
        assert_eq!(state.pieces[&other].cohesion.level, -3);
    }
}

// 8.73 again: nor the three points of a victory (6.24) in that stage.
#[test]
fn a_unit_that_rode_the_railway_earns_nothing_from_a_victory_8_73() {
    let data = graziani();
    let krrc = pid("unit:cw:1-krrc");
    for (on, level) in [(true, -4), (false, -1)] {
        let mut state = moving(&data, 3, Side::Cw);
        state.modules.land_gaps = on;
        state.pieces.get_mut(&krrc).unwrap().cohesion.level = -4;
        state.railed.insert(krrc.clone());
        state.victory_rp(&krrc);
        assert_eq!(state.pieces[&krrc].cohesion.level, level);
    }
}

/// An HQ with no strength alone in C4021, next to the Axis at C4020, in
/// the Axis's movement segment.
fn bare_hq_in_zoc(on: bool) -> (GameState, Vec<Event>) {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Axis);
    state.modules.land_gaps = on;
    state.modules.capture_on_move = true;
    let hq = pid("unit:cw:7th-armored-div-hq");
    state.stand_alone(&hq);
    for p in state.pieces.values_mut() {
        if p.hex() == Some(&hex("C4021")) {
            p.location = Location::Eliminated;
        }
    }
    let p = state.pieces.get_mut(&hq).unwrap();
    p.location = Location::Hex(hex("C4021"));
    p.toe = 0;
    let mut events = Vec::new();
    state.capture_lone_non_combat(&data, &[], &mut events);
    (state, events)
}

// 3.36: an HQ with no combat values, alone in an enemy ZOC, is captured and
// is one Prisoner Point.
#[test]
fn a_bare_hq_caught_in_a_zoc_is_one_prisoner_point_3_36() {
    for (on, points) in [(true, 1), (false, 0)] {
        let (state, events) = bare_hq_in_zoc(on);
        assert!(
            events.iter().any(|e| matches!(e, Event::Captured { .. })),
            "{events:?}"
        );
        let held: u32 = state
            .prisoners
            .get(&Side::Axis)
            .map_or(0, |m| m.values().sum());
        assert_eq!(held, points, "{events:?}");
    }
}

// 9.16c: a "0+" CPA unit that is not motorised has no stacking points.
#[test]
fn an_unmotorised_0_plus_unit_takes_no_stacking_space_9_16c() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Cw);
    let id = pid("unit:cw:4-rha");
    state.pieces.get_mut(&id).unwrap().cpa = Some(cna_data::characteristics::Rating {
        value: Some(0),
        mark: Some(cna_data::characteristics::Mark::Motorisable),
        raw: "0+".into(),
    });
    state.stand_alone(&id);
    let at = hex("C3019");
    for p in state.pieces.values_mut() {
        if p.hex() == Some(&at) {
            p.location = Location::Eliminated;
        }
    }
    state.pieces.get_mut(&id).unwrap().location = Location::Hex(at.clone());
    let own = cna_rules::stacking::points(&data.stacking, state.pieces[&id].equivalent);
    assert!(own > 0, "{id}");
    state.modules.land_gaps = false;
    assert_eq!(state.stacked(&data, &at), own);
    state.modules.land_gaps = true;
    assert_eq!(state.stacked(&data, &at), 0);
    // Motorised, it counts again.
    let p = state.pieces.get_mut(&id).unwrap();
    p.motorised = p.toe;
    assert_eq!(state.stacked(&data, &at), own);
}

// 16.11: light tanks patrol; an OA sheet names them its own way.
#[test]
fn light_tanks_supply_patrol_points_16_11() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Axis);
    let l3 = pid("unit:it:lxl-tank-bn");
    for (on, points) in [(true, 9), (false, 0)] {
        state.modules.land_gaps = on;
        assert_eq!(state.patrol_points(&data, &state.pieces[&l3]), points);
    }
}

// 16.22: no step of a patrol's path may be one its vehicles cannot make.
#[test]
fn a_patrol_path_cannot_cross_terrain_its_vehicles_cannot_16_22() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Axis);
    let l3 = pid("unit:it:lxl-tank-bn");
    let mobility = state.mobility(&data, &state.pieces[&l3]);
    // A hex no vehicle can enter from one neighbour, though a man could
    // walk up to it.
    let (from, target) = data
        .map
        .hexes()
        .find_map(|h| {
            let to = data.map.neighbours(&h.id).into_iter().find(|n| {
                !can_step(&data, &state, mobility, &h.id, n)
                    && data
                        .map
                        .neighbours(n)
                        .into_iter()
                        .all(|back| !can_step(&data, &state, mobility, &back, n))
            })?;
            Some((h.id.clone(), to))
        })
        .expect("the map has a hex no vehicle can enter");
    state.put(&l3, Location::Hex(from.clone()));
    state.modules.land_gaps = true;
    assert!(!state.patrol_path(&data, Side::Axis, &l3, &target));
    state.modules.land_gaps = false;
    assert!(state.patrol_path(&data, Side::Axis, &l3, &target));
}

fn can_step(
    data: &Data,
    state: &GameState,
    mobility: cna_rules::movement::Mobility,
    from: &cna_data::map::HexId,
    to: &cna_data::map::HexId,
) -> bool {
    state.patrol_step(data, mobility, from, to)
}
