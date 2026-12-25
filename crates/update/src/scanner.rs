//! One area, scanned by a child process.
//!
//! The child writes to its standard output: a beat with a counter, and the top
//! part of the folder it is in, every half
//! second, then either an error or the finished index, with a warning ahead of
//! it if there is one. If the counter stands
//! still for too long, the drive counts as not responding.

use crate::Options;
use angrysearch_core::mounts::{self, MountKind};
use angrysearch_core::scan::{Place, ScanReport};
use angrysearch_core::{Config, Index, ScanOptions, config, scan};
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Debug)]
pub struct Job {
    pub path: PathBuf,
    pub stay_out: HashSet<PathBuf>,
    pub threads: usize,
    /// Read every directory again.
    pub full: bool,
    pub is_mount: bool,
    /// Not mounted yet: opening it does that.
    pub wake: bool,
    pub recheck_since: i64,
}

pub enum Outcome {
    /// With a word about folders that could not be read.
    Done(Box<Index>, Option<String>),
    /// Process id of a child that could not even be killed, or 0.
    Stalled(u32),
    Failed(String),
}

enum Event {
    /// Entries found, and a number that changes as long as there is progress.
    /// Then where the scan is, empty if not known.
    Beat(usize, usize, String),
    /// Scanning is over, what follows does not depend on the drive.
    Receiving,
    End(Outcome),
}

pub fn run(job: &Job, options: &Options, counter: &AtomicUsize, place: &Mutex<String>) -> Outcome {
    // This path keeps working if the program is upgraded meanwhile.
    let mut command = Command::new("/proc/self/exe");
    command.arg0("angrysearch-update").arg("--mountinfo").arg(&options.mountinfo);
    command.arg("--scan-area").arg(&job.path).arg("--threads").arg(job.threads.to_string());
    command.arg("--recheck-since").arg(job.recheck_since.to_string());
    for path in job.stay_out.iter().filter(|p| **p != job.path) {
        command.arg("--stay-out").arg(path);
    }
    if job.full {
        command.arg("--full");
    }
    if job.is_mount {
        command.arg("--is-mount");
    }
    if job.wake {
        command.arg("--wake");
    }
    // Its errors come through the pipe. An inherited stderr would be held open
    // by a hung child, and whoever reads ours would wait for it.
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(format!("could not start the scan: {e}")),
    };
    let stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = channel();
    std::thread::spawn(move || read_child(stdout, &tx));

    // The root holds the whole system, so a busy disk gets more patience.
    let give_up = options.give_up * if job.is_mount { 1 } else { 10 };
    let mut watching = true;
    let (mut last, mut since) = (None, Instant::now());
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(Event::Beat(found, pulse, at)) => {
                if !at.is_empty() {
                    *place.lock().unwrap() = at;
                }
                counter.store(found, Ordering::Relaxed);
                if last != Some(pulse) {
                    (last, since) = (Some(pulse), Instant::now());
                }
            }
            Ok(Event::Receiving) => watching = false,
            Ok(Event::End(outcome)) => {
                let _ = child.kill();
                let _ = child.wait();
                return outcome;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Outcome::Failed("the scan broke off".into()),
        }
        if watching && since.elapsed() >= give_up {
            let _ = child.kill();
            // A process stuck in the kernel stays, so do not wait for long.
            for _ in 0..20 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return Outcome::Stalled(0);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return Outcome::Stalled(child.id());
        }
    }
}

fn read_child(stdout: ChildStdout, tx: &Sender<Event>) {
    let mut input = BufReader::with_capacity(1 << 20, stdout);
    let mut line = String::new();
    let mut warning = None;
    let outcome = loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(n) if n > 0 => {}
            _ => break Outcome::Failed("the scan broke off".into()),
        }
        let (kind, rest) = line.trim_end().split_at(1);
        match kind {
            "b" => {
                let mut parts = rest.trim_start().splitn(3, ' ');
                let mut number = || parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let (found, pulse) = (number(), number());
                let beat = Event::Beat(found, pulse, parts.next().unwrap_or("").to_string());
                if tx.send(beat).is_err() {
                    return;
                }
            }
            "w" => warning = Some(rest.trim().to_string()),
            "e" => break Outcome::Failed(rest.trim().to_string()),
            _ => {
                let _ = tx.send(Event::Receiving);
                let mut data = Vec::new();
                let index = input.read_to_end(&mut data).and_then(|_| Index::from_bytes(&data));
                break match index {
                    Ok(index) => Outcome::Done(Box::new(index), warning),
                    Err(e) => Outcome::Failed(e.to_string()),
                };
            }
        }
    };
    let _ = tx.send(Event::End(outcome));
}

/// Whether the process is still there and still one of ours.
pub fn is_still_stuck(pid: u32) -> bool {
    pid != 0
        && std::fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|c| c.split(|b| *b == 0).any(|arg| arg == b"--scan-area"))
}

