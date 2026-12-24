//! Building and repairing in play beyond the Land Game's forts and mines
//! (24.5–24.8, 36.x, 52.24), and the roads and railways a barrage cuts
//! (12.51, 12.53). All behind the `works_in_play` module.
//!
//! Work begins in phase C and counts at the end of an OpStage in which
//! its builders spent no CP, as 24.1x's projects do. In a logistics game
//! what the Construction Chart asks is spent as the work begins, from the
//! dumps in the hex and the first-line trucks of units there.

use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::logistics::{Stock, Supply};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::{GameState, Weather};
use cna_data::air::FacilityType;
use cna_data::cp::Cp;
use cna_data::map::{HexId, HexsideFeature, Terrain};
use cna_data::scenario::Side;
use cna_rules::movement::Weather as StepWeather;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The companies that lay new railway (24.61).
const RAILWAY_COMPANIES: [&str; 2] = ["unit:cw:10-nz-rr", "unit:cw:13-nz-rr"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Work {
    /// An unfinished road (24.5x).
    Road,
    /// The next hex of new railway (24.61, 24.62, 24.67).
    Railway,
    /// Track torn up by hand (24.66).
    TearUpRail,
    /// A hex of water pipeline, new or destroyed (52.24, 52.25).
    Pipeline,
    /// A new air landing strip (24.7x, Air Game).
    AirStrip,
    /// A new airfield (24.74, Air Game).
    Airfield,
    /// One capacity level of an air facility (24.76, Air Game).
    AirLevel,
    /// A temporary repair facility (24.83).
    RepairFacility,
}

/// Every work, for the view's offers.
pub const WORKS: [Work; 8] = [
    Work::Road,
    Work::Railway,
    Work::TearUpRail,
    Work::Pipeline,
    Work::AirStrip,
    Work::Airfield,
    Work::AirLevel,
    Work::RepairFacility,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkProject {
    pub side: Side,
    pub work: Work,
    pub builders: Vec<PieceId>,
    #[serde(default)]
    pub stages: u8,
    /// A builder was pinned this stage, which then does not count (24.23).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub halted: bool,
}

/// What play has built and broken.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Works {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<HexId, WorkProject>,
    /// Hexes whose unfinished roads have been built.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub roads: BTreeSet<HexId>,
    /// New railway, in the order laid, from the old head westward.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub railway: Vec<HexId>,
    /// Road and railway cut where there is no Air Game to keep it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub roads_cut: BTreeSet<HexId>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rail_cut: BTreeSet<HexId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pipeline: BTreeMap<Side, BTreeSet<HexId>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repair_facilities: BTreeMap<Side, BTreeSet<HexId>>,
    /// The Game-Turn each air facility was last raided (27.91).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub raided_fields: BTreeMap<String, u8>,
}

impl Works {
    pub fn is_empty(&self) -> bool {
        *self == Works::default()
    }
}

/// Where a work may begin, for the view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkOption {
    pub work: Work,
    pub hex: HexId,
    pub builders: Vec<PieceId>,
    pub stores: u32,
    pub fuel: u32,
}

impl GameState {
    /// What a road hex, an edge `feature` of which is unfinished, would
    /// gain.
    fn unfinished(&self, data: &Data, hex: &HexId, feature: HexsideFeature) -> bool {
        data.map
            .neighbours(hex)
            .iter()
            .any(|n| self.hexside(data, hex, n).is_some_and(|hs| hs.has(feature)))
    }

    fn enemy_holds(&self, data: &Data, hex: &HexId, side: Side) -> bool {
        self.pieces
            .values()
            .any(|p| p.side != side && p.kind.holds_ground() && p.hex() == Some(hex))
            || (!self.friendly_combat_in(hex, side, &[])
                && self.zoc_at(data, hex, side) != crate::zoc::Zoc::Clear)
    }

    /// The road hexes a work at `hex` would build: the hex and, for a
    /// battalion of engineers or a company with infantry, two beside it
    /// (24.53).
    fn road_reach(&self, data: &Data, side: Side, hex: &HexId, many: bool) -> Vec<HexId> {
        let buildable = |h: &HexId| {
            !self.works.roads.contains(h)
                && self.unfinished(data, h, HexsideFeature::UnfinishedRoad)
                && !self.enemy_holds(data, h, side)
        };
        let mut out: Vec<HexId> = Vec::new();
        if buildable(hex) {
            out.push(hex.clone());
        }
        if many {
            out.extend(
                data.map
                    .neighbours(hex)
                    .into_iter()
                    .filter(|n| {
                        buildable(n)
                            && data
                                .map
                                .hexside(hex, n)
                                .is_some_and(|hs| hs.has(HexsideFeature::UnfinishedRoad))
                    })
                    .take(2),
            );
        }
        out
    }

