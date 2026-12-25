//! The sequence of play as the state walks it: initiative (7.1x), the
//! initiative declaration and weather (phases A and B), and the phases
//! this mission passes through. `advance` runs the clock from wherever it
//! stands to the next moment that waits for an order.

use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::PieceId;

use crate::state::{GameState, Weather};
use cna_data::cp::Cp;
use cna_data::scenario::{PlayedPhase, Sequence, Side};
use cna_data::time::GameTime;
use cna_data::weather::WeatherKind;

/// The name a scenario's `sequence` gives a phase.
fn played(phase: Phase) -> PlayedPhase {
    match phase {
        Phase::InitiativeDeclaration => PlayedPhase::InitiativeDeclaration,
        Phase::Weather => PlayedPhase::Weather,
        Phase::Organisation => PlayedPhase::Organisation,
        Phase::Arrival => PlayedPhase::Arrival,
        Phase::CwFleet => PlayedPhase::CwFleet,
        Phase::ReserveDesignation => PlayedPhase::ReserveDesignation,
        Phase::MovementCombat => PlayedPhase::MovementCombat,
        Phase::TruckConvoy => PlayedPhase::TruckConvoy,
        Phase::Rail => PlayedPhase::Rail,
        Phase::Repair => PlayedPhase::Repair,
        Phase::Patrol => PlayedPhase::Patrol,
    }
}

impl GameState {
    /// The first moment of play after set-up.
    pub(crate) fn start_play(&mut self, data: &Data) -> Vec<Event> {
        let mut events = Vec::new();
        self.place_tanks_with_units(data);
        self.hold_for_release(data);
        self.allow_set_up_overfills(data);
        self.advance(data, &mut events);
        self.open_pre_play_convoys(data, &mut events);
        self.air_open_due(data, &mut events);
        events
    }

    /// Phase A: the holder names Player A (7.1x).
    pub(crate) fn declare_initiative(
        &mut self,
        data: &Data,
        player_a: Side,
    ) -> Result<Vec<Event>, Illegal> {
        if self.clock.phase != Phase::InitiativeDeclaration {
            return Err(Illegal::new(
                "7.1x",
                format!("initiative is declared in phase A, not at {}", self.clock),
            ));
        }
        self.player_a = Some(player_a);
        let mut events = vec![Event::InitiativeDeclared { player_a }];
        self.clock = self.clock.next();
        self.advance(data, &mut events);
        Ok(events)
    }

    /// Nothing more this phase (C, E, F, G, H, J or K).
    pub(crate) fn pass(&mut self, data: &Data) -> Result<Vec<Event>, Illegal> {
        match self.clock.phase {
            Phase::ReserveDesignation
            | Phase::MovementCombat
            | Phase::TruckConvoy
            | Phase::Rail
            | Phase::Repair
            | Phase::Patrol => {}
            // 32.36: the Commonwealth ships no supply unit.
            Phase::Arrival if self.modules.land_rules_2 && self.pending.is_none() => {}
            Phase::CwFleet => {
                let mut events = Vec::new();
                self.close_fleet_phase(data, &mut events);
                self.clock = self.clock.next();
                self.advance(data, &mut events);
                return Ok(events);
            }
            Phase::Organisation => {
                // Player A hands phase C to Player B; B's pass ends it.
                if !self.organised {
                    self.organised = true;
                    return Ok(Vec::new());
                }
                self.organised = false;
                let mut events = Vec::new();
                self.clock = self.clock.next();
                self.advance(data, &mut events);
                return Ok(events);
            }
            Phase::InitiativeDeclaration => {
                return Err(Illegal::new(
                    "7.1x",
                    "the initiative holder must declare who is Player A",
                ));
            }
            _ => {
                return Err(Illegal::new(
                    "5.2",
                    format!("nothing to pass at {}", self.clock),
                ));
            }
        }
        if self.clock.segment == Some(crate::clock::Segment::CloseAssault) {
            return self.end_close_assault_step(data);
        }
        let mut events = Vec::new();
        self.before_leaving_g(data, &mut events)?;
        if self.clock.phase == Phase::TruckConvoy {
            self.escape_unguarded(data, &mut events);
        }
        if self.clock.phase == Phase::MovementCombat {
            self.lift_revealed_dummies(&mut events);
        }
        self.cycle = 0;
        self.continuing.clear();
        // Once per raider and hex a stage, across both movement segments
        // (27.91's general notes).
        self.raided.clear();
        self.spot_chances.clear();
        self.spot_tried.clear();
        self.clock = self.clock.end_phase();
        self.advance(data, &mut events);
        Ok(events)
    }

