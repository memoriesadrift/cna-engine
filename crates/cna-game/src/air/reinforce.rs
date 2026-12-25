//! Air reinforcements and withdrawals (34.8), in the Naval Convoy
//! Arrival Phase of a Game-Turn's first OpStage: the month's aircraft
//! (34.84, 34.86, 34.87), the Commonwealth's withdrawn squadrons (34.85),
//! the month's pilots (34.83, 34.88, 34.89) and ground crews (34.82).
//!
//! The engine chooses what the rules leave to the player, unless a
//! standing order says otherwise: the month's aircraft are dealt round its
//! Game-Turns in chart order; they join a squadron of their type with room
//! at the arrival facility or form one, arriving fuelled, armed and
//! refitted; a withdrawal takes the squadrons the owner has named, else
//! the weakest that meet the chart's terms.

use super::setup::is_flying_boat;
use super::setup::is_mediterranean_bomber;
use super::{AirEvent, AirState, Aircraft, Condition, Sgsu, Site, Squadron};
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::state::GameState;
use cna_data::air::{AircraftClass, AircraftType, ScheduleRow, Withdrawal};
use cna_data::oa::Nation;
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The Axis's receiving bases (34.81), the nearest the front first.
const AXIS_ARRIVAL: [&str; 7] = [
    "tripoli",
    "tripolitania",
    "gabes",
    "tunis",
    "sicily",
    "italy",
    "crete",
];

/// The places a Commonwealth ground crew or plane may arrive on the map
/// (34.81, 34.82).
const CW_PLACES: [&str; 4] = ["alexandria", "alexandria-west", "alexandria-east", "cairo"];

/// A squadron withdrawal still owed (34.85): the chart's terms, which
/// squadron of its row it is, and the planes still to go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwedWithdrawal {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    pub n: u32,
    pub planes: u32,
}

/// The planes a squadron withdrawal takes (34.85).
const SQUADRON: u32 = 12;

/// Marseille joins the Germans in Game-Turn 29 (34.83, pilot-arrival).
const MARSEILLE_TURN: u8 = 29;

impl GameState {
    /// Runs this Naval Convoy Arrival Phase: the ground crews called and
    /// any withdrawal still owed every time, and the arrivals of the
    /// Game-Turn once, in its first OpStage.
    pub(crate) fn air_reinforce(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        if self.air.is_none() || self.clock.phase != Phase::Arrival {
            return;
        }
        self.air_withdraw_owed(data, events);
        self.air_crews_arrive(data, events);
        if self.clock.stage != 1 || self.air_ref().reinforced_turn == Some(turn) {
            return;
        }
        self.air_mut().reinforced_turn = Some(turn);
        self.air_withdraw_due(data, events);
        self.air_arrive_planes(data, Side::Cw, &data.air.cw_schedule, events);
        self.air_arrive_planes(data, Side::Axis, &data.air.axis_schedule, events);
        self.air_arrive_pilots(data, events);
        self.air_keep_basing(data, events);
    }

    /// Whether `facility` is where `side`'s reinforcements may arrive
    /// (34.81): Cairo, Alexandria, an off-map base but Ethiopia, or Malta
    /// for the Commonwealth; the Tripoli and Tunisia boxes, Italy, Sicily
    /// and Crete for the Axis.
    fn air_receives(&self, data: &Data, side: Side, facility: &str) -> bool {
        let Some(f) = self.air_ref().facilities.get(facility) else {
            return false;
        };
        if f.side != side || f.level == 0 {
            return false;
        }
        match (side, &f.at) {
            (Side::Axis, Site::Away(_)) => AXIS_ARRIVAL.contains(&facility),
            (Side::Axis, Site::Hex(_)) => false,
            (Side::Cw, Site::Away(at)) => {
                at == "malta"
                    || data
                        .air
                        .off_map
                        .commonwealth_bases
                        .iter()
                        .any(|b| b.id == facility && b.id != "ethiopia")
            }
            (Side::Cw, Site::Hex(h)) => CW_PLACES
                .iter()
                .filter_map(|p| data.map.place(p))
                .any(|p| p.hexes.contains(h)),
        }
    }

