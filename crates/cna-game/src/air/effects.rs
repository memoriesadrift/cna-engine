//! What bombing, strafing and reconnaissance do on the ground (41.3–41.5,
//! 40.5–40.8, 42.2, 47.5), and what the ground does to aircraft: pins
//! (41.9) and facilities occupied or threatened (36.15, 37.3x).

use super::mission::Flight;
use super::{AirEvent, BombTarget, Condition, Mission, Site, StrafeTarget, flight};
use crate::clock::Half;
use crate::combat::strength::Class;
use crate::data::Data;
use crate::event::Event;
use crate::piece::{Location, PieceId};
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use std::collections::{BTreeMap, BTreeSet};

/// What a pin by bombing forbids a unit now (41.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinLevel {
    /// Half its CPA, no voluntary entry into or exit from an enemy ZOC,
    /// no voluntary combat (41.91).
    Held,
    /// No voluntary movement or combat: Player B's units while Player A
    /// moves (41.92).
    Frozen,
}

/// One target's attackers, pooled: one roll a target (41.12).
struct Raid {
    side: Side,
    mission: Mission,
    planes: Vec<u32>,
}

impl GameState {
    /// What bombing forbids `id` now, if anything.
    pub fn air_pin(&self, id: &PieceId) -> Option<PinLevel> {
        // 42.34: a unit flown this stage may defend but moves no further.
        if self.air.as_ref()?.flown_in.contains(id) {
            return Some(PinLevel::Frozen);
        }
        if !self.air.as_ref()?.pinned.contains(id) {
            return None;
        }
        let side = self.pieces.get(id)?.side;
        let a = self.player_a == Some(side);
        match self.clock.half {
            Some(Half::B) => (!a).then_some(PinLevel::Held),
            _ => Some(if a { PinLevel::Held } else { PinLevel::Frozen }),
        }
    }

    /// Whether `side` still owes set-up works it must place (59.12).
    pub(super) fn works_required(&self, data: &Data, side: Side) -> bool {
        data.scenario.works().is_ok_and(|works| {
            self.works_to_place
                .iter()
                .any(|q| q.side == side && q.required_open(&works))
        })
    }

    pub(super) fn air_reconnaissance(
        &mut self,
        data: &Data,
        flights: &[Flight],
        events: &mut Vec<Event>,
    ) {
        let mut over: BTreeMap<(Side, HexId), u32> = BTreeMap::new();
        for f in flights {
            if let Mission::Recon { hex } = &f.mission {
                *over.entry((f.side, hex.clone())).or_default() += f.planes.len() as u32;
            }
        }
        for ((side, hex), planes) in over {
            let die = self.rng.d6();
            let mut budget = data.air.recon.reveal(u32::from(die), planes);
            // 42.24: tanks first, dummy formations among them, then
            // infantry, then guns. The owner's licence to lie by two is
            // not taken up: the true strength is given.
            let mut units: Vec<(u8, u32, String, u32)> = self
                .air_battalions(side.other(), &hex)
                .into_iter()
                .map(|(id, size)| {
                    let p = &self.pieces[&id];
                    let (rank, kind) = match self.class_of(data, p) {
                        Class::Armour => (0, "armour"),
                        Class::Infantry => (1, "infantry"),
                        Class::Gun => (2, "artillery"),
                    };
                    let kind = p
                        .nation
                        .zip(p.id_code.as_deref())
                        .and_then(|(n, c)| data.chars.row(n, c))
                        .map_or_else(|| kind.to_owned(), |r| r.unit_type.clone());
                    (rank, size, kind, p.toe)
                })
                .collect();
            if self.dummy_tank_hexes(side.other()).contains(&hex) {
                units.push((0, 1, "armour".to_owned(), 3));
            }
            units.sort();
            let mut found = Vec::new();
            for (_, size, kind, toe) in units {
                if let Some(left) = &mut budget {
                    if *left < size {
                        break;
                    }
                    *left -= size;
                }
                found.push((kind, toe));
            }
            events.push(Event::Air(AirEvent::Reconnoitred { side, hex, found }));
        }
    }

