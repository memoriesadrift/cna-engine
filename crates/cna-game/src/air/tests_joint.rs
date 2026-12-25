//! The Air Game with the Logistics Game, each test citing its case.

use super::tests::{conserved, data, step};
use super::*;
use crate::event::Event;
use crate::log::replay;
use crate::logistics::{Consignment, Shipment, Stock, Supply, TruckPoints};
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::test_support::auto_place;
use crate::view::{Aliases, events_for, view_for};
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;
use std::collections::BTreeSet;

fn joint() -> Modules {
    let mut m = Modules::LOGISTICS;
    m.air_game = true;
    m
}

fn game(seed: u64) -> GameState {
    let mut state = GameState::with_modules(data(), seed, joint()).unwrap();
    auto_place(data(), &mut state);
    state
}

fn pass_air(state: &mut GameState) {
    while matches!(state.pending, Some(Pending::Air { .. })) {
        let side = state.to_act().unwrap();
        state.apply(data(), side, Order::Pass).unwrap();
    }
}

/// A squadron of `side` of one `class` standing whole at an on-map field.
fn a_squadron(state: &GameState, side: Side, class: AircraftClass) -> (String, String, Vec<u32>) {
    let air = state.air_ref();
    air.aircraft
        .values()
        .filter(|a| {
            air.squadrons[&a.squadron].side == side
                && air.facilities[&a.facility].at.hex().is_some()
                && data().air.types[&a.type_id].class == class
                && !state.air_unlimited(data(), side, &air.facilities[&a.facility].at)
        })
        .map(|a| {
            let planes = air
                .flyable(&a.squadron, &a.facility)
                .map(|(id, _)| *id)
                .collect();
            (a.squadron.clone(), a.facility.clone(), planes)
        })
        .next()
        .expect("a squadron in the field")
}

/// Leaves exactly `stock` for `facility` to draw on, the books kept.
fn stock_only(state: &mut GameState, facility: &str, stock: Stock) {
    let side = state.air_ref().facilities[facility].side;
    let at = state.air_ref().facilities[facility]
        .at
        .hex()
        .expect("on the map")
        .clone();
    let here = Location::Hex(at);
    let mine: Vec<PieceId> = state
        .pieces
        .values()
        .filter(|p| p.side == side && p.location == here)
        .map(|p| p.id.clone())
        .collect();
    let mut gone = Stock::default();
    for id in &mine {
        if let Some(d) = state.logistics.dumps.get_mut(id) {
            gone.add(std::mem::take(d));
        }
        if let Some(l) = state.logistics.lots.get_mut(id) {
            gone.add(std::mem::take(&mut l.cargo));
        }
    }
    state.ledger_mut(side).lost.add(gone);
    let dump = state.new_dump(side, here);
    state.logistics.dumps.insert(dump, stock);
    state.ledger_mut(side).received.add(stock);
    state.check_logistics(data()).unwrap();
}

/// At side's maintenance step with `squadron` wanting everything.
fn at_maintenance(state: &mut GameState, side: Side, squadron: &str) {
    pass_air(state);
    state.pending = Some(Pending::Air {
        step: AirStep::Maintenance,
        waiting: vec![side],
    });
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == squadron {
            (a.fuelled, a.armed, a.refitted) = (false, false, false);
        }
    }
    state.air_mut().refit_from.values_mut().for_each(|t| {
        (t.game_turn, t.opstage) = (1, 1);
    });
    for f in state.air_mut().facilities.values_mut() {
        f.busy.clear();
    }
}

fn count(state: &GameState, planes: &[u32], f: impl Fn(&Aircraft) -> bool) -> usize {
    planes
        .iter()
        .filter(|id| f(&state.air_ref().aircraft[id]))
        .count()
}

#[test]
fn the_two_games_are_played_together_33_0_48_0() {
    let state = game(3);
    assert!(state.air.is_some());
    state.check_logistics(data()).unwrap();
    state.air_check().unwrap();
    // §47 is off: no supply unit, no depot, no motorisation point, no
    // abstract convoy.
    assert!(
        !state
            .pieces
            .values()
            .any(|p| matches!(p.kind, PieceKind::SupplyUnit | PieceKind::DummySupplyUnit))
    );
    assert!(state.air_ref().depots.is_empty() && state.air_ref().convoys.is_empty());
    assert!(state.motorisation.is_empty() && state.planned.is_empty());
    assert!(state.air_ref().trucks_due.is_empty());
    // Without either supply system it is still refused.
    let mut bare = joint();
    bare.logistics_game = false;
    let err = GameState::with_modules(data(), 1, bare).unwrap_err();
    assert!(err.to_string().contains("33.0"), "{err}");
}

