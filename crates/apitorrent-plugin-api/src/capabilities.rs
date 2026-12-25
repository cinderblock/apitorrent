//! What a plugin version asks for beyond what was granted, in words an admin can approve.

use apitorrent_text::{Text, text};
use apitorrent_types::plugins::{PluginApiScope, PluginCapabilities, PluginRole, PluginRouteAuth};

use crate::network::NetworkGrant;

/// A plain-language line for one API scope.
pub fn describe_scope(s: PluginApiScope) -> Text {
    match s {
        PluginApiScope::TorrentsRead => text!("see all torrents and their details"),
        PluginApiScope::TorrentsAdd => text!("add torrents and magnet links"),
        PluginApiScope::TorrentsControl => {
            text!(
                "start, pause, and recheck torrents, choose their files, and change their display names, labels, tags, and limits"
            )
        }
        PluginApiScope::TorrentsFiles => {
            text!("move torrent data within the download folder, and rename files and folders")
        }
        PluginApiScope::TorrentsTrackers => {
            text!("change torrents' trackers, and add peers to torrents")
        }
        PluginApiScope::TorrentsRemove => text!("remove torrents, and delete their data"),
        PluginApiScope::DownloadsRead => text!("see all downloads from links and Usenet"),
        PluginApiScope::DownloadsAdd => text!("download from Usenet"),
        PluginApiScope::DownloadsControl => {
            text!(
                "start and pause downloads from links and Usenet, and change their labels, tags, limits, and archive passwords"
            )
        }
        PluginApiScope::DownloadsRemove => {
            text!("remove downloads from links and Usenet, and delete their files")
        }
        PluginApiScope::EventsRead => {
            text!("be told when torrents are added, change state, or finish")
        }
        PluginApiScope::SpeedsControl => {
            text!("turn the alternative speed limits on and off for the whole server")
        }
        PluginApiScope::SpeedsLimits => text!("change the speed limits for the whole server"),
        PluginApiScope::PeersBan => text!("ban peer IP addresses for the whole server"),
        PluginApiScope::TokensVerify => {
            text!(
                "check the apitorrent API tokens its clients sign in with, and learn whose they are"
            )
        }
        PluginApiScope::BlocklistWrite => {
            text!(
                "block peer connections to and from the IP addresses on its own blocklist, for the whole server"
            )
        }
    }
}

pub fn describe_role(r: PluginRole) -> Text {
    match r {
        PluginRole::Source => text!("act as a release source"),
        PluginRole::ApiCompat => text!("act as another client's API (compatibility layer)"),
        PluginRole::DnsProvider => text!("publish DNS records for certificates (DNS provider)"),
        PluginRole::TrackerAdapter => text!("adapt behavior to specific trackers"),
        PluginRole::Search => {
            text!(
                "answer torrent searches, and have the server download the torrents you pick from the results"
            )
        }
    }
}

/// A plain-language line for serving one method of a route.
pub fn describe_route(method: &str, path: &str, auth: PluginRouteAuth) -> Text {
    match auth {
        PluginRouteAuth::Api => text!("serve {method} {path} under its API path", method, path),
        PluginRouteAuth::Plugin => text!(
            "serve {method} {path} under its API path to clients that haven't signed in to \
             apitorrent (it checks their credentials itself, and may set cookies there)",
            method,
            path
        ),
    }
}

