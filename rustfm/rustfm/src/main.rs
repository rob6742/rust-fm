// SPDX-License-Identifier: GPL-3.0-only
mod fsops;
mod tools;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use slint::{ModelRc, SharedString, VecModel};

slint::include_modules!();

#[derive(Default)]
struct State {
    dir: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Vec<fsops::Entry>,
    clipboard: Option<(PathBuf, bool)>,
    target: Option<PathBuf>,
    apps: Vec<PathBuf>,
}

type Shared = Rc<RefCell<State>>;

fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (bytes as f64, 0);
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}

fn refresh(ui: &App, state: &mut State) {
    let keep = selected(ui, state);
    let result = fsops::list(
        &state.dir,
        ui.get_show_hidden(),
        &ui.get_filter(),
        ui.get_sort_column(),
        ui.get_sort_asc(),
    );
    let mut empty = if ui.get_filter().is_empty() {
        "This folder is empty".to_string()
    } else {
        "No items match the filter".to_string()
    };
    state.entries = result.unwrap_or_else(|e| {
        empty = format!("Cannot read this folder: {e}. Check its permissions.");
        Vec::new()
    });
    ui.set_empty_message(empty.into());
    let rows: Vec<Row> = state
        .entries
        .iter()
        .map(|e| Row {
            name: e.name.to_string_lossy().as_ref().into(),
            size: if e.is_dir {
                "".into()
            } else {
                human(e.size).into()
            },
            kind: fsops::kind(e).into(),
            modified: e
                .modified
                .map(|t| {
                    chrono::DateTime::<chrono::Local>::from(t)
                        .format("%d/%m/%Y %H:%M")
                        .to_string()
                })
                .unwrap_or_default()
                .into(),
            folder: e.is_dir,
        })
        .collect();
    ui.set_count(rows.len() as i32);
    ui.set_rows(ModelRc::new(VecModel::from(rows)));
    let index = keep.and_then(|k| state.entries.iter().position(|e| e.path == k));
    ui.set_selected(index.map_or(-1, |i| i as i32));
    ui.set_path(state.dir.to_string_lossy().as_ref().into());
    ui.set_can_back(!state.back.is_empty());
    ui.set_can_forward(!state.forward.is_empty());
}

fn go(ui: &App, state: &mut State, dir: PathBuf) {
    if let Err(e) = std::fs::read_dir(&dir) {
        ui.set_status(format!("Cannot open {}: {e}", dir.display()).into());
        return;
    }
    if dir != state.dir {
        state.back.push(std::mem::replace(&mut state.dir, dir));
        state.forward.clear();
    }
    ui.set_filter(SharedString::new());
    ui.set_status(SharedString::new());
    refresh(ui, state);
}

fn selected(ui: &App, state: &State) -> Option<PathBuf> {
    usize::try_from(ui.get_selected())
        .ok()
        .and_then(|i| state.entries.get(i))
        .map(|e| e.path.clone())
}

/// Runs a long task off the UI thread, then reports and refreshes.
fn background(
    ui: &App,
    label: String,
    cancel: &Arc<AtomicBool>,
    job: impl FnOnce(&AtomicBool) -> std::io::Result<()> + Send + 'static,
) {
    ui.set_busy(true);
    ui.set_status(format!("{label}…").into());
    cancel.store(false, Ordering::Relaxed);
    let cancel = cancel.clone();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let message = match job(&cancel) {
            Ok(()) => format!("{label}: done"),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => format!("{label}: cancelled"),
            Err(e) => format!("{label} failed: {e}"),
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_busy(false);
            ui.set_status(message.into());
            ui.invoke_command("refresh".into(), "".into());
        });
    });
}

