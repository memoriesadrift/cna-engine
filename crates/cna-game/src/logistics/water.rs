//! Water (52.x): what units and trucks drink each Operations Stage, where
//! it comes from, what going without costs, and the wells of villages and
//! birs with their depletion and poisoning.
//!
//! Water is deducted as soon as a unit that needs it has it in its hex
//! (R-062). A unit on foot needs its point every stage; vehicles and truck
//! points need theirs only in a stage in which they use CPA.

use super::{Source, Supply};
use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::{GameState, Pending, Weather};
use cna_data::cp::Cp;
use cna_data::map::{HexId, Settlement};
use cna_data::scenario::{OffMapBox, Side};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A village or bir well that something has happened to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Well {
    /// The side that drew it this stage (R-020).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn: Option<Side>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub depleted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub poisoned: bool,
    /// Sides that have failed to poison it this stage (52.16).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub spared: BTreeSet<Side>,
    /// The unit sweetening it this stage (R-021).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweetener: Option<PieceId>,
    /// Sides that have found out it gives nothing (52.14).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub known: BTreeSet<Side>,
}

/// What the Logistics Game keeps about water.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Water {
    /// Units on foot that have had their point this stage (52.41).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub drunk: BTreeSet<PieceId>,
    /// Pieces whose vehicles and trucks have had theirs (52.42).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub wheels: BTreeSet<PieceId>,
    /// Stages running a unit on foot has had none (52.53).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub thirst: BTreeMap<PieceId, u8>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wells: BTreeMap<HexId, Well>,
    /// Whether a stage has been counted, so that its end may be.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// Whether this stage's weather is still to be rolled: nothing is
    /// drunk until it is, hot weather doubling the need (29.35, 52.43).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unrolled: bool,
}

/// The kind of well a hex has, if it is one to be drawn (52.11).
fn well_rows(data: &Data, hex: &HexId) -> Option<[(u32, bool); 6]> {
    match data.map.hex(hex)?.settlement? {
        Settlement::Village => Some(data.logistics.wells.village),
        Settlement::Bir => Some(data.logistics.wells.bir),
        _ => None,
    }
}

fn on_map(p: &Piece) -> bool {
    matches!(p.location, Location::Hex(_))
}

impl GameState {
    /// Whether `side` has water without limit at `at`: a major city, an
    /// oasis, the Tripolitania and Tunisia boxes, the Commonwealth's
    /// base, and its working railroad as a pipeline (52.11, 52.21, 52.3).
    pub(crate) fn unlimited_water(&self, data: &Data, side: Side, at: &Location) -> bool {
        match at {
            Location::Hex(hex) => {
                matches!(
                    data.map.hex(hex).and_then(|h| h.settlement),
                    Some(Settlement::MajorCity | Settlement::Oasis)
                ) || side == Side::Cw && self.is_base(data, side, at)
                    || self.on_pipeline(data, side, hex)
            }
            Location::Box(b) => {
                matches!(b, OffMapBox::Tripoli | OffMapBox::Tunisia)
            }
            _ => false,
        }
    }

    /// An oasis feeds those who sit in it (52.3).
    pub(crate) fn at_oasis(&self, data: &Data, at: &Location) -> bool {
        matches!(at, Location::Hex(h)
            if data.map.hex(h).and_then(|h| h.settlement) == Some(Settlement::Oasis))
    }

    /// Water doubled in hot weather (29.35, 52.43).
    fn thirst_factor(&self) -> u32 {
        if matches!(self.weather, Weather::Hot) {
            2
        } else {
            1
        }
    }

    /// Whether `piece` is a unit that drinks as infantry do (52.41,
    /// R-022): on foot, with strength, and neither vehicle nor gun.
    fn on_foot(&self, data: &Data, piece: &Piece) -> bool {
        matches!(piece.kind, PieceKind::Combat | PieceKind::Hq)
            && piece.toe > 0
            && self.vehicle_points(data, piece) == 0
    }

