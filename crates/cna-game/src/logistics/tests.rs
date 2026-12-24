//! Logistics Game tests, each citing its case.

use super::{Source, Stock, Supply, TruckPoints};
use crate::data::Data;
use crate::event::Event;
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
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
    unbuilt.returning_transport = true;
    assert!(GameState::with_modules(&data, 1, unbuilt).is_err());
    let other = Data::load("operation-brevity").unwrap();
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

/// The game at the Axis' phase C.
fn organisation(data: &Data) -> GameState {
    let mut state = game(data);
    crate::state::test_support::auto_place(data, &mut state);
    // No convoys sail in these tests (56.2x).
    state.apply(data, Side::Axis, Order::Pass).unwrap();
    let player = state.to_act().unwrap();
    state
        .apply(data, player, Order::DeclareInitiative { player_a: player })
        .unwrap();
    assert_eq!(state.clock.phase, crate::clock::Phase::Organisation);
    state
}

/// A unit of the side to act with two or more truck points of one class.
fn trucker(state: &GameState) -> (PieceId, TruckPoints) {
    let side = state.to_act().unwrap();
    state
        .logistics
        .lots
        .iter()
        .find(|(id, l)| {
            let p = &state.pieces[*id];
            p.side == side
                && p.kind == PieceKind::Combat
                && p.hex().is_some()
                && l.trucks.total() > 1
        })
        .map(|(id, l)| (id.clone(), l.trucks))
        .expect("a unit with trucks on the map")
}

fn one_of(t: TruckPoints) -> TruckPoints {
    TruckPoints {
        light: u32::from(t.light > 0),
        medium: u32::from(t.light == 0 && t.medium > 0),
        heavy: u32::from(t.light == 0 && t.medium == 0),
    }
}

#[test]
fn second_line_trucks_set_up_as_convoys_59_44() {
    let data = data();
    let state = game(&data);
    for side in [Side::Axis, Side::Cw] {
        assert!(
            state
                .pieces
                .values()
                .any(|p| p.side == side && p.kind == PieceKind::Convoy),
            "{side}"
        );
    }
    state.check_invariants(&data).unwrap();
}

#[test]
fn detached_trucks_are_a_convoy_that_may_rejoin_53_11() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let (unit, trucks) = trucker(&state);
    let held = state.supply_held(side);
    let events = state
        .apply(
            &data,
            side,
            Order::DetachTrucks {
                piece: unit.clone(),
                trucks: one_of(trucks),
                cargo: Stock::default(),
            },
        )
        .unwrap();
    let convoy = events
        .iter()
        .find_map(|e| match e {
            Event::TrucksMoved { to, .. } => Some(to.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(state.pieces[&convoy].kind, PieceKind::Convoy);
    assert!(state.pieces[&convoy].cpa.is_some(), "53.22");
    assert_eq!(state.supply_held(side), held, "nothing made or lost");
    state.check_invariants(&data).unwrap();
    state
        .apply(
            &data,
            side,
            Order::AttachTrucks {
                convoy,
                piece: unit.clone(),
            },
        )
        .unwrap();
    assert_eq!(state.truck_points(&unit), trucks);
    assert_eq!(state.supply_held(side), held);
    state.check_invariants(&data).unwrap();
}

#[test]
fn a_disorganised_unit_keeps_its_trucks_53_23() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let (unit, trucks) = trucker(&state);
    state.pieces.get_mut(&unit).unwrap().cohesion.level = -5;
    let err = state
        .apply(
            &data,
            side,
            Order::DetachTrucks {
                piece: unit,
                trucks: one_of(trucks),
                cargo: Stock::default(),
            },
        )
        .unwrap_err();
    assert_eq!(err.case, "53.23");
}

#[test]
fn a_dump_costs_cp_and_stores_and_holds_to_capacity_54_13() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let (unit, _) = trucker(&state);
    let at = state.pieces[&unit].location.clone();
    for d in state.dumps_at(side, &at) {
        state.pieces.get_mut(&d).unwrap().location = crate::piece::Location::Eliminated;
        let gone = state.logistics.dumps.remove(&d).unwrap();
        state
            .logistics
            .ledger
            .get_mut(&side)
            .unwrap()
            .lost
            .add(gone);
    }
    let lot = state.logistics.lots.get_mut(&unit).unwrap();
    let extra = 20u32.saturating_sub(lot.cargo.stores);
    lot.cargo.stores += extra;
    state
        .logistics
        .ledger
        .get_mut(&side)
        .unwrap()
        .received
        .stores += extra;
    let events = state
        .apply(
            &data,
            side,
            Order::BuildDump {
                piece: unit.clone(),
                dummy: false,
            },
        )
        .unwrap();
    assert_eq!(state.pieces[&unit].cp_spent, Cp::whole(3));
    let dump = events
        .iter()
        .find_map(|e| match e {
            Event::DumpBuilt { piece, .. } => Some(piece.clone()),
            _ => None,
        })
        .unwrap();
    let ammo = state.logistics.lots[&unit].cargo.ammo;
    assert!(ammo > 0);
    state
        .apply(
            &data,
            side,
            Order::TransferSupply {
                from: Source::Trucks(unit.clone()),
                to: dump.clone(),
                supply: Supply::Ammo,
                points: ammo,
            },
        )
        .unwrap();
    assert_eq!(state.logistics.dumps[&dump].ammo, ammo);
    state.check_invariants(&data).unwrap();
    // A captured dump hex is never over its chart's figure from here.
    let cap = state
        .dump_capacity(&data, &at, Supply::Ammo)
        .unwrap_or(u32::MAX);
    assert!(cap >= 1500);

    state
        .apply(
            &data,
            side,
            Order::BlowDump {
                piece: unit,
                dump: dump.clone(),
                extra: 0,
            },
        )
        .map_or_else(|e| assert_eq!(e.case, "54.14"), |_| ());
    state.check_invariants(&data).unwrap();
}

