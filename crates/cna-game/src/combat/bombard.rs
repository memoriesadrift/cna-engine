//! Barrage against facilities (12.5, 30.12) and coastal guns against
//! ships (30.35), with the `bombardment` module on: artillery and ships
//! may name a fortification (`fort:<hex>`), a Logistics Game supply dump
//! or, from the same hex, a warship, each read on the Air Bombardment
//! Table (41.5).
//!
//! Not built: roads and railroads (nothing in the engine can be torn up),
//! air facilities (the Air Game) and the *San Giorgio*'s fire at ships
//! (30.39).

use super::strength::Kind;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::logistics::{SUPPLIES, Stock, TruckPoints};
use crate::order::Fire;
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::state::GameState;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use cna_rules::strength::actual;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A target that is not a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Facility {
    Fort(HexId),
    /// A road (false) or railway hex (12.51).
    Line(HexId, bool),
    Dump(PieceId),
    Ship(PieceId),
}

/// What facility fire has already done this OpStage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRecord {
    /// Fortifications already reduced a level (41.37).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub forts: BTreeSet<HexId>,
    /// Guns that have fired at ships, and at nothing else since (30.35).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub coast: BTreeSet<PieceId>,
}

impl StageRecord {
    pub fn is_empty(&self) -> bool {
        self.forts.is_empty() && self.coast.is_empty()
    }
}

/// The name a barrage gives the road or railway of `hex` (12.51).
pub fn line_target(hex: &HexId, rail: bool) -> PieceId {
    PieceId::from(format!("{}:{hex}", if rail { "rail" } else { "road" }))
}

/// The name a barrage gives the fortification of `hex`.
pub fn fort_target(hex: &HexId) -> PieceId {
    PieceId::from(format!("fort:{hex}"))
}

impl GameState {
    fn has_line(&self, data: &Data, hex: &HexId, rail: bool) -> bool {
        let feature = if rail {
            cna_data::map::HexsideFeature::Railroad
        } else {
            cna_data::map::HexsideFeature::Road
        };
        data.map
            .neighbours(hex)
            .iter()
            .any(|n| self.hexside(data, hex, n).is_some_and(|hs| hs.has(feature)))
    }

    /// What `target` names besides a unit, for a barrage by `side`.
    pub(crate) fn facility(&self, side: Side, target: &PieceId) -> Option<Facility> {
        if !self.modules.bombardment {
            return None;
        }
        if let Some(hex) = target.as_str().strip_prefix("fort:") {
            return HexId::parse(hex).ok().map(Facility::Fort);
        }
        if self.modules.works_in_play {
            for (prefix, rail) in [("road:", false), ("rail:", true)] {
                if let Some(hex) = target.as_str().strip_prefix(prefix) {
                    return HexId::parse(hex).ok().map(|h| Facility::Line(h, rail));
                }
            }
        }
        let p = self.pieces.get(target).filter(|p| p.side != side)?;
        match p.kind {
            PieceKind::Ship if p.hex().is_some() => Some(Facility::Ship(target.clone())),
            PieceKind::Dump | PieceKind::DummyDump if self.modules.logistics_game => {
                Some(Facility::Dump(target.clone()))
            }
            _ => None,
        }
    }

    /// An emplaced gun, one with no CPA (30.35).
    fn emplaced(p: &Piece) -> bool {
        p.cpa.as_ref().is_some_and(|c| c.value == Some(0))
    }

    /// Whether `p` may fire at ships: an emplaced gun, or artillery with a
    /// Vulnerability of 6 or more (30.35).
    fn coastal_gun(&self, data: &Data, p: &Piece) -> bool {
        self.raw_of(data, p, Kind::Barrage) > 0
            && (Self::emplaced(p)
                || p.nation.is_some_and(|n| {
                    p.weapons.iter().any(|w| {
                        data.weapons
                            .resolve(n, &w.weapon)
                            .and_then(|r| r.vulnerability.as_ref())
                            .and_then(|v| v.value)
                            .is_some_and(|v| v >= 6)
                    })
                }))
    }

    fn facility_hex(&self, facility: &Facility) -> Option<HexId> {
        match facility {
            Facility::Fort(hex) => Some(hex.clone()),
            Facility::Line(hex, _) => Some(hex.clone()),
            Facility::Dump(id) | Facility::Ship(id) => self.pieces.get(id)?.hex().cloned(),
        }
    }

