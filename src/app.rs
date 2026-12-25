//! Application state, navigation, selection, actions and keyboard handling.
//! Drawing lives in `view.rs`.

use crate::config::{Config, NewTabPage, SortCol, StartPage, ThemePref, ViewMode};
use crate::convert::{self, Job, JobState, Target};
use crate::fsmodel::{self, Entry, SearchMsg};
use crate::icons::IconCache;
use crate::preview::{self, Compare, Previewer, Session};
use crate::shell::{self, DriveInfo, FileOp};
use crate::theme::{self, Palette};
use crate::util;
use egui::{Context, Pos2};
use notify::Watcher;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub enum Location {
    Home,
    Settings,
    Folder(PathBuf),
    Search { root: PathBuf, query: String },
    /// Recently opened files and folders (from Windows' Recent list).
    Recent,
    /// A user project: a named set of folders and files from anywhere.
    Project(u64),
}

impl Location {
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Location::Folder(p) => Some(p),
            Location::Search { root, .. } => Some(root),
            Location::Home | Location::Settings | Location::Recent | Location::Project(_) => None,
        }
    }
}

pub fn folder_title(p: &Path) -> String {
    match p.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => {
            let s = p.to_string_lossy().trim_end_matches('\\').to_string();
            if s.len() == 2 && s.ends_with(':') {
                let info = shell::drive_info(p);
                info.display()
            } else {
                s
            }
        }
    }
}

pub struct Tab {
    pub id: u64,
    pub loc: Location,
    pub back: Vec<Location>,
    pub fwd: Vec<Location>,
    pub entries: Vec<Entry>,
    pub index: HashMap<PathBuf, usize>,
    pub view: Vec<usize>,
    pub sel: HashSet<PathBuf>,
    pub focus: Option<PathBuf>,
    pub anchor: Option<PathBuf>,
    pub loading: bool,
    pub load_gen: u64,
    pub load_rx: Option<Receiver<(u64, Result<Vec<Entry>, String>)>>,
    pub error: Option<String>,
    pub filter: String,
    pub scroll_to: Option<usize>,
    pub reset_scroll: bool,
    pub watcher: Option<notify::RecommendedWatcher>,
    pub dirty: Arc<AtomicBool>,
    pub last_refresh: Instant,
    pub search_cancel: Option<Arc<AtomicBool>>,
    pub search_rx: Option<Receiver<SearchMsg>>,
    pub searching: bool,
    pub select_after_load: Option<PathBuf>,
    pub rename_after_load: Option<PathBuf>,
    pub grid_cols: usize,
    pub page_rows: usize,
    pub title: String,
    pub stats: (usize, u64, u64, u64),
}

impl Tab {
    fn new(id: u64, loc: Location) -> Tab {
        Tab {
            id,
            loc,
            back: vec![],
            fwd: vec![],
            entries: vec![],
            index: HashMap::new(),
            view: vec![],
            sel: HashSet::new(),
            focus: None,
            anchor: None,
            loading: false,
            load_gen: 0,
            load_rx: None,
            error: None,
            filter: String::new(),
            scroll_to: None,
            reset_scroll: true,
            watcher: None,
            dirty: Arc::new(AtomicBool::new(false)),
            last_refresh: Instant::now(),
            search_cancel: None,
            search_rx: None,
            searching: false,
            select_after_load: None,
            rename_after_load: None,
            grid_cols: 1,
            page_rows: 10,
            title: String::new(),
            stats: (usize::MAX, 0, 0, 0),
        }
    }

    pub fn entry(&self, vpos: usize) -> Option<&Entry> {
        self.view.get(vpos).and_then(|&i| self.entries.get(i))
    }
    pub fn vpos_of(&self, p: &Path) -> Option<usize> {
        let i = *self.index.get(p)?;
        self.view.iter().position(|&x| x == i)
    }
    pub fn selected(&self) -> Vec<Entry> {
        let mut v: Vec<(usize, &Entry)> = self.sel.iter().filter_map(|p| self.index.get(p).map(|&i| (i, &self.entries[i]))).collect();
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1.clone()).collect()
    }
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected().into_iter().map(|e| e.path).collect()
    }
    pub fn focus_vpos(&self) -> Option<usize> {
        self.focus.as_ref().and_then(|p| self.vpos_of(p))
    }
    pub fn select_only(&mut self, p: &Path) {
        self.sel.clear();
        self.sel.insert(p.to_path_buf());
        self.focus = Some(p.to_path_buf());
        self.anchor = Some(p.to_path_buf());
    }
    /// Selected count, selected bytes (files only).
    pub fn sel_stats(&mut self) -> (usize, u64) {
        let key = (self.sel.len(), self.load_gen, self.sel.iter().next().map(|p| p.as_os_str().len() as u64).unwrap_or(0));
        if self.stats.0 == key.0 && self.stats.2 == key.1 && self.stats.3 == key.2 {
            return (self.stats.0, self.stats.1);
        }
        let mut size = 0u64;
        for p in &self.sel {
            if let Some(&i) = self.index.get(p) {
                let e = &self.entries[i];
                if !e.is_dir {
                    size += e.size;
                }
            }
        }
        self.stats = (key.0, size, key.1, key.2);
        (key.0, size)
    }
}

pub fn rebuild_view(tab: &mut Tab, cfg: &Config) {
    let f = tab.filter.to_lowercase();
    let terms: Vec<&str> = f.split_whitespace().collect();
    tab.view = tab
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            if e.protected() || (e.hidden() && !cfg.show_hidden) {
                return false;
            }
            terms.iter().all(|t| fsmodel::term_matches(&e.lc, t))
        })
        .map(|(i, _)| i)
        .collect();
}

fn resort(tab: &mut Tab, cfg: &Config) {
    let col = if cfg.sort_col == SortCol::Folder && !matches!(tab.loc, Location::Search { .. }) { SortCol::Name } else { cfg.sort_col };
    fsmodel::sort_entries(&mut tab.entries, col, cfg.sort_asc);
    tab.index = tab.entries.iter().enumerate().map(|(i, e)| (e.path.clone(), i)).collect();
    rebuild_view(tab, cfg);
}

pub struct Rename {
    pub path: PathBuf,
    pub text: String,
    pub first: bool,
    pub error: Option<String>,
    pub is_dir: bool,
}

pub struct Look {
    pub session: Session,
    pub compare: Option<Compare>,
    pub sticky: bool,
    pub pressed_at: Instant,
}

pub struct Ring {
    pub center: Pos2,
    pub targets: Vec<Target>,
    pub entries: Vec<Entry>,
    pub opened: Instant,
    pub hover: Option<usize>,
    pub moved: bool,
    /// Slice under the pointer when the primary button went down (None = outside).
    pub press: Option<Option<usize>>,
}

pub struct Drag {
    pub paths: Vec<PathBuf>,
    pub start: Pos2,
    pub active: bool,
    pub source_dir: Option<PathBuf>,
    /// First dragged item, for the ghost picture.
    pub entry: Option<Entry>,
    /// When the drag became active (drives the pick-up animation).
    pub since: Option<Instant>,
}

pub struct Marquee {
    pub start: Pos2,
    pub base: HashSet<PathBuf>,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
    pub created: Instant,
    pub job: Option<u64>,
    pub reveal: Option<PathBuf>,
}

pub enum Undo {
    Rename(PathBuf, PathBuf),
    Created(PathBuf),
    Moved(Vec<(PathBuf, PathBuf)>),
    Copied(Vec<PathBuf>),
}

pub struct BatchRename {
    pub items: Vec<PathBuf>,
    pub find: String,
    pub replace: String,
    pub prefix: String,
    pub suffix: String,
    pub base: String,
    pub numbering: bool,
    pub start: u32,
    pub digits: usize,
    pub case: u8,
    pub ext: bool,
}

pub enum Dialog {
    BatchRename(BatchRename),
    Message(String, String),
    ConfirmDefault,
    /// Ask for a project name: a new project holding these paths, or renaming one.
    ProjectName { id: Option<u64>, name: String, items: Vec<PathBuf>, focus: bool },
    /// New version available / downloading / ready to restart.
    Update,
}

