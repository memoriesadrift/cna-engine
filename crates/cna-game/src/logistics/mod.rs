//! The Logistics Game (SPI 48–54), with the `logistics_game` module on:
//! supply points of four kinds held by units, trucks and dumps, in place
//! of §32's supply units. Every point is held, spent, lost or captured;
//! the ledger keeps count. Nothing here runs with the module off.

mod ammo;
mod dumps;
mod fuel;
mod holding;
mod pipeline;
mod ports;
#[cfg(test)]
mod ports_tests;
mod railway;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod scenario_tests;
mod setup;
mod shipping;
#[cfg(test)]
mod shipping_tests;
mod stores;
#[cfg(test)]
mod tests;
mod trucks;
#[cfg(test)]
mod trucks_by_sea_tests;
mod wants;
mod water;
mod wrecks;

pub(crate) use ammo::Action;
pub(crate) use fuel::FuelDraw;
pub(crate) use holding::holding_test;
pub use ports::{Allowance, Closure, Consignment, Sea, Shipment};
pub(crate) use ports::{port_at, proportional, weight};
pub use railway::RAIL_TONS;
pub(crate) use setup::{pool_dumps, refusals, share_of};
pub use shipping::{Ship, ShipAt};
pub use stores::Rations;
pub use water::{Water, Well};
pub use wrecks::TruckWreck;

use crate::data::Data;
use crate::event::Event;
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A kind of supply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Supply {
    Fuel,
    Ammo,
    Stores,
    Water,
}

pub const SUPPLIES: [Supply; 4] = [Supply::Fuel, Supply::Ammo, Supply::Stores, Supply::Water];

/// Supply points of each kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stock {
    #[serde(default)]
    pub fuel: u32,
    #[serde(default)]
    pub ammo: u32,
    #[serde(default)]
    pub stores: u32,
    #[serde(default)]
    pub water: u32,
}

impl Stock {
    pub fn get(&self, s: Supply) -> u32 {
        match s {
            Supply::Fuel => self.fuel,
            Supply::Ammo => self.ammo,
            Supply::Stores => self.stores,
            Supply::Water => self.water,
        }
    }

    pub fn get_mut(&mut self, s: Supply) -> &mut u32 {
        match s {
            Supply::Fuel => &mut self.fuel,
            Supply::Ammo => &mut self.ammo,
            Supply::Stores => &mut self.stores,
            Supply::Water => &mut self.water,
        }
    }

    pub fn add(&mut self, other: Stock) {
        for s in SUPPLIES {
            *self.get_mut(s) = self.get(s).saturating_add(other.get(s));
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Stock::default()
    }
}

/// Truck points by class (53.0: a point is ten trucks).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruckPoints {
    #[serde(default)]
    pub light: u32,
    #[serde(default)]
    pub medium: u32,
    #[serde(default)]
    pub heavy: u32,
}

impl TruckPoints {
    pub fn total(&self) -> u32 {
        self.light
            .saturating_add(self.medium)
            .saturating_add(self.heavy)
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Light, medium or heavy, by the Replacement Pool's name (20.66).
    pub fn class_mut(&mut self, class: &str) -> &mut u32 {
        match class {
            "light" => &mut self.light,
            "medium" => &mut self.medium,
            _ => &mut self.heavy,
        }
    }

    pub fn class(mut self, class: &str) -> u32 {
        *self.class_mut(class)
    }

    pub fn add(&mut self, o: TruckPoints) {
        self.light = self.light.saturating_add(o.light);
        self.medium = self.medium.saturating_add(o.medium);
        self.heavy = self.heavy.saturating_add(o.heavy);
    }
}

/// Trucks with a unit (first line, 53.11) or in a convoy counter, and
/// what they carry. Their own tanks are in the holder's `held` fuel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lot {
    pub trucks: TruckPoints,
    #[serde(default)]
    pub cargo: Stock,
}

/// What a unit or convoy holds itself: fuel in its tanks (49.14) and the
/// one fire of ammunition a TOE point carries (50.0).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holding {
    #[serde(default)]
    pub fuel: u32,
    #[serde(default)]
    pub ammo: u32,
}

