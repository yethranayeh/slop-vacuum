use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const AGENT_VARIABLES: [&str; 8] = [
    "AI_AGENT",
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_SANDBOX",
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
    "OPENCODE",
    "OPENCODE_SESSION_ID",
];

/// A private HOME, pickup folder and working folder inside one temporary folder.
struct Sandbox {
    _guard: TempDir,
    root: PathBuf,
    home: PathBuf,
    pickup: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        let guard = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(guard.path()).unwrap();
        let home = root.join("home");
        let work = root.join("work");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&work).unwrap();
        Sandbox {
            pickup: root.join("SlopVacuum"),
            _guard: guard,
            root,
            home,
            work,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        command
            .env("HOME", &self.home)
            .env("SLOPVAC_PICKUP", &self.pickup)
            .current_dir(&self.work);

        // The tests may themselves be run by an agent.
        for variable in AGENT_VARIABLES {
            command.env_remove(variable);
        }
        command
    }

    fn put(&self, paths: &[&str]) -> Output {
        // A broken check must never be able to reach a real file.
        for path in paths {
            assert!(
                Path::new(path).is_relative() || Path::new(path).starts_with(&self.root),
                "{path:?} is outside the test folder"
            );
        }

        self.command()
            .arg("put")
            .arg("--")
            .args(paths)
            .output()
            .unwrap()
    }

    fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.work.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    /// The batch folders inside a pickup folder, or none when it is missing.
    fn batches_in(&self, pickup: &Path) -> Vec<PathBuf> {
        match fs::read_dir(pickup) {
            Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn manifest(&self) -> serde_json::Value {
        let text = fs::read_to_string(self.only_batch().join("MANIFEST.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn only_batch(&self) -> PathBuf {
        let mut batches = self.batches_in(&self.pickup);
        assert_eq!(batches.len(), 1, "expected exactly one batch");
        batches.remove(0)
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o777
}

#[test]
fn moves_a_file_a_nested_folder_and_an_item_outside_the_current_folder() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    sandbox.write("dist-old/sub/deep.txt", "deep");
    sandbox.write("tmp/shot.png", "png");
    let other = sandbox.root.join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("o.txt"), "outside").unwrap();

    let output = sandbox.put(&[
        "a.txt",
        "dist-old",
        "tmp/shot.png",
        other.join("o.txt").to_str().unwrap(),
    ]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batch = sandbox.only_batch();
    assert_eq!(fs::read_to_string(batch.join("files/a.txt")).unwrap(), "a");
    assert_eq!(
        fs::read_to_string(batch.join("files/dist-old/sub/deep.txt")).unwrap(),
        "deep"
    );
    assert_eq!(
        fs::read_to_string(batch.join("files/tmp/shot.png")).unwrap(),
        "png"
    );
    let outside = batch
        .join("outside")
        .join(other.strip_prefix("/").unwrap())
        .join("o.txt");
    assert_eq!(fs::read_to_string(outside).unwrap(), "outside");
    assert!(!sandbox.work.join("a.txt").exists());
    assert!(!sandbox.work.join("dist-old").exists());
    assert!(!other.join("o.txt").exists());
    let printed = stdout(&output);
    assert!(printed.contains(&format!("Batch: {batch:?}")));
    assert!(printed.contains(&format!(
        "{:?} -> \"files/dist-old\"",
        sandbox.work.join("dist-old")
    )));
}

#[test]
fn same_file_name_from_different_folders_both_move() {
    let sandbox = Sandbox::new();
    sandbox.write("one/same.txt", "one");
    sandbox.write("two/same.txt", "two");

    let output = sandbox.put(&["one/same.txt", "two/same.txt"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batch = sandbox.only_batch();
    assert_eq!(
        fs::read_to_string(batch.join("files/one/same.txt")).unwrap(),
        "one"
    );
    assert_eq!(
        fs::read_to_string(batch.join("files/two/same.txt")).unwrap(),
        "two"
    );
}

#[test]
fn symlink_to_a_folder_moves_as_a_link_and_the_target_is_untouched() {
    for argument in ["link", "link/"] {
        let sandbox = Sandbox::new();
        sandbox.write("target/inner.txt", "inner");
        symlink("target", sandbox.work.join("link")).unwrap();

        let output = sandbox.put(&[argument]);

        assert_eq!(
            output.status.code(),
            Some(0),
            "{argument}: {}",
            stderr(&output)
        );
        let moved = sandbox.only_batch().join("files/link");
        assert!(
            fs::symlink_metadata(&moved)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&moved).unwrap(), Path::new("target"));
        assert!(fs::symlink_metadata(sandbox.work.join("link")).is_err());
        assert_eq!(
            fs::read_to_string(sandbox.work.join("target/inner.txt")).unwrap(),
            "inner"
        );
    }
}

#[test]
fn dangling_symlink_moves() {
    let sandbox = Sandbox::new();
    symlink("missing-target", sandbox.work.join("dangling")).unwrap();

    let output = sandbox.put(&["dangling"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let moved = sandbox.only_batch().join("files/dangling");
    assert!(
        fs::symlink_metadata(moved)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// Runs a put that must be refused next to a valid input, then checks that
/// the valid input stayed and no batch exists.
fn assert_refused(sandbox: &Sandbox, refused: &str, fragment: &str) {
    sandbox.write("valid.txt", "valid");
    let batches_before = sandbox.batches_in(&sandbox.pickup);

    let output = sandbox.put(&["valid.txt", refused]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "{refused}: {}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains(fragment),
        "{refused}: {}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("Nothing was moved."));
    assert!(stderr(&output).ends_with("Run: slopvac put valid.txt\n"));
    assert!(stdout(&output).is_empty());
    assert!(sandbox.work.join("valid.txt").exists(), "{refused}");
    assert_eq!(
        sandbox.batches_in(&sandbox.pickup),
        batches_before,
        "{refused}"
    );
}

#[test]
fn refuses_a_missing_path() {
    assert_refused(&Sandbox::new(), "nope.txt", "does not exist");
}

#[test]
fn refuses_the_home_folder() {
    let sandbox = Sandbox::new();
    let home = sandbox.home.to_str().unwrap().to_string();
    assert_refused(&sandbox, &home, "this is your home folder");
}

#[test]
fn refuses_the_pickup_folder_and_what_is_inside_it() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.pickup.join("old")).unwrap();
    fs::write(sandbox.pickup.join("old/f.txt"), "f").unwrap();
    let pickup = sandbox.pickup.to_str().unwrap().to_string();
    assert_refused(&sandbox, &pickup, "this is the pickup folder");
    assert_refused(
        &sandbox,
        sandbox.pickup.join("old/f.txt").to_str().unwrap(),
        "inside the pickup",
    );
}

#[test]
fn refuses_a_differently_cased_pickup_name() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.pickup.join("old")).unwrap();
    fs::write(sandbox.pickup.join("old/f.txt"), "f").unwrap();
    let cased = sandbox.root.join("slopvacuum");
    assert_refused(&sandbox, cased.to_str().unwrap(), cased.to_str().unwrap());
    assert_refused(&sandbox, cased.join("old/f.txt").to_str().unwrap(), "f.txt");
    assert!(sandbox.pickup.join("old/f.txt").exists());
}

#[test]
fn refuses_the_current_folder_and_its_parents() {
    let sandbox = Sandbox::new();
    assert_refused(&sandbox, ".", "this is the current folder");
    assert_refused(&sandbox, "..", "this folder contains your home folder");
    assert_refused(
        &sandbox,
        sandbox.root.to_str().unwrap(),
        "this folder contains",
    );
}

#[test]
fn prints_every_refusal() {
    let sandbox = Sandbox::new();

    let output = sandbox.put(&["one-missing", "two-missing"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("one-missing"));
    assert!(stderr(&output).contains("two-missing"));
    assert!(!stderr(&output).contains("Run:"));
}

#[test]
fn repeated_inputs_move_once_with_a_note() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox.put(&["a.txt", "./a.txt"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("given more than once"));
    assert_eq!(stdout(&output).matches(" -> ").count(), 1);
    assert_eq!(
        fs::read_to_string(sandbox.only_batch().join("files/a.txt")).unwrap(),
        "a"
    );
}

#[test]
fn an_input_inside_another_is_skipped_in_either_order() {
    for order in [["dir", "dir/file.txt"], ["dir/file.txt", "dir"]] {
        let sandbox = Sandbox::new();
        sandbox.write("dir/file.txt", "inner");

        let output = sandbox.put(&order);

        assert_eq!(
            output.status.code(),
            Some(0),
            "{order:?}: {}",
            stderr(&output)
        );
        assert!(stdout(&output).contains("inside another input"));
        assert_eq!(stdout(&output).matches(" -> ").count(), 1);
        let batch = sandbox.only_batch();
        assert_eq!(
            fs::read_to_string(batch.join("files/dir/file.txt")).unwrap(),
            "inner"
        );
    }
}

#[test]
fn hard_links_to_one_file_both_move() {
    let sandbox = Sandbox::new();
    let first = sandbox.write("first.txt", "shared");
    fs::hard_link(first, sandbox.work.join("second.txt")).unwrap();

    let output = sandbox.put(&["first.txt", "second.txt"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batch = sandbox.only_batch();
    assert!(batch.join("files/first.txt").exists());
    assert!(batch.join("files/second.txt").exists());
}

#[test]
fn two_calls_create_two_batches() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    sandbox.write("b.txt", "b");

    assert_eq!(sandbox.put(&["a.txt"]).status.code(), Some(0));
    assert_eq!(sandbox.put(&["b.txt"]).status.code(), Some(0));

    assert_eq!(sandbox.batches_in(&sandbox.pickup).len(), 2);
}

#[test]
fn batch_names_are_the_date_the_time_and_four_hex_digits() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox.put(&["a.txt"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batch = sandbox.only_batch();
    let name = batch.file_name().unwrap().to_str().unwrap();
    let parts: Vec<&str> = name.split('-').collect();
    let lengths: Vec<usize> = parts.iter().map(|part| part.len()).collect();
    assert_eq!(lengths, [8, 6, 4], "{name}");
    assert!(
        parts[..2]
            .iter()
            .all(|part| part.chars().all(|c| c.is_ascii_digit())),
        "{name}"
    );
    assert!(parts[2].chars().all(|c| c.is_ascii_hexdigit()), "{name}");
}

#[test]
fn created_folders_are_private() {
    let sandbox = Sandbox::new();
    let nested_pickup = sandbox.root.join("missing/parent/SlopVacuum");
    sandbox.write("deep/er/a.txt", "a");

    let output = sandbox
        .command()
        .env("SLOPVAC_PICKUP", &nested_pickup)
        .args(["put", "deep"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batches = sandbox.batches_in(&nested_pickup);
    assert_eq!(batches.len(), 1);
    let batch = &batches[0];
    for folder in [
        &sandbox.root.join("missing"),
        &sandbox.root.join("missing/parent"),
        &nested_pickup,
        batch,
        &batch.join("files"),
    ] {
        assert_eq!(mode_of(folder), 0o700, "{folder:?}");
    }
}

#[test]
fn a_file_name_with_a_newline_prints_on_one_line() {
    let sandbox = Sandbox::new();
    sandbox.write("one\ntwo.txt", "x");

    let output = sandbox.put(&["one\ntwo.txt"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output).lines().count(), 4);
    assert!(stdout(&output).contains("one\\ntwo.txt"));
}

#[test]
fn pickup_defaults_to_slop_vacuum_in_home() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox
        .command()
        .env_remove("SLOPVAC_PICKUP")
        .args(["put", "a.txt"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        sandbox.batches_in(&sandbox.home.join("SlopVacuum")).len(),
        1
    );
}

#[test]
fn unset_home_without_a_pickup_override_is_an_error() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox
        .command()
        .env_remove("HOME")
        .env_remove("SLOPVAC_PICKUP")
        .args(["put", "a.txt"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("HOME"));
    assert!(sandbox.work.join("a.txt").exists());
}

#[test]
fn relative_home_without_a_pickup_override_is_an_error() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox
        .command()
        .env("HOME", "relative-home")
        .env_remove("SLOPVAC_PICKUP")
        .args(["put", "a.txt"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("not absolute"));
    assert!(sandbox.work.join("a.txt").exists());
    assert!(!sandbox.work.join("relative-home").exists());
}

#[test]
fn pickup_path_that_is_a_file_is_an_error() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    fs::write(&sandbox.pickup, "a file").unwrap();

    let output = sandbox.put(&["a.txt"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("is not a folder"));
    assert!(sandbox.work.join("a.txt").exists());
    assert_eq!(fs::read_to_string(&sandbox.pickup).unwrap(), "a file");
}

#[test]
fn unreadable_pickup_path_is_an_error_and_not_treated_as_missing() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    let locked = sandbox.root.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let output = sandbox
        .command()
        .env("SLOPVAC_PICKUP", locked.join("SlopVacuum"))
        .args(["put", "a.txt"])
        .output()
        .unwrap();

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("cannot read"),
        "{}",
        stderr(&output)
    );
    assert!(sandbox.work.join("a.txt").exists());
}

#[test]
fn relative_or_empty_pickup_override_is_an_error() {
    for value in ["relative/pickup", ""] {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "a");

        let output = sandbox
            .command()
            .env("SLOPVAC_PICKUP", value)
            .args(["put", "a.txt"])
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1), "{value:?}");
        assert!(stderr(&output).contains("SLOPVAC_PICKUP"));
        assert!(sandbox.work.join("a.txt").exists());
        assert!(!sandbox.work.join("relative").exists());
    }
}

#[test]
fn missing_paths_argument_exits_with_two() {
    let sandbox = Sandbox::new();

    let output = sandbox.command().arg("put").output().unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("<PATHS>"));
    assert!(stderr(&output).ends_with("Nothing was moved.\n"));
}

#[test]
fn asking_for_help_is_not_an_error() {
    let sandbox = Sandbox::new();

    let output = sandbox.command().args(["put", "--help"]).output().unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).contains("Exit codes:"));
    assert!(stderr(&output).is_empty());
}

#[test]
fn stops_at_the_first_failed_move_and_lists_what_was_not_attempted() {
    let sandbox = Sandbox::new();
    sandbox.write("first.txt", "first");
    sandbox.write("locked/blocked.txt", "blocked");
    sandbox.write("last.txt", "last");
    let locked = sandbox.work.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    let output = sandbox.put(&["first.txt", "locked/blocked.txt", "last.txt"]);

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("files/first.txt"));

    let errors = stderr(&output);
    let lines: Vec<&str> = errors.lines().collect();
    let last = sandbox.work.join("last.txt");
    assert_eq!(lines.len(), 5, "{errors}");
    assert!(lines[0].starts_with(&format!("Failed: {:?}: ", locked.join("blocked.txt"))));
    let manifest = sandbox.manifest();
    let recorded: Vec<&str> = manifest["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        recorded,
        [
            sandbox.work.join("first.txt").to_str().unwrap(),
            locked.join("blocked.txt").to_str().unwrap(),
            last.to_str().unwrap(),
        ]
    );
    assert_eq!(lines[1], format!("Not attempted: {last:?}"));
    assert!(lines[2].starts_with("Moved 1 of 3."), "{errors}");
    assert!(lines[3].contains("Do not delete it another way."));
    assert_eq!(
        lines[4],
        format!(
            "To continue with the rest, run: slopvac put {}",
            last.display()
        )
    );

    assert!(sandbox.only_batch().join("files/first.txt").exists());
    assert!(locked.join("blocked.txt").exists());
    assert!(sandbox.work.join("last.txt").exists());
}

#[test]
fn closed_output_does_not_turn_a_finished_move_into_a_failure() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);

    let status = sandbox
        .command()
        .args(["put", "a.txt"])
        .stdout(writer)
        .status()
        .unwrap();

    assert_eq!(status.code(), Some(0));
    assert!(sandbox.only_batch().join("files/a.txt").exists());
}

