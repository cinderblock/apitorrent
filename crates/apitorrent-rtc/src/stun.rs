//! The little of STUN (RFC 8489) needed to tell whose a datagram is, and to ask a server for
//! our address. ICE's own checks are str0m's.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const HEADER: usize = 20;
const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

const USERNAME: u16 = 0x0006;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// Names a request and its answer.
pub(crate) type Transaction = [u8; 12];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Request,
    Answer,
}

/// A datagram that has the shape of a STUN Binding message.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Message<'a> {
    pub class: Class,
    pub transaction: Transaction,
    attributes: &'a [u8],
}

impl<'a> Message<'a> {
    /// `None` when it isn't a Binding request or an answer to one.
    pub fn parse(datagram: &'a [u8]) -> Option<Self> {
        if datagram.len() < HEADER || datagram[4..8] != COOKIE {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([datagram[2], datagram[3]]));
        if length != datagram.len() - HEADER || !length.is_multiple_of(4) {
            return None;
        }
        let class = match u16::from_be_bytes([datagram[0], datagram[1]]) {
            0x0001 => Class::Request,
            0x0101 | 0x0111 => Class::Answer,
            _ => return None,
        };
        Some(Self {
            class,
            transaction: datagram[8..HEADER].try_into().ok()?,
            attributes: &datagram[HEADER..],
        })
    }

    fn attribute(&self, wanted: u16) -> Option<&'a [u8]> {
        let mut rest = self.attributes;
        while rest.len() >= 4 {
            let kind = u16::from_be_bytes([rest[0], rest[1]]);
            let length = usize::from(u16::from_be_bytes([rest[2], rest[3]]));
            let value = rest.get(4..4 + length)?;
            if kind == wanted {
                return Some(value);
            }
            rest = rest.get(4 + length.next_multiple_of(4)..)?;
        }
        None
    }

    /// Whom an ICE check is for: the receiver's name, which comes first.
    pub fn receiver(&self) -> Option<&'a str> {
        let name = std::str::from_utf8(self.attribute(USERNAME)?).ok()?;
        name.split_once(':').map(|(receiver, _)| receiver)
    }

    /// The address the other side saw the request come from.
    pub fn mapped_address(&self) -> Option<SocketAddr> {
        let value = self.attribute(XOR_MAPPED_ADDRESS)?;
        let port = u16::from_be_bytes([*value.get(2)?, *value.get(3)?])
            ^ u16::from_be_bytes([COOKIE[0], COOKIE[1]]);
        let ip = match (value.get(1)?, value.len()) {
            (1, 8) => {
                let mut ip: [u8; 4] = value[4..8].try_into().ok()?;
                ip.iter_mut().zip(COOKIE).for_each(|(b, k)| *b ^= k);
                IpAddr::V4(Ipv4Addr::from(ip))
            }
            (2, 20) => {
                let mut ip: [u8; 16] = value[4..20].try_into().ok()?;
                let key = COOKIE.iter().chain(&self.transaction);
                ip.iter_mut().zip(key).for_each(|(b, k)| *b ^= k);
                IpAddr::V6(Ipv6Addr::from(ip))
            }
            _ => return None,
        };
        Some(SocketAddr::new(ip, port))
    }
}

/// A Binding request with nothing in it, as a STUN server expects.
pub(crate) fn request(transaction: Transaction) -> [u8; HEADER] {
    let mut out = [0; HEADER];
    out[1] = 1;
    out[4..8].copy_from_slice(&COOKIE);
    out[8..].copy_from_slice(&transaction);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn message(kind: u16, attributes: &[(u16, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (kind, value) in attributes {
            body.extend(kind.to_be_bytes());
            body.extend(u16::try_from(value.len()).unwrap().to_be_bytes());
            body.extend(*value);
            body.resize(body.len().next_multiple_of(4), 0);
        }
        let mut out = kind.to_be_bytes().to_vec();
        out.extend(u16::try_from(body.len()).unwrap().to_be_bytes());
        out.extend(COOKIE);
        out.extend([7; 12]);
        out.extend(body);
        out
    }

    #[test]
    fn reads_whom_a_check_is_for() {
        let m = message(1, &[(0x8022, b"abc"), (USERNAME, b"ours:theirs")]);
        let m = Message::parse(&m).unwrap();
        assert_eq!(m.class, Class::Request);
        assert_eq!(m.transaction, [7; 12]);
        assert_eq!(m.receiver(), Some("ours"));
    }

    #[test]
    fn reads_the_address_of_rfc_5769() {
        // The addresses in the IPv4 and IPv6 sample answers of RFC 5769, 2.2 and 2.3.
        let transaction = *b"\xb7\xe7\xa7\x01\xbc\x34\xd6\x86\xfa\x87\xdf\xae";
        let v4: &[u8] = &[0, 1, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43];
        let mut m = message(0x0101, &[(XOR_MAPPED_ADDRESS, v4)]);
        m[8..20].copy_from_slice(&transaction);
        let got = Message::parse(&m).unwrap().mapped_address();
        assert_eq!(got, Some("192.0.2.1:32853".parse().unwrap()));

        let v6: &[u8] = &[
            0, 2, 0xa1, 0x47, 0x01, 0x13, 0xa9, 0xfa, 0xa5, 0xd3, 0xf1, 0x79, 0xbc, 0x25, 0xf4,
            0xb5, 0xbe, 0xd2, 0xb9, 0xd9,
        ];
        let mut m = message(0x0101, &[(XOR_MAPPED_ADDRESS, v6)]);
        m[8..20].copy_from_slice(&transaction);
        let got = Message::parse(&m).unwrap().mapped_address();
        let want = "[2001:db8:1234:5678:11:2233:4455:6677]:32853";
        assert_eq!(got, Some(want.parse().unwrap()));
    }

    #[test]
    fn a_request_is_one() {
        let bytes = request([3; 12]);
        let m = Message::parse(&bytes).unwrap();
        assert_eq!((m.class, m.transaction), (Class::Request, [3; 12]));
        assert_eq!(m.receiver(), None);
    }

    #[test]
    fn other_datagrams_are_not() {
        let good = message(1, &[(USERNAME, b"a:b")]);
        assert!(Message::parse(&good[..good.len() - 1]).is_none());
        let mut cookie = good.clone();
        cookie[5] ^= 1;
        assert!(Message::parse(&cookie).is_none());
        assert!(Message::parse(&message(0x0011, &[])).is_none());
        assert!(Message::parse(&[]).is_none());
    }

    proptest::proptest! {
        #[test]
        fn never_panics(mut bytes in proptest::collection::vec(proptest::num::u8::ANY, 20..200)) {
            let length = u16::try_from((bytes.len() - 20) / 4 * 4).unwrap();
            bytes.truncate(20 + usize::from(length));
            bytes[..2].copy_from_slice(&[1, 1]);
            bytes[2..4].copy_from_slice(&length.to_be_bytes());
            bytes[4..8].copy_from_slice(&COOKIE);
            let m = Message::parse(&bytes).unwrap();
            let _ = (m.receiver(), m.mapped_address());
        }
    }
}
