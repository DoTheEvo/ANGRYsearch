//! Parallel directory walk. Symlinks are listed but never followed.
//!
//! Given an earlier index, only directories whose modification time changed are
//! read again. That time changes when an entry is added, removed or renamed, but
//! not when a file is written to, so recently modified files are checked too.
//! Nor does it change when a folder encrypted with fscrypt is unlocked, though
//! that changes every name in it, so there one name is compared.
//!
//! While such a folder is locked, what was known about it is kept.

use crate::fscrypt;
use crate::index::{Index, Kind, RawDir, RawFile};
use crate::mounts::{MountKind, Mounts};
use rustix::io::Errno;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Tells where a scan is, but only when asked, so that it costs nothing.
#[derive(Default, Debug)]
pub struct Place {
    wanted: AtomicBool,
    path: Mutex<PathBuf>,
}

impl Place {
    /// Where the scan was soon after this was called last, empty at first.
    pub fn ask(&self) -> PathBuf {
        let path = self.path.lock().unwrap().clone();
        self.wanted.store(true, Ordering::Relaxed);
        path
    }

    fn enter(&self, path: &Path) {
        if self.wanted.load(Ordering::Relaxed) && self.wanted.swap(false, Ordering::Relaxed) {
            *self.path.lock().unwrap() = path.to_path_buf();
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct ScanOptions {
    /// `name` skips every directory of that name, `parent/name` one with that
    /// parent, `/full/path` exactly that directory.
    pub exclude: Vec<String>,
    pub mounts: Mounts,
    pub include_network: bool,
    /// Directories to list without their contents.
    pub stay_out: HashSet<PathBuf>,
    /// 0 means one per CPU.
    pub threads: usize,
    /// Counts entries found so far, for showing progress.
    pub progress: Arc<AtomicUsize>,
    pub place: Arc<Place>,
    /// Give up once this many directories failed for reasons other than
    /// permissions, as happens when a server dies during the scan.
    pub max_failures: Option<usize>,
    /// In unchanged directories, check files modified after this Unix time.
    pub recheck_since: i64,
    /// Read unchanged directories too. The earlier index then only serves for
    /// those that cannot be read, and may have been made with other exclusions.
    pub reread: bool,
}

#[derive(Default, Debug)]
pub struct ScanReport {
    /// Directories that could not be read, or only in part.
    pub errors: Vec<(PathBuf, io::Error)>,
    /// Mount points listed without their contents.
    pub skipped_mounts: Vec<PathBuf>,
}

pub(crate) struct Excludes(Vec<Exclude>);

impl Excludes {
    pub fn new(list: &[String]) -> Excludes {
        Excludes(list.iter().filter_map(|s| Exclude::parse(s)).collect())
    }

    pub fn matches(&self, path: &Path) -> bool {
        self.0.iter().any(|e| e.matches(path))
    }
}

struct Exclude {
    absolute: bool,
    parts: Vec<Vec<u8>>,
}

impl Exclude {
    fn parse(s: &str) -> Option<Exclude> {
        let parts: Vec<_> = s.split('/').filter(|p| !p.is_empty()).map(|p| p.as_bytes().to_vec()).collect();
        (!parts.is_empty()).then(|| Exclude { absolute: s.starts_with('/'), parts })
    }

    fn matches(&self, path: &Path) -> bool {
        let mut have = path.as_os_str().as_bytes().rsplit(|b| *b == b'/').filter(|p| !p.is_empty());
        self.parts.iter().rev().all(|p| have.next() == Some(p.as_slice()))
            && (!self.absolute || have.next().is_none())
    }
}

/// What reading a file in a locked directory gives, used for the directory too.
const LOCKED: i32 = Errno::NOKEY.raw_os_error();

/// A subdirectory's name, and its id in the earlier index.
type Child = (Vec<u8>, Option<u32>);

struct Walk<'a> {
    opts: &'a ScanOptions,
    exclude: Excludes,
    earlier: Option<&'a Index>,
    now_ns: i64,
    next_id: AtomicU32,
    dirs: Mutex<Vec<RawDir>>,
    report: Mutex<ScanReport>,
    failures: AtomicUsize,
    aborted: AtomicBool,
}

impl Walk<'_> {
    fn new_id(&self) -> u32 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn enter<'s>(
        &'s self,
        scope: &rayon::Scope<'s>,
        path: PathBuf,
        mut raw: RawDir,
        old: Option<u32>,
        is_start: bool,
    ) {
        let skipped_mount = !is_start
            && match self.opts.mounts.get(&path) {
                Some(MountKind::Pseudo | MountKind::Asleep) => true,
                Some(MountKind::Network) => !self.opts.include_network,
                _ => false,
            };
        let stay_out = !is_start && self.opts.stay_out.contains(&path);
        if skipped_mount && !stay_out {
            self.report.lock().unwrap().skipped_mounts.push(path);
        } else if !stay_out && !self.aborted.load(Ordering::Relaxed) {
            self.opts.place.enter(&path);
            match self.list(&path, old, &mut raw) {
                Ok(children) => {
                    for (name, old) in children {
                        let child = path.join(OsStr::from_bytes(&name));
                        if self.exclude.matches(&child) {
                            continue;
                        }
                        let raw = RawDir::new(self.new_id(), raw.id, name);
                        scope.spawn(move |s| self.enter(s, child, raw, old, false));
                    }
                }
                Err(e) => self.failed(path, e, old, &mut raw),
            }
        }
        self.dirs.lock().unwrap().push(raw);
    }

