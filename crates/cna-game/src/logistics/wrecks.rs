//! Trucks off the road for good or for a while: breakdown (21.2x–21.5x,
//! with 54.2's ratings), abandonment in salt marsh (53.3x), field repair
//! (22.23) and capture, with a unit or on their own.

use super::{Lot, SUPPLIES, Stock, Supply, TruckPoints};
use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::setup::supply_piece;
use crate::state::{GameState, Weather};
use cna_data::cp::Cp;
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use cna_rules::movement::Step;
use serde::{Deserialize, Serialize};

/// The Breakdown Adjustment Rating of every truck class, two columns left
/// (54.2).
const TRUCK_BAR: i32 = -2;
/// CP to shift a broken truck's load to a working one (21.45).
const SHIFT_LOAD_CP: u32 = 2;
/// CP each to recover abandoned trucks (53.32).
const RECOVER_CP: u32 = 10;

/// Truck points standing in a hex with no crew able to move them: broken
/// down, or abandoned in a salt marsh. What they carry stays with them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruckWreck {
    pub side: Side,
    pub trucks: TruckPoints,
    #[serde(default, skip_serializing_if = "Stock::is_empty")]
    pub cargo: Stock,
    /// Fuel in their tanks.
    #[serde(default, skip_serializing_if = "crate::breakdown::is_zero")]
    pub tanks: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub abandoned: bool,
}

/// Trucks of one class group in one piece, to be checked together.
struct Group {
    piece: PieceId,
    light: bool,
    points: u32,
}

/// `n` of the medium and heavy points lost, spread over the two as evenly
/// as they come (21.36).
pub(crate) fn spread(have: TruckPoints, n: u32) -> TruckPoints {
    let both = have.medium.saturating_add(have.heavy);
    let n = n.min(both);
    let heavy = ((n * have.heavy + both / 2) / both.max(1)).min(have.heavy);
    TruckPoints {
        light: 0,
        heavy,
        medium: (n - heavy).min(have.medium),
    }
}

impl GameState {
    /// The truck points' share of a step's breakdown points (21.2x), and
    /// the light trucks' extra off the road (54.2 note). Trucks that
    /// enter a salt marsh off road and track are left there (53.31).
    pub(crate) fn collect_truck_breakdown(
        &mut self,
        data: &Data,
        pieces: &[PieceId],
        from: &HexId,
        to: &HexId,
        events: &mut Vec<Event>,
    ) {
        if !self.modules.logistics_game {
            return;
        }
        let (Some(f), Some(t)) = (data.map.hex(from), data.map.hex(to)) else {
            return;
        };
        let built = self.hexside(data, from, to);
        let hexside = built.as_deref();
        let step = Step {
            from: f,
            to: t,
            hexside,
            climbs: hexside.is_some_and(|hs| hs.climbs(from, to)),
            weather: self.weather_at(to),
        };
        let on_way = hexside.is_some_and(|hs| hs.road() || hs.track());
        if t.terrain == Terrain::SaltMarsh && !on_way {
            for id in pieces {
                self.abandon_trucks(data, id, to, events);
            }
        }
        if !self.modules.breakdown {
            return;
        }
        let halves = (cna_rules::breakdown::step_points(&data.terrain, &step) * 2.0).round() as u32;
        let on_road = hexside.is_some_and(|hs| hs.road())
            && step.weather != cna_rules::movement::Weather::Rainstorm;
        // One point for the hex and one for each feature of the hexside.
        let extra = if on_road {
            0
        } else {
            2 * (1 + hexside.map_or(0, |hs| hs.features.iter().filter(|x| crosses(**x)).count()))
        };
        for id in pieces {
            let t = self.truck_points(id);
            if t.total() == 0 {
                continue;
            }
            let p = &self.pieces[id];
            // A motorised unit's own count already has the step.
            let counted = matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
                && self.mobility(data, p).motorised();
            if !counted {
                self.pieces.get_mut(id).expect("listed").breakdown_halves += halves;
            }
            if t.light > 0 && extra > 0 {
                *self.logistics.light_halves.entry(id.clone()).or_default() += extra as u32;
            }
        }
    }

