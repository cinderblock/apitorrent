//! `GET /metrics`: figures for Prometheus, in its text format.
//!
//! Signed in like the API (`authn::layer`), and nobody sees more than there:
//!
//! - **A space's figures** are for whoever may use the space. An API token gets its own space
//!   and no sign of any other.
//! - **The server's** are for server admins, as in the API. They name no space.
//! - **Each torrent's** are only there when asked for (`?torrents=true`), because every torrent
//!   adds a dozen series.
//!
//! No label holds an address of a tracker or an error, which may have a passkey in them.

use std::fmt::Write as _;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use apitorrent_types::spaces::Space;
use apitorrent_types::{PortState, SessionStats, TorrentState, TorrentSummary};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::space::{Here, server_admin};
use crate::space_routes::{principal, visible};

/// The text format's own version, not ours.
const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

const STATES: [(TorrentState, &str); 8] = [
    (TorrentState::Metadata, "metadata"),
    (TorrentState::Checking, "checking"),
    (TorrentState::Downloading, "downloading"),
    (TorrentState::Seeding, "seeding"),
    (TorrentState::Paused, "paused"),
    (TorrentState::Queued, "queued"),
    (TorrentState::Error, "error"),
    (TorrentState::Moving, "moving"),
];

#[derive(Debug, Deserialize)]
pub(crate) struct MetricsQuery {
    /// Each torrent's figures too.
    #[serde(default)]
    torrents: bool,
}

pub(crate) async fn handler(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Query(q): Query<MetricsQuery>,
) -> Response {
    let stats = std::collections::HashMap::new();
    let caller = match principal(&ctx) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let ids: Vec<_> = match visible(&s, caller, &stats) {
        Ok(v) => v.iter().map(|v| v.id).collect(),
        Err(r) => return r,
    };
    let mut spaces = s.core.spaces();
    spaces.retain(|space| ids.contains(&space.id));

    let mut m = Metrics::default();
    m.add(
        "apitorrent_build_info",
        Kind::Gauge,
        "The version, in a label. Always 1.",
        &[("version", env!("CARGO_PKG_VERSION"))],
        1,
    );
    if server_admin(&ctx).is_ok() {
        server(&mut m, &s, &s.core.session_stats(here.id()));
    }
    for space in &spaces {
        let torrents = s.core.list(Some(space.id));
        space_figures(&mut m, &s, space, &torrents);
        if q.torrents {
            for t in &torrents {
                torrent(&mut m, &space.slug, t);
            }
        }
    }
    (
        [
            (header::CONTENT_TYPE, CONTENT_TYPE),
            (header::CACHE_CONTROL, "no-store"),
        ],
        m.text(),
    )
        .into_response()
}

/// The whole server's figures.
fn server(m: &mut Metrics, s: &AppState, session: &SessionStats) {
    use Kind::{Counter, Gauge};
    let started = s.started_at;
    m.add(
        "apitorrent_start_time_seconds",
        Gauge,
        "When the server started, in seconds since 1970.",
        &[],
        started,
    );
    if let Some(p) = apitorrent_core::process_memory() {
        m.add(
            "apitorrent_memory_bytes",
            Gauge,
            "Physical memory the process uses.",
            &[],
            p,
        );
    }
    let mut gauge = |name, help, value: u64| m.add(name, Gauge, help, &[], value);
    gauge(
        "apitorrent_piece_memory_bytes",
        "Memory that pieces being downloaded use.",
        session.memory_used,
    );
    gauge(
        "apitorrent_piece_memory_limit_bytes",
        "The most memory that pieces being downloaded may use.",
        session.memory_limit,
    );
    gauge(
        "apitorrent_banned_addresses",
        "Addresses of banned peers.",
        session.banned.into(),
    );
    gauge(
        "apitorrent_alternative_speed_limits",
        "1 while the alternative speed limits are on.",
        session.alt_speeds.on.into(),
    );
    if let Some(c) = &session.connection_stats {
        gauge(
            "apitorrent_connection_limit",
            "The most peer connections at once, 0 for no limit.",
            c.max.into(),
        );
        gauge(
            "apitorrent_connection_slots",
            "Peer connections that are open or being opened. The limit is for these.",
            c.slots.into(),
        );
        let connections = "Open peer connections, by who opened them.";
        for (direction, n) in [("incoming", c.incoming), ("outgoing", c.outgoing)] {
            m.add(
                "apitorrent_connections",
                Gauge,
                connections,
                &[("direction", direction)],
                u64::from(n),
            );
        }
    }
    let total = s.core.transfer_totals(None);
    m.add(
        "apitorrent_downloaded_bytes_total",
        Counter,
        "Bytes downloaded, in all spaces.",
        &[],
        total.downloaded,
    );
    m.add(
        "apitorrent_uploaded_bytes_total",
        Counter,
        "Bytes uploaded, in all spaces.",
        &[],
        total.uploaded,
    );
}

