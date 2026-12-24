//! The Air Game joined to the Logistics Game (both modules on): §47's
//! abstractions are off and their counterparts are here. Aircraft are
//! fuelled, armed and refitted from what stands in their facility's hex
//! (36.17, 38.24); ground crews eat (35.14); the Axis's tonnage convoys
//! are what the strategic air war finds and bombs (41.6, 41.67, 56.16);
//! and bombed dumps and trucks are real ones (41.32, 41.35).

use super::{AirEvent, Condition, Site};
use crate::data::Data;
use crate::event::Event;
use crate::logistics::{SUPPLIES, Source, Stock, Supply, TruckPoints};
use crate::piece::{Location, PieceId, PieceKind};
use crate::setup::{Setup, supply_piece};
use crate::state::GameState;
use cna_data::air::{AircraftClass, FacilityType};
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Supplies or trucks a scenario gives "at air facilities" (59.52), not
/// yet placed: that is done as its owner confirms its air set-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacilityStores {
    pub side: Side,
    /// The scenario's placement wording: per facility or a total.
    pub rule: String,
    #[serde(default)]
    pub stock: Stock,
    #[serde(default, skip_serializing_if = "TruckPoints::is_empty")]
    pub trucks: TruckPoints,
}

/// Convoys formed at most from one block of air facility trucks.
const TRUCK_COUNTERS: usize = 4;

/// The share of `n` points that `percent` takes, rounding up (41.67).
fn share_up(n: u32, percent: u32) -> u32 {
    let lost = (u64::from(n) * u64::from(percent.min(100))).div_ceil(100);
    lost as u32
}

impl GameState {
    /// Whether the Air Game is being played with the Logistics Game.
    pub fn air_joint(&self) -> bool {
        self.modules.air_game && self.modules.logistics_game
    }

    /// Whether `side` at `at` never runs short: off the map (36.5) and,
    /// for the Commonwealth, in Cairo and Alexandria (57.0).
    pub(crate) fn air_unlimited(&self, data: &Data, side: Side, at: &Site) -> bool {
        match at {
            Site::Away(_) => true,
            Site::Hex(h) => self.is_base(data, side, &Location::Hex(h.clone())),
        }
    }

    /// The holders in `at` a ground crew may draw `what` from: the hex's
    /// dumps (36.17) and the first-line trucks of its units.
    fn air_holders(&self, side: Side, at: &HexId, what: Supply) -> Vec<Source> {
        let at = Location::Hex(at.clone());
        let mut out: Vec<Source> = self
            .dumps_at(side, &at)
            .into_iter()
            .map(Source::Dump)
            .collect();
        out.extend(
            self.carriers_at(side, &at, what)
                .into_iter()
                .map(Source::Trucks),
        );
        out
    }

    /// The points of `what` an air facility or ground crew at `at` can
    /// draw on; `u32::MAX` where there is no end of it.
    pub fn air_stock(&self, data: &Data, side: Side, at: &Site, what: Supply) -> u32 {
        if self.air_unlimited(data, side, at) {
            return u32::MAX;
        }
        let hex = at.hex().expect("off the map is unlimited");
        if what == Supply::Water && self.unlimited_water(data, side, &Location::Hex(hex.clone())) {
            return u32::MAX;
        }
        self.air_holders(side, hex, what)
            .iter()
            .map(|s| match s {
                Source::Dump(d) => self.logistics.dumps.get(d).map_or(0, |x| x.get(what)),
                Source::Trucks(u) => self.logistics.lots.get(u).map_or(0, |l| l.cargo.get(what)),
                Source::Base | Source::Own => 0,
            })
            .fold(0, u32::saturating_add)
    }

