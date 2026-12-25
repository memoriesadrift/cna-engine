//! SGSUs on the ground (35.12, 35.27), air transport (42.3), and barrage
//! and raids against air facilities (12.54, 27.53, 27.54, 36.14).

use super::tests::{data, game, hex};
use super::tests_ground::reseeded;
use super::*;
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};

/// Moves every unit of `side` but `keep` away from the map, so a case
/// sets its own ground.
fn clear(state: &mut GameState, side: Side, keep: &PieceId) {
    for p in state.pieces.values_mut() {
        if p.side == side && &p.id != keep {
            p.location = Location::Eliminated;
        }
    }
}

fn a_unit(state: &GameState, side: Side) -> PieceId {
    state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.toe > 0
                && p.hex().is_some()
                && state.infantry_battalion(data(), p)
        })
        .expect("a battalion")
        .id
        .clone()
}

fn put(state: &mut GameState, id: &PieceId, at: &HexId) {
    state.pieces.get_mut(id).unwrap().location = Location::Hex(at.clone());
}

/// An SGSU of `side` with a squadron, at a map facility outside a city.
fn an_sgsu(state: &GameState, side: Side) -> (String, String, HexId) {
    let air = state.air_ref();
    air.sgsus
        .iter()
        .filter(|(_, g)| g.side == side && g.squadron.is_some())
        .find_map(|(id, g)| {
            let at = air.facilities.get(&g.facility)?.at.hex()?;
            let city = data().map.hex(at)?.terrain == cna_data::map::Terrain::MajorCity;
            (!city).then(|| (id.clone(), g.facility.clone(), at.clone()))
        })
        .expect("an SGSU on the map")
}

#[test]
fn an_sgsu_reacts_from_an_enemy_that_comes_next_to_it_35_12() {
    let mut state = game(1);
    state.air_mut().unconfirmed.clear();
    let (sgsu, field, at) = an_sgsu(&state, Side::Axis);
    let enemy = a_unit(&state, Side::Cw);
    let next = data().map.neighbours(&at)[0].clone();
    clear(&mut state, Side::Axis, &PieceId::from("none".to_owned()));
    clear(&mut state, Side::Cw, &enemy);
    put(&mut state, &enemy, &next);
    let mut events = Vec::new();
    state.air_after_order(data(), &mut events);
    let g = &state.air_ref().sgsus[&sgsu];
    assert_ne!(g.facility, field, "{events:?}");
    let now = state.air_sgsu_hex(g).expect("on the map");
    assert!(!data().map.adjacent(&now, &next) && now != next);
    state.air_check().unwrap();
}

#[test]
fn an_sgsu_with_nowhere_to_go_is_lost_and_its_planes_captured_35_27() {
    let mut state = game(1);
    state.air_mut().unconfirmed.clear();
    let (sgsu, field, at) = an_sgsu(&state, Side::Axis);
    let squadron = state.air_ref().sgsus[&sgsu].squadron.clone().unwrap();
    let enemy = a_unit(&state, Side::Cw);
    clear(&mut state, Side::Axis, &PieceId::from("none".to_owned()));
    clear(&mut state, Side::Cw, &enemy);
    put(&mut state, &enemy, &data().map.neighbours(&at)[0].clone());
    // Hemmed in: it has moved as far as it may this stage.
    state.air_mut().sgsus.get_mut(&sgsu).unwrap().moved = true;
    // No plane gets away by emergency flight first.
    for a in state.air_mut().aircraft.values_mut() {
        if a.facility == field {
            a.fuelled = false;
        }
    }
    let mut events = Vec::new();
    state.air_after_order(data(), &mut events);
    let air = state.air_ref();
    assert!(!air.sgsus.contains_key(&sgsu), "{events:?}");
    assert!(
        air.aircraft
            .values()
            .filter(|a| a.squadron == squadron && a.facility == field)
            .all(|a| a.condition == Condition::Captured)
    );
}

