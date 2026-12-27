//! Email against a mail server on 127.0.0.1 that the test plays.

use std::sync::Mutex;

use apitorrent_netif::{Binding, Net};
use apitorrent_plugin_api::{PluginApiScope, PluginCapabilities};
use apitorrent_proxy::testing::TestProxy;
use serde_json::json;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_rustls::rustls::{RootCertStore, ServerConfig, crypto::aws_lc_rs};

use super::*;
use crate::common::{FakeApp, bundle, manifest, probe, probe_route, run};

const USER: &str = "me@example.com";
const PASSWORD: &str = "correct horse";

type Change = fn(&mut Email);

/// What the server does.
#[derive(Debug, Clone, Copy)]
struct Plan {
    security: Security,
    offers_starttls: bool,
    /// Sent along with the answer to STARTTLS, as somebody on the way might.
    injected: &'static str,
    /// The answers to a right and a wrong password, and to a recipient.
    signed_in: &'static str,
    wrong: &'static str,
    recipient: &'static str,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            security: Security::Tls,
            offers_starttls: true,
            injected: "",
            signed_in: "235 welcome",
            wrong: "535 5.7.8 wrong password",
            recipient: "250 ok",
        }
    }
}

#[derive(Debug, Default)]
struct Seen {
    /// Commands before and after the connection was encrypted.
    plain: Vec<String>,
    encrypted: Vec<String>,
    /// Messages, as sent: dots still doubled.
    messages: Vec<String>,
}

struct Server {
    port: u16,
    seen: Arc<Mutex<Seen>>,
    /// Trusts this server's CA and nothing else.
    trust: Arc<ClientConfig>,
}

impl Server {
    async fn start(plan: Plan) -> Self {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::new(ca_params, ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();

        let mut roots = RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let trust = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone()],
                PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
            )
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let for_server = seen.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                // An `Err` is the client hanging up, which the tests see from their side.
                tokio::spawn(converse(tcp, acceptor.clone(), plan, for_server.clone()));
            }
        });
        Self {
            port,
            seen,
            trust: Arc::new(trust),
        }
    }

    fn mailer(&self) -> Mailer {
        Mailer::trusting(&FetchConfig::default(), &self.trust)
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn email(&self, security: Security) -> Email {
        Email {
            server: self.address(),
            security,
            username: Some(USER.into()),
            password: Some(PASSWORD.into()),
            from: "apitorrent <me@example.com>".into(),
            to: vec!["you@example.org".into()],
            subject: "Torrent finished: test".into(),
            text: "It is done.".into(),
        }
    }

    async fn send(&self, email: Email) -> Result<(), MailError> {
        let granted = MailServers::new(&[self.address()]);
        self.mailer().send(&granted, email).await
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap()
    }
}

async fn converse(
    mut tcp: TcpStream,
    acceptor: TlsAcceptor,
    plan: Plan,
    seen: Arc<Mutex<Seen>>,
) -> std::io::Result<()> {
    if plan.security == Security::StartTls {
        let mut lines = BufReader::new(&mut tcp);
        lines.write_all(b"220 mail.test ready\r\n").await?;
        loop {
            let mut line = String::new();
            if lines.read_line(&mut line).await? == 0 {
                return Ok(());
            }
            let line = line.trim_end().to_owned();
            seen.lock().unwrap().plain.push(line.clone());
            if line == "STARTTLS" {
                let answer = format!("220 go ahead\r\n{}", plan.injected);
                lines.write_all(answer.as_bytes()).await?;
                break;
            }
            let offer = if plan.offers_starttls {
                "250-mail.test\r\n250-SIZE 1000000\r\n250 STARTTLS\r\n"
            } else {
                "250-mail.test\r\n250 AUTH PLAIN\r\n"
            };
            lines.write_all(offer.as_bytes()).await?;
        }
    }
    let mut tls = BufReader::new(acceptor.accept(tcp).await?);
    if plan.security == Security::Tls {
        tls.write_all(b"220 mail.test ready\r\n").await?;
    }
    let right = BASE64.encode(format!("\0{USER}\0{PASSWORD}"));
    loop {
        tls.flush().await?;
        let mut line = String::new();
        if tls.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let line = line.trim_end().to_owned();
        seen.lock().unwrap().encrypted.push(line.clone());
        let answer = match line.split([' ', ':']).next().unwrap_or_default() {
            "EHLO" => "250-mail.test\r\n250 AUTH PLAIN LOGIN".to_owned(),
            "AUTH" if line == format!("AUTH PLAIN {right}") => plan.signed_in.to_owned(),
            // Some servers repeat what they didn't like.
            "AUTH" => format!("{} ({line})", plan.wrong),
            "MAIL" => "250 ok".to_owned(),
            "RCPT" => plan.recipient.to_owned(),
            "DATA" => {
                tls.write_all(b"354 go on\r\n").await?;
                tls.flush().await?;
                let mut message = String::new();
                while !message.ends_with("\r\n.\r\n") {
                    if tls.read_line(&mut message).await? == 0 {
                        return Ok(());
                    }
                }
                seen.lock().unwrap().messages.push(message);
                "250 queued".to_owned()
            }
            "QUIT" => "221 bye".to_owned(),
            _ => "500 what?".to_owned(),
        };
        tls.write_all(format!("{answer}\r\n").as_bytes()).await?;
    }
}