pub enum OpMsg {
    Done { err: Option<String>, undo: Option<Undo>, select: Vec<PathBuf> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    Items,
    Background,
}

#[derive(Clone, Debug)]
pub enum Act {
    Open,
    OpenNewTab,
    OpenNewWindow,
    OpenWith,
    OpenWithApp(String),
    MenuSettings,
    SetWallpaper,
    RunAsAdmin,
    Cut,
    Copy,
    Paste,
    PasteInto(PathBuf),
    Rename,
    Delete(bool),
    CopyPath,
    Properties,
    NativeMenu,
    Pin(PathBuf),
    Unpin(PathBuf),
    PinMove(PathBuf, i32),
    PinPick(bool),
    OpenPath(PathBuf),
    OpenRecent(bool),
    OpenProject(u64, bool),
    ProjectNew(Vec<PathBuf>),
    ProjectAdd(u64, Vec<PathBuf>),
    ProjectRemove(u64, Vec<PathBuf>),
    ProjectRename(u64),
    ProjectDelete(u64),
    ProjectOpenAll(u64),
    NavToggle(&'static str),
    NavCollapse(String),
    RestartForUpdate,
    Convert(Target),
    NewFolder,
    NewFile(&'static str, &'static str),
    SelectAll,
    SelectNone,
    Invert,
    Refresh,
    Undo,
    Terminal,
    Preview,
    SetView(ViewMode),
    SetSort(SortCol),
    SortDir(bool),
    ToggleHidden,
    ToggleExt,
    TogglePane,
    ToggleCompact,
    Options,
    NewTab,
    CloseTab(usize),
    Back,
    Forward,
    Up,
    Home,
    Navigate(PathBuf),
    NavigateNewTab(PathBuf),
    FolderProperties,
}

pub struct BlinkApp {
    pub cfg: Config,
    pub cfg_dirty: Option<Instant>,
    pub pal: Palette,
    pub dark: bool,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub next_id: u64,
    pub icons: IconCache,
    pub previewer: Previewer,
    pub look: Option<Look>,
    pub pane: Option<Session>,
    pub ring: Option<Ring>,
    pub jobs: Vec<Job>,
    pub toasts: Vec<Toast>,
    pub dialog: Option<Dialog>,
    pub addr_edit: Option<String>,
    pub addr_first: bool,
    pub focus_search: bool,
    pub rename: Option<Rename>,
    pub drag: Option<Drag>,
    pub drop_target: Option<PathBuf>,
    /// Project row under the pointer while dragging (drop adds to that project).
    pub drop_project: Option<u64>,
    pub updater: crate::update::Updater,
    /// Thumbnail size used by the icon grid (so the drag ghost can reuse loaded thumbnails).
    pub grid_thumb_px: u16,
    pub marquee: Option<Marquee>,
    pub item_rects: Vec<(PathBuf, egui::Rect)>,
    pub user_folders: Vec<(String, PathBuf)>,
    pub drives: Arc<Mutex<Vec<DriveInfo>>>,
    pub recent: Arc<Mutex<Vec<(String, PathBuf, Option<SystemTime>)>>>,
    pub tree: HashMap<PathBuf, Option<Vec<PathBuf>>>,
    pub expanded: HashSet<PathBuf>,
    pub tree_tx: Sender<(PathBuf, Vec<PathBuf>)>,
    pub tree_rx: Receiver<(PathBuf, Vec<PathBuf>)>,
    pub typeahead: (String, Instant),
    pub last_click: Option<(PathBuf, Instant)>,
    pub pending_rename: Option<(PathBuf, Instant)>,
    pub cut_set: HashSet<PathBuf>,
    pub undo: Vec<Undo>,
    pub fonts_rx: Option<Receiver<egui::FontDefinitions>>,
    pub ops_tx: Sender<OpMsg>,
    pub ops_rx: Receiver<OpMsg>,
    pub hwnd: isize,
    pub prefetch_at: Option<(PathBuf, Instant)>,
    pub settings_cat: usize,
    pub settings_query: String,
    pub key_state: [bool; 3],
    pub next_toast: u64,
    pub ctx: Context,
    pub frame_no: u64,
    pub drive_letters_seen: u32,
}

pub fn app_icon() -> egui::IconData {
    // A small folder with a spark, drawn procedurally (no binary assets).
    let s = 32usize;
    let mut px = vec![0u8; s * s * 4];
    let mut put = |x: usize, y: usize, c: [u8; 4]| {
        let i = (y * s + x) * 4;
        px[i..i + 4].copy_from_slice(&c);
    };
    for y in 6..27 {
        for x in 2..30 {
            let tab = y < 10 && x < 14;
            let body = y >= 9;
            if tab || body {
                let shade = if y < 12 { [0xF5, 0xC2, 0x3D, 255] } else { [0xFF, 0xD3, 0x5C, 255] };
                put(x, y, shade);
            }
        }
    }
    for i in 0..10 {
        let (x, y) = (20 - i / 2, 12 + i);
        put(x, y, [0x1E, 0x6F, 0xD9, 255]);
        put(x + 1, y, [0x1E, 0x6F, 0xD9, 255]);
    }
    egui::IconData { rgba: px, width: s as u32, height: s as u32 }
}

impl BlinkApp {
    pub fn new(cc: &eframe::CreationContext, cfg: Config, start: Option<PathBuf>, select: Option<PathBuf>) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let ctx = cc.egui_ctx.clone();
        let mut hwnd = 0isize;
        if let Ok(h) = cc.window_handle() {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                hwnd = w.hwnd.get();
            }
        }
        shell::set_main_hwnd(hwnd);
        shell::style_window(hwnd);

        ctx.set_fonts(theme::base_fonts());
        let (ftx, frx) = channel();
        std::thread::spawn(move || {
            let f = theme::with_fallback_fonts(theme::base_fonts());
            let _ = ftx.send(f);
        });
        let dark = match cfg.theme {
            ThemePref::System => shell::system_uses_dark(),
            ThemePref::Dark => true,
            ThemePref::Light => false,
        };
        cfg.apply_globals();
        let pal = theme::palette(dark);
        theme::apply(&ctx, &pal, cfg.compact);
        egui_extras_install(&ctx);
        preview::warm_up();
        convert::warm_up();

        let (tree_tx, tree_rx) = channel();
        let (ops_tx, ops_rx) = channel();
        let mut app = BlinkApp {
            icons: IconCache::new(&ctx),
            previewer: Previewer::new(dark),
            cfg,
            cfg_dirty: None,
            pal,
            dark,
            tabs: vec![],
            active: 0,
            next_id: 1,
            look: None,
            pane: None,
            ring: None,
            jobs: vec![],
            toasts: vec![],
            dialog: None,
            addr_edit: None,
            addr_first: false,
            focus_search: false,
            rename: None,
            drag: None,
            drop_target: None,
            drop_project: None,
            updater: crate::update::Updater::default(),
            grid_thumb_px: 96,
            marquee: None,
            item_rects: vec![],
            user_folders: shell::user_folders().items,
            drives: Arc::new(Mutex::new(Vec::new())),
            recent: Arc::new(Mutex::new(Vec::new())),
            tree: HashMap::new(),
            expanded: HashSet::new(),
            tree_tx,
            tree_rx,
            typeahead: (String::new(), Instant::now()),
            last_click: None,
            pending_rename: None,
            cut_set: HashSet::new(),
            undo: vec![],
            fonts_rx: Some(frx),
            ops_tx,
            ops_rx,
            hwnd,
            prefetch_at: None,
            settings_cat: 0,
            settings_query: String::new(),
            key_state: [false; 3],
            next_toast: 1,
            ctx: ctx.clone(),
            frame_no: 0,
            drive_letters_seen: 0,
        };
        app.refresh_drives();
        app.load_recent();
        match start {
            Some(p) if p.is_dir() => app.open_tab(Location::Folder(p), true),
            _ => {
                let saved: Vec<PathBuf> = app.cfg.last_tabs.iter().filter(|p| p.is_dir()).cloned().collect();
                let active = app.cfg.last_active.min(saved.len().saturating_sub(1));
                match app.cfg.start_page {
                    StartPage::RestoreTabs if !saved.is_empty() => {
                        for p in saved {
                            app.open_tab(Location::Folder(p), false);
                        }
                        app.active = active;
                    }
                    StartPage::LastFolder if !saved.is_empty() => {
                        app.open_tab(Location::Folder(saved[active].clone()), true);
                    }
                    _ => app.open_tab(Location::Home, true),
                }
            }
        }
        if let Some(s) = select {
            app.tabs[0].select_after_load = Some(s);
        }
        crate::update::cleanup_old();
        if app.cfg.auto_update {
            let ctx = app.ctx.clone();
            app.updater.check(&ctx, 4000);
        }
        app
    }

    pub fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Opens Settings in its own tab (or switches to it), optionally at a category.
    pub fn open_settings(&mut self, cat: Option<usize>) {
        if let Some(c) = cat {
            self.settings_cat = c.min(crate::settings::CATEGORIES.len() - 1);
        }
        if let Some(i) = self.tabs.iter().position(|t| t.loc == Location::Settings) {
            self.active = i;
        } else {
            self.open_tab(Location::Settings, true);
        }
    }

    pub fn mark_cfg(&mut self) {
        self.cfg_dirty = Some(Instant::now());
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
        self.pal = theme::palette(dark);
        theme::apply(&self.ctx, &self.pal, self.cfg.compact);
        self.previewer.set_dark(dark);
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        let id = self.next_toast;
        self.next_toast += 1;
        self.toasts.push(Toast { id, text: text.into(), error, created: Instant::now(), job: None, reveal: None });
    }

    pub fn error_box(&mut self, title: &str, msg: impl Into<String>) {
        self.dialog = Some(Dialog::Message(title.to_string(), msg.into()));
    }

    // ------------------------------------------------------------ home data

    pub fn refresh_drives(&mut self) {
        let d = self.drives.clone();
        std::thread::spawn(move || {
            let roots = shell::drive_roots();
            // Fast first pass (letters only) so the sidebar never waits on a slow network drive.
            {
                let mut g = d.lock().unwrap();
                if g.is_empty() {
                    *g = roots.iter().map(|r| DriveInfo { root: r.clone(), label: String::new(), total: 0, free: 0, kind: 3 }).collect();
                }
            }
            let infos: Vec<DriveInfo> = roots.iter().map(|r| shell::drive_info(r)).collect();
            *d.lock().unwrap() = infos;
        });
    }

