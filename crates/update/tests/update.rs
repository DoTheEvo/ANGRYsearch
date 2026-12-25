//! Runs the real program on made-up trees, with a made-up list of mounts.

use angrysearch_core::{Index, Kind, Query, State};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct World {
    base: PathBuf,
    root: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

impl World {
    fn new(name: &str) -> World {
        let base = std::env::temp_dir().join(format!("angry-update-{}-{name}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let w = World { root: base.join("root"), base };
        for d in ["home/docs", "nas/films/HANGS", "nas/films/BREAKS/deep", "share"] {
            fs::create_dir_all(w.root.join(d)).unwrap();
        }
        for f in [
            "home/docs/letter",
            "nas/films/dune.mkv",
            "nas/films/HANGS/h1",
            "nas/films/BREAKS/b1",
            "nas/films/BREAKS/deep/b2",
            "share/shared",
        ] {
            w.write(f);
        }
        w.config("");
        w.mount(&["nas", "share"]);
        w
    }

    fn write(&self, file: &str) {
        fs::write(self.root.join(file), "").unwrap();
    }

    fn config(&self, exclude: &str) {
        let dir = self.base.join("config/angrysearch");
        fs::create_dir_all(&dir).unwrap();
        let root = self.root.display();
        let text = format!("[index]\nroot = \"{root}\"\nnetwork = [\"{root}\"]\nexclude = [{exclude}]\n");
        fs::write(dir.join("angrysearch.toml"), text).unwrap();
    }

    fn mount(&self, names: &[&str]) {
        let line = |n: &&str| format!("30 1 0:30 / {}/{n} rw - nfs4 server:/ rw\n", self.root.display());
        let text = "1 0 0:1 / / rw - ext4 /dev/a rw\n".to_string();
        fs::write(self.base.join("mounts"), text + &names.iter().map(line).collect::<String>()).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_angrysearch-update"));
        c.env("XDG_CONFIG_HOME", self.base.join("config")).env("XDG_CACHE_HOME", self.base.join("cache"));
        c.env("XDG_STATE_HOME", self.base.join("state"));
        c.arg("--mountinfo").arg(self.base.join("mounts")).args(args);
        c
    }

    /// Simulate a broken server, see shim.c.
    fn broken(&self, args: &[&str]) -> Command {
        let lib = self.base.join("shim.so");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/shim.c");
        let built = Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&lib).arg(source).status();
        assert!(built.unwrap().success());
        let mut c = self.command(args);
        c.env("LD_PRELOAD", lib).env("SHIM", "1");
        c
    }

    fn run(&self, args: &[&str]) {
        succeeded(self.command(args).output().unwrap());
    }

    fn index(&self) -> Index {
        Index::load(&self.base.join("cache/angrysearch/index")).unwrap()
    }

    fn files(&self) -> Vec<String> {
        let ix = self.index();
        let hits = Query::words(&format!("\"{}/\"", self.root.display())).unwrap().run(&ix);
        let show = |id: &u32| {
            let path = ix.path(Kind::File, *id);
            let path = Path::new(OsStr::from_bytes(&path)).strip_prefix(&self.root).unwrap().to_path_buf();
            path.display().to_string()
        };
        hits.files.iter().map(show).collect()
    }

    fn state(&self, name: &str) -> State {
        self.index().areas().iter().find(|a| a.path == self.root.join(name)).expect("area").state
    }
}

fn succeeded(o: Output) -> String {
    let errors = String::from_utf8(o.stderr).unwrap();
    assert!(o.status.success(), "{errors}");
    errors
}

const ALL: [&str; 6] = [
    "home/docs/letter",
    "nas/films/dune.mkv",
    "nas/films/BREAKS/b1",
    "nas/films/BREAKS/deep/b2",
    "nas/films/HANGS/h1",
    "share/shared",
];

#[test]
fn missing_drives_keep_their_files() {
    let w = World::new("missing");
    w.run(&[]);
    assert_eq!(w.files(), ALL);
    assert_eq!(w.state("nas"), State::Ok);
    let took = fs::read_to_string(w.base.join("state/angrysearch/update-took")).unwrap();
    assert!(took.trim().parse::<u64>().unwrap() < 60_000);

    // Unmounted: the mount point is empty, then gone altogether.
    w.mount(&["share"]);
    fs::rename(w.root.join("nas"), w.base.join("aside")).unwrap();
    fs::create_dir(w.root.join("nas")).unwrap();
    w.write("home/new");
    for _ in 0..2 {
        w.run(&[]);
        let mut expected = vec!["home/new"];
        expected.extend(ALL);
        assert_eq!(w.files(), expected);
        assert_eq!(w.state("nas"), State::Missing);
        let _ = fs::remove_dir(w.root.join("nas"));
    }

    // Back again. Not due yet, so a new file shows up only when asked for.
    fs::rename(w.base.join("aside"), w.root.join("nas")).unwrap();
    w.mount(&["nas", "share"]);
    w.write("nas/films/new.mkv");
    w.run(&[]);
    assert_eq!(w.state("nas"), State::Ok);
    assert!(!w.files().contains(&"nas/films/new.mkv".to_string()));
    w.run(&["--all"]);
    assert!(w.files().contains(&"nas/films/new.mkv".to_string()));
}

#[test]
fn hung_drive_does_not_hold_up_others() {
    let w = World::new("hung");
    w.run(&["--all"]);
    w.write("home/new");
    w.write("share/new");
    let started = Instant::now();
    let errors = succeeded(w.broken(&["--all", "--give-up", "2"]).output().unwrap());
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(errors.contains("nas: not responding"), "{errors}");
    let kept = || fs::read_to_string(w.base.join("state/angrysearch/update-problems")).unwrap();
    assert!(kept().contains("nas: not responding"), "{}", kept());
    let status = String::from_utf8(w.command(&["--status"]).output().unwrap().stdout).unwrap();
    assert!(status.contains("last problems, 0 min ago:\n  ") && status.contains("nas: not"), "{status}");
    assert_eq!((w.state("nas"), w.state("share")), (State::Stalled, State::Ok));
    let files = w.files();
    assert!(
        ALL.iter().chain(&["home/new", "share/new"]).all(|f| files.contains(&f.to_string())),
        "{files:?}"
    );
    // It is tried again without waiting for the next day.
    w.run(&[]);
    assert_eq!(w.state("nas"), State::Ok);
}

#[test]
fn finished_areas_are_saved_before_slow_ones() {
    let w = World::new("early");
    let mut child = w.broken(&["--all", "--give-up", "8"]).spawn().unwrap();
    let started = Instant::now();
    let file = w.base.join("cache/angrysearch/index");
    while !file.exists() && started.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(child.try_wait().unwrap().is_none(), "should still wait for the hung drive");
    assert!(w.files().contains(&"home/docs/letter".to_string()));

    let second = w.command(&[]).output().unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("already running"));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn read_errors_keep_what_was_known() {
    let w = World::new("errors");
    w.run(&["--all"]);
    w.write("nas/films/new.mkv");
    // Both changed, so they have to be read again.
    w.write("nas/films/BREAKS/b3");
    fs::remove_dir_all(w.root.join("nas/films/HANGS")).unwrap();
    let errors = succeeded(w.broken(&["--all"]).output().unwrap());
    assert!(errors.contains("could not read") && errors.contains("films/BREAKS: Input/output"), "{errors}");
    let files = w.files();
    let has = |f: &str| files.contains(&f.to_string());
    assert!(has("nas/films/new.mkv") && has("nas/films/BREAKS/b1") && has("nas/films/BREAKS/deep/b2"));
    assert!(!has("nas/films/BREAKS/b3") && !has("nas/films/HANGS/h1"));
    w.run(&["--all"]);
    assert!(w.files().contains(&"nas/films/BREAKS/b3".to_string()));
}

#[test]
fn forgets_drives() {
    let w = World::new("forget");
    w.run(&[]);
    let nas = w.root.join("nas");
    let forget = ["--forget", nas.to_str().unwrap()];
    let mounted = w.command(&forget).output().unwrap();
    assert!(String::from_utf8_lossy(&mounted.stderr).contains("is mounted"));
    fs::remove_dir_all(&nas).unwrap();
    w.mount(&["share"]);
    w.run(&forget);
    assert_eq!(w.files(), ["home/docs/letter", "share/shared"]);
    w.run(&[]);
    assert_eq!(w.files(), ["home/docs/letter", "share/shared"]);
    assert_eq!(w.index().areas().len(), 2);
}

#[test]
fn changed_exclusions_apply_everywhere() {
    let w = World::new("exclude");
    w.run(&[]);
    w.config("\"films\", \"docs\"");
    w.run(&["--local"]);
    assert_eq!(w.files(), ["share/shared"]);
    w.config("");
    w.run(&[]);
    assert_eq!(w.files(), ALL);
}

#[test]
fn growing_downloads_get_their_size() {
    let w = World::new("growing");
    let (file, dir) = (w.root.join("home/docs/letter"), w.root.join("home/docs"));
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
    let settle = || fs::File::open(&dir).unwrap().set_modified(long_ago).unwrap();
    let size = || {
        let ix = w.index();
        ix.size(Kind::File, ix.find_file(&file).unwrap())
    };
    settle();
    w.run(&[]);
    assert_eq!(size(), Some(0));
    // The folder's time stays the same, which is what a download looks like.
    fs::write(&file, "grown").unwrap();
    w.run(&["--local"]);
    assert_eq!(size(), Some(5));
}

#[test]
fn says_which_network_drives_are_left_out() {
    let w = World::new("leftout");
    let config = w.base.join("config/angrysearch/angrysearch.toml");
    let write = |network: &str| {
        fs::write(&config, format!("[index]\nroot = \"{}\"\nnetwork = [{network}]\n", w.root.display()))
            .unwrap();
    };
    let said = |args: &[&str]| {
        let out = w.command(args).output().unwrap();
        assert!(out.status.success());
        // It is not a problem.
        assert!(out.stderr.is_empty() && !w.base.join("state/angrysearch/update-problems").exists());
        String::from_utf8(out.stdout).unwrap()
    };
    let (nas, share) = (w.root.join("nas"), w.root.join("share"));
    write("");
    let text = said(&["--all"]);
    assert!(text.contains(&format!("left out: {}, {}.", nas.display(), share.display())), "{text}");
    assert!(w.index().find_file(&nas.join("films/dune.mkv")).is_none());
    // Not again, as that may be on purpose.
    assert_eq!(said(&["--all"]), "");
    write(&format!("{nas:?}, {share:?}"));
    assert_eq!(said(&["--all"]), "");
    assert!(w.index().find_file(&nas.join("films/dune.mkv")).is_some());
}

#[test]
fn counts_files_per_drive() {
    let w = World::new("counts");
    w.run(&["--all"]);
    let out = w.command(&["--status"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    for (files, path) in [(1, "root"), (4, "root/nas"), (1, "root/share")] {
        let end = format!(" {files} files  {}", w.base.join(path).display());
        assert!(text.lines().any(|l| l.ends_with(&end)), "{text}");
    }
}

#[test]
fn switches_hourly_updates() {
    let w = World::new("hourly");
    let bin = w.base.join("bin");
    fs::create_dir(&bin).unwrap();
    // The real ones must stay as they are.
    let script = |name: &str, text: &str| {
        let text = format!("#!/bin/sh\ncd '{}'\n{text}", w.base.display());
        fs::write(bin.join(name), text).unwrap();
        fs::set_permissions(bin.join(name), PermissionsExt::from_mode(0o755)).unwrap();
    };
    script(
        "systemctl",
        "case $2 in is-enabled) [ -e on ];; enable) touch on;; disable) rm on;; show) ;; *) exit 9;; esac",
    );
    script(
        "loginctl",
        "[ $1 != show-user ] || { [ ! -e stays ] || echo Linger=yes; exit; }\n\
         [ \"$1 $2\" = \"enable-linger $(id -u)\" ] || exit 9\n[ ! -e refuse ] || { echo refused >&2; exit 1; }\ntouch stays",
    );
    let hourly = |when: &str| {
        let mut c = w.command(&["--hourly", when]);
        c.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
        let o = c.output().unwrap();
        let text = if o.status.success() { o.stdout } else { o.stderr };
        String::from_utf8(text).unwrap().trim().to_string()
    };
    // On all the same if it cannot go on after logging out, and it says so.
    fs::write(w.base.join("refuse"), "").unwrap();
    assert!(hourly("on").contains("log out: refused. To fix: sudo loginctl enable-linger "));
    assert!(w.base.join("on").exists());
    fs::remove_file(w.base.join("refuse")).unwrap();
    assert_eq!(hourly("on"), "hourly updates: on");
    assert_eq!(hourly("off"), "hourly updates: off");
    assert!(hourly("daily").contains("takes on or off"));
    // Nor is it a problem to turn off what is not there.
    fs::remove_file(bin.join("systemctl")).unwrap();
    script("systemctl", "exit 1");
    assert_eq!(hourly("off"), "hourly updates: off");
}

#[test]
fn background_update_steps_aside() {
    let w = World::new("aside");
    w.run(&[]);
    let lock = fs::File::options().write(true).open(w.base.join("cache/angrysearch/lock")).unwrap();
    lock.lock().unwrap();
    assert!(w.command(&["--background"]).output().unwrap().status.success());
    assert!(!w.command(&["--all"]).output().unwrap().status.success());
}

#[test]
fn asking_for_an_update_wakes_drives() {
    let w = World::new("asleep");
    let nas = w.root.join("nas");
    let mounts = w.base.join("mounts");
    let awake = fs::read_to_string(&mounts).unwrap();
    let line = format!("29 1 0:29 / {} rw - autofs systemd-1 rw,timeout=900,direct\n", nas.display());
    // The trigger comes first, and the drive on top of it is not there yet.
    let trigger = awake.replacen("30 1", &format!("{line}30 1"), 1);
    let asleep: String =
        trigger.lines().filter(|l| !l.contains("nas rw - nfs4")).map(|l| format!("{l}\n")).collect();
    let spare = w.base.join("awake");
    let sleep = || {
        fs::write(&mounts, &asleep).unwrap();
        fs::write(&spare, &trigger).unwrap();
    };
    let run = |args: &[&str]| {
        let mut c = w.broken(args);
        c.env_remove("SHIM").env("WAKE", &nas).env("WAKE_FROM", &spare).env("WAKE_TO", &mounts);
        succeeded(c.output().unwrap())
    };

    // The timer lets it sleep.
    sleep();
    for args in [&["--background"][..], &["--background", "--all"], &["--local"]] {
        run(args);
        assert_eq!(w.files(), ["home/docs/letter", "share/shared"]);
        assert!(spare.exists());
    }
    assert_eq!(run(&["--all"]), "");
    assert_eq!(w.files(), ALL);
    assert_eq!(w.state("nas"), State::Ok);

    // It does not wake up: say so, and keep its files.
    sleep();
    let errors = succeeded(w.command(&["--all"]).output().unwrap());
    assert!(errors.contains("nas: could not be mounted"), "{errors}");
    assert_eq!(w.files(), ALL);
    assert_eq!(w.state("nas"), State::Failed);

    // Not chosen in the settings, so none of our business.
    let config = format!("[index]\nroot = \"{}\"\nnetwork = []\n", w.root.display());
    fs::write(w.base.join("config/angrysearch/angrysearch.toml"), config).unwrap();
    run(&["--all"]);
    assert!(spare.exists());
}

#[test]
fn tells_where_it_is() {
    let w = World::new("where");
    let out = w.broken(&["--all", "--progress", "--give-up", "2"]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    // The other drives are done, so this is the one everybody waits for.
    let last = text.lines().last().unwrap();
    let (found, place) = last.split_once(' ').expect(last);
    assert!(found.parse::<usize>().unwrap() > 0, "{last}");
    assert!(Path::new(place).starts_with(w.root.join("nas")), "{last}");
}

#[test]
fn rebuilds_from_scratch() {
    let w = World::new("rebuild");
    w.run(&[]);
    // Forgotten only when starting over.
    w.mount(&["share"]);
    fs::remove_dir_all(w.root.join("nas")).unwrap();
    w.run(&["--all"]);
    assert_eq!(w.files(), ALL);
    // The old one stays if there cannot be a new one.
    let lock = fs::File::options().write(true).open(w.base.join("cache/angrysearch/lock")).unwrap();
    lock.lock().unwrap();
    assert!(!w.command(&["--rebuild"]).output().unwrap().status.success());
    drop(lock);
    let away = w.base.join("away");
    fs::rename(&w.root, &away).unwrap();
    assert!(!w.command(&["--rebuild"]).output().unwrap().status.success());
    fs::rename(&away, &w.root).unwrap();
    assert_eq!(w.files(), ALL);

    w.run(&["--rebuild"]);
    assert_eq!(w.files(), ["home/docs/letter", "share/shared"]);
    assert!(w.index().areas().iter().all(|a| !a.path.ends_with("nas")));
    // Also without one to begin with.
    fs::remove_file(w.base.join("cache/angrysearch/index")).unwrap();
    w.run(&["--rebuild"]);
    assert_eq!(w.files(), ["home/docs/letter", "share/shared"]);
}
