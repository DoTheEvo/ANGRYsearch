use crate::app::{Action, App};
use crate::ui::{draw, help};
use angrysearch_core::index::{Kind, RawDir, RawFile};
use angrysearch_core::mounts::MountKind;
use angrysearch_core::{Area, Config, Index, Query, SearchBy, SortBy, State};
use angrysearch_engine::{Event, Found, Live, Meta, Session, Timer, show};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::sync::Arc;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

fn index(files: &[&[u8]], state: State) -> Arc<Index> {
    let files = files.iter().zip(1..).map(|(f, n)| RawFile { name: f.to_vec(), size: Some(n), date: 86_400 });
    let books = RawDir { files: files.collect(), ..RawDir::new(1, 0, b"books".to_vec()) };
    let mut index = Index::build(vec![RawDir::new(0, 0, vec![]), books], &[]).unwrap();
    let area = |path: &str, network, state| Area {
        path: path.into(),
        network,
        state,
        scanned_at: 1,
        full_at: 1,
        fingerprint: 0,
        stuck_pid: 0,
    };
    index.set_areas(vec![area("/", false, State::Ok), area("/books", true, state)]);
    Arc::new(index)
}

fn app(files: &[&[u8]]) -> App {
    let mut session = Session::new(Config::default(), "/nonexistent".into(), Arc::new(|_| {}));
    session.index = Some(index(files, State::Ok));
    App::new(session)
}

/// What the search thread does, but right away.
fn found(app: &App, id: u64, text: &str) -> Event {
    let index = app.session.index.clone().unwrap();
    let query = Query::new(text, app.by).unwrap();
    let mut hits = query.run(&index);
    hits.sort(&index, app.session.order);
    let largest = hits.largest(&index);
    Event::Found(Found { id, index, hits, query, largest })
}

fn search(app: &mut App) {
    app.session.search_id += 1;
    let event = found(app, app.session.search_id, &app.input.clone());
    app.handle(event);
}

fn press(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Action {
    app.key(KeyEvent::new(code, mods))
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        assert_eq!(press(app, KeyCode::Char(c), KeyModifiers::NONE), Action::Search);
    }
    search(app);
}

fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
    t.draw(|f| draw(f, app)).unwrap();
    let buffer = t.backend().buffer().clone();
    (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>()).collect()
}

#[test]
fn shows_folders_first_with_details() {
    let mut a = app(&[b"a-books.txt", b"other"]);
    type_text(&mut a, "books");
    a.session
        .meta
        .insert(b"/books/a-books.txt".to_vec(), Live::There(Meta { size: Some(2048), date: 1_000_000_000 }));
    a.session.meta.insert(b"/books/other".to_vec(), Live::Gone);
    let s = screen(&mut a, 160, 10);
    assert!(s[0].starts_with("> books"), "{s:#?}");
    assert!(s[2].starts_with("books/ "), "{s:#?}");
    assert!(s[3].starts_with("a-books.txt "), "{s:#?}");
    assert!(s[3].contains("/books") && s[3].contains("2.0 KiB") && s[3].contains(&show::date(1_000_000_000)));
    assert!(s[4].starts_with("other") && s[4].contains("gone"), "{s:#?}");
    assert!(s[8].starts_with("/books"), "{s:#?}");
    assert!(s[9].starts_with("3  ") && s[9].contains("F12 status"), "{s:#?}");
}

#[test]
fn draws_at_any_size_and_with_odd_names() {
    let mut a = app(&[b"evil\x1b[2J\nname", b"bad\xff", "日本語".as_bytes()]);
    type_text(&mut a, "日");
    a.input = "日本語 a very long search that does not fit".into();
    a.cursor = a.input.len();
    for w in 1..40 {
        for h in 1..12 {
            screen(&mut a, w, h);
        }
    }
    a.input.clear();
    a.cursor = 0;
    search(&mut a);
    let all = screen(&mut a, 100, 12).concat();
    assert!(all.contains("evil␛[2J↵name"), "{all}");
    assert!(!all.contains('\x1b'));
}

