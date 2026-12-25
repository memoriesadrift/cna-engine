//! What one side sees of the air (3.61): its own squadrons, SGSUs and
//! committed missions; of the enemy only the facilities, which are on
//! the map. Built from nothing, so a new field of the state is hidden
//! until it is added here.

use super::Mission;
use super::{AirState, Condition};
use crate::data::Data;
use crate::state::GameState;
use cna_data::air::AircraftClass;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The `air` field of a view. `viewer` none is a spectator; `open`, open
/// information.
pub(crate) fn view(state: &GameState, data: &Data, viewer: Option<Side>, open: bool) -> Value {
    let Some(air) = &state.air else {
        return Value::Null;
    };
    let mine = |s: Side| open || viewer == Some(s);
    let facilities: Vec<Value> = air
        .facilities
        .iter()
        .map(|(id, f)| {
            json!({
                "id": id, "name": f.name, "side": f.side, "kind": f.kind,
                "hex": f.at.hex(), "level": f.level,
            })
        })
        .collect();
    let squadrons: Vec<Value> = air
        .squadrons
        .iter()
        .filter(|(_, s)| mine(s.side))
        .map(|(id, s)| squadron(state, data, air, id, s))
        .collect();
    let sgsus: Vec<Value> = air
        .sgsus
        .iter()
        .filter(|(_, g)| mine(g.side))
        .map(|(id, g)| {
            json!({
                "id": id,
                "side": g.side,
                "facility": g.facility,
                "squadron": g.squadron,
                "hex": state.air_sgsu_hex(g),
                "moved": g.moved,
                "fallback": g.fallback,
            })
        })
        .collect();
    // 35.11: the counters stand on the map; what is in them does not show.
    let enemy_sgsus: BTreeSet<(Side, HexId)> = air
        .sgsus
        .values()
        .filter(|g| viewer.is_some_and(|v| v != g.side))
        .filter_map(|g| Some((g.side, state.air_sgsu_hex(g)?)))
        .collect();
    let enemy_sgsus: Vec<Value> = enemy_sgsus
        .into_iter()
        .map(|(side, hex)| json!({"side": side, "hex": hex}))
        .collect();
    let committed: Map<String, Value> = air
        .committed
        .iter()
        .filter(|(s, _)| mine(**s))
        .map(|(s, sorties)| (s.to_string(), json!(sorties)))
        .collect();
    // Flights in the air: a side's own in full; of the enemy's only the
    // hexes they are bound for, by day or night (34.71, 41.44).
    let up = air.sky.iter().flat_map(|s| &s.flights);
    let flights: Vec<Value> = up
        .clone()
        .filter(|f| mine(f.side))
        .map(|f| {
            json!({
                "side": f.side, "squadron": f.squadron, "from": f.from,
                "hex": f.to, "mission": f.mission, "night": f.night,
                "planes": f.planes.len(), "fought": f.fought,
            })
        })
        .collect();
    // 34.73: one counter a class in the hex, neither number nor type.
    let mut seen: BTreeMap<(Side, &str, bool), BTreeSet<&str>> = BTreeMap::new();
    for f in up.filter(|f| viewer.is_some_and(|v| v != f.side)) {
        let Some(hex) = f.to.as_ref() else { continue };
        let classes = seen.entry((f.side, hex.as_str(), f.night)).or_default();
        for a in f.planes.iter().filter_map(|id| air.aircraft.get(id)) {
            classes.insert(match data.air.types[&a.type_id].class {
                _ if matches!(f.mission, Mission::Transport { .. }) => "transport",
                AircraftClass::Fighter => "fighter",
                AircraftClass::Bomber => "bomber",
            });
        }
    }
    let contacts: Vec<Value> = seen
        .into_iter()
        .map(|((side, hex, night), classes)| {
            json!({"side": side, "hex": hex, "night": night, "classes": classes})
        })
        .collect();
    let intercepts = viewer.map_or_else(Vec::new, |v| state.air_intercepts(data, v));
    let unconfirmed: BTreeSet<Side> = air.unconfirmed.clone();
    // With the Logistics Game, what each of the viewer's facilities holds
    // and, for the Axis, what its convoys carry.
    let joint = state.air_joint();
    let mut stocks: Map<String, Value> = Map::new();
    if joint {
        for side in [Side::Axis, Side::Cw].into_iter().filter(|s| mine(*s)) {
            stocks.extend(state.air_stock_view(data, side));
        }
    }
    let at_sea: Vec<Value> = if joint && mine(Side::Axis) {
        state
            .air_lanes_at_sea()
            .into_iter()
            .map(|lane| json!({"lane": lane, "tons": state.air_convoy_tons(data, lane)}))
            .collect()
    } else {
        Vec::new()
    };
    let unsupplied: Vec<&String> = air
        .unsupplied
        .iter()
        .filter(|id| air.sgsus.get(*id).is_some_and(|g| mine(g.side)))
        .collect();
    json!({
        "joint": joint,
        "later": state.modules.air_rules_2,
        "malta_guns": if mine(Side::Cw) { state.air_malta_gun_options(data, Side::Cw) } else { Vec::new() },
        "stocks": stocks,
        "at_sea": at_sea,
        "unsupplied": unsupplied,
        "facilities": facilities,
        "squadrons": squadrons,
        "sgsus": sgsus,
        "enemy_sgsus": enemy_sgsus,
        "committed": committed,
        "flights": flights,
        "contacts": contacts,
        "intercepts": intercepts,
        "pinned": air.pinned,
        "unconfirmed": unconfirmed,
        "ports": air.ports,
        "roads_cut": air.roads_cut,
        "rail_cut": air.rail_cut,
        // 3.61: each side's strategic plan and depots are its own; the
        // convoys at sea the Axis's, what reconnaissance has found the
        // Commonwealth's (47.63).
        "strategic": air.strategic.iter().filter(|s| air.squadrons.get(*s).is_some_and(|q| mine(q.side))).collect::<Vec<_>>(),
        "convoys": if mine(Side::Axis) { air.convoys.clone() } else { Vec::new() },
        "found": if mine(Side::Cw) { air.found.clone() } else { BTreeSet::new() },
        "depots": air.depots.iter().filter(|id| state.is_depot(id) && state.pieces.get(*id).is_some_and(|p| mine(p.side))).collect::<Vec<_>>(),
        "raid": if mine(Side::Axis) { air.raid.clone() } else { None },
        "raid_allowance": if mine(Side::Axis) { state.air_raid_allowance() } else { BTreeMap::new() },
        "arrival_base": air.arrival_base.iter().filter(|(s, _)| mine(**s)).map(|(s, f)| (s.to_string(), json!(f))).collect::<Map<String, Value>>(),
        "withdraw_named": if mine(Side::Cw) { air.withdraw_named.clone() } else { BTreeSet::new() },
        "owed": if mine(Side::Cw) { air.owed.clone() } else { Vec::new() },
        "called": air.called.iter().filter(|(s, _)| mine(*s)).map(|(_, f)| f).collect::<Vec<_>>(),
        "flak_reserve": air.flak_reserve.iter().filter(|(s, _)| mine(**s)).map(|(s, n)| (s.to_string(), json!(n))).collect::<Map<String, Value>>(),
        "tactics": air.tactics.iter().filter(|(s, _)| mine(**s)).map(|(s, t)| (s.to_string(), json!(t))).collect::<Map<String, Value>>(),
    })
}

