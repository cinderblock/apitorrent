//! The OpenAPI document of `/api/v1`, made from the handlers and the types they use.
//!
//! Each handler's `#[utoipa::path]` is its route (see [`crate::api`]) and its description.
//! Request bodies and parameters come from the handler's arguments. What an answer holds is
//! named in the attribute, so the tests compare every answer they get with the document
//! (`tests/common`). This module adds what holds for all of them: signing in, errors, and
//! where the API is.

use axum::{Extension, Json};
use serde_json::{Map, Value, json};
use utoipa::{PartialSchema as _, ToSchema as _};

use apitorrent_types::transfer::HistoryRange;
use apitorrent_types::{API_VERSION, ApiError};

use crate::authn::RequestCtx;

/// A file, as an answer or a request's body.
#[derive(Debug, utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
#[allow(dead_code, reason = "it stands for the bytes in the document")]
pub(crate) struct Binary(Vec<u8>);

const ABOUT: &str = "\
The API of an apitorrent server. The web UI, the desktop app, and the command line use it too.\n\n\
Sign in with an API token (Account → API tokens) in the `Authorization` header: \
`Authorization: Bearer <token>`. A token works in one space.\n\n\
Field names are camelCase. Sizes are in bytes, speeds in bytes per second, and times in \
milliseconds since 1970-01-01 UTC. An error answers with an `ApiError`: go by its `code`, since \
the message may change.\n\n\
New fields can appear at any time, so ignore those you don't know. Plugins can add routes of \
their own below `/plugins/{id}/`, which aren't described here. Neither is `/metrics`, beside \
`/api`: the figures for Prometheus.";

const TAGS: &[(&str, &str)] = &[
    ("Torrents", "List, add, change, and remove torrents."),
    (
        "Downloads",
        "Download files from links, and save credentials for their servers.",
    ),
    ("Making torrents", "Make torrents from files on the server."),
    ("Jobs", "Work that goes on in the background."),
    (
        "Import",
        "Bring torrents over from another client, here or on another machine.",
    ),
    ("Filters", "Saved filters for the torrent list."),
    (
        "Automation",
        "Rules that add torrents, and channels between servers.",
    ),
    (
        "Library",
        "Identical files on disk, and folders outside torrents.",
    ),
    ("Search", "Search for torrents through plugins."),
    (
        "Shared media",
        "Films, music, and pictures for TVs, and between servers.",
    ),
    (
        "Trash and backups",
        "Removed files, files no torrent uses, and backups.",
    ),
    ("Server", "How the server is doing."),
    ("Settings", "The server's settings."),
    (
        "Spaces",
        "Separate sets of torrents, each with its members.",
    ),
    ("Users", "People with an account, and invitations."),
    ("Signing in", "Passkeys, passwords, and links."),
    ("Account", "Your own passkeys, tokens, and sessions."),
    ("Devices", "Apps paired with your account."),
    ("Plugins", "Install and manage plugins."),
    ("Updates", "New versions of the server."),
];

/// What a path's parameters are, by what the path starts with.
const PARAMETERS: &[(&str, &str, &str)] = &[
    ("/torrents/", "id", "The torrent's id: its info-hash."),
    ("/torrents/", "match", "The match's id: its info-hash."),
    ("/search/", "id", "The search's id."),
    (
        "/torrents/",
        "index",
        "The file's number in the torrent, from 0.",
    ),
    ("/torrents/", "number", "The file's number in the archive."),
    ("/spaces/", "slug", "The space's short name in URLs."),
    ("/spaces/", "user", "The user's id."),
    ("/users/", "id", "The user's id."),
    ("/jobs/", "id", "The job's id."),
    ("/backups/", "name", "The backup's file name."),
    ("/bans/", "ip", "The banned address."),
    ("/media/servers/", "id", "The server's id."),
    ("/media/shared/", "id", "The folder's or file's id."),
    ("/import/", "client", "The client the torrents are in."),
    ("/import/", "id", "The move's id."),
    ("/plugins/", "id", "The plugin's id."),
    ("/roots/", "id", "The storage folder's id."),
    ("/trash/", "id", "The item's id."),
    ("/library/", "id", "The library folder's id."),
    ("/downloads/", "id", "The download's id."),
    ("/news-servers/", "id", "The news server's id."),
    ("/filters/", "id", "The filter's id."),
    ("/links/", "id", "The link's id, not its secret."),
    ("/links/", "secret", "The link's secret."),
    (
        "/links/",
        "path",
        "The file's name, or anything else. For a folder: its name, a slash, and the path of \
         what is in it. Slashes in it are plain ones.",
    ),
    ("/rules/", "id", "The rule's id."),
    ("/channels/", "id", "The channel's id."),
    ("/subscriptions/", "id", "The subscription's id."),
    ("/invitations/", "id", "The invitation's id."),
    ("/auth/passkeys/", "id", "The passkey's id."),
    ("/auth/tokens/", "id", "The token's id, not the token."),
    ("/auth/sessions/", "id", "The session's id."),
    ("/auth/devices/", "id", "The device's id."),
];