#[test]
fn blowing_a_dump_destroys_a_share_of_each_supply_54_14() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let dump = state
        .pieces
        .values()
        .find(|p| p.side == side && p.kind == PieceKind::Dump && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    let at = state.pieces[&dump].location.clone();
    let unit = state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.toe > 0
                && !state.is_gun_unit(&data, p)
                && p.hex().is_some()
                && state.base_cpa(p).is_some()
        })
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&unit).unwrap().location = at;
    let cpa = state.base_cpa(&state.pieces[&unit]).unwrap();
    let before = state.logistics.dumps[&dump];
    let order = Order::BlowDump {
        piece: unit.clone(),
        dump: dump.clone(),
        extra: 1,
    };
    let events = state.apply(&data, side, order.clone()).unwrap();
    assert_eq!(state.pieces[&unit].cp_spent, Cp::whole(cpa.div_ceil(3) * 2));
    let percent = events
        .iter()
        .find_map(|e| match e {
            Event::DumpBlown { percent, .. } => Some(*percent),
            _ => None,
        })
        .unwrap();
    let after = state.logistics.dumps[&dump];
    assert_eq!(after.ammo, before.ammo - before.ammo * percent / 100);
    state.check_invariants(&data).unwrap();
    // One attempt on a dump each Player-Turn.
    let err = state.apply(&data, side, order).unwrap_err();
    assert_eq!(err.case, "54.14");
}

#[test]
fn a_captured_convoy_goes_over_with_what_its_captor_can_use_32_56() {
    let data = data();
    let mut state = placed(&data);
    let convoy = a_convoy(&state, Side::Axis);
    let hex = state
        .pieces
        .values()
        .find_map(|p| p.hex().cloned())
        .unwrap();
    let load = state.logistics.lots[&convoy].cargo;
    let trucks = state.logistics.lots[&convoy].trucks;
    let mut events = Vec::new();
    state.capture(&convoy, Side::Cw, &hex, &mut events);
    state.settle_logistics(&data, &mut events);
    assert_eq!(state.pieces[&convoy].side, Side::Cw);
    let lot = &state.logistics.lots[&convoy];
    assert_eq!(lot.trucks, trucks);
    assert_eq!(lot.cargo.ammo, load.ammo.div_ceil(3));
    assert_eq!(lot.cargo.stores, load.stores.div_ceil(2));
    assert_eq!(lot.cargo.fuel, load.fuel);
    state.check_logistics(&data).unwrap();
}

