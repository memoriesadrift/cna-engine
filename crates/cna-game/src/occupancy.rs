//! Who stands in each hex. Most rules ask it of one hex at a time, and
//! a scan of every piece answers well enough; a search that asks it of
//! thousands of hexes (`reachable`) indexes the pieces once for its
//! length, since the state cannot change under it. A search also
//! remembers what ZOC it has found over each hex. Apart from those, the
//! railway as a pipeline is remembered between calls, keyed on all that
//! can change it in play.

use crate::piece::{Piece, PieceId};
use crate::state::GameState;
use crate::zoc::Zoc;
use cna_data::map::HexId;
use cna_data::scenario::Side;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

type Index = HashMap<HexId, Vec<PieceId>>;

/// What a search has found: the ZOC over a hex, and whether the units in
/// one are enough to exert any.
#[derive(Default)]
struct Zocs {
    /// By hex, then side.
    over: HashMap<HexId, [Option<Zoc>; 2]>,
    exerting: HashMap<HexId, bool>,
}

/// All that can change the railway's working hexes in play: the rail cut
/// from the air (41.3), the track laid in play (24.67), and the modules
/// that say where it runs.
type RailKey = (BTreeSet<HexId>, Vec<HexId>, bool, bool);

/// The railway hexes found joined, by which question was asked and whose.
type Rails = BTreeMap<(bool, Side), (RailKey, Arc<BTreeSet<HexId>>)>;

/// What is worked out from the state rather than part of it: the index a
/// search installs and the ZOCs it has found, both empty otherwise, and
/// the remembered railway. A copy starts empty and any two compare equal.
#[derive(Default)]
pub struct HexIndex {
    pieces: Mutex<Option<Arc<Index>>>,
    zocs: Mutex<Option<Zocs>>,
    rails: Mutex<Rails>,
}

impl Clone for HexIndex {
    fn clone(&self) -> Self {
        HexIndex::default()
    }
}

impl PartialEq for HexIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for HexIndex {}

impl std::fmt::Debug for HexIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HexIndex")
    }
}

/// Removes the index when the search that installed it ends.
pub(crate) struct Indexed<'a> {
    state: &'a GameState,
    installed: bool,
}

impl Drop for Indexed<'_> {
    fn drop(&mut self) {
        if self.installed {
            self.state.drop_index();
        }
    }
}

impl GameState {
    /// The pieces in `hex`, in piece order.
    pub(crate) fn pieces_at(&self, hex: &HexId) -> Vec<&Piece> {
        match self.indexed_at(hex) {
            Some(here) => here,
            None => self
                .pieces
                .values()
                .filter(|p| p.hex() == Some(hex))
                .collect(),
        }
    }

    fn index(&self) -> Option<Arc<Index>> {
        self.hex_index.pieces.lock().expect("unpoisoned").clone()
    }

    /// The pieces the installed index has in `hex`; `None` without one.
    pub(crate) fn indexed_at(&self, hex: &HexId) -> Option<Vec<&Piece>> {
        let index = self.index()?;
        Some(
            index
                .get(hex)
                .map(|ids| ids.iter().map(|id| &self.pieces[id]).collect())
                .unwrap_or_default(),
        )
    }

