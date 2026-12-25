//! Outgoing connections through a proxy: SOCKS4 (and SOCKS4a), SOCKS5 and HTTP `CONNECT`.
//!
//! A [`Proxy`] describes the server and how to use it. [`Proxy::connect`] opens a TCP
//! connection to a target through it and returns the plain stream once the proxy has
//! connected it, so whatever runs over it (BitTorrent, MSE, TLS) never knows a proxy is
//! there. [`Proxy::udp_associate`] opens a SOCKS5 UDP association, the only kind of proxy
//! that carries datagrams.
//!
//! The SOCKS handshakes are `tokio-socks`'s. HTTP `CONNECT` and the SOCKS5 UDP association
//! (which `tokio-socks` doesn't offer) are implemented here, each a few dozen lines of
//! RFC 7231 §4.3.6 and RFC 1928 §7.
//!
//! Names are resolved by the proxy when [`Proxy::remote_dns`] is set (SOCKS4a, SOCKS5 with
//! a domain address, or the name in the `CONNECT` line), and locally otherwise, so a
//! name never leaks to the local resolver when the user asked for it not to.
//!
//! The proxy is reached, and local lookups made, through a [`Net`], so a network interface
//! the user bound to holds for them too. A proxy may have a way of its own ([`Proxy::way`]):
//! then only the connection to it goes that way, and still only while the network of what goes
//! through it is up.
//!
//! With the `testing` feature, [`testing`] has small proxy servers for tests.

use apitorrent_text::{Text, text};
use std::fmt;
use std::io;
use std::net::SocketAddr;

use apitorrent_netif::{Connection, Net};
use tokio_socks::tcp::{Socks4Stream, Socks5Stream};

mod health;
mod http;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod udp;

pub use health::{Health, Reached};
pub use udp::UdpAssociation;

/// The proxy protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    /// SOCKS4, or SOCKS4a when names are resolved by the proxy. IPv4 targets only, unless
    /// the target is a name the proxy resolves. The username, if any, is sent as the
    /// SOCKS4 user id; SOCKS4 has no passwords.
    Socks4,
    /// SOCKS5, with or without a username and password (RFC 1928, RFC 1929).
    Socks5,
    /// An HTTP proxy that supports `CONNECT`, with or without Basic authentication.
    Http,
}

impl ProxyKind {
    /// Whether the proxy can carry UDP: only SOCKS5 can.
    pub fn carries_udp(self) -> bool {
        matches!(self, ProxyKind::Socks5)
    }
}

/// A username and password for the proxy. `Debug` never shows the password.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// A proxy server and how to use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    pub kind: ProxyKind,
    /// The proxy's host name or IP address. It can't resolve its own name, so that is looked
    /// up on the way to it.
    pub host: String,
    pub port: u16,
    pub credentials: Option<Credentials>,
    /// Let the proxy resolve target names. Off resolves them locally and hands the proxy
    /// an address.
    pub remote_dns: bool,
    /// The way to the proxy itself. `None`: the network of what goes through it.
    pub way: Option<Net>,
    /// Whether it was reached lately. Clones share it.
    pub health: Health,
}

/// Where to connect through the proxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Addr(SocketAddr),
    /// A host name and port. A name that is an IP literal is treated as that address.
    Name(String, u16),
}

impl Target {
    /// `host:port`, with brackets around an IPv6 address.
    pub fn authority(&self) -> String {
        match self {
            Target::Addr(a) => a.to_string(),
            Target::Name(host, port) => format!("{host}:{port}"),
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.authority())
    }
}

impl From<SocketAddr> for Target {
    fn from(a: SocketAddr) -> Self {
        Target::Addr(a)
    }
}

impl Proxy {
    /// A proxy that wants no password, resolves names, and is reached over the network of what
    /// goes through it.
    pub fn new(kind: ProxyKind, host: impl Into<String>, port: u16) -> Self {
        Self {
            kind,
            host: host.into(),
            port,
            credentials: None,
            remote_dns: true,
            way: None,
            health: Health::default(),
        }
    }

    /// Open a TCP connection to `target` through the proxy. The returned stream is
    /// connected to the target: the proxy's handshake is over and nothing of it is left
    /// to read. `net` is the network of what goes through the proxy.
    pub async fn connect(&self, net: &Net, target: &Target) -> io::Result<Connection> {
        let target = self.prepare(net, target).await?;
        let stream = self.reach(net).await?;
        let connected = self.shake_hands(stream, target).await;
        self.note_refusal(&connected);
        connected
    }

    /// Connect to the proxy itself, for traffic of `net`. While `net` is down, that traffic
    /// waits, whatever way the proxy is reached.
    pub async fn reach(&self, net: &Net) -> io::Result<Connection> {
        net.state().link()?;
        let attempt = self.health.attempt();
        let reached = self.way_from(net).connect_host(&self.host, self.port).await;
        attempt.done(reached.as_ref().err());
        reached
    }

    /// The network the proxy is reached over, for traffic of `net`.
    fn way_from<'a>(&'a self, net: &'a Net) -> &'a Net {
        self.way.as_ref().unwrap_or(net)
    }

    /// A proxy that doesn't take our username and password is of no more use than one that
    /// isn't there. Other failures are about the target.
    fn note_refusal<T>(&self, outcome: &io::Result<T>) {
        if let Err(e) = outcome
            && e.kind() == io::ErrorKind::PermissionDenied
        {
            self.health.failed(Text::from(e));
        }
    }