/// A space's figures, and the peer port's and the DHT's on the network interfaces it uses.
fn space_figures(m: &mut Metrics, s: &AppState, space: &Space, torrents: &[TorrentSummary]) {
    use Kind::{Counter, Gauge};
    let slug = space.slug.as_str();
    for (state, name) in STATES {
        let n = torrents.iter().filter(|t| t.state == state).count();
        m.add(
            "apitorrent_space_torrents",
            Gauge,
            "Torrents, by state.",
            &[("space", slug), ("state", name)],
            u64::try_from(n).unwrap_or(u64::MAX),
        );
    }
    let sum = |f: fn(&TorrentSummary) -> u64| torrents.iter().map(f).sum::<u64>();
    let labels = [("space", slug)];
    let mut gauge = |name, help, value: u64| m.add(name, Gauge, help, &labels, value);
    gauge(
        "apitorrent_space_size_bytes",
        "Size of the torrents' files.",
        sum(|t| t.size),
    );
    gauge(
        "apitorrent_space_download_bytes_per_second",
        "Download speed.",
        sum(|t| t.download_rate),
    );
    gauge(
        "apitorrent_space_upload_bytes_per_second",
        "Upload speed.",
        sum(|t| t.upload_rate),
    );
    gauge(
        "apitorrent_space_peers",
        "Connected peers, seeds among them.",
        sum(|t| t.peers.into()),
    );
    gauge(
        "apitorrent_space_seeds",
        "Connected seeds.",
        sum(|t| t.seeds.into()),
    );
    let session = s.core.session_stats(space.id);
    if let Some(nodes) = session.dht_nodes {
        gauge(
            "apitorrent_space_dht_nodes",
            "Nodes the DHT knows, while it is on.",
            nodes.into(),
        );
    }
    let families = [
        ("ipv4", &session.reachability.ipv4),
        ("ipv6", &session.reachability.ipv6),
    ];
    for (family, r) in families {
        // Not known yet is neither.
        let open = match r.tcp.as_ref().map(|p| p.state) {
            Some(PortState::Open) => 1,
            Some(PortState::Closed | PortState::ProbablyClosed) => 0,
            Some(PortState::Waiting) | None => continue,
        };
        m.add(
            "apitorrent_space_peer_port_open",
            Gauge,
            "1 when peers on the internet can connect to the peer port, 0 when they probably \
             can't. Missing while it isn't known.",
            &[("space", slug), ("family", family)],
            open,
        );
    }
    let total = s.core.transfer_totals(Some(space.id));
    m.add(
        "apitorrent_space_downloaded_bytes_total",
        Counter,
        "Bytes downloaded. Removing a torrent takes nothing from it.",
        &labels,
        total.downloaded,
    );
    m.add(
        "apitorrent_space_uploaded_bytes_total",
        Counter,
        "Bytes uploaded. Removing a torrent takes nothing from it.",
        &labels,
        total.uploaded,
    );
}