    /// 53.31: medium and heavy trucks in a salt marsh off road and track
    /// stay there; light trucks may go (8.44).
    fn abandon_trucks(&mut self, data: &Data, id: &PieceId, at: &HexId, events: &mut Vec<Event>) {
        let have = self.truck_points(id);
        let gone = TruckPoints { light: 0, ..have };
        if gone.total() == 0 {
            return;
        }
        let side = self.pieces[id].side;
        let tanks = self.strip_trucks(data, id, gone);
        let cargo = self.overflow(data, id, events);
        self.put_wreck(
            at,
            TruckWreck {
                side,
                trucks: gone,
                cargo,
                tanks,
                abandoned: true,
            },
        );
        events.push(Event::TrucksAbandoned {
            piece: id.clone(),
            hex: at.clone(),
            trucks: gone,
        });
        self.after_trucks_left(id);
        self.mark_convoy_cpa(data, id);
    }

    /// Takes `gone` out of `id`'s trucks, returning the share of the fuel
    /// in the tanks that goes with them. The load is the caller's to move.
    fn strip_trucks(&mut self, data: &Data, id: &PieceId, gone: TruckPoints) -> u32 {
        let rows = data.logistics.trucks;
        let tank = |t: TruckPoints| {
            t.light * rows.light.fuel_capacity
                + t.medium * rows.medium.fuel_capacity
                + t.heavy * rows.heavy.fuel_capacity
        };
        let before = self.truck_points(id);
        // The tanks hold the unit's own vehicles' fuel too.
        let whole = self.capacity_of(data, id).0;
        let lot = self.logistics.lots.entry(id.clone()).or_default();
        lot.trucks = TruckPoints {
            light: before.light - gone.light,
            medium: before.medium - gone.medium,
            heavy: before.heavy - gone.heavy,
        };
        let held = self.logistics.held.entry(id.clone()).or_default();
        let share = (u64::from(held.fuel) * u64::from(tank(gone)))
            .checked_div(u64::from(whole))
            .map_or(0, |v| v as u32);
        held.fuel -= share;
        share
    }

    /// A lot left without trucks or load is dropped, and a convoy left
    /// without trucks leaves the map.
    fn after_trucks_left(&mut self, id: &PieceId) {
        let empty = self
            .logistics
            .lots
            .get(id)
            .is_some_and(|l| l.trucks.total() == 0 && l.cargo.is_empty());
        if !empty {
            return;
        }
        self.logistics.lots.remove(id);
        if self.pieces[id].kind == PieceKind::Convoy {
            self.pieces.get_mut(id).expect("listed").location = Location::Eliminated;
        }
    }

    fn put_wreck(&mut self, hex: &HexId, wreck: TruckWreck) {
        let here = self.logistics.wrecks.entry(hex.clone()).or_default();
        match here
            .iter_mut()
            .find(|w| w.side == wreck.side && w.abandoned == wreck.abandoned)
        {
            Some(w) => {
                w.trucks.add(wreck.trucks);
                w.cargo.add(wreck.cargo);
                w.tanks += wreck.tanks;
            }
            None => here.push(wreck),
        }
    }

