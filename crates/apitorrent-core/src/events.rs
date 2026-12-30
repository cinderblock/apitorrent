//! What happened to torrents, from the state store's changes: added, removed, changed state,
//! finished. And to files from links, which `downloads` tells by itself. Plugins get these (see `plugin_api`), and so does the program the daemon runs
//! (see `programs`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;
use tokio::time::Instant;

use apitorrent_plugin_api::AppEvent;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{TorrentState, TorrentSummary};

use crate::{Core, Key, Patch, now_ms};

/// How many events a slow receiver may fall behind before it skips some.
pub(crate) const BACKLOG: usize = 1024;

/// How long a new torrent is held back before it is announced. An import records where a
/// torrent came from just after adding it, and the event should say so.
const SETTLE: Duration = Duration::from_secs(1);

/// A stream of one space's events (`None`: every space's) from now on. Call inside the
/// daemon's tokio runtime.
pub(crate) fn stream(core: &Core, space: Option<SpaceId>) -> broadcast::Sender<AppEvent> {
    let (tx, _) = broadcast::channel(BACKLOG);
    // Subscribed here, not in the task, so nothing between the two is missed.
    // The time first: what finishes after the snapshot is news.
    let now = now_ms();
    let (snapshot, rx) = core.subscribe(space);
    let translator = Translator::new(&snapshot.torrents, now);
    tokio::spawn(translate(core.clone(), space, translator, rx, tx.clone()));
    tokio::spawn(pass_on(space, core.download_events(), tx.clone()));
    tx
}

/// The space of the file from a link that an event is about.
fn space_of(event: &AppEvent) -> Option<SpaceId> {
    match event {
        AppEvent::DownloadAdded { download }
        | AppEvent::DownloadFinished { download }
        | AppEvent::DownloadFailed { download } => Some(download.space),
        _ => None,
    }
}

