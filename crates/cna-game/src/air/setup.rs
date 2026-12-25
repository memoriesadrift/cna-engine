//! The air set-up (59.3x, 60.32, 60.42, 60.46): facilities, squadrons of
//! one type each with their SGSUs, pilots, and where they all start. The
//! engine lays out a legal set-up; each side may rebase and reassign
//! pilots before it passes.

use super::{AirEvent, AirState, Aircraft, Condition, Facility, Sgsu, Site, Squadron};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece};
use crate::state::GameState;
use anyhow::{Context, Result};
use cna_data::air::{
    AircraftClass, FacilityEntry, FacilityType, Force, MaltaAir, PilotCounts, PlaneRow, SideAir,
    Stationed,
};
use cna_data::map::HexId;
use cna_data::oa::Nation;
use cna_data::scenario::Placement;
use cna_data::scenario::{Locator, Side};
use cna_data::time::GameTime;
use std::collections::{BTreeMap, BTreeSet};

/// Malta's starting capacity levels (60.46 gives five, "spread as the
/// player wishes"): the engine's spread.
const MALTA_LEVELS: [(&str, u32); 4] = [("luqa", 2), ("hal-far", 1), ("takali", 1), ("safi", 1)];

/// How far behind the frontier the default set-up stands, in hexes.
const STANDOFF: u32 = 15;

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Axis => "axis",
        Side::Cw => "cw",
    }
}

pub(super) fn is_flying_boat(name: &str) -> bool {
    ["Sunderland", "501", "506", "196"]
        .iter()
        .any(|m| name.contains(m))
}

/// The on-map airfields a side starts with, for supply units the
/// scenario spreads over them (60.93).
pub(crate) fn resolve_facility_placements(air: &AirState, pieces: &mut [Piece]) {
    for p in pieces {
        let Location::Pending(placement) = &mut p.location else {
            continue;
        };
        for locator in &mut placement.locators {
            if *locator != Locator::AirFacility {
                continue;
            }
            let hexes = air
                .facilities
                .values()
                .filter(|f| f.side == p.side && f.kind == FacilityType::Airfield)
                .filter_map(|f| f.at.hex().cloned())
                .collect();
            *locator = Locator::Hexes(hexes);
        }
    }
}

/// Whether `hex` will do for a facility of `kind` placed as `placement`
/// says: flying boats need the coast, and nothing stands in the sea or a
/// salt marsh.
fn site_allowed(
    data: &Data,
    kind: FacilityType,
    placement: &Placement,
    hex: &HexId,
    near: &mut crate::place::Near,
) -> bool {
    let Some(h) = data.map.hex(hex) else {
        return false;
    };
    // A named place is where the scenario says, whatever the ground.
    let named = matches!(placement.sole(), Some(Locator::Place(_)));
    let terrain = h.terrain.name();
    (named || (terrain != "sea" && !terrain.contains("marsh")))
        && (!kind.takes_flying_boats() || h.coastal)
        && crate::place::allowed_near(data, placement, hex, near)
}

/// How many of a row's planes start refitted.
fn fit_of(force: &Force, row: &PlaneRow) -> u32 {
    row.refitted
        .unwrap_or(if force.all_refitted { row.available } else { 0 })
}

/// The bombers 43.1 keeps in the Mediterranean: He 111, Ju 88D, Fw 200.
pub(super) fn is_mediterranean_bomber(type_id: &str) -> bool {
    [
        "aircraft:de:he-111",
        "aircraft:de:ju-88d",
        "aircraft:de:fw-200-c",
    ]
    .contains(&type_id)
}

/// The Game-Turn from which half of them stand on Crete (43.13).
pub(super) const CRETE_FROM: u8 = 35;

/// 43.1: of `all` such bombers, `med` in Italy, Sicily or Crete and
/// `crete` on Crete at Game-Turn `turn`; whether that will do.
pub(super) fn basing_ok(turn: u8, all: u32, med: u32, crete: u32) -> bool {
    med * 4 >= all * 3 && (turn < CRETE_FROM || crete * 2 >= all)
}

struct Builder<'d> {
    data: &'d Data,
    /// Where each side's units start, by `Side as usize`.
    fronts: [Vec<HexId>; 2],
    /// Hexes from each side's front, walked once.
    distances: [Option<BTreeMap<HexId, u32>>; 2],
    air: AirState,
    next_aircraft: u32,
    next_sgsu: u32,
    squadrons: BTreeMap<Side, u32>,
}