#[test]
fn what_is_listed_at_air_facilities_is_put_there_59_52_35_15() {
    let state = game(3);
    let without = GameState::with_modules(data(), 3, Modules::LOGISTICS).unwrap();
    assert!(state.air_ref().stores_due.is_empty());
    for side in [Side::Axis, Side::Cw] {
        let more = |s: &GameState| {
            let held = s.supply_held(side);
            let trucks: u32 = s
                .logistics
                .lots
                .iter()
                .filter(|(id, _)| s.pieces[*id].side == side)
                .map(|(_, l)| l.trucks.total())
                .sum();
            (held, trucks)
        };
        let (with, extra) = (more(&state), more(&without));
        // The facility trucks: 60 points for the Axis, 55 for the other.
        let listed = if side == Side::Axis { 60 } else { 55 };
        assert_eq!(with.1 - extra.1, listed, "{side} trucks");
        let ammo = if side == Side::Axis { 1200 } else { 200 };
        assert!(with.0.ammo >= extra.0.ammo + ammo, "{side} ammunition");
    }
}

#[test]
fn each_plane_takes_its_fuel_rating_34_17_38_21() {
    let mut state = game(3);
    let (squadron, field, planes) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    let each = state.air_type(data(), planes[0]).fuel;
    assert!(each > 0 && planes.len() > 3);
    at_maintenance(&mut state, Side::Axis, &squadron);
    stock_only(
        &mut state,
        &field,
        Stock {
            fuel: each * 3 + 1,
            ..Stock::default()
        },
    );
    let order = Order::Air(AirOrder::Refuel {
        squadron: squadron.clone(),
    });
    let spent = state.logistics.ledger[&Side::Axis].spent.fuel;
    state.apply(data(), Side::Axis, order.clone()).unwrap();
    assert_eq!(count(&state, &planes, |a| a.fuelled), 3);
    assert_eq!(
        state.logistics.ledger[&Side::Axis].spent.fuel - spent,
        each * 3
    );
    state.check_logistics(data()).unwrap();
    // The one point left fuels nothing, and the refusal says why.
    let err = state.apply(data(), Side::Axis, order).unwrap_err();
    assert_eq!(err.case, "38.24", "{err}");
}

#[test]
fn arming_is_a_point_for_the_squadron_and_one_a_bomber_38_43_38_44() {
    let mut state = game(3);
    let (squadron, field, planes) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    at_maintenance(&mut state, Side::Axis, &squadron);
    stock_only(
        &mut state,
        &field,
        Stock {
            ammo: 4,
            ..Stock::default()
        },
    );
    let order = Order::Air(AirOrder::Arm {
        squadron: squadron.clone(),
    });
    state.apply(data(), Side::Axis, order.clone()).unwrap();
    assert_eq!(count(&state, &planes, |a| a.armed), 3);
    assert_eq!(
        state.air_stock(
            data(),
            Side::Axis,
            &state.air_ref().facilities[&field].at,
            Supply::Ammo
        ),
        0
    );
    let err = state.apply(data(), Side::Axis, order).unwrap_err();
    assert_eq!(err.case, "38.42", "{err}");
}

#[test]
fn a_refit_attempt_takes_a_store_point_38_36_and_a_fed_crew_35_14() {
    let mut state = game(3);
    let (squadron, field, planes) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    at_maintenance(&mut state, Side::Axis, &squadron);
    stock_only(&mut state, &field, Stock::default());
    state.air_mut().unsupplied.clear();
    let order = Order::Air(AirOrder::Refit {
        squadron: squadron.clone(),
    });
    let err = state.apply(data(), Side::Axis, order.clone()).unwrap_err();
    assert_eq!(err.case, "38.36", "{err}");
    stock_only(
        &mut state,
        &field,
        Stock {
            stores: 2,
            ..Stock::default()
        },
    );
    // A crew left short repairs nothing.
    let crews: Vec<String> = state.air_ref().sgsus.keys().cloned().collect();
    state.air_mut().unsupplied = crews.into_iter().collect();
    let err = state.apply(data(), Side::Axis, order.clone()).unwrap_err();
    assert_eq!(err.case, "35.14", "{err}");
    state.air_mut().unsupplied.clear();
    state.apply(data(), Side::Axis, order).unwrap();
    assert!(count(&state, &planes, |a| a.refitted) > 0);
    let at = state.air_ref().facilities[&field].at.clone();
    assert_eq!(state.air_stock(data(), Side::Axis, &at, Supply::Stores), 1);
    state.check_logistics(data()).unwrap();
}

