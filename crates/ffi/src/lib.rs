//! C interface to the engine, for the Qt window. Declared in `gui/angry.h`,
//! which also says how to use it.

#![allow(clippy::missing_safety_doc)]

use angrysearch_core::config::{self, Opening, Style, Theme};
use angrysearch_core::{Config, Filter, Kind, Order, SearchBy, SortBy};
use angrysearch_engine::{Event, HAD_PROBLEMS, Session, network_drives, show};
use std::ffi::{OsStr, c_char, c_void};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

type Notify = extern "C" fn(*mut c_void);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text {
    data: *const c_char,
    len: usize,
}

impl Text {
    fn new(bytes: &[u8]) -> Text {
        Text { data: bytes.as_ptr().cast(), len: bytes.len() }
    }

    unsafe fn bytes<'a>(self) -> &'a [u8] {
        if self.len == 0 {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.data.cast(), self.len) }
    }
}

#[repr(C)]
pub struct Row {
    path: Text,
    name_start: usize,
    size: Text,
    date: Text,
    exact_date: Text,
    marks: *const usize,
    marks_len: usize,
    share: f32,
    is_dir: bool,
    offline: bool,
    locked: bool,
}

/// Lists have one entry per line.
#[repr(C)]
pub struct Settings {
    root: Text,
    exclude: Text,
    network: Text,
    file_manager: Text,
    include_network: bool,
    theme: i32,
    text_size: i32,
    close_on_open: bool,
    style: i32,
}

/// What the pointers in the last returned `Row` or `Text` refer to.
#[derive(Default)]
struct Lent {
    path: Vec<u8>,
    size: String,
    date: String,
    exact_date: String,
    marks: Vec<usize>,
    text: Vec<u8>,
    settings: [String; 4],
}

pub struct Angry {
    session: Session,
    events: Receiver<Event>,
    listener: Arc<Mutex<Option<Listener>>>,
    lent: Lent,
}

struct Listener {
    notify: Notify,
    context: *mut c_void,
}

// The window promises that `notify` may be called from any thread.
unsafe impl Send for Listener {}

