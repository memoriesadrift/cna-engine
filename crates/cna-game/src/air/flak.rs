//! Anti-aircraft fire (§46) on the planes that reach their hex, and its
//! suppression (40.7x).
//!
//! All a side's guns in the hex fire at its enemy's largest target group
//! (the rules let the firer divide them), and no flak ammunition is paid
//! (47.21).

use super::mission::Flight;
use super::{AirEvent, Mission};
use crate::combat::strength::Class;
use crate::data::Data;
use crate::event::Event;
use crate::state::GameState;
use cna_data::air::{AircraftClass, FacilityType};
use cna_data::map::HexId;
use cna_data::scenario::Side;
use std::collections::{BTreeMap, BTreeSet};

/// One column more for each full twelve bombers beyond twelve (E-036).
pub(super) fn density_shift(bombers: usize) -> usize {
    bombers.saturating_sub(12) / 12
}

/// The groups flak may fire at (46.26): by what they came to do.
fn group(m: &Mission) -> Option<u8> {
    match m {
        Mission::Strafe { .. } => Some(0),
        Mission::Bomb { .. } => Some(1),
        Mission::Recon { .. } => Some(2),
        Mission::Transport { .. } => Some(3),
        // 46: patrols fly above it; suppressors are not fired on (R-195).
        Mission::Cap { .. }
        | Mission::FlakSuppression { .. }
        | Mission::Transfer { .. }
        | Mission::ConvoyRecon { .. }
        | Mission::ConvoyCap { .. }
        | Mission::ConvoyBomb { .. } => None,
    }
}

impl GameState {
    /// The AA points `side` has at `hex`: heavy and light, those only
    /// guns may bring to bear on level bombers (46.22) left out when
    /// `guns_only`.
    pub(crate) fn air_aa_points(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        guns_only: bool,
    ) -> (u32, u32) {
        let (mut heavy, mut light) = (0, 0);
        for p in self
            .pieces
            .values()
            .filter(|p| p.side == side && p.toe > 0 && p.hex() == Some(hex))
        {
            let (Some(nation), Some(code)) = (p.nation, p.id_code.as_deref()) else {
                continue;
            };
            for part in self.parts(data, p) {
                if guns_only && !(part.flak || part.class == Class::Gun) {
                    continue;
                }
                let rating = match &part.weapon {
                    Some(w) => data
                        .weapons
                        .resolve(nation, w)
                        .and_then(|r| r.anti_air.clone()),
                    None => data
                        .chars
                        .row(nation, code)
                        .and_then(|r| r.anti_air.clone()),
                };
                let points = part.points
                    * rating
                        .and_then(|r| r.value)
                        .and_then(|v| u32::try_from(v).ok())
                        .unwrap_or(0);
                if part
                    .weapon
                    .as_deref()
                    .is_some_and(|w| w.starts_with("Heavy"))
                {
                    heavy += points;
                } else {
                    light += points;
                }
            }
        }
        (heavy, light)
    }

    /// 41.33: TOE points of anti-aircraft units destroyed by bombing.
    pub(super) fn air_lose_guns(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        points: u32,
        events: &mut Vec<Event>,
    ) {
        for _ in 0..points {
            let gunner = self
                .pieces
                .values()
                .filter(|p| p.side == side && p.toe > 0 && p.hex() == Some(hex))
                .filter(|p| {
                    let Some((nation, code)) = p.nation.zip(p.id_code.as_deref()) else {
                        return false;
                    };
                    self.parts(data, p).iter().any(|part| {
                        let rating = match &part.weapon {
                            Some(w) => data
                                .weapons
                                .resolve(nation, w)
                                .and_then(|r| r.anti_air.clone()),
                            None => data
                                .chars
                                .row(nation, code)
                                .and_then(|r| r.anti_air.clone()),
                        };
                        part.flak && rating.is_some_and(|r| r.value.unwrap_or(0) > 0)
                    })
                })
                .map(|p| p.id.clone())
                .next();
            let Some(id) = gunner else { break };
            self.take_loss(&id, 1, events);
        }
    }

