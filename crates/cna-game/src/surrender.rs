//! Voluntary surrender (17.5).

use crate::clock::Segment;
use crate::combat::strength::Class;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_rules::movement::{Step, step_cost};
use serde::Serialize;
use std::collections::BTreeSet;

const CASE: &str = "17.52";
/// What accepting a surrender costs the captor (17.54).
const ACCEPT_CP: u32 = 2;

/// A hex whose units its owner may surrender now, and the enemy hexes
/// that may take them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SurrenderOption {
    pub hex: HexId,
    pub into: Vec<HexId>,
}

impl GameState {
    /// Whether surrenders are open to `side` now: its turn to act with
    /// nothing pending, outside combat's steps b to f (17.52a).
    fn surrender_open(&self, side: Side) -> Result<(), Illegal> {
        if !self.modules.voluntary_surrender {
            return Err(Illegal::new(CASE, "this game has no voluntary surrender"));
        }
        if self.pending.is_some() || self.to_act() != Some(side) {
            return Err(Illegal::new(CASE, format!("{side} may not surrender now")));
        }
        if matches!(
            self.clock.segment,
            Some(
                Segment::Barrage
                    | Segment::RetreatBeforeAssault
                    | Segment::ForceAssignment
                    | Segment::AntiArmour
                    | Segment::CloseAssault
            )
        ) {
            return Err(Illegal::new(
                CASE,
                "no surrender between the barrage and the close assault steps",
            ));
        }
        Ok(())
    }

    /// `side`'s pieces in `hex` that a surrender of it takes: every unit,
    /// HQ and supply unit (17.52b).
    fn surrendering(&self, side: Side, hex: &HexId) -> Vec<PieceId> {
        self.pieces_at(hex)
            .into_iter()
            .filter(|p| {
                p.side == side
                    && (matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
                        || p.kind.is_supply_unit())
            })
            .map(|p| p.id.clone())
            .collect()
    }

    /// Whether `side`'s units in `hex` could give themselves up to an
    /// enemy combat unit in `into`, by what both players can see: the
    /// hexes adjacent, the units able to move into it (17.52c).
    fn surrender_into(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        into: &HexId,
    ) -> Result<(), Illegal> {
        if !data.map.adjacent(hex, into) {
            return Err(Illegal::new(CASE, format!("{into} is not next to {hex}")));
        }
        let hexside = data.map.hexside(hex, into);
        let (Some(from), Some(to)) = (data.map.hex(hex), data.map.hex(into)) else {
            return Err(Illegal::new(CASE, format!("no hex {into}")));
        };
        let step = Step {
            from,
            to,
            hexside,
            climbs: hexside.is_some_and(|h| h.climbs(hex, into)),
            weather: self.weather_at(into),
        };
        let stuck = self.surrendering(side, hex).into_iter().find(|id| {
            let p = &self.pieces[id];
            matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
                && step_cost(&data.terrain, self.mobility(data, p), &step).is_err()
        });
        if let Some(id) = stuck {
            return Err(Illegal::new(
                CASE,
                format!("{id} could not move from {hex} into {into}"),
            ));
        }
        if !self
            .pieces_at(into)
            .iter()
            .any(|p| p.side != side && self.is_combatant(p))
        {
            return Err(Illegal::new(
                CASE,
                format!("no enemy combat unit in {into}"),
            ));
        }
        Ok(())
    }

    /// The unit in `into` that accepts (17.54): the first of the enemy's
    /// combat units there that can spend the CP. Its cohesion and CP are
    /// its owner's secret (3.61), so no offer looks at them.
    fn surrender_acceptor(
        &self,
        data: &Data,
        side: Side,
        into: &HexId,
    ) -> Result<PieceId, Illegal> {
        self.pieces_at(into)
            .into_iter()
            .filter(|p| p.side != side && self.is_combatant(p))
            .find(|p| {
                !p.cohesion.collapsed(&self.ruleset)
                    && self
                        .voluntary_cap(data, &p.id)
                        .is_none_or(|(cap, _, _)| p.cp_spent + Cp::whole(ACCEPT_CP) <= cap)
            })
            .map(|p| p.id.clone())
            .ok_or_else(|| {
                Illegal::new(
                    "17.54",
                    format!("no enemy combat unit in {into} can spend {ACCEPT_CP} CP to accept"),
                )
            })
    }