    /// The hex new railway may be laid in next (24.67): on from the last
    /// hex built, or, for the first, off the railhead. Mersa Matruh
    /// stands on a two-hex spur, so the first may leave the line a little
    /// short of its end; a train from the new track is then counted
    /// through the spur (see NOT_SIMULATED.md).
    fn next_rail(&self, data: &Data, hex: &HexId) -> bool {
        let line = self.railway(data);
        if line.contains(hex) {
            return false;
        }
        let from: Vec<&HexId> = match self.works.railway.last() {
            Some(h) => vec![h],
            None => line.iter().take(4).collect(),
        };
        from.into_iter().any(|h| {
            data.map
                .hexside(h, hex)
                .is_some_and(|s| s.has(HexsideFeature::UnfinishedRailroad))
        })
    }

    /// The pipeline hexes of `side` still joined to water (52.21–52.25).
    pub(crate) fn built_pipeline(&self, data: &Data, side: Side) -> BTreeSet<HexId> {
        let Some(built) = self.works.pipeline.get(&side) else {
            return BTreeSet::new();
        };
        let intact =
            |h: &HexId| built.contains(h) && !self.logistics.pipeline_destroyed.contains(h);
        let source = |h: &HexId| {
            data.map
                .hex(h)
                .is_some_and(|x| x.terrain == Terrain::MajorCity)
                || (side == Side::Cw && self.railway(data).contains(h))
                || self.laid_pipeline(data, side).contains(h)
        };
        let mut seen: BTreeSet<HexId> = built
            .iter()
            .filter(|h| intact(h))
            .filter(|h| source(h) || data.map.neighbours(h).iter().any(&source))
            .cloned()
            .collect();
        let mut queue: VecDeque<HexId> = seen.iter().cloned().collect();
        while let Some(at) = queue.pop_front() {
            for n in data.map.neighbours(&at) {
                if intact(&n) && seen.insert(n.clone()) {
                    queue.push_back(n);
                }
            }
        }
        seen
    }

    /// Whether a new pipeline hex may go in `hex` (52.22, 52.24).
    fn pipeline_site(&self, data: &Data, side: Side, hex: &HexId) -> bool {
        let has = self
            .works
            .pipeline
            .get(&side)
            .is_some_and(|p| p.contains(hex));
        if self.logistics.pipeline_destroyed.contains(hex) {
            return has || (side == Side::Cw && self.laid_hexes(data).contains(hex));
        }
        if has || self.on_pipeline(data, side, hex) {
            return false;
        }
        data.map.neighbours(hex).iter().any(|n| {
            data.map
                .hex(n)
                .is_some_and(|x| x.terrain == Terrain::MajorCity)
                || self.on_pipeline(data, side, n)
        })
    }

    /// The builders a work at `hex` needs, from those of `side` standing
    /// there, or why none will do.
    fn able(
        &self,
        data: &Data,
        side: Side,
        work: Work,
        builders: &[PieceId],
    ) -> Result<bool, Illegal> {
        let case = match work {
            Work::Road => "24.53",
            Work::Railway | Work::TearUpRail => "24.61",
            Work::Pipeline => "52.24",
            Work::AirStrip | Work::Airfield | Work::AirLevel => "24.72",
            Work::RepairFacility => "24.82",
        };
        let kind = |id: &PieceId| {
            let p = &self.pieces[id];
            p.nation
                .zip(p.id_code.as_deref())
                .and_then(|(n, code)| data.chars.row(n, code))
                .map(|r| r.unit_type.clone())
                .unwrap_or_default()
        };
        let engineer = |id: &PieceId| self.engineer_capable(data, &self.pieces[id]);
        let battalion = |id: &PieceId| kind(id).starts_with("Engineer Battalion");
        let foot = |id: &PieceId| self.infantry_battalion(data, &self.pieces[id]);

        let railway = |id: &PieceId| RAILWAY_COMPANIES.contains(&id.as_str());
        let one = builders.len() == 1;
        // Whether three road hexes are built, or (rail) a single company
        // takes two stages.
        let mut many = false;
        let fits = match work {
            Work::Road => {
                let pair = builders.len() == 2
                    && builders.iter().any(engineer)
                    && builders.iter().any(foot);
                many = pair || (one && battalion(&builders[0]));
                pair || (one && (engineer(&builders[0]) || foot(&builders[0])))
            }
            Work::Railway => {
                many = builders.len() == 2;
                side == Side::Cw
                    && (1..=2).contains(&builders.len())
                    && builders.iter().all(railway)
            }
            Work::TearUpRail => one && (engineer(&builders[0]) || foot(&builders[0])),
            Work::Pipeline => {
                one && engineer(&builders[0])
                    && (battalion(&builders[0])
                        || (side == Side::Cw && self.pieces[&builders[0]].kind == PieceKind::Hq))
            }
            // Squadron ground crews build too (24.72), but are no pieces
            // here: not built.
            Work::AirStrip | Work::AirLevel => one && engineer(&builders[0]),
            Work::Airfield => {
                one && (battalion(&builders[0])
                    || (side == Side::Cw
                        && self.pieces[&builders[0]].kind == PieceKind::Hq
                        && engineer(&builders[0])))
            }
            Work::RepairFacility => one && engineer(&builders[0]),
        };
        if fits {
            Ok(many)
        } else {
            Err(Illegal::new(case, "these are not the units that do it"))
        }
    }