#[test]
fn selection_stays_in_view() {
    let names: Vec<Vec<u8>> = (0..50).map(|i| format!("f{i:02}").into_bytes()).collect();
    let mut a = app(&names.iter().map(Vec::as_slice).collect::<Vec<_>>());
    type_text(&mut a, "f");
    screen(&mut a, 80, 14); // 10 rows
    press(&mut a, KeyCode::End, KeyModifiers::CONTROL);
    assert_eq!((a.selected, a.top), (49, 40));
    press(&mut a, KeyCode::PageUp, KeyModifiers::NONE);
    assert_eq!((a.selected, a.top), (39, 39));
    press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!((a.selected, a.top), (40, 39));

    // A finished rescan keeps the place, typing goes back to the top.
    search(&mut a);
    assert_eq!(a.selected, 40);
    type_text(&mut a, "1");
    assert_eq!((a.selected, a.top), (0, 0));
}

#[test]
fn ignores_answers_to_old_searches() {
    let mut a = app(&[b"x"]);
    type_text(&mut a, "x");
    let late = found(&a, a.session.search_id - 1, "zzz");
    a.handle(late);
    assert_eq!(a.count(), 1);
}

#[test]
fn edits_text() {
    let none = KeyModifiers::NONE;
    let ctrl = KeyModifiers::CONTROL;
    let mut a = app(&[]);
    type_text(&mut a, "říp dva");
    press(&mut a, KeyCode::Char('w'), ctrl);
    assert_eq!(a.input, "říp ");
    press(&mut a, KeyCode::Char('a'), ctrl);
    press(&mut a, KeyCode::Right, none);
    press(&mut a, KeyCode::Right, none);
    press(&mut a, KeyCode::Backspace, none);
    assert_eq!((a.input.as_str(), a.cursor), ("řp ", 2));
    press(&mut a, KeyCode::Delete, none);
    assert_eq!(a.input, "ř ");
    a.paste("a\nb");
    assert_eq!(a.input, "řa b ");
    press(&mut a, KeyCode::Char('u'), ctrl);
    assert_eq!((a.input.as_str(), a.cursor), (" ", 0));
    assert_eq!(press(&mut a, KeyCode::Backspace, none), Action::None);
}

#[test]
fn opens_things() {
    let mut a = app(&[b"dune"]);
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::None);
    type_text(&mut a, "dune");
    let path = b"/books/dune".to_vec();
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::Open(path.clone()));
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::SHIFT), Action::OpenLocation(path.clone()));
    assert_eq!(press(&mut a, KeyCode::Char('o'), KeyModifiers::CONTROL), Action::OpenLocation(path.clone()));
    assert_eq!(press(&mut a, KeyCode::Char('y'), KeyModifiers::CONTROL), Action::Copy(path.clone()));

    screen(&mut a, 100, 10);
    let kind = MouseEventKind::Down(MouseButton::Left);
    let mut click = |column, row| a.mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
    assert_eq!(click(1, 2), Action::None);
    assert_eq!(click(1, 2), Action::Open(path.clone()));
    assert_eq!(click(60, 2), Action::None);
    assert_eq!(click(60, 2), Action::OpenLocation(path));
    assert_eq!(click(1, 5), Action::None);
}

#[test]
fn goes_to_folders() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "books");
    let folder = b"/books".to_vec();
    let file = b"/books/dune".to_vec();
    let enter = |a: &mut App| press(a, KeyCode::Enter, KeyModifiers::NONE);
    let run = |a: &mut App| press(a, KeyCode::Char('r'), KeyModifiers::CONTROL);
    // Without a shell to take there.
    assert_eq!(enter(&mut a), Action::Open(folder.clone()));
    assert_eq!(run(&mut a), Action::Open(folder.clone()));

    a.can_cd = true;
    assert_eq!(enter(&mut a), Action::GoTo(Kind::Dir, folder.clone()));
    assert_eq!(run(&mut a), Action::Open(folder.clone()));
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::ALT), Action::OpenLocation(folder.clone()));
    a.selected = 1;
    assert_eq!(enter(&mut a), Action::GoTo(Kind::File, file.clone()));
    assert_eq!(run(&mut a), Action::Open(file));
    type_text(&mut a, "nothing");
    assert_eq!(enter(&mut a), Action::None);
    assert!(screen(&mut a, 200, 8).concat().contains("Enter go there"));
}

