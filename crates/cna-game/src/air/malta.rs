//! Axis raids on Malta and the island's repair (43.0, 44.0): flown in the
//! strategic air war, once a Game-Turn, at an availability level whose two
//! dice say how much of the Mediterranean force, and how many aircraft
//! from outside the game, may go.

use super::mission::Flight;
use super::{AirEvent, BombTarget, Condition, Mission, Site, StrafeTarget};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::state::GameState;
use cna_data::air::AircraftClass;
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The boxes whose aircraft the raid table counts (44.25).
const BOXES: [&str; 2] = ["italy", "sicily"];

/// This Game-Turn's raid: the level picked, and what its roll gave.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Raid {
    pub level: u8,
    /// Percentage of each type in Italy and Sicily that may fly.
    pub in_play: u32,
    /// Percentage of it joining from outside the game.
    pub outside: u32,
    /// Raid planes brought down, shared out afterwards (44.28).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolving: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lost: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The loss a raid's in-play aircraft bear (44.28): their share of the
/// raid applied to its whole loss, rounded up.
pub(super) fn in_play_share(lost: u32, in_play: u32, raid: u32) -> u32 {
    if raid == 0 {
        return 0;
    }
    (lost * in_play).div_ceil(raid).min(in_play)
}

/// The air facility `mission` bombs or strafes, if it does.
fn attacked_facility(mission: &Mission) -> Option<&str> {
    match mission {
        Mission::Bomb {
            target: BombTarget::Facility { facility },
        }
        | Mission::Strafe {
            target: StrafeTarget::Aircraft { facility },
        } => Some(facility),
        _ => None,
    }
}

fn is_malta(at: &Site) -> bool {
    matches!(at, Site::Away(a) if a == "malta")
}

impl GameState {
    /// Whether `mission` is flown against or over Malta.
    pub(super) fn air_over_malta(&self, mission: &Mission) -> bool {
        match mission {
            Mission::MaltaCap => true,
            // 44.24: bombing and strafing alike.
            _ => attacked_facility(mission).is_some_and(|id| {
                self.air_ref()
                    .facilities
                    .get(id)
                    .is_some_and(|f| is_malta(&f.at))
            }),
        }
    }

    /// Whether `flight` is part of an Axis raid being fought, whose losses
    /// wait to be shared (44.28).
    pub(super) fn air_raid_loss(&mut self, flight: &Flight) -> bool {
        let raiding = flight.side == Side::Axis && self.air_over_malta(&flight.mission);
        match self.air_mut().raid.as_mut() {
            Some(r) if raiding && r.resolving => {
                r.lost += 1;
                true
            }
            _ => false,
        }
    }

    /// Whether the scenario lets the Axis use `level` again (44.29), as
    /// its row of the Commitment Chart (44.41) says. The chart prints no
    /// row for the Desert Fox campaign: it reads the Campaign Game's, as
    /// R-104 has it judged by the Campaign Game's victory rules.
    pub(super) fn air_check_level(&self, data: &Data, level: u8) -> Result<(), Illegal> {
        let refuse = |why: String| Err(Illegal::new("44.24", why));
        let Some(i) = usize::from(level).checked_sub(1).filter(|i| *i < 4) else {
            return refuse(format!("there is no availability level {level}"));
        };
        let row = match data.scenario.id.as_str() {
            "scenario:desert-fox-campaign" => "scenario:campaign-game",
            own => own,
        };
        match data.air.malta.commitment(row, i) {
            cna_data::air::Allowed::Unlimited => Ok(()),
            cna_data::air::Allowed::Times(n) if u32::from(self.air_ref().levels_used[i]) < n => {
                Ok(())
            }
            _ => refuse(format!(
                "level {level} may not be used (again) in this scenario"
            )),
        }
    }

    /// The raid's two dice on the Axis Malta Availability Table (44.25),
    /// once planning is done. A level picked is used, flown or not.
    pub(super) fn air_roll_raid(&mut self, data: &Data, events: &mut Vec<Event>) {
        let Some(level) = self.air_ref().raid.as_ref().map(|r| r.level) else {
            return;
        };
        let dice = self.rng.d6() + self.rng.d6();
        let i = usize::from(level - 1);
        let (in_play, outside) = data.air.malta.availability(dice, i);
        let air = self.air_mut();
        air.levels_used[i] = air.levels_used[i].saturating_add(1);
        air.raid = Some(Raid {
            level,
            in_play,
            outside,
            ..Default::default()
        });
        events.push(Event::Air(AirEvent::MaltaLevel {
            side: Side::Axis,
            level,
            dice,
            in_play,
            outside,
        }));
    }

