//! `login`, `logout`, and `servers`.

use std::io::{self, IsTerminal as _, Write as _};
use std::time::Duration;

use apitorrent_client::{Remote, SpkiHash, Token, Trust, probe};
use apitorrent_types::auth::{
    AuthStatus, DevicePollRequest, DevicePollResponse, DeviceRegistration, DeviceRequestStart,
    DeviceRequestStarted,
};
use serde_json::json;

use crate::api::Api;
use crate::args::{Global, Login, Logout, Servers as ServersArgs};
use crate::output::{self, Column, Output, text};
use crate::problem::{Problem, Result};
use crate::servers::{self, Server, Servers};

/// How API tokens begin; anything else is a one-use token from the server's console.
const API_TOKEN: &str = "apt_";

pub(crate) async fn login(args: &Login, global: &Global, out: Output) -> Result<()> {
    let path = servers::file(global)?;
    let mut known = Servers::load(&path)?;
    let before = known.find(Some(&args.server)).ok();
    let before = before.map(|(name, s)| (name.to_owned(), s.clone()));
    let url = match &before {
        Some((_, s)) => s.url.clone(),
        None if servers::address(&args.server).is_some() => args.server.clone(),
        None => {
            return Err(Problem::Usage(say!(
                "{name} isn't a server you signed in to before, nor an address such as \
                 https://torrents.example.com",
                name = args.server
            )));
        }
    };
    let trust = trust(args, &url, before.as_ref().map(|(_, s)| &s.trust)).await?;
    let api = Api::new(Remote::new(&url, &trust, None)?, None)?;
    let (token, device) = if args.token {
        with_token(args, &api, &trust).await?
    } else {
        in_the_browser(&api, &url, &trust).await?
    };

    let signed_in = Api::new(
        Remote::new(&url, &trust, Some(Token::new(token.as_str())))?,
        None,
    )?;
    let status: AuthStatus = signed_in.get("/auth/status").await?;
    let user = match status.user {
        Some(u) => u.name,
        None => return Err(Problem::SignIn(say!("the server doesn't take this token"))),
    };
    let name = args
        .name
        .clone()
        .or(before.map(|(name, _)| name))
        .unwrap_or_else(|| free_name(&known, &url));
    let server = Server {
        url,
        trust,
        token,
        device,
    };
    known.servers.insert(name.clone(), server);
    known.default.get_or_insert_with(|| name.clone());
    known.save(&path)?;
    out.show(&json!({ "name": name, "user": user }), || {
        say!("Signed in to {name} as {user}.", name, user) + "\n"
    })
}

/// The address's host, numbered when another server has that name already.
fn free_name(known: &Servers, url: &str) -> String {
    let host = servers::address(url)
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "server".to_owned());
    let numbered = (2..).map(|n| format!("{host}-{n}"));
    std::iter::once(host.clone())
        .chain(numbered)
        .find(|n| !known.servers.contains_key(n))
        .unwrap_or(host)
}

/// How to know that the server is the right one. A certificate this computer trusts is enough;
/// for one it doesn't, the person compares the key's code with what the server shows.
async fn trust(args: &Login, url: &str, before: Option<&Trust>) -> Result<Trust> {
    if let Some(ca) = &args.ca {
        let ca_pem = std::fs::read_to_string(ca).map_err(|e| servers::at(ca, &e))?;
        return accepted(url, Trust::PrivateCa { ca_pem }).await;
    }
    if let (Some(before), None) = (before, &args.key) {
        return accepted(url, before.clone()).await;
    }
    let seen = probe(url, &Trust::Os).await?;
    let Some(spki_sha256) = seen.presented else {
        // Plain HTTP, to this computer.
        return Ok(Trust::Os);
    };
    if let Some(code) = &args.key {
        return if spki_sha256.matches_code(code) {
            Ok(Trust::Pinned { spki_sha256 })
        } else {
            Err(Problem::Unreachable(say!(
                "this isn't the server you mean: its key's code is {seen}, not {code}",
                seen = spki_sha256.to_string(),
                code
            )))
        };
    }
    let Err(why) = seen.verdict else {
        return Ok(Trust::Os);
    };
    compare(&spki_sha256, &text(&why))?;
    Ok(Trust::Pinned { spki_sha256 })
}

async fn accepted(url: &str, trust: Trust) -> Result<Trust> {
    match probe(url, &trust).await?.verdict {
        Ok(()) => Ok(trust),
        Err(why) => Err(Problem::Unreachable(text(&why))),
    }
}

