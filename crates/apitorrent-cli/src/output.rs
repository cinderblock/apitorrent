//! What a person reads: tables, sizes, and speeds, as the web UI writes them.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{self, IsTerminal as _, Write as _};

use serde::Serialize;
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::problem::{Problem, Result};

/// How to answer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Output {
    /// JSON for scripts, instead of text for a person.
    pub(crate) json: bool,
}

impl Output {
    /// Print `value` as JSON, or what `text` writes for a person.
    pub(crate) fn show<T: Serialize>(self, value: &T, text: impl FnOnce() -> String) -> Result<()> {
        if self.json {
            let mut json = serde_json::to_string_pretty(value)
                .map_err(|e| Problem::Failed(format!("couldn't write JSON: {e}")))?;
            json.push('\n');
            print(&json)
        } else {
            print(&text())
        }
    }
}

/// Print to standard output. Whoever read it may have had enough (`| head`): that is fine.
pub(crate) fn print(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            Err(Problem::Failed(format!("couldn't write the output: {e}")))
        }
        _ => Ok(()),
    }
}

/// The terminal's width, or `None` when the output goes elsewhere and needn't fit.
pub(crate) fn width() -> Option<usize> {
    if !io::stdout().is_terminal() {
        return None;
    }
    terminal_size::terminal_size().map(|(w, _)| usize::from(w.0))
}