    /// For each Axis type in Italy and Sicily: how many of those may fly,
    /// and how many join them from outside the game (44.25).
    pub(crate) fn air_raid_allowance(&self) -> BTreeMap<String, (u32, u32)> {
        let air = self.air_ref();
        let Some(raid) = &air.raid else {
            return BTreeMap::new();
        };
        let mut count: BTreeMap<String, u32> = BTreeMap::new();
        for a in air.aircraft.values() {
            if a.condition == Condition::Active
                && air.squadrons[&a.squadron].side == Side::Axis
                && matches!(&air.facilities[&a.facility].at, Site::Away(x) if BOXES.contains(&x.as_str()))
            {
                *count.entry(a.type_id.clone()).or_default() += 1;
            }
        }
        count
            .into_iter()
            .map(|(t, n)| (t, (n * raid.in_play / 100, n * raid.outside / 100)))
            .collect()
    }

    /// The Axis raid's limits (44.25, 44.26): of each type no more from
    /// Italy and Sicily than the roll's share, and from Africa no more
    /// than the tables gave.
    pub(super) fn air_check_raid(&self, data: &Data, flights: &[Flight]) -> Result<(), Illegal> {
        let allowance = self.air_raid_allowance();
        let air = self.air_ref();
        let (mut boxes, mut africa): (BTreeMap<&str, u32>, BTreeMap<&str, u32>) =
            Default::default();
        for f in flights.iter().filter(|f| self.air_over_malta(&f.mission)) {
            if air.raid.is_none() {
                return Err(Illegal::new(
                    "44.24",
                    "no availability level was picked for a raid this Game-Turn",
                ));
            }
            let from = &air.facilities[&f.from].at;
            for id in &f.planes {
                let t = air.aircraft[id].type_id.as_str();
                match from {
                    Site::Away(a) if BOXES.contains(&a.as_str()) => {
                        *boxes.entry(t).or_default() += 1;
                    }
                    Site::Hex(_) => *africa.entry(t).or_default() += 1,
                    Site::Away(a) => {
                        return Err(Illegal::new("43.0", format!("no raid on Malta from {a}")));
                    }
                }
            }
        }
        let name = |t: &str| data.air.types[t].name.clone();
        for (t, n) in boxes {
            let may = allowance.get(t).map_or(0, |a| a.0);
            if n > may {
                return Err(Illegal::new(
                    "44.25",
                    format!("{may} {} may fly from Italy and Sicily", name(t)),
                ));
            }
        }
        for (t, n) in africa {
            let may = allowance.get(t).map_or(0, |a| a.0 + a.1);
            if n > may {
                return Err(Illegal::new(
                    "44.26",
                    format!("{may} {} may be added from Africa", name(t)),
                ));
            }
        }
        Ok(())
    }

