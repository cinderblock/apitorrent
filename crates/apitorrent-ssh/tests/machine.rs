//! The SSH backend against a server in this process.

mod support;

use std::sync::atomic::Ordering;

use apitorrent_import::machine::{Kind, Listener, Machine as _, MachineError};
use apitorrent_ssh::{ConnectError, Login, MoveKey, Ssh, Target, connect};
use support::{Manner, PASSWORD, Server, serve};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn password() -> Login {
    Login::Password(PASSWORD.to_owned())
}

async fn signed_in(server: &Server) -> Ssh {
    connect(&server.target, Some(&server.fingerprint), &password())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_new_key_is_confirmed_before_the_login_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve(dir.path(), Manner::default()).await;
    let e = connect(&server.target, None, &password())
        .await
        .unwrap_err();
    let ConnectError::NewHost { fingerprint } = e else {
        panic!("{e}");
    };
    assert_eq!(fingerprint, server.fingerprint);
    assert_eq!(server.tried.load(Ordering::Relaxed), 0);
    connect(&server.target, Some(&fingerprint), &password())
        .await
        .unwrap();
}

#[tokio::test]
async fn another_key_than_the_confirmed_one_gets_no_login() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve(dir.path(), Manner::default()).await;
    let e = connect(&server.target, Some("SHA256:another"), &password())
        .await
        .unwrap_err();
    assert!(matches!(e, ConnectError::ChangedHost { .. }), "{e}");
    assert_eq!(server.tried.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_wrong_password_is_tried_once() {
    let dir = tempfile::tempdir().unwrap();
    for asks in [false, true] {
        let manner = Manner {
            asks,
            ..Manner::default()
        };
        let server = serve(dir.path(), manner).await;
        let wrong = Login::Password("wrong".to_owned());
        let e = connect(&server.target, Some(&server.fingerprint), &wrong)
            .await
            .unwrap_err();
        assert_eq!(e, ConnectError::Refused, "asks: {asks}");
        // One that asks refuses the plain password first, whatever it is.
        let tried = server.tried.load(Ordering::Relaxed);
        assert_eq!(tried, if asks { 2 } else { 1 }, "asks: {asks}");
    }
}

#[tokio::test]
async fn the_password_answers_a_question_too() {
    let dir = tempfile::tempdir().unwrap();
    let manner = Manner {
        asks: true,
        ..Manner::default()
    };
    let server = serve(dir.path(), manner.clone()).await;
    signed_in(&server).await;

    let manner = Manner {
        wants_code: true,
        ..manner
    };
    let server = serve(dir.path(), manner).await;
    let e = connect(&server.target, Some(&server.fingerprint), &password())
        .await
        .unwrap_err();
    assert_eq!(e, ConnectError::NeedsMore);
}

#[tokio::test]
async fn a_key_made_for_the_move_signs_in() {
    let dir = tempfile::tempdir().unwrap();
    let key = MoveKey::generate("apitorrent move").unwrap();
    let line = key.authorized_line().unwrap();
    assert!(line.starts_with("restrict,port-forwarding,"), "{line}");
    assert!(line.ends_with(" apitorrent move"), "{line}");
    let public = line
        .split(' ')
        .find(|w| w.starts_with("AAAA"))
        .unwrap()
        .to_owned();
    let manner = Manner {
        key: Some(public),
        no_passwords: true,
        ..Manner::default()
    };
    let server = serve(dir.path(), manner).await;
    // As it comes back from where it is kept.
    let kept = MoveKey::from_text(&key.to_text().unwrap()).unwrap();
    let try_with = |login: Login| {
        let (target, known) = (server.target.clone(), server.fingerprint.clone());
        async move { connect(&target, Some(&known), &login).await }
    };
    try_with(Login::Key(kept)).await.unwrap();
    let other = MoveKey::generate("another").unwrap();
    assert_eq!(
        try_with(Login::Key(other)).await.unwrap_err(),
        ConnectError::Refused
    );
    assert_eq!(
        try_with(password()).await.unwrap_err(),
        ConnectError::NoPasswords
    );
}

#[tokio::test]
async fn nobody_there() {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let target = Target {
        host: "127.0.0.1".to_owned(),
        port,
        username: "me".to_owned(),
    };
    let e = connect(&target, None, &password()).await.unwrap_err();
    assert!(matches!(e, ConnectError::Unreachable(_)), "{e}");
}

#[tokio::test]
async fn files_are_listed_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("data/Some Folder");
    std::fs::create_dir_all(folder.join("inner")).unwrap();
    let contents: Vec<u8> = (0..3_000_001_u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(folder.join("file é.bin"), &contents).unwrap();
    std::fs::write(folder.join("empty"), b"").unwrap();

    let server = serve(dir.path(), Manner::default()).await;
    let there = signed_in(&server).await;
    assert_eq!(there.home().await.unwrap(), "/home/me");

    let mut listed = there.list("/data/Some Folder").await.unwrap();
    listed.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<_> = listed
        .iter()
        .map(|e| (e.name.as_str(), e.stat.kind))
        .collect();
    assert_eq!(
        names,
        [
            ("empty", Kind::File),
            ("file é.bin", Kind::File),
            ("inner", Kind::Dir)
        ]
    );

    let path = "/data/Some Folder/file é.bin";
    let stat = there.stat(path).await.unwrap().unwrap();
    assert_eq!(stat.size, contents.len() as u64);
    assert!(stat.modified.is_some());

    for from in [0, 1, 32 * 1024, 2_999_999, 3_000_001, 4_000_000] {
        let mut got = Vec::new();
        let mut file = there.read(path, from as u64, None).await.unwrap();
        file.read_to_end(&mut got).await.unwrap();
        assert!(got == contents[from.min(contents.len())..], "from {from}");
    }
    for (from, len) in [(0, 0), (5, 100), (1, 2_000_000), (2_999_999, 50)] {
        let mut got = Vec::new();
        let mut file = there.read(path, from, Some(len)).await.unwrap();
        file.read_to_end(&mut got).await.unwrap();
        let from = usize::try_from(from).unwrap();
        let to = (from + usize::try_from(len).unwrap()).min(contents.len());
        assert!(got == contents[from..to], "{len} from {from}");
    }

    assert_eq!(there.stat("/data/nothing").await.unwrap(), None);
    assert!(matches!(
        there.list("/data/nothing").await,
        Err(MachineError::NotThere(_))
    ));
    assert!(matches!(
        there.read("/data/nothing", 0, None).await.err(),
        Some(MachineError::NotThere(_))
    ));
}

#[tokio::test]
async fn what_listens_there_is_reached_from_there() {
    let dir = tempfile::tempdir().unwrap();
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = Listener::Tcp {
        host: "127.0.0.1".to_owned(),
        port: echo.local_addr().unwrap().port(),
    };
    tokio::spawn(async move {
        let (mut s, _) = echo.accept().await.unwrap();
        let (mut r, mut w) = s.split();
        tokio::io::copy(&mut r, &mut w).await.unwrap();
    });
    let server = serve(dir.path(), Manner::default()).await;
    let there = signed_in(&server).await;
    let mut stream = there.dial(&to).await.unwrap();
    stream.write_all(b"hello").await.unwrap();
    let mut got = [0; 5];
    stream.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"hello");

    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let nobody = Listener::Tcp {
        host: "127.0.0.1".to_owned(),
        port,
    };
    assert_eq!(
        there.dial(&nobody).await.err(),
        Some(MachineError::NothingListens(nobody.clone()))
    );

    let manner = Manner {
        no_dialing: true,
        ..Manner::default()
    };
    let server = serve(dir.path(), manner).await;
    let there = signed_in(&server).await;
    assert_eq!(there.dial(&to).await.err(), Some(MachineError::NoDialing));
}

