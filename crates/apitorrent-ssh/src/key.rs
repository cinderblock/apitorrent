//! A key made for one move, so it can go on by itself after a restart. The user adds its public
//! half to `~/.ssh/authorized_keys` on the other machine. Their own keys are never asked for.

use std::fmt;
use std::sync::Arc;

use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey};

/// An Ed25519 key pair.
#[derive(Clone)]
pub struct MoveKey(Arc<PrivateKey>);

impl fmt::Debug for MoveKey {
    /// Never the private half.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MoveKey").finish_non_exhaustive()
    }
}

impl MoveKey {
    /// A new one, named `comment` in `authorized_keys`, so the user knows it later.
    ///
    /// # Errors
    ///
    /// The system has no random numbers to give.
    pub fn generate(comment: &str) -> Result<Self, String> {
        let mut key = PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519)
            .map_err(|e| e.to_string())?;
        key.set_comment(comment);
        Ok(Self(Arc::new(key)))
    }

    /// One written by [`MoveKey::to_text`].
    ///
    /// # Errors
    ///
    /// It isn't one.
    pub fn from_text(text: &str) -> Result<Self, String> {
        PrivateKey::from_openssh(text)
            .map(|k| Self(Arc::new(k)))
            .map_err(|e| e.to_string())
    }

    /// Both halves, to keep where only apitorrent can read it.
    ///
    /// # Errors
    ///
    /// It can't be written as text.
    pub fn to_text(&self) -> Result<String, String> {
        self.0
            .to_openssh(LineEnding::LF)
            .map(|t| t.to_string())
            .map_err(|e| e.to_string())
    }

    /// The line for `authorized_keys`. It lets the key use files and reach what listens there,
    /// and nothing else: no shell and no commands.
    ///
    /// # Errors
    ///
    /// It can't be written as text.
    pub fn authorized_line(&self) -> Result<String, String> {
        let key = self
            .0
            .public_key()
            .to_openssh()
            .map_err(|e| e.to_string())?;
        Ok(format!(
            "restrict,port-forwarding,command=\"internal-sftp\" {key}"
        ))
    }

    pub(crate) fn private(&self) -> Arc<PrivateKey> {
        Arc::clone(&self.0)
    }
}
