//! Supplies by air (42.3), in a game with the Logistics Game: out of the
//! dumps at one field and into a dump at another, where they are handed
//! out from the next stage (42.35).

use super::{AirEvent, Mission, Site, mission::Flight};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::logistics::{SUPPLIES, Stock};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use std::collections::BTreeMap;

/// Off-map fields whose own supplies may be flown out: the Tripoli and
/// Tunisia boxes (8.87, 8.88). Europe's are not the game's to fly.
fn source_box(id: &str) -> bool {
    super::tripoli::is_box(id)
}

impl GameState {
    /// The dumps at `hex` whose stock began the stage there (42.32): none
    /// that freight has reached since.
    fn air_loading_dumps(&self, side: Side, hex: &HexId) -> Vec<PieceId> {
        self.dumps_at(side, &Location::Hex(hex.clone()))
            .into_iter()
            .filter(|d| {
                self.pieces[d].kind == PieceKind::Dump && !self.logistics.freight.contains_key(d)
            })
            .collect()
    }

    /// Whether the supplies of field `id` never run short.
    fn air_endless(&self, data: &Data, side: Side, at: &Site) -> bool {
        match at {
            Site::Away(a) => source_box(a) || side == Side::Cw && a != "malta",
            Site::Hex(h) => self.is_base(data, side, &Location::Hex(h.clone())),
        }
    }

    /// Each sortie's load fits its planes, and each field has what its
    /// sorties together take.
    pub(super) fn air_check_freight(
        &self,
        data: &Data,
        side: Side,
        flights: &[Flight],
    ) -> Result<(), Illegal> {
        let mut wanted: BTreeMap<&str, Stock> = BTreeMap::new();
        for f in flights {
            let (to, load) = match &f.mission {
                Mission::Supply { to, load } => (Some(to), load),
                Mission::SupplyDrop { load, .. } => {
                    if load.fuel > 0 || load.water > 0 {
                        return Err(Illegal::new(
                            "42.46",
                            "only Ammunition and Stores are airdropped",
                        ));
                    }
                    (None, load)
                }
                _ => continue,
            };
            if !self.modules.air_rules_2 || !self.air_joint() {
                return Err(Illegal::new(
                    "42.31",
                    "supply points are flown only in a game with the Logistics Game",
                ));
            }
            if load.is_empty() {
                return Err(Illegal::new("42.31", "a supply flight with nothing aboard"));
            }
            if to
                .is_some_and(|to| to == &f.from || self.air_ref().facilities[to].at.hex().is_none())
            {
                return Err(Illegal::new(
                    "42.33",
                    "supplies are flown to another field on the map",
                ));
            }
            let hold: u64 = f
                .planes
                .iter()
                .map(|id| u64::from(self.air_type(data, *id).hold))
                .sum();
            if crate::logistics::weight(data, *load) > hold {
                return Err(Illegal::new(
                    "42.31",
                    format!("these {} planes cannot lift that load", f.planes.len()),
                ));
            }
            wanted.entry(&f.from).or_default().add(*load);
        }
        for (from, load) in wanted {
            let at = &self.air_ref().facilities[from].at;
            if self.air_endless(data, side, at) {
                continue;
            }
            let Some(hex) = at.hex() else {
                return Err(Illegal::new(
                    "42.32",
                    "no supplies of the game's are held there",
                ));
            };
            let dumps = self.air_loading_dumps(side, hex);
            for s in SUPPLIES {
                let held: u64 = dumps
                    .iter()
                    .map(|d| {
                        self.logistics
                            .dumps
                            .get(d)
                            .map_or(0, |x| u64::from(x.get(s)))
                    })
                    .sum();
                if u64::from(load.get(s)) > held {
                    return Err(Illegal::new(
                        "42.32",
                        format!(
                            "the dumps at {from} held {held} of the {s:?} at the start of the stage"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// The flights that got through set their loads down; what the planes
    /// lost on the way carried is gone, in proportion to them.
    pub(super) fn air_supply_flights(
        &mut self,
        data: &Data,
        through: &[Flight],
        sent: &[Flight],
        events: &mut Vec<Event>,
    ) {
        for f in sent {
            let (to, load) = match &f.mission {
                Mission::Supply { to, load } => (to.clone(), load),
                Mission::SupplyDrop { hex, load } => (hex.to_string(), load),
                _ => continue,
            };
            // Each day's and night's flights are resolved apart.
            if f.night {
                continue;
            }
            let arrived = through
                .iter()
                .find(|g| g.squadron == f.squadron && g.from == f.from && g.mission == f.mission)
                .map_or(0, |g| g.planes.len()) as u64;
            let total = f.planes.len() as u64;
            let at = self.air_ref().facilities[&f.from].at.clone();
            let mut taken = *load;
            if self.air_endless(data, f.side, &at) {
                for s in SUPPLIES {
                    let all = self.ledger_mut(f.side).received.get_mut(s);
                    *all = all.saturating_add(taken.get(s));
                }
            } else {
                let hex = at.hex().expect("checked").clone();
                let dumps = self.air_loading_dumps(f.side, &hex);
                for s in SUPPLIES {
                    let mut left = load.get(s);
                    for d in &dumps {
                        let Some(stock) = self.logistics.dumps.get_mut(d) else {
                            continue;
                        };
                        let n = left.min(stock.get(s));
                        *stock.get_mut(s) -= n;
                        left -= n;
                    }
                    // Flak may have fired off some of it since (47.21).
                    *taken.get_mut(s) -= left;
                }
            }
            let (mut down, mut lost) = (Stock::default(), Stock::default());
            for s in SUPPLIES {
                let kept = (u64::from(taken.get(s)) * arrived / total.max(1)) as u32;
                *down.get_mut(s) = kept;
                *lost.get_mut(s) = taken.get(s) - kept;
            }
            self.ledger_mut(f.side).lost.add(lost);
            if !down.is_empty() {
                match &f.mission {
                    // 42.46: what is dropped may be used at once.
                    Mission::SupplyDrop { hex, .. } => {
                        self.air_put_down(f.side, hex.clone(), down);
                    }
                    _ => {
                        let at = &self.air_ref().facilities[&to].at;
                        let hex = at.hex().expect("checked").clone();
                        self.air_mut().freight_down.push((f.side, hex, down));
                    }
                }
            }
            events.push(Event::Air(AirEvent::Airlifted {
                side: f.side,
                from: f.from.clone(),
                to,
                stock: down,
                lost,
            }));
        }
    }

    /// 42.35: what was flown in goes into a dump there.
    pub(super) fn air_distribute_freight(&mut self) {
        let down = std::mem::take(&mut self.air_mut().freight_down);
        for (side, hex, stock) in down {
            self.air_put_down(side, hex, stock);
        }
    }

    fn air_put_down(&mut self, side: Side, hex: HexId, stock: Stock) {
        let at = Location::Hex(hex);
        let id = self
            .dumps_at(side, &at)
            .into_iter()
            .find(|id| self.pieces[id].kind == PieceKind::Dump)
            .unwrap_or_else(|| self.new_dump(side, at));
        self.logistics.dumps.entry(id).or_default().add(stock);
    }
}
