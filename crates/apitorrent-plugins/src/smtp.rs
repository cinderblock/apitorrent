//! `api.email.send` for plugins: one message through a mail server from the settings.
//!
//! - **Grants.** The server must be one an admin typed into a setting the manifest lists in
//!   `smtpFromSettings` (see `apitorrent_plugin_api::mail`).
//! - **Addresses** follow `fetch`'s rule: a name must resolve to public addresses.
//! - **Always TLS**, with the same strict configuration as `fetch`: from the first byte, or
//!   after STARTTLS. A server that doesn't offer STARTTLS gets nothing, so nobody on the way
//!   can strip it to read the password.
//! - Connections use the network interface the user bound to, and the proxy, as `fetch`'s do.
//!
//! `lettre` writes the message and speaks SMTP, over a connection made here.

use apitorrent_text::{Text, text};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use apitorrent_netif::Net;
use apitorrent_plugin_api::mail::{MailServer, MailServers, STARTTLS_PORT, TLS_PORT};
use apitorrent_proxy::{Proxy, Target};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, Message, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, AsyncTokioStream};
use lettre::transport::smtp::extension::ClientId;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;
use url::Host;

use apitorrent_netif::Connection;
use apitorrent_tracker::guarded::{is_local_host, is_near_proxy, keep_reachable};

use crate::fetch::{CurrentProxy, FetchConfig};

