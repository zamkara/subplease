//! Atomic writes and recoverable backups.

use crate::media::scan::TEMP_SUFFIX;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Hidden temporary file beside `dest`, recognisable by its suffix.
pub fn temp_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    dest.with_file_name(format!(".{name}{TEMP_SUFFIX}"))
}

fn open_new(path: &Path, mode: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    options.open(path)
}

fn sync_dir(dir: &Path) {
    // Directory fsync makes the rename durable on POSIX systems. Some
    // filesystems refuse it; the rename itself has already succeeded.
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Write `bytes` to `dest` atomically: a temp file in the same directory is
/// written, flushed and renamed over the destination. `mode` applies to
/// newly created files on Unix (existing permissions are kept otherwise).
pub fn write_atomic(dest: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let temp = temp_path(dest);
    match fs::remove_file(&temp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mode = existing_mode(dest).unwrap_or(mode);
    let result = (|| {
        let mut file = open_new(&temp, mode)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    if let Some(dir) = dest.parent() {
        sync_dir(if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        });
    }
    Ok(())
}

#[cfg(unix)]
fn existing_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn existing_mode(_: &Path) -> Option<u32> {
    None
}

/// Copy `path` to the first free `<path>.orig`, `<path>.orig.2`, ... and
/// return the backup path. Never overwrites an earlier backup.
pub fn backup(path: &Path) -> io::Result<PathBuf> {
    // Read first: a file that cannot be read must not leave an empty backup.
    let data = fs::read(path)?;
    let base = path.as_os_str().to_owned();
    for n in 1..=999 {
        let mut candidate = base.clone();
        candidate.push(if n == 1 {
            ".orig".to_owned()
        } else {
            format!(".orig.{n}")
        });
        let candidate = PathBuf::from(candidate);
        let mode = existing_mode(path).unwrap_or(0o644);
        match open_new(&candidate, mode) {
            Ok(mut out) => {
                let written = out.write_all(&data).and_then(|()| out.sync_all());
                if let Err(e) = written {
                    // Never leave an incomplete backup that looks complete.
                    let _ = fs::remove_file(&candidate);
                    return Err(e);
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many backups",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("subplease-fsio-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_write_replaces_and_cleans_temp() {
        let dir = tempdir("atomic");
        let dest = dir.join("[x] vidéo.id.srt");
        fs::write(temp_path(&dest), b"stale").unwrap();
        write_atomic(&dest, b"one", 0o644).unwrap();
        write_atomic(&dest, b"two", 0o644).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"two");
        assert!(!temp_path(&dest).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_mode_is_applied_and_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir("mode");
        let dest = dir.join("config.toml");
        write_atomic(&dest, b"a", 0o600).unwrap();
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        write_atomic(&dest, b"b", 0o644).unwrap();
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn backups_never_overwrite() {
        let dir = tempdir("backup");
        let file = dir.join("a.srt");
        fs::write(&file, b"v1").unwrap();
        let b1 = backup(&file).unwrap();
        fs::write(&file, b"v2").unwrap();
        let b2 = backup(&file).unwrap();
        assert_eq!(b1, dir.join("a.srt.orig"));
        assert_eq!(b2, dir.join("a.srt.orig.2"));
        assert_eq!(fs::read(b1).unwrap(), b"v1");
        assert_eq!(fs::read(b2).unwrap(), b"v2");
        fs::remove_dir_all(dir).unwrap();
    }
}
