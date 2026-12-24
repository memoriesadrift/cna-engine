//! Air combat and flak (§39.3–39.4, §40, §45, §46).

use super::combat::Sky;
use super::tests::{conserved, data, game, hex};
use super::tests_ground::reseeded;
use super::*;
use crate::piece::{Location, PieceKind};
use mission::Flight;

/// `n` planes of `type_id`, as a flight on `mission` to `to`.
fn flight(state: &GameState, type_id: &str, n: usize, mission: Mission) -> Flight {
    let air = state.air_ref();
    let first = air
        .aircraft
        .values()
        .find(|a| a.type_id == type_id)
        .unwrap_or_else(|| panic!("no {type_id}"));
    let squadron = first.squadron.clone();
    let planes: Vec<u32> = air
        .aircraft
        .iter()
        .filter(|(_, a)| a.squadron == squadron)
        .map(|(id, _)| *id)
        .take(n)
        .collect();
    assert_eq!(planes.len(), n, "{type_id}");
    let side = air.squadrons[&squadron].side;
    let mut f = Flight {
        side,
        squadron: squadron.clone(),
        from: first.facility.clone(),
        planes,
        pilots: Default::default(),
        to: match &mission {
            Mission::Cap { hex, .. } | Mission::FlakSuppression { hex } => Some(hex.clone()),
            _ => Some(hex("D3714")),
        },
        mission,
        night: false,
        scrambled: false,
        fought: false,
    };
    state.air_crew(data(), std::slice::from_mut(&mut f));
    f
}

fn cap(offensive: bool) -> Mission {
    Mission::Cap {
        hex: hex("D3714"),
        offensive,
    }
}

fn raid() -> Mission {
    Mission::Bomb {
        target: BombTarget::Trucks { hex: hex("D3714") },
    }
}

const CR42: &str = "aircraft:it:c-r-42-falco";
const SM79: &str = "aircraft:it:s-m-79-sparviero";
const GLADIATOR: &str = "aircraft:cw:gladiator-mk-ii";

#[test]
fn the_printed_examples_read_the_kill_table_45_5() {
    let data = data();
    // b: three Hurricane IIBs, +5 each after 11 points of manoeuvre,
    // against a Ju 88 that needs an 11.
    assert_eq!(data.air.maneuver_adjustment(11), 3);
    assert_eq!(data.air.kill_max(5), Some(26));
    assert_eq!(data.air.kill_max(-5), Some(11));
    // a: the C.R.42 fires at -2, needing 11 or 12.
    assert_eq!(data.air.maneuver_adjustment(4), 2);
    assert_eq!(data.air.kill_max(-2), Some(12));
    assert_eq!(data.air.kill_max(-13), None);
}

#[test]
fn a_scramble_is_surer_the_nearer_it_is_40_4() {
    let data = data();
    assert_eq!(data.air.scramble_need(0), 6);
    assert_eq!(data.air.scramble_need(5), 4);
    assert_eq!(data.air.scramble_need(15), 1);
    assert_eq!(data.air.scramble_need(16), 0);
}

#[test]
fn offensive_patrols_fight_and_every_loss_is_accounted_45_14() {
    let base = game(1);
    let start = conserved(&base);
    let (mut shot, mut recovering) = (false, false);
    for seed in 0..20 {
        let mut state = reseeded(&base, seed);
        let flights = vec![
            flight(&state, CR42, 9, cap(true)),
            flight(&state, GLADIATOR, 9, cap(false)),
        ];
        let mut events = Vec::new();
        let left = state.air_engagements(data(), flights, &Default::default(), &mut events);
        let flying: usize = left.iter().map(|f| f.planes.len()).sum();
        shot |= flying < 18;
        recovering |= !state.air_ref().recovering.is_empty();
        assert_eq!(conserved(&state), start);
        state.air_check().unwrap();
    }
    assert!(shot && recovering);
}

#[test]
fn a_raid_neither_side_will_fight_over_goes_home_45_14() {
    let mut state = game(1);
    let flights = vec![
        flight(&state, SM79, 6, raid()),
        flight(&state, GLADIATOR, 3, cap(false)),
    ];
    let mut events = Vec::new();
    let left = state.air_engagements(data(), flights.clone(), &Default::default(), &mut events);
    assert!(left.is_empty(), "{left:?}");
    // Either side asking for it is enough.
    let fight = [hex("D3714")].into_iter().collect();
    let sky = Sky {
        fight,
        ..Sky::default()
    };
    let left = state.air_engagements(data(), flights, &sky, &mut events);
    assert!(left.iter().any(|f| f.side == Side::Axis), "{events:?}");
}

