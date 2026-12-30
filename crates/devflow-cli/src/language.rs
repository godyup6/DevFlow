use super::Cli;
use clap::{Command, CommandFactory, FromArgMatches};
use std::{collections::HashMap, env, sync::LazyLock};

static HELP: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en-US/cli.json"))
        .expect("invalid English CLI catalog")
});

fn environment() -> String {
    ["DEVFLOW_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| env::var(key).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default()
}

fn english(value: &str) -> bool {
    value
        .split(['_', '-', '.'])
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("en"))
}

pub fn label(source: &'static str, english: bool) -> &'static str {
    if english {
        HELP.get(source).map(String::as_str).unwrap_or(source)
    } else {
        source
    }
}

fn help_text(text: &clap::builder::StyledStr) -> String {
    let source = text.to_string();
    HELP.get(&source).cloned().unwrap_or(source)
}

fn translate(mut command: Command) -> Command {
    if let Some(about) = command.get_about().map(help_text) {
        command = command.about(about);
    }
    if let Some(about) = command.get_long_about().map(help_text) {
        command = command.long_about(about);
    }
    command
        .mut_args(|mut arg| {
            if arg.get_default_values() == ["手动暂停"] {
                arg = arg.hide_default_value(true);
            }
            if let Some(help) = arg.get_help().map(help_text) {
                arg = arg.help(help);
            }
            if let Some(help) = arg.get_long_help().map(help_text) {
                arg = arg.long_help(help);
            }
            arg
        })
        .mut_subcommands(translate)
}

pub fn parse() -> (Cli, bool) {
    // Clap exits while parsing --help, so pick the catalog before building its command tree.
    let args: Vec<_> = env::args_os().collect();
    let mut locale = environment();
    let mut iter = args.iter().skip(1).take_while(|arg| *arg != "--");
    while let Some(arg) = iter.next() {
        if arg == "--lang" {
            if let Some(value) = iter.next() {
                locale = value.to_string_lossy().into_owned();
            }
        } else if let Some(value) = arg.to_str().and_then(|s| s.strip_prefix("--lang=")) {
            locale = value.to_owned();
        }
    }
    let mut command = Cli::command();
    if english(&locale) {
        command = translate(command);
    }
    let mut matches = command.get_matches_from(args);
    let cli = Cli::from_arg_matches_mut(&mut matches).unwrap_or_else(|e| e.exit());
    let use_english = english(cli.lang.as_deref().unwrap_or(&locale));
    (cli, use_english)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_help_covers_every_command() {
        fn check(mut command: Command) {
            let help = command.render_long_help().to_string();
            assert!(!help.chars().any(|c| ('一'..='龥').contains(&c)), "{help}");
            for sub in command.get_subcommands() {
                if sub.get_name() != "help" {
                    check(sub.clone());
                }
            }
        }
        check(translate(Cli::command()));
    }
}