    fn air_on_malta(&self, facility: &str) -> bool {
        self.air_ref().facilities[facility].at == Site::Away("malta".to_owned())
    }

    /// The squadrons with planes at `facility`.
    fn air_squadrons_at(&self, facility: &str) -> BTreeSet<&str> {
        self.air_ref()
            .aircraft
            .values()
            .filter(|a| a.facility == facility && a.condition == Condition::Active)
            .map(|a| a.squadron.as_str())
            .collect()
    }

    /// 34.81 B: a Commonwealth plane is sent to Malta or an off-map base
    /// only within its squadron capacity: into a squadron of its type
    /// there with room, or as a new one while the facility has room.
    fn air_has_room(&self, data: &Data, side: Side, t: &AircraftType, facility: &str) -> bool {
        let f = &self.air_ref().facilities[facility];
        side != Side::Cw
            || f.at.hex().is_some()
            || self.air_squadrons_at(facility).len() < f.level as usize
            || self.air_squadron_to_join(data, side, t, facility).is_some()
    }

    /// Where the next plane of type `t` lands: the owner's chosen base if
    /// it may, else the first with room; Malta only when chosen and while
    /// `malta` allows.
    fn air_landing(
        &self,
        data: &Data,
        side: Side,
        t: &AircraftType,
        malta: bool,
    ) -> Option<String> {
        let boat = is_flying_boat(&t.name);
        let air = self.air_ref();
        let fits = |id: &str| {
            air.facilities
                .get(id)
                .is_some_and(|f| f.kind.takes_flying_boats() == boat)
                && (malta || !self.air_on_malta(id))
                && self.air_has_room(data, side, t, id)
                // 43.1: the long-range bombers land across the sea.
                && (!is_mediterranean_bomber(&t.id) || matches!(id, "sicily" | "italy" | "crete"))
        };
        if let Some(chosen) = air.arrival_base.get(&side)
            && self.air_receives(data, side, chosen)
            && fits(chosen)
        {
            return Some(chosen.clone());
        }
        let mut legal: Vec<&String> = air
            .facilities
            .keys()
            .filter(|id| self.air_receives(data, side, id) && fits(id) && !self.air_on_malta(id))
            .collect();
        legal.sort_by_key(|id| {
            let f = &air.facilities[*id];
            let full = self.air_squadrons_at(id).len() >= f.level as usize;
            let rank = match (side, &f.at) {
                (Side::Cw, Site::Hex(_)) => 0,
                (Side::Cw, Site::Away(_)) => 1,
                (Side::Axis, _) => AXIS_ARRIVAL.iter().position(|a| a == id).unwrap_or(9),
            };
            (full, rank, (*id).clone())
        });
        legal.first().map(|id| (*id).clone()).or_else(|| {
            // A flying boat with no receiving water goes to any of its
            // side's.
            air.facilities
                .iter()
                .find(|(id, f)| {
                    boat && f.side == side
                        && f.level > 0
                        && f.kind.takes_flying_boats()
                        && self.air_has_room(data, side, t, id)
                })
                .map(|(id, _)| id.clone())
        })
    }

    fn air_next_number(keys: impl Iterator<Item = String>) -> u32 {
        keys.filter_map(|k| {
            k.rsplit(':')
                .next()?
                .trim_start_matches(['s', 'g'])
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0)
            + 1
    }

    fn air_side_name(side: Side) -> &'static str {
        match side {
            Side::Axis => "axis",
            Side::Cw => "cw",
        }
    }

    /// 34.82: whether another ground crew for a squadron of `nation` may
    /// be in play.
    fn air_sgsu_allowed(&self, side: Side, nation: Nation) -> bool {
        let air = self.air_ref();
        let turn = self.clock.game_turn;
        let of_nation =
            |squadron: &str| side == Side::Cw || air.squadrons[squadron].nation == nation;
        let planes = air
            .aircraft
            .values()
            .filter(|a| {
                a.condition == Condition::Active
                    && air.squadrons[&a.squadron].side == side
                    && of_nation(&a.squadron)
                    && air.facilities[&a.facility].at.hex().is_some()
            })
            .count() as u32;
        let limit = match side {
            Side::Cw => planes.div_ceil(12) + 2,
            Side::Axis => planes.div_ceil(10),
        };
        let crews = air
            .sgsus
            .values()
            .filter(|g| g.side == side && g.squadron.as_deref().is_some_and(of_nation))
            .count() as u32;
        // One lost to the enemy is not replaced for a Game-Turn.
        let lost = air
            .sgsus_lost
            .iter()
            .filter(|(s, at)| *s == side && turn <= at.saturating_add(1))
            .count() as u32;
        crews + lost < limit
    }