#[test]
fn keeps_the_place_when_the_index_changes() {
    let mut a = app(&[b"b1", b"b2", b"b3"]);
    type_text(&mut a, "b");
    a.selected = 2; // after the folder comes b1, then b2
    assert_eq!(a.session.entry(2).unwrap().1, b"/books/b2");
    a.session.index = Some(index(&[b"b0", b"b1", b"b11", b"b2", b"b3"], State::Ok));
    search(&mut a);
    assert_eq!(a.session.entry(a.selected).unwrap().1, b"/books/b2");
    a.session.index = Some(index(&[b"b1"], State::Ok));
    search(&mut a);
    assert_eq!(a.selected, 1);
}

#[test]
fn marks_offline_drives() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "dune");
    assert!(!screen(&mut a, 160, 8).concat().contains("offline"));
    a.session.index = Some(index(&[b"dune"], State::Missing));
    search(&mut a);
    let s = screen(&mut a, 160, 8);
    // What the index knows is still shown.
    assert!(s[2].contains("1 B") && s[2].contains(&show::date(86_400)), "{s:#?}");
    assert!(s[6].starts_with("offline: /books/dune"), "{s:#?}");
    assert!(s[7].contains("offline: /books"), "{s:#?}");
}

#[test]
fn sorts_by_key_and_click() {
    let mut a = app(&[b"b-small", b"b-mid", b"b-big"]);
    type_text(&mut a, "b");
    let names = |a: &mut App| -> Vec<String> {
        screen(a, 120, 9)[1..6].iter().map(|l| l.split_whitespace().next().unwrap_or("").into()).collect()
    };
    let choose = |a: &mut App, action: Action| {
        let Action::Sort(by) = action else { panic!("{action:?}") };
        a.session.order = a.session.order.choose(by);
        search(a);
    };
    assert_eq!(names(&mut a), ["Name", "books/", "b-big", "b-mid", "b-small"]);
    press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    let action = press(&mut a, KeyCode::F(3), KeyModifiers::NONE);
    assert_eq!(action, Action::Sort(SortBy::Size));
    choose(&mut a, action);
    assert_eq!(names(&mut a), ["Name", "b-big", "b-mid", "b-small", "books/"]);
    assert_eq!(a.selected, 0);
    let header = screen(&mut a, 120, 9)[1].clone();
    assert!(header.contains("Size ▼") && !header.contains('▲'), "{header}");

    let column = a.columns[2].x + 1;
    let kind = MouseEventKind::Down(MouseButton::Left);
    let action = a.mouse(MouseEvent { kind, column, row: 1, modifiers: KeyModifiers::NONE });
    choose(&mut a, action);
    assert_eq!(names(&mut a), ["Name", "b-small", "b-mid", "b-big", "books/"]);
}

#[test]
fn tells_when_an_update_ended() {
    let mut a = app(&[b"dune"]);
    let last = |a: &mut App| screen(a, 160, 8)[7].clone();
    // What stands out in the last line.
    let lit = |a: &mut App| {
        let mut t = Terminal::new(TestBackend::new(160, 8)).unwrap();
        t.draw(|f| draw(f, a)).unwrap();
        let cells = &t.backend().buffer().content[7 * 160..];
        cells.iter().filter(|c| c.bg == Color::Green).map(|c| c.symbol()).collect::<String>()
    };
    let age = format!("indexed {}", show::age(1));
    let before = last(&mut a);
    assert!(before.ends_with(&format!(" {age} ")) && lit(&mut a).is_empty());
    a.handle(Event::Updated(String::new()));
    assert_eq!((last(&mut a), lit(&mut a)), (before, format!(" {age} ")));
    // Neither typing nor a drive that is offline takes it off or moves the text.
    a.session.index = Some(index(&[b"dune"], State::Missing));
    type_text(&mut a, "dune");
    let line = last(&mut a);
    assert!(line.starts_with("1  ") && line.ends_with(&format!("offline: /books  |  {age} ")), "{line}");
    assert_eq!(lit(&mut a), format!(" {age} "));
    a.handle(Event::Updated("/mnt/nas: not responding".into()));
    let line = last(&mut a);
    assert!(line.starts_with(" ! Indexing had problems, F12 for more   /mnt/nas: not responding"), "{line}");
}

