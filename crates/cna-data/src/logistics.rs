//! The Logistics Game's charts: ammunition consumption (50.2), truck
//! characteristics (54.2), supply dump capacity (54.13) and supply dump
//! demolition (54.17).

use crate::errata::load_table;
use crate::source::Source;
use anyhow::{Context, Result};
use serde::Deserialize;

/// Ammunition Points per TOE Strength Point, by what it does (50.2, with
/// E-037's 1 for infantry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmmoRates {
    pub barrage: u32,
    pub anti_armour: u32,
    pub anti_air: u32,
    /// Close assault by armour, gun, machine-gun and heavy weapons units.
    pub assault_heavy: u32,
    /// Close assault by any other infantry.
    pub assault_infantry: u32,
}

/// Supply Points of each kind one truck point carries, and what it burns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Cargo {
    pub ammo: u32,
    pub fuel: u32,
    pub stores: u32,
    pub water: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct TruckRow {
    /// The convoy CPA when carrying supplies (53.22).
    pub cpa: u32,
    pub cargo: Cargo,
    pub fuel_capacity: u32,
    pub fuel_consumption: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TruckRows {
    pub light: TruckRow,
    pub medium: TruckRow,
    pub heavy: TruckRow,
}

/// The most of each kind a location holds; `None` is unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    pub ammo: Option<u32>,
    pub fuel: Option<u32>,
    pub stores: Option<u32>,
    pub water: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpCapacity {
    pub unlimited: Capacity,
    pub village: Capacity,
    pub other: Capacity,
    /// A hex with no dump.
    pub non_dump: Capacity,
}

/// Percentage destroyed by modified die (54.17, E-032).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Demolition(Vec<(i32, u32)>);

impl Demolition {
    /// The percentage for a modified die, the ends of the table holding
    /// past them.
    pub fn percent(&self, die: i32) -> u32 {
        let low = self.0.first().expect("rows").0;
        let high = self.0.last().expect("rows").0;
        let die = die.clamp(low, high);
        self.0
            .iter()
            .find(|(d, _)| *d == die)
            .map(|(_, p)| *p)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogisticsTables {
    pub ammo: AmmoRates,
    pub trucks: TruckRows,
    pub dumps: DumpCapacity,
    pub demolition: Demolition,
    pub wells: Wells,
    pub evaporation: Evaporation,
}

/// Per cents of fuel and water lost (49.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evaporation {
    pub standard: u32,
    pub hot: u32,
    pub commonwealth: u32,
}

#[derive(Deserialize)]
struct RawRate {
    id: String,
    percent: u32,
}

/// What one draw of a village or bir well gives for each die (52.7), and
/// the poisoning table (52.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wells {
    /// Water Points and whether a second die tests depletion, by die - 1.
    pub village: [(u32, bool); 6],
    pub bir: [(u32, bool); 6],
    pub depleted_on: u8,
    pub poison: Attempt,
    pub sweeten: Attempt,
}

/// A well-poisoning or sweetening attempt: its CP cost, and the highest
/// die that succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    pub cp: u32,
    pub success_up_to: u8,
}

#[derive(Deserialize)]
struct RawWell {
    source: String,
    results: Vec<RawDraw>,
}

#[derive(Deserialize)]
struct RawDraw {
    die: u8,
    points: u32,
    depletion_check: bool,
}

#[derive(Deserialize)]
struct RawAttempt {
    attempt: String,
    cp: u32,
    success_on: Vec<u8>,
}

#[derive(Deserialize)]
struct AmmoRow {
    mode: String,
    action: String,
    #[serde(default)]
    applies_to: Vec<String>,
    ammo: serde_json::Value,
}

#[derive(Deserialize)]
struct RawTruck {
    truck: String,
    cpa: RawCpa,
    supply_points: Cargo,
    fuel_capacity: u32,
    fuel_consumption: u32,
}

#[derive(Deserialize)]
struct RawCpa {
    supplies: u32,
}

#[derive(Deserialize)]
struct RawDump {
    location: String,
    ammo: serde_json::Value,
    fuel: serde_json::Value,
    stores: serde_json::Value,
    water: serde_json::Value,
}

#[derive(Deserialize)]
struct RawDemolition {
    die: i32,
    percent: u32,
}

fn rows<T: serde::de::DeserializeOwned>(src: &dyn Source, name: &str) -> Result<Vec<T>> {
    let mut table = load_table(src, name)?;
    serde_json::from_value(table["rows"].take()).with_context(|| format!("parsing {name}"))
}