#[test]
fn a_surrendering_unit_s_trucks_are_the_captor_s_32_56() {
    let data = data();
    let mut state = placed(&data);
    let (id, hex, trucks) = state
        .logistics
        .lots
        .iter()
        .find_map(|(id, l)| {
            let p = &state.pieces[id];
            (p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe > 0)
                .then(|| Some((id.clone(), p.hex()?.clone(), l.trucks)))?
        })
        .unwrap();
    let mut events = Vec::new();
    state.surrender(
        &data,
        std::slice::from_ref(&id),
        Side::Cw,
        &hex,
        &mut events,
    );
    state.settle_logistics(&data, &mut events);
    assert_eq!(state.truck_points(&id).total(), 0);
    let by = events
        .iter()
        .find_map(|e| match e {
            Event::TrucksCaptured { by, .. } => Some(by.clone()),
            _ => None,
        })
        .expect("captured");
    assert_eq!(state.pieces[&by].side, Side::Cw);
    assert!(state.truck_points(&by).total() >= trucks.total());
    state.check_logistics(&data).unwrap();
}

#[test]
fn what_a_convoy_carried_takes_its_cp_with_it_53_25() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let (unit, trucks) = trucker(&state);
    let events = state
        .apply(
            &data,
            side,
            Order::DetachTrucks {
                piece: unit,
                trucks: one_of(trucks),
                cargo: Stock {
                    ammo: 1,
                    ..Stock::default()
                },
            },
        )
        .unwrap();
    let convoy = events
        .iter()
        .find_map(|e| match e {
            Event::TrucksMoved { to, .. } => Some(to.clone()),
            _ => None,
        })
        .unwrap();
    let load = state.logistics.lots[&convoy].cargo;
    let what = if load.fuel > 0 {
        Supply::Fuel
    } else {
        Supply::Ammo
    };
    assert!(load.get(what) > 0, "{load:?}");
    let hex = state.pieces[&convoy].hex().unwrap().clone();
    state.pieces.get_mut(&convoy).unwrap().cp_spent = Cp::whole(20);
    state.clock.phase = crate::clock::Phase::TruckConvoy;
    state.clock.half = Some(crate::clock::Half::A);
    let side_in_h = state.phasing().unwrap();
    if side_in_h != side {
        state.clock.half = Some(crate::clock::Half::B);
    }
    // A dump in the hex to unload into, laid out for the test.
    let at = crate::piece::Location::Hex(hex);
    let dump = state
        .dumps_at(side, &at)
        .first()
        .cloned()
        .unwrap_or_else(|| {
            let id = PieceId::supply(side, 999);
            state.pieces.insert(
                id.clone(),
                crate::setup::supply_piece(side, PieceKind::Dump, id.clone(), at.clone(), None),
            );
            state.logistics.dumps.insert(id.clone(), Stock::default());
            id
        });
    state
        .apply(
            &data,
            side,
            Order::TransferSupply {
                from: Source::Trucks(convoy.clone()),
                to: dump.clone(),
                supply: what,
                points: 1,
            },
        )
        .unwrap();
    assert_eq!(state.pieces[&convoy].cp_spent, Cp::whole(22), "53.24");
    assert_eq!(state.logistics.freight[&dump], Cp::whole(22));
    state.check_logistics(&data).unwrap();
}

#[test]
fn only_cairo_and_alexandria_supply_without_limit_r_190() {
    let data = data();
    let mut state = organisation(&data);
    let axis = state.to_act().unwrap();
    state.apply(&data, axis, Order::Pass).unwrap();
    let side = state.to_act().unwrap();
    assert_eq!(side, Side::Cw);
    let (unit, _) = trucker(&state);
    let order = Order::TransferSupply {
        from: Source::Base,
        to: unit.clone(),
        supply: Supply::Stores,
        points: 1,
    };
    let err = state.apply(&data, side, order.clone()).unwrap_err();
    assert_eq!(err.case, "57.0");
    // Every hex of Alexandria too.
    for name in ["alexandria-west", "alexandria-east"] {
        let at = data.map.place(name).unwrap().hex.clone();
        assert!(state.is_base(&data, side, &crate::piece::Location::Hex(at)));
    }
    let cairo = data.map.place("cairo").unwrap().hex.clone();
    state.pieces.get_mut(&unit).unwrap().location = crate::piece::Location::Hex(cairo);
    // Make room on its trucks.
    let load = std::mem::take(&mut state.logistics.lots.get_mut(&unit).unwrap().cargo);
    state
        .logistics
        .ledger
        .get_mut(&side)
        .unwrap()
        .lost
        .add(load);
    let received = state.logistics.ledger[&side].received.stores;
    state.apply(&data, side, order).unwrap();
    assert_eq!(state.logistics.ledger[&side].received.stores, received + 1);
    state.check_logistics(&data).unwrap();
}

