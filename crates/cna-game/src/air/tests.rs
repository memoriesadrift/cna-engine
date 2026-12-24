use super::flight::distance;
use super::*;
use crate::log::replay;
use crate::order::Order;
use crate::piece::{Location, PieceKind};
use crate::state::test_support::{auto_place, first_arrival, through_combat};
use crate::view::{Aliases, view_for};
use rand_chacha::ChaCha8Rng;
use rand_core::{RngCore, SeedableRng};
use std::sync::OnceLock;

pub(super) fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| Data::load(SUPPORTED_SCENARIOS[0]).unwrap())
}

pub(super) fn modules() -> Modules {
    let mut m = Modules::ALL;
    m.air_game = true;
    m
}

pub(super) fn hex(s: &str) -> HexId {
    HexId::parse(s).unwrap()
}

pub(super) fn game(seed: u64) -> GameState {
    let mut state = GameState::with_modules(data(), seed, modules()).unwrap();
    auto_place(data(), &mut state);
    state
}

fn pick(rng: &mut ChaCha8Rng, n: usize) -> usize {
    (rng.next_u64() % n.max(1) as u64) as usize
}

/// The two unfinished games are not joined yet: refused together with a
/// reason that says so, whichever supply module is also on.
#[test]
fn the_air_and_logistics_games_are_refused_together_33_0_48_0() {
    let mut both = Modules::LOGISTICS;
    both.air_game = true;
    let mut with_abstract = both;
    with_abstract.abstract_supply = true;
    for m in [both, with_abstract] {
        let err = GameState::with_modules(data(), 1, m)
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be played together"), "{err}");
    }
    const { assert!(!Modules::ALL.air_game && !Modules::ALL.logistics_game) };
}

#[test]
fn the_module_needs_abstract_supply_and_its_scenario_33_0() {
    let mut bare = modules();
    bare.abstract_supply = false;
    let err = GameState::with_modules(data(), 1, bare).unwrap_err();
    assert!(err.to_string().contains("33.0"), "{err}");
    // No air set-up is known for it.
    let other = Data::load("operation-brevity").unwrap();
    let err = GameState::with_modules(&other, 1, modules()).unwrap_err();
    assert!(err.to_string().contains("33.0"), "{err}");
}

#[test]
fn games_without_the_module_carry_nothing_of_it() {
    const { assert!(!Modules::ALL.air_game) };
    let state = GameState::new(data(), 1).unwrap();
    assert!(state.air.is_none());
    let json = serde_json::to_string(&state).unwrap();
    assert!(!json.contains("\"air\"") && !json.contains("air_game"));
}

#[test]
fn every_scenario_plane_pilot_and_sgsu_is_set_up_60_32_60_42() {
    let state = game(3);
    let air = state.air_ref();
    state.air_check().unwrap();
    let planes = |side: Side, malta: bool| {
        air.aircraft
            .values()
            .filter(|a| {
                air.squadrons[&a.squadron].side == side
                    && (air.facilities[&a.facility].at == Site::Away("malta".into())) == malta
            })
            .count()
    };
    assert_eq!(planes(Side::Axis, false), 394);
    assert_eq!(planes(Side::Cw, false), 143);
    assert_eq!(planes(Side::Cw, true), 31);
    let sgsus = |side| air.sgsus.values().filter(|g| g.side == side).count();
    assert_eq!((sgsus(Side::Axis), sgsus(Side::Cw)), (39, 14));
    // 35.23: no squadron over its full complement, the Free French one
    // included.
    for (id, s) in &air.squadrons {
        let n = air.aircraft.values().filter(|a| &a.squadron == id).count() as u32;
        assert!(n <= AirState::complement(s.nation, 1).1, "{id}: {n}");
    }
    assert!(air.aircraft.values().all(|a| a.fuelled && a.armed), "59.32");
    // 36.12: no facility over its capacity in SGSUs.
    for (id, f) in &air.facilities {
        let n = air.sgsus.values().filter(|g| &g.facility == id).count() as u32;
        assert!(n <= f.level, "{id}: {n} SGSUs");
    }
}

