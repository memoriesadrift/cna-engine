//! Smaller rules that sit beside their subsystems: anti-aircraft units
//! stacking free at air facilities (9.16b) and Malta's fields counted in
//! planes (44.14).

use std::collections::BTreeSet;

use cna_data::air::FacilityType;

use crate::air::Site;
use crate::data::Data;
use crate::piece::{Piece, PieceId};
use crate::state::GameState;
use cna_data::map::HexId;

/// What a level of a Maltese field handles (44.14).
const PLANES_PER_LEVEL: u32 = 18;

impl GameState {
    /// Of the pieces that count toward stacking in `hex`, those an air
    /// facility there lets stack free: one anti-air unit with a landing
    /// strip, three with an airfield, the largest first (9.16b).
    pub(crate) fn free_at_facilities(
        &self,
        data: &Data,
        hex: &HexId,
        in_hex: &[&Piece],
    ) -> BTreeSet<PieceId> {
        let Some(air) = self.air.as_deref() else {
            return BTreeSet::new();
        };
        let room: usize = air
            .facilities
            .values()
            .filter(|f| f.at.hex() == Some(hex) && f.level > 0)
            .map(|f| match f.kind {
                FacilityType::Airfield => 3,
                FacilityType::LandingStrip => 1,
                _ => 0,
            })
            .sum();
        if room == 0 {
            return BTreeSet::new();
        }
        let points = |p: &Piece| cna_rules::stacking::points(&data.stacking, p.equivalent);
        let mut guns: Vec<&&Piece> = in_hex
            .iter()
            .filter(|p| p.attached_to.is_none() && is_anti_air(data, p))
            .collect();
        guns.sort_by_key(|p| std::cmp::Reverse((points(p), p.id.clone())));
        guns.into_iter().take(room).map(|p| p.id.clone()).collect()
    }

    /// Whether `squadron` may use `facility`'s capacity now (37.24).
    pub(crate) fn facility_room(&self, facility: &str, squadron: &str) -> bool {
        self.air_ref().facilities.get(facility).is_some_and(|f| {
            let mut with: BTreeSet<&str> = f.busy.iter().map(String::as_str).collect();
            let already = !with.insert(squadron);
            f.level > 0 && (already || !self.facility_over(facility, &with))
        })
    }

    /// Whether `squadrons` are more than `facility` can handle in a stage:
    /// a squadron a level (37.24), or on Malta, which has no SGSUs,
    /// eighteen planes a level (44.14).
    pub(crate) fn facility_over(&self, facility: &str, squadrons: &BTreeSet<&str>) -> bool {
        let air = self.air_ref();
        let Some(f) = air.facilities.get(facility) else {
            return true;
        };
        if self.modules.air_extras && f.at == Site::Away("malta".into()) {
            let planes = air
                .aircraft
                .values()
                .filter(|a| a.facility == facility && squadrons.contains(a.squadron.as_str()))
                .count();
            return planes as u32 > PLANES_PER_LEVEL * f.level;
        }
        squadrons.len() as u32 > f.level
    }
}

pub(crate) fn is_anti_air(data: &Data, piece: &Piece) -> bool {
    piece
        .nation
        .zip(piece.id_code.as_deref())
        .and_then(|(n, code)| data.chars.row(n, code))
        .is_some_and(|r| r.unit_type.contains("Anti-air"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::air::tests::{data, game};
    use crate::piece::Location;
    use cna_data::scenario::Side;

    #[test]
    fn one_anti_air_unit_stacks_free_at_a_strip_and_three_at_an_airfield_9_16b() {
        let data = data();
        let mut state = game(3);
        state.pending = None;
        let aa: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| {
                p.nation
                    .zip(p.id_code.as_deref())
                    .and_then(|(n, c)| data.chars.row(n, c))
                    .is_some_and(|r| r.unit_type.contains("Anti-air"))
                    && cna_rules::stacking::points(&data.stacking, p.equivalent) > 0
                    && p.attached_to.is_none()
            })
            .map(|p| p.id.clone())
            .take(4)
            .collect();
        assert_eq!(aa.len(), 4, "the scenario has four such units");
        let (hex, id) = state
            .air_ref()
            .facilities
            .iter()
            .find_map(|(id, f)| match &f.at {
                Site::Hex(h)
                    if f.level > 0
                        && data
                            .map
                            .hex(h)
                            .is_some_and(|x| x.terrain != cna_data::map::Terrain::MajorCity) =>
                {
                    Some((h.clone(), id.clone()))
                }
                _ => None,
            })
            .unwrap();
        state.pieces.retain(|k, _| aa.contains(k));
        for p in state.pieces.values_mut() {
            p.location = Location::Hex(hex.clone());
            p.garrison_of = None;
            p.parent = None;
            p.attached_to = None;
        }
        let each: Vec<u32> = aa
            .iter()
            .map(|id| cna_rules::stacking::points(&data.stacking, state.pieces[id].equivalent))
            .collect();
        let all: u32 = each.iter().sum();
        let mut most = each.clone();
        most.sort_unstable_by(|a, b| b.cmp(a));
        let set = |state: &mut GameState, kind| {
            state.air_mut().facilities.get_mut(&id).unwrap().kind = kind;
        };
        set(&mut state, FacilityType::LandingStrip);
        assert_eq!(state.stacked(data, &hex), all - most[0]);
        set(&mut state, FacilityType::Airfield);
        assert_eq!(state.stacked(data, &hex), most[3]);
    }

    #[test]
    fn a_level_of_a_maltese_field_takes_eighteen_planes_44_14() {
        let mut state = game(7);
        let squadrons: Vec<String> = {
            let air = state.air_ref();
            let mut s: Vec<String> = air
                .aircraft
                .values()
                .filter(|a| air.squadrons[&a.squadron].side == Side::Cw)
                .map(|a| a.squadron.clone())
                .collect();
            s.sort();
            s.dedup();
            s
        };
        for a in state.air_mut().aircraft.values_mut() {
            if squadrons[..2].contains(&a.squadron) {
                a.facility = "luqa".into();
            }
        }
        state.air_mut().facilities.get_mut("luqa").unwrap().level = 1;
        // Six planes each at Luqa.
        let mut kept = std::collections::BTreeMap::new();
        state.air_mut().aircraft.retain(|_, a| {
            if a.facility != "luqa" {
                return true;
            }
            let n = kept.entry(a.squadron.clone()).or_insert(0);
            *n += 1;
            *n <= 6
        });
        let two: BTreeSet<&str> = squadrons.iter().take(2).map(String::as_str).collect();
        assert!(
            !state.facility_over("luqa", &two),
            "twelve planes, one level"
        );
    }
}
