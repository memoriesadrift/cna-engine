//! Air combat: interception, scramble, the choice to fight, aborting,
//! and the dogfight itself (§39.3, §40, §45).
//!
//! Who attacks whom is the attacker's to say (45.23, 45.33), by standing
//! tactics (`Tactics`): every defender is covered first, then the spare
//! fighters go where the side has said.

use super::mission::Flight;
use super::{
    AirEvent, AirState, AirStep, BombTarget, Condition, Mission, Recovering, Screened,
    StrafeTarget, Surplus, Tactics,
};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::state::GameState;
use cna_data::air::AircraftClass;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// An offensive patrol sent into an enemy's flight path (40.27).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intercept {
    /// The patrolling squadron.
    pub squadron: String,
    /// The hex the enemy is bound for.
    pub target: HexId,
    /// Where on its path it is met.
    pub at: HexId,
}

/// Fighters held on the ground going up to a mission's hex (40.3x).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scramble {
    pub squadron: String,
    pub from: String,
    pub count: u32,
    pub hex: HexId,
    /// Against a night bombing raid, by night fighters (40.91, 41.46).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub night: bool,
}

/// A mission turned back before anything is done to it (39.3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Abort {
    pub squadron: String,
    pub hex: HexId,
}

/// The missions in the air, between their launch and their return.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sky {
    pub flights: Vec<Flight>,
    #[serde(default)]
    pub respond: BTreeMap<Side, (Vec<Intercept>, Vec<Scramble>)>,
    /// Hexes where a side has asked to fight (45.14).
    #[serde(default)]
    pub fight: BTreeSet<HexId>,
    /// Missions their owners would turn back.
    #[serde(default)]
    pub abort: BTreeMap<Side, BTreeSet<Abort>>,
}

/// The defender each of `attackers` fighters takes, by index into
/// `worth` (the defenders' TacAir ratings): every defender covered first,
/// the weakest first, then the rest by the attacker's choice (45.23).
pub(super) fn cover(attackers: usize, worth: &[i32], surplus: Surplus) -> Vec<usize> {
    let order = weakest_first(worth);
    (0..attackers)
        .map(|n| match surplus {
            _ if n < order.len() => order[n],
            Surplus::Weakest => order[0],
            Surplus::Strongest => order[order.len() - 1],
            Surplus::Spread => order[n % order.len()],
        })
        .collect()
}

/// The same against screened planes, which need not all be covered
/// (45.33); empty where the attacker holds off (45.32).
pub(super) fn pile(attackers: usize, worth: &[i32], screened: Screened) -> Vec<usize> {
    let order = weakest_first(worth);
    match screened {
        Screened::Spread => (0..attackers).map(|n| order[n % order.len()]).collect(),
        Screened::Concentrate => vec![order[0]; attackers],
        Screened::Leave => Vec::new(),
    }
}

fn weakest_first(worth: &[i32]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..worth.len()).collect();
    order.sort_by_key(|i| (worth[*i], *i));
    order
}

/// The hexes from `from` to `to`, one step at a time, ties by hex id.
pub fn air_path(data: &Data, from: &HexId, to: &HexId) -> Vec<HexId> {
    let mut path = vec![from.clone()];
    let mut at = from.clone();
    let field = super::flight::field(data, to);
    let Some(mut left) = field.get(&at).copied() else {
        return path;
    };
    while left > 0 {
        let next = data
            .map
            .neighbours(&at)
            .into_iter()
            .filter(|n| field.get(n) == Some(&(left - 1)))
            .min();
        let Some(next) = next else { break };
        at = next;
        left -= 1;
        path.push(at.clone());
    }
    path
}

/// Fighters on offensive patrol by day in each hex, by side (40.23).
fn patrol_strength(flights: &[Flight]) -> BTreeMap<(Side, HexId), usize> {
    let mut out = BTreeMap::new();
    for f in flights {
        if is_offensive(f)
            && !f.night
            && !f.scrambled
            && let Some(at) = &f.to
        {
            *out.entry((f.side, at.clone())).or_default() += f.planes.len();
        }
    }
    out
}

fn is_cap(f: &Flight) -> bool {
    matches!(
        f.mission,
        Mission::Cap { .. }
            | Mission::ConvoyCap { .. }
            | Mission::MaltaCap
            | Mission::BoxCap { .. }
    )
}

/// A patrol that attacks without being asked (45.14): offensive, or
/// scrambled.
fn is_offensive(f: &Flight) -> bool {
    matches!(
        f.mission,
        Mission::Cap {
            offensive: true,
            ..
        }
    )
}

