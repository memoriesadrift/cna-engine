//! The Land Support Air Phase's missions (39.x, 41.x, 40.5x, 42.x): the
//! checks on a side's sealed commitment, and flying both sides' once
//! both are in. No air combat or flak meets them yet.

use super::{
    AirEvent, AirState, BombTarget, Condition, Mission, Recovering, Site, Sortie, StrafeTarget,
    flight,
};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{PieceId, PieceKind};
use crate::state::GameState;
use cna_data::air::{AircraftClass, AircraftType};
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;
use cna_rules::movement::Weather;
use std::collections::{BTreeMap, BTreeSet};

fn refuse(case: &'static str, why: impl Into<String>) -> Illegal {
    Illegal::new(case, why)
}

/// Planes picked for one sortie.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Flight {
    pub(super) side: Side,
    pub(super) squadron: String,
    pub(super) from: String,
    pub(super) planes: Vec<u32>,
    pub(super) mission: Mission,
    /// The rating of the pilot in each fighter.
    #[serde(default)]
    pub pilots: BTreeMap<u32, u8>,
    /// The hex flown to.
    pub to: Option<HexId>,
    #[serde(default)]
    pub night: bool,
    /// Went up in answer to the enemy (40.3x).
    #[serde(default)]
    pub scrambled: bool,
    /// Has been in air-to-air combat, so cannot be turned back (39.31).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fought: bool,
}

impl GameState {
    pub(super) fn air_storm(&self, hex: &HexId) -> bool {
        matches!(
            self.weather_at(hex),
            Weather::Sandstorm | Weather::Rainstorm
        )
    }

    fn major_city(data: &Data, hex: &HexId) -> bool {
        data.map
            .hex(hex)
            .is_some_and(|h| h.terrain == Terrain::MajorCity)
    }

    /// Whether `side` has an enemy combat unit at or next to `hex`.
    fn enemy_adjacent(&self, data: &Data, side: Side, hex: &HexId) -> bool {
        let near: BTreeSet<HexId> = data.map.neighbours(hex).into_iter().collect();
        self.pieces.values().any(|p| {
            p.side != side
                && self.is_combatant(p)
                && p.hex().is_some_and(|h| h == hex || near.contains(h))
        })
    }

    /// Why nothing may take off from `facility` now, if it may not
    /// (37.22, 39.11).
    pub(super) fn air_grounded(&self, data: &Data, side: Side, facility: &str) -> Option<Illegal> {
        let f = &self.air_ref().facilities[facility];
        if f.side != side || f.level == 0 {
            return Some(refuse("36.14", format!("{facility} is not usable")));
        }
        let hex = f.at.hex()?;
        if self.air_storm(hex) {
            return Some(refuse("37.22", format!("a storm lies over {facility}")));
        }
        if !Self::major_city(data, hex) && self.enemy_adjacent(data, side, hex) {
            return Some(refuse(
                "39.11",
                format!("an enemy combat unit is next to {facility}"),
            ));
        }
        None
    }

    /// Whether a plane of type `t` in this condition can fly `mission` at
    /// all (37.15, 41.14, 42.1).
    fn air_fit(t: &AircraftType, fuelled: bool, armed: bool, refitted: bool, m: &Mission) -> bool {
        fuelled
            && match m {
                Mission::Transfer { .. } => true,
                Mission::Transport { .. } => refitted && t.lift > 0,
                Mission::Supply { .. } | Mission::SupplyDrop { .. } => refitted && t.hold > 0,
                Mission::Airdrop { .. } => refitted && t.lift > 0,
                Mission::Cap { .. } => refitted && armed && t.can.cap,
                Mission::FlakSuppression { .. } | Mission::ConvoySuppress { .. } => {
                    refitted && armed && t.can.strafe
                }
                Mission::Bomb { .. } => refitted && armed && t.can.bomb,
                Mission::Strafe { .. } => refitted && armed && t.can.strafe,
                Mission::Recon { .. } => refitted && armed && t.can.recon,
                Mission::ConvoyRecon { .. } => refitted && t.can.recon,
                Mission::ConvoyCap { .. } | Mission::MaltaCap | Mission::BoxCap { .. } => {
                    refitted && armed && t.can.cap
                }
                // 41.75: the chart's T rating; a plane with no bomb
                // load (the Swordfish) flies only with torpedoes.
                Mission::ConvoyBomb { torpedoes, .. } => {
                    refitted
                        && armed
                        && if *torpedoes {
                            t.torpedo > 0
                        } else {
                            t.can.bomb
                        }
                }
            }
    }