    /// The TOE points that are vehicles or guns (52.42, R-022).
    fn vehicle_points(&self, data: &Data, piece: &Piece) -> u32 {
        if !matches!(piece.kind, PieceKind::Combat | PieceKind::Hq) {
            return 0;
        }
        let motorcycle = piece
            .nation
            .zip(piece.id_code.as_deref())
            .and_then(|(n, code)| data.chars.row(n, code))
            .is_some_and(|r| r.unit_type.contains("Motorcycle"));
        if motorcycle || self.vehicle_rate(data, piece) > 0 {
            piece.toe
        } else {
            0
        }
    }

    /// Water a unit on foot needs this stage.
    pub(crate) fn foot_water(&self, data: &Data, piece: &Piece) -> u32 {
        if self.commando_supplied(&piece.id) {
            return 0;
        }
        u32::from(self.on_foot(data, piece)) * self.thirst_factor()
    }

    /// Water the piece's vehicles and trucks need in a stage they move.
    pub(crate) fn wheel_water(&self, data: &Data, piece: &Piece) -> u32 {
        if self.commando_supplied(&piece.id) {
            return 0;
        }
        (self.vehicle_points(data, piece) + self.truck_points(&piece.id).total())
            * self.thirst_factor()
    }

    /// What the sources in `id`'s hex hold of water.
    fn water_at_hand(&self, data: &Data, id: &PieceId) -> u32 {
        self.sources(data, id, Supply::Water)
            .iter()
            .fold(0u32, |n, s| {
                n.saturating_add(self.has(id, s, Supply::Water))
            })
    }

    /// Draws `amount` for `id` from its hex, or nothing if it is not all
    /// there.
    fn drink(&mut self, data: &Data, id: &PieceId, amount: u32) -> bool {
        if amount == 0 {
            return true;
        }
        if self.water_at_hand(data, id) < amount {
            return false;
        }
        let side = self.pieces[id].side;
        let mut left = amount;
        for s in self.sources(data, id, Supply::Water) {
            let n = self.has(id, &s, Supply::Water).min(left);
            if n > 0 {
                self.take(id, &s, Supply::Water, n);
                left -= n;
            }
        }
        self.ledger_mut(side).spent.water += amount;
        true
    }

    /// After each order: every unit on foot that has not drunk this
    /// stage and now can, does (R-062).
    pub(crate) fn settle_water(&mut self, data: &Data) {
        if self.logistics.water.unrolled || matches!(self.pending, Some(Pending::SetUp { .. })) {
            return;
        }
        let due: Vec<(PieceId, u32)> = self
            .pieces
            .values()
            .filter(|p| on_map(p) && !self.logistics.water.drunk.contains(&p.id))
            .filter_map(|p| {
                let n = self.foot_water(data, p);
                (n > 0).then(|| (p.id.clone(), n))
            })
            .collect();
        // Drinking moves no piece, so one index serves them all.
        let held = !due.is_empty() && self.hold_index();
        for (id, n) in due {
            if self.drink(data, &id, n) {
                self.logistics.water.drunk.insert(id);
            }
        }
        if held {
            self.drop_index();
        }
    }

    /// Whether a unit on foot has had no water this stage (52.52).
    pub(crate) fn parched(&self, data: &Data, id: &PieceId) -> bool {
        self.modules.logistics_game
            && !self.logistics.water.unrolled
            && self.pieces.get(id).is_some_and(|p| {
                on_map(p)
                    && self.foot_water(data, p) > 0
                    && !self.logistics.water.drunk.contains(id)
            })
    }

    /// Whether the piece's vehicles have no water and none to be had
    /// (52.51).
    pub(crate) fn dry_vehicles(&self, data: &Data, id: &PieceId) -> bool {
        self.modules.logistics_game
            && self.pieces.get(id).is_some_and(|p| {
                on_map(p)
                    && !self.logistics.water.wheels.contains(id)
                    && self.water_at_hand(data, id) < self.wheel_water(data, p)
            })
    }

    /// Whether the unit goes without, for combat (52.51, 52.52).
    pub(crate) fn without_water(&self, data: &Data, id: &PieceId) -> bool {
        self.parched(data, id)
            || (self.dry_vehicles(data, id)
                && self
                    .pieces
                    .get(id)
                    .is_some_and(|p| self.vehicle_points(data, p) > 0))
    }

