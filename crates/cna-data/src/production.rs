//! The replacement charts: the Axis Replacement Pool (20.66), the
//! Commonwealth Production System (20.78) and Replacement Point training
//! times (20.43).

use crate::errata::load_table;
use crate::source::Source;
use crate::weapons::WeaponSystems;
use anyhow::{Context, Result};
use serde::Deserialize;

/// What a Replacement Point is for (20.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplacementClass {
    Infantry,
    Gun,
    Tank,
    Recce,
}

/// How often a period's cap comes round again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Per {
    Turn,
    Fortnight,
    Month,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ItemPeriod {
    #[serde(default)]
    pub max: Option<u32>,
    #[serde(default)]
    pub max_per: Option<Per>,
    pub from_turn: u8,
    #[serde(default)]
    pub to_turn: Option<u8>,
    /// The ceiling on all planned by the end of this period (20.66).
    #[serde(default)]
    pub total: Option<u32>,
}

/// One row of a production chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// "de", "it" or "cw".
    pub nation: &'static str,
    /// The chart's slug.
    pub item: String,
    /// The name its points wait and are absorbed under.
    pub weapon: String,
    pub class: ReplacementClass,
    /// The most in the whole Campaign Game, where the chart prints one.
    pub total: Option<u32>,
    pub periods: Vec<ItemPeriod>,
    /// Tons of convoy space a point (56.24); 0 for the Commonwealth.
    pub tonnage: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct TruckRoll {
    pub light: u32,
    pub medium: u32,
    pub heavy: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TruckRow {
    pub die: u8,
    pub turns_1_30: TruckRoll,
    pub turns_31_107: TruckRoll,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InfantryRow {
    pub dice: u8,
    pub points: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionTables {
    pub items: Vec<Item>,
    /// Game-Turns between planning and arrival (20.21).
    pub axis_lead: u8,
    pub cw_lead: u8,
    pub cw_trucks: Vec<TruckRow>,
    /// Game-turn bands of the infantry table, by turn planned in.
    pub infantry_bands: Vec<(u8, u8)>,
    pub infantry: Vec<InfantryRow>,
    /// OpStages of training by class (20.43).
    pub training: Vec<(ReplacementClass, u8)>,
}

/// Chart slug, weapon name and class, by nation.
#[rustfmt::skip]
const NAMES: &[(&str, &str, &str, ReplacementClass)] = {
    use ReplacementClass::{Gun, Infantry, Recce, Tank};
    &[
        ("de", "infantry", "German infantry", Infantry),
        ("de", "armed-recce", "German armoured recce", Recce),
        ("de", "light-aa", "Light (20mm & 37mm Flak)", Gun),
        ("de", "heavy-aa", "Heavy (88mm Flak)", Gun),
        ("de", "7-5cm-ig18", "7.5 cm(IG18) Light Infantry Gun", Gun),
        ("de", "10-5cm-k18", "10.5cm(K18) Medium Gun", Gun),
        ("de", "15cm-sfh18", "15cm(sFH18) Medium Field Howitzer", Gun),
        ("de", "15cm-sig33", "15cm (sIG33) Medium Infantry Gun", Gun),
        ("de", "15cm-k18", "15cm(K18) Gun", Gun),
        ("de", "17cm-k18", "17cm (K18) Gun", Gun),
        ("de", "21cm-mrs18", "21cm (mrs18) Howitzer", Gun),
        ("de", "sp-10-5cm", "10.5cm SP K18 Gun", Gun),
        ("de", "5cm-pak38", "5cm Pak 38", Gun),
        ("de", "2-8cm-spzb41", "2.8cm s.Pz.B.41 or 28/20 Pak", Gun),
        ("de", "7-62cm-pak-r", "7.62cm Pak(R)", Gun),
        ("de", "marder-iii", "Marder III (SP)", Gun),
        ("de", "pzii", "Pz II", Tank),
        ("de", "pziii-e", "Pz III E", Tank),
        ("de", "pziii-h", "Pz III H", Tank),
        ("de", "pziii-j-special", "Pz III J(Special)", Tank),
        ("de", "pziv-d", "Pz IV D", Tank),
        ("de", "pziv-e", "Pz IV E", Tank),
        ("de", "pziv-f2-special", "Pz IV F2 (Special)", Tank),
        ("it", "infantry", "Italian infantry", Infantry),
        ("it", "armoured-recce", "Italian armoured recce", Recce),
        ("it", "light-aa", "Light (20mm M/35 Breda)", Gun),
        ("it", "heavy-aa-75-46", "Heavy (75/46 Mod. 34)", Gun),
        ("it", "heavy-aa-90-53", "Heavy (90/53)", Gun),
        ("it", "47-32-mod-37", "47/32 Mod. 37", Gun),
        ("it", "65-17-gun", "65/17 Gun", Gun),
        ("it", "75-27-gun", "75/27 Gun", Gun),
        ("it", "75-18-howitzer", "75/18 Gun-Howitzer", Gun),
        ("it", "100-17-howitzer", "100/17 Howitzer", Gun),
        ("it", "105-28-gun", "105/28 Gun", Gun),
        ("it", "semovente-75-18", "75/18 Gun", Gun),
        ("it", "149-13-howitzer", "149/13 Howitzer", Gun),
        ("it", "para-art", "ParaArt", Gun),
        ("it", "149mm-fr", "149mm Vichy French", Gun),
        ("it", "155mm-rimailho-fr", "155mm Rimhailo(Fr.)", Gun),
        ("it", "cv-l3-or-cv-33-35", "CV 33(L3/35)", Tank),
        ("it", "ca-l6-40", "L 6/40", Tank),
        ("it", "ca-m-13-40", "M 13/40", Tank),
        ("it", "ca-m-14-41", "M14/41", Tank),
        ("cw", "armoured-recce", "Commonwealth armoured recce", Recce),
        ("cw", "light-aa", "Light AA (Bofors 40mm)", Gun),
        ("cw", "heavy-aa", "Heavy AA (3.7\")", Gun),
        ("cw", "25-pounder", "25-pounder Gun", Gun),
        ("cw", "4-5-inch-gun", "4.5\" Gun", Gun),
        ("cw", "5-5-inch-howitzer", "5.5\" Gun/Howitzer", Gun),
        ("cw", "155mm-howitzer", "155mm Howitzer", Gun),
        ("cw", "2-pounder", "2-pounder", Gun),
        ("cw", "6-pounder", "6-pounder", Gun),
        ("cw", "sp-6-pounder", "SP 6-pounder", Gun),
        ("cw", "17-pounder", "17-pounder", Gun),
        ("cw", "mark-vi-light", "Mark VI Light", Tank),
        ("cw", "a9-cruiser", "A9 Cruiser", Tank),
        ("cw", "a10-cruiser", "A10 Cruiser", Tank),
        ("cw", "a13-cruiser", "A13 Cruiser", Tank),
        ("cw", "crusader-1", "Crusader Mk.I", Tank),
        ("cw", "crusader-2", "Crusader Mk.II", Tank),
        ("cw", "crusader-3", "Crusader Mk.III", Tank),
        ("cw", "matilda", "Matilda Mk.II", Tank),
        ("cw", "valentine", "Valentine Mk.II", Tank),
        ("cw", "stuart", "Stuart M3", Tank),
        ("cw", "grant", "Grant M3", Tank),
        ("cw", "sherman", "Sherman", Tank),
        ("cw", "churchill", "Churchill II", Tank),
    ]
};

#[derive(Deserialize)]
struct Row {
    item: String,
    #[serde(default)]
    total: Option<u32>,
    #[serde(default)]
    tonnage: u32,
    #[serde(default)]
    periods: Vec<ItemPeriod>,
    #[serde(flatten)]
    one: serde_json::Map<String, serde_json::Value>,
}

fn items(nation: &'static str, rows: &serde_json::Value) -> Result<Vec<Item>> {
    let rows: Vec<Row> = serde_json::from_value(rows.clone())
        .with_context(|| format!("replacement chart for {nation}"))?;
    rows.into_iter()
        .map(|row| {
            let (_, _, weapon, class) = NAMES
                .iter()
                .find(|(n, i, _, _)| *n == nation && *i == row.item)
                .with_context(|| format!("no weapon for {nation} {}", row.item))?;
            // The Commonwealth chart prints one period on the row itself.
            let periods = if row.periods.is_empty() {
                let mut one = row.one.clone();
                one.remove("sources");
                vec![serde_json::from_value(one.into())?]
            } else {
                row.periods
            };
            Ok(Item {
                nation,
                item: row.item,
                weapon: (*weapon).to_string(),
                class: *class,
                total: row.total,
                periods,
                tonnage: row.tonnage,
            })
        })
        .collect()
}

impl ProductionTables {
    pub fn load_from(src: &dyn Source) -> Result<Self> {
        let pool = load_table(src, "axis-replacement-pool")?;
        let cw = load_table(src, "cw-production")?;
        let training = load_table(src, "replacement-training")?;
        let mut all = items("de", &pool["german"]["rows"])?;
        all.extend(items("it", &pool["italian"]["rows"])?);
        all.extend(items("cw", &cw["chart"]["rows"])?);
        // A weapon's points go by the name the OA sheets use for it, so that
        // they fit the units that list it.
        let weapons = WeaponSystems::load_from(src)?;
        for item in &mut all {
            if matches!(item.class, ReplacementClass::Gun | ReplacementClass::Tank)
                && let Some(row) = weapons
                    .rows()
                    .find(|r| r.weapon == item.weapon && r.nation.as_str() == item.nation)
                && let Some(name) = weapons.oa_name(&row.id)
            {
                item.weapon = name.to_string();
            }
        }
        let mut times = Vec::new();
        for row in training["rows"]
            .as_array()
            .context("replacement-training")?
        {
            let class = match row["class"].as_str() {
                Some("infantry") => ReplacementClass::Infantry,
                Some("gun") => ReplacementClass::Gun,
                Some("tank") => ReplacementClass::Tank,
                Some("recce") => ReplacementClass::Recce,
                _ => continue,
            };
            times.push((class, serde_json::from_value(row["stages"].clone())?));
        }
        Ok(ProductionTables {
            items: all,
            axis_lead: serde_json::from_value(pool["german"]["arrive_turns_later"].clone())?,
            cw_lead: serde_json::from_value(cw["infantry"]["arrive_turns_later"].clone())?,
            cw_trucks: serde_json::from_value(cw["trucks"]["rows"].clone())
                .context("cw-production: trucks")?,
            infantry_bands: serde_json::from_value(cw["infantry"]["bands"].clone())?,
            infantry: serde_json::from_value(cw["infantry"]["rows"].clone())
                .context("cw-production: infantry")?,
            training: times,
        })
    }

    pub fn item(&self, nation: &str, item: &str) -> Option<&Item> {
        self.items
            .iter()
            .find(|i| i.nation == nation && i.item == item)
    }

    pub fn training_stages(&self, class: ReplacementClass) -> u8 {
        self.training
            .iter()
            .find(|(c, _)| *c == class)
            .map_or(0, |(_, n)| *n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_weapon_row_goes_by_an_oa_name_20_66_20_78() {
        let tables = ProductionTables::load_from(&crate::source::Fs).unwrap();
        let weapons = WeaponSystems::load().unwrap();
        let unknown: Vec<(&str, &str)> = tables
            .items
            .iter()
            .filter(|i| matches!(i.class, ReplacementClass::Gun | ReplacementClass::Tank))
            .filter(|i| {
                [
                    crate::oa::Nation::Cw,
                    crate::oa::Nation::De,
                    crate::oa::Nation::It,
                ]
                .into_iter()
                .filter(|n| n.as_str() == i.nation)
                .all(|n| weapons.resolve(n, &i.weapon).is_none())
            })
            .map(|i| (i.nation, i.item.as_str()))
            .collect();
        assert_eq!(unknown, []);
    }
}
