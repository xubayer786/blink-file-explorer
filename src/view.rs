//! All drawing: Windows 11 Explorer chrome, file views, menus, DirectLook, the format ring,
//! dialogs and toasts.

use crate::app::*;
use crate::config::{Config, MenuId, MenuStyle, SortCol, ThemePref, ViewMode};
use crate::convert::{self, Target};
use crate::fsmodel::Entry;
use crate::icons::{IconCache, IconKey, SZ_JUMBO, SZ_SMALL, SZ_XL};
use crate::preview::{self, CompareMode, Session};
use crate::shell;
use crate::theme::{g, icon_id, Palette};
use crate::util::{self, fmt_size, fmt_size_kb, fmt_time};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    pos2, vec2, Align, Align2, Color32, Context, CursorIcon, FontId, Id, Layout, Order, Pos2, Rect, Response, Sense, Stroke,
    Ui, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const UV: Rect = Rect { min: Pos2 { x: 0.0, y: 0.0 }, max: Pos2 { x: 1.0, y: 1.0 } };
const TITLE_H: f32 = 40.0;
const NAV_H: f32 = 48.0;
const CMD_H: f32 = 46.0;
const STATUS_H: f32 = 26.0;

// ------------------------------------------------------------------ small widgets

fn elide(p: &egui::Painter, text: &str, font: FontId, color: Color32, max_w: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping { max_width: max_w.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

pub fn text_at(p: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32, max_w: f32) -> Rect {
    let galley = elide(p, text, font, color, max_w);
    let r = anchor.anchor_size(pos, galley.size());
    p.galley(r.min, galley, color);
    r
}

fn glyph_btn(ui: &mut Ui, glyph: &str, size: Vec2, enabled: bool, pal: &Palette, tip: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        let c = if resp.is_pointer_button_down_on() { pal.selected } else { hover_fill(pal) };
        ui.painter().rect_filled(r.shrink(2.0), 4.0, c);
    }
    let col = if enabled { pal.text } else { pal.text_dim.gamma_multiply(0.45) };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_id(15.0), col);
    if !tip.is_empty() {
        resp.on_hover_text(tip)
    } else {
        resp
    }
}

fn hover_fill(pal: &Palette) -> Color32 {
    if pal.dark {
        Color32::from_white_alpha(16)
    } else {
        Color32::from_black_alpha(12)
    }
}

/// Text with a leading Segoe Fluent glyph, for buttons and menu items.
fn gl(glyph: &str, label: &str, pal: &Palette) -> LayoutJob {
    let mut job = LayoutJob::default();
    if !glyph.is_empty() {
        job.append(glyph, 0.0, TextFormat { font_id: icon_id(14.0), color: pal.text, valign: Align::Center, ..Default::default() });
        job.append("  ", 0.0, TextFormat { font_id: FontId::proportional(12.5), color: pal.text, valign: Align::Center, ..Default::default() });
    } else {
        job.append("        ", 0.0, TextFormat { font_id: FontId::proportional(12.5), color: pal.text, ..Default::default() });
    }
    job.append(label, 0.0, TextFormat { font_id: FontId::proportional(12.5), color: pal.text, valign: Align::Center, ..Default::default() });
    job
}

fn mi(ui: &mut Ui, glyph: &str, label: &str, shortcut: &str, pal: &Palette) -> Response {
    ui.add(egui::Button::new(gl(glyph, label, pal)).shortcut_text(shortcut).min_size(vec2(250.0, 30.0)))
}

fn mi_enabled(ui: &mut Ui, enabled: bool, glyph: &str, label: &str, shortcut: &str, pal: &Palette) -> Response {
    ui.add_enabled(enabled, egui::Button::new(gl(glyph, label, pal)).shortcut_text(shortcut).min_size(vec2(250.0, 30.0)))
}

/// egui menus don't close on Escape by themselves; Explorer's do.
fn esc_closes(ui: &mut Ui) {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.ctx().data_mut(|d| d.insert_temp(Id::new("menu_open_pass"), pass));
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        ui.close_menu();
    }
}

fn check_item(ui: &mut Ui, on: bool, label: &str, pal: &Palette) -> Response {
    mi(ui, if on { g::CHECK } else { "" }, label, "", pal)
}

fn menu_sep(ui: &mut Ui, pal: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
    ui.painter().hline(r.x_range().shrink(4.0), r.center().y, Stroke::new(1.0, pal.separator));
}

fn paint_icon(p: &egui::Painter, tex: &egui::TextureHandle, r: Rect, alpha: f32) {
    let sz = tex.size_vec2();
    let s = (r.width() / sz.x).min(r.height() / sz.y);
    let rr = Rect::from_center_size(r.center(), sz * s);
    p.image(tex.id(), rr, UV, Color32::WHITE.gamma_multiply(alpha));
}

// ------------------------------------------------------------------ context menus

pub fn menu_glyph(id: MenuId) -> &'static str {
    match id {
        MenuId::Open => g::OPEN,
        MenuId::OpenNewTab => g::NEW_TAB,
        MenuId::OpenNewWindow => g::NEW_WINDOW,
        MenuId::OpenWith => g::OPEN_WITH,
        MenuId::RunAsAdmin => g::SHIELD,
        MenuId::Preview => g::PREVIEW_PANE,
        MenuId::ConvertTo => g::CONVERT,
        MenuId::SetWallpaper => g::IMAGE,
        MenuId::Compress => g::ZIP,
        MenuId::Extract => g::EXTRACT,
        MenuId::Pin => g::PIN,
        MenuId::CopyPath => g::COPY_PATH,
        MenuId::Terminal => g::TERMINAL,
        MenuId::Properties => g::PROPERTIES,
        MenuId::ShowMore => g::MORE_OPTIONS,
    }
}

const WALLPAPER_EXT: [&str; 8] = ["jpg", "jpeg", "jfif", "png", "bmp", "gif", "tif", "tiff"];

/// The file/folder context menu, laid out like Windows 11 and following the layout
/// chosen in Settings > Context menu.
fn item_menu(ui: &mut Ui, sel: &[Entry], pal: &Palette, cfg: &Config, icons: &mut IconCache, acts: &mut Vec<Act>) {
    esc_closes(ui);
    ui.set_min_width(270.0);
    let one = sel.len() == 1;
    let any_dir = sel.iter().any(|e| e.is_dir);
    let all_files = !sel.is_empty() && sel.iter().all(|e| !e.is_dir);
    let same_ext = all_files && sel.iter().all(|e| e.ext == sel[0].ext);
    let targets = convert::targets(sel);
    let formats: Vec<&Target> = targets.iter().filter(|t| t.is_format()).collect();
    let mut push = |ui: &mut Ui, a: Act| {
        acts.push(a);
        ui.close_menu();
    };
    if cfg.menu_icon_row {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (gph, tip, a) in [(g::CUT, "Cut (Ctrl+X)", Act::Cut), (g::COPY, "Copy (Ctrl+C)", Act::Copy), (g::RENAME, "Rename (F2)", Act::Rename), (g::DELETE, "Delete (Del)", Act::Delete(false))] {
                if glyph_btn(ui, gph, vec2(42.0, 36.0), true, pal, tip).clicked() {
                    push(ui, a);
                }
            }
        });
    } else {
        for (gph, l, k, a) in [(g::CUT, "Cut", "Ctrl+X", Act::Cut), (g::COPY, "Copy", "Ctrl+C", Act::Copy), (g::RENAME, "Rename", "F2", Act::Rename), (g::DELETE, "Delete", "Del", Act::Delete(false))] {
            if mi(ui, gph, l, k, pal).clicked() {
                push(ui, a);
            }
        }
    }
    menu_sep(ui, pal);
    let mut last_group: Option<u8> = None;
    for id in cfg.menu_order() {
        let applies = match id {
            MenuId::Open | MenuId::CopyPath | MenuId::Properties | MenuId::ShowMore => true,
            MenuId::OpenNewTab | MenuId::OpenNewWindow => any_dir,
            MenuId::OpenWith => same_ext && !matches!(sel[0].ext.as_str(), "exe" | "lnk"),
            MenuId::RunAsAdmin => one && matches!(sel[0].ext.as_str(), "exe" | "msi" | "bat" | "cmd" | "ps1"),
            MenuId::Preview => !sel.is_empty(),
            MenuId::ConvertTo => !formats.is_empty(),
            MenuId::SetWallpaper => one && WALLPAPER_EXT.contains(&sel[0].ext.as_str()),
            MenuId::Compress => targets.iter().any(|t| t.label.starts_with("Compress")),
            MenuId::Extract => targets.iter().any(|t| t.label.starts_with("Extract")),
            MenuId::Pin => !sel.is_empty(),
            MenuId::Terminal => one && any_dir,
        };
        if !applies {
            continue;
        }
        if last_group.is_some() && last_group != Some(id.group()) {
            menu_sep(ui, pal);
        }
        last_group = Some(id.group());
        match id {
            MenuId::Open => {
                if mi(ui, g::OPEN, "Open", "Enter", pal).clicked() {
                    push(ui, Act::Open);
                }
            }
            MenuId::OpenNewTab => {
                if mi(ui, g::NEW_TAB, "Open in new tab", "Ctrl+Enter", pal).clicked() {
                    push(ui, Act::OpenNewTab);
                }
            }
            MenuId::OpenNewWindow => {
                if mi(ui, g::NEW_WINDOW, "Open in new window", "", pal).clicked() {
                    push(ui, Act::OpenNewWindow);
                }
            }
            MenuId::OpenWith => {
                let ext = sel[0].ext.clone();
                ui.menu_button(gl(g::OPEN_WITH, "Open with", pal), |ui| {
                    esc_closes(ui);
                    ui.set_min_width(240.0);
                    for (name, icon) in shell::open_with_apps(&ext) {
                        let tex = icon.and_then(|p| icons.get(&IconKey::Path(p, SZ_SMALL)));
                        // Same padding as glyph rows; the app's icon is painted in the glyph spot.
                        let b = mi(ui, "", &name, "", pal);
                        if let Some(t) = tex {
                            paint_icon(ui.painter(), &t, Rect::from_center_size(pos2(b.rect.min.x + 14.0, b.rect.center().y), vec2(16.0, 16.0)), 1.0);
                        }
                        if b.clicked() {
                            push(ui, Act::OpenWithApp(name));
                        }
                    }
                    menu_sep(ui, pal);
                    if mi(ui, "", "Choose another app", "", pal).clicked() {
                        push(ui, Act::OpenWith);
                    }
                });
            }
            MenuId::RunAsAdmin => {
                if mi(ui, g::SHIELD, "Run as administrator", "", pal).clicked() {
                    push(ui, Act::RunAsAdmin);
                }
            }
            MenuId::Preview => {
                let cmp = sel.len() == 2 && (sel.iter().all(preview::is_image) || sel.iter().all(preview::is_video));
                if mi(ui, if cmp { g::COMPARE } else { g::PREVIEW_PANE }, if cmp { "Compare (DirectLook)" } else { "Preview (DirectLook)" }, "Space", pal).clicked() {
                    push(ui, Act::Preview);
                }
            }
            MenuId::ConvertTo => {
                ui.menu_button(gl(g::CONVERT, "Convert to", pal), |ui| {
                    esc_closes(ui);
                    ui.set_min_width(200.0);
                    for t in &formats {
                        let r = ui.add_enabled(t.missing.is_none(), egui::Button::new(t.label).min_size(vec2(190.0, 28.0)));
                        let r = if let Some(m) = t.missing { r.on_disabled_hover_text(m) } else { r };
                        if r.clicked() {
                            push(ui, Act::Convert((*t).clone()));
                        }
                    }
                });
            }
            MenuId::SetWallpaper => {
                if mi(ui, g::IMAGE, "Set as desktop background", "", pal).clicked() {
                    push(ui, Act::SetWallpaper);
                }
            }
            MenuId::Compress | MenuId::Extract => {
                let want = if id == MenuId::Compress { "Compress" } else { "Extract" };
                if let Some(t) = targets.iter().find(|t| t.label.starts_with(want)) {
                    let label = if id == MenuId::Compress { "Compress to ZIP file" } else { "Extract all" };
                    if mi(ui, menu_glyph(id), label, "", pal).clicked() {
                        push(ui, Act::Convert(t.clone()));
                    }
                }
            }
            MenuId::Pin => {
                if one {
                    let p = sel[0].path.clone();
                    if cfg.pins.contains(&p) {
                        if mi(ui, g::UNPIN, "Unpin from sidebar", "", pal).clicked() {
                            push(ui, Act::Unpin(p));
                        }
                    } else if mi(ui, g::PIN, "Pin to sidebar", "", pal).clicked() {
                        push(ui, Act::Pin(p));
                    }
                }
                let paths: Vec<PathBuf> = sel.iter().map(|e| e.path.clone()).collect();
                let mut more = Vec::new();
                add_to_project_menu(ui, &paths, &cfg.projects, pal, &mut more);
                for a in more {
                    push(ui, a);
                }
                // Inside a project view, offer to take items out of it (files stay where they are).
                if let Some(pid) = ui.ctx().data(|d| d.get_temp::<u64>(Id::new("in_project"))) {
                    if mi(ui, g::UNPIN, "Remove from project", "Del", pal).clicked() {
                        push(ui, Act::ProjectRemove(pid, paths.clone()));
                    }
                }
            }
            MenuId::CopyPath => {
                if mi(ui, g::COPY_PATH, "Copy as path", "Ctrl+Shift+C", pal).clicked() {
                    push(ui, Act::CopyPath);
                }
            }
            MenuId::Terminal => {
                if mi(ui, g::TERMINAL, "Open in Terminal", "", pal).clicked() {
                    push(ui, Act::Terminal);
                }
            }
            MenuId::Properties => {
                if mi(ui, g::PROPERTIES, "Properties", "Alt+Enter", pal).clicked() {
                    push(ui, Act::Properties);
                }
            }
            MenuId::ShowMore => {
                if mi(ui, g::MORE_OPTIONS, "Show more options", "Shift+F10", pal).clicked() {
                    push(ui, Act::NativeMenu);
                }
            }
        }
    }
    menu_sep(ui, pal);
    if mi(ui, g::SETTINGS, "Edit this menu\u{2026}", "", pal).clicked() {
        push(ui, Act::MenuSettings);
    }
}

fn view_menu_items(ui: &mut Ui, cur: ViewMode, cfg: &crate::config::Config, pal: &Palette, acts: &mut Vec<Act>) {
    esc_closes(ui);
    for (k, v) in ViewMode::ALL.iter().enumerate() {
        if mi(ui, if *v == cur { g::CHECK } else { "" }, v.label(), &format!("Ctrl+Shift+{}", k + 1), pal).clicked() {
            acts.push(Act::SetView(*v));
            ui.close_menu();
        }
    }
    menu_sep(ui, pal);
    if check_item(ui, cfg.compact, "Compact view", pal).clicked() {
        acts.push(Act::ToggleCompact);
        ui.close_menu();
    }
    if mi(ui, if cfg.preview_pane { g::CHECK } else { "" }, "Preview pane", "Alt+P", pal).clicked() {
        acts.push(Act::TogglePane);
        ui.close_menu();
    }
    if check_item(ui, cfg.show_ext, "File name extensions", pal).clicked() {
        acts.push(Act::ToggleExt);
        ui.close_menu();
    }
    if check_item(ui, cfg.show_hidden, "Hidden items", pal).clicked() {
        acts.push(Act::ToggleHidden);
        ui.close_menu();
    }
}

fn sort_menu_items(ui: &mut Ui, cfg: &crate::config::Config, search: bool, pal: &Palette, acts: &mut Vec<Act>) {
    esc_closes(ui);
    let mut cols = vec![(SortCol::Name, "Name"), (SortCol::Modified, "Date modified"), (SortCol::Type, "Type"), (SortCol::Size, "Size")];
    if search {
        cols.push((SortCol::Folder, "Folder"));
    }
    for (c, l) in cols {
        if check_item(ui, cfg.sort_col == c, l, pal).clicked() {
            if cfg.sort_col != c {
                acts.push(Act::SetSort(c));
            }
            ui.close_menu();
        }
    }
    menu_sep(ui, pal);
    if check_item(ui, cfg.sort_asc, "Ascending", pal).clicked() {
        acts.push(Act::SortDir(true));
        ui.close_menu();
    }
    if check_item(ui, !cfg.sort_asc, "Descending", pal).clicked() {
        acts.push(Act::SortDir(false));
        ui.close_menu();
    }
}

fn new_menu_items(ui: &mut Ui, pal: &Palette, acts: &mut Vec<Act>) {
    esc_closes(ui);
    if mi(ui, g::FOLDER, "Folder", "Ctrl+Shift+N", pal).clicked() {
        acts.push(Act::NewFolder);
        ui.close_menu();
    }
    menu_sep(ui, pal);
    for (l, base, ext) in [
        ("Text Document", "New Text Document", "txt"),
        ("Microsoft Word Document", "New Microsoft Word Document", "docx"),
        ("Microsoft Excel Worksheet", "New Microsoft Excel Worksheet", "xlsx"),
        ("Markdown File", "New Markdown File", "md"),
    ] {
        if mi(ui, g::DOC, l, "", pal).clicked() {
            acts.push(Act::NewFile(base, ext));
            ui.close_menu();
        }
    }
}

