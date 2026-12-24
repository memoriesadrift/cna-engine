//! The other scenarios' air set-ups (61.x, 62.x, 63.x).

use super::setup::{basing_ok, is_mediterranean_bomber};
use super::*;
use crate::data::Data;
use crate::state::{GameState, Modules};

fn game(slug: &str) -> (Data, GameState) {
    let data = Data::load(slug).unwrap();
    let modules = Modules {
        air_game: true,
        ..Modules::ALL
    };
    let state =
        GameState::with_modules(&data, 1, modules).unwrap_or_else(|e| panic!("{slug}: {e}"));
    (data, state)
}

#[test]
fn every_built_scenario_sets_up_its_air_force() {
    for slug in SUPPORTED_SCENARIOS {
        let (data, state) = game(slug);
        state.air_check().unwrap();
        let air = state.air_ref();
        for side in [Side::Axis, Side::Cw] {
            let n = air
                .aircraft
                .values()
                .filter(|a| air.squadrons[&a.squadron].side == side)
                .count();
            let based = |id: &str| {
                air.aircraft
                    .values()
                    .filter(|a| a.facility == id)
                    .map(|a| a.squadron.as_str())
                    .collect::<BTreeSet<_>>()
                    .len()
            };
            let crowded: Vec<_> = air
                .facilities
                .iter()
                .filter(|(id, f)| f.side == side && based(id) > f.level as usize)
                .map(|(id, f)| (id.clone(), based(id), f.level))
                .collect();
            let fields = air.facilities.values().filter(|f| f.side == side).count();
            let crews = air.sgsus.values().filter(|g| g.side == side).count();
            let pilots: u32 = air
                .squadrons
                .values()
                .filter(|s| s.side == side)
                .flat_map(|s| s.pilots.values())
                .sum();
            assert!(crowded.is_empty(), "59.35 {slug} {side}: {crowded:?}");
            assert!(
                n > 0 && fields > 0 && crews > 0 && pilots > 0,
                "{slug} {side}"
            );
        }
        // 43.1 holds as dealt.
        let turn = data.scenario.start.game_turn;
        let bombers: Vec<_> = air
            .aircraft
            .values()
            .filter(|a| is_mediterranean_bomber(&a.type_id))
            .collect();
        let at = |ids: &[&str]| {
            bombers
                .iter()
                .filter(|a| ids.contains(&a.facility.as_str()))
                .count() as u32
        };
        assert!(
            basing_ok(
                turn,
                bombers.len() as u32,
                at(&["italy", "sicily", "crete"]),
                at(&["crete"])
            ),
            "{slug}"
        );
    }
}

#[test]
fn rommel_s_germans_come_from_the_chart_and_their_pilots_from_a_roll_61_42() {
    let (_, state) = game("rommels-arrival");
    let air = state.air_ref();
    assert!(air.squadrons.values().any(|s| s.nation == Nation::De));
    assert!(
        air.squadrons
            .values()
            .any(|s| s.nation == Nation::De && !s.pilots.is_empty())
    );
    assert_eq!(air.pilots_arrived, 0);
}

fn ju88(state: &GameState, at: &str) -> String {
    let air = state.air_ref();
    air.aircraft
        .values()
        .find(|a| a.facility == at && is_mediterranean_bomber(&a.type_id))
        .map(|a| a.squadron.clone())
        .unwrap_or_else(|| panic!("no long-range bomber at {at}"))
}

#[test]
fn most_german_bombers_stay_across_the_sea_43_1() {
    let (data, mut state) = game("rommels-arrival");
    let field = state
        .air_ref()
        .facilities
        .iter()
        .find(|(_, f)| f.side == Side::Axis && f.at.hex().is_some())
        .map(|(id, _)| id.clone())
        .unwrap();
    let mut events = Vec::new();
    let mut refused = None;
    // They may come over a squadron at a time, but not more than a quarter.
    for _ in 0..40 {
        let s = ju88(&state, "sicily");
        if let Err(e) = state.air_base(&data, Side::Axis, &s, &field, &mut events) {
            refused = Some(e);
            break;
        }
    }
    assert_eq!(refused.expect("43.11 stops it").case, "43.1");
}

