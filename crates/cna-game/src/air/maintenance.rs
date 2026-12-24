//! Tactical maintenance (38.x): refuelling, arming and refitting by the
//! SGSUs where the planes stand, within facility capacity, supplied as
//! §47 has it: a squadron's fuel 1 point for fighters, 2 for other Axis
//! and 3 for other Commonwealth types (47.23), its arming 1 ammunition
//! point unless fighters (47.22), and no refit stores (R-173, R-174).

use super::{AirEvent, AirOrder, AirState, Condition, Site};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::logistics::{Stock, Supply};
use crate::piece::{PieceId, PieceKind};
use crate::state::GameState;
use cna_data::air::AircraftClass;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::oa::Nation;
use cna_data::scenario::Side;
use cna_data::time::GameTime;
use cna_rules::movement::Mobility;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// How far an SGSU draws supply (47.13).
const DRAW_CP: u32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Service {
    Refuel,
    Arm,
    Refit,
}

/// Where a service's points come from.
enum Source {
    Free,
    Unit(PieceId),
}

impl GameState {
    /// The hexes within an SGSU's 15 CP, traced as a medium truck (32.16,
    /// 47.13).
    fn air_supply_reach(&self, data: &Data, side: Side, start: &HexId) -> BTreeSet<HexId> {
        let blocked = self.trace_blocked(data, side);
        let budget = Cp::whole(DRAW_CP);
        let mut best = BTreeMap::from([(start.clone(), Cp::ZERO)]);
        let mut queue = BinaryHeap::from([Reverse((Cp::ZERO, start.clone()))]);
        while let Some(Reverse((cost, at))) = queue.pop() {
            if best.get(&at).is_some_and(|b| *b < cost) {
                continue;
            }
            for to in data.map.neighbours(&at) {
                let Some(step) = self.trace_step(data, Mobility::Vehicle, &blocked, &at, &to)
                else {
                    continue;
                };
                let total = cost + step;
                if total <= budget && best.get(&to).is_none_or(|b| total < *b) {
                    best.insert(to.clone(), total);
                    queue.push(Reverse((total, to)));
                }
            }
        }
        best.into_keys().collect()
    }

    /// Where `side` at `facility` can draw `fuel` and `ammo` points, if
    /// anywhere: free off the map (47.11) and near Cairo or Alexandria
    /// for the Commonwealth (47.12), else one supply unit (47.13).
    fn air_source(
        &self,
        data: &Data,
        facility: &str,
        side: Side,
        fuel: u32,
        ammo: u32,
    ) -> Option<Source> {
        let hex = match &self.air_ref().facilities[facility].at {
            Site::Away(_) => return Some(Source::Free),
            Site::Hex(h) => h,
        };
        let reach = self.air_supply_reach(data, side, hex);
        if side == Side::Cw
            && ["alexandria", "alexandria-west", "alexandria-east", "cairo"]
                .iter()
                .filter_map(|p| data.map.place(p))
                .any(|p| p.hexes.iter().any(|h| reach.contains(h)))
        {
            return Some(Source::Free);
        }
        self.pieces
            .values()
            .filter(|p| p.side == side && p.kind == PieceKind::SupplyUnit)
            .filter(|p| p.hex().is_some_and(|h| reach.contains(h)))
            .find(|p| p.load.is_some_and(|l| l.fuel >= fuel && l.ammo >= ammo))
            .map(|p| Source::Unit(p.id.clone()))
    }

    /// Draws `fuel` points for work at `facility`, if there are any to
    /// draw (47.1).
    pub(super) fn air_pay(&mut self, data: &Data, facility: &str, side: Side, fuel: u32) -> bool {
        match self.air_source(data, facility, side, fuel, 0) {
            None => false,
            Some(Source::Free) => true,
            Some(Source::Unit(id)) => {
                let load = self
                    .pieces
                    .get_mut(&id)
                    .and_then(|p| p.load.as_mut())
                    .expect("a loaded unit");
                load.fuel -= fuel;
                self.retire_if_empty(&id, &mut Vec::new());
                true
            }
        }
    }

