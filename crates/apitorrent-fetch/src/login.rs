//! Credentials for servers that files come from.

use apitorrent_text::{Text, text};
use std::fmt;

use apitorrent_tracker::reqwest::header::{
    AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue,
};
use base64::Engine as _;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use url::Url;

/// A server, as credentials are kept for it: a scheme, a host, and a port. Credentials for
/// one are never sent to another, not to another port and not from HTTPS to HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Origin(String);

impl Origin {
    /// The server of an HTTP or HTTPS URL.
    pub fn of(url: &Url) -> Option<Self> {
        (matches!(url.scheme(), "http" | "https") && url.has_host())
            .then(|| Self(url.origin().ascii_serialization()))
    }

    /// From what a user typed: `https://files.example`, or a longer URL there.
    pub fn parse(text: &str) -> Option<Self> {
        Self::of(&Url::parse(text.trim()).ok()?)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How to sign in to a server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Login {
    /// A user name and a password (HTTP Basic).
    Basic { username: String, password: String },
    /// `Authorization: Bearer …`.
    Bearer { token: String },
    /// A header of any name, such as `X-Api-Key`.
    Header { name: String, value: String },
    /// A `Cookie` header, as a signed-in browser sends it.
    Cookies { value: String },
}

/// Secrets stay out of logs.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Basic { .. } => "Basic(..)",
            Self::Bearer { .. } => "Bearer(..)",
            Self::Header { .. } => "Header(..)",
            Self::Cookies { .. } => "Cookies(..)",
        })
    }
}

/// Why credentials can't be sent. It never quotes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum BadLogin {
    Empty,
    Colon,
    Name,
    Taken,
    Characters,
}

impl BadLogin {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Empty => text!("there is nothing in it"),
            Self::Colon => text!("a user name can't have a colon in it"),
            Self::Name => text!("that isn't a header's name"),
            Self::Taken => text!("a header of that name is set by apitorrent itself"),
            Self::Characters => text!("it has characters that a header can't hold"),
        }
    }
}

apitorrent_text::told!(BadLogin);

/// Headers that say how a file is sent. Setting one would break the download, or send the
/// request somewhere else.
const TAKEN: &[&str] = &[
    "accept-encoding",
    "connection",
    "content-length",
    "expect",
    "host",
    "if-range",
    "proxy-authorization",
    "range",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

impl Login {
    /// The header that signs in.
    pub fn header(&self) -> Result<(HeaderName, HeaderValue), BadLogin> {
        let (name, value) = match self {
            Self::Basic { username, password } => {
                if username.is_empty() && password.is_empty() {
                    return Err(BadLogin::Empty);
                }
                if username.contains(':') {
                    return Err(BadLogin::Colon);
                }
                let both = format!("{username}:{password}");
                let both = base64::engine::general_purpose::STANDARD.encode(both);
                (AUTHORIZATION, format!("Basic {both}"))
            }
            Self::Bearer { token } => {
                let token = token.trim();
                if token.is_empty() {
                    return Err(BadLogin::Empty);
                }
                (AUTHORIZATION, format!("Bearer {token}"))
            }
            Self::Header { name, value } => {
                let name: HeaderName = name.trim().parse().map_err(|_| BadLogin::Name)?;
                if TAKEN.contains(&name.as_str()) {
                    return Err(BadLogin::Taken);
                }
                (name, value.trim().to_owned())
            }
            Self::Cookies { value } => {
                let value = value.trim();
                let value = value.strip_prefix("Cookie:").unwrap_or(value).trim();
                (COOKIE, value.to_owned())
            }
        };
        if value.is_empty() {
            return Err(BadLogin::Empty);
        }
        let mut value = HeaderValue::from_str(&value).map_err(|_| BadLogin::Characters)?;
        value.set_sensitive(true);
        Ok((name, value))
    }
}

/// Credentials by server.
#[derive(Debug, Clone, Default)]
pub struct Logins(Vec<(Origin, Login)>);

impl Logins {
    /// Add credentials. They replace those the server had.
    pub fn add(&mut self, origin: Origin, login: Login) {
        self.0.retain(|(o, _)| *o != origin);
        self.0.push((origin, login));
    }

    /// The headers to sign in to the server of `url`: none if there is nothing for it.
    pub(crate) fn headers(&self, url: &Url) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(origin) = Origin::of(url)
            && let Some((_, login)) = self.0.iter().find(|(o, _)| *o == origin)
            && let Ok((name, value)) = login.header()
        {
            headers.insert(name, value);
        }
        headers
    }

    /// Whether there is anything for the server of `url`.
    pub fn has(&self, url: &Url) -> bool {
        !self.headers(url).is_empty()
    }
}