pub fn child(job: Job, options: &Options) {
    let found = Arc::new(AtomicUsize::new(0));
    let place = Arc::new(Place::default());
    let on_drive = Arc::new(AtomicBool::new(false));
    // Held while writing. True once the final answer starts.
    let ended = Arc::new(Mutex::new(false));
    {
        let (found, on_drive, ended) = (found.clone(), on_drive.clone(), ended.clone());
        let (place, area) = (place.clone(), job.path.clone());
        std::thread::spawn(move || {
            let mut own_work = 0;
            loop {
                let ended = ended.lock().unwrap();
                if *ended {
                    return;
                }
                let found = found.load(Ordering::Relaxed);
                // Loading and building do not wait for the drive.
                if !on_drive.load(Ordering::Relaxed) {
                    own_work += 1;
                }
                let at = top_part(&place.ask(), &area);
                let mut out = io::stdout().lock();
                if writeln!(out, "b {found} {} {at}", found + own_work).and_then(|()| out.flush()).is_err() {
                    // The parent is gone, so nobody wants the result.
                    std::process::exit(1);
                }
                drop((out, ended));
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
    let result = scan_area(&job, options, found, place, &on_drive);
    on_drive.store(false, Ordering::Relaxed);
    *ended.lock().unwrap() = true;
    let mut out = BufWriter::with_capacity(1 << 20, io::stdout().lock());
    let _ = match result {
        Ok((index, report)) => unreadable(&report)
            .map_or(Ok(()), |warning| writeln!(out, "w {warning}"))
            .and_then(|()| writeln!(out, "i"))
            .and_then(|()| index.write_to(&mut out)),
        Err(e) => writeln!(out, "e {}", e.to_string().replace('\n', " ")).and_then(|()| out.flush()),
    };
}

/// The first folders of `path`, at least one below the area's own. More would
/// only flicker.
fn top_part(path: &Path, area: &Path) -> String {
    let depth = (area.components().count() + 1).max(4);
    let top: PathBuf = path.components().take(depth).collect();
    let more = if path.components().count() > depth { "/…" } else { "" };
    let text = format!("{}{more}", top.display());
    text.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

/// Folders of other users are nothing to worry about, anything else is.
fn unreadable(report: &ScanReport) -> Option<String> {
    let mut errors = report.errors.iter().filter(|(_, e)| e.kind() != io::ErrorKind::PermissionDenied);
    let (path, error) = errors.next()?;
    let text = match errors.count() {
        0 => format!("could not read {}: {error}", path.display()),
        more => format!("could not read {} folders, the first is {}: {error}", more + 1, path.display()),
    };
    Some(text.replace('\n', " "))
}

fn scan_area(
    job: &Job,
    options: &Options,
    progress: Arc<AtomicUsize>,
    place: Arc<Place>,
    on_drive: &AtomicBool,
) -> io::Result<(Index, ScanReport)> {
    let config = Config::load(&config::config_path()?)?;
    let earlier = Index::load(&config::index_path()?).ok();
    // If the drive goes away, its empty mount point must not pass for it.
    let mounted = || -> io::Result<mounts::Mounts> {
        let mounts = mounts::read(&options.mountinfo)?;
        if job.is_mount && !matches!(mounts.get(&job.path), Some(MountKind::Local | MountKind::Network)) {
            return Err(io::Error::other("no longer mounted"));
        }
        Ok(mounts)
    };
    if job.wake {
        on_drive.store(true, Ordering::Relaxed);
        // What went wrong shows in the list of mounts, not in this answer.
        let _ = std::fs::read_dir(&job.path);
        mounted().map_err(|_| io::Error::other("could not be mounted"))?;
        on_drive.store(false, Ordering::Relaxed);
    }
    let scan_options = ScanOptions {
        exclude: config.exclude,
        mounts: mounted()?,
        include_network: false,
        stay_out: job.stay_out.clone(),
        threads: job.threads,
        progress,
        place,
        max_failures: job.is_mount.then_some(100),
        recheck_since: job.recheck_since,
        reread: job.full,
    };
    on_drive.store(true, Ordering::Relaxed);
    let result = scan(&job.path, &scan_options, earlier.as_ref())?;
    mounted()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_where_it_is() {
        let top = |path: &str, area: &str| top_part(Path::new(path), Path::new(area));
        assert_eq!(top("/home/me/music/a/b", "/"), "/home/me/music/…");
        assert_eq!(top("/home/me", "/"), "/home/me");
        assert_eq!(top("/mnt/nas/films/x", "/mnt/nas"), "/mnt/nas/films/…");
        assert_eq!(top("/srv/a/b/c/films/x", "/srv/a/b/c"), "/srv/a/b/c/films/…");
        assert_eq!(top("/a\nb", "/"), "/a\u{fffd}b");
        assert_eq!(top("", "/"), "");
    }
}
