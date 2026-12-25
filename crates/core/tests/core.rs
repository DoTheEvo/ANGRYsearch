use angrysearch_core::areas::{Mode, is_due, needs_full_scan, plan};
use angrysearch_core::index::{RawDir, RawFile};
use angrysearch_core::mounts::{MountKind, Mounts};
use angrysearch_core::{
    Access, Area, Config, Filter, Index, Kind, Order, Query, ScanOptions, SearchBy, SortBy, State,
    fold::fold, scan,
};
use std::ffi::OsStr;
use std::fs;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("angry-test-{}-{name}", std::process::id()));
        fs::create_dir(&p).unwrap();
        Tmp(p.canonicalize().unwrap())
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn file(name: &str) -> RawFile {
    RawFile { name: name.into(), size: Some(1), date: 1 }
}

fn dir(id: u32, parent: u32, name: &str, files: &[&str]) -> RawDir {
    let files = files.iter().map(|f| file(f)).collect();
    RawDir { mtime_ns: 7, date: 7, files, ..RawDir::new(id, parent, name.into()) }
}

fn sample() -> Index {
    Index::build(
        vec![
            dir(0, 0, "", &["swapfile"]),
            dir(1, 0, "home", &[]),
            dir(2, 1, "x", &["whiplash.mkv", "Ôko.txt", "a b.txt"]),
            dir(3, 0, "etc", &["pacman.conf"]),
            dir(4, 2, "books", &["dune.epub", "-odd"]),
            dir(5, 2, "books-old", &["Dune.pdf"]),
        ],
        &[],
    )
    .unwrap()
}

fn paths(ix: &Index, q: &Query) -> Vec<String> {
    let h = q.run(ix);
    let d = h.dirs.iter().map(|i| ix.path(Kind::Dir, *i));
    let f = h.files.iter().map(|i| ix.path(Kind::File, *i));
    d.chain(f).map(|p| String::from_utf8_lossy(&p).into_owned()).collect()
}

fn find(ix: &Index, q: &str) -> Vec<String> {
    paths(ix, &Query::words(q).unwrap())
}

#[test]
fn searches_full_paths() {
    let ix = sample();
    assert_eq!(find(&ix, "home lash"), ["/home/x/whiplash.mkv"]);
    assert_eq!(find(&ix, "LASH home"), ["/home/x/whiplash.mkv"]);
    assert_eq!(find(&ix, "oko"), ["/home/x/Ôko.txt"]);
    assert_eq!(find(&ix, "\"a b\""), ["/home/x/a b.txt"]);
    assert_eq!(find(&ix, "dune -old"), ["/home/x/books/dune.epub"]);
    assert_eq!(find(&ix, "x/books/d"), ["/home/x/books/dune.epub"]);
    assert_eq!(find(&ix, "/etc"), ["/etc", "/etc/pacman.conf"]);
    assert_eq!(find(&ix, "/swap"), ["/swapfile"]);
    assert!(find(&ix, "nothing-here").is_empty());
    assert_eq!(find(&ix, "").len(), ix.dir_count() + ix.file_count());
    assert_eq!(find(&ix, "home -"), find(&ix, "home"));
}

#[test]
fn folders_come_first_sorted_by_path() {
    assert_eq!(
        find(&sample(), "books"),
        [
            "/home/x/books",
            "/home/x/books-old",
            "/home/x/books/-odd",
            "/home/x/books/dune.epub",
            "/home/x/books-old/Dune.pdf",
        ]
    );
}

#[test]
fn regex_looks_at_names_only() {
    let ix = sample();
    assert_eq!(paths(&ix, &Query::regex(r"^dune\.").unwrap()).len(), 2);
    assert!(paths(&ix, &Query::regex("home/x").unwrap()).is_empty());
    assert!(Query::regex("(").is_err());
}

#[test]
fn limits_word_count() {
    assert!(Query::words(&"a ".repeat(32)).is_ok());
    assert!(Query::words(&"a ".repeat(33)).is_err());
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 32) as usize % n
    }

    fn text(&mut self, letters: &[&str], max: usize) -> String {
        (0..=self.below(max)).map(|_| letters[self.below(letters.len())]).collect()
    }
}

