use apitorrent_text::{Text, text};
use std::error::Error as StdError;
use std::io;

pub(crate) type BoxError = Box<dyn StdError + Send + Sync>;

/// Why an HTTP request got no answer. The text leaves the URL out, which can hold a passkey.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum RequestError {
    Timeout,
    Failed(BoxError),
}

impl RequestError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Timeout => text!("it took too long"),
            Self::Failed(e) => Text::of(&**e),
        }
    }
}

apitorrent_text::told!(RequestError);

impl RequestError {
    pub(crate) fn failed(e: impl Into<BoxError>) -> Self {
        let e = e.into();
        let mut cause: Option<&(dyn StdError + 'static)> = Some(&*e);
        while let Some(c) = cause {
            if c.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::TimedOut)
            {
                return Self::Timeout;
            }
            cause = c.source();
        }
        Self::Failed(e)
    }
}

impl From<reqwest::Error> for RequestError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::Timeout
        } else {
            Self::Failed(e.without_url().into())
        }
    }
}

/// Why a tracker request failed.
///
/// The variants separate what the tracker said ([`TrackerError::Failure`]) from what went
/// wrong on the way ([`TrackerError::Network`], [`TrackerError::Timeout`]) and from
/// responses we refused to trust ([`TrackerError::Malformed`],
/// [`TrackerError::ResponseTooLarge`]). The engine uses this to decide how soon to retry.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum TrackerError {
    /// The tracker answered, and refused the request: the HTTP `failure reason`, or a BEP 15
    /// error packet.
    Failure(String),
    /// The response could not be parsed, or broke the protocol.
    Malformed(String),
    /// The tracker did not answer in time (after every UDP retransmission, or within the
    /// HTTP request timeout).
    Timeout,
    /// The connection failed: DNS, TCP, UDP, TLS (including a certificate that failed
    /// verification), or a refused redirect.
    Network(#[source] Box<dyn StdError + Send + Sync>),
    /// The tracker answered over HTTP with a non-success status and no bencoded failure.
    HttpStatus(u16),
    /// The response body was larger than the configured limit.
    ResponseTooLarge { limit: usize },
    /// The announce URL's scheme is not `http`, `https` or `udp`.
    UnsupportedScheme(String),
    /// The announce URL could not be parsed, or lacks a host or port.
    InvalidUrl(String),
    /// The tracker's URL does not follow the BEP 48 convention, so it has no scrape URL.
    ScrapeUnsupported,
    /// The request itself is not valid, such as a scrape with no info-hashes.
    InvalidRequest(&'static str),
    /// A UDP tracker, while tracker connections go through a proxy that can't carry UDP
    /// (HTTP or SOCKS4). It isn't reached around the proxy.
    UdpNotProxied,
    /// A tracker on I2P, asked for on the ordinary network.
    OnlyOverI2p,
    /// A tracker on I2P that isn't an HTTP one.
    UnsupportedOverI2p(String),
}

impl TrackerError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Failure(why) => text!("tracker reported failure"; why),
            Self::Malformed(why) => text!("malformed tracker response"; why),
            Self::Timeout => text!("tracker timed out"),
            Self::Network(why) => text!("network error"; Text::of(&**why)),
            Self::HttpStatus(status) => text!("tracker returned HTTP status {status}", status),
            Self::ResponseTooLarge { limit } => {
                text!("tracker response is larger than {limit} bytes", limit)
            }
            Self::UnsupportedScheme(scheme) => {
                text!("unsupported tracker URL scheme \"{scheme}\"", scheme)
            }
            Self::InvalidUrl(why) => text!("invalid tracker URL"; why),
            Self::ScrapeUnsupported => text!("tracker does not support scrape"),
            Self::InvalidRequest(why) => text!("invalid tracker request"; why),
            Self::UdpNotProxied => {
                text!("UDP trackers can't be reached through an HTTP or SOCKS4 proxy")
            }
            Self::OnlyOverI2p => text!("this tracker is on I2P, and this torrent doesn't use I2P"),
            Self::UnsupportedOverI2p(scheme) => text!(
                "{scheme} trackers aren't supported over I2P, only http ones",
                scheme
            ),
        }
    }
}

apitorrent_text::told!(TrackerError);

impl TrackerError {
    pub(crate) fn malformed(msg: impl Into<String>) -> Self {
        Self::Malformed(msg.into())
    }

    pub(crate) fn network(e: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self::Network(e.into())
    }

    /// Whether this came from the tracker itself rather than from the path to it. A tracker
    /// that answered is reachable, so the engine can keep its normal announce interval.
    pub fn is_tracker_failure(&self) -> bool {
        matches!(self, Self::Failure(_))
    }
}

impl From<RequestError> for TrackerError {
    fn from(e: RequestError) -> Self {
        match e {
            RequestError::Timeout => Self::Timeout,
            RequestError::Failed(e) => Self::Network(e),
        }
    }
}

impl From<reqwest::Error> for TrackerError {
    fn from(e: reqwest::Error) -> Self {
        RequestError::from(e).into()
    }
}