/// One side's count of points that entered or left its books.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    /// Placed at set-up, arrived, or drawn from an unlimited base.
    #[serde(default)]
    pub received: Stock,
    /// Consumed.
    #[serde(default)]
    pub spent: Stock,
    /// Destroyed with a unit or truck, or lost past a holder's capacity.
    #[serde(default)]
    pub lost: Stock,
    /// Taken from the other side.
    #[serde(default)]
    pub captured: Stock,
    /// Taken by the other side.
    #[serde(default)]
    pub surrendered: Stock,
}

/// The CP a mover has spent in the movement segment under way (R-041).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentCp {
    pub clock: crate::clock::Clock,
    pub cycle: u8,
    pub cp: Cp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logistics {
    /// Units whose first-line trucks are carrying them (8.92).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub riding: std::collections::BTreeSet<PieceId>,
    /// Those of them with no fuel to be had (49.4).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub dry_riders: std::collections::BTreeSet<PieceId>,
    /// What those that got in this OpStage had spent by then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub boarded: BTreeMap<PieceId, Cp>,
    /// CP spent aboard this OpStage that a unit whose trucks failed no
    /// longer counts on foot (21.45), but would in trucks again (53.25).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub forgiven: BTreeMap<PieceId, Cp>,
    /// Laid pipeline hexes an enemy has stood on (52.25).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub pipeline_destroyed: std::collections::BTreeSet<cna_data::map::HexId>,
    /// Units' and convoys' own fuel and ammunition.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub held: BTreeMap<PieceId, Holding>,
    /// First-line trucks by unit, and convoys' trucks by counter.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lots: BTreeMap<PieceId, Lot>,
    /// What stands in each supply dump (54.1x).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dumps: BTreeMap<PieceId, Stock>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moved: BTreeMap<PieceId, SegmentCp>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ledger: BTreeMap<Side, Ledger>,
    /// The CP used in carrying what reached each dump this OpStage
    /// (53.25).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub freight: BTreeMap<PieceId, Cp>,
    /// Dumps captured this OpStage (54.17).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub taken: BTreeSet<PieceId>,
    /// The Player-Turn of the last attempt to blow each dump (54.14).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blown: BTreeMap<PieceId, (u8, u8, Option<crate::clock::Half>)>,
    /// Broken-down and abandoned trucks by hex (21.4x, 53.3x).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wrecks: BTreeMap<HexId, Vec<TruckWreck>>,
    /// Light trucks' extra breakdown points off the road, in halves
    /// (54.2 note).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub light_halves: BTreeMap<PieceId, u32>,
    /// The breakdown column each piece's heavier and light trucks last
    /// checked in this OpStage (21.26).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checked: BTreeMap<PieceId, (u8, u8)>,
    /// Hexes each side has rolled for trucks this phase (22.23).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub repair_rolled: BTreeSet<(Side, HexId)>,
    /// Water drunk, thirst, and the wells (52.x).
    #[serde(default, skip_serializing_if = "water_is_empty")]
    pub water: Water,
    /// Stores, hunger and pasta (51.x, 52.6).
    #[serde(default, skip_serializing_if = "rations_is_empty")]
    pub rations: Rations,
    /// Convoys, ports and ships (55.x, 56.x).
    #[serde(default, skip_serializing_if = "Sea::is_empty")]
    pub sea: Sea,
}

fn rations_is_empty(r: &Rations) -> bool {
    *r == Rations::default()
}

fn water_is_empty(w: &Water) -> bool {
    *w == Water::default()
}

impl Logistics {
    pub fn is_empty(&self) -> bool {
        *self == Logistics::default()
    }

    /// What lasts one OpStage is forgotten.
    pub(crate) fn new_stage(&mut self) {
        self.boarded.clear();
        self.forgiven.clear();
        self.freight.clear();
        self.taken.clear();
        self.blown.clear();
        self.moved.clear();
        self.light_halves.clear();
        self.checked.clear();
        self.repair_rolled.clear();
        self.sea.new_stage();
    }
}

/// Where a draw of supply came from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// The unlimited Commonwealth base (57.0, R-190).
    Base,
    /// A supply dump in the hex.
    Dump(PieceId),
    /// The first-line trucks of a unit in the hex.
    Trucks(PieceId),
    /// The drawer's own tanks or pouches.
    Own,
}

