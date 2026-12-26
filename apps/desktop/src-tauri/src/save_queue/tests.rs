use super::*;

use std::collections::VecDeque;

const FILE: &str = "/api/v1/torrents/0a9f/files/0/content";
const ZIP: &str = "/api/v1/torrents/0a9f/archive";
const MIB: usize = 1 << 20;

/// What a scripted server does with one question.
enum Does {
    /// It answers this, whatever was asked.
    Says(Result<Answer, NoAnswer>),
    /// It sends this many bytes of what was asked for, and breaks off.
    Sends(usize),
}

/// A server with one file.
struct Server {
    file: &'static [u8],
    tag: &'static str,
    /// It knows ranges and tags.
    parts: bool,
    /// What it does with the first questions. Then it answers them right, or not at all.
    first: VecDeque<Does>,
    silent: bool,
    asks: Vec<Ask>,
}

type Shared = Arc<Mutex<Server>>;

fn server(file: &'static [u8]) -> Shared {
    Arc::new(Mutex::new(Server {
        file,
        tag: "\"a\"",
        parts: true,
        first: VecDeque::new(),
        silent: false,
        asks: Vec::new(),
    }))
}

impl Server {
    fn answer(&mut self, ask: &Ask) -> Option<Result<Answer, NoAnswer>> {
        self.asks.push(ask.clone());
        let mut most = usize::MAX;
        match self.first.pop_front() {
            Some(Does::Says(answer)) => return Some(answer),
            Some(Does::Sends(n)) => most = n,
            None if self.silent => return None,
            None => {}
        }
        let size = self.file.len();
        let same = ask.tag.as_deref().is_none_or(|t| t == self.tag);
        let range = ask.range.as_deref().filter(|_| self.parts && same);
        let answer = if let Some(range) = range {
            let (from, to) = range
                .strip_prefix("bytes=")
                .unwrap()
                .split_once('-')
                .unwrap();
            let from: usize = from.parse().unwrap();
            if from >= size {
                return Some(Ok(Answer::of(416, &[])));
            }
            let to = to.parse().map_or(size, |n: usize| size.min(n + 1));
            Answer::of(206, &[&self.file[from..to][..most.min(to - from)]])
                .with_header("content-range", &format!("bytes {from}-{}/{size}", to - 1))
        } else {
            Answer::of(200, &[&self.file[..most.min(size)]])
                .with_header("content-length", &size.to_string())
        };
        Some(Ok(if self.parts {
            answer
                .with_header("etag", self.tag)
                .with_header("accept-ranges", "bytes")
        } else {
            answer
        }))
    }
}

fn links(server: &Shared) -> Links {
    let server = Arc::clone(server);
    Links {
        ask: Box::new(move |ask| {
            let answer = server.lock().unwrap().answer(&ask);
            Box::pin(async move {
                match answer {
                    Some(answer) => answer,
                    None => std::future::pending().await,
                }
            })
        }),
        tell: Box::new(|_| ()),
    }
}

fn script(server: &Shared, first: Vec<Does>) {
    server.lock().unwrap().first = first.into();
}

fn asks(server: &Shared) -> usize {
    server.lock().unwrap().asks.len()
}

/// The ranges that were asked for, and whether each was only wanted of the same file.
fn ranges(server: &Shared) -> Vec<(Option<String>, bool)> {
    let server = server.lock().unwrap();
    let all = server.asks.iter();
    all.map(|a| (a.range.clone(), a.tag.is_some())).collect()
}

fn some(range: &str, same: bool) -> (Option<String>, bool) {
    (Some(range.to_owned()), same)
}

fn saves(dir: &Path) -> Saves {
    Saves::with_retry(dir.join("saves.json"), Duration::from_millis(1))
}

fn add_from(saves: &Saves, id: u32, path: &str, to: PathBuf) {
    assert!(saves.is_new(id));
    let from = ("home".to_owned(), path.to_owned());
    saves.add(id, from, format!("file {id}"), to).unwrap();
}

fn add(saves: &Saves, id: u32, to: PathBuf) {
    add_from(saves, id, FILE, to);
}

fn states(saves: &Saves) -> Vec<(u32, Phase)> {
    let view = saves.view();
    view.saves.iter().map(|s| (s.id, s.state)).collect()
}

