//! Air reinforcements and withdrawals (34.8).

use super::tests::{conserved, data, game};
use super::*;
use crate::clock::Phase;
use crate::data::Data;

/// A game standing in `turn`'s first Naval Convoy Arrival Phase.
fn at_turn(turn: u8) -> GameState {
    let mut state = game(1);
    state.clock.game_turn = turn;
    state.clock.stage = 1;
    state.clock.phase = Phase::Arrival;
    state
}

fn arrivals(state: &mut GameState) -> Vec<Event> {
    let mut events = Vec::new();
    state.air_reinforce(data(), &mut events);
    events
}

fn count(state: &GameState, type_id: &str) -> usize {
    state
        .air_ref()
        .aircraft
        .values()
        .filter(|a| a.type_id == type_id && a.condition == Condition::Active)
        .count()
}

/// Takes eight Commonwealth ground crews away, leaving room to call more.
fn drop_crews(state: &mut GameState) {
    let ids: Vec<String> = state
        .air_ref()
        .sgsus
        .iter()
        .filter(|(_, g)| g.side == Side::Cw)
        .map(|(id, _)| id.clone())
        .take(8)
        .collect();
    for id in ids {
        state.air_mut().sgsus.remove(&id);
    }
}

const FULMAR: &str = "aircraft:cw:fulmar-mk-ii";
const BA65: &str = "aircraft:it:ba-65";

#[test]
fn the_scheduled_planes_arrive_once_at_receiving_bases_34_84_34_81() {
    let mut state = at_turn(2);
    let start = conserved(&state);
    let (fulmars, ba65) = (count(&state, FULMAR), count(&state, BA65));
    let events = arrivals(&mut state);
    assert_eq!(count(&state, FULMAR), fulmars + 3);
    assert_eq!(count(&state, BA65), ba65 + 12);
    assert_eq!(conserved(&state), start);
    state.air_check().unwrap();
    for e in &events {
        match e {
            Event::Air(AirEvent::Reinforced { side, facility, .. }) => {
                let at = &state.air_ref().facilities[facility].at;
                assert!(*side != Side::Axis || at.hex().is_none(), "{facility}");
            }
            Event::Air(a) => assert!(!a.is_public(), "{a:?}"),
            _ => {}
        }
    }
    // Once a Game-Turn.
    assert!(arrivals(&mut state).is_empty());
}

#[test]
fn a_month_s_planes_are_spread_over_its_game_turns_34_84() {
    let base = count(&game(1), BA65);
    let mut state = at_turn(3);
    for (turn, landed) in [(3, 3), (4, 6), (5, 9), (6, 12)] {
        state.clock.game_turn = turn;
        arrivals(&mut state);
        assert_eq!(count(&state, BA65), base + landed, "GT{turn}");
    }
}

#[test]
fn only_a_tenth_of_a_month_may_go_to_malta_34_81() {
    let mut state = at_turn(3);
    state
        .air_now(
            data(),
            Side::Cw,
            &AirOrder::ArrivalBase {
                facility: Some("luqa".into()),
            },
        )
        .unwrap();
    let malta = |state: &GameState| {
        state
            .air_ref()
            .aircraft
            .values()
            .filter(|a| a.facility == "luqa")
            .count()
    };
    let before = malta(&state);
    arrivals(&mut state);
    // 30 Blenheims and 6 Skuas: three at most.
    let sent = malta(&state) - before;
    assert!((1..=3).contains(&sent), "{sent}");
    assert!(
        state
            .air_now(
                data(),
                Side::Axis,
                &AirOrder::ArrivalBase {
                    facility: Some("luqa".into())
                }
            )
            .is_err()
    );
}

#[test]
fn a_withdrawal_takes_a_whole_patrolling_squadron_and_its_pilots_34_85() {
    let mut state = at_turn(3);
    let start = conserved(&state);
    let events = arrivals(&mut state);
    let gone: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Air(AirEvent::Withdrawn {
                squadron, planes, ..
            }) => Some((squadron.clone(), *planes)),
            _ => None,
        })
        .collect();
    assert!(gone.iter().map(|g| g.1).sum::<u32>() >= 12, "{gone:?}");
    assert_eq!(conserved(&state), start);
    state.air_check().unwrap();
}

