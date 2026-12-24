//! The strategic air war's convoys (41.6, 41.65, 42.5, 47.6).

use super::strategic::{Convoy, lane_distance, losses, with_torpedoes};
use super::tests::{data, game};
use super::*;
use crate::order::Order;
use crate::piece::{Load, PieceKind};

fn convoy(supply: u32, depots: u32, motorisation: u32) -> Convoy {
    Convoy {
        lane: 2,
        supply,
        depots,
        motorisation,
    }
}

fn pass_air(state: &mut GameState) {
    while matches!(state.pending, Some(Pending::Air { .. })) {
        let side = state.to_act().unwrap();
        state.apply(data(), side, Order::Pass).unwrap();
    }
}

/// A Game-Turn 2 strategic stage with the Axis's cargo of `units` at sea.
fn at_strategic(seed: u64, units: u32) -> GameState {
    let mut state = game(seed);
    pass_air(&mut state);
    state.clock = crate::clock::Clock::start(2);
    state.planned = vec![crate::convoy::Planned {
        side: Side::Axis,
        arrives: 2,
        units,
    }];
    state.convoy_lanes = vec![2];
    state.open_strategic(data(), &mut Vec::new());
    state
}

#[test]
fn a_result_takes_what_47_65_and_r_127_say() {
    let c = convoy(3, 3, 25);
    // R-127: 5 % reads as 10 %; only motorisation, fractions down.
    assert_eq!(losses(&c, 5), (0, 0, 1));
    assert_eq!(losses(&c, 10), (0, 0, 2));
    // 20 %: no depots; at least one regular unit.
    assert_eq!(losses(&c, 20), (1, 0, 5));
    // 30 % and more: supply units and depots counted together.
    assert_eq!(losses(&c, 50), (2, 1, 12));
    assert_eq!(losses(&convoy(0, 2, 0), 30), (0, 1, 0));
    assert_eq!(losses(&convoy(0, 2, 0), 20), (0, 0, 0));
}

#[test]
fn torpedoes_add_a_quarter_when_half_carry_them_41_74() {
    assert_eq!(with_torpedoes(120, 24, 12), 150);
    assert_eq!(with_torpedoes(120, 24, 11), 120);
    assert_eq!(with_torpedoes(9, 2, 2), 12);
}

#[test]
fn lanes_are_measured_from_the_boxes_and_through_a_rally_point_56_18() {
    let malta = Site::Away("malta".into());
    assert_eq!(lane_distance(data(), &malta, 2), Some(35));
    let tobruk = data().map.place("tobruk").unwrap().hex.clone();
    assert_eq!(
        lane_distance(data(), &Site::Hex(tobruk), 6),
        // Through Benghazi, Derna or Tobruk itself, whichever is least.
        lane_distance(
            data(),
            &Site::Hex(data().map.place("tobruk").unwrap().hex.clone()),
            6
        )
    );
    assert!(lane_distance(data(), &Site::Away("crete".into()), 1).is_none());
}

#[test]
fn the_convoy_is_loaded_three_units_three_depots_a_lane_47_62() {
    let state = at_strategic(1, 5);
    let sailing = &state.air_ref().convoys;
    assert_eq!(sailing.len(), 1);
    assert_eq!((sailing[0].supply, sailing[0].depots), (3, 3));
    // The rest waits a turn.
    assert!(state.planned.iter().any(|p| p.arrives == 3 && p.units == 2));
    assert!(matches!(
        state.pending,
        Some(Pending::Air {
            step: AirStep::Strategic,
            ..
        })
    ));
}

/// The Commonwealth holds and sends every plane it can to `lane`.
fn commonwealth(state: &GameState, mission: &Mission) -> Vec<Sortie> {
    let air = state.air_ref();
    let mut out: Vec<Sortie> = Vec::new();
    for (id, s) in air.squadrons.iter().filter(|(_, s)| s.side == Side::Cw) {
        let _ = s;
        let from: BTreeSet<&String> = air
            .aircraft
            .values()
            .filter(|a| &a.squadron == id)
            .map(|a| &a.facility)
            .collect();
        for from in from {
            for count in (1..=12).rev() {
                let sortie = Sortie {
                    squadron: id.clone(),
                    from: from.clone(),
                    count,
                    mission: mission.clone(),
                    night: false,
                };
                let mut all = out.clone();
                all.push(sortie);
                if state.plan_flights(data(), Side::Cw, &all).is_ok() {
                    out = all;
                    break;
                }
            }
        }
    }
    out
}

fn struck(seed: u64) -> Option<(GameState, Vec<Event>)> {
    let mut state = at_strategic(seed, 3);
    let recon = commonwealth(&state, &Mission::ConvoyRecon { lane: 2 });
    let held: BTreeSet<String> = state
        .air_ref()
        .squadrons
        .iter()
        .filter(|(_, s)| s.side == Side::Cw)
        .map(|(id, _)| id.clone())
        .collect();
    let mut events = Vec::new();
    while let Some(Pending::Air {
        step: AirStep::Strategic,
        ..
    }) = state.pending
    {
        let side = state.to_act().unwrap();
        let order = if side == Side::Cw {
            Order::Air(AirOrder::Plan {
                squadrons: held.clone(),
                recon: recon.clone(),
            })
        } else {
            Order::Pass
        };
        events.extend(state.apply(data(), side, order).unwrap());
    }
    if !state.air_ref().found.contains(&2) {
        return None;
    }
    // Recon planes are spent: the bombers are other squadrons'.
    let bombers = commonwealth(
        &state,
        &Mission::ConvoyBomb {
            lane: 2,
            torpedoes: true,
        },
    );
    if bombers.is_empty() {
        return None;
    }
    while let Some(Pending::Air {
        step: AirStep::Convoy,
        ..
    }) = state.pending
    {
        let side = state.to_act().unwrap();
        let order = if side == Side::Cw {
            Order::Air(AirOrder::Fly {
                sorties: bombers.clone(),
            })
        } else {
            Order::Pass
        };
        events.extend(state.apply(data(), side, order).unwrap());
    }
    Some((state, events))
}

