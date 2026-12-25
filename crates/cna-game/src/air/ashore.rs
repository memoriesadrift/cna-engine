//! What happens to the air on the ground: SGSUs moving and reacting
//! (35.12, 35.27), units carried by transports (42.3), and barrage and
//! desert raids against air facilities (12.54, 27.53, 27.54, 36.14).

use super::{AirEvent, Condition, Fallback, Mission, Sgsu, mission::Flight};
use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::air::FacilityType;
use cna_data::cp::Cp;
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use cna_rules::movement::Mobility;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// An SGSU is a vehicle costed as a medium truck (35.11, 35.12); its
/// counter's Capability Point Allowance is in no table, so the medium
/// truck's 30 for supplies (54.2) stands in.
const SGSU_CPA: u32 = 30;

/// What a raid on a facility costs a raider (27.53, 27.54).
const FIELD_RAID_CP: u32 = 5;

impl GameState {
    /// The hex an SGSU stands in, if it is on the map.
    pub(crate) fn air_sgsu_hex(&self, g: &Sgsu) -> Option<HexId> {
        g.at.clone().or_else(|| {
            self.air_ref()
                .facilities
                .get(&g.facility)?
                .at
                .hex()
                .cloned()
        })
    }

    /// Every hex an SGSU may drive to from `start`, with what it costs.
    pub(super) fn air_sgsu_reach(
        &self,
        data: &Data,
        side: Side,
        start: &HexId,
    ) -> BTreeMap<HexId, Cp> {
        let blocked = self.trace_blocked(data, side);
        let budget = Cp::whole(SGSU_CPA);
        let mut best = BTreeMap::from([(start.clone(), Cp::ZERO)]);
        let mut queue = BinaryHeap::from([Reverse((Cp::ZERO, start.clone()))]);
        while let Some(Reverse((cost, at))) = queue.pop() {
            if best.get(&at).is_some_and(|b| *b < cost) {
                continue;
            }
            for to in data.map.neighbours(&at) {
                let Some(step) = self.trace_step(data, Mobility::Vehicle, &blocked, &at, &to)
                else {
                    continue;
                };
                let total = cost + step;
                if total <= budget && best.get(&to).is_none_or(|b| total < *b) {
                    best.insert(to.clone(), total);
                    queue.push(Reverse((total, to)));
                }
            }
        }
        best
    }

    /// The friendly facility at `hex` with room for another SGSU (36.12).
    fn air_berth(&self, side: Side, hex: &HexId, sgsu: &str) -> Option<String> {
        let air = self.air_ref();
        air.facilities
            .iter()
            .filter(|(_, f)| f.side == side && f.at.hex() == Some(hex) && f.level > 0)
            .find(|(id, f)| {
                let held = air
                    .sgsus
                    .iter()
                    .filter(|(g, s)| *g != sgsu && &&s.facility == id)
                    .count() as u32;
                held < f.kind.max_capacity()
            })
            .map(|(id, _)| id.clone())
    }

    fn air_place_sgsu(&mut self, side: Side, sgsu: &str, hex: &HexId) {
        let berth = self.air_berth(side, hex, sgsu);
        let g = self.air_mut().sgsus.get_mut(sgsu).expect("listed");
        g.moved = true;
        match berth {
            Some(f) => {
                g.facility = f;
                g.at = None;
            }
            None => {
                g.facility = String::new();
                g.at = Some(hex.clone());
            }
        }
    }

    /// `AirOrder::Fallback`: a crew's standing order for when the enemy
    /// comes (35.12).
    pub(crate) fn air_fallback(
        &mut self,
        data: &Data,
        player: Side,
        sgsu: &str,
        to: Option<&Fallback>,
    ) -> Result<Vec<Event>, Illegal> {
        if let Some(Fallback::To(h)) = to
            && data.map.hex(h).is_none()
        {
            return Err(Illegal::new("35.12", format!("{h} is not on the map")));
        }
        let g = self
            .air_mut()
            .sgsus
            .get_mut(sgsu)
            .filter(|g| g.side == player)
            .ok_or_else(|| Illegal::new("35.12", format!("{sgsu}: no SGSU of yours")))?;
        g.fallback = to.cloned();
        Ok(Vec::new())
    }

