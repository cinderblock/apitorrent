//! The `apitorrent` command, run as a person or a script would, against a real server.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use apitorrent_auth::{
    Auth, AuthConfig, ClientMeta, CreateTokenRequest, PasswordCost, PasswordMode, Principal,
    SetupToken, TokenScope,
};
use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_server::{
    AuthMode, ServeError, Server, ServerConfig, SpaceHosts, TrustedProxies, WebUi,
};
use apitorrent_types::auth::ApproveDeviceRequest;
use apitorrent_types::spaces::DEFAULT_SPACE;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

struct Fixture {
    dir: tempfile::TempDir,
    core: Core,
    auth: Auth,
    admin: Principal,
    address: String,
    /// How to stop it, and its task.
    server: Option<Running>,
}

type Running = (oneshot::Sender<()>, JoinHandle<Result<(), ServeError>>);

/// What the command printed, and how it ended.
struct Ran {
    code: i32,
    out: String,
    err: String,
}

impl Ran {
    fn json(&self) -> Value {
        assert_eq!(self.code, 0, "{}", self.err);
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {}", self.out))
    }

    /// What it printed, having done what it was asked.
    fn done(&self) -> &str {
        assert_eq!(self.code, 0, "{}{}", self.out, self.err);
        &self.out
    }
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::start(CoreConfig {
            data_dir: dir.path().join("data"),
            download_dir: dir.path().join("downloads"),
            session: SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..SessionConfig::default()
            },
        })
        .await
        .unwrap();
        let setup = Arc::new(Mutex::new(String::new()));
        let seen = setup.clone();
        let mut config = AuthConfig::new(dir.path().join("data/auth.db"));
        config.password_mode = PasswordMode::Fallback;
        config.password_cost = PasswordCost {
            memory_kib: 256,
            iterations: 1,
            parallelism: 1,
        };
        config.on_setup_token = Some(Arc::new(move |t: &SetupToken| {
            seen.lock().unwrap().clone_from(&t.token);
        }));
        let auth = Auth::open(config).unwrap();
        let token = setup.lock().unwrap().clone();
        let meta = ClientMeta::default();
        let password = "correct horse battery staple";
        let session = auth
            .setup_with_password(&token, "sam", None, password, &meta)
            .unwrap();
        let admin = auth.authenticate_session(&session.secret).unwrap().unwrap();

        let config = ServerConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            interfaces_in_settings: true,
            public_hosts: Vec::new(),
            base_paths: apitorrent_server::BasePaths::default(),
            web_ui: WebUi::None,
            auth: AuthMode::Enabled(auth.clone()),
            trusted_proxies: TrustedProxies::parse(&[]).unwrap(),
            allow_insecure_lan: false,
            plugins: None,
            updates: None,
            space_hosts: SpaceHosts::default(),
        };
        let server = Server::bind(core.clone(), config, None).await.unwrap();
        let address = format!("http://{}", server.addresses().await[0]);
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        Self {
            dir,
            core,
            auth,
            admin,
            address,
            server: Some((stop, server)),
        }
    }

    async fn end(mut self) {
        self.stop().await;
        self.core.shutdown().await.unwrap();
    }

    async fn stop(&mut self) {
        let (stop, server) = self.server.take().unwrap();
        let _ = stop.send(());
        server.await.unwrap().unwrap();
    }

    fn servers_file(&self) -> PathBuf {
        self.dir.path().join("sign-ins/servers.json")
    }

    fn token(&self, scope: TokenScope) -> String {
        let request = CreateTokenRequest {
            name: "tests".into(),
            scope,
            purpose: apitorrent_auth::TokenPurpose::Api,
            expires_in_days: None,
        };
        let meta = ClientMeta::default();
        let made = self.auth.create_token(&self.admin, &request, &meta);
        made.unwrap().token
    }

    fn command(&self, line: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_apitorrent"));
        c.args(line.split_whitespace())
            .env_clear()
            .env("APITORRENT_SERVERS_FILE", self.servers_file())
            // Whatever language the system is in.
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Windows can't open sockets without it.
        if let Some(root) = std::env::var_os("SystemRoot") {
            c.env("SystemRoot", root);
        }
        c
    }

    /// Run `apitorrent <line>` with `input` piped in.
    async fn run_with(&self, line: &str, input: &[u8]) -> Ran {
        Self::ran(self.command(line), input).await
    }

    /// Run it for someone whose terminal is in German.
    async fn run_in_german(&self, line: &str) -> Ran {
        let mut c = self.command(line);
        c.env("LC_ALL", "de_DE.UTF-8");
        Self::ran(c, b"").await
    }

    async fn ran(mut command: Command, input: &[u8]) -> Ran {
        let mut child = command.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let ran = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap());
        let ran = ran.await.unwrap();
        Ran {
            code: ran.status.code().unwrap(),
            out: String::from_utf8(ran.stdout).unwrap(),
            err: String::from_utf8(ran.stderr).unwrap(),
        }
    }

    async fn run(&self, line: &str) -> Ran {
        self.run_with(line, b"").await
    }

    async fn sign_in(&self) {
        let line = format!("login {} --name here --token", self.address);
        let token = self.token(TokenScope::Full);
        let r = self.run_with(&line, token.as_bytes()).await;
        assert_eq!(r.done(), "Signed in to here as sam.\n");
        assert!(!r.out.contains(&token) && !r.err.contains(&token));
    }

    /// Sign in as `name` by approving it in the browser. `account` lets it manage the account too.
    async fn approved(&self, name: &str, account: bool) {
        let line = format!("login {} --name {name}", self.address);
        let mut child = self.command(&line).spawn().unwrap();
        drop(child.stdin.take());
        let mut err = BufReader::new(child.stderr.take().unwrap());
        // The address of the page has the code to approve.
        let (code, mut err) = tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            loop {
                line.clear();
                assert_ne!(err.read_line(&mut line).unwrap(), 0, "no code");
                if let Some((_, code)) = line.trim().split_once("/pair#code=") {
                    return (code.to_owned(), err);
                }
            }
        })
        .await
        .unwrap();
        let approve = ApproveDeviceRequest {
            user_code: code,
            scope: TokenScope::Full,
            account,
        };
        let meta = ClientMeta::default();
        self.auth
            .approve_device_request(&self.admin, DEFAULT_SPACE, &approve, &meta)
            .unwrap();
        let ended = tokio::task::spawn_blocking(move || {
            let mut rest = String::new();
            err.read_to_string(&mut rest).unwrap();
            child.wait().unwrap()
        });
        assert!(ended.await.unwrap().success());
    }
}

