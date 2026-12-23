//! A small WebSocket tracker for tests. It passes messages on as the `bittorrent-tracker`
//! package does, and keeps every one.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

type Peer = mpsc::UnboundedSender<Message>;

#[derive(Debug, Default)]
struct State {
    log: Vec<Value>,
    /// By info hash and peer id.
    peers: HashMap<(String, String), Peer>,
    connections: usize,
}

/// A tracker on this machine. Clones are the same one. An announce with 666 bytes left is
/// refused.
#[derive(Debug, Clone)]
pub struct WebSocketTracker {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
}

impl WebSocketTracker {
    /// Start one on 127.0.0.1.
    pub async fn start() -> std::io::Result<Self> {
        Self::on(([127, 0, 0, 1], 0).into()).await
    }

    /// Start one at an address of its own.
    pub async fn on(addr: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let this = Self {
            addr: listener.local_addr()?,
            state: Arc::default(),
        };
        let tracker = this.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tracker.state().connections += 1;
                tokio::spawn(tracker.clone().serve(stream));
            }
        });
        Ok(this)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn serve(self, stream: TcpStream) {
        let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let (mut write, mut read) = socket.split();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let writer = tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                let last = matches!(m, Message::Close(_));
                if write.send(m).await.is_err() || last {
                    return;
                }
            }
        });
        while let Some(Ok(message)) = read.next().await {
            // Pings are answered by themselves.
            if let Message::Text(text) = message
                && let Ok(m) = serde_json::from_str(&text)
            {
                self.on_message(&m, &tx);
            }
        }
        writer.abort();
        self.state().peers.retain(|_, p| !p.same_channel(&tx));
    }

    fn on_message(&self, m: &Value, from: &Peer) {
        let mut state = self.state();
        state.log.push(m.clone());
        let send = |to: &Peer, m: Value| {
            let _ = to.send(Message::Text(m.to_string().into()));
        };
        let text = |key: &str| m[key].as_str().unwrap_or_default().to_owned();
        let (hash, me) = (text("info_hash"), text("peer_id"));
        if let Some(answer) = m.get("answer") {
            if let Some(to) = state.peers.get(&(hash.clone(), text("to_peer_id"))) {
                let answer = json!({
                    "action": "announce", "answer": answer, "offer_id": m["offer_id"],
                    "peer_id": me, "info_hash": hash,
                });
                send(to, answer);
            }
            return;
        }
        if m["left"] == 666 {
            send(from, json!({"failure reason": "go away"}));
            return;
        }
        let key = (hash.clone(), me.clone());
        if m["event"] == "stopped" {
            state.peers.remove(&key);
        } else {
            state.peers.insert(key, from.clone());
        }
        let answer = json!({
            "action": "announce", "info_hash": hash, "complete": 1, "incomplete": 2,
            "interval": 120,
        });
        send(from, answer);
        let others = state
            .peers
            .iter()
            .filter(|((h, id), _)| *h == hash && *id != me);
        for (offer, (_, to)) in m["offers"].as_array().into_iter().flatten().zip(others) {
            let offer = json!({
                "action": "announce", "offer": offer["offer"], "offer_id": offer["offer_id"],
                "peer_id": me, "info_hash": hash,
            });
            send(to, offer);
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn url(&self) -> String {
        format!("ws://{}/announce", self.addr)
    }

    /// Every message so far, in order.
    pub fn log(&self) -> Vec<Value> {
        self.state().log.clone()
    }

    /// How many connections were ever made to it.
    pub fn connections(&self) -> usize {
        self.state().connections
    }

    /// Hang up on everyone.
    pub fn hang_up(&self) {
        for (_, peer) in self.state().peers.drain() {
            let _ = peer.send(Message::Close(None));
        }
    }
}
