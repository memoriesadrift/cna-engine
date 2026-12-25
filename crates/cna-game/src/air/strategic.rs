//! The strategic air war's convoy stage (41.6, 41.65, 42.5) and 47.6's
//! abstract convoys: supply units, depots and motorisation points by
//! lane, without tonnage, so with no convoy flak (56.16 counts tons).

use super::mission::Flight;
use super::{AirEvent, AirStep, Mission, Site, Sortie, flight};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId};
use crate::state::{GameState, Pending};
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The most one lane carries a convoy stage (47.62).
const LANE_UNITS: u32 = 3;
const LANE_TRUCKS: u32 = 25;

/// The North African rally points of the lane distances (41.62).
const RALLY: [&str; 3] = ["benghazi", "derna", "tobruk"];

/// What the Axis has at sea in one lane (47.61).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Convoy {
    pub lane: u8,
    pub supply: u32,
    pub depots: u32,
    pub motorisation: u32,
}

/// What a `percent` result takes of a convoy (47.65): supply units,
/// depots, motorisation points. Under 20 % (R-127) only motorisation,
/// fractions down; from 20 % regular supply units too, fractions down and
/// at least one; from 30 % supply units and depots are counted together,
/// taken one of each in turn, a regular unit first.
pub(super) fn losses(c: &Convoy, percent: u32) -> (u32, u32, u32) {
    let share = |n: u32| n * percent / 100;
    let trucks = share(c.motorisation);
    let (mut supply, mut depots) = (0, 0);
    if percent >= 30 {
        let total = c.supply + c.depots;
        let mut owed = share(total).max(1).min(total);
        while owed > 0 {
            if supply < c.supply && (supply <= depots || depots == c.depots) {
                supply += 1;
            } else {
                depots += 1;
            }
            owed -= 1;
        }
    } else if percent >= 20 {
        supply = share(c.supply).max(1).min(c.supply);
    }
    (supply, depots, trucks)
}

/// The quarter more that torpedoes give when at least half the bombers
/// carry them (41.73), rounded up.
pub(super) fn with_torpedoes(points: u32, bombers: usize, carrying: usize) -> u32 {
    if carrying > 0 && carrying * 2 >= bombers {
        (points * 5).div_ceil(4)
    } else {
        points
    }
}

fn lane_of(m: &Mission) -> Option<u8> {
    match m {
        Mission::ConvoyRecon { lane }
        | Mission::ConvoyCap { lane }
        | Mission::ConvoySuppress { lane }
        | Mission::ConvoyBomb { lane, .. } => Some(*lane),
        _ => None,
    }
}

/// Hexes from `from` to a convoy lane (56.18): from a Mediterranean box
/// or Malta the chart's figure; from Africa, to a rally point and on
/// (41.62).
pub fn lane_distance(data: &Data, from: &Site, lane: u8) -> Option<u32> {
    let l = data.convoy_lanes.lanes.iter().find(|l| l.lane == lane)?;
    let figure = |place: &str| l.distances.get(place).copied().flatten();
    if let Site::Away(a) = from
        && let Some(n) = figure(a)
    {
        return Some(n);
    }
    if matches!(from, Site::Away(a) if a == "malta" || a == "sicily" || a == "italy" || a == "crete")
    {
        return None;
    }
    RALLY
        .iter()
        .filter_map(|city| {
            let hex = Site::Hex(data.map.place(city)?.hex.clone());
            Some(flight::distance(data, from, &hex)? + figure(city)?)
        })
        .min()
}

impl GameState {
    /// How far a mission flies from `from`: to its lane, or its target.
    pub(super) fn air_reach(
        &self,
        data: &Data,
        from: &Site,
        target: &Site,
        mission: &Mission,
    ) -> Option<u32> {
        match lane_of(mission) {
            Some(lane) => lane_distance(data, from, lane),
            None => flight::distance(data, from, target),
        }
    }

