use std::fs::{Metadata, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::agents::Agent;
use crate::clock;

const FILE_NAME: &str = "MANIFEST.json";
const PRIVATE_FILE_MODE: u32 = 0o600;

#[derive(Serialize)]
struct Manifest<'a> {
    put_out_at: String,
    reason: Option<&'a str>,
    agents: &'a [Agent],
    items: &'a [Entry],
}

/// Where one item came from and where it goes
#[derive(Serialize)]
pub struct Entry {
    pub source: PathBuf,
    pub path_in_batch: PathBuf,
    pub kind: Kind,
    /// Missing when part of a folder could not be read
    pub bytes: Option<u64>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Folder,
    Symlink,
    Other,
}

impl Kind {
    pub fn of(metadata: &Metadata) -> Kind {
        if metadata.is_symlink() {
            Kind::Symlink
        } else if metadata.is_dir() {
            Kind::Folder
        } else if metadata.is_file() {
            Kind::File
        } else {
            Kind::Other
        }
    }
}

/// Records every planned item in the batch.
// This must finish before the first move, so an interrupted `put` never leaves
//  an item without a record. An entry can therefore name an item that did not move.
// The batch itself shows which ones did.
pub fn write(
    batch: &Path,
    items: &[Entry],
    reason: Option<&str>,
    agents: &[Agent],
) -> io::Result<()> {
    let manifest = Manifest {
        put_out_at: clock::local_time(clock::ISO_8601)?,
        reason,
        agents,
        items,
    };
    let mut text = serde_json::to_string_pretty(&manifest)?;
    text.push('\n');

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE_MODE)
        .open(batch.join(FILE_NAME))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn an_existing_manifest_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "old").unwrap();

        assert!(write(dir.path(), &[], None, &[]).is_err());

        let content = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(content, "old");
    }

    #[test]
    fn the_manifest_is_readable_json() {
        let dir = tempfile::tempdir().unwrap();
        let entry = Entry {
            source: PathBuf::from("/w/app/dist"),
            path_in_batch: PathBuf::from("files/dist"),
            kind: Kind::Folder,
            bytes: Some(12),
        };

        let agent = Agent {
            client: "codex".to_string(),
            session: None,
        };
        write(dir.path(), &[entry], Some("old build"), &[agent]).unwrap();

        let content = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        let (time_line, rest) = content.split_once(",\n").unwrap();
        assert!(
            time_line.starts_with("{\n  \"put_out_at\": \"2"),
            "{time_line}"
        );
        assert_eq!(
            rest,
            r#"  "reason": "old build",
  "agents": [
    {
      "client": "codex",
      "session": null
    }
  ],
  "items": [
    {
      "source": "/w/app/dist",
      "path_in_batch": "files/dist",
      "kind": "folder",
      "bytes": 12
    }
  ]
}
"#
        );
    }
}
