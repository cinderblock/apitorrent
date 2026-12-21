//! Holds requests and answers to the OpenAPI document. Every test that sends a request through
//! `common::send` checks it, so a handler that answers with something else than its
//! description says fails the tests that use it.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use axum::http::StatusCode;
use jsonschema::Validator;
use serde_json::Value;

static DOCUMENT: LazyLock<Value> = LazyLock::new(apitorrent_server::openapi);
static VALIDATORS: LazyLock<Mutex<HashMap<String, Arc<Validator>>>> = LazyLock::new(Mutex::default);

/// A request that was sent, and its answer.
pub struct Exchange<'a> {
    pub method: &'a str,
    pub uri: &'a str,
    pub request: Option<&'a str>,
    pub status: StatusCode,
    pub content_type: Option<&'a str>,
    pub answer: &'a [u8],
}

/// Panics when the document says otherwise. Paths that aren't in it (a plugin's, the web UI's)
/// are left alone.
pub fn check(x: &Exchange<'_>) {
    let Some((path, operation)) = find(x.method, x.uri) else {
        return;
    };
    let what = format!("{} {path}", x.method);
    let responses = &operation["responses"];
    let documented = &responses[x.status.as_str()];
    if !x.status.is_success() {
        // 404 can also be the router's own, without a body.
        if x.content_type == Some("application/json") {
            let answer = body(&what, x.answer);
            matches(
                &format!("{what} {}", x.status),
                &responses["default"],
                &answer,
            );
        }
        return;
    }
    assert!(
        documented.is_object(),
        "{what} answered {}, which its description doesn't name",
        x.status
    );
    let query = x.uri.split_once('?').map_or("", |(_, q)| q);
    for name in query.split('&').filter_map(|p| p.split('=').next()) {
        let named = operation["parameters"].as_array().into_iter().flatten();
        assert!(
            name.is_empty() || { named }.any(|p| p["in"] == "query" && p["name"] == name),
            "{what} took a query parameter that isn't described: {name}"
        );
    }
    // An operation that takes nothing doesn't look at what it is sent.
    let takes = &operation["requestBody"];
    if let Some(sent) = x.request.filter(|_| !takes.is_null()) {
        let content = &takes["content"]["application/json"];
        assert!(
            content.is_object(),
            "{what} took a body that isn't described"
        );
        let sent = body(&what, sent.as_bytes());
        // Handlers ignore fields they don't know.
        valid(&format!("{what} request"), &content["schema"], &sent, false);
    }
    match x.content_type {
        Some("application/json") => {
            let answer = body(&what, x.answer);
            matches(&format!("{what} {}", x.status), documented, &answer);
        }
        Some(other) => assert!(
            documented["content"][other].is_object()
                // `video/*`
                || other.split_once('/').is_some_and(|(kind, _)| {
                    documented["content"][format!("{kind}/*")].is_object()
                }),
            "{what} answered with {other}, which its description doesn't name"
        ),
        None => assert!(
            documented["content"].is_null() || x.answer.is_empty() && x.method == "HEAD",
            "{what} answered nothing, and its description says it does"
        ),
    }
}

fn body(what: &str, bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{what}: not JSON: {e}"))
}

fn matches(what: &str, response: &Value, answer: &Value) {
    let content = &response["content"]["application/json"];
    assert!(
        content.is_object(),
        "{what}: it answers with JSON, and its description doesn't say so"
    );
    valid(what, &content["schema"], answer, true);
}

/// `value` is what `schema` says. With `closed`, it has no fields that a named type doesn't
/// have.
fn valid(what: &str, schema: &Value, value: &Value, closed: bool) {
    let validator = VALIDATORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(format!("{closed} {schema}"))
        .or_insert_with(|| {
            let mut root = schema.clone();
            root["components"] = DOCUMENT["components"].clone();
            if closed {
                close(&mut root);
                root.get_mut("items").map(close);
            }
            let v = jsonschema::draft202012::new(&root);
            Arc::new(v.unwrap_or_else(|e| panic!("{what}: not a schema: {e}")))
        })
        .clone();
    let wrong: Vec<String> = validator
        .iter_errors(value)
        .map(|e| format!("  {}: {e}", e.instance_path()))
        .collect();
    assert!(
        wrong.is_empty(),
        "{what} isn't what the OpenAPI document says:\n{}\nin {value:#}",
        wrong.join("\n")
    );
}

fn close(schema: &mut Value) {
    if schema["$ref"].is_string() {
        schema["unevaluatedProperties"] = false.into();
    }
}

/// The described path and operation a request is for. A path without parameters goes before
/// one with them, as in the router.
fn find(method: &str, uri: &str) -> Option<(&'static str, &'static Value)> {
    let path = uri.split('?').next()?;
    let path = match path.strip_prefix("/s/") {
        Some(rest) => &rest[rest.find('/')?..],
        None => path,
    };
    let parts: Vec<&str> = path.strip_prefix("/api/v1")?.split('/').collect();
    let paths = DOCUMENT["paths"].as_object()?;
    let is_parameter = |p: &str| p.starts_with('{');
    let fits = |template: &str| {
        let template: Vec<&str> = template.split('/').collect();
        template.len() == parts.len()
            && template
                .iter()
                .zip(&parts)
                .all(|(t, p)| is_parameter(t) || t == p)
    };
    let (template, item) = paths
        .iter()
        .filter(|(t, _)| fits(t))
        .min_by_key(|(t, _)| t.split('/').map(is_parameter).collect::<Vec<_>>())?;
    let method = if method == "HEAD" { "GET" } else { method };
    let operation = item.get(method.to_ascii_lowercase())?;
    Some((template.as_str(), operation))
}
