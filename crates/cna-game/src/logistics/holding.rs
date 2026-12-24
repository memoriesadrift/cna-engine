//! What a unit must have by it to hold a place for victory points, under
//! the Logistics Game (62.8, 63.92, 64.73): counted from what it holds
//! itself, what its trucks carry and what lies in the dumps and convoys
//! of its hex. Each unit is judged alone, as though nobody else drew on
//! the same dump.

use super::{Stock, Supply};
use crate::data::Data;
use crate::piece::{PieceId, PieceKind};
use crate::state::GameState;

/// One scenario's end-of-game supply test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HoldingTest {
    /// Game-Turns of stores.
    pub stores_turns: u32,
    /// Game-Turns of water.
    pub water_turns: u32,
    /// Times every weapon can be fired.
    pub fires: u32,
    /// Capability Points of movement fuelled.
    pub cp: u32,
    /// Every combat unit in the place must pass, not one.
    pub all: bool,
}

/// The test of the scenario `slug`: a month's stores and water and a
/// week's ammunition in Crusader (62.8); a Game-Turn's stores, two fires
/// and 20 CP for every unit there in The Long Retreat (63.92); else the
/// campaign's, a week's stores and water, three fires and 20 CP (64.73).
pub(crate) fn holding_test(slug: &str) -> HoldingTest {
    let test = |stores_turns, water_turns, fires, cp, all| HoldingTest {
        stores_turns,
        water_turns,
        fires,
        cp,
        all,
    };
    match slug {
        "operation-crusader" => test(4, 4, 3, 0, false),
        "the-long-retreat" => test(1, 0, 2, 20, true),
        _ => test(1, 1, 3, 20, false),
    }
}

/// OpStages in a Game-Turn.
const STAGES: u32 = 3;

impl GameState {
    /// What `id` has by it: its own, its trucks' and its hex's.
    fn by_it(&self, id: &PieceId) -> Stock {
        let p = &self.pieces[id];
        let mut have = Stock::default();
        if let Some(h) = self.logistics.held.get(id) {
            have.fuel += h.fuel;
            have.ammo += h.ammo;
        }
        if let Some(l) = self.logistics.lots.get(id) {
            have.add(l.cargo);
        }
        for d in self.dumps_at(p.side, &p.location) {
            have.add(self.logistics.dumps[&d]);
        }
        for q in self.pieces.values() {
            if q.side == p.side
                && q.location == p.location
                && q.kind == PieceKind::Convoy
                && let Some(l) = self.logistics.lots.get(&q.id)
            {
                have.add(l.cargo);
            }
        }
        have
    }

    /// Whether the unit `id` has at least one TOE point and by it what
    /// `test` asks for.
    pub(crate) fn passes_holding(&self, data: &Data, id: &PieceId, test: HoldingTest) -> bool {
        let Some(p) = self.pieces.get(id).filter(|p| p.toe >= 1) else {
            return false;
        };
        let have = self.by_it(id);
        let base = self.is_base(data, p.side, &p.location);
        let stores = self.rations_of(data, p).0 * test.stores_turns;
        let water = (self.foot_water(data, p) + self.wheel_water(data, p))
            * STAGES
            * test.water_turns;
        let (_, fire) = self.capacity_of(data, id);
        let fuel = self.fuel_per_block(data, p) * test.cp.div_ceil(5);
        base || (have.get(Supply::Ammo) >= fire * test.fires
            && have.get(Supply::Fuel) >= fuel
            && (have.get(Supply::Stores) >= stores || self.at_oasis(data, &p.location))
            && (have.get(Supply::Water) >= water
                || self.unlimited_water(data, p.side, &p.location)))
    }
}
