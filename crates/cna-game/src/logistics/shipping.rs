//! Moving supplies by sea, and closing harbours: the Axis's coastal ships
//! (56.3x, R-025), the Commonwealth's tactical shipping (48.0, 56.3), and
//! blocking, clearing and sweeping ports (55.2x, R-082, R-083). Port
//! capacity bounds all of it (55.14, R-080).

use super::ports::{point_weight, port_at, port_location};
use super::{Source, Stock, Supply};
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// A coastal ship's CPA each OpStage, a sea hex costing one (56.31).
const SHIP_CPA: u32 = 50;
/// CP to load or unload a ship (56.34).
const WORK_CP: u32 = 5;
/// One "Tripoli–Tunis" box by sea: a ship covers four in a stage
/// (56.31, E-053).
const BOX_CP_PAIR: u32 = 25;
/// A port that may never be blocked (55.21).
const UNBLOCKABLE: [&str; 5] = ["tripoli", "bizerta", "alexandria", "aboukir", "rosetta"];
/// 24ths of a ton in a ton.
const TON: u64 = 24;

/// Where a coastal ship is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShipAt {
    Port(String),
    /// Bound for `to`, `left` sea hexes short of it.
    Sea {
        to: String,
        left: u32,
    },
}

/// One of the Axis's coastal ship counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ship {
    pub at: ShipAt,
    /// One kind of supply at a time (56.34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cargo: Option<(Supply, u32)>,
    /// CP used this OpStage.
    #[serde(default)]
    pub spent: u32,
}

/// Sea hexes from the water off `from` to the water off `to`, plus the
/// step in; the off-map boxes are reached by way of Nofilia, two boxes
/// from Tripoli and four from Tunis.
pub(crate) fn sea_distance(data: &Data, from: &str, to: &str) -> Option<u32> {
    let end = |port: &str| -> Option<(HexId, u32)> {
        let boxes = match port {
            "tripoli" => BOX_CP_PAIR,
            "bizerta" => BOX_CP_PAIR * 2,
            _ => 0,
        };
        if boxes > 0 {
            return Some((data.map.place("nofilia")?.hex.clone(), boxes));
        }
        match port_location(data, port)? {
            Location::Hex(h) => Some((h, 0)),
            _ => None,
        }
    };
    let (a, extra_a) = end(from)?;
    let (b, extra_b) = end(to)?;
    if from == to {
        return Some(0);
    }
    // Box to box stays among the boxes, not round by Nofilia (56.31).
    if extra_a > 0 && extra_b > 0 {
        return Some(extra_a.abs_diff(extra_b));
    }
    let is_sea = |h: &HexId| data.map.hex(h).is_some_and(|x| x.terrain == Terrain::Sea);
    let goal: Vec<HexId> = data.map.neighbours(&b);
    let mut dist: BTreeMap<HexId, u32> = BTreeMap::new();
    let mut queue = VecDeque::new();
    for n in data.map.neighbours(&a) {
        if is_sea(&n) {
            dist.insert(n.clone(), 1);
            queue.push_back(n);
        }
    }
    while let Some(h) = queue.pop_front() {
        let d = dist[&h];
        if goal.contains(&h) || h == b {
            return Some(d + 1 + extra_a + extra_b);
        }
        for n in data.map.neighbours(&h) {
            if is_sea(&n) && !dist.contains_key(&n) {
                dist.insert(n.clone(), d + 1);
                queue.push_back(n);
            }
        }
    }
    None
}

impl GameState {
    /// The Axis's four coastal ships, empty in Tripoli (59.54, 60.35).
    pub(crate) fn set_up_ships(&mut self, data: &Data) {
        for s in &data.shipping.coastal_ships {
            self.logistics.sea.ships.insert(
                s.counter.to_lowercase(),
                Ship {
                    at: ShipAt::Port("tripoli".into()),
                    cargo: None,
                    spent: 0,
                },
            );
        }
    }

    /// What `ship` can carry of `what` (56.31).
    pub fn ship_capacity(&self, data: &Data, ship: &str, what: Supply) -> u32 {
        data.shipping
            .coastal_ships
            .iter()
            .find(|s| s.counter.eq_ignore_ascii_case(ship))
            .map_or(0, |s| {
                (u64::from(s.capacity_tons) * TON / point_weight(data, what)) as u32
            })
    }

