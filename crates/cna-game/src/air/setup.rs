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
use cna_data::air::{AircraftClass, FacilityEntry, FacilityType, Force, PilotCounts, PlaneRow};
use cna_data::map::HexId;
use cna_data::oa::Nation;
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
pub(crate) fn resolve_facility_placements(data: &Data, pieces: &mut [Piece]) {
    for p in pieces {
        let Location::Pending(placement) = &mut p.location else {
            continue;
        };
        for locator in &mut placement.locators {
            if *locator != Locator::AirFacility {
                continue;
            }
            let hexes = data
                .air
                .sides
                .get(side_name(p.side))
                .into_iter()
                .flat_map(|s| &s.facilities)
                .filter_map(|f| match f {
                    FacilityEntry::AtHex {
                        kind: FacilityType::Airfield,
                        hex,
                        ..
                    } => Some(hex.clone()),
                    _ => None,
                })
                .collect();
            *locator = Locator::Hexes(hexes);
        }
    }
}

struct Builder<'d> {
    data: &'d Data,
    air: AirState,
    next_aircraft: u32,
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
            let (mut left, mut fit) = (row.available, row.refitted);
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
                self.planes(&id, &row.aircraft_id, row.available, row.refitted);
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

    /// Stands each squadron, with an SGSU while they last, at the first
    /// facility in `order` still under its capacity (59.35).
    fn base(&mut self, side: Side, squadrons: &[String], order: &[String], sgsus: u32) {
        let mut used: BTreeMap<String, u32> = BTreeMap::new();
        let mut numbered = 0;
        let mut facilities = Vec::new();
        for squadron in squadrons {
            let boat = self
                .air
                .aircraft
                .values()
                .find(|a| &a.squadron == squadron)
                .is_some_and(|a| is_flying_boat(&self.data.air.types[&a.type_id].name));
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
            for a in self.air.aircraft.values_mut() {
                if &a.squadron == squadron {
                    a.facility.clone_from(&facility);
                }
            }
            facilities.push((facility, squadron.clone()));
        }
        for (facility, squadron) in facilities.iter().take(sgsus as usize) {
            numbered += 1;
            self.sgsu(side, numbered, facility, Some(squadron.clone()));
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
                numbered += 1;
                self.sgsu(side, numbered, id, None);
            }
        }
    }

    fn sgsu(&mut self, side: Side, n: u32, facility: &str, squadron: Option<String>) {
        self.air.sgsus.insert(
            format!("air:{}:g{n}", side_name(side)),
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

    /// One side's facilities, in the scenario's order: airfields, then
    /// the rest.
    fn facilities(&mut self, side: Side, entries: &[FacilityEntry]) -> Result<Vec<String>> {
        let mut order = Vec::new();
        for e in entries {
            let (id, facility) = match e {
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
                FacilityEntry::Fixed { fixed } => self.fixed(side, fixed)?,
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
                FacilityEntry::Fixed { .. } => None,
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
pub(crate) fn build(data: &Data) -> Result<AirState> {
    let mut b = Builder {
        data,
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
            roads_cut: BTreeSet::new(),
            rail_cut: BTreeSet::new(),
        },
        next_aircraft: 0,
        squadrons: BTreeMap::new(),
    };
    for side in [Side::Axis, Side::Cw] {
        let block = data
            .air
            .sides
            .get(side_name(side))
            .with_context(|| format!("{}: no {side} air set-up", data.slug()))?;
        let order = b.facilities(side, &block.facilities)?;
        anyhow::ensure!(!order.is_empty(), "{side}: no air facilities");
        let force = block.africa();
        let squadrons = b.form(side, force)?;
        b.pilots(&squadrons, &force.pilots);
        b.base(side, &squadrons, &order, force.sgsu);
        if let Some(malta) = &block.malta {
            let mut fields = Vec::new();
            for (id, level) in MALTA_LEVELS {
                let (id, mut f) = b.fixed(side, id)?;
                f.level = level;
                b.air.facilities.insert(id.clone(), f);
                fields.push(id);
            }
            b.air.malta_aa = malta.aa_points;
            let mut squadrons = Vec::new();
            for row in &malta.planes {
                let (_, full) = AirState::complement(Nation::Cw, data.scenario.start.game_turn);
                let (mut left, mut fit) = (row.count, row.ready);
                while left > 0 {
                    let n = left.min(full);
                    let id = b.squadron(side, &row.aircraft_id)?;
                    b.planes(&id, &row.aircraft_id, n, fit.min(n));
                    left -= n;
                    fit -= fit.min(n);
                    squadrons.push(id);
                }
            }
            b.pilots(&squadrons, &malta.pilots);
            // 44.12: Malta's squadrons need no SGSU.
            b.base(side, &squadrons, &fields, 0);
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
