//! `apitorrent tokens`: the API tokens of whoever is signed in.

use apitorrent_types::auth::{
    ApiTokenInfo, CreateTokenRequest, CreatedToken, TokenPurpose, TokenScope,
};

use crate::api::Api;
use crate::args::{CreateToken, TokenFor, Tokens};
use crate::output::{Column, Output, clean, date, table, width};
use crate::problem::{Problem, Result};

pub(crate) async fn run(api: &Api, command: &Tokens, out: Output) -> Result<()> {
    match command {
        Tokens::List => list(api, out).await,
        Tokens::Create(a) => create(api, a, out).await,
        Tokens::Roll(a) => {
            let token = find(api, &a.token).await?;
            let path = format!("/auth/tokens/{}/roll", token.id);
            handed_out(&api.ask("POST", &path, &()).await?, out)
        }
        Tokens::Revoke(a) => {
            let token = find(api, &a.token).await?;
            let path = format!("/auth/tokens/{}", token.id);
            api.call("DELETE", &path).await?;
            out.show(&token, || {
                say!("Revoked {name}.", name = clean(&token.name)) + "\n"
            })
        }
    }
}

async fn list(api: &Api, out: Output) -> Result<()> {
    let tokens: Vec<ApiTokenInfo> = api.get("/auth/tokens").await?;
    out.show(&tokens, || {
        if tokens.is_empty() {
            return say!("No API tokens.") + "\n";
        }
        let columns = [
            Column::Shrinks(say!("NAME")),
            Column::Left(say!("FOR")),
            Column::Left(say!("ACCESS")),
            Column::Left(say!("STARTS WITH")),
            Column::Left(say!("CREATED")),
            Column::Left(say!("EXPIRES")),
            Column::Left(say!("LAST USED")),
        ];
        let never = || say!("never");
        let rows: Vec<Vec<String>> = tokens
            .iter()
            .map(|t| {
                vec![
                    t.name.clone(),
                    match t.purpose {
                        TokenPurpose::Api => say!("scripts"),
                        TokenPurpose::Assistant => say!("assistant"),
                        TokenPurpose::Media => say!("media"),
                    },
                    match t.scope {
                        TokenScope::Read => say!("read only"),
                        TokenScope::Full => say!("full"),
                    },
                    t.prefix.clone(),
                    date(t.created_at),
                    t.expires_at.map_or_else(never, date),
                    t.last_used_at.map_or_else(never, date),
                ]
            })
            .collect();
        table(&columns, &rows, width())
    })
}

async fn create(api: &Api, args: &CreateToken, out: Output) -> Result<()> {
    let purpose = match args.purpose {
        TokenFor::Scripts => TokenPurpose::Api,
        TokenFor::Assistant => TokenPurpose::Assistant,
        TokenFor::Media => TokenPurpose::Media,
    };
    if args.full && purpose == TokenPurpose::Media {
        return Err(Problem::Usage(say!(
            "a token for shared media can only read: leave out --full"
        )));
    }
    let request = CreateTokenRequest {
        name: args.name.clone(),
        scope: if args.full {
            TokenScope::Full
        } else {
            TokenScope::Read
        },
        purpose,
        expires_in_days: args.days,
    };
    handed_out(&api.ask("POST", "/auth/tokens", &request).await?, out)
}

/// The secret alone goes to standard output, so that a script or a file can be given it as it is.
fn handed_out(made: &CreatedToken, out: Output) -> Result<()> {
    if !out.json {
        eprintln!(
            "{}",
            say!(
                "The token for {name}. It won't be shown again:",
                name = clean(&made.info.name)
            )
        );
    }
    out.show(made, || format!("{}\n", made.token))
}

async fn find(api: &Api, wanted: &str) -> Result<ApiTokenInfo> {
    pick(api.get("/auth/tokens").await?, wanted)
}

/// The token that `wanted` means: by its id, its name, or how it starts. The whole token does too.
fn pick(all: Vec<ApiTokenInfo>, wanted: &str) -> Result<ApiTokenInfo> {
    let mut found: Vec<ApiTokenInfo> = all
        .into_iter()
        .filter(|t| t.id == wanted || t.name == wanted || wanted.starts_with(&t.prefix))
        .collect();
    match found.len() {
        1 => Ok(found.remove(0)),
        // Not what was typed: it may be a secret.
        0 => Err(Problem::NotFound(say!(
            "no such token: `{command}` lists yours",
            command = "apitorrent tokens list"
        ))),
        _ => {
            let which: Vec<String> = found.iter().map(|t| format!("  {}", t.prefix)).collect();
            Err(Problem::NotFound(format!(
                "{}\n{}",
                say!("several tokens have that name. Use one of these prefixes instead:"),
                which.join("\n")
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_token_is_meant() {
        let token = |id: &str, name: &str, prefix: &str| ApiTokenInfo {
            id: id.into(),
            name: name.into(),
            scope: TokenScope::Read,
            purpose: TokenPurpose::Media,
            prefix: prefix.into(),
            created_at: 0,
            expires_at: None,
            last_used_at: None,
            space: 1,
        };
        let all = || {
            vec![
                token("1", "den", "apt_aaaaaa"),
                token("2", "attic", "apt_bbbbbb"),
                token("3", "attic", "apt_cccccc"),
            ]
        };
        for (wanted, id) in [
            ("den", "1"),
            ("2", "2"),
            ("apt_cccccc", "3"),
            ("apt_ccccccAndTheRestOfIt", "3"),
        ] {
            assert_eq!(pick(all(), wanted).unwrap().id, id, "{wanted}");
        }
        let Err(Problem::NotFound(several)) = pick(all(), "attic") else {
            panic!("which attic?");
        };
        assert!(several.contains("apt_bbbbbb") && several.contains("apt_cccccc"));
        let Err(Problem::NotFound(none)) = pick(all(), "apt_a_secret") else {
            panic!("there is none");
        };
        assert!(!none.contains("secret"), "{none}");
    }
}
