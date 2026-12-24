//! Commonwealth morale training (17.3).

use crate::data::Data;
use crate::event::Event;
use crate::piece::{Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::characteristics::Equivalent;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_data::time::GameTime;

/// The Operations Stages of training that raise morale a point (17.34).
const STAGES_PER_POINT: u32 = 6;

/// Where units train (17.32): any hex of these places.
const TRAINING_AREAS: [&str; 7] = [
    "cairo",
    "helwan",
    "alexandria-east",
    "alexandria-west",
    "amiriya",
    "aboukir",
    "dekheila",
];

fn training_area(data: &Data, hex: &HexId) -> bool {
    TRAINING_AREAS.iter().any(|id| {
        data.map
            .place(id)
            .is_some_and(|p| p.hex == *hex || p.hexes.contains(hex))
    })
}

fn unit_type<'a>(data: &'a Data, piece: &Piece) -> Option<&'a str> {
    data.chars
        .row(piece.nation?, piece.id_code.as_deref()?)
        .map(|r| r.unit_type.as_str())
}

/// The rating a unit is assigned and may train up to (17.31).
fn assigned(data: &Data, id: &PieceId) -> Option<i32> {
    data.oa.morale(&id.unit()?)
}

/// Whether a piece is below its assigned morale, so still in training.
pub(crate) fn below_assigned(data: &Data, piece: &Piece) -> bool {
    piece
        .morale
        .zip(assigned(data, &piece.id))
        .is_some_and(|(now, full)| now < full)
}

/// Whether a unit needs a tank battalion to instruct it (17.35): a tank
/// unit, or an HQ whose sheet has one.
fn has_tanks(data: &Data, piece: &Piece) -> bool {
    if piece.kind != PieceKind::Hq {
        return unit_type(data, piece).is_some_and(|t| t.contains("Tank"));
    }
    piece.id.unit().is_some_and(|u| {
        data.oa.formation_of(&u).units.iter().any(|m| {
            m.id_code
                .as_deref()
                .and_then(|code| data.chars.row(m.id.nation(), code))
                .is_some_and(|r| r.unit_type.contains("Tank"))
        })
    })
}

/// Brings `piece` into play at its untrained rating where its sheet
/// prints one (17.31).
pub(crate) fn untrain(data: &Data, piece: &mut Piece) {
    let Some(unit) = piece.id.unit() else {
        return;
    };
    if piece.side == Side::Cw && data.oa.untrained(&unit) {
        piece.morale = data.oa.formation_of(&unit).basic_morale_alt;
    }
}

impl GameState {
    /// Whether `q` is a battalion fit to instruct (17.35): an infantry
    /// battalion, or a tank battalion where `tanks`, at its assigned
    /// morale, with a third of its printed strength, idle all stage.
    fn instructs(&self, data: &Data, q: &Piece, tanks: bool) -> bool {
        let printed = q.id.unit().and_then(|u| data.oa.unit(&u)).map_or(0, |u| {
            let row = u
                .id_code
                .as_deref()
                .and_then(|code| data.chars.row(u.id.nation(), code));
            crate::setup::toe_points(u, row)
        });
        let kind = unit_type(data, q).unwrap_or_default();
        q.side == Side::Cw
            && q.kind == PieceKind::Combat
            && q.equivalent == Some(Equivalent::Battalion)
            && if tanks {
                kind.contains("Tank")
            } else {
                kind.starts_with("Infantry")
            }
            && q.morale.is_some()
            && !below_assigned(data, q)
            && self.idle(q)
            && q.toe > 0
            && 3 * q.toe >= printed
    }

    /// No CP spent, neither railed nor flown, and not disorganised: a
    /// unit below cohesion 0 rests rather than trains or instructs, as
    /// doing either earns no rest RP (6.24, 17.33).
    fn idle(&self, p: &Piece) -> bool {
        p.cp_spent == Cp::ZERO && !p.flown && !self.railed.contains(&p.id) && p.cohesion.level >= 0
    }

