//! Ports and the Axis's tonnage convoys (55.x, 56.x), with §58 standing in
//! for the Air Game: convoys planned a Game-Turn ahead, bombed on the way,
//! landed within each port's capacity, and three-quarters of the fuel lost
//! (58.3). Also the month's truck losses (58.42).

use super::{Lot, SUPPLIES, Stock, Supply, TruckPoints};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::{GameState, Pending};
use cna_data::calendar::previous_month;
use cna_data::scenario::{OffMapBox, Side};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 24ths of a ton in a ton: the unit all tonnage is reckoned in (54.5's
/// eighths and sixths both come out whole).
const TON: u64 = 24;

/// One lane's cargo, and the OpStage it is to be unloaded in (56.25).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shipment {
    pub stage: u8,
    pub lane: u8,
    #[serde(default)]
    pub cargo: Stock,
}

/// A shipment on its way, in Game-Turn `turn`'s convoys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consignment {
    pub turn: u8,
    #[serde(flatten)]
    pub shipment: Shipment,
}

/// What the Axis may ship in a Game-Turn not yet planned (56.21).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    pub die: u8,
    pub tons: u32,
}

/// What is closed of a port (55.2x).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closure {
    /// Levels lost to block ships, the San Giorgio's among them (55.25).
    #[serde(default)]
    pub blocked: u32,
    /// Mines laid (55.27): none without the Air Game.
    #[serde(default)]
    pub mines: u32,
}

/// The sea: convoys, ports and ships.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sea {
    /// Game-Turns whose allowance is rolled and not yet planned.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub open: BTreeMap<u8, Allowance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub afloat: Vec<Consignment>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub closures: BTreeMap<String, Closure>,
    /// The side that last had a combat unit in each port.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub held_by: BTreeMap<String, Side>,
    /// Tonnage each side has passed through each port this OpStage, in
    /// 24ths of a ton (55.14, R-080).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub handled: BTreeMap<String, BTreeMap<Side, u64>>,
    /// Ports blocked, and cleared, this OpStage: one level each (55.24,
    /// 55.26).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub blocked_now: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub cleared_now: BTreeSet<String>,
    /// The Axis's coastal ships, by counter letter (56.31).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ships: BTreeMap<String, super::Ship>,
    /// What each way's supply run has carried this OpStage, in 24ths of
    /// a ton (54.32, 54.33).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub freight: BTreeMap<crate::rail::RailWay, (Supply, u64)>,
    /// What reached each dump by rail this OpStage and may not move on
    /// (54.35).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub railed_in: BTreeMap<PieceId, Stock>,
    /// The OpStage last named for the month's water run (54.34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_stage: Option<(u8, u8)>,
}

impl Sea {
    pub fn is_empty(&self) -> bool {
        *self == Sea::default()
    }

    pub(crate) fn new_stage(&mut self) {
        self.handled.clear();
        self.blocked_now.clear();
        self.cleared_now.clear();
        self.freight.clear();
        self.railed_in.clear();
        for s in self.ships.values_mut() {
            s.spent = 0;
        }
    }
}

/// The port at `at`, by its chart id (55.3): a port of `places.json`, the
/// Tripoli or Tunis box.
pub(crate) fn port_at(data: &Data, at: &Location) -> Option<String> {
    match at {
        Location::Box(OffMapBox::Tripoli) => Some("tripoli".into()),
        Location::Box(OffMapBox::Tunisia) => Some("bizerta".into()),
        Location::Hex(h) => data
            .map
            .places()
            .find(|p| p.port && p.hexes.contains(h))
            .map(|p| {
                if p.id.starts_with("alexandria") {
                    "alexandria".into()
                } else {
                    p.id.clone()
                }
            }),
        _ => None,
    }
}