fn compare(key: &SpkiHash, why: &str) -> Result<()> {
    if !io::stdin().is_terminal() {
        return Err(Problem::Unreachable(say!(
            "this computer doesn't trust the server's certificate ({why}). Trust its key \
             with --key CODE, the code it prints when it starts, or its certificate authority \
             with --ca FILE",
            why
        )));
    }
    eprintln!(
        "{}\n{}\n\n   {key}\n",
        say!(
            "This computer doesn't trust the server's certificate ({why}).",
            why
        ),
        say!(
            "With its own certificate, a server prints its key's code when it starts. Here it is:"
        )
    );
    if confirm(&say!("Does the server show the same code?"))? {
        Ok(())
    } else {
        Err(Problem::Unreachable(say!("not signed in")))
    }
}

/// Ask a person at the terminal; no is the default.
pub(crate) fn confirm(question: &str) -> Result<bool> {
    let failed = |e: io::Error| Problem::Failed(say!("couldn't ask"; e));
    // The first letter is the one for yes; the capital one is what Enter means.
    let letters = say!("[y/N]");
    eprint!("{question} {letters} ");
    io::stderr().flush().map_err(failed)?;
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(failed)?;
    Ok(means_yes(&line, &letters))
}

/// `y` and `yes` are understood in every language.
fn means_yes(answer: &str, letters: &str) -> bool {
    let answer = answer.trim().to_lowercase();
    let letter = letters.trim_start_matches('[').chars().next();
    answer == "y"
        || answer == "yes"
        || answer == say!("yes").to_lowercase()
        // `sí` on a keyboard without the accent.
        || answer == say!("yes").to_lowercase().replace('í', "i")
        || letter.is_some_and(|l| answer == l.to_lowercase().to_string())
}

type SignedIn = (String, Option<String>);

/// Sign in with a token from the terminal, which doesn't show it, or from a pipe.
async fn with_token(args: &Login, api: &Api, trust: &Trust) -> Result<SignedIn> {
    let failed = |e: io::Error| Problem::Failed(say!("couldn't read the token"; e));
    let token = if io::stdin().is_terminal() {
        let ask = output::labeled(say!("Token (it isn't shown)")) + " ";
        rpassword::prompt_password(ask).map_err(failed)?
    } else {
        let mut line = String::new();
        io::stdin().read_line(&mut line).map_err(failed)?;
        line
    };
    let token = token.trim().to_owned();
    if token.is_empty() {
        return Err(Problem::Usage(say!("no token was given")));
    }
    if token.starts_with(API_TOKEN) {
        return Ok((token, None));
    }
    let registration = DeviceRegistration {
        token,
        username: args.first_admin.clone(),
        display_name: None,
    };
    let started = ask(api, trust, Some(registration)).await?;
    wait(api, &started).await
}

/// Ask to become a device of whoever approves it in the web UI.
async fn in_the_browser(api: &Api, url: &str, trust: &Trust) -> Result<SignedIn> {
    let started = ask(api, trust, None).await?;
    let page = servers::address(url)
        .and_then(|u| u.join("pair").ok())
        .map(|mut u| {
            u.set_fragment(Some(&format!("code={}", started.user_code)));
            u.to_string()
        })
        .unwrap_or_default();
    eprintln!(
        "{}\n\n   {page}\n\n{}",
        say!("Open this page in a browser where you are signed in, and approve this computer:"),
        say!(
            "It must show the code {code}. Waiting…",
            code = started.user_code
        )
    );
    wait(api, &started).await
}

async fn ask(
    api: &Api,
    trust: &Trust,
    registration: Option<DeviceRegistration>,
) -> Result<DeviceRequestStarted> {
    let request = DeviceRequestStart {
        name: this_computer(),
        platform: format!(
            "apitorrent {} (command line) on {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS
        ),
        server_key: match trust {
            Trust::Pinned { spki_sha256 } => Some(spki_sha256.to_hex()),
            _ => None,
        },
        registration,
    };
    api.ask("POST", "/auth/devices/requests", &request).await
}

async fn wait(api: &Api, started: &DeviceRequestStarted) -> Result<SignedIn> {
    let poll = DevicePollRequest {
        poll_secret: started.poll_secret.clone(),
    };
    let pause = Duration::from_secs(started.interval_secs.max(1).into());
    loop {
        match api.ask("POST", "/auth/devices/poll", &poll).await? {
            DevicePollResponse::Approved { credential, device } => {
                return Ok((credential, Some(device.id)));
            }
            DevicePollResponse::Pending => tokio::time::sleep(pause).await,
            DevicePollResponse::Denied => {
                return Err(Problem::SignIn(say!("this computer was refused")));
            }
            DevicePollResponse::Expired => {
                return Err(Problem::SignIn(say!(
                    "nobody approved it in time: sign in again"
                )));
            }
        }
    }
}

