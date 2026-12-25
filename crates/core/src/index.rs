//! The in-memory index.
//!
//! Names sit in contiguous blobs, each followed by a NUL (which no file name
//! can contain), so a search is a linear scan over memory. Paths are not
//! stored: every entry points at its parent directory.
//!
//! Directories are in depth-first order with siblings sorted by name, so a
//! parent always precedes its children. Files follow the order of their
//! directories. Ascending ids are therefore already in display order.

use crate::areas::Area;
use crate::fold::fold_into;
use crate::sort::SortedIds;
use rayon::prelude::*;
use std::io;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Names {
    pub(crate) blob: Vec<u8>,
    /// Start of each name, plus one final entry equal to `blob.len()`.
    pub(crate) offsets: Vec<u32>,
}

impl Names {
    pub fn new() -> Self {
        Names { blob: Vec::new(), offsets: vec![0] }
    }

    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> &[u8] {
        &self.blob[self.offsets[i] as usize..self.offsets[i + 1] as usize - 1]
    }

    fn end_name(&mut self) -> io::Result<()> {
        self.blob.push(0);
        let end =
            u32::try_from(self.blob.len()).map_err(|_| io::Error::other("more than 4 GiB of file names"))?;
        self.offsets.push(end);
        Ok(())
    }

    fn push(&mut self, name: &[u8]) -> io::Result<()> {
        self.blob.extend_from_slice(name);
        self.end_name()
    }

    /// Folded copy of all names, built in parallel.
    fn folded(&self) -> io::Result<Names> {
        const CHUNK: usize = 16 * 1024;
        let n = self.len();
        let parts: Vec<io::Result<Names>> = (0..n.div_ceil(CHUNK))
            .into_par_iter()
            .map(|c| {
                let range = c * CHUNK..((c + 1) * CHUNK).min(n);
                let start = self.offsets[range.start];
                let blob = &self.blob[start as usize..self.offsets[range.end] as usize];
                // Mostly so, and then no name changes its length.
                if blob.is_ascii() {
                    let offsets = self.offsets[range.start..=range.end].iter().map(|o| o - start).collect();
                    return Ok(Names { blob: blob.to_ascii_lowercase(), offsets });
                }
                let mut part = Names::new();
                for i in range {
                    fold_into(self.get(i), &mut part.blob);
                    part.end_name()?;
                }
                Ok(part)
            })
            .collect();
        let parts = parts.into_iter().collect::<io::Result<Vec<Names>>>()?;
        let total = parts.iter().map(|p| p.blob.len()).sum();
        if total > u32::MAX as usize {
            return Err(io::Error::other("more than 4 GiB of file names"));
        }
        // Each part goes to its place on its own.
        let mut out = Names { blob: vec![0; total], offsets: vec![0; n + 1] };
        let (mut blob, mut offsets, mut base) = (&mut out.blob[..], &mut out.offsets[1..], 0);
        let mut places = Vec::new();
        for part in &parts {
            let (part_blob, rest) = blob.split_at_mut(part.blob.len());
            let (part_offsets, rest_offsets) = offsets.split_at_mut(part.len());
            places.push((part, part_blob, part_offsets, base));
            (blob, offsets) = (rest, rest_offsets);
            base += part.blob.len() as u32;
        }
        places.into_par_iter().for_each(|(part, blob, offsets, base)| {
            blob.copy_from_slice(&part.blob);
            for (to, from) in offsets.iter_mut().zip(&part.offsets[1..]) {
                *to = from + base;
            }
        });
        Ok(out)
    }

    fn bytes(&self) -> usize {
        self.blob.capacity() + self.offsets.capacity() * 4
    }
}

pub(crate) const UNKNOWN_SIZE: u64 = u64::MAX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFile {
    pub name: Vec<u8>,
    pub size: Option<u64>,
    /// Modification time in Unix seconds, 0 if unknown.
    pub date: u32,
}