    /// Gives `squadron` a ground crew at `facility`, a spare one standing
    /// there or a new one, if it may have it.
    fn air_crew_squadron(&mut self, squadron: &str, facility: &str, events: &mut Vec<Event>) {
        let air = self.air_ref();
        let s = &air.squadrons[squadron];
        let (side, nation) = (s.side, s.nation);
        if air
            .sgsus
            .values()
            .any(|g| g.squadron.as_deref() == Some(squadron))
        {
            return;
        }
        let spare = air
            .sgsus
            .iter()
            .find(|(_, g)| g.side == side && g.squadron.is_none() && g.facility == facility)
            .map(|(id, _)| id.clone());
        let held = air
            .sgsus
            .values()
            .filter(|g| g.facility == facility)
            .count() as u32;
        let room = held < air.facilities[facility].level;
        match spare {
            Some(id) => {
                self.air_mut().sgsus.get_mut(&id).expect("found").squadron =
                    Some(squadron.to_owned());
            }
            None if room && self.air_sgsu_allowed(side, nation) => {
                self.air_new_sgsu(side, facility, Some(squadron.to_owned()), events);
            }
            None => {}
        }
    }

    fn air_new_sgsu(
        &mut self,
        side: Side,
        facility: &str,
        squadron: Option<String>,
        events: &mut Vec<Event>,
    ) {
        let n = Self::air_next_number(self.air_ref().sgsus.keys().cloned());
        let id = format!("air:{}:g{n}", Self::air_side_name(side));
        self.air_mut().sgsus.insert(
            id.clone(),
            Sgsu {
                side,
                facility: facility.to_owned(),
                squadron,
                refuelled: 0,
                armed: 0,
                refitted: 0,
                at: None,
                moved: false,
                fallback: None,
            },
        );
        events.push(Event::Air(AirEvent::SgsuArrived {
            side,
            sgsu: id,
            facility: facility.to_owned(),
        }));
    }

    /// `AirOrder::CallSgsu` (34.82): a ground crew for a receiving place
    /// on the map for the Commonwealth, a Tripoli or Tunisia box for the
    /// Axis. It arrives in the next Naval Convoy Arrival Phase.
    pub(super) fn air_call_sgsu(
        &mut self,
        data: &Data,
        side: Side,
        facility: &str,
    ) -> Result<Vec<Event>, Illegal> {
        // Refused now if it could not arrive with those already called.
        let mut trial = self.clone();
        for (s, f) in std::mem::take(&mut trial.air_mut().called) {
            let _ = trial.air_place_crew(data, s, &f);
        }
        trial.air_place_crew(data, side, facility)?;
        self.air_mut().called.push((side, facility.to_owned()));
        Ok(Vec::new())
    }

    /// The crews called arrive; one that no longer may is not sent.
    fn air_crews_arrive(&mut self, data: &Data, events: &mut Vec<Event>) {
        for (side, facility) in std::mem::take(&mut self.air_mut().called) {
            if let Ok(arrived) = self.air_place_crew(data, side, &facility) {
                events.extend(arrived);
            }
        }
    }