impl Builder<'_> {
    fn squadron(&mut self, side: Side, type_id: &str) -> Result<String> {
        let t = self
            .data
            .air
            .types
            .get(type_id)
            .with_context(|| format!("no aircraft type {type_id}"))?;
        let n = self.squadrons.entry(side).or_default();
        *n += 1;
        let id = format!("air:{}:s{n}", side_name(side));
        self.air.squadrons.insert(
            id.clone(),
            Squadron {
                side,
                nation: t.nation,
                pilots: BTreeMap::new(),
                refit_tried: false,
                sorties: 0,
            },
        );
        Ok(id)
    }

    fn planes(&mut self, squadron: &str, type_id: &str, count: u32, refitted: u32) {
        for i in 0..count {
            self.next_aircraft += 1;
            self.air.aircraft.insert(
                self.next_aircraft,
                Aircraft {
                    type_id: type_id.to_owned(),
                    squadron: squadron.to_owned(),
                    facility: String::new(),
                    condition: Condition::Active,
                    refitted: i < refitted,
                    // 59.32: every plane begins fuelled and armed.
                    fuelled: true,
                    armed: true,
                    until: 0,
                    owes_repair: false,
                },
            );
        }
    }

    /// The squadrons of one force: a type per squadron, at most its full
    /// complement (35.23), the Free French types sharing (60.42).
    fn form(&mut self, side: Side, force: &Force) -> Result<Vec<String>> {
        let turn = self.data.scenario.start.game_turn;
        let mut formed = Vec::new();
        let shares = |p: &&PlaneRow| force.free_french_same_squadron.contains(&p.printed);
        for row in force.planes.iter().filter(|p| !shares(p)) {
            let nation = self
                .data
                .air
                .types
                .get(&row.aircraft_id)
                .with_context(|| format!("no aircraft type {}", row.aircraft_id))?
                .nation;
            let (_, full) = AirState::complement(nation, turn);
            let (mut left, mut fit) = (row.available, fit_of(force, row));
            while left > 0 {
                let n = left.min(full);
                let id = self.squadron(side, &row.aircraft_id)?;
                self.planes(&id, &row.aircraft_id, n, fit.min(n));
                left -= n;
                fit -= fit.min(n);
                formed.push(id);
            }
        }
        let shared: Vec<&PlaneRow> = force.planes.iter().filter(shares).collect();
        if let Some(first) = shared.first() {
            let id = self.squadron(side, &first.aircraft_id)?;
            for row in &shared {
                self.planes(&id, &row.aircraft_id, row.available, fit_of(force, row));
            }
            formed.push(id);
        }
        Ok(formed)
    }

    /// Pilots to fighter squadrons, best first, each up to one a plane.
    fn pilots(&mut self, squadrons: &[String], pilots: &PilotCounts) {
        let mut room: Vec<(String, u32)> = squadrons
            .iter()
            .filter_map(|s| {
                let planes: Vec<&Aircraft> = self
                    .air
                    .aircraft
                    .values()
                    .filter(|a| &a.squadron == s)
                    .collect();
                let fighter = planes
                    .iter()
                    .any(|a| self.data.air.types[&a.type_id].class == AircraftClass::Fighter);
                fighter.then(|| (s.clone(), planes.len() as u32))
            })
            .collect();
        if room.is_empty() {
            return;
        }
        let mut at = 0;
        for (&rating, &count) in pilots.iter().rev() {
            for _ in 0..count {
                while at + 1 < room.len() && room[at].1 == 0 {
                    at += 1;
                }
                let (squadron, left) = &mut room[at];
                *left = left.saturating_sub(1);
                let s = self.air.squadrons.get_mut(squadron).expect("formed");
                *s.pilots.entry(rating).or_default() += 1;
            }
        }
    }

    /// The squadrons standing at each facility.
    fn used(&self) -> BTreeMap<String, u32> {
        let mut at: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for a in self.air.aircraft.values() {
            if !a.facility.is_empty() {
                at.entry(&a.facility).or_default().insert(&a.squadron);
            }
        }
        at.into_iter()
            .map(|(f, s)| (f.to_owned(), s.len() as u32))
            .collect()
    }

    fn stand(&mut self, squadron: &str, facility: &str) {
        for a in self.air.aircraft.values_mut() {
            if a.squadron == squadron {
                facility.clone_into(&mut a.facility);
            }
        }
    }

    fn planes_of(&self, squadron: &str) -> usize {
        self.air
            .aircraft
            .values()
            .filter(|a| a.squadron == squadron)
            .count()
    }

    fn boat(&self, squadron: &str) -> bool {
        self.air
            .aircraft
            .values()
            .find(|a| a.squadron == squadron)
            .is_some_and(|a| is_flying_boat(&self.data.air.types[&a.type_id].name))
    }

    /// Stands each squadron, with an SGSU while they last, at the first
    /// facility in `order` still under its capacity (59.35).
    fn base(&mut self, side: Side, squadrons: &[String], order: &[String], sgsus: u32) {
        let mut used = self.used();
        let mut numbered = 0;
        let mut facilities = Vec::new();
        for squadron in squadrons {
            let boat = self.boat(squadron);
            // One squadron a facility first, then a second round, and so
            // on, so they spread out.
            let found = (1..=6u32).find_map(|round| {
                order.iter().find(|id| {
                    let f = &self.air.facilities[*id];
                    let n = used.get(*id).copied().unwrap_or(0);
                    f.kind.takes_flying_boats() == boat && n < round && n < f.level
                })
            });
            let facility = found
                .or_else(|| {
                    order
                        .iter()
                        .find(|id| self.air.facilities[*id].kind.takes_flying_boats() == boat)
                })
                .unwrap_or(&order[0])
                .clone();
            *used.entry(facility.clone()).or_default() += 1;
            self.stand(squadron, &facility);
            facilities.push((facility, squadron.clone()));
        }
        for (facility, squadron) in facilities.iter().take(sgsus as usize) {
            numbered += 1;
            self.sgsu(side, facility, Some(squadron.clone()));
        }
        // Spare SGSUs stand wherever a facility still has room (36.12).
        let mut spare = sgsus.saturating_sub(numbered);
        for id in order {
            let held = used.get(id).copied().unwrap_or(0);
            for _ in held..self.air.facilities[id].level {
                if spare == 0 {
                    return;
                }
                spare -= 1;
                self.sgsu(side, id, None);
            }
        }
    }

    fn sgsu(&mut self, side: Side, facility: &str, squadron: Option<String>) {
        self.next_sgsu += 1;
        self.air.sgsus.insert(
            format!("air:{}:g{}", side_name(side), self.next_sgsu),
            Sgsu {
                side,
                facility: facility.to_owned(),
                squadron,
                refuelled: 0,
                armed: 0,
                at: None,
                moved: false,
                fallback: None,
                refitted: 0,
            },
        );
    }

    /// 34.82's limit where a scenario gives no number: a crew for each
    /// squadron standing on the map.
    fn crews_on_map(&self, squadrons: &[String]) -> u32 {
        squadrons
            .iter()
            .filter(|s| {
                self.air.aircraft.values().any(|a| {
                    a.squadron == **s && self.air.facilities[&a.facility].at.hex().is_some()
                })
            })
            .count() as u32
    }

    /// One side's forces in Africa, and the Germans' beside them.
    fn africa(&mut self, side: Side, block: &SideAir, order: &[String]) -> Result<()> {
        let force = block.africa();
        if !force.squadrons.is_empty() {
            return self.station(side, force);
        }
        let squadrons = self.form(side, force)?;
        self.pilots(&squadrons, &force.pilots);
        let crews = force.sgsu;
        self.base(side, &squadrons, order, crews.unwrap_or(0));
        if crews.is_none() {
            self.crew_all(side, &squadrons);
        }
        if side == Side::Axis {
            self.germans(block, order)?;
        }
        Ok(())
    }

    /// A crew for each squadron on the map that has none.
    fn crew_all(&mut self, side: Side, squadrons: &[String]) {
        let mut room = self.crews_on_map(squadrons);
        for squadron in squadrons {
            let Some(a) = self.air.aircraft.values().find(|a| &a.squadron == squadron) else {
                continue;
            };
            let facility = a.facility.clone();
            if room > 0 && self.air.facilities[&facility].at.hex().is_some() {
                room -= 1;
                self.sgsu(side, &facility, Some(squadron.clone()));
            }
        }
    }

    /// The German force (60.x, 61.42, 62.43, 63.43): listed, taken from
    /// the reinforcement chart, or standing on Crete.
    fn germans(&mut self, block: &SideAir, order: &[String]) -> Result<()> {
        let start = self.data.scenario.start.game_turn;
        let mut rows = block.german_planes.clone();
        rows.extend(block.german.iter().flatten().cloned());
        // 61.42 lists none: all the chart has sent before it opens.
        if block.german.is_none() && block.german_planes.is_empty() && block.crete.is_empty() {
            rows = due_before(self.data, start);
        }
        let force = Force {
            planes: rows,
            all_refitted: true,
            ..Force::default()
        };
        let africa = self.form(Side::Axis, &force)?;
        let mut german = africa.clone();
        let (bombers, others): (Vec<String>, Vec<String>) = africa.into_iter().partition(|s| {
            self.air
                .aircraft
                .values()
                .any(|a| &a.squadron == s && is_mediterranean_bomber(&a.type_id))
        });
        // 43.1: the long-range bombers across the sea; half on Crete once
        // they must be, the rest in Sicily.
        let all: usize = bombers.iter().map(|s| self.planes_of(s)).sum();
        let mut on_crete_now = 0;
        for s in &bombers {
            let crete = start >= CRETE_FROM && on_crete_now * 2 < all;
            let home = if crete { "crete" } else { "sicily" };
            if self.air.facilities.contains_key(home) {
                if crete {
                    on_crete_now += self.planes_of(s);
                }
                self.stand(s, home);
            } else {
                self.base(Side::Axis, std::slice::from_ref(s), order, 0);
            }
        }
        self.base(Side::Axis, &others, order, 0);
        let crete = Force {
            planes: block.crete.clone(),
            ..Force::default()
        };
        let on_crete = self.form(Side::Axis, &crete)?;
        anyhow::ensure!(
            on_crete.is_empty() || self.air.facilities.contains_key("crete"),
            "German planes on Crete, and no Crete base"
        );
        for s in &on_crete {
            self.stand(s, "crete");
        }
        german.extend(on_crete);
        if let Some(pilots) = &block.german_pilots {
            self.pilots(&german, pilots);
        }
        match block.german_sgsu {
            // Crews for the squadrons in Africa; spares where there is room.
            Some(n) => {
                let mut left = n;
                for squadron in &others {
                    let Some(a) = self.air.aircraft.values().find(|a| &a.squadron == squadron)
                    else {
                        continue;
                    };
                    let facility = a.facility.clone();
                    if left > 0 {
                        left -= 1;
                        self.sgsu(Side::Axis, &facility, Some(squadron.clone()));
                    }
                }
            }
            None => self.crew_all(Side::Axis, &others),
        }
        Ok(())
    }

    /// The facility a stationed force names.
    fn station_at(&mut self, side: Side, s: &Stationed) -> Result<Vec<String>> {
        let mine = |b: &Builder, f: &dyn Fn(&str, &Facility) -> bool| -> Vec<String> {
            b.air
                .facilities
                .iter()
                .filter(|(id, x)| x.side == side && f(id, x))
                .map(|(id, _)| id.clone())
                .collect()
        };
        let name = s
            .name
            .as_deref()
            .map(|n| n.trim_end_matches(" (off-map)").to_lowercase());
        let mut found = match &s.hex {
            Some(h) => mine(self, &|_, f| f.at.hex() == Some(h)),
            None => Vec::new(),
        };
        if found.is_empty()
            && let Some(p) = s.place.as_deref().and_then(|p| self.data.map.place(p))
        {
            found = mine(self, &|_, f| {
                f.at.hex().is_some_and(|h| p.hexes.contains(h))
            });
        }
        if found.is_empty()
            && let Some(name) = &name
        {
            found = mine(self, &|id, f| {
                id == name.replace(' ', "-") || f.name.to_lowercase() == *name
            });
        }
        // Printed with a squadron but no field of its own: a strip there.
        if found.is_empty() {
            let hex = s
                .hex
                .clone()
                .or_else(|| {
                    let p = self.data.map.place(s.place.as_deref()?)?;
                    p.hexes.first().cloned()
                })
                .with_context(|| format!("no field for {:?}", s.name))?;
            let id = hex.to_string();
            self.air.facilities.insert(
                id.clone(),
                Facility {
                    side,
                    name: s.name.clone().unwrap_or_else(|| id.clone()),
                    kind: FacilityType::LandingStrip,
                    at: Site::Hex(hex),
                    level: FacilityType::LandingStrip.max_capacity(),
                    busy: BTreeSet::new(),
                },
            );
            found.push(id);
        }
        Ok(found)
    }

    /// Moves a squadron a full field cannot hold (59.35) to the nearest
    /// field with room.
    fn overflow(&mut self, side: Side, squadrons: &[String]) {
        for squadron in squadrons {
            let used = self.used();
            let Some(a) = self.air.aircraft.values().find(|a| &a.squadron == squadron) else {
                continue;
            };
            let here = &self.air.facilities[&a.facility];
            if used[&a.facility] <= here.level {
                continue;
            }
            let Some(from) = here.at.hex() else {
                continue;
            };
            let boat = here.kind.takes_flying_boats();
            let room = self
                .air
                .facilities
                .iter()
                .filter(|(id, f)| {
                    f.side == side
                        && f.kind.takes_flying_boats() == boat
                        && used.get(*id).copied().unwrap_or(0) < f.level
                })
                .filter_map(|(id, f)| {
                    let d = self.data.map.distance(from, f.at.hex()?, 200)?;
                    Some((d, id.clone()))
                })
                .min();
            if let Some((_, id)) = room {
                self.stand(squadron, &id);
            }
        }
    }

    /// A force stationed place by place (61.33, 63.33).
    fn station(&mut self, side: Side, force: &Force) -> Result<()> {
        let mut all = Vec::new();
        for s in &force.squadrons {
            let at = self.station_at(side, s)?;
            let mut types: Vec<(String, u32)> = s
                .planes
                .iter()
                .map(|p| (p.aircraft_id.clone(), p.count))
                .collect();
            if let (Some(t), Some(n)) = (&s.aircraft_id, s.available) {
                types.push((t.clone(), n));
            }
            let rows = types
                .into_iter()
                .map(|(aircraft_id, available)| PlaneRow {
                    printed: aircraft_id.clone(),
                    aircraft_id,
                    available,
                    refitted: None,
                })
                .collect();
            let here = Force {
                planes: rows,
                all_refitted: force.all_refitted,
                ..Force::default()
            };
            let squadrons = self.form(side, &here)?;
            self.base(side, &squadrons, &at, 0);
            self.overflow(side, &squadrons);
            let mut crews = s.sgsu.unwrap_or(0);
            if force.one_sgsu_per_squadron {
                crews = squadrons.len() as u32;
            }
            let mut used = 0;
            for squadron in squadrons.iter().take(crews as usize) {
                let Some(a) = self.air.aircraft.values().find(|a| &a.squadron == squadron) else {
                    continue;
                };
                let facility = a.facility.clone();
                if self.air.facilities[&facility].at.hex().is_some() {
                    self.sgsu(side, &facility, Some(squadron.clone()));
                    used += 1;
                }
            }
            // The rest of the crews printed there stand by.
            for spare in used..crews {
                let facility = at[spare as usize % at.len()].clone();
                if self.air.facilities[&facility].at.hex().is_some() {
                    self.sgsu(side, &facility, None);
                }
            }
            all.extend(squadrons);
        }
        self.pilots(&all, &force.pilots);
        Ok(())
    }

    /// Malta's fields and aircraft (44.1, 60.46).
    fn malta(&mut self, side: Side, malta: &MaltaAir, force: &Force) -> Result<()> {
        let boats = malta.planes.iter().any(|r| {
            self.data
                .air
                .types
                .get(&r.aircraft_id)
                .is_some_and(|t| is_flying_boat(&t.name))
        });
        let levels: Vec<(&str, u32)> = match malta.facility_levels {
            // Dealt round the fields, a basin first where boats need one.
            Some(total) => {
                let mut fields = vec!["luqa", "hal-far", "takali", "safi"];
                if boats {
                    fields.insert(0, "kalafrana");
                }
                let mut levels = vec![0; fields.len()];
                let spread = if total == 5 && !boats {
                    // 60.46's five, as the engine has always dealt them.
                    levels = MALTA_LEVELS.iter().map(|(_, n)| *n).collect();
                    0
                } else {
                    total
                };
                for n in 0..spread as usize {
                    let i = n % fields.len();
                    levels[i] += 1;
                }
                fields.into_iter().zip(levels).collect()
            }
            // Standard: each as built (44.13).
            None => self
                .data
                .air
                .fixed
                .iter()
                .filter(|f| f.area == "malta")
                .filter_map(|f| Some((f.id.as_str(), f.max_capacity?)))
                .collect(),
        };
        let mut fields = Vec::new();
        for (id, level) in levels {
            let (id, mut f) = self.fixed(side, id)?;
            f.level = level;
            f.at = Site::Away("malta".to_owned());
            self.air.facilities.insert(id.clone(), f);
            fields.push(id);
        }
        self.air.malta_aa = malta.aa_points;
        let mut squadrons = Vec::new();
        for row in &malta.planes {
            let (_, full) = AirState::complement(Nation::Cw, self.data.scenario.start.game_turn);
            let ready = row
                .ready
                .unwrap_or(if malta.all_refitted || force.all_refitted {
                    row.count
                } else {
                    0
                });
            let (mut left, mut fit) = (row.count, ready);
            while left > 0 {
                let n = left.min(full);
                let id = self.squadron(side, &row.aircraft_id)?;
                self.planes(&id, &row.aircraft_id, n, fit.min(n));
                left -= n;
                fit -= fit.min(n);
                squadrons.push(id);
            }
        }
        self.pilots(&squadrons, &malta.pilots);
        // 44.12: Malta's squadrons need no SGSU.
        self.base(side, &squadrons, &fields, 0);
        Ok(())
    }

    /// One side's facilities, in the scenario's order: airfields, then
    /// the rest.
    fn facilities(&mut self, side: Side, entries: &[FacilityEntry]) -> Result<Vec<String>> {
        let mut order = Vec::new();
        let mut placed = 0;
        for e in entries {
            if let FacilityEntry::Placed {
                kind,
                count,
                placement,
                name,
            } = e
            {
                for _ in 0..*count {
                    placed += 1;
                    let id = format!("air:{}:f{placed}", side_name(side));
                    let hex = self
                        .site_for(side, *kind, placement)
                        .with_context(|| format!("{id}: nowhere to place it"))?;
                    let name = name.clone().unwrap_or_else(|| hex.to_string());
                    self.air.facilities.insert(
                        id.clone(),
                        Facility {
                            side,
                            name,
                            kind: *kind,
                            at: Site::Hex(hex),
                            level: kind.max_capacity(),
                            busy: BTreeSet::new(),
                        },
                    );
                    order.push(id);
                }
                continue;
            }
            let (id, facility) = match e {
                FacilityEntry::Placed { .. } => unreachable!("placed above"),
                FacilityEntry::AtHex { kind, hex, name } => (
                    hex.to_string(),
                    Facility {
                        side,
                        name: name.clone().unwrap_or_else(|| hex.to_string()),
                        kind: *kind,
                        at: Site::Hex(hex.clone()),
                        level: kind.max_capacity(),
                        busy: BTreeSet::new(),
                    },
                ),
                FacilityEntry::Fixed { fixed, capacity } => {
                    let (id, mut f) = self.fixed(side, fixed)?;
                    if let Some(c) = capacity {
                        f.level = *c;
                    }
                    (id, f)
                }
            };
            self.air.facilities.insert(id.clone(), facility);
            order.push(id);
        }
        // The default lays squadrons out forward, but not on the
        // frontier: by distance to the nearest enemy air facility,
        // those closer than `STANDOFF` after the rest, off the map last.
        let enemy: Vec<HexId> = self
            .data
            .air
            .sides
            .get(side_name(side.other()))
            .into_iter()
            .flat_map(|s| &s.facilities)
            .filter_map(|f| match f {
                FacilityEntry::AtHex { hex, .. } => Some(hex.clone()),
                FacilityEntry::Fixed { .. } | FacilityEntry::Placed { .. } => None,
            })
            .collect();
        let from_enemy = self.data.map.distance_field(&enemy, 600);
        order.sort_by_cached_key(|id| {
            let hex = self.air.facilities[id].at.hex();
            let near = hex.and_then(|h| from_enemy.get(h).copied());
            match near {
                Some(d) => (false, d < STANDOFF, d),
                None => (true, false, 0),
            }
        });
        Ok(order)
    }

    /// The hex the engine gives a facility the owner places (59.2): in
    /// the placement, on land, alone there, by preference in a town or
    /// village, then behind the front but no farther than need be.
    fn site_for(&mut self, side: Side, kind: FacilityType, placement: &Placement) -> Option<HexId> {
        let map = &self.data.map;
        let enemy = side.other() as usize;
        let from_enemy = self.distances[enemy]
            .get_or_insert_with(|| map.distance_field(&self.fronts[enemy], 600));
        let taken: BTreeSet<&HexId> = self
            .air
            .facilities
            .values()
            .filter_map(|f| f.at.hex())
            .collect();
        // Best first, so that only a few hexes are judged.
        let mut hexes: Vec<_> = map
            .hexes()
            .filter(|h| !taken.contains(&h.id))
            .map(|h| {
                let d = from_enemy.get(&h.id).copied().unwrap_or(u32::MAX);
                ((h.settlement.is_none(), d < STANDOFF, d), h)
            })
            .collect();
        hexes.sort_by(|a, b| (a.0, &a.1.id).cmp(&(b.0, &b.1.id)));
        let mut near = BTreeMap::new();
        hexes
            .into_iter()
            .find(|(key, h)| {
                placement
                    .not_within
                    .as_ref()
                    .is_none_or(|n| key.2 > n.hexes)
                    && site_allowed(self.data, kind, placement, &h.id, &mut near)
            })
            .map(|(_, h)| h.id.clone())
    }

    fn fixed(&self, side: Side, id: &str) -> Result<(String, Facility)> {
        let row = self.data.air.fixed.iter().find(|f| f.id == id);
        let (name, kind, max) = match row {
            Some(r) => (r.name.clone(), r.kind, r.max_capacity),
            None => {
                let base = self
                    .data
                    .air
                    .off_map
                    .commonwealth_bases
                    .iter()
                    .find(|b| b.id == id)
                    .with_context(|| format!("no fixed air facility {id}"))?;
                let kind = if base.flying_boat_basin {
                    FacilityType::FlyingBoatBasin
                } else {
                    FacilityType::Airfield
                };
                (base.name.clone(), kind, base.max_squadrons)
            }
        };
        Ok((
            id.to_owned(),
            Facility {
                side,
                name,
                kind,
                at: Site::Away(if MALTA_LEVELS.iter().any(|(m, _)| *m == id) {
                    "malta".to_owned()
                } else {
                    id.to_owned()
                }),
                // The off-map Mediterranean boxes have no printed limit.
                level: max.unwrap_or(99),
                busy: BTreeSet::new(),
            },
        ))
    }
}

