//! Drawing. Only terminal palette colors are used, so it follows any theme.

use crate::app::App;
use angrysearch_core::config::config_path;
use angrysearch_core::{Access, Kind, SearchBy, SortBy};
use angrysearch_engine::show::{self, clean};
use angrysearch_engine::{HAD_PROBLEMS, Outcome, Row};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::ops::Range;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The keys worth telling, without those that do the same as Enter or nothing.
pub fn help(app: &App) -> String {
    let own_manager = !app.session.config.terminal.file_manager.trim().is_empty();
    let first: &[&str] = match (app.enter_goes(), app.can_open) {
        (true, true) if own_manager => &["Enter go there", "Ctrl+R open"],
        (true, true) => &["Enter go there", "Ctrl+R open", "Ctrl+O file manager"],
        (false, true) => &["Enter open", "Ctrl+O folder", "Ctrl+Y copy path"],
        // Without the setup it tells what is needed.
        (_, false) => &["Enter go there"],
    };
    [first, &["F1-F4 sort", "F5 update", "F8 name/regex", "F12 status"]].concat().join("  ")
}

pub fn draw(f: &mut Frame, app: &mut App) {
    draw_page(f, app);
    if app.bare_console {
        for cell in &mut f.buffer_mut().content {
            if let Some(sign) = console_sign(cell.symbol()) {
                cell.set_symbol(sign);
            }
            // Its blue is hardly readable on black, and bold does not help: a
            // color set after it takes it back.
            cell.fg = match cell.fg {
                Color::Blue => Color::LightBlue,
                Color::Red => Color::LightRed,
                other => other,
            };
        }
    }
}

/// For signs that the usual font of the Linux console does not have.
fn console_sign(symbol: &str) -> Option<&'static str> {
    match symbol.chars().next()? {
        '…' => Some("~"),
        // Control characters in names, see `clean`.
        '↵' | '\u{2400}'..='\u{2421}' => Some("?"),
        _ => None,
    }
}

fn draw_page(f: &mut Frame, app: &mut App) {
    if app.status.is_some() {
        return draw_status_page(f, app);
    }
    let [input, header, rows, path, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());
    app.rows_area = rows;
    app.keep_visible();

    draw_input(f, app, input);

    // Narrow terminals drop the date first, then the size.
    let size_w = if rows.width >= 60 { 10 } else { 0 };
    let date_w = if rows.width >= 90 { 17 } else { 0 };
    let columns = |area: Rect| -> [Rect; 4] {
        Layout::horizontal([
            Constraint::Fill(2),
            Constraint::Fill(3),
            Constraint::Length(size_w),
            Constraint::Length(date_w),
        ])
        .spacing(1)
        .areas(area)
    };
    let head = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let lit = Style::new().fg(Color::Red).add_modifier(Modifier::REVERSED);
    let cells = columns(header);
    app.columns = cells;
    let order = app.session.order;
    for (i, (title, area)) in ["Name", "Path", "Size", "Modified"].into_iter().zip(cells).enumerate() {
        let arrow = match SortBy::ALL[i] == order.by {
            true if order.descending => " ▼",
            true => " ▲",
            false => "",
        };
        // The one that is searched is a block in the color of the matches. Not
        // underlined, as the Linux console does that with a color of its own.
        let searched = i == if app.by == SearchBy::Path { 1 } else { 0 };
        let style = if searched { lit } else { head };
        let line = Line::from(vec![Span::styled(title, style), Span::styled(arrow, head)]);
        f.render_widget(if title == "Size" { line.right_aligned() } else { line }, area);
    }

    for y in 0..rows.height {
        let row = app.top + usize::from(y);
        let Some(Row { kind, path: full, offline, gone, locked, size, date, .. }) = app.session.row(row)
        else {
            break;
        };
        let offline = offline || locked;
        let area = Rect { y: rows.y + y, height: 1, ..rows };
        let selected = row == app.selected;
        if selected {
            f.render_widget(Line::default().style(Style::new().add_modifier(Modifier::REVERSED)), area);
        }
        let row_style =
            if selected { Style::new().add_modifier(Modifier::REVERSED) } else { Style::default() };

        let marks = app.session.highlights(&full);
        let slash = full.iter().rposition(|b| *b == b'/').unwrap_or(0);
        // The root folder has no name of its own.
        let name_range = if full.len() == 1 { 0..1 } else { slash + 1..full.len() };
        let name_style = match kind {
            _ if offline => Style::new().fg(Color::DarkGray),
            Kind::Dir => Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
            Kind::File => Style::default(),
        };
        let [name_a, path_a, size_a, date_a] = columns(area);
        let mut name = marked(&full, name_range, &marks, name_style);
        if kind == Kind::Dir && full.len() > 1 {
            name.push(Span::styled("/", name_style));
        }
        f.render_widget(Line::from(name).style(row_style), name_a);
        let dim = Style::new().add_modifier(Modifier::DIM);
        let folder = 0..slash.max(1);
        let from = tail_start(&full[folder.clone()], path_a.width);
        let mut folder_line = marked(&full, from..folder.end, &marks, dim);
        if from > 0 {
            folder_line.insert(0, Span::styled("…", dim));
        }
        f.render_widget(Line::from(folder_line).style(row_style), path_a);
        let style = if offline { Style::new().fg(Color::DarkGray) } else { Style::default() };
        let size = if gone { "gone".into() } else { size.map(show::size).unwrap_or_default() };
        f.render_widget(Line::styled(size, style).right_aligned().style(row_style), size_a);
        f.render_widget(
            Line::styled(date.map(show::date).unwrap_or_default(), style).style(row_style),
            date_a,
        );
    }

    if let Some(row) = app.session.row(app.selected) {
        let mark = if row.locked {
            "locked: "
        } else if row.offline {
            "offline: "
        } else {
            ""
        };
        let from = tail_start(&row.path, path.width.saturating_sub(mark.len() as u16));
        let dots = if from > 0 { "…" } else { "" };
        let text = format!("{mark}{dots}{}", clean(&row.path[from..]));
        f.render_widget(Line::styled(text, Style::new().fg(Color::Cyan)), path);
    }
    draw_status(f, app, status);
}

