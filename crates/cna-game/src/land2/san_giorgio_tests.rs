//! 30.39: the *San Giorgio* fires at Commonwealth ships.

use crate::combat::bombard::Facility;
use crate::data::Data;
use crate::event::Event;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::{GameState, Modules};
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;

#[test]
fn the_san_giorgio_fires_at_a_ship_in_an_adjacent_sea_hex_30_39() {
    let data = Data::load("grazianis-offensive").unwrap();
    let mut s = GameState::with_modules(&data, 3, Modules::ALL).unwrap();
    crate::state::test_support::auto_place(&data, &mut s);
    let wreck = s
        .pieces
        .values()
        .find(|p| p.kind == PieceKind::Blockship)
        .expect("the wreck is placed")
        .clone();
    let tobruk = wreck.hex().unwrap().clone();
    let sea: HexId = data
        .map
        .neighbours(&tobruk)
        .into_iter()
        .find(|h| data.map.hex(h).is_some_and(|x| x.terrain == Terrain::Sea))
        .expect("Tobruk is on the sea");
    // An Axis unit must share its hex (R-151).
    let guard = s
        .pieces
        .values()
        .find(|p| p.side == Side::Axis && p.kind == PieceKind::Combat && p.hex().is_some())
        .unwrap()
        .id
        .clone();
    s.put(&guard, Location::Hex(tobruk));
    let ship = PieceId::from("ship:cw:valiant".to_string());
    s.pieces.insert(
        ship.clone(),
        crate::setup::supply_piece(
            Side::Cw,
            PieceKind::Ship,
            ship.clone(),
            Location::Hex(sea),
            None,
        ),
    );
    s.fleet.insert(ship.clone(), Default::default());
    assert!(s.blockship_may_fire(&data));
    let facility = Facility::Ship(ship.clone());
    s.check_facility(&data, Side::Axis, &wreck, &facility)
        .unwrap();
    for seed in 0..40 {
        let mut t = s.clone();
        t.rng = crate::rng::GameRng::new(seed);
        let fires = vec![crate::order::Fire {
            piece: wreck.id.clone(),
            points: 2,
            target: ship.clone(),
        }];
        let mut events = Vec::new();
        t.resolve_bombardment(&data, Side::Axis, &fires, &mut events);
        let Some(Event::ShipShelled { points, .. }) = events
            .iter()
            .find(|e| matches!(e, Event::ShipShelled { .. }))
        else {
            panic!("no fire");
        };
        // The gun rating as bombardment points, not halved.
        assert_eq!(*points, 2);
    }
    s.modules.land_rules_2 = false;
    assert!(
        s.check_facility(&data, Side::Axis, &wreck, &facility)
            .is_err()
    );
}
