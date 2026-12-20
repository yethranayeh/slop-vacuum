#[cfg(not(target_os = "macos"))]
compile_error!("slopvac currently only supports macOS. For now at least.");

mod advice;
mod clock;
mod put;
mod rename;

use std::env;
use std::ffi::OsString;
use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use put::{Outcome, PlanError};

// Same code that clap uses for a mistyped command
const EXIT_USAGE: u8 = 2;

const OVERVIEW: &str = "\
Use slopvac put wherever you would delete something: rm, find -delete,
git clean, or a delete call in a script.

  slopvac put dist-old tmp/shot.png

The files move to a new batch folder in ~/SlopVacuum. The user reviews the
batch and deletes it. Run slopvac put --help for details.";

const PUT_DETAILS: &str = "\
Examples:
  slopvac put dist-old tmp/shot.png
  slopvac put --dry-run node_modules
  slopvac put -- -file-starting-with-a-dash

What happens:
  Every path is checked first. If one is refused, nothing moves.
  Folders move whole. Symlinks move as links. Nothing is overwritten.
  If a move fails, put stops there and lists what moved and what did not.

After a put:
  Tell the user where the batch is. Only the user deletes it.
  If a path is refused, leave it in place and tell the user.
  Do not delete it another way.

Exit codes:
  0  everything moved, or the dry run found no problem
  1  something did not move, and the output says what did
  2  the command was mistyped, and nothing moved

Environment:
  SLOPVAC_PICKUP  absolute path to use instead of ~/SlopVacuum";

#[derive(Parser)]
#[command(
    version,
    about = "Put files out for human pickup instead of deleting them",
    after_help = OVERVIEW
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Move paths into a new batch folder inside the pickup folder
    #[command(after_help = PUT_DETAILS)]
    Put {
        /// Check the paths and show where they would go, without changing anything
        #[arg(long)]
        dry_run: bool,

        /// Files, folders or symlinks to put out for pickup
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return report_usage_error(&error),
    };

    match cli.command {
        Command::Put { dry_run, paths } => run_put(&paths, dry_run),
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

fn report_usage_error(error: &clap::Error) -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();

    match advice::for_usage_error(error.kind(), &args) {
        Some(advice) => {
            print_error(advice);
            ExitCode::from(EXIT_USAGE)
        }
        // clap also reports --help and --version this way, and those are no mistake.
        None if !error.use_stderr() => error.exit(),
        None => {
            let _ = error.print();
            print_error("Nothing was moved.");
            ExitCode::from(EXIT_USAGE)
        }
    }
}

fn run_put(paths: &[PathBuf], dry_run: bool) -> ExitCode {
    let plan = match put::plan(paths) {
        Ok(plan) => plan,
        Err(error) => return report_plan_error(&error, dry_run),
    };

    for note in &plan.notes {
        print_line(note);
    }

    if dry_run {
        print_line("Dry run. Nothing was moved.");
        print_moves(&plan.moves());
        print_line("The paths passed the checks. A real run can still fail, for example on");
        print_line("missing permissions.");
        print_line(format_args!("Run: {}", advice::put_command(paths, false)));
        return ExitCode::SUCCESS;
    }

    match put::execute(&plan) {
        Ok(outcome) => report_outcome(&outcome),
        Err(problem) => {
            print_error(format_args!("error: {problem}"));
            print_error("Nothing was moved.");
            print_error("If you run in a sandbox, it may block writes to the pickup folder.");
            print_error("Tell the user. Do not delete the files another way.");
            ExitCode::FAILURE
        }
    }
}

fn print_moves(moves: &[(PathBuf, PathBuf)]) {
    for (source, destination) in moves {
        print_line(format_args!("{source:?} -> {destination:?}"));
    }
}

fn report_plan_error(error: &PlanError, dry_run: bool) -> ExitCode {
    match error {
        PlanError::Setup(problem) => {
            print_error(format_args!("error: {problem}"));
            print_error("Nothing was moved.");
            print_error("Tell the user. Do not delete the files another way.");
        }
        PlanError::Refused { refusals, accepted } => {
            for refusal in refusals {
                print_error(format_args!(
                    "Refused {:?}: {}",
                    refusal.input, refusal.reason
                ));
                print_error(format_args!("  {}", refusal.advice));
            }
            print_error("Nothing was moved.");

            if !accepted.is_empty() {
                print_error("The other paths passed the checks. To continue with only those:");
                print_error(format_args!(
                    "Run: {}",
                    advice::put_command(accepted, dry_run)
                ));
            }
        }
    }
    ExitCode::FAILURE
}

fn report_outcome(outcome: &Outcome) -> ExitCode {
    let moved = outcome.moved.len();
    print_line(format_args!("Batch: {:?}", outcome.batch));
    print_moves(&outcome.moved);

    let Some(failure) = &outcome.failure else {
        print_line(format_args!(
            "Moved {moved} of {moved}. Tell the user this batch is ready for review."
        ));
        print_line("Leave the batch alone. Only the user deletes it.");
        return ExitCode::SUCCESS;
    };

    print_error(format_args!(
        "Failed: {:?}: {}",
        failure.item, failure.reason
    ));
    for item in &failure.not_attempted {
        print_error(format_args!("Not attempted: {item:?}"));
    }

    let nothing_moved = moved == 0 && !failure.may_have_moved;
    if nothing_moved {
        print_error("Nothing was moved. The batch folder is empty.");
    } else {
        let total = moved + 1 + failure.not_attempted.len();
        print_error(format_args!(
            "Moved {moved} of {total}. Those are in the batch. Do not put them out again."
        ));
    }
    print_error("Tell the user about the failed item. Do not delete it another way.");

    if !failure.not_attempted.is_empty() {
        print_error(format_args!(
            "To continue with the rest, run: {}",
            advice::put_command(&failure.not_attempted, false)
        ));
    }

    ExitCode::FAILURE
}
