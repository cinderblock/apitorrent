//! The commands that show something: `list`, `show`, `stats`, and `limits`.

use std::cmp::Reverse;
use std::fmt::Write as _;

use apitorrent_types::bulk::BulkLimits;
use apitorrent_types::files::Reservation;
use apitorrent_types::speeds::{AltSpeedsRequest, AltSpeedsStatus};
use apitorrent_types::transfer::TransferHistory;
use apitorrent_types::{
    PortState, SessionStats, TorrentDetail, TorrentLimits, TorrentState, TorrentSummary,
};
use serde_json::{Value, json};
use url::Url;

use crate::api::Api;
use crate::args::{self, Limits, List, OnOff, Show, Sort, Torrents};
use crate::output::{
    self, Column, Output, bytes, date, duration, facts, limit, percent, ratio, speed, table,
};
use crate::problem::{Problem, Result};
use crate::torrents;

/// A torrent's state, as the web UI words it.
fn state(t: &TorrentSummary) -> String {
    if let Some(origin) = &t.waiting_in {
        return format!("In {}", origin.client);
    }
    if t.all_skipped {
        return "All files skipped".to_owned();
    }
    let word = match t.state {
        _ if t.low_space_on.is_some() => "Low space",
        _ if t.reservation == Some(Reservation::Reserving) => "Reserving space",
        TorrentState::Metadata => "Fetching metadata",
        TorrentState::Checking => "Checking",
        TorrentState::Downloading => "Downloading",
        TorrentState::Seeding => "Seeding",
        TorrentState::Paused => "Paused",
        TorrentState::Queued => "Queued",
        TorrentState::Error => "Error",
        TorrentState::Moving => "Moving",
    };
    let quiet = matches!(
        t.state,
        TorrentState::Paused | TorrentState::Error | TorrentState::Moving
    );
    if t.forced && !quiet {
        format!("{word} (forced)")
    } else {
        word.to_owned()
    }
}

fn is_in(t: &TorrentSummary, wanted: args::State) -> bool {
    let named = match t.state {
        TorrentState::Metadata => args::State::Metadata,
        TorrentState::Checking => args::State::Checking,
        TorrentState::Downloading => args::State::Downloading,
        TorrentState::Seeding => args::State::Seeding,
        TorrentState::Paused => args::State::Paused,
        TorrentState::Queued => args::State::Queued,
        TorrentState::Error => args::State::Error,
        TorrentState::Moving => args::State::Moving,
    };
    named == wanted
}

fn wanted(t: &TorrentSummary, args: &List) -> bool {
    let text = args.text.as_ref().map(|t| t.to_lowercase());
    (text.is_none_or(|text| t.name.to_lowercase().contains(&text)))
        && (args.state.is_empty() || args.state.iter().any(|s| is_in(t, *s)))
        && (args.label.as_ref()).is_none_or(|l| t.label.as_deref().unwrap_or_default() == l)
        && args.tag.iter().all(|tag| t.tags.contains(tag))
        && (args.tracker.as_ref()).is_none_or(|h| t.trackers.contains(&h.to_lowercase()))
}

#[allow(clippy::cast_precision_loss, reason = "only compared")]
fn share_ratio(t: &TorrentSummary) -> f64 {
    match (t.uploaded, t.downloaded) {
        (0, 0) => 0.0,
        (_, 0) => f64::INFINITY,
        (u, d) => u as f64 / d as f64,
    }
}

fn sort(all: &mut [TorrentSummary], by: Sort, reverse: bool) {
    match by {
        Sort::Added => all.sort_by_key(|t| Reverse(t.added_at)),
        Sort::Name => all.sort_by_key(|t| t.name.to_lowercase()),
        Sort::Size => all.sort_by_key(|t| Reverse(t.size)),
        Sort::Progress => all.sort_by(|a, b| a.progress.total_cmp(&b.progress)),
        Sort::Down => all.sort_by_key(|t| Reverse(t.download_rate)),
        Sort::Up => all.sort_by_key(|t| Reverse(t.upload_rate)),
        Sort::Ratio => all.sort_by(|a, b| share_ratio(b).total_cmp(&share_ratio(a))),
    }
    if reverse {
        all.reverse();
    }
}

