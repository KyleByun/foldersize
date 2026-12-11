//! Application state and UI: folder tree with size bars (left), category chart and file
//! list (right), drive capacity footer (bottom left).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Align2, FontId, Pos2, Rect, Sense, Ui, Vec2};

use crate::actions;
use crate::drives::{self, Drive};
use crate::index;
use crate::scan::{self, Entry, FileHit, Totals, CATEGORIES};
use crate::settings::{self, Settings, WindowState};
use crate::theme::{self, Fonts, Palette};
use crate::ui as draw;

const HEADER_H: f32 = 26.0;
const DRIVE_ROW_H: f32 = 36.0;
const TREE_HEADER_H: f32 = 32.0;
const CAT_LIST_LIMIT: usize = 300;
const SCROLL_RESERVE: f32 = 0.0;
const DEFAULT_FONT_LABEL: &str = "System default";
/// How long the window must stay put before its geometry is written to `config.json`.
const WINDOW_SAVE_DEBOUNCE: f64 = 0.4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Chart,
    Files,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsMenu {
    General,
    Fonts,
}

struct Node {
    name: String,
    is_dir: bool,
    totals: Totals,
    children: Option<Vec<PathBuf>>,
    expanded: bool,
    loading: bool,
    size_pending: bool,
    error: Option<String>,
}

enum Msg {
    Entry {
        dir: PathBuf,
        entry: Entry,
    },
    /// A complete listing restored from the on-disk index.
    FromIndex {
        dir: PathBuf,
        entries: Vec<Entry>,
        indexed_at: u64,
    },
    Done {
        dir: PathBuf,
        from_index: bool,
    },
    Failed {
        dir: PathBuf,
        error: String,
    },
}

enum CatMsg {
    Files(Vec<FileHit>),
    Done,
}

/// Result of a background action (compress, delete, copy …).
struct ActMsg {
    text: String,
    refresh: Vec<PathBuf>,
    rescan_all: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    None,
    Index(u64),
    Scan,
}

#[derive(Clone)]
enum Action {
    Compress(PathBuf),
    Edit(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    Properties(PathBuf),
    CopyTo(PathBuf),
}

struct RenameState {
    path: PathBuf,
    text: String,
    error: Option<String>,
    focus: bool,
}

struct TreeRow {
    path: PathBuf,
    depth: usize,
    is_dir: bool,
    expanded: bool,
    size: u64,
    files: u64,
    frac: f32,
    pct: f32,
    pending: bool,
    error: bool,
}

struct TreeCache {
    generation: u64,
    expanded_version: u64,
    rows: Vec<TreeRow>,
}

struct FileRow {
    path: PathBuf,
    name: String,
    is_dir: bool,
    size: u64,
    frac: f32,
    kind: String,
    pending: bool,
}

struct FilesCache {
    target: PathBuf,
    generation: u64,
    rows: Vec<FileRow>,
}

pub struct App {
    root: PathBuf,
    nodes: HashMap<PathBuf, Node>,
    selected: PathBuf,
    tab: Tab,
    light: bool,
    applied_theme: Option<bool>,
    settings: Settings,
    fonts: Fonts,
    font_install: theme::FontInstall,
    settings_open: bool,
    settings_menu: SettingsMenu,
    /// Time of the last window geometry change not yet written to `config.json`.
    window_pending: Option<f64>,
    /// Time of the last geometry write, to keep drags from hammering the disk.
    window_last_save: f64,
    /// Set on the first frame, which is treated more cautiously.
    window_seen: Option<f64>,
    window_maximize_sent: Option<f64>,
    window_title: String,
    drives: Vec<Drive>,
    drives_open: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pending: usize,
    generation: u64,
    expanded_version: u64,
    tree_cache: Option<TreeCache>,
    files_cache: Option<FilesCache>,
    side_width: f32,
    suppress_clicks_until: f64,
    origin: Origin,
    cat_tx: Sender<CatMsg>,
    cat_rx: Receiver<CatMsg>,
    cat_filter: Option<usize>,
    cat_files: Vec<FileHit>,
    cat_loading: bool,
    cat_cancel: Option<Arc<AtomicBool>>,
    cat_gen: u64,
    act_tx: Sender<ActMsg>,
    act_rx: Receiver<ActMsg>,
    actions_running: usize,
    pending_action: Option<Action>,
    rename: Option<RenameState>,
    confirm_delete: Option<Vec<PathBuf>>,
    /// Paths highlighted by Ctrl/Shift selection; `selected` is the primary of the group.
    selection: Vec<PathBuf>,
    /// Row a Shift-click extends from.
    anchor: Option<PathBuf>,
    /// Folder the right panel describes. Selecting a file must not move it: a
    /// drill-down row can live in a sub-folder that is not in the tree at all.
    folder_view: PathBuf,
    /// Totals of a folder before it was rescanned, so its ancestors can be corrected
    /// once the new totals are known.
    rescan_old: Option<(PathBuf, Totals)>,
    properties: Option<(PathBuf, Vec<(String, String)>)>,
    toast: Option<(String, f64)>,
    drag_src: Option<PathBuf>,
    drop_target: Option<PathBuf>,
    /// Children seen so far for each directory that is currently being listed.
    collecting: HashMap<PathBuf, HashSet<PathBuf>>,
    finished_dirs: Vec<PathBuf>,
}

fn file_count(count: u64) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", scan::human_count(count))
    }
}

fn editor_name() -> &'static str {
    if cfg!(windows) {
        "Notepad"
    } else if cfg!(target_os = "macos") {
        "TextEdit"
    } else {
        "the default editor"
    }
}

fn property_rows(path: &Path, size: u64, files: u64, folders: u64) -> Vec<(String, String)> {
    let details = actions::details(path, size, files, folders);
    let mut rows = vec![
        ("Name".to_owned(), details.name),
        ("Location".to_owned(), details.location),
        ("Type".to_owned(), details.kind),
        ("Size".to_owned(), scan::human_size(details.size)),
        (
            "Contains".to_owned(),
            if path.is_dir() {
                format!(
                    "{} file(s), {} folder(s)",
                    scan::human_count(details.files),
                    scan::human_count(details.folders)
                )
            } else {
                "1 file".to_owned()
            },
        ),
    ];
    if let Some(modified) = details.modified {
        rows.push(("Modified".to_owned(), modified));
    }
    rows.push((
        "Readable".to_owned(),
        if details.readable { "yes" } else { "no" }.to_owned(),
    ));
    rows.push((
        "Writable".to_owned(),
        if details.writable { "yes" } else { "no" }.to_owned(),
    ));
    rows
}

fn display_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