/// Takes the other side's supplies and trucks out of a view (3.61).
pub(crate) fn redact(
    view: &mut serde_json::Value,
    enemy_piece: &dyn Fn(&str) -> bool,
    enemies: &[String],
) {
    let Some(l) = view.get_mut("logistics").and_then(|l| l.as_object_mut()) else {
        return;
    };
    for key in [
        "held",
        "lots",
        "dumps",
        "moved",
        "freight",
        "blown",
        "light_halves",
        "checked",
        "boarded",
        "forgiven",
    ] {
        if let Some(m) = l.get_mut(key).and_then(|m| m.as_object_mut()) {
            m.retain(|id, _| !enemy_piece(id));
        }
    }
    for key in ["riding", "dry_riders"] {
        if let Some(a) = l.get_mut(key).and_then(|a| a.as_array_mut()) {
            a.retain(|id| id.as_str().is_some_and(|id| !enemy_piece(id)));
        }
    }
    if let Some(w) = l.get_mut("water") {
        water::redact(w, enemy_piece, enemies);
    }
    if let Some(r) = l.get_mut("rations") {
        stores::redact(r, enemy_piece);
    }
    // Markers show where trucks stand, not what they are or carry.
    if let Some(w) = l.get_mut("wrecks").and_then(|w| w.as_object_mut()) {
        for here in w.values_mut().filter_map(|v| v.as_array_mut()) {
            for one in here.iter_mut().filter_map(|v| v.as_object_mut()) {
                let theirs = one
                    .get("side")
                    .and_then(|s| s.as_str())
                    .is_some_and(|s| enemies.iter().any(|e| e == s));
                if theirs {
                    one.retain(|k, _| k == "side" || k == "abandoned");
                    one.insert("trucks".into(), serde_json::json!({}));
                }
            }
        }
    }
    // A convoy's CPA would tell what trucks it is made of.
    for (id, p) in view
        .get_mut("pieces")
        .and_then(|p| p.as_object_mut())
        .into_iter()
        .flatten()
    {
        if p["kind"] == "convoy" && enemy_piece(id) {
            p["cpa"] = serde_json::Value::Null;
        }
    }
    let Some(l) = view.get_mut("logistics").and_then(|l| l.as_object_mut()) else {
        return;
    };
    if let Some(sea) = l.get_mut("sea") {
        ports::redact(sea, enemies);
    }
    if let Some(a) = l.get_mut("taken").and_then(|a| a.as_array_mut()) {
        a.retain(|id| !id.as_str().is_some_and(enemy_piece));
    }
    if let Some(m) = l.get_mut("ledger").and_then(|m| m.as_object_mut()) {
        m.retain(|side, _| !enemies.contains(side));
    }
    if let Some(a) = l.get_mut("repair_rolled").and_then(|a| a.as_array_mut()) {
        a.retain(|x| {
            !x.get(0)
                .and_then(|s| s.as_str())
                .is_some_and(|s| enemies.iter().any(|e| e == s))
        });
    }
}

impl GameState {
    /// Whether `piece` holds supply of its own.
    pub(crate) fn holds_supply(piece: &Piece) -> bool {
        matches!(piece.kind, PieceKind::Combat | PieceKind::Hq)
    }

    /// Whether `piece` has tanks to fill: a unit, or a convoy's trucks.
    pub(crate) fn has_tanks(piece: &Piece) -> bool {
        Self::holds_supply(piece) || piece.kind == PieceKind::Convoy
    }

    /// Whether `hex` is one of the Commonwealth's unlimited sources
    /// (57.0, R-190: every hex of Cairo and Alexandria).
    pub(crate) fn is_base(&self, data: &Data, side: Side, at: &Location) -> bool {
        let Location::Hex(hex) = at else { return false };
        side == Side::Cw
            && ["cairo", "alexandria-east", "alexandria-west"]
                .iter()
                .any(|p| data.map.place(p).is_some_and(|p| p.hexes.contains(hex)))
    }