#[test]
fn the_abstract_air_rules_are_off_32_8_32_57_32_7() {
    let with = game(1);
    let mut without = GameState::new(data(), 1).unwrap();
    auto_place(data(), &mut without);
    let points = |s: &GameState| -> u32 {
        s.motorisation
            .values()
            .flat_map(|m| m.values())
            .chain(s.pieces.values().map(|p| &p.motorised))
            .sum()
    };
    // 60.92 A against 60.93: medium and heavy trucks, and 47.52's lines.
    assert!(points(&with) > points(&without));
    // 32.8 thins AA only with the air abstract.
    let pieces = |s: &GameState| {
        s.pieces
            .values()
            .filter(|p| p.kind == PieceKind::Combat)
            .count()
    };
    assert!(pieces(&with) >= pieces(&without));
}

#[test]
fn ranges_are_map_hexes_34_11_and_the_off_map_charts_r168() {
    let d = data();
    let at = |s: &str| Site::Hex(hex(s));
    let away = |s: &str| Site::Away(s.to_owned());
    // 34.11's example: C3101 to C3133 is 32 hexes.
    assert_eq!(distance(d, &at("C3101"), &at("C3133")), Some(32));
    // Sicily by Derna: 105 and the map hexes on from B5925.
    assert_eq!(distance(d, &away("sicily"), &at("B5925")), Some(105));
    assert_eq!(distance(d, &away("malta"), &away("tripoli")), Some(42));
    assert_eq!(distance(d, &away("malta"), &away("malta")), Some(0));
    // P: no flight from Alexandria to Malta.
    assert_eq!(distance(d, &away("malta"), &at("E3613")), None);
    let base = &d.air.off_map.commonwealth_bases[1];
    assert_eq!(
        distance(d, &away(&base.id), &Site::Hex(base.entry_hex.clone())),
        Some(base.hexes)
    );
}

/// A random commitment for the side to act, or `None` to pass.
fn random_sorties(state: &GameState, side: Side, rng: &mut ChaCha8Rng) -> Vec<Sortie> {
    let air = state.air_ref();
    let mut out: Vec<Sortie> = Vec::new();
    let own: Vec<(&String, &Squadron)> = air
        .squadrons
        .iter()
        .filter(|(_, s)| s.side == side)
        .collect();
    let mine: Vec<&String> = air
        .facilities
        .iter()
        .filter(|(_, f)| f.side == side && f.level > 0)
        .map(|(id, _)| id)
        .collect();
    let enemy_hexes: Vec<HexId> = state
        .pieces
        .values()
        .filter(|p| p.side != side)
        .filter_map(|p| p.hex().cloned())
        .collect();
    let enemy_fields: Vec<&String> = air
        .facilities
        .iter()
        .filter(|(_, f)| f.side != side && f.at.hex().is_some())
        .map(|(id, _)| id)
        .collect();
    for _ in 0..60 {
        let (id, _) = own[pick(rng, own.len())];
        let Some(plane) = air.aircraft.values().find(|a| &a.squadron == id) else {
            continue;
        };
        let h = enemy_hexes[pick(rng, enemy_hexes.len())].clone();
        let field = enemy_fields[pick(rng, enemy_fields.len())].clone();
        let mission = match pick(rng, 12) {
            8 => Mission::Cap {
                hex: h,
                offensive: pick(rng, 2) == 0,
            },
            9 => Mission::FlakSuppression { hex: h },
            10 => Mission::Bomb {
                target: BombTarget::Flak { hex: h },
            },
            11 => Mission::Cap {
                hex: h,
                offensive: true,
            },
            0 => Mission::Transfer {
                to: mine[pick(rng, mine.len())].clone(),
            },
            1 => Mission::Recon { hex: h },
            2 => Mission::Strafe {
                target: StrafeTarget::Infantry { hex: h },
            },
            3 => Mission::Strafe {
                target: StrafeTarget::Aircraft { facility: field },
            },
            4 => Mission::Bomb {
                target: BombTarget::Troops {
                    hex: h,
                    units: vec![],
                },
            },
            5 => Mission::Bomb {
                target: BombTarget::Dump { hex: h },
            },
            6 => Mission::Bomb {
                target: BombTarget::Facility { facility: field },
            },
            _ => Mission::Bomb {
                target: BombTarget::Trucks { hex: h },
            },
        };
        let sortie = Sortie {
            squadron: id.clone(),
            from: plane.facility.clone(),
            count: 1 + pick(rng, 9) as u32,
            mission,
            night: pick(rng, 8) == 0,
        };
        out.push(sortie);
        // Only what the engine would take is kept.
        if state.plan_flights(data(), side, &out).is_err() {
            out.pop();
        }
    }
    out
}

