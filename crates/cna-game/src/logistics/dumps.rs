//! Supply dumps (54.1x): their capacity (54.13), building one (R-018) and
//! blowing one up (54.14, 54.17).

use super::{SUPPLIES, Source, Stock, Supply};
use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, PieceId, PieceKind};
use crate::setup::supply_piece;
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::map::{Settlement, Terrain};
use cna_data::scenario::Side;

/// A real dump's cost (R-018).
const BUILD_CP: u32 = 3;
const BUILD_STORES: u32 = 10;
/// A dummy dump's (R-018).
const DUMMY_CP: u32 = 2;
/// Stacking points past which a blower is a full division (54.17).
const DIVISION_SP: u32 = 5;
/// The distance that stands for 20 CP by medium truck (54.17).
const FAR_HEXES: u32 = 20;

impl GameState {
    /// The most of `supply` a dump at `at` holds; `None` is unlimited
    /// (54.13).
    pub fn dump_capacity(&self, data: &Data, at: &Location, supply: Supply) -> Option<u32> {
        let rows = &data.logistics.dumps;
        let row = match at {
            Location::Hex(h) => {
                let hex = data.map.hex(h);
                if hex.is_some_and(|x| {
                    x.terrain == Terrain::MajorCity || x.settlement == Some(Settlement::MajorCity)
                }) {
                    rows.unlimited
                } else if hex.is_some_and(|x| x.settlement == Some(Settlement::Village)) {
                    rows.village
                } else {
                    rows.other
                }
            }
            // The Tripoli and Tunis boxes store without limit (R-073).
            _ => rows.unlimited,
        };
        match supply {
            Supply::Fuel => row.fuel,
            Supply::Ammo => row.ammo,
            Supply::Stores => row.stores,
            Supply::Water => row.water,
        }
    }

    /// `Order::BuildDump` (54.11, R-018): a unit or convoy lays out a
    /// dump, or a dummy, in its hex in phase C.
    pub(crate) fn build_dump(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        dummy: bool,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "54.11";
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        if self.clock.phase != Phase::Organisation || self.pending.is_some() {
            return Err(Illegal::new(case, "a dump is built in phase C"));
        }
        let p = self.own_at(player, piece, case)?;
        let at = p.location.clone();
        if !matches!(
            p.kind,
            PieceKind::Combat | PieceKind::Hq | PieceKind::Convoy
        ) {
            return Err(Illegal::new(case, format!("{piece} cannot build a dump")));
        }
        let Location::Hex(hex) = &at else {
            return Err(Illegal::new(case, "a dump is built in a hex"));
        };
        let hex = hex.clone();
        if self.pieces.values().any(|q| {
            q.side == player
                && q.location == at
                && matches!(q.kind, PieceKind::Dump | PieceKind::DummyDump)
        }) {
            return Err(Illegal::new(case, format!("{hex} has a dump already")));
        }
        let cost = Cp::whole(if dummy { DUMMY_CP } else { BUILD_CP });
        let cpa = if p.kind == PieceKind::Convoy {
            self.convoy_cpa(data, piece)
        } else {
            self.cpa(p)
        };
        if p.cp_spent + cost > Cp::whole(cpa.unwrap_or(0)) {
            return Err(Illegal::new(case, format!("{piece} has not the CP")));
        }
        let mut draws: Vec<(Source, u32)> = Vec::new();
        if !dummy {
            let mut left = BUILD_STORES;
            for s in self.sources(data, piece, Supply::Stores) {
                let n = self.has(piece, &s, Supply::Stores).min(left);
                if n > 0 {
                    draws.push((s, n));
                    left -= n;
                }
            }
            if left > 0 {
                return Err(Illegal::new(
                    "24.9",
                    format!("a dump costs {BUILD_STORES} stores, {left} short in {hex}"),
                ));
            }
        }
        let mut events = Vec::new();
        self.charge(piece, cost, false, &mut events);
        for (from, n) in draws {
            self.take(piece, &from, Supply::Stores, n);
            self.ledger_mut(player).spent.stores += n;
            events.push(Event::SupplyDrawn {
                piece: piece.clone(),
                from,
                supply: Supply::Stores,
                points: n,
            });
        }
        let id = (1..)
            .map(|n| {
                if dummy {
                    PieceId::dummy_supply(player, n)
                } else {
                    PieceId::supply(player, n)
                }
            })
            .find(|id| !self.pieces.contains_key(id))
            .expect("an unused number");
        let kind = if dummy {
            PieceKind::DummyDump
        } else {
            PieceKind::Dump
        };
        self.pieces
            .insert(id.clone(), supply_piece(player, kind, id.clone(), at, None));
        if !dummy {
            self.logistics.dumps.insert(id.clone(), Stock::default());
        }
        events.push(Event::DumpBuilt { piece: id, hex });
        Ok(events)
    }

    /// `Order::BlowDump` (54.14, 54.17): a non-gun unit tries to destroy
    /// what its side's dump holds, `extra` thirds of its CPA spent to
    /// raise the die.
    pub(crate) fn blow_dump(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        dump: &PieceId,
        extra: u8,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "54.14";
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        let segment = self.clock.phase == Phase::MovementCombat
            && self.clock.segment == Some(Segment::Movement)
            && self.phasing() == Some(player);
        if !(segment || self.clock.phase == Phase::Organisation) || self.pending.is_some() {
            return Err(Illegal::new(
                case,
                "a dump is blown in phase C or your movement segment",
            ));
        }
        self.blow(data, player, piece, dump, extra)
    }

