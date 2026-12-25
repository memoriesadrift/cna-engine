//! Infantry carried in first-line trucks, each test citing its case.

use crate::clock::Phase;
use crate::data::Data;
use crate::logistics::{Lot, Stock, Supply, TruckPoints};
use crate::order::Order;
use crate::piece::{PieceId, PieceKind};
use crate::state::{GameState, Modules};
use cna_data::cp::Cp;
use cna_data::scenario::Side;
use cna_rules::supply::Carrying;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

/// A game in phase C of its first OpStage.
fn organisation(data: &Data, modules: Modules) -> GameState {
    let mut state = GameState::with_modules(data, 7, modules).unwrap();
    crate::state::test_support::auto_place(data, &mut state);
    state.apply(data, Side::Axis, Order::Pass).unwrap();
    let player = state.to_act().unwrap();
    state
        .apply(data, player, Order::DeclareInitiative { player_a: player })
        .unwrap();
    assert_eq!(state.clock.phase, Phase::Organisation);
    state
}

/// A foot battalion of the side to act, given these trucks, empty but
/// for full tanks.
fn footsloggers(
    data: &Data,
    state: &mut GameState,
    light: u32,
    medium: u32,
    heavy: u32,
) -> PieceId {
    let side = state.to_act().unwrap();
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.hex().is_some()
                && state.foot_water(data, p) > 0
                && p.toe >= 4
                && state.base_cpa(p) == Some(10)
        })
        .expect("a battalion on foot")
        .id
        .clone();
    state.pieces.get_mut(&id).unwrap().toe = 4;
    give(data, state, &id, light, medium, heavy);
    id
}

fn give(data: &Data, state: &mut GameState, id: &PieceId, light: u32, medium: u32, heavy: u32) {
    let trucks = TruckPoints {
        light,
        medium,
        heavy,
    };
    let side = state.pieces[id].side;
    if let Some(old) = state.logistics.lots.insert(
        id.clone(),
        Lot {
            trucks,
            cargo: Stock::default(),
        },
    ) {
        state.ledger_mut(side).lost.add(old.cargo);
    }
    // Clamp to the new trucks, the books kept, then fill the tanks.
    state.settle_logistics(data, &mut Vec::new());
    state.fill(data, id);
}

fn mount(data: &Data, state: &mut GameState, id: &PieceId) -> Result<(), String> {
    let side = state.pieces[id].side;
    state
        .apply(
            data,
            side,
            Order::CarryInfantry {
                piece: id.clone(),
                riding: true,
            },
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn infantry_in_medium_or_heavy_trucks_move_at_20_and_light_at_25_6_17_54_2() {
    let data = data();
    for (light, medium, heavy, cpa) in [(0, 4, 0, 20), (0, 0, 2, 20), (8, 0, 0, 25), (4, 2, 0, 20)]
    {
        let mut state = organisation(&data, Modules::LOGISTICS);
        let id = footsloggers(&data, &mut state, light, medium, heavy);
        assert_eq!(state.base_cpa(&state.pieces[&id]), Some(10), "not yet in");
        mount(&data, &mut state, &id).unwrap();
        assert_eq!(state.base_cpa(&state.pieces[&id]), Some(cpa));
        assert!(state.mobility(&data, &state.pieces[&id]).motorised());
        assert_eq!(
            state.pieces[&id].cp_spent,
            Cp::ZERO,
            "free in phase C (6.3)"
        );
        state.check_invariants(&data).unwrap();
    }
}

#[test]
fn every_toe_point_must_have_room_8_92_54_2() {
    let data = data();
    for (light, medium, heavy) in [(0, 3, 0), (7, 0, 0), (0, 0, 1), (1, 1, 0)] {
        let mut state = organisation(&data, Modules::LOGISTICS);
        let id = footsloggers(&data, &mut state, light, medium, heavy);
        let err = mount(&data, &mut state, &id).unwrap_err();
        assert!(err.contains("54.2"), "{err}");
        assert_eq!(state.base_cpa(&state.pieces[&id]), Some(10));
    }
}

#[test]
fn a_truck_point_carrying_men_carries_no_supplies_8_95_54_2() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 5, 0);
    assert_eq!(state.cargo_room(&data, &id, Supply::Stores, 1000), 75);
    mount(&data, &mut state, &id).unwrap();
    assert_eq!(state.cargo_room(&data, &id, Supply::Stores, 1000), 15);

    // Loaded trucks take no men.
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 5, 0);
    state.logistics.lots.get_mut(&id).unwrap().cargo.stores = 16;
    let side = state.pieces[&id].side;
    state.ledger_mut(side).received.stores += 16;
    let err = mount(&data, &mut state, &id).unwrap_err();
    assert!(err.contains("54.2"), "{err}");
}

