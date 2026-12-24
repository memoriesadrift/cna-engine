//! The land-game cases `Modules::land_gaps` puts right, each cited.

use crate::construction::{Item, Minefield, Project};
use crate::convoy::Planned;
use crate::data::Data;
use crate::event::Event;
use crate::movement::test_support::{hex, moving, pid};
use crate::order::Order;
use crate::piece::Location;
use crate::piece::PieceKind;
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

// 24.23: a builder pinned in the stage loses that stage's work.
#[test]
fn a_pinned_builder_loses_the_stage_24_23() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Axis);
    state.modules.construction = true;
    state.modules.land_gaps = true;
    let engineer = pid("unit:it:201st-engineer-bn");
    let at = hex("B1010");
    state.put(&engineer, Location::Hex(at.clone()));
    state.pieces.get_mut(&engineer).unwrap().cp_spent = Cp::ZERO;
    state.projects.insert(
        at.clone(),
        Project {
            side: Side::Axis,
            item: Item::Fortification,
            builders: vec![engineer.clone()],
            stages: 0,
            halted: false,
        },
    );
    state.combat.pinned.insert(engineer);
    state.record_halted_works();
    state.count_construction(&data, &mut Vec::new());
    assert_eq!(state.projects[&at].stages, 0);
    state.combat.pinned.clear();
    state.count_construction(&data, &mut Vec::new());
    assert_eq!(state.projects[&at].stages, 1);
}

// 26.25: mines take tanks or motorised infantry, not guns.
#[test]
fn mines_take_no_gun_points_26_25() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Axis);
    let gun = pid("unit:cw:4-rha");
    let at = hex("C3019");
    state.minefields.insert(
        at.clone(),
        Minefield {
            side: Side::Axis,
            real: true,
            revealed: false,
        },
    );
    state.modules.land_gaps = true;
    let toe = state.pieces[&gun].toe;
    let mut events = Vec::new();
    for _ in 0..40 {
        state.mine_rolls(&data, std::slice::from_ref(&gun), &at, &mut events);
    }
    assert_eq!(state.pieces[&gun].toe, toe);
    assert!(events.is_empty(), "{events:?}");
}

// 23.11: engineers alone exert no ZOC and enter no enemy-controlled hex.
#[test]
fn engineers_alone_exert_no_zoc_23_11() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Axis);
    let engineer = pid("unit:it:201st-engineer-bn");
    let other = pid("unit:it:ix-libyan-bn");
    let p = state.pieces.get_mut(&engineer).unwrap();
    p.toe = 40;
    p.equivalent = Some(cna_data::characteristics::Equivalent::Brigade);
    let at = hex("B1010");
    state.put(&engineer, Location::Hex(at.clone()));
    state.put(&other, Location::Eliminated);
    state.modules.land_gaps = false;
    let before = state.could_exert(&data, &at);
    state.modules.land_gaps = true;
    assert!(!state.could_exert(&data, &at));
    assert!(before, "a brigade's points would exert without the rule");
}

// 28.24: escaped prisoners near any friendly unit are home, an HQ too.
#[test]
fn an_hq_takes_in_escaped_prisoners_28_24() {
    let data = graziani();
    for on in [true, false] {
        let mut state = moving(&data, 3, Side::Axis);
        state.modules.land_gaps = on;
        let at = hex("C3019");
        for p in state.pieces.values_mut() {
            if p.side == Side::Cw {
                p.location = Location::Eliminated;
            }
        }
        let hq = state
            .pieces
            .values()
            .find(|p| p.side == Side::Cw && p.kind == PieceKind::Hq)
            .map(|p| p.id.clone())
            .unwrap();
        state.put(&hq, Location::Hex(at.clone()));
        state.prisoners.entry(Side::Axis).or_default().insert(at, 3);
        state.escape_unguarded(&data, &mut Vec::new());
        assert_eq!(state.escaped.get(&Side::Cw).copied(), on.then_some(3));
    }
}

// 32.42: three supply units are not "more than three", so all go to Cairo.
#[test]
fn three_supply_units_all_arrive_at_cairo_32_42() {
    let data = graziani();
    for (on, at_cairo) in [(true, 3), (false, 2)] {
        let mut state = moving(&data, 3, Side::Cw);
        state.modules.abstract_supply = true;
        state.modules.land_gaps = on;
        state.clock.stage = 1;
        let turn = state.clock.game_turn;
        state.planned = vec![Planned {
            side: Side::Cw,
            arrives: turn,
            units: 3,
        }];
        let before: Vec<_> = state.pieces.keys().cloned().collect();
        state.supply_arrivals(&data, &mut Vec::new());
        let cairo = data.map.place("cairo").unwrap().hex.clone();
        let real = state
            .pieces
            .values()
            .filter(|p| !before.contains(&p.id) && p.kind == PieceKind::SupplyUnit)
            .filter(|p| p.hex() == Some(&cairo))
            .count();
        assert_eq!(real, at_cairo);
    }
}

// 32.57: a month's losses fall on motorisation anywhere in the rear,
// carried points too once no pool is left.
#[test]
fn motorisation_losses_reach_carried_points_32_57() {
    let data = graziani();
    for on in [true, false] {
        let mut state = moving(&data, 3, Side::Cw);
        state.modules.abstract_supply = true;
        state.modules.land_gaps = on;
        state.motorisation.clear();
        for p in state.pieces.values_mut() {
            p.motorised = 0;
        }
        let id = pid("unit:cw:4-rha");
        state.put(&id, Location::Hex(hex("E3613")));
        state.pieces.get_mut(&id).unwrap().motorised = 100;
        state.clock.game_turn = (2..100)
            .find(|t| {
                data.calendar.starts_month(u32::from(*t)) && {
                    state.clock.game_turn = *t;
                    let mut probe = state.clone();
                    let mut events = Vec::new();
                    probe.motorisation_losses(&data, &mut events);
                    events
                        .iter()
                        .any(|e| matches!(e, Event::MotorisationLost { side: Side::Cw, .. }))
                }
            })
            .expect("some month costs the Commonwealth points");
        state.motorisation_losses(&data, &mut Vec::new());
        assert_eq!(state.pieces[&id].motorised < 100, on);
    }
}
