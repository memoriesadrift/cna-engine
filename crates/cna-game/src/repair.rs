//! Phase K, field repair (SPI §22.2x) with the `breakdown` module on:
//! the phasing player rolls once per broken-down vehicle type in a hex
//! shared with a friendly unit, paying a fuel per point attempted
//! first; what is repaired waits as replacement points (22.5).
//!
//! Facility repair (22.3x) is in `facility.rs`; towing (21.6x) is not
//! built.

use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::state::GameState;
use crate::zoc::Zoc;
use cna_data::map::HexId;
use cna_data::oa::{Nation, ToeEntry, UnitId};
use cna_data::scenario::Side;
use cna_rules::movement::Weather;

/// Points `take_wrecks` took from one wreck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Taken {
    /// The unit the wreck belongs to (61.38), if any.
    pub unit: Option<UnitId>,
    pub nation: Option<Nation>,
    pub points: u32,
}

impl GameState {
    /// Why no repair may touch `hex`'s vehicles yet: a set-up hold that
    /// runs until a later OpStage (62.32).
    pub(crate) fn repair_hold_bar(&self, hex: &HexId) -> Option<Illegal> {
        let until = self.repair_holds.get(hex)?;
        ((self.clock.game_turn, self.clock.stage) < (until.game_turn, until.opstage)).then(|| {
            Illegal::new(
                "62.32",
                format!(
                    "no repair at {hex} before Game-Turn {} OpStage {}",
                    until.game_turn, until.opstage
                ),
            )
        })
    }

    /// Why `side` may not try field repair in `hex` this phase, if it
    /// may not (22.1x, 22.2x): no friendly unit with the vehicles, an
    /// enemy ZOC over them (an undeclared one counts), or a storm.
    pub(crate) fn field_repair_bar(&self, data: &Data, side: Side, hex: &HexId) -> Option<Illegal> {
        if let Some(bar) = self.repair_hold_bar(hex) {
            return Some(bar);
        }
        if !self
            .pieces
            .values()
            .any(|p| p.side == side && p.hex() == Some(hex) && p.kind != PieceKind::DummySupplyUnit)
        {
            return Some(Illegal::new(
                "22.21",
                format!("no friendly unit shares {hex} with the vehicles"),
            ));
        }
        if !matches!(self.zoc_at(data, hex, side), Zoc::Clear) {
            return Some(Illegal::new("22.13", format!("{hex} is in an enemy ZOC")));
        }
        if self.weather_at(hex) != Weather::Normal {
            return Some(Illegal::new(
                "22.13",
                format!("no field repair under a storm at {hex}"),
            ));
        }
        None
    }

    /// The broken-down vehicle types the phasing player may still try in
    /// the field this phase: (hex, weapon system, points).
    /// With `land_gaps` on, what needs no supplies: armoured cars and
    /// recce points anywhere (22.24, 22.35), and trucks in the field
    /// (22.23).
    pub(crate) fn repairs_free(&self, weapon: &str, field: bool) -> bool {
        self.modules.land_gaps
            && match weapon {
                "armoured-car" | "armoured-recce" => true,
                "truck" => field,
                _ => false,
            }
    }