    /// Runs the clock on until a phase that waits for a player (A, F or
    /// G) or the end of the scenario.
    pub(crate) fn advance(&mut self, data: &Data, events: &mut Vec<Event>) {
        loop {
            let clock = self.clock;
            if clock.phase == Phase::InitiativeDeclaration {
                self.withdraw_after_stage(data, events);
                if self.end_by_automatic_win(data, events) {
                    return;
                }
            }
            if GameTime::new(clock.game_turn, clock.stage) > data.scenario.end {
                let report = crate::victory::evaluate(data, self);
                self.over = Some(report.clone());
                events.push(Event::GameOver { report });
                return;
            }
            if let Some(seq) = &data.scenario.sequence
                && !seq.phases.contains(&played(clock.phase))
            {
                self.pass_over(data, seq, events);
                if self.pending.is_some() {
                    return;
                }
                self.clock = clock.end_phase();
                continue;
            }
            if clock.phase == Phase::Organisation {
                self.settle_substitutes(data, events);
            }
            match clock.phase {
                Phase::InitiativeDeclaration => {
                    self.count_construction(data, events);
                    self.count_works(data, events);
                    self.clear_blockship(data, events);
                    self.train(data, events);
                    self.train_replacements(events);
                    self.return_escapees(data, events);
                    self.retrain_commandos(data, events);
                    self.water_new_stage(data, events);
                    self.start_stage();
                    self.feed_prisoners(data, events);
                    if clock.stage == 1 {
                        self.stores_stage(data, events);
                        self.roll_rommel_recall(data, events);
                        self.naval_convoy_stage(data, events);
                    }
                    self.air_upkeep(data, events);
                    self.mark_rommel_escort(data);
                    self.determine_initiative(data, events);
                    events.push(Event::PhaseStarted { clock });
                    if clock.stage == 1 {
                        // 48.0: after the convoy plan, if one is asked.
                        if self.air_joint() {
                            self.air_mut().strategic_due = true;
                        } else {
                            self.open_strategic(data, events);
                        }
                    }
                    return;
                }
                Phase::Weather => self.roll_weather(data, events),
                Phase::ReserveDesignation => {
                    // 33.0: the Land Support Air Phase comes first.
                    if self.open_air_phase() {
                        return;
                    }
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                Phase::MovementCombat => {
                    events.push(Event::PhaseStarted { clock });
                    self.open_movement_segment(data, events);
                    return;
                }
                Phase::Arrival => {
                    self.air_reinforce(data, events);
                    let before = events.len();
                    self.production_arrive(data, events);
                    let produced = events.len() > before;
                    if !self.arrive(data, events) && !produced {
                        events.push(Event::PhaseSkipped { clock });
                    }
                    if self.await_arrivals(data, events) {
                        return;
                    }
                    if self.supply_sealift_waits(data) {
                        events.push(Event::PhaseStarted { clock });
                        return;
                    }
                }
                // Phase C opens for supply under the module, and for
                // repaired points waiting to be absorbed (20.41).
                Phase::Organisation
                    if self.modules.abstract_supply
                        || self.modules.logistics_game
                        || self.modules.construction
                        || self.modules.production
                        || self.modules.works_in_play
                        || !self.repaired.is_empty() =>
                {
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                Phase::TruckConvoy
                    if {
                        self.marched.clear();
                        self.sail_on(events);
                        if let Some(side) = self.phasing() {
                            self.prisoners_off_map_on(data, side, events);
                            self.walk_escapees(data, side, events);
                        }
                        self.trucks_to_move()
                            || self.convoys_to_move()
                            || self.ships_to_move()
                            || self.prisoners_to_handle()
                            || self.replacements_to_move()
                            || self.squadrons_to_move()
                            || self.sealift_waits(data)
                    } =>
                {
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                Phase::Rail if self.rail_to_move(data) => {
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                Phase::Repair if self.repairs_to_try(data) => {
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                // Phase E waits for the Commonwealth while a ship may sail
                // (30.1x); else its ships' port time runs on.
                Phase::CwFleet if self.fleet_phase_opens(data, events) => {
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                Phase::CwFleet => {
                    self.close_fleet_phase(data, events);
                    events.push(Event::PhaseSkipped { clock });
                }
                Phase::Patrol if self.patrols_to_send(data) => {
                    events.push(Event::PhaseStarted { clock });
                    return;
                }
                Phase::Organisation
                | Phase::TruckConvoy
                | Phase::Rail
                | Phase::Repair
                | Phase::Patrol => events.push(Event::PhaseSkipped { clock }),
            }
            self.clock = self.clock.next();
        }
    }

    /// A phase the scenario's sequence leaves out. In place of phase A
    /// the stage still turns over and Player A is the sequence's; in
    /// place of phase D the scenario's own arrivals still land.
    fn pass_over(&mut self, data: &Data, seq: &Sequence, events: &mut Vec<Event>) {
        match self.clock.phase {
            Phase::InitiativeDeclaration => {
                self.train(data, events);
                self.train_replacements(events);
                self.start_stage();
                self.initiative = Some(data.scenario.initiative.map_or(seq.player_a, |i| i.side));
                self.player_a = Some(seq.player_a);
            }
            Phase::Arrival => {
                self.air_reinforce(data, events);
                self.production_arrive(data, events);
                self.arrive(data, events);
                self.await_arrivals(data, events);
            }
            _ => {}
        }
    }

    /// Stops for a side to place its arriving units, if it has any.
    fn await_arrivals(&mut self, data: &Data, events: &mut Vec<Event>) -> bool {
        self.pending = self.next_arrivals(data);
        let waiting = self.pending.is_some();
        if waiting {
            events.push(Event::PhaseStarted { clock: self.clock });
        }
        waiting
    }

    /// A victory's reorganisation points (6.24), which a unit that rode
    /// the railway this stage does not earn (8.73).
    pub(crate) fn victory_rp(&mut self, id: &PieceId) {
        if self.modules.land_gaps && self.railed.contains(id) {
            return;
        }
        if let Some(p) = self.pieces.get_mut(id) {
            p.cohesion.victory();
        }
    }

    /// The bookkeeping between OpStages: unspent CP are lost (6.16), a
    /// unit that spent none rests (6.24), reserve ends (18.2x), and
    /// engaged markers come off (15.81).
    pub(crate) fn start_stage(&mut self) {
        // A unit that rode the railway earns no rest this stage (8.73).
        let mut railed = std::mem::take(&mut self.railed);
        if !self.modules.land_gaps {
            railed.clear();
        }
        self.logistics.new_stage();
        self.production.moved.clear();
        self.squadrons_new_stage();
        self.field_rolled.clear();
        self.destroyed_rolled.clear();
        for w in self.broken_down.values_mut().flatten() {
            w.this_stage = 0;
            w.towed = 0;
        }
        self.stage_record = Default::default();
        self.air_start_stage();
        self.rail_runs.clear();
        self.rail_supply_way = None;
        self.blockship_fired = false;
        self.stage_fire = Default::default();
        for p in self.pieces.values_mut() {
            if p.cp_spent == Cp::ZERO && !railed.contains(&p.id) {
                p.cohesion.rest();
            }
            p.cp_spent = Cp::ZERO;
            p.cp_enemy_half = Cp::ZERO;
            p.reserve = None;
            p.released = None;
            p.released_assaulted = false;
            p.landed = false;
            p.flown = false;
            p.fuelled = false;
            p.escorted = false;
            p.breakdown_halves = 0;
            p.breakdown_checked = None;
            p.fuelled_over = false;
            p.engaged = false;
        }
    }

    /// Who holds initiative this Game-Turn (7.1x): the scenario's holder
    /// while its grant lasts, else one die plus the rating each, ties
    /// re-rolled. Decided at the first OpStage of a Game-Turn, and again
    /// at the OpStage where a scenario's grant runs out mid-turn.
    fn determine_initiative(&mut self, data: &Data, events: &mut Vec<Event>) {
        let now = GameTime::new(self.clock.game_turn, self.clock.stage);
        let granted = |t: GameTime| {
            data.scenario
                .initiative
                .filter(|i| t <= i.through)
                .map(|i| i.side)
        };
        if let Some(side) = granted(now) {
            if self.initiative != Some(side) || now.opstage == 1 {
                self.initiative = Some(side);
                events.push(Event::InitiativeDetermined {
                    holder: side,
                    rolled: false,
                });
            }
            return;
        }
        let grant_just_ended =
            now.opstage > 1 && granted(GameTime::new(now.game_turn, now.opstage - 1)).is_some();
        if now.opstage != 1 && !grant_just_ended && self.initiative.is_some() {
            return;
        }
        let axis_rating = self.axis_initiative_rating(data);
        let cw_rating = data
            .initiative
            .commonwealth(now.game_turn)
            .expect("initiative-ratings.json covers the scenario's turns");
        let holder = loop {
            let axis = self.rng.d6();
            events.push(Event::DieRolled {
                purpose: "initiative".into(),
                value: axis,
            });
            let cw = self.rng.d6();
            events.push(Event::DieRolled {
                purpose: "initiative".into(),
                value: cw,
            });
            match (axis + axis_rating).cmp(&(cw + cw_rating)) {
                std::cmp::Ordering::Greater => break Side::Axis,
                std::cmp::Ordering::Less => break Side::Cw,
                std::cmp::Ordering::Equal => continue,
            }
        };
        self.initiative = Some(holder);
        events.push(Event::InitiativeDetermined {
            holder,
            rolled: true,
        });
    }

    /// Phase B (29.6): two dice read sequentially on the season's row;
    /// a storm rolls one die more for the sheets it covers (29.7).
    fn roll_weather(&mut self, data: &Data, events: &mut Vec<Event>) {
        let a = self.rng.d6();
        let b = self.rng.d6();
        for v in [a, b] {
            events.push(Event::DieRolled {
                purpose: "weather".into(),
                value: v,
            });
        }
        let kind = data
            .weather
            .roll(self.clock.game_turn, a * 10 + b)
            .expect("weather.json covers every reading of the scenario's turns");
        let sheets = |state: &mut GameState, events: &mut Vec<Event>| {
            let die = state.rng.d6();
            events.push(Event::DieRolled {
                purpose: "storm location".into(),
                value: die,
            });
            data.weather
                .storm_sheets(die)
                .expect("foul-weather-location.json has every die")
                .to_vec()
        };
        self.weather = match kind {
            WeatherKind::Normal => Weather::Normal,
            WeatherKind::Hot => Weather::Hot,
            WeatherKind::Sandstorm => Weather::Sandstorm {
                sheets: sheets(self, events),
            },
            WeatherKind::Rainstorm => Weather::Rainstorm {
                sheets: sheets(self, events),
            },
        };
        self.logistics.water.unrolled = false;
        events.push(Event::WeatherSet {
            weather: self.weather.clone(),
        });
        self.rain_on_wells(data);
        if matches!(self.weather, Weather::Hot) {
            self.hot_weather_evaporation(data, events);
        }
    }
}
