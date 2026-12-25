//! Links to a file or a folder, for programs that can't sign in: made, listed, and revoked by
//! whoever they belong to, and opened by anyone who has one (see `apitorrent_auth::links`).
//!
//! A link to a folder opens as a page that lists what is finished in it. It is what web servers
//! show for a folder, so programs that download from those (`wget -r`, `rclone`) understand it.
//! Archives are folders there (see `apitorrent_core::tree`).
//!
//! A link's secret is in its path, so its path stays out of the log ([`shown_path`]).

use apitorrent_text::{Text, text};
use std::borrow::Cow;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_auth::{LinkTo, Linked, Principal};
use apitorrent_core::Key;
use apitorrent_core::content::ContentError;
use apitorrent_core::inside::Which;
use apitorrent_core::tree::{Folder, Node, TreeFile};
use apitorrent_types::links::{CreateLinkRequest, CreatedLink, FileLink};

use crate::AppState;
use crate::auth_routes::{AuthResult, enabled, principal};
use crate::authn::RequestCtx;
use crate::content_routes::{Access, refusal, send_file};
use crate::download::encoded;
use crate::openapi::Binary;
use crate::routes::error;
use crate::space::Here;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(list, create))
        .routes(routes!(revoke))
        .routes(routes!(open))
}

/// Whether a path (relative to `/api/v1`) is a link itself: its secret is the permission.
pub(crate) fn is_link(path: &str) -> bool {
    path.strip_prefix("/links/")
        .is_some_and(|rest| rest.contains('/'))
}

/// A request's path for the log: without a link's secret.
pub(crate) fn shown_path(path: &str) -> Cow<'_, str> {
    const LINKS: &str = "/api/v1/links/";
    match path.find(LINKS) {
        Some(at) => Cow::Owned(format!("{}<hidden>", &path[..at + LINKS.len()])),
        None => Cow::Borrowed(path),
    }
}

/// Your links that still work, in every space.
///
/// The links themselves are only shown when they are made.
#[utoipa::path(
    get,
    path = "/links",
    operation_id = "listLinks",
    tag = "Torrents",
    responses((status = 200, body = Vec<FileLink>))
)]
async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<Vec<FileLink>>> {
    Ok(Json(enabled(&s)?.links(principal(&ctx)?)?))
}

/// Make a link to a file of a torrent, to one in an archive in it, or to a folder.
///
/// It opens in programs that can't sign in, such as video players, and works for that file or
/// folder only, until it expires or is revoked. Everyone who has it can download what is there.
///
/// A folder opens as a page with links to its files, so browsers and programs such as `wget`
/// and `rclone` can go through it. It has the finished ones, and archives are folders in it.
#[utoipa::path(
    post,
    path = "/links",
    operation_id = "createLink",
    tag = "Torrents",
    responses((status = 201, body = CreatedLink))
)]
async fn create(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<CreateLinkRequest>,
) -> Response {
    let key = here.key(req.torrent);
    let bad =
        |message: Text| error(StatusCode::BAD_REQUEST, "invalid_request", message).into_response();
    // Only to what they can have themselves.
    let (to, name, folder) = match (req.file, &req.inside, &req.folder) {
        (Some(file), inside, None) => {
            let index = usize::try_from(file).unwrap_or(usize::MAX);
            let which = inside.as_deref().map(Which::Path);
            match s.core.open(&key, index, which).await {
                Ok(f) => (
                    inside
                        .as_deref()
                        .map_or(LinkTo::File(file), |path| LinkTo::Inside(file, path)),
                    f.name().to_owned(),
                    false,
                ),
                Err(e) => return refusal(&e),
            }
        }
        (None, None, Some(folder)) => {
            let folder = folder.trim_matches('/');
            let tree = match s.core.tree(&key).await {
                Ok(t) => t,
                Err(e) => return refusal(&e),
            };
            if !matches!(tree.at(folder), Some(Node::Folder(_))) {
                return refusal(&ContentError::NotFound);
            }
            let name = match folder.rsplit('/').next().unwrap_or_default() {
                "" => tree.name,
                name => name.to_owned(),
            };
            (LinkTo::Folder(folder), name, true)
        }
        _ => return bad(text!("expected either a file or a folder")),
    };
    let to = Linked {
        space: key.space,
        torrent: &key.id,
        to,
        name: &name,
    };
    let make = |p: &Principal| Ok(enabled(&s)?.create_link(p, &to, req.hours, &ctx.meta)?);
    let made: AuthResult<_> = principal(&ctx).and_then(make);
    match made {
        Ok((secret, link)) => {
            let end = if folder { "/" } else { "" };
            let path = format!("/api/v1/links/{secret}/{}{end}", encoded(&name));
            let url = format!("{}{path}", ctx.here());
            (StatusCode::CREATED, Json(CreatedLink { url, path, link })).into_response()
        }
        Err(e) => e.into_response(),
    }
}