#[test]
fn flak_brings_planes_down_and_a_big_raid_draws_more_46() {
    let base = game(1);
    let at = hex("D3714");
    let mut downed = 0;
    for seed in 0..30 {
        let mut state = reseeded(&base, seed);
        let flights = vec![flight(&state, SM79, 9, raid())];
        let ids: Vec<_> = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 0)
            .map(|p| p.id.clone())
            .collect();
        for id in ids {
            state.pieces.get_mut(&id).unwrap().location = Location::Hex(at.clone());
        }
        let mut events = Vec::new();
        let left = state.air_flak(data(), flights, false, &mut events);
        downed += 9 - left.iter().map(|f| f.planes.len()).sum::<usize>();
    }
    assert!(downed > 0);
    // 46: one column for each full twelve bombers beyond twelve.
    assert_eq!(flak::density_shift(23), 0);
    assert_eq!(flak::density_shift(24), 1);
}

#[test]
fn a_pilot_shot_down_flies_again_three_stages_later_40_17() {
    let mut state = game(1);
    let squadron = state
        .air_ref()
        .squadrons
        .iter()
        .find(|(_, s)| !s.pilots.is_empty())
        .map(|(id, _)| id.clone())
        .unwrap();
    let before = state.air_ref().pilots_of(&squadron);
    let rating = *state.air_ref().squadrons[&squadron]
        .pilots
        .keys()
        .next()
        .unwrap();
    state.air_pilot_lost(&squadron, rating, true);
    assert_eq!(state.air_ref().pilots_of(&squadron), before - 1);
    for stage in 1..=3 {
        assert_eq!(state.air_ref().pilots_of(&squadron), before - 1, "{stage}");
        state.clock.stage += 1;
        if state.clock.stage > 3 {
            state.clock.stage = 1;
            state.clock.game_turn += 1;
        }
        state.air_start_stage();
    }
    assert_eq!(state.air_ref().pilots_of(&squadron), before);
}

#[test]
fn a_flight_path_runs_hex_by_hex_from_base_to_target_40_27() {
    let data = data();
    let (from, to) = (hex("C4807"), hex("D3714"));
    let path = combat::air_path(data, &from, &to);
    assert_eq!(path.first(), Some(&from));
    assert_eq!(path.last(), Some(&to));
    assert!(path.windows(2).all(|w| data.map.adjacent(&w[0], &w[1])));
    assert_eq!(
        path.len() as u32,
        data.map.distance(&from, &to, 400).unwrap() + 1
    );
}

#[test]
fn missions_up_show_the_enemy_only_their_target_hexes_34_71() {
    let mut state = super::tests::at_missions(4);
    state.weather = crate::state::Weather::Normal;
    let mission = Mission::Bomb {
        target: BombTarget::Trucks { hex: hex("C4507") },
    };
    let sortie = super::tests::a_sortie(&state, Side::Axis, mission, 6).expect("a raid");
    while matches!(
        state.pending,
        Some(Pending::Air {
            step: AirStep::Missions,
            ..
        })
    ) {
        let side = state.to_act().unwrap();
        let order = if side == Side::Axis {
            crate::order::Order::Air(AirOrder::Fly {
                sorties: vec![sortie.clone()],
            })
        } else {
            crate::order::Order::Pass
        };
        state.apply(data(), side, order).unwrap();
    }
    assert!(matches!(
        state.pending,
        Some(Pending::Air {
            step: AirStep::Respond,
            ..
        })
    ));
    let cw = view::view(&state, data(), Some(Side::Cw), false);
    assert_eq!(cw["contacts"][0]["hex"], "C4507");
    assert!(cw["flights"].as_array().unwrap().is_empty());
    assert!(!cw.to_string().contains("air:axis:"), "{cw}");
    let axis = view::view(&state, data(), Some(Side::Axis), false);
    assert_eq!(axis["flights"][0]["planes"], 6);
}

#[test]
fn pilots_moved_in_play_sit_out_40_13() {
    let mut state = super::tests::at_missions(4);
    let side = state.to_act().unwrap();
    let data = data();
    let air = state.air_ref();
    let fighters: Vec<_> = air
        .squadrons
        .iter()
        .filter(|(id, q)| {
            q.side == side
                && air.aircraft.values().any(|a| {
                    &a.squadron == *id
                        && data.air.types[&a.type_id].class == cna_data::air::AircraftClass::Fighter
                })
        })
        .map(|(id, _)| id.clone())
        .collect();
    let (from, rating) = fighters
        .iter()
        .find_map(|id| Some((id.clone(), *air.squadrons[id].pilots.keys().next()?)))
        .expect("a rated pilot");
    let start = conserved(&state);
    // Some other squadron with a plane to spare for him.
    let moved = fighters.iter().filter(|to| **to != from).any(|to| {
        let order = AirOrder::Pilots {
            from: from.clone(),
            to: to.clone(),
            rating,
            count: 1,
        };
        state
            .apply(data, side, crate::order::Order::Air(order))
            .is_ok()
    });
    assert!(moved);
    assert_eq!(state.air_ref().recovering.len(), 1);
    assert_eq!(state.to_act(), Some(side), "the missions are still to come");
    assert_eq!(conserved(&state), start);
}