    /// Spends `n` points of `what` at `at`, which [`Self::air_stock`] has
    /// said are there.
    pub(crate) fn air_spend(&mut self, data: &Data, side: Side, at: &Site, what: Supply, n: u32) {
        if n == 0 {
            return;
        }
        let unlimited = self.air_unlimited(data, side, at)
            || at.hex().is_some_and(|h| {
                what == Supply::Water && self.unlimited_water(data, side, &Location::Hex(h.clone()))
            });
        if unlimited {
            // Drawn from a bottomless source: it comes into the books and
            // goes out of them at once.
            let ledger = self.ledger_mut(side);
            *ledger.received.get_mut(what) += n;
            *ledger.spent.get_mut(what) += n;
            return;
        }
        let hex = at.hex().expect("on the map").clone();
        let mut left = n;
        for source in self.air_holders(side, &hex, what) {
            let held = match &source {
                Source::Dump(d) => self.logistics.dumps.get_mut(d).map(|x| x.get_mut(what)),
                Source::Trucks(u) => self
                    .logistics
                    .lots
                    .get_mut(u)
                    .map(|l| l.cargo.get_mut(what)),
                Source::Base | Source::Own => None,
            };
            let Some(held) = held else { continue };
            let take = left.min(*held);
            *held -= take;
            left -= take;
            if left == 0 {
                break;
            }
        }
        debug_assert_eq!(left, 0, "spent more than {hex} holds");
        *self.ledger_mut(side).spent.get_mut(what) += n - left;
    }

    /// Spends `stock` at `at` and tells its side.
    pub(crate) fn air_consume(
        &mut self,
        data: &Data,
        side: Side,
        facility: &str,
        at: &Site,
        stock: Stock,
        events: &mut Vec<Event>,
    ) {
        if stock.is_empty() {
            return;
        }
        for s in SUPPLIES {
            self.air_spend(data, side, at, s, stock.get(s));
        }
        events.push(Event::Air(AirEvent::Drawn {
            side,
            facility: facility.to_owned(),
            stock,
        }));
    }

    /// Keeps the scenario's air facility supplies and trucks for the
    /// set-up's confirmation (59.52, 35.15).
    pub(crate) fn air_keep_stores(&mut self, setup: &Setup) {
        if self.air_joint() {
            self.air_mut().stores_due = setup.air_stores.clone();
        }
    }

