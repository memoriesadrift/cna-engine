//! Truck Points by naval convoy from the Axis Replacement Pool (20.6,
//! 56.24, 58.43).

use super::ports::{Allowance, Shipment};
use super::ports_tests::planning;
use super::{Stock, TruckPoints};
use crate::data::Data;
use crate::event::Event;
use crate::order::Order;
use crate::piece::{Location, PieceKind};
use crate::state::{GameState, Pending};
use cna_data::map::HexId;
use cna_data::scenario::Side;

fn data() -> Data {
    Data::load("italian-campaign").unwrap()
}

fn medium(medium: u32) -> TruckPoints {
    TruckPoints {
        medium,
        ..TruckPoints::default()
    }
}

/// The Axis asked, in Game-Turn `turn`, to plan the next one's convoys.
fn asked_in(state: &mut GameState, turn: u8, tons: u32) {
    state.clock.game_turn = turn;
    state.logistics.sea.open = [(turn + 1, Allowance { die: 1, tons })].into();
    state.pending = Some(Pending::ConvoyPlan { side: Side::Axis });
}

fn schedule(trucks: TruckPoints) -> Order {
    Order::ScheduleTrucks { trucks }
}

fn case(state: &mut GameState, data: &Data, order: Order) -> String {
    state
        .apply(data, Side::Axis, order)
        .unwrap_err()
        .case
        .to_string()
}

#[test]
fn trucks_are_scheduled_two_turns_ahead_within_the_charts_limits_20_66() {
    let data = data();
    let mut state = planning(&data, 7);
    // Medium points may first be planned for Game-Turn 6, twenty a turn.
    asked_in(&mut state, 3, 20_000);
    assert_eq!(case(&mut state, &data, schedule(medium(1))), "20.66");
    asked_in(&mut state, 8, 20_000);
    assert_eq!(case(&mut state, &data, schedule(medium(21))), "20.66");
    state
        .apply(&data, Side::Axis, schedule(medium(20)))
        .unwrap();
    assert_eq!(state.logistics.sea.scheduled.get(&10), Some(&medium(20)));
    // Asked again, the new figure stands in place of the old.
    state
        .apply(&data, Side::Axis, schedule(medium(12)))
        .unwrap();
    assert_eq!(state.logistics.sea.scheduled.get(&10), Some(&medium(12)));
    assert_eq!(state.logistics.sea.ordered, medium(12));
}

/// Scheduled at Game-Turn 8 and asked at Game-Turn 9 to plan Game-Turn 10.
fn due(data: &Data, tons: u32) -> GameState {
    let mut state = planning(data, 7);
    asked_in(&mut state, 8, 20_000);
    state.apply(data, Side::Axis, schedule(medium(10))).unwrap();
    asked_in(&mut state, 9, tons);
    state
}

fn sail(
    state: &mut GameState,
    data: &Data,
    trucks: TruckPoints,
    cargo: Stock,
) -> Result<(), String> {
    let order = Order::PlanConvoys {
        turn: 10,
        shipments: vec![Shipment {
            stage: 1,
            lane: 2,
            cargo,
            trucks,
        }],
    };
    state
        .apply(data, Side::Axis, order)
        .map(|_| ())
        .map_err(|e| e.case.to_string())
}

#[test]
fn trucks_take_shipping_space_before_any_supplies_20_64_56_24() {
    let data = data();
    // 1,000 tons: ten medium points take 800, leaving 200 of stores.
    let mut state = due(&data, 1000);
    let stores = |n| Stock {
        stores: n,
        ..Stock::default()
    };
    assert_eq!(
        sail(&mut state, &data, medium(11), stores(0)),
        Err("20.6".into())
    );
    assert_eq!(
        sail(&mut state, &data, medium(0), stores(1000)),
        Err("20.64".into())
    );
    assert_eq!(
        sail(&mut state, &data, medium(10), stores(300)),
        Err("56.22".into())
    );
    sail(&mut state, &data, medium(10), stores(200)).unwrap();
    assert!(state.logistics.sea.scheduled.is_empty());
}

