use super::*;
use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::order::Order;
use crate::piece::{Location, PieceKind, Port};
use crate::state::Modules;
use crate::state::test_support::auto_place;
use cna_data::cp::Cp;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

fn pid(s: &str) -> PieceId {
    PieceId::from(s.to_owned())
}

fn hex(s: &str) -> HexId {
    HexId::parse(s).unwrap()
}

/// Graziani's set-up with every module, made the Commonwealth's movement
/// (or truck convoy) phase of Game-Turn 10.
fn at(data: &Data, phase: Phase) -> GameState {
    let mut s = GameState::with_modules(data, 7, Modules::ALL).unwrap();
    auto_place(data, &mut s);
    s.pending = None;
    s.player_a = Some(Side::Cw);
    s.clock.half = Some(crate::clock::Half::A);
    s.clock.game_turn = 10;
    s.clock.phase = phase;
    s.clock.segment = (phase == Phase::MovementCombat).then_some(Segment::Movement);
    assert_eq!(s.to_act(), Some(Side::Cw), "{}", s.clock);
    s
}

/// 1 KRRC's counter made into `id`, standing in Alexandria.
fn commando(data: &Data, s: &mut GameState, id: &str) -> PieceId {
    let mut p = s.pieces[&pid("unit:cw:1-krrc")].clone();
    p.id = pid(id);
    p.parent = None;
    p.attached_to = None;
    p.motorised = 0;
    p.location = Location::Hex(port_hexes(data, "alexandria")[0].clone());
    s.pieces.insert(p.id.clone(), p);
    pid(id)
}

fn ship(s: &mut GameState) -> PieceId {
    let id = crate::fleet::ship_id("valiant");
    let mut p = s.pieces[&pid("unit:cw:1-krrc")].clone();
    p.id = id.clone();
    p.kind = PieceKind::Ship;
    p.toe = 0;
    p.parent = None;
    p.attached_to = None;
    p.location = Location::Port(Port::Alexandria);
    s.pieces.insert(id.clone(), p);
    s.fleet.insert(id.clone(), Default::default());
    id
}

fn go(s: &mut GameState, data: &Data, side: Side, o: LandOrder) -> Result<Vec<Event>, Illegal> {
    s.apply(data, side, Order::Land(o))
}

fn beach(data: &Data, s: &GameState) -> HexId {
    let options = s.commando_options(data, Side::Cw);
    if options.is_empty() {
        let e = s.clone().apply(
            data,
            Side::Cw,
            Order::Land(LandOrder::LandCommando {
                piece: pid("unit:cw:sas"),
                ship: crate::fleet::ship_id("valiant"),
                hex: hex("D3714"),
            }),
        );
        panic!("{e:?}");
    }
    let empty = |h: &&HexId| s.pieces_at(h).is_empty();
    options[0]
        .hexes
        .iter()
        .find(|h| {
            empty(h)
                && s.clone()
                    .apply(
                        data,
                        Side::Cw,
                        Order::Land(LandOrder::LandCommando {
                            piece: options[0].piece.clone(),
                            ship: options[0].ship.clone(),
                            hex: (*h).clone(),
                        }),
                    )
                    .is_ok()
        })
        .expect("a beach")
        .clone()
}

#[test]
fn a_fleet_ship_lands_the_sas_which_then_needs_no_supply_for_three_stages_27_83_27_84() {
    let data = data();
    let mut s = at(&data, Phase::MovementCombat);
    let sas = commando(&data, &mut s, "unit:cw:sas");
    let ajax = ship(&mut s);
    let to = beach(&data, &s);
    let events = go(
        &mut s,
        &data,
        Side::Cw,
        LandOrder::LandCommando {
            piece: sas.clone(),
            ship: ajax.clone(),
            hex: to.clone(),
        },
    )
    .unwrap();
    assert!(matches!(
        events[0],
        Event::Land(LandEvent::CommandoLanded { .. })
    ));
    assert_eq!(s.pieces[&sas].hex(), Some(&to));
    assert_eq!(s.pieces[&ajax].hex(), Some(&to));
    assert!(s.pieces[&sas].cp_spent >= Cp::whole(5));
    let piece = s.pieces[&sas].clone();
    assert_eq!(s.fuel_due(&data, &piece, Cp::whole(40)).0, 0);
    s.clock.stage = 3;
    assert!(s.commando_supplied(&sas));
    s.clock.game_turn += 1;
    s.clock.stage = 1;
    assert!(!s.commando_supplied(&sas));
}

#[test]
fn layforce_waits_a_game_turn_in_alexandria_27_73() {
    let data = data();
    let mut s = at(&data, Phase::MovementCombat);
    let lay = commando(&data, &mut s, "unit:cw:a");
    ship(&mut s);
    s.land2_after(&data);
    assert!(s.commando_options(&data, Side::Cw).is_empty());
    s.clock.game_turn += 1;
    let options = s.commando_options(&data, Side::Cw);
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].piece, lay);
}

