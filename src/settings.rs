//! The Settings page: a Windows 11 Settings style tab with categories, search, and
//! rows that change in one click (switches flip when the whole row is clicked, choices
//! show every option as a button).

use crate::app::{BlinkApp, Location};
use crate::config::{self, Config, MenuEntry, MenuId, MenuStyle, NewTabPage, StartPage, ThemePref, ViewMode};
use crate::theme::{g, icon_id, Palette};
use egui::{pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, Response, Sense, Stroke, Ui};

pub const CATEGORIES: [(&str, &str, &str); 9] = [
    ("General", g::HOME, "Startup, tabs, clicking"),
    ("Appearance", g::COLOR, "Theme, accent, layout"),
    ("Files and folders", g::FOLDER, "Hidden items, deleting"),
    ("Context menu", g::MORE_OPTIONS, "Layout of the right-click menu"),
    ("DirectLook", g::PREVIEW_PANE, "Space bar preview"),
    ("Convert", g::CONVERT, "Format ring and quality"),
    ("Default app", g::SHIELD, "Open folders in Blink"),
    ("Keyboard shortcuts", g::KEYBOARD, "Every shortcut"),
    ("About", g::INFO, "Version and tools"),
];

pub const CAT_CONTEXT_MENU: usize = 3;

const ACCENTS: [(&str, [u8; 3]); 9] = [
    ("Blue", [0x00, 0x78, 0xD4]),
    ("Teal", [0x00, 0x99, 0xBC]),
    ("Green", [0x10, 0x89, 0x3E]),
    ("Lime", [0x6B, 0xA7, 0x2B]),
    ("Yellow", [0xCA, 0x91, 0x00]),
    ("Orange", [0xDA, 0x3B, 0x01]),
    ("Red", [0xE8, 0x11, 0x23]),
    ("Pink", [0xE3, 0x00, 0x8C]),
    ("Purple", [0x88, 0x17, 0x98]),
];

/// Things a row asks the app to do (beyond editing the config).
enum Req {
    SetDefault,
    UnsetDefault,
    OpenSettingsFolder,
    ResetAll,
}

struct Rows<'a> {
    pal: Palette,
    query: String,
    width: f32,
    reqs: &'a mut Vec<Req>,
    shown: usize,
    /// While searching: category title printed before its first match.
    pending_header: Option<&'static str>,
}