fn torrent(m: &mut Metrics, space: &str, t: &TorrentSummary) {
    use Kind::{Counter, Gauge};
    let state = STATES.iter().find(|(s, _)| *s == t.state);
    m.add(
        "apitorrent_torrent_info",
        Gauge,
        "What a torrent is, in labels. Always 1.",
        &[
            ("space", space),
            ("id", &t.id),
            ("name", &t.name),
            ("label", t.label.as_deref().unwrap_or_default()),
            ("state", state.map_or("", |(_, name)| name)),
        ],
        1,
    );
    let labels = [("space", space), ("id", t.id.as_str())];
    m.add(
        "apitorrent_torrent_progress_ratio",
        Gauge,
        "How much of the wanted files is there, from 0 to 1.",
        &labels,
        t.progress,
    );
    let mut add = |name, kind, help, value: u64| m.add(name, kind, help, &labels, value);
    add(
        "apitorrent_torrent_size_bytes",
        Gauge,
        "Size of the torrent's files.",
        t.size,
    );
    add(
        "apitorrent_torrent_download_bytes_per_second",
        Gauge,
        "Download speed.",
        t.download_rate,
    );
    add(
        "apitorrent_torrent_upload_bytes_per_second",
        Gauge,
        "Upload speed.",
        t.upload_rate,
    );
    add(
        "apitorrent_torrent_peers",
        Gauge,
        "Connected peers, seeds among them.",
        t.peers.into(),
    );
    add(
        "apitorrent_torrent_seeds",
        Gauge,
        "Connected seeds.",
        t.seeds.into(),
    );
    add(
        "apitorrent_torrent_downloaded_bytes_total",
        Counter,
        "Bytes downloaded.",
        t.downloaded,
    );
    add(
        "apitorrent_torrent_uploaded_bytes_total",
        Counter,
        "Bytes uploaded.",
        t.uploaded,
    );
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    /// Goes up and down.
    Gauge,
    /// Only goes up.
    Counter,
}

struct Family {
    name: &'static str,
    /// Its description, type, and samples, as they are printed.
    text: String,
}

/// Metrics by name. A name's samples must be printed together, whatever order they come in.
#[derive(Default)]
struct Metrics(Vec<Family>);

impl Metrics {
    fn add(
        &mut self,
        name: &'static str,
        kind: Kind,
        help: &str,
        labels: &[(&str, &str)],
        value: impl std::fmt::Display,
    ) {
        let at = self.0.iter().position(|f| f.name == name);
        let at = at.unwrap_or_else(|| {
            let kind = match kind {
                Kind::Gauge => "gauge",
                Kind::Counter => "counter",
            };
            let text = format!("# HELP {name} {help}\n# TYPE {name} {kind}\n");
            self.0.push(Family { name, text });
            self.0.len() - 1
        });
        let text = &mut self.0[at].text;
        text.push_str(name);
        for (i, (label, value)) in labels.iter().enumerate() {
            text.push(if i == 0 { '{' } else { ',' });
            let _ = write!(text, "{label}=\"");
            escape(text, value);
            text.push('"');
        }
        if !labels.is_empty() {
            text.push('}');
        }
        let _ = writeln!(text, " {value}");
    }

    fn text(self) -> String {
        self.0.into_iter().map(|f| f.text).collect()
    }
}

/// Names come from strangers: one with a line break or a quote must not end the label.
fn escape(text: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '\\' => text.push_str(r"\\"),
            '"' => text.push_str("\\\""),
            '\n' => text.push_str(r"\n"),
            c => text.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_of_a_name_stay_together() {
        let mut m = Metrics::default();
        m.add("a_total", Kind::Counter, "As.", &[("x", "1")], 5);
        m.add("b", Kind::Gauge, "Bs.", &[], 0.25);
        m.add("a_total", Kind::Counter, "As.", &[("x", "2"), ("y", "")], 6);
        assert_eq!(
            m.text(),
            "# HELP a_total As.\n# TYPE a_total counter\na_total{x=\"1\"} 5\n\
             a_total{x=\"2\",y=\"\"} 6\n# HELP b Bs.\n# TYPE b gauge\nb 0.25\n"
        );
    }

    #[test]
    fn a_name_cannot_end_its_label() {
        let mut m = Metrics::default();
        let name = "x\"} 1\nfake_total{a=\"\\";
        m.add("n", Kind::Gauge, "N.", &[("name", name)], 1);
        let text = m.text();
        assert_eq!(text.lines().count(), 3, "{text}");
        let sample = text.lines().last();
        assert_eq!(sample, Some(r#"n{name="x\"} 1\nfake_total{a=\"\\"} 1"#));
    }
}
