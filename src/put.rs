use std::collections::HashSet;
use std::env;
use std::fs::{self, DirBuilder, File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use crate::agents::{self, Agent};
use crate::clock;
use crate::manifest::{self, Entry, Kind};
use crate::rename::rename_no_replace;
use crate::size;

const PICKUP_ENV: &str = "SLOPVAC_PICKUP";
const HOME_ENV: &str = "HOME";
const PICKUP_DIR_NAME: &str = "SlopVacuum";
const INSIDE_CWD_DIR: &str = "files";
const OUTSIDE_CWD_DIR: &str = "outside";
const PRIVATE_DIR_MODE: u32 = 0o700;
const BATCH_NAME_ATTEMPTS: u32 = 10;
const RANDOM_SOURCE: &str = "/dev/urandom";
const LEAVE_IT: &str = "Leave it in place and tell the user. Do not delete it another way.";
const CHECK_THE_PATH: &str =
    "Check the spelling and the current folder. An earlier put may have moved it already.";
const ALREADY_OUT: &str = "It is already out for pickup. Only the user deletes it.";

/// Device and inode, which identify a file even when path spelling differs.
type FileId = (u64, u64);

fn file_id(metadata: &Metadata) -> FileId {
    (metadata.dev(), metadata.ino())
}

/// Checked inputs that are ready to move. Making a plan changes nothing on disk.
pub struct Plan {
    pub notes: Vec<String>,
    /// One entry per item, in the same order
    pub entries: Vec<Entry>,
    items: Vec<Item>,
    pickup: PathBuf,
}

pub enum PlanError {
    Setup(String),
    Refused {
        refusals: Vec<Refusal>,
        accepted: Vec<PathBuf>,
    },
}

pub struct Refusal {
    pub input: PathBuf,
    pub reason: String,
    pub advice: &'static str,
}

pub struct Outcome {
    pub batch: PathBuf,
    /// How many entries of the plan moved, counted from the first
    pub moved: usize,
    pub failure: Option<Failure>,
}

pub struct Failure {
    pub item: PathBuf,
    pub reason: String,
    /// The move went through, but the result could not be confirmed
    pub may_have_moved: bool,
    pub not_attempted: Vec<PathBuf>,
}

struct MoveError {
    reason: String,
    may_have_moved: bool,
}

struct Item {
    resolved: PathBuf,
    id: FileId,
    kind: Kind,
}

struct Pickup {
    path: PathBuf,
    /// Device of the pickup folder, or of its nearest existing parent
    device: u64,
    /// Identity of the pickup folder itself once it exists
    own_id: Option<FileId>,
    /// Identities of the nearest existing folder and all of its parents
    chain_ids: HashSet<FileId>,
}

/// A folder that must stay in place, along with every folder that contains it
struct Protected {
    name: &'static str,
    own_id: Option<FileId>,
    chain_ids: HashSet<FileId>,
}

struct Context {
    cwd: PathBuf,
    pickup: Pickup,
    protected: Vec<Protected>,
}

/// Checks every input without changing anything on disk.
pub fn plan(inputs: &[PathBuf]) -> Result<Plan, PlanError> {
    let context = build_context().map_err(PlanError::Setup)?;
    let items = check_inputs(inputs, &context)?;
    let (items, notes) = drop_redundant(items);
    let entries = items
        .iter()
        .map(|item| Entry {
            source: item.resolved.clone(),
            path_in_batch: destination_in_batch(&item.resolved, &context.cwd),
            kind: item.kind,
            bytes: size::bytes_in(&item.resolved).ok(),
        })
        .collect();

    Ok(Plan {
        notes,
        entries,
        items,
        pickup: context.pickup.path,
    })
}

/// Moves everything in the plan into one new batch folder.
pub fn execute(plan: &Plan, reason: Option<&str>, agents: &[Agent]) -> Result<Outcome, String> {
    let batch = create_batch(&plan.pickup, agents)?;
    manifest::write(&batch, &plan.entries, reason, agents)
        .map_err(|error| format!("cannot write the manifest in {batch:?}: {error}"))?;

    let mut outcome = Outcome {
        batch,
        moved: 0,
        failure: None,
    };

    move_items(plan, &mut outcome);
    Ok(outcome)
}

fn build_context() -> Result<Context, String> {
    let pickup = locate_pickup(pickup_path()?)?;
    let cwd = env::current_dir()
        .and_then(fs::canonicalize)
        .map_err(|error| format!("cannot read the current folder: {error}"))?;
    let mut protected = Vec::new();

    if let Some(home) = env::var_os(HOME_ENV).and_then(|home| fs::canonicalize(home).ok()) {
        protected.push(protect("your home folder", &home));
    }

    protected.push(protect_pickup(&pickup));
    protected.push(protect("the current folder", &cwd));

    Ok(Context {
        cwd,
        pickup,
        protected,
    })
}

fn protect(name: &'static str, folder: &Path) -> Protected {
    Protected {
        name,
        own_id: fs::symlink_metadata(folder)
            .ok()
            .map(|metadata| file_id(&metadata)),
        chain_ids: ancestor_ids(folder),
    }
}

fn protect_pickup(pickup: &Pickup) -> Protected {
    Protected {
        name: "the pickup folder",
        own_id: pickup.own_id,
        chain_ids: pickup.chain_ids.clone(),
    }
}

/// Says which protected folder this is or contains.
fn protected_reason(id: FileId, protected: &[Protected]) -> Option<String> {
    let is = protected
        .iter()
        .find(|folder| folder.own_id == Some(id))
        .map(|folder| format!("this is {}", folder.name));

    is.or_else(|| {
        protected
            .iter()
            .find(|folder| folder.chain_ids.contains(&id))
            .map(|folder| format!("this folder contains {}", folder.name))
    })
}

fn pickup_path() -> Result<PathBuf, String> {
    if let Some(value) = env::var_os(PICKUP_ENV) {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err(format!(
                "{PICKUP_ENV} must be an absolute path, got {path:?}"
            ));
        }
        return Ok(path);
    }

    match env::var_os(HOME_ENV).map(PathBuf::from) {
        Some(home) if home.is_absolute() => Ok(home.join(PICKUP_DIR_NAME)),
        _ => Err(format!(
            "{HOME_ENV} is unset or not absolute and {PICKUP_ENV} is not set"
        )),
    }
}