#[test]
fn ground_crews_eat_and_drink_35_14() {
    let mut state = game(3);
    pass_air(&mut state);
    let (_, field, _) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    let crews: Vec<String> = state
        .air_ref()
        .sgsus
        .iter()
        .filter(|(_, g)| g.facility == field)
        .map(|(id, _)| id.clone())
        .collect();
    let n = crews.len() as u32;
    let full = Stock {
        fuel: 100,
        stores: 100,
        water: 100,
        ammo: 0,
    };
    stock_only(&mut state, &field, full);
    let at = state.air_ref().facilities[&field].at.clone();
    let left = |s: &GameState, what| s.air_stock(data(), Side::Axis, &at, what);
    state.clock = crate::clock::Clock::start(2);
    state.air_upkeep(data(), &mut Vec::new());
    assert_eq!(left(&state, Supply::Fuel), 100 - n);
    assert_eq!(left(&state, Supply::Stores), 100 - n);
    assert!(
        state
            .air_ref()
            .unsupplied
            .iter()
            .all(|c| !crews.contains(c))
    );
    state.clock.stage = 2;
    state.air_upkeep(data(), &mut Vec::new());
    assert_eq!(left(&state, Supply::Fuel), 100 - 2 * n);
    assert_eq!(
        left(&state, Supply::Stores),
        100 - n,
        "stores are by the Game-Turn"
    );
    state.check_logistics(data()).unwrap();
    stock_only(&mut state, &field, Stock::default());
    state.air_upkeep(data(), &mut Vec::new());
    assert!(crews.iter().all(|c| state.air_ref().unsupplied.contains(c)));
}

#[test]
fn flak_pays_the_anti_aircraft_rate_a_toe_point_46_14_50_14() {
    let state = game(3);
    let at: Vec<(Side, HexId)> = state
        .pieces
        .values()
        .filter(|p| p.toe > 0)
        .filter_map(|p| Some((p.side, p.hex()?.clone())))
        .collect();
    let (side, h, fire) = at
        .iter()
        .find_map(|(side, h)| {
            let fire = state.air_aa_points(data(), *side, h, false);
            (fire.heavy + fire.light > 0).then(|| (*side, h.clone(), fire))
        })
        .expect("guns somewhere");
    let paid: u32 = fire.draws.iter().map(|d| d.2).sum();
    let toe: u32 = state
        .pieces
        .values()
        .filter(|p| p.side == side && p.hex() == Some(&h))
        .map(|p| p.toe)
        .sum();
    assert!(fire.bill.is_empty(), "no supply unit pays");
    assert!(
        paid > 0 && paid.is_multiple_of(2) && paid <= 2 * toe,
        "{paid}"
    );
}

/// A Game-Turn 2 strategic stage with one Axis consignment in lane 2.
fn at_strategic(seed: u64) -> GameState {
    let mut state = game(seed);
    pass_air(&mut state);
    state.clock = crate::clock::Clock::start(2);
    state.logistics.sea.open.clear();
    state.logistics.sea.afloat = vec![Consignment {
        turn: 2,
        shipment: Shipment {
            stage: 1,
            lane: 2,
            cargo: Stock {
                fuel: 8000,
                ammo: 1001,
                stores: 3000,
                water: 0,
            },
            trucks: TruckPoints::default(),
        },
    }];
    state.open_strategic(data(), &mut Vec::new());
    state
}

/// Flies the Commonwealth's reconnaissance and every bomber at lane 2.
fn struck(seed: u64) -> Option<(GameState, Vec<Event>)> {
    struck_with(seed, true).or_else(|| struck_with(seed, false))
}

fn struck_with(seed: u64, torpedoes: bool) -> Option<(GameState, Vec<Event>)> {
    let mut state = at_strategic(seed);
    assert!(state.air_ref().convoys.is_empty(), "one convoy system");
    let held: BTreeSet<String> = state
        .air_ref()
        .squadrons
        .iter()
        .filter(|(_, s)| s.side == Side::Cw)
        .map(|(id, _)| id.clone())
        .collect();
    state.air_mut().strategic.extend(held);
    state.air_mut().found.insert(2);
    let mut bombers: Vec<Sortie> = Vec::new();
    let air = state.air_ref().clone();
    for (id, s) in air.squadrons.iter().filter(|(_, s)| s.side == Side::Cw) {
        let _ = s;
        for from in air.facilities.keys() {
            for n in (1..=12).rev() {
                let mut all = bombers.clone();
                all.push(Sortie {
                    squadron: id.clone(),
                    from: from.clone(),
                    count: n,
                    mission: Mission::ConvoyBomb { lane: 2, torpedoes },
                    night: false,
                });
                if state.plan_flights(data(), Side::Cw, &all).is_ok() {
                    bombers = all;
                    break;
                }
            }
        }
    }
    if bombers.is_empty() {
        return None;
    }
    state.pending = Some(Pending::Air {
        step: AirStep::Convoy,
        waiting: vec![Side::Cw],
    });
    let events = state
        .apply(
            data(),
            Side::Cw,
            Order::Air(AirOrder::Fly { sorties: bombers }),
        )
        .unwrap();
    Some((state, events))
}

