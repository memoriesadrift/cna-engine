//! Ports, harbour mines, roads and railways as air targets (40.66, 41.38,
//! 41.39), and their repair (24.5x, 24.6x, 55.18).
//!
//! A port's lost levels and mines are recorded as R-172 has them; the
//! rules that would read a port's level (32.36's supply by sea and the
//! Benghazi diversion) are not simulated, so far they change nothing
//! else. The water pipeline is no target: this game has none but the
//! railway's (52.25), and ignores water (32.11).

use super::{AirEvent, AirState, BombTarget, Mission, Site, StrafeTarget, mission::Flight};
use crate::construction::Item;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::Location;
use crate::piece::PieceId;
use crate::state::GameState;
use crate::zoc::Zoc;
use cna_data::map::{HexId, Hexside, HexsideFeature, Terrain};
use cna_data::scenario::Side;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// What air attack has done to a port.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    /// Efficiency levels lost (41.39B).
    pub lost: u32,
    /// Mines in the harbour, a level each (55.27).
    pub mines: u32,
    /// Bombed this OpStage, so no level comes back (55.18).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bombed: bool,
}

impl AirState {
    /// 55.18: a port not bombed in a stage recovers a level. Mines stay
    /// until engineers lift them.
    pub(super) fn recover_ports(&mut self) {
        for port in self.ports.values_mut() {
            if !std::mem::take(&mut port.bombed) {
                port.lost = port.lost.saturating_sub(1);
            }
        }
    }
}

/// The efficiency level of the port at `hex`, if there is one.
fn port_level(data: &Data, hex: &HexId) -> Option<u32> {
    data.air.ports.iter().find_map(|p| {
        data.map
            .place(&p.port)
            .filter(|place| place.hexes.contains(hex))
            .map(|_| p.efficiency_level)
    })
}