    fn air_place_crew(
        &mut self,
        data: &Data,
        side: Side,
        facility: &str,
    ) -> Result<Vec<Event>, Illegal> {
        let refuse = |why: &str| Err(Illegal::new("34.82", why.to_owned()));
        let receives = self.air_receives(data, side, facility)
            && match side {
                Side::Cw => self.air_ref().facilities[facility].at.hex().is_some(),
                Side::Axis => AXIS_ARRIVAL[..4].contains(&facility),
            };
        if !receives {
            return refuse("no ground crew arrives there");
        }
        let held = self
            .air_ref()
            .sgsus
            .values()
            .filter(|g| g.facility == facility)
            .count() as u32;
        if held >= self.air_ref().facilities[facility].level {
            return refuse("that facility holds no more ground crews");
        }
        // A squadron there without one takes it.
        let waiting = self
            .air_squadrons_at(facility)
            .into_iter()
            .find(|s| {
                !self
                    .air_ref()
                    .sgsus
                    .values()
                    .any(|g| g.squadron.as_deref() == Some(*s))
            })
            .map(str::to_owned);
        let nations: Vec<Nation> = match (&waiting, side) {
            (Some(s), _) => vec![self.air_ref().squadrons[s].nation],
            (None, Side::Cw) => vec![Nation::Cw],
            (None, Side::Axis) => vec![Nation::It, Nation::De],
        };
        if !nations.iter().any(|n| self.air_sgsu_allowed(side, *n)) {
            return refuse("as many ground crews are in play as your planes allow");
        }
        let mut events = Vec::new();
        self.air_new_sgsu(side, facility, waiting, &mut events);
        Ok(events)
    }

    /// `AirOrder::ArrivalBase` (34.81).
    pub(super) fn air_choose_arrival(
        &mut self,
        data: &Data,
        side: Side,
        facility: Option<&str>,
    ) -> Result<Vec<Event>, Illegal> {
        match facility {
            None => {
                self.air_mut().arrival_base.remove(&side);
            }
            Some(f) if self.air_receives(data, side, f) => {
                self.air_mut().arrival_base.insert(side, f.to_owned());
            }
            Some(f) => {
                return Err(Illegal::new(
                    "34.81",
                    format!("reinforcements do not arrive at {f}"),
                ));
            }
        }
        Ok(Vec::new())
    }

    /// `AirOrder::NominateWithdrawal` (34.85): the squadrons to go first.
    pub(super) fn air_nominate(
        &mut self,
        side: Side,
        squadrons: &BTreeSet<String>,
    ) -> Result<Vec<Event>, Illegal> {
        if side != Side::Cw {
            return Err(Illegal::new("34.85", "only the Commonwealth withdraws"));
        }
        let air = self.air_ref();
        if let Some(s) = squadrons
            .iter()
            .find(|s| air.squadrons.get(*s).is_none_or(|q| q.side != side))
        {
            return Err(Illegal::new("34.85", format!("{s} is not your squadron")));
        }
        self.air_mut().withdraw_named.clone_from(squadrons);
        Ok(Vec::new())
    }

    fn air_arrive_planes(
        &mut self,
        data: &Data,
        side: Side,
        schedule: &[ScheduleRow],
        events: &mut Vec<Event>,
    ) {
        let turn = self.clock.game_turn;
        let Some(row) = schedule
            .iter()
            .find(|r| (r.game_turns.from..=r.game_turns.to).contains(&turn))
        else {
            return;
        };
        let month: Vec<&AircraftType> = row
            .arrivals
            .iter()
            .flat_map(|a| {
                let t = &data.air.types[&a.aircraft_id];
                std::iter::repeat_n(t, a.count.unwrap_or(0) as usize)
            })
            .collect();
        let weeks = usize::from(row.game_turns.to - row.game_turns.from) + 1;
        let week = usize::from(turn - row.game_turns.from);
        // 34.81 A: a tenth of the month's planes at most go to Malta.
        let malta_cap = month.len() / 10;
        let mut landed: BTreeMap<(String, String), u32> = BTreeMap::new();
        for (i, t) in month.iter().enumerate() {
            if i % weeks != week {
                continue;
            }
            if is_mediterranean_bomber(&t.id) {
                self.air_open_box(data, "italy");
                self.air_open_box(data, "sicily");
            }
            let Some(facility) = self.air_landing(data, side, t, i < malta_cap) else {
                continue;
            };
            let squadron = self.air_join(data, side, t, &facility);
            let air = self.air_mut();
            let id = air.aircraft.keys().next_back().map_or(1, |n| n + 1);
            air.aircraft.insert(
                id,
                Aircraft {
                    type_id: t.id.clone(),
                    squadron: squadron.clone(),
                    facility: facility.clone(),
                    condition: Condition::Active,
                    refitted: true,
                    fuelled: true,
                    armed: true,
                    until: 0,
                    owes_repair: false,
                },
            );
            air.reinforced += 1;
            self.air_crew_squadron(&squadron, &facility, events);
            *landed.entry((squadron, facility)).or_default() += 1;
        }
        for ((squadron, facility), planes) in landed {
            events.push(Event::Air(AirEvent::Reinforced {
                side,
                squadron,
                facility,
                planes,
            }));
        }
    }