    /// The site's own tests; returns what the chart asks to be spent.
    fn work_site(
        &self,
        data: &Data,
        side: Side,
        work: Work,
        hex: &HexId,
        many: bool,
    ) -> Result<Stock, Illegal> {
        let mut cost = Stock::default();
        let no = |case, why: String| Err(Illegal::new(case, why));
        let terrain = data.map.hex(hex).map(|h| h.terrain);
        let open_ground = matches!(
            terrain,
            Some(
                Terrain::Clear
                    | Terrain::Rough
                    | Terrain::MajorCity
                    | Terrain::Desert
                    | Terrain::Gravel
            )
        );
        let facility_here = || {
            self.air
                .as_ref()
                .is_some_and(|a| a.facilities.values().any(|f| f.at.hex() == Some(hex)))
        };
        if work != Work::TearUpRail && self.enemy_holds(data, hex, side) {
            return no("24.73", format!("{hex} is enemy-controlled"));
        }
        match work {
            Work::Road => {
                let n = self.road_reach(data, side, hex, many).len() as u32;
                if n == 0 {
                    return no("24.51", format!("{hex} has no unfinished road to build"));
                }
                cost.stores = 2 * n;
            }
            Work::Railway => {
                if !self.next_rail(data, hex) {
                    return no(
                        "24.67",
                        format!("{hex} is not the next hex beyond the railhead"),
                    );
                }
                cost.stores = 1;
            }
            Work::TearUpRail => {
                if !self.unfinished(data, hex, HexsideFeature::Railroad) || self.rail_is_cut(hex) {
                    return no("24.66", format!("{hex} has no track to tear up"));
                }
            }
            Work::Pipeline => {
                if !self.modules.logistics_game {
                    return no("52.24", "pipelines belong to the Logistics Game".into());
                }
                if !self.pipeline_site(data, side, hex) {
                    return no(
                        "52.22",
                        format!("no pipeline may be built or repaired in {hex}"),
                    );
                }
                if self
                    .works
                    .projects
                    .values()
                    .any(|p| p.side == side && p.work == Work::Pipeline)
                {
                    return no("52.24", "one hex of pipeline in an OpStage".into());
                }
                cost.stores = 10;
            }
            Work::AirStrip | Work::Airfield => {
                if self.air.is_none() {
                    return no("24.71", "air facilities belong to the Air Game".into());
                }
                if !open_ground {
                    return no("24.73", format!("{hex} will not take an air facility"));
                }
                if facility_here() {
                    return no("24.79", format!("{hex} has an air facility already"));
                }
                (cost.fuel, cost.stores) = if work == Work::Airfield {
                    (50, 100)
                } else {
                    (10, 20)
                };
            }
            Work::AirLevel => {
                let damaged = self.air.as_ref().is_some_and(|a| {
                    a.facilities.values().any(|f| {
                        f.side == side && f.at.hex() == Some(hex) && f.level < f.kind.max_capacity()
                    })
                });
                if !damaged {
                    return no(
                        "36.12",
                        format!("no facility of yours in {hex} lacks a level"),
                    );
                }
                (cost.fuel, cost.stores) = (10, 20);
            }
            Work::RepairFacility => {
                if !matches!(terrain, Some(Terrain::MajorCity)) && !village(data, hex) {
                    return no("24.85", format!("{hex} is no city or village"));
                }
                let all = self.repair_facilities(data, side);
                if all.contains_key(hex) {
                    return no("24.85", format!("{hex} has a repair facility"));
                }
                let temporary = all
                    .values()
                    .filter(|k| **k == cna_data::scenario::FacilityKind::Temporary)
                    .count();
                // Those going up count too.
                let going_up = self
                    .works
                    .projects
                    .values()
                    .filter(|p| p.side == side && p.work == Work::RepairFacility)
                    .count();
                if temporary + going_up >= 2 {
                    return no("24.85", "two temporary facilities at most".into());
                }
                (cost.fuel, cost.stores) = (150, 250);
            }
        }
        Ok(cost)
    }