/// The events of files from links.
async fn pass_on(
    space: Option<SpaceId>,
    mut from: broadcast::Receiver<AppEvent>,
    to: broadcast::Sender<AppEvent>,
) {
    loop {
        match from.recv().await {
            Ok(event) => {
                if space.is_none() || space_of(&event) == space {
                    let _ = to.send(event);
                }
            }
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                tracing::warn!(missed, "events of files from links fell behind");
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

async fn translate(
    core: Core,
    space: Option<SpaceId>,
    mut translator: Translator,
    mut rx: broadcast::Receiver<Arc<Patch>>,
    tx: broadcast::Sender<AppEvent>,
) {
    loop {
        let due = translator.next_due();
        let settled = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            patch = rx.recv() => match patch {
                Ok(patch) => {
                    if let Some(mine) = patch.for_space(space) {
                        // As of then, not now: it may have finished since, and that is news.
                        translator.apply(&mine.upserted, &mine.removed, mine.at);
                    }
                }
                // Fell behind the store: compare with how things are now. Only changes that
                // were undone in between are lost.
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "torrent events fell behind");
                    let now = now_ms();
                    let (snapshot, fresh) = core.subscribe(space);
                    rx = fresh;
                    translator.catch_up(&snapshot.torrents, now);
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            () = settled => {}
        }
        for event in translator.take(Instant::now()) {
            let _ = tx.send(event);
        }
    }
}

/// What is remembered about each torrent.
#[derive(Debug, Clone, Copy)]
struct Seen {
    state: TorrentState,
    completed: bool,
    /// Since when it has been watched, in Unix milliseconds.
    since: i64,
}

impl Seen {
    fn new(s: &TorrentSummary, since: i64) -> Self {
        Self {
            state: s.state,
            completed: s.completed_at.is_some(),
            since,
        }
    }
}

/// A new torrent that hasn't been announced yet.
#[derive(Debug)]
struct Arriving {
    due: Instant,
    latest: TorrentSummary,
    /// What happened to it since, to be told after it was added.
    later: Vec<AppEvent>,
}

#[derive(Debug, Default)]
struct Translator {
    known: HashMap<Key, Seen>,
    arriving: HashMap<Key, Arriving>,
    ready: Vec<AppEvent>,
}

fn key_of(s: &TorrentSummary) -> Key {
    Key::new(s.space, s.id.clone())
}

/// The events one updated summary means, given what was known before.
fn changes(before: Seen, now: &TorrentSummary) -> Vec<AppEvent> {
    let mut out = Vec::new();
    if before.state != now.state {
        out.push(AppEvent::TorrentStateChanged {
            torrent: now.clone(),
            previous: before.state,
        });
    }
    // By its completion date, which is stored, and not by its progress: that reads 0 for a
    // moment after every start, and during a check. A date from before it was watched was
    // brought over from another client.
    if !before.completed && now.completed_at.is_some_and(|at| at >= before.since) {
        out.push(AppEvent::TorrentFinished {
            torrent: now.clone(),
        });
    }
    out
}

impl Translator {
    fn new(torrents: &[TorrentSummary], now: i64) -> Self {
        Self {
            known: torrents
                .iter()
                .map(|s| (key_of(s), Seen::new(s, now)))
                .collect(),
            ..Self::default()
        }
    }

    fn apply(&mut self, upserted: &[TorrentSummary], removed: &[Key], now: i64) {
        for s in upserted {
            let key = key_of(s);
            let Some(before) = self.known.get(&key).copied() else {
                self.known.insert(key.clone(), Seen::new(s, now));
                self.arriving.insert(
                    key,
                    Arriving {
                        due: Instant::now() + SETTLE,
                        latest: s.clone(),
                        later: Vec::new(),
                    },
                );
                continue;
            };
            let events = changes(before, s);
            self.known.insert(key.clone(), Seen::new(s, before.since));
            if let Some(a) = self.arriving.get_mut(&key) {
                a.latest = s.clone();
                a.later.extend(events);
            } else {
                self.ready.extend(events);
            }
        }
        for key in removed {
            let announced = self.arriving.remove(key).is_none();
            if self.known.remove(key).is_some() && announced {
                self.ready
                    .push(AppEvent::TorrentRemoved { id: key.id.clone() });
            }
        }
    }

    /// Everything as it is now, after missing some patches.
    fn catch_up(&mut self, torrents: &[TorrentSummary], now: i64) {
        let present: HashSet<Key> = torrents.iter().map(key_of).collect();
        let gone: Vec<Key> = self
            .known
            .keys()
            .filter(|k| !present.contains(k))
            .cloned()
            .collect();
        self.apply(torrents, &gone, now);
    }

    fn next_due(&self) -> Option<Instant> {
        self.arriving.values().map(|a| a.due).min()
    }

    /// The events to send now, new torrents that have settled among them.
    fn take(&mut self, now: Instant) -> Vec<AppEvent> {
        let mut out = std::mem::take(&mut self.ready);
        let mut settled: Vec<(Instant, Key)> = self
            .arriving
            .iter()
            .filter(|(_, a)| a.due <= now)
            .map(|(k, a)| (a.due, k.clone()))
            .collect();
        settled.sort_by_key(|(due, _)| *due);
        for (_, key) in settled {
            if let Some(a) = self.arriving.remove(&key) {
                out.push(AppEvent::TorrentAdded { torrent: a.latest });
                out.extend(a.later);
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn summary(state: TorrentState, completed_at: Option<i64>) -> TorrentSummary {
        TorrentSummary {
            id: "aa".into(),
            space: 1,
            name: "x".into(),
            info_hash_v1: None,
            info_hash_v2: None,
            state,
            progress: 0.0,
            size: 1,
            pieces_have: 0,
            pieces_total: 1,
            downloaded: 0,
            uploaded: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            added_at: 0,
            completed_at,
            imported_at: None,
            label: None,
            tags: Vec::new(),
            save_path: String::new(),
            private: false,
            network: apitorrent_types::i2p::TorrentNetwork::Internet,
            error: None,
            certificate_problem: None,
            queue_position: 0,
            forced: false,
            group: None,
            superseded_by: None,
            superseded_by_update: false,
            waiting_in: None,
            leftover_in: None,
            root: None,
            unfinished_dir: None,
            low_space_on: None,
            reservation: None,
            all_skipped: false,
            trackers: Vec::new(),
            tracker_seeds: None,
            tracker_leechers: None,
            download_limit: 0,
            upload_limit: 0,
            seeding_secs: 0,
            library_bytes: 0,
        }
    }

    const START: i64 = 1000;

    fn kinds(events: &[AppEvent]) -> Vec<&'static str> {
        events
            .iter()
            .map(|e| match e {
                AppEvent::TorrentAdded { .. } => "added",
                AppEvent::TorrentRemoved { .. } => "removed",
                AppEvent::TorrentStateChanged { .. } => "state",
                AppEvent::TorrentFinished { .. } => "finished",
                AppEvent::DownloadAdded { .. }
                | AppEvent::DownloadFinished { .. }
                | AppEvent::DownloadFailed { .. } => "a file's",
            })
            .collect()
    }

    /// The events each summary brings, on top of `first`.
    fn after(first: &TorrentSummary, then: &[TorrentSummary]) -> Vec<Vec<&'static str>> {
        let mut t = Translator::new(std::slice::from_ref(first), START);
        then.iter()
            .map(|s| {
                t.apply(std::slice::from_ref(s), &[], START);
                kinds(&t.take(Instant::now()))
            })
            .collect()
    }

    #[test]
    fn a_download_finishes_once() {
        use TorrentState::{Checking, Downloading, Paused, Seeding};
        let done = Some(START + 5);
        assert_eq!(
            after(
                &summary(Downloading, None),
                &[
                    // Rate and progress ticks are not events.
                    summary(Downloading, None),
                    summary(Seeding, done),
                    summary(Paused, done),
                    summary(Checking, done),
                    // More files chosen, and here too.
                    summary(Downloading, done),
                    summary(Seeding, done),
                ]
            ),
            [
                vec![],
                vec!["state", "finished"],
                vec!["state"],
                vec!["state"],
                vec!["state"],
                vec!["state"],
            ]
        );
    }

    #[test]
    fn a_restart_is_not_a_finish() {
        // What a finished torrent looks like until its task has looked at its pieces.
        let mut starting = summary(TorrentState::Downloading, Some(5));
        starting.progress = 0.0;
        let mut ready = summary(TorrentState::Seeding, Some(5));
        ready.progress = 1.0;
        assert_eq!(after(&starting, &[ready]), [vec!["state"]]);
    }

    #[test]
    fn a_date_from_another_client_is_not_a_finish() {
        let seeding = |at| summary(TorrentState::Seeding, at);
        assert_eq!(
            after(&seeding(None), &[seeding(Some(START - 1))]),
            [Vec::<&str>::new()]
        );
    }

    #[test]
    fn a_new_torrent_is_announced_once_it_settled() {
        let mut t = Translator::new(&[], START);
        let first = summary(TorrentState::Checking, None);
        t.apply(std::slice::from_ref(&first), &[], START);
        assert!(t.take(Instant::now()).is_empty());
        let done = TorrentSummary {
            imported_at: Some(7),
            ..summary(TorrentState::Seeding, Some(START + 1))
        };
        t.apply(&[done], &[], START + 1);
        assert!(t.take(Instant::now()).is_empty());
        let events = t.take(t.next_due().unwrap());
        assert_eq!(kinds(&events), ["added", "state", "finished"]);
        assert!(
            matches!(&events[0], AppEvent::TorrentAdded { torrent } if torrent.imported_at == Some(7))
        );
        assert!(t.next_due().is_none());

        // One that is gone before that was never there.
        let other = TorrentSummary {
            id: "bb".into(),
            ..first
        };
        t.apply(&[other], &[], START);
        t.apply(&[], &[Key::new(1, "bb"), Key::new(1, "aa")], START);
        assert_eq!(kinds(&t.take(Instant::now() + SETTLE * 2)), ["removed"]);
    }

    /// A busy machine can get to a change only after what it is about has finished.
    #[tokio::test]
    async fn a_finish_is_told_however_late_the_changes_are_heard() {
        let root = tempfile::tempdir().unwrap();
        let core = Core::start(crate::CoreConfig {
            data_dir: root.path().join("data"),
            download_dir: root.path().join("downloads"),
            session: apitorrent_engine::SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..Default::default()
            },
        })
        .await
        .unwrap();
        let now = now_ms();
        let patch = |revision, at, summary| {
            Arc::new(Patch {
                revision,
                at,
                upserted: vec![summary],
                removed: Vec::new(),
            })
        };
        let (patches, rx) = broadcast::channel(8);
        for p in [
            patch(1, now - 1000, summary(TorrentState::Checking, None)),
            patch(
                2,
                now - 400,
                summary(TorrentState::Seeding, Some(now - 500)),
            ),
        ] {
            patches.send(p).unwrap();
        }
        let (tx, mut events) = broadcast::channel(8);
        let translator = Translator::new(&[], now - 2000);
        let task = tokio::spawn(translate(core.clone(), None, translator, rx, tx));
        let mut told = Vec::new();
        for _ in 0..3 {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv()).await;
            told.push(event.expect("told in time").unwrap());
        }
        assert_eq!(kinds(&told), ["added", "state", "finished"]);
        task.abort();
        core.shutdown().await.unwrap();
    }

    #[test]
    fn missed_patches_are_made_up_for() {
        let gone = TorrentSummary {
            id: "bb".into(),
            ..summary(TorrentState::Seeding, Some(1))
        };
        let mut t = Translator::new(&[summary(TorrentState::Downloading, None), gone], START);
        t.catch_up(&[summary(TorrentState::Seeding, Some(START))], START);
        assert_eq!(
            kinds(&t.take(Instant::now())),
            ["state", "finished", "removed"]
        );
    }
}
