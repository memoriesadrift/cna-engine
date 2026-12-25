//! Replacement points planned from the Axis Replacement Pool (20.6) and
//! the Commonwealth Production System (20.7): planned in phase C of a
//! Game-Turn's first OpStage, landed in the Arrival phase two (Axis) or
//! four (Commonwealth) Game-Turns later, trained (20.43), then waiting
//! in their hex for a unit to absorb them (20.41).
//!
//! Points are not counters: they move as their owner orders in its truck
//! convoy phase (20.42, 20.46) and fight no one.

use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::logistics::TruckPoints;
use crate::logistics::proportional;
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::oa::Nation;
use cna_data::production::{Item, Per, ReplacementClass};
use cna_data::scenario::Side;
use cna_rules::movement::Mobility;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The ports an Axis lot may be sent to: on the map, and a major city, so
/// the points may train where they land (20.43).
pub const AXIS_PORTS: [&str; 2] = ["benghazi", "tobruk"];

/// The CP a group of points may spend in a truck convoy phase: foot for
/// infantry and guns, vehicle for tanks and recce (20.42d).
pub const FOOT_CPA: u32 = 10;
pub const VEHICLE_CPA: u32 = 25;

/// Points planned and, once `landed`, ashore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lot {
    pub side: Side,
    pub nation: String,
    pub item: String,
    pub points: u32,
    pub turn: u8,
    pub stage: u8,
    /// Where it lands: a port for the Axis, "cairo" or "alexandria".
    pub port: String,
    #[serde(default)]
    pub landed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trainee {
    pub side: Side,
    pub hex: HexId,
    pub name: String,
    pub points: u32,
    /// OpStages still to train.
    pub left: u8,
}

/// Commonwealth truck points on their way (20.78).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruckLot {
    pub turn: u8,
    pub stage: u8,
    pub trucks: TruckPoints,
}

/// Waiting points that may move now, and where each path ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MoveOption {
    pub from: HexId,
    pub name: String,
    pub points: u32,
    pub to: Vec<Vec<HexId>>,
}

/// A row that may be planned now, for the view and the computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanOption {
    pub nation: String,
    pub item: String,
    pub name: String,
    pub room: u32,
    pub turn: u8,
    pub tonnage: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Production {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lots: Vec<Lot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub training: Vec<Trainee>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trucks: Vec<TruckLot>,
    /// Hexes whose points have moved this truck convoy phase.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub moved: BTreeSet<HexId>,
}

impl Production {
    pub fn is_empty(&self) -> bool {
        *self == Production::default()
    }
}

/// `n` points dealt one at a time to the least loaded OpStage, the earlier
/// taking ties.
fn spread(load: &mut [u32; 3], n: u32) -> [u32; 3] {
    let mut out = [0; 3];
    for _ in 0..n {
        let i = (0..3).min_by_key(|i| (load[*i], *i)).unwrap_or(0);
        load[i] += 1;
        out[i] += 1;
    }
    out
}

fn nation_side(nation: &str) -> Side {
    if nation == "cw" { Side::Cw } else { Side::Axis }
}

/// Whether `name` is a class of points rather than a weapon (20.2), and
/// the nation and class it names.
pub(crate) fn class_points(name: &str) -> Option<(Nation, ReplacementClass)> {
    let (nation, rest) = name.split_once(' ')?;
    let nation = match nation {
        "German" => Nation::De,
        "Italian" => Nation::It,
        "Commonwealth" => Nation::Cw,
        _ => return None,
    };
    match rest {
        "infantry" => Some((nation, ReplacementClass::Infantry)),
        "armoured recce" => Some((nation, ReplacementClass::Recce)),
        _ => None,
    }
}

impl GameState {
    /// Whether class points fit `piece` (19.6x); none for a weapon's.
    pub(crate) fn fits_class(&self, data: &Data, piece: &Piece, name: &str) -> Option<bool> {
        let (nation, class) = class_points(name)?;
        let kind = piece
            .nation
            .zip(piece.id_code.as_deref())
            .and_then(|(n, code)| data.chars.row(n, code))
            .map(|r| r.unit_type.as_str())
            .unwrap_or_default();
        let of_class = match class {
            ReplacementClass::Infantry => kind.starts_with("Infantry"),
            _ => kind.starts_with("Recon") || kind.starts_with("Recce"),
        };
        Some(piece.nation == Some(nation) && of_class)
    }