#[test]
fn keeps_the_last_problems() {
    let mut a = app(&[b"dune"]);
    let two =
        "/mnt/b: failed; /mnt/a: a very long story that does not fit into one line of a narrow terminal";
    a.handle(Event::Updated(two.into()));
    press(&mut a, KeyCode::F(12), KeyModifiers::NONE);
    let has = |s: &[String], text: &str| s.iter().any(|l| l.trim() == text);
    let s = screen(&mut a, 50, 40);
    assert!(s.iter().any(|l| l.starts_with("  Last problems   just now")), "{s:#?}");
    assert!(has(&s, "/mnt/b: failed") && has(&s, "/mnt/a: a very long story that does not fit"), "{s:#?}");
    assert!(has(&s, "into one line of a narrow terminal"), "{s:#?}");
    for width in [1, 5, 6] {
        screen(&mut a, width, 40);
    }
    // From the file, as after a new start.
    let mut a = app(&[b"dune"]);
    press(&mut a, KeyCode::F(12), KeyModifiers::NONE);
    assert!(!screen(&mut a, 90, 40).concat().contains("Last problems"));
    a.handle(Event::Timer(Timer { problems: Some((1, "/mnt/c: failed".into())), ..Default::default() }));
    let s = screen(&mut a, 90, 40);
    assert!(has(&s, "/mnt/c: failed") && s.concat().contains("days ago"), "{s:#?}");
}

#[test]
fn enter_says_what_it_needs_on_a_server() {
    let mut a = app(&[b"dune"]);
    a.can_open = false;
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::None);
    assert!(a.session.note.is_empty());
    type_text(&mut a, "dune");
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::None);
    let line = screen(&mut a, 90, 8).swap_remove(7);
    assert!(line.starts_with("Enter needs a one-time setup to go there, see: angry --help"), "{line}");
    // Not in the way where Enter goes there.
    let file = b"/books/dune".to_vec();
    a.can_cd = true;
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::GoTo(Kind::File, file.clone()));
    a.can_cd = false;
    a.session.config.terminal.file_manager = "yazi".into();
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::Browse(file));
}

#[test]
fn helps_with_keys_that_do_something() {
    let mut a = app(&[b"dune"]);
    let mut keys = |can_cd, can_open, file_manager: &str| {
        (a.can_cd, a.can_open) = (can_cd, can_open);
        a.session.config.terminal.file_manager = file_manager.into();
        let help = help(&a);
        let first = help.strip_suffix("  F1-F4 sort  F5 update  F8 name/regex  F12 status").unwrap();
        first.to_string()
    };
    assert_eq!(keys(true, true, ""), "Enter go there  Ctrl+R open  Ctrl+O file manager");
    assert_eq!(keys(true, true, "yazi"), "Enter go there  Ctrl+R open");
    assert_eq!(keys(false, true, "yazi"), "Enter go there  Ctrl+R open");
    assert_eq!(keys(false, true, ""), "Enter open  Ctrl+O folder  Ctrl+Y copy path");
    for can_cd in [true, false] {
        assert_eq!(keys(can_cd, false, ""), "Enter go there");
    }
}

#[test]
fn shows_how_to_fix_hourly_updates() {
    let mut a = app(&[b"dune"]);
    a.handle(Event::Timer(Timer { installed: true, on: true, ..Default::default() }));
    let problem = "hourly updates stop when you log out: refused. To fix: sudo loginctl enable-linger me";
    a.handle(Event::TimerProblem(problem.into()));
    press(&mut a, KeyCode::F(12), KeyModifiers::NONE);
    let shown: Vec<String> = screen(&mut a, 50, 40).iter().map(|l| l.trim().to_string()).collect();
    assert!(shown.join(" ").contains(problem), "{shown:#?}");
}