impl GameState {
    /// The hexside as air attack has left it: a bombed road is a track
    /// (24.52) and a destroyed railway is none (24.66).
    pub(crate) fn air_cut<'a>(
        &self,
        a: &HexId,
        b: &HexId,
        hs: Cow<'a, Hexside>,
    ) -> Cow<'a, Hexside> {
        let Some(air) = &self.air else {
            return hs;
        };
        let road = (air.roads_cut.contains(a) || air.roads_cut.contains(b))
            && hs.has(HexsideFeature::Road);
        let rail = (air.rail_cut.contains(a) || air.rail_cut.contains(b))
            && hs.has(HexsideFeature::Railroad);
        if !road && !rail {
            return hs;
        }
        let mut hs = hs.into_owned();
        if road {
            for f in &mut hs.features {
                if *f == HexsideFeature::Road {
                    *f = HexsideFeature::Track;
                }
            }
        }
        if rail {
            hs.features.retain(|f| *f != HexsideFeature::Railroad);
        }
        Cow::Owned(hs)
    }

    /// Whether a hexside of `hex` carries `feature` as it now stands.
    fn hex_has(&self, data: &Data, hex: &HexId, feature: HexsideFeature) -> bool {
        data.map
            .neighbours(hex)
            .iter()
            .any(|n| self.hexside(data, hex, n).is_some_and(|hs| hs.has(feature)))
    }

    /// The checks on a port, mine, road or railway target.
    pub(super) fn air_ground_target(
        &self,
        data: &Data,
        target: &BombTarget,
    ) -> Result<Site, Illegal> {
        let (hex, ok, case, why) = match target {
            BombTarget::Port { hex } | BombTarget::Mine { hex } => (
                hex,
                port_level(data, hex).is_some(),
                "41.39",
                "there is no port there",
            ),
            BombTarget::Road { hex } => (
                hex,
                self.hex_has(data, hex, HexsideFeature::Road),
                "41.38",
                "there is no road there",
            ),
            BombTarget::Railway { hex } => (
                hex,
                self.hex_has(data, hex, HexsideFeature::Railroad),
                "41.38",
                "there is no railway there",
            ),
            _ => return Err(Illegal::new("41.3", "not a ground target")),
        };
        if !ok {
            return Err(Illegal::new(case, why));
        }
        Ok(Site::Hex(hex.clone()))
    }

    /// The strafing TacAir a side's flights put into a port (40.66).
    pub(super) fn air_port_strafing(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        flights: &[Flight],
    ) -> u32 {
        flights
            .iter()
            .filter(|f| {
                f.side == side
                    && matches!(&f.mission, Mission::Strafe { target: StrafeTarget::Port { hex: h } } if h == hex)
            })
            .flat_map(|f| &f.planes)
            .map(|id| self.air_type(data, *id).tac_air)
            .sum()
    }

    /// 41.39B: levels of efficiency lost, down to none.
    pub(super) fn air_damage_port(&mut self, data: &Data, hex: &HexId, levels: u32) {
        let Some(full) = port_level(data, hex) else {
            return;
        };
        let port = self.air_mut().ports.entry(hex.clone()).or_default();
        port.lost = (port.lost + levels).min(full);
        // 55.18: a raid that takes no level does not stop recovery.
        port.bombed |= levels > 0;
    }

    /// 41.39A: a die for each six planes, by their average bomb load; each
    /// success is a mine in the harbour. Planes short of a six lay none.
    pub(super) fn air_lay_mines(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        planes: &[u32],
        events: &mut Vec<Event>,
    ) {
        for six in planes.as_chunks::<6>().0 {
            let load = six
                .iter()
                .map(|id| self.air_type(data, *id).bomb)
                .sum::<u32>()
                / 6;
            let need = data
                .air
                .mining
                .iter()
                .find(|r| r.bombload.holds(load))
                .map_or(0, |r| r.mined);
            let die = self.rng.d6();
            let mined = u32::from(die) <= need;
            if mined {
                // With the Logistics Game the mine lies in its port, to
                // be swept by its engineers (55.27).
                let joint = self
                    .air_joint()
                    .then(|| crate::logistics::port_at(data, &Location::Hex(hex.clone())))
                    .flatten();
                match joint {
                    Some(port) => self.logistics.sea.closures.entry(port).or_default().mines += 1,
                    None => self.air_mut().ports.entry(hex.clone()).or_default().mines += 1,
                }
            }
            events.push(Event::Air(AirEvent::Bombed {
                side,
                hex: Some(hex.clone()),
                target: "harbour mining".to_owned(),
                points: load * 6,
                reading: die,
                result: if mined { "mined" } else { "no-effect" }.to_owned(),
            }));
        }
    }

    /// Who may rebuild a bombed road (24.53) or destroyed railway (24.61),
    /// never in a hex the enemy controls (24.55, 24.65). Stores are not
    /// kept under §32.
    pub(crate) fn repair_site(
        &self,
        data: &Data,
        player: Side,
        item: Item,
        hex: &HexId,
        builders: &[PieceId],
    ) -> Result<(), Illegal> {
        let rail = item == Item::RepairRailway;
        let case = if rail { "24.61" } else { "24.53" };
        let cut = self
            .air
            .as_ref()
            .is_some_and(|a| if rail { &a.rail_cut } else { &a.roads_cut }.contains(hex));
        if !cut {
            return Err(Illegal::new(case, format!("{hex} needs no rebuilding")));
        }
        let able = builders.len() == 1 && {
            let p = &self.pieces[&builders[0]];
            self.engineer_capable(data, p) || (!rail && self.infantry_battalion(data, p))
        };
        if !able {
            return Err(Illegal::new(
                case,
                if rail {
                    "a railway is rebuilt by one engineer unit or engineer HQ"
                } else {
                    "a road is rebuilt by one engineer unit or infantry battalion of 3+ TOE points"
                },
            ));
        }
        if data.map.hex(hex).map(|h| h.terrain) != Some(Terrain::MajorCity)
            && self.zoc_at(data, hex, player) != Zoc::Clear
        {
            return Err(Illegal::new(
                if rail { "24.65" } else { "24.55" },
                format!("{hex} is enemy-controlled"),
            ));
        }
        Ok(())
    }

    /// The hex rebuilt; an engineer also rebuilds up to two cut hexes next
    /// to it (24.53c, 24.63).
    pub(crate) fn repair_line(
        &mut self,
        data: &Data,
        side: Side,
        item: Item,
        builders: &[PieceId],
        hex: &HexId,
    ) {
        let engineer = builders.iter().any(|id| {
            self.pieces
                .get(id)
                .is_some_and(|p| self.engineer_capable(data, p))
        });
        let mut hexes = vec![hex.clone()];
        if engineer {
            let near: Vec<HexId> = data
                .map
                .neighbours(hex)
                .into_iter()
                .filter(|n| self.zoc_at(data, n, side) == Zoc::Clear)
                .collect();
            hexes.extend(near);
        }
        let air = self.air_mut();
        let cut = if item == Item::RepairRailway {
            &mut air.rail_cut
        } else {
            &mut air.roads_cut
        };
        let mut left = 3;
        for h in hexes {
            if left > 0 && cut.remove(&h) {
                left -= 1;
            }
        }
    }
}