#[test]
fn layforce_re_embarks_onto_the_ship_that_landed_it_27_77() {
    let data = data();
    let mut s = at(&data, Phase::MovementCombat);
    let lay = commando(&data, &mut s, "unit:cw:a");
    let ajax = ship(&mut s);
    s.land2_after(&data);
    s.clock.game_turn += 1;
    let to = beach(&data, &s);
    go(
        &mut s,
        &data,
        Side::Cw,
        LandOrder::LandCommando {
            piece: lay.clone(),
            ship: ajax.clone(),
            hex: to,
        },
    )
    .unwrap();
    assert_eq!(
        s.embark_options(&data, Side::Cw),
        [(lay.clone(), ajax.clone())]
    );
    // 30.25: a ship that has bombarded owes its two stages in port.
    let record = s.fleet.get_mut(&ajax).unwrap();
    (record.at_sea, record.fired) = (1, true);
    go(
        &mut s,
        &data,
        Side::Cw,
        LandOrder::EmbarkCommando {
            piece: lay.clone(),
            ship: ajax.clone(),
        },
    )
    .unwrap();
    assert_eq!(s.pieces[&ajax].location, Location::Port(Port::Alexandria));
    let record = &s.fleet[&ajax];
    assert_eq!((record.owed, record.at_sea, record.fired), (2, 0, false));
    assert!(port_hexes(&data, "alexandria").contains(s.pieces[&lay].hex().unwrap()));
}

#[test]
fn the_airfield_table_is_the_data_s_27_93() {
    let v = cna_data::errata::load_table(&cna_data::source::Fs, "sas-raid").unwrap();
    let percents: Vec<u64> = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["percent"].as_u64().unwrap())
        .collect();
    assert_eq!(percents, commandos::AIRFIELD_PERCENT.map(u64::from));
}

/// A Commonwealth battalion in Tobruk, friendly, unmoved.
fn garrison(data: &Data, s: &mut GameState, port: &str) -> PieceId {
    let at = port_hexes(data, port)[0].clone();
    s.pieces.retain(|_, p| p.hex() != Some(&at));
    for h in port_hexes(data, port) {
        s.control.insert(h, Side::Cw);
    }
    let id = commando(data, s, "unit:cw:sea-test");
    s.pieces.get_mut(&id).unwrap().location = Location::Hex(at);
    id
}

#[test]
fn troops_go_by_sea_once_a_port_a_stage_within_its_capacity_30_51_30_55() {
    let data = data();
    let mut s = at(&data, Phase::TruckConvoy);
    let unit = garrison(&data, &mut s, "mersa-matruh");
    let alexandria = port_hexes(&data, "alexandria");
    s.pieces
        .retain(|_, p| !p.hex().is_some_and(|h| alexandria.contains(h)));
    let order = LandOrder::SeaMove {
        pieces: vec![unit.clone()],
        from: "mersa-matruh".to_owned(),
        to: "alexandria".to_owned(),
    };
    assert!(
        s.sea_move_options(&data, Side::Cw)
            .iter()
            .any(|o| o.from == "mersa-matruh" && o.pieces.contains(&unit))
    );
    let cpa = s.cpa(&s.pieces[&unit]).unwrap();
    go(&mut s, &data, Side::Cw, order.clone()).unwrap();
    assert_eq!(s.pieces[&unit].hex(), Some(&alexandria[0]));
    assert_eq!(s.pieces[&unit].cp_spent, Cp::whole(cpa));
    s.pieces.get_mut(&unit).unwrap().cp_spent = Cp::ZERO;
    s.pieces.get_mut(&unit).unwrap().location = Location::Hex(hex("D3714"));
    let e = go(&mut s, &data, Side::Cw, order).unwrap_err();
    assert!(e.to_string().contains("30.5"), "{e}");
}

#[test]
fn troops_who_have_moved_and_the_axis_may_not_go_by_sea_30_51_30_55() {
    let data = data();
    let mut s = at(&data, Phase::TruckConvoy);
    let unit = garrison(&data, &mut s, "tobruk");
    s.pieces.get_mut(&unit).unwrap().cp_spent = Cp::whole(1);
    let order = LandOrder::SeaMove {
        pieces: vec![unit],
        from: "tobruk".to_owned(),
        to: "alexandria".to_owned(),
    };
    assert!(go(&mut s, &data, Side::Cw, order.clone()).is_err());
    assert!(s.sea_move_options(&data, Side::Axis).is_empty());
}

