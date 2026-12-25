//! Hourly updates: a systemd timer of the user, without root. It lingers, which
//! is what systemd calls running without a login.

use crate::config;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub const TIMER: &str = "angrysearch-update.timer";
pub const SERVICE: &str = "angrysearch-update.service";
/// In the state folder. How many milliseconds the last update took, as systemd forgets.
const DURATION_FILE: &str = "update-took";
/// What went wrong the last time that something did, one per line.
const PROBLEMS_FILE: &str = "update-problems";

fn uid() -> u32 {
    std::fs::metadata("/proc/self").map_or(0, |m| m.uid())
}

/// For the units of the user. Also where the login did not say how to reach
/// them, such as after `sudo -i`.
pub fn systemctl() -> Command {
    let mut command = Command::new("systemctl");
    command.arg("--user");
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        command.env("XDG_RUNTIME_DIR", format!("/run/user/{}", uid()));
    }
    command
}

fn run(command: &mut Command) -> Result<(), String> {
    match command.output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(format!("{}: {e}", command.get_program().display())),
    }
}

/// Whether the units of the user run without a login.
pub fn lingers() -> bool {
    let id = uid().to_string();
    // It fails for users who neither linger nor are logged in.
    let answer = Command::new("loginctl").args(["show-user", "-p", "Linger", &id]).output();
    answer.is_ok_and(|o| o.stdout.starts_with(b"Linger=yes"))
}

pub fn is_on() -> bool {
    run(systemctl().args(["is-enabled", TIMER])).is_ok()
}

/// Whether the package put it there. Works without reaching systemd.
pub fn is_installed() -> bool {
    Path::new("/usr/lib/systemd/user").join(TIMER).exists()
}

/// For `--hourly on` and `--hourly off`. Returns what to print.
pub fn command(when: &str) -> Result<String, String> {
    match when {
        "on" => switch(true)?,
        "off" => switch(false)?,
        _ => return Err("--hourly takes on or off".into()),
    }
    Ok(state())
}

pub fn state() -> String {
    let state = match is_on() {
        true if lingers() => "on",
        true => "on, stops at logout, to fix: angry --hourly on",
        false => "off",
    };
    format!("hourly updates: {state}")
}

pub fn switch(on: bool) -> Result<(), String> {
    let mut problem = None;
    if on && !lingers() {
        // For oneself this needs no password.
        match run(Command::new("loginctl").args(["enable-linger", &uid().to_string()])) {
            Ok(()) => wait_for_systemd(),
            // Without polkit only root may, as on many servers.
            Err(e) => {
                let user = std::env::var("USER").unwrap_or_else(|_| uid().to_string());
                problem = Some(format!(
                    "hourly updates stop when you log out: {e}. To fix: sudo loginctl enable-linger {user}"
                ));
            }
        }
    }
    let (action, word) = if on { ("enable", "on") } else { ("disable", "off") };
    match run(systemctl().args([action, "--now", TIMER])) {
        // Nothing to turn off, such as where there is no systemd.
        Err(_) if !on && !is_on() => {}
        result => result.map_err(|e| format!("could not turn {word} hourly updates: {e}"))?,
    }
    problem.map_or(Ok(()), Err)
}

/// Called by every update that went through, whoever started it.
pub fn remember_duration(took: Duration) -> io::Result<()> {
    remember(DURATION_FILE, &took.as_millis().to_string())
}

fn remember(name: &str, text: &str) -> io::Result<()> {
    let file = config::state_path(name)?;
    file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
    std::fs::write(file, format!("{text}\n"))
}

/// Called by every update that had some, whoever started it. Those of the time
/// before are replaced, but an update without any keeps them.
pub fn remember_problems(problems: &[String]) -> io::Result<()> {
    remember(PROBLEMS_FILE, &problems.join("\n"))
}

/// The last problems, and the Unix time they are from.
pub fn last_problems() -> Option<(i64, String)> {
    let file = config::state_path(PROBLEMS_FILE).ok()?;
    let text = std::fs::read_to_string(&file).ok()?;
    let at = std::fs::metadata(file).ok()?.mtime();
    Some((at, text.trim().to_string())).filter(|(_, text)| !text.is_empty())
}

/// How long the last update took, if there was one.
pub fn last_duration() -> Option<Duration> {
    let text = std::fs::read_to_string(config::state_path(DURATION_FILE).ok()?).ok()?;
    text.trim().parse().ok().map(Duration::from_millis)
}

/// The one of the user may only be starting because of the lingering.
fn wait_for_systemd() {
    for _ in 0..50 {
        if run(systemctl().args(["show", "-p", "Version"])).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
