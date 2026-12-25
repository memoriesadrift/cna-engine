//! The later Air Game rules (`air_rules_2`), each test citing its case.

use super::tests::{a_sortie, at_missions, data, game, hex};
use super::tests_ground::{fly, reseeded};
use super::*;
use crate::data::Data;
use crate::event::Event;
use crate::piece::PieceId;
use cna_data::cp::Cp;
use cna_data::map::HexId;

/// Fair weather, a Commonwealth field moved to the frontier of Tripolitania
/// and its bombers made long-ranged, so that the boxes can be reached.
pub(super) fn near_tripoli(mut state: GameState) -> GameState {
    state.weather = crate::state::Weather::Normal;
    let (from, squadron) = {
        let air = state.air_ref();
        air.aircraft
            .values()
            .filter(|a| {
                air.squadrons[&a.squadron].side == Side::Cw
                    && air.facilities[&a.facility].at.hex().is_some()
                    && data().air.types[&a.type_id].class == AircraftClass::Bomber
            })
            .map(|a| (a.facility.clone(), a.squadron.clone()))
            .next()
            .unwrap()
    };
    let longest = data()
        .air
        .types
        .values()
        .filter(|t| t.class == AircraftClass::Bomber && t.can.bomb && t.can.night)
        .filter(|t| !t.transfer_only)
        .max_by_key(|t| (t.range, t.id.clone()))
        .unwrap()
        .id
        .clone();
    state.air_mut().facilities.get_mut(&from).unwrap().at = Site::Hex(hex("A2802"));
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == squadron && a.facility == from {
            a.type_id = longest.clone();
        }
    }
    state
}

fn box_raid(state: &GameState, target: BombTarget) -> Sortie {
    a_sortie(state, Side::Cw, Mission::Bomb { target }, 6).expect("a bomber in reach")
}

#[test]
fn bombers_raid_the_planes_in_tripoli_and_its_guns_answer_41_81_41_85() {
    let mut state = near_tripoli(at_missions(4));
    // Ten planes stand in the box, so that a tenth is one.
    for a in state
        .air_mut()
        .aircraft
        .values_mut()
        .filter(|a| a.condition == Condition::Active)
    {
        if a.facility.starts_with("A") {
            a.facility = "tripoli".into();
        }
    }
    let level = state.air_ref().facilities["tripoli"].level;
    let sortie = box_raid(
        &state,
        BombTarget::Facility {
            facility: "tripoli".into(),
        },
    );
    let (mut hurt, mut flak) = (false, false);
    for roll in 0..12 {
        let mut run = reseeded(&state, roll);
        let before = run.air_active(Side::Axis);
        let events = fly(&mut run, Side::Cw, vec![sortie.clone()]);
        hurt |= run.air_active(Side::Axis) < before;
        flak |= events
            .iter()
            .any(|e| matches!(e, Event::Air(AirEvent::BoxFlak { .. })));
        // 41.84: nothing happens to the facility.
        assert_eq!(run.air_ref().facilities["tripoli"].level, level);
        run.air_check().unwrap();
    }
    assert!(hurt, "no plane was ever hit on the ground");
    assert!(flak, "Tripoli's 25 printed points never told");
}

#[test]
fn tripoli_is_not_raided_without_the_flag_41_8() {
    let mut state = near_tripoli(at_missions(4));
    let sortie = box_raid(
        &state,
        BombTarget::Facility {
            facility: "tripoli".into(),
        },
    );
    state.modules.air_rules_2 = false;
    assert!(state.plan_flights(data(), Side::Cw, &[sortie]).is_err());
}

#[test]
fn a_port_in_a_box_counts_for_nothing_without_the_logistics_game_41_83() {
    let state = near_tripoli(game(4));
    let err = state
        .air_box_port_target(data(), Side::Cw, "tripoli")
        .unwrap_err();
    assert_eq!(err.case, "41.83");
}

