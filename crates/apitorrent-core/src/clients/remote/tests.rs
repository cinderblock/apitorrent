//! Each client that can be asked, as a fake of its remote control answers.

use apitorrent_text::Text;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpListener;

use apitorrent_import::system::Places;
#[cfg(target_os = "linux")]
use apitorrent_import::testing::Folder;

use super::*;

mod biglybt;
mod qbittorrent;
mod rtorrent;
mod transmission;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// A client's remote control, as far as a take-over uses it.
trait Answers: Send + 'static {
    /// The status, extra header lines, and the body of the answer to a request.
    fn answer(&mut self, target: &str, head: &str, body: &str) -> (u16, String, String);
}

fn shared<F: Answers>(fake: F) -> Arc<Mutex<F>> {
    Arc::new(Mutex::new(fake))
}

/// Serve `fake` on a port of its own; returns the port.
async fn serve<F: Answers>(fake: Arc<Mutex<F>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let fake = fake.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let (head, body) = loop {
                    if tcp.read_buf(&mut got).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length: usize = head
                        .lines()
                        .find_map(|l| {
                            let (name, value) = l.split_once(": ")?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.parse().ok())?
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break (head.to_owned(), body.to_owned());
                    }
                };
                let target = head.split(' ').nth(1).unwrap_or_default();
                let (status, header, answer) = fake.lock().unwrap().answer(target, &head, &body);
                let _ = tcp
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\n{header}Content-Length: {}\r\n\
                             Connection: close\r\n\r\n{answer}",
                            answer.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    port
}

/// A machine with one installation of a client, and the client running or not.
struct Machine<I> {
    root: tempfile::TempDir,
    places: Places,
    dir: PathBuf,
    client: PhantomData<I>,
}

impl<I: Installation> Machine<I> {
    /// With the config directory `name`, and a process with the command line that `run`
    /// makes for it.
    fn with(name: &str, run: Option<&dyn Fn(&Path) -> String>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let dir = home.join(".config").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let proc = root.path().join("proc");
        std::fs::create_dir_all(&proc).unwrap();
        if let Some(run) = run {
            let p = proc.join("12");
            std::fs::create_dir(&p).unwrap();
            std::fs::write(p.join("cmdline"), run(&dir)).unwrap();
            std::fs::write(
                p.join("environ"),
                format!(
                    "HOME={0}\0XDG_CONFIG_HOME={0}/.config\0APPDATA={0}/.config\0",
                    home.display()
                ),
            )
            .unwrap();
        }
        Self {
            places: Places {
                proc: Some(proc),
                ..Places::default()
            },
            root,
            dir,
            client: PhantomData,
        }
    }

    fn host(&self) -> Host {
        Host::here().looking_in(self.places.clone())
    }

    /// The same, as another machine.
    #[cfg(target_os = "linux")]
    async fn elsewhere(&self, no_dialing: bool) -> Host {
        let machine = Folder {
            no_dialing,
            ..Folder::new(Path::new("/"))
        };
        let host = Host::other(Arc::new(machine), self.root.path()).await;
        host.unwrap().looking_in(self.places.clone())
    }

    async fn pause(&self, ids: &[&str], login: Option<&ClientLogin>) -> Result<TakeOver, Text> {
        let ids: Vec<String> = ids.iter().map(|&i| i.to_owned()).collect();
        super::pause::<I>(&self.host(), &self.dir, &ids, login).await
    }

    /// [`Self::pause`], with the client on another machine.
    #[cfg(target_os = "linux")]
    async fn pause_there(
        &self,
        ids: &[&str],
        login: Option<&ClientLogin>,
    ) -> Result<TakeOver, Text> {
        let ids: Vec<String> = ids.iter().map(|&i| i.to_owned()).collect();
        super::pause::<I>(&self.elsewhere(false).await, &self.dir, &ids, login).await
    }

    async fn look(&self, ids: &[&str]) -> Result<Vec<(String, bool)>, Text> {
        let ids: Vec<String> = ids.iter().map(|&i| i.to_owned()).collect();
        let seen = super::look::<I>(&self.host(), &self.dir, &ids, None).await?;
        let mut seen: Vec<(String, bool)> = seen.into_iter().collect();
        seen.sort();
        Ok(seen)
    }

    async fn recheck(&self, ids: &[&str]) -> Result<Vec<String>, Text> {
        let ids: Vec<String> = ids.iter().map(|&i| i.to_owned()).collect();
        super::recheck::<I>(&self.host(), &self.dir, &ids)
            .await
            .map(|r| r.released)
    }

    async fn reach(&self) -> ClientReach {
        super::probe::<I>(&self.host(), &self.dir).await
    }
}

fn login(password: &str) -> ClientLogin {
    ClientLogin {
        url: None,
        username: "me".to_owned(),
        password: password.to_owned(),
    }
}
