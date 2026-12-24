//! Retreats: before assault (SPI 13.x) and forced (15.82, 10.36).

use super::RetreatReason;
use super::losses::Share;
use super::strength::Kind;
use crate::clock::Segment;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId};
use crate::reach::Purpose;
use crate::state::GameState;
use crate::state::Pending;
use crate::zoc::Zoc;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_rules::close_assault::may_buy_out;

/// The DP a must-attack retreat adds (10.36).
const MUST_ATTACK_DP: u32 = 3;

impl GameState {
    /// `Order::RetreatBeforeAssault` (13.2x): ordinary voluntary movement
    /// by an unpinned, uncollapsed non-phasing stack, paid in the enemy
    /// half; a stack not adjacent to an enemy combat unit may spend at
    /// most 4 CP or move one hex (13.22). Any direction (R-010).
    pub(crate) fn retreat_before_assault(
        &mut self,
        data: &Data,
        player: Side,
        pieces: &[PieceId],
        path: &[HexId],
        fuel_from: Option<&PieceId>,
    ) -> Result<Vec<Event>, Illegal> {
        let pieces = &self.carried(pieces)?;
        let from = self.retreating_stack(player, pieces)?;
        let plan = self.plan_with(data, pieces, &from, path, Purpose::RetreatBeforeAssault)?;
        if let Some((before, _)) = &plan.interrupt {
            return Err(Illegal::new(
                "13.2x",
                format!("{before}: an undeclared enemy ZOC on a retreat path is not supported"),
            ));
        }
        let break_off = Self::break_off_cost;
        let mut total: Cp = plan.steps.iter().map(|(_, c)| *c).sum();
        if plan.break_off {
            total += pieces
                .iter()
                .map(|id| break_off(&self.pieces[id]))
                .max()
                .unwrap_or(Cp::ZERO);
        }
        let adjacent = self.next_to_enemy_combat_unit(data, &from, player);
        if !adjacent && plan.steps.len() > 1 && total > Cp::whole(4) {
            return Err(Illegal::new(
                "13.22",
                format!(
                    "{} is not adjacent to an enemy combat unit: it may spend 4 CP or move one hex, not {total} over {} hexes",
                    pieces[0],
                    plan.steps.len()
                ),
            ));
        }
        // A land move: it pays its fuel, or is not made (32.22, R-120).
        let payments = self.plan_fuel(data, pieces, total, fuel_from)?;
        let mut events = Vec::new();
        self.spend_fuel(data, total, payments, &mut events);
        if plan.break_off {
            for id in pieces {
                let cost = break_off(&self.pieces[id]);
                if cost > Cp::ZERO {
                    events.push(Event::ContactBroken {
                        piece: id.clone(),
                        cost,
                    });
                    self.charge(id, cost, true, &mut events);
                }
                let p = self.pieces.get_mut(id).expect("checked");
                p.contact = false;
                p.engaged = false;
            }
        }
        let mut at = from.clone();
        let storm =
            crate::breakdown::mostly_in_sandstorm(self, plan.steps.iter().map(|(h, c)| (h, *c)));
        for (to, cost) in plan.steps {
            for id in pieces {
                self.pieces.get_mut(id).expect("checked").location = Location::Hex(to.clone());
            }
            self.collect_breakdown(data, pieces, &at, &to, &mut events);
            events.push(Event::Moved {
                pieces: pieces.to_vec(),
                from: at,
                to: to.clone(),
                cost,
            });
            for id in pieces {
                self.charge(id, cost, true, &mut events);
            }
            self.capture_supply_entered(pieces, &to, &mut events);
            at = to;
        }
        // It stops: a breakdown check (21.2x).
        self.check_breakdown(data, pieces, storm, &from, &mut events);
        if at != from {
            self.release_contact_around(data, &from, player);
        }
        self.combat.retreated.extend(pieces.iter().cloned());
        events.push(Event::RetreatedBeforeAssault {
            pieces: pieces.to_vec(),
            to: at,
        });
        Ok(events)
    }