fn kind_label(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "Folder".to_owned();
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => ext.to_ascii_uppercase(),
        _ => "File".to_owned(),
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, root: PathBuf, settings: Settings) -> Self {
        let font_install = theme::install_fonts(&cc.egui_ctx, &settings);
        let fonts = theme::fonts(&settings, &font_install);
        theme::apply(&cc.egui_ctx, true);
        let (tx, rx) = std::sync::mpsc::channel();
        let (cat_tx, cat_rx) = std::sync::mpsc::channel();
        let (act_tx, act_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            root: root.clone(),
            nodes: HashMap::new(),
            selected: root.clone(),
            tab: Tab::Chart,
            light: true,
            applied_theme: Some(true),
            settings,
            fonts,
            font_install,
            settings_open: false,
            settings_menu: SettingsMenu::General,
            window_pending: None,
            window_last_save: f64::NEG_INFINITY,
            window_seen: None,
            window_maximize_sent: None,
            window_title: String::new(),
            drives: drives::list(),
            drives_open: true,
            tx,
            rx,
            pending: 0,
            generation: 0,
            expanded_version: 0,
            tree_cache: None,
            files_cache: None,
            side_width: 0.0,
            suppress_clicks_until: 0.0,
            origin: Origin::None,
            cat_tx,
            cat_rx,
            cat_filter: None,
            cat_files: Vec::new(),
            cat_loading: false,
            cat_cancel: None,
            cat_gen: 0,
            act_tx,
            act_rx,
            actions_running: 0,
            pending_action: None,
            rename: None,
            confirm_delete: None,
            selection: Vec::new(),
            anchor: None,
            folder_view: root.clone(),
            rescan_old: None,
            properties: None,
            toast: None,
            drag_src: None,
            drop_target: None,
            collecting: HashMap::new(),
            finished_dirs: Vec::new(),
        };
        app.open_root(root, false);
        app
    }

    fn palette(&self) -> Palette {
        if self.light {
            theme::light()
        } else {
            theme::dark()
        }
    }

    /// Keeps the saved window geometry in step with the real window.
    ///
    /// The write is debounced: dragging or resizing produces a change every frame, and
    /// `config.json` should be written once the window comes to rest.
    fn track_window(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let first_frame = self.window_seen.is_none();
        self.window_seen = Some(now);

        // A maximize request sent before the window is mapped is ignored by some window
        // managers (mutter among them), so it is repeated once the window exists.
        if self.window_maximize_sent.is_none() {
            self.window_maximize_sent = Some(now);
            if self.settings.window_state().is_some_and(|w| w.maximized) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
        }

        let (inner, outer, maximized, minimized, fullscreen) = ctx.input(|i| {
            let viewport = i.viewport();
            (
                viewport.inner_rect,
                viewport.outer_rect,
                viewport.maximized,
                viewport.minimized,
                viewport.fullscreen,
            )
        });
        // A minimized or fullscreen window reports geometry that would be wrong to restore.
        if minimized == Some(true) || fullscreen == Some(true) {
            return;
        }
        // Wayland has no way to ask for the window position (and reports no inner rect
        // either), so the size falls back to the viewport rect egui always knows and the
        // last known position is kept.
        let size = inner
            .filter(|inner| inner.is_finite())
            .map(|inner| inner.size())
            .unwrap_or_else(|| ctx.screen_rect().size());
        if !(size.x > 0.0 && size.y > 0.0 && size.is_finite()) {
            return;
        }
        let position = outer.filter(|outer| outer.is_finite()).map(|o| o.min);

        let known = self.settings.window_state();
        let has_saved = known.is_some();
        let saved = known.unwrap_or_default();
        let next = if maximized == Some(true) {
            // Only the flag is worth keeping: the size belongs to the maximized state.
            WindowState {
                maximized: true,
                ..saved
            }
        } else {
            WindowState {
                x: position.map(|p| p.x).unwrap_or(saved.x),
                y: position.map(|p| p.y).unwrap_or(saved.y),
                width: size.x,
                height: size.y,
                maximized: false,
            }
        };
        // On the first frame the compositor may not have applied the restored size yet;
        // an existing entry is left alone rather than overwritten with a guess. With no
        // entry yet the current geometry is recorded, so `config.json` gains one right
        // away instead of waiting for the first resize.
        if first_frame && has_saved && next != saved {
            return;
        }
        if !has_saved || !same_geometry(&saved, &next) {
            self.settings.set_window_state(next);
            // Write at most every `WINDOW_SAVE_DEBOUNCE` while the window is being
            // dragged; a frame may never come after the drag ends, so the first change
            // of a burst is written right away instead of waiting for quiet.
            if now - self.window_last_save >= WINDOW_SAVE_DEBOUNCE {
                self.window_last_save = now;
                self.window_pending = None;
                let _ = self.settings.save();
            } else {
                self.window_pending = Some(now);
            }
            // The window manager may still be settling (restoring after unmaximize),
            // so ask for one more frame to confirm the final geometry.
            ctx.request_repaint_after(Duration::from_millis(150));
            return;
        }

        match self.window_pending {
            Some(at) if now - at >= WINDOW_SAVE_DEBOUNCE => {
                self.window_pending = None;
                self.window_last_save = now;
                let _ = self.settings.save();
            }
            Some(_) => ctx.request_repaint_after(Duration::from_millis(120)),
            None => {}
        }
    }

    /// Writes a geometry change that has not settled yet, so closing right after a
    /// resize does not lose it.
    fn flush_window(&mut self) {
        if self.window_pending.take().is_some() {
            let _ = self.settings.save();
        }
    }

    fn open_root(&mut self, root: PathBuf, force: bool) {
        self.cancel_category_scan();
        self.cat_filter = None;
        self.cat_files.clear();
        self.nodes.clear();
        self.nodes.insert(
            root.clone(),
            Node {
                name: display_name(&root),
                is_dir: true,
                totals: Totals::default(),
                children: None,
                expanded: true,
                loading: false,
                size_pending: false,
                error: None,
            },
        );
        self.root = root.clone();
        self.selected = root.clone();
        self.folder_view = root.clone();
        if self.settings.last_folder.as_deref() != Some(root.as_path()) {
            self.settings.last_folder = Some(root.clone());
            let _ = self.settings.save();
        }
        self.tree_cache = None;
        self.files_cache = None;
        self.generation = self.generation.wrapping_add(1);
        self.expanded_version = self.expanded_version.wrapping_add(1);
        self.origin = Origin::None;
        self.request_list(&root, force);
    }

    /// Re-lists `dir` from the file system, ignoring and then rewriting its index entry.
    fn refresh_dir(&mut self, dir: &Path) {
        if let Some(node) = self.nodes.get_mut(dir) {
            node.children = None;
            node.loading = false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.tree_cache = None;
        self.files_cache = None;
        self.request_list(dir, true);
    }

    /// Folder the right panel describes, guaranteed to exist in the tree.
    fn panel_folder(&self) -> PathBuf {
        if self.nodes.contains_key(&self.folder_view) {
            return self.folder_view.clone();
        }
        if self.nodes.contains_key(&self.root) {
            return self.root.clone();
        }
        self.files_target()
    }

    /// Points the right panel at `path` when it is a folder in the tree. Files never
    /// move it, so a drill-down row from a nested folder cannot blank the panel.
    fn follow_folder(&mut self, path: &Path) {
        let is_dir = self
            .nodes
            .get(path)
            .map(|node| node.is_dir)
            .unwrap_or(false);
        if !is_dir || self.folder_view == path {
            return;
        }
        self.folder_view = path.to_path_buf();
        self.tree_cache = None;
        self.files_cache = None;
        self.on_selection_changed();
    }

    /// Makes sure `path` has a node, so a folder that is not in the tree can still be
    /// listed in the Files tab (drill-down rows may come from anywhere below).
    fn ensure_node(&mut self, path: &Path) {
        if self.nodes.contains_key(path) {
            return;
        }
        self.nodes.insert(
            path.to_path_buf(),
            Node {
                name: display_name(path),
                is_dir: true,
                totals: Totals::default(),
                children: None,
                expanded: false,
                loading: false,
                size_pending: true,
                error: None,
            },
        );
    }

    /// Folder a rescan should start at: the selected folder, the folder of the selected
    /// file, or the root when nothing is selected.
    fn rescan_scope(&self) -> PathBuf {
        if self
            .nodes
            .get(&self.selected)
            .map(|node| node.is_dir)
            .unwrap_or(false)
        {
            return self.selected.clone();
        }
        self.selected
            .parent()
            .filter(|parent| parent.is_dir())
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(|| self.root.clone())
    }

    /// Re-reads `dir` and the folders below it that are already in the tree, rewriting
    /// their index entries. Folders that were never opened are dropped from the index,
    /// so they are read from disk again when they are expanded.
    fn rescan_subtree(&mut self, dir: &Path) {
        let old = self.nodes.get(dir).map(|node| node.totals);
        let targets: Vec<(PathBuf, bool, bool)> = self
            .nodes
            .iter()
            .filter(|(path, node)| node.is_dir && (path.as_path() == dir || path.starts_with(dir)))
            .map(|(path, node)| (path.clone(), node.expanded, node.loading))
            .collect();

        for (path, expanded, loading) in &targets {
            let _ = index::remove(path);
            let is_target = path.as_path() == dir;
            if let Some(node) = self.nodes.get_mut(path) {
                // A scan that is already running is left alone: its result is fresh and
                // re-requesting it would merge the same entries twice.
                if !loading {
                    node.children = None;
                    node.error = None;
                }
                node.size_pending = false;
            }
            // Open folders are refreshed right away; closed ones keep their numbers and
            // are re-read from disk the next time they are expanded.
            if !loading && (is_target || *expanded) {
                self.request_list(path, true);
            }
        }
        if !targets.iter().any(|(path, _, _)| path.as_path() == dir) {
            self.request_list(dir, true);
        }

        self.rescan_old = old.map(|totals| (dir.to_path_buf(), totals));
        self.generation = self.generation.wrapping_add(1);
        self.tree_cache = None;
        self.files_cache = None;
        if let Some(cat) = self.cat_filter {
            self.start_category_scan(cat);
        }
    }

    /// Adds the size difference of a rescanned folder to the folders above it.
    fn adjust_ancestors(&mut self, dir: &Path, old: &Totals, new: &Totals) {
        let root = self.root.clone();
        let mut current = dir.parent();
        while let Some(path) = current {
            let inside = path.starts_with(&root);
            if let Some(node) = self.nodes.get_mut(path) {
                node.totals.adjust_by(old, new);
            }
            if !inside || path == root {
                break;
            }
            current = path.parent();
        }
        self.tree_cache = None;
    }

    /// Lists `dir` on a worker thread. Unless `force` is set, a still-valid index entry is
    /// used instead of walking the file system; the listing is written back to the index.
    fn request_list(&mut self, dir: &Path, force: bool) {
        let Some(node) = self.nodes.get_mut(dir) else {
            return;
        };
        if node.loading {
            return;
        }
        node.loading = true;
        node.error = None;
        node.totals = Totals::default();
        node.size_pending = false;

        let tx = self.tx.clone();
        let path = dir.to_path_buf();
        self.pending += 1;
        std::thread::spawn(move || {
            if !force {
                if let Some(cached) = index::load(&path) {
                    let _ = tx.send(Msg::FromIndex {
                        dir: path.clone(),
                        entries: cached.entries,
                        indexed_at: cached.indexed_at,
                    });
                    let _ = tx.send(Msg::Done {
                        dir: path,
                        from_index: true,
                    });
                    return;
                }
            }
            let recorded: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
            let stream_dir = path.clone();
            let sink = |entry: Entry| {
                let _ = tx.send(Msg::Entry {
                    dir: stream_dir.clone(),
                    entry: entry.clone(),
                });
                if let Ok(mut list) = recorded.lock() {
                    list.push(entry);
                }
            };
            match scan::list_dir_stream(&path, &sink) {
                Ok(()) => {
                    let entries = recorded.into_inner().unwrap_or_default();
                    let _ = index::save(&path, &entries);
                    let _ = tx.send(Msg::Done {
                        dir: path,
                        from_index: false,
                    });
                }
                Err(error) => {
                    let _ = tx.send(Msg::Failed { dir: path, error });
                }
            }
        });
    }

    fn toggle(&mut self, path: &Path) {
        let mut needs_scan = false;
        let Some(node) = self.nodes.get_mut(path) else {
            return;
        };
        if !node.is_dir {
            return;
        }
        node.expanded = !node.expanded;
        if node.expanded && node.children.is_none() && !node.loading {
            needs_scan = true;
        }
        self.expanded_version = self.expanded_version.wrapping_add(1);
        self.tree_cache = None;
        if needs_scan {
            self.request_list(path, false);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let mut touched: Vec<PathBuf> = Vec::new();

        while let Ok(message) = self.rx.try_recv() {
            match message {
                Msg::Entry { dir, entry } => {
                    self.absorb_entry(&dir, entry);
                    if !touched.contains(&dir) {
                        touched.push(dir);
                    }
                    self.generation = self.generation.wrapping_add(1);
                }
                Msg::FromIndex {
                    dir,
                    entries,
                    indexed_at,
                } => {
                    self.origin = Origin::Index(indexed_at);
                    for entry in entries {
                        self.absorb_entry(&dir, entry);
                    }
                    if !touched.contains(&dir) {
                        touched.push(dir.clone());
                    }
                    self.generation = self.generation.wrapping_add(1);
                }
                Msg::Done { dir, from_index } => {
                    self.pending = self.pending.saturating_sub(1);
                    if !from_index {
                        self.origin = Origin::Scan;
                    }
                    self.finished_dirs.push(dir.clone());
                    if let Some(node) = self.nodes.get_mut(&dir) {
                        node.loading = false;
                        node.size_pending = false;
                        node.children.get_or_insert_with(Vec::new);
                        node.error = None;
                    }
                    if !touched.contains(&dir) {
                        touched.push(dir.clone());
                    }
                    if let Some((rescan_dir, old_totals)) = self.rescan_old.take() {
                        if rescan_dir == dir {
                            if let Some(new_totals) = self.nodes.get(&dir).map(|n| n.totals) {
                                self.adjust_ancestors(&dir, &old_totals, &new_totals);
                            }
                        } else {
                            self.rescan_old = Some((rescan_dir, old_totals));
                        }
                    }
                    self.generation = self.generation.wrapping_add(1);
                }
                Msg::Failed { dir, error } => {
                    self.pending = self.pending.saturating_sub(1);
                    self.finished_dirs.push(dir.clone());
                    if let Some(node) = self.nodes.get_mut(&dir) {
                        node.loading = false;
                        node.size_pending = false;
                        node.error = Some(error);
                        node.children.get_or_insert_with(Vec::new);
                    }
                    if self.rescan_old.as_ref().is_some_and(|(d, _)| *d == dir) {
                        self.rescan_old = None;
                    }
                    self.generation = self.generation.wrapping_add(1);
                }
            }
        }

        for dir in &touched {
            let mut children: Vec<PathBuf> = match self.collecting.get(dir) {
                Some(set) => set.iter().cloned().collect(),
                None => continue,
            };
            children.sort_by_key(|p| {
                std::cmp::Reverse(self.nodes.get(p).map(|n| n.totals.size).unwrap_or(0))
            });
            if let Some(node) = self.nodes.get_mut(dir) {
                node.children = Some(children);
            }
        }

        for dir in std::mem::take(&mut self.finished_dirs) {
            if touched.contains(&dir) {
                self.collecting.remove(&dir);
            }
        }
        for (dir, set) in self.collecting.iter_mut() {
            if self
                .nodes
                .get(dir)
                .map(|n| !n.loading && n.children.is_some())
                .unwrap_or(true)
            {
                set.shrink_to_fit();
            }
        }

        let mut cat_done = false;
        while let Ok(message) = self.cat_rx.try_recv() {
            match message {
                CatMsg::Files(files) => {
                    self.cat_files = files;
                }
                CatMsg::Done => {
                    self.cat_loading = false;
                    cat_done = true;
                }
            }
        }

        let mut rescan_root = false;
        while let Ok(message) = self.act_rx.try_recv() {
            self.actions_running = self.actions_running.saturating_sub(1);
            if message.refresh.is_empty() {
                self.toast = Some((message.text, ctx.input(|i| i.time)));
                continue;
            }
            for dir in &message.refresh {
                self.refresh_dir(dir);
            }
            // Rows that vanished (deleted, renamed, moved) leave the selection alone
            // only while they still exist on disk.
            self.selection.retain(|path| path.exists());
            if let Some(anchor) = &self.anchor {
                if !anchor.exists() {
                    self.anchor = self.selection.last().cloned();
                }
            }
            if self.rename.is_none() && !self.selected.exists() {
                // The selected row is gone (deleted, renamed away). Keep showing the
                // folder that was on screen: for a drill-down row that is not the file's
                // parent, which can be a sub-folder the user never opened in the tree.
                let fallback = self
                    .selection
                    .last()
                    .cloned()
                    .or_else(|| self.folder_view.is_dir().then(|| self.folder_view.clone()))
                    .or_else(|| {
                        self.selected
                            .parent()
                            .filter(|parent| parent.is_dir())
                            .map(|parent| parent.to_path_buf())
                    })
                    .unwrap_or_else(|| self.root.clone());
                self.selected = fallback;
                if self.selected == self.root {
                    self.close_category();
                } else {
                    let selected = self.selected.clone();
                    self.follow_folder(&selected);
                }
            }
            if message.rescan_all {
                rescan_root = true;
            }
            self.toast = Some((message.text, ctx.input(|i| i.time)));
        }
        if rescan_root {
            let root = self.root.clone();
            self.open_root(root, true);
        }

        if self.pending > 0 {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        if self.cat_loading && !cat_done {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if self.actions_running > 0 {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    /// Merges one listing entry into the node map and the parent's totals.
    fn absorb_entry(&mut self, dir: &Path, entry: Entry) {
        let path = entry.path.clone();
        let mut created = false;
        if let Some(node) = self.nodes.get_mut(&path) {
            node.is_dir = entry.is_dir;
            if entry.sized {
                node.totals = entry.totals;
                node.size_pending = false;
            } else {
                node.size_pending = entry.is_dir;
            }
        } else {
            let size_pending = !entry.sized && entry.is_dir;
            self.nodes.insert(
                path.clone(),
                Node {
                    name: entry.name,
                    is_dir: entry.is_dir,
                    totals: entry.totals,
                    children: None,
                    expanded: false,
                    loading: false,
                    size_pending,
                    error: None,
                },
            );
            created = true;
        }

        if entry.sized {
            if let Some(parent) = self.nodes.get_mut(dir) {
                parent.totals.merge(&entry.totals);
            }
        }
        let _ = created;
        self.collecting
            .entry(dir.to_path_buf())
            .or_default()
            .insert(path);
    }

    fn build_tree_rows(&self) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        self.push_rows(&self.root, 0, 1.0, &mut rows);
        rows
    }

    fn push_rows(&self, path: &Path, depth: usize, frac: f32, out: &mut Vec<TreeRow>) {
        let Some(node) = self.nodes.get(path) else {
            return;
        };
        let parent_size = path
            .parent()
            .and_then(|p| self.nodes.get(p))
            .map(|p| p.totals.size)
            .unwrap_or(node.totals.size);
        out.push(TreeRow {
            path: path.to_path_buf(),
            depth,
            is_dir: node.is_dir,
            expanded: node.expanded,
            size: node.totals.size,
            files: node.totals.files,
            frac,
            pct: if parent_size > 0 {
                node.totals.size as f32 / parent_size as f32
            } else {
                0.0
            },
            pending: node.loading || node.size_pending,
            error: node.error.is_some(),
        });

        if !node.is_dir || !node.expanded {
            return;
        }
        let Some(children) = node.children.as_ref() else {
            return;
        };
        let total = node.totals.size.max(1);
        for child in children {
            let size = self
                .nodes
                .get(child)
                .map(|n| n.totals.size)
                .unwrap_or_default();
            self.push_rows(child, depth + 1, size as f32 / total as f32, out);
        }
    }

    fn take_tree_rows(&mut self) -> (Vec<TreeRow>, (u64, u64)) {
        let key = (self.generation, self.expanded_version);
        let fresh = self
            .tree_cache
            .as_ref()
            .map(|c| c.generation == key.0 && c.expanded_version == key.1)
            .unwrap_or(false);
        if fresh {
            let rows = self.tree_cache.take().map(|c| c.rows).unwrap_or_default();
            (rows, key)
        } else {
            (self.build_tree_rows(), key)
        }
    }

    fn put_tree_rows(&mut self, rows: Vec<TreeRow>, key: (u64, u64)) {
        if (self.generation, self.expanded_version) != key {
            return;
        }
        self.tree_cache = Some(TreeCache {
            generation: key.0,
            expanded_version: key.1,
            rows,
        });
    }

    fn files_target(&self) -> PathBuf {
        let selected = &self.selected;
        if self.nodes.get(selected).map(|n| n.is_dir).unwrap_or(false) {
            selected.clone()
        } else {
            selected
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.root.clone())
        }
    }

    fn build_files_rows(&self, target: &Path) -> Vec<FileRow> {
        let mut rows = Vec::new();
        let Some(node) = self.nodes.get(target) else {
            return rows;
        };
        let Some(children) = node.children.as_ref() else {
            return rows;
        };
        let total = node.totals.size.max(1);
        for child in children {
            if let Some(c) = self.nodes.get(child) {
                rows.push(FileRow {
                    path: child.clone(),
                    name: c.name.clone(),
                    is_dir: c.is_dir,
                    size: c.totals.size,
                    frac: c.totals.size as f32 / total as f32,
                    kind: kind_label(child, c.is_dir),
                    pending: c.loading || c.size_pending,
                });
            }
        }
        rows
    }

    fn take_files_rows(&mut self, target: &Path) -> (Vec<FileRow>, (PathBuf, u64)) {
        let key = (target.to_path_buf(), self.generation);
        let fresh = self
            .files_cache
            .as_ref()
            .map(|c| c.target == key.0 && c.generation == key.1)
            .unwrap_or(false);
        if fresh {
            let rows = self.files_cache.take().map(|c| c.rows).unwrap_or_default();
            (rows, key)
        } else {
            (self.build_files_rows(target), key)
        }
    }

    fn put_files_rows(&mut self, rows: Vec<FileRow>, key: (PathBuf, u64)) {
        if key.1 != self.generation {
            return;
        }
        self.files_cache = Some(FilesCache {
            target: key.0,
            generation: key.1,
            rows,
        });
    }

    // ---------------------------------------------------------------- panels

    fn toolbar(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            if ui.button("Choose folder…").clicked() {
                let start = self.root.clone();
                if let Some(dir) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                    self.open_root(dir, false);
                }
            }
            if ui
                .button("Rescan")
                .on_hover_text(
                    "Re-reads the selected folder and the folders below it (F5). \
                     Select the root to rescan everything.",
                )
                .clicked()
            {
                let scope = self.rescan_scope();
                self.rescan_subtree(&scope);
            }
            if ui
                .button("Clear index")
                .on_hover_text(
                    "Deletes the cached scan results so the next visit rescans everything",
                )
                .clicked()
            {
                match index::clear() {
                    Ok(removed) => {
                        self.origin = Origin::None;
                        self.toast = Some((
                            format!("Cleared {removed} cached folder listing(s)"),
                            ui.input(|i| i.time),
                        ));
                    }
                    Err(error) => {
                        self.toast = Some((
                            format!("Could not clear the index: {error}"),
                            ui.input(|i| i.time),
                        ));
                    }
                }
            }
            ui.add_space(6.0);
            let available = ui.available_width();
            let text_width = (available - 150.0).max(60.0);
            let font = FontId::proportional(13.0);
            let painter = ui.painter();
            let rect = Rect::from_center_size(
                Pos2::new(
                    ui.cursor().left() + text_width * 0.5,
                    ui.cursor().center().y,
                ),
                Vec2::new(text_width, 18.0),
            );
            draw::label(
                painter,
                rect,
                &self.root.to_string_lossy(),
                &font,
                pal.text_weak,
                Align2::LEFT_CENTER,
            );
            ui.add_space(text_width);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.settings_button(ui, pal);
                let label = if self.light {
                    "Dark mode"
                } else {
                    "Light mode"
                };
                if ui.button(label).clicked() {
                    self.light = !self.light;
                }
            });
        });
    }

    /// The cogwheel at the right end of the toolbar; toggles the settings window.
    fn settings_button(&mut self, ui: &mut Ui, pal: &Palette) {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(26.0, 24.0), Sense::click());
        let hovered = response.hovered() || self.settings_open;
        if hovered {
            ui.painter().rect_filled(rect, 4.0, pal.hover);
        }
        let color = if hovered { pal.text } else { pal.text_weak };
        let hole = if hovered { pal.hover } else { pal.panel };
        draw::gear(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
            color,
            hole,
        );
        if response.on_hover_text("Settings").clicked() {
            self.settings_open = !self.settings_open;
        }
    }

    fn status_ui(&mut self, ui: &mut Ui, pal: &Palette) {
        let (size, files) = self
            .nodes
            .get(&self.root)
            .map(|n| (n.totals.size, n.totals.files))
            .unwrap_or((0, 0));
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(scan::human_size(size))
                    .strong()
                    .color(pal.text),
            );
            ui.label(
                egui::RichText::new(format!(
                    "in {} files · {}",
                    scan::human_count(files),
                    self.root.display()
                ))
                .small()
                .color(pal.text_weak),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.actions_running > 0 {
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.label(
                        egui::RichText::new(format!(
                            "working on {} task(s)…",
                            self.actions_running
                        ))
                        .small()
                        .color(pal.text_weak),
                    );
                    ui.separator();
                }
                if self.pending > 0 {
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.label(
                        egui::RichText::new(format!("scanning {} folder(s)…", self.pending))
                            .small()
                            .color(pal.text_weak),
                    );
                } else {
                    let (label, tip) = match self.origin {
                        Origin::Index(at) => (
                            format!("index · {}", index::age_text(at)),
                            format!(
                                "Sizes restored from the on-disk index, not rescanned.\n\
                                 Press F5 (or Rescan) to refresh and rewrite the index.\n\n\
                                 Index folder: {}",
                                index::location()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "unavailable".to_owned())
                            ),
                        ),
                        Origin::Scan => (
                            "scanned".to_owned(),
                            "Freshly scanned and written to the index.".to_owned(),
                        ),
                        Origin::None => ("starting…".to_owned(), String::new()),
                    };
                    let (count, bytes) = index::stats();
                    let tip = format!(
                        "{tip}\n\nCached folders: {} ({})",
                        scan::human_count(count as u64),
                        scan::human_size(bytes)
                    );
                    ui.label(egui::RichText::new(label).small().color(pal.accent))
                        .on_hover_text(tip);
                }
            });
        });
    }

    // ------------------------------------------------------------ left panel

    fn tree_panel(&mut self, ui: &mut Ui, pal: &Palette) {
        let drives_height = if self.drives_open {
            TREE_HEADER_H + self.drives.len() as f32 * DRIVE_ROW_H + 6.0
        } else {
            TREE_HEADER_H
        };
        egui::TopBottomPanel::bottom("drives_panel")
            .exact_height(drives_height)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(pal.panel_alt)
                    .stroke(draw::line(pal.border)),
            )
            .show_inside(ui, |ui| self.drives_ui(ui, pal));

        self.tree_header(ui, pal);

        ui.spacing_mut().item_spacing.y = 0.0;
        let list_rect = ui.available_rect_before_wrap();
        let row_h = self.fonts.tree.row_height();
        let (rows, key) = self.take_tree_rows();
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    if let Some(row) = rows.get(index) {
                        self.tree_row(ui, pal, row);
                    }
                }
            });
        let rows_height = rows.len() as f32 * row_h;
        self.put_tree_rows(rows, key);

        // A quiet hint in the empty space below the tree: the row actions are not
        // discoverable otherwise. Only shown when the list does not fill the panel.
        if list_rect.height() - rows_height > 60.0 {
            let hint_h = self.fonts.tree.at(11.0).size + 6.0;
            let hint_rect = Rect::from_min_max(
                Pos2::new(list_rect.left() + 12.0, list_rect.bottom() - 6.0 - hint_h),
                Pos2::new(list_rect.right() - 12.0, list_rect.bottom() - 6.0),
            );
            draw::label(
                ui.painter(),
                hint_rect,
                "Right-click an item for actions · drag it onto a folder to copy",
                &self.fonts.tree.at(11.0),
                pal.text_weak.gamma_multiply(0.8),
                Align2::LEFT_CENTER,
            );
        }
    }

    fn tree_header(&self, ui: &mut Ui, pal: &Palette) {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), HEADER_H), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, pal.panel_alt);
        painter.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            draw::line(pal.border),
        );
        let small = self.fonts.tree.at(11.0);
        painter.text(
            Pos2::new(rect.left() + 37.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Folder",
            small.clone(),
            pal.text_weak,
        );
        // Rows are laid out inside the scroll area, which is narrower by the scroll bar;
        // reserve the same space here so the column headers stay aligned.
        let cols = tree_cols(
            Rect::from_min_max(
                rect.min,
                Pos2::new(rect.right() - SCROLL_RESERVE, rect.bottom()),
            ),
            self.fonts.tree.scale(),
        );
        painter.text(
            cols.bar.center(),
            Align2::CENTER_CENTER,
            "Size",
            small.clone(),
            pal.text_weak,
        );
        painter.text(
            Pos2::new(cols.size.right(), rect.center().y),
            Align2::RIGHT_CENTER,
            "Bytes",
            small.clone(),
            pal.text_weak,
        );
        painter.text(
            Pos2::new(cols.pct.right(), rect.center().y),
            Align2::RIGHT_CENTER,
            "%",
            small,
            pal.text_weak,
        );
    }

    fn tree_row(&mut self, ui: &mut Ui, pal: &Palette, row: &TreeRow) {
        let width = ui.available_width();
        let row_h = self.fonts.tree.row_height();
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click_and_drag());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let selected = row.path == self.selected;
        let is_drop_target = self.drop_target.as_deref() == Some(row.path.as_path());
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, 0.0, pal.selection);
        } else if response.hovered() {
            painter.rect_filled(rect, 0.0, pal.hover);
        }
        if is_drop_target {
            painter.rect_filled(rect, 0.0, pal.selection);
            painter.rect_stroke(
                rect,
                0.0,
                draw::line_w(1.5, pal.accent),
                egui::StrokeKind::Inside,
            );
        }

        let indent = 8.0 + row.depth as f32 * 14.0;
        let arrow_center = Pos2::new(rect.left() + indent + 5.0, rect.center().y);
        let mut arrow_clicked = false;
        if row.is_dir {
            let arrow_rect = Rect::from_center_size(arrow_center, Vec2::splat(16.0));
            let arrow = ui.interact(
                arrow_rect,
                egui::Id::new(("chevron", &row.path)),
                Sense::click(),
            );
            let arrow_color = if arrow.hovered() {
                pal.text
            } else {
                pal.text_weak
            };
            draw::chevron(
                painter,
                arrow_center,
                9.0,
                if row.expanded {
                    draw::Chevron::Down
                } else {
                    draw::Chevron::Right
                },
                arrow_color,
            );
            if arrow.clicked() {
                arrow_clicked = true;
                self.toggle(&row.path);
            }
        }

        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + indent + 19.0, rect.center().y),
            Vec2::new(13.0, 13.0),
        );
        if row.is_dir {
            draw::folder_icon(painter, icon_rect, pal.folder);
        } else {
            draw::file_icon(painter, icon_rect, pal.file);
        }

        let cols = tree_cols(rect, self.fonts.tree.scale());
        let name_rect = Rect::from_min_max(
            Pos2::new(rect.left() + indent + 29.0, rect.top()),
            Pos2::new(cols.bar.left() - 10.0, rect.bottom()),
        );
        let font = self.fonts.tree.at(13.0);
        draw::label(
            painter,
            name_rect,
            &row.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| row.path.to_string_lossy().into_owned()),
            &font,
            pal.text,
            Align2::LEFT_CENTER,
        );

        if row.depth > 0 {
            let frac = if row.size == 0 { 0.0 } else { row.frac };
            draw::bar(painter, cols.bar, frac, pal.bar, pal.bar_track);
        }

        let small = self.fonts.tree.at(12.0);
        if row.pending && row.size == 0 {
            draw::label(
                painter,
                cols.size,
                "scanning…",
                &self.fonts.tree.at(11.0),
                pal.text_weak,
                Align2::RIGHT_CENTER,
            );
        } else if row.error {
            draw::label(
                painter,
                cols.size,
                "no access",
                &self.fonts.tree.at(11.0),
                pal.drive_hot,
                Align2::RIGHT_CENTER,
            );
        } else {
            draw::label(
                painter,
                cols.size,
                &scan::human_size(row.size),
                &small,
                pal.text,
                Align2::RIGHT_CENTER,
            );
            if row.depth > 0 {
                draw::label(
                    painter,
                    cols.pct,
                    &scan::pct_whole(row.pct),
                    &self.fonts.tree.at(11.0),
                    pal.text_weak,
                    Align2::RIGHT_CENTER,
                );
            }
        }

        let now = ui.input(|i| i.time);
        if response.double_clicked() && row.is_dir {
            self.suppress_clicks_until = now + 0.35;
            self.toggle(&row.path);
        }
        if response.clicked()
            && !arrow_clicked
            && now >= self.suppress_clicks_until
            && self.selected != row.path
        {
            // The tree is single-select: picking a folder here replaces any list
            // selection so Delete cannot act on rows that are no longer visible.
            self.clear_selection();
            self.selected = row.path.clone();
            self.follow_folder(&row.path);
        }
        if response.secondary_clicked() && self.selected != row.path {
            self.clear_selection();
            self.selected = row.path.clone();
            self.follow_folder(&row.path);
        }
        // egui reports `drag_started` on press, so a plain click would look like
        // a drag. Require real pointer movement before starting one.
        if self.drag_src.is_none()
            && response.dragged()
            && ui.input(|i| i.pointer.is_decidedly_dragging())
        {
            self.drag_src = Some(row.path.clone());
        }
        if self.drag_src.is_some() && row.is_dir && ui.rect_contains_pointer(rect) {
            self.drop_target = Some(row.path.clone());
        }
        self.row_context_menu(&response, &row.path, row.is_dir);
        if response.hovered() {
            response.clone().on_hover_text(format!(
                "{}\n{} · {} files",
                row.path.display(),
                scan::human_size(row.size),
                scan::human_count(row.files)
            ));
        }
    }

    fn drives_ui(&mut self, ui: &mut Ui, pal: &Palette) {
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), TREE_HEADER_H),
            Sense::click(),
        );
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, 0.0, pal.hover);
        }
        draw::chevron(
            painter,
            Pos2::new(rect.left() + 14.0, rect.center().y),
            8.0,
            if self.drives_open {
                draw::Chevron::Down
            } else {
                draw::Chevron::Up
            },
            pal.text_weak,
        );
        painter.text(
            Pos2::new(rect.left() + 28.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Drives",
            FontId::proportional(12.0),
            pal.text_weak,
        );
        painter.text(
            Pos2::new(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            if self.drives.len() == 1 {
                "1 volume".to_owned()
            } else {
                format!("{} volumes", self.drives.len())
            },
            FontId::proportional(11.0),
            pal.text_weak,
        );
        if response.clicked() {
            self.drives_open = !self.drives_open;
        }

        if !self.drives_open {
            return;
        }
        if self.drives.is_empty() {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("No drives found")
                    .small()
                    .color(pal.text_weak),
            );
            return;
        }
        for drive in self.drives.clone() {
            if let Some(mount) = self.drive_row(ui, pal, &drive) {
                self.open_drive(mount, ui.input(|i| i.time));
            }
        }
    }

    /// Makes the clicked drive's mount point the top folder.
    fn open_drive(&mut self, mount: PathBuf, now: f64) {
        if mount == self.root {
            return;
        }
        if mount.is_dir() {
            self.open_root(mount, false);
        } else {
            self.toast = Some((
                format!("Drive {} is no longer available", mount.display()),
                now,
            ));
        }
    }

    /// One drive row; returns the mount point when the row was clicked.
    fn drive_row(&self, ui: &mut Ui, pal: &Palette, drive: &Drive) -> Option<PathBuf> {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), DRIVE_ROW_H), Sense::click());
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, 0.0, pal.hover);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let pad = 12.0;
        let top = rect.top() + 9.0;
        painter.text(
            Pos2::new(rect.left() + pad, top),
            Align2::LEFT_CENTER,
            &drive.label,
            FontId::proportional(12.0),
            pal.text,
        );
        painter.text(
            Pos2::new(rect.right() - pad, top),
            Align2::RIGHT_CENTER,
            format!(
                "{} / {}",
                scan::human_size(drive.used()),
                scan::human_size(drive.total)
            ),
            FontId::proportional(11.0),
            pal.text_weak,
        );
        let bar_rect = Rect::from_min_size(
            Pos2::new(rect.left() + pad, rect.top() + 20.0),
            Vec2::new((rect.width() - pad * 2.0).max(10.0), 7.0),
        );
        let used = drive.used_fraction();
        let color = if used > 0.9 {
            pal.drive_hot
        } else {
            pal.drive_used
        };
        draw::bar(painter, bar_rect, used, color, pal.drive_free);
        response.clone().on_hover_text(format!(
            "Open {} as the top folder",
            drive.mount.display()
        ));
        response.clicked().then(|| drive.mount.clone())
    }

    // ----------------------------------------------------------- right panel

    fn detail_panel(&mut self, ui: &mut Ui, pal: &Palette) {
        // `add_space` only advances the cursor; allocating a widget here would sit on top of
        // the tab buttons and swallow their clicks.
        let rect = Rect::from_min_size(
            ui.available_rect_before_wrap().min,
            Vec2::new(ui.available_width(), 36.0),
        );
        ui.add_space(36.0);
        ui.painter().rect_filled(rect, 0.0, pal.panel);
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            draw::line(pal.border),
        );

        let chart_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, rect.top() + 6.0),
            Vec2::new(76.0, 27.0),
        );
        let files_rect = Rect::from_min_size(
            Pos2::new(chart_rect.right() + 2.0, rect.top() + 6.0),
            Vec2::new(76.0, 27.0),
        );
        if self.tab_button(ui, pal, chart_rect, "Chart", self.tab == Tab::Chart) {
            self.tab = Tab::Chart;
        }
        if self.tab_button(ui, pal, files_rect, "Files", self.tab == Tab::Files) {
            self.tab = Tab::Files;
        }

        let path_text = self.selected.to_string_lossy().to_string();
        let path_rect = Rect::from_min_max(
            Pos2::new(files_rect.right() + 16.0, rect.top()),
            Pos2::new(rect.right() - 10.0, rect.bottom()),
        );
        let font = FontId::proportional(12.0);
        let text = draw::elide_left(ui.painter(), &path_text, &font, path_rect.width());
        ui.painter().text(
            Pos2::new(path_rect.right(), path_rect.center().y),
            Align2::RIGHT_CENTER,
            text,
            font,
            pal.text_weak,
        );

        match self.tab {
            Tab::Chart => self.chart_tab(ui, pal),
            Tab::Files => self.files_tab(ui, pal),
        }
    }

    fn tab_button(
        &self,
        ui: &mut Ui,
        pal: &Palette,
        rect: Rect,
        label: &str,
        active: bool,
    ) -> bool {
        let response = ui.interact(rect, egui::Id::new(("tab", label)), Sense::click());
        let painter = ui.painter();
        if active {
            painter.rect_filled(rect, 6.0, pal.selection);
            painter.line_segment(
                [
                    Pos2::new(rect.left() + 6.0, rect.bottom() - 1.5),
                    Pos2::new(rect.right() - 6.0, rect.bottom() - 1.5),
                ],
                draw::line_w(2.0, pal.accent),
            );
        } else if response.hovered() {
            painter.rect_filled(rect, 6.0, pal.hover);
        }
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.0),
            if active { pal.text } else { pal.text_weak },
        );
        response.clicked()
    }

    fn chart_tab(&mut self, ui: &mut Ui, pal: &Palette) {
        // A file has no breakdown of its own, so the chart always describes a folder:
        // the one the panel is showing, which selecting a file leaves untouched.
        let Some(node) = self.nodes.get(&self.panel_folder()) else {
            return;
        };
        let data = node.totals.category_breakdown();
        let total = node.totals.size;
        let files = node.totals.files;
        let title = scan::human_size(total);
        let sub = file_count(files);

        let avail = ui.available_rect_before_wrap();
        if avail.height() < 80.0 || avail.width() < 140.0 {
            return;
        }

        let filter = self
            .cat_filter
            .filter(|cat| data.iter().any(|(c, _)| c == cat));
        let clicked = match filter {
            None => {
                ui.add_space(avail.height());
                self.draw_chart(ui, pal, avail, &data, total, &title, &sub)
            }
            Some(_) => {
                // The chart sits above the file list; the list gets everything left over.
                let legend_h = 36.0 + self.fonts.chart.row_height() * data.len() as f32;
                let needed = legend_h + 16.0;
                // A chart that is only as tall as its legend turns the donut into a
                // postage stamp, so it keeps a usable height; the list still gets at
                // least half of the panel.
                let ideal = needed.max(210.0);
                let room = (avail.height() * 0.5).max(needed);
                let chart_h = ideal
                    .min(room)
                    .min(avail.height())
                    .max(needed.min(avail.height()));
                let list_h = (avail.height() - chart_h).max(0.0);
                let (chart_rect, _) =
                    ui.allocate_exact_size(Vec2::new(avail.width(), chart_h), Sense::hover());
                let clicked = self.draw_chart(ui, pal, chart_rect, &data, total, &title, &sub);
                let cat = filter.unwrap_or(0);
                self.category_list(ui, pal, cat, list_h, &data);
                clicked
            }
        };

        if let Some(cat) = clicked {
            self.toggle_category(cat);
        }
    }

    /// Draws the donut plus legend inside `area`; returns the category the user clicked.
    #[allow(clippy::too_many_arguments)]
    fn draw_chart(
        &self,
        ui: &mut Ui,
        pal: &Palette,
        area: Rect,
        data: &[(usize, u64)],
        total: u64,
        title: &str,
        sub: &str,
    ) -> Option<usize> {
        let content = area.shrink2(Vec2::new(14.0, 8.0));
        if content.height() < 60.0 {
            return None;
        }
        let legend_h = 36.0 + self.fonts.chart.row_height() * data.len() as f32;
        // Stacked (donut above the legend) needs roughly 150 points for the donut, so
        // when the chart is short — as it is while the file list is open — the donut and
        // the legend sit side by side instead of the legend running over the list.
        let stacked_fits = content.height() >= legend_h + 150.0;
        let side_by_side = !stacked_fits && content.width() > 380.0;

        let (donut_rect, legend_rect) = if content.width() > 520.0 || side_by_side {
            // Donut and legend are laid out as one group and centred in the panel.
            let scale = self.fonts.chart.scale();
            let legend_w = (300.0 * scale)
                .min((content.width() - 206.0).max(150.0))
                .max(150.0);
            let side = (content.width() - legend_w - 26.0)
                .clamp(90.0, 215.0)
                .min(content.height());
            let group_w = side + 26.0 + legend_w;
            let left = content.center().x - group_w * 0.5;
            let donut_rect = Rect::from_center_size(
                Pos2::new(left + side * 0.5, content.center().y),
                Vec2::splat(side),
            );
            let legend_rect = Rect::from_min_size(
                Pos2::new(
                    donut_rect.right() + 26.0,
                    content.center().y - legend_h * 0.5,
                ),
                Vec2::new(legend_w, legend_h),
            );
            (donut_rect, legend_rect)
        } else {
            // Stacked: the donut gets whatever the legend leaves above it, so the two
            // never overlap in a short panel.
            let side = (content.height() * 0.52)
                .min(content.width() * 0.7)
                .min((content.height() - legend_h - 12.0).max(60.0))
                .clamp(60.0, 260.0);
            let donut_rect = Rect::from_center_size(
                Pos2::new(content.center().x, content.top() + side * 0.5),
                Vec2::splat(side),
            );
            let legend_w = content.width().min(340.0);
            let legend_rect = Rect::from_min_size(
                Pos2::new(
                    content.center().x - legend_w * 0.5,
                    donut_rect.bottom() + 12.0,
                ),
                Vec2::new(legend_w, legend_h),
            );
            (donut_rect, legend_rect)
        };

        let hovered = draw::donut(
            ui,
            donut_rect,
            data,
            total,
            pal,
            title,
            sub,
            &self.fonts.chart,
        );
        let legend_click = self.legend(ui, pal, legend_rect, data, total, hovered);

        let donut_click = hovered.filter(|_| {
            ui.rect_contains_pointer(donut_rect) && ui.input(|i| i.pointer.primary_clicked())
        });
        legend_click.or(donut_click)
    }

    /// Legend rows; each row is clickable and selects that category.
    fn legend(
        &self,
        ui: &mut Ui,
        pal: &Palette,
        rect: Rect,
        data: &[(usize, u64)],
        total: u64,
        hovered: Option<usize>,
    ) -> Option<usize> {
        let name_font = self.fonts.chart.at(12.5);
        let num_font = self.fonts.chart.at(12.0);
        let small = self.fonts.chart.at(11.0);
        let row_h = self.fonts.chart.row_height();
        let mut clicked = None;

        ui.painter().text(
            Pos2::new(rect.left() + 2.0, rect.top() + row_h * 0.5),
            Align2::LEFT_CENTER,
            "File categories · click to inspect",
            small.clone(),
            pal.text_weak,
        );
        if data.is_empty() {
            ui.painter().text(
                Pos2::new(rect.left() + 2.0, rect.top() + row_h + 12.0),
                Align2::LEFT_CENTER,
                "Nothing to show in this folder.",
                small,
                pal.text_weak,
            );
            return None;
        }

        let mut y = rect.top() + row_h + 12.0;
        for (cat, size) in data {
            let row =
                Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), row_h));
            let response = ui.interact(row, egui::Id::new(("legend-row", *cat)), Sense::click());
            let selected = self.cat_filter == Some(*cat);
            if selected {
                ui.painter().rect_filled(row, 4.0, pal.selection);
            } else if response.hovered() || hovered == Some(*cat) {
                ui.painter().rect_filled(row, 4.0, pal.hover);
            }
            if response.clicked() {
                clicked = Some(*cat);
            }
            let painter = ui.painter();
            let swatch = Rect::from_center_size(
                Pos2::new(row.left() + 9.0, row.center().y),
                Vec2::splat(10.0),
            );
            painter.rect_filled(swatch, 3.0, pal.cat[*cat]);

            let right = row.right() - 2.0;
            let scale = self.fonts.chart.scale();
            let name_min = 90.0 * scale.min(1.6);
            let mut size_w = 76.0 * scale;
            let mut pct_w = 46.0 * scale;
            // Drop the narrower columns rather than eliding the name to nothing.
            if rect.width() < name_min + size_w + pct_w {
                pct_w = 0.0;
            }
            if rect.width() < name_min + size_w {
                size_w = 0.0;
            }
            let pct_rect = Rect::from_min_max(
                Pos2::new(right - pct_w, row.top()),
                Pos2::new(right, row.bottom()),
            );
            let size_rect = Rect::from_min_max(
                Pos2::new(right - pct_w - size_w, row.top()),
                Pos2::new(right - pct_w - 6.0, row.bottom()),
            );
            let name_rect = Rect::from_min_max(
                Pos2::new(row.left() + 22.0, row.top()),
                Pos2::new(size_rect.left() - 8.0, row.bottom()),
            );
            draw::label(
                painter,
                name_rect,
                CATEGORIES[*cat],
                &name_font,
                pal.text,
                Align2::LEFT_CENTER,
            );
            let pct = if total > 0 {
                *size as f32 / total as f32
            } else {
                0.0
            };
            if size_w > 0.0 {
                draw::label(
                    painter,
                    size_rect,
                    &scan::human_size(*size),
                    &num_font,
                    pal.text,
                    Align2::RIGHT_CENTER,
                );
            }
            if pct_w > 0.0 {
                draw::label(
                    painter,
                    pct_rect,
                    &scan::pct_precise(pct),
                    &num_font,
                    pal.text_weak,
                    Align2::RIGHT_CENTER,
                );
            }
            y += row_h;
        }

        clicked
    }

    /// Files of one category inside the selected folder, shown under the chart.
    fn category_list(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        cat: usize,
        height: f32,
        data: &[(usize, u64)],
    ) {
        let cat_size = data
            .iter()
            .find(|(c, _)| *c == cat)
            .map(|(_, size)| *size)
            .unwrap_or(0);
        let header_h = 34.0;
        let (header, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), header_h), Sense::hover());
        ui.painter().rect_filled(header, 0.0, pal.panel_alt);
        ui.painter().line_segment(
            [header.left_top(), header.right_top()],
            draw::line(pal.border),
        );
        ui.painter().line_segment(
            [header.left_bottom(), header.right_bottom()],
            draw::line(pal.border),
        );

        let close_rect = Rect::from_center_size(
            Pos2::new(header.right() - 20.0, header.center().y),
            Vec2::splat(24.0),
        );
        let close = ui.interact(close_rect, egui::Id::new("cat-close"), Sense::click());

        let swatch = Rect::from_center_size(
            Pos2::new(header.left() + 16.0, header.center().y),
            Vec2::splat(10.0),
        );
        ui.painter().rect_filled(swatch, 3.0, pal.cat[cat]);

        let count = self.cat_files.len();
        let title = format!("{} files", CATEGORIES[cat]);
        let subtitle = if self.cat_loading {
            format!(
                "{} · {} so far · scanning…",
                scan::human_size(cat_size),
                scan::human_count(count as u64)
            )
        } else if count >= CAT_LIST_LIMIT {
            format!(
                "{} · top {} largest files",
                scan::human_size(cat_size),
                CAT_LIST_LIMIT
            )
        } else {
            format!(
                "{} · {}",
                scan::human_size(cat_size),
                file_count(count as u64)
            )
        };

        let title_w = ui
            .painter()
            .layout_no_wrap(title.clone(), self.fonts.list.at(13.0), pal.text)
            .size()
            .x;
        ui.painter().text(
            Pos2::new(header.left() + 28.0, header.center().y),
            Align2::LEFT_CENTER,
            title,
            self.fonts.list.at(13.0),
            pal.text,
        );
        ui.painter().text(
            Pos2::new(header.left() + 40.0 + title_w, header.center().y),
            Align2::LEFT_CENTER,
            subtitle,
            self.fonts.list.at(11.0),
            pal.text_weak,
        );

        if close.hovered() {
            ui.painter().rect_filled(close_rect, 5.0, pal.hover);
        }
        let color = if close.hovered() {
            pal.text
        } else {
            pal.text_weak
        };
        let center = close_rect.center();
        let radius = 5.0;
        ui.painter().line_segment(
            [
                Pos2::new(center.x - radius, center.y - radius),
                Pos2::new(center.x + radius, center.y + radius),
            ],
            draw::line_w(1.6, color),
        );
        ui.painter().line_segment(
            [
                Pos2::new(center.x + radius, center.y - radius),
                Pos2::new(center.x - radius, center.y + radius),
            ],
            draw::line_w(1.6, color),
        );
        if close.on_hover_text("Close the file list").clicked() {
            self.close_category();
            return;
        }

        let files = std::mem::take(&mut self.cat_files);
        let show_folder = files.iter().any(|hit| !hit.folder.is_empty());
        // Whatever is left below the header, so the rows reach the bottom of the panel.
        let rows_height = ui.available_height().min(height).max(0.0);
        let total = cat_size.max(1);
        let row_font = self.fonts.list.at(12.5);
        let small = self.fonts.list.at(11.0);
        let row_h = self.fonts.list.row_height();
        let scale = self.fonts.list.scale();
        // Shift-ranges follow the order of the list as it is shown.
        let order: Vec<PathBuf> = files.iter().map(|hit| hit.path.clone()).collect();

        // `show_rows` measures rows as `row_h + item_spacing`. Spacing has to be zero
        // *before* the call, otherwise it only lays out as many rows as fit at the
        // larger pitch and leaves the rest of the panel blank.
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .max_height(rows_height)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, files.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(hit) = files.get(index) else {
                        continue;
                    };
                    let (row, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_h),
                        Sense::click(),
                    );
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let painter = ui.painter();
                    let selected = self.is_selected(&hit.path);
                    let primary = hit.path == self.selected && !self.selection.is_empty();
                    if selected {
                        painter.rect_filled(row, 0.0, pal.selection);
                    } else if response.hovered() {
                        painter.rect_filled(row, 0.0, pal.hover);
                    }
                    if primary {
                        painter.rect_filled(
                            Rect::from_min_size(row.min, Vec2::new(2.5, row.height())),
                            0.0,
                            pal.accent,
                        );
                    }
                    let icon = Rect::from_center_size(
                        Pos2::new(row.left() + 14.0, row.center().y),
                        Vec2::new(11.0, 12.0),
                    );
                    draw::file_icon(painter, icon, pal.cat[cat]);

                    let right = row.right() - 10.0;
                    let size_rect = Rect::from_min_max(
                        Pos2::new(right - 72.0 * scale, row.top()),
                        Pos2::new(right, row.bottom()),
                    );
                    let bar_w = (row.width() * 0.16).clamp(40.0 * scale, 110.0 * scale);
                    let bar_rect = Rect::from_center_size(
                        Pos2::new(size_rect.left() - 12.0 - bar_w * 0.5, row.center().y),
                        Vec2::new(bar_w, 9.0),
                    );
                    let rel_left = if show_folder {
                        // Keep a usable folder column even when the list font is large.
                        let min_folder = 110.0 * scale.min(1.3);
                        (row.left() + row.width() * 0.52)
                            .min(bar_rect.left() - 10.0 - min_folder)
                    } else {
                        bar_rect.left() - 10.0
                    };
                    let rel_rect = Rect::from_min_max(
                        Pos2::new(rel_left, row.top()),
                        Pos2::new(bar_rect.left() - 10.0, row.bottom()),
                    );
                    let name_rect = Rect::from_min_max(
                        Pos2::new(row.left() + 24.0, row.top()),
                        Pos2::new(rel_left - 10.0, row.bottom()),
                    );
                    draw::label(
                        painter,
                        name_rect,
                        &hit.name,
                        &row_font,
                        pal.text,
                        Align2::LEFT_CENTER,
                    );
                    draw::label(
                        painter,
                        rel_rect,
                        &hit.folder,
                        &small,
                        pal.text_weak,
                        Align2::LEFT_CENTER,
                    );
                    draw::bar(
                        painter,
                        bar_rect,
                        hit.size as f32 / total as f32,
                        pal.cat[cat],
                        pal.bar_track,
                    );
                    draw::label(
                        painter,
                        size_rect,
                        &scan::human_size(hit.size),
                        &self.fonts.list.at(12.0),
                        pal.text,
                        Align2::RIGHT_CENTER,
                    );

                    let path = hit.path.clone();
                    let size = scan::human_size(hit.size);
                    if response.clicked() && !response.double_clicked() {
                        let (ctrl, shift) =
                            ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                        if ctrl && !shift {
                            self.toggle_selected(&path);
                        } else if shift {
                            self.extend_selection(&order, &path, ctrl);
                        } else {
                            self.select_one(&path);
                        }
                    }
                    if response.secondary_clicked() && !self.is_selected(&path) {
                        self.select_one(&path);
                    }
                    if response.double_clicked() {
                        let ctx = ui.ctx().clone();
                        self.open_with_default(&ctx, &path);
                    }
                    self.row_context_menu(&response, &path, false);
                    if response.hovered() {
                        response
                            .clone()
                            .on_hover_text(format!("{}\n{}", path.display(), size));
                    }
                }
            });
        self.cat_files = files;
    }

    fn toggle_category(&mut self, cat: usize) {
        if self.cat_filter == Some(cat) {
            self.close_category();
        } else {
            self.cat_filter = Some(cat);
            self.start_category_scan(cat);
        }
    }

    fn close_category(&mut self) {
        self.cancel_category_scan();
        self.cat_filter = None;
        self.cat_files.clear();
    }

    fn cancel_category_scan(&mut self) {
        if let Some(flag) = self.cat_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.cat_loading = false;
        self.cat_gen = self.cat_gen.wrapping_add(1);
    }

    fn start_category_scan(&mut self, cat: usize) {
        self.cancel_category_scan();
        // Always the folder the chart shows, never the row that happens to be selected.
        let folder = self.panel_folder();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cat_cancel = Some(cancel.clone());
        self.cat_files.clear();
        self.cat_loading = true;
        let tx = self.cat_tx.clone();
        std::thread::spawn(move || {
            let sink = |files: Vec<FileHit>| {
                let _ = tx.send(CatMsg::Files(files));
            };
            scan::collect_category_files(&folder, cat, CAT_LIST_LIMIT, &cancel, &sink);
            let _ = tx.send(CatMsg::Done);
        });
    }

    /// Restarts the drill-down when the inspected folder changes.
    fn on_selection_changed(&mut self) {
        if let Some(cat) = self.cat_filter {
            self.start_category_scan(cat);
        }
    }

    /// Right-click menu shared by tree rows, file rows and the category list.
    fn row_context_menu(&mut self, response: &egui::Response, path: &Path, is_dir: bool) {
        let path = path.to_path_buf();
        response.context_menu(|ui| {
            ui.set_min_width(180.0);
            ui.label(
                egui::RichText::new(
                    path.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.to_string_lossy().to_string()),
                )
                .small()
                .weak(),
            );
            ui.separator();
            if ui.button("Compress").clicked() {
                self.pending_action = Some(Action::Compress(path.clone()));
                ui.close_menu();
            }
            if ui.button("Edit").clicked() {
                self.pending_action = Some(Action::Edit(path.clone()));
                ui.close_menu();
            }
            if ui.button("Rename").clicked() {
                self.pending_action = Some(Action::Rename(path.clone()));
                ui.close_menu();
            }
            if ui.button("Delete").clicked() {
                self.pending_action = Some(Action::Delete(path.clone()));
                ui.close_menu();
            }
            if ui.button("Properties").clicked() {
                self.pending_action = Some(Action::Properties(path.clone()));
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button("Copy to folder…")
                .on_hover_text("Copies this item into a folder you pick")
                .clicked()
            {
                self.pending_action = Some(Action::CopyTo(path.clone()));
                ui.close_menu();
            }
            let _ = is_dir;
        });
    }

    /// Runs whatever the context menu queued.
    fn apply_pending_action(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_action.take() else {
            return;
        };
        match action {
            Action::Compress(path) => {
                let target = actions::archive_path(&path);
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let tx = self.act_tx.clone();
                let refresh = path.parent().map(|p| p.to_path_buf()).into_iter().collect();
                self.actions_running += 1;
                self.toast = Some((format!("Compressing into {name}…"), ctx.input(|i| i.time)));
                std::thread::spawn(move || {
                    let text = match actions::compress(&path) {
                        Ok(archive) => format!(
                            "Created {}",
                            archive
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default()
                        ),
                        Err(error) => error,
                    };
                    let _ = tx.send(ActMsg {
                        text,
                        refresh,
                        rescan_all: false,
                    });
                });
            }
            Action::Edit(path) => {
                if path.is_dir() {
                    let _ = actions::reveal_in_file_manager(&path);
                    self.set_toast(ctx, "Opened the folder in your file manager".to_owned());
                } else {
                    match actions::open_in_editor(&path) {
                        Ok(()) => self.set_toast(
                            ctx,
                            format!(
                                "Opening {} in {}",
                                path.file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default(),
                                editor_name()
                            ),
                        ),
                        Err(error) => self.set_toast(ctx, error),
                    }
                }
            }
            Action::Rename(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.rename = Some(RenameState {
                    path,
                    text: name,
                    error: None,
                    focus: false,
                });
            }
            Action::Delete(path) => {
                // Right-clicking a row of a multi-selection deletes the whole group.
                if self.is_selected(&path) && self.selection.len() > 1 {
                    self.confirm_delete = Some(self.delete_targets());
                } else {
                    self.confirm_delete = Some(vec![path]);
                }
            }
            Action::Properties(path) => {
                if actions::properties_supported() {
                    match actions::show_properties(&path) {
                        Ok(()) => self.set_toast(ctx, "Opened the properties dialog".to_owned()),
                        Err(error) => self.set_toast(ctx, error),
                    }
                } else {
                    let (size, files, folders) = self.subtree_stats(&path);
                    let rows = property_rows(&path, size, files, folders);
                    self.properties = Some((path, rows));
                }
            }
            Action::CopyTo(path) => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Copy into folder")
                    .pick_folder()
                {
                    self.start_copy(vec![path], dir, ctx);
                }
            }
        }
    }

    // ---------------------------------------------------- multi-selection

    /// Whether `path` is part of the current selection (the primary always is).
    fn is_selected(&self, path: &Path) -> bool {
        if self.selection.iter().any(|p| p == path) {
            return true;
        }
        self.selection.is_empty() && path == self.selected
    }

    /// Plain click: replaces the selection with this single row.
    fn select_one(&mut self, path: &Path) {
        self.selection = vec![path.to_path_buf()];
        self.anchor = Some(path.to_path_buf());
        self.selected = path.to_path_buf();
        self.follow_folder(path);
    }

    /// Ctrl+click: adds the row, or removes it when it was already selected.
    fn toggle_selected(&mut self, path: &Path) {
        if let Some(index) = self.selection.iter().position(|p| p == path) {
            self.selection.remove(index);
            if self.selected == path {
                // Falls back to the last remaining row (or keeps the primary as is).
                if let Some(last) = self.selection.last().cloned() {
                    self.selected = last.clone();
                    self.follow_folder(&last);
                }
            }
        } else {
            self.selection.push(path.to_path_buf());
            self.selected = path.to_path_buf();
            self.anchor = Some(path.to_path_buf());
            self.follow_folder(path);
        }
    }

    /// Shift+click: selects every row between the anchor and `path`, in list order.
    fn extend_selection(&mut self, order: &[PathBuf], path: &Path, additive: bool) {
        let Some(anchor) = self.anchor.clone() else {
            self.select_one(path);
            return;
        };
        let from = order.iter().position(|p| p == &anchor);
        let to = order.iter().position(|p| p == path);
        let (Some(from), Some(to)) = (from, to) else {
            self.select_one(path);
            return;
        };
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        let range = order[low..=high].to_vec();
        if additive {
            for item in range {
                if !self.selection.contains(&item) {
                    self.selection.push(item);
                }
            }
        } else {
            self.selection = range;
        }
        // The clicked row becomes the primary; only folders move the panel.
        self.selected = path.to_path_buf();
        self.follow_folder(path);
    }

    fn clear_selection(&mut self) {
        self.selection.clear();
        self.anchor = None;
    }

    /// Rows the delete key should act on: the whole selection, or the primary row.
    fn delete_targets(&self) -> Vec<PathBuf> {
        if !self.selection.is_empty() {
            return self.selection.clone();
        }
        if self.selected == self.root {
            return Vec::new();
        }
        vec![self.selected.clone()]
    }

    fn set_toast(&mut self, ctx: &egui::Context, text: String) {
        self.toast = Some((text, ctx.input(|i| i.time)));
    }

    /// Opens a file with the OS default application; folders go to the file manager.
    fn open_with_default(&mut self, ctx: &egui::Context, path: &Path) {
        if path.is_dir() {
            match actions::reveal_in_file_manager(path) {
                Ok(()) => self.set_toast(ctx, "Opened the folder".to_owned()),
                Err(error) => self.set_toast(ctx, error.to_string()),
            }
            return;
        }
        match actions::open_with_default(path) {
            Ok(()) => self.set_toast(
                ctx,
                format!(
                    "Opening {}",
                    path.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                ),
            ),
            Err(error) => self.set_toast(ctx, error),
        }
    }

    fn subtree_stats(&self, path: &Path) -> (u64, u64, u64) {
        if let Some(node) = self.nodes.get(path) {
            let folders = node
                .children
                .as_ref()
                .map(|c| {
                    c.iter()
                        .filter(|p| self.nodes.get(*p).map(|n| n.is_dir).unwrap_or(false))
                        .count() as u64
                })
                .unwrap_or(0);
            return (node.totals.size, node.totals.files, folders);
        }
        (0, 0, 0)
    }

    /// Copies `sources` into `target_dir` on a worker thread.
    fn start_copy(&mut self, sources: Vec<PathBuf>, target_dir: PathBuf, ctx: &egui::Context) {
        let mut copies: Vec<PathBuf> = Vec::new();
        for source in sources {
            if source == target_dir || target_dir.starts_with(&source) {
                self.set_toast(ctx, "A folder cannot be copied into itself.".to_owned());
                return;
            }
            copies.push(source);
        }
        if copies.is_empty() {
            return;
        }
        let count = copies.len();
        self.actions_running += 1;
        self.set_toast(
            ctx,
            format!(
                "Copying {} item(s) to {}…",
                count,
                target_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| target_dir.to_string_lossy().to_string())
            ),
        );
        let tx = self.act_tx.clone();
        let refresh = target_dir.clone();
        std::thread::spawn(move || {
            let mut done = 0usize;
            let mut last_error = None;
            for source in copies {
                match actions::copy_into(&source, &target_dir) {
                    Ok(_) => done += 1,
                    Err(error) => last_error = Some(error),
                }
            }
            let text = match last_error {
                Some(error) => format!("Copied {done} item(s), then failed: {error}"),
                None => format!("Copied {done} item(s)"),
            };
            let _ = tx.send(ActMsg {
                text,
                refresh: vec![refresh],
                rescan_all: false,
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context, pal: &Palette) {
        self.rename_dialog(ctx, pal);
        self.delete_dialog(ctx, pal);
        self.properties_dialog(ctx, pal);
        self.settings_window(ctx, pal);
        self.toast(ctx, pal);
    }

    /// Settings window: a menu on the left, the page for the selected entry on the right.
    fn settings_window(&mut self, ctx: &egui::Context, pal: &Palette) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let mut save = false;
        let mut reload_fonts = false;
        egui::Window::new("Settings")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(680.0, 470.0))
            .open(&mut open)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(150.0, 438.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            for (menu, label) in [
                                (SettingsMenu::General, "General"),
                                (SettingsMenu::Fonts, "Fonts"),
                            ] {
                                let selected = self.settings_menu == menu;
                                if ui
                                    .add_sized(
                                        [144.0, 28.0],
                                        egui::SelectableLabel::new(selected, label),
                                    )
                                    .clicked()
                                {
                                    self.settings_menu = menu;
                                }
                            }
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        Vec2::new(470.0, 438.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(470.0);
                            match self.settings_menu {
                                SettingsMenu::General => {
                                    if general_page(ui, pal, &mut self.settings) {
                                        save = true;
                                    }
                                }
                                SettingsMenu::Fonts => {
                                    let (changed, family_changed) =
                                        fonts_page(ui, pal, &mut self.settings, &self.fonts);
                                    save |= changed;
                                    reload_fonts |= family_changed;
                                }
                            }
                        },
                    );
                });
            });
        if !open {
            self.settings_open = false;
        }
        if reload_fonts {
            self.font_install = theme::install_fonts(ctx, &self.settings);
        }
        if reload_fonts || save {
            self.fonts = theme::fonts(&self.settings, &self.font_install);
        }
        if save {
            let _ = self.settings.save();
        }
    }

    fn rename_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(state) = self.rename.as_mut() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new("Rename")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(340.0, 0.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        state
                            .path
                            .parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    )
                    .small()
                    .color(pal.text_weak),
                );
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut state.text)
                        .desired_width(f32::INFINITY)
                        .hint_text("New name"),
                );
                if !state.focus {
                    edit.request_focus();
                    state.focus = true;
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                if let Some(error) = &state.error {
                    ui.label(egui::RichText::new(error).small().color(pal.drive_hot));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Rename").clicked() {
                        submit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if cancel {
            self.rename = None;
            return;
        }
        if !submit {
            return;
        }

        let Some(state) = self.rename.as_ref() else {
            return;
        };
        let path = state.path.clone();
        let name = state.text.clone();
        match actions::rename(&path, &name) {
            Ok(new_path) => {
                if path == self.root {
                    self.open_root(new_path.clone(), false);
                } else {
                    self.selected = new_path.clone();
                    if let Some(parent) = path.parent().map(|p| p.to_path_buf()) {
                        self.refresh_dir(&parent);
                    }
                }
                self.set_toast(ctx, format!("Renamed to {name}"));
                self.rename = None;
            }
            Err(error) => {
                if let Some(state) = self.rename.as_mut() {
                    state.error = Some(error);
                }
            }
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(paths) = self.confirm_delete.clone() else {
            return;
        };
        if paths.is_empty() {
            self.confirm_delete = None;
            return;
        }
        let mut confirmed = false;
        let mut cancelled = false;
        let count = paths.len();
        egui::Window::new("Move to Trash")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(420.0, 0.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| {
                if count == 1 {
                    ui.label("This item will be moved to the recycle bin / trash:");
                } else {
                    ui.label(format!(
                        "These {count} items will be moved to the recycle bin / trash:"
                    ));
                }
                let names: Vec<String> = paths
                    .iter()
                    .take(6)
                    .map(|path| {
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.to_string_lossy().to_string())
                    })
                    .collect();
                for name in names {
                    ui.label(egui::RichText::new(name).strong());
                }
                if count > 6 {
                    ui.label(
                        egui::RichText::new(format!("… and {} more", count - 6))
                            .small()
                            .color(pal.text_weak),
                    );
                }
                if count == 1 {
                    ui.label(
                        egui::RichText::new(paths[0].to_string_lossy().to_string())
                            .small()
                            .color(pal.text_weak),
                    );
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = if count == 1 {
                        "Delete".to_owned()
                    } else {
                        format!("Delete {count} items")
                    };
                    if ui.button(label).clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancelled = true;
        }
        if cancelled {
            self.confirm_delete = None;
            return;
        }
        if !confirmed {
            return;
        }

        self.confirm_delete = None;
        self.selection.clear();
        self.anchor = None;
        let mut parents: Vec<PathBuf> = Vec::new();
        for path in &paths {
            if let Some(parent) = path.parent() {
                if !parents.iter().any(|p| p == parent) {
                    parents.push(parent.to_path_buf());
                }
            }
        }
        let tx = self.act_tx.clone();
        self.actions_running += 1;
        std::thread::spawn(move || {
            let mut done = 0usize;
            let mut first_error = None;
            for path in &paths {
                match actions::delete_to_trash(path) {
                    Ok(()) => done += 1,
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            }
            let text = match first_error {
                None if done == 1 => "Moved 1 item to trash".to_owned(),
                None => format!("Moved {done} items to trash"),
                Some(error) => format!("Moved {done} of {} item(s): {error}", paths.len()),
            };
            let _ = tx.send(ActMsg {
                text,
                refresh: parents,
                rescan_all: false,
            });
        });
    }

    fn properties_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some((path, rows)) = self.properties.clone() else {
            return;
        };
        let mut open = true;
        let mut close = false;
        egui::Window::new("Properties")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(440.0, 0.0))
            .open(&mut open)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| {
                for (key, value) in &rows {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [110.0, 18.0],
                            egui::Label::new(egui::RichText::new(key).small().color(pal.text_weak)),
                        );
                        ui.label(egui::RichText::new(value).small());
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                    if ui.button("Show in file manager").clicked() {
                        let _ = actions::reveal_in_file_manager(&path);
                    }
                });
            });
        if close || !open {
            self.properties = None;
        }
    }

    fn toast(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some((text, started)) = self.toast.clone() else {
            return;
        };
        let now = ctx.input(|i| i.time);
        let age = now - started;
        if age > 6.0 {
            self.toast = None;
            return;
        }
        let alpha = if age > 5.0 { (6.0 - age) as f32 } else { 1.0 };
        egui::Area::new(egui::Id::new("toast"))
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -34.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.label(
                            egui::RichText::new(text)
                                .small()
                                .color(pal.text.gamma_multiply(alpha)),
                        );
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(120));
    }

    /// Handles files dragged from Explorer/Finder onto the window.
    fn handle_external_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        let target = self
            .drop_target
            .take()
            .or_else(|| self.files_target_dir())
            .unwrap_or_else(|| self.root.clone());
        self.start_copy(dropped, target, ctx);
    }

    /// Applies an in-app drag once the mouse button is released.
    fn handle_internal_drag(&mut self, ctx: &egui::Context) {
        let released = ctx.input(|i| i.pointer.any_released());
        if !released {
            return;
        }
        let Some(source) = self.drag_src.take() else {
            self.drop_target = None;
            return;
        };
        let Some(target) = self.drop_target.take() else {
            return;
        };
        if !target.is_dir() || target == source || target.starts_with(&source) {
            return;
        }
        self.start_copy(vec![source], target, ctx);
    }

    fn files_target_dir(&self) -> Option<PathBuf> {
        if self
            .nodes
            .get(&self.selected)
            .map(|n| n.is_dir)
            .unwrap_or(false)
        {
            Some(self.selected.clone())
        } else {
            self.selected.parent().map(|p| p.to_path_buf())
        }
    }

    /// Paints the item being dragged next to the pointer.
    fn paint_drag_ghost(&self, ctx: &egui::Context, pal: &Palette) {
        let Some((source, pointer)) = self
            .drag_src
            .as_ref()
            .zip(ctx.input(|i| i.pointer.interact_pos()))
        else {
            return;
        };
        let name = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| source.to_string_lossy().to_string());
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("drag-ghost"),
        ));
        let font = FontId::proportional(12.0);
        let galley = painter.layout_no_wrap(name, font, pal.text);
        let rect = Rect::from_min_size(
            Pos2::new(pointer.x + 14.0, pointer.y + 10.0),
            galley.size() + Vec2::new(18.0, 10.0),
        );
        painter.rect_filled(rect, 5.0, pal.panel);
        painter.rect_stroke(rect, 5.0, draw::line(pal.accent), egui::StrokeKind::Middle);
        painter.galley(rect.min + Vec2::new(9.0, 5.0), galley, pal.text);
        let hint = if self.drop_target.is_some() {
            "drop to copy here"
        } else {
            "drop on a folder to copy"
        };
        painter.text(
            Pos2::new(rect.left() + 9.0, rect.bottom() + 10.0),
            Align2::LEFT_TOP,
            hint,
            FontId::proportional(10.5),
            pal.text_weak,
        );
    }

    fn files_tab(&mut self, ui: &mut Ui, pal: &Palette) {
        // The Files tab lists the folder of the selection. For a drill-down row that
        // lives in a sub-folder outside the tree, make sure that folder can be listed.
        let target = self.files_target();
        self.ensure_node(&target);
        let (listed, loading, error) = match self.nodes.get(&target) {
            Some(node) => (node.children.is_some(), node.loading, node.error.clone()),
            None => (false, false, None),
        };
        if !listed && !loading && error.is_none() {
            self.request_list(&target, false);
        }

        let content = ui.available_rect_before_wrap();
        ui.painter().rect_filled(content, 0.0, pal.panel);
        if !listed {
            ui.allocate_rect(content, Sense::hover());
            ui.painter().text(
                content.center(),
                Align2::CENTER_CENTER,
                if let Some(err) = &error {
                    format!("Cannot read this folder: {err}")
                } else {
                    "Reading folder…".to_owned()
                },
                self.fonts.list.at(12.0),
                pal.text_weak,
            );
            return;
        }

        let (rows, key) = self.take_files_rows(&target);

        let header_h = HEADER_H;
        let (header_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), header_h), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(header_rect, 0.0, pal.panel_alt);
        painter.line_segment(
            [header_rect.left_bottom(), header_rect.right_bottom()],
            draw::line(pal.border),
        );
        let scale = self.fonts.list.scale();
        let cols = file_cols(
            Rect::from_min_max(
                header_rect.min,
                Pos2::new(header_rect.right() - SCROLL_RESERVE, header_rect.bottom()),
            ),
            scale,
        );
        let small = self.fonts.list.at(11.0);
        painter.text(
            Pos2::new(header_rect.left() + 30.0, header_rect.center().y),
            Align2::LEFT_CENTER,
            "Name",
            small.clone(),
            pal.text_weak,
        );
        if let Some(type_rect) = cols.kind {
            painter.text(
                Pos2::new(type_rect.left(), header_rect.center().y),
                Align2::LEFT_CENTER,
                "Type",
                small.clone(),
                pal.text_weak,
            );
        }
        painter.text(
            Pos2::new(cols.size.right(), header_rect.center().y),
            Align2::RIGHT_CENTER,
            "Bytes",
            small.clone(),
            pal.text_weak,
        );
        painter.text(
            cols.bar.center(),
            Align2::CENTER_CENTER,
            "Size",
            small,
            pal.text_weak,
        );

        ui.spacing_mut().item_spacing.y = 0.0;
        let row_h = self.fonts.list.row_height();
        // Shift-ranges follow the visible order of the list.
        let order: Vec<PathBuf> = rows.iter().map(|row| row.path.clone()).collect();
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    if let Some(row) = rows.get(index) {
                        self.file_row(ui, pal, row, &order);
                    }
                }
            });

        if rows.is_empty() {
            ui.painter().text(
                content.center(),
                Align2::CENTER_CENTER,
                "This folder is empty.",
                self.fonts.list.at(12.0),
                pal.text_weak,
            );
        }
        self.put_files_rows(rows, key);
    }

    fn file_row(&mut self, ui: &mut Ui, pal: &Palette, row: &FileRow, order: &[PathBuf]) {
        let width = ui.available_width();
        let row_h = self.fonts.list.row_height();
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click_and_drag());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let selected = self.is_selected(&row.path);
        let primary = row.path == self.selected && !self.selection.is_empty();
        let painter = ui.painter();
        let is_drop_target = self.drop_target.as_deref() == Some(row.path.as_path());
        if selected {
            painter.rect_filled(rect, 0.0, pal.selection);
        } else if response.hovered() {
            painter.rect_filled(rect, 0.0, pal.hover);
        }
        if primary {
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(2.5, rect.height())),
                0.0,
                pal.accent,
            );
        }
        if is_drop_target {
            painter.rect_filled(rect, 0.0, pal.selection);
            painter.rect_stroke(
                rect,
                0.0,
                draw::line_w(1.5, pal.accent),
                egui::StrokeKind::Inside,
            );
        }

        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 16.0, rect.center().y),
            Vec2::new(13.0, 13.0),
        );
        if row.is_dir {
            draw::folder_icon(painter, icon_rect, pal.folder);
        } else {
            let cat = scan::category_for_ext(
                row.path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default(),
            );
            draw::file_icon(painter, icon_rect, pal.cat[cat]);
        }

        let cols = file_cols(rect, self.fonts.list.scale());
        let name_left = rect.left() + 26.0;
        let name_right = match cols.kind {
            Some(kind) => kind.left() - 10.0,
            None => cols.bar.left() - 10.0,
        };
        draw::label(
            painter,
            Rect::from_min_max(
                Pos2::new(name_left, rect.top()),
                Pos2::new(name_right, rect.bottom()),
            ),
            &row.name,
            &self.fonts.list.at(13.0),
            pal.text,
            Align2::LEFT_CENTER,
        );
        if let Some(kind_rect) = cols.kind {
            draw::label(
                painter,
                Rect::from_min_max(
                    Pos2::new(kind_rect.left(), rect.top()),
                    Pos2::new(kind_rect.right() - 6.0, rect.bottom()),
                ),
                &row.kind,
                &self.fonts.list.at(11.0),
                pal.text_weak,
                Align2::LEFT_CENTER,
            );
        }
        draw::bar(
            painter,
            cols.bar,
            row.frac,
            if row.is_dir { pal.folder } else { pal.bar },
            pal.bar_track,
        );
        let size_text = if row.pending && row.size == 0 {
            "…".to_owned()
        } else {
            scan::human_size(row.size)
        };
        draw::label(
            painter,
            cols.size,
            &size_text,
            &self.fonts.list.at(12.0),
            pal.text,
            Align2::RIGHT_CENTER,
        );

        // Plain click selects one row; Ctrl toggles a row; Shift selects the range from
        // the anchor (Ctrl+Shift adds that range to the selection). The chart keeps
        // showing the folder, so selecting a file is safe.
        if response.clicked() && !response.double_clicked() {
            let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            let path = row.path.clone();
            if ctrl && !shift {
                self.toggle_selected(&path);
            } else if shift {
                self.extend_selection(order, &path, ctrl);
            } else {
                self.select_one(&path);
            }
        }
        if response.secondary_clicked() && !self.is_selected(&row.path) {
            let path = row.path.clone();
            self.select_one(&path);
        }
        // egui reports `drag_started` on press, so a plain click would look like
        // a drag. Require real pointer movement before starting one.
        if self.drag_src.is_none()
            && response.dragged()
            && ui.input(|i| i.pointer.is_decidedly_dragging())
        {
            self.drag_src = Some(row.path.clone());
        }
        if self.drag_src.is_some() && row.is_dir && ui.rect_contains_pointer(rect) {
            self.drop_target = Some(row.path.clone());
        }
        self.row_context_menu(&response, &row.path, row.is_dir);
        if response.double_clicked() {
            if row.is_dir {
                self.selected = row.path.clone();
                self.nodes.entry(row.path.clone()).or_insert_with(|| Node {
                    name: row.name.clone(),
                    is_dir: true,
                    totals: Totals::default(),
                    children: None,
                    expanded: false,
                    loading: false,
                    size_pending: false,
                    error: None,
                });
                self.toggle(&row.path);
            } else {
                self.open_with_default(ui.ctx(), &row.path);
            }
        }
        if response.hovered() {
            response.clone().on_hover_text(format!(
                "{}\n{}",
                row.path.display(),
                scan::human_size(row.size)
            ));
        }
    }
}