#[test]
fn a_mission_is_met_once_in_a_hex_40_27_e_044() {
    let mut state = game(1);
    let mut second = flight(&state, GLADIATOR, 3, cap(true));
    second.squadron = flight(&state, CR42, 1, cap(true)).squadron;
    second = Flight {
        side: Side::Cw,
        planes: flight(&state, GLADIATOR, 6, cap(true)).planes[3..].to_vec(),
        squadron: "other".into(),
        ..second
    };
    let first = flight(&state, GLADIATOR, 3, cap(true));
    let meet = |squadron: &str| Intercept {
        squadron: squadron.to_owned(),
        target: hex("D3714"),
        at: hex("D3613"),
    };
    let mut sky = Sky {
        flights: vec![first.clone(), second, flight(&state, SM79, 6, raid())],
        ..Sky::default()
    };
    sky.respond.insert(
        Side::Cw,
        (vec![meet(&first.squadron), meet("other")], vec![]),
    );
    state.air_mut().sky = Some(sky);
    // The second patrol has no squadron record: it must never fight.
    let mut events = Vec::new();
    state.air_respond(data(), &mut events);
    let met = events
        .iter()
        .filter(|e| matches!(e, Event::Air(AirEvent::Intercepted { .. })))
        .count();
    assert_eq!(met, 1, "{events:?}");
}

#[test]
fn the_attacker_says_where_the_spare_fighters_go_45_23() {
    // Defenders worth 2, 5 and 3; five attackers. One each first, the
    // weakest covered first.
    let worth = [2, 5, 3];
    let on = |t: Surplus| combat::cover(5, &worth, t);
    assert_eq!(on(Surplus::Weakest), vec![0, 2, 1, 0, 0]);
    assert_eq!(on(Surplus::Strongest), vec![0, 2, 1, 1, 1]);
    assert_eq!(on(Surplus::Spread), vec![0, 2, 1, 0, 2]);
    // 45.33: screened planes need not all be covered.
    assert_eq!(combat::pile(4, &worth, Screened::Spread), vec![0, 2, 1, 0]);
    assert_eq!(combat::pile(4, &worth, Screened::Concentrate), vec![0; 4]);
    assert!(combat::pile(4, &worth, Screened::Leave).is_empty());
}

#[test]
fn tactics_are_set_in_any_air_step_and_kept_secret_45_23() {
    let mut state = game(1);
    state.air_mut().unconfirmed.clear();
    state.pending = Some(crate::state::Pending::Air {
        step: AirStep::Missions,
        waiting: vec![Side::Axis, Side::Cw],
    });
    let tactics = Tactics {
        surplus: Surplus::Strongest,
        screened: Screened::Concentrate,
    };
    let order = crate::order::Order::Air(AirOrder::Tactics(tactics));
    state.apply(data(), Side::Axis, order).unwrap();
    // The step is not spent by it.
    assert_eq!(state.to_act(), Some(Side::Axis));
    assert_eq!(state.air_ref().tactics[&Side::Axis], tactics);
    let aliases = crate::view::Aliases::new([3; 32]);
    let sees = |s| {
        crate::view::view_for(&state, data(), &aliases, Some(s), false).unwrap()["air"]["tactics"]
            .clone()
    };
    assert!(sees(Side::Axis)["axis"].is_object());
    assert!(sees(Side::Cw).get("axis").is_none());
}