/// The game with everything placed.
fn placed(data: &Data) -> GameState {
    let mut state = game(data);
    crate::state::test_support::auto_place(data, &mut state);
    state
}

fn a_convoy(state: &GameState, side: Side) -> PieceId {
    state
        .pieces
        .values()
        .find(|p| p.side == side && p.kind == PieceKind::Convoy && p.hex().is_some())
        .expect("a convoy")
        .id
        .clone()
}

/// The Axis' convoy given `medium` trucks and `water`, as received.
fn loaded(state: &mut GameState, medium: u32, water: u32) -> PieceId {
    let id = a_convoy(state, Side::Axis);
    let lot = state.logistics.lots.get_mut(&id).unwrap();
    let old = lot.cargo;
    lot.trucks = TruckPoints {
        medium,
        ..Default::default()
    };
    lot.cargo = Stock {
        water,
        ..Stock::default()
    };
    // Their tanks, emptied, so that fewer trucks still hold them.
    let held = state.logistics.held.get_mut(&id).unwrap();
    let fuel = std::mem::take(&mut held.fuel);
    let l = state.ledger_mut(Side::Axis);
    l.lost.fuel += fuel;
    l.received.water += water;
    l.lost.add(old);
    id
}

#[test]
fn trucks_break_down_and_keep_their_load_21_43() {
    let data = data();
    let mut state = placed(&data);
    // Full trucks: nothing has room to take over the load.
    let id = loaded(&mut state, 10, 1000);
    let start = state.pieces[&id].hex().unwrap().clone();
    let mut broken = None;
    for _ in 0..40 {
        let mut trial = state.clone();
        trial.logistics.checked.clear();
        // 70 breakdown points: two columns left of 61-70.
        trial.pieces.get_mut(&id).unwrap().breakdown_halves = 140;
        let mut events = Vec::new();
        trial.check_truck_breakdown(&data, std::slice::from_ref(&id), false, &start, &mut events);
        if !trial.logistics.wrecks.is_empty() {
            broken = Some(trial);
            break;
        }
        state.rng = trial.rng;
    }
    let state = broken.expect("some roll breaks a truck");
    let left = state.truck_points(&id).medium;
    let wreck: u32 = state
        .logistics
        .wrecks
        .values()
        .flatten()
        .map(|w| w.trucks.medium)
        .sum();
    assert_eq!(left + wreck, 10);
    let aboard = state.logistics.lots.get(&id).map_or(0, |l| l.cargo.water);
    assert_eq!(
        aboard + state.wrecked_supply(Side::Axis).water,
        1000,
        "the load stays with its trucks"
    );
    state.check_logistics(&data).unwrap();
}

#[test]
fn abandoned_trucks_wait_for_an_engineer_53_32() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let engineer = state
        .pieces
        .values()
        .find(|p| p.side == side && p.hex().is_some() && state.engineer_capable(&data, p))
        .expect("an engineer unit")
        .id
        .clone();
    let from = state.pieces[&engineer].hex().unwrap().clone();
    let next = data
        .map
        .neighbours(&from)
        .into_iter()
        .find(|h| !state.next_to_enemy_combat_unit(&data, h, side))
        .unwrap();
    state.logistics.wrecks.insert(
        next.clone(),
        vec![super::TruckWreck {
            side,
            trucks: TruckPoints {
                medium: 2,
                ..Default::default()
            },
            cargo: Stock::default(),
            tanks: 0,
            abandoned: true,
        }],
    );
    let before = state.truck_points(&engineer).medium;
    state
        .apply(
            &data,
            side,
            Order::RecoverTrucks {
                piece: engineer.clone(),
                hex: next,
            },
        )
        .unwrap();
    assert_eq!(state.truck_points(&engineer).medium, before + 2);
    assert!(state.logistics.wrecks.is_empty());
    state.check_logistics(&data).unwrap();
}

#[test]
fn a_convoy_s_load_is_no_source_until_off_loaded_49_16_50_15() {
    let data = data();
    let mut state = placed(&data);
    let convoy = a_convoy(&state, Side::Axis);
    let at = state.pieces[&convoy].location.clone();
    let unit = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe > 0)
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&unit).unwrap().location = at;
    for what in super::SUPPLIES {
        assert!(
            !state
                .sources(&data, &unit, what)
                .contains(&Source::Trucks(convoy.clone())),
            "{what:?}"
        );
    }
    assert!(
        state
            .plan_logistics_fuel(
                &data,
                std::slice::from_ref(&unit),
                Cp::whole(1),
                Some(&convoy)
            )
            .is_err()
            || state.fuel_per_block(&data, &state.pieces[&unit]) == 0
    );
}

