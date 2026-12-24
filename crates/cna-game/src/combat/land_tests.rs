//! The land-combat cases `Modules::land_combat` puts right, each cited.

use super::RetreatReason;
use super::assault::Morale;
use crate::clock::Segment;
use crate::data::Data;
use crate::event::Event;
use crate::movement::test_support::{hex, moving, pid};
use crate::order::{Allocation, Assignment, Order};
use crate::piece::{Load, Location, PieceId, PieceKind};
use crate::reach::Purpose;
use crate::state::{GameState, Pending};
use cna_data::characteristics::Equivalent;
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;

const KRRC: &str = "unit:cw:1-krrc";
const RHA: &str = "unit:cw:4-rha";
const MED: &str = "unit:cw:7-med";
const RTR: &str = "unit:cw:1-rtr";

fn graziani() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

/// `at_sollum` with `land_combat` on as the combat segment opens.
fn sollum(data: &Data) -> GameState {
    let mut state = moving(data, 3, Side::Cw);
    state.modules.land_combat = true;
    for id in [KRRC, RHA, MED] {
        state.pieces.get_mut(&pid(id)).unwrap().location = Location::Hex(hex("C4021"));
    }
    state.apply(data, Side::Cw, Order::EndSegment).unwrap();
    state
}

fn put(state: &mut GameState, id: &str, at: &str) {
    state.stand_alone(&pid(id));
    state.pieces.get_mut(&pid(id)).unwrap().location = Location::Hex(hex(at));
}

fn at(state: &GameState, h: &str) -> Vec<PieceId> {
    state
        .pieces
        .values()
        .filter(|p| p.hex() == Some(&hex(h)) && p.kind.holds_ground())
        .map(|p| p.id.clone())
        .collect()
}

fn assign(piece: &str, targets: &[(&str, u32)]) -> Assignment {
    Assignment {
        piece: pid(piece),
        anti_armour: vec![],
        close_assault: targets
            .iter()
            .map(|(h, points)| Allocation {
                target: Some(hex(h)),
                points: *points,
            })
            .collect(),
    }
}

/// Guns, barrage and retreat before assault answered with nothing.
fn to_assignment(data: &Data, state: &mut GameState) {
    for (side, order) in [
        (Side::Cw, Order::GunPositions { forward: vec![] }),
        (Side::Axis, Order::GunPositions { forward: vec![] }),
        (Side::Cw, Order::Barrage { fires: vec![] }),
        (Side::Axis, Order::Barrage { fires: vec![] }),
        (Side::Axis, Order::Pass),
    ] {
        state.apply(data, side, order).unwrap();
    }
}

fn seal(
    data: &Data,
    state: &mut GameState,
    assignments: Vec<Assignment>,
) -> Result<(), crate::event::Illegal> {
    state.apply(data, Side::Cw, Order::AssignForces { assignments })?;
    state
        .apply(
            data,
            Side::Axis,
            Order::AssignForces {
                assignments: vec![],
            },
        )
        .unwrap();
    Ok(())
}

fn assault(data: &Data, state: &mut GameState, target: &str) -> Vec<Event> {
    state
        .apply(
            data,
            Side::Cw,
            Order::Assault {
                target: hex(target),
            },
        )
        .unwrap()
}

/// Answers whatever is pending until reserve release opens.
fn close_step(data: &Data, state: &mut GameState) -> Vec<Event> {
    let mut events = Vec::new();
    for _ in 0..20 {
        if state.clock.segment == Some(Segment::ReserveRelease) {
            return events;
        }
        let player = state.to_act().unwrap();
        let order = match &state.pending {
            Some(Pending::ForcedRetreat { side, pieces, .. }) => {
                let pieces = pieces.clone();
                let side = *side;
                if state.apply(data, side, Order::Pass).is_ok() {
                    continue;
                }
                let way = state
                    .reachable(data, side, &pieces, Purpose::ForcedRetreat)
                    .unwrap();
                let path = way.first().expect("a retreat or a pass").path.clone();
                Order::Retreat {
                    path,
                    fuel_from: None,
                }
            }
            None => Order::EndSegment,
            other => panic!("{other:?}"),
        };
        events.extend(state.apply(data, player, order).unwrap());
    }
    panic!("the close assault step did not close: {:?}", state.pending);
}

/// Two targets next to C4021: Fort Capuzzo and a second Italian hex.
/// Returns the second.
fn second_target(data: &Data, state: &mut GameState) -> String {
    let other = data
        .map
        .neighbours(&hex("C4021"))
        .into_iter()
        .find(|h| {
            data.map.adjacent(h, &hex("C4020"))
                && !state.pieces.values().any(|p| p.hex() == Some(h))
        })
        .unwrap()
        .to_string();
    put(state, "unit:it:i-libyan-mtr-bn", &other);
    other
}