/// Where a port's cargo is landed and loaded.
pub(crate) fn port_location(data: &Data, port: &str) -> Option<Location> {
    match port {
        "tripoli" => Some(Location::Box(OffMapBox::Tripoli)),
        "bizerta" => Some(Location::Box(OffMapBox::Tunisia)),
        "alexandria" => data
            .map
            .place("alexandria-west")
            .map(|p| Location::Hex(p.hex.clone())),
        _ => data
            .map
            .place(port)
            .filter(|p| p.port)
            .map(|p| Location::Hex(p.hex.clone())),
    }
}

/// The weight of `stock`, in 24ths of a ton (54.5).
pub(crate) fn weight(data: &Data, stock: Stock) -> u64 {
    SUPPLIES
        .iter()
        .map(|s| u64::from(stock.get(*s)) * point_weight(data, *s))
        .sum()
}

pub(crate) fn point_weight(data: &Data, what: Supply) -> u64 {
    let t = &data.shipping;
    u64::from(match what {
        Supply::Ammo => t.ammo_24ths,
        Supply::Fuel => t.fuel_24ths,
        Supply::Stores => t.stores_24ths,
        Supply::Water => t.water_24ths,
    })
}

/// As much of `cargo` as `room` 24ths of a ton will take: ammunition,
/// stores, fuel, water, in that order.
fn fitting(data: &Data, cargo: Stock, mut room: u64) -> Stock {
    let mut out = Stock::default();
    for s in [Supply::Ammo, Supply::Stores, Supply::Fuel, Supply::Water] {
        let w = point_weight(data, s);
        let n = u64::from(cargo.get(s)).min(room / w);
        room -= n * w;
        *out.get_mut(s) = n as u32;
    }
    out
}

fn less(a: Stock, b: Stock) -> Stock {
    let mut out = a;
    for s in SUPPLIES {
        *out.get_mut(s) = a.get(s).saturating_sub(b.get(s));
    }
    out
}

/// `lose` shared among holdings in proportion to their sizes, the odd
/// points to the largest remainders (58.42, R-092).
pub(super) fn proportional(sizes: &[u32], lose: u32) -> Vec<u32> {
    let of: u32 = sizes.iter().sum();
    if of == 0 {
        return vec![0; sizes.len()];
    }
    let mut take: Vec<u32> = sizes.iter().map(|n| n * lose / of).collect();
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|i| (std::cmp::Reverse(sizes[*i] * lose % of), *i));
    let owed = lose - take.iter().sum::<u32>();
    for i in order.into_iter().take(owed as usize) {
        take[i] += 1;
    }
    take
}

impl GameState {
    /// A port's current Efficiency Level (55.12, 55.25).
    pub fn port_level(&self, data: &Data, port: &str) -> u32 {
        let max = data.shipping.port(port).map_or(0, |p| p.efficiency_level);
        let c = self
            .logistics
            .sea
            .closures
            .get(port)
            .copied()
            .unwrap_or_default();
        max.saturating_sub(c.blocked + c.mines)
    }

    /// The tonnage a port passes in an OpStage at its level, rounded up to
    /// the ton (55.14), in 24ths.
    pub(crate) fn port_capacity(&self, data: &Data, port: &str) -> u64 {
        let Some(row) = data.shipping.port(port) else {
            return 0;
        };
        let level = u64::from(self.port_level(data, port));
        let max = u64::from(row.efficiency_level.max(1));
        (u64::from(row.max_tons) * level).div_ceil(max) * TON
    }

    /// What `side` may still pass through a port this OpStage.
    pub(crate) fn port_room(&self, data: &Data, port: &str) -> u64 {
        let used: u64 = self
            .logistics
            .sea
            .handled
            .get(port)
            .map_or(0, |m| m.values().sum());
        self.port_capacity(data, port).saturating_sub(used)
    }

    pub(crate) fn handle_cargo(&mut self, port: &str, side: Side, weight: u64) {
        *self
            .logistics
            .sea
            .handled
            .entry(port.to_owned())
            .or_default()
            .entry(side)
            .or_default() += weight;
    }