#[test]
fn what_cannot_be_shipped_goes_back_to_the_pool_20_64() {
    let data = data();
    // 450 tons take five medium points; the other five were never drawn.
    let mut state = due(&data, 450);
    sail(&mut state, &data, medium(5), Stock::default()).unwrap();
    assert_eq!(state.logistics.sea.ordered, medium(5));
}

#[test]
fn a_tenth_of_the_trucks_landed_go_to_the_air_facilities_58_43() {
    let data = data();
    let mut state = due(&data, 20_000);
    sail(&mut state, &data, medium(10), Stock::default()).unwrap();
    let points = |state: &GameState| {
        state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis && p.kind == PieceKind::Convoy)
            .map(|p| state.truck_points(&p.id).medium)
            .sum::<u32>()
    };
    let before = points(&state);
    state.pending = None;
    state.clock.game_turn = 10;
    state.clock.stage = 1;
    let mut events = Vec::new();
    assert!(state.land_cargo(&data, &mut events));
    assert_eq!(points(&state), before + 9);
    assert!(events.iter().any(
        |e| matches!(e, Event::TrucksLanded { trucks, lost, .. } if *trucks == medium(10) && *lost == medium(1))
    ));
    assert!(state.logistics.sea.afloat.is_empty());
    state.check_invariants(&data).unwrap();
}

#[test]
fn a_convoy_strike_takes_its_share_of_the_trucks_aboard_58_1_r_127() {
    let data = data();
    let mut hit = false;
    for seed in 0..40 {
        let mut state = due(&data, 20_000);
        state.rng = crate::rng::GameRng::new(seed);
        sail(&mut state, &data, medium(10), Stock::default()).unwrap();
        state.clock.game_turn = 10;
        // A Commonwealth division HQ far enough west to reach the lane.
        let hq = state
            .pieces
            .values()
            .find(|p| p.side == Side::Cw && state.is_division_hq(&data, p))
            .expect("a Commonwealth division HQ")
            .id
            .clone();
        state.put(&hq, Location::Hex(HexId::parse("A2010").unwrap()));
        let mut events = Vec::new();
        state.bomb_cargo(&data, &mut events);
        for e in events {
            if let Event::ConvoyCargoBombed {
                percent,
                trucks_lost,
                ..
            } = e
                && percent > 0
            {
                hit = true;
                let want = (10 * percent / 100).clamp(1, 10);
                assert_eq!(trucks_lost, medium(want));
                assert_eq!(
                    state
                        .logistics
                        .sea
                        .afloat
                        .iter()
                        .map(|c| c.shipment.trucks.medium)
                        .sum::<u32>(),
                    10 - want
                );
            }
        }
    }
    assert!(hit, "no strike in forty tries");
}

#[test]
fn the_suggested_plan_ships_the_scheduled_trucks_20_64() {
    let data = data();
    let mut state = due(&data, 20_000);
    let shipments = state.suggested_convoys(&data, 10);
    let aboard: u32 = shipments.iter().map(|s| s.trucks.medium).sum();
    assert_eq!(aboard, 10);
    state
        .apply(
            &data,
            Side::Axis,
            Order::PlanConvoys {
                turn: 10,
                shipments,
            },
        )
        .unwrap();
}

#[test]
fn the_commonwealth_learns_nothing_of_the_axis_trucks_at_sea_3_61() {
    let data = data();
    let mut state = planning(&data, 7);
    asked_in(&mut state, 8, 20_000);
    let events = state
        .apply(&data, Side::Axis, schedule(medium(10)))
        .unwrap();
    let aliases = crate::view::Aliases::new([1; 32]);
    let view = crate::view::view_for(&state, &data, &aliases, Some(Side::Cw), false).unwrap();
    let text = serde_json::to_string(&view).unwrap();
    assert!(
        !text.contains("scheduled") && !text.contains("ordered"),
        "{text}"
    );
    let mine = serde_json::to_string(
        &crate::view::view_for(&state, &data, &aliases, Some(Side::Axis), false).unwrap(),
    )
    .unwrap();
    assert!(mine.contains("scheduled"));
    let seen = crate::view::events_for(&state, &aliases, &events, Some(Side::Cw), false);
    assert!(!serde_json::to_string(&seen).unwrap().contains("trucks"));
}
