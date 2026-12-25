//! Trucks (53): convoys in the truck convoy phase (53.2x), loading and
//! unloading (53.24, 53.25), and first-line trucks detached and attached
//! (53.11, 53.23).

use super::{Lot, SUPPLIES, Source, Stock, Supply, TruckPoints};
use crate::clock::Phase;
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::piece::{Location, Piece, PieceId, PieceKind};
use crate::setup::supply_piece;
use crate::state::GameState;
use cna_data::characteristics::Rating;
use cna_data::cp::Cp;
use cna_data::scenario::Side;

/// CP to load or unload a convoy outside phase C (53.24, `cp-costs`).
const LOAD_CP: u32 = 2;
/// A unit this badly disorganised keeps its trucks (53.23).
const NO_DETACH_COHESION: i32 = -5;

/// More of one supply than any game holds.
const MOST_AT_ONCE: u32 = 1_000_000;

impl GameState {
    /// The CPA of a convoy: its slowest class's (53.22).
    pub(crate) fn convoy_cpa(&self, data: &Data, id: &PieceId) -> Option<u32> {
        let t = self.truck_points(id);
        let rows = data.logistics.trucks;
        [
            (t.light, rows.light.cpa),
            (t.medium, rows.medium.cpa),
            (t.heavy, rows.heavy.cpa),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(_, cpa)| *cpa)
        .min()
    }

    /// Writes a convoy's CPA on its counter, as its trucks now make it.
    pub(crate) fn mark_convoy_cpa(&mut self, data: &Data, id: &PieceId) {
        if self.pieces[id].kind != PieceKind::Convoy {
            return;
        }
        let cpa = self.convoy_cpa(data, id).map(|v| Rating {
            value: Some(v as i32),
            mark: None,
            raw: v.to_string(),
        });
        self.pieces.get_mut(id).expect("listed").cpa = cpa;
    }

    /// Whether phase H waits on the phasing player for a convoy (53.21).
    pub(crate) fn convoys_to_move(&self) -> bool {
        self.modules.logistics_game
            && self.phasing().is_some_and(|side| {
                self.pieces.values().any(|p| {
                    p.side == side
                        && p.kind == PieceKind::Convoy
                        && matches!(
                            p.location,
                            Location::Hex(_) | Location::Box(_) | Location::Transit { .. }
                        )
                })
            })
    }

    /// Supplies are organised in phase C, and by convoys in the phasing
    /// player's truck convoy phase (53.24). Whether this is phase H.
    fn organising(&self, player: Side, case: &'static str) -> Result<bool, Illegal> {
        if !self.modules.logistics_game {
            return Err(Illegal::new(case, "the Logistics Game is not being played"));
        }
        match self.clock.phase {
            Phase::Organisation if self.pending.is_none() => Ok(false),
            Phase::TruckConvoy if self.pending.is_none() && self.phasing() == Some(player) => {
                Ok(true)
            }
            _ => Err(Illegal::new(
                case,
                format!(
                    "supplies and trucks are organised in phase C, or by convoys in your truck convoy phase, not at {}",
                    self.clock
                ),
            )),
        }
    }

    /// `side`'s piece `id` in a hex or box.
    pub(crate) fn own_at(
        &self,
        player: Side,
        id: &PieceId,
        case: &'static str,
    ) -> Result<&Piece, Illegal> {
        let p = self
            .pieces
            .get(id)
            .filter(|p| p.side == player)
            .ok_or_else(|| Illegal::new(case, format!("{player} has no piece {id}")))?;
        match p.location {
            Location::Hex(_) | Location::Box(_) => Ok(p),
            _ => Err(Illegal::new(
                case,
                format!("{id} is not on the map or in a box"),
            )),
        }
    }

    /// Charges a convoy the CP of loading or unloading, which it may
    /// never take past its CPA (53.22, 53.24).
    fn charge_loading(
        &mut self,
        data: &Data,
        id: &PieceId,
        events: &mut Vec<Event>,
    ) -> Result<(), Illegal> {
        let p = &self.pieces[id];
        let cpa = Cp::whole(self.convoy_cpa(data, id).unwrap_or(0));
        let cost = Cp::whole(LOAD_CP);
        if p.cp_spent + cost > cpa {
            return Err(Illegal::new(
                "53.22",
                format!("{id} has no {LOAD_CP} CP left to load or unload"),
            ));
        }
        self.charge(id, cost, false, events);
        Ok(())
    }

