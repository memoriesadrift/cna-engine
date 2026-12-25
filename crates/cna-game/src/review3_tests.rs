//! The faults review 3 found in production, the works, the raids and the
//! squadrons, each held to its case.

use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;

use crate::clock::{Half, Phase, Segment};
use crate::data::Data;
use crate::movement::test_support::{hex, pid};
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
use crate::production::Lot;
use crate::raids::RaidKind;
use crate::state::test_support::auto_place;
use crate::state::{GameState, Modules, Weather};
use crate::works::Work;

fn load(slug: &str) -> Data {
    Data::load(slug).unwrap()
}

/// Phase C of `turn`'s first OpStage in the campaign, `side` to act.
fn planning(data: &Data, turn: u8, side: Side, modules: Modules) -> GameState {
    let mut state = GameState::with_modules(data, 7, modules).unwrap();
    state.pending = None;
    state.clock.game_turn = turn;
    state.clock.stage = 1;
    state.clock.phase = Phase::Organisation;
    state.player_a = Some(side);
    state.organised = false;
    state
}

fn plan(nation: &str, item: &str, points: u32, port: &str) -> Order {
    Order::PlanReplacements {
        nation: nation.into(),
        item: item.into(),
        points,
        stage: 1,
        port: port.into(),
    }
}

/// Opens `turn`'s Arrival phase, which rolls the Commonwealth's trucks
/// and infantry.
fn roll(state: &mut GameState, data: &Data) -> (u32, u32) {
    state.clock.phase = Phase::Arrival;
    state.clock.stage = 1;
    let mut events = Vec::new();
    state.production_arrive(data, &mut events);
    events
        .iter()
        .find_map(|e| match e {
            crate::event::Event::ProductionRolled {
                trucks, infantry, ..
            } => Some((trucks.medium, *infantry)),
            _ => None,
        })
        .unwrap()
}

// F25, 58.43: one tenth of the trucks, not a tenth of every class of
// every OpStage's part.
#[test]
fn a_tenth_of_the_trucks_arriving_is_lost_once_f25() {
    let data = load("campaign-game");
    for seed in 1..12 {
        let mut state = GameState::with_modules(&data, seed, Modules::LOGISTICS).unwrap();
        state.pending = None;
        state.clock.game_turn = 10;
        state.production.trucks.clear();
        state.clock.phase = Phase::Arrival;
        state.clock.stage = 1;
        let mut events = Vec::new();
        state.production_arrive(&data, &mut events);
        let rolled = events
            .iter()
            .find_map(|e| match e {
                crate::event::Event::ProductionRolled { trucks, .. } => Some(trucks.total()),
                _ => None,
            })
            .unwrap();
        let mut arrived = 0;
        for stage in 1..=3 {
            state.clock.game_turn = 14;
            state.clock.stage = stage;
            let mut events = Vec::new();
            state.production_trucks_arrive(&data, &mut events);
            arrived += events
                .iter()
                .filter_map(|e| match e {
                    crate::event::Event::ProductionTrucks { trucks, .. } => Some(trucks.total()),
                    _ => None,
                })
                .sum::<u32>();
        }
        assert_eq!(arrived, rolled - rolled.div_ceil(10), "seed {seed}");
    }
}

// F28, 64.74 with 32.8: points that may not be planned score nothing.
#[test]
fn anti_air_points_out_of_play_are_not_scored_f28() {
    let data = load("campaign-game");
    let state = GameState::with_modules(&data, 7, Modules::ALL).unwrap();
    let mut without = state.clone();
    without.modules.air_game = true;
    let aa: u32 = data
        .production
        .items
        .iter()
        .filter(|i| i.item.contains("-aa") && i.nation == "cw")
        .filter_map(|i| i.total)
        .sum();
    assert!(aa > 0);
    assert_eq!(
        state.unused_replacements(&data, Side::Cw) + aa,
        without.unused_replacements(&data, Side::Cw)
    );
}

// 64.53 gives the short campaign's Axis totals: before `land_rules_2`
// they were unknown and nothing Axis scored.
#[test]
fn the_short_campaign_scores_unused_axis_points_under_64_53() {
    let data = load("short-campaign-game");
    let mut state = GameState::with_modules(&data, 7, Modules::ALL).unwrap();
    assert!(state.unused_replacements(&data, Side::Axis) > 0);
    state.modules.land_rules_2 = false;
    assert_eq!(state.unused_replacements(&data, Side::Axis), 0);
    assert!(state.unused_replacements(&data, Side::Cw) > 0);
}