fn in_the_fight(f: &Flight, hex: &HexId) -> bool {
    !matches!(f.mission, Mission::Transfer { .. }) && f.to.as_ref() == Some(hex)
}

/// One plane in a dogfight.
#[derive(Debug, Clone)]
struct Plane {
    id: u32,
    tac: i32,
    /// Its printed rating is not bracketed: a fighter that may open fire.
    initiates: bool,
    maneuver: u32,
    pilot: u8,
    bonus: i32,
}

impl GameState {
    /// The OpStage counted from the game's first, for what comes back
    /// later (40.17, 45.62).
    pub(crate) fn air_now_stage(&self) -> u32 {
        u32::from(self.clock.game_turn.saturating_sub(1)) * 3 + u32::from(self.clock.stage)
    }

    /// Seats pilots in the fighters of `flights`, the best first.
    pub(super) fn air_crew(&self, data: &Data, flights: &mut [Flight]) {
        let air = self.air_ref();
        let mut seated: BTreeMap<String, usize> = BTreeMap::new();
        for f in flights {
            let Some(s) = air.squadrons.get(&f.squadron) else {
                continue;
            };
            let pool: Vec<u8> = s
                .pilots
                .iter()
                .rev()
                .flat_map(|(rating, n)| std::iter::repeat_n(*rating, *n as usize))
                .collect();
            let next = seated.entry(f.squadron.clone()).or_default();
            for id in &f.planes {
                if self.air_type(data, *id).class == AircraftClass::Fighter {
                    f.pilots.insert(*id, pool.get(*next).copied().unwrap_or(0));
                    *next += 1;
                }
            }
        }
    }

    /// A pilot lost from `squadron`: recovering for three stages (45.66),
    /// or killed.
    pub(super) fn air_pilot_lost(&mut self, squadron: &str, rating: u8, survives: bool) {
        let until = self.air_now_stage() + 3;
        let air = self.air_mut();
        let Some(s) = air.squadrons.get_mut(squadron) else {
            return;
        };
        let side = s.side;
        // A zero-rated pilot is one of an unlimited supply (40.16): no one
        // leaves the roster.
        if !s.pilots.contains_key(&rating) {
            return;
        }
        let n = s.pilots.get_mut(&rating).expect("present");
        *n -= 1;
        if *n == 0 {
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
        }
    }

    /// A plane brought down: lost, or for a fighter maybe to be repaired
    /// (45.63), and its pilot maybe back (45.66).
    pub(super) fn air_shot_down(
        &mut self,
        data: &Data,
        flight: &mut Flight,
        id: u32,
        cause: &str,
        events: &mut Vec<Event>,
    ) {
        // 44.28: a raid's losses are shared out when it is over.
        if self.air_raid_loss(flight) {
            flight.planes.retain(|p| *p != id);
            return;
        }
        let piloted = self.air_type(data, id).class == AircraftClass::Fighter;
        let (saved, survives) = if piloted {
            let die = u32::from(self.rng.d6());
            data.air.recovery(die)
        } else {
            (false, false)
        };
        // 45.62, 45.64: repaired, it flies one full Game-Turn later.
        let until = self.air_now_stage() + 4;
        let owes = self.modules.air_rules_2 && self.air_joint();
        let air = self.air_mut();
        let a = air.aircraft.get_mut(&id).expect("flying");
        if saved {
            a.condition = Condition::Down;
            a.until = until;
            a.owes_repair = owes;
        } else {
            a.condition = Condition::Destroyed;
        }
        let type_id = a.type_id.clone();
        flight.planes.retain(|p| *p != id);
        if let Some(rating) = flight.pilots.remove(&id) {
            self.air_pilot_lost(&flight.squadron, rating, survives);
        }
        events.push(Event::Air(AirEvent::ShotDown {
            side: flight.side,
            aircraft: type_id,
            cause: cause.to_owned(),
        }));
    }

    fn air_plane(&self, data: &Data, flights: &[Flight], flight: usize, id: u32) -> Plane {
        let t = self.air_type(data, id);
        let f = &flights[flight];
        Plane {
            id,
            tac: t.tac_air as i32,
            initiates: t.initiates,
            maneuver: self.air_maneuver(t, f.night),
            pilot: f.pilots.get(&id).copied().unwrap_or(0),
            bonus: 0,
        }
    }