    pub(crate) fn rail_is_cut(&self, hex: &HexId) -> bool {
        self.line_is_cut(hex, true)
    }

    pub(crate) fn line_is_cut(&self, hex: &HexId, rail: bool) -> bool {
        let own = if rail {
            &self.works.rail_cut
        } else {
            &self.works.roads_cut
        };
        own.contains(hex)
            || self
                .air
                .as_ref()
                .is_some_and(|a| if rail { &a.rail_cut } else { &a.roads_cut }.contains(hex))
    }

    /// Mends the line in `hex`; whether it was cut.
    pub(crate) fn mend_line(&mut self, hex: &HexId, rail: bool) -> bool {
        let own = if rail {
            &mut self.works.rail_cut
        } else {
            &mut self.works.roads_cut
        };
        let mine = own.remove(hex);
        let air = self.air.as_mut().is_some_and(|a| {
            if rail {
                a.rail_cut.remove(hex)
            } else {
                a.roads_cut.remove(hex)
            }
        });
        mine || air
    }

    /// The cut hexes one rebuilding at `hex` would mend, three at most.
    pub(crate) fn cut_reach(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        rail: bool,
        many: bool,
    ) -> u32 {
        let mut n = u32::from(self.line_is_cut(hex, rail));
        if many {
            n += data
                .map
                .neighbours(hex)
                .iter()
                .filter(|h| {
                    self.line_is_cut(h, rail)
                        && self.zoc_at(data, h, side) == crate::zoc::Zoc::Clear
                })
                .count() as u32;
        }
        n.min(3)
    }

    /// Spends what a work asks at `hex` in a logistics game, or refuses;
    /// nothing is taken unless all of it is there (24.12).
    pub(crate) fn pay_works(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        cost: Stock,
    ) -> Result<Option<Event>, Illegal> {
        if !self.modules.works_in_play || !self.modules.logistics_game || cost.is_empty() {
            return Ok(None);
        }
        for s in crate::logistics::SUPPLIES {
            let have = self.hex_supply(side, hex, s);
            if have < cost.get(s) {
                return Err(Illegal::new(
                    "24.12",
                    format!(
                        "the work needs {} {s:?} in {hex}: {have} are there",
                        cost.get(s)
                    ),
                ));
            }
        }
        for s in crate::logistics::SUPPLIES {
            self.spend_hex_supply(data, side, hex, s, cost.get(s));
        }
        Ok(Some(Event::WorksSupplied {
            side,
            hex: hex.clone(),
            stock: cost,
        }))
    }

    /// 24.21: in hot weather a site spends 10 Water Points for a stage to
    /// count; where water has no end it takes none. Whether it counts.
    pub(crate) fn water_the_site(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        events: &mut Vec<Event>,
    ) -> bool {
        if !matches!(self.weather, Weather::Hot)
            || self.unlimited_water(data, side, &Location::Hex(hex.clone()))
        {
            return true;
        }
        let cost = Stock {
            water: 10,
            ..Stock::default()
        };
        match self.pay_works(data, side, hex, cost) {
            Ok(paid) => {
                events.extend(paid);
                true
            }
            Err(_) => false,
        }
    }