#[test]
fn an_sgsu_moves_in_the_truck_convoy_phase_within_its_cpa_35_12() {
    let mut state = game(1);
    state.air_mut().unconfirmed.clear();
    let (sgsu, _, at) = an_sgsu(&state, Side::Axis);
    let near = data().map.neighbours(&at)[0].clone();
    let order = AirOrder::MoveSgsu {
        sgsu: sgsu.clone(),
        to: near.clone(),
    };
    state.clock.phase = crate::clock::Phase::MovementCombat;
    assert_eq!(
        state
            .air_move_sgsu(data(), Side::Axis, &sgsu, &near)
            .unwrap_err()
            .case,
        "35.12"
    );
    state.clock.phase = crate::clock::Phase::TruckConvoy;
    state.pending = None;
    state.player_a = Some(Side::Axis);
    state.clock.half = Some(crate::clock::Half::A);
    state.apply(data(), Side::Axis, Order::Air(order)).unwrap();
    assert_eq!(
        state.air_sgsu_hex(&state.air_ref().sgsus[&sgsu]),
        Some(near)
    );
    // Once a phase, and never across the desert.
    let far = hex("E3613");
    assert!(
        state
            .air_move_sgsu(data(), Side::Axis, &sgsu, &far)
            .is_err()
    );
}

#[test]
fn transports_carry_infantry_between_facilities_42_3() {
    let mut state = game(1);
    state.air_mut().unconfirmed.clear();
    let unit = a_unit(&state, Side::Axis);
    // Every S.M.81 at one airfield, and the battalion with them.
    let ids: Vec<u32> = state
        .air_ref()
        .aircraft
        .iter()
        .filter(|(_, a)| a.type_id == "aircraft:it:s-m-81-pipistrello")
        .map(|(id, _)| *id)
        .collect();
    let squadron = state.air_ref().aircraft[&ids[0]].squadron.clone();
    // They start off the map: brought up to El Adem, ready to go.
    let from = "C4507".to_owned();
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == squadron {
            a.facility = from.clone();
            a.fuelled = true;
            a.refitted = true;
        }
    }
    state.weather = crate::state::Weather::Normal;
    let at = state.air_ref().facilities[&from].at.hex().unwrap().clone();
    let count = 4;
    let (to, there) = state
        .air_ref()
        .facilities
        .iter()
        .filter_map(|(id, f)| (f.side == Side::Axis).then_some((id.clone(), f.at.hex()?.clone())))
        .find(|(id, h)| {
            id != &from
                && data()
                    .map
                    .distance(&at, h, 200)
                    .is_some_and(|d| d > 2 && d <= 60)
        })
        .expect("another field in range");
    put(&mut state, &unit, &at);
    {
        let p = state.pieces.get_mut(&unit).unwrap();
        p.motorised = 0;
        p.toe = 3;
        p.weapons.clear();
        p.cp_spent = cna_data::cp::Cp::ZERO;
    }
    let sortie = Sortie {
        squadron,
        from,
        count,
        mission: Mission::Transport {
            to: to.clone(),
            unit: unit.clone(),
        },
        night: false,
    };
    // Two planes cannot lift three points.
    let mut small = sortie.clone();
    small.count = 2;
    assert_eq!(
        state
            .plan_flights(data(), Side::Axis, &[small])
            .map(|_| ())
            .unwrap_err()
            .case,
        "42.31"
    );
    // Nor do they take a unit with its trucks (34.52, 42.37).
    let mut with_trucks = state.clone();
    let lot = crate::logistics::Lot {
        trucks: crate::logistics::TruckPoints {
            medium: 3,
            ..Default::default()
        },
        ..Default::default()
    };
    with_trucks.logistics.lots.insert(unit.clone(), lot);
    assert_eq!(
        with_trucks
            .plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie))
            .map(|_| ())
            .unwrap_err()
            .case,
        "42.37"
    );
    let flights = state
        .plan_flights(data(), Side::Axis, std::slice::from_ref(&sortie))
        .unwrap();
    let mut events = Vec::new();
    state.air_transport(&flights, &mut events);
    assert_eq!(state.pieces[&unit].hex(), Some(&there));
    // 42.34: no voluntary movement that stage.
    assert_eq!(state.air_pin(&unit), Some(PinLevel::Frozen));
    state.air_start_stage();
    assert_eq!(state.air_pin(&unit), None);
}