/// Every Commonwealth gun-class unit at D3714 with anti-aircraft points
/// and one supply unit beside it holding `ammo`; nothing else of theirs
/// is near.
fn gun_line(state: &mut GameState, ammo: u32) -> (Vec<PieceId>, PieceId) {
    let data = data();
    let at = hex("D3714");
    let guns: Vec<PieceId> = state
        .pieces
        .values()
        .filter(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 0)
        .filter(|p| state.is_gun_unit(data, p))
        .filter(|p| {
            let mut one = state.clone();
            one.pieces.get_mut(&p.id).unwrap().location = Location::Hex(at.clone());
            let mut lone = one.clone();
            for q in lone.pieces.values_mut() {
                if q.id != p.id && q.hex() == Some(&at) {
                    q.location = Location::Eliminated;
                }
            }
            let fire = lone.air_aa_points(data, Side::Cw, &at, false);
            fire.heavy + fire.light > 0
        })
        .map(|p| p.id.clone())
        .take(3)
        .collect();
    assert_eq!(guns.len(), 3);
    let dump = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && p.kind == PieceKind::SupplyUnit)
        .map(|p| p.id.clone())
        .unwrap();
    for p in state.pieces.values_mut() {
        if p.side == Side::Cw {
            p.location = Location::Eliminated;
        }
    }
    for id in &guns {
        state.pieces.get_mut(id).unwrap().location = Location::Hex(at.clone());
    }
    let p = state.pieces.get_mut(&dump).unwrap();
    p.location = Location::Hex(at);
    p.load = Some(crate::piece::Load { ammo, fuel: 5 });
    (guns, dump)
}

fn ammo_of(state: &GameState, id: &PieceId) -> u32 {
    state.pieces[id].load.unwrap().ammo
}

fn volley(state: &mut GameState) -> Vec<Event> {
    let flights = vec![flight(state, SM79, 9, raid())];
    let mut events = Vec::new();
    state.air_flak(data(), flights, false, &mut events);
    events
}

#[test]
fn a_gun_unit_pays_one_ammunition_point_for_each_target_group_47_21() {
    let mut state = game(1);
    let (guns, dump) = gun_line(&mut state, 20);
    let events = volley(&mut state);
    assert_eq!(ammo_of(&state, &dump), 20 - guns.len() as u32);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Air(AirEvent::Flak { .. })))
    );
    // 3.61: the raider hears of the fire, not of who paid for it.
    let aliases = crate::view::Aliases::new([3; 32]);
    let seen = crate::view::events_for(&state, &aliases, &events, Some(Side::Axis), false);
    let seen = serde_json::Value::from(seen).to_string().to_lowercase();
    assert!(
        seen.contains("flak") && !seen.contains("ammunition"),
        "{seen}"
    );
}

#[test]
fn without_ammunition_a_gun_unit_does_not_fire_47_21() {
    let mut state = game(1);
    let (guns, dump) = gun_line(&mut state, 0);
    let events = volley(&mut state);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::Air(AirEvent::Flak { .. }))),
        "{events:?}"
    );
    assert_eq!(ammo_of(&state, &dump), 0);
    // Two points: two of the three guns.
    state
        .pieces
        .get_mut(&dump)
        .unwrap()
        .load
        .as_mut()
        .unwrap()
        .ammo = 2;
    volley(&mut state);
    assert_eq!(state.pieces[&dump].load.unwrap().ammo, 0, "{guns:?}");
}

#[test]
fn guns_hold_their_fire_at_the_reserve_their_owner_sets_46_27() {
    let mut state = game(1);
    let (_, dump) = gun_line(&mut state, 12);
    state
        .air_now(data(), Side::Cw, &AirOrder::FlakReserve { ammo: 11 })
        .unwrap();
    volley(&mut state);
    assert_eq!(ammo_of(&state, &dump), 11);
    // 3.61: the enemy does not learn of it.
    let aliases = crate::view::Aliases::new([3; 32]);
    let seen = |side| {
        crate::view::view_for(&state, data(), &aliases, Some(side), false).unwrap()["air"]
            ["flak_reserve"]
            .clone()
    };
    assert_eq!(seen(Side::Cw)["cw"], 11);
    assert_eq!(seen(Side::Axis), serde_json::json!({}));
}

#[test]
fn a_fighter_without_a_named_pilot_has_a_zero_rated_one_34_83_40_16() {
    let mut state = game(1);
    let squadron = state
        .air_ref()
        .squadrons
        .iter()
        .find(|(_, s)| !s.pilots.is_empty())
        .map(|(id, _)| id.clone())
        .unwrap();
    let named = state.air_ref().pilots_of(&squadron);
    // A zero-rated pilot lost takes nobody off the roster.
    state.air_pilot_lost(&squadron, 0, false);
    assert_eq!(state.air_ref().pilots_of(&squadron), named);
    assert!(state.air_ref().pilots_lost.is_empty());
}