fn locate_pickup(path: PathBuf) -> Result<Pickup, String> {
    let mut nearest = path.as_path();
    let metadata = loop {
        match fs::metadata(nearest) {
            Ok(metadata) if metadata.is_dir() => break metadata,
            Ok(_) => return Err(format!("{nearest:?} is not a folder")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(nearest).is_ok() {
                    return Err(format!("{nearest:?} is a symlink to a missing target"));
                }
                nearest = nearest
                    .parent()
                    .ok_or_else(|| format!("no existing parent for {path:?}"))?;
            }
            Err(error) => return Err(format!("cannot read {nearest:?}: {error}")),
        }
    };

    let canonical = fs::canonicalize(nearest)
        .map_err(|error| format!("cannot resolve {nearest:?}: {error}"))?;
    let own_id = (nearest == path).then(|| file_id(&metadata));

    Ok(Pickup {
        device: metadata.dev(),
        own_id,
        chain_ids: ancestor_ids(&canonical),
        path,
    })
}

/// Identities of a folder and every parent up to the root
fn ancestor_ids(path: &Path) -> HashSet<FileId> {
    path.ancestors()
        .filter_map(|ancestor| fs::symlink_metadata(ancestor).ok())
        .map(|metadata| file_id(&metadata))
        .collect()
}

fn check_inputs(inputs: &[PathBuf], context: &Context) -> Result<Vec<Item>, PlanError> {
    let mut items = Vec::new();
    let mut accepted = Vec::new();
    let mut refusals = Vec::new();

    for input in inputs {
        match check_input(input, context) {
            Ok(item) => {
                items.push(item);
                accepted.push(input.clone());
            }
            Err(refusal) => refusals.push(refusal),
        }
    }

    if !refusals.is_empty() {
        return Err(PlanError::Refused { refusals, accepted });
    }

    Ok(items)
}