/// One directory as the scanner found it. `id` 0 must be `/`.
#[derive(Default)]
pub struct RawDir {
    pub id: u32,
    pub parent: u32,
    pub name: Vec<u8>,
    /// For telling whether it changed, 0 if that cannot be relied on.
    pub mtime_ns: i64,
    /// For showing, 0 if unknown.
    pub date: u32,
    pub files: Vec<RawFile>,
    /// Instead of `files`: an unchanged directory's files, as a range of ids in
    /// one of the source indexes given to `Index::build`.
    pub kept: Option<(usize, Range<u32>)>,
    /// New size and date for some of the kept files, ascending by id.
    pub updates: Vec<(u32, Option<u64>, u32)>,
}

impl Columns {
    /// Growing leaves up to half of each allocation unused.
    fn shrink(&mut self) {
        for names in [&mut self.dirs, &mut self.files] {
            names.blob.shrink_to_fit();
            names.offsets.shrink_to_fit();
        }
        for v in [&mut self.dir_parent, &mut self.dir_date, &mut self.file_parent, &mut self.file_date] {
            v.shrink_to_fit();
        }
        self.dir_mtime.shrink_to_fit();
        self.file_size.shrink_to_fit();
    }

    fn add_file(&mut self, dir: u32, name: &[u8], size: u64, date: u32) -> io::Result<()> {
        self.file_parent.push(dir);
        self.file_size.push(size);
        self.file_date.push(date);
        self.files.push(name)
    }
}

impl RawDir {
    pub fn new(id: u32, parent: u32, name: Vec<u8>) -> RawDir {
        RawDir { id, parent, name, ..Default::default() }
    }
}

/// What is stored; the rest of the index is derived from it.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Columns {
    pub(crate) dirs: Names,
    pub(crate) dir_parent: Vec<u32>,
    /// Lets a later rescan skip directories that did not change.
    pub(crate) dir_mtime: Vec<i64>,
    pub(crate) dir_date: Vec<u32>,
    pub(crate) files: Names,
    pub(crate) file_parent: Vec<u32>,
    pub(crate) file_size: Vec<u64>,
    pub(crate) file_date: Vec<u32>,
}

/// Made when first needed, as showing everything works without them.
#[derive(Default, Debug)]
struct Folded(OnceLock<[Names; 2]>);

/// Derived from the names, so it makes no difference between two indexes.
impl PartialEq for Folded {
    fn eq(&self, _: &Folded) -> bool {
        true
    }
}

impl Eq for Folded {}

#[derive(Debug, PartialEq, Eq)]
pub struct Index {
    pub(crate) columns: Columns,
    folded: Folded,
    /// One past the last descendant of each directory.
    pub(crate) dir_end: Vec<u32>,
    pub(crate) sorted: SortedIds,
    pub(crate) areas: Vec<Area>,
    /// The directories each area covers.
    area_dirs: Vec<Range<u32>>,
}

impl std::ops::Deref for Index {
    type Target = Columns;

    fn deref(&self) -> &Columns {
        &self.columns
    }
}

/// One past the last descendant of each directory. Parents come before their
/// children, so going backwards, a directory is complete when it is reached.
fn dir_ends(parents: &[u32]) -> Vec<u32> {
    let mut ends: Vec<u32> = (1..=parents.len() as u32).collect();
    for d in (1..parents.len()).rev() {
        let (end, parent) = (ends[d], &mut ends[parents[d] as usize]);
        // The last child comes first, and reaches the furthest.
        if *parent < end {
            *parent = end;
        }
    }
    ends
}

