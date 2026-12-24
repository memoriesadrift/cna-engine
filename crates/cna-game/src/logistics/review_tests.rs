//! Faults an independent review found, each shown through the sequence of
//! play.

use super::Supply;
use crate::data::Data;
use crate::order::Order;
use crate::state::test_support::{auto_place, pass_stage};
use crate::state::{GameState, Modules, Weather};

fn graziani() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

fn begun(data: &Data, seed: u64) -> GameState {
    let mut state = GameState::with_modules(data, seed, Modules::LOGISTICS).unwrap();
    auto_place(data, &mut state);
    state
}

fn water_spent(state: &GameState) -> u32 {
    state
        .logistics
        .ledger
        .values()
        .map(|l| l.spent.get(Supply::Water))
        .sum()
}

/// What the units that have drunk this stage need at its weather.
fn due_of_the_drinkers(data: &Data, state: &GameState) -> u32 {
    state
        .logistics
        .water
        .drunk
        .iter()
        .filter_map(|id| state.pieces.get(id))
        .map(|p| state.foot_water(data, p))
        .sum()
}

#[test]
fn units_drink_at_the_weather_of_the_stage_they_drink_for_29_35_52_43() {
    let data = graziani();
    let (mut hot, mut normal) = (0, 0);
    for seed in 1..20 {
        let mut state = begun(&data, seed);
        while !state.is_over() {
            // Set-up is over or a stage has just opened: nobody can have
            // drunk before this stage's weather is rolled.
            while state.pending.is_some() {
                let side = state.to_act().unwrap();
                let turn = *state.logistics.sea.open.keys().next().expect("convoys");
                let shipments = state.suggested_convoys(&data, turn);
                state
                    .apply(&data, side, Order::PlanConvoys { turn, shipments })
                    .unwrap();
            }
            assert!(
                state.logistics.water.drunk.is_empty(),
                "seed {seed}: {}",
                state.clock
            );
            let before = water_spent(&state);
            let side = state.to_act().unwrap();
            state
                .apply(&data, side, Order::DeclareInitiative { player_a: side })
                .unwrap();
            assert!(!state.logistics.water.drunk.is_empty());
            assert_eq!(
                water_spent(&state) - before,
                due_of_the_drinkers(&data, &state),
                "seed {seed}: {} {:?}",
                state.clock,
                state.weather
            );
            if matches!(state.weather, Weather::Hot) {
                hot += 1;
            } else {
                normal += 1;
            }
            pass_stage(&data, &mut state);
        }
        if hot > 0 && normal > 0 {
            break;
        }
    }
    assert!(hot > 0 && normal > 0);
}