/// Compare with a search that builds each full path and looks inside it.
#[test]
fn agrees_with_naive_search() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut total_hits = 0;
    for _ in 0..30 {
        let names = ["a", "b", "B", "é", "-", " "];
        let mut raw = vec![dir(0, 0, "", &[])];
        for id in 1..200 {
            let parent = rng.below(id as usize) as u32;
            let mut d = dir(id, parent, &format!("{}{id}", rng.text(&names, 3)), &[]);
            d.files = (0..rng.below(200)).map(|n| file(&format!("{}{n}", rng.text(&names, 4)))).collect();
            raw.push(d);
        }
        let ix = Index::build(raw, &[]).unwrap();
        let folded = |kind, i| String::from_utf8(fold(&ix.path(kind, i))).unwrap();
        let mut dir_paths: Vec<String> = (0..ix.dir_count() as u32).map(|i| folded(Kind::Dir, i)).collect();
        dir_paths[0].clear(); // the root has no name, so nothing matches it
        let file_paths: Vec<String> = (0..ix.file_count() as u32).map(|i| folded(Kind::File, i)).collect();
        for _ in 0..60 {
            let words: Vec<(bool, String)> = (0..=rng.below(3))
                .map(|_| (rng.below(4) == 0, rng.text(&["a", "b", "E", "/", "1", "2", " "], 3)))
                .collect();
            let query: Vec<String> =
                words.iter().map(|(neg, w)| format!("{}\"{w}\"", if *neg { "-" } else { "" })).collect();
            let naive = |paths: &[String], dirs: bool| -> Vec<u32> {
                // On its own it is about folders, not about the path.
                let alone = |w: &str| w.len() > 1 && w.trim_matches('/').is_empty();
                let all_in_name = words.iter().any(|(neg, w)| !neg && alone(w));
                let has = |p: &String, w: &str| {
                    let word = w.to_lowercase();
                    let (front, back) = (word.starts_with("//"), word.ends_with("//"));
                    let bare = if front { word.trim_start_matches('/') } else { &word };
                    let bare = if back { bare.trim_end_matches('/') } else { bare };
                    let one = |at: bool| if at { "/" } else { "" };
                    if w == "/" {
                        dirs
                    } else if bare.contains('/') {
                        // Two slashes are about the name, unless there is more of a path.
                        p.contains(&format!("{}{bare}{}", one(front), one(back)))
                    } else if front || back || all_in_name {
                        p.rsplit('/').next().unwrap().contains(bare)
                    } else {
                        p.contains(bare)
                    }
                };
                let hit = |p: &String| {
                    let typed = |w: &str| w.len() < 2 || !w.trim_matches('/').is_empty();
                    words.iter().filter(|(_, w)| typed(w)).all(|(neg, w)| has(p, w) != *neg)
                };
                (0..).zip(paths).filter(|(_, p)| hit(p)).map(|(i, _)| i).collect()
            };
            let hits = Query::words(&query.join(" ")).unwrap().run(&ix);
            assert_eq!(hits.dirs, naive(&dir_paths, true), "dirs for {query:?}");
            assert_eq!(hits.files, naive(&file_paths, false), "files for {query:?}");
            total_hits += hits.len();
        }
    }
    assert!(total_hits > 10_000, "test barely matched anything: {total_hits}");
}

#[test]
fn scans_a_real_tree() {
    let t = Tmp::new("scan");
    for d in ["a/pkg", "b/pkg", "node_modules/x", "locked", "keep"] {
        fs::create_dir_all(t.0.join(d)).unwrap();
    }
    for f in ["a/pkg/one", "b/pkg/two", "node_modules/x/three", "keep/four"] {
        fs::write(t.0.join(f), "").unwrap();
    }
    let odd = t.0.join("keep").join(OsStr::from_bytes(b"bad\xff.txt"));
    fs::write(&odd, "").unwrap();
    std::os::unix::fs::symlink(&t.0, t.0.join("keep/loop")).unwrap();
    fs::set_permissions(t.0.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();

    let opts = ScanOptions {
        exclude: vec!["node_modules".into(), "a/pkg".into(), format!("{}/b", t.0.display())],
        ..Default::default()
    };
    let (ix, report) = scan(&t.0, &opts, None).unwrap();
    let readable = fs::read_dir(t.0.join("locked")).is_ok(); // true when run as root
    fs::set_permissions(t.0.join("locked"), fs::Permissions::from_mode(0o700)).unwrap();

    let base = format!("{}/", t.0.display());
    let found: Vec<String> =
        find(&ix, &format!("\"{base}\"")).iter().map(|p| p[base.len()..].to_string()).collect();
    assert_eq!(found, ["a", "keep", "locked", "keep/bad\u{fffd}.txt", "keep/four", "keep/loop"]);
    assert_eq!(report.errors.len(), usize::from(!readable));

    let hit = Query::words(".txt bad").unwrap().run(&ix).files[0];
    assert_eq!(Path::new(OsStr::from_bytes(&ix.path(Kind::File, hit))), odd);
}

#[test]
fn saves_and_loads() {
    let t = Tmp::new("store");
    let file = t.0.join("index");
    let ix = sample();
    ix.save(&file).unwrap();
    ix.save(&file).unwrap();
    assert_eq!(Index::load(&file).unwrap(), ix);
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1);

    let good = fs::read(&file).unwrap();
    for cut in 0..good.len() {
        fs::write(&file, &good[..cut]).unwrap();
        assert!(Index::load(&file).is_err(), "cut at {cut}");
        let mut bad = good.clone();
        bad[cut] ^= 0x10;
        fs::write(&file, &bad).unwrap();
        assert!(Index::load(&file).is_err(), "flipped at {cut}");
    }
}