    /// The field rolls open to the phasing player: hex, weapon, points.
    pub fn field_repairs(&self, data: &Data) -> Vec<(HexId, String, u32)> {
        let Some(side) = self.phasing() else {
            return Vec::new();
        };
        if !self.modules.breakdown {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (hex, wrecks) in &self.broken_down {
            if self.field_repair_bar(data, side, hex).is_some() {
                continue;
            }
            for w in wrecks.iter().filter(|w| w.side == side) {
                let key = (side, hex.clone(), w.weapon.clone());
                if self.field_rolled.contains(&key)
                    || out.iter().any(|(h, n, _)| h == hex && *n == w.weapon)
                {
                    continue;
                }
                let points = wrecks
                    .iter()
                    .filter(|x| x.side == side && x.weapon == w.weapon)
                    .map(|x| x.points - x.towed)
                    .sum();
                if points == 0 {
                    continue;
                }
                if self.modules.abstract_supply
                    && !self.repairs_free(&w.weapon, true)
                    && self.repair_fuel(data, side, hex).is_empty()
                {
                    continue;
                }
                out.push((hex.clone(), w.weapon.clone(), points));
            }
        }
        out
    }

    /// Phase K waits on the phasing player only when it has something to
    /// try; otherwise it is skipped.
    pub(crate) fn repairs_to_try(&self, data: &Data) -> bool {
        !self.field_repairs(data).is_empty()
            || !self.facility_repairs(data).is_empty()
            || !self.destroyed_tank_repairs(data).is_empty()
            || (self.modules.towing && self.tows_to_try(data))
            || !self.truck_repairs(data).is_empty()
            || self
                .phasing()
                .is_some_and(|s| !self.squadron_repairs(data, s).is_empty())
    }

    /// The real supply units with fuel that may pay for repairs in
    /// `hex`: in the hex, or in range of a friendly unit there (32.17),
    /// sorted by id.
    pub fn repair_fuel(&self, data: &Data, side: Side, hex: &HexId) -> Vec<PieceId> {
        let mut out: Vec<PieceId> = Vec::new();
        for p in self
            .pieces
            .values()
            .filter(|p| p.side == side && p.hex() == Some(hex))
        {
            if p.kind == PieceKind::SupplyUnit {
                out.push(p.id.clone());
            }
            out.extend(self.supply_in_range(data, &p.id));
        }
        out.sort();
        out.dedup();
        out.retain(|q| {
            let p = &self.pieces[q];
            p.kind == PieceKind::SupplyUnit && p.load.is_some_and(|l| l.fuel > 0)
        });
        out
    }

    /// `Order::Repair`: one field roll for the phasing player's `weapon`
    /// in `hex` (22.2x). With abstract supply each point attempted costs
    /// a fuel from `fuel_from` (else the first in range), paid before the
    /// roll; only paid points are attempted.
    pub(crate) fn field_repair(
        &mut self,
        data: &Data,
        player: Side,
        hex: &HexId,
        weapon: &str,
        fuel_from: Option<&PieceId>,
        unit: Option<&UnitId>,
    ) -> Result<Vec<Event>, Illegal> {
        if !self.modules.breakdown || self.clock.phase != Phase::Repair {
            return Err(Illegal::new(
                "22.11",
                format!("vehicles are repaired in phase K, not at {}", self.clock),
            ));
        }
        if self.phasing() != Some(player) {
            return Err(Illegal::new("22.11", "only the phasing player repairs"));
        }
        if let Some(e) = self.field_repair_bar(data, player, hex) {
            return Err(e);
        }
        let key = (player, hex.clone(), weapon.to_string());
        if self.field_rolled.contains(&key) {
            return Err(Illegal::new(
                "22.23",
                format!("{weapon} at {hex} has had its roll this phase"),
            ));
        }
        let points: u32 = self
            .broken_down
            .get(hex)
            .into_iter()
            .flatten()
            .filter(|w| w.side == player && w.weapon == weapon)
            .map(|w| w.points - w.towed)
            .sum();
        if points == 0 {
            return Err(Illegal::new(
                "22.21",
                format!("no broken-down {weapon} of yours at {hex}"),
            ));
        }
        if let Some(u) = unit {
            self.wreck_owner_bar(hex, player, weapon, u, false)?;
        }
        let (attempted, paid_by) = if self.repairs_free(weapon, true) {
            (points, None)
        } else {
            self.pay_repair_fuel(data, player, hex, points, fuel_from)?
        };
        self.field_rolled.insert(key);
        let mut events = Vec::new();
        let mut left = attempted;
        // 22.14: one roll for each nation's vehicles.
        for (nation, held) in self.repair_groups(player, hex, weapon, false) {
            let attempted = left.min(held);
            if attempted == 0 {
                continue;
            }
            left -= attempted;
            let mut die = self.rng.d6();
            // 22.62: a squadron beside tanks takes one off.
            if self.squadron_helps(data, player, hex, nation, weapon) {
                die = die.saturating_sub(1).max(1);
            }
            let row = data
                .vehicle_repair
                .row(die)
                .expect("vehicle-repair.json has a row for every d6 roll");
            // Recce units' wrecks go by their class (R-125): armoured cars and
            // armoured recce, and trucks, as points; anything else is a tank
            // or gun model, as a percentage (22.8).
            let field = |n: Option<u32>| {
                n.expect("vehicle-repair.json has a field column for every d6 roll")
            };
            let repaired = match weapon {
                "armoured-car" | "armoured-recce" => field(row.field_armoured_car).min(attempted),
                "truck" => field(row.field_truck).min(attempted),
                _ => cna_rules::breakdown::losses(attempted, field(row.field_tank_percent)),
            };
            let taken = self.with_nation(player, hex, weapon, nation, |s| {
                s.take_wrecks(hex, player, weapon, repaired, false, unit)
            });
            self.credit_repaired(data, player, hex, weapon, taken);
            events.push(Event::FieldRepaired {
                hex: hex.clone(),
                weapon: weapon.to_string(),
                attempted,
                die,
                repaired,
                fuel_from: paid_by.clone(),
            });
        }
        Ok(events)
    }

    /// Pays a fuel a point for up to `points` attempted at `hex` under
    /// abstract supply, from `fuel_from` first (else the first in range)
    /// and on across the rest (22.24, 22.3x); without it nothing is paid.
    /// Returns the points paid for and the first source.
    pub(crate) fn pay_repair_fuel(
        &mut self,
        data: &Data,
        player: Side,
        hex: &HexId,
        points: u32,
        fuel_from: Option<&PieceId>,
    ) -> Result<(u32, Option<PieceId>), Illegal> {
        Ok(if self.modules.abstract_supply {
            let mut sources = self.repair_fuel(data, player, hex);
            if let Some(f) = fuel_from {
                let Some(i) = sources.iter().position(|q| q == f) else {
                    return Err(Illegal::new(
                        "22.24",
                        format!("{f} cannot pay fuel for repairs at {hex}"),
                    ));
                };
                let first = sources.remove(i);
                sources.insert(0, first);
            }
            let Some(first) = sources.first().cloned() else {
                return Err(Illegal::new(
                    "22.24",
                    format!("no fuel in range of {hex} for repairs"),
                ));
            };
            let mut paid = 0;
            for q in &sources {
                let load = self
                    .pieces
                    .get_mut(q)
                    .expect("listed")
                    .load
                    .as_mut()
                    .expect("has fuel");
                let n = (points - paid).min(load.fuel);
                load.fuel -= n;
                paid += n;
                if paid == points {
                    break;
                }
            }
            (paid, Some(first))
        } else {
            (points, None)
        })
    }

    /// Puts repaired points where they go: those that broke down with a
    /// unit back into it, if it is still in play (61.38's `all_tanks`);
    /// with `captured_wrecks` and `captured_equipment` on, an enemy's
    /// captured ones as the
    /// captor's captured-equipment points of their class (R-152); the
    /// rest wait in `hex` as replacement points (22.5).
    pub(crate) fn credit_repaired(
        &mut self,
        data: &Data,
        side: Side,
        hex: &HexId,
        weapon: &str,
        taken: Vec<Taken>,
    ) {
        let mut loose = 0;
        for Taken {
            unit,
            nation,
            points: k,
        } in taken
        {
            if self.modules.captured_wrecks
                && self.modules.captured_equipment
                && let Some(nation) = nation.filter(|n| crate::captured::side_of(*n) != side)
                && let Some((key, each)) = crate::captured::wreck_spoil(data, nation, weapon)
            {
                *self
                    .repaired
                    .entry(side)
                    .or_default()
                    .entry(hex.clone())
                    .or_default()
                    .entry(key.to_string())
                    .or_default() += k * each;
                continue;
            }
            let piece = unit.and_then(|u| {
                self.pieces.values_mut().find(|p| {
                    p.id.unit().as_ref() == Some(&u) && p.location != Location::Eliminated
                })
            });
            match piece {
                Some(p) => {
                    match p.weapons.iter_mut().find(|w| w.weapon == weapon) {
                        Some(w) => w.points += k,
                        None => p.weapons.push(ToeEntry {
                            weapon: weapon.to_string(),
                            points: k,
                        }),
                    }
                    p.toe += k;
                }
                None => loose += k,
            }
        }
        if loose > 0 {
            *self
                .repaired
                .entry(side)
                .or_default()
                .entry(hex.clone())
                .or_default()
                .entry(weapon.to_string())
                .or_default() += loose;
        }
    }

    /// Why a repair may not name `unit` as the owner to repair first:
    /// `side` holds no broken-down `weapon` of that unit's in `hex` (that
    /// began the OpStage there, if `settled_only`) for a roll to reach.
    pub(crate) fn wreck_owner_bar(
        &self,
        hex: &HexId,
        side: Side,
        weapon: &str,
        unit: &UnitId,
        settled_only: bool,
    ) -> Result<(), Illegal> {
        let held: u32 = self
            .broken_down
            .get(hex)
            .into_iter()
            .flatten()
            .filter(|w| w.side == side && w.weapon == weapon && w.unit.as_ref() == Some(unit))
            .map(|w| {
                if settled_only {
                    w.points - w.this_stage
                } else {
                    w.points - w.towed
                }
            })
            .sum();
        if held == 0 {
            return Err(Illegal::new(
                "61.38",
                format!("no broken-down {weapon} of {unit}'s to repair at {hex}"),
            ));
        }
        Ok(())
    }

    /// Removes `n` of `side`'s broken-down `weapon` points from `hex`
    /// (only those that began the OpStage there if `settled_only`),
    /// `first`'s wrecks before the rest, which go in the order held;
    /// drops emptied entries and an emptied hex. Returns how many it
    /// took from each wreck, with the wreck's unit and nation.
    pub(crate) fn take_wrecks(
        &mut self,
        hex: &HexId,
        side: Side,
        weapon: &str,
        mut n: u32,
        settled_only: bool,
        first: Option<&UnitId>,
    ) -> Vec<Taken> {
        let mut taken = Vec::new();
        let Some(wrecks) = self.broken_down.get_mut(hex) else {
            return taken;
        };
        let (mut ahead, behind): (Vec<_>, Vec<_>) = wrecks
            .iter_mut()
            .filter(|w| w.side == side && w.weapon == weapon)
            .partition(|w| first.is_some() && w.unit.as_ref() == first);
        ahead.extend(behind);
        for w in ahead {
            let k = n.min(if settled_only {
                w.points - w.this_stage
            } else {
                w.points
            });
            w.points -= k;
            w.this_stage = w.this_stage.min(w.points);
            w.towed = w.towed.min(w.points);
            n -= k;
            if k > 0 {
                taken.push(Taken {
                    unit: w.unit.clone(),
                    nation: w.nation,
                    points: k,
                });
            }
        }
        wrecks.retain(|w| w.points > 0);
        if wrecks.is_empty() {
            self.broken_down.remove(hex);
        }
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::breakdown::Wreck;
    use crate::clock::Half;
    use crate::order::Order;
    use crate::state::Modules;

    /// A module-on game in the Axis's phase K (the Axis Player A), with
    /// four broken-down M13/40 points beside an Axis combat unit that has
    /// fuel in range. Returns the hex.
    fn at_repair(data: &Data, modules: Modules) -> (GameState, HexId) {
        let mut state = GameState::with_modules(data, 5, modules).unwrap();
        crate::state::test_support::auto_place(data, &mut state);
        state.player_a = Some(Side::Axis);
        state.clock.phase = Phase::Repair;
        state.clock.half = Some(Half::A);
        let hex = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis && p.kind == PieceKind::Combat)
            .filter_map(|p| p.hex().cloned())
            .find(|h| {
                !modules.abstract_supply || !state.repair_fuel(data, Side::Axis, h).is_empty()
            })
            .expect("an Axis unit with fuel in range");
        state.broken_down.insert(
            hex.clone(),
            vec![Wreck {
                side: Side::Axis,
                nation: None,
                weapon: "M13/40".into(),
                points: 4,
                this_stage: 0,
                towed: 0,
                unit: None,
            }],
        );
        (state, hex)
    }

    fn repair(hex: &HexId) -> Order {
        Order::Repair {
            hex: hex.clone(),
            weapon: "M13/40".into(),
            fuel_from: None,
            unit: None,
        }
    }

    /// `at_repair` with its four loose points swapped for four held for
    /// each of two Axis units (61.38), and no fuel to pay. Returns the
    /// hex and the two units.
    fn two_owned_wrecks(data: &Data) -> (GameState, HexId, UnitId, UnitId) {
        let mut modules = Modules::ALL;
        modules.abstract_supply = false;
        let (mut state, hex) = at_repair(data, modules);
        let units: Vec<UnitId> = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis && p.kind == PieceKind::Combat)
            .filter_map(|p| p.id.unit())
            .take(2)
            .collect();
        let wreck = |u: &UnitId| Wreck {
            side: Side::Axis,
            nation: None,
            weapon: "M13/40".into(),
            points: 4,
            this_stage: 0,
            towed: 0,
            unit: Some(u.clone()),
        };
        state
            .broken_down
            .insert(hex.clone(), vec![wreck(&units[0]), wreck(&units[1])]);
        (state, hex, units[0].clone(), units[1].clone())
    }

