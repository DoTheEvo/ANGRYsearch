//! Everything that may take time runs on threads here and reports back with a
//! an `Event`, so typing never waits.

use crate::{Event, Found, Live, Meta, Out, Timer};
use angrysearch_core::timer;
use angrysearch_core::{Filter, Index, Order, Query, SearchBy, fscrypt};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct SearchJob {
    pub id: u64,
    pub index: Arc<Index>,
    pub text: String,
    pub by: SearchBy,
    pub filter: Filter,
    pub order: Order,
}

/// Wait for a job, then skip to the newest one queued.
fn newest<T>(rx: &Receiver<T>) -> Option<T> {
    let first = rx.recv().ok()?;
    Some(rx.try_iter().last().unwrap_or(first))
}

pub fn searcher(out: Out) -> Sender<SearchJob> {
    let (tx, rx) = channel::<SearchJob>();
    std::thread::spawn(move || {
        while let Some(job) = newest(&rx) {
            let query = Query::new(&job.text, job.by);
            let index = job.index.clone();
            let msg = match query {
                Ok(query) => {
                    let mut hits = query.run(&job.index);
                    hits.keep_only(&job.index, job.filter);
                    // Before sorting, while the ids are in the order of the index.
                    let largest = hits.largest(&job.index);
                    hits.sort(&job.index, job.order);
                    Event::Found(Found { id: job.id, index: job.index, hits, query, largest })
                }
                Err(e) => Event::BadQuery(job.id, e.to_string().lines().last().unwrap_or("").to_string()),
            };
            out(msg);
            // Ready for the first letter, without delaying what is shown at the start.
            index.folded();
        }
    });
    tx
}

/// Size and date come straight from the disk, for visible rows only. A hung
/// network drive can stall this thread but not the interface.
pub fn stater(out: Out) -> Sender<Vec<Vec<u8>>> {
    let (tx, rx) = channel::<Vec<Vec<u8>>>();
    std::thread::spawn(move || {
        while let Some(paths) = newest(&rx) {
            for path in paths {
                let file = Path::new(OsStr::from_bytes(&path));
                let live = match std::fs::symlink_metadata(file) {
                    Ok(m) => Live::There(Meta { size: (!m.is_dir()).then_some(m.len()), date: m.mtime() }),
                    Err(_) if fscrypt::is_behind_lock(file) => Live::Locked,
                    Err(_) => Live::Gone,
                };
                out(Event::Meta(path, live));
            }
        }
    });
    tx
}

/// Tells whether the index file was replaced.
pub type Stamp = (u64, i64, i64);

pub fn stamp(file: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.ino(), m.mtime(), m.mtime_nsec()))
}

pub fn load(file: PathBuf, out: Out) {
    std::thread::spawn(move || {
        // Taken first: if the file is replaced meanwhile, it is loaded again.
        let stamp = stamp(&file);
        out(Event::Loaded(Index::load(&file).ok().map(Box::new), stamp));
    });
}

/// How far an update got.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub found: usize,
    /// The top part of the folder being read, empty if not known.
    pub place: String,
}

impl Progress {
    fn parse(line: &str) -> Option<Progress> {
        let (found, place) = line.split_once(' ').unwrap_or((line, ""));
        Some(Progress { found: found.parse().ok()?, place: place.to_string() })
    }
}

/// Run `angrysearch-update`, which is installed next to this program. It goes
/// on if the front end is closed.
pub fn update(rebuild: bool, progress: Arc<Mutex<Progress>>, out: Out) {
    *progress.lock().unwrap() = Progress::default();
    std::thread::spawn(move || {
        out(Event::Updated(run_update(rebuild, &progress).err().unwrap_or_default()));
    });
}