#[test]
fn a_barrage_on_an_airfield_uses_raw_points_on_its_rows_12_54() {
    let base = game(1);
    let field = "C4507".to_owned(); // El Adem
    let mut lost = false;
    for seed in 0..40 {
        let mut state = reseeded(&base, seed);
        let before = state.air_ref().facilities[&field].level;
        let mut events = Vec::new();
        state.air_shell(data(), &field, Side::Cw, 60, &mut events);
        let after = state.air_ref().facilities[&field].level;
        assert!(after <= before);
        lost |= after < before;
    }
    assert!(lost);
}

#[test]
fn a_raider_may_cripple_an_unguarded_airfield_once_a_turn_27_53() {
    let mut crippled = false;
    let base = game(1);
    for seed in 0..20 {
        let mut state = reseeded(&base, seed);
        state.air_mut().unconfirmed.clear();
        let field = "C4507".to_owned();
        let at = hex("C4507");
        let id = a_unit(&state, Side::Cw);
        clear(&mut state, Side::Cw, &id);
        clear(&mut state, Side::Axis, &PieceId::from("none".to_owned()));
        put(&mut state, &id, &data().map.neighbours(&at)[0].clone());
        {
            let p = state.pieces.get_mut(&id).unwrap();
            p.kind = PieceKind::Raider;
            p.cp_spent = cna_data::cp::Cp::ZERO;
        }
        state.clock.phase = crate::clock::Phase::MovementCombat;
        state.clock.segment = Some(crate::clock::Segment::Movement);
        state.clock.half = Some(crate::clock::Half::A);
        state.player_a = Some(Side::Cw);
        state.pending = None;
        let before = state.air_ref().facilities[&field].level;
        let mut events = Vec::new();
        state
            .air_raid(data(), Side::Cw, &id, &field, false, &mut events)
            .unwrap();
        crippled |= state.air_ref().facilities[&field].level + 1 == before;
        assert_eq!(
            state
                .air_raid(data(), Side::Cw, &id, &field, false, &mut events)
                .unwrap_err()
                .case,
            "27.53"
        );
    }
    assert!(crippled);
}

#[test]
fn the_owner_chooses_whether_and_where_a_ground_crew_reacts_35_12() {
    let mut base = game(1);
    base.air_mut().unconfirmed.clear();
    let (sgsu, field, at) = an_sgsu(&base, Side::Axis);
    let enemy = a_unit(&base, Side::Cw);
    let next = data().map.neighbours(&at)[0].clone();
    clear(&mut base, Side::Axis, &PieceId::from("none".to_owned()));
    clear(&mut base, Side::Cw, &enemy);
    let order = |to| AirOrder::Fallback {
        sgsu: sgsu.clone(),
        to,
    };
    // Only its owner may say, and the enemy is not told.
    let mut state = base.clone();
    assert!(
        state
            .air_fallback(data(), Side::Cw, &sgsu, Some(&Fallback::Hold))
            .is_err()
    );

    // Held: it stays where it is, and is lost only to the enemy in its hex.
    state.pending = None;
    state
        .apply(data(), Side::Axis, Order::Air(order(Some(Fallback::Hold))))
        .unwrap_or_else(|e| panic!("{e:?}"));
    put(&mut state, &enemy, &next);
    let mut events = Vec::new();
    state.air_after_order(data(), &mut events);
    assert_eq!(state.air_ref().sgsus[&sgsu].facility, field, "{events:?}");
    put(&mut state, &enemy, &at);
    state.air_sgsus_react(data(), &mut events);
    assert!(!state.air_ref().sgsus.contains_key(&sgsu));

    // Sent somewhere: the hex named, if it can be reached and is clear.
    let mut state = base.clone();
    let side_reach = state.air_sgsu_reach(data(), Side::Axis, &at);
    let chosen = side_reach
        .keys()
        .rev()
        .find(|h| data().map.distance(h, &next, 9).is_none_or(|d| d > 2) && *h != &at)
        .expect("somewhere to go")
        .clone();
    state
        .air_fallback(
            data(),
            Side::Axis,
            &sgsu,
            Some(&Fallback::To(chosen.clone())),
        )
        .unwrap();
    put(&mut state, &enemy, &next);
    let mut events = Vec::new();
    state.air_after_order(data(), &mut events);
    let g = &state.air_ref().sgsus[&sgsu];
    assert_eq!(state.air_sgsu_hex(g), Some(chosen), "{events:?}");
}