    /// Whether `firer` of `player`'s may fire at `facility` (12.51, 30.12,
    /// 30.35).
    pub(crate) fn check_facility(
        &self,
        data: &Data,
        player: Side,
        firer: &Piece,
        facility: &Facility,
    ) -> Result<(), Illegal> {
        let Some(at) = self.facility_hex(facility) else {
            return Err(Illegal::new("12.51", "no such target on the map"));
        };
        if let Facility::Fort(hex) = facility {
            if self.fortification_level(data, hex) == 0 {
                return Err(Illegal::new("12.51", format!("{hex} has no fortification")));
            }
            if self.holder(hex) == Some(player) {
                return Err(Illegal::new("12.51", format!("{hex} is your own")));
            }
        }
        if let Facility::Line(hex, rail) = facility {
            if !self.has_line(data, hex, *rail) {
                return Err(Illegal::new(
                    "12.51",
                    format!("{hex} has no such line to cut"),
                ));
            }
            if self.friendly_combat_in(hex, player, &[]) {
                return Err(Illegal::new("12.51", format!("{hex} is your own")));
            }
        }
        if let Facility::Ship(id) = facility {
            // 30.39: the San Giorgio's guns, from the hex beside.
            if self
                .pieces
                .get(id)
                .is_some_and(|t| self.blockship_reaches_ship(data, firer, t))
            {
                return Ok(());
            }
            if firer.kind.is_vessel() || !self.coastal_gun(data, firer) {
                return Err(Illegal::new(
                    "30.35",
                    format!("{} has no guns that reach ships", firer.id),
                ));
            }
            if firer.hex() != Some(&at) {
                return Err(Illegal::new(
                    "30.35",
                    format!("guns fire at ships in their own hex, not {at}"),
                ));
            }
            return Ok(());
        }
        if firer.kind.is_vessel() {
            return self.bombardment_points(data, firer, &at).map(|_| ());
        }
        if self.stage_fire.coast.contains(&firer.id) {
            return Err(Illegal::new(
                "30.35",
                format!("{} fired at ships this OpStage", firer.id),
            ));
        }
        if !firer.hex().is_some_and(|from| data.map.adjacent(from, &at)) {
            return Err(Illegal::new(
                "12.31",
                format!("{at} is not adjacent to {}", firer.id),
            ));
        }
        Ok(())
    }

    /// The facilities `firer` may be given as targets.
    pub(crate) fn facility_targets(
        &self,
        data: &Data,
        player: Side,
        firer: &Piece,
    ) -> Vec<PieceId> {
        if !self.modules.bombardment {
            return Vec::new();
        }
        let Some(from) = firer.hex() else {
            return Vec::new();
        };
        let near: Vec<HexId> = data
            .map
            .neighbours(from)
            .into_iter()
            .chain([from.clone()])
            .collect();
        let forts = near.iter().map(fort_target);
        let pieces = self
            .pieces
            .values()
            .filter(|p| p.side != player && p.hex().is_some_and(|h| near.contains(h)))
            .map(|p| p.id.clone());
        let lines: Vec<PieceId> = near
            .iter()
            .flat_map(|h| [line_target(h, false), line_target(h, true)])
            .collect();
        forts
            .chain(lines)
            .chain(pieces)
            .filter(|t| {
                self.facility(player, t)
                    .is_some_and(|f| self.check_facility(data, player, firer, &f).is_ok())
            })
            .collect()
    }

    /// Whether some gun has an enemy ship in its hex: opens a barrage
    /// step no land fire would (30.35).
    pub(crate) fn coastal_guns_may_fire(&self, data: &Data) -> bool {
        self.modules.bombardment
            && self.pieces.values().any(|ship| {
                ship.kind == PieceKind::Ship
                    && ship.hex().is_some_and(|at| {
                        self.pieces_at(at)
                            .into_iter()
                            .any(|g| g.side != ship.side && self.coastal_gun(data, g))
                    })
            })
    }