/// An Italian bomber raids a hex by night, and the Commonwealth is asked
/// what it does about it.
fn a_night_raid(seed: u64) -> (GameState, HexId) {
    let mut state = at_missions(seed);
    state.weather = crate::state::Weather::Normal;
    state.air_mut().facilities.get_mut("A4829").unwrap().at = Site::Hex(hex("D3613"));
    let fort = state
        .air_ref()
        .aircraft
        .values()
        .filter(|a| state.air_ref().squadrons[&a.squadron].side == Side::Cw)
        .filter(|a| data().air.types[&a.type_id].can.scramble)
        .find_map(|a| state.air_ref().facilities[&a.facility].at.hex().cloned())
        .expect("a Commonwealth fighter field");
    // A night sortie is put in the air by hand, over the Commonwealth field.
    let id = *state
        .air_ref()
        .aircraft
        .iter()
        .find(|(_, a)| state.air_ref().squadrons[&a.squadron].side == Side::Axis)
        .unwrap()
        .0;
    let a = state.air_ref().aircraft[&id].clone();
    state.air_mut().sky = Some(Sky {
        flights: vec![mission::Flight {
            side: Side::Axis,
            squadron: a.squadron,
            from: a.facility,
            planes: vec![id],
            pilots: Default::default(),
            mission: Mission::Bomb {
                target: BombTarget::Fortification { hex: fort.clone() },
            },
            to: Some(fort.clone()),
            night: true,
            scrambled: false,
            fought: false,
        }],
        ..Default::default()
    });
    (state, fort)
}

#[test]
fn only_night_fighters_scramble_against_night_bombers_40_91_41_46() {
    let (mut state, fort) = a_night_raid(4);
    let (id, plane) = state
        .air_ref()
        .aircraft
        .iter()
        .find(|(_, a)| {
            state.air_ref().squadrons[&a.squadron].side == Side::Cw
                && state.air_ref().facilities[&a.facility].at.hex() == Some(&fort)
                && data().air.types[&a.type_id].can.scramble
        })
        .map(|(id, a)| (*id, a.clone()))
        .expect("a fighter at the field raided");
    let order = Scramble {
        squadron: plane.squadron.clone(),
        from: plane.facility.clone(),
        count: 1,
        hex: fort.clone(),
        night: true,
    };
    let check = |state: &GameState| {
        state
            .air_scrambles(data(), Side::Cw, std::slice::from_ref(&order))
            .map(|up| (up[0].0.night, up[0].1))
            .map_err(|e| e.case)
    };
    // By day fighters alone, a night scramble has nothing to fly.
    let day_fighter = data()
        .air
        .types
        .values()
        .find(|t| !t.can.night_cap && t.can.scramble)
        .unwrap()
        .id
        .clone();
    for a in state.air_mut().aircraft.values_mut() {
        if a.squadron == plane.squadron {
            a.type_id = day_fighter.clone();
        }
    }
    assert_eq!(check(&state), Err("40.31"));
    let night_fighter = data()
        .air
        .types
        .values()
        .find(|t| t.can.night_cap && t.can.scramble && t.class == AircraftClass::Fighter)
        .unwrap()
        .id
        .clone();
    let a = state.air_mut().aircraft.get_mut(&id).unwrap();
    a.type_id = night_fighter;
    (a.fuelled, a.armed, a.refitted) = (true, true, true);
    // 40.91: two on the die, at the field itself.
    let day = data().air.scramble_need(0);
    assert_eq!(check(&state), Ok((true, day.saturating_sub(2))));
    // The chart lets these types scramble by night only (40.31).
    for id_ending in ["bf-110", "ju-88c", "blenheim-mk-ivf"] {
        let mut s = state.clone();
        let t = data().air.types.keys().find(|t| t.ends_with(id_ending));
        for a in s.air_mut().aircraft.values_mut() {
            if a.squadron == plane.squadron {
                a.type_id = t.unwrap().clone();
            }
        }
        let mut by_day = order.clone();
        by_day.night = false;
        let up = s.air_scrambles(data(), Side::Cw, &[by_day]);
        assert_eq!(
            up.map(|_| ()).map_err(|e| e.case),
            Err("40.31"),
            "{id_ending}"
        );
    }
    state.modules.air_rules_2 = false;
    assert_eq!(check(&state), Err("40.91"));
}