    /// 40.92: three night-fighter types are four points less nimble by
    /// day.
    fn air_maneuver(&self, t: &cna_data::air::AircraftType, night: bool) -> u32 {
        const HEAVY_BY_DAY: [&str; 4] = [
            "aircraft:cw:blenheim-mk-ivf",
            "aircraft:de:bf-110",
            "aircraft:de:bf-110-or1",
            "aircraft:de:ju-88c",
        ];
        if self.modules.air_rules_2 && !night && HEAVY_BY_DAY.contains(&t.id.as_str()) {
            t.maneuver.saturating_sub(4)
        } else {
            t.maneuver
        }
    }

    /// The Tacair differential for `a` firing at `b` (45.2).
    fn air_differential(data: &Data, a: &Plane, b: &Plane) -> i32 {
        let edge = data
            .air
            .maneuver_adjustment(a.maneuver.abs_diff(b.maneuver)) as i32;
        let edge = if a.maneuver >= b.maneuver {
            edge
        } else {
            -edge
        };
        (a.tac + i32::from(a.pilot) + a.bonus) - (b.tac + i32::from(b.pilot) + b.bonus) + edge
    }

    /// One plane fires at another: two dice in order against the Tacair
    /// Kill Table (45.5).
    fn air_shot(&mut self, data: &Data, a: &Plane, b: &Plane) -> bool {
        let need = data.air.kill_max(Self::air_differential(data, a, b));
        let roll = u32::from(self.rng.two_dice_sequential());
        need.is_some_and(|n| roll <= n)
    }

    /// `attackers` against `defenders`, one engagement a defender. A
    /// screened defender (not a fighter on patrol) fires first and at
    /// every attacker (45.34).
    fn air_wave(
        &mut self,
        data: &Data,
        attackers: &[Plane],
        defenders: &[Plane],
        screened: bool,
        tactics: Tactics,
    ) -> BTreeSet<u32> {
        let mut down = BTreeSet::new();
        if attackers.is_empty() || defenders.is_empty() {
            return down;
        }
        // 45.23, 45.33: the attacker's allocation, made knowing the
        // types but not the pilots (45.22).
        let worth: Vec<i32> = defenders.iter().map(|d| d.tac).collect();
        let slots = if screened {
            pile(attackers.len(), &worth, tactics.screened)
        } else {
            cover(attackers.len(), &worth, tactics.surplus)
        };
        let mut on: Vec<Vec<&Plane>> = vec![Vec::new(); defenders.len()];
        for (a, slot) in attackers.iter().zip(slots) {
            on[slot].push(a);
        }
        for (d, firing) in defenders.iter().zip(on) {
            if firing.is_empty() {
                continue;
            }
            if screened {
                for a in firing {
                    if self.air_shot(data, d, a) {
                        down.insert(a.id);
                    } else if self.air_shot(data, a, d) {
                        down.insert(d.id);
                    }
                }
                continue;
            }
            let answer = firing
                .iter()
                .copied()
                .max_by_key(|a| (a.tac + i32::from(a.pilot), a.id))
                .expect("not empty");
            // The minus differential fires first; level, the better
            // pilot, then the attacker.
            let diff = Self::air_differential(data, d, answer);
            let defender_first = d.initiates
                && (firing.len() > 1 || diff < 0 || (diff == 0 && d.pilot > answer.pilot));
            if defender_first && self.air_shot(data, d, answer) {
                down.insert(answer.id);
            }
            for a in &firing {
                if down.contains(&d.id) || down.contains(&a.id) {
                    continue;
                }
                if self.air_shot(data, a, d) {
                    down.insert(d.id);
                }
            }
            if !defender_first && !down.contains(&d.id) && self.air_shot(data, d, answer) {
                down.insert(answer.id);
            }
        }
        down
    }