    /// The side holding a port: the last to have a combat unit in it.
    pub fn port_holder(&self, port: &str) -> Side {
        self.logistics
            .sea
            .held_by
            .get(port)
            .copied()
            .unwrap_or(match port {
                "alexandria" | "mersa-matruh" | "aboukir" | "rosetta" => Side::Cw,
                _ => Side::Axis,
            })
    }

    /// Who has a combat unit in each port now.
    pub(crate) fn note_ports(&mut self, data: &Data) {
        let ports: Vec<(String, Side)> = data
            .map
            .places()
            .filter(|p| p.port)
            .filter_map(|p| {
                let side = p.hexes.iter().find_map(|h| self.holder(h))?;
                Some((port_at(data, &Location::Hex(p.hex.clone()))?, side))
            })
            .collect();
        for (port, side) in ports {
            if self.port_holder(&port) != side {
                self.logistics.sea.held_by.insert(port, side);
            }
        }
    }

    /// The scenario's ports below their chart level at the start (55.25,
    /// R-027).
    pub(crate) fn set_up_ports(&mut self, data: &Data) {
        let listed = data
            .scenario
            .construction
            .as_ref()
            .and_then(|c| c.get("ports"))
            .and_then(|p| p.as_array());
        for port in listed.into_iter().flatten() {
            let (Some(place), Some(level)) = (port["place"].as_str(), port["efficiency"].as_u64())
            else {
                continue;
            };
            let Some(row) = data.shipping.port(place) else {
                continue;
            };
            let blocked = row.efficiency_level.saturating_sub(level as u32);
            if blocked > 0 {
                self.logistics
                    .sea
                    .closures
                    .entry(place.to_owned())
                    .or_default()
                    .blocked = blocked;
            }
        }
    }

    /// The naval convoy stage (48.0's stage III) as a Game-Turn opens: the
    /// convoys due this turn run the gauntlet (58.1, R-032), the month's
    /// trucks are lost (58.42), and the Axis learns next turn's tonnage
    /// and is asked for its plan (56.21).
    pub(crate) fn logistics_convoy_stage(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        self.note_ports(data);
        self.roll_for_bizerta(data, events);
        self.cancel_captured_lanes(data, events);
        self.bomb_cargo(data, events);
        self.truck_losses(data, events);
        let first = turn == 1 && data.scenario.start.game_turn == 1;
        // 60.37, R-097: before play, Game-Turns 1 and 2 under the first
        // month's letter.
        let pre_play = first && self.modules.pre_play_convoys;
        // 61.44's two were planned as play began: the second Game-Turn
        // has nothing left to plan.
        let planned = self.plans_from_rommel(data)
            && Some(turn) == data.scenario.start.game_turn.checked_add(1);
        let due: Vec<(u8, u32)> = if pre_play {
            vec![(1, 1), (2, 1)]
        } else if planned {
            Vec::new()
        } else {
            vec![(turn.saturating_add(1), u32::from(turn) + 1)]
        };
        self.open_convoys(data, &due, events);
    }

    /// Whether this scenario starts with Rommel's arrival, mid-turn, its
    /// next two convoys planned before play (61.44).
    fn plans_from_rommel(&self, data: &Data) -> bool {
        self.modules.pre_play_convoys
            && matches!(
                data.slug(),
                "rommels-arrival" | "desert-fox-campaign" | "short-campaign-game"
            )
    }

    /// 61.44: as play begins, the next two Game-Turns' tonnage, to be
    /// planned at once.
    pub(crate) fn open_pre_play_convoys(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.logistics_game || !self.plans_from_rommel(data) || self.pending.is_some() {
            return;
        }
        let start = data.scenario.start.game_turn;
        let due = [1, 2].map(|n| (start.saturating_add(n), u32::from(start) + u32::from(n)));
        self.note_ports(data);
        self.open_convoys(data, &due, events);
    }