/// "General" settings page; returns whether anything changed.
fn general_page(ui: &mut Ui, pal: &Palette, settings: &mut Settings) -> bool {
    let mut changed = false;
    ui.add_space(2.0);
    ui.label(egui::RichText::new("Startup").strong());
    if ui
        .checkbox(
            &mut settings.start_in_last_folder,
            "Start in the last opened folder",
        )
        .changed()
    {
        changed = true;
    }
    let last = settings
        .last_folder
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "No folder has been opened yet.".to_owned());
    ui.label(egui::RichText::new(last).small().color(pal.text_weak));
    ui.add_space(10.0);
    ui.label(egui::RichText::new("Window").strong());
    let geometry = settings
        .window_state()
        .map(|window| {
            let state = if window.maximized {
                " · maximized"
            } else {
                ""
            };
            format!(
                "{} × {} at {}, {}{state}",
                window.width.round(),
                window.height.round(),
                window.x.round(),
                window.y.round()
            )
        })
        .unwrap_or_else(|| {
            "Position and size are saved once the window has been moved.".to_owned()
        });
    ui.label(egui::RichText::new(geometry).small().color(pal.text_weak));
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(10.0);
    ui.label(
        egui::RichText::new("Settings file")
            .small()
            .color(pal.text_weak),
    );
    ui.label(
        egui::RichText::new(
            settings::location()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "unavailable".to_owned()),
        )
        .small()
        .color(pal.text_weak),
    );
    changed
}