/// Revoke one of your links.
///
/// Downloads through it end at once.
#[utoipa::path(
    delete,
    path = "/links/{id}",
    operation_id = "revokeLink",
    tag = "Torrents",
    responses((status = 204))
)]
async fn revoke(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.revoke_link(principal(&ctx)?, &id, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// What a link is for.
///
/// It needs nothing but the link. A file answers as `getFileContent` does; the name at the end
/// is for the program that opens it, and can be anything.
///
/// A folder answers with a page that links to what is finished in it. Below its name are the
/// paths of its files and folders.
#[utoipa::path(
    get,
    path = "/links/{secret}/{*path}",
    operation_id = "openLink",
    tag = "Torrents",
    params(("secret" = String, Path), ("path" = String, Path)),
    responses(
        (status = 200, description = "The whole file, or the page of a folder.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
            (String = "text/html"),
        )),
        (status = 206, description = "The part asked for.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 304, description = "The file is the one named in `If-None-Match`."),
        (status = 308, description = "It is a folder, whose address ends in a slash."),
    )
)]
async fn open(
    State(s): State<AppState>,
    Path((secret, path)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let found = enabled(&s).and_then(|auth| Ok((auth, auth.open_link(&secret)?)));
    let (auth, link) = match found {
        Ok((auth, Some(link))) => (auth, link),
        Ok((_, None)) => {
            let (code, message) = ("link_gone", text!("this link has expired or was revoked"));
            return error(StatusCode::NOT_FOUND, code, message).into_response();
        }
        Err(e) => return e.into_response(),
    };
    let access = Access::link(auth, link.id.clone());
    let who = format!("link {}", link.id);
    let key = Key::new(link.space, link.torrent);
    let Some(folder) = &link.folder else {
        let index = link.file.and_then(|f| usize::try_from(f).ok());
        let inside = link.inside.as_deref().map(Which::Path);
        let what = (index.unwrap_or(usize::MAX), inside);
        return send_file(&s, &key, what, &method, &headers, &who, access).await;
    };
    // Behind the folder's own name.
    let (name, below) = path.split_once('/').unwrap_or((&path, ""));
    let below = below.trim_end_matches('/');
    let at = match (folder.as_str(), below) {
        ("", path) | (path, "") => path.to_owned(),
        (folder, below) => format!("{folder}/{below}"),
    };
    let tree = match s.core.tree(&key).await {
        Ok(t) => t,
        Err(e) => return refusal(&e),
    };
    match tree.at(&at) {
        None => refusal(&ContentError::NotFound),
        Some(Node::File(f)) => {
            let what = (f.file, f.inside.map(Which::Number));
            send_file(&s, &key, what, &method, &headers, &who, access).await
        }
        Some(Node::Folder(_)) if !path.ends_with('/') => {
            // Its links are relative. So is this, whatever path a proxy adds.
            let last = path.rsplit('/').next().unwrap_or_default();
            let to = format!("{}/", encoded(last));
            (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, to)]).into_response()
        }
        Some(Node::Folder(f)) => {
            let shown = match below {
                "" => name.to_owned(),
                below => format!("{name}/{below}"),
            };
            folder_page(&shown, &f, !below.is_empty())
        }
    }
}

/// The page of a folder. Names come from strangers: they are escaped, and the page is in a
/// sandbox in which no script runs and nothing else is loaded.
fn folder_page(name: &str, folder: &Folder, up: bool) -> Response {
    let mut r = axum::response::Html(folder_html(name, folder, up)).into_response();
    let h = r.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "sandbox allow-downloads allow-top-navigation; default-src 'none'; \
             style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'; \
             frame-ancestors 'none'",
        ),
        (header::CACHE_CONTROL, "private, no-cache"),
        (HeaderName::from_static("x-robots-tag"), "noindex, nofollow"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    r
}

