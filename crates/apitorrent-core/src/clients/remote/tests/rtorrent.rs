use std::collections::BTreeMap;
use std::fmt::Write as _;

use apitorrent_import::rtorrent::Install;

use super::*;

type Machine = super::Machine<Install>;

/// An rTorrent's XML-RPC, as far as a take-over uses it.
struct Fake {
    /// Asks for a login, as a web server in front of it can.
    locked: bool,
    /// What it says of a torrent it doesn't have, which changed over time.
    unknown: &'static str,
    /// By id in capitals: its state (0 stopped, 1 started), and whether it is active.
    torrents: BTreeMap<String, (i64, i64)>,
    /// Every call on a torrent: the method and its parameters.
    asked: Vec<(String, Vec<String>)>,
}

impl Fake {
    fn new(torrents: &[(&str, i64, i64)]) -> Self {
        Self {
            locked: false,
            unknown: "invalid parameters: info-hash not found",
            torrents: torrents
                .iter()
                .map(|&(id, state, active)| (id.to_ascii_uppercase(), (state, active)))
                .collect(),
            asked: Vec::new(),
        }
    }

    /// The torrents it was asked to stop.
    fn stops(&self) -> Vec<&str> {
        self.asked
            .iter()
            .filter(|(method, _)| method == "d.stop")
            .map(|(_, p)| p[0].as_str())
            .collect()
    }

    /// The answer to one call, as XML.
    fn one(&mut self, method: &str, params: &[String]) -> Result<String, String> {
        self.asked.push((method.to_owned(), params.to_vec()));
        let t = self
            .torrents
            .get_mut(&params[0])
            .ok_or_else(|| self.unknown.to_owned())?;
        let int = |n: i64| Ok(format!("<i8>{n}</i8>"));
        match method {
            "d.name" => Ok("<string>film &amp; more</string>".to_owned()),
            "d.state" => int(t.0),
            "d.is_active" => int(t.1),
            "d.stop" => {
                *t = (0, 0);
                int(0)
            }
            "d.close" => int(0),
            "t.multicall" => {
                assert_eq!(params[1..], ["", "t.is_busy="]);
                Ok(
                    "<array><data><value><array><data><value><i8>0</i8></value></data></array>\
                    </value></data></array>"
                        .to_owned(),
                )
            }
            m => Err(format!("method '{m}' not defined")),
        }
    }

    fn call(&mut self, body: &str) -> String {
        let method = between(body, "<methodName>", "</methodName>").unwrap();
        let value = if method == "system.multicall" {
            let mut out = String::from("<array><data>");
            for call in body.split("<name>methodName</name>").skip(1) {
                let mut strings = strings(call).into_iter();
                let method = strings.next().unwrap();
                let params: Vec<String> = strings.collect();
                let _ = match self.one(&method, &params) {
                    Ok(v) => write!(
                        out,
                        "<value><array><data><value>{v}</value></data></array></value>"
                    ),
                    Err(why) => write!(
                        out,
                        "<value><struct><member><name>faultCode</name><value><i8>-503</i8></value>\
                         </member><member><name>faultString</name><value><string>{why}</string>\
                         </value></member></struct></value>"
                    ),
                };
            }
            out + "</data></array>"
        } else {
            assert_eq!(method, "system.client_version");
            "<string>0.16.30</string>".to_owned()
        };
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<methodResponse><params><param><value>\
             {value}</value></param></params></methodResponse>\r\n"
        )
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    text.split_once(start)?
        .1
        .split_once(end)
        .map(|(inside, _)| inside)
}

/// The strings in a part of a request.
fn strings(xml: &str) -> Vec<String> {
    xml.split("<string>")
        .skip(1)
        .map(|s| s.split_once("</string>").unwrap().0.to_owned())
        .collect()
}

/// Over HTTP, at the address a web server gives it.
impl Answers for Fake {
    fn answer(&mut self, target: &str, head: &str, body: &str) -> (u16, String, String) {
        if target != "/RPC2" {
            return (404, String::new(), "<h1>no</h1>".to_owned());
        }
        // `me:s&cret`.
        let let_in = head
            .lines()
            .any(|l| l == "authorization: Basic bWU6cyZjcmV0");
        if self.locked && !let_in {
            return (401, String::new(), String::new());
        }
        (200, String::new(), self.call(body))
    }
}

