use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Moves `from` to `to` and fails if `to` already exists, even as an empty folder
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let from = to_c_string(from)?;
    let to = to_c_string(to)?;

    // SAFETY: both pointers come from live NUL-terminated strings that outlive the call
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn to_c_string(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

#[cfg(all(test, feature = "move-tests"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn existing_destination_file_is_an_error_and_both_sides_are_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.txt");
        let destination = dir.path().join("destination.txt");
        fs::write(&source, "source").unwrap();
        fs::write(&destination, "destination").unwrap();

        assert!(rename_no_replace(&source, &destination).is_err());

        assert_eq!(fs::read_to_string(&source).unwrap(), "source");
        assert_eq!(fs::read_to_string(&destination).unwrap(), "destination");
    }

    #[test]
    fn existing_empty_destination_folder_is_an_error_and_both_sides_are_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let destination = dir.path().join("destination");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("inner.txt"), "inner").unwrap();
        fs::create_dir(&destination).unwrap();

        assert!(rename_no_replace(&source, &destination).is_err());

        assert_eq!(
            fs::read_to_string(source.join("inner.txt")).unwrap(),
            "inner"
        );
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
    }

    #[test]
    fn missing_destination_is_moved_into_place() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.txt");
        let destination = dir.path().join("destination.txt");
        fs::write(&source, "source").unwrap();

        rename_no_replace(&source, &destination).unwrap();

        assert!(!source.exists());
        assert_eq!(fs::read_to_string(&destination).unwrap(), "source");
    }
}