/// Some of the open interceptions, and a squadron or two up.
fn random_response(state: &GameState, side: Side, rng: &mut ChaCha8Rng) -> Order {
    let intercepts: Vec<Intercept> = state
        .air_intercepts(data(), side)
        .into_iter()
        .filter(|_| pick(rng, 3) == 0)
        .collect();
    let air = state.air_ref();
    let hexes: Vec<HexId> = air
        .sky
        .iter()
        .flat_map(|s| &s.flights)
        .filter(|f| f.side != side)
        .filter_map(|f| f.to.clone())
        .collect();
    let mut scrambles = Vec::new();
    for a in air.aircraft.values() {
        if hexes.is_empty() || scrambles.len() > 1 || pick(rng, 20) != 0 {
            continue;
        }
        scrambles.push(Scramble {
            squadron: a.squadron.clone(),
            from: a.facility.clone(),
            count: 1 + pick(rng, 4) as u32,
            hex: hexes[pick(rng, hexes.len())].clone(),
        });
        if state.air_scrambles(data(), side, &scrambles).is_err() {
            scrambles.pop();
        }
    }
    Order::Air(AirOrder::Respond {
        intercepts,
        scrambles,
    })
}

fn random_engagement(state: &GameState, rng: &mut ChaCha8Rng) -> Order {
    let mut fight = Vec::new();
    let mut abort = Vec::new();
    for f in state.air_ref().sky.iter().flat_map(|s| &s.flights) {
        let Some(hex) = f.to.clone() else { continue };
        if pick(rng, 2) == 0 {
            fight.push(hex.clone());
        }
        // 39.31: a mission that has fought is not offered.
        let turn_back = Abort {
            squadron: f.squadron.clone(),
            hex: hex.clone(),
        };
        if !state.air_has_fought(f.side, &turn_back) && pick(rng, 8) == 0 {
            abort.push(Abort {
                squadron: f.squadron.clone(),
                hex,
            });
        }
    }
    Order::Air(AirOrder::Engage { fight, abort })
}

