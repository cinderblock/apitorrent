//! Try the SSH backend against a real server: what it lets us see, and how fast a file comes.
//!
//! `cargo run --release -p apitorrent-ssh --example probe -- user@host[:port] FILE [LISTENER…]`
//! with the password in `PROBE_PASSWORD`, or a file with a move key in `PROBE_KEY`. `FILE` is
//! read twice: whole, and from its middle. A `LISTENER` is `host:port` or a socket's path.
//! `--key FILE` instead makes a move key there and prints its `authorized_keys` line.
//!
//! It trusts whatever key the server has: only for servers made for the test.

use std::time::Instant;

use apitorrent_import::machine::{Listener, Machine};
use apitorrent_ssh::{ConnectError, Login, MoveKey, Target, connect};
use tokio::io::AsyncReadExt as _;

type Failure = Box<dyn std::error::Error>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(target), Some(file)) = (args.first(), args.get(1)) else {
        return Err("give user@host[:port] and a file".into());
    };
    if target == "--key" {
        let key = MoveKey::generate("apitorrent probe")?;
        std::fs::write(file, key.to_text()?)?;
        println!("{}", key.authorized_line()?);
        return Ok(());
    }
    let (username, host) = target.split_once('@').ok_or("no user")?;
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse()?),
        None => (host, 22),
    };
    let target = Target {
        host: host.to_owned(),
        port,
        username: username.to_owned(),
    };
    let login = match std::env::var("PROBE_KEY") {
        Ok(key) => Login::Key(MoveKey::from_text(&std::fs::read_to_string(key)?)?),
        Err(_) => Login::Password(std::env::var("PROBE_PASSWORD")?),
    };
    let fingerprint = match connect(&target, None, &login).await {
        Err(ConnectError::NewHost { fingerprint }) => fingerprint,
        other => return Err(format!("no key to confirm: {other:?}").into()),
    };
    println!("key {fingerprint}");
    let there = connect(&target, Some(&fingerprint), &login).await?;
    println!("home {}", there.home().await?);

    let mut seen = Vec::new();
    for entry in there.list("/proc").await.unwrap_or_default() {
        if entry.name.parse::<u32>().is_err() {
            continue;
        }
        let path = format!("/proc/{}/cmdline", entry.name);
        let mut line = Vec::new();
        if let Ok(mut file) = there.read(&path, 0, None).await
            && file.read_to_end(&mut line).await.is_ok()
            && !line.is_empty()
        {
            seen.push(String::from_utf8_lossy(&line).replace('\0', " "));
        }
    }
    println!("{} processes: {seen:?}", seen.len());

    for listener in &args[2..] {
        let to = match listener.rsplit_once(':') {
            Some((host, port)) if !listener.starts_with('/') => Listener::Tcp {
                host: host.to_owned(),
                port: port.parse()?,
            },
            _ => Listener::Unix {
                path: listener.clone(),
            },
        };
        match there.dial(&to).await {
            Ok(mut stream) => {
                let mut said = [0; 64];
                let n = stream.read(&mut said).await?;
                println!("{to} says {:?}", String::from_utf8_lossy(&said[..n]));
            }
            Err(e) => println!("{to}: {e}"),
        }
    }

    let size = there.stat(file).await?.ok_or("no such file")?.size;
    for from in [0, size / 2] {
        let started = Instant::now();
        let read = read(&there, file, from).await?;
        assert_eq!(read, size - from, "the whole of it from {from}");
        let secs = started.elapsed().as_secs_f64();
        #[allow(clippy::cast_precision_loss, reason = "for reading")]
        let rate = read as f64 / 1e6 / secs;
        println!("{read} bytes from {from} in {secs:.1} s: {rate:.0} MB/s");
    }
    there.close().await;
    Ok(())
}

async fn read(there: &dyn Machine, path: &str, from: u64) -> Result<u64, Failure> {
    let mut file = there.read(path, from, None).await?;
    let mut buf = vec![0; 1 << 20];
    let mut total = 0;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            return Ok(total);
        }
        total += n as u64;
    }
}
