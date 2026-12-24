//! Logistics Game tests, each citing its case.

use super::{Stock, Supply};
use crate::data::Data;
use crate::piece::{PieceId, PieceKind};
use crate::state::{GameState, Modules};
use cna_data::cp::Cp;
use cna_data::scenario::Side;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

fn game(data: &Data) -> GameState {
    GameState::with_modules(data, 7, Modules::LOGISTICS).unwrap()
}

#[test]
fn the_logistics_game_replaces_abstract_supply_48_0() {
    let data = data();
    let mut both = Modules::LOGISTICS;
    both.abstract_supply = true;
    let err = GameState::with_modules(&data, 1, both).unwrap_err();
    assert!(err.to_string().contains("48.0"), "{err}");
    let mut unbuilt = Modules::LOGISTICS;
    unbuilt.campaign_victory = true;
    assert!(GameState::with_modules(&data, 1, unbuilt).is_err());
    let other = Data::load("italian-campaign").unwrap();
    assert!(GameState::with_modules(&other, 1, Modules::LOGISTICS).is_err());
    const { assert!(!Modules::ALL.logistics_game) };
}

#[test]
fn set_up_stocks_the_scenario_s_dumps_and_trucks_59_4() {
    let data = data();
    let state = game(&data);
    assert!(state.pieces.values().any(|p| p.kind == PieceKind::Dump));
    assert!(
        state
            .pieces
            .values()
            .any(|p| p.kind == PieceKind::DummyDump)
    );
    assert!(
        !state
            .pieces
            .values()
            .any(|p| p.kind == PieceKind::SupplyUnit)
    );
    assert!(
        state
            .logistics
            .dumps
            .values()
            .any(|s| s.ammo > 0 && s.fuel > 0)
    );
    for side in [Side::Axis, Side::Cw] {
        let trucks = state
            .logistics
            .lots
            .iter()
            .filter(|(id, _)| state.pieces[*id].side == side)
            .fold(0, |n, (_, l)| n + l.trucks.total());
        assert!(trucks > 0, "{side} has first-line trucks (59.42)");
    }
    state.check_invariants(&data).unwrap();
}

#[test]
fn units_start_with_full_tanks_and_one_fire_r_194() {
    let data = data();
    let state = game(&data);
    for (id, h) in &state.logistics.held {
        assert_eq!((h.fuel, h.ammo), state.capacity_of(&data, id), "{id}");
    }
    let tank = state
        .pieces
        .values()
        .find(|p| state.vehicle_rate(&data, p) > p.toe && p.toe > 0)
        .expect("a tank unit");
    assert!(state.logistics.held[&tank.id].fuel > 0);
}

/// A unit with a fuel rate, its trucks set aside.
fn vehicle(data: &Data, state: &mut GameState) -> PieceId {
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.hex().is_some()
                && state.vehicle_rate(data, p) > 0
                && !state.is_base(data, p.side, &p.location)
        })
        .expect("a vehicle unit")
        .id
        .clone();
    state.logistics.lots.remove(&id);
    id
}

#[test]
fn fuel_is_burnt_in_blocks_of_five_cp_49_13() {
    let data = data();
    let mut state = game(&data);
    let id = vehicle(&data, &mut state);
    let p = state.pieces[&id].clone();
    let rate = state.fuel_per_block(&data, &p);
    assert_eq!(state.logistics_fuel_due(&data, &p, Cp::whole(1)), rate);
    assert_eq!(state.logistics_fuel_due(&data, &p, Cp::whole(5)), rate);
    assert_eq!(state.logistics_fuel_due(&data, &p, Cp::whole(6)), 2 * rate);
    state.logistics.moved.insert(
        id.clone(),
        super::SegmentCp {
            clock: state.clock,
            cycle: state.cycle,
            cp: Cp::whole(3),
        },
    );
    assert_eq!(state.logistics_fuel_due(&data, &p, Cp::whole(2)), 0);
    assert_eq!(state.logistics_fuel_due(&data, &p, Cp::whole(3)), rate);
}

#[test]
fn fuel_must_be_in_the_hex_49_15() {
    let data = data();
    let mut state = game(&data);
    let id = vehicle(&data, &mut state);
    let at = state.pieces[&id].location.clone();
    let side = state.pieces[&id].side;
    for d in state.dumps_at(side, &at) {
        state.logistics.dumps.get_mut(&d).unwrap().fuel = 0;
    }
    for c in state.carriers_at(side, &at, Supply::Fuel) {
        state.logistics.lots.get_mut(&c).unwrap().cargo.fuel = 0;
    }
    state.logistics.held.get_mut(&id).unwrap().fuel = 0;
    let err = state
        .plan_logistics_fuel(&data, std::slice::from_ref(&id), Cp::whole(1), None)
        .err()
        .expect("refused");
    assert_eq!(err.case, "49.15");
    assert!(state.unfuelled(&data, std::slice::from_ref(&id)));
}