    /// Rolls the tonnage of each Game-Turn in `due`, `(turn, calendar
    /// week)`, and asks the Axis for its plan (56.21).
    fn open_convoys(&mut self, data: &Data, due: &[(u8, u32)], events: &mut Vec<Event>) {
        for &(arrives, month_of) in due {
            if arrives > data.scenario.end.game_turn {
                continue;
            }
            let Some(week) = data.calendar.week(month_of) else {
                continue;
            };
            let salt = 0x544f_4e00_0000_u64 | u64::from(arrives);
            let die = crate::rng::GameRng::new(
                self.rng.seed() ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            )
            .d6();
            let Some(tons) = data.shipping.tonnage_for(week.year, week.month, die) else {
                continue;
            };
            self.logistics
                .sea
                .open
                .insert(arrives, Allowance { die, tons });
            events.push(Event::ConvoyAllowance {
                side: Side::Axis,
                turn: arrives,
                die,
                tons,
            });
        }
        if !self.logistics.sea.open.is_empty() {
            self.pending = Some(Pending::ConvoyPlan { side: Side::Axis });
        }
    }

    /// The port a lane ends at.
    pub(crate) fn lane_destination(data: &Data, lane: u8) -> Option<String> {
        let l = data.convoy_lanes.lanes.iter().find(|l| l.lane == lane)?;
        match &l.destination.off_map_box {
            Some(b) if b == "tripoli" => Some("tripoli".into()),
            Some(_) => Some("bizerta".into()),
            None => Some(l.destination.port.clone()),
        }
    }

    /// Whether `lane` may carry Game-Turn `turn`'s convoy (55.17, 56.14,
    /// 56.15).
    fn lane_refusal(&self, data: &Data, lane: u8, turn: u8) -> Option<Illegal> {
        let Some(l) = data.convoy_lanes.lanes.iter().find(|l| l.lane == lane) else {
            return Some(Illegal::new("56.11", format!("there is no lane {lane}")));
        };
        if l.first_game_turn.is_some_and(|t| t > turn) {
            return Some(Illegal::new(
                "56.14",
                format!("lane {lane} is not open in Game-Turn {turn}"),
            ));
        }
        if l.activation_roll && !self.bizerta_open {
            return Some(Illegal::new("55.17", "Bizerta is not open"));
        }
        let port = Self::lane_destination(data, lane)?;
        (self.port_holder(&port) != Side::Axis).then(|| {
            Illegal::new(
                "56.15",
                format!("{port} is in Commonwealth hands: no convoy sails there"),
            )
        })
    }