    /// `Order::RetreatAndBlow`: a unit retreating before assault tries to
    /// blow the dump in its hex as it goes, at a third of its CPA and no
    /// more, and leaves whatever the result (54.14).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn retreat_and_blow(
        &mut self,
        data: &Data,
        player: Side,
        pieces: &[PieceId],
        path: &[cna_data::map::HexId],
        blower: &PieceId,
        dump: &PieceId,
        fuel_from: Option<&PieceId>,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "54.14";
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        if !pieces.contains(blower) {
            return Err(Illegal::new(case, format!("{blower} is not retreating")));
        }
        // Both or neither.
        let mut trial = self.clone();
        let mut events = trial.blow(data, player, blower, dump, 0)?;
        let left = trial.pieces[dump].location.clone();
        events.extend(trial.retreat_before_assault(data, player, pieces, path, fuel_from)?);
        if trial.pieces[blower].location == left {
            return Err(Illegal::new(case, format!("{blower} must leave the hex")));
        }
        *self = trial;
        Ok(events)
    }

    /// The attempt itself, once the sequence allows it.
    fn blow(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        dump: &PieceId,
        extra: u8,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "54.14";
        if extra > 2 {
            return Err(Illegal::new(case, "at most two extra thirds of the CPA"));
        }
        let p = self.own_at(player, piece, case)?;
        if p.kind != PieceKind::Combat || p.toe == 0 || self.is_gun_unit(data, p) {
            return Err(Illegal::new(
                case,
                format!("{piece} may not: only a combat unit without guns"),
            ));
        }
        let at = p.location.clone();
        let d = self.own_at(player, dump, case)?;
        if d.kind != PieceKind::Dump || d.location != at {
            return Err(Illegal::new(case, format!("{dump} is no dump in that hex")));
        }
        let turn = (self.clock.game_turn, self.clock.stage, self.clock.half);
        if self.logistics.blown.get(dump) == Some(&turn) {
            return Err(Illegal::new(case, "one attempt on a dump each Player-Turn"));
        }
        let Some(basic) = self.base_cpa(p) else {
            return Err(Illegal::new(case, format!("{piece} has no CPA")));
        };
        // Never more than the basic CPA, thirds rounded up or not (54.14).
        let cost = Cp::whole((basic.div_ceil(3) * (1 + u32::from(extra))).min(basic));
        if p.cp_spent + cost > Cp::whole(self.cpa(p).unwrap_or(0)) {
            return Err(Illegal::new(case, format!("{piece} has not the CP")));
        }
        let sp = cna_rules::stacking::points(&data.stacking, p.equivalent);
        let held = self.logistics.dumps.get(dump).copied().unwrap_or_default();
        let total: u32 = SUPPLIES.iter().map(|s| held.get(*s)).sum();
        let mut die_mod = i32::from(extra);
        die_mod += match sp {
            0 | 1 => -1,
            n if n >= DIVISION_SP => 1,
            _ => 0,
        };
        let city = self.dump_capacity(data, &at, Supply::Fuel).is_none();
        die_mod += if city {
            -2
        } else if total <= 500 {
            1
        } else if total >= 4000 {
            -1
        } else {
            0
        };
        let near = at_hex(&at).is_some_and(|here| {
            self.pieces.values().any(|q| {
                q.side != player
                    && q.kind == PieceKind::Combat
                    && q.hex()
                        .is_some_and(|h| data.map.distance(here, h, FAR_HEXES).is_some())
            })
        });
        die_mod += if self.logistics.taken.contains(dump) {
            1
        } else if !near {
            -1
        } else {
            0
        };
        let mut events = Vec::new();
        self.charge(piece, cost, false, &mut events);
        self.logistics.blown.insert(dump.clone(), turn);
        let die = self.rng.d6();
        events.push(Event::DieRolled {
            // The hex, not the counter: ids are aliased to the enemy.
            purpose: match at_hex(&at) {
                Some(hex) => format!("demolition in {hex}"),
                None => "demolition".into(),
            },
            value: die,
        });
        let percent = data.logistics.demolition.percent(i32::from(die) + die_mod);
        // Parts of a point destroyed are dropped.
        let mut lost = Stock::default();
        for s in SUPPLIES {
            *lost.get_mut(s) = (u64::from(held.get(s)) * u64::from(percent) / 100) as u32;
        }
        let stock = self.logistics.dumps.entry(dump.clone()).or_default();
        for s in SUPPLIES {
            *stock.get_mut(s) -= lost.get(s);
        }
        self.ledger_mut(player).lost.add(lost);
        events.push(Event::DumpBlown {
            piece: dump.clone(),
            percent,
            lost,
        });
        Ok(events)
    }
}

fn at_hex(at: &Location) -> Option<&cna_data::map::HexId> {
    match at {
        Location::Hex(h) => Some(h),
        _ => None,
    }
}