#[test]
fn ammunition_is_paid_per_toe_point_50_14() {
    let data = data();
    let mut state = game(&data);
    let id = state
        .pieces
        .values()
        .find(|p| p.toe > 1 && state.pouch_capacity(&data, p) > 0 && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    let action = super::Action::Assault;
    let rate = state.ammo_rate(&data, &state.pieces[&id], action);
    let before = state.supply_held(state.pieces[&id].side).ammo;
    let mut events = Vec::new();
    let short = state.fire_volley(&data, &[(id.clone(), action, 1)], &mut events);
    assert!(short.is_empty());
    assert_eq!(
        state.supply_held(state.pieces[&id].side).ammo,
        before - rate
    );
    state.check_invariants(&data).unwrap();
}

#[test]
fn a_captor_uses_a_third_of_a_dump_s_ammunition_50_16() {
    let data = data();
    let mut state = game(&data);
    let dump = state
        .pieces
        .values()
        .find(|p| p.kind == PieceKind::Dump && p.side == Side::Axis && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    let before = state.logistics.dumps[&dump];
    let hex = state.pieces[&dump].hex().unwrap().clone();
    let mut events = Vec::new();
    state.capture(&dump, Side::Cw, &hex, &mut events);
    let after = state.logistics.dumps[&dump];
    assert_eq!(state.pieces[&dump].side, Side::Cw);
    assert_eq!(after.ammo, before.ammo.div_ceil(3));
    assert_eq!(after.fuel, before.fuel);
    state.check_invariants(&data).unwrap();
}

#[test]
fn a_load_is_a_mix_within_the_trucks_capacity_54_2() {
    let data = data();
    let state = game(&data);
    let (id, lot) = state
        .logistics
        .lots
        .iter()
        .find(|(_, l)| l.trucks.total() > 1)
        .expect("trucks");
    let full = state.cargo_capacity(&data, id, Supply::Ammo);
    let fuel = state.cargo_capacity(&data, id, Supply::Fuel);
    let mix = |ammo, fuel| Stock {
        ammo,
        fuel,
        ..Stock::default()
    };
    assert!(state.cargo_fits(&data, id, mix(full, 0)), "{lot:?}");
    assert!(state.cargo_fits(&data, id, mix(full / 2, fuel / 2)));
    assert!(!state.cargo_fits(&data, id, mix(full, 1)));
}

#[test]
fn the_other_side_s_supplies_are_hidden_3_61() {
    let data = data();
    let state = game(&data);
    let aliases = crate::view::Aliases::new([3; 32]);
    for open in [false, true] {
        let view = crate::view::view_for(&state, &data, &aliases, Some(Side::Cw), open);
        hides(&state, &view.expect("a view"), open);
    }
}

/// Open information shows which counters are dummies, as for supply
/// units; it never shows the stocks.
fn hides(state: &GameState, view: &serde_json::Value, open: bool) {
    for (id, p) in view["pieces"].as_object().unwrap() {
        if !open && p["side"] == serde_json::json!("axis") {
            assert_ne!(p["kind"], serde_json::json!("dummy-dump"), "{id}");
        }
    }
    let logistics = &view["logistics"];
    for key in ["held", "lots", "dumps", "moved"] {
        for id in logistics[key].as_object().into_iter().flatten() {
            assert!(!id.0.starts_with("supply:axis"), "{key}: {}", id.0);
            let real = PieceId::from(id.0.clone());
            assert!(state.pieces[&real].side == Side::Cw, "{key}: {}", id.0);
        }
    }
    assert!(logistics["ledger"].get("axis").is_none());
}

/// Takes every round out of a unit's pouches and its hex.
fn starve(state: &mut GameState, id: &PieceId) {
    let at = state.pieces[id].location.clone();
    let side = state.pieces[id].side;
    state.logistics.held.get_mut(id).unwrap().ammo = 0;
    for d in state.dumps_at(side, &at) {
        state.logistics.dumps.get_mut(&d).unwrap().ammo = 0;
    }
    for c in state.carriers_at(side, &at, Supply::Ammo) {
        state.logistics.lots.get_mut(&c).unwrap().cargo.ammo = 0;
    }
}

#[test]
fn a_unit_with_no_ammunition_may_not_plot_it_and_exerts_no_zoc_50_12() {
    let data = data();
    let mut state = game(&data);
    let (id, hex) = state
        .pieces
        .values()
        .filter(|p| p.toe > 0 && state.pouch_capacity(&data, p) > 0)
        .find_map(|p| Some((p.id.clone(), p.hex()?.clone())))
        .unwrap();
    let here: Vec<PieceId> = state.pieces_at(&hex).iter().map(|p| p.id.clone()).collect();
    for other in &here {
        if state.logistics.held.contains_key(other) {
            starve(&mut state, other);
        }
    }
    assert!(state.without_ammunition(&data, &id));
    assert!(!state.could_exert(&data, &hex));
    assert!(state.dry_stack(&data, &here));
    let err = state
        .check_volley(&data, &[(id, super::Action::Assault, 1)])
        .unwrap_err();
    assert_eq!(err.case, "50.15");
}

#[test]
fn a_tank_with_no_fuel_may_not_attack_49_4() {
    let data = data();
    let mut state = game(&data);
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.hex().is_some()
                && p.toe > 0
                && state.vehicle_rate(&data, p) > 0
                && state.parts(&data, p).iter().any(|x| x.armoured())
                && !state.is_base(&data, p.side, &p.location)
        })
        .expect("a tank unit on the map")
        .id
        .clone();
    assert!(!state.stalled(&data, &id));
    let at = state.pieces[&id].location.clone();
    let side = state.pieces[&id].side;
    state.logistics.held.get_mut(&id).unwrap().fuel = 0;
    for d in state.dumps_at(side, &at) {
        state.logistics.dumps.get_mut(&d).unwrap().fuel = 0;
    }
    for c in state.carriers_at(side, &at, Supply::Fuel) {
        state.logistics.lots.get_mut(&c).unwrap().cargo.fuel = 0;
    }
    assert!(state.stalled(&data, &id));
    let err = state
        .check_fuelled_attackers(&data, std::iter::once(id))
        .unwrap_err();
    assert_eq!(err.case, "49.4");
}
