//! Troops by sea (30.5) and Axis supply units by coastal shipping (32.35),
//! made in the truck convoy phase; the Commonwealth's supply unit by sea,
//! made as the naval convoys arrive (32.36). Either phase waits when such
//! an order is open.

use super::{LandEvent, port_hexes};
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use std::collections::BTreeMap;

/// The ports, with the stacking points each takes in and sends out in an
/// OpStage (55.3, `port-capacity.json`). A port taking in none takes
/// units of no stacking value.
pub(crate) const PERSONNEL: [(&str, Option<u32>, u32); 7] = [
    ("alexandria", Some(5), 10),
    ("tobruk", Some(1), 3),
    ("benghazi", Some(2), 5),
    ("mersa-matruh", Some(1), 2),
    ("bardia", Some(0), 1),
    ("sollum", Some(0), 1),
    ("derna", None, 1),
];

/// The Commonwealth's supply units go by sea between these (32.36).
const CW_SUPPLY_PORTS: [&str; 3] = ["alexandria", "benghazi", "tobruk"];
/// Axis supply units by coastal shipping in an OpStage (32.35): 2,000
/// tons each, of the 5,000 its four ships carry.
const AXIS_SUPPLY_A_STAGE: u32 = 2;
/// Sea hexes a coastal ship makes in an OpStage (56.31).
const COASTAL_RANGE: u32 = 50;
/// The Tripoli box, the Axis's port off the map.
const TRIPOLI: &str = "tripoli";

/// Units that may go by sea from one port to another now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SeaMoveOptions {
    pub from: String,
    pub to: Vec<String>,
    pub pieces: Vec<PieceId>,
}

/// A supply unit that may be shipped now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SupplyShipOptions {
    pub piece: PieceId,
    pub from: String,
    pub to: Vec<String>,
}

fn row(port: &str) -> Option<(Option<u32>, u32)> {
    PERSONNEL
        .iter()
        .find(|(p, ..)| *p == port)
        .map(|(_, i, o)| (*i, *o))
}

impl GameState {
    /// Whether `side` controls a port: no enemy stands in it, and the
    /// last to hold it was not the enemy (30.56).
    fn friendly_port(&self, data: &Data, port: &str, side: Side) -> bool {
        if port == TRIPOLI {
            return side == Side::Axis;
        }
        let hexes = port_hexes(data, port);
        !hexes.is_empty()
            && hexes.iter().all(|h| {
                self.holder(h) != Some(side.other()) && self.control.get(h) != Some(&side.other())
            })
    }

    fn port_unused(&self, port: &str) -> bool {
        self.land2.port_used.get(port) != Some(&self.now())
    }

    /// The port a piece stands in, if any.
    fn in_port(&self, data: &Data, piece: &PieceId) -> Option<String> {
        crate::logistics::port_at(data, &self.pieces.get(piece)?.location)
    }

    fn convoy_phase_of(&self, player: Side) -> bool {
        self.clock.phase == Phase::TruckConvoy && self.phasing() == Some(player)
    }

    /// Whether `from` may send personnel to `to` this OpStage.
    fn check_lane(&self, data: &Data, from: &str, to: &str) -> Result<(), Illegal> {
        for port in [from, to] {
            let bad =
                |case: &'static str, why: &str| Err(Illegal::new(case, format!("{port}: {why}")));
            if row(port).is_none() {
                return bad("30.54", "not a port that handles troops");
            }
            if !self.friendly_port(data, port, Side::Cw) {
                return bad("30.56", "not a friendly port");
            }
            if !self.port_unused(port) {
                return bad("30.52", "one transfer an Operations Stage");
            }
            let max = data
                .shipping
                .port(port)
                .map_or(1, |p| p.efficiency_level.max(1));
            if data.shipping.port(port).is_some()
                && self.port_level(data, port) < (2 * max).div_ceil(3)
            {
                return bad("30.58", "below two-thirds efficiency");
            }
        }
        if from == to {
            return Err(Illegal::new(
                "30.51",
                "a transfer is between ports".to_owned(),
            ));
        }
        Ok(())
    }