    /// The hex a stack that would retreat before assault stands on,
    /// after the checks of 13.2x that need no path: the player's stack,
    /// able to move, nobody pinned (12.44), retreated already (13.28) or
    /// collapsed (13.1).
    pub(crate) fn retreating_stack(
        &self,
        player: Side,
        pieces: &[PieceId],
    ) -> Result<HexId, Illegal> {
        let from = self.moving_stack(player, pieces, false)?;
        for id in pieces {
            let p = &self.pieces[id];
            if self.combat.pinned.contains(id) {
                return Err(Illegal::new("12.44", format!("{id} is pinned")));
            }
            if self.combat.retreated.contains(id) {
                return Err(Illegal::new(
                    "13.28",
                    format!("{id} has retreated before assault this segment"),
                ));
            }
            if p.cohesion.collapsed(&self.ruleset) {
                return Err(Illegal::new(
                    "13.1",
                    format!("{id} has collapsed: it cannot move"),
                ));
            }
        }
        Ok(from)
    }

    /// Whether `hex` is next to an enemy combat unit of `player`'s
    /// (13.22's test).
    pub(crate) fn next_to_enemy_combat_unit(&self, data: &Data, hex: &HexId, player: Side) -> bool {
        data.map.neighbours(hex).iter().any(|n| {
            self.pieces
                .values()
                .any(|q| q.side != player && self.is_combatant(q) && q.hex() == Some(n))
        })
    }

    /// Whether a forced retreat from `start` has a path at all (R-012):
    /// an empty neighbour free of enemy ZOC.
    pub(crate) fn retreat_path_exists(&self, data: &Data, start: &HexId, side: Side) -> bool {
        data.map.neighbours(start).iter().any(|n| {
            data.in_play(n)
                && !self
                    .pieces
                    .values()
                    .any(|q| q.kind.holds_ground() && q.hex() == Some(n))
                && self.zoc_at(data, n, side) == Zoc::Clear
        })
    }

    /// Hexes from `a` to `b`, up to `limit`; `limit + 1` beyond it.
    pub(crate) fn distance(data: &Data, a: &HexId, b: &HexId, limit: u32) -> u32 {
        data.map.distance(a, b, limit).unwrap_or(limit + 1)
    }

    /// How many hexes short a forced retreat from `start` ending on `end`
    /// is. The retreat must end *n* hexes from the enemy and, under
    /// `full_retreat`, lie *n* from where it began (15.82, 10.36). Under
    /// `land_combat` a retreat of one hex (15.82, 15.34) still has to
    /// leave the adjacent hex it starts on, and units in a major city,
    /// or retreating into one, ignore the rest of a combat result.
    pub(crate) fn retreat_shortfall(
        &self,
        data: &Data,
        reason: RetreatReason,
        hexes: u32,
        from: &[HexId],
        start: &HexId,
        end: &HexId,
    ) -> u32 {
        let combat_result = matches!(
            reason,
            RetreatReason::AssaultResult | RetreatReason::Withheld
        );
        if self.modules.land_combat && combat_result && super::terrain::city_level(data, end) > 0 {
            return 0;
        }
        let further =
            self.modules.land_combat && (combat_result || reason == RetreatReason::Terrain);
        // Standing adjacent is already one hex off: it is no retreat.
        let needed = if further { hexes.max(2) } else { hexes };
        let reached = from
            .iter()
            .map(|f| Self::distance(data, f, end, needed))
            .min()
            .unwrap_or(needed);
        let mut short = needed.saturating_sub(reached);
        // It moves the hexes as well: net of any wandering (15.82).
        if self.modules.full_retreat {
            short = short.max(hexes.saturating_sub(Self::distance(data, start, end, hexes)));
        }
        short.min(hexes)
    }

