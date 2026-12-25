//! Fuel for land moves under abstract supply (SPI 32.22): who owes it,
//! which supply unit pays, and the debit.

use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Load, Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::characteristics::Equivalent;
use cna_data::cp::Cp;
use cna_rules::supply::{Carrying, FuelClass, components, fuel_owed};
use std::collections::BTreeMap;

/// One payment: `fuel` points from the supply unit `from` for `piece`.
pub(crate) struct Payment {
    pub piece: PieceId,
    pub from: PieceId,
    pub fuel: u32,
    /// Logistics Game: the draw, made when the move is walked (49.16).
    pub draw: Option<crate::logistics::FuelDraw>,
}

impl GameState {
    /// What burns fuel, read from the characteristics row's unit type:
    /// tanks; gun-class (artillery, anti-tank, anti-air) and
    /// reconnaissance; camel reconnaissance. Everything else, HQs
    /// included, is `Other` (32.22).
    pub(crate) fn fuel_class(&self, data: &Data, piece: &Piece) -> FuelClass {
        if piece.kind != PieceKind::Combat {
            return FuelClass::Other;
        }
        let Some(row) = piece
            .nation
            .zip(piece.id_code.as_deref())
            .and_then(|(n, code)| data.chars.row(n, code))
        else {
            return FuelClass::Other;
        };
        let t = row.unit_type.as_str();
        if t.contains("Camel") {
            FuelClass::CamelRecce
        } else if t.starts_with("Tank") {
            FuelClass::Tank
        } else if t.contains("Recce")
            || t.contains("Reconnaissance")
            || t.starts_with("Artillery")
            || t.starts_with("Anti-tank")
            || t.contains("Anti-air")
        {
            FuelClass::GunOrRecce
        } else {
            FuelClass::Other
        }
    }

    /// Fuel a piece owes for the move it is about to make, which costs
    /// `total` CP: once for the stage's first move, and once more for the
    /// first spending past its CPA (32.22). Returns the sum and whether
    /// each kind falls due now.
    pub(crate) fn fuel_due(&self, data: &Data, piece: &Piece, total: Cp) -> (u32, bool, bool) {
        if self.modules.logistics_game {
            return (self.logistics_fuel_due(data, piece, total), false, false);
        }
        // 27.74, 27.84: a commando just landed wants nothing.
        if self.commando_supplied(&piece.id) {
            return (0, false, false);
        }
        // A brigade counter pays by its battalion components.
        let (eq, parts) = components(piece.equivalent.unwrap_or(Equivalent::Hq));
        let mut each = parts * fuel_owed(self.fuel_class(data, piece), eq, Carrying::Nothing);
        // The motorisation points carrying a motorised foot unit pay
        // their own (32.22, R-123).
        if let Some(carrying) = crate::organisation::riding(piece) {
            each += fuel_owed(FuelClass::Points, eq, carrying);
        }
        if each == 0 {
            return (0, false, false);
        }
        let first = !piece.fuelled;
        let cpa = Cp::whole(self.cpa(piece).unwrap_or(0));
        let over = !piece.fuelled_over && piece.cp_spent + total > cpa;
        let n = u32::from(first) + u32::from(over);
        (each * n, first, over)
    }

    /// What a move of `pieces` costing `total` CP owes in fuel, all
    /// told; 0 with the module off.
    pub(crate) fn fuel_owed(&self, data: &Data, pieces: &[PieceId], total: Cp) -> u32 {
        if !self.modules.abstract_supply && !self.modules.logistics_game {
            return 0;
        }
        pieces
            .iter()
            .map(|id| self.fuel_due(data, &self.pieces[id], total).0)
            .sum()
    }

    /// The supply units with fuel that every fuel-burning piece of
    /// `pieces` may draw on (32.17), sorted by id: the choices for a
    /// move's `fuel_from`. Empty with the module off or when nothing in
    /// the stack burns fuel.
    pub fn fuel_sources(&self, data: &Data, pieces: &[PieceId]) -> Vec<PieceId> {
        if self.modules.logistics_game {
            return self.logistics_fuel_sources(data, pieces);
        }
        if !self.modules.abstract_supply {
            return Vec::new();
        }
        let mut sources: Option<Vec<PieceId>> = None;
        for id in pieces {
            let Some(p) = self.pieces.get(id) else {
                continue;
            };
            if self.fuel_class(data, p) == FuelClass::Other
                && crate::organisation::riding(p).is_none()
            {
                continue;
            }
            let here = self.supply_in_range(data, id);
            sources = Some(match sources {
                None => here,
                Some(s) => s.into_iter().filter(|q| here.contains(q)).collect(),
            });
        }
        sources
            .unwrap_or_default()
            .into_iter()
            .filter(|q| self.pieces[q].load.is_some_and(|l| l.fuel > 0))
            .collect()
    }