fn draw_input(f: &mut Frame, app: &App, area: Rect) {
    let mut area = area;
    let label = Span::styled(" REGEX ", Style::new().fg(Color::Black).bg(Color::Yellow));
    let label_w = label.width() as u16;
    // At the right edge, so that the text stays in place.
    if app.by == SearchBy::Regex && area.width > 2 * label_w {
        area.width -= label_w + 1;
        f.render_widget(label, Rect { x: area.right() + 1, width: label_w, ..area });
    }
    let prompt = Span::styled(">", Style::new().add_modifier(Modifier::BOLD));
    let prompt_w = prompt.width() as u16 + 1;
    f.render_widget(prompt, area);
    let text =
        Rect { x: area.x + prompt_w.min(area.width), width: area.width.saturating_sub(prompt_w), ..area };
    let before = app.input[..app.cursor].width() as u16;
    let shift = (before + 1).saturating_sub(text.width);
    f.render_widget(Paragraph::new(app.input.as_str()).scroll((0, shift)), text);
    f.set_cursor_position((text.x + before - shift, text.y));
}

fn draw_status_page(f: &mut Frame, app: &mut App) {
    let [page, bar] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(f.area());
    app.rows_area = page;
    let Some(status) = &app.status else { return };
    let top = status.top;
    let session = &app.session;
    let plain = Style::new();
    let bold = plain.add_modifier(Modifier::BOLD);
    let title = |text: &str| Line::from(Span::styled(text.to_string(), bold.fg(Color::Cyan)));
    let (good, bad) = (bold.fg(Color::Green), bold.fg(Color::Red));
    let (number, nothing) = (plain.fg(Color::Yellow), plain.fg(Color::DarkGray));
    let line = |name: &str, value: String, style: Style| {
        let name = Span::styled(format!("  {name:<16}"), Style::new().add_modifier(Modifier::DIM));
        Line::from(vec![name, Span::styled(value, style)])
    };

    let button = |row: &mut Line, y: usize, text: &'static str| {
        row.push_span("  ");
        let area = (row.width() as i32, y as i32 - i32::from(top), text.len() as u16);
        row.push_span(Span::styled(text, Style::new().fg(Color::Black).bg(Color::Cyan)));
        area
    };
    let mut hourly = None;
    let mut lines = vec![title("Hourly updates")];
    match &session.timer {
        None => lines.push(Line::raw("  asking systemd")),
        Some(timer) => {
            let (text, style) = match (timer.installed, timer.on, timer.always) {
                (false, ..) => ("not available, needs the installed package", bad),
                (_, true, true) => ("on     ", good),
                (_, true, false) => ("on, stops at logout", bad),
                (_, false, _) => ("off    ", bad),
            };
            let mut row = line("Status", text.into(), style);
            if let Some(on) = app.hourly_button() {
                let text = if on { " F7 Turn on " } else { " F7 Turn off " };
                hourly = Some(button(&mut row, lines.len(), text));
            }
            lines.push(row);
            let (text, style) = match timer.last {
                _ if timer.running => ("running now".into(), good),
                None => ("never".into(), nothing),
                Some(at) if timer.failed => {
                    (format!("{}, failed: journalctl --user -u angrysearch-update", show::age(at)), bad)
                }
                Some(at) => (show::age(at), plain),
            };
            lines.push(line("Last run", text, style));
            if let Some(took) = timer.took {
                lines.push(line("Update took", show::duration(took), number));
            }
            if let Some(at) = timer.next.filter(|_| timer.on) {
                lines.push(line("Next run", show::until(at), plain));
            }
        }
    }
    if !session.timer_problem.is_empty() {
        let width = usize::from(page.width).saturating_sub(2);
        let parts = wrapped(&clean(session.timer_problem.as_bytes()), width);
        lines.extend(parts.into_iter().map(|part| Line::styled(format!("  {part}"), bad)));
    }

    lines.push(Line::default());
    let mut row = title("Config file");
    row.push_span("     ");
    let edit = Some(button(&mut row, lines.len(), " E Edit "));
    lines.push(row);
    let file = config_path().unwrap_or_default();
    lines.push(line("Location", clean(file.as_os_str().as_encoded_bytes()), plain));
    if !app.editor_problem.is_empty() {
        lines.push(Line::styled(format!("  {}", clean(app.editor_problem.as_bytes())), bad));
    }
    if !app.settings_problem.is_empty() {
        lines.push(Line::styled("  Mistake in the file, still using the old settings:", bad));
        lines.extend(
            app.settings_problem.lines().map(|l| Line::styled(format!("  {}", clean(l.as_bytes())), bad)),
        );
    }
    let config = &session.config;
    let or = |text: String, empty: &str| match text.is_empty() {
        true => (empty.to_string(), nothing),
        false => (clean(text.as_bytes()), plain),
    };
    let paths: Vec<_> = config.network.iter().map(|p| p.to_string_lossy()).collect();
    let network = if config.include_network { ("all".into(), good) } else { or(paths.join(", "), "none") };
    let close = if config.terminal.close_on_open { ("yes".into(), good) } else { ("no".into(), nothing) };
    for (name, (value, style)) in [
        ("Index from", (clean(config.root.as_os_str().as_encoded_bytes()), plain)),
        ("Exclude", or(config.exclude.join(", "), "nothing")),
        ("Network drives", network),
        ("File manager", or(config.terminal.file_manager.clone(), "not set")),
        ("Close on open", close),
    ] {
        lines.push(line(name, value, style));
        if name == "Network drives" && !status.left_out.is_empty() {
            let paths: Vec<_> =
                status.left_out.iter().map(|p| clean(p.as_os_str().as_encoded_bytes())).collect();
            lines.push(line("  left out", paths.join(", "), nothing));
        }
    }

    lines.push(Line::default());
    let mut row = title("Index");
    let mut rebuild = None;
    if !session.updating {
        row.push_span("           ");
        let text = if status.asking { " Y Yes " } else { " R Rebuild " };
        rebuild = Some(button(&mut row, lines.len(), text));
        if status.asking {
            row.push_span("  any other key: no");
        }
    }
    lines.push(row);
    if status.asking {
        let warning = plain.fg(Color::Yellow);
        lines.push(Line::styled("  Delete the index and scan everything again?", warning));
        lines.push(Line::styled("  Forgets files in locked folders and on missing drives.", warning));
    }
    let (file, size) = session.index_file();
    lines.push(line("File", clean(file.as_os_str().as_encoded_bytes()), plain));
    lines.push(line("Size", size.map_or("not there yet".into(), show::size), number));
    if let Some(index) = &status.index {
        let (folders, files) = (show::thousands(index.dir_count()), show::thousands(index.file_count()));
        lines.push(line("Contents", format!("{folders} folders, {files} files"), number));
    }
    if let Some((at, problems)) = session.problems() {
        lines.push(line("Last problems", show::age(*at), plain.fg(Color::Yellow)));
        for problem in problems.lines() {
            let parts = wrapped(&clean(problem.as_bytes()), usize::from(page.width).saturating_sub(4));
            lines.extend(parts.into_iter().map(|part| Line::raw(format!("    {part}"))));
        }
    }
    if let Some(index) = &status.index {
        lines.extend([Line::default(), title("Drives")]);
        for (area, (_, files)) in index.areas().iter().zip(&status.counts) {
            let kind = if area.network { "network" } else { "local" };
            let access = app.session.access(area, index);
            let style = if matches!(access, Access::Offline(_)) { bad } else { good };
            let path = clean(area.path.as_os_str().as_encoded_bytes());
            lines.push(Line::from(vec![
                Span::styled(format!("  {:<16}", access.text()), style),
                Span::styled(
                    format!("{kind:<9}"),
                    if area.network { plain.fg(Color::Magenta) } else { plain },
                ),
                Span::raw(format!("{:<16}", show::age(area.scanned_at))),
                Span::styled(format!("{:>12} files  ", show::thousands(*files)), number),
                Span::styled(path, plain.fg(Color::Blue)),
            ]));
        }
    }
    // Scrolled too far, it is right the next time, which is at once.
    let last = (lines.len() as u16).saturating_sub(page.height);
    let more = top < last;
    if top > last {
        app.status.as_mut().unwrap().top = last;
        return draw_status_page(f, app);
    }
    f.render_widget(Paragraph::new(lines).scroll((top, 0)), page);

    let left = if session.updating { session.status() } else { String::new() };
    f.render_widget(Line::raw(left), bar);
    let help = Line::styled(
        if more { "Down more  F5 update  Esc back" } else { "F5 update  Esc back" },
        Style::new().add_modifier(Modifier::DIM),
    );
    if !session.updating || bar.width >= 90 {
        f.render_widget(help.right_aligned(), bar);
    }
    if let Some(status) = &mut app.status {
        let place = |button: Option<(i32, i32, u16)>| match button {
            Some((x, y, width)) if y >= 0 && y < i32::from(page.height) => {
                Rect { x: page.x + x as u16, y: page.y + y as u16, width, height: 1 }.intersection(page)
            }
            _ => Rect::default(),
        };
        (status.hourly, status.edit, status.rebuild) = (place(hourly), place(edit), place(rebuild));
    }
}

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let mut left = Line::default();
    let block = Style::new().fg(Color::Black).add_modifier(Modifier::BOLD);
    let outcome = app.session.outcome();
    if outcome == Some(Outcome::Problems) {
        left.push_span(Span::styled(format!(" ! {HAD_PROBLEMS} "), block.bg(Color::Red)));
        left.push_span("  ");
    }
    left.push_span(app.session.status());

    // The age of the index at the right edge, before it what matters less.
    let age = app.session.index_age();
    let quiet = Style::new().fg(Color::DarkGray);
    let mut right = Vec::new();
    if !age.is_empty() {
        let style = if outcome == Some(Outcome::Done) { block.bg(Color::Green) } else { Style::new() };
        right.push(Span::styled(format!(" {age} "), style));
    }
    let used = left.width() + 2;
    let fits = |parts: &[Span], more: usize| {
        used + parts.iter().map(Span::width).sum::<usize>() + more <= usize::from(area.width)
    };
    let others = [
        Span::raw(app.session.offline()),
        // Like files on drives that are not there.
        Span::styled(app.session.notice().unwrap_or_default(), quiet),
    ];
    for part in others {
        if part.width() > 0 && fits(&right, part.width() + 4) {
            right.splice(0..0, [part, Span::raw("  | ")]);
        }
    }
    f.render_widget(left, area);
    if !fits(&right, 0) {
        return;
    }
    let help = help(app);
    if fits(&right, help.width() + 3) {
        right.splice(0..0, [Span::styled(help, Style::new().add_modifier(Modifier::DIM)), Span::raw("   ")]);
    }
    f.render_widget(Line::from(right).right_aligned(), area);
}