fn check_input(input: &Path, context: &Context) -> Result<Item, Refusal> {
    let refuse = |reason: &str, advice| Refusal {
        input: input.to_path_buf(),
        reason: reason.to_string(),
        advice,
    };
    let unresolved = |error: io::Error| {
        if error.kind() == io::ErrorKind::NotFound {
            refuse("does not exist", CHECK_THE_PATH)
        } else {
            refuse(&error.to_string(), LEAVE_IT)
        }
    };

    let resolved = resolve(input).map_err(unresolved)?;
    let metadata = fs::symlink_metadata(&resolved).map_err(unresolved)?;
    let id = file_id(&metadata);

    if resolved == Path::new("/") {
        return Err(refuse("this is the root of the disk", LEAVE_IT));
    }

    if let Some(reason) = protected_reason(id, &context.protected) {
        return Err(refuse(&reason, LEAVE_IT));
    }

    if resolved.parent() == Some(Path::new("/")) {
        return Err(refuse(
            "this is directly under the root of the disk",
            LEAVE_IT,
        ));
    }

    if let Some(pickup_id) = context.pickup.own_id {
        let inside = resolved
            .ancestors()
            .skip(1)
            .filter_map(|ancestor| fs::symlink_metadata(ancestor).ok())
            .any(|ancestor| file_id(&ancestor) == pickup_id);

        if inside {
            return Err(refuse("this is inside the pickup folder", ALREADY_OUT));
        }
    }

    if metadata.dev() != context.pickup.device {
        return Err(refuse(
            "this is on a different disk than the pickup folder",
            LEAVE_IT,
        ));
    }
    Ok(Item {
        resolved,
        id,
        kind: Kind::of(&metadata),
    })
}

/// Resolves the folder part of the input and keeps the final name as given,
///  so a symlink input stays the link.
fn resolve(input: &Path) -> io::Result<PathBuf> {
    match input.file_name() {
        Some(name) => {
            let parent = input
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(fs::canonicalize(parent)?.join(name))
        }
        None => fs::canonicalize(input),
    }
}

/// Drops repeated inputs and inputs inside another input with a note for each
fn drop_redundant(items: Vec<Item>) -> (Vec<Item>, Vec<String>) {
    let mut notes = Vec::new();
    let mut unique: Vec<Item> = Vec::new();

    for item in items {
        if unique.iter().any(|kept| kept.resolved == item.resolved) {
            notes.push(format!("Skipped {:?}: given more than once", item.resolved));
        } else {
            unique.push(item);
        }
    }

    let all_ids: Vec<FileId> = unique.iter().map(|item| item.id).collect();
    let mut kept = Vec::new();

    for item in unique {
        if is_inside_another(&item, &all_ids) {
            notes.push(format!("Skipped {:?}: inside another input", item.resolved));
        } else {
            kept.push(item);
        }
    }
    (kept, notes)
}

fn is_inside_another(item: &Item, all_ids: &[FileId]) -> bool {
    item.resolved
        .ancestors()
        .skip(1)
        .filter_map(|ancestor| fs::symlink_metadata(ancestor).ok())
        .any(|ancestor| all_ids.contains(&file_id(&ancestor)))
}

fn create_batch(pickup: &Path, agents: &[Agent]) -> Result<PathBuf, String> {
    private_dir_builder(true)
        .create(pickup)
        .map_err(|error| format!("cannot create {pickup:?}: {error}"))?;
    let timestamp = clock::local_time(clock::COMPACT)
        .map_err(|error| format!("cannot read the time: {error}"))?;

    let prefix = match agents::label(agents) {
        Some(label) => format!("{timestamp}-{label}"),
        None => timestamp,
    };

    create_unused_batch(pickup, &prefix, random_hex)
}

/// Tries one suffix after another until a batch folder with a new name exists.
fn create_unused_batch(
    pickup: &Path,
    prefix: &str,
    mut next_suffix: impl FnMut() -> io::Result<String>,
) -> Result<PathBuf, String> {
    for _ in 0..BATCH_NAME_ATTEMPTS {
        let suffix =
            next_suffix().map_err(|error| format!("cannot read {RANDOM_SOURCE}: {error}"))?;
        let batch = pickup.join(format!("{prefix}-{suffix}"));
        match private_dir_builder(false).create(&batch) {
            Ok(()) => return Ok(batch),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("cannot create {batch:?}: {error}")),
        }
    }

    Err(format!(
        "could not find an unused batch name in {pickup:?} after {BATCH_NAME_ATTEMPTS} attempts"
    ))
}

fn private_dir_builder(recursive: bool) -> DirBuilder {
    let mut builder = DirBuilder::new();
    builder.recursive(recursive).mode(PRIVATE_DIR_MODE);
    builder
}

fn random_hex() -> io::Result<String> {
    let mut bytes = [0u8; 2];
    File::open(RANDOM_SOURCE)?.read_exact(&mut bytes)?;
    Ok(format!("{:02x}{:02x}", bytes[0], bytes[1]))
}