    /// `AirOrder::MoveSgsu`: in its side's truck convoy phase, once a
    /// stage, to a hex within its Capability Points (35.12). Its planes
    /// stay until they transfer.
    pub(crate) fn air_move_sgsu(
        &mut self,
        data: &Data,
        player: Side,
        sgsu: &str,
        to: &HexId,
    ) -> Result<Vec<Event>, Illegal> {
        if self.clock.phase != Phase::TruckConvoy
            || self.phasing() != Some(player)
            || self.pending.is_some()
        {
            return Err(Illegal::new(
                "35.12",
                "SGSUs move in their side's truck convoy phase",
            ));
        }
        let g = self
            .air_ref()
            .sgsus
            .get(sgsu)
            .filter(|g| g.side == player)
            .ok_or_else(|| Illegal::new("35.12", format!("{sgsu}: no SGSU of yours")))?;
        if g.moved {
            return Err(Illegal::new("35.12", format!("{sgsu} has moved")));
        }
        let from = self
            .air_sgsu_hex(g)
            .ok_or_else(|| Illegal::new("35.12", format!("{sgsu} is off the map")))?;
        if &from == to || !self.air_sgsu_reach(data, player, &from).contains_key(to) {
            return Err(Illegal::new(
                "35.12",
                format!("{to} is not within {SGSU_CPA} Capability Points of {sgsu}"),
            ));
        }
        self.air_place_sgsu(player, sgsu, to);
        Ok(vec![Event::Air(AirEvent::SgsuMoved {
            side: player,
            sgsu: sgsu.to_owned(),
            to: to.clone(),
        })])
    }

    /// 35.12, 35.27: an SGSU with no friendly combat unit in its hex that
    /// an enemy combat unit comes next to reacts if it can (the engine
    /// drives it to the nearest friendly facility it may reach, else one
    /// hex clear of the enemy) or is eliminated, its squadron's planes on
    /// the ground there captured. A major city shelters it (E-042).
    pub(super) fn air_sgsus_react(&mut self, data: &Data, events: &mut Vec<Event>) {
        let ids: Vec<String> = self.air_ref().sgsus.keys().cloned().collect();
        // Where each side's combat units stand, asked once: no piece
        // moves here.
        let mut combatants: BTreeMap<Side, BTreeSet<HexId>> = BTreeMap::new();
        for id in ids {
            let g = &self.air_ref().sgsus[&id];
            let (side, moved) = (g.side, g.moved);
            let Some(at) = self.air_sgsu_hex(g) else {
                continue;
            };
            if data
                .map
                .hex(&at)
                .is_some_and(|h| h.terrain == Terrain::MajorCity)
            {
                continue;
            }
            let enemy = &*combatants.entry(side.other()).or_insert_with(|| {
                self.pieces
                    .values()
                    .filter(|p| p.side != side && self.is_combatant(p))
                    .filter_map(|p| p.hex().cloned())
                    .collect()
            });
            let threatened = |h: &HexId| {
                enemy.contains(h) || data.map.neighbours(h).iter().any(|n| enemy.contains(n))
            };
            let guarded = self
                .pieces_at(&at)
                .into_iter()
                .any(|p| p.side == side && self.is_combatant(p));
            if guarded || !threatened(&at) {
                continue;
            }
            let fallback = self.air_ref().sgsus[&id].fallback.clone();
            if fallback == Some(Fallback::Hold) && !enemy.contains(&at) {
                continue;
            }
            let escape = (!moved && !enemy.contains(&at))
                .then(|| {
                    let reach = self.air_sgsu_reach(data, side, &at);
                    let safe = |h: &HexId| h != &at && !threatened(h);
                    let chosen = match &fallback {
                        Some(Fallback::To(h)) => reach.get_key_value(h).filter(|(h, _)| safe(h)),
                        _ => None,
                    };
                    chosen
                        .or_else(|| {
                            reach
                                .iter()
                                .filter(|(h, _)| safe(h) && self.air_berth(side, h, &id).is_some())
                                .min_by_key(|(h, c)| (**c, (*h).clone()))
                        })
                        .or_else(|| {
                            reach
                                .iter()
                                .filter(|(h, _)| safe(h))
                                .min_by_key(|(h, c)| (**c, (*h).clone()))
                        })
                        .map(|(h, _)| h.clone())
                })
                .flatten();
            match escape {
                Some(to) => {
                    self.air_place_sgsu(side, &id, &to);
                    events.push(Event::Air(AirEvent::SgsuMoved { side, sgsu: id, to }));
                }
                None => self.air_eliminate_sgsu(&id, events),
            }
        }
    }