    /// Whether `id` is still a depot: over 60 fuel (47.14).
    pub fn is_depot(&self, id: &PieceId) -> bool {
        self.air.as_ref().is_some_and(|a| a.depots.contains(id))
            && self
                .pieces
                .get(id)
                .and_then(|p| p.load)
                .is_some_and(|l| l.fuel > crate::piece::MAX_FUEL)
    }

    /// The strategic air stage opens, after initiative (41.65): the
    /// convoys sail, and both sides with aircraft are asked, whatever
    /// there is to find.
    /// Opens the strategic air stage, held back while the Axis planned
    /// its convoys (48.0).
    pub(crate) fn air_open_due(&mut self, data: &Data, events: &mut Vec<Event>) {
        if self.pending.is_none()
            && self.over.is_none()
            && self.air.as_ref().is_some_and(|a| a.strategic_due)
        {
            self.air_mut().strategic_due = false;
            self.open_strategic(data, events);
        }
    }

    pub(crate) fn open_strategic(&mut self, data: &Data, events: &mut Vec<Event>) {
        if self.air.is_none() {
            return;
        }
        let air = self.air_mut();
        air.strategic.clear();
        air.found.clear();
        air.raid = None;
        self.air_build_malta(data, events);
        self.air_build_offmap(data);
        // 47.5 and 47.6 are §47's: with the Logistics Game the convoys
        // are its tonnage ones and trucks come by 20.6.
        if !self.air_joint() {
            self.sail_convoys(data, events);
            self.plan_trucks(data);
        }
        let waiting = self.air_sides();
        if !waiting.is_empty() {
            self.pending = Some(Pending::Air {
                step: AirStep::Strategic,
                waiting,
            });
        }
    }

    /// The Axis's cargo for this Game-Turn takes to the lanes it named:
    /// each planned supply unit with its depot (47.41), three of each a
    /// lane, and the motorisation points due, 25 a lane. What no open
    /// lane takes waits a turn. Game-Turn 1's convoy sailed before play
    /// (R-097).
    fn sail_convoys(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        let due: u32 = self
            .planned
            .iter()
            .filter(|p| p.side == Side::Axis && p.arrives <= turn)
            .map(|p| p.units)
            .sum();
        self.planned
            .retain(|p| !(p.side == Side::Axis && p.arrives <= turn));
        let air = self.air_mut();
        let trucks: u32 = air
            .trucks_due
            .iter()
            .filter(|(s, t, _)| *s == Side::Axis && *t <= turn)
            .map(|(_, _, n)| n)
            .sum();
        air.trucks_due
            .retain(|(s, t, _)| !(*s == Side::Axis && *t <= turn));
        let (mut units, mut points) = (due, trucks);
        let mut convoys = Vec::new();
        for lane in self.convoy_lanes_in_use(data) {
            if units == 0 && points == 0 {
                break;
            }
            let Some(l) = data.convoy_lanes.lanes.iter().find(|l| l.lane == lane) else {
                continue;
            };
            if !self.lane_open(l) || self.lane_port(data, lane, events).is_none() {
                continue;
            }
            let (n, m) = (units.min(LANE_UNITS), points.min(LANE_TRUCKS));
            units -= n;
            points -= m;
            convoys.push(Convoy {
                lane,
                supply: n,
                depots: n,
                motorisation: m,
            });
        }
        if units > 0 {
            self.planned.push(crate::convoy::Planned {
                side: Side::Axis,
                arrives: turn + 1,
                units,
            });
        }
        let air = self.air_mut();
        if points > 0 {
            air.trucks_due.push((Side::Axis, turn + 1, points));
        }
        air.convoys = convoys;
    }

