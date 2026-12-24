//! `cna-play`: the headless game from the command line. Files in, files
//! out; the engine itself never touches the file system, so the reading,
//! the writing and `Data::load` (which asks git for the `vendor/cna`
//! commit) all happen here.

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use cna_game::data::Data;
use cna_game::log::{Log, replay};
use cna_game::order::LoggedOrder;
use cna_game::piece::Location;
use cna_game::state::{GameState, Modules};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start a scenario and write its state.
    New {
        /// A scenario slug, e.g. `grazianis-offensive`.
        scenario: String,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Play without these modules (`Modules` in `cna-game`; every one
        /// is on otherwise), by name, repeated or comma-separated: e.g.
        /// `--without breakdown,fleet`. An unknown name lists them all.
        #[arg(long, value_delimiter = ',', value_name = "MODULE")]
        without: Vec<String>,
        /// Play the Logistics Game (48.0) in place of abstract supply.
        /// Unfinished, and not built for Operation Brevity.
        #[arg(long)]
        logistics: bool,
        /// Play with the Air Game (unfinished; not built for Operation
        /// Brevity). With `--logistics` it draws on those stocks.
        #[arg(long)]
        air: bool,
        #[arg(short, long, default_value = "state.json")]
        output: PathBuf,
    },
    /// Apply a file of orders (`[{"player": ..., "order": ...}, ...]`)
    /// to a state, in place, printing the events. Stops at the first
    /// illegal order without writing.
    Apply { state: PathBuf, orders: PathBuf },
    /// Write a state's log.
    Log {
        state: PathBuf,
        #[arg(short, long, default_value = "log.json")]
        output: PathBuf,
    },
    /// Rebuild a state from a log.
    Replay {
        log: PathBuf,
        #[arg(short, long, default_value = "state.json")]
        output: PathBuf,
    },
    /// A text summary of a state.
    Show { state: PathBuf },
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

/// A state file with the scenario's data: the scenario is read from the
/// file first, since loading a state checks it against the data.
fn load_state(path: &Path) -> Result<(Data, GameState)> {
    let json = read(path)?;
    let v: serde_json::Value = serde_json::from_str(&json).context("parsing the state")?;
    let Some(scenario) = v["scenario"].as_str() else {
        bail!("{}: no scenario", path.display());
    };
    let data = Data::load(scenario)?;
    let state = GameState::from_json(&json, &data)?;
    Ok((data, state))
}

fn write_state(path: &Path, state: &GameState) -> Result<()> {
    std::fs::write(path, state.to_json()?).with_context(|| format!("writing {}", path.display()))
}

fn show(state: &GameState) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}\n", state.clock));
    match state.to_act() {
        Some(side) => out.push_str(&format!("waiting on {side}")),
        None => out.push_str("game over"),
    }
    if let Some(p) = &state.pending {
        out.push_str(&format!(" ({p:?})"));
    }
    out.push('\n');
    if let Some(report) = &state.over {
        let level = |l: Option<cna_data::scenario::VictoryLevel>| {
            l.map_or("no victory".to_owned(), |l| format!("{l} victory"))
        };
        out.push_str(&format!(
            "victory: axis {}, cw {}\n",
            level(report.axis),
            level(report.cw)
        ));
        for c in &report.checked {
            out.push_str(&format!(
                "  {} {}: {} {} (held {})\n",
                c.side,
                c.level,
                c.objective,
                if c.met { "met" } else { "not met" },
                c.held
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        for u in &report.unchecked {
            out.push_str(&format!("  unchecked: {u}\n"));
        }
    }
    if let Some(i) = state.initiative {
        out.push_str(&format!("initiative: {i}"));
        if let Some(a) = state.player_a {
            out.push_str(&format!(", player A: {a}"));
        }
        out.push('\n');
    }
    out.push_str(&format!("weather: {:?}\n", state.weather));
    out.push_str(&format!("orders logged: {}\n", state.log.len()));
    let pending = state.pieces.values().filter(|p| p.is_pending()).count();
    out.push_str(&format!(
        "pieces: {}, pending: {pending}\n",
        state.pieces.len()
    ));
    let mut by_place: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in state.pieces.values() {
        let key = match &p.location {
            Location::Hex(h) => h.to_string(),
            Location::Box(b) => format!("box {b:?}"),
            Location::Transit { from, to, done } => format!("{from} to {to}, {done} stages along"),
            Location::Pending(_) => format!("pending ({})", p.side),
            Location::Port(port) => format!("in port at {port:?}"),
            Location::Eliminated => "eliminated".into(),
        };
        by_place.entry(key).or_default().push(p.id.to_string());
    }
    for (place, ids) in by_place {
        out.push_str(&format!("{place}: {} ({})\n", ids.len(), ids.join(", ")));
    }
    out
}

/// Every module on but those `names` (serde's field names; `-` reads
/// as `_`).
fn modules_without(names: &[String]) -> Result<Modules> {
    modules_less(Modules::ALL, names)
}

/// `base` but for those `names`.
fn modules_less(base: Modules, names: &[String]) -> Result<Modules> {
    let object = |m: Modules| match serde_json::to_value(m) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => unreachable!("Modules is a struct"),
    };
    // A module that is off may be left out of the value.
    let known = object(Modules::ALL);
    let mut map = object(base);
    for name in names {
        let key = name.replace('-', "_");
        if !known.contains_key(&key) && !map.contains_key(&key) {
            let known: Vec<&str> = known.keys().map(String::as_str).collect();
            bail!("no module {name:?}; modules: {}", known.join(", "));
        }
        map.insert(key, serde_json::Value::Bool(false));
    }
    Ok(serde_json::from_value(serde_json::Value::Object(map))?)
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::New {
            scenario,
            seed,
            without,
            logistics,
            air,
            output,
        } => {
            let data = Data::load(&scenario)?;
            let mut modules = if logistics {
                modules_less(Modules::LOGISTICS, &without)?
            } else {
                modules_without(&without)?
            };
            modules.air_game = air;
            let state = GameState::with_modules(&data, seed, modules)?;
            write_state(&output, &state)?;
            println!("{}", show(&state));
        }
        Cmd::Apply { state, orders } => {
            let (data, mut game) = load_state(&state)?;
            let list: Vec<LoggedOrder> =
                serde_json::from_str(&read(&orders)?).context("parsing the orders")?;
            for (i, o) in list.iter().enumerate() {
                match game.apply(&data, o.player, o.order.clone()) {
                    Ok(events) => {
                        for e in events {
                            println!("{}", serde_json::to_string(&e)?);
                        }
                    }
                    Err(e) => bail!("order {} ({:?}): {e}", i + 1, o.order),
                }
            }
            write_state(&state, &game)?;
        }
        Cmd::Log { state, output } => {
            let (_, game) = load_state(&state)?;
            let json = serde_json::to_string_pretty(&game.to_log())? + "\n";
            std::fs::write(&output, json)
                .with_context(|| format!("writing {}", output.display()))?;
        }
        Cmd::Replay { log, output } => {
            let log: Log = serde_json::from_str(&read(&log)?).context("parsing the log")?;
            let data = Data::load(&log.scenario)?;
            let state = replay(&data, &log)?;
            write_state(&output, &state)?;
            println!("{}", show(&state));
        }
        Cmd::Show { state } => {
            let (_, game) = load_state(&state)?;
            print!("{}", show(&game));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_turns_off_only_the_named_modules() {
        let names = ["breakdown".to_string(), "tanks-with-units".to_string()];
        let m = modules_without(&names).unwrap();
        assert!(!m.breakdown && !m.tanks_with_units);
        let mut back = m;
        back.breakdown = true;
        back.tanks_with_units = true;
        assert_eq!(back, Modules::ALL);
        assert_eq!(modules_without(&[]).unwrap(), Modules::ALL);
    }

    #[test]
    fn an_unknown_module_is_refused_with_the_list() {
        let err = modules_without(&["nope".to_string()])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("nope") && err.contains("abstract_supply"),
            "{err}"
        );
    }
}