impl Rows<'_> {
    /// Every word of the query must appear in the title or description. A trailing
    /// "e"/"s" is dropped so "delete" also finds "deleting" and "files" finds "file".
    fn matches(&self, title: &str, desc: &str) -> bool {
        if self.query.is_empty() {
            return true;
        }
        let hay = format!("{} {}", title, desc).to_lowercase();
        self.query.split_whitespace().all(|w| {
            let stem = if w.len() > 3 { w.trim_end_matches(['e', 's']) } else { w };
            hay.contains(stem)
        })
    }

    fn header(&mut self, ui: &mut Ui) {
        if let Some(h) = self.pending_header.take() {
            ui.add_space(if self.shown == 0 { 0.0 } else { 14.0 });
            ui.label(egui::RichText::new(h).size(13.0).strong().color(self.pal.text));
            ui.add_space(4.0);
        }
        self.shown += 1;
    }

    fn card_colors(&self, hovered: bool, pressed: bool) -> (Color32, Color32) {
        let p = &self.pal;
        let base = if p.dark { Color32::from_rgb(0x2B, 0x2B, 0x2B) } else { Color32::from_rgb(0xFB, 0xFB, 0xFB) };
        let fill = if pressed {
            if p.dark { Color32::from_rgb(0x27, 0x27, 0x27) } else { Color32::from_rgb(0xF3, 0xF3, 0xF3) }
        } else if hovered {
            if p.dark { Color32::from_rgb(0x32, 0x32, 0x32) } else { Color32::from_rgb(0xF6, 0xF6, 0xF6) }
        } else {
            base
        };
        let border = if p.dark { Color32::from_rgb(0x1D, 0x1D, 0x1D) } else { Color32::from_rgb(0xE5, 0xE5, 0xE5) };
        (fill, border)
    }

    /// A settings card: icon, title, description. Returns (response, rect of the right side).
    fn card(&mut self, ui: &mut Ui, icon: &str, title: &str, desc: &str, clickable: bool, right_w: f32) -> (Response, Rect) {
        self.header(ui);
        let h = if desc.is_empty() { 52.0 } else { 66.0 };
        let (r, resp) = ui.allocate_exact_size(vec2(self.width, h), if clickable { Sense::click() } else { Sense::hover() });
        let (fill, border) = self.card_colors(clickable && resp.hovered(), clickable && resp.is_pointer_button_down_on());
        let p = ui.painter();
        p.rect(r, 6.0, fill, Stroke::new(1.0, border));
        if clickable && resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if !icon.is_empty() {
            p.text(pos2(r.min.x + 28.0, r.center().y), Align2::CENTER_CENTER, icon, icon_id(17.0), self.pal.text);
        }
        let tx = r.min.x + if icon.is_empty() { 18.0 } else { 56.0 };
        let max_w = (r.width() - (tx - r.min.x) - right_w - 24.0).max(60.0);
        if desc.is_empty() {
            elide(p, pos2(tx, r.center().y), Align2::LEFT_CENTER, title, 14.0, self.pal.text, max_w);
        } else {
            elide(p, pos2(tx, r.center().y - 10.0), Align2::LEFT_CENTER, title, 14.0, self.pal.text, max_w);
            elide(p, pos2(tx, r.center().y + 10.0), Align2::LEFT_CENTER, desc, 12.0, self.pal.text_dim, max_w);
        }
        let right = Rect::from_min_max(pos2(r.max.x - right_w - 18.0, r.min.y), pos2(r.max.x - 18.0, r.max.y));
        ui.add_space(4.0);
        (resp, right)
    }

    /// On/off switch. One click anywhere on the row flips it.
    fn toggle(&mut self, ui: &mut Ui, icon: &str, title: &str, desc: &str, v: &mut bool) -> bool {
        if !self.matches(title, desc) {
            return false;
        }
        let (resp, right) = self.card(ui, icon, title, desc, true, 90.0);
        let clicked = resp.clicked();
        if clicked {
            *v = !*v;
        }
        let on = *v;
        let t = ui.ctx().animate_bool(resp.id.with("sw"), on);
        let sw = Rect::from_min_size(pos2(right.max.x - 40.0, right.center().y - 10.0), vec2(40.0, 20.0));
        let p = ui.painter();
        let accent = self.pal.accent;
        if on {
            p.rect_filled(sw, 10.0, accent);
        } else {
            p.rect_stroke(sw.shrink(0.5), 10.0, Stroke::new(1.0, self.pal.text_dim));
        }
        let knob_x = egui::lerp(sw.min.x + 10.0..=sw.max.x - 10.0, t);
        let knob_r = if resp.hovered() { 7.0 } else { 6.0 };
        p.circle_filled(pos2(knob_x, sw.center().y), knob_r, if on { self.pal.accent_text } else { self.pal.text_dim });
        p.text(pos2(sw.min.x - 12.0, sw.center().y), Align2::RIGHT_CENTER, if on { "On" } else { "Off" }, FontId::proportional(13.0), self.pal.text);
        clicked
    }

    /// Every option visible as a button; one click picks it.
    fn choice<T: PartialEq + Copy>(&mut self, ui: &mut Ui, icon: &str, title: &str, desc: &str, v: &mut T, opts: &[(T, &str)]) -> bool {
        let extra: String = opts.iter().map(|o| o.1).collect::<Vec<_>>().join(" ");
        if !self.matches(title, &format!("{} {}", desc, extra)) {
            return false;
        }
        let font = FontId::proportional(12.5);
        let widths: Vec<f32> = opts.iter().map(|o| ui.fonts(|f| f.layout_no_wrap(o.1.to_string(), font.clone(), Color32::WHITE).size().x) + 26.0).collect();
        let total: f32 = widths.iter().sum::<f32>() + 4.0;
        let (_, right) = self.card(ui, icon, title, desc, false, total);
        let seg = Rect::from_min_size(pos2(right.max.x - total, right.center().y - 16.0), vec2(total, 32.0));
        let pal = self.pal;
        ui.painter().rect(seg, 6.0, pal.control, Stroke::new(1.0, pal.control_border));
        let mut x = seg.min.x + 2.0;
        let mut changed = false;
        for (i, (val, label)) in opts.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, seg.min.y + 2.0), vec2(widths[i], 28.0));
            let (hovered, clicked) = hit(ui, r);
            let sel = *v == *val;
            if sel {
                ui.painter().rect_filled(r, 4.0, pal.accent);
            } else if hovered {
                ui.painter().rect_filled(r, 4.0, pal.hover);
            }
            ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, font.clone(), if sel { pal.accent_text } else { pal.text });
            if clicked && !sel {
                *v = *val;
                changed = true;
            }
            x += widths[i];
        }
        changed
    }

    fn slider(&mut self, ui: &mut Ui, icon: &str, title: &str, desc: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> bool {
        if !self.matches(title, desc) {
            return false;
        }
        let (_, right) = self.card(ui, icon, title, desc, false, 260.0);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)));
        child.spacing_mut().slider_width = 180.0;
        child.add(egui::Slider::new(v, range).suffix(suffix).integer()).changed()
    }

    /// A row that acts like a button: the whole card is clickable.
    fn action(&mut self, ui: &mut Ui, icon: &str, title: &str, desc: &str, button: &str, primary: bool) -> bool {
        if !self.matches(title, desc) {
            return false;
        }
        let font = FontId::proportional(12.5);
        let bw = ui.fonts(|f| f.layout_no_wrap(button.to_string(), font.clone(), Color32::WHITE).size().x) + 32.0;
        let (resp, right) = self.card(ui, icon, title, desc, true, bw);
        let b = Rect::from_min_size(pos2(right.max.x - bw, right.center().y - 16.0), vec2(bw, 32.0));
        let pal = self.pal;
        if primary {
            ui.painter().rect_filled(b, 5.0, if resp.hovered() { pal.accent.gamma_multiply(0.9) } else { pal.accent });
            ui.painter().text(b.center(), Align2::CENTER_CENTER, button, font, pal.accent_text);
        } else {
            ui.painter().rect(b, 5.0, if resp.hovered() { pal.hover } else { pal.control }, Stroke::new(1.0, pal.control_border));
            ui.painter().text(b.center(), Align2::CENTER_CENTER, button, font, pal.text);
        }
        resp.clicked()
    }

    /// Information only (status lines).
    fn info(&mut self, ui: &mut Ui, icon: &str, title: &str, desc: &str, status: &str, ok: bool) {
        if !self.matches(title, desc) {
            return;
        }
        let (_, right) = self.card(ui, icon, title, desc, false, 200.0);
        let col = if ok { self.pal.ok } else { self.pal.text_dim };
        ui.painter().text(right.right_center(), Align2::RIGHT_CENTER, status, FontId::proportional(12.5), col);
    }

    fn section(&mut self, ui: &mut Ui, title: &str) {
        if self.query.is_empty() {
            ui.add_space(10.0);
            ui.label(egui::RichText::new(title).size(13.0).strong().color(self.pal.text));
            ui.add_space(4.0);
        }
    }
}

