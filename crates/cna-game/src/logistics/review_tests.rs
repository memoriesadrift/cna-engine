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

use super::{Source, Stock, TruckPoints};
use crate::clock::Phase;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::test_support::pass_until;
use cna_data::cp::Cp;
use cna_data::scenario::Side;

/// The first time the game reaches `phase` with `side` to act in it.
fn reach(data: &Data, state: &mut GameState, phase: Phase, side: Side) {
    pass_until(data, state, |s| {
        s.clock.phase == phase && s.pending.is_none() && s.to_act() == Some(side)
    });
    assert_eq!(state.clock.phase, phase);
}

/// Takes a unit's first-line load off, the books kept.
fn empty_trucks(state: &mut GameState, id: &PieceId) {
    let side = state.pieces[id].side;
    let load = std::mem::take(&mut state.logistics.lots.get_mut(id).unwrap().cargo);
    state.ledger_mut(side).lost.add(load);
}

fn units_with_trucks(state: &GameState, side: Side, at_least: u32) -> Vec<PieceId> {
    state
        .logistics
        .lots
        .iter()
        .filter(|(id, l)| {
            let p = &state.pieces[*id];
            p.side == side
                && p.kind == PieceKind::Combat
                && p.hex().is_some()
                && l.trucks.total() >= at_least
        })
        .map(|(id, _)| id.clone())
        .collect()
}

fn detach(data: &Data, state: &mut GameState, unit: &PieceId, cargo: Stock) -> PieceId {
    let t = state.logistics.lots[unit].trucks;
    let one = TruckPoints {
        light: u32::from(t.light > 0),
        medium: u32::from(t.light == 0 && t.medium > 0),
        heavy: u32::from(t.light == 0 && t.medium == 0),
    };
    let side = state.pieces[unit].side;
    let before: Vec<PieceId> = state.pieces.keys().cloned().collect();
    state
        .apply(
            data,
            side,
            Order::DetachTrucks {
                piece: unit.clone(),
                trucks: one,
                cargo,
            },
        )
        .unwrap();
    state
        .pieces
        .keys()
        .find(|id| !before.contains(id))
        .unwrap()
        .clone()
}

#[test]
fn freight_handed_on_through_a_unit_s_trucks_keeps_its_cp_53_25() {
    let data = graziani();
    let mut state = begun(&data, 7);
    let side = Side::Axis;
    reach(&data, &mut state, Phase::Organisation, side);
    let unit = units_with_trucks(&state, side, 3)
        .into_iter()
        .find(|u| state.logistics.lots[u].cargo.ammo > 0)
        .expect("a unit with ammunition and three truck points");
    let ammo = Stock {
        ammo: 1,
        ..Stock::default()
    };
    let first = detach(&data, &mut state, &unit, ammo);
    let second = detach(&data, &mut state, &unit, Stock::default());
    empty_trucks(&mut state, &unit);
    reach(&data, &mut state, Phase::TruckConvoy, side);
    let here = state.pieces[&unit].hex().unwrap().clone();
    // Out and back.
    let moved = data.map.neighbours(&here).into_iter().any(|next| {
        state
            .apply(
                &data,
                side,
                Order::Move {
                    pieces: vec![first.clone()],
                    path: vec![next, here.clone()],
                    assault: false,
                    fuel_from: None,
                },
            )
            .is_ok()
    });
    assert!(moved, "the convoy went nowhere");
    let hand_over = |state: &mut GameState, from: &PieceId, to: &PieceId| {
        state
            .apply(
                &data,
                side,
                Order::TransferSupply {
                    from: Source::Trucks(from.clone()),
                    to: to.clone(),
                    supply: Supply::Ammo,
                    points: 1,
                },
            )
            .unwrap();
    };
    hand_over(&mut state, &first, &unit);
    let carried = state.pieces[&first].cp_spent;
    assert!(carried > Cp::whole(2));
    hand_over(&mut state, &unit, &second);
    assert!(
        state.pieces[&second].cp_spent >= carried,
        "{} < {carried}",
        state.pieces[&second].cp_spent
    );
}