/// Every supply unit spent but those given: (side, hex, ammunition).
fn supplies(state: &mut GameState, holding: &[(Side, &str, u32)]) -> Vec<PieceId> {
    state.modules.abstract_supply = true;
    let mut out = Vec::new();
    let ids: Vec<(PieceId, Side)> = state
        .pieces
        .values()
        .filter(|p| p.kind == PieceKind::SupplyUnit)
        .map(|p| (p.id.clone(), p.side))
        .collect();
    for (id, _) in &ids {
        state.pieces.get_mut(id).unwrap().load = Some(Load { ammo: 0, fuel: 0 });
    }
    for (side, h, ammo) in holding {
        let (id, _) = ids
            .iter()
            .find(|(id, s)| s == side && !out.contains(id))
            .unwrap();
        let p = state.pieces.get_mut(id).unwrap();
        p.location = Location::Hex(hex(h));
        p.load = Some(Load {
            ammo: *ammo,
            fuel: 5,
        });
        out.push(id.clone());
    }
    out
}

/// A split assault on two hexes by one battalion with `ammo` in range.
fn split(data: &Data, land_combat: bool, ammo: u32) -> (GameState, String) {
    let mut state = sollum(data);
    state.modules.land_combat = land_combat;
    let other = second_target(data, &mut state);
    supplies(
        &mut state,
        &[(Side::Cw, "C4021", ammo), (Side::Axis, "C4020", 40)],
    );
    to_assignment(data, &mut state);
    (state, other)
}

// 32.21, E0: ammunition is budgeted per hex assaulted as the forces are
// assigned, so no accepted assignment can leave an assault unpayable.
#[test]
fn a_split_assault_is_budgeted_hex_by_hex_32_21() {
    let data = graziani();
    let (mut state, other) = split(&data, true, 3);
    let before = state.clone();
    let order = vec![assign(KRRC, &[("C4020", 3), (&other, 3)])];
    let err = seal(&data, &mut state, order.clone()).unwrap_err();
    assert_eq!(err.case, "32.21");
    assert!(err.reason.contains(KRRC), "{}", err.reason);
    assert_eq!(state, before);
    // Enough for both: they can be made in either order.
    for first in ["C4020", other.as_str()] {
        let (mut state, other) = split(&data, true, 4);
        seal(&data, &mut state, order.clone()).unwrap();
        let second = if first == "C4020" { &other } else { "C4020" };
        for target in [first, second] {
            if matches!(state.pending, Some(Pending::ForcedRetreat { .. })) {
                let side = state.to_act().unwrap();
                state.apply(&data, side, Order::Pass).unwrap();
            }
            let events = assault(&data, &mut state, target);
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, Event::AmmunitionShort { piece } if *piece == pid(KRRC))),
                "{events:?}"
            );
        }
        close_step(&data, &mut state);
    }
}

// E0's safety net: a save already past an assignment it cannot pay for
// (accepted before the budget) can still close the step.
#[test]
fn an_assault_that_cannot_be_paid_at_resolution_is_not_made_15_15() {
    let data = graziani();
    let (mut state, other) = split(&data, false, 2);
    seal(
        &data,
        &mut state,
        vec![assign(KRRC, &[("C4020", 3), (&other, 3)])],
    )
    .unwrap();
    assault(&data, &mut state, "C4020");
    if matches!(state.pending, Some(Pending::ForcedRetreat { .. })) {
        let side = state.to_act().unwrap();
        state.apply(&data, side, Order::Pass).unwrap();
    }
    let events = assault(&data, &mut state, &other);
    assert_eq!(
        events,
        [Event::AmmunitionShort { piece: pid(KRRC) }],
        "only the shortfall is reported"
    );
    assert!(state.assaults_to_resolve().is_empty());
    close_step(&data, &mut state);
}

/// A small generator of its own: the game's is not to be disturbed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.0 >> 33) as u32) % n
    }
}