    /// 59.52: puts `side`'s air facility supplies into dumps at its
    /// facilities, and forms its air facility trucks into convoys there.
    /// The owner's choice, made for them: a total is shared in proportion
    /// to the ground crews at each field, a figure given per facility
    /// goes to each.
    pub(crate) fn air_place_stores(&mut self, data: &Data, side: Side) {
        if !self.air_joint() {
            return;
        }
        let air = self.air_ref();
        let (due, rest): (Vec<_>, Vec<_>) =
            air.stores_due.iter().cloned().partition(|s| s.side == side);
        // On-map facilities, with the ground crews standing at each.
        let fields: Vec<(HexId, FacilityType, u32)> = air
            .facilities
            .iter()
            .filter(|(_, f)| f.side == side && f.level > 0)
            .filter_map(|(id, f)| {
                let crews = air
                    .sgsus
                    .values()
                    .filter(|g| g.side == side && g.facility == *id)
                    .count() as u32;
                Some((f.at.hex()?.clone(), f.kind, crews))
            })
            .collect();
        self.air_mut().stores_due = rest;
        for block in due {
            let rule = block.rule.to_lowercase();
            let mut open = fields.clone();
            if rule.contains("not the tobruk") {
                let tobruk = data.map.place("tobruk").map(|p| p.hex.clone());
                open.retain(|(h, ..)| Some(h) != tobruk.as_ref());
            }
            let airfield = |k: &FacilityType| *k == FacilityType::Airfield;
            if rule.starts_with("each") {
                let fields = rule.contains("airfield");
                for (hex, ..) in open.iter().filter(|(_, k, _)| airfield(k) == fields) {
                    self.air_dump(side, hex, block.stock);
                }
                continue;
            }
            // Where the crews are; else every airfield, else anything.
            let mut takers: Vec<(HexId, u32)> = open
                .iter()
                .filter(|(.., n)| *n > 0)
                .map(|(h, _, n)| (h.clone(), *n))
                .collect();
            if takers.is_empty() {
                takers = open
                    .iter()
                    .filter(|(_, k, _)| airfield(k))
                    .map(|(h, ..)| (h.clone(), 1))
                    .collect();
            }
            if takers.is_empty() {
                takers = open.iter().map(|(h, ..)| (h.clone(), 1)).collect();
            }
            if takers.is_empty() {
                continue;
            }
            if !block.trucks.is_empty() {
                takers.sort_by_key(|(h, n)| (std::cmp::Reverse(*n), h.clone()));
                takers.truncate(TRUCK_COUNTERS);
            }
            let sizes: Vec<u32> = takers.iter().map(|(_, n)| *n).collect();
            let split = |n: u32| crate::logistics::proportional(&sizes, n);
            let fuel = split(block.stock.fuel);
            let ammo = split(block.stock.ammo);
            let stores = split(block.stock.stores);
            let water = split(block.stock.water);
            let light = split(block.trucks.light);
            let medium = split(block.trucks.medium);
            let heavy = split(block.trucks.heavy);
            for (i, (hex, _)) in takers.iter().enumerate() {
                let stock = Stock {
                    fuel: fuel[i],
                    ammo: ammo[i],
                    stores: stores[i],
                    water: water[i],
                };
                if !stock.is_empty() {
                    self.air_dump(side, hex, stock);
                }
                let trucks = TruckPoints {
                    light: light[i],
                    medium: medium[i],
                    heavy: heavy[i],
                };
                if !trucks.is_empty() {
                    self.air_convoy(data, side, hex, trucks);
                }
            }
        }
    }

    /// Adds `stock` to the side's dump at `hex`, laid out if need be.
    fn air_dump(&mut self, side: Side, hex: &HexId, stock: Stock) {
        if stock.is_empty() {
            return;
        }
        let at = Location::Hex(hex.clone());
        let id = self
            .dumps_at(side, &at)
            .into_iter()
            .find(|id| self.pieces[id].kind == PieceKind::Dump)
            .unwrap_or_else(|| self.new_dump(side, at));
        self.logistics.dumps.entry(id).or_default().add(stock);
        self.ledger_mut(side).received.add(stock);
    }

    /// A convoy of air facility trucks at `hex`, loaded free (59.45).
    fn air_convoy(&mut self, data: &Data, side: Side, hex: &HexId, trucks: TruckPoints) {
        let id = self.next_supply_id(side);
        let at = Location::Hex(hex.clone());
        self.pieces.insert(
            id.clone(),
            supply_piece(side, PieceKind::Convoy, id.clone(), at, None),
        );
        self.logistics.lots.entry(id.clone()).or_default().trucks = trucks;
        self.mark_convoy_cpa(data, &id);
        self.load_start(data, &id);
        self.fill(data, &id);
    }

    /// Where a ground crew stands.
    fn air_crew_site(&self, id: &str) -> Option<Site> {
        let air = self.air_ref();
        let g = air.sgsus.get(id)?;
        match &g.at {
            Some(h) => Some(Site::Hex(h.clone())),
            None => air.facilities.get(&g.facility).map(|f| f.at.clone()),
        }
    }