    /// Motorisation points come in as truck replacements do (47.53): the
    /// Axis the chart's most medium and heavy points, two turns on; the
    /// Commonwealth a die on its table, four turns on. A stream of its
    /// own, so the dice of play are not shifted.
    fn plan_trucks(&mut self, data: &Data) {
        let turn = self.clock.game_turn;
        let axis: u32 = data
            .air
            .axis_trucks
            .iter()
            .filter(|r| r.item != "light")
            .filter_map(|r| {
                r.periods
                    .iter()
                    .find(|p| p.from_turn <= turn && p.to_turn.is_none_or(|t| turn <= t))
            })
            .map(|p| p.max)
            .sum();
        let die = crate::rng::GameRng::new(
            self.rng.seed() ^ (0x5452_0000 | u64::from(turn)).wrapping_mul(0x9E37_79B9_7F4A_7C15),
        )
        .d6();
        let table = &data.air.cw_trucks;
        let cw = table.rows.iter().find(|r| r.die == die).map_or(0, |r| {
            let d = if turn <= 30 {
                r.turns_1_30
            } else {
                r.turns_31_107
            };
            d.medium + d.heavy
        });
        let air = self.air_mut();
        if axis > 0 {
            air.trucks_due
                .push((Side::Axis, turn.saturating_add(2), axis));
        }
        if cw > 0 {
            air.trucks_due
                .push((Side::Cw, turn.saturating_add(table.arrive_turns_later), cw));
        }
    }

    /// Strategic planning (41.65 A): the squadrons held for strategic
    /// missions, and the Commonwealth's convoy reconnaissance.
    pub(super) fn air_plan(
        &mut self,
        data: &Data,
        side: Side,
        squadrons: &BTreeSet<String>,
        recon: &[Sortie],
        raid: Option<u8>,
    ) -> Result<(), Illegal> {
        if let Some(level) = raid {
            if side != Side::Axis {
                return Err(Illegal::new("44.24", "only the Axis raids Malta"));
            }
            self.air_check_level(data, level)?;
        }
        let air = self.air_ref();
        if let Some(s) = squadrons
            .iter()
            .find(|s| air.squadrons.get(*s).is_none_or(|q| q.side != side))
        {
            return Err(Illegal::new("35.2", format!("{s}: no squadron of yours")));
        }
        for s in recon {
            if side != Side::Cw || !matches!(s.mission, Mission::ConvoyRecon { .. }) {
                return Err(Illegal::new(
                    "42.51",
                    "only the Commonwealth's convoy reconnaissance is flown at planning",
                ));
            }
            if !squadrons.contains(&s.squadron) {
                return Err(Illegal::new(
                    "41.65",
                    format!("{}: not held for strategic missions", s.squadron),
                ));
            }
        }
        self.plan_flights(data, side, recon)?;
        let air = self.air_mut();
        air.strategic.extend(squadrons.iter().cloned());
        if let Some(level) = raid {
            air.raid = Some(super::Raid {
                level,
                ..Default::default()
            });
        }
        air.committed.insert(side, recon.to_vec());
        Ok(())
    }

    /// Cover and strikes (41.65 C): by squadrons held for them, the
    /// Commonwealth's only against convoys it has found (41.64), and no
    /// cover from Africa either way (41.63, R-196).
    pub(super) fn check_strikes(
        &self,
        data: &Data,
        side: Side,
        sorties: &[Sortie],
    ) -> Result<(), Illegal> {
        let air = self.air_ref();
        for s in sorties {
            let lane = lane_of(&s.mission);
            if lane.is_none() && !self.air_over_malta(&s.mission) {
                return Err(Illegal::new(
                    "41.65",
                    "only convoy and Malta missions are flown now",
                ));
            }
            if !air.strategic.contains(&s.squadron) {
                return Err(Illegal::new(
                    "41.65",
                    format!("{}: not held for strategic missions", s.squadron),
                ));
            }
            if s.night {
                return Err(Illegal::new("39.42", "that mission is not flown by night"));
            }
            match s.mission {
                // 44.0: cover over Malta, and the Axis's raid on it.
                Mission::MaltaCap => {}
                Mission::Bomb { .. } | Mission::Strafe { .. } if side == Side::Axis => {}
                Mission::ConvoyCap { .. } => {
                    let off_africa = air.facilities.get(&s.from).is_some_and(|f| match &f.at {
                        Site::Away(a) => {
                            ["malta", "sicily", "italy", "crete"].contains(&a.as_str())
                        }
                        Site::Hex(_) => false,
                    });
                    if !off_africa {
                        return Err(Illegal::new(
                            "41.63",
                            "aircraft based in Africa fly no cover over convoys",
                        ));
                    }
                }
                Mission::ConvoyBomb { lane, .. }
                    if side == Side::Cw && air.found.contains(&lane) => {}
                // 41.65 E, with 56.16's tonnage to give the convoy guns.
                Mission::ConvoySuppress { lane }
                    if side == Side::Cw
                        && self.modules.air_rules_2
                        && self.air_joint()
                        && air.found.contains(&lane) => {}
                Mission::ConvoyBomb { lane, .. } => {
                    return Err(Illegal::new(
                        "41.64",
                        format!("no convoy of the enemy's has been found in lane {lane}"),
                    ));
                }
                _ => return Err(Illegal::new("41.65", "cover or bomb a convoy lane")),
            }
        }
        let flights = self.plan_flights(data, side, sorties)?;
        if side == Side::Axis {
            self.air_check_raid(data, &flights)?;
        }
        Ok(())
    }