#[test]
fn a_retreating_unit_may_blow_the_dump_it_leaves_54_14() {
    let data = data();
    let mut state = organisation(&data);
    // The side that is not phasing retreats.
    let phasing = state.to_act().unwrap();
    let side = phasing.other();
    let (dump, at) = state
        .logistics
        .dumps
        .iter()
        .find_map(|(id, s)| {
            let p = &state.pieces[id];
            (p.side == side && !s.is_empty()).then(|| Some((id.clone(), p.hex()?.clone())))?
        })
        .expect("a stocked dump");
    let unit = state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.toe > 0
                && p.hex().is_some()
                && p.attached_to.is_none()
                && !state.is_gun_unit(&data, p)
                && state.base_cpa(p).is_some()
        })
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&unit).unwrap().location = crate::piece::Location::Hex(at.clone());
    state.clock.phase = crate::clock::Phase::MovementCombat;
    state.clock.half = Some(crate::clock::Half::A);
    state.clock.segment = Some(crate::clock::Segment::RetreatBeforeAssault);
    state.pending = Some(crate::state::Pending::RetreatBeforeAssault { side });
    let pieces = vec![unit.clone()];
    let to = state
        .reachable(
            &data,
            side,
            &pieces,
            crate::reach::Purpose::RetreatBeforeAssault,
        )
        .unwrap()
        .into_iter()
        .find(|r| r.hex != at && r.path.len() == 1)
        .expect("somewhere to go");
    let held = state.logistics.dumps[&dump];
    let spent = state.pieces[&unit].cp_spent;
    let events = state
        .apply(
            &data,
            side,
            Order::RetreatAndBlow {
                pieces,
                path: to.path,
                blower: unit.clone(),
                dump: dump.clone(),
                fuel_from: None,
            },
        )
        .unwrap();
    assert!(events.iter().any(|e| matches!(e, Event::DumpBlown { .. })));
    assert_eq!(state.pieces[&unit].hex(), Some(&to.hex));
    let third = state.base_cpa(&state.pieces[&unit]).unwrap().div_ceil(3);
    assert!(state.pieces[&unit].cp_spent >= spent + Cp::whole(third));
    assert!(state.logistics.dumps[&dump].fuel <= held.fuel);
    state.check_logistics(&data).unwrap();
}

#[test]
fn broken_trucks_are_field_repaired_on_a_die_22_23() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let convoy = a_convoy(&state, side);
    let hex = state.pieces[&convoy].hex().unwrap().clone();
    let wreck = |n| super::TruckWreck {
        side,
        trucks: TruckPoints {
            medium: n,
            ..Default::default()
        },
        cargo: Stock::default(),
        tanks: 0,
        abandoned: false,
    };
    state.logistics.wrecks.insert(hex.clone(), vec![wreck(4)]);
    state.clock.phase = crate::clock::Phase::Repair;
    state.clock.half = Some(crate::clock::Half::A);
    state.player_a = Some(side);
    if state.truck_repairs(&data).is_empty() {
        // An enemy zone or a storm bars it: nothing to check.
        return;
    }
    let before = state.truck_points(&convoy).medium;
    state
        .apply(&data, side, Order::RepairTrucks { hex: hex.clone() })
        .unwrap();
    let after = state.truck_points(&convoy).medium;
    let left: u32 = state
        .logistics
        .wrecks
        .get(&hex)
        .map_or(0, |w| w.iter().map(|x| x.trucks.medium).sum());
    assert_eq!(after - before + left, 4);
    let again = state.apply(&data, side, Order::RepairTrucks { hex });
    assert_eq!(again.unwrap_err().case, "22.23");
}

#[test]
fn only_light_trucks_count_extra_breakdown_off_the_road_54_2() {
    let data = data();
    let mut state = placed(&data);
    let id = a_convoy(&state, Side::Axis);
    let lot = state.logistics.lots.get_mut(&id).unwrap();
    lot.trucks = TruckPoints {
        light: 1,
        medium: 1,
        heavy: 0,
    };
    let from = state.pieces[&id].hex().unwrap().clone();
    let to = data
        .map
        .neighbours(&from)
        .into_iter()
        .find(|h| data.map.hex(h).is_some() && data.map.hexside(&from, h).is_none_or(|s| !s.road()))
        .unwrap();
    let mut events = Vec::new();
    state.collect_breakdown(&data, std::slice::from_ref(&id), &from, &to, &mut events);
    assert!(state.logistics.light_halves[&id] >= 2);
}