    /// Chooses the supply unit that pays each fuel-using mover, or
    /// refuses with 32.22 when something owed cannot be paid: a unit
    /// without the fuel it owes makes no move that costs fuel (R-120). Nothing is
    /// changed. `source` is the player's choice for every payer, else the
    /// nearest in range with the fuel, ties by id.
    pub(crate) fn plan_fuel(
        &self,
        data: &Data,
        pieces: &[PieceId],
        total: Cp,
        source: Option<&PieceId>,
    ) -> Result<Vec<Payment>, Illegal> {
        if self.modules.logistics_game {
            return self.plan_logistics_fuel(data, pieces, total, source);
        }
        if !self.modules.abstract_supply {
            return Ok(Vec::new());
        }
        let mut left: BTreeMap<PieceId, u32> = BTreeMap::new();
        let mut payments = Vec::new();
        for id in pieces {
            let p = &self.pieces[id];
            let (owed, _, _) = self.fuel_due(data, p, total);
            if owed == 0 {
                continue;
            }
            let here = p.hex().expect("a mover stands on the map");
            let have = |q: &PieceId, left: &BTreeMap<PieceId, u32>| {
                left.get(q)
                    .copied()
                    .or_else(|| self.pieces[q].load.map(|l| l.fuel))
                    .unwrap_or(0)
            };
            let in_range = self.supply_in_range(data, id);
            let from = match source {
                Some(s) if in_range.contains(s) && have(s, &left) >= owed => s.clone(),
                Some(s) => {
                    return Err(Illegal::new(
                        "32.22",
                        format!("{id} owes {owed} fuel and {s} cannot pay it from within range"),
                    ));
                }
                None => in_range
                    .iter()
                    .filter(|q| have(q, &left) >= owed)
                    .min_by_key(|q| {
                        let at = self.pieces[*q].hex().expect("in range means on the map");
                        (Self::distance(data, here, at, 64), (*q).clone())
                    })
                    .cloned()
                    .ok_or_else(|| {
                        Illegal::new(
                            "32.22",
                            format!("{id} owes {owed} fuel and no supply unit in range can pay it"),
                        )
                    })?,
            };
            *left
                .entry(from.clone())
                .or_insert_with(|| have(&from, &BTreeMap::new())) -= owed;
            payments.push(Payment {
                piece: id.clone(),
                from,
                fuel: owed,
                draw: None,
            });
        }
        Ok(payments)
    }

    /// Whether `pieces` owe fuel to move at all and cannot pay it: such
    /// a stack makes no land move (R-120).
    pub(crate) fn unfuelled(&self, data: &Data, pieces: &[PieceId]) -> bool {
        // Logistics Game: it cannot pay even for one hex (49.15).
        if self.modules.logistics_game {
            return self
                .plan_logistics_fuel(data, pieces, Cp::HALF, None)
                .is_err();
        }
        self.modules.abstract_supply && self.plan_fuel(data, pieces, Cp::ZERO, None).is_err()
    }

    /// Debits what `plan_fuel` chose and marks the movers fuelled.
    pub(crate) fn spend_fuel(
        &mut self,
        data: &Data,
        total: Cp,
        payments: Vec<Payment>,
        events: &mut Vec<Event>,
    ) {
        if self.modules.logistics_game {
            let movers = payments
                .into_iter()
                .filter_map(|p| Some((p.piece, p.draw?)))
                .collect::<Vec<_>>();
            self.logistics_spend_fuel(data, &movers, events);
            return;
        }
        for pay in payments {
            let (_, first, over) = self.fuel_due(data, &self.pieces[&pay.piece], total);
            let p = self.pieces.get_mut(&pay.piece).expect("checked");
            p.fuelled |= first;
            p.fuelled_over |= over;
            let supply = self.pieces.get_mut(&pay.from).expect("checked");
            let load = supply.load.as_mut().expect("a supply unit with a load");
            load.fuel -= pay.fuel;
            events.push(Event::FuelSpent {
                piece: pay.piece,
                from: pay.from.clone(),
                fuel: pay.fuel,
            });
            self.retire_if_empty(&pay.from, events);
        }
    }

