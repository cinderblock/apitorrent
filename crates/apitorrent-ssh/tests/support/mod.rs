//! An SSH server in this process, with a folder as its whole file system.

#![allow(
    clippy::unused_async_trait_impl,
    reason = "the server's traits are async, and a folder answers at once"
)]

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use apitorrent_ssh::Target;
use russh::keys::ssh_key::PrivateKey;
use russh::keys::{Algorithm, HashAlg, PublicKeyBase64 as _};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Response, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, ChannelOpenFailure, MethodKind, MethodSet};
use russh_sftp::protocol::{
    Attrs, Data, File as Listed, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString,
    Status, StatusCode, Version,
};
use tokio::net::{TcpListener, TcpStream};

pub const USER: &str = "me";
pub const PASSWORD: &str = "s3cret";

/// How a server behaves.
#[allow(clippy::struct_excessive_bools, reason = "one switch per manner")]
#[derive(Debug, Clone, Default)]
pub struct Manner {
    /// Asks for the password as a question.
    pub asks: bool,
    /// Asks for a code after the password.
    pub wants_code: bool,
    /// The public key it lets in, in base64.
    pub key: Option<String>,
    /// Takes keys only.
    pub no_passwords: bool,
    /// Never connects to anything for a client.
    pub no_dialing: bool,
}

pub struct Server {
    pub target: Target,
    pub fingerprint: String,
    /// How many logins were tried.
    pub tried: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Start one that has `root` as its files.
pub async fn serve(root: &Path, manner: Manner) -> Server {
    let key = PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).unwrap();
    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let mut config = server::Config::default();
    config.auth_rejection_time = Duration::from_millis(1);
    config.keys = vec![key];
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tried = Arc::new(AtomicUsize::new(0));
    let task = {
        let (root, tried) = (root.to_owned(), Arc::clone(&tried));
        tokio::spawn(async move {
            // Dropped with the task: the connections go with the server.
            let mut sessions = tokio::task::JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let session = Client {
                    root: root.clone(),
                    manner: manner.clone(),
                    tried: Arc::clone(&tried),
                    channels: HashMap::new(),
                };
                let config = Arc::clone(&config);
                sessions.spawn(async move {
                    // The session has a task of its own, so the connection is kept here, where it
                    // breaks when the server goes.
                    let (mut ours, its) = tokio::io::duplex(64 * 1024);
                    let running = server::run_stream(config, its, session);
                    let mut stream = stream;
                    let pass = tokio::io::copy_bidirectional(&mut stream, &mut ours);
                    let _ = tokio::join!(running, pass);
                });
            }
        })
    };
    Server {
        target: Target {
            host: "127.0.0.1".to_owned(),
            port,
            username: USER.to_owned(),
        },
        fingerprint,
        tried,
        task,
    }
}

struct Client {
    root: PathBuf,
    manner: Manner,
    tried: Arc<AtomicUsize>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl Client {
    fn no(&self) -> Auth {
        let methods: &[MethodKind] = if self.manner.no_passwords {
            &[MethodKind::PublicKey]
        } else if self.manner.asks {
            &[MethodKind::PublicKey, MethodKind::KeyboardInteractive]
        } else {
            &[MethodKind::PublicKey, MethodKind::Password]
        };
        Auth::Reject {
            proceed_with_methods: Some(MethodSet::from(methods)),
            partial_success: false,
        }
    }
}

fn question(prompt: &'static str) -> Auth {
    Auth::Partial {
        name: "".into(),
        instructions: "".into(),
        prompts: vec![(prompt.into(), false)].into(),
    }
}

impl server::Handler for Client {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.tried.fetch_add(1, Ordering::Relaxed);
        let takes = !self.manner.no_passwords && !self.manner.asks;
        Ok(if takes && user == USER && password == PASSWORD {
            Auth::Accept
        } else {
            self.no()
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.tried.fetch_add(1, Ordering::Relaxed);
        let known = self.manner.key.as_deref() == Some(key.public_key.public_key_base64().as_str());
        Ok(if user == USER && known {
            Auth::Accept
        } else {
            self.no()
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some(mut response) = response else {
            return Ok(question("Password: "));
        };
        self.tried.fetch_add(1, Ordering::Relaxed);
        let given = response.next().unwrap_or_default();
        if user != USER || &given[..] != PASSWORD.as_bytes() {
            return Ok(self.no());
        }
        Ok(if self.manner.wants_code {
            question("Verification code: ")
        } else {
            Auth::Accept
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _from: &str,
        _from_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.manner.no_dialing {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        let Ok(mut to) = TcpStream::connect((host, u16::try_from(port).unwrap())).await else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let mut from = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
        });
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(channel) = self.channels.remove(&id).filter(|_| name == "sftp") else {
            session.channel_failure(id)?;
            return Ok(());
        };
        session.channel_success(id)?;
        let files = Files {
            root: self.root.clone(),
            next: 0,
            open: HashMap::new(),
            dirs: HashMap::new(),
        };
        russh_sftp::server::run(channel.into_stream(), files).await;
        Ok(())
    }
}

/// Its files. Only what reads is there, so a write would fail.
struct Files {
    root: PathBuf,
    next: u32,
    open: HashMap<Vec<u8>, File>,
    dirs: HashMap<Vec<u8>, Vec<Listed>>,
}

impl Files {
    fn at(&self, path: &SftpString) -> PathBuf {
        let path = path.to_str().unwrap();
        self.root.join(path.trim_start_matches('/'))
    }

    fn handle(&mut self) -> Vec<u8> {
        self.next += 1;
        self.next.to_string().into_bytes()
    }
}

fn code(e: &std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, _: SftpString) -> Result<Name, StatusCode> {
        Ok(Name {
            id,
            files: vec![Listed::dummy("/home/me")],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let meta = std::fs::metadata(self.at(&path)).map_err(|e| code(&e))?;
        let attrs = FileAttributes::from(&meta);
        Ok(Attrs { id, attrs })
    }

    async fn open(
        &mut self,
        id: u32,
        path: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        assert_eq!(
            flags.bits(),
            OpenFlags::READ.bits(),
            "nothing is ever written there"
        );
        let file = File::open(self.at(&path)).map_err(|e| code(&e))?;
        let handle = self.handle();
        self.open.insert(handle.clone(), file);
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let file = self.open.get_mut(handle.as_ref()).unwrap();
        file.seek(SeekFrom::Start(offset)).map_err(|e| code(&e))?;
        // No more at once than an ordinary server gives.
        let mut data = Vec::new();
        file.take(u64::from(len).min(32 * 1024))
            .read_to_end(&mut data)
            .map_err(|e| code(&e))?;
        if data.is_empty() {
            return Err(StatusCode::Eof);
        }
        Ok(Data { id, data })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(handle.as_ref());
        self.dirs.remove(handle.as_ref());
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: String::new(),
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let dir = std::fs::read_dir(self.at(&path)).map_err(|e| code(&e))?;
        let mut listed = vec![Listed::dummy("."), Listed::dummy("..")];
        for entry in dir {
            let entry = entry.map_err(|e| code(&e))?;
            let meta = entry.metadata().map_err(|e| code(&e))?;
            let name = entry.file_name().into_string().unwrap();
            listed.push(Listed::new(name, FileAttributes::from(&meta)));
        }
        let handle = self.handle();
        self.dirs.insert(handle.clone(), listed);
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        let files = std::mem::take(self.dirs.get_mut(handle.as_ref()).unwrap());
        if files.is_empty() {
            return Err(StatusCode::Eof);
        }
        Ok(Name { id, files })
    }
}
