//! What the terminal version and the window have in common: the state of a
//! search session, and the threads that do its slow work.

pub mod show;
mod work;

use angrysearch_core::areas;
use angrysearch_core::config::Opening;
use angrysearch_core::mounts::{self, MountKind, Mounts};
use angrysearch_core::{Access, Area, Config, Filter, Hits, Index, Kind, Order, Query, SearchBy, config};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::ops::Range;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use work::{SearchJob, Stamp};

/// Called from any thread. The front end passes the event on to its own and
/// hands it to `Session::handle` there.
pub type Out = Arc<dyn Fn(Event) + Send + Sync>;

pub enum Event {
    Found(Found),
    BadQuery(u64, String),
    Meta(Vec<u8>, Live),
    /// `None` if there is no usable index.
    Loaded(Option<Box<Index>>, Option<Stamp>),
    /// What went wrong, or empty.
    Updated(String),
    /// About hourly updates.
    Timer(Timer),
    TimerProblem(String),
    /// A file or folder was opened, and this program is to close after that.
    Opened,
    Note(String),
}

/// What is on the disk now, as far as that can be seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Live {
    There(Meta),
    Gone,
    /// In an encrypted folder that is locked, so there is no telling.
    Locked,
}

/// Fresh from the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub size: Option<u64>,
    pub date: i64,
}

/// What systemd knows about hourly updates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timer {
    pub installed: bool,
    pub on: bool,
    /// Also while the user is not logged in, as it should.
    pub always: bool,
    /// An update started by the timer is going on.
    pub running: bool,
    /// Unix times.
    pub last: Option<i64>,
    pub next: Option<i64>,
    /// The last run went wrong.
    pub failed: bool,
    /// How long the last update took, whoever started it.
    pub took: Option<Duration>,
    /// What last went wrong, and when.
    pub problems: Option<(i64, String)>,
}

pub struct Found {
    pub id: u64,
    pub index: Arc<Index>,
    pub hits: Hits,
    pub query: Query,
    /// The size of the biggest file found.
    pub largest: u64,
}

pub struct Row {
    pub kind: Kind,
    pub path: Vec<u8>,
    /// On a drive that is not there or does not answer.
    pub offline: bool,
    /// On a drive that would have to wake up to look at it.
    asleep: bool,
    pub gone: bool,
    /// In an encrypted folder that is locked.
    pub locked: bool,
    pub size: Option<u64>,
    pub date: Option<i64>,
}

/// How an update ended that was asked for here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Outcome {
    Done = 1,
    Problems = 2,
}

pub const HAD_PROBLEMS: &str = "Indexing had problems, F12 for more";

struct Ended {
    outcome: Outcome,
    at: Instant,
}

pub struct Session {
    pub config: Config,
    /// Which of the settings on opening things count.
    in_terminal: bool,
    index_file: PathBuf,
    out: Out,
    searcher: Sender<SearchJob>,
    stater: Sender<Vec<Vec<u8>>>,
    asked: Vec<Vec<u8>>,
    /// What was mounted at the last search. `None` if that is not known.
    pub mounts: Option<Mounts>,
    progress: Arc<Mutex<work::Progress>>,
    /// The index file last loaded, and whether one is being loaded.
    stamp: Option<Stamp>,
    loading: bool,
    pub updating: bool,
    ended: Option<Ended>,
    /// `None` until it is known.
    pub timer: Option<Timer>,
    pub timer_problem: String,
    /// When it was found at the start that hourly updates are off.
    pub notice: Option<Instant>,
    /// When the first index was made, if it is without some network drives.
    pub left_out: Option<Instant>,
    /// Nothing was indexed before.
    first: bool,
    /// What went wrong with the last update asked for here, and when.
    problems: Option<(i64, String)>,
    /// The front end should quit.
    pub closing: bool,
    /// The settings changed during an update, so another one has to follow.
    again: bool,
    pub index: Option<Arc<Index>>,
    pub found: Option<Found>,
    pub meta: HashMap<Vec<u8>, Live>,
    /// Shown in place of the number of results.
    pub note: String,
    text: String,
    by: SearchBy,
    /// The last one typed in, regex aside.
    typed_by: SearchBy,
    filter: Filter,
    pub order: Order,
    /// Id of the newest search; answers to older ones are dropped.
    pub search_id: u64,
}

