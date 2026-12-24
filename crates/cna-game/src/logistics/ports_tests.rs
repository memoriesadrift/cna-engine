//! Ports, tonnage convoys and truck losses, each test citing its case.

use super::ports::Shipment;
use super::{Stock, TruckPoints};
use crate::data::Data;
use crate::event::Event;
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::{GameState, Modules, Pending};
use cna_data::scenario::{OffMapBox, Side};

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

/// A game taken as far as the Axis's first convoy plan.
pub(crate) fn planning(data: &Data, seed: u64) -> GameState {
    let mut state = GameState::with_modules(data, seed, Modules::LOGISTICS).unwrap();
    for _ in 0..500 {
        match state.pending.clone() {
            Some(Pending::ConvoyPlan { .. }) => return state,
            Some(Pending::SetUp { side }) => set_up_one(data, &mut state, side),
            other => panic!("unexpected {other:?}"),
        }
    }
    panic!("set-up did not end");
}

fn set_up_one(data: &Data, state: &mut GameState, side: Side) {
    let waiting: Vec<PieceId> = state
        .pieces
        .values()
        .filter(|p| p.side == side && p.is_pending())
        .map(|p| p.id.clone())
        .collect();
    for piece in waiting {
        for hex in state.placements(data, &piece) {
            let order = Order::Place {
                piece: piece.clone(),
                hex,
            };
            if state.apply(data, side, order).is_ok() {
                return;
            }
        }
    }
    state.apply(data, side, Order::Pass).unwrap();
}

fn stock(ammo: u32, fuel: u32, stores: u32) -> Stock {
    Stock {
        ammo,
        fuel,
        stores,
        water: 0,
    }
}

fn plan(turn: u8, shipments: Vec<Shipment>) -> Order {
    Order::PlanConvoys { turn, shipments }
}

fn ship(stage: u8, lane: u8, cargo: Stock) -> Shipment {
    Shipment {
        stage,
        lane,
        cargo,
        trucks: Default::default(),
    }
}

#[test]
fn convoys_for_two_turns_are_planned_before_play_60_37() {
    let data = data();
    let state = planning(&data, 7);
    assert_eq!(
        state.logistics.sea.open.keys().copied().collect::<Vec<_>>(),
        [1, 2]
    );
    for a in state.logistics.sea.open.values() {
        // September 1940 is level B: 7,000 + 1,500 a pip, rounded up.
        assert_eq!(
            a.tons,
            (7000 + 1500 * u32::from(a.die)).div_ceil(1000) * 1000
        );
    }
    assert_eq!(state.to_act(), Some(Side::Axis));
}

#[test]
fn the_san_giorgio_leaves_tobruk_at_level_two_r_027() {
    let data = data();
    let state = planning(&data, 7);
    assert_eq!(state.port_level(&data, "tobruk"), 2);
    // 1,700 tons at two levels of five, rounded up (55.14).
    assert_eq!(state.port_capacity(&data, "tobruk"), 680 * 24);
    assert_eq!(state.port_capacity(&data, "benghazi"), 2500 * 24);
}

#[test]
fn a_plan_stays_within_tonnage_lanes_and_port_capacity_56_2() {
    let data = data();
    let mut state = planning(&data, 7);
    let tons = state.logistics.sea.open[&2].tons;
    let refused = |state: &mut GameState, s: Vec<Shipment>, case: &str| {
        let err = state.apply(&data, Side::Axis, plan(2, s)).unwrap_err();
        assert_eq!(err.case, case, "{err:?}");
    };
    refused(&mut state, vec![ship(1, 5, stock(0, 0, 10))], "56.14");
    refused(&mut state, vec![ship(1, 6, stock(0, 0, 681))], "56.27");
    refused(&mut state, vec![ship(1, 2, stock(0, 0, tons + 1))], "56.22");
    refused(&mut state, vec![ship(4, 2, stock(0, 0, 1))], "56.25");
    let water = Stock {
        water: 5,
        ..Stock::default()
    };
    refused(&mut state, vec![ship(1, 2, water)], "56.22");
    state
        .apply(
            &data,
            Side::Axis,
            plan(2, vec![ship(1, 6, stock(0, 0, 680))]),
        )
        .unwrap();
    assert_eq!(state.logistics.sea.afloat.len(), 1);
}

#[test]
fn cargo_lands_at_its_port_and_three_quarters_of_the_fuel_is_lost_58_3() {
    let data = data();
    let mut state = planning(&data, 7);
    state
        .apply(
            &data,
            Side::Axis,
            plan(1, vec![ship(1, 3, stock(10, 30, 100))]),
        )
        .unwrap();
    let before = state.logistics.ledger[&Side::Axis];
    let mut events = Vec::new();
    assert!(state.land_cargo(&data, &mut events));
    let after = state.logistics.ledger[&Side::Axis];
    assert_eq!(after.received.stores - before.received.stores, 100);
    assert_eq!(after.received.fuel - before.received.fuel, 30);
    // 22.5 rounded up (R-090).
    assert_eq!(after.lost.fuel - before.lost.fuel, 23);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::CargoLanded { port, fuel_lost: 23, .. } if port == "benghazi"
    )));
    assert!(state.logistics.sea.afloat.is_empty());
    state.check_logistics(&data).unwrap();
}

#[test]
fn what_a_port_cannot_take_this_stage_waits_55_14() {
    let data = data();
    let mut state = planning(&data, 7);
    state
        .apply(
            &data,
            Side::Axis,
            plan(1, vec![ship(1, 6, stock(0, 0, 600))]),
        )
        .unwrap();
    state.handle_cargo("tobruk", Side::Axis, 500 * 24);
    state.land_cargo(&data, &mut Vec::new());
    assert_eq!(state.logistics.sea.afloat[0].shipment.cargo.stores, 420);
    state.logistics.new_stage();
    state.land_cargo(&data, &mut Vec::new());
    assert!(state.logistics.sea.afloat.is_empty());
    state.check_logistics(&data).unwrap();
}

