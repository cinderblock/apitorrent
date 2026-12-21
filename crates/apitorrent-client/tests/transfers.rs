//! Whole files to and from the server, in pieces.

use std::io::{Read as _, Seek as _, Write as _};

use apitorrent_client::{Remote, Trust};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// A loopback server that reads one request until it has `end`, then answers with `answer`.
/// Returns what it read.
async fn once(end: &'static [u8], answer: Vec<u8>) -> (Remote, tokio::task::JoinHandle<Vec<u8>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let read = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let (mut got, mut buf) = (Vec::new(), vec![0u8; 1 << 16]);
        while !got.ends_with(end) {
            let n = sock.read(&mut buf).await.unwrap();
            assert!(n > 0, "the request ended early");
            got.extend_from_slice(&buf[..n]);
        }
        sock.write_all(&answer).await.unwrap();
        got
    });
    (Remote::new(&url, &Trust::Os, None).unwrap(), read)
}

fn answer(status: &str, length: usize, body: &[u8]) -> Vec<u8> {
    let head =
        format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
    [head.as_bytes(), body].concat()
}

/// What `download` writes, and what it returns.
async fn download(answer: Vec<u8>) -> (Vec<u8>, Result<Option<u16>, String>) {
    let (remote, _) = once(b"\r\n\r\n", answer).await;
    let mut file = tempfile::tempfile().unwrap();
    let mut out = tokio::fs::File::from_std(file.try_clone().unwrap());
    let r = remote.download("/api/v1/backups/x.zip", &mut out).await;
    out.flush().await.unwrap();
    let mut written = Vec::new();
    file.rewind().unwrap();
    file.read_to_end(&mut written).unwrap();
    let r = r.map(|a| a.map(|a| a.status)).map_err(|e| e.to_string());
    (written, r)
}

#[tokio::test]
async fn a_download_is_written_as_it_comes() {
    let bytes: Vec<u8> = (0..=250u8).cycle().take(3_000_000).collect();
    let (written, r) = download(answer("200 OK", bytes.len(), &bytes)).await;
    assert_eq!(r, Ok(None));
    assert!(written == bytes);
}

#[tokio::test]
async fn a_refusal_is_no_file() {
    let (written, r) = download(answer("403 Forbidden", 2, b"{}")).await;
    assert_eq!((written.len(), r), (0, Ok(Some(403))));
}

#[tokio::test]
async fn half_a_file_is_an_error() {
    let (_, r) = download(answer("200 OK", 1000, b"only this")).await;
    assert!(r.is_err(), "{r:?}");
}

#[tokio::test]
async fn an_upload_sends_the_whole_file() {
    let (remote, read) = once(b"THE END\r\n0\r\n\r\n", answer("200 OK", 2, b"{}")).await;
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&vec![b'x'; 3_000_000]).unwrap();
    file.write_all(b"THE END").unwrap();
    file.rewind().unwrap();
    let path = "/api/v1/backups/upload";
    let r = remote.upload(path, file, "application/zip").await.unwrap();
    assert_eq!((r.status, &*r.body), (200, &b"{}"[..]));
    let got = read.await.unwrap();
    assert!(got.starts_with(b"POST /api/v1/backups/upload HTTP/1.1\r\n"));
    assert!(got.len() > 3_000_000);
    // No other path of the server's is reachable this way.
    let none = tempfile::tempfile().unwrap();
    assert!(remote.upload("/x", none, "application/zip").await.is_err());
}