#[test]
fn highlights_original_bytes() {
    let marked = |q: &Query, path: &str| -> Vec<String> {
        q.highlights(path.as_bytes()).into_iter().map(|r| path[r].to_string()).collect()
    };
    let words = |q: &str| Query::words(q).unwrap();
    assert_eq!(marked(&words("oko -x"), "/x/Ôkó.txt"), ["Ôkó"]);
    assert_eq!(marked(&words("x/ô t"), "/x/Ôko.txt"), ["x/Ô", "t", "t"]);
    assert_eq!(marked(&words("abc bcd"), "/abcd"), ["abcd"]);
    assert_eq!(marked(&Query::regex("a+").unwrap(), "/aa/baab"), ["aa"]);
    assert!(marked(&words(""), "/a").is_empty());
    assert_eq!(words("b").highlights(b"/\xffb"), vec![Range { start: 2, end: 3 }]);
}

#[test]
fn config_defaults_and_errors() {
    let t = Tmp::new("config");
    let file = t.0.join("config.toml");
    assert_eq!(Config::load(&file).unwrap(), Config::default());
    fs::write(&file, "[index]\nexclude = [\"node_modules\", \"/my dir\"]").unwrap();
    assert_eq!(Config::load(&file).unwrap().exclude, ["node_modules", "/my dir"]);
    fs::write(&file, "[index]\nexclud = []").unwrap();
    assert!(Config::load(&file).is_err());
}

fn settle(dir: &Path) {
    for e in fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_type().unwrap().is_dir()) {
        settle(&e.path());
    }
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::open(dir).unwrap().set_modified(old).unwrap();
}

#[test]
fn rescan_reads_only_changed_folders() {
    let t = Tmp::new("rescan");
    for d in ["a/deep/er", "b", "gone/x"] {
        fs::create_dir_all(t.0.join(d)).unwrap();
        fs::write(t.0.join(d).join("file"), "").unwrap();
    }
    settle(&t.0);
    let opts = ScanOptions::default();
    let full = || scan(&t.0, &opts, None).unwrap().0;
    let first = full();
    assert_eq!(scan(&t.0, &opts, Some(&first)).unwrap().0, first);

    fs::write(t.0.join("a/deep/er/new"), "").unwrap();
    fs::create_dir(t.0.join("a/deep/added")).unwrap();
    fs::write(t.0.join("a/deep/added/inside"), "").unwrap();
    fs::remove_dir_all(t.0.join("gone")).unwrap();
    fs::rename(t.0.join("b/file"), t.0.join("b/renamed")).unwrap();
    let second = scan(&t.0, &opts, Some(&first)).unwrap().0;
    assert_eq!(second, full());
    assert_ne!(second, first);
    // Just changed, so the time cannot be trusted yet and is read once more.
    let b = second.find_dir(&t.0.join("b")).unwrap();
    assert_eq!(second.dir_mtime_ns(b), 0);

    // Proof that unchanged folders are not read: hide a change from the time.
    settle(&t.0);
    let third = full();
    fs::write(t.0.join("b/hidden"), "").unwrap();
    settle(&t.0);
    let time = std::time::UNIX_EPOCH
        + std::time::Duration::from_nanos(third.dir_mtime_ns(third.find_dir(&t.0.join("b")).unwrap()) as u64);
    fs::File::open(t.0.join("b")).unwrap().set_modified(time).unwrap();
    let hidden = t.0.join("b/hidden");
    assert!(scan(&t.0, &opts, Some(&third)).unwrap().0.find_file(&hidden).is_none());
    assert!(full().find_file(&hidden).is_some());
}

#[test]
fn finds_paths() {
    let ix = sample();
    for kind in [Kind::Dir, Kind::File] {
        let count = if kind == Kind::Dir { ix.dir_count() } else { ix.file_count() };
        for id in 0..count as u32 {
            let bytes = ix.path(kind, id);
            let path = Path::new(OsStr::from_bytes(&bytes));
            let (dir, file) = (ix.find_dir(path), ix.find_file(path));
            assert_eq!(if kind == Kind::Dir { (dir, file) } else { (file, dir) }, (Some(id), None));
        }
    }
    assert_eq!(ix.find_dir(Path::new("/home/none")), None);
}

