//! Writes the app's browser fixtures for the replacement, repair squadron,
//! building and raid panels: `CNA_FIXTURES=<app>/web/tests/fixtures cargo
//! test -p cna-game panel_fixtures -- --ignored`.

use std::path::PathBuf;

use cna_data::map::{HexId, HexsideFeature};

use crate::breakdown::Wreck;
use crate::clock::{Half, Phase, Segment};
use crate::data::Data;
use crate::movement::test_support::pid;
use crate::piece::{Location, PieceKind};
use crate::state::test_support::auto_place;
use crate::state::{GameState, Modules};
use cna_data::scenario::Side;

fn write(name: &str, state: &GameState) {
    let dir = PathBuf::from(std::env::var("CNA_FIXTURES").expect("CNA_FIXTURES"));
    std::fs::write(dir.join(format!("{name}.json")), state.to_json().unwrap()).unwrap();
}

fn placed(slug: &str, modules: Modules) -> (Data, GameState) {
    let data = Data::load(slug).unwrap();
    let mut state = GameState::with_modules(&data, 5, modules).unwrap();
    auto_place(&data, &mut state);
    state.pending = None;
    (data, state)
}

fn turn_of(state: &mut GameState, side: Side, phase: Phase) {
    state.clock.phase = phase;
    state.clock.half = (phase != Phase::Organisation).then_some(Half::A);
    state.initiative = Some(side);
    state.player_a = Some(side);
}

#[test]
#[ignore]
fn write_panel_fixtures() {
    // Replacements: phase C of Game-Turn 10's first OpStage.
    let (data, mut state) = placed("campaign-game", Modules::LOGISTICS);
    state.clock.game_turn = 10;
    state.clock.stage = 1;
    turn_of(&mut state, Side::Cw, Phase::Organisation);
    state.organised = false;
    assert!(!state.production_options(&data, Side::Cw).is_empty());
    write("panel-production", &state);

    // Repair squadrons: the German squad beside broken tanks, to move, and
    // on destroyed ones, to repair.
    let (data, mut state) = placed("operation-crusader", Modules::ALL);
    let squad = state
        .squadrons
        .iter()
        .find(|s| s.side == Side::Axis)
        .unwrap();
    let hex = squad.hex().unwrap().clone();
    let wreck = Wreck {
        side: Side::Axis,
        nation: Some(cna_data::oa::Nation::De),
        weapon: "Pz III H".into(),
        points: 5,
        this_stage: 0,
        towed: 0,
        unit: None,
    };
    turn_of(&mut state, Side::Axis, Phase::TruckConvoy);
    state.broken_down.insert(hex.clone(), vec![wreck.clone()]);
    assert!(!state.squadron_moves(&data, Side::Axis).is_empty());
    write("panel-squadron-move", &state);
    state.broken_down.clear();
    state.destroyed_tanks.insert(
        hex.clone(),
        vec![Wreck {
            points: 30,
            ..wreck
        }],
    );
    turn_of(&mut state, Side::Axis, Phase::Repair);
    write("panel-squadron-repair", &state);

    // Building: Italian engineers on an unfinished road.
    let (data, mut state) = placed("grazianis-offensive", Modules::LOGISTICS);
    let at = data
        .map
        .hexes()
        .map(|h| h.id.clone())
        .find(|h| {
            data.map.neighbours(h).iter().any(|n| {
                data.map
                    .hexside(h, n)
                    .is_some_and(|s| s.has(HexsideFeature::UnfinishedRoad))
            })
        })
        .unwrap();
    let engineers = pid("unit:it:201st-engineer-bn");
    state.pieces.get_mut(&engineers).unwrap().location = Location::Hex(at.clone());
    turn_of(&mut state, Side::Axis, Phase::Organisation);
    assert!(!state.building_options(&data, Side::Axis).is_empty());
    write("panel-works", &state);

    // Raids: a Commonwealth raider beside an Axis convoy.
    let (data, mut state) = placed("grazianis-offensive", Modules::LOGISTICS);
    turn_of(&mut state, Side::Cw, Phase::MovementCombat);
    state.clock.segment = Some(Segment::Movement);
    let lot = state
        .logistics
        .lots
        .iter()
        .find(|(id, l)| l.trucks.total() > 1 && state.pieces[*id].side == Side::Axis)
        .map(|(id, _)| id.clone())
        .unwrap();
    let hex = HexId::parse("A4827").unwrap();
    let convoy = state.pieces.get_mut(&lot).unwrap();
    convoy.kind = PieceKind::Convoy;
    convoy.location = Location::Hex(hex.clone());
    // The raid needs a convoy without an escort (27.57).
    let inland = HexId::parse("C3511").unwrap();
    for p in state.pieces.values_mut() {
        if p.side == Side::Axis && p.id != lot && p.hex() == Some(&hex) {
            p.location = Location::Hex(inland.clone());
        }
    }
    crate::raiders::tests::raider(&mut state, &hex);
    assert!(
        state
            .raid_options(&data, Side::Cw)
            .iter()
            .any(|(_, h, k)| *h == hex && *k == crate::raids::RaidKind::Convoy)
    );
    write("panel-raid", &state);

    // Prisoners just taken: 55 in one hex, so some must move on.
    let (data, mut state) = placed("grazianis-offensive", Modules::ALL);
    turn_of(&mut state, Side::Cw, Phase::MovementCombat);
    state.clock.segment = Some(Segment::Movement);
    let hex = HexId::parse("C3511").unwrap();
    state.capture_prisoners(&data, Side::Cw, &hex, 55, &mut Vec::new());
    state.raise_prisoner_shift(&data);
    assert!(!state.shift_options(&data, Side::Cw).is_empty());
    write("panel-shift", &state);
}