    pub fn load_recent(&mut self) {
        let r = self.recent.clone();
        std::thread::spawn(move || {
            let Some(dir) = shell::recent_folder() else { return };
            let mut v: Vec<(String, PathBuf, Option<SystemTime>)> = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|de| {
                            let p = de.path();
                            if util::ext_lower(&util::file_name(&p)) != "lnk" {
                                return None;
                            }
                            let m = de.metadata().ok()?.modified().ok();
                            Some((util::file_stem(&p), p, m))
                        })
                        .collect()
                })
                .unwrap_or_default();
            v.sort_by(|a, b| b.2.cmp(&a.2));
            v.truncate(30);
            *r.lock().unwrap() = v;
        });
    }

    pub fn expand_tree(&mut self, p: &Path) {
        self.expanded.insert(p.to_path_buf());
        if self.tree.contains_key(p) {
            return;
        }
        self.tree.insert(p.to_path_buf(), None);
        let tx = self.tree_tx.clone();
        let pp = p.to_path_buf();
        let hidden = self.cfg.show_hidden;
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let kids = fsmodel::list_subdirs(&pp, hidden);
            let _ = tx.send((pp, kids));
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------ tabs & navigation

    pub fn open_tab(&mut self, loc: Location, activate: bool) {
        let id = self.next_id;
        self.next_id += 1;
        let mut t = Tab::new(id, Location::Home);
        t.loc = loc;
        self.tabs.push(t);
        let idx = self.tabs.len() - 1;
        if activate {
            self.active = idx;
        }
        self.load_tab(idx);
    }

    pub fn close_tab(&mut self, i: usize, ctx: &Context) {
        if self.tabs.len() == 1 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if let Some(c) = &self.tabs[i].search_cancel {
            c.store(true, Ordering::Relaxed);
        }
        self.tabs.remove(i);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if self.active > i {
            self.active -= 1;
        }
        self.rename = None;
    }

    /// Starts the freshly installed version where the user is, then closes this one.
    pub fn restart_after_update(&mut self, ctx: &Context) {
        let mut tabs = Vec::new();
        let mut active = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(p) = t.loc.folder() {
                if i == self.active {
                    active = tabs.len();
                }
                tabs.push(p.to_path_buf());
            }
        }
        self.cfg.last_tabs = tabs;
        self.cfg.last_active = active;
        self.cfg.save();
        if let Ok(exe) = std::env::current_exe() {
            let mut cmd = std::process::Command::new(exe);
            if let Some(d) = self.current_dir() {
                cmd.arg(d);
            }
            if cmd.spawn().is_ok() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        self.toast("Couldn't restart Blink. Close it and open it again to use the new version.", true);
    }

    /// Reloads every tab showing this project (after items were added or removed).
    pub fn reload_project_tabs(&mut self, id: u64) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].loc == Location::Project(id) {
                self.refresh_tab(i);
            }
        }
    }

    pub fn navigate(&mut self, loc: Location) {
        let i = self.active;
        if self.tabs[i].loc == loc {
            self.refresh_tab(i);
            return;
        }
        let old = std::mem::replace(&mut self.tabs[i].loc, loc);
        // Going up selects the folder we came from, like Explorer.
        let came_from = old.folder().map(|p| p.to_path_buf());
        self.tabs[i].back.push(old);
        self.tabs[i].fwd.clear();
        self.tabs[i].filter.clear();
        self.load_tab(i);
        if let (Some(from), Some(now)) = (came_from, self.tabs[i].loc.folder().map(|p| p.to_path_buf())) {
            if from.parent() == Some(now.as_path()) {
                self.tabs[i].select_after_load = Some(from);
            }
        }
    }

    pub fn go_back(&mut self) {
        let i = self.active;
        if let Some(l) = self.tabs[i].back.pop() {
            let cur = std::mem::replace(&mut self.tabs[i].loc, l);
            let from = cur.folder().map(|p| p.to_path_buf());
            self.tabs[i].fwd.push(cur);
            self.tabs[i].filter.clear();
            self.load_tab(i);
            self.tabs[i].select_after_load = from;
        }
    }

    pub fn go_forward(&mut self) {
        let i = self.active;
        if let Some(l) = self.tabs[i].fwd.pop() {
            let cur = std::mem::replace(&mut self.tabs[i].loc, l);
            self.tabs[i].back.push(cur);
            self.tabs[i].filter.clear();
            self.load_tab(i);
        }
    }

    pub fn go_up(&mut self) {
        let parent = match &self.tab().loc {
            Location::Folder(p) => p.parent().map(|x| x.to_path_buf()),
            Location::Search { root, .. } => Some(root.clone()),
            Location::Home | Location::Settings | Location::Recent | Location::Project(_) => None,
        };
        match parent {
            Some(p) => self.navigate(Location::Folder(p)),
            None => {
                if !matches!(self.tab().loc, Location::Home) {
                    self.navigate(Location::Home)
                }
            }
        }
    }

    pub fn navigate_text(&mut self, text: &str) {
        let t = util::expand_env(text.trim().trim_matches('"'));
        if t.is_empty() || t.eq_ignore_ascii_case("home") || t.eq_ignore_ascii_case("this pc") {
            self.navigate(Location::Home);
            return;
        }
        if t.eq_ignore_ascii_case("settings") || t.eq_ignore_ascii_case("blink:settings") || t.eq_ignore_ascii_case("flint:settings") {
            self.open_settings(None);
            return;
        }
        if t.eq_ignore_ascii_case("recent") || t.eq_ignore_ascii_case("shell:recent") {
            self.navigate(Location::Recent);
            return;
        }
        if let Some(pr) = self.cfg.projects.iter().find(|p| p.name.eq_ignore_ascii_case(&t)) {
            let id = pr.id;
            self.navigate(Location::Project(id));
            return;
        }
        let mut t2 = t.clone();
        if t2.len() == 2 && t2.ends_with(':') {
            t2.push('\\');
        }
        let p = PathBuf::from(&t2);
        let p = if p.is_relative() {
            match self.tab().loc.folder() {
                Some(f) if f.join(&p).exists() => f.join(&p),
                _ => p,
            }
        } else {
            p
        };
        if p.is_dir() {
            self.navigate(Location::Folder(p));
        } else if p.is_file() {
            if let Err(e) = shell::open(&p) {
                self.toast(e, true);
            }
        } else if t.to_lowercase().starts_with("shell:") || t.starts_with("::") {
            shell::open_in_real_explorer(&t);
        } else if !shell::run_command(&t) {
            self.error_box("Blink File Explorer", format!("Windows can't find '{}'. Check the spelling and try again.", t));
        }
    }

    pub fn refresh_tab(&mut self, i: usize) {
        let keep: Vec<PathBuf> = self.tabs[i].sel.iter().cloned().collect();
        self.load_tab_keep(i, true);
        self.tabs[i].sel = keep.into_iter().collect();
    }

    pub fn load_tab(&mut self, i: usize) {
        self.load_tab_keep(i, false);
    }

    fn load_tab_keep(&mut self, i: usize, keep: bool) {
        self.icons.new_generation();
        let ctx = self.ctx.clone();
        let show_hidden = self.cfg.show_hidden;
        let t = &mut self.tabs[i];
        if let Some(c) = t.search_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        t.search_rx = None;
        t.searching = false;
        t.error = None;
        t.load_gen += 1;
        t.last_refresh = Instant::now();
        t.dirty.store(false, Ordering::Relaxed);
        if !keep {
            t.sel.clear();
            t.focus = None;
            t.anchor = None;
            t.reset_scroll = true;
        }
        t.title = match &t.loc {
            Location::Home => "Home".into(),
            Location::Settings => "Settings".into(),
            Location::Folder(p) => folder_title(p),
            Location::Search { root, query } => format!("Search results in {} — {}", folder_title(root), query),
            Location::Recent => "Recent".into(),
            Location::Project(id) => self.cfg.projects.iter().find(|p| p.id == *id).map(|p| p.name.clone()).unwrap_or_else(|| "Project".into()),
        };
        match t.loc.clone() {
            Location::Settings => {
                t.loading = false;
                t.entries.clear();
                t.view.clear();
            }
            Location::Home => {
                t.entries.clear();
                t.index.clear();
                t.view.clear();
                t.loading = false;
                t.watcher = None;
                self.refresh_drives();
                self.load_recent();
            }
            Location::Folder(p) => {
                t.loading = true;
                if !keep {
                    t.entries.clear();
                    t.view.clear();
                    t.index.clear();
                }
                let (tx, rx) = channel();
                t.load_rx = Some(rx);
                let gen = t.load_gen;
                let pp = p.clone();
                let c2 = ctx.clone();
                std::thread::Builder::new()
                    .name("list".into())
                    .spawn(move || {
                        let r = fsmodel::list_dir(&pp).map_err(|e| e.to_string());
                        let _ = tx.send((gen, r));
                        c2.request_repaint();
                    })
                    .ok();
                // Live updates.
                let dirty = t.dirty.clone();
                let c3 = ctx.clone();
                let w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                    if let Ok(ev) = res {
                        if !matches!(ev.kind, notify::EventKind::Access(_)) {
                            dirty.store(true, Ordering::Relaxed);
                            c3.request_repaint_after(std::time::Duration::from_millis(120));
                        }
                    }
                });
                t.watcher = w.ok().and_then(|mut w| w.watch(&p, notify::RecursiveMode::NonRecursive).ok().map(|_| w));
            }
            Location::Recent | Location::Project(_) => {
                let loc = t.loc.clone();
                let items: Vec<PathBuf> = match &loc {
                    Location::Project(id) => self.cfg.projects.iter().find(|p| p.id == *id).map(|p| p.items.clone()).unwrap_or_default(),
                    _ => Vec::new(),
                };
                let t = &mut self.tabs[i];
                t.loading = true;
                t.watcher = None;
                if !keep {
                    t.entries.clear();
                    t.view.clear();
                    t.index.clear();
                }
                let (tx, rx) = channel();
                t.load_rx = Some(rx);
                let gen = t.load_gen;
                let c2 = ctx.clone();
                std::thread::Builder::new()
                    .name("collection".into())
                    .spawn(move || {
                        let paths = if matches!(loc, Location::Recent) { recent_targets() } else { items };
                        let _ = tx.send((gen, Ok(entries_for(paths))));
                        c2.request_repaint();
                    })
                    .ok();
            }
            Location::Search { root, query } => {
                t.entries.clear();
                t.index.clear();
                t.view.clear();
                t.loading = false;
                t.watcher = None;
                t.searching = true;
                let cancel = Arc::new(AtomicBool::new(false));
                let (tx, rx) = channel();
                t.search_cancel = Some(cancel.clone());
                t.search_rx = Some(rx);
                let c2 = ctx.clone();
                fsmodel::search(root, query, show_hidden, cancel, tx, move || c2.request_repaint());
            }
        }
    }

    /// Per-frame background message pumping.
    pub fn pump(&mut self, ctx: &Context) {
        if let Some(rx) = &self.fonts_rx {
            if let Ok(f) = rx.try_recv() {
                ctx.set_fonts(f);
                self.fonts_rx = None;
            }
        }
        self.icons.pump(ctx);
        let tabs_ptr = &self.tabs;
        let active = self.active;
        self.previewer.pump(ctx, |p| {
            let t = &tabs_ptr[active];
            t.index.get(p).and_then(|&i| t.entries.get(i)).and_then(|e| e.modified)
        });
        while let Ok((p, kids)) = self.tree_rx.try_recv() {
            self.tree.insert(p, Some(kids));
        }
        while let Ok(m) = self.ops_rx.try_recv() {
            match m {
                OpMsg::Done { err, undo, select } => {
                    if let Some(e) = err {
                        self.toast(e, true);
                    }
                    if let Some(u) = undo {
                        self.undo.push(u);
                    }
                    let a = self.active;
                    if !select.is_empty() {
                        let t = &mut self.tabs[a];
                        t.sel = select.iter().cloned().collect();
                        t.focus = select.first().cloned();
                        t.anchor = t.focus.clone();
                        t.select_after_load = select.first().cloned();
                    }
                    if matches!(self.tabs[a].loc, Location::Folder(_) | Location::Project(_) | Location::Recent) {
                        self.refresh_tab(a);
                    }
                }
            }
        }
        // Directory listings
        for i in 0..self.tabs.len() {
            let mut got = None;
            if let Some(rx) = &self.tabs[i].load_rx {
                if let Ok(r) = rx.try_recv() {
                    got = Some(r);
                }
            }
            if let Some((gen, r)) = got {
                if gen != self.tabs[i].load_gen {
                    continue;
                }
                let cfg = &self.cfg;
                let t = &mut self.tabs[i];
                t.load_rx = None;
                t.loading = false;
                match r {
                    Ok(v) => {
                        t.entries = v;
                        resort(t, cfg);
                        let idx = &t.index;
                        t.sel.retain(|p| idx.contains_key(p));
                        if let Some(p) = t.select_after_load.take() {
                            if t.index.contains_key(&p) {
                                t.sel.clear();
                                t.sel.insert(p.clone());
                                t.focus = Some(p.clone());
                                t.anchor = Some(p.clone());
                                t.scroll_to = t.vpos_of(&p);
                            }
                        }
                        if let Some(p) = t.rename_after_load.take() {
                            if let Some(&ix) = t.index.get(&p) {
                                let e = t.entries[ix].clone();
                                t.sel.clear();
                                t.sel.insert(p.clone());
                                t.focus = Some(p.clone());
                                t.scroll_to = t.vpos_of(&p);
                                self.rename = Some(self.make_rename(&e));
                            }
                        }
                    }
                    Err(e) => {
                        t.entries.clear();
                        t.view.clear();
                        t.index.clear();
                        t.error = Some(e);
                    }
                }
            }
            // Search results stream in.
            let mut batch = Vec::new();
            let mut done = false;
            if let Some(rx) = &self.tabs[i].search_rx {
                while let Ok(m) = rx.try_recv() {
                    match m {
                        SearchMsg::Batch(b) => batch.extend(b),
                        SearchMsg::Done => done = true,
                    }
                }
            }
            if !batch.is_empty() {
                let t = &mut self.tabs[i];
                let base = t.entries.len();
                for (k, e) in batch.into_iter().enumerate() {
                    t.index.insert(e.path.clone(), base + k);
                    t.entries.push(e);
                }
                rebuild_view(t, &self.cfg);
            }
            if done {
                let t = &mut self.tabs[i];
                t.searching = false;
                t.search_rx = None;
                if self.cfg.sort_col != SortCol::Name || !self.cfg.sort_asc {
                    resort(t, &self.cfg);
                }
            }
            // Watcher refresh (throttled).
            let t = &self.tabs[i];
            if t.dirty.load(Ordering::Relaxed) && t.last_refresh.elapsed().as_millis() > 300 && !t.loading {
                self.refresh_tab(i);
            }
        }
        // Jobs
        for j in self.jobs.iter_mut() {
            if j.finished_at.is_none() {
                let st = j.state.lock().unwrap().clone();
                match st {
                    JobState::Running => {}
                    JobState::Done(outs) => {
                        j.finished_at = Some(Instant::now());
                        let id = self.next_toast;
                        self.next_toast += 1;
                        let text = if outs.len() == 1 {
                            format!("Created {}", util::file_name(&outs[0]))
                        } else {
                            format!("Created {} files", outs.len())
                        };
                        self.toasts.retain(|t| t.job != Some(j.id));
                        self.toasts.push(Toast { id, text, error: false, created: Instant::now(), job: None, reveal: outs.first().cloned() });
                        self.previewer.invalidate(Path::new(""));
                    }
                    JobState::Failed(e) => {
                        j.finished_at = Some(Instant::now());
                        let id = self.next_toast;
                        self.next_toast += 1;
                        self.toasts.retain(|t| t.job != Some(j.id));
                        self.toasts.push(Toast { id, text: format!("{} failed: {}", j.title, e), error: true, created: Instant::now(), job: None, reveal: None });
                    }
                }
            }
        }
        self.jobs.retain(|j| j.finished_at.map(|t| t.elapsed().as_secs() < 2).unwrap_or(true));
        self.toasts.retain(|t| t.job.is_some() || t.created.elapsed().as_secs() < if t.error { 8 } else { 6 });

        // Drive hot-plug: refresh drive list when letters change.
        if self.frame_no % 120 == 0 {
            let mask = shell::drive_roots().len() as u32;
            if mask != self.drive_letters_seen {
                self.drive_letters_seen = mask;
                self.refresh_drives();
            }
        }
        // Settings save (debounced).
        if let Some(t) = self.cfg_dirty {
            if t.elapsed().as_millis() > 800 {
                // Remember open folders for "When Blink starts".
        let mut active = 0;
        let mut tabs = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(p) = t.loc.folder() {
                if i == self.active {
                    active = tabs.len();
                }
                tabs.push(p.to_path_buf());
            }
        }
        self.cfg.last_tabs = tabs;
        self.cfg.last_active = active;
        self.cfg.save();
                self.cfg_dirty = None;
            }
        }
        // Prefetch the focused file's preview so Space is instant.
        if let Some((p, t)) = &self.prefetch_at {
            if t.elapsed().as_millis() > 25 {
                let p = p.clone();
                self.prefetch_at = None;
                let tab = &self.tabs[self.active];
                if let Some(&i) = tab.index.get(&p) {
                    let e = tab.entries[i].clone();
                    if !matches!(preview::kind_of(&e), preview::Kind::Media | preview::Kind::Pdf) || self.cfg.preview_pane {
                        self.previewer.request(&e, ctx);
                    }
                }
            }
        }
        self.frame_no += 1;
    }

    pub fn note_selection_changed(&mut self) {
        let t = &self.tabs[self.active];
        if t.sel.len() == 1 {
            if let Some(p) = t.sel.iter().next() {
                self.prefetch_at = Some((p.clone(), Instant::now()));
            }
        } else if t.sel.len() == 2 {
            // Compare prefetch: both images.
            let sel = t.selected();
            if sel.iter().all(preview::is_image) {
                for e in &sel {
                    self.previewer.request(e, &self.ctx);
                }
            }
        }
    }

    // ------------------------------------------------------------ selection helpers

    pub fn click_item(&mut self, vpos: usize, ctrl: bool, shift: bool) {
        let t = &mut self.tabs[self.active];
        let Some(e) = t.entry(vpos) else { return };
        let p = e.path.clone();
        if shift {
            let a = t.anchor.as_ref().and_then(|a| t.vpos_of(a)).unwrap_or(0);
            let (lo, hi) = (a.min(vpos), a.max(vpos));
            if !ctrl {
                t.sel.clear();
            }
            for v in lo..=hi {
                if let Some(e) = t.entry(v) {
                    let pp = e.path.clone();
                    t.sel.insert(pp);
                }
            }
            t.focus = Some(p);
        } else if ctrl {
            if !t.sel.remove(&p) {
                t.sel.insert(p.clone());
            }
            t.focus = Some(p.clone());
            t.anchor = Some(p);
        } else {
            t.select_only(&p);
        }
        self.note_selection_changed();
    }

    pub fn move_focus(&mut self, delta: isize, shift: bool, ctrl: bool, absolute: Option<usize>) {
        let t = &mut self.tabs[self.active];
        if t.view.is_empty() {
            return;
        }
        let n = t.view.len() as isize;
        let cur = t.focus_vpos().map(|v| v as isize);
        let next = match absolute {
            Some(a) => a as isize,
            None => match cur {
                Some(c) => (c + delta).clamp(0, n - 1),
                None => 0,
            },
        }
        .clamp(0, n - 1) as usize;
        let p = t.entry(next).unwrap().path.clone();
        if shift {
            let a = t.anchor.as_ref().and_then(|a| t.vpos_of(a)).unwrap_or(next);
            let (lo, hi) = (a.min(next), a.max(next));
            t.sel.clear();
            for v in lo..=hi {
                let pp = t.entry(v).unwrap().path.clone();
                t.sel.insert(pp);
            }
            t.focus = Some(p);
        } else if ctrl {
            t.focus = Some(p);
        } else {
            t.select_only(&p);
        }
        t.scroll_to = Some(next);
        self.note_selection_changed();
        if let Some(l) = &mut self.look {
            if l.compare.is_none() {
                let tab = &self.tabs[self.active];
                if let Some(e) = tab.entry(next) {
                    let e = e.clone();
                    self.previewer.request(&e, &self.ctx);
                    l.session = Session::new(e, &self.ctx, self.cfg.look_autoplay);
                    // prefetch neighbours
                    for d in [-1isize, 1] {
                        let v = next as isize + d;
                        if v >= 0 {
                            if let Some(ne) = tab.entry(v as usize) {
                                if !ne.is_dir && !matches!(preview::kind_of(ne), preview::Kind::Media | preview::Kind::Pdf) {
                                    let ne = ne.clone();
                                    self.previewer.request(&ne, &self.ctx);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn typeahead_char(&mut self, c: char) {
        let now = Instant::now();
        if now.duration_since(self.typeahead.1).as_millis() > 900 {
            self.typeahead.0.clear();
        }
        self.typeahead.1 = now;
        let lc: String = c.to_lowercase().collect();
        self.typeahead.0.push_str(&lc);
        let q = self.typeahead.0.clone();
        let t = &self.tabs[self.active];
        let start = t.focus_vpos().unwrap_or(0);
        let n = t.view.len();
        // Repeating the same letter cycles through matches.
        let single_repeat = q.chars().count() > 1 && q.chars().all(|x| Some(x) == q.chars().next());
        let needle: String = if single_repeat { q.chars().next().unwrap().to_string() } else { q.clone() };
        let offset = if needle.chars().count() == 1 { 1 } else { 0 };
        for k in 0..n {
            let v = (start + offset + k) % n;
            if t.entry(v).map(|e| e.lc.starts_with(&needle)).unwrap_or(false) {
                self.move_focus(0, false, false, Some(v));
                return;
            }
        }
    }

    // ------------------------------------------------------------ rename

    pub fn make_rename(&self, e: &Entry) -> Rename {
        let text = e.display_name(self.cfg.show_ext).to_string();
        Rename { path: e.path.clone(), text, first: true, error: None, is_dir: e.is_dir }
    }

    pub fn begin_rename(&mut self) {
        let sel = self.tab().selected();
        if sel.len() > 1 {
            self.dialog = Some(Dialog::BatchRename(BatchRename {
                items: sel.iter().map(|e| e.path.clone()).collect(),
                find: String::new(),
                replace: String::new(),
                prefix: String::new(),
                suffix: String::new(),
                base: String::new(),
                numbering: false,
                start: 1,
                digits: 2,
                case: 0,
                ext: false,
            }));
            return;
        }
        if let Some(e) = sel.first() {
            let a = self.active;
            self.tabs[a].scroll_to = self.tabs[a].vpos_of(&e.path);
            self.rename = Some(self.make_rename(e));
        }
    }

    /// Returns true when the rename was applied (or nothing changed).
    pub fn commit_rename(&mut self) -> bool {
        let Some(r) = self.rename.take() else { return true };
        let old_name = util::file_name(&r.path);
        let mut new_name = r.text.trim_end().to_string();
        if !self.cfg.show_ext && !r.is_dir {
            let ext = util::ext_lower(&old_name);
            if !ext.is_empty() && util::ext_lower(&old_name).len() > 0 {
                let orig_ext = &old_name[old_name.len() - ext.len()..];
                new_name = format!("{}.{}", new_name, orig_ext);
            }
        }
        if new_name == old_name {
            return true;
        }
        if let Err(e) = util::validate_name(&new_name) {
            self.rename = Some(Rename { error: Some(e), first: false, ..r });
            return false;
        }
        let dest = r.path.with_file_name(&new_name);
        if dest.exists() && !dest.to_string_lossy().eq_ignore_ascii_case(&r.path.to_string_lossy()) {
            self.rename = Some(Rename { error: Some(format!("There is already a file with the name \"{}\".", new_name)), first: false, ..r });
            return false;
        }
        match std::fs::rename(&r.path, &dest) {
            Ok(()) => {
                self.undo.push(Undo::Rename(r.path.clone(), dest.clone()));
                let a = self.active;
                let t = &mut self.tabs[a];
                t.select_after_load = Some(dest.clone());
                t.sel.clear();
                t.sel.insert(dest.clone());
                t.focus = Some(dest);
                self.refresh_tab(a);
                true
            }
            Err(e) => {
                self.error_box("Rename", format!("Couldn't rename \"{}\": {}", old_name, e));
                false
            }
        }
    }

    pub fn apply_batch_rename(&mut self, b: &BatchRename) {
        let names = batch_names(b);
        let mut errors = Vec::new();
        // Two-phase to allow swaps (a->b, b->a).
        let mut temps = Vec::new();
        for (i, (src, new)) in b.items.iter().zip(names.iter()).enumerate() {
            if util::file_name(src) == *new {
                continue;
            }
            if let Err(e) = util::validate_name(new) {
                errors.push(format!("{}: {}", new, e));
                continue;
            }
            let tmp = src.with_file_name(format!(".blink-rn-{}-{}", std::process::id(), i));
            match std::fs::rename(src, &tmp) {
                Ok(()) => temps.push((src.clone(), tmp, src.with_file_name(new))),
                Err(e) => errors.push(format!("{}: {}", util::file_name(src), e)),
            }
        }
        let mut sel = Vec::new();
        for (src, tmp, dest) in temps {
            let dest = if dest.exists() {
                let stem = util::file_stem(&dest);
                let ext = util::ext_lower(&util::file_name(&dest));
                util::unique_path(dest.parent().unwrap(), &stem, &ext)
            } else {
                dest
            };
            match std::fs::rename(&tmp, &dest) {
                Ok(()) => {
                    self.undo.push(Undo::Rename(src, dest.clone()));
                    sel.push(dest);
                }
                Err(e) => {
                    let _ = std::fs::rename(&tmp, &src);
                    errors.push(format!("{}: {}", util::file_name(&src), e));
                }
            }
        }
        let a = self.active;
        self.tabs[a].sel = sel.into_iter().collect();
        self.refresh_tab(a);
        if !errors.is_empty() {
            self.error_box("Rename", errors.join("\n"));
        }
    }

    // ------------------------------------------------------------ file operations

    pub fn spawn_op(&mut self, op: FileOp, from: Vec<PathBuf>, to: Option<PathBuf>) {
        if from.is_empty() {
            return;
        }
        let tx = self.ops_tx.clone();
        let hwnd = self.hwnd;
        let ctx = self.ctx.clone();
        std::thread::Builder::new()
            .name("fileop".into())
            .spawn(move || {
                shell::com_init_sta();
                // Predict destinations for undo + re-selection.
                let planned: Vec<(PathBuf, PathBuf, bool)> = match (&op, &to) {
                    (FileOp::Copy | FileOp::Move, Some(d)) => from
                        .iter()
                        .filter_map(|f| f.file_name().map(|n| (f.clone(), d.join(n), d.join(n).exists())))
                        .collect(),
                    _ => vec![],
                };
                let r = shell::file_op(op, &from, to.as_deref(), hwnd);
                let mut undo = None;
                let mut select = Vec::new();
                if r.is_ok() {
                    match op {
                        FileOp::Move => {
                            let moved: Vec<(PathBuf, PathBuf)> = planned.iter().filter(|(s, d, _)| !s.exists() && d.exists()).map(|(s, d, _)| (s.clone(), d.clone())).collect();
                            select = moved.iter().map(|m| m.1.clone()).collect();
                            if !moved.is_empty() {
                                undo = Some(Undo::Moved(moved));
                            }
                        }
                        FileOp::Copy => {
                            let created: Vec<PathBuf> = planned.iter().filter(|(_, d, existed)| !existed && d.exists()).map(|(_, d, _)| d.clone()).collect();
                            select = created.clone();
                            if !created.is_empty() {
                                undo = Some(Undo::Copied(created));
                            }
                        }
                        _ => {}
                    }
                }
                let _ = tx.send(OpMsg::Done { err: r.err(), undo, select });
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn paste_into(&mut self, dest: PathBuf) {
        let Some((files, cut)) = shell::clipboard_get_files() else { return };
        if cut {
            self.spawn_op(FileOp::Move, files, Some(dest));
            self.cut_set.clear();
        } else {
            self.spawn_op(FileOp::Copy, files, Some(dest));
        }
    }

    /// Drop handling shared by internal drags and files dropped from other apps.
    pub fn drop_files(&mut self, files: Vec<PathBuf>, dest: PathBuf, force_copy: bool) {
        let files: Vec<PathBuf> = files.into_iter().filter(|f| f != &dest && f.parent() != Some(dest.as_path()) && !dest.starts_with(f)).collect();
        if files.is_empty() {
            return;
        }
        let same_volume = files[0].components().next() == dest.components().next();
        let op = if force_copy || !same_volume { FileOp::Copy } else { FileOp::Move };
        self.spawn_op(op, files, Some(dest));
    }

    pub fn do_undo(&mut self) {
        let Some(u) = self.undo.pop() else {
            self.toast("Nothing to undo", false);
            return;
        };
        let r: Result<(), String> = match u {
            Undo::Rename(a, b) => std::fs::rename(&b, &a).map_err(|e| e.to_string()),
            Undo::Created(p) => {
                self.spawn_op(FileOp::Recycle, vec![p], None);
                Ok(())
            }
            Undo::Moved(v) => {
                for (src, dst) in v {
                    if let Some(parent) = src.parent() {
                        self.spawn_op(FileOp::Move, vec![dst], Some(parent.to_path_buf()));
                    }
                }
                Ok(())
            }
            Undo::Copied(v) => {
                self.spawn_op(FileOp::Recycle, v, None);
                Ok(())
            }
        };
        if let Err(e) = r {
            self.toast(format!("Undo failed: {}", e), true);
        }
        let a = self.active;
        self.refresh_tab(a);
    }

    pub fn new_folder(&mut self) {
        let Some(dir) = self.current_dir() else { return };
        let p = util::unique_path(&dir, "New folder", "");
        match std::fs::create_dir(&p) {
            Ok(()) => {
                self.undo.push(Undo::Created(p.clone()));
                let a = self.active;
                self.tabs[a].rename_after_load = Some(p);
                self.refresh_tab(a);
            }
            Err(e) => self.error_box("New folder", format!("Couldn't create the folder: {}", e)),
        }
    }

    pub fn new_file(&mut self, base: &str, ext: &str) {
        let Some(dir) = self.current_dir() else { return };
        let p = util::unique_path(&dir, base, ext);
        let content: &[u8] = match ext {
            "docx" => &[],
            _ => b"",
        };
        let r = if ext == "docx" {
            let _ = content;
            convert_new_docx(&p)
        } else if ext == "xlsx" {
            let mut wb = rust_xlsxwriter::Workbook::new();
            let _ = wb.add_worksheet();
            wb.save(&p).map_err(|e| e.to_string())
        } else {
            std::fs::write(&p, content).map_err(|e| e.to_string())
        };
        match r {
            Ok(()) => {
                self.undo.push(Undo::Created(p.clone()));
                let a = self.active;
                self.tabs[a].rename_after_load = Some(p);
                self.refresh_tab(a);
            }
            Err(e) => self.error_box("New", format!("Couldn't create the file: {}", e)),
        }
    }

    pub fn current_dir(&self) -> Option<PathBuf> {
        match &self.tabs[self.active].loc {
            Location::Folder(p) => Some(p.clone()),
            _ => None,
        }
    }

    pub fn start_convert(&mut self, entries: Vec<Entry>, target: Target) {
        if let Some(m) = target.missing {
            self.toast(format!("{} — {}", target.label, m), true);
            return;
        }
        let id = self.next_toast;
        self.next_toast += 1;
        let job = convert::start(id, entries, target, self.ctx.clone());
        self.toasts.push(Toast { id, text: job.title.clone(), error: false, created: Instant::now(), job: Some(id), reveal: None });
        self.jobs.push(job);
    }

    pub fn reveal(&mut self, p: &Path) {
        if let Some(parent) = p.parent() {
            let a = self.active;
            if self.tabs[a].loc != Location::Folder(parent.to_path_buf()) {
                self.navigate(Location::Folder(parent.to_path_buf()));
            }
            let t = &mut self.tabs[a];
            t.select_after_load = Some(p.to_path_buf());
            self.refresh_tab(a);
        }
    }

    // ------------------------------------------------------------ DirectLook

    pub fn open_look(&mut self, sticky: bool) {
        let sel = self.tab().selected();
        let ctx = self.ctx.clone();
        if sel.len() == 2 && sel.iter().all(preview::is_video) {
            self.look = Some(Look {
                session: Session::new(sel[0].clone(), &ctx, false),
                compare: Some(Compare::new_video(sel[0].clone(), sel[1].clone(), &ctx, self.cfg.look_autoplay)),
                sticky,
                pressed_at: Instant::now(),
            });
            return;
        }
        if sel.len() == 2 && sel.iter().all(preview::is_image) {
            for e in &sel {
                self.previewer.request(e, &ctx);
            }
            let first = sel[0].clone();
            self.look = Some(Look {
                session: Session::new(first, &ctx, false),
                compare: Some(Compare::new(sel[0].clone(), sel[1].clone())),
                sticky,
                pressed_at: Instant::now(),
            });
            return;
        }
        let e = match self.tab().focus.clone().and_then(|f| sel.iter().find(|e| e.path == f).cloned()).or_else(|| sel.first().cloned()) {
            Some(e) => e,
            None => return,
        };
        self.previewer.request(&e, &ctx);
        self.look = Some(Look { session: Session::new(e, &ctx, self.cfg.look_autoplay), compare: None, sticky, pressed_at: Instant::now() });
    }

    // ------------------------------------------------------------ actions

    pub fn act(&mut self, a: Act, ctx: &Context) {
        let sel = self.tab().selected();
        let paths: Vec<PathBuf> = sel.iter().map(|e| e.path.clone()).collect();
        match a {
            Act::Open => self.open_entries(&sel, false),
            Act::OpenNewTab => {
                for e in sel.iter().filter(|e| e.is_dir) {
                    self.open_tab(Location::Folder(e.path.clone()), false);
                }
            }
            Act::OpenNewWindow => {
                if let Ok(exe) = std::env::current_exe() {
                    let target = sel.iter().find(|e| e.is_dir).map(|e| e.path.clone()).or_else(|| self.current_dir());
                    let mut c = std::process::Command::new(exe);
                    if let Some(t) = target {
                        c.arg(t);
                    }
                    let _ = c.spawn();
                }
            }
            Act::OpenWith => {
                if let Some(e) = sel.first() {
                    let _ = shell::open_with_dialog(&e.path);
                }
            }
            Act::OpenWithApp(name) => {
                let files: Vec<PathBuf> = sel.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
                if let Some(e) = sel.iter().find(|e| !e.is_dir) {
                    if let Err(err) = shell::open_with_app(&e.ext, &name, &files) {
                        self.toast(err, true);
                    }
                }
            }
            Act::SetWallpaper => {
                if let Some(e) = sel.first() {
                    if shell::set_wallpaper(&e.path) {
                        self.toast("Desktop background set", false);
                    } else {
                        self.toast("Windows couldn't use this picture as the background", true);
                    }
                }
            }
            Act::RunAsAdmin => {
                if let Some(e) = sel.first() {
                    let _ = shell::run_as_admin(&e.path);
                }
            }
            Act::Cut => {
                if shell::clipboard_set_files(&paths, true) {
                    self.cut_set = paths.into_iter().collect();
                }
            }
            Act::Copy => {
                if shell::clipboard_set_files(&paths, false) {
                    self.cut_set.clear();
                }
            }
            Act::Paste => {
                if let Some(d) = self.current_dir() {
                    self.paste_into(d);
                }
            }
            Act::PasteInto(d) => self.paste_into(d),
            Act::Rename => self.begin_rename(),
            Act::Delete(_) if matches!(self.tab().loc, Location::Project(_)) => {
                if let Location::Project(id) = self.tab().loc.clone() {
                    if !paths.is_empty() {
                        self.act(Act::ProjectRemove(id, paths), ctx);
                    }
                }
            }
            Act::Delete(perm) => {
                if !paths.is_empty() {
                    let perm = perm || !self.cfg.use_recycle_bin;
                    self.spawn_op(if perm { FileOp::DeletePermanently } else { FileOp::Recycle }, paths, None);
                }
            }
            Act::CopyPath => {
                let s: Vec<String> = if paths.is_empty() {
                    self.current_dir().map(|d| vec![format!("\"{}\"", d.display())]).unwrap_or_default()
                } else {
                    paths.iter().map(|p| format!("\"{}\"", p.display())).collect()
                };
                if shell::clipboard_set_text(&s.join("\r\n")) {
                    self.toast(if s.len() == 1 { "Path copied".to_string() } else { format!("{} paths copied", s.len()) }, false);
                }
            }
            Act::Properties => {
                if paths.is_empty() {
                    if let Some(d) = self.current_dir() {
                        shell::properties(&[d]);
                    }
                } else {
                    shell::properties(&paths);
                }
            }
            Act::FolderProperties => {
                if let Some(d) = self.current_dir() {
                    shell::properties(&[d]);
                }
            }
            Act::NativeMenu => {
                let (x, y) = shell::cursor_pos();
                let p = if paths.is_empty() { self.current_dir().map(|d| vec![d]).unwrap_or_default() } else { paths };
                if !p.is_empty() {
                    if let Err(e) = shell::show_native_context_menu(&p, x, y) {
                        self.toast(e, true);
                    }
                    let a = self.active;
                    self.tabs[a].dirty.store(true, Ordering::Relaxed);
                }
            }
            Act::Pin(p) => {
                if !self.cfg.pins.contains(&p) && !self.user_folders.iter().any(|u| u.1 == p) {
                    self.cfg.pins.push(p);
                    self.mark_cfg();
                }
            }
            Act::Unpin(p) => {
                self.cfg.pins.retain(|x| x != &p);
                self.mark_cfg();
            }
            Act::PinMove(p, d) => {
                if let Some(i) = self.cfg.pins.iter().position(|x| x == &p) {
                    let j = i as i32 + d;
                    if j >= 0 && (j as usize) < self.cfg.pins.len() {
                        self.cfg.pins.swap(i, j as usize);
                        self.mark_cfg();
                    }
                }
            }
            Act::PinPick(folder) => {
                if let Some(p) = shell::pick_path(folder) {
                    self.act(Act::Pin(p), ctx);
                }
            }
            Act::OpenPath(p) => {
                if p.is_dir() {
                    self.navigate(Location::Folder(p));
                } else if let Err(e) = shell::open(&p) {
                    self.toast(format!("{}: {}", util::file_name(&p), e), true);
                }
            }
            Act::OpenRecent(new_tab) => {
                if new_tab {
                    self.open_tab(Location::Recent, true);
                } else {
                    self.navigate(Location::Recent);
                }
            }
            Act::OpenProject(id, new_tab) => {
                if new_tab {
                    self.open_tab(Location::Project(id), true);
                } else {
                    self.navigate(Location::Project(id));
                }
            }
            Act::ProjectNew(items) => {
                let n = self.cfg.projects.len() + 1;
                self.dialog = Some(Dialog::ProjectName { id: None, name: format!("Project {}", n), items, focus: true });
            }
            Act::ProjectRename(id) => {
                if let Some(p) = self.cfg.projects.iter().find(|p| p.id == id) {
                    self.dialog = Some(Dialog::ProjectName { id: Some(id), name: p.name.clone(), items: Vec::new(), focus: true });
                }
            }
            Act::ProjectAdd(id, items) => {
                let mut added = 0;
                let mut name = String::new();
                if let Some(p) = self.cfg.projects.iter_mut().find(|p| p.id == id) {
                    for it in items {
                        if !p.items.contains(&it) {
                            p.items.push(it);
                            added += 1;
                        }
                    }
                    name = p.name.clone();
                }
                if added > 0 {
                    self.mark_cfg();
                    self.toast(format!("Added {} to {}", if added == 1 { "1 item".to_string() } else { format!("{} items", added) }, name), false);
                    self.reload_project_tabs(id);
                }
            }
            Act::ProjectRemove(id, items) => {
                if let Some(p) = self.cfg.projects.iter_mut().find(|p| p.id == id) {
                    let before = p.items.len();
                    p.items.retain(|x| !items.contains(x));
                    let n = before - p.items.len();
                    if n > 0 {
                        let name = p.name.clone();
                        self.mark_cfg();
                        self.toast(format!("Removed {} from {} · files kept", if n == 1 { "1 item".to_string() } else { format!("{} items", n) }, name), false);
                        self.reload_project_tabs(id);
                    }
                }
            }
            Act::ProjectDelete(id) => {
                self.cfg.projects.retain(|p| p.id != id);
                self.mark_cfg();
                for i in 0..self.tabs.len() {
                    if self.tabs[i].loc == Location::Project(id) {
                        self.tabs[i].loc = Location::Home;
                        self.load_tab(i);
                    }
                }
                self.toast("Project removed · files kept", false);
            }
            Act::ProjectOpenAll(id) => {
                let items = self.cfg.projects.iter().find(|p| p.id == id).map(|p| p.items.clone()).unwrap_or_default();
                let mut first = true;
                for it in items.iter().filter(|p| p.is_dir()) {
                    self.open_tab(Location::Folder(it.clone()), first);
                    first = false;
                }
                if first {
                    self.toast("This project has no folders to open", false);
                }
            }
            Act::NavToggle(which) => {
                let n = &mut self.cfg.nav;
                match which {
                    "quick" => n.quick = !n.quick,
                    "recent" => n.recent = !n.recent,
                    "projects" => n.projects = !n.projects,
                    "pc" => n.this_pc = !n.this_pc,
                    "recycle" => n.recycle = !n.recycle,
                    _ => {}
                }
                self.mark_cfg();
            }
            Act::RestartForUpdate => self.restart_after_update(ctx),
            Act::NavCollapse(key) => {
                if let Some(i) = self.cfg.nav_collapsed.iter().position(|k| k == &key) {
                    self.cfg.nav_collapsed.remove(i);
                } else {
                    self.cfg.nav_collapsed.push(key);
                }
                self.mark_cfg();
            }
            Act::Convert(t) => self.start_convert(sel, t),
            Act::NewFolder => self.new_folder(),
            Act::NewFile(base, ext) => self.new_file(base, ext),
            Act::SelectAll => {
                let t = self.tab();
                let all: Vec<PathBuf> = t.view.iter().map(|&i| t.entries[i].path.clone()).collect();
                t.sel = all.into_iter().collect();
            }
            Act::SelectNone => self.tab().sel.clear(),
            Act::Invert => {
                let t = self.tab();
                let inv: HashSet<PathBuf> = t.view.iter().map(|&i| t.entries[i].path.clone()).filter(|p| !t.sel.contains(p)).collect();
                t.sel = inv;
            }
            Act::Refresh => {
                let a = self.active;
                self.icons = IconCache::new(ctx);
                self.refresh_tab(a);
            }
            Act::Undo => self.do_undo(),
            Act::Terminal => {
                let d = sel.iter().find(|e| e.is_dir && sel.len() == 1).map(|e| e.path.clone()).or_else(|| self.current_dir());
                if let Some(d) = d {
                    shell::open_terminal(&d);
                }
            }
            Act::Preview => self.open_look(true),
            Act::SetView(v) => {
                self.cfg.view_mode = v;
                self.mark_cfg();
            }
            Act::SetSort(c) => {
                if self.cfg.sort_col == c {
                    self.cfg.sort_asc = !self.cfg.sort_asc;
                } else {
                    self.cfg.sort_col = c;
                    self.cfg.sort_asc = c == SortCol::Name || c == SortCol::Type || c == SortCol::Folder;
                }
                self.resort_all();
            }
            Act::SortDir(asc) => {
                self.cfg.sort_asc = asc;
                self.resort_all();
            }
            Act::ToggleHidden => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.mark_cfg();
                let cfg = self.cfg.clone();
                for t in self.tabs.iter_mut() {
                    rebuild_view(t, &cfg);
                }
                self.tree.clear();
                let exp: Vec<PathBuf> = self.expanded.iter().cloned().collect();
                for p in exp {
                    self.expand_tree(&p);
                }
            }
            Act::ToggleExt => {
                self.cfg.show_ext = !self.cfg.show_ext;
                self.mark_cfg();
            }
            Act::TogglePane => {
                self.cfg.preview_pane = !self.cfg.preview_pane;
                self.mark_cfg();
                self.pane = None;
                self.note_selection_changed();
            }
            Act::ToggleCompact => {
                self.cfg.compact = !self.cfg.compact;
                theme::apply(ctx, &self.pal, self.cfg.compact);
                self.mark_cfg();
            }
            Act::Options => self.open_settings(None),
            Act::MenuSettings => self.open_settings(Some(crate::settings::CAT_CONTEXT_MENU)),
            Act::NewTab => {
                let loc = match (self.cfg.new_tab, self.tab().loc.clone()) {
                    (NewTabPage::SameFolder, Location::Folder(p)) => Location::Folder(p),
                    _ => Location::Home,
                };
                self.open_tab(loc, true);
            }
            Act::CloseTab(i) => self.close_tab(i, ctx),
            Act::Back => self.go_back(),
            Act::Forward => self.go_forward(),
            Act::Up => self.go_up(),
            Act::Home => self.navigate(Location::Home),
            Act::Navigate(p) => self.navigate(Location::Folder(p)),
            Act::NavigateNewTab(p) => self.open_tab(Location::Folder(p), false),
        }
    }

    pub fn resort_all(&mut self) {
        self.mark_cfg();
        let cfg = self.cfg.clone();
        for t in self.tabs.iter_mut() {
            resort(t, &cfg);
        }
    }

    pub fn open_entries(&mut self, sel: &[Entry], new_tab: bool) {
        let dirs: Vec<&Entry> = sel.iter().filter(|e| e.is_dir).collect();
        let files: Vec<&Entry> = sel.iter().filter(|e| !e.is_dir).collect();
        if dirs.len() == 1 && !new_tab && files.is_empty() {
            self.navigate(Location::Folder(dirs[0].path.clone()));
        } else {
            for d in dirs {
                self.open_tab(Location::Folder(d.path.clone()), false);
            }
        }
        for f in files.iter().take(32) {
            if f.ext == "lnk" {
                // Shortcuts to folders open inside Blink.
                if let Some(target) = resolve_folder_shortcut(&f.path) {
                    self.navigate(Location::Folder(target));
                    continue;
                }
            }
            if let Err(e) = shell::open(&f.path) {
                self.toast(format!("{}: {}", f.name, e), true);
            }
        }
    }

    // ------------------------------------------------------------ keyboard

    pub fn handle_keys(&mut self, ctx: &Context) {
        use egui::{Key, Modifiers};
        let typing = ctx.wants_keyboard_input();
        // Ctrl+C / X / V never reach egui as key events (winit turns them into clipboard
        // events, and only when the clipboard holds text), so poll the keyboard directly.
        let focused = ctx.input(|i| i.focused);
        let mut edge = [false; 3];
        if focused {
            let ctrl_down = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x11) } < 0;
            for (k, vk) in [0x43i32, 0x58, 0x56].iter().enumerate() {
                let down = ctrl_down && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(*vk) } < 0;
                edge[k] = down && !self.key_state[k];
                self.key_state[k] = down;
            }
        }
        if self.dialog.is_some() {
            return;
        }

        // ---- DirectLook keys
        if self.look.is_some() {
            let (space_pressed, space_down, esc, enter, up, down, left, right, tab) = ctx.input(|i| {
                let sp = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Space, pressed: true, repeat: false, .. }));
                (
                    sp,
                    i.key_down(Key::Space),
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::ArrowUp),
                    i.key_pressed(Key::ArrowDown),
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                    i.key_pressed(Key::Tab),
                )
            });
            let hold_ms = self.cfg.hold_space_ms as u128;
            let look = self.look.as_mut().unwrap();
            if esc {
                self.look = None;
                return;
            }
            if !look.sticky && !space_down {
                if look.pressed_at.elapsed().as_millis() < hold_ms {
                    look.sticky = true; // a tap keeps it open
                } else {
                    self.look = None; // released after holding: peek ends
                    return;
                }
            } else if look.sticky && space_pressed {
                self.look = None;
                return;
            }
            let look = self.look.as_mut().unwrap();
            if let Some(cmp) = &mut look.compare {
                if cmp.is_video() {
                    if tab {
                        cmp.mode = match cmp.mode {
                            preview::CompareMode::SideBySide => preview::CompareMode::Slider,
                            _ => preview::CompareMode::SideBySide,
                        };
                    }
                    if left {
                        cmp.seek_rel(-5000);
                    }
                    if right {
                        cmp.seek_rel(5000);
                    }
                    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::K)) {
                        cmp.toggle_play();
                    }
                    return;
                }
                if tab {
                    cmp.mode = match cmp.mode {
                        preview::CompareMode::SideBySide => preview::CompareMode::Slider,
                        preview::CompareMode::Slider => preview::CompareMode::Difference,
                        preview::CompareMode::Difference => preview::CompareMode::SideBySide,
                    };
                }
                if left {
                    cmp.split = (cmp.split - 0.05).max(0.0);
                }
                if right {
                    cmp.split = (cmp.split + 0.05).min(1.0);
                }
                return;
            }
            if enter {
                let e = look.session.entry.clone();
                self.look = None;
                self.open_entries(&[e], false);
                return;
            }
            let k = preview::kind_of(&look.session.entry);
            if let Some(pl) = &look.session.player {
                if left {
                    pl.seek_rel(-5000);
                }
                if right {
                    pl.seek_rel(5000);
                }
                if ctx.input(|i| i.key_pressed(Key::K) || i.key_pressed(Key::P)) {
                    pl.toggle();
                }
                if ctx.input(|i| i.key_pressed(Key::M)) {
                    pl.toggle_mute();
                }
            }
            let lr_nav = !matches!(k, preview::Kind::Media | preview::Kind::Pdf);
            let grid = self.cfg.view_mode != ViewMode::Details;
            let cols = self.tabs[self.active].grid_cols.max(1) as isize;
            if up {
                self.move_focus(if grid { -cols } else { -1 }, false, false, None);
            } else if down {
                self.move_focus(if grid { cols } else { 1 }, false, false, None);
            } else if lr_nav && left {
                self.move_focus(-1, false, false, None);
            } else if lr_nav && right {
                self.move_focus(1, false, false, None);
            }
            return;
        }

        if self.ring.is_some() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.ring = None;
            }
            return;
        }

        // ---- Global shortcuts (work even while typing in the address/search box)
        let mut acts: Vec<Act> = Vec::new();
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::CTRL, Key::T) {
                acts.push(Act::NewTab);
            }
            if i.consume_key(Modifiers::CTRL, Key::W) {
                acts.push(Act::CloseTab(self.active));
            }
            if i.consume_key(Modifiers::CTRL, Key::N) {
                acts.push(Act::OpenNewWindow);
            }
            if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
            } else if i.consume_key(Modifiers::CTRL, Key::Tab) {
                self.active = (self.active + 1) % self.tabs.len();
            }
            if i.consume_key(Modifiers::CTRL, Key::Comma) {
                acts.push(Act::Options);
            }
            if i.consume_key(Modifiers::CTRL, Key::L) || i.consume_key(Modifiers::ALT, Key::D) || i.consume_key(Modifiers::NONE, Key::F4) {
                self.addr_edit = Some(String::new());
                self.addr_first = true;
            }
            if i.consume_key(Modifiers::CTRL, Key::F) || i.consume_key(Modifiers::CTRL, Key::E) || i.consume_key(Modifiers::NONE, Key::F3) {
                self.focus_search = true;
            }
            if i.consume_key(Modifiers::ALT, Key::P) {
                acts.push(Act::TogglePane);
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowLeft) {
                acts.push(Act::Back);
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowRight) {
                acts.push(Act::Forward);
            }
            if i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                acts.push(Act::Up);
            }
            if i.consume_key(Modifiers::NONE, Key::F5) || i.consume_key(Modifiers::CTRL, Key::R) {
                acts.push(Act::Refresh);
            }
            for (n, k) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5].iter().enumerate() {
                if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, *k) {
                    acts.push(Act::SetView(ViewMode::ALL[n]));
                }
            }
            if i.pointer.button_pressed(egui::PointerButton::Extra1) {
                acts.push(Act::Back);
            }
            if i.pointer.button_pressed(egui::PointerButton::Extra2) {
                acts.push(Act::Forward);
            }
        });
        for a in acts.drain(..) {
            self.act(a, ctx);
        }
        // A context/dropdown menu drawn last frame owns Esc/Enter/arrows (see view::esc_closes).
        let menu_open = ctx.data(|d| d.get_temp::<u64>(egui::Id::new("menu_open_pass"))).map(|p| p + 1 >= ctx.cumulative_pass_nr()).unwrap_or(false);
        if typing || self.rename.is_some() || menu_open {
            return;
        }

        // ---- File list keys
        if edge[0] {
            acts.push(if ctx.input(|i| i.modifiers.shift) { Act::CopyPath } else { Act::Copy });
        }
        if edge[1] {
            acts.push(Act::Cut);
        }
        if edge[2] {
            acts.push(Act::Paste);
        }
        let grid = self.cfg.view_mode != ViewMode::Details;
        let cols = self.tabs[self.active].grid_cols.max(1) as isize;
        let page = self.tabs[self.active].page_rows.max(1) as isize;
        let mut nav: Option<(isize, bool, bool, Option<usize>)> = None;
        let mut space_open = false;
        let mut chars = String::new();
        let look_enabled = self.cfg.look_enabled;
        let backspace_up = self.cfg.backspace_up;
        ctx.input_mut(|i| {
            let m = i.modifiers;
            let sh = m.shift;
            let ct = m.ctrl;
            for e in &i.events {
                if let egui::Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. } = e {
                    if !modifiers.ctrl && !modifiers.alt && look_enabled {
                        space_open = true;
                    }
                }
                if let egui::Event::Text(t) = e {
                    if !m.ctrl && !m.alt && t != " " {
                        chars.push_str(t);
                    }
                }
            }
            if i.key_pressed(Key::ArrowDown) {
                nav = Some((if grid { cols } else { 1 }, sh, ct, None));
            }
            if i.key_pressed(Key::ArrowUp) {
                nav = Some((if grid { -cols } else { -1 }, sh, ct, None));
            }
            if grid && i.key_pressed(Key::ArrowRight) {
                nav = Some((1, sh, ct, None));
            }
            if grid && i.key_pressed(Key::ArrowLeft) {
                nav = Some((-1, sh, ct, None));
            }
            if i.key_pressed(Key::PageDown) {
                nav = Some((page * if grid { cols } else { 1 }, sh, ct, None));
            }
            if i.key_pressed(Key::PageUp) {
                nav = Some((-page * if grid { cols } else { 1 }, sh, ct, None));
            }
            if i.key_pressed(Key::Home) {
                nav = Some((0, sh, ct, Some(0)));
            }
            if i.key_pressed(Key::End) {
                nav = Some((0, sh, ct, Some(usize::MAX / 2)));
            }
            if i.consume_key(Modifiers::CTRL, Key::A) {
                acts.push(Act::SelectAll);
            }
            if i.consume_key(Modifiers::CTRL, Key::Z) {
                acts.push(Act::Undo);
            }
            if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::N) {
                acts.push(Act::NewFolder);
            }
            if i.consume_key(Modifiers::NONE, Key::F2) {
                acts.push(Act::Rename);
            }
            if i.consume_key(Modifiers::SHIFT, Key::Delete) {
                acts.push(Act::Delete(true));
            } else if i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::CTRL, Key::D) {
                acts.push(Act::Delete(false));
            }
            if i.consume_key(Modifiers::ALT, Key::Enter) {
                acts.push(Act::Properties);
            } else if i.consume_key(Modifiers::CTRL, Key::Enter) {
                acts.push(Act::OpenNewTab);
            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                acts.push(Act::Open);
            }
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                acts.push(if backspace_up { Act::Up } else { Act::Back });
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                acts.push(Act::SelectNone);
            }
        });
        if let Some((d, sh, ct, abs)) = nav {
            let abs = abs.map(|a| a.min(self.tabs[self.active].view.len().saturating_sub(1)));
            self.move_focus(d, sh, ct, abs);
        }
        for a in acts {
            self.act(a, ctx);
        }
        if space_open && !self.tab().sel.is_empty() {
            self.open_look(false);
        }
        for c in chars.chars() {
            self.typeahead_char(c);
        }
    }
}