    /// 35.14: each ground crew eats a Store Point a Game-Turn, and a Fuel
    /// and a Water Point each OpStage. One left short of any of them
    /// repairs no plane until it has been supplied.
    pub(crate) fn air_upkeep(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.air_joint() {
            return;
        }
        if self.clock.stage == 1 {
            let all: BTreeSet<String> = self.air_ref().sgsus.keys().cloned().collect();
            self.air_mut().stores_owed = all;
        }
        let crews: Vec<(String, Side)> = self
            .air_ref()
            .sgsus
            .iter()
            .map(|(id, g)| (id.clone(), g.side))
            .collect();
        let mut short = BTreeSet::new();
        for (id, side) in crews {
            let Some(at) = self.air_crew_site(&id) else {
                continue;
            };
            // Off the map nothing is wanting (36.5); Malta keeps none
            // (44.14).
            if matches!(at, Site::Away(_)) {
                self.air_mut().stores_owed.remove(&id);
                continue;
            }
            let mut wants = vec![Supply::Fuel, Supply::Water];
            if self.air_ref().stores_owed.contains(&id) {
                wants.push(Supply::Stores);
            }
            let mut drawn = Stock::default();
            let mut all = true;
            for what in wants {
                if self.air_stock(data, side, &at, what) == 0 {
                    all = false;
                    continue;
                }
                *drawn.get_mut(what) = 1;
                if what == Supply::Stores {
                    self.air_mut().stores_owed.remove(&id);
                }
            }
            self.air_consume(data, side, &id, &at, drawn, events);
            if !all {
                short.insert(id.clone());
                events.push(Event::Air(AirEvent::Unsupplied { side, sgsu: id }));
            }
        }
        self.air_mut().unsupplied = short;
    }

    // --- Convoys (41.6, 56.x) ---

    /// What each of `side`'s manned air facilities on the map is short
    /// of for a Game-Turn: its crews' rations and water (35.14), a fill
    /// of fuel and an arming for its planes (38.2, 38.4) and two refit
    /// attempts a squadron (38.36). A guide for whoever carries supplies.
    pub fn air_wants(&self, data: &Data, side: Side) -> BTreeMap<HexId, Stock> {
        let mut out: BTreeMap<HexId, Stock> = BTreeMap::new();
        if !self.air_joint() {
            return out;
        }
        let air = self.air_ref();
        for (id, facility) in air.facilities.iter().filter(|(_, f)| f.side == side) {
            let crews = air.sgsus.values().filter(|g| g.facility == *id).count() as u32;
            if crews == 0 || self.air_unlimited(data, side, &facility.at) {
                continue;
            }
            let mut want = Stock {
                fuel: 3 * crews,
                ammo: 0,
                stores: crews,
                water: 3 * crews,
            };
            let mut squadrons = BTreeSet::new();
            for plane in air.aircraft.values().filter(|a| a.facility == *id) {
                let t = &data.air.types[&plane.type_id];
                want.fuel += t.fuel;
                if t.class == AircraftClass::Bomber {
                    want.ammo += 1;
                }
                squadrons.insert(&plane.squadron);
            }
            want.ammo += squadrons.len() as u32;
            want.stores += 2 * squadrons.len() as u32;
            for what in [Supply::Fuel, Supply::Ammo, Supply::Stores, Supply::Water] {
                let held = self.air_stock(data, side, &facility.at, what);
                *want.get_mut(what) = want.get(what).saturating_sub(held);
            }
            if let Some(hex) = facility.at.hex()
                && want != Stock::default()
            {
                out.entry(hex.clone()).or_default().add(want);
            }
        }
        out
    }

    /// The lanes with cargo at sea this Game-Turn. Game-Turn 1's convoy,
    /// planned before play, has run the gauntlet already (R-097).
    pub fn air_lanes_at_sea(&self) -> BTreeSet<u8> {
        let turn = self.clock.game_turn;
        if self.modules.pre_play_convoys && turn == 1 {
            return BTreeSet::new();
        }
        self.logistics
            .sea
            .afloat
            .iter()
            .filter(|c| c.turn == turn)
            .filter(|c| !c.shipment.cargo.is_empty() || !c.shipment.trucks.is_empty())
            .map(|c| c.shipment.lane)
            .collect()
    }