#[test]
fn moves_in_the_input() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "d\u{e9}j /etc/fstab  x");
    let mut at = |code, mods, cursor| {
        assert_eq!(press(&mut a, code, mods), Action::None);
        assert_eq!(a.cursor, cursor, "{code:?} {mods:?}");
    };
    let (ctrl, none) = (KeyModifiers::CONTROL, KeyModifiers::NONE);
    for cursor in [17, 5, 0, 0] {
        at(KeyCode::Left, ctrl, cursor);
    }
    for cursor in [5, 17, 18, 18] {
        at(KeyCode::Right, ctrl, cursor);
    }
    at(KeyCode::Home, none, 0);
    at(KeyCode::Right, none, 1);
    // From inside a word to its start.
    at(KeyCode::Left, ctrl, 0);
    at(KeyCode::End, none, 18);
    at(KeyCode::Home, ctrl, 18);
}

#[test]
fn uses_signs_that_the_console_has() {
    let mut a = app(&[b"a\nb\tc", "\u{159}\u{e9}\u{2026}".as_bytes()]);
    type_text(&mut a, "boo");
    a.handle(Event::Updated(String::new()));
    let text = |a: &mut App| screen(a, 100, 8).concat();
    let usual = text(&mut a);
    assert!(usual.contains("a↵b␉c") && usual.contains("ř"), "{usual}");
    a.bare_console = true;
    let there = text(&mut a);
    assert!(there.contains("a?b?c"), "{there}");
    // Letters are up to the font.
    assert!(there.contains("řé~") && there.contains('▲'), "{there}");
    assert_eq!(there.chars().count(), usual.chars().count());
    // Neither are dark colors, in the list and on the page with the drives.
    for key in [KeyCode::Null, KeyCode::F(12)] {
        press(&mut a, key, KeyModifiers::NONE);
        a.refresh_status();
        let mut has = |bare, color| {
            a.bare_console = bare;
            let mut t = Terminal::new(TestBackend::new(100, 40)).unwrap();
            t.draw(|f| draw(f, &mut a)).unwrap();
            t.backend().buffer().content.iter().any(|c| c.fg == color)
        };
        assert!(has(false, Color::Blue), "{key:?} no blue");
        assert!(!has(false, Color::LightBlue), "{key:?}");
        assert!(has(true, Color::LightBlue) && !has(true, Color::Blue) && !has(true, Color::Red));
    }
}

#[test]
fn switches_what_is_searched() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "books");
    // The title of the column that is searched is lit, and the text stays in place.
    for (says, lit, regex) in [("1 ", 0, false), ("1 ", 0, true), ("2 ", 1, false)] {
        assert_eq!(press(&mut a, KeyCode::F(8), KeyModifiers::NONE), Action::Search);
        search(&mut a);
        let s = screen(&mut a, 100, 8);
        assert!(s[0].starts_with("> books ") && s[7].starts_with(says), "{s:#?}");
        assert_eq!(s[0].ends_with("  REGEX "), regex, "{s:#?}");
        let mut t = Terminal::new(TestBackend::new(100, 8)).unwrap();
        t.draw(|f| draw(f, &mut a)).unwrap();
        let block = |c: Rect| t.backend().buffer()[(c.x, c.y)].modifier == Modifier::REVERSED;
        assert_eq!(a.columns.map(block), [0, 1, 2, 3].map(|i| i == lit), "{:?}", a.by);
    }
}

#[test]
fn remembers_what_was_really_used() {
    use SearchBy::{Name, Path, Regex};
    let mut s = app(&[b"dune"]).session;
    let mut after = |text: &str, by| {
        s.search(text, by);
        s.next_start_by()
    };
    // Past names to regex and back.
    assert_eq!([after("a", Path), after("a", Name), after("a", Regex)], [Path, Name, Path]);
    assert_eq!([after("b", Regex), after("b", Path)], [Path, Path]);
    assert_eq!([after("b", Name), after("c", Name), after("c", Regex)], [Name, Name, Name]);
    s.start_by(Name);
    s.search("", Regex);
    assert_eq!(s.next_start_by(), Name);
}