fn squadron(
    state: &GameState,
    data: &Data,
    air: &AirState,
    id: &str,
    s: &super::Squadron,
) -> Value {
    // Its planes by type, facility and readiness.
    let mut groups: BTreeMap<(&str, &str), [u32; 4]> = BTreeMap::new();
    let mut lost = 0;
    let mut down = 0;
    for a in air.aircraft.values().filter(|a| a.squadron == id) {
        match a.condition {
            Condition::Active => {
                let n = groups.entry((&a.type_id, &a.facility)).or_default();
                n[0] += 1;
                n[1] += u32::from(a.fuelled);
                n[2] += u32::from(a.armed);
                n[3] += u32::from(a.refitted);
            }
            Condition::Down => down += 1,
            Condition::Destroyed | Condition::Captured => lost += 1,
            Condition::Withdrawn => {}
        }
    }
    let planes: Vec<Value> = groups
        .into_iter()
        .map(|((type_id, facility), [total, fuelled, armed, refitted])| {
            let t = &data.air.types[type_id];
            json!({
                "type": type_id, "name": t.name, "class": t.class, "range": t.range,
                "transfer_only": t.transfer_only, "bomb": t.bomb, "tac_air": t.tac_air,
                "can": t.can, "facility": facility, "total": total,
                "fuelled": fuelled, "armed": armed, "refitted": refitted,
            })
        })
        .collect();
    let (ready, full) = AirState::complement(s.nation, state.clock.game_turn);
    json!({
        "id": id, "side": s.side, "nation": s.nation, "ready": ready, "full": full,
        "pilots": s.pilots, "sorties": s.sorties, "planes": planes,
        "down": down, "lost": lost,
    })
}