/// Everything in `wanted` that `granted` doesn't already allow. Empty means an upgrade to
/// `wanted` needs no new approval. Against the empty set it describes every capability.
pub fn expansion(wanted: &PluginCapabilities, granted: &PluginCapabilities) -> Vec<Text> {
    let mut out = Vec::new();
    let granted_net: Vec<NetworkGrant> = granted
        .network
        .iter()
        .filter_map(|g| NetworkGrant::parse(g).ok())
        .collect();
    for g in &wanted.network {
        match NetworkGrant::parse(g) {
            Ok(w) if granted_net.iter().any(|h| w.covered_by(h)) => {}
            Ok(w) => out.push(text!("connect to {host}", host = w)),
            // Invalid grants never pass validation; describe them verbatim regardless.
            Err(_) => out.push(text!("connect to {host}", host = g)),
        }
    }
    for path in &wanted.network_from_settings {
        if !granted.network_from_settings.contains(path) {
            out.push(text!(
                "connect to the hosts you enter in its `{setting}` setting",
                setting = path
            ));
        }
    }
    for path in &wanted.local_network_from_settings {
        if !granted.local_network_from_settings.contains(path) {
            out.push(text!(
                "connect to the servers whose URLs you enter in its `{setting}` setting, also on your own network",
                setting = path
            ));
        }
    }
    for path in &wanted.smtp_from_settings {
        if !granted.smtp_from_settings.contains(path) {
            out.push(text!(
                "send encrypted email through the mail server you enter in its `{setting}` setting",
                setting = path
            ));
        }
    }
    let mut scopes = wanted.api.clone();
    scopes.sort_unstable();
    scopes.dedup();
    for s in scopes {
        if !granted.api.contains(&s) {
            out.push(describe_scope(s));
        }
    }
    for r in &wanted.routes {
        for m in &r.methods {
            let covered = granted
                .routes
                .iter()
                .any(|g| g.path == r.path && g.auth == r.auth && g.methods.contains(m));
            if !covered {
                out.push(describe_route(m, &r.path, r.auth));
            }
        }
    }
    if wanted.kv && !granted.kv {
        out.push(text!("store its own data"));
    }
    if wanted.schedule && !granted.schedule {
        out.push(text!("run jobs on a schedule"));
    }
    let mut roles = wanted.roles.clone();
    roles.sort_unstable();
    roles.dedup();
    for r in roles {
        if !granted.roles.contains(&r) {
            out.push(describe_role(r));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::plugins::PluginRoute;

    #[test]
    fn upgrade_within_grants_needs_nothing() {
        let granted = PluginCapabilities {
            network: vec!["*.example.com".into(), "http://feeds.net".into()],
            api: vec![PluginApiScope::TorrentsAdd, PluginApiScope::TorrentsRead],
            routes: vec![PluginRoute {
                path: "/status".into(),
                methods: vec!["GET".into(), "POST".into()],
                auth: PluginRouteAuth::Api,
            }],
            kv: true,
            schedule: true,
            roles: vec![PluginRole::Source],
            ..PluginCapabilities::default()
        };
        let narrower = PluginCapabilities {
            network: vec!["a.example.com".into(), "feeds.net".into()],
            api: vec![PluginApiScope::TorrentsAdd],
            routes: vec![PluginRoute {
                path: "/status".into(),
                methods: vec!["GET".into()],
                auth: PluginRouteAuth::Api,
            }],
            kv: true,
            schedule: false,
            roles: vec![PluginRole::Source],
            ..PluginCapabilities::default()
        };
        assert!(expansion(&narrower, &granted).is_empty());
        assert!(expansion(&granted, &granted).is_empty());
    }

    #[test]
    fn a_plugin_authenticated_route_is_not_covered_by_an_ordinary_one() {
        let route = |auth| PluginRoute {
            path: "/api/v2/*".into(),
            methods: vec!["POST".into()],
            auth,
        };
        let granted = PluginCapabilities {
            routes: vec![route(PluginRouteAuth::Api)],
            ..PluginCapabilities::default()
        };
        let wanted = PluginCapabilities {
            routes: vec![route(PluginRouteAuth::Plugin)],
            ..PluginCapabilities::default()
        };
        assert_eq!(expansion(&wanted, &granted).len(), 1);
    }

    #[test]
    fn every_kind_of_expansion_is_listed() {
        let granted = PluginCapabilities {
            network: vec!["example.com".into()],
            ..PluginCapabilities::default()
        };
        let wanted = PluginCapabilities {
            network: vec!["example.com".into(), "http://example.com".into()],
            api: vec![PluginApiScope::TorrentsRemove, PluginApiScope::TokensVerify],
            routes: vec![
                PluginRoute {
                    path: "/x".into(),
                    methods: vec!["GET".into()],
                    auth: PluginRouteAuth::Api,
                },
                PluginRoute {
                    path: "/api/v2/*".into(),
                    methods: vec!["POST".into()],
                    auth: PluginRouteAuth::Plugin,
                },
            ],
            kv: true,
            schedule: true,
            roles: vec![PluginRole::DnsProvider, PluginRole::Search],
            network_from_settings: vec!["feeds[].url".into()],
            local_network_from_settings: vec!["servers[].url".into()],
            smtp_from_settings: vec!["emailServer".into()],
        };
        let e: Vec<String> = expansion(&wanted, &granted)
            .iter()
            .map(Text::to_string)
            .collect();
        assert_eq!(
            e,
            [
                "connect to http://example.com",
                "connect to the hosts you enter in its `feeds[].url` setting",
                "connect to the servers whose URLs you enter in its `servers[].url` setting, also on your own network",
                "send encrypted email through the mail server you enter in its `emailServer` setting",
                "remove torrents, and delete their data",
                "check the apitorrent API tokens its clients sign in with, and learn whose they are",
                "serve GET /x under its API path",
                "serve POST /api/v2/* under its API path to clients that haven't signed in to \
                 apitorrent (it checks their credentials itself, and may set cookies there)",
                "store its own data",
                "run jobs on a schedule",
                "publish DNS records for certificates (DNS provider)",
                "answer torrent searches, and have the server download the torrents you pick from the results",
            ]
        );
    }
}