    /// A unit that may board: the Commonwealth's, in a port and with no
    /// CP spent this OpStage (30.55).
    fn may_board(&self, piece: &PieceId) -> bool {
        self.pieces.get(piece).is_some_and(|p| {
            p.side == Side::Cw
                && matches!(p.kind, PieceKind::Combat | PieceKind::Hq)
                && p.cp_spent == Cp::ZERO
                && matches!(p.location, Location::Hex(_))
        })
    }

    pub(crate) fn sea_move(
        &mut self,
        data: &Data,
        player: Side,
        pieces: &[PieceId],
        from: &str,
        to: &str,
    ) -> Result<Vec<Event>, Illegal> {
        if player != Side::Cw || !self.convoy_phase_of(player) {
            return Err(Illegal::new(
                "30.52",
                "the Commonwealth moves troops by sea in its truck convoy phase".to_owned(),
            ));
        }
        let (landing, sp) = self.transfer(data, pieces, from, to)?;
        for id in pieces {
            self.pieces.get_mut(id).expect("checked").location = Location::Hex(landing.clone());
        }
        let now = self.now();
        self.land2.port_used.insert(from.to_owned(), now);
        self.land2.port_used.insert(to.to_owned(), now);
        self.land2.troops_landed.insert(to.to_owned(), (now, sp));
        let mut events = vec![Event::Land(LandEvent::TroopsShipped {
            pieces: pieces.to_vec(),
            from: from.to_owned(),
            to: to.to_owned(),
        })];
        for id in pieces {
            // 30.55: landing costs the unit its whole allowance.
            let cpa = self.cpa(&self.pieces[id]).unwrap_or(0);
            self.charge(id, Cp::whole(cpa), false, &mut events);
        }
        Ok(events)
    }

    /// Whether these units may make that transfer: the hex they would
    /// land in and their stacking points. Nothing is left changed.
    fn transfer(
        &mut self,
        data: &Data,
        pieces: &[PieceId],
        from: &str,
        to: &str,
    ) -> Result<(HexId, u32), Illegal> {
        self.check_lane(data, from, to)?;
        let distinct: std::collections::BTreeSet<&PieceId> = pieces.iter().collect();
        if pieces.is_empty()
            || distinct.len() != pieces.len()
            || pieces
                .iter()
                .any(|p| !self.may_board(p) || self.in_port(data, p).as_deref() != Some(from))
        {
            return Err(Illegal::new(
                "30.55",
                format!("each unit must start the Operations Stage in {from} and be unmoved"),
            ));
        }
        let out = row(from).map_or(0, |r| r.1);
        let Some(into) = row(to).and_then(|r| r.0) else {
            return Err(Illegal::new("30.54", format!("{to} takes in no troops")));
        };
        let Some(landing) = port_hexes(data, to).first().cloned() else {
            return Err(Illegal::new("30.51", format!("{to} is not on the map")));
        };
        let origins: Vec<HexId> = port_hexes(data, from);
        let points = |s: &GameState| -> u32 { origins.iter().map(|h| s.stacked(data, h)).sum() };
        let before = points(self);
        let kept: Vec<(PieceId, Location)> = pieces
            .iter()
            .map(|id| (id.clone(), self.pieces[id].location.clone()))
            .collect();
        for id in pieces {
            self.pieces.get_mut(id).expect("checked").location = Location::Hex(landing.clone());
        }
        let sp = before.saturating_sub(points(self));
        let refusal = if sp > out.min(into) {
            Some(Illegal::new(
                "30.54",
                format!(
                    "{sp} stacking points: {from} to {to} takes {}",
                    out.min(into)
                ),
            ))
        } else if data.shipping.port(to).is_some()
            && self.port_handled(to) > self.port_capacity_after(data, to, sp)
        {
            Some(Illegal::new(
                "30.57",
                format!("{to} has already handled more supplies than would leave it room"),
            ))
        } else {
            self.over_ceiling_at(data, &landing)
        };
        for (id, at) in kept {
            self.pieces.get_mut(&id).expect("checked").location = at;
        }
        match refusal {
            Some(e) => Err(e),
            None => Ok((landing, sp)),
        }
    }