impl Index {
    pub fn build(mut raw: Vec<RawDir>, sources: &[&Index]) -> io::Result<Index> {
        raw.sort_unstable_by_key(|d| d.id);
        if raw.first().is_none_or(|d| !d.name.is_empty())
            || raw.iter().enumerate().any(|(i, d)| d.id as usize != i)
        {
            return Err(io::Error::other("scan result has no root or has gaps"));
        }
        raw.par_iter_mut().for_each(|d| d.files.sort_unstable_by(|a, b| a.name.cmp(&b.name)));

        let mut children: Vec<Vec<u32>> = vec![Vec::new(); raw.len()];
        for d in &raw[1..] {
            children[d.parent as usize].push(d.id);
        }
        // Reverse order, because the stack below pops from the end.
        children
            .par_iter_mut()
            .for_each(|c| c.sort_unstable_by(|a, b| raw[*b as usize].name.cmp(&raw[*a as usize].name)));

        let mut c = Columns { dirs: Names::new(), files: Names::new(), ..Default::default() };
        let mut stack = vec![(0u32, 0u32)];
        while let Some((id, parent)) = stack.pop() {
            let new_id = c.dirs.len() as u32;
            let d = &raw[id as usize];
            c.dirs.push(&d.name)?;
            c.dir_parent.push(parent);
            c.dir_mtime.push(d.mtime_ns);
            c.dir_date.push(d.date);
            for f in &d.files {
                c.add_file(new_id, &f.name, f.size.unwrap_or(UNKNOWN_SIZE), f.date)?;
            }
            if let Some((source, range)) = &d.kept {
                let from = sources[*source];
                let mut updates = d.updates.iter().peekable();
                for f in range.clone() {
                    let (size, date) = match updates.next_if(|u| u.0 == f) {
                        Some((_, size, date)) => (size.unwrap_or(UNKNOWN_SIZE), *date),
                        None => (from.file_size[f as usize], from.file_date[f as usize]),
                    };
                    c.add_file(new_id, from.files.get(f as usize), size, date)?;
                }
            }
            stack.extend(children[id as usize].iter().map(|c| (*c, new_id)));
        }
        if c.dirs.len() != raw.len() {
            return Err(io::Error::other("scan result is not a tree"));
        }
        Index::from_columns(c)
    }

    pub(crate) fn from_columns(mut columns: Columns) -> io::Result<Index> {
        columns.shrink();
        let dir_end = dir_ends(&columns.dir_parent);
        let (areas, area_dirs) = (Vec::new(), Vec::new());
        let index = Index {
            sorted: SortedIds::default(),
            columns,
            folded: Folded::default(),
            dir_end,
            areas,
            area_dirs,
        };
        // Folding makes a name three times as long at most, so only then it can
        // fail for being too much.
        if index.dirs.blob.len().max(index.files.blob.len()) > 1 << 30 {
            let _ = index.folded.0.set(index.fold()?);
        }
        Ok(index)
    }

    fn fold(&self) -> io::Result<[Names; 2]> {
        let (dirs, files) = rayon::join(|| self.dirs.folded(), || self.files.folded());
        Ok([dirs?, files?])
    }

    /// The folded names of folders and files. The first call makes them, so it
    /// must not come from inside of parallel work, which could wait for itself.
    pub fn folded(&self) -> &[Names; 2] {
        self.folded.0.get_or_init(|| self.fold().expect("too many names were noticed before"))
    }

    pub fn empty() -> Index {
        let root = RawDir::new(0, 0, vec![]);
        Index::build(vec![root], &[]).expect("a lone root is valid")
    }

    pub fn areas(&self) -> &[Area] {
        &self.areas
    }

    pub fn set_areas(&mut self, areas: Vec<Area>) {
        self.area_dirs = areas
            .iter()
            .map(|a| self.find_dir(&a.path).map_or(0..0, |d| d..self.dir_end[d as usize]))
            .collect();
        self.areas = areas;
    }

    /// The drive an entry belongs to; with nested mounts the innermost one.
    pub fn area_of(&self, kind: Kind, id: u32) -> Option<&Area> {
        let dir = match kind {
            Kind::Dir => id,
            Kind::File => self.file_parent[id as usize],
        };
        let covering = self.area_dirs.iter().zip(&self.areas).filter(|(r, _)| r.contains(&dir));
        covering.min_by_key(|(r, _)| r.len()).map(|(_, a)| a)
    }