fn code(r: Result<(), MailError>) -> (&'static str, String) {
    match r {
        Err(MailError::Failed { code, message }) => (code, message.to_string()),
        other => panic!("not a failure with a code: {other:?}"),
    }
}

#[tokio::test]
async fn sends_either_way_and_never_in_plain_text() {
    for security in [Security::Tls, Security::StartTls] {
        let server = Server::start(Plan {
            security,
            ..Plan::default()
        })
        .await;
        server.send(server.email(security)).await.unwrap();
        let seen = server.seen();
        match security {
            Security::Tls => assert!(seen.plain.is_empty()),
            Security::StartTls => assert_eq!(seen.plain, ["EHLO [127.0.0.1]", "STARTTLS"]),
        }
        assert_eq!(seen.encrypted[0], "EHLO [127.0.0.1]");
        assert!(seen.encrypted[1].starts_with("AUTH PLAIN "));
        assert_eq!(
            seen.encrypted[2..4],
            ["MAIL FROM:<me@example.com>", "RCPT TO:<you@example.org>"]
        );
        let [message] = &seen.messages[..] else {
            panic!("{:?}", seen.messages);
        };
        for line in [
            "From: apitorrent <me@example.com>\r\n",
            "To: you@example.org\r\n",
            "Subject: Torrent finished: test\r\n",
            "Auto-Submitted: auto-generated\r\n",
            "\r\n\r\nIt is done.",
            "@example.com>\r\n",
            "Date: ",
        ] {
            assert!(message.contains(line), "{line:?} in {message}");
        }
    }
}

#[tokio::test]
async fn without_starttls_nothing_is_sent() {
    let server = Server::start(Plan {
        security: Security::StartTls,
        offers_starttls: false,
        ..Plan::default()
    })
    .await;
    let (code, message) = code(server.send(server.email(Security::StartTls)).await);
    assert_eq!(code, "refused");
    assert!(message.contains("STARTTLS"), "{message}");
    assert_eq!(server.seen().plain, ["EHLO [127.0.0.1]"]);
}

#[tokio::test]
async fn what_is_slipped_in_before_the_encryption_is_not_believed() {
    let server = Server::start(Plan {
        security: Security::StartTls,
        injected: "250 AUTH PLAIN\r\n",
        ..Plan::default()
    })
    .await;
    let (code, message) = code(server.send(server.email(Security::StartTls)).await);
    assert_eq!(code, "unreachable", "{message}");
    assert!(server.seen().encrypted.is_empty());
}

#[tokio::test]
async fn a_wrong_password_is_told_apart_and_never_repeated() {
    let server = Server::start(Plan::default()).await;
    let mut email = server.email(Security::Tls);
    email.password = Some("hunter2!".into());
    let (code, message) = code(server.send(email).await);
    assert_eq!(code, "sign_in_refused");
    assert!(message.contains("535"), "{message}");
    assert!(message.contains("wrong password"), "{message}");
    for secret in [
        "hunter2!".to_owned(),
        BASE64.encode("hunter2!"),
        BASE64.encode(format!("\0{USER}\0hunter2!")),
    ] {
        assert!(!message.contains(&secret), "{message}");
    }
    assert!(server.seen().messages.is_empty());
}

#[tokio::test]
async fn later_and_never_are_told_apart() {
    for (recipient, want) in [
        ("450 4.2.0 greylisted", "try_later"),
        ("550 5.1.1 no such person", "refused"),
    ] {
        let server = Server::start(Plan {
            recipient,
            ..Plan::default()
        })
        .await;
        let (code, message) = code(server.send(server.email(Security::Tls)).await);
        assert_eq!(code, want, "{message}");
        assert!(message.contains(&recipient[4..]), "{message}");
    }
    let server = Server::start(Plan {
        wrong: "454 4.7.0 try again",
        signed_in: "454 4.7.0 try again",
        ..Plan::default()
    })
    .await;
    let (code, _) = code(server.send(server.email(Security::Tls)).await);
    assert_eq!(code, "try_later");
}

