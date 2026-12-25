//! Brings the index up to date. Meant for a timer, and started by the front
//! ends too.
//!
//! Every area is scanned by a child process, because a thread waiting for a
//! dead server can neither be interrupted nor abandoned safely. This process
//! itself never touches the areas.

mod scanner;

use angrysearch_core::areas::{self, Mode};
use angrysearch_core::mounts::{self, MountKind, Mounts};
use angrysearch_core::{Access, Area, Config, Index, State, config, timer};
use scanner::{Job, Outcome};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE: &str = "\
usage: angrysearch-update [options]

Updates the index: local disks always, network drives once a day.

  --local            local disks only
  --all              network drives too, even if not due; wakes automounts
  --rebuild          delete the index, scan everything again; forgets locked
                     folders and missing drives
  --background       go easy on local disks, for timers
  --give-up <secs>   when a drive counts as dead (default 60)
  --status           list indexed drives
  --hourly <on|off>  hourly updates, even when logged out
  --forget <path>    drop a drive that is gone for good
  --progress         print entries found and current place";

type Res<T> = Result<T, Box<dyn Error>>;

#[derive(Clone)]
pub struct Options {
    mode: Mode,
    /// Start over, without what is known.
    rebuild: bool,
    background: bool,
    progress: bool,
    give_up: Duration,
    /// For tests.
    mountinfo: PathBuf,
}

enum Command {
    Update,
    Status,
    Hourly(String),
    Forget(PathBuf),
    Help,
    Scan(Job),
}

fn main() {
    let result = parse(std::env::args_os().skip(1)).and_then(|(command, options)| match command {
        Command::Update => update(&options),
        Command::Status => status(&options),
        Command::Hourly(when) => timer::command(&when).map(|text| say(&text)).map_err(Into::into),
        Command::Forget(path) => forget(&path, &options),
        Command::Help => {
            say(USAGE);
            Ok(())
        }
        Command::Scan(job) => {
            scanner::child(job, &options);
            Ok(())
        }
    });
    if let Err(e) = result {
        complain(&e.to_string());
        std::process::exit(1);
    }
}