#[test]
fn plans_areas() {
    let config = Config { network: vec!["/mnt".into(), "/srv/nas/".into()], ..Default::default() };
    let config = Config { exclude: vec!["/mnt/skip".into()], ..config };
    let mounts: Mounts = [
        ("/", MountKind::Local),
        ("/home", MountKind::Local),
        ("/proc", MountKind::Pseudo),
        ("/mnt/iscsi", MountKind::Local),
        ("/mnt/smb", MountKind::Network),
        ("/mnt/skip", MountKind::Network),
        ("/mnt/skip/inner", MountKind::Network),
        ("/srv/nas/a", MountKind::Network),
        ("/srv/nasty", MountKind::Network),
        ("/run/media/me/stick", MountKind::Local),
    ]
    .map(|(p, k)| (PathBuf::from(p), k))
    .into();
    let show = |areas: &[Area]| -> Vec<String> {
        areas.iter().map(|a| format!("{} {} {:?}", a.path.display(), a.network, a.state)).collect()
    };
    let mut areas = plan(&config, Path::new("/"), &mounts, &[]);
    let all = [
        "/ false Ok",
        "/mnt/iscsi false Ok",
        "/mnt/smb true Ok",
        "/run/media/me/stick false Ok",
        "/srv/nas/a true Ok",
    ];
    assert_eq!(show(&areas), all);

    areas.iter_mut().for_each(|a| a.scanned_at = 5);
    let none = plan(&config, Path::new("/"), &Mounts::new(), &areas);
    let missing =
        ["/ false Ok", "/mnt/iscsi false Missing", "/mnt/smb true Missing", "/srv/nas/a true Missing"];
    assert_eq!(show(&none), missing);
    let unwanted = Config { network: vec!["/srv".into()], ..config.clone() };
    assert_eq!(show(&plan(&unwanted, Path::new("/"), &Mounts::new(), &areas)).len(), 3);
    // Mounted again: known, and not offline any more.
    let back = plan(&config, Path::new("/"), &mounts, &none);
    assert_eq!(show(&back), all);
    assert_eq!(back[2].scanned_at, 5);
}

#[test]
fn network_drives_are_due_once_a_day() {
    let mounts: Mounts = [(PathBuf::from("/mnt/a"), MountKind::Network)].into();
    let config = Config { include_network: true, ..Default::default() };
    let areas = plan(&config, Path::new("/"), &mounts, &[]);
    let now = 1_000_000_000;
    let nas = Area { scanned_at: now - 3600, full_at: now - 3600, fingerprint: 9, ..areas[1].clone() };
    let due = |a: &Area, mode| is_due(a, mode, 9, now);
    assert!(due(&areas[0], Mode::Local) && due(&areas[0], Mode::Scheduled));
    assert!(!due(&nas, Mode::Scheduled) && !due(&nas, Mode::Local) && due(&nas, Mode::All));
    assert!(due(&Area { scanned_at: now - 86_400, ..nas.clone() }, Mode::Scheduled));
    assert!(due(&Area { state: State::Stalled, ..nas.clone() }, Mode::Scheduled));
    assert!(!due(&Area { state: State::Missing, ..nas.clone() }, Mode::All));
    assert!(is_due(&nas, Mode::Scheduled, 8, now), "settings changed");
    assert!(!needs_full_scan(&nas, 9, now) && needs_full_scan(&nas, 8, now));
    assert!(needs_full_scan(&Area { full_at: now - 7 * 86_400, ..nas }, 9, now));
}

#[test]
fn sorts_results() {
    let with = |id, name: &str, date, files: &[(&str, Option<u64>, u32)]| {
        let files =
            files.iter().map(|(n, size, date)| RawFile { name: (*n).into(), size: *size, date: *date });
        RawDir { date, files: files.collect(), ..RawDir::new(id, 0, name.into()) }
    };
    let ix = Index::build(
        vec![
            with(0, "", 1, &[]),
            with(1, "a", 9, &[("Zed", Some(5), 30), ("big", Some(900), 10), ("odd", None, 0)]),
            with(
                2,
                "b",
                3,
                &[("alpha", Some(5), 20), ("abcdefgh2", Some(0), 40), ("abcdefgh1", Some(1), 50)],
            ),
        ],
        &[],
    )
    .unwrap();
    let sorted = |by, descending| -> Vec<String> {
        let mut hits = Query::words("").unwrap().run(&ix);
        hits.sort(&ix, Order { by, descending });
        let rows: Vec<(Kind, u32)> = (0..hits.len()).map(|r| hits.get(r).unwrap()).collect();
        assert_eq!(hits.get(hits.len()), None);
        assert_eq!(hits.largest(&ix), 900);
        for (r, (kind, id)) in rows.iter().enumerate() {
            assert_eq!(hits.row_of(*kind, *id), Some(r));
        }
        rows.iter().map(|(k, i)| String::from_utf8(ix.path(*k, *i)).unwrap()).collect()
    };
    // Only by size do files come first. Equal ones stay sorted by path.
    let big = ["/a/big", "/a/Zed", "/b/alpha", "/b/abcdefgh1", "/b/abcdefgh2", "/a/odd", "/", "/a", "/b"];
    assert_eq!(sorted(SortBy::Size, true), big);
    let small = ["/a/odd", "/b/abcdefgh2", "/b/abcdefgh1", "/a/Zed", "/b/alpha", "/a/big", "/", "/a", "/b"];
    assert_eq!(sorted(SortBy::Size, false), small);
    let new = ["/a", "/b", "/", "/b/abcdefgh1", "/b/abcdefgh2", "/a/Zed", "/b/alpha", "/a/big", "/a/odd"];
    assert_eq!(sorted(SortBy::Date, true), new);
    let name = ["/", "/a", "/b", "/b/abcdefgh1", "/b/abcdefgh2", "/b/alpha", "/a/big", "/a/odd", "/a/Zed"];
    assert_eq!(sorted(SortBy::Name, false), name);
    let path = ["/", "/a", "/b", "/a/Zed", "/a/big", "/a/odd", "/b/abcdefgh1", "/b/abcdefgh2", "/b/alpha"];
    assert_eq!(sorted(SortBy::Path, false), path);
    let back = ["/b", "/a", "/", "/b/alpha", "/b/abcdefgh2", "/b/abcdefgh1", "/a/odd", "/a/big", "/a/Zed"];
    assert_eq!(sorted(SortBy::Path, true), back);
}