    /// Whether the phasing side has ships to order.
    pub(crate) fn ships_to_move(&self) -> bool {
        self.modules.logistics_game
            && self.phasing() == Some(Side::Axis)
            && !self.logistics.sea.ships.is_empty()
    }

    /// As the Axis's truck convoy phase opens, the ships at sea go on
    /// (56.32).
    pub(crate) fn sail_on(&mut self, events: &mut Vec<Event>) {
        if !self.ships_to_move() {
            return;
        }
        let at_sea: Vec<(String, String, u32, u32)> = self
            .logistics
            .sea
            .ships
            .iter()
            .filter_map(|(id, s)| match &s.at {
                ShipAt::Sea { to, left } => Some((id.clone(), to.clone(), *left, s.spent)),
                ShipAt::Port(_) => None,
            })
            .collect();
        for (id, to, left, spent) in at_sea {
            self.advance_ship(&id, &to, left, spent, events);
        }
    }

    fn advance_ship(&mut self, id: &str, to: &str, left: u32, spent: u32, events: &mut Vec<Event>) {
        let go = left.min(SHIP_CPA.saturating_sub(spent));
        // A port gone over to the enemy is not entered (56.33).
        let arrived = go == left && self.port_holder(to) == Side::Axis;
        let ship = self.logistics.sea.ships.get_mut(id).expect("a ship");
        ship.spent += go;
        ship.at = if arrived {
            ShipAt::Port(to.to_owned())
        } else {
            ShipAt::Sea {
                to: to.to_owned(),
                left: left - go,
            }
        };
        events.push(Event::ShipSailed {
            side: Side::Axis,
            ship: id.to_owned(),
            to: to.to_owned(),
            left: left - go,
        });
    }

    /// The Axis may work its ships only in its truck convoy phase (56.32).
    fn ship_at_work(&self, player: Side, ship: &str) -> Result<Ship, Illegal> {
        if !self.modules.logistics_game {
            return Err(Illegal::new(
                "56.3",
                "the Logistics Game is not being played",
            ));
        }
        if player != Side::Axis
            || self.clock.phase != Phase::TruckConvoy
            || self.phasing() != Some(Side::Axis)
            || self.pending.is_some()
        {
            return Err(Illegal::new(
                "56.32",
                "coastal shipping moves in the Axis's truck convoy phase",
            ));
        }
        self.logistics
            .sea
            .ships
            .get(ship)
            .cloned()
            .ok_or_else(|| Illegal::new("56.31", format!("there is no coastal ship {ship}")))
    }

    /// The port a ship lies in, open to it, and the CP to work cargo.
    fn ship_port(&self, data: &Data, ship: &str, s: &Ship) -> Result<String, Illegal> {
        let ShipAt::Port(port) = &s.at else {
            return Err(Illegal::new("56.34", format!("ship {ship} is at sea")));
        };
        if self.port_holder(port) != Side::Axis || self.port_level(data, port) == 0 {
            return Err(Illegal::new(
                "56.33",
                format!("{port} is closed to ship {ship}"),
            ));
        }
        if s.spent + WORK_CP > SHIP_CPA {
            return Err(Illegal::new(
                "56.34",
                format!("ship {ship} has not {WORK_CP} CP left"),
            ));
        }
        Ok(port.clone())
    }

