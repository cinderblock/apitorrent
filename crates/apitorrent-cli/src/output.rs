//! What a person reads: tables, sizes, and speeds, as the web UI writes them.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{self, IsTerminal as _, Write as _};

use apitorrent_text::{Language, Text, current};
use serde::Serialize;
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::problem::{Problem, Result};

/// A sentence for the person at the terminal, in their language. It takes what
/// [`text!`](apitorrent_text::text) takes.
macro_rules! say {
    ($($t:tt)*) => {
        $crate::output::plain(&::apitorrent_text::text!($($t)*).shown())
    };
}

/// `text` without the invisible marks that a web page or an app needs: few terminals know what
/// to do with them, and some show a box.
pub(crate) fn plain(text: &str) -> String {
    text.replace(
        |c| matches!(c, apitorrent_text::DETAIL | '\u{2066}'..='\u{2069}'),
        "",
    )
}

/// What the server or a library of ours says, in the person's language.
pub(crate) fn text(t: &Text) -> String {
    plain(&t.shown())
}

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
                .map_err(|e| Problem::Failed(say!("couldn't write JSON"; e.to_string())))?;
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
            Err(Problem::Failed(say!("couldn't write the output"; e)))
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
#[derive(Debug, Clone)]
pub(crate) enum Column {
    Left(String),
    Right(String),
    /// Cut short when the terminal is too narrow for the table.
    Shrinks(String),
}

