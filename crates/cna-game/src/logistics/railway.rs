//! Supplies by the Commonwealth's railway (54.3x, R-071): 1,500 tons an
//! OpStage each way, one kind of supply on a run and never with units, one
//! OpStage a month given to hauling water (54.34). Units ride by the Land
//! Game's rules (`crate::rail`).

use super::Supply;
use super::ports::point_weight;
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::rail::RailWay;
use crate::setup::supply_piece;
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_data::time::GameTime;

/// Tons of supplies the line carries each way in an OpStage (54.32).
pub const RAIL_TONS: u32 = 1500;
/// 24ths of a ton in a ton.
const TON: u64 = 24;

impl GameState {
    /// The month's key for the water-hauling stage (54.34).
    fn month_of(&self, data: &Data, turn: u8) -> Option<(u32, u32)> {
        data.calendar
            .week(u32::from(turn))
            .map(|w| (w.year, w.month))
    }

    /// Whether the line is given over to water this OpStage (54.34): the
    /// stage its player named, or the month's last if none was named.
    pub fn railway_hauls_water(&self, data: &Data) -> bool {
        if !self.modules.logistics_game {
            return false;
        }
        let now = (self.clock.game_turn, self.clock.stage);
        let month = self.month_of(data, now.0);
        match self.logistics.sea.water_stage {
            Some((turn, stage)) if self.month_of(data, turn) == month => (turn, stage) == now,
            _ => {
                let last_turn = self.month_of(data, now.0.saturating_add(1)) != month;
                last_turn && GameTime::new(now.0, now.1).opstage == 3
            }
        }
    }

    /// `Order::RailWater`: this OpStage is the month's water run (54.34).
    pub(crate) fn rail_water(&mut self, data: &Data, player: Side) -> Result<Vec<Event>, Illegal> {
        let case = "54.34";
        self.rail_phase(player)?;
        let month = self.month_of(data, self.clock.game_turn);
        if let Some((turn, _)) = self.logistics.sea.water_stage
            && self.month_of(data, turn) == month
        {
            return Err(Illegal::new(
                case,
                "this month's water run is named already",
            ));
        }
        if !self.rail_runs.is_empty() || !self.logistics.sea.freight.is_empty() {
            return Err(Illegal::new(case, "the line has been used this OpStage"));
        }
        self.logistics.sea.water_stage = Some((self.clock.game_turn, self.clock.stage));
        Ok(vec![Event::RailwayHaulsWater { side: Side::Cw }])
    }

    fn rail_phase(&self, player: Side) -> Result<(), Illegal> {
        if !self.modules.logistics_game {
            return Err(Illegal::new(
                "54.31",
                "the Logistics Game is not being played",
            ));
        }
        if player != Side::Cw
            || self.clock.phase != Phase::Rail
            || self.phasing() != Some(Side::Cw)
            || self.pending.is_some()
        {
            return Err(Illegal::new(
                "54.31",
                "the railway runs in the Commonwealth's phase J",
            ));
        }
        Ok(())
    }

    /// The railway hexes supplies may be railed between now.
    pub fn railhead_hexes(&self, data: &Data) -> Vec<HexId> {
        let line = self.railway(data);
        line.into_iter()
            .filter(|h| self.holder(h) != Some(Side::Axis))
            .collect()
    }