#[test]
fn notices_drives_that_come_back() {
    let mut a = app(&[b"dune"]);
    a.session.index = Some(index(&[b"dune"], State::Missing));
    type_text(&mut a, "dune");
    for (mount, gray, state) in [
        (None, true, "not mounted"),
        (Some(MountKind::Local), false, "ok"),
        (Some(MountKind::Asleep), false, "asleep"),
        (None, true, "not mounted"),
    ] {
        a.session.mounts = Some(mount.into_iter().map(|kind| ("/books".into(), kind)).collect());
        assert_eq!(screen(&mut a, 160, 8).concat().contains("offline"), gray, "{mount:?}");
        press(&mut a, KeyCode::F(12), KeyModifiers::NONE);
        a.refresh_status();
        let s = screen(&mut a, 100, 40);
        assert!(s.iter().any(|l| l.starts_with(&format!("  {state} ")) && l.contains("/books")), "{s:#?}");
        press(&mut a, KeyCode::F(12), KeyModifiers::NONE);
    }
}

#[test]
fn hints_at_drives_that_are_left_out() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "dune");
    a.session.left_out = Some(Instant::now());
    let line = screen(&mut a, 160, 8).swap_remove(7);
    assert!(line.contains("network drives are left out, F12 to add  |  indexed "), "{line}");
    a.session.left_out = Instant::now().checked_sub(Duration::from_secs(11));
    assert!(!screen(&mut a, 160, 8)[7].contains("left out"));
    press(&mut a, KeyCode::F(12), KeyModifiers::NONE);
    a.status.as_mut().unwrap().left_out = vec!["/mnt/a".into(), "/mnt/b".into()];
    let s = screen(&mut a, 100, 40);
    assert!(s.iter().any(|l| l.contains("left out") && l.contains("/mnt/a, /mnt/b")), "{s:#?}");
}

#[test]
fn tells_the_age_of_the_index() {
    let mut a = app(&[b"dune", b"other"]);
    type_text(&mut a, "dune");
    let line = screen(&mut a, 160, 8)[7].clone();
    assert!(line.starts_with("1  ") && line.ends_with(" ago "), "{line}");
    // Narrow ones drop the keys first, then the age.
    let keys = |line: &str| line.contains("F12 status");
    let wide = 1 + 2 + help(&a).width() + 3 + format!(" indexed {} ", show::age(1)).width();
    for (width, has) in [(wide, (true, true)), (wide - 1, (false, true)), (12, (false, false))] {
        let line = screen(&mut a, width as u16, 8).swap_remove(7);
        assert_eq!((keys(&line), line.contains("indexed")), has, "{width}: {line}");
        assert!(line.starts_with("1 "));
    }
    assert!(a.session.index_status().starts_with("4 indexed "), "{}", a.session.index_status());
}

#[test]
fn marks_locked_files() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "dune");
    a.handle(Event::Meta(b"/books/dune".to_vec(), Live::Locked));
    let s = screen(&mut a, 160, 8);
    // What the index knows is still shown.
    assert!(s[1].contains("1 B") || s[2].contains("1 B"), "{s:#?}");
    assert!(s[6].starts_with("locked: /books/dune"), "{s:#?}");
    a.handle(Event::Meta(b"/books/dune".to_vec(), Live::Gone));
    assert!(screen(&mut a, 160, 8).concat().contains("gone"));
}

