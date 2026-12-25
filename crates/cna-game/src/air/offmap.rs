//! The Commonwealth's air bases beyond the map (36.5): bombing lowers
//! them, never destroys them, and they are built up again on Malta's
//! construction table. Also the water pipeline as a strafing target
//! (40.67), which the works rules rebuild.

use super::Condition;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::PieceId;
use crate::piece::{Location, PieceKind};
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::scenario::Side;

impl GameState {
    /// Whether `id` is a Commonwealth base beyond the map that may be
    /// bombed in this game.
    pub(super) fn air_offmap_base(&self, data: &Data, id: &str) -> bool {
        self.modules.air_rules_2
            && data
                .air
                .off_map
                .commonwealth_bases
                .iter()
                .any(|b| b.id == id)
    }

    /// 36.5: one roll a Game-Turn gives the levels rebuilt among all the
    /// Commonwealth's bases off the map, the worst hit first.
    pub(super) fn air_build_offmap(&mut self, data: &Data) {
        if !self.modules.air_rules_2 {
            return;
        }
        let mut short: Vec<(u32, String)> = data
            .air
            .off_map
            .commonwealth_bases
            .iter()
            .filter_map(|b| {
                let now = self.air_ref().facilities.get(&b.id)?.level;
                let lost = b.max_squadrons?.saturating_sub(now);
                (lost > 0).then(|| (lost, b.id.clone()))
            })
            .collect();
        if short.is_empty() {
            return;
        }
        short.sort_by(|a, b| b.cmp(a));
        let mut built = data.air.malta.built(self.rng.d6());
        for (lost, id) in short {
            let n = built.min(lost);
            built -= n;
            self.air_mut()
                .facilities
                .get_mut(&id)
                .expect("listed")
                .level += n;
        }
    }