/// Generated names for the batch rename dialog (also used for its live preview).
pub fn batch_names(b: &BatchRename) -> Vec<String> {
    b.items
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let name = util::file_name(p);
            let is_dir = p.is_dir();
            let (stem, ext) = if is_dir {
                (name.clone(), String::new())
            } else {
                match name.rfind('.') {
                    Some(k) if k > 0 => (name[..k].to_string(), name[k..].to_string()),
                    _ => (name.clone(), String::new()),
                }
            };
            let mut s = if b.ext { name.clone() } else { stem };
            if !b.base.is_empty() {
                s = b.base.clone();
            }
            if !b.find.is_empty() {
                s = s.replace(&b.find, &b.replace);
            }
            s = match b.case {
                1 => s.to_lowercase(),
                2 => s.to_uppercase(),
                3 => {
                    let mut out = String::new();
                    let mut up = true;
                    for c in s.chars() {
                        if up {
                            out.extend(c.to_uppercase());
                        } else {
                            out.extend(c.to_lowercase());
                        }
                        up = c == ' ' || c == '_' || c == '-';
                    }
                    out
                }
                _ => s,
            };
            s = format!("{}{}{}", b.prefix, s, b.suffix);
            if b.numbering || !b.base.is_empty() {
                let n = b.start as usize + i;
                s = format!("{} {:0width$}", s.trim_end(), n, width = b.digits);
            }
            if b.ext {
                s
            } else {
                format!("{}{}", s, ext)
            }
        })
        .collect()
}

