//! Layforce (27.7) and the SAS (27.8): landing from a Fleet ship,
//! re-embarking, and the SAS's raids on airfields.

use super::{LandEvent, port_hexes, stage_number};
use crate::clock::{Phase, Segment};
use crate::combat::RetreatReason;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::{GameState, Pending};
use cna_data::cp::Cp;
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use cna_data::time::GameTime;
use cna_rules::movement::{Step, step_cost};
use std::collections::BTreeSet;

/// Layforce's counter (27.71).
pub(crate) const LAYFORCE: &str = "unit:cw:a";
/// The Special Air Service Brigade's counter (27.81).
pub(crate) const SAS: &str = "unit:cw:sas";
/// CP a landing costs for every 50 hexes the ship sails (27.73, 27.83).
const CP_PER_FIFTY: u32 = 5;
/// OpStages Layforce waits in Alexandria: a full Game-Turn (27.73).
const LAYFORCE_WAIT: u32 = 3;
/// OpStages of supply after a landing, its own included (27.74, 27.84).
const SUPPLIED_STAGES: u32 = 3;
/// Infantry Replacement Points for one lost TOE point, and the OpStages
/// they train with the unit (27.76, 27.89).
const RECRUITS_PER_POINT: u32 = 3;
const RETRAINING_STAGES: u32 = 12;
/// CP an airfield raid costs (27.87).
const AIRFIELD_CP: u32 = 3;
/// OpStages from one airfield raid to the next (27.87).
const AIRFIELD_GAP: u32 = 6;
/// The SAS Raid Table (27.93): percent destroyed for dice 1 to 6, as
/// `sas-raid.json` has it.
pub(crate) const AIRFIELD_PERCENT: [u32; 6] = [0, 10, 25, 25, 33, 50];

/// What the Commonwealth may land now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CommandoOptions {
    pub piece: PieceId,
    pub ship: PieceId,
    pub hexes: Vec<HexId>,
}

/// An airfield the SAS may raid now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AirfieldRaid {
    pub piece: PieceId,
    pub facility: String,
}

pub(crate) fn is_commando(id: &PieceId) -> bool {
    matches!(id.as_str(), LAYFORCE | SAS)
}

/// `n` OpStages after `t`.
fn after(t: GameTime, n: u32) -> GameTime {
    let stages = u32::from(t.opstage) - 1 + n;
    GameTime::new(t.game_turn + (stages / 3) as u8, (stages % 3) as u8 + 1)
}

impl GameState {
    /// Whether a unit takes no air facility it enters: the SAS, which
    /// raids it (27.82).
    pub(crate) fn only_raids(&self, p: &crate::piece::Piece) -> bool {
        self.modules.land_rules_2 && p.id.as_str() == SAS
    }

    /// 27.84: the SAS dropped from the air is in supply as if landed.
    pub(crate) fn note_sas_drop(&mut self, unit: &PieceId) {
        if self.modules.land_rules_2 && unit.as_str() == SAS {
            let through = after(self.now(), SUPPLIED_STAGES - 1);
            self.land2.supplied_through.insert(unit.clone(), through);
        }
    }

    /// 27.76, 27.89: a commando in Alexandria takes back lost points,
    /// three waiting infantry Replacement Points for each.
    pub(crate) fn replace_commando(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        let case = if piece.as_str() == SAS {
            "27.89"
        } else {
            "27.76"
        };
        let bad = |why: &str| Illegal::new(case, why.to_owned());
        if player != Side::Cw || !is_commando(piece) || !self.modules.production {
            return Err(bad("only Layforce and the SAS take these replacements"));
        }
        if self.clock.phase != Phase::Organisation {
            return Err(bad("replacements are taken in the organisation phase"));
        }
        let hex = self
            .pieces
            .get(piece)
            .filter(|p| p.toe > 0)
            .and_then(|p| p.hex())
            .filter(|h| port_hexes(data, "alexandria").contains(h))
            .cloned()
            .ok_or_else(|| bad("the unit must be in Alexandria, and not wiped out"))?;
        if self.land2.retraining.contains_key(piece) {
            return Err(bad("it is already training replacements"));
        }
        let p = &self.pieces[piece];
        let lost = self.toe_ceiling(data, p).saturating_sub(p.toe);
        if points == 0 || points > lost {
            return Err(bad("it has not lost so many points"));
        }
        let needed = points.saturating_mul(RECRUITS_PER_POINT);
        let waiting = self
            .repaired
            .get_mut(&player)
            .and_then(|hexes| hexes.get_mut(&hex))
            .and_then(|names| names.get_mut("Commonwealth infantry"))
            .filter(|n| **n >= needed)
            .ok_or_else(|| {
                bad("three trained infantry Replacement Points wait there for each point")
            })?;
        *waiting -= needed;
        self.land2
            .retraining
            .insert(piece.clone(), (points, RETRAINING_STAGES));
        Ok(vec![Event::Land(LandEvent::CommandoRetraining {
            piece: piece.clone(),
            points,
            stages: RETRAINING_STAGES,
        })])
    }

