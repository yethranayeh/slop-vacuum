use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;

use clap::error::ErrorKind;

const PLAIN_PUNCTUATION: &str = "_./-+@%:,";
const DELETE_WORDS: [&str; 5] = ["rm", "rmdir", "delete", "remove", "trash"];
const RM_SHORT_FLAGS: &str = "rRfidvIPx";
const RM_LONG_FLAGS: [&str; 5] = [
    "--recursive",
    "--force",
    "--interactive",
    "--verbose",
    "--dir",
];

/// The options of a put command, so a suggested command keeps them
#[derive(Clone, Copy)]
pub struct PutOptions<'a> {
    pub dry_run: bool,
    pub reason: Option<&'a str>,
}

/// Explains a mistyped command in terms of the one that was probably meant.
/// Without a safe guess this is `None`, and the caller shows clap's own error.
pub fn for_usage_error(kind: ErrorKind, args: &[OsString]) -> Option<String> {
    if !matches!(
        kind,
        ErrorKind::UnknownArgument | ErrorKind::InvalidSubcommand
    ) {
        return None;
    }

    let guess = read_guess(args)?;
    let mut words = guess.words;
    let first = *words.first()?;

    let problem = if first == "put" {
        words.remove(0);
        "put takes no rm flags. Folders move whole, and no flag overrides a refusal.".to_string()
    } else if DELETE_WORDS.iter().any(|word| first == *word) {
        words.remove(0);
        format!("slopvac has no {first:?} command. It moves files out for the user to delete.")
    } else if fs::symlink_metadata(first).is_ok() {
        "the put command is missing.".to_string()
    } else {
        return Some(format!(
            "error: slopvac has no {first:?} command. Nothing was moved.\nRun: slopvac --help"
        ));
    };

    let command = if words.is_empty() {
        "slopvac put <path>".to_string()
    } else {
        put_command(&words, guess.options)
    };
    Some(format!(
        "error: {problem}\nNothing was moved.\nRun: {command}"
    ))
}

struct Guess<'a> {
    words: Vec<&'a OsStr>,
    options: PutOptions<'a>,
}

fn read_guess(args: &[OsString]) -> Option<Guess<'_>> {
    let mut words = Vec::new();
    let mut options = PutOptions {
        dry_run: false,
        reason: None,
    };
    let mut args = args.iter();

    while let Some(arg) = args.next() {
        if arg == "--" {
            words.extend(args.by_ref().map(OsString::as_os_str));
        } else if arg == "--dry-run" {
            options.dry_run = true;
        } else if arg == "--reason" {
            options.reason = Some(args.next()?.to_str()?);
        } else if let Some(reason) = arg.to_str().and_then(|arg| arg.strip_prefix("--reason=")) {
            options.reason = Some(reason);
        } else if is_rm_flag(arg) {
            continue;
        } else if arg.as_bytes().starts_with(b"-") {
            return None;
        } else {
            words.push(arg.as_os_str());
        }
    }

    Some(Guess { words, options })
}

fn is_rm_flag(arg: &OsStr) -> bool {
    let Some(text) = arg.to_str() else {
        return false;
    };

    if RM_LONG_FLAGS.contains(&text) {
        return true;
    }

    text.strip_prefix('-').is_some_and(|letters| {
        !letters.is_empty()
            && letters
                .chars()
                .all(|letter| RM_SHORT_FLAGS.contains(letter))
    })
}

/// A put command that is safe to paste into bash or zsh
pub fn put_command<P: AsRef<OsStr>>(paths: &[P], options: PutOptions<'_>) -> String {
    let mut command = "slopvac put".to_string();

    if options.dry_run {
        command.push_str(" --dry-run");
    }

    if let Some(reason) = options.reason {
        command.push_str(" --reason ");
        command.push_str(&shell_quote(OsStr::new(reason)));
    }

    if paths
        .iter()
        .any(|path| path.as_ref().as_bytes().starts_with(b"-"))
    {
        command.push_str(" --");
    }

    for path in paths {
        command.push(' ');
        command.push_str(&shell_quote(path.as_ref()));
    }
    command
}

