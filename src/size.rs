use std::fs;
use std::io;
use std::path::Path;

const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
const UNIT_STEP: f64 = 1000.0;

/// Adds up the files at a path. Symlinks count as links and are not followed.
pub fn bytes_in(path: &Path) -> io::Result<u64> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }

    let mut total = 0;
    let mut folders = vec![path.to_path_buf()];

    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                folders.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    Ok(total)
}

/// Formats a size the way Finder does, in steps of 1000.
pub fn describe(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return "size unknown".to_string();
    };

    let mut value = bytes as f64;
    let mut unit = UNITS[0];

    for larger in &UNITS[1..] {
        if value < UNIT_STEP {
            break;
        }
        value /= UNIT_STEP;
        unit = larger;
    }

    if unit == UNITS[0] {
        format!("{bytes} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn adds_up_nested_files_without_following_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir_all(folder.join("a/b")).unwrap();
        fs::write(folder.join("one"), "1").unwrap();
        fs::write(folder.join("a/b/three"), "333").unwrap();
        fs::write(dir.path().join("large"), vec![0; 5000]).unwrap();
        symlink("../large", folder.join("link")).unwrap();
        let link_len = "../large".len() as u64;

        assert_eq!(bytes_in(&folder).unwrap(), 4 + link_len);
        assert_eq!(bytes_in(&folder.join("link")).unwrap(), link_len);
        assert_eq!(bytes_in(&dir.path().join("large")).unwrap(), 5000);
        assert!(bytes_in(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn describes_sizes_in_steps_of_1000() {
        for (bytes, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (1_500_000, "1.5 MB"),
            (12_345_678_901, "12.3 GB"),
            (5_000_000_000_000_000, "5000.0 TB"),
        ] {
            assert_eq!(describe(Some(bytes)), expected);
        }
        assert_eq!(describe(None), "size unknown");
    }
}