    /// Debits, once a stack has walked, what it owes by then from the
    /// sources `plan_fuel` chose before it set out: fuel past the CPA
    /// falls due only at the instant the stack exceeds it (32.22), so a
    /// move a reaction or a raider cuts short before then pays only the
    /// stage's first fuel.
    pub(crate) fn settle_fuel(
        &mut self,
        data: &Data,
        payments: Vec<Payment>,
        events: &mut Vec<Event>,
    ) {
        if self.modules.logistics_game {
            // What was walked, not what was declared: a move a reaction
            // or a raider cuts short has not used the rest.
            let movers = payments
                .into_iter()
                .filter_map(|p| {
                    let mut draw = p.draw?;
                    let spent = self.pieces.get(&p.piece)?.cp_spent;
                    draw.total = spent.saturating_sub(draw.cp_before);
                    Some((p.piece, draw))
                })
                .collect::<Vec<_>>();
            self.logistics_spend_fuel(data, &movers, events);
            return;
        }
        let due: Vec<Payment> = payments
            .into_iter()
            .filter_map(|pay| {
                let (fuel, _, _) = self.fuel_due(data, &self.pieces[&pay.piece], Cp::ZERO);
                (fuel > 0).then_some(Payment { fuel, ..pay })
            })
            .collect();
        self.spend_fuel(data, Cp::ZERO, due, events);
    }