/// How much of the ids to show, so that each still names one torrent.
fn id_length(all: &[TorrentSummary]) -> usize {
    let mut ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
    ids.sort_unstable();
    let shared = |a: &str, b: &str| a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let needed = ids.windows(2).map(|w| shared(w[0], w[1]) + 1);
    needed.max().unwrap_or(0).max(8)
}

pub(crate) async fn list(api: &Api, args: &List, out: Output) -> Result<()> {
    let all: Vec<TorrentSummary> = api.get("/torrents").await?;
    let length = id_length(&all);
    let mut shown: Vec<TorrentSummary> = all.into_iter().filter(|t| wanted(t, args)).collect();
    sort(&mut shown, args.sort, args.reverse);
    if args.ids {
        let ids = shown.iter().flat_map(|t| [t.id.as_str(), "\n"]);
        return output::print(&ids.collect::<String>());
    }
    out.show(&shown, || rows(&shown, length, output::width()))
}

fn rows(shown: &[TorrentSummary], id_length: usize, fit: Option<usize>) -> String {
    if shown.is_empty() {
        return "No torrents.\n".to_owned();
    }
    let columns = [
        Column::Left("ID"),
        Column::Shrinks("NAME"),
        Column::Left("STATE"),
        Column::Right("DONE"),
        Column::Right("SIZE"),
        Column::Right("DOWN"),
        Column::Right("UP"),
        Column::Right("RATIO"),
        Column::Left("LABEL"),
    ];
    let rows: Vec<Vec<String>> = shown
        .iter()
        .map(|t| {
            vec![
                t.id.chars().take(id_length).collect(),
                t.name.clone(),
                state(t),
                percent(t.progress),
                bytes(t.size),
                speed(t.download_rate),
                speed(t.upload_rate),
                ratio(t.uploaded, t.downloaded),
                t.label.clone().unwrap_or_default(),
            ]
        })
        .collect();
    let mut text = table(&columns, &rows, fit);
    let sum = |f: fn(&TorrentSummary) -> u64| shown.iter().map(f).sum::<u64>();
    let _ = writeln!(
        text,
        "\n{}, {}, down {}/s, up {}/s",
        output::torrents(shown.len()),
        bytes(sum(|t| t.size)),
        bytes(sum(|t| t.download_rate)),
        bytes(sum(|t| t.upload_rate)),
    );
    text
}

/// A tracker without the passkey its address may hold.
fn tracker(url: &str) -> String {
    let parsed = Url::parse(url).ok();
    match parsed
        .as_ref()
        .and_then(|u| Some((u.scheme(), u.host_str()?)))
    {
        Some((scheme, host)) => format!("{scheme}://{host}"),
        None => "(not an address)".to_owned(),
    }
}

pub(crate) async fn one(api: &Api, args: &Show, out: Output) -> Result<()> {
    let found = torrents::find(api, std::slice::from_ref(&args.torrent)).await?;
    let [t] = &found[..] else {
        return Err(Problem::Usage("name one torrent".into()));
    };
    let detail: TorrentDetail = api.get(&format!("/torrents/{}", t.id)).await?;
    out.show(&detail, || details(&detail, args.peers, output::width()))
}