    /// The raid on Malta (44.27): the outside aircraft join their type's
    /// first sortie, then air combat, the island's flak, the bombing, and
    /// the losses shared.
    pub(super) fn air_raid_malta(
        &mut self,
        data: &Data,
        flights: &mut [Flight],
        events: &mut Vec<Event>,
    ) {
        let who: Vec<usize> = (0..flights.len())
            .filter(|i| self.air_over_malta(&flights[*i].mission))
            .collect();
        let raiders: Vec<usize> = who
            .iter()
            .copied()
            .filter(|i| flights[*i].side == Side::Axis)
            .collect();
        if raiders.is_empty() {
            return;
        }
        // Who of the Axis's flew, and in which seats.
        let real: Vec<Flight> = raiders.iter().map(|i| flights[*i].clone()).collect();
        let mut extra = self.air_raid_allowance();
        let mut phantoms = BTreeSet::new();
        for &i in &raiders {
            let type_id = self.air_ref().aircraft[&flights[i].planes[0]]
                .type_id
                .clone();
            let Some((_, outside)) = extra.remove(&type_id) else {
                continue;
            };
            let copy = self.air_ref().aircraft[&flights[i].planes[0]].clone();
            let air = self.air_mut();
            for _ in 0..outside {
                let id = air.aircraft.keys().next_back().map_or(0, |n| n + 1);
                air.aircraft.insert(id, copy.clone());
                flights[i].planes.push(id);
                phantoms.insert(id);
            }
        }
        let in_play: u32 = real.iter().map(|f| f.planes.len() as u32).sum();
        let total = in_play + phantoms.len() as u32;
        let targets: BTreeSet<String> = raiders
            .iter()
            .filter_map(|i| attacked_facility(&flights[*i].mission).map(str::to_owned))
            .collect();
        events.push(Event::Air(AirEvent::MaltaRaided {
            side: Side::Axis,
            facilities: targets.iter().cloned().collect(),
        }));
        if let Some(r) = self.air_mut().raid.as_mut() {
            r.resolving = true;
        }
        self.air_fight(data, flights, &who, None, events);
        // 44.18: the island's points, shared among the fields raided.
        let guns = self.air_ref().malta_aa;
        for (n, facility) in targets.iter().enumerate() {
            let points =
                guns / targets.len() as u32 + u32::from((n as u32) < guns % targets.len() as u32);
            let planes: Vec<(usize, u32)> = raiders
                .iter()
                .filter(|i| attacked_facility(&flights[**i].mission) == Some(facility.as_str()))
                .flat_map(|i| flights[*i].planes.iter().map(|p| (*i, *p)))
                .collect();
            let bombers = planes
                .iter()
                .filter(|(_, p)| self.air_type(data, *p).class == AircraftClass::Bomber)
                .count();
            if planes.is_empty() {
                continue;
            }
            let Some((destroyed, aborted)) = self.air_flak_volley(data, points, bombers, false)
            else {
                continue;
            };
            events.push(Event::Air(AirEvent::MaltaFlak {
                side: Side::Cw,
                facility: facility.clone(),
                destroyed,
                aborted,
            }));
            self.air_flak_losses(data, flights, planes, destroyed, aborted, events);
        }
        let bombing: Vec<Flight> = raiders
            .iter()
            .map(|i| flights[*i].clone())
            .filter(|f| !f.planes.is_empty() && attacked_facility(&f.mission).is_some())
            .collect();
        let airborne: BTreeSet<u32> = flights.iter().flat_map(|f| f.planes.clone()).collect();
        self.air_attacks(data, &bombing, &airborne, events);
        let lost = self.air_ref().raid.as_ref().map_or(0, |r| r.lost);
        if let Some(r) = self.air_mut().raid.as_mut() {
            r.resolving = false;
            r.lost = 0;
        }
        for id in &phantoms {
            self.air_mut().aircraft.remove(id);
        }
        for &i in &raiders {
            flights[i].planes.retain(|p| !phantoms.contains(p));
        }
        // The in-play aircraft bear their share, each drawn by die.
        let mut owed = in_play_share(lost, in_play, total);
        let mut left: Vec<(usize, u32)> = real
            .iter()
            .enumerate()
            .flat_map(|(n, f)| f.planes.iter().map(move |p| (n, *p)))
            .collect();
        let mut real = real;
        while owed > 0 && !left.is_empty() {
            let roll = (0..3).fold(0usize, |n, _| n * 6 + usize::from(self.rng.d6() - 1));
            let (n, plane) = left.remove(roll % left.len());
            self.air_shot_down(data, &mut real[n], plane, "the raid on Malta", events);
            if let Some(f) = raiders.get(n) {
                flights[*f].planes.retain(|p| *p != plane);
            }
            owed -= 1;
        }
    }

    /// Malta's fields repair and grow to their standard level, a die each
    /// once a Game-Turn on the construction table (44.13), at no cost.
    pub(super) fn air_build_malta(&mut self, data: &Data, events: &mut Vec<Event>) {
        let short: Vec<(String, u32)> = data
            .air
            .fixed
            .iter()
            .filter(|f| f.area == "malta")
            .filter_map(|f| {
                let now = self.air_ref().facilities.get(&f.id)?.level;
                let max = f.max_capacity?;
                (now < max).then(|| (f.id.clone(), max))
            })
            .collect();
        for (id, max) in short {
            let die = self.rng.d6();
            let built = data.air.malta.built(die);
            if built == 0 {
                continue;
            }
            let f = self.air_mut().facilities.get_mut(&id).expect("listed");
            f.level = (f.level + built).min(max);
            events.push(Event::Air(AirEvent::MaltaBuilt {
                side: Side::Cw,
                facility: id,
                level: f.level,
            }));
        }
    }
}
