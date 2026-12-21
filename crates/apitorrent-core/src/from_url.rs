//! Adding a torrent from the URL of its `.torrent` file: the server downloads it, through the
//! network interface and the proxy torrent traffic uses, and only from public addresses (see
//! [`apitorrent_tracker::guarded`]).

use std::time::Duration;

use apitorrent_tracker::Strict;
use apitorrent_tracker::guarded::{Fetched, PublicFetch};
use apitorrent_types::AddSource;
use apitorrent_types::spaces::SpaceId;
use base64::Engine as _;

use crate::automation::MAX_METAINFO;
use crate::{Core, CoreError};

/// For the whole download. The web UI's request waits for it, and reverse proxies commonly
/// give up after a minute.
const TIMEOUT: Duration = Duration::from_secs(45);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Downloads at a time, over everyone.
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

impl Core {
    /// What `url` leads to: a `.torrent` file or a magnet link. Errors leave the URL out, as
    /// it may hold a passkey. It is asked for over the network interfaces of `space`, or the
    /// server's.
    pub(crate) async fn fetch_source(
        &self,
        url: &str,
        space: Option<SpaceId>,
    ) -> Result<AddSource, CoreError> {
        let _slot = SLOTS.acquire().await.expect("never closed");
        let proxy = self
            .inner
            .session
            .proxy()
            .filter(apitorrent_engine::ProxySettings::for_trackers);
        let strict = Strict {
            user_agent: concat!("apitorrent/", env!("CARGO_PKG_VERSION")),
            timeout: TIMEOUT,
            connect_timeout: CONNECT_TIMEOUT,
        };
        let http = PublicFetch::new(
            self.inner
                .session
                .net_of(space.map(crate::engine_space).as_deref()),
            strict,
            proxy.map(|p| p.proxy),
        )
        .map_err(|e| CoreError::Fetch(e.to_string()))?;
        match http
            .get(url, MAX_METAINFO)
            .await
            .map_err(CoreError::Fetch)?
        {
            Fetched::Magnet(uri) => Ok(AddSource::Magnet { uri }),
            Fetched::Body(bytes) => {
                // Every .torrent is a bencoded dictionary.
                if bytes.first() != Some(&b'd') {
                    let page = bytes.trim_ascii_start().first() == Some(&b'<');
                    return Err(CoreError::Fetch(
                        if page {
                            "the URL leads to a web page, not a .torrent file. You may need \
                             to sign in there: download the file in your browser and add it here"
                        } else {
                            "the URL doesn't lead to a .torrent file"
                        }
                        .into(),
                    ));
                }
                Ok(AddSource::TorrentFile {
                    data: base64::engine::general_purpose::STANDARD.encode(bytes),
                })
            }
        }
    }
}
