//! Commonwealth ships at Valletta (30.18).

use super::LandEvent;
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, Port};
use crate::state::GameState;
use cna_data::scenario::Side;

/// The most ships Valletta holds (30.18).
const MOORINGS: usize = 5;

impl GameState {
    /// Whether `ship` is still on its way, this OpStage.
    pub(crate) fn on_passage(&self, ship: &PieceId) -> bool {
        self.land2.passage.get(ship) == Some(&self.now())
    }

    pub(crate) fn at_valletta(&self, ship: &PieceId) -> bool {
        self.pieces
            .get(ship)
            .is_some_and(|p| p.location == Location::Port(Port::Valletta))
    }

    /// Where `ship` would go, or why it may not.
    fn check_passage(&self, data: &Data, player: Side, ship: &PieceId) -> Result<Port, Illegal> {
        let bad = |why: &str| Illegal::new("30.18", why.to_owned());
        if !self.modules.land_rules_2 || player != Side::Cw || self.clock.phase != Phase::CwFleet {
            return Err(bad("ships sail for Valletta or back in the fleet phase"));
        }
        let (Some(p), Some(r)) = (self.pieces.get(ship), self.fleet.get(ship)) else {
            return Err(bad("not a Commonwealth ship in play"));
        };
        if self.on_passage(ship) || r.stationed {
            return Err(bad("that ship is under way"));
        }
        match p.location {
            Location::Port(Port::Valletta) => Ok(Port::Alexandria),
            Location::Port(Port::Alexandria) => {
                if !self.free_to_sail(data, ship) {
                    return Err(bad("that ship is not free to sail"));
                }
                let moored = self.fleet.keys().filter(|id| self.at_valletta(id)).count();
                if moored >= MOORINGS {
                    return Err(bad("five ships are at Valletta already"));
                }
                Ok(Port::Valletta)
            }
            _ => Err(bad("that ship is not in port")),
        }
    }

    pub(crate) fn valletta(
        &mut self,
        data: &Data,
        player: Side,
        ship: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let to = self.check_passage(data, player, ship)?;
        self.pieces.get_mut(ship).expect("checked").location = Location::Port(to);
        let now = self.now();
        self.land2.passage.insert(ship.clone(), now);
        // 30.37: a ship that moves starts its repairs again.
        if let Some(record) = self.fleet.get_mut(ship) {
            record.repairing = 0;
        }
        Ok(vec![Event::Land(LandEvent::ShipPassage {
            ship: ship.clone(),
            to_valletta: to == Port::Valletta,
        })])
    }

    /// The ships that may leave for the other port now.
    pub(crate) fn valletta_options(&self, data: &Data, player: Side) -> Vec<(PieceId, bool)> {
        self.fleet
            .keys()
            .filter_map(|id| {
                let to = self.check_passage(data, player, id).ok()?;
                Some((id.clone(), to == Port::Valletta))
            })
            .collect()
    }

    /// Whether the fleet phase has a ship at Valletta to wait for.
    pub(crate) fn valletta_waits(&self) -> bool {
        self.modules.land_rules_2
            && self
                .fleet
                .keys()
                .any(|id| self.at_valletta(id) && !self.on_passage(id))
    }
}
