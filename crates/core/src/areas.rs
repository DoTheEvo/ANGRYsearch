//! Areas are the parts of the tree that are scanned on their own: the root,
//! every network drive, and every disk mounted below `/mnt` or `/media`. A dead
//! server then only affects its own area, whose old entries are kept.

use crate::config::Config;
use crate::index::{Index, RawDir};
use crate::mounts::{MountKind, Mounts};
use crate::scan::Excludes;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const HOUR: i64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Ok = 0,
    /// Not mounted at the moment.
    Missing = 1,
    /// Mounted, but the last scan got no answer.
    Stalled = 2,
    /// The last scan ended with an error.
    Failed = 3,
}

impl State {
    pub fn text(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Missing => "not mounted",
            State::Stalled => "not responding",
            State::Failed => "failed",
        }
    }

    pub(crate) fn from_byte(b: u8) -> Option<State> {
        [State::Ok, State::Missing, State::Stalled, State::Failed].into_iter().find(|s| *s as u8 == b)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Area {
    pub path: PathBuf,
    pub network: bool,
    pub state: State,
    /// Unix time of the last successful scan, 0 for never.
    pub scanned_at: i64,
    /// The same for the last scan that read every directory.
    pub full_at: i64,
    /// `Config::fingerprint` at the last scan.
    pub fingerprint: u32,
    /// A scanner that hangs in the kernel and could not be killed.
    pub stuck_pid: u32,
}

impl Area {
    fn new(path: PathBuf) -> Area {
        Area {
            path,
            network: false,
            state: State::Ok,
            scanned_at: 0,
            full_at: 0,
            fingerprint: 0,
            stuck_pid: 0,
        }
    }
}

/// Whether the files of an area can be opened at the moment. Its `State` is from
/// the last update, and drives come and go in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Ready,
    /// Opening a file mounts it, so nothing should be looked at before.
    Asleep,
    Offline(State),
}