    /// Whether every mover's vehicles and trucks can have their water,
    /// the hex's shared stocks counted once (52.51). Nothing changes.
    pub(crate) fn check_water_to_move(
        &self,
        data: &Data,
        pieces: &[PieceId],
    ) -> Result<(), Illegal> {
        let mut used: BTreeMap<Source, u32> = BTreeMap::new();
        for id in pieces {
            let p = &self.pieces[id];
            if !on_map(p) || self.logistics.water.wheels.contains(id) {
                continue;
            }
            let mut left = self.wheel_water(data, p);
            for s in self.sources(data, id, Supply::Water) {
                let taken = used.get(&s).copied().unwrap_or(0);
                let n = self
                    .has(id, &s, Supply::Water)
                    .saturating_sub(taken)
                    .min(left);
                if n > 0 {
                    let u = used.entry(s).or_default();
                    *u = u.saturating_add(n);
                    left -= n;
                }
            }
            if left > 0 {
                return Err(Illegal::new(
                    "52.51",
                    format!("{id} has not the water to move, short of it by {left}"),
                ));
            }
        }
        Ok(())
    }

    /// The vehicles and trucks of each piece that has used CPA take their
    /// water, where there is some (52.42).
    pub(crate) fn water_wheels(&mut self, data: &Data, pieces: &[PieceId]) {
        if !self.modules.logistics_game {
            return;
        }
        for id in pieces {
            let p = &self.pieces[id];
            if !on_map(p) || self.logistics.water.wheels.contains(id) {
                continue;
            }
            let n = self.wheel_water(data, p);
            if n > 0 && self.drink(data, id, n) {
                self.logistics.water.wheels.insert(id.clone());
            }
        }
    }

    /// The end of a stage: every unit on foot that went without is counted,
    /// and each stage after the first costs a TOE point (52.53). Then the
    /// new stage's water is owed afresh.
    pub(crate) fn water_new_stage(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.logistics_game {
            return;
        }
        if self.logistics.water.open {
            let foot: Vec<PieceId> = self
                .pieces
                .values()
                .filter(|p| on_map(p) && self.on_foot(data, p))
                .map(|p| p.id.clone())
                .collect();
            for id in foot {
                if self.logistics.water.drunk.contains(&id) {
                    self.logistics.water.thirst.remove(&id);
                    continue;
                }
                let n = self.logistics.water.thirst.entry(id.clone()).or_default();
                *n = n.saturating_add(1);
                if *n >= 2 {
                    events.push(Event::Thirst { piece: id.clone() });
                    self.take_loss(&id, 1, events);
                }
            }
        }
        let w = &mut self.logistics.water;
        w.open = true;
        w.unrolled = true;
        w.drunk.clear();
        w.wheels.clear();
        for well in w.wells.values_mut() {
            well.drawn = None;
            well.spared.clear();
            well.sweetener = None;
        }
    }

    /// A rainstorm fills the depleted wells of the sheets it falls on
    /// (52.15).
    pub(crate) fn rain_on_wells(&mut self, data: &Data) {
        let Weather::Rainstorm { sheets } = &self.weather else {
            return;
        };
        for (hex, well) in &mut self.logistics.water.wells {
            if data.map.hex(hex).is_some_and(|h| sheets.contains(&h.sheet)) && well.depleted {
                well.depleted = false;
                if !well.poisoned {
                    well.known.clear();
                }
            }
        }
    }

    /// The unit that would act on a well, checked for the sequence, the
    /// well and `cost` CP.
    fn at_well(
        &self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        cost: u32,
        case: &'static str,
    ) -> Result<(HexId, [(u32, bool); 6]), Illegal> {
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        let segment = self.clock.phase == Phase::MovementCombat
            && self.clock.segment == Some(Segment::Movement)
            && self.phasing() == Some(player);
        if !(segment || self.clock.phase == Phase::Organisation) || self.pending.is_some() {
            return Err(Illegal::new(
                case,
                "wells are used in phase C or your movement segment",
            ));
        }
        let p = self.own_at(player, piece, case)?;
        if !Self::has_tanks(p) {
            return Err(Illegal::new(case, format!("{piece} cannot work a well")));
        }
        let found = p
            .hex()
            .and_then(|h| well_rows(data, h).map(|rows| (h.clone(), rows)));
        let Some((hex, rows)) = found else {
            return Err(Illegal::new(
                case,
                format!("{piece} is at no village or bir well"),
            ));
        };
        if self.unlimited_water(data, player, &p.location) {
            return Err(Illegal::new(
                case,
                "water here is piped and needs no drawing",
            ));
        }
        if p.cp_spent + Cp::whole(cost) > Cp::whole(self.cpa(p).unwrap_or(0)) {
            return Err(Illegal::new(case, format!("{piece} has not the CP")));
        }
        Ok((hex, rows))
    }