    fn air_eliminate_sgsu(&mut self, id: &str, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        let air = self.air_mut();
        let Some(g) = air.sgsus.remove(id) else {
            return;
        };
        air.sgsus_lost.push((g.side, turn));
        let mut captured = 0;
        if let Some(squadron) = &g.squadron {
            for a in air.aircraft.values_mut() {
                if &a.squadron == squadron
                    && a.facility == g.facility
                    && a.condition != Condition::Destroyed
                {
                    a.condition = Condition::Captured;
                    captured += 1;
                }
            }
        }
        events.push(Event::Air(AirEvent::SgsuLost {
            side: g.side,
            sgsu: id.to_owned(),
            planes: captured,
        }));
    }

    /// Whether `piece` may be carried by air: infantry without trucks,
    /// motorcycle and airborne units (42.37).
    fn air_carriable(&self, data: &Data, piece: &Piece) -> bool {
        let kind = piece
            .nation
            .zip(piece.id_code.as_deref())
            .and_then(|(n, c)| data.chars.row(n, c))
            .map_or(String::new(), |r| r.unit_type.clone());
        piece.kind == PieceKind::Combat
            && (kind.contains("Motorcycle")
                || (piece.motorised == 0
                    && self
                        .parts(data, piece)
                        .iter()
                        .all(|p| p.class == crate::combat::strength::Class::Infantry)))
    }

    /// The checks on the unit a transport sortie carries (42.32, 42.34,
    /// 42.37), from the facility hex `from`.
    pub(super) fn air_cargo(
        &self,
        data: &Data,
        side: Side,
        unit: &PieceId,
        from: Option<&HexId>,
    ) -> Result<(), Illegal> {
        let p = self
            .pieces
            .get(unit)
            .filter(|p| p.side == side && (p.toe > 0 || p.kind.is_supply()))
            .ok_or_else(|| Illegal::new("42.32", format!("{unit} is no unit of yours")))?;
        // 47.35 is §47's: with the Logistics Game there are no supply
        // units, and its dumps and convoys do not fly.
        if self.air_joint() && p.kind.is_supply() {
            return Err(Illegal::new(
                "47.35",
                format!("{unit}: with the Logistics Game no supply counter flies"),
            ));
        }
        if p.kind.is_supply() {
            // 47.35: a regular supply unit, without trucks.
            if self.is_depot(unit) || p.motorised > 0 {
                return Err(Illegal::new(
                    "47.35",
                    format!("{unit}: only a regular supply unit without trucks flies"),
                ));
            }
        } else if !self.air_carriable(data, p) && !self.air_airborne(data, p) {
            return Err(Illegal::new(
                "42.37",
                "only infantry without trucks, motorcycle and airborne units fly",
            ));
        }
        // 34.52: no vehicles, so its first-line trucks stay behind.
        if !p.kind.is_supply() && !self.truck_points(unit).is_empty() {
            return Err(Illegal::new(
                "42.37",
                format!("{unit} must leave its trucks behind to fly"),
            ));
        }
        if p.hex().is_none() || p.hex() != from {
            return Err(Illegal::new(
                "42.32",
                format!("{unit} is not where the transports take off"),
            ));
        }
        if p.cp_spent != Cp::ZERO || self.air_ref().flown_in.contains(unit) {
            return Err(Illegal::new(
                "42.32",
                format!("{unit} did not start the stage there"),
            ));
        }
        Ok(())
    }

