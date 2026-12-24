//! The Logistics Game's sea and port charts: port capacity (55.3), the
//! Axis convoy level and capacity charts (56.4, 56.5), coastal ships
//! (56.31) and equivalent weights (54.5).

use crate::errata::load_table;
use crate::source::Source;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Port {
    pub port: String,
    /// The maximum level (55.12).
    pub efficiency_level: u32,
    /// Supply tonnage per OpStage at the maximum level.
    pub max_tons: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tonnage {
    pub level: String,
    pub fixed_tons: u32,
    pub tons_per_pip: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CoastalShip {
    pub counter: String,
    pub capacity_tons: u32,
}

/// When truck points of a type may be planned, and how many (20.66).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PoolPeriod {
    /// The most of them in one Game-Turn.
    pub max: u32,
    pub from_turn: u8,
    #[serde(default)]
    pub to_turn: Option<u8>,
}

/// A truck row of the Axis Replacement Pool (20.66).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TruckPool {
    /// "light", "medium" or "heavy".
    pub item: String,
    /// The most in the whole Campaign Game (20.61).
    pub total: u32,
    /// Tons of naval convoy space a point takes (56.24).
    pub tonnage: u32,
    pub periods: Vec<PoolPeriod>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShippingTables {
    pub ports: Vec<Port>,
    /// A letter for each month of a year, none where no convoys sail.
    pub convoy_levels: BTreeMap<String, Vec<Option<String>>>,
    pub tonnage: Vec<Tonnage>,
    pub round_up_to: u32,
    pub coastal_ships: Vec<CoastalShip>,
    /// Tons of one point, in 24ths of a ton: ammunition, fuel, stores,
    /// water (54.5).
    pub ammo_24ths: u32,
    pub fuel_24ths: u32,
    pub stores_24ths: u32,
    pub water_24ths: u32,
    /// The Axis Replacement Pool's trucks, and how many Game-Turns after
    /// planning they arrive (20.66).
    pub axis_trucks: Vec<TruckPool>,
    pub trucks_arrive_turns_later: u8,
}

impl ShippingTables {
    pub fn load_from(src: &dyn Source) -> Result<Self> {
        let levels = load_table(src, "axis-convoy-level")?;
        let capacity = load_table(src, "axis-convoy-capacity")?;
        let weights = load_table(src, "equivalent-weights")?;
        let weight = |name: &str| -> Result<u32> {
            let text = weights["supply_tons"][name]
                .as_str()
                .with_context(|| format!("equivalent-weights: no {name}"))?;
            let (n, d) = text.split_once('/').unwrap_or((text, "1"));
            let (n, d): (u32, u32) = (n.parse()?, d.parse()?);
            if d == 0 || (n * 24) % d != 0 {
                bail!("equivalent-weights: {name} is not in 24ths of a ton");
            }
            Ok(n * 24 / d)
        };
        let pool = load_table(src, "axis-replacement-pool")?;
        Ok(ShippingTables {
            axis_trucks: serde_json::from_value(pool["trucks"]["rows"].clone())
                .context("axis-replacement-pool: trucks")?,
            trucks_arrive_turns_later: serde_json::from_value(
                pool["trucks"]["arrive_turns_later"].clone(),
            )?,
            ports: rows(src, "port-capacity")?,
            convoy_levels: serde_json::from_value(levels["levels"].clone())?,
            tonnage: serde_json::from_value(capacity["rows"].clone())?,
            round_up_to: serde_json::from_value(capacity["round_up_to"].clone())?,
            coastal_ships: rows(src, "axis-coastal-ships")?,
            ammo_24ths: weight("ammo")?,
            fuel_24ths: weight("fuel")?,
            stores_24ths: weight("stores")?,
            water_24ths: weight("water")?,
        })
    }

    /// The row for a port, the chart's "all others" where it has none.
    pub fn port(&self, id: &str) -> Option<&Port> {
        self.ports
            .iter()
            .find(|p| p.port == id)
            .or_else(|| self.ports.iter().find(|p| p.port == "all-others"))
    }

    /// The Axis's tonnage for a Game-Turn in `year` and `month` (1-12) on
    /// `die` (56.21): none where the chart prints a dash.
    pub fn tonnage_for(&self, year: u32, month: u32, die: u8) -> Option<u32> {
        let letter = self
            .convoy_levels
            .get(&year.to_string())?
            .get(usize::try_from(month.checked_sub(1)?).ok()?)?
            .as_ref()?;
        let row = self.tonnage.iter().find(|t| &t.level == letter)?;
        let tons = row.fixed_tons + row.tons_per_pip * u32::from(die);
        Some(tons.div_ceil(self.round_up_to) * self.round_up_to)
    }

    /// Whether the month's convoys sail at level G (55.3).
    pub fn level(&self, year: u32, month: u32) -> Option<&str> {
        self.convoy_levels
            .get(&year.to_string())?
            .get(usize::try_from(month.checked_sub(1)?).ok()?)?
            .as_deref()
    }
}

fn rows<T: DeserializeOwned>(src: &dyn Source, name: &str) -> Result<Vec<T>> {
    let table = load_table(src, name)?;
    serde_json::from_value(table["rows"].clone()).with_context(|| format!("{name}: rows"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_charts_match_the_rules_worked_figures() {
        let t = ShippingTables::load_from(&crate::source::Fs).unwrap();
        // 56.21's example: November 1941 is level E, a 4 gives 21,000.
        assert_eq!(t.tonnage_for(1941, 11, 4), Some(21_000));
        // Level B on a 3 rounds 11,500 up to 12,000.
        assert_eq!(t.tonnage_for(1942, 3, 3), Some(12_000));
        assert_eq!(t.tonnage_for(1940, 8, 3), None);
        assert_eq!(t.port("benghazi").unwrap().max_tons, 2500);
        assert_eq!(t.port("zuetina").unwrap().max_tons, 100);
        assert_eq!(
            (t.ammo_24ths, t.fuel_24ths, t.stores_24ths, t.water_24ths),
            (96, 3, 24, 4)
        );
        let ships: Vec<u32> = t.coastal_ships.iter().map(|s| s.capacity_tons).collect();
        assert_eq!(ships, [1000, 1000, 1000, 2000]);
    }
}