    /// `Order::StartWork` (24.1x).
    pub(crate) fn start_work(
        &mut self,
        data: &Data,
        player: Side,
        work: Work,
        hex: &HexId,
        builders: &[PieceId],
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.works_in_play || self.clock.phase != Phase::Organisation {
            return Err(Illegal::new(
                "24.11",
                format!(
                    "work begins in phase C's construction segment, not at {}",
                    self.clock
                ),
            ));
        }
        for id in builders {
            let Some(p) = self.pieces.get(id).filter(|p| p.side == player) else {
                return Err(Illegal::new(
                    "24.11",
                    format!("{id} is not one of {player}'s"),
                ));
            };
            if p.hex() != Some(hex) {
                return Err(Illegal::new("24.11", format!("{id} is not in {hex}")));
            }
            if self.projects.values().any(|j| j.builders.contains(id))
                || self
                    .works
                    .projects
                    .values()
                    .any(|j| j.builders.contains(id))
            {
                return Err(Illegal::new("24.13", format!("{id} is already building")));
            }
        }
        if builders.is_empty() {
            return Err(Illegal::new("24.11", "no builders"));
        }
        if self.works.projects.contains_key(hex) {
            return Err(Illegal::new(
                "24.47",
                format!("work is already under way in {hex}"),
            ));
        }
        if self.projects.contains_key(hex) {
            return Err(Illegal::new("24.46", format!("{hex} is being built in")));
        }
        let many = self.able(data, player, work, builders)?;
        let cost = self.work_site(data, player, work, hex, many)?;
        let paid = self.pay_works(data, player, hex, cost)?;
        self.works.projects.insert(
            hex.clone(),
            WorkProject {
                side: player,
                work,
                builders: builders.to_vec(),
                stages: 0,
                halted: false,
            },
        );
        let mut events: Vec<Event> = paid.into_iter().collect();
        events.push(Event::WorkBegun {
            side: player,
            work,
            hex: hex.clone(),
        });
        Ok(events)
    }

    /// The stages a project needs (24.17, 24.62, 24.74, 24.83).
    fn stages_of(project: &WorkProject) -> u8 {
        match project.work {
            Work::Railway if project.builders.len() == 1 => 2,
            Work::Airfield | Work::RepairFacility => 3,
            _ => 1,
        }
    }

    /// The end of an OpStage: idle builders' work counts, and finished
    /// work stands.
    pub(crate) fn count_works(&mut self, data: &Data, events: &mut Vec<Event>) {
        if !self.modules.works_in_play {
            return;
        }
        let hexes: Vec<HexId> = self.works.projects.keys().cloned().collect();
        for hex in hexes {
            let p = self.works.projects[&hex].clone();
            let present = p
                .builders
                .iter()
                .all(|id| self.pieces.get(id).is_some_and(|b| b.hex() == Some(&hex)));
            if !present {
                self.works.projects.remove(&hex);
                events.push(Event::WorkEnded {
                    side: p.side,
                    work: p.work,
                    hex,
                    built: false,
                });
                continue;
            }
            let idle = p
                .builders
                .iter()
                .all(|id| self.pieces[id].cp_spent == Cp::ZERO);
            let halted =
                std::mem::take(&mut self.works.projects.get_mut(&hex).expect("listed").halted);
            if halted
                || !idle
                || self.weather_at(&hex) != StepWeather::Normal
                || !self.water_the_site(data, p.side, &hex, events)
            {
                continue;
            }
            if p.stages + 1 < Self::stages_of(&p) {
                self.works.projects.get_mut(&hex).expect("listed").stages += 1;
                continue;
            }
            self.works.projects.remove(&hex);
            self.finish_work(data, &p, &hex);
            events.push(Event::WorkEnded {
                side: p.side,
                work: p.work,
                hex,
                built: true,
            });
        }
    }

    fn finish_work(&mut self, data: &Data, p: &WorkProject, hex: &HexId) {
        match p.work {
            Work::Road => {
                let many = p.builders.len() == 2
                    || p.builders.first().is_some_and(|id| {
                        let b = &self.pieces[id];
                        b.nation
                            .zip(b.id_code.as_deref())
                            .and_then(|(n, c)| data.chars.row(n, c))
                            .is_some_and(|r| r.unit_type.starts_with("Engineer Battalion"))
                    });
                let built = self.road_reach(data, p.side, hex, many);
                self.works.roads.extend(built);
            }
            Work::Railway => {
                if self.next_rail(data, hex) {
                    self.works.railway.push(hex.clone());
                }
            }
            Work::TearUpRail => self.cut_line(hex, true),
            Work::Pipeline => {
                self.logistics.pipeline_destroyed.remove(hex);
                self.works
                    .pipeline
                    .entry(p.side)
                    .or_default()
                    .insert(hex.clone());
            }
            Work::AirStrip | Work::Airfield => {
                let kind = if p.work == Work::Airfield {
                    FacilityType::Airfield
                } else {
                    FacilityType::LandingStrip
                };
                let id = format!("built-{hex}");
                if let Some(air) = self.air.as_mut() {
                    air.facilities.insert(
                        id,
                        crate::air::Facility {
                            side: p.side,
                            name: format!("Field at {hex}"),
                            kind,
                            at: crate::air::Site::Hex(hex.clone()),
                            level: kind.max_capacity(),
                            busy: Default::default(),
                        },
                    );
                }
            }
            Work::AirLevel => {
                if let Some(air) = self.air.as_mut()
                    && let Some(f) = air.facilities.values_mut().find(|f| {
                        f.side == p.side
                            && f.at.hex() == Some(hex)
                            && f.level < f.kind.max_capacity()
                    })
                {
                    f.level += 1;
                }
            }
            Work::RepairFacility => {
                self.works
                    .repair_facilities
                    .entry(p.side)
                    .or_default()
                    .insert(hex.clone());
            }
        }
    }