    /// Rolls `side`'s fire at facilities, all of it at one target together.
    pub(crate) fn resolve_bombardment(
        &mut self,
        data: &Data,
        side: Side,
        fires: &[Fire],
        events: &mut Vec<Event>,
    ) {
        /// The fire on one target: land guns' raw points, emplaced guns'
        /// raw points and ships' gun points.
        #[derive(Default)]
        struct Pool {
            firers: Vec<PieceId>,
            mobile: u32,
            emplaced: u32,
            ships: u32,
        }
        let mut at: BTreeMap<PieceId, Pool> = BTreeMap::new();
        for f in fires {
            let Some(p) = self.pieces.get(&f.piece) else {
                continue;
            };
            let pool = at.entry(f.target.clone()).or_default();
            pool.firers.push(f.piece.clone());
            if p.kind.is_vessel() {
                pool.ships += f.points;
            } else if Self::emplaced(p) {
                pool.emplaced += self.raw_points(data, p, Kind::Barrage, f.points);
            } else {
                pool.mobile += self.raw_points(data, p, Kind::Barrage, f.points);
            }
        }
        for (target, pool) in at {
            let Some(facility) = self.facility(side, &target) else {
                continue;
            };
            let reading = self.rng.two_dice_sequential();
            events.push(Event::DieRolled {
                purpose: format!("bombardment of {target}"),
                value: reading,
            });
            match facility {
                // 12.53: actual points, the barrage column.
                Facility::Fort(hex) => {
                    let points = actual(pool.mobile + pool.emplaced) + pool.ships;
                    let reduced = data.fort_bombardment.by_barrage(points, reading) == Some(1)
                        && !self.stage_fire.forts.contains(&hex);
                    let level = self.fortification_level(data, &hex);
                    let level = level.saturating_sub(u8::from(reduced));
                    if reduced {
                        self.stage_fire.forts.insert(hex.clone());
                        self.fortifications.insert(hex.clone(), level);
                    }
                    events.push(Event::FortificationBombarded {
                        side,
                        firers: pool.firers,
                        hex,
                        points,
                        reading,
                        level,
                        reduced,
                    });
                }
                // 12.53: actual points, the barrage column.
                Facility::Line(hex, rail) => {
                    let points = actual(pool.mobile + pool.emplaced) + pool.ships;
                    let table = if rail {
                        &data.rail_bombardment
                    } else {
                        &data.road_bombardment
                    };
                    let cut = table.by_barrage(points, reading) == Some(1);
                    if cut {
                        self.cut_line(&hex, rail);
                    }
                    events.push(Event::LineShelled {
                        side,
                        firers: pool.firers,
                        hex,
                        rail,
                        points,
                        reading,
                        cut,
                    });
                }
                // 12.54: raw points, the bombload column.
                Facility::Dump(dump) => {
                    let points = pool.mobile + pool.emplaced + pool.ships;
                    let percent = data.dump_bombardment.percent(points, reading).unwrap_or(0);
                    events.push(Event::DumpBombarded {
                        side,
                        firers: pool.firers,
                        dump: dump.clone(),
                        points,
                        reading,
                        percent,
                    });
                    self.burn_dump(&dump, percent, events);
                }
                // 30.35: half the raw points, emplaced guns' in full.
                Facility::Ship(ship) => {
                    for id in &pool.firers {
                        self.stage_fire.coast.insert(id.clone());
                    }
                    // 30.39: the San Giorgio's gun rating as it stands.
                    let points = pool.mobile.div_ceil(2) + pool.emplaced + pool.ships;
                    let damage = data.fleet_bombardment.percent(points, reading).unwrap_or(0);
                    let sunk = self.damage_ship(data, &ship, damage);
                    events.push(Event::ShipShelled {
                        side,
                        firers: pool.firers,
                        ship,
                        points,
                        reading,
                        damage,
                        sunk,
                    });
                }
            }
        }
    }

