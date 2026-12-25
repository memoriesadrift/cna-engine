//! The phases that wait for sea transport (30.52, 32.36), 30.57's
//! reduction and the Axis's coastal shipping (32.35).

use super::*;
use crate::clock::{Half, Phase};
use crate::data::Data;
use crate::order::Order;
use crate::piece::{Location, PieceKind};
use crate::state::Modules;
use crate::state::test_support::auto_place;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

fn pid(s: &str) -> PieceId {
    PieceId::from(s.to_owned())
}

fn at_port(data: &Data, port: &str) -> Location {
    Location::Hex(port_hexes(data, port)[0].clone())
}

/// A game with every port emptied, at `phase` of Game-Turn 2.
fn empty_ports(data: &Data, modules: Modules, phase: Phase, side: Side) -> GameState {
    let mut s = GameState::with_modules(data, 7, modules).unwrap();
    auto_place(data, &mut s);
    s.pending = None;
    s.player_a = Some(side);
    s.initiative = Some(Side::Axis);
    s.clock.game_turn = 2;
    s.clock.half = (phase != Phase::Arrival).then_some(Half::A);
    s.clock.phase = phase;
    s.clock.segment = None;
    s.pieces.retain(|_, p| {
        p.kind != PieceKind::SupplyUnit && crate::logistics::port_at(data, &p.location).is_none()
    });
    s
}

/// A counter of `side`'s of `kind`, put in `port` under `id`.
fn put(data: &Data, s: &mut GameState, kind: PieceKind, side: Side, port: &str, id: &str) {
    let mut p = s
        .pieces
        .values()
        .find(|p| p.side == side && p.kind == kind)
        .cloned()
        .unwrap_or_else(|| {
            let fresh = GameState::with_modules(data, 7, Modules::ALL).unwrap();
            fresh
                .pieces
                .values()
                .find(|p| p.side == side && p.kind == kind)
                .cloned()
                .expect("such a counter")
        });
    p.id = pid(id);
    p.parent = None;
    p.attached_to = None;
    p.motorised = 0;
    p.location = at_port(data, port);
    s.pieces.insert(p.id.clone(), p);
}

#[test]
fn the_truck_convoy_phase_opens_for_a_troop_transfer_alone_30_52() {
    let data = data();
    let mut s = empty_ports(&data, Modules::ALL, Phase::TruckConvoy, Side::Cw);
    let mut bare = s.clone();
    put(
        &data,
        &mut s,
        PieceKind::Combat,
        Side::Cw,
        "alexandria",
        "unit:cw:sas",
    );
    let mut off = s.clone();
    off.modules.land_rules_2 = false;
    s.advance(&data, &mut Vec::new());
    assert_eq!(s.clock.phase, Phase::TruckConvoy);
    assert!(!s.sea_move_options(&data, Side::Cw).is_empty());
    off.advance(&data, &mut Vec::new());
    assert_ne!(off.clock.phase, Phase::TruckConvoy);
    bare.advance(&data, &mut Vec::new());
    assert_ne!(bare.clock.phase, Phase::TruckConvoy, "nobody to ship");
}

#[test]
fn the_commonwealth_ships_a_supply_unit_as_convoys_arrive_32_36() {
    let data = data();
    let mut s = empty_ports(&data, Modules::ALL, Phase::Arrival, Side::Cw);
    put(
        &data,
        &mut s,
        PieceKind::SupplyUnit,
        Side::Cw,
        "alexandria",
        "supply:cw:99",
    );
    let mut declines = s.clone();
    let mut events = Vec::new();
    s.advance(&data, &mut events);
    assert_eq!(s.clock.phase, Phase::Arrival);
    assert_eq!(s.to_act(), Some(Side::Cw));
    let order = Order::Land(LandOrder::ShipSupplyUnit {
        piece: pid("supply:cw:99"),
        to: "tobruk".into(),
    });
    s.apply(&data, Side::Cw, order).unwrap();
    assert_eq!(
        s.pieces[&pid("supply:cw:99")].location,
        at_port(&data, "tobruk")
    );
    assert_ne!(s.clock.phase, Phase::Arrival);
    declines.advance(&data, &mut Vec::new());
    declines.apply(&data, Side::Cw, Order::Pass).unwrap();
    assert_ne!(declines.clock.phase, Phase::Arrival);
}

#[test]
fn each_stacking_point_landed_takes_a_tenth_off_the_port_30_57() {
    let data = data();
    let mut s = empty_ports(&data, Modules::ALL, Phase::TruckConvoy, Side::Cw);
    let whole = s.port_capacity(&data, "benghazi");
    let now = s.now();
    s.land2.troops_landed.insert("benghazi".into(), (now, 2));
    assert_eq!(s.port_capacity(&data, "benghazi"), whole * 8 / 10);
    s.clock.stage += 1;
    assert_eq!(s.port_capacity(&data, "benghazi"), whole);
}

#[test]
fn coastal_shipping_carries_two_axis_supply_units_a_stage_32_35() {
    let data = data();
    let mut s = empty_ports(&data, Modules::ALL, Phase::TruckConvoy, Side::Axis);
    for n in 1..=3 {
        let id = format!("supply:it:9{n}");
        put(
            &data,
            &mut s,
            PieceKind::SupplyUnit,
            Side::Axis,
            "benghazi",
            &id,
        );
    }
    let order = |n: u8| {
        Order::Land(LandOrder::ShipSupplyUnit {
            piece: pid(&format!("supply:it:9{n}")),
            to: "tripoli".into(),
        })
    };
    s.apply(&data, Side::Axis, order(1)).unwrap();
    s.apply(&data, Side::Axis, order(2)).unwrap();
    assert_eq!(
        s.apply(&data, Side::Axis, order(3)).unwrap_err().case,
        "32.35"
    );
}

#[test]
fn a_supply_unit_sails_once_a_stage_32_35() {
    let data = data();
    let mut s = empty_ports(&data, Modules::ALL, Phase::TruckConvoy, Side::Axis);
    let id = "supply:it:91";
    let kind = PieceKind::SupplyUnit;
    put(&data, &mut s, kind, Side::Axis, "benghazi", id);
    let order = |to: &str| {
        Order::Land(LandOrder::ShipSupplyUnit {
            piece: pid(id),
            to: to.into(),
        })
    };
    s.apply(&data, Side::Axis, order("tripoli")).unwrap();
    let e = s.apply(&data, Side::Axis, order("benghazi")).unwrap_err();
    assert_eq!(e.case, "32.35");
}