fn folder_html(name: &str, folder: &Folder, up: bool) -> String {
    use std::fmt::Write as _;
    const STYLE: &str = "\
:root{color-scheme:light dark}\
body{font:16px/1.5 system-ui,sans-serif;max-width:60rem;margin:2rem auto;padding:0 1rem}\
h1{font-size:1.25rem;overflow-wrap:anywhere}\
table{width:100%;border-collapse:collapse}\
td{padding:.4rem 0;border-top:1px solid #8884;overflow-wrap:anywhere}\
td+td{text-align:right;white-space:nowrap;padding-left:1rem}\
p{color:#777}";
    let mut out = String::new();
    let title = escaped(name);
    let _ = write!(
        out,
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>{title}</title>\n\
         <style>{STYLE}</style>\n</head>\n<body>\n<h1>{title}</h1>\n<table>\n"
    );
    if up {
        out.push_str("<tr><td><a href=\"../\">../</a></td><td></td></tr>\n");
    }
    let mut folders: Vec<&String> = folder.folders.iter().collect();
    folders.sort_by_cached_key(|f| natural(f));
    for f in folders {
        let (to, shown) = (encoded(f), escaped(f));
        let _ = writeln!(
            out,
            "<tr><td><a href=\"{to}/\">{shown}/</a></td><td></td></tr>"
        );
    }
    let mut files: Vec<&(String, TreeFile)> = folder.files.iter().collect();
    files.sort_by_cached_key(|(f, _)| natural(f));
    for (f, file) in files {
        let (to, shown, size) = (encoded(f), escaped(f), size(file.size));
        let _ = writeln!(
            out,
            "<tr><td><a href=\"{to}\">{shown}</a></td><td>{size}</td></tr>"
        );
    }
    out.push_str("</table>\n");
    match folder.unfinished {
        0 if folder.files.is_empty() && folder.folders.is_empty() => {
            out.push_str("<p>This folder is empty.</p>\n");
        }
        0 => {}
        1 => out.push_str("<p>1 file isn’t finished yet.</p>\n"),
        n => {
            let _ = writeln!(out, "<p>{n} files aren’t finished yet.</p>");
        }
    }
    out.push_str("</body>\n</html>\n");
    out
}

/// `text` for a page. Control characters could hide something, or turn it around.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control()
                || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                out.push('\u{fffd}');
            }
            c => out.push(c),
        }
    }
    out
}

/// A key that sorts `2` before `10`, without regard for case.
fn natural(name: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 {
            let n = rest[..digits].parse().unwrap_or(u64::MAX);
            out.push((0, n, String::new()));
            rest = &rest[digits..];
        } else {
            let text = rest
                .find(|c: char| c.is_ascii_digit())
                .unwrap_or(rest.len());
            out.push((1, 0, rest[..text].to_lowercase()));
            rest = &rest[text..];
        }
    }
    out
}

fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut unit = 0;
    let mut whole = bytes;
    let mut tenths = 0;
    while whole >= 1024 && unit < UNITS.len() - 1 {
        tenths = whole % 1024 * 10 / 1024;
        whole /= 1024;
        unit += 1;
    }
    match unit {
        0 => format!("{whole}\u{a0}B"),
        _ => format!("{whole}.{tenths}\u{a0}{}", UNITS[unit]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_stay_out_of_shown_paths() {
        for (path, shown) in [
            ("/api/v1/links/abc/film.mkv", "/api/v1/links/<hidden>"),
            ("/s/tv/api/v1/links/abc/x", "/s/tv/api/v1/links/<hidden>"),
            ("/api/v1/links", "/api/v1/links"),
            ("/api/v1/torrents", "/api/v1/torrents"),
        ] {
            assert_eq!(shown_path(path), shown);
        }
    }

    #[test]
    fn a_folders_page_is_safe_and_in_order() {
        let file = |name: &str| {
            let file = TreeFile {
                size: 1536,
                modified: None,
                finished: true,
                file: 0,
                inside: None,
            };
            (name.to_owned(), file)
        };
        let folder = Folder {
            folders: vec!["Season 10".to_owned(), "season 2".to_owned()],
            files: vec![
                file("javascript:alert(1)"),
                file("<script>&\"'\u{202e}4pm"),
                file("ünï code.txt"),
            ],
            unfinished: 2,
        };
        let html = folder_html("a<b", &folder, true);
        assert!(!html.contains("<script"));
        assert!(!html.contains('\u{202e}'));
        assert!(html.contains("<title>a&lt;b</title>"));
        for part in [
            "<a href=\"../\">",
            "<a href=\"season%202/\">season 2/</a>",
            "<a href=\"javascript%3Aalert%281%29\">",
            "<a href=\"%C3%BCn%C3%AF%20code.txt\">ünï code.txt</a></td><td>1.5\u{a0}KiB</td>",
            "2 files aren’t finished yet.",
        ] {
            assert!(html.contains(part), "{part} in {html}");
        }
        let at = |text| html.find(text).unwrap();
        assert!(at("season 2/<") < at("Season 10/<"));
    }

    #[test]
    fn sizes() {
        for (bytes, shown) in [
            (0, "0\u{a0}B"),
            (1023, "1023\u{a0}B"),
            (1024, "1.0\u{a0}KiB"),
            (5 << 30, "5.0\u{a0}GiB"),
            (u64::MAX, "16777215.9\u{a0}TiB"),
        ] {
            assert_eq!(size(bytes), shown);
        }
    }

    #[test]
    fn what_is_a_link() {
        assert!(is_link("/links/abc/film.mkv"));
        assert!(is_link("/links/{secret}/{*path}"));
        for path in ["/links", "/links/", "/links/abc", "/torrents/a/b"] {
            assert!(!is_link(path), "{path}");
        }
    }
}