    /// Air-to-air among `who` (indices into `flights`) over one hex:
    /// patrol against patrol, then the spare fighters against the screened
    /// planes (45.18, 45.32).
    pub(super) fn air_fight(
        &mut self,
        data: &Data,
        flights: &mut [Flight],
        who: &[usize],
        hex: Option<&HexId>,
        events: &mut Vec<Event>,
    ) {
        let planes = |state: &GameState, flights: &[Flight], side: Side, cap: bool| {
            let mut out: Vec<Plane> = who
                .iter()
                .filter(|i| flights[**i].side == side && is_cap(&flights[**i]) == cap)
                .flat_map(|i| {
                    flights[*i]
                        .planes
                        .iter()
                        .map(|id| state.air_plane(data, flights, *i, *id))
                        .collect::<Vec<_>>()
                })
                .collect();
            // 45.36: formation flying steadies the bombers.
            let bombers = out
                .iter()
                .filter(|p| state.air_type(data, p.id).class == AircraftClass::Bomber)
                .count();
            let night = who.iter().any(|i| flights[*i].night);
            let bonus = match bombers {
                _ if night => 0,
                0..=5 => 0,
                6..=17 => 1,
                _ => 2,
            };
            for p in &mut out {
                if state.air_type(data, p.id).class == AircraftClass::Bomber {
                    p.bonus = bonus;
                }
            }
            out
        };
        // 39.31: whoever is in this has seen action.
        let joined = [Side::Axis, Side::Cw].iter().all(|s| {
            who.iter()
                .any(|i| flights[*i].side == *s && !flights[*i].planes.is_empty())
        });
        if joined {
            for &i in who {
                flights[i].fought = true;
            }
        }
        let initiative = self.initiative.unwrap_or(Side::Axis);
        let axis = planes(self, flights, Side::Axis, true);
        let cw = planes(self, flights, Side::Cw, true);
        // 45.16: the more fighters attack; level, the initiative.
        let attacker = match axis.len().cmp(&cw.len()) {
            std::cmp::Ordering::Greater => Side::Axis,
            std::cmp::Ordering::Less => Side::Cw,
            std::cmp::Ordering::Equal => initiative,
        };
        if let Some(hex) = hex {
            events.push(Event::Air(AirEvent::Dogfight {
                side: attacker,
                hex: hex.clone(),
            }));
        }
        let (a, d) = match attacker {
            Side::Axis => (axis, cw),
            Side::Cw => (cw, axis),
        };
        let tactics = |state: &GameState, side: Side| {
            state
                .air_ref()
                .tactics
                .get(&side)
                .copied()
                .unwrap_or_default()
        };
        let fought = !a.is_empty() && !d.is_empty();
        let down = self.air_wave(data, &a, &d, false, tactics(self, attacker));
        self.air_remove(data, flights, who, &down, events);
        for side in [attacker, attacker.other()] {
            let mine = planes(self, flights, side, true);
            let theirs = planes(self, flights, side.other(), true).len();
            let spare = mine.len().saturating_sub(theirs);
            // 43.24: no patrol from Africa screens Crete's bombers.
            let (naked, screened): (Vec<Plane>, Vec<Plane>) =
                planes(self, flights, side.other(), false)
                    .into_iter()
                    .partition(|p| {
                        who.iter().any(|i| {
                            flights[*i].from == "crete" && flights[*i].planes.contains(&p.id)
                        })
                    });
            let mut chosen = tactics(self, side);
            // 45.31: with no fighters to fight, the screened are attacked.
            if !fought && chosen.screened == Screened::Leave {
                chosen.screened = Screened::Spread;
            }
            let down = self.air_wave(data, &mine[mine.len() - spare..], &screened, true, chosen);
            self.air_remove(data, flights, who, &down, events);
            if !naked.is_empty() {
                let down = self.air_wave(data, &mine, &naked, true, chosen);
                self.air_remove(data, flights, who, &down, events);
            }
        }
    }

    fn air_remove(
        &mut self,
        data: &Data,
        flights: &mut [Flight],
        who: &[usize],
        down: &BTreeSet<u32>,
        events: &mut Vec<Event>,
    ) {
        for id in down {
            if let Some(i) = who.iter().find(|i| flights[**i].planes.contains(id)) {
                self.air_shot_down(data, &mut flights[*i], *id, "air combat", events);
            }
        }
    }

    /// Whether `flights[i]` may turn back from `hex` (39.35–39.37).
    fn air_may_abort(&self, data: &Data, flights: &[Flight], i: usize, hex: &HexId) -> bool {
        let f = &flights[i];
        if f.fought || is_offensive(f) {
            return false;
        }
        let patrols = |side: Side| {
            flights
                .iter()
                .filter(move |g| g.side == side && is_cap(g) && in_the_fight(g, hex))
                .flat_map(|g| &g.planes)
        };
        let enemy = patrols(f.side.other()).count();
        let best = patrols(f.side.other())
            .map(|id| self.air_type(data, *id).maneuver)
            .max();
        let Some(best) = best else {
            return true;
        };
        let screen = match f.from.as_str() {
            "crete" => 0,
            _ => patrols(f.side).count(),
        };
        f.planes.iter().all(|id| {
            let t = self.air_type(data, *id);
            if t.class == AircraftClass::Fighter {
                t.maneuver + 10 >= best
            } else {
                t.maneuver > best || (!is_cap(f) && screen > 0 && screen * 4 >= enemy)
            }
        })
    }

