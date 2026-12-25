//! State and key handling. Slow work is returned as an `Action` for `main`.

use crate::other;
use angrysearch_core::{Index, Kind, SearchBy, SortBy};
use angrysearch_engine::{Event, Session, left_out};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    Search,
    Sort(SortBy),
    Update,
    /// Delete the index and make a new one.
    Rebuild,
    /// Turn hourly updates on or off.
    Hourly(bool),
    /// Open the settings file in the editor of the user.
    Edit,
    Open(Vec<u8>),
    OpenLocation(Vec<u8>),
    /// Leave the terminal to the file manager, which is given this path.
    Browse(Vec<u8>),
    Copy(Vec<u8>),
    /// Quit, and go to this entry in what started this program.
    GoTo(Kind, Vec<u8>),
}

/// The page on the index and its updates.
pub struct Status {
    /// Folders and files of each area. Counting takes a moment, so once per index.
    pub counts: Vec<(usize, usize)>,
    pub index: Option<Arc<Index>>,
    /// Network drives that are not indexed.
    pub left_out: Vec<PathBuf>,
    /// When systemd was last asked.
    pub asked: Instant,
    /// The buttons: hourly updates, editing the settings, and rebuilding the index.
    pub hourly: Rect,
    pub edit: Rect,
    pub rebuild: Rect,
    /// Whether to really rebuild it is being asked.
    pub asking: bool,
    /// The first line shown. Drawing keeps it within the page.
    pub top: u16,
}

pub struct App {
    pub status: Option<Status>,
    /// Why the edited settings are not in use.
    pub settings_problem: String,
    pub editor_problem: String,
    pub session: Session,
    pub input: String,
    /// Byte position in `input`.
    pub cursor: usize,
    pub by: SearchBy,
    pub selected: usize,
    pub top: usize,
    /// The pending search was asked for, so the list starts from the top.
    pub reset_selection: bool,
    pub rows_area: Rect,
    /// Where the column titles are.
    pub columns: [Rect; 4],
    pub last_click: Option<(Instant, usize)>,
    /// Which of them waits to be told where to go: yazi, or a shell.
    pub in_yazi: bool,
    pub can_cd: bool,
    /// Whether there is a program that opens files, which servers do not have.
    pub can_open: bool,
    /// The Linux console itself, without a terminal program.
    pub bare_console: bool,
}

impl App {
    pub fn new(session: Session) -> App {
        App {
            status: None,
            settings_problem: String::new(),
            editor_problem: String::new(),
            by: session.next_start_by(),
            session,
            input: String::new(),
            cursor: 0,
            selected: 0,
            top: 0,
            reset_selection: false,
            rows_area: Rect::default(),
            columns: [Rect::default(); 4],
            last_click: None,
            in_yazi: false,
            can_cd: false,
            can_open: true,
            bare_console: false,
        }
    }