/// The Air Game's opening state.
pub(crate) fn build(data: &Data, pieces: &[Piece]) -> Result<AirState> {
    let mut fronts = [Vec::new(), Vec::new()];
    for p in pieces {
        if let Location::Hex(h) = &p.location {
            fronts[p.side as usize].push(h.clone());
        }
    }
    let mut b = Builder {
        data,
        fronts,
        distances: [None, None],
        air: AirState {
            facilities: BTreeMap::new(),
            squadrons: BTreeMap::new(),
            sgsus: BTreeMap::new(),
            aircraft: BTreeMap::new(),
            unconfirmed: BTreeSet::new(),
            refit_from: BTreeMap::new(),
            phase_opened: None,
            committed: BTreeMap::new(),
            pinned: BTreeSet::new(),
            forts_hit: BTreeSet::new(),
            scrambled_out: BTreeSet::new(),
            recovering: Vec::new(),
            pilots_lost: BTreeMap::new(),
            malta_aa: 0,
            tactics: BTreeMap::new(),
            flak_reserve: BTreeMap::new(),
            reinforced_turn: None,
            reinforced: 0,
            pilots_arrived: 0,
            pilots_withdrawn: 0,
            marseille: false,
            arrival_base: BTreeMap::new(),
            withdraw_named: BTreeSet::new(),
            owed: Vec::new(),
            called: Vec::new(),
            sgsus_lost: Vec::new(),
            strategic: BTreeSet::new(),
            convoys: Vec::new(),
            found: BTreeSet::new(),
            depots: BTreeSet::new(),
            trucks_due: Vec::new(),
            raid: None,
            levels_used: [0; 4],
            sky: None,
            flown_in: BTreeSet::new(),
            raided: BTreeSet::new(),
            ports: BTreeMap::new(),
            box_ports: BTreeMap::new(),
            dropped: BTreeMap::new(),
            crew_trucks: BTreeMap::new(),
            malta_diverted: None,
            freight_down: Vec::new(),
            stores_due: Vec::new(),
            unsupplied: BTreeSet::new(),
            stores_owed: BTreeSet::new(),
            strategic_due: false,
            roads_cut: BTreeSet::new(),
            rail_cut: BTreeSet::new(),
        },
        next_aircraft: 0,
        next_sgsu: 0,
        squadrons: BTreeMap::new(),
    };
    for side in [Side::Axis, Side::Cw] {
        let block = data
            .air
            .sides
            .get(side_name(side))
            .with_context(|| format!("{}: no {side} air set-up", data.slug()))?;
        b.next_sgsu = 0;
        let order = b.facilities(side, &block.facilities)?;
        anyhow::ensure!(!order.is_empty(), "{side}: no air facilities");
        let force = block.africa();
        b.africa(side, block, &order)?;
        if let Some(malta) = &block.malta {
            b.malta(side, malta, force)?;
        }
        let start = data.scenario.start;
        let from = block
            .refit_from
            .as_ref()
            .map_or(start, |r| GameTime::new(r.game_turn, r.opstage));
        b.air.refit_from.insert(side, from);
        b.air.unconfirmed.insert(side);
    }
    Ok(b.air)
}