    /// The commandos that may take replacements now, each with the most
    /// points they may take.
    pub(crate) fn commando_replacement_options(
        &self,
        data: &Data,
        player: Side,
    ) -> Vec<(PieceId, u32)> {
        if !self.modules.land_rules_2 {
            return Vec::new();
        }
        [LAYFORCE, SAS]
            .into_iter()
            .map(|id| PieceId::from(id.to_owned()))
            .filter_map(|id| {
                let lost = self.toe_ceiling(data, self.pieces.get(&id)?);
                let lost = lost.saturating_sub(self.pieces[&id].toe);
                (1..=lost)
                    .rev()
                    .find(|n| self.clone().replace_commando(data, player, &id, *n).is_ok())
                    .map(|n| (id, n))
            })
            .collect()
    }

    /// As each OpStage opens: a stage of the commandos' training, for
    /// those still in Alexandria.
    pub(crate) fn retrain_commandos(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.land_rules_2 {
            return;
        }
        let alexandria = port_hexes(data, "alexandria");
        for (piece, (points, left)) in self.land2.retraining.clone() {
            let Some(p) = self.pieces.get(&piece).filter(|p| p.toe > 0) else {
                self.land2.retraining.remove(&piece);
                continue;
            };
            if !p.hex().is_some_and(|h| alexandria.contains(h)) {
                continue;
            }
            if left > 1 {
                self.land2.retraining.insert(piece, (points, left - 1));
                continue;
            }
            self.land2.retraining.remove(&piece);
            self.pieces.get_mut(&piece).expect("there").toe += points;
            events.push(Event::Land(LandEvent::CommandoRetrained { piece, points }));
        }
    }

    pub(crate) fn note_commandos(&mut self, data: &Data) {
        let alexandria: BTreeSet<HexId> = port_hexes(data, "alexandria").into_iter().collect();
        let now = self.now();
        for id in [LAYFORCE, SAS] {
            let id = PieceId::from(id.to_owned());
            let there = self
                .pieces
                .get(&id)
                .and_then(|p| p.hex())
                .is_some_and(|h| alexandria.contains(h));
            if there {
                self.land2.in_alexandria.entry(id).or_insert(now);
            } else {
                self.land2.in_alexandria.remove(&id);
            }
        }
    }

    /// Whether `piece` may board a ship in Alexandria now, and `ship`
    /// may take it.
    pub(super) fn check_boarding(
        &self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        ship: &PieceId,
    ) -> Result<(), Illegal> {
        let bad = |case: &'static str, why: &str| Illegal::new(case, why.to_owned());
        if player != Side::Cw || !is_commando(piece) {
            return Err(bad(
                "27.7",
                "only the Commonwealth lands Layforce and the SAS",
            ));
        }
        if self.clock.phase != Phase::MovementCombat || self.phasing() != Some(Side::Cw) {
            return Err(bad("27.72", "a landing is made in one's own movement"));
        }
        let p = self
            .pieces
            .get(piece)
            .filter(|p| p.kind == PieceKind::Combat && p.toe > 0)
            .ok_or_else(|| bad("27.72", "that unit is not on the map"))?;
        let alexandria = port_hexes(data, "alexandria");
        if !p.hex().is_some_and(|h| alexandria.contains(h)) || p.cp_spent != Cp::ZERO {
            return Err(bad(
                "27.72",
                "it must start the Operations Stage in Alexandria, unmoved",
            ));
        }
        if p.motorised > 0 || !self.truck_points(piece).is_empty() {
            return Err(bad("27.75", "no trucks go with a landing"));
        }
        if piece.as_str() == LAYFORCE {
            let since = self.land2.in_alexandria.get(piece).copied();
            if since.is_none_or(|t| stage_number(self.now()) < stage_number(t) + LAYFORCE_WAIT) {
                return Err(bad(
                    "27.73",
                    "Layforce waits a full Game-Turn in Alexandria",
                ));
            }
        }
        let in_port = matches!(
            self.pieces.get(ship),
            Some(s) if s.kind == PieceKind::Ship && s.side == Side::Cw
                && s.location == Location::Port(crate::piece::Port::Alexandria)
        );
        if !in_port || self.before_first_sail(data) || !self.free_to_sail(data, ship) {
            return Err(bad("27.83", "that ship is not in port and free to sail"));
        }
        Ok(())
    }

