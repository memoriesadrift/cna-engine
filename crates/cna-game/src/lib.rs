//! The game state for one scenario, headless: pieces, the clock, orders,
//! events and the log, with movement; combat follows in slice 5.

pub mod air;
mod air_lift;
mod ammo;
mod arrival;
mod attachment;
pub mod blind;
mod blockship;
pub mod breakdown;
#[cfg(test)]
mod brevity_tests;
mod built;
mod calendar_run;
mod campaign;
mod captured;
pub mod chariot_raid;
pub mod clock;
pub mod combat;
pub mod construction;
mod convoy;
mod cycle;
pub mod data;
mod destroyed;
mod determinism;
pub mod dummy_tanks;
pub mod event;
mod facility;
pub mod fleet;
mod fuel;
mod fuzz;
mod golden;
mod guards;
pub mod land2;
#[cfg(test)]
mod land_gaps_tests;
mod limits;
pub mod log;
pub mod logistics;
pub mod movement;
mod occupancy;
mod off_map;
mod offers;
pub mod order;
mod organisation;
#[cfg(test)]
mod panel_fixtures;
pub mod patrol;
mod phases;
pub mod piece;
mod place;
pub mod placed_works;
mod prisoner_rules;
mod prisoners;
pub mod production;
mod raider_forming;
mod raiders;
pub mod raids;
mod rail;
pub mod reach;
mod reaction;
mod reassign;
pub mod release;
mod repair;
mod replacements;
mod reserve;
#[cfg(test)]
mod review3_tests;
pub mod rng;
mod rommel;
#[cfg(test)]
mod scenarios;
pub mod setup;
mod small_rules;
mod soak;
mod spot_try;
mod squadrons;
pub mod state;
mod supply;
pub mod surrender;
mod training;
mod trucking;
#[cfg(test)]
mod trucking_tests;
pub mod unattached;
pub mod victory;
pub mod view;
pub mod voluntary;
pub mod withdraw;
pub mod works;
pub mod zoc;