    /// `Order::DrawWater` (52.13): 1 CP and a die. The thirsty in the hex
    /// drink first, then the hex's dump and the drawer's side's trucks
    /// there are filled; what cannot be held runs into the sand.
    pub(crate) fn draw_water(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let (hex, rows) = self.at_well(data, player, piece, 1, "52.13")?;
        let well = self
            .logistics
            .water
            .wells
            .get(&hex)
            .cloned()
            .unwrap_or_default();
        if well.drawn == Some(player) {
            return Err(Illegal::new(
                "52.13",
                "you have drawn that well this stage (R-020)",
            ));
        }
        if well.known.contains(&player) {
            return Err(Illegal::new("52.14", "that well gives nothing"));
        }
        let mut events = Vec::new();
        self.charge(piece, Cp::whole(1), false, &mut events);
        self.water_wheels(data, std::slice::from_ref(piece));
        // Only now does anyone learn it is empty or foul (52.14).
        if well.depleted || well.poisoned || well.drawn.is_some() {
            let w = self.logistics.water.wells.entry(hex.clone()).or_default();
            if well.depleted || well.poisoned {
                w.known.insert(player);
            }
            events.push(Event::WellDrawn {
                piece: piece.clone(),
                hex,
                points: 0,
            });
            return Ok(events);
        }
        let (points, check) = rows[usize::from(self.rng.d6() - 1)];
        let depleted = check && self.rng.d6() == data.logistics.wells.depleted_on;
        let w = self.logistics.water.wells.entry(hex.clone()).or_default();
        w.drawn = Some(player);
        w.depleted = depleted;
        events.push(Event::WellDrawn {
            piece: piece.clone(),
            hex: hex.clone(),
            points,
        });
        self.share_water(data, player, piece, &hex, points);
        Ok(events)
    }

