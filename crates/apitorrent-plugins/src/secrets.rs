//! Keeping the secrets of a plugin's settings (`writeOnly`) to the plugin.
//!
//! - The API never sends one. A top-level secret is only named as set. One in a list
//!   (`servers[].apiKey`) is replaced by a [`Handles::shown`] value, which says nothing about
//!   it but lets the settings come back with the list in another order.
//! - What a plugin logs, and the errors it gives, come from code that may have put a key in a
//!   URL. [`Scrubber`] takes them out again.

use apitorrent_text::{Text, text};
use std::sync::RwLock;

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use apitorrent_plugin_api::schema;

/// Shorter secrets aren't looked for: they would match ordinary text.
const MIN_LEN: usize = 4;
const REMOVED: &str = "[secret]";

/// Takes secrets out of text.
#[derive(Debug, Default)]
pub(crate) struct Scrubber {
    /// Each secret as it is and as it looks in a URL, the longest first.
    forms: RwLock<Vec<String>>,
}

impl Scrubber {
    pub fn set(&self, secrets: &[String]) {
        let mut forms: Vec<String> = secrets
            .iter()
            .map(|s| s.trim())
            .filter(|s| s.len() >= MIN_LEN)
            .flat_map(|s| {
                let form: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
                [s.to_owned(), form.replace('+', "%20"), form]
            })
            .collect();
        forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        forms.dedup();
        *self.forms.write().expect("secrets lock poisoned") = forms;
    }

    pub fn scrub(&self, text: &str) -> String {
        let forms = self.forms.read().expect("secrets lock poisoned");
        let mut out = text.to_owned();
        for f in forms.iter() {
            if out.contains(f.as_str()) {
                out = out.replace(f.as_str(), REMOVED);
            }
        }
        out
    }
}

/// Stands in for the secrets in lists. Its values last until the daemon stops.
pub(crate) struct Handles {
    salt: [u8; 32],
}

impl Handles {
    pub fn new() -> Self {
        use rand::Rng as _;
        let mut salt = [0; 32];
        rand::rng().fill_bytes(&mut salt);
        Self { salt }
    }

    fn handle(&self, instance: &str, path: &(String, String), secret: &str) -> String {
        let mut h = Sha256::new();
        h.update(self.salt);
        for part in [instance, &path.0, &path.1, secret] {
            h.update((part.len() as u64).to_le_bytes());
            h.update(part);
        }
        hex::encode(&h.finalize()[..16])
    }

    /// Put handles in place of the secrets in lists: `{"secret": "<handle>"}`.
    pub fn hide(&self, instance: &str, schema: &Value, values: &mut Value) {
        for path in schema::list_secrets(schema) {
            for item in items(values, &path.0) {
                let handle = match item.get(&path.1).and_then(Value::as_str) {
                    Some(s) if !s.is_empty() => self.handle(instance, &path, s),
                    _ => {
                        item.remove(&path.1);
                        continue;
                    }
                };
                item.insert(path.1.clone(), json!({ "secret": handle }));
            }
        }
    }

    /// Put the stored secrets back where `incoming` has their handles, and remove those that
    /// are null.
    pub fn restore(
        &self,
        instance: &str,
        schema: &Value,
        stored: &Value,
        incoming: &mut Value,
    ) -> Result<(), Text> {
        for path in schema::list_secrets(schema) {
            let known: Vec<(String, String)> =
                schema::strings_at(stored, &format!("{}[].{}", path.0, path.1))
                    .into_iter()
                    .map(|s| (self.handle(instance, &path, &s), s))
                    .collect();
            for item in items(incoming, &path.0) {
                let secret = match item.get(&path.1) {
                    Some(Value::Null) => None,
                    Some(Value::Object(shown)) => {
                        let handle = shown.get("secret").and_then(Value::as_str);
                        let found = known.iter().find(|(h, _)| Some(h.as_str()) == handle);
                        Some(found.map(|(_, s)| s.clone()).ok_or_else(|| {
                            text!("{setting}: a saved {secret} isn't there any more. Open the settings again, \
                                 or enter it anew", setting = path.0, secret = path.1)
                        })?)
                    }
                    _ => continue,
                };
                match secret {
                    Some(s) => item.insert(path.1.clone(), Value::String(s)),
                    None => item.remove(&path.1),
                };
            }
        }
        Ok(())
    }
}

/// The objects in a top-level list.
fn items<'v>(
    values: &'v mut Value,
    list: &str,
) -> impl Iterator<Item = &'v mut Map<String, Value>> {
    values
        .get_mut(list)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_leave_text_in_every_form() {
        let s = Scrubber::default();
        assert_eq!(s.scrub("key=a b/c"), "key=a b/c");
        s.set(&["a b/c".into(), "a b/c-longer".into(), "abc".into()]);
        for text in ["a b/c", "a+b%2Fc", "a%20b%2Fc", "a b/c-longer"] {
            assert_eq!(s.scrub(&format!("x={text}&y")), "x=[secret]&y");
        }
        assert_eq!(s.scrub("abc"), "abc");
    }

    #[test]
    fn a_handle_keeps_its_secret_wherever_it_goes() {
        let schema = json!({"type": "object", "properties": {"servers": {
            "type": "array", "items": {"type": "object", "properties": {
                "url": {"type": "string"},
                "key": {"type": "string", "writeOnly": true}
            }}
        }}});
        let h = Handles::new();
        let stored = json!({"servers": [
            {"url": "a", "key": "secret-a"}, {"url": "b", "key": "secret-b"}, {"url": "c", "key": ""},
        ]});
        let mut shown = stored.clone();
        h.hide("p", &schema, &mut shown);
        assert!(!shown.to_string().contains("secret-"), "{shown}");
        assert!(shown["servers"][2].get("key").is_none());
        let back = |mut v: Value| h.restore("p", &schema, &stored, &mut v).map(|()| v);

        // Another order, one gone, a new one, and one cleared.
        let given = json!({"servers": [
            shown["servers"][1], {"url": "d", "key": "new"}, {"url": "a", "key": null},
        ]});
        assert_eq!(
            back(given).unwrap(),
            json!({"servers": [{"url": "b", "key": "secret-b"}, {"url": "d", "key": "new"}, {"url": "a"}]})
        );
        // A handle of another instance, or of nothing, is an error rather than an empty key.
        let mut other = stored.clone();
        h.hide("q", &schema, &mut other);
        for bad in [
            other,
            json!({"servers": [{"key": {"secret": "x"}}]}),
            json!({"servers": [{"key": {}}]}),
        ] {
            assert!(
                back(bad)
                    .unwrap_err()
                    .to_string()
                    .contains("isn't there any more")
            );
        }
    }
}
