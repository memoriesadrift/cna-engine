//! The other scenarios under the Logistics Game (slice 7), each test
//! citing its case.

use super::{Stock, TruckPoints};
use crate::data::Data;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::test_support::{auto_place, pass_stage};
use crate::state::{GameState, Modules};
use cna_data::scenario::Side;

/// Every scenario the Logistics Game is built for.
const SCENARIOS: [&str; 9] = [
    "grazianis-offensive",
    "italian-campaign",
    "rommels-arrival",
    "desert-fox-campaign",
    "short-campaign-game",
    "operation-crusader",
    "the-last-chance",
    "the-long-retreat",
    "campaign-game",
];

fn game(slug: &str) -> (Data, GameState) {
    let data = Data::load(slug).unwrap();
    let state = GameState::with_modules(&data, 7, Modules::LOGISTICS)
        .unwrap_or_else(|e| panic!("{slug}: {e:#}"));
    (data, state)
}

#[test]
fn every_scenario_sets_up_and_plays_a_game_turn_with_supplies_conserved_48_0() {
    let mut failed = Vec::new();
    for slug in SCENARIOS {
        let run = std::panic::catch_unwind(|| {
            let (data, mut state) = game(slug);
            auto_place(&data, &mut state);
            state.check_logistics(&data).unwrap();
            let start = state.clock.game_turn;
            while !state.is_over() && state.clock.game_turn == start {
                pass_stage(&data, &mut state);
                state.check_logistics(&data).unwrap();
            }
        });
        if run.is_err() {
            failed.push(slug);
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn a_scenario_with_its_own_sequence_of_play_is_refused_with_a_reason() {
    let data = Data::load("operation-brevity").unwrap();
    let err = GameState::with_modules(&data, 7, Modules::LOGISTICS).unwrap_err();
    assert!(format!("{err:#}").contains("operation-brevity"), "{err:#}");
}

/// The real dumps of `side` at set-up, each with its stock.
fn dumps(state: &GameState, side: Side) -> Vec<Stock> {
    state
        .logistics
        .dumps
        .iter()
        .filter(|(id, _)| state.pieces[*id].side == side)
        .map(|(_, s)| *s)
        .collect()
}

fn sum(stocks: &[Stock]) -> Stock {
    let mut total = Stock::default();
    for s in stocks {
        total.add(*s);
    }
    total
}

#[test]
fn a_pooled_block_is_shared_among_its_dumps_not_given_to_each_61_44() {
    let (_, state) = game("rommels-arrival");
    // Three dumps share 2,500 ammunition and so on, beside Tripoli's own.
    let axis = dumps(&state, Side::Axis);
    assert_eq!(axis.len(), 4);
    assert_eq!(
        sum(&axis),
        Stock {
            ammo: 4000,
            fuel: 12600,
            stores: 1450,
            water: 1100
        }
    );
    // No pooled dump holds more than half of any item.
    let tripoli = Stock {
        ammo: 1500,
        fuel: 3000,
        stores: 500,
        water: 0,
    };
    for s in axis.iter().filter(|s| **s != tripoli) {
        assert!(s.ammo <= 1250 && s.fuel <= 4800 && s.stores <= 475 && s.water <= 550, "{s:?}");
    }
}

#[test]
fn the_last_chances_pools_are_split_over_several_dumps_63_35_63_45() {
    let (_, state) = game("the-last-chance");
    // Ten Commonwealth supply dumps (63.35).
    let cw = dumps(&state, Side::Cw);
    assert_eq!(cw.len(), 10);
    assert_eq!(
        sum(&cw),
        Stock {
            ammo: 3500,
            fuel: 5000,
            stores: 2000,
            water: 3500
        }
    );
    // Seven Axis supply dumps beside the eight at villages (63.45).
    let axis = dumps(&state, Side::Axis);
    assert_eq!(axis.len(), 15);
    // Four on sheet D share that pool: none holds over a third of it.
    assert_eq!(axis.iter().filter(|s| s.ammo == 675).count(), 4);
}

fn trucks_of(state: &GameState, side: Side, keep: impl Fn(&PieceId) -> bool) -> TruckPoints {
    let mut total = TruckPoints::default();
    for (id, lot) in &state.logistics.lots {
        if state.pieces.get(id).is_some_and(|p| p.side == side) && keep(id) {
            total.add(lot.trucks);
        }
    }
    total
}

#[test]
fn the_italian_first_line_trucks_go_to_italian_units_not_convoys_61_43() {
    let (_, state) = game("rommels-arrival");
    let in_convoys = trucks_of(&state, Side::Axis, |id| {
        state.pieces[id].kind == PieceKind::Convoy
    });
    // Only the second- and third-line pool: 95, 280, 50.
    assert_eq!(in_convoys.total(), 425);
    let italian = trucks_of(&state, Side::Axis, |id| {
        id.to_string().starts_with("unit:it:")
    });
    assert!(italian.total() >= 315, "{italian:?}");
}

#[test]
fn the_suggested_plan_shares_a_ports_capacity_between_its_lanes_55_14() {
    let (data, mut state) = game("the-long-retreat");
    auto_place(&data, &mut state);
    while !matches!(state.pending, Some(crate::state::Pending::ConvoyPlan { .. })) {
        let side = state.to_act().unwrap();
        state.apply(&data, side, crate::order::Order::Pass).unwrap();
    }
    let turn = *state.logistics.sea.open.keys().next().unwrap();
    let shipments = state.suggested_convoys(&data, turn);
    state
        .apply(
            &data,
            Side::Axis,
            crate::order::Order::PlanConvoys { turn, shipments },
        )
        .unwrap();
}

/// `slug` set up, with every piece of both sides off the map but one
/// Commonwealth combat unit in Tobruk, and every dump emptied.
fn lone_holder(slug: &str) -> (Data, GameState, PieceId) {
    let (data, mut state) = game(slug);
    auto_place(&data, &mut state);
    let unit = state
        .pieces
        .values()
        .find(|p| {
            p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 0 && p.hex().is_some()
        })
        .unwrap()
        .id
        .clone();
    for p in state.pieces.values_mut() {
        if p.hex().is_some() && p.kind != PieceKind::Dump && p.id != unit {
            p.location = Location::Eliminated;
        }
    }
    let tobruk = data.map.place("tobruk").unwrap().hex.clone();
    state.put(&unit, Location::Hex(tobruk));
    for dump in state.logistics.dumps.values_mut() {
        *dump = Stock::default();
    }
    state.logistics.lots.clear();
    state.logistics.held.clear();
    (data, state, unit)
}

/// Puts `stock` in a Commonwealth dump in Tobruk.
fn stock_tobruk(data: &Data, state: &mut GameState, stock: Stock) {
    let tobruk = data.map.place("tobruk").unwrap().hex.clone();
    let id = state
        .logistics
        .dumps
        .keys()
        .find(|id| state.pieces[*id].side == Side::Cw)
        .unwrap()
        .clone();
    state.put(&id, Location::Hex(tobruk));
    state.logistics.dumps.insert(id, stock);
}

fn tobruk_points(data: &Data, state: &GameState) -> i32 {
    crate::victory::evaluate(data, state)
        .scored
        .iter()
        .find(|s| s.objective == "tobruk")
        .unwrap()
        .points
}

#[test]
fn crusader_scores_only_a_holder_with_a_months_supplies_and_a_weeks_ammunition_62_8() {
    let (data, mut state, unit) = lone_holder("operation-crusader");
    assert_eq!(tobruk_points(&data, &state), 0);
    let p = &state.pieces[&unit];
    let stores = state.rations_of(&data, p).0;
    let (_, fire) = state.capacity_of(&data, &unit);
    // Tobruk is a major city: its water never runs out (52.11).
    let month = Stock {
        stores: stores * 4,
        ammo: fire * 3,
        fuel: 0,
        water: 0,
    };
    stock_tobruk(&data, &mut state, month);
    assert_eq!(tobruk_points(&data, &state), 4);
    stock_tobruk(
        &data,
        &mut state,
        Stock {
            stores: month.stores - 1,
            ..month
        },
    );
    assert_eq!(tobruk_points(&data, &state), 0);
}

#[test]
fn the_campaign_scores_only_a_holder_who_can_fire_thrice_and_move_20_cp_64_73() {
    let (data, mut state, unit) = lone_holder("campaign-game");
    let p = &state.pieces[&unit];
    let stores = state.rations_of(&data, p).0;
    let (_, fire) = state.capacity_of(&data, &unit);
    let fuel = state.fuel_per_block(&data, p) * 4;
    let enough = Stock {
        stores,
        ammo: fire * 3,
        fuel,
        water: 0,
    };
    stock_tobruk(&data, &mut state, enough);
    assert!(tobruk_points(&data, &state) > 0);
    if fire > 0 {
        stock_tobruk(
            &data,
            &mut state,
            Stock {
                ammo: fire * 3 - 1,
                ..enough
            },
        );
        assert_eq!(tobruk_points(&data, &state), 0);
    }
}

#[test]
fn the_axis_traces_to_a_dump_supplied_from_tobruk_to_win_the_campaign_64_71() {
    let (data, mut state) = game("campaign-game");
    auto_place(&data, &mut state);
    let level = data
        .scenario
        .victory
        .as_ref()
        .unwrap()
        .levels
        .iter()
        .find(|l| l.level == cna_data::scenario::VictoryLevel::Strategic)
        .unwrap();
    assert!(!level.all_of.is_empty());
    let cities: Vec<_> = ["alexandria-east", "alexandria-west", "cairo"]
        .iter()
        .flat_map(|p| data.map.place(p).unwrap().hexes.clone())
        .collect();
    let units: Vec<PieceId> = state
        .pieces
        .values()
        .filter(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe > 0)
        .take(cities.len())
        .map(|p| p.id.clone())
        .collect();
    for p in state.pieces.values_mut() {
        if p.side == Side::Cw && p.hex().is_some() {
            p.location = Location::Eliminated;
        }
    }
    for (unit, hex) in units.iter().zip(&cities) {
        state.put(unit, Location::Hex(hex.clone()));
    }
    let dump = state
        .logistics
        .dumps
        .keys()
        .find(|id| state.pieces[*id].side == Side::Axis)
        .unwrap()
        .clone();
    let hold_from = |state: &mut GameState| {
        state.axis_held_since = None;
        let mut events = Vec::new();
        for (gt, stage) in [(20, 1), (20, 2), (20, 3), (21, 1)] {
            state.clock =
                crate::clock::Clock::opening(cna_data::time::GameTime::new(gt, stage));
            if state.end_by_automatic_win(&data, &mut events) {
                return true;
            }
        }
        false
    };
    // No dump within reach of the cities: no win.
    let mut bare = state.clone();
    for p in bare.logistics.dumps.values_mut() {
        *p = Stock::default();
    }
    assert!(!hold_from(&mut bare));
    state.put(&dump, Location::Hex(cities[0].clone()));
    state.logistics.dumps.get_mut(&dump).unwrap().fuel = 100;
    assert!(hold_from(&mut state));
}

fn at_hex(s: &str) -> Location {
    Location::Hex(cna_data::map::HexId::parse(s).unwrap())
}

#[test]
fn crusaders_pipeline_waters_the_commonwealth_up_to_an_enemy_standing_in_it_52_25() {
    let (data, mut state) = game("operation-crusader");
    auto_place(&data, &mut state);
    for h in ["C3330", "C3229", "C3130", "C3029"] {
        assert!(state.unlimited_water(&data, Side::Cw, &at_hex(h)), "{h}");
        assert!(!state.unlimited_water(&data, Side::Axis, &at_hex(h)), "{h}");
    }
    let raider = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    state.put(&raider, at_hex("C3130"));
    state.cut_pipelines(&data);
    state.put(&raider, at_hex("C3617"));
    assert!(state.unlimited_water(&data, Side::Cw, &at_hex("C3229")));
    // R-061: it works up to the break; it stays broken once the enemy goes.
    for h in ["C3130", "C3029"] {
        assert!(!state.unlimited_water(&data, Side::Cw, &at_hex(h)), "{h}");
    }
}

#[test]
fn the_last_chances_railroad_waters_each_side_from_its_own_end_63_73() {
    let (data, mut state) = game("the-last-chance");
    auto_place(&data, &mut state);
    let water = |side, h: &str| state.unlimited_water(&data, side, &at_hex(h));
    // El Alamein is on the Commonwealth's side of the cut, Mersa Matruh on
    // the Axis's.
    assert!(water(Side::Cw, "E3002"));
    assert!(!water(Side::Axis, "E3002"));
    assert!(water(Side::Axis, "D3714"));
    assert!(!water(Side::Cw, "D3714"));
}

#[test]
fn rommels_next_two_game_turns_of_convoys_are_planned_before_play_61_44() {
    let (data, mut state) = game("rommels-arrival");
    auto_place(&data, &mut state);
    let start = data.scenario.start.game_turn;
    let open: Vec<u8> = state.logistics.sea.open.keys().copied().collect();
    assert_eq!(open, [start + 1, start + 2]);
    while state.clock.game_turn == start {
        pass_stage(&data, &mut state);
    }
    // Game-Turn 3's was planned already: only the fourth is now asked.
    let asked = state
        .logistics
        .sea
        .open
        .keys()
        .all(|t| *t == start + 3);
    assert!(asked, "{:?}", state.logistics.sea.open);
}

#[test]
fn reinforcements_bring_the_first_line_trucks_their_row_lists_59_42() {
    let (data, mut state) = game("operation-crusader");
    auto_place(&data, &mut state);
    let total = |state: &GameState, side| trucks_of(state, side, |_| true).total();
    // The first OpStage, of either side, whose rows bring trucks.
    let start = data.scenario.start;
    let end = data.scenario.end.game_turn;
    let (at, side, listed) = (start.game_turn + 1..=end)
        .flat_map(|t| (1..=3).map(move |s| cna_data::time::GameTime::new(t, s)))
        .flat_map(|at| [Side::Axis, Side::Cw].map(|side| (at, side)))
        .find_map(|(at, side)| {
            let n: u32 = data
                .schedule
                .arrivals(side, at)
                .filter_map(|r| r.trucks)
                .map(|t| t.light + t.medium + t.heavy)
                .sum();
            (n > 0).then_some((at, side, n))
        })
        .expect("Crusader's schedule brings trucks");
    state.clock = crate::clock::Clock::opening(at);
    let before = total(&state, side);
    state.arrive(&data, &mut Vec::new());
    assert!(total(&state, side) >= before + listed, "{at:?} {side:?}");
}
