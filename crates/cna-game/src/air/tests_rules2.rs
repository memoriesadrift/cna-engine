//! The later Air Game rules (`air_rules_2`), each test citing its case.

use super::tests::{a_sortie, at_missions, data, game, hex};
use super::tests_ground::{fly, reseeded};
use super::*;
use crate::event::Event;

/// Fair weather, a Commonwealth field moved to the frontier of Tripolitania
/// and its bombers made long-ranged, so that the boxes can be reached.
pub(super) fn near_tripoli(mut state: GameState) -> GameState {
    state.weather = crate::state::Weather::Normal;
    let (from, squadron) = {
        let air = state.air_ref();
        air.aircraft
            .values()
            .filter(|a| {
                air.squadrons[&a.squadron].side == Side::Cw
                    && air.facilities[&a.facility].at.hex().is_some()
                    && data().air.types[&a.type_id].class == AircraftClass::Bomber
            })
            .map(|a| (a.facility.clone(), a.squadron.clone()))
            .next()
            .unwrap()
    };
    let longest = data()
        .air
        .types
        .values()
        .filter(|t| t.class == AircraftClass::Bomber && t.can.bomb && t.can.night)
        .filter(|t| !t.transfer_only)
        .max_by_key(|t| (t.range, t.id.clone()))
        .unwrap()
        .id
        .clone();
    state.air_mut().facilities.get_mut(&from).unwrap().at = Site::Hex(hex("A2802"));
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == squadron && a.facility == from {
            a.type_id = longest.clone();
        }
    }
    state
}

fn box_raid(state: &GameState, target: BombTarget) -> Sortie {
    a_sortie(state, Side::Cw, Mission::Bomb { target }, 6).expect("a bomber in reach")
}

#[test]
fn bombers_raid_the_planes_in_tripoli_and_its_guns_answer_41_81_41_85() {
    let mut state = near_tripoli(at_missions(4));
    // Ten planes stand in the box, so that a tenth is one.
    for a in state
        .air_mut()
        .aircraft
        .values_mut()
        .filter(|a| a.condition == Condition::Active)
    {
        if a.facility.starts_with("A") {
            a.facility = "tripoli".into();
        }
    }
    let level = state.air_ref().facilities["tripoli"].level;
    let sortie = box_raid(
        &state,
        BombTarget::Facility {
            facility: "tripoli".into(),
        },
    );
    let (mut hurt, mut flak) = (false, false);
    for roll in 0..12 {
        let mut run = reseeded(&state, roll);
        let before = run.air_active(Side::Axis);
        let events = fly(&mut run, Side::Cw, vec![sortie.clone()]);
        hurt |= run.air_active(Side::Axis) < before;
        flak |= events
            .iter()
            .any(|e| matches!(e, Event::Air(AirEvent::BoxFlak { .. })));
        // 41.84: nothing happens to the facility.
        assert_eq!(run.air_ref().facilities["tripoli"].level, level);
        run.air_check().unwrap();
    }
    assert!(hurt, "no plane was ever hit on the ground");
    assert!(flak, "Tripoli's 25 printed points never told");
}

#[test]
fn tripoli_is_not_raided_without_the_flag_41_8() {
    let mut state = near_tripoli(at_missions(4));
    let sortie = box_raid(
        &state,
        BombTarget::Facility {
            facility: "tripoli".into(),
        },
    );
    state.modules.air_rules_2 = false;
    assert!(state.plan_flights(data(), Side::Cw, &[sortie]).is_err());
}

#[test]
fn a_port_in_a_box_counts_for_nothing_without_the_logistics_game_41_83() {
    let state = near_tripoli(game(4));
    let err = state
        .air_box_port_target(data(), Side::Cw, "tripoli")
        .unwrap_err();
    assert_eq!(err.case, "41.83");
}