/// What the server's list of devices calls this computer.
fn this_computer() -> String {
    #[cfg(unix)]
    let name = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    device_name(&name)
}

/// As the server takes it: at most 64 characters, none of them control characters. A computer's
/// full name can be longer.
fn device_name(computer: &str) -> String {
    let name: String = computer.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(64).collect();
    if name.is_empty() {
        say!("A computer")
    } else {
        name.trim_end().to_owned()
    }
}

pub(crate) async fn logout(args: &Logout, global: &Global, out: Output) -> Result<()> {
    let path = servers::file(global)?;
    let mut known = Servers::load(&path)?;
    let wanted = args.name.as_deref().or(global.server.as_deref());
    let (name, server) = known.find(wanted)?;
    let (name, server) = (name.to_owned(), server.clone());

    // Forgotten here whatever the server says: that is what matters on this computer.
    known.servers.remove(&name);
    if known.default.as_ref() == Some(&name) {
        // With one left there is nothing to choose.
        known.default = match known.servers.len() {
            1 => known.servers.keys().next().cloned(),
            _ => None,
        };
    }
    known.save(&path)?;

    let Some(device) = &server.device else {
        return out.show(&json!({ "name": name }), || {
            say!(
                "Signed out of {name}. The API token still works: revoke it in the web UI, under \
                 Account → API tokens.",
                name
            ) + "\n"
        });
    };
    let token = Token::new(server.token.as_str());
    let api = Api::new(Remote::new(&server.url, &server.trust, Some(token))?, None)?;
    match api.call("DELETE", &format!("/auth/devices/{device}")).await {
        // It was removed there already.
        Ok(()) | Err(Problem::SignIn(_) | Problem::NotFound(_)) => {}
        Err(e) => {
            return Err(Problem::Failed(say!(
                "signed out of {name} here, but couldn't tell the server ({why}): remove this \
                 computer in its web UI, under Account → Paired devices",
                name,
                why = e.to_string()
            )));
        }
    }
    out.show(&json!({ "name": name }), || {
        say!("Signed out of {name}.", name) + "\n"
    })
}

pub(crate) fn servers(args: &ServersArgs, global: &Global, out: Output) -> Result<()> {
    let path = servers::file(global)?;
    let mut known = Servers::load(&path)?;
    if let Some(wanted) = &args.default {
        let name = known.find(Some(wanted))?.0.to_owned();
        known.default = Some(name);
        known.save(&path)?;
    }
    let is_default = |name: &String| known.default.as_ref() == Some(name);
    // Never the tokens.
    let list: Vec<_> = known
        .servers
        .iter()
        .map(|(name, s)| json!({ "name": name, "url": s.url, "default": is_default(name) }))
        .collect();
    out.show(&list, || {
        if known.servers.is_empty() {
            return say!(
                "Not signed in to any server. Sign in with: {command}",
                command = "apitorrent login ADDRESS"
            ) + "\n";
        }
        let rows: Vec<Vec<String>> = known
            .servers
            .iter()
            .map(|(name, s)| {
                let default = if is_default(name) {
                    say!("default")
                } else {
                    String::new()
                };
                vec![name.clone(), s.url.clone(), default]
            })
            .collect();
        let columns = [
            Column::Left(say!("NAME")),
            Column::Left(say!("ADDRESS")),
            Column::Left(String::new()),
        ];
        output::table(&columns, &rows, None)
    })
}

#[cfg(test)]
mod tests {
    use apitorrent_text::{Language, with_language};

    use super::{device_name, means_yes};

    #[test]
    fn yes_in_any_language() {
        let yes =
            |language, answer: &str| with_language(language, || means_yes(answer, &say!("[y/N]")));
        for l in Language::ALL {
            assert!(yes(Some(l), "y\n") && yes(Some(l), "YES\r\n"), "{l:?}");
            assert!(!yes(Some(l), "\n") && !yes(Some(l), "n\n") && !yes(Some(l), "no\n"));
        }
        assert!(yes(Some(Language::German), "J\n") && yes(Some(Language::German), "ja\n"));
        assert!(yes(Some(Language::Russian), "Д\n") && yes(Some(Language::French), "oui\n"));
        assert!(yes(Some(Language::Spanish), "sí\n") && yes(Some(Language::Spanish), "si\n"));
        assert!(!yes(None, "j\n"));
    }

    #[test]
    fn a_computers_name_is_one_the_server_takes() {
        assert_eq!(device_name("nas.lan"), "nas.lan");
        assert_eq!(device_name(" a\u{7}b\n"), "ab");
        assert_eq!(device_name(" \n"), "A computer");
        assert_eq!(device_name(&"é".repeat(90)), "é".repeat(64));
    }
}
