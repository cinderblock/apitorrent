//! The OpenAPI document: complete, consistent, and the same as the copy in the repository.
//! Whether requests and answers are what it says is checked by every other test here, through
//! `common::send`.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use axum::http::StatusCode;
use serde_json::Value;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;

use common::{AuthFixture, Req, app, core, send};

fn operations(doc: &Value) -> impl Iterator<Item = (String, &Value)> {
    let paths = doc["paths"].as_object().unwrap().iter();
    paths.flat_map(|(path, item)| {
        let item = item.as_object().unwrap().iter();
        item.map(move |(method, op)| (format!("{} {path}", method.to_uppercase()), op))
    })
}

fn references(v: &Value, found: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                match v {
                    Value::String(to) if k == "$ref" => {
                        found.insert(to.clone());
                    }
                    v => references(v, found),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| references(v, found)),
        _ => {}
    }
}

/// Whether `serde_json` keeps keys in order depends on what else is built with this crate.
fn sorted(v: Value) -> Value {
    match v {
        Value::Object(o) => {
            let fields: BTreeMap<String, Value> = o.into_iter().collect();
            Value::Object(fields.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(a) => a.into_iter().map(sorted).collect(),
        v => v,
    }
}

/// `docs/openapi.json` is for reading without a server. After a change to the API, write it
/// again: `UPDATE_OPENAPI=1 cargo test -p apitorrent-server --test openapi`.
#[test]
fn the_copy_in_the_repository_is_up_to_date() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/openapi.json");
    let mut now = serde_json::to_string_pretty(&sorted(apitorrent_server::openapi())).unwrap();
    now.push('\n');
    if std::env::var_os("UPDATE_OPENAPI").is_some() {
        std::fs::write(&file, &now).unwrap();
    }
    let copy = std::fs::read_to_string(&file)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        copy == now,
        "docs/openapi.json is out of date. Write it again with: UPDATE_OPENAPI=1 cargo test \
         -p apitorrent-server --test openapi"
    );
}

#[test]
fn every_operation_is_described() {
    let doc = apitorrent_server::openapi();
    let tags: BTreeSet<&str> = doc["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut ids = BTreeSet::new();
    let mut used = BTreeSet::new();
    for (name, op) in operations(&doc) {
        let id = op["operationId"].as_str().unwrap();
        assert!(ids.insert(id), "{name}: another operation is {id} too");
        let summary = op["summary"].as_str().unwrap_or_default();
        assert!(summary.ends_with('.'), "{name}: {summary:?}");
        for tag in op["tags"].as_array().unwrap() {
            let tag = tag.as_str().unwrap();
            assert!(tags.contains(tag), "{name}: no such tag: {tag}");
            used.insert(tag);
        }
        let mut in_path = Vec::new();
        for p in op["parameters"].as_array().into_iter().flatten() {
            assert_ne!(p["description"], Value::Null, "{name}: {}", p["name"]);
            if p["in"] == "path" {
                in_path.push(p["name"].as_str().unwrap());
            }
        }
        let expected = name.split(['{', '}']).skip(1).step_by(2);
        assert!(expected.eq(in_path), "{name}: its path's parameters");
        for (status, r) in op["responses"].as_object().unwrap() {
            assert_ne!(r["description"], Value::Null, "{name}: {status}");
        }
    }
    assert_eq!(used, tags);
    assert!(ids.len() > 190, "{}", ids.len());

    let mut refs = BTreeSet::new();
    references(&doc, &mut refs);
    for r in refs {
        let pointer = r.strip_prefix('#').unwrap();
        assert!(doc.pointer(pointer).is_some(), "nothing at {r}");
    }
}

/// A handler names the type it answers with twice: in its own type, and in its description.
/// (Those that answer with a plain `Response` say it only in the description, which
/// `common::contract` checks.)
#[test]
fn answers_are_the_handlers_types() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    let mut left = vec![src];
    while let Some(path) = left.pop() {
        if path.is_dir() {
            left.extend(std::fs::read_dir(path).unwrap().map(|f| f.unwrap().path()));
            continue;
        }
        let text = std::fs::read_to_string(path).unwrap();
        let text: String = text.split_whitespace().collect();
        for described in text.split("#[utoipa::path(").skip(1) {
            let (about, handler) = described.split_once("asyncfn").unwrap();
            let (name, handler) = handler.split_once('(').unwrap();
            let answers = handler.split_once('{').unwrap().0;
            let answers = answers.rsplit_once("->").unwrap().1;
            let named = about.split_once("body=").map(|(_, b)| up_to_close(b));
            if let Some((_, json)) = answers.split_once("Json<") {
                let json = up_to_close(json);
                // Any JSON: the document itself.
                if json != "Value" {
                    assert_eq!(named, Some(json), "{name}");
                    checked += 1;
                }
            } else if answers.contains("StatusCode") {
                assert_eq!(named, None, "{name}");
                checked += 1;
            }
        }
    }
    assert!(checked > 90, "{checked}");
}