#[test]
fn filters_by_kind() {
    let files = [
        "Film.MKV",
        "a.b.mp4",
        ".mkv",
        "mkv",
        "x.mkv.part",
        "song.flac",
        "Foto.JPeG",
        "book.epub",
        "code.ts",
        "dot.",
        "x.verylongextension",
    ];
    let files = files.map(|n| RawFile { name: n.into(), size: Some(n.len() as u64), date: 0 });
    let dirs = vec![
        RawDir { files: files.into(), ..RawDir::new(0, 0, "".into()) },
        RawDir::new(1, 0, "dir.mkv".into()),
    ];
    let ix = Index::build(dirs, &[]).unwrap();
    let shown = |text, filter| -> Vec<String> {
        let mut hits = Query::words(text).unwrap().run(&ix);
        hits.keep_only(&ix, filter);
        hits.sort(&ix, Order { by: SortBy::Size, descending: true });
        let rows = (0..hits.len()).map(|r| hits.get(r).unwrap());
        rows.map(|(k, i)| String::from_utf8(ix.path(k, i)).unwrap()).collect()
    };
    assert_eq!(shown("", Filter::All).len(), 13);
    assert_eq!(shown("", Filter::Folders), ["/", "/dir.mkv"]);
    assert_eq!(shown("", Filter::Video), ["/Film.MKV", "/a.b.mp4"]);
    assert_eq!(shown("mkv", Filter::Video), ["/Film.MKV"]);
    assert_eq!(shown("", Filter::Audio), ["/song.flac"]);
    assert_eq!(shown("", Filter::Images), ["/Foto.JPeG"]);
    assert_eq!(shown("", Filter::Documents), ["/book.epub"]);
}

#[test]
fn growing_files_are_noticed() {
    let t = Tmp::new("growing");
    let (new, old) = (t.0.join("download"), t.0.join("old"));
    let day = std::time::Duration::from_secs(86_400);
    let long_ago = std::time::SystemTime::now() - day * 9;
    let write_old = |text: &str| {
        fs::write(&old, text).unwrap();
        fs::File::open(&old).unwrap().set_modified(long_ago).unwrap();
    };
    fs::write(&new, "12").unwrap();
    write_old("12");
    settle(&t.0);
    let first = scan(&t.0, &ScanOptions::default(), None).unwrap().0;
    let size = |ix: &Index, f: &Path| ix.size(Kind::File, ix.find_file(f).unwrap());
    assert_eq!((size(&first, &new), size(&first, &old)), (Some(2), Some(2)));

    // Written to in place, so the folder looks unchanged.
    fs::write(&new, "12345").unwrap();
    write_old("12345");
    let since = std::time::SystemTime::now() - day * 2;
    let since = since.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let opts = ScanOptions { recheck_since: since, ..Default::default() };
    let second = scan(&t.0, &opts, Some(&first)).unwrap().0;
    // The old file was not expected to change, so it waits for a full scan.
    assert_eq!((size(&second, &new), size(&second, &old)), (Some(5), Some(2)));
    assert_eq!(size(&scan(&t.0, &opts, None).unwrap().0, &old), Some(5));
}

/// Results of any number, sorted by any means, against a plain sort.
#[test]
fn sorting_many_equals_sorting_few() {
    let sizes = [None, Some(0), Some(5), Some(700)];
    let mut dirs = vec![RawDir::new(0, 0, vec![])];
    for d in 1..60 {
        let mut dir = RawDir::new(d, 0, format!("d{:02}", d * 7 % 60).into());
        dir.date = d % 5;
        for f in 0..100u32 {
            let name = format!("{}{f}", if f % 3 == 0 { "Same-start-" } else { "x" });
            let size = sizes[(f * d % 4) as usize];
            dir.files.push(RawFile { name: name.into(), size, date: f * d % 11 });
        }
        dirs.push(dir);
    }
    let ix = Index::build(dirs, &[]).unwrap();
    for by in SortBy::ALL {
        for descending in [false, true] {
            // From everything to a handful, and the big ones again when cached.
            for text in ["", "x", "same", "d01", "x99 d01", "", "x"] {
                let found = Query::words(text).unwrap().run(&ix);
                let mut expected = [(Kind::Dir, found.dirs.clone()), (Kind::File, found.files.clone())];
                for (kind, ids) in &mut expected {
                    let key = |id: u32| match by {
                        SortBy::Path => (0, vec![], id),
                        SortBy::Name => (0, ix.name(*kind, id).to_ascii_lowercase(), 0),
                        SortBy::Size => (ix.size(*kind, id).map_or(0, |s| s + 1), vec![], 0),
                        SortBy::Date => (ix.date(*kind, id).unwrap_or(0) as u64, vec![], 0),
                    };
                    ids.sort_by(
                        |a, b| if descending { key(*b).cmp(&key(*a)) } else { key(*a).cmp(&key(*b)) },
                    );
                }
                let mut hits = found;
                hits.sort(&ix, Order { by, descending });
                assert_eq!(hits.dirs, expected[0].1, "folders {text:?} {by:?} {descending}");
                assert_eq!(hits.files, expected[1].1, "files {text:?} {by:?} {descending}");
            }
        }
    }
}