// F29, 20.72, 20.78: the column is the arrival turn's.
#[test]
fn trucks_and_infantry_are_rolled_on_the_arrival_turns_column_f29() {
    let data = load("campaign-game");
    let mut early = planning(&data, 1, Side::Cw, Modules::ALL);
    assert!(
        roll(&mut early, &data).1 > 0,
        "infantry arriving in Game-Turn 5"
    );
    let mut late = planning(&data, 28, Side::Cw, Modules::ALL);
    assert!(
        roll(&mut late, &data).0 >= 30,
        "medium trucks arriving in Game-Turn 32"
    );
}

// F43, 20.74: the month's points, of all kinds, spread over the stages.
#[test]
fn commonwealth_points_of_all_kinds_are_spread_evenly_f43() {
    let data = load("campaign-game");
    let mut state = planning(&data, 10, Side::Cw, Modules::ALL);
    for order in [
        plan("cw", "25-pounder", 4, "cairo"),
        plan("cw", "2-pounder", 5, "cairo"),
        plan("cw", "a9-cruiser", 1, "cairo"),
    ] {
        state.apply(&data, Side::Cw, order).unwrap();
    }
    roll(&mut state, &data);
    let by_stage = |stage| {
        state
            .production
            .lots
            .iter()
            .filter(|l| l.turn == 14 && l.stage == stage)
            .map(|l| l.points)
            .sum::<u32>()
            + state
                .production
                .trucks
                .iter()
                .filter(|l| l.turn == 14 && l.stage == stage)
                .map(|l| l.trucks.total())
                .sum::<u32>()
    };
    let parts = [by_stage(1), by_stage(2), by_stage(3)];
    let (min, max) = (parts.iter().min().unwrap(), parts.iter().max().unwrap());
    assert!(max - min <= 1, "{parts:?}");
}

// F44: the Italian infantry's first hundred covers Game-Turns 5 to 24,
// which 5 a turn over 5 to 8 could never reach.
#[test]
fn the_first_hundred_italian_infantry_run_to_game_turn_24_f44() {
    let data = load("campaign-game");
    let mut state = planning(&data, 18, Side::Axis, Modules::ALL);
    state.production.lots.push(Lot {
        side: Side::Axis,
        nation: "it".into(),
        item: "infantry".into(),
        points: 95,
        turn: 6,
        stage: 1,
        port: "benghazi".into(),
        landed: true,
    });
    let row = data.production.item("it", "infantry").unwrap();
    assert_eq!(state.replacement_room(&data, row, 20), Ok(5));
}

// F44: 61.38 bars the Commonwealth, whose paragraph it is.
#[test]
fn march_1941_bars_only_the_commonwealth_f44() {
    let data = load("rommels-arrival");
    let march = (data.scenario.start.game_turn..=data.scenario.end.game_turn)
        .find(|t| {
            data.calendar
                .week(u32::from(*t))
                .is_some_and(|w| (w.year, w.month) == (1941, 3))
        })
        .expect("March 1941 is played");
    assert!(GameState::scenario_bars(&data, Side::Cw, march).is_some());
    assert!(GameState::scenario_bars(&data, Side::Axis, march).is_none());
}

/// Phase C with every Logistics module on, `ids` stood at `at`.
fn building(data: &Data, at: &HexId, ids: &[&str]) -> (GameState, Vec<PieceId>) {
    let mut state = GameState::with_modules(data, 3, Modules::LOGISTICS).unwrap();
    auto_place(data, &mut state);
    state.pending = None;
    state.clock.phase = Phase::Organisation;
    state.player_a = Some(Side::Axis);
    state.organised = false;
    let ids: Vec<PieceId> = ids.iter().map(|i| pid(i)).collect();
    for id in &ids {
        state.pieces.get_mut(id).unwrap().location = Location::Hex(at.clone());
    }
    (state, ids)
}

const ENGINEERS: &str = "unit:it:201st-engineer-bn";

fn unfinished_road(data: &Data) -> HexId {
    data.map
        .hexes()
        .map(|h| h.id.clone())
        .find(|h| {
            data.map.neighbours(h).iter().any(|n| {
                data.map
                    .hexside(h, n)
                    .is_some_and(|s| s.has(cna_data::map::HexsideFeature::UnfinishedRoad))
            })
        })
        .unwrap()
}

fn villages(data: &Data, n: usize) -> Vec<HexId> {
    data.map
        .places()
        .filter(|p| p.kind == cna_data::map::PlaceKind::Village)
        .map(|p| p.hex.clone())
        .take(n)
        .collect()
}

fn work_project(side: Side, work: Work, builder: &PieceId) -> crate::works::WorkProject {
    crate::works::WorkProject {
        side,
        work,
        builders: vec![builder.clone()],
        stages: 0,
        halted: false,
    }
}