fn run_update(rebuild: bool, progress: &Mutex<Progress>) -> Result<(), String> {
    let program = std::env::current_exe()
        .map(|p| p.with_file_name("angrysearch-update"))
        .ok()
        .filter(|p| p.exists())
        .unwrap_or_else(|| "angrysearch-update".into());
    let mut child = Command::new(program)
        .args(["--progress", if rebuild { "--rebuild" } else { "--all" }])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("could not run angrysearch-update: {e}"))?;
    let mut errors = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    for line in BufReader::new(child.stdout.take().expect("stdout is piped")).lines() {
        if let Some(now) = line.ok().and_then(|l| Progress::parse(&l)) {
            *progress.lock().unwrap() = now;
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let errors = errors.join().unwrap_or_default();
    problem(&errors, status.success()).map_or(Ok(()), Err)
}

/// One line for what an update complained about. If it failed, the last line
/// says why. If not, every complaint counts, the later ones being worse.
fn problem(errors: &str, success: bool) -> Option<String> {
    const NAME: &str = "angrysearch-update: ";
    if !success {
        let last = errors.lines().last().map(|l| l.trim_start_matches(NAME));
        return Some(last.unwrap_or("the update broke off").to_string());
    }
    let lines: Vec<&str> = errors.lines().rev().filter_map(|l| l.strip_prefix(NAME)).collect();
    (!lines.is_empty()).then(|| lines.join("; "))
}

/// Reports what systemd says about hourly updates.
pub fn check_timer(out: Out) {
    std::thread::spawn(move || out(Event::Timer(read_timer())));
}

fn read_timer() -> Timer {
    let names = "LoadState,UnitFileState,ActiveState,Result,LastTriggerUSec,NextElapseUSecRealtime,\
                 ExecMainExitTimestamp";
    let args = ["show", "--timestamp=unix", "-p", names, timer::TIMER, timer::SERVICE];
    let answer = timer::systemctl().args(args).output().map(|o| o.stdout).unwrap_or_default();
    let state = parse_timer(&String::from_utf8_lossy(&answer));
    Timer {
        // Systemd cannot say so before it runs for this user, as after sudo.
        installed: state.installed || timer::is_installed(),
        always: state.on && timer::lingers(),
        took: timer::last_duration(),
        problems: timer::last_problems(),
        ..state
    }
}

fn parse_timer(answer: &str) -> Timer {
    // One block for each unit, in the order asked for.
    let mut blocks = answer.split("\n\n");
    let mut block = || -> HashMap<&str, &str> {
        blocks.next().unwrap_or("").lines().filter_map(|l| l.split_once('=')).collect()
    };
    let (timer, service) = (block(), block());
    let time = |from: &HashMap<&str, &str>, key| -> Option<i64> {
        from.get(key)?.strip_prefix('@')?.parse().ok().filter(|t| *t > 0)
    };
    let ended = time(&service, "ExecMainExitTimestamp");
    Timer {
        installed: timer.get("LoadState") == Some(&"loaded"),
        on: timer.get("UnitFileState") == Some(&"enabled") && timer.get("ActiveState") == Some(&"active"),
        running: matches!(service.get("ActiveState"), Some(&("activating" | "active"))),
        // The service is forgotten at logout, but not when the timer ran.
        last: ended.or_else(|| time(&timer, "LastTriggerUSec")),
        failed: ended.is_some() && service.get("Result").is_some_and(|r| *r != "success"),
        next: time(&timer, "NextElapseUSecRealtime"),
        always: false,
        took: None,
        problems: None,
    }
}

pub fn set_timer(on: bool, out: Out) {
    std::thread::spawn(move || match timer::switch(on) {
        Err(problem) => out(Event::TimerProblem(problem)),
        Ok(()) => {
            out(Event::Timer(read_timer()));
            out(Event::Note(format!("hourly updates are {}", if on { "on" } else { "off" })));
        }
    });
}

/// Runs apart from this program, so it survives closing the terminal.
fn spawn(program: &str, args: &[&OsStr]) -> std::io::Result<Child> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}