#[test]
fn settings_are_saved_without_losing_comments() {
    use angrysearch_core::config::{DEFAULTS, Style, Theme, create_defaults};
    let t = Tmp::new("settings");
    let file = t.0.join("new/angrysearch.toml");
    create_defaults(&file).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), DEFAULTS);
    assert_eq!(Config::load(&file).unwrap(), Config::default());

    let mine =
        "# mine\n[index]\nexclude = [\n  \"a\", # why\n]\n\n[desktop]\n# eyes\ntheme = \"dark\" # night\n";
    fs::write(&file, mine).unwrap();
    create_defaults(&file).unwrap();
    let mut config = Config::load(&file).unwrap();
    config.save(&file).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), mine);
    config.theme = Theme::Light;
    config.style = Style::Terminal;
    config.network = vec!["/mnt/a \"b\"".into()];
    config.save(&file).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("# mine\n[index]\nexclude = [\n  \"a\", # why\n]\nnetwork = ")
            && text.contains("\n[desktop]\n# eyes\ntheme = \"light\" # night\nstyle = \"terminal\"\n"),
        "{text}"
    );
    assert_eq!(Config::load(&file).unwrap(), config);

    // A link stays a link, and a broken file stays as it is.
    let link = t.0.join("link.toml");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    config.root = "/home".into();
    config.save(&link).unwrap();
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert_eq!(Config::load(&file).unwrap(), config);
    fs::write(&file, "exlude = []").unwrap();
    assert!(config.save(&file).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "exlude = []");
}

#[test]
fn takes_over_the_earlier_settings_file() {
    let t = Tmp::new("takeover");
    let (old, new) = (t.0.join("config.toml"), t.0.join("angrysearch.toml"));
    fs::write(&old, "network = [\"/mnt\"]").unwrap();
    assert_eq!(Config::open_at(&new).unwrap().network, [Path::new("/mnt")]);
    assert!(new.exists() && !old.exists());
    // Never over a newer one.
    fs::write(&old, "network = []").unwrap();
    assert_eq!(Config::open_at(&new).unwrap().network, [Path::new("/mnt")]);
}

#[test]
fn flat_settings_get_their_sections() {
    use angrysearch_core::config::upgrade;
    let t = Tmp::new("sections");
    let file = t.0.join("angrysearch.toml");
    let flat = "# About the file.\n\n# start\nroot = \"/\"\n\n# leave out\nexclude = [\n  \"a\", # why\n]\n\n\
        # looks\ntheme = \"dark\" # night\ntext_size = 14\nclose_on_open = true\nstyle = \"soft\"\n# the end\n";
    fs::write(&file, flat).unwrap();
    // Understood as it is, and reading changes nothing.
    let config = Config::open_at(&file).unwrap();
    assert_eq!((config.text_size, config.desktop.close_on_open), (14, true));
    assert_eq!(fs::read_to_string(&file).unwrap(), flat);

    upgrade(&file);
    let text = fs::read_to_string(&file).unwrap();
    let expected = "# About the file.\n\n[index]\n# start\nroot = \"/\"\n\n# leave out\nexclude = [\n  \"a\", # why\n]\n\n\
        [desktop]\n# looks\ntheme = \"dark\" # night\ntext_size = 14\nclose_on_open = true\nstyle = \"soft\"\n# the end\n";
    assert_eq!(text, expected);
    assert_eq!(Config::load(&file).unwrap(), config);
    upgrade(&file);
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);

    // One section for how both front ends open things came after that.
    let shared = "# mine\n[index]\nroot = \"/\"\n\n[desktop]\n# looks\ntheme = \"dark\"\n\n\
        [open]\n# program\nfile_manager = \"fm -T\" # tab\n\n# close\nclose_on_open = true\n";
    fs::write(&file, shared).unwrap();
    let config = Config::load(&file).unwrap();
    assert_eq!((config.desktop.file_manager.as_str(), config.desktop.close_on_open), ("fm -T", true));
    assert_eq!(config.desktop, config.terminal);
    upgrade(&file);
    let both = "# program\nfile_manager = \"fm -T\" # tab\n\n# close\nclose_on_open = true\n";
    let expected = format!(
        "# mine\n[index]\nroot = \"/\"\n\n[desktop]\n# looks\ntheme = \"dark\"\n\n{both}\n[terminal]\n{both}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    assert_eq!(Config::load(&file).unwrap(), config);
    // The window changes its own only.
    let mut changed = config.clone();
    changed.desktop.file_manager = "other".into();
    changed.save(&file).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), expected.replacen("fm -T", "other", 1));

    // Mistakes are reported, and nothing is written over them.
    for bad in
        ["root = \"/\"\nexlude = []", "text_size = \"big\"", "root = ", "[index]\nroot = \"/a\"\n[windw]\n"]
    {
        fs::write(&file, bad).unwrap();
        upgrade(&file);
        assert!(Config::load(&file).is_err(), "{bad}");
        assert_eq!(fs::read_to_string(&file).unwrap(), bad);
    }
}