    /// Whether `flights[i]` can only turn back from `hex` behind a fighter
    /// screen (39.36).
    fn air_needs_screen(&self, data: &Data, flights: &[Flight], i: usize, hex: &HexId) -> bool {
        let f = &flights[i];
        let best = flights
            .iter()
            .filter(|g| g.side != f.side && is_cap(g) && in_the_fight(g, hex))
            .flat_map(|g| &g.planes)
            .map(|id| self.air_type(data, *id).maneuver)
            .max();
        !is_cap(f)
            && best.is_some_and(|best| {
                f.planes.iter().any(|id| {
                    let t = self.air_type(data, *id);
                    t.class != AircraftClass::Fighter && t.maneuver <= best
                })
            })
    }

    /// Whether a mission `side` would turn back at `abort.hex` has already
    /// been in air-to-air combat (39.31).
    pub(super) fn air_has_fought(&self, side: Side, abort: &Abort) -> bool {
        self.air_ref().sky.iter().flat_map(|s| &s.flights).any(|f| {
            f.side == side
                && f.fought
                && f.squadron == abort.squadron
                && in_the_fight(f, &abort.hex)
        })
    }

    /// Aborts, then air-to-air wherever it is joined (45.14). What is left
    /// goes on to its mission.
    pub(super) fn air_engagements(
        &mut self,
        data: &Data,
        mut flights: Vec<Flight>,
        sky: &super::combat::Sky,
        events: &mut Vec<Event>,
    ) -> Vec<Flight> {
        // 41.47: by night each patrol squadron must find the enemy, a
        // night fighter on a 1 to 3, or go home.
        for f in flights.iter_mut().filter(|f| f.night && is_cap(f)) {
            if self.rng.d6() > 3 {
                f.planes.clear();
            }
        }
        // 40.23, 40.26: an air ZOC must be used on an enemy next door.
        // It takes three fighters in the hex, whatever their squadrons.
        let strength = patrol_strength(&flights);
        for i in 0..flights.len() {
            // No air zone of control by night (41.46).
            if !is_offensive(&flights[i]) || flights[i].night || flights[i].scrambled {
                continue;
            }
            let Some(at) = flights[i].to.clone() else {
                continue;
            };
            let side = flights[i].side;
            if strength.get(&(side, at.clone())).copied().unwrap_or(0) < 3 {
                continue;
            }
            let enemy_at = |h: &HexId| {
                flights
                    .iter()
                    .any(|g| g.side != side && in_the_fight(g, h) && !g.planes.is_empty())
            };
            if enemy_at(&at) {
                continue;
            }
            let near = data
                .map
                .neighbours(&at)
                .into_iter()
                .filter(|h| enemy_at(h))
                .min();
            if let Some(h) = near {
                flights[i].to = Some(h);
            }
        }
        let mut asked = Vec::new();
        for (side, aborts) in &sky.abort {
            for abort in aborts {
                for (i, f) in flights.iter().enumerate() {
                    if f.side == *side
                        && f.squadron == abort.squadron
                        && in_the_fight(f, &abort.hex)
                    {
                        asked.push((i, abort));
                    }
                }
            }
        }
        // The screened are judged first, then the fighters screening them.
        asked.sort_by_key(|(i, _)| is_cap(&flights[*i]));
        let mut turned: BTreeSet<usize> = BTreeSet::new();
        let mut relied: BTreeSet<(Side, &HexId)> = BTreeSet::new();
        for (i, abort) in asked {
            let side = flights[i].side;
            let mut allowed = self.air_may_abort(data, &flights, i, &abort.hex);
            if allowed && self.air_needs_screen(data, &flights, i, &abort.hex) {
                relied.insert((side, &abort.hex));
            }
            // 39.37: a screen that is relied on stays.
            if allowed && is_cap(&flights[i]) && relied.contains(&(side, &abort.hex)) {
                let patrols = |side: Side| {
                    flights.iter().enumerate().filter(move |(_, g)| {
                        g.side == side && is_cap(g) && in_the_fight(g, &abort.hex)
                    })
                };
                let left: usize = patrols(side)
                    .filter(|(j, _)| *j != i && !turned.contains(j))
                    .map(|(_, g)| g.planes.len())
                    .sum();
                let enemy: usize = patrols(side.other()).map(|(_, g)| g.planes.len()).sum();
                allowed = left * 4 >= enemy;
            }
            events.push(Event::Air(AirEvent::Aborted {
                side,
                squadron: abort.squadron.clone(),
                hex: abort.hex.clone(),
                allowed,
            }));
            if allowed {
                turned.insert(i);
            }
        }
        for i in turned {
            flights[i].planes.clear();
        }
        let hexes: BTreeSet<HexId> = flights
            .iter()
            .filter(|f| !matches!(f.mission, Mission::Transfer { .. }))
            .filter_map(|f| f.to.clone())
            .collect();
        for hex in hexes {
            let who: Vec<usize> = (0..flights.len())
                .filter(|i| in_the_fight(&flights[*i], &hex) && !flights[*i].planes.is_empty())
                .collect();
            let both = [Side::Axis, Side::Cw]
                .iter()
                .all(|s| who.iter().any(|i| flights[*i].side == *s));
            if !both || !who.iter().any(|i| is_cap(&flights[*i])) {
                continue;
            }
            let joined = who
                .iter()
                .any(|i| is_offensive(&flights[*i]) || flights[*i].night && is_cap(&flights[*i]))
                || sky.fight.contains(&hex);
            if joined {
                self.air_fight(data, &mut flights, &who, Some(&hex), events);
            } else {
                for i in who {
                    flights[i].planes.clear();
                }
                events.push(Event::Air(AirEvent::Cancelled { hex: hex.clone() }));
            }
        }
        flights.retain(|f| !f.planes.is_empty());
        flights
    }