#[tokio::test]
async fn an_untrusted_certificate_gets_nothing() {
    for security in [Security::Tls, Security::StartTls] {
        let server = Server::start(Plan {
            security,
            ..Plan::default()
        })
        .await;
        let granted = MailServers::new(&[server.address()]);
        // The system's trust, which the test's CA isn't in.
        let mailer = Mailer::new(&FetchConfig::default());
        let sent = mailer.send(&granted, server.email(security)).await;
        let (code, message) = code(sent);
        assert_eq!(code, "unreachable");
        assert!(message.contains("no encrypted connection"), "{message}");
        assert!(server.seen().encrypted.is_empty());
    }
}

#[tokio::test]
async fn only_servers_in_the_settings() {
    let server = Server::start(Plan::default()).await;
    for granted in [vec![], vec!["127.0.0.1".into()], vec!["127.0.0.1:1".into()]] {
        let granted = MailServers::new(&granted);
        let sent = server
            .mailer()
            .send(&granted, server.email(Security::Tls))
            .await;
        assert!(matches!(sent, Err(MailError::NotCapable(_))), "{sent:?}");
    }
    assert!(server.seen().encrypted.is_empty());
}

#[tokio::test]
async fn what_can_not_be_sent_is_refused_before_connecting() {
    let server = Server::start(Plan::default()).await;
    let changes: [(&str, Change); 10] = [
        ("a URL for a server", |e| {
            e.server = "smtps://127.0.0.1".into();
        }),
        ("no sender", |e| e.from = String::new()),
        ("no recipient", |e| e.to.clear()),
        ("a bad recipient", |e| e.to.push("nobody".into())),
        ("two recipients in one", |e| {
            e.to = vec!["a@example.org\r\nBcc: b@example.org".into()];
        }),
        ("too many", |e| e.to = vec!["a@example.org".into(); 51]),
        ("a header in the subject", |e| {
            e.subject = "Hi\r\nBcc: b@example.org".into();
        }),
        ("a long subject", |e| e.subject = "a".repeat(501)),
        ("a long text", |e| e.text = "a".repeat(MAX_TEXT + 1)),
        ("a username alone", |e| e.password = None),
    ];
    for (what, change) in changes {
        let mut email = server.email(Security::Tls);
        change(&mut email);
        let (code, message) = code(server.send(email).await);
        assert_eq!(code, "invalid_request", "{what}: {message}");
    }
    assert!(server.seen().encrypted.is_empty());
}

#[tokio::test]
async fn any_text_arrives_whole() {
    let server = Server::start(Plan::default()).await;
    let mut email = server.email(Security::Tls);
    email.username = None;
    email.password = Some(String::new());
    email.text = "one\n.\nRCPT TO:<x@example.org>\n.two".into();
    server.send(email.clone()).await.unwrap();
    email.subject = "Fertig: Käse 🧀".into();
    email.text = "Käse".into();
    server.send(email).await.unwrap();

    let seen = server.seen();
    assert!(!seen.encrypted.iter().any(|l| l.starts_with("AUTH")));
    let [dots, words] = &seen.messages[..] else {
        panic!("{:?}", seen.messages);
    };
    // A lone dot would end the message, and what follows would be commands.
    assert!(
        dots.ends_with("\r\n\r\none\r\n..\r\nRCPT TO:<x@example.org>\r\n..two\r\n.\r\n"),
        "{dots}"
    );
    assert!(words.is_ascii(), "{words}");
    assert!(words.contains("Subject: "), "{words}");
    assert!(words.contains("K=C3=A4se") || words.contains(&BASE64.encode("Käse")));
}

#[tokio::test]
async fn a_bound_interface_that_is_down_sends_nothing() {
    let net = Net::bound(Binding {
        interface: "apitorrent-none".into(),
        dns: Vec::new(),
    });
    let mailer = Mailer::new(&FetchConfig {
        net,
        ..FetchConfig::default()
    });
    let server = Server::start(Plan::default()).await;
    let mut email = server.email(Security::Tls);
    email.server = "mail.invalid".into();
    let granted = MailServers::new(&[email.server.clone()]);
    let (code, message) = code(mailer.send(&granted, email).await);
    assert_eq!(code, "unreachable");
    assert!(message.contains("apitorrent-none"), "{message}");
}