    /// Indexes the pieces by hex until the guard drops; a search inside
    /// another keeps the outer one's index.
    pub(crate) fn index_hexes(&self) -> Indexed<'_> {
        Indexed {
            installed: self.hold_index(),
            state: self,
        }
    }

    /// Installs the index, saying whether it was this call that did. Then
    /// the caller must [`Self::drop_index`], and before any piece moves.
    pub(crate) fn hold_index(&self) -> bool {
        let mut slot = self.hex_index.pieces.lock().expect("unpoisoned");
        if slot.is_some() {
            return false;
        }
        let mut index = Index::new();
        for p in self.pieces.values() {
            if let Some(h) = p.hex() {
                index.entry(h.clone()).or_default().push(p.id.clone());
            }
        }
        *slot = Some(Arc::new(index));
        true
    }

    pub(crate) fn drop_index(&self) {
        *self.hex_index.pieces.lock().expect("unpoisoned") = None;
        *self.hex_index.zocs.lock().expect("unpoisoned") = None;
    }

    /// From here until the index drops, ZOCs found are remembered. For a
    /// search, during which nothing that exerts one changes.
    pub(crate) fn remember_zocs(&self) {
        let mut slot = self.hex_index.zocs.lock().expect("unpoisoned");
        slot.get_or_insert_with(Zocs::default);
    }

    /// `find`'s answer for `side` over `hex`, remembered if a search has
    /// asked for that.
    pub(crate) fn zoc_remembered(
        &self,
        hex: &HexId,
        side: Side,
        find: impl FnOnce() -> Zoc,
    ) -> Zoc {
        let s = usize::from(side == Side::Cw);
        self.remembered(
            |z| z.over.get(hex).and_then(|by| by[s].clone()),
            find,
            |z, v| z.over.entry(hex.clone()).or_default()[s] = Some(v.clone()),
        )
    }

    /// Whether `hex` could exert, as `find` says, remembered likewise.
    pub(crate) fn exerting_remembered(&self, hex: &HexId, find: impl FnOnce() -> bool) -> bool {
        self.remembered(
            |z| z.exerting.get(hex).copied(),
            find,
            |z, v| {
                z.exerting.insert(hex.clone(), *v);
            },
        )
    }

    /// `find`'s answer, from the search's memory if there is one and it
    /// is there. `find` runs unlocked: it may ask again.
    fn remembered<T>(
        &self,
        known: impl FnOnce(&Zocs) -> Option<T>,
        find: impl FnOnce() -> T,
        keep: impl FnOnce(&mut Zocs, &T),
    ) -> T {
        let held = self.hex_index.zocs.lock().expect("unpoisoned");
        let remembering = held.is_some();
        let already = held.as_ref().and_then(known);
        drop(held);
        if let Some(answer) = already {
            return answer;
        }
        let answer = find();
        if remembering && let Some(zocs) = self.hex_index.zocs.lock().expect("unpoisoned").as_mut()
        {
            keep(zocs, &answer);
        }
        answer
    }

    /// The hexes `find` gives, remembered for `side` (`whole` tells apart
    /// the two questions asked of the railway) while nothing that can
    /// change them does.
    pub(crate) fn rails_remembered(
        &self,
        whole: bool,
        side: Side,
        find: impl FnOnce() -> BTreeSet<HexId>,
    ) -> Arc<BTreeSet<HexId>> {
        let cut = self.rail_cuts();
        let flags = (self.modules.roads_built, self.modules.rail_ends);
        if let Some(((was, laid, roads, ends), hexes)) = self
            .hex_index
            .rails
            .lock()
            .expect("unpoisoned")
            .get(&(whole, side))
            && was == cut.as_ref()
            && *laid == self.works.railway
            && (*roads, *ends) == flags
        {
            return hexes.clone();
        }
        let hexes = Arc::new(find());
        self.hex_index.rails.lock().expect("unpoisoned").insert(
            (whole, side),
            (
                (
                    cut.into_owned(),
                    self.works.railway.clone(),
                    flags.0,
                    flags.1,
                ),
                hexes.clone(),
            ),
        );
        hexes
    }
}

#[cfg(test)]
mod tests {
    use crate::data::Data;
    use crate::movement::test_support::moving;
    use crate::state::{GameState, Modules};
    use cna_data::map::HexId;
    use cna_data::scenario::Side;

    #[test]
    fn the_index_answers_as_the_scan_does_and_goes_with_its_guard() {
        let data = Data::load("grazianis-offensive").unwrap();
        let state = moving(&data, 3, Side::Cw);
        let hexes: Vec<_> = data.map.hexes().map(|h| h.id.clone()).collect();
        let scan: Vec<Vec<_>> = hexes
            .iter()
            .map(|h| state.pieces_at(h).iter().map(|p| p.id.clone()).collect())
            .collect();
        assert!(scan.iter().any(|v| v.len() > 1), "some stack");
        {
            let _indexed = state.index_hexes();
            let _nested = state.index_hexes();
            for (h, want) in hexes.iter().zip(&scan) {
                let got: Vec<_> = state.pieces_at(h).iter().map(|p| p.id.clone()).collect();
                assert_eq!(&got, want, "{h}");
            }
        }
        assert!(state.index().is_none());
        let after: Vec<Vec<_>> = hexes
            .iter()
            .map(|h| state.pieces_at(h).iter().map(|p| p.id.clone()).collect())
            .collect();
        assert_eq!(after, scan);
    }

    #[test]
    fn the_remembered_pipeline_follows_the_rail_cut_from_the_air() {
        let data = Data::load("the-last-chance").unwrap();
        let mut modules = Modules::LOGISTICS;
        modules.air_game = true;
        let mut state = GameState::with_modules(&data, 3, modules).unwrap();
        let piped = |state: &GameState| -> Vec<HexId> {
            data.map
                .hexes()
                .filter(|h| {
                    [Side::Axis, Side::Cw]
                        .iter()
                        .any(|s| state.on_pipeline(&data, *s, &h.id))
                })
                .map(|h| h.id.clone())
                .collect()
        };
        let whole = piped(&state);
        state.air.as_mut().unwrap().rail_cut = whole.iter().cloned().collect();
        let cut = piped(&state);
        assert!(cut.len() < whole.len(), "{} of {}", cut.len(), whole.len());
        state.air.as_mut().unwrap().rail_cut.clear();
        assert_eq!(piped(&state), whole);
    }
}
