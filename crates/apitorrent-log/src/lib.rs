//! apitorrent's logs in memory.
//!
//! [`Ring`] keeps the newest lines of a log; each plugin has one for its `console`. The
//! server's own log is one as well: [`init`] sends `tracing`'s events to the console and,
//! with secrets taken out ([`redact`]), to [`server_log`], for the log viewer in the web UI.
//! Nothing is written to disk here: the console, the journal, or the container's log is the
//! full record.

mod redact;
mod ring;

use std::fmt::Write as _;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use apitorrent_types::log::{LogEntry, LogLevel, ServerLogPage};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;

pub use redact::{HIDDEN, redact};
pub use ring::{Line, MAX_MESSAGE, Ring, cut};

/// The server's log keeps at most this many lines…
const MAX_LINES: usize = 8192;
/// …holding at most this much text.
const MAX_BYTES: usize = 1024 * 1024;

/// The server's own log: the newest lines since the program started.
#[derive(Debug)]
pub struct ServerLog {
    started: i64,
    ring: Ring<Kept>,
}

#[derive(Debug)]
struct Kept {
    time: i64,
    level: Level,
    target: Target,
    message: Box<str>,
}

#[derive(Debug)]
enum Target {
    /// Of a `tracing` event: known when the program was built.
    Fixed(&'static str),
    /// Of a line that came through the `log` crate.
    Named(Box<str>),
}

impl Target {
    fn name(&self) -> &str {
        match self {
            Self::Fixed(s) => s,
            Self::Named(s) => s,
        }
    }
}

impl Line for Kept {
    fn heap_bytes(&self) -> usize {
        let target = match &self.target {
            Target::Fixed(_) => 0,
            Target::Named(s) => s.len(),
        };
        self.message.len() + target
    }
}

impl Default for ServerLog {
    fn default() -> Self {
        Self {
            started: now_ms(),
            ring: Ring::new(MAX_LINES, MAX_BYTES),
        }
    }
}

impl ServerLog {
    /// The lines after number `after`, oldest first, or all that are kept.
    pub fn since(&self, after: Option<u64>) -> ServerLogPage {
        ServerLogPage {
            started: self.started,
            incomplete: self.ring.overflowed(),
            entries: self.ring.since(after.unwrap_or(0), |seq, l| LogEntry {
                seq,
                time: l.time,
                level: level(l.level),
                target: l.target.name().to_owned(),
                message: l.message.to_string(),
            }),
        }
    }

    /// Every line that is kept, as a text file: UTC time, level, where from, and message.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for l in self.ring.since(0, |_, l| {
            let time = jiff::Timestamp::from_millisecond(l.time).unwrap_or_default();
            format!(
                "{time:.3} {:>5} {}: {}\n",
                l.level,
                l.target.name(),
                l.message
            )
        }) {
            out.push_str(&l);
        }
        out
    }

    /// Bytes of heap memory the log holds.
    pub fn heap_bytes(&self) -> u64 {
        self.ring.heap_bytes()
    }
}

fn level(l: Level) -> LogLevel {
    match l {
        Level::ERROR => LogLevel::Error,
        Level::WARN => LogLevel::Warn,
        Level::INFO => LogLevel::Info,
        Level::DEBUG => LogLevel::Debug,
        Level::TRACE => LogLevel::Trace,
    }
}

/// Unix time in milliseconds.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// This program's log. `tracing` sends a program's events to one place, so there is one.
pub fn server_log() -> &'static ServerLog {
    static LOG: LazyLock<ServerLog> = LazyLock::new(ServerLog::default);
    &LOG
}

/// Send the program's log to the console and to [`server_log`], as far as `filter` lets it.
pub fn init(filter: tracing_subscriber::EnvFilter) {
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(Record(server_log()))
        .init();
}

/// The `tracing` layer that fills a [`ServerLog`].
#[derive(Debug, Clone, Copy)]
pub struct Record(pub &'static ServerLog);

impl<S: Subscriber> Layer<S> for Record {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        // A library's debug lines can hold whole requests, in forms nobody here has checked
        // for secrets. They go to the console alone.
        if *meta.level() > Level::INFO && !meta.target().starts_with("apitorrent") {
            return;
        }
        let mut text = Text::default();
        event.record(&mut text);
        let message = text.message + &text.fields;
        self.0.ring.push(Kept {
            time: now_ms(),
            level: *meta.level(),
            target: text
                .target
                .map_or(Target::Fixed(meta.target()), Target::Named),
            message: cut(redact(message.trim_start()).into_owned()).into_boxed_str(),
        });
    }
}