    /// Flak on every hex the flights have reached; what is left goes on.
    pub(super) fn air_flak(
        &mut self,
        data: &Data,
        mut flights: Vec<Flight>,
        night: bool,
        events: &mut Vec<Event>,
    ) -> Vec<Flight> {
        let mut at: BTreeMap<(Side, HexId), BTreeSet<usize>> = BTreeMap::new();
        for (i, f) in flights.iter().enumerate() {
            if group(&f.mission).is_some()
                && let Some(h) = &f.to
            {
                at.entry((f.side, h.clone())).or_default().insert(i);
            }
        }
        for ((side, hex), who) in at {
            let size = |g: u8| -> usize {
                who.iter()
                    .filter(|i| group(&flights[**i].mission) == Some(g))
                    .map(|i| flights[*i].planes.len())
                    .sum()
            };
            let Some(target) = (0..4u8).max_by_key(|g| (size(*g), 3 - g)) else {
                continue;
            };
            let planes: Vec<(usize, u32)> = who
                .iter()
                .filter(|i| group(&flights[**i].mission) == Some(target))
                .flat_map(|i| flights[*i].planes.iter().map(|p| (*i, *p)))
                .collect();
            if planes.is_empty() {
                continue;
            }
            let strafing = target == 0;
            let (heavy, mut light) = self.air_aa_points(data, side.other(), &hex, !strafing);
            // 36.18: a field or basin has a point of its own against
            // strafers.
            let field = self.air_ref().facilities.values().any(|f| {
                f.side != side
                    && f.level > 0
                    && f.at.hex() == Some(&hex)
                    && matches!(
                        f.kind,
                        FacilityType::Airfield | FacilityType::FlyingBoatBasin
                    )
            });
            if strafing && field {
                light += 1;
            }
            // 40.74: three suppressors quieten a light point.
            let suppressing: usize = flights
                .iter()
                .filter(|f| {
                    f.side == side
                        && f.to.as_ref() == Some(&hex)
                        && matches!(f.mission, Mission::FlakSuppression { .. })
                })
                .map(|f| f.planes.len())
                .sum();
            light = light.saturating_sub(suppressing as u32 / 3);
            let points = heavy + light;
            let table = &data.air.flak;
            let Some(column) = table
                .columns
                .iter()
                .position(|c| c.holds(points))
                .or_else(|| (points > 0).then(|| table.columns.len() - 1))
            else {
                continue;
            };
            let bombers = planes
                .iter()
                .filter(|(_, p)| self.air_type(data, *p).class == AircraftClass::Bomber)
                .count();
            let column = column + density_shift(bombers);
            // 41.48: a column less by night, and nothing below the first.
            let Some(column) = column.checked_sub(usize::from(night)) else {
                continue;
            };
            let column = column.min(table.columns.len() - 1);
            let reading = u32::from(self.rng.two_dice_sequential());
            let (destroyed, aborted) = if strafing {
                (table.read(&table.fighter_missions, column, reading), 0)
            } else {
                let destroyed = table.read(&table.other_missions.destroyed, column, reading);
                let second = u32::from(self.rng.two_dice_sequential());
                (
                    destroyed,
                    table.read(&table.other_missions.aborted, column, second),
                )
            };
            events.push(Event::Air(AirEvent::Flak {
                side: side.other(),
                hex: hex.clone(),
                destroyed,
                aborted,
            }));
            let mut left = planes;
            for n in 0..destroyed + aborted {
                if left.is_empty() {
                    break;
                }
                let roll = (0..3).fold(0usize, |n, _| n * 6 + usize::from(self.rng.d6() - 1));
                let pick = roll % left.len();
                let (i, plane) = left.remove(pick);
                if n < destroyed {
                    self.air_shot_down(data, &mut flights[i], plane, "flak", events);
                } else {
                    flights[i].planes.retain(|p| *p != plane);
                }
            }
        }
        flights.retain(|f| !f.planes.is_empty());
        flights
    }
}