#[test]
fn a_heavy_replacement_point_is_four_guns_on_malta_once_a_month_44_18() {
    let mut state = at_missions(4);
    let before = state.air_ref().malta_aa;
    let name = data()
        .production
        .item("cw", "heavy-aa")
        .unwrap()
        .weapon
        .clone();
    state
        .repaired
        .entry(Side::Cw)
        .or_default()
        .entry(hex("E3613"))
        .or_default()
        .insert(name, 3);
    state.air_malta_guns(data(), Side::Cw, "heavy-aa").unwrap();
    assert_eq!(state.air_ref().malta_aa, before + 4);
    let err = state
        .air_malta_guns(data(), Side::Cw, "heavy-aa")
        .unwrap_err();
    assert_eq!(err.case, "44.18");
    state.air_mut().malta_diverted = None;
    state.air_mut().malta_aa = 45;
    assert!(state.air_malta_guns(data(), Side::Cw, "heavy-aa").is_err());
}

#[test]
fn planes_change_field_on_malta_without_flying_44_15() {
    let mut state = at_missions(4);
    let id = *state.air_ref().aircraft.keys().next().unwrap();
    let squadron = state
        .air_ref()
        .squadrons
        .iter()
        .find(|(_, s)| s.side == Side::Cw)
        .unwrap()
        .0
        .clone();
    let a = state.air_mut().aircraft.get_mut(&id).unwrap();
    (a.squadron, a.facility, a.condition) = (squadron.clone(), "luqa".into(), Condition::Active);
    state
        .air_malta_move(Side::Cw, &squadron, "luqa", "takali", 1)
        .unwrap();
    assert_eq!(state.air_ref().aircraft[&id].facility, "takali");
    assert!(
        state
            .air_malta_move(Side::Cw, &squadron, "takali", "A4829", 1)
            .is_err()
    );
}

#[test]
fn commonwealth_bases_off_the_map_are_bombed_and_rebuilt_36_5() {
    let mut state = at_missions(4);
    let base = Mission::Bomb {
        target: BombTarget::Facility {
            facility: "deversoir".into(),
        },
    };
    assert!(state.air_target(data(), Side::Axis, &base).is_ok());
    let full = state.air_ref().facilities["deversoir"].level;
    state.air_damage_facility("deversoir", 99, &Default::default());
    assert_eq!(state.air_ref().facilities["deversoir"].level, 0);
    for _ in 0..20 {
        state.air_build_offmap(data());
    }
    assert_eq!(state.air_ref().facilities["deversoir"].level, full);
    state.modules.air_rules_2 = false;
    assert_eq!(
        state
            .air_target(data(), Side::Axis, &base)
            .unwrap_err()
            .case,
        "36.5"
    );
}

#[test]
fn guns_beside_an_air_field_alone_are_offered_it_12_54() {
    let mut state = at_missions(4);
    let field = state.air_ref().facilities["A4829"]
        .at
        .hex()
        .unwrap()
        .clone();
    let next = data().map.neighbours(&field)[0].clone();
    let gun = state
        .pieces
        .values()
        .find(|p| {
            p.side == Side::Cw
                && state.raw_of(data(), p, crate::combat::strength::Kind::Barrage) > 0
        })
        .expect("a gun")
        .id
        .clone();
    state.pieces.get_mut(&gun).unwrap().location = crate::piece::Location::Hex(next);
    let piece = state.pieces[&gun].clone();
    let named = state.air_shell_options(data(), Side::Cw, &piece);
    assert!(named.iter().any(|t| t.to_string() == "facility:A4829"));
    assert!(state.air_shelling_possible(data()));
    state.modules.air_rules_2 = false;
    assert!(state.air_shell_options(data(), Side::Cw, &piece).is_empty());
}

#[test]
fn no_plane_flies_through_a_storm_37_22() {
    let mut state = at_missions(4);
    let from = hex("D3613");
    let to = hex("A4829");
    let path = air_path(data(), &from, &to);
    let middle = path[path.len() / 2].clone();
    state.weather = crate::state::Weather::Sandstorm {
        sheets: middle.to_string().chars().take(1).collect(),
    };
    assert!(state.air_storm_on_way(data(), &from, &to).is_some());
    state.modules.air_rules_2 = false;
    assert_eq!(state.air_storm_on_way(data(), &from, &to), None);
}

#[test]
fn three_fighters_quieten_one_point_of_a_convoys_guns_40_74() {
    let state = game(1);
    assert_eq!(state.air_suppressed(15, 9), 12);
    assert_eq!(state.air_suppressed(2, 30), 0);
    assert_eq!(state.air_suppressed(5, 2), 5);
}