    /// The first Game-Turn the scenario lets `side` receive points, and
    /// any Game-Turns in which it receives none (60.47, 61.38, 63.38).
    pub(crate) fn scenario_bars(data: &Data, side: Side, turn: u8) -> Option<&'static str> {
        let month = data
            .calendar
            .week(u32::from(turn))
            .map(|w| (w.year, w.month))
            .unwrap_or_default();
        match data.slug() {
            "grazianis-offensive" if side == Side::Cw && month < (1940, 11) => {
                Some("no Commonwealth points arrive before November 1940 (60.47)")
            }
            "rommels-arrival" | "desert-fox-campaign" if side == Side::Cw && month == (1941, 3) => {
                Some("no Commonwealth replacements arrive in March 1941 (61.38)")
            }
            "the-long-retreat" if turn < 105 => Some("none arrive before Game-Turn 105 (63.38)"),
            _ => None,
        }
    }

    /// 32.81-32.83: abstract air removes anti-air replacements.
    fn out_of_play(&self, item: &Item) -> bool {
        (self.modules.abstract_supply || self.modules.logistics_game)
            && !self.modules.air_game
            && item.item.contains("-aa")
    }

    /// `lifetime`, for this game's rules.
    pub(crate) fn replacement_lifetime(&self, data: &Data, item: &Item) -> Option<u32> {
        let whole = Self::lifetime(data, item);
        if !self.cuts_italian_chart(data) || item.nation != "it" {
            return whole;
        }
        // 64.53: the Axis keeps 60 CV points.
        if item.item == "cv-l3-or-cv-33-35" {
            return Some(60);
        }
        whole.map(|n| n - plannable_through(data, item, n, ITALIAN_CUT_TURN).div_ceil(2))
    }

    fn cuts_italian_chart(&self, data: &Data) -> bool {
        self.modules.land_rules_2 && data.slug() == "short-campaign-game"
    }

    /// The most of `item` the scenario leaves in the whole game.
    fn lifetime(data: &Data, item: &Item) -> Option<u32> {
        // The Italian chart prints a ceiling by dates, and no other.
        let dated: u32 = item.periods.iter().filter_map(|p| p.total).sum();
        let whole = item.total.or((dated > 0).then_some(dated));
        let cw = item.nation == "cw";
        match data.slug() {
            // 63.38: 10 % rounded up; 63.47: 5 % rounded down.
            "the-long-retreat" if cw => whole.map(|n| n.div_ceil(10)),
            "the-long-retreat" => whole.map(|n| n / 20),
            // 64.54.
            "short-campaign-game" if cw => match item.item.as_str() {
                "armoured-recce" => Some(75),
                "light-aa" => Some(70),
                "25-pounder" => Some(230),
                "2-pounder" => Some(50),
                "mark-vi-light" => Some(5),
                "a9-cruiser" | "a10-cruiser" => Some(3),
                "a13-cruiser" => Some(5),
                "matilda" => Some(20),
                _ => whole,
            },
            _ => whole,
        }
    }

    /// How many more points of `item` may be planned for Game-Turn `turn`
    /// (20.61, 20.66, 20.78), or why none.
    pub fn replacement_room(&self, data: &Data, item: &Item, turn: u8) -> Result<u32, Illegal> {
        let case = if item.nation == "cw" {
            "20.78"
        } else {
            "20.66"
        };
        let side = nation_side(item.nation);
        if let Some(why) = Self::scenario_bars(data, side, turn) {
            return Err(Illegal::new(case, why));
        }
        if turn > data.scenario.end.game_turn {
            return Err(Illegal::new(
                "20.21",
                "the game ends before they would arrive",
            ));
        }
        if self.out_of_play(item) {
            return Err(Illegal::new(
                "32.8",
                "anti-air points are out of play without the Air Game",
            ));
        }
        let open = |p: &cna_data::production::ItemPeriod| {
            turn >= p.from_turn && p.to_turn.is_none_or(|t| turn <= t)
        };
        let Some(period) = item.periods.iter().rfind(|p| open(p)) else {
            return Err(Illegal::new(
                case,
                format!("none may be planned for Game-Turn {turn}"),
            ));
        };
        let mine = || {
            self.production
                .lots
                .iter()
                .filter(|l| l.nation == item.nation && l.item == item.item)
        };
        let month = |t: u8| data.calendar.week(u32::from(t)).map(|w| (w.year, w.month));
        let same = |t: u8| match period.max_per {
            Some(Per::Month) => month(t) == month(turn),
            Some(Per::Fortnight) => (t.saturating_sub(1)) / 2 == (turn - 1) / 2,
            _ => t == turn,
        };
        let drawn: u32 = mine().map(|l| l.points).sum();
        let mut room = self
            .replacement_lifetime(data, item)
            .unwrap_or(u32::MAX)
            .saturating_sub(drawn);
        if let Some(max) = period.max {
            let window: u32 = mine().filter(|l| same(l.turn)).map(|l| l.points).sum();
            room = room.min(max.saturating_sub(window));
        }
        // A printed total runs on until the next one begins: the Italian
        // infantry's first hundred could not be reached in its own dates.
        let totals = || item.periods.iter().filter(|p| p.total.is_some());
        if let Some(dated) = totals().rfind(|p| p.from_turn <= turn)
            && let Some(total) = dated.total
        {
            let next = totals()
                .map(|p| p.from_turn)
                .find(|from| *from > dated.from_turn);
            let within: u32 = mine()
                .filter(|l| l.turn >= dated.from_turn && next.is_none_or(|t| l.turn < t))
                .map(|l| l.points)
                .sum();
            room = room.min(total.saturating_sub(within));
        }
        Ok(room)
    }

    /// The Game-Turn `side`'s points planned now arrive in (20.21).
    pub fn replacement_turn(&self, data: &Data, side: Side) -> u8 {
        let lead = match side {
            Side::Axis => data.production.axis_lead,
            Side::Cw => data.production.cw_lead,
        };
        self.clock.game_turn.saturating_add(lead)
    }

    /// `Order::PlanReplacements` (20.63, 20.72).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plan_replacements(
        &mut self,
        data: &Data,
        player: Side,
        nation: &str,
        item: &str,
        points: u32,
        stage: u8,
        port: &str,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.production {
            return Err(Illegal::new(
                "20.6",
                "replacement production is not in play",
            ));
        }
        if self.clock.phase != Phase::Organisation || self.clock.stage != 1 {
            return Err(Illegal::new(
                "20.63",
                format!(
                    "replacements are planned in phase C of a Game-Turn's first OpStage, not at {}",
                    self.clock
                ),
            ));
        }
        let row = data
            .production
            .item(nation, item)
            .filter(|i| nation_side(i.nation) == player)
            .ok_or_else(|| {
                Illegal::new("20.23", format!("{player} has no {nation} {item} to plan"))
            })?
            .clone();
        if !(1..=3).contains(&stage) {
            return Err(Illegal::new("20.21", "points arrive in OpStage 1, 2 or 3"));
        }
        let ports: &[&str] = match player {
            Side::Axis => &AXIS_PORTS,
            Side::Cw => &["cairo", "alexandria"],
        };
        if !ports.contains(&port) {
            let case = if player == Side::Axis {
                "20.43"
            } else {
                "20.76"
            };
            return Err(Illegal::new(
                case,
                format!("points land at {}, not {port}", ports.join(" or ")),
            ));
        }
        let turn = self.replacement_turn(data, player);
        let room = self.replacement_room(data, &row, turn)?;
        if points == 0 || points > room {
            let case = if player == Side::Axis {
                "20.66"
            } else {
                "20.78"
            };
            return Err(Illegal::new(
                case,
                format!(
                    "{room} more {} may be planned for Game-Turn {turn}",
                    row.weapon
                ),
            ));
        }
        // 20.74: the Commonwealth's are spread over the OpStages.
        let split: Vec<(u8, u32)> = match player {
            Side::Axis => vec![(stage, points)],
            Side::Cw => (1..=3u8)
                .zip(spread(&mut self.cw_stage_load(turn), points))
                .filter(|(_, n)| *n > 0)
                .collect(),
        };
        for (stage, points) in split {
            self.production.lots.push(Lot {
                side: player,
                nation: nation.to_string(),
                item: item.to_string(),
                points,
                turn,
                stage,
                port: port.to_string(),
                landed: false,
            });
        }
        Ok(vec![Event::ReplacementsPlanned {
            side: player,
            name: row.weapon.clone(),
            points,
            turn,
            port: port.to_string(),
        }])
    }

    /// Tons of convoy space the Axis points due in `turn` take, ahead of
    /// any supplies (20.64, 56.24).
    pub(crate) fn replacement_tons(&self, data: &Data, turn: u8) -> u32 {
        self.production
            .lots
            .iter()
            .filter(|l| l.side == Side::Axis && l.turn == turn)
            .map(|l| {
                data.production
                    .item(&l.nation, &l.item)
                    .map_or(0, |i| i.tonnage * l.points)
            })
            .sum()
    }

    /// The Commonwealth points of every kind already due in each OpStage
    /// of `turn`.
    fn cw_stage_load(&self, turn: u8) -> [u32; 3] {
        let mut load = [0; 3];
        let lots = self
            .production
            .lots
            .iter()
            .filter(|l| l.side == Side::Cw && l.turn == turn)
            .map(|l| (l.stage, l.points));
        let trucks = self
            .production
            .trucks
            .iter()
            .filter(|l| l.turn == turn)
            .map(|l| (l.stage, l.trucks.total()));
        for (stage, points) in lots.chain(trucks) {
            load[usize::from(stage.clamp(1, 3) - 1)] += points;
        }
        load
    }

    /// 58.43, while the air is abstract: a tenth of the month's trucks,
    /// rounded up once, go to the air facilities. Taken as the month's
    /// first OpStage arrives, from whichever stage then has most.
    fn lose_trucks_to_the_air(&mut self) {
        if !self.modules.logistics_game || self.modules.air_game {
            return;
        }
        let now = (self.clock.game_turn, self.clock.stage);
        let months: BTreeSet<u8> = self
            .production
            .trucks
            .iter()
            .filter(|l| l.stage == 1 && (l.turn, l.stage) <= now)
            .map(|l| l.turn)
            .collect();
        for turn in months {
            let mut sum = TruckPoints::default();
            for lot in self.production.trucks.iter().filter(|l| l.turn == turn) {
                sum.light += lot.trucks.light;
                sum.medium += lot.trucks.medium;
                sum.heavy += lot.trucks.heavy;
            }
            let lose = proportional(
                &[sum.light, sum.medium, sum.heavy],
                sum.total().div_ceil(10),
            );
            for (class, n) in ["light", "medium", "heavy"].into_iter().zip(lose) {
                for _ in 0..n {
                    let load = self.cw_stage_load(turn);
                    let lot = self
                        .production
                        .trucks
                        .iter_mut()
                        .filter_map(|l| {
                            let mut probe = l.trucks;
                            (l.turn == turn && *probe.class_mut(class) > 0).then_some(l)
                        })
                        .max_by_key(|l| (load[usize::from(l.stage.clamp(1, 3) - 1)], l.stage));
                    if let Some(lot) = lot {
                        *lot.trucks.class_mut(class) -= 1;
                    }
                }
            }
        }
    }

    /// The Commonwealth's die rolls for trucks and infantry, made as a
    /// Game-Turn opens and arriving four later (20.73, 20.78).
    fn roll_production(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.replacement_turn(data, Side::Cw);
        if turn > data.scenario.end.game_turn || Self::scenario_bars(data, Side::Cw, turn).is_some()
        {
            return;
        }
        // 20.72: the column of the Game-Turn they arrive in.
        let late = turn > 30;
        let mut trucks = TruckPoints::default();
        for class in ["light", "medium", "heavy"] {
            let die = self.rng.d6();
            let Some(row) = data.production.cw_trucks.iter().find(|r| r.die == die) else {
                continue;
            };
            let roll = if late {
                row.turns_31_107
            } else {
                row.turns_1_30
            };
            *trucks.class_mut(class) = match class {
                "light" => roll.light,
                "medium" => roll.medium,
                _ => roll.heavy,
            };
        }
        let dice = self.rng.d6() + self.rng.d6();
        let infantry = data
            .production
            .infantry_bands
            .iter()
            .position(|(a, b)| (*a..=*b).contains(&turn))
            .and_then(|band| {
                let row = data.production.infantry.iter().find(|r| r.dice == dice)?;
                row.points.get(band).copied()
            })
            .unwrap_or(0);
        // 20.74: all of the month's points together, as evenly as they go.
        let mut load = self.cw_stage_load(turn);
        let light = spread(&mut load, trucks.light);
        let medium = spread(&mut load, trucks.medium);
        let heavy = spread(&mut load, trucks.heavy);
        let foot = spread(&mut load, infantry);
        for stage in 1..=3u8 {
            let i = usize::from(stage - 1);
            let part = TruckPoints {
                light: light[i],
                medium: medium[i],
                heavy: heavy[i],
            };
            if !part.is_empty() {
                self.production.trucks.push(TruckLot {
                    turn,
                    stage,
                    trucks: part,
                });
            }
            if foot[i] > 0 {
                self.production.lots.push(Lot {
                    side: Side::Cw,
                    nation: "cw".into(),
                    item: "infantry".into(),
                    points: foot[i],
                    turn,
                    stage,
                    port: "cairo".into(),
                    landed: false,
                });
            }
        }
        events.push(Event::ProductionRolled {
            side: Side::Cw,
            turn,
            trucks,
            infantry,
        });
    }

    /// The hex a lot lands in; none while its port is not its side's.
    fn landing_hex(&self, data: &Data, lot: &Lot) -> Option<HexId> {
        if lot.side == Side::Axis && self.port_holder(&lot.port) != Side::Axis {
            return AXIS_PORTS
                .iter()
                .find(|p| self.port_holder(p) == Side::Axis)
                .and_then(|p| data.map.place(p))
                .map(|p| p.hex.clone());
        }
        data.map.place(&lot.port).map(|p| p.hex.clone())
    }

    /// The Arrival phase (20.21): this OpStage's points and trucks land.
    pub(crate) fn production_arrive(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.production {
            return;
        }
        let (turn, stage) = (self.clock.game_turn, self.clock.stage);
        if stage == 1 {
            self.roll_production(data, events);
        }
        let due: Vec<usize> = (0..self.production.lots.len())
            .filter(|i| {
                let l = &self.production.lots[*i];
                !l.landed && (l.turn, l.stage) <= (turn, stage)
            })
            .collect();
        for i in due {
            let lot = self.production.lots[i].clone();
            // A lot with nowhere to land waits.
            let Some(hex) = self.landing_hex(data, &lot) else {
                continue;
            };
            let (name, class) = match data.production.item(&lot.nation, &lot.item) {
                Some(item) => (item.weapon.clone(), item.class),
                None => ("Commonwealth infantry".into(), ReplacementClass::Infantry),
            };
            self.production.lots[i].landed = true;
            // Training may begin in the stage of arrival (20.43).
            // Counted down as each later stage opens.
            let left = data.production.training_stages(class);
            events.push(Event::ReplacementsArrived {
                side: lot.side,
                hex: hex.clone(),
                name: name.clone(),
                points: lot.points,
                training: left,
            });
            if left == 0 {
                self.add_waiting(lot.side, &hex, &name, lot.points);
            } else {
                self.production.training.push(Trainee {
                    side: lot.side,
                    hex,
                    name,
                    points: lot.points,
                    left,
                });
            }
        }
        self.production_trucks_arrive(data, events);
    }

    pub(crate) fn production_trucks_arrive(&mut self, data: &Data, events: &mut Vec<Event>) {
        self.lose_trucks_to_the_air();
        let now = (self.clock.game_turn, self.clock.stage);
        let due: Vec<TruckLot> = self
            .production
            .trucks
            .iter()
            .filter(|l| (l.turn, l.stage) <= now)
            .copied()
            .collect();
        self.production.trucks.retain(|l| (l.turn, l.stage) > now);
        let Some(hex) = data.map.place("cairo").map(|p| p.hex.clone()) else {
            return;
        };
        for lot in due {
            if self.modules.logistics_game {
                let kept = lot.trucks;
                if !kept.is_empty() {
                    self.join_convoy(data, Side::Cw, Location::Hex(hex.clone()), kept);
                }
                events.push(Event::ProductionTrucks {
                    side: Side::Cw,
                    hex: hex.clone(),
                    trucks: kept,
                });
            } else if self.modules.abstract_supply {
                // 32.52, 47.53: motorisation points for the medium and
                // heavy trucks.
                let points = lot.trucks.medium + lot.trucks.heavy;
                let Some(key) = Location::Hex(hex.clone()).key() else {
                    continue;
                };
                *self
                    .motorisation
                    .entry(Side::Cw)
                    .or_default()
                    .entry(key)
                    .or_default() += points;
                events.push(Event::ProductionTrucks {
                    side: Side::Cw,
                    hex: hex.clone(),
                    trucks: lot.trucks,
                });
            }
        }
    }

    pub(crate) fn add_waiting(&mut self, side: Side, hex: &HexId, name: &str, points: u32) {
        *self
            .repaired
            .entry(side)
            .or_default()
            .entry(hex.clone())
            .or_default()
            .entry(name.to_string())
            .or_default() += points;
    }

    /// One OpStage of training for the points that have arrived (20.43).
    pub(crate) fn train_replacements(&mut self, events: &mut Vec<Event>) {
        let mut done = Vec::new();
        for t in &mut self.production.training {
            t.left = t.left.saturating_sub(1);
            if t.left == 0 {
                done.push(t.clone());
            }
        }
        self.production.training.retain(|t| t.left > 0);
        for t in done {
            self.add_waiting(t.side, &t.hex, &t.name, t.points);
            events.push(Event::ReplacementsTrained {
                side: t.side,
                hex: t.hex,
                name: t.name,
                points: t.points,
            });
        }
    }

    /// Whether the phasing side has points that may still move (20.46).
    pub(crate) fn replacements_to_move(&self) -> bool {
        self.modules.production
            && self.phasing().is_some_and(|side| {
                self.repaired
                    .get(&side)
                    .is_some_and(|m| m.keys().any(|h| !self.production.moved.contains(h)))
            })
    }

    /// `Order::MoveReplacements` (20.42, 20.46): waiting points walk or
    /// drive `path` in their owner's truck convoy phase, never into an
    /// enemy ZOC without a friendly combat unit.
    pub(crate) fn move_replacements(
        &mut self,
        data: &Data,
        player: Side,
        from: &HexId,
        path: &[HexId],
        name: &str,
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.production {
            return Err(Illegal::new(
                "20.46",
                "replacement production is not in play",
            ));
        }
        if self.clock.phase != Phase::TruckConvoy || self.phasing() != Some(player) {
            return Err(Illegal::new(
                "20.46",
                format!(
                    "replacement points move in their owner's truck convoy phase, not at {}",
                    self.clock
                ),
            ));
        }
        let waiting = self
            .repaired
            .get(&player)
            .and_then(|m| m.get(from))
            .and_then(|m| m.get(name))
            .copied()
            .unwrap_or(0);
        if points == 0 || points > waiting {
            return Err(Illegal::new(
                "20.46",
                format!("{waiting} {name} points wait in {from}, not {points}"),
            ));
        }
        if self.production.moved.contains(from) {
            return Err(Illegal::new(
                "20.46",
                format!("points in {from} have moved this phase"),
            ));
        }
        let Some(to) = path.last().filter(|to| *to != from) else {
            return Err(Illegal::new("20.46", "a move needs a path that leaves"));
        };
        let (mobility, cpa) = self.points_mobility(data, name);
        let none = Default::default();
        let mut cp = Cp::ZERO;
        let mut at = from;
        for step in path {
            if !data.map.adjacent(at, step) {
                return Err(Illegal::new(
                    "8.1x",
                    format!("{step} is not adjacent to {at}"),
                ));
            }
            if self
                .pieces
                .values()
                .any(|q| q.side != player && q.kind.holds_ground() && q.hex() == Some(step))
                || (!self.friendly_combat_in(step, player, &[])
                    && self.zoc_at(data, step, player) != crate::zoc::Zoc::Clear)
            {
                return Err(Illegal::new(
                    "20.42",
                    format!("replacement points do not enter {step}: the enemy controls it"),
                ));
            }
            let Some(c) = self.trace_step(data, mobility, &none, at, step) else {
                return Err(Illegal::new(
                    "8.37",
                    format!("the points may not move from {at} into {step}"),
                ));
            };
            cp += c;
            if cp > Cp::whole(cpa) {
                return Err(Illegal::new(
                    "20.42",
                    format!("the move costs {cp} CP by {step}: these points have {cpa}"),
                ));
            }
            at = step;
        }
        let mine = self.repaired.get_mut(&player).expect("checked");
        let here = mine.get_mut(from).expect("checked");
        *here.get_mut(name).expect("checked") -= points;
        here.retain(|_, n| *n > 0);
        mine.retain(|_, m| !m.is_empty());
        self.add_waiting(player, to, name, points);
        self.production.moved.insert(to.clone());
        Ok(vec![Event::ReplacementsMoved {
            side: player,
            path: std::iter::once(from.clone())
                .chain(path.iter().cloned())
                .collect(),
            name: name.to_string(),
            points,
        }])
    }

    /// `side`'s units on the map that points of `name` would rebuild, with
    /// the room each has (19.61, 19.6x).
    pub fn replacement_wants(
        &self,
        data: &Data,
        side: Side,
        name: &str,
    ) -> Vec<(PieceId, HexId, u32)> {
        self.pieces
            .values()
            .filter(|p| p.side == side && matches!(p.kind, PieceKind::Combat | PieceKind::Hq))
            .filter(|p| self.fits(data, p, name))
            .filter_map(|p| {
                let room = self
                    .toe_ceiling(data, p)
                    .saturating_sub(p.toe + self.held_for(&p.id));
                Some((p.id.clone(), p.hex()?.clone(), room)).filter(|(_, _, n)| *n > 0)
            })
            .collect()
    }

    /// Points of `name` `side` has planned, training or waiting.
    pub fn replacements_coming(&self, data: &Data, side: Side, name: &str) -> u32 {
        let lots: u32 = self
            .production
            .lots
            .iter()
            .filter(|l| l.side == side && !l.landed)
            .filter(|l| {
                data.production
                    .item(&l.nation, &l.item)
                    .map_or("Commonwealth infantry", |i| i.weapon.as_str())
                    == name
            })
            .map(|l| l.points)
            .sum();
        let training: u32 = self
            .production
            .training
            .iter()
            .filter(|t| t.side == side && t.name == name)
            .map(|t| t.points)
            .sum();
        let waiting: u32 = self
            .repaired
            .get(&side)
            .into_iter()
            .flat_map(|m| m.values())
            .filter_map(|m| m.get(name))
            .sum();
        lots + training + waiting
    }

    /// How `name`'s points move, and their CPA (20.42d).
    fn points_mobility(&self, data: &Data, name: &str) -> (Mobility, u32) {
        let vehicles = class_points(name).map_or_else(
            || {
                [Nation::Cw, Nation::De, Nation::It].iter().any(|n| {
                    data.weapons
                        .resolve(*n, name)
                        .is_some_and(|w| w.class == cna_data::weapons::WeaponClass::Tank)
                })
            },
            |(_, c)| c == ReplacementClass::Recce,
        );
        if vehicles {
            (Mobility::Vehicle, VEHICLE_CPA)
        } else {
            (Mobility::Foot, FOOT_CPA)
        }
    }

    /// Whether the enemy's ground or ZOC bars replacement points (20.42a).
    fn bars_points(&self, data: &Data, hex: &HexId, side: Side) -> bool {
        self.pieces
            .values()
            .any(|q| q.side != side && q.kind.holds_ground() && q.hex() == Some(hex))
            || (!self.friendly_combat_in(hex, side, &[])
                && self.zoc_at(data, hex, side) != crate::zoc::Zoc::Clear)
    }

    /// Where the side's waiting points may move now, cheapest paths.
    pub fn replacement_moves(&self, data: &Data, side: Side) -> Vec<MoveOption> {
        if !self.modules.production
            || self.pending.is_some()
            || self.clock.phase != Phase::TruckConvoy
            || self.phasing() != Some(side)
        {
            return Vec::new();
        }
        let none = Default::default();
        // Hexes the enemy closes, asked of once each.
        let mut barred: BTreeMap<HexId, bool> = BTreeMap::new();
        let mut out = Vec::new();
        for (from, held) in self.repaired.get(&side).into_iter().flatten() {
            if self.production.moved.contains(from) {
                continue;
            }
            for (name, points) in held {
                let (mobility, cpa) = self.points_mobility(data, name);
                let cpa = Cp::whole(cpa);
                let mut best: BTreeMap<HexId, (Cp, Vec<HexId>)> = BTreeMap::new();
                best.insert(from.clone(), (Cp::ZERO, Vec::new()));
                // Cheapest first, so that no hex is gone through twice.
                let mut open = BTreeSet::from([(Cp::ZERO, from.clone())]);
                while let Some((_, at)) = open.pop_first() {
                    let (spent, path) = best[&at].clone();
                    for next in data.map.neighbours(&at) {
                        if *barred
                            .entry(next.clone())
                            .or_insert_with(|| self.bars_points(data, &next, side))
                        {
                            continue;
                        }
                        let Some(c) = self.trace_step(data, mobility, &none, &at, &next) else {
                            continue;
                        };
                        let mut total = spent;
                        total += c;
                        if total > cpa || best.get(&next).is_some_and(|(b, _)| *b <= total) {
                            continue;
                        }
                        let mut way = path.clone();
                        way.push(next.clone());
                        if let Some((was, _)) = best.insert(next.clone(), (total, way)) {
                            open.remove(&(was, next.clone()));
                        }
                        open.insert((total, next));
                    }
                }
                best.remove(from);
                out.push(MoveOption {
                    from: from.clone(),
                    name: name.clone(),
                    points: *points,
                    to: best.into_values().map(|(_, p)| p).collect(),
                });
            }
        }
        out
    }

    /// 64.74: the points allotted on `side`'s charts and never planned.
    pub(crate) fn unused_replacements(&self, data: &Data, side: Side) -> u32 {
        // Without 64.53's cuts the short campaign's Axis totals are unknown.
        if side == Side::Axis
            && data.slug() == "short-campaign-game"
            && !self.cuts_italian_chart(data)
        {
            return 0;
        }
        data.production
            .items
            .iter()
            .filter(|i| nation_side(i.nation) == side && !self.out_of_play(i))
            .map(|i| {
                let drawn: u32 = self
                    .production
                    .lots
                    .iter()
                    .filter(|l| l.nation == i.nation && l.item == i.item)
                    .map(|l| l.points)
                    .sum();
                self.replacement_lifetime(data, i)
                    .unwrap_or(0)
                    .saturating_sub(drawn)
            })
            .sum()
    }

    /// The rows `side` may plan from now, with room (20.6, 20.7).
    pub fn production_options(&self, data: &Data, side: Side) -> Vec<PlanOption> {
        if !self.modules.production
            || self.clock.phase != Phase::Organisation
            || self.clock.stage != 1
            || self.pending.is_some()
            || self.to_act() != Some(side)
        {
            return Vec::new();
        }
        let turn = self.replacement_turn(data, side);
        data.production
            .items
            .iter()
            .filter(|i| nation_side(i.nation) == side)
            .filter_map(|i| {
                let room = self.replacement_room(data, i, turn).ok()?;
                (room > 0).then(|| PlanOption {
                    nation: i.nation.to_string(),
                    item: i.item.clone(),
                    name: i.weapon.clone(),
                    room,
                    turn,
                    tonnage: i.tonnage,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::Order;
    use crate::state::Modules;

    fn data() -> Data {
        Data::load("campaign-game").unwrap()
    }

    /// Phase C of `turn`'s first OpStage, `side` to act.
    fn planning(data: &Data, turn: u8, side: Side) -> GameState {
        let mut state = GameState::with_modules(data, 7, Modules::ALL).unwrap();
        state.pending = None;
        state.clock.game_turn = turn;
        state.clock.stage = 1;
        state.clock.phase = Phase::Organisation;
        state.player_a = Some(side);
        state.organised = false;
        state
    }

    fn plan(nation: &str, item: &str, points: u32, port: &str) -> Order {
        Order::PlanReplacements {
            nation: nation.into(),
            item: item.into(),
            points,
            stage: 2,
            port: port.into(),
        }
    }

    #[test]
    fn commonwealth_guns_are_planned_four_turns_ahead_over_the_stages_20_74() {
        let data = data();
        let mut state = planning(&data, 10, Side::Cw);
        state
            .apply(&data, Side::Cw, plan("cw", "25-pounder", 4, "cairo"))
            .unwrap();
        let lots: Vec<(u8, u8, u32)> = state
            .production
            .lots
            .iter()
            .map(|l| (l.turn, l.stage, l.points))
            .collect();
        assert_eq!(lots, [(14, 1, 2), (14, 2, 1), (14, 3, 1)]);
        // Four a turn (20.78): no fifth.
        let e = state
            .apply(&data, Side::Cw, plan("cw", "25-pounder", 1, "cairo"))
            .unwrap_err();
        assert_eq!(e.case, "20.78");
    }

    #[test]
    fn a_row_is_not_planned_before_its_first_turn_20_78() {
        let data = data();
        let mut state = planning(&data, 1, Side::Cw);
        let e = state
            .apply(&data, Side::Cw, plan("cw", "25-pounder", 1, "cairo"))
            .unwrap_err();
        assert_eq!(e.case, "20.78");
    }

    #[test]
    fn neither_side_plans_from_the_other_s_chart_20_23() {
        let data = data();
        let mut state = planning(&data, 10, Side::Cw);
        let e = state
            .apply(&data, Side::Cw, plan("it", "infantry", 1, "cairo"))
            .unwrap_err();
        assert_eq!(e.case, "20.23");
    }

    #[test]
    fn axis_points_land_two_turns_on_train_and_wait_20_43() {
        let data = data();
        let mut state = planning(&data, 10, Side::Axis);
        state
            .apply(&data, Side::Axis, plan("it", "infantry", 5, "benghazi"))
            .unwrap();
        state.clock.game_turn = 12;
        state.clock.stage = 2;
        state.clock.phase = Phase::Arrival;
        let mut events = Vec::new();
        state.production_arrive(&data, &mut events);
        let hex = data.map.place("benghazi").unwrap().hex.clone();
        // Infantry train three stages, the first that of arrival: ready
        // as the fourth opens (20.43).
        assert_eq!(state.production.training[0].left, 3);
        assert!(state.repaired.is_empty());
        state.train_replacements(&mut events);
        state.train_replacements(&mut events);
        assert!(state.repaired.is_empty());
        state.train_replacements(&mut events);
        assert_eq!(state.repaired[&Side::Axis][&hex]["Italian infantry"], 5);
        assert!(state.production.training.is_empty());
    }

    #[test]
    fn the_commonwealth_rolls_trucks_and_infantry_each_turn_20_73() {
        let data = data();
        let mut state = planning(&data, 10, Side::Cw);
        state.clock.phase = Phase::Arrival;
        let mut events = Vec::new();
        state.production_arrive(&data, &mut events);
        let Some(Event::ProductionRolled { turn, trucks, .. }) = events.first() else {
            panic!("{events:?}");
        };
        assert_eq!(*turn, 14);
        assert!(trucks.medium >= 10);
        let due: u32 = state
            .production
            .trucks
            .iter()
            .map(|l| l.trucks.medium)
            .sum();
        assert_eq!(due, trucks.medium);
    }

    #[test]
    fn axis_points_take_convoy_space_20_64() {
        let data = data();
        let mut state = planning(&data, 10, Side::Axis);
        state
            .apply(&data, Side::Axis, plan("it", "infantry", 5, "benghazi"))
            .unwrap();
        assert_eq!(state.replacement_tons(&data, 12), 150);
    }

    #[test]
    fn class_points_rebuild_only_their_own_nation_s_kind_19_6() {
        let data = data();
        let state = planning(&data, 10, Side::Axis);
        let fits = |name: &str, of: fn(&Piece) -> bool| {
            state
                .pieces
                .values()
                .filter(|p| of(p))
                .any(|p| state.fits_class(&data, p, name) == Some(true))
        };
        assert!(fits("Italian infantry", |p| p.nation == Some(Nation::It)));
        assert!(!fits("Italian infantry", |p| p.nation != Some(Nation::It)));
        assert_eq!(class_points("M 13/40"), None);
    }

    #[test]
    fn points_move_in_the_truck_convoy_phase_within_their_cpa_20_42() {
        let data = data();
        let mut state = planning(&data, 10, Side::Axis);
        state.pieces.clear();
        let from = data.map.place("benghazi").unwrap().hex.clone();
        state.add_waiting(Side::Axis, &from, "Italian infantry", 5);
        let next = data
            .map
            .neighbours(&from)
            .into_iter()
            .find(|to| {
                let none = Default::default();
                state
                    .trace_step(&data, Mobility::Foot, &none, &from, to)
                    .is_some()
            })
            .expect("a way out of Benghazi");
        let order = |path: Vec<HexId>| Order::MoveReplacements {
            from: from.clone(),
            path,
            name: "Italian infantry".into(),
            points: 3,
        };
        assert_eq!(
            state
                .apply(&data, Side::Axis, order(vec![next.clone()]))
                .unwrap_err()
                .case,
            "20.46"
        );
        state.clock.phase = Phase::TruckConvoy;
        state.clock.half = Some(crate::clock::Half::A);
        let side = state.phasing().unwrap();
        assert_eq!(side, Side::Axis);
        // Ten CP of walking does not go back and forth for ever.
        let mut long = Vec::new();
        for _ in 0..12 {
            long.push(next.clone());
            long.push(from.clone());
        }
        long.push(next.clone());
        assert_eq!(
            state
                .apply(&data, Side::Axis, order(long))
                .unwrap_err()
                .case,
            "20.42"
        );
        state
            .apply(&data, Side::Axis, order(vec![next.clone()]))
            .unwrap();
        assert_eq!(state.repaired[&Side::Axis][&next]["Italian infantry"], 3);
        assert_eq!(state.repaired[&Side::Axis][&from]["Italian infantry"], 2);
    }

    #[test]
    fn unused_allotments_count_and_shrink_as_they_are_planned_64_74() {
        let data = data();
        let mut state = planning(&data, 10, Side::Axis);
        let before = state.unused_replacements(&data, Side::Axis);
        state
            .apply(&data, Side::Axis, plan("it", "infantry", 5, "benghazi"))
            .unwrap();
        assert_eq!(state.unused_replacements(&data, Side::Axis), before - 5);
    }
}

/// The last Game-Turn whose Italian points 64.53 halves.
const ITALIAN_CUT_TURN: u8 = 24;

/// How many of `item`'s `whole` points could have been planned for
/// Game-Turns up to `last`: the cap of each turn, month or fortnight,
/// within the ceiling of the dates it falls in.
fn plannable_through(data: &Data, item: &Item, whole: u32, last: u8) -> u32 {
    let mut all = 0;
    // The points so far under the current ceiling, and the ceiling.
    let (mut run, mut ceiling) = (0, whole);
    let mut window = None;
    for turn in 1..=last {
        let Some(period) = item
            .periods
            .iter()
            .rfind(|p| turn >= p.from_turn && p.to_turn.is_none_or(|t| turn <= t))
        else {
            continue;
        };
        // A period with a total of its own starts a new ceiling.
        if let Some(total) = period.total.filter(|_| turn == period.from_turn) {
            all += run.min(ceiling);
            (run, ceiling) = (0, total);
        }
        let now = match period.max_per {
            Some(Per::Month) => data
                .calendar
                .week(u32::from(turn))
                .map(|w| (w.year, w.month)),
            Some(Per::Fortnight) => Some((0, u32::from((turn - 1) / 2))),
            _ => Some((0, u32::from(turn))),
        };
        if now != window {
            window = now;
            run += period.max.unwrap_or(whole);
        }
    }
    (all + run.min(ceiling)).min(whole)
}

#[cfg(test)]
mod short_campaign_tests {
    use super::*;
    use crate::state::Modules;

    // 64.53: half of what the Italian chart allowed through Game-Turn 24
    // is lost, and the Axis keeps 60 CV points.
    #[test]
    fn the_short_campaign_cuts_the_italian_chart_64_53() {
        let data = Data::load("short-campaign-game").unwrap();
        let mut state = GameState::with_modules(&data, 7, Modules::ALL).unwrap();
        let of = |state: &GameState, name: &str| {
            let item = data
                .production
                .items
                .iter()
                .find(|i| i.nation == "it" && i.item == name)
                .expect("a chart row");
            state.replacement_lifetime(&data, item)
        };
        // Infantry: 100 to GT24, of 1,200.
        assert_eq!(of(&state, "infantry"), Some(1150));
        // Light AA: 15 to GT24, of 60: 8 lost.
        assert_eq!(of(&state, "light-aa"), Some(52));
        // 75/18: one a turn from GT9, but 6 in all: 3 lost of 11.
        assert_eq!(of(&state, "75-18-howitzer"), Some(8));
        assert_eq!(of(&state, "cv-l3-or-cv-33-35"), Some(60));
        // Nothing of it was plannable by GT24.
        assert_eq!(of(&state, "ca-m-13-40"), Some(49));
        assert!(state.unused_replacements(&data, Side::Axis) > 0);
        state.modules.land_rules_2 = false;
        assert_eq!(of(&state, "infantry"), Some(1200));
        assert_eq!(state.unused_replacements(&data, Side::Axis), 0);
    }
}