    /// Whether the truck convoy phase has a shipment to wait for: a unit
    /// that could in fact sail, or an Axis supply unit (30.52, 32.35).
    pub(crate) fn sealift_waits(&mut self, data: &Data) -> bool {
        let Some(side) = self.phasing() else {
            return false;
        };
        if side == Side::Axis {
            return !self.supply_ship_options(data, side).is_empty();
        }
        self.sea_move_options(data, side).into_iter().any(|o| {
            o.pieces.iter().any(|p| {
                o.to.iter().any(|to| {
                    self.transfer(data, std::slice::from_ref(p), &o.from, to)
                        .is_ok()
                })
            })
        })
    }

    /// Whether the arrival of convoys has the Commonwealth's supply unit
    /// to wait for (32.36).
    pub(crate) fn supply_sealift_waits(&self, data: &Data) -> bool {
        !self.supply_ship_options(data, Side::Cw).is_empty()
    }

    /// Whether `player` ships its supply units now.
    fn supply_phase_of(&self, player: Side) -> bool {
        match player {
            Side::Cw => self.clock.phase == Phase::Arrival && self.pending.is_none(),
            Side::Axis => self.convoy_phase_of(player),
        }
    }

    /// Why a supply unit of `player` may not be shipped from the port it
    /// stands in to `to`.
    fn check_supply_ship(
        &self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        to: &str,
    ) -> Result<String, Illegal> {
        let case = if player == Side::Cw { "32.36" } else { "32.35" };
        let bad = |why: &str| Illegal::new(case, why.to_owned());
        if !self.modules.abstract_supply || !self.supply_phase_of(player) {
            return Err(bad(
                "the Commonwealth ships as convoys arrive, the Axis in its truck convoy phase",
            ));
        }
        let unmoved = self.pieces.get(piece).is_some_and(|p| {
            p.side == player
                && p.kind == PieceKind::SupplyUnit
                && p.cp_spent == Cp::ZERO
                && !p.flown
        });
        if !unmoved {
            return Err(bad("that is not an unmoved supply unit of yours"));
        }
        let from = self
            .in_port(data, piece)
            .ok_or_else(|| bad("the supply unit is not in a port"))?;
        if from == to {
            return Err(bad("a shipment is between ports"));
        }
        if !self.friendly_port(data, &from, player) || !self.friendly_port(data, to, player) {
            return Err(bad("both ports must be friendly"));
        }
        let max = data
            .shipping
            .port(to)
            .map_or(1, |p| p.efficiency_level.max(1));
        let level = self.port_level(data, to);
        if player == Side::Cw {
            if !CW_SUPPLY_PORTS.contains(&from.as_str()) || !CW_SUPPLY_PORTS.contains(&to) {
                return Err(bad("only between Alexandria, Benghazi and Tobruk"));
            }
            if self.land2.cw_shipped == Some(self.now()) {
                return Err(bad("one supply unit by sea an Operations Stage"));
            }
            if level * 2 < max {
                return Err(bad("the port of destination is below half efficiency"));
            }
            if !self.port_unused(&from) || !self.port_unused(to) {
                return Err(bad("troops have used one of those ports this stage"));
            }
        } else {
            let sent = self
                .land2
                .axis_shipped
                .filter(|(at, _)| *at == self.now())
                .map_or(0, |(_, n)| n);
            if sent >= AXIS_SUPPLY_A_STAGE {
                return Err(bad("coastal shipping carries no more this stage"));
            }
            if self.land2.axis_last_shipped.as_ref() == Some(&(self.now(), piece.clone())) {
                return Err(bad("that supply unit has sailed this stage"));
            }
            if level == 0 {
                return Err(bad("that port handles nothing"));
            }
            if !self.coastal_reach(data, &from, to) {
                return Err(bad("too far for coastal shipping"));
            }
        }
        Ok(from)
    }