    fn toe_of(state: &GameState, unit: &UnitId) -> u32 {
        state
            .pieces
            .values()
            .find(|p| p.id.unit().as_ref() == Some(unit))
            .unwrap()
            .toe
    }

    fn held_for(state: &GameState, hex: &HexId, unit: &UnitId) -> u32 {
        state.broken_down[hex]
            .iter()
            .filter(|w| w.unit.as_ref() == Some(unit))
            .map(|w| w.points)
            .sum()
    }

    #[test]
    fn armoured_cars_are_field_repaired_without_fuel_22_24() {
        let data = Data::load("grazianis-offensive").unwrap();
        for (land_gaps, needs) in [(true, false), (false, true)] {
            let mut modules = Modules::ALL;
            modules.land_gaps = land_gaps;
            let (mut state, hex) = at_repair(&data, modules);
            state.broken_down.get_mut(&hex).unwrap()[0].weapon = "armoured-car".into();
            for p in state.pieces.values_mut() {
                if let Some(load) = p.load.as_mut() {
                    load.fuel = 0;
                }
            }
            let offered = state
                .field_repairs(&data)
                .iter()
                .any(|(h, w, _)| *h == hex && w == "armoured-car");
            assert_eq!(offered, !needs);
            let order = Order::Repair {
                hex,
                weapon: "armoured-car".into(),
                fuel_from: None,
                unit: None,
            };
            assert_eq!(state.apply(&data, Side::Axis, order).is_err(), needs);
        }
    }