    /// The hex a mission flies to, and its target's refusals.
    pub(super) fn air_target(
        &self,
        data: &Data,
        side: Side,
        mission: &Mission,
    ) -> Result<Site, Illegal> {
        let on_map = |hex: &HexId| -> Result<Site, Illegal> {
            if data.map.hex(hex).is_none() {
                return Err(refuse("41.12", format!("{hex} is not on the map")));
            }
            Ok(Site::Hex(hex.clone()))
        };
        let joint = self.air_joint();
        let enemy_in = |hex: &HexId, supply: bool| {
            self.pieces.values().any(|p| {
                p.side != side
                    && !p.hidden
                    && p.hex() == Some(hex)
                    && if supply && joint {
                        // 41.35: a dump, not the trucks standing by it.
                        matches!(p.kind, PieceKind::Dump | PieceKind::DummyDump)
                    } else if supply {
                        p.kind.is_supply()
                    } else {
                        p.kind == PieceKind::Combat
                    }
            })
        };
        let need = |ok: bool, case, why: &str| {
            if ok { Ok(()) } else { Err(refuse(case, why)) }
        };
        let facility = |id: &str| -> Result<Site, Illegal> {
            let f = self
                .air_ref()
                .facilities
                .get(id)
                .filter(|f| f.side != side && f.level > 0)
                .ok_or_else(|| refuse("41.36", format!("{id}: no enemy facility to attack")))?;
            // 36.5: the Commonwealth's bases beyond the map may be bombed.
            if side == Side::Axis && self.air_offmap_base(data, id) {
                return Ok(f.at.clone());
            }
            if side == Side::Cw && self.modules.air_rules_2 && super::tripoli::is_box(id) {
                return Ok(f.at.clone());
            }
            match &f.at {
                Site::Hex(_) => Ok(f.at.clone()),
                // 44.0: Malta, in the strategic air war.
                Site::Away(a) if a == "malta" && side == Side::Axis => Ok(f.at.clone()),
                // 36.5: off-map facilities are not destroyed by bombing.
                Site::Away(_) => Err(refuse(
                    "36.5",
                    "off-map facilities are not attacked in this phase",
                )),
            }
        };
        match mission {
            Mission::Bomb {
                target: BombTarget::BoxPort { facility },
            } => self.air_box_port_target(data, side, facility),
            Mission::BoxCap { facility } => self.air_box_cap_target(side, facility),
            Mission::Bomb {
                target:
                    target @ (BombTarget::Port { .. }
                    | BombTarget::Mine { .. }
                    | BombTarget::Road { .. }
                    | BombTarget::Railway { .. }),
            } => self.air_ground_target(data, target),
            Mission::Strafe {
                target: StrafeTarget::Port { hex },
            } => self.air_ground_target(data, &BombTarget::Port { hex: hex.clone() }),
            Mission::Transfer { to }
            | Mission::Transport { to, .. }
            | Mission::Supply { to, .. } => self
                .air_ref()
                .facilities
                .get(to)
                .filter(|f| f.side == side && f.level > 0)
                .map(|f| f.at.clone())
                .ok_or_else(|| refuse("42.11", format!("{to} is not a friendly facility"))),
            Mission::Bomb { target } => match target {
                BombTarget::Troops { hex, .. } => {
                    need(enemy_in(hex, false), "41.31", "no enemy units there")?;
                    need(
                        !(Self::major_city(data, hex) && self.fortification_level(data, hex) > 1),
                        "41.31",
                        "troops in a major city are safe above fortification level 1",
                    )?;
                    on_map(hex)
                }
                // Motorisation is secret (3.61): any hex may be named.
                BombTarget::Trucks { hex } => {
                    need(
                        !(Self::major_city(data, hex) && self.fortification_level(data, hex) > 0),
                        "41.32",
                        "no trucks are bombed in a major city above level 0",
                    )?;
                    on_map(hex)
                }
                BombTarget::Dump { hex } => {
                    need(enemy_in(hex, true), "41.35", "no enemy supply there")?;
                    on_map(hex)
                }
                BombTarget::Facility { facility: id } => facility(id),
                BombTarget::Fortification { hex } => {
                    need(
                        self.fortification_level(data, hex) > 0,
                        "41.37",
                        "no fortification there",
                    )?;
                    on_map(hex)
                }
                BombTarget::Flak { hex } => {
                    need(enemy_in(hex, false), "41.33", "no enemy units there")?;
                    on_map(hex)
                }
                BombTarget::Port { .. }
                | BombTarget::Mine { .. }
                | BombTarget::Road { .. }
                | BombTarget::Railway { .. }
                | BombTarget::BoxPort { .. } => unreachable!("matched above"),
                BombTarget::Ship { ship } => {
                    need(side == Side::Axis, "41.34", "only the Axis bombs the fleet")?;
                    self.fleet
                        .contains_key(ship)
                        .then(|| self.pieces.get(ship).and_then(|p| p.hex()))
                        .flatten()
                        .map(|h| Site::Hex(h.clone()))
                        .ok_or_else(|| refuse("41.34", format!("{ship} is no ship at sea or port")))
                }
            },
            Mission::Strafe { target } => {
                let hex = match target {
                    StrafeTarget::Infantry { hex } => {
                        need(enemy_in(hex, false), "40.5", "no enemy units there")?;
                        hex.clone()
                    }
                    StrafeTarget::Trucks { hex } => hex.clone(),
                    StrafeTarget::Pipeline { hex } => {
                        need(
                            self.air_pipeline_target(data, side.other(), hex),
                            "40.67",
                            "no enemy pipeline to strafe there",
                        )?;
                        hex.clone()
                    }
                    StrafeTarget::Port { .. } => unreachable!("matched above"),
                    StrafeTarget::Dump { hex } => {
                        need(enemy_in(hex, true), "40.5", "no enemy supply there")?;
                        hex.clone()
                    }
                    StrafeTarget::Aircraft { facility: id } => match facility(id)? {
                        Site::Hex(h) => h,
                        away @ Site::Away(_) => return Ok(away),
                    },
                };
                need(
                    !Self::major_city(data, &hex),
                    "40.55",
                    "no strafing in a major city",
                )?;
                on_map(&hex)
            }
            Mission::Cap { hex, .. } | Mission::FlakSuppression { hex } => on_map(hex),
            Mission::Airdrop { hex, .. } => {
                self.air_drop_zone(data, side, hex, false)?;
                on_map(hex)
            }
            Mission::SupplyDrop { hex, .. } => {
                self.air_drop_zone(data, side, hex, true)?;
                on_map(hex)
            }
            // A lane is no place: `air_reach` measures to it.
            Mission::ConvoyRecon { .. }
            | Mission::ConvoyCap { .. }
            | Mission::ConvoySuppress { .. }
            | Mission::ConvoyBomb { .. } => Ok(Site::Away(String::new())),
            Mission::MaltaCap => Ok(Site::Away("malta".into())),
            Mission::Recon { hex } => {
                need(enemy_in(hex, false), "42.22", "no enemy unit there")?;
                need(
                    !Self::major_city(data, hex),
                    "42.23",
                    "no reconnaissance over a major city",
                )?;
                on_map(hex)
            }
        }
    }