/// `text` without anything that could change what a terminal does or the order it shows text
/// in: a torrent's name is whatever its maker chose.
pub(crate) fn clean(text: &str) -> Cow<'_, str> {
    let unsafe_here = |c: char| {
        c.is_control()
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if text.contains(unsafe_here) {
        Cow::Owned(text.replace(unsafe_here, "\u{fffd}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// A column of a [`table`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Column {
    Left(&'static str),
    Right(&'static str),
    /// Cut short when the terminal is too narrow for the table.
    Shrinks(&'static str),
}

impl Column {
    fn title(self) -> &'static str {
        match self {
            Self::Left(t) | Self::Right(t) | Self::Shrinks(t) => t,
        }
    }
}

const GAP: usize = 2;
const NARROWEST: usize = 12;

/// Rows under titles, lined up. `fit` is the width to keep to, if any.
pub(crate) fn table(columns: &[Column], rows: &[Vec<String>], fit: Option<usize>) -> String {
    let rows: Vec<Vec<Cow<'_, str>>> = rows
        .iter()
        .map(|r| r.iter().map(|c| clean(c)).collect())
        .collect();
    let mut widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let cells = rows.iter().map(|r| r[i].width());
            cells.chain([c.title().width()]).max().unwrap_or(0)
        })
        .collect();
    let total = widths.iter().sum::<usize>() + GAP * columns.len().saturating_sub(1);
    let over = fit.map_or(0, |fit| total.saturating_sub(fit));
    if let Some(i) = columns.iter().position(|c| matches!(c, Column::Shrinks(_))) {
        widths[i] = widths[i].saturating_sub(over).max(NARROWEST.min(widths[i]));
    }
    let titles = columns.iter().map(|c| Cow::Borrowed(c.title())).collect();
    let mut out = String::new();
    for row in std::iter::once(&titles).chain(&rows) {
        let mut line = String::new();
        for ((cell, column), width) in row.iter().zip(columns).zip(&widths) {
            if !line.is_empty() {
                line.push_str("  ");
            }
            let cell = cut(cell, *width);
            let space = " ".repeat(width.saturating_sub(cell.width()));
            if matches!(column, Column::Right(_)) {
                line.extend([&space, &*cell]);
            } else {
                line.extend([&*cell, &space]);
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn cut(text: &str, width: usize) -> Cow<'_, str> {
    if text.width() <= width {
        return Cow::Borrowed(text);
    }
    let mut left = width.saturating_sub(1);
    let mut out: String = text
        .chars()
        .take_while(|c| {
            let w = c.width().unwrap_or(0);
            let fits = w <= left;
            left = left.saturating_sub(w);
            fits
        })
        .collect();
    out.push('…');
    Cow::Owned(out)
}

/// `name: value` lines, lined up. Values that are empty are left out.
pub(crate) fn facts(facts: &[(&str, String)]) -> String {
    let width = facts
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, _)| k.len() + 1)
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for (name, value) in facts.iter().filter(|(_, v)| !v.is_empty()) {
        let name = format!("{name}:");
        let _ = writeln!(out, "{name:width$}  {}", clean(value));
    }
    out
}

const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

#[allow(clippy::cast_precision_loss, reason = "shown with three digits")]
pub(crate) fn bytes(n: u64) -> String {
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = match value {
        _ if unit == 0 => 0,
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    format!("{value:.digits$} {}", UNITS[unit])
}

/// A speed, and nothing for none.
pub(crate) fn speed(bytes_per_second: u64) -> String {
    if bytes_per_second == 0 {
        String::new()
    } else {
        format!("{}/s", bytes(bytes_per_second))
    }
}

/// A speed limit, where 0 is none.
pub(crate) fn limit(bytes_per_second: u64) -> String {
    if bytes_per_second == 0 {
        "none".to_owned()
    } else {
        speed(bytes_per_second)
    }
}

/// Never 100% for something that isn't finished.
pub(crate) fn percent(fraction: f64) -> String {
    let p = fraction.clamp(0.0, 1.0) * 100.0;
    if p >= 100.0 {
        "100%".to_owned()
    } else {
        format!("{:.1}%", p.min(99.9))
    }
}

#[allow(clippy::cast_precision_loss, reason = "shown with two decimals")]
pub(crate) fn ratio(uploaded: u64, downloaded: u64) -> String {
    match (uploaded, downloaded) {
        (0, 0) => "0.00".to_owned(),
        (_, 0) => "∞".to_owned(),
        (u, d) => format!("{:.2}", u as f64 / d as f64),
    }
}

pub(crate) fn duration(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m:02}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// When something was, in this computer's time zone.
pub(crate) fn date(unix_ms: i64) -> String {
    jiff::Timestamp::from_millisecond(unix_ms).map_or_else(
        |_| unix_ms.to_string(),
        |t| {
            let here = t.to_zoned_datetime(jiff::tz::TimeZone::system());
            here.strftime("%Y-%m-%d %H:%M %Z").to_string()
        },
    )
}

/// How long until a time, or nothing once it is past.
pub(crate) fn until(unix_ms: i64) -> String {
    let left = unix_ms - jiff::Timestamp::now().as_millisecond();
    u64::try_from(left).map_or_else(|_| "now".to_owned(), |ms| duration(ms.div_ceil(1000)))
}

/// `1 torrent`, `2 torrents`.
pub(crate) fn downloads(n: usize) -> String {
    format!("{n} download{}", if n == 1 { "" } else { "s" })
}

/// A speed as a person types it: `500K`, `1.5M`, `2 MiB/s`; `0` and `none` for no limit.
/// `K` and `KB` are KiB, as everywhere here.
pub(crate) fn parse_speed(text: &str) -> std::result::Result<u64, String> {
    let bad = || {
        format!("`{text}` isn't a speed: write it as 500K, 1.5M, or none, in KiB and MiB a second")
    };
    let t = text.trim().to_ascii_lowercase();
    if t == "none" {
        return Ok(0);
    }
    let t = t.strip_suffix("/s").unwrap_or(&t);
    let digits = t
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(t.len());
    let (number, unit) = t.split_at(digits);
    let number: f64 = number.parse().map_err(|_| bad())?;
    let power = match unit.trim() {
        "" | "b" => 0,
        "k" | "kb" | "kib" => 1,
        "m" | "mb" | "mib" => 2,
        "g" | "gb" | "gib" => 3,
        _ => return Err(bad()),
    };
    // A bare number is most often meant as KiB, and would throttle to nearly nothing.
    if unit.is_empty() && number != 0.0 {
        return Err(format!("say what `{text}` is in: {text}K or {text}M"));
    }
    let bytes = number * 1024f64.powi(power);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked, and there is no sign to lose"
    )]
    if bytes < 1e15 {
        Ok(bytes.round() as u64)
    } else {
        Err(bad())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.00 KiB");
        assert_eq!(bytes(15 * 1024 * 1024 + 300_000), "15.3 MiB");
        assert_eq!(bytes(250 << 30), "250 GiB");
        assert_eq!(speed(0), "");
        assert_eq!(limit(0), "none");
        assert_eq!(limit(1 << 20), "1.00 MiB/s");
        assert_eq!(percent(1.0), "100%");
        assert_eq!(percent(0.99999), "99.9%");
        assert_eq!(percent(0.5), "50.0%");
        assert_eq!(ratio(3, 2), "1.50");
        assert_eq!(ratio(3, 0), "∞");
        assert_eq!(ratio(0, 0), "0.00");
        assert_eq!(duration(45), "45s");
        assert_eq!(duration(12 * 60 + 5), "12m");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(duration(2 * 86_400 + 4 * 3600), "2d 4h");
    }

    #[test]
    fn speeds_as_typed() {
        for (text, n) in [
            ("0", 0),
            ("none", 0),
            ("500K", 500 << 10),
            ("1.5M", 3 << 19),
            ("2 MiB/s", 2 << 20),
            ("1g", 1 << 30),
            ("800b", 800),
        ] {
            assert_eq!(parse_speed(text), Ok(n), "{text}");
        }
        for text in ["", "fast", "5", "-1K", "5T", "1.2.3M", "9999999G"] {
            assert!(parse_speed(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_table_lines_up_and_fits() {
        let columns = [
            Column::Left("ID"),
            Column::Shrinks("NAME"),
            Column::Right("SIZE"),
        ];
        let rows = vec![
            vec!["a".into(), "A name that is quite long".into(), "1 B".into()],
            vec!["b".into(), "日本語".into(), "20 KiB".into()],
        ];
        assert_eq!(
            table(&columns, &rows, None),
            "ID  NAME                         SIZE\n\
             a   A name that is quite long     1 B\n\
             b   日本語                     20 KiB\n"
        );
        assert_eq!(
            table(&columns, &rows, Some(26)),
            "ID  NAME              SIZE\n\
             a   A name that i…     1 B\n\
             b   日本語          20 KiB\n"
        );
        // It never gets narrower than something readable.
        let narrow = table(&columns, &rows, Some(5));
        assert!(narrow.contains("A name that…"), "{narrow}");
    }

    #[test]
    fn names_cannot_drive_the_terminal() {
        assert_eq!(clean("plain"), "plain");
        assert_eq!(clean("\x1b[2Jgone\n"), "\u{fffd}[2Jgone\u{fffd}");
        assert_eq!(clean("exe\u{202e}gnp"), "exe\u{fffd}gnp");
        assert!(!facts(&[("Name", "a\x07b".into())]).contains('\x07'));
    }

    #[test]
    fn empty_facts_are_left_out() {
        let f = [
            ("Name", "x".into()),
            ("Label", String::new()),
            ("A", "y".into()),
        ];
        assert_eq!(facts(&f), "Name:  x\nA:     y\n");
    }
}