impl Access {
    /// Without `mounts` only the last update counts.
    pub fn of(area: &Area, all: &[Area], mounts: Option<&Mounts>) -> Access {
        // The top one need not be a mount itself.
        let is_top = all.iter().all(|a| a.path.starts_with(&area.path));
        let mount = match mounts {
            Some(mounts) if !is_top => mounts.get(&area.path),
            _ if area.state == State::Ok => return Access::Ready,
            _ => return Access::Offline(area.state),
        };
        match (mount, area.state) {
            (None, _) => Access::Offline(State::Missing),
            // Being mounted does not mean that it answers again.
            (_, State::Stalled | State::Failed) => Access::Offline(area.state),
            (Some(MountKind::Asleep), _) => Access::Asleep,
            (Some(_), _) => Access::Ready,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Access::Ready => State::Ok.text(),
            Access::Asleep => "asleep",
            Access::Offline(state) => state.text(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Local disks every time, network drives once a day.
    Scheduled,
    Local,
    All,
}

pub fn is_due(area: &Area, mode: Mode, fingerprint: u32, now: i64) -> bool {
    if area.state == State::Missing {
        return false;
    }
    !area.network
        || match mode {
            Mode::All => true,
            Mode::Local => false,
            Mode::Scheduled => {
                // A little under a day, so an hourly timer keeps the time of day.
                area.state != State::Ok
                    || area.fingerprint != fingerprint
                    || now < area.scanned_at
                    || now - area.scanned_at >= 24 * HOUR - HOUR / 2
            }
        }
}

/// Whether to ignore what is known and read every directory. Some filesystems
/// do not keep directory times properly, hence once a week.
pub fn needs_full_scan(area: &Area, fingerprint: u32, now: i64) -> bool {
    area.fingerprint != fingerprint || now < area.full_at || now - area.full_at >= 7 * 24 * HOUR
}

/// Files modified after this are checked again even if their folder did not
/// change: a download grows without its folder noticing.
pub fn recheck_since(area: &Area) -> i64 {
    (area.scanned_at - 48 * HOUR).max(0)
}

fn is_removable(path: &Path) -> bool {
    path.starts_with("/media") || path.starts_with("/run/media")
}

/// Network drives that are mounted, but that the settings do not ask for.
pub fn left_out(config: &Config, root: &Path, mounts: &Mounts) -> Vec<PathBuf> {
    let exclude = Excludes::new(&config.exclude);
    let network = mounts.iter().filter(|(_, kind)| **kind == MountKind::Network).map(|(path, _)| path);
    let mut out: Vec<PathBuf> = network
        .filter(|p| p.starts_with(root) && !config.wants_network(p))
        .filter(|p| !p.ancestors().any(|a| exclude.matches(a)))
        .cloned()
        .collect();
    out.sort();
    out
}

/// The areas there should be now, the root first, parents before children.
pub fn plan(config: &Config, root: &Path, mounts: &Mounts, old: &[Area]) -> Vec<Area> {
    let exclude = Excludes::new(&config.exclude);
    let allowed = |path: &Path, network: bool| {
        path != root
            && path.starts_with(root)
            && (!network || config.wants_network(path))
            && !path.ancestors().take_while(|a| *a != root).any(|a| exclude.matches(a))
    };
    let mut areas: Vec<Area> = Vec::new();
    for (path, kind) in mounts {
        let network = *kind == MountKind::Network;
        let own_disk = *kind == MountKind::Local && (path.starts_with("/mnt") || is_removable(path));
        if (network || own_disk) && allowed(path, network) {
            let known = old.iter().find(|a| a.path == *path);
            let mut area = known.cloned().unwrap_or_else(|| Area::new(path.clone()));
            area.network = network;
            if area.state == State::Missing {
                area.state = State::Ok;
            }
            areas.push(area);
        }
    }
    for area in old {
        let mounted = areas.iter().any(|a| a.path == area.path);
        // One that was never scanned has nothing worth keeping.
        if !mounted && area.scanned_at != 0 && !is_removable(&area.path) && allowed(&area.path, area.network)
        {
            areas.push(Area { state: State::Missing, ..area.clone() });
        }
    }
    let top = old.iter().find(|a| a.path == root).cloned();
    areas.push(Area { network: false, ..top.unwrap_or_else(|| Area::new(root.to_path_buf())) });
    areas.sort_by(|a, b| a.path.cmp(&b.path));
    areas
}

/// Combine fresh scans, by area path, with what `old` knows about the others.
pub fn merge(
    old: &Index,
    mut areas: Vec<Area>,
    fresh: &HashMap<PathBuf, Index>,
    config: &Config,
) -> io::Result<Index> {
    // Kept entries get filtered by the new exclusions, but whatever these no
    // longer exclude is unknown. So the area matches no settings until scanned.
    for area in areas.iter_mut().filter(|a| !fresh.contains_key(&a.path)) {
        if area.fingerprint != config.fingerprint() {
            area.fingerprint = 0;
        }
    }
    let exclude = Excludes::new(&config.exclude);
    let bytes = |a: &Area| a.path.as_os_str().as_bytes().to_vec();
    let now_areas: HashSet<Vec<u8>> = areas.iter().map(bytes).collect();
    // Entries of areas that no longer exist must not come back as plain folders.
    let all_areas: HashSet<Vec<u8>> = now_areas.iter().cloned().chain(old.areas.iter().map(bytes)).collect();

    let mut sources = vec![old];
    let mut tree = Tree(vec![RawDir::new(0, 0, vec![])]);
    for area in &areas {
        match fresh.get(&area.path) {
            Some(index) => {
                tree.graft(index, sources.len(), &area.path, &now_areas, &exclude);
                sources.push(index);
            }
            None => tree.graft(old, 0, &area.path, &all_areas, &exclude),
        }
    }
    let mut merged = Index::build(tree.0, &sources)?;
    merged.set_areas(areas);
    Ok(merged)
}

struct Tree(Vec<RawDir>);

impl Tree {
    fn add(&mut self, parent: u32, name: &[u8]) -> u32 {
        let id = self.0.len() as u32;
        self.0.push(RawDir::new(id, parent, name.to_vec()));
        id
    }

    /// Id of a directory, created if a missing drive's mount point is gone too.
    fn ensure(&mut self, path: &Path) -> u32 {
        let mut dir = 0;
        for part in path.as_os_str().as_bytes().split(|b| *b == b'/').filter(|p| !p.is_empty()) {
            let found = self.0.iter().find(|d| d.id != 0 && d.parent == dir && d.name == part);
            dir = match found {
                Some(d) => d.id,
                None => self.add(dir, part),
            };
        }
        dir
    }

    /// Copy the area at `path` out of `from`, leaving out nested areas.
    fn graft(
        &mut self,
        from: &Index,
        source: usize,
        path: &Path,
        areas: &HashSet<Vec<u8>>,
        exclude: &Excludes,
    ) {
        let Some(top) = from.find_dir(path) else { return };
        let end = from.dir_end[top as usize];
        let fill = |raw: &mut RawDir, dir: u32| {
            raw.mtime_ns = from.dir_mtime[dir as usize];
            raw.date = from.dir_date[dir as usize];
            raw.kept = Some((source, from.files_in(dir)));
        };
        let id = self.ensure(path);
        fill(&mut self.0[id as usize], top);

        let mut current = path.as_os_str().as_bytes().to_vec();
        if current == b"/" {
            current.clear();
        }
        // New id and path length of every directory copied so far.
        let mut copied = vec![(0u32, 0usize); (end - top) as usize];
        copied[0] = (id, current.len());
        let mut dir = top + 1;
        while dir < end {
            let (parent, len) = copied[(from.dir_parent[dir as usize] - top) as usize];
            let name = from.dirs.get(dir as usize);
            current.truncate(len);
            current.push(b'/');
            current.extend_from_slice(name);
            if exclude.matches(Path::new(OsStr::from_bytes(&current))) {
                dir = from.dir_end[dir as usize];
                continue;
            }
            let id = self.add(parent, name);
            if areas.contains(&current) {
                dir = from.dir_end[dir as usize];
                continue;
            }
            fill(&mut self.0[id as usize], dir);
            copied[(dir - top) as usize] = (id, current.len());
            dir += 1;
        }
    }
}