    fn failed(&self, path: PathBuf, error: io::Error, old: Option<u32>, raw: &mut RawDir) {
        let date = raw.date;
        *raw = RawDir::new(raw.id, raw.parent, std::mem::take(&mut raw.name));
        if error.raw_os_error() == Some(LOCKED) {
            // Without a time, so it is read as soon as it is unlocked.
            if let (Some(old), Some(earlier)) = (old, self.earlier) {
                self.keep_subtree(earlier, old, raw);
            }
            raw.date = date;
            return;
        }
        match error.kind() {
            // Deleted since its parent was read.
            io::ErrorKind::NotFound => return,
            io::ErrorKind::PermissionDenied => {}
            _ => {
                // A read error is no proof that the files are gone.
                if let (Some(old), Some(earlier)) = (old, self.earlier) {
                    self.keep_subtree(earlier, old, raw);
                }
                let failures = self.failures.fetch_add(1, Ordering::Relaxed) + 1;
                if self.opts.max_failures.is_some_and(|max| failures >= max) {
                    self.aborted.store(true, Ordering::Relaxed);
                }
            }
        }
        self.report.lock().unwrap().errors.push((path, error));
    }

    fn keep_subtree(&self, earlier: &Index, top: u32, raw: &mut RawDir) {
        raw.kept = Some((0, earlier.files_in(top)));
        raw.date = earlier.dir_date[top as usize];
        let mut ids = vec![raw.id];
        let mut kept = Vec::new();
        for d in top + 1..earlier.dir_end[top as usize] {
            let parent = ids[(earlier.dir_parent[d as usize] - top) as usize];
            let mut copy = RawDir::new(self.new_id(), parent, earlier.dirs.get(d as usize).to_vec());
            copy.mtime_ns = if self.opts.reread { 0 } else { earlier.dir_mtime[d as usize] };
            copy.date = earlier.dir_date[d as usize];
            copy.kept = Some((0, earlier.files_in(d)));
            ids.push(copy.id);
            kept.push(copy);
        }
        self.dirs.lock().unwrap().extend(kept);
    }

