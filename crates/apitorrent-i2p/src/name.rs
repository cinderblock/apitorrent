//! What things are called on I2P.
//!
//! An address there is a *destination*: public keys and a certificate, 387 bytes or a few more.
//! It is usually named by its SHA-256, which is what trackers and peer exchange hand out, and
//! which people see as a `.b32.i2p` name. See <https://i2p.net/en/docs/specs/common-structures/>.

use apitorrent_text::{Text, text};
use std::fmt;
use std::str::FromStr;

use base64::Engine as _;
use base64::alphabet::Alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use data_encoding::BASE32_NOPAD_NOCASE;
use sha2::{Digest, Sha256};

/// Whether a URL's host is on I2P.
pub fn is_i2p_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    crate::is_i2p_host(host.split(':').next().unwrap_or(host))
}

/// The end of every I2P name.
const SUFFIX: &str = ".i2p";
/// The end of a name made from a hash.
const B32_SUFFIX: &str = ".b32.i2p";

/// A public key of 256 bytes, a signing key of 128, and a certificate's type and length.
const DESTINATION_MIN: usize = 256 + 128 + 3;
/// Far above any destination in use (the I2P project says to expect 475 bytes at most).
const DESTINATION_MAX: usize = 4096;

const BASE64: GeneralPurpose = {
    let Ok(alphabet) =
        Alphabet::new("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-~")
    else {
        panic!("64 different characters")
    };
    GeneralPurpose::new(
        &alphabet,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    )
};

/// Read base 64 in I2P's alphabet.
pub(crate) fn decode(text: &str) -> Result<Vec<u8>, BadName> {
    BASE64.decode(text).map_err(|_| BadName)
}

#[cfg(any(test, feature = "testing"))]
pub(crate) fn encode(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub struct BadName;

impl BadName {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        text!("not an I2P address")
    }
}

apitorrent_text::told!(BadName);

/// The SHA-256 of a destination.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DestHash(pub [u8; 32]);

impl fmt::Display for DestHash {
    /// As a `.b32.i2p` name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&BASE32_NOPAD_NOCASE.encode(&self.0).to_ascii_lowercase())?;
        f.write_str(B32_SUFFIX)
    }
}

impl fmt::Debug for DestHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for DestHash {
    type Err = BadName;

    /// From a `.b32.i2p` name of a hash. The longer names, of encrypted destinations, aren't one.
    fn from_str(s: &str) -> Result<Self, BadName> {
        let at = s.len().checked_sub(B32_SUFFIX.len()).ok_or(BadName)?;
        let (name, end) = s.split_at_checked(at).ok_or(BadName)?;
        if !end.eq_ignore_ascii_case(B32_SUFFIX) {
            return Err(BadName);
        }
        let bytes = BASE32_NOPAD_NOCASE
            .decode(name.as_bytes())
            .map_err(|_| BadName)?;
        bytes.try_into().map(Self).map_err(|_| BadName)
    }
}

/// A destination: a whole I2P address.
#[derive(Clone, PartialEq, Eq)]
pub struct Destination(Vec<u8>);

impl Destination {
    /// From the start of `bytes`, which may hold more: private keys follow the destination
    /// they are for.
    pub fn from_prefix(bytes: &[u8]) -> Result<Self, BadName> {
        let length = bytes
            .get(DESTINATION_MIN - 2..DESTINATION_MIN)
            .ok_or(BadName)?;
        let certificate = usize::from(u16::from_be_bytes([length[0], length[1]]));
        let len = DESTINATION_MIN + certificate;
        if len > DESTINATION_MAX {
            return Err(BadName);
        }
        bytes.get(..len).map(|b| Self(b.to_vec())).ok_or(BadName)
    }

    /// Its length in bytes.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub fn hash(&self) -> DestHash {
        DestHash(Sha256::digest(&self.0).into())
    }

    pub fn to_base64(&self) -> String {
        BASE64.encode(&self.0)
    }
}

impl fmt::Debug for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Destination").field(&self.hash()).finish()
    }
}

impl FromStr for Destination {
    type Err = BadName;

    /// From base 64 in I2P's alphabet, with or without `.i2p` after it.
    fn from_str(s: &str) -> Result<Self, BadName> {
        let text = s.strip_suffix(SUFFIX).unwrap_or(s);
        let bytes = decode(text)?;
        let out = Self::from_prefix(&bytes)?;
        if out.0.len() == bytes.len() {
            Ok(out)
        } else {
            Err(BadName)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn destination(certificate: &[u8]) -> Vec<u8> {
        let mut out = vec![7; 384];
        out.push(5);
        out.extend(u16::try_from(certificate.len()).unwrap().to_be_bytes());
        out.extend(certificate);
        out
    }

    #[test]
    fn urls_on_i2p() {
        for yes in [
            "http://tracker2.postman.i2p/announce.php",
            "http://A.B32.I2P:80/a?b=c",
            "udp://opentracker.i2p:6969",
            "http://me:secret@x.i2p/a",
        ] {
            assert!(super::is_i2p_url(yes), "{yes}");
        }
        for no in [
            "https://example.com/x.i2p",
            "http://example.com?a.i2p",
            "http://x.i2p@example.com/announce",
            "x.i2p",
            "",
        ] {
            assert!(!super::is_i2p_url(no), "{no}");
        }
    }

    #[test]
    fn hashes_are_b32_names() {
        let hash = DestHash([0xa5; 32]);
        let text = hash.to_string();
        assert_eq!(text.len(), 52 + B32_SUFFIX.len());
        assert_eq!(text, text.to_lowercase());
        assert_eq!(text.parse(), Ok(hash));
        assert_eq!(text.to_uppercase().parse(), Ok(hash));
        for bad in ["", ".b32.i2p", "stats.i2p", "aaaa.b32.i2p", "ü.b32.i2p"] {
            assert_eq!(bad.parse::<DestHash>(), Err(BadName), "{bad}");
        }
    }

    #[test]
    fn destinations_of_every_length() {
        for certificate in [&[][..], &[0, 7, 0, 4]] {
            let bytes = destination(certificate);
            let d = Destination::from_prefix(&bytes).unwrap();
            let text = d.to_base64();
            assert_eq!(text.parse::<Destination>().unwrap(), d);
            assert_eq!(format!("{text}.i2p").parse::<Destination>().unwrap(), d);
            // Some routers leave the padding out.
            let bare = text.trim_end_matches('=');
            assert_eq!(bare.parse::<Destination>().unwrap(), d);
            // Private keys follow it.
            let mut keys = bytes.clone();
            keys.extend([9; 300]);
            assert_eq!(Destination::from_prefix(&keys).unwrap(), d);
            assert!(BASE64.encode(&keys).parse::<Destination>().is_err());
        }
        assert!(Destination::from_prefix(&[0; 386]).is_err());
    }

    proptest! {
        #[test]
        fn nothing_panics(s in "\\PC*", b in proptest::collection::vec(any::<u8>(), 0..600)) {
            let _ = apitorrent_netif::is_i2p_host(&s);
            let _ = s.parse::<DestHash>();
            let _ = s.parse::<Destination>();
            let _ = Destination::from_prefix(&b);
        }
    }
}
