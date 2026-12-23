# rust-fm
a windows 11 Explorer-style file manager for Linux, written in Rust with the Slint toolkit.
# RustFM

An Explorer-style file manager for Linux, written in Rust with the [Slint](https://slint.dev) toolkit.

RustFM aims to feel familiar to people coming from Windows Explorer: an address bar, back/forward/up navigation, a sidebar of common folders, a details view with sortable columns, and the usual shortcuts (F2, F5, Del, Ctrl+C/X/V).

> **Status: early development (0.1.1).** It builds and its core file operations are tested, but the interface has been checked only with keyboard input on a virtual display. Expect rough edges.

## Features

- Address bar (type a path and press Enter), back, forward, and up buttons
- Sidebar with Home, common folders (Desktop, Documents, Downloads, Pictures, Music, Videos) and the root filesystem
- Details view with Name, Modified, Type, and Size columns; click a header to sort, click again to reverse
- Folders are listed first; hidden files can be shown or hidden
- Filter box that narrows the current folder by name
- Keyboard navigation with the arrow keys; the selection scrolls into view
- Open with: lists the applications registered for the file type
- Compress to zip, 7z or tar.gz, and extract archives into a new folder, using the tools already installed
- Properties: type, size, dates, permissions and owner
- Create, rename, copy, cut, paste, and move to trash
- Pasting never overwrites: a conflicting name becomes `name (2).ext`
- Copy and move run in a background thread; a copy can be cancelled between files
- Deletion goes to the system trash through `gio trash`
- Empty folder, no-match filter, and unreadable folder each show a specific message
- Right click to show more options

## Requirements

- Linux
- Rust stable (tested with 1.97)
- A C toolchain, `pkg-config`, and fontconfig headers
- Runtime tools: `gio` (from GLib, for the trash) and `xdg-open` (to open files)

On Debian or Ubuntu:

```
sh
sudo apt install build-essential pkg-config libfontconfig-dev libglib2.0-bin xdg-utils
```
On RHEL or Fedora
```
sh
sudo dnf config-manager --set-enabled crb # RHEL 9
sudo dnf groupinstall -y "Development Tools"
sudo dnf install -y pkgconf-pkg-config fontconfig-devel glib2 xdg-utils
```
On Arch
```
sh
sudo pacman -S --needed base-devel pkgconf fontconfig glib2 xdg-utils
```
On Gentoo
```
sh
sudo emerge --ask dev-util/pkgconf media-libs/fontconfig dev-libs/glib x11-misc/xdg-utils
```
On Void Linux
```
sh
sudo xbps-install -S base-devel pkg-config fontconfig-devel glib xdg-utils
```
Optional, for archives: `zip`, `unzip`, `7z` (7-Zip), `unrar` and `tar`. The menu offers only what is installed.

## Build and run

```
sh
git clone https://github.com/rob6742/rust-fm.git
cd rust-fm
cd rustfm
cargo run --release                 # opens your home folder
```

Run the tests with:

```
sh
cargo test
```

## Keyboard shortcuts

| Key | Action |
|---|---|
| Enter | Open the selected folder or file |
| Double-click | Open |
| Backspace | Go up one level |
| Alt + Left / Right | Back / forward |
| Up / Down | Move the selection |
| Ctrl + C | Copy |
| Ctrl + X | Cut |
| Ctrl + V | Paste into the current folder |
| F2 | Rename |
| Delete | Move to trash (asks first) |
| F5 | Refresh |
| Alt + Enter | Properties |
| Esc | Close a dialog |

Every shortcut also has a button or control in the window.

## Project layout

```
src/fsops.rs   File operations with no UI code: listing, create, rename,
               paste, cancel, trash. Unit tested with temporary directories.
src/main.rs    Application state and command handling. Runs long copies
               on a background thread and reports progress to the UI.
ui/app.slint   The window: toolbar, sidebar, file list, dialogs.
build.rs       Compiles ui/app.slint at build time.
```

## Limitations

RustFM does not yet have:

- Multiple selection (only one item at a time)
- Drag and drop
- Thumbnails or file previews
- Recursive search
- Tabs
- A percentage progress bar, or cancelling in the middle of a large file
- Clipboard integration with other applications (the clipboard is internal to RustFM)
- Remote filesystems or mounted network shares, which are untested
- Localization: the interface is currently in English

Folder listing runs on the interface thread, so very large folders or slow disks can make the window pause.

## Known issues

- `cargo audit` reports some dependencies as unmaintained (for example `bincode`, `chrono`, `zvariant`). These are warnings, not known vulnerabilities. Most come through Slint; the project accepts them for now.
- The interface has been tested with keyboard input only. Mouse behavior, screen readers, dark theme, and small window sizes still need manual testing.

## Contributing

Issues and pull requests are welcome. Before opening a pull request, run `cargo fmt`, `cargo clippy --all-targets`, and `cargo test`. Keep file system logic in `src/fsops.rs` so it stays testable without a window.

## License

RustFM is free software under the **GNU General Public License v3.0 only** (GPL-3.0-only). See [LICENSE](LICENSE).

This project uses Slint under its GPL-3.0 option, which is why the program is distributed under GPLv3. Slint is also available under other licenses; check [slint.dev](https://slint.dev) for its current terms.