#[test]
fn half_the_bombers_go_to_crete_from_game_turn_35_43_13() {
    let (data, mut state) = game("rommels-arrival");
    assert!(!state.air_ref().facilities.contains_key("crete"));
    state.clock.game_turn = 35;
    state.clock.stage = 1;
    state.clock.phase = crate::clock::Phase::Arrival;
    let mut events = Vec::new();
    state.air_reinforce(&data, &mut events);
    let (all, med, crete) = state.air_basing(&Default::default());
    assert!(basing_ok(35, all, med, crete), "{all} {med} {crete}");
}

#[test]
fn german_bombers_across_the_sea_need_no_ground_crew_43_21() {
    let (_, mut state) = game("rommels-arrival");
    let s = ju88(&state, "sicily");
    state.air_mut().sgsus.retain(|_, g| g.facility != "sicily");
    assert!(state.air_needs_no_sgsu(&s, "sicily"));
    state.air_mut().facilities.get_mut("sicily").unwrap().at = Site::Away("tunis".into());
    assert!(
        state.air_needs_no_sgsu(&s, "sicily"),
        "by facility, not place"
    );
    assert!(!state.air_needs_no_sgsu(&s, "tripoli"));
}

#[test]
fn crete_bombers_rest_on_four_opstages_a_month_43_23() {
    let (data, mut state) = game("operation-crusader");
    let squadron = ju88(&state, "crete");
    let count = 1;
    let resting: Vec<bool> = (1..=3)
        .map(|stage| {
            state.clock.stage = stage;
            state.air_crete_rests(&data)
        })
        .collect();
    assert_eq!(resting, [true, false, false]);
    state.clock.stage = 1;
    let bombing = Sortie {
        squadron: squadron.clone(),
        from: "crete".into(),
        count,
        mission: Mission::Bomb {
            target: BombTarget::Trucks {
                hex: cna_data::map::HexId::parse("C4131").unwrap(),
            },
        },
        night: false,
    };
    let e = state
        .check_sorties(&data, Side::Axis, std::slice::from_ref(&bombing))
        .unwrap_err();
    assert_eq!(e.case, "43.23");
}

/// 63.43's own air rules.
#[test]
fn the_last_chance_keeps_the_axis_in_africa_63_43() {
    let (data, mut state) = game("the-last-chance");
    let italian = state
        .air_ref()
        .aircraft
        .values()
        .find(|a| a.type_id == "aircraft:it:c-r-42-falco")
        .map(|a| (a.squadron.clone(), a.facility.clone()))
        .unwrap();
    let mut events = Vec::new();
    let refused = state
        .air_ref()
        .squadrons
        .keys()
        .filter(|id| id.contains(":axis:"))
        .cloned()
        .collect::<Vec<_>>()
        .iter()
        .find_map(|s| {
            state
                .air_base(&data, Side::Axis, s, "sicily", &mut events)
                .err()
                .filter(|e| e.case == "63.43")
        });
    assert!(refused.is_some(), "a tenth at most in Italy and Sicily");
    // No raids on Malta.
    let (squadron, from) = italian;
    let e = state
        .check_sorties(
            &data,
            Side::Axis,
            &[Sortie {
                squadron,
                from,
                count: 1,
                mission: Mission::MaltaCap,
                night: false,
            }],
        )
        .unwrap_err();
    assert_eq!(e.case, "63.43");
}

#[test]
fn german_long_range_bombers_arrive_across_the_sea_34_81_43_1() {
    let (data, mut state) = game("campaign-game");
    let mut events = Vec::new();
    for turn in 1..=50 {
        state.clock.game_turn = turn;
        state.clock.stage = 1;
        state.clock.phase = crate::clock::Phase::Arrival;
        state.air_reinforce(&data, &mut events);
    }
    let (all, med, crete) = state.air_basing(&Default::default());
    assert!(all > 0, "some have arrived");
    assert!(basing_ok(50, all, med, crete), "{all} {med} {crete}");
}