    /// A stack stops: its trucks check for breakdown (21.2x, 21.3x), those
    /// reading the same column together, the losses spread over them
    /// (21.34–21.36). Their load stays with them unless working trucks of
    /// the stack have room (21.43, 21.45), and near the enemy half stays
    /// where the move began (21.41).
    pub(crate) fn check_truck_breakdown(
        &mut self,
        data: &Data,
        pieces: &[PieceId],
        storm: bool,
        start: &HexId,
        events: &mut Vec<Event>,
    ) {
        use cna_rules::breakdown::{column, losses, percent, weather_shift};
        if !self.modules.logistics_game || !self.modules.breakdown {
            return;
        }
        let t = &data.breakdown;
        let shift = TRUCK_BAR + weather_shift(matches!(self.weather, Weather::Hot), storm);
        // By the column read.
        let mut columns: std::collections::BTreeMap<usize, Vec<Group>> = Default::default();
        for id in pieces {
            let p = &self.pieces[id];
            if p.hex().is_none() {
                continue;
            }
            let trucks = self.truck_points(id);
            let halves = p.breakdown_halves;
            let extra = self.logistics.light_halves.get(id).copied().unwrap_or(0);
            let mut checked = self.logistics.checked.get(id).copied().unwrap_or_default();
            for (light, count, halves, last) in [
                (false, trucks.medium + trucks.heavy, halves, &mut checked.0),
                (true, trucks.light, halves + extra, &mut checked.1),
            ] {
                if count == 0 {
                    continue;
                }
                let points = f64::from(halves) / 2.0;
                let Some(band) = t.band_index(points.ceil() as u32) else {
                    continue;
                };
                // A new check only past the column of the last (21.26).
                if band == 0 || band <= usize::from(*last) {
                    continue;
                }
                *last = band as u8;
                if let Some(col) = column(t, points, shift) {
                    columns.entry(col).or_default().push(Group {
                        piece: id.clone(),
                        light,
                        points: count,
                    });
                }
            }
            if checked != (0, 0) {
                self.logistics.checked.insert(id.clone(), checked);
            }
        }
        for (col, mut groups) in columns {
            let total: u32 = groups.iter().map(|g| g.points).sum();
            let reading = self.rng.d6() * 10 + self.rng.d6();
            let pct = percent(t, col, reading);
            let n = losses(total, pct);
            // One at a time from whichever group has most left (21.36).
            let mut gone: Vec<u32> = vec![0; groups.len()];
            for _ in 0..n.min(total) {
                let i = (0..groups.len())
                    .max_by_key(|i| (groups[*i].points, std::cmp::Reverse(*i)))
                    .expect("a group");
                groups[i].points -= 1;
                gone[i] += 1;
            }
            for (g, n) in groups.iter().zip(gone) {
                self.break_down(data, pieces, g, n, reading, pct, start, events);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn break_down(
        &mut self,
        data: &Data,
        stack: &[PieceId],
        group: &Group,
        n: u32,
        reading: u8,
        pct: u32,
        start: &HexId,
        events: &mut Vec<Event>,
    ) {
        let id = &group.piece;
        let have = self.truck_points(id);
        let gone = if group.light {
            TruckPoints {
                light: n.min(have.light),
                ..Default::default()
            }
        } else {
            spread(have, n)
        };
        let p = &self.pieces[id];
        let (side, Some(stop)) = (p.side, p.hex().cloned()) else {
            return;
        };
        events.push(Event::TrucksBrokeDown {
            piece: id.clone(),
            reading,
            percent: pct,
            trucks: gone,
        });
        if gone.total() == 0 {
            return;
        }
        let near = self.began_near_the_enemy(data, start, side);
        let mut tanks = self.strip_trucks(data, id, gone);
        let mut cargo = self.overflow(data, id, events);
        // Working trucks of the stack with room take it over (21.43), at
        // the cost of loading it (21.45).
        for other in stack {
            if cargo.is_empty() || other == id {
                continue;
            }
            let p = &self.pieces[other];
            let cpa = self.cpa(p).unwrap_or(0);
            if p.side != side
                || p.hex() != Some(&stop)
                || p.cp_spent + Cp::whole(SHIFT_LOAD_CP) > Cp::whole(cpa)
                || self.truck_points(other).total() == 0
            {
                continue;
            }
            let taken = self.take_aboard(data, other, &mut cargo);
            if !taken.is_empty() {
                self.charge(other, Cp::whole(SHIFT_LOAD_CP), false, events);
            }
        }
        // Near the enemy half stays where the move began (21.41).
        if near && *start != stop {
            let half = TruckPoints {
                light: gone.light.div_ceil(2),
                medium: gone.medium.div_ceil(2),
                heavy: gone.heavy.div_ceil(2),
            };
            let mut back = Stock::default();
            for s in SUPPLIES {
                *back.get_mut(s) = cargo.get(s).div_ceil(2);
                *cargo.get_mut(s) -= back.get(s);
            }
            let back_tanks = tanks.div_ceil(2);
            tanks -= back_tanks;
            self.put_wreck(
                start,
                TruckWreck {
                    side,
                    trucks: half,
                    cargo: back,
                    tanks: back_tanks,
                    abandoned: false,
                },
            );
            let rest = TruckPoints {
                light: gone.light - half.light,
                medium: gone.medium - half.medium,
                heavy: gone.heavy - half.heavy,
            };
            if rest.total() > 0 || !cargo.is_empty() || tanks > 0 {
                self.put_wreck(
                    &stop,
                    TruckWreck {
                        side,
                        trucks: rest,
                        cargo,
                        tanks,
                        abandoned: false,
                    },
                );
            }
        } else {
            self.put_wreck(
                &stop,
                TruckWreck {
                    side,
                    trucks: gone,
                    cargo,
                    tanks,
                    abandoned: false,
                },
            );
        }
        self.after_trucks_left(id);
        self.mark_convoy_cpa(data, id);
    }

    /// Takes off `id`'s trucks what they can no longer carry, each kind in
    /// proportion, and returns it.
    pub(crate) fn overflow(&mut self, data: &Data, id: &PieceId, events: &mut Vec<Event>) -> Stock {
        // The men walk before any of the load is left behind (21.43).
        self.drop_short_riders(data, id, events);
        let load = self
            .logistics
            .lots
            .get(id)
            .map_or_else(Stock::default, |l| l.cargo);
        if load.is_empty() || self.cargo_fits(data, id, load) {
            return Stock::default();
        }
        // The share of the load that fits, found by halving.
        let at = |k: u32| {
            let mut s = Stock::default();
            for kind in SUPPLIES {
                *s.get_mut(kind) = (u64::from(load.get(kind)) * u64::from(k) / 1000) as u32;
            }
            s
        };
        let (mut lo, mut hi) = (0u32, 1000u32);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.cargo_fits(data, id, at(mid)) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let keep = at(lo);
        let mut over = Stock::default();
        for kind in SUPPLIES {
            *over.get_mut(kind) = load.get(kind) - keep.get(kind);
        }
        self.logistics.lots.get_mut(id).expect("a lot").cargo = keep;
        over
    }

    /// Loads as much of `from` onto `id`'s trucks as they can take.
    pub(crate) fn take_aboard(&mut self, data: &Data, id: &PieceId, from: &mut Stock) -> Stock {
        let mut taken = Stock::default();
        for s in SUPPLIES {
            let load = self
                .logistics
                .lots
                .get(id)
                .map_or_else(Stock::default, |l| l.cargo);
            let (mut lo, mut hi) = (0u32, from.get(s));
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                let mut with = load;
                *with.get_mut(s) += mid;
                if self.cargo_fits(data, id, with) {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            if lo > 0 {
                *self
                    .logistics
                    .lots
                    .entry(id.clone())
                    .or_default()
                    .cargo
                    .get_mut(s) += lo;
                *from.get_mut(s) -= lo;
                *taken.get_mut(s) += lo;
            }
        }
        taken
    }

    /// Trucks of `side` come into the world at `hex` with a load and fuel:
    /// they join a convoy standing there, or make one.
    fn form_convoy(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        lot: Lot,
        fuel: u32,
    ) -> PieceId {
        let at = Location::Hex(hex.clone());
        let id = self
            .pieces
            .values()
            .find(|p| p.side == side && p.kind == PieceKind::Convoy && p.location == at)
            .map(|p| p.id.clone())
            .unwrap_or_else(|| {
                let id = self.next_supply_id(side);
                self.pieces.insert(
                    id.clone(),
                    supply_piece(side, PieceKind::Convoy, id.clone(), at, None),
                );
                id
            });
        let target = self.logistics.lots.entry(id.clone()).or_default();
        target.trucks.add(lot.trucks);
        target.cargo.add(lot.cargo);
        self.logistics.held.entry(id.clone()).or_default().fuel += fuel;
        self.mark_convoy_cpa(data, &id);
        id
    }

    /// Where the phasing player may roll for broken trucks (22.23).
    pub fn truck_repairs(&self, data: &Data) -> Vec<(HexId, TruckPoints)> {
        let Some(side) = self.phasing() else {
            return Vec::new();
        };
        if !self.modules.logistics_game || !self.modules.breakdown {
            return Vec::new();
        }
        self.logistics
            .wrecks
            .iter()
            .filter(|(hex, _)| {
                !self
                    .logistics
                    .repair_rolled
                    .contains(&(side, (*hex).clone()))
                    && self.field_repair_bar(data, side, hex).is_none()
            })
            .filter_map(|(hex, here)| {
                here.iter()
                    .find(|w| w.side == side && !w.abandoned && w.trucks.total() > 0)
                    .map(|w| (hex.clone(), w.trucks))
            })
            .collect()
    }

    /// `Order::RepairTrucks` (22.23): one die for a hex's broken trucks;
    /// those repaired drive off with their share of the load.
    pub(crate) fn repair_trucks(
        &mut self,
        data: &Data,
        player: Side,
        hex: &HexId,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "22.23";
        if !self.modules.logistics_game
            || !self.modules.breakdown
            || self.clock.phase != Phase::Repair
        {
            return Err(Illegal::new(case, "trucks are repaired in phase K"));
        }
        if self.phasing() != Some(player) {
            return Err(Illegal::new(case, "only the phasing player repairs"));
        }
        if !self.truck_repairs(data).iter().any(|(h, _)| h == hex) {
            return Err(Illegal::new(
                case,
                format!("no broken truck of yours may be repaired at {hex} now"),
            ));
        }
        self.logistics.repair_rolled.insert((player, hex.clone()));
        let die = self.rng.d6();
        // The chart's figure counts light or medium points; two of them
        // are worth one heavy.
        let worth = data
            .vehicle_repair
            .row(die)
            .and_then(|r| r.field_truck)
            .unwrap_or(0);
        let w = self
            .logistics
            .wrecks
            .get_mut(hex)
            .and_then(|v| v.iter_mut().find(|w| w.side == player && !w.abandoned))
            .expect("listed");
        let whole = w.trucks;
        let mut done = TruckPoints::default();
        if worth >= 2 && w.trucks.heavy > 0 {
            done.heavy = 1;
        } else {
            done.medium = worth.min(w.trucks.medium);
            done.light = (worth - done.medium).min(w.trucks.light);
        }
        w.trucks = TruckPoints {
            light: whole.light - done.light,
            medium: whole.medium - done.medium,
            heavy: whole.heavy - done.heavy,
        };
        let mut events = vec![
            Event::DieRolled {
                purpose: format!("truck repair at {hex}"),
                value: die,
            },
            Event::TrucksRepaired {
                side: player,
                hex: hex.clone(),
                trucks: done,
            },
        ];
        if done.total() > 0 {
            // Their share of what stood there, by number of points.
            let part =
                |n: u32| (u64::from(n) * u64::from(done.total()) / u64::from(whole.total())) as u32;
            let mut cargo = Stock::default();
            for s in SUPPLIES {
                *cargo.get_mut(s) = part(w.cargo.get(s));
                *w.cargo.get_mut(s) -= cargo.get(s);
            }
            let fuel = part(w.tanks);
            w.tanks -= fuel;
            let id = self.form_convoy(
                data,
                player,
                hex,
                Lot {
                    trucks: done,
                    cargo: Stock::default(),
                },
                fuel,
            );
            let mut left = cargo;
            self.take_aboard(data, &id, &mut left);
            if let Some(w) = self
                .logistics
                .wrecks
                .get_mut(hex)
                .and_then(|v| v.iter_mut().find(|w| w.side == player && !w.abandoned))
            {
                w.cargo.add(left);
            }
            events.push(Event::TrucksMoved {
                from: id.clone(),
                to: id,
                trucks: done,
                cargo,
            });
        }
        self.tidy_wrecks();
        Ok(events)
    }

    /// Drops emptied entries.
    fn tidy_wrecks(&mut self) {
        for here in self.logistics.wrecks.values_mut() {
            here.retain(|w| w.trucks.total() > 0 || !w.cargo.is_empty() || w.tanks > 0);
        }
        self.logistics.wrecks.retain(|_, v| !v.is_empty());
    }

    /// `Order::RecoverTrucks` (53.32): an engineer unit next to abandoned
    /// trucks takes them on as its own, 10 CP.
    pub(crate) fn recover_trucks(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        hex: &HexId,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "53.32";
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        let segment = self.clock.phase == Phase::MovementCombat
            && self.clock.segment == Some(Segment::Movement)
            && self.phasing() == Some(player);
        if !(segment || self.clock.phase == Phase::Organisation) || self.pending.is_some() {
            return Err(Illegal::new(
                case,
                "trucks are recovered in phase C or your movement segment",
            ));
        }
        let p = self.own_at(player, piece, case)?;
        if !self.engineer_capable(data, p) {
            return Err(Illegal::new(
                case,
                format!("{piece} has no engineering capability"),
            ));
        }
        let Some(from) = p.hex().cloned() else {
            return Err(Illegal::new(case, format!("{piece} is not on the map")));
        };
        if !data.map.adjacent(&from, hex)
            || data
                .map
                .hex(&from)
                .is_none_or(|h| h.terrain == Terrain::SaltMarsh)
        {
            return Err(Illegal::new(
                case,
                format!("{piece} is not next to {hex} on firm ground"),
            ));
        }
        if self.next_to_enemy_combat_unit(data, &from, player)
            || self.next_to_enemy_combat_unit(data, hex, player)
        {
            return Err(Illegal::new(case, "the enemy is next to them"));
        }
        let cost = Cp::whole(RECOVER_CP);
        if p.cp_spent + cost > Cp::whole(self.cpa(p).unwrap_or(0)) {
            return Err(Illegal::new(case, format!("{piece} has not the CP")));
        }
        let Some(i) = self
            .logistics
            .wrecks
            .get(hex)
            .and_then(|v| v.iter().position(|w| w.abandoned))
        else {
            return Err(Illegal::new(
                case,
                format!("nothing abandoned lies at {hex}"),
            ));
        };
        let w = self
            .logistics
            .wrecks
            .get_mut(hex)
            .expect("listed")
            .remove(i);
        let mut events = Vec::new();
        self.charge(piece, cost, false, &mut events);
        let mut all = w.cargo;
        all.fuel += w.tanks;
        self.captured_load(w.side, player, all);
        let mut cargo = if w.side == player {
            w.cargo
        } else {
            enemy_share(w.cargo)
        };
        let lot = self.logistics.lots.entry(piece.clone()).or_default();
        lot.trucks.add(w.trucks);
        let aboard = self.take_aboard(data, piece, &mut cargo);
        self.logistics.held.entry(piece.clone()).or_default().fuel += w.tanks;
        self.ledger_mut(player).lost.add(cargo);
        events.push(Event::TrucksRecovered {
            piece: piece.clone(),
            hex: hex.clone(),
            trucks: w.trucks,
            cargo: aboard,
        });
        self.tidy_wrecks();
        Ok(events)
    }

    /// Enters in the books a load passing from `from` to `to`: a captor
    /// keeps a third of the ammunition and half the stores (50.16, 51.16,
    /// R-051).
    fn captured_load(&mut self, from: Side, to: Side, load: Stock) {
        if from == to {
            return;
        }
        let kept = enemy_share(load);
        let mut lost = Stock::default();
        for s in SUPPLIES {
            *lost.get_mut(s) = load.get(s) - kept.get(s);
        }
        self.ledger_mut(from).surrendered.add(kept);
        self.ledger_mut(from).lost.add(lost);
        self.ledger_mut(to).captured.add(kept);
    }

    /// 21.5x: a battalion or bigger moving next to broken trucks takes
    /// them, unless friends stand with them or an enemy zone covers them.
    pub(crate) fn capture_truck_wrecks(
        &mut self,
        data: &Data,
        pieces: &[PieceId],
        at: &HexId,
        events: &mut Vec<Event>,
    ) {
        if !self.modules.logistics_game || self.logistics.wrecks.is_empty() {
            return;
        }
        let Some((side, _)) = self.captor(pieces) else {
            return;
        };
        let mut hexes = data.map.neighbours(at);
        hexes.push(at.clone());
        for hex in hexes {
            // Adjacent through terrain that can be passed (21.54).
            if hex != *at && self.captor_across(data, pieces, at, &hex).is_none() {
                continue;
            }
            let Some(i) = self.logistics.wrecks.get(&hex).and_then(|v| {
                v.iter()
                    .position(|w| w.side != side && !w.abandoned && w.trucks.total() > 0)
            }) else {
                continue;
            };
            let guarded = self.pieces.values().any(|p| {
                p.side != side
                    && p.hex() == Some(&hex)
                    && matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
            });
            if guarded || self.zoc_at(data, &hex, side) != crate::zoc::Zoc::Clear {
                continue;
            }
            let mut w = self
                .logistics
                .wrecks
                .get_mut(&hex)
                .expect("listed")
                .remove(i);
            let mut all = w.cargo;
            all.fuel += w.tanks;
            self.captured_load(w.side, side, all);
            w.cargo = enemy_share(w.cargo);
            w.side = side;
            events.push(Event::TruckWrecksCaptured {
                side,
                hex: hex.clone(),
                trucks: w.trucks,
            });
            self.put_wreck(&hex, w);
        }
    }

    /// Voluntary surrender's attempt on the trucks (17.56): a die less
    /// one, in fifths, of each unit's trucks, rounded down.
    pub(crate) fn destroy_trucks(
        &mut self,
        data: &Data,
        units: &[PieceId],
        events: &mut Vec<Event>,
    ) {
        let all: u32 = units.iter().map(|id| self.truck_points(id).total()).sum();
        if !self.modules.logistics_game || all == 0 {
            return;
        }
        let die = self.rng.d6();
        events.push(Event::DieRolled {
            purpose: "destroying trucks before surrender".into(),
            value: die,
        });
        let mut left = all * u32::from(die - 1) / 5;
        for id in units {
            let have = self.truck_points(id);
            let heavy = left.min(have.heavy);
            let medium = (left - heavy).min(have.medium);
            let light = (left - heavy - medium).min(have.light);
            let gone = TruckPoints {
                light,
                medium,
                heavy,
            };
            if gone.total() == 0 {
                continue;
            }
            left -= gone.total();
            let side = self.pieces[id].side;
            let mut lost = Stock {
                fuel: self.strip_trucks(data, id, gone),
                ..Stock::default()
            };
            // What the trucks that are left can carry stays aboard.
            lost.add(self.overflow(data, id, events));
            self.ledger_mut(side).lost.add(lost);
            self.after_trucks_left(id);
        }
    }

    /// Truck points that leave the game with a withdrawal (R-157). Their
    /// tanks, and what the trucks left cannot carry, leave the books.
    pub(crate) fn withdraw_trucks(
        &mut self,
        data: &Data,
        id: &PieceId,
        gone: TruckPoints,
        events: &mut Vec<Event>,
    ) {
        let side = self.pieces[id].side;
        let mut lost = Stock {
            fuel: self.strip_trucks(data, id, gone),
            ..Stock::default()
        };
        lost.add(self.overflow(data, id, events));
        self.ledger_mut(side).lost.add(lost);
        if !lost.is_empty() {
            events.push(Event::SupplyLost {
                piece: id.clone(),
                stock: lost,
            });
        }
        self.after_trucks_left(id);
    }

    /// The first-line trucks of a unit that is leaving, over what went
    /// with it, stay where it stood as a convoy, with their load.
    pub(crate) fn leave_trucks_behind(
        &mut self,
        data: &Data,
        id: &PieceId,
        events: &mut Vec<Event>,
    ) {
        let trucks = self.truck_points(id);
        let Some(hex) = self.pieces[id].hex().cloned() else {
            return;
        };
        if trucks.total() == 0 {
            return;
        }
        let side = self.pieces[id].side;
        let fuel = self.strip_trucks(data, id, trucks);
        let cargo = self
            .logistics
            .lots
            .remove(id)
            .map_or_else(Stock::default, |l| l.cargo);
        let to = self.form_convoy(data, side, &hex, Lot { trucks, cargo }, fuel);
        events.push(Event::TrucksMoved {
            from: id.clone(),
            to,
            trucks,
            cargo,
        });
    }

    /// A raid's one truck point from a convoy, with what no longer fits
    /// aboard (27.91).
    pub(crate) fn raid_trucks(&mut self, data: &Data, id: &PieceId) {
        let have = self.truck_points(id);
        // 27.58: the raided side chooses, and gives up what it can best
        // spare.
        let light = u32::from(have.light > 0);
        let medium = u32::from(light == 0 && have.medium > 0);
        let heavy = u32::from(light + medium == 0 && have.heavy > 0);
        let gone = TruckPoints {
            light,
            medium,
            heavy,
        };
        let side = self.pieces[id].side;
        let mut lost = Stock {
            fuel: self.strip_trucks(data, id, gone),
            ..Stock::default()
        };
        // Only a convoy is raided, so no one walks.
        lost.add(self.overflow(data, id, &mut Vec::new()));
        self.ledger_mut(side).lost.add(lost);
        self.after_trucks_left(id);
    }

    /// The trucks of units giving themselves up go over to the captor as
    /// a convoy at `at`, with what they carry (32.56, 50.16, 51.16).
    pub(crate) fn capture_trucks_of(
        &mut self,
        data: &Data,
        ids: &[PieceId],
        captor: Side,
        at: &HexId,
        events: &mut Vec<Event>,
    ) {
        if !self.modules.logistics_game {
            return;
        }
        for id in ids {
            if self.pieces[id].side == captor || self.truck_points(id).total() == 0 {
                continue;
            }
            let side = self.pieces[id].side;
            let trucks = self.truck_points(id);
            let fuel = self.strip_trucks(data, id, trucks);
            let load = self
                .logistics
                .lots
                .remove(id)
                .map_or_else(Stock::default, |l| l.cargo);
            let mut all = load;
            all.fuel += fuel;
            self.captured_load(side, captor, all);
            let new = self.form_convoy(
                data,
                captor,
                at,
                Lot {
                    trucks,
                    cargo: enemy_share(load),
                },
                fuel,
            );
            events.push(Event::TrucksCaptured {
                piece: id.clone(),
                by: new,
                trucks,
            });
        }
    }

    /// Everything that stands in `side`'s wrecks.
    pub(crate) fn wrecked_supply(&self, side: Side) -> Stock {
        let mut out = Stock::default();
        for w in self.logistics.wrecks.values().flatten() {
            if w.side == side {
                out.add(w.cargo);
                out.fuel += w.tanks;
            }
        }
        out
    }

    /// Whether any supply of `what` is aboard a broken truck of `side`'s
    /// at `at` (for the view's summary).
    pub fn wrecks_at(&self, at: &HexId) -> &[TruckWreck] {
        self.logistics.wrecks.get(at).map_or(&[], Vec::as_slice)
    }
}

/// What a captor may use of a load (50.16, 51.16, R-051).
pub(super) fn enemy_share(load: Stock) -> Stock {
    let mut kept = load;
    *kept.get_mut(Supply::Ammo) = load.ammo.div_ceil(3);
    *kept.get_mut(Supply::Stores) = load.stores.div_ceil(2);
    kept
}

/// The hexside features a light truck counts crossing (54.2 note).
fn crosses(f: cna_data::map::HexsideFeature) -> bool {
    use cna_data::map::HexsideFeature as F;
    matches!(
        f,
        F::Ridge | F::Slope | F::Escarpment | F::Wadi | F::MajorRiver | F::MinorRiver
    )
}
