//! Persistent settings (%APPDATA%\Blink\settings.json).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum ViewMode {
    Details,
    List,
    MediumIcons,
    LargeIcons,
    ExtraLargeIcons,
}

impl ViewMode {
    pub fn icon_px(self) -> f32 {
        match self {
            ViewMode::Details | ViewMode::List => 16.0,
            ViewMode::MediumIcons => 48.0,
            ViewMode::LargeIcons => 96.0,
            ViewMode::ExtraLargeIcons => 192.0,
        }
    }
    pub fn is_grid(self) -> bool {
        matches!(self, ViewMode::MediumIcons | ViewMode::LargeIcons | ViewMode::ExtraLargeIcons)
    }
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Details => "Details",
            ViewMode::List => "List",
            ViewMode::MediumIcons => "Medium icons",
            ViewMode::LargeIcons => "Large icons",
            ViewMode::ExtraLargeIcons => "Extra large icons",
        }
    }
    pub const ALL: [ViewMode; 5] =
        [ViewMode::ExtraLargeIcons, ViewMode::LargeIcons, ViewMode::MediumIcons, ViewMode::List, ViewMode::Details];
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum SortCol {
    Name,
    Modified,
    Type,
    Size,
    Folder,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum ThemePref {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum StartPage {
    Home,
    LastFolder,
    RestoreTabs,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum NewTabPage {
    Home,
    SameFolder,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum MenuStyle {
    /// Blink's Windows 11 style menu (customisable).
    Modern,
    /// Straight to the classic Windows menu with every shell extension.
    Classic,
}

/// One entry of the item context menu. Stored by key so that adding items in a later
/// version never invalidates a saved layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuId {
    Open,
    OpenNewTab,
    OpenNewWindow,
    OpenWith,
    RunAsAdmin,
    Preview,
    ConvertTo,
    SetWallpaper,
    Compress,
    Extract,
    Pin,
    CopyPath,
    Terminal,
    Properties,
    ShowMore,
}

impl MenuId {
    pub const ALL: [MenuId; 15] = [
        MenuId::Open,
        MenuId::OpenNewTab,
        MenuId::OpenNewWindow,
        MenuId::OpenWith,
        MenuId::RunAsAdmin,
        MenuId::Preview,
        MenuId::ConvertTo,
        MenuId::SetWallpaper,
        MenuId::Compress,
        MenuId::Extract,
        MenuId::Pin,
        MenuId::CopyPath,
        MenuId::Terminal,
        MenuId::Properties,
        MenuId::ShowMore,
    ];
    pub fn key(self) -> &'static str {
        match self {
            MenuId::Open => "open",
            MenuId::OpenNewTab => "open_new_tab",
            MenuId::OpenNewWindow => "open_new_window",
            MenuId::OpenWith => "open_with",
            MenuId::RunAsAdmin => "run_as_admin",
            MenuId::Preview => "preview",
            MenuId::ConvertTo => "convert_to",
            MenuId::SetWallpaper => "set_wallpaper",
            MenuId::Compress => "compress",
            MenuId::Extract => "extract",
            MenuId::Pin => "pin",
            MenuId::CopyPath => "copy_path",
            MenuId::Terminal => "terminal",
            MenuId::Properties => "properties",
            MenuId::ShowMore => "show_more",
        }
    }
    pub fn from_key(k: &str) -> Option<MenuId> {
        MenuId::ALL.iter().copied().find(|m| m.key() == k)
    }
    pub fn label(self) -> &'static str {
        match self {
            MenuId::Open => "Open",
            MenuId::OpenNewTab => "Open in new tab",
            MenuId::OpenNewWindow => "Open in new window",
            MenuId::OpenWith => "Open with",
            MenuId::RunAsAdmin => "Run as administrator",
            MenuId::Preview => "Preview (DirectLook)",
            MenuId::ConvertTo => "Convert to",
            MenuId::SetWallpaper => "Set as desktop background",
            MenuId::Compress => "Compress to ZIP file",
            MenuId::Extract => "Extract all",
            MenuId::Pin => "Pin to Quick access",
            MenuId::CopyPath => "Copy as path",
            MenuId::Terminal => "Open in Terminal",
            MenuId::Properties => "Properties",
            MenuId::ShowMore => "Show more options",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            MenuId::OpenNewTab | MenuId::OpenNewWindow | MenuId::Terminal => "Folders",
            MenuId::OpenWith => "Files",
            MenuId::RunAsAdmin => "Programs and scripts",
            MenuId::SetWallpaper => "Pictures",
            MenuId::Extract => "ZIP and TAR archives",
            MenuId::Pin => "Folders",
            MenuId::ConvertTo => "Files with a conversion",
            _ => "Everything",
        }
    }
    /// Separator groups: a line is drawn where the group changes.
    pub fn group(self) -> u8 {
        match self {
            MenuId::Open | MenuId::OpenNewTab | MenuId::OpenNewWindow | MenuId::OpenWith | MenuId::RunAsAdmin => 0,
            MenuId::Preview | MenuId::ConvertTo | MenuId::SetWallpaper => 1,
            MenuId::Compress | MenuId::Extract | MenuId::Pin | MenuId::CopyPath | MenuId::Terminal => 2,
            MenuId::Properties => 3,
            MenuId::ShowMore => 4,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct MenuEntry {
    pub id: String,
    pub show: bool,
}

pub fn default_menu() -> Vec<MenuEntry> {
    MenuId::ALL.iter().map(|m| MenuEntry { id: m.key().into(), show: true }).collect()
}

/// Built-in layouts offered in Settings > Context menu.
pub fn preset_menu(name: &str) -> Vec<MenuEntry> {
    let only = |keep: &[MenuId]| -> Vec<MenuEntry> {
        MenuId::ALL.iter().map(|m| MenuEntry { id: m.key().into(), show: keep.contains(m) }).collect()
    };
    match name {
        "minimal" => only(&[MenuId::Open, MenuId::OpenWith, MenuId::OpenNewTab, MenuId::Properties, MenuId::ShowMore]),
        "windows" => only(&[
            MenuId::Open,
            MenuId::OpenNewTab,
            MenuId::OpenNewWindow,
            MenuId::OpenWith,
            MenuId::RunAsAdmin,
            MenuId::SetWallpaper,
            MenuId::Compress,
            MenuId::Extract,
            MenuId::Pin,
            MenuId::CopyPath,
            MenuId::Terminal,
            MenuId::Properties,
            MenuId::ShowMore,
        ]),
        _ => default_menu(),
    }
}

/// A named group of folders and files from anywhere, shown in the sidebar and opened as a tab.
#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Project {
    pub id: u64,
    pub name: String,
    pub items: Vec<PathBuf>,
}

/// Which built-in entries the sidebar shows.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct NavShow {
    pub quick: bool,
    pub recent: bool,
    pub projects: bool,
    pub this_pc: bool,
    pub recycle: bool,
}

impl Default for NavShow {
    fn default() -> Self {
        NavShow { quick: true, recent: true, projects: true, this_pc: true, recycle: true }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub theme: ThemePref,
    pub show_hidden: bool,
    pub show_ext: bool,
    pub compact: bool,
    pub view_mode: ViewMode,
    pub sort_col: SortCol,
    pub sort_asc: bool,
    /// Name, Date modified, Type, Size, Folder
    pub col_widths: [f32; 5],
    pub nav_width: f32,
    pub preview_pane: bool,
    pub preview_width: f32,
    pub pins: Vec<PathBuf>,
    pub projects: Vec<Project>,
    pub nav: NavShow,
    /// Sidebar sections the user collapsed ("pinned", "projects", "pc", "project:<id>" is expanded instead).
    pub nav_collapsed: Vec<String>,
    /// Look for a newer Blink on GitHub at startup.
    pub auto_update: bool,
    pub window_size: [f32; 2],
    pub maximized: bool,
    pub default_explorer: bool,
    pub hold_space_ms: u64,
    pub checkboxes: bool,
    // General
    pub start_page: StartPage,
    pub last_tabs: Vec<PathBuf>,
    pub last_active: usize,
    pub new_tab: NewTabPage,
    pub single_click: bool,
    pub backspace_up: bool,
    // Appearance
    pub accent: Option<[u8; 3]>,
    pub show_thumbnails: bool,
    pub show_status_bar: bool,
    // Files
    pub confirm_delete: bool,
    pub use_recycle_bin: bool,
    // DirectLook
    pub look_enabled: bool,
    pub look_autoplay: bool,
    pub look_click_closes: bool,
    // Convert
    pub jpeg_quality: u8,
    // Context menu
    pub menu_style: MenuStyle,
    pub menu_icon_row: bool,
    pub menu_items: Vec<MenuEntry>,
}

impl Default for Config {
    fn default() -> Self {
        let (hidden, ext) = crate::shell::explorer_view_defaults();
        Config {
            theme: ThemePref::System,
            show_hidden: hidden,
            show_ext: ext,
            compact: false,
            view_mode: ViewMode::Details,
            sort_col: SortCol::Name,
            sort_asc: true,
            col_widths: [320.0, 170.0, 150.0, 100.0, 260.0],
            nav_width: 220.0,
            preview_pane: false,
            preview_width: 340.0,
            pins: Vec::new(),
            projects: Vec::new(),
            nav: NavShow::default(),
            nav_collapsed: Vec::new(),
            auto_update: true,
            window_size: [1180.0, 720.0],
            maximized: false,
            default_explorer: false,
            hold_space_ms: 280,
            checkboxes: false,
            start_page: StartPage::Home,
            last_tabs: Vec::new(),
            last_active: 0,
            new_tab: NewTabPage::Home,
            single_click: false,
            backspace_up: false,
            accent: None,
            show_thumbnails: true,
            show_status_bar: true,
            confirm_delete: false,
            use_recycle_bin: true,
            look_enabled: true,
            look_autoplay: true,
            look_click_closes: true,
            jpeg_quality: 92,
            menu_style: MenuStyle::Modern,
            menu_icon_row: true,
            menu_items: default_menu(),
        }
    }
}

impl Config {
    pub fn dir() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("Blink")
    }
    pub fn path() -> PathBuf {
        let dir = Self::dir();
        // The app used to be called Flint: carry its settings over once.
        if !dir.exists() {
            let old = dir.with_file_name("Flint");
            if old.join("settings.json").exists() {
                let _ = std::fs::create_dir_all(&dir);
                if let Ok(rd) = std::fs::read_dir(&old) {
                    for e in rd.flatten() {
                        if e.path().is_file() {
                            let _ = std::fs::copy(e.path(), dir.join(e.file_name()));
                        }
                    }
                }
            }
        }
        dir.join("settings.json")
    }
    pub fn load() -> Config {
        let mut c: Config = match std::fs::read(Self::path()) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
            Err(_) => Config::default(),
        };
        c.normalize_menu();
        c
    }

    /// Drops unknown menu keys and appends items added since the layout was saved.
    pub fn normalize_menu(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.menu_items.retain(|e| MenuId::from_key(&e.id).is_some() && seen.insert(e.id.clone()));
        for m in MenuId::ALL {
            if !self.menu_items.iter().any(|e| e.id == m.key()) {
                self.menu_items.push(MenuEntry { id: m.key().into(), show: true });
            }
        }
    }

    pub fn menu_order(&self) -> Vec<MenuId> {
        self.menu_items.iter().filter(|e| e.show).filter_map(|e| MenuId::from_key(&e.id)).collect()
    }

    /// Push settings that live outside the config into the modules that use them.
    pub fn apply_globals(&self) {
        use std::sync::atomic::Ordering;
        *crate::theme::ACCENT_OVERRIDE.lock().unwrap() = self.accent;
        crate::shell::CONFIRM_RECYCLE.store(self.confirm_delete, Ordering::Relaxed);
        crate::convert::JPEG_QUALITY.store(self.jpeg_quality.clamp(40, 100), Ordering::Relaxed);
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(Self::dir());
        if let Ok(s) = serde_json::to_vec_pretty(self) {
            let tmp = Self::dir().join("settings.json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, Self::path());
            }
        }
    }
}