// F32, 52.24: the other side's pipeline work is no bar, and no news.
#[test]
fn the_enemys_pipeline_work_does_not_bar_ones_own_f32() {
    let data = load("grazianis-offensive");
    let city = data
        .map
        .hexes()
        .find(|h| h.terrain == Terrain::MajorCity)
        .unwrap()
        .id
        .clone();
    let (mut state, ids) = building(&data, &city, &[ENGINEERS]);
    let at = data
        .map
        .neighbours(&city)
        .into_iter()
        .find(|h| {
            data.map.hex(h).is_some_and(|x| x.terrain != Terrain::Sea)
                && !state.on_pipeline(&data, Side::Axis, h)
        })
        .unwrap();
    state.pieces.get_mut(&ids[0]).unwrap().location = Location::Hex(at.clone());
    state.pieces.retain(|_, p| p.side == Side::Axis);
    state
        .logistics
        .lots
        .entry(ids[0].clone())
        .or_default()
        .cargo
        .stores = 10;
    state.works.projects.insert(
        hex("C3511"),
        work_project(Side::Cw, Work::Pipeline, &ids[0]),
    );
    // The Commonwealth's "builder" is a stand-in; the Axis engineers are free.
    state
        .works
        .projects
        .get_mut(&hex("C3511"))
        .unwrap()
        .builders = Vec::new();
    state
        .start_work(&data, Side::Axis, Work::Pipeline, &at, &ids)
        .unwrap();
}

// F33, 24.23: a pinned builder earns no stage.
#[test]
fn a_pinned_builders_road_gets_no_stage_f33() {
    let data = load("grazianis-offensive");
    let at = unfinished_road(&data);
    let (mut state, ids) = building(&data, &at, &[ENGINEERS]);
    state.modules.logistics_game = false;
    state.modules.land_gaps = true;
    state
        .start_work(&data, Side::Axis, Work::Road, &at, &ids)
        .unwrap();
    state.combat.pinned.insert(ids[0].clone());
    state.record_halted_works();
    for p in state.pieces.values_mut() {
        p.cp_spent = cna_data::cp::Cp::ZERO;
    }
    state.count_works(&data, &mut Vec::new());
    assert!(state.works.projects.contains_key(&at), "not finished");
    // The next stage counts.
    state.count_works(&data, &mut Vec::new());
    assert!(!state.works.projects.contains_key(&at));
}

// F37, 24.85: work under way counts toward the two.
#[test]
fn a_third_temporary_repair_facility_is_not_begun_f37() {
    let temporary = |state: &GameState, data: &Data, side| {
        state
            .repair_facilities(data, side)
            .values()
            .filter(|k| **k == cna_data::scenario::FacilityKind::Temporary)
            .count()
    };
    // A scenario and side with room for another, and an engineer to build.
    let (data, mut state, side, engineers) = [
        "italian-campaign",
        "operation-crusader",
        "rommels-arrival",
        "campaign-game",
        "desert-fox-campaign",
    ]
    .into_iter()
    .find_map(|slug| {
        let data = load(slug);
        let mut state = GameState::with_modules(&data, 3, Modules::LOGISTICS).unwrap();
        auto_place(&data, &mut state);
        let found = [Side::Axis, Side::Cw].into_iter().find_map(|side| {
            (temporary(&state, &data, side) < 2)
                .then(|| {
                    state
                        .pieces
                        .values()
                        .find(|p| {
                            p.side == side
                                && p.kind == PieceKind::Combat
                                && state.engineer_capable(&data, p)
                        })
                        .map(|p| (side, p.id.clone()))
                })
                .flatten()
        })?;
        Some((data, state, found.0, found.1))
    })
    .expect("some scenario has room");
    state.pending = None;
    state.clock.phase = Phase::Organisation;
    state.player_a = Some(side);
    state.organised = false;
    state.modules.logistics_game = false;
    let have = state.repair_facilities(&data, side);
    let free: Vec<HexId> = villages(&data, 40)
        .into_iter()
        .filter(|h| !have.contains_key(h))
        .collect();
    state.pieces.get_mut(&engineers).unwrap().location = Location::Hex(free[0].clone());
    for i in temporary(&state, &data, side)..2 {
        let mut p = work_project(side, Work::RepairFacility, &engineers);
        p.builders.clear();
        state.works.projects.insert(free[i + 1].clone(), p);
    }
    let e = state
        .start_work(&data, side, Work::RepairFacility, &free[0], &[engineers])
        .unwrap_err();
    assert_eq!(e.case, "24.85", "{e}");
}