#[test]
fn a_first_move_that_fails_reports_that_nothing_moved() {
    let sandbox = Sandbox::new();
    sandbox.write("locked/blocked.txt", "blocked");
    let locked = sandbox.work.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    let output = sandbox.put(&["locked/blocked.txt"]);

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Nothing was moved."));
    assert!(!stderr(&output).contains("To continue"));
    assert!(locked.join("blocked.txt").exists());
}

#[test]
fn a_finished_put_says_what_to_tell_the_user() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    sandbox.write("b.txt", "b");

    let output = sandbox.put(&["a.txt", "b.txt"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("-> \"files/a.txt\" (1 B)"));
    assert!(stdout(&output).contains("Moved 2 of 2, 2 B. Tell the user"));
    assert!(stdout(&output).contains("Only the user deletes it."));
}

#[test]
fn a_pickup_folder_that_cannot_be_written_moves_nothing() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    fs::create_dir(&sandbox.pickup).unwrap();
    fs::set_permissions(&sandbox.pickup, fs::Permissions::from_mode(0o555)).unwrap();

    let output = sandbox.put(&["a.txt"]);

    fs::set_permissions(&sandbox.pickup, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Nothing was moved."));
    assert!(stderr(&output).contains("sandbox"));
    assert!(sandbox.work.join("a.txt").exists());
}