impl Angry {
    fn lend(&mut self, text: Vec<u8>) -> Text {
        self.lent.text = text;
        Text::new(&self.lent.text)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_new(
    notify: Notify,
    context: *mut c_void,
    error: extern "C" fn(*mut c_void, Text),
) -> *mut Angry {
    let (tx, events) = channel();
    let listener = Arc::new(Mutex::new(Some(Listener { notify, context })));
    let shared = listener.clone();
    let out = Arc::new(Mutex::new(tx));
    let session = Session::open(
        Arc::new(move |event| {
            let _ = out.lock().unwrap().send(event);
            if let Some(l) = &*shared.lock().unwrap() {
                (l.notify)(l.context);
            }
        }),
        false,
    );
    match session {
        Ok(session) => Box::into_raw(Box::new(Angry { session, events, listener, lent: Lent::default() })),
        Err(e) => {
            *listener.lock().unwrap() = None;
            error(context, Text::new(e.to_string().as_bytes()));
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_free(a: *mut Angry) {
    if !a.is_null() {
        let a = unsafe { Box::from_raw(a) };
        // Threads may outlive this, but must not call the window any more.
        *a.listener.lock().unwrap() = None;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_poll(a: &mut Angry) -> bool {
    let mut changed = false;
    while let Ok(event) = a.events.try_recv() {
        changed |= a.session.handle(event);
    }
    changed
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_check_index(a: &mut Angry) {
    a.session.check_index();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_search(a: &mut Angry, text: Text, by: usize) {
    a.session.search(&String::from_utf8_lossy(unsafe { text.bytes() }), search_by(by));
}

fn search_by(by: usize) -> SearchBy {
    SearchBy::ALL.get(by).copied().unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_start_by(a: &mut Angry, by: usize) {
    a.session.start_by(search_by(by));
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_next_start_by(a: &Angry) -> usize {
    a.session.next_start_by() as usize
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_show_only(a: &mut Angry, filter: usize) {
    a.session.show_only(Filter::ALL.get(filter).copied().unwrap_or_default());
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_choose_column(a: &mut Angry, column: usize) {
    if let Some(by) = SortBy::ALL.get(column) {
        a.session.sort(a.session.order.choose(*by));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_sorted_column(a: &Angry) -> usize {
    SortBy::ALL.iter().position(|by| *by == a.session.order.by).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_sorted_descending(a: &Angry) -> bool {
    a.session.order.descending
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_order(a: &mut Angry) -> Text {
    a.lend(a.session.order.to_string().into_bytes())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_set_order(a: &mut Angry, order: Text) {
    let order: Order = String::from_utf8_lossy(unsafe { order.bytes() }).parse().unwrap_or_default();
    a.session.sort(order);
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_update(a: &mut Angry) {
    a.session.update();
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_rebuild(a: &mut Angry) {
    a.session.rebuild();
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_updating(a: &Angry) -> bool {
    a.session.updating
}

/// How the last update ended, while that is news: 0 not, 1 well, 2 with problems.
#[unsafe(no_mangle)]
pub extern "C" fn angry_outcome(a: &Angry) -> i32 {
    a.session.outcome().map_or(0, |o| o as i32)
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_outcome_text(a: &mut Angry) -> Text {
    a.lend(HAD_PROBLEMS.into())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_count(a: &Angry) -> usize {
    a.session.count()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_row(a: &mut Angry, row: usize, out: *mut Row) -> bool {
    let Some(r) = a.session.row(row) else { return false };
    let marks = a.session.highlights(&r.path);
    a.lent.marks = marks.into_iter().flat_map(|m| [m.start, m.end]).collect();
    let share = if r.gone || r.kind == Kind::Dir { 0.0 } else { a.session.share(r.size) };
    a.lent.size = if r.gone { "gone".into() } else { r.size.map(show::size).unwrap_or_default() };
    a.lent.date = r.date.map(show::date).unwrap_or_default();
    a.lent.exact_date = r.date.map(show::exact_date).unwrap_or_default();
    a.lent.path = r.path;
    let l = &a.lent;
    // The root folder has no name of its own.
    let slash = l.path.iter().rposition(|b| *b == b'/').unwrap_or(0);
    let row = Row {
        path: Text::new(&l.path),
        name_start: if l.path.len() == 1 { 0 } else { slash + 1 },
        size: Text::new(l.size.as_bytes()),
        date: Text::new(l.date.as_bytes()),
        exact_date: Text::new(l.exact_date.as_bytes()),
        marks: l.marks.as_ptr(),
        marks_len: l.marks.len(),
        share,
        is_dir: r.kind == Kind::Dir,
        offline: r.offline,
        locked: r.locked,
    };
    unsafe { out.write(row) };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_find(a: &Angry, path: Text, is_dir: bool) -> i64 {
    let kind = if is_dir { Kind::Dir } else { Kind::File };
    a.session.row_of(kind, unsafe { path.bytes() }).map_or(-1, |r| r as i64)
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_refresh(a: &mut Angry, first: usize, count: usize) {
    a.session.refresh(first..first.saturating_add(count));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_open(a: &Angry, path: Text) {
    a.session.open_file(unsafe { path.bytes() }.to_vec());
}

/// Whether the window should close, as the settings ask for after opening.
#[unsafe(no_mangle)]
pub extern "C" fn angry_closing(a: &Angry) -> bool {
    a.session.closing
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_edit_settings(a: &mut Angry) {
    a.session.edit_config();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_open_folder(a: &Angry, path: Text) {
    a.session.open_folder(unsafe { path.bytes() }.to_vec());
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_status(a: &mut Angry) -> Text {
    a.lend(a.session.status().into_bytes())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_index_age(a: &mut Angry) -> Text {
    a.lend(a.session.index_age().into_bytes())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_offline(a: &mut Angry) -> Text {
    a.lend(a.session.offline().into_bytes())
}

/// To be shown quietly behind the status for a moment, mostly empty.
#[unsafe(no_mangle)]
pub extern "C" fn angry_notice(a: &mut Angry) -> Text {
    a.lend(a.session.notice().unwrap_or_default().into())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_index_status(a: &mut Angry) -> Text {
    a.lend(a.session.index_status().into_bytes())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_style(a: &Angry) -> i32 {
    a.session.config.style as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_theme(a: &Angry) -> i32 {
    a.session.config.theme as i32
}

/// Reads them from the file again. Returns what went wrong, or empty.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_settings(a: &mut Angry, out: *mut Settings) -> Text {
    let problem = a.session.reload_config().err().map(|e| e.to_string());
    let c = &a.session.config;
    let network: Vec<_> = c.network.iter().map(|p| p.to_string_lossy()).collect();
    a.lent.settings = [
        c.root.to_string_lossy().into(),
        c.exclude.join("\n"),
        network.join("\n"),
        c.desktop.file_manager.clone(),
    ];
    let [root, exclude, network, file_manager] = a.lent.settings.each_ref().map(|s| Text::new(s.as_bytes()));
    let include_network = c.include_network;
    let theme = c.theme as i32;
    let text_size = text_size(c);
    let close_on_open = c.desktop.close_on_open;
    let style = c.style as i32;
    unsafe {
        out.write(Settings {
            root,
            exclude,
            network,
            file_manager,
            include_network,
            theme,
            text_size,
            close_on_open,
            style,
        })
    };
    a.lend(problem.unwrap_or_default().into_bytes())
}

/// Returns what went wrong, or empty.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_save_settings(a: &mut Angry, new: &Settings) -> Text {
    let string = |t: Text| String::from_utf8_lossy(unsafe { t.bytes() }).trim().to_string();
    let lines = |t: Text| -> Vec<String> {
        string(t).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
    };
    let config = Config {
        root: string(new.root).into(),
        exclude: lines(new.exclude),
        network: lines(new.network).into_iter().map(Into::into).collect(),
        include_network: new.include_network,
        desktop: Opening { file_manager: string(new.file_manager), close_on_open: new.close_on_open },
        terminal: a.session.config.terminal.clone(),
        style: match new.style {
            1 => Style::Soft,
            2 => Style::Terminal,
            3 => Style::Monokai,
            _ => Style::Ember,
        },
        theme: match new.theme {
            1 => Theme::Dark,
            2 => Theme::Light,
            _ => Theme::System,
        },
        text_size: new.text_size.max(0) as u32,
    };
    let problem = a.session.change_config(config).err().map(|e| e.to_string());
    a.lend(problem.unwrap_or_default().into_bytes())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_settings_path(a: &mut Angry) -> Text {
    a.lend(config::config_path().map(|p| p.into_os_string().into_vec()).unwrap_or_default())
}

/// The network drives mounted now, one per line.
#[unsafe(no_mangle)]
pub extern "C" fn angry_network_drives(a: &mut Angry) -> Text {
    let drives: Vec<_> = network_drives().iter().map(|p| p.to_string_lossy().into_owned()).collect();
    a.lend(drives.join("\n").into_bytes())
}

/// 1 if hourly updates are on, 0 if off, -1 if not available or not known yet.
#[unsafe(no_mangle)]
pub extern "C" fn angry_hourly(a: &Angry) -> i32 {
    a.session.timer.as_ref().filter(|t| t.installed).map_or(-1, |t| t.on.into())
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_check_timer(a: &Angry) {
    a.session.check_timer();
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_timer_status(a: &mut Angry) -> Text {
    a.lend(a.session.timer_status().into_bytes())
}

/// In points, 0 for the desktop's. Kept readable whatever the file says.
fn text_size(config: &Config) -> i32 {
    if config.text_size == 0 { 0 } else { config.text_size.clamp(6, 48) as i32 }
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_text_size(a: &Angry) -> i32 {
    text_size(&a.session.config)
}

#[unsafe(no_mangle)]
pub extern "C" fn angry_set_hourly(a: &mut Angry, on: bool) {
    a.session.set_hourly(on);
}

/// Empty if there is no home folder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn angry_state_path(a: &mut Angry, name: Text) -> Text {
    let name = OsStr::from_bytes(unsafe { name.bytes() }).to_string_lossy();
    let path = config::state_path(&name).map(|p| p.into_os_string().into_vec());
    a.lend(path.unwrap_or_default())
}