    /// A supply unit with neither ammunition nor fuel left is removed
    /// (32.1x).
    pub(crate) fn retire_if_empty(&mut self, id: &PieceId, events: &mut Vec<Event>) {
        if self.pieces[id].load == Some(Load { ammo: 0, fuel: 0 }) {
            self.release_motorisation(id);
            let p = self.pieces.get_mut(id).expect("checked");
            p.location = Location::Eliminated;
            events.push(Event::SupplyUnitSpent { piece: id.clone() });
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::data::Data;
    use crate::event::Event;
    use crate::movement::test_support::moving;
    use crate::order::Order;
    use crate::piece::{Load, Location, PieceId, PieceKind};
    use crate::reach::Purpose;
    use crate::state::{GameState, Modules};
    use cna_data::characteristics::Equivalent;
    use cna_data::cp::Cp;
    use cna_data::scenario::Side;
    use cna_rules::supply::FuelClass;

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    /// A module-on game in the first movement segment, `Axis` phasing.
    fn game(data: &Data) -> GameState {
        let mut state = GameState::with_modules(data, 5, Modules::ALL).unwrap();
        crate::state::test_support::auto_place(data, &mut state);
        state
            .apply(
                data,
                Side::Axis,
                Order::DeclareInitiative {
                    player_a: Side::Axis,
                },
            )
            .unwrap();
        // Phase C (both players), then F.
        for side in [Side::Axis, Side::Cw, Side::Axis] {
            state.apply(data, side, Order::Pass).unwrap();
        }
        state
    }

    /// Axis supply units stand on `at` with `fuel` each; the rest are
    /// spent (0/0 and out of range).
    fn supply_at(state: &mut GameState, at: &cna_data::map::HexId, fuel: u32) -> Vec<PieceId> {
        let ids: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis && p.kind == PieceKind::SupplyUnit)
            .map(|p| p.id.clone())
            .collect();
        for (i, id) in ids.iter().enumerate() {
            let p = state.pieces.get_mut(id).unwrap();
            if i == 0 {
                p.location = Location::Hex(at.clone());
                p.load = Some(Load { ammo: 10, fuel });
            } else {
                p.load = Some(Load { ammo: 0, fuel: 0 });
            }
        }
        ids
    }

    /// An Axis tank battalion and a legal one-hex move for it.
    /// It stands alone, out of its formation, so it moves by itself.
    fn tank_and_move(data: &Data, state: &mut GameState) -> (PieceId, Order) {
        let tanks: Vec<PieceId> = state.pieces.keys().cloned().collect();
        for id in tanks {
            let p = &state.pieces[&id];
            if p.side != Side::Axis || p.kind != PieceKind::Combat || p.hex().is_none() {
                continue;
            }
            if state.fuel_class(data, p) != FuelClass::Tank || p.reserve.is_some() {
                continue;
            }
            for n in data.map.neighbours(p.hex().unwrap()) {
                let order = Order::Move {
                    pieces: vec![p.id.clone()],
                    path: vec![n],
                    assault: false,
                    fuel_from: None,
                };
                // Probe on a copy with the module off: only the move.
                let mut probe = state.clone();
                probe.modules = Modules::default();
                probe.stand_alone(&id);
                if probe.apply(data, Side::Axis, order.clone()).is_ok() {
                    state.stand_alone(&id);
                    return (id, order);
                }
            }
        }
        panic!("no tank can move");
    }

    #[test]
    fn a_tank_with_no_supply_in_range_is_refused_32_22() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, order) = tank_and_move(&data, &mut state);
        let far = data.map.within(state.pieces[&tank].hex().unwrap(), 40);
        let far = far.iter().next_back().unwrap().clone();
        supply_at(&mut state, &far, 60);
        let before = state.clone();
        let err = state.apply(&data, Side::Axis, order).unwrap_err();
        assert!(format!("{err:?}").contains("32.22"), "{err:?}");
        assert_eq!(state, before);
    }

    #[test]
    fn the_first_move_pays_two_fuel_and_a_second_pays_nothing() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, order) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let ids = supply_at(&mut state, &here, 60);
        let events = state.apply(&data, Side::Axis, order.clone()).unwrap();
        assert!(events.contains(&Event::FuelSpent {
            piece: tank.clone(),
            from: ids[0].clone(),
            fuel: 2
        }));
        assert_eq!(state.pieces[&ids[0]].load.unwrap().fuel, 58);
        // Back where it started, in the same stage: free.
        let back = Order::Move {
            pieces: vec![tank.clone()],
            path: vec![here],
            assault: false,
            fuel_from: None,
        };
        let events = state.apply(&data, Side::Axis, back).unwrap();
        assert!(!events.iter().any(|e| matches!(e, Event::FuelSpent { .. })));
        assert_eq!(state.pieces[&ids[0]].load.unwrap().fuel, 58);
    }

    #[test]
    fn each_reach_says_the_fuel_its_move_owes() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, _) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        supply_at(&mut state, &here, 60);
        let reaches = state
            .reachable(
                &data,
                Side::Axis,
                std::slice::from_ref(&tank),
                Purpose::Move,
            )
            .unwrap();
        let cpa = Cp::whole(state.cpa(&state.pieces[&tank]).unwrap());
        assert!(!reaches.is_empty());
        for r in &reaches {
            // 2 for the stage's first move, 2 more past the CPA (32.22).
            let want = if r.cp > cpa { 4 } else { 2 };
            assert_eq!(r.fuel, want, "{r:?}");
        }
        let mut off = state.clone();
        off.modules = Modules::default();
        let reaches = off
            .reachable(
                &data,
                Side::Axis,
                std::slice::from_ref(&tank),
                Purpose::Move,
            )
            .unwrap();
        assert!(reaches.iter().all(|r| r.fuel == 0));
    }

    #[test]
    fn no_move_is_offered_whose_fuel_cannot_be_paid_r120() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, _) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let reach = |state: &GameState| {
            state
                .reachable(
                    &data,
                    Side::Axis,
                    std::slice::from_ref(&tank),
                    Purpose::Move,
                )
                .unwrap()
        };
        // 3 fuel pays the stage's first 2 but not the 4 past the CPA.
        supply_at(&mut state, &here, 3);
        let cpa = Cp::whole(state.cpa(&state.pieces[&tank]).unwrap());
        // A move a ZOC declaration may park pays only up to its stop;
        // every other move offered stays within the CPA.
        let reaches = reach(&state);
        let sure: Vec<_> = reaches.iter().filter(|r| !r.may_be_interrupted).collect();
        assert!(!sure.is_empty());
        assert!(sure.iter().all(|r| r.cp <= cpa && r.fuel == 2), "{sure:?}");
        assert!(reaches.iter().any(|r| r.may_be_interrupted));
        // The engine takes every move offered and refuses every one held
        // back that it would take with fuel to spare (a sample of each).
        let mut rich = state.clone();
        supply_at(&mut rich, &here, 60);
        let held: Vec<_> = reach(&rich)
            .into_iter()
            .filter(|r| !reaches.iter().any(|x| x.hex == r.hex))
            .collect();
        assert!(held.iter().any(|r| r.may_be_interrupted));
        let order = |r: &crate::reach::Reach| Order::Move {
            pieces: vec![tank.clone()],
            path: r.path.clone(),
            assault: false,
            fuel_from: None,
        };
        for r in reaches.iter().step_by(reaches.len().div_ceil(40)) {
            state.clone().apply(&data, Side::Axis, order(r)).unwrap();
        }
        for r in held.iter().step_by(held.len().div_ceil(40)) {
            let err = state
                .clone()
                .apply(&data, Side::Axis, order(r))
                .unwrap_err();
            assert_eq!(err.case, "32.22", "{r:?}");
        }
        // Too little for the first: nothing is offered.
        let mut dry = game(&data);
        let (tank2, _) = tank_and_move(&data, &mut dry);
        assert_eq!(tank2, tank);
        supply_at(&mut dry, &here, 1);
        assert!(reach(&dry).is_empty());
    }

    #[test]
    fn fuel_sources_are_the_supply_units_in_range_with_fuel() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, _) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let ids = supply_at(&mut state, &here, 60);
        assert_eq!(
            state.fuel_sources(&data, std::slice::from_ref(&tank)),
            vec![ids[0].clone()]
        );
        state.pieces.get_mut(&ids[0]).unwrap().load = Some(Load { ammo: 10, fuel: 0 });
        assert!(
            state
                .fuel_sources(&data, std::slice::from_ref(&tank))
                .is_empty()
        );
    }

    #[test]
    fn a_brigade_equivalent_tank_counter_pays_two_per_battalion_32_22() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, order) = tank_and_move(&data, &mut state);
        state.pieces.get_mut(&tank).unwrap().equivalent = Some(Equivalent::Brigade);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let ids = supply_at(&mut state, &here, 60);
        let events = state.apply(&data, Side::Axis, order).unwrap();
        assert!(events.contains(&Event::FuelSpent {
            piece: tank,
            from: ids[0].clone(),
            fuel: 6
        }));
    }

    #[test]
    fn a_foot_unit_and_a_module_off_game_pay_nothing() {
        let data = graziani();
        let mut off = moving(&data, 5, Side::Axis);
        let (tank, order) = tank_and_move(&data, &mut game(&data));
        off.stand_alone(&tank);
        let events = off.apply(&data, Side::Axis, order).unwrap();
        assert!(!events.iter().any(|e| matches!(e, Event::FuelSpent { .. })));
        assert!(off.pieces[&tank].load.is_none());
    }

    #[test]
    fn an_empty_supply_unit_is_removed() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, order) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let ids = supply_at(&mut state, &here, 2);
        state.pieces.get_mut(&ids[0]).unwrap().load = Some(Load { ammo: 0, fuel: 2 });
        let events = state.apply(&data, Side::Axis, order).unwrap();
        assert!(events.contains(&Event::SupplyUnitSpent {
            piece: ids[0].clone()
        }));
        assert_eq!(state.pieces[&ids[0]].location, Location::Eliminated);
    }

    #[test]
    fn spending_past_the_cpa_pays_again_once_32_22() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, order) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let ids = supply_at(&mut state, &here, 60);
        let cpa = state.cpa(&state.pieces[&tank]).unwrap();
        let p = state.pieces.get_mut(&tank).unwrap();
        p.fuelled = true;
        p.cp_spent = Cp::whole(cpa - 1);
        state.apply(&data, Side::Axis, order).unwrap();
        assert_eq!(state.pieces[&ids[0]].load.unwrap().fuel, 58);
        assert!(state.pieces[&tank].fuelled_over);
        let back = Order::Move {
            pieces: vec![tank],
            path: vec![here],
            assault: false,
            fuel_from: None,
        };
        state.apply(&data, Side::Axis, back).unwrap();
        assert_eq!(state.pieces[&ids[0]].load.unwrap().fuel, 58);
    }

    #[test]
    fn a_named_source_that_cannot_pay_is_refused_and_one_that_can_is_used() {
        let data = graziani();
        let mut state = game(&data);
        let (tank, order) = tank_and_move(&data, &mut state);
        let here = state.pieces[&tank].hex().unwrap().clone();
        let ids = supply_at(&mut state, &here, 60);
        let named = |from: &PieceId| match order.clone() {
            Order::Move {
                pieces,
                path,
                assault,
                ..
            } => Order::Move {
                pieces,
                path,
                assault,
                fuel_from: Some(from.clone()),
            },
            _ => unreachable!(),
        };
        // ids[1] is spent: it is not in range for anything.
        let before = state.clone();
        let err = state.apply(&data, Side::Axis, named(&ids[1])).unwrap_err();
        assert!(format!("{err:?}").contains("32.22"));
        assert_eq!(state, before);
        let events = state.apply(&data, Side::Axis, named(&ids[0])).unwrap();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::FuelSpent { from, .. } if *from == ids[0]))
        );
    }

    #[test]
    fn an_old_move_order_reads_and_writes_without_fuel_from() {
        let json =
            r#"{"move":{"pieces":["unit:it:iim-tank-bn"],"path":["C3517"],"assault":false}}"#;
        let order: Order = serde_json::from_str(json).unwrap();
        assert!(matches!(
            &order,
            Order::Move {
                fuel_from: None,
                ..
            }
        ));
        assert_eq!(serde_json::to_string(&order).unwrap(), json);
    }
}
