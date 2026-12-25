//! Infantry and 0+ guns carried in their first-line trucks, Logistics
//! Game (6.17, 8.92, 8.95, 54.2). A truck point carries men or guns, or
//! it carries supplies, not both; every TOE point must have room (21.43).
//! Getting in is the player's choice. The trucks' fuel, water and
//! breakdown are those of first-line trucks, ridden or not.

use crate::clock::{Phase, Segment};
use crate::data::Data;
use crate::event::{Event, Illegal};
use crate::logistics::{SUPPLIES, Source, Stock, Supply, TruckPoints};
use crate::organisation::carriable;
use crate::piece::{Location, Piece, PieceId};
use crate::state::GameState;
use cna_data::cp::Cp;
use cna_data::scenario::Side;
use cna_rules::supply::Carrying;

/// CP to get in or out outside phase C (6.3, `cp-costs`).
const LOAD_CP: u32 = 2;
/// CP for men put out of their trucks by their loss (21.45).
const DISMOUNT_CP: u32 = 1;

/// A unit with first-line trucks it might ride in: for the player to see
/// and choose (8.92).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TruckRider {
    pub piece: PieceId,
    pub riding: bool,
    /// Why it walks and cannot get in, or rides with no fuel.
    pub why_not: Option<String>,
}

impl GameState {
    /// `side`'s foot units and 0+ guns with trucks of their own.
    pub fn truck_riders(&self, data: &Data, side: Side) -> Vec<TruckRider> {
        if !self.modules.logistics_game || !self.modules.truck_infantry {
            return Vec::new();
        }
        self.pieces
            .values()
            .filter(|p| p.side == side && p.hex().is_some() && carriable(p).is_some())
            .filter(|p| self.truck_points(&p.id).total() > 0)
            .map(|p| {
                let riding = self.carries_men(&p.id);
                TruckRider {
                    piece: p.id.clone(),
                    riding,
                    why_not: if !riding {
                        self.why_not_carried(data, &p.id)
                    } else {
                        self.logistics
                            .dry_riders
                            .contains(&p.id)
                            .then(|| "no fuel: it has its own CPA".into())
                    },
                }
            })
            .collect()
    }

    /// The medium truck points that would carry `id` (54.2); 0 for a
    /// unit no truck carries.
    pub fn truck_points_to_carry(&self, id: &PieceId) -> u32 {
        self.pieces
            .get(id)
            .filter(|p| self.modules.truck_infantry && carriable(p).is_some())
            .map_or(0, |p| p.toe)
    }

    /// Whether `id`'s trucks are carrying it.
    pub fn carries_men(&self, id: &PieceId) -> bool {
        self.modules.truck_infantry
            && self.modules.logistics_game
            && self.logistics.riding.contains(id)
    }

    /// The CPA of a piece in its trucks (6.17, 54.2): 25 in light trucks
    /// alone, else 20, and 15 for a gun. None on foot, or with no fuel
    /// (49.4).
    pub(crate) fn truck_cpa(&self, piece: &Piece) -> Option<u32> {
        if !self.carries_men(&piece.id) || self.logistics.dry_riders.contains(&piece.id) {
            return None;
        }
        let t = self.truck_points(&piece.id);
        Some(match carriable(piece)? {
            Carrying::Gun => 15,
            _ if t.medium + t.heavy == 0 => 25,
            _ => 20,
        })
    }

    /// The room `piece` takes: what each light, medium and heavy point
    /// gives it, and how much it needs (54.2's TOE columns, in halves for
    /// infantry). None for a unit no truck carries.
    fn seats(&self, data: &Data, piece: &Piece) -> Option<([u32; 3], u32)> {
        Some(match carriable(piece)? {
            Carrying::Gun => {
                let anti_air = piece
                    .nation
                    .zip(piece.id_code.as_deref())
                    .and_then(|(n, code)| data.chars.row(n, code))
                    .is_some_and(|r| r.unit_type.contains("Anti-air"));
                if anti_air {
                    ([1, 2, 4], piece.toe)
                } else {
                    ([0, 1, 1], piece.toe)
                }
            }
            _ => ([1, 2, 4], 2 * piece.toe),
        })
    }

    /// Whether `trucks` can take `piece` aboard and `cargo` besides: some
    /// choice of the points that carry it leaves room enough.
    pub(crate) fn fits_with_men(
        &self,
        data: &Data,
        piece: &Piece,
        trucks: TruckPoints,
        cargo: Stock,
    ) -> bool {
        let Some(([wl, wm, wh], need)) = self.seats(data, piece) else {
            return false;
        };
        let up_to = |w: u32, rest: u32, have: u32| {
            if w == 0 {
                0
            } else {
                rest.div_ceil(w).min(have)
            }
        };
        (0..=up_to(wh, need, trucks.heavy)).any(|heavy| {
            let rest = need.saturating_sub(heavy * wh);
            (0..=up_to(wm, rest, trucks.medium)).any(|medium| {
                let rest = rest.saturating_sub(medium * wm);
                let light = if rest == 0 {
                    0
                } else if wl == 0 {
                    return false;
                } else {
                    rest.div_ceil(wl)
                };
                light <= trucks.light
                    && room_for(
                        data,
                        TruckPoints {
                            light: trucks.light - light,
                            medium: trucks.medium - medium,
                            heavy: trucks.heavy - heavy,
                        },
                        cargo,
                    )
            })
        })
    }

