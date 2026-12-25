//! Ships to Valletta and back (30.18).

use super::*;
use crate::clock::Phase;
use crate::data::Data;
use crate::order::Order;
use crate::piece::{Location, PieceKind, Port};
use crate::state::Modules;
use crate::state::test_support::auto_place;

#[test]
fn a_ship_passes_to_valletta_in_a_stage_and_returns_only_to_alexandria_30_18() {
    let data = Data::load("grazianis-offensive").unwrap();
    let mut s = GameState::with_modules(&data, 7, Modules::ALL).unwrap();
    auto_place(&data, &mut s);
    s.pending = None;
    s.player_a = Some(Side::Cw);
    s.clock.game_turn = 10;
    s.clock.half = None;
    s.clock.phase = Phase::CwFleet;
    let mut ships = Vec::new();
    for n in 0..6 {
        let id = PieceId::from(format!("ship:cw:test-{n}"));
        let mut p = s.pieces.values().next().unwrap().clone();
        p.id = id.clone();
        p.side = Side::Cw;
        p.kind = PieceKind::Ship;
        p.location = Location::Port(Port::Alexandria);
        s.pieces.insert(id.clone(), p);
        ships.push(id);
    }
    // The real ship whose row the test ships borrow.
    let real = crate::fleet::ship_id("valiant");
    let mut p = s.pieces[&ships[0]].clone();
    p.id = real.clone();
    s.pieces.insert(real.clone(), p);
    s.fleet.insert(real.clone(), Default::default());
    for id in &ships[1..] {
        s.fleet.insert(id.clone(), Default::default());
    }
    let order = Order::Land(LandOrder::Valletta { ship: real.clone() });
    s.apply(&data, Side::Cw, order.clone()).unwrap();
    assert_eq!(s.pieces[&real].location, Location::Port(Port::Valletta));
    assert!(!s.free_to_sail(&data, &real), "nowhere but Alexandria");
    let again = s.apply(&data, Side::Cw, order.clone()).unwrap_err();
    assert_eq!(again.case, "30.18", "the passage takes the stage");
    s.clock.stage += 1;
    assert!(s.valletta_waits());
    s.apply(&data, Side::Cw, order.clone()).unwrap();
    assert_eq!(s.pieces[&real].location, Location::Port(Port::Alexandria));
    // Five moorings and no more.
    s.clock.stage += 1;
    for id in &ships[1..] {
        s.pieces.get_mut(id).unwrap().location = Location::Port(Port::Valletta);
    }
    let full = s.apply(&data, Side::Cw, order).unwrap_err();
    assert_eq!(full.case, "30.18");
}

#[test]
fn a_passage_starts_a_ship_s_repairs_again_30_37() {
    let data = Data::load("grazianis-offensive").unwrap();
    let mut s = GameState::with_modules(&data, 7, Modules::ALL).unwrap();
    auto_place(&data, &mut s);
    s.pending = None;
    s.player_a = Some(Side::Cw);
    s.clock.game_turn = 10;
    s.clock.half = None;
    s.clock.phase = Phase::CwFleet;
    let ship = crate::fleet::ship_id("valiant");
    let mut p = s.pieces.values().next().unwrap().clone();
    p.id = ship.clone();
    p.side = Side::Cw;
    p.kind = PieceKind::Ship;
    p.location = Location::Port(Port::Alexandria);
    s.pieces.insert(ship.clone(), p);
    s.fleet.insert(ship.clone(), Default::default());
    let r = s.fleet.get_mut(&ship).unwrap();
    (r.damage, r.repairing) = (1, 5);
    s.valletta(&data, Side::Cw, &ship).unwrap();
    s.close_fleet_phase(&data, &mut Vec::new());
    let r = &s.fleet[&ship];
    assert_eq!((r.damage, r.repairing), (1, 0));
}
