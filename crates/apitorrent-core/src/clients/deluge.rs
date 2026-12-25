//! Deluge: asking its daemon to pause what apitorrent takes over (see [`super`]).
//!
//! The daemon is reached through `apitorrent_deluge::rpc`: port, certificate (pinned) and
//! `localclient` password all come from the config directory, read each time and never
//! stored. A running `deluged` whose command line moved its RPC (`--port`,
//! `--ui-interface`) is reached where it says.
//!
//! "Stopped" is Deluge's own answer, polled after the pause: every torrent must report
//! `Paused` (or `Error`, which Deluge won't restart by itself). Asking is not enough.
//! Then the trackers must have answered Deluge's `stopped` (see [`super::ANNOUNCE_WAIT`]).
//! "Not running" needs two things: nothing answers, *and* no `deluged` process uses that
//! config directory. A daemon that runs but can't be reached is an error, never a
//! take-over.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use super::{ANNOUNCE_WAIT, Host, Rechecked, STOP_TIMEOUT, TakeOver};
use apitorrent_deluge::discover;
use apitorrent_deluge::rpc::{Access, AuthFileError, CertError, DelugeClient, RpcError};
use apitorrent_types::{ClientKind, ClientReach};

/// How long a torrent that never showed an announce in flight is watched for one.
const ANNOUNCE_SETTLE: Duration = Duration::from_secs(2);

/// Which of `ids` (Deluge's ids) the Deluge daemon that owns `config_dir` runs, and which it
/// has stopped. None when it isn't running.
///
/// # Errors
///
/// As [`pause`], which can't stop them then either.
pub async fn look(
    host: &Host,
    config_dir: &Path,
    ids: &[String],
) -> Result<HashMap<String, bool>, Text> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let Some(mut client) = reach(host, config_dir).await? else {
        return Ok(HashMap::new());
    };
    let have = client
        .torrents(Some(ids))
        .await
        .map_err(|e| text!("couldn't ask Deluge what it runs"; e))?;
    Ok(have
        .into_iter()
        .map(|t| (t.id.clone(), !t.is_stopped()))
        .collect())
}

/// Pause `ids` (Deluge's ids) in the Deluge daemon that owns `config_dir`, and wait until
/// they have stopped.
///
/// # Errors
///
/// A message for the user: Deluge is running but couldn't be reached properly (wrong
/// certificate, password refused, a timeout) or didn't stop them in time. The caller must
/// then leave its copies stopped.
pub async fn pause(host: &Host, config_dir: &Path, ids: &[String]) -> Result<TakeOver, Text> {
    if ids.is_empty() {
        return Ok(TakeOver::Paused);
    }
    let Some(mut client) = reach(host, config_dir).await? else {
        tracing::info!(
            dir = %config_dir.display(),
            "no Deluge daemon answers or runs for this config directory; taking over"
        );
        return Ok(TakeOver::NotRunning);
    };
    pause_and_wait(&mut client, config_dir, ids).await?;
    Ok(TakeOver::Paused)
}

/// Whether the Deluge daemon that owns `config_dir` can be asked to pause torrents.
pub async fn probe(host: &Host, config_dir: &Path) -> ClientReach {
    match reach(host, config_dir).await {
        Ok(Some(_)) => ClientReach::Ready,
        Ok(None) => ClientReach::NotRunning,
        Err(message) => ClientReach::Unreachable { message },
    }
}