    /// Squadrons held for strategic missions fly no land support (41.65).
    pub(super) fn check_land_support(
        &self,
        _data: &Data,
        _side: Side,
        sorties: &[Sortie],
    ) -> Result<(), Illegal> {
        for s in sorties {
            if lane_of(&s.mission).is_some() || self.air_over_malta(&s.mission) {
                return Err(Illegal::new(
                    "41.65",
                    "convoy and Malta missions are flown in the strategic air stage",
                ));
            }
            if self.air_ref().strategic.contains(&s.squadron) {
                return Err(Illegal::new(
                    "41.65",
                    format!("{}: held for strategic missions this Game-Turn", s.squadron),
                ));
            }
        }
        Ok(())
    }

    /// The committed sorties take off.
    fn strategic_flights(&mut self, data: &Data) -> Vec<Flight> {
        let committed = std::mem::take(&mut self.air_mut().committed);
        let mut flights = Vec::new();
        for (side, sorties) in committed {
            // Checked when committed, and nothing has changed since.
            flights.extend(self.plan_flights(data, side, &sorties).unwrap_or_default());
        }
        for f in &flights {
            self.air_take_off(data, f);
        }
        self.air_crew(data, &mut flights);
        flights
    }

    /// Convoy reconnaissance (42.53): the aircraft over each lane make one
    /// roll between them. Immune to fighters and flak (46.24).
    pub(super) fn air_reconnoitre_convoys(&mut self, data: &Data, events: &mut Vec<Event>) {
        let flights = self.strategic_flights(data);
        let mut planes: BTreeMap<u8, u32> = BTreeMap::new();
        for f in &flights {
            if let Some(lane) = lane_of(&f.mission) {
                *planes.entry(lane).or_default() += f.planes.len() as u32;
            }
        }
        for (lane, n) in planes {
            let reading = u32::from(self.rng.two_dice_sequential());
            if !data.air.convoy_answers(n, reading) {
                continue;
            }
            let convoy = self
                .air_ref()
                .convoys
                .iter()
                .find(|c| c.lane == lane)
                .cloned();
            if self.air_joint() {
                let found = self.air_lanes_at_sea().contains(&lane);
                events.push(Event::Air(AirEvent::Scouted {
                    side: Side::Cw,
                    lane,
                    found,
                }));
                if found {
                    self.air_mut().found.insert(lane);
                    // 42.53: approximately: to the next 500 tons.
                    let tons = self.air_convoy_tons(data, lane).next_multiple_of(500);
                    events.push(Event::Air(AirEvent::ConvoyWeighed {
                        side: Side::Cw,
                        lane,
                        tons,
                    }));
                }
                continue;
            }
            events.push(Event::Air(AirEvent::Scouted {
                side: Side::Cw,
                lane,
                found: convoy.is_some(),
            }));
            if let Some(c) = convoy {
                self.air_mut().found.insert(lane);
                events.push(Event::Air(AirEvent::ConvoySighted {
                    side: Side::Cw,
                    lane,
                    supply: c.supply,
                    depots: c.depots,
                    motorisation: c.motorisation,
                }));
            }
        }
        self.air_return(data, &flights, events);
    }