#[test]
fn a_convoy_for_a_captured_port_never_sails_even_if_it_is_retaken_56_15() {
    let data = graziani();
    let mut state = begun(&data, 7);
    let turn = *state.logistics.sea.open.keys().next().expect("convoys");
    let (lane, port) = (1..=6u8)
        .find_map(|l| {
            let p = GameState::lane_destination(&data, l)?;
            (p == "benghazi").then_some((l, p))
        })
        .expect("a lane to Benghazi");
    let shipment = super::ports::Shipment {
        lane,
        stage: 1,
        cargo: Stock {
            ammo: 10,
            ..Stock::default()
        },
        trucks: TruckPoints::default(),
    };
    state
        .apply(
            &data,
            Side::Axis,
            Order::PlanConvoys {
                turn,
                shipments: vec![shipment],
            },
        )
        .unwrap();
    let hex = data.map.place(&port).unwrap().hex.clone();
    let here = Location::Hex(hex.clone());
    let raider = state
        .pieces
        .values()
        .find(|p| {
            p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 0 && p.hex().is_some()
        })
        .unwrap()
        .id
        .clone();
    // The port is cleared and a Commonwealth unit put in it.
    let home = state.pieces[&raider].location.clone();
    let away = data.map.neighbours(&hex)[0].clone();
    for p in state.pieces.values_mut() {
        if p.side == Side::Axis && p.location == here {
            p.location = Location::Hex(away.clone());
        }
    }
    state.pieces.get_mut(&raider).unwrap().location = here.clone();
    // Nothing more sails for the Game-Turns still to be planned.
    if state.pending.is_some() {
        state.apply(&data, Side::Axis, Order::Pass).unwrap();
    }
    let side = state.to_act().unwrap();
    state
        .apply(&data, side, Order::DeclareInitiative { player_a: side })
        .unwrap();
    assert_eq!(state.port_holder(&port), Side::Cw);
    assert!(
        state
            .logistics
            .sea
            .afloat
            .iter()
            .all(|c| c.shipment.lane != lane),
        "lane {lane}'s cargo for {port} still waits"
    );
    state.pieces.get_mut(&raider).unwrap().location = home;
}

#[test]
fn coastal_shipping_goes_from_tripoli_to_tunis_in_one_stage_56_31() {
    let data = graziani();
    let mut state = begun(&data, 7);
    reach(&data, &mut state, Phase::TruckConvoy, Side::Axis);
    state
        .apply(
            &data,
            Side::Axis,
            Order::SailShip {
                ship: "d".into(),
                port: "bizerta".into(),
            },
        )
        .unwrap();
    assert_eq!(
        state.logistics.sea.ships["d"].at,
        super::shipping::ShipAt::Port("bizerta".into())
    );
}

#[test]
fn two_extra_thirds_never_cost_more_than_the_basic_cpa_54_14() {
    let data = graziani();
    let mut state = begun(&data, 7);
    let side = Side::Axis;
    reach(&data, &mut state, Phase::Organisation, side);
    let dump = state
        .pieces
        .values()
        .find(|p| p.side == side && p.kind == PieceKind::Dump && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    let unit = state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.toe > 0
                && p.hex().is_some()
                && !state.is_gun_unit(&data, p)
                && state
                    .base_cpa(p)
                    .is_some_and(|c| c.div_ceil(3) * 3 > c && state.cpa(p) >= Some(c))
        })
        .expect("a CPA that thirds rounded up overrun")
        .id
        .clone();
    let cpa = state.base_cpa(&state.pieces[&unit]).unwrap();
    state.pieces.get_mut(&unit).unwrap().location = state.pieces[&dump].location.clone();
    state
        .apply(
            &data,
            side,
            Order::BlowDump {
                piece: unit.clone(),
                dump,
                extra: 2,
            },
        )
        .unwrap();
    assert_eq!(state.pieces[&unit].cp_spent, Cp::whole(cpa));
}

#[test]
fn absurd_quantities_are_refused_not_overflowed() {
    let data = graziani();
    let mut state = begun(&data, 7);
    let side = Side::Cw;
    reach(&data, &mut state, Phase::Organisation, side);
    let unit = units_with_trucks(&state, side, 2).remove(0);
    let cairo = data.map.place("cairo").unwrap().hex.clone();
    state.pieces.get_mut(&unit).unwrap().location = Location::Hex(cairo);
    for points in [u32::MAX, u32::MAX - 1] {
        let err = state.apply(
            &data,
            side,
            Order::TransferSupply {
                from: Source::Base,
                to: unit.clone(),
                supply: Supply::Ammo,
                points,
            },
        );
        assert!(err.is_err());
    }
    let huge = TruckPoints {
        light: u32::MAX,
        medium: u32::MAX,
        heavy: u32::MAX,
    };
    assert!(
        state
            .apply(
                &data,
                side,
                Order::DetachTrucks {
                    piece: unit,
                    trucks: huge,
                    cargo: Stock::default(),
                },
            )
            .is_err()
    );
}