    /// Why nothing is landed on `hex`, apart from its stacking.
    fn check_beach(&self, data: &Data, hex: &HexId) -> Result<(), Illegal> {
        let coastal = data
            .map
            .hex(hex)
            .is_some_and(|h| h.coastal && h.terrain != Terrain::Sea);
        if !coastal {
            return Err(Illegal::new("27.72", format!("{hex} is not a coastal hex")));
        }
        if let Some(e) = crate::fleet::station_refusal(&data.map, hex) {
            return Err(e);
        }
        if self.holder(hex) == Some(Side::Axis) {
            return Err(Illegal::new("27.72", format!("{hex} is held by the enemy")));
        }
        Ok(())
    }

    /// The CP of the hex itself for `piece`: the cheapest way in from a
    /// neighbour, or none where the hex cannot be entered at all.
    fn beach_cost(&self, data: &Data, piece: &PieceId, hex: &HexId) -> Option<Cp> {
        let p = &self.pieces[piece];
        let mobility = self.mobility(data, p);
        let to = data.map.hex(hex)?;
        data.map
            .neighbours(hex)
            .iter()
            .filter_map(|n| {
                let from = data.map.hex(n)?;
                let built = self.hexside(data, n, hex);
                let hexside = built.as_deref();
                let step = Step {
                    from,
                    to,
                    hexside,
                    climbs: hexside.is_some_and(|hs| hs.climbs(n, hex)),
                    weather: self.weather_at(hex),
                };
                step_cost(&data.terrain, mobility, &step).ok()
            })
            .min()
    }

    /// `Order::Land(LandCommando)`: the voyage costs 5 CP for each 50
    /// hexes or part, and the beach its own terrain.
    pub(crate) fn land_commando(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        ship: &PieceId,
        hex: &HexId,
    ) -> Result<Vec<Event>, Illegal> {
        self.check_boarding(data, player, piece, ship)?;
        self.check_beach(data, hex)?;
        let sea = crate::fleet::sea_distances(&data.map);
        let distance = std::iter::once(hex.clone())
            .chain(data.map.neighbours(hex))
            .filter_map(|h| sea.get(&h).copied())
            .min()
            .unwrap_or(0)
            .max(1);
        let voyage = CP_PER_FIFTY * distance.div_ceil(50);
        let ashore = self.beach_cost(data, piece, hex).ok_or_else(|| {
            Illegal::new("27.73", format!("{hex} cannot be entered by this unit"))
        })?;
        let start = self.pieces[piece].location.clone();
        self.pieces.get_mut(piece).expect("checked").location = Location::Hex(hex.clone());
        if let Some(e) = self.over_ceiling_at(data, hex) {
            self.pieces.get_mut(piece).expect("checked").location = start;
            return Err(e);
        }
        self.pieces.get_mut(ship).expect("checked").location = Location::Hex(hex.clone());
        if let Some(r) = self.fleet.get_mut(ship) {
            r.at_sea += 1;
        }
        let mut events = Vec::new();
        let cost = Cp::whole(voyage) + ashore;
        self.charge(piece, cost, false, &mut events);
        self.land2
            .supplied_through
            .insert(piece.clone(), after(self.now(), SUPPLIED_STAGES - 1));
        self.land2.in_alexandria.remove(piece);
        events.insert(
            0,
            Event::Land(LandEvent::CommandoLanded {
                piece: piece.clone(),
                ship: ship.clone(),
                hex: hex.clone(),
                cp: cost.floor(),
            }),
        );
        Ok(events)
    }