    /// Whether coastal shipping goes from one port to the other: Tripoli
    /// to Benghazi, or two ports of the map within a stage's sailing.
    fn coastal_reach(&self, data: &Data, from: &str, to: &str) -> bool {
        if from == TRIPOLI || to == TRIPOLI {
            return from == "benghazi" || to == "benghazi";
        }
        match (port_hexes(data, from).first(), port_hexes(data, to).first()) {
            (Some(a), Some(b)) => data.map.distance(a, b, COASTAL_RANGE).is_some(),
            _ => false,
        }
    }

    pub(crate) fn ship_supply_unit(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        to: &str,
    ) -> Result<Vec<Event>, Illegal> {
        let from = self.check_supply_ship(data, player, piece, to)?;
        let landing = if to == TRIPOLI {
            Location::Box(cna_data::scenario::OffMapBox::Tripoli)
        } else {
            let hex = port_hexes(data, to)
                .first()
                .cloned()
                .ok_or_else(|| Illegal::new("32.35", format!("{to} is not on the map")))?;
            Location::Hex(hex)
        };
        self.pieces.get_mut(piece).expect("checked").location = landing;
        let now = self.now();
        if player == Side::Cw {
            self.land2.cw_shipped = Some(now);
            self.land2.port_used.insert(from.clone(), now);
            self.land2.port_used.insert(to.to_owned(), now);
        } else {
            let sent = self
                .land2
                .axis_shipped
                .filter(|(at, _)| *at == now)
                .map_or(0, |(_, n)| n);
            self.land2.axis_shipped = Some((now, sent + 1));
            self.land2.axis_last_shipped = Some((now, piece.clone()));
        }
        let mut events = vec![Event::Land(LandEvent::SupplyUnitShipped {
            side: player,
            piece: piece.clone(),
            from,
            to: to.to_owned(),
        })];
        // One a stage: the phase that waited for it goes on.
        if player == Side::Cw {
            self.clock = self.clock.next();
            self.advance(data, &mut events);
        }
        Ok(events)
    }

    /// The troops `player` may move by sea now: for each port, who stands
    /// ready and where they may go. The stacking points are judged when
    /// the order is given.
    pub fn sea_move_options(&self, data: &Data, player: Side) -> Vec<SeaMoveOptions> {
        if !self.modules.land_rules_2
            || player != Side::Cw
            || self.pending.is_some()
            || !self.convoy_phase_of(player)
        {
            return Vec::new();
        }
        let mut waiting: BTreeMap<String, Vec<PieceId>> = BTreeMap::new();
        for id in self.pieces.keys().filter(|id| self.may_board(id)) {
            if let Some(port) = self.in_port(data, id) {
                waiting.entry(port).or_default().push(id.clone());
            }
        }
        waiting
            .into_iter()
            .filter_map(|(from, pieces)| {
                let to: Vec<String> = PERSONNEL
                    .iter()
                    .filter(|(to, into, _)| {
                        into.is_some() && self.check_lane(data, &from, to).is_ok()
                    })
                    .map(|(to, ..)| (*to).to_owned())
                    .collect();
                (!to.is_empty()).then_some(SeaMoveOptions { from, to, pieces })
            })
            .collect()
    }

    /// The supply units `player` may ship now, each with its ports.
    pub fn supply_ship_options(&self, data: &Data, player: Side) -> Vec<SupplyShipOptions> {
        if !self.modules.land_rules_2 || self.pending.is_some() || !self.supply_phase_of(player) {
            return Vec::new();
        }
        self.pieces
            .values()
            .filter(|p| p.side == player && p.kind == PieceKind::SupplyUnit)
            .filter_map(|p| {
                let to: Vec<String> = PERSONNEL
                    .iter()
                    .map(|(to, ..)| *to)
                    .chain([TRIPOLI])
                    .filter(|to| self.check_supply_ship(data, player, &p.id, to).is_ok())
                    .map(str::to_owned)
                    .collect();
                let from = self.in_port(data, &p.id)?;
                (!to.is_empty()).then(|| SupplyShipOptions {
                    piece: p.id.clone(),
                    from,
                    to,
                })
            })
            .collect()
    }
}
