//! What a hex is short of: questions a player, or the computer opponent,
//! asks of its own supply before moving it.

use super::{SUPPLIES, Stock, Supply};
use crate::data::Data;
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::map::{HexId, Settlement};
use cna_data::scenario::Side;

/// Stages of water and turns of stores worth keeping at hand.
const WATER_STAGES: u32 = 3;
const STORE_TURNS: u32 = 2;

impl GameState {
    /// What `side`'s units in `hex` would still have brought to them:
    /// three stages' water and two turns' stores, full tanks and a fire,
    /// less what the hex's dumps and their own trucks and tanks hold.
    pub fn supply_wants(&self, data: &Data, side: Side, hex: &HexId) -> Stock {
        let (want, mut have) = self.wanted_and_carried(data, side, hex);
        for d in self.dumps_at(side, &Location::Hex(hex.clone())) {
            have.add(self.logistics.dumps[&d]);
        }
        less(want, have)
    }

    /// What `side`'s dumps in `hex` hold beyond what its units there are
    /// still short of: free to be carried elsewhere.
    pub fn supply_surplus(&self, data: &Data, side: Side, hex: &HexId) -> Stock {
        let (want, carried) = self.wanted_and_carried(data, side, hex);
        let mut dumped = Stock::default();
        for d in self.dumps_at(side, &Location::Hex(hex.clone())) {
            dumped.add(self.logistics.dumps[&d]);
        }
        less(dumped, less(want, carried))
    }

    /// What the units in `hex` ought to have, and what they carry.
    fn wanted_and_carried(&self, data: &Data, side: Side, hex: &HexId) -> (Stock, Stock) {
        let at = Location::Hex(hex.clone());
        let mut want = Stock::default();
        let mut have = Stock::default();
        let mut units = false;
        for p in self.pieces.values() {
            if p.side != side || p.location != at || !Self::holds_supply(p) {
                continue;
            }
            units = true;
            let water = self.foot_water(data, p) + self.wheel_water(data, p);
            want.water += water * WATER_STAGES;
            want.stores += self.rations_of(data, p).0 * STORE_TURNS;
            let (fuel, ammo) = self.capacity_of(data, &p.id);
            want.fuel += fuel;
            want.ammo += ammo;
            if let Some(h) = self.logistics.held.get(&p.id) {
                have.fuel += h.fuel;
                have.ammo += h.ammo;
            }
            if let Some(l) = self.logistics.lots.get(&p.id) {
                have.add(l.cargo);
            }
        }
        if !units {
            return (Stock::default(), Stock::default());
        }
        if self.unlimited_water(data, side, &at) {
            want.water = 0;
        }
        if self.at_oasis(data, &at) || self.is_base(data, side, &at) {
            want.stores = 0;
        }
        if self.is_base(data, side, &at) {
            want = Stock::default();
        }
        (want, have)
    }

    /// How much more of `what` the trucks of `id` could take aboard, up
    /// to `most`.
    pub fn cargo_room(&self, data: &Data, id: &PieceId, what: Supply, most: u32) -> u32 {
        let load = self
            .logistics
            .lots
            .get(id)
            .map_or_else(Stock::default, |l| l.cargo);
        let (mut lo, mut hi) = (0u32, most);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            let mut with = load;
            *with.get_mut(what) = with.get(what).saturating_add(mid);
            if self.cargo_fits(data, id, with) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        lo
    }

    /// Whether `id` could draw water from the well where it stands.
    pub fn may_draw_here(&self, data: &Data, id: &PieceId) -> bool {
        let Some(p) = self.pieces.get(id) else {
            return false;
        };
        let Some(hex) = p.hex() else { return false };
        (Self::holds_supply(p) || p.kind == PieceKind::Convoy)
            && matches!(
                data.map.hex(hex).and_then(|h| h.settlement),
                Some(Settlement::Village | Settlement::Bir)
            )
            && !self.unlimited_water(data, p.side, &p.location)
            && self
                .logistics
                .water
                .wells
                .get(hex)
                .is_none_or(|w| w.drawn != Some(p.side) && !w.known.contains(&p.side))
    }
}

/// `a` less `b`, kind by kind, none below nothing.
fn less(a: Stock, b: Stock) -> Stock {
    let mut out = Stock::default();
    for s in SUPPLIES {
        *out.get_mut(s) = a.get(s).saturating_sub(b.get(s));
    }
    out
}