    pub(super) fn air_attacks(
        &mut self,
        data: &Data,
        flights: &[Flight],
        airborne: &BTreeSet<u32>,
        events: &mut Vec<Event>,
    ) {
        let mut raids: Vec<Raid> = Vec::new();
        for f in flights {
            if !matches!(f.mission, Mission::Bomb { .. } | Mission::Strafe { .. }) {
                continue;
            }
            match raids
                .iter_mut()
                .find(|r| r.side == f.side && same_target(&r.mission, &f.mission))
            {
                Some(r) => r.planes.extend(&f.planes),
                None => raids.push(Raid {
                    side: f.side,
                    mission: f.mission.clone(),
                    planes: f.planes.clone(),
                }),
            }
        }
        for raid in raids {
            match &raid.mission {
                Mission::Bomb { target } => {
                    self.air_bomb(data, &raid, target, flights, airborne, events)
                }
                Mission::Strafe { target } => {
                    self.air_strafe(data, &raid, target, airborne, events)
                }
                _ => {}
            }
        }
    }

    fn air_bomb(
        &mut self,
        data: &Data,
        raid: &Raid,
        target: &BombTarget,
        flights: &[Flight],
        airborne: &BTreeSet<u32>,
        events: &mut Vec<Event>,
    ) {
        let mut points: u32 = raid
            .planes
            .iter()
            .map(|id| self.air_type(data, *id).bomb)
            .sum();
        let enemy = raid.side.other();
        if let BombTarget::Mine { hex } = target {
            self.air_lay_mines(data, raid.side, hex, &raid.planes, events);
            return;
        }
        if let BombTarget::Port { hex } = target {
            points += self.air_port_strafing(data, raid.side, hex, flights) / 2;
        }
        let (key, hex, name) = match target {
            BombTarget::Troops { hex, .. } => ("combat-units", Some(hex.clone()), "troops"),
            BombTarget::Trucks { hex } => ("trucks", Some(hex.clone()), "trucks"),
            BombTarget::Dump { hex } => ("supply-dump", Some(hex.clone()), "dump"),
            BombTarget::Facility { facility } => (
                "airfield",
                self.air_ref().facilities[facility].at.hex().cloned(),
                "air facility",
            ),
            BombTarget::Fortification { hex } => {
                ("fortification", Some(hex.clone()), "fortification")
            }
            BombTarget::Port { hex } => ("port", Some(hex.clone()), "port"),
            BombTarget::Road { hex } => ("road", Some(hex.clone()), "road"),
            BombTarget::Railway { hex } => ("railroad", Some(hex.clone()), "railway"),
            BombTarget::Flak { hex } => ("flak-suppression", Some(hex.clone()), "flak positions"),
            BombTarget::Mine { .. } => unreachable!("laid above"),
            BombTarget::BoxPort { facility } => ("port", None, super::tripoli::port_name(facility)),
            BombTarget::Ship { ship } => (
                "commonwealth-fleet",
                self.pieces.get(ship).and_then(|p| p.hex().cloned()),
                "ship",
            ),
        };
        // 41.45: half the load by night.
        if flights.first().is_some_and(|f| f.night) {
            points /= 2;
        }
        let mut column = data.air.bombardment.column(points);
        // 41.31, as the printed clarification under it says: troops in a
        // level-2 fortification outside a city are bombed one column left.
        if let BombTarget::Troops { hex, .. } = target
            && self.fortification_level(data, hex) == 2
        {
            column = column.and_then(|c| c.checked_sub(1));
        }
        let reading = self.rng.two_dice_sequential();
        let result = column
            .and_then(|c| data.air.bombardment.result(key, c, u32::from(reading)))
            .cloned();
        let number = result.as_ref().and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let text = match &result {
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => number.to_string(),
        };
        events.push(Event::Air(AirEvent::Bombed {
            side: raid.side,
            hex: hex.clone(),
            target: name.to_owned(),
            points,
            reading,
            result: text.clone(),
        }));
        match target {
            BombTarget::Troops { hex, units } => {
                self.air_pin_units(data, enemy, hex, units, number)
            }
            // 41.32: dive bombers reach first-line trucks too.
            BombTarget::Trucks { hex } if self.air_joint() => {
                let dive = raid
                    .planes
                    .iter()
                    .any(|id| self.air_type(data, *id).can.dual);
                self.air_destroy_trucks(data, enemy, hex, number, dive, events)
            }
            BombTarget::Dump { hex } if self.air_joint() => {
                self.air_bomb_dumps(data, enemy, hex, number, events)
            }
            BombTarget::Trucks { hex } => self.air_lose_trucks(enemy, hex, number),
            BombTarget::Dump { hex } => {
                self.air_burn_dump(enemy, hex, number, events);
                // E-046: and one truck for each tenth.
                self.air_lose_trucks(enemy, hex, number.div_ceil(10));
            }
            // 41.84: only the planes on the ground suffer in a box.
            BombTarget::Facility { facility } if super::tripoli::is_box(facility) => {
                self.air_damage_box_planes(facility, number, airborne)
            }
            BombTarget::Facility { facility } => {
                self.air_damage_facility(facility, number, airborne)
            }
            BombTarget::BoxPort { facility } => self.air_damage_box_port(data, facility, number),
            BombTarget::Fortification { hex } => {
                if text == "reduced" && self.air_mut().forts_hit.insert(hex.clone()) {
                    let level = self.fortification_level(data, hex).saturating_sub(1);
                    self.fortifications.insert(hex.clone(), level);
                }
            }
            BombTarget::Ship { ship } => self.air_damage_ship(data, ship, number),
            BombTarget::Port { hex } => self.air_damage_port(data, hex, number),
            BombTarget::Road { hex } if text == "destroyed" => {
                self.air_mut().roads_cut.insert(hex.clone());
            }
            BombTarget::Railway { hex } if text == "destroyed" => {
                self.air_mut().rail_cut.insert(hex.clone());
            }
            BombTarget::Flak { hex } => self.air_lose_guns(data, enemy, hex, number, events),
            BombTarget::Road { .. } | BombTarget::Railway { .. } | BombTarget::Mine { .. } => {}
        }
    }