    /// `Order::LoadShip` (56.34): supplies from the port's dump.
    pub(crate) fn load_ship(
        &mut self,
        data: &Data,
        player: Side,
        ship: &str,
        supply: Supply,
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        let s = self.ship_at_work(player, ship)?;
        let port = self.ship_port(data, ship, &s)?;
        if points == 0 {
            return Err(Illegal::new("56.34", "nothing to load"));
        }
        let held = match s.cargo {
            Some((what, n)) if what != supply => {
                return Err(Illegal::new(
                    "56.34",
                    format!("ship {ship} already carries {n} {what:?}: one kind at a time"),
                ));
            }
            Some((_, n)) => n,
            None => 0,
        };
        if held.saturating_add(points) > self.ship_capacity(data, ship, supply) {
            return Err(Illegal::new(
                "56.31",
                format!("ship {ship} cannot carry that much"),
            ));
        }
        let weight = u64::from(points) * point_weight(data, supply);
        if weight > self.port_room(data, &port) {
            return Err(Illegal::new(
                "55.14",
                format!("{port} cannot pass that much this OpStage"),
            ));
        }
        let at = port_location(data, &port).expect("a port");
        let mut left = points;
        let mut draws = Vec::new();
        for d in self.dumps_at(Side::Axis, &at) {
            let n = self.available(&d, supply).min(left);
            if n > 0 {
                draws.push((d, n));
                left -= n;
            }
        }
        if left > 0 {
            return Err(Illegal::new(
                "56.34",
                format!("{port}'s dump is {left} short"),
            ));
        }
        for (d, n) in draws {
            *self
                .logistics
                .dumps
                .get_mut(&d)
                .expect("a dump")
                .get_mut(supply) -= n;
        }
        self.handle_cargo(&port, Side::Axis, weight);
        let ship_state = self.logistics.sea.ships.get_mut(ship).expect("a ship");
        ship_state.cargo = Some((supply, held + points));
        ship_state.spent += WORK_CP;
        Ok(vec![Event::ShipLoaded {
            side: Side::Axis,
            ship: ship.to_owned(),
            port,
            supply,
            points,
        }])
    }

    /// `Order::SailShip` (56.31, 56.35): for `port`, as far as this
    /// stage's CP take it; the rest of the way follows by itself.
    pub(crate) fn sail_ship(
        &mut self,
        data: &Data,
        player: Side,
        ship: &str,
        port: &str,
    ) -> Result<Vec<Event>, Illegal> {
        let s = self.ship_at_work(player, ship)?;
        if port_location(data, port).is_none() {
            return Err(Illegal::new("56.31", format!("{port} is no port")));
        }
        if self.port_holder(port) != Side::Axis || self.port_level(data, port) == 0 {
            return Err(Illegal::new(
                "56.33",
                format!("{port} is closed to the ship"),
            ));
        }
        let from = match &s.at {
            ShipAt::Port(p) => p.clone(),
            // Turned back or waiting: reckoned from where it was bound.
            ShipAt::Sea { to, left: 0 } => to.clone(),
            ShipAt::Sea { .. } => {
                return Err(Illegal::new(
                    "56.35",
                    format!("ship {ship} is under way already"),
                ));
            }
        };
        let Some(distance) = sea_distance(data, &from, port).filter(|d| *d > 0) else {
            return Err(Illegal::new(
                "56.31",
                format!("no voyage from {from} to {port}"),
            ));
        };
        if s.spent >= SHIP_CPA {
            return Err(Illegal::new("56.31", format!("ship {ship} has no CP left")));
        }
        let mut events = Vec::new();
        self.advance_ship(ship, port, distance, s.spent, &mut events);
        Ok(events)
    }

    /// `Order::UnloadShip` (56.34): the whole cargo, or as much as the
    /// port can still pass, into its dump.
    pub(crate) fn unload_ship(
        &mut self,
        data: &Data,
        player: Side,
        ship: &str,
    ) -> Result<Vec<Event>, Illegal> {
        let s = self.ship_at_work(player, ship)?;
        let port = self.ship_port(data, ship, &s)?;
        let Some((supply, held)) = s.cargo else {
            return Err(Illegal::new("56.34", format!("ship {ship} is empty")));
        };
        let w = point_weight(data, supply);
        let points = (self.port_room(data, &port) / w).min(u64::from(held)) as u32;
        if points == 0 {
            return Err(Illegal::new(
                "55.14",
                format!("{port} can pass no more this OpStage"),
            ));
        }
        let dump = self.port_dump(data, Side::Axis, &port);
        *self
            .logistics
            .dumps
            .entry(dump)
            .or_default()
            .get_mut(supply) += points;
        self.handle_cargo(&port, Side::Axis, u64::from(points) * w);
        let ship_state = self.logistics.sea.ships.get_mut(ship).expect("a ship");
        ship_state.cargo = (held > points).then_some((supply, held - points));
        ship_state.spent += WORK_CP;
        Ok(vec![Event::ShipUnloaded {
            side: Side::Axis,
            ship: ship.to_owned(),
            port,
            supply,
            points,
        }])
    }

