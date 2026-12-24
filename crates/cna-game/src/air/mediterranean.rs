//! The Axis in the Mediterranean (43.0): where the German long-range
//! bombers may stand, what they need there, and what Crete cannot do.

use super::setup::{CRETE_FROM, basing_ok, is_mediterranean_bomber};
use super::{AirEvent, Condition, Facility, Site};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::state::GameState;
use cna_data::scenario::Side;
use std::collections::{BTreeMap, BTreeSet};

/// The scenario with air rules of its own (63.43).
pub(super) const LAST_CHANCE: &str = "the-last-chance";

/// The boxes across the sea (43.11).
const ACROSS: [&str; 3] = ["italy", "sicily", "crete"];

impl GameState {
    /// The German long-range bombers in all, across the sea, and on
    /// Crete, once the planes in `moves` have flown to their new fields.
    pub(super) fn air_basing(&self, moves: &BTreeMap<u32, &str>) -> (u32, u32, u32) {
        let (mut all, mut med, mut crete) = (0, 0, 0);
        for (id, a) in &self.air_ref().aircraft {
            if a.condition != Condition::Active || !is_mediterranean_bomber(&a.type_id) {
                continue;
            }
            let at = moves.get(id).copied().unwrap_or(&a.facility);
            all += 1;
            med += u32::from(ACROSS.contains(&at));
            crete += u32::from(at == "crete");
        }
        (all, med, crete)
    }

    /// 43.1: refuses a move that leaves too few across the sea, unless it
    /// takes none from there (losses may leave the proportion short).
    pub(super) fn air_check_basing(&self, moves: &BTreeMap<u32, &str>) -> Result<(), Illegal> {
        self.air_check_italy(moves)?;
        let turn = self.clock.game_turn;
        let (all, med, crete) = self.air_basing(moves);
        let (_, was_med, was_crete) = self.air_basing(&BTreeMap::new());
        if basing_ok(turn, all, med, crete)
            || (med >= was_med && (turn < CRETE_FROM || crete >= was_crete))
        {
            return Ok(());
        }
        Err(Illegal::new(
            "43.1",
            "three quarters of the German long-range bombers stay in Italy, Sicily or Crete, \
             and from Game-Turn 35 half on Crete",
        ))
    }

    /// 63.43: in The Last Chance at most a tenth of the Axis air force
    /// stands in Italy and Sicily.
    fn air_check_italy(&self, moves: &BTreeMap<u32, &str>) -> Result<(), Illegal> {
        if self.scenario != LAST_CHANCE {
            return Ok(());
        }
        let air = self.air_ref();
        let (mut all, mut there, mut was) = (0, 0, 0);
        for (id, a) in &air.aircraft {
            if a.condition != Condition::Active || air.squadrons[&a.squadron].side != Side::Axis {
                continue;
            }
            let italy = |f: &str| f == "italy" || f == "sicily";
            all += 1;
            there += u32::from(italy(moves.get(id).copied().unwrap_or(&a.facility)));
            was += u32::from(italy(&a.facility));
        }
        if there * 10 <= all || there <= was {
            return Ok(());
        }
        Err(Illegal::new(
            "63.43",
            "at most a tenth of the Axis air force in Italy and Sicily",
        ))
    }

    /// 43.21: German bombers across the sea have all they need in the box.
    pub(super) fn air_needs_no_sgsu(&self, squadron: &str, facility: &str) -> bool {
        ACROSS.contains(&facility)
            && self
                .air_ref()
                .aircraft
                .values()
                .any(|a| a.squadron == squadron && is_mediterranean_bomber(&a.type_id))
    }

    /// 43.23: four OpStages a month Crete's bombers are away over Suez.
    /// The engine takes the first OpStage of each month's first four
    /// Game-Turns.
    pub(super) fn air_crete_rests(&self, data: &Data) -> bool {
        let turn = self.clock.game_turn;
        self.clock.stage == 1
            && data
                .air
                .axis_schedule
                .iter()
                .any(|r| r.game_turns.from <= turn && turn < r.game_turns.from + 4)
    }

    /// Opens an Axis box a scenario did not start with, once it is wanted.
    pub(super) fn air_open_box(&mut self, data: &Data, id: &str) {
        if self.air_ref().facilities.contains_key(id) {
            return;
        }
        let Some(row) = data.air.fixed.iter().find(|f| f.id == id) else {
            return;
        };
        let opened = Facility {
            side: Side::Axis,
            name: row.name.clone(),
            kind: row.kind,
            at: Site::Away(id.to_owned()),
            level: row.max_capacity.unwrap_or(99),
            busy: BTreeSet::new(),
        };
        self.air_mut().facilities.insert(id.to_owned(), opened);
    }

    /// 43.13 from Game-Turn 35: Crete opens to the Germans, and bombers
    /// move there until half stand on it.
    pub(super) fn air_keep_basing(&mut self, data: &Data, events: &mut Vec<Event>) {
        let turn = self.clock.game_turn;
        let germans = self
            .air_ref()
            .aircraft
            .values()
            .any(|a| is_mediterranean_bomber(&a.type_id));
        if turn < CRETE_FROM || !germans {
            return;
        }
        self.air_open_box(data, "crete");
        loop {
            let (all, _, crete) = self.air_basing(&BTreeMap::new());
            if crete * 2 >= all {
                return;
            }
            let Some((squadron, from)) = self
                .air_ref()
                .aircraft
                .values()
                .filter(|a| a.condition == Condition::Active && a.facility != "crete")
                .find(|a| is_mediterranean_bomber(&a.type_id))
                .map(|a| (a.squadron.clone(), a.facility.clone()))
            else {
                return;
            };
            let air = self.air_mut();
            for a in air.aircraft.values_mut() {
                if a.squadron == squadron && a.facility == from {
                    a.facility = "crete".to_owned();
                }
            }
            events.push(Event::Air(AirEvent::Based {
                side: Side::Axis,
                squadron,
                facility: "crete".to_owned(),
            }));
        }
    }
}