fn details(d: &TorrentDetail, peers: bool, fit: Option<usize>) -> String {
    let t = &d.summary;
    let limits = shown_limits(&d.limits);
    let mut text = facts(&[
        ("Name", t.name.clone()),
        ("Id", t.id.clone()),
        ("State", state(t)),
        ("Error", t.error.clone().unwrap_or_default()),
        (
            "Done",
            format!("{} of {}", percent(t.progress), bytes(t.size)),
        ),
        ("Downloaded", with_speed(t.downloaded, t.download_rate)),
        ("Uploaded", with_speed(t.uploaded, t.upload_rate)),
        ("Ratio", ratio(t.uploaded, t.downloaded)),
        ("Peers", format!("{} ({} of them seeds)", t.peers, t.seeds)),
        ("Folder", t.save_path.clone()),
        ("Label", t.label.clone().unwrap_or_default()),
        ("Tags", t.tags.join(", ")),
        ("Limits", limits),
        ("Added", date(t.added_at)),
        ("Finished", t.completed_at.map(date).unwrap_or_default()),
        ("Seeded for", duration(d.seeding_secs)),
        ("Private", if t.private { "yes" } else { "no" }.to_owned()),
        ("Comment", d.comment.clone().unwrap_or_default()),
    ]);
    let files: Vec<Vec<String>> = d
        .files
        .iter()
        .map(|f| {
            let done = if f.priority == 0 {
                "skipped".to_owned()
            } else {
                percent(f.progress)
            };
            vec![f.path.clone(), bytes(f.length), done]
        })
        .collect();
    if !files.is_empty() {
        let columns = [
            Column::Shrinks("FILE"),
            Column::Right("SIZE"),
            Column::Right("DONE"),
        ];
        text.push('\n');
        text += &table(&columns, &files, fit);
    }
    let count = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    let trackers: Vec<Vec<String>> = d
        .tracker_status
        .iter()
        .map(|s| {
            let problem = s.error.clone().or_else(|| s.warning.clone());
            let next = s.next_announce_at.map(output::until).unwrap_or_default();
            vec![
                tracker(&s.url),
                count(s.seeders),
                count(s.leechers),
                next,
                problem.unwrap_or_default(),
            ]
        })
        .collect();
    if !trackers.is_empty() {
        let columns = [
            Column::Left("TRACKER"),
            Column::Right("SEEDS"),
            Column::Right("LEECHERS"),
            Column::Right("NEXT"),
            Column::Left("PROBLEM"),
        ];
        text.push('\n');
        text += &table(&columns, &trackers, None);
    }
    if peers && !d.peers.is_empty() {
        let columns = [
            Column::Left("PEER"),
            Column::Shrinks("CLIENT"),
            Column::Right("DONE"),
            Column::Right("DOWN"),
            Column::Right("UP"),
            Column::Left("FLAGS"),
        ];
        let rows: Vec<Vec<String>> = d
            .peers
            .iter()
            .map(|p| {
                vec![
                    p.address.clone(),
                    p.client.clone(),
                    percent(p.progress),
                    speed(p.download_rate),
                    speed(p.upload_rate),
                    p.flags.clone(),
                ]
            })
            .collect();
        text.push('\n');
        text += &table(&columns, &rows, fit);
    }
    text
}

fn with_speed(total: u64, rate: u64) -> String {
    match rate {
        0 => bytes(total),
        rate => format!("{}, {}", bytes(total), speed(rate)),
    }
}

/// A torrent's own limits in a line; nothing when it has none.
fn shown_limits(l: &TorrentLimits) -> String {
    let speeds = [("down", l.download_rate), ("up", l.upload_rate)];
    let speeds = speeds.into_iter().filter(|(_, rate)| *rate > 0);
    let counts = [
        ("connections", l.max_connections),
        ("upload slots", l.upload_slots),
    ];
    let counts = counts.into_iter().filter_map(|(what, n)| Some((what, n?)));
    speeds
        .map(|(way, rate)| format!("{way} {}", speed(rate)))
        .chain(counts.map(|(what, n)| format!("{n} {what}")))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) async fn stats(api: &Api, out: Output) -> Result<()> {
    let session: SessionStats = api.get("/stats").await?;
    let transfer: TransferHistory = api.get("/transfer?range=day").await?;
    let all: Vec<TorrentSummary> = api.get("/torrents").await?;
    let sum = |f: fn(&TorrentSummary) -> u64| all.iter().map(f).sum::<u64>();
    let (down, up) = (sum(|t| t.download_rate), sum(|t| t.upload_rate));
    let totals = &transfer.totals;
    let mut states: Vec<(String, usize)> = Vec::new();
    for t in &all {
        let s = state(t);
        match states.iter_mut().find(|(name, _)| *name == s) {
            Some((_, n)) => *n += 1,
            None => states.push((s, 1)),
        }
    }
    states.sort_by_key(|(_, n)| Reverse(*n));
    let value = json!({
        "downloadRate": down, "uploadRate": up, "torrents": all.len(),
        "session": session, "totals": totals,
    });
    out.show(&value, || {
        let states: Vec<String> = states
            .iter()
            .map(|(s, n)| format!("{n} {}", s.to_lowercase()))
            .collect();
        let torrents = if states.is_empty() {
            "none".to_owned()
        } else {
            format!("{} ({})", all.len(), states.join(", "))
        };
        let connections = match session.connection_stats {
            Some(c) if c.max > 0 => format!("{} of {}", session.connections, c.max),
            _ => session.connections.to_string(),
        };
        let since = date(totals.since);
        facts(&[
            ("Down", format!("{}/s", bytes(down))),
            ("Up", format!("{}/s", bytes(up))),
            ("Torrents", torrents),
            (
                "Downloaded",
                format!("{} since {since}", bytes(totals.downloaded)),
            ),
            ("Uploaded", bytes(totals.uploaded)),
            ("Ratio", ratio(totals.uploaded, totals.downloaded)),
            ("Connections", connections),
            (
                "DHT nodes",
                session
                    .dht_nodes
                    .map_or_else(|| "off".into(), |n| n.to_string()),
            ),
            ("Peer port", port(&session)),
            ("Speed limits", alternative(&session.alt_speeds)),
        ])
    })
}

