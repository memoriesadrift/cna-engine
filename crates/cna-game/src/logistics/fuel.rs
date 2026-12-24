//! Fuel (49.1x): every vehicle and gun-class TOE point, and every truck
//! point, burns its rate for each five CP or part of five moved in a
//! movement segment (49.13, R-041), from a source in the hex it starts in
//! (49.16) or its own tanks (49.14, R-043).

use super::{Source, Supply};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::fuel::Payment;
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_rules::supply::FuelClass;
use std::collections::BTreeMap;

/// What a fuel payment needs to be made once the move is walked: where it
/// started, what the mover had spent then, and the source it named.
#[derive(Debug, Clone)]
pub(crate) struct FuelDraw {
    pub from: Location,
    pub cp_before: Cp,
    pub total: Cp,
    pub named: Option<PieceId>,
}

/// Blocks of five CP, a part block counting whole (49.13, R-041).
fn blocks(cp: Cp) -> u32 {
    cp.in_halves().div_ceil(10)
}

impl GameState {
    /// Fuel the unit's own TOE burns for each five CP (49.12, 49.13): none
    /// for foot, camels and motorcycles; 1 a point for recce and armoured
    /// cars; the weapon system's `fuel_rate` for tanks and guns.
    pub(crate) fn vehicle_rate(&self, data: &Data, piece: &Piece) -> u32 {
        if !matches!(piece.kind, PieceKind::Combat | PieceKind::Hq) {
            return 0;
        }
        let row = piece
            .nation
            .zip(piece.id_code.as_deref())
            .and_then(|(n, code)| data.chars.row(n, code));
        let unit_type = row.map_or("", |r| r.unit_type.as_str());
        if unit_type.contains("Motorcycle") || unit_type.contains("Camel") {
            return 0;
        }
        let recce = unit_type.contains("Recce") || unit_type.contains("Reconnaissance");
        if recce {
            return piece.toe;
        }
        let rate = |name: &str| {
            piece
                .nation
                .and_then(|n| data.weapons.resolve(n, name))
                .and_then(|w| w.fuel_rate)
        };
        let class = self.fuel_class(data, piece);
        // An HQ burns for the vehicles and guns it lists (49.12).
        if piece.kind == PieceKind::Combat && class == FuelClass::Other {
            return 0;
        }
        let listed: u32 = piece.weapons.iter().map(|w| w.points).sum();
        let by_weapon: u32 = piece
            .weapons
            .iter()
            .map(|w| w.points * rate(&w.weapon).unwrap_or(0))
            .sum();
        // Points with no weapon listed take the unit's thirstiest one,
        // or one where the sheet names none.
        let spare = piece
            .weapons
            .iter()
            .filter_map(|w| rate(&w.weapon))
            .max()
            .unwrap_or(u32::from(piece.kind == PieceKind::Combat));
        by_weapon + piece.toe.saturating_sub(listed) * spare
    }