    /// Whether an encrypted directory is as locked or unlocked as it was. That
    /// changes all names at once, so the first one will do.
    fn has_same_names(&self, path: &Path, old: u32, earlier: &Index) -> io::Result<bool> {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            // The index does not have these, so they tell nothing.
            if self.exclude.matches(&entry.path()) {
                continue;
            }
            let name = entry.file_name();
            let name = name.as_bytes();
            return Ok(earlier.files_in(old).any(|f| earlier.files.get(f as usize) == name)
                || earlier.child_dirs(old).any(|d| earlier.dirs.get(d as usize) == name));
        }
        Ok(earlier.files_in(old).is_empty() && earlier.child_dirs(old).next().is_none())
    }

    /// Fill in the files and return the subdirectories.
    fn list(&self, path: &Path, old: Option<u32>, raw: &mut RawDir) -> io::Result<Vec<Child>> {
        const BATCH: usize = 1024;
        let progress = &self.opts.progress;
        // Taken before listing, so a change during the scan is seen next time.
        let meta = std::fs::symlink_metadata(path)?;
        let mtime = meta.mtime().saturating_mul(1_000_000_000).saturating_add(meta.mtime_nsec());
        // Clocks are coarse, and a server's may differ: right after a change
        // another one could still get the same time.
        let settled = self.now_ns.saturating_sub(mtime) > 10_000_000_000;
        raw.mtime_ns = if settled { mtime } else { 0 };
        raw.date = details(&meta).1;

        let is_encrypted = fscrypt::is_encrypted(path);
        if is_encrypted && fscrypt::is_locked(path) {
            return Err(io::Error::from_raw_os_error(LOCKED));
        }
        let old = old.zip(self.earlier);
        if let Some((old, earlier)) = old
            && settled
            && !self.opts.reread
            && mtime != 0
            && earlier.dir_mtime[old as usize] == mtime
            && (!is_encrypted || self.has_same_names(path, old, earlier)?)
        {
            let files = earlier.files_in(old);
            let mut untouched = files.len() + 1;
            for f in files.clone() {
                let size = earlier.size(Kind::File, f);
                let date = earlier.file_date[f as usize];
                if size.is_some() && i64::from(date) < self.opts.recheck_since {
                    continue;
                }
                let file = path.join(OsStr::from_bytes(earlier.files.get(f as usize)));
                // If this fails, what was known is still the best guess.
                if let Ok(meta) = std::fs::symlink_metadata(file) {
                    let (new_size, new_date) = details(&meta);
                    if (new_size, new_date) != (size, date) {
                        raw.updates.push((f, new_size, new_date));
                    }
                }
                untouched -= 1;
                progress.fetch_add(1, Ordering::Relaxed);
            }
            progress.fetch_add(untouched, Ordering::Relaxed);
            raw.kept = Some((0, files));
            let children = earlier.child_dirs(old);
            return Ok(children.map(|c| (earlier.dirs.get(c as usize).to_vec(), Some(c))).collect());
        }

        let known: HashMap<&[u8], u32> = old
            .map(|(old, e)| e.child_dirs(old).map(|c| (e.dirs.get(c as usize), c)).collect())
            .unwrap_or_default();
        let mut children = Vec::new();
        let mut seen = 0;
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            seen += 1;
            if seen % BATCH == 0 {
                progress.fetch_add(BATCH, Ordering::Relaxed);
            }
            // A file that vanished meanwhile is not an error.
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().into_vec();
            if kind.is_dir() {
                let old = known.get(name.as_slice()).copied();
                children.push((name, old));
            } else {
                let (size, date) = match entry.metadata() {
                    Ok(meta) => details(&meta),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(_) => (None, 0),
                };
                raw.files.push(RawFile { name, size, date });
            }
        }
        progress.fetch_add(seen % BATCH + 1, Ordering::Relaxed);
        Ok(children)
    }
}

/// Size, and modification time as the index stores it.
fn details(meta: &Metadata) -> (Option<u64>, u32) {
    (Some(meta.len()), meta.mtime().clamp(0, u32::MAX.into()) as u32)
}

