//! `apitorrent mcp`: the server's Model Context Protocol, for assistants that start a program
//! and talk to it over standard input and output.
//!
//! It only passes messages on, one line each way: what the assistant can do is the server's to
//! say. Standard output is for the protocol, so everything else goes to standard error.

use std::sync::{Arc, Mutex};

use apitorrent_client::RawResponse;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::api::Api;
use crate::problem::{Problem, Result};

/// The protocol's version, on a request that says it itself (2026-07-28 and later).
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
/// JSON-RPC: the line isn't JSON.
const PARSE_ERROR: i32 = -32700;
/// JSON-RPC: the first of the codes a server may choose. The message says what went wrong.
const SERVER_ERROR: i32 = -32000;

#[derive(Clone)]
struct Bridge {
    api: Api,
    /// The version that the server and an assistant from before 2026-07-28 agreed on.
    agreed: Arc<Mutex<Option<String>>>,
}

/// Pass messages on until standard input ends.
pub(crate) async fn serve(api: Api) -> Result<()> {
    let failed = |e: std::io::Error| Problem::Failed(format!("standard input or output: {e}"));
    let bridge = Bridge {
        api,
        agreed: Arc::default(),
    };
    let (answers, mut answered) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(answer) = answered.recv().await {
            out.write_all(format!("{answer}\n").as_bytes()).await?;
            out.flush().await?;
        }
        std::io::Result::Ok(())
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    // Each on its own: a search takes a while, and other questions needn't wait for it.
    let mut open = JoinSet::new();
    while let Some(line) = lines.next_line().await.map_err(failed)? {
        while open.try_join_next().is_some() {}
        if line.trim().is_empty() {
            continue;
        }
        let (bridge, answers) = (bridge.clone(), answers.clone());
        open.spawn(async move {
            if let Some(answer) = bridge.pass(&line).await {
                // The writer is gone when nobody reads standard output any more.
                let _ = answers.send(answer);
            }
        });
    }
    open.join_all().await;
    drop(answers);
    writer
        .await
        .map_err(|e| Problem::Failed(e.to_string()))?
        .map_err(failed)
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

impl Bridge {
    /// Send a message to the server; what comes back, if something does.
    async fn pass(&self, line: &str) -> Option<Value> {
        let message: Value = match serde_json::from_str(line) {
            Ok(m) => m,
            Err(e) => return Some(error(&Value::Null, PARSE_ERROR, &e.to_string())),
        };
        let headers = self.headers(&message);
        let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let sent = self.api.mcp(&headers, line.as_bytes().to_vec()).await;
        let problem = match sent.map(|r| answer(&r)) {
            Ok(Ok(answer)) => {
                if message["method"] == "initialize"
                    && let Some(version) = answer
                        .as_ref()
                        .and_then(|a| a["result"]["protocolVersion"].as_str())
                {
                    *self.agreed.lock().expect("not poisoned") = Some(version.to_owned());
                }
                return answer;
            }
            Ok(Err(p)) | Err(p) => p,
        };
        eprintln!("{problem}");
        // Only a request is answered. A notification has no id.
        let id = message
            .get("id")
            .filter(|_| message["method"].is_string())?;
        Some(error(id, SERVER_ERROR, &problem.to_string()))
    }

    /// What the protocol wants in the headers too.
    fn headers(&self, message: &Value) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        let params = &message["params"];
        let version = params["_meta"][VERSION]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.agreed.lock().expect("not poisoned").clone());
        if let Some(v) = version {
            out.push(("mcp-protocol-version", v));
        }
        if let Some(m) = message["method"].as_str() {
            out.push(("mcp-method", m.to_owned()));
        }
        if let Some(n) = params["name"].as_str().or(params["uri"].as_str()) {
            out.push(("mcp-name", n.to_owned()));
        }
        out
    }
}

/// The message in the server's answer. An error of the protocol is one, whatever its status.
fn answer(r: &RawResponse) -> Result<Option<Value>> {
    let body = serde_json::from_slice::<Value>(&r.body).ok();
    match body {
        Some(b) if b["jsonrpc"] == "2.0" => Ok(Some(b)),
        _ if (200..300).contains(&r.status) && r.body.is_empty() => Ok(None),
        _ => Err(Problem::from_answer(r.status, &r.body)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(status: u16, body: &str) -> RawResponse {
        RawResponse {
            status,
            content_type: None,
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn answers_are_passed_on() {
        let ok = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
        assert!(answer(&response(200, ok)).unwrap().is_some());
        // The protocol's own error comes with a status that isn't a success.
        let no = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no"}}"#;
        assert!(answer(&response(404, no)).unwrap().is_some());
        assert!(answer(&response(202, "")).unwrap().is_none());
        let off = r#"{"code":"mcp_off","message":"the MCP server is off"}"#;
        let off = answer(&response(404, off)).unwrap_err();
        assert_eq!(off, Problem::Failed("the MCP server is off".into()));
        let html = answer(&response(200, "<html>")).unwrap_err();
        assert!(html.to_string().contains("check the address"), "{html}");
    }
}