    fn air_strafe(
        &mut self,
        data: &Data,
        raid: &Raid,
        target: &StrafeTarget,
        airborne: &BTreeSet<u32>,
        events: &mut Vec<Event>,
    ) {
        // 40.66: port strafing is resolved with the bombing.
        if matches!(target, StrafeTarget::Port { .. }) {
            return;
        }
        let points: u32 = raid
            .planes
            .iter()
            .map(|id| self.air_type(data, *id).tac_air)
            .sum();
        let enemy = raid.side.other();
        let (hex, name, shift) = match target {
            StrafeTarget::Infantry { hex } => {
                let level = self.fortification_level(data, hex);
                (
                    Some(hex.clone()),
                    "infantry",
                    if level >= 2 { -2 } else { -1 },
                )
            }
            StrafeTarget::Trucks { hex } => (Some(hex.clone()), "trucks", 1),
            StrafeTarget::Dump { hex } => (Some(hex.clone()), "dump", 1),
            StrafeTarget::Pipeline { hex } => (Some(hex.clone()), "pipeline", 0),
            StrafeTarget::Port { .. } => return,
            StrafeTarget::Aircraft { facility } => (
                self.air_ref().facilities[facility].at.hex().cloned(),
                "grounded aircraft",
                0,
            ),
        };
        let reading = self.rng.two_dice_sequential();
        let result = data
            .air
            .strafing
            .result(points, shift, u32::from(reading))
            .unwrap_or(0);
        events.push(Event::Air(AirEvent::Strafed {
            side: raid.side,
            hex,
            target: name.to_owned(),
            points,
            reading,
            result,
        }));
        match target {
            StrafeTarget::Port { .. } => {}
            // 40.67: any result of two or more.
            StrafeTarget::Pipeline { hex } => {
                if result >= 2 {
                    self.logistics.pipeline_destroyed.insert(hex.clone());
                }
            }
            StrafeTarget::Infantry { hex } => {
                // 40.61: one roll, on one battalion: the engine's pick is
                // the largest.
                let target = self
                    .air_battalions(enemy, hex)
                    .into_iter()
                    .map(|(id, _)| id)
                    .filter(|id| self.class_of(data, &self.pieces[id]) == Class::Infantry)
                    .max_by_key(|id| (self.pieces[id].toe, id.clone()));
                if let Some(id) = target {
                    for _ in 0..result.min(self.pieces[&id].toe) {
                        self.take_loss(&id, 1, events);
                    }
                }
            }
            StrafeTarget::Trucks { hex } if self.air_joint() => {
                self.air_destroy_trucks(data, enemy, hex, result, false, events)
            }
            StrafeTarget::Dump { hex } if self.air_joint() => {
                self.air_bomb_dumps(data, enemy, hex, result * 10, events)
            }
            StrafeTarget::Trucks { hex } => self.air_lose_trucks(enemy, hex, result),
            StrafeTarget::Dump { hex } => self.air_burn_dump(enemy, hex, result * 10, events),
            StrafeTarget::Aircraft { facility } => {
                let destroyed: u32 = (0..result).map(|_| u32::from(self.rng.d6())).sum();
                self.air_strafe_grounded(data, facility, destroyed, airborne);
            }
        }
    }

