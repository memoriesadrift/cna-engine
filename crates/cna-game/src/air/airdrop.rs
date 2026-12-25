//! Airdrops (42.4): the units whose sheet says they may be dropped, and
//! Ammunition and Stores.

use super::{AirEvent, Mission, mission::Flight};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use crate::zoc::Zoc;
use cna_data::cp::Cp;
use cna_data::map::{HexId, HexsideFeature, Settlement, Terrain};
use cna_data::scenario::Side;
use std::collections::BTreeSet;

/// The CP an airdropped unit counts as having spent (42.47, E-043).
const DROP_CP: u32 = 5;
/// Operations Stages between one unit's drops: a month (42.48).
const DROP_EVERY: u32 = 12;

impl GameState {
    /// 42.41: the sheet's notes say which units may be dropped.
    pub fn air_airborne(&self, data: &Data, piece: &Piece) -> bool {
        if !self.modules.air_rules_2 {
            return false;
        }
        // 27.83: the SAS may be dropped too.
        if self.modules.land_rules_2 && piece.id.as_str() == crate::land2::SAS {
            return true;
        }
        matches!(piece.kind, PieceKind::Combat | PieceKind::Hq)
            && piece.id.unit().is_some_and(|u| {
                data.oa.unit(&u).is_some()
                    && data
                        .oa
                        .formation_of(&u)
                        .notes
                        .iter()
                        .any(|n| n.contains("airdrop"))
            })
    }

    /// 42.44: a major city, road or railroad hex, village, air facility
    /// or oasis.
    fn air_landmark(&self, data: &Data, hex: &HexId) -> bool {
        let settled = data.map.hex(hex).is_some_and(|h| {
            matches!(
                h.settlement,
                Some(Settlement::MajorCity | Settlement::Village | Settlement::Oasis)
            )
        });
        settled
            || self
                .air_ref()
                .facilities
                .values()
                .any(|f| f.at.hex() == Some(hex))
            || data.map.neighbours(hex).iter().any(|n| {
                data.map
                    .hexside(hex, n)
                    .is_some_and(|s| s.has(HexsideFeature::Road) || s.has(HexsideFeature::Railroad))
            })
    }

    /// Whether something may be dropped into `hex`: a unit, or `supply`,
    /// which may also go to friends in an enemy ZOC (42.43, 42.46).
    pub(super) fn air_drop_zone(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        supply: bool,
    ) -> Result<(), Illegal> {
        let no = |case, why: &str| Err(Illegal::new(case, why.to_owned()));
        if !self.modules.air_rules_2 || supply && !self.air_joint() {
            return no("42.41", "nothing of that kind is airdropped in this game");
        }
        let Some(h) = data.map.hex(hex) else {
            return no("42.43", "not a hex of the map");
        };
        let held_by = |s: Side| {
            self.pieces
                .values()
                // A hidden counter is not given away by a refusal (3.61).
                .any(|p| {
                    p.side == s && !p.hidden && p.kind == PieceKind::Combat && p.hex() == Some(hex)
                })
        };
        let headquarters = self.pieces.values().any(|p| {
            p.side != side && p.kind == PieceKind::Hq && !p.hidden && p.hex() == Some(hex)
        });
        if held_by(side.other()) || headquarters {
            return no("42.43", "the enemy holds that hex");
        }
        if supply && held_by(side) {
            return Ok(());
        }
        if !matches!(
            h.terrain,
            Terrain::Clear | Terrain::Gravel | Terrain::Desert
        ) {
            return no("42.43", "drops are into clear, gravel or desert only");
        }
        if self.zoc_at(data, hex, side) != Zoc::Clear {
            return no("42.43", "that hex is in an enemy zone of control");
        }
        let mut near: BTreeSet<HexId> = [hex.clone()].into();
        for _ in 0..2 {
            let ring: Vec<HexId> = near.iter().flat_map(|h| data.map.neighbours(h)).collect();
            near.extend(ring);
        }
        if !near.iter().any(|n| self.air_landmark(data, n)) {
            return no("42.43", "no land feature to know it by within two hexes");
        }
        Ok(())
    }

    /// The unit's own checks for a drop from `from` onto `hex`.
    pub(super) fn air_check_drop(
        &self,
        data: &Data,
        side: Side,
        unit: &PieceId,
        from: Option<&HexId>,
        hex: &HexId,
    ) -> Result<(), Illegal> {
        self.air_cargo(data, side, unit, from)?;
        if !self.air_airborne(data, &self.pieces[unit]) {
            return Err(Illegal::new(
                "42.41",
                format!("{unit} is not trained to drop"),
            ));
        }
        let now = self.air_now_stage();
        if self
            .air_ref()
            .dropped
            .get(unit)
            .is_some_and(|at| now < at + DROP_EVERY)
        {
            return Err(Illegal::new(
                "42.48",
                format!("{unit} has dropped this month"),
            ));
        }
        // 42.43: within the stacking limits.
        let mut after = self.clone();
        after.pieces.get_mut(unit).expect("checked").location = Location::Hex(hex.clone());
        if after.over_ceiling_at(data, hex).is_some() {
            return Err(Illegal::new("42.43", "it would overstack that hex"));
        }
        Ok(())
    }

    /// The units whose transports got through come down, all of them in
    /// the hex aimed at (42.45).
    pub(super) fn air_drop(&mut self, data: &Data, flights: &[Flight], events: &mut Vec<Event>) {
        let mut done: BTreeSet<PieceId> = BTreeSet::new();
        for f in flights {
            let Mission::Airdrop { hex, unit } = &f.mission else {
                continue;
            };
            if f.planes.is_empty() || !done.insert(unit.clone()) {
                continue;
            }
            // Another drop of this stage may have filled the hex.
            if let Some(from) = self.pieces[unit].hex().cloned()
                && self
                    .air_check_drop(data, f.side, unit, Some(&from), hex)
                    .is_err()
            {
                continue;
            }
            let now = self.air_now_stage();
            let p = self.pieces.get_mut(unit).expect("checked");
            p.location = Location::Hex(hex.clone());
            p.cp_spent += Cp::whole(DROP_CP);
            self.air_mut().dropped.insert(unit.clone(), now);
            self.note_sas_drop(unit);
            events.push(Event::Air(AirEvent::Carried {
                side: f.side,
                unit: unit.clone(),
                to: hex.clone(),
            }));
        }
    }

    /// 42.47: a unit dropped this stage never voluntarily exceeds its
    /// CPA; `cost` is what the move would add.
    pub(crate) fn air_dropped_limit(&self, pieces: &[PieceId], cost: Cp) -> Result<(), Illegal> {
        let Some(air) = &self.air else {
            return Ok(());
        };
        let now = self.air_now_stage();
        for id in pieces {
            if air.dropped.get(id) != Some(&now) {
                continue;
            }
            let p = &self.pieces[id];
            if p.cp_spent + cost > Cp::whole(self.cpa(p).unwrap_or(0)) {
                return Err(Illegal::new(
                    "42.47",
                    format!("{id} was dropped this stage: it may not exceed its CPA"),
                ));
            }
        }
        Ok(())
    }
}