#[test]
fn comments_stay_in_their_column() {
    use angrysearch_core::config::{DEFAULTS, Style, Theme, create_defaults};
    let t = Tmp::new("column");
    let file = t.0.join("angrysearch.toml");
    create_defaults(&file).unwrap();
    let mut config = Config::load(&file).unwrap();
    config.style = Style::Monokai;
    config.theme = Theme::Dark;
    config.text_size = 13;
    config.desktop.close_on_open = true;
    config.desktop.file_manager = "a file manager with a long name".into();
    config.save(&file).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    for (new, old) in text.lines().zip(DEFAULTS.lines()) {
        if new.contains("long name") {
            assert!(new.contains("name\"  # opens"), "{text}");
        } else {
            assert_eq!(new.find('#'), old.find('#'), "{text}");
        }
    }
    // And back again.
    Config::default().save(&file).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let but = |text: &str| -> Vec<String> {
        text.lines().filter(|l| !l.starts_with("file_manager")).map(Into::into).collect()
    };
    assert_eq!(but(&text), but(DEFAULTS));
}

#[test]
fn the_window_section_is_named_desktop() {
    use angrysearch_core::config::upgrade;
    let t = Tmp::new("renamed");
    let file = t.0.join("angrysearch.toml");
    let old = "[index]\nroot = \"/\"  # here\n\n# mine\n[window]  # looks\ntext_size = 13   # big\n\n\
               [terminal]\nfile_manager = \"yazi\"\n";
    fs::write(&file, old).unwrap();
    // Understood before it is renamed too, as by the hourly update.
    let config = Config::load(&file).unwrap();
    assert_eq!((config.text_size, config.terminal.file_manager.as_str()), (13, "yazi"));
    upgrade(&file);
    assert_eq!(fs::read_to_string(&file).unwrap(), old.replace("[window]", "[desktop]"));
    assert_eq!(Config::load(&file).unwrap(), config);
}

/// Big enough to be read and folded in many pieces.
#[test]
fn loads_a_big_index_in_pieces() {
    use angrysearch_core::fold::fold;
    use angrysearch_core::index::{RawDir, RawFile};
    let mut dirs = vec![RawDir::new(0, 0, vec![])];
    for d in 1..=3000u32 {
        let mut dir = RawDir::new(d, d / 7, format!("Folder {d}").into());
        for f in 0..50u32 {
            // Whole pieces without accents, and some with.
            let word = if d > 2000 && f % 9 == 0 { "P\u{159}\u{ed}loha" } else { "Report" };
            let name = format!("{word} {d} {f}.TXT").into_bytes();
            dir.files.push(RawFile { name, size: Some(u64::from(d * f)), date: d + f });
        }
        dirs.push(dir);
    }
    let ix = Index::build(dirs, &[]).unwrap();
    let t = Tmp::new("pieces");
    let file = t.0.join("index");
    ix.save(&file).unwrap();
    let loaded = Index::load(&file).unwrap();
    assert_eq!(loaded, ix);
    assert_eq!(Index::from_bytes(&fs::read(&file).unwrap()).unwrap(), ix);

    let [dirs, files] = loaded.folded();
    assert_eq!((dirs.len(), files.len()), (ix.dir_count(), ix.file_count()));
    for (names, kind) in [(dirs, Kind::Dir), (files, Kind::File)] {
        for i in 0..names.len() {
            assert_eq!(names.get(i), fold(ix.name(kind, i as u32)));
        }
    }
    let all = Query::words("").unwrap().run(&loaded);
    assert_eq!((all.dirs.len(), all.files.len()), (3001, 150_000));
    assert!(all.files.is_sorted() && all.files[0] == 0);
    assert_eq!(Query::words("priloha").unwrap().run(&loaded).files.len(), 6000);

    // Damage is noticed in every piece.
    let good = fs::read(&file).unwrap();
    for at in (0..good.len()).step_by(200_000).chain([good.len() - 1]) {
        let mut bad = good.clone();
        bad[at] ^= 1;
        assert!(Index::from_bytes(&bad).is_err(), "flipped at {at}");
    }
    assert!(Index::from_bytes(&good[..good.len() - 1]).is_err());
}