    /// Every surrender `side` may offer now; one may still be refused for
    /// want of an enemy able to accept it (17.54).
    pub fn surrender_options(&self, data: &Data, side: Side) -> Vec<SurrenderOption> {
        if self.surrender_open(side).is_err() {
            return Vec::new();
        }
        let hexes: BTreeSet<HexId> = self
            .pieces
            .values()
            .filter(|p| p.side == side && matches!(p.kind, PieceKind::Combat | PieceKind::Hq))
            .filter_map(|p| p.hex().cloned())
            .collect();
        hexes
            .into_iter()
            .filter_map(|hex| {
                let into: Vec<HexId> = data
                    .map
                    .neighbours(&hex)
                    .into_iter()
                    .filter(|n| self.surrender_into(data, side, &hex, n).is_ok())
                    .collect();
                (!into.is_empty()).then_some(SurrenderOption { hex, into })
            })
            .collect()
    }

    /// `Order::Surrender`: all `player` has in `hex` gives itself up to
    /// the enemy in `into`; `destroy` first tries to wreck the guns and
    /// tanks (17.55, 17.56).
    pub(crate) fn voluntary_surrender(
        &mut self,
        data: &Data,
        player: Side,
        hex: &HexId,
        into: &HexId,
        destroy: bool,
    ) -> Result<Vec<Event>, Illegal> {
        self.surrender_open(player)?;
        let all = self.surrendering(player, hex);
        let (units, supply): (Vec<PieceId>, Vec<PieceId>) = all
            .into_iter()
            .partition(|id| !self.pieces[id].kind.is_supply());
        if units.is_empty() {
            return Err(Illegal::new(
                CASE,
                format!("no unit of {player}'s in {hex}"),
            ));
        }
        self.surrender_into(data, player, hex, into)?;
        let captor_piece = self.surrender_acceptor(data, player, into)?;
        let captor = player.other();
        let mut events = Vec::new();
        if destroy {
            self.destroy_material(data, &units, &mut events);
            self.destroy_trucks(data, &units, &mut events);
        }
        let enemy_half = self.phasing() != Some(captor);
        self.charge(&captor_piece, Cp::whole(ACCEPT_CP), enemy_half, &mut events);
        self.surrender(data, &units, captor, into, &mut events);
        // An HQ with no strength loses no points, and goes all the same.
        for id in &units {
            if self.pieces[id].hex().is_some() {
                self.release_attached(id);
                self.pieces.get_mut(id).expect("listed").location =
                    crate::piece::Location::Eliminated;
            }
        }
        for id in &supply {
            self.capture(id, captor, hex, &mut events);
        }
        self.surrender_stores(data, player, hex, into, &mut events);
        self.release_contact_around(data, hex, player);
        Ok(events)
    }

    /// 17.56: one die, less one, is the tenths of the gun and tank points
    /// destroyed, rounded down. The Logistics Game's trucks have a die
    /// of their own (`destroy_trucks`).
    fn destroy_material(&mut self, data: &Data, units: &[PieceId], events: &mut Vec<Event>) {
        let material: Vec<PieceId> = units
            .iter()
            .filter(|id| {
                let p = &self.pieces[*id];
                self.spoil_of(data, p).is_some()
                    || self
                        .parts(data, p)
                        .iter()
                        .any(|part| part.class != Class::Infantry)
            })
            .cloned()
            .collect();
        let total: u32 = material.iter().map(|id| self.pieces[id].toe).sum();
        if total == 0 {
            return;
        }
        let die = self.rng.d6();
        events.push(Event::DieRolled {
            purpose: "destroying guns and tanks before surrender".into(),
            value: die,
        });
        let mut left = total * u32::from(die - 1) / 10;
        for id in material {
            let n = left.min(self.pieces[&id].toe);
            // A unit destroyed to the last point still surrenders.
            left -= self.take_loss(&id, n, events);
        }
    }

    /// The replacement points and guards of `player` in `hex` go with the
    /// units (17.52b): replacements to the captor, guards as prisoners.
    fn surrender_stores(
        &mut self,
        data: &Data,
        player: Side,
        hex: &HexId,
        into: &HexId,
        events: &mut Vec<Event>,
    ) {
        let captor = player.other();
        let guards = crate::prisoners::held(&self.guards, player, hex);
        crate::prisoners::take(&mut self.guards, player, hex, guards);
        self.capture_prisoners(data, captor, into, guards, events);
        let Some(here) = self.repaired.get_mut(&player).and_then(|m| m.remove(hex)) else {
            return;
        };
        let spoils = here
            .into_iter()
            .filter_map(|(key, points)| {
                let (class, each) = crate::captured::as_spoil(data, player, &key)?;
                Some((class, points * each))
            })
            .fold(std::collections::BTreeMap::new(), |mut all, (class, n)| {
                *all.entry(class).or_default() += n;
                all
            });
        self.capture_spoils(captor, into, spoils, events);
    }
}