/// Index everything below `start`, which must be absolute. `earlier` must have
/// been made with the same exclusions, unless everything is read again.
pub fn scan(start: &Path, opts: &ScanOptions, earlier: Option<&Index>) -> io::Result<(Index, ScanReport)> {
    let start = start.canonicalize()?;
    // Fails early if the start itself cannot be read.
    if let Some(first) = std::fs::read_dir(&start)?.next() {
        first?;
    }

    // Parents of the start directory become entries too, so paths are complete.
    let mut above = Vec::new();
    let mut name = Vec::new();
    for part in start.as_os_str().as_bytes().split(|b| *b == b'/').filter(|p| !p.is_empty()) {
        let id = above.len() as u32;
        above.push(RawDir::new(id, id.saturating_sub(1), name));
        name = part.to_vec();
    }
    let id = above.len() as u32;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let walk = Walk {
        opts,
        exclude: Excludes::new(&opts.exclude),
        earlier,
        now_ns: now.as_nanos() as i64,
        next_id: AtomicU32::new(id + 1),
        dirs: Mutex::new(above),
        report: Mutex::default(),
        failures: AtomicUsize::new(0),
        aborted: AtomicBool::new(false),
    };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(opts.threads).build().map_err(io::Error::other)?;
    let old = earlier.and_then(|e| e.find_dir(&start));
    pool.scope(|s| walk.enter(s, start, RawDir::new(id, id.saturating_sub(1), name), old, true));

    let mut report = walk.report.into_inner().unwrap();
    if walk.aborted.into_inner() {
        let why = report.errors.pop().map_or(String::new(), |(p, e)| format!(", last {}: {e}", p.display()));
        return Err(io::Error::other(format!("too many read errors{why}")));
    }
    report.errors.sort_by(|a, b| a.0.cmp(&b.0));
    report.skipped_mounts.sort();
    let sources: Vec<&Index> = earlier.into_iter().collect();
    Ok((Index::build(walk.dirs.into_inner().unwrap(), &sources)?, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn notices_unlocked_folders() {
        let base = std::env::temp_dir().join(format!("angry-unlock-{}", std::process::id()));
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        // Different names, but no folder's time tells.
        let write = |names: [&str; 3]| {
            let _ = fs::remove_dir_all(&base);
            for top in ["ENCRYPTED", "plain"] {
                let (top, sub) = (base.join(top), base.join(top).join(names[0]));
                // Excluded, and must not pass for a change.
                fs::create_dir_all(top.join("skip")).unwrap();
                fs::create_dir(&sub).unwrap();
                fs::write(top.join(names[1]), "").unwrap();
                fs::write(sub.join(names[2]), "").unwrap();
                for dir in [&sub, &top] {
                    fs::File::open(dir).unwrap().set_modified(long_ago).unwrap();
                }
            }
        };
        let opts = ScanOptions { exclude: vec!["skip".into()], ..Default::default() };
        let has = |ix: &Index, path: &str| ix.find_file(&base.join(path)).is_some();
        let (locked, unlocked) = (["Xq1", "Zk2", "Bv3"], ["films", "list.txt", "dune.mkv"]);

        write(locked);
        let first = scan(&base, &opts, None).unwrap().0;
        assert!(has(&first, "ENCRYPTED/Xq1/Bv3"));
        write(unlocked);
        let second = scan(&base, &opts, Some(&first)).unwrap().0;
        assert!(has(&second, "ENCRYPTED/films/dune.mkv") && has(&second, "ENCRYPTED/list.txt"));
        assert!(!has(&second, "ENCRYPTED/Zk2") && !has(&second, "ENCRYPTED/Xq1/Bv3"));
        // Elsewhere the time is trusted, which is what makes updates fast.
        assert!(has(&second, "plain/Zk2"));

        write(locked);
        let third = scan(&base, &opts, Some(&second)).unwrap().0;
        assert!(has(&third, "ENCRYPTED/Zk2") && !has(&third, "ENCRYPTED/list.txt"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn keeps_what_is_known_of_locked_folders() {
        let base = std::env::temp_dir().join(format!("angry-locked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let secret = base.join("ENCRYPTED");
        let has = |ix: &Index, path: &str| ix.find_file(&base.join(path)).is_some();
        let lock = |on: bool| {
            let (from, to) = if on { ("films", "Xq1") } else { ("Xq1", "films") };
            fs::rename(secret.join(from), secret.join(to)).unwrap();
            if on { fs::write(base.join("LOCKED"), "") } else { fs::remove_file(base.join("LOCKED")) }
                .unwrap();
        };
        fs::create_dir_all(secret.join("films/old")).unwrap();
        fs::write(secret.join("films/old/dune.mkv"), "12345").unwrap();
        let opts = ScanOptions::default();
        let full = ScanOptions { reread: true, ..Default::default() };
        let mut index = scan(&base, &opts, None).unwrap().0;
        assert!(has(&index, "ENCRYPTED/films/old/dune.mkv"));

        // Time and again, and also when everything is read.
        lock(true);
        for opts in [&opts, &full, &opts] {
            fs::write(base.join("other"), "").unwrap();
            let (next, report) = scan(&base, opts, Some(&index)).unwrap();
            index = next;
            assert!(has(&index, "ENCRYPTED/films/old/dune.mkv") && has(&index, "other"));
            assert!(index.find_dir(&secret.join("Xq1")).is_none() && report.errors.is_empty());
        }
        let file = index.find_file(&secret.join("films/old/dune.mkv")).unwrap();
        assert_eq!(index.size(Kind::File, file), Some(5));

        // Unlocked, it is up to date again.
        lock(false);
        fs::write(secret.join("films/new.mkv"), "").unwrap();
        fs::remove_file(secret.join("films/old/dune.mkv")).unwrap();
        let index = scan(&base, &opts, Some(&index)).unwrap().0;
        assert!(has(&index, "ENCRYPTED/films/new.mkv") && !has(&index, "ENCRYPTED/films/old/dune.mkv"));

        // Never seen unlocked: the folder, but none of the scrambled names.
        lock(true);
        let index = scan(&base, &opts, None).unwrap().0;
        assert!(index.find_dir(&secret).is_some() && index.find_dir(&secret.join("Xq1")).is_none());
        fs::remove_dir_all(&base).unwrap();
    }
}
