// SPDX-License-Identifier: GPL-3.0-only
//! Filesystem operations, independent of the UI.
use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

pub struct Entry {
    pub name: OsString,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Lists a directory. `column`: 0 = name, 1 = size, 2 = type, 3 = date.
pub fn list(
    dir: &Path,
    hidden: bool,
    filter: &str,
    column: i32,
    asc: bool,
) -> io::Result<Vec<Entry>> {
    let filter = filter.to_lowercase();
    let mut out = Vec::new();
    for item in fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name();
        let text = name.to_string_lossy().to_lowercase();
        if (!hidden && text.starts_with('.')) || !text.contains(&filter) {
            continue;
        }
        let path = item.path();
        // Follow links so that a link to a folder opens as a folder.
        let Ok(meta) = fs::metadata(&path).or_else(|_| fs::symlink_metadata(&path)) else {
            continue;
        };
        out.push(Entry {
            name,
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified: meta.modified().ok(),
            path,
        });
    }
    out.sort_by_cached_key(|e| e.name.to_string_lossy().to_lowercase());
    match column {
        1 => out.sort_by_key(|e| e.size),
        2 => out.sort_by_key(kind),
        3 => out.sort_by_key(|e| e.modified),
        _ => {}
    }
    if !asc {
        out.reverse();
    }
    out.sort_by_key(|e| !e.is_dir); // folders always first
    Ok(out)
}

pub fn kind(e: &Entry) -> String {
    if e.is_dir {
        return "Folder".into();
    }
    match e.path.extension() {
        Some(x) => format!("{} file", x.to_string_lossy().to_uppercase()),
        None => "File".into(),
    }
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn check_name(name: &str) -> io::Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(io::Error::new(ErrorKind::InvalidInput, "invalid name"));
    }
    Ok(())
}

pub fn new_folder(dir: &Path, name: &str) -> io::Result<()> {
    check_name(name)?;
    fs::create_dir(dir.join(name))
}

pub fn rename(path: &Path, name: &str) -> io::Result<()> {
    check_name(name)?;
    let target = path.with_file_name(name);
    if exists(&target) {
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "name already in use",
        ));
    }
    fs::rename(path, target)
}

/// Returns a destination in `dir` that does not overwrite anything.
pub fn free_path(dir: &Path, source: &Path) -> io::Result<PathBuf> {
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "no file name"))?;
    let mut target = dir.join(name);
    let stem = source.file_stem().unwrap_or(name).to_os_string();
    let mut n = 2;
    while exists(&target) {
        let mut next = stem.clone();
        next.push(format!(" ({n})"));
        if let Some(ext) = source.extension() {
            next.push(".");
            next.push(ext);
        }
        target = dir.join(next);
        n += 1;
    }
    Ok(target)
}

/// `tick` is called before each item; returning false cancels the copy.
fn copy_tree(from: &Path, to: &Path, tick: &mut dyn FnMut() -> bool) -> io::Result<()> {
    if !tick() {
        return Err(io::Error::new(ErrorKind::Interrupted, "cancelled"));
    }
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        symlink(fs::read_link(from)?, to)
    } else if meta.is_dir() {
        fs::create_dir(to)?;
        for item in fs::read_dir(from)? {
            let item = item?;
            copy_tree(&item.path(), &to.join(item.file_name()), tick)?;
        }
        fs::set_permissions(to, meta.permissions())
    } else if meta.is_file() {
        fs::copy(from, to).map(|_| ())
    } else {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "special file cannot be copied",
        ))
    }
}

pub fn paste(
    source: &Path,
    dir: &Path,
    cut: bool,
    tick: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    if cut && source.parent() == Some(dir) {
        return Ok(());
    }
    let real_source = fs::symlink_metadata(source)?;
    if real_source.is_dir() && dir.canonicalize()?.starts_with(source.canonicalize()?) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "cannot paste a folder into itself",
        ));
    }
    let target = free_path(dir, source)?;
    if !cut {
        return copy_new(source, &target, tick);
    }
    match fs::rename(source, &target) {
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {
            // The source is removed only after the whole copy succeeds.
            copy_new(source, &target, tick)?;
            if real_source.is_dir() {
                fs::remove_dir_all(source)
            } else {
                fs::remove_file(source)
            }
        }
        result => result,
    }
}

/// Copies to a destination that did not exist, removing the partial copy on failure.
fn copy_new(from: &Path, to: &Path, tick: &mut dyn FnMut() -> bool) -> io::Result<()> {
    let result = copy_tree(from, to, tick);
    if matches!(&result, Err(e) if e.kind() != ErrorKind::AlreadyExists) {
        let is_dir = fs::symlink_metadata(to)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        let _ = if is_dir {
            fs::remove_dir_all(to)
        } else {
            fs::remove_file(to)
        };
    }
    result
}

pub fn trash(path: &Path) -> io::Result<()> {
    let out = Command::new("gio")
        .arg("trash")
        .arg("--")
        .arg(path)
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a.txt");
        fs::write(&file, "x").unwrap();
        paste(&file, d.path(), false, &mut || true).unwrap();
        assert!(d.path().join("a (2).txt").exists());
    }

    #[test]
    fn rejects_folder_into_itself() {
        let d = tempfile::tempdir().unwrap();
        new_folder(d.path(), "a").unwrap();
        let a = d.path().join("a");
        assert!(paste(&a, &a, false, &mut || true).is_err());
    }

    #[test]
    fn cancel_removes_partial_copy() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        fs::create_dir(&a).unwrap();
        fs::write(a.join("f"), "x").unwrap();
        let mut calls = 0;
        let result = paste(&a, d.path(), false, &mut || {
            calls += 1;
            calls < 2
        });
        assert!(result.is_err());
        assert!(!d.path().join("a (2)").exists());
        assert!(a.join("f").exists());
    }

    #[test]
    fn rename_keeps_existing_files() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), "1").unwrap();
        fs::write(d.path().join("b"), "2").unwrap();
        assert!(rename(&d.path().join("a"), "b").is_err());
        assert!(rename(&d.path().join("a"), "../c").is_err());
        assert_eq!(fs::read_to_string(d.path().join("b")).unwrap(), "2");
    }
}