/// The front end may have quit, so failing to print must not end the update.
fn say(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// What went wrong in this update.
static PROBLEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn complain(text: &str) {
    PROBLEMS.lock().unwrap().push(text.replace('\n', " "));
    let _ = writeln!(std::io::stderr(), "angrysearch-update: {text}");
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Res<(Command, Options)> {
    let mut options = Options {
        mode: Mode::Scheduled,
        rebuild: false,
        background: false,
        progress: false,
        give_up: Duration::from_secs(60),
        mountinfo: mounts::MOUNTINFO.into(),
    };
    let mut command = Command::Update;
    while let Some(arg) = args.next() {
        let name = arg.to_string_lossy().into_owned();
        let mut value = || args.next().ok_or_else(|| format!("{name} needs a value"));
        match name.as_str() {
            "--local" => options.mode = Mode::Local,
            "--all" => options.mode = Mode::All,
            "--rebuild" => (options.rebuild, options.mode) = (true, Mode::All),
            "--background" => options.background = true,
            "--progress" => options.progress = true,
            "--give-up" => {
                let secs: u64 = value()?.to_string_lossy().parse()?;
                options.give_up = Duration::from_secs(secs.max(1));
            }
            "--hourly" => command = Command::Hourly(value()?.to_string_lossy().into()),
            "--status" => command = Command::Status,
            "--forget" => command = Command::Forget(value()?.into()),
            "--help" | "-h" => command = Command::Help,
            "--mountinfo" => options.mountinfo = value()?.into(),
            // The rest is how this program calls itself.
            "--scan-area" => command = Command::Scan(Job { path: value()?.into(), ..Job::default() }),
            "--stay-out" if let Command::Scan(job) = &mut command => {
                job.stay_out.insert(value()?.into());
            }
            "--threads" if let Command::Scan(job) = &mut command => {
                job.threads = value()?.to_string_lossy().parse()?;
            }
            "--recheck-since" if let Command::Scan(job) = &mut command => {
                job.recheck_since = value()?.to_string_lossy().parse()?;
            }
            "--is-mount" if let Command::Scan(job) = &mut command => job.is_mount = true,
            "--wake" if let Command::Scan(job) = &mut command => job.wake = true,
            "--full" if let Command::Scan(job) = &mut command => job.full = true,
            _ => return Err(format!("unknown option {name}\n\n{USAGE}").into()),
        }
    }
    Ok((command, options))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Held until the process ends. `None` if another update is running.
fn lock(index_file: &Path) -> Res<Option<File>> {
    let dir = index_file.parent().ok_or("the index has no folder")?;
    fs::create_dir_all(dir)?;
    let file = File::options().create(true).truncate(false).write(true).open(dir.join("lock"))?;
    match file.try_lock() {
        Ok(()) => {
            // Left behind if the computer or an update went down while saving.
            for entry in fs::read_dir(dir)?.flatten() {
                if entry.file_name().to_string_lossy().starts_with("index.tmp") {
                    let _ = fs::remove_file(entry.path());
                }
            }
            Ok(Some(file))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// A damaged or missing index just means starting over.
fn load(index_file: &Path) -> Index {
    Index::load(index_file).unwrap_or_else(|_| Index::empty())
}

/// What the sleeping drives will be, as far as that can be told.
fn asleep(config: &Config, mounts: &Mounts, old: &[Area]) -> Mounts {
    let kind = |path: &PathBuf| {
        mounts::kind_asleep(path).or_else(|| match old.iter().find(|a| a.path == *path) {
            Some(area) if !area.network => Some(MountKind::Local),
            Some(_) => Some(MountKind::Network),
            None => config.wants_network(path).then_some(MountKind::Network),
        })
    };
    let asleep = mounts.iter().filter(|(_, k)| **k == MountKind::Asleep);
    asleep.filter_map(|(path, _)| Some((path.clone(), kind(path)?))).collect()
}

fn update(options: &Options) -> Res<()> {
    let config = Config::open()?;
    let index_file = config::index_path()?;
    let Some(_lock) = lock(&index_file)? else {
        if options.background {
            // Nothing is wrong: the other one does the same work.
            say("another update is already running");
            return Ok(());
        }
        return Err("another update is already running".into());
    };
    let result = update_locked(options, &config, &index_file);
    let mut problems = PROBLEMS.lock().unwrap().clone();
    if let Err(e) = &result
        && problems.is_empty()
    {
        problems.push(e.to_string());
    }
    if !problems.is_empty() {
        // They are printed too, so no reason to fail.
        let _ = timer::remember_problems(&problems);
    }
    result
}

fn update_locked(options: &Options, config: &Config, index_file: &Path) -> Res<()> {
    let began = Instant::now();
    let root = config.root.canonicalize().map_err(|e| format!("{}: {e}", config.root.display()))?;
    let mut mounts = mounts::read(&options.mountinfo)?;
    // Only now, as nothing stands in the way of making a new one.
    if options.rebuild {
        match fs::remove_file(index_file) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    let mut index = load(index_file);
    let left_out = areas::left_out(config, &root, &mounts);
    // Not from a timer, which would keep the drives from ever sleeping.
    let asleep = match options.mode {
        Mode::All if !options.background => asleep(config, &mounts, index.areas()),
        _ => Mounts::new(),
    };
    mounts.extend(asleep.clone());
    let mut areas = areas::plan(config, &root, &mounts, index.areas());
    // Once is enough, as they may be left out on purpose.
    // Front ends tell it in their own way.
    if index.areas().is_empty() && !options.rebuild && !options.progress && !left_out.is_empty() {
        let names: Vec<String> = left_out.iter().map(|p| p.display().to_string()).collect();
        say(&format!("network drives are left out: {}. Add them in the settings", names.join(", ")));
    }
    let fingerprint = config.fingerprint();

    let stay_out: HashSet<PathBuf> = areas.iter().map(|a| a.path.clone()).collect();

    let counters: Vec<Arc<AtomicUsize>> = areas.iter().map(|_| Arc::default()).collect();
    // Where each scan is, empty if none is running.
    let places: Vec<Arc<Mutex<String>>> = areas.iter().map(|_| Arc::default()).collect();
    let (tx, rx) = channel();
    let mut running = 0;
    for (i, area) in areas.iter_mut().enumerate() {
        if !areas::is_due(area, options.mode, fingerprint, now()) {
            continue;
        }
        if scanner::is_still_stuck(area.stuck_pid) {
            area.state = State::Stalled;
            complain(&format!("{}: an earlier scan still hangs", area.path.display()));
            continue;
        }
        let job = Job {
            path: area.path.clone(),
            stay_out: stay_out.clone(),
            // Network scans mostly wait, so many can wait at once.
            threads: match (area.network, options.background) {
                (true, _) => 16,
                (false, true) => 2,
                (false, false) => 0,
            },
            full: areas::needs_full_scan(area, fingerprint, now()),
            is_mount: area.path != root,
            wake: asleep.contains_key(&area.path),
            recheck_since: areas::recheck_since(area),
        };
        let (tx, options, counter) = (tx.clone(), options.clone(), counters[i].clone());
        let place = places[i].clone();
        // Until it says more, for example while a drive wakes up.
        *place.lock().unwrap() = area.path.display().to_string().replace('\n', " ");
        std::thread::spawn(move || {
            let started = now();
            let outcome = scanner::run(&job, &options, &counter, &place);
            let _ = tx.send((i, job, started, outcome));
        });
        running += 1;
    }

    // Each finished area is saved without waiting for slower ones, but those
    // that finish together are saved together.
    let mut unsaved = true;
    let mut fresh = HashMap::new();
    let mut root_error = None;
    while running > 0 || unsaved {
        if running > 0 {
            let wait = Duration::from_millis(if fresh.is_empty() { 200 } else { 1000 });
            match rx.recv_timeout(wait) {
                Ok((i, job, started, outcome)) => {
                    running -= 1;
                    places[i].lock().unwrap().clear();
                    let area: &mut Area = &mut areas[i];
                    area.stuck_pid = 0;
                    match outcome {
                        Outcome::Done(index, warning) => {
                            if let Some(warning) = warning {
                                complain(&warning);
                            }
                            area.state = State::Ok;
                            area.scanned_at = started;
                            area.fingerprint = fingerprint;
                            if job.full {
                                area.full_at = started;
                            }
                            fresh.insert(job.path, *index);
                        }
                        Outcome::Stalled(pid) => {
                            area.state = State::Stalled;
                            area.stuck_pid = pid;
                            complain(&format!("{}: not responding", job.path.display()));
                        }
                        Outcome::Failed(why) => {
                            area.state = State::Failed;
                            complain(&format!("{}: {why}", job.path.display()));
                            if !job.is_mount {
                                root_error = Some(why);
                            }
                        }
                    }
                    unsaved = true;
                    if running > 0 {
                        continue;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if options.progress {
                        let total: usize = counters.iter().map(|c| c.load(Ordering::Relaxed)).sum();
                        // One at a time, the first until it is done.
                        let mut places = places.iter().map(|p| p.lock().unwrap().clone());
                        let place = places.find(|p| !p.is_empty()).unwrap_or_default();
                        say(format!("{total} {place}").trim_end());
                    }
                    if fresh.is_empty() {
                        continue;
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        index = areas::merge(&index, areas.clone(), &fresh, config)?;
        index.save(index_file)?;
        fresh.clear();
        unsaved = false;
    }
    match root_error {
        Some(why) => Err(format!("could not update {}: {why}", root.display()).into()),
        None => {
            // Only something to look at, so no reason to fail.
            let _ = timer::remember_duration(began.elapsed());
            Ok(())
        }
    }
}

fn status(options: &Options) -> Res<()> {
    let index = Index::load(&config::index_path()?)?;
    let mounts = mounts::read(&options.mountinfo).ok();
    say(&format!("{} folders, {} files", index.dir_count(), index.file_count()));
    for (a, (_, files)) in index.areas().iter().zip(index.area_counts()) {
        let state = Access::of(a, index.areas(), mounts.as_ref()).text();
        let kind = if a.network { "network" } else { "local" };
        let age = match a.scanned_at {
            0 => "never".into(),
            at => format!("{} min ago", (now() - at).max(0) / 60),
        };
        say(&format!("{state:<15}{kind:<9}{age:<14}{files:>10} files  {}", a.path.display()));
    }
    say(&timer::state());
    if let Some((at, problems)) = timer::last_problems() {
        say(&format!("last problems, {} min ago:", (now() - at).max(0) / 60));
        problems.lines().for_each(|line| say(&format!("  {line}")));
    }
    Ok(())
}

fn forget(path: &Path, options: &Options) -> Res<()> {
    let config = Config::open()?;
    let index_file = config::index_path()?;
    let Some(_lock) = lock(&index_file)? else {
        return Err("another update is running, try again later".into());
    };
    let index = Index::load(&index_file)?;
    let mut areas = index.areas().to_vec();
    let Some(at) = areas.iter().position(|a| a.path == path && a.path != config.root) else {
        return Err(format!("{} is not a drive in the index, see --status", path.display()).into());
    };
    if mounts::read(&options.mountinfo)?.contains_key(path) {
        return Err(format!("{} is mounted, use `exclude` in the settings instead", path.display()).into());
    }
    areas.remove(at);
    areas::merge(&index, areas, &HashMap::new(), &config)?.save(&index_file)?;
    say(&format!("dropped {}", path.display()));
    Ok(())
}