    /// The squadron a new plane of type `t` at `facility` goes to: one of
    /// that type alone, based there and short of its full complement
    /// (35.23), else a new one.
    fn air_squadron_to_join(
        &self,
        data: &Data,
        side: Side,
        t: &AircraftType,
        facility: &str,
    ) -> Option<String> {
        let turn = self.clock.game_turn;
        let air = self.air_ref();
        self.air_squadrons_at(facility)
            .into_iter()
            .find(|s| {
                let q = &air.squadrons[*s];
                let (_, full) = AirState::complement(q.nation, turn);
                let planes: Vec<&Aircraft> = air
                    .aircraft
                    .values()
                    .filter(|a| {
                        a.squadron == *s
                            && matches!(a.condition, Condition::Active | Condition::Down)
                    })
                    .collect();
                q.side == side
                    && (planes.len() as u32) < full
                    && planes.iter().all(|a| data.air.types[&a.type_id].id == t.id)
            })
            .map(str::to_owned)
    }

    fn air_join(&mut self, data: &Data, side: Side, t: &AircraftType, facility: &str) -> String {
        if let Some(found) = self.air_squadron_to_join(data, side, t, facility) {
            return found;
        }
        let air = self.air_ref();
        let prefix = format!("air:{}:", Self::air_side_name(side));
        let n = Self::air_next_number(
            air.squadrons
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .cloned(),
        );
        let id = format!("{prefix}s{n}");
        self.air_mut().squadrons.insert(
            id.clone(),
            Squadron {
                side,
                nation: t.nation,
                pilots: BTreeMap::new(),
                refit_tried: false,
                sorties: 0,
            },
        );
        id
    }

    /// 61.42: where a scenario leaves the Germans' pilots to a roll, one
    /// as for March 1941.
    pub(crate) fn air_opening_rolls(&mut self, data: &Data) {
        let rolled = data
            .air
            .sides
            .get("axis")
            .is_some_and(|b| b.german_pilots.is_none() && b.german_planes.is_empty());
        if self.air.is_none() || !rolled || !self.air_flies_fighters(data, Nation::De) {
            return;
        }
        let mut events = Vec::new();
        self.air_roll_pilots(data, Nation::De, "1941-03", &mut events);
        // Part of the set-up, not a reinforcement.
        self.air_mut().pilots_arrived = 0;
    }

    /// One roll on `nation`'s table, if it covers `month`.
    fn air_roll_pilots(
        &mut self,
        data: &Data,
        nation: Nation,
        month: &str,
        events: &mut Vec<Event>,
    ) {
        let Some(table) = data
            .air
            .pilot_arrival
            .iter()
            .find(|t| t.nation == nation && month >= t.from.as_str() && month <= t.to.as_str())
        else {
            return;
        };
        let dice = self.rng.d6() + self.rng.d6();
        let Some(row) = table.rows.iter().find(|r| r.dice == dice) else {
            return;
        };
        // The best first.
        for (rating, &n) in (1..=4u8).zip(&row.pilots).rev() {
            for _ in 0..n {
                self.air_assign_pilot(data, nation, rating, events);
            }
        }
    }

    /// 34.83: two dice a nation on its table, once a month; and Marseille.
    fn air_arrive_pilots(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        let week = data.calendar.week(u32::from(turn));
        if let Some(week) = week
            && data.calendar.starts_month(u32::from(turn))
        {
            let month = week.month_key();
            for table in &data.air.pilot_arrival {
                if self.air_flies_fighters(data, table.nation) {
                    self.air_roll_pilots(data, table.nation, &month, events);
                }
            }
        }
        if turn >= MARSEILLE_TURN
            && !self.air_ref().marseille
            && data.scenario.start.game_turn <= MARSEILLE_TURN
            && self.air_flies_fighters(data, Nation::De)
        {
            self.air_mut().marseille = true;
            self.air_assign_pilot(data, Nation::De, 6, events);
        }
    }