    /// `Order::ShipSupplies`: the Commonwealth moves supplies from one of
    /// its ports to another in phase C, no counters and only port capacity
    /// to limit it (56.3, R-025).
    pub(crate) fn ship_supplies(
        &mut self,
        data: &Data,
        player: Side,
        from: &str,
        to: &str,
        supply: Supply,
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "56.3";
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        if player != Side::Cw || self.clock.phase != Phase::Organisation || self.pending.is_some() {
            return Err(Illegal::new(
                case,
                "the Commonwealth ships supplies in phase C",
            ));
        }
        if points == 0 || from == to {
            return Err(Illegal::new(case, "nothing to move"));
        }
        let weight = u64::from(points) * point_weight(data, supply);
        for port in [from, to] {
            if port_location(data, port).is_none() {
                return Err(Illegal::new(case, format!("{port} is no port")));
            }
            if self.port_holder(port) != Side::Cw || self.port_level(data, port) == 0 {
                return Err(Illegal::new("56.33", format!("{port} is closed")));
            }
            if weight > self.port_room(data, port) {
                return Err(Illegal::new(
                    "55.14",
                    format!("{port} cannot pass that much this OpStage"),
                ));
            }
        }
        // Alexandria is the base itself (57.0, R-190).
        if from != "alexandria" {
            let at = port_location(data, from).expect("a port");
            let dumps = self.dumps_at(Side::Cw, &at);
            if dumps.iter().map(|d| self.available(d, supply)).sum::<u32>() < points {
                return Err(Illegal::new(
                    case,
                    format!("{from}'s dump has not that much"),
                ));
            }
            let mut left = points;
            for d in dumps {
                let n = self.available(&d, supply).min(left);
                *self
                    .logistics
                    .dumps
                    .get_mut(&d)
                    .expect("a dump")
                    .get_mut(supply) -= n;
                left -= n;
            }
        } else {
            *self.ledger_mut(Side::Cw).received.get_mut(supply) += points;
        }
        if to == "alexandria" {
            // Back into the base: spent from the books.
            *self.ledger_mut(Side::Cw).spent.get_mut(supply) += points;
        } else {
            let dump = self.port_dump(data, Side::Cw, to);
            *self
                .logistics
                .dumps
                .entry(dump)
                .or_default()
                .get_mut(supply) += points;
        }
        self.handle_cargo(from, Side::Cw, weight);
        self.handle_cargo(to, Side::Cw, weight);
        Ok(vec![Event::SupplyShipped {
            side: Side::Cw,
            from: from.to_owned(),
            to: to.to_owned(),
            supply,
            points,
        }])
    }

    /// The engineers in a port their side holds, fit to work on it (55.22,
    /// 55.26).
    fn harbour_engineer(
        &self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        case: &'static str,
    ) -> Result<String, Illegal> {
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        if self.clock.phase != Phase::Organisation || self.pending.is_some() {
            return Err(Illegal::new(case, "harbours are worked on in phase C"));
        }
        let p = self.own_at(player, piece, case)?;
        if !matches!(p.kind, PieceKind::Combat | PieceKind::Hq) || !self.engineer_capable(data, p) {
            return Err(Illegal::new(case, format!("{piece} is no engineer")));
        }
        let Some(port) = port_at(data, &p.location) else {
            return Err(Illegal::new(case, format!("{piece} is not in a port")));
        };
        if self.port_holder(&port) != player {
            return Err(Illegal::new(case, format!("{port} is not {player}'s")));
        }
        Ok(port)
    }

    /// The units of `side`'s that may work a harbour now: engineers in a
    /// port their side holds, in phase C (55.22, 55.26). For the UI.
    pub fn harbour_engineers(&self, data: &Data, side: Side) -> Vec<PieceId> {
        self.pieces
            .values()
            .filter(|p| p.side == side)
            .filter(|p| self.harbour_engineer(data, side, &p.id, "55.22").is_ok())
            .map(|p| p.id.clone())
            .collect()
    }