fn bg_menu(ui: &mut Ui, cfg: &crate::config::Config, search: bool, can_write: bool, pal: &Palette, acts: &mut Vec<Act>) {
    esc_closes(ui);
    ui.set_min_width(260.0);
    let vm = cfg.view_mode;
    ui.menu_button(gl(g::VIEW, "View", pal), |ui| view_menu_items(ui, vm, cfg, pal, acts));
    ui.menu_button(gl(g::SORT, "Sort by", pal), |ui| sort_menu_items(ui, cfg, search, pal, acts));
    if mi(ui, g::REFRESH, "Refresh", "F5", pal).clicked() {
        acts.push(Act::Refresh);
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if mi_enabled(ui, can_write && shell::clipboard_has_files(), g::PASTE, "Paste", "Ctrl+V", pal).clicked() {
        acts.push(Act::Paste);
        ui.close_menu();
    }
    if mi(ui, g::UNDO, "Undo", "Ctrl+Z", pal).clicked() {
        acts.push(Act::Undo);
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if can_write {
        ui.menu_button(gl(g::ADD, "New", pal), |ui| new_menu_items(ui, pal, acts));
        menu_sep(ui, pal);
    }
    if mi(ui, g::SELECT_ALL, "Select all", "Ctrl+A", pal).clicked() {
        acts.push(Act::SelectAll);
        ui.close_menu();
    }
    if mi(ui, g::TERMINAL, "Open in Terminal", "", pal).clicked() {
        acts.push(Act::Terminal);
        ui.close_menu();
    }
    if mi(ui, g::COPY_PATH, "Copy path", "", pal).clicked() {
        acts.push(Act::CopyPath);
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if mi(ui, g::PROPERTIES, "Properties", "", pal).clicked() {
        acts.push(Act::FolderProperties);
        ui.close_menu();
    }
    if mi(ui, g::MORE_OPTIONS, "Show more options", "", pal).clicked() {
        acts.push(Act::NativeMenu);
        ui.close_menu();
    }
}

// ------------------------------------------------------------------ frame

impl BlinkApp {
    pub fn frame(&mut self, ctx: &Context) {
        self.pump(ctx);
        // An address being typed belongs to the tab it was started in.
        let tab_id = self.tabs[self.active].id;
        let key = Id::new("addr_tab");
        if ctx.data(|d| d.get_temp::<u64>(key)) != Some(tab_id as u64) {
            ctx.data_mut(|d| d.insert_temp(key, tab_id as u64));
            self.addr_edit = None;
        }
        if self.cfg.theme == ThemePref::System && self.frame_no % 240 == 0 {
            let d = shell::system_uses_dark();
            if d != self.dark {
                self.set_dark(d);
            }
        }
        // Track window geometry for next launch.
        let (maximized, inner) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().inner_rect));
        if self.cfg.maximized != maximized {
            self.cfg.maximized = maximized;
            self.mark_cfg();
        }
        if let (false, Some(r)) = (maximized, inner) {
            let s = [r.width(), r.height()];
            if (s[0] - self.cfg.window_size[0]).abs() > 1.0 || (s[1] - self.cfg.window_size[1]).abs() > 1.0 {
                self.cfg.window_size = s;
                self.mark_cfg();
            }
        }
        // Slow-click rename.
        if let Some((p, t)) = &self.pending_rename {
            if t.elapsed().as_millis() > 520 {
                let p = p.clone();
                self.pending_rename = None;
                let tab = &self.tabs[self.active];
                if tab.sel.len() == 1 && tab.sel.contains(&p) && self.look.is_none() {
                    if let Some(&i) = tab.index.get(&p) {
                        let e = tab.entries[i].clone();
                        self.rename = Some(self.make_rename(&e));
                    }
                }
            }
        }
        self.drop_target = None;
        self.drop_project = None;
        let in_project = if let Location::Project(id) = self.tabs[self.active].loc { Some(id) } else { None };
        ctx.data_mut(|d| match in_project {
            Some(id) => d.insert_temp(Id::new("in_project"), id),
            None => d.remove::<u64>(Id::new("in_project")),
        });
        record_press_mods(ctx);
        self.handle_keys(ctx);
        self.resize_borders(ctx, maximized);

        self.title_bar(ctx, maximized);
        self.nav_bar(ctx);
        self.command_bar(ctx);
        if self.cfg.show_status_bar && self.tabs[self.active].loc != Location::Settings {
            self.status_bar(ctx);
        }
        self.nav_pane(ctx);
        if self.cfg.preview_pane && self.tabs[self.active].loc != Location::Settings {
            self.preview_pane(ctx);
        }
        self.central(ctx);

        self.handle_drag(ctx);
        self.handle_external_drop(ctx);
        self.draw_ring(ctx);
        self.draw_look(ctx);
        self.draw_dialogs(ctx);
        self.draw_toasts(ctx);
        if !maximized {
            let p = ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::new("border")));
            p.rect_stroke(ctx.screen_rect().shrink(0.5), 8.0, Stroke::new(1.0, self.pal.control_border));
        }
    }

    fn resize_borders(&mut self, ctx: &Context, maximized: bool) {
        if maximized {
            return;
        }
        use egui::viewport::ResizeDirection as D;
        let r = ctx.screen_rect();
        let Some(p) = ctx.input(|i| i.pointer.latest_pos()) else { return };
        if self.drag.is_some() {
            return;
        }
        let b = 5.0;
        let (l, rt, t, bt) = (p.x < r.min.x + b, p.x > r.max.x - b, p.y < r.min.y + b, p.y > r.max.y - b);
        let dir = match (l, rt, t, bt) {
            (true, _, true, _) => Some((D::NorthWest, CursorIcon::ResizeNwSe)),
            (_, true, true, _) => Some((D::NorthEast, CursorIcon::ResizeNeSw)),
            (true, _, _, true) => Some((D::SouthWest, CursorIcon::ResizeNeSw)),
            (_, true, _, true) => Some((D::SouthEast, CursorIcon::ResizeNwSe)),
            (true, _, _, _) => Some((D::West, CursorIcon::ResizeHorizontal)),
            (_, true, _, _) => Some((D::East, CursorIcon::ResizeHorizontal)),
            (_, _, true, _) => Some((D::North, CursorIcon::ResizeVertical)),
            (_, _, _, true) => Some((D::South, CursorIcon::ResizeVertical)),
            _ => None,
        };
        if let Some((d, c)) = dir {
            ctx.set_cursor_icon(c);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
            }
        }
    }

    // -------------------------------------------------------------- title bar & tabs

    fn title_bar(&mut self, ctx: &Context, maximized: bool) {
        let pal = self.pal;
        let mut acts: Vec<Act> = Vec::new();
        let mut switch_to = None;
        egui::TopBottomPanel::top("title")
            .exact_height(TITLE_H)
            .frame(egui::Frame::none().fill(pal.mica))
            .show_separator_line(false)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                let btn_w = 46.0;
                let ctrl_w = btn_w * 3.0;
                let tabs_area = Rect::from_min_max(pos2(full.min.x + 8.0, full.min.y + 6.0), pos2(full.max.x - ctrl_w - 40.0, full.max.y));
                let n = self.tabs.len().max(1) as f32;
                let tab_w = ((tabs_area.width() - 44.0) / n).clamp(72.0, 240.0);
                let mut x = tabs_area.min.x;
                let painter = ui.painter().clone();
                for i in 0..self.tabs.len() {
                    let r = Rect::from_min_size(pos2(x, tabs_area.min.y), vec2(tab_w, tabs_area.height()));
                    let resp = ui.interact(r, Id::new(("tab", self.tabs[i].id)), Sense::click_and_drag());
                    let active = i == self.active;
                    if active {
                        let rr = egui::Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 };
                        painter.rect_filled(r, rr, pal.toolbar);
                    } else if resp.hovered() {
                        painter.rect_filled(r.shrink2(vec2(2.0, 3.0)), 6.0, hover_fill(&pal));
                    } else if i + 1 != self.active && i + 1 < self.tabs.len() {
                        painter.vline(r.max.x, r.y_range().shrink(9.0), Stroke::new(1.0, pal.separator));
                    }
                    // Tab icon
                    let icon_r = Rect::from_center_size(pos2(r.min.x + 20.0, r.center().y), vec2(16.0, 16.0));
                    match &self.tabs[i].loc {
                        Location::Home => {
                            painter.text(icon_r.center(), Align2::CENTER_CENTER, g::HOME, icon_id(14.0), pal.accent);
                        }
                        Location::Settings => {
                            painter.text(icon_r.center(), Align2::CENTER_CENTER, g::SETTINGS, icon_id(14.0), pal.text);
                        }
                        Location::Search { .. } => {
                            painter.text(icon_r.center(), Align2::CENTER_CENTER, g::SEARCH, icon_id(14.0), pal.text);
                        }
                        Location::Recent => {
                            painter.text(icon_r.center(), Align2::CENTER_CENTER, g::CLOCK, icon_id(14.0), pal.text);
                        }
                        Location::Project(_) => {
                            painter.text(icon_r.center(), Align2::CENTER_CENTER, g::PROJECT, icon_id(14.0), pal.accent);
                        }
                        Location::Folder(p) => {
                            let k = if p.parent().is_none() { IconKey::Path(p.clone(), SZ_SMALL) } else { IconKey::Folder(SZ_SMALL) };
                            if let Some(t) = self.icons.get(&k) {
                                paint_icon(&painter, &t, icon_r, 1.0);
                            }
                        }
                    }
                    let close_r = Rect::from_center_size(pos2(r.max.x - 18.0, r.center().y), vec2(26.0, 24.0));
                    let show_close = active || resp.hovered() || tab_w > 110.0;
                    let title = self.tabs[i].title.clone();
                    text_at(
                        &painter,
                        pos2(icon_r.max.x + 10.0, r.center().y),
                        Align2::LEFT_CENTER,
                        &title,
                        FontId::proportional(12.5),
                        pal.text,
                        (close_r.min.x - icon_r.max.x - 14.0).max(10.0),
                    );
                    let cr = ui.interact(close_r, Id::new(("tabclose", self.tabs[i].id)), Sense::click());
                    if show_close {
                        if cr.hovered() {
                            painter.rect_filled(close_r, 4.0, hover_fill(&pal));
                        }
                        painter.text(close_r.center(), Align2::CENTER_CENTER, g::CLOSE, icon_id(10.0), pal.text);
                    }
                    if cr.clicked() || resp.middle_clicked() {
                        acts.push(Act::CloseTab(i));
                    } else if resp.clicked() || resp.drag_started() {
                        switch_to = Some(i);
                    }
                    // Drop files on a tab to move them into its folder.
                    if self.drag.as_ref().map(|d| d.active).unwrap_or(false) && resp.contains_pointer() {
                        if let Location::Folder(p) = &self.tabs[i].loc {
                            self.drop_target = Some(p.clone());
                            painter.rect_stroke(r.shrink(2.0), 6.0, Stroke::new(1.5, pal.accent));
                        }
                    }
                    resp.on_hover_text(match &self.tabs[i].loc {
                        Location::Folder(p) => p.display().to_string(),
                        _ => title,
                    });
                    x += tab_w;
                }
                // New tab
                let plus = Rect::from_min_size(pos2(x + 4.0, tabs_area.min.y + 2.0), vec2(34.0, 28.0));
                let pr = ui.interact(plus, Id::new("newtab"), Sense::click());
                if pr.hovered() {
                    painter.rect_filled(plus, 6.0, hover_fill(&pal));
                }
                painter.text(plus.center(), Align2::CENTER_CENTER, g::ADD, icon_id(13.0), pal.text);
                if pr.on_hover_text("New tab (Ctrl+T)").clicked() {
                    acts.push(Act::NewTab);
                }
                // Drag area
                let drag = Rect::from_min_max(pos2(plus.max.x + 4.0, full.min.y), pos2(full.max.x - ctrl_w, full.max.y));
                let dr = ui.interact(drag, Id::new("titledrag"), Sense::click_and_drag());
                if dr.double_clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                } else if dr.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                // "Update available" button, left of the window buttons.
                {
                    use crate::update::State;
                    let label = match self.updater.get() {
                        State::Available(r) => Some(format!("Update to {}", r.version)),
                        State::Downloading(_) => Some("Downloading update…".to_string()),
                        State::Ready(_) => Some("Restart to update".to_string()),
                        _ => None,
                    };
                    if let Some(label) = label {
                        let font = FontId::proportional(12.0);
                        let w = painter.layout_no_wrap(label.clone(), font.clone(), pal.accent_text).size().x + 34.0;
                        let ur = Rect::from_min_size(pos2(full.max.x - ctrl_w - w - 8.0, full.min.y + 5.0), vec2(w, 24.0));
                        let resp = ui.interact(ur, Id::new("update_pill"), Sense::click());
                        let fill = if resp.hovered() { pal.accent.gamma_multiply(0.85) } else { pal.accent };
                        painter.rect_filled(ur, 12.0, fill);
                        painter.text(pos2(ur.min.x + 15.0, ur.center().y), Align2::CENTER_CENTER, g::ARROW_DOWN, icon_id(11.0), pal.accent_text);
                        painter.text(pos2(ur.min.x + 26.0, ur.center().y), Align2::LEFT_CENTER, label, font, pal.accent_text);
                        if resp.on_hover_text("A new version of Blink is ready").clicked() {
                            self.dialog = Some(Dialog::Update);
                        }
                    }
                }
                // Window buttons
                for (k, gph) in [g::MINIMIZE, if maximized { g::RESTORE } else { g::MAXIMIZE }, g::CLOSE].iter().enumerate() {
                    let r = Rect::from_min_size(pos2(full.max.x - ctrl_w + k as f32 * btn_w, full.min.y), vec2(btn_w, 32.0));
                    let resp = ui.interact(r, Id::new(("winbtn", k)), Sense::click());
                    let mut col = pal.text;
                    if resp.hovered() {
                        if k == 2 {
                            let rr = if maximized { egui::Rounding::ZERO } else { egui::Rounding { ne: 8.0, ..Default::default() } };
                            painter.rect_filled(r, rr, Color32::from_rgb(0xC4, 0x2B, 0x1C));
                            col = Color32::WHITE;
                        } else {
                            painter.rect_filled(r, 0.0, hover_fill(&pal));
                        }
                    }
                    painter.text(r.center(), Align2::CENTER_CENTER, *gph, icon_id(10.0), col);
                    if resp.clicked() {
                        match k {
                            0 => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                            1 => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized)),
                            _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        }
                    }
                }
            });
        if let Some(i) = switch_to {
            if i != self.active {
                self.active = i;
                self.rename = None;
                self.pane = None;
            }
        }
        for a in acts {
            self.act(a, ctx);
        }
    }

    // -------------------------------------------------------------- navigation bar

    fn nav_bar(&mut self, ctx: &Context) {
        let pal = self.pal;
        let mut acts: Vec<Act> = Vec::new();
        let mut nav_text: Option<String> = None;
        let mut search_go: Option<String> = None;
        egui::TopBottomPanel::top("nav")
            .exact_height(NAV_H)
            .frame(egui::Frame::none().fill(pal.toolbar).inner_margin(egui::Margin::symmetric(10.0, 8.0)))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let ai = self.active;
                    let can_back = !self.tabs[ai].back.is_empty();
                    let can_fwd = !self.tabs[ai].fwd.is_empty();
                    let can_up = !matches!(self.tabs[ai].loc, Location::Home);
                    if glyph_btn(ui, g::BACK, vec2(36.0, 32.0), can_back, &pal, "Back (Alt+Left)").clicked() {
                        acts.push(Act::Back);
                    }
                    if glyph_btn(ui, g::FORWARD, vec2(36.0, 32.0), can_fwd, &pal, "Forward (Alt+Right)").clicked() {
                        acts.push(Act::Forward);
                    }
                    if glyph_btn(ui, g::UP, vec2(36.0, 32.0), can_up, &pal, "Up (Alt+Up)").clicked() {
                        acts.push(Act::Up);
                    }
                    if glyph_btn(ui, g::REFRESH, vec2(36.0, 32.0), true, &pal, "Refresh (F5)").clicked() {
                        acts.push(Act::Refresh);
                    }
                    ui.add_space(6.0);
                    let search_w = (ui.available_width() * 0.28).clamp(180.0, 340.0);
                    let addr_w = ui.available_width() - search_w - 8.0;
                    let (addr_r, _) = ui.allocate_exact_size(vec2(addr_w, 32.0), Sense::hover());
                    self.address_box(ui, addr_r, &mut acts, &mut nav_text);
                    ui.add_space(8.0);
                    let (sr, _) = ui.allocate_exact_size(vec2(search_w, 32.0), Sense::hover());
                    self.search_box(ui, sr, &mut search_go);
                });
            });
        for a in acts {
            self.act(a, ctx);
        }
        if let Some(t) = nav_text {
            self.navigate_text(&t);
        }
        if let Some(q) = search_go {
            let a = self.active;
            if let Some(root) = self.tabs[a].loc.folder().map(|p| p.to_path_buf()) {
                if q.trim().is_empty() {
                    if matches!(self.tabs[a].loc, Location::Search { .. }) {
                        self.navigate(Location::Folder(root));
                    }
                } else {
                    self.navigate(Location::Search { root, query: q.trim().to_string() });
                    self.tabs[a].filter = q.trim().to_string();
                }
            }
        }
    }

    fn address_box(&mut self, ui: &mut Ui, r: Rect, acts: &mut Vec<Act>, nav_text: &mut Option<String>) {
        let pal = self.pal;
        let editing = self.addr_edit.is_some();
        ui.painter().rect(r, 4.0, pal.control, Stroke::new(1.0, if editing { pal.accent } else { pal.control_border }));
        let ai = self.active;
        let loc = self.tabs[ai].loc.clone();
        if editing {
            let id = Id::new("addr_edit");
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(10.0, 4.0))).layout(Layout::left_to_right(Align::Center)));
            if self.addr_first {
                self.addr_edit = Some(match &loc {
                    Location::Home => "Home".to_string(),
                    Location::Settings => "Settings".to_string(),
                    Location::Folder(p) => p.display().to_string(),
                    Location::Search { root, .. } => root.display().to_string(),
                    Location::Recent => "Recent".to_string(),
                    Location::Project(_) => self.tabs[self.active].title.clone(),
                });
            }
            let text = self.addr_edit.as_mut().unwrap();
            let out = egui::TextEdit::singleline(text).id(id).frame(false).desired_width(f32::INFINITY).font(FontId::proportional(12.5)).show(&mut child);
            if self.addr_first {
                self.addr_first = false;
                out.response.request_focus();
                let mut st = out.state.clone();
                let n = text.chars().count();
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n))));
                st.store(ui.ctx(), id);
            }
            if out.response.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    *nav_text = self.addr_edit.clone();
                }
                self.addr_edit = None;
            }
            return;
        }
        // Breadcrumbs
        let resp = ui.interact(r, Id::new("addr_bg"), Sense::click());
        if resp.clicked() {
            self.addr_edit = Some(String::new());
            self.addr_first = true;
        }
        let mut segs: Vec<(String, Option<PathBuf>)> = Vec::new();
        let mut loc_icon: Option<egui::TextureHandle> = None;
        match &loc {
            Location::Home => segs.push(("Home".into(), None)),
            Location::Settings => segs.push(("Settings".into(), None)),
            Location::Recent => segs.push(("Recent".into(), None)),
            Location::Project(_) => {
                segs.push(("Projects".into(), None));
                segs.push((self.tabs[self.active].title.clone(), None));
            }
            Location::Folder(p) | Location::Search { root: p, .. } => {
                let mut chain: Vec<PathBuf> = p.ancestors().map(|a| a.to_path_buf()).collect();
                chain.reverse();
                for a in chain {
                    let name = folder_title(&a);
                    segs.push((name, Some(a)));
                }
                loc_icon = self.icons.get(&IconKey::Folder(SZ_SMALL));
                if let Location::Search { .. } = &loc {
                    segs.push(("Search results".into(), None));
                }
            }
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 2.0))).layout(Layout::left_to_right(Align::Center)));
        child.set_clip_rect(r.shrink(1.0));
        child.spacing_mut().item_spacing.x = 0.0;
        let (ir, _) = child.allocate_exact_size(vec2(26.0, 28.0), Sense::hover());
        match (&loc, loc_icon) {
            (Location::Home, _) => {
                child.painter().text(ir.center(), Align2::CENTER_CENTER, g::HOME, icon_id(14.0), pal.accent);
            }
            (Location::Recent, _) => {
                child.painter().text(ir.center(), Align2::CENTER_CENTER, g::CLOCK, icon_id(14.0), pal.text);
            }
            (Location::Project(_), _) => {
                child.painter().text(ir.center(), Align2::CENTER_CENTER, g::PROJECT, icon_id(14.0), pal.accent);
            }
            (_, Some(t)) => paint_icon(child.painter(), &t, Rect::from_center_size(ir.center(), vec2(16.0, 16.0)), 1.0),
            _ => {}
        }
        // Overflow: drop leading segments until it fits.
        let font = FontId::proportional(12.5);
        let widths: Vec<f32> = segs.iter().map(|(s, _)| child.fonts(|f| f.layout_no_wrap(s.clone(), font.clone(), pal.text).size().x) + 2.0 * child.spacing().button_padding.x + 30.0).collect();
        let avail = r.width() - 70.0;
        let mut start = 0;
        while start + 1 < segs.len() && widths[start..].iter().sum::<f32>() > avail {
            start += 1;
        }
        if start > 0 {
            let hidden: Vec<(String, Option<PathBuf>)> = segs[..start].to_vec();
            child.menu_button(egui::RichText::new("«").size(13.0), |ui| {
                for (n, p) in hidden.iter().rev() {
                    if let Some(p) = p {
                        if ui.button(n).clicked() {
                            acts.push(Act::Navigate(p.clone()));
                            ui.close_menu();
                        }
                    }
                }
            });
        }
        let last = segs.len() - 1;
        for (k, (name, path)) in segs.iter().enumerate().skip(start) {
            let b = child.add(egui::Button::new(egui::RichText::new(name).size(12.5)).min_size(vec2(0.0, 26.0)));
            if let Some(p) = path {
                if b.clicked() {
                    if child.input(|i| i.modifiers.ctrl) {
                        acts.push(Act::NavigateNewTab(p.clone()));
                    } else {
                        acts.push(Act::Navigate(p.clone()));
                    }
                }
                if b.middle_clicked() {
                    acts.push(Act::NavigateNewTab(p.clone()));
                }
                if self.drag.as_ref().map(|d| d.active).unwrap_or(false) && b.contains_pointer() {
                    self.drop_target = Some(p.clone());
                    child.painter().rect_stroke(b.rect, 4.0, Stroke::new(1.5, pal.accent));
                }
                // Chevron with sibling-folder dropdown.
                if k < last || matches!(loc, Location::Folder(_)) {
                    let pp = p.clone();
                    let hidden_on = self.cfg.show_hidden;
                    child.menu_button(egui::RichText::new(g::CHEVRON_R_SMALL).font(icon_id(9.0)), |ui| {
                        let id = Id::new(("crumb", &pp));
                        let kids: Vec<PathBuf> = ui.memory_mut(|m| m.data.get_temp_mut_or_insert_with(id, || crate::fsmodel::list_subdirs(&pp, hidden_on)).clone());
                        egui::ScrollArea::vertical().drag_to_scroll(false).max_height(420.0).show(ui, |ui| {
                            if kids.is_empty() {
                                ui.label(egui::RichText::new("No subfolders").color(pal.text_dim));
                            }
                            for kpath in kids {
                                let n = util::file_name(&kpath);
                                if ui.add(egui::Button::new(gl(g::FOLDER, &n, &pal)).min_size(vec2(220.0, 26.0))).clicked() {
                                    acts.push(Act::Navigate(kpath.clone()));
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                }
            } else if b.clicked() {
                self.addr_edit = Some(String::new());
                self.addr_first = true;
            }
        }
    }

    fn search_box(&mut self, ui: &mut Ui, r: Rect, go: &mut Option<String>) {
        let pal = self.pal;
        let ai = self.active;
        let id = Id::new(("search", self.tabs[ai].id));
        let focused = ui.memory(|m| m.has_focus(id));
        ui.painter().rect(r, 4.0, pal.control, Stroke::new(1.0, if focused { pal.accent } else { pal.control_border }));
        if self.tabs[ai].loc == Location::Settings {
            // On the Settings tab the top search box finds settings.
            let inner = Rect::from_min_max(pos2(r.min.x + 10.0, r.min.y + 2.0), pos2(r.max.x - 30.0, r.max.y - 2.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
            let out = egui::TextEdit::singleline(&mut self.settings_query)
                .id(id)
                .frame(false)
                .hint_text(egui::RichText::new("Find a setting").color(pal.text_dim))
                .desired_width(f32::INFINITY)
                .font(FontId::proportional(12.5))
                .show(&mut child);
            if self.focus_search {
                self.focus_search = false;
                out.response.request_focus();
            }
            if out.response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.settings_query.clear();
            }
            ui.painter().text(pos2(r.max.x - 16.0, r.center().y), Align2::CENTER_CENTER, g::SEARCH, icon_id(13.0), pal.text_dim);
            return;
        }
        let hint = match &self.tabs[ai].loc {
            Location::Home | Location::Settings => "Search Home".to_string(),
            Location::Folder(p) => format!("Search {}", folder_title(p)),
            Location::Search { root, .. } => format!("Search {}", folder_title(root)),
            Location::Recent | Location::Project(_) => format!("Search {}", self.tabs[ai].title),
        };
        let inner = Rect::from_min_max(pos2(r.min.x + 10.0, r.min.y + 2.0), pos2(r.max.x - 30.0, r.max.y - 2.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        let before = self.tabs[ai].filter.clone();
        let out = egui::TextEdit::singleline(&mut self.tabs[ai].filter)
            .id(id)
            .frame(false)
            .hint_text(egui::RichText::new(hint).color(pal.text_dim))
            .desired_width(f32::INFINITY)
            .font(FontId::proportional(12.5))
            .show(&mut child);
        if self.focus_search {
            self.focus_search = false;
            out.response.request_focus();
        }
        if self.tabs[ai].filter != before {
            let cfg = self.cfg.clone();
            rebuild_view(&mut self.tabs[ai], &cfg);
        }
        if out.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            *go = Some(self.tabs[ai].filter.clone());
        }
        if out.response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.tabs[ai].filter.clear();
            let cfg = self.cfg.clone();
            rebuild_view(&mut self.tabs[ai], &cfg);
        }
        let gr = Rect::from_center_size(pos2(r.max.x - 16.0, r.center().y), vec2(24.0, 24.0));
        let searching = self.tabs[ai].searching;
        if searching {
            ui.put(gr.shrink(4.0), egui::Spinner::new().size(14.0));
        } else {
            let resp = ui.interact(gr, id.with("go"), Sense::click());
            ui.painter().text(gr.center(), Align2::CENTER_CENTER, g::SEARCH, icon_id(13.0), pal.text_dim);
            if resp.on_hover_text("Search subfolders (Enter)").clicked() {
                *go = Some(self.tabs[ai].filter.clone());
            }
        }
    }

    // -------------------------------------------------------------- command bar

    fn command_bar(&mut self, ctx: &Context) {
        let pal = self.pal;
        let mut acts: Vec<Act> = Vec::new();
        let ai = self.active;
        let sel = self.tabs[ai].selected();
        let has_sel = !sel.is_empty();
        let can_write = matches!(self.tabs[ai].loc, Location::Folder(_));
        let search = matches!(self.tabs[ai].loc, Location::Search { .. });
        let settings_tab = self.tabs[ai].loc == Location::Settings;
        egui::TopBottomPanel::top("cmd")
            .exact_height(CMD_H)
            .frame(egui::Frame::none().fill(pal.toolbar).inner_margin(egui::Margin { left: 10.0, right: 10.0, top: 6.0, bottom: 6.0 }))
            .show_separator_line(false)
            .show(ctx, |ui| {
                let full = ui.max_rect();
                ui.painter().hline(full.expand2(vec2(10.0, 0.0)).x_range(), full.max.y + 5.5, Stroke::new(1.0, pal.separator));
                if settings_tab {
                    // Folder commands make no sense on the Settings page.
                    return;
                }
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.add_enabled_ui(can_write, |ui| {
                        let mut job = gl(g::ADD, "New", &pal);
                        job.append("  ", 0.0, TextFormat::default());
                        job.append(g::CHEVRON_D, 0.0, TextFormat { font_id: icon_id(8.0), color: pal.text, valign: Align::Center, ..Default::default() });
                        ui.menu_button(job, |ui| new_menu_items(ui, &pal, &mut acts));
                    });
                    sep(ui, &pal);
                    for (gph, tip, a, en) in [
                        (g::CUT, "Cut (Ctrl+X)", Act::Cut, has_sel),
                        (g::COPY, "Copy (Ctrl+C)", Act::Copy, has_sel),
                        (g::PASTE, "Paste (Ctrl+V)", Act::Paste, can_write),
                        (g::RENAME, "Rename (F2)", Act::Rename, has_sel),
                        (g::DELETE, "Delete (Del)", Act::Delete(false), has_sel),
                    ] {
                        if glyph_btn(ui, gph, vec2(38.0, 32.0), en, &pal, tip).clicked() {
                            acts.push(a);
                        }
                    }
                    sep(ui, &pal);
                    let cfg = self.cfg.clone();
                    let mut job = gl(g::SORT, "Sort", &pal);
                    job.append("  ", 0.0, TextFormat::default());
                    job.append(g::CHEVRON_D, 0.0, TextFormat { font_id: icon_id(8.0), color: pal.text, valign: Align::Center, ..Default::default() });
                    ui.menu_button(job, |ui| sort_menu_items(ui, &cfg, search, &pal, &mut acts));
                    let mut job = gl(g::VIEW, "View", &pal);
                    job.append("  ", 0.0, TextFormat::default());
                    job.append(g::CHEVRON_D, 0.0, TextFormat { font_id: icon_id(8.0), color: pal.text, valign: Align::Center, ..Default::default() });
                    ui.menu_button(job, |ui| view_menu_items(ui, cfg.view_mode, &cfg, &pal, &mut acts));
                    sep(ui, &pal);
                    let targets = if has_sel { convert::targets(&sel) } else { vec![] };
                    ui.add_enabled_ui(!targets.is_empty(), |ui| {
                        let mut job = gl(g::CONVERT, "Convert", &pal);
                        job.append("  ", 0.0, TextFormat::default());
                        job.append(g::CHEVRON_D, 0.0, TextFormat { font_id: icon_id(8.0), color: pal.text, valign: Align::Center, ..Default::default() });
                        ui.menu_button(job, |ui| {
                            esc_closes(ui);
                            ui.set_min_width(220.0);
                            for t in &targets {
                                let r = ui.add_enabled(t.missing.is_none(), egui::Button::new(t.label).min_size(vec2(210.0, 28.0)));
                                let r = if let Some(m) = t.missing { r.on_disabled_hover_text(m) } else { r };
                                if r.clicked() {
                                    acts.push(Act::Convert(t.clone()));
                                    ui.close_menu();
                                }
                            }
                        })
                        .response
                        .on_hover_text("Tip: middle-click a file for the format ring");
                    });
                    sep(ui, &pal);
                    ui.menu_button(egui::RichText::new(g::MORE).font(icon_id(15.0)), |ui| {
                        esc_closes(ui);
                        ui.set_min_width(260.0);
                        if mi(ui, g::UNDO, "Undo", "Ctrl+Z", &pal).clicked() {
                            acts.push(Act::Undo);
                            ui.close_menu();
                        }
                        menu_sep(ui, &pal);
                        if mi(ui, g::SELECT_ALL, "Select all", "Ctrl+A", &pal).clicked() {
                            acts.push(Act::SelectAll);
                            ui.close_menu();
                        }
                        if mi(ui, g::CLEAR_SEL, "Select none", "Esc", &pal).clicked() {
                            acts.push(Act::SelectNone);
                            ui.close_menu();
                        }
                        if mi(ui, g::INVERT_SEL, "Invert selection", "", &pal).clicked() {
                            acts.push(Act::Invert);
                            ui.close_menu();
                        }
                        menu_sep(ui, &pal);
                        if mi(ui, g::COPY_PATH, "Copy as path", "Ctrl+Shift+C", &pal).clicked() {
                            acts.push(Act::CopyPath);
                            ui.close_menu();
                        }
                        if mi(ui, g::TERMINAL, "Open in Terminal", "", &pal).clicked() {
                            acts.push(Act::Terminal);
                            ui.close_menu();
                        }
                        if mi(ui, g::PROPERTIES, "Properties", "Alt+Enter", &pal).clicked() {
                            acts.push(Act::Properties);
                            ui.close_menu();
                        }
                        menu_sep(ui, &pal);
                        if mi(ui, g::SETTINGS, "Settings", "Ctrl+,", &pal).clicked() {
                            acts.push(Act::Options);
                            ui.close_menu();
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let on = self.cfg.preview_pane;
                        let b = ui.add(egui::Button::new(gl(g::PREVIEW_PANE, "Preview", &pal)).selected(on));
                        if b.on_hover_text("Preview pane (Alt+P)").clicked() {
                            acts.push(Act::TogglePane);
                        }
                    });
                });
            });
        for a in acts {
            self.act(a, ctx);
        }
    }

    // -------------------------------------------------------------- status bar

    fn status_bar(&mut self, ctx: &Context) {
        let pal = self.pal;
        let mut acts = Vec::new();
        egui::TopBottomPanel::bottom("status")
            .exact_height(STATUS_H)
            .frame(egui::Frame::none().fill(pal.content).inner_margin(egui::Margin::symmetric(14.0, 0.0)))
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let ai = self.active;
                    let t = &mut self.tabs[ai];
                    let n = t.view.len();
                    let mut s = match &t.loc {
                        Location::Home => String::new(),
                        _ => format!("{} item{}", util::thousands(n as u64), if n == 1 { "" } else { "s" }),
                    };
                    if t.searching {
                        s = format!("Searching…  {} found", util::thousands(n as u64));
                    } else if t.loading && n == 0 {
                        s = "Working on it…".into();
                    }
                    let (k, size) = t.sel_stats();
                    let small = FontId::proportional(12.0);
                    ui.label(egui::RichText::new(s).font(small.clone()).color(pal.text));
                    if k > 0 {
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("|").font(small.clone()).color(pal.separator));
                        ui.add_space(10.0);
                        let mut s2 = format!("{} item{} selected", util::thousands(k as u64), if k == 1 { "" } else { "s" });
                        if size > 0 {
                            s2.push_str(&format!("  {}", fmt_size(size)));
                        }
                        ui.label(egui::RichText::new(s2).font(small.clone()).color(pal.text));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let vm = self.cfg.view_mode;
                        let b1 = ui.add(egui::Button::new(egui::RichText::new(g::GRID).font(icon_id(13.0))).selected(vm.is_grid()).min_size(vec2(26.0, 20.0)));
                        if b1.on_hover_text("Large icons").clicked() {
                            acts.push(Act::SetView(ViewMode::LargeIcons));
                        }
                        let b2 = ui.add(egui::Button::new(egui::RichText::new(g::DETAILS).font(icon_id(13.0))).selected(vm == ViewMode::Details).min_size(vec2(26.0, 20.0)));
                        if b2.on_hover_text("Details").clicked() {
                            acts.push(Act::SetView(ViewMode::Details));
                        }
                    });
                });
            });
        for a in acts {
            self.act(a, ctx);
        }
    }

    // -------------------------------------------------------------- navigation pane

    fn nav_pane(&mut self, ctx: &Context) {
        let pal = self.pal;
        let mut acts: Vec<Act> = Vec::new();
        let mut expand: Vec<(PathBuf, bool)> = Vec::new();
        let resp = egui::SidePanel::left("navpane")
            .resizable(true)
            .default_width(self.cfg.nav_width)
            .width_range(150.0..=420.0)
            .frame(egui::Frame::none().fill(pal.content).inner_margin(egui::Margin { left: 6.0, right: 4.0, top: 6.0, bottom: 6.0 }))
            .show_separator_line(true)
            .show(ctx, |ui| {
                // Settings stays pinned at the bottom, below the scrolling tree.
                let settings_on = self.tabs[self.active].loc == Location::Settings;
                let row_h_b = if self.cfg.compact { 26.0 } else { 30.0 };
                egui::TopBottomPanel::bottom("navpane_bottom")
                    .frame(egui::Frame::none().fill(pal.content).inner_margin(egui::Margin { left: 0.0, right: 0.0, top: 4.0, bottom: 0.0 }))
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        nav_sep(ui, &pal);
                        let (r, _) = self.nav_row(ui, row_h_b, 0, None, NavIcon::Glyph(g::SETTINGS, pal.text), "Settings", settings_on, None);
                        if r.clicked() {
                            acts.push(Act::Options);
                        }
                    });
                egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let cur = self.tabs[self.active].loc.clone();
                    let row_h = if self.cfg.compact { 26.0 } else { 30.0 };
                    let pins = self.cfg.pins.clone();
                    let nav = self.cfg.nav;
                    let collapsed = self.cfg.nav_collapsed.clone();
                    let cur_dir = self.current_dir();
                    let dragging = self.drag.as_ref().map(|d| d.active).unwrap_or(false);
                    let drag_paths: Vec<PathBuf> = self.drag.as_ref().map(|d| d.paths.clone()).unwrap_or_default();
                    // Home and Recent
                    let r = self.nav_row(ui, row_h, 0, None, NavIcon::Glyph(g::HOME, pal.accent), "Home", cur == Location::Home, None);
                    if r.0.clicked() {
                        acts.push(Act::Home);
                    }
                    if nav.recent {
                        let (r, _) = self.nav_row(ui, row_h, 0, None, NavIcon::Glyph(g::CLOCK, pal.text), "Recent", cur == Location::Recent, None);
                        if r.middle_clicked() || (r.clicked() && ui.input(|i| i.modifiers.ctrl)) {
                            acts.push(Act::OpenRecent(true));
                        } else if r.clicked() {
                            acts.push(Act::OpenRecent(false));
                        }
                        r.context_menu(|ui| {
                            esc_closes(ui);
                            if mi(ui, g::NEW_TAB, "Open in new tab", "", &pal).clicked() {
                                acts.push(Act::OpenRecent(true));
                                ui.close_menu();
                            }
                            if mi(ui, g::UNPIN, "Hide Recent from the sidebar", "", &pal).clicked() {
                                acts.push(Act::NavToggle("recent"));
                                ui.close_menu();
                            }
                        });
                    }
                    // ---- Pinned
                    let pin_open = !collapsed.iter().any(|k| k == "pinned");
                    let (hr, plus) = nav_header(ui, &pal, "Pinned", pin_open, true);
                    if plus {
                        ui.memory_mut(|m| m.toggle_popup(Id::new("nav_pin_add")));
                    } else if hr.clicked() {
                        acts.push(Act::NavCollapse("pinned".into()));
                    }
                    egui::popup_below_widget(ui, Id::new("nav_pin_add"), &hr, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                        pin_add_menu(ui, &pal, nav, cur_dir.clone(), &mut acts);
                    });
                    hr.context_menu(|ui| pin_add_menu(ui, &pal, nav, cur_dir.clone(), &mut acts));
                    if pin_open {
                        let quick: Vec<(String, PathBuf, bool)> = self
                            .user_folders
                            .iter()
                            .filter(|_| nav.quick)
                            .map(|(n, p)| (n.clone(), p.clone(), false))
                            .chain(pins.iter().map(|p| (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder_title(p)), p.clone(), true)))
                            .collect();
                        for (name, path, pinned) in quick {
                            let selected = cur.folder() == Some(path.as_path()) && matches!(cur, Location::Folder(_));
                            let icon = NavIcon::Tex(self.icons.get(&IconKey::Path(path.clone(), SZ_SMALL)));
                            let (r, _) = self.nav_row(ui, row_h, 0, None, icon, &name, selected, Some(&path));
                            // Unpin button appears on hover, for the items you pinned yourself.
                            let ur = Rect::from_center_size(pos2(r.rect.max.x - 14.0, r.rect.center().y), vec2(22.0, 22.0));
                            let over_unpin = pinned && r.hovered() && ui.input(|i| i.pointer.hover_pos()).map(|p| ur.contains(p)).unwrap_or(false);
                            if pinned && r.hovered() && !dragging {
                                if over_unpin {
                                    ui.painter().rect_filled(ur, 4.0, hover_fill(&pal));
                                }
                                ui.painter().text(ur.center(), Align2::CENTER_CENTER, g::UNPIN, icon_id(11.0), if over_unpin { pal.text } else { pal.text_dim });
                            }
                            if over_unpin && r.clicked() {
                                acts.push(Act::Unpin(path.clone()));
                            } else {
                                handle_nav_click(&r, &path, ui, &mut acts);
                            }
                            let r = if !dragging && pinned { r.on_hover_text(if over_unpin { "Unpin".to_string() } else { path.display().to_string() }) } else { r };
                            let p2 = path.clone();
                            let projects = self.cfg.projects.clone();
                            r.context_menu(|ui| {
                                nav_menu(ui, &p2, pinned, &projects, &pal, &mut acts);
                            });
                        }
                        if pins.is_empty() && !nav.quick {
                            let (r, _) = self.nav_row(ui, row_h, 0, None, NavIcon::Glyph(g::ADD, pal.text_dim), "Pin a folder…", false, None);
                            if r.clicked() {
                                acts.push(Act::PinPick(true));
                            }
                        }
                    }
                    // ---- Projects
                    if nav.projects {
                        let proj_open = !collapsed.iter().any(|k| k == "projects");
                        let (hr, plus) = nav_header(ui, &pal, "Projects", proj_open, true);
                        if plus {
                            ui.memory_mut(|m| m.toggle_popup(Id::new("nav_proj_add")));
                        } else if hr.clicked() {
                            acts.push(Act::NavCollapse("projects".into()));
                        }
                        egui::popup_below_widget(ui, Id::new("nav_proj_add"), &hr, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                            project_add_menu(ui, &pal, cur_dir.clone(), &mut acts);
                        });
                        hr.context_menu(|ui| project_add_menu(ui, &pal, cur_dir.clone(), &mut acts));
                        if proj_open {
                            let projects = self.cfg.projects.clone();
                            if projects.is_empty() {
                                let (r, _) = self.nav_row(ui, row_h, 0, None, NavIcon::Glyph(g::ADD, pal.text_dim), "New project…", false, None);
                                if r.clicked() {
                                    acts.push(Act::ProjectNew(Vec::new()));
                                }
                                if !dragging {
                                    r.on_hover_text("Group folders and files from anywhere into one place");
                                }
                            }
                            for pr in &projects {
                                let key = format!("project:{}", pr.id);
                                let open = collapsed.iter().any(|k| k == &key);
                                let selected = cur == Location::Project(pr.id);
                                let (r, chev) = self.nav_row(ui, row_h, 0, if pr.items.is_empty() { None } else { Some(open) }, NavIcon::Glyph(g::PROJECT, pal.accent), &pr.name, selected, None);
                                // Count on the right.
                                if !r.hovered() || dragging {
                                    ui.painter().text(pos2(r.rect.max.x - 12.0, r.rect.center().y), Align2::RIGHT_CENTER, pr.items.len().to_string(), FontId::proportional(11.0), pal.text_dim);
                                }
                                // Drop files here to add them to the project.
                                if dragging && r.contains_pointer() {
                                    let new_items = drag_paths.iter().any(|p| !pr.items.contains(p));
                                    if new_items {
                                        self.drop_project = Some(pr.id);
                                        ui.painter().rect_filled(r.rect.shrink2(vec2(2.0, 1.0)), 4.0, pal.selected_hover);
                                        ui.painter().rect_stroke(r.rect.shrink2(vec2(2.0, 1.0)), 4.0, Stroke::new(1.5, pal.accent));
                                        text_at(ui.painter(), pos2(r.rect.min.x + 42.0, r.rect.center().y), Align2::LEFT_CENTER, &pr.name, FontId::proportional(12.5), pal.text, r.rect.width() - 60.0);
                                    }
                                }
                                if chev.map(|c| c.clicked()).unwrap_or(false) {
                                    acts.push(Act::NavCollapse(key.clone()));
                                } else if r.middle_clicked() || (r.clicked() && ui.input(|i| i.modifiers.ctrl)) {
                                    acts.push(Act::OpenProject(pr.id, true));
                                } else if r.clicked() {
                                    acts.push(Act::OpenProject(pr.id, false));
                                }
                                let prc = pr.clone();
                                let cd = cur_dir.clone();
                                r.context_menu(|ui| project_menu(ui, &prc, cd, &pal, &mut acts));
                                if open {
                                    for it in &pr.items {
                                        let name = it.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder_title(it));
                                        let icon = NavIcon::Tex(self.icons.get(&IconKey::Path(it.clone(), SZ_SMALL)));
                                        let sel = matches!(&cur, Location::Folder(p) if p == it);
                                        let (r, _) = self.nav_row(ui, row_h, 1, None, icon, &name, sel, Some(it));
                                        handle_nav_click(&r, it, ui, &mut acts);
                                        let r = if !dragging { r.on_hover_text(it.display().to_string()) } else { r };
                                        let (pid, itc) = (pr.id, it.clone());
                                        r.context_menu(|ui| {
                                            esc_closes(ui);
                                            ui.set_min_width(240.0);
                                            if mi(ui, g::OPEN, "Open", "", &pal).clicked() {
                                                acts.push(Act::OpenPath(itc.clone()));
                                                ui.close_menu();
                                            }
                                            if itc.is_dir() && mi(ui, g::NEW_TAB, "Open in new tab", "", &pal).clicked() {
                                                acts.push(Act::NavigateNewTab(itc.clone()));
                                                ui.close_menu();
                                            }
                                            if let Some(parent) = itc.parent() {
                                                if mi(ui, g::FOLDER, "Open file location", "", &pal).clicked() {
                                                    acts.push(Act::Navigate(parent.to_path_buf()));
                                                    ui.close_menu();
                                                }
                                            }
                                            menu_sep(ui, &pal);
                                            if mi(ui, g::UNPIN, "Remove from project", "", &pal).clicked() {
                                                acts.push(Act::ProjectRemove(pid, vec![itc.clone()]));
                                                ui.close_menu();
                                            }
                                            if mi(ui, g::PROPERTIES, "Properties", "", &pal).clicked() {
                                                shell::properties(&[itc.clone()]);
                                                ui.close_menu();
                                            }
                                        });
                                    }
                                }
                            }
                        }
                    }
                    // ---- This PC + drive tree
                    if nav.this_pc {
                        nav_sep(ui, &pal);
                        let pc_open = !self.expanded.contains(&PathBuf::from("::thispc-closed"));
                        let (r, chev) = self.nav_row(ui, row_h, 0, Some(pc_open), NavIcon::Glyph(g::PC, pal.text), "This PC", false, None);
                        if chev.map(|c| c.clicked()).unwrap_or(false) || r.double_clicked() {
                            expand.push((PathBuf::from("::thispc-closed"), pc_open));
                        }
                        if r.clicked() {
                            acts.push(Act::Home);
                        }
                        if pc_open {
                            let drives = self.drives.lock().unwrap().clone();
                            for d in drives {
                                self.tree_rows(ui, row_h, 1, &d.root, &d.display(), &cur, &mut acts, &mut expand);
                            }
                        }
                    }
                    if nav.recycle {
                        if !nav.this_pc {
                            nav_sep(ui, &pal);
                        }
                        let (r, _) = self.nav_row(ui, row_h, 0, None, NavIcon::Glyph(g::RECYCLE, pal.text), "Recycle Bin", false, None);
                        if r.clicked() {
                            shell::open_in_real_explorer("shell:RecycleBinFolder");
                        }
                    }
                    // Empty space below: right-click to customise the sidebar.
                    let rest = ui.available_rect_before_wrap();
                    if rest.height() > 4.0 {
                        let resp = ui.allocate_rect(rest, Sense::click());
                        resp.context_menu(|ui| pin_add_menu(ui, &pal, nav, cur_dir.clone(), &mut acts));
                    }
                });
            });
        let w = resp.response.rect.width();
        if (w - self.cfg.nav_width).abs() > 0.5 {
            self.cfg.nav_width = w;
            self.mark_cfg();
        }
        for (p, collapse) in expand {
            if p.to_string_lossy().starts_with("::") {
                if collapse {
                    self.expanded.insert(p);
                } else {
                    self.expanded.remove(&p);
                }
            } else if collapse {
                self.expanded.remove(&p);
            } else {
                self.expand_tree(&p);
            }
        }
        for a in acts {
            self.act(a, ctx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tree_rows(&mut self, ui: &mut Ui, row_h: f32, depth: usize, path: &Path, label: &str, cur: &Location, acts: &mut Vec<Act>, expand: &mut Vec<(PathBuf, bool)>) {
        let pal = self.pal;
        let open = self.expanded.contains(path);
        let selected = matches!(cur, Location::Folder(p) if p == path);
        let key = if depth == 1 { IconKey::Path(path.to_path_buf(), SZ_SMALL) } else { IconKey::Folder(SZ_SMALL) };
        let icon = NavIcon::Tex(self.icons.get(&key));
        let has_kids = match self.tree.get(path) {
            Some(Some(k)) => !k.is_empty(),
            _ => true,
        };
        let (r, chev) = self.nav_row(ui, row_h, depth, if has_kids { Some(open) } else { None }, icon, label, selected, Some(path));
        if chev.map(|c| c.clicked()).unwrap_or(false) {
            expand.push((path.to_path_buf(), open));
        }
        handle_nav_click(&r, path, ui, acts);
        let pp = path.to_path_buf();
        let pinned = self.cfg.pins.contains(&pp);
        let projects = self.cfg.projects.clone();
        r.context_menu(|ui| nav_menu(ui, &pp, pinned, &projects, &pal, acts));
        if open {
            match self.tree.get(path).cloned() {
                Some(Some(kids)) => {
                    for k in kids {
                        let n = util::file_name(&k);
                        self.tree_rows(ui, row_h, depth + 1, &k, &n, cur, acts, expand);
                    }
                }
                Some(None) => {}
                None => expand.push((path.to_path_buf(), false)),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn nav_row(&mut self, ui: &mut Ui, h: f32, depth: usize, expander: Option<bool>, icon: NavIcon, label: &str, selected: bool, drop_path: Option<&Path>) -> (Response, Option<Response>) {
        let pal = self.pal;
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
        let dragging = self.drag.as_ref().map(|d| d.active).unwrap_or(false);
        let is_drop = dragging && resp.contains_pointer() && drop_path.is_some();
        if is_drop {
            self.drop_target = drop_path.map(|p| p.to_path_buf());
        }
        let bg = if is_drop {
            Some(pal.selected_hover)
        } else if selected {
            Some(if resp.hovered() { pal.selected_hover } else { pal.selected })
        } else if resp.hovered() {
            Some(hover_fill(&pal))
        } else {
            None
        };
        if let Some(c) = bg {
            ui.painter().rect_filled(r.shrink2(vec2(2.0, 1.0)), 4.0, c);
        }
        if selected {
            let bar = Rect::from_center_size(pos2(r.min.x + 3.5, r.center().y), vec2(3.0, 16.0));
            ui.painter().rect_filled(bar, 1.5, pal.accent);
        }
        let x0 = r.min.x + 8.0 + depth as f32 * 14.0;
        let mut chev_resp = None;
        if let Some(open) = expander {
            let cr = Rect::from_center_size(pos2(x0 + 6.0, r.center().y), vec2(18.0, h));
            let c = ui.interact(cr, resp.id.with("chev"), Sense::click());
            let col = if c.hovered() { pal.text } else { pal.text_dim };
            ui.painter().text(cr.center(), Align2::CENTER_CENTER, if open { g::CHEVRON_D_SMALL } else { g::CHEVRON_R_SMALL }, icon_id(8.0), col);
            chev_resp = Some(c);
        }
        let ir = Rect::from_center_size(pos2(x0 + 26.0, r.center().y), vec2(16.0, 16.0));
        match icon {
            NavIcon::Glyph(gph, col) => {
                ui.painter().text(ir.center(), Align2::CENTER_CENTER, gph, icon_id(14.0), col);
            }
            NavIcon::Tex(Some(t)) => paint_icon(ui.painter(), &t, ir, 1.0),
            NavIcon::Tex(None) => {}
        }
        text_at(ui.painter(), pos2(ir.max.x + 10.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.5), pal.text, r.max.x - ir.max.x - 30.0);
        (resp, chev_resp)
    }

    // -------------------------------------------------------------- preview pane

    fn preview_pane(&mut self, ctx: &Context) {
        let pal = self.pal;
        let ai = self.active;
        let sel = self.tabs[ai].selected();
        let target = if sel.len() == 1 { Some(sel[0].clone()) } else { None };
        match (&self.pane, &target) {
            (Some(s), Some(e)) if s.entry.path == e.path && s.entry.modified == e.modified => {}
            (_, Some(e)) => {
                self.previewer.request(e, ctx);
                self.pane = Some(Session::new(e.clone(), ctx, false));
            }
            (_, None) => self.pane = None,
        }
        let resp = egui::SidePanel::right("previewpane")
            .resizable(true)
            .default_width(self.cfg.preview_width)
            .width_range(220.0..=900.0)
            .frame(egui::Frame::none().fill(pal.content))
            .show(ctx, |ui| {
                let full = ui.max_rect();
                // Claim the whole panel so egui doesn't shrink it to the minimum width.
                ui.allocate_rect(full, Sense::hover());
                match &mut self.pane {
                    None => {
                        let msg = if sel.len() > 1 { format!("{} items selected", sel.len()) } else { "Select a file to preview.".into() };
                        ui.painter().text(full.center(), Align2::CENTER_CENTER, msg, FontId::proportional(13.0), pal.text_dim);
                    }
                    Some(s) => {
                        let content = self.previewer.get(&s.entry.path);
                        let head = Rect::from_min_size(full.min, vec2(full.width(), 64.0));
                        if let Some(t) = self.icons.icon_for(&s.entry, SZ_XL) {
                            paint_icon(ui.painter(), &t, Rect::from_min_size(head.min + vec2(14.0, 14.0), vec2(36.0, 36.0)), 1.0);
                        }
                        text_at(ui.painter(), head.min + vec2(60.0, 20.0), Align2::LEFT_CENTER, &s.entry.name, FontId::proportional(14.0), pal.text, head.width() - 70.0);
                        let info = preview::info_line(&s.entry, &content, &mut self.icons, s);
                        text_at(ui.painter(), head.min + vec2(60.0, 42.0), Align2::LEFT_CENTER, &info, FontId::proportional(11.5), pal.text_dim, head.width() - 70.0);
                        let body = Rect::from_min_max(pos2(full.min.x, head.max.y), full.max).shrink(8.0);
                        let mut c = preview::Ctx { pal: &self.pal, icons: &mut self.icons, compact: self.cfg.compact };
                        preview::show_body(ui, body, s, &content, &mut c, false);
                        if preview::kind_of(&s.entry) == preview::Kind::Media && s.player.is_none() {
                            let br = Rect::from_center_size(body.center() + vec2(0.0, body.height() * 0.32), vec2(120.0, 32.0));
                            if ui.put(br, egui::Button::new(gl(g::PLAY, "Play", &pal))).clicked() {
                                s.player = Some(crate::media::Player::open(&s.entry.path, ctx, true));
                            }
                        }
                    }
                }
            });
        let w = resp.response.rect.width();
        if (w - self.cfg.preview_width).abs() > 0.5 {
            self.cfg.preview_width = w;
            self.mark_cfg();
        }
    }

    // -------------------------------------------------------------- central area

    fn central(&mut self, ctx: &Context) {
        let pal = self.pal;
        egui::CentralPanel::default().frame(egui::Frame::none().fill(pal.content)).show(ctx, |ui| {
            let ai = self.active;
            match self.tabs[ai].loc.clone() {
                Location::Home => self.home(ui),
                Location::Settings => self.settings_page(ui),
                _ => {
                    // Ctrl+wheel cycles the view size, like Explorer.
                    if ui.rect_contains_pointer(ui.max_rect()) && self.look.is_none() {
                        let z = ui.input(|i| i.zoom_delta());
                        if z != 1.0 {
                            let acc = ui.memory_mut(|m| {
                                let a = m.data.get_temp_mut_or_default::<f32>(Id::new("zoomacc"));
                                *a += z.ln();
                                *a
                            });
                            if acc.abs() > 0.15 {
                                ui.memory_mut(|m| m.data.insert_temp(Id::new("zoomacc"), 0.0f32));
                                let order = ViewMode::ALL;
                                let k = order.iter().position(|v| *v == self.cfg.view_mode).unwrap_or(4) as isize;
                                let nk = (k + if acc > 0.0 { -1 } else { 1 }).clamp(0, 4) as usize;
                                self.cfg.view_mode = order[nk];
                                self.mark_cfg();
                            }
                        }
                    }
                    self.file_list(ui);
                }
            }
        });
    }

    fn home(&mut self, ui: &mut Ui) {
        let single = self.cfg.single_click;
        let home_sel: Option<PathBuf> = ui.ctx().data(|d| d.get_temp(Id::new("home_sel")));
        let mut new_sel: Option<PathBuf> = None;
        let pal = self.pal;
        let mut acts: Vec<Act> = Vec::new();
        egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(14.0);
            let margin = 24.0;
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.label(egui::RichText::new("Quick access").size(14.0).strong());
            });
            ui.add_space(8.0);
            let quick: Vec<(String, PathBuf)> = self.user_folders.iter().cloned().chain(self.cfg.pins.iter().map(|p| (folder_title(p), p.clone()))).collect();
            let tile = vec2(210.0, 64.0);
            let avail = ui.available_width() - margin * 2.0;
            let cols = ((avail / (tile.x + 8.0)).floor() as usize).max(1);
            for row in quick.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.add_space(margin);
                    for (name, path) in row {
                        let (r, resp) = ui.allocate_exact_size(tile, Sense::click());
                        home_fill(ui, r, &resp, &home_sel, path, &pal);
                        if let Some(t) = self.icons.get(&IconKey::Path(path.clone(), SZ_XL)) {
                            paint_icon(ui.painter(), &t, Rect::from_min_size(r.min + vec2(10.0, 12.0), vec2(40.0, 40.0)), 1.0);
                        }
                        text_at(ui.painter(), r.min + vec2(60.0, 22.0), Align2::LEFT_CENTER, name, FontId::proportional(13.0), pal.text, tile.x - 66.0);
                        text_at(ui.painter(), r.min + vec2(60.0, 42.0), Align2::LEFT_CENTER, &path.display().to_string(), FontId::proportional(11.0), pal.text_dim, tile.x - 66.0);
                        match home_click(ui, &resp, single) {
                            HomeClick::Open => acts.push(Act::Navigate(path.clone())),
                            HomeClick::NewTab => acts.push(Act::NavigateNewTab(path.clone())),
                            HomeClick::Select => new_sel = Some(path.clone()),
                            HomeClick::None => {}
                        }
                        ui.add_space(8.0);
                    }
                });
                ui.add_space(6.0);
            }
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.label(egui::RichText::new("Devices and drives").size(14.0).strong());
            });
            ui.add_space(8.0);
            let drives = self.drives.lock().unwrap().clone();
            let tile = vec2(260.0, 70.0);
            let cols = ((avail / (tile.x + 8.0)).floor() as usize).max(1);
            for row in drives.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.add_space(margin);
                    for d in row {
                        let (r, resp) = ui.allocate_exact_size(tile, Sense::click());
                        home_fill(ui, r, &resp, &home_sel, &d.root, &pal);
                        if let Some(t) = self.icons.get(&IconKey::Path(d.root.clone(), SZ_XL)) {
                            paint_icon(ui.painter(), &t, Rect::from_min_size(r.min + vec2(10.0, 13.0), vec2(44.0, 44.0)), 1.0);
                        }
                        let x = r.min.x + 64.0;
                        let w = tile.x - 74.0;
                        text_at(ui.painter(), pos2(x, r.min.y + 16.0), Align2::LEFT_CENTER, &d.display(), FontId::proportional(13.0), pal.text, w);
                        if d.total > 0 {
                            let used = 1.0 - d.free as f32 / d.total as f32;
                            let bar = Rect::from_min_size(pos2(x, r.min.y + 32.0), vec2(w, 6.0));
                            ui.painter().rect_filled(bar, 3.0, pal.separator);
                            let col = if used > 0.9 { Color32::from_rgb(0xDA, 0x3B, 0x01) } else { pal.accent };
                            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(w * used, 6.0)), 3.0, col);
                            text_at(ui.painter(), pos2(x, r.min.y + 52.0), Align2::LEFT_CENTER, &format!("{} free of {}", fmt_size(d.free), fmt_size(d.total)), FontId::proportional(11.0), pal.text_dim, w);
                        }
                        match home_click(ui, &resp, single) {
                            HomeClick::Open => acts.push(Act::Navigate(d.root.clone())),
                            HomeClick::NewTab => acts.push(Act::NavigateNewTab(d.root.clone())),
                            HomeClick::Select => new_sel = Some(d.root.clone()),
                            HomeClick::None => {}
                        }
                        ui.add_space(8.0);
                    }
                });
                ui.add_space(6.0);
            }
            let recent = self.recent.lock().unwrap().clone();
            if !recent.is_empty() {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space(margin);
                    ui.label(egui::RichText::new("Recent").size(14.0).strong());
                });
                ui.add_space(6.0);
                for (name, lnk, t) in recent {
                    let w = ui.available_width() - margin * 2.0;
                    ui.horizontal(|ui| {
                        ui.add_space(margin);
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
                        home_fill(ui, r, &resp, &home_sel, &lnk, &pal);
                        let ext = util::ext_lower(&name);
                        let key = if ext.is_empty() { IconKey::Folder(SZ_SMALL) } else { IconKey::Ext(ext, SZ_SMALL) };
                        if let Some(tx) = self.icons.get(&key) {
                            paint_icon(ui.painter(), &tx, Rect::from_min_size(r.min + vec2(8.0, 7.0), vec2(16.0, 16.0)), 1.0);
                        }
                        text_at(ui.painter(), r.min + vec2(34.0, 15.0), Align2::LEFT_CENTER, &name, FontId::proportional(12.5), pal.text, w * 0.6);
                        text_at(ui.painter(), pos2(r.max.x - 10.0, r.center().y), Align2::RIGHT_CENTER, &fmt_time(t), FontId::proportional(12.0), pal.text_dim, 200.0);
                        match home_click(ui, &resp, single) {
                            HomeClick::Open | HomeClick::NewTab => {
                                let _ = shell::open(&lnk);
                            }
                            HomeClick::Select => new_sel = Some(lnk.clone()),
                            HomeClick::None => {}
                        }
                    });
                }
            }
            ui.add_space(24.0);
        });
        let ctx = ui.ctx().clone();
        // Clicking empty space on Home clears the highlight, like the file list.
        if new_sel.is_none() && ctx.input(|i| i.pointer.primary_clicked()) && ui.rect_contains_pointer(ui.max_rect()) && !ctx.is_pointer_over_area() {
            ctx.data_mut(|d| d.remove::<PathBuf>(Id::new("home_sel")));
        }
        if let Some(p) = new_sel {
            ctx.data_mut(|d| d.insert_temp(Id::new("home_sel"), p));
        }
        if !acts.is_empty() {
            ctx.data_mut(|d| d.remove::<PathBuf>(Id::new("home_sel")));
        }
        for a in acts {
            self.act(a, &ctx);
        }
    }

    // -------------------------------------------------------------- file list

    fn file_list(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let ctx = ui.ctx().clone();
        let ai = self.active;
        let area = ui.max_rect();
        let mut acts: Vec<Act> = Vec::new();
        let mut events: Vec<Ev> = Vec::new();

        // Background (empty space): click clears, drag = marquee, right click = folder menu.
        let bg = ui.interact(area, Id::new(("listbg", self.tabs[ai].id)), Sense::click_and_drag());
        {
            let cfg = self.cfg.clone();
            let search = matches!(self.tabs[ai].loc, Location::Search { .. });
            let can_write = matches!(self.tabs[ai].loc, Location::Folder(_));
            bg.context_menu(|ui| bg_menu(ui, &cfg, search, can_write, &pal, &mut acts));
        }
        if bg.clicked() {
            events.push(Ev::ClickBg);
        }
        if bg.drag_started() {
            // Start the box where the button went down, not where the drag was detected.
            if let Some(p) = ui.input(|i| i.pointer.press_origin()).or_else(|| bg.interact_pointer_pos()) {
                let base = if click_mods(ui.ctx()).ctrl { self.tabs[ai].sel.clone() } else { Default::default() };
                self.marquee = Some(Marquee { start: p, base });
            }
        }
        if self.drag.as_ref().map(|d| d.active).unwrap_or(false) && bg.contains_pointer() {
            if let Some(d) = self.current_dir() {
                self.drop_target = Some(d);
            }
        }

        let tab_len = self.tabs[ai].view.len();
        if tab_len == 0 {
            let t = &self.tabs[ai];
            let msg = if let Some(e) = &t.error {
                format!("Can't open this location.\n{}", e)
            } else if t.loading {
                String::new()
            } else if t.searching {
                "Searching…".into()
            } else if !t.filter.is_empty() || matches!(t.loc, Location::Search { .. }) {
                "No items match your search.".into()
            } else if matches!(t.loc, Location::Project(_)) {
                "This project is empty.\nDrag folders and files onto it in the sidebar, or drop them here from Windows Explorer.\nYou can also right-click any item and choose Add to project.".into()
            } else if matches!(t.loc, Location::Recent) {
                "Nothing opened recently.".into()
            } else {
                "This folder is empty.".into()
            };
            ui.painter().text(pos2(area.center().x, area.min.y + 60.0), Align2::CENTER_CENTER, msg, FontId::proportional(13.0), pal.text_dim);
        }

        self.item_rects.clear();
        if self.cfg.view_mode == ViewMode::Details {
            self.details(ui, &mut events, &mut acts);
        } else {
            self.grid(ui, &mut events, &mut acts);
        }

        // Marquee selection
        if let Some(m) = &self.marquee {
            if let Some(p) = ctx.input(|i| i.pointer.latest_pos()) {
                let r = Rect::from_two_pos(m.start, p);
                let fg = ctx.layer_painter(egui::LayerId::new(Order::Middle, Id::new("marquee")));
                fg.rect(r, 0.0, pal.accent.gamma_multiply(0.18), Stroke::new(1.0, pal.accent));
                let mut sel = m.base.clone();
                for (path, ir) in &self.item_rects {
                    if ir.intersects(r) {
                        sel.insert(path.clone());
                    }
                }
                self.tabs[ai].sel = sel;
            }
            if !ctx.input(|i| i.pointer.primary_down()) {
                self.marquee = None;
                self.note_selection_changed();
            }
        }

        for ev in events {
            self.apply_ev(ev, &ctx);
        }
        for a in acts {
            self.act(a, &ctx);
        }
    }

    fn apply_ev(&mut self, ev: Ev, ctx: &Context) {
        let ai = self.active;
        match ev {
            Ev::ClickBg => {
                if self.rename.is_some() {
                    self.commit_rename();
                }
                let m = click_mods(ctx);
                if !(m.ctrl || m.shift) {
                    self.tabs[ai].sel.clear();
                }
                self.pending_rename = None;
            }
            Ev::Click { vpos, ctrl, shift, on_name } => {
                if self.rename.is_some() {
                    self.commit_rename();
                }
                let p = self.tabs[ai].entry(vpos).map(|e| e.path.clone());
                let was_only = p.as_ref().map(|p| self.tabs[ai].sel.len() == 1 && self.tabs[ai].sel.contains(p)).unwrap_or(false);
                self.click_item(vpos, ctrl, shift);
                if self.cfg.single_click && !ctrl && !shift {
                    if let Some(e) = self.tabs[ai].entry(vpos).cloned() {
                        self.pending_rename = None;
                        self.open_entries(&[e], false);
                        return;
                    }
                }
                if let Some(p) = p {
                    let recent = self.last_click.as_ref().map(|(lp, t)| lp == &p && t.elapsed().as_millis() < 500).unwrap_or(false);
                    // A double-click only counts when both clicks hit the same item.
                    ctx.data_mut(|d| d.insert_temp(Id::new("dbl_ok"), recent));
                    if was_only && on_name && !ctrl && !shift && !recent {
                        self.pending_rename = Some((p.clone(), Instant::now()));
                    }
                    self.last_click = Some((p, Instant::now()));
                }
            }
            Ev::Double { vpos, ctrl } => {
                if !ctx.data(|d| d.get_temp::<bool>(Id::new("dbl_ok"))).unwrap_or(false) {
                    return;
                }
                self.pending_rename = None;
                if let Some(e) = self.tabs[ai].entry(vpos).cloned() {
                    if e.is_dir && ctrl {
                        self.open_tab(Location::Folder(e.path.clone()), false);
                    } else {
                        let sel = self.tabs[ai].selected();
                        if sel.len() > 1 && sel.iter().any(|s| s.path == e.path) {
                            self.open_entries(&sel, false);
                        } else {
                            self.open_entries(&[e], false);
                        }
                    }
                }
            }
            Ev::Middle { vpos, pos } => {
                if let Some(e) = self.tabs[ai].entry(vpos).cloned() {
                    if e.is_dir {
                        self.open_tab(Location::Folder(e.path.clone()), false);
                    } else {
                        if !self.tabs[ai].sel.contains(&e.path) {
                            self.tabs[ai].select_only(&e.path);
                        }
                        let sel = self.tabs[ai].selected();
                        let all = convert::targets(&sel);
                        let mut targets: Vec<Target> = all.iter().filter(|t| t.is_format()).cloned().collect();
                        if targets.is_empty() {
                            targets = all;
                        }
                        targets.truncate(10);
                        if !targets.is_empty() {
                            self.ring = Some(Ring { center: pos, targets, entries: sel, opened: Instant::now(), hover: None, moved: false, press: None });
                        }
                    }
                }
            }
            Ev::Secondary { vpos } => {
                if let Some(e) = self.tabs[ai].entry(vpos) {
                    let p = e.path.clone();
                    if !self.tabs[ai].sel.contains(&p) {
                        self.tabs[ai].select_only(&p);
                    }
                }
            }
            Ev::Native { vpos } => {
                if let Some(e) = self.tabs[ai].entry(vpos) {
                    let p = e.path.clone();
                    if !self.tabs[ai].sel.contains(&p) {
                        self.tabs[ai].select_only(&p);
                    }
                    self.act(Act::NativeMenu, ctx);
                }
            }
            Ev::DragStart { vpos, pos } => {
                if let Some(e) = self.tabs[ai].entry(vpos).cloned() {
                    let p = e.path.clone();
                    if !self.tabs[ai].sel.contains(&p) {
                        self.tabs[ai].select_only(&p);
                    }
                    let paths = self.tabs[ai].selected_paths();
                    let entry = Some(e);
                    self.drag = Some(Drag { paths, start: pos, active: false, source_dir: self.current_dir(), entry, since: None });
                    self.pending_rename = None;
                }
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, events: &mut Vec<Ev>, acts: &mut Vec<Act>) {
        let pal = self.pal;
        let ai = self.active;
        let search = matches!(self.tabs[ai].loc, Location::Search { .. });
        let row_h = if self.cfg.compact { 22.0 } else { 28.0 };
        let header_h = 30.0;
        let mut cols: Vec<(SortCol, &str, usize, bool)> = vec![(SortCol::Name, "Name", 0, false)];
        if search {
            cols.push((SortCol::Folder, "Folder", 4, false));
        }
        cols.extend([(SortCol::Modified, "Date modified", 1, false), (SortCol::Type, "Type", 2, false), (SortCol::Size, "Size", 3, true)]);
        let widths = self.cfg.col_widths;
        let total_w: f32 = 16.0 + cols.iter().map(|c| widths[c.2]).sum::<f32>();
        let n = self.tabs[ai].view.len();
        let reset = std::mem::take(&mut self.tabs[ai].reset_scroll);
        let scroll_to = self.tabs[ai].scroll_to.take();
        let mut sa = egui::ScrollArea::both().drag_to_scroll(false).id_salt(("details", self.tabs[ai].id)).auto_shrink([false, false]);
        if reset {
            sa = sa.vertical_scroll_offset(0.0).horizontal_scroll_offset(0.0);
        }
        let mut new_widths = widths;
        let mut sort_click: Option<SortCol> = None;
        let cfg_sort = (self.cfg.sort_col, self.cfg.sort_asc);
        let show_ext = self.cfg.show_ext;
        let dragging = self.drag.as_ref().map(|d| d.active).unwrap_or(false);
        let drag_paths: Vec<PathBuf> = self.drag.as_ref().map(|d| d.paths.clone()).unwrap_or_default();
        let menu_cfg = self.cfg.clone();
        let mut drop_target: Option<PathBuf> = None;
        let mut rename_commit = false;
        let mut rename_cancel = false;
        let mut rename_next: Option<isize> = None;

        sa.show_viewport(ui, |ui, vp| {
            let content_w = total_w.max(vp.width());
            ui.set_min_size(vec2(content_w, header_h + n as f32 * row_h + 24.0));
            let origin = ui.min_rect().min;
            let clip = ui.clip_rect();
            let tabs = &self.tabs;
            let tab = &tabs[ai];
            let icons = &mut self.icons;
            let rename = &mut self.rename;
            let cut_set = &self.cut_set;
            let page_rows = ((vp.height() - header_h) / row_h).floor().max(1.0) as usize;
            if let Some(v) = scroll_to {
                let y = origin.y + header_h + v as f32 * row_h;
                let r = Rect::from_min_size(pos2(origin.x, y - header_h), vec2(10.0, row_h + header_h));
                ui.scroll_to_rect(r, None);
            }
            let first = (((vp.min.y - header_h) / row_h).floor().max(0.0)) as usize;
            let last = ((((vp.max.y - header_h) / row_h).ceil() as usize) + 1).min(n);
            let row_clip = Rect::from_min_max(pos2(clip.min.x, clip.min.y + header_h), clip.max);
            let painter = ui.painter().with_clip_rect(row_clip);
            ui.set_clip_rect(row_clip);
            let font = FontId::proportional(12.5);
            for v in first..last {
                let Some(e) = tab.entry(v) else { continue };
                let y = origin.y + header_h + v as f32 * row_h;
                let row = Rect::from_min_size(pos2(origin.x + 4.0, y), vec2(content_w - 8.0, row_h));
                let resp = ui.interact(row, Id::new(("row", tab.id, v)), Sense::click_and_drag());
                let selected = tab.sel.contains(&e.path);
                let is_drop = dragging && e.is_dir && resp.contains_pointer() && !drag_paths.contains(&e.path);
                if is_drop {
                    drop_target = Some(e.path.clone());
                }
                let bg = if is_drop {
                    Some(pal.selected_hover)
                } else if selected {
                    Some(if resp.hovered() { pal.selected_hover } else { pal.selected })
                } else if resp.hovered() {
                    Some(pal.hover)
                } else {
                    None
                };
                if let Some(c) = bg {
                    painter.rect_filled(row.shrink2(vec2(0.0, 0.5)), 4.0, c);
                }
                if tab.focus.as_ref() == Some(&e.path) && selected && tab.sel.len() > 1 {
                    painter.rect_stroke(row.shrink(0.5), 4.0, Stroke::new(1.0, pal.selected_border));
                }
                let alpha = if dragging && drag_paths.contains(&e.path) { 0.35 } else if cut_set.contains(&e.path) || e.hidden() { 0.5 } else { 1.0 };
                let mut x = origin.x + 12.0;
                for (col, _, wi, right) in &cols {
                    let w = widths[*wi];
                    let cell = Rect::from_min_size(pos2(x, y), vec2(w, row_h));
                    match col {
                        SortCol::Name => {
                            let ir = Rect::from_min_size(pos2(x + 2.0, y + (row_h - 16.0) / 2.0), vec2(16.0, 16.0));
                            if let Some(t) = icons.icon_for(e, SZ_SMALL) {
                                paint_icon(&painter, &t, ir, alpha);
                            }
                            let name_x = ir.max.x + 8.0;
                            let is_renaming = rename.as_ref().map(|r| r.path == e.path).unwrap_or(false);
                            if is_renaming {
                                let er = Rect::from_min_max(pos2(name_x - 4.0, y + 2.0), pos2(x + w - 6.0, y + row_h - 2.0));
                                let r = rename.as_mut().unwrap();
                                let (c, x2, nx) = rename_editor(ui, er, r, &pal);
                                rename_commit |= c;
                                rename_cancel |= x2;
                                if nx.is_some() {
                                    rename_next = nx;
                                }
                            } else {
                                let name = e.display_name(show_ext);
                                let tr = text_at(&painter, pos2(name_x, cell.center().y), Align2::LEFT_CENTER, name, font.clone(), pal.text.gamma_multiply(alpha.max(0.7)), w - 34.0);
                                if resp.clicked() {
                                    let on_name = resp.interact_pointer_pos().map(|p| tr.expand(2.0).contains(p)).unwrap_or(false);
                                    let m = click_mods(ui.ctx());
                                    events.push(Ev::Click { vpos: v, ctrl: m.ctrl, shift: m.shift, on_name });
                                }
                            }
                        }
                        SortCol::Folder => {
                            let parent = e.parent().display().to_string();
                            text_at(&painter, pos2(x + 4.0, cell.center().y), Align2::LEFT_CENTER, &parent, font.clone(), pal.text_dim, w - 12.0);
                        }
                        SortCol::Modified => {
                            text_at(&painter, pos2(x + 4.0, cell.center().y), Align2::LEFT_CENTER, &fmt_time(e.modified), font.clone(), pal.text_dim, w - 12.0);
                        }
                        SortCol::Type => {
                            let tn = icons.type_name(e);
                            text_at(&painter, pos2(x + 4.0, cell.center().y), Align2::LEFT_CENTER, &tn, font.clone(), pal.text_dim, w - 12.0);
                        }
                        SortCol::Size => {
                            if !e.is_dir {
                                let s = fmt_size_kb(e.size);
                                if *right {
                                    text_at(&painter, pos2(x + w - 14.0, cell.center().y), Align2::RIGHT_CENTER, &s, font.clone(), pal.text_dim, w - 12.0);
                                }
                            }
                        }
                    }
                    x += w;
                }
                self.item_rects.push((e.path.clone(), row));
                if resp.clicked() && !rename.as_ref().map(|r| r.path == e.path).unwrap_or(false) {
                    // Name column clicks are emitted above (with the on-name flag); others here.
                    let in_name = resp.interact_pointer_pos().map(|p| p.x < origin.x + 12.0 + widths[0]).unwrap_or(false);
                    if !in_name {
                        let m = click_mods(ui.ctx());
                        events.push(Ev::Click { vpos: v, ctrl: m.ctrl, shift: m.shift, on_name: false });
                    }
                }
                if resp.double_clicked() {
                    events.push(Ev::Double { vpos: v, ctrl: click_mods(ui.ctx()).ctrl });
                }
                if resp.middle_clicked() {
                    events.push(Ev::Middle { vpos: v, pos: resp.interact_pointer_pos().unwrap_or(row.center()) });
                }
                if resp.secondary_clicked() {
                    events.push(Ev::Secondary { vpos: v });
                }
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    events.push(Ev::DragStart { vpos: v, pos: resp.interact_pointer_pos().unwrap_or(row.center()) });
                }
                // Classic style, or Shift+right-click, goes straight to the full Windows menu.
                let shift_click = click_mods(ui.ctx()).shift;
                if menu_cfg.menu_style == MenuStyle::Classic || shift_click {
                    if resp.secondary_clicked() {
                        events.push(Ev::Native { vpos: v });
                    }
                } else {
                    resp.context_menu(|ui| {
                        let mut sel = tab.selected();
                        if !sel.iter().any(|s| s.path == e.path) {
                            sel = vec![e.clone()];
                        }
                        item_menu(ui, &sel, &pal, &menu_cfg, icons, acts);
                    });
                }
            }
            // Sticky header
            ui.set_clip_rect(clip);
            let hy = origin.y + vp.min.y;
            let hr = Rect::from_min_size(pos2(origin.x, hy), vec2(content_w, header_h));
            let hp = ui.painter().with_clip_rect(clip);
            hp.rect_filled(hr, 0.0, pal.content);
            let mut x = origin.x + 12.0;
            for (col, label, wi, right) in &cols {
                let w = new_widths[*wi];
                let cell = Rect::from_min_size(pos2(x, hy), vec2(w, header_h));
                let r = ui.interact(cell.shrink2(vec2(3.0, 0.0)), Id::new(("hdr", *wi)), Sense::click());
                if r.hovered() {
                    hp.rect_filled(cell.shrink2(vec2(1.0, 3.0)), 4.0, hover_fill(&pal));
                }
                let tx = if *right { pos2(cell.max.x - 14.0, cell.center().y) } else { pos2(cell.min.x + 4.0, cell.center().y) };
                text_at(&hp, tx, if *right { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER }, label, FontId::proportional(12.0), pal.text_dim, w - 16.0);
                if cfg_sort.0 == *col {
                    hp.text(pos2(cell.center().x, hy + 5.0), Align2::CENTER_CENTER, if cfg_sort.1 { g::CHEVRON_U } else { g::CHEVRON_D }, icon_id(7.0), pal.text_dim);
                }
                if r.clicked() {
                    sort_click = Some(*col);
                }
                // resize grip
                let grip = Rect::from_center_size(pos2(cell.max.x, cell.center().y), vec2(8.0, header_h));
                let gr = ui.interact(grip, Id::new(("grip", *wi)), Sense::drag());
                hp.vline(cell.max.x, cell.y_range().shrink(7.0), Stroke::new(1.0, pal.separator));
                if gr.hovered() || gr.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn);
                }
                if gr.dragged() {
                    new_widths[*wi] = (new_widths[*wi] + gr.drag_delta().x).clamp(50.0, 1200.0);
                }
                x += w;
            }
            hp.hline(hr.x_range(), hr.max.y - 0.5, Stroke::new(1.0, pal.separator));
            let _ = page_rows;
            ui.data_mut(|d| d.insert_temp(Id::new("page_rows"), page_rows));
        });
        if new_widths != self.cfg.col_widths {
            self.cfg.col_widths = new_widths;
            self.mark_cfg();
        }
        if let Some(c) = sort_click {
            acts.push(Act::SetSort(c));
        }
        if let Some(pr) = ui.data(|d| d.get_temp::<usize>(Id::new("page_rows"))) {
            self.tabs[ai].page_rows = pr;
        }
        self.tabs[ai].grid_cols = 1;
        if drop_target.is_some() {
            self.drop_target = drop_target;
        }
        self.finish_rename(rename_commit, rename_cancel, rename_next);
    }

    fn finish_rename(&mut self, commit: bool, cancel: bool, next: Option<isize>) {
        if cancel {
            self.rename = None;
        } else if commit || next.is_some() {
            let path = self.rename.as_ref().map(|r| r.path.clone());
            if self.commit_rename() {
                if let (Some(d), Some(p)) = (next, path) {
                    // Tab / Shift+Tab: rename the next item, like Explorer.
                    let ai = self.active;
                    let t = &self.tabs[ai];
                    let v = t.select_after_load.as_ref().and_then(|s| t.vpos_of(s)).or_else(|| t.vpos_of(&p)).unwrap_or(0) as isize;
                    if let Some(e) = t.entry((v + d).max(0) as usize).cloned() {
                        self.tabs[ai].select_only(&e.path);
                        self.rename = Some(self.make_rename(&e));
                    }
                }
            }
        }
    }

    fn grid(&mut self, ui: &mut Ui, events: &mut Vec<Ev>, acts: &mut Vec<Act>) {
        let pal = self.pal;
        let ai = self.active;
        let mode = self.cfg.view_mode;
        let small = mode == ViewMode::List;
        let icon_px = mode.icon_px();
        let (cell_w, cell_h) = match mode {
            ViewMode::List => (250.0, if self.cfg.compact { 24.0 } else { 28.0 }),
            ViewMode::MediumIcons => (100.0, 104.0),
            ViewMode::LargeIcons => (136.0, 152.0),
            _ => (232.0, 254.0),
        };
        let size_class = match mode {
            ViewMode::List => SZ_SMALL,
            ViewMode::MediumIcons => {
                if ui.ctx().pixels_per_point() > 1.0 {
                    SZ_JUMBO
                } else {
                    SZ_XL
                }
            }
            _ => SZ_JUMBO,
        };
        let thumb_px = (icon_px * ui.ctx().pixels_per_point()).ceil() as u16;
        self.grid_thumb_px = thumb_px;
        let avail_w = ui.available_width() - 16.0;
        let cols = ((avail_w / cell_w).floor() as usize).max(1);
        let n = self.tabs[ai].view.len();
        let rows = n.div_ceil(cols);
        let reset = std::mem::take(&mut self.tabs[ai].reset_scroll);
        let scroll_to = self.tabs[ai].scroll_to.take();
        let mut sa = egui::ScrollArea::vertical().drag_to_scroll(false).id_salt(("grid", self.tabs[ai].id, mode as u8)).auto_shrink([false, false]);
        if reset {
            sa = sa.vertical_scroll_offset(0.0);
        }
        let show_ext = self.cfg.show_ext;
        let show_thumbs = self.cfg.show_thumbnails;
        let dragging = self.drag.as_ref().map(|d| d.active).unwrap_or(false);
        let drag_paths: Vec<PathBuf> = self.drag.as_ref().map(|d| d.paths.clone()).unwrap_or_default();
        let menu_cfg = self.cfg.clone();
        let mut drop_target = None;
        let (mut rc, mut rx, mut rn) = (false, false, None);
        let mut page_rows = 1;
        sa.show_viewport(ui, |ui, vp| {
            ui.set_min_size(vec2(avail_w, rows as f32 * cell_h + 24.0));
            let origin = ui.min_rect().min + vec2(8.0, 6.0);
            page_rows = ((vp.height() / cell_h).floor() as usize).max(1);
            if let Some(v) = scroll_to {
                let r = Rect::from_min_size(origin + vec2(0.0, (v / cols) as f32 * cell_h), vec2(cell_w, cell_h));
                ui.scroll_to_rect(r, None);
            }
            let tabs = &self.tabs;
            let tab = &tabs[ai];
            let icons = &mut self.icons;
            let rename = &mut self.rename;
            let cut_set = &self.cut_set;
            let painter = ui.painter().clone();
            let first_row = ((vp.min.y - 6.0) / cell_h).floor().max(0.0) as usize;
            let last_row = (((vp.max.y / cell_h).ceil() as usize) + 1).min(rows);
            for r in first_row..last_row {
                for c in 0..cols {
                    let v = r * cols + c;
                    let Some(e) = tab.entry(v) else { break };
                    let cell = Rect::from_min_size(origin + vec2(c as f32 * cell_w, r as f32 * cell_h), vec2(cell_w, cell_h)).shrink(2.0);
                    let resp = ui.interact(cell, Id::new(("cell", tab.id, v)), Sense::click_and_drag());
                    let selected = tab.sel.contains(&e.path);
                    let is_drop = dragging && e.is_dir && resp.contains_pointer() && !drag_paths.contains(&e.path);
                    if is_drop {
                        drop_target = Some(e.path.clone());
                    }
                    let bg = if is_drop {
                        Some(pal.selected_hover)
                    } else if selected {
                        Some(if resp.hovered() { pal.selected_hover } else { pal.selected })
                    } else if resp.hovered() {
                        Some(pal.hover)
                    } else {
                        None
                    };
                    if let Some(col) = bg {
                        painter.rect_filled(cell, 4.0, col);
                    }
                    if is_drop {
                        painter.rect_stroke(cell, 4.0, Stroke::new(1.5, pal.accent));
                    }
                    let alpha = if dragging && drag_paths.contains(&e.path) { 0.35 } else if cut_set.contains(&e.path) || e.hidden() { 0.5 } else { 1.0 };
                    let is_renaming = rename.as_ref().map(|r| r.path == e.path).unwrap_or(false);
                    let mut name_rect = Rect::NOTHING;
                    if small {
                        let ir = Rect::from_min_size(pos2(cell.min.x + 6.0, cell.center().y - 8.0), vec2(16.0, 16.0));
                        if let Some(t) = icons.icon_for(e, SZ_SMALL) {
                            paint_icon(&painter, &t, ir, alpha);
                        }
                        let tr = Rect::from_min_max(pos2(ir.max.x + 8.0, cell.min.y + 2.0), pos2(cell.max.x - 4.0, cell.max.y - 2.0));
                        if is_renaming {
                            let (a, b, cn) = rename_editor(ui, tr, rename.as_mut().unwrap(), &pal);
                            rc |= a;
                            rx |= b;
                            if cn.is_some() {
                                rn = cn;
                            }
                        } else {
                            name_rect = text_at(&painter, tr.left_center(), Align2::LEFT_CENTER, e.display_name(show_ext), FontId::proportional(12.5), pal.text, tr.width());
                        }
                    } else {
                        let ir = Rect::from_center_size(pos2(cell.center().x, cell.min.y + 6.0 + icon_px / 2.0), vec2(icon_px, icon_px));
                        let mut drew = false;
                        if show_thumbs && !e.is_dir && IconCache::has_thumbnail(&e.ext) {
                            let k = IconKey::Thumb(e.path.clone(), thumb_px);
                            if let Some(t) = icons.get(&k) {
                                let sz = t.size_vec2();
                                let s = (icon_px / sz.x).min(icon_px / sz.y);
                                let rr = Rect::from_center_size(ir.center(), sz * s);
                                painter.image(t.id(), rr, UV, Color32::WHITE.gamma_multiply(alpha));
                                if !e.ext.is_empty() && preview::is_image(e) {
                                    painter.rect_stroke(rr, 0.0, Stroke::new(1.0, pal.separator));
                                }
                                drew = true;
                            }
                        }
                        if !drew {
                            if let Some(t) = icons.icon_for(e, size_class) {
                                paint_icon(&painter, &t, ir, alpha);
                            }
                        }
                        let tr = Rect::from_min_max(pos2(cell.min.x + 4.0, ir.max.y + 4.0), pos2(cell.max.x - 4.0, cell.max.y - 2.0));
                        if is_renaming {
                            let er = Rect::from_min_size(tr.min, vec2(tr.width(), 24.0));
                            let (a, b, cn) = rename_editor(ui, er, rename.as_mut().unwrap(), &pal);
                            rc |= a;
                            rx |= b;
                            if cn.is_some() {
                                rn = cn;
                            }
                        } else {
                            let mut job = LayoutJob::simple(e.display_name(show_ext).to_string(), FontId::proportional(12.5), pal.text, tr.width());
                            job.wrap = TextWrapping { max_width: tr.width(), max_rows: if selected { 4 } else { 2 }, break_anywhere: true, overflow_character: Some('…') };
                            job.halign = Align::Center;
                            let galley = painter.layout_job(job);
                            let gs = galley.size();
                            painter.galley(pos2(tr.center().x, tr.min.y), galley, pal.text);
                            name_rect = Rect::from_min_size(pos2(tr.center().x - gs.x / 2.0, tr.min.y), gs);
                        }
                    }
                    self.item_rects.push((e.path.clone(), cell));
                    if resp.clicked() && !is_renaming {
                        let m = click_mods(ui.ctx());
                        let on_name = resp.interact_pointer_pos().map(|p| name_rect.expand(2.0).contains(p)).unwrap_or(false);
                        events.push(Ev::Click { vpos: v, ctrl: m.ctrl, shift: m.shift, on_name });
                    }
                    if resp.double_clicked() {
                        events.push(Ev::Double { vpos: v, ctrl: click_mods(ui.ctx()).ctrl });
                    }
                    if resp.middle_clicked() {
                        events.push(Ev::Middle { vpos: v, pos: resp.interact_pointer_pos().unwrap_or(cell.center()) });
                    }
                    if resp.secondary_clicked() {
                        events.push(Ev::Secondary { vpos: v });
                    }
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        events.push(Ev::DragStart { vpos: v, pos: resp.interact_pointer_pos().unwrap_or(cell.center()) });
                    }
                    let resp = if !small && !e.is_dir && !dragging && !ui.input(|i| i.pointer.any_down()) {
                        resp.on_hover_text_at_pointer(format!("{}\nType: {}\nSize: {}\nDate modified: {}", e.name, icons.type_name(e), fmt_size(e.size), fmt_time(e.modified)))
                    } else {
                        resp
                    };
                    // Classic style, or Shift+right-click, goes straight to the full Windows menu.
                    let shift_click = click_mods(ui.ctx()).shift;
                    if menu_cfg.menu_style == MenuStyle::Classic || shift_click {
                        if resp.secondary_clicked() {
                            events.push(Ev::Native { vpos: v });
                        }
                    } else {
                        resp.context_menu(|ui| {
                            let mut sel = tab.selected();
                            if !sel.iter().any(|s| s.path == e.path) {
                                sel = vec![e.clone()];
                            }
                            item_menu(ui, &sel, &pal, &menu_cfg, icons, acts);
                        });
                    }
                }
            }
        });
        self.tabs[ai].grid_cols = cols;
        self.tabs[ai].page_rows = page_rows;
        if drop_target.is_some() {
            self.drop_target = drop_target;
        }
        self.finish_rename(rc, rx, rn);
    }

    // -------------------------------------------------------------- drag & drop

    fn handle_drag(&mut self, ctx: &Context) {
        let pal = self.pal;
        let Some(d) = &mut self.drag else { return };
        let pos = ctx.input(|i| i.pointer.latest_pos());
        let down = ctx.input(|i| i.pointer.primary_down());
        if !d.active {
            if let Some(p) = pos {
                if p.distance(d.start) > 6.0 {
                    d.active = true;
                    d.since = Some(std::time::Instant::now());
                }
            }
        }
        if !d.active {
            if !down {
                self.drag = None;
            }
            return;
        }
        let screen = ctx.screen_rect().shrink(3.0);
        let outside = pos.map(|p| !screen.contains(p)).unwrap_or(true);
        if outside && shell::left_button_down() {
            // Hand over to the OS drag loop (drop into other apps, the desktop, Explorer...).
            let paths = d.paths.clone();
            self.drag = None;
            let _ = shell::drag_out(&paths);
            let a = self.active;
            self.tabs[a].dirty.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let ctrl = ctx.input(|i| i.modifiers.ctrl);
        if !down {
            let paths = d.paths.clone();
            self.drag = None;
            if let Some(pid) = self.drop_project {
                self.act(Act::ProjectAdd(pid, paths), ctx);
            } else if let Some(t) = self.drop_target.clone() {
                self.drop_files(paths, t, ctrl);
            }
            return;
        }
        // Ghost: a translucent picture of what is being carried, with a count badge
        // and a hint of what dropping will do, like Windows Explorer.
        if let Some(p) = pos {
            let n = d.paths.len();
            let target = self.drop_target.clone();
            let to_project = self.drop_project.and_then(|id| self.cfg.projects.iter().find(|p| p.id == id).map(|p| p.name.clone()));
            let t = d.since.map(|s| (s.elapsed().as_secs_f32() / 0.14).min(1.0)).unwrap_or(1.0);
            let ease = 1.0 - (1.0 - t) * (1.0 - t);
            if t < 1.0 {
                ctx.request_repaint();
            }
            let entry = d.entry.clone();
            let what = if n == 1 { util::file_name(&d.paths[0]) } else { format!("{} items", n) };
            let action = match to_project {
                Some(name) => Some(("Add to", name)),
                None => target.as_ref().filter(|t| d.source_dir.as_ref() != Some(*t)).map(|t| {
                    let same = d.paths[0].components().next() == t.components().next();
                    (if ctrl || !same { "Copy to" } else { "Move to" }, folder_title(t))
                }),
            };
            let thumb_px = self.grid_thumb_px;
            let (tex, is_thumb) = match &entry {
                Some(e) if !e.is_dir && crate::icons::IconCache::has_thumbnail(&e.ext) => match self.icons.get(&crate::icons::IconKey::Thumb(e.path.clone(), thumb_px)) {
                    Some(t) => (Some(t), true),
                    None => (self.icons.icon_for(e, SZ_JUMBO), false),
                },
                Some(e) => (self.icons.icon_for(e, SZ_JUMBO), false),
                None => (None, false),
            };
            let size = 72.0 * (0.85 + 0.15 * ease);
            let alpha = 0.85 * ease;
            egui::Area::new(Id::new("dragghost")).order(Order::Tooltip).fixed_pos(p + vec2(-size * 0.5, 10.0)).interactable(false).show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(size.max(180.0), size + 34.0), Sense::hover());
                let painter = ui.painter();
                let ir = Rect::from_min_size(r.min, vec2(size, size));
                // Stacked cards behind the picture when carrying several items.
                if n > 1 {
                    for k in (1..n.min(3)).rev() {
                        let off = vec2(5.0, -5.0) * k as f32;
                        painter.rect_filled(ir.shrink(6.0).translate(off), 6.0, pal.popup.gamma_multiply(alpha));
                        painter.rect_stroke(ir.shrink(6.0).translate(off), 6.0, Stroke::new(1.0, pal.control_border.gamma_multiply(alpha)));
                    }
                }
                if let Some(tex) = &tex {
                    let sz = tex.size_vec2();
                    let s = (ir.width() / sz.x).min(ir.height() / sz.y);
                    let rr = Rect::from_center_size(ir.center(), sz * s);
                    if is_thumb {
                        painter.rect_filled(rr.expand(2.0), 3.0, Color32::from_black_alpha((90.0 * ease) as u8));
                    }
                    painter.image(tex.id(), rr, UV, Color32::WHITE.gamma_multiply(alpha));
                }
                if n > 1 {
                    let c = ir.right_top() + vec2(-6.0, 8.0);
                    let label = n.to_string();
                    let w = 10.0 + 7.0 * label.len() as f32;
                    painter.rect_filled(Rect::from_center_size(c, vec2(w.max(20.0), 20.0)), 10.0, pal.accent);
                    painter.text(c, Align2::CENTER_CENTER, label, FontId::proportional(11.5), pal.accent_text);
                }
                // Hint pill under the picture.
                let galley_text = match &action {
                    Some((verb, dest)) => format!("{} {}", verb, dest),
                    None => what.clone(),
                };
                let font = FontId::proportional(12.0);
                let g = painter.layout_no_wrap(galley_text, font, pal.text);
                let pill = Rect::from_min_size(pos2(ir.min.x, ir.max.y + 4.0), g.size() + vec2(action.is_some() as i32 as f32 * 16.0 + 16.0, 8.0));
                painter.rect_filled(pill, 5.0, pal.popup.gamma_multiply(ease));
                painter.rect_stroke(pill, 5.0, Stroke::new(1.0, pal.control_border.gamma_multiply(ease)));
                let mut x = pill.min.x + 8.0;
                if action.is_some() {
                    painter.text(pos2(x, pill.center().y), Align2::LEFT_CENTER, "→", FontId::proportional(12.0), pal.accent);
                    x += 16.0;
                }
                painter.galley(pos2(x, pill.center().y - g.size().y / 2.0), g, pal.text);
            });
        }
    }

    fn handle_external_drop(&mut self, ctx: &Context) {
        let files: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if files.is_empty() {
            return;
        }
        if self.drop_target.is_none() {
            if let Location::Project(id) = self.tabs[self.active].loc.clone() {
                self.act(Act::ProjectAdd(id, files), ctx);
                return;
            }
        }
        let dest = self.drop_target.clone().or_else(|| self.current_dir());
        if let Some(d) = dest {
            let ctrl = ctx.input(|i| i.modifiers.ctrl);
            self.drop_files(files, d, ctrl);
        }
    }

    // -------------------------------------------------------------- format ring

    fn draw_ring(&mut self, ctx: &Context) {
        if self.ring.is_none() {
            return;
        }
        let pal = self.pal;
        let Some(ring) = &mut self.ring else { return };
        let screen = ctx.screen_rect();
        let n = ring.targets.len();
        let (inner, outer) = (48.0, if n > 6 { 140.0 } else { 124.0 });
        let c = pos2(ring.center.x.clamp(screen.min.x + outer + 8.0, screen.max.x - outer - 8.0), ring.center.y.clamp(screen.min.y + outer + 8.0, screen.max.y - outer - 8.0));
        ring.center = c;
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let mut chosen: Option<usize> = None;
        let mut close = false;
        ring.hover = None;
        if let Some(p) = pointer {
            let d = p - c;
            let dist = d.length();
            if dist > 14.0 {
                ring.moved = true;
            }
            ring.hover = ring_slice(p, c, inner, outer, n);
        }
        // A slice is chosen only by a deliberate click: pressed and released on the same
        // slice, without dragging, and not in the first moments after the ring appears.
        // Otherwise starting to drag a file under the ring would convert it.
        // egui forgets the press position on the frame the click is reported, so remember it.
        let (pressed_at, dragged) = ctx.input(|i| (if i.pointer.primary_pressed() { i.pointer.interact_pos() } else { None }, i.pointer.is_decidedly_dragging()));
        if let Some(o) = pressed_at {
            ring.press = Some(ring_slice(o, c, inner, outer, n));
        }
        let press_slice = ring.press.flatten();
        let settled = ring.opened.elapsed().as_millis() > 250;
        if self.drag.as_ref().map(|d| d.active).unwrap_or(false) {
            self.ring = None;
            return;
        }
        let (mid_rel, prim_click, any_press) = ctx.input(|i| (i.pointer.button_released(egui::PointerButton::Middle), i.pointer.primary_clicked(), i.pointer.any_pressed()));
        if mid_rel && ring.moved && ring.opened.elapsed().as_millis() > 250 && !dragged {
            match ring.hover {
                Some(h) if press_slice.is_none() || press_slice == Some(h) => chosen = Some(h),
                Some(_) => {}
                None => close = true,
            }
        }
        if prim_click {
            ring.press = None;
            match ring.hover {
                Some(h) if settled && !dragged && press_slice == Some(h) => chosen = Some(h),
                Some(_) => {}
                None => close = true,
            }
        } else if any_press && ring.hover.is_none() && !ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle)) {
            close = true;
        }
        let first = ring.entries.first().cloned();
        let hover = ring.hover;
        let targets = ring.targets.clone();
        let icon = first.as_ref().and_then(|e| self.icons.icon_for(e, SZ_XL));
        egui::Area::new(Id::new("ring")).order(Order::Foreground).fixed_pos(screen.min).interactable(true).show(ctx, |ui| {
            let (_, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            let _ = resp;
            let p = ui.painter();
            p.circle_filled(c, outer + 10.0, Color32::from_black_alpha(if pal.dark { 60 } else { 25 }));
            let step = std::f32::consts::TAU / n as f32;
            for (i, t) in targets.iter().enumerate() {
                let a0 = -std::f32::consts::FRAC_PI_2 + i as f32 * step - step / 2.0 + 0.012;
                let a1 = a0 + step - 0.024;
                let hovered = hover == Some(i);
                let fill = if t.missing.is_some() {
                    pal.popup.gamma_multiply(0.85)
                } else if hovered {
                    pal.accent
                } else {
                    pal.popup
                };
                let ro = if hovered { outer + 6.0 } else { outer };
                let segs = 10;
                for s in 0..segs {
                    let b0 = a0 + (a1 - a0) * s as f32 / segs as f32;
                    let b1 = a0 + (a1 - a0) * (s + 1) as f32 / segs as f32;
                    let pts = vec![
                        c + vec2(b0.cos(), b0.sin()) * inner,
                        c + vec2(b0.cos(), b0.sin()) * ro,
                        c + vec2(b1.cos(), b1.sin()) * ro,
                        c + vec2(b1.cos(), b1.sin()) * inner,
                    ];
                    p.add(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
                }
                let am = (a0 + a1) / 2.0;
                let lp = c + vec2(am.cos(), am.sin()) * ((inner + ro) / 2.0);
                let col = if hovered && t.missing.is_none() { pal.accent_text } else if t.missing.is_some() { pal.text_dim.gamma_multiply(0.6) } else { pal.text };
                let label = t.label.split(' ').next().unwrap_or(t.label);
                p.text(lp, Align2::CENTER_CENTER, label, FontId::proportional(if label.len() > 5 { 11.5 } else { 13.0 }), col);
            }
            p.circle(c, inner - 6.0, pal.popup, Stroke::new(1.0, pal.control_border));
            if let Some(t) = &icon {
                paint_icon(p, t, Rect::from_center_size(c - vec2(0.0, 7.0), vec2(30.0, 30.0)), 1.0);
            }
            p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Convert", FontId::proportional(10.0), pal.text_dim);
            if let Some(h) = hover {
                let t = &targets[h];
                let msg = t.missing.unwrap_or(match t.label {
                    "Compress to ZIP" => "Compress to a .zip archive",
                    _ => "Click to convert",
                });
                let what = format!("{} → {}", first.as_ref().map(|e| e.name.clone()).unwrap_or_default(), t.label);
                let tr = Rect::from_center_size(c + vec2(0.0, outer + 36.0), vec2(320.0, 40.0));
                p.rect_filled(tr, 8.0, pal.popup);
                p.text(tr.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, what, FontId::proportional(12.0), pal.text);
                p.text(tr.center() + vec2(0.0, 9.0), Align2::CENTER_CENTER, msg, FontId::proportional(11.0), pal.text_dim);
            }
        });
        if let Some(h) = chosen {
            let ring = self.ring.take().unwrap();
            let t = ring.targets[h].clone();
            self.start_convert(ring.entries, t);
        } else if close {
            self.ring = None;
        }
    }

    // -------------------------------------------------------------- DirectLook overlay

    fn draw_look(&mut self, ctx: &Context) {
        let pal = self.pal;
        if self.look.is_none() {
            return;
        }
        let screen = ctx.screen_rect();
        let mut close = false;
        let mut open_it = false;
        egui::Area::new(Id::new("directlook")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (_, bg) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, pal.overlay);
            let m = vec2((screen.width() * 0.05).max(20.0), (screen.height() * 0.05).max(20.0));
            let panel = screen.shrink2(m);
            if bg.clicked() {
                if let Some(p) = bg.interact_pointer_pos() {
                    if !panel.contains(p) {
                        close = true;
                    }
                }
            }
            let shadow = egui::epaint::Shadow { offset: vec2(0.0, 12.0), blur: 40.0, spread: 0.0, color: Color32::from_black_alpha(90) };
            ui.painter().add(shadow.as_shape(panel, 10.0));
            ui.painter().rect(panel, 10.0, pal.popup, Stroke::new(1.0, pal.control_border));
            let head = Rect::from_min_size(panel.min, vec2(panel.width(), 52.0));
            let body = Rect::from_min_max(pos2(panel.min.x + 1.0, head.max.y), panel.max - vec2(1.0, 1.0));
            ui.painter().hline(head.x_range(), head.max.y, Stroke::new(1.0, pal.separator));
            let look = self.look.as_mut().unwrap();
            // Close button
            let cr = Rect::from_center_size(pos2(head.max.x - 26.0, head.center().y), vec2(36.0, 32.0));
            let cresp = ui.interact(cr, Id::new("look_close"), Sense::click());
            if cresp.hovered() {
                ui.painter().rect_filled(cr, 6.0, hover_fill(&pal));
            }
            ui.painter().text(cr.center(), Align2::CENTER_CENTER, g::CLOSE, icon_id(12.0), pal.text);
            if cresp.clicked() {
                close = true;
            }
            if let Some(cmp) = &mut look.compare {
                let ca = self.previewer.get(&cmp.a.path);
                let cb = self.previewer.get(&cmp.b.path);
                ui.painter().text(head.min + vec2(18.0, 26.0), Align2::LEFT_CENTER, g::COMPARE, icon_id(16.0), pal.accent);
                let video = cmp.is_video();
                let (title, hint) = if video {
                    ("Compare videos", "Tab switches mode  ·  K plays/pauses both  ·  ← → jump 5 s")
                } else {
                    ("Compare images", "Tab switches mode  ·  scroll to zoom  ·  drag to pan (synced)")
                };
                text_at(ui.painter(), head.min + vec2(46.0, 18.0), Align2::LEFT_CENTER, title, FontId::proportional(14.0), pal.text, 300.0);
                text_at(ui.painter(), head.min + vec2(46.0, 37.0), Align2::LEFT_CENTER, hint, FontId::proportional(11.5), pal.text_dim, 420.0);
                // Mode switch
                let all_modes = [(CompareMode::SideBySide, g::COMPARE, "Side by side"), (CompareMode::Slider, g::SLIDER, "Slider"), (CompareMode::Difference, g::DIFF, "Difference")];
                let modes = if video { &all_modes[..2] } else { &all_modes[..] };
                let mut x = cr.min.x - 12.0;
                for (md, gph, label) in modes.iter().rev() {
                    let job = gl(gph, label, &pal);
                    let w = ui.fonts(|f| f.layout_job(job.clone()).size().x) + 24.0;
                    let r = Rect::from_min_size(pos2(x - w, head.center().y - 15.0), vec2(w, 30.0));
                    let resp = ui.put(r, egui::Button::new(job).selected(cmp.mode == *md));
                    if resp.clicked() {
                        cmp.mode = *md;
                    }
                    x -= w + 4.0;
                }
                if video {
                    preview::show_video_compare(ui, body, cmp, &pal);
                } else {
                    preview::show_compare(ui, body.shrink2(vec2(0.0, 0.0)), cmp, &ca, &cb, &pal);
                }
            } else {
                let s = &mut look.session;
                let content = self.previewer.get(&s.entry.path);
                if let Some(t) = self.icons.icon_for(&s.entry, SZ_XL) {
                    paint_icon(ui.painter(), &t, Rect::from_min_size(head.min + vec2(14.0, 10.0), vec2(32.0, 32.0)), 1.0);
                }
                let info = preview::info_line(&s.entry, &content, &mut self.icons, s);
                let maxw = head.width() - 260.0;
                text_at(ui.painter(), head.min + vec2(56.0, 18.0), Align2::LEFT_CENTER, &s.entry.name, FontId::proportional(14.0), pal.text, maxw);
                text_at(ui.painter(), head.min + vec2(56.0, 37.0), Align2::LEFT_CENTER, &info, FontId::proportional(11.5), pal.text_dim, maxw);
                let or = Rect::from_min_size(pos2(cr.min.x - 110.0, head.center().y - 15.0), vec2(100.0, 30.0));
                if ui.put(or, egui::Button::new(gl(g::OPEN, "Open", &pal))).on_hover_text("Open with the default app (Enter)").clicked() {
                    open_it = true;
                }
                let mut c = preview::Ctx { pal: &self.pal, icons: &mut self.icons, compact: false };
                let painter = ui.painter_at(body);
                painter.rect_filled(body, egui::Rounding { sw: 10.0, se: 10.0, ..Default::default() }, pal.content);
                preview::show_body(ui, body.shrink(1.0), s, &content, &mut c, true);
                if s.close_requested {
                    s.close_requested = false;
                    if self.cfg.look_click_closes {
                        close = true;
                    }
                }
            }
            // Hold-to-peek hint
            if !look.sticky {
                let hint = "Release Space to close  ·  tap Space to keep open";
                let hr = Rect::from_center_size(pos2(panel.center().x, panel.max.y + m.y / 2.0), vec2(360.0, 22.0));
                ui.painter().text(hr.center(), Align2::CENTER_CENTER, hint, FontId::proportional(11.5), Color32::from_white_alpha(200));
            }
        });
        if open_it {
            if let Some(l) = self.look.take() {
                self.open_entries(&[l.session.entry], false);
            }
        } else if close {
            self.look = None;
        }
        if self.look.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    // -------------------------------------------------------------- dialogs

    fn draw_dialogs(&mut self, ctx: &Context) {
        let pal = self.pal;
        let Some(dlg) = self.dialog.take() else { return };
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("dlg_dim")).order(Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            let (_, _r) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(70));
        });
        let mut keep = true;
        let mut next: Option<Dialog> = None;
        let mut acts: Vec<Act> = Vec::new();
        match dlg {
            Dialog::Update => {
                use crate::update::State;
                let st = self.updater.get();
                let mut close = false;
                let title = match &st {
                    State::Available(r) | State::Downloading(r) | State::Ready(r) => format!("Blink {} is available", r.version),
                    State::Failed(_) => "Update failed".to_string(),
                    _ => "Updates".to_string(),
                };
                egui::Window::new(title).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).order(Order::Foreground).show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.label(egui::RichText::new(format!("You have version {}.", crate::update::current_version())).color(pal.text_dim));
                    ui.add_space(6.0);
                    match &st {
                        State::Available(r) | State::Downloading(r) | State::Ready(r) => {
                            if !r.notes.is_empty() {
                                ui.label(egui::RichText::new("What's new").strong());
                                egui::ScrollArea::vertical().max_height(220.0).drag_to_scroll(false).show(ui, |ui| {
                                    ui.label(&r.notes);
                                });
                                ui.add_space(6.0);
                            }
                        }
                        State::Failed(e) => {
                            ui.label(e);
                        }
                        _ => {}
                    }
                    ui.add_space(8.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        let primary = |t: &str| egui::Button::new(egui::RichText::new(t).color(pal.accent_text)).fill(pal.accent).min_size(vec2(120.0, 30.0));
                        match &st {
                            State::Available(r) => {
                                if ui.add(primary("Update now")).clicked() {
                                    self.updater.install(ctx, r.clone());
                                }
                                if ui.add(egui::Button::new("Later").min_size(vec2(90.0, 30.0))).clicked() {
                                    close = true;
                                }
                            }
                            State::Downloading(_) => {
                                ui.add(egui::Spinner::new());
                                ui.label("Downloading…");
                                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                            }
                            State::Ready(_) => {
                                if ui.add(primary("Restart now")).clicked() {
                                    acts.push(Act::RestartForUpdate);
                                    close = true;
                                }
                                if ui.add(egui::Button::new("Later").min_size(vec2(90.0, 30.0))).clicked() {
                                    close = true;
                                }
                            }
                            _ => {
                                if ui.add(primary("Open download page")).clicked() {
                                    let _ = shell::open(Path::new(&crate::update::releases_page()));
                                    close = true;
                                }
                                if ui.add(egui::Button::new("Close").min_size(vec2(90.0, 30.0))).clicked() {
                                    close = true;
                                }
                            }
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
                if !close {
                    next = Some(Dialog::Update);
                }
            }
            Dialog::ProjectName { id, mut name, items, mut focus } => {
                let mut done: Option<bool> = None;
                let title = if id.is_some() { "Rename project" } else { "New project" };
                egui::Window::new(title).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).order(Order::Foreground).show(ctx, |ui| {
                    ui.set_width(380.0);
                    if id.is_none() {
                        let what = match items.len() {
                            0 => "Group folders and files from anywhere. Add to it later by dragging items onto it in the sidebar, or from the right-click menu.".to_string(),
                            1 => format!("Starts with {}. Add more later by dragging items onto it in the sidebar.", util::file_name(&items[0])),
                            n => format!("Starts with {} items. Add more later by dragging items onto it in the sidebar.", n),
                        };
                        ui.label(egui::RichText::new(what).color(pal.text_dim));
                        ui.add_space(8.0);
                    }
                    let te = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY).hint_text("Project name"));
                    if focus {
                        te.request_focus();
                        focus = false;
                    }
                    if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        done = Some(true);
                    }
                    ui.add_space(12.0);
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 30.0))).clicked() {
                            done = Some(false);
                        }
                        let ok = if id.is_some() { "Rename" } else { "Create" };
                        if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(egui::RichText::new(ok).color(pal.accent_text)).fill(pal.accent).min_size(vec2(90.0, 30.0))).clicked() {
                            done = Some(true);
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = Some(false);
                    }
                });
                match done {
                    Some(true) if !name.trim().is_empty() => {
                        let name = name.trim().to_string();
                        match id {
                            Some(id) => {
                                if let Some(p) = self.cfg.projects.iter_mut().find(|p| p.id == id) {
                                    p.name = name.clone();
                                }
                                for t in self.tabs.iter_mut() {
                                    if t.loc == Location::Project(id) {
                                        t.title = name.clone();
                                    }
                                }
                            }
                            None => {
                                let nid = self.cfg.projects.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                                let mut uniq: Vec<PathBuf> = Vec::new();
                                for it in items {
                                    if !uniq.contains(&it) {
                                        uniq.push(it);
                                    }
                                }
                                self.cfg.projects.push(crate::config::Project { id: nid, name, items: uniq });
                                acts.push(Act::OpenProject(nid, false));
                            }
                        }
                        self.mark_cfg();
                    }
                    Some(_) => {}
                    None => next = Some(Dialog::ProjectName { id, name, items, focus }),
                }
            }
            Dialog::Message(title, msg) => {
                egui::Window::new(title.clone()).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).order(Order::Foreground).show(ctx, |ui| {
                    ui.set_max_width(440.0);
                    ui.add_space(4.0);
                    ui.label(msg.clone());
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new("OK").min_size(vec2(90.0, 30.0)).fill(pal.accent)).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape)) {
                            keep = false;
                        }
                    });
                });
                if keep {
                    next = Some(Dialog::Message(title, msg));
                }
            }
            Dialog::ConfirmDefault => {
                egui::Window::new("Make Blink the default file explorer?").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).order(Order::Foreground).show(ctx, |ui| {
                    ui.set_max_width(460.0);
                    ui.label("Folders, drives and Win+E will open in Blink for your user account. No admin rights are needed, and you can switch back to Windows Explorer from Settings at any time.");
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(egui::RichText::new("Set as default").color(pal.accent_text)).fill(pal.accent).min_size(vec2(120.0, 30.0))).clicked() {
                            match shell::set_default_explorer() {
                                Ok(()) => {
                                    self.cfg.default_explorer = true;
                                    self.mark_cfg();
                                    self.toast("Blink is now your default file explorer", false);
                                }
                                Err(e) => self.toast(e, true),
                            }
                            keep = false;
                        }
                        if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 30.0))).clicked() {
                            keep = false;
                        }
                    });
                });
                if keep {
                    next = Some(Dialog::ConfirmDefault);
                }
            }
            Dialog::BatchRename(mut b) => {
                let mut open = true;
                let mut apply = false;
                egui::Window::new(format!("Rename {} items", b.items.len())).open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).order(Order::Foreground).show(ctx, |ui| {
                    ui.set_width(560.0);
                    egui::Grid::new("br").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                        ui.label("New base name");
                        ui.add(egui::TextEdit::singleline(&mut b.base).hint_text("leave empty to keep names").desired_width(320.0));
                        ui.end_row();
                        ui.label("Find");
                        ui.add(egui::TextEdit::singleline(&mut b.find).desired_width(320.0));
                        ui.end_row();
                        ui.label("Replace with");
                        ui.add(egui::TextEdit::singleline(&mut b.replace).desired_width(320.0));
                        ui.end_row();
                        ui.label("Prefix / suffix");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut b.prefix).desired_width(155.0));
                            ui.add(egui::TextEdit::singleline(&mut b.suffix).desired_width(155.0));
                        });
                        ui.end_row();
                        ui.label("Numbering");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut b.numbering, "Add numbers");
                            ui.label("start");
                            ui.add(egui::DragValue::new(&mut b.start).range(0..=999_999));
                            ui.label("digits");
                            ui.add(egui::DragValue::new(&mut b.digits).range(1..=8));
                        });
                        ui.end_row();
                        ui.label("Case");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut b.case, 0, "Keep");
                            ui.radio_value(&mut b.case, 1, "lower");
                            ui.radio_value(&mut b.case, 2, "UPPER");
                            ui.radio_value(&mut b.case, 3, "Title");
                        });
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut b.ext, "Also change extensions");
                        ui.end_row();
                    });
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Preview").strong());
                    let names = batch_names(&b);
                    egui::ScrollArea::vertical().drag_to_scroll(false).max_height(220.0).show(ui, |ui| {
                        egui::Grid::new("brp").striped(true).num_columns(3).show(ui, |ui| {
                            for (src, new) in b.items.iter().zip(names.iter()) {
                                let old = util::file_name(src);
                                ui.label(egui::RichText::new(&old).color(pal.text_dim));
                                ui.label("→");
                                let bad = util::validate_name(new).is_err();
                                ui.label(egui::RichText::new(new).color(if bad { pal.danger } else if *new != old { pal.text } else { pal.text_dim }));
                                ui.end_row();
                            }
                        });
                    });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(egui::RichText::new("Rename").color(pal.accent_text)).fill(pal.accent).min_size(vec2(100.0, 30.0))).clicked() {
                            apply = true;
                        }
                        if ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 30.0))).clicked() {
                            keep = false;
                        }
                    });
                });
                if apply {
                    self.apply_batch_rename(&b);
                } else if open && keep {
                    next = Some(Dialog::BatchRename(b));
                }
            }
        }
        if self.dialog.is_none() {
            self.dialog = next;
        }
        for a in acts {
            self.act(a, ctx);
        }
    }

    // -------------------------------------------------------------- toasts

    fn draw_toasts(&mut self, ctx: &Context) {
        if self.toasts.is_empty() {
            return;
        }
        let pal = self.pal;
        let screen = ctx.screen_rect();
        let mut y = screen.max.y - STATUS_H - 12.0;
        let mut dismiss: Vec<u64> = Vec::new();
        let mut reveal: Option<PathBuf> = None;
        let toasts = self.toasts.clone();
        for t in toasts.iter().rev().take(5) {
            let h = if t.job.is_some() || t.reveal.is_some() { 68.0 } else { 48.0 };
            let r = Rect::from_min_size(pos2(screen.max.x - 380.0, y - h), vec2(360.0, h));
            y -= h + 8.0;
            egui::Area::new(Id::new(("toast", t.id))).order(Order::Foreground).fixed_pos(r.min).show(ctx, |ui| {
                let shadow = egui::epaint::Shadow { offset: vec2(0.0, 6.0), blur: 18.0, spread: 0.0, color: Color32::from_black_alpha(50) };
                ui.painter().add(shadow.as_shape(r, 8.0));
                ui.painter().rect(r, 8.0, pal.popup, Stroke::new(1.0, pal.control_border));
                let gph = if t.error { g::WARNING } else if t.job.is_some() { g::CONVERT } else { g::CHECK };
                let gc = if t.error { pal.danger } else if t.job.is_some() { pal.accent } else { pal.ok };
                ui.painter().text(r.min + vec2(22.0, 24.0), Align2::CENTER_CENTER, gph, icon_id(15.0), gc);
                text_at(ui.painter(), r.min + vec2(44.0, 24.0), Align2::LEFT_CENTER, &t.text, FontId::proportional(12.5), pal.text, r.width() - 84.0);
                let cr = Rect::from_center_size(pos2(r.max.x - 20.0, r.min.y + 24.0), vec2(26.0, 24.0));
                let resp = ui.interact(cr, Id::new(("tclose", t.id)), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(cr, 4.0, hover_fill(&pal));
                }
                ui.painter().text(cr.center(), Align2::CENTER_CENTER, g::CLOSE, icon_id(9.0), pal.text_dim);
                if resp.clicked() {
                    dismiss.push(t.id);
                }
                if let Some(jid) = t.job {
                    if let Some(j) = self.jobs.iter().find(|j| j.id == jid) {
                        let f = *j.progress.lock().unwrap();
                        let bar = Rect::from_min_size(r.min + vec2(44.0, 46.0), vec2(r.width() - 64.0, 4.0));
                        ui.painter().rect_filled(bar, 2.0, pal.separator);
                        if f > 0.0 {
                            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f.clamp(0.0, 1.0), 4.0)), 2.0, pal.accent);
                        } else {
                            // indeterminate shimmer
                            let t0 = j.started.elapsed().as_secs_f32();
                            let x = (t0 * 0.8).fract() * (bar.width() + 60.0) - 60.0;
                            let seg = Rect::from_min_size(pos2(bar.min.x + x.max(0.0), bar.min.y), vec2(60.0f32.min(bar.max.x - bar.min.x - x.max(0.0)), 4.0));
                            ui.painter().rect_filled(seg, 2.0, pal.accent);
                        }
                        ctx.request_repaint_after(std::time::Duration::from_millis(60));
                    }
                }
                if let Some(p) = &t.reveal {
                    let br = Rect::from_min_size(r.min + vec2(40.0, 40.0), vec2(120.0, 22.0));
                    let b = ui.put(br, egui::Button::new(egui::RichText::new("Show in folder").color(pal.accent).size(12.0)).frame(false));
                    if b.clicked() {
                        reveal = Some(p.clone());
                        dismiss.push(t.id);
                    }
                }
            });
        }
        self.toasts.retain(|t| !dismiss.contains(&t.id));
        if let Some(p) = reveal {
            self.reveal(&p);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

// ------------------------------------------------------------------ helpers

/// Remembers the keyboard modifiers held when a mouse button went down. A click is
/// reported on release, and Ctrl/Shift may already be up by then (fast Ctrl+click).
fn record_press_mods(ctx: &Context) {
    let m = ctx.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton { pressed: true, modifiers, .. } => Some(*modifiers),
            _ => None,
        })
    });
    if let Some(mut m) = m {
        unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
            m.ctrl |= GetAsyncKeyState(0x11) < 0;
            m.shift |= GetAsyncKeyState(0x10) < 0;
        }
        ctx.data_mut(|d| d.insert_temp(Id::new("press_mods"), m));
    }
}