fn convert_new_docx(p: &Path) -> Result<(), String> {
    // An empty, valid Word document.
    let f = std::fs::File::create(p).map_err(|e| e.to_string())?;
    let mut z = zip::ZipWriter::new(f);
    let o = zip::write::SimpleFileOptions::default();
    use std::io::Write;
    let files = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#),
        ("word/document.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/></w:body></w:document>"#),
    ];
    for (n, d) in files {
        z.start_file(n, o).map_err(|e| e.to_string())?;
        z.write_all(d.as_bytes()).map_err(|e| e.to_string())?;
    }
    z.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// If a .lnk points at a folder, return it (cheap parse of the shell link's local path).
fn resolve_folder_shortcut(p: &Path) -> Option<PathBuf> {
    resolve_shortcut(p).filter(|t| t.is_dir())
}

/// Recently used files and folders, newest first, resolved from Windows' Recent shortcuts.
fn recent_targets() -> Vec<PathBuf> {
    let Some(dir) = shell::recent_folder() else { return Vec::new() };
    let mut v: Vec<(PathBuf, Option<SystemTime>)> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|de| util::ext_lower(&util::file_name(&de.path())) == "lnk")
                .map(|de| (de.path(), de.metadata().ok().and_then(|m| m.modified().ok())))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    let mut out: Vec<PathBuf> = Vec::new();
    for (lnk, _) in v {
        if let Some(t) = resolve_shortcut(&lnk) {
            if !out.contains(&t) && t.exists() {
                out.push(t);
            }
        }
        if out.len() >= 80 {
            break;
        }
    }
    out
}