// E0 as a property: after any accepted assignment, with split assaults,
// companies and shared supply units, every assault can be made in any
// order with every attacker paid, and the step closes.
#[test]
fn any_accepted_assignment_leaves_the_player_a_legal_order() {
    let data = graziani();
    let mut dice = Dice(1);
    let (mut accepted, mut refused) = (0, 0);
    for round in 0..300 {
        let mut state = sollum(&data);
        state.rng = crate::rng::GameRng::new(round);
        let other = second_target(&data, &mut state);
        for id in [KRRC, RHA, MED] {
            if dice.below(3) == 0 {
                state.pieces.get_mut(&pid(id)).unwrap().equivalent = Some(Equivalent::Company);
            }
        }
        let (a, b, c) = (dice.below(7), dice.below(5), dice.below(20));
        supplies(
            &mut state,
            &[
                (Side::Cw, "C4021", a),
                (Side::Cw, "C4021", b),
                (Side::Axis, "C4020", c),
            ],
        );
        to_assignment(&data, &mut state);
        let mut plan = Vec::new();
        for id in [KRRC, RHA] {
            let toe = state.pieces[&pid(id)].toe;
            let targets: Vec<(&str, u32)> = match dice.below(4) {
                0 => vec![("C4020", toe)],
                1 => vec![(other.as_str(), toe)],
                2 => vec![("C4020", toe / 2), (other.as_str(), toe - toe / 2)],
                _ => continue,
            };
            plan.push(assign(id, &targets));
        }
        if seal(&data, &mut state, plan).is_err() {
            refused += 1;
            continue;
        }
        accepted += 1;
        while state.clock.segment == Some(Segment::CloseAssault) {
            if matches!(state.pending, Some(Pending::ForcedRetreat { .. })) {
                let side = state.to_act().unwrap();
                state.apply(&data, side, Order::Pass).unwrap();
                continue;
            }
            let todo = state.assaults_to_resolve();
            if todo.is_empty() {
                break;
            }
            let target = todo[dice.below(todo.len() as u32) as usize].clone();
            let events = state
                .apply(&data, Side::Cw, Order::Assault { target })
                .unwrap_or_else(|e| panic!("round {round}: {e:?}"));
            assert!(
                !events.iter().any(|e| matches!(
                    e,
                    Event::AmmunitionShort { piece } if state.pieces[piece].side == Side::Cw
                )),
                "round {round}: {events:?}"
            );
        }
        close_step(&data, &mut state);
    }
    assert!(accepted > 30 && refused > 30, "{accepted} {refused}");
}

// 14.23 with 32.21: a release may not take ammunition another assault
// has been promised.
#[test]
fn a_release_stays_within_the_ammunition_budget_14_23() {
    let data = graziani();
    let build = |ammo| {
        let mut state = sollum(&data);
        state.modules.no_armour_release = true;
        let other = second_target(&data, &mut state);
        put(&mut state, RTR, "C4021");
        // No armour at Capuzzo: the anti-armour fire there frees half
        // (14.23). The second hex is up the escarpment from Sollum.
        put(&mut state, "unit:it:lxl-tank-bn", "C3920");
        supplies(
            &mut state,
            &[(Side::Cw, "C4021", ammo), (Side::Axis, "C4020", 40)],
        );
        to_assignment(&data, &mut state);
        let toe = state.pieces[&pid(RTR)].toe;
        let mut rtr = assign(RTR, &[]);
        rtr.anti_armour = vec![Allocation {
            target: Some(hex("C4020")),
            points: toe,
        }];
        seal(&data, &mut state, vec![assign(KRRC, &[(&other, 6)]), rtr]).unwrap();
        state
    };
    let state = build(2);
    assert!(
        state.anti_armour_releases(&data).is_empty(),
        "{:?}",
        state.anti_armour_releases(&data)
    );
    let release = Order::ReleaseAntiArmour {
        piece: pid(RTR),
        target: hex("C4020"),
        points: 1,
    };
    assert_eq!(
        state
            .clone()
            .apply(&data, Side::Cw, release.clone())
            .unwrap_err()
            .case,
        "32.21"
    );
    let mut state = build(10);
    state.apply(&data, Side::Cw, release).unwrap();
}

/// Morale rolls for `ids` over many dice, from the same state.
fn morales(data: &Data, state: &GameState, ids: &[&str], enemy: u32, own: u32) -> (Vec<i32>, u32) {
    let ids: Vec<PieceId> = ids.iter().map(|i| pid(i)).collect();
    let mut state = state.clone();
    let mut ratings = Vec::new();
    let mut surrenders = 0;
    for _ in 0..400 {
        match state.assault_morale(data, &ids, enemy, own, &mut Vec::new()) {
            Morale::Rating(r) => ratings.push(r),
            Morale::Surrender => surrenders += 1,
        }
    }
    (ratings, surrenders)
}

fn with_morale(state: &mut GameState, id: &str, basic: i32, level: i32) {
    state.stand_alone(&pid(id));
    let p = state.pieces.get_mut(&pid(id)).unwrap();
    p.morale = Some(basic);
    p.cohesion.level = level;
}

// 17.25, 17.26: Surrender is real, save for steady troops, who lose that
// protection at cohesion −11 or against three times their strength.
#[test]
fn surrender_and_its_exceptions_17_25_17_26() {
    let data = graziani();
    let mut state = sollum(&data);
    let surrenders = |state: &mut GameState, basic, level, enemy, own| {
        with_morale(state, KRRC, basic, level);
        morales(&data, state, &[KRRC], enemy, own).1
    };
    assert!(surrenders(&mut state, 0, -8, 10, 10) > 0);
    assert_eq!(surrenders(&mut state, 1, -8, 10, 10), 0);
    assert!(surrenders(&mut state, 1, -8, 30, 10) > 0, "3:1 raw");
    assert_eq!(surrenders(&mut state, 1, -8, 29, 10), 0);
    assert!(surrenders(&mut state, 2, -11, 10, 10) > 0, "cohesion −11");
    assert_eq!(surrenders(&mut state, 2, -10, 10, 10), 0);
}

