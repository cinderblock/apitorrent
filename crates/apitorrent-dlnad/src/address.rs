//! One address of the upstream, as people write it: only the address, or with more about it.

use std::str::FromStr;

use apitorrent_types::media::{MediaAddress, MediaTransport};
use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, MapAccess, Visitor};

#[derive(Debug, Clone)]
pub struct Address(pub MediaAddress);

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Whole {
    url: String,
    #[serde(default)]
    priority: Option<u16>,
    #[serde(default)]
    transport: Option<MediaTransport>,
    #[serde(default)]
    proxy: Option<String>,
}

impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Written;
        impl<'de> Visitor<'de> for Written {
            type Value = Address;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an address, or `url` with `priority`, `transport`, or `proxy`")
            }

            fn visit_str<E>(self, url: &str) -> Result<Address, E> {
                Ok(Address(apitorrent_media::servers::address(url.to_owned())))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Address, A::Error> {
                let w = Whole::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Address(MediaAddress {
                    url: w.url,
                    priority: w.priority,
                    transport: w.transport,
                    proxy: w.proxy,
                }))
            }
        }
        d.deserialize_any(Written)
    }
}

/// `https://torrents.example.com priority=1 transport=udp`, or `proxy=system`
impl FromStr for Address {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let mut words = s.split_whitespace();
        let url = words.next().ok_or("an address is missing")?;
        let mut a = apitorrent_media::servers::address(url.to_owned());
        for word in words {
            let wrong = || {
                format!(
                    "`{word}` isn't `priority=` with a number, `transport=tcp`, `transport=udp`, or `proxy=` with a proxy"
                )
            };
            match word.split_once('=') {
                Some(("priority", n)) => a.priority = Some(n.parse().map_err(|_| wrong())?),
                Some(("transport", "tcp")) => a.transport = Some(MediaTransport::Tcp),
                Some(("transport", "udp")) => a.transport = Some(MediaTransport::Udp),
                Some(("proxy", p)) => a.proxy = Some(p.to_owned()),
                _ => return Err(wrong()),
            }
        }
        Ok(Self(a))
    }
}