    /// `Order::Retreat` or `Pass` while a forced retreat is pending
    /// (15.82, 15.29, 10.36): the stack walks `path` as a move that may
    /// leave an enemy ZOC, ending at least the ordered hexes from every
    /// hex that forced it; each hex short costs 10 % of its raw points
    /// where the ruleset lets it stand (R-012). A must-attack retreat
    /// may not stop short; with no path the stack surrenders. It is paid
    /// from the CP the unit has left, the rest is forfeited without DP,
    /// and 3 DP follow (R-118).
    pub(crate) fn forced_retreat(
        &mut self,
        data: &Data,
        player: Side,
        path: Option<&[HexId]>,
        fuel_from: Option<&PieceId>,
    ) -> Result<Vec<Event>, Illegal> {
        let Some(Pending::ForcedRetreat {
            side,
            pieces,
            hexes,
            from,
            reason,
            raw,
            overrun,
        }) = self.pending.clone()
        else {
            return Err(Illegal::new("15.82", "no retreat is pending"));
        };
        if player != side {
            return Err(Illegal::new(
                "15.82",
                format!("{side} retreats, not {player}"),
            ));
        }
        let pieces: Vec<PieceId> = pieces
            .into_iter()
            .filter(|id| self.pieces[id].hex().is_some())
            .collect();
        let mut events = Vec::new();
        let Some(start) = pieces.first().and_then(|id| self.pieces[id].hex().cloned()) else {
            self.pending = None;
            return Ok(events);
        };
        // 10.36: a must-attack stack surrenders only when every route is
        // forced into enemy ZOC, so it may not pass while one is open.
        // A stack without the fuel any full retreat owes has no way out
        // (R-120): none at all, or only the stage's first and not what
        // going past its CPA adds (32.22). `reachable` offers only the
        // retreats it can pay.
        // Asked only of a stack that stands: one given a path pays for
        // that path or is refused.
        // and only where it decides something: a must-attack stack, or
        // abstract supply under an R-012 that forbids standing.
        // 15.34's retreat stands or falls as 10.36's does.
        let must = matches!(reason, RetreatReason::MustAttack | RetreatReason::Terrain);
        let asks = must || (self.modules.abstract_supply && !may_buy_out(&self.ruleset, true));
        let offered = match path {
            None if asks => Some(self.reachable(data, side, &pieces, Purpose::ForcedRetreat)),
            _ => None,
        };
        let unfuelled = self.unfuelled(data, &pieces)
            || (self.modules.abstract_supply
                && offered
                    .as_ref()
                    .and_then(|o| o.as_ref().ok())
                    .is_some_and(|o| o.iter().all(|r| r.short > 0))
                && self.retreat_path_exists(data, &start, side));
        if must
            && !unfuelled
            && let Some(offered) = offered
            && !offered?.is_empty()
        {
            return Err(Illegal::new(
                "10.36",
                format!(
                    "a must-attack stack surrenders only with no way out; it can retreat {hexes} hexes"
                ),
            ));
        }
        let phasing = self.phasing() == Some(side);
        let (end, plan) = match path {
            Some(path) => {
                let plan = self.plan_with(data, &pieces, &start, path, Purpose::ForcedRetreat)?;
                if let Some((before, _)) = &plan.interrupt {
                    return Err(match reason {
                        RetreatReason::MustAttack | RetreatReason::Terrain => Illegal::new(
                            "10.36",
                            format!(
                                "{before}: a must-attack retreat may not pass through enemy ZOC"
                            ),
                        ),
                        _ => Illegal::new(
                            "15.82",
                            format!(
                                "{before}: an undeclared enemy ZOC on a retreat path is not supported"
                            ),
                        ),
                    });
                }
                (
                    plan.steps
                        .last()
                        .map(|(h, _)| h.clone())
                        .unwrap_or(start.clone()),
                    Some(plan),
                )
            }
            None => (start.clone(), None),
        };
        let short = self.retreat_shortfall(data, reason, hexes, &from, &start, &end);
        if short > 0 {
            match reason {
                RetreatReason::MustAttack | RetreatReason::Terrain => {
                    if path.is_some() {
                        return Err(Illegal::new(
                            "10.36",
                            format!("a must-attack retreat goes the full {hexes} hexes"),
                        ));
                    }
                }
                // Short of safety he is captured below (R-140).
                RetreatReason::RommelAlone => {}
                // One that cannot pay its fuel stands and pays whatever
                // R-012 says (R-120).
                _ if unfuelled => {}
                _ => {
                    let path_exists = self.retreat_path_exists(data, &start, side);
                    let none_whole = self.modules.full_retreat
                        && !may_buy_out(&self.ruleset, path_exists)
                        && self
                            .reachable(data, side, &pieces, Purpose::ForcedRetreat)
                            .map_or(true, |o| o.iter().all(|r| r.short > 0));
                    if !none_whole && !may_buy_out(&self.ruleset, path_exists) {
                        return Err(Illegal::new(
                            "15.82",
                            format!("the stack must retreat the full {hexes} hexes (R-012)"),
                        ));
                    }
                }
            }
        }
        // A land move: it pays its fuel, or is not made (32.22, R-120).
        let payments = match &plan {
            Some(plan) => {
                let mut total: Cp = plan.steps.iter().map(|(_, c)| *c).sum();
                if plan.break_off {
                    total += pieces
                        .iter()
                        .map(|id| Self::break_off_cost(&self.pieces[id]))
                        .max()
                        .unwrap_or(Cp::ZERO);
                }
                Some((total, self.plan_fuel(data, &pieces, total, fuel_from)?))
            }
            None => None,
        };
        if let Some(plan) = plan {
            if let Some((total, payments)) = payments {
                self.spend_fuel(data, total, payments, &mut events);
            }
            if plan.break_off {
                self.pay_break_off(&pieces, !phasing, &mut events);
            }
            for id in &pieces {
                let p = self.pieces.get_mut(id).expect("checked");
                p.contact = false;
                p.engaged = false;
            }
            let mut at = start.clone();
            let storm = crate::breakdown::mostly_in_sandstorm(
                self,
                plan.steps.iter().map(|(h, c)| (h, *c)),
            );
            for (to, cost) in plan.steps {
                for id in &pieces {
                    self.pieces.get_mut(id).expect("checked").location = Location::Hex(to.clone());
                }
                self.collect_breakdown(data, &pieces, &at, &to, &mut events);
                events.push(Event::Moved {
                    pieces: pieces.clone(),
                    from: at,
                    to: to.clone(),
                    cost,
                });
                for id in &pieces {
                    self.charge(id, cost, !phasing, &mut events);
                }
                self.capture_supply_entered(&pieces, &to, &mut events);
                at = to;
            }
            self.check_breakdown(data, &pieces, storm, &start, &mut events);
            if at != start {
                self.release_contact_around(data, &start, side);
            }
        }
        self.pending = None;
        if reason == RetreatReason::MustAttack && short == 0 {
            self.forfeit_cp_and_disorganise(&pieces, &mut events);
        }
        if short > 0 {
            if must {
                let toe: Vec<(PieceId, u32)> = pieces
                    .iter()
                    .map(|id| (id.clone(), self.pieces[id].toe))
                    .collect();
                let prisoners = self.prisoner_points(data, &pieces);
                let spoils = self.spoils(data, &pieces);
                for (id, n) in toe {
                    self.take_loss(&id, n, &mut events);
                }
                events.push(Event::Surrendered {
                    pieces: pieces.clone(),
                });
                // No captor stands by: they wait where they stood (a
                // must-attack stack short of its retreat never moved).
                self.capture_prisoners(data, side.other(), &start, prisoners, &mut events);
                self.capture_spoils(side.other(), &start, spoils, &mut events);
            } else if reason != RetreatReason::RommelAlone {
                events.push(Event::RetreatBoughtOut {
                    pieces: pieces.clone(),
                    short,
                });
                // The defender's loss rounds down, or up in an overrun
                // (15.83).
                let raw_pct = raw * 10 * short;
                let lost = if overrun {
                    raw_pct.div_ceil(100)
                } else {
                    raw_pct / 100
                };
                let paren_ok = !self.plain_in_hex(data, &start, Kind::Defence);
                let mut shares: Vec<Share> = pieces
                    .iter()
                    .map(|id| Share {
                        piece: id.clone(),
                        points: self.pieces[id].toe,
                    })
                    .collect();
                self.absorb(
                    data,
                    &mut shares,
                    |p| p.per_point(Kind::Defence, paren_ok),
                    lost,
                    &mut events,
                );
            }
        }
        // R-140: he goes on until he is safe, or is taken where he stops.
        if reason == RetreatReason::RommelAlone {
            self.capture_lone_rommel(data, &[], &mut events);
        }
        if must && !self.end_close_assault(data, &mut events) {
            self.open_step(data, Segment::ReserveRelease, &mut events);
        }
        Ok(events)
    }