    /// The dumps of `side` standing at `at`, by id.
    pub(crate) fn dumps_at(&self, side: Side, at: &Location) -> Vec<PieceId> {
        if let Location::Hex(hex) = at
            && let Some(here) = self.indexed_at(hex)
        {
            return here
                .into_iter()
                .filter(|p| p.side == side && self.logistics.dumps.contains_key(&p.id))
                .map(|p| p.id.clone())
                .collect();
        }
        self.logistics
            .dumps
            .keys()
            .filter(|id| {
                self.pieces
                    .get(*id)
                    .is_some_and(|p| p.side == side && p.location == *at)
            })
            .cloned()
            .collect()
    }

    /// The units of `side` at `at` whose first-line trucks carry `what`,
    /// by id. A convoy's load is not usable until off-loaded (49.16,
    /// 50.15).
    pub(crate) fn carriers_at(&self, side: Side, at: &Location, what: Supply) -> Vec<PieceId> {
        if let Location::Hex(hex) = at
            && let Some(here) = self.indexed_at(hex)
        {
            return here
                .into_iter()
                .filter(|p| {
                    p.side == side
                        && Self::holds_supply(p)
                        && self
                            .logistics
                            .lots
                            .get(&p.id)
                            .is_some_and(|l| l.cargo.get(what) > 0)
                })
                .map(|p| p.id.clone())
                .collect();
        }
        self.logistics
            .lots
            .iter()
            .filter(|(id, lot)| {
                lot.cargo.get(what) > 0
                    && self.pieces.get(*id).is_some_and(|p| {
                        p.side == side && p.location == *at && Self::holds_supply(p)
                    })
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(crate) fn ledger_mut(&mut self, side: Side) -> &mut Ledger {
        self.logistics.ledger.entry(side).or_default()
    }

    /// Takes `n` points of `what` from `source`, the drawer being `by`.
    /// The base is bottomless: what is drawn from it is received.
    pub(crate) fn take(&mut self, by: &PieceId, source: &Source, what: Supply, n: u32) {
        let side = self.pieces[by].side;
        match source {
            Source::Base => {
                let all = self.ledger_mut(side).received.get_mut(what);
                *all = all.saturating_add(n);
            }
            Source::Dump(d) => {
                *self
                    .logistics
                    .dumps
                    .get_mut(d)
                    .expect("a dump")
                    .get_mut(what) -= n
            }
            Source::Trucks(u) => {
                *self
                    .logistics
                    .lots
                    .get_mut(u)
                    .expect("a lot")
                    .cargo
                    .get_mut(what) -= n
            }
            Source::Own => {
                let h = self.logistics.held.get_mut(by).expect("a holding");
                match what {
                    Supply::Fuel => h.fuel -= n,
                    Supply::Ammo => h.ammo -= n,
                    Supply::Stores | Supply::Water => unreachable!("not held by units"),
                }
            }
        }
    }

    /// What `source` has of `what` for `by`.
    pub(crate) fn has(&self, by: &PieceId, source: &Source, what: Supply) -> u32 {
        match source {
            Source::Base => u32::MAX,
            Source::Dump(d) => self.logistics.dumps.get(d).map_or(0, |s| s.get(what)),
            Source::Trucks(u) => self.logistics.lots.get(u).map_or(0, |l| l.cargo.get(what)),
            Source::Own => self.logistics.held.get(by).map_or(0, |h| match what {
                Supply::Fuel => h.fuel,
                Supply::Ammo => h.ammo,
                Supply::Stores | Supply::Water => 0,
            }),
        }
    }

    /// The sources in `by`'s hex, in the default order of drawing: the
    /// base, the hex's dumps, first-line trucks (its own first), then
    /// what it carries itself, so that it keeps what goes with it.
    pub(crate) fn sources(&self, data: &Data, by: &PieceId, what: Supply) -> Vec<Source> {
        let p = &self.pieces[by];
        let at = p.location.clone();
        let mut out = Vec::new();
        if self.is_base(data, p.side, &at)
            || what == Supply::Water && self.unlimited_water(data, p.side, &at)
            || what == Supply::Stores && self.at_oasis(data, &at)
        {
            out.push(Source::Base);
        }
        out.extend(self.dumps_at(p.side, &at).into_iter().map(Source::Dump));
        let mut carriers = self.carriers_at(p.side, &at, what);
        // A convoy burns what it carries (49.18), and no one else may
        // until it is off-loaded (49.16).
        if p.kind == PieceKind::Convoy
            && self
                .logistics
                .lots
                .get(by)
                .is_some_and(|l| l.cargo.get(what) > 0)
        {
            carriers.push(by.clone());
        }
        carriers.sort_by_key(|c| (c != by, c.clone()));
        out.extend(carriers.into_iter().map(Source::Trucks));
        out.push(Source::Own);
        out
    }

    /// The truck points with a unit or in a convoy.
    pub fn truck_points(&self, id: &PieceId) -> TruckPoints {
        self.logistics
            .lots
            .get(id)
            .map(|l| l.trucks)
            .unwrap_or_default()
    }

    /// After each order: a unit that left the game takes what it held
    /// with it, a unit that lost TOE loses what the lost points carried,
    /// and a unit new to the game brings full tanks and one fire
    /// (R-194). Every change is entered in the ledger.
    pub(crate) fn settle_logistics(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.logistics_game {
            return;
        }
        self.cut_pipelines(data);
        self.settle_riders(data, events);
        let ids: Vec<PieceId> = self
            .logistics
            .held
            .keys()
            .chain(self.logistics.lots.keys())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for id in ids {
            let gone = self
                .pieces
                .get(&id)
                .is_none_or(|p| p.location == Location::Eliminated);
            let side = match self.pieces.get(&id).or_else(|| self.withdrawn.get(&id)) {
                Some(p) => p.side,
                None => continue,
            };
            let mut lost = Stock::default();
            if gone {
                if let Some(h) = self.logistics.held.remove(&id) {
                    lost.fuel += h.fuel;
                    lost.ammo += h.ammo;
                }
                if let Some(l) = self.logistics.lots.remove(&id) {
                    lost.add(l.cargo);
                }
                self.logistics.moved.remove(&id);
            } else {
                let (fuel, ammo) = self.capacity_of(data, &id);
                if let Some(h) = self.logistics.held.get_mut(&id) {
                    lost.fuel += h.fuel.saturating_sub(fuel);
                    lost.ammo += h.ammo.saturating_sub(ammo);
                    h.fuel = h.fuel.min(fuel);
                    h.ammo = h.ammo.min(ammo);
                }
            }
            if !lost.is_empty() {
                self.ledger_mut(side).lost.add(lost);
                events.push(Event::SupplyLost {
                    piece: id,
                    stock: lost,
                });
            }
        }
        let new: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| {
                Self::has_tanks(p)
                    && p.location != Location::Eliminated
                    && !self.logistics.held.contains_key(&p.id)
            })
            .map(|p| p.id.clone())
            .collect();
        for id in new {
            self.fill(data, &id);
        }
        self.note_ports(data);
        self.cancel_captured_lanes(data, events);
        self.settle_water(data);
        self.settle_pasta(data);
    }

    /// Whether an armoured or reconnaissance unit has no fuel in its
    /// tanks or its hex (49.4).
    pub(crate) fn stalled(&self, data: &Data, id: &PieceId) -> bool {
        if !self.modules.logistics_game {
            return false;
        }
        let p = &self.pieces[id];
        let recce = p
            .nation
            .zip(p.id_code.as_deref())
            .and_then(|(n, code)| data.chars.row(n, code))
            .is_some_and(|r| r.unit_type.contains("Recce"));
        self.vehicle_rate(data, p) > 0
            && (recce || self.parts(data, p).iter().any(|x| x.armoured()))
            // Its own tanks are one of the sources.
            && self.has(id, &Source::Own, Supply::Fuel) == 0
            && self
                .sources(data, id, Supply::Fuel)
                .iter()
                .all(|s| self.has(id, s, Supply::Fuel) == 0)
    }

    /// Refuses the phasing player's assignments by a stalled tank (49.4).
    pub(crate) fn check_fuelled_attackers(
        &self,
        data: &Data,
        ids: impl Iterator<Item = PieceId>,
    ) -> Result<(), crate::event::Illegal> {
        for id in ids {
            if self.without_water(data, &id) {
                return Err(crate::event::Illegal::new(
                    "52.5",
                    format!("{id} has no water: it may not assault, only defend"),
                ));
            }
            if self.stalled(data, &id) || self.logistics.dry_riders.contains(&id) {
                return Err(crate::event::Illegal::new(
                    "49.4",
                    format!("{id} has no fuel: it may not assault, only defend"),
                ));
            }
        }
        Ok(())
    }

    /// Whether a moving stack has no ammunition of its own with it
    /// (50.12).
    pub(crate) fn dry_stack(&self, data: &Data, pieces: &[PieceId]) -> bool {
        self.modules.logistics_game
            && pieces.iter().any(|id| {
                let p = &self.pieces[id];
                Self::holds_supply(p) && self.pouch_capacity(data, p) > 0
            })
            && pieces.iter().all(|id| {
                self.logistics.held.get(id).is_none_or(|h| h.ammo == 0)
                    && self
                        .logistics
                        .lots
                        .get(id)
                        .is_none_or(|l| l.cargo.ammo == 0)
            })
    }

    /// Whether a friendly unit with ammunition, or a dump holding some,
    /// is in `hex` for a dry stack to join (50.12).
    pub(crate) fn ammunition_awaits(
        &self,
        data: &Data,
        side: Side,
        hex: &cna_data::map::HexId,
        movers: &[PieceId],
    ) -> bool {
        let at = Location::Hex(hex.clone());
        self.dumps_at(side, &at)
            .iter()
            .any(|d| self.logistics.dumps[d].ammo > 0)
            || self.pieces.values().any(|p| {
                p.side == side
                    && p.location == at
                    && !movers.contains(&p.id)
                    && Self::holds_supply(p)
                    && self.pouch_capacity(data, p) > 0
                    && !self.without_ammunition(data, &p.id)
            })
    }

    /// An enemy combat unit takes a dump (49.19): a dummy is shown up and
    /// removed (54.12); of a real one's ammunition a third, rounded up, is
    /// usable (50.16), and of its stores half, rounded up (51.16, R-051).
    pub(crate) fn capture_dump(
        &mut self,
        id: &PieceId,
        captor: Side,
        hex: &cna_data::map::HexId,
        events: &mut Vec<Event>,
    ) {
        let loser = self.pieces[id].side;
        let mut lost = Stock::default();
        if self.pieces[id].kind == PieceKind::Convoy {
            // The trucks go over to the captor, with what of their load it
            // can use (10.29, 32.56, 50.16, 51.16).
            let load = self
                .logistics
                .lots
                .get(id)
                .map_or_else(Stock::default, |l| l.cargo);
            let kept = wrecks::enemy_share(load);
            lost.ammo = load.ammo - kept.ammo;
            lost.stores = load.stores - kept.stores;
            let fuel = self.logistics.held.get(id).map_or(0, |h| h.fuel);
            let mut taken = kept;
            taken.fuel += fuel;
            self.ledger_mut(loser).surrendered.add(taken);
            self.ledger_mut(loser).lost.add(lost);
            self.ledger_mut(captor).captured.add(taken);
            if let Some(l) = self.logistics.lots.get_mut(id) {
                l.cargo = kept;
            }
            self.logistics.moved.remove(id);
            let p = self.pieces.get_mut(id).expect("listed");
            p.side = captor;
        } else if self.pieces[id].kind == PieceKind::DummyDump {
            self.pieces.get_mut(id).expect("listed").location = Location::Eliminated;
            self.logistics.dumps.remove(id);
        } else {
            let held = self.logistics.dumps.get(id).copied().unwrap_or_default();
            let kept = Stock {
                fuel: held.fuel,
                ammo: held.ammo.div_ceil(3),
                stores: held.stores.div_ceil(2),
                water: held.water,
            };
            lost.ammo = held.ammo - kept.ammo;
            lost.stores = held.stores - kept.stores;
            self.logistics.taken.insert(id.clone());
            self.ledger_mut(loser).surrendered.add(kept);
            self.ledger_mut(loser).lost.add(lost);
            self.ledger_mut(captor).captured.add(kept);
            self.logistics.dumps.insert(id.clone(), kept);
            self.pieces.get_mut(id).expect("listed").side = captor;
        }
        events.push(Event::Captured {
            piece: id.clone(),
            hex: hex.clone(),
        });
        if self.logistics.dumps.contains_key(id) {
            events.push(Event::DumpCaptured {
                piece: id.clone(),
                hex: hex.clone(),
                lost,
            });
        }
    }

    /// Gives a unit full tanks and one fire of ammunition, free (R-194).
    pub(crate) fn fill(&mut self, data: &Data, id: &PieceId) {
        let (fuel, ammo) = self.capacity_of(data, id);
        let side = self.pieces[id].side;
        let old = self
            .logistics
            .held
            .insert(id.clone(), Holding { fuel, ammo });
        let old = old.unwrap_or_default();
        let ledger = self.ledger_mut(side);
        ledger.received.fuel += fuel.saturating_sub(old.fuel);
        ledger.received.ammo += ammo.saturating_sub(old.ammo);
    }

    /// The most fuel and ammunition a unit or convoy holds itself.
    pub fn capacity_of(&self, data: &Data, id: &PieceId) -> (u32, u32) {
        let p = &self.pieces[id];
        let trucks = self.truck_points(id);
        let rows = data.logistics.trucks;
        let truck_tanks = trucks.light * rows.light.fuel_capacity
            + trucks.medium * rows.medium.fuel_capacity
            + trucks.heavy * rows.heavy.fuel_capacity;
        (
            self.vehicle_tanks(data, p) + truck_tanks,
            self.pouch_capacity(data, p),
        )
    }

    /// What must hold of the supplies after any order: nothing over a
    /// holder's capacity, and every point received or captured still
    /// held, spent, lost or surrendered.
    pub fn check_logistics(&self, data: &Data) -> Result<(), String> {
        if !self.modules.logistics_game {
            return match self.logistics.is_empty() {
                true => Ok(()),
                false => Err("supplies held without the Logistics Game".into()),
            };
        }
        for (id, h) in &self.logistics.held {
            let Some(p) = self.pieces.get(id) else {
                return Err(format!("{id} holds supply but is no piece"));
            };
            let (fuel, ammo) = self.capacity_of(data, &p.id);
            if h.fuel > fuel || h.ammo > ammo {
                return Err(format!(
                    "{id} holds {h:?}, over its {fuel} fuel, {ammo} ammo"
                ));
            }
        }
        for side in [Side::Axis, Side::Cw] {
            let l = self
                .logistics
                .ledger
                .get(&side)
                .copied()
                .unwrap_or_default();
            let held = self.supply_held(side);
            for s in SUPPLIES {
                let into = u64::from(l.received.get(s)) + u64::from(l.captured.get(s));
                let out = u64::from(held.get(s))
                    + u64::from(l.spent.get(s))
                    + u64::from(l.lost.get(s))
                    + u64::from(l.surrendered.get(s));
                if into != out {
                    return Err(format!("{side}: {into} {s:?} came in, {out} accounted for"));
                }
            }
        }
        Ok(())
    }

    /// Everything each side holds now.
    pub fn supply_held(&self, side: Side) -> Stock {
        let mine = |id: &PieceId| self.pieces.get(id).is_some_and(|p| p.side == side);
        let mut out = Stock::default();
        // 42.35: flown in and not yet distributed.
        for (_, _, stock) in self
            .air
            .iter()
            .flat_map(|a| &a.freight_down)
            .filter(|(s, ..)| *s == side)
        {
            out.add(*stock);
        }
        for (id, h) in &self.logistics.held {
            if mine(id) {
                out.fuel += h.fuel;
                out.ammo += h.ammo;
            }
        }
        for (id, l) in &self.logistics.lots {
            if mine(id) {
                out.add(l.cargo);
            }
        }
        for (id, s) in &self.logistics.dumps {
            if mine(id) {
                out.add(*s);
            }
        }
        out.add(self.wrecked_supply(side));
        if side == Side::Axis {
            for (what, n) in self.logistics.sea.ships.values().filter_map(|s| s.cargo) {
                *out.get_mut(what) += n;
            }
        }
        out
    }
}