#[test]
fn the_manifest_traces_every_item_to_its_source() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");
    sandbox.write("dist/sub/b.txt", "bb");
    symlink("a.txt", sandbox.work.join("link")).unwrap();
    let outside = sandbox.root.join("outside.txt");
    fs::write(&outside, "four").unwrap();

    let output = sandbox
        .command()
        .args(["put", "--reason", "old \"build\"", "a.txt", "dist", "link"])
        .arg(&outside)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batch = sandbox.only_batch();
    let manifest = sandbox.manifest();
    assert_eq!(manifest["reason"], "old \"build\"");
    let time = manifest["put_out_at"].as_str().unwrap();
    assert_eq!(time.len(), "2026-12-20T11:30:00+0100".len(), "{time}");

    let items = manifest["items"].as_array().unwrap();
    let expected = [
        (sandbox.work.join("a.txt"), "file", 1),
        (sandbox.work.join("dist"), "folder", 2),
        (sandbox.work.join("link"), "symlink", 5),
        (outside, "file", 4),
    ];
    assert_eq!(items.len(), expected.len());
    for (item, (source, kind, bytes)) in items.iter().zip(expected) {
        assert_eq!(item["source"], source.to_str().unwrap());
        assert_eq!(item["kind"], kind);
        assert_eq!(item["bytes"], bytes);
        let moved = batch.join(item["path_in_batch"].as_str().unwrap());
        assert!(fs::symlink_metadata(moved).is_ok(), "{item}");
        assert!(fs::symlink_metadata(source).is_err(), "{item}");
    }
    assert_eq!(mode_of(&batch.join("MANIFEST.json")), 0o600);
}