impl Column {
    fn title(&self) -> &str {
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

/// `name` and a colon, as the language writes it. A space and what it is about come after it.
pub(crate) fn labeled(name: impl std::fmt::Display) -> String {
    match current() {
        Some(Language::French) => format!("{name}\u{a0}:"),
        Some(Language::SimplifiedChinese) => format!("{name}："),
        _ => format!("{name}:"),
    }
}

/// `a, b, c`, as the language writes it.
pub(crate) fn listed(parts: &[String]) -> String {
    parts.join(match current() {
        Some(Language::Arabic) => "، ",
        Some(Language::SimplifiedChinese) => "、",
        _ => ", ",
    })
}

/// `name: value` lines, lined up. Values that are empty are left out.
pub(crate) fn facts(facts: &[(String, String)]) -> String {
    let there = facts.iter().filter(|(_, v)| !v.is_empty());
    let lines: Vec<(String, &str)> = there.map(|(k, v)| (labeled(k), v.as_str())).collect();
    let width = lines.iter().map(|(k, _)| k.width()).max().unwrap_or(0);
    let mut out = String::new();
    for (name, value) in lines {
        let space = " ".repeat(width - name.width());
        let _ = writeln!(out, "{name}{space}  {}", clean(value));
    }
    out
}

/// `value` with so many digits after the decimal separator of the language.
fn decimal(value: f64, digits: usize) -> String {
    let number = format!("{value:.digits$}");
    match current() {
        Some(
            Language::German
            | Language::Spanish
            | Language::French
            | Language::BrazilianPortuguese
            | Language::Russian,
        ) => number.replace('.', ","),
        _ => number,
    }
}

/// A percentage, given in percent.
fn percentage(value: f64, digits: usize) -> String {
    let number = decimal(value, digits);
    match current() {
        Some(Language::German | Language::Spanish | Language::French | Language::Russian) => {
            format!("{number}\u{a0}%")
        }
        _ => format!("{number}%"),
    }
}

#[allow(clippy::cast_precision_loss, reason = "shown with three digits")]
pub(crate) fn bytes(n: u64) -> String {
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < 5 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = match value {
        _ if unit == 0 => 0,
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    let unit = match unit {
        0 => say!("B"),
        1 => say!("KiB"),
        2 => say!("MiB"),
        3 => say!("GiB"),
        4 => say!("TiB"),
        _ => say!("PiB"),
    };
    format!("{} {unit}", decimal(value, digits))
}

/// A speed, which may be none: `0 B/s`.
pub(crate) fn rate(bytes_per_second: u64) -> String {
    say!("{size}/s", size = bytes(bytes_per_second))
}

/// A speed, and nothing for none.
pub(crate) fn speed(bytes_per_second: u64) -> String {
    if bytes_per_second == 0 {
        String::new()
    } else {
        rate(bytes_per_second)
    }
}

/// A speed limit, where 0 is none.
pub(crate) fn limit(bytes_per_second: u64) -> String {
    if bytes_per_second == 0 {
        say!("none")
    } else {
        speed(bytes_per_second)
    }
}

/// Never 100% for something that isn't finished.
pub(crate) fn percent(fraction: f64) -> String {
    let p = fraction.clamp(0.0, 1.0) * 100.0;
    if p >= 100.0 {
        percentage(100.0, 0)
    } else {
        percentage(p.min(99.9), 1)
    }
}

#[allow(clippy::cast_precision_loss, reason = "shown with two decimals")]
pub(crate) fn ratio(uploaded: u64, downloaded: u64) -> String {
    match (uploaded, downloaded) {
        (0, 0) => decimal(0.0, 2),
        (_, 0) => "∞".to_owned(),
        (u, d) => decimal(u as f64 / d as f64, 2),
    }
}

pub(crate) fn duration(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (d, h, m) {
        (0, 0, 0) => say!("{seconds}s", seconds),
        (0, 0, minutes) => say!("{minutes}m", minutes),
        (0, hours, m) => {
            say!("{hours}h {minutes}m", hours, minutes = format!("{m:02}"))
        }
        (days, hours, _) => say!("{days}d {hours}h", days, hours),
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
    u64::try_from(left).map_or_else(|_| say!("now"), |ms| duration(ms.div_ceil(1000)))
}

/// A speed as a person types it: `500K`, `1.5M`, `2 MiB/s`; `0` and `none` for no limit.
/// `K` and `KB` are KiB, as everywhere here.
pub(crate) fn parse_speed(text: &str) -> std::result::Result<u64, String> {
    let bad = || {
        say!(
            "`{text}` isn't a speed: write it as `500K`, `1.5M`, or `none`, in KiB and MiB a second",
            text = clean(text)
        )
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
        return Err(say!("say what `{text}` is in: {text}K or {text}M", text));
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
    use apitorrent_text::with_language;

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
            Column::Left("ID".into()),
            Column::Shrinks("NAME".into()),
            Column::Right("SIZE".into()),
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
        assert!(!facts(&[("Name".into(), "a\x07b".into())]).contains('\x07'));
    }

    #[test]
    fn empty_facts_are_left_out() {
        let f = [
            ("Name".into(), "x".into()),
            ("Label".into(), String::new()),
            ("A".into(), "y".into()),
        ];
        assert_eq!(facts(&f), "Name:  x\nA:     y\n");
    }

    #[test]
    fn numbers_as_the_language_writes_them() {
        let all = |l| {
            with_language(Some(l), || {
                [
                    bytes(1536),
                    rate(0),
                    percent(0.5),
                    ratio(3, 2),
                    labeled("a"),
                ]
            })
        };
        assert_eq!(
            all(Language::German),
            ["1,50 KiB", "0 B/s", "50,0\u{a0}%", "1,50", "a:"]
        );
        assert_eq!(
            all(Language::French),
            ["1,50 Kio", "0 o/s", "50,0\u{a0}%", "1,50", "a\u{a0}:"]
        );
        assert_eq!(
            all(Language::SimplifiedChinese),
            ["1.50 KiB", "0 B/s", "50.0%", "1.50", "a："]
        );
    }

    #[test]
    fn nothing_invisible_reaches_the_terminal() {
        for l in Language::ALL {
            let said = with_language(Some(l), || say!("couldn't write the output"; "EIO <a>"));
            assert!(said.ends_with("EIO <a>"), "{said}");
            assert!(said.chars().all(|c| !matches!(c, '\u{2060}'..='\u{2069}')));
        }
    }
}