/// One order for whoever is to act: random in the air, passive on land.
pub(super) fn step(state: &mut GameState, rng: &mut ChaCha8Rng) {
    let player = state.to_act().expect("no soft lock: someone is to act");
    let order = match &state.pending {
        Some(Pending::Air { step, .. }) => match step {
            AirStep::Strategic | AirStep::Convoy => Order::Pass,
            AirStep::Respond => random_response(state, player, rng),
            AirStep::Engage => random_engagement(state, rng),
            AirStep::Missions => Order::Air(AirOrder::Fly {
                sorties: random_sorties(state, player, rng),
            }),
            AirStep::Maintenance => {
                let mut trial = state.clone();
                let all = Order::Air(AirOrder::MaintainAll);
                if pick(rng, 4) > 0 && trial.apply(data(), player, all.clone()).is_ok() {
                    all
                } else {
                    Order::Pass
                }
            }
        },
        Some(Pending::PlaceArrivals { .. }) => first_arrival(data(), state),
        Some(Pending::DeclareZoc { .. }) => Order::DeclareZoc { exerting: vec![] },
        _ if state.clock.phase == crate::clock::Phase::InitiativeDeclaration => {
            Order::DeclareInitiative { player_a: player }
        }
        _ if state.pending.is_none()
            && state.clock.phase == crate::clock::Phase::MovementCombat
            && state.clock.segment == Some(crate::clock::Segment::Movement)
            && state.sides_adjacent(data()) =>
        {
            through_combat(data(), state);
            return;
        }
        _ => Order::Pass,
    };
    state
        .apply(data(), player, order.clone())
        .unwrap_or_else(|e| {
            panic!("{player} {order:?} at {}: {e}", state.clock);
        });
}

/// Every aircraft and pilot the game began with is somewhere.
pub(super) fn conserved(state: &GameState) -> (usize, u32) {
    let air = state.air_ref();
    let pilots: u32 = air
        .squadrons
        .values()
        .flat_map(|s| s.pilots.values())
        .sum::<u32>()
        + air.recovering.len() as u32
        + air.pilots_lost.values().sum::<u32>()
        // What 34.8 has added and taken since set-up.
        + air.pilots_withdrawn
        - air.pilots_arrived;
    (air.aircraft.len() - air.reinforced as usize, pilots)
}

#[test]
fn random_air_play_keeps_every_plane_and_pilot_and_never_sticks() {
    let mut flown = 0;
    for seed in 0..3u64 {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let mut state = game(seed);
        let start = conserved(&state);
        let mut steps = 0;
        while !state.is_over() {
            if let Some(Pending::Air {
                step: AirStep::Missions,
                ..
            }) = &state.pending
            {
                flown += 1;
            }
            step(&mut state, &mut rng);
            state.air_check().unwrap();
            assert_eq!(conserved(&state), start, "seed {seed} at {}", state.clock);
            steps += 1;
            assert!(steps < 4000, "seed {seed} does not end: {}", state.clock);
        }
        // 47.7: no strikes are rolled on the fleet.
        assert!(state.fleet_strikes.is_empty());
        // 36: replaying the log gives the same game.
        let again = replay(data(), &state.to_log()).unwrap();
        assert_eq!(
            serde_json::to_string(&again).unwrap(),
            serde_json::to_string(&state).unwrap()
        );
        let json = serde_json::to_string(&state).unwrap();
        let back: GameState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.air, state.air);
    }
    assert!(flown > 20, "the air phase ran: {flown}");
}

/// What `viewer`'s view holds of the other side's air: nothing but its
/// facilities.
fn assert_hidden(state: &GameState, viewer: Side) {
    let aliases = Aliases::new([3; 32]);
    let v = view_for(state, data(), &aliases, Some(viewer), false).unwrap();
    let enemy = match viewer {
        Side::Axis => "air:cw:",
        Side::Cw => "air:axis:",
    };
    let text = v["air"].to_string();
    assert!(!text.contains(enemy), "{viewer} sees {enemy}");
    let theirs = viewer.other().to_string();
    assert!(v["air"]["committed"].get(&theirs).is_none());
    // No aircraft record, the thing with a `condition`, reaches a view.
    assert!(!v.to_string().contains("\"condition\":"));
}

#[test]
fn committed_missions_and_enemy_squadrons_are_secret_3_61() {
    let mut rng = ChaCha8Rng::seed_from_u64(9);
    let mut state = game(9);
    let mut checked = 0;
    for _ in 0..600 {
        if state.is_over() {
            break;
        }
        step(&mut state, &mut rng);
        for side in [Side::Axis, Side::Cw] {
            if !state.is_over() {
                assert_hidden(&state, side);
            }
        }
        checked += usize::from(state.air_ref().committed.len() == 1);
    }
    assert!(checked > 0, "a commitment was seen while still sealed");
}

