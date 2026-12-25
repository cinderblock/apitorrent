//! Which language a request's answer is in.

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;

use apitorrent_text::{Language, in_language};

fn accepted(headers: &HeaderMap) -> Option<Language> {
    let wanted = headers.get(header::ACCEPT_LANGUAGE)?.to_str().ok()?;
    Language::accepted(wanted)
}

/// Answer in the language that the request asks for. One that asks for none, as a script's does,
/// gets plain English.
pub(crate) async fn layer(req: Request, next: Next) -> Response {
    let language = accepted(req.headers());
    let mut answer = in_language(language, next.run(req)).await;
    if language.is_some() {
        let vary = HeaderValue::from_static("accept-language");
        answer.headers_mut().append(header::VARY, vary);
    }
    answer
}

/// Always in plain English: for an AI assistant, which translates as it likes.
pub(crate) async fn english(req: Request, next: Next) -> Response {
    in_language(None, next.run(req)).await
}
