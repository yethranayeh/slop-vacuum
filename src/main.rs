#[cfg(not(target_os = "macos"))]
compile_error!("slopvac currently only supports macOS. For now at least.");

mod advice;
mod agents;
mod clock;
mod manifest;
mod put;
mod rename;
mod size;

use std::env;
use std::ffi::OsString;
use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::builder::NonEmptyStringValueParser;
use clap::{Parser, Subcommand};

use advice::PutOptions;
use manifest::Entry;
use put::{Outcome, Plan, PlanError};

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
  slopvac put --reason \"replaced by dist\" dist-old tmp/shot.png
  slopvac put --dry-run node_modules
  slopvac put -- -file-starting-with-a-dash

What happens:
  Every path is checked first. If one is refused, nothing moves.
  Folders move whole. Symlinks move as links. Nothing is overwritten.
  MANIFEST.json in the batch records the reason, the agent and every
  original path.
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

        /// Why these can go, for the user who reviews them
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        reason: Option<String>,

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
        Command::Put {
            dry_run,
            reason,
            paths,
        } => {
            let options = PutOptions {
                dry_run,
                reason: reason.as_deref(),
            };
            run_put(&paths, options)
        }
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

fn run_put(paths: &[PathBuf], options: PutOptions<'_>) -> ExitCode {
    let plan = match put::plan(paths) {
        Ok(plan) => plan,
        Err(error) => return report_plan_error(&error, options),
    };

    for note in &plan.notes {
        print_line(note);
    }

    if options.dry_run {
        let real_run = PutOptions {
            dry_run: false,
            ..options
        };
        print_line("Dry run. Nothing was moved.");
        print_entries(&plan.entries);
        print_line("The paths passed the checks. A real run can still fail, for example on");
        print_line("missing permissions.");
        print_line(format_args!(
            "Run: {}",
            advice::put_command(paths, real_run)
        ));
        return ExitCode::SUCCESS;
    }

    let agents = agents::detect(|name| env::var(name).ok());
    match put::execute(&plan, options.reason, &agents) {
        Ok(outcome) => report_outcome(&plan, &outcome, options),
        Err(problem) => {
            print_error(format_args!("error: {problem}"));
            print_error("Nothing was moved.");
            print_error("If you run in a sandbox, it may block writes to the pickup folder.");
            print_error("Tell the user. Do not delete the files another way.");
            ExitCode::FAILURE
        }
    }
}

fn print_entries(entries: &[Entry]) {
    for entry in entries {
        print_line(format_args!(
            "{:?} -> {:?} ({})",
            entry.source,
            entry.path_in_batch,
            size::describe(entry.bytes)
        ));
    }
}

fn report_plan_error(error: &PlanError, options: PutOptions<'_>) -> ExitCode {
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
                    advice::put_command(accepted, options)
                ));
            }
        }
    }
    ExitCode::FAILURE
}

fn report_outcome(plan: &Plan, outcome: &Outcome, options: PutOptions<'_>) -> ExitCode {
    let moved = outcome.moved;
    print_line(format_args!("Batch: {:?}", outcome.batch));
    print_entries(&plan.entries[..moved]);

    let Some(failure) = &outcome.failure else {
        let total_bytes = plan.entries.iter().map(|entry| entry.bytes).sum();
        print_line(format_args!(
            "Moved {moved} of {moved}, {}. Tell the user this batch is ready for review.",
            size::describe(total_bytes)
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
        print_error("Nothing was moved. The batch has only its manifest.");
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
            advice::put_command(&failure.not_attempted, options)
        ));
    }

    ExitCode::FAILURE
}