    /// `Order::PlanConvoys` (56.2x): the Axis lays out a Game-Turn's cargo
    /// by lane and OpStage, within its tonnage and each port's capacity.
    pub(crate) fn plan_convoys(
        &mut self,
        data: &Data,
        player: Side,
        turn: u8,
        shipments: &[Shipment],
    ) -> Result<Vec<Event>, Illegal> {
        let asked = matches!(self.pending, Some(Pending::ConvoyPlan { .. }));
        let Some(allowance) = self.logistics.sea.open.get(&turn).copied() else {
            return Err(Illegal::new(
                "56.21",
                format!("no convoys are to be planned for Game-Turn {turn}"),
            ));
        };
        if !asked || player != Side::Axis {
            return Err(Illegal::new(
                "56.21",
                "the Axis plans its convoys when asked",
            ));
        }
        let mut total = 0u64;
        let mut by_port: BTreeMap<(String, u8), u64> = BTreeMap::new();
        for s in shipments {
            if !(1..=3).contains(&s.stage) {
                return Err(Illegal::new(
                    "56.25",
                    "a shipment lands in OpStage 1, 2 or 3",
                ));
            }
            // The turn under way has only its opening convoy (R-097).
            if turn == self.clock.game_turn && s.stage != 1 {
                return Err(Illegal::new(
                    "60.37",
                    "the convoy planned for this Game-Turn unloads in OpStage 1",
                ));
            }
            if s.cargo.water > 0 {
                return Err(Illegal::new(
                    "56.22",
                    "a convoy ships fuel, ammunition and stores",
                ));
            }
            if let Some(e) = self.lane_refusal(data, s.lane, turn) {
                return Err(e);
            }
            let port = Self::lane_destination(data, s.lane).expect("a lane");
            let w = weight(data, s.cargo);
            total = total.saturating_add(w);
            let at = by_port.entry((port, s.stage)).or_default();
            *at = at.saturating_add(w);
        }
        if total > u64::from(allowance.tons) * TON {
            return Err(Illegal::new(
                "56.22",
                format!("more than the {} tons available", allowance.tons),
            ));
        }
        for ((port, stage), w) in &by_port {
            // What is planned for that stage already counts too.
            let already: u64 = self
                .logistics
                .sea
                .afloat
                .iter()
                .filter(|c| c.turn == turn && c.shipment.stage == *stage)
                .filter(|c| Self::lane_destination(data, c.shipment.lane).as_ref() == Some(port))
                .map(|c| weight(data, c.shipment.cargo))
                .sum();
            let can = self.port_capacity(data, port);
            if w + already > can {
                return Err(Illegal::new(
                    "56.27",
                    format!(
                        "{port} can take {} tons an OpStage, not {}",
                        can / TON,
                        (w + already).div_ceil(TON)
                    ),
                ));
            }
        }
        self.logistics.sea.open.remove(&turn);
        for s in shipments.iter().filter(|s| !s.cargo.is_empty()) {
            self.logistics
                .sea
                .afloat
                .push(Consignment { turn, shipment: *s });
        }
        if self.logistics.sea.open.is_empty() {
            self.pending = None;
        }
        Ok(vec![Event::ConvoysPlanned {
            side: Side::Axis,
            turn,
            shipments: shipments.to_vec(),
        }])
    }

    /// `Order::Pass` when asked for a plan: nothing sails.
    pub(crate) fn decline_convoys(&mut self) -> Result<Vec<Event>, Illegal> {
        self.logistics.sea.open.clear();
        self.pending = None;
        Ok(Vec::new())
    }

    fn cancel_captured_lanes(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        let lost: BTreeSet<u8> = self
            .logistics
            .sea
            .afloat
            .iter()
            .filter(|c| c.turn == turn)
            .map(|c| c.shipment.lane)
            .filter(|lane| {
                Self::lane_destination(data, *lane)
                    .is_some_and(|p| self.port_holder(&p) != Side::Axis)
            })
            .collect();
        for lane in lost {
            self.logistics
                .sea
                .afloat
                .retain(|c| !(c.turn == turn && c.shipment.lane == lane));
            events.push(Event::ConvoyCancelled { lane });
        }
    }

    /// 58.1: the Commonwealth attacks each lane's convoy once (R-032). Of
    /// a result of 20 % or more, that share of every item carried is lost,
    /// fractions down but at least one point of each (R-093); 5 and 10 %
    /// take only trucks and replacements, which these convoys do not carry
    /// (R-127). The convoy planned before play for Game-Turn 1 is past
    /// (R-097).
    fn bomb_cargo(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        if self.modules.pre_play_convoys && turn == 1 {
            return;
        }
        let lanes: BTreeSet<u8> = self
            .logistics
            .sea
            .afloat
            .iter()
            .filter(|c| c.turn == turn)
            .map(|c| c.shipment.lane)
            .collect();
        for lane in lanes {
            let Some((bomb_points, reading, percent)) = self.convoy_strike(data, lane) else {
                continue;
            };
            let mut carried = Stock::default();
            for c in &self.logistics.sea.afloat {
                if c.turn == turn && c.shipment.lane == lane {
                    carried.add(c.shipment.cargo);
                }
            }
            let mut lost = Stock::default();
            if percent >= 20 {
                for s in SUPPLIES {
                    let n = u64::from(carried.get(s));
                    if n > 0 {
                        *lost.get_mut(s) = (n * u64::from(percent) / 100).max(1).min(n) as u32;
                    }
                }
            }
            let mut owed = lost;
            for c in self
                .logistics
                .sea
                .afloat
                .iter_mut()
                .filter(|c| c.turn == turn && c.shipment.lane == lane)
            {
                let after = less(c.shipment.cargo, owed);
                owed = less(owed, less(c.shipment.cargo, after));
                c.shipment.cargo = after;
            }
            events.push(Event::ConvoyCargoBombed {
                lane,
                bomb_points,
                reading,
                percent,
                lost,
            });
        }
    }