    /// The tons this Game-Turn's convoy in `lane` carries.
    pub fn air_convoy_tons(&self, data: &Data, lane: u8) -> u32 {
        if !self.air_lanes_at_sea().contains(&lane) {
            return 0;
        }
        let turn = self.clock.game_turn;
        let weight: u64 = self
            .logistics
            .sea
            .afloat
            .iter()
            .filter(|c| c.turn == turn && c.shipment.lane == lane)
            .map(|c| {
                crate::logistics::weight(data, c.shipment.cargo)
                    + Self::truck_weight(data, c.shipment.trucks)
            })
            .sum();
        weight.div_ceil(24) as u32
    }

    /// 41.67: `percent` of every kind of cargo in `lane`'s convoy goes
    /// down, fractions up, truck points as one kind.
    pub(crate) fn air_sink_convoy(&mut self, lane: u8, percent: u32) -> (Stock, TruckPoints) {
        let turn = self.clock.game_turn;
        let mine =
            |c: &&mut crate::logistics::Consignment| c.turn == turn && c.shipment.lane == lane;
        let mut carried = Stock::default();
        let mut trucks = TruckPoints::default();
        for c in self.logistics.sea.afloat.iter_mut().filter(mine) {
            carried.add(c.shipment.cargo);
            trucks.add(c.shipment.trucks);
        }
        let mut lost = Stock::default();
        for s in SUPPLIES {
            *lost.get_mut(s) = share_up(carried.get(s), percent);
        }
        let classes = [trucks.light, trucks.medium, trucks.heavy];
        let gone = crate::logistics::proportional(&classes, share_up(trucks.total(), percent));
        let trucks_lost = TruckPoints {
            light: gone[0],
            medium: gone[1],
            heavy: gone[2],
        };
        let (mut owed, mut sinking) = (lost, trucks_lost);
        for c in self.logistics.sea.afloat.iter_mut().filter(mine) {
            for s in SUPPLIES {
                let n = owed.get(s).min(c.shipment.cargo.get(s));
                *c.shipment.cargo.get_mut(s) -= n;
                *owed.get_mut(s) -= n;
            }
            for class in ["light", "medium", "heavy"] {
                let n = sinking.class(class).min(c.shipment.trucks.class(class));
                *c.shipment.trucks.class_mut(class) -= n;
                *sinking.class_mut(class) -= n;
            }
        }
        self.logistics
            .sea
            .afloat
            .retain(|c| !c.shipment.cargo.is_empty() || !c.shipment.trucks.is_empty());
        (lost, trucks_lost)
    }

    // --- Dumps and trucks under attack ---