    /// Each squadron of `nation` flying fighters, with its planes and its
    /// named pilots.
    fn air_fighter_squadrons(&self, data: &Data, nation: Nation) -> Vec<(String, u32, u32)> {
        let air = self.air_ref();
        let mut planes: BTreeMap<&str, u32> = BTreeMap::new();
        for a in air.aircraft.values() {
            if a.condition == Condition::Active
                && air.squadrons[&a.squadron].nation == nation
                && data.air.types[&a.type_id].class == AircraftClass::Fighter
            {
                *planes.entry(&a.squadron).or_default() += 1;
            }
        }
        planes
            .into_iter()
            .map(|(s, n)| (s.to_owned(), n, air.pilots_of(s)))
            .collect()
    }

    fn air_flies_fighters(&self, data: &Data, nation: Nation) -> bool {
        !self.air_fighter_squadrons(data, nation).is_empty()
    }

    /// To the fighter squadron of `nation` with the most planes lacking a
    /// named pilot (40.12); the owner may move them on (40.13).
    fn air_assign_pilot(
        &mut self,
        data: &Data,
        nation: Nation,
        rating: u8,
        events: &mut Vec<Event>,
    ) {
        let Some((squadron, ..)) = self
            .air_fighter_squadrons(data, nation)
            .into_iter()
            .max_by_key(|(s, planes, named)| {
                (
                    i64::from(*planes) - i64::from(*named),
                    std::cmp::Reverse(s.clone()),
                )
            })
        else {
            return;
        };
        let air = self.air_mut();
        let s = air.squadrons.get_mut(&squadron).expect("listed");
        let side = s.side;
        *s.pilots.entry(rating).or_default() += 1;
        air.pilots_arrived += 1;
        events.push(Event::Air(AirEvent::PilotArrived {
            side,
            squadron,
            rating,
        }));
    }

    /// 34.85: the squadrons the chart takes at the start of this month.
    fn air_withdraw_due(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        let Some(row) = data
            .air
            .cw_schedule
            .iter()
            .find(|r| r.game_turns.from == turn)
        else {
            return;
        };
        for w in &row.withdrawals {
            for n in 0..w.squadrons {
                self.air_withdraw_or_owe(data, w, n, SQUADRON, events);
            }
        }
    }

    /// Takes what was owed from earlier arrival phases, oldest first.
    fn air_withdraw_owed(&mut self, data: &Data, events: &mut Vec<Event>) {
        for owed in std::mem::take(&mut self.air_mut().owed) {
            let w = Withdrawal {
                squadrons: 1,
                role: owed.role,
                mark: owed.mark,
            };
            self.air_withdraw_or_owe(data, &w, owed.n, owed.planes, events);
        }
    }

    fn air_withdraw_or_owe(
        &mut self,
        data: &Data,
        w: &Withdrawal,
        n: u32,
        want: u32,
        events: &mut Vec<Event>,
    ) {
        let planes = want.saturating_sub(self.air_withdraw_one(data, w, n, want, events));
        if planes > 0 {
            self.air_mut().owed.push(OwedWithdrawal {
                role: w.role.clone(),
                mark: w.mark.clone(),
                n,
                planes,
            });
        }
    }

    /// The Commonwealth planes that may be withdrawn as `w`'s `n`th
    /// squadron, by squadron: on Malta or map section E or its off-map
    /// bases, able to fly the role.
    fn air_withdrawable(&self, data: &Data, w: &Withdrawal, n: u32) -> BTreeMap<String, Vec<u32>> {
        let air = self.air_ref();
        let bases = &data.air.off_map.commonwealth_bases;
        let mark = w.mark.as_deref().unwrap_or("");
        let mut out: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for (id, a) in &air.aircraft {
            if a.condition != Condition::Active || air.squadrons[&a.squadron].side != Side::Cw {
                continue;
            }
            let there = match &air.facilities[&a.facility].at {
                Site::Hex(h) => h.sheet() == 'E',
                Site::Away(at) => at == "malta" || bases.iter().any(|b| b.id == *at),
            };
            let t = &data.air.types[&a.type_id];
            let role = match w.role.as_str() {
                "cap" => t.can.cap,
                "bombing" => t.can.bomb,
                _ => t.can.recon,
            };
            let marked = match mark {
                "**" => t.bomb >= 9,
                "‡" if n == 0 => t.bomb >= 9,
                "*" if n == 0 => t.name.contains("Beaufighter"),
                _ => true,
            };
            if there && role && marked {
                out.entry(a.squadron.clone()).or_default().push(*id);
            }
        }
        out
    }