    /// The planes each of `sorties` takes, or why one cannot go: the
    /// whole commitment stands or falls together.
    pub(super) fn plan_flights(
        &self,
        data: &Data,
        side: Side,
        sorties: &[Sortie],
    ) -> Result<Vec<Flight>, Illegal> {
        let air = self.air_ref();
        let mut taken: BTreeSet<u32> = BTreeSet::new();
        let mut sent: BTreeMap<&str, u32> = BTreeMap::new();
        let mut busy: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut bombed: BTreeSet<HexId> = BTreeSet::new();
        // Each unit carried, where to, and in how many planes.
        let mut carried: BTreeMap<&PieceId, (&str, u32)> = BTreeMap::new();
        for s in sorties {
            if let Mission::Bomb { .. } = s.mission
                && let Site::Hex(h) = self.air_target(data, side, &s.mission)?
            {
                bombed.insert(h);
            }
        }
        // 40.66: a port is strafed only as part of a raid bombing it.
        for s in sorties {
            if let Mission::Strafe {
                target: StrafeTarget::Port { hex },
            } = &s.mission
                && !sorties.iter().any(|b| {
                    matches!(&b.mission, Mission::Bomb { target: BombTarget::Port { hex: h } } if h == hex)
                })
            {
                return Err(refuse(
                    "40.66",
                    "a port is strafed only as part of a raid bombing it",
                ));
            }
        }
        // 43.23.
        if self.air_crete_rests(data)
            && sorties.iter().any(|s| {
                s.from == "crete"
                    && matches!(s.mission, Mission::Bomb { .. } | Mission::ConvoyBomb { .. })
            })
        {
            return Err(refuse(
                "43.23",
                "Crete's bombers are over the Suez Canal this OpStage",
            ));
        }
        // 63.43: Malta is left alone in The Last Chance.
        if side == Side::Axis
            && self.scenario == super::mediterranean::LAST_CHANCE
            && sorties.iter().any(|s| self.air_over_malta(&s.mission))
        {
            return Err(refuse("63.43", "no air attacks on Malta in this scenario"));
        }
        let mut flights = Vec::new();
        for s in sorties {
            let q = air
                .squadrons
                .get(&s.squadron)
                .filter(|q| q.side == side)
                .ok_or_else(|| refuse("35.2", format!("{}: no squadron of yours", s.squadron)))?;
            let f = air
                .facilities
                .get(&s.from)
                .ok_or_else(|| refuse("36.1", format!("no facility {}", s.from)))?;
            if let Some(why) = self.air_grounded(data, side, &s.from) {
                return Err(why);
            }
            if s.count == 0 {
                return Err(refuse("39.0", "a sortie of no planes"));
            }
            let target = self.air_target(data, side, &s.mission)?;
            if let Mission::Recon { hex } = &s.mission
                && bombed.contains(hex)
            {
                return Err(refuse("42.25", "no reconnaissance over a hex being bombed"));
            }
            // 39.42, 41.46: what may be flown by night.
            if s.night
                && !matches!(
                    s.mission,
                    Mission::Cap { .. }
                        | Mission::BoxCap { .. }
                        | Mission::Bomb {
                            target: BombTarget::Facility { .. }
                                | BombTarget::Fortification { .. }
                                | BombTarget::Port { .. }
                                | BombTarget::Road { .. }
                                | BombTarget::Railway { .. }
                        }
                        // 41.86: the port of Tripoli, not of Tunis.
                        | Mission::Bomb {
                            target: BombTarget::BoxPort { .. }
                        }
                )
            {
                return Err(refuse("39.42", "that mission is not flown by night"));
            }
            if s.night
                && matches!(&s.mission, Mission::Bomb { target: BombTarget::BoxPort { facility } } if facility != "tripoli")
            {
                return Err(refuse(
                    "41.86",
                    "only the port of Tripoli is bombed by night",
                ));
            }
            if let Mission::Airdrop { hex, unit } = &s.mission {
                self.air_check_drop(data, side, unit, f.at.hex(), hex)?;
                let (_, planes) = carried.entry(unit).or_insert(("", 0));
                if *planes > 0 {
                    return Err(refuse("42.32", format!("{unit} flies once")));
                }
                *planes += s.count;
            }
            if let Mission::Transport { to, unit } = &s.mission {
                self.air_cargo(data, side, unit, f.at.hex())?;
                if to == &s.from || air.facilities[to].at.hex().is_none() {
                    return Err(refuse(
                        "42.32",
                        "units are flown to another field on the map",
                    ));
                }
                // 47.35: a supply unit may take several squadrons at once.
                let supply = self.pieces[unit].kind.is_supply();
                let (first, planes) = carried.entry(unit).or_insert((to, 0));
                if *planes > 0 && !(supply && *first == to.as_str()) {
                    return Err(refuse("42.32", format!("{unit} flies once")));
                }
                *planes += s.count;
            }
            if let Site::Hex(h) = &target
                && self.air_storm(h)
            {
                return Err(refuse("37.22", format!("a storm lies over {h}")));
            }
            if let Site::Hex(h) = &target
                && let Some(from) = f.at.hex()
                && let Some(storm) = self.air_storm_on_way(data, from, h)
            {
                return Err(refuse(
                    "37.22",
                    format!("a storm lies on the way, at {storm}"),
                ));
            }
            let picks: Vec<u32> = air
                .flyable(&s.squadron, &s.from)
                .filter(|(id, a)| {
                    let t = &data.air.types[&a.type_id];
                    let dark = !s.night
                        || match s.mission {
                            Mission::Cap { .. } | Mission::BoxCap { .. } => t.can.night_cap,
                            _ => t.can.night,
                        };
                    !taken.contains(*id)
                        && dark
                        && Self::air_fit(
                            &data.air.types[&a.type_id],
                            a.fuelled,
                            a.armed,
                            a.refitted,
                            &s.mission,
                        )
                })
                .map(|(id, _)| *id)
                .take(s.count as usize)
                .collect();
            if (picks.len() as u32) < s.count {
                let mut why = format!(
                    "{}: only {} planes at {} can fly that",
                    s.squadron,
                    picks.len(),
                    s.from
                );
                if self.air_joint() {
                    why.push_str(&self.air_shortage(data, side, &s.from));
                }
                return Err(refuse("41.14", why));
            }
            let distance = self
                .air_reach(data, &f.at, &target, &s.mission)
                .ok_or_else(|| refuse("37.4", "no flight joins those places"))?;
            for id in &picks {
                let t = self.air_type(data, *id);
                if let Mission::Transfer { to } = &s.mission {
                    if to == &s.from {
                        return Err(refuse("42.11", "a transfer goes somewhere else"));
                    }
                    let dest = &air.facilities[to];
                    if super::setup::is_flying_boat(&t.name) != dest.kind.takes_flying_boats() {
                        return Err(refuse("36.3", "the plane cannot land there"));
                    }
                    if distance > 2 * t.range {
                        return Err(refuse(
                            "42.13",
                            format!("{distance} hexes is past {} doubled", t.range),
                        ));
                    }
                } else if t.transfer_only || distance > t.range {
                    return Err(refuse(
                        "34.11",
                        format!("{distance} hexes is past the range of {}", t.name),
                    ));
                }
            }
            if matches!(s.mission, Mission::Transport { .. })
                && picks.iter().any(|id| self.air_type(data, *id).lift == 0)
            {
                return Err(refuse("42.31", "those planes carry nothing"));
            }
            if let Mission::Transport { unit, .. } | Mission::Airdrop { unit, .. } = &s.mission
                && !self.pieces[unit].kind.is_supply()
            {
                let lift: u32 = picks.iter().map(|id| self.air_type(data, *id).lift).sum();
                let load = self.pieces[unit].toe * 4;
                if lift < load {
                    return Err(refuse(
                        "42.31",
                        format!("{unit} needs more than these {} planes", picks.len()),
                    ));
                }
            }
            let total = sent.entry(&s.squadron).or_insert(q.sorties);
            *total += s.count;
            let (ready, _) = AirState::complement(q.nation, self.clock.game_turn);
            if *total > ready {
                return Err(refuse(
                    "35.26",
                    format!("{} flies at most {ready} planes a stage", s.squadron),
                ));
            }
            let here = busy
                .entry(&s.from)
                .or_insert_with(|| f.busy.iter().map(String::as_str).collect());
            here.insert(&s.squadron);
            if self.facility_over(&s.from, here) {
                return Err(refuse(
                    "37.24",
                    format!("{} can handle {} squadrons a stage", s.from, f.level),
                ));
            }
            taken.extend(&picks);
            flights.push(Flight {
                side,
                squadron: s.squadron.clone(),
                from: s.from.clone(),
                planes: picks,
                mission: s.mission.clone(),
                pilots: BTreeMap::new(),
                to: self.air_mission_hex(&s.mission),
                night: s.night,
                scrambled: false,
                fought: false,
            });
        }
        if self.air_joint() {
            self.air_check_loads(data, side, &flights)?;
        }
        self.air_check_freight(data, side, &flights)?;
        let mut landing: BTreeMap<HexId, usize> = BTreeMap::new();
        for (unit, (to, planes)) in &carried {
            let p = &self.pieces[*unit];
            if !p.kind.is_supply() {
                continue;
            }
            let need = self.air_supply_planes(side, unit);
            if *planes < need {
                return Err(refuse(
                    "47.35",
                    format!("{unit} takes {need} transports, not {planes}"),
                ));
            }
            let at = air.facilities[*to].at.hex().expect("checked").clone();
            let n = landing.entry(at.clone()).or_default();
            *n += 1;
            if let Some(e) = self.supply_stack_refusal(data, p.kind, &at, *n) {
                return Err(e);
            }
        }
        // 43.1: transfers may not strip the Mediterranean bases.
        let moves = flights
            .iter()
            .filter_map(|f| match &f.mission {
                Mission::Transfer { to } => Some((f, to.as_str())),
                _ => None,
            })
            .flat_map(|(f, to)| f.planes.iter().map(move |id| (*id, to)))
            .collect::<BTreeMap<u32, &str>>();
        if side == Side::Axis && !moves.is_empty() {
            self.air_check_basing(&moves)?;
        }
        Ok(flights)
    }