    /// Folders and files of each area, without those of areas inside it.
    pub fn area_counts(&self) -> Vec<(usize, usize)> {
        let owner = |dir: u32| {
            let covering = self.area_dirs.iter().enumerate().filter(|(_, r)| r.contains(&dir));
            covering.min_by_key(|(_, r)| r.len()).map(|(i, _)| i)
        };
        let owners: Vec<Option<usize>> = (0..self.dir_count() as u32).into_par_iter().map(owner).collect();
        let mut counts = vec![(0, 0); self.areas.len()];
        for i in owners.iter().flatten() {
            counts[*i].0 += 1;
        }
        for i in self.file_parent.iter().filter_map(|dir| owners[*dir as usize]) {
            counts[i].1 += 1;
        }
        counts
    }

    pub(crate) fn child_dirs(&self, dir: u32) -> impl Iterator<Item = u32> {
        let end = self.dir_end[dir as usize];
        let first = Some(dir + 1).filter(|c| *c < end);
        std::iter::successors(first, move |c| Some(self.dir_end[*c as usize]).filter(|n| *n < end))
    }

    pub(crate) fn files_in(&self, dir: u32) -> Range<u32> {
        let start = self.file_parent.partition_point(|p| *p < dir);
        let len = self.file_parent[start..].partition_point(|p| *p == dir);
        start as u32..(start + len) as u32
    }

    pub fn find_dir(&self, path: &Path) -> Option<u32> {
        let parts = path.as_os_str().as_bytes().split(|b| *b == b'/').filter(|p| !p.is_empty());
        parts
            .into_iter()
            .try_fold(0, |dir, part| self.child_dirs(dir).find(|c| self.dirs.get(*c as usize) == part))
    }

    pub fn find_file(&self, path: &Path) -> Option<u32> {
        let range = self.files_in(self.find_dir(path.parent()?)?);
        let name = path.file_name()?.as_bytes();
        let names: Vec<u32> = range.collect();
        let at = names.binary_search_by(|f| self.files.get(*f as usize).cmp(name)).ok()?;
        Some(names[at])
    }

    pub fn dir_count(&self) -> usize {
        self.dirs.len()
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn name(&self, kind: Kind, id: u32) -> &[u8] {
        match kind {
            Kind::Dir => self.dirs.get(id as usize),
            Kind::File => self.files.get(id as usize),
        }
    }

    pub fn dir_mtime_ns(&self, id: u32) -> i64 {
        self.dir_mtime[id as usize]
    }

    /// `None` for folders and if unknown.
    pub fn size(&self, kind: Kind, id: u32) -> Option<u64> {
        let size = || self.file_size[id as usize];
        (kind == Kind::File).then(size).filter(|s| *s != UNKNOWN_SIZE)
    }

    /// Modification time in Unix seconds.
    pub fn date(&self, kind: Kind, id: u32) -> Option<i64> {
        let date = match kind {
            Kind::Dir => self.dir_date[id as usize],
            Kind::File => self.file_date[id as usize],
        };
        (date != 0).then_some(date.into())
    }

    /// Full path as raw bytes, since Linux paths need not be UTF-8.
    pub fn path(&self, kind: Kind, id: u32) -> Vec<u8> {
        let mut parts = Vec::new();
        let mut dir = match kind {
            Kind::Dir => id,
            Kind::File => {
                parts.push(self.files.get(id as usize));
                self.file_parent[id as usize]
            }
        };
        while dir != 0 {
            parts.push(self.dirs.get(dir as usize));
            dir = self.dir_parent[dir as usize];
        }
        let mut out = Vec::new();
        for p in parts.iter().rev() {
            out.push(b'/');
            out.extend_from_slice(p);
        }
        if out.is_empty() {
            out.push(b'/');
        }
        out
    }

    pub fn memory_bytes(&self) -> usize {
        [&self.dirs, &self.files].into_iter().chain(self.folded()).map(|n| n.bytes()).sum::<usize>()
            + [&self.dir_parent, &self.file_parent, &self.dir_end, &self.dir_date, &self.file_date]
                .iter()
                .map(|v| v.capacity() * 4)
                .sum::<usize>()
            + (self.dir_mtime.capacity() + self.file_size.capacity()) * 8
            + self.sorted.bytes()
    }
}