// 17.23: the adjusted rating stays within ±3.
#[test]
fn adjusted_morale_is_capped_at_three_17_23() {
    let data = graziani();
    let mut state = sollum(&data);
    for (basic, level, edge) in [(2, 8, 3), (-3, -6, -3)] {
        with_morale(&mut state, KRRC, basic, level);
        let (ratings, _) = morales(&data, &state, &[KRRC], 10, 10);
        assert!(ratings.iter().all(|r| r.abs() <= 3), "{ratings:?}");
        assert!(ratings.contains(&edge));
    }
}

// 6.27, 15.63: tied largest units average their basic morale and their
// cohesion; a smaller unit counts for nothing.
#[test]
fn tied_largest_units_average_their_morale_and_cohesion_6_27() {
    let data = graziani();
    let mut pair = sollum(&data);
    with_morale(&mut pair, KRRC, 3, -6);
    with_morale(&mut pair, RHA, 1, -2);
    with_morale(&mut pair, MED, -3, -16);
    for id in [KRRC, RHA] {
        pair.pieces.get_mut(&pid(id)).unwrap().equivalent = Some(Equivalent::Battalion);
    }
    pair.pieces.get_mut(&pid(MED)).unwrap().equivalent = Some(Equivalent::Company);
    let mut mean = pair.clone();
    with_morale(&mut mean, KRRC, 2, -4);
    assert_eq!(
        morales(&data, &pair, &[KRRC, RHA, MED], 10, 10),
        morales(&data, &mean, &[KRRC], 10, 10)
    );
}

/// Fort Capuzzo assaulted by 1 KRRC with the given (basic, cohesion) on
/// each side; returns the state before the assault.
fn capuzzo(data: &Data, attacker: (i32, i32), defender: (i32, i32)) -> GameState {
    let mut state = sollum(data);
    with_morale(&mut state, KRRC, attacker.0, attacker.1);
    for id in at(&state, "C4020") {
        with_morale(&mut state, id.as_str(), defender.0, defender.1);
    }
    to_assignment(data, &mut state);
    seal(data, &mut state, vec![assign(KRRC, &[("C4020", 6)])]).unwrap();
    state
}

fn no_crt(events: &[Event]) -> bool {
    !events.iter().any(|e| matches!(e, Event::Assault { .. }))
}

#[test]
fn a_defender_that_surrenders_on_morale_leaves_the_hex_17_25() {
    let data = graziani();
    // At −16 the table reads Surrender from 22 up.
    let mut state = capuzzo(&data, (2, 0), (0, -16));
    let held = at(&state, "C4020");
    let events = (0..50)
        .find_map(|seed| {
            let mut s = state.clone();
            s.rng = crate::rng::GameRng::new(seed);
            let events = assault(&data, &mut s, "C4020");
            events
                .iter()
                .any(|e| matches!(e, Event::Surrendered { .. }))
                .then(|| {
                    state = s;
                    events
                })
        })
        .expect("a surrender");
    assert!(no_crt(&events), "{events:?}");
    assert!(at(&state, "C4020").is_empty(), "{held:?}");
    assert_eq!(state.pieces[&pid(KRRC)].cohesion.level, 3, "6.24");
    close_step(&data, &mut state);
}

#[test]
fn an_attacker_surrenders_on_morale_too_17_25() {
    let data = graziani();
    let mut state = capuzzo(&data, (0, -17), (0, 0));
    let held = at(&state, "C4020");
    let events = assault(&data, &mut state, "C4020");
    assert!(events.contains(&Event::Surrendered {
        pieces: vec![pid(KRRC)]
    }));
    assert!(no_crt(&events), "{events:?}");
    assert_eq!(state.pieces[&pid(KRRC)].hex(), None);
    assert_eq!(at(&state, "C4020"), held);
    close_step(&data, &mut state);
}

#[test]
fn both_sides_surrendering_means_no_assault_and_both_engaged_17_25() {
    let data = graziani();
    let state = capuzzo(&data, (0, -17), (0, -16));
    let held = at(&state, "C4020");
    let (events, mut state) = (0..50)
        .find_map(|seed| {
            let mut s = state.clone();
            s.rng = crate::rng::GameRng::new(seed);
            let events = assault(&data, &mut s, "C4020");
            events
                .iter()
                .any(|e| matches!(e, Event::Engaged { .. }))
                .then_some((events, s))
        })
        .expect("both");
    assert!(no_crt(&events), "{events:?}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::Surrendered { .. }))
    );
    assert_eq!(at(&state, "C4020"), held);
    for id in held.iter().chain([&pid(KRRC)]) {
        assert!(state.pieces[id].engaged, "{id}");
    }
    assert!(state.assaults_to_resolve().is_empty());
    close_step(&data, &mut state);
}

