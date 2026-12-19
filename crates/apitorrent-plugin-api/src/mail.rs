//! The `smtpFromSettings` capability: which mail servers a plugin's `api.email.send` may
//! use.
//!
//! Only ones an admin typed into the plugin's settings: a manifest can't name a server.
//! `smtp.example.com` allows that server on the two ports mail programs send through, 465
//! (TLS from the start) and 587 (STARTTLS); with a port, `smtp.example.com:2525`, only that
//! port. As for `fetch`, a name must resolve to public addresses, so a server on this
//! machine or its network is given by its IP address, or as `localhost`.

use std::fmt;

use url::Host;

/// The port for TLS from the start (RFC 8314).
pub const TLS_PORT: u16 = 465;
/// The port for STARTTLS (RFC 6409).
pub const STARTTLS_PORT: u16 = 587;

/// A mail server as people type it: a host, optionally with a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailServer {
    /// IDNA applied, and lowercase.
    pub host: Host<String>,
    pub port: Option<u16>,
}

impl MailServer {
    /// `None` for what isn't a host, such as a URL.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        // An IPv6 address is in brackets, as in a URL, and has colons of its own.
        let (host, port) = match text.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => {
                let port = port.parse::<u16>().ok().filter(|p| *p != 0)?;
                (host, Some(port))
            }
            _ => (text, None),
        };
        if host.contains('*') {
            return None;
        }
        Some(Self {
            host: Host::parse(host).ok()?,
            port,
        })
    }
}

impl fmt::Display for MailServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.host)?;
        match self.port {
            Some(port) => write!(f, ":{port}"),
            None => Ok(()),
        }
    }
}

/// The servers a plugin may send through.
#[derive(Debug, Clone, Default)]
pub struct MailServers(Vec<MailServer>);

impl MailServers {
    /// From settings values. What isn't a server grants nothing.
    pub fn new(values: &[String]) -> Self {
        Self(values.iter().filter_map(|v| MailServer::parse(v)).collect())
    }

    /// Whether mail may go to this host and port.
    pub fn allows(&self, host: &Host<String>, port: u16) -> bool {
        self.0.iter().any(|s| {
            s.host == *host
                && match s.port {
                    Some(p) => p == port,
                    None => matches!(port, TLS_PORT | STARTTLS_PORT),
                }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_as_people_type_them() {
        let read = |s| MailServer::parse(s).map(|m| m.to_string());
        for (typed, meant) in [
            ("smtp.example.com", "smtp.example.com"),
            (" SMTP.Example.com:2525 ", "smtp.example.com:2525"),
            ("bücher.example", "xn--bcher-kva.example"),
            ("192.168.1.2:25", "192.168.1.2:25"),
            ("[::1]", "[::1]"),
            ("[::1]:465", "[::1]:465"),
        ] {
            assert_eq!(read(typed).as_deref(), Some(meant), "{typed}");
        }
        for bad in [
            "",
            "https://example.com",
            "smtps://example.com:465",
            "example.com/mail",
            "me@example.com",
            "example.com:0",
            "example.com:99999",
            "example.com:",
            "two words",
            "*.example.com",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_the_servers_in_the_settings() {
        let all = MailServers::new(&["a.example".into(), "b.example:2525".into(), "?".into()]);
        let allows = |host: &str, port| all.allows(&Host::parse(host).unwrap(), port);
        assert!(allows("a.example", 465) && allows("a.example", 587));
        assert!(allows("b.example", 2525));
        assert!(!allows("a.example", 25));
        assert!(!allows("b.example", 465));
        assert!(!allows("c.example", 465));
        assert!(!allows("mail.a.example", 465));
        let none = MailServers::default();
        assert!(!none.allows(&Host::parse("a.example").unwrap(), 465));
    }
}