    /// Why `id` cannot get into its trucks as they are now, if it cannot.
    pub fn why_not_carried(&self, data: &Data, id: &PieceId) -> Option<String> {
        let p = self.pieces.get(id)?;
        if carriable(p).is_none() || p.toe == 0 {
            return Some("no foot infantry or 0+ guns to carry".into());
        }
        let trucks = self.truck_points(id);
        if trucks.total() == 0 {
            return Some("no first-line trucks".into());
        }
        if !self.fits_with_men(data, p, trucks, Stock::default()) {
            return Some(format!("too few trucks for all its {} TOE points", p.toe));
        }
        let cargo = self
            .logistics
            .lots
            .get(id)
            .map(|l| l.cargo)
            .unwrap_or_default();
        (!self.fits_with_men(data, p, trucks, cargo))
            .then(|| "its trucks are too full of supplies".into())
    }

    /// Whether `id`, a gun that stacks free on foot, would take its hex
    /// over the ceiling by getting into its trucks there (9.16c).
    pub fn boarding_overfills(&self, data: &Data, id: &PieceId) -> bool {
        let Some(hex) = self.pieces.get(id).and_then(Piece::hex) else {
            return false;
        };
        let mut aboard = self.clone();
        aboard.logistics.riding.insert(id.clone());
        aboard.stacked(data, hex) > self.stacked(data, hex)
            && aboard.over_ceiling_at(data, hex).is_some()
    }

    /// `Order::CarryInfantry`.
    pub(crate) fn carry_infantry(
        &mut self,
        data: &Data,
        player: Side,
        piece: &PieceId,
        riding: bool,
    ) -> Result<Vec<Event>, Illegal> {
        const CASE: &str = "8.92";
        if !self.modules.logistics_game || !self.modules.truck_infantry {
            return Err(Illegal::new(
                CASE,
                "trucks do not carry infantry in this game",
            ));
        }
        let organising = self.clock.phase == Phase::Organisation;
        let moving = self.clock.phase == Phase::MovementCombat
            && self.clock.segment == Some(Segment::Movement)
            && self.phasing() == Some(player);
        if !(organising || moving) || self.pending.is_some() {
            return Err(Illegal::new(
                CASE,
                "units get in and out in phase C or their movement segment",
            ));
        }
        let p = self.own_at(player, piece, CASE)?;
        let spent = p.cp_spent;
        if riding == self.carries_men(piece) {
            return Err(Illegal::new(
                CASE,
                format!(
                    "{piece} is {}",
                    if riding { "aboard already" } else { "on foot" }
                ),
            ));
        }
        if riding && let Some(why) = self.why_not_carried(data, piece) {
            return Err(Illegal::new("54.2", format!("{piece}: {why}")));
        }
        let cost = Cp::whole(if organising { 0 } else { LOAD_CP });
        let mut events = Vec::new();
        if riding {
            self.logistics.riding.insert(piece.clone());
            // 53.25: the CP its trucks used this stage are its own again.
            let forgiven = self.logistics.forgiven.get(piece).copied();
            let forgiven = forgiven.unwrap_or(Cp::ZERO);
            if spent + forgiven + cost > Cp::whole(self.cpa(&self.pieces[piece]).unwrap_or(0)) {
                self.logistics.riding.remove(piece);
                return Err(Illegal::new(
                    "6.3",
                    format!("{piece} has not the CP to get in"),
                ));
            }
            self.logistics.forgiven.remove(piece);
            self.pieces.get_mut(piece).expect("checked").cp_spent += forgiven;
            self.logistics.boarded.insert(piece.clone(), spent + cost);
        } else {
            // Its trucks' allowance pays for getting out, fuel or none.
            self.logistics.dry_riders.remove(piece);
        }
        if cost > Cp::ZERO {
            self.charge(piece, cost, false, &mut events);
        }
        if !riding {
            self.alight(piece);
        }
        events.push(Event::CarriedInTrucks {
            piece: piece.clone(),
            riding,
        });
        Ok(events)
    }

    /// Out of the trucks, the CP spent aboard still spent (53.25).
    fn alight(&mut self, id: &PieceId) {
        self.logistics.riding.remove(id);
        self.logistics.dry_riders.remove(id);
        self.logistics.boarded.remove(id);
    }