    /// The hexes `side`'s missions in the air are bound for, by day or
    /// night: the counters either side may see (34.71).
    pub fn air_bound(&self, side: Side) -> BTreeSet<(HexId, bool)> {
        self.air
            .iter()
            .filter_map(|a| a.sky.as_ref())
            .flat_map(|sky| &sky.flights)
            .filter(|f| f.side == side)
            .filter_map(|f| Some((f.to.clone()?, f.night)))
            .collect()
    }

    /// The hex a flight's base stands in, if on the map.
    pub(super) fn air_base_hex(&self, f: &Flight) -> Option<HexId> {
        self.air_ref().facilities.get(&f.from)?.at.hex().cloned()
    }

    /// The offensive patrols `side` could send into an enemy path: the
    /// squadron, the enemy's target and the first hex of the path in reach
    /// (40.27). One interception a patrol a stage; a scramble is not one.
    pub fn air_intercepts(&self, data: &Data, side: Side) -> Vec<Intercept> {
        let Some(sky) = &self.air_ref().sky else {
            return Vec::new();
        };
        let mut out = BTreeSet::new();
        let strength = patrol_strength(&sky.flights);
        let mine = sky
            .flights
            .iter()
            .filter(|f| f.side == side && is_offensive(f) && !f.night);
        for patrol in mine {
            let Some(at) = &patrol.to else { continue };
            let mut cover = vec![at.clone()];
            if strength.get(&(side, at.clone())).copied().unwrap_or(0) >= 3 {
                cover.extend(data.map.neighbours(at));
            }
            for enemy in &sky.flights {
                // Night missions are not intercepted (39.44).
                if enemy.side == side
                    || enemy.night
                    || matches!(enemy.mission, Mission::Transfer { .. })
                {
                    continue;
                }
                let (Some(from), Some(to)) = (self.air_base_hex(enemy), enemy.to.clone()) else {
                    continue;
                };
                let path = air_path(data, &from, &to);
                // A patrol over the target itself meets it there anyway.
                if let Some(met) = path.iter().find(|h| cover.contains(h))
                    && !(*at == to && *met == to)
                {
                    out.insert((patrol.squadron.clone(), to.clone(), met.clone()));
                }
            }
        }
        out.into_iter()
            .map(|(squadron, target, at)| Intercept {
                squadron,
                target,
                at,
            })
            .collect()
    }