#[test]
fn the_squadron_the_owner_names_goes_first_34_85() {
    let mut state = at_turn(3);
    // The last Commonwealth squadron of twelve patrol planes, sent back to
    // a field on map section E.
    let air = state.air_ref();
    let named = air
        .squadrons
        .keys()
        .rfind(|id| {
            let planes: Vec<_> = air
                .aircraft
                .values()
                .filter(|a| &a.squadron == *id)
                .collect();
            air.squadrons[*id].side == Side::Cw
                && planes.len() >= 12
                && planes.iter().all(|a| data().air.types[&a.type_id].can.cap)
        })
        .cloned()
        .unwrap();
    let field = air
        .facilities
        .iter()
        .find(|(_, f)| f.name == "Abbassia")
        .map(|(id, _)| id.clone())
        .unwrap();
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == named {
            a.facility.clone_from(&field);
        }
    }
    state
        .air_now(
            data(),
            Side::Cw,
            &AirOrder::NominateWithdrawal {
                squadrons: [named.clone()].into(),
            },
        )
        .unwrap();
    arrivals(&mut state);
    assert!(
        !state
            .air_ref()
            .aircraft
            .values()
            .any(|a| a.squadron == named && a.condition == Condition::Active)
    );
}

#[test]
fn ground_crews_are_limited_by_the_planes_on_the_map_34_82() {
    let mut state = at_turn(2);
    // Alexandria's west hex: an airfield in a receiving city.
    let cairo = "E3613".to_owned();
    drop_crews(&mut state);
    let order = AirOrder::CallSgsu {
        facility: cairo.clone(),
    };
    // At most one crew for twelve planes on the map, and two over.
    let mut called = 0;
    while state.air_now(data(), Side::Cw, &order).is_ok() {
        called += 1;
        assert!(called < 10);
    }
    assert!(called > 0, "there is room for some");
    arrivals(&mut state);
    let air = state.air_ref();
    let crews = air.sgsus.values().filter(|g| g.side == Side::Cw).count();
    let planes = air
        .aircraft
        .values()
        .filter(|a| {
            air.squadrons[&a.squadron].side == Side::Cw
                && air.facilities[&a.facility].at.hex().is_some()
        })
        .count();
    assert!(crews <= planes.div_ceil(12) + 2, "{crews} for {planes}");
}

#[test]
fn pilots_arrive_at_the_start_of_a_month_34_83() {
    // Game-Turn 11 is December 1940, the first week.
    assert!(data().calendar.starts_month(11));
    let mut state = at_turn(11);
    let mut arrived = 0;
    for seed in 0..6 {
        let mut one = super::tests_ground::reseeded(&state, seed);
        let start = conserved(&one);
        arrivals(&mut one);
        assert_eq!(conserved(&one), start);
        arrived += one.air_ref().pilots_arrived;
    }
    assert!(arrived > 0);
    state.clock.game_turn = 2;
    arrivals(&mut state);
    assert_eq!(state.air_ref().pilots_arrived, 0);
}

#[test]
fn a_withdrawal_with_no_eligible_planes_stays_due_34_85() {
    let mut state = at_turn(3);
    // Every Commonwealth plane forward, off map section E.
    let field = "abbassia";
    let id = state
        .air_ref()
        .facilities
        .iter()
        .find(|(_, f)| f.name.eq_ignore_ascii_case(field))
        .map(|(id, _)| id.clone())
        .unwrap();
    let home = state.air_ref().facilities[&id].at.clone();
    let air = state.air_mut();
    for a in air.aircraft.values_mut() {
        if air.squadrons[&a.squadron].side == Side::Cw {
            a.facility.clone_from(&id);
        }
    }
    air.facilities.get_mut(&id).unwrap().at =
        Site::Hex(cna_data::map::HexId::parse("C4020").unwrap());
    let taken = |events: &[Event]| -> u32 {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Air(AirEvent::Withdrawn { planes, .. }) => Some(*planes),
                _ => None,
            })
            .sum()
    };
    assert_eq!(taken(&arrivals(&mut state)), 0);
    // What is owed is the Commonwealth's to know.
    let view = |side| crate::air::view::view(&state, data(), Some(side), false).to_string();
    assert!(view(Side::Cw).contains("\"owed\":[{"), "{}", view(Side::Cw));
    assert!(view(Side::Axis).contains("\"owed\":[]"));
    // Back in reach at the next arrival phase: they go.
    state.air_mut().facilities.get_mut(&id).unwrap().at = home;
    state.clock.stage = 2;
    assert!(taken(&arrivals(&mut state)) >= 12);
    state.clock.stage = 3;
    assert_eq!(taken(&arrivals(&mut state)), 0);
    state.air_check().unwrap();
}

