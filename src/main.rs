#[cfg(not(target_os = "macos"))]
compile_error!("slopvac currently only supports macOS. For now at least.");

mod clock;
mod put;
mod rename;

use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    version,
    about = "Put files out for human pickup instead of deleting them"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Move paths into a new batch folder inside the pickup folder
    Put {
        /// Files, folders or symlinks to put out for pickup
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Put { paths } => run_put(&paths),
    }
}

// The exit code reports whether the items moved. println! and eprintln! would
//  panic on closed output and make a finished move look like a failure.
fn print_line(line: impl Display) {
    let _ = writeln!(io::stdout(), "{line}");
}

fn print_error(line: impl Display) {
    let _ = writeln!(io::stderr(), "{line}");
}

fn run_put(paths: &[PathBuf]) -> ExitCode {
    let outcome = match put::run(paths) {
        Ok(outcome) => outcome,
        Err(problems) => {
            for problem in problems {
                print_error(problem);
            }
            return ExitCode::from(1);
        }
    };

    for note in &outcome.notes {
        print_line(note);
    }

    print_line(format_args!("Batch: {:?}", outcome.batch));

    for (source, destination) in &outcome.moved {
        print_line(format_args!("{source:?} -> {destination:?}"));
    }

    match outcome.failure {
        None => ExitCode::SUCCESS,
        Some(failure) => {
            print_error(format_args!(
                "Failed: {:?}: {}",
                failure.item, failure.reason
            ));

            for item in &failure.not_attempted {
                print_error(format_args!("Not attempted: {item:?}"));
            }
            ExitCode::from(1)
        }
    }
}
