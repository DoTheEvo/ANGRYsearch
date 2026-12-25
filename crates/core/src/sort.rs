//! Sort orders for results.

use crate::index::{Index, Kind};
use crate::search::Hits;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// In the order of the columns shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Path,
    Size,
    Date,
}

impl SortBy {
    pub const ALL: [SortBy; 4] = [SortBy::Name, SortBy::Path, SortBy::Size, SortBy::Date];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub by: SortBy,
    pub descending: bool,
}

impl Default for Order {
    fn default() -> Self {
        Order { by: SortBy::Path, descending: false }
    }
}

impl Order {
    /// After choosing a column: the biggest and newest first, names from A. The
    /// same column again turns it around.
    pub fn choose(self, by: SortBy) -> Order {
        let first = matches!(by, SortBy::Size | SortBy::Date);
        Order { by, descending: if self.by == by { !self.descending } else { first } }
    }
}

impl fmt::Display for Order {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let by = match self.by {
            SortBy::Name => "name",
            SortBy::Path => "path",
            SortBy::Size => "size",
            SortBy::Date => "date",
        };
        write!(f, "{by} {}", if self.descending { "descending" } else { "ascending" })
    }
}

impl FromStr for Order {
    type Err = ();

    fn from_str(text: &str) -> Result<Order, ()> {
        let all =
            SortBy::ALL.into_iter().flat_map(|by| [false, true].map(|descending| Order { by, descending }));
        all.into_iter().find(|o| o.to_string() == text.trim()).ok_or(())
    }
}

/// All ids of an index in the orders used so far, made when first needed.
/// Picking the matches out of these is much faster than sorting the matches.
#[derive(Default)]
pub(crate) struct SortedIds([OnceLock<Vec<u32>>; 16]);

/// Derived from the index, so it makes no difference between two of them.
impl PartialEq for SortedIds {
    fn eq(&self, _: &SortedIds) -> bool {
        true
    }
}

impl Eq for SortedIds {}

impl fmt::Debug for SortedIds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SortedIds")
    }
}

impl SortedIds {
    pub(crate) fn bytes(&self) -> usize {
        self.0.iter().filter_map(OnceLock::get).map(|ids| ids.capacity() * 4).sum()
    }
}

impl Hits {
    /// The size of the biggest file.
    pub fn largest(&self, index: &Index) -> u64 {
        self.files.par_iter().filter_map(|id| index.size(Kind::File, *id)).max().unwrap_or(0)
    }

    /// Expects results as they come from the search. Equal entries stay sorted
    /// by path, and folders stay first except when sorting by size, where they
    /// would only be in the way of the biggest files.
    pub fn sort(&mut self, index: &Index, order: Order) {
        match order.by {
            SortBy::Path if order.descending => {
                self.dirs.reverse();
                self.files.reverse();
            }
            SortBy::Path => {}
            _ => {
                self.files_first = order.by == SortBy::Size;
                // Folders have no size, so they stay sorted by path.
                if !self.files_first {
                    arrange(index, Kind::Dir, &mut self.dirs, order);
                }
                arrange(index, Kind::File, &mut self.files, order);
            }
        }
    }
}

fn arrange(index: &Index, kind: Kind, ids: &mut Vec<u32>, order: Order) {
    let total = match kind {
        Kind::Dir => index.dir_count(),
        Kind::File => index.file_count(),
    };
    // Few matches are sorted faster than all ids are looked through.
    if ids.len() < total / 32 {
        return sort_ids(index, kind, ids, order);
    }
    let slot = order.by as usize * 4 + usize::from(order.descending) * 2 + usize::from(kind == Kind::File);
    let all = index.sorted.0[slot].get_or_init(|| {
        let mut all: Vec<u32> = (0..total as u32).collect();
        sort_ids(index, kind, &mut all, order);
        all
    });
    *ids = if ids.len() == total { all.clone() } else { pick(all, ids) };
}

/// The members of `ids`, in the order they have in `all`.
fn pick(all: &[u32], ids: &[u32]) -> Vec<u32> {
    const CHUNK: usize = 64 * 1024;
    let mut wanted = Vec::new();
    wanted.resize_with(all.len().div_ceil(64), || AtomicU64::new(0));
    ids.par_chunks(CHUNK).for_each(|ids| {
        for id in ids {
            wanted[*id as usize / 64].fetch_or(1 << (id % 64), Relaxed);
        }
    });
    let is_wanted = |id: &u32| wanted[*id as usize / 64].load(Relaxed) >> (id % 64) & 1 == 1;
    let parts: Vec<Vec<u32>> =
        all.par_chunks(CHUNK).map(|c| c.iter().copied().filter(is_wanted).collect()).collect();
    parts.concat()
}

fn sort_ids(index: &Index, kind: Kind, ids: &mut Vec<u32>, order: Order) {
    let down = order.descending;
    let dates = match kind {
        Kind::Dir => &index.dir_date,
        Kind::File => &index.file_date,
    };
    match order.by {
        // The order ids are in anyway.
        SortBy::Path => {}
        SortBy::Name => {
            let names = &index.folded()[usize::from(kind == Kind::File)];
            sort_names(ids, down, |id| names.get(id as usize));
        }
        SortBy::Size => sort_numbers(ids, down, |id| index.size(kind, id).map_or(0, |s| s + 1)),
        SortBy::Date => sort_numbers(ids, down, |id| dates[id as usize].into()),
    }
}

fn sort_with(
    ids: &mut Vec<u32>,
    down: bool,
    key: impl Fn(u32) -> u64 + Sync,
    tie: impl Fn(u32, u32) -> Ordering + Sync,
) {
    // Keys side by side with ids, so comparing seldom has to look elsewhere.
    let mut keyed: Vec<(u64, u32)> = ids.par_iter().map(|id| (key(*id), *id)).collect();
    keyed.par_sort_unstable_by(|a, b| {
        let order = a.0.cmp(&b.0).then_with(|| tie(a.1, b.1));
        (if down { order.reverse() } else { order }).then(a.1.cmp(&b.1))
    });
    *ids = keyed.into_par_iter().map(|(_, id)| id).collect();
}

fn sort_numbers(ids: &mut Vec<u32>, down: bool, key: impl Fn(u32) -> u64 + Sync) {
    sort_with(ids, down, key, |_, _| Ordering::Equal);
}

fn sort_names<'a>(ids: &mut Vec<u32>, down: bool, name: impl Fn(u32) -> &'a [u8] + Sync) {
    let start = |id| {
        let mut first = [0; 8];
        let name = name(id);
        let len = name.len().min(8);
        first[..len].copy_from_slice(&name[..len]);
        u64::from_be_bytes(first)
    };
    sort_with(ids, down, start, |a, b| name(a).cmp(name(b)));
}
