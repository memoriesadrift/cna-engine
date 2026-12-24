//! Targets on the ground slices 1 and 2 left out: ports and harbour mines,
//! roads and railways, and their repair.

use super::tests::{a_sortie, at_missions, data, game, hex};
use super::*;
use crate::order::Order;
use cna_data::map::HexsideFeature;

/// Commits `sorties` for `side` and nothing for the other; the events.
pub(super) fn fly(state: &mut GameState, side: Side, sorties: Vec<Sortie>) -> Vec<Event> {
    let mut events = Vec::new();
    while matches!(state.pending, Some(Pending::Air { .. })) {
        let player = state.to_act().unwrap();
        let order = match state.pending {
            Some(Pending::Air {
                step: AirStep::Missions,
                ..
            }) if player == side => Order::Air(AirOrder::Fly {
                sorties: sorties.clone(),
            }),
            Some(Pending::Air {
                step: AirStep::Maintenance,
                ..
            }) => break,
            _ => Order::Pass,
        };
        events.extend(state.apply(data(), player, order).unwrap());
    }
    events
}

/// A copy of `state` whose dice fall differently.
pub(super) fn reseeded(state: &GameState, rolls: u64) -> GameState {
    let mut state = state.clone();
    for _ in 0..rolls {
        state.rng.d6();
    }
    state
}

/// Fair weather, with the Italians' A4829 field moved up to Mersa
/// Matruh's doorstep: nothing of theirs reaches it from where it is.
fn forward() -> GameState {
    let mut state = at_missions(4);
    state.air_mut().facilities.get_mut("A4829").unwrap().at = Site::Hex(hex("D3613"));
    state.weather = crate::state::Weather::Normal;
    state
}

/// The first hexside of `h` carrying `feature`, as this game sees it.
fn linked(state: &GameState, h: &HexId, feature: HexsideFeature) -> Option<HexId> {
    data().map.neighbours(h).into_iter().find(|n| {
        state
            .hexside(data(), h, n)
            .is_some_and(|hs| hs.has(feature))
    })
}

#[test]
fn every_printed_facility_is_in_the_set_up_60_5() {
    let state = game(1);
    let air = state.air_ref();
    let on_map = |side: Side| {
        air.facilities
            .values()
            .filter(|f| f.side == side && f.at.hex().is_some())
            .count()
    };
    // 60.5 as printed: 8 Libyan airfields, 16 strips, a basin and an
    // alighting area; 8 Egyptian airfields, 15 strips and a basin.
    assert_eq!(on_map(Side::Axis), 26);
    assert_eq!(on_map(Side::Cw), 24);
    for id in [
        "abu-seier",
        "deversoir",
        "fayid",
        "ismailia",
        "kabrit",
        "port-said",
    ] {
        assert_eq!(air.facilities[id].side, Side::Cw, "{id}");
    }
    for id in ["tunis", "gabes", "tripoli", "tripolitania"] {
        assert_eq!(air.facilities[id].side, Side::Axis, "{id}");
    }
}

#[test]
fn a_cut_road_counts_as_track_24_52() {
    let mut state = game(1);
    let at = hex("C4807"); // Tobruk, on the Via Balbia
    let to = linked(&state, &at, HexsideFeature::Road).expect("a road from Tobruk");
    state.air_mut().roads_cut.insert(at.clone());
    let hs = state.hexside(data(), &at, &to).unwrap();
    assert!(!hs.has(HexsideFeature::Road) && hs.has(HexsideFeature::Track));
    // From the other side too.
    let back = state.hexside(data(), &to, &at).unwrap();
    assert!(!back.has(HexsideFeature::Road));
}

#[test]
fn a_road_and_a_railway_are_bombed_on_their_rows_41_38() {
    let mut done = [false, false];
    let base = forward();
    let raids = [
        BombTarget::Road { hex: hex("C4807") },
        BombTarget::Railway { hex: hex("D3714") },
    ]
    .map(|target| {
        let mission = Mission::Bomb { target };
        a_sortie(&base, Side::Axis, mission, 6).expect("a raid")
    });
    for seed in 0..30 {
        for (i, s) in raids.iter().enumerate() {
            let mut state = reseeded(&base, seed);
            let events = fly(&mut state, Side::Axis, vec![s.clone()]);
            let destroyed = events.iter().any(|e| {
                matches!(e, Event::Air(AirEvent::Bombed { result, .. }) if result == "destroyed")
            });
            let cut = if i == 0 {
                state.air_ref().roads_cut.contains(&hex("C4807"))
            } else {
                state.air_ref().rail_cut.contains(&hex("D3714"))
            };
            assert_eq!(cut, destroyed);
            done[i] |= cut;
        }
    }
    assert_eq!(done, [true, true]);
}