/// The longest one message may take, from the first lookup until the server has it.
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_RECIPIENTS: usize = 50;
const MAX_SUBJECT: usize = 500;
const MAX_TEXT: usize = 1024 * 1024;
/// The longest answer read before the connection is encrypted.
const MAX_PLAIN_REPLY: usize = 16 * 1024;
/// The most of a server's own words passed on in an error.
const MAX_WORDS: usize = 500;
/// What we call ourselves. The machine's name is nobody's business, and an address is what
/// the RFC asks for when there is no name.
const HELLO: ClientId = ClientId::Ipv4(Ipv4Addr::LOCALHOST);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Security {
    /// TLS from the first byte.
    #[default]
    Tls,
    /// Plain text until STARTTLS, which is required.
    StartTls,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Email {
    pub server: String,
    #[serde(default)]
    pub security: Security,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MailError {
    /// The server isn't in the plugin's settings.
    NotCapable(String),
    /// With a code a plugin can act on (see the SDK's `Email`).
    Failed { code: &'static str, message: Text },
}

fn failed(code: &'static str, message: Text) -> MailError {
    MailError::Failed { code, message }
}

/// Something wrong with the message or the settings: trying again won't help.
fn invalid(message: Text) -> MailError {
    failed("invalid_request", message)
}

/// The server couldn't be reached or talked to: trying again may help.
fn unreachable(message: Text) -> MailError {
    failed("unreachable", message)
}

#[derive(Debug)]
pub(crate) struct Mailer {
    /// For public addresses.
    net: Net,
    proxy: CurrentProxy,
    connect_timeout: Duration,
    /// The TLS configurations, made when first used: for the system's routes, and for one
    /// network interface.
    tls: [OnceLock<Arc<ClientConfig>>; 2],
}

impl Mailer {
    pub fn new(config: &FetchConfig) -> Self {
        Self {
            net: config.net.clone(),
            proxy: config.proxy.clone(),
            connect_timeout: config.connect_timeout,
            tls: [OnceLock::new(), OnceLock::new()],
        }
    }

    /// Trust the test's own CA, in place of the system's.
    #[cfg(test)]
    pub fn trusting(config: &FetchConfig, tls: &Arc<ClientConfig>) -> Self {
        Self {
            tls: [tls.clone().into(), tls.clone().into()],
            ..Self::new(config)
        }
    }

    fn tls(&self, bound: bool) -> Result<Arc<ClientConfig>, MailError> {
        let made = &self.tls[usize::from(bound)];
        if let Some(config) = made.get() {
            return Ok(config.clone());
        }
        let config = apitorrent_tracker::strict_tls(bound)
            .map_err(|e| unreachable(text!("TLS could not be set up"; e)))?;
        Ok(made.get_or_init(|| Arc::new(config)).clone())
    }

    /// Send one message. Done means the server has taken it, not that it arrived.
    pub async fn send(&self, granted: &MailServers, email: Email) -> Result<(), MailError> {
        let server = MailServer::parse(&email.server).ok_or_else(|| {
            invalid(text!(
                "the mail server must be a host name, such as smtp.example.com, or an IP \
                 address, optionally with a port"
            ))
        })?;
        let port = server.port.unwrap_or(match email.security {
            Security::Tls => TLS_PORT,
            Security::StartTls => STARTTLS_PORT,
        });
        if !granted.allows(&server.host, port) {
            return Err(MailError::NotCapable(format!(
                "sending email through {}:{port} is not allowed: it isn't in a setting the \
                 plugin's manifest lists in `smtpFromSettings`",
                server.host
            )));
        }
        let message = compose(&email)?;
        let delivery = self.deliver(&server.host, port, &email, &message);
        let mut connection = tokio::time::timeout(TIMEOUT, delivery)
            .await
            .map_err(|_| {
                unreachable(text!(
                    "it took longer than {seconds} seconds",
                    seconds = TIMEOUT.as_secs()
                ))
            })??;
        // The server has the message, so how the goodbye goes changes nothing.
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(5), connection.quit()).await;
        });
        Ok(())
    }

    async fn deliver(
        &self,
        host: &Host<String>,
        port: u16,
        email: &Email,
        message: &Message,
    ) -> Result<AsyncSmtpConnection, MailError> {
        // As for `fetch`, the interface doesn't lead to this machine or its network.
        let (net, proxy) = if is_local_host(host) {
            (Net::unbound(), None)
        } else {
            (self.net.clone(), self.proxy.get())
        };
        let state = net.state();
        let bound = state
            .link()
            .map_err(|e| unreachable(Text::of(&e)))?
            .is_some();
        let tls = self.tls(bound)?;
        let work = async {
            let tcp = self.connect(&net, proxy.as_ref(), host, port).await?;
            let stream = secure(tcp, host, tls, email.security).await?;
            let refused = |e| smtp_error("refused", &e, email);
            let mut smtp = AsyncSmtpConnection::connect_with_transport(Box::new(stream), &HELLO)
                .await
                .map_err(refused)?;
            if let Some((username, password)) = sign_in(email)? {
                let who = Credentials::new(username.to_owned(), password.to_owned());
                smtp.auth(&[Mechanism::Plain, Mechanism::Login], &who)
                    .await
                    .map_err(|e| smtp_error("sign_in_refused", &e, email))?;
            }
            smtp.send(message.envelope(), &message.formatted())
                .await
                .map_err(refused)?;
            Ok(smtp)
        };
        net.hold_from(state.generation, work)
            .await
            .map_err(|e| unreachable(Text::of(&e)))?
    }

    async fn connect(
        &self,
        net: &Net,
        proxy: Option<&Proxy>,
        host: &Host<String>,
        port: u16,
    ) -> Result<Connection, MailError> {
        let local = |name: &str| {
            invalid(text!(
                "{name} resolves only to local or private addresses; give a server on your own \
                 network by its IP address",
                name
            ))
        };
        let targets = match host {
            Host::Ipv4(ip) => vec![Target::Addr(SocketAddr::new(IpAddr::V4(*ip), port))],
            Host::Ipv6(ip) => vec![Target::Addr(SocketAddr::new(IpAddr::V6(*ip), port))],
            Host::Domain(name) if proxy.is_some_and(|p| is_near_proxy(name, &p.host)) => {
                return Err(local(name));
            }
            Host::Domain(name) if proxy.is_some_and(|p| p.remote_dns) => {
                vec![Target::Name(name.clone(), port)]
            }
            Host::Domain(name) => {
                let found = net
                    .resolve(name, port)
                    .await
                    .map_err(|e| unreachable(text!("the server's name wasn't found"; e)))?;
                let kept = keep_reachable(name, found);
                if kept.is_empty() {
                    return Err(local(name));
                }
                kept.into_iter().map(Target::Addr).collect()
            }
        };
        let mut problem = Text::default();
        for target in targets {
            let connecting = async {
                match (proxy, &target) {
                    (Some(proxy), target) => proxy.connect(net, target).await,
                    (None, Target::Addr(address)) => net.connect(*address).await,
                    (None, Target::Name(name, port)) => net.connect_host(name, *port).await,
                }
            };
            match tokio::time::timeout(self.connect_timeout, connecting).await {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(e)) => problem = Text::of(&e),
                Err(_) => problem = text!("no answer"),
            }
        }
        Err(unreachable(text!(
            "could not connect to port {port}: {problem}",
            port = port.to_string(),
            problem
        )))
    }
}