    /// To be called before drawing.
    pub fn refresh_status(&mut self) {
        let Some(status) = &mut self.status else { return };
        let same = match (&status.index, &self.session.index) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            status.index = self.session.index.clone();
            status.counts = status.index.as_ref().map(|i| i.area_counts()).unwrap_or_default();
        }
        if status.asked.elapsed() > Duration::from_secs(2) {
            status.asked = Instant::now();
            status.left_out = left_out(&self.session.config);
            self.session.check_timer();
        }
    }

    fn show_status(&mut self) {
        self.session.check_timer();
        self.status = Some(Status {
            counts: Vec::new(),
            index: None,
            left_out: left_out(&self.session.config),
            asked: Instant::now(),
            hourly: Rect::default(),
            edit: Rect::default(),
            rebuild: Rect::default(),
            asking: false,
            top: 0,
        });
    }

    /// Not during an update, which would have to end first.
    fn ask_to_rebuild(&mut self) {
        if let Some(status) = &mut self.status {
            status.asking = !self.session.updating;
        }
    }

    fn answer(&mut self, yes: bool) -> Action {
        if let Some(status) = &mut self.status {
            status.asking = false;
        }
        if yes { Action::Rebuild } else { Action::None }
    }

    fn scroll_status(&mut self, by: i32) {
        if let Some(status) = &mut self.status {
            status.top = (i32::from(status.top) + by).clamp(0, i32::from(u16::MAX)) as u16;
        }
    }

    /// What the button does, if there is one: whether it turns the updates on.
    pub fn hourly_button(&self) -> Option<bool> {
        self.session.timer.as_ref().filter(|t| t.installed).map(|t| !(t.on && t.always))
    }

    pub fn count(&self) -> usize {
        self.session.count()
    }

    pub fn handle(&mut self, event: Event) {
        let selected = self.session.entry(self.selected);
        let changed = self.session.handle(event);
        if !changed {
            return;
        }
        if std::mem::take(&mut self.reset_selection) {
            self.selected = 0;
            self.top = 0;
        } else if let Some(row) = selected.and_then(|(kind, path)| self.session.row_of(kind, &path)) {
            // After an update, stay on the same entry at the same height.
            self.top = (self.top + row).saturating_sub(self.selected);
            self.selected = row;
        }
        self.select(self.selected);
    }

    fn select(&mut self, row: usize) {
        self.selected = row.min(self.count().saturating_sub(1));
        self.keep_visible();
    }

    pub fn keep_visible(&mut self) {
        let height = usize::from(self.rows_area.height).max(1);
        self.top = self.top.min(self.selected).max((self.selected + 1).saturating_sub(height));
        self.top = self.top.min(self.count().saturating_sub(height));
    }

    fn edited(&mut self) -> Action {
        self.reset_selection = true;
        Action::Search
    }

    fn sort(&mut self, by: SortBy) -> Action {
        self.reset_selection = true;
        Action::Sort(by)
    }

    fn on_selected(&self, make: fn(Vec<u8>) -> Action) -> Action {
        self.session.entry(self.selected).map_or(Action::None, |(_, path)| make(path))
    }

    /// Go to where the selected entry is, in what the user moves around with.
    fn enter(&mut self) -> Action {
        if self.in_yazi {
            return self.go_to();
        }
        if !self.session.config.terminal.file_manager.trim().is_empty() {
            return match self.session.entry(self.selected) {
                Some((Kind::File, _)) => self.show_location(),
                _ => self.open(),
            };
        }
        if self.can_cd {
            return self.go_to();
        }
        if !self.can_open && self.session.entry(self.selected).is_some() {
            self.session.note = "Enter needs a one-time setup to go there, see: angry --help".into();
            return Action::None;
        }
        self.open()
    }

    /// Or else Enter opens files.
    pub fn enter_goes(&self) -> bool {
        self.in_yazi || self.can_cd || !self.session.config.terminal.file_manager.trim().is_empty()
    }

    fn open(&self) -> Action {
        match self.session.entry(self.selected) {
            Some((Kind::Dir, path)) if self.browser().is_some() => Action::Browse(path),
            _ => self.on_selected(Action::Open),
        }
    }

    /// The folder that an entry is in.
    fn show_location(&self) -> Action {
        let Some(browser) = self.browser() else { return self.on_selected(Action::OpenLocation) };
        self.session.entry(self.selected).map_or(Action::None, |(kind, mut path)| {
            // Yazi puts the cursor on a file.
            if kind == Kind::Dir || browser != "yazi" {
                let end = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
                path.truncate(end.max(1));
            }
            Action::Browse(path)
        })
    }

    /// The file manager, if it runs in the terminal.
    fn browser(&self) -> Option<&str> {
        other::file_manager(&self.session.config.terminal.file_manager)
    }

    fn go_to(&mut self) -> Action {
        let Some((kind, path)) = self.session.entry(self.selected) else { return Action::None };
        if kind == Kind::Dir && self.session.row(self.selected).is_some_and(|r| r.gone) {
            self.session.note = "this folder is gone".into();
            return Action::None;
        }
        Action::GoTo(kind, path)
    }

    fn before_cursor(&self) -> usize {
        self.input[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    pub fn key(&mut self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let page = usize::from(self.rows_area.height).max(1);
        match key.code {
            KeyCode::Char('c' | 'q') if ctrl => return Action::Quit,
            KeyCode::F(5) => return Action::Update,
            // Any key but Y is a no.
            code if self.status.as_ref().is_some_and(|s| s.asking) => {
                return self.answer(matches!(code, KeyCode::Char('y' | 'Y')) && !ctrl && !alt);
            }
            KeyCode::Char('r' | 'R') if self.status.is_some() && !ctrl && !alt => self.ask_to_rebuild(),
            KeyCode::Esc | KeyCode::F(12) if self.status.is_some() => self.status = None,
            KeyCode::F(7) if self.status.is_some() => {
                return self.hourly_button().map_or(Action::None, Action::Hourly);
            }
            KeyCode::Char('e' | 'E') if self.status.is_some() && !ctrl && !alt => return Action::Edit,
            code if self.status.is_some() => {
                let page = page as i32;
                self.scroll_status(match code {
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    KeyCode::PageUp => -page,
                    KeyCode::PageDown => page,
                    KeyCode::Home => -i32::from(u16::MAX),
                    KeyCode::End => i32::from(u16::MAX),
                    _ => 0,
                });
            }
            KeyCode::F(12) => self.show_status(),
            KeyCode::Esc => return Action::Quit,
            KeyCode::F(n @ 1..=4) => return self.sort(SortBy::ALL[usize::from(n) - 1]),
            KeyCode::F(8) => {
                self.by = self.by.next();
                return self.edited();
            }
            KeyCode::Enter if shift || alt => return self.show_location(),
            KeyCode::Char('o') if ctrl => return self.show_location(),
            KeyCode::Enter => return self.enter(),
            KeyCode::Char('r') if ctrl => return self.open(),
            KeyCode::Char('y') if ctrl => return self.on_selected(Action::Copy),

            KeyCode::Up => self.select(self.selected.saturating_sub(1)),
            KeyCode::Down => self.select(self.selected + 1),
            KeyCode::PageUp => self.select(self.selected.saturating_sub(page)),
            KeyCode::PageDown => self.select(self.selected + page),
            KeyCode::Home if ctrl => self.select(0),
            KeyCode::End if ctrl => self.select(usize::MAX),

            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.len(),
            KeyCode::Left if ctrl => self.cursor = self.word_before(),
            KeyCode::Right if ctrl => {
                let rest = &self.input[self.cursor..];
                let after = rest.trim_start_matches(|c: char| !c.is_whitespace()).trim_start();
                self.cursor = self.input.len() - after.len();
            }
            KeyCode::Left => self.cursor = self.before_cursor(),
            KeyCode::Right => {
                self.cursor += self.input[self.cursor..].chars().next().map_or(0, char::len_utf8);
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.input.len(),
            KeyCode::Backspace if self.cursor > 0 && !ctrl && !alt => {
                let from = self.before_cursor();
                self.input.drain(from..self.cursor);
                self.cursor = from;
                return self.edited();
            }
            KeyCode::Delete if self.cursor < self.input.len() => {
                self.input.remove(self.cursor);
                return self.edited();
            }
            KeyCode::Char('u') if ctrl => {
                self.input.drain(..self.cursor);
                self.cursor = 0;
                return self.edited();
            }
            KeyCode::Char('w') if ctrl => return self.delete_word(),
            KeyCode::Backspace if ctrl || alt => return self.delete_word(),
            KeyCode::Char(c) if !ctrl && !alt => {
                self.input.insert(self.cursor, c);
                self.cursor += c.len_utf8();
                return self.edited();
            }
            _ => {}
        }
        Action::None
    }

    /// Where the word before the cursor starts.
    fn word_before(&self) -> usize {
        let kept = self.input[..self.cursor].trim_end();
        kept.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8())
    }

    fn delete_word(&mut self) -> Action {
        let from = self.word_before();
        self.input.drain(from..self.cursor);
        self.cursor = from;
        self.edited()
    }

    pub fn paste(&mut self, text: &str) -> Action {
        if self.status.is_some() {
            return Action::None;
        }
        let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        self.input.insert_str(self.cursor, &text);
        self.cursor += text.len();
        self.edited()
    }

    /// Double-click opens: the file on its name, the folder on its path.
    pub fn mouse(&mut self, event: MouseEvent) -> Action {
        if let Some(status) = &self.status {
            let hit = |area: Rect| area.contains((event.column, event.row).into());
            match event.kind {
                MouseEventKind::Down(MouseButton::Left) if hit(status.edit) => return Action::Edit,
                MouseEventKind::Down(MouseButton::Left) if hit(status.hourly) => {
                    return self.hourly_button().map_or(Action::None, Action::Hourly);
                }
                MouseEventKind::Down(MouseButton::Left) if hit(status.rebuild) => {
                    if status.asking {
                        return self.answer(true);
                    }
                    self.ask_to_rebuild();
                }
                MouseEventKind::ScrollDown => self.scroll_status(3),
                MouseEventKind::ScrollUp => self.scroll_status(-3),
                _ => {}
            }
            return Action::None;
        }
        let max_top = self.count().saturating_sub(usize::from(self.rows_area.height));
        match event.kind {
            MouseEventKind::ScrollDown => self.scroll((self.top + 3).min(max_top)),
            MouseEventKind::ScrollUp => self.scroll(self.top.saturating_sub(3)),
            MouseEventKind::Down(MouseButton::Left) if event.row == self.columns[0].y => {
                let hit = |area: &Rect| area.contains((event.column, event.row).into());
                if let Some(i) = self.columns.iter().position(hit) {
                    return self.sort(SortBy::ALL[i]);
                }
            }
            MouseEventKind::Down(MouseButton::Left)
                if self.rows_area.contains((event.column, event.row).into()) =>
            {
                let row = self.top + usize::from(event.row - self.rows_area.y);
                if row >= self.count() {
                    return Action::None;
                }
                self.selected = row;
                let double = self
                    .last_click
                    .take()
                    .is_some_and(|(at, r)| r == row && at.elapsed() < Duration::from_millis(400));
                if double {
                    let on_path = event.column >= self.columns[1].x;
                    return if on_path { self.show_location() } else { self.open() };
                }
                self.last_click = Some((Instant::now(), row));
            }
            _ => {}
        }
        Action::None
    }

    fn scroll(&mut self, top: usize) {
        self.top = top;
        let last = (top + usize::from(self.rows_area.height)).saturating_sub(1);
        self.selected = self.selected.clamp(top, last.max(top)).min(self.count().saturating_sub(1));
    }
}