#[test]
fn thirty_axis_transports_carry_a_light_supply_unit_47_35() {
    let mut state = game(1);
    state.air_mut().unconfirmed.clear();
    state.weather = crate::state::Weather::Normal;
    let from = "C4507".to_owned();
    let at = state.air_ref().facilities[&from].at.hex().unwrap().clone();
    // Thirty-six S.M.81s at El Adem in four squadrons, nine ready each.
    let model = state
        .air_ref()
        .aircraft
        .values()
        .find(|a| a.type_id == "aircraft:it:s-m-81-pipistrello")
        .cloned()
        .unwrap();
    let home = state.air_ref().squadrons[&model.squadron].clone();
    let mut sorties = Vec::new();
    for n in 0..4u32 {
        let squadron = format!("air:axis:s9{n}");
        state
            .air_mut()
            .squadrons
            .insert(squadron.clone(), home.clone());
        for i in 0..9u32 {
            state.air_mut().aircraft.insert(
                9000 + n * 10 + i,
                Aircraft {
                    squadron: squadron.clone(),
                    facility: from.clone(),
                    fuelled: true,
                    refitted: true,
                    ..model.clone()
                },
            );
        }
        sorties.push(squadron);
    }
    state.air_mut().facilities.get_mut(&from).unwrap().level = 6;
    state
        .air_mut()
        .facilities
        .get_mut(&from)
        .unwrap()
        .busy
        .clear();
    let unit = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::SupplyUnit)
        .map(|p| p.id.clone())
        .unwrap();
    put(&mut state, &unit, &at);
    {
        let p = state.pieces.get_mut(&unit).unwrap();
        p.motorised = 0;
        p.load = Some(crate::piece::Load { ammo: 8, fuel: 20 });
    }
    let (to, there) = state
        .air_ref()
        .facilities
        .iter()
        .filter_map(|(id, f)| (f.side == Side::Axis).then_some((id.clone(), f.at.hex()?.clone())))
        .find(|(id, h)| {
            id != &from
                && state.supply_units_at(h) == 0
                && data()
                    .map
                    .distance(&at, h, 200)
                    .is_some_and(|d| d > 2 && d <= 40)
        })
        .expect("another field in range");
    let sorties: Vec<Sortie> = sorties
        .into_iter()
        .map(|squadron| Sortie {
            squadron,
            from: from.clone(),
            count: 9,
            mission: Mission::Transport {
                to: to.clone(),
                unit: unit.clone(),
            },
            night: false,
        })
        .collect();
    let refused = |state: &GameState, sorties: &[Sortie]| {
        state
            .plan_flights(data(), Side::Axis, sorties)
            .map(|_| ())
            .unwrap_err()
            .case
    };
    assert_eq!(refused(&state, &sorties[..3]), "47.35");
    let flights = state.plan_flights(data(), Side::Axis, &sorties).unwrap();
    // A heavier load wants sixty.
    let mut heavy = state.clone();
    heavy.pieces.get_mut(&unit).unwrap().load = Some(crate::piece::Load { ammo: 9, fuel: 20 });
    assert_eq!(refused(&heavy, &sorties), "47.35");
    // Too few get through: the unit stays.
    let mut events = Vec::new();
    let mut short = state.clone();
    short.air_transport(&flights[..3], &mut events);
    assert_eq!(short.pieces[&unit].hex(), Some(&at));
    state.air_transport(&flights, &mut events);
    assert_eq!(state.pieces[&unit].hex(), Some(&there));
}