/// "Fonts" settings page. Returns `(changed, family_changed)`; the second flag means the
/// chosen system font must be registered with the context again.
fn fonts_page(
    ui: &mut Ui,
    pal: &Palette,
    settings: &mut Settings,
    fonts: &Fonts,
) -> (bool, bool) {
    let families = theme::system_families();
    let mut changed = false;
    let mut family_changed = false;
    ui.add_space(2.0);
    ui.label(
        egui::RichText::new("Pick a system font and size for each part of the window.")
            .small()
            .color(pal.text_weak),
    );
    ui.add_space(6.0);
    for (region, title, hint) in [
        ("tree", "Folder tree", "Names and sizes in the left panel"),
        ("chart", "Chart", "Donut labels and the category legend"),
        ("list", "File list", "Chart drill-down and the Files tab"),
    ] {
        ui.label(egui::RichText::new(title).strong());
        let pref = settings.font_mut(region);
        ui.horizontal(|ui| {
            let selected = pref
                .family
                .as_deref()
                .map(family_label)
                .unwrap_or_else(|| DEFAULT_FONT_LABEL.to_owned());
            egui::ComboBox::from_id_salt(("font-family", region))
                .width(198.0)
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(pref.family.is_none(), DEFAULT_FONT_LABEL)
                        .clicked()
                        && pref.family.take().is_some()
                    {
                        changed = true;
                        family_changed = true;
                    }
                    for family in families {
                        let selected = pref.family.as_deref() == Some(family.as_str());
                        if ui.selectable_label(selected, family.as_str()).clicked() && !selected {
                            pref.family = Some(family.clone());
                            changed = true;
                            family_changed = true;
                        }
                    }
                });
            ui.spacing_mut().slider_width = 104.0;
            if ui
                .add(
                    egui::Slider::new(&mut pref.size, settings::FONT_MIN..=settings::FONT_MAX)
                        .fixed_decimals(0)
                        .suffix(" px"),
                )
                .changed()
            {
                pref.size = settings::clamp_size(pref.size);
                changed = true;
            }
        });
        let preview = fonts.get(region);
        ui.label(
            egui::RichText::new("Aa 가나다 123")
                .font(preview.at(12.5))
                .color(pal.text),
        );
        ui.label(egui::RichText::new(hint).small().color(pal.text_weak));
        ui.add_space(10.0);
    }
    (changed, family_changed)
}

