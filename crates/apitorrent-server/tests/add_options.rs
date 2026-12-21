//! Rich add-torrent options, torrent inspection, and space auto-match rules over HTTP.

mod common;

use axum::http::StatusCode;
use base64::Engine as _;

use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_server::AuthMode;
use apitorrent_types::files::{FileOrder, MoveCompleted, MoveWhen};
use apitorrent_types::spaces::{SpaceContext, SpaceMatchKind, SpaceMatchRules};
use apitorrent_types::{
    AddSource, AddTorrentRequest, SeedLimitAction, SeedLimits, TorrentDetail, TorrentLimits,
    TorrentPreview, UnwantedPolicy,
};

use common::{Req, app, core, send};

fn sample_torrent(name: &str, tracker: &str, files: &[(&[&str], usize)]) -> String {
    let mut b = TorrentBuilder::new(name, Version::V1)
        .piece_length(16 * 1024)
        .tracker_tier(vec![tracker.to_owned()])
        .private(true)
        .comment("test release");
    for (path, len) in files {
        b = b.file(FileSource::from_bytes(path, vec![0x5au8; *len]));
    }
    let bytes = b.build().unwrap();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspect_suggests_matching_space_and_tracks_presence() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let app = app(&core, AuthMode::DisabledOnLoopback);

    let movies_dir = root.path().join("movies");
    std::fs::create_dir_all(&movies_dir).unwrap();

    // Create a "movies" space with match rules.
    let r = send(
        &app,
        Req::post("/api/v1/spaces").json(&serde_json::json!({
            "slug": "movies",
            "name": "Movies",
            "settings": {
                "storageRoots": [movies_dir.to_string_lossy()],
                "downloadDir": movies_dir.to_string_lossy(),
                "matchRules": {
                    "trackers": ["https://tracker.movies.example:443/announce?passkey=secret"],
                    "keywords": ["1080p"],
                    "fileTypes": ["*.MKV"],
                    "defaultLabel": "cinema"
                }
            }
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json());
    let movies_id = r.json()["id"].as_i64().unwrap();

    // SpaceContext includes normalized match rules, downloadDir, and storageRoots.
    let ctx: SpaceContext = send(&app, Req::get("/api/v1/space")).await.typed();
    let movies = ctx.spaces.iter().find(|s| s.slug == "movies").unwrap();
    assert_eq!(movies.match_rules.trackers, vec!["tracker.movies.example"]);
    assert_eq!(movies.match_rules.file_types, vec!["mkv"]);
    assert_eq!(movies.match_rules.default_label.as_deref(), Some("cinema"));
    assert_eq!(movies.download_dir, movies_dir.to_string_lossy());
    assert_eq!(movies.storage_roots, vec![movies_dir.to_string_lossy()]);

    // Inspect a matching .torrent file.
    let data = sample_torrent(
        "Great.Film.2026.1080p",
        "https://tracker.movies.example/announce",
        &[(&["film.mkv"], 32_768), (&["readme.nfo"], 128)],
    );
    let r = send(
        &app,
        Req::post("/api/v1/torrents/inspect").json(&serde_json::json!({
            "source": { "kind": "torrentFile", "data": data }
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    let preview: TorrentPreview = r.typed();
    assert_eq!(preview.name, "Great.Film.2026.1080p");
    assert!(preview.private);
    assert!(preview.has_metadata);
    assert_eq!(preview.total_size, Some(32_768 + 128));
    assert_eq!(preview.files.len(), 2);
    assert_eq!(preview.file_count, 2);
    assert_eq!(preview.trackers, vec!["tracker.movies.example"]);
    assert!(preview.already_in_spaces.is_empty());
    let suggestion = preview.suggested_space.expect("should match movies");
    assert_eq!(suggestion.space_id, movies_id);
    assert_eq!(suggestion.slug, "movies");
    assert_eq!(suggestion.default_label.as_deref(), Some("cinema"));
    assert!(
        suggestion
            .reasons
            .iter()
            .any(|r| r.kind == SpaceMatchKind::Tracker)
    );
    assert!(
        suggestion
            .reasons
            .iter()
            .any(|r| r.kind == SpaceMatchKind::Keyword)
    );
    assert!(
        suggestion
            .reasons
            .iter()
            .any(|r| r.kind == SpaceMatchKind::FileType)
    );

    // Update match rules via PUT /spaces/{slug}/match-rules.
    let r = send(
        &app,
        Req::new("PUT", "/api/v1/spaces/movies/match-rules").json(&serde_json::json!({
            "matchRules": {
                "trackers": ["movies.example"],
                "keywords": ["2160p"],
                "fileTypes": ["mkv", "mp4"],
                "defaultLabel": "4k"
            }
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    let updated: SpaceMatchRules = r.typed();
    assert_eq!(updated.trackers, vec!["movies.example"]);
    assert_eq!(updated.default_label.as_deref(), Some("4k"));

    // Inspect a magnet link matching by tracker subdomain and keyword.
    let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Nature.2160p&tr=https%3A%2F%2Fsub.movies.example%2Fannounce";
    let preview: TorrentPreview = send(
        &app,
        Req::post("/api/v1/torrents/inspect").json(&serde_json::json!({
            "source": { "kind": "magnet", "uri": magnet }
        })),
    )
    .await
    .typed();
    assert!(!preview.has_metadata);
    assert_eq!(preview.name, "Nature.2160p");
    assert_eq!(
        preview.suggested_space.as_ref().map(|s| s.slug.as_str()),
        Some("movies")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn add_torrent_applies_advanced_options_and_validates_move_dest() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let app = app(&core, AuthMode::DisabledOnLoopback);

    let space_dir = root.path().join("tv");
    let done_dir = space_dir.join("done");
    let outside_dir = root.path().join("outside");
    std::fs::create_dir_all(&done_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let r = send(
        &app,
        Req::post("/api/v1/spaces").json(&serde_json::json!({
            "slug": "tv",
            "name": "TV",
            "settings": {
                "storageRoots": [space_dir.to_string_lossy()],
                "downloadDir": space_dir.to_string_lossy()
            }
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);

    let data_a = sample_torrent(
        "First.Show",
        "https://tracker.tv.example/announce",
        &[(&["ep01.mkv"], 16_384), (&["ep02.mkv"], 16_384)],
    );
    let data_b = sample_torrent(
        "Second.Show",
        "https://tracker.tv.example/announce",
        &[(&["ep01.mkv"], 20_000), (&["sample.mkv"], 4_000)],
    );

    // Move-completed destination outside space's storage roots is rejected.
    let bad_req = AddTorrentRequest {
        move_completed: Some(MoveCompleted {
            enabled: true,
            to: outside_dir.to_string_lossy().into_owned(),
            when: MoveWhen::WholeTorrent,
            rules: vec![],
        }),
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: data_a.clone(),
        })
    };
    let r = send(
        &app,
        Req::post("/s/tv/api/v1/torrents").json(&serde_json::to_value(&bad_req).unwrap()),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{:?}", r.json());

    // Add first torrent normally (queue position 0).
    let first = AddTorrentRequest {
        paused: true,
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: data_a.clone(),
        })
    };
    let r = send(
        &app,
        Req::post("/s/tv/api/v1/torrents").json(&serde_json::to_value(&first).unwrap()),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let id_a = r.json()["id"].as_str().unwrap().to_owned();

    // Add second torrent with every advanced option enabled and queue_top = true.
    let rich = AddTorrentRequest {
        save_path: Some(space_dir.to_string_lossy().into_owned()),
        paused: true,
        label: Some("shows".into()),
        file_priorities: Some(vec![7, 0]),
        unwanted_policy: UnwantedPolicy::Delete,
        limits: Some(TorrentLimits {
            download_rate: 512 * 1024,
            upload_rate: 128 * 1024,
            max_connections: Some(40),
            upload_slots: Some(8),
        }),
        seed_limits: Some(SeedLimits {
            ratio: 2.5,
            seed_minutes: 120,
            idle_minutes: 30,
            action: SeedLimitAction::Pause,
        }),
        file_order: Some(FileOrder::Name),
        sequential: true,
        first_last: true,
        super_seed: true,
        move_completed: Some(MoveCompleted {
            enabled: true,
            to: done_dir.to_string_lossy().into_owned(),
            when: MoveWhen::WholeTorrent,
            rules: vec![],
        }),
        queue_top: true,
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: data_b.clone(),
        })
    };
    let r = send(
        &app,
        Req::post("/s/tv/api/v1/torrents").json(&serde_json::to_value(&rich).unwrap()),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json());
    let id_b = r.json()["id"].as_str().unwrap().to_owned();

    // Inspecting data_b now reports it is present in the tv space.
    let preview: TorrentPreview = send(
        &app,
        Req::post("/api/v1/torrents/inspect").json(&serde_json::json!({
            "source": { "kind": "torrentFile", "data": data_b }
        })),
    )
    .await
    .typed();
    assert_eq!(preview.already_in_spaces.len(), 1);

    // Fetch details for both and verify every option applied.
    let detail_b: TorrentDetail = send(&app, Req::get(format!("/s/tv/api/v1/torrents/{id_b}")))
        .await
        .typed();
    let detail_a: TorrentDetail = send(&app, Req::get(format!("/s/tv/api/v1/torrents/{id_a}")))
        .await
        .typed();

    assert_eq!(detail_b.summary.queue_position, 0);
    assert_eq!(detail_a.summary.queue_position, 1);
    assert_eq!(detail_b.summary.label.as_deref(), Some("shows"));
    assert_eq!(detail_b.unwanted_policy, UnwantedPolicy::Delete);
    assert_eq!(detail_b.limits.download_rate, 512 * 1024);
    assert_eq!(detail_b.limits.upload_rate, 128 * 1024);
    assert_eq!(detail_b.limits.max_connections, Some(40));
    assert_eq!(detail_b.limits.upload_slots, Some(8));
    assert_eq!(
        detail_b.seed_limits,
        Some(SeedLimits {
            ratio: 2.5,
            seed_minutes: 120,
            idle_minutes: 30,
            action: SeedLimitAction::Pause,
        })
    );
    assert_eq!(detail_b.file_order, Some(FileOrder::Name));
    assert!(detail_b.first_last);
    assert!(detail_b.super_seed);
    assert_eq!(
        detail_b.move_completed.as_ref().map(|m| m.to.as_str()),
        Some(done_dir.to_string_lossy().as_ref())
    );
    // File 0 is high priority & sequential; file 1 was skipped (not sequential).
    assert_eq!(detail_b.files[0].priority, 7);
    assert!(detail_b.files[0].sequential);
    assert_eq!(detail_b.files[1].priority, 0);
    assert!(!detail_b.files[1].sequential);
}