#[tokio::test]
async fn a_public_server_is_reached_through_the_proxy() {
    let server = TestProxy::socks5(None).await.unwrap();
    let proxy = server.proxy();
    let mailer = Mailer::new(&FetchConfig {
        proxy: CurrentProxy::new(move || Some(proxy.clone())),
        ..FetchConfig::default()
    });
    let here = Server::start(Plan::default()).await;
    let send = async |to: &str| {
        let mut email = here.email(Security::Tls);
        email.server = to.to_owned();
        let granted = MailServers::new(&[email.server.clone()]);
        code(mailer.send(&granted, email).await)
    };
    // It has no address, so only the proxy was asked about it.
    assert_eq!(send("mail.invalid:465").await.0, "unreachable");
    assert_eq!(server.requests(), ["CONNECT mail.invalid:465"]);
    assert_eq!(send("mail.lan:465").await.0, "invalid_request");
    // One on this machine is reached directly: here, as far as its certificate.
    let (_, message) = send(&here.address()).await;
    assert!(message.contains("no encrypted connection"), "{message}");
    assert_eq!(server.requests().len(), 1);
}

/// Through a plugin: what `api.email.send` takes, and what it throws.
#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_sends_one() {
    let server = Server::start(Plan::default()).await;
    // Takes connections and never says a word, so what is sent to it is under way until stopped.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent_address = silent.local_addr().unwrap().to_string();
    let dir = tempfile::tempdir().unwrap();
    let mut config = crate::HostConfig::new(dir.path());
    config.mail_tls = Some(server.trust.clone());
    let host = crate::PluginHost::start(config, FakeApp::new()).unwrap();
    let mut plugin = manifest(
        "mailer",
        "1.0.0",
        PluginCapabilities {
            routes: vec![probe_route()],
            api: Vec::<PluginApiScope>::new(),
            smtp_from_settings: vec!["server".into(), "silent".into()],
            ..PluginCapabilities::default()
        },
    );
    plugin.settings = Some(json!({
        "type": "object",
        "properties": {
            "server": { "type": "string", "default": server.address() },
            "silent": { "type": "string", "default": silent_address },
        },
    }));
    let code = format!(
        r"
        export default {{ start(api) {{ api.http.route('GET', '/probe', async () => {{
            const email = {{
                server: api.settings.get().server, username: '{USER}', password: '{PASSWORD}',
                from: '{USER}', to: 'you@example.org', subject: 'one', text: 'hello',
            }};
            const attempt = async (change) => {{
                try {{ return await api.email.send({{ ...email, ...change }}) ?? 'sent'; }}
                catch (e) {{ return [e.name, e.code ?? null]; }}
            }};
            const stop = new AbortController();
            const stopped = attempt({{ server: api.settings.get().silent, signal: stop.signal }});
            const one = await attempt({{}});
            stop.abort();
            return {{
                one,
                several: await attempt({{ to: ['a@example.org', 'b@example.org'], subject: 'two' }}),
                wrong: await attempt({{ password: 'no' }}),
                invalid: await attempt({{ to: [] }}),
                otherServer: await attempt({{ server: '127.0.0.1:1' }}),
                incomplete: await attempt({{ subject: undefined }}),
                security: await attempt({{ security: 'none' }}),
                stopped: await stopped,
                aborted: await attempt({{ signal: AbortSignal.abort() }}),
            }};
        }}); }} }};
        "
    );
    run(&host, bundle(plugin, &code)).await;
    let mut got = probe(&host, "mailer").await;
    let stopped = got.as_object_mut().unwrap().remove("stopped").unwrap();
    assert_eq!(stopped[0], "AbortError");
    assert_eq!(
        got,
        json!({
            "one": "sent",
            "several": "sent",
            "wrong": ["ApitorrentError", "sign_in_refused"],
            "invalid": ["ApitorrentError", "invalid_request"],
            "otherServer": ["NotCapable", null],
            "incomplete": ["TypeError", null],
            "security": ["TypeError", null],
            "aborted": ["AbortError", 20],
        })
    );
    // Stopping it hung up, long before the mailer would have given up.
    let hung_up = async {
        let (mut tcp, _) = silent.accept().await.unwrap();
        let _ = tcp.read_to_end(&mut Vec::new()).await;
    };
    tokio::time::timeout(Duration::from_secs(10), hung_up)
        .await
        .expect("the stopped email's connection to close");
    let seen = server.seen();
    assert_eq!(seen.messages.len(), 2, "{:?}", seen.messages);
    assert!(
        seen.encrypted
            .contains(&"RCPT TO:<b@example.org>".to_owned())
    );
}