    /// Cuts the road or the railway in `hex` (12.53, 24.66).
    pub(crate) fn cut_line(&mut self, hex: &HexId, rail: bool) {
        // The Air Game keeps its own record, which its repairs clear.
        let (roads, rails) = match self.air.as_mut() {
            Some(a) => (&mut a.roads_cut, &mut a.rail_cut),
            None => (&mut self.works.roads_cut, &mut self.works.rail_cut),
        };
        if rail { rails } else { roads }.insert(hex.clone());
    }

    /// Where `side` may begin work now, and with whom.
    pub fn building_options(&self, data: &Data, side: Side) -> Vec<WorkOption> {
        if !self.modules.works_in_play
            || self.clock.phase != Phase::Organisation
            || self.pending.is_some()
            || self.to_act() != Some(side)
        {
            return Vec::new();
        }
        let mut hexes: BTreeMap<HexId, Vec<PieceId>> = BTreeMap::new();
        for p in self.pieces.values().filter(|p| p.side == side) {
            if let Some(h) = p.hex()
                && matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
            {
                hexes.entry(h.clone()).or_default().push(p.id.clone());
            }
        }
        let mut out = Vec::new();
        for (hex, here) in hexes {
            if self.works.projects.contains_key(&hex) {
                continue;
            }
            let free: Vec<&PieceId> = here
                .iter()
                .filter(|id| {
                    !self.projects.values().any(|j| j.builders.contains(id))
                        && !self
                            .works
                            .projects
                            .values()
                            .any(|j| j.builders.contains(id))
                })
                .collect();
            for work in WORKS {
                // One builder, else the first pair that serves; the pair
                // that does more is preferred.
                let singles = free.iter().map(|a| vec![(*a).clone()]);
                let pairs = free.iter().enumerate().flat_map(|(i, a)| {
                    free[i + 1..]
                        .iter()
                        .map(move |b| vec![(*a).clone(), (*b).clone()])
                });
                let chosen = pairs
                    .chain(singles)
                    .find_map(|b| Some((self.able(data, side, work, &b).ok()?, b)));
                let Some((many, builders)) = chosen else {
                    continue;
                };
                if let Ok(cost) = self.work_site(data, side, work, &hex, many) {
                    let supplied = !self.modules.logistics_game
                        || crate::logistics::SUPPLIES
                            .iter()
                            .all(|s| self.hex_supply(side, &hex, *s) >= cost.get(*s));
                    if supplied {
                        out.push(WorkOption {
                            work,
                            hex: hex.clone(),
                            builders,
                            stores: cost.stores,
                            fuel: cost.fuel,
                        });
                    }
                }
            }
        }
        out
    }

    /// The fuel or stores `side` has to hand in `hex`: its dumps there and
    /// its units' first-line trucks.
    pub(crate) fn hex_supply(&self, side: Side, hex: &HexId, what: Supply) -> u32 {
        self.air_holders_held(side, hex, what)
    }
}