    /// The flights `scrambles` would put up, or why one cannot go.
    pub(super) fn air_scrambles(
        &self,
        data: &Data,
        side: Side,
        scrambles: &[Scramble],
    ) -> Result<Vec<(Flight, u32)>, Illegal> {
        let mut out: Vec<(Flight, u32)> = Vec::new();
        let flying: BTreeSet<u32> = self
            .air_ref()
            .sky
            .iter()
            .flat_map(|s| &s.flights)
            .flat_map(|f| f.planes.clone())
            .collect();
        let mut taken = flying;
        for s in scrambles {
            let air = self.air_ref();
            if air.squadrons.get(&s.squadron).map(|q| q.side) != Some(side) {
                return Err(Illegal::new(
                    "40.31",
                    format!("{}: no squadron of yours", s.squadron),
                ));
            }
            let base = air
                .facilities
                .get(&s.from)
                .filter(|f| f.side == side && f.level > 0)
                .ok_or_else(|| Illegal::new("40.31", format!("{} is not usable", s.from)))?;
            let picks: Vec<u32> = air
                .flyable(&s.squadron, &s.from)
                .filter(|(id, a)| {
                    let t = &data.air.types[&a.type_id];
                    !taken.contains(*id)
                        && a.fuelled
                        && a.refitted
                        && a.armed
                        && t.can.scramble
                        && if s.night {
                            t.can.night_cap
                        } else {
                            !t.can.night_scramble_only
                        }
                })
                .map(|(id, _)| *id)
                .take(s.count as usize)
                .collect();
            if s.count == 0 || (picks.len() as u32) < s.count {
                return Err(Illegal::new(
                    "40.31",
                    format!("{}: only {} planes can scramble", s.squadron, picks.len()),
                ));
            }
            let distance =
                super::flight::distance(data, &base.at, &super::Site::Hex(s.hex.clone()))
                    .ok_or_else(|| Illegal::new("40.33", "no flight reaches that hex"))?;
            let mut need = data.air.scramble_need(distance);
            if s.night {
                if !self.modules.air_rules_2 {
                    return Err(Illegal::new(
                        "40.91",
                        "there is no night scramble in this game",
                    ));
                }
                let raided = self.air_ref().sky.iter().flat_map(|k| &k.flights).any(|f| {
                    f.side != side
                        && f.night
                        && f.to.as_ref() == Some(&s.hex)
                        && matches!(f.mission, Mission::Bomb { .. })
                });
                if !raided {
                    return Err(Illegal::new(
                        "41.46",
                        format!("no night bombers are bound for {}", s.hex),
                    ));
                }
                // 40.91: two is added to the die.
                need = need.saturating_sub(2);
            }
            if need == 0 {
                return Err(Illegal::new(
                    "40.4",
                    format!("{distance} hexes is past scrambling"),
                ));
            }
            // 37.22, 39.11, 35.26, 37.24: a scramble flies under the
            // limits every mission does.
            if let Some(why) = self.air_grounded(data, side, &s.from) {
                return Err(why);
            }
            if self.air_storm(&s.hex) {
                return Err(Illegal::new(
                    "37.22",
                    format!("a storm lies over {}", s.hex),
                ));
            }
            let q = &air.squadrons[&s.squadron];
            let (ready, _) = AirState::complement(q.nation, self.clock.game_turn);
            let also: u32 = out
                .iter()
                .filter(|(f, _)| f.squadron == s.squadron)
                .map(|(f, _)| f.planes.len() as u32)
                .sum();
            if q.sorties + also + s.count > ready {
                return Err(Illegal::new(
                    "35.26",
                    format!("{} flies at most {ready} planes a stage", s.squadron),
                ));
            }
            let mut here: BTreeSet<&str> = base.busy.iter().map(String::as_str).collect();
            here.extend(
                out.iter()
                    .filter(|(f, _)| f.from == s.from)
                    .map(|(f, _)| f.squadron.as_str()),
            );
            here.insert(&s.squadron);
            if self.facility_over(&s.from, &here) {
                return Err(Illegal::new(
                    "37.24",
                    format!("{} can handle {} squadrons a stage", s.from, base.level),
                ));
            }
            taken.extend(&picks);
            out.push((
                Flight {
                    side,
                    squadron: s.squadron.clone(),
                    from: s.from.clone(),
                    planes: picks,
                    pilots: BTreeMap::new(),
                    mission: Mission::Cap {
                        hex: s.hex.clone(),
                        offensive: true,
                    },
                    to: Some(s.hex.clone()),
                    night: s.night,
                    scrambled: true,
                    fought: false,
                },
                need,
            ));
        }
        Ok(out)
    }