    /// Phase D: what is due at each port comes ashore within its capacity
    /// for the OpStage (56.27, R-080), and may be used at once (56.28).
    /// What a port cannot take waits, except in a level-G month, when it
    /// comes in at Tripoli (55.3, E-051). True when anything landed.
    pub(crate) fn land_cargo(&mut self, data: &Data, events: &mut Vec<Event>) -> bool {
        let now = (self.clock.game_turn, self.clock.stage);
        self.note_ports(data);
        let mut any = false;
        let due: Vec<usize> = (0..self.logistics.sea.afloat.len())
            .filter(|i| {
                let c = &self.logistics.sea.afloat[*i];
                (c.turn, c.shipment.stage) <= now
            })
            .collect();
        for i in due {
            let c = self.logistics.sea.afloat[i];
            let Some(mut port) = Self::lane_destination(data, c.shipment.lane) else {
                continue;
            };
            let mut left = c.shipment.cargo;
            for attempt in 0..2 {
                if attempt == 1 {
                    let g = data
                        .calendar
                        .week(u32::from(c.turn))
                        .is_some_and(|w| data.shipping.level(w.year, w.month) == Some("G"));
                    if !g || left.is_empty() {
                        break;
                    }
                    port = "tripoli".into();
                }
                if self.port_holder(&port) != Side::Axis {
                    continue;
                }
                let ashore = fitting(data, left, self.port_room(data, &port));
                if ashore.is_empty() {
                    continue;
                }
                left = less(left, ashore);
                self.land(data, &port, ashore, events);
                any = true;
            }
            self.logistics.sea.afloat[i].shipment.cargo = left;
        }
        self.logistics
            .sea
            .afloat
            .retain(|c| !c.shipment.cargo.is_empty());
        any
    }

    /// The dump of `side` built into the port at `port` (56.28), made if
    /// there is none.
    pub(crate) fn port_dump(&mut self, data: &Data, side: Side, port: &str) -> PieceId {
        let at = port_location(data, port).expect("a port has a place");
        if let Some(id) = self
            .dumps_at(side, &at)
            .into_iter()
            .find(|id| self.pieces[id].kind == PieceKind::Dump)
        {
            return id;
        }
        self.new_dump(side, at)
    }

    /// Unloads convoy cargo: into the books, and three-quarters of the
    /// fuel at once out of them, rounding the loss up (58.3, R-090).
    fn land(&mut self, data: &Data, port: &str, ashore: Stock, events: &mut Vec<Event>) {
        let dump = self.port_dump(data, Side::Axis, port);
        let fuel_lost = (u64::from(ashore.fuel) * 3).div_ceil(4) as u32;
        let mut kept = ashore;
        kept.fuel -= fuel_lost;
        self.handle_cargo(port, Side::Axis, weight(data, ashore));
        self.logistics
            .dumps
            .entry(dump.clone())
            .or_default()
            .add(kept);
        let ledger = self.ledger_mut(Side::Axis);
        ledger.received.add(ashore);
        ledger.lost.fuel += fuel_lost;
        events.push(Event::CargoLanded {
            side: Side::Axis,
            port: port.to_owned(),
            dump,
            stock: ashore,
            fuel_lost,
        });
    }