#[test]
fn a_bombed_convoy_loses_its_percentage_of_every_cargo_41_67() {
    let (state, events) = (0..40)
        .find_map(|seed| {
            struck(seed).filter(|(_, e)| {
                e.iter().any(|x| {
                    matches!(x, Event::Air(AirEvent::ConvoyStruck { percent, .. }) if *percent > 0)
                })
            })
        })
        .expect("a hit");
    let percent = events
        .iter()
        .find_map(|e| match e {
            Event::Air(AirEvent::ConvoyStruck { percent, .. }) => Some(*percent),
            _ => None,
        })
        .unwrap();
    let cargo = state.logistics.sea.afloat[0].shipment.cargo;
    let after = |n: u32| n - (n * percent).div_ceil(100);
    assert_eq!(
        (cargo.fuel, cargo.ammo, cargo.stores),
        (after(8000), after(1001), after(3000))
    );
    // 58 and R-032's stand-in do not run.
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::ConvoyCargoBombed { .. }))
    );
    // The percentage is all the Commonwealth learns.
    let aliases = Aliases::new([3; 32]);
    let seen = serde_json::to_string(&events_for(
        &state,
        &aliases,
        &events,
        Some(Side::Cw),
        false,
    ))
    .unwrap();
    assert!(seen.contains("convoy-struck"), "{seen}");
    assert!(!seen.contains("convoy-cargo-lost"), "{seen}");
}

#[test]
fn convoys_land_all_their_fuel_and_no_abstract_losses_fall_58() {
    let mut state = at_strategic(1);
    pass_air(&mut state);
    let mut events = Vec::new();
    assert!(state.supply_arrivals(data(), &mut events));
    let lost = events.iter().find_map(|e| match e {
        Event::CargoLanded { fuel_lost, .. } => Some(*fuel_lost),
        _ => None,
    });
    assert_eq!(lost, Some(0));
    state.check_logistics(data()).unwrap();
}

#[test]
fn bombing_a_port_takes_logistics_capacity_and_mines_lie_in_it_55_18_55_27() {
    let mut state = game(3);
    let at = data().map.place("tobruk").unwrap().hex.clone();
    let before = state.port_level(data(), "tobruk");
    assert!(before > 1);
    state.air_damage_port(data(), &at, 1);
    assert_eq!(state.port_level(data(), "tobruk"), before - 1);
    // Back a level in a stage without bombs (55.18).
    state.air_mut().recover_ports();
    state.air_mut().recover_ports();
    assert_eq!(state.port_level(data(), "tobruk"), before);
    let mut planes: Vec<u32> = state.air_ref().aircraft.keys().copied().collect();
    planes.sort_by_key(|id| std::cmp::Reverse(state.air_type(data(), *id).bomb));
    planes.truncate(60);
    state.air_lay_mines(data(), Side::Cw, &at, &planes, &mut Vec::new());
    let mines = state.logistics.sea.closures["tobruk"].mines;
    assert!(mines > 0);
    state.air_mut().recover_ports();
    assert_eq!(
        state.port_level(data(), "tobruk"),
        before.saturating_sub(mines),
        "mines wait for engineers"
    );
}