#[tokio::test]
async fn a_broken_connection_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve(dir.path(), Manner::default()).await;
    let there = signed_in(&server).await;
    assert!(there.connected());
    drop(server);
    for _ in 0..500 {
        if !there.connected() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(!there.connected());
    let e = there.stat("/").await.unwrap_err();
    assert!(matches!(e, MachineError::Lost(_)), "{e}");
}

#[tokio::test]
async fn a_connection_that_breaks_while_reading_says_so() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big"), vec![7; 40 << 20]).unwrap();
    for len in [None, Some(40 << 20)] {
        let server = serve(dir.path(), Manner::default()).await;
        let there = signed_in(&server).await;
        let mut file = there.read("/big", 0, len).await.unwrap();
        file.read_exact(&mut [0; 1000]).await.unwrap();
        drop(server);
        let e = file.read_to_end(&mut Vec::new()).await.unwrap_err();
        let said = MachineError::behind(&e);
        assert!(matches!(said, Some(MachineError::Lost(_))), "{e}");
    }
}

#[test]
fn a_login_is_never_shown() {
    let key = MoveKey::generate("x").unwrap();
    let text = key.to_text().unwrap();
    for login in [password(), Login::Key(key)] {
        let shown = format!("{login:?}");
        assert!(
            !shown.contains(PASSWORD) && !shown.contains(&text),
            "{shown}"
        );
    }
}
