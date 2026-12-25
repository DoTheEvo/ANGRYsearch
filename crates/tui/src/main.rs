mod app;
mod caller;
mod other;
#[cfg(test)]
mod tests;
mod ui;

use angrysearch_core::index::Kind;
use angrysearch_core::{SearchBy, config, timer};
use angrysearch_engine::{Event, Session};
use app::{Action, App};
use caller::Caller;
use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event as Input,
    KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::error::Error;
use std::ffi::OsStr;
use std::io::{self, stdout};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// In the state folder.
const SORT_FILE: &str = "tui-sort";
/// There while names are searched instead of paths.
const NAMES_FILE: &str = "tui-names";

enum Msg {
    Quit,
    /// What came in at once. Nothing more is read until this is handled.
    Input(Vec<Input>),
    Work(Event),
}

type Res<T> = Result<T, Box<dyn Error>>;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let words: Vec<_> = args.iter().map(|a| a.to_str().unwrap_or_default()).collect();
    let caller = match words[..] {
        [] => None,
        ["--cd-file", _] => Some(Caller::Shell((&args[1]).into())),
        ["--yazi"] => Some(Caller::Yazi),
        ["--version" | "-V"] => return println!("angry {}", env!("CARGO_PKG_VERSION")),
        ["--hourly", when] => match timer::command(when) {
            Ok(text) => return println!("{text}"),
            Err(e) => {
                eprintln!("angry: {e}");
                std::process::exit(1);
            }
        },
        ["--shell"] => return print!("{}", caller::function_for_parent()),
        ["--shell", name] => match caller::function(name) {
            Some(text) => return print!("{text}"),
            None => {
                eprintln!("angry: --shell knows bash, zsh and fish");
                std::process::exit(2);
            }
        },
        _ => {
            let file = config::config_path().map(|p| p.display().to_string()).unwrap_or_default();
            return println!(
                "usage: angry [--yazi | --shell | --hourly on|off]\n\n\
                 --shell   for Enter to cd to the folder, add this to ~/.zshrc, ~/.bashrc\n          \
                 or ~/.config/fish/config.fish, then start with: angry\n            \
                 eval \"$(angry --shell)\"\n\
                 --yazi    for a key in yazi, Enter goes back to it\n\
                 --hourly  hourly index updates, even when logged out\n\n\
                 settings: {file}"
            );
        }
    };
    if let Err(e) = start(caller.as_ref()) {
        eprintln!("angry: {e}");
        std::process::exit(1);
    }
}

/// The caller, if any, is told where to go.
fn start(caller: Option<&Caller>) -> Res<()> {
    let (tx, rx) = channel();
    let work = tx.clone();
    // Fails on broken settings, so it comes before taking over the terminal.
    let mut session = Session::open(
        Arc::new(move |event| {
            let _ = work.send(Msg::Work(event));
        }),
        true,
    )?;
    if let Ok(text) = std::fs::read_to_string(config::state_path(SORT_FILE)?) {
        session.order = text.parse().unwrap_or_default();
    }
    if config::state_path(NAMES_FILE)?.exists() {
        session.start_by(SearchBy::Name);
    }

    let mut terminal = ratatui::try_init()?;
    // Lets terminals that support it report Shift+Enter.
    let enhanced = crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_input(enhanced);
        previous(info);
    }));
    let result = (|| {
        set_input(enhanced)?;
        let mut app = App::new(session);
        app.in_yazi = matches!(caller, Some(Caller::Yazi));
        app.can_cd = matches!(caller, Some(Caller::Shell(_)));
        app.can_open = other::is_installed("xdg-open");
        app.bare_console = std::env::var_os("TERM").is_some_and(|term| term == "linux");
        run(app, tx, rx, &mut terminal, enhanced)
    })();
    restore_input(enhanced);
    ratatui::restore();
    if let (Some((kind, path)), Some(caller)) = (result?, caller) {
        caller.go_to(kind, &path)?;
    }
    Ok(())
}

fn set_input(enhanced: bool) -> io::Result<()> {
    execute!(stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    if enhanced {
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
        execute!(stdout(), PushKeyboardEnhancementFlags(flags))?;
    }
    Ok(())
}

fn restore_input(enhanced: bool) {
    if enhanced {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), DisableMouseCapture, DisableBracketedPaste);
}