#[cfg(test)]
mod tests {
    use crate::clock::Segment;
    use crate::data::Data;
    use crate::movement::test_support::{hex, moving, pid};
    use crate::order::Order;
    use crate::piece::Location;
    use crate::state::GameState;
    use cna_data::cp::Cp;
    use cna_data::scenario::Side;

    const KRRC: &str = "unit:cw:1-krrc";

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    /// 1 KRRC alone in C4021, next to the Libyans in C4020.
    fn facing(data: &Data, on: bool) -> GameState {
        let mut state = moving(data, 3, Side::Cw);
        state.modules.voluntary_surrender = on;
        state.stand_alone(&pid(KRRC));
        for p in state.pieces.values_mut() {
            if p.hex() == Some(&hex("C4021")) {
                p.location = Location::Eliminated;
            }
        }
        state.pieces.get_mut(&pid(KRRC)).unwrap().location = Location::Hex(hex("C4021"));
        state
    }

    fn give_up(from: &str, into: &str) -> Order {
        Order::Surrender {
            hex: hex(from),
            into: hex(into),
            destroy: false,
        }
    }

    // 17.51, 17.54: the units become prisoners, at 2 CP to the captor.
    #[test]
    fn a_hex_surrenders_to_an_adjacent_enemy_17_5() {
        let data = graziani();
        let mut state = facing(&data, true);
        let toe = state.pieces[&pid(KRRC)].toe;
        let spent: Cp = state
            .pieces
            .values()
            .filter(|p| p.hex() == Some(&hex("C4020")))
            .map(|p| p.cp_spent)
            .sum();
        assert!(
            state
                .surrender_options(&data, Side::Cw)
                .iter()
                .any(|o| { o.hex == hex("C4021") && o.into.contains(&hex("C4020")) })
        );
        state
            .apply(&data, Side::Cw, give_up("C4021", "C4020"))
            .unwrap();
        assert!(state.pieces[&pid(KRRC)].hex().is_none());
        assert_eq!(state.prisoners[&Side::Axis][&hex("C4020")], toe);
        let after: Cp = state
            .pieces
            .values()
            .filter(|p| p.hex() == Some(&hex("C4020")))
            .map(|p| p.cp_spent)
            .sum();
        assert_eq!(after, spent + Cp::whole(2));
    }

    // 17.52, 17.54: adjacent, outside combat's steps, and accepted.
    #[test]
    fn a_surrender_needs_its_conditions_17_52_17_54() {
        let data = graziani();
        let refused = |state: &mut GameState, order: Order| {
            state.apply(&data, Side::Cw, order).unwrap_err().case
        };
        let mut state = facing(&data, false);
        assert_eq!(refused(&mut state, give_up("C4021", "C4020")), "17.52");
        let mut state = facing(&data, true);
        assert_eq!(refused(&mut state, give_up("C4021", "C3922")), "17.52");
        assert_eq!(refused(&mut state, give_up("C4021", "C3721")), "17.52");
        let mut state = facing(&data, true);
        state.clock.segment = Some(Segment::CloseAssault);
        assert_eq!(refused(&mut state, give_up("C4021", "C4020")), "17.52");
        assert!(state.surrender_options(&data, Side::Cw).is_empty());
        let mut state = facing(&data, true);
        for p in state.pieces.values_mut() {
            if p.hex() == Some(&hex("C4020")) {
                p.cohesion.level = -30;
            }
        }
        assert_eq!(refused(&mut state, give_up("C4021", "C4020")), "17.54");
    }

    // 17.56: the die less one, in tenths, of the guns go first.
    #[test]
    fn guns_may_be_wrecked_before_a_surrender_17_56() {
        let data = graziani();
        let rha = pid("unit:cw:4-rha");
        let mut seen = std::collections::BTreeSet::new();
        for seed in 0..40 {
            let mut state = facing(&data, true);
            state.modules.captured_equipment = true;
            state.rng = crate::rng::GameRng::new(seed);
            state.stand_alone(&rha);
            state.pieces.get_mut(&pid(KRRC)).unwrap().location = Location::Eliminated;
            state.pieces.get_mut(&rha).unwrap().location = Location::Hex(hex("C4021"));
            let toe = state.pieces[&rha].toe;
            state
                .apply(
                    &data,
                    Side::Cw,
                    Order::Surrender {
                        hex: hex("C4021"),
                        into: hex("C4020"),
                        destroy: true,
                    },
                )
                .unwrap();
            let taken: u32 = state.repaired[&Side::Axis][&hex("C4020")].values().sum();
            assert!(taken >= toe / 2 && taken <= toe, "{taken} of {toe}");
            seen.insert(taken);
        }
        assert!(seen.len() > 2, "{seen:?}");
    }
}