#[test]
fn a_captured_port_cancels_its_convoy_56_15() {
    let data = data();
    let mut state = planning(&data, 7);
    state
        .logistics
        .sea
        .held_by
        .insert("tobruk".into(), Side::Cw);
    let err = state
        .apply(&data, Side::Axis, plan(2, vec![ship(1, 6, stock(0, 0, 5))]))
        .unwrap_err();
    assert_eq!(err.case, "56.15");
}

#[test]
fn passing_ships_nothing_and_play_goes_on() {
    let data = data();
    let mut state = planning(&data, 7);
    state.apply(&data, Side::Axis, Order::Pass).unwrap();
    assert!(state.pending.is_none());
    assert!(state.logistics.sea.afloat.is_empty());
}

#[test]
fn the_commonwealth_sees_no_cargo_3_61() {
    let data = data();
    let mut state = planning(&data, 7);
    let events = state
        .apply(&data, Side::Axis, plan(2, vec![ship(2, 3, stock(1, 2, 3))]))
        .unwrap();
    let aliases = crate::view::Aliases::new([5; 32]);
    let view = crate::view::view_for(&state, &data, &aliases, Some(Side::Cw), false).unwrap();
    assert!(view["logistics"]["sea"].get("afloat").is_none());
    assert!(view["logistics"]["sea"].get("open").is_none());
    let seen = crate::view::events_for(&state, &aliases, &events, Some(Side::Cw), false);
    let text = serde_json::to_string(&seen).unwrap();
    assert!(!text.contains("convoys-planned"), "{text}");
    let mine = crate::view::view_for(&state, &data, &aliases, Some(Side::Axis), false).unwrap();
    assert!(mine["logistics"]["sea"]["afloat"].is_array());
}

#[test]
fn the_suggested_plan_is_legal() {
    let data = data();
    for seed in 1..6 {
        let mut state = planning(&data, seed);
        for turn in [1, 2] {
            let shipments = state.suggested_convoys(&data, turn);
            assert!(!shipments.is_empty());
            state
                .apply(&data, Side::Axis, plan(turn, shipments))
                .unwrap();
        }
        assert!(state.pending.is_none());
    }
}

#[test]
fn a_month_s_truck_losses_are_shared_by_largest_remainder_58_42() {
    let data = data();
    let mut state = planning(&data, 7);
    // November I, 1940 (Game-Turn 7): October's 4 % Axis... the chart's
    // first row, October, gives the Axis 2 % and the Commonwealth 6 %.
    state.clock.game_turn = 7;
    let points = |state: &GameState, side: Side| -> u32 {
        state
            .logistics
            .lots
            .iter()
            .filter(|(id, _)| {
                let p = &state.pieces[*id];
                p.side == side && matches!(p.location, Location::Hex(_) | Location::Box(_))
            })
            .map(|(_, l)| l.trucks.total())
            .sum()
    };
    let before = [points(&state, Side::Axis), points(&state, Side::Cw)];
    let mut events = Vec::new();
    state.truck_losses(&data, &mut events);
    state.settle_logistics(&data, &mut events);
    assert_eq!(
        before[0] - points(&state, Side::Axis),
        (before[0] * 2).div_ceil(100)
    );
    assert_eq!(
        before[1] - points(&state, Side::Cw),
        (before[1] * 6).div_ceil(100)
    );
    state.check_logistics(&data).unwrap();
}

#[test]
fn a_convoy_in_a_box_leaves_it_in_the_truck_convoy_phase_8_8() {
    let data = data();
    let mut state = planning(&data, 7);
    state.apply(&data, Side::Axis, Order::Pass).unwrap();
    let convoy = state
        .pieces
        .values()
        .find(|p| p.kind == PieceKind::Convoy && p.location == Location::Box(OffMapBox::Tripoli))
        .expect("Tripoli's second-line trucks")
        .id
        .clone();
    state.clock.phase = crate::clock::Phase::TruckConvoy;
    state.clock.half = Some(crate::clock::Half::A);
    state.player_a = Some(Side::Axis);
    assert!(state.convoys_to_move());
    state
        .apply(
            &data,
            Side::Axis,
            Order::MoveOffMap {
                pieces: vec![convoy.clone()],
                to: cna_data::off_map::OffMapPlace::Tripolitania,
            },
        )
        .unwrap();
    assert_ne!(
        state.pieces[&convoy].location,
        Location::Box(OffMapBox::Tripoli)
    );
    let _ = TruckPoints::default();
}

#[test]
fn the_58_4_example_of_losses_from_convoys_and_attached_trucks() {
    // Light, medium, heavy; in convoy then attached: 50, 100 and 50 Truck
    // Points, 40 Light and 10 Medium of them in convoy; 10% is 20.
    let sizes = [40, 10, 10, 90, 0, 50];
    assert_eq!(super::ports::proportional(&sizes, 20), [4, 1, 1, 9, 0, 5]);
}

#[test]
fn the_55_14_example_of_a_reduced_benghazi() {
    let data = Data::load("grazianis-offensive").unwrap();
    let mut state = planning(&data, 7);
    state
        .logistics
        .sea
        .closures
        .entry("benghazi".into())
        .or_default()
        .blocked = 2;
    assert_eq!(state.port_level(&data, "benghazi"), 1);
    // 2,500 tons at level 3 of 3; a third of it, rounded up, at level 1.
    assert_eq!(state.port_capacity(&data, "benghazi"), 834 * 24);
}
