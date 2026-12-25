//! Downloads from a server that does what servers do wrong. It is an HTTP proxy that answers
//! by itself: only public addresses may be asked, and this is how a test has one.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use apitorrent_netif::Net;
use apitorrent_proxy::{Proxy, ProxyKind};
use apitorrent_tracker::Strict;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{Login, Origin};

const URL: &str = "http://files.example/dir/a.bin";

/// A request, as the server saw it.
#[derive(Debug, Clone)]
struct Asked {
    url: String,
    head: String,
}

impl Asked {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    /// Where the asked range begins.
    fn from(&self) -> Option<usize> {
        self.header("range")?
            .strip_prefix("bytes=")?
            .strip_suffix('-')?
            .parse()
            .ok()
    }
}

/// An answer: its head without the length, and what is sent of its body.
struct Reply {
    head: String,
    length: Option<usize>,
    body: Vec<u8>,
    /// Then send nothing more, but stay connected.
    hang: bool,
}

fn reply(status: &str, headers: &str, body: &[u8]) -> Reply {
    Reply {
        head: format!("HTTP/1.1 {status}\r\n{headers}"),
        length: Some(body.len()),
        body: body.to_vec(),
        hang: false,
    }
}

impl Reply {
    /// Break off after `n` bytes of the body.
    fn cut(mut self, n: usize) -> Self {
        self.body.truncate(n);
        self
    }
}

/// What an ordinary file server answers.
fn serve(asked: &Asked, file: &[u8], headers: &str) -> Reply {
    match asked.from() {
        Some(from) if from >= file.len() => reply(
            "416 Range Not Satisfiable",
            &format!("Content-Range: bytes */{}\r\n", file.len()),
            b"",
        ),
        Some(from) => reply(
            "206 Partial Content",
            &format!(
                "{headers}Content-Range: bytes {from}-{}/{}\r\n",
                file.len() - 1,
                file.len()
            ),
            &file[from..],
        ),
        None => reply("200 OK", headers, file),
    }
}

struct Server {
    http: Http,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    /// `answer` gets each request and how many came before it.
    async fn new(answer: impl Fn(&Asked, usize) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let answer = Arc::new(answer);
        let log = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (log, answer) = (log.clone(), answer.clone());
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        head.push(s.read_u8().await?);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let asked = Asked {
                        url: head.split(' ').nth(1).unwrap().to_owned(),
                        head,
                    };
                    let before = {
                        let mut log = log.lock().unwrap();
                        log.push(asked.clone());
                        log.len() - 1
                    };
                    let r = answer(&asked, before);
                    let length = r
                        .length
                        .map(|n| format!("Content-Length: {n}\r\n"))
                        .unwrap_or_default();
                    let head = format!("{}{length}Connection: close\r\n\r\n", r.head);
                    s.write_all(head.as_bytes()).await?;
                    s.write_all(&r.body).await?;
                    if r.hang {
                        std::future::pending::<()>().await;
                    }
                    s.shutdown().await
                });
            }
        });
        let proxy = Proxy::new(ProxyKind::Http, addr.ip().to_string(), addr.port());
        let strict = Strict {
            user_agent: "test",
            timeout: Duration::from_secs(60),
            connect_timeout: Duration::from_secs(5),
        };
        let mut http = Http::new(PublicFetch::new(Net::unbound(), strict, Some(proxy)).unwrap());
        http.waits = Waits {
            answer: Duration::from_secs(20),
            idle: Duration::from_secs(20),
            backoff: (Duration::from_millis(5), Duration::from_millis(20)),
        };
        Self { http, asked }
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    fn link(&self) -> Link {
        Link::new(self.http.clone(), url(URL), Logins::default())
    }
}

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

fn work(dir: &Path, saved: Saved) -> Work {
    Work {
        part: dir.join("a.part"),
        pace: Arc::new(|_| Duration::ZERO),
        progress: Progress::from_saved(saved),
        stop: CancellationToken::new(),
    }
}

/// A file whose parts all differ.
fn file(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i ^ (i >> 8) ^ (i >> 16)) & 0xff).unwrap())
        .collect()
}

/// The 200,000 bytes most tests download.
fn data() -> Vec<u8> {
    file(200_000)
}

fn here(work: &Work) -> Vec<u8> {
    std::fs::read(&work.part).unwrap()
}