/// The username and password, or `None` for a server that asks for neither.
fn sign_in(email: &Email) -> Result<Option<(&str, &str)>, MailError> {
    let username = email.username.as_deref().unwrap_or_default();
    let password = email.password.as_deref().unwrap_or_default();
    match (username.is_empty(), password.is_empty()) {
        (false, false) => Ok(Some((username, password))),
        (true, true) => Ok(None),
        (false, true) => Err(invalid(text!("there is a username but no password"))),
        (true, false) => Err(invalid(text!("there is a password but no username"))),
    }
}

fn compose(email: &Email) -> Result<Message, MailError> {
    sign_in(email)?;
    let mailbox = |address: &str| address.trim().parse::<Mailbox>().ok();
    let from = mailbox(&email.from).ok_or_else(|| {
        invalid(text!(
            "the sender `{address}` isn't an email address",
            address = email.from
        ))
    })?;
    if email.to.is_empty() || email.to.len() > MAX_RECIPIENTS {
        return Err(invalid(text!(
            "a message goes to between 1 and {most} addresses",
            most = MAX_RECIPIENTS
        )));
    }
    if email.subject.chars().any(char::is_control) || email.subject.chars().count() > MAX_SUBJECT {
        return Err(invalid(text!(
            "a subject is one line of at most {most} characters",
            most = MAX_SUBJECT
        )));
    }
    if email.text.len() > MAX_TEXT {
        return Err(invalid(text!(
            "the text is over {most} bytes",
            most = MAX_TEXT
        )));
    }
    let id = hex::encode(rand::random::<[u8; 16]>());
    let mut message = Message::builder()
        // lettre would use the machine's name, or `localhost`.
        .message_id(Some(format!("<{id}@{}>", from.email.domain())))
        .from(from)
        .subject(email.subject.as_str())
        // So nobody's "I'm away" answers it (RFC 3834).
        .raw_header(HeaderValue::new(
            HeaderName::new_from_ascii_str("Auto-Submitted"),
            "auto-generated".to_owned(),
        ));
    for to in &email.to {
        let recipient = mailbox(to).ok_or_else(|| {
            invalid(text!(
                "the recipient `{address}` isn't an email address",
                address = to
            ))
        })?;
        message = message.to(recipient);
    }
    message
        .singlepart(SinglePart::plain(email.text.clone()))
        .map_err(|e| invalid(Text::of(&e)))
}

/// Encrypt the connection.
async fn secure(
    mut tcp: Connection,
    host: &Host<String>,
    tls: Arc<ClientConfig>,
    security: Security,
) -> Result<Secure, MailError> {
    let greeting: &[u8] = match security {
        Security::Tls => b"",
        Security::StartTls => {
            start_tls(&mut tcp).await?;
            // The server greeted us before, and doesn't again. lettre waits for it.
            b"220 encrypted\r\n"
        }
    };
    let name = match host {
        Host::Domain(d) => ServerName::try_from(d.trim_end_matches('.').to_owned())
            .map_err(|_| invalid(text!("{name} isn't a server name", name = d)))?,
        Host::Ipv4(ip) => ServerName::from(IpAddr::V4(*ip)),
        Host::Ipv6(ip) => ServerName::from(IpAddr::V6(*ip)),
    };
    let tls = tokio_rustls::TlsConnector::from(tls)
        .connect(name, tcp)
        .await
        .map_err(|e| unreachable(text!("no encrypted connection"; e)))?;
    Ok(Secure { tls, greeting })
}