fn village(data: &Data, hex: &HexId) -> bool {
    data.map
        .places()
        .any(|p| p.kind == cna_data::map::PlaceKind::Village && p.hexes.contains(hex))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movement::test_support::pid;
    use crate::piece::Location;
    use crate::state::Modules;
    use crate::state::test_support::auto_place;

    fn graziani() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    /// Phase C with every module on; `ids` stood at `at`.
    fn stood(data: &Data, at: &HexId, ids: &[&str]) -> (GameState, Vec<PieceId>) {
        let mut state = GameState::with_modules(data, 3, Modules::LOGISTICS).unwrap();
        auto_place(data, &mut state);
        state.pending = None;
        state.clock.phase = Phase::Organisation;
        let ids: Vec<PieceId> = ids.iter().map(|i| pid(i)).collect();
        for id in &ids {
            state.pieces.get_mut(id).unwrap().location = Location::Hex(at.clone());
        }
        (state, ids)
    }

    const ENGINEERS: &str = "unit:it:201st-engineer-bn";
    const INFANTRY: &str = "unit:it:ix-libyan-bn";

    fn beside(data: &Data, feature: HexsideFeature) -> HexId {
        data.map
            .hexes()
            .map(|h| h.id.clone())
            .find(|h| {
                let sides: Vec<_> = data
                    .map
                    .neighbours(h)
                    .iter()
                    .filter_map(|n| data.map.hexside(h, n))
                    .collect();
                sides.iter().any(|s| s.has(feature))
                    && (feature == HexsideFeature::Road
                        || !sides.iter().any(|s| s.has(HexsideFeature::Road)))
            })
            .expect("the map has one")
    }

    fn has(state: &GameState, data: &Data, at: &HexId, feature: HexsideFeature) -> bool {
        data.map
            .neighbours(at)
            .iter()
            .any(|n| state.hexside(data, at, n).is_some_and(|s| s.has(feature)))
    }

    fn work(state: &mut GameState, data: &Data, side: Side) {
        let mut events = Vec::new();
        for p in state.pieces.values_mut().filter(|p| p.side == side) {
            p.cp_spent = Cp::ZERO;
        }
        state.count_works(data, &mut events);
    }

    #[test]
    fn an_unfinished_road_is_built_for_stores_24_5x() {
        let data = graziani();
        let at = beside(&data, HexsideFeature::UnfinishedRoad);
        let (mut state, ids) = stood(&data, &at, &[ENGINEERS, INFANTRY]);
        assert!(!has(&state, &data, &at, HexsideFeature::Road));
        // Without stores to hand it does not begin (24.12).
        let begin = |s: &mut GameState| s.start_work(&data, Side::Axis, Work::Road, &at, &ids);
        for id in &ids {
            if let Some(lot) = state.logistics.lots.get_mut(id) {
                lot.cargo.stores = 0;
            }
        }
        state.logistics.dumps.clear();
        assert_eq!(begin(&mut state).unwrap_err().case, "24.12");
        state.modules.logistics_game = false;
        begin(&mut state).unwrap();
        assert_eq!(begin(&mut state).unwrap_err().case, "24.13");
        work(&mut state, &data, Side::Axis);
        assert!(has(&state, &data, &at, HexsideFeature::Road));
        assert!(state.works.projects.is_empty());
    }

    #[test]
    fn work_spends_the_charts_stores_from_the_hex_24_12() {
        let data = graziani();
        let at = beside(&data, HexsideFeature::UnfinishedRoad);
        let (mut state, ids) = stood(&data, &at, &[ENGINEERS]);
        state
            .logistics
            .lots
            .entry(ids[0].clone())
            .or_default()
            .cargo
            .stores = 9;
        let before = state.hex_supply(Side::Axis, &at, Supply::Stores);
        assert!(before >= 2, "the engineers' trucks carry stores");
        state
            .start_work(&data, Side::Axis, Work::Road, &at, &ids)
            .unwrap();
        // A battalion of engineers builds its hex and up to two beside it,
        // two stores each (24.53).
        let hexes = state.road_reach(&data, Side::Axis, &at, true).len() as u32;
        assert_eq!(
            state.hex_supply(Side::Axis, &at, Supply::Stores),
            before - 2 * hexes
        );
    }

    #[test]
    fn the_new_zealanders_extend_the_railway_from_its_head_24_67() {
        let data = graziani();
        let mut probe = GameState::with_modules(&data, 3, Modules::ALL).unwrap();
        let at = data
            .map
            .hexes()
            .map(|h| h.id.clone())
            .find(|h| probe.next_rail(&data, h))
            .expect("unfinished railway goes on westward");
        let company = pid("unit:cw:10-nz-rr");
        // The company arrives later in the campaign.
        let mut p = probe
            .pieces
            .values()
            .find(|p| p.side == Side::Cw)
            .expect("a unit")
            .clone();
        p.id = company.clone();
        p.location = Location::Hex(at.clone());
        probe.pieces.insert(company.clone(), p);
        probe.pending = None;
        probe.clock.phase = Phase::Organisation;
        probe
            .start_work(
                &data,
                Side::Cw,
                Work::Railway,
                &at,
                std::slice::from_ref(&company),
            )
            .unwrap();
        work(&mut probe, &data, Side::Cw);
        assert!(
            probe.railway(&data)[0] != at,
            "one company takes two stages (24.62)"
        );
        work(&mut probe, &data, Side::Cw);
        assert_eq!(probe.railway(&data)[0], at);
        assert!(has(&probe, &data, &at, HexsideFeature::Railroad));
    }

    #[test]
    fn a_barrage_can_cut_a_road_and_rebuilding_mends_it_12_53() {
        let data = graziani();
        let at = beside(&data, HexsideFeature::Road);
        let (mut state, _) = stood(&data, &at, &[]);
        let target = crate::combat::bombard::line_target(&at, false);
        assert!(state.facility(Side::Axis, &target).is_some());
        state.cut_line(&at, false);
        assert!(!has(&state, &data, &at, HexsideFeature::Road));
        assert_eq!(state.cut_reach(&data, Side::Axis, &at, false, false), 1);
        assert!(state.mend_line(&at, false));
        assert!(has(&state, &data, &at, HexsideFeature::Road));
        // The table's high columns do cut.
        assert!((11..=66).any(|d| data.road_bombardment.by_barrage(20, d) == Some(1)));
        state.modules.works_in_play = false;
        assert!(state.facility(Side::Axis, &target).is_none());
    }

    #[test]
    fn new_railway_carries_water_at_once_though_the_line_was_asked_about_before_52_22() {
        let data = graziani();
        let city = data.map.place("mersa-matruh").unwrap().hex.clone();
        let (mut state, _) = stood(&data, &city, &[ENGINEERS]);
        let at = data
            .map
            .neighbours(&city)
            .into_iter()
            .find(|h| !state.on_pipeline(&data, Side::Cw, h))
            .expect("a hex off the line");
        state.works.railway.push(at.clone());
        assert!(state.on_pipeline(&data, Side::Cw, &at));
    }

    #[test]
    fn pipeline_built_from_a_city_carries_water_until_the_enemy_stands_on_it_52_2x() {
        let data = graziani();
        let city = data
            .map
            .hexes()
            .find(|h| h.terrain == Terrain::MajorCity && !data.map.neighbours(&h.id).is_empty())
            .expect("a city")
            .id
            .clone();
        let (mut state, ids) = stood(&data, &city, &[ENGINEERS]);
        let at = data
            .map
            .neighbours(&city)
            .into_iter()
            .find(|h| {
                data.map.hex(h).is_some_and(|x| x.terrain != Terrain::Sea)
                    && !state.on_pipeline(&data, Side::Axis, h)
            })
            .expect("land beside it");
        state.pieces.get_mut(&ids[0]).unwrap().location = Location::Hex(at.clone());
        state.pieces.retain(|_, p| p.side == Side::Axis);
        state
            .logistics
            .lots
            .entry(ids[0].clone())
            .or_default()
            .cargo
            .stores = 10;
        state
            .start_work(&data, Side::Axis, Work::Pipeline, &at, &ids)
            .unwrap();
        work(&mut state, &data, Side::Axis);
        assert!(state.on_pipeline(&data, Side::Axis, &at));
        assert!(!state.on_pipeline(&data, Side::Cw, &at));
        state.logistics.pipeline_destroyed.insert(at.clone());
        assert!(!state.on_pipeline(&data, Side::Axis, &at));
        assert!(
            state.pipeline_site(&data, Side::Axis, &at),
            "it may be repaired"
        );
    }

    #[test]
    fn work_under_way_is_hidden_from_the_enemy() {
        let data = graziani();
        let at = beside(&data, HexsideFeature::UnfinishedRoad);
        let (mut state, ids) = stood(&data, &at, &[ENGINEERS]);
        state.modules.logistics_game = false;
        state
            .start_work(&data, Side::Axis, Work::Road, &at, &ids)
            .unwrap();
        let seen = |s: &GameState, side| {
            let aliases = crate::view::Aliases::new([1; 32]);
            crate::view::view_for(s, &data, &aliases, Some(side), false)
                .unwrap()
                .to_string()
        };
        let mine = seen(&state, Side::Axis);
        let theirs = seen(&state, Side::Cw);
        assert!(mine.contains("\"work\":\"road\""));
        assert!(!theirs.contains("\"work\":\"road\""));
    }
}