/// Builds list entries for arbitrary paths (projects, Recent). Missing paths are skipped.
fn entries_for(paths: Vec<PathBuf>) -> Vec<fsmodel::Entry> {
    paths
        .into_iter()
        .filter_map(|p| {
            let md = std::fs::metadata(&p).ok()?;
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder_title(&p));
            Some(fsmodel::Entry::build(name, p, &md))
        })
        .collect()
}

/// Target of a .lnk shortcut (local paths only; enough for Recent and folder shortcuts).
fn resolve_shortcut(p: &Path) -> Option<PathBuf> {
    let data = std::fs::read(p).ok()?;
    if data.len() < 0x4C || data[0] != 0x4C {
        return None;
    }
    let flags = u32::from_le_bytes(data[0x14..0x18].try_into().ok()?);
    let mut off = 0x4Cusize;
    if flags & 0x1 != 0 {
        let n = u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?) as usize;
        off += 2 + n;
    }
    if flags & 0x2 == 0 {
        return None;
    }
    let li = off;
    let li_size = u32::from_le_bytes(data.get(li..li + 4)?.try_into().ok()?) as usize;
    let base_off = u32::from_le_bytes(data.get(li + 16..li + 20)?.try_into().ok()?) as usize;
    if base_off == 0 || li + base_off >= li + li_size {
        return None;
    }
    let s = &data[li + base_off..li + li_size];
    let end = s.iter().position(|&c| c == 0)?;
    // Latin-1/ANSI base path; good enough for most local paths.
    let path: String = s[..end].iter().map(|&c| c as char).collect();
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

fn egui_extras_install(_ctx: &Context) {}

impl eframe::App for BlinkApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for t in &self.tabs {
            if let Some(c) = &t.search_cancel {
                c.store(true, Ordering::Relaxed);
            }
        }
        self.cfg.save();
    }
}
