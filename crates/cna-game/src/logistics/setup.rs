//! Set-up under the Logistics Game: the scenario's own dumps and trucks
//! (59.4, 59.5), less what is for air facilities (59.61), and what units
//! and trucks hold as play begins (R-194, 59.45).

use super::{Stock, Supply, TruckPoints};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::PieceId;
use crate::setup::Setup;
use crate::state::{GameState, Modules, Pending};
use anyhow::{Result, bail};
use cna_data::scenario::Side;

/// The scenarios whose Logistics Game set-up and rules are built:
/// every one cna ships but Operation Brevity, a training scenario with
/// its own sequence of play and no logistics set-up.
const BUILT: [&str; 9] = [
    "grazianis-offensive",
    "italian-campaign",
    "rommels-arrival",
    "desert-fox-campaign",
    "short-campaign-game",
    "operation-crusader",
    "the-last-chance",
    "the-long-retreat",
    "campaign-game",
];

/// Refuses a game that would play half of one supply system and half of
/// another (48.0), or a scenario or module not yet built for this one.
pub(crate) fn refusals(slug: &str, modules: Modules) -> Result<()> {
    if !modules.logistics_game {
        return Ok(());
    }
    if modules.abstract_supply {
        bail!(
            "the Logistics Game replaces abstract supply (48.0): logistics_game and abstract_supply cannot both be on"
        );
    }
    let unbuilt = [
        ("unattached_motorisation", modules.unattached_motorisation),
        ("returning_transport", modules.returning_transport),
    ];
    if let Some((name, _)) = unbuilt.iter().find(|(_, on)| *on) {
        bail!("the {name} module is not built for the Logistics Game: turn it off");
    }
    if !BUILT.contains(&slug) {
        bail!(
            "the Logistics Game cannot be played in {slug}: it has its own sequence of play and no logistics set-up"
        );
    }
    Ok(())
}

/// How many dumps a supply block is, where cna prints a pool and no
/// count: The Last Chance's pools (63.35: ten Commonwealth dumps, up to
/// five of them at the front, so five and five; 63.45: seven Axis dumps,
/// four on sheet D, so that none need hold more than a third of its
/// pool, and three on A to C). The owner's choice, made for them.
pub(crate) fn pool_dumps(scenario: &str, side: Side, ammo: u32, fuel: u32) -> Option<u32> {
    if !matches!(scenario, "the-last-chance" | "the-long-retreat")
        && !matches!(
            scenario,
            "scenario:the-last-chance" | "scenario:the-long-retreat"
        )
    {
        return None;
    }
    match (side, ammo, fuel) {
        (Side::Cw, 2500, 2000) | (Side::Cw, 1000, 3000) => Some(5),
        (Side::Axis, 2700, 4000) => Some(4),
        (Side::Axis, 500, 500) => Some(3),
        _ => None,
    }
}

/// The `i`th of `count` equal shares of `n`, the odd points going first.
pub(crate) fn share_of(n: u32, count: u32, i: u32) -> u32 {
    n / count + u32::from(i < n % count)
}