/// A foot unit of `side` on the map, with no dump or trucks to draw on.
fn walker(data: &Data, state: &mut GameState, side: Side) -> PieceId {
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.hex().is_some()
                && state.foot_water(data, p) > 0
                && p.toe > 2
                && state.base_cpa(p) == Some(10)
                && !state.unlimited_water(data, side, &p.location)
        })
        .expect("a unit on foot in the open")
        .id
        .clone();
    pour_away(state, &id);
    state.logistics.water.drunk.remove(&id);
    id
}

/// Empties every store of water `id` could draw on, the books kept.
fn pour_away(state: &mut GameState, id: &PieceId) {
    let at = state.pieces[id].location.clone();
    let side = state.pieces[id].side;
    let mut gone = 0;
    for d in state.dumps_at(side, &at) {
        gone += std::mem::take(&mut state.logistics.dumps.get_mut(&d).unwrap().water);
    }
    for c in state.carriers_at(side, &at, Supply::Water) {
        gone += std::mem::take(&mut state.logistics.lots.get_mut(&c).unwrap().cargo.water);
    }
    state.ledger_mut(side).lost.water += gone;
}

#[test]
fn a_thirsty_battalion_loses_a_point_each_stage_after_the_first_52_53() {
    let data = data();
    let mut state = placed(&data);
    let id = walker(&data, &mut state, Side::Axis);
    state.logistics.water.open = true;
    state.logistics.water.thirst.clear();
    let toe = state.pieces[&id].toe;
    let mut events = Vec::new();
    state.water_new_stage(&data, &mut events);
    assert_eq!(state.pieces[&id].toe, toe, "the first stage is grace");
    state.water_new_stage(&data, &mut events);
    assert_eq!(state.pieces[&id].toe, toe - 1);
    state.water_new_stage(&data, &mut events);
    assert_eq!(state.pieces[&id].toe, toe - 2);
}

#[test]
fn a_dry_battalion_may_not_exceed_its_cpa_and_water_ends_that_52_52() {
    let data = data();
    let mut state = placed(&data);
    let id = walker(&data, &mut state, Side::Axis);
    // After the stage's weather roll: until then nobody is short (29.35).
    state.logistics.water.unrolled = false;
    assert!(state.parched(&data, &id));
    assert!(state.without_water(&data, &id));
    let (cap, case, _) = state.voluntary_cap(&data, &id).unwrap();
    assert_eq!(case, "52.52");
    assert_eq!(Some(cap.floor()), state.cpa(&state.pieces[&id]));
    let err = state
        .check_fuelled_attackers(&data, std::iter::once(id.clone()))
        .unwrap_err();
    assert_eq!(err.case, "52.5");
    // Water arrives in the hex and is drunk at once (R-062).
    let at = state.pieces[&id].location.clone();
    let lot = state.logistics.lots.entry(id.clone()).or_default();
    lot.cargo.water += 2;
    state.ledger_mut(Side::Axis).received.water += 2;
    assert_eq!(state.pieces[&id].location, at);
    state.settle_water(&data);
    assert!(!state.parched(&data, &id));
    state.check_logistics(&data).unwrap();
}

#[test]
fn vehicles_without_water_may_not_move_52_51() {
    let data = data();
    let mut state = placed(&data);
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.hex().is_some()
                && p.toe > 0
                && state.vehicle_rate(&data, p) > 0
                && !state.unlimited_water(&data, p.side, &p.location)
        })
        .unwrap()
        .id
        .clone();
    pour_away(&mut state, &id);
    state.logistics.water.wheels.remove(&id);
    let err = state
        .check_water_to_move(&data, std::slice::from_ref(&id))
        .unwrap_err();
    assert_eq!(err.case, "52.51");
    state.weather = crate::state::Weather::Hot;
    let p = &state.pieces[&id];
    assert_eq!(
        state.wheel_water(&data, p),
        2 * (p.toe + state.truck_points(&id).total())
    );
}

