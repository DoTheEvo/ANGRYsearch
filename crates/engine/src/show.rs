//! How values are written out, the same in every front end.

use crate::Timer;
use chrono::{DateTime, Datelike, Local, TimeZone};
use std::fmt::Display;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// File names may hold control characters, which must not reach a terminal and
/// would break lines in a window. Each gets a sign that tells which it is. The
/// window has the same in results.cpp.
pub fn clean(bytes: &[u8]) -> String {
    let sign = |c: char| match c {
        '\n' => '↵',
        '\0'..='\x1f' => char::from_u32(0x2400 + c as u32).expect("control pictures"),
        '\x7f' => '␡',
        _ if c.is_control() => '\u{fffd}',
        _ => c,
    };
    String::from_utf8_lossy(bytes).chars().map(sign).collect()
}

pub fn size(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let (mut value, mut unit) = (n as f64 / 1024.0, 0);
    while value >= 1023.95 && unit < 4 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", ["KiB", "MiB", "GiB", "TiB", "PiB"][unit])
}

fn local(unix_time: i64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp(unix_time, 0).map(|t| t.with_timezone(&Local))
}

/// Short, and as people say it.
pub fn date(unix_time: i64) -> String {
    local(unix_time).map(|t| date_seen_from(t, Local::now())).unwrap_or_default()
}

fn date_seen_from<Z: TimeZone<Offset: Display>>(t: DateTime<Z>, now: DateTime<Z>) -> String {
    let form = match now.date_naive().signed_duration_since(t.date_naive()).num_days() {
        0 => "Today %H:%M",
        1 => "Yesterday %H:%M",
        2.. if t.year() == now.year() => "%-d %b %H:%M",
        // Other years, and the future, which only a wrong clock can cause.
        _ => "%-d %b %Y",
    };
    t.format(form).to_string()
}

pub fn exact_date(unix_time: i64) -> String {
    local(unix_time).map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
}

pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Some lines on whether and when hourly updates run.
pub fn timer(timer: &Timer) -> String {
    if !timer.installed {
        return "Not available, needs the installed package.".into();
    }
    let state = match timer.on {
        true if timer.always => "On. Runs even when logged out.",
        true => "On. Stops at logout, turn off and on to fix.",
        false => "Off. Index changes only on Update.",
    };
    let mut lines = vec![state.to_string()];
    if timer.running {
        lines.push("Updating now.".into());
    }
    if let Some(last) = timer.last {
        let result = match timer.failed {
            true => ". Failed, see: journalctl --user -u angrysearch-update",
            false => "",
        };
        lines.push(format!("Last run: {}{result}", age(last)));
    } else {
        lines.push("Last run: never".into());
    }
    if let Some(took) = timer.took {
        lines.push(format!("Took: {}", duration(took)));
    }
    if let Some(next) = timer.next.filter(|_| timer.on) {
        lines.push(format!("Next run: {}", until(next)));
    }
    lines.join("\n")
}

pub fn duration(took: Duration) -> String {
    let seconds = took.as_secs();
    match seconds {
        0..10 => format!("{:.1} seconds", took.as_millis() as f64 / 1000.0),
        10..120 => format!("{seconds} seconds"),
        120..7200 => format!("{} min", seconds / 60),
        _ => format!("{} hours {} min", seconds / 3600, seconds / 60 % 60),
    }
}

pub fn until(unix_time: i64) -> String {
    format!("in {} min", (unix_time - now()).max(0) / 60 + 1)
}

pub fn age(unix_time: i64) -> String {
    if unix_time <= 0 {
        return "never".into();
    }
    let minutes = (now() - unix_time).max(0) / 60;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..120 => "1 hour ago".into(),
        120..2880 => format!("{} hours ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_get_signs() {
        assert_eq!(clean(b"\nDan\tiel\x1b\x7f"), "↵Dan␉iel␛␡");
        assert_eq!(clean("a\u{85}b".as_bytes()), "a\u{fffd}b");
        assert_eq!(clean(b"bad\xff"), "bad\u{fffd}");
    }

    #[test]
    fn dates_read_naturally() {
        let at = |text: &str| DateTime::parse_from_rfc3339(&format!("{text}:00+01:00")).unwrap();
        for (then, now, expected) in [
            ("2026-12-24T00:05", "2026-12-24T23:59", "Today 00:05"),
            ("2026-12-23T23:59", "2026-12-24T00:01", "Yesterday 23:59"),
            ("2026-12-22T09:30", "2026-12-24T00:01", "22 Dec 09:30"),
            ("2026-03-02T09:30", "2026-12-24T00:01", "2 Mar 09:30"),
            ("2026-12-31T20:00", "2027-01-01T10:00", "Yesterday 20:00"),
            ("2026-12-30T20:00", "2027-01-01T10:00", "30 Dec 2026"),
            ("2030-01-05T20:00", "2027-01-01T10:00", "5 Jan 2030"),
        ] {
            assert_eq!(date_seen_from(at(then), at(now)), expected);
        }
    }

    #[test]
    fn describes_the_timer() {
        assert!(timer(&Timer::default()).starts_with("Not available"));
        let off = Timer { installed: true, next: Some(now() + 60), ..Default::default() };
        assert_eq!(timer(&off).lines().count(), 2);
        let on = Timer { on: true, last: Some(now() - 600), next: Some(now() + 90), failed: true, ..off };
        let text = timer(&on);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].starts_with("Last run: 10 min ago. Failed"), "{text}");
        assert_eq!(lines[2], "Next run: in 2 min");
    }

    #[test]
    fn durations_read_naturally() {
        for (ms, expected) in [
            (1583, "1.6 seconds"),
            (45_900, "45 seconds"),
            (14 * 60_000, "14 min"),
            (125 * 60_000, "2 hours 5 min"),
        ] {
            assert_eq!(duration(Duration::from_millis(ms)), expected);
        }
    }

    #[test]
    fn ages_read_naturally() {
        for (minutes, expected) in [
            (0, "just now"),
            (59, "59 min ago"),
            (60, "1 hour ago"),
            (34 * 60, "34 hours ago"),
            (3 * 1440, "3 days ago"),
            (600 * 1440, "600 days ago"),
        ] {
            assert_eq!(age(now() - minutes * 60), expected);
        }
        assert_eq!(age(0), "never");
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1024), "1.0 KiB");
        assert_eq!(size(1024 * 1024 - 1), "1.0 MiB");
        assert_eq!(thousands(1234567), "1 234 567");
        assert_eq!(thousands(123), "123");
    }
}