#[test]
fn no_plane_lands_at_a_full_off_map_base_34_81_b() {
    let mut state = at_turn(2);
    let base = data()
        .air
        .off_map
        .commonwealth_bases
        .iter()
        .map(|b| b.id.clone())
        .find(|b| {
            b != "ethiopia"
                && state
                    .air_ref()
                    .facilities
                    .get(b)
                    .is_some_and(|f| f.level > 0 && !f.kind.takes_flying_boats())
        })
        .expect("an off-map base");
    // One squadron of another type fills it.
    let other = state
        .air_ref()
        .aircraft
        .values()
        .find(|a| {
            state.air_ref().squadrons[&a.squadron].side == Side::Cw && a.type_id != FULMAR
        })
        .map(|a| a.squadron.clone())
        .unwrap();
    let air = state.air_mut();
    for a in air.aircraft.values_mut() {
        if a.facility == base {
            a.condition = Condition::Withdrawn;
        }
    }
    for a in air.aircraft.values_mut() {
        if a.squadron == other {
            a.facility.clone_from(&base);
        }
    }
    air.facilities.get_mut(&base).unwrap().level = 1;
    air.arrival_base.insert(Side::Cw, base.clone());
    let at_base = |s: &GameState| {
        s.air_ref()
            .aircraft
            .values()
            .filter(|a| a.facility == base && a.condition == Condition::Active)
            .count()
    };
    let (before, fulmars) = (at_base(&state), count(&state, FULMAR));
    arrivals(&mut state);
    assert_eq!(at_base(&state), before);
    assert_eq!(count(&state, FULMAR), fulmars + 3, "they land elsewhere");
}

#[test]
fn a_ground_crew_called_arrives_in_the_arrival_phase_34_82() {
    let mut state = at_turn(2);
    state.clock.phase = Phase::Organisation;
    // Alexandria's west hex: an airfield in a receiving city.
    let cairo = "E3613".to_owned();
    drop_crews(&mut state);
    let crews = |s: &GameState| s.air_ref().sgsus.len();
    let before = crews(&state);
    let order = AirOrder::CallSgsu {
        facility: cairo.clone(),
    };
    state.air_now(data(), Side::Cw, &order).unwrap();
    assert_eq!(crews(&state), before, "not until the arrival phase");
    let view = |side| crate::air::view::view(&state, data(), Some(side), false);
    assert_eq!(view(Side::Cw)["called"].as_array().unwrap().len(), 1);
    assert!(view(Side::Axis)["called"].as_array().unwrap().is_empty());
    // A later stage of the Game-Turn serves as well as its first.
    state.clock.phase = Phase::Arrival;
    state.clock.stage = 2;
    let events = arrivals(&mut state);
    assert_eq!(crews(&state), before + 1);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Air(AirEvent::SgsuArrived { facility, .. }) if *facility == cairo
    )));
    assert!(arrivals(&mut state).is_empty(), "once");
}

#[test]
fn the_desert_fox_campaign_reads_the_campaign_game_s_malta_row_44_41() {
    let data = Data::load("desert-fox-campaign").unwrap();
    let state = GameState::with_modules(&data, 1, super::tests::modules()).unwrap();
    for level in 1..=4 {
        state.air_check_level(&data, level).unwrap();
    }
}