/// The German planes the chart has sent by Game-Turn `start` (61.42),
/// each month dealt over its Game-Turns as arrivals are.
fn due_before(data: &Data, start: u8) -> Vec<PlaneRow> {
    let mut by_type: BTreeMap<&str, u32> = BTreeMap::new();
    for row in &data.air.axis_schedule {
        let weeks = usize::from(row.game_turns.to - row.game_turns.from) + 1;
        let month = row
            .arrivals
            .iter()
            .flat_map(|a| std::iter::repeat_n(&a.aircraft_id, a.count.unwrap_or(0) as usize));
        for (i, id) in month.enumerate() {
            if usize::from(row.game_turns.from) + i % weeks <= usize::from(start)
                && id.starts_with("aircraft:de:")
            {
                *by_type.entry(id).or_default() += 1;
            }
        }
    }
    by_type
        .into_iter()
        .map(|(id, available)| PlaneRow {
            printed: id.to_owned(),
            aircraft_id: id.to_owned(),
            available,
            refitted: Some(available),
        })
        .collect()
}

impl GameState {
    /// `AirOrder::Base` at set-up.
    pub(super) fn air_base(
        &mut self,
        data: &Data,
        player: Side,
        squadron: &str,
        facility: &str,
        events: &mut Vec<Event>,
    ) -> Result<(), Illegal> {
        let air = self.air_ref();
        if air.squadrons.get(squadron).is_none_or(|s| s.side != player) {
            return Err(Illegal::new("59.33", "not a squadron of yours"));
        }
        let Some(f) = air.facilities.get(facility).filter(|f| f.side == player) else {
            return Err(Illegal::new("59.35", "not an air facility of yours"));
        };
        let planes: Vec<&Aircraft> = air
            .aircraft
            .values()
            .filter(|a| a.squadron == squadron)
            .collect();
        let Some(first) = planes.first() else {
            return Err(Illegal::new("59.33", "the squadron has no planes"));
        };
        if is_flying_boat(&data.air.types[&first.type_id].name) != f.kind.takes_flying_boats() {
            return Err(Illegal::new(
                "36.3",
                "flying boats use basins and alighting areas, and nothing else does",
            ));
        }
        let malta = |id: &str| air.facilities[id].at == Site::Away("malta".to_owned());
        if malta(facility) != malta(&first.facility) {
            return Err(Illegal::new("60.46", "Malta's aircraft start on Malta"));
        }
        let here: BTreeSet<&str> = air
            .aircraft
            .values()
            .filter(|a| a.facility == facility && a.squadron != squadron)
            .map(|a| a.squadron.as_str())
            .collect();
        if here.len() as u32 >= f.level {
            return Err(Illegal::new(
                "59.35",
                format!("{facility} already holds its {} squadrons", f.level),
            ));
        }
        let moves = self
            .air_ref()
            .aircraft
            .iter()
            .filter(|(_, a)| a.squadron == squadron)
            .map(|(id, _)| (*id, facility))
            .collect();
        self.air_check_basing(&moves)?;
        let air = self.air_mut();
        for a in air.aircraft.values_mut().filter(|a| a.squadron == squadron) {
            a.facility = facility.to_owned();
        }
        for g in air.sgsus.values_mut() {
            if g.squadron.as_deref() == Some(squadron) {
                g.facility = facility.to_owned();
            }
        }
        events.push(Event::Air(AirEvent::Based {
            side: player,
            squadron: squadron.to_owned(),
            facility: facility.to_owned(),
        }));
        Ok(())
    }