    /// The planes with transport capability it takes to carry the supply
    /// unit `unit` (47.35).
    pub(super) fn air_supply_planes(&self, side: Side, unit: &PieceId) -> u32 {
        let p = &self.pieces[unit];
        if p.kind == PieceKind::DummySupplyUnit {
            return 10;
        }
        let load = p.load.unwrap_or(crate::piece::Load { ammo: 0, fuel: 0 });
        let (ammo, fuel, light, any) = match side {
            Side::Axis => (8, 20, 30, 60),
            Side::Cw => (10, 25, 20, 50),
        };
        if load.ammo <= ammo && load.fuel <= fuel {
            light
        } else {
            any
        }
    }

    /// Carried units set down at their destinations; they move no further
    /// this stage (42.34).
    pub(super) fn air_transport(&mut self, flights: &[Flight], events: &mut Vec<Event>) {
        let mut done: BTreeSet<PieceId> = BTreeSet::new();
        for f in flights {
            let Mission::Transport { to, unit } = &f.mission else {
                continue;
            };
            let Some(hex) = self
                .air_ref()
                .facilities
                .get(to)
                .and_then(|x| x.at.hex().cloned())
            else {
                continue;
            };
            if !done.insert(unit.clone()) {
                continue;
            }
            let supply = self.pieces[unit].kind.is_supply();
            // 47.35: too few planes through, and the unit stays.
            let planes: usize = flights
                .iter()
                .filter(|g| matches!(&g.mission, Mission::Transport { unit: u, .. } if u == unit))
                .map(|g| g.planes.len())
                .sum();
            if supply && planes < self.air_supply_planes(f.side, unit) as usize {
                continue;
            }
            let p = self.pieces.get_mut(unit).expect("checked");
            p.location = Location::Hex(hex.clone());
            p.flown |= supply;
            self.air_mut().flown_in.insert(unit.clone());
            events.push(Event::Air(AirEvent::Carried {
                side: f.side,
                unit: unit.clone(),
                to: hex,
            }));
        }
    }

    /// Whether a barrage target names an enemy air facility, and which.
    pub(crate) fn air_shell_target(&self, player: Side, target: &PieceId) -> Option<String> {
        let id = target.to_string();
        let id = id.strip_prefix("facility:")?;
        self.air
            .as_ref()?
            .facilities
            .get(id)
            .filter(|f| f.side != player && f.level > 0 && f.at.hex().is_some())
            .map(|_| id.to_owned())
    }

    /// The checks on a unit shelling a facility (12.31, 12.54).
    pub(crate) fn check_shell(
        &self,
        data: &Data,
        firer: &Piece,
        facility: &str,
    ) -> Result<(), Illegal> {
        let at = self.air_ref().facilities[facility].at.hex();
        let near = match (firer.hex(), at) {
            (Some(from), Some(at)) => data.map.adjacent(from, at),
            _ => false,
        };
        if firer.kind.is_vessel() || !near {
            return Err(Illegal::new(
                "12.31",
                format!("facility {facility} is not adjacent to {}", firer.id),
            ));
        }
        Ok(())
    }

    /// 12.54, 36.14: a barrage on a facility reads the Air Bombardment
    /// Table's airfield rows with its raw points in the bomb-load column,
    /// and takes that many capacity levels.
    pub(crate) fn air_shell(
        &mut self,
        data: &Data,
        facility: &str,
        side: Side,
        raw: u32,
        events: &mut Vec<Event>,
    ) {
        let Some(hex) = self
            .air_ref()
            .facilities
            .get(facility)
            .and_then(|f| f.at.hex().cloned())
        else {
            return;
        };
        let reading = self.rng.two_dice_sequential();
        let levels = data
            .air
            .bombardment
            .column(raw)
            .and_then(|c| {
                data.air
                    .bombardment
                    .result("airfield", c, u32::from(reading))
            })
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        events.push(Event::Air(AirEvent::Bombed {
            side,
            hex: Some(hex),
            target: "air facility (barrage)".to_owned(),
            points: raw,
            reading,
            result: levels.to_string(),
        }));
        self.air_damage_facility(facility, levels, &BTreeSet::new());
    }