fn city_hex(data: &Data) -> HexId {
    data.map.place("bardia").expect("Bardia").hex.clone()
}

fn open_neighbour(data: &Data, state: &GameState, of: &HexId, away_from: Option<&HexId>) -> HexId {
    data.map
        .neighbours(of)
        .into_iter()
        .find(|h| {
            let t = data.map.hex(h).unwrap().terrain;
            !matches!(t, Terrain::MajorCity)
                && away_from.is_none_or(|f| !data.map.adjacent(h, f) && h != f)
                && !state.pieces.values().any(|p| p.hex() == Some(h))
        })
        .unwrap()
}

fn ordered_back(state: &mut GameState, piece: &str, hexes: u32, from: &HexId) {
    state.pending = Some(Pending::ForcedRetreat {
        side: Side::Axis,
        pieces: vec![pid(piece)],
        hexes,
        from: vec![from.clone()],
        reason: RetreatReason::AssaultResult,
        raw: 40,
        overrun: false,
    });
}

fn bought_out(events: &[Event]) -> Option<u32> {
    events.iter().find_map(|e| match e {
        Event::RetreatBoughtOut { short, .. } => Some(*short),
        _ => None,
    })
}

const LIBYAN: &str = "unit:it:viii-libyan-bn";

// 15.82: the units must move away, so standing still beside the enemy
// is one short of a one-hex retreat.
#[test]
fn standing_fast_is_short_of_a_one_hex_retreat_15_82() {
    let data = graziani();
    let mut state = sollum(&data);
    put(&mut state, LIBYAN, "C4020");
    ordered_back(&mut state, LIBYAN, 1, &hex("C4021"));
    let mut moved = state.clone();
    let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
    assert_eq!(bought_out(&events), Some(1));
    let away = open_neighbour(&data, &moved, &hex("C4020"), Some(&hex("C4021")));
    let events = moved
        .apply(
            &data,
            Side::Axis,
            Order::Retreat {
                path: vec![away],
                fuel_from: None,
            },
        )
        .unwrap();
    assert_eq!(bought_out(&events), None);
}

// 15.82: units in a major city, or retreating into one, may ignore the
// rest of the retreat.
#[test]
fn a_major_city_lets_units_ignore_the_retreat_15_82() {
    let data = graziani();
    let city = city_hex(&data);
    assert!(super::terrain::city_level(&data, &city) > 0);
    let mut state = sollum(&data);
    state.stand_alone(&pid(LIBYAN));
    let p = state.pieces.get_mut(&pid(LIBYAN)).unwrap();
    p.location = Location::Hex(city.clone());
    let enemy = open_neighbour(&data, &state, &city, None);
    ordered_back(&mut state, LIBYAN, 3, &enemy);
    let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
    assert_eq!(bought_out(&events), None);
    assert_eq!(state.pieces[&pid(LIBYAN)].hex(), Some(&city));

    // Into one from next door, short of the three ordered.
    let mut state = sollum(&data);
    let next = open_neighbour(&data, &state, &city, None);
    state.stand_alone(&pid(LIBYAN));
    let p = state.pieces.get_mut(&pid(LIBYAN)).unwrap();
    p.location = Location::Hex(next.clone());
    let enemy = open_neighbour(&data, &state, &next, Some(&city));
    ordered_back(&mut state, LIBYAN, 3, &enemy);
    let offered = state
        .reachable(&data, Side::Axis, &[pid(LIBYAN)], Purpose::ForcedRetreat)
        .unwrap();
    assert!(offered.iter().any(|r| r.hex == city && r.short == 0));
    let events = state
        .apply(
            &data,
            Side::Axis,
            Order::Retreat {
                path: vec![city],
                fuel_from: None,
            },
        )
        .unwrap();
    assert_eq!(bought_out(&events), None);
}

/// Three mutually adjacent open hexes, far from every piece, with no
/// hexside feature between them: (the mover's, the one to be vacated,
/// the one still held).
fn open_triangle(data: &Data, state: &GameState) -> (HexId, HexId, HexId) {
    let open = |h: &HexId| {
        data.map.hex(h).is_some_and(|x| x.terrain == Terrain::Clear)
            && data
                .map
                .within(h, 3)
                .iter()
                .all(|n| !state.pieces.values().any(|p| p.hex() == Some(n)))
    };
    let plain = |a: &HexId, b: &HexId| data.map.hexside(a, b).is_none();
    let all: std::collections::BTreeSet<HexId> = state
        .pieces
        .values()
        .filter_map(|p| p.hex())
        .flat_map(|h| data.map.within(h, 8))
        .collect();
    for s in all.iter().filter(|h| open(h)) {
        let near = data.map.neighbours(s);
        for t in near.iter().filter(|h| open(h) && plain(s, h)) {
            for h in near.iter().filter(|h| open(h) && plain(s, h)) {
                if h != t && data.map.adjacent(t, h) && plain(t, h) {
                    return (s.clone(), t.clone(), h.clone());
                }
            }
        }
    }
    panic!("no open triangle");
}