#[test]
fn bombed_dumps_and_trucks_lose_real_stocks_41_32_41_35() {
    let mut state = game(3);
    let (_, field, _) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    stock_only(
        &mut state,
        &field,
        Stock {
            fuel: 101,
            ammo: 100,
            stores: 10,
            water: 0,
        },
    );
    let h = state.air_ref().facilities[&field].at.hex().unwrap().clone();
    let at = state.air_ref().facilities[&field].at.clone();
    let left = |s: &GameState, what| s.air_stock(data(), Side::Axis, &at, what);
    let here = Location::Hex(h.clone());
    let trucks = |s: &GameState| -> u32 {
        s.logistics
            .lots
            .iter()
            .filter(|(id, _)| {
                s.pieces[*id].location == here && s.pieces[*id].kind == PieceKind::Convoy
            })
            .map(|(_, l)| l.trucks.total())
            .sum()
    };
    let before = trucks(&state);
    assert!(before >= 3, "the facility's trucks stand there");
    state.air_bomb_dumps(data(), Side::Axis, &h, 30, &mut Vec::new());
    assert_eq!(left(&state, Supply::Fuel), 70);
    assert_eq!(left(&state, Supply::Ammo), 70);
    assert_eq!(trucks(&state), before - 3, "a truck point a ten per cent");
    state.air_destroy_trucks(data(), Side::Axis, &h, 2, false, &mut Vec::new());
    assert_eq!(trucks(&state), before - 5);
    state.settle_logistics(data(), &mut Vec::new());
    state.check_logistics(data()).unwrap();
}

#[test]
fn the_enemy_sees_no_stock_cargo_or_loss_3_61() {
    let (state, events) = (0..40).find_map(struck).expect("a strike");
    let aliases = Aliases::new([3; 32]);
    for side in [Side::Axis, Side::Cw] {
        let v = view_for(&state, data(), &aliases, Some(side), false).unwrap();
        let enemy = state.air_ref().facilities.iter();
        for (id, _) in enemy.filter(|(_, f)| f.side != side) {
            assert!(v["air"]["stocks"].get(id).is_none(), "{side} sees {id}");
        }
        assert_eq!(v["air"]["joint"], true);
        if side == Side::Cw {
            assert_eq!(v["air"]["at_sea"], serde_json::json!([]));
            assert!(
                v["logistics"]["sea"]
                    .get("afloat")
                    .is_none_or(|a| a.as_array().is_some_and(Vec::is_empty))
            );
        }
    }
    // Supplies the Axis's ground crews drew are the Axis's alone.
    let drawn = Event::Air(AirEvent::Drawn {
        side: Side::Axis,
        facility: "A4829".into(),
        stock: Stock {
            fuel: 7,
            ..Stock::default()
        },
    });
    let seen = events_for(&state, &aliases, &[drawn], Some(Side::Cw), false);
    assert!(seen.is_empty(), "{seen:?}");
    let _ = events;
}

/// The books over random play in the air: every supply point is held,
/// spent, lost or captured, and nothing sticks.
#[test]
fn random_joint_play_keeps_the_books_and_replays() {
    for seed in 0..3u64 {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let mut state = game(seed);
        let start = conserved(&state);
        let mut steps = 0;
        while !state.is_over() {
            match &state.pending {
                Some(Pending::ConvoyPlan { .. }) => {
                    let turn = *state.logistics.sea.open.keys().next().expect("open");
                    let shipments = state.suggested_convoys(data(), turn);
                    let side = state.to_act().unwrap();
                    state
                        .apply(data(), side, Order::PlanConvoys { turn, shipments })
                        .unwrap();
                }
                _ => step(&mut state, &mut rng),
            }
            state.air_check().unwrap();
            state
                .check_logistics(data())
                .unwrap_or_else(|e| panic!("seed {seed} at {}: {e}", state.clock));
            assert_eq!(conserved(&state), start, "seed {seed} at {}", state.clock);
            steps += 1;
            assert!(steps < 6000, "seed {seed} does not end: {}", state.clock);
        }
        let again = replay(data(), &state.to_log()).unwrap();
        assert_eq!(again, state, "seed {seed}");
        let drawn = state
            .logistics
            .ledger
            .values()
            .map(|l| l.spent.fuel)
            .sum::<u32>();
        assert!(drawn > 0, "the air drew fuel");
    }
}

#[test]
fn no_supplies_are_railed_over_bombed_line_41_38_54_31() {
    let mut state = game(3);
    pass_air(&mut state);
    state.clock.phase = crate::clock::Phase::Rail;
    state.clock.half = Some(crate::clock::Half::A);
    state.clock.segment = None;
    (state.player_a, state.initiative) = (Some(Side::Cw), Some(Side::Cw));
    state.pending = None;
    let line = state.railway(data());
    let cut = line[line.len() / 2].clone();
    state.air_mut().rail_cut.insert(cut);
    let order = Order::RailSupplies {
        from: line.last().unwrap().clone(),
        to: line[0].clone(),
        supply: Supply::Fuel,
        points: 100,
    };
    let err = state.apply(data(), Side::Cw, order).unwrap_err();
    assert_eq!(err.case, "54.31", "{err}");
    assert!(err.reason.contains("bomb"), "{err}");
}