impl GameState {
    /// Stocks the dumps, gives each deployment's first-line trucks to its
    /// units (59.42) and fills every unit (R-194).
    pub(crate) fn set_up_logistics(&mut self, data: &Data, setup: &Setup) {
        for (id, stock) in &setup.dumps {
            if let Some(p) = self.pieces.get(id) {
                let side = p.side;
                self.logistics.dumps.insert(id.clone(), *stock);
                self.ledger_mut(side).received.add(*stock);
            }
        }
        self.set_up_ports(data);
        self.set_up_ships(data);
        for (ids, trucks) in &setup.trucks {
            self.share_trucks(ids, *trucks);
        }
        for (id, trucks) in &setup.convoys {
            self.logistics.lots.entry(id.clone()).or_default().trucks = *trucks;
            self.mark_convoy_cpa(data, id);
        }
        let lots: Vec<PieceId> = self.logistics.lots.keys().cloned().collect();
        for id in lots {
            let cargo = self.starting_load(data, &id);
            self.load_free(&id, cargo);
        }
        let units: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| Self::has_tanks(p))
            .map(|p| p.id.clone())
            .collect();
        for id in units {
            self.fill(data, &id);
        }
    }

    /// Gives a new lot its default starting load, free (59.45).
    pub(crate) fn load_start(&mut self, data: &Data, id: &PieceId) {
        let cargo = self.starting_load(data, id);
        self.load_free(id, cargo);
    }

    /// 59.45: trucks may start loaded, free, with anything. Unless the
    /// owner loads otherwise, a unit's carry water for three stages and a
    /// turn's stores, and the rest of their room is halved between
    /// ammunition and fuel; a convoy's is quartered among the four.
    fn starting_load(&self, data: &Data, id: &PieceId) -> Stock {
        let p = &self.pieces[id];
        let mut load = Stock::default();
        let mut free = 1.0;
        for (what, want) in [
            (
                Supply::Water,
                (self.foot_water(data, p) + self.wheel_water(data, p)) * 3,
            ),
            (Supply::Stores, p.toe * 4),
        ] {
            let cap = self.cargo_capacity(data, id, what);
            let n = if Self::holds_supply(p) {
                want.min(cap / 3)
            } else {
                cap / 4
            };
            *load.get_mut(what) = n;
            if cap > 0 {
                free -= f64::from(n) / f64::from(cap);
            }
        }
        for what in [Supply::Ammo, Supply::Fuel] {
            let cap = self.cargo_capacity(data, id, what);
            *load.get_mut(what) = (f64::from(cap) * free / 2.0).floor() as u32;
        }
        load
    }

    /// Deals a deployment's truck points one at a time round its units,
    /// those with TOE points first choice (59.42 leaves the division to
    /// the owner; phase C can move them afterwards).
    pub(crate) fn share_trucks(&mut self, ids: &[PieceId], trucks: TruckPoints) {
        let mut takers: Vec<PieceId> = ids
            .iter()
            .filter(|id| {
                self.pieces
                    .get(*id)
                    .is_some_and(|p| Self::holds_supply(p) && p.toe > 0)
            })
            .cloned()
            .collect();
        if takers.is_empty() {
            takers = ids
                .iter()
                .filter(|id| self.pieces.get(*id).is_some_and(Self::holds_supply))
                .cloned()
                .collect();
        }
        if takers.is_empty() {
            return;
        }
        let one = |light, medium, heavy| TruckPoints {
            light,
            medium,
            heavy,
        };
        let points = std::iter::repeat_n(one(0, 0, 1), trucks.heavy as usize)
            .chain(std::iter::repeat_n(one(0, 1, 0), trucks.medium as usize))
            .chain(std::iter::repeat_n(one(1, 0, 0), trucks.light as usize));
        for (i, point) in points.enumerate() {
            let id = takers[i % takers.len()].clone();
            self.logistics.lots.entry(id).or_default().trucks.add(point);
        }
    }

    /// The most of `what` a lot's trucks could carry if they carried
    /// nothing else (54.2).
    pub fn cargo_capacity(&self, data: &Data, id: &PieceId, what: Supply) -> u32 {
        let t = self.truck_points(id);
        let rows = data.logistics.trucks;
        let of = |c: cna_data::logistics::Cargo| match what {
            Supply::Fuel => c.fuel,
            Supply::Ammo => c.ammo,
            Supply::Stores => c.stores,
            Supply::Water => c.water,
        };
        t.light * of(rows.light.cargo)
            + t.medium * of(rows.medium.cargo)
            + t.heavy * of(rows.heavy.cargo)
    }

    /// Whether the lot's trucks can carry `cargo`: the shares of each
    /// kind's capacity taken up sum to no more than the whole.
    pub(crate) fn cargo_fits(&self, data: &Data, id: &PieceId, cargo: Stock) -> bool {
        let caps: Vec<(u128, u128)> = super::SUPPLIES
            .iter()
            .map(|s| {
                (
                    u128::from(cargo.get(*s)),
                    u128::from(self.cargo_capacity(data, id, *s)),
                )
            })
            .filter(|(n, _)| *n > 0)
            .collect();
        if caps.iter().any(|(_, c)| *c == 0) {
            return false;
        }
        let whole: u128 = caps.iter().map(|(_, c)| c).product();
        caps.iter().map(|(n, c)| n * (whole / c)).sum::<u128>() <= whole
    }

    /// Replaces a lot's load with supplies that cost no dump anything
    /// (59.45), the books kept.
    fn load_free(&mut self, id: &PieceId, cargo: Stock) {
        let side = self.pieces[id].side;
        let lot = self.logistics.lots.get_mut(id).expect("a lot");
        let old = std::mem::replace(&mut lot.cargo, cargo);
        let ledger = self.ledger_mut(side);
        for s in super::SUPPLIES {
            let received = ledger.received.get_mut(s);
            *received = *received + cargo.get(s) - old.get(s);
        }
    }

    /// `Order::LoadTrucks`: at set-up, a lot's starting load is its
    /// owner's to choose (59.45).
    pub(crate) fn load_trucks(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        cargo: Stock,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.logistics_game {
            return Err(Illegal::new(
                "59.45",
                "there are no trucks to load without the Logistics Game",
            ));
        }
        if !matches!(self.pending, Some(Pending::SetUp { .. })) {
            return Err(Illegal::new(
                "59.45",
                "trucks are loaded free only at set-up",
            ));
        }
        if !self.logistics.lots.contains_key(piece)
            || self.pieces.get(piece).map(|p| p.side) != Some(player)
        {
            return Err(Illegal::new(
                "59.45",
                format!("{piece} has no trucks of {player}'s"),
            ));
        }
        if !self.cargo_fits(data, piece, cargo) {
            return Err(Illegal::new(
                "54.2",
                format!("{piece}'s trucks cannot carry that much at once"),
            ));
        }
        self.load_free(piece, cargo);
        Ok(vec![Event::TrucksLoaded {
            piece: piece.clone(),
            cargo,
        }])
    }
}