    /// Infantry whose trucks have failed gets down (21.45): what it spent
    /// aboard counts for no more than its own allowance, and what it had
    /// spent before getting in still counts. A gun has no allowance.
    fn dismount(&mut self, id: &PieceId, events: &mut Vec<Event>) {
        let before = self.logistics.boarded.get(id).copied();
        self.alight(id);
        let paid = self.clock.phase != Phase::Organisation;
        if carriable(&self.pieces[id]) == Some(Carrying::Infantry) {
            let own = Cp::whole(self.cpa(&self.pieces[id]).unwrap_or(0));
            let least = before.unwrap_or(Cp::ZERO).max(own);
            let p = self.pieces.get_mut(id).expect("listed");
            let over = p.cp_spent.saturating_sub(least);
            p.cp_spent = p.cp_spent.min(least);
            if over > Cp::ZERO {
                self.logistics.forgiven.insert(id.clone(), over);
            }
            if paid {
                self.charge(id, Cp::whole(DISMOUNT_CP), false, events);
            }
        } else if paid {
            self.pieces.get_mut(id).expect("listed").cp_spent += Cp::whole(DISMOUNT_CP);
        }
    }

    /// Puts `id` on foot if its trucks can no longer carry it and their
    /// load (21.43: the supplies stay with the trucks, and the men walk).
    pub(crate) fn drop_short_riders(&mut self, data: &Data, id: &PieceId, events: &mut Vec<Event>) {
        if !self.logistics.riding.contains(id) {
            return;
        }
        let cargo = self
            .logistics
            .lots
            .get(id)
            .map(|l| l.cargo)
            .unwrap_or_default();
        let Some(p) = self.pieces.get(id) else {
            self.logistics.riding.remove(id);
            return;
        };
        let there = matches!(
            p.location,
            Location::Hex(_) | Location::Box(_) | Location::Transit { .. }
        );
        if there && p.toe > 0 && self.fits_with_men(data, p, self.truck_points(id), cargo) {
            return;
        }
        if !there {
            self.alight(id);
            return;
        }
        self.dismount(id, events);
        events.push(Event::CarriedInTrucks {
            piece: id.clone(),
            riding: false,
        });
    }

    /// A halftrack point lost to anti-armour fire takes the trucks that
    /// carried it (14.48, R-177): a medium point, or two light, or a heavy
    /// one once the men left no longer need it. What they carried besides
    /// that no longer fits is lost too.
    pub(crate) fn lose_carriers(&mut self, data: &Data, id: &PieceId, events: &mut Vec<Event>) {
        if !self.carries_men(id) || self.pieces[id].toe == 0 {
            return;
        }
        let have = self.truck_points(id);
        let mut left = have;
        if left.medium > 0 {
            left.medium -= 1;
        } else if left.light >= 2 {
            left.light -= 2;
        } else if left.heavy > 0 {
            left.heavy -= 1;
            if !self.fits_with_men(data, &self.pieces[id], left, Stock::default()) {
                left = have;
            }
        }
        if let Some(lot) = self.logistics.lots.get_mut(id) {
            lot.trucks = left;
        }
        let over = self.overflow(data, id, events);
        if !over.is_empty() {
            let side = self.pieces[id].side;
            self.ledger_mut(side).lost.add(over);
            events.push(Event::SupplyLost {
                piece: id.clone(),
                stock: over,
            });
        }
    }

    /// After each order: who can still ride, and who has no fuel to ride
    /// on (49.4).
    pub(crate) fn settle_riders(&mut self, data: &Data, events: &mut Vec<Event>) {
        for id in self.logistics.riding.clone() {
            self.drop_short_riders(data, &id, events);
        }
        self.logistics.dry_riders = self
            .logistics
            .riding
            .iter()
            .filter(|id| {
                self.sources(data, id, Supply::Fuel)
                    .iter()
                    .all(|s: &Source| self.has(id, s, Supply::Fuel) == 0)
            })
            .cloned()
            .collect();
    }
}

/// Whether `trucks` can carry `cargo`: the shares of each kind's capacity
/// taken up sum to no more than the whole (54.2).
pub(crate) fn room_for(data: &Data, trucks: TruckPoints, cargo: Stock) -> bool {
    let rows = data.logistics.trucks;
    let capacity = |what: Supply| {
        let of = |c: cna_data::logistics::Cargo| match what {
            Supply::Fuel => c.fuel,
            Supply::Ammo => c.ammo,
            Supply::Stores => c.stores,
            Supply::Water => c.water,
        };
        trucks.light * of(rows.light.cargo)
            + trucks.medium * of(rows.medium.cargo)
            + trucks.heavy * of(rows.heavy.cargo)
    };
    let caps: Vec<(u128, u128)> = SUPPLIES
        .iter()
        .map(|s| (u128::from(cargo.get(*s)), u128::from(capacity(*s))))
        .filter(|(n, _)| *n > 0)
        .collect();
    if caps.iter().any(|(_, c)| *c == 0) {
        return false;
    }
    let whole: u128 = caps.iter().map(|(_, c)| c).product();
    caps.iter().map(|(n, c)| n * (whole / c)).sum::<u128>() <= whole
}
