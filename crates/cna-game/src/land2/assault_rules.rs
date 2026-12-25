//! Close assault: parenthesised ratings taking losses (15.17), and the
//! engineers' column against a fortification (23.24).

use crate::combat::losses::Share;
use crate::combat::strength::Kind;
use crate::data::Data;
use crate::event::Event;
use crate::piece::{Piece, PieceId, PieceKind};
use crate::state::GameState;

/// TOE points of Scorpions a battalion needs (23.15).
const SCORPION_POINTS: u32 = 6;
use cna_data::characteristics::Equivalent;
use cna_data::map::{HexId, Terrain};
use cna_data::scenario::Side;

impl GameState {
    /// 15.17: where the loser so wishes and its parenthesised units stand
    /// with combat units (`paren_ok` false), they take up to a quarter of
    /// the `lost` raw points. Returns the raw and TOE points they absorbed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn guns_take_losses(
        &mut self,
        data: &Data,
        side: Side,
        shares: &mut [Share],
        kind: Kind,
        paren_ok: bool,
        lost: u32,
        events: &mut Vec<Event>,
    ) -> (u32, u32) {
        let (mut absorbed, mut removed) = (0, 0);
        if paren_ok || !self.land2.guns_absorb.contains(&side) {
            return (absorbed, removed);
        }
        let mut left = lost / 4;
        loop {
            // One point at a time, none worth more than what is left of
            // the quarter.
            let cap = left;
            let (raw, toe) = self.absorb(
                data,
                shares,
                |p| {
                    let rate = p.per_point(kind, true);
                    if p.per_point(kind, false) == 0 && rate <= cap {
                        rate
                    } else {
                        0
                    }
                },
                1,
                events,
            );
            if toe == 0 {
                return (absorbed, removed);
            }
            left = left.saturating_sub(raw);
            absorbed += raw;
            removed += toe;
        }
    }

    /// 23.24: one column for the attacker against a fortified hex, not a
    /// major city, when an unpinned engineer battalion or engineer HQ is
    /// attached to the assaulting units: here, standing in a hex they
    /// attack from, and among them or attached to (or holding) one of
    /// them.
    pub(crate) fn engineer_column(
        &self,
        data: &Data,
        target: &HexId,
        attackers: &[(PieceId, HexId)],
    ) -> i32 {
        let city = data
            .map
            .hex(target)
            .is_some_and(|h| h.terrain == Terrain::MajorCity);
        if !self.modules.land_rules_2 || city || self.fortification_level(data, target) == 0 {
            return 0;
        }
        let with_them = |e: &Piece| {
            attackers.iter().any(|(a, from)| {
                let Some(a) = self.pieces.get(a) else {
                    return false;
                };
                e.hex() == Some(from)
                    && (a.id == e.id
                        || e.attached_to.is_some() && e.attached_to == a.attached_to
                        || e.attached_to.is_some() && e.attached_to == a.id.unit()
                        || a.attached_to.is_some() && a.attached_to == e.id.unit())
            })
        };
        let there = self.pieces.values().any(|e| {
            !self.combat.pinned.contains(&e.id)
                && self.engineer_capable(data, e)
                && (e.kind == PieceKind::Hq || e.equivalent == Some(Equivalent::Battalion))
                && with_them(e)
        });
        i32::from(there)
    }

    /// Whether `piece` is a tank unit with the six Scorpion points that
    /// make it an engineer against minefields (23.15).
    pub(crate) fn scorpions(&self, piece: &Piece) -> bool {
        self.modules.land_rules_2
            && piece
                .weapons
                .iter()
                .filter(|w| w.weapon == "Scorpion")
                .map(|w| w.points)
                .sum::<u32>()
                .min(piece.toe)
                >= SCORPION_POINTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::piece::Location;
    use crate::state::Modules;
    use crate::state::test_support::auto_place;

    fn data() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    fn setup(data: &Data) -> GameState {
        let mut s = GameState::with_modules(data, 7, Modules::ALL).unwrap();
        auto_place(data, &mut s);
        s
    }

    /// An infantry piece and, made from it, a battery of light anti-air
    /// guns, whose close-assault ratings are parenthesised.
    fn pair(data: &Data, s: &mut GameState) -> (PieceId, PieceId) {
        let foot = s
            .pieces
            .values()
            .find(|p| {
                p.kind == PieceKind::Combat
                    && p.side == Side::Cw
                    && p.toe >= 4
                    && s.parts(data, p).iter().all(|x| x.plain(Kind::Defence))
            })
            .expect("a foot unit")
            .clone();
        let mut gun = foot.clone();
        gun.id = PieceId::from("unit:cw:aa-test".to_owned());
        gun.toe = 8;
        gun.weapons = vec![cna_data::oa::ToeEntry {
            weapon: "Light AA".to_owned(),
            points: 8,
        }];
        let id = gun.id.clone();
        s.pieces.insert(id.clone(), gun);
        (foot.id, id)
    }

    #[test]
    fn guns_take_at_most_a_quarter_of_the_losses_when_their_owner_wishes_15_17() {
        let data = data();
        let mut s = setup(&data);
        let (foot, gun) = pair(&data, &mut s);
        let shares = |s: &GameState| {
            [&foot, &gun]
                .map(|id| Share {
                    piece: id.clone(),
                    points: s.pieces[id].toe,
                })
                .to_vec()
        };
        let before = (s.pieces[&foot].toe, s.pieces[&gun].toe);
        let mut events = Vec::new();
        let mut sh = shares(&s);
        let none = s.guns_take_losses(
            &data,
            Side::Cw,
            &mut sh,
            Kind::Defence,
            false,
            16,
            &mut events,
        );
        assert_eq!(none, (0, 0), "not unless the owner wishes");
        s.land2.guns_absorb.insert(Side::Cw);
        let mut sh = shares(&s);
        let (absorbed, toe) = s.guns_take_losses(
            &data,
            Side::Cw,
            &mut sh,
            Kind::Defence,
            false,
            16,
            &mut events,
        );
        assert!(toe > 0 && absorbed <= 4, "{absorbed} raw, {toe} TOE");
        assert_eq!(s.pieces[&foot].toe, before.0);
        assert_eq!(s.pieces[&gun].toe, before.1 - toe);
    }

    #[test]
    fn an_engineer_with_the_assault_gains_a_column_against_a_fort_23_24() {
        let data = data();
        let mut s = setup(&data);
        let engineer = s
            .pieces
            .values()
            .find(|p| p.kind == PieceKind::Hq && s.engineer_capable(&data, p) && p.hex().is_some())
            .expect("an engineer HQ")
            .clone();
        let from = engineer.hex().unwrap().clone();
        let target = data.map.neighbours(&from)[0].clone();
        let attackers = vec![(engineer.id.clone(), from.clone())];
        assert_eq!(s.engineer_column(&data, &target, &attackers), 0, "no fort");
        s.fortifications.insert(target.clone(), 1);
        assert_eq!(s.engineer_column(&data, &target, &attackers), 1);
        s.combat.pinned.insert(engineer.id.clone());
        assert_eq!(s.engineer_column(&data, &target, &attackers), 0, "pinned");
        s.combat.pinned.clear();
        s.pieces.get_mut(&engineer.id).unwrap().location = Location::Eliminated;
        assert_eq!(s.engineer_column(&data, &target, &attackers), 0);
    }

    #[test]
    fn six_scorpion_points_make_a_tank_battalion_clear_mines_23_15() {
        let data = data();
        let mut s = setup(&data);
        let id = pair(&data, &mut s).0;
        let p = s.pieces.get_mut(&id).unwrap();
        p.weapons = vec![cna_data::oa::ToeEntry {
            weapon: "Scorpion".to_owned(),
            points: 6,
        }];
        p.toe = 6;
        assert!(s.field_engineer(&data, &s.pieces[&id]));
        s.pieces.get_mut(&id).unwrap().toe = 5;
        assert!(!s.field_engineer(&data, &s.pieces[&id]));
    }
}
