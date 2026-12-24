//! A retreat of *n* hexes moves at least *n* and ends at least *n* from
//! the enemy that inflicted it (15.82), a hex not retreated costing 10 %.

use super::RetreatReason;
use crate::data::Data;
use crate::order::Order;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::test_support::auto_place;
use crate::state::{GameState, Modules, Pending};
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use cna_rules::ruleset::R012;

fn data() -> Data {
    Data::load("grazianis-offensive").unwrap()
}

fn set_up(data: &Data, seed: u64) -> GameState {
    let mut state = GameState::with_modules(data, seed, Modules::ALL).unwrap();
    auto_place(data, &mut state);
    state
}

/// An enemy hex and a straight open run of four hexes leading away from
/// it, the first adjacent.
fn run(data: &Data, state: &GameState) -> (HexId, [HexId; 4]) {
    let open = |h: &HexId| {
        data.map.hex(h).is_some_and(|x| {
            x.terrain == Terrain::Clear && x.settlement.is_none() && data.in_play(h)
        }) && !state.pieces.values().any(|p| {
            p.hex()
                .is_some_and(|q| data.map.distance(h, q, 3).is_some())
        })
    };
    let mut all: Vec<HexId> = state
        .pieces
        .values()
        .filter_map(|p| p.hex())
        .flat_map(|h| data.map.within(h, 14))
        .collect();
    all.sort();
    for enemy in all.iter().filter(|h| open(h)) {
        let mut path = vec![enemy.clone()];
        while path.len() < 5 {
            let want = path.len() as u32;
            let next = data
                .map
                .neighbours(path.last().unwrap())
                .into_iter()
                .find(|n| {
                    open(n)
                        && data.map.distance(enemy, n, want) == Some(want)
                        && (want < 2 || data.map.distance(&path[1], n, want - 1) == Some(want - 1))
                });
            match next {
                Some(n) => path.push(n),
                None => break,
            }
        }
        if path.len() == 5 {
            let [e, a, b, c, d]: [HexId; 5] = path.try_into().unwrap();
            return (e, [a, b, c, d]);
        }
    }
    panic!("no open run");
}

fn short(data: &Data, state: &GameState, n: u32, enemy: &HexId, start: &HexId, end: &HexId) -> u32 {
    state.retreat_shortfall(
        data,
        RetreatReason::AssaultResult,
        n,
        std::slice::from_ref(enemy),
        start,
        end,
    )
}

#[test]
fn every_hex_not_retreated_counts_15_82() {
    let data = data();
    let state = set_up(&data, 1);
    let (e, [a, b, c, d]) = run(&data, &state);
    let ends = [a.clone(), b, c, d];
    // n, then the shortfall having moved 0, 1, 2 and 3 hexes straight back.
    for (n, want) in [(1, [1, 0, 0, 0]), (2, [2, 1, 0, 0]), (3, [3, 2, 1, 0])] {
        for (moved, end) in ends.iter().enumerate() {
            assert_eq!(
                short(&data, &state, n, &e, &a, end),
                want[moved],
                "retreat {n}, {moved} moved"
            );
        }
    }
}

#[test]
fn moving_about_without_getting_away_is_not_retreating_15_82() {
    let data = data();
    let state = set_up(&data, 1);
    let (e, [_, b, c, _]) = run(&data, &state);
    // From two hexes off, one hex further back: far enough from the enemy
    // for a two-hex result, but only one hex retreated.
    assert_eq!(short(&data, &state, 2, &e, &b, &c), 1);
}

#[test]
fn a_major_city_ignores_the_rest_15_82() {
    let data = data();
    let state = set_up(&data, 1);
    let city = data.map.place("alexandria-west").unwrap().hex.clone();
    let near = data.map.neighbours(&city)[0].clone();
    assert_eq!(short(&data, &state, 3, &near, &city, &city), 0);
}

#[test]
fn an_old_game_keeps_the_end_distance_alone() {
    let data = data();
    let mut state = set_up(&data, 1);
    state.modules.full_retreat = false;
    let (e, [a, b, ..]) = run(&data, &state);
    assert_eq!(short(&data, &state, 2, &e, &a, &b), 0);
}

/// A battalion of `state`'s ordered back `hexes` from `enemy`.
fn ordered(state: &mut GameState, enemy: &HexId, start: &HexId, hexes: u32) -> PieceId {
    let id = state
        .pieces
        .values()
        .find(|p| {
            p.side == Side::Axis && p.kind == PieceKind::Combat && p.toe > 3 && p.hex().is_some()
        })
        .unwrap()
        .id
        .clone();
    state.pieces.get_mut(&id).unwrap().location = Location::Hex(start.clone());
    state.pending = Some(Pending::ForcedRetreat {
        side: Side::Axis,
        pieces: vec![id.clone()],
        hexes,
        from: vec![enemy.clone()],
        reason: RetreatReason::AssaultResult,
        raw: 40,
        overrun: false,
    });
    id
}

#[test]
fn a_blocked_retreat_never_locks_the_game_15_82() {
    let data = data();
    for r012 in [R012::BuyOut, R012::MustRetreat] {
        let mut state = set_up(&data, 1);
        state.ruleset.r012 = r012;
        let (e, [a, b, ..]) = run(&data, &state);
        let id = ordered(&mut state, &e, &a, 3);
        // Every way out but the one hex `b` is taken by the enemy.
        let blockers: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Cw && p.kind == PieceKind::Combat && p.toe > 0)
            // Guns, which hold their hexes and project no ZOC.
            .filter(|p| state.is_gun_unit(&data, p))
            .map(|p| p.id.clone())
            .collect();
        let ring: Vec<HexId> = data
            .map
            .neighbours(&a)
            .into_iter()
            .chain(data.map.neighbours(&b))
            .filter(|h| *h != a && *h != b)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        assert!(
            blockers.len() >= ring.len(),
            "{} guns for {}",
            blockers.len(),
            ring.len()
        );
        for (p, h) in blockers.iter().zip(&ring) {
            state.pieces.get_mut(p).unwrap().location = Location::Hex(h.clone());
        }
        let toe = state.pieces[&id].toe;
        state
            .apply(&data, Side::Axis, Order::Pass)
            .unwrap_or_else(|e| panic!("{r012:?}: {e}"));
        assert!(state.pending.is_none());
        assert!(state.pieces[&id].toe < toe, "three hexes short cost points");
    }
}