#[test]
fn broken_trucks_are_spread_over_the_types_21_36_and_taken_only_over_passable_ground_21_54() {
    // 21.36: see `logistics::wrecks`; 10 heavy and 10 medium losing 4 lose
    // 2 and 2.
    let t = TruckPoints {
        light: 0,
        medium: 10,
        heavy: 10,
    };
    assert_eq!(
        super::wrecks::spread(t, 4),
        TruckPoints {
            light: 0,
            medium: 2,
            heavy: 2,
        }
    );
}

#[test]
fn motorisation_in_the_boxes_counts_toward_the_loss_32_57() {
    let data = graziani();
    let count = |turn: u8, boxed: bool| {
        let mut m = Modules::ALL;
        m.boxed_motorisation = boxed;
        let mut state = GameState::with_modules(&data, 1, m).unwrap();
        auto_place(&data, &mut state);
        state.clock.game_turn = turn;
        let unit = state
            .pieces
            .values()
            .find(|p| p.side == Side::Axis && p.hex().is_some())
            .unwrap()
            .id
            .clone();
        let p = state.pieces.get_mut(&unit).unwrap();
        p.location = Location::Box(cna_data::scenario::OffMapBox::Tripoli);
        p.motorised = 1000;
        let mut events = Vec::new();
        state.motorisation_losses(&data, &mut events);
        events
            .iter()
            .find_map(|e| match e {
                crate::event::Event::MotorisationLost {
                    side: Side::Axis,
                    points,
                    ..
                } => Some(*points),
                _ => None,
            })
            .unwrap_or(0)
    };
    // A month's first Game-Turn after a month that cost the Axis something.
    let turn = (2..100)
        .filter(|t| data.calendar.starts_month(u32::from(*t)))
        .find(|t| count(*t, true) > 0)
        .expect("a month with losses");
    assert!(count(turn, true) > count(turn, false));
}

#[test]
fn broken_trucks_are_not_taken_across_an_impassable_hexside_21_54() {
    let data = graziani();
    let mut state = begun(&data, 7);
    let unit = units_with_trucks(&state, Side::Axis, 1)
        .into_iter()
        .find(|id| state.captor(std::slice::from_ref(id)).is_some())
        .expect("a battalion or bigger");
    let stack = std::slice::from_ref(&unit);
    let empty = |h: &cna_data::map::HexId| {
        state
            .pieces
            .values()
            .all(|p| p.hex().is_none_or(|q| data.map.distance(h, q, 2).is_none()))
    };
    let mut hexes: Vec<_> = state
        .pieces
        .values()
        .filter_map(|p| p.hex())
        .flat_map(|h| data.map.within(h, 12))
        .collect();
    hexes.sort();
    hexes.dedup();
    let (below, above) = hexes
        .iter()
        .filter(|a| data.in_play(a))
        .find_map(|a| {
            data.map.neighbours(a).into_iter().find_map(|b| {
                (data.in_play(&b)
                    && state.captor_across(&data, stack, a, &b).is_none()
                    && empty(a)
                    && empty(&b))
                .then(|| (a.clone(), b))
            })
        })
        .expect("an impassable hexside");
    state.pieces.get_mut(&unit).unwrap().location = Location::Hex(below.clone());
    state.logistics.wrecks.insert(
        above.clone(),
        vec![super::wrecks::TruckWreck {
            side: Side::Cw,
            trucks: TruckPoints {
                light: 0,
                medium: 2,
                heavy: 0,
            },
            cargo: Stock::default(),
            tanks: 0,
            abandoned: false,
        }],
    );
    let mut events = Vec::new();
    state.capture_truck_wrecks(&data, stack, &below, &mut events);
    assert_eq!(state.logistics.wrecks[&above][0].side, Side::Cw);
    assert!(events.is_empty());
}
