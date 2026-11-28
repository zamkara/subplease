//! Discovery of video files under a target path.
//!
//! Rules: entries are visited in sorted order; hidden files and folders are
//! skipped; symlinked folders are followed only when they resolve inside the
//! target (which also prevents cycles); extensions match case-insensitively.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "mpg", "mpeg", "flv", "ogm",
];

/// Suffix of temporary files written by subplease.
pub const TEMP_SUFFIX: &str = ".subplease-tmp";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    Unreadable(String),
    OutsideTarget,
    Sample,
}

#[derive(Debug, Default)]
pub struct Discovery {
    pub videos: Vec<PathBuf>,
    pub skipped: Vec<(PathBuf, Skipped)>,
    /// Leftover temporary files from an interrupted run.
    pub stale_temp: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum ScanError {
    Inaccessible(PathBuf, io::Error),
    UnsupportedFile(PathBuf),
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.iter().any(|v| v.eq_ignore_ascii_case(e)))
}

fn is_sample(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    stem == "sample"
        || [".sample", "-sample", " sample", "_sample"]
            .iter()
            .any(|s| stem.ends_with(s))
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// Find videos under `target` (a file or a folder).
pub fn discover(target: &Path) -> Result<Discovery, ScanError> {
    let meta =
        fs::metadata(target).map_err(|e| ScanError::Inaccessible(target.to_path_buf(), e))?;
    let mut found = Discovery::default();
    if !meta.is_dir() {
        if !is_video(target) {
            return Err(ScanError::UnsupportedFile(target.to_path_buf()));
        }
        found.videos.push(target.to_path_buf());
        return Ok(found);
    }
    let root =
        fs::canonicalize(target).map_err(|e| ScanError::Inaccessible(target.to_path_buf(), e))?;
    fs::read_dir(target).map_err(|e| ScanError::Inaccessible(target.to_path_buf(), e))?;
    let mut visited = HashSet::new();
    visited.insert(root.clone());
    walk(target, &root, &mut visited, &mut found);
    found.videos.sort();
    Ok(found)
}

fn walk(dir: &Path, root: &Path, visited: &mut HashSet<PathBuf>, found: &mut Discovery) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            found
                .skipped
                .push((dir.to_path_buf(), Skipped::Unreadable(e.to_string())));
            return;
        }
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) => paths.push(e.path()),
            Err(e) => found
                .skipped
                .push((dir.to_path_buf(), Skipped::Unreadable(e.to_string()))),
        }
    }
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if hidden(&name) {
            if name.ends_with(TEMP_SUFFIX) {
                found.stale_temp.push(path);
            }
            continue;
        }
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                // Dangling symlinks and permission problems are reported.
                if is_video(&path) || path.is_symlink() {
                    found
                        .skipped
                        .push((path, Skipped::Unreadable(e.to_string())));
                }
                continue;
            }
        };
        if meta.is_dir() {
            match fs::canonicalize(&path) {
                Ok(real) if !real.starts_with(root) => {
                    found.skipped.push((path, Skipped::OutsideTarget))
                }
                Ok(real) => {
                    if visited.insert(real) {
                        walk(&path, root, visited, found);
                    }
                }
                Err(e) => found
                    .skipped
                    .push((path, Skipped::Unreadable(e.to_string()))),
            }
        } else if is_video(&path) {
            if is_sample(&path) {
                found.skipped.push((path, Skipped::Sample));
            } else {
                found.videos.push(path);
            }
        }
    }
}