/// An event's text: its message, then ` name=value` for each field.
#[derive(Default)]
struct Text {
    message: String,
    fields: String,
    target: Option<Box<str>>,
}

impl Text {
    fn field(&mut self, name: &str, value: &dyn std::fmt::Debug) {
        // Writing to a `String` can't fail.
        let _ = if redact::is_secret_name(name) {
            write!(self.fields, " {name}={HIDDEN}")
        } else {
            write!(self.fields, " {name}={value:?}")
        };
    }
}

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => {
                let _ = write!(self.message, "{value:?}");
            }
            // Where a line of the `log` crate came from: `log.target`, `log.line`, …
            name if name.starts_with("log.") => {}
            name => self.field(name, value),
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message.push_str(value),
            "log.target" => self.target = Some(value.into()),
            name if name.starts_with("log.") => {}
            name => self.field(name, &value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_a_text_file() {
        let log = ServerLog::default();
        let line = |level, message: &str| Kept {
            time: 1_800_000_000_123,
            level,
            target: Target::Fixed("apitorrentd"),
            message: message.into(),
        };
        log.ring.push(line(Level::INFO, "started"));
        log.ring.push(line(Level::ERROR, "stopped"));
        assert_eq!(
            log.text(),
            "2027-01-15T08:00:00.123Z  INFO apitorrentd: started\n\
             2027-01-15T08:00:00.123Z ERROR apitorrentd: stopped\n"
        );
    }

    fn recorded(f: impl FnOnce()) -> ServerLogPage {
        let log: &'static ServerLog = Box::leak(Box::default());
        tracing::subscriber::with_default(tracing_subscriber::registry().with(Record(log)), f);
        assert!(log.heap_bytes() < 2 * 1024 * 1024, "{}", log.heap_bytes());
        log.since(None)
    }

    #[test]
    fn records_events() {
        let page = recorded(|| {
            tracing::info!(name = "Ubuntu", size = 5, "torrent {}", "added");
            tracing::warn!(error = %"no route", "could not connect");
            tracing::debug!(target: "apitorrent_engine::torrent", "a detail");
            tracing::debug!(target: "hyper::proto", "raw bytes");
            tracing::error!(target: "hyper::proto", "broken");
        });
        let said: Vec<_> = page
            .entries
            .iter()
            .map(|l| format!("{} {:?} {} | {}", l.seq, l.level, l.target, l.message))
            .collect();
        assert_eq!(
            said,
            [
                "1 Info apitorrent_log::tests | torrent added name=\"Ubuntu\" size=5",
                "2 Warn apitorrent_log::tests | could not connect error=no route",
                "3 Debug apitorrent_engine::torrent | a detail",
                "4 Error hyper::proto | broken",
            ]
        );
        assert!(page.started > 0 && page.entries[0].time >= page.started);
        assert!(!page.incomplete);
    }

    #[test]
    fn secrets_never_reach_the_log() {
        let secret = "0123456789abcdef0123456789abcdef";
        let page = recorded(|| {
            let url = format!("https://t.example.org/{secret}/announce");
            tracing::info!(%url, "announcing");
            tracing::info!("could not reach {url}");
            tracing::info!(token = secret, "signed in");
            tracing::info!(setup_token = ?Some(secret), "password=\"{secret} {secret}\"");
            tracing::info!(error = %format!("Authorization: Bearer {secret}"), "refused");
        });
        assert_eq!(page.entries.len(), 5);
        for l in page.entries {
            assert!(!l.message.contains(secret), "{}", l.message);
            assert!(l.message.contains(HIDDEN), "{}", l.message);
        }
    }

    #[test]
    fn cannot_grow_without_end() {
        let page = recorded(|| {
            for _ in 0..400 {
                tracing::info!("{}", "x".repeat(MAX_MESSAGE));
            }
        });
        assert!(page.incomplete);
        assert_eq!(page.entries.len(), MAX_BYTES / MAX_MESSAGE);
        let page = recorded(|| {
            for i in 0..=MAX_LINES {
                tracing::info!(i, "a short line");
            }
        });
        assert!(page.incomplete);
        assert_eq!(page.entries.len(), MAX_LINES);
    }
}