/// The network drives mounted now.
pub fn network_drives() -> Vec<PathBuf> {
    let mounts = mounts::read(Path::new(mounts::MOUNTINFO)).unwrap_or_default();
    let mut drives: Vec<PathBuf> =
        mounts.into_iter().filter(|(_, kind)| *kind == MountKind::Network).map(|(path, _)| path).collect();
    drives.sort();
    drives
}

/// Those of them that are not indexed, though nobody excluded them.
pub fn left_out(config: &Config) -> Vec<PathBuf> {
    let mounts = mounts::read(Path::new(mounts::MOUNTINFO)).unwrap_or_default();
    let root = config.root.canonicalize().unwrap_or_else(|_| config.root.clone());
    areas::left_out(config, &root, &mounts)
}

impl Session {
    pub fn new(config: Config, index_file: PathBuf, out: Out) -> Session {
        Session {
            config,
            in_terminal: false,
            index_file,
            searcher: work::searcher(out.clone()),
            stater: work::stater(out.clone()),
            out,
            asked: Vec::new(),
            mounts: None,
            progress: Arc::default(),
            stamp: None,
            loading: false,
            updating: false,
            ended: None,
            timer: None,
            timer_problem: String::new(),
            notice: None,
            left_out: None,
            first: false,
            problems: None,
            closing: false,
            again: false,
            index: None,
            found: None,
            meta: HashMap::new(),
            note: String::new(),
            text: String::new(),
            by: SearchBy::Path,
            typed_by: SearchBy::Path,
            filter: Filter::All,
            order: Order::default(),
            search_id: 0,
        }
    }

    /// With the user's settings and index, which starts loading.
    pub fn open(out: Out, in_terminal: bool) -> io::Result<Session> {
        config::upgrade(&config::config_path()?);
        let config = Config::open()?;
        // Only a convenience, so it does not matter if it fails.
        let _ = config::create_defaults(&config::config_path()?);
        let mut session = Session::new(config, config::index_path()?, out);
        session.in_terminal = in_terminal;
        session.load();
        session.check_timer();
        Ok(session)
    }

