//! A piece: one counter of the scenario as the engine tracks it. OA units
//! become pieces at set-up; supply units are pieces too (inert in Mission
//! 2).

use cna_data::characteristics::{Equivalent, Rating};
use cna_data::cp::Cp;
use cna_data::map::HexId;
use cna_data::oa::{Nation, ToeEntry, UnitId};
use cna_data::off_map::OffMapPlace;
use cna_data::scenario::{OffMapBox, Placement, Side, Status};
use serde::{Deserialize, Serialize};
use std::fmt;

/// A piece id: the OA unit id for a counter from the sheets
/// (`unit:it:maletti-div-hq`), or `supply:<side>:<n>` and
/// `supply:<side>:dummy-<n>` for the supply units a scenario creates.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PieceId(String);

impl PieceId {
    pub fn supply(side: Side, n: u32) -> PieceId {
        PieceId(format!("supply:{side}:{n}"))
    }

    pub fn dummy_supply(side: Side, n: u32) -> PieceId {
        PieceId(format!("supply:{side}:dummy-{n}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The OA unit this piece is, if it came from a sheet.
    pub fn unit(&self) -> Option<UnitId> {
        UnitId::parse(&self.0).ok()
    }
}

/// Any string, as a piece id deserialises from one (a host's input).
impl From<String> for PieceId {
    fn from(s: String) -> PieceId {
        PieceId(s)
    }
}

impl From<UnitId> for PieceId {
    fn from(id: UnitId) -> PieceId {
        PieceId(id.as_str().to_owned())
    }
}

impl From<&UnitId> for PieceId {
    fn from(id: &UnitId) -> PieceId {
        PieceId(id.as_str().to_owned())
    }
}

impl fmt::Display for PieceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PieceKind {
    Combat,
    Hq,
    /// Rommel (31.0, R-135): moves, stacks free, never fights.
    Commander,
    SupplyUnit,
    DummySupplyUnit,
    /// A supply dump of the Logistics Game (54.1x): never moves or fights.
    Dump,
    /// A dummy dump, holding nothing (54.12).
    DummyDump,
    /// A convoy of second- or third-line trucks (53.12, 53.13): no
    /// fighting strength; moves in the truck convoy phase (53.21).
    Convoy,
    /// A desert raider (27.1x): an LRDG or Sonderkommando Almasy. CPA 50,
    /// no ratings, no stacking points, no ZOC; never fights or breaks
    /// down.
    Raider,
    /// A Commonwealth warship (30.1x): no stacking value, no ZOC, never
    /// affects land movement; stationed each OpStage in phase E.
    Ship,
    /// The *San Giorgio* (30.17, R-151): an Italian wreck in Tobruk
    /// harbour that fires as an immobile gun; no stacking value, no ZOC,
    /// never a target and never moves.
    Blockship,
}

impl PieceKind {
    /// Whether the piece holds its hex against the enemy: everything bar a
    /// raider, which an enemy may enter, attack past and retreat through
    /// (27.32, 27.42), so a hidden one gives nothing away, and a ship,
    /// which never affects land movement (30.1x), nor does the *San
    /// Giorgio* (R-151).
    pub fn holds_ground(self) -> bool {
        !matches!(
            self,
            PieceKind::Raider | PieceKind::Ship | PieceKind::Blockship
        )
    }

    /// A ship or the *San Giorgio*: fires as a ship does, alone and
    /// paying no combat CP (30.2x, 30.17).
    pub fn is_vessel(self) -> bool {
        matches!(self, PieceKind::Ship | PieceKind::Blockship)
    }

    /// A Land Game supply unit, real or dummy (32.1x): what the orders
    /// for supply units act on. A dump is not one.
    pub fn is_supply_unit(self) -> bool {
        matches!(self, PieceKind::SupplyUnit | PieceKind::DummySupplyUnit)
    }

    /// A supply unit (32.1x) or supply dump (54.1x), real or dummy:
    /// no fighting strength, and taken by a combat unit that enters.
    pub fn is_supply(self) -> bool {
        matches!(
            self,
            PieceKind::SupplyUnit
                | PieceKind::DummySupplyUnit
                | PieceKind::Dump
                | PieceKind::DummyDump
                | PieceKind::Convoy
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Location {
    Hex(HexId),
    Box(OffMapBox),
    /// Between two off-map places, `done` OpStages along (8.8x).
    Transit {
        from: OffMapPlace,
        to: OffMapPlace,
        done: u8,
    },
    /// A free set-up the owner has yet to make (59.2).
    Pending(Placement),
    /// A warship in port (30.1x).
    Port(Port),
    Eliminated,
}

impl Location {
    /// The key motorisation points are filed under: the hex id or the
    /// box's name; none where points cannot stand (32.5x).
    pub fn key(&self) -> Option<String> {
        match self {
            Location::Hex(h) => Some(h.to_string()),
            Location::Box(b) => Some(
                serde_json::to_value(b)
                    .expect("a box serialises")
                    .as_str()
                    .expect("as a string")
                    .to_owned(),
            ),
            _ => None,
        }
    }
}

/// A warship's port (30.1x). Valletta waits for the Malta shuttle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Port {
    Alexandria,
    /// Malta (30.18).
    Valletta,
}

/// The two reserve states (18.1x): I may shift a hex and be released at
/// the first release segment; II waits for a later one and moves not at
/// all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reserve {
    I,
    II,
}

impl fmt::Display for Reserve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Reserve::I => "I",
            Reserve::II => "II",
        })
    }
}