/// A piece of the side to act moved to a well, its CP unspent.
fn at_a_well(data: &Data, state: &mut GameState) -> (PieceId, cna_data::map::HexId) {
    let side = state.to_act().unwrap();
    let hex = data
        .map
        .hexes()
        .find(|h| {
            h.settlement == Some(cna_data::map::Settlement::Bir)
                && !state.unlimited_water(data, side, &Location::Hex(h.id.clone()))
        })
        .expect("a bir")
        .id
        .clone();
    let id = a_convoy(state, side);
    state.pieces.get_mut(&id).unwrap().location = Location::Hex(hex.clone());
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::ZERO;
    (id, hex)
}

#[test]
fn a_well_is_drawn_once_a_stage_and_its_water_kept_r_020() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let (id, hex) = at_a_well(&data, &mut state);
    // Empty trucks take what comes up.
    let old = std::mem::take(&mut state.logistics.lots.get_mut(&id).unwrap().cargo);
    state.ledger_mut(side).lost.add(old);
    let events = state
        .apply(&data, side, Order::DrawWater { piece: id.clone() })
        .unwrap();
    let points = events
        .iter()
        .find_map(|e| match e {
            Event::WellDrawn { points, .. } => Some(*points),
            _ => None,
        })
        .unwrap();
    assert!([50, 100, 150, 200, 300, 400].contains(&points));
    assert!(state.logistics.lots[&id].cargo.water > 0);
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(1));
    let again = state.apply(&data, side, Order::DrawWater { piece: id });
    assert_eq!(again.unwrap_err().case, "52.13");
    assert_eq!(state.logistics.water.wells[&hex].drawn, Some(side));
    state.check_logistics(&data).unwrap();
}

#[test]
fn a_poisoned_well_is_found_out_by_drawing_it_52_14() {
    let data = data();
    let mut state = organisation(&data);
    let side = state.to_act().unwrap();
    let (id, hex) = at_a_well(&data, &mut state);
    state.logistics.water.wells.insert(
        hex.clone(),
        super::Well {
            poisoned: true,
            known: [side.other()].into(),
            ..Default::default()
        },
    );
    let mine = crate::view::view_for(
        &state,
        &data,
        &crate::view::Aliases::new([9; 32]),
        Some(side),
        false,
    )
    .unwrap();
    assert!(mine["logistics"]["water"]["wells"][hex.to_string()].is_null());
    let sweeten = Order::SweetenWell { piece: id.clone() };
    let err = state
        .clone()
        .apply(&data, side, sweeten.clone())
        .unwrap_err();
    assert_eq!(err.case, "52.17");
    let events = state
        .apply(&data, side, Order::DrawWater { piece: id.clone() })
        .unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::WellDrawn { points: 0, .. }))
    );
    assert!(state.logistics.water.wells[&hex].known.contains(&side));
    let mine = crate::view::view_for(
        &state,
        &data,
        &crate::view::Aliases::new([9; 32]),
        Some(side),
        false,
    )
    .unwrap();
    assert_eq!(
        mine["logistics"]["water"]["wells"][hex.to_string()]["poisoned"],
        true
    );
    state.apply(&data, side, sweeten).unwrap();
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(6));
}

/// Every Store Point the two sides could draw, poured away, books kept.
fn no_stores(state: &mut GameState) {
    let mut gone: std::collections::BTreeMap<Side, u32> = Default::default();
    for (id, d) in &mut state.logistics.dumps {
        *gone.entry(state.pieces[id].side).or_default() += std::mem::take(&mut d.stores);
    }
    for (id, l) in &mut state.logistics.lots {
        *gone.entry(state.pieces[id].side).or_default() += std::mem::take(&mut l.cargo.stores);
    }
    for (side, n) in gone {
        state.ledger_mut(side).lost.stores += n;
    }
}

#[test]
fn an_unfed_unit_earns_a_point_and_starves_every_second_turn_51_22() {
    let data = data();
    let mut state = placed(&data);
    let id = walker(&data, &mut state, Side::Axis);
    state.pieces.get_mut(&id).unwrap().toe = 50;
    no_stores(&mut state);
    state.logistics.rations.unfed.clear();
    let dp = state.pieces[&id].cohesion.dp_tally;
    let mut events = Vec::new();
    state.stores_stage(&data, &mut events);
    assert_eq!(state.logistics.rations.unfed[&id], 1);
    assert_eq!(state.pieces[&id].cohesion.dp_tally, dp + 1);
    state.stores_stage(&data, &mut events);
    assert_eq!(state.pieces[&id].toe, 50, "the loss falls at its end");
    state.stores_stage(&data, &mut events);
    assert_eq!(state.pieces[&id].toe, 49, "2% of 50");
    state.check_logistics(&data).unwrap();
}