// An eliminated Axis squad does not come back to a Benghazi the
// Commonwealth holds (22.63).
#[test]
fn an_eliminated_axis_squad_does_not_return_to_an_enemy_benghazi() {
    let data = load("operation-crusader");
    let mut state = GameState::with_modules(&data, 5, Modules::ALL).unwrap();
    state.pending = None;
    let benghazi = data.map.place("benghazi").unwrap().hex.clone();
    let at = hex("C3511");
    state
        .logistics
        .sea
        .held_by
        .insert("benghazi".into(), Side::Cw);
    let mut enemy = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 0)
        .unwrap()
        .clone();
    state.pieces.clear();
    enemy.location = Location::Hex(at.clone());
    state.pieces.insert(enemy.id.clone(), enemy);
    let squad = state
        .squadrons
        .iter_mut()
        .find(|s| s.side == Side::Axis)
        .unwrap();
    squad.at = Location::Hex(at);
    let id = squad.id;
    state.catch_squadrons(&data, &mut Vec::new());
    state.clock.game_turn += 8;
    state.squadrons_new_stage();
    let squad = state.squadrons.iter().find(|s| s.id == id).unwrap();
    assert!(squad.returns.is_some(), "waits");
    assert_ne!(squad.hex(), Some(&benghazi));
}

// F39, 24.46: nothing else is built where a fortification is going up,
// and no fortification where other work is under way.
#[test]
fn a_fortification_and_other_work_do_not_share_a_hex_f39() {
    let data = load("grazianis-offensive");
    let at = unfinished_road(&data);
    let (mut state, ids) = building(&data, &at, &[ENGINEERS]);
    state.modules.logistics_game = false;
    state.projects.insert(
        at.clone(),
        crate::construction::Project {
            side: Side::Axis,
            item: crate::construction::Item::Fortification,
            builders: Vec::new(),
            stages: 0,
            halted: false,
        },
    );
    let e = state
        .start_work(&data, Side::Axis, Work::Road, &at, &ids)
        .unwrap_err();
    assert_eq!(e.case, "24.46", "{e}");
    state.projects.clear();
    let mut other = work_project(Side::Axis, Work::Road, &ids[0]);
    other.builders.clear();
    state.works.projects.insert(at.clone(), other);
    let order = Order::Build {
        item: crate::construction::Item::Fortification,
        hex: at.clone(),
        builders: ids.clone(),
    };
    let e = state.apply(&data, Side::Axis, order).unwrap_err();
    assert_eq!(e.case, "24.46", "{e}");
}

// F38, 24.21: in hot weather a site spends 10 Water Points for the stage.
#[test]
fn a_site_in_hot_weather_needs_water_f38() {
    let data = load("grazianis-offensive");
    let at = unfinished_road(&data);
    let (mut state, ids) = building(&data, &at, &[ENGINEERS]);
    state.modules.logistics_game = false;
    state
        .start_work(&data, Side::Axis, Work::Road, &at, &ids)
        .unwrap();
    state.modules.logistics_game = true;
    state.logistics.dumps.clear();
    for l in state.logistics.lots.values_mut() {
        l.cargo.water = 0;
    }
    state.weather = Weather::Hot;
    for p in state.pieces.values_mut() {
        p.cp_spent = cna_data::cp::Cp::ZERO;
    }
    state.count_works(&data, &mut Vec::new());
    assert!(state.works.projects.contains_key(&at), "no water, no stage");
    state
        .logistics
        .lots
        .entry(ids[0].clone())
        .or_default()
        .cargo
        .water = 12;
    state.count_works(&data, &mut Vec::new());
    assert!(!state.works.projects.contains_key(&at));
    assert_eq!(state.logistics.lots[&ids[0]].cargo.water, 2);
}

/// A Commonwealth raider beside `hex` in its movement segment.
fn raiding(data: &Data, mut state: GameState, at: &HexId) -> (GameState, PieceId) {
    state.pending = None;
    state.clock.phase = Phase::MovementCombat;
    state.clock.segment = Some(Segment::Movement);
    state.clock.half = Some(Half::A);
    state.initiative = Some(Side::Cw);
    state.player_a = Some(Side::Cw);
    let _ = data;
    let raider = crate::raiders::tests::raider(&mut state, at);
    (state, raider)
}

