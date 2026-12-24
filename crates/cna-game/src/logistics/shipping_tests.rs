//! Coastal and tactical shipping, harbours and the railway, each test
//! citing its case.

use super::{ShipAt, Stock, Supply};
use crate::clock::{Half, Phase};
use crate::data::Data;
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::{GameState, Modules};
use cna_data::map::HexId;
use cna_data::scenario::Side;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

fn game(data: &Data) -> GameState {
    let mut state = GameState::with_modules(data, 7, Modules::LOGISTICS).unwrap();
    crate::state::test_support::auto_place(data, &mut state);
    state.apply(data, Side::Axis, Order::Pass).unwrap();
    state
}

/// `side`'s turn in `phase`, however the game came to it.
fn at(state: &mut GameState, phase: Phase, side: Side) {
    state.clock.phase = phase;
    state.clock.half = (!phase.is_joint()).then_some(Half::A);
    state.clock.segment = None;
    state.player_a = Some(side);
    state.initiative = Some(side);
    state.organised = false;
}

fn hex(s: &str) -> HexId {
    HexId::parse(s).unwrap()
}

fn dump_at(data: &Data, state: &GameState, side: Side, place: &str) -> PieceId {
    let at = super::ports::port_location(data, place).unwrap();
    state.dumps_at(side, &at)[0].clone()
}

#[test]
fn a_coastal_ship_carries_one_kind_from_tripoli_to_benghazi_56_34() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::TruckConvoy, Side::Axis);
    let load = |ship: &str, supply, points| Order::LoadShip {
        ship: ship.into(),
        supply,
        points,
    };
    let tripoli = dump_at(&data, &state, Side::Axis, "tripoli");
    let fuel = state.logistics.dumps[&tripoli].fuel;
    state
        .apply(&data, Side::Axis, load("d", Supply::Fuel, 3000))
        .unwrap();
    assert_eq!(state.logistics.dumps[&tripoli].fuel, fuel - 3000);
    let err = state
        .apply(&data, Side::Axis, load("d", Supply::Stores, 1))
        .unwrap_err();
    assert_eq!(err.case, "56.34");
    let err = state
        .apply(&data, Side::Axis, load("a", Supply::Stores, 1001))
        .unwrap_err();
    assert_eq!(err.case, "56.31");
    state
        .apply(
            &data,
            Side::Axis,
            Order::SailShip {
                ship: "d".into(),
                port: "benghazi".into(),
            },
        )
        .unwrap();
    // More than one stage's 45 CP off: it is still at sea.
    assert!(matches!(
        state.logistics.sea.ships["d"].at,
        ShipAt::Sea { .. }
    ));
    state.check_logistics(&data).unwrap();
    for _ in 0..4 {
        state.logistics.new_stage();
        state.sail_on(&mut Vec::new());
    }
    assert_eq!(
        state.logistics.sea.ships["d"].at,
        ShipAt::Port("benghazi".into())
    );
    state.logistics.new_stage();
    let benghazi = dump_at(&data, &state, Side::Axis, "benghazi");
    let before = state.logistics.dumps[&benghazi].fuel;
    state
        .apply(&data, Side::Axis, Order::UnloadShip { ship: "d".into() })
        .unwrap();
    // No second cut: the fuel paid when it first landed (58.3, R-090).
    assert_eq!(state.logistics.dumps[&benghazi].fuel, before + 3000);
    state.check_logistics(&data).unwrap();
}

#[test]
fn the_commonwealth_ships_from_port_to_port_within_capacity_55_14() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::Organisation, Side::Cw);
    let order = |points| Order::ShipSupplies {
        from: "alexandria".into(),
        to: "mersa-matruh".into(),
        supply: Supply::Stores,
        points,
    };
    let err = state.apply(&data, Side::Cw, order(251)).unwrap_err();
    assert_eq!(err.case, "55.14");
    let dump = dump_at(&data, &state, Side::Cw, "mersa-matruh");
    let before = state.logistics.dumps[&dump].stores;
    state.apply(&data, Side::Cw, order(250)).unwrap();
    assert_eq!(state.logistics.dumps[&dump].stores, before + 250);
    let err = state.apply(&data, Side::Cw, order(1)).unwrap_err();
    assert_eq!(err.case, "55.14");
    state.check_logistics(&data).unwrap();
}