    /// `AirOrder::Pilots` at set-up.
    /// 40.13–40.14: pilots sent to another squadron in play sit out the
    /// stage, or three if the planes there are new to them.
    pub(super) fn air_move_pilots(
        &mut self,
        data: &Data,
        player: Side,
        from: &str,
        to: &str,
        rating: u8,
        count: u32,
    ) -> Result<(), Illegal> {
        let flown = |s: &str| -> BTreeSet<String> {
            self.air_ref()
                .aircraft
                .values()
                .filter(|a| a.squadron == s)
                .map(|a| a.type_id.clone())
                .collect()
        };
        let new = flown(from).is_disjoint(&flown(to));
        self.air_pilots(data, player, from, to, rating, count)?;
        let until = self.air_now_stage() + if new { 3 } else { 1 };
        let air = self.air_mut();
        let q = air.squadrons.get_mut(to).expect("checked");
        let n = q.pilots.get_mut(&rating).expect("just moved");
        *n -= count;
        if *n == 0 {
            q.pilots.remove(&rating);
        }
        for _ in 0..count {
            air.recovering.push(super::Recovering {
                squadron: to.to_owned(),
                rating,
                until,
            });
        }
        Ok(())
    }

    pub(super) fn air_pilots(
        &mut self,
        data: &Data,
        player: Side,
        from: &str,
        to: &str,
        rating: u8,
        count: u32,
    ) -> Result<(), Illegal> {
        let air = self.air_ref();
        let own = |s: &str| air.squadrons.get(s).is_some_and(|q| q.side == player);
        if !own(from) || !own(to) || from == to {
            return Err(Illegal::new("59.34", "name two squadrons of yours"));
        }
        if self.squadron_class(data, to) != AircraftClass::Fighter {
            return Err(Illegal::new("34.23", "only fighter squadrons take pilots"));
        }
        let have = air.squadrons[from]
            .pilots
            .get(&rating)
            .copied()
            .unwrap_or(0);
        if count == 0 || have < count {
            return Err(Illegal::new(
                "59.34",
                format!("{from} has {have} pilots of rating {rating}"),
            ));
        }
        let planes = air.aircraft.values().filter(|a| a.squadron == to).count() as u32;
        if air.pilots_of(to).saturating_add(count) > planes {
            return Err(Illegal::new("34.23", "one pilot a plane"));
        }
        let air = self.air_mut();
        let q = air.squadrons.get_mut(from).expect("checked");
        if have == count {
            q.pilots.remove(&rating);
        } else {
            q.pilots.insert(rating, have - count);
        }
        *air.squadrons
            .get_mut(to)
            .expect("checked")
            .pilots
            .entry(rating)
            .or_default() += count;
        Ok(())
    }
}
