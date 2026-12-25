//! Anti-aircraft fire (§46) on the planes that reach their hex, and its
//! suppression (40.7x).
//!
//! All a side's guns in the hex fire at its enemy's largest target group
//! (the rules let the firer divide them). Each gun-class unit that fires
//! pays 1 ammunition point from a supply unit in range (47.21), and does
//! not fire without it; other units with anti-aircraft ratings, air
//! facilities and Malta pay nothing. The owner may have its guns leave a
//! reserve in each supply unit (46.27: it need not fire).

use super::mission::Flight;
use super::{AirEvent, Mission};
use crate::ammo::AmmoPayment;
use crate::combat::strength::Class;
use crate::data::Data;
use crate::event::Event;
use crate::logistics::{Source, Supply};
use crate::piece::PieceId;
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
        Mission::Transport { .. }
        | Mission::Supply { .. }
        | Mission::Airdrop { .. }
        | Mission::SupplyDrop { .. } => Some(3),
        // 46: patrols fly above it; suppressors are not fired on (R-195).
        Mission::Cap { .. }
        | Mission::FlakSuppression { .. }
        | Mission::Transfer { .. }
        | Mission::ConvoyRecon { .. }
        | Mission::ConvoyCap { .. }
        | Mission::ConvoyBomb { .. }
        | Mission::ConvoySuppress { .. }
        | Mission::MaltaCap
        | Mission::BoxCap { .. } => None,
    }
}

/// The anti-aircraft fire a side can put up in a hex, and what firing it
/// would cost in ammunition (47.21).
#[derive(Debug, Default)]
pub(crate) struct AaFire {
    pub heavy: u32,
    pub light: u32,
    pub bill: Vec<AmmoPayment>,
    /// With the Logistics Game, the draws that pay it instead.
    pub draws: Vec<(PieceId, Source, u32)>,
}

impl GameState {
    /// The supply unit that would pay `gun`'s one point (47.21), none
    /// where every one in range is down to its owner's reserve.
    fn air_flak_supply(
        &self,
        data: &Data,
        side: Side,
        gun: &PieceId,
        bill: &[AmmoPayment],
    ) -> Option<PieceId> {
        let reserve = self
            .air
            .as_ref()
            .and_then(|a| a.flak_reserve.get(&side).copied())
            .unwrap_or(0);
        let here = self.pieces[gun].hex()?;
        self.supply_in_range(data, gun)
            .into_iter()
            .filter(|q| {
                let billed = bill.iter().filter(|b| b.from == *q).count() as u32;
                let stock = self.pieces[q].load.map_or(0, |l| l.ammo);
                stock.saturating_sub(billed) > reserve
            })
            .min_by_key(|q| {
                let at = self.pieces[q].hex().expect("in range means on the map");
                (Self::distance(data, here, at, 64), q.clone())
            })
    }

    /// 46.14, 50.14: each TOE point firing pays the anti-aircraft rate,
    /// from what its hex and it hold, leaving the owner's reserve in each.
    /// The points of `want` that can be paid for.
    fn air_flak_draw(
        &self,
        data: &Data,
        side: Side,
        gun: &PieceId,
        want: u32,
        drawn: &mut BTreeMap<(Source, Option<PieceId>), u32>,
        fire: &mut AaFire,
    ) -> u32 {
        // Only units draw ammunition.
        if !Self::holds_supply(&self.pieces[gun]) {
            return want;
        }
        let reserve = self
            .air
            .as_ref()
            .and_then(|a| a.flak_reserve.get(&side).copied())
            .unwrap_or(0);
        let rate = data.logistics.ammo.anti_air.max(1);
        let sources = self.sources(data, gun, Supply::Ammo);
        let key = |s: &Source| (s.clone(), (*s == Source::Own).then(|| gun.clone()));
        let left = |s: &Source, drawn: &BTreeMap<(Source, Option<PieceId>), u32>| {
            self.has(gun, s, Supply::Ammo)
                .saturating_sub(reserve)
                .saturating_sub(drawn.get(&key(s)).copied().unwrap_or(0))
        };
        let can = sources
            .iter()
            .fold(0u32, |a, s| a.saturating_add(left(s, drawn)));
        let points = want.min(can / rate);
        let mut owed = points * rate;
        for s in &sources {
            let n = left(s, drawn).min(owed);
            if n > 0 {
                *drawn.entry(key(s)).or_default() += n;
                fire.draws.push((gun.clone(), s.clone(), n));
                owed -= n;
            }
        }
        points
    }