/// Take the user name and password out of a URL, if it has them. They sign in to its server.
pub fn split_url(url: &mut Url) -> Option<Login> {
    if url.username().is_empty() && url.password().is_none() {
        return None;
    }
    let plain = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
    let login = Login::Basic {
        username: plain(url.username()),
        password: plain(url.password().unwrap_or_default()),
    };
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(login)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn sent(login: &Login) -> (String, String) {
        let (name, value) = login.header().unwrap();
        assert!(value.is_sensitive());
        (name.to_string(), value.to_str().unwrap().to_owned())
    }

    #[test]
    fn each_kind_is_a_header() {
        let basic = Login::Basic {
            username: "Aladdin".into(),
            password: "open sesame".into(),
        };
        let auth = |v: &str| ("authorization".to_owned(), v.to_owned());
        assert_eq!(sent(&basic), auth("Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="));
        let bearer = Login::Bearer {
            token: " abc\n".into(),
        };
        assert_eq!(sent(&bearer), auth("Bearer abc"));
        let header = Login::Header {
            name: "X-Api-Key".into(),
            value: "k".into(),
        };
        assert_eq!(sent(&header), ("x-api-key".into(), "k".into()));
        let cookies = Login::Cookies {
            value: "Cookie: a=1; b=2".into(),
        };
        assert_eq!(sent(&cookies), ("cookie".into(), "a=1; b=2".into()));
    }

    #[test]
    fn bad_ones_are_refused() {
        let header = |name: &str, value: &str| {
            Login::Header {
                name: name.into(),
                value: value.into(),
            }
            .header()
            .unwrap_err()
        };
        assert_eq!(header("X Y", "v"), BadLogin::Name);
        assert_eq!(header("Host", "v"), BadLogin::Taken);
        assert_eq!(header("range", "v"), BadLogin::Taken);
        assert_eq!(header("X-Y", " "), BadLogin::Empty);
        assert_eq!(header("X-Y", "a\r\nHost: b"), BadLogin::Characters);
        let colon = Login::Basic {
            username: "a:b".into(),
            password: String::new(),
        };
        assert_eq!(colon.header().unwrap_err(), BadLogin::Colon);
    }

    #[test]
    fn a_login_is_for_one_server_only() {
        let mut logins = Logins::default();
        let origin = Origin::parse("https://Files.example/some/where").unwrap();
        assert_eq!(origin.as_str(), "https://files.example");
        logins.add(origin, Login::Bearer { token: "t".into() });
        assert!(logins.has(&url("https://files.example/x")));
        assert!(logins.has(&url("https://files.example:443/x")));
        for other in [
            "http://files.example/x",
            "https://files.example:8443/x",
            "https://cdn.files.example/x",
            "https://files.example.evil/x",
        ] {
            assert!(!logins.has(&url(other)), "{other}");
        }
        assert_eq!(Origin::parse("ftp://files.example"), None);
        assert_eq!(Origin::parse("files.example"), None);
    }

    #[test]
    fn a_url_gives_up_its_password() {
        let mut u = url("https://me%40x:p%3Aw@files.example/a");
        let login = split_url(&mut u).unwrap();
        assert_eq!(u.as_str(), "https://files.example/a");
        let expected = Login::Basic {
            username: "me@x".into(),
            password: "p:w".into(),
        };
        assert_eq!(login, expected);
        assert_eq!(format!("{login:?}"), "Basic(..)");
        assert_eq!(split_url(&mut u), None);
    }
}