    /// Both sides' answers to the missions they see: scrambles roll, then
    /// interceptions are fought (40.27, 40.3x).
    pub(super) fn air_respond(&mut self, data: &Data, events: &mut Vec<Event>) {
        let Some(mut sky) = self.air_mut().sky.take() else {
            return;
        };
        let answers = std::mem::take(&mut sky.respond);
        for (side, (_, scrambles)) in &answers {
            // Checked when answered.
            self.air_mut().sky = Some(sky.clone());
            let up = self
                .air_scrambles(data, *side, scrambles)
                .unwrap_or_default();
            for (mut f, need) in up {
                self.air_take_off(data, &f);
                let die = u32::from(self.rng.d6());
                events.push(Event::Air(AirEvent::Scrambled {
                    side: *side,
                    squadron: f.squadron.clone(),
                    hex: f.to.clone().expect("a scramble names its hex"),
                    success: die <= need,
                }));
                if die <= need {
                    self.air_crew(data, std::slice::from_mut(&mut f));
                    sky.flights.push(f);
                }
            }
        }
        self.air_mut().sky = Some(sky.clone());
        // 40.27: a mission may be met again, but in a different hex (E-044).
        let mut met: BTreeSet<(Side, HexId, HexId)> = BTreeSet::new();
        for (side, (intercepts, _)) in &answers {
            let mut used: BTreeSet<&str> = BTreeSet::new();
            for i in intercepts {
                if !used.insert(&i.squadron) {
                    continue;
                }
                let patrol = sky.flights.iter().position(|f| {
                    f.side == *side && f.squadron == i.squadron && is_offensive(f) && !f.scrambled
                });
                let Some(patrol) = patrol else { continue };
                let mut who = vec![patrol];
                who.extend((0..sky.flights.len()).filter(|n| {
                    let f = &sky.flights[*n];
                    f.side != *side && !f.night && in_the_fight(f, &i.target)
                }));
                if who.len() == 1 || !met.insert((*side, i.target.clone(), i.at.clone())) {
                    continue;
                }
                events.push(Event::Air(AirEvent::Intercepted {
                    side: *side,
                    hex: i.at.clone(),
                }));
                let mut flights = std::mem::take(&mut sky.flights);
                self.air_fight(data, &mut flights, &who, Some(&i.at), events);
                sky.flights = flights;
            }
        }
        sky.flights.retain(|f| !f.planes.is_empty());
        self.air_mut().sky = Some(sky);
    }

    /// What taking off costs, whatever comes of it (38.x).
    pub(super) fn air_take_off(&mut self, data: &Data, f: &Flight) {
        let bombs = matches!(f.mission, Mission::Bomb { .. } | Mission::ConvoyBomb { .. });
        // 38.44: a fighter bombing loads as it goes; checked when the
        // mission was committed.
        if bombs && self.air_joint() {
            let at = self.air_ref().facilities[&f.from].at.clone();
            let ammo = self.air_loads_at_take_off(data, &f.planes);
            self.air_spend(data, f.side, &at, crate::logistics::Supply::Ammo, ammo);
        }
        let air = self.air_mut();
        for id in &f.planes {
            let a = air.aircraft.get_mut(id).expect("picked");
            a.fuelled = false;
            a.refitted = false;
            // 38.45: a bomb load is gone on any mission it flew.
            if bombs {
                a.armed = false;
            }
        }
        air.squadrons.get_mut(&f.squadron).expect("own").sorties += f.planes.len() as u32;
        air.facilities
            .get_mut(&f.from)
            .expect("own")
            .busy
            .insert(f.squadron.clone());
    }

    /// The hex a mission flies to.
    pub(super) fn air_mission_hex(&self, mission: &Mission) -> Option<HexId> {
        let field = |id: &str| self.air_ref().facilities.get(id)?.at.hex().cloned();
        match mission {
            Mission::Transfer { to }
            | Mission::Transport { to, .. }
            | Mission::Supply { to, .. } => field(to),
            Mission::ConvoyRecon { .. }
            | Mission::ConvoyCap { .. }
            | Mission::ConvoyBomb { .. }
            | Mission::ConvoySuppress { .. }
            | Mission::MaltaCap
            | Mission::BoxCap { .. } => None,
            Mission::Recon { hex }
            | Mission::Airdrop { hex, .. }
            | Mission::SupplyDrop { hex, .. }
            | Mission::Cap { hex, .. }
            | Mission::FlakSuppression { hex } => Some(hex.clone()),
            Mission::Bomb { target } => match target {
                BombTarget::Troops { hex, .. }
                | BombTarget::Trucks { hex }
                | BombTarget::Dump { hex }
                | BombTarget::Fortification { hex }
                | BombTarget::Port { hex }
                | BombTarget::Mine { hex }
                | BombTarget::Road { hex }
                | BombTarget::Railway { hex }
                | BombTarget::Flak { hex } => Some(hex.clone()),
                BombTarget::Facility { facility } => field(facility),
                BombTarget::BoxPort { .. } => None,
                BombTarget::Ship { ship } => self.pieces.get(ship).and_then(|p| p.hex().cloned()),
            },
            Mission::Strafe { target } => match target {
                StrafeTarget::Infantry { hex }
                | StrafeTarget::Trucks { hex }
                | StrafeTarget::Dump { hex }
                | StrafeTarget::Pipeline { hex }
                | StrafeTarget::Port { hex } => Some(hex.clone()),
                StrafeTarget::Aircraft { facility } => field(facility),
            },
        }
    }

    /// The step after the missions are in the air.
    pub(super) fn air_ask(&mut self, step: AirStep) {
        let waiting = self.air_sides();
        self.pending = Some(crate::state::Pending::Air { step, waiting });
    }
}