/// Answer one request over SCGI, as rTorrent reads them.
async fn scgi(mut stream: impl AsyncRead + AsyncWrite + Unpin, fake: Arc<Mutex<Fake>>) {
    let mut got = Vec::new();
    let body = loop {
        if stream.read_buf(&mut got).await.unwrap_or(0) == 0 {
            return;
        }
        let Some(colon) = got.iter().position(|&b| b == b':') else {
            continue;
        };
        let length: usize = std::str::from_utf8(&got[..colon]).unwrap().parse().unwrap();
        let Some(headers) = got.get(colon + 1..=colon + 1 + length) else {
            continue;
        };
        // It wants the length first, and a comma after the headers.
        let headers = headers.strip_suffix(b",").unwrap();
        let mut fields = headers.split(|&b| b == 0);
        assert_eq!(fields.next(), Some(&b"CONTENT_LENGTH"[..]));
        let size = fields.next().unwrap();
        let size: usize = std::str::from_utf8(size).unwrap().parse().unwrap();
        if let Some(body) = got.get(colon + length + 2..colon + length + 2 + size) {
            break String::from_utf8(body.to_vec()).unwrap();
        }
    };
    let answer = fake.lock().unwrap().call(&body);
    let _ = stream
        .write_all(
            format!(
                "Status: 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{answer}",
                answer.len()
            )
            .as_bytes(),
        )
        .await;
}

async fn serve_scgi(fake: Arc<Mutex<Fake>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(scgi(tcp, fake.clone()));
        }
    });
    port
}

/// An installation whose configuration has these lines, and its rTorrent running or not.
fn machine(config: &str, running: bool) -> Machine {
    let run = |dir: &Path| {
        let rc = dir.parent().unwrap().join("rtorrent.rc");
        format!("/usr/bin/rtorrent\0-n\0-o\0import={}\0", rc.display())
    };
    let m = Machine::with("rtorrent/session", running.then_some(&run));
    std::fs::write(
        m.dir.parent().unwrap().join("rtorrent.rc"),
        format!("session.path.set = {}\n{config}\n", m.dir.display()),
    )
    .unwrap();
    // One it always has, so the folder is seen to be rTorrent's.
    save(&m, &"f".repeat(40));
    m
}

fn listening(port: u16) -> Machine {
    machine(
        &format!("network.scgi.open_port = \"127.0.0.1:{port}\""),
        true,
    )
}

fn save(m: &Machine, id: &str) {
    let file = m
        .dir
        .join(format!("{}.torrent.rtorrent", id.to_ascii_uppercase()));
    std::fs::write(file, "d5:statei0ee").unwrap();
    let file = m.dir.join(format!("{}.torrent", id.to_ascii_uppercase()));
    std::fs::write(file, "de").unwrap();
}

#[tokio::test]
async fn it_stops_them_and_sees_them_stopped() {
    let fake = shared(Fake::new(&[(A, 1, 1), (B, 1, 1)]));
    let m = listening(serve_scgi(fake.clone()).await);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
    let f = fake.lock().unwrap();
    assert_eq!(f.torrents[&A.to_uppercase()], (0, 0));
    // Only what it was asked to.
    assert_eq!(f.torrents[&B.to_uppercase()], (1, 1));
}

/// One it only paused would go on after a restart, so it is stopped too.
#[tokio::test]
async fn a_recheck_stops_what_was_resumed_there() {
    for unknown in [
        "invalid parameters: info-hash not found",
        "Could not find info-hash.",
    ] {
        let mut fake = Fake::new(&[(A, 1, 0), (B, 0, 0)]);
        fake.unknown = unknown;
        let fake = shared(fake);
        let m = listening(serve_scgi(fake.clone()).await);
        let gone = "c".repeat(40);
        assert_eq!(m.recheck(&[A, B, &gone]).await, Ok(vec![gone]));
        assert_eq!(fake.lock().unwrap().stops(), [A.to_uppercase()]);
    }
}

#[tokio::test]
async fn another_rtorrent_is_not_believed() {
    let m = listening(serve_scgi(shared(Fake::new(&[(B, 1, 1)]))).await);
    save(&m, A);
    let e = m.pause(&[A], None).await.unwrap_err();
    assert!(e.to_string().contains("another rTorrent"), "{e}");
}

/// What it saved can be 20 minutes old, so it never says that a torrent is stopped.
#[tokio::test]
async fn its_files_never_answer_for_it() {
    let m = machine("", true);
    save(&m, A);
    for e in [
        m.pause(&[A], None).await.unwrap_err(),
        m.recheck(&[A]).await.unwrap_err(),
    ] {
        assert!(
            e.to_string().contains("(SCGI)") && e.to_string().contains("is off"),
            "{e}"
        );
        assert!(
            e.to_string().contains("or close rTorrent") && !e.to_string().contains("yourself"),
            "{e}"
        );
    }
    // Except that it has removed one.
    assert_eq!(m.recheck(&[B]).await, Ok(vec![B.to_owned()]));
}