    /// 58.42 (R-092): in a month's first naval convoy stage each side
    /// loses the last month's percentage of its Truck Points, the total
    /// rounded up and shared by class, and between convoys and first-line
    /// trucks, by largest remainder.
    pub(crate) fn truck_losses(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = u32::from(self.clock.game_turn);
        if !data.calendar.starts_month(turn) {
            return;
        }
        let Some(week) = data.calendar.week(turn) else {
            return;
        };
        let Some(row) = data.motorisation_losses.month(&previous_month(&week)) else {
            return;
        };
        for side in [Side::Axis, Side::Cw] {
            let percent = match side {
                Side::Axis => row.axis_percent,
                Side::Cw => row.cw_percent,
            };
            let holders: Vec<(PieceId, bool)> = self
                .logistics
                .lots
                .keys()
                .filter_map(|id| {
                    let p = self.pieces.get(id)?;
                    (p.side == side && matches!(p.location, Location::Hex(_) | Location::Box(_)))
                        .then(|| (id.clone(), p.kind == PieceKind::Convoy))
                })
                .collect();
            let class = |t: &TruckPoints, c: usize| [t.light, t.medium, t.heavy][c];
            let shares: Vec<(usize, bool)> = (0..3).flat_map(|c| [(c, true), (c, false)]).collect();
            let sizes: Vec<u32> = shares
                .iter()
                .map(|(c, convoy)| {
                    holders
                        .iter()
                        .filter(|(_, k)| k == convoy)
                        .map(|(id, _)| class(&self.logistics.lots[id].trucks, *c))
                        .sum()
                })
                .collect();
            let of: u32 = sizes.iter().sum();
            let lose = (of * percent).div_ceil(100).min(of);
            if lose == 0 {
                continue;
            }
            let take = proportional(&sizes, lose);
            let mut gone = TruckPoints::default();
            for ((c, convoy), n) in shares.iter().zip(take) {
                for _ in 0..n {
                    let id = holders
                        .iter()
                        .filter(|(_, k)| k == convoy)
                        .map(|(id, _)| id)
                        .max_by_key(|id| {
                            (class(&self.logistics.lots[*id].trucks, *c), (*id).clone())
                        })
                        .expect("the share is held")
                        .clone();
                    let t = &mut self.logistics.lots.get_mut(&id).expect("a lot").trucks;
                    match c {
                        0 => {
                            t.light -= 1;
                            gone.light += 1;
                        }
                        1 => {
                            t.medium -= 1;
                            gone.medium += 1;
                        }
                        _ => {
                            t.heavy -= 1;
                            gone.heavy += 1;
                        }
                    }
                }
            }
            for (id, convoy) in &holders {
                self.shed_load(data, id);
                if *convoy {
                    if self.truck_points(id).total() == 0 {
                        self.pieces.get_mut(id).expect("listed").location = Location::Eliminated;
                    } else {
                        self.mark_convoy_cpa(data, id);
                    }
                }
            }
            events.push(Event::TruckPointsLost {
                side,
                percent,
                of,
                trucks: gone,
            });
        }
    }

    /// What no longer fits a lot's trucks goes with those lost.
    fn shed_load(&mut self, data: &Data, id: &PieceId) {
        let Some(Lot { cargo, .. }) = self.logistics.lots.get(id).cloned() else {
            return;
        };
        if self.cargo_fits(data, id, cargo) {
            return;
        }
        // Cut every kind in the same proportion until it fits.
        let (mut lo, mut hi) = (0u64, 1000u64);
        let cut = |k: u64| {
            let mut out = cargo;
            for s in SUPPLIES {
                *out.get_mut(s) = (u64::from(cargo.get(s)) * k / 1000) as u32;
            }
            out
        };
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.cargo_fits(data, id, cut(mid)) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let kept = cut(lo);
        let side = self.pieces[id].side;
        self.logistics.lots.get_mut(id).expect("a lot").cargo = kept;
        self.ledger_mut(side).lost.add(less(cargo, kept));
    }