fn port(s: &SessionStats) -> String {
    let families = [
        ("IPv4", &s.reachability.ipv4),
        ("IPv6", &s.reachability.ipv6),
    ];
    let seen: Vec<String> = families
        .into_iter()
        .filter_map(|(family, r)| {
            let state = match r.tcp.as_ref()?.state {
                PortState::Open => "open",
                PortState::Waiting => "not known yet",
                PortState::ProbablyClosed => "probably closed",
                PortState::Closed => "closed",
            };
            Some(format!("{family} {state}"))
        })
        .collect();
    if seen.is_empty() {
        s.peer_port.to_string()
    } else {
        format!("{} ({})", s.peer_port, seen.join(", "))
    }
}

fn alternative(s: &AltSpeedsStatus) -> String {
    if s.on {
        "the alternative ones".to_owned()
    } else {
        "the usual ones".to_owned()
    }
}

pub(crate) async fn limits(api: &Api, args: &Limits, out: Output) -> Result<()> {
    let changes = args.down.is_some()
        || args.up.is_some()
        || args.connections.is_some()
        || args.slots.is_some()
        || args.alternative.is_some();
    match (args.torrents.is_empty(), changes) {
        (true, false) => server_limits(api, out).await,
        (true, true) => {
            set_server_limits(api, args).await?;
            server_limits(api, out).await
        }
        (false, false) => torrent_limits(api, args, out).await,
        (false, true) => {
            let limits = BulkLimits {
                download_rate: args.down,
                upload_rate: args.up,
                max_connections: args.connections,
                upload_slots: args.slots,
            };
            let wanted = Torrents {
                torrents: args.torrents.clone(),
            };
            torrents::set_limits(api, &wanted, limits, out).await
        }
    }
}

/// The settings that are the server's limits, by their names in the API.
const SERVER_LIMITS: [&str; 3] = ["downloadRate", "uploadRate", "maxConnections"];

async fn server_limits(api: &Api, out: Output) -> Result<()> {
    let settings: Value = api.get("/settings").await?;
    let session: SessionStats = api.get("/stats").await?;
    let alt = &session.alt_speeds;
    let [down, up, connections] = SERVER_LIMITS.map(|k| settings[k].as_u64().unwrap_or(0));
    let value = json!({
        "downloadRate": down, "uploadRate": up, "maxConnections": connections, "altSpeeds": alt,
    });
    out.show(&value, || {
        let on = if alt.on { "on" } else { "off" };
        let alternative = format!(
            "{on} (down {}, up {})",
            limit(alt.download_rate),
            limit(alt.upload_rate)
        );
        let connections = match connections {
            0 => "any number".to_owned(),
            n => n.to_string(),
        };
        facts(&[
            ("Down", limit(down)),
            ("Up", limit(up)),
            ("Alternative", alternative),
            ("Connections", connections),
        ])
    })
}