// 10.24: a unit may follow into a hex the enemy has just vacated through
// combat, even from one enemy ZOC to another, in the ensuing movement
// segment, paying CP; the overlay agrees.
#[test]
fn a_unit_follows_into_a_vacated_hex_10_24() {
    let data = graziani();
    let mut state = moving(&data, 3, Side::Cw);
    state.modules.land_combat = true;
    let (from, gone, holder) = open_triangle(&data, &state);
    // The other hex beside both, held too, so that no way round through
    // a free hex is cheaper than the direct step.
    let flank = data
        .map
        .neighbours(&from)
        .into_iter()
        .find(|h| *h != holder && data.map.adjacent(h, &gone))
        .unwrap();
    let (a, b) = (pid(LIBYAN), pid("unit:it:ix-libyan-bn"));
    let c = pid("unit:it:i-libyan-mtr-bn");
    for (id, h) in [
        (pid(KRRC), &from),
        (a.clone(), &gone),
        (b.clone(), &holder),
        (c.clone(), &flank),
    ] {
        state.stand_alone(&id);
        let p = state.pieces.get_mut(&id).unwrap();
        p.location = Location::Hex(h.clone());
        // Big enough to exert a ZOC by itself (10.1x).
        p.equivalent = Some(Equivalent::Brigade);
        p.toe = 20;
    }
    for p in state.pieces.values_mut() {
        if ![pid(KRRC), a.clone(), b.clone(), c.clone()].contains(&p.id) && p.hex().is_some() {
            p.location = Location::Eliminated;
        }
    }
    state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
    state.apply(&data, Side::Axis, Order::Pass).unwrap();
    assert_eq!(state.clock.segment, Some(Segment::ForceAssignment));
    // One hex is left empty during the segment; the other is held off.
    state.pieces.get_mut(&a).unwrap().location = Location::Eliminated;
    state.combat.barraged.insert(holder.clone(), 100);
    state.combat.barraged.insert(flank.clone(), 100);
    seal(&data, &mut state, vec![]).unwrap();
    assert_eq!(state.clock.segment, Some(Segment::ReserveRelease));
    assert!(state.vacated.contains(&(Side::Cw, gone.clone())));
    state.apply(&data, Side::Cw, Order::EndSegment).unwrap();
    assert!(state.advance_open.contains(&(Side::Cw, gone.clone())));
    if let Some(Pending::DeclareZoc { hexes, .. }) = state.pending.clone() {
        state
            .apply(&data, Side::Axis, Order::DeclareZoc { exerting: hexes })
            .unwrap();
    }
    assert!(!state.zoc_sources(&data, &from, Side::Cw).is_empty());
    assert!(!state.zoc_sources(&data, &gone, Side::Cw).is_empty());
    let offered = state
        .reachable(&data, Side::Cw, &[pid(KRRC)], Purpose::Move)
        .unwrap();
    let into = offered.iter().find(|r| r.hex == gone).expect("offered");
    assert!(into.ends_in_zoc);
    assert_eq!(into.path, std::slice::from_ref(&gone));
    let order = Order::Move {
        pieces: vec![pid(KRRC)],
        path: into.path.clone(),
        assault: false,
        fuel_from: None,
    };
    let mut without = state.clone();
    without.advance_open.clear();
    assert_eq!(
        without
            .apply(&data, Side::Cw, order.clone())
            .unwrap_err()
            .case,
        "10.2x"
    );
    let before = state.pieces[&pid(KRRC)].cp_spent;
    state.apply(&data, Side::Cw, order).unwrap();
    let p = &state.pieces[&pid(KRRC)];
    assert_eq!(p.hex(), Some(&gone));
    assert!(p.cp_spent > before);
    assert_eq!(into.cp, p.cp_spent.saturating_sub(before));
}

// 10.24 for retreat before assault and reaction: the hex left is noted
// for the other side, and lapses once someone enters it again.
#[test]
fn a_retreat_before_assault_leaves_a_hex_to_follow_into_10_24() {
    let data = graziani();
    let mut state = sollum(&data);
    for id in at(&state, "C4020") {
        if id != pid(LIBYAN) {
            state.pieces.get_mut(&id).unwrap().location = Location::Eliminated;
        }
    }
    state.stand_alone(&pid(LIBYAN));
    state.pieces.get_mut(&pid(LIBYAN)).unwrap().contact = true;
    for (side, order) in [
        (Side::Cw, Order::GunPositions { forward: vec![] }),
        (Side::Axis, Order::GunPositions { forward: vec![] }),
        (Side::Cw, Order::Barrage { fires: vec![] }),
        (Side::Axis, Order::Barrage { fires: vec![] }),
    ] {
        state.apply(&data, side, order).unwrap();
    }
    let stack = at(&state, "C4020");
    let away = open_neighbour(&data, &state, &hex("C4020"), Some(&hex("C4021")));
    state
        .apply(
            &data,
            Side::Axis,
            Order::RetreatBeforeAssault {
                pieces: stack,
                path: vec![away],
                fuel_from: None,
            },
        )
        .unwrap();
    state.apply(&data, Side::Axis, Order::Pass).unwrap();
    while state.pending.is_some() {
        let side = state.to_act().unwrap();
        state
            .apply(
                &data,
                side,
                Order::AssignForces {
                    assignments: vec![],
                },
            )
            .unwrap();
    }
    assert!(
        state.vacated.contains(&(Side::Cw, hex("C4020"))),
        "{:?}",
        state.vacated
    );
}