    /// 10.36 after the retreat is walked (R-118): all the unit's CP are
    /// played, so what is left under its CPA is forfeited, earning no
    /// DP for the difference; then 3 DP whatever the retreat cost.
    fn forfeit_cp_and_disorganise(&mut self, pieces: &[PieceId], events: &mut Vec<Event>) {
        for id in pieces {
            let cpa = Cp::whole(self.cpa(&self.pieces[id]).unwrap_or(0));
            let p = self.pieces.get_mut(id).expect("checked");
            p.cp_spent = p.cp_spent.max(cpa);
            p.cohesion.earn_dp(MUST_ATTACK_DP);
            events.push(Event::Disorganised {
                piece: id.clone(),
                dp: MUST_ATTACK_DP,
                level: p.cohesion.level,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::segment::test_support::at_sollum;
    use crate::combat::RetreatReason;
    use crate::data::Data;
    use crate::event::Event;
    use crate::movement::test_support::{hex, pid};
    use crate::order::Order;
    use crate::piece::PieceId;
    use crate::state::{GameState, Pending};
    use cna_data::cp::Cp;
    use cna_data::scenario::Side;

    /// The step open, the Axis to answer.
    fn retreating(data: &Data) -> GameState {
        let mut state = at_sollum(data);
        for (side, order) in [
            (Side::Cw, Order::GunPositions { forward: vec![] }),
            (Side::Axis, Order::GunPositions { forward: vec![] }),
            (Side::Cw, Order::Barrage { fires: vec![] }),
            (Side::Axis, Order::Barrage { fires: vec![] }),
        ] {
            state.apply(data, side, order).unwrap();
        }
        assert_eq!(
            state.pending,
            Some(Pending::RetreatBeforeAssault { side: Side::Axis })
        );
        state
    }

    fn retreat(pieces: &[&str], path: &[&str]) -> Order {
        Order::RetreatBeforeAssault {
            pieces: pieces.iter().map(|p| pid(p)).collect(),
            path: path.iter().map(|h| hex(h)).collect(),
            fuel_from: None,
        }
    }

    #[test]
    fn a_retreat_collects_breakdown_points_and_checks_where_it_stops_21_2x() {
        use crate::event::Event;
        let data = Data::load("grazianis-offensive").unwrap();
        let mut state = retreating(&data);
        state.modules.breakdown = true;
        // The L3s stand with the Libyans at C4020, already at 100 points.
        let tanks = pid("unit:it:lxl-tank-bn");
        state.stand_alone(&tanks);
        let p = state.pieces.get_mut(&tanks).unwrap();
        p.location = crate::piece::Location::Hex(hex("C4020"));
        p.breakdown_halves = 200;
        let away = data
            .map
            .neighbours(&hex("C4020"))
            .into_iter()
            .find(|n| {
                !data.map.adjacent(n, &hex("C4021"))
                    && !state.pieces.values().any(|p| p.hex() == Some(n))
            })
            .unwrap();
        let events = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:lxl-tank-bn"], &[away.as_str()]),
            )
            .unwrap();
        assert!(state.pieces[&tanks].breakdown_halves > 200);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::BrokeDown { piece, .. } if *piece == tanks))
        );
    }