#[tokio::test]
async fn one_that_is_not_running_is_taken_over() {
    let m = machine("", false);
    save(&m, A);
    assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::NotRunning));
    // Nothing says that it isn't running in a container.
    std::fs::write(m.dir.join("rtorrent.lock"), "some-container:+7\n").unwrap();
    assert!(m.pause(&[A], None).await.is_err());
}

/// Its lock is left when it crashes.
#[tokio::test]
async fn an_old_lock_is_named_when_nothing_answers() {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let m = machine(&format!("scgi_port = 127.0.0.1:{port}"), false);
    save(&m, A);
    std::fs::write(m.dir.join("rtorrent.lock"), "some-container:+7\n").unwrap();
    let e = m.pause(&[A], None).await.unwrap_err();
    assert!(e.to_string().contains("rtorrent.lock: remove that"), "{e}");
}

/// Through a web server, which may ask for a login.
#[tokio::test]
async fn it_is_reached_over_http() {
    let mut fake = Fake::new(&[(A, 1, 1)]);
    fake.locked = true;
    let fake = shared(fake);
    let port = serve(fake.clone()).await;
    let m = machine("", true);
    save(&m, A);
    let at = |path: &str, password: &str| ClientLogin {
        url: Some(format!("http://127.0.0.1:{port}{path}")),
        ..login(password)
    };
    let e = m.pause(&[A], Some(&at("/", "s&cret"))).await.unwrap_err();
    assert!(e.to_string().contains("/RPC2"), "{e}");
    let e = m
        .pause(&[A], Some(&at("/RPC2", "wrong")))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("refused"), "{e}");
    assert_eq!(
        m.pause(&[A], Some(&at("/RPC2", "s&cret"))).await,
        Ok(TakeOver::Paused)
    );
    assert_eq!(fake.lock().unwrap().torrents[&A.to_uppercase()], (0, 0));
}

#[tokio::test]
async fn it_says_up_front_whether_it_can_be_asked() {
    assert_eq!(machine("", false).reach().await, ClientReach::NotRunning);
    assert!(matches!(
        machine("", true).reach().await,
        ClientReach::Unreachable { message } if message.to_string().contains("is off")
    ));
    let m = listening(serve_scgi(shared(Fake::new(&[]))).await);
    assert_eq!(m.reach().await, ClientReach::Ready);
}

/// On a socket, also one that a container's rTorrent names by its path in there.
#[cfg(unix)]
#[tokio::test]
async fn it_is_reached_through_its_socket() {
    for there in [true, false] {
        let fake = shared(Fake::new(&[(A, 1, 1)]));
        let socket = if there {
            "(cat,(session.path),rpc.sock)"
        } else {
            "/in/the/container/rpc.sock"
        };
        let m = machine(&format!("network.scgi.open_local = {socket}"), true);
        let listener = tokio::net::UnixListener::bind(m.dir.join("rpc.sock")).unwrap();
        let served = fake.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(scgi(stream, served.clone()));
            }
        });
        assert_eq!(m.pause(&[A], None).await, Ok(TakeOver::Paused));
        assert_eq!(fake.lock().unwrap().stops(), [A.to_uppercase()]);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_on_another_machine_is_stopped_there() {
    let fake = shared(Fake::new(&[(A, 1, 1)]));
    let m = listening(serve_scgi(fake.clone()).await);
    assert_eq!(m.pause_there(&[A], None).await, Ok(TakeOver::Paused));
    assert_eq!(fake.lock().unwrap().torrents[&A.to_uppercase()], (0, 0));

    // On a socket, which is one there.
    fake.lock()
        .unwrap()
        .torrents
        .insert(A.to_uppercase(), (1, 1));
    let m = machine("", true);
    let socket = m.root.path().join("rpc.sock");
    std::fs::write(
        m.dir.parent().unwrap().join("rtorrent.rc"),
        format!(
            "session.path.set = {}\nnetwork.scgi.open_local = {}\n",
            m.dir.display(),
            socket.display()
        ),
    )
    .unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let answers = fake.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(scgi(stream, answers.clone()));
        }
    });
    assert_eq!(m.pause_there(&[A], None).await, Ok(TakeOver::Paused));
    assert_eq!(fake.lock().unwrap().torrents[&A.to_uppercase()], (0, 0));
}