/// This document, in OpenAPI 3.1.
#[utoipa::path(
    get,
    path = "/openapi.json",
    operation_id = "getOpenApi",
    tag = "Server",
    responses((status = 200, body = Object))
)]
pub(crate) async fn handler(Extension(ctx): Extension<RequestCtx>) -> Json<Value> {
    // Made when it is asked for: it is large, and hardly ever needed.
    let mut doc = document();
    for server in doc["servers"].as_array_mut().into_iter().flatten() {
        if let Some(url) = server["url"].as_str() {
            server["url"] = format!("{}{url}", ctx.base).into();
        }
    }
    Json(doc)
}

/// The document.
///
/// # Panics
///
/// When it can't be written as JSON, which the tests rule out.
pub fn document() -> Value {
    let mut api = crate::api().into_openapi();
    // Bodies bring their schemas along. `ApiError` is every operation's answer when something
    // goes wrong, and the other is in a query.
    let schemas = &mut api.components.get_or_insert_default().schemas;
    schemas.insert(ApiError::name().into(), ApiError::schema());
    schemas.insert(HistoryRange::name().into(), HistoryRange::schema());
    let mut doc = serde_json::to_value(api).expect("the document is plain JSON");
    doc["info"] = json!({
        "title": "apitorrent",
        "version": API_VERSION.to_string(),
        "description": ABOUT,
        "license": { "name": "MIT", "identifier": "MIT" },
    });
    doc["servers"] = json!([
        {
            "url": "/api/v1",
            "description": "In the token's space, or the one you used last.",
        },
        {
            "url": "/s/{space}/api/v1",
            "description": "In a space of your choice.",
            "variables": {
                "space": { "default": "default", "description": "The space's short name in URLs." },
            },
        },
    ]);
    doc["tags"] = TAGS
        .iter()
        .map(|(name, about)| json!({ "name": name, "description": about }))
        .collect();
    doc["security"] = json!([{ "token": [] }, { "session": [] }]);
    doc["components"]["securitySchemes"] = json!({
        "token": {
            "type": "http",
            "scheme": "bearer",
            "description": "An API token, or a paired device's.",
        },
        "session": {
            "type": "apiKey",
            "in": "cookie",
            "name": crate::authn::SECURE_COOKIE,
            "description": "A browser's session. Over plain HTTP the cookie is \
                            `apitorrent-session`.",
        },
    });
    if let Some(paths) = doc["paths"].as_object_mut() {
        // The router's way to write a parameter that takes the rest of the path.
        *paths = std::mem::take(paths)
            .into_iter()
            .map(|(path, item)| (path.replace("{*", "{"), item))
            .collect();
        for (path, item) in paths {
            for operation in item.as_object_mut().into_iter().flat_map(Map::values_mut) {
                complete(path, operation);
            }
        }
    }
    plain_text(&mut doc);
    doc
}

/// What every operation has in common.
fn complete(path: &str, operation: &mut Value) {
    if crate::authn::is_public(path) {
        operation["security"] = json!([]);
    }
    if let Some(responses) = operation["responses"].as_object_mut() {
        for (status, response) in &mut *responses {
            if response["description"].as_str().is_none_or(str::is_empty) {
                let about = match status.as_str() {
                    "101" => "The connection is a WebSocket from here on.",
                    "201" => "Created.",
                    "202" => "Started. It goes on in the background.",
                    "204" => "Done. There is nothing to answer.",
                    _ => "Done.",
                };
                response["description"] = about.into();
            }
        }
        responses.insert(
            "default".to_owned(),
            json!({
                "description": "It didn't work.",
                "content": {
                    "application/json": { "schema": { "$ref": "#/components/schemas/ApiError" } },
                },
            }),
        );
    }
    let parameters = operation.get_mut("parameters");
    for p in parameters
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if p["in"] != "path" {
            continue;
        }
        let about = PARAMETERS
            .iter()
            .find(|(start, name, _)| path.starts_with(start) && p["name"] == *name);
        if let Some((_, _, about)) = about {
            p["description"] = (*about).into();
        }
    }
}

/// Rust's documentation links mean nothing here: [`Settings::proxy`] becomes `Settings::proxy`.
fn plain_text(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (key, v) in o {
                match v {
                    Value::String(s) if key == "description" || key == "summary" => {
                        *s = without_links(s);
                    }
                    v => plain_text(v),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(plain_text),
        _ => {}
    }
}

fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("[`") {
        let (before, link) = rest.split_at(at);
        out.push_str(before);
        let name = link[2..].split('`').next().unwrap_or_default();
        let after = &link[2 + name.len()..];
        let Some(after) = after.strip_prefix("`]") else {
            out.push_str("[`");
            rest = &link[2..];
            continue;
        };
        out.extend(["`", name, "`"]);
        rest = after;
        // `[`text`](target)`: a path in the code, unless it is an address.
        if rest.starts_with('(')
            && !rest.starts_with("(http")
            && let Some(close) = rest.find(')')
        {
            rest = &rest[close + 1..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_links_become_plain_text() {
        for (from, to) in [
            ("See [`Settings::proxy`].", "See `Settings::proxy`."),
            ("a [`b`](crate::b) c [`d`]", "a `b` c `d`"),
            (
                "[`x` y] and [z](https://example.com)",
                "[`x` y] and [z](https://example.com)",
            ),
            ("nothing", "nothing"),
        ] {
            assert_eq!(without_links(from), to);
        }
    }
}