/// Ask for STARTTLS. Nothing else is said in plain text.
async fn start_tls(tcp: &mut Connection) -> Result<(), MailError> {
    expect(&plain_reply(tcp).await?, "220")?;
    let hello = format!("EHLO {HELLO}\r\n");
    tcp.write_all(hello.as_bytes()).await.map_err(lost)?;
    let offers = plain_reply(tcp).await?;
    expect(&offers, "250")?;
    let is_it = |l: &str| {
        l.get(4..)
            .is_some_and(|o| o.trim().eq_ignore_ascii_case("STARTTLS"))
    };
    if !offers.lines().any(is_it) {
        return Err(failed(
            "refused",
            text!("the server doesn't offer STARTTLS, and email is never sent unencrypted"),
        ));
    }
    tcp.write_all(b"STARTTLS\r\n").await.map_err(lost)?;
    expect(&plain_reply(tcp).await?, "220")
}

#[allow(clippy::needless_pass_by_value)] // for `map_err`
fn lost(e: std::io::Error) -> MailError {
    unreachable(text!("the connection was lost"; e))
}

fn expect(reply: &str, code: &str) -> Result<(), MailError> {
    if reply.starts_with(code) {
        return Ok(());
    }
    let kind = if reply.starts_with('5') {
        "refused"
    } else {
        "try_later"
    };
    Err(failed(kind, text!("the server answered"; words(reply))))
}

/// One reply, read a byte at a time: whatever somebody on the way put after it, before the
/// encryption starts, is then taken for TLS and breaks the handshake, rather than being
/// read as if the server had said it.
async fn plain_reply(tcp: &mut Connection) -> Result<String, MailError> {
    let mut reply = Vec::new();
    let mut line = 0;
    loop {
        let byte = tcp.read_u8().await.map_err(lost)?;
        reply.push(byte);
        if byte == b'\n' {
            // `250-` goes on; `250 `, or just `250`, is the last line.
            if reply.get(line + 3) != Some(&b'-') {
                return Ok(String::from_utf8_lossy(&reply).into_owned());
            }
            line = reply.len();
        }
        if reply.len() >= MAX_PLAIN_REPLY {
            return Err(unreachable(text!("this isn't a mail server")));
        }
    }
}

/// A server's words on one line, cut to a sensible length.
fn words(text: &str) -> String {
    let line = text
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match line.char_indices().nth(MAX_WORDS) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// What went wrong, with the server's explanation and without the password, which a server
/// may repeat (`500 unknown command: AUTH PLAIN …`). `refused` is the code for a permanent
/// no.
fn smtp_error(
    refused: &'static str,
    e: &lettre::transport::smtp::Error,
    email: &Email,
) -> MailError {
    use std::error::Error as _;
    let cause = e.source().map(ToString::to_string).unwrap_or_default();
    let mut said = match e.status() {
        Some(code) => format!("{code} {cause}"),
        None if cause.is_empty() => e.to_string(),
        None => cause,
    };
    if let Ok(Some((username, password))) = sign_in(email) {
        for secret in [
            BASE64.encode(format!("\0{username}\0{password}")),
            BASE64.encode(password),
            password.to_owned(),
        ] {
            said = said.replace(&secret, "…");
        }
    }
    let code = if e.is_transient() {
        "try_later"
    } else if e.is_permanent() || e.is_client() {
        refused
    } else {
        "unreachable"
    };
    let said = words(&said);
    let message = match e.status() {
        Some(_) => text!("the server answered"; said),
        None => Text::raw(said),
    };
    failed(code, message)
}

/// An encrypted connection, as lettre takes it.
#[derive(Debug)]
struct Secure {
    tls: TlsStream<Connection>,
    /// Read before anything the server sends.
    greeting: &'static [u8],
}

impl AsyncTokioStream for Secure {
    fn peer_addr(&self) -> std::io::Result<SocketAddr> {
        self.tls.get_ref().0.peer_addr()
    }
}

impl AsyncRead for Secure {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.greeting.is_empty() {
            return Pin::new(&mut self.tls).poll_read(cx, buf);
        }
        let (now, later) = self
            .greeting
            .split_at(self.greeting.len().min(buf.remaining()));
        buf.put_slice(now);
        self.greeting = later;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Secure {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.tls).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.tls).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.tls).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests;