#[test]
fn a_strafed_plane_s_repair_is_paid_only_if_it_works_45_62() {
    let mut state = game(1);
    let (squadron, facility, planes) = a_squadron(&state, Side::Cw, AircraftClass::Fighter);
    let stock = Stock {
        stores: 100,
        fuel: 100,
        ..Stock::default()
    };
    stock_only(&mut state, &facility, stock);
    state.air_mut().unsupplied.clear();
    assert!(state.air_can_repair(&facility), "a ground crew there");
    state.air_strafe_grounded(data(), &facility, planes.len() as u32, &BTreeSet::new());
    let air = state.air_ref();
    let repaired = air
        .aircraft
        .values()
        .filter(|a| a.condition == Condition::Down)
        .count() as u32;
    let hit = air
        .aircraft
        .values()
        .filter(|a| a.condition == Condition::Destroyed)
        .count() as u32;
    assert!(hit > 0, "{squadron}: no repair failed, try another seed");
    let at = air.facilities[&facility].at.clone();
    for what in [Supply::Stores, Supply::Fuel] {
        assert_eq!(
            state.air_stock(data(), Side::Cw, &at, what),
            100 - repaired,
            "{what:?}"
        );
    }
    state.check_logistics(data()).unwrap();
}

#[test]
fn a_bombed_railway_is_no_pipeline_beyond_the_break_52_25() {
    let mut state = game(1);
    let line = state.railway(data());
    let east = data().map.place("alexandria-west").unwrap().hex.clone();
    let mid = line[line.len() / 2].clone();
    let far = if line[0] == east {
        line[line.len() - 1].clone()
    } else {
        line[0].clone()
    };
    assert!(state.on_pipeline(data(), Side::Cw, &far));
    state.air_mut().rail_cut.insert(mid.clone());
    assert!(!state.on_pipeline(data(), Side::Cw, &mid));
    assert!(!state.on_pipeline(data(), Side::Cw, &far), "cut off");
    assert!(state.on_pipeline(data(), Side::Cw, &east));
}

#[test]
fn a_raid_on_the_port_of_tripoli_takes_efficiency_levels_41_83() {
    let mut state = game(4);
    let full = state.port_level(data(), "tripoli");
    assert!(full > 0);
    assert!(
        state
            .air_box_port_target(data(), Side::Cw, "tripoli")
            .is_ok()
    );
    assert!(
        state
            .air_box_port_target(data(), Side::Cw, "gabes")
            .is_err()
    );
    assert!(
        state
            .air_box_port_target(data(), Side::Axis, "tripoli")
            .is_err()
    );
    state.air_damage_box_port(data(), "tripoli", 2);
    assert_eq!(state.port_level(data(), "tripoli"), full - 2);
    // 55.18: none comes back in a stage it was bombed, one in the next.
    state.air_mut().recover_ports();
    assert_eq!(state.port_level(data(), "tripoli"), full - 2);
    state.air_mut().recover_ports();
    assert_eq!(state.port_level(data(), "tripoli"), full - 1);
}

/// A transport squadron made to stand at an on-map field, and another
/// field of its side within reach.
fn an_airlift(state: &mut GameState) -> (Sortie, String, String) {
    let at_missions = |s: &mut GameState| {
        pass_air(s);
        s.pending = Some(Pending::Air {
            step: AirStep::Missions,
            waiting: vec![Side::Axis, Side::Cw],
        });
    };
    at_missions(state);
    state.weather = crate::state::Weather::Normal;
    let (squadron, from, planes) = a_squadron(state, Side::Axis, AircraftClass::Bomber);
    let ju52 = data()
        .air
        .types
        .values()
        .find(|t| t.id.ends_with("ju-52-3m"))
        .unwrap();
    assert_eq!(ju52.hold, 60, "two and a half tons (42.31)");
    for id in &planes {
        let a = state.air_mut().aircraft.get_mut(id).unwrap();
        a.type_id = ju52.id.clone();
        (a.fuelled, a.armed, a.refitted) = (true, true, true);
    }
    let here = state.air_ref().facilities[&from].at.clone();
    let to = state
        .air_ref()
        .facilities
        .iter()
        .find(|(id, f)| {
            f.side == Side::Axis
                && **id != from
                && f.at.hex().is_some()
                && flight::distance(data(), &here, &f.at).is_some_and(|d| d > 0 && d <= 40)
        })
        .map(|(id, _)| id.clone())
        .expect("a second field");
    let sortie = Sortie {
        squadron,
        from: from.clone(),
        count: (planes.len() as u32).min(9),
        mission: Mission::Supply {
            to: to.clone(),
            load: Stock {
                fuel: 8,
                ..Stock::default()
            },
        },
        night: false,
    };
    (sortie, from, to)
}