    /// 41.35: `percent` of each kind of supply in each of `side`'s dumps
    /// at `hex`, fractions up; a dummy is shown up and removed (R-171).
    /// For every ten per cent, a truck point of the unattached trucks
    /// there.
    pub(crate) fn air_bomb_dumps(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        percent: u32,
        events: &mut Vec<Event>,
    ) {
        if percent == 0 {
            return;
        }
        let at = Location::Hex(hex.clone());
        let dummies: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| p.side == side && p.kind == PieceKind::DummyDump && p.location == at)
            .map(|p| p.id.clone())
            .collect();
        for id in dummies {
            self.pieces.get_mut(&id).expect("listed").location = Location::Eliminated;
            events.push(Event::SupplyUnitSpent { piece: id });
        }
        for id in self.dumps_at(side, &at) {
            let mut lost = Stock::default();
            if let Some(held) = self.logistics.dumps.get_mut(&id) {
                for s in SUPPLIES {
                    let n = share_up(held.get(s), percent);
                    *held.get_mut(s) -= n;
                    *lost.get_mut(s) = n;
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
        self.air_destroy_trucks(data, side, hex, percent / 10, false, events);
    }

    /// 41.32, 40.6: `points` Truck Points destroyed at `hex`: those of
    /// convoys, and with `attached` (dive bombers) units' first-line
    /// trucks too. Losses are shared by class and holder, and each lot
    /// loses the same share of its load. None is hit from the air in a
    /// major city still fortified.
    pub(crate) fn air_destroy_trucks(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        points: u32,
        attached: bool,
        events: &mut Vec<Event>,
    ) {
        let city = data
            .map
            .hex(hex)
            .is_some_and(|h| h.terrain == Terrain::MajorCity);
        if points == 0 || (city && self.fortification_level(data, hex) > 0) {
            return;
        }
        let at = Location::Hex(hex.clone());
        let holders: Vec<PieceId> = self
            .logistics
            .lots
            .iter()
            .filter(|(id, lot)| {
                !lot.trucks.is_empty()
                    && self.pieces.get(*id).is_some_and(|p| {
                        p.side == side
                            && p.location == at
                            && (attached || p.kind == PieceKind::Convoy)
                    })
            })
            .map(|(id, _)| id.clone())
            .collect();
        let sizes: Vec<u32> = holders
            .iter()
            .flat_map(|id| {
                let t = self.truck_points(id);
                [t.light, t.medium, t.heavy]
            })
            .collect();
        let of: u32 = sizes.iter().sum();
        let take = crate::logistics::proportional(&sizes, points.min(of));
        for (i, id) in holders.iter().enumerate() {
            let before = self.truck_points(id).total();
            let t = &take[i * 3..i * 3 + 3];
            let gone = t.iter().sum::<u32>();
            if gone == 0 {
                continue;
            }
            let lot = self.logistics.lots.get_mut(id).expect("listed");
            lot.trucks.light -= t[0];
            lot.trucks.medium -= t[1];
            lot.trucks.heavy -= t[2];
            let mut cargo = Stock::default();
            for s in SUPPLIES {
                let n = (u64::from(lot.cargo.get(s)) * u64::from(gone)).div_ceil(before.into());
                *cargo.get_mut(s) = n as u32;
                *lot.cargo.get_mut(s) -= n as u32;
            }
            if !cargo.is_empty() {
                self.ledger_mut(side).lost.add(cargo);
                events.push(Event::SupplyLost {
                    piece: id.clone(),
                    stock: cargo,
                });
            }
            events.push(Event::Air(AirEvent::TrucksDestroyed {
                side,
                piece: id.clone(),
                points: gone,
            }));
            if self.pieces[id].kind == PieceKind::Convoy {
                if self.truck_points(id).is_empty() {
                    self.pieces.get_mut(id).expect("listed").location = Location::Eliminated;
                } else {
                    self.mark_convoy_cpa(data, id);
                }
            }
        }
    }

    /// The planes of `ids` that are fighters and carry bombs: they load
    /// as they take off, a point each (38.44), a bomber having loaded as
    /// it was armed.
    pub(crate) fn air_loads_at_take_off(&self, data: &Data, ids: &[u32]) -> u32 {
        ids.iter()
            .filter(|id| {
                let t = self.air_type(data, **id);
                t.class == AircraftClass::Fighter && t.bomb > 0
            })
            .count() as u32
    }

    /// What `from` holds, for a refusal to say why planes are not ready.
    pub(super) fn air_shortage(&self, data: &Data, side: Side, from: &str) -> String {
        let at = &self.air_ref().facilities[from].at;
        if self.air_unlimited(data, side, at) {
            return String::new();
        }
        let of = |s| self.air_stock(data, side, at, s);
        format!(
            " ({from} holds {} Fuel, {} Ammunition and {} Store Points, 38.24, 38.42)",
            of(Supply::Fuel),
            of(Supply::Ammo),
            of(Supply::Stores)
        )
    }

    /// 38.44: the bombs fighters load at take-off must be there for every
    /// mission of the commitment together.
    pub(super) fn air_check_loads(
        &self,
        data: &Data,
        side: Side,
        flights: &[super::mission::Flight],
    ) -> Result<(), crate::event::Illegal> {
        let mut wanted: BTreeMap<&str, u32> = BTreeMap::new();
        for f in flights {
            if matches!(
                f.mission,
                super::Mission::Bomb { .. } | super::Mission::ConvoyBomb { .. }
            ) {
                *wanted.entry(&f.from).or_default() += self.air_loads_at_take_off(data, &f.planes);
            }
        }
        for (from, n) in wanted {
            let at = &self.air_ref().facilities[from].at;
            let held = self.air_stock(data, side, at, Supply::Ammo);
            if held < n {
                return Err(crate::event::Illegal::new(
                    "38.44",
                    format!("{from} has {held} Ammunition Points: these bomb loads take {n}"),
                ));
            }
        }
        Ok(())
    }

    /// Whether `squadron` has a ground crew able to repair at `facility`
    /// (35.14); Malta and Crete's bombers need none.
    pub(crate) fn air_can_repair(&self, facility: &str) -> bool {
        let air = self.air_ref();
        matches!(air.facilities[facility].at, Site::Away(_))
            || air
                .sgsus
                .iter()
                .any(|(id, g)| g.facility == facility && !air.unsupplied.contains(id))
    }

    /// Planes on the ground that would fly again, for tests.
    pub fn air_active(&self, side: Side) -> u32 {
        self.air.as_ref().map_or(0, |air| {
            air.aircraft
                .values()
                .filter(|a| {
                    a.condition == Condition::Active && air.squadrons[&a.squadron].side == side
                })
                .count() as u32
        })
    }

    /// Each side's facility stocks, for its own view.
    pub(crate) fn air_stock_view(
        &self,
        data: &Data,
        side: Side,
    ) -> BTreeMap<String, serde_json::Value> {
        let air = self.air_ref();
        air.facilities
            .iter()
            .filter(|(_, f)| f.side == side)
            .map(|(id, f)| {
                let value = if self.air_unlimited(data, side, &f.at) {
                    serde_json::Value::Null
                } else {
                    let of = |s| match self.air_stock(data, side, &f.at, s) {
                        u32::MAX => serde_json::Value::Null,
                        n => n.into(),
                    };
                    serde_json::json!({
                        "fuel": of(Supply::Fuel), "ammo": of(Supply::Ammo),
                        "stores": of(Supply::Stores), "water": of(Supply::Water),
                    })
                };
                (id.clone(), value)
            })
            .collect()
    }
}

impl GameState {
    /// What `side`'s dumps and first-line trucks in `hex` hold of `what`,
    /// for construction (24.12).
    pub(crate) fn air_holders_held(&self, side: Side, hex: &HexId, what: Supply) -> u32 {
        self.air_holders(side, hex, what)
            .iter()
            .map(|s| match s {
                Source::Dump(d) => self.logistics.dumps.get(d).map_or(0, |x| x.get(what)),
                Source::Trucks(u) => self.logistics.lots.get(u).map_or(0, |l| l.cargo.get(what)),
                Source::Base | Source::Own => 0,
            })
            .fold(0, u32::saturating_add)
    }

    /// Spends `n` of them, which [`Self::air_holders_held`] has said are
    /// there.
    pub(crate) fn spend_hex_supply(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        what: Supply,
        n: u32,
    ) {
        let _ = data;
        let mut left = n;
        for source in self.air_holders(side, hex, what) {
            let held = match &source {
                Source::Dump(d) => self.logistics.dumps.get_mut(d).map(|x| x.get_mut(what)),
                Source::Trucks(u) => self
                    .logistics
                    .lots
                    .get_mut(u)
                    .map(|l| l.cargo.get_mut(what)),
                Source::Base | Source::Own => None,
            };
            let Some(held) = held else { continue };
            let take = left.min(*held);
            *held -= take;
            left -= take;
        }
        debug_assert_eq!(left, 0, "spent more than {hex} holds");
        *self.ledger_mut(side).spent.get_mut(what) += n - left;
    }
}
