//! Timings for the search core. Writes nothing except where told to.

use angrysearch_core::index::{RawDir, RawFile};
use angrysearch_core::{Hits, Index, Kind, Order, Query, ScanOptions, SortBy, mounts, scan};
use std::error::Error;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TARGET: Duration = Duration::from_millis(20);

const USAGE: &str = "\
angrysearch-bench run <dir> [--exclude <dir>]... [--network] [--threads <n>] [--save <file>]
    scan <dir>, then time every keystroke of some typical searches
angrysearch-bench synth <files> [index file to write]
    the same search timings on a made-up index, without touching the disk
angrysearch-bench search <index file> <words>...
    print matches from an index written with --save
angrysearch-bench gen <new dir> <files>
    create a tree of empty files to scan";

type Res<T> = Result<T, Box<dyn Error>>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["run", dir, rest @ ..] => run(Path::new(dir), rest),
        ["synth", n] => synth(n, None),
        ["synth", n, file] => synth(n, Some(Path::new(file))),
        ["search", file, words @ ..] if !words.is_empty() => search(Path::new(file), &words.join(" ")),
        ["gen", dir, n] => generate(Path::new(dir), n),
        _ => Err(USAGE.into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run(dir: &Path, mut rest: &[&str]) -> Res<()> {
    let mut opts = ScanOptions { mounts: mounts::read(Path::new(mounts::MOUNTINFO))?, ..Default::default() };
    let mut save = None;
    while !rest.is_empty() {
        rest = match rest {
            ["--exclude", x, tail @ ..] => {
                opts.exclude.push(x.to_string());
                tail
            }
            ["--threads", n, tail @ ..] => {
                opts.threads = n.parse()?;
                tail
            }
            ["--save", f, tail @ ..] => {
                save = Some(PathBuf::from(f));
                tail
            }
            ["--network", tail @ ..] => {
                opts.include_network = true;
                tail
            }
            _ => return Err(USAGE.into()),
        };
    }

    let t = Instant::now();
    let (index, report) = scan(dir, &opts, None)?;
    println!("scan and build    {:>9}", ms(t.elapsed()));
    describe(&index);
    if !report.errors.is_empty() {
        println!("unreadable dirs   {:>9}   first: {}", report.errors.len(), report.errors[0].0.display());
    }
    for m in &report.skipped_mounts {
        println!("skipped mount     {}", m.display());
    }

    if let Some(file) = save {
        let t = Instant::now();
        index.save(&file)?;
        println!("save              {:>9}", ms(t.elapsed()));
        let t = Instant::now();
        if Index::load(&file)? != index {
            return Err("loaded index differs from the saved one".into());
        }
        println!("load and compare  {:>9}   {} MB", ms(t.elapsed()), file.metadata()?.len() / 1_000_000);
    }
    keystrokes(&index);
    Ok(())
}

fn describe(index: &Index) {
    println!("folders           {:>9}", index.dir_count());
    println!("files             {:>9}", index.file_count());
    println!("index in memory   {:>6} MB", index.memory_bytes() / 1_000_000);
}

fn keystrokes(index: &Index) {
    let mut searches: Vec<String> =
        ["books", "home doc pdf", "usr/lib/python", "config -cache", "zzzzqqqq"].map(String::from).into();
    // Names that really exist, spread over the index.
    for i in 1..4 {
        let id = (index.file_count() * i / 4) as u32;
        if index.file_count() > 0
            && let Ok(name) = std::str::from_utf8(index.name(Kind::File, id))
        {
            searches.push(name.chars().filter(|c| !c.is_whitespace() && *c != '"').take(16).collect());
        }
    }
    println!("\n{:<20}{:>12}{:>12}{:>12}", "typed", "median key", "worst key", "matches");
    let mut all = Vec::new();
    for text in &searches {
        let (mut times, mut last) = (Vec::new(), Hits::default());
        for _ in 0..5 {
            for end in text.char_indices().map(|(i, c)| i + c.len_utf8()) {
                let t = Instant::now();
                last = Query::words(&text[..end]).expect("few words").run(index);
                times.push(t.elapsed());
            }
        }
        times.sort();
        if times.is_empty() {
            continue;
        }
        println!(
            "{:<20}{:>12}{:>12}{:>12}",
            text,
            ms(times[times.len() / 2]),
            ms(times[times.len() - 1]),
            last.len()
        );
        all.extend(times);
    }
    let mut regex: Vec<Duration> = (0..5)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(Query::regex(r"^[a-f].*\d+\.(txt|so)$").expect("valid").run(index));
            t.elapsed()
        })
        .collect();
    regex.sort();
    println!("{:<20}{:>12}{:>12}", "a regex", ms(regex[2]), ms(regex[4]));

    println!("\n{:<20}{:>12}{:>12}", "sorting", "matches", "search+sort");
    for text in ["", "books", ".mkv"] {
        for by in [SortBy::Name, SortBy::Size, SortBy::Date] {
            let t = Instant::now();
            let mut hits = Query::words(text).expect("few words").run(index);
            hits.sort(index, Order { by, descending: true });
            println!("{:<20}{:>12}{:>12}", format!("{text:?} by {by:?}"), hits.len(), ms(t.elapsed()));
        }
    }

    all.sort();
    let worst = all[all.len() - 1];
    println!(
        "\n{} keystrokes: median {}, 99% under {}, worst {}. Target of {} per key: {}",
        all.len(),
        ms(all[all.len() / 2]),
        ms(all[all.len() * 99 / 100]),
        ms(worst),
        ms(TARGET),
        if worst <= TARGET { "met" } else { "MISSED" }
    );
}

fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1e3)
}

fn search(file: &Path, text: &str) -> Res<()> {
    let index = Index::load(file)?;
    let query = Query::words(text)?;
    let t = Instant::now();
    let hits = query.run(&index);
    let took = t.elapsed();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let dirs = hits.dirs.iter().map(|i| (Kind::Dir, *i));
    for (kind, id) in dirs.chain(hits.files.iter().map(|i| (Kind::File, *i))) {
        let mut line = index.path(kind, id);
        line.push(b'\n');
        match out.write_all(&line) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            r => r?,
        }
    }
    out.flush()?;
    eprintln!("{} matches in {}", hits.len(), ms(took));
    Ok(())
}

/// A made-up tree with about ten files per folder and realistic name lengths.
fn fake_tree(files: usize) -> Vec<RawDir> {
    const WORDS: [&str; 24] = [
        "home",
        "config",
        "cache",
        "books",
        "python",
        "lib",
        "share",
        "doc",
        "image",
        "video",
        "music",
        "test",
        "module",
        "index",
        "report",
        "backup",
        "Projects",
        "Music",
        "linux",
        "kernel",
        "photo",
        "notes",
        "data",
        "příloha",
    ];
    const EXT: [&str; 10] = ["txt", "py", "so", "png", "jpg", "pdf", "mkv", "h", "json", "html"];
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut rand = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 32) as usize % n
    };
    let mut dirs = vec![RawDir::new(0, 0, vec![])];
    for id in 1..=(files / 10).max(1) {
        // Averages out at a depth close to that of a real system.
        let parent = if id < 20 { 0 } else { rand(id) as u32 };
        let name = format!("{}-{id}", WORDS[rand(WORDS.len())]);
        dirs.push(RawDir::new(id as u32, parent, name.into()));
    }
    for n in 0..files {
        let (a, b) = (WORDS[rand(WORDS.len())], WORDS[rand(WORDS.len())]);
        let name = format!("{a}_{b}{n}.{}", EXT[rand(EXT.len())]);
        let d = 1 + rand(dirs.len() - 1);
        let (size, date) = (Some(rand(1 << 30) as u64), 1 + rand(1 << 30) as u32);
        dirs[d].files.push(RawFile { name: name.into(), size, date });
    }
    dirs
}

fn synth(n: &str, save: Option<&Path>) -> Res<()> {
    let raw = fake_tree(n.parse()?);
    let t = Instant::now();
    let index = Index::build(raw, &[])?;
    println!("build             {:>9}", ms(t.elapsed()));
    if let Some(file) = save {
        return Ok(index.save(file)?);
    }
    describe(&index);
    keystrokes(&index);
    Ok(())
}

fn generate(dir: &Path, n: &str) -> Res<()> {
    let tree = fake_tree(n.parse()?);
    std::fs::create_dir(dir)?; // refuses to touch a directory that exists
    let mut paths = vec![dir.to_path_buf()];
    for d in &tree {
        if d.id != 0 {
            let p = paths[d.parent as usize].join(std::str::from_utf8(&d.name)?);
            std::fs::create_dir(&p)?;
            paths.push(p);
        }
        for f in &d.files {
            std::fs::File::create(paths[d.id as usize].join(std::str::from_utf8(&f.name)?))?;
        }
    }
    let files: usize = tree.iter().map(|d| d.files.len()).sum();
    println!("created {} folders and {files} files in {}", paths.len() - 1, dir.display());
    Ok(())
}