async fn wait_for(what: impl Fn() -> bool) -> bool {
    for _ in 0..1000 {
        if what() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

async fn until(saves: &Saves, expected: &[(u32, Phase)]) {
    if !wait_for(|| states(saves) == expected).await {
        assert_eq!(states(saves), expected);
    }
}

/// The names of all files but the queue's own.
fn files(dir: &Path) -> Vec<String> {
    let names = std::fs::read_dir(dir).unwrap();
    let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.filter(|n| !n.starts_with("saves.")).collect();
    names.sort_unstable();
    names
}

#[tokio::test]
async fn one_goes_on_where_it_broke_off() {
    use Does::{Says, Sends};
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    let server = server(b"abcdefgh");
    script(
        &server,
        vec![
            Sends(1),
            Sends(3),
            Says(Err(NoAnswer::Failed(Text::raw("no route")))),
            Says(Ok(Answer::of(502, &[b"bad gateway"]))),
            Sends(2),
        ],
    );
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    assert_eq!(files(dir.path()), ["a.bin"]);
    let three = || some("bytes=3-7", true);
    assert_eq!(
        ranges(&server),
        [
            some("bytes=0-0", false),
            some("bytes=0-7", true),
            three(),
            three(),
            three(),
            some("bytes=5-7", true)
        ]
    );
}

#[tokio::test]
async fn a_large_one_comes_in_parts() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.mkv");
    let film: Vec<u8> = (0..70 * MIB)
        .map(|n| u8::try_from(n / 1000 % 251).unwrap())
        .collect();
    let film: &'static [u8] = Vec::leak(film);
    let server = server(film);
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    until(&saves, &[(1, Phase::Done)]).await;
    assert!(std::fs::read(&to).unwrap() == film);
    assert_eq!(saves.view().saves[0].done, film.len() as u64);
    // The end comes third: a film's index may be there.
    let asked = ranges(&server);
    assert!(asked.len() > 8, "{asked:?}");
    let place = |r: &str| asked.iter().position(|(a, _)| a.as_deref() == Some(r));
    let first = place(&format!("bytes=0-{}", 4 * MIB - 1)).unwrap();
    let end = place(&format!("bytes={}-{}", 62 * MIB, 66 * MIB - 1)).unwrap();
    let rest = place(&format!("bytes={}-{}", 8 * MIB, 12 * MIB - 1)).unwrap();
    assert!(first < end && end < rest, "{asked:?}");
}

#[tokio::test]
async fn it_is_in_its_place_while_it_comes() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    let server = server(b"abcdefgh");
    script(&server, vec![Does::Sends(1), Does::Sends(3)]);
    server.lock().unwrap().silent = true;
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    assert!(wait_for(|| asks(&server) == 3).await);
    assert_eq!(std::fs::read(&to).unwrap(), b"abc\0\0\0\0\0");
    assert_eq!(files(dir.path()), ["a.bin"]);

    // Unless the user wants another name until then,
    saves.set_temporary_names(true);
    let named = dir.path().join("b.bin");
    add(&saves, 2, named.clone());
    assert!(!named.exists());
    assert_eq!(files(dir.path()).len(), 2);
    saves.set_temporary_names(false);
    // or it replaces a file.
    let old = dir.path().join("c.bin");
    std::fs::write(&old, "old").unwrap();
    add(&saves, 3, old.clone());
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
    for id in [1, 2, 3] {
        saves.remove(id);
    }
    assert!(wait_for(|| files(dir.path()) == ["c.bin"]).await);
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
}

#[tokio::test]
async fn one_that_replaces_another_does_so_when_it_is_whole() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    std::fs::write(&to, "old and longer").unwrap();
    let server = server(b"abcdefgh");
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    assert_eq!(files(dir.path()), ["a.bin"]);
}