#[test]
fn one_commonwealth_supply_unit_a_stage_goes_by_sea_32_36() {
    let data = data();
    let mut s = at(&data, Phase::Arrival);
    garrison(&data, &mut s, "tobruk");
    let unit = s
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && p.kind == PieceKind::SupplyUnit)
        .unwrap()
        .id
        .clone();
    let p = s.pieces.get_mut(&unit).unwrap();
    p.location = Location::Hex(port_hexes(&data, "alexandria")[0].clone());
    p.cp_spent = Cp::ZERO;
    let order = LandOrder::ShipSupplyUnit {
        piece: unit.clone(),
        to: "tobruk".to_owned(),
    };
    go(&mut s, &data, Side::Cw, order).unwrap();
    assert_eq!(s.pieces[&unit].hex(), Some(&port_hexes(&data, "tobruk")[0]));
    let back = LandOrder::ShipSupplyUnit {
        piece: unit,
        to: "alexandria".to_owned(),
    };
    assert!(go(&mut s, &data, Side::Cw, back).is_err());
}

#[test]
fn without_the_module_every_order_is_refused() {
    let data = data();
    let mut s = at(&data, Phase::TruckConvoy);
    s.modules.land_rules_2 = false;
    let unit = garrison(&data, &mut s, "tobruk");
    let order = LandOrder::SeaMove {
        pieces: vec![unit],
        from: "tobruk".to_owned(),
        to: "alexandria".to_owned(),
    };
    assert!(go(&mut s, &data, Side::Cw, order).is_err());
    assert!(s.sea_move_options(&data, Side::Cw).is_empty());
}

#[test]
fn the_sas_destroys_a_share_of_each_type_once_a_month_27_86_27_87() {
    let data = Data::load(crate::air::SUPPORTED_SCENARIOS[0]).unwrap();
    let mut modules = Modules::ALL;
    modules.air_game = true;
    let mut s = GameState::with_modules(&data, 7, modules).unwrap();
    auto_place(&data, &mut s);
    s.pending = None;
    s.player_a = Some(Side::Cw);
    s.clock.game_turn = 10;
    s.clock.half = Some(crate::clock::Half::A);
    s.clock.phase = Phase::MovementCombat;
    s.clock.segment = Some(Segment::Movement);
    let air = s.air.as_deref().unwrap();
    let planes = |air: &crate::air::AirState, f: &str| {
        air.aircraft
            .values()
            .filter(|a| a.facility == f && a.condition != crate::air::Condition::Destroyed)
            .count() as u32
    };
    let (field, at) = air
        .facilities
        .iter()
        .filter(|(id, f)| f.side == Side::Axis && planes(air, id) >= 4)
        .find_map(|(id, f)| match &f.at {
            crate::air::Site::Hex(h) => Some((id.clone(), h.clone())),
            _ => None,
        })
        .expect("an Axis field with planes");
    let before = planes(air, &field);
    let mut by_type: std::collections::BTreeMap<String, u32> = Default::default();
    for a in air.aircraft.values().filter(|a| a.facility == field) {
        if a.condition != crate::air::Condition::Destroyed {
            *by_type.entry(a.type_id.clone()).or_default() += 1;
        }
    }
    let sas = commando(&data, &mut s, "unit:cw:sas");
    s.pieces.retain(|id, p| *id == sas || p.hex() != Some(&at));
    s.pieces.get_mut(&sas).unwrap().location = Location::Hex(at.clone());
    let order = LandOrder::RaidAirfield {
        piece: sas.clone(),
        facility: field.clone(),
    };
    assert!(
        s.airfield_raid_options(&data, Side::Cw)
            .iter()
            .any(|r| r.facility == field)
    );
    let events = go(&mut s, &data, Side::Cw, order.clone()).unwrap();
    let percent = events
        .iter()
        .find_map(|e| match e {
            Event::Land(LandEvent::AirfieldRaided { percent, .. }) => Some(*percent),
            _ => None,
        })
        .unwrap();
    let after = planes(s.air.as_deref().unwrap(), &field);
    let expected: u32 = by_type.values().map(|n| (n * percent + 50) / 100).sum();
    assert_eq!(before - after, expected, "{percent}%");
    let held = s.air.as_deref().unwrap().facilities[&field].side;
    assert_eq!(held, Side::Axis, "the SAS takes no field");
    let again = go(&mut s, &data, Side::Cw, order).unwrap_err();
    assert_eq!(again.case, "27.87");
}

#[test]
fn a_port_that_has_passed_its_supplies_takes_no_troops_30_57() {
    let data = data();
    let mut s = at(&data, Phase::TruckConvoy);
    let unit = garrison(&data, &mut s, "alexandria");
    for h in port_hexes(&data, "mersa-matruh") {
        s.control.insert(h, Side::Cw);
    }
    let order = LandOrder::SeaMove {
        pieces: vec![unit],
        from: "alexandria".to_owned(),
        to: "mersa-matruh".to_owned(),
    };
    let whole = s.port_capacity(&data, "mersa-matruh");
    assert!(whole > 0);
    s.handle_cargo("mersa-matruh", Side::Cw, whole);
    let e = go(&mut s, &data, Side::Cw, order.clone()).unwrap_err();
    assert_eq!(e.case, "30.57");
    s.logistics.sea.handled.clear();
    s.handle_cargo("mersa-matruh", Side::Cw, whole / 10);
    go(&mut s, &data, Side::Cw, order).unwrap();
}
