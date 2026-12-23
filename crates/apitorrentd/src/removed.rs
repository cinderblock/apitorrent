//! Options that earlier versions had. None of them does anything any more, and whoever still
//! uses one is told where the setting is now.

use std::ffi::OsString;

use clap::error::{ContextKind, ContextValue, ErrorKind};

/// 0.4.0 had them; a setting took their place.
const FOLDER_OPTIONS: [&str; 2] = ["--mount", "--mount-allow-other"];
const FOLDER_VARIABLES: [&str; 2] = ["APITORRENT_MOUNT", "APITORRENT_MOUNT_ALLOW_OTHER"];

fn moved(names: &str, verb: &str) -> String {
    format!(
        "{names} no longer {verb} anything. The read-only folder is now a setting: in apitorrent, \
         open Settings → Files → Folder for other programs."
    )
}

/// What to say instead of clap's "unexpected argument", when it is about an option that was
/// removed.
pub(crate) fn option(error: &clap::Error) -> Option<String> {
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let Some(ContextValue::String(given)) = error.get(ContextKind::InvalidArg) else {
        return None;
    };
    FOLDER_OPTIONS
        .contains(&given.as_str())
        .then(|| format!("{} Start apitorrentd without it.", moved(given, "does")))
}

/// What to warn about at start, when variables that were removed are still set. An empty one
/// counts as not set.
pub(crate) fn variables(get: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    let set: Vec<&str> = FOLDER_VARIABLES
        .into_iter()
        .filter(|name| get(name).is_some_and(|value| !value.is_empty()))
        .collect();
    let verb = if set.len() == 1 { "does" } else { "do" };
    (!set.is_empty()).then(|| moved(&set.join(" and "), verb))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::Args;

    #[test]
    fn a_removed_option_says_where_the_setting_is() {
        let said = |args: &[&str]| {
            let error = Args::try_parse_from(["apitorrentd"].iter().chain(args)).unwrap_err();
            super::option(&error)
        };
        for (args, name) in [
            (&["--mount", "/srv/media"][..], "--mount "),
            (&["--mount=/srv/media"], "--mount "),
            (&["--mount-allow-other"], "--mount-allow-other "),
            (&["--no-dht", "--mount", "/srv/media"], "--mount "),
        ] {
            let text = said(args).unwrap();
            assert!(text.starts_with(name), "{text}");
            assert!(text.contains("Settings → Files → Folder for other programs"));
        }
        assert_eq!(said(&["--mounted"]), None);
        assert_eq!(said(&["--api", "nowhere"]), None);
    }

    #[test]
    fn removed_variables_are_named_when_they_are_set() {
        let said = |set: &[(&str, &str)]| {
            super::variables(|name| {
                let found = set.iter().find(|(n, _)| *n == name);
                found.map(|(_, value)| (*value).into())
            })
        };
        assert_eq!(said(&[]), None);
        assert_eq!(said(&[("APITORRENT_MOUNT", "")]), None);
        let one = said(&[("APITORRENT_MOUNT", "/media")]).unwrap();
        assert!(
            one.starts_with("APITORRENT_MOUNT no longer does anything."),
            "{one}"
        );
        let both = said(&[
            ("APITORRENT_MOUNT", "/media"),
            ("APITORRENT_MOUNT_ALLOW_OTHER", "true"),
        ])
        .unwrap();
        let names = "APITORRENT_MOUNT and APITORRENT_MOUNT_ALLOW_OTHER no longer do anything.";
        assert!(both.starts_with(names), "{both}");
        assert!(both.contains("Settings → Files → Folder for other programs"));
    }
}