#[tokio::test]
async fn one_that_changed_starts_over() {
    let dir = tempfile::tempdir().unwrap();
    for (n, path) in [(1, FILE), (2, ZIP)] {
        let to = dir.path().join(n.to_string());
        let server = server(b"abcdefgh");
        let mut first = vec![Does::Sends(6)];
        if path == FILE {
            first.insert(0, Does::Sends(1));
        }
        let there = first.len();
        script(&server, first);
        server.lock().unwrap().silent = true;
        let saves = saves(dir.path());
        saves.start(links(&server));
        add_from(&saves, n, path, to.clone());
        assert!(wait_for(|| asks(&server) > there).await);
        saves.stop(n);
        until(&saves, &[(n, Phase::Stopped)]).await;
        {
            let mut s = server.lock().unwrap();
            (s.file, s.tag, s.silent) = (b"xy", "\"b\"", false);
        }
        saves.retry(n);
        until(&saves, &[(n, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"xy", "{path}");
        saves.clear();
    }
}

#[tokio::test]
async fn a_zip_comes_in_one_go() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.zip");
    let server = server(b"abcdefgh");
    script(&server, vec![Does::Sends(3)]);
    let saves = saves(dir.path());
    saves.start(links(&server));
    add_from(&saves, 1, ZIP, to.clone());
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    assert_eq!(ranges(&server), [(None, false), some("bytes=3-", true)]);
}

#[tokio::test]
async fn what_has_no_tag_is_never_put_together() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    let server = server(b"wxyz");
    server.lock().unwrap().parts = false;
    script(&server, vec![Does::Sends(1), Does::Sends(2)]);
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"wxyz");
    let look = || some("bytes=0-0", false);
    assert_eq!(
        ranges(&server),
        [look(), (None, false), look(), (None, false)]
    );
}

#[tokio::test]
async fn an_empty_one_is_saved_too() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.txt");
    let server = server(b"");
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"");
}

#[tokio::test]
async fn they_keep_their_order_and_wait_their_turn() {
    use Phase::{Queued, Saving};
    let dir = tempfile::tempdir().unwrap();
    let server = server(b"");
    server.lock().unwrap().silent = true;
    let saves = saves(dir.path());
    saves.set_at_once(Some(1));
    saves.start(links(&server));
    for id in [7, 3, 5] {
        add(&saves, id, dir.path().join(id.to_string()));
    }
    assert!(!saves.is_new(3), "sent twice");
    let again = ("home".to_owned(), FILE.to_owned());
    let to = dir.path().join("3");
    assert!(saves.add(9, again, "3".to_owned(), to).is_err());
    until(&saves, &[(7, Saving), (3, Queued), (5, Queued)]).await;
    saves.set_at_once(None);
    until(&saves, &[(7, Saving), (3, Saving), (5, Saving)]).await;
    saves.set_at_once(Some(2));
    until(&saves, &[(7, Saving), (3, Saving), (5, Queued)]).await;
    saves.remove(7);
    until(&saves, &[(3, Saving), (5, Saving)]).await;
    saves.remove(3);
    saves.remove(5);
    let gone = wait_for(|| files(dir.path()).is_empty()).await;
    assert!(gone, "something is left behind");
}

#[tokio::test]
async fn they_go_on_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    let first = saves(dir.path());
    let there = server(b"abcdefgh");
    script(&there, vec![Does::Sends(1), Does::Sends(3)]);
    there.lock().unwrap().silent = true;
    first.start(links(&there));
    add(&first, 1, to.clone());
    assert!(wait_for(|| asks(&there) == 3).await);
    first.set_at_once(Some(5));
    first.set_temporary_names(true);

    // Its server isn't there at first.
    let second = saves(dir.path());
    assert_eq!(states(&second), [(1, Phase::Queued)]);
    let view = second.view();
    assert_eq!((view.at_once, view.temporary_names), (Some(5), true));
    let there = server(b"abcdefgh");
    script(&there, vec![Does::Says(Err(NoAnswer::Away))]);
    second.start(links(&there));
    until(&second, &[(1, Phase::Away)]).await;
    second.connected();
    until(&second, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    let three = || some("bytes=3-7", true);
    assert_eq!(ranges(&there), [three(), three()]);
    assert!(saves(dir.path()).view().saves.is_empty());
}