    /// 41.31: `battalions` of the units in `hex` pinned, the bomber's
    /// named ones first (12.23), then the rest; a tank or gun unit counts
    /// double.
    fn air_pin_units(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        named: &[PieceId],
        battalions: u32,
    ) {
        if self.ignores_pins(data, hex) {
            return;
        }
        let mut there = self.air_battalions(side, hex);
        there.sort_by_key(|(id, _)| {
            (
                named.iter().position(|n| n == id).unwrap_or(named.len()),
                id.clone(),
            )
        });
        let mut left = battalions;
        for (id, size) in there {
            let cost = match self.class_of(data, &self.pieces[&id]) {
                Class::Infantry => size,
                Class::Armour | Class::Gun => size * 2,
            };
            if cost <= left {
                left -= cost;
                self.air_mut().pinned.insert(id);
            }
        }
    }

    /// 47.5: motorisation points lost as trucks, the loose ones first,
    /// then those carrying supply units.
    fn air_lose_trucks(&mut self, side: Side, hex: &HexId, points: u32) {
        let key = hex.to_string();
        let mut left = points;
        if let Some(held) = self.motorisation.get_mut(&side)
            && let Some(n) = held.get_mut(&key)
        {
            let lost = left.min(*n);
            *n -= lost;
            left -= lost;
            if *n == 0 {
                held.remove(&key);
            }
        }
        for p in self.pieces.values_mut() {
            if left == 0 {
                break;
            }
            if p.side == side && p.kind.is_supply() && p.hex() == Some(hex) {
                let lost = left.min(p.motorised);
                p.motorised -= lost;
                left -= lost;
            }
        }
    }