    pub(super) fn check_sorties(
        &self,
        data: &Data,
        side: Side,
        sorties: &[Sortie],
    ) -> Result<(), Illegal> {
        self.plan_flights(data, side, sorties).map(|_| ())
    }

    /// Both sides' committed missions take off, all at once, and the
    /// transfers land. Whether anything is left in the air.
    pub(super) fn air_launch(&mut self, data: &Data, events: &mut Vec<Event>) -> bool {
        let committed = std::mem::take(&mut self.air_mut().committed);
        let first = self.player_a.unwrap_or(Side::Axis);
        let mut flights = Vec::new();
        for side in [first, first.other()] {
            if let Some(sorties) = committed.get(&side) {
                // Checked when committed, and nothing has changed since.
                flights.extend(self.plan_flights(data, side, sorties).unwrap_or_default());
            }
        }
        for f in &flights {
            self.air_take_off(data, f);
        }
        self.air_crew(data, &mut flights);
        for f in &flights {
            let Mission::Transfer { to } = &f.mission else {
                continue;
            };
            let air = self.air_mut();
            for id in &f.planes {
                air.aircraft.get_mut(id).expect("picked").facility = to.clone();
            }
            events.push(Event::Air(AirEvent::Transferred {
                side: f.side,
                squadron: f.squadron.clone(),
                from: f.from.clone(),
                to: to.clone(),
                planes: f.planes.len() as u32,
            }));
        }
        flights.retain(|f| !matches!(f.mission, Mission::Transfer { .. }));
        let up = !flights.is_empty();
        self.air_mut().sky = up.then(|| super::Sky {
            flights,
            ..Default::default()
        });
        up
    }