/// A list from before files came in parts.
#[tokio::test]
async fn an_older_list_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (to, part) = (dir.path().join("a.bin"), dir.path().join("x.part"));
    std::fs::write(&part, "abc and more").unwrap();
    let list = serde_json::json!({ "atOnce": 3, "saves": [{
        "id": 1, "profile": "home", "path": FILE, "name": "a.bin", "to": to, "part": part,
        "total": 8, "tag": "\"a\"", "safe": 3,
    }]});
    std::fs::write(dir.path().join("saves.json"), list.to_string()).unwrap();
    let saves = saves(dir.path());
    assert_eq!(saves.view().saves[0].done, 3);
    let server = server(b"abcdefgh");
    saves.start(links(&server));
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    assert_eq!(ranges(&server), [some("bytes=3-7", true)]);
    assert_eq!(files(dir.path()), ["a.bin"]);
}

#[tokio::test]
async fn a_stopped_one_keeps_what_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    let first = saves(dir.path());
    // It breaks off after three bytes, and then the server is silent.
    let there = server(b"abcdefgh");
    script(&there, vec![Does::Sends(1), Does::Sends(3)]);
    there.lock().unwrap().silent = true;
    first.start(links(&there));
    add(&first, 1, to.clone());
    assert!(wait_for(|| asks(&there) == 3).await);
    first.stop(1);
    until(&first, &[(1, Phase::Stopped)]).await;
    assert_eq!(&std::fs::read(&to).unwrap()[..3], b"abc");
    // None of these is the user going on with it, or giving it up.
    first.clear();
    first.connected();
    first.set_at_once(None);
    assert_eq!(states(&first), [(1, Phase::Stopped)]);

    // Nor is a restart.
    let second = saves(dir.path());
    let there = server(b"abcdefgh");
    second.start(links(&there));
    assert_eq!(states(&second), [(1, Phase::Stopped)]);
    assert_eq!(second.view().saves[0].done, 3);
    assert_eq!(asks(&there), 0);

    // Another file can't go there, and asking for the same one again goes on with it.
    let other = ("home".to_owned(), FILE.replace("/0/", "/1/"));
    assert!(second.add(2, other, "b".to_owned(), to.clone()).is_err());
    add(&second, 3, to.clone());
    until(&second, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    assert_eq!(ranges(&there), [some("bytes=3-7", true)]);
    assert_eq!(files(dir.path()), ["a.bin"]);
}

#[tokio::test]
async fn a_stopped_one_leaves_its_turn_to_the_next() {
    use Phase::{Queued, Saving, Stopped};
    let dir = tempfile::tempdir().unwrap();
    let server = server(b"");
    server.lock().unwrap().silent = true;
    let saves = saves(dir.path());
    saves.set_at_once(Some(1));
    saves.start(links(&server));
    for id in [1, 2, 3] {
        add(&saves, id, dir.path().join(id.to_string()));
    }
    saves.stop(3);
    until(&saves, &[(1, Saving), (2, Queued), (3, Stopped)]).await;
    saves.stop(1);
    // The server in the app stopping in the same moment doesn't undo it.
    saves.left("home");
    until(&saves, &[(1, Stopped), (2, Saving), (3, Stopped)]).await;
    saves.retry(1);
    until(&saves, &[(1, Queued), (2, Saving), (3, Stopped)]).await;
    // Only giving one up removes what there is of it.
    assert_eq!(files(dir.path()), ["1", "2", "3"]);
    saves.remove(3);
    assert_eq!(files(dir.path()), ["1", "2"]);
}

#[tokio::test]
async fn a_refusal_ends_it_until_the_user_tries_again() {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("a.bin");
    let gone = br#"{"code":"not_found","message":"no such torrent"}"#;
    let server = server(b"abcdefgh");
    let first = vec![
        Does::Sends(1),
        Does::Sends(3),
        Does::Says(Ok(Answer::of(404, &[gone]))),
    ];
    script(&server, first);
    let saves = saves(dir.path());
    saves.start(links(&server));
    add(&saves, 1, to.clone());
    until(&saves, &[(1, Phase::Failed)]).await;
    let why = saves.view().saves[0].problem.clone().unwrap();
    assert_eq!((why.status, why.code.as_str()), (404, "not_found"));
    saves.retry(1);
    until(&saves, &[(1, Phase::Done)]).await;
    assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
    assert_eq!(asks(&server), 4);
    saves.clear();
    assert!(states(&saves).is_empty());
}