    /// `Order::TransferSupply`: supplies from a dump, a load or the base
    /// into a dump, a unit or a convoy in the same hex.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn transfer_supply(
        &mut self,
        data: &Data,
        player: Side,
        from: &Source,
        to: &PieceId,
        supply: Supply,
        points: u32,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "53.24";
        let in_h = self.organising(player, case)?;
        if points == 0 {
            return Err(Illegal::new(case, "nothing to move"));
        }
        // The base has no limit of its own; the sums kept of it do.
        if points > MOST_AT_ONCE {
            return Err(Illegal::new(
                case,
                format!("at most {MOST_AT_ONCE} points move at once"),
            ));
        }
        let at = self.own_at(player, to, case)?.location.clone();
        let origin = match from {
            Source::Base
                if self.is_base(data, player, &at)
                    || supply == Supply::Water && self.unlimited_water(data, player, &at) =>
            {
                None
            }
            Source::Dump(id) if self.logistics.dumps.contains_key(id) => Some(id.clone()),
            Source::Trucks(id) if self.logistics.lots.contains_key(id) => Some(id.clone()),
            Source::Base => {
                return Err(Illegal::new(
                    "57.0",
                    "only Cairo and Alexandria supply the Commonwealth without limit",
                ));
            }
            _ => {
                return Err(Illegal::new(case, "there is nothing there to draw on"));
            }
        };
        if let Some(id) = &origin {
            if id == to {
                return Err(Illegal::new(
                    case,
                    "supplies move from one holder to another",
                ));
            }
            if self.own_at(player, id, case)?.location != at {
                return Err(Illegal::new(case, format!("{id} is not in {to}'s hex")));
            }
            if self.has(to, from, supply) < points
                || matches!(from, Source::Dump(d) if self.available(d, supply) < points)
            {
                return Err(Illegal::new(case, format!("{id} has not that much")));
            }
        }
        let is_convoy = |s: &Self, id: &PieceId| s.pieces[id].kind == PieceKind::Convoy;
        if in_h && !is_convoy(self, to) && !origin.as_ref().is_some_and(|o| is_convoy(self, o)) {
            return Err(Illegal::new(
                case,
                "in the truck convoy phase supplies move to or from a convoy",
            ));
        }
        // Where it goes: a dump's stock, or a unit's own tanks and
        // pouches and then its trucks.
        let mut own = 0;
        let mut cargo = 0;
        let mut stock = 0;
        match self.pieces[to].kind {
            PieceKind::Dump => {
                let held = self.logistics.dumps.get(to).map_or(0, |s| s.get(supply));
                let room = self
                    .dump_capacity(data, &at, supply)
                    .map_or(u32::MAX, |c| c.saturating_sub(held));
                if points > room {
                    return Err(Illegal::new(
                        "54.13",
                        format!("the dump has room for {room} more"),
                    ));
                }
                stock = points;
            }
            PieceKind::Combat | PieceKind::Hq | PieceKind::Convoy => {
                let (fuel, ammo) = self.capacity_of(data, to);
                let held = self.logistics.held.get(to).copied().unwrap_or_default();
                own = match supply {
                    // A convoy's load stays a load; its tanks fill too.
                    Supply::Fuel => points.min(fuel.saturating_sub(held.fuel)),
                    Supply::Ammo => points.min(ammo.saturating_sub(held.ammo)),
                    Supply::Stores | Supply::Water => 0,
                };
                cargo = points - own;
                if cargo > 0 {
                    let Some(lot) = self.logistics.lots.get(to) else {
                        return Err(Illegal::new(
                            "54.2",
                            format!("{to} has no trucks and room for only {own}"),
                        ));
                    };
                    let mut load = lot.cargo;
                    *load.get_mut(supply) += cargo;
                    if !self.cargo_fits(data, to, load) {
                        return Err(Illegal::new(
                            "54.2",
                            format!("{to}'s trucks cannot carry that much more"),
                        ));
                    }
                }
            }
            _ => return Err(Illegal::new(case, format!("{to} holds no supplies"))),
        }
        let mut events = Vec::new();
        let convoys: Vec<PieceId> = origin
            .iter()
            .chain([to])
            .filter(|id| is_convoy(self, id))
            .cloned()
            .collect();
        if in_h {
            // Checked before anything moves.
            for id in &convoys {
                let cpa = Cp::whole(self.convoy_cpa(data, id).unwrap_or(0));
                if self.pieces[id].cp_spent + Cp::whole(LOAD_CP) > cpa {
                    return Err(Illegal::new(
                        "53.22",
                        format!("{id} has no {LOAD_CP} CP left to load or unload"),
                    ));
                }
            }
            for id in &convoys {
                self.charge_loading(data, id, &mut events)?;
            }
        }
        self.take(to, from, supply, points);
        if own > 0 {
            let h = self.logistics.held.entry(to.clone()).or_default();
            match supply {
                Supply::Fuel => h.fuel += own,
                Supply::Ammo => h.ammo += own,
                Supply::Stores | Supply::Water => {}
            }
        }
        if cargo > 0 {
            let lot = self.logistics.lots.get_mut(to).expect("checked");
            *lot.cargo.get_mut(supply) += cargo;
        }
        if stock > 0 {
            let dump = self.logistics.dumps.entry(to.clone()).or_default();
            *dump.get_mut(supply) = dump.get(supply).saturating_add(stock);
        }
        if in_h {
            self.no_leapfrog(origin.as_ref(), to);
        }
        events.push(Event::SupplyTransferred {
            from: from.clone(),
            to: to.clone(),
            supply,
            points,
        });
        Ok(events)
    }

    /// 53.25: what a convoy carried has used the CP it used, and takes
    /// them with it to whatever carries it next.
    fn no_leapfrog(&mut self, from: Option<&PieceId>, to: &PieceId) {
        let Some(from) = from else { return };
        let carried = match self.pieces[from].kind {
            PieceKind::Convoy => self.pieces[from].cp_spent,
            PieceKind::Dump => self.freight_cp(from),
            // A unit's trucks: its own moving, and what reached them.
            _ => self.pieces[from].cp_spent + self.freight_cp(from),
        };
        match self.pieces[to].kind {
            PieceKind::Convoy => {
                let p = self.pieces.get_mut(to).expect("listed");
                p.cp_spent = p.cp_spent.max(carried);
            }
            kind => {
                // A unit keeps what its own moving does not account for.
                let over = if kind == PieceKind::Dump {
                    carried
                } else {
                    carried.saturating_sub(self.pieces[to].cp_spent)
                };
                if over > Cp::ZERO {
                    let f = self.logistics.freight.entry(to.clone()).or_default();
                    *f = (*f).max(over);
                }
            }
        }
    }

    fn freight_cp(&self, id: &PieceId) -> Cp {
        self.logistics.freight.get(id).copied().unwrap_or(Cp::ZERO)
    }

    /// The next free number for a piece of `side`'s supply.
    pub(crate) fn next_supply_id(&self, side: Side) -> PieceId {
        (1..)
            .map(|n| PieceId::supply(side, n))
            .find(|id| !self.pieces.contains_key(id))
            .expect("an unused number")
    }

    /// `Order::DetachTrucks` (53.11, 53.23): truck points leave a unit,
    /// or a convoy, as a convoy of their own, with at least `cargo` and
    /// whatever the trucks left behind cannot carry.
    pub(crate) fn detach_trucks(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        trucks: TruckPoints,
        cargo: Stock,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "53.11";
        if self.organising(player, case)? {
            return Err(Illegal::new(case, "trucks are detached in phase C"));
        }
        let p = self.own_at(player, piece, case)?;
        let (location, is_convoy) = (p.location.clone(), p.kind == PieceKind::Convoy);
        if !is_convoy && p.cohesion.level <= NO_DETACH_COHESION {
            return Err(Illegal::new(
                "53.23",
                format!("{piece} is too disorganised to detach its trucks"),
            ));
        }
        let lot = self.logistics.lots.get(piece).cloned().unwrap_or_default();
        let have = lot.trucks;
        if trucks.total() == 0
            || trucks.light > have.light
            || trucks.medium > have.medium
            || trucks.heavy > have.heavy
        {
            return Err(Illegal::new(case, format!("{piece} has not those trucks")));
        }
        let left = TruckPoints {
            light: have.light - trucks.light,
            medium: have.medium - trucks.medium,
            heavy: have.heavy - trucks.heavy,
        };
        if is_convoy && left.total() == 0 {
            return Err(Illegal::new(
                case,
                "a convoy splits: leave it a truck point",
            ));
        }
        if SUPPLIES.iter().any(|s| cargo.get(*s) > lot.cargo.get(*s)) {
            return Err(Illegal::new(case, format!("{piece} does not carry that")));
        }
        let mut rest = lot.cargo;
        for s in SUPPLIES {
            *rest.get_mut(s) -= cargo.get(s);
        }
        let new = self.next_supply_id(player);
        let tanks_before = self.capacity_of(data, piece).0;
        // Try the split, and undo it if either part is overloaded.
        let mut trial = self.clone();
        trial.pieces.insert(
            new.clone(),
            supply_piece(player, PieceKind::Convoy, new.clone(), location, None),
        );
        trial
            .logistics
            .lots
            .insert(new.clone(), Lot { trucks, cargo });
        trial
            .logistics
            .lots
            .entry(piece.clone())
            .or_default()
            .trucks = left;
        // Too few left to carry the unit: it gets out (8.92).
        if !trial.cargo_fits(data, piece, Stock::default()) {
            trial.logistics.riding.remove(piece);
            trial.logistics.dry_riders.remove(piece);
            trial.logistics.boarded.remove(piece);
        }
        // What the trucks left behind cannot carry goes with the others:
        // first each kind in the share of its capacity that leaves, then
        // the odd points wherever they fit.
        let mut cargo = cargo;
        if !trial.cargo_fits(data, piece, rest) {
            for s in SUPPLIES {
                let going = u64::from(trial.cargo_capacity(data, &new, s));
                let whole = going + u64::from(trial.cargo_capacity(data, piece, s));
                let share = (u64::from(lot.cargo.get(s)) * going)
                    .checked_div(whole)
                    .map_or(0, |v| v as u32);
                let more = share.saturating_sub(cargo.get(s)).min(rest.get(s));
                *rest.get_mut(s) -= more;
                *cargo.get_mut(s) += more;
            }
            for s in SUPPLIES {
                while rest.get(s) > 0 && !trial.cargo_fits(data, piece, rest) {
                    let mut with = cargo;
                    *with.get_mut(s) += 1;
                    if !trial.cargo_fits(data, &new, with) {
                        break;
                    }
                    cargo = with;
                    *rest.get_mut(s) -= 1;
                }
            }
        }
        trial.logistics.lots.get_mut(&new).expect("new").cargo = cargo;
        trial.logistics.lots.get_mut(piece).expect("set").cargo = rest;
        if !trial.cargo_fits(data, &new, cargo) || !trial.cargo_fits(data, piece, rest) {
            return Err(Illegal::new(
                "54.2",
                "one part would carry more than its trucks can",
            ));
        }
        if left.total() == 0 {
            trial.logistics.lots.remove(piece);
        }
        // The fuel in the tanks goes with the trucks, in proportion.
        let detached = trial.capacity_of(data, &new).0;
        let held = trial.logistics.held.entry(piece.clone()).or_default();
        let share = (u64::from(held.fuel) * u64::from(detached))
            .checked_div(u64::from(tanks_before))
            .map_or(0, |v| v as u32);
        held.fuel -= share;
        let keep = held.fuel;
        let cap = trial.capacity_of(data, piece).0;
        let spill = keep.saturating_sub(cap).min(detached.saturating_sub(share));
        trial.logistics.held.get_mut(piece).expect("set").fuel -= spill;
        trial.logistics.held.insert(
            new.clone(),
            super::Holding {
                fuel: share + spill,
                ammo: 0,
            },
        );
        // The trucks have the CP their unit has used (53.25).
        let spent = trial.pieces[piece].cp_spent;
        trial.pieces.get_mut(&new).expect("new").cp_spent = spent;
        *self = trial;
        self.mark_convoy_cpa(data, &new);
        self.mark_convoy_cpa(data, piece);
        Ok(vec![Event::TrucksMoved {
            from: piece.clone(),
            to: new,
            trucks,
            cargo,
        }])
    }

    /// `Order::AttachTrucks`: a whole convoy joins a unit in its hex as
    /// first-line trucks, or another convoy.
    pub(crate) fn attach_trucks(
        &mut self,
        data: &Data,
        player: Side,
        convoy: &PieceId,
        to: &PieceId,
    ) -> Result<Vec<Event>, Illegal> {
        let case = "53.11";
        if self.organising(player, case)? {
            return Err(Illegal::new(case, "trucks are attached in phase C"));
        }
        let c = self.own_at(player, convoy, case)?;
        let (location, spent) = (c.location.clone(), c.cp_spent);
        if c.kind != PieceKind::Convoy || convoy == to {
            return Err(Illegal::new(
                case,
                format!("{convoy} is not a convoy to attach"),
            ));
        }
        let t = self.own_at(player, to, case)?;
        if t.location != location
            || !matches!(
                t.kind,
                PieceKind::Combat | PieceKind::Hq | PieceKind::Convoy
            )
        {
            return Err(Illegal::new(
                case,
                format!("{to} is not a unit or convoy in {convoy}'s hex"),
            ));
        }
        let lot = self.logistics.lots.remove(convoy).unwrap_or_default();
        let fuel = self.logistics.held.remove(convoy).map_or(0, |h| h.fuel);
        let target = self.logistics.lots.entry(to.clone()).or_default();
        target.trucks.add(lot.trucks);
        target.cargo.add(lot.cargo);
        self.logistics.held.entry(to.clone()).or_default().fuel += fuel;
        let p = self.pieces.get_mut(to).expect("listed");
        if p.kind == PieceKind::Convoy {
            p.cp_spent = p.cp_spent.max(spent);
        }
        self.pieces.get_mut(convoy).expect("listed").location = Location::Eliminated;
        self.mark_convoy_cpa(data, to);
        Ok(vec![Event::TrucksMoved {
            from: convoy.clone(),
            to: to.clone(),
            trucks: lot.trucks,
            cargo: lot.cargo,
        }])
    }
}
