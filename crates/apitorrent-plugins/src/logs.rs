//! Each plugin's log: its `console` output and the host's notes about it, in a bounded ring.

use apitorrent_log::{Line, Ring, cut};
use apitorrent_plugin_api::{PluginLogEntry, PluginLogLevel};

use crate::secrets::Scrubber;
use crate::store::now_ms;

#[derive(Debug)]
pub(crate) struct LogRing {
    plugin: String,
    ring: Ring<Kept>,
    secrets: Scrubber,
}

#[derive(Debug)]
struct Kept {
    time: i64,
    level: PluginLogLevel,
    host: bool,
    message: String,
}

impl Line for Kept {
    fn heap_bytes(&self) -> usize {
        self.message.capacity()
    }
}

impl LogRing {
    /// Bytes of heap memory the kept entries hold.
    pub fn heap_bytes(&self) -> u64 {
        self.ring.heap_bytes()
    }

    pub fn new(plugin: &str, capacity: usize) -> Self {
        Self {
            plugin: plugin.to_owned(),
            ring: Ring::new(capacity, usize::MAX),
            secrets: Scrubber::default(),
        }
    }

    /// Keep these out of the log from now on.
    pub fn hide(&self, secrets: &[String]) {
        self.secrets.set(secrets);
    }

    /// `text` without the plugin's secrets.
    pub fn scrub(&self, text: &str) -> String {
        self.secrets.scrub(text)
    }

    pub fn push(&self, level: PluginLogLevel, host: bool, message: &str) {
        let message = cut(self.scrub(message));
        let plugin = self.plugin.as_str();
        match (level, host) {
            (PluginLogLevel::Error, true) => tracing::warn!(plugin, "{message}"),
            (PluginLogLevel::Warn | PluginLogLevel::Error, _) | (_, true) => {
                tracing::info!(plugin, "{message}");
            }
            _ => tracing::debug!(plugin, "{message}"),
        }
        self.ring.push(Kept {
            time: now_ms(),
            level,
            host,
            message,
        });
    }

    pub fn host(&self, level: PluginLogLevel, message: &str) {
        self.push(level, true, message);
    }

    pub fn since(&self, after: Option<u64>) -> Vec<PluginLogEntry> {
        self.ring
            .since(after.unwrap_or(0), |seq, l| PluginLogEntry {
                seq,
                time: l.time,
                level: l.level,
                host: l.host,
                message: l.message.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest() {
        let ring = LogRing::new("t", 3);
        for i in 0..5 {
            ring.push(PluginLogLevel::Info, false, &format!("m{i}"));
        }
        let all = ring.since(None);
        assert_eq!(
            all.iter().map(|e| e.message.as_str()).collect::<Vec<_>>(),
            ["m2", "m3", "m4"]
        );
        assert_eq!(all[0].seq, 3);
        assert_eq!(ring.since(Some(4)).len(), 1);
    }
}