    /// 27.77: Layforce boards a ship lying off its hex and goes home with
    /// it. It may answer a forced retreat that falls on it alone.
    pub(crate) fn embark_commando(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        ship: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let bad = |why: &str| Illegal::new("27.77", why.to_owned());
        if player != Side::Cw || piece.as_str() != LAYFORCE {
            return Err(bad("only Layforce goes back aboard"));
        }
        if !self.truck_points(piece).is_empty() {
            return Err(Illegal::new("27.75", "no trucks go with it by sea"));
        }
        // Whether it answers a retreat, and if so one that ends the close
        // assault.
        let retreating = match &self.pending {
            Some(Pending::ForcedRetreat {
                side,
                pieces,
                reason,
                ..
            }) => {
                if *side != Side::Cw || pieces.as_slice() != std::slice::from_ref(piece) {
                    return Err(bad("the retreat is not Layforce's alone"));
                }
                Some(matches!(
                    reason,
                    RetreatReason::MustAttack | RetreatReason::Terrain
                ))
            }
            Some(_) => return Err(self.pending_refusal().expect("pending")),
            None => {
                if self.clock.phase != Phase::MovementCombat || self.phasing() != Some(Side::Cw) {
                    return Err(bad("it embarks in the Commonwealth's movement"));
                }
                None
            }
        };
        let hex = self
            .pieces
            .get(piece)
            .and_then(|p| p.hex())
            .cloned()
            .ok_or_else(|| bad("Layforce is not on the map"))?;
        let offshore = self.pieces.get(ship).is_some_and(|s| {
            s.kind == PieceKind::Ship && s.side == Side::Cw && s.hex() == Some(&hex)
        });
        if !offshore {
            return Err(bad("no such ship lies off that hex"));
        }
        let home = port_hexes(data, "alexandria")
            .first()
            .cloned()
            .ok_or_else(|| bad("there is no Alexandria"))?;
        self.pieces.get_mut(piece).expect("found").location = Location::Hex(home);
        self.pieces.get_mut(ship).expect("found").location =
            Location::Port(crate::piece::Port::Alexandria);
        if let Some(record) = self.fleet.get_mut(ship) {
            record.comes_in();
        }
        let mut events = vec![Event::Land(LandEvent::CommandoEmbarked {
            piece: piece.clone(),
            ship: ship.clone(),
            hex,
        })];
        if let Some(ends_assault) = retreating {
            self.pending = None;
            if ends_assault && !self.end_close_assault(data, &mut events) {
                self.open_step(data, Segment::ReserveRelease, &mut events);
            }
        }
        Ok(events)
    }