#[test]
fn supplies_are_flown_from_one_fields_dumps_to_anothers_42_3() {
    let mut state = game(5);
    let (sortie, from, to) = an_airlift(&mut state);
    stock_only(
        &mut state,
        &from,
        Stock {
            fuel: 100,
            ..Stock::default()
        },
    );
    let dest = state.air_ref().facilities[&to].at.clone();
    let origin = state.air_ref().facilities[&from].at.clone();
    let before = state.air_stock(data(), Side::Axis, &dest, Supply::Fuel);
    let flights = state
        .plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie))
        .unwrap();
    let mut events = Vec::new();
    state.air_supply_flights(data(), &flights, &flights, &mut events);
    assert_eq!(
        state.air_stock(data(), Side::Axis, &origin, Supply::Fuel),
        92
    );
    // 42.35: not usable off the plane.
    assert_eq!(
        state.air_stock(data(), Side::Axis, &dest, Supply::Fuel),
        before
    );
    state.check_logistics(data()).unwrap();
    state.air_distribute_freight();
    assert_eq!(
        state.air_stock(data(), Side::Axis, &dest, Supply::Fuel),
        before + 8
    );
    state.check_logistics(data()).unwrap();
}

#[test]
fn a_load_past_the_planes_or_the_dumps_is_refused_42_31_42_32() {
    let mut state = game(5);
    let (mut sortie, from, _) = an_airlift(&mut state);
    stock_only(
        &mut state,
        &from,
        Stock {
            fuel: 10,
            ..Stock::default()
        },
    );
    let mut over = |fuel: u32, count: u32| {
        sortie.count = count;
        let Mission::Supply { load, .. } = &mut sortie.mission else {
            unreachable!()
        };
        load.fuel = fuel;
        state
            .plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie))
            .map(|_| ())
            .map_err(|e| e.case)
    };
    assert_eq!(over(11, 9), Err("42.32"));
    assert_eq!(over(10_000, 1), Err("42.31"));
    assert_eq!(over(10, 9), Ok(()));
}

#[test]
fn an_enemy_pipeline_may_be_strafed_but_not_the_railway_40_67() {
    let state = game(4);
    let laid = state.laid_pipeline(data(), Side::Cw);
    let built = state.built_pipeline(data(), Side::Cw);
    for h in laid.iter().chain(&built) {
        assert!(state.air_pipeline_target(data(), Side::Cw, h));
    }
    assert!(!state.air_pipeline_target(data(), Side::Axis, &HexId::parse("A4829").unwrap()));
}

#[test]
fn a_fighter_that_limped_home_waits_for_its_stores_and_fuel_45_64() {
    let mut state = game(5);
    let (_, facility, planes) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    let id = planes[0];
    let a = state.air_mut().aircraft.get_mut(&id).unwrap();
    (a.condition, a.until, a.owes_repair) = (Condition::Down, 0, true);
    stock_only(&mut state, &facility, Stock::default());
    state.air_pay_repairs(data());
    assert_eq!(state.air_ref().aircraft[&id].condition, Condition::Down);
    stock_only(
        &mut state,
        &facility,
        Stock {
            fuel: 2,
            stores: 2,
            ..Stock::default()
        },
    );
    // 35.14: nor is it repaired by a crew without its own supplies.
    let crews: Vec<_> = state.air_ref().sgsus.keys().cloned().collect();
    state.air_mut().unsupplied.extend(crews);
    state.air_pay_repairs(data());
    assert_eq!(state.air_ref().aircraft[&id].condition, Condition::Down);
    state.air_mut().unsupplied.clear();
    state.air_pay_repairs(data());
    assert_eq!(state.air_ref().aircraft[&id].condition, Condition::Active);
    let at = state.air_ref().facilities[&facility].at.clone();
    assert_eq!(state.air_stock(data(), Side::Axis, &at, Supply::Stores), 1);
    state.check_logistics(data()).unwrap();
}