    /// `Order::RailSupplies` (54.3x): from a dump or the base on the line
    /// into a dump at another hex of it.
    pub(crate) fn rail_supplies(
        &mut self,
        data: &Data,
        player: Side,
        from: &HexId,
        to: &HexId,
        supply: Supply,
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        self.rail_phase(player)?;
        if self.railway_hauls_water(data) {
            return Err(Illegal::new(
                "54.34",
                "the line is hauling water this OpStage",
            ));
        }
        if supply == Supply::Water {
            return Err(Illegal::new(
                "54.33",
                "water needs no trains: the line is its own pipeline",
            ));
        }
        let line = self.railway(data);
        let (Some(a), Some(b)) = (
            line.iter().position(|h| h == from),
            line.iter().position(|h| h == to),
        ) else {
            return Err(Illegal::new("54.31", "both ends must be on the railway"));
        };
        if a == b || points == 0 {
            return Err(Illegal::new("54.35", "nothing to move"));
        }
        let (lo, hi) = (a.min(b), a.max(b));
        if line[lo..=hi]
            .iter()
            .any(|h| self.holder(h) == Some(Side::Axis))
        {
            return Err(Illegal::new("54.31", "the enemy cuts the line"));
        }
        // 41.38: nor does a train pass where bombs have broken it.
        if let Some(air) = &self.air
            && line[lo..=hi].iter().any(|h| air.rail_cut.contains(h))
        {
            return Err(Illegal::new("54.31", "bombing has cut the line"));
        }
        let way = if b > a { RailWay::East } else { RailWay::West };
        if self.rail_runs.contains(&way) {
            return Err(Illegal::new(
                "54.31",
                format!("units have ridden {way} this stage: not supplies too"),
            ));
        }
        let (kind, used) = self
            .logistics
            .sea
            .freight
            .get(&way)
            .copied()
            .unwrap_or((supply, 0));
        if kind != supply {
            return Err(Illegal::new(
                "54.33",
                format!("the {way} run carries {kind:?}: one kind of supply at a time"),
            ));
        }
        let weight = u64::from(points) * point_weight(data, supply);
        if used + weight > u64::from(RAIL_TONS) * TON {
            return Err(Illegal::new(
                "54.32",
                format!("the line carries {RAIL_TONS} tons a stage each way"),
            ));
        }
        let origin = Location::Hex(from.clone());
        let dest = Location::Hex(to.clone());
        let base = self.is_base(data, Side::Cw, &origin);
        let dumps = self.dumps_at(Side::Cw, &origin);
        if !base && dumps.iter().map(|d| self.available(d, supply)).sum::<u32>() < points {
            return Err(Illegal::new(
                "54.35",
                format!("there is not that much at {from} free to move"),
            ));
        }
        let at_dest = self.dumps_at(Side::Cw, &dest).into_iter().next();
        let held = at_dest
            .as_ref()
            .and_then(|d| self.logistics.dumps.get(d))
            .map_or(0, |s| s.get(supply));
        if !self.is_base(data, Side::Cw, &dest)
            && self
                .dump_capacity(data, &dest, supply)
                .is_some_and(|c| held.saturating_add(points) > c)
        {
            return Err(Illegal::new("54.13", format!("the dump at {to} is full")));
        }
        if base {
            *self.ledger_mut(Side::Cw).received.get_mut(supply) += points;
        } else {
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
        }
        if self.is_base(data, Side::Cw, &dest) {
            *self.ledger_mut(Side::Cw).spent.get_mut(supply) += points;
        } else {
            let dump = at_dest.unwrap_or_else(|| self.new_dump(Side::Cw, dest));
            *self
                .logistics
                .dumps
                .entry(dump.clone())
                .or_default()
                .get_mut(supply) += points;
            *self
                .logistics
                .sea
                .railed_in
                .entry(dump)
                .or_default()
                .get_mut(supply) += points;
        }
        self.logistics
            .sea
            .freight
            .insert(way, (supply, used + weight));
        Ok(vec![Event::SupplyRailed {
            side: Side::Cw,
            from: from.clone(),
            to: to.clone(),
            supply,
            points,
        }])
    }

    /// A fresh, empty dump of `side` at `at`.
    pub(crate) fn new_dump(&mut self, side: Side, at: Location) -> PieceId {
        let id = (1..)
            .map(|n| PieceId::supply(side, n))
            .find(|id| !self.pieces.contains_key(id))
            .expect("an unused number");
        self.pieces.insert(
            id.clone(),
            supply_piece(side, PieceKind::Dump, id.clone(), at, None),
        );
        self.logistics.dumps.insert(id.clone(), Default::default());
        id
    }

    /// What may be carried out of a dump now: not what came by rail this
    /// stage (54.35).
    pub(crate) fn available(&self, dump: &PieceId, supply: Supply) -> u32 {
        let held = self.logistics.dumps.get(dump).map_or(0, |s| s.get(supply));
        let fixed = self
            .logistics
            .sea
            .railed_in
            .get(dump)
            .map_or(0, |s| s.get(supply));
        held.saturating_sub(fixed)
    }
}