    /// Air combat over each lane, then the bombing (41.65 D to G).
    pub(super) fn air_strike_convoys(&mut self, data: &Data, events: &mut Vec<Event>) {
        let mut flights = self.strategic_flights(data);
        self.air_raid_malta(data, &mut flights, events);
        let lanes: BTreeSet<u8> = flights.iter().filter_map(|f| lane_of(&f.mission)).collect();
        for lane in lanes {
            let who: Vec<usize> = (0..flights.len())
                .filter(|i| lane_of(&flights[*i].mission) == Some(lane))
                .collect();
            if flights.iter().any(|f| {
                lane_of(&f.mission) == Some(lane) && matches!(f.mission, Mission::ConvoyCap { .. })
            }) {
                self.air_fight(data, &mut flights, &who, None, events);
            }
            // 56.16, 41.65 F: the ships' own guns, a point a thousand
            // tons, fire at the planes coming to bomb them.
            if self.air_joint() {
                self.air_convoy_flak(data, &mut flights, &who, lane, events);
            }
            let (mut points, mut bombers, mut carrying) = (0, 0, 0);
            for i in who {
                let f = &flights[i];
                let Mission::ConvoyBomb { torpedoes, .. } = f.mission else {
                    continue;
                };
                for id in &f.planes {
                    // Under torpedoes a plane's load is its torpedo
                    // rating (the Swordfish prints no other).
                    let t = self.air_type(data, *id);
                    points += if torpedoes { t.torpedo } else { t.bomb };
                    bombers += 1;
                    carrying += usize::from(torpedoes);
                }
            }
            if bombers == 0 {
                continue;
            }
            let points = with_torpedoes(points, bombers, carrying);
            let reading = u32::from(self.rng.two_dice_sequential());
            let percent = data
                .convoy_bombardment
                .percent(points, reading as u8)
                .unwrap_or(0);
            events.push(Event::Air(AirEvent::ConvoyStruck {
                side: Side::Cw,
                lane,
                bomb_points: points,
                reading,
                percent,
            }));
            if self.air_joint() {
                let (stock, trucks) = self.air_sink_convoy(lane, percent);
                events.push(Event::Air(AirEvent::ConvoyCargoLost {
                    side: Side::Axis,
                    lane,
                    stock,
                    trucks,
                }));
                continue;
            }
            let Some(c) = self.air_mut().convoys.iter_mut().find(|c| c.lane == lane) else {
                continue;
            };
            let (supply, depots, motorisation) = losses(c, percent);
            c.supply -= supply;
            c.depots -= depots;
            c.motorisation -= motorisation;
            events.push(Event::Air(AirEvent::ConvoyLost {
                side: Side::Axis,
                lane,
                supply,
                depots,
                motorisation,
            }));
        }
        self.air_return(data, &flights, events);
    }

    /// The convoy's flak (56.16) at the bombers over `lane`; flak
    /// suppression flights are not fired at (46.24).
    fn air_convoy_flak(
        &mut self,
        data: &Data,
        flights: &mut [Flight],
        who: &[usize],
        lane: u8,
        events: &mut Vec<Event>,
    ) {
        // 40.74: three suppressors quieten a point of the ships' guns;
        // they are fired at with the rest (40.72).
        let suppressing: usize = who
            .iter()
            .filter(|i| matches!(flights[**i].mission, Mission::ConvoySuppress { .. }))
            .map(|i| flights[*i].planes.len())
            .sum();
        let points = self.air_suppressed(self.air_convoy_tons(data, lane) / 1000, suppressing);
        let planes: Vec<(usize, u32)> = who
            .iter()
            .filter(|i| {
                matches!(
                    flights[**i].mission,
                    Mission::ConvoyBomb { .. } | Mission::ConvoySuppress { .. }
                )
            })
            .flat_map(|i| flights[*i].planes.iter().map(|p| (*i, *p)))
            .collect();
        if planes.is_empty() || points == 0 {
            return;
        }
        let Some((destroyed, aborted)) = self.air_flak_volley(data, points, planes.len(), false)
        else {
            return;
        };
        events.push(Event::Air(AirEvent::ConvoyFlak {
            side: Side::Axis,
            lane,
            destroyed,
            aborted,
        }));
        self.air_flak_losses(data, flights, planes, destroyed, aborted, events);
    }