    /// A plan for Game-Turn `turn` sized to what the army will use, the
    /// ports nearest the front filled first: a starting point for a
    /// player, and the computer's plan.
    pub fn suggested_convoys(&self, data: &Data, turn: u8) -> Vec<Shipment> {
        let Some(allowance) = self.logistics.sea.open.get(&turn) else {
            return Vec::new();
        };
        let mut want = Stock::default();
        for p in self.pieces.values() {
            if p.side != Side::Axis || !Self::holds_supply(p) {
                continue;
            }
            if !matches!(p.location, Location::Hex(_) | Location::Box(_)) {
                continue;
            }
            want.stores += self.rations_of(data, p).0;
            let (fuel, ammo) = self.capacity_of(data, &p.id);
            want.fuel += fuel;
            want.ammo += ammo;
        }
        // A quarter over for spoilage, and four fuel shipped for each
        // landed (58.3).
        want.stores += want.stores / 4;
        want.ammo /= 2;
        want.fuel = want.fuel.saturating_mul(6);
        let stages: &[u8] = if turn == self.clock.game_turn {
            &[1]
        } else {
            &[1, 2, 3]
        };
        let mut left = u64::from(allowance.tons) * TON;
        // A port's capacity is shared by every lane into it (55.14), less
        // what is already at sea for that stage.
        let mut room: BTreeMap<(String, u8), u64> = BTreeMap::new();
        let lanes: Vec<(u8, String)> = [6u8, 5, 3, 4, 2, 1]
            .into_iter()
            .filter(|l| self.lane_refusal(data, *l, turn).is_none())
            .map(|l| (l, Self::lane_destination(data, l).expect("a lane")))
            .collect();
        for (_, port) in &lanes {
            for stage in stages {
                let afloat: u64 = self
                    .logistics
                    .sea
                    .afloat
                    .iter()
                    .filter(|c| c.turn == turn && c.shipment.stage == *stage)
                    .filter(|c| {
                        Self::lane_destination(data, c.shipment.lane).as_ref() == Some(port)
                    })
                    .map(|c| weight(data, c.shipment.cargo))
                    .sum();
                let free = self.port_capacity(data, port).saturating_sub(afloat);
                room.insert((port.clone(), *stage), free);
            }
        }
        let mut out: BTreeMap<(u8, u8), Stock> = BTreeMap::new();
        for what in [Supply::Stores, Supply::Ammo, Supply::Fuel] {
            let w = point_weight(data, what);
            let mut need = u64::from(want.get(what));
            for (lane, port) in &lanes {
                // Each stage an even share of the port's part.
                for (i, stage) in stages.iter().enumerate() {
                    let at = (port.clone(), *stage);
                    let free = room[&at].min(left);
                    let n = need
                        .div_ceil((stages.len() - i) as u64)
                        .min(free / w)
                        .min(u64::from(u32::MAX));
                    if n == 0 {
                        continue;
                    }
                    *out.entry((*stage, *lane)).or_default().get_mut(what) += n as u32;
                    *room.get_mut(&at).expect("listed") -= n * w;
                    left -= n * w;
                    need -= n;
                }
            }
        }
        out.into_iter()
            .map(|((stage, lane), cargo)| Shipment { stage, lane, cargo })
            .collect()
    }
}

/// Takes the other side's convoys and tonnage out of a view.
pub(crate) fn redact(sea: &mut serde_json::Value, enemies: &[String]) {
    let Some(sea) = sea.as_object_mut() else {
        return;
    };
    if enemies.iter().any(|e| e == "axis") {
        sea.remove("open");
        sea.remove("afloat");
        sea.remove("ships");
    }
    if enemies.iter().any(|e| e == "cw") {
        sea.remove("freight");
        sea.remove("railed_in");
        sea.remove("water_stage");
    }
    if let Some(m) = sea.get_mut("handled").and_then(|m| m.as_object_mut()) {
        for by in m.values_mut().filter_map(|v| v.as_object_mut()) {
            by.retain(|side, _| !enemies.contains(side));
        }
        m.retain(|_, v| v.as_object().is_some_and(|o| !o.is_empty()));
    }
}