    fn air_refit_open(&self, side: Side) -> bool {
        let now = GameTime::new(self.clock.game_turn, self.clock.stage);
        now >= self.air_ref().refit_from[&side]
    }

    /// The planes of `squadron` at `facility` that `service` would act on.
    fn air_wanting(&self, squadron: &str, facility: &str, service: Service) -> Vec<u32> {
        self.air_ref()
            .flyable(squadron, facility)
            .filter(|(_, a)| match service {
                Service::Refuel => !a.fuelled,
                Service::Arm => !a.armed,
                Service::Refit => !a.refitted,
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// The SGSU at `facility` that would do `service` for `squadron`: its
    /// own first, then any other of the side (35.17), and how many planes
    /// it still may. None on Malta, which needs none (44.12).
    fn air_hand(
        &self,
        squadron: &str,
        facility: &str,
        service: Service,
    ) -> Option<(Option<String>, u32)> {
        let air = self.air_ref();
        let s = &air.squadrons[squadron];
        if air.facilities[facility].at == Site::Away("malta".to_owned())
            || self.air_needs_no_sgsu(squadron, facility)
        {
            return Some((None, u32::MAX));
        }
        let (_, full) = AirState::complement(s.nation, self.clock.game_turn);
        let mut hands: Vec<(bool, &String, u32)> = air
            .sgsus
            .iter()
            .filter(|(_, g)| g.side == s.side && g.facility == facility)
            // 35.14: a crew left short repairs nothing.
            .filter(|(id, _)| service != Service::Refit || !air.unsupplied.contains(*id))
            .map(|(id, g)| {
                let done = match service {
                    Service::Refuel => g.refuelled,
                    Service::Arm => g.armed,
                    Service::Refit => g.refitted,
                };
                (
                    g.squadron.as_deref() != Some(squadron),
                    id,
                    full.saturating_sub(done),
                )
            })
            .filter(|(_, _, left)| *left > 0)
            .collect();
        hands.sort();
        hands
            .first()
            .map(|(_, id, left)| (Some((*id).clone()), *left))
    }

    /// Does `service` for `squadron` at every facility its planes stand
    /// on, as far as SGSUs, capacity and supply go. True if anything was
    /// done; `events` is left alone otherwise.
    fn air_service(
        &mut self,
        data: &Data,
        squadron: &str,
        service: Service,
        short: &mut Option<Illegal>,
        events: &mut Vec<Event>,
    ) -> bool {
        let joint = self.air_joint();
        let s = &self.air_ref().squadrons[squadron];
        let (side, nation) = (s.side, s.nation);
        if service == Service::Refit && (s.refit_tried || !self.air_refit_open(side)) {
            return false;
        }
        let fighter = self.squadron_class(data, squadron) == AircraftClass::Fighter;
        let (fuel, ammo) = match service {
            Service::Refuel if fighter => (1, 0),
            Service::Refuel if side == Side::Axis => (2, 0),
            Service::Refuel => (3, 0),
            Service::Arm if fighter => (0, 0),
            Service::Arm => (0, 1),
            Service::Refit => (0, 0),
        };
        let facilities: BTreeSet<String> = self
            .air_ref()
            .aircraft
            .values()
            .filter(|a| a.squadron == squadron && a.condition == Condition::Active)
            .map(|a| a.facility.clone())
            .collect();
        let mut done = false;
        for facility in facilities {
            let mut planes = self.air_wanting(squadron, &facility, service);
            if planes.is_empty() || !self.air_ref().has_room(&facility, squadron) {
                continue;
            }
            let Some((sgsu, left)) = self.air_hand(squadron, &facility, service) else {
                if joint && service == Service::Refit && !self.air_can_repair(&facility) {
                    *short = Some(Illegal::new(
                        "35.14",
                        format!("no ground crew at {facility} has its fuel, water and stores"),
                    ));
                }
                continue;
            };
            // With the Logistics Game the charge is per plane, and is
            // drawn once the planes are picked.
            let source = if joint {
                None
            } else {
                match self.air_source(data, &facility, side, fuel, ammo) {
                    Some(s) => Some(s),
                    None => continue,
                }
            };
            planes.truncate(left as usize);
            if joint {
                let at = self.air_ref().facilities[&facility].at.clone();
                match self.air_charge(data, side, &at, service, &planes) {
                    Ok((chosen, cost)) => {
                        planes = chosen;
                        self.air_consume(data, side, &facility, &at, cost, events);
                    }
                    Err((case, what)) => {
                        *short = Some(Illegal::new(
                            case,
                            format!("{facility} has not the {what} for {squadron}"),
                        ));
                        continue;
                    }
                }
            }
            let presented = planes.len() as u32;
            if let Some(Source::Unit(id)) = source
                && fuel + ammo > 0
            {
                let load = self
                    .pieces
                    .get_mut(&id)
                    .and_then(|p| p.load.as_mut())
                    .expect("a loaded unit");
                load.fuel -= fuel;
                load.ammo -= ammo;
                self.retire_if_empty(&id, events);
            }
            let mut reading = None;
            if service == Service::Refit {
                // 38.34–38.35: one die a squadron, +1 for another's SGSU,
                // +2 Italian, +1 German (R-112); the percentage of the
                // planes presented, fractions up.
                let own = sgsu
                    .as_ref()
                    .is_none_or(|g| self.air_ref().sgsus[g].squadron.as_deref() == Some(squadron));
                let die = self.rng.d6();
                let modifier = u32::from(!own)
                    + match nation {
                        Nation::It => 2,
                        Nation::De => 1,
                        _ => 0,
                    };
                let percent = data.air.refit.percent(u32::from(die) + modifier);
                planes.truncate((presented * percent).div_ceil(100) as usize);
                reading = Some(die);
                self.air_mut()
                    .squadrons
                    .get_mut(squadron)
                    .expect("checked")
                    .refit_tried = true;
            }
            let count = planes.len() as u32;
            let air = self.air_mut();
            for id in &planes {
                let a = air.aircraft.get_mut(id).expect("listed");
                match service {
                    Service::Refuel => a.fuelled = true,
                    Service::Arm => a.armed = true,
                    Service::Refit => a.refitted = true,
                }
            }
            if let Some(g) = sgsu.and_then(|g| air.sgsus.get_mut(&g)) {
                match service {
                    Service::Refuel => g.refuelled += presented,
                    Service::Arm => g.armed += presented,
                    Service::Refit => g.refitted += presented,
                }
            }
            air.facilities
                .get_mut(&facility)
                .expect("listed")
                .busy
                .insert(squadron.to_owned());
            events.push(Event::Air(AirEvent::Serviced {
                side,
                squadron: squadron.to_owned(),
                service: match service {
                    Service::Refuel => "refuel",
                    Service::Arm => "arm",
                    Service::Refit => "refit",
                }
                .to_owned(),
                planes: count,
                reading,
            }));
            done = true;
            if service == Service::Refit {
                break;
            }
        }
        done
    }

    /// A maintenance order of `player`'s.
    pub(super) fn maintain(
        &mut self,
        data: &Data,
        player: Side,
        order: &AirOrder,
        events: &mut Vec<Event>,
    ) -> Result<(), Illegal> {
        let (squadron, service) = match order {
            AirOrder::Refuel { squadron } => (squadron, Service::Refuel),
            AirOrder::Arm { squadron } => (squadron, Service::Arm),
            AirOrder::Refit { squadron } => (squadron, Service::Refit),
            AirOrder::MaintainAll => {
                let mine: Vec<String> = self
                    .air_ref()
                    .squadrons
                    .iter()
                    .filter(|(_, s)| s.side == player)
                    .map(|(id, _)| id.clone())
                    .collect();
                let mut done = false;
                let mut short = None;
                for id in &mine {
                    for service in [Service::Refuel, Service::Arm, Service::Refit] {
                        done |= self.air_service(data, id, service, &mut short, events);
                    }
                }
                return if done {
                    Ok(())
                } else {
                    Err(short.unwrap_or_else(|| {
                        Illegal::new("38.0", "there is nothing left to maintain")
                    }))
                };
            }
            _ => return Err(Illegal::new("38.0", "maintain, or pass")),
        };
        if self
            .air_ref()
            .squadrons
            .get(squadron)
            .is_none_or(|s| s.side != player)
        {
            return Err(Illegal::new("38.0", "not a squadron of yours"));
        }
        let mut short = None;
        if self.air_service(data, squadron, service, &mut short, events) {
            Ok(())
        } else if let Some(why) = short {
            Err(why)
        } else {
            Err(Illegal::new(
                "38.0",
                "nothing to do: no plane wants it, or no SGSU, capacity or supply can give it",
            ))
        }
    }

    /// What `service` for `planes` costs at `at` with the Logistics Game,
    /// and which of them it covers; else the case and what is short.
    /// Fuel is each plane's consumption (34.17, 38.21); arming is a point
    /// for the squadron's guns (38.43) and one for each bomber's load
    /// (38.44, 38.47); a refit attempt is a Store Point (38.36).
    fn air_charge(
        &self,
        data: &Data,
        side: Side,
        at: &Site,
        service: Service,
        planes: &[u32],
    ) -> Result<(Vec<u32>, Stock), (&'static str, String)> {
        let mut cost = Stock::default();
        let chosen = match service {
            Service::Refuel => {
                let held = self.air_stock(data, side, at, Supply::Fuel);
                let chosen: Vec<u32> = planes
                    .iter()
                    .copied()
                    .take_while(|id| {
                        let next = cost.fuel + self.air_type(data, *id).fuel;
                        let fits = next <= held;
                        if fits {
                            cost.fuel = next;
                        }
                        fits
                    })
                    .collect();
                if chosen.is_empty() {
                    let need = self.air_type(data, planes[0]).fuel;
                    return Err((
                        "38.24",
                        format!("{need} Fuel Points a plane (it holds {held})"),
                    ));
                }
                chosen
            }
            Service::Arm => {
                let held = self.air_stock(data, side, at, Supply::Ammo);
                let mut spare = held.saturating_sub(1);
                let mut loads = 0;
                let chosen: Vec<u32> = planes
                    .iter()
                    .copied()
                    .filter(|id| {
                        let t = self.air_type(data, *id);
                        if t.class != AircraftClass::Bomber || t.bomb.max(t.torpedo) == 0 {
                            return true;
                        }
                        let fits = spare > 0;
                        if fits {
                            spare -= 1;
                            loads += 1;
                        }
                        fits
                    })
                    .collect();
                if held == 0 || chosen.is_empty() {
                    return Err(("38.42", format!("Ammunition Points (it holds {held})")));
                }
                cost.ammo = 1 + loads;
                chosen
            }
            Service::Refit => {
                if self.air_stock(data, side, at, Supply::Stores) == 0 {
                    return Err(("38.36", "Store Point a refit takes".to_owned()));
                }
                cost.stores = 1;
                planes.to_vec()
            }
        };
        Ok((chosen, cost))
    }

    /// 38.37: in a sandstorm hex a fifth of the refitted planes on the
    /// ground, rounded up, lose their refit.
    pub(super) fn air_sandstorm(&mut self) {
        let stormy: Vec<String> = self
            .air_ref()
            .facilities
            .iter()
            .filter(|(_, f)| {
                f.at.hex()
                    .is_some_and(|h| self.weather_at(h) == cna_rules::movement::Weather::Sandstorm)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for facility in stormy {
            let fit: Vec<u32> = self
                .air_ref()
                .aircraft
                .iter()
                .filter(|(_, a)| {
                    a.facility == facility && a.condition == Condition::Active && a.refitted
                })
                .map(|(id, _)| *id)
                .collect();
            let hit = fit.len().div_ceil(5);
            let air = self.air_mut();
            for id in fit.into_iter().take(hit) {
                air.aircraft.get_mut(&id).expect("listed").refitted = false;
            }
        }
    }
}
