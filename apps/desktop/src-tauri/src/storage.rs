//! Reading and writing small JSON files (settings, recent dictations) in the app's config folder.

use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Reads `path` as JSON. A missing or unreadable file yields `None` so the caller can fall back to
/// defaults; problems are logged without the file's contents.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            log::warn!("Could not read {}: {err}", path.display());
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(err) => {
            log::warn!("Ignoring malformed {}: {err}", path.display());
            None
        }
    }
}

/// Like [`write_json`], but the file is readable only by the current user (for secrets).
pub fn write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    write(path, value, true)
}

/// Writes `value` as JSON. The data goes to a temporary file first and is then renamed into
/// place, so a crash mid-write never leaves a half-written file behind.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    write(path, value, false)
}

fn write<T: Serialize>(path: &Path, value: &T, private: bool) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|err| format!("Could not create {}: {err}", dir.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|err| err.to_string())?;
    let tmp = path.with_extension("json.tmp");
    write_new_file(&tmp, &bytes, private)
        .map_err(|err| format!("Could not write {}: {err}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|err| format!("Could not save {}: {err}", path.display()))
}

/// Writes `bytes` to a freshly created file. A private file is created owner-only (0600), so the
/// secret is never readable by others, not even for a moment. A leftover file from a crash is
/// removed first, because permissions are only set when a file is created. It isn't fsynced:
/// on macOS that is a full disk flush, and history is written during each dictation.
fn write_new_file(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!("voca-storage-test-{}", std::process::id()))
            .join(name)
    }

    #[test]
    fn round_trips_json() {
        let path = temp_path("round-trip.json");
        let value = BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)]);
        write_json(&path, &value).unwrap();
        assert_eq!(read_json::<BTreeMap<String, i32>>(&path), Some(value));
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_readable_only_by_the_owner() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("private.json");
        // A world-readable leftover from a crash must not keep its permissions.
        let leftover = path.with_extension("json.tmp");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&leftover, b"old").unwrap();
        fs::set_permissions(&leftover, fs::Permissions::from_mode(0o644)).unwrap();

        write_private_json(&path, &"secret").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read_json::<String>(&path).as_deref(), Some("secret"));
    }

    #[test]
    fn missing_or_malformed_files_read_as_none() {
        assert_eq!(read_json::<i32>(&temp_path("does-not-exist.json")), None);

        let path = temp_path("malformed.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{ not json").unwrap();
        assert_eq!(read_json::<i32>(&path), None);
    }
}
