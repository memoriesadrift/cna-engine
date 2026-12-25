//! Water pipelines (52.21-52.25, R-061): the railroad as pipeline and the
//! hexes a scenario lays at set-up (62.5, 63.73). Building and repairing
//! pipeline (52.24) is not built, so a hex once destroyed stays so.

use crate::data::Data;
use crate::piece::PieceKind;
use crate::state::GameState;
use cna_data::map::{HexId, HexsideFeature};
use cna_data::scenario::Side;
use std::collections::{BTreeSet, VecDeque};

/// The pipeline hexes the scenario lays, outward from the source.
fn laid(data: &Data) -> Vec<HexId> {
    listed(data, "pipeline_hexes_built")
}

fn listed(data: &Data, key: &str) -> Vec<HexId> {
    data.scenario
        .construction
        .as_ref()
        .and_then(|c| c.get(key))
        .map_or_else(Vec::new, hexes)
}

fn hexes(v: &serde_json::Value) -> Vec<HexId> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h.as_str().and_then(|h| HexId::parse(h).ok()))
        .collect()
}

impl GameState {
    /// Whether `hex` is `side`'s pipeline: unlimited water (52.21).
    pub(crate) fn on_pipeline(&self, data: &Data, side: Side, hex: &HexId) -> bool {
        // A scenario that names each side's railroad sources (63.73).
        let sources = data
            .scenario
            .construction
            .as_ref()
            .and_then(|c| c.get("railroad_pipeline_sources"));
        // Whether bombing has broken the railway (41.38).
        let bombed = !self.rail_cuts().is_empty();
        let rail = match sources {
            Some(s) => {
                let side_name = match side {
                    Side::Axis => "axis",
                    Side::Cw => "cw",
                };
                s.get(side_name).is_some_and(|s| {
                    self.rails_remembered(false, side, || self.rail_joined(data, &hexes(s)))
                        .contains(hex)
                })
            }
            // 52.22: every working railroad hex is Commonwealth pipeline.
            None => side == Side::Cw && self.cw_rail_pipeline(data).contains(hex),
        };
        // 52.25: laid pipeline fed from a railway hex that is cut off
        // carries nothing.
        let fed = || {
            !bombed
                || laid(data).first().is_none_or(|head| {
                    !self.railway(data).contains(head) || self.cw_rail_pipeline(data).contains(head)
                })
        };
        rail || (fed() && self.laid_pipeline(data, side).contains(hex))
            || self.built_pipeline(data, side).contains(hex)
    }

    /// The working run of the scenario's laid pipeline.
    pub(crate) fn laid_pipeline(&self, data: &Data, side: Side) -> Vec<HexId> {
        if side != Side::Cw {
            return Vec::new();
        }
        laid(data)
            .into_iter()
            .take_while(|h| !self.logistics.pipeline_destroyed.contains(h))
            .collect()
    }

    /// Every hex the scenario lays.
    pub(crate) fn laid_hexes(&self, data: &Data) -> Vec<HexId> {
        laid(data)
    }

    /// 52.22, 52.25: the Commonwealth's working railway; where it has
    /// been broken, only what still runs to Alexandria.
    fn cw_rail_pipeline(&self, data: &Data) -> std::sync::Arc<BTreeSet<HexId>> {
        self.rails_remembered(true, Side::Cw, || {
            let line = self.railway(data).into_iter();
            let cuts = self.rail_cuts();
            if cuts.is_empty() {
                return line.collect();
            }
            let east = data.map.place("alexandria-west").map(|p| p.hex.clone());
            let joined = self.rail_joined(data, east.as_slice());
            line.filter(|h| joined.contains(h) && !cuts.contains(h))
                .collect()
        })
    }

    /// Railway hexes broken from the air (41.38) or on the ground (12.53).
    pub(crate) fn rail_cuts(&self) -> std::borrow::Cow<'_, BTreeSet<HexId>> {
        use std::borrow::Cow;
        let ground = &self.works.rail_cut;
        match &self.air {
            Some(air) if ground.is_empty() => Cow::Borrowed(&air.rail_cut),
            Some(air) if !air.rail_cut.is_empty() => {
                Cow::Owned(ground.union(&air.rail_cut).cloned().collect())
            }
            _ => Cow::Borrowed(ground),
        }
    }

    /// The hexes a run of working railroad joins to one of `sources`,
    /// those among them.
    fn rail_joined(&self, data: &Data, sources: &[HexId]) -> BTreeSet<HexId> {
        let cut = &data.built.railroad_destroyed;
        let mut queue: VecDeque<HexId> = sources.iter().cloned().collect();
        let mut seen: BTreeSet<HexId> = queue.iter().cloned().collect();
        while let Some(at) = queue.pop_front() {
            for n in data.map.neighbours(&at) {
                let rail = !seen.contains(&n)
                    && !cut.contains(&n)
                    && self
                        .hexside(data, &at, &n)
                        .is_some_and(|hs| hs.has(HexsideFeature::Railroad));
                if rail {
                    seen.insert(n.clone());
                    queue.push_back(n);
                }
            }
        }
        seen
    }

    /// 52.25: laid pipeline an Axis combat unit stands on is destroyed.
    pub(crate) fn cut_pipelines(&mut self, data: &Data) {
        if !self.modules.logistics_game {
            return;
        }
        // Built pipeline falls to the other side's units (52.25).
        for (side, hexes) in &self.works.pipeline {
            for hex in hexes {
                if self
                    .pieces
                    .values()
                    .any(|p| p.side != *side && p.kind == PieceKind::Combat && p.hex() == Some(hex))
                {
                    self.logistics.pipeline_destroyed.insert(hex.clone());
                }
            }
        }
        for hex in laid(data) {
            let stood_on = self.pieces.values().any(|p| {
                p.side == Side::Axis && p.kind == PieceKind::Combat && p.hex() == Some(&hex)
            });
            if stood_on {
                self.logistics.pipeline_destroyed.insert(hex);
            }
        }
    }
}