/// In lines of this width, broken at spaces where possible.
fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_inclusive(' ') {
        if lines.last().unwrap().width() + word.trim_end().width() > width {
            lines.push(String::new());
        }
        for c in word.chars() {
            if c != ' ' && lines.last().unwrap().width() + c.width().unwrap_or(0) > width.max(2) {
                lines.push(String::new());
            }
            lines.last_mut().unwrap().push(c);
        }
    }
    lines.retain(|l| !l.is_empty());
    lines
}

/// Where to start so that the end of `path`, its telling part, fits after a `…`.
fn tail_start(path: &[u8], width: u16) -> usize {
    let width = usize::from(width);
    if clean(path).width() <= width {
        return 0;
    }
    let is_start = |i: &usize| path[*i] & 0xc0 != 0x80;
    (1..path.len()).filter(is_start).find(|i| clean(&path[*i..]).width() < width).unwrap_or(path.len())
}

fn marked(full: &[u8], part: Range<usize>, marks: &[Range<usize>], style: Style) -> Vec<Span<'static>> {
    let hit = style.fg(Color::Red).add_modifier(Modifier::BOLD).remove_modifier(Modifier::DIM);
    let mut out = Vec::new();
    let mut at = part.start;
    for m in marks {
        let (start, end) = (m.start.max(at), m.end.min(part.end));
        if start < end {
            out.push(Span::styled(clean(&full[at..start]), style));
            out.push(Span::styled(clean(&full[start..end]), hit));
            at = end;
        }
    }
    out.push(Span::styled(clean(&full[at..part.end]), style));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_end_of_long_paths() {
        assert_eq!(tail_start(b"/a/bcd", 6), 0);
        assert_eq!(tail_start(b"/a/bcd", 5), 2);
        assert_eq!(tail_start("/čč/é".as_bytes(), 4), 3);
        assert_eq!(tail_start(b"/abc", 0), 4);
    }
}