fn family_label(name: &str) -> String {
    if name.chars().count() > 30 {
        name.chars().take(29).collect::<String>() + "…"
    } else {
        name.to_owned()
    }
}

/// True when two geometries describe the same window to within half a point, which is
/// below anything a user can see or drag to.
fn same_geometry(a: &WindowState, b: &WindowState) -> bool {
    a.maximized == b.maximized
        && (a.x - b.x).abs() < 0.5
        && (a.y - b.y).abs() < 0.5
        && (a.width - b.width).abs() < 0.5
        && (a.height - b.height).abs() < 0.5
}

struct Cols {
    size: Rect,
    pct: Rect,
    bar: Rect,
}

fn tree_cols(rect: Rect, scale: f32) -> Cols {
    let right = rect.right() - 8.0;
    let pct_w = 44.0 * scale;
    let size_w = 74.0 * scale;
    let bar_w = (rect.width() * 0.22).clamp(80.0 * scale, 200.0 * scale);
    let pct = Rect::from_min_max(
        Pos2::new(right - pct_w, rect.top()),
        Pos2::new(right, rect.bottom()),
    );
    let size = Rect::from_min_max(
        Pos2::new(pct.left() - 8.0 - size_w, rect.top()),
        Pos2::new(pct.left() - 8.0, rect.bottom()),
    );
    let bar = Rect::from_center_size(
        Pos2::new(size.left() - 12.0 - bar_w * 0.5, rect.center().y),
        Vec2::new(bar_w, 10.0),
    );
    Cols { size, pct, bar }
}

