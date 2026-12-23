//! The files in a torrent's archives over HTTP, read in place; and links to folders.

mod common;

use std::io::Write as _;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use rars::{ArchiveVersion, Builder};
use serde_json::json;
use tower::ServiceExt as _;
use zip::write::SimpleFileOptions;

use apitorrent_engine::PieceMap;
use apitorrent_types::TorrentState;
use apitorrent_types::unpack::{ArchiveContents, ContentsState};

use common::files::*;
use common::{Req, Resp, send};

fn zipped(files: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(method);
    for (name, bytes) in files {
        out.start_file(*name, options).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// The volumes of a RAR whose files are stored, as releases have them.
fn volumes(password: Option<&str>, size: usize, files: &[(&str, &[u8])]) -> Vec<Vec<u8>> {
    let mut out = Builder::new(ArchiveVersion::Rar50)
        .store(true)
        .password(password.map(|p| p.as_bytes().to_vec()))
        .volume_size(Some(size));
    for (name, bytes) in files {
        out.add_bytes(name.as_bytes().to_vec(), bytes.to_vec(), None, None)
            .unwrap();
    }
    out.build_volumes(None).unwrap()
}

/// `film.part01.rar` and so on.
fn named(volumes: Vec<Vec<u8>>) -> Vec<(String, Vec<u8>)> {
    let named = volumes.into_iter().enumerate();
    named
        .map(|(i, v)| (format!("film.part{:02}.rar", i + 1), v))
        .collect()
}

fn borrowed(files: &[(String, Vec<u8>)]) -> Vec<(&str, Vec<u8>)> {
    files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect()
}

/// Text that gets a lot smaller.
fn text(len: usize) -> Vec<u8> {
    let words = (0u32..).flat_map(|i| {
        (i.wrapping_mul(2_654_435_761) >> 20)
            .to_string()
            .into_bytes()
    });
    words.take(len).collect()
}

/// Where each of a torrent's pieces stands.
async fn standing(core: &apitorrent_core::Core, key: &apitorrent_core::Key) -> Vec<u8> {
    use base64::Engine as _;
    let map = core.piece_map(key, None).await.unwrap().unwrap();
    let runs = base64::engine::general_purpose::STANDARD
        .decode(&map.runs)
        .unwrap();
    let mut pieces = Vec::new();
    let mut bytes = runs.iter();
    while let Some(&first) = bytes.next() {
        // The run's length, in LEB128, then the byte.
        let (mut length, mut shift, mut b) = (0usize, 0, first);
        loop {
            length |= usize::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                break;
            }
            shift += 7;
            b = *bytes.next().unwrap();
        }
        pieces.extend(std::iter::repeat_n(*bytes.next().unwrap(), length));
    }
    assert_eq!(pieces.len(), map.count as usize);
    pieces
}

fn inner(id: &str, first: usize, number: u32) -> String {
    format!("/api/v1/torrents/{id}/files/{first}/archive/{number}/content")
}

trait Inside {
    async fn contents(&self, id: &str, first: usize) -> ArchiveContents;
    async fn all_contents(&self, id: &str, first: usize) -> ArchiveContents;
    async fn inner(&self, uri: &str, range: &str) -> Resp;
}

impl Inside for Server {
    async fn contents(&self, id: &str, first: usize) -> ArchiveContents {
        let s = self;
        let r = Req::get(format!("/api/v1/torrents/{id}/files/{first}/archive"));
        let r = send(&s.app, r.bearer(&s.token)).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
        r.typed()
    }

    /// The contents once they are read, or can't be.
    async fn all_contents(&self, id: &str, first: usize) -> ArchiveContents {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let c = self.contents(id, first).await;
            if c.state != ContentsState::Reading {
                return c;
            }
            assert!(Instant::now() < until, "{c:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn inner(&self, uri: &str, range: &str) -> Resp {
        let s = self;
        let r = Req::get(uri).bearer(&s.token);
        let r = if range.is_empty() {
            r
        } else {
            r.header("range", range)
        };
        send(&s.app, r).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_in_an_archive_are_like_any_other() {
    let film = data(20 * PIECE, 1);
    let notes = text(3_000_000);
    let files = [
        (
            "a.zip",
            zipped(
                &[("notes/all.txt", &notes), ("empty.txt", b"")],
                zip::CompressionMethod::Deflated,
            ),
        ),
        (
            "b.zip",
            zipped(&[("film.mkv", &film)], zip::CompressionMethod::Stored),
        ),
        ("c.txt", b"plain".to_vec()),
    ];
    let (s, id) = Server::with(&files).await;

    let c = s.all_contents(&id, 0).await;
    assert_eq!(c.state, ContentsState::Complete);
    let short: Vec<_> = c
        .files
        .iter()
        .map(|f| (f.number, f.path.as_str(), f.size, f.seekable))
        .collect();
    assert_eq!(
        short,
        [
            (0, "notes/all.txt", 3_000_000, false),
            (1, "empty.txt", 0, true)
        ]
    );
    assert!(c.files.iter().all(|f| (f.progress - 1.0).abs() < 1e-9));

    // Unpacked while it goes out: whole, on from where the last part ended, back, and far on.
    let uri = inner(&id, 0, 0);
    let r = s.inner(&uri, "").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body == notes);
    assert_eq!(
        header(&r, "content-security-policy"),
        "sandbox; default-src 'none'"
    );
    assert_eq!(
        header(&r, "content-disposition"),
        "attachment; filename=\"all.txt\"; filename*=UTF-8''all.txt"
    );
    let tag = header(&r, "etag").to_owned();
    for (from, to) in [
        (0, 99_999),
        (100_000, 199_999),
        (500, 600),
        (2_900_000, 2_999_999),
    ] {
        let r = s.inner(&uri, &format!("bytes={from}-{to}")).await;
        assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
        assert!(r.body == notes[from..=to], "{from}-{to}");
    }
    let r = Req::get(&uri)
        .bearer(&s.token)
        .header("if-none-match", &tag);
    assert_eq!(send(&s.app, r).await.status, StatusCode::NOT_MODIFIED);
    let r = s.inner(&inner(&id, 0, 1), "").await;
    assert_eq!((r.status, r.body.len()), (StatusCode::OK, 0));

    // Stored: any place at once.
    assert!(s.all_contents(&id, 1).await.files[0].seekable);
    let r = s.inner(&inner(&id, 1, 0), "bytes=-70000").await;
    assert_eq!(header(&r, "content-type"), "video/x-matroska");
    assert!(r.body == film[film.len() - 70_000..]);

    for uri in [
        inner(&id, 0, 2),
        inner(&id, 2, 0),
        inner(&id, 9, 0),
        format!("/api/v1/torrents/{id}/files/2/archive"),
    ] {
        assert_eq!(
            s.inner(&uri, "").await.status,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    let r = send(&s.app, Req::get(inner(&id, 0, 0))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_archive_opens_while_it_downloads() {
    let film = data(200 * PIECE, 3);
    let named = named(volumes(None, 70 * PIECE, &[("film.mkv", &film)]));
    let files = borrowed(&named);
    assert_eq!(files.len(), 3);
    // The seeder is slow to get to what is asked for.
    let s = Server::patient(Duration::from_secs(20)).await;
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    // Nobody has it yet, so nothing is known.
    let c = s.contents(&id, 0).await;
    assert_eq!((c.state, c.total), (ContentsState::Reading, 0));

    // All of it takes more than ten seconds, and what is asked for here a few.
    let seeder = seeder(&files, 1024 * 1024).await;
    let us: std::net::SocketAddr = format!("127.0.0.1:{}", s.core.peer_port()).parse().unwrap();
    seeder.1.add_peers(vec![us]).await;
    let c = s.all_contents(&id, 0).await;
    assert_eq!(c.state, ContentsState::Complete, "{c:?}");
    assert_eq!(c.files[0].size, film.len() as u64);
    assert!(c.files[0].progress < 0.9, "{c:?}");
    // The start, the end, and across two volumes.
    for (from, to) in [
        (0, 99_999),
        (film.len() - 50_000, film.len() - 1),
        (70 * PIECE - 5000, 70 * PIECE + 200_000),
    ] {
        let r = s
            .inner(&inner(&id, 0, 0), &format!("bytes={from}-{to}"))
            .await;
        assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
        assert!(r.body == film[from..=to], "{from}-{to}");
    }
    let have = pieces_here(&s, &id);
    assert!(have < 200, "all {have} pieces came first");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_password_is_asked_for_once() {
    let film = data(5 * PIECE + 77, 4);
    let named = named(volumes(Some("right"), 2 * PIECE, &[("film.mkv", &film)]));
    let files = borrowed(&named);
    let (s, id) = Server::with(&files).await;
    let c = s.all_contents(&id, 0).await;
    assert_eq!((c.state, c.needs_password), (ContentsState::Complete, true));
    assert_eq!(c.files[0].path, "film.mkv");
    let r = s.inner(&inner(&id, 0, 0), "").await;
    assert_eq!(
        (r.status, r.code()),
        (StatusCode::CONFLICT, "archive_password_needed".into())
    );

    let path = format!("/torrents/{id}/archivePassword");
    s.put(&path, &json!({ "password": "wrong" })).await;
    assert!(s.all_contents(&id, 0).await.needs_password);
    s.put(&path, &json!({ "password": "right" })).await;
    assert!(!s.all_contents(&id, 0).await.needs_password);
    let r = s.inner(&inner(&id, 0, 0), "").await;
    assert!(r.body == film);
    let r = s.inner(&inner(&id, 0, 0), "bytes=131000-140000").await;
    assert!(r.body == film[131_000..=140_000]);
    // It never comes back.
    let r = send(
        &s.app,
        Req::get(format!("/api/v1/torrents/{id}")).bearer(&s.token),
    )
    .await;
    assert!(!String::from_utf8_lossy(&r.body).contains("right"));

    // A link works without it, …
    let link = json!({ "torrent": id, "file": 0, "inside": "film.mkv" });
    let made = s.link(&s.token, link).await;
    assert!(made.path.ends_with("/film.mkv"));
    assert_eq!(made.link.inside.as_deref(), Some("film.mkv"));
    let r = send(&s.app, Req::get(&made.path).header("range", "bytes=5-9")).await;
    assert!(r.body == film[5..10]);
    // … and the settings know passwords too.
    s.put(&path, &json!({ "password": null })).await;
    assert!(s.all_contents(&id, 0).await.needs_password);
    let settings = send(&s.app, Req::get("/api/v1/settings").bearer(&s.token)).await;
    let mut settings = settings.json();
    settings["unpackPasswords"] = json!(["other", "right"]);
    s.put("/settings", &settings).await;
    assert!(!s.all_contents(&id, 0).await.needs_password);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_opens_as_a_page() {
    let subs = zipped(
        &[("en/1 & 2.srt", b"hello"), ("de.srt", b"hallo")],
        zip::CompressionMethod::Deflated,
    );
    let named = named(volumes(
        None,
        2 * PIECE,
        &[("film.mkv", &data(4 * PIECE, 5))],
    ));
    let mut files = borrowed(&named);
    files.push(("extras/subs.zip", subs));
    files.push(("secret.txt", b"not in the folder".to_vec()));
    let (s, id) = Server::with(&files).await;
    let get = async |path: &str| send(&s.app, Req::get(path)).await;
    let page = async |path: &str| {
        let r = get(path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert!(header(&r, "content-type").starts_with("text/html"));
        assert!(header(&r, "content-security-policy").contains("default-src 'none'"));
        String::from_utf8(r.body.clone()).unwrap()
    };

    let all = s
        .link(&s.token, json!({ "torrent": id, "folder": "pack" }))
        .await;
    assert!(all.path.ends_with("/pack/"), "{}", all.path);
    let html = page(&all.path).await;
    // The volumes are one folder.
    for link in ["\"extras/\"", "\"film/\"", "\"secret.txt\""] {
        assert!(html.contains(&format!("href={link}")), "{html}");
    }
    assert!(!html.contains(".rar"));
    let html = page(&format!("{}film/", all.path)).await;
    assert!(html.contains("href=\"film.mkv\"") && html.contains("href=\"../\""));
    let r = get(&format!("{}film/film.mkv", all.path)).await;
    assert!(r.body == data(4 * PIECE, 5));

    let extras = json!({ "torrent": id, "folder": "pack/extras" });
    let extras = s.link(&s.token, extras).await;
    assert_eq!(extras.link.name, "extras");
    let html = page(&extras.path).await;
    assert!(html.contains("href=\"subs/\"") && !html.contains("href=\"../\""));
    let html = page(&format!("{}subs/en/", extras.path)).await;
    assert!(html.contains("<a href=\"1%20%26%202.srt\">1 &amp; 2.srt</a>"));
    let r = get(&format!("{}subs/en/1%20%26%202.srt", extras.path)).await;
    assert_eq!(&r.body[..], b"hello");
    // Without the slash at the end, links on the page would lead elsewhere.
    let r = get(&format!("{}subs/en", extras.path)).await;
    assert_eq!(
        (r.status, header(&r, "location")),
        (StatusCode::PERMANENT_REDIRECT, "en/")
    );
    // Nothing leads out of it.
    for below in [
        "secret.txt",
        "../secret.txt",
        "..%2Fsecret.txt",
        "subs/../../secret.txt",
        "nothing/",
    ] {
        let r = get(&format!("{}{below}", extras.path)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{below}");
    }
    let archive = json!({ "torrent": id, "folder": "pack/film" });
    let archive = s.link(&s.token, archive).await;
    assert!(page(&archive.path).await.contains("film.mkv"));

    for (body, status) in [
        (json!({ "torrent": id, "folder": "pack/no" }), 404),
        (json!({ "torrent": id, "folder": "pack/secret.txt" }), 404),
        (json!({ "torrent": id, "folder": "pack", "file": 0 }), 400),
        (json!({ "torrent": id }), 400),
        (json!({ "torrent": id, "file": 0, "inside": "no" }), 404),
    ] {
        assert_eq!(s.post("/links", &body).await.status, status, "{body}");
    }
    let path = format!("/links/{}", all.link.id);
    assert_eq!(s.delete(&s.token, &path).await, StatusCode::NO_CONTENT);
    assert_eq!(get(&all.path).await.code(), "link_gone");
}

/// Hanging up doesn't leave anything behind that keeps on unpacking.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_hangs_up_can_go_on() {
    use http_body_util::BodyExt as _;
    let notes = text(20_000_000);
    let bytes = zipped(&[("all.txt", &notes)], zip::CompressionMethod::Deflated);
    let (s, id) = Server::with(&[("a.zip", bytes)]).await;
    s.all_contents(&id, 0).await;
    let uri = inner(&id, 0, 0);
    for from in [0usize, 3_000_000, 1_000_000] {
        let r = Req::get(&uri)
            .bearer(&s.token)
            .header("range", &format!("bytes={from}-"));
        let mut r = s.app.clone().oneshot(r.build()).await.unwrap();
        let first = r.body_mut().frame().await.unwrap().unwrap();
        let first = first.into_data().unwrap();
        assert!(first == notes[from..from + first.len()], "{from}");
    }
    // More than may be open at once, had any stayed.
    for _ in 0..20 {
        let r = s.inner(&uri, "bytes=0-9").await;
        assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_some_files_of_an_archive_are_downloaded() {
    let parts: Vec<Vec<u8>> = (0..3).map(|i| data(40 * PIECE, i + 10)).collect();
    let films = ["a.mkv", "b.mkv", "c.mkv"].into_iter();
    let inside: Vec<(&str, &[u8])> = films.zip(parts.iter().map(Vec::as_slice)).collect();
    let mut tar = tar::Builder::new(Vec::new());
    for (name, bytes) in &inside {
        let mut head = tar::Header::new_gnu();
        head.set_size(bytes.len() as u64);
        head.set_mode(0o644);
        tar.append_data(&mut head, name, *bytes).unwrap();
    }
    let files = [
        ("films.tar", tar.into_inner().unwrap()),
        ("note.txt", b"note".to_vec()),
    ];
    // Patient, because the archive's headers come slowly.
    let s = Server::patient(Duration::from_secs(20)).await;
    let id = s.add(&torrent(&files), &s.token).await;
    wait_for(&s.core, &key(&id), TorrentState::Downloading).await;
    // Slow, so that the choice is made in time.
    let seeder = seeder(&files, 1024 * 1024).await;
    let us: std::net::SocketAddr = format!("127.0.0.1:{}", s.core.peer_port()).parse().unwrap();
    seeder.1.add_peers(vec![us]).await;
    let c = s.all_contents(&id, 0).await;
    assert_eq!(c.state, ContentsState::Complete, "{c:?}");
    assert!(c.files.iter().all(|f| f.wanted));

    let wanted = format!("/torrents/{id}/files/0/archive/wanted");
    s.put(&wanted, &json!({ "files": [1] })).await;
    let c = s.all_contents(&id, 0).await;
    let on: Vec<bool> = c.files.iter().map(|f| f.wanted).collect();
    assert_eq!(on, [false, true, false]);

    // That is all the torrent needs to be complete.
    wait_for(&s.core, &key(&id), TorrentState::Seeding).await;
    let c = s.all_contents(&id, 0).await;
    assert!((c.files[1].progress - 1.0).abs() < 1e-9);
    assert!(c.files[2].progress < 1.0, "{c:?}");
    let r = s.inner(&inner(&id, 0, 1), "").await;
    assert!(r.body == parts[1]);
    // Another says that it isn't on its way, instead of waiting for it. What came before the
    // choice differs from run to run, so the place asked for is one of its skipped pieces.
    let pieces = standing(&s.core, &key(&id)).await;
    let start = 3 * 512 + 80 * PIECE;
    let skipped = (start.div_ceil(PIECE)..(start + 40 * PIECE) / PIECE)
        .find(|&p| pieces[p] & PieceMap::STATE == PieceMap::SKIPPED)
        .unwrap_or_else(|| panic!("no skipped piece of c.mkv: {pieces:?}"));
    let at = skipped * PIECE - start;
    let r = s
        .inner(&inner(&id, 0, 2), &format!("bytes={at}-{}", at + 9))
        .await;
    assert_eq!(r.code(), "file_skipped");
    // Whoever has the folder's link gets what there is.
    let link = json!({ "torrent": id, "folder": "pack/films" });
    let link = s.link(&s.token, link).await;
    let page = send(&s.app, Req::get(&link.path)).await;
    let page = String::from_utf8(page.body.clone()).unwrap();
    assert!(page.contains("b.mkv") && !page.contains("c.mkv"), "{page}");

    // The rest comes when it is wanted after all.
    s.put(&wanted, &json!({ "files": null })).await;
    let until = Instant::now() + Duration::from_secs(60);
    while s.all_contents(&id, 0).await.files[2].progress < 1.0 {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let r = s.inner(&inner(&id, 0, 2), "").await;
    assert!(r.body == parts[2]);
}