/// 39.31: once a mission has been in air-to-air combat it cannot be
/// turned back.
#[test]
fn a_mission_that_has_fought_cannot_abort_39_31() {
    let mut state = game(1);
    let raiders = flight(&state, SM79, 6, raid());
    let patrol = flight(&state, GLADIATOR, 3, cap(true));
    let mut sky = Sky {
        flights: vec![raiders.clone(), patrol.clone()],
        ..Sky::default()
    };
    sky.respond.insert(
        Side::Cw,
        (
            vec![Intercept {
                squadron: patrol.squadron.clone(),
                target: hex("D3714"),
                at: hex("D3613"),
            }],
            vec![],
        ),
    );
    state.air_mut().sky = Some(sky);
    let mut events = Vec::new();
    state.air_respond(data(), &mut events);
    let sky = state.air_ref().sky.clone().unwrap();
    let met = sky.flights.iter().find(|f| f.side == Side::Axis).unwrap();
    assert!(met.fought);
    let mut aborting = sky.clone();
    aborting.abort.insert(
        Side::Axis,
        [Abort {
            squadron: raiders.squadron.clone(),
            hex: hex("D3714"),
        }]
        .into_iter()
        .collect(),
    );
    events.clear();
    state.air_engagements(data(), aborting.flights.clone(), &aborting, &mut events);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Air(AirEvent::Aborted { allowed: false, .. })))
    );
    // The order itself is refused: the owner knows its planes have fought.
    state.pending = Some(crate::state::Pending::Air {
        step: AirStep::Engage,
        waiting: vec![Side::Axis],
    });
    let order = crate::order::Order::Air(AirOrder::Engage {
        fight: Vec::new(),
        abort: vec![Abort {
            squadron: raiders.squadron.clone(),
            hex: hex("D3714"),
        }],
    });
    let e = state.apply(data(), Side::Axis, order).unwrap_err();
    assert_eq!(e.case, "39.31");
}

/// 39.37: fighters a bomber relies on as its screen may not turn back
/// with it.
#[test]
fn a_screen_that_is_relied_on_may_not_abort_39_37() {
    let mut state = game(1);
    let flights = vec![
        flight(&state, SM79, 6, raid()),
        flight(&state, CR42, 3, cap(false)),
        flight(&state, GLADIATOR, 9, cap(false)),
    ];
    let abort = |f: &Flight| Abort {
        squadron: f.squadron.clone(),
        hex: hex("D3714"),
    };
    let mut sky = Sky::default();
    sky.abort.insert(
        Side::Axis,
        [abort(&flights[0]), abort(&flights[1])]
            .into_iter()
            .collect(),
    );
    let mut events = Vec::new();
    state.air_engagements(data(), flights.clone(), &sky, &mut events);
    let allowed = |squadron: &str, events: &[Event]| {
        events.iter().any(|e| {
            matches!(e, Event::Air(AirEvent::Aborted { squadron: s, allowed: true, .. }) if s == squadron)
        })
    };
    assert!(allowed(&flights[0].squadron, &events), "{events:?}");
    assert!(!allowed(&flights[1].squadron, &events), "{events:?}");
    // Alone, the fighters may go if their rating allows.
    let mut sky = Sky::default();
    sky.abort
        .insert(Side::Axis, [abort(&flights[1])].into_iter().collect());
    events.clear();
    state.air_engagements(data(), flights.clone(), &sky, &mut events);
    assert!(allowed(&flights[1].squadron, &events), "{events:?}");
}

/// 40.23: it is three fighters on offensive patrol in the hex, however
/// many squadrons they come from, that hold the hexes around it.
#[test]
fn two_small_patrols_together_hold_the_hexes_around_40_23() {
    let mut state = game(1);
    let data = data();
    let raiders = flight(&state, SM79, 6, raid());
    let base = state.air_base_hex(&raiders).unwrap();
    let path = combat::air_path(data, &base, &hex("D3714"));
    // A hex beside the path and not on it.
    let beside = path[1..path.len() - 1]
        .iter()
        .flat_map(|h| data.map.neighbours(h))
        .find(|h| !path.contains(h) && !data.map.adjacent(h, &hex("D3714")))
        .unwrap();
    let mut one = flight(&state, GLADIATOR, 2, cap(true));
    one.to = Some(beside.clone());
    let mut two = flight(&state, GLADIATOR, 4, cap(true));
    two.planes.drain(..2);
    two.to = Some(beside.clone());
    state.air_mut().sky = Some(Sky {
        flights: vec![raiders.clone(), one.clone()],
        ..Sky::default()
    });
    assert!(state.air_intercepts(data, Side::Cw).is_empty(), "two only");
    state.air_mut().sky = Some(Sky {
        flights: vec![raiders, one, two],
        ..Sky::default()
    });
    assert!(!state.air_intercepts(data, Side::Cw).is_empty());
}