/// The type at the start of `s`, up to the bracket that closes what it is in.
fn up_to_close(s: &str) -> &str {
    let mut open = 0;
    let end = s.find(|c| {
        match c {
            '<' | '(' => open += 1,
            '>' | ')' => open -= 1,
            _ => {}
        }
        open < 0 || open == 0 && c == ','
    });
    &s[..end.unwrap_or(s.len())]
}

/// Answers that no other test asks for.
#[tokio::test]
async fn answers_nothing_else_asks_for() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let f = AuthFixture::new(dir.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let first = serde_json::json!({
        "token": f.setup_token(), "username": "admin", "password": common::PASSWORD,
    });
    let r = send(&app, Req::post("/api/v1/auth/setup/password").json(&first)).await;
    assert_eq!(r.status, StatusCode::OK);
    let cookie = r.cookie();
    let ask = |r: Req, status: u16| {
        let (app, r) = (app.clone(), r.cookie(&cookie).browser());
        async move {
            let r = send(&app, r).await;
            assert_eq!(r.status, status, "{}", String::from_utf8_lossy(&r.body));
            r
        }
    };
    let tv = serde_json::json!({ "slug": "tv", "name": "TV" });
    let tv = ask(Req::post("/api/v1/spaces").json(&tv), 201).await.json();
    ask(Req::get("/api/v1/spaces"), 200).await;
    ask(Req::get("/api/v1/spaces/tv"), 200).await;
    let change = Req::new("PUT", "/api/v1/spaces/tv").json(&tv);
    ask(change, 200).await;
    ask(Req::new("DELETE", "/api/v1/spaces/tv"), 204).await;
    ask(Req::get("/api/v1/import/waiting"), 200).await;
    ask(Req::get("/api/v1/import/moves"), 200).await;
    ask(Req::get("/api/v1/import/following"), 200).await;
    ask(Req::get("/api/v1/peer-countries"), 200).await;
    let none = serde_json::json!({ "ids": [] });
    ask(Req::post("/api/v1/import/take-over").json(&none), 200).await;
    core.shutdown().await.unwrap();
}

/// Every operation needs signing in, except those the document says don't.
#[tokio::test]
async fn what_works_without_signing_in() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let f = AuthFixture::new(dir.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let doc = apitorrent_server::openapi();
    for (name, op) in operations(&doc) {
        let (method, path) = name.split_once(' ').unwrap();
        let method: &'static str = ["GET", "POST", "PUT", "PATCH", "DELETE"]
            .into_iter()
            .find(|m| *m == method)
            .unwrap();
        let uri = format!("/api/v1{}", path.replace(['{', '}'], ""));
        let r = send(&app, Req::new(method, uri)).await;
        let open = op["security"].as_array().is_some_and(Vec::is_empty);
        let refused = r.status == StatusCode::UNAUTHORIZED && r.code() == "unauthenticated";
        assert_eq!(refused, !open, "{name}: {}", r.status);
    }
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_server_serves_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let f = AuthFixture::new(dir.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let r = send(&app, Req::get("/api/v1/openapi.json").bearer(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), apitorrent_server::openapi());
    core.shutdown().await.unwrap();
}