#[test]
fn a_hex_with_no_road_is_no_road_target_41_38() {
    let state = at_missions(4);
    let err = state
        .air_target(
            data(),
            Side::Axis,
            &Mission::Bomb {
                target: BombTarget::Road { hex: hex("C0127") },
            },
        )
        .unwrap_err();
    assert_eq!(err.case, "41.38");
}

#[test]
fn a_cut_railway_stops_the_trains_west_of_it_24_6() {
    let mut state = game(1);
    let line = state.railway(data());
    let before = state.open_line(&line);
    state
        .air_mut()
        .rail_cut
        .insert(line[line.len() / 2].clone());
    assert!(state.open_line(&line) > before);
}

#[test]
fn port_raids_and_mines_are_recorded_and_recover_41_39_55_18() {
    let (mut lowered, mut mined) = (false, false);
    let base = forward();
    // Italian raids want an enemy port: Mersa Matruh.
    let port = hex("D3714");
    let raids = [
        BombTarget::Port { hex: port.clone() },
        BombTarget::Mine { hex: port.clone() },
    ]
    .map(|target| {
        let mission = Mission::Bomb { target };
        a_sortie(&base, Side::Axis, mission, 6).expect("a raid")
    });
    for seed in 0..40 {
        for s in &raids {
            let mut state = reseeded(&base, seed);
            fly(&mut state, Side::Axis, vec![s.clone()]);
            let p = state
                .air_ref()
                .ports
                .get(&port)
                .cloned()
                .unwrap_or_default();
            lowered |= p.lost > 0;
            mined |= p.mines > 0;
            assert!(p.lost <= 6 && p.mines <= 2, "{p:?}");
            // 55.18: a level back in a stage it is not bombed; mines stay.
            state.air_start_stage();
            state.air_start_stage();
            let after = state
                .air_ref()
                .ports
                .get(&port)
                .cloned()
                .unwrap_or_default();
            assert_eq!(after.lost, p.lost.saturating_sub(1));
            assert_eq!(after.mines, p.mines);
        }
    }
    assert!(lowered && mined, "{lowered} {mined}");
}

#[test]
fn strafing_a_port_only_adds_to_a_bombing_raid_40_66() {
    let state = at_missions(4);
    let strafe = Mission::Strafe {
        target: StrafeTarget::Port { hex: hex("D3714") },
    };
    let alone = state.air.iter().next().and_then(|air| {
        air.aircraft.values().find_map(|a| {
            let s = Sortie {
                squadron: a.squadron.clone(),
                from: a.facility.clone(),
                count: 1,
                mission: strafe.clone(),
                night: false,
            };
            match state.plan_flights(data(), Side::Axis, &[s]) {
                Err(e) if e.case == "40.66" => Some(e),
                _ => None,
            }
        })
    });
    assert!(alone.is_some(), "strafing alone is refused");
}

#[test]
fn an_engineer_or_battalion_rebuilds_a_bombed_road_24_53() {
    let mut state = game(1);
    let id = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && state.infantry_battalion(data(), p) && p.hex().is_some())
        .expect("a battalion on the map")
        .id
        .clone();
    let at = state.pieces[&id].hex().unwrap().clone();
    state.air_mut().roads_cut.insert(at.clone());
    state.clock.phase = crate::clock::Phase::Organisation;
    state.pending = None;
    state
        .build(
            data(),
            Side::Cw,
            crate::construction::Item::RepairRoad,
            &at,
            std::slice::from_ref(&id),
        )
        .unwrap();
    let mut events = Vec::new();
    state.count_construction(data(), &mut events);
    assert!(!state.air_ref().roads_cut.contains(&at), "{events:?}");
    let _ = Order::Pass;
}

#[test]
fn a_raid_that_takes_no_level_lets_the_port_recover_55_18() {
    let mut state = forward();
    let port = hex("D3714");
    state.air_damage_port(data(), &port, 1);
    state.air_mut().recover_ports();
    assert_eq!(state.air_ref().ports[&port].lost, 1);
    state.air_damage_port(data(), &port, 0);
    state.air_mut().recover_ports();
    assert_eq!(state.air_ref().ports[&port].lost, 0);
}
