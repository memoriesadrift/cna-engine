//! A desert raider's other raids (27.91): on water pipeline, air
//! facilities and truck convoys, beside the dump and Rommel raids of
//! `raiders`. Behind the `works_in_play` module.

use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};

/// The Desert Raider Raids Table's cost of a raid, in CP.
const RAID_CP: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RaidKind {
    Pipeline,
    Airfield,
    Convoy,
}

impl GameState {
    /// `Order::Raid`: the raider `id`, in or next to `hex`, raids what is
    /// there.
    pub(crate) fn raid(
        &mut self,
        data: &Data,
        player: Side,
        id: &PieceId,
        hex: &HexId,
        target: RaidKind,
    ) -> Result<Vec<Event>, Illegal> {
        let no = |case, why: String| Err(Illegal::new(case, why));
        if !self.modules.works_in_play {
            return no("27.91", "these raids are not in this game".into());
        }
        let Some(p) = self
            .pieces
            .get(id)
            .filter(|p| p.side == player && p.kind == PieceKind::Raider)
        else {
            return no("27.51", format!("{id}: only a desert raider raids"));
        };
        if self.clock.phase != Phase::MovementCombat
            || self.clock.segment != Some(Segment::Movement)
            || self.phasing() != Some(player)
        {
            return no(
                "27.51",
                "a raid is made in the raider's movement segment".into(),
            );
        }
        let Some(at) = p.hex().cloned() else {
            return no("27.51", format!("{id} is not on the map"));
        };
        if at != *hex && !data.map.adjacent(&at, hex) {
            return no("27.51", format!("{id} at {at} is not in or next to {hex}"));
        }
        if self.raided.contains(&(id.clone(), hex.clone())) {
            return no("27.91", format!("{id} has raided at {hex} this stage"));
        }
        let enemy = player.other();
        let guarded = self
            .pieces
            .values()
            .any(|q| q.side == enemy && self.is_combatant(q) && q.hex() == Some(hex));
        // Fields have their own raid, with its own immunities (27.53).
        if target == RaidKind::Airfield {
            return self.raid_field(data, player, id, hex);
        }
        self.raider_cap(std::slice::from_ref(id), Cp::whole(RAID_CP))?;
        let mut convoy = None;
        match target {
            RaidKind::Pipeline => {
                if !self.modules.logistics_game
                    || self.railway(data).contains(hex)
                    || !self.on_pipeline(data, enemy, hex)
                {
                    return no("52.25", format!("no enemy water pipeline in {hex}"));
                }
                if guarded {
                    return no("27.52", format!("combat units guard {hex}"));
                }
            }
            RaidKind::Airfield => unreachable!("sent to raid_field"),
            RaidKind::Convoy => {
                convoy = self
                    .pieces
                    .values()
                    .find(|q| {
                        q.side == enemy
                            && q.kind == PieceKind::Convoy
                            && q.hex() == Some(hex)
                            && self.truck_points(&q.id).total() > 0
                    })
                    .map(|q| q.id.clone());
                if convoy.is_none() {
                    return no("27.91", format!("no enemy truck convoy in {hex}"));
                }
                if guarded {
                    return no("27.57", format!("the convoy in {hex} is escorted"));
                }
            }
        }
        let mut events = Vec::new();
        self.charge(id, Cp::whole(RAID_CP), false, &mut events);
        self.raided.insert((id.clone(), hex.clone()));
        self.pieces.get_mut(id).expect("checked").hidden = false;
        let roll = self.rng.d6();
        let hit = roll <= if target == RaidKind::Pipeline { 4 } else { 2 };
        if let Some(convoy) = convoy {
            if hit {
                self.raid_trucks(data, &convoy);
            }
        } else if hit {
            self.logistics.pipeline_destroyed.insert(hex.clone());
        }
        events.push(Event::TargetRaided {
            side: player,
            piece: id.clone(),
            hex: hex.clone(),
            target,
            roll,
            hit,
        });
        Ok(events)
    }

    /// A raid on a field's capacity, by the Air Game's one path (27.53).
    fn raid_field(
        &mut self,
        data: &Data,
        player: Side,
        id: &PieceId,
        hex: &HexId,
    ) -> Result<Vec<Event>, Illegal> {
        let field = self.air.as_ref().and_then(|a| {
            a.facilities
                .iter()
                .filter(|(_, f)| f.side != player && f.level > 0 && f.at.hex() == Some(hex))
                // An airfield, if the hex has one.
                .max_by_key(|(_, f)| f.kind == cna_data::air::FacilityType::Airfield)
                .map(|(k, _)| k.clone())
        });
        let Some(field) = field else {
            return Err(Illegal::new(
                "36.15",
                format!("no enemy air facility in {hex}"),
            ));
        };
        let mut events = Vec::new();
        self.air_raid(data, player, id, &field, false, &mut events)?;
        self.raided.insert((id.clone(), hex.clone()));
        Ok(events)
    }