/// A `.torrent` file for a file called `name`.
fn torrent_file(dir: &Path, name: &str) -> PathBuf {
    let data = format!("what is in {name}").into_bytes();
    let t = TorrentBuilder::new(name, Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data))
        .build()
        .unwrap();
    let path = dir.join(format!("{name}.torrent"));
    std::fs::write(&path, t).unwrap();
    path
}

/// Wait until a torrent's state is `wanted`.
async fn settled(f: &Fixture, id: &str, wanted: &str) {
    let mut last = Value::Null;
    for _ in 0..100 {
        let t = f.run(&format!("show {id} --json")).await.json();
        if t["summary"]["state"] == wanted {
            return;
        }
        last = t;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("never {wanted}: {last}");
}

#[tokio::test(flavor = "multi_thread")]
async fn torrents_from_adding_to_removing() {
    let f = Fixture::new().await;
    f.sign_in().await;
    assert_eq!(f.run("list").await.done(), "No downloads.\n");

    // A file, a magnet link, and a file from standard input.
    let one = torrent_file(f.dir.path(), "one.bin");
    let line = format!("add {} --paused --label iso --tag a --json", one.display());
    let added = f.run(&line).await.json();
    let id = added["added"][0]["id"].as_str().unwrap().to_owned();
    let magnet = format!(
        "magnet:?xt=urn:btih:{}&tr=https://t.example/SECRET/announce",
        "ab".repeat(20)
    );
    let r = f.run_with("add - --paused --json", magnet.as_bytes()).await;
    assert!(!r.out.contains("SECRET") && !r.err.contains("SECRET"));
    let linked = r.json()["added"][0]["id"].as_str().unwrap().to_owned();
    let two = std::fs::read(torrent_file(f.dir.path(), "two.bin")).unwrap();
    let r = f.run_with("add - --paused", &two).await;
    assert!(r.done().ends_with("  two.bin\n"), "{}", r.out);

    // Adding it again fails, and says which.
    let r = f.run(&format!("add {}", one.display())).await;
    assert_eq!((r.code, r.out.as_str()), (1, ""));
    assert!(r.err.contains("one.bin.torrent: "), "{}", r.err);

    let r = f.run("list --label iso").await;
    assert!(r.done().contains("one.bin") && r.out.contains(&id[..8]));
    assert!(!r.out.contains("two.bin"), "{}", r.out);
    let all = f.run("list --json").await.json();
    assert_eq!(all.as_array().unwrap().len(), 3);

    // Ids go from one command to the next.
    let ids = f.run("list --label iso --ids").await;
    assert_eq!(ids.done(), format!("{id}\n"));
    let r = f.run_with("start -", ids.out.as_bytes()).await;
    assert_eq!(r.done(), "Started one.bin\n");
    settled(&f, &id, "downloading").await;
    // It has no tracker to announce to: the server says so.
    let r = f.run("announce one.bin").await;
    assert_eq!(r.code, 1);
    assert!(r.err.contains("one.bin: ") && r.err.contains("no trackers"));
    f.run("recheck one.bin").await.done();
    assert_eq!(f.run("stop one.bin").await.done(), "Stopped one.bin\n");
    settled(&f, &id, "paused").await;

    f.run("label one.bin two.bin --set films").await.done();
    f.run("tag one.bin --add x,y --remove a").await.done();
    f.run("limits one.bin --down 500K --slots 4").await.done();
    let t = f.run(&format!("show {} --json", &id[..8])).await.json();
    assert_eq!(t["summary"]["label"], "films");
    assert_eq!(t["summary"]["tags"], json!(["x", "y"]));
    assert_eq!(t["limits"]["downloadRate"], 500 * 1024);
    assert_eq!(t["limits"]["uploadSlots"], 4);
    assert!(f.run("show one.bin --peers").await.done().contains("films"));
    f.run("label two.bin --clear").await.done();
    let r = f.run("list --label films").await;
    assert!(r.done().contains("one.bin") && !r.out.contains("two.bin"));

    let to = f.dir.path().join("downloads").join("elsewhere");
    let line = format!("move one.bin --to {}", to.display());
    f.run(&line).await.done();
    settled(&f, &id, "paused").await;
    let t = f.run("show one.bin --json").await.json();
    assert_eq!(Path::new(t["summary"]["savePath"].as_str().unwrap()), to);

    // Deleting files needs a person, or --yes.
    let r = f.run("remove one.bin --delete-files").await;
    assert_eq!(r.code, 2, "{}", r.err);
    f.run("remove one.bin --delete-files --yes").await.done();
    f.run("remove two.bin --trash").await.done();
    f.run(&format!("remove {linked}")).await.done();
    assert_eq!(f.run("list --json").await.json(), json!([]));
    f.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_is_answered_in_their_language() {
    let f = Fixture::new().await;
    f.sign_in().await;
    let one = torrent_file(f.dir.path(), "one.bin");
    let line = format!("add {} --paused --label iso", one.display());
    f.run(&line).await.done();

    // What the command says itself, in the table and the line below it.
    let r = f.run_in_german("list").await;
    assert!(r.done().contains("GRÖSSE"), "{}", r.out);
    assert!(
        r.out.contains("Pausiert") && !r.out.contains("Paused"),
        "{}",
        r.out
    );
    // What the server says. It has no tracker to announce to.
    let (theirs, english) = (
        f.run_in_german("announce one.bin").await,
        f.run("announce one.bin").await,
    );
    assert_eq!((theirs.code, english.code), (1, 1));
    assert!(theirs.err.starts_with("one.bin: "), "{}", theirs.err);
    assert_ne!(theirs.err, english.err);
    // The help, and what is wrong with a command line.
    let r = f.run_in_german("list --help").await;
    assert!(
        r.done().contains("--sort") && !r.out.contains("Usage"),
        "{}",
        r.out
    );
    let r = f.run_in_german("lisst").await;
    assert_eq!(r.code, 2);
    assert!(
        r.err.contains("lisst") && !r.err.contains("error"),
        "{}",
        r.err
    );

    // A script gets the same everywhere.
    for line in ["list --json", "show one.bin --json", "limits --json"] {
        let theirs = f.run_in_german(line).await.json();
        assert_eq!(theirs, f.run(line).await.json(), "{line}");
    }
    for line in ["announce one.bin --json", "stop nothing --json"] {
        let (theirs, english) = (f.run_in_german(line).await, f.run(line).await);
        assert_eq!((theirs.code, theirs.err), (english.code, english.err));
    }
    f.end().await;
}

/// What a player gets at `url`: the status, and the file.
fn get(url: &str) -> (u16, Vec<u8>) {
    let (host, path) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let mut s = std::net::TcpStream::connect(host).unwrap();
    write!(
        s,
        "GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = Vec::new();
    s.read_to_end(&mut answer).unwrap();
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let status = std::str::from_utf8(&answer[9..12])
        .unwrap()
        .parse()
        .unwrap();
    (status, answer.split_off(end + 4))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_one_file() {
    let f = Fixture::new().await;
    f.sign_in().await;
    let pack = TorrentBuilder::new("pack", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&["one.mkv"], b"first".to_vec()))
        .file(FileSource::from_bytes(&["two.mkv"], b"second".to_vec()))
        .build()
        .unwrap();
    std::fs::create_dir_all(f.dir.path().join("downloads/pack")).unwrap();
    std::fs::write(f.dir.path().join("downloads/pack/one.mkv"), "first").unwrap();
    std::fs::write(f.dir.path().join("downloads/pack/two.mkv"), "second").unwrap();
    let file = f.dir.path().join("pack.torrent");
    std::fs::write(&file, pack).unwrap();
    f.run(&format!("add {}", file.display())).await.done();
    let id = f.run("list --ids").await.done().trim().to_owned();
    settled(&f, &id, "seeding").await;

    let which = f.run("link pack").await;
    assert_eq!(which.code, 3);
    assert!(which.err.contains("two.mkv"), "{}", which.err);
    assert_eq!(f.run("link pack --file three").await.code, 3);
    assert_eq!(f.run("link pack --file two --hours 0").await.code, 2);

    let made = f.run("link pack --file TWO --hours 2").await;
    // Only the link, for a player to be given.
    let url = made.done().trim_end().to_owned();
    assert!(
        url.starts_with(&f.address) && url.ends_with("/two.mkv"),
        "{url}"
    );
    assert!(made.err.contains("two.mkv"), "{}", made.err);
    let (status, body) = get(&url);
    assert_eq!((status, &body[..]), (200, &b"second"[..]));

    let made = f.run("--json link pack --file one.mkv").await.json();
    assert_eq!(made["link"]["file"], 0);
    f.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_servers_limits_and_figures() {
    let f = Fixture::new().await;
    f.sign_in().await;
    let before = f.run("limits --json").await.json();
    assert_eq!(before["downloadRate"], 0);
    let mut settings = f.core.settings();
    let r = f.run("limits --down 2M --alternative on --json").await;
    let r = r.json();
    assert_eq!(r["downloadRate"], 2 << 20);
    assert_eq!(r["altSpeeds"]["on"], true);
    // Nothing but the limit changed.
    settings.download_rate = 2 << 20;
    assert_eq!(f.core.settings(), settings);

    let r = f.run("stats --json").await.json();
    assert_eq!(r["torrents"], 0);
    assert!(f.run("stats").await.done().contains("Speed limits"));
    f.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_codes_say_what_went_wrong() {
    let mut f = Fixture::new().await;
    // Nothing to go on: say how to sign in.
    let r = f.run("list").await;
    assert!(r.err.contains("apitorrent login"), "{}", r.err);
    assert_eq!((r.code, r.out.as_str()), (4, ""));
    f.sign_in().await;
    assert_eq!(f.run("stop nothing").await.code, 3);
    assert_eq!(f.run("stop").await.code, 2);
    assert_eq!(f.run("--server elsewhere list").await.code, 4);

    // A token in a file, for a script.
    let file = f.dir.path().join("token");
    let with = |line: &str| {
        let (server, file) = (&f.address, file.display());
        format!("--server {server} --token-file {file} {line}")
    };
    let read_only = f.token(TokenScope::Read) + "\n";
    std::fs::write(&file, &read_only).unwrap();
    assert_eq!(f.run(&with("list")).await.done(), "No downloads.\n");
    // One that may only read can't change anything.
    let r = f.run(&with("limits --down 1M")).await;
    assert_eq!(r.code, 4, "{}", r.err);
    std::fs::write(&file, "apt_wrong").unwrap();
    let r = f.run(&with("list")).await;
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(!r.err.contains("apt_wrong"));

    f.stop().await;
    let r = f.run("list").await;
    assert_eq!(r.code, 5, "{}", r.err);
    f.core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_approved_in_the_browser_until_it_signs_out() {
    let f = Fixture::new().await;
    f.approved("home", false).await;

    assert_eq!(f.auth.list_devices(&f.admin).unwrap().len(), 1);
    let saved = std::fs::read_to_string(f.servers_file()).unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    let secret = saved["servers"]["home"]["token"].as_str().unwrap();
    let servers = f.run("servers --json").await;
    assert_eq!(servers.json()[0]["name"], "home");
    assert!(!servers.out.contains(secret));
    f.run("list").await.done();

    assert_eq!(f.run("logout").await.done(), "Signed out of home.\n");
    assert_eq!(f.auth.list_devices(&f.admin).unwrap().len(), 0);
    assert_eq!(f.run("list").await.code, 4);
    f.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn api_tokens_from_making_to_revoking() {
    let f = Fixture::new().await;
    // A computer that may not manage the account says how it could.
    f.approved("plain", false).await;
    for line in ["list", "create den", "roll den", "revoke den"] {
        let r = f.run(&format!("tokens {line} --server plain")).await;
        assert_eq!(r.code, 4, "{line}: {}", r.err);
        assert!(r.err.contains("manage your account"), "{}", r.err);
    }
    f.run("logout plain").await.done();

    f.approved("home", true).await;
    assert_eq!(f.run("tokens list").await.done(), "No API tokens.\n");
    let r = f.run("tokens create den --for media --full").await;
    assert_eq!(r.code, 2, "{}", r.err);
    let made = f.run("tokens create den --for media --days 30").await;
    let first = made.done().trim().to_owned();
    // Only the token is on standard output, for a script.
    assert!(first.starts_with("apt_") && !first.contains(char::is_whitespace));
    assert!(made.err.contains("den") && !made.err.contains(&first));
    assert!(f.auth.authenticate_token(&first).unwrap().is_some());

    let list = f.run("tokens ls").await;
    let list = list.done();
    assert!(list.contains("den") && list.contains("media") && list.contains(&first[..10]));
    assert!(!list.contains(&first));

    let second = f.run("tokens roll den").await.done().trim().to_owned();
    assert_ne!(first, second);
    assert!(f.auth.authenticate_token(&first).unwrap().is_none());
    assert!(f.auth.authenticate_token(&second).unwrap().is_some());

    let r = f.run(&format!("tokens revoke {}", &second[..10])).await;
    assert_eq!(r.done(), "Revoked den.\n");
    assert!(f.auth.authenticate_token(&second).unwrap().is_none());
    assert_eq!(f.run("tokens revoke den").await.code, 3);
    f.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_one_use_token_from_the_servers_console() {
    let f = Fixture::new().await;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let now = i64::try_from(now.as_millis()).unwrap();
    let db = f.dir.path().join("data/auth.db");
    let made = apitorrent_auth::create_registration_token(&db, Some("sam"), now).unwrap();
    let line = format!("login {} --token", f.address);
    let r = f.run_with(&line, made.token.as_bytes()).await;
    assert_eq!(r.done(), "Signed in to 127.0.0.1 as sam.\n");
    f.run("list").await.done();
    // It worked once.
    let r = f.run_with(&line, made.token.as_bytes()).await;
    assert_ne!(r.code, 0);
    f.end().await;
}

#[test]
fn completions_need_no_server() {
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let mut c = Command::new(env!("CARGO_BIN_EXE_apitorrent"));
        let r = c.args(["completions", shell]).output().unwrap();
        assert!(r.status.success());
        let script = String::from_utf8(r.stdout).unwrap();
        assert!(script.contains("delete-files"), "{shell}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assistant_through_standard_input() {
    let f = Fixture::new().await;
    f.sign_in().await;
    let hello = json!({
        "jsonrpc": "2.0", "id": "a", "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" },
        },
    });
    let list = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "list_torrents", "arguments": {} },
    });
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let input = format!("{hello}\n{ready}\n\n{list}\nnot json\n");
    let answers = |r: &Ran| -> Vec<Value> {
        assert_eq!(r.code, 0, "{}", r.err);
        let lines = r.out.lines().map(serde_json::from_str);
        lines.collect::<Result<_, _>>().unwrap()
    };
    let to = |answers: &[Value], id: Value| -> Value {
        let mut found = answers.iter().filter(|a| a["id"] == id);
        let one = found.next().unwrap_or_else(|| panic!("{answers:?}"));
        assert!(found.next().is_none(), "{answers:?}");
        one.clone()
    };

    // Off, as it is at first: the assistant is told why, and what isn't a request isn't answered.
    let r = f.run_with("mcp", input.as_bytes()).await;
    let got = answers(&r);
    assert_eq!(got.len(), 3, "{got:?}");
    let why = to(&got, json!(2))["error"]["message"].clone();
    assert!(why.as_str().unwrap().contains("is off"), "{why}");

    let mut settings = f.core.settings();
    settings.mcp.enabled = true;
    f.core.set_settings(settings).await.unwrap();
    let got = answers(&f.run_with("mcp", input.as_bytes()).await);
    assert_eq!(got.len(), 3, "{got:?}");
    let hello = to(&got, json!("a"));
    assert_eq!(hello["result"]["serverInfo"]["name"], "apitorrent");
    let list = to(&got, json!(2));
    assert_eq!(list["result"]["structuredContent"]["total"], 0, "{list}");
    assert_eq!(to(&got, Value::Null)["error"]["code"], -32700);
    f.end().await;
}
