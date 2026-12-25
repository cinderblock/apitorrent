//! The command's help, and what it says when it was called the wrong way, in the person's
//! language.
//!
//! clap has only English for both. The help comes from the comments in `args.rs`, and each
//! paragraph of it is in the catalogs like any other text.

use std::error::Error as _;
use std::fmt::Write as _;

use apitorrent_text::{current, translated};
use clap::error::{ContextKind, ErrorKind};
use clap::{Arg, Command, CommandFactory as _, FromArgMatches as _, Parser as _};

use crate::args::Cli;

/// Read the command line. It ends the process after showing help, or saying what is wrong.
pub(crate) fn parse() -> Cli {
    if current().is_none() {
        return Cli::parse();
    }
    let matches = command().try_get_matches_from_mut(std::env::args_os());
    match matches.and_then(|mut m| Cli::from_arg_matches_mut(&mut m)) {
        Ok(cli) => cli,
        Err(e) if e.use_stderr() && !shows_help(&e) => {
            eprint!("{}", complaint(&e));
            std::process::exit(e.exit_code())
        }
        Err(e) => e.exit(),
    }
}

fn shows_help(e: &clap::Error) -> bool {
    e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
}

/// The command as clap knows it, with its help in the person's language.
pub(crate) fn command() -> Command {
    let mut command = Cli::command();
    if current().is_none() {
        return command;
    }
    // Only now it has the options and commands that clap adds itself.
    command.build();
    localized(command)
}