    /// Whether `enemy` has anything of this kind in `hex`.
    fn may_hold(&self, data: &Data, enemy: Side, hex: &HexId, kind: RaidKind) -> bool {
        match kind {
            RaidKind::Pipeline => self.modules.logistics_game && self.on_pipeline(data, enemy, hex),
            RaidKind::Airfield => self.air.as_ref().is_some_and(|a| {
                a.facilities
                    .values()
                    .any(|f| f.side == enemy && f.at.hex() == Some(hex))
            }),
            RaidKind::Convoy => self
                .pieces
                .values()
                .any(|q| q.side == enemy && q.kind == PieceKind::Convoy && q.hex() == Some(hex)),
        }
    }

    /// The targets the raiders of `side` may raid now.
    pub fn raid_options(&self, data: &Data, side: Side) -> Vec<(PieceId, HexId, RaidKind)> {
        if !self.modules.works_in_play
            || self.pending.is_some()
            || self.clock.segment != Some(Segment::Movement)
            || self.phasing() != Some(side)
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        for p in self
            .pieces
            .values()
            .filter(|p| p.side == side && p.kind == PieceKind::Raider)
        {
            let Some(at) = p.hex() else { continue };
            for hex in data.map.neighbours(at).into_iter().chain([at.clone()]) {
                for kind in [RaidKind::Pipeline, RaidKind::Airfield, RaidKind::Convoy] {
                    // Trying costs a copy of the game: only where there is
                    // something to raid.
                    if self.may_hold(data, side.other(), &hex, kind)
                        && self.clone().raid(data, side, &p.id, &hex, kind).is_ok()
                    {
                        out.push((p.id.clone(), hex.clone(), kind));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raiders::tests::{graziani, raider};
    use crate::state::Modules;
    use crate::state::test_support::auto_place;

    /// An Axis convoy with trucks and a Commonwealth raider beside it, in
    /// the Commonwealth's movement segment.
    fn set_up(data: &Data) -> (GameState, PieceId, PieceId, HexId) {
        let mut state = GameState::with_modules(data, 5, Modules::LOGISTICS).unwrap();
        auto_place(data, &mut state);
        state.pending = None;
        state.clock.phase = Phase::MovementCombat;
        state.clock.segment = Some(Segment::Movement);
        state.initiative = Some(Side::Cw);
        state.player_a = Some(Side::Cw);
        state.clock.half = Some(crate::clock::Half::A);
        let lot = state
            .logistics
            .lots
            .iter()
            .find(|(id, l)| l.trucks.total() > 1 && state.pieces[*id].side == Side::Axis)
            .map(|(id, _)| id.clone())
            .expect("an Axis unit with trucks");
        let hex = HexId::parse("A4827").unwrap();
        state
            .pieces
            .retain(|id, p| *id == lot || p.side == Side::Cw);
        let convoy = state.pieces.get_mut(&lot).unwrap();
        convoy.kind = PieceKind::Convoy;
        convoy.location = crate::piece::Location::Hex(hex.clone());
        let r = raider(&mut state, &hex);
        (state, r, lot, hex)
    }

    #[test]
    fn a_raid_on_a_convoy_takes_a_truck_point_on_a_one_or_two_27_91() {
        let data = graziani();
        let (state, r, convoy, hex) = set_up(&data);
        let before = state.truck_points(&convoy).total();
        let (mut hits, mut misses) = (0, 0);
        for seed in 0..40 {
            let mut s = state.clone();
            s.rng = crate::rng::GameRng::new(seed);
            let events = s.raid(&data, Side::Cw, &r, &hex, RaidKind::Convoy).unwrap();
            let Some(Event::TargetRaided { roll, hit, .. }) = events.last() else {
                panic!("{events:?}");
            };
            assert_eq!(*hit, *roll <= 2);
            let lost = before - s.truck_points(&convoy).total();
            assert_eq!(lost, u32::from(*hit));
            if *hit {
                hits += 1
            } else {
                misses += 1
            }
            let again = s.raid(&data, Side::Cw, &r, &hex, RaidKind::Convoy);
            assert_eq!(again.unwrap_err().case, "27.91");
        }
        assert!(hits > 0 && misses > 0);
    }

    #[test]
    fn a_raid_needs_its_target_and_a_raider_27_91() {
        let data = graziani();
        let (mut state, r, _, hex) = set_up(&data);
        let mut raid = |who: &PieceId, kind| {
            state
                .raid(&data, Side::Cw, who, &hex, kind)
                .unwrap_err()
                .case
        };
        assert_eq!(raid(&r, RaidKind::Pipeline), "52.25");
        assert_eq!(raid(&r, RaidKind::Airfield), "36.15");
        assert_eq!(
            raid(&PieceId::from("nobody".to_string()), RaidKind::Convoy),
            "27.51"
        );
    }
}