#[test]
fn shows_the_status() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "dune");
    a.session.index = Some(index(&[b"dune"], State::Stalled));
    let mut timer = Timer { installed: true, on: true, always: true, last: Some(1), ..Default::default() };
    timer.took = Some(std::time::Duration::from_millis(1583));
    let page = |a: &mut App, timer: &Timer| {
        a.handle(Event::Timer(timer.clone()));
        a.refresh_status();
        screen(a, 100, 40)
    };
    assert_eq!(press(&mut a, KeyCode::F(12), KeyModifiers::NONE), Action::None);
    let s = page(&mut a, &timer);
    let has = |s: &[String], name: &str, value: &str| {
        s.iter().any(|l| l.trim_start().starts_with(name) && l.contains(value))
    };
    for (name, value) in [
        ("Status", "on        F7 Turn off"),
        ("Last run        2", " days ago  "),
        ("Update took", "1.6 seconds"),
        ("File", "/nonexistent"),
        ("Size", "not there yet"),
        ("Contents", "2 folders, 1 files"),
        ("Config file", "E Edit"),
        ("Location", "/angrysearch.toml"),
        ("Index from", "/"),
        ("Exclude", "nothing"),
        ("Network drives", "none"),
        ("Close on open", "no"),
        ("not responding", "1 files  /books"),
    ] {
        assert!(has(&s, name, value), "{name}: {s:#?}");
    }
    assert_eq!(press(&mut a, KeyCode::F(7), KeyModifiers::NONE), Action::Hourly(false));
    timer.always = false;
    assert!(has(&page(&mut a, &timer), "Status", "on, stops at logout   F7 Turn on"));
    (timer.on, timer.failed) = (false, true);
    let s = page(&mut a, &timer);
    assert!(
        has(&s, "Status", "off       F7 Turn on")
            && has(&s, "Last run", "failed")
            && !has(&s, "Next run", "")
    );
    assert_eq!(press(&mut a, KeyCode::F(7), KeyModifiers::NONE), Action::Hourly(true));
    let (button, edit) = (a.status.as_ref().unwrap().hourly, a.status.as_ref().unwrap().edit);
    let click = |column, row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    assert!(s[usize::from(button.y)].contains("F7 Turn on"));
    assert_eq!(a.mouse(click(button.x, button.y)), Action::Hourly(true));
    assert_eq!(a.mouse(click(button.x - 1, button.y)), Action::None);
    assert!(s[usize::from(edit.y)].contains("E Edit"));
    assert_eq!(a.mouse(click(edit.x, edit.y)), Action::Edit);
    assert_eq!(press(&mut a, KeyCode::Char('e'), KeyModifiers::NONE), Action::Edit);
    // Starting over is asked first, and only Y is a yes.
    let r = KeyCode::Char('r');
    let rebuild = a.status.as_ref().unwrap().rebuild;
    assert!(s[usize::from(rebuild.y)].contains("R Rebuild"));
    for no in [KeyCode::Esc, KeyCode::Enter, r] {
        assert_eq!(press(&mut a, r, KeyModifiers::NONE), Action::None);
        assert!(has(&page(&mut a, &timer), "Index  ", "Y Yes   any other key: no"));
        assert_eq!(press(&mut a, no, KeyModifiers::NONE), Action::None);
        assert!(a.status.as_ref().is_some_and(|s| !s.asking));
    }
    assert_eq!(press(&mut a, KeyCode::Char('y'), KeyModifiers::NONE), Action::None);
    press(&mut a, r, KeyModifiers::NONE);
    assert_eq!(press(&mut a, KeyCode::Char('y'), KeyModifiers::NONE), Action::Rebuild);
    assert_eq!(a.mouse(click(rebuild.x, rebuild.y)), Action::None);
    assert_eq!(a.mouse(click(rebuild.x, rebuild.y)), Action::Rebuild);
    a.session.updating = true;
    press(&mut a, r, KeyModifiers::NONE);
    assert!(!a.status.as_ref().unwrap().asking && !has(&page(&mut a, &timer), "Index  ", "Rebuild"));
    a.session.updating = false;
    a.settings_problem = "line 3\n  oh no".into();
    let s = page(&mut a, &timer);
    assert!(has(&s, "Mistake in the file", "") && has(&s, "oh no", ""));

    // Where it does not fit, it scrolls, and the buttons go along.
    assert!(!has(&screen(&mut a, 100, 10), "not responding", ""));
    press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    screen(&mut a, 100, 10);
    let moved = a.status.as_ref().unwrap();
    assert_eq!((moved.hourly.y, moved.edit.y), (0, edit.y - 1));
    press(&mut a, KeyCode::End, KeyModifiers::NONE);
    assert!(has(&screen(&mut a, 100, 10), "not responding", "/books"));
    assert_eq!(a.status.as_ref().unwrap().hourly, Rect::default());
    press(&mut a, KeyCode::Home, KeyModifiers::NONE);
    assert!(has(&screen(&mut a, 100, 10), "Status", ""));
    // Without the package there is nothing to turn on.
    let s = page(&mut a, &Timer::default());
    assert!(has(&s, "Status", "needs the installed package"));
    assert_eq!(press(&mut a, KeyCode::F(7), KeyModifiers::NONE), Action::None);

    // Only what is meant for the page has an effect.
    assert_eq!(press(&mut a, KeyCode::Char('x'), KeyModifiers::NONE), Action::None);
    assert_eq!(press(&mut a, KeyCode::Enter, KeyModifiers::NONE), Action::None);
    assert_eq!(press(&mut a, KeyCode::F(5), KeyModifiers::NONE), Action::Update);
    for (width, height) in [(1, 1), (20, 5), (300, 60)] {
        screen(&mut a, width, height);
    }
    assert_eq!(press(&mut a, KeyCode::Esc, KeyModifiers::NONE), Action::None);
    assert!(a.status.is_none() && a.input == "dune");
    assert_eq!(press(&mut a, KeyCode::Esc, KeyModifiers::NONE), Action::Quit);
}