fn localized(c: Command) -> Command {
    let heading = *c.get_styles().get_header();
    let template = format!(
        "{{before-help}}{{about-with-newline}}\n{heading}{}{heading:#} {{usage}}\n\n{{all-args}}{{after-help}}",
        say!("Usage:")
    );
    let aliases: Vec<String> = c.get_visible_aliases().map(str::to_owned).collect();
    let mut about = c.get_about().map(|t| in_theirs(&t.to_string()));
    if let Some(about) = &mut about
        && !aliases.is_empty()
    {
        // clap has only English for this too, so it isn't told that they are to be shown.
        about.push(' ');
        about.push_str(&say!("[aliases: {names}]", names = aliases.join(", ")));
    }
    let long_about = c.get_long_about().map(|t| in_theirs(&t.to_string()));
    let after_help = c.get_after_help().map(|t| in_theirs(&t.to_string()));
    let mut c = c
        .help_template(template)
        .subcommand_help_heading(say!("Commands"))
        .visible_alias(None::<&'static str>)
        .aliases(aliases)
        .mut_args(option)
        .mut_subcommands(localized);
    if let Some(t) = about {
        c = c.about(t);
    }
    if let Some(t) = long_about {
        c = c.long_about(t);
    }
    if let Some(t) = after_help {
        c = c.after_help(t);
    }
    c
}

fn option(a: Arg) -> Arg {
    let mut notes = Vec::new();
    let mut values = Vec::new();
    if let Some(name) = a.get_env().filter(|_| !a.is_hide_env_set()) {
        notes.push(say!("[env: {name}]", name = name.to_string_lossy()));
    }
    if a.get_action().takes_values() {
        let default: Vec<_> = a.get_default_values().iter().collect();
        if !default.is_empty() && !a.is_hide_default_value_set() {
            let value: Vec<_> = default.iter().map(|v| v.to_string_lossy()).collect();
            notes.push(say!("[default: {value}]", value = value.join(" ")));
        }
        values = a.get_possible_values();
        values.retain(|v| !v.is_hide_set() && !a.is_hide_possible_values_set());
    }
    let names: Vec<&str> = values
        .iter()
        .map(clap::builder::PossibleValue::get_name)
        .collect();
    let mut short = notes.clone();
    if !names.is_empty() {
        short.push(say!("[possible values: {names}]", names = names.join(", ")));
    }

    let help = a.get_help().map(|t| in_theirs(&t.to_string()));
    let mut long = a.get_long_help().map(|t| in_theirs(&t.to_string()));
    if values.iter().any(|v| v.get_help().is_some()) {
        let mut text = long.or_else(|| help.clone()).unwrap_or_default();
        text.push_str("\n\n");
        text.push_str(&say!("Possible values:"));
        for v in &values {
            text.push_str("\n- ");
            text.push_str(v.get_name());
            if let Some(h) = v.get_help() {
                text.push_str(": ");
                text.push_str(&in_theirs(&h.to_string()));
            }
        }
        long = Some(text);
    } else if let (Some(text), false) = (&mut long, names.is_empty()) {
        text.push_str("\n\n");
        text.push_str(&say!(
            "[possible values: {names}]",
            names = names.join(", ")
        ));
    }
    if let Some(text) = &mut long {
        for n in &notes {
            text.push_str("\n\n");
            text.push_str(n);
        }
    }

    let heading = if a.is_positional() {
        say!("Arguments")
    } else {
        say!("Options")
    };
    let help = help.into_iter().chain(short).collect::<Vec<_>>().join(" ");
    let mut a = a
        .help_heading(heading)
        .help(help)
        .hide_env(true)
        .hide_default_value(true)
        .hide_possible_values(true);
    if let Some(t) = long {
        a = a.long_help(t);
    }
    a
}

fn in_theirs(english: &str) -> String {
    let paragraphs: Vec<String> = english.split("\n\n").map(paragraph).collect();
    paragraphs.join("\n\n")
}

/// A paragraph of the help. A line to type, which is indented, is the same in every language.
fn paragraph(english: &str) -> String {
    match english {
        "Print help" => say!("Print help"),
        "Print help (see more with '--help')" => say!("Print help (see more with '--help')"),
        "Print help (see a summary with '-h')" => say!("Print help (see a summary with '-h')"),
        "Print version" => say!("Print version"),
        "Print this message or the help of the given subcommand(s)" => {
            say!("Print this message or the help of the given subcommand(s)")
        }
        _ => known(english).unwrap_or_else(|| english.to_owned()),
    }
}

/// A paragraph's translation. clap takes the period off a short one.
fn known(english: &str) -> Option<String> {
    if let Some(t) = translated(english) {
        return Some(crate::output::plain(t));
    }
    let whole = translated(&format!("{english}."))?;
    Some(crate::output::plain(whole.trim_end_matches(['.', '。'])))
}

/// What is wrong with the command line.
fn complaint(e: &clap::Error) -> String {
    let get = |kind| e.get(kind).map(ToString::to_string).unwrap_or_default();
    let option = get(ContextKind::InvalidArg);
    let value = get(ContextKind::InvalidValue);
    let problem = match e.kind() {
        ErrorKind::UnknownArgument => say!("`{option}` isn't expected here", option),
        ErrorKind::InvalidSubcommand => {
            let command = get(ContextKind::InvalidSubcommand);
            say!("there is no command `{command}`", command)
        }
        ErrorKind::MissingRequiredArgument => say!("this is missing: {option}", option),
        ErrorKind::MissingSubcommand => say!("say which command to run"),
        ErrorKind::InvalidValue if value.is_empty() => say!("`{option}` needs a value", option),
        ErrorKind::InvalidValue => {
            say!("`{value}` isn't a value of `{option}`", value, option)
        }
        ErrorKind::ValueValidation => match e.source() {
            Some(why) => {
                let why = why.to_string();
                say!(
                    "`{value}` can't be used for `{option}`: {why}",
                    value,
                    option,
                    why
                )
            }
            None => say!("`{value}` can't be used for `{option}`", value, option),
        },
        ErrorKind::ArgumentConflict => {
            let other = get(ContextKind::PriorArg);
            if other.is_empty() || other == option {
                say!("`{option}` can be used only once", option)
            } else {
                say!(
                    "`{option}` can't be used together with `{other}`",
                    option,
                    other
                )
            }
        }
        _ => {
            let all = e.to_string();
            let first = all.lines().next().unwrap_or_default();
            let why = first.trim_start_matches("error: ").to_owned();
            say!("this command line can't be understood"; why)
        }
    };
    let mut out = format!("{}\n", say!("error: {problem}", problem));
    let values = get(ContextKind::ValidValue);
    if !values.is_empty() {
        let names = say!("[possible values: {names}]", names = values);
        let _ = writeln!(out, "  {names}");
    }
    let suggested = [
        ContextKind::SuggestedArg,
        ContextKind::SuggestedSubcommand,
        ContextKind::SuggestedValue,
    ];
    if let Some(meant) = suggested.map(get).into_iter().find(|s| !s.is_empty()) {
        let _ = writeln!(out, "\n  {}", say!("Did you mean `{meant}`?", meant));
    }
    let usage = get(ContextKind::Usage);
    if !usage.is_empty() {
        let usage = usage.trim_start_matches("Usage:").trim();
        let _ = writeln!(out, "\n{} {usage}", say!("Usage:"));
    }
    let _ = writeln!(out, "\n{}", say!("For more information, try '--help'."));
    out
}

#[cfg(test)]
mod tests {
    use apitorrent_text::{Language, with_language};

    use super::*;

    /// Every text of the help, in English.
    fn texts(c: &Command, out: &mut Vec<String>) {
        let all = [c.get_about(), c.get_long_about(), c.get_after_help()];
        out.extend(all.into_iter().flatten().map(ToString::to_string));
        for a in c.get_arguments() {
            let all = [a.get_help(), a.get_long_help()];
            out.extend(all.into_iter().flatten().map(ToString::to_string));
            let values = a.get_possible_values();
            out.extend(
                values
                    .iter()
                    .filter_map(|v| v.get_help())
                    .map(ToString::to_string),
            );
        }
        for c in c.get_subcommands() {
            texts(c, out);
        }
    }

    #[test]
    fn all_of_the_help_is_translated() {
        let mut all = Vec::new();
        texts(&Cli::command(), &mut all);
        assert!(all.len() > 80, "{}", all.len());
        let paragraphs = all.iter().flat_map(|t| t.split("\n\n"));
        let left: Vec<&str> = with_language(Some(Language::German), || {
            let words = paragraphs.filter(|p| !p.starts_with("  "));
            words.filter(|p| known(p).is_none()).collect()
        });
        // `bun run i18n:extract` in `web/` finds them; docs/translating.md has the rest.
        assert_eq!(left, [""; 0]);
    }

    fn help(language: Language, line: &str) -> String {
        with_language(Some(language), || {
            let e = command().try_get_matches_from_mut(line.split(' '));
            e.unwrap_err().to_string()
        })
    }

    #[test]
    fn help_is_in_the_persons_language() {
        for line in [
            "apitorrent --help",
            "apitorrent -h",
            "apitorrent list --help",
            "apitorrent login -h",
            "apitorrent help limits",
        ] {
            let text = help(Language::German, line);
            for english in [
                "Usage:",
                "Options:",
                "Commands:",
                "Print help",
                "[default",
                "possible values",
                "Newest",
            ] {
                assert!(!text.contains(english), "{line}: {english} in {text}");
            }
            assert!(text.contains("apitorrent"), "{text}");
        }
        let list = help(Language::French, "apitorrent list --help");
        assert!(
            list.contains("--sort") && list.contains("- added"),
            "{list}"
        );
    }

    #[test]
    fn a_wrong_command_line_is_explained_in_the_persons_language() {
        for line in [
            "apitorrent list --nonsense",
            "apitorrent lisst",
            "apitorrent stop",
            "apitorrent list --sort x",
            "apitorrent list --sort",
            "apitorrent limits --down fast",
            "apitorrent remove a --trash --delete-files",
            "apitorrent limits --down 1M --down 2M",
        ] {
            let text = with_language(Some(Language::German), || {
                let e = command().try_get_matches_from_mut(line.split(' '));
                complaint(&e.unwrap_err())
            });
            for english in ["Usage:", "error:", "For more", "Did you", "possible"] {
                assert!(!text.contains(english), "{line}: {text}");
            }
            assert!(text.contains("--help"), "{text}");
        }
    }
}