/// Hover/click test for a small area inside a card. Done by hand from the pointer
/// state, because egui doesn't always route clicks to areas layered over the card.
fn hit(ui: &Ui, r: Rect) -> (bool, bool) {
    let hovered = ui.rect_contains_pointer(r);
    let clicked = hovered && ui.input(|i| i.pointer.primary_clicked());
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (hovered, clicked)
}

fn elide(p: &egui::Painter, pos: egui::Pos2, anchor: Align2, text: &str, size: f32, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping { max_width: max_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let gal = p.layout_job(job);
    let r = anchor.anchor_size(pos, gal.size());
    p.galley(r.min, gal, color);
}

impl BlinkApp {
    pub fn settings_page(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, pal.content);
        let side_w = 270.0;
        let side = Rect::from_min_size(full.min, vec2(side_w, full.height()));
        let main = Rect::from_min_max(pos2(full.min.x + side_w, full.min.y), full.max);

        // ---- left: title, search, categories
        let mut side_ui = ui.new_child(egui::UiBuilder::new().max_rect(side.shrink2(vec2(14.0, 16.0))).layout(Layout::top_down(Align::Min)));
        side_ui.label(egui::RichText::new("Settings").size(26.0).color(pal.text));
        side_ui.add_space(12.0);
        let sid = Id::new("settings_search");
        let (sr, _) = side_ui.allocate_exact_size(vec2(side_w - 28.0, 34.0), Sense::hover());
        let focused = side_ui.memory(|m| m.has_focus(sid));
        side_ui.painter().rect(sr, 5.0, pal.control, Stroke::new(1.0, if focused { pal.accent } else { pal.control_border }));
        side_ui.painter().text(pos2(sr.max.x - 16.0, sr.center().y), Align2::CENTER_CENTER, g::SEARCH, icon_id(13.0), pal.text_dim);
        let mut st = side_ui.new_child(egui::UiBuilder::new().max_rect(sr.shrink2(vec2(10.0, 4.0)).with_max_x(sr.max.x - 30.0)).layout(Layout::left_to_right(Align::Center)));
        egui::TextEdit::singleline(&mut self.settings_query)
            .id(sid)
            .frame(false)
            .hint_text(egui::RichText::new("Find a setting").color(pal.text_dim))
            .desired_width(f32::INFINITY)
            .font(FontId::proportional(13.0))
            .show(&mut st);
        side_ui.add_space(14.0);
        let searching = !self.settings_query.trim().is_empty();
        for (i, (name, icon, _)) in CATEGORIES.iter().enumerate() {
            let (r, resp) = side_ui.allocate_exact_size(vec2(side_w - 28.0, 38.0), Sense::click());
            let sel = i == self.settings_cat && !searching;
            if sel || resp.hovered() {
                side_ui.painter().rect_filled(r, 5.0, if sel { pal.selected } else { pal.hover });
            }
            if sel {
                side_ui.painter().rect_filled(Rect::from_center_size(pos2(r.min.x + 2.0, r.center().y), vec2(3.0, 16.0)), 1.5, pal.accent);
            }
            side_ui.painter().text(pos2(r.min.x + 22.0, r.center().y), Align2::CENTER_CENTER, *icon, icon_id(15.0), if sel { pal.accent } else { pal.text });
            side_ui.painter().text(pos2(r.min.x + 44.0, r.center().y), Align2::LEFT_CENTER, *name, FontId::proportional(13.5), pal.text);
            if resp.clicked() {
                self.settings_cat = i;
                self.settings_query.clear();
            }
            side_ui.add_space(2.0);
        }

        // ---- right: breadcrumb + rows
        let query = self.settings_query.trim().to_lowercase();
        let mut main_ui = ui.new_child(egui::UiBuilder::new().max_rect(main.shrink2(vec2(24.0, 16.0))).layout(Layout::top_down(Align::Min)));
        let title = if searching { format!("Results for \u{201C}{}\u{201D}", self.settings_query.trim()) } else { CATEGORIES[self.settings_cat].0.to_string() };
        main_ui.horizontal(|ui| {
            if !searching {
                ui.label(egui::RichText::new("Settings").size(22.0).color(pal.text_dim));
                ui.label(egui::RichText::new(g::CHEVRON_R).font(icon_id(13.0)).color(pal.text_dim));
            }
            ui.label(egui::RichText::new(title).size(22.0).color(pal.text));
        });
        main_ui.add_space(12.0);

        let old = self.cfg.clone();
        let mut c = self.cfg.clone();
        let mut reqs = Vec::new();
        let width = (main.width() - 48.0).min(980.0);
        egui::ScrollArea::vertical().drag_to_scroll(false).id_salt("settings_scroll").auto_shrink([false, false]).show(&mut main_ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut rows = Rows { pal, query: query.clone(), width, reqs: &mut reqs, shown: 0, pending_header: None };
            let cats: Vec<usize> = if searching { (0..CATEGORIES.len()).collect() } else { vec![self.settings_cat] };
            for cat in cats {
                if searching {
                    rows.pending_header = Some(CATEGORIES[cat].0);
                }
                self.settings_category(ui, cat, &mut rows, &mut c);
            }
            if searching && rows.shown == 0 {
                ui.add_space(30.0);
                ui.label(egui::RichText::new("No settings match your search.").color(pal.text_dim).size(14.0));
            }
            ui.add_space(30.0);
        });
        self.apply_settings(old, c, reqs);
    }

    fn settings_category(&mut self, ui: &mut Ui, cat: usize, r: &mut Rows, c: &mut Config) {
        match cat {
            0 => {
                r.section(ui, "Startup");
                r.choice(ui, g::HOME, "When Blink starts", "Which page opens when you launch Blink without a folder", &mut c.start_page, &[
                    (StartPage::Home, "Home"),
                    (StartPage::LastFolder, "Last folder"),
                    (StartPage::RestoreTabs, "Restore tabs"),
                ]);
                r.choice(ui, g::NEW_TAB, "A new tab opens", "What Ctrl+T and the + button show", &mut c.new_tab, &[(NewTabPage::Home, "Home"), (NewTabPage::SameFolder, "Same folder")]);
                r.section(ui, "Mouse and keyboard");
                r.toggle(ui, g::OPEN, "Open items with a single click", "Like a web link: one click opens, hover selects nothing", &mut c.single_click);
                r.choice(ui, g::BACK, "Backspace", "What the Backspace key does in a folder", &mut c.backspace_up, &[(false, "Go back"), (true, "Go up a folder")]);
            }
            1 => {
                r.section(ui, "Colors");
                r.choice(ui, g::COLOR, "Theme", "Light, dark, or follow Windows", &mut c.theme, &[(ThemePref::System, "Windows setting"), (ThemePref::Light, "Light"), (ThemePref::Dark, "Dark")]);
                self.accent_row(ui, r, c);
                r.section(ui, "Layout");
                r.choice(ui, g::VIEW, "Default view", "Layout for folders", &mut c.view_mode, &[
                    (ViewMode::Details, "Details"),
                    (ViewMode::List, "List"),
                    (ViewMode::MediumIcons, "Medium"),
                    (ViewMode::LargeIcons, "Large"),
                    (ViewMode::ExtraLargeIcons, "Extra large"),
                ]);
                r.toggle(ui, g::DETAILS, "Compact view", "Less space between items", &mut c.compact);
                r.toggle(ui, g::IMAGE, "Show thumbnails", "Picture and video previews instead of icons", &mut c.show_thumbnails);
                r.toggle(ui, g::PREVIEW_PANE, "Preview pane", "Show the selected file on the right (Alt+P)", &mut c.preview_pane);
                r.toggle(ui, g::INFO, "Status bar", "Item count and selection size at the bottom", &mut c.show_status_bar);
            }
            2 => {
                r.section(ui, "Showing items");
                r.toggle(ui, g::VIEW, "Show hidden files and folders", "Hidden items appear faded", &mut c.show_hidden);
                r.toggle(ui, g::DOC, "Show file name extensions", "Display .jpg, .docx and other extensions", &mut c.show_ext);
                r.section(ui, "Deleting");
                r.toggle(ui, g::RECYCLE, "Move deleted items to the Recycle Bin", "When off, Delete removes items permanently", &mut c.use_recycle_bin);
                r.toggle(ui, g::WARNING, "Ask before deleting", "Show a confirmation before items go to the Recycle Bin", &mut c.confirm_delete);
            }
            CAT_CONTEXT_MENU => self.menu_settings(ui, r, c),
            4 => {
                r.toggle(ui, g::PREVIEW_PANE, "Use DirectLook", "Press Space to preview the selected file", &mut c.look_enabled);
                let mut hold = c.hold_space_ms as f32;
                if r.slider(ui, g::CLOCK, "Hold time for a peek", "Hold Space longer than this to peek; a shorter tap keeps the preview open", &mut hold, 120.0..=800.0, " ms") {
                    c.hold_space_ms = hold as u64;
                }
                r.toggle(ui, g::PLAY, "Play videos and music automatically", "Start playback as soon as the preview opens", &mut c.look_autoplay);
                r.toggle(ui, g::CLOSE, "Click beside a picture to close", "Clicking the dark area around an image closes the preview", &mut c.look_click_closes);
                r.info(ui, g::COMPARE, "Compare two pictures", "Select two images and press Space. Tab switches side by side, slider and difference", "Built in", true);
            }
            5 => {
                let mut q = c.jpeg_quality as f32;
                if r.slider(ui, g::IMAGE, "JPEG quality", "Higher keeps more detail, lower makes smaller files", &mut q, 40.0..=100.0, "") {
                    c.jpeg_quality = q as u8;
                }
                r.info(ui, g::CONVERT, "Format ring", "Middle-click any file to pick a format from a ring", "Middle-click", true);
                let t = crate::convert::tools();
                r.info(ui, g::CHECK, "Built-in converters", "Pictures, PDF, text, CSV and XLSX, ZIP and TAR, WAV", "Ready", true);
                r.info(ui, g::PLAY, "FFmpeg", "Audio and video formats (winget install ffmpeg)", if t.ffmpeg.is_some() { "Found" } else { "Not installed" }, t.ffmpeg.is_some());
                let office = t.word || t.excel || t.powerpoint;
                r.info(ui, g::DOC, "Microsoft Office", "Word, Excel and PowerPoint documents", if office { "Found" } else { "Not installed" }, office);
                r.info(ui, g::DOC, "LibreOffice", "Alternative for Office documents", if t.soffice.is_some() { "Found" } else { "Not installed" }, t.soffice.is_some());
            }
            6 => {
                let is_def = crate::shell::is_default_explorer();
                if is_def {
                    r.info(ui, g::CHECK, "Blink is your default file explorer", "Folders, drives and Win+E open in Blink", "Active", true);
                    if r.action(ui, g::RESET, "Restore Windows File Explorer", "Folders open in Windows File Explorer again", "Restore", false) {
                        r.reqs.push(Req::UnsetDefault);
                    }
                } else if r.action(ui, g::SHIELD, "Make Blink the default file explorer", "Folders, drives and Win+E open in Blink. Only for your account, no admin rights, fully reversible", "Make default", true) {
                    r.reqs.push(Req::SetDefault);
                }
                r.info(ui, g::GLOBE, "Special locations", "Control Panel, Recycle Bin and shell: paths still open in Windows Explorer", "Automatic", true);
            }
            7 => {
                for (k, d) in SHORTCUTS {
                    if r.matches(k, d) {
                        let (_, right) = r.card(ui, "", d, "", false, 260.0);
                        ui.painter().text(right.right_center(), Align2::RIGHT_CENTER, *k, FontId::proportional(12.5), r.pal.text_dim);
                    }
                }
            }
            _ => {
                r.info(ui, g::INFO, "Blink File Explorer", "A fast Windows 11 style file explorer written in Rust", env!("CARGO_PKG_VERSION"), true);
                use crate::update::State;
                let st = self.updater.get();
                let (desc, button) = match &st {
                    State::Idle => ("See if a newer version is out".to_string(), "Check now"),
                    State::Checking => ("Checking GitHub…".to_string(), "Checking…"),
                    State::UpToDate => (format!("You have the latest version ({})", crate::update::current_version()), "Check again"),
                    State::Available(rel) => (format!("Version {} is available", rel.version), "Update"),
                    State::Downloading(rel) => (format!("Downloading version {}…", rel.version), "Downloading…"),
                    State::Ready(rel) => (format!("Version {} is installed. Restart Blink to use it", rel.version), "Restart"),
                    State::Failed(e) => (e.clone(), "Try again"),
                };
                if r.action(ui, g::REFRESH, "Updates", &desc, button, matches!(st, State::Available(_) | State::Ready(_))) {
                    match st {
                        State::Available(_) | State::Ready(_) => self.dialog = Some(crate::app::Dialog::Update),
                        State::Checking | State::Downloading(_) => {}
                        _ => {
                            let ctx = ui.ctx().clone();
                            self.updater.check(&ctx, 0);
                        }
                    }
                }
                r.toggle(ui, g::CLOCK, "Check for updates automatically", "Look for a new version each time Blink starts", &mut c.auto_update);
                if r.action(ui, g::GLOBE, "All releases", "See what changed in each version on GitHub", "Open", false) {
                    let _ = crate::shell::open(std::path::Path::new(&crate::update::releases_page()));
                }
                if r.action(ui, g::FOLDER, "Settings file", "Open the folder that holds settings.json", "Open folder", false) {
                    r.reqs.push(Req::OpenSettingsFolder);
                }
                if r.action(ui, g::RESET, "Reset all settings", "Back to the defaults (pinned folders are kept)", "Reset", false) {
                    r.reqs.push(Req::ResetAll);
                }
            }
        }
    }

    fn accent_row(&mut self, ui: &mut Ui, r: &mut Rows, c: &mut Config) {
        let names: String = ACCENTS.iter().map(|a| a.0).collect::<Vec<_>>().join(" ");
        if !r.matches("Accent color", &format!("Highlight color for selections and buttons {}", names)) {
            return;
        }
        let sw = 26.0;
        let total = (ACCENTS.len() as f32 + 1.0) * (sw + 6.0) + 70.0;
        let (_, right) = r.card(ui, g::COLOR, "Accent color", "Highlight color for selections and buttons", false, total);
        let pal = r.pal;
        let mut x = right.max.x - total;
        // "Windows" = follow the system accent.
        let wr = Rect::from_min_size(pos2(x, right.center().y - 14.0), vec2(70.0, 28.0));
        let (hov, clk) = hit(ui, wr);
        let sel = c.accent.is_none();
        ui.painter().rect(wr, 5.0, if sel { pal.selected } else if hov { pal.hover } else { pal.control }, Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { pal.accent } else { pal.control_border }));
        ui.painter().text(wr.center(), Align2::CENTER_CENTER, "Windows", FontId::proportional(12.0), pal.text);
        if clk {
            c.accent = None;
        }
        x += 76.0;
        for (name, rgb) in ACCENTS {
            let rr = Rect::from_min_size(pos2(x, right.center().y - sw / 2.0), vec2(sw, sw));
            let (hov, clk) = hit(ui, rr);
            let col = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            ui.painter().circle_filled(rr.center(), sw / 2.0 - 1.0, col);
            if c.accent == Some(rgb) {
                ui.painter().circle_stroke(rr.center(), sw / 2.0 + 2.0, Stroke::new(2.0, pal.text));
                ui.painter().text(rr.center(), Align2::CENTER_CENTER, g::CHECK, icon_id(11.0), Color32::WHITE);
            } else if hov {
                ui.painter().circle_stroke(rr.center(), sw / 2.0 + 1.0, Stroke::new(1.0, pal.text_dim));
            }
            if clk {
                c.accent = Some(rgb);
            }
            x += sw + 6.0;
        }
    }

    fn menu_settings(&mut self, ui: &mut Ui, r: &mut Rows, c: &mut Config) {
        r.choice(ui, g::MORE_OPTIONS, "Right-click menu style", "Blink's Windows 11 menu, or straight to the classic menu with every app's commands", &mut c.menu_style, &[
            (MenuStyle::Modern, "Windows 11"),
            (MenuStyle::Classic, "Classic (all commands)"),
        ]);
        r.toggle(ui, g::CUT, "Icon bar at the top", "Cut, Copy, Rename and Delete as icons, like Windows 11. Off shows them as text", &mut c.menu_icon_row);
        let mut preset = "";
        if r.matches("Layout presets", "Start from a ready-made layout Windows Minimal All") {
            let (_, right) = r.card(ui, g::GRID, "Layout presets", "Start from a ready-made layout, then fine-tune below", false, 330.0);
            let pal = r.pal;
            let mut x = right.max.x;
            for (key, label) in [("all", "Everything"), ("windows", "Like Windows"), ("minimal", "Minimal")] {
                let b = Rect::from_min_size(pos2(x - 104.0, right.center().y - 16.0), vec2(104.0, 32.0));
                let (hov, clk) = hit(ui, b);
                ui.painter().rect(b, 5.0, if hov { pal.hover } else { pal.control }, Stroke::new(1.0, pal.control_border));
                ui.painter().text(b.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.5), pal.text);
                if clk {
                    preset = key;
                }
                x -= 110.0;
            }
        }
        if !preset.is_empty() {
            c.menu_items = config::preset_menu(preset);
        }
        if !r.query.is_empty() && !r.matches("Menu items", "show hide reorder items open with convert compress pin terminal properties") {
            return;
        }
        r.header(ui);
        ui.add_space(10.0);
        ui.label(egui::RichText::new("Menu items").size(13.0).strong().color(r.pal.text));
        ui.label(egui::RichText::new("Click an item to show or hide it. Use the arrows to change the order. Items only appear where they apply.").size(12.0).color(r.pal.text_dim));
        ui.add_space(8.0);
        let pal = r.pal;
        let list_w = (r.width - 300.0).max(380.0);
        let mut move_req: Option<(usize, isize)> = None;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(16.0, 0.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let n = c.menu_items.len();
                for i in 0..n {
                    let Some(id) = MenuId::from_key(&c.menu_items[i].id) else { continue };
                    let (rr, resp) = ui.allocate_exact_size(vec2(list_w, 40.0), Sense::click());
                    let (fill, border) = r.card_colors(resp.hovered(), resp.is_pointer_button_down_on());
                    ui.painter().rect(rr, 5.0, fill, Stroke::new(1.0, border));
                    let show = c.menu_items[i].show;
                    // checkbox
                    let cb = Rect::from_center_size(pos2(rr.min.x + 22.0, rr.center().y), vec2(18.0, 18.0));
                    if show {
                        ui.painter().rect_filled(cb, 4.0, pal.accent);
                        ui.painter().text(cb.center(), Align2::CENTER_CENTER, g::CHECK, icon_id(11.0), pal.accent_text);
                    } else {
                        ui.painter().rect_stroke(cb, 4.0, Stroke::new(1.0, pal.text_dim));
                    }
                    let tc = if show { pal.text } else { pal.text_dim };
                    ui.painter().text(pos2(rr.min.x + 44.0, rr.center().y), Align2::LEFT_CENTER, id.label(), FontId::proportional(13.0), tc);
                    ui.painter().text(pos2(rr.max.x - 86.0, rr.center().y), Align2::RIGHT_CENTER, id.hint(), FontId::proportional(11.5), pal.text_dim);
                    // arrows
                    let mut arrow_hit = false;
                    for (k, (glyph, d)) in [(g::ARROW_UP, -1isize), (g::ARROW_DOWN, 1)].iter().enumerate() {
                        let ar = Rect::from_center_size(pos2(rr.max.x - 58.0 + k as f32 * 32.0, rr.center().y), vec2(28.0, 28.0));
                        let enabled = (*d < 0 && i > 0) || (*d > 0 && i + 1 < n);
                        let (hov, clk) = hit(ui, ar);
                        if enabled && hov {
                            ui.painter().rect_filled(ar, 4.0, pal.hover);
                        }
                        ui.painter().text(ar.center(), Align2::CENTER_CENTER, *glyph, icon_id(12.0), if enabled { pal.text } else { pal.text_dim.gamma_multiply(0.4) });
                        if clk && enabled {
                            move_req = Some((i, *d));
                        }
                        if hov {
                            arrow_hit = true;
                        }
                    }
                    if resp.clicked() && !arrow_hit {
                        c.menu_items[i].show = !show;
                    }
                }
            });
            // Live preview of the resulting menu.
            ui.vertical(|ui| {
                ui.label(egui::RichText::new("Preview").size(12.0).color(pal.text_dim));
                ui.add_space(4.0);
                menu_preview(ui, c, &pal);
            });
        });
        if let Some((i, d)) = move_req {
            let j = (i as isize + d) as usize;
            c.menu_items.swap(i, j);
        }
    }

    fn apply_settings(&mut self, old: Config, new: Config, reqs: Vec<Req>) {
        let ctx = self.ctx.clone();
        let changed = serde_json::to_string(&old).ok() != serde_json::to_string(&new).ok();
        if changed {
            self.cfg = new;
            self.cfg.apply_globals();
            self.mark_cfg();
            if old.theme != self.cfg.theme || old.accent != self.cfg.accent {
                let d = match self.cfg.theme {
                    ThemePref::System => crate::shell::system_uses_dark(),
                    ThemePref::Dark => true,
                    ThemePref::Light => false,
                };
                self.set_dark(d);
            }
            if old.compact != self.cfg.compact {
                crate::theme::apply(&ctx, &self.pal, self.cfg.compact);
            }
            if old.show_hidden != self.cfg.show_hidden {
                // Reuse the toggle (it re-filters every tab and the tree).
                self.cfg.show_hidden = old.show_hidden;
                self.act(crate::app::Act::ToggleHidden, &ctx);
            }
            if old.preview_pane != self.cfg.preview_pane {
                self.pane = None;
            }
        }
        for r in reqs {
            match r {
                Req::SetDefault => self.dialog = Some(crate::app::Dialog::ConfirmDefault),
                Req::UnsetDefault => {
                    crate::shell::unset_default_explorer();
                    self.cfg.default_explorer = false;
                    self.mark_cfg();
                    self.toast("Windows File Explorer restored as default", false);
                }
                Req::OpenSettingsFolder => {
                    let _ = std::fs::create_dir_all(Config::dir());
                    let _ = crate::shell::open(&Config::dir());
                }
                Req::ResetAll => {
                    let pins = std::mem::take(&mut self.cfg.pins);
                    let def = self.cfg.default_explorer;
                    let mut c = Config::default();
                    c.pins = pins;
                    c.default_explorer = def;
                    let old = self.cfg.clone();
                    self.cfg = old.clone();
                    self.apply_settings(old, c, vec![]);
                    self.toast("Settings reset to defaults", false);
                }
            }
        }
        if self.tabs.iter().any(|t| t.loc == Location::Settings) {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}

/// Draws a non-interactive picture of the context menu the current layout produces.
fn menu_preview(ui: &mut Ui, c: &Config, pal: &Palette) {
    let items = c.menu_order();
    let row = 26.0;
    let w = 260.0;
    let mut h = 12.0 + items.len() as f32 * row + 8.0;
    if c.menu_icon_row {
        h += 40.0;
    } else {
        h += 4.0 * row + 8.0;
    }
    h += items.windows(2).filter(|p| p[0].group() != p[1].group()).count() as f32 * 9.0;
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter();
    p.add(egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 14.0, spread: 0.0, color: Color32::from_black_alpha(60) }.as_shape(r, 8.0));
    p.rect(r, 8.0, pal.popup, Stroke::new(1.0, pal.control_border));
    let mut y = r.min.y + 6.0;
    if c.menu_icon_row {
        for (k, gl) in [g::CUT, g::COPY, g::RENAME, g::DELETE].iter().enumerate() {
            p.text(pos2(r.min.x + 26.0 + k as f32 * 40.0, y + 17.0), Align2::CENTER_CENTER, *gl, icon_id(14.0), pal.text);
        }
        y += 34.0;
        p.hline(r.x_range().shrink(6.0), y + 2.0, Stroke::new(1.0, pal.separator));
        y += 6.0;
    } else {
        for (gl, l) in [(g::CUT, "Cut"), (g::COPY, "Copy"), (g::RENAME, "Rename"), (g::DELETE, "Delete")] {
            p.text(pos2(r.min.x + 20.0, y + row / 2.0), Align2::CENTER_CENTER, gl, icon_id(12.0), pal.text);
            p.text(pos2(r.min.x + 40.0, y + row / 2.0), Align2::LEFT_CENTER, l, FontId::proportional(12.0), pal.text);
            y += row;
        }
        p.hline(r.x_range().shrink(6.0), y + 3.0, Stroke::new(1.0, pal.separator));
        y += 8.0;
    }
    let mut last_group = None;
    for id in items {
        if last_group.is_some() && last_group != Some(id.group()) {
            p.hline(r.x_range().shrink(6.0), y + 4.0, Stroke::new(1.0, pal.separator));
            y += 9.0;
        }
        last_group = Some(id.group());
        p.text(pos2(r.min.x + 20.0, y + row / 2.0), Align2::CENTER_CENTER, crate::view::menu_glyph(id), icon_id(12.0), pal.text);
        p.text(pos2(r.min.x + 40.0, y + row / 2.0), Align2::LEFT_CENTER, id.label(), FontId::proportional(12.0), pal.text);
        if matches!(id, MenuId::OpenWith | MenuId::ConvertTo) {
            p.text(pos2(r.max.x - 14.0, y + row / 2.0), Align2::CENTER_CENTER, g::CHEVRON_R_SMALL, icon_id(8.0), pal.text_dim);
        }
        y += row;
    }
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Space (hold)", "Peek at the selected file"),
    ("Space (tap)", "Keep the preview open; tap again to close"),
    ("Space with 2 pictures", "Compare two pictures"),
    ("Middle-click a file", "Format ring (convert)"),
    ("Ctrl+click a folder", "Open in a new tab (sidebar and address bar)"),
    ("Ctrl+double-click / middle-click", "Open a folder in a new tab"),
    ("Ctrl+Enter", "Open the selected folder in a new tab"),
    ("Shift+right-click", "Classic menu with every app's commands"),
    ("F2", "Rename (Tab moves to the next item)"),
    ("Ctrl+T / Ctrl+W", "New tab / close tab"),
    ("Ctrl+Tab", "Next tab"),
    ("Ctrl+L, Alt+D, F4", "Type an address"),
    ("Ctrl+F, Ctrl+E, F3", "Search"),
    ("Alt+P", "Preview pane"),
    ("Ctrl+Shift+N", "New folder"),
    ("Ctrl+C / X / V", "Copy, cut, paste"),
    ("Ctrl+Shift+C", "Copy as path"),
    ("Ctrl+Z", "Undo"),
    ("Delete / Shift+Delete", "Recycle Bin / delete permanently"),
    ("Alt+Enter", "Properties"),
    ("Alt+Left / Alt+Right / Alt+Up", "Back, forward, up"),
    ("Ctrl+Shift+1 \u{2026} 5", "Change the view"),
    ("Ctrl+mouse wheel", "Change icon size"),
    ("Ctrl+,", "Settings"),
];

#[allow(dead_code)]
pub fn entry(id: MenuId, show: bool) -> MenuEntry {
    MenuEntry { id: id.key().into(), show }
}
