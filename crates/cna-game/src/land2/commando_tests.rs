//! The commandos' supply after a drop (27.83, 27.84), in the Logistics
//! Game too, and their replacements (27.76, 27.89).

use super::*;
use crate::clock::Phase;
use crate::data::Data;
use crate::order::Order;
use crate::piece::Location;
use crate::state::Modules;
use crate::state::test_support::auto_place;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

/// 1 KRRC's counter made into the SAS, in Alexandria, in the
/// Commonwealth's organisation phase.
fn sas(data: &Data) -> (GameState, PieceId) {
    let mut s = GameState::with_modules(data, 7, Modules::ALL).unwrap();
    auto_place(data, &mut s);
    s.pending = None;
    s.player_a = Some(Side::Cw);
    s.clock.game_turn = 10;
    s.clock.phase = Phase::Organisation;
    let mut p = s.pieces[&PieceId::from("unit:cw:1-krrc".to_owned())].clone();
    p.id = PieceId::from(SAS.to_owned());
    p.parent = None;
    p.attached_to = None;
    p.motorised = 0;
    p.location = Location::Hex(port_hexes(data, "alexandria")[0].clone());
    s.pieces.insert(p.id.clone(), p);
    (s, PieceId::from(SAS.to_owned()))
}

#[test]
fn a_dropped_sas_needs_no_stores_or_water_for_three_stages_27_84() {
    let data = data();
    let (mut s, id) = sas(&data);
    let p = s.pieces[&id].clone();
    assert!(s.rations_of(&data, &p).0 > 0);
    assert!(s.foot_water(&data, &p) > 0);
    s.note_sas_drop(&id);
    assert_eq!(s.rations_of(&data, &p), (0, 0));
    assert_eq!(s.foot_water(&data, &p), 0);
    s.clock.game_turn += 1;
    assert!(s.foot_water(&data, &p) > 0);
}

#[test]
fn the_sas_takes_back_a_point_for_three_recruits_and_twelve_stages_27_89() {
    let data = data();
    let (mut s, id) = sas(&data);
    let ceiling = s.toe_ceiling(&data, &s.pieces[&id]);
    assert!(ceiling > 1);
    s.pieces.get_mut(&id).unwrap().toe = 1;
    let hex = s.pieces[&id].hex().unwrap().clone();
    let order = Order::Land(LandOrder::ReplaceCommando {
        piece: id.clone(),
        points: 1,
    });
    let refused = s.apply(&data, Side::Cw, order.clone()).unwrap_err();
    assert_eq!(refused.case, "27.89");
    s.add_waiting(Side::Cw, &hex, "Commonwealth infantry", 3);
    s.apply(&data, Side::Cw, order).unwrap();
    let mut events = Vec::new();
    for _ in 0..11 {
        s.retrain_commandos(&data, &mut events);
    }
    assert_eq!(s.pieces[&id].toe, 1);
    s.retrain_commandos(&data, &mut events);
    assert_eq!(s.pieces[&id].toe, 2);
}

#[test]
fn the_sas_absorbs_no_ordinary_replacements_27_89() {
    let data = data();
    let (mut s, id) = sas(&data);
    s.pieces.get_mut(&id).unwrap().toe = 1;
    let hex = s.pieces[&id].hex().unwrap().clone();
    s.add_waiting(Side::Cw, &hex, "Commonwealth infantry", 3);
    let order = Order::Absorb {
        piece: id.clone(),
        weapon: "Commonwealth infantry".into(),
        points: 1,
    };
    assert!(s.apply(&data, Side::Cw, order).is_err());
    assert_eq!(s.pieces[&id].toe, 1);
}

#[test]
fn no_trucks_go_to_sea_or_into_the_air_27_75_27_81_42_37() {
    let data = data();
    let (mut s, id) = sas(&data);
    s.clock.phase = Phase::MovementCombat;
    s.clock.half = Some(crate::clock::Half::A);
    let ship = PieceId::from("no-ship".to_owned());
    let refused = |s: &GameState| {
        s.check_boarding(&data, Side::Cw, &id, &ship)
            .unwrap_err()
            .case
    };
    // On foot it gets as far as asking for the ship.
    assert_eq!(refused(&s), "27.83");
    let trucks = crate::logistics::TruckPoints {
        medium: 2,
        ..Default::default()
    };
    let lot = crate::logistics::Lot {
        trucks,
        ..Default::default()
    };
    s.logistics.lots.insert(id.clone(), lot);
    assert_eq!(refused(&s), "27.75");
}