    #[test]
    fn a_repair_naming_the_second_wreck_s_unit_returns_the_points_to_it_61_38() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, hex, first, second) = two_owned_wrecks(&data);
        let (first_toe, second_toe) = (toe_of(&state, &first), toe_of(&state, &second));
        let mut repaired = 0;
        for _ in 0..50 {
            state.field_rolled.clear();
            let order = Order::Repair {
                hex: hex.clone(),
                weapon: "M13/40".into(),
                fuel_from: None,
                unit: Some(second.clone()),
            };
            let events = state.apply(&data, Side::Axis, order).unwrap();
            let Event::FieldRepaired { repaired: n, .. } = events[0] else {
                panic!("{events:?}");
            };
            repaired += n;
            if repaired > 0 {
                break;
            }
        }
        assert!(repaired > 0, "fifty rolls repaired nothing");
        // A roll repairs at most the four points held for the second unit
        // here (its share of eight), so all of it is the second's.
        assert!(repaired <= 4, "{repaired}");
        assert_eq!(toe_of(&state, &second), second_toe + repaired);
        assert_eq!(held_for(&state, &hex, &second), 4 - repaired);
        assert_eq!(
            toe_of(&state, &first),
            first_toe,
            "the first unit untouched"
        );
        assert_eq!(held_for(&state, &hex, &first), 4);
    }

    #[test]
    fn a_repair_naming_a_unit_with_no_wreck_there_is_refused_61_38() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, hex, _, _) = two_owned_wrecks(&data);
        let stranger = state
            .pieces
            .values()
            .filter(|p| p.side == Side::Axis)
            .filter_map(|p| p.id.unit())
            .find(|u| {
                state.broken_down[&hex]
                    .iter()
                    .all(|w| w.unit.as_ref() != Some(u))
            })
            .unwrap();
        let before = serde_json::to_value(&state).unwrap();
        let order = Order::Repair {
            hex: hex.clone(),
            weapon: "M13/40".into(),
            fuel_from: None,
            unit: Some(stranger),
        };
        let err = state.apply(&data, Side::Axis, order).unwrap_err();
        assert_eq!(err.case, "61.38", "{err:?}");
        // Naming a stranger costs no roll and no fuel.
        assert_eq!(serde_json::to_value(&state).unwrap(), before);
    }

    #[test]
    fn a_save_with_pooled_repaired_points_loads_without_them() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (state, _) = at_repair(&data, Modules::ALL);
        let mut v = serde_json::to_value(&state).unwrap();
        v["repaired"] = serde_json::json!({ "axis": { "M13/40": 2 } });
        let loaded: GameState = serde_json::from_value(v).unwrap();
        assert!(loaded.repaired.is_empty());
        let mut v = serde_json::to_value(&state).unwrap();
        v["repaired"] = serde_json::json!({ "axis": { "C4021": {} } });
        let loaded: GameState = serde_json::from_value(v).unwrap();
        assert!(loaded.repaired.is_empty());
    }

    #[test]
    fn a_field_roll_returns_its_share_and_pays_a_fuel_a_point_22_2x() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, hex) = at_repair(&data, Modules::ALL);
        assert_eq!(
            state.field_repairs(&data),
            vec![(hex.clone(), "M13/40".to_string(), 4)]
        );
        let source = state.repair_fuel(&data, Side::Axis, &hex)[0].clone();
        let fuel = state.pieces[&source].load.unwrap().fuel;
        let events = state.apply(&data, Side::Axis, repair(&hex)).unwrap();
        let Event::FieldRepaired {
            die,
            repaired,
            attempted,
            ..
        } = events[0]
        else {
            panic!("{events:?}");
        };
        assert_eq!(attempted, 4.min(fuel));
        let pct = data
            .vehicle_repair
            .row(die)
            .unwrap()
            .field_tank_percent
            .unwrap();
        assert_eq!(repaired, cna_rules::breakdown::losses(attempted, pct));
        assert_eq!(state.pieces[&source].load.unwrap().fuel, fuel - attempted);
        let left: u32 = state
            .broken_down
            .get(&hex)
            .into_iter()
            .flatten()
            .map(|w| w.points)
            .sum();
        assert_eq!(left + repaired, 4);
        // The repaired points stand where they were repaired (20.41).
        let waiting = state
            .repaired
            .get(&Side::Axis)
            .and_then(|m| m.get(&hex))
            .and_then(|m| m.get("M13/40"))
            .copied();
        assert_eq!(waiting.unwrap_or(0), repaired);
    }

    #[test]
    fn armoured_cars_and_recce_trucks_repair_by_points_not_percent_22_8_r_125() {
        let data = Data::load("grazianis-offensive").unwrap();
        type Column = fn(&cna_data::repair::RepairRow) -> Option<u32>;
        let cars: Column = |r| r.field_armoured_car;
        let trucks: Column = |r| r.field_truck;
        for (class, column) in [
            ("armoured-car", cars),
            ("armoured-recce", cars),
            ("truck", trucks),
        ] {
            let (mut state, hex) = at_repair(&data, Modules::ALL);
            state.broken_down.get_mut(&hex).unwrap()[0].weapon = class.into();
            let order = Order::Repair {
                hex: hex.clone(),
                weapon: class.into(),
                fuel_from: None,
                unit: None,
            };
            let events = state.apply(&data, Side::Axis, order).unwrap();
            let Event::FieldRepaired {
                die,
                repaired,
                attempted,
                ..
            } = events[0]
            else {
                panic!("{events:?}");
            };
            let row = data.vehicle_repair.row(die).unwrap();
            assert_eq!(repaired, column(row).unwrap().min(attempted), "{class}");
        }
    }

    /// `at_repair`'s wreck made a captured Commonwealth one of `weapon`,
    /// rolled for until some is repaired; returns the state, the hex and
    /// the points repaired.
    fn repair_captured(data: &Data, modules: Modules, weapon: &str) -> (GameState, HexId, u32) {
        let (mut state, hex) = at_repair(data, modules);
        let w = &mut state.broken_down.get_mut(&hex).unwrap()[0];
        w.nation = Some(Nation::Cw);
        w.weapon = weapon.into();
        let mut repaired = 0;
        for _ in 0..50 {
            state.field_rolled.clear();
            let order = Order::Repair {
                hex: hex.clone(),
                weapon: weapon.into(),
                fuel_from: None,
                unit: None,
            };
            let events = state.apply(data, Side::Axis, order).unwrap();
            let Event::FieldRepaired { repaired: n, .. } = events[0] else {
                panic!("{events:?}");
            };
            repaired += n;
            if repaired > 0 {
                break;
            }
        }
        assert!(repaired > 0, "fifty rolls repaired nothing");
        (state, hex, repaired)
    }

    fn waiting(state: &GameState, hex: &HexId) -> Vec<(String, u32)> {
        state.repaired[&Side::Axis][hex]
            .iter()
            .map(|(k, n)| (k.clone(), *n))
            .collect()
    }

    #[test]
    fn a_captured_wreck_repaired_is_a_captured_equipment_point_r_152() {
        let data = Data::load("grazianis-offensive").unwrap();
        // A Commonwealth tank model, by its OA name.
        let tank = data
            .weapons
            .rows()
            .filter(|r| r.nation == Nation::Cw && r.class == cna_data::weapons::WeaponClass::Tank)
            .find_map(|r| data.weapons.oa_name(&r.id))
            .expect("a Commonwealth tank")
            .to_string();
        let (state, hex, n) = repair_captured(&data, Modules::ALL, &tank);
        // Under its own model's name no Axis unit could absorb it.
        assert_eq!(waiting(&state, &hex), [("captured tank".to_string(), n)]);
        // An armoured car's point gives two armoured-recce points, as a
        // surrendering one's does.
        let (state, hex, n) = repair_captured(&data, Modules::ALL, "armoured-car");
        assert_eq!(
            waiting(&state, &hex),
            [("captured armoured recce".to_string(), 2 * n)]
        );
        // The side's own wrecks keep their model's name.
        let mut own = Modules::ALL;
        own.captured_wrecks = false;
        let (state, hex, n) = repair_captured(&data, own, &tank);
        assert_eq!(waiting(&state, &hex), [(tank, n)]);
    }

    #[test]
    fn fuel_is_taken_across_the_sources_in_range_22_24() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, hex) = at_repair(&data, Modules::ALL);
        let sources = state.repair_fuel(&data, Side::Axis, &hex);
        assert!(sources.len() >= 2, "{sources:?}");
        // One fuel each in the first two sources, none in the rest.
        for (i, q) in sources.iter().enumerate() {
            state.pieces.get_mut(q).unwrap().load.as_mut().unwrap().fuel = u32::from(i < 2);
        }
        let events = state.apply(&data, Side::Axis, repair(&hex)).unwrap();
        let Event::FieldRepaired { attempted, .. } = events[0] else {
            panic!("{events:?}");
        };
        assert_eq!(attempted, 2);
    }

    #[test]
    fn a_dummy_alone_with_the_vehicles_opens_nothing_22_21() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, hex) = at_repair(
            &data,
            Modules {
                breakdown: true,
                ..Modules::default()
            },
        );
        let away = HexId::parse("A0101").unwrap();
        let here: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| p.hex() == Some(&hex))
            .map(|p| p.id.clone())
            .collect();
        for id in here {
            state.put(&id, crate::piece::Location::Hex(away.clone()));
        }
        let dummy = state
            .pieces
            .values()
            .find(|p| p.side == Side::Axis && p.kind == PieceKind::DummySupplyUnit)
            .map(|p| p.id.clone())
            .expect("an Axis dummy");
        state.put(&dummy, crate::piece::Location::Hex(hex.clone()));
        assert!(state.field_repairs(&data).is_empty());
    }

    #[test]
    fn one_roll_per_type_per_hex_per_phase_22_23() {
        let data = Data::load("grazianis-offensive").unwrap();
        // Many points so that some are still there after the first roll.
        let (mut state, hex) = at_repair(
            &data,
            Modules {
                breakdown: true,
                ..Modules::default()
            },
        );
        state.broken_down.get_mut(&hex).unwrap()[0].points = 40;
        state.apply(&data, Side::Axis, repair(&hex)).unwrap();
        assert!(state.field_repairs(&data).is_empty());
        let err = state.apply(&data, Side::Axis, repair(&hex)).unwrap_err();
        assert_eq!(err.case, "22.23");
    }

    #[test]
    fn no_field_repair_by_the_other_side_or_without_a_friendly_unit_22_21() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, hex) = at_repair(&data, Modules::ALL);
        // The Commonwealth is not to act (5.2), so cannot repair.
        assert!(state.apply(&data, Side::Cw, repair(&hex)).is_err());
        let ids: Vec<PieceId> = state
            .pieces
            .values()
            .filter(|p| p.hex() == Some(&hex))
            .map(|p| p.id.clone())
            .collect();
        let elsewhere = HexId::parse("A0101").unwrap();
        for id in ids {
            state.pieces.get_mut(&id).unwrap().location =
                crate::piece::Location::Hex(elsewhere.clone());
        }
        assert!(state.field_repairs(&data).is_empty());
        let err = state.apply(&data, Side::Axis, repair(&hex)).unwrap_err();
        assert_eq!(err.case, "22.21");
    }

    #[test]
    fn phase_k_is_skipped_with_nothing_to_repair() {
        let data = Data::load("grazianis-offensive").unwrap();
        let (mut state, _) = at_repair(&data, Modules::ALL);
        assert!(state.repairs_to_try(&data));
        state.broken_down.clear();
        assert!(!state.repairs_to_try(&data));
    }
}