/// The Last Chance, with a parachute battalion of the Folgore or Ramcke
/// stood at an Axis field and a squadron of Ju 52s with it.
fn paratroops() -> (&'static Data, GameState, String, PieceId) {
    static DATA: std::sync::OnceLock<Data> = std::sync::OnceLock::new();
    let data = DATA.get_or_init(|| Data::load("the-last-chance").unwrap());
    let mut state = GameState::with_modules(data, 3, super::tests::modules()).unwrap();
    crate::state::test_support::auto_place(data, &mut state);
    state.weather = crate::state::Weather::Normal;
    let unit = state
        .pieces
        .values()
        .filter(|p| p.kind == crate::piece::PieceKind::Combat && p.toe > 0)
        .find(|p| state.air_airborne(data, p))
        .map(|p| p.id.clone())
        .expect("an airborne unit in The Last Chance");
    let from = state
        .air_ref()
        .facilities
        .iter()
        .find(|(_, f)| f.side == Side::Axis && f.at.hex().is_some() && f.level > 0)
        .map(|(id, _)| id.clone())
        .unwrap();
    let here = state.air_ref().facilities[&from].at.hex().unwrap().clone();
    let p = state.pieces.get_mut(&unit).unwrap();
    p.location = crate::piece::Location::Hex(here);
    p.cp_spent = Cp::ZERO;
    (data, state, from, unit)
}

/// A hex near `from` that takes a drop.
fn a_drop_zone(data: &Data, state: &GameState, from: &str) -> HexId {
    let here = state.air_ref().facilities[from].at.hex().unwrap().clone();
    let mut ring = data.map.neighbours(&here);
    for _ in 0..3 {
        let more: Vec<HexId> = ring.iter().flat_map(|h| data.map.neighbours(h)).collect();
        ring.extend(more);
    }
    ring.into_iter()
        .find(|h| *h != here && state.air_drop_zone(data, Side::Axis, h, false).is_ok())
        .expect("open ground by the field")
}

#[test]
fn a_parachute_unit_is_dropped_and_has_spent_five_points_42_4() {
    let (data, mut state, from, unit) = paratroops();
    let hex = a_drop_zone(data, &state, &from);
    let flight = mission::Flight {
        side: Side::Axis,
        squadron: String::new(),
        from,
        planes: vec![0],
        pilots: Default::default(),
        mission: Mission::Airdrop {
            hex: hex.clone(),
            unit: unit.clone(),
        },
        to: Some(hex.clone()),
        night: false,
        scrambled: false,
        fought: false,
    };
    let mut events = Vec::new();
    state.air_drop(data, std::slice::from_ref(&flight), &mut events);
    let p = &state.pieces[&unit];
    assert_eq!(p.hex(), Some(&hex));
    assert_eq!(p.cp_spent, Cp::whole(5));
    // 42.47: no further than its CPA this stage.
    let cpa = state.cpa(p).unwrap();
    let ids = std::slice::from_ref(&unit);
    assert!(state.air_dropped_limit(ids, Cp::whole(cpa - 5)).is_ok());
    assert_eq!(
        state
            .air_dropped_limit(ids, Cp::whole(cpa - 4))
            .unwrap_err()
            .case,
        "42.47"
    );
    // 42.48: once a month.
    let err = state
        .air_check_drop(data, Side::Axis, &unit, Some(&hex), &hex)
        .unwrap_err();
    assert!(["42.48", "42.32"].contains(&err.case), "{err:?}");
    state.modules.air_rules_2 = false;
    assert!(state.air_drop_zone(data, Side::Axis, &hex, false).is_err());
}

#[test]
fn nothing_is_dropped_on_an_enemy_headquarters_42_43() {
    let (data, mut state, from, _) = paratroops();
    let hex = a_drop_zone(data, &state, &from);
    let hq = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && p.kind == crate::piece::PieceKind::Hq)
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&hq).unwrap().location = crate::piece::Location::Hex(hex.clone());
    let refused = state.air_drop_zone(data, Side::Axis, &hex, false);
    assert_eq!(refused.unwrap_err().case, "42.43");
}