#[test]
fn engineers_clear_tobruk_one_level_a_stage_r_082_r_083() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::Organisation, Side::Axis);
    let tobruk = data.map.place("tobruk").unwrap().hex.clone();
    let engineer = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.hex().is_some() && state.engineer_capable(&data, p))
        .expect("an Italian engineer")
        .id
        .clone();
    state.put(&engineer, Location::Hex(tobruk));
    let order = Order::ClearPort {
        piece: engineer.clone(),
    };
    state.apply(&data, Side::Axis, order.clone()).unwrap();
    assert_eq!(state.port_level(&data, "tobruk"), 3);
    let err = state.apply(&data, Side::Axis, order).unwrap_err();
    assert_eq!(err.case, "55.26");
    let block = Order::BlockPort {
        piece: engineer.clone(),
    };
    state.apply(&data, Side::Axis, block.clone()).unwrap();
    assert_eq!(state.port_level(&data, "tobruk"), 2);
    let err = state.apply(&data, Side::Axis, block).unwrap_err();
    assert_eq!(err.case, "55.24");
    state.check_logistics(&data).unwrap();
}

#[test]
fn mines_are_swept_on_a_die_each_55_27() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::Organisation, Side::Axis);
    let tobruk = data.map.place("tobruk").unwrap().hex.clone();
    let engineer = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.hex().is_some() && state.engineer_capable(&data, p))
        .unwrap()
        .id
        .clone();
    state.put(&engineer, Location::Hex(tobruk));
    state
        .logistics
        .sea
        .closures
        .get_mut("tobruk")
        .unwrap()
        .mines = 6;
    let events = state
        .apply(
            &data,
            Side::Axis,
            Order::ClearPort {
                piece: engineer.clone(),
            },
        )
        .unwrap();
    let swept = events
        .iter()
        .filter(|e| matches!(e, crate::event::Event::DieRolled { value, .. } if *value <= 3))
        .count() as u32;
    assert_eq!(state.logistics.sea.closures["tobruk"].mines, 6 - swept);
}

#[test]
fn a_rail_run_carries_1500_tons_of_one_kind_54_3() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::Rail, Side::Cw);
    let line = state.railway(&data);
    let (west, east) = (line[0].clone(), line.last().unwrap().clone());
    let order = |supply, points| Order::RailSupplies {
        from: east.clone(),
        to: west.clone(),
        supply,
        points,
    };
    let err = state
        .apply(&data, Side::Cw, order(Supply::Water, 1))
        .unwrap_err();
    assert_eq!(err.case, "54.33");
    // 8 fuel to the ton: 12,000 is the whole run.
    let err = state
        .apply(&data, Side::Cw, order(Supply::Fuel, 12_001))
        .unwrap_err();
    assert_eq!(err.case, "54.32");
    let dump = dump_at(&data, &state, Side::Cw, "mersa-matruh");
    let before = state.logistics.dumps[&dump].fuel;
    state
        .apply(&data, Side::Cw, order(Supply::Fuel, 4000))
        .unwrap();
    assert_eq!(state.logistics.dumps[&dump].fuel, before + 4000);
    let err = state
        .apply(&data, Side::Cw, order(Supply::Ammo, 1))
        .unwrap_err();
    assert_eq!(err.case, "54.33");
    // What came by rail does not move on this stage (54.35).
    assert_eq!(state.available(&dump, Supply::Fuel), before);
    state.check_logistics(&data).unwrap();
    let _ = (hex("D3714"), Stock::default(), PieceKind::Dump);
}

#[test]
fn one_opstage_a_month_the_line_hauls_water_54_34() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::Rail, Side::Cw);
    assert!(!state.railway_hauls_water(&data));
    state.apply(&data, Side::Cw, Order::RailWater).unwrap();
    assert!(state.railway_hauls_water(&data));
    // Not named: the month's last OpStage (Game-Turn 2 ends September).
    let mut other = game(&data);
    other.clock.game_turn = 2;
    other.clock.stage = 3;
    assert!(other.railway_hauls_water(&data));
}

#[test]
fn only_engineers_in_their_own_ports_are_offered_harbour_work_55_22() {
    let data = data();
    let mut state = game(&data);
    at(&mut state, Phase::Organisation, Side::Axis);
    let offered = state.harbour_engineers(&data, Side::Axis);
    assert!(!offered.is_empty(), "Graziani has Axis engineers in a port");
    for piece in &offered {
        // Every one offered is accepted as an engineer: no 55.26 refusal for that.
        let mut trial = state.clone();
        if let Err(e) = trial.apply(
            &data,
            Side::Axis,
            Order::ClearPort {
                piece: piece.clone(),
            },
        ) {
            assert!(
                !e.reason.contains("engineer") || e.reason.contains("Benghazi"),
                "{e:?}"
            );
        }
    }
    // Outside phase C nobody is offered, nor is the other side.
    assert!(
        state
            .harbour_engineers(&data, Side::Cw)
            .iter()
            .all(|p| !offered.contains(p))
    );
    state.clock.phase = Phase::TruckConvoy;
    assert!(state.harbour_engineers(&data, Side::Axis).is_empty());
}