    /// The convoys attached to a crew that stand with it at `at`.
    pub(super) fn air_attached_at<'a>(
        &'a self,
        side: Side,
        at: &'a Location,
    ) -> impl Iterator<Item = PieceId> + 'a {
        self.air
            .iter()
            .flat_map(|a| &a.crew_trucks)
            .filter(move |(convoy, sgsu)| {
                self.pieces
                    .get(*convoy)
                    .is_some_and(|p| p.side == side && p.location == *at)
                    && matches!(at, Location::Hex(h) if self.air_crew_hex(sgsu).as_ref() == Some(h))
            })
            .map(|(convoy, _)| convoy.clone())
    }

    fn air_crew_hex(&self, sgsu: &str) -> Option<HexId> {
        let air = self.air_ref();
        let g = air.sgsus.get(sgsu)?;
        g.at.clone()
            .or_else(|| air.facilities.get(&g.facility)?.at.hex().cloned())
    }

    /// `AirOrder::CrewTrucks` (35.15).
    pub(super) fn air_crew_trucks(
        &mut self,
        player: Side,
        sgsu: &str,
        convoy: &PieceId,
        attach: bool,
    ) -> Result<Vec<Event>, Illegal> {
        let no = |why: &str| Err(Illegal::new("35.15", why.to_owned()));
        if !self.modules.air_rules_2 || !self.air_joint() {
            return no("trucks are attached only in a game with the Logistics Game");
        }
        if self
            .air_ref()
            .sgsus
            .get(sgsu)
            .is_none_or(|g| g.side != player)
        {
            return no("no SGSU of yours");
        }
        if !attach {
            if self.air_ref().crew_trucks.get(convoy).map(String::as_str) != Some(sgsu) {
                return no("those trucks are not attached to it");
            }
            self.air_mut().crew_trucks.remove(convoy);
            return Ok(Vec::new());
        }
        let here = self.air_crew_hex(sgsu);
        if !self.pieces.get(convoy).is_some_and(|p| {
            p.side == player && p.kind == PieceKind::Convoy && p.hex().cloned() == here
        }) || here.is_none()
        {
            return no("a truck convoy of yours in its hex");
        }
        self.air_mut()
            .crew_trucks
            .insert(convoy.clone(), sgsu.to_owned());
        Ok(Vec::new())
    }

    /// 45.62, 45.64: a fighter that limped home flies again once a Store
    /// and a Fuel Point have been spent on it at its field; until then it
    /// stays down.
    pub(super) fn air_pay_repairs(&mut self, data: &Data) {
        use crate::logistics::Supply;
        let now = self.air_now_stage();
        let due: Vec<(u32, Side, super::Site, String)> = self
            .air_ref()
            .aircraft
            .iter()
            .filter(|(_, a)| a.owes_repair && a.condition == Condition::Down && a.until <= now)
            .map(|(id, a)| {
                let air = self.air_ref();
                (
                    *id,
                    air.squadrons[&a.squadron].side,
                    air.facilities[&a.facility].at.clone(),
                    a.facility.clone(),
                )
            })
            .collect();
        for (id, side, at, facility) in due {
            // 35.14: a ground crew without its own supplies repairs nothing.
            if !self.air_can_repair(&facility) {
                continue;
            }
            if [Supply::Stores, Supply::Fuel]
                .into_iter()
                .any(|s| self.air_stock(data, side, &at, s) == 0)
            {
                continue;
            }
            for s in [Supply::Stores, Supply::Fuel] {
                self.air_spend(data, side, &at, s, 1);
            }
            let a = self.air_mut().aircraft.get_mut(&id).expect("listed");
            (a.condition, a.owes_repair, a.refitted) = (Condition::Active, false, false);
        }
    }

    /// 40.74: the anti-aircraft points left after `fighters` have drawn
    /// their fire.
    pub(super) fn air_suppressed(&self, points: u32, fighters: usize) -> u32 {
        points.saturating_sub(u32::try_from(fighters / 3).unwrap_or(u32::MAX))
    }

    /// 37.22: the first storm a flight between two hexes would pass
    /// through, by the path the engine flies it.
    pub(super) fn air_storm_on_way(&self, data: &Data, from: &HexId, to: &HexId) -> Option<HexId> {
        if !self.modules.air_rules_2 {
            return None;
        }
        super::air_path(data, from, to)
            .into_iter()
            .find(|h| self.air_storm(h))
    }

    /// Whether `side` has working pipeline in `hex` that is not the
    /// railway (40.67).
    pub(super) fn air_pipeline_target(&self, data: &Data, side: Side, hex: &HexId) -> bool {
        self.modules.air_rules_2
            && self.air_joint()
            && (self.laid_pipeline(data, side).contains(hex)
                || self.built_pipeline(data, side).contains(hex))
    }

    /// The enemy air facilities next to `firer` that its guns may shell
    /// (12.51, 12.54), as they are named to the barrage.
    pub(crate) fn air_shell_options(
        &self,
        data: &Data,
        side: Side,
        firer: &crate::piece::Piece,
    ) -> Vec<PieceId> {
        let (Some(air), Some(from), true) = (&self.air, firer.hex(), self.modules.air_rules_2)
        else {
            return Vec::new();
        };
        air.facilities
            .iter()
            .filter(|(_, f)| f.side != side && f.level > 0)
            .filter(|(_, f)| f.at.hex().is_some_and(|h| data.map.adjacent(from, h)))
            .map(|(id, _)| PieceId::from(format!("facility:{id}")))
            .collect()
    }

    /// Whether some gun of either side stands next to an enemy air
    /// facility, so that there is a barrage to fire with no enemy unit
    /// beside it (12.54).
    pub(crate) fn air_shelling_possible(&self, data: &Data) -> bool {
        self.pieces.values().any(|p| {
            !self.air_shell_options(data, p.side, p).is_empty()
                && self.raw_of(data, p, crate::combat::strength::Kind::Barrage) > 0
        })
    }
}
