//! Bombing Tripoli and the Tunisia boxes (41.8): the two ports there, the
//! planes on the ground, the guns printed in each box and the Axis's
//! patrols over them.

use super::{AirEvent, BombTarget, Condition, Mission, Site, mission::Flight};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::state::GameState;
use cna_data::air::AircraftClass;
use cna_data::scenario::Side;
use std::collections::BTreeSet;

pub const BOXES: [&str; 4] = ["tripoli", "tripolitania", "gabes", "tunis"];

pub fn is_box(facility: &str) -> bool {
    BOXES.contains(&facility)
}

/// The port a box has, by its chart id (55.3): Tripoli, or Bizerta in the
/// Tunis box (55.17).
pub fn box_port(facility: &str) -> Option<&'static str> {
    match facility {
        "tripoli" => Some("tripoli"),
        "tunis" => Some("bizerta"),
        _ => None,
    }
}

pub(super) fn port_name(facility: &str) -> &'static str {
    match facility {
        "tripoli" => "port of Tripoli",
        _ => "port of Bizerta",
    }
}

/// The box a mission is flown into, if any.
pub(super) fn box_of(mission: &Mission) -> Option<&str> {
    match mission {
        Mission::Bomb {
            target: BombTarget::BoxPort { facility },
        }
        | Mission::BoxCap { facility } => Some(facility),
        Mission::Bomb {
            target: BombTarget::Facility { facility },
        } if is_box(facility) => Some(facility),
        _ => None,
    }
}

impl GameState {
    pub(super) fn air_box_port_target(
        &self,
        data: &Data,
        side: Side,
        facility: &str,
    ) -> Result<Site, Illegal> {
        let no = |case, why: &str| Err(Illegal::new(case, why.to_owned()));
        if !self.modules.air_rules_2 {
            return no("41.8", "Tripoli is not bombed in this game");
        }
        if side != Side::Cw {
            return no(
                "41.81",
                "only Commonwealth bombers bomb Tripoli and Tunisia",
            );
        }
        if !self.air_joint() {
            // Nothing reads a port's level without the Logistics Game.
            return no("41.83", "a port's level counts for nothing in this game");
        }
        if box_port(facility).is_none_or(|p| data.shipping.port(p).is_none()) {
            return no("41.83", "there is no port in that box");
        }
        Ok(Site::Away(facility.to_owned()))
    }

    pub(super) fn air_box_cap_target(&self, side: Side, facility: &str) -> Result<Site, Illegal> {
        if !self.modules.air_rules_2 || side != Side::Axis || !is_box(facility) {
            return Err(Illegal::new(
                "41.85",
                "only Axis fighters patrol the Tripoli and Tunisia boxes",
            ));
        }
        Ok(Site::Away(facility.to_owned()))
    }

    /// 41.85: each box raided has its air combat, with any patrol over it,
    /// and then its printed guns, which are constant, cannot be destroyed
    /// and never want for ammunition (88 in the boxes is unlimited).
    pub(super) fn air_box_defence(
        &mut self,
        data: &Data,
        mut flights: Vec<Flight>,
        night: bool,
        events: &mut Vec<Event>,
    ) -> Vec<Flight> {
        let raided: BTreeSet<String> = flights
            .iter()
            .filter(|f| f.side == Side::Cw && !f.planes.is_empty())
            .filter_map(|f| box_of(&f.mission).map(str::to_owned))
            .collect();
        for facility in raided {
            let who: Vec<usize> = (0..flights.len())
                .filter(|i| box_of(&flights[*i].mission) == Some(facility.as_str()))
                .collect();
            self.air_fight(data, &mut flights, &who, None, events);
            let planes: Vec<(usize, u32)> = who
                .iter()
                .filter(|i| flights[**i].side == Side::Cw)
                .flat_map(|i| flights[*i].planes.iter().map(|p| (*i, *p)))
                .collect();
            if planes.is_empty() {
                continue;
            }
            let points = data.air.printed_flak.get(&facility).copied().unwrap_or(0);
            let bombers = planes
                .iter()
                .filter(|(_, p)| self.air_type(data, *p).class == AircraftClass::Bomber)
                .count();
            let Some((destroyed, aborted)) = self.air_flak_volley(data, points, bombers, night)
            else {
                continue;
            };
            events.push(Event::Air(AirEvent::BoxFlak {
                side: Side::Axis,
                facility,
                destroyed,
                aborted,
            }));
            self.air_flak_losses(data, &mut flights, planes, destroyed, aborted, events);
        }
        flights.retain(|f| !f.planes.is_empty());
        flights
    }

    /// 41.84: a tenth of the planes on the ground for each level the raid
    /// would have taken (36.14); the facility itself is untouched.
    pub(super) fn air_damage_box_planes(
        &mut self,
        facility: &str,
        levels: u32,
        airborne: &BTreeSet<u32>,
    ) {
        let grounded = self
            .air_ref()
            .aircraft
            .iter()
            .filter(|(id, a)| {
                a.facility == facility && a.condition == Condition::Active && !airborne.contains(id)
            })
            .count() as u32;
        self.air_destroy_grounded(facility, grounded * levels.min(10) / 10, airborne);
    }

    /// 41.83, 41.39B: levels of the box port's efficiency lost.
    pub(super) fn air_damage_box_port(&mut self, data: &Data, facility: &str, levels: u32) {
        let Some((port, full)) =
            box_port(facility).and_then(|p| Some((p, data.shipping.port(p)?.efficiency_level)))
        else {
            return;
        };
        let p = self.air_mut().box_ports.entry(port.to_owned()).or_default();
        p.lost = (p.lost + levels).min(full);
        p.bombed |= levels > 0;
    }
}
