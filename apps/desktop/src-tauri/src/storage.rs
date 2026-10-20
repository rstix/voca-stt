//! Reading and writing small JSON files (settings, recent dictations) in the app's config folder.

use serde::{Serialize, de::DeserializeOwned};
use std::{fs, io, path::Path};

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
    fs::write(&tmp, bytes).map_err(|err| format!("Could not write {}: {err}", tmp.display()))?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .map_err(|err| format!("Could not protect {}: {err}", tmp.display()))?;
    }
    #[cfg(not(unix))]
    let _ = private;
    fs::rename(&tmp, path).map_err(|err| format!("Could not save {}: {err}", path.display()))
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
        write_private_json(&path, &"secret").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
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