    /// One stage of training for every unit that may have had one
    /// (17.32–17.35), before the stage turns over.
    pub(crate) fn train(&mut self, data: &Data, events: &mut Vec<Event>) {
        // The scenario's first turnover follows no stage.
        let opening = GameTime::new(self.clock.game_turn, self.clock.stage) == data.scenario.start;
        if !self.modules.training || opening {
            return;
        }
        let trained: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| {
                p.side == Side::Cw
                    && matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
                    && below_assigned(data, p)
                    && self.idle(p)
            })
            .filter(|p| {
                let Some(hex) = p.hex().filter(|h| training_area(data, h)) else {
                    return false;
                };
                let tanks = has_tanks(data, p);
                self.pieces_at(hex)
                    .into_iter()
                    .any(|q| q.id != p.id && self.instructs(data, q, tanks))
            })
            .map(|p| p.id.clone())
            .collect();
        for id in trained {
            let done = self.training.entry(id.clone()).or_default();
            *done += 1;
            if *done < STAGES_PER_POINT {
                continue;
            }
            self.training.remove(&id);
            let p = self.pieces.get_mut(&id).expect("listed");
            let morale = p.morale.expect("below its assigned rating") + 1;
            p.morale = Some(morale);
            if Some(morale) == assigned(data, &id) {
                // Fully trained: no longer "in training" (27.12).
                p.status = None;
            }
            events.push(Event::Trained { piece: id, morale });
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::data::Data;
    use crate::movement::test_support::{hex, pid};
    use crate::piece::{Location, PieceId};
    use crate::state::test_support::{auto_place, pass_stage};
    use crate::state::{GameState, Modules};
    use cna_data::cp::Cp;

    const ANZAC: &str = "unit:cw:2-1-aus";
    const WELCH: &str = "unit:cw:1-wlch";

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    fn game(data: &Data, on: bool) -> GameState {
        let mut modules = Modules::ALL;
        modules.training = on;
        let mut state = GameState::with_modules(data, 3, modules).unwrap();
        auto_place(data, &mut state);
        state
    }

    fn morale(state: &GameState, id: &str) -> Option<i32> {
        state.pieces[&pid(id)].morale
    }

    // 17.31: a unit with an untrained rating starts at it.
    #[test]
    fn an_untrained_unit_starts_at_its_untrained_rating_17_31() {
        let data = graziani();
        assert_eq!(morale(&game(&data, true), ANZAC), Some(-3));
        assert_eq!(morale(&game(&data, false), ANZAC), Some(1));
        // The Welch have no second rating.
        assert_eq!(
            morale(&game(&data, true), WELCH),
            morale(&game(&data, false), WELCH)
        );
    }

    // 17.31: and so does a reinforcement that needs it.
    #[test]
    fn a_reinforcement_lands_untrained_17_31() {
        let data = graziani();
        for (on, rating) in [(true, -1), (false, 1)] {
            let mut state = game(&data, on);
            pass_stage(&data, &mut state);
            pass_stage(&data, &mut state);
            for _ in 0..10 {
                if state.pieces.contains_key(&pid("unit:cw:polish-hq")) {
                    break;
                }
                let player = state.to_act().unwrap();
                let order = if state.clock.phase == crate::clock::Phase::InitiativeDeclaration {
                    crate::order::Order::DeclareInitiative {
                        player_a: cna_data::scenario::Side::Cw,
                    }
                } else {
                    crate::order::Order::Pass
                };
                state.apply(&data, player, order).unwrap();
            }
            let polish: Vec<PieceId> = state
                .pieces
                .keys()
                .filter(|id| id.to_string().ends_with("-pol"))
                .cloned()
                .collect();
            assert!(!polish.is_empty(), "{:?}", state.pieces.keys());
            assert!(
                polish
                    .iter()
                    .any(|id| state.pieces[id].morale == Some(rating)),
                "{:?}",
                polish
                    .iter()
                    .map(|id| state.pieces[id].morale)
                    .collect::<Vec<_>>()
            );
        }
    }

    /// An untrained battalion at Helwan with the Welch to train it.
    fn training_school(data: &Data) -> GameState {
        let mut state = game(data, true);
        let at = hex("E1430");
        for p in state.pieces.values_mut() {
            if p.hex() == Some(&at) {
                p.location = Location::Eliminated;
            }
        }
        for id in [ANZAC, WELCH] {
            state.stand_alone(&pid(id));
            state.pieces.get_mut(&pid(id)).unwrap().location = Location::Hex(at.clone());
        }
        // Past the scenario's first turnover.
        state.clock.stage = 2;
        state
    }

    fn stages(data: &Data, state: &mut GameState, n: u32) {
        let mut events = Vec::new();
        for _ in 0..n {
            state.train(data, &mut events);
            state.start_stage();
        }
    }

    // 17.34: six stages raise the rating a point, never past the assigned.
    #[test]
    fn six_stages_of_training_raise_the_rating_a_point_17_34() {
        let data = graziani();
        let mut state = training_school(&data);
        stages(&data, &mut state, 5);
        assert_eq!(morale(&state, ANZAC), Some(-3));
        stages(&data, &mut state, 1);
        assert_eq!(morale(&state, ANZAC), Some(-2));
        stages(&data, &mut state, 60);
        assert_eq!(morale(&state, ANZAC), Some(1));
        assert!(!state.training.contains_key(&pid(ANZAC)));
    }

    // 17.32, 17.33, 17.35: in a training area, with no CP spent, with a
    // battalion of at least a third of its strength to instruct.
    #[test]
    fn training_needs_the_place_the_rest_and_the_instructor_17_32_17_35() {
        let data = graziani();
        let trained = |spoil: &dyn Fn(&mut GameState)| {
            let mut state = training_school(&data);
            let mut events = Vec::new();
            for _ in 0..6 {
                spoil(&mut state);
                state.train(&data, &mut events);
                state.start_stage();
            }
            morale(&state, ANZAC) == Some(-2)
        };
        assert!(trained(&|_| {}));
        let spent = |id: &'static str| {
            move |s: &mut GameState| s.pieces.get_mut(&pid(id)).unwrap().cp_spent = Cp::whole(1)
        };
        assert!(!trained(&spent(ANZAC)));
        assert!(!trained(&spent(WELCH)));
        assert!(!trained(&|s| {
            s.pieces.get_mut(&pid(WELCH)).unwrap().location = Location::Eliminated;
        }));
        assert!(!trained(&|s| {
            s.pieces.get_mut(&pid(WELCH)).unwrap().toe = 1;
        }));
        assert!(!trained(&|s| {
            for id in [ANZAC, WELCH] {
                s.pieces.get_mut(&pid(id)).unwrap().location = Location::Hex(hex("C4021"));
            }
        }));
        // A disorganised unit rests instead (6.24: training earns no RP).
        assert!(!trained(&|s| {
            s.pieces.get_mut(&pid(ANZAC)).unwrap().cohesion.level = -30;
        }));
    }
}