/// A game waiting on the first Land Support Air Phase.
pub(super) fn at_missions(seed: u64) -> GameState {
    let mut state = game(seed);
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    while !matches!(
        state.pending,
        Some(Pending::Air {
            step: AirStep::Missions,
            ..
        })
    ) {
        step(&mut state, &mut rng);
    }
    state
}

/// The first squadron of `side` with a plane for `mission`, and where.
pub(super) fn a_sortie(
    state: &GameState,
    side: Side,
    mission: Mission,
    count: u32,
) -> Option<Sortie> {
    let air = state.air_ref();
    air.squadrons
        .iter()
        .filter(|(_, s)| s.side == side)
        .flat_map(|(id, _)| {
            let mission = &mission;
            air.aircraft
                .values()
                .filter(move |a| &a.squadron == id)
                .map(move |a| Sortie {
                    squadron: id.clone(),
                    from: a.facility.clone(),
                    count,
                    mission: mission.clone(),
                    night: false,
                })
        })
        .find(|s| {
            state
                .plan_flights(data(), side, std::slice::from_ref(s))
                .is_ok()
        })
}

#[test]
fn a_transfer_flies_double_range_one_way_and_needs_refit_after_42_1() {
    let mut state = at_missions(4);
    let to = "tripoli".to_owned();
    let sortie = a_sortie(
        &state,
        Side::Axis,
        Mission::Transfer {
            to: "tripolitania".into(),
        },
        3,
    )
    .or_else(|| a_sortie(&state, Side::Axis, Mission::Transfer { to }, 3))
    .expect("something can transfer");
    let Mission::Transfer { to } = sortie.mission.clone() else {
        unreachable!()
    };
    let first = state.to_act().unwrap();
    for side in [first, first.other()] {
        let order = if side == Side::Axis {
            Order::Air(AirOrder::Fly {
                sorties: vec![sortie.clone()],
            })
        } else {
            Order::Pass
        };
        state.apply(data(), side, order).unwrap();
    }
    let air = state.air_ref();
    let moved: Vec<&Aircraft> = air
        .aircraft
        .values()
        .filter(|a| a.squadron == sortie.squadron && a.facility == to)
        .collect();
    assert_eq!(moved.len(), 3);
    assert!(moved.iter().all(|a| !a.fuelled && !a.refitted && a.armed));
}

#[test]
fn an_order_past_range_or_ready_capacity_is_refused_34_11_35_26() {
    let state = at_missions(4);
    let fighter = a_sortie(
        &state,
        Side::Cw,
        Mission::Transfer {
            to: "abu-seier".into(),
        },
        1,
    )
    .unwrap();
    let over = Sortie {
        count: 13,
        ..fighter
    };
    let err = state.plan_flights(data(), Side::Cw, &[over]).err().unwrap();
    assert!(["35.26", "41.14"].contains(&err.case), "{err}");
    let far = a_sortie(&state, Side::Axis, Mission::Recon { hex: hex("E3613") }, 1);
    assert!(far.is_none(), "no Italian type reaches or sees Alexandria");
}

#[test]
fn no_maintenance_in_the_first_opstage_and_refits_wait_59_36_60_32() {
    let mut rng = ChaCha8Rng::seed_from_u64(2);
    let mut state = game(2);
    while !state.is_over() && state.clock.stage == 1 && state.clock.game_turn == 1 {
        assert!(!matches!(
            state.pending,
            Some(Pending::Air {
                step: AirStep::Maintenance,
                ..
            })
        ));
        step(&mut state, &mut rng);
    }
}