    /// Withdraws up to `want` planes as `w`'s `n`th squadron, returning
    /// how many went.
    fn air_withdraw_one(
        &mut self,
        data: &Data,
        w: &Withdrawal,
        n: u32,
        want: u32,
        events: &mut Vec<Event>,
    ) -> u32 {
        let want = want as usize;
        let mut can = self.air_withdrawable(data, w, n);
        // Where nothing meets the footnote, the role alone.
        if can.values().map(Vec::len).sum::<usize>() < want && w.mark.is_some() {
            let plain = Withdrawal {
                mark: None,
                ..w.clone()
            };
            can = self.air_withdrawable(data, &plain, n);
        }
        let air = self.air_ref();
        let worth = |planes: &[u32]| -> u32 {
            planes
                .iter()
                .map(|id| {
                    let t = &data.air.types[&air.aircraft[id].type_id];
                    t.tac_air + t.bomb
                })
                .sum()
        };
        let mut order: Vec<(&String, &Vec<u32>)> = can.iter().collect();
        order.sort_by_key(|(id, planes)| {
            (
                !air.withdraw_named.contains(*id),
                planes.len() < 12,
                // The weakest whole squadron; short of one, the largest
                // first.
                if planes.len() < 12 {
                    u32::MAX - planes.len() as u32
                } else {
                    worth(planes)
                },
                (*id).clone(),
            )
        });
        let mut taken: Vec<u32> = Vec::new();
        for (_, planes) in order {
            // A squadron goes whole; a short one is made up from others,
            // as is what was left owing.
            let more = if taken.is_empty() && want == SQUADRON as usize {
                planes.len()
            } else {
                want - taken.len()
            };
            taken.extend(planes.iter().take(more));
            if taken.len() >= want {
                break;
            }
        }
        if taken.is_empty() {
            return 0;
        }
        let mut by_squadron: BTreeMap<String, u32> = BTreeMap::new();
        let air = self.air_mut();
        for id in &taken {
            let a = air.aircraft.get_mut(id).expect("listed");
            a.condition = Condition::Withdrawn;
            *by_squadron.entry(a.squadron.clone()).or_default() += 1;
        }
        for (squadron, planes) in by_squadron {
            // Its pilots go once no plane of it is left.
            let left = self.air_ref().aircraft.values().any(|a| {
                a.squadron == squadron && matches!(a.condition, Condition::Active | Condition::Down)
            });
            let mut pilots = 0;
            if !left {
                let air = self.air_mut();
                let s = air.squadrons.get_mut(&squadron).expect("listed");
                pilots = std::mem::take(&mut s.pilots).values().sum::<u32>();
                let before = air.recovering.len();
                air.recovering.retain(|r| r.squadron != squadron);
                pilots += (before - air.recovering.len()) as u32;
                air.pilots_withdrawn += pilots;
                air.withdraw_named.remove(&squadron);
                self.air_release_crews(&squadron);
            }
            events.push(Event::Air(AirEvent::Withdrawn {
                side: Side::Cw,
                squadron,
                planes,
                pilots,
            }));
        }
        taken.len() as u32
    }

    /// A departed squadron's ground crew stays, unless there are now more
    /// than 34.82 allows (34.85).
    fn air_release_crews(&mut self, squadron: &str) {
        let Some(id) = self
            .air_ref()
            .sgsus
            .iter()
            .find(|(_, g)| g.squadron.as_deref() == Some(squadron))
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        let keep = {
            let mut without = self.clone();
            without.air_mut().sgsus.remove(&id);
            without.air_sgsu_allowed(Side::Cw, Nation::Cw)
        };
        let air = self.air_mut();
        if keep {
            air.sgsus.get_mut(&id).expect("found").squadron = None;
        } else {
            air.sgsus.remove(&id);
        }
    }
}