/// Before a torrent taken over earlier starts here again: make sure the Deluge that owns
/// `config_dir` isn't running any of `ids` (Deluge's ids), pausing those it is, as
/// [`pause`] does. Torrents Deluge already has stopped cost one question.
///
/// # Errors
///
/// As [`pause`]: the caller must then leave its copies stopped.
pub async fn recheck(host: &Host, config_dir: &Path, ids: &[String]) -> Result<Rechecked, Text> {
    if ids.is_empty() {
        return Ok(Rechecked::default());
    }
    let gone = host.is_here()
        && matches!(
            std::fs::metadata(config_dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        );
    let Some(mut client) = reach(host, config_dir).await? else {
        return Ok(Rechecked::released(if gone {
            ids.to_vec()
        } else {
            Vec::new()
        }));
    };
    let have = client
        .torrents(Some(ids))
        .await
        .map_err(|e| text!("couldn't ask Deluge whether it runs it"; e))?;
    let running: Vec<String> = have
        .iter()
        .filter(|t| !t.is_stopped())
        .map(|t| t.id.clone())
        .collect();
    if !running.is_empty() {
        tracing::info!(
            dir = %config_dir.display(),
            running = running.len(),
            "Deluge runs torrents taken over from it; pausing them there again"
        );
        pause_and_wait(&mut client, config_dir, &running).await?;
    }
    Ok(Rechecked {
        released: ids
            .iter()
            .filter(|id| !have.iter().any(|t| &t.id == *id))
            .cloned()
            .collect(),
        stopped: running,
    })
}

/// A logged-in client for the daemon that owns `config_dir`, or `None` when no daemon
/// answers or runs for it.
async fn reach(host: &Host, config_dir: &Path) -> Result<Option<DelugeClient>, Text> {
    let dir = config_dir.to_path_buf();
    let (running, may_run, access) = host
        .read(move |places| {
            let places = places(ClientKind::Deluge);
            let running = discover::running_daemon(&places, &dir);
            let access = Access::read(&places.files, &dir)
                .map(|access| where_it_listens(access, running.as_ref()));
            (running, discover::may_run(&places, &dir), access)
        })
        .await?;
    let connected = match access {
        Ok(access) => DelugeClient::connect_with(&host.line(), &access).await,
        Err(e) => Err(e),
    };
    match connected {
        Ok(c) => Ok(Some(c)),
        // On another machine it has to be certain.
        Err(e) if not_running(&e) && running.is_none() && (host.is_here() || !may_run) => Ok(None),
        Err(e) if not_running(&e) && running.is_some() => Err(text!(
            "a Deluge daemon is running with {config_dir}, but couldn't be reached to pause it \
             there: {why}. You can also stop that daemon",
            config_dir = config_dir.display(),
            why = e
        )),
        Err(e) if not_running(&e) => Err(text!(
            "a Deluge daemon may be running with {config_dir}, but couldn't be reached to pause \
             it there: {why}. You can also stop that daemon",
            config_dir = config_dir.display(),
            why = e
        )),
        Err(e) => Err(text!("couldn't reach Deluge to pause it there"; e)),
    }
}

/// Pause `ids` in Deluge, wait until they have stopped, then (briefly) until their
/// trackers have heard.
async fn pause_and_wait(
    client: &mut DelugeClient,
    config_dir: &Path,
    ids: &[String],
) -> Result<(), Text> {
    let paused = client
        .pause(ids)
        .await
        .map_err(|e| text!("Deluge refused to pause it"; e))?;
    let running = client
        .wait_until_stopped(&paused, STOP_TIMEOUT)
        .await
        .map_err(|e| text!("couldn't check that Deluge stopped it"; e))?;
    if let Some(t) = running.first() {
        return Err(text!(
            "Deluge still runs {name} (\"{state}\") {seconds}s after being asked to pause it",
            name = t.name,
            state = format!("{:?}", t.state),
            seconds = STOP_TIMEOUT.as_secs()
        ));
    }
    // Deluge's `stopped` goes before apitorrent's `started`: one client quits, then
    // another starts. A tracker that never answers only delays the take-over.
    match client
        .wait_until_announced(&paused, ANNOUNCE_SETTLE, ANNOUNCE_WAIT)
        .await
    {
        Ok(waiting) if !waiting.is_empty() => tracing::warn!(
            dir = %config_dir.display(),
            waiting = waiting.len(),
            "Deluge's trackers didn't answer its stop in {}s; taking over anyway",
            ANNOUNCE_WAIT.as_secs()
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!(
            dir = %config_dir.display(),
            "couldn't check that Deluge told its trackers it stopped ({e}); taking over anyway"
        ),
    }
    tracing::info!(
        dir = %config_dir.display(),
        paused = paused.len(),
        "paused in Deluge to take over"
    );
    Ok(())
}

/// Where `core.conf` says, unless the running process's command line moved it.
fn where_it_listens(mut access: Access, running: Option<&discover::Running>) -> Access {
    if let Some(r) = running {
        if let Some(port) = r.port {
            access.options.port = port;
        }
        if let Some(i) = &r.interface {
            access.options.host = connect_host(i);
        }
    }
    access
}

/// The address to reach a daemon listening on `interface` from this machine: loopback for
/// a wildcard, else the address itself.
fn connect_host(interface: &str) -> String {
    let i = interface.trim_matches(['[', ']']);
    match i {
        "" | "0.0.0.0" => "127.0.0.1".to_owned(),
        "::" => "::1".to_owned(),
        _ => i.to_owned(),
    }
}

/// Errors that mean no Deluge daemon is there to compete: nothing listens on its port, or
/// the config directory's certificate or auth file is gone.
fn not_running(e: &RpcError) -> bool {
    match e {
        RpcError::Connect { source, .. } => source.kind() == std::io::ErrorKind::ConnectionRefused,
        RpcError::Cert(CertError::Io { source, .. })
        | RpcError::AuthFile(AuthFileError::Io { source, .. }) => {
            source.kind() == std::io::ErrorKind::NotFound
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use apitorrent_import::system::Places;

    use super::*;

    #[tokio::test]
    async fn a_missing_config_dir_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("deluge");
        assert_eq!(
            pause(&Host::here(), &gone, &["aa".repeat(20)]).await,
            Ok(TakeOver::NotRunning)
        );
        assert_eq!(pause(&Host::here(), &gone, &[]).await, Ok(TakeOver::Paused));
    }

    /// A config dir whose daemon port nothing listens on.
    fn closed_port_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(
            dir.path().join("core.conf"),
            format!("{{\"file\": 1, \"format\": 1}}{{\"daemon_port\": {port}}}"),
        )
        .unwrap();
        std::fs::write(dir.path().join("auth"), "localclient:secret:10\n").unwrap();
        std::fs::create_dir(dir.path().join("ssl")).unwrap();
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../apitorrent-deluge/tests/fixtures/ssl/a-daemon.cert"
            ),
            dir.path().join("ssl/daemon.cert"),
        )
        .unwrap();
        dir
    }

    /// A machine with no `/proc`, or one whose `/proc` lists these `deluged` command lines.
    fn host(root: &Path, daemons: &[Vec<String>]) -> Host {
        for (pid, args) in daemons.iter().enumerate() {
            let p = root.join(format!("proc/{}", pid + 1));
            std::fs::create_dir_all(&p).unwrap();
            let mut raw = args.join("\0").into_bytes();
            raw.push(0);
            std::fs::write(p.join("cmdline"), raw).unwrap();
        }
        Host::here().looking_in(Places {
            proc: Some(root.join("proc")),
            ..Places::default()
        })
    }

    #[tokio::test]
    async fn a_closed_port_is_not_running() {
        let dir = closed_port_dir();
        let machine = tempfile::tempdir().unwrap();
        assert_eq!(
            pause(&host(machine.path(), &[]), dir.path(), &["aa".repeat(20)]).await,
            Ok(TakeOver::NotRunning)
        );
    }

    /// Nothing answers where `core.conf` says, but a `deluged` runs with that directory
    /// (here: told to listen on a port that is closed too). That is not "not running":
    /// apitorrent must not start its copy.
    #[tokio::test]
    async fn a_running_daemon_that_does_not_answer_is_an_error() {
        let dir = closed_port_dir();
        let machine = tempfile::tempdir().unwrap();
        let other = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let daemon = vec![
            "/usr/bin/deluged".to_owned(),
            "-c".to_owned(),
            dir.path().display().to_string(),
            "--port".to_owned(),
            other.to_string(),
        ];
        let got = pause(
            &host(machine.path(), &[daemon]),
            dir.path(),
            &["aa".repeat(20)],
        )
        .await;
        let e = got.expect_err("a running daemon was taken for a stopped one");
        assert!(e.to_string().contains("is running"), "{e}");
        assert!(e.to_string().contains(&other.to_string()), "{e}");
    }

    /// On another machine a closed port isn't enough: its processes can be hidden from us.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn one_that_may_run_on_another_machine_is_an_error() {
        let dir = closed_port_dir();
        let machine = tempfile::tempdir().unwrap();
        let folder = apitorrent_import::testing::Folder::new(Path::new("/"));
        let there = Host::other(std::sync::Arc::new(folder), machine.path()).await;
        let there = there.unwrap().looking_in(Places {
            proc: Some(machine.path().join("proc")),
            ..Places::default()
        });
        let got = pause(&there, dir.path(), &["aa".repeat(20)]).await;
        let e = got.expect_err("taken for one that isn't running");
        assert!(e.to_string().contains("may be running"), "{e}");
    }

    #[tokio::test]
    async fn a_recheck_releases_only_when_the_config_dir_is_gone() {
        let machine = tempfile::tempdir().unwrap();
        let none = host(machine.path(), &[]);
        let ids = ["aa".repeat(20)];
        let gone = machine.path().join("deluge");
        assert_eq!(
            recheck(&none, &gone, &ids).await,
            Ok(Rechecked::released(ids.to_vec()))
        );
        // Not running, but it may start again: keep asking.
        let dir = closed_port_dir();
        assert_eq!(
            recheck(&none, dir.path(), &ids).await,
            Ok(Rechecked::default())
        );
        assert_eq!(
            recheck(&none, dir.path(), &[]).await,
            Ok(Rechecked::default())
        );
    }

    #[tokio::test]
    async fn a_recheck_refuses_while_a_running_daemon_does_not_answer() {
        let dir = closed_port_dir();
        let machine = tempfile::tempdir().unwrap();
        let daemon = vec![
            "/usr/bin/deluged".to_owned(),
            "-c".to_owned(),
            dir.path().display().to_string(),
        ];
        let got = recheck(
            &host(machine.path(), &[daemon]),
            dir.path(),
            &["aa".repeat(20)],
        )
        .await;
        assert!(
            got.expect_err("started beside a running Deluge")
                .to_string()
                .contains("is running")
        );
    }

    #[test]
    fn listen_addresses_to_connect_to() {
        assert_eq!(connect_host("0.0.0.0"), "127.0.0.1");
        assert_eq!(connect_host(""), "127.0.0.1");
        assert_eq!(connect_host("::"), "::1");
        assert_eq!(connect_host("[::]"), "::1");
        assert_eq!(connect_host("10.0.0.5"), "10.0.0.5");
    }
}
