//! The second round of Land rules, behind `Modules::land_rules_2`:
//! Layforce and the SAS (27.7, 27.8), troops and supply units by sea
//! (30.5, 32.35, 32.36). Every order here is optional: none is ever
//! pending, so no game waits on one.

mod assault_rules;
pub(crate) mod commandos;
mod valletta;
pub(crate) use commandos::SAS;
mod escapees;
mod sealift;

pub use commandos::{AirfieldRaid, CommandoOptions};
pub use sealift::{SeaMoveOptions, SupplyShipOptions};

use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::PieceId;
use crate::piece::PieceKind;
use crate::state::GameState;
use cna_data::characteristics::Equivalent;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_data::time::GameTime;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LandOrder {
    /// 27.72, 27.77, 27.83: a Fleet ship lands Layforce or the SAS.
    LandCommando {
        piece: PieceId,
        ship: PieceId,
        hex: HexId,
    },
    /// 27.77: Layforce goes back aboard and the ship sails home.
    EmbarkCommando { piece: PieceId, ship: PieceId },
    /// 27.85: the SAS raids the air facility it stands on.
    RaidAirfield { piece: PieceId, facility: String },
    /// 30.51: the Commonwealth moves troops from port to port.
    SeaMove {
        pieces: Vec<PieceId>,
        from: String,
        to: String,
    },
    /// 15.17: whether the sender's guns and others with parenthesised
    /// ratings take a share of its close-assault losses, from now on.
    GunsAbsorb { on: bool },
    /// 16.45: whether a dummy tank formation is reported to a patrol as a
    /// tank battalion, a standing choice.
    DummyReport { on: bool },
    /// 30.18: a ship passes between Alexandria and Valletta.
    Valletta { ship: PieceId },
    /// 27.76, 27.89: a commando in Alexandria takes back lost points.
    ReplaceCommando { piece: PieceId, points: u32 },
    /// 16.51: what to add to each TOE strength told to a patrol, a
    /// standing choice from -2 to 2.
    PatrolReport { bias: i8 },
    /// 32.35, 32.36: a supply unit goes by sea.
    ShipSupplyUnit { piece: PieceId, to: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LandEvent {
    CommandoLanded {
        piece: PieceId,
        ship: PieceId,
        hex: HexId,
        cp: u32,
    },
    CommandoEmbarked {
        piece: PieceId,
        ship: PieceId,
        hex: HexId,
    },
    /// Both sides learn that the raid happened and its die.
    AirfieldRaided {
        piece: PieceId,
        facility: String,
        die: u8,
        percent: u32,
    },
    /// The planes lost, for their owner only (3.61).
    AirfieldLosses {
        side: Side,
        facility: String,
        destroyed: u32,
    },
    TroopsShipped {
        pieces: Vec<PieceId>,
        from: String,
        to: String,
    },
    GunsAbsorbSet {
        side: Side,
        on: bool,
    },
    CommandoRetraining {
        piece: PieceId,
        points: u32,
        stages: u32,
    },
    CommandoRetrained {
        piece: PieceId,
        points: u32,
    },
    ShipPassage {
        ship: PieceId,
        to_valletta: bool,
    },
    DummyReportSet {
        side: Side,
        on: bool,
    },
    PatrolReportSet {
        side: Side,
        bias: i8,
    },
    SupplyUnitShipped {
        side: Side,
        piece: PieceId,
        from: String,
        to: String,
    },
}

impl LandEvent {
    /// The one side that sees it, or none where both do (3.61).
    pub(crate) fn owner(&self) -> Option<Side> {
        match self {
            LandEvent::AirfieldLosses { side, .. }
            | LandEvent::GunsAbsorbSet { side, .. }
            | LandEvent::PatrolReportSet { side, .. }
            | LandEvent::DummyReportSet { side, .. } => Some(*side),
            LandEvent::CommandoRetraining { .. } | LandEvent::CommandoRetrained { .. } => {
                Some(Side::Cw)
            }
            _ => None,
        }
    }
}

/// What these cases remember between orders.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Land2State {
    /// The sides whose dummy tanks are reported to patrols (16.45).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub dummy_reports: BTreeSet<Side>,
    /// The ships between Alexandria and Valletta, and the OpStage they
    /// left (30.18).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub passage: BTreeMap<PieceId, GameTime>,
    /// Commandos training replacements: points and OpStages to go.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retraining: BTreeMap<PieceId, (u32, u32)>,
    /// What each side adds to the strengths it tells a patrol (16.51).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub report_bias: BTreeMap<Side, i8>,
    /// Escapees already noted as back, by side (28.24).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub escapees_noted: BTreeMap<Side, u32>,
    /// Escapees serving their month: side, points, the Game-Turn due.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returning: Vec<(Side, u32, u8)>,
    /// The sides whose guns take a share of assault losses (15.17).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub guns_absorb: BTreeSet<Side>,
    /// The OpStage each commando came to Alexandria (27.73).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub in_alexandria: BTreeMap<PieceId, GameTime>,
    /// The last OpStage a landed commando needs no supply (27.74, 27.84).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub supplied_through: BTreeMap<PieceId, GameTime>,
    /// The SAS's last airfield raid (27.87).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_airfield_raid: Option<GameTime>,
    /// Ports that have made their transfer, and when (30.52, 32.36).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub port_used: BTreeMap<String, GameTime>,
    /// Stacking points shipped into a port, and when (30.57).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub troops_landed: BTreeMap<String, (GameTime, u32)>,
    /// Axis supply units shipped, and when (32.35).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_shipped: Option<(GameTime, u32)>,
    /// The last of them, which sails once an OpStage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_last_shipped: Option<(GameTime, PieceId)>,
    /// The Commonwealth's supply unit by sea this OpStage (32.36).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cw_shipped: Option<GameTime>,
}

impl Land2State {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The OpStage's number, counting from the game's first.
pub(crate) fn stage_number(t: GameTime) -> u32 {
    u32::from(t.game_turn) * 3 + u32::from(t.opstage)
}

impl GameState {
    pub(crate) fn now(&self) -> GameTime {
        GameTime::new(self.clock.game_turn, self.clock.stage)
    }

    pub(crate) fn land_order(
        &mut self,
        data: &Data,
        player: Side,
        order: &LandOrder,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.land_rules_2 {
            return Err(Illegal::new(
                "27.7",
                "these rules are not in this game".to_owned(),
            ));
        }
        if self.pending.is_some() && !matches!(order, LandOrder::EmbarkCommando { .. }) {
            return Err(self.pending_refusal().expect("pending"));
        }
        match order {
            LandOrder::LandCommando { piece, ship, hex } => {
                self.land_commando(data, player, piece, ship, hex)
            }
            LandOrder::EmbarkCommando { piece, ship } => {
                self.embark_commando(data, player, piece, ship)
            }
            LandOrder::RaidAirfield { piece, facility } => {
                self.raid_airfield(data, player, piece, facility)
            }
            LandOrder::SeaMove { pieces, from, to } => {
                self.sea_move(data, player, pieces, from, to)
            }
            LandOrder::PatrolReport { bias } => {
                if !(-2..=2).contains(bias) {
                    return Err(Illegal {
                        case: "16.51",
                        reason: "a strength is told within two of the truth".into(),
                    });
                }
                if *bias == 0 {
                    self.land2.report_bias.remove(&player);
                } else {
                    self.land2.report_bias.insert(player, *bias);
                }
                Ok(vec![Event::Land(LandEvent::PatrolReportSet {
                    side: player,
                    bias: *bias,
                })])
            }
            LandOrder::ReplaceCommando { piece, points } => {
                self.replace_commando(data, player, piece, *points)
            }
            LandOrder::Valletta { ship } => self.valletta(data, player, ship),
            LandOrder::DummyReport { on } => {
                if *on {
                    self.land2.dummy_reports.insert(player);
                } else {
                    self.land2.dummy_reports.remove(&player);
                }
                Ok(vec![Event::Land(LandEvent::DummyReportSet {
                    side: player,
                    on: *on,
                })])
            }
            LandOrder::GunsAbsorb { on } => {
                if *on {
                    self.land2.guns_absorb.insert(player);
                } else {
                    self.land2.guns_absorb.remove(&player);
                }
                Ok(vec![Event::Land(LandEvent::GunsAbsorbSet {
                    side: player,
                    on: *on,
                })])
            }
            LandOrder::ShipSupplyUnit { piece, to } => {
                self.ship_supply_unit(data, player, piece, to)
            }
        }
    }

    /// After any order: notes which commandos stand in Alexandria.
    pub(crate) fn land2_after(&mut self, data: &Data) {
        if !self.modules.land_rules_2 {
            return;
        }
        self.note_commandos(data);
    }

    /// Whether `piece` needs neither fuel nor ammunition now (27.74,
    /// 27.84).
    pub(crate) fn commando_supplied(&self, piece: &PieceId) -> bool {
        self.land2
            .supplied_through
            .get(piece)
            .is_some_and(|until| stage_number(self.now()) <= stage_number(*until))
    }
}

impl GameState {
    /// What `side` may order under these rules now, for its view; none
    /// when there is nothing.
    /// The strength a patrol is told of a unit of `side`'s (16.51).
    pub(crate) fn reported_toe(&self, side: Side, toe: u32) -> u32 {
        let bias = match self.land2.report_bias.get(&side) {
            Some(b) if self.modules.land_rules_2 => *b,
            _ => 0,
        };
        toe.saturating_add_signed(i32::from(bias))
    }

    /// The tank battalion `side`'s dummy in `hex` passes for, and the
    /// strength told (16.44, 16.45): one of its own that is elsewhere on
    /// the map, at its full strength, which gives nothing away.
    pub(crate) fn dummy_report(
        &self,
        data: &Data,
        side: Side,
        hex: &HexId,
        exclude: &[PieceId],
    ) -> Option<(PieceId, u32)> {
        if !self.modules.land_rules_2
            || !self.land2.dummy_reports.contains(&side)
            || !self.has_dummy_tank(side, hex)
        {
            return None;
        }
        let p = self.pieces.values().find(|p| {
            p.side == side
                && p.kind == PieceKind::Combat
                && p.equivalent == Some(Equivalent::Battalion)
                // 16.55: never one the patroller asked not to hear of.
                && !exclude.contains(&p.id)
                && p.hex().is_some_and(|h| h != hex)
                && self.parts(data, p).iter().any(|x| x.armoured())
        })?;
        Some((p.id.clone(), self.toe_ceiling(data, p)))
    }

    pub(crate) fn land2_options(&self, data: &Data, side: Side) -> Option<serde_json::Value> {
        if !self.modules.land_rules_2 || self.to_act() != Some(side) {
            return None;
        }
        let landings = self.commando_options(data, side);
        let embarks: Vec<_> = self
            .embark_options(data, side)
            .into_iter()
            .map(|(piece, ship)| serde_json::json!({"piece": piece, "ship": ship}))
            .collect();
        let raids = self.airfield_raid_options(data, side);
        let sea_moves = self.sea_move_options(data, side);
        let supply_ships = self.supply_ship_options(data, side);
        Some(serde_json::json!({
            "landings": landings,
            "embarks": embarks,
            "raids": raids,
            "sea_moves": sea_moves,
            "supply_ships": supply_ships,
            "guns_absorb": self.land2.guns_absorb.contains(&side),
            "dummy_report": self.land2.dummy_reports.contains(&side),
            "valletta": self.valletta_options(data, side),
            "replacements": self.commando_replacement_options(data, side),
            "report_bias": self.land2.report_bias.get(&side).copied().unwrap_or(0),
        }))
    }
}

/// The hexes of the port named, the principal one first.
pub(crate) fn port_hexes(data: &Data, port: &str) -> Vec<HexId> {
    // Alexandria is two hexes, each its own place in the data.
    if port == "alexandria" {
        return crate::fleet::ALEXANDRIA
            .iter()
            .map(|h| HexId::parse(h).expect("a hex id"))
            .collect();
    }
    let Some(place) = data.map.place(port).filter(|p| p.port) else {
        return Vec::new();
    };
    let mut hexes = vec![place.hex.clone()];
    hexes.extend(place.hexes.iter().filter(|h| **h != place.hex).cloned());
    hexes
}

#[cfg(test)]
mod commando_tests;
#[cfg(test)]
mod san_giorgio_tests;
#[cfg(test)]
mod sealift_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod valletta_tests;