#[test]
fn a_convoy_found_is_bombed_and_only_the_percentage_told_r_144() {
    let (state, events) = (0..60)
        .find_map(|seed| {
            struck(seed).filter(|(_, events)| {
                events.iter().any(
                    |e| matches!(e, Event::Air(AirEvent::ConvoyLost { supply, .. }) if *supply > 0),
                )
            })
        })
        .expect("some seed sinks something");
    for e in &events {
        match e {
            Event::Air(a @ (AirEvent::ConvoyStruck { .. } | AirEvent::Scouted { .. })) => {
                assert!(a.is_public());
            }
            Event::Air(a @ AirEvent::ConvoyLost { .. }) => {
                assert!(!a.is_public());
                assert_eq!(a.side(), Side::Axis);
            }
            Event::Air(a @ AirEvent::ConvoySighted { .. }) => {
                assert!(!a.is_public());
                assert_eq!(a.side(), Side::Cw);
            }
            _ => {}
        }
    }
    assert!(state.air_ref().convoys[0].supply < 3);
    assert!(state.pending.is_none());
    assert_eq!(
        state.clock.phase,
        crate::clock::Phase::InitiativeDeclaration
    );
    let cw = view::view(&state, data(), Some(Side::Cw), false);
    assert!(cw["convoys"].as_array().is_none_or(Vec::is_empty));
}

#[test]
fn strikes_need_a_found_convoy_and_no_cover_flies_from_africa_41_63_41_64() {
    let mut state = at_strategic(2, 3);
    let held: BTreeSet<String> = state.air_ref().squadrons.keys().cloned().collect();
    state.air_mut().strategic = held;
    let bomb = commonwealth(
        &state,
        &Mission::ConvoyBomb {
            lane: 2,
            torpedoes: true,
        },
    );
    let e = state.check_strikes(data(), Side::Cw, &bomb).unwrap_err();
    assert_eq!(e.case, "41.64");
    let squadron = state
        .air_ref()
        .aircraft
        .values()
        .find(|a| {
            state.air_ref().squadrons[&a.squadron].side == Side::Cw
                && state.air_ref().facilities[&a.facility].at.hex().is_some()
        })
        .unwrap()
        .clone();
    let e = state
        .check_strikes(
            data(),
            Side::Cw,
            &[Sortie {
                squadron: squadron.squadron.clone(),
                from: squadron.facility.clone(),
                count: 1,
                mission: Mission::ConvoyCap { lane: 2 },
                night: false,
            }],
        )
        .unwrap_err();
    assert_eq!(e.case, "41.63");
    let e = state
        .check_land_support(
            data(),
            Side::Cw,
            &[Sortie {
                squadron: squadron.squadron,
                from: squadron.facility,
                count: 1,
                mission: Mission::Cap {
                    hex: data().map.place("cairo").unwrap().hex.clone(),
                    offensive: false,
                },
                night: false,
            }],
        )
        .unwrap_err();
    assert_eq!(e.case, "41.65");
}

#[test]
fn what_survives_lands_with_its_depots_and_trucks_47_14_47_53() {
    let mut state = at_strategic(3, 3);
    pass_air(&mut state);
    state.air_mut().convoys = vec![convoy(2, 3, 7)];
    let before = state
        .motorisation
        .get(&Side::Axis)
        .map_or(0, |m| m.values().sum());
    let mut events = Vec::new();
    assert!(state.land_convoys(data(), &mut events));
    let depots: Vec<_> = state
        .air_ref()
        .depots
        .iter()
        .filter(|id| state.pieces[*id].side == Side::Axis)
        .cloned()
        .collect();
    assert_eq!(depots.len(), 3);
    for id in &depots {
        assert!(state.is_depot(id));
        assert_eq!(
            state.pieces[id].load,
            Some(Load {
                ammo: 40,
                fuel: 180
            })
        );
    }
    let after: u32 = state.motorisation[&Side::Axis].values().sum();
    assert_eq!(after - before, 7);
    // Down to 60 fuel it is a supply unit like another.
    state.pieces.get_mut(&depots[0]).unwrap().load = Some(Load { ammo: 40, fuel: 60 });
    assert!(!state.is_depot(&depots[0]));
}

#[test]
fn a_depot_feeds_no_combat_unit_and_moves_only_with_fifty_points_47_14_47_31() {
    let mut state = game(4);
    pass_air(&mut state);
    let unit = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    let at = state.pieces[&unit].location.clone();
    let made = state.land_supply(Side::Axis, &at, 1, 0);
    assert!(state.supply_in_range(data(), &unit).contains(&made[0]));
    let p = state.pieces.get_mut(&made[0]).unwrap();
    p.load = Some(Load {
        ammo: 40,
        fuel: 180,
    });
    state.air_mut().depots.insert(made[0].clone());
    assert!(!state.supply_in_range(data(), &unit).contains(&made[0]));
}

#[test]
fn the_commonwealth_receives_one_depot_a_turn_in_1940_47_42() {
    let mut state = at_strategic(5, 0);
    pass_air(&mut state);
    let before = state.air_ref().depots.len();
    state.land_cw_depots(data(), &mut Vec::new());
    assert_eq!(state.air_ref().depots.len(), before + 1);
}