    async fn shake_hands(&self, stream: Connection, target: Target) -> io::Result<Connection> {
        match self.kind {
            ProxyKind::Socks4 => {
                let to = socks_target(&target);
                let stream = match &self.credentials {
                    Some(c) => {
                        Socks4Stream::connect_with_userid_and_socket(stream, to, &c.username).await
                    }
                    None => Socks4Stream::connect_with_socket(stream, to).await,
                }
                .map_err(socks_error)?;
                Ok(stream.into_inner())
            }
            ProxyKind::Socks5 => {
                let to = socks_target(&target);
                let stream = match &self.credentials {
                    Some(c) => {
                        Socks5Stream::connect_with_password_and_socket(
                            stream,
                            to,
                            &c.username,
                            &c.password,
                        )
                        .await
                    }
                    None => Socks5Stream::connect_with_socket(stream, to).await,
                }
                .map_err(socks_error)?;
                Ok(stream.into_inner())
            }
            ProxyKind::Http => http::connect(stream, self, &target).await,
        }
    }

    /// The target as the proxy should get it: a name the proxy may resolve stays a name,
    /// any other name is resolved here.
    async fn prepare(&self, net: &Net, target: &Target) -> io::Result<Target> {
        match target {
            Target::Addr(_) => Ok(target.clone()),
            Target::Name(host, _) if apitorrent_netif::is_i2p_host(host) => {
                Err(io::Error::other(apitorrent_netif::only_over_i2p()))
            }
            Target::Name(host, port) => {
                if let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
                    return Ok(Target::Addr(SocketAddr::new(ip, *port)));
                }
                if self.remote_dns {
                    check_name(host)?;
                    return Ok(target.clone());
                }
                let addr = net
                    .resolve(host, *port)
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::NotFound,
                            text!("{host} has no address", host),
                        )
                    })?;
                Ok(Target::Addr(addr))
            }
        }
    }
}

fn socks_target(target: &Target) -> tokio_socks::TargetAddr<'_> {
    match target {
        Target::Addr(a) => tokio_socks::TargetAddr::Ip(*a),
        Target::Name(host, port) => tokio_socks::TargetAddr::Domain(host.as_str().into(), *port),
    }
}

/// A host name the proxy may be given: something a resolver could look up, and nothing
/// that could break out of a protocol line.
fn check_name(host: &str) -> io::Result<()> {
    let ok = !host.is_empty()
        && host.len() <= 255
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            text!("\"{host}\" is not a host name", host),
        ))
    }
}

/// A SOCKS failure as an I/O error, keeping the kind of an I/O failure underneath.
fn socks_error(e: tokio_socks::Error) -> io::Error {
    match e {
        tokio_socks::Error::Io(e) => e,
        e @ (tokio_socks::Error::PasswordAuthFailure(_)
        | tokio_socks::Error::NoAcceptableAuthMethods
        | tokio_socks::Error::AuthorizationRequired) => {
            io::Error::new(io::ErrorKind::PermissionDenied, text!("proxy"; e))
        }
        e @ tokio_socks::Error::ConnectionRefused => {
            io::Error::new(io::ErrorKind::ConnectionRefused, text!("proxy"; e))
        }
        e => io::Error::other(text!("proxy"; e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(kind: ProxyKind, remote_dns: bool) -> Proxy {
        Proxy {
            remote_dns,
            ..Proxy::new(kind, "proxy.example", 1080)
        }
    }

    #[tokio::test]
    async fn its_own_way_is_no_way_around_the_network_of_the_traffic() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = Proxy {
            way: Some(Net::unbound()),
            ..Proxy::new(ProxyKind::Socks5, "127.0.0.1", port)
        };
        let net = Net::unbound();
        proxy.reach(&net).await.unwrap();
        assert_eq!(proxy.health.get(), Reached::Yes);
        net.set_in_use(false);
        let err = proxy.reach(&net).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NetworkDown);
        assert_eq!(proxy.health.get(), Reached::Yes, "it wasn't tried");
    }

    #[test]
    fn debug_hides_the_password() {
        let c = Credentials {
            username: "me".into(),
            password: "hunter2".into(),
        };
        let shown = format!("{c:?}");
        assert!(shown.contains("me") && !shown.contains("hunter2"));
    }

    #[tokio::test]
    async fn prepare_keeps_names_only_for_remote_dns() {
        let net = Net::unbound();
        let name = Target::Name("tracker.example".into(), 80);
        assert_eq!(
            proxy(ProxyKind::Socks5, true)
                .prepare(&net, &name)
                .await
                .unwrap(),
            name
        );
        // An IP literal is an address either way, without a lookup.
        let literal = Target::Name("[::1]".into(), 80);
        assert_eq!(
            proxy(ProxyKind::Socks5, true)
                .prepare(&net, &literal)
                .await
                .unwrap(),
            Target::Addr("[::1]:80".parse().unwrap())
        );
        let local = Target::Name("localhost".into(), 80);
        assert!(matches!(
            proxy(ProxyKind::Socks5, false).prepare(&net, &local).await.unwrap(),
            Target::Addr(a) if a.ip().is_loopback()
        ));
    }

    #[tokio::test]
    async fn refuses_names_that_could_break_a_request_line() {
        let bad = Target::Name("evil\r\nX-Injected: 1".into(), 80);
        let err = proxy(ProxyKind::Http, true)
            .prepare(&Net::unbound(), &bad)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
}
