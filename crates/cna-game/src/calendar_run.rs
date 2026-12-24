//! A run through a scenario's whole calendar in which both sides do the
//! least the rules let them: pass, decline, or the smallest forced
//! answer. It plays no game worth the name; it shows that every
//! scheduled event happens. Ignored: run it by name.
//!
//! `CNA_CALENDAR_SCENARIO` picks the scenario (default `campaign-game`),
//! `CNA_CALENDAR_DIR` takes the log and a save every five Game-Turns,
//! `CNA_CALENDAR_RESUME` names a save to carry on from. It stops after
//! `CNA_CALENDAR_SECONDS` (default 900).

#[cfg(test)]
mod tests {
    use crate::clock::{Phase, Segment};
    use crate::combat::SealedStep;
    use crate::data::Data;
    use crate::order::Order;
    use crate::reach::Purpose;
    use crate::state::test_support::{auto_place, first_arrival};
    use crate::state::{GameState, Modules, Pending};
    use std::io::Write;
    use std::time::Instant;

    /// Events worth a line in the log.
    const LOGGED: [&str; 30] = [
        "arrived",
        "withdrawn",
        "withdrawal-failed",
        "withdrawal-trucks",
        "trucks-landed",
        "convoy-allowance",
        "convoys-planned",
        "cargo-landed",
        "bizerta-opened",
        "game-over",
        "reinforced",
        "sgsu-arrived",
        "pilot-arrived",
        "withdrawn",
        "based",
        "drawn",
        "malta-level",
        "malta-raided",
        "malta-built",
        "convoy-lanes-set",
        "trucks-scheduled",
        "convoy-bombed",
        "rommel-recalled",
        "air-lifted",
        "convoy-cancelled",
        "rations-set",
        "absorbed",
        "facility-repaired",
        "weather-set",
        "trained",
    ];

    /// The orders to try, least first.
    fn answers(data: &Data, state: &GameState) -> Vec<Order> {
        match &state.pending {
            Some(Pending::PlaceArrivals { .. }) => vec![first_arrival(data, state)],
            Some(Pending::DeclareZoc { .. }) => vec![Order::DeclareZoc { exerting: vec![] }],
            Some(Pending::Sealed { step, .. }) => vec![match step {
                SealedStep::GunPositions => Order::GunPositions { forward: vec![] },
                SealedStep::Barrage => Order::Barrage { fires: vec![] },
                SealedStep::AssignForces => Order::AssignForces {
                    assignments: vec![],
                },
            }],
            Some(Pending::ForcedRetreat { side, pieces, .. }) => {
                let mut v = vec![Order::Pass];
                if let Some(r) = state
                    .reachable(data, *side, pieces, Purpose::ForcedRetreat)
                    .ok()
                    .and_then(|r| r.into_iter().next())
                {
                    v.push(Order::Retreat {
                        path: r.path,
                        fuel_from: None,
                    });
                }
                v
            }
            Some(_) => vec![Order::Pass],
            None if state.clock.phase == Phase::InitiativeDeclaration => {
                vec![Order::DeclareInitiative {
                    player_a: state.to_act().unwrap(),
                }]
            }
            None if state.clock.segment == Some(Segment::Movement)
                && state.sides_adjacent(data) =>
            {
                vec![Order::EndSegment, Order::Pass]
            }
            None => vec![Order::Pass, Order::EndSegment],
        }
    }

    #[test]
    #[ignore = "a run through the whole calendar; minutes"]
    fn pass_only_through_the_calendar() {
        let slug = std::env::var("CNA_CALENDAR_SCENARIO").unwrap_or("campaign-game".into());
        let dir = std::path::PathBuf::from(
            std::env::var("CNA_CALENDAR_DIR").expect("CNA_CALENDAR_DIR for the log and saves"),
        );
        let limit: u64 = std::env::var("CNA_CALENDAR_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(900);
        let data = Data::load(&slug).unwrap();
        let mut state = match std::env::var("CNA_CALENDAR_RESUME") {
            Ok(path) => serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap(),
            Err(_) => {
                let mut modules = Modules::LOGISTICS;
                modules.air_game = true;
                let mut state = GameState::with_modules(&data, 1, modules).unwrap();
                auto_place(&data, &mut state);
                state
            }
        };
        let mut log = std::fs::File::create(dir.join(format!("{slug}.log"))).unwrap();
        let start = Instant::now();
        let mut turn = 0;
        let mut orders = 0u64;
        while !state.is_over() && start.elapsed().as_secs() < limit {
            if state.clock.game_turn != turn {
                turn = state.clock.game_turn;
                let alive = |s| {
                    state
                        .pieces
                        .values()
                        .filter(|p| p.side == s && p.location != crate::piece::Location::Eliminated)
                        .count()
                };
                writeln!(
                    log,
                    "turn {turn} at {}s, {orders} orders, pieces axis {} cw {}",
                    start.elapsed().as_secs(),
                    alive(cna_data::scenario::Side::Axis),
                    alive(cna_data::scenario::Side::Cw),
                )
                .unwrap();
                if turn % 5 == 0 {
                    std::fs::write(
                        dir.join(format!("{slug}-gt{turn}.json")),
                        serde_json::to_string(&state).unwrap(),
                    )
                    .unwrap();
                }
            }
            let player = state.to_act().expect("someone to act");
            let mut refused = Vec::new();
            let mut done = None;
            for order in answers(&data, &state) {
                match state.apply(&data, player, order.clone()) {
                    Ok(events) => {
                        done = Some(events);
                        break;
                    }
                    Err(e) => refused.push(format!("{order:?}: {e:?}")),
                }
            }
            let Some(events) = done else {
                writeln!(
                    log,
                    "STUCK at {} {:?}: {refused:?}",
                    state.clock, state.pending
                )
                .unwrap();
                break;
            };
            orders += 1;
            let at = format!("{}/{}", state.clock.game_turn, state.clock.stage);
            for event in events {
                let v = serde_json::to_value(&event).unwrap();
                let name = |v: &serde_json::Value| {
                    v.as_object()
                        .and_then(|o| o.keys().next().cloned())
                        .or_else(|| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                };
                let mut kind = name(&v);
                let mut body = v.clone();
                if kind == "air" {
                    body = v["air"].clone();
                    kind = name(&body);
                }
                if LOGGED.contains(&kind.as_str()) {
                    writeln!(log, "{at} {body}").unwrap();
                }
            }
        }
        writeln!(
            log,
            "stopped at {} after {}s, {orders} orders, over {}",
            state.clock,
            start.elapsed().as_secs(),
            state.is_over()
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("{slug}-end.json")),
            serde_json::to_string(&state).unwrap(),
        )
        .unwrap();
    }
}
