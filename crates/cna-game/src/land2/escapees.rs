//! 28.24: escapees back with their own side are out of play for a month,
//! then come back as infantry Replacement Points to be trained.

use super::port_hexes;
use crate::data::Data;
use crate::event::Event;
use crate::production::Trainee;
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::production::ReplacementClass;
use cna_data::scenario::Side;

/// Game-Turns in a month (28.24).
const MONTH: u8 = 4;

impl GameState {
    /// As each OpStage opens: notes the escapees newly back with their
    /// own side, and sends those back a month to train at their base. The
    /// Commonwealth's is Alexandria; the Axis's the first of its ports,
    /// and they wait while it holds none.
    pub(crate) fn return_escapees(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.land_rules_2 || !self.modules.production {
            return;
        }
        let now = self.clock.game_turn;
        for (side, total) in self.escaped.clone() {
            let queued = self.land2.escapees_noted.entry(side).or_default();
            let new = total.saturating_sub(*queued);
            if new > 0 {
                *queued = total;
                self.land2
                    .returning
                    .push((side, new, now.saturating_add(MONTH)));
            }
        }
        let due: Vec<(Side, u32, u8)> = self.land2.returning.clone();
        self.land2.returning.clear();
        for (side, points, turn) in due {
            match self.escapee_base(data, side).filter(|_| turn <= now) {
                Some(hex) => self.train_escapees(data, side, hex, points, events),
                None => self.land2.returning.push((side, points, turn)),
            }
        }
    }

    fn escapee_base(&self, data: &Data, side: Side) -> Option<HexId> {
        let ports: &[&str] = match side {
            Side::Cw => &["alexandria"],
            Side::Axis => &["benghazi", "tobruk", "derna", "bardia"],
        };
        ports
            .iter()
            .filter_map(|p| port_hexes(data, p).first().cloned())
            .find(|h| {
                self.holder(h) != Some(side.other()) && self.control.get(h) != Some(&side.other())
            })
    }

    fn train_escapees(
        &mut self,
        data: &Data,
        side: Side,
        hex: HexId,
        points: u32,
        events: &mut Vec<Event>,
    ) {
        let name = match side {
            Side::Cw => "Commonwealth infantry",
            Side::Axis => "Italian infantry",
        }
        .to_owned();
        let left = data.production.training_stages(ReplacementClass::Infantry);
        events.push(Event::ReplacementsArrived {
            side,
            hex: hex.clone(),
            name: name.clone(),
            points,
            training: left,
        });
        if left == 0 {
            self.add_waiting(side, &hex, &name, points);
        } else {
            self.production.training.push(Trainee {
                side,
                hex,
                name,
                points,
                left,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Modules;

    #[test]
    fn escapees_come_back_as_infantry_replacements_after_a_month_28_24() {
        let data = Data::load("grazianis-offensive").unwrap();
        let mut s = GameState::with_modules(&data, 7, Modules::ALL).unwrap();
        crate::state::test_support::auto_place(&data, &mut s);
        s.clock.game_turn = 2;
        s.escaped.insert(Side::Cw, 6);
        let mut events = Vec::new();
        s.return_escapees(&data, &mut events);
        assert!(s.production.training.is_empty(), "a month first");
        s.clock.game_turn = 5;
        s.return_escapees(&data, &mut events);
        assert!(s.production.training.is_empty());
        s.clock.game_turn = 6;
        s.return_escapees(&data, &mut events);
        let back: u32 = s.production.training.iter().map(|t| t.points).sum();
        assert_eq!(back, 6);
        // Once only.
        s.return_escapees(&data, &mut events);
        assert_eq!(s.production.training.len(), 1);
    }
}