fn click_mods(ctx: &Context) -> egui::Modifiers {
    let now = ctx.input(|i| i.modifiers);
    let at_press = ctx.data(|d| d.get_temp::<egui::Modifiers>(Id::new("press_mods"))).unwrap_or_default();
    egui::Modifiers { ctrl: now.ctrl || at_press.ctrl, shift: now.shift || at_press.shift, ..now }
}

/// Which slice of the format ring (if any) is at `p`.
fn ring_slice(p: Pos2, c: Pos2, inner: f32, outer: f32, n: usize) -> Option<usize> {
    let d = p - c;
    let dist = d.length();
    if n == 0 || dist < inner - 4.0 || dist > outer + 40.0 {
        return None;
    }
    let ang = d.y.atan2(d.x) + std::f32::consts::FRAC_PI_2;
    let step = std::f32::consts::TAU / n as f32;
    let a = (ang + step / 2.0).rem_euclid(std::f32::consts::TAU);
    Some(((a / step) as usize) % n)
}

enum HomeClick {
    None,
    Select,
    Open,
    NewTab,
}

/// Home page items follow the same rules as files: click selects, double-click opens
/// (or a single click when "Open items with a single click" is on), Ctrl/middle = new tab.
fn home_click(ui: &Ui, resp: &Response, single: bool) -> HomeClick {
    let ctrl = click_mods(ui.ctx()).ctrl;
    if resp.middle_clicked() || (resp.clicked() && ctrl) {
        HomeClick::NewTab
    } else if resp.double_clicked() || (resp.clicked() && single) {
        HomeClick::Open
    } else if resp.clicked() {
        HomeClick::Select
    } else {
        HomeClick::None
    }
}

