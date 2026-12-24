//! Ammunition (50.1x): each TOE point that fires pays its rate for what
//! it does (50.14), from the dumps and first-line trucks in its hex or
//! what it carries (50.0, 50.15).

use super::{Source, Supply};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::order::Assignment;
use crate::piece::{Piece, PieceId};
use crate::state::GameState;
use cna_data::oa::InfantryType;
use cna_rules::supply::FuelClass;
use std::collections::BTreeMap;

/// What a TOE point does when it fires (50.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Barrage,
    AntiArmour,
    Assault,
}

/// `(drawer, source, points)` draws and, for each payer short, the TOE
/// points it can afford.
#[derive(Debug, Default)]
pub(crate) struct Volley {
    pub draws: Vec<(PieceId, Source, u32)>,
    pub short: BTreeMap<PieceId, u32>,
}

impl GameState {
    /// Whether the unit assaults at the armour, gun, machine-gun and
    /// heavy weapons rate rather than infantry's (50.2).
    fn heavy_assault(&self, data: &Data, piece: &Piece) -> bool {
        let typed = piece
            .id
            .unit()
            .and_then(|u| data.oa.unit(&u))
            .and_then(|u| u.infantry_type);
        matches!(
            typed,
            Some(InfantryType::MachineGun | InfantryType::HeavyWeapons)
        ) || self.fuel_class(data, piece) != FuelClass::Other
            || self
                .parts(data, piece)
                .iter()
                .any(|p| p.gun() || p.armoured())
    }

    /// Ammunition Points one TOE point of `piece` pays to do `action`.
    pub(crate) fn ammo_rate(&self, data: &Data, piece: &Piece, action: Action) -> u32 {
        let rates = data.logistics.ammo;
        match action {
            Action::Barrage => rates.barrage,
            Action::AntiArmour => rates.anti_armour,
            Action::Assault if self.heavy_assault(data, piece) => rates.assault_heavy,
            Action::Assault => rates.assault_infantry,
        }
    }

    /// The most ammunition a unit carries itself: each TOE point the
    /// largest rate among what it can do (50.0, R-194).
    pub(crate) fn pouch_capacity(&self, data: &Data, piece: &Piece) -> u32 {
        let rates = data.logistics.ammo;
        let heavy = self.heavy_assault(data, piece);
        self.parts(data, piece)
            .iter()
            .map(|p| {
                let rated = |r: &Option<cna_data::characteristics::Rating>| {
                    r.as_ref().is_some_and(|r| r.value.unwrap_or(0) > 0)
                };
                let each = if rated(&p.barrage) {
                    rates.barrage
                } else if rated(&p.anti_armour) {
                    rates.anti_armour
                } else if p.flak {
                    rates.anti_air
                } else if heavy {
                    rates.assault_heavy
                } else if rated(&p.offence) || rated(&p.defence) {
                    rates.assault_infantry
                } else {
                    0
                };
                p.points * each
            })
            .sum()
    }

    /// Whether neither the unit nor anything in its hex holds any
    /// ammunition (50.12, R-191), where it is a unit that uses it.
    pub(crate) fn without_ammunition(&self, data: &Data, id: &PieceId) -> bool {
        if !self.modules.logistics_game {
            return false;
        }
        let p = &self.pieces[id];
        if !Self::holds_supply(p) || self.pouch_capacity(data, p) == 0 {
            return false;
        }
        // Its own pouches are one of the sources, and the quickest to ask.
        if self.has(id, &Source::Own, Supply::Ammo) > 0 {
            return false;
        }
        self.sources(data, id, Supply::Ammo)
            .iter()
            .all(|s| self.has(id, s, Supply::Ammo) == 0)
    }

