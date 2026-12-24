//! A soak of every scenario cna ships: each sets up with every module on
//! and plays two OpStages of random moves taken from `reachable`, so
//! the move list the browser shows and `apply` are held to agree
//! everywhere, not only in Graziani's Offensive. Along the way the state
//! must survive a save and a replay unchanged.

#[cfg(test)]
mod tests {
    use crate::clock::{Phase, Segment};
    use crate::combat::options::SealedOptions;
    use crate::data::Data;
    use crate::log::replay;
    use crate::logistics::{Source, TruckPoints};
    use crate::order::{Allocation, Assignment, Fire, Order};
    use crate::piece::{PieceId, PieceKind};
    use crate::reach::Purpose;
    use crate::state::test_support::{auto_place, first_arrival};
    use crate::state::{GameState, Modules, Pending};
    use cna_data::map::HexId;
    use cna_data::scenario::Side;
    use rand_chacha::ChaCha8Rng;
    use rand_core::{RngCore, SeedableRng};
    use std::collections::{BTreeMap, BTreeSet};

    /// OpStages each scenario plays.
    const STAGES: usize = 2;
    /// Moves tried per movement segment.
    const TRIES: usize = 12;

    fn slugs() -> Vec<String> {
        let dir = cna_data::repo_root().join("vendor/cna/data/scenarios");
        let mut slugs: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let name = e.unwrap().file_name().into_string().unwrap();
                name.strip_suffix(".json").unwrap().to_owned()
            })
            .collect();
        slugs.sort();
        slugs
    }

    fn pick<T: Clone>(rng: &mut ChaCha8Rng, items: &[T]) -> Option<T> {
        if items.is_empty() {
            return None;
        }
        Some(items[(rng.next_u64() % items.len() as u64) as usize].clone())
    }

    /// The phasing player's stacks on the map: per hex, its combat units
    /// as one body, or one of them alone.
    fn bodies(state: &GameState, rng: &mut ChaCha8Rng) -> Vec<Vec<PieceId>> {
        let side = state.to_act().unwrap();
        let mut by_hex: BTreeMap<HexId, Vec<PieceId>> = BTreeMap::new();
        for p in state.pieces.values() {
            if p.side == side
                && p.kind == PieceKind::Combat
                && let Some(hex) = p.hex()
            {
                by_hex.entry(hex.clone()).or_default().push(p.id.clone());
            }
        }
        by_hex
            .into_values()
            .map(|ids| {
                if rng.next_u32() & 1 == 0 {
                    ids
                } else {
                    vec![pick(rng, &ids).unwrap()]
                }
            })
            .collect()
    }

    /// An answer to a prisoner shift (28.12): at random, and always one
    /// that serves where a hex is over 40 (28.14).
    fn shift_answer(
        data: &Data,
        state: &GameState,
        side: Side,
        points: u32,
        rng: &mut ChaCha8Rng,
    ) -> Order {
        let serves = |o: &Order| state.clone().apply(data, side, o.clone()).is_ok();
        let paths = state.shift_options(data, side);
        let shift = pick(rng, &paths)
            .filter(|_| rng.next_u32() & 1 == 0)
            .map(|path| Order::ShiftPrisoners {
                path,
                points: 1 + rng.next_u32() % points,
            });
        match shift {
            Some(o) if serves(&o) => o,
            _ if serves(&Order::Pass) => Order::Pass,
            _ => paths
                .into_iter()
                .flat_map(|path| {
                    (1..=points).rev().map(move |points| Order::ShiftPrisoners {
                        path: path.clone(),
                        points,
                    })
                })
                .find(serves)
                .expect("some shift serves"),
        }
    }

    /// Answers what the non-phasing player owes mid-move: ZOC at random
    /// (10.16); a reaction (8.5x), half the time, by one eligible unit
    /// to a hex `reachable` offers it, else declined. A reaction `apply`
    /// refuses is a disagreement, kept in `faults`, but for fuel: the
    /// reaction overlay quotes fuel nothing in range can pay, by design
    /// (`reach`'s `a_reaction_quotes_the_fuel_it_owes`).
    fn answer_pending(
        data: &Data,
        state: &mut GameState,
        rng: &mut ChaCha8Rng,
        faults: &mut Vec<String>,
    ) {
        while let Some(p) = state.pending.clone() {
            let side = p.side();
            let order = match p {
                Pending::ShiftPrisoners { points, .. } => {
                    shift_answer(data, state, side, points, rng)
                }
                Pending::ConvoyPlan { .. } => {
                    let turn = *state.logistics.sea.open.keys().next().expect("open");
                    let shipments = state.suggested_convoys(data, turn);
                    if rng.next_u32() & 3 == 0 {
                        Order::Pass
                    } else {
                        Order::PlanConvoys { turn, shipments }
                    }
                }
                Pending::DeclareZoc { hexes, .. } => Order::DeclareZoc {
                    exerting: hexes
                        .into_iter()
                        .filter(|_| rng.next_u32() & 1 == 0)
                        .collect(),
                },
                Pending::Reaction { eligible, .. } => {
                    let reactor = pick(rng, &eligible).filter(|_| rng.next_u32() & 1 == 0);
                    let reach = reactor.as_ref().and_then(|id| {
                        let reaches = state
                            .reachable(data, side, std::slice::from_ref(id), Purpose::React)
                            .ok()?;
                        pick(rng, &reaches)
                    });
                    match (reactor, reach) {
                        (Some(id), Some(r)) => {
                            let order = Order::React {
                                pieces: vec![id.clone()],
                                path: r.path.clone(),
                                fuel_from: None,
                            };
                            let mut trial = state.clone();
                            match trial.apply(data, side, order) {
                                Ok(_) => {
                                    *state = trial;
                                    continue;
                                }
                                Err(e) if e.case == "32.22" || e.case == "49.15" => Order::Pass,
                                Err(e) => {
                                    faults.push(format!(
                                        "{} {side}: reachable offers {id} a reaction to {} by {:?}, apply says {e:?}",
                                        state.clock, r.hex, r.path
                                    ));
                                    Order::Pass
                                }
                            }
                        }
                        _ => Order::Pass,
                    }
                }
                _ => return,
            };
            state.apply(data, side, order).unwrap();
        }
    }

    /// Plays the combat steps until reserve release opens: gun
    /// positions, barrages and force assignments at random from
    /// `sealed_options`, retreats before assault and forced retreats to
    /// hexes `reachable` offers (13.2x, 15.82, 10.36), and every assault
    /// assigned resolved. Whatever is offered and refused by `apply` is
    /// a disagreement, kept in `faults`.
    fn through_combat(
        data: &Data,
        state: &mut GameState,
        rng: &mut ChaCha8Rng,
        faults: &mut Vec<String>,
    ) {
        loop {
            match state.pending.clone() {
                Some(Pending::ForcedRetreat { side, pieces, .. }) => {
                    let reaches = state
                        .reachable(data, side, &pieces, Purpose::ForcedRetreat)
                        .unwrap_or_default();
                    if let Some(r) = pick(rng, &reaches) {
                        let order = Order::Retreat {
                            path: r.path.clone(),
                            fuel_from: None,
                        };
                        let what = format!("a retreat to {} by {:?}", r.hex, r.path);
                        if try_order(data, state, side, order, &what, faults) {
                            continue;
                        }
                    }
                }
                Some(Pending::RetreatBeforeAssault { side })
                    if rng.next_u32().is_multiple_of(3) =>
                {
                    let bodies = bodies(state, rng);
                    if let Some(pieces) = pick(rng, &bodies)
                        && let Ok(reaches) =
                            state.reachable(data, side, &pieces, Purpose::RetreatBeforeAssault)
                        && let Some(r) = pick(rng, &reaches)
                    {
                        let order = Order::RetreatBeforeAssault {
                            pieces: pieces.clone(),
                            path: r.path.clone(),
                            fuel_from: None,
                        };
                        // Like a reaction's, this overlay quotes fuel
                        // nothing in range may pay (32.22), by design.
                        let mut trial = state.clone();
                        match trial.apply(data, side, order) {
                            Ok(_) => {
                                *state = trial;
                                continue;
                            }
                            Err(e) if e.case == "32.22" || e.case == "49.15" => {}
                            Err(e) => faults.push(format!(
                                "{} {side}: offered {pieces:?} a retreat before assault to {} by {:?}, apply says {e:?}",
                                state.clock, r.hex, r.path
                            )),
                        }
                    }
                }
                Some(Pending::Sealed { .. }) => {
                    let side = state.to_act().unwrap();
                    let options = state.sealed_options(data, side).unwrap();
                    let (mut order, mut what) = sealed_answer(&options, rng);
                    // Ammunition is quoted unit by unit (32.21): units
                    // that each can pay may together drain the one supply
                    // unit in range. Drop the one refused and ask again;
                    // a unit refused alone is a disagreement.
                    loop {
                        match state.clone().apply(data, side, order.clone()) {
                            // Logistics Game: one role may cost more
                            // than another; withholding is always open.
                            Err(e)
                                if e.case == "50.15"
                                    && without_named(&order, &e.reason).is_none() =>
                            {
                                order = match order {
                                    Order::Barrage { .. } => Order::Barrage { fires: vec![] },
                                    _ => Order::AssignForces {
                                        assignments: vec![],
                                    },
                                };
                                what = format!("{order:?}");
                                break;
                            }
                            Err(e) if e.case == "32.21" || e.case == "50.15" => {
                                match without_named(&order, &e.reason) {
                                    Some(fewer) => {
                                        what = format!("{fewer:?}");
                                        order = fewer;
                                    }
                                    None => break,
                                }
                            }
                            _ => break,
                        }
                    }
                    if try_order(data, state, side, order, &what, faults) {
                        continue;
                    }
                }
                Some(Pending::ShiftPrisoners { side, points, .. }) => {
                    let order = shift_answer(data, state, side, points, rng);
                    if try_order(data, state, side, order, "a prisoner shift", faults) {
                        continue;
                    }
                }
                None => {
                    if let Some(target) = state.assaults_to_resolve().first().cloned() {
                        let side = state.to_act().unwrap();
                        let what = format!("the assault on {target}");
                        let order = Order::Assault { target };
                        if try_order(data, state, side, order, &what, faults) {
                            continue;
                        }
                    }
                }
                _ => {}
            }
            let before = state.log.len();
            drain_one(data, state);
            if state.log.len() == before {
                return;
            }
        }
    }

    /// Applies `order` if `apply` takes it; a refusal is a fault.
    fn try_order(
        data: &Data,
        state: &mut GameState,
        side: Side,
        order: Order,
        what: &str,
        faults: &mut Vec<String>,
    ) -> bool {
        let mut trial = state.clone();
        match trial.apply(data, side, order) {
            Ok(_) => {
                *state = trial;
                true
            }
            Err(e) => {
                faults.push(format!(
                    "{} {side}: offered {what}, apply says {e:?}",
                    state.clock
                ));
                false
            }
        }
    }

    /// `order` less the fire or assignment of the piece `reason` names,
    /// if others are left.
    fn without_named(order: &Order, reason: &str) -> Option<Order> {
        let named = |id: &PieceId| reason.starts_with(&format!("{id} "));
        match order {
            Order::Barrage { fires }
                if fires.len() > 1 && fires.iter().any(|f| named(&f.piece)) =>
            {
                Some(Order::Barrage {
                    fires: fires.iter().filter(|f| !named(&f.piece)).cloned().collect(),
                })
            }
            Order::AssignForces { assignments }
                if assignments.len() > 1 && assignments.iter().any(|a| named(&a.piece)) =>
            {
                Some(Order::AssignForces {
                    assignments: assignments
                        .iter()
                        .filter(|a| !named(&a.piece))
                        .cloned()
                        .collect(),
                })
            }
            _ => None,
        }
    }

    /// A random answer to a sealed step, built only from what
    /// `sealed_options` offers: each firer or committer half the time,
    /// at one random target with a random share of its points. Units
    /// whose ammunition nothing can pay are left out (32.21), and a
    /// back gun's target is never a hex-mate's (12.32).
    fn sealed_answer(options: &SealedOptions, rng: &mut ChaCha8Rng) -> (Order, String) {
        let coin = |rng: &mut ChaCha8Rng| rng.next_u32() & 1 == 0;
        let share =
            |rng: &mut ChaCha8Rng, points: u32| 1 + (rng.next_u64() % u64::from(points)) as u32;
        let order = match options {
            SealedOptions::GunPositions { guns } => Order::GunPositions {
                forward: guns
                    .iter()
                    .filter(|_| coin(rng))
                    .map(|g| g.piece.clone())
                    .collect(),
            },
            SealedOptions::Barrage { firers } => {
                let mut fires = Vec::new();
                // Options carry no hex, so a back gun's target is kept
                // from every other firer, not only its hex-mates.
                let (mut fired_at, mut back) = (BTreeSet::new(), BTreeSet::new());
                for f in firers {
                    if f.ammo_short || f.points == 0 || !coin(rng) {
                        continue;
                    }
                    let Some(target) = pick(rng, &f.targets) else {
                        continue;
                    };
                    if back.contains(&target) || (!f.forward && fired_at.contains(&target)) {
                        continue;
                    }
                    fired_at.insert(target.clone());
                    if !f.forward {
                        back.insert(target.clone());
                    }
                    let points = match f.ship_points.get(&target) {
                        Some(&n) => n,
                        None => share(rng, f.points),
                    };
                    fires.push(Fire {
                        piece: f.piece.clone(),
                        points,
                        target,
                    });
                }
                Order::Barrage { fires }
            }
            SealedOptions::AssignForces { phasing, units } => {
                let mut assignments = Vec::new();
                for u in units {
                    if u.points == 0 || !coin(rng) {
                        continue;
                    }
                    let mut a = Assignment {
                        piece: u.piece.clone(),
                        anti_armour: vec![],
                        close_assault: vec![],
                    };
                    let assault = share(rng, u.points);
                    let rest = u.points - assault;
                    if *phasing {
                        if !u.ammo_short
                            && let Some(target) = pick(rng, &u.close_assault_targets)
                        {
                            a.close_assault.push(Allocation {
                                target: Some(target),
                                points: assault,
                            });
                        }
                        if rest > 0
                            && let Some(target) = pick(rng, &u.anti_armour_targets)
                        {
                            a.anti_armour.push(Allocation {
                                target: Some(target),
                                points: rest,
                            });
                        }
                    } else {
                        a.close_assault.push(Allocation {
                            target: None,
                            points: assault,
                        });
                        if rest > 0 && u.anti_armour {
                            a.anti_armour.push(Allocation {
                                target: None,
                                points: rest,
                            });
                        }
                    }
                    if !a.close_assault.is_empty() || !a.anti_armour.is_empty() {
                        assignments.push(a);
                    }
                }
                Order::AssignForces { assignments }
            }
        };
        let what = format!("{order:?}");
        (order, what)
    }

    /// One answer of `drain_combat`'s, if a combat step is pending.
    fn drain_one(data: &Data, state: &mut GameState) {
        use crate::combat::SealedStep;
        let player = state.to_act().unwrap();
        let order = match &state.pending {
            Some(Pending::Sealed { step, .. }) => match step {
                SealedStep::GunPositions => Order::GunPositions { forward: vec![] },
                SealedStep::Barrage => Order::Barrage { fires: vec![] },
                SealedStep::AssignForces => Order::AssignForces {
                    assignments: vec![],
                },
            },
            Some(Pending::RetreatBeforeAssault { .. }) | Some(Pending::ForcedRetreat { .. }) => {
                Order::Pass
            }
            None if state.clock.segment == Some(Segment::CloseAssault) => Order::Pass,
            _ => return,
        };
        state
            .apply(data, player, order.clone())
            .unwrap_or_else(|e| panic!("{} {order:?}: {e:?}", state.clock));
    }

    /// One random move offered by `reachable`; a refusal by `apply` of a
    /// move it offered is a disagreement, returned as text.
    fn random_move(
        data: &Data,
        state: &mut GameState,
        rng: &mut ChaCha8Rng,
    ) -> Result<bool, String> {
        let side = state.to_act().unwrap();
        let bodies = bodies(state, rng);
        let Some(pieces) = pick(rng, &bodies) else {
            return Ok(false);
        };
        let Ok(reaches) = state.reachable(data, side, &pieces, Purpose::Move) else {
            return Ok(false);
        };
        // Half the time toward the enemy: a move that may be stopped by
        // a ZOC declaration or a reaction, where the rules are busiest.
        let contested: Vec<_> = reaches
            .iter()
            .filter(|r| r.may_be_interrupted || r.ends_in_zoc)
            .cloned()
            .collect();
        let pool = if !contested.is_empty() && rng.next_u32() & 1 == 0 {
            &contested
        } else {
            &reaches
        };
        let Some(reach) = pick(rng, pool) else {
            return Ok(false);
        };
        let order = Order::Move {
            pieces: pieces.clone(),
            path: reach.path.clone(),
            assault: false,
            fuel_from: None,
        };
        let mut trial = state.clone();
        if let Err(e) = trial.apply(data, side, order.clone()) {
            return Err(format!(
                "{} {side}: reachable offers {pieces:?} to {} by {:?}, apply says {e:?}",
                state.clock, reach.hex, reach.path
            ));
        }
        // A body over the ceiling (9.14) is legal mid-segment but would
        // hold up `EndSegment`; leave it out. An interrupted move stops
        // short, so the ceiling is checked where it stopped.
        let end = trial.pieces[&pieces[0]].hex().cloned();
        if end.is_some_and(|hex| trial.over_ceiling_at(data, &hex).is_some()) {
            return Ok(false);
        }
        *state = trial;
        Ok(true)
    }

    /// A random supply or truck order of the side to act: a transfer, a
    /// detachment, an attachment, a dump built or blown.
    /// A ship, shipping, harbour or rail order, legal or not.
    fn random_sea_and_rail(state: &GameState, rng: &mut ChaCha8Rng) -> Option<Order> {
        let ports: Vec<String> = [
            "tripoli",
            "benghazi",
            "tobruk",
            "bardia",
            "alexandria",
            "mersa-matruh",
        ]
        .map(String::from)
        .to_vec();
        let ships: Vec<String> = state.logistics.sea.ships.keys().cloned().collect();
        let pieces: Vec<PieceId> = state.pieces.keys().cloned().collect();
        let rail: Vec<HexId> = ["D3714", "E3613", "E3714"]
            .iter()
            .filter_map(|h| HexId::parse(h).ok())
            .collect();
        let supply = pick(rng, &crate::logistics::SUPPLIES)?;
        let points = 1 + (rng.next_u32() % 500);
        Some(match rng.next_u32() % 8 {
            0 => Order::LoadShip {
                ship: pick(rng, &ships)?,
                supply,
                points,
            },
            1 => Order::SailShip {
                ship: pick(rng, &ships)?,
                port: pick(rng, &ports)?,
            },
            2 => Order::UnloadShip {
                ship: pick(rng, &ships)?,
            },
            3 => Order::ShipSupplies {
                from: pick(rng, &ports)?,
                to: pick(rng, &ports)?,
                supply,
                points,
            },
            4 => Order::BlockPort {
                piece: pick(rng, &pieces)?,
            },
            5 => Order::ClearPort {
                piece: pick(rng, &pieces)?,
            },
            6 => Order::RailSupplies {
                from: pick(rng, &rail)?,
                to: pick(rng, &rail)?,
                supply,
                points,
            },
            _ => Order::RailWater,
        })
    }

    fn random_logistics(state: &GameState, rng: &mut ChaCha8Rng) -> Option<Order> {
        let side = state.to_act()?;
        if rng.next_u32() & 3 == 0 {
            return random_sea_and_rail(state, rng);
        }
        let own: Vec<_> = state
            .pieces
            .values()
            .filter(|p| p.side == side && (p.hex().is_some()))
            .collect();
        let ids: Vec<PieceId> = own.iter().map(|p| p.id.clone()).collect();
        let lots: Vec<PieceId> = ids
            .iter()
            .filter(|id| state.logistics.lots.contains_key(*id))
            .cloned()
            .collect();
        let first = pick(rng, &lots)?;
        let at = state.pieces[&first].location.clone();
        let here: Vec<PieceId> = own
            .iter()
            .filter(|p| p.location == at)
            .map(|p| p.id.clone())
            .collect();
        let others: Vec<PieceId> = here.iter().filter(|id| **id != first).cloned().collect();
        let other = pick(rng, &others).or_else(|| pick(rng, &here))?;
        // Mostly something that is there to move.
        let carried: Vec<_> = crate::logistics::SUPPLIES
            .into_iter()
            .filter(|s| state.logistics.lots[&first].cargo.get(*s) > 0)
            .collect();
        let supply = pick(rng, &carried).or_else(|| pick(rng, &crate::logistics::SUPPLIES))?;
        let n = |rng: &mut ChaCha8Rng, most: u32| (rng.next_u64() % u64::from(most + 1)) as u32;
        let lot = &state.logistics.lots[&first];
        if rng.next_u32() & 15 == 0 {
            return Some(Order::SetRations {
                pieces: vec![first.clone()],
                half: rng.next_u32() & 1 == 0,
            });
        }
        if rng.next_u32() & 7 == 0 {
            let piece = first.clone();
            return Some(match rng.next_u32() % 3 {
                0 => Order::DrawWater { piece },
                1 => Order::PoisonWell { piece },
                _ => Order::SweetenWell { piece },
            });
        }
        if let Some(hex) = state.logistics.wrecks.keys().next()
            && rng.next_u32() & 3 == 0
        {
            return Some(Order::RecoverTrucks {
                piece: other,
                hex: hex.clone(),
            });
        }
        Some(match rng.next_u64() % 6 {
            0 => Order::TransferSupply {
                from: Source::Trucks(first.clone()),
                to: other,
                supply,
                points: 1 + n(rng, lot.cargo.get(supply).min(40)),
            },
            1 => {
                let dumps: Vec<PieceId> = here
                    .iter()
                    .filter(|id| state.logistics.dumps.contains_key(*id))
                    .cloned()
                    .collect();
                Order::TransferSupply {
                    from: Source::Dump(pick(rng, &dumps).unwrap_or(other)),
                    to: first,
                    supply,
                    points: 1 + n(rng, 30),
                }
            }
            2 => Order::DetachTrucks {
                piece: first.clone(),
                trucks: TruckPoints {
                    light: n(rng, lot.trucks.light),
                    medium: n(rng, lot.trucks.medium),
                    heavy: n(rng, lot.trucks.heavy),
                },
                cargo: Default::default(),
            },
            3 => Order::AttachTrucks {
                convoy: first,
                piece: other,
            },
            4 => Order::BuildDump {
                piece: other,
                dummy: rng.next_u32() & 1 == 0,
            },
            _ => Order::BlowDump {
                piece: other,
                dump: pick(rng, &here)?,
                extra: (rng.next_u32() % 3) as u8,
            },
        })
    }

    /// Moves some of the phasing side's convoys where the overlay offers
    /// (53.21, 53.22); a move it offers and `apply` refuses is a fault.
    fn convoy_moves(data: &Data, state: &mut GameState, rng: &mut ChaCha8Rng) -> Vec<String> {
        let mut faults = Vec::new();
        for _ in 0..TRIES {
            if state.pending.is_some() {
                break;
            }
            let Some(side) = state.to_act() else { break };
            let convoys: Vec<PieceId> = state
                .pieces
                .values()
                .filter(|p| p.side == side && p.kind == PieceKind::Convoy && p.hex().is_some())
                .map(|p| p.id.clone())
                .collect();
            let Some(id) = pick(rng, &convoys) else { break };
            let pieces = vec![id];
            let Ok(reaches) = state.reachable(data, side, &pieces, Purpose::Move) else {
                continue;
            };
            let Some(reach) = pick(rng, &reaches) else {
                continue;
            };
            let order = Order::Move {
                pieces,
                path: reach.path.clone(),
                assault: false,
                fuel_from: None,
            };
            let what = format!("a convoy move to {} by {:?}", reach.hex, reach.path);
            try_order(data, state, side, order, &what, &mut faults);
        }
        faults
    }

    /// One of the building, raid, replacement and squadron orders on
    /// offer to the player to act, taken at random.
    fn random_offer(data: &Data, state: &GameState, rng: &mut ChaCha8Rng) -> Option<Order> {
        let side = state.to_act()?;
        let mut offers: Vec<Order> = Vec::new();
        offers.extend(
            state
                .building_options(data, side)
                .into_iter()
                .map(|o| Order::StartWork {
                    work: o.work,
                    hex: o.hex,
                    builders: o.builders,
                }),
        );
        offers.extend(
            state
                .raid_options(data, side)
                .into_iter()
                .map(|(piece, hex, target)| Order::Raid { piece, hex, target }),
        );
        offers.extend(state.squadron_moves(data, side).into_iter().filter_map(
            |(squadron, paths)| {
                let path = pick(rng, &paths)?;
                Some(Order::MoveSquadron {
                    squadron,
                    path,
                    tow: Vec::new(),
                })
            },
        ));
        offers.extend(
            state
                .squadron_repairs(data, side)
                .into_iter()
                .map(|(squadron, weapon, _)| Order::SquadronRepair { squadron, weapon }),
        );
        pick(rng, &offers)
    }

    /// Plays `STAGES` OpStages (`CNA_SOAK_STAGES` for more) from set-up: random moves in each
    /// movement segment, every other answer as `pass_stage` gives it.
    fn soak(data: &Data, seed: u64) -> (GameState, Vec<String>) {
        let stages = std::env::var("CNA_SOAK_STAGES").map_or(STAGES, |s| s.parse().unwrap());
        soak_with(data, seed, Modules::ALL, stages, |_| {})
    }

    /// `soak` with the modules given, `prepare` run once set-up is done,
    /// and the books of any supplies kept checked after every answer.
    fn soak_with(
        data: &Data,
        seed: u64,
        modules: Modules,
        stages: usize,
        prepare: fn(&mut GameState),
    ) -> (GameState, Vec<String>) {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let mut state = GameState::with_modules(data, seed, modules).unwrap();
        auto_place(data, &mut state);
        prepare(&mut state);
        let mut faults = Vec::new();
        for _ in 0..stages {
            let (gt, stage) = (state.clock.game_turn, state.clock.stage);
            while !state.is_over() && (state.clock.game_turn, state.clock.stage) == (gt, stage) {
                state.check_logistics(data).unwrap();
                let player = state.to_act().unwrap();
                if state.clock.phase == Phase::MovementCombat
                    && state.clock.segment == Some(Segment::Movement)
                    && state.pending.is_none()
                {
                    for _ in 0..TRIES {
                        if let Err(f) = random_move(data, &mut state, &mut rng) {
                            faults.push(f);
                        }
                        answer_pending(data, &mut state, &mut rng, &mut faults);
                    }
                    if let Some(order) = random_offer(data, &state, &mut rng) {
                        state.apply(data, player, order).unwrap();
                        answer_pending(data, &mut state, &mut rng, &mut faults);
                    }
                    state.apply(data, player, Order::EndSegment).unwrap();
                    through_combat(data, &mut state, &mut rng, &mut faults);
                    continue;
                }
                if state.pending.is_none()
                    && state.clock.phase != Phase::MovementCombat
                    && let Some(order) = random_offer(data, &state, &mut rng)
                {
                    // An offer may be stale by the time it is taken up,
                    // but a refusal changes nothing.
                    let before = state.clone();
                    if let Err(e) = state.apply(data, player, order.clone()) {
                        assert_eq!(state, before, "{order:?} refused but changed: {e}");
                    }
                    state.check_logistics(data).unwrap();
                }
                if modules.logistics_game
                    && state.pending.is_none()
                    && matches!(
                        state.clock.phase,
                        Phase::Organisation | Phase::TruckConvoy | Phase::Rail
                    )
                {
                    for _ in 0..TRIES {
                        // Refusals are expected: these are random.
                        let order = random_logistics(&state, &mut rng);
                        if let Some(order) = order {
                            let before = state.clone();
                            if state.apply(data, player, order.clone()).is_err() {
                                assert_eq!(state, before, "{order:?} refused but changed");
                            }
                            state.check_logistics(data).unwrap();
                        }
                    }
                    if state.clock.phase == Phase::TruckConvoy {
                        for f in convoy_moves(data, &mut state, &mut rng) {
                            faults.push(f);
                        }
                        answer_pending(data, &mut state, &mut rng, &mut faults);
                    }
                }
                // Random orders in the air, the Air Game's steps.
                if matches!(state.pending, Some(Pending::Air { .. })) {
                    crate::air::tests::step(&mut state, &mut rng);
                    continue;
                }
                let order = match &state.pending {
                    Some(Pending::DeclareZoc { .. }) => Order::DeclareZoc { exerting: vec![] },
                    Some(Pending::ShiftPrisoners { points, .. }) => {
                        shift_answer(data, &state, player, *points, &mut rng)
                    }
                    Some(Pending::PlaceArrivals { .. }) => first_arrival(data, &state),
                    Some(Pending::ConvoyPlan { .. }) => {
                        let turn = *state.logistics.sea.open.keys().next().expect("open");
                        let shipments = state.suggested_convoys(data, turn);
                        Order::PlanConvoys { turn, shipments }
                    }
                    _ if state.clock.phase == Phase::InitiativeDeclaration => {
                        Order::DeclareInitiative { player_a: player }
                    }
                    _ => Order::Pass,
                };
                state
                    .apply(data, player, order.clone())
                    .unwrap_or_else(|e| panic!("{} {order:?}: {e:?}", state.clock));
            }
        }
        (state, faults)
    }

    /// Seed 7; `CNA_SOAK_SEED` for another.
    #[test]
    fn every_scenario_takes_random_offered_moves_and_replays() {
        let mut failed = Vec::new();
        for slug in slugs() {
            let data = Data::load(&slug).unwrap();
            let run = std::panic::catch_unwind(|| {
                let seed = std::env::var("CNA_SOAK_SEED").map_or(7, |s| s.parse().unwrap());
                let (live, faults) = soak(&data, seed);
                let moves = live
                    .log
                    .iter()
                    .filter(|o| matches!(o.order, Order::Move { .. }))
                    .count();
                let reactions = live
                    .log
                    .iter()
                    .filter(|o| matches!(o.order, Order::React { .. }))
                    .count();
                let fires: usize = live
                    .log
                    .iter()
                    .map(|o| match &o.order {
                        Order::Barrage { fires } => fires.len(),
                        _ => 0,
                    })
                    .sum();
                let assaults = live
                    .log
                    .iter()
                    .filter(|o| matches!(o.order, Order::Assault { .. }))
                    .count();
                let saved = GameState::from_json(&live.to_json().unwrap(), &data).unwrap();
                assert_eq!(saved, live, "{slug}: the save does not round-trip");
                let replayed = replay(&data, &live.to_log()).unwrap();
                assert_eq!(replayed, live, "{slug}: the log does not replay");
                (moves, reactions, fires, assaults, faults)
            });
            match run {
                Ok((moves, reactions, fires, assaults, faults)) => {
                    eprintln!(
                        "{slug}: {moves} moves, {reactions} reactions, {fires} fires, \
                         {assaults} assaults, {} faults",
                        faults.len()
                    );
                    for f in faults.iter().take(5) {
                        eprintln!("  {f}");
                    }
                    if moves == 0 || !faults.is_empty() {
                        failed.push(slug);
                    }
                }
                Err(_) => failed.push(slug),
            }
        }
        assert!(failed.is_empty(), "{failed:?}");
    }

    fn logistics_data() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    /// Every point of supply is held, spent, lost or captured, and the
    /// overlays agree with `apply`, over random play (49–51).
    #[test]
    fn the_logistics_game_keeps_its_books_and_replays() {
        let data = logistics_data();
        let stages = std::env::var("CNA_SOAK_STAGES").map_or(4, |s| s.parse().unwrap());
        let (mut moves, mut spent) = (0, 0);
        let mut done: BTreeMap<&str, usize> = BTreeMap::new();
        for seed in [7, 11, 19] {
            let (live, faults) = soak_with(&data, seed, Modules::LOGISTICS, stages, |_| {});
            assert!(
                faults.is_empty(),
                "seed {seed}: {:?}",
                &faults[..faults.len().min(5)]
            );
            live.check_invariants(&data).unwrap();
            let saved = GameState::from_json(&live.to_json().unwrap(), &data).unwrap();
            assert_eq!(saved, live, "seed {seed}: the save does not round-trip");
            assert_eq!(replay(&data, &live.to_log()).unwrap(), live, "seed {seed}");
            moves += live
                .log
                .iter()
                .filter(|o| matches!(o.order, Order::Move { .. }))
                .count();
            for o in &live.log {
                let kind = match &o.order {
                    Order::TransferSupply { .. } => "transfer",
                    Order::DetachTrucks { .. } => "detach",
                    Order::AttachTrucks { .. } => "attach",
                    Order::BuildDump { .. } => "build",
                    Order::BlowDump { .. } => "blow",
                    Order::Move { pieces, .. }
                        if live
                            .pieces
                            .get(&pieces[0])
                            .is_some_and(|p| p.kind == PieceKind::Convoy) =>
                    {
                        "convoy move"
                    }
                    _ => continue,
                };
                *done.entry(kind).or_default() += 1;
            }
            spent += live
                .logistics
                .ledger
                .values()
                .map(|l| l.spent.fuel + l.spent.ammo)
                .sum::<u32>();
        }
        assert!(moves > 0 && spent > 0, "{moves} moves, {spent} spent");
        eprintln!("{done:?}");
        for kind in ["transfer", "detach", "build", "convoy move"] {
            assert!(done.contains_key(kind), "no {kind} was played: {done:?}");
        }
    }

    /// The Air and Logistics Games together, random on the ground and in
    /// the air: the books and the air records stay whole (38.x, 49-51).
    #[test]
    fn the_air_and_logistics_games_keep_their_books_together_33_0_48_0() {
        let data = logistics_data();
        let stages = std::env::var("CNA_SOAK_STAGES").map_or(4, |s| s.parse().unwrap());
        let mut modules = Modules::LOGISTICS;
        modules.air_game = true;
        for seed in [7, 11] {
            let (live, faults) = soak_with(&data, seed, modules, stages, |_| {});
            assert!(
                faults.is_empty(),
                "seed {seed}: {:?}",
                &faults[..faults.len().min(5)]
            );
            live.check_invariants(&data).unwrap();
            live.check_logistics(&data).unwrap();
            live.air_check().unwrap();
            let saved = GameState::from_json(&live.to_json().unwrap(), &data).unwrap();
            assert_eq!(saved, live, "seed {seed}: the save does not round-trip");
            assert_eq!(replay(&data, &live.to_log()).unwrap(), live, "seed {seed}");
        }
    }

    /// With every tank, pouch, truck and dump empty, each player still
    /// always has a legal order (49.15, 50.12).
    #[test]
    fn empty_stocks_never_lock_the_logistics_game() {
        let data = logistics_data();
        let (live, faults) = soak_with(&data, 7, Modules::LOGISTICS, 4, |state| {
            for side in [Side::Axis, Side::Cw] {
                let held = state.supply_held(side);
                state
                    .logistics
                    .ledger
                    .entry(side)
                    .or_default()
                    .lost
                    .add(held);
            }
            for h in state.logistics.held.values_mut() {
                *h = Default::default();
            }
            for l in state.logistics.lots.values_mut() {
                l.cargo = Default::default();
            }
            for d in state.logistics.dumps.values_mut() {
                *d = Default::default();
            }
        });
        assert!(faults.is_empty(), "{:?}", &faults[..faults.len().min(5)]);
        live.check_invariants(&data).unwrap();
    }
}