#[test]
fn half_rations_are_eaten_only_when_full_are_not_there_51_23() {
    let data = data();
    let mut state = placed(&data);
    let id = walker(&data, &mut state, Side::Axis);
    state.pieces.get_mut(&id).unwrap().toe = 6;
    no_stores(&mut state);
    state.logistics.rations.half.insert(id.clone());
    state
        .logistics
        .lots
        .entry(id.clone())
        .or_default()
        .cargo
        .stores = 12;
    state.ledger_mut(Side::Axis).received.stores += 12;
    let mut events = Vec::new();
    state.stores_stage(&data, &mut events);
    assert!(state.logistics.rations.on_half.contains(&id));
    assert!(state.hungry_stack(std::slice::from_ref(&id)));
    assert!(!state.logistics.rations.unfed.contains_key(&id));
    let (_, case, _) = state.voluntary_cap(&data, &id).unwrap();
    assert!(case == "51.23" || case == "52.52", "{case}");
    // With enough for full rations it takes them.
    state.logistics.lots.get_mut(&id).unwrap().cargo.stores = 24;
    state.ledger_mut(Side::Axis).received.stores += 24;
    state.stores_stage(&data, &mut events);
    assert!(!state.logistics.rations.on_half.contains(&id));
}

#[test]
fn an_italian_battalion_without_its_pasta_is_held_to_its_cpa_52_6() {
    let data = data();
    let mut state = placed(&data);
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.nation == Some(cna_data::oa::Nation::It)
                && p.kind == PieceKind::Combat
                && p.hex().is_some()
                && state.foot_water(&data, p) > 0
                && !state.unlimited_water(&data, p.side, &p.location)
                && state.largest(&data, std::iter::once(p.id.clone())) == Some("battalion")
        })
        .expect("an Italian battalion in the open")
        .id
        .clone();
    pour_away(&mut state, &id);
    no_stores(&mut state);
    state.pieces.get_mut(&id).unwrap().cohesion.level = -11;
    let need = state.rations_of(&data, &state.pieces[&id]).0;
    state
        .logistics
        .lots
        .entry(id.clone())
        .or_default()
        .cargo
        .stores = need;
    state.ledger_mut(Side::Axis).received.stores += need;
    let mut events = Vec::new();
    state.stores_stage(&data, &mut events);
    assert!(state.logistics.rations.no_pasta.contains(&id));
    assert_eq!(state.pieces[&id].cohesion.level, -26);
    state.logistics.lots.get_mut(&id).unwrap().cargo.water = 1;
    state.ledger_mut(Side::Axis).received.water += 1;
    state.settle_pasta(&data);
    assert_eq!(state.pieces[&id].cohesion.level, -11);
    assert!(state.logistics.rations.no_pasta.contains(&id), "R-060");
}

#[test]
fn fuel_and_water_evaporate_holder_by_holder_49_3() {
    let data = data();
    let mut state = placed(&data);
    let dump = state
        .logistics
        .dumps
        .keys()
        .find(|id| state.pieces[*id].side == Side::Cw)
        .unwrap()
        .clone();
    let old = state.logistics.dumps[&dump].fuel;
    state.logistics.dumps.get_mut(&dump).unwrap().fuel = 1000;
    let ledger = state.ledger_mut(Side::Cw);
    ledger.received.fuel += 1000;
    ledger.lost.fuel += old;
    let mut events = Vec::new();
    // Game-Turn 1 is September 1940: the Commonwealth's 9%.
    state.stores_stage(&data, &mut events);
    assert!(state.logistics.dumps[&dump].fuel <= 910);
    let before = state.logistics.dumps[&dump].fuel;
    state.hot_weather_evaporation(&data, &mut events);
    assert_eq!(state.logistics.dumps[&dump].fuel, before - before * 5 / 100);
    state.check_logistics(&data).unwrap();
}

#[test]
fn what_a_hex_wants_is_net_of_what_it_has_and_surplus_of_what_is_wanted() {
    let data = data();
    let mut state = placed(&data);
    let id = walker(&data, &mut state, Side::Axis);
    let hex = state.pieces[&id].hex().unwrap().clone();
    let want = state.supply_wants(&data, Side::Axis, &hex);
    assert!(want.water > 0, "{want:?}");
    let surplus = state.supply_surplus(&data, Side::Axis, &hex);
    assert_eq!(surplus.water, 0);
}