#[test]
fn a_saved_game_without_the_module_walks() {
    let data = data();
    let mut old = Modules::LOGISTICS;
    old.truck_infantry = false;
    let mut state = organisation(&data, old);
    let id = footsloggers(&data, &mut state, 0, 6, 0);
    mount(&data, &mut state, &id).unwrap_err();
    assert_eq!(state.base_cpa(&state.pieces[&id]), Some(10));
    const { assert!(Modules::LOGISTICS.truck_infantry) };
}

#[test]
fn losing_a_truck_point_it_cannot_replace_unmotorises_a_battalion_21_43() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 5, 0);
    mount(&data, &mut state, &id).unwrap();
    let mut events = Vec::new();
    // One spare: it takes over.
    state.logistics.lots.get_mut(&id).unwrap().trucks.medium = 4;
    state.settle_logistics(&data, &mut events);
    assert_eq!(state.base_cpa(&state.pieces[&id]), Some(20));
    state.logistics.lots.get_mut(&id).unwrap().trucks.medium = 3;
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::whole(18);
    state.settle_logistics(&data, &mut events);
    assert_eq!(state.base_cpa(&state.pieces[&id]), Some(10));
    assert!(state.logistics.riding.is_empty());
    // What it spent aboard counts for no more than its own CPA (21.45).
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(10));
}

#[test]
fn riders_without_fuel_have_their_own_cpa_and_may_not_assault_49_4() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 4, 0);
    mount(&data, &mut state, &id).unwrap();
    let at = state.pieces[&id].location.clone();
    let side = state.pieces[&id].side;
    for d in state.dumps_at(side, &at) {
        let gone = std::mem::take(&mut state.logistics.dumps.get_mut(&d).unwrap().fuel);
        state.ledger_mut(side).lost.fuel += gone;
    }
    for c in state.carriers_at(side, &at, Supply::Fuel) {
        let gone = std::mem::take(&mut state.logistics.lots.get_mut(&c).unwrap().cargo.fuel);
        state.ledger_mut(side).lost.fuel += gone;
    }
    let tanks = std::mem::take(&mut state.logistics.held.get_mut(&id).unwrap().fuel);
    state.ledger_mut(side).lost.fuel += tanks;
    state.settle_logistics(&data, &mut Vec::new());
    assert_eq!(state.base_cpa(&state.pieces[&id]), Some(10));
    let err = state
        .check_fuelled_attackers(&data, std::iter::once(id.clone()))
        .unwrap_err();
    assert!(err.to_string().contains("49.4"), "{err}");
}

#[test]
fn getting_out_in_the_movement_segment_costs_2_cp_6_3() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 4, 0);
    mount(&data, &mut state, &id).unwrap();
    let side = state.pieces[&id].side;
    state.clock.phase = Phase::MovementCombat;
    state.clock.segment = Some(crate::clock::Segment::Movement);
    state.clock.half = Some(crate::clock::Half::A);
    assert_eq!(state.phasing(), Some(side));
    state.carry_infantry(&data, side, &id, false).unwrap();
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(2));
    assert_eq!(state.base_cpa(&state.pieces[&id]), Some(10));
}

