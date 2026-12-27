//! A restart under systemd, which keeps the listening socket: who connects in between waits for
//! the next process. The test does what systemd does.

#![cfg(target_os = "linux")]

use std::io::{IoSliceMut, Read as _, Write as _};
use std::mem::MaybeUninit;
use std::net::{SocketAddr, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};

const LONG: Duration = Duration::from_secs(60);

/// Start the daemon as systemd does, with the socket it kept.
fn start(dir: &Path, api: &str, kept: Option<OwnedFd>) -> Child {
    let daemon = env!("CARGO_BIN_EXE_apitorrentd");
    let mut c = if kept.is_some() {
        // systemd's are numbered from 3 on, and named by the process they are for.
        let mut sh = Command::new("sh");
        let run = r#"exec 3<&0 </dev/null; LISTEN_FDS=1 LISTEN_PID=$$ exec "$@""#;
        sh.args(["-c", run, "sh", daemon]);
        sh
    } else {
        Command::new(daemon)
    };
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join("log"))
        .unwrap();
    c.arg("--data-dir")
        .arg(dir.join("data"))
        .arg("--download-dir")
        .arg(dir.join("downloads"))
        .args(["--api", api, "--allow-insecure-lan", "--no-update-check"])
        .args(["--no-plugins", "--no-dht", "--no-lsd"])
        .env("NOTIFY_SOCKET", dir.join("notify"))
        .env("NO_COLOR", "1")
        .stdin(kept.map_or_else(Stdio::null, Stdio::from))
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    c.spawn().unwrap()
}

fn stop(mut daemon: Child) {
    let pid = daemon.id().to_string();
    assert!(Command::new("kill").arg(pid).status().unwrap().success());
    assert!(daemon.wait().unwrap().success());
}

/// The next thing the daemon tells systemd, and the socket that comes with it.
fn told(systemd: &UnixDatagram) -> (String, Option<OwnedFd>) {
    let mut text = [0; 512];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut with = RecvAncillaryBuffer::new(&mut space);
    let into = &mut [IoSliceMut::new(&mut text)];
    let got = recvmsg(systemd, into, &mut with, RecvFlags::CMSG_CLOEXEC).unwrap();
    let socket = with.drain().find_map(|m| match m {
        RecvAncillaryMessage::ScmRights(mut all) => all.next(),
        _ => None,
    });
    let text = String::from_utf8(text[..got.bytes].to_vec()).unwrap();
    (text, socket)
}

fn ask(at: SocketAddr) -> TcpStream {
    let mut c = TcpStream::connect(at).unwrap();
    c.set_read_timeout(Some(LONG)).unwrap();
    write!(
        c,
        "GET /health HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    c
}

fn answered(mut c: TcpStream) {
    let mut answer = String::new();
    c.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

#[test]
fn who_connects_during_a_restart_waits() {
    let dir = tempfile::tempdir().unwrap();
    let systemd = UnixDatagram::bind(dir.path().join("notify")).unwrap();
    systemd.set_read_timeout(Some(LONG)).unwrap();

    let daemon = start(dir.path(), "127.0.0.1:0", None);
    let (text, socket) = told(&systemd);
    let kept = std::net::TcpListener::from(socket.unwrap());
    let at = kept.local_addr().unwrap();
    let name = at.to_string().replace(':', "_");
    assert_eq!(text, format!("FDSTORE=1\nFDNAME={name}"));
    answered(ask(at));
    stop(daemon);

    let waits = ask(at);
    let daemon = start(dir.path(), &at.to_string(), Some(kept.into()));
    answered(waits);
    answered(ask(at));
    let (text, socket) = told(&systemd);
    assert_eq!(text, format!("FDSTORE=1\nFDNAME={name}"));
    stop(daemon);

    // Started to listen elsewhere on the same port, where the kept one is in the way.
    let everywhere = SocketAddr::from(([0, 0, 0, 0], at.port()));
    let daemon = start(dir.path(), &everywhere.to_string(), socket);
    let (text, _) = told(&systemd);
    assert_eq!(text, format!("FDSTOREREMOVE=1\nFDNAME={name}"));
    let (text, _socket) = told(&systemd);
    assert!(
        text.ends_with(&format!("FDNAME=0.0.0.0_{}", at.port())),
        "{text}"
    );
    answered(ask(at));
    stop(daemon);
}