fn home_fill(ui: &Ui, r: Rect, resp: &Response, sel: &Option<PathBuf>, path: &Path, pal: &Palette) {
    if sel.as_deref() == Some(path) {
        ui.painter().rect(r, 6.0, if resp.hovered() { pal.selected_hover } else { pal.selected }, Stroke::new(1.0, pal.selected_border));
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, hover_fill(pal));
    }
}

pub enum Ev {
    ClickBg,
    Click { vpos: usize, ctrl: bool, shift: bool, on_name: bool },
    Double { vpos: usize, ctrl: bool },
    Middle { vpos: usize, pos: Pos2 },
    Secondary { vpos: usize },
    /// Classic Windows menu for the item (Shift+right-click or Classic style).
    Native { vpos: usize },
    DragStart { vpos: usize, pos: Pos2 },
}

enum NavIcon {
    Glyph(&'static str, Color32),
    Tex(Option<egui::TextureHandle>),
}

fn nav_sep(ui: &mut Ui, pal: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    ui.painter().hline(r.x_range().shrink(10.0), r.center().y, Stroke::new(1.0, pal.separator));
}

fn sep(ui: &mut Ui, pal: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(9.0, 28.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range().shrink(4.0), Stroke::new(1.0, pal.separator));
}

fn handle_nav_click(r: &Response, path: &Path, ui: &Ui, acts: &mut Vec<Act>) {
    let ctrl = ui.input(|i| i.modifiers.ctrl);
    if r.middle_clicked() || (r.clicked() && ctrl) {
        if path.is_dir() {
            acts.push(Act::NavigateNewTab(path.to_path_buf()));
        } else {
            acts.push(Act::OpenPath(path.to_path_buf()));
        }
    } else if r.clicked() {
        // Folders open here; pinned files open in their app.
        acts.push(Act::OpenPath(path.to_path_buf()));
    }
}

/// Small section title in the sidebar (click to collapse). Returns (response, "+" clicked).
fn nav_header(ui: &mut Ui, pal: &Palette, label: &str, open: bool, plus: bool) -> (Response, bool) {
    let w = ui.available_width();
    ui.add_space(6.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    let hovered = resp.hovered();
    let col = if hovered { pal.text } else { pal.text_dim };
    ui.painter().text(pos2(r.min.x + 14.0, r.center().y), Align2::CENTER_CENTER, if open { g::CHEVRON_D_SMALL } else { g::CHEVRON_R_SMALL }, icon_id(7.0), col);
    ui.painter().text(pos2(r.min.x + 26.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(11.5), col);
    let pr = Rect::from_center_size(pos2(r.max.x - 14.0, r.center().y), vec2(22.0, 22.0));
    let over = ui.input(|i| i.pointer.hover_pos()).map(|p| pr.contains(p)).unwrap_or(false);
    if plus && hovered {
        if over {
            ui.painter().rect_filled(pr, 4.0, hover_fill(pal));
        }
        ui.painter().text(pr.center(), Align2::CENTER_CENTER, g::ADD, icon_id(10.0), if over { pal.text } else { pal.text_dim });
    }
    let plus_clicked = plus && resp.clicked() && over;
    let resp = if hovered && over && plus { resp.on_hover_text(format!("Add to {}", label)) } else { resp };
    (resp, plus_clicked)
}

/// "+" menu of the Pinned section (also on right-click in the sidebar).
fn pin_add_menu(ui: &mut Ui, pal: &Palette, nav: crate::config::NavShow, cur_dir: Option<PathBuf>, acts: &mut Vec<Act>) {
    esc_closes(ui);
    ui.set_min_width(250.0);
    if mi(ui, g::FOLDER_ADD, "Pin a folder…", "", pal).clicked() {
        acts.push(Act::PinPick(true));
        ui.close_menu();
    }
    if mi(ui, g::DOC, "Pin a file…", "", pal).clicked() {
        acts.push(Act::PinPick(false));
        ui.close_menu();
    }
    if let Some(d) = cur_dir {
        if mi(ui, g::PIN, &format!("Pin \"{}\"", folder_title(&d)), "", pal).clicked() {
            acts.push(Act::Pin(d));
            ui.close_menu();
        }
    }
    menu_sep(ui, pal);
    ui.label(egui::RichText::new("   Show in sidebar").size(11.5).color(pal.text_dim));
    for (on, label, key) in [
        (nav.quick, "Windows folders", "quick"),
        (nav.recent, "Recent", "recent"),
        (nav.projects, "Projects", "projects"),
        (nav.this_pc, "This PC", "pc"),
        (nav.recycle, "Recycle Bin", "recycle"),
    ] {
        if check_item(ui, on, label, pal).clicked() {
            acts.push(Act::NavToggle(key));
            ui.close_menu();
        }
    }
}

fn project_add_menu(ui: &mut Ui, pal: &Palette, cur_dir: Option<PathBuf>, acts: &mut Vec<Act>) {
    esc_closes(ui);
    ui.set_min_width(250.0);
    if mi(ui, g::ADD, "New project…", "", pal).clicked() {
        acts.push(Act::ProjectNew(Vec::new()));
        ui.close_menu();
    }
    if let Some(d) = cur_dir {
        if mi(ui, g::FOLDER_ADD, &format!("New project with \"{}\"", folder_title(&d)), "", pal).clicked() {
            acts.push(Act::ProjectNew(vec![d]));
            ui.close_menu();
        }
    }
    menu_sep(ui, pal);
    if mi(ui, g::UNPIN, "Hide Projects from the sidebar", "", pal).clicked() {
        acts.push(Act::NavToggle("projects"));
        ui.close_menu();
    }
}

fn project_menu(ui: &mut Ui, pr: &crate::config::Project, cur_dir: Option<PathBuf>, pal: &Palette, acts: &mut Vec<Act>) {
    esc_closes(ui);
    ui.set_min_width(250.0);
    if mi(ui, g::OPEN, "Open", "", pal).clicked() {
        acts.push(Act::OpenProject(pr.id, false));
        ui.close_menu();
    }
    if mi(ui, g::NEW_TAB, "Open in new tab", "", pal).clicked() {
        acts.push(Act::OpenProject(pr.id, true));
        ui.close_menu();
    }
    if mi(ui, g::NEW_WINDOW, "Open all folders in tabs", "", pal).clicked() {
        acts.push(Act::ProjectOpenAll(pr.id));
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if let Some(d) = cur_dir.filter(|d| !pr.items.contains(d)) {
        if mi(ui, g::FOLDER_ADD, &format!("Add \"{}\"", folder_title(&d)), "", pal).clicked() {
            acts.push(Act::ProjectAdd(pr.id, vec![d]));
            ui.close_menu();
        }
    }
    if mi(ui, g::FOLDER_ADD, "Add a folder…", "", pal).clicked() {
        if let Some(p) = shell::pick_path(true) {
            acts.push(Act::ProjectAdd(pr.id, vec![p]));
        }
        ui.close_menu();
    }
    if mi(ui, g::DOC, "Add a file…", "", pal).clicked() {
        if let Some(p) = shell::pick_path(false) {
            acts.push(Act::ProjectAdd(pr.id, vec![p]));
        }
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if mi(ui, g::RENAME, "Rename…", "", pal).clicked() {
        acts.push(Act::ProjectRename(pr.id));
        ui.close_menu();
    }
    if mi(ui, g::DELETE, "Remove project", "", pal).clicked() {
        acts.push(Act::ProjectDelete(pr.id));
        ui.close_menu();
    }
}

/// "Add to project ▸" submenu for these paths.
fn add_to_project_menu(ui: &mut Ui, paths: &[PathBuf], projects: &[crate::config::Project], pal: &Palette, acts: &mut Vec<Act>) {
    ui.menu_button(gl(g::PROJECT, "Add to project", pal), |ui| {
        ui.set_min_width(220.0);
        for pr in projects {
            let all_in = paths.iter().all(|p| pr.items.contains(p));
            if mi(ui, if all_in { g::CHECK } else { g::PROJECT }, &pr.name, "", pal).clicked() {
                if !all_in {
                    acts.push(Act::ProjectAdd(pr.id, paths.to_vec()));
                }
                ui.close_menu();
            }
        }
        if !projects.is_empty() {
            menu_sep(ui, pal);
        }
        if mi(ui, g::ADD, "New project…", "", pal).clicked() {
            acts.push(Act::ProjectNew(paths.to_vec()));
            ui.close_menu();
        }
    });
}

fn nav_menu(ui: &mut Ui, p: &Path, pinned: bool, projects: &[crate::config::Project], pal: &Palette, acts: &mut Vec<Act>) {
    esc_closes(ui);
    ui.set_min_width(240.0);
    if mi(ui, g::OPEN, "Open", "", pal).clicked() {
        acts.push(Act::Navigate(p.to_path_buf()));
        ui.close_menu();
    }
    if mi(ui, g::NEW_TAB, "Open in new tab", "", pal).clicked() {
        acts.push(Act::NavigateNewTab(p.to_path_buf()));
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if pinned {
        if mi(ui, g::UNPIN, "Unpin from sidebar", "", pal).clicked() {
            acts.push(Act::Unpin(p.to_path_buf()));
            ui.close_menu();
        }
        if mi(ui, g::ARROW_UP, "Move up", "", pal).clicked() {
            acts.push(Act::PinMove(p.to_path_buf(), -1));
            ui.close_menu();
        }
        if mi(ui, g::ARROW_DOWN, "Move down", "", pal).clicked() {
            acts.push(Act::PinMove(p.to_path_buf(), 1));
            ui.close_menu();
        }
    } else if mi(ui, g::PIN, "Pin to sidebar", "", pal).clicked() {
        acts.push(Act::Pin(p.to_path_buf()));
        ui.close_menu();
    }
    add_to_project_menu(ui, &[p.to_path_buf()], projects, pal, acts);
    if p.is_dir() && mi(ui, g::PASTE, "Paste into folder", "", pal).clicked() {
        acts.push(Act::PasteInto(p.to_path_buf()));
        ui.close_menu();
    }
    menu_sep(ui, pal);
    if mi(ui, g::PROPERTIES, "Properties", "", pal).clicked() {
        shell::properties(&[p.to_path_buf()]);
        ui.close_menu();
    }
}

/// Inline rename text box. Returns (commit, cancel, move-to-next).
fn rename_editor(ui: &mut Ui, r: Rect, rn: &mut Rename, pal: &Palette) -> (bool, bool, Option<isize>) {
    let id = Id::new(("rename", &rn.path));
    ui.painter().rect(r, 3.0, pal.control, Stroke::new(1.0, pal.accent));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(4.0, 1.0))).layout(Layout::left_to_right(Align::Center)));
    let out = egui::TextEdit::singleline(&mut rn.text).id(id).frame(false).desired_width(f32::INFINITY).font(FontId::proportional(12.5)).show(&mut child);
    if rn.first {
        rn.first = false;
        out.response.request_focus();
        let mut st = out.state.clone();
        let stem = util::stem_len(&rn.text, rn.is_dir);
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem))));
        st.store(ui.ctx(), id);
    }
    // Live validation of illegal characters.
    if rn.text.contains(util::INVALID_NAME_CHARS) {
        rn.text.retain(|c| !util::INVALID_NAME_CHARS.contains(&c));
        rn.error = Some("A file name can't contain any of the following characters:\n\\ / : * ? \" < > |".into());
    }
    if let Some(e) = &rn.error {
        let tip = Rect::from_min_size(pos2(r.min.x, r.max.y + 4.0), vec2(300.0, 44.0));
        ui.painter().rect(tip, 6.0, pal.popup, Stroke::new(1.0, pal.control_border));
        ui.painter().text(tip.min + vec2(10.0, 8.0), Align2::LEFT_TOP, e, FontId::proportional(11.5), pal.text);
    }
    let (enter, esc, tab, shift) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Tab), i.modifiers.shift));
    if out.response.lost_focus() || (out.response.has_focus() && tab) {
        if esc {
            return (false, true, None);
        }
        if tab {
            return (false, false, Some(if shift { -1 } else { 1 }));
        }
        let _ = enter;
        return (true, false, None);
    }
    (false, false, None)
}
