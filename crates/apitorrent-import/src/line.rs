//! Connections to a client's remote control: from this machine, or from another one the
//! client is on, so that one which listens only there can be reached too.

use apitorrent_text::{Text, text};
use std::sync::Arc;

use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::machine::{Listener, Machine, MachineError, Stream};
use crate::remote::{AskError, CONNECT_TIMEOUT};

/// Why there is no connection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum LineError {
    /// It is reached, and nothing listens there.
    NoAnswer,
    Other(Text),
}

impl LineError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NoAnswer => text!("nothing answers"),
            Self::Other(why) => why.clone(),
        }
    }
}

apitorrent_text::told!(LineError);

/// Where connections are made from.
#[derive(Debug, Clone, Default)]
pub struct Line(Option<Arc<dyn Machine>>);

impl Line {
    /// From this machine.
    #[must_use]
    pub fn here() -> Self {
        Self(None)
    }

    /// From another machine.
    #[must_use]
    pub fn through(machine: Arc<dyn Machine>) -> Self {
        Self(Some(machine))
    }

    #[must_use]
    pub fn is_here(&self) -> bool {
        self.0.is_none()
    }

    /// [`Line::dial`], with a limit on the time it takes. `address` is what messages call it.
    pub(crate) async fn open(
        &self,
        to: &Listener,
        address: &str,
        given: bool,
    ) -> Result<Box<dyn Stream>, AskError> {
        match timeout(CONNECT_TIMEOUT, self.dial(to, given)).await {
            Ok(Ok(s)) => Ok(s),
            Ok(Err(LineError::NoAnswer)) => Err(AskError::NoAnswer(address.to_owned())),
            Ok(Err(LineError::Other(why))) => {
                Err(AskError::Other(text!("at {address}, {why}", address, why)))
            }
            Err(_) => Err(AskError::Other(text!(
                "at {address}, it can't be reached in time",
                address
            ))),
        }
    }

    /// Connect to `to`.
    ///
    /// Where the other machine connects to nothing for us, one at an address the user gave
    /// (`given`) is reached from here, unless that is this machine: what listens here isn't
    /// the client there.
    ///
    /// # Errors
    ///
    /// [`LineError::NoAnswer`] when nothing listens there.
    pub async fn dial(&self, to: &Listener, given: bool) -> Result<Box<dyn Stream>, LineError> {
        let Some(machine) = &self.0 else {
            return from_here(to).await;
        };
        let failed = |e: MachineError| LineError::Other(Text::from(e));
        match (machine.dial(to).await, to) {
            (Ok(s), _) => Ok(s),
            (Err(MachineError::NothingListens(_)), _) => Err(LineError::NoAnswer),
            (Err(e @ MachineError::NoDialing), Listener::Tcp { host, port }) if given => {
                let Ok(s) = TcpStream::connect((host.as_str(), *port)).await else {
                    return Err(failed(e));
                };
                let ends = s.local_addr().and_then(|me| Ok((me, s.peer_addr()?)));
                match ends {
                    Ok((me, it)) if me.ip() != it.ip() => Ok(Box::new(s)),
                    _ => Err(failed(e)),
                }
            }
            (Err(e), _) => Err(failed(e)),
        }
    }
}

async fn from_here(to: &Listener) -> Result<Box<dyn Stream>, LineError> {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    let failed = |e: std::io::Error| match (e.kind(), to) {
        (ConnectionRefused, _) | (NotFound, Listener::Unix { .. }) => LineError::NoAnswer,
        _ => LineError::Other(Text::from(e)),
    };
    match to {
        Listener::Tcp { host, port } => {
            let s = TcpStream::connect((host.as_str(), *port)).await;
            let s = s.map_err(failed)?;
            // Each request waits for its answer.
            let _ = s.set_nodelay(true);
            Ok(Box::new(s))
        }
        #[cfg(unix)]
        Listener::Unix { path } => {
            let s = tokio::net::UnixStream::connect(path).await;
            Ok(Box::new(s.map_err(failed)?))
        }
        #[cfg(not(unix))]
        Listener::Unix { path } => Err(LineError::Other(text!(
            "it listens on {path}, a socket that can't be used on this system",
            path
        ))),
    }
}