    /// Phase D: what survived lands at each lane's port (41.65: it counts
    /// as landed), and the Commonwealth's trucks due at Cairo.
    pub(crate) fn land_convoys(&mut self, data: &Data, events: &mut Vec<Event>) -> bool {
        let convoys = std::mem::take(&mut self.air_mut().convoys);
        let mut any = false;
        for c in convoys {
            let Some(at) = self.lane_port(data, c.lane, events) else {
                // The port fell after it sailed: it waits.
                self.planned.push(crate::convoy::Planned {
                    side: Side::Axis,
                    arrives: self.clock.game_turn + 1,
                    units: c.supply,
                });
                continue;
            };
            let mut pieces = self.land_supply(Side::Axis, &at, c.supply, c.supply / 3);
            pieces.extend(self.land_depots(Side::Axis, &at, c.depots));
            if !pieces.is_empty() {
                events.push(Event::Arrived {
                    pieces,
                    at: at.clone(),
                });
                any = true;
            }
            self.land_motorisation(Side::Axis, &at, c.motorisation, events);
        }
        any
    }

    /// The Commonwealth's depots (47.42), one a Game-Turn to April 1941,
    /// two to May 1942 and three after, and its trucks due, at Cairo.
    pub(crate) fn land_cw_depots(&mut self, data: &Data, events: &mut Vec<Event>) -> bool {
        let turn = self.clock.game_turn;
        let month = data
            .calendar
            .week(u32::from(turn))
            .map(|w| w.month_key())
            .unwrap_or_default();
        let number = if month.as_str() < "1941-05" {
            1
        } else if month.as_str() < "1942-06" {
            2
        } else {
            3
        };
        let cairo = data.map.place("cairo").expect("places.json has cairo");
        let at = Location::Hex(cairo.hex.clone());
        let pieces = self.land_depots(Side::Cw, &at, number);
        events.push(Event::Arrived {
            pieces,
            at: at.clone(),
        });
        let air = self.air_mut();
        let trucks: u32 = air
            .trucks_due
            .iter()
            .filter(|(s, t, _)| *s == Side::Cw && *t <= turn)
            .map(|(_, _, n)| n)
            .sum();
        air.trucks_due
            .retain(|(s, t, _)| !(*s == Side::Cw && *t <= turn));
        self.land_motorisation(Side::Cw, &at, trucks, events);
        true
    }

    fn land_depots(&mut self, side: Side, at: &Location, number: u32) -> Vec<PieceId> {
        let mut out = Vec::new();
        for _ in 0..number {
            for id in self.land_supply(side, at, 1, 0) {
                let p = self.pieces.get_mut(&id).expect("just landed");
                p.load = Some(crate::piece::Load {
                    ammo: DEPOT_AMMO,
                    fuel: DEPOT_FUEL,
                });
                self.air_mut().depots.insert(id.clone());
                out.push(id);
            }
        }
        out
    }

    fn land_motorisation(
        &mut self,
        side: Side,
        at: &Location,
        points: u32,
        events: &mut Vec<Event>,
    ) {
        if points == 0 {
            return;
        }
        let key = match at {
            Location::Hex(h) => h.to_string(),
            Location::Box(b) => serde_json::to_value(b)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            _ => return,
        };
        *self
            .motorisation
            .entry(side)
            .or_default()
            .entry(key.clone())
            .or_default() += points;
        events.push(Event::Air(AirEvent::Motorised {
            side,
            points,
            at: key,
        }));
    }
}

/// A depot as it arrives (47.14).
pub const DEPOT_AMMO: u32 = 40;
pub const DEPOT_FUEL: u32 = 180;