    /// The unit's CPA as its tank capacity is reckoned (49.14).
    fn tank_cpa(&self, piece: &Piece) -> u32 {
        piece
            .cpa
            .as_ref()
            .and_then(|r| r.value)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0)
            .or_else(|| self.base_cpa(piece))
            .unwrap_or(0)
    }

    /// The capacity of the unit's own vehicles' tanks: its CPA in whole
    /// blocks of five times its consumption (49.14, R-043).
    pub(crate) fn vehicle_tanks(&self, data: &Data, piece: &Piece) -> u32 {
        self.tank_cpa(piece).div_ceil(5) * self.vehicle_rate(data, piece)
    }

    /// Fuel a mover burns for each five CP: its own vehicles and its
    /// first-line trucks (49.13, 49.18).
    pub(crate) fn fuel_per_block(&self, data: &Data, piece: &Piece) -> u32 {
        let t = self.truck_points(&piece.id);
        let rows = data.logistics.trucks;
        self.vehicle_rate(data, piece)
            + t.light * rows.light.fuel_consumption
            + t.medium * rows.medium.fuel_consumption
            + t.heavy * rows.heavy.fuel_consumption
    }

    /// The CP the mover has moved in this movement segment.
    fn segment_cp(&self, id: &PieceId) -> Cp {
        self.logistics
            .moved
            .get(id)
            .filter(|s| s.clock == self.clock && s.cycle == self.cycle)
            .map_or(Cp::ZERO, |s| s.cp)
    }

    /// Fuel `piece` owes to move `total` CP further in this segment: the
    /// blocks begun by it (49.13, R-041).
    pub(crate) fn logistics_fuel_due(&self, data: &Data, piece: &Piece, total: Cp) -> u32 {
        let before = self.segment_cp(&piece.id);
        self.fuel_per_block(data, piece) * (blocks(before + total) - blocks(before))
    }

    /// The sources a mover may draw fuel from, `named` alone if given
    /// (49.15, 49.16). Naming the mover draws on its own trucks and tanks.
    fn fuel_from(&self, data: &Data, id: &PieceId, named: Option<&PieceId>) -> Vec<Source> {
        let all = self.sources(data, id, Supply::Fuel);
        match named {
            None => all,
            Some(n) => all
                .into_iter()
                .filter(|s| match s {
                    Source::Base => false,
                    Source::Dump(d) => d == n,
                    Source::Trucks(u) => u == n,
                    Source::Own => id == n,
                })
                .collect(),
        }
    }

    /// The draws that pay `owed` for each mover, against one running
    /// balance, or the first mover that cannot pay (49.15). Nothing is
    /// changed.
    pub(crate) fn plan_draws(
        &self,
        data: &Data,
        owed: &[(PieceId, u32)],
        named: Option<&PieceId>,
    ) -> Result<Vec<(PieceId, Source, u32)>, Illegal> {
        // Own tanks are the drawer's alone; the rest is shared.
        let mut used: BTreeMap<(Source, Option<PieceId>), u32> = BTreeMap::new();
        let mut out = Vec::new();
        // Those with fewest places to draw from are no worse off for the
        // order: every shared source in a hex serves every mover there.
        for (id, amount) in owed {
            let mut left = *amount;
            for s in self.fuel_from(data, id, named) {
                if left == 0 {
                    break;
                }
                let key = (s.clone(), (s == Source::Own).then(|| id.clone()));
                let taken = used.get(&key).copied().unwrap_or(0);
                let n = self
                    .has(id, &s, Supply::Fuel)
                    .saturating_sub(taken)
                    .min(left);
                if n > 0 {
                    *used.entry(key).or_default() += n;
                    out.push((id.clone(), s, n));
                    left -= n;
                }
            }
            if left > 0 {
                return Err(Illegal::new(
                    "49.15",
                    match named {
                        Some(n) => format!(
                            "{id} owes {amount} fuel and {n} cannot supply {left} of it in its hex"
                        ),
                        None => format!(
                            "{id} owes {amount} fuel and is {left} short of it in its tanks and hex"
                        ),
                    },
                ));
            }
        }
        Ok(out)
    }

    /// `plan_fuel` under the Logistics Game: whether every mover can pay
    /// for `total` CP from where it stands. Nothing is changed.
    pub(crate) fn plan_logistics_fuel(
        &self,
        data: &Data,
        pieces: &[PieceId],
        total: Cp,
        named: Option<&PieceId>,
    ) -> Result<Vec<Payment>, Illegal> {
        let movers: Vec<&Piece> = pieces
            .iter()
            .map(|id| &self.pieces[id])
            .filter(|p| self.fuel_per_block(data, p) > 0 || self.wheel_water(data, p) > 0)
            .collect();
        self.check_water_to_move(data, pieces)?;
        let owed: Vec<(PieceId, u32)> = movers
            .iter()
            .map(|p| (p.id.clone(), self.logistics_fuel_due(data, p, total)))
            .collect();
        self.plan_draws(data, &owed, named)?;
        Ok(movers
            .into_iter()
            .zip(owed)
            .map(|(p, (_, fuel))| Payment {
                piece: p.id.clone(),
                from: p.id.clone(),
                fuel,
                draw: Some(FuelDraw {
                    from: p.location.clone(),
                    cp_before: p.cp_spent,
                    total,
                    named: named.cloned(),
                }),
            })
            .collect())
    }

    /// The dumps and truck-carrying units a move of `pieces` may name as
    /// its fuel source.
    pub(crate) fn logistics_fuel_sources(&self, data: &Data, pieces: &[PieceId]) -> Vec<PieceId> {
        let Some(first) = pieces.iter().find(|id| {
            self.pieces
                .get(*id)
                .is_some_and(|p| self.fuel_per_block(data, p) > 0)
        }) else {
            return Vec::new();
        };
        self.sources(data, first, Supply::Fuel)
            .into_iter()
            .filter(|s| self.has(first, s, Supply::Fuel) > 0)
            .filter_map(|s| match s {
                Source::Base => None,
                Source::Dump(d) => Some(d),
                Source::Trucks(u) => Some(u),
                Source::Own => Some(first.clone()),
            })
            .fold(Vec::new(), |mut v, id| {
                if !v.contains(&id) {
                    v.push(id);
                }
                v
            })
    }

    /// Pays a mover's fuel for `walked` CP, drawing in the hex it started
    /// from, and records the CP against this segment.
    pub(crate) fn logistics_spend_fuel(
        &mut self,
        data: &Data,
        movers: &[(PieceId, FuelDraw)],
        events: &mut Vec<Event>,
    ) {
        let mut owed: Vec<(PieceId, u32)> = Vec::new();
        for (id, draw) in movers {
            let Some(p) = self.pieces.get(id) else {
                continue;
            };
            let amount = self.logistics_fuel_due(data, p, draw.total);
            let cp = self.segment_cp(id) + draw.total;
            let (clock, cycle) = (self.clock, self.cycle);
            self.logistics
                .moved
                .insert(id.clone(), super::SegmentCp { clock, cycle, cp });
            if amount > 0 {
                owed.push((id.clone(), amount));
            }
        }
        // Stand the whole stack where it drew, to read that hex's
        // sources, its own trucks among them.
        let now: Vec<(PieceId, Location)> = movers
            .iter()
            .filter_map(|(id, draw)| {
                let p = self.pieces.get_mut(id)?;
                Some((
                    id.clone(),
                    std::mem::replace(&mut p.location, draw.from.clone()),
                ))
            })
            .collect();
        let named = movers.first().and_then(|(_, d)| d.named.clone());
        let plan = self.plan_draws(data, &owed, named.as_ref());
        let ids: Vec<PieceId> = movers.iter().map(|(id, _)| id.clone()).collect();
        // Their water too is drawn where they started (52.42).
        self.water_wheels(data, &ids);
        for (id, location) in now {
            self.pieces.get_mut(&id).expect("a mover").location = location;
        }
        // Planned before the move was made, so always payable; a
        // shortfall would mean the plan and the spend disagree.
        let Ok(plan) = plan else {
            debug_assert!(false, "a planned fuel draw failed: {owed:?}");
            return;
        };
        for (piece, from, n) in plan {
            let side = self.pieces[&piece].side;
            self.take(&piece, &from, Supply::Fuel, n);
            self.ledger_mut(side).spent.fuel += n;
            events.push(Event::SupplyDrawn {
                piece,
                from,
                supply: Supply::Fuel,
                points: n,
            });
        }
    }
}