/// A program and its options, with quotes around those that have spaces. The
/// path of a program may have some too, and needs no quotes on its own.
fn command_line(text: &str) -> Vec<String> {
    if Path::new(text).is_absolute() && Path::new(text).is_file() {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let (mut word, mut quote) = (None::<String>, None);
    for c in text.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                // Also if there is nothing between them.
                word.get_or_insert_default();
            }
            (None, _) if c.is_whitespace() => out.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

fn run_opener(command: &str, path: &Path, tell: bool, out: &Out) {
    let words = command_line(command);
    let Some((program, options)) = words.split_first() else { return };
    let args: Vec<&OsStr> = options.iter().map(OsStr::new).chain([path.as_os_str()]).collect();
    let note = match spawn(program, &args).and_then(|child| wait(child, tell, out)) {
        Ok(true) => return,
        Ok(false) => format!("{program} could not open {}", path.display()),
        // Its own words sound as if the file was missing.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!("{program} is not installed"),
        Err(e) => format!("{program}: {e}"),
    };
    out(Event::Note(note));
}

/// Whether it went well. With `tell`, reports success as soon as it is likely:
/// without a desktop, xdg-open lasts as long as the program it starts.
fn wait(mut child: Child, tell: bool, out: &Out) -> std::io::Result<bool> {
    let started = Instant::now();
    while tell && started.elapsed() < Duration::from_millis(500) {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                out(Event::Opened);
            }
            return Ok(status.success());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if tell {
        out(Event::Opened);
    }
    Ok(child.wait()?.success())
}

/// With `tell`, `Event::Opened` follows if it works. The file manager is for
/// folders, and empty for the default.
pub fn open(path: Vec<u8>, file_manager: String, tell: bool, out: Out) {
    std::thread::spawn(move || {
        let path = PathBuf::from(OsStr::from_bytes(&path));
        if path.symlink_metadata().is_err() {
            let why = if fscrypt::is_behind_lock(&path) { "locked by fscrypt" } else { "no longer there" };
            out(Event::Note(format!("{why}: {}", path.display())));
            return;
        }
        let own = !file_manager.trim().is_empty() && path.is_dir();
        run_opener(if own { &file_manager } else { "xdg-open" }, &path, tell, &out);
    });
}

/// Show an entry in the file manager, selected if the file manager can.
/// `tell` as for `open`.
pub fn open_folder(path: Vec<u8>, file_manager: String, tell: bool, out: Out) {
    std::thread::spawn(move || {
        let path = PathBuf::from(OsStr::from_bytes(&path));
        let folder = path.parent().unwrap_or(&path);
        if !file_manager.trim().is_empty() {
            return run_opener(&file_manager, folder, tell, &out);
        }
        if path.symlink_metadata().is_ok() {
            let items = format!("array:string:{}", file_uri(&path));
            let args = [
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
                &items,
                "string:",
            ];
            if spawn("dbus-send", &args.map(OsStr::new)).and_then(|mut c| c.wait()).is_ok_and(|s| s.success())
            {
                if tell {
                    out(Event::Opened);
                }
                return;
            }
        }
        run_opener("xdg-open", folder, tell, &out);
    });
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for b in path.as_os_str().as_bytes() {
        match b {
            // A comma would split dbus-send's array, so it is encoded too.
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(*b as char)
            }
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_systemd_says() {
        let failed = "LoadState=loaded\nActiveState=active\nUnitFileState=enabled\n\
            NextElapseUSecRealtime=@1798074208\nLastTriggerUSec=@1798070615\nResult=success\n\n\
            LoadState=loaded\nActiveState=failed\nUnitFileState=static\nResult=exit-code\n\
            ExecMainExitTimestamp=@1798070616\n";
        let t = parse_timer(failed);
        assert!(t.installed && t.on && t.failed && !t.running);
        assert_eq!((t.last, t.next), (Some(1798070616), Some(1798074208)));
        // After a new login only the timer knows about the last run.
        let t = parse_timer(&failed.replace("ExecMainExitTimestamp=@1798070616", "ExecMainExitTimestamp="));
        assert!(!t.failed);
        assert_eq!(t.last, Some(1798070615));
        assert!(parse_timer(&failed.replace("=failed", "=activating")).running);
        assert_eq!(parse_timer("LoadState=not-found\nActiveState=inactive\n"), Timer::default());
        assert_eq!(parse_timer(""), Timer::default());
    }

    #[test]
    fn reads_progress() {
        let is = |found, place: &str| Some(Progress { found, place: place.into() });
        assert_eq!(Progress::parse("1200 /mnt/my nas/…"), is(1200, "/mnt/my nas/…"));
        assert_eq!(Progress::parse("7"), is(7, ""));
        assert_eq!(Progress::parse("else"), None);
    }

    #[test]
    fn sums_up_what_went_wrong() {
        let two = "angrysearch-update: /mnt/a: not responding\nangrysearch-update: /mnt/b: failed\n";
        assert_eq!(problem(two, true).unwrap(), "/mnt/b: failed; /mnt/a: not responding");
        assert_eq!(problem(two, false).unwrap(), "/mnt/b: failed");
        assert_eq!(problem("", true), None);
        assert_eq!(problem("", false).unwrap(), "the update broke off");
    }

    #[test]
    fn splits_commands() {
        assert_eq!(command_line("dolphin"), ["dolphin"]);
        assert_eq!(command_line(" doublecmd --client  -T "), ["doublecmd", "--client", "-T"]);
        assert_eq!(command_line("'/opt/my fm/fm' --name=\"a b\" \"\""), ["/opt/my fm/fm", "--name=a b", ""]);
        assert!(command_line("  ").is_empty());
        let program = std::env::temp_dir().join(format!("angry fm {}", std::process::id()));
        std::fs::write(&program, "").unwrap();
        assert_eq!(command_line(program.to_str().unwrap()), [program.to_str().unwrap()]);
        std::fs::remove_file(program).unwrap();
    }

    #[test]
    fn encodes_uris() {
        assert_eq!(file_uri(Path::new("/a b/č,1.txt")), "file:///a%20b/%C4%8D%2C1.txt");
    }
}
