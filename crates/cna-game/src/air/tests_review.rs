//! Faults found by review.

use super::tests::{data, game};
use super::*;
use crate::event::Event;
use crate::piece::{Location, PieceKind};
use crate::state::Weather;

fn squadron_of(state: &GameState, type_id: &str) -> (String, String) {
    state
        .air_ref()
        .aircraft
        .values()
        .find(|a| a.type_id == type_id)
        .map(|a| (a.squadron.clone(), a.facility.clone()))
        .unwrap_or_else(|| panic!("no {type_id}"))
}

/// 39.13, 44.24: strafing a Malta field is a raid on Malta like any other.
#[test]
fn strafing_malta_is_a_strategic_mission_under_the_availability_level_44_24() {
    let mut state = game(1);
    let (squadron, _) = squadron_of(&state, "aircraft:it:c-r-42-falco");
    // Tripoli is in the Falco's range of Malta.
    let from = "tripoli".to_owned();
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == squadron {
            a.facility.clone_from(&from);
            (a.fuelled, a.armed, a.refitted) = (true, true, true);
        }
    }
    let strafe = Mission::Strafe {
        target: StrafeTarget::Aircraft {
            facility: "luqa".into(),
        },
    };
    assert!(state.air_over_malta(&strafe));
    let sorties = [Sortie {
        squadron: squadron.clone(),
        from,
        count: 1,
        mission: strafe,
        night: false,
    }];
    let e = state
        .check_land_support(data(), Side::Axis, &sorties)
        .unwrap_err();
    assert_eq!(e.case, "41.65");
    state.air_mut().strategic.insert(squadron);
    // With no level picked there is no raid to join.
    let e = state
        .check_strikes(data(), Side::Axis, &sorties)
        .unwrap_err();
    assert_eq!(e.case, "44.24", "{}", e.reason);
}

/// 27.53: the side whose field is raided hears of it.
#[test]
fn a_raid_on_an_air_facility_is_told_to_both_sides_27_53() {
    let mut state = game(1);
    let id = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && p.kind == PieceKind::Combat)
        .map(|p| p.id.clone())
        .unwrap();
    state.pieces.get_mut(&id).unwrap().kind = PieceKind::Raider;
    let raid = Event::Air(AirEvent::Raided {
        side: Side::Cw,
        raider: id,
        facility: "B2925".into(),
        die: 3,
        levels: 1,
        planes: 2,
        raider_lost: false,
    });
    let aliases = crate::view::Aliases::new([5; 32]);
    let seen = crate::view::events_for(&state, &aliases, &[raid], Some(Side::Axis), false);
    assert_eq!(seen.len(), 1);
}

fn scramble(state: &GameState, count: u32) -> (Side, Scramble) {
    let (squadron, from) = squadron_of(state, "aircraft:cw:gladiator-mk-ii");
    let at = state.air_ref().facilities[&from].at.hex().unwrap().clone();
    (
        Side::Cw,
        Scramble {
            squadron,
            from,
            count,
            hex: at,
        },
    )
}

/// A game whose Gladiators are ready, and one of their scrambles.
fn ready() -> (GameState, Side, Scramble) {
    let mut state = game(1);
    state.weather = Weather::Normal;
    let (side, s) = scramble(&state, 2);
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == s.squadron {
            (a.fuelled, a.armed, a.refitted) = (true, true, true);
        }
    }
    state
        .air_scrambles(data(), side, std::slice::from_ref(&s))
        .unwrap();
    (state, side, s)
}

fn refused(state: &GameState, side: Side, s: &Scramble) -> &'static str {
    state
        .air_scrambles(data(), side, std::slice::from_ref(s))
        .unwrap_err()
        .case
}

#[test]
fn no_scramble_from_or_into_a_storm_37_22() {
    let (mut state, side, s) = ready();
    state.weather = Weather::Sandstorm {
        sheets: vec![s.hex.sheet()],
    };
    assert_eq!(refused(&state, side, &s), "37.22");
}

#[test]
fn no_scramble_with_the_enemy_next_to_the_field_39_11() {
    let (mut state, side, s) = ready();
    let next = data().map.neighbours(&s.hex)[0].clone();
    let enemy = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat)
        .map(|p| p.id.clone())
        .unwrap();
    state.pieces.get_mut(&enemy).unwrap().location = Location::Hex(next);
    assert_eq!(refused(&state, side, &s), "39.11");
}

#[test]
fn reserves_do_not_scramble_35_26() {
    let (mut state, side, s) = ready();
    let q = state.air_ref().squadrons[&s.squadron].nation;
    let (ready, _) = AirState::complement(q, state.clock.game_turn);
    state
        .air_mut()
        .squadrons
        .get_mut(&s.squadron)
        .unwrap()
        .sorties = ready - 1;
    assert_eq!(refused(&state, side, &s), "35.26");
}

#[test]
fn a_full_field_scrambles_no_other_squadron_37_24() {
    let (mut state, side, s) = ready();
    let f = state.air_mut().facilities.get_mut(&s.from).unwrap();
    f.busy = (0..f.level).map(|n| format!("other-{n}")).collect();
    assert_eq!(refused(&state, side, &s), "37.24");
}