    /// The AA `side` can fire at `hex`: heavy and light, those only guns
    /// may bring to bear on level bombers (46.22) left out when
    /// `guns_only`, and the gun-class units with nothing to fire with
    /// left out too (47.21).
    pub(crate) fn air_aa_points(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        guns_only: bool,
    ) -> AaFire {
        let mut fire = AaFire::default();
        let mut units: Vec<(u32, u32, &PieceId, bool)> = Vec::new();
        // Each unit's firing points by rating, for the per-point charge.
        let mut batteries: BTreeMap<&PieceId, Vec<(u32, bool, u32)>> = BTreeMap::new();
        for p in self
            .pieces
            .values()
            .filter(|p| p.side == side && p.toe > 0 && p.hex() == Some(hex))
        {
            let (Some(nation), Some(code)) = (p.nation, p.id_code.as_deref()) else {
                continue;
            };
            let (mut heavy, mut light) = (0, 0);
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
                let is_heavy = part
                    .weapon
                    .as_deref()
                    .is_some_and(|w| w.starts_with("Heavy"));
                if points > 0 {
                    let each = points / part.points.max(1);
                    let battery = batteries.entry(&p.id).or_default();
                    battery.push((each, is_heavy, part.points));
                }
                if is_heavy {
                    heavy += points;
                } else {
                    light += points;
                }
            }
            if heavy + light > 0 {
                units.push((heavy, light, &p.id, self.is_gun_unit(data, p)));
            }
        }
        // The strongest first, so that short ammunition goes furthest.
        units.sort_by_key(|(h, l, id, _)| (std::cmp::Reverse(h + l), *id));
        let mut drawn: BTreeMap<(Source, Option<PieceId>), u32> = BTreeMap::new();
        for (heavy, light, id, gun) in units {
            if self.air_joint() {
                let mut parts = batteries.remove(id).unwrap_or_default();
                parts.sort_by_key(|(each, ..)| std::cmp::Reverse(*each));
                let want: u32 = parts.iter().map(|(.., n)| n).sum();
                let mut fire_points =
                    self.air_flak_draw(data, side, id, want, &mut drawn, &mut fire);
                for (each, is_heavy, n) in parts {
                    let n = n.min(fire_points);
                    fire_points -= n;
                    if is_heavy {
                        fire.heavy += each * n;
                    } else {
                        fire.light += each * n;
                    }
                }
                continue;
            }
            if gun {
                let Some(from) = self.air_flak_supply(data, side, id, &fire.bill) else {
                    continue;
                };
                fire.bill.push(AmmoPayment {
                    piece: id.clone(),
                    from,
                    ammo: 1,
                });
            }
            fire.heavy += heavy;
            fire.light += light;
        }
        fire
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
            let AaFire {
                heavy,
                mut light,
                bill,
                draws,
            } = self.air_aa_points(data, side.other(), &hex, !strafing);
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
            let bombers = planes
                .iter()
                .filter(|(_, p)| self.air_type(data, *p).class == AircraftClass::Bomber)
                .count();
            let volley = if strafing {
                self.air_flak_strafers(data, points, bombers, night)
            } else {
                self.air_flak_volley(data, points, bombers, night)
            };
            let Some((destroyed, aborted)) = volley else {
                continue;
            };
            self.spend_ammo(bill, events);
            for (piece, from, n) in draws {
                let owner = self.pieces[&piece].side;
                self.take(&piece, &from, Supply::Ammo, n);
                self.ledger_mut(owner).spent.ammo += n;
                events.push(Event::SupplyDrawn {
                    piece,
                    from,
                    supply: Supply::Ammo,
                    points: n,
                });
            }
            events.push(Event::Air(AirEvent::Flak {
                side: side.other(),
                hex: hex.clone(),
                destroyed,
                aborted,
            }));
            self.air_flak_losses(data, &mut flights, planes, destroyed, aborted, events);
        }
        flights.retain(|f| !f.planes.is_empty());
        flights
    }

    /// The table's column for `points` against `bombers` (46.2), none
    /// where nothing fires.
    fn air_flak_column(data: &Data, points: u32, bombers: usize, night: bool) -> Option<usize> {
        let table = &data.air.flak;
        let column = table
            .columns
            .iter()
            .position(|c| c.holds(points))
            .or_else(|| (points > 0).then(|| table.columns.len() - 1))?;
        // 41.48: a column less by night, and nothing below the first.
        let column = (column + density_shift(bombers)).checked_sub(usize::from(night))?;
        Some(column.min(table.columns.len() - 1))
    }

    fn air_flak_strafers(
        &mut self,
        data: &Data,
        points: u32,
        bombers: usize,
        night: bool,
    ) -> Option<(u32, u32)> {
        let column = Self::air_flak_column(data, points, bombers, night)?;
        let reading = u32::from(self.rng.two_dice_sequential());
        let table = &data.air.flak;
        Some((table.read(&table.fighter_missions, column, reading), 0))
    }

    /// Planes destroyed and turned back by `points` of flak (46.0), two
    /// readings.
    pub(super) fn air_flak_volley(
        &mut self,
        data: &Data,
        points: u32,
        bombers: usize,
        night: bool,
    ) -> Option<(u32, u32)> {
        let column = Self::air_flak_column(data, points, bombers, night)?;
        let table = &data.air.flak;
        let reading = u32::from(self.rng.two_dice_sequential());
        let destroyed = table.read(&table.other_missions.destroyed, column, reading);
        let second = u32::from(self.rng.two_dice_sequential());
        Some((
            destroyed,
            table.read(&table.other_missions.aborted, column, second),
        ))
    }

    /// Takes the losses from `planes`, each drawn by die.
    pub(super) fn air_flak_losses(
        &mut self,
        data: &Data,
        flights: &mut [Flight],
        planes: Vec<(usize, u32)>,
        destroyed: u32,
        aborted: u32,
        events: &mut Vec<Event>,
    ) {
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
}
