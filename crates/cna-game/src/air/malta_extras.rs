//! Replacement anti-aircraft points sent to Malta (44.18) and planes moved
//! between its fields (44.15).

use super::{AirStep, Condition, Site};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::state::{GameState, Pending};
use cna_data::scenario::Side;

/// The most anti-aircraft points Malta takes (44.18).
const MALTA_MAX: u32 = 48;

impl GameState {
    fn air_malta_allowed(&self, player: Side, case: &'static str) -> Result<(), Illegal> {
        if !self.modules.air_rules_2 || player != Side::Cw {
            return Err(Illegal::new(case, "not open to you in this game"));
        }
        Ok(())
    }

    /// The year and month of the Game-Turn.
    fn air_month(&self, data: &Data) -> Option<(u16, u8)> {
        data.calendar
            .week(u32::from(self.clock.game_turn))
            .map(|w| (w.year as u16, w.month as u8))
    }

    /// The anti-aircraft replacement points waiting that could go to Malta
    /// now, by item; empty when none may (44.18).
    pub fn air_malta_gun_options(&self, data: &Data, player: Side) -> Vec<(String, u32)> {
        if self.air_malta_allowed(player, "44.18").is_err()
            || self.air_ref().malta_diverted == self.air_month(data)
        {
            return Vec::new();
        }
        ["light-aa", "heavy-aa"]
            .into_iter()
            .filter_map(|item| {
                let name = &data.production.item("cw", item)?.weapon;
                let waiting: u32 = self
                    .repaired
                    .get(&Side::Cw)
                    .into_iter()
                    .flat_map(|m| m.values())
                    .filter_map(|m| m.get(name))
                    .sum();
                let gain = if item == "heavy-aa" { 4 } else { 1 };
                (waiting > 0 && self.air_ref().malta_aa + gain <= MALTA_MAX)
                    .then(|| (item.to_owned(), waiting))
            })
            .collect()
    }

    pub(super) fn air_malta_guns(
        &mut self,
        data: &Data,
        player: Side,
        item: &str,
    ) -> Result<Vec<Event>, Illegal> {
        self.air_malta_allowed(player, "44.18")?;
        if !self
            .air_malta_gun_options(data, player)
            .iter()
            .any(|(i, _)| i == item)
        {
            return Err(Illegal::new(
                "44.18",
                "one waiting anti-aircraft point a month, and no more than 48 on the island",
            ));
        }
        let name = data
            .production
            .item("cw", item)
            .expect("listed")
            .weapon
            .clone();
        let month = self.air_month(data);
        if let Some(hexes) = self.repaired.get_mut(&Side::Cw)
            && let Some(points) = hexes
                .values_mut()
                .find_map(|m| m.get_mut(&name).filter(|n| **n > 0))
        {
            *points -= 1;
        }
        if let Some(hexes) = self.repaired.get_mut(&Side::Cw) {
            for m in hexes.values_mut() {
                m.retain(|_, n| *n > 0);
            }
            hexes.retain(|_, m| !m.is_empty());
        }
        let air = self.air_mut();
        air.malta_aa += if item == "heavy-aa" { 4 } else { 1 };
        air.malta_diverted = month;
        Ok(Vec::new())
    }

    pub(super) fn air_malta_move(
        &mut self,
        player: Side,
        squadron: &str,
        from: &str,
        to: &str,
        count: u32,
    ) -> Result<Vec<Event>, Illegal> {
        self.air_malta_allowed(player, "44.15")?;
        if !matches!(
            &self.pending,
            Some(Pending::Air {
                step: AirStep::Missions,
                ..
            })
        ) || self.air_ref().committed.contains_key(&player)
        {
            return Err(Illegal::new(
                "44.15",
                "before the stage's missions are flown",
            ));
        }
        let malta = |id: &str| {
            self.air_ref()
                .facilities
                .get(id)
                .is_some_and(|f| f.side == player && f.at == Site::Away("malta".into()))
        };
        if from == to || !malta(from) || !malta(to) {
            return Err(Illegal::new("44.15", "from one field on Malta to another"));
        }
        let moved: Vec<u32> = self
            .air_ref()
            .aircraft
            .iter()
            .filter(|(_, a)| {
                a.squadron == squadron && a.facility == from && a.condition == Condition::Active
            })
            .map(|(id, _)| *id)
            .take(count as usize)
            .collect();
        if count == 0 || (moved.len() as u32) < count {
            return Err(Illegal::new("44.15", "there are not so many planes there"));
        }
        for id in moved {
            self.air_mut()
                .aircraft
                .get_mut(&id)
                .expect("listed")
                .facility = to.to_owned();
        }
        Ok(Vec::new())
    }
}