/// What a real supply unit carries (32.1x, 60.92): secret to its owner
/// (3.61).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub ammo: u32,
    pub fuel: u32,
}

/// The most ammunition and fuel one supply unit carries (32.1x).
pub const MAX_AMMO: u32 = 40;
pub const MAX_FUEL: u32 = 60;

/// One entry of an `apart` set-up block: a listed unit with everything it
/// brings (R-136).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub block: u32,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub id: PieceId,
    pub side: Side,
    pub kind: PieceKind,
    /// None for a supply unit.
    pub nation: Option<Nation>,
    /// The ID code on the sheet; none where the sheet prints none.
    pub id_code: Option<String>,
    /// The unit this one is under: the OA parent, or the unit the set-up
    /// attached or assigned it to.
    pub parent: Option<UnitId>,
    /// The unit this one is attached to, merged into its counter (19.1x):
    /// usually `parent`, and always standing where this one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<UnitId>,
    /// Attached, as an independent unit, in place of an assigned unit of
    /// `attached_to` not in play (19.4x substitution); set at each attach.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub substitute: bool,
    /// Off the map under hidden movement (27.31): its owner alone knows
    /// where it is, so the enemy's view drops it and everything naming it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// TOE strength points at set-up: the printed points, the row's
    /// `max_toe` for `N`, or the `U@x`/`O@x` figure.
    pub toe: u32,
    /// The TOE points listed by weapon system (4.47–4.49): their ratings
    /// come from the weapon's row; the rest of `toe` from the ID code's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weapons: Vec<ToeEntry>,
    /// The owner's standing loss priority (`Order::SetLossOrder`; 12.45,
    /// 14.4x, 15.83): `weapons` entries in the order their points go to
    /// a count of TOE points lost; past the list the engine picks.
    /// Composition, so the enemy never sees it (3.61).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loss_order: Vec<String>,
    /// The characteristics row's CPA, with its mark.
    pub cpa: Option<Rating>,
    /// Basic morale: the unit's own, else its sheet's.
    pub morale: Option<i32>,
    pub status: Option<Status>,
    /// Stacking equivalent (9.4): the row's, or the unit's own for a
    /// `by-unit` row.
    pub equivalent: Option<Equivalent>,
    /// The hex this garrison unit takes no stacking space in (9.16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub garrison_of: Option<HexId>,
    /// A set-up block that goes into one hex (`together` in cna's
    /// placement): every piece of the block has the same group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
    /// Which entry of which set-up block this piece came from, for a block
    /// whose entries go `apart` (R-136); none for every other piece.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<Entry>,
    pub location: Location,
    /// A real supply unit's ammunition and fuel, with the abstract
    /// supply module on (32.1x); none for everything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<Load>,
    /// The CPA Rommel lends it this OpStage: his `escort_cpa_bonus` if it
    /// stood in his hex as the stage began and has not left him since,
    /// else 0 (31.0, R-137).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rommel_cpa: u32,
    /// CP spent this OpStage, both halves (6.14).
    #[serde(default)]
    pub cp_spent: Cp,
    /// The part of `cp_spent` spent in the enemy's half (reaction,
    /// retreat before assault): it does not count toward the 150 % cap
    /// (8.1x).
    #[serde(default)]
    pub cp_enemy_half: Cp,
    /// The cohesion level and DP tally (6.2x).
    #[serde(default)]
    pub cohesion: cna_rules::cohesion::Unit,
    /// In an enemy ZOC when a movement segment began (8.6x, R-003):
    /// leaving costs 2 CP.
    #[serde(default)]
    pub contact: bool,
    /// Left engaged by a close assault (8.6x): leaving costs 4 CP. Set
    /// by combat (slice 5).
    #[serde(default)]
    pub engaged: bool,
    /// In reserve this OpStage (18.1x).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve: Option<Reserve>,
    /// Released from reserve this OpStage (18.2x): its CP cap for the
    /// rest of the stage, and the combat limits slice 5 reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<Reserve>,
    /// Released and has since made its one offensive close assault (or
    /// probe) this OpStage (18.23, 18.24).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub released_assaulted: bool,
    /// Arrived as a reinforcement this OpStage (20.1x): its first hex is
    /// free, and it may not leave the box it landed in (8.8x).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub landed: bool,
    /// Paid fuel for a land move this OpStage (32.22); a second move
    /// pays nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fuelled: bool,
    /// Paid again for spending past its CPA this OpStage (32.22).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fuelled_over: bool,
    /// Motorisation points attached to this supply unit (32.31): 30 for
    /// a real one, 6 for a dummy, or none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub motorised: u32,
    /// A supply unit that moved with a combat unit in G this OpStage:
    /// it may not move again in H (32.31).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub escorted: bool,
    /// Breakdown points collected this OpStage, in halves: every
    /// chart figure is a whole or half point (21.2x).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub breakdown_halves: u32,
    /// The (unshifted) column of this OpStage's last breakdown check: the
    /// next is due only in a higher one (21.2x).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakdown_checked: Option<u8>,
    /// Flown in phase C this OpStage (32.37): it stays put until the
    /// next, though it may be drawn upon.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flown: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Piece {
    pub fn hex(&self) -> Option<&HexId> {
        match &self.location {
            Location::Hex(h) => Some(h),
            _ => None,
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self.location, Location::Pending(_))
    }

    /// CP spent voluntarily, in the unit's own half.
    pub fn cp_own_half(&self) -> Cp {
        self.cp_spent.saturating_sub(self.cp_enemy_half)
    }
}