#[test]
fn tells_at_the_start_that_updates_are_off() {
    let notice = |timer: Timer| {
        let mut a = app(&[b"dune"]);
        type_text(&mut a, "dune");
        a.handle(Event::Timer(timer));
        let line = screen(&mut a, 160, 8).swap_remove(7);
        // What is always there stays in its place.
        assert!(line.starts_with("1  ") && line.ends_with(" ago "), "{line}");
        let shown = line.contains("  hourly updates are off, F12 to turn on  |  indexed ");
        (a, shown)
    };
    let off = Timer { installed: true, ..Default::default() };
    assert!(!notice(Timer::default()).1 && !notice(Timer { on: true, always: true, ..off.clone() }).1);
    let (mut a, shown) = notice(off.clone());
    assert!(shown);
    a.session.notice = Instant::now().checked_sub(Duration::from_secs(2));
    assert!(screen(&mut a, 160, 8)[7].contains("hourly"));
    a.session.notice = Instant::now().checked_sub(Duration::from_secs(4));
    assert!(!screen(&mut a, 160, 8)[7].contains("hourly"));
    // Not again when turned off later.
    a.handle(Event::Timer(off));
    assert!(!screen(&mut a, 160, 8)[7].contains("hourly"));
}

#[test]
fn enter_uses_the_file_manager_if_there_is_one() {
    let mut a = app(&[b"dune"]);
    type_text(&mut a, "books");
    let (folder, file) = (b"/books".to_vec(), b"/books/dune".to_vec());
    let mut act = |fm: &str, in_yazi: bool, row, code, mods| {
        a.session.config.terminal.file_manager = fm.into();
        // Started by the shell function, or from yazi.
        (a.in_yazi, a.can_cd, a.selected) = (in_yazi, !in_yazi, row);
        press(&mut a, code, mods)
    };
    let (enter, none) = (KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(act("doublecmd --client -T", false, 0, enter, none), Action::Open(folder.clone()));
    assert_eq!(act("doublecmd --client -T", false, 1, enter, none), Action::OpenLocation(file.clone()));
    assert_eq!(act(" ", false, 1, enter, none), Action::GoTo(Kind::File, file.clone()));
    // Yazi goes on as it is, whatever is set.
    for fm in ["", "doublecmd", "yazi"] {
        assert_eq!(act(fm, true, 0, enter, none), Action::GoTo(Kind::Dir, folder.clone()));
        assert_eq!(act(fm, true, 1, enter, none), Action::GoTo(Kind::File, file.clone()));
    }
    // Those in the terminal need it for themselves.
    assert_eq!(act("/usr/bin/yazi", false, 0, enter, none), Action::Browse(folder.clone()));
    assert_eq!(act("yazi", false, 1, enter, none), Action::Browse(file.clone()));
    assert_eq!(act("mc -b", false, 1, enter, none), Action::Browse(folder.clone()));
    assert_eq!(act("yazi", false, 0, enter, KeyModifiers::ALT), Action::Browse(b"/".to_vec()));
    let ctrl_r = KeyCode::Char('r');
    assert_eq!(act("yazi", false, 0, ctrl_r, KeyModifiers::CONTROL), Action::Browse(folder));
    assert_eq!(act("yazi", false, 1, ctrl_r, KeyModifiers::CONTROL), Action::Open(file));
}