/// The Axis convoy at `at`, and one Axis combat unit with it.
fn guarded_convoy(data: &Data) -> (GameState, PieceId, HexId) {
    let mut state = GameState::with_modules(data, 5, Modules::LOGISTICS).unwrap();
    auto_place(data, &mut state);
    let lot = state
        .logistics
        .lots
        .iter()
        .find(|(id, l)| l.trucks.total() > 1 && state.pieces[*id].side == Side::Axis)
        .map(|(id, _)| id.clone())
        .unwrap();
    let at = hex("A4827");
    let guard = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe > 0 && p.id != lot)
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&guard).unwrap().location = Location::Hex(at.clone());
    let convoy = state.pieces.get_mut(&lot).unwrap();
    convoy.kind = PieceKind::Convoy;
    convoy.location = Location::Hex(at.clone());
    let (state, raider) = raiding(data, state, &at);
    (state, raider, at)
}

// F34, 27.52, 27.57: no raid on a pipeline or a convoy under guard.
#[test]
fn a_guarded_convoy_or_pipeline_is_not_raided_f34() {
    let data = load("grazianis-offensive");
    let (mut state, raider, at) = guarded_convoy(&data);
    let e = state
        .raid(&data, Side::Cw, &raider, &at, RaidKind::Convoy)
        .unwrap_err();
    assert_eq!(e.case, "27.57", "{e}");
    let city = data
        .map
        .hexes()
        .find(|h| h.terrain == Terrain::MajorCity)
        .unwrap()
        .id
        .clone();
    let pipe = data
        .map
        .neighbours(&city)
        .into_iter()
        .find(|h| data.map.hex(h).is_some_and(|x| x.terrain != Terrain::Sea))
        .unwrap();
    state
        .works
        .pipeline
        .entry(Side::Axis)
        .or_default()
        .insert(pipe.clone());
    assert!(state.on_pipeline(&data, Side::Axis, &pipe));
    let guard = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe > 0)
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&guard).unwrap().location = Location::Hex(pipe.clone());
    state.pieces.get_mut(&raider).unwrap().location = Location::Hex(pipe.clone());
    let e = state
        .raid(&data, Side::Cw, &raider, &pipe, RaidKind::Pipeline)
        .unwrap_err();
    assert_eq!(e.case, "27.52", "{e}");
}

// F27, 27.53: a landing strip is immune, and so is a field in a major
// city.
#[test]
fn strips_and_city_fields_are_not_raided_f27() {
    use cna_data::air::FacilityType;
    let data = crate::air::tests::data();
    let mut state = crate::air::tests::game(3);
    let (id, at) = state
        .air_ref()
        .facilities
        .iter()
        .find_map(|(id, f)| {
            let h = f.at.hex()?;
            (f.side == Side::Axis
                && f.level > 0
                && data
                    .map
                    .hex(h)
                    .is_some_and(|x| x.terrain != Terrain::MajorCity))
            .then(|| (id.clone(), h.clone()))
        })
        .unwrap();
    state.pieces.retain(|_, p| p.hex() != Some(&at));
    state.modules.works_in_play = true;
    state.air_mut().facilities.get_mut(&id).unwrap().kind = FacilityType::LandingStrip;
    let mut p = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && p.kind == PieceKind::Combat)
        .unwrap()
        .clone();
    p.id = PieceId::from("unit:cw:lrdg-test".to_owned());
    p.kind = PieceKind::Raider;
    p.toe = 0;
    p.weapons.clear();
    p.equivalent = None;
    p.cpa = None;
    p.parent = None;
    p.attached_to = None;
    p.location = Location::Hex(at.clone());
    let raider = p.id.clone();
    state.pieces.insert(raider.clone(), p);
    state.pending = None;
    state.clock.phase = Phase::MovementCombat;
    state.clock.segment = Some(Segment::Movement);
    state.clock.half = Some(Half::A);
    state.player_a = Some(Side::Cw);
    let e = state
        .clone()
        .raid(data, Side::Cw, &raider, &at, RaidKind::Airfield)
        .unwrap_err();
    assert_eq!(e.case, "27.53", "{e}");
}

// F40, 27.58: the defender gives up the truck it can best spare.
#[test]
fn a_raided_convoy_gives_up_a_light_truck_first_f40() {
    let data = load("grazianis-offensive");
    let (mut state, _, at) = guarded_convoy(&data);
    let convoy = state
        .pieces
        .values()
        .find(|p| p.kind == PieceKind::Convoy && p.hex() == Some(&at))
        .unwrap()
        .id
        .clone();
    let trucks = &mut state.logistics.lots.get_mut(&convoy).unwrap().trucks;
    trucks.light = 2;
    trucks.medium = 2;
    trucks.heavy = 2;
    state.raid_trucks(&data, &convoy);
    let left = state.truck_points(&convoy);
    assert_eq!((left.light, left.medium, left.heavy), (1, 2, 2));
}