#[test]
fn servicing_costs_supply_and_stays_in_capacity_38_47_2() {
    let mut rng = ChaCha8Rng::seed_from_u64(6);
    let mut state = game(6);
    let fuel = |s: &GameState| -> u32 {
        s.pieces
            .values()
            .filter_map(|p| p.load.map(|l| l.fuel))
            .sum()
    };
    loop {
        if matches!(
            state.pending,
            Some(Pending::Air {
                step: AirStep::Maintenance,
                ..
            })
        ) {
            break;
        }
        assert!(!state.is_over());
        step(&mut state, &mut rng);
    }
    let side = state.to_act().unwrap();
    let before = fuel(&state);
    let events = state
        .apply(data(), side, Order::Air(AirOrder::MaintainAll))
        .unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Air(AirEvent::Serviced { .. })))
    );
    assert!(fuel(&state) <= before);
    for f in state.air_ref().facilities.values() {
        if f.at.hex().is_some() {
            assert!(f.busy.len() as u32 <= f.kind.max_capacity(), "37.24");
        }
    }
}

#[test]
fn an_occupied_facility_is_lost_with_its_grounded_planes_35_27() {
    let mut state = at_missions(5);
    let (id, at) = state
        .air_ref()
        .facilities
        .iter()
        .find_map(|(id, f)| {
            let here = state.air_ref().aircraft.values().any(|a| &a.facility == id);
            (f.side == Side::Axis && here)
                .then(|| f.at.hex().map(|h| (id.clone(), h.clone())))
                .flatten()
        })
        .unwrap();
    let mover = state
        .pieces
        .values()
        .find(|p| p.side == Side::Cw && state.is_combatant(p))
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&mover).unwrap().location = Location::Hex(at);
    let mut events = Vec::new();
    state.air_after_order(data(), &mut events);
    let air = state.air_ref();
    assert_eq!(air.facilities[&id].side, Side::Cw);
    assert!(
        air.aircraft
            .values()
            .filter(|a| a.facility == id)
            .all(|a| a.condition == Condition::Captured)
    );
    assert!(air.sgsus.values().all(|g| g.facility != id));
    assert!(events.contains(&Event::Air(AirEvent::Overrun {
        side: Side::Axis,
        facility: id
    })));
}

/// A plane of `side` on the ground, and its facility's id.
fn a_field(state: &GameState, side: Side) -> (String, HexId) {
    let air = state.air_ref();
    air.facilities
        .iter()
        .find_map(|(id, f)| {
            let held = air.aircraft.values().filter(|a| &a.facility == id).count();
            (f.side == side && held >= 10)
                .then(|| f.at.hex().map(|h| (id.clone(), h.clone())))
                .flatten()
        })
        .expect("a field with planes")
}