    /// The day's missions, then the night's (39.41, 41.44): air combat,
    /// flak, what each came to do, and the flight home.
    pub(super) fn air_resolve(&mut self, data: &Data, events: &mut Vec<Event>) {
        let Some(sky) = self.air_mut().sky.take() else {
            return;
        };
        let airborne: BTreeSet<u32> = sky.flights.iter().flat_map(|f| f.planes.clone()).collect();
        for night in [false, true] {
            let flights: Vec<Flight> = sky
                .flights
                .iter()
                .filter(|f| f.night == night)
                .cloned()
                .collect();
            if flights.is_empty() {
                continue;
            }
            let sent = flights.clone();
            let flights = self.air_engagements(data, flights, &sky, events);
            let flights = self.air_box_defence(data, flights, night, events);
            let flights = self.air_flak(data, flights, night, events);
            self.air_transport(&flights, events);
            self.air_drop(data, &flights, events);
            self.air_supply_flights(data, &flights, &sent, events);
            self.air_reconnaissance(data, &flights, events);
            self.air_attacks(data, &flights, &airborne, events);
            self.air_return(data, &flights, events);
        }
    }

    /// 37.23: planes whose base can no longer take them go to another
    /// facility in range of it, or crash-land.
    pub(super) fn air_return(&mut self, data: &Data, flights: &[Flight], events: &mut Vec<Event>) {
        for f in flights {
            if matches!(f.mission, Mission::Transfer { .. }) {
                continue;
            }
            let base = &self.air_ref().facilities[&f.from];
            if base.side == f.side && base.level > 0 {
                continue;
            }
            let at = base.at.clone();
            let range = f
                .planes
                .iter()
                .map(|id| self.air_type(data, *id).range)
                .min()
                .unwrap_or(0);
            let boat = base.kind.takes_flying_boats();
            let other = self
                .air_ref()
                .facilities
                .iter()
                .filter(|(_, g)| {
                    g.side == f.side && g.level > 0 && g.kind.takes_flying_boats() == boat
                })
                .filter_map(|(id, g)| flight::distance(data, &at, &g.at).map(|d| (d, id)))
                .filter(|(d, _)| *d <= range)
                .min()
                .map(|(_, id)| id.clone());
            match other {
                Some(to) => {
                    let air = self.air_mut();
                    for id in &f.planes {
                        air.aircraft.get_mut(id).expect("picked").facility = to.clone();
                    }
                }
                None => self.air_crash_land(data, f.side, &f.squadron, &f.planes, events),
            }
        }
    }