    /// Takes `cost` from what lies in `piece`'s hex, or refuses (55.22).
    fn pay_in_hex(
        &mut self,
        data: &Data,
        piece: &PieceId,
        cost: Stock,
        case: &'static str,
        events: &mut Vec<Event>,
    ) -> Result<(), Illegal> {
        let side = self.pieces[piece].side;
        let mut draws: Vec<(Source, Supply, u32)> = Vec::new();
        for supply in [Supply::Ammo, Supply::Stores] {
            let mut left = cost.get(supply);
            for s in self.sources(data, piece, supply) {
                let n = self.has(piece, &s, supply).min(left);
                if n > 0 {
                    draws.push((s, supply, n));
                    left -= n;
                }
            }
            if left > 0 {
                return Err(Illegal::new(
                    case,
                    format!("{left} {supply:?} short in the hex"),
                ));
            }
        }
        for (from, supply, n) in draws {
            self.take(piece, &from, supply, n);
            *self.ledger_mut(side).spent.get_mut(supply) += n;
            events.push(Event::SupplyDrawn {
                piece: piece.clone(),
                from,
                supply,
                points: n,
            });
        }
        Ok(())
    }

    /// `Order::BlockPort` (55.22-55.24): one level a stage.
    pub(crate) fn block_port(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let port = self.harbour_engineer(data, player, piece, "55.22")?;
        if UNBLOCKABLE.contains(&port.as_str()) {
            return Err(Illegal::new("55.21", format!("{port} may not be blocked")));
        }
        if self.logistics.sea.blocked_now.contains(&port) {
            return Err(Illegal::new(
                "55.24",
                format!("{port} has lost a level this OpStage"),
            ));
        }
        if self.port_level(data, &port) == 0 {
            return Err(Illegal::new("55.24", format!("{port} is blocked already")));
        }
        let (ammo, stores) = if port == "tobruk" { (50, 25) } else { (25, 10) };
        let cost = Stock {
            ammo,
            stores,
            ..Stock::default()
        };
        let mut events = Vec::new();
        self.pay_in_hex(data, piece, cost, "55.22", &mut events)?;
        self.logistics.sea.blocked_now.insert(port.clone());
        self.logistics
            .sea
            .closures
            .entry(port.clone())
            .or_default()
            .blocked += 1;
        events.push(Event::PortBlocked {
            level: self.port_level(data, &port),
            port,
        });
        Ok(events)
    }

    /// `Order::ClearPort`: a die for each mine (55.27), else one blocked
    /// level won back for its price (55.26, R-083).
    pub(crate) fn clear_port(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "55.26";
        let port = self.harbour_engineer(data, player, piece, case)?;
        if self.logistics.sea.cleared_now.contains(&port) {
            return Err(Illegal::new(
                case,
                format!("{port} has been cleared this OpStage"),
            ));
        }
        let closed = self
            .logistics
            .sea
            .closures
            .get(&port)
            .copied()
            .unwrap_or_default();
        let mut events = Vec::new();
        if closed.mines > 0 {
            let p = &self.pieces[piece];
            if p.cp_spent != Cp::ZERO {
                return Err(Illegal::new(
                    "55.27",
                    format!("{piece} has spent CP: it may not sweep"),
                ));
            }
            let all = Cp::whole(self.cpa(p).unwrap_or(0));
            self.charge(piece, all, false, &mut events);
            let mut swept = 0;
            for _ in 0..closed.mines {
                let die = self.rng.d6();
                events.push(Event::DieRolled {
                    purpose: format!("sweeping mines at {port}"),
                    value: die,
                });
                swept += u32::from(die <= 3);
            }
            self.logistics
                .sea
                .closures
                .entry(port.clone())
                .or_default()
                .mines -= swept;
        } else if closed.blocked > 0 {
            let (ammo, stores) = match port.as_str() {
                "tobruk" => (25, 10),
                "benghazi" => (100, 50),
                _ => (50, 25),
            };
            let at = self.pieces[piece].location.clone();
            if port == "benghazi"
                && self
                    .pieces
                    .values()
                    .filter(|q| {
                        q.side == player && q.location == at && self.engineer_capable(data, q)
                    })
                    .count()
                    < 2
            {
                return Err(Illegal::new(case, "Benghazi needs two engineer units"));
            }
            let cost = Stock {
                ammo,
                stores,
                ..Stock::default()
            };
            self.pay_in_hex(data, piece, cost, case, &mut events)?;
            self.logistics
                .sea
                .closures
                .entry(port.clone())
                .or_default()
                .blocked -= 1;
        } else {
            return Err(Illegal::new(case, format!("{port} is not blocked")));
        }
        self.logistics.sea.cleared_now.insert(port.clone());
        events.push(Event::PortCleared {
            level: self.port_level(data, &port),
            port,
        });
        Ok(events)
    }
}
