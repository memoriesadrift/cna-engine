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

/// 37.23: a plane that survives a crash landing is brought in to the
/// nearest field; the pilot of one that does not is out a Game-Turn.
#[test]
fn a_crash_landed_plane_ends_at_another_field_37_23() {
    let mut state = game(1);
    let (squadron, from) = squadron_of(&state, "aircraft:cw:gladiator-mk-ii");
    let planes: Vec<u32> = state
        .air_ref()
        .aircraft
        .iter()
        .filter(|(_, a)| a.squadron == squadron)
        .map(|(id, _)| *id)
        .collect();
    state.air_mut().facilities.get_mut(&from).unwrap().level = 0;
    let now = state.air_now_stage();
    let mut events = Vec::new();
    state.air_crash_land(data(), Side::Cw, &squadron, &planes, &mut events);
    let air = state.air_ref();
    let down: Vec<_> = planes
        .iter()
        .map(|id| &air.aircraft[id])
        .filter(|a| a.condition == Condition::Down)
        .collect();
    assert!(!down.is_empty());
    assert!(down.iter().all(|a| a.facility != from));
    assert!(air.recovering.iter().all(|r| r.until == now + 3));
}

/// 38.45: a bomb load is gone after an emergency flight.
#[test]
fn an_emergency_flight_drops_its_bombs_38_45() {
    let (squadron, from) = squadron_of(&game(1), "aircraft:it:s-m-79-sparviero");
    let dropped = (0..20).any(|seed| {
        let mut state = game(seed);
        for a in state.air_mut().aircraft.values_mut() {
            if a.squadron == squadron {
                a.facility.clone_from(&from);
                (a.fuelled, a.armed, a.refitted) = (true, true, true);
            }
        }
        let mut events = Vec::new();
        state.air_emergency_flight(data(), &from, Side::Axis, &mut events);
        let escaped: Vec<_> = state
            .air_ref()
            .aircraft
            .values()
            .filter(|a| a.squadron == squadron && a.facility != from)
            .collect();
        assert!(escaped.iter().all(|a| !a.armed));
        !escaped.is_empty()
    });
    assert!(dropped);
}

/// 40.61: each plane strafes one battalion, and the losses come from it.
#[test]
fn a_strafing_roll_is_taken_from_one_battalion_40_61() {
    let base = game(1);
    let (squadron, _) = squadron_of(&base, "aircraft:it:c-r-42-falco");
    let infantry: Vec<_> = base
        .pieces
        .values()
        .filter(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe >= 4)
        .filter(|p| base.class_of(data(), p) == crate::combat::strength::Class::Infantry)
        .map(|p| p.id.clone())
        .take(2)
        .collect();
    assert_eq!(infantry.len(), 2);
    let at = super::tests::hex("C4131");
    let mut hit = false;
    for seed in 0..40 {
        let mut state = game(seed);
        state
            .pieces
            .retain(|id, p| infantry.contains(id) || p.hex() != Some(&at));
        for id in &infantry {
            let p = state.pieces.get_mut(id).unwrap();
            p.location = Location::Hex(at.clone());
            p.hidden = false;
        }
        let planes: Vec<u32> = state
            .air_ref()
            .aircraft
            .iter()
            .filter(|(_, a)| a.squadron == squadron)
            .map(|(id, _)| *id)
            .collect();
        let before: Vec<u32> = infantry
            .iter()
            .map(|id| u32::from(state.pieces[id].toe))
            .collect();
        let flight = mission::Flight {
            side: Side::Axis,
            squadron: squadron.clone(),
            from: "tripoli".into(),
            planes,
            pilots: Default::default(),
            mission: Mission::Strafe {
                target: StrafeTarget::Infantry { hex: at.clone() },
            },
            to: Some(at.clone()),
            night: false,
            scrambled: false,
            fought: false,
        };
        let mut events = Vec::new();
        state.air_attacks(data(), &[flight], &Default::default(), &mut events);
        let damaged = infantry
            .iter()
            .zip(&before)
            .filter(|(id, was)| u32::from(state.pieces[*id].toe) < **was)
            .count();
        assert!(damaged <= 1, "seed {seed}");
        hit |= damaged == 1;
    }
    assert!(hit);
}

/// 45.62: a strafed plane may be repaired and fly a Game-Turn later.
#[test]
fn some_strafed_planes_are_repaired_45_62() {
    let mut state = game(1);
    let (_, from) = squadron_of(&state, "aircraft:it:s-m-79-sparviero");
    let now = state.air_now_stage();
    // Off the map the fuel is there for the asking.
    for a in state.air_mut().aircraft.values_mut() {
        if a.facility == from {
            a.facility = "tripoli".into();
        }
    }
    state.air_strafe_grounded(data(), "tripoli", 60, &Default::default());
    let air = state.air_ref();
    let at = |c: Condition| {
        air.aircraft
            .values()
            .filter(|a| a.facility == "tripoli" && a.condition == c)
            .collect::<Vec<_>>()
    };
    let (down, gone) = (at(Condition::Down), at(Condition::Destroyed));
    assert!(!down.is_empty() && down.len() < gone.len());
    assert!(down.iter().all(|a| a.until == now + 3));
}

/// 35.11, 34.73: SGSU counters are on the map for both sides to see, and
/// the enemy sees what classes of plane are over a hex.
#[test]
fn the_enemy_sees_ground_crew_counters_and_plane_classes_35_11_34_73() {
    let mut state = game(1);
    let view = view::view(&state, data(), Some(Side::Axis), false);
    let seen = view["enemy_sgsus"].as_array().unwrap();
    assert!(!seen.is_empty());
    for g in seen {
        let keys: Vec<&String> = g.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["hex", "side"]);
        assert_eq!(g["side"], "cw");
    }
    let (squadron, from) = squadron_of(&state, "aircraft:cw:gladiator-mk-ii");
    let plane = *state
        .air_ref()
        .aircraft
        .iter()
        .find(|(_, a)| a.squadron == squadron)
        .unwrap()
        .0;
    let at = super::tests::hex("D3714");
    state.air_mut().sky = Some(combat::Sky {
        flights: vec![mission::Flight {
            side: Side::Cw,
            squadron,
            from,
            planes: vec![plane],
            pilots: Default::default(),
            mission: Mission::Cap {
                hex: at.clone(),
                offensive: false,
            },
            to: Some(at),
            night: false,
            scrambled: false,
            fought: false,
        }],
        ..Default::default()
    });
    let view = view::view(&state, data(), Some(Side::Axis), false);
    assert_eq!(
        view["contacts"][0]["classes"],
        serde_json::json!(["fighter"])
    );
}