    /// Puts `points` of new water where it is wanted in `hex`.
    fn share_water(&mut self, data: &Data, side: Side, drawer: &PieceId, hex: &HexId, points: u32) {
        let at = Location::Hex(hex.clone());
        let mut left = points;
        let mut here: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| p.side == side && p.location == at && Self::has_tanks(p))
            .map(|p| p.id.clone())
            .collect();
        here.sort_by_key(|id| (id != drawer, id.clone()));
        let mut used = 0;
        // Those on foot, then whatever has wheels.
        for wheels in [false, true] {
            for id in &here {
                let p = &self.pieces[id];
                let (need, done) = if wheels {
                    (self.wheel_water(data, p), &self.logistics.water.wheels)
                } else {
                    (self.foot_water(data, p), &self.logistics.water.drunk)
                };
                if need == 0 || need > left || done.contains(id) {
                    continue;
                }
                left -= need;
                used += need;
                let set = if wheels {
                    &mut self.logistics.water.wheels
                } else {
                    &mut self.logistics.water.drunk
                };
                set.insert(id.clone());
            }
        }
        self.ledger_mut(side).received.water += used;
        self.ledger_mut(side).spent.water += used;
        let mut kept = 0;
        for dump in self.dumps_at(side, &at) {
            let held = self.logistics.dumps[&dump].water;
            let room = self
                .dump_capacity(data, &at, Supply::Water)
                .map_or(u32::MAX, |c| c.saturating_sub(held));
            let n = room.min(left);
            self.logistics.dumps.get_mut(&dump).expect("a dump").water += n;
            left -= n;
            kept += n;
        }
        for id in &here {
            if left == 0 || !self.logistics.lots.contains_key(id) {
                continue;
            }
            let mut pool = super::Stock {
                water: left,
                ..Default::default()
            };
            let taken = self.take_aboard(data, id, &mut pool);
            left -= taken.water;
            kept += taken.water;
        }
        self.ledger_mut(side).received.water += kept;
    }

    /// `Order::PoisonWell` (52.16): 1 CP, a die; after a failure that side
    /// may not try the well again this stage.
    pub(crate) fn poison_well(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let rule = data.logistics.wells.poison;
        let (hex, _) = self.at_well(data, player, piece, rule.cp, "52.16")?;
        let well = self
            .logistics
            .water
            .wells
            .get(&hex)
            .cloned()
            .unwrap_or_default();
        if well.spared.contains(&player) {
            return Err(Illegal::new(
                "52.16",
                "no more attempts on that well this stage",
            ));
        }
        if well.poisoned && well.known.contains(&player) {
            return Err(Illegal::new("52.16", "that well is foul already"));
        }
        let mut events = Vec::new();
        self.charge(piece, Cp::whole(rule.cp), false, &mut events);
        self.water_wheels(data, std::slice::from_ref(piece));
        let success = self.rng.d6() <= rule.success_up_to;
        let w = self.logistics.water.wells.entry(hex.clone()).or_default();
        if success {
            w.poisoned = true;
            w.known.insert(player);
        } else {
            w.spared.insert(player);
        }
        events.push(Event::WellPoisoned {
            piece: piece.clone(),
            hex,
            success,
        });
        Ok(events)
    }

    /// `Order::SweetenWell` (52.17): 5 CP an attempt, 1 to 3 on a die; one
    /// unit to a well in a stage (R-021).
    pub(crate) fn sweeten_well(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let rule = data.logistics.wells.sweeten;
        let (hex, _) = self.at_well(data, player, piece, rule.cp, "52.17")?;
        let well = self
            .logistics
            .water
            .wells
            .get(&hex)
            .cloned()
            .unwrap_or_default();
        if !(well.poisoned && well.known.contains(&player)) {
            return Err(Illegal::new("52.17", "you know of no poison in that well"));
        }
        if well.sweetener.as_ref().is_some_and(|s| s != piece) {
            return Err(Illegal::new(
                "52.17",
                "another unit is at that well this stage (R-021)",
            ));
        }
        let mut events = Vec::new();
        self.charge(piece, Cp::whole(rule.cp), false, &mut events);
        self.water_wheels(data, std::slice::from_ref(piece));
        let success = self.rng.d6() <= rule.success_up_to;
        let w = self.logistics.water.wells.get_mut(&hex).expect("poisoned");
        w.sweetener = Some(piece.clone());
        if success {
            w.poisoned = false;
            if !w.depleted {
                w.known.clear();
            }
        }
        events.push(Event::WellSweetened {
            piece: piece.clone(),
            hex,
            success,
        });
        Ok(events)
    }
}

/// Keeps to each viewer its own water and what it has found out about the
/// wells.
pub(super) fn redact(
    water: &mut serde_json::Value,
    enemy_piece: &dyn Fn(&str) -> bool,
    enemies: &[String],
) {
    let Some(w) = water.as_object_mut() else {
        return;
    };
    for key in ["drunk", "wheels"] {
        if let Some(a) = w.get_mut(key).and_then(|a| a.as_array_mut()) {
            a.retain(|id| !id.as_str().is_some_and(enemy_piece));
        }
    }
    if let Some(m) = w.get_mut("thirst").and_then(|m| m.as_object_mut()) {
        m.retain(|id, _| !enemy_piece(id));
    }
    let Some(wells) = w.get_mut("wells").and_then(|m| m.as_object_mut()) else {
        return;
    };
    let mine = |s: &serde_json::Value| s.as_str().is_some_and(|s| !enemies.iter().any(|e| e == s));
    wells.retain(|_, well| {
        well.get("known")
            .and_then(|k| k.as_array())
            .is_some_and(|k| k.iter().any(mine))
    });
    for well in wells.values_mut().filter_map(|v| v.as_object_mut()) {
        well.retain(|k, _| matches!(k.as_str(), "depleted" | "poisoned" | "known"));
        if let Some(k) = well.get_mut("known").and_then(|k| k.as_array_mut()) {
            k.retain(mine);
        }
    }
}