#[test]
fn a_slash_on_its_own_is_for_folders() {
    let ix = sample();
    assert_eq!(find(&ix, "books /"), ["/home/x/books", "/home/x/books-old"]);
    assert_eq!(find(&ix, "/ books -old"), ["/home/x/books"]);
    assert_eq!(
        find(&ix, "books -/"),
        ["/home/x/books/-odd", "/home/x/books/dune.epub", "/home/x/books-old/Dune.pdf"]
    );
    assert_eq!(find(&ix, "/").len(), ix.dir_count());
    assert_eq!(find(&ix, "-/").len(), ix.file_count());
    assert!(find(&ix, "/ -/").is_empty());
    // Touching a word, it is part of the path as ever.
    assert_eq!(find(&ix, "books/"), ["/home/x/books/-odd", "/home/x/books/dune.epub"]);
    assert_eq!(find(&ix, "/books /"), ["/home/x/books", "/home/x/books-old"]);
    let query = Query::words("books /").unwrap();
    assert_eq!(query.highlights(b"/home/x/books").first(), Some(&(8..13)));
}

#[test]
fn two_slashes_are_for_the_name() {
    let ix = sample();
    assert_eq!(find(&ix, "//books"), ["/home/x/books", "/home/x/books-old"]);
    assert_eq!(find(&ix, "//BOOKS //old"), ["/home/x/books-old"]);
    assert_eq!(find(&ix, "books //dune"), ["/home/x/books/dune.epub", "/home/x/books-old/Dune.pdf"]);
    assert_eq!(find(&ix, "//oko"), ["/home/x/Ôko.txt"]);
    assert_eq!(find(&ix, "x -//dune -/"), {
        let mut all = find(&ix, "x -/");
        all.retain(|p| !p.to_lowercase().contains("dune"));
        all
    });
    // Folders of that name do not take what is in them along.
    assert_eq!(find(&ix, "books -//books -/").len(), 3);
    // At the end, and on its own for all words.
    assert_eq!(find(&ix, "books//"), find(&ix, "//books"));
    assert_eq!(find(&ix, "//books//"), find(&ix, "//books"));
    assert_eq!(find(&ix, "books old //"), ["/home/x/books-old"]);
    assert_eq!(find(&ix, "// books -old"), ["/home/x/books"]);
    assert_eq!(find(&ix, "books // -/").len(), 0);
    assert_eq!(find(&ix, "home/x // dune").len(), 2);
    assert_eq!(find(&ix, "home/x//"), find(&ix, "home/x/"));
    // While it is being typed.
    assert_eq!(find(&ix, "books -//"), find(&ix, "books"));
    assert_eq!(find(&ix, "//home/x"), find(&ix, "/home/x"));
    let query = Query::words("//x").unwrap();
    assert_eq!(query.highlights(b"/x/box").first(), Some(&(5..6)));
}

#[test]
fn names_can_be_searched_right_away() {
    let ix = sample();
    let names = |q: &str| paths(&ix, &Query::new(q, SearchBy::Name).unwrap());
    for q in ["books", "dune", "x", "books old", "books -old", "books /", "dune -/", "home/x", ""] {
        assert_eq!(names(q), find(&ix, &format!("{q} //")), "{q}");
        assert_eq!(names(q), names(&format!("{q} //")), "{q}");
    }
    assert_eq!(names("books"), ["/home/x/books", "/home/x/books-old"]);
}

#[test]
fn drives_come_and_go_between_updates() {
    let area = |path: &str, state| Area {
        path: path.into(),
        network: false,
        state,
        scanned_at: 1,
        full_at: 1,
        fingerprint: 0,
        stuck_pid: 0,
    };
    let access = |state, mount: Option<MountKind>| {
        let all = [area("/mnt/disk", state), area("/", State::Ok)];
        let mounts: Mounts = mount.into_iter().map(|kind| ("/mnt/disk".into(), kind)).collect();
        // The top one is always there, even if it is just a folder.
        assert_eq!(Access::of(&all[1], &all, Some(&mounts)), Access::Ready);
        Access::of(&all[0], &all, Some(&mounts))
    };
    for state in [State::Ok, State::Missing] {
        assert_eq!(access(state, Some(MountKind::Local)), Access::Ready);
        assert_eq!(access(state, Some(MountKind::Asleep)), Access::Asleep);
        assert_eq!(access(state, None), Access::Offline(State::Missing));
    }
    for state in [State::Stalled, State::Failed] {
        assert_eq!(access(state, Some(MountKind::Network)), Access::Offline(state));
        assert_eq!(access(state, None), Access::Offline(State::Missing));
    }
    // Not known what is mounted.
    let one = [area("/mnt/disk", State::Missing), area("/", State::Ok)];
    assert_eq!(Access::of(&one[0], &one, None), Access::Offline(State::Missing));
}
