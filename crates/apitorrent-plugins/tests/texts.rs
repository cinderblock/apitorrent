//! A plugin's own texts, in the language of whoever reads them.

mod common;

use apitorrent_plugin_api::{AppEvent, PluginApiScope, PluginCapabilities, PluginError};
use apitorrent_text::{Language, in_language, text, with_language};
use apitorrent_types::TorrentState;
use serde_json::{Value, json};

use common::{FakeApp, bundle, call, host, manifest, probe_route, run};

const CODE: &str = r#"
const text = (text, values, detail) => ({ text, values, detail });
let failed = null;
export default { start(api) {
    api.events.on("torrent.stateChanged", (event, { inLanguage }) => {
        failed = ["de", null].map((l) => inLanguage(l).torrent.error).concat(event.torrent.error);
    });
    api.http.route("POST", "/probe", async () => {
        throw Object.assign(new Error("4 feeds failed"), {
            text: text("{n, plural, one {# feed} other {# feeds}} failed", { n: 4 }, "EIO"),
        });
    });
    api.http.route("GET", "/probe", async (_, { language }) => {
        const refused = await api.torrents.get("x").catch((e) => e);
        let unknown = null;
        try { api.translate(text("Hello"), "tlh"); } catch (e) { unknown = e.name; }
        return {
            language,
            hello: api.translate(text("Hello, {name}", { name: "Ada" }), language),
            french: api.translate(text("Hello, {name}", { name: "Ada" }), "fr"),
            string: api.translate("as it is", language),
            refused: api.translate(refused.text, language),
            unknown,
            failed,
        };
    });
} };
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_plugins_texts_are_in_the_readers_language() {
    let dir = tempfile::tempdir().unwrap();
    let app = FakeApp::new();
    let h = host(dir.path(), app.clone());
    let mut m = manifest(
        "texts",
        "1.0.0",
        PluginCapabilities {
            api: vec![PluginApiScope::EventsRead, PluginApiScope::TorrentsRead],
            routes: vec![probe_route()],
            ..PluginCapabilities::default()
        },
    );
    m.translations = serde_json::from_value(json!({ "de": {
        "Hello, {name}": "Hallo {name}",
        "{n, plural, one {# feed} other {# feeds}} failed":
            "{n, plural, one {# Feed ist} other {# Feeds sind}} fehlgeschlagen",
    } }))
    .unwrap();
    run(&h, bundle(m, CODE)).await;

    // What the server says about a torrent, it says in the plugin's chosen language too.
    let why = text!("no torrent {id}", id = "x"; "EIO");
    let german = why.in_language(Language::German).replace('\u{2063}', "");
    assert_ne!(german, why.to_string());
    let mut torrent = common::summary("aa", TorrentState::Error);
    torrent.error = Some(why.clone());
    let previous = TorrentState::Seeding;
    app.events
        .send(AppEvent::TorrentStateChanged { torrent, previous })
        .unwrap();

    let get = |language| {
        let h = h.clone();
        in_language(language, async move {
            let r = call(&h, "texts", "GET", "/probe", b"").await.unwrap();
            serde_json::from_slice::<Value>(&r.body).unwrap()
        })
    };
    let mut answer = get(Some(Language::German)).await;
    for _ in 0..200 {
        if !answer["failed"].is_null() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        answer = get(Some(Language::German)).await;
    }
    assert_eq!(answer["failed"], json!([german, why, why]));
    assert_eq!(answer["language"], "de");
    assert_eq!(answer["hello"], "Hallo Ada");
    assert_eq!(answer["french"], "Hello, Ada");
    assert_eq!(answer["string"], "as it is");
    assert_eq!(answer["unknown"], "TypeError");
    let refused = text!("no torrent {id}", id = "x").in_language(Language::German);
    assert_eq!(answer["refused"], refused);

    let answer = get(None).await;
    assert_eq!(answer["language"], Value::Null);
    assert_eq!(answer["hello"], "Hello, Ada");

    // An error it throws is told in the language of whoever gets it.
    let Err(PluginError::Internal(why)) = call(&h, "texts", "POST", "/probe", b"").await else {
        panic!("it didn't fail");
    };
    assert_eq!(why, "4 feeds failed: EIO");
    let german = with_language(Some(Language::German), || why.shown());
    assert_eq!(german, "4 Feeds sind fehlgeschlagen: EIO");
}