/// Returns where to go, if that was chosen.
fn run(
    mut app: App,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    terminal: &mut ratatui::DefaultTerminal,
    enhanced: bool,
) -> Res<Option<(Kind, Vec<u8>)>> {
    // Waiting for this, the thread does not take the input from an editor.
    let (handled, wait_handled) = channel();
    std::thread::spawn(move || {
        while let Ok(event) = crossterm::event::read() {
            let mut events = vec![event];
            while events.len() < 1000 && crossterm::event::poll(Duration::ZERO).unwrap_or(false) {
                events.extend(crossterm::event::read());
            }
            if tx.send(Msg::Input(events)).is_err() || wait_handled.recv().is_err() {
                return;
            }
        }
        // The terminal is gone, so there is nobody left to serve.
        let _ = tx.send(Msg::Quit);
    });
    loop {
        app.refresh_status();
        terminal.draw(|f| ui::draw(f, &mut app))?;
        app.session.refresh(app.top..app.top + usize::from(app.rows_area.height));
        // Wakes up on its own to show progress and notice a new index.
        let wait = Duration::from_millis(match app.session.outcome() {
            _ if app.session.updating => 100,
            Some(_) => 500,
            None if app.session.notice().is_some() => 500,
            None => 2000,
        });
        let mut next = match rx.recv_timeout(wait) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Timeout) => None,
            Err(e) => return Err(e.into()),
        };
        // Handle everything that is waiting before drawing again.
        while let Some(msg) = next {
            match msg {
                Msg::Quit => return Ok(None),
                Msg::Work(event) => {
                    app.handle(event);
                    if app.session.closing {
                        return Ok(None);
                    }
                }
                Msg::Input(events) => {
                    for event in events {
                        let action = match event {
                            Input::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
                            Input::Paste(text) => app.paste(&text),
                            Input::Mouse(m) => app.mouse(m),
                            _ => Action::None,
                        };
                        match action {
                            Action::Quit => return Ok(None),
                            Action::GoTo(kind, path) => return Ok(Some((kind, path))),
                            Action::Edit => edit(&mut app, terminal, enhanced)?,
                            Action::Browse(path) => {
                                let opening = app.session.config.terminal.clone();
                                let path = Path::new(OsStr::from_bytes(&path));
                                match lend(terminal, enhanced, || other::run(&opening.file_manager, path))? {
                                    Ok(()) if opening.close_on_open => return Ok(None),
                                    Ok(()) => {}
                                    Err(e) => app.session.note = e,
                                }
                            }
                            action => act(&mut app, action)?,
                        }
                    }
                    let _ = handled.send(());
                }
            }
            next = rx.try_recv().ok();
        }
        app.session.check_index();
    }
}

/// Leave the terminal to another program until that ends.
fn lend<T>(terminal: &mut ratatui::DefaultTerminal, enhanced: bool, run: impl FnOnce() -> T) -> Res<T> {
    terminal.show_cursor()?;
    restore_input(enhanced);
    ratatui::restore();
    let result = run();
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    set_input(enhanced)?;
    // Draws everything anew. Clearing the old one would ask the terminal where
    // the cursor is, and fail without an answer.
    *terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    Ok(result)
}

/// Let the user edit the settings, and use them.
fn edit(app: &mut App, terminal: &mut ratatui::DefaultTerminal, enhanced: bool) -> Res<()> {
    let file = config::config_path()?;
    // An editor would start with an empty file, without the explanations.
    let _ = config::create_defaults(&file);
    let result = lend(terminal, enhanced, || other::edit(&file))?;
    app.settings_problem = app.session.take_edited_config().err().map(|e| e.to_string()).unwrap_or_default();
    app.editor_problem = result.err().unwrap_or_default();
    Ok(())
}

fn remember_names(on: bool) -> std::io::Result<()> {
    let file = config::state_path(NAMES_FILE)?;
    if on {
        file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        return std::fs::write(&file, "");
    }
    match std::fs::remove_file(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn act(app: &mut App, action: Action) -> Res<()> {
    let session = &mut app.session;
    match action {
        Action::None | Action::Quit | Action::GoTo(..) | Action::Edit | Action::Browse(_) => {}
        Action::Search => {
            let before = session.next_start_by();
            session.search(&app.input, app.by);
            let by = session.next_start_by();
            if by != before
                && let Err(e) = remember_names(by == SearchBy::Name)
            {
                session.note = format!("could not remember the kind of search: {e}");
            }
        }
        Action::Sort(by) => {
            session.sort(session.order.choose(by));
            let file = config::state_path(SORT_FILE)?;
            let folder = file.parent().map_or(Ok(()), std::fs::create_dir_all);
            if let Err(e) = folder.and_then(|()| std::fs::write(&file, session.order.to_string())) {
                session.note = format!("could not remember the sort order: {e}");
            }
        }
        Action::Update => session.update(),
        Action::Rebuild => session.rebuild(),
        Action::Hourly(on) => session.set_hourly(on),
        Action::Open(path) => session.open_file(path),
        Action::OpenLocation(path) => session.open_folder(path),
        Action::Copy(path) => {
            execute!(stdout(), CopyToClipboard::to_clipboard_from(&path))?;
            session.note = "path sent to the clipboard".into();
        }
    }
    Ok(())
}