#[test]
fn the_other_side_does_not_see_who_rides_3_61() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 4, 0);
    mount(&data, &mut state, &id).unwrap();
    let other = match state.pieces[&id].side {
        Side::Axis => Side::Cw,
        Side::Cw => Side::Axis,
    };
    let aliases = crate::view::Aliases::new([3; 32]);
    let view = crate::view::view_for(&state, &data, &aliases, Some(other), false).unwrap();
    let text = view["logistics"]["riding"].to_string();
    assert!(!text.contains(&id.to_string()), "{text}");
}

#[test]
fn the_view_offers_who_may_ride_and_says_why_not_8_92() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 3, 0);
    let side = state.pieces[&id].side;
    let row = |s: &GameState| {
        s.truck_riders(&data, side)
            .into_iter()
            .find(|r| r.piece == id)
            .expect("a unit with trucks is listed")
    };
    let short = row(&state);
    assert!(!short.riding);
    assert!(short.why_not.as_deref().unwrap().contains("too few"));
    state.logistics.lots.get_mut(&id).unwrap().trucks.medium = 4;
    assert_eq!(row(&state).why_not, None);
    mount(&data, &mut state, &id).unwrap();
    assert!(row(&state).riding);
}

/// The movement segment of the side `id` belongs to.
fn moving(state: &mut GameState, id: &PieceId) {
    state.clock.phase = Phase::MovementCombat;
    state.clock.segment = Some(crate::clock::Segment::Movement);
    state.clock.half = Some(crate::clock::Half::A);
    state.player_a = Some(state.pieces[id].side);
    assert_eq!(state.phasing(), state.player_a);
}

/// A unit printed with a CPA of 0+, as a towed gun is, `toe` strong,
/// with a truck for each point.
fn gunners(data: &Data, state: &mut GameState, toe: u32) -> PieceId {
    let id = footsloggers(data, state, 0, toe, 0);
    let p = state.pieces.get_mut(&id).unwrap();
    p.toe = toe;
    (p.parent, p.attached_to) = (None, None);
    p.cpa = Some(cna_data::characteristics::Rating {
        value: Some(0),
        mark: Some(cna_data::characteristics::Mark::Motorisable),
        raw: "0+".into(),
    });
    assert_eq!(crate::organisation::carriable(p), Some(Carrying::Gun));
    id
}

#[test]
fn getting_out_by_choice_wipes_no_cp_53_25() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 4, 0);
    let side = state.pieces[&id].side;
    mount(&data, &mut state, &id).unwrap();
    moving(&mut state, &id);
    let spent = |s: &GameState| s.pieces[&id].cp_spent;
    // Driven to 20: out, and it may not get in again.
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::whole(20);
    state.carry_infantry(&data, side, &id, false).unwrap();
    assert_eq!(spent(&state), Cp::whole(22));
    assert_eq!(
        state
            .carry_infantry(&data, side, &id, true)
            .unwrap_err()
            .case,
        "6.3"
    );
    // Walked to 15: in and out leaves it past its limit (8.17).
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::whole(15);
    state.carry_infantry(&data, side, &id, true).unwrap();
    state.carry_infantry(&data, side, &id, false).unwrap();
    assert_eq!(spent(&state), Cp::whole(19));
}

#[test]
fn a_breakdown_forgives_only_what_was_spent_aboard_21_45_53_25() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = footsloggers(&data, &mut state, 0, 4, 0);
    let side = state.pieces[&id].side;
    moving(&mut state, &id);
    let break_down = |s: &mut GameState| {
        s.logistics.lots.get_mut(&id).unwrap().trucks.medium = 3;
        s.settle_logistics(&data, &mut Vec::new());
        assert!(!s.carries_men(&id));
    };
    // Walked 11, in at 13, driven to 19: back to 13, and 1 to get down.
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::whole(11);
    state.carry_infantry(&data, side, &id, true).unwrap();
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::whole(19);
    break_down(&mut state);
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(14));
    // Other trucks do not give it the forgiven CP to spend again.
    state.logistics.lots.get_mut(&id).unwrap().trucks.medium = 4;
    let err = state.carry_infantry(&data, side, &id, true).unwrap_err();
    assert_eq!(err.case, "6.3");
    // Nor does the reckoning outlast the stage.
    state.logistics.new_stage();
    state.pieces.get_mut(&id).unwrap().cp_spent = Cp::ZERO;
    state.carry_infantry(&data, side, &id, true).unwrap();
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(2));
}