struct FileCols {
    size: Rect,
    bar: Rect,
    kind: Option<Rect>,
}

fn file_cols(rect: Rect, scale: f32) -> FileCols {
    let width = rect.width();
    let right = rect.right() - 10.0;
    let size_w = 72.0 * scale;
    let bar_w = (width * 0.22).clamp(48.0 * scale, 150.0 * scale);
    let kind_w = if width > 430.0 * scale { 80.0 * scale } else { 0.0 };
    let size = Rect::from_min_max(
        Pos2::new(right - size_w, rect.top()),
        Pos2::new(right, rect.bottom()),
    );
    let bar = Rect::from_center_size(
        Pos2::new(size.left() - 10.0 - bar_w * 0.5, rect.center().y),
        Vec2::new(bar_w, 10.0),
    );
    let kind = if kind_w > 0.0 {
        Some(Rect::from_min_max(
            Pos2::new(bar.left() - 12.0 - kind_w, rect.top()),
            Pos2::new(bar.left() - 12.0, rect.bottom()),
        ))
    } else {
        None
    };
    FileCols { size, bar, kind }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
        self.track_window(ctx);

        if self.applied_theme != Some(self.light) {
            theme::apply(ctx, self.light);
            self.applied_theme = Some(self.light);
        }

        let title = format!("FolderSize — {}", self.root.display());
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            let scope = self.rescan_scope();
            self.rescan_subtree(&scope);
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Num1)) {
            self.tab = Tab::Chart;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Num2)) {
            self.tab = Tab::Files;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::D)) {
            self.light = !self.light;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && self.rename.is_none()
            && self.confirm_delete.is_none()
            && self.properties.is_none()
        {
            if self.settings_open {
                self.settings_open = false;
            } else {
                self.close_category();
            }
        }

        // Delete / Backspace moves the selection to the trash. Skipped while a text field
        // has focus (rename dialog, settings) so typing never deletes files.
        let text_focused = ctx.wants_keyboard_input();
        if !text_focused
            && self.rename.is_none()
            && self.confirm_delete.is_none()
            && self.properties.is_none()
        {
            let pressed = ctx.input(|i| {
                i.key_pressed(egui::Key::Delete)
                    || (i.key_pressed(egui::Key::Backspace) && !i.modifiers.command)
            });
            if pressed {
                let targets = self.delete_targets();
                if !targets.is_empty() {
                    self.confirm_delete = Some(targets);
                }
            }
        }

        let pal = self.palette();

        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::NONE
                    .fill(pal.panel)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| self.toolbar(ui, &pal));

        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::NONE
                    .fill(pal.panel_alt)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| self.status_ui(ui, &pal));

        if self.side_width <= 0.0 {
            self.side_width = (ctx.screen_rect().width() * 0.52).clamp(380.0, 760.0);
        }

        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(self.side_width)
            .min_width(360.0)
            .max_width(980.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| self.tree_panel(ui, &pal));

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal.bg))
            .show(ctx, |ui| self.detail_panel(ui, &pal));

        self.handle_external_drops(ctx);
        self.handle_internal_drag(ctx);
        self.apply_pending_action(ctx);
        self.dialogs(ctx, &pal);
        self.paint_drag_ghost(ctx, &pal);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_window();
    }
}