    /// 41.35: the share of each supply in the dump, rounded up, and one
    /// unattached Truck Point in the hex for every ten per cent.
    fn burn_dump(&mut self, dump: &PieceId, percent: u32, events: &mut Vec<Event>) {
        if percent == 0 {
            return;
        }
        let side = self.pieces[dump].side;
        let mut lost = Stock::default();
        if let Some(stock) = self.logistics.dumps.get_mut(dump) {
            for s in SUPPLIES {
                let n = (u64::from(stock.get(s)) * u64::from(percent)).div_ceil(100) as u32;
                *stock.get_mut(s) -= n;
                *lost.get_mut(s) = n;
            }
        }
        self.ledger_mut(side).lost.add(lost);
        let at: Location = self.pieces[dump].location.clone();
        let convoys: Vec<PieceId> = self
            .pieces
            .values()
            .filter(|p| p.side == side && p.kind == PieceKind::Convoy && p.location == at)
            .map(|p| p.id.clone())
            .collect();
        let mut trucks = TruckPoints::default();
        let mut owed = percent / 10;
        for class in ["medium", "light", "heavy"] {
            for id in &convoys {
                if let Some(lot) = self.logistics.lots.get_mut(id) {
                    let n = owed.min(lot.trucks.class(class));
                    *lot.trucks.class_mut(class) -= n;
                    *trucks.class_mut(class) += n;
                    owed -= n;
                }
            }
        }
        events.push(Event::DumpBurnt {
            side,
            dump: dump.clone(),
            lost,
            trucks,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::segment::test_support::at_sollum;
    use super::*;
    use crate::movement::test_support::{hex, pid};
    use crate::state::Modules;

    fn data() -> Data {
        Data::load("grazianis-offensive").unwrap()
    }

    const RHA: &str = "unit:cw:4-rha";
    const TARGET: &str = "unit:it:viii-libyan-bn";

    fn fire(target: &PieceId) -> Vec<Fire> {
        vec![Fire {
            piece: pid(RHA),
            points: 4,
            target: target.clone(),
        }]
    }

    /// The Commonwealth guns at Sollum, a level 2 work in the hex they
    /// face.
    fn facing_a_fort(data: &Data) -> (GameState, HexId) {
        let mut state = at_sollum(data);
        state.modules.bombardment = true;
        let at = state.pieces[&pid(TARGET)].hex().unwrap().clone();
        state.fortifications.insert(at.clone(), 2);
        (state, at)
    }

    #[test]
    fn guns_may_barrage_a_fortification_12_51() {
        let data = data();
        let (mut state, at) = facing_a_fort(&data);
        let gun = state.pieces[&pid(RHA)].clone();
        assert!(
            state
                .facility_targets(&data, Side::Cw, &gun)
                .contains(&fort_target(&at))
        );
        state
            .check_barrage(&data, Side::Cw, &fire(&fort_target(&at)))
            .unwrap();
        // With the module off there is no such target.
        state.modules.bombardment = false;
        assert!(
            state
                .check_barrage(&data, Side::Cw, &fire(&fort_target(&at)))
                .is_err()
        );
    }

    #[test]
    fn a_fortification_loses_one_level_an_opstage_at_most_41_37() {
        let data = data();
        let mut reduced = 0;
        for seed in 0..60 {
            let (mut state, at) = facing_a_fort(&data);
            state.rng = crate::rng::GameRng::new(seed);
            let mut events = Vec::new();
            for _ in 0..30 {
                state.resolve_bombardment(&data, Side::Cw, &fire(&fort_target(&at)), &mut events);
            }
            let level = state.fortification_level(&data, &at);
            assert!(level >= 1, "seed {seed}: two levels in one stage");
            reduced += u32::from(level == 1);
        }
        assert!(reduced > 0, "no barrage ever told");
    }

    /// The same guns facing an Axis dump of 100 ammunition and 1,000 fuel
    /// with four medium truck points beside it.
    fn facing_a_dump(data: &Data) -> (GameState, PieceId, PieceId) {
        let mut state = at_sollum(data);
        state.modules.logistics_game = true;
        state.modules.bombardment = true;
        let at = state.pieces[&pid(TARGET)].location.clone();
        let dump = state.new_dump(Side::Axis, at.clone());
        state.logistics.dumps.insert(
            dump.clone(),
            Stock {
                ammo: 100,
                fuel: 1000,
                ..Stock::default()
            },
        );
        let convoy = state.next_supply_id(Side::Axis);
        state.pieces.insert(
            convoy.clone(),
            crate::setup::supply_piece(Side::Axis, PieceKind::Convoy, convoy.clone(), at, None),
        );
        state
            .logistics
            .lots
            .entry(convoy.clone())
            .or_default()
            .trucks
            .medium = 4;
        (state, dump, convoy)
    }

    #[test]
    fn a_dump_loses_the_same_share_of_each_supply_and_trucks_by_tenths_41_35() {
        let data = data();
        let mut hit = false;
        for seed in 0..60 {
            let (mut state, dump, convoy) = facing_a_dump(&data);
            state.rng = crate::rng::GameRng::new(seed);
            state.check_barrage(&data, Side::Cw, &fire(&dump)).unwrap();
            let mut events = Vec::new();
            state.resolve_bombardment(&data, Side::Cw, &fire(&dump), &mut events);
            let Some(Event::DumpBombarded {
                percent, points, ..
            }) = events
                .iter()
                .find(|e| matches!(e, Event::DumpBombarded { .. }))
            else {
                panic!("no bombardment");
            };
            // 12.54: raw points, not actual.
            assert_eq!(*points, 32);
            let left = state.logistics.dumps[&dump];
            assert_eq!(left.ammo, 100 - percent);
            assert_eq!(left.fuel, 1000 - percent * 10);
            let trucks = state.logistics.lots[&convoy].trucks.medium;
            assert_eq!(trucks, 4 - (percent / 10).min(4));
            if *percent > 0 {
                hit = true;
                let seen = |side| {
                    serde_json::to_string(&crate::view::events_for(
                        &state,
                        &crate::view::Aliases::new([1; 32]),
                        &events,
                        Some(side),
                        false,
                    ))
                    .unwrap()
                };
                assert!(seen(Side::Axis).contains("dump-burnt"));
                assert!(!seen(Side::Cw).contains("dump-burnt"));
                assert!(!seen(Side::Axis).contains(RHA));
            }
        }
        assert!(hit, "no barrage ever told");
    }

    /// The Commonwealth's gun hex with an Axis ship off it, and the guns
    /// taken as Axis ones would be: an Axis battery in the ship's hex.
    fn ship_off_the_guns(data: &Data) -> (GameState, PieceId, PieceId) {
        let mut state = crate::state::GameState::with_modules(data, 3, Modules::ALL).unwrap();
        crate::state::test_support::auto_place(data, &mut state);
        let ship = PieceId::from("ship:cw:valiant".to_string());
        state.pieces.insert(
            ship.clone(),
            crate::setup::supply_piece(
                Side::Cw,
                PieceKind::Ship,
                ship.clone(),
                Location::Hex(hex("C4131")),
                None,
            ),
        );
        state.fleet.insert(ship.clone(), Default::default());
        let gun = state
            .pieces
            .values()
            .find(|p| p.side == Side::Axis && state.coastal_gun(data, p) && p.hex().is_some())
            .expect("an Axis gun that reaches ships")
            .id
            .clone();
        state.put(&gun, Location::Hex(hex("C4131")));
        (state, gun, ship)
    }

    #[test]
    fn guns_in_a_ships_hex_fire_on_it_at_half_their_raw_points_30_35() {
        let data = data();
        let mut hit = false;
        for seed in 0..60 {
            let (mut state, gun, ship) = ship_off_the_guns(&data);
            state.rng = crate::rng::GameRng::new(seed);
            assert!(state.coastal_guns_may_fire(&data));
            let toe = state.pieces[&gun].toe;
            let fires = vec![Fire {
                piece: gun.clone(),
                points: toe,
                target: ship.clone(),
            }];
            let firer = state.pieces[&gun].clone();
            state
                .check_facility(&data, Side::Axis, &firer, &Facility::Ship(ship.clone()))
                .unwrap();
            let raw = state.raw_points(&data, &firer, Kind::Barrage, toe);
            let mut events = Vec::new();
            state.resolve_bombardment(&data, Side::Axis, &fires, &mut events);
            let Some(Event::ShipShelled { points, damage, .. }) = events
                .iter()
                .find(|e| matches!(e, Event::ShipShelled { .. }))
            else {
                panic!("no fire");
            };
            let want = if GameState::emplaced(&firer) {
                raw
            } else {
                raw.div_ceil(2)
            };
            assert_eq!(*points, want);
            assert!(state.stage_fire.coast.contains(&gun));
            hit |= *damage > 0;
        }
        assert!(hit, "no ship was ever hit");
    }
}