fn shell_quote(path: &OsStr) -> String {
    let Some(text) = path.to_str() else {
        return quote_bytes(path.as_bytes());
    };

    if text.chars().any(is_unprintable) {
        return quote_bytes(text.as_bytes());
    }

    let is_plain = |c: char| c.is_ascii_alphanumeric() || PLAIN_PUNCTUATION.contains(c);
    if !text.is_empty() && text.chars().all(is_plain) {
        return text.to_string();
    }

    format!("'{}'", text.replace('\'', r"'\''"))
}

fn is_unprintable(c: char) -> bool {
    !matches!(c, '\'' | '"' | '\\') && c.escape_debug().count() > 1
}

/// Escapes every byte that is not plain, so the command stays on one line
fn quote_bytes(bytes: &[u8]) -> String {
    let mut quoted = "$'".to_string();

    for &byte in bytes {
        let c = char::from(byte);
        if c.is_ascii_alphanumeric() || PLAIN_PUNCTUATION.contains(c) {
            quoted.push(c);
        } else {
            // Octal has a fixed length, so a following digit cannot join it
            quoted.push_str(&format!("\\{byte:03o}"));
        }
    }

    quoted.push('\'');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::Parser;

    /// Parses the arguments only. Nothing here can run a command
    fn advice(args: &[&str]) -> Option<String> {
        let full = std::iter::once("slopvac").chain(args.iter().copied());
        let error = Cli::try_parse_from(full).err().expect("a usage error");
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        for_usage_error(error.kind(), &args)
    }

    fn suggested(args: &[&str]) -> String {
        let advice = advice(args).expect("advice");
        assert!(advice.contains("Nothing was moved."), "{advice}");
        advice.lines().last().unwrap().to_string()
    }

    #[test]
    fn rm_habits_get_the_put_command() {
        for (args, expected) in [
            (vec!["put", "-rf", "dist"], "Run: slopvac put dist"),
            (
                vec!["put", "--force", "a", "b c"],
                "Run: slopvac put a 'b c'",
            ),
            (
                vec!["put", "--dry-run", "-r", "a"],
                "Run: slopvac put --dry-run a",
            ),
            (vec!["rm", "-rf", "dist"], "Run: slopvac put dist"),
            (vec!["delete", "dist"], "Run: slopvac put dist"),
            (
                vec!["put", "-rf", "--reason", "old build", "dist"],
                "Run: slopvac put --reason 'old build' dist",
            ),
            (
                vec!["rm", "--reason=old", "dist"],
                "Run: slopvac put --reason old dist",
            ),
            (vec!["rm", "--", "-odd"], "Run: slopvac put -- -odd"),
            (vec!["rm"], "Run: slopvac put <path>"),
            (vec!["Cargo.toml"], "Run: slopvac put Cargo.toml"),
            (vec!["list"], "Run: slopvac --help"),
        ] {
            assert_eq!(suggested(&args), expected, "{args:?}");
        }
    }

    #[test]
    fn each_mistake_is_named() {
        assert!(
            advice(&["put", "-rf", "x"])
                .unwrap()
                .contains("no rm flags")
        );
        assert!(advice(&["rm", "x"]).unwrap().contains("no \"rm\" command"));
        assert!(
            advice(&["Cargo.toml"])
                .unwrap()
                .contains("put command is missing")
        );
        assert!(advice(&["list"]).unwrap().contains("no \"list\" command"));
    }

    #[test]
    fn other_usage_errors_are_left_to_clap() {
        assert_eq!(advice(&["put", "--unknown", "x"]), None);
        assert_eq!(advice(&["put", "-z", "x"]), None);
        assert_eq!(advice(&["put"]), None);
    }

    #[test]
    fn suggested_paths_are_quoted_for_the_shell() {
        for (path, expected) in [
            ("a/b-1.txt", "a/b-1.txt"),
            ("", "''"),
            ("it's", r"'it'\''s'"),
            ("$(x)", "'$(x)'"),
            ("say \"hi\"", "'say \"hi\"'"),
            ("über", "'über'"),
            ("a\nb", r"$'a\012b'"),
        ] {
            assert_eq!(shell_quote(OsStr::new(path)), expected);
        }
        assert_eq!(shell_quote(OsStr::from_bytes(b"a\xff1")), r"$'a\3771'");
    }
}
