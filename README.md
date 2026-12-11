# FolderSize

A fast, cross-platform **folder size analyzer** written in Rust with [egui](https://github.com/emilk/egui) / eframe.
It shows where the space on your disk actually goes: a folder tree sorted by size, with size bars, a
file-type chart and an explorer-style file list — on Windows, macOS and Linux.

한국어 문서: **[README.ko.md](README.ko.md)**

![Folder tree and category chart](docs/screenshot-chart.png)

## Features

**Folder tree (left)**
- Recursive size of every folder, sorted largest first.
- Click the `▶` arrow to expand a folder and see the size of each sub-folder and file.
- Every row has a size bar for its share of the parent folder, the exact size (`213 KB`,
  `1.4 GB`) and that share as a percentage.
- Results stream in while the folder is being scanned, so you never stare at an empty window.
- Sub-trees are sized in parallel (one worker per top-level folder); symlinks / junctions are
  not followed, so scans cannot loop.

**Chart tab (right)**
- Donut chart of the selected folder's content grouped by file type:
  Documents, Images, Video, Audio, Code, Archives, System and Other.
- Hover a slice to see its name and size in the middle of the chart; the legend lists every
  category with size and share.
- **Click a category** (slice or legend row) to open the file list for it: the chart moves up
  and the largest files of that category appear below, with their folder, a size bar and the
  exact size. The `✕` button (or `Esc`) closes the list and the chart moves back to the centre.

**Files tab (right)**
- Explorer-like list of the selected folder: name, type, size bar and exact size.
- Click a row to inspect it, double-click a folder to open it in the tree.

**Index cache (makes revisiting a folder instant)**
- Every scanned folder is written to an index file, so opening the same folder again does not
  walk the disk again — the tree appears immediately.
- *Rescan* (`F5`) always re-reads the folder and rewrites the index.
- *Clear index* in the toolbar deletes the cache; the status bar shows whether the current
  contents came from the index (`Index · 4 min ago`) or a fresh scan, and the cache location.
- The cache lives in the per-user cache folder (`%LOCALAPPDATA%\FolderSize\index`,
  `~/Library/Caches/FolderSize/index` or `~/.cache/foldersize/index`). Set
  `FOLDERSIZE_INDEX_DIR` to put it somewhere else.

**Context menu (right-click a folder or file)**
| Item | What it does |
| --- | --- |
| **Compress** | Creates a `.zip` next to the item (Deflate), folders included. |
| **Edit** | Opens the item in the system text editor: Notepad on Windows, TextEdit on macOS, the default handler on Linux. |
| **Rename** | Inline dialog; refuses empty names, slashes and existing names. |
| **Delete** | Moves the item to the Recycle Bin / Trash (with a confirmation dialog). |
| **Properties** | The native properties dialog — the Explorer property sheet on Windows, the Finder info window on macOS. Linux has no standard dialog, so an in-app window shows the details instead. |
| **Copy to folder…** | Picks a destination folder and copies the item there. |

**Drag & drop**
- Drag a row in the tree or the Files tab onto a folder row to **copy** it there (the target is
  highlighted, the source follows the cursor). Name clashes get a ` (2)` suffix.
- Files dragged from Explorer / Finder onto the window are copied into the folder under the
  cursor (or the selected folder).
- Dragging *out* of the window is not provided by egui/eframe; use *Copy to folder…* instead.

**Drives (bottom left)**
- Used / total space of every mounted drive or volume with a usage bar.
- Click a drive to make its mount point the top folder.
- Click the arrow in the *Drives* header (or the header itself) to show or hide the panel.

**Other**
- Light and dark theme (`Ctrl+D`), `F5` rescan, `Ctrl+1` / `Ctrl+2` switch tabs.
- Korean / Japanese / Chinese folder names render correctly (system CJK font is picked up
  automatically; override with the `FOLDERSIZE_FONT` environment variable).
- Optional start path: `foldersize "D:\Projects"`.

![Files tab](docs/screenshot-files.png)

Clicking a category in the chart opens the list of its files:

![Category drill-down](docs/screenshot-drilldown.png)

## Build and run

Requirements: [Rust](https://rustup.rs) 1.89 or newer (egui 0.31, `zip`, `trash`).

```bash
cargo run --release -- "D:\Projects"     # Windows
cargo run --release -- ~/Pictures        # macOS / Linux
```

Build a standalone binary:

```bash
cargo build --release
# Windows: target\release\foldersize.exe
# macOS / Linux: target/release/foldersize
```

### macOS app bundle

Double-clicking a bare Mach-O executable opens Terminal instead of the app: only a
`.app` bundle carries the `Info.plist` Finder needs. `make-app.sh` builds the release
binary and wraps it in `dist/FolderSize.app`:

```bash
./make-app.sh                 # build + bundle
./make-app.sh --no-build      # re-bundle an existing target/release/foldersize
open dist/FolderSize.app
```

Drag `dist/FolderSize.app` to `/Applications` to install it. The bundle is ad-hoc signed,
so a copy downloaded on another Mac needs *System Settings → Privacy & Security → Open
Anyway* the first time. A bundled run keeps `config.json` in
`~/Library/Application Support/FolderSize/`; the plain binary keeps it next to itself.

The icon comes from `assets/FolderSize.icns` inside the bundle. A bare binary has no icon
resource, so the Dock would show the generic executable icon there; the app passes
`assets/icon-256.png` to `eframe` as the window icon, which eframe applies to `NSApp` at
start-up, so `cargo run` looks the same as the bundle. `make-app.sh` re-registers the bundle
with LaunchServices, so a rebuild does not leave the Dock on the previous record.

If a Dock tile still shows an old icon, quit the app, remove the tile, and drag
`dist/FolderSize.app` in again (or run `killall Dock`, which restarts the Dock).

Without an argument the app starts in your home folder; you can change the folder at any time
with **Choose folder…** in the toolbar.

### Platform notes

| Platform | Notes |
| --- | --- |
| **Windows** | MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`). No extra packages. |
| **macOS** | Install the Xcode command line tools (`xcode-select --install`). |
| **Linux** | Needs the usual window-system dev packages for winit/glow:<br>`sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev libgl1-mesa-dev`<br>Runs on Wayland and X11. The folder picker uses the XDG desktop portal (no GTK needed). |

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| `F5` | Rescan the current root folder (also rewrites the index) |
| `Ctrl+1` | Chart tab |
| `Ctrl+2` | Files tab |
| `Ctrl+D` | Toggle light / dark theme |
| `Esc` | Close the category file list |

## How it works

| File | Purpose |
| --- | --- |
| `src/scan.rs` | Directory walking, size / file-type totals, per-category file search, human readable sizes. |
| `src/index.rs` | On-disk scan index: one file per listed folder, validated against the current directory. |
| `src/actions.rs` | Context-menu actions: open in editor, rename, trash, native properties, ZIP, copy. |
| `src/app.rs` | Application state, background scan messages, dialogs, drag & drop and the whole UI. |
| `src/ui.rs` | Painter helpers: size bars, icons, chevrons, elided text, donut chart. |
| `src/drives.rs` | Mounted volumes and free space (via `sysinfo`). |
| `src/theme.rs` | Colour palettes, egui style and system CJK font loading. |
| `assets/make-icon.py` | Draws the app icon and packs `assets/FolderSize.icns` for the macOS bundle. |

Scanning happens on background threads and talks to the UI over an `mpsc` channel, so the
window stays responsive on huge trees. A listing is delivered in two phases: structure first
(names and kinds), then the recursive size of each entry as soon as it is known. Completed
listings are written to the index; the next visit compares the cached names with a single
`read_dir` and skips the recursive walk when they still match. Long actions (compress, copy,
delete) run on their own threads and report back with a toast in the corner.

File types are grouped by extension:

| Category | Examples |
| --- | --- |
| Documents | `pdf` `doc(x)` `xls(x)` `ppt(x)` `txt` `md` `csv` `hwp` `hwpx` |
| Images | `png` `jpg` `gif` `webp` `svg` `heic` `psd` `raw` |
| Video | `mp4` `mkv` `avi` `mov` `webm` |
| Audio | `mp3` `wav` `flac` `aac` `m4a` |
| Code | `rs` `c` `cpp` `cs` `py` `js` `ts` `go` `java` `html` `css` `json` `toml` |
| Archives | `zip` `rar` `7z` `tar` `gz` `iso` `dmg` |
| System | `exe` `dll` `sys` `so` `dylib` `bin` `log` `tmp` `cache` |
| Other | everything else |

## Tests

```bash
cargo test
cargo clippy --release
```

![Dark theme](docs/screenshot-dark.png)

## License

MIT