/// Every piece but `keep` taken off the map.
fn only(state: &mut GameState, keep: &[&PieceId]) {
    for p in state.pieces.values_mut() {
        if !keep.contains(&&p.id) && p.hex().is_some() {
            p.location = Location::Eliminated;
        }
    }
}

/// A motorised unit on open ground beside an enemy in a salt marsh it
/// may not assault (15.36), and whose ZOC covers it.
fn beside_salt_marsh(data: &Data) -> (GameState, HexId, HexId) {
    let mut state = sollum(data);
    let (tank, enemy) = (pid(RTR), pid(LIBYAN));
    state.stand_alone(&tank);
    state.stand_alone(&enemy);
    only(&mut state, &[&tank, &enemy]);
    let marsh: Vec<HexId> = state
        .pieces
        .values()
        .filter_map(|p| p.hex())
        .flat_map(|h| data.map.within(h, 60))
        .filter(|h| data.map.hex(h).unwrap().terrain == Terrain::SaltMarsh)
        .collect();
    let p = state.pieces.get_mut(&enemy).unwrap();
    p.equivalent = Some(Equivalent::Brigade);
    p.toe = 20;
    for salt in marsh {
        state.pieces.get_mut(&enemy).unwrap().location = Location::Hex(salt.clone());
        for near in data.map.neighbours(&salt) {
            if data.map.hex(&near).unwrap().terrain != Terrain::Clear {
                continue;
            }
            state.pieces.get_mut(&tank).unwrap().location = Location::Hex(near.clone());
            state.zoc = [(salt.clone(), true)].into();
            if state.zoc_sources(data, &near, Side::Cw) == [salt.clone()] {
                return (state, near, salt);
            }
        }
    }
    panic!("no salt marsh with a ZOC out of it");
}

// 15.34: in the ZOC of an enemy terrain stops it assaulting, a unit
// retreats one hex, not 10.36's three, unless that enemy is attacked.
#[test]
fn an_enemy_that_terrain_bars_costs_one_hex_15_34() {
    let data = graziani();
    let (mut state, from, salt) = beside_salt_marsh(&data);
    state.clock.segment = Some(Segment::CloseAssault);
    state.pending = None;
    let mut attacked = state.clone();
    attacked.combat.barraged.insert(salt.clone(), 100);
    assert!(!attacked.end_close_assault(&data, &mut Vec::new()));

    let mut old = state.clone();
    old.modules.land_combat = false;
    assert!(old.end_close_assault(&data, &mut Vec::new()));
    assert!(matches!(
        old.pending,
        Some(Pending::ForcedRetreat { hexes: 3, .. })
    ));

    assert!(state.end_close_assault(&data, &mut Vec::new()));
    assert!(
        matches!(
            state.pending,
            Some(Pending::ForcedRetreat {
                hexes: 1,
                reason: RetreatReason::Terrain,
                ..
            })
        ),
        "{:?}",
        state.pending
    );
    assert_eq!(
        state
            .clone()
            .apply(&data, Side::Cw, Order::Pass)
            .unwrap_err()
            .case,
        "10.36"
    );
    let offered = state
        .reachable(&data, Side::Cw, &[pid(RTR)], Purpose::ForcedRetreat)
        .unwrap();
    let one = offered
        .iter()
        .find(|r| r.path.len() == 1 && r.short == 0)
        .expect("a hex two from the marsh")
        .clone();
    assert_eq!(data.map.distance(&salt, &one.hex, 9), Some(2));
    assert!(offered.iter().all(|r| r.short == 0 && r.hex != from));
    state
        .apply(
            &data,
            Side::Cw,
            Order::Retreat {
                path: one.path,
                fuel_from: None,
            },
        )
        .unwrap();
    close_step(&data, &mut state);
}