    /// What `fires` (unit, what it does, TOE points) can draw, against one
    /// running balance. Every shared source serves its whole hex, so the
    /// order of payment does not change what can be paid.
    pub(crate) fn volley(&self, data: &Data, fires: &[(PieceId, Action, u32)]) -> Volley {
        let mut used: BTreeMap<(Source, Option<PieceId>), u32> = BTreeMap::new();
        let mut out = Volley::default();
        let mut paid_points: BTreeMap<PieceId, u32> = BTreeMap::new();
        for (id, action, points) in fires {
            let p = &self.pieces[id];
            if !Self::holds_supply(p) {
                *paid_points.entry(id.clone()).or_default() += points;
                continue;
            }
            let rate = self.ammo_rate(data, p, *action);
            let sources = self.sources(data, id, Supply::Ammo);
            let left_in = |s: &Source, used: &BTreeMap<(Source, Option<PieceId>), u32>| {
                let key = (s.clone(), (*s == Source::Own).then(|| id.clone()));
                self.has(id, s, Supply::Ammo)
                    .saturating_sub(used.get(&key).copied().unwrap_or(0))
            };
            let available = sources
                .iter()
                .fold(0u32, |a, s| a.saturating_add(left_in(s, &used)));
            let can = (*points).min(available / rate.max(1));
            let mut owed = can * rate;
            for s in &sources {
                let n = left_in(s, &used).min(owed);
                if n > 0 {
                    let key = (s.clone(), (*s == Source::Own).then(|| id.clone()));
                    *used.entry(key).or_default() += n;
                    out.draws.push((id.clone(), s.clone(), n));
                    owed -= n;
                }
            }
            *paid_points.entry(id.clone()).or_default() += can;
            if can < *points {
                out.short.insert(id.clone(), 0);
            }
        }
        for (id, n) in &mut out.short {
            *n = paid_points.get(id).copied().unwrap_or(0);
        }
        out
    }

    /// The TOE points `assignments` would fire, in each role.
    pub(crate) fn assignment_fires(assignments: &[Assignment]) -> Vec<(PieceId, Action, u32)> {
        let mut out = Vec::new();
        for a in assignments {
            for (allocations, action) in [
                (&a.anti_armour, Action::AntiArmour),
                (&a.close_assault, Action::Assault),
            ] {
                let points: u32 = allocations.iter().map(|al| al.points).sum();
                if points > 0 {
                    out.push((a.piece.clone(), action, points));
                }
            }
        }
        out
    }

    /// The TOE points `piece` may commit: its TOE, or under the
    /// Logistics Game what it can pay for in the cheapest of `roles`.
    pub(crate) fn affordable(&self, data: &Data, piece: &Piece, roles: &[Action]) -> u32 {
        if !self.modules.logistics_game {
            return piece.toe;
        }
        roles
            .iter()
            .map(|action| {
                let fire = [(piece.id.clone(), *action, piece.toe)];
                let short = self.volley(data, &fire).short;
                short.get(&piece.id).copied().unwrap_or(piece.toe)
            })
            .max()
            .unwrap_or(piece.toe)
    }

    /// Refuses a plot the ammunition at hand cannot pay (50.15).
    pub(crate) fn check_volley(
        &self,
        data: &Data,
        fires: &[(PieceId, Action, u32)],
    ) -> Result<(), Illegal> {
        if !self.modules.logistics_game {
            return Ok(());
        }
        match self.volley(data, fires).short.first_key_value() {
            Some((id, n)) => Err(Illegal::new(
                "50.15",
                format!(
                    "{id} has ammunition for only {n} of the TOE points asked of it, counting what is in its hex and what else was asked of that"
                ),
            )),
            None => Ok(()),
        }
    }

    /// Spends the ammunition of `fires`, returning the TOE points each
    /// short payer can fire.
    pub(crate) fn fire_volley(
        &mut self,
        data: &Data,
        fires: &[(PieceId, Action, u32)],
        events: &mut Vec<Event>,
    ) -> BTreeMap<PieceId, u32> {
        let volley = self.volley(data, fires);
        for (piece, from, n) in volley.draws {
            let side = self.pieces[&piece].side;
            self.take(&piece, &from, Supply::Ammo, n);
            self.ledger_mut(side).spent.ammo += n;
            events.push(Event::SupplyDrawn {
                piece,
                from,
                supply: Supply::Ammo,
                points: n,
            });
        }
        for piece in volley.short.keys() {
            events.push(Event::AmmunitionShort {
                piece: piece.clone(),
            });
        }
        volley.short
    }
}