fn move_items(plan: &Plan, outcome: &mut Outcome) {
    for (index, (item, entry)) in plan.items.iter().zip(&plan.entries).enumerate() {
        match move_item(item, &outcome.batch.join(&entry.path_in_batch)) {
            Ok(()) => outcome.moved += 1,
            Err(error) => {
                outcome.failure = Some(Failure {
                    item: item.resolved.clone(),
                    reason: error.reason,
                    may_have_moved: error.may_have_moved,
                    not_attempted: plan.items[index + 1..]
                        .iter()
                        .map(|rest| rest.resolved.clone())
                        .collect(),
                });
                return;
            }
        }
    }
}

/// Items under the current folder keep their relative path.
/// Others keep their full path under a separate top folder.
fn destination_in_batch(resolved: &Path, cwd: &Path) -> PathBuf {
    match resolved.strip_prefix(cwd) {
        Ok(relative) => Path::new(INSIDE_CWD_DIR).join(relative),
        Err(_) => {
            let without_root = resolved.strip_prefix("/").unwrap_or(resolved);
            Path::new(OUTSIDE_CWD_DIR).join(without_root)
        }
    }
}

fn move_item(item: &Item, destination: &Path) -> Result<(), MoveError> {
    let not_moved = |reason| MoveError {
        reason,
        may_have_moved: false,
    };
    let unconfirmed = |reason| MoveError {
        reason,
        may_have_moved: true,
    };

    if let Some(parent) = destination.parent() {
        private_dir_builder(true)
            .create(parent)
            .map_err(|error| not_moved(format!("cannot create {parent:?}: {error}")))?;
    }

    rename_no_replace(&item.resolved, destination).map_err(|error| not_moved(error.to_string()))?;

    let moved = fs::symlink_metadata(destination).map_err(|error| {
        unconfirmed(format!("moved but cannot confirm the destination: {error}"))
    })?;

    if file_id(&moved) != item.id {
        return Err(unconfirmed(
            "moved but the destination is not the item that was checked".to_string(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks a real system path without any code that could move it.
    fn refusal_for(path: &str) -> Refusal {
        let dir = tempfile::tempdir().unwrap();
        let pickup = locate_pickup(dir.path().to_path_buf()).unwrap();
        let context = Context {
            cwd: dir.path().to_path_buf(),
            protected: vec![protect_pickup(&pickup)],
            pickup,
        };

        check_input(Path::new(path), &context).err().unwrap()
    }

    #[test]
    fn refuses_the_root() {
        let refusal = refusal_for("/");
        assert_eq!(refusal.reason, "this is the root of the disk");
        assert_eq!(refusal.advice, LEAVE_IT);
    }

    #[test]
    fn refuses_a_direct_child_of_the_root() {
        let refusal = refusal_for("/tmp");
        assert!(refusal.reason.contains("directly under the root"));
    }

    #[test]
    fn refuses_an_item_on_another_device() {
        assert!(refusal_for("/dev/null").reason.contains("different disk"));
    }

    #[cfg(feature = "move-tests")]
    #[test]
    fn a_taken_batch_name_is_skipped_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("time-aaaa");
        fs::create_dir(&taken).unwrap();
        fs::write(taken.join("old.txt"), "old").unwrap();
        let mut suffixes = ["aaaa", "bbbb"].into_iter();

        let batch = create_unused_batch(dir.path(), "time", || {
            Ok(suffixes.next().unwrap().to_string())
        });

        assert_eq!(batch.unwrap(), dir.path().join("time-bbbb"));
        assert_eq!(fs::read_to_string(taken.join("old.txt")).unwrap(), "old");
    }

    #[cfg(feature = "move-tests")]
    #[test]
    fn gives_up_when_every_batch_name_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("time-aaaa")).unwrap();
        let mut attempts = 0;

        let batch = create_unused_batch(dir.path(), "time", || {
            attempts += 1;
            Ok("aaaa".to_string())
        });

        assert!(batch.unwrap_err().contains("unused batch name"));
        assert_eq!(attempts, BATCH_NAME_ATTEMPTS);
    }

    #[cfg(feature = "move-tests")]
    #[test]
    fn other_batch_errors_are_reported_without_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let mut attempts = 0;

        let batch = create_unused_batch(&missing, "time", || {
            attempts += 1;
            Ok("aaaa".to_string())
        });

        assert!(batch.unwrap_err().contains("cannot create"));
        assert_eq!(attempts, 1);
    }
}