    /// The usable field of `side` nearest the one `plane` flew from.
    fn air_crash_field(&self, data: &Data, side: Side, plane: u32) -> Option<String> {
        let air = self.air_ref();
        let a = &air.aircraft[&plane];
        let boat = super::setup::is_flying_boat(&data.air.types[&a.type_id].name);
        let from = &air.facilities[&a.facility].at;
        air.facilities
            .iter()
            .filter(|(id, f)| {
                **id != a.facility
                    && f.side == side
                    && f.level > 0
                    && f.kind.takes_flying_boats() == boat
            })
            .filter_map(|(id, f)| Some((super::flight::distance(data, from, &f.at)?, id)))
            .min()
            .map(|(_, id)| id.clone())
    }

    /// 37.23's crash landing: on 1-3 the plane and pilot survive, on 4-6
    /// the plane is lost and a second die of 1-2 saves the pilot.
    pub(super) fn air_crash_land(
        &mut self,
        data: &Data,
        side: Side,
        squadron: &str,
        planes: &[u32],
        events: &mut Vec<Event>,
    ) {
        let (mut saved, mut lost, mut pilots) = (0, 0, 0);
        // 37.23: back to a pilot a Game-Turn after the crash.
        let until = self.air_now_stage() + 3;
        for id in planes {
            let piloted = self.air_type(data, *id).class == AircraftClass::Fighter;
            let intact = self.rng.d6() <= 3;
            let survives = intact || self.rng.d6() <= 2;
            // It comes down as close to another field as it can get.
            let near = self.air_crash_field(data, side, *id);
            let air = self.air_mut();
            let a = air.aircraft.get_mut(id).expect("picked");
            if intact {
                a.condition = Condition::Down;
                if let Some(field) = near {
                    a.facility = field;
                }
                saved += 1;
            } else {
                a.condition = Condition::Destroyed;
                lost += 1;
            }
            // A plane that survives brings its pilot back with it.
            if piloted && !intact {
                let s = air.squadrons.get_mut(squadron).expect("own");
                // The least rated are the ones at risk.
                if let Some((&rating, count)) = s.pilots.iter_mut().next() {
                    *count -= 1;
                    if *count == 0 {
                        s.pilots.remove(&rating);
                    }
                    if survives {
                        air.recovering.push(Recovering {
                            squadron: squadron.to_owned(),
                            rating,
                            until,
                        });
                    } else {
                        *air.pilots_lost.entry(side).or_default() += 1;
                        pilots += 1;
                    }
                }
            }
        }
        events.push(Event::Air(AirEvent::CrashLanded {
            side,
            squadron: squadron.to_owned(),
            planes_saved: saved,
            planes_lost: lost,
            pilots_lost: pilots,
        }));
    }

    /// The units in `hex` that 41.31 and 42.24 count, as (id, size in
    /// battalion equivalents): a brigade is three, any other counter one.
    pub(super) fn air_battalions(&self, side: Side, hex: &HexId) -> Vec<(PieceId, u32)> {
        self.pieces
            .values()
            .filter(|p| p.side == side && p.kind == PieceKind::Combat && p.hex() == Some(hex))
            .filter(|p| !p.hidden && p.toe > 0)
            .map(|p| {
                let brigade = p.equivalent == Some(cna_data::characteristics::Equivalent::Brigade);
                (p.id.clone(), if brigade { 3 } else { 1 })
            })
            .collect()
    }
}