#[test]
fn a_gun_gets_out_without_disorganisation_6_21_6_3() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = gunners(&data, &mut state, 2);
    let side = state.pieces[&id].side;
    state.carry_infantry(&data, side, &id, true).unwrap();
    moving(&mut state, &id);
    let level = state.pieces[&id].cohesion.level;
    let events = state.carry_infantry(&data, side, &id, false).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, crate::event::Event::Disorganised { .. })),
        "{events:?}"
    );
    assert_eq!(state.pieces[&id].cohesion.level, level);
    assert_eq!(state.pieces[&id].cp_spent, Cp::whole(2));
}

#[test]
fn a_halftrack_battalion_in_its_trucks_is_armoured_and_loses_them_14_48_r177() {
    let data = data();
    for (light, medium, heavy, left) in [
        (0, 5, 0, (0, 4, 0)),
        (10, 0, 0, (8, 0, 0)),
        (0, 0, 3, (0, 0, 2)),
    ] {
        let mut state = organisation(&data, Modules::LOGISTICS);
        let id = crate::combat::strength::test_support::halftrack(&data, &mut state, 5, false);
        give(&data, &mut state, &id, light, medium, heavy);
        let armour = |s: &GameState| s.parts(&data, &s.pieces[&id])[0].protection;
        assert_eq!(armour(&state), 0, "on foot");
        state.logistics.riding.insert(id.clone());
        assert_eq!(armour(&state), 1);
        let mut shares = vec![crate::combat::losses::Share {
            piece: id.clone(),
            points: 5,
        }];
        let out = state.anti_armour_losses(
            &data,
            &mut shares,
            2,
            &mut Default::default(),
            &mut Vec::new(),
        );
        assert_eq!(out, (2, 1), "alone, it doubles");
        let t = state.truck_points(&id);
        assert_eq!((t.light, t.medium, t.heavy), left);
        state.settle_logistics(&data, &mut Vec::new());
        assert!(state.carries_men(&id), "the rest ride on");
        state.check_logistics(&data).unwrap();
    }
}

#[test]
fn a_gun_that_gets_in_counts_against_the_ceiling_9_16_9_31() {
    let data = data();
    let mut state = organisation(&data, Modules::LOGISTICS);
    let id = gunners(&data, &mut state, 2);
    let side = state.pieces[&id].side;
    let hex = state.pieces[&id].hex().unwrap().clone();
    let free = state.stacked(&data, &hex);
    // Fill the hex with battalions to its ceiling.
    let filler = state
        .pieces
        .values()
        .find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.equivalent == Some(cna_data::characteristics::Equivalent::Battalion)
                && state.base_cpa(p) == Some(10)
        })
        .unwrap()
        .clone();
    for n in 0.. {
        let mut p = filler.clone();
        p.id = PieceId::from(format!("unit:it:filler-{n}"));
        (p.parent, p.attached_to) = (None, None);
        p.location = crate::piece::Location::Hex(hex.clone());
        state.pieces.insert(p.id.clone(), p.clone());
        if state.over_ceiling_at(&data, &hex).is_some() {
            state.pieces.remove(&p.id);
            break;
        }
    }
    assert!(state.stacked(&data, &hex) > free);
    state.moved.clear();
    let gets_in = |s: &mut GameState| {
        assert!(s.boarding_overfills(&data, &id));
        s.carry_infantry(&data, side, &id, true).unwrap();
    };
    // It may get in and drive off, but not stay.
    gets_in(&mut state);
    moving(&mut state, &id);
    assert_eq!(state.over_ceiling(&data).unwrap().case, "9.14");
    state.carry_infantry(&data, side, &id, false).unwrap();
    assert!(state.over_ceiling(&data).is_none());
}