    fn check_airfield_raid(
        &self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        facility: &str,
    ) -> Result<(), Illegal> {
        let bad = |case: &'static str, why: &str| Illegal::new(case, why.to_owned());
        if player != Side::Cw || piece.as_str() != SAS {
            return Err(bad("27.82", "only the SAS raids airfields so"));
        }
        if self.clock.phase != Phase::MovementCombat || self.phasing() != Some(Side::Cw) {
            return Err(bad("27.85", "the SAS raids in a movement segment"));
        }
        let hex = self
            .pieces
            .get(piece)
            .filter(|p| p.toe > 0)
            .and_then(|p| p.hex())
            .ok_or_else(|| bad("27.85", "the SAS is not on the map"))?;
        let there = self
            .air
            .as_deref()
            .and_then(|a| a.facilities.get(facility))
            .is_some_and(|f| f.side == Side::Axis && f.at == crate::air::Site::Hex(hex.clone()));
        if !there {
            return Err(bad("27.85", "there is no Axis air facility there"));
        }
        let guarded = self
            .pieces_at(hex)
            .iter()
            .any(|p| p.side == Side::Axis && self.is_combatant(p));
        if guarded {
            return Err(bad("27.82", "Axis combat units hold the facility"));
        }
        if let Some(last) = self.land2.last_airfield_raid {
            let month = |turn: u8| data.calendar.week(u32::from(turn)).map(|w| w.month_key());
            let same_month = month(last.game_turn) == month(self.clock.game_turn);
            if same_month || stage_number(self.now()) < stage_number(last) + AIRFIELD_GAP {
                return Err(bad(
                    "27.87",
                    "one raid a month, six Operations Stages apart",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn raid_airfield(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        facility: &str,
    ) -> Result<Vec<Event>, Illegal> {
        self.check_airfield_raid(data, player, piece, facility)?;
        let mut events = Vec::new();
        self.charge(piece, Cp::whole(AIRFIELD_CP), false, &mut events);
        self.land2.last_airfield_raid = Some(self.now());
        let die = self.rng.d6();
        let percent = AIRFIELD_PERCENT[usize::from(die) - 1];
        // The percentage of each type present, to the nearest plane.
        let mut by_type: std::collections::BTreeMap<String, Vec<u32>> = Default::default();
        for (id, a) in &self.air_ref().aircraft {
            if a.facility == facility && a.condition != crate::air::Condition::Destroyed {
                by_type.entry(a.type_id.clone()).or_default().push(*id);
            }
        }
        let mut destroyed = 0;
        for ids in by_type.values() {
            let hit = (ids.len() as u32 * percent + 50) / 100;
            for id in ids.iter().take(hit as usize) {
                self.air_mut()
                    .aircraft
                    .get_mut(id)
                    .expect("listed")
                    .condition = crate::air::Condition::Destroyed;
                destroyed += 1;
            }
        }
        events.push(Event::Land(LandEvent::AirfieldRaided {
            piece: piece.clone(),
            facility: facility.to_owned(),
            die,
            percent,
        }));
        events.push(Event::Land(LandEvent::AirfieldLosses {
            side: Side::Axis,
            facility: facility.to_owned(),
            destroyed,
        }));
        Ok(events)
    }

    /// The landings open to `player` now: one ship for each commando.
    pub fn commando_options(&self, data: &Data, player: Side) -> Vec<CommandoOptions> {
        if !self.modules.land_rules_2 || player != Side::Cw || self.pending.is_some() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut hexes: Option<Vec<HexId>> = None;
        for piece in [LAYFORCE, SAS] {
            let piece = PieceId::from(piece.to_owned());
            let Some(ship) = self
                .fleet
                .keys()
                .find(|s| self.check_boarding(data, player, &piece, s).is_ok())
            else {
                continue;
            };
            let hexes = hexes.get_or_insert_with(|| {
                data.map
                    .hexes()
                    .filter(|h| h.coastal && h.terrain != Terrain::Sea)
                    .map(|h| h.id.clone())
                    .filter(|h| self.check_beach(data, h).is_ok())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            });
            out.push(CommandoOptions {
                piece: piece.clone(),
                ship: ship.clone(),
                hexes: hexes.clone(),
            });
        }
        out
    }

    /// The ships Layforce may board now.
    pub fn embark_options(&self, data: &Data, player: Side) -> Vec<(PieceId, PieceId)> {
        if !self.modules.land_rules_2 || player != Side::Cw {
            return Vec::new();
        }
        let piece = PieceId::from(LAYFORCE.to_owned());
        self.fleet
            .keys()
            .filter(|ship| {
                let here = self.pieces.get(&piece).and_then(|p| p.hex());
                here.is_some() && self.pieces.get(ship).and_then(|p| p.hex()) == here
            })
            .filter(|ship| {
                self.clone()
                    .embark_commando(data, player, &piece, ship)
                    .is_ok()
            })
            .map(|ship| (piece.clone(), ship.clone()))
            .collect()
    }

    /// The airfields the SAS may raid now.
    pub fn airfield_raid_options(&self, data: &Data, player: Side) -> Vec<AirfieldRaid> {
        let (true, Some(air)) = (self.modules.land_rules_2, self.air.as_deref()) else {
            return Vec::new();
        };
        let piece = PieceId::from(SAS.to_owned());
        air.facilities
            .keys()
            .filter(|f| {
                self.pending.is_none() && self.check_airfield_raid(data, player, &piece, f).is_ok()
            })
            .map(|f| AirfieldRaid {
                piece: piece.clone(),
                facility: f.clone(),
            })
            .collect()
    }
}
