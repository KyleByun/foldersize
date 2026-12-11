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
use crate::theme::{self, Palette};
use crate::ui as draw;

const ROW_H: f32 = 24.0;
const HEADER_H: f32 = 26.0;
const DRIVE_ROW_H: f32 = 36.0;
const TREE_HEADER_H: f32 = 32.0;
const CAT_LIST_LIMIT: usize = 300;
const SCROLL_RESERVE: f32 = 0.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Chart,
    Files,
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
    refresh: Option<PathBuf>,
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
    confirm_delete: Option<PathBuf>,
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
    pub fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        theme::install_fonts(&cc.egui_ctx);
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
                        touched.push(dir);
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
            if let Some(dir) = message.refresh {
                self.refresh_dir(&dir);
                if self.rename.is_none() && !self.selected.exists() {
                    self.selected = self.root.clone();
                    self.close_category();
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
                .on_hover_text("Re-reads every folder and rewrites the index (F5)")
                .clicked()
            {
                let root = self.root.clone();
                self.open_root(root, true);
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
        let (rows, key) = self.take_tree_rows();
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    if let Some(row) = rows.get(index) {
                        self.tree_row(ui, pal, row);
                    }
                }
            });
        let rows_height = rows.len() as f32 * ROW_H;
        self.put_tree_rows(rows, key);

        // A quiet hint in the empty space below the tree: the row actions are not
        // discoverable otherwise. Only shown when the list does not fill the panel.
        if list_rect.height() - rows_height > 60.0 {
            ui.painter().text(
                Pos2::new(list_rect.left() + 12.0, list_rect.bottom() - 12.0),
                Align2::LEFT_BOTTOM,
                "Right-click an item for actions · drag it onto a folder to copy",
                FontId::proportional(11.0),
                pal.text_weak.gamma_multiply(0.8),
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
        let small = FontId::proportional(11.0);
        painter.text(
            Pos2::new(rect.left() + 37.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Folder",
            small.clone(),
            pal.text_weak,
        );
        // Rows are laid out inside the scroll area, which is narrower by the scroll bar;
        // reserve the same space here so the column headers stay aligned.
        let cols = tree_cols(Rect::from_min_max(
            rect.min,
            Pos2::new(rect.right() - SCROLL_RESERVE, rect.bottom()),
        ));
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
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click_and_drag());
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

        let cols = tree_cols(rect);
        let name_rect = Rect::from_min_max(
            Pos2::new(rect.left() + indent + 29.0, rect.top()),
            Pos2::new(cols.bar.left() - 10.0, rect.bottom()),
        );
        let font = FontId::proportional(13.0);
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

        let small = FontId::proportional(12.0);
        if row.pending && row.size == 0 {
            draw::label(
                painter,
                cols.size,
                "scanning…",
                &FontId::proportional(11.0),
                pal.text_weak,
                Align2::RIGHT_CENTER,
            );
        } else if row.error {
            draw::label(
                painter,
                cols.size,
                "no access",
                &FontId::proportional(11.0),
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
                    &FontId::proportional(11.0),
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
            self.selected = row.path.clone();
            self.on_selection_changed();
        }
        if response.secondary_clicked() && self.selected != row.path {
            self.selected = row.path.clone();
            self.on_selection_changed();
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
            self.drive_row(ui, pal, &drive);
        }
    }

    fn drive_row(&self, ui: &mut Ui, pal: &Palette, drive: &Drive) {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), DRIVE_ROW_H), Sense::hover());
        let painter = ui.painter();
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
        let Some(node) = self.nodes.get(&self.selected) else {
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
                let list_h =
                    (avail.height() * 0.44).clamp(120.0, (avail.height() - 150.0).max(120.0));
                let chart_h = (avail.height() - list_h).max(80.0);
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
        let legend_h = 55.0 + data.len() as f32 * 26.0;

        let (donut_rect, legend_rect) = if content.width() > 520.0 {
            // Donut and legend are laid out as one group and centred in the panel.
            let legend_w = 300.0_f32.min(content.width() - 240.0);
            let side = (content.width() - legend_w - 26.0)
                .clamp(130.0, 215.0)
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
            let side = (content.height() * 0.52)
                .min(content.width() * 0.7)
                .clamp(90.0, 260.0);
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

        let hovered = draw::donut(ui, donut_rect, data, total, pal, title, sub);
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
        let name_font = FontId::proportional(12.5);
        let num_font = FontId::proportional(12.0);
        let small = FontId::proportional(11.0);
        let mut clicked = None;

        ui.painter().text(
            Pos2::new(rect.left() + 2.0, rect.top() + 10.0),
            Align2::LEFT_CENTER,
            "File categories · click to inspect",
            small.clone(),
            pal.text_weak,
        );
        if data.is_empty() {
            ui.painter().text(
                Pos2::new(rect.left() + 2.0, rect.top() + 36.0),
                Align2::LEFT_CENTER,
                "Nothing to show in this folder.",
                small,
                pal.text_weak,
            );
            return None;
        }

        let mut y = rect.top() + 22.0;
        for (cat, size) in data {
            let row = Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), 26.0));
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
            let pct_w = if rect.width() >= 240.0 { 46.0 } else { 0.0 };
            let size_w = if rect.width() >= 170.0 { 76.0 } else { 0.0 };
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
            y += 26.0;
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
            .layout_no_wrap(title.clone(), FontId::proportional(13.0), pal.text)
            .size()
            .x;
        ui.painter().text(
            Pos2::new(header.left() + 28.0, header.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(13.0),
            pal.text,
        );
        ui.painter().text(
            Pos2::new(header.left() + 40.0 + title_w, header.center().y),
            Align2::LEFT_CENTER,
            subtitle,
            FontId::proportional(11.0),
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
        let rows_height = (height - header_h).max(0.0);
        let total = cat_size.max(1);
        let row_font = FontId::proportional(12.5);
        let small = FontId::proportional(11.0);

        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .max_height(rows_height)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, files.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(hit) = files.get(index) else {
                        continue;
                    };
                    let (row, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), ROW_H),
                        Sense::click(),
                    );
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let painter = ui.painter();
                    if response.hovered() {
                        painter.rect_filled(row, 0.0, pal.hover);
                    }
                    let icon = Rect::from_center_size(
                        Pos2::new(row.left() + 14.0, row.center().y),
                        Vec2::new(11.0, 12.0),
                    );
                    draw::file_icon(painter, icon, pal.cat[cat]);

                    let right = row.right() - 10.0;
                    let size_rect = Rect::from_min_max(
                        Pos2::new(right - 72.0, row.top()),
                        Pos2::new(right, row.bottom()),
                    );
                    let bar_w = (row.width() * 0.16).clamp(40.0, 110.0);
                    let bar_rect = Rect::from_center_size(
                        Pos2::new(size_rect.left() - 12.0 - bar_w * 0.5, row.center().y),
                        Vec2::new(bar_w, 9.0),
                    );
                    let rel_left = if show_folder {
                        row.left() + row.width() * 0.52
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
                        &FontId::proportional(12.0),
                        pal.text,
                        Align2::RIGHT_CENTER,
                    );

                    let path = hit.path.clone();
                    let size = scan::human_size(hit.size);
                    if response.clicked() {
                        self.selected = path.clone();
                    }
                    if response.double_clicked() {
                        let _ = actions::reveal_in_file_manager(&path);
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
        let folder = self.selected.clone();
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
                let refresh = path.parent().map(|p| p.to_path_buf());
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
                self.confirm_delete = Some(path);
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

    fn set_toast(&mut self, ctx: &egui::Context, text: String) {
        self.toast = Some((text, ctx.input(|i| i.time)));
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
                refresh: Some(refresh),
                rescan_all: false,
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context, pal: &Palette) {
        self.rename_dialog(ctx, pal);
        self.delete_dialog(ctx, pal);
        self.properties_dialog(ctx, pal);
        self.toast(ctx, pal);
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
        let Some(path) = self.confirm_delete.clone() else {
            return;
        };
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new("Move to Trash")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(360.0, 0.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.panel)
                    .stroke(draw::line(pal.border)),
            )
            .show(ctx, |ui| {
                ui.label("This item will be moved to the recycle bin / trash:");
                ui.label(
                    egui::RichText::new(
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.to_string_lossy().to_string()),
                    )
                    .strong(),
                );
                ui.label(
                    egui::RichText::new(path.to_string_lossy().to_string())
                        .small()
                        .color(pal.text_weak),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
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
        let parent = path.parent().map(|p| p.to_path_buf());
        let tx = self.act_tx.clone();
        self.actions_running += 1;
        std::thread::spawn(move || {
            let text = match actions::delete_to_trash(&path) {
                Ok(()) => "Moved to trash".to_owned(),
                Err(error) => error,
            };
            let _ = tx.send(ActMsg {
                text,
                refresh: parent,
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
        let target = self.files_target();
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
                FontId::proportional(12.0),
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
        let cols = file_cols(Rect::from_min_max(
            header_rect.min,
            Pos2::new(header_rect.right() - SCROLL_RESERVE, header_rect.bottom()),
        ));
        let small = FontId::proportional(11.0);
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
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    if let Some(row) = rows.get(index) {
                        self.file_row(ui, pal, row);
                    }
                }
            });

        if rows.is_empty() {
            ui.painter().text(
                content.center(),
                Align2::CENTER_CENTER,
                "This folder is empty.",
                FontId::proportional(12.0),
                pal.text_weak,
            );
        }
        self.put_files_rows(rows, key);
    }

    fn file_row(&mut self, ui: &mut Ui, pal: &Palette, row: &FileRow) {
        let width = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::click_and_drag());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let selected = row.path == self.selected;
        let painter = ui.painter();
        let is_drop_target = self.drop_target.as_deref() == Some(row.path.as_path());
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

        let cols = file_cols(rect);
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
            &FontId::proportional(13.0),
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
                &FontId::proportional(11.0),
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
            &FontId::proportional(12.0),
            pal.text,
            Align2::RIGHT_CENTER,
        );

        let now = ui.input(|i| i.time);
        if response.clicked() && now >= self.suppress_clicks_until && self.selected != row.path {
            self.selected = row.path.clone();
            self.on_selection_changed();
        }
        if response.secondary_clicked() && self.selected != row.path {
            self.selected = row.path.clone();
            self.on_selection_changed();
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
        if response.double_clicked() && row.is_dir {
            self.suppress_clicks_until = now + 0.35;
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

struct Cols {
    size: Rect,
    pct: Rect,
    bar: Rect,
}

fn tree_cols(rect: Rect) -> Cols {
    let right = rect.right() - 8.0;
    let pct_w = 44.0;
    let size_w = 74.0;
    let bar_w = (rect.width() * 0.22).clamp(80.0, 200.0);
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

fn file_cols(rect: Rect) -> FileCols {
    let width = rect.width();
    let right = rect.right() - 10.0;
    let size_w = 72.0;
    let bar_w = (width * 0.22).clamp(48.0, 150.0);
    let kind_w = if width > 430.0 { 80.0 } else { 0.0 };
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
            let root = self.root.clone();
            self.open_root(root, true);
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
            self.close_category();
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
}
