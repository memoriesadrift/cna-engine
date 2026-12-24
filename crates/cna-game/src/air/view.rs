//! What one side sees of the air (3.61): its own squadrons, SGSUs and
//! committed missions; of the enemy only the facilities, which are on
//! the map. Built from nothing, so a new field of the state is hidden
//! until it is added here.

use super::{AirState, Condition};
use crate::data::Data;
use crate::state::GameState;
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
            })
        })
        .collect();
    let committed: Map<String, Value> = air
        .committed
        .iter()
        .filter(|(s, _)| mine(**s))
        .map(|(s, sorties)| (s.to_string(), json!(sorties)))
        .collect();
    let unconfirmed: BTreeSet<Side> = air.unconfirmed.clone();
    json!({
        "facilities": facilities,
        "squadrons": squadrons,
        "sgsus": sgsus,
        "committed": committed,
        "pinned": air.pinned,
        "unconfirmed": unconfirmed,
        "ports": air.ports,
        "roads_cut": air.roads_cut,
        "rail_cut": air.rail_cut,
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