async fn set_server_limits(api: &Api, args: &Limits) -> Result<()> {
    let new = [args.down, args.up, args.connections.map(u64::from)];
    if new.iter().any(Option::is_some) {
        // The settings are set as a whole. They stay JSON, so that a newer server's settings
        // that this version doesn't know aren't lost.
        let mut settings: Value = api.get("/settings").await?;
        for (name, value) in SERVER_LIMITS.into_iter().zip(new) {
            if let Some(value) = value {
                settings[name] = value.into();
            }
        }
        api.tell("PUT", "/settings", &settings).await?;
    }
    if let Some(alternative) = args.alternative {
        let on = alternative == OnOff::On;
        let _: AltSpeedsStatus = api
            .ask("PUT", "/alt-speeds", &AltSpeedsRequest { on })
            .await?;
    }
    Ok(())
}

async fn torrent_limits(api: &Api, args: &Limits, out: Output) -> Result<()> {
    let found = torrents::find(api, &args.torrents).await?;
    let mut all: Vec<(String, TorrentLimits)> = Vec::new();
    for t in &found {
        let d: TorrentDetail = api.get(&format!("/torrents/{}", t.id)).await?;
        all.push((t.name.clone(), d.limits));
    }
    let value: Vec<Value> = found
        .iter()
        .zip(&all)
        .map(|(t, (_, limits))| json!({ "id": t.id, "name": t.name, "limits": limits }))
        .collect();
    out.show(&value, || {
        let number = |n: Option<u32>| n.map_or_else(|| "default".to_owned(), |n| n.to_string());
        let rows: Vec<Vec<String>> = all
            .iter()
            .map(|(name, l)| {
                vec![
                    name.clone(),
                    limit(l.download_rate),
                    limit(l.upload_rate),
                    number(l.max_connections),
                    number(l.upload_slots),
                ]
            })
            .collect();
        let columns = [
            Column::Shrinks("NAME"),
            Column::Right("DOWN"),
            Column::Right("UP"),
            Column::Right("CONNECTIONS"),
            Column::Right("UPLOAD SLOTS"),
        ];
        table(&columns, &rows, output::width())
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::*;
    use crate::args::{Cli, Command};
    use crate::torrents::tests::torrent;

    fn list(line: &str) -> List {
        let line = std::iter::once("apitorrent").chain(line.split(' '));
        match Cli::try_parse_from(line).unwrap().command {
            Command::List(l) => l,
            _ => panic!("not a list"),
        }
    }

    #[test]
    fn filters() {
        let mut t = torrent("aa", "Big Film");
        t.label = Some("films".into());
        t.tags = vec!["a".into(), "b".into()];
        t.trackers = vec!["t.example".into()];
        for (line, yes) in [
            ("list", true),
            ("list film", true),
            ("list tv", false),
            ("list --state seeding,paused", true),
            ("list --state stopped", false),
            ("list --label films", true),
            ("list --label tv", false),
            ("list --label=", false),
            ("list --tag a --tag b", true),
            ("list --tag a --tag c", false),
            ("list --tracker T.example", true),
            ("list --tracker u.example", false),
        ] {
            assert_eq!(wanted(&t, &list(line)), yes, "{line}");
        }
        assert!(wanted(&torrent("aa", "x"), &list("list --label=")));
    }

    #[test]
    fn ids_are_as_long_as_they_need_to_be() {
        assert_eq!(id_length(&[]), 8);
        let ids = ["aaaaaaaaaa1", "aaaaaaaaaa2", "bbbbbbbbbbb"].map(|i| torrent(i, "x"));
        assert_eq!(id_length(&ids), 11);
    }

    #[test]
    fn passkeys_are_not_shown() {
        let url = "https://t.example:443/SECRET/announce?passkey=SECRET";
        assert_eq!(tracker(url), "https://t.example");
        assert_eq!(tracker("SECRET"), "(not an address)");
    }

    #[test]
    fn a_list_reads_well() {
        let mut t = torrent("abcdef0123", "One");
        t.upload_rate = 2048;
        assert_eq!(
            rows(&[t], 8, None),
            "ID        NAME  STATE    DONE      SIZE  DOWN          UP  RATIO  LABEL\n\
             abcdef01  One   Seeding  100%  1.00 KiB        2.00 KiB/s   2.00\n\
             \n1 torrent, 1.00 KiB, down 0 B/s, up 2.00 KiB/s\n"
        );
        assert_eq!(rows(&[], 8, None), "No torrents.\n");
    }
}
