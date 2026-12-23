// SPDX-License-Identifier: GPL-3.0-only
//! Integration with programs installed on the system: archivers and applications.
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::fsops;

fn installed(program: &str) -> bool {
    env::var_os("PATH").is_some_and(|p| env::split_paths(&p).any(|d| d.join(program).is_file()))
}

fn first(programs: &[&'static str]) -> Option<&'static str> {
    programs.iter().copied().find(|p| installed(p))
}

/// Archive formats that can be created with the installed tools.
pub fn formats() -> Vec<&'static str> {
    let mut list = Vec::new();
    if installed("zip") {
        list.push("zip");
    }
    if first(&["7z", "7zz", "7za"]).is_some() {
        list.push("7z");
    }
    if installed("tar") {
        list.push("tar.gz");
    }
    list
}

const TARS: [&str; 7] = [".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst"];

/// Command that extracts `archive` into the current directory, if a tool exists.
fn extractor(archive: &Path) -> Option<Command> {
    let name = archive.file_name()?.to_string_lossy().to_lowercase();
    let seven = first(&["7z", "7zz", "7za"]);
    let (program, args): (&str, &[&str]) = if TARS.iter().any(|x| name.ends_with(x)) {
        (first(&["tar"])?, &["-xf"])
    } else if name.ends_with(".zip") {
        match first(&["unzip"]) {
            Some(p) => (p, &["-q", "-P", ""]),
            None => (seven?, &["x", "-p"]),
        }
    } else if name.ends_with(".7z") {
        (seven?, &["x", "-p"])
    } else if name.ends_with(".rar") {
        match first(&["unrar"]) {
            Some(p) => (p, &["x", "-p-"]),
            None => (seven?, &["x", "-p"]),
        }
    } else {
        return None;
    };
    let mut command = Command::new(program);
    command.args(args).arg(archive);
    Some(command)
}

pub fn can_extract(path: &Path) -> bool {
    path.is_file() && extractor(path).is_some()
}

/// Runs a command without a terminal, killing it if `cancel` is set.
fn run(mut command: Command, cancel: &AtomicBool) -> io::Result<()> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    let mut pipe = child.stderr.take();
    // Drained on another thread so that a chatty tool never blocks.
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(p) = pipe.as_mut() {
            let _ = p.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).trim().to_string()
    });
    loop {
        if let Some(status) = child.try_wait()? {
            let text = errors.join().unwrap_or_default();
            if status.success() {
                return Ok(());
            }
            let last = text.lines().last().unwrap_or("the archive tool failed");
            return Err(io::Error::other(last.to_string()));
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(ErrorKind::Interrupted, "cancelled"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Extracts into a new folder next to the archive, so nothing is overwritten.
pub fn extract(archive: &Path, cancel: &AtomicBool) -> io::Result<()> {
    let mut command = extractor(archive).ok_or_else(|| io::Error::other("no tool installed for this archive"))?;
    let dir = archive.parent().ok_or_else(|| io::Error::other("no parent folder"))?;
    let mut name = PathBuf::from(archive.file_stem().unwrap_or_default());
    if name.extension().is_some_and(|x| x == "tar") {
        name.set_extension("");
    }
    let target = fsops::free_path(dir, &name)?;
    fs::create_dir(&target)?;
    command.current_dir(&target);
    let result = run(command, cancel);
    if result.is_err() {
        let _ = fs::remove_dir_all(&target);
    }
    result
}

/// Creates `name.<format>` next to `source`, never replacing an existing file.
pub fn compress(source: &Path, format: &str, cancel: &AtomicBool) -> io::Result<()> {
    let dir = source.parent().ok_or_else(|| io::Error::other("cannot compress this item"))?;
    let name = source.file_name().ok_or_else(|| io::Error::other("no file name"))?;
    let mut archive: OsString = name.to_os_string();
    archive.push(format!(".{format}"));
    let target = fsops::free_path(dir, Path::new(&archive))?;
    // The "./" prefix stops names starting with "-" or "@" being read as options.
    let item = Path::new(".").join(name);
    let mut command = match format {
        "zip" => {
            let mut c = Command::new("zip");
            c.args(["-q", "-r", "-y"]).arg(&target).arg(&item);
            c
        }
        "7z" => {
            let mut c = Command::new(first(&["7z", "7zz", "7za"]).ok_or_else(|| io::Error::other("7z not installed"))?);
            c.arg("a").arg(&target).arg(&item);
            c
        }
        _ => {
            let mut c = Command::new("tar");
            c.arg("-czf").arg(&target).arg(&item);
            c
        }
    };
    command.current_dir(dir);
    let result = run(command, cancel);
    if result.is_err() {
        let _ = fs::remove_file(&target);
    }
    result
}

fn output(program: &str, args: &[&str], path: Option<&Path>) -> String {
    let mut command = Command::new(program);
    command.env("LC_ALL", "C").args(args);
    if let Some(p) = path {
        command.arg(p);
    }
    command.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

pub fn mime_type(path: &Path) -> String {
    output("gio", &["info", "-a", "standard::content-type"], Some(path))
        .lines()
        .find_map(|l| l.trim().strip_prefix("standard::content-type: ").map(str::to_string))
        .unwrap_or_default()
}

fn desktop_file(id: &str) -> Option<PathBuf> {
    let home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let system = env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter().chain(env::split_paths(&system)).map(|d| d.join("applications").join(id)).find(|p| p.is_file())
}

fn display_name(text: &str) -> Option<String> {
    text.lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.strip_prefix("Name=").map(str::to_string))
}

/// Applications registered for the file's type, the default one first.
pub fn apps_for(path: &Path) -> Vec<(String, PathBuf)> {
    let mime = mime_type(path);
    if mime.is_empty() {
        return Vec::new();
    }
    let mut ids: Vec<String> = Vec::new();
    for line in output("gio", &["mime", &mime], None).lines() {
        // Matches both "Default application for ...: x.desktop" and the indented lists.
        if let Some(id) = line.split_whitespace().last().filter(|w| w.ends_with(".desktop")) && !ids.iter().any(|i| i == id) {
            ids.push(id.to_string());
        }
    }
    ids.iter()
        .filter_map(|id| {
            let file = desktop_file(id)?;
            let name = display_name(&fs::read_to_string(&file).ok()?)?;
            Some((name, file))
        })
        .take(10)
        .collect()
}

pub fn open_with(desktop: &Path, file: &Path) -> io::Result<()> {
    let mut child = Command::new("gio").arg("launch").arg(desktop).arg(file).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn folder_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    let Ok(items) = fs::read_dir(path) else { return 0 };
    items.flatten().map(|i| folder_size(&i.path())).sum()
}

/// Total bytes of a file, or of everything inside a folder (links are not followed).
pub fn total_size(path: &Path) -> u64 {
    folder_size(path)
}

pub fn owner(path: &Path) -> String {
    output("stat", &["-c", "%U:%G", "--"], Some(path)).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compress_then_extract_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("-data");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        let no = AtomicBool::new(false);
        for format in formats() {
            compress(&folder, format, &no).unwrap();
            let archive = d.path().join(format!("-data.{format}"));
            extract(&archive, &no).unwrap();
        }
        assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "hello");
        assert!(d.path().join("-data (2)/-data/a.txt").exists());
    }

    #[test]
    fn reads_application_name() {
        let text = "[Desktop Entry]\nName=Editor\n[Desktop Action x]\nName=Other\n";
        assert_eq!(display_name(text).as_deref(), Some("Editor"));
    }
}