#[test]
fn the_batch_shows_which_agents_made_it() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox
        .command()
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "outer")
        .env("OPENCODE", "1")
        .args(["put", "a.txt"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let batch = sandbox.only_batch();
    let name = batch.file_name().unwrap().to_str().unwrap();
    assert!(name.contains("-claude-code+opencode-"), "{name}");
    let agents = &sandbox.manifest()["agents"];
    assert_eq!(agents[0]["client"], "claude-code");
    assert_eq!(agents[0]["session"], "outer");
    assert_eq!(agents[1]["client"], "opencode");
    assert!(agents[1]["session"].is_null());
}

#[test]
fn a_folder_that_cannot_be_measured_still_moves() {
    let sandbox = Sandbox::new();
    sandbox.write("dist/closed/a.txt", "a");
    let closed = sandbox.work.join("dist/closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();

    let output = sandbox.put(&["dist"]);

    let moved = sandbox.only_batch().join("files/dist/closed");
    fs::set_permissions(&moved, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("Moved 1 of 1, size unknown."));
    let manifest = sandbox.manifest();
    assert!(manifest["items"][0]["bytes"].is_null());
    assert!(manifest["reason"].is_null());
}

#[test]
fn a_dry_run_shows_the_plan_and_changes_nothing() {
    let sandbox = Sandbox::new();
    sandbox.write("dist/a.txt", "a");

    let output = sandbox
        .command()
        .args(["put", "--dry-run", "--reason", "old build", "dist"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let printed = stdout(&output);
    assert!(printed.starts_with("Dry run. Nothing was moved.\n"));
    assert!(printed.contains(&format!(
        "{:?} -> \"files/dist\"",
        sandbox.work.join("dist")
    )));
    assert!(printed.ends_with("Run: slopvac put --reason 'old build' dist\n"));
    assert!(sandbox.work.join("dist/a.txt").exists());
    assert!(!sandbox.pickup.exists());
}

#[test]
fn a_refused_dry_run_suggests_another_dry_run() {
    let sandbox = Sandbox::new();
    sandbox.write("a.txt", "a");

    let output = sandbox
        .command()
        .args(["put", "--dry-run", "a.txt", "missing"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).ends_with("Run: slopvac put --dry-run a.txt\n"));
    assert!(!sandbox.pickup.exists());
}

#[test]
fn rm_flags_move_nothing_and_exit_with_two() {
    let sandbox = Sandbox::new();
    sandbox.write("dist/a.txt", "a");

    let output = sandbox
        .command()
        .args(["put", "-rf", "dist"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).ends_with("Run: slopvac put dist\n"));
    assert!(sandbox.work.join("dist/a.txt").exists());
    assert!(!sandbox.pickup.exists());
}