fn properties(ui: &App, path: PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        ui.set_status("Cannot read the properties of this item".into());
        return;
    };
    let date = |t: std::io::Result<std::time::SystemTime>| {
        t.map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%d/%m/%Y %H:%M").to_string())
            .unwrap_or_else(|_| "unknown".into())
    };
    let mode = meta.permissions().mode();
    let rwx: String = (0..9)
        .map(|i| if mode & (0o400 >> i) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' })
        .collect();
    let mut text = format!(
        "Name: {}\nLocation: {}\nType: {}\nModified: {}\nAccessed: {}\nPermissions: {rwx} ({:o})\nOwner: {}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        path.parent().unwrap_or(&path).display(),
        tools::mime_type(&path),
        date(meta.modified()),
        date(meta.accessed()),
        mode & 0o7777,
        tools::owner(&path),
    );
    if let Ok(link) = std::fs::read_link(&path) {
        text.push_str(&format!("\nLink to: {}", link.display()));
    }
    ui.set_details(text.into());
    ui.set_details_size("Size: calculating…".into());
    ui.set_dialog(4);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let bytes = tools::total_size(&path);
        let size = format!("Size: {} ({bytes} bytes)", human(bytes));
        let _ = weak.upgrade_in_event_loop(move |ui| ui.set_details_size(size.into()));
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = App::new()?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let start = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .and_then(|p| p.canonicalize().ok())
        .unwrap_or_else(|| home.clone());
    let state: Shared = Rc::new(RefCell::new(State {
        dir: start,
        ..Default::default()
    }));

    let mut places = vec![("Home", home.clone())];
    for name in [
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Music",
        "Videos",
    ] {
        if home.join(name).is_dir() {
            places.push((name, home.join(name)));
        }
    }
    places.push(("File System", "/".into()));
    ui.set_places(ModelRc::new(VecModel::from(
        places
            .iter()
            .map(|(n, p)| Place {
                name: (*n).into(),
                path: p.to_string_lossy().as_ref().into(),
            })
            .collect::<Vec<_>>(),
    )));

    let weak = ui.as_weak();
    let s = state.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    ui.on_command(move |cmd, arg| {
        let ui = weak.unwrap();
        // While a dialog is open, nothing behind it may act.
        if ui.get_dialog() != 0 && cmd != "confirm" {
            return;
        }
        let mut st = s.borrow_mut();
        match cmd.as_str() {
            "go" => go(&ui, &mut st, PathBuf::from(arg.as_str())),
            "back" => {
                if let Some(d) = st.back.pop() {
                    let old = std::mem::replace(&mut st.dir, d);
                    st.forward.push(old);
                    refresh(&ui, &mut st);
                }
            }
            "forward" => {
                if let Some(d) = st.forward.pop() {
                    let old = std::mem::replace(&mut st.dir, d);
                    st.back.push(old);
                    refresh(&ui, &mut st);
                }
            }
            "up" => {
                if let Some(p) = st.dir.parent().map(PathBuf::from) {
                    go(&ui, &mut st, p);
                }
            }
            "refresh" => refresh(&ui, &mut st),
            "sort" => {
                let col = arg.parse().unwrap_or(0);
                ui.set_sort_asc(col != ui.get_sort_column() || !ui.get_sort_asc());
                ui.set_sort_column(col);
                refresh(&ui, &mut st);
            }
            "open" => {
                if let Some(p) = selected(&ui, &st) {
                    if p.is_dir() {
                        go(&ui, &mut st, p);
                    } else {
                        match Command::new("xdg-open").arg(&p).spawn() {
                            // Wait in another thread to avoid zombie processes.
                            Ok(mut child) => {
                                std::thread::spawn(move || child.wait());
                            }
                            Err(e) => ui.set_status(format!("Cannot open: {e}").into()),
                        }
                    }
                }
            }
            "copy" | "cut" => {
                if let Some(p) = selected(&ui, &st) {
                    ui.set_status(
                        format!(
                            "{}: {}",
                            if cmd == "cut" { "Cut" } else { "Copied" },
                            p.display()
                        )
                        .into(),
                    );
                    st.clipboard = Some((p, cmd == "cut"));
                    ui.set_can_paste(true);
                }
            }
            "paste" => {
                if let (false, Some((source, cut))) = (ui.get_busy(), st.clipboard.clone()) {
                    if cut {
                        st.clipboard = None;
                        ui.set_can_paste(false);
                    }
                    let dir = st.dir.clone();
                    ui.set_busy(true);
                    ui.set_status("Working…".into());
                    cancel.store(false, Ordering::Relaxed);
                    let cancel = cancel.clone();
                    let weak = ui.as_weak();
                    std::thread::spawn(move || {
                        let mut items = 0u64;
                        let progress = weak.clone();
                        let result = fsops::paste(&source, &dir, cut, &mut || {
                            items += 1;
                            if items.is_multiple_of(25) {
                                let _ = progress.upgrade_in_event_loop(move |ui| {
                                    if ui.get_busy() {
                                        ui.set_status(format!("Copying… {items} items").into());
                                    }
                                });
                            }
                            !cancel.load(Ordering::Relaxed)
                        });
                        let message = match result {
                            Ok(()) => "Done".to_string(),
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                                "Cancelled. The partial copy was removed.".to_string()
                            }
                            Err(e) => format!(
                                "Could not paste {}: {e}. Check permissions and free space.",
                                source.display()
                            ),
                        };
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            ui.set_busy(false);
                            ui.set_status(message.into());
                            ui.invoke_command("refresh".into(), "".into());
                        });
                    });
                }
            }
            "prepare" => {
                let path = selected(&ui, &st);
                let apps = path.as_deref().filter(|p| p.is_file()).map(tools::apps_for).unwrap_or_default();
                let names: Vec<SharedString> = apps.iter().map(|a| a.0.as_str().into()).collect();
                st.apps = apps.into_iter().map(|a| a.1).collect();
                ui.set_apps(ModelRc::new(VecModel::from(names)));
                ui.set_can_extract(path.as_deref().is_some_and(tools::can_extract));
            }
            "open-with" => {
                let app = arg.parse::<usize>().ok().and_then(|i| st.apps.get(i));
                if let (Some(app), Some(path)) = (app, selected(&ui, &st)) && let Err(e) = tools::open_with(app, &path) {
                    ui.set_status(format!("Cannot open: {e}").into());
                }
            }
            "extract" => {
                if let (false, Some(path)) = (ui.get_busy(), selected(&ui, &st)) {
                    background(&ui, "Extracting".into(), &cancel, move |c| tools::extract(&path, c));
                }
            }
            "compress" => {
                if let (false, Some(path)) = (ui.get_busy(), selected(&ui, &st)) {
                    let format = arg.to_string();
                    background(&ui, "Compressing".into(), &cancel, move |c| tools::compress(&path, &format, c));
                }
            }
            "properties" => {
                if let Some(path) = selected(&ui, &st) {
                    properties(&ui, path);
                }
            }
            "cancel" => cancel.store(true, Ordering::Relaxed),
            "ask-new" => {
                ui.set_input("New folder".into());
                ui.set_dialog(1);
            }
            "ask-rename" | "ask-trash" => {
                if let Some(p) = selected(&ui, &st) {
                    ui.set_input(
                        p.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .as_ref()
                            .into(),
                    );
                    st.target = Some(p);
                    ui.set_dialog(if cmd == "ask-rename" { 2 } else { 3 });
                }
            }
            "confirm" => {
                let dialog = ui.get_dialog();
                let what = st
                    .target
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| arg.to_string());
                let result = match (dialog, st.target.take()) {
                    (1, _) => fsops::new_folder(&st.dir, &arg),
                    (2, Some(p)) => fsops::rename(&p, &arg),
                    (3, Some(p)) => fsops::trash(&p),
                    _ => Ok(()),
                };
                ui.set_dialog(0);
                refresh(&ui, &mut st);
                ui.set_status(
                    result
                        .err()
                        .map(|e| {
                            let action = match dialog {
                                1 => "create",
                                2 => "rename",
                                _ => "move to trash",
                            };
                            format!(
                                "Could not {action} {what}: {e}. Check the name and permissions."
                            )
                        })
                        .unwrap_or_default()
                        .into(),
                );
            }
            _ => {}
        }
    });

    let formats: Vec<SharedString> = tools::formats().into_iter().map(SharedString::from).collect();
    ui.set_formats(ModelRc::new(VecModel::from(formats)));
    refresh(&ui, &mut state.borrow_mut());
    ui.run()
}