    /// Returns whether the results are different ones now.
    pub fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Found(found) if found.id == self.search_id => {
                self.found = Some(found);
                self.meta.clear();
                self.asked.clear();
                return true;
            }
            Event::BadQuery(id, why) if id == self.search_id => self.note = why,
            Event::Found(_) | Event::BadQuery(..) => {}
            Event::Meta(path, meta) => {
                self.meta.insert(path, meta);
            }
            Event::Loaded(index, stamp) => {
                self.loading = false;
                self.stamp = stamp;
                match index {
                    Some(index) => {
                        self.index = Some(Arc::from(index));
                        self.search_again();
                    }
                    // The first start, or a file that is damaged or outdated.
                    None => {
                        self.first = true;
                        self.update();
                    }
                }
            }
            Event::Updated(problem) => {
                self.updating = false;
                // How long it took.
                work::check_timer(self.out.clone());
                if std::mem::take(&mut self.again) {
                    self.update();
                } else {
                    let outcome = if problem.is_empty() { Outcome::Done } else { Outcome::Problems };
                    self.ended = Some(Ended { outcome, at: Instant::now() });
                    self.check_index();
                    if std::mem::take(&mut self.first) && !left_out(&self.config).is_empty() {
                        self.left_out = Some(Instant::now());
                    }
                    if !problem.is_empty() {
                        self.problems = Some((show::now(), problem.replace("; ", "\n")));
                        self.note = problem;
                    }
                }
            }
            Event::Timer(timer) => {
                if self.timer.is_none() && timer.installed && !timer.on {
                    self.notice = Some(Instant::now());
                }
                self.timer = Some(timer);
            }
            Event::Opened => self.closing = true,
            Event::TimerProblem(problem) => {
                self.note.clone_from(&problem);
                self.timer_problem = problem;
            }
            Event::Note(note) => self.note = note,
        }
        false
    }

    /// Whether the files of a drive can be opened, as of the last search.
    pub fn access(&self, area: &Area, index: &Index) -> Access {
        Access::of(area, index.areas(), self.mounts.as_ref())
    }

    /// To be called every now and then: notices an index written by others.
    pub fn check_index(&mut self) {
        if !self.loading {
            let stamp = work::stamp(&self.index_file);
            if stamp.is_some() && stamp != self.stamp {
                self.load();
            }
        }
    }

    fn load(&mut self) {
        self.loading = true;
        work::load(self.index_file.clone(), self.out.clone());
    }

    pub fn search(&mut self, text: &str, by: SearchBy) {
        if by != SearchBy::Regex && text != self.text {
            self.typed_by = by;
        }
        (self.text, self.by) = (text.to_string(), by);
        self.note.clear();
        self.search_again();
    }

    pub fn start_by(&mut self, by: SearchBy) {
        (self.by, self.typed_by) = (by, by);
    }

    /// What to start with the next time. Never regex, and neither what was only
    /// passed on the way to it.
    pub fn next_start_by(&self) -> SearchBy {
        if self.by == SearchBy::Regex { self.typed_by } else { self.by }
    }

    /// Not remembered, as files missing after the next start would be puzzling.
    pub fn show_only(&mut self, filter: Filter) {
        self.filter = filter;
        self.search_again();
    }

    pub fn sort(&mut self, order: Order) {
        self.order = order;
        self.search_again();
    }

    fn search_again(&mut self) {
        let Some(index) = &self.index else { return };
        self.search_id += 1;
        // Reads a list of the kernel only, never a drive.
        self.mounts = mounts::read(Path::new(mounts::MOUNTINFO)).ok();
        let _ = self.searcher.send(SearchJob {
            id: self.search_id,
            index: index.clone(),
            text: self.text.clone(),
            by: self.by,
            filter: self.filter,
            order: self.order,
        });
    }

    /// Update the index, network drives included.
    pub fn update(&mut self) {
        self.start_update(false);
    }

    /// Delete the index and make a new one. Forgets what cannot be seen now.
    /// The old one stays in use here until there is something new.
    pub fn rebuild(&mut self) {
        self.start_update(true);
    }

    fn start_update(&mut self, rebuild: bool) {
        if !self.updating {
            self.updating = true;
            self.ended = None;
            self.note.clear();
            work::update(rebuild, self.progress.clone(), self.out.clone());
        }
    }

    /// Ask systemd again about hourly updates.
    pub fn check_timer(&self) {
        work::check_timer(self.out.clone());
    }

    pub fn set_hourly(&mut self, on: bool) {
        self.timer_problem.clear();
        work::set_timer(on, self.out.clone());
    }

    /// Some lines on hourly updates.
    pub fn timer_status(&self) -> String {
        let Some(timer) = &self.timer else { return String::new() };
        let mut text = show::timer(timer);
        if !self.timer_problem.is_empty() {
            text.push_str(&format!("\n{}", self.timer_problem));
        }
        if let Some((at, problems)) = self.problems() {
            text.push_str(&format!("\nLast problems, {}:\n{problems}", show::age(*at)));
        }
        text
    }

    /// Read the settings again, as they may have been edited by hand.
    pub fn reload_config(&mut self) -> io::Result<()> {
        self.config = Config::open()?;
        Ok(())
    }

    /// Save new settings, and update the index if they change what is in it.
    pub fn change_config(&mut self, new: Config) -> io::Result<()> {
        let same = self.check(&new)?;
        new.save(&config::config_path()?)?;
        self.use_config(new, same);
        Ok(())
    }

    /// The same for settings that were edited in the file. If something is wrong
    /// with them, those from before stay in use.
    pub fn take_edited_config(&mut self) -> io::Result<()> {
        let new = Config::open()?;
        let same = self.check(&new)?;
        self.use_config(new, same);
        Ok(())
    }

    /// Whether the same things are indexed as before.
    fn check(&self, new: &Config) -> io::Result<bool> {
        let old = &self.config;
        let same = (&old.root, &old.exclude, &old.network, old.include_network)
            == (&new.root, &new.exclude, &new.network, new.include_network);
        // Not if only the looks change, as the folder may be away for now.
        if !same && (!new.root.is_absolute() || !new.root.is_dir()) {
            return Err(io::Error::other(format!("there is no folder {}", new.root.display())));
        }
        if let Some(p) = new.network.iter().find(|p| !same && !p.is_absolute()) {
            return Err(io::Error::other(format!("network drives need a full path: {}", p.display())));
        }
        Ok(same)
    }

    fn use_config(&mut self, new: Config, same: bool) {
        self.config = new;
        if !same {
            self.again = self.updating;
            self.update();
        }
    }

    pub fn count(&self) -> usize {
        self.found.as_ref().map_or(0, |f| f.hits.len())
    }

    pub fn entry(&self, row: usize) -> Option<(Kind, Vec<u8>)> {
        let found = self.found.as_ref()?;
        let (kind, id) = found.hits.get(row)?;
        Some((kind, found.index.path(kind, id)))
    }

    pub fn row(&self, row: usize) -> Option<Row> {
        let Found { hits, index, .. } = self.found.as_ref()?;
        let (kind, id) = hits.get(row)?;
        let path = index.path(kind, id);
        let access = index.area_of(kind, id).map(|a| self.access(a, index));
        let live = self.meta.get(&path);
        let (size, date) = match live {
            Some(Live::There(m)) => (m.size, Some(m.date)),
            _ => (index.size(kind, id), index.date(kind, id)),
        };
        Some(Row {
            kind,
            offline: matches!(access, Some(Access::Offline(_))),
            asleep: access == Some(Access::Asleep),
            gone: live == Some(&Live::Gone),
            locked: live == Some(&Live::Locked),
            size,
            date,
            path,
        })
    }

    /// How big this is compared to the biggest file found, from 0 to 1.
    pub fn share(&self, size: Option<u64>) -> f32 {
        let largest = self.found.as_ref().map_or(0, |f| f.largest).max(1);
        (size.unwrap_or(0) as f64 / largest as f64).min(1.0) as f32
    }

    /// The row showing this path, if it is among the results.
    pub fn row_of(&self, kind: Kind, path: &[u8]) -> Option<usize> {
        let found = self.found.as_ref()?;
        let path = Path::new(OsStr::from_bytes(path));
        let id = match kind {
            Kind::Dir => found.index.find_dir(path),
            Kind::File => found.index.find_file(path),
        };
        found.hits.row_of(kind, id?)
    }

    pub fn highlights(&self, path: &[u8]) -> Vec<Range<usize>> {
        self.found.as_ref().map(|f| f.query.highlights(path)).unwrap_or_default()
    }

    /// Read size and date of the rows on screen from the disk.
    pub fn refresh(&mut self, rows: Range<usize>) {
        let missing: Vec<Vec<u8>> = rows
            .map_while(|row| self.row(row))
            // Asking a dead server would block the thread that asks.
            .filter(|row| !row.offline && !row.asleep && !self.meta.contains_key(&row.path))
            .map(|row| row.path)
            .collect();
        // While answers trickle in, the rest has already been asked for.
        if !missing.is_empty() && !missing.iter().all(|p| self.asked.contains(p)) {
            self.asked.clone_from(&missing);
            let _ = self.stater.send(missing);
        }
    }

    fn opening(&self) -> &Opening {
        if self.in_terminal { &self.config.terminal } else { &self.config.desktop }
    }

    pub fn open_file(&self, path: Vec<u8>) {
        let Opening { file_manager, close_on_open } = self.opening().clone();
        work::open(path, file_manager, close_on_open, self.out.clone());
    }

    /// Open the settings file in an editor.
    pub fn edit_config(&mut self) {
        match config::config_path() {
            Ok(file) => work::open(file.into_os_string().into_vec(), String::new(), false, self.out.clone()),
            Err(e) => self.note = e.to_string(),
        }
    }

    pub fn open_folder(&self, path: Vec<u8>) {
        let Opening { file_manager, close_on_open } = self.opening().clone();
        work::open_folder(path, file_manager, close_on_open, self.out.clone());
    }

    /// To be shown for a moment after an update: the age of the index stands out,
    /// or there is a message on problems.
    pub fn outcome(&self) -> Option<Outcome> {
        let recent = |e: &&Ended| match e.outcome {
            // Not with the age of the one before.
            Outcome::Done => !self.loading && e.at.elapsed() < Duration::from_secs(3),
            Outcome::Problems => e.at.elapsed() < Duration::from_secs(5),
        };
        self.ended.as_ref().filter(recent).map(|e| e.outcome)
    }

    /// The last thing that went wrong with an update, and when.
    pub fn problems(&self) -> Option<&(i64, String)> {
        self.problems.as_ref().or_else(|| self.timer.as_ref()?.problems.as_ref())
    }

    /// To be shown quietly behind the status, only for a moment at the start.
    pub fn notice(&self) -> Option<&'static str> {
        if self.left_out.is_some_and(|at| at.elapsed() < Duration::from_secs(10)) {
            return Some("network drives are left out, F12 to add");
        }
        let recent = self.notice.is_some_and(|at| at.elapsed() < Duration::from_secs(3));
        let off = self.timer.as_ref().is_some_and(|t| !t.on);
        (recent && off).then_some("hourly updates are off, F12 to turn on")
    }

    /// The number of results, or a message. How far an update is, too.
    pub fn status(&self) -> String {
        let results = if !self.note.is_empty() {
            show::clean(self.note.as_bytes())
        } else {
            self.found.as_ref().map(|f| show::thousands(f.hits.len())).unwrap_or_default()
        };
        if !self.updating {
            return results;
        }
        let now = self.progress.lock().unwrap().clone();
        // The number first, so that it does not jump about.
        let text = format!("indexing: {}  {}", show::thousands(now.found), show::clean(now.place.as_bytes()));
        let gap = if results.is_empty() { "" } else { "  |  " };
        format!("{results}{gap}{}", text.trim_end())
    }

    /// The index file and its size.
    pub fn index_file(&self) -> (&Path, Option<u64>) {
        (&self.index_file, std::fs::metadata(&self.index_file).ok().map(|m| m.len()))
    }

    /// The number of entries, the age of the index, and drives that are offline.
    pub fn index_status(&self) -> String {
        let Some(index) = &self.index else { return String::new() };
        let count = show::thousands(index.dir_count() + index.file_count());
        let mut text = format!("{count} {}", self.index_age());
        let offline = self.offline();
        if !offline.is_empty() {
            text.push_str(&format!("  |  {offline}"));
        }
        text
    }

    /// How old the index is, except while it is being updated.
    pub fn index_age(&self) -> String {
        let Some(index) = self.index.as_ref().filter(|_| !self.updating) else { return String::new() };
        // The root decides, because network drives are updated less often.
        let at = index.areas().iter().find(|a| !a.network).map_or(0, |a| a.scanned_at);
        format!("indexed {}", show::age(at))
    }

    /// The drives whose files cannot be opened.
    pub fn offline(&self) -> String {
        let Some(index) = &self.index else { return String::new() };
        let is_offline = |a: &&Area| matches!(self.access(a, index), Access::Offline(_));
        let offline = index.areas().iter().filter(is_offline);
        let offline: Vec<String> = offline.map(|a| show::clean(a.path.as_os_str().as_bytes())).collect();
        if offline.is_empty() { String::new() } else { format!("offline: {}", offline.join(" ")) }
    }
}