    /// 41.35: `percent` of each supply unit's ammunition and fuel there,
    /// rounded up; a dummy is shown up and removed (R-171).
    fn air_burn_dump(&mut self, side: Side, hex: &HexId, percent: u32, events: &mut Vec<Event>) {
        if percent == 0 {
            return;
        }
        let dumps: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| p.side == side && p.kind.is_supply() && p.hex() == Some(hex))
            .map(|p| p.id.clone())
            .collect();
        for id in dumps {
            let p = self.pieces.get_mut(&id).expect("listed");
            match &mut p.load {
                Some(load) => {
                    load.ammo -= (load.ammo * percent).div_ceil(100).min(load.ammo);
                    load.fuel -= (load.fuel * percent).div_ceil(100).min(load.fuel);
                    self.retire_if_empty(&id, events);
                }
                None => {
                    p.location = Location::Eliminated;
                    events.push(Event::SupplyUnitSpent { piece: id });
                }
            }
        }
    }

    /// Up to `planes` of those on the ground at `facility` destroyed.
    pub(super) fn air_destroy_grounded(
        &mut self,
        facility: &str,
        planes: u32,
        airborne: &BTreeSet<u32>,
    ) {
        let hit = self.air_grounded_planes(facility, planes, airborne);
        let air = self.air_mut();
        for id in hit {
            air.aircraft.get_mut(&id).expect("listed").condition = Condition::Destroyed;
        }
    }

    /// 45.62: planes strafed on the ground. Each may be repaired on a 1
    /// or 2 for a point of fuel, paid only then, and flies a Game-Turn
    /// later. The engine always tries. (Stores are not kept, R-174.)
    pub(super) fn air_strafe_grounded(
        &mut self,
        data: &Data,
        facility: &str,
        planes: u32,
        airborne: &BTreeSet<u32>,
    ) {
        let hit = self.air_grounded_planes(facility, planes, airborne);
        let side = self.air_ref().facilities[facility].side;
        let until = self.air_now_stage() + 3;
        let joint = self.air_joint();
        let at = self.air_ref().facilities[facility].at.clone();
        for id in hit {
            let repaired = if joint {
                // 45.62: a Store and a Fuel Point, spent only if the
                // repair succeeds, by a ground crew that is itself
                // supplied (35.14).
                use crate::logistics::{Stock, Supply};
                let can = self.air_can_repair(facility)
                    && self.air_stock(data, side, &at, Supply::Stores) > 0
                    && self.air_stock(data, side, &at, Supply::Fuel) > 0;
                let works = can && self.rng.d6() <= 2;
                if works {
                    let cost = Stock {
                        stores: 1,
                        fuel: 1,
                        ..Stock::default()
                    };
                    self.air_consume(data, side, facility, &at, cost, &mut Vec::new());
                }
                works
            } else {
                self.rng.d6() <= 2 && self.air_pay(data, facility, side, 1)
            };
            let a = self.air_mut().aircraft.get_mut(&id).expect("listed");
            if repaired {
                a.condition = Condition::Down;
                a.until = until;
            } else {
                a.condition = Condition::Destroyed;
            }
        }
    }

    /// The first `planes` planes standing at `facility`.
    fn air_grounded_planes(
        &self,
        facility: &str,
        planes: u32,
        airborne: &BTreeSet<u32>,
    ) -> Vec<u32> {
        self.air_ref()
            .aircraft
            .iter()
            .filter(|(id, a)| {
                a.facility == facility && a.condition == Condition::Active && !airborne.contains(id)
            })
            .map(|(id, _)| *id)
            .take(planes as usize)
            .collect()
    }

    /// 36.14, 41.36: the levels lost, and a tenth of the planes on the
    /// ground for each, rounded down: two levels take a fifth.
    pub(super) fn air_damage_facility(
        &mut self,
        facility: &str,
        levels: u32,
        airborne: &BTreeSet<u32>,
    ) {
        let grounded = self
            .air_ref()
            .aircraft
            .iter()
            .filter(|(id, a)| {
                a.facility == facility && a.condition == Condition::Active && !airborne.contains(id)
            })
            .count() as u32;
        let f = self.air_mut().facilities.get_mut(facility).expect("listed");
        let lost = levels.min(f.level);
        f.level -= lost;
        self.air_destroy_grounded(facility, grounded * lost / 10, airborne);
    }

    /// 41.34: damage points on one ship; with no guns left it is sunk.
    fn air_damage_ship(&mut self, data: &Data, ship: &PieceId, points: u32) {
        if points == 0 || !self.fleet.contains_key(ship) {
            return;
        }
        self.fleet.get_mut(ship).expect("checked").damage += points;
        let gunless = data
            .fleet
            .rows
            .iter()
            .find(|r| crate::fleet::ship_id(&r.ship) == *ship)
            .is_some_and(|r| crate::fleet::current_ratings(r, self.fleet[ship].damage).0 == 0);
        if gunless {
            self.fleet.remove(ship);
            self.pieces.get_mut(ship).expect("a ship's piece").location = Location::Eliminated;
        }
    }

    /// What the ground does to the air after any order: a facility an
    /// enemy combat unit stands on is lost with everything on it (35.27,
    /// 36.15); one it has just come next to makes an emergency flight
    /// (37.31–37.35).
    pub(crate) fn air_after_order(&mut self, data: &Data, events: &mut Vec<Event>) {
        let Some(air) = &self.air else {
            return;
        };
        // Set-up is not a move.
        if !air.unconfirmed.is_empty() {
            return;
        }
        let at_hex: Vec<(String, Side, HexId)> = air
            .facilities
            .iter()
            .filter_map(|(id, f)| Some((id.clone(), f.side, f.at.hex()?.clone())))
            .collect();
        // Crews and aircraft move here, pieces do not.
        let held = self.hold_index();
        self.air_sgsus_react(data, events);
        for (id, side, hex) in at_hex {
            let units = |s: Side| {
                self.pieces_at(&hex)
                    .into_iter()
                    .any(|p| p.side == s && self.is_combatant(p))
            };
            if units(side) {
                continue;
            }
            // The SAS raids a field and leaves it standing (27.82).
            let takes = self
                .pieces_at(&hex)
                .into_iter()
                .any(|p| p.side != side && self.is_combatant(p) && !self.only_raids(p));
            if takes {
                self.air_overrun(&id, side, events);
                continue;
            }
            let threatened = data.map.neighbours(&hex).iter().any(|near| {
                self.pieces_at(near)
                    .into_iter()
                    .any(|p| p.side != side && self.is_combatant(p))
            });
            let city = data
                .map
                .hex(&hex)
                .is_some_and(|h| h.terrain == cna_data::map::Terrain::MajorCity);
            if threatened && !city && !self.air_ref().scrambled_out.contains(&id) {
                self.air_emergency_flight(data, &id, side, events);
            }
        }
        if held {
            self.drop_index();
        }
    }

    fn air_overrun(&mut self, facility: &str, loser: Side, events: &mut Vec<Event>) {
        let air = self.air_mut();
        for a in air.aircraft.values_mut() {
            if a.facility == facility && a.condition != Condition::Destroyed {
                a.condition = Condition::Captured;
            }
        }
        air.sgsus.retain(|_, g| g.facility != facility);
        let f = air.facilities.get_mut(facility).expect("listed");
        f.side = loser.other();
        f.busy.clear();
        events.push(Event::Air(AirEvent::Overrun {
            side: loser,
            facility: facility.to_owned(),
        }));
    }

    /// 37.31–37.35: each fuelled plane rolls to get away (fighters and
    /// fighter-bombers on 1–3, others 1–2), up to double range, to the
    /// nearest friendly facility; the rest stay.
    pub(super) fn air_emergency_flight(
        &mut self,
        data: &Data,
        facility: &str,
        side: Side,
        events: &mut Vec<Event>,
    ) {
        self.air_mut().scrambled_out.insert(facility.to_owned());
        let here: Vec<(u32, bool, u32, bool)> = self
            .air_ref()
            .aircraft
            .iter()
            .filter(|(_, a)| {
                a.facility == facility && a.condition == Condition::Active && a.fuelled
            })
            .map(|(id, a)| {
                let t = &data.air.types[&a.type_id];
                (
                    *id,
                    t.class == cna_data::air::AircraftClass::Fighter,
                    2 * t.range,
                    super::setup::is_flying_boat(&t.name),
                )
            })
            .collect();
        if here.is_empty() {
            return;
        }
        let from: Site = self.air_ref().facilities[facility].at.clone();
        let (mut escaped, mut caught) = (0, 0);
        for (plane, fighter, reach, boat) in here {
            let die = self.rng.d6();
            let to = self
                .air_ref()
                .facilities
                .iter()
                .filter(|(id, g)| {
                    id.as_str() != facility
                        && g.side == side
                        && g.level > 0
                        && g.kind.takes_flying_boats() == boat
                })
                .filter_map(|(id, g)| flight::distance(data, &from, &g.at).map(|d| (d, id)))
                .filter(|(d, _)| *d <= reach)
                .min()
                .map(|(_, id)| id.clone());
            match to {
                Some(to) if die <= if fighter { 3 } else { 2 } => {
                    let a = self.air_mut().aircraft.get_mut(&plane).expect("listed");
                    a.facility = to;
                    a.fuelled = false;
                    a.refitted = false;
                    // 38.45: the bombs went on the way.
                    let t = &data.air.types[&a.type_id];
                    if t.class == cna_data::air::AircraftClass::Bomber {
                        a.armed = false;
                    }
                    escaped += 1;
                }
                _ => caught += 1,
            }
        }
        events.push(Event::Air(AirEvent::EmergencyFlight {
            side,
            facility: facility.to_owned(),
            escaped,
            caught,
        }));
    }
}

/// Whether two missions attack the same thing.
fn same_target(a: &Mission, b: &Mission) -> bool {
    match (a, b) {
        (
            Mission::Bomb {
                target: BombTarget::Troops { hex: x, .. },
            },
            Mission::Bomb {
                target: BombTarget::Troops { hex: y, .. },
            },
        ) => x == y,
        _ => a == b,
    }
}
