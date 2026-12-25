//! Requests to the server.

use apitorrent_client::{RawResponse, Remote};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::problem::{Problem, Result};

#[derive(Debug, Clone)]
pub(crate) struct Api {
    remote: Remote,
    space: Option<String>,
    /// `/api/v1`, or `/s/<space>/api/v1`.
    prefix: String,
}

impl Api {
    pub(crate) fn new(remote: Remote, space: Option<&str>) -> Result<Self> {
        let prefix = match space {
            None => "/api/v1".to_owned(),
            Some(s) if apitorrent_types::spaces::valid_slug(s) => format!("/s/{s}/api/v1"),
            Some(name) => {
                return Err(Problem::Usage(say!(
                    "not a space's short name: {name}",
                    name
                )));
            }
        };
        Ok(Self {
            remote: remote.for_reader(),
            space: space.map(str::to_owned),
            prefix,
        })
    }

    /// Pass a message of the Model Context Protocol on. The answer comes whatever its status.
    pub(crate) async fn mcp(
        &self,
        headers: &[(&str, &str)],
        message: Vec<u8>,
    ) -> Result<RawResponse> {
        let space = self.space.as_deref();
        Ok(self.remote.mcp(space, headers, message).await?)
    }

    async fn send(&self, method: &str, path: &str, body: Option<Vec<u8>>) -> Result<Vec<u8>> {
        let path = format!("{}{path}", self.prefix);
        let kind = body.is_some().then_some("application/json");
        let r = self.remote.request(method, &path, body, kind).await?;
        if (200..300).contains(&r.status) {
            Ok(r.body)
        } else {
            Err(Problem::from_answer(r.status, &r.body))
        }
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        parse(&self.send("GET", path, None).await?)
    }

    /// Send `body`, and read the answer.
    pub(crate) async fn ask<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T> {
        parse(&self.send(method, path, Some(json(body)?)).await?)
    }

    /// Send `body` where there is nothing to answer.
    pub(crate) async fn tell(&self, method: &str, path: &str, body: &impl Serialize) -> Result<()> {
        self.send(method, path, Some(json(body)?)).await.map(drop)
    }

    /// A request without a body or an answer.
    pub(crate) async fn call(&self, method: &str, path: &str) -> Result<()> {
        self.send(method, path, None).await.map(drop)
    }
}

fn json(body: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(body)
        .map_err(|e| Problem::Failed(say!("couldn't write JSON"; e.to_string())))
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|e| {
        Problem::Failed(say!(
            "the server's answer isn't what this version knows. Is one of them much older?";
            e.to_string()
        ))
    })
}