impl LogisticsTables {
    pub fn load_from(src: &dyn Source) -> Result<LogisticsTables> {
        let ammo: Vec<AmmoRow> = rows(src, "ammunition-consumption")?;
        let rate = |action: &str, class: Option<&str>| -> Result<u32> {
            ammo.iter()
                .find(|r| {
                    r.mode == "played"
                        && r.action == action
                        && class.is_none_or(|c| r.applies_to.iter().any(|a| a == c))
                })
                .and_then(|r| r.ammo.as_u64())
                .map(|n| n as u32)
                .with_context(|| format!("ammunition-consumption: no rate for {action}"))
        };
        let trucks: Vec<RawTruck> = rows(src, "truck-characteristics")?;
        let truck = |name: &str| -> Result<TruckRow> {
            let t = trucks
                .iter()
                .find(|t| t.truck == name)
                .with_context(|| format!("truck-characteristics: no {name} row"))?;
            Ok(TruckRow {
                cpa: t.cpa.supplies,
                cargo: t.supply_points,
                fuel_capacity: t.fuel_capacity,
                fuel_consumption: t.fuel_consumption,
            })
        };
        let dumps: Vec<RawDump> = rows(src, "supply-dump-capacity")?;
        let dump = |name: &str| -> Result<Capacity> {
            let d = dumps
                .iter()
                .find(|d| d.location == name)
                .with_context(|| format!("supply-dump-capacity: no {name} row"))?;
            let n = |v: &serde_json::Value| v.as_u64().map(|n| n as u32);
            Ok(Capacity {
                ammo: n(&d.ammo),
                fuel: n(&d.fuel),
                stores: n(&d.stores),
                water: n(&d.water),
            })
        };
        let mut demolition: Vec<(i32, u32)> = rows::<RawDemolition>(src, "supply-dump-demolition")?
            .into_iter()
            .map(|r| (r.die, r.percent))
            .collect();
        demolition.sort_unstable();
        let wells: Vec<RawWell> = rows(src, "water-availability")?;
        let well = |name: &str| -> Result<[(u32, bool); 6]> {
            let w = wells
                .iter()
                .find(|w| w.source == name)
                .with_context(|| format!("water-availability: no {name} row"))?;
            let mut out = [(0, false); 6];
            for d in 1..=6u8 {
                let r = w
                    .results
                    .iter()
                    .find(|r| r.die == d)
                    .with_context(|| format!("water-availability: {name} has no die {d}"))?;
                out[usize::from(d - 1)] = (r.points, r.depletion_check);
            }
            Ok(out)
        };
        let attempts: Vec<RawAttempt> = rows(src, "well-poisoning")?;
        let attempt = |name: &str| -> Result<Attempt> {
            let a = attempts
                .iter()
                .find(|a| a.attempt == name)
                .with_context(|| format!("well-poisoning: no {name} row"))?;
            Ok(Attempt {
                cp: a.cp,
                success_up_to: a.success_on.iter().copied().max().unwrap_or(0),
            })
        };
        let rates: Vec<RawRate> = rows(src, "fuel-evaporation")?;
        let rate_of = |id: &str| -> Result<u32> {
            rates
                .iter()
                .find(|r| r.id == id)
                .map(|r| r.percent)
                .with_context(|| format!("fuel-evaporation: no {id} row"))
        };
        Ok(LogisticsTables {
            ammo: AmmoRates {
                barrage: rate("barrage", None)?,
                anti_armour: rate("anti-armour", None)?,
                anti_air: rate("anti-air", None)?,
                assault_heavy: rate("close-assault", Some("armor-class"))?,
                assault_infantry: rate("close-assault", Some("infantry"))?,
            },
            trucks: TruckRows {
                light: truck("light")?,
                medium: truck("medium")?,
                heavy: truck("heavy")?,
            },
            dumps: DumpCapacity {
                unlimited: dump("major-city")?,
                village: dump("village")?,
                other: dump("other-terrain")?,
                non_dump: dump("non-dump")?,
            },
            demolition: Demolition(demolition),
            evaporation: Evaporation {
                standard: rate_of("standard")?,
                hot: rate_of("hot-weather")?,
                commonwealth: rate_of("commonwealth-1940-41")?,
            },
            wells: Wells {
                village: well("town")?,
                bir: well("bir")?,
                depleted_on: 1,
                poison: attempt("poison")?,
                sweeten: attempt("sweeten")?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_charts_load_with_their_errata() {
        let t = LogisticsTables::load_from(&crate::source::Fs).unwrap();
        let a = t.ammo;
        assert_eq!((a.barrage, a.anti_armour, a.anti_air), (4, 3, 2));
        // E-037: infantry pays 1.
        assert_eq!((a.assault_heavy, a.assault_infantry), (2, 1));
        assert_eq!(t.trucks.medium.cpa, 30);
        assert_eq!(t.trucks.light.cargo.fuel, 50);
        assert_eq!(t.dumps.other.fuel, Some(5000));
        assert_eq!(t.dumps.unlimited.fuel, None);
        // E-032's corrected ends.
        assert_eq!(t.demolition.percent(-1), 0);
        assert_eq!(t.demolition.percent(7), 100);
        assert_eq!(t.demolition.percent(12), 100);
        assert_eq!(t.wells.village[4], (350, true));
        assert_eq!(t.wells.bir[2], (150, false));
        assert_eq!((t.wells.sweeten.cp, t.wells.sweeten.success_up_to), (5, 3));
    }
}