/// The CRT losses (attacker percentage, whether anyone surrendered) of
/// one assault on C4020 with `land_combat` on and off, same dice.
fn both_ways(data: &Data, state: &GameState, seed: u64) -> Option<(u8, u8, u8, bool)> {
    let run = |on: bool| {
        let mut s = state.clone();
        s.modules.land_combat = on;
        s.rng = crate::rng::GameRng::new(seed);
        let events = assault(data, &mut s, "C4020");
        let surrendered = events
            .iter()
            .any(|e| matches!(e, Event::Surrendered { .. }));
        events.iter().find_map(|e| match e {
            Event::Assault {
                attacker, defender, ..
            } => Some((attacker.pct, defender.pct, surrendered)),
            _ => None,
        })
    };
    let ((on, lost, surrendered), (off, _, _)) = (run(true)?, run(false)?);
    Some((on, off, lost, surrendered))
}

// 15.18: three times the strength of a defence rated in parentheses
// only ignores 20 % of its losses, and a result of 20 % or worse
// captures what is left.
#[test]
fn a_parenthesised_defence_can_be_overrun_15_18() {
    let data = graziani();
    let mut state = sollum(&data);
    let lone = state
        .pieces
        .values()
        .filter(|p| p.side == Side::Axis && p.toe > 0)
        .find(|p| {
            let parts = state.parts(&data, p);
            matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
                && parts
                    .iter()
                    .all(|x| !x.plain(super::strength::Kind::Defence))
                && parts
                    .iter()
                    .any(|x| x.per_point(super::strength::Kind::Defence, true) > 0)
        })
        .expect("a unit rated in parentheses")
        .id
        .clone();
    let krrc = pid(KRRC);
    state.stand_alone(&lone);
    state.pieces.get_mut(&lone).unwrap().location = Location::Hex(hex("C4020"));
    only(&mut state, &[&krrc, &lone]);
    // One point, so that 1 KRRC has three times its raw strength.
    state.pieces.get_mut(&lone).unwrap().toe = 1;
    with_morale(&mut state, KRRC, 0, 0);
    with_morale(&mut state, lone.as_str(), 0, 0);
    skip_to_assignment(&data, &mut state);
    seal(&data, &mut state, vec![assign(KRRC, &[("C4020", 6)])]).unwrap();
    let mut captured = 0;
    for seed in 0..60 {
        let (on, off, lost, surrendered) = both_ways(&data, &state, seed).unwrap();
        assert_eq!(on, off.saturating_sub(20), "seed {seed}");
        if lost >= 20 {
            captured += u32::from(surrendered);
        } else {
            assert!(!surrendered);
        }
    }
    assert!(captured > 0);
}

// 15.95: an all-recce probe's losses are cut by 10 %.
#[test]
fn an_all_recce_probe_loses_less_15_95() {
    let data = graziani();
    let mut state = sollum(&data);
    let recce = state
        .pieces
        .values()
        .filter(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 1)
        .find(|p| {
            p.nation
                .zip(p.id_code.as_deref())
                .and_then(|(n, code)| data.chars.row(n, code))
                .is_some_and(|r| {
                    (r.unit_type.contains("Recce") || r.unit_type.contains("Reconnaissance"))
                        && r.close_assault_offence
                            .as_ref()
                            .is_some_and(|x| x.value > Some(0))
                })
        })
        .expect("a recce unit")
        .id
        .clone();
    state.stand_alone(&recce);
    state.pieces.get_mut(&recce).unwrap().location = Location::Hex(hex("C4021"));
    only_attacker(&mut state, &recce);
    with_morale(&mut state, recce.as_str(), 0, 0);
    for id in at(&state, "C4020") {
        with_morale(&mut state, id.as_str(), 0, 0);
    }
    skip_to_assignment(&data, &mut state);
    let third = state.pieces[&recce].toe / 3;
    seal(
        &data,
        &mut state,
        vec![assign(recce.as_str(), &[("C4020", third.max(1))])],
    )
    .unwrap();
    let mut cut = 0;
    for seed in 0..60 {
        let (on, off, _, _) = both_ways(&data, &state, seed).unwrap();
        assert_eq!(on, off.saturating_sub(10), "seed {seed}");
        cut += u32::from(off > 0);
    }
    assert!(cut > 0);
}

/// The Commonwealth down to `keep`; the Axis left where it is.
fn only_attacker(state: &mut GameState, keep: &PieceId) {
    for p in state.pieces.values_mut() {
        if p.side == Side::Cw && p.id != *keep && p.hex().is_some() {
            p.location = Location::Eliminated;
        }
    }
}

/// Every step before force assignment answered with nothing.
fn skip_to_assignment(data: &Data, state: &mut GameState) {
    while state.clock.segment != Some(Segment::ForceAssignment) {
        let player = state.to_act().unwrap();
        let order = match &state.pending {
            Some(Pending::Sealed {
                step: super::SealedStep::GunPositions,
                ..
            }) => Order::GunPositions { forward: vec![] },
            Some(Pending::Sealed { .. }) => Order::Barrage { fires: vec![] },
            _ => Order::Pass,
        };
        state.apply(data, player, order).unwrap();
    }
}