    #[test]
    fn an_adjacent_unit_pulls_back_in_the_enemy_half_unless_pinned() {
        let data = Data::load("grazianis-offensive").unwrap();
        let mut state = retreating(&data);
        let bn = pid("unit:it:viii-libyan-bn");
        // A neighbour of C4020 out of reach of C4021, and empty.
        let away = data
            .map
            .neighbours(&hex("C4020"))
            .into_iter()
            .find(|n| {
                !data.map.adjacent(n, &hex("C4021"))
                    && !state.pieces.values().any(|p| p.hex() == Some(n))
            })
            .unwrap();
        state.combat.pinned.insert(bn.clone());
        state.stand_alone(&bn);
        let err = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:viii-libyan-bn"], &[away.as_str()]),
            )
            .unwrap_err();
        assert_eq!(err.case, "12.44");
        state.combat.pinned.clear();
        let events = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:viii-libyan-bn"], &[away.as_str()]),
            )
            .unwrap();
        assert_eq!(state.pieces[&bn].hex(), Some(&away));
        assert!(state.pieces[&bn].cp_enemy_half > Cp::ZERO);
        assert_eq!(state.pieces[&bn].cp_enemy_half, state.pieces[&bn].cp_spent);
        assert!(state.combat.retreated.contains(&bn));
        assert_eq!(
            events.last(),
            Some(&Event::RetreatedBeforeAssault {
                pieces: vec![bn.clone()],
                to: away.clone(),
            })
        );
        // Once a segment; the step stays open for others.
        let err = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:viii-libyan-bn"], &[away.as_str()]),
            )
            .unwrap_err();
        assert_eq!(err.case, "13.28");
        assert_eq!(
            state.pending,
            Some(Pending::RetreatBeforeAssault { side: Side::Axis })
        );
        // Not the Commonwealth's turn to move.
        let err = state
            .apply(&data, Side::Cw, retreat(&["unit:cw:1-krrc"], &["C4022"]))
            .unwrap_err();
        assert_ne!(err.case, "");
    }

    #[test]
    fn a_unit_away_from_the_enemy_has_four_cp_or_one_hex() {
        let data = Data::load("grazianis-offensive").unwrap();
        let mut state = retreating(&data);
        let bn = pid("unit:it:xvii-libyan-bn");
        state.stand_alone(&bn);
        assert_eq!(state.pieces[&bn].hex(), Some(&hex("C3617")));
        // Walk away from the enemy: three hexes west along row 36, 2 CP each.
        let path3 = ["C3616", "C3615", "C3614"];
        let err = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:xvii-libyan-bn"], &path3),
            )
            .unwrap_err();
        assert_eq!(err.case, "13.22");
        state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:xvii-libyan-bn"], &path3[..1]),
            )
            .unwrap();
        assert_eq!(state.pieces[&bn].hex(), Some(&hex("C3616")));
    }

    /// 15.83: the stand-and-pay loss rounds down like any defender loss,
    /// except in an overrun, where every defender loss rounds up. One
    /// hex short of two at 42 raw is 4.2: 4 raw, or 5 overrun.
    #[test]
    fn a_bought_out_retreat_rounds_up_only_in_an_overrun() {
        let data = Data::load("grazianis-offensive").unwrap();
        for (overrun, lost) in [(false, 4), (true, 5)] {
            let mut state = retreating(&data);
            let pieces: Vec<PieceId> = state
                .pieces
                .values()
                .filter(|p| p.hex() == Some(&hex("C4020")))
                .map(|p| p.id.clone())
                .collect();
            let before: u32 = pieces.iter().map(|id| state.pieces[id].toe).sum();
            state.pending = Some(Pending::ForcedRetreat {
                side: Side::Axis,
                pieces: pieces.clone(),
                hexes: 2,
                from: vec![hex("C4021")],
                reason: RetreatReason::AssaultResult,
                raw: 42,
                overrun,
            });
            let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
            assert!(events.contains(&Event::RetreatBoughtOut {
                pieces: pieces.clone(),
                short: 1,
            }));
            let after: u32 = pieces.iter().map(|id| state.pieces[id].toe).sum();
            assert_eq!(before - after, lost, "overrun={overrun}");
        }
    }

    /// `retreating` under abstract supply: the L3s alone at C4020 with
    /// one Axis supply unit holding `fuel`, every other one spent, and
    /// an empty hex to pull back to.
    fn tanks_with_supply(data: &Data, fuel: u32) -> (GameState, PieceId, PieceId, String) {
        use crate::piece::{Load, Location, PieceKind};
        let mut state = retreating(data);
        state.modules.abstract_supply = true;
        let tanks = pid("unit:it:lxl-tank-bn");
        state.stand_alone(&tanks);
        state.pieces.get_mut(&tanks).unwrap().location = Location::Hex(hex("C4020"));
        let ids: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis && p.kind == PieceKind::SupplyUnit)
            .map(|p| p.id.clone())
            .collect();
        for id in &ids {
            state.pieces.get_mut(id).unwrap().load = Some(Load { ammo: 0, fuel: 0 });
        }
        let dump = ids[0].clone();
        let p = state.pieces.get_mut(&dump).unwrap();
        p.location = Location::Hex(hex("C4020"));
        p.load = Some(Load { ammo: 10, fuel });
        let away = data
            .map
            .neighbours(&hex("C4020"))
            .into_iter()
            .find(|n| {
                !data.map.adjacent(n, &hex("C4021"))
                    && !state.pieces.values().any(|p| p.hex() == Some(n))
            })
            .unwrap();
        (state, tanks, dump, away.as_str().to_string())
    }

    #[test]
    fn a_retreat_before_assault_pays_its_fuel_32_22() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, tanks, dump, away) = tanks_with_supply(&data, 5);
        let events = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:lxl-tank-bn"], &[&away]),
            )
            .unwrap();
        assert!(events.contains(&Event::FuelSpent {
            piece: tanks.clone(),
            from: dump.clone(),
            fuel: 2,
        }));
        assert_eq!(state.pieces[&dump].load.unwrap().fuel, 3);
    }

    #[test]
    fn a_unit_that_cannot_pay_its_fuel_does_not_retreat_before_assault_r120() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, _, _, away) = tanks_with_supply(&data, 1);
        let before = state.clone();
        let err = state
            .apply(
                &data,
                Side::Axis,
                retreat(&["unit:it:lxl-tank-bn"], &[&away]),
            )
            .unwrap_err();
        assert_eq!(err.case, "32.22", "{}", err.reason);
        assert_eq!(state, before);
    }

    /// `tanks_with_supply`, the L3s (one hex from C4021) ordered two hexes
    /// back from it.
    fn tanks_ordered_back(data: &Data, fuel: u32) -> (GameState, PieceId, PieceId, String) {
        let (mut state, tanks, dump, away) = tanks_with_supply(data, fuel);
        state.pending = Some(Pending::ForcedRetreat {
            side: Side::Axis,
            pieces: vec![tanks.clone()],
            hexes: 2,
            from: vec![hex("C4021")],
            reason: RetreatReason::AssaultResult,
            raw: 10,
            overrun: false,
        });
        (state, tanks, dump, away)
    }

    fn forced(path: &[&str]) -> Order {
        Order::Retreat {
            path: path.iter().map(|h| hex(h)).collect(),
            fuel_from: None,
        }
    }

    #[test]
    fn a_forced_retreat_pays_its_fuel_32_22() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, tanks, dump, away) = tanks_ordered_back(&data, 5);
        let events = state.apply(&data, Side::Axis, forced(&[&away])).unwrap();
        assert!(events.contains(&Event::FuelSpent {
            piece: tanks.clone(),
            from: dump.clone(),
            fuel: 2,
        }));
        assert_eq!(state.pieces[&tanks].hex(), Some(&hex(&away)));
    }

    #[test]
    fn a_stack_that_cannot_pay_its_fuel_stands_and_pays_whatever_r012_says_r120() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, tanks, _, away) = tanks_ordered_back(&data, 1);
        state.ruleset.r012 = cna_rules::ruleset::R012::MustRetreat;
        let before = state.clone();
        let err = state
            .apply(&data, Side::Axis, forced(&[&away]))
            .unwrap_err();
        assert_eq!(err.case, "32.22", "{}", err.reason);
        assert_eq!(state, before);
        assert!(
            state
                .reachable(
                    &data,
                    Side::Axis,
                    std::slice::from_ref(&tanks),
                    crate::reach::Purpose::ForcedRetreat
                )
                .unwrap()
                .is_empty()
        );
        let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
        assert!(events.contains(&Event::RetreatBoughtOut {
            pieces: vec![tanks],
            short: 1,
        }));
    }

    #[test]
    fn a_stack_with_its_first_fuel_but_not_its_second_stands_and_pays_r120() {
        // The L3s can pay the stage's first fuel (2) but not the second
        // that going past their CPA owes (32.22): no retreat is offered,
        // `apply` refuses one, and under any R-012 they stand and pay.
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, tanks, _, away) = tanks_ordered_back(&data, 2);
        state.ruleset.r012 = cna_rules::ruleset::R012::MustRetreat;
        let cpa = cna_data::cp::Cp::whole(state.cpa(&state.pieces[&tanks]).unwrap());
        state.pieces.get_mut(&tanks).unwrap().cp_spent = cpa;
        let offered = state
            .reachable(
                &data,
                Side::Axis,
                std::slice::from_ref(&tanks),
                crate::reach::Purpose::ForcedRetreat,
            )
            .unwrap();
        assert!(offered.is_empty(), "{offered:?}");
        let err = state
            .clone()
            .apply(&data, Side::Axis, forced(&[&away]))
            .unwrap_err();
        assert_eq!(err.case, "32.22", "{}", err.reason);
        let events = state.apply(&data, Side::Axis, Order::Pass).unwrap();
        assert!(events.iter().any(|e| matches!(
            e,
            Event::RetreatBoughtOut { pieces, .. } if pieces == &vec![tanks.clone()]
        )));
    }
}