#[test]
fn a_ground_crew_draws_from_the_trucks_attached_to_it_35_15() {
    let mut state = game(5);
    let (_, facility, _) = a_squadron(&state, Side::Axis, AircraftClass::Bomber);
    stock_only(&mut state, &facility, Stock::default());
    let at = state.air_ref().facilities[&facility].at.clone();
    let here = Location::Hex(at.hex().unwrap().clone());
    let convoy = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Convoy)
        .map(|p| p.id.clone())
        .expect("a convoy");
    state.pieces.get_mut(&convoy).unwrap().location = here;
    let lot = state.logistics.lots.entry(convoy.clone()).or_default();
    let old = std::mem::replace(
        &mut lot.cargo,
        Stock {
            fuel: 5,
            ..Stock::default()
        },
    );
    state.ledger_mut(Side::Axis).lost.add(old);
    state.ledger_mut(Side::Axis).received.fuel += 5;
    let sgsu = state
        .air_ref()
        .sgsus
        .iter()
        .find(|(_, g)| g.facility == facility)
        .unwrap()
        .0
        .clone();
    let have = |s: &GameState| s.air_stock(data(), Side::Axis, &at, Supply::Fuel);
    assert_eq!(have(&state), 0);
    state
        .air_crew_trucks(Side::Axis, &sgsu, &convoy, true)
        .unwrap();
    assert_eq!(have(&state), 5);
    state.air_spend(data(), Side::Axis, &at, Supply::Fuel, 2);
    assert_eq!(have(&state), 3);
    state.check_logistics(data()).unwrap();
    state
        .air_crew_trucks(Side::Axis, &sgsu, &convoy, false)
        .unwrap();
    assert_eq!(have(&state), 0);
}

#[test]
fn ammunition_dropped_to_friends_is_there_at_once_42_46() {
    let mut state = game(5);
    let (mut sortie, from, to) = an_airlift(&mut state);
    stock_only(
        &mut state,
        &from,
        Stock {
            fuel: 100,
            ammo: 20,
            ..Stock::default()
        },
    );
    let at = state.air_ref().facilities[&to].at.clone();
    let hex = at.hex().unwrap().clone();
    // A friendly unit holds the drop zone.
    let friend = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat)
        .map(|p| p.id.clone())
        .unwrap();
    state.pieces.get_mut(&friend).unwrap().location = Location::Hex(hex.clone());
    let drop = |fuel, ammo| Mission::SupplyDrop {
        hex: hex.clone(),
        load: Stock {
            fuel,
            ammo,
            ..Stock::default()
        },
    };
    sortie.mission = drop(4, 0);
    let refused = state.plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie));
    assert_eq!(refused.err().map(|e| e.case), Some("42.46"));
    sortie.mission = drop(0, 2);
    let flights = state
        .plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie))
        .unwrap();
    let before = state.air_stock(data(), Side::Axis, &at, Supply::Ammo);
    state.air_supply_flights(data(), &flights, &flights, &mut Vec::new());
    assert_eq!(
        state.air_stock(data(), Side::Axis, &at, Supply::Ammo),
        before + 2
    );
    state.check_logistics(data()).unwrap();
}

#[test]
fn a_night_flight_does_not_load_the_day_s_supplies_again_42_3() {
    let mut state = game(5);
    let (sortie, from, _) = an_airlift(&mut state);
    let stock = Stock {
        fuel: 100,
        ..Stock::default()
    };
    stock_only(&mut state, &from, stock);
    let origin = state.air_ref().facilities[&from].at.clone();
    let day = state
        .plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie))
        .unwrap()
        .remove(0);
    let mut night = day.clone();
    night.night = true;
    night.planes.clear();
    night.mission = Mission::Cap {
        hex: origin.hex().unwrap().clone(),
        offensive: false,
    };
    state.air_mut().sky = Some(combat::Sky {
        flights: vec![day, night],
        ..Default::default()
    });
    let mut events = Vec::new();
    state.air_resolve(data(), &mut events);
    assert_eq!(
        state.air_stock(data(), Side::Axis, &origin, Supply::Fuel),
        92,
        "one load of 8"
    );
    state.check_logistics(data()).unwrap();
}

#[test]
fn a_railway_cut_on_the_ground_is_no_pipeline_beyond_the_break_52_25() {
    let mut state = game(1);
    let line = state.railway(data());
    let east = data().map.place("alexandria-west").unwrap().hex.clone();
    let mid = line[line.len() / 2].clone();
    let far = if line[0] == east {
        line[line.len() - 1].clone()
    } else {
        line[0].clone()
    };
    assert!(state.on_pipeline(data(), Side::Cw, &far));
    state.works.rail_cut.insert(mid.clone());
    assert!(!state.on_pipeline(data(), Side::Cw, &mid));
    assert!(!state.on_pipeline(data(), Side::Cw, &far), "cut off");
    assert!(state.on_pipeline(data(), Side::Cw, &east));
}
