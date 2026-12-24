//! How far it is (34.11, 37.4): map hexes, and for places off the map
//! the Air Distance Chart and the Commonwealth base chart (R-168).

use super::Site;
use crate::data::Data;
use cna_data::map::HexId;

/// Further than any flight.
const FAR: u32 = 600;

fn map_distance(data: &Data, a: &HexId, b: &HexId) -> Option<u32> {
    data.map.distance(a, b, FAR)
}

fn to_hex(data: &Data, away: &str, target: &HexId) -> Option<u32> {
    let chart = &data.air.off_map;
    if let Some(base) = chart.commonwealth_bases.iter().find(|b| b.id == away) {
        return Some(base.hexes + map_distance(data, &base.entry_hex, target)?);
    }
    let nearest = |hexes: &[HexId]| {
        hexes
            .iter()
            .filter_map(|h| map_distance(data, h, target))
            .min()
    };
    let mut best: Option<u32> = None;
    let mut nearest_figured: Option<u32> = None;
    let mut nearest_barred: Option<u32> = None;
    for place in chart.places.iter().filter(|p| !p.hexes.is_empty()) {
        let Some(row) = chart.row(away, &place.id) else {
            continue;
        };
        let Some(onward) = nearest(&place.hexes) else {
            continue;
        };
        match row.hexes {
            Some(n) => {
                nearest_figured = Some(nearest_figured.map_or(onward, |b| b.min(onward)));
                best = Some(best.map_or(n + onward, |b| b.min(n + onward)));
            }
            None => nearest_barred = Some(nearest_barred.map_or(onward, |b| b.min(onward))),
        }
    }
    // A hex strictly nearer a P place than every figured one is out of
    // direct reach (R-168).
    match (nearest_barred, nearest_figured) {
        (Some(barred), Some(figured)) if barred < figured => None,
        _ => best,
    }
}

/// Hexes from `from` to `to` by air, or none where no flight joins them.
pub fn distance(data: &Data, from: &Site, to: &Site) -> Option<u32> {
    match (from, to) {
        (Site::Hex(a), Site::Hex(b)) => map_distance(data, a, b),
        (Site::Away(a), Site::Hex(h)) | (Site::Hex(h), Site::Away(a)) => to_hex(data, a, h),
        (Site::Away(a), Site::Away(b)) => {
            // 44.15: Malta's fields are one place.
            if a == b {
                return Some(0);
            }
            if let Some(row) = data.air.off_map.row(a, b) {
                return row.hexes;
            }
            let base = |id: &str| {
                data.air
                    .off_map
                    .commonwealth_bases
                    .iter()
                    .find(|x| x.id == id)
            };
            let (x, y) = (base(a)?, base(b)?);
            Some(x.hexes + y.hexes + map_distance(data, &x.entry_hex, &y.entry_hex)?)
        }
    }
}