    /// `AirOrder::Raid` (27.53, 27.54): a raider next to or in an enemy
    /// facility's hex with no enemy combat unit there cripples an airfield
    /// (once a Game-Turn each) or destroys a tenth of the planes on the
    /// ground at a field or strip.
    pub(crate) fn air_raid(
        &mut self,
        data: &Data,
        player: Side,
        raider: &PieceId,
        facility: &str,
        planes: bool,
        events: &mut Vec<Event>,
    ) -> Result<(), Illegal> {
        let case = if planes { "27.54" } else { "27.53" };
        let p = self
            .pieces
            .get(raider)
            .filter(|p| p.side == player && p.kind == PieceKind::Raider)
            .ok_or_else(|| Illegal::new(case, format!("{raider} is no raider of yours")))?;
        if self.clock.phase != Phase::MovementCombat
            || self.clock.segment != Some(Segment::Movement)
            || self.phasing() != Some(player)
        {
            return Err(Illegal::new(
                "27.51",
                "a raid is made in the raider's movement segment",
            ));
        }
        let from = p.hex().cloned();
        let f = self
            .air_ref()
            .facilities
            .get(facility)
            .filter(|f| f.side != player && f.level > 0)
            .ok_or_else(|| Illegal::new(case, format!("{facility} is no enemy facility")))?;
        let right_kind = match f.kind {
            FacilityType::Airfield => true,
            FacilityType::LandingStrip => planes,
            _ => false,
        };
        let hex = f.at.hex().cloned().filter(|_| right_kind);
        let (Some(hex), Some(from)) = (hex, from) else {
            return Err(Illegal::new(case, format!("{facility} may not be raided")));
        };
        if from != hex && !data.map.adjacent(&from, &hex) {
            return Err(Illegal::new(case, format!("{raider} is not by {facility}")));
        }
        if data.map.hex(&hex).map(|h| h.terrain) == Some(Terrain::MajorCity) {
            return Err(Illegal::new(
                case,
                "facilities in major cities are not raided",
            ));
        }
        if self
            .pieces
            .values()
            .any(|q| q.side != player && q.hex() == Some(&hex) && self.is_combatant(q))
        {
            return Err(Illegal::new(case, "enemy combat units guard it"));
        }
        let key = (facility.to_owned(), planes);
        if self.air_ref().raided.contains(&key) {
            return Err(Illegal::new(case, format!("{facility} was raided already")));
        }
        self.raider_cap(std::slice::from_ref(raider), Cp::whole(FIELD_RAID_CP))?;
        self.charge(raider, Cp::whole(FIELD_RAID_CP), false, events);
        self.air_mut().raided.insert(key);
        let die = self.rng.d6();
        let mut destroyed = 0;
        let mut levels = 0;
        if die <= 2 {
            if planes {
                let on_ground = self
                    .air_ref()
                    .aircraft
                    .values()
                    .filter(|a| a.facility == facility && a.condition == Condition::Active)
                    .count() as u32;
                destroyed = on_ground.div_ceil(10);
                self.air_destroy_grounded(facility, destroyed, &BTreeSet::new());
            } else {
                levels = 1;
                self.air_mut()
                    .facilities
                    .get_mut(facility)
                    .expect("listed")
                    .level -= 1;
            }
        }
        // A raid puts the counter on the map (27.5x).
        self.pieces.get_mut(raider).expect("checked").hidden = false;
        let lost = planes && die == 6;
        if lost {
            self.lose_raider(raider);
        }
        events.push(Event::Air(AirEvent::Raided {
            side: player,
            raider: raider.clone(),
            facility: facility.to_owned(),
            die,
            levels,
            planes: destroyed,
            raider_lost: lost,
        }));
        Ok(())
    }
}