#[tokio::test]
async fn a_whole_file() {
    let s = Server::new(|a, _| serve(a, &data(), "ETag: \"1\"\r\n")).await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(
        w.progress.saved(),
        Saved {
            written: 200_000,
            total: Some(200_000),
            etag: Some("\"1\"".into()),
            last_modified: None,
        }
    );
    assert_eq!(w.progress.received(), 200_000);
    assert_eq!(s.asked()[0].header("accept-encoding"), Some("identity"));
    // It is complete, so nobody has to be asked again.
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(s.asked().len(), 1);
}

#[tokio::test]
async fn a_lost_connection_goes_on_where_it_was() {
    for headers in [
        "ETag: \"1\"\r\n",
        "Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n",
        "ETag: W/\"1\"\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n",
    ] {
        let s = Server::new(move |a, n| {
            let r = serve(a, &data(), headers);
            if n < 3 { r.cut(50_000) } else { r }
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let w = work(dir.path(), Saved::default());
        assert_eq!(s.link().run(&w).await, Ok(Ended::Complete), "{headers}");
        assert_eq!(here(&w), data());
        let asked = s.asked();
        assert_eq!(asked.len(), 4);
        assert!(asked[0].from().is_none());
        for (i, a) in asked.iter().enumerate().skip(1) {
            assert_eq!(a.from(), Some(i * 50_000), "{headers}");
            let known = a.header("if-range").unwrap();
            assert!(headers.contains(known) && !known.starts_with("W/"));
        }
        assert_eq!(w.progress.restarted(), None);
        assert_eq!(w.progress.received(), 200_000);
    }
}

#[tokio::test]
async fn without_a_version_the_last_bytes_are_compared() {
    let s = Server::new(|a, n| {
        let r = serve(a, &data(), "");
        if n == 0 { r.cut(150_000) } else { r }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(s.asked()[1].from(), Some(150_000 - 65_536));
    assert_eq!(s.asked()[1].header("if-range"), None);
    assert_eq!(w.progress.restarted(), None);
}

#[tokio::test]
async fn a_changed_file_starts_over() {
    // As long as the old one, without a version: only its bytes tell.
    let new: Vec<u8> = data().iter().map(|b| !b).collect();
    let expected = new.clone();
    let s = Server::new(move |a, n| match n {
        0 => serve(a, &data(), "").cut(150_000),
        _ => serve(a, &new, ""),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), expected);
    assert_eq!(w.progress.restarted(), Some(changed_there()));

    // A server that takes no notice of `If-Range`, but says the new version.
    let new = file(180_000);
    let expected = new.clone();
    let s = Server::new(move |a, n| match n {
        0 => serve(a, &data(), "ETag: \"1\"\r\n").cut(150_000),
        _ => serve(a, &new, "ETag: \"2\"\r\n"),
    })
    .await;
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), expected);
    assert_eq!(w.progress.saved().etag.as_deref(), Some("\"2\""));
}

#[tokio::test]
async fn a_server_without_ranges_sends_all_of_it_again() {
    let s = Server::new(|_, n| {
        let r = reply("200 OK", "ETag: \"1\"\r\n", &data());
        if n == 0 { r.cut(150_000) } else { r }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(w.progress.restarted(), Some(no_ranges()));
    // The answer to the range has the file: it isn't asked for a third time.
    assert_eq!(s.asked().len(), 2);
}

#[tokio::test]
async fn it_carries_on_after_a_restart() {
    let s = Server::new(|a, _| serve(a, &data(), "ETag: \"1\"\r\n")).await;
    let dir = tempfile::tempdir().unwrap();
    let saved = Saved {
        written: 100_000,
        total: Some(200_000),
        etag: Some("\"1\"".into()),
        last_modified: None,
    };
    let w = work(dir.path(), saved.clone());
    // After a crash the file may be longer than what was put on the disk for sure.
    let mut found = data()[..100_000].to_vec();
    found.extend([0; 5000]);
    std::fs::write(&w.part, &found).unwrap();
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(s.asked()[0].from(), Some(100_000));

    // Someone deleted it: from the start.
    let w = work(dir.path(), saved);
    std::fs::remove_file(&w.part).unwrap();
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(s.asked()[1].from(), None);
}

#[tokio::test]
async fn pausing_keeps_what_arrived() {
    let s = Server::new(|a, n| {
        let mut r = serve(a, &data(), "ETag: \"1\"\r\n");
        if n == 0 {
            r = r.cut(120_000);
            r.hang = true;
        }
        r
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    let link = s.link();
    let stop = async {
        while w.progress.here() < 120_000 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        w.stop.cancel();
    };
    let (ended, ()) = tokio::join!(link.run(&w), stop);
    assert_eq!(ended, Ok(Ended::Paused));
    let saved = w.progress.saved();
    assert_eq!(saved.written, 120_000);
    assert_eq!(here(&w), data()[..120_000]);

    let w = work(dir.path(), saved);
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(w.progress.received(), 80_000);
}

#[tokio::test]
async fn a_silent_server_is_given_up_on() {
    let mut s = Server::new(|a, n| {
        let mut r = serve(a, &data(), "ETag: \"1\"\r\n");
        if n == 0 {
            r = r.cut(50_000);
            r.hang = true;
        }
        r
    })
    .await;
    s.http.waits.idle = Duration::from_millis(300);
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(s.asked()[1].from(), Some(50_000));
}

#[tokio::test]
async fn a_file_of_unknown_length() {
    let s = Server::new(|_, _| {
        let mut r = reply("200 OK", "", &data());
        r.length = None;
        r
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(w.progress.total(), Some(200_000));
}

#[tokio::test]
async fn what_helps_nobody_isn_t_tried_again() {
    type Right = fn(&Stopped) -> bool;
    let cases: [(&str, Right); 5] = [
        ("401 Unauthorized", |s| matches!(s, Stopped::NeedsLogin(_))),
        ("403 Forbidden", |s| matches!(s, Stopped::NeedsLogin(_))),
        ("404 Not Found", |s| matches!(s, Stopped::Refused(_))),
        ("410 Gone", |s| matches!(s, Stopped::Refused(_))),
        ("451 No", |s| matches!(s, Stopped::Refused(_))),
    ];
    for (status, right) in cases {
        let s = Server::new(move |_, _| reply(status, "", b"no")).await;
        let dir = tempfile::tempdir().unwrap();
        let w = work(dir.path(), Saved::default());
        let e = s.link().run(&w).await.unwrap_err();
        assert!(right(&e), "{status}: {e:?}");
        assert!(e.to_string().contains(&status[..3]), "{e}");
        assert_eq!(s.asked().len(), 1);
    }
}

#[tokio::test]
async fn a_busy_server_is_asked_later() {
    let s = Server::new(|a, n| match n {
        0 => reply("503 Service Unavailable", "Retry-After: 1\r\n", b""),
        1 => reply("500 Internal Server Error", "", b""),
        _ => serve(a, &data(), ""),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    let began = std::time::Instant::now();
    let link = s.link();
    let look = async {
        loop {
            tokio::time::sleep(Duration::from_millis(5)).await;
            if let Some(why) = w.progress.waiting() {
                return why;
            }
        }
    };
    let (ended, why) = tokio::join!(link.run(&w), look);
    assert_eq!(ended, Ok(Ended::Complete));
    assert!(why.to_string().contains("503"), "{why}");
    assert!(began.elapsed() >= Duration::from_secs(1));
    assert_eq!(here(&w), data());
    assert_eq!(w.progress.waiting(), None);
}

#[test]
fn retry_after_takes_seconds_and_dates() {
    let of = |v: &str| {
        let mut h = HeaderMap::new();
        h.insert(RETRY_AFTER, v.parse().unwrap());
        retry_after(&h)
    };
    assert_eq!(of("120"), Some(Duration::from_secs(120)));
    assert_eq!(of("99999999"), Some(MAX_RETRY_AFTER));
    let soon = SystemTime::now() + Duration::from_mins(10);
    let wait = of(&httpdate::fmt_http_date(soon)).unwrap();
    assert!((595..=600).contains(&wait.as_secs()), "{wait:?}");
    assert_eq!(of("Wed, 21 Oct 2015 07:28:00 GMT"), Some(Duration::ZERO));
    assert_eq!(of("soon"), None);
}

#[tokio::test]
async fn web_pages_are_told_apart() {
    let page = b"\n<!DOCTYPE html><title>Sign in</title>";
    for headers in ["Content-Type: text/html; charset=utf-8\r\n", ""] {
        let s = Server::new(move |_, _| reply("200 OK", headers, page)).await;
        let dir = tempfile::tempdir().unwrap();
        let w = work(dir.path(), Saved::default());
        assert_eq!(s.link().run(&w).await, Err(Stopped::WebPage));
        assert_eq!(s.link().web_page(true).run(&w).await, Ok(Ended::Complete));
        assert_eq!(here(&w), page);
    }
}

#[tokio::test]
async fn a_sign_in_page_in_the_middle_keeps_what_is_here() {
    let s = Server::new(|a, n| match n {
        0 => serve(a, &data(), "ETag: \"1\"\r\n").cut(150_000),
        1 => reply("200 OK", "Content-Type: text/html\r\n", b"<html>Sign in"),
        _ => serve(a, &data(), "ETag: \"1\"\r\n"),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    assert_eq!(s.link().run(&w).await, Err(Stopped::WebPage));
    let saved = w.progress.saved();
    assert_eq!(saved.written, 150_000);
    let w = work(dir.path(), saved);
    assert_eq!(s.link().run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    assert_eq!(w.progress.received(), 50_000);
}

#[tokio::test]
async fn credentials_go_to_their_server_only() {
    let s = Server::new(|a, _| {
        if a.url.starts_with("http://files.example/") {
            return match a.header("authorization") {
                Some("Bearer secret") => {
                    reply("302 Found", "Location: http://cdn.example/a.bin\r\n", b"")
                }
                _ => reply("401 Unauthorized", "", b""),
            };
        }
        serve(a, &data(), "")
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    let e = s.link().run(&w).await.unwrap_err();
    assert!(matches!(e, Stopped::NeedsLogin(_)), "{e:?}");

    let mut logins = Logins::default();
    let token = "secret".to_owned();
    logins.add(Origin::parse(URL).unwrap(), Login::Bearer { token });
    let link = Link::new(s.http.clone(), url(URL), logins);
    assert_eq!(link.run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
    let last = s.asked().pop().unwrap();
    assert_eq!(last.url, "http://cdn.example/a.bin");
    assert_eq!(last.header("authorization"), None);
}

#[tokio::test]
async fn a_link_that_works_once_is_asked_for_once() {
    let s = Server::new(|a, n| match n {
        0 => serve(
            a,
            &data(),
            "Content-Disposition: attachment; filename=\"b.iso\"\r\n",
        ),
        _ => reply("410 Gone", "", b""),
    })
    .await;
    let Found::File(first) = s.http.open(&url(URL), &Logins::default()).await.unwrap() else {
        panic!("it is a file");
    };
    assert_eq!(first.name(), "b.iso");
    assert_eq!(first.size(), Some(200_000));
    assert!(first.head().len() >= HEAD && data().starts_with(first.head()));
    assert!(!first.is_web_page());
    let dir = tempfile::tempdir().unwrap();
    let w = work(dir.path(), Saved::default());
    let link = s.link().starting_with(first);
    assert_eq!(link.run(&w).await, Ok(Ended::Complete));
    assert_eq!(here(&w), data());
}

#[tokio::test]
async fn opening_reads_small_files_and_follows_magnets() {
    let s = Server::new(|a, _| match a.url.as_str() {
        "http://files.example/m" => reply("302 Found", "Location: magnet:?xt=urn:x\r\n", b""),
        "http://files.example/small" => reply("200 OK", "", b"d4:infoe"),
        "http://files.example/lan" => reply("302 Found", "Location: http://192.168.0.1/a\r\n", b""),
        _ => reply("200 OK", "", &data()),
    })
    .await;
    let open = async |path: &str| {
        let at = url(&format!("http://files.example/{path}?key=secret"));
        let mut at = at;
        at.set_query(None);
        s.http.open(&at, &Logins::default()).await
    };
    assert!(matches!(open("m").await, Ok(Found::Magnet(m)) if m == "magnet:?xt=urn:x"));
    let Ok(Found::File(small)) = open("small").await else {
        panic!("it is a file");
    };
    assert_eq!(small.read(100).await.unwrap(), b"d4:infoe");
    for max in [100, 100_000] {
        let Ok(Found::File(big)) = open("big").await else {
            panic!("it is a file");
        };
        assert!(
            big.read(max)
                .await
                .unwrap_err()
                .to_string()
                .contains("over the limit")
        );
    }
    let e = open("lan").await.unwrap_err();
    assert!(e.to_string().contains("only public addresses"), "{e}");
}

#[tokio::test]
async fn the_limits_hold_and_a_wrong_checksum_is_seen() {
    let s = Server::new(|a, _| serve(a, &data(), "")).await;
    let dir = tempfile::tempdir().unwrap();
    let counted = Arc::new(AtomicUsize::new(0));
    let count = counted.clone();
    let mut w = work(dir.path(), Saved::default());
    w.pace = Arc::new(move |n| {
        count.fetch_add(usize::try_from(n).unwrap(), Ordering::Relaxed);
        // A megabyte a second.
        Duration::from_micros(n)
    });
    let began = std::time::Instant::now();
    let wrong: Checksum = "00".repeat(32).parse().unwrap();
    let e = s.link().checksum(Some(wrong)).run(&w).await.unwrap_err();
    assert!(matches!(e, Stopped::Checksum(_)), "{e:?}");
    assert!(began.elapsed() >= Duration::from_millis(200));
    assert_eq!(counted.load(Ordering::Relaxed), 200_000);
}