#[test]
fn bombing_a_facility_takes_levels_and_grounded_planes_41_36() {
    let mut hit = false;
    for seed in 0..12 {
        let mut state = at_missions(seed);
        // The first Axis field a Commonwealth bomber reaches.
        let Some(field) = state
            .air_ref()
            .facilities
            .iter()
            .filter(|(_, f)| f.side == Side::Axis && f.at.hex().is_some())
            .map(|(id, _)| id.clone())
            .find(|id| {
                let mission = Mission::Bomb {
                    target: BombTarget::Facility {
                        facility: id.clone(),
                    },
                };
                a_sortie(&state, Side::Cw, mission, 6).is_some()
            })
        else {
            continue; // a storm over the fields
        };
        let mission = Mission::Bomb {
            target: BombTarget::Facility {
                facility: field.clone(),
            },
        };
        // Every Commonwealth bomber that reaches it.
        let mut sorties = Vec::new();
        while let Some(mut s) = state
            .air_ref()
            .squadrons
            .iter()
            .filter(|(id, q)| {
                q.side == Side::Cw && sorties.iter().all(|s: &Sortie| &s.squadron != *id)
            })
            .find_map(|(id, _)| {
                state
                    .air_ref()
                    .aircraft
                    .values()
                    .filter(|a| &a.squadron == id)
                    .find_map(|a| {
                        let s = Sortie {
                            squadron: id.clone(),
                            from: a.facility.clone(),
                            count: 6,
                            mission: mission.clone(),
                            night: false,
                        };
                        let mut all = sorties.clone();
                        all.push(s.clone());
                        state.plan_flights(data(), Side::Cw, &all).ok().map(|_| s)
                    })
            })
        {
            s.count = 6;
            sorties.push(s);
        }
        assert!(!sorties.is_empty(), "nothing reaches {field}");
        let before = state.air_ref().facilities[&field].level;
        let mut events = Vec::new();
        for side in [state.to_act().unwrap(), state.to_act().unwrap().other()] {
            let order = if side == Side::Cw {
                Order::Air(AirOrder::Fly {
                    sorties: sorties.clone(),
                })
            } else {
                Order::Pass
            };
            events.extend(state.apply(data(), side, order).unwrap());
        }
        // Both sides then answer the missions in the air (40.3x, 45.14).
        while matches!(
            state.pending,
            Some(Pending::Air {
                step: AirStep::Respond | AirStep::Engage,
                ..
            })
        ) {
            let side = state.to_act().unwrap();
            events.extend(state.apply(data(), side, Order::Pass).unwrap());
        }
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Air(AirEvent::Bombed { .. })))
        );
        let after = state.air_ref().facilities[&field].level;
        assert!(after <= before);
        hit |= after < before;
    }
    assert!(hit, "no raid in twelve took a level");
}

#[test]
fn a_bombed_pin_halves_cpa_and_lasts_the_opstage_41_9() {
    let mut state = game(1);
    let id = state
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && state.is_combatant(p) && state.cpa(p).is_some())
        .unwrap()
        .id
        .clone();
    state.air_mut().pinned.insert(id.clone());
    state.player_a = Some(Side::Axis);
    state.clock.half = Some(crate::clock::Half::A);
    assert_eq!(state.air_pin(&id), Some(PinLevel::Held));
    let cpa = state.cpa(&state.pieces[&id]).unwrap();
    assert_eq!(
        state.voluntary_cap(data(), &id).unwrap().0,
        cna_data::cp::Cp::whole(cpa / 2)
    );
    state.player_a = Some(Side::Cw);
    assert_eq!(state.air_pin(&id), Some(PinLevel::Frozen));
    state.air_start_stage();
    assert_eq!(state.air_pin(&id), None);
}

#[test]
fn a_crash_landing_accounts_for_every_plane_and_pilot_37_23() {
    for seed in 0..10 {
        let mut state = game(seed);
        let start = conserved(&state);
        let (field, _) = a_field(&state, Side::Axis);
        let planes: Vec<(u32, String)> = state
            .air_ref()
            .aircraft
            .iter()
            .filter(|(_, a)| a.facility == field)
            .map(|(id, a)| (*id, a.squadron.clone()))
            .collect();
        let squadron = planes[0].1.clone();
        let ids: Vec<u32> = planes
            .iter()
            .filter(|p| p.1 == squadron)
            .map(|p| p.0)
            .collect();
        let flight = mission::Flight {
            side: Side::Axis,
            squadron: squadron.clone(),
            from: field.clone(),
            planes: ids.clone(),
            mission: Mission::Recon { hex: hex("C4021") },
            pilots: Default::default(),
            to: Some(hex("C4021")),
            night: false,
            scrambled: false,
            fought: false,
        };
        // Its base gone and nothing else in range: down it comes.
        let air = state.air_mut();
        for f in air.facilities.values_mut() {
            f.level = 0;
        }
        let mut events = Vec::new();
        state.air_return(data(), &[flight], &mut events);
        assert_eq!(conserved(&state), start);
        assert!(ids.iter().all(|id| matches!(
            state.air_ref().aircraft[id].condition,
            Condition::Down | Condition::Destroyed
        )));
    }
}
