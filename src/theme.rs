//! Windows 11 File Explorer look: Segoe UI, Segoe Fluent Icons, Mica-like colors.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, Rounding, Stroke, Visuals};

/// Segoe Fluent Icons / Segoe MDL2 Assets code points.
pub mod g {
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const UP: &str = "\u{E74A}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const CHEVRON_R: &str = "\u{E76C}";
    pub const CHEVRON_D: &str = "\u{E70D}";
    pub const CHEVRON_U: &str = "\u{E70E}";
    pub const CHEVRON_R_SMALL: &str = "\u{E970}";
    pub const CHEVRON_D_SMALL: &str = "\u{E96E}";
    pub const SEARCH: &str = "\u{E721}";
    pub const ADD: &str = "\u{E710}";
    pub const CUT: &str = "\u{E8C6}";
    pub const COPY: &str = "\u{E8C8}";
    pub const PASTE: &str = "\u{E77F}";
    pub const RENAME: &str = "\u{E8AC}";
    pub const SHARE: &str = "\u{E72D}";
    pub const DELETE: &str = "\u{E74D}";
    pub const SORT: &str = "\u{E8CB}";
    pub const VIEW: &str = "\u{E8A9}";
    pub const MORE: &str = "\u{E712}";
    pub const CLOSE: &str = "\u{E711}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const HOME: &str = "\u{E80F}";
    pub const PIN: &str = "\u{E718}";
    pub const UNPIN: &str = "\u{E77A}";
    pub const PC: &str = "\u{E7F8}";
    pub const DETAILS: &str = "\u{E8FD}";
    pub const GRID: &str = "\u{E80A}";
    pub const LIST: &str = "\u{E8FD}";
    pub const PREVIEW_PANE: &str = "\u{E8A1}";
    pub const OPEN: &str = "\u{E8E5}";
    pub const OPEN_WITH: &str = "\u{E7AC}";
    pub const NEW_TAB: &str = "\u{EC6C}";
    pub const NEW_WINDOW: &str = "\u{E78B}";
    pub const PROPERTIES: &str = "\u{E946}";
    pub const TERMINAL: &str = "\u{E756}";
    pub const COPY_PATH: &str = "\u{E62F}";
    pub const CONVERT: &str = "\u{E8AB}";
    pub const ZIP: &str = "\u{F012}";
    pub const EXTRACT: &str = "\u{E8B7}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const SELECT_ALL: &str = "\u{E8B3}";
    pub const CLEAR_SEL: &str = "\u{E8E6}";
    pub const INVERT_SEL: &str = "\u{E746}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const DOC: &str = "\u{E8A5}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const VOLUME: &str = "\u{E767}";
    pub const MUTE: &str = "\u{E74F}";
    pub const ZOOM_IN: &str = "\u{E8A3}";
    pub const ZOOM_OUT: &str = "\u{E71F}";
    pub const FIT: &str = "\u{E9A6}";
    pub const COMPARE: &str = "\u{E89F}";
    pub const SLIDER: &str = "\u{E7FB}";
    pub const DIFF: &str = "\u{E9D9}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const REDO: &str = "\u{E7A6}";
    pub const CHECK: &str = "\u{E73E}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const INFO: &str = "\u{E946}";
    pub const RECYCLE: &str = "\u{E74D}";
    pub const STAR: &str = "\u{E734}";
    pub const BATCH: &str = "\u{E8AC}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const MORE_OPTIONS: &str = "\u{E712}";
    pub const MUSIC: &str = "\u{E8D6}";
    pub const KEYBOARD: &str = "\u{E765}";
    pub const COLOR: &str = "\u{E790}";
    pub const APP: &str = "\u{ECAA}";
    pub const IMAGE: &str = "\u{EB9F}";
    pub const ARROW_UP: &str = "\u{E74A}";
    pub const ARROW_DOWN: &str = "\u{E74B}";
    pub const RESET: &str = "\u{E777}";
    pub const GLOBE: &str = "\u{E774}";
    pub const CLOCK: &str = "\u{E823}";
    pub const PROJECT: &str = "\u{E8F1}";
    pub const FILE_ADD: &str = "\u{E8E5}";
    pub const FOLDER_ADD: &str = "\u{E8F4}";
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub mica: Color32,
    pub toolbar: Color32,
    pub content: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub selected_hover: Color32,
    pub selected_border: Color32,
    pub separator: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub control: Color32,
    pub control_border: Color32,
    pub popup: Color32,
    pub overlay: Color32,
    pub danger: Color32,
    pub ok: Color32,
}

/// Accent chosen in Settings > Appearance (None = follow Windows).
pub static ACCENT_OVERRIDE: std::sync::Mutex<Option<[u8; 3]>> = std::sync::Mutex::new(None);

pub fn palette(dark: bool) -> Palette {
    let over = *ACCENT_OVERRIDE.lock().unwrap();
    let acc = over.or_else(crate::shell::accent_color).map(|[r, g, b]| Color32::from_rgb(r, g, b));
    if dark {
        let accent = acc.map(|c| lighten(c, 0.35)).unwrap_or(Color32::from_rgb(0x60, 0xCD, 0xFF));
        Palette {
            dark,
            mica: Color32::from_rgb(0x20, 0x20, 0x20),
            toolbar: Color32::from_rgb(0x2C, 0x2C, 0x2C),
            content: Color32::from_rgb(0x19, 0x19, 0x19),
            text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            text_dim: Color32::from_rgb(0xC5, 0xC5, 0xC5),
            hover: Color32::from_rgb(0x2D, 0x2D, 0x2D),
            selected: Color32::from_rgb(0x41, 0x41, 0x41),
            selected_hover: Color32::from_rgb(0x4A, 0x4A, 0x4A),
            selected_border: Color32::from_rgb(0x60, 0x60, 0x60),
            separator: Color32::from_rgb(0x3A, 0x3A, 0x3A),
            accent,
            accent_text: Color32::BLACK,
            control: Color32::from_rgb(0x37, 0x37, 0x37),
            control_border: Color32::from_rgb(0x45, 0x45, 0x45),
            popup: Color32::from_rgb(0x2C, 0x2C, 0x2C),
            overlay: Color32::from_black_alpha(150),
            danger: Color32::from_rgb(0xFF, 0x99, 0xA4),
            ok: Color32::from_rgb(0x6C, 0xCB, 0x5F),
        }
    } else {
        let accent = acc.map(|c| darken(c, 0.1)).unwrap_or(Color32::from_rgb(0x00, 0x5F, 0xB8));
        Palette {
            dark,
            mica: Color32::from_rgb(0xEE, 0xF4, 0xF9),
            toolbar: Color32::from_rgb(0xF7, 0xF9, 0xFC),
            content: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            text: Color32::from_rgb(0x1A, 0x1A, 0x1A),
            text_dim: Color32::from_rgb(0x5F, 0x5F, 0x5F),
            hover: Color32::from_rgb(0xE5, 0xF3, 0xFF),
            selected: Color32::from_rgb(0xCC, 0xE8, 0xFF),
            selected_hover: Color32::from_rgb(0xBE, 0xE1, 0xFF),
            selected_border: Color32::from_rgb(0x99, 0xD1, 0xFF),
            separator: Color32::from_rgb(0xE5, 0xE5, 0xE5),
            accent,
            accent_text: Color32::WHITE,
            control: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            control_border: Color32::from_rgb(0xE0, 0xE0, 0xE0),
            popup: Color32::from_rgb(0xF9, 0xF9, 0xF9),
            overlay: Color32::from_black_alpha(110),
            danger: Color32::from_rgb(0xC4, 0x2B, 0x1C),
            ok: Color32::from_rgb(0x0F, 0x7B, 0x0F),
        }
    }
}

fn lighten(c: Color32, t: f32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * t) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}
fn darken(c: Color32, t: f32) -> Color32 {
    let f = |v: u8| (v as f32 * (1.0 - t)) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

pub fn icon_font() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub fn icon_id(size: f32) -> FontId {
    FontId::new(size, icon_font())
}

fn read_font(name: &str) -> Option<Vec<u8>> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    std::fs::read(format!("{}\\Fonts\\{}", dir, name)).ok()
}

/// Core fonts, loaded synchronously (small, needed for the first frame).
pub fn base_fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut prop: Vec<String> = Vec::new();
    if let Some(b) = read_font("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), FontData::from_owned(b));
        prop.push("segoe".into());
    }
    for (k, f) in [("segsym", "seguisym.ttf"), ("seghist", "seguihis.ttf")] {
        if let Some(b) = read_font(f) {
            fonts.font_data.insert(k.into(), FontData::from_owned(b));
        }
    }
    let icon = read_font("SegoeIcons.ttf").or_else(|| read_font("segmdl2.ttf"));
    if let Some(b) = icon {
        fonts.font_data.insert("fluent".into(), FontData::from_owned(b));
    }
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut p = prop.clone();
    p.extend(defaults.iter().cloned());
    p.push("segsym".into());
    p.retain(|k| fonts.font_data.contains_key(k));
    fonts.families.insert(FontFamily::Proportional, p.clone());
    let mut mono: Vec<String> = Vec::new();
    if let Some(b) = read_font("CascadiaMono.ttf").or_else(|| read_font("consola.ttf")) {
        fonts.font_data.insert("mono".into(), FontData::from_owned(b));
        mono.push("mono".into());
    }
    mono.extend(fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default());
    mono.extend(p.iter().cloned());
    fonts.families.insert(FontFamily::Monospace, mono);
    let mut ic = vec!["fluent".to_string()];
    ic.extend(p);
    ic.retain(|k| fonts.font_data.contains_key(k));
    fonts.families.insert(icon_font(), ic);
    fonts
}

/// Adds big CJK / Indic / emoji fallback fonts. Run off the UI thread; applied after first paint.
pub fn with_fallback_fonts(mut fonts: FontDefinitions) -> FontDefinitions {
    let extras = [
        ("yahei", "msyh.ttc"),
        ("yugothic", "YuGothM.ttc"),
        ("malgun", "malgun.ttf"),
        ("nirmala", "Nirmala.ttf"),
        ("ebrima", "ebrima.ttf"),
        ("emoji", "seguiemj.ttf"),
    ];
    let mut added = Vec::new();
    for (k, f) in extras {
        if let Some(b) = read_font(f) {
            fonts.font_data.insert(k.into(), FontData::from_owned(b));
            added.push(k.to_string());
        }
    }
    for fam in [FontFamily::Proportional, FontFamily::Monospace, icon_font()] {
        if let Some(v) = fonts.families.get_mut(&fam) {
            v.extend(added.iter().cloned());
        }
    }
    fonts
}

pub fn apply(ctx: &egui::Context, p: &Palette, compact: bool) {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.content;
    v.window_fill = p.popup;
    v.extreme_bg_color = p.control;
    v.faint_bg_color = p.hover;
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.accent.linear_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.hyperlink_color = p.accent;
    v.window_rounding = Rounding::same(8.0);
    v.menu_rounding = Rounding::same(8.0);
    v.window_stroke = Stroke::new(1.0, p.control_border);
    v.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 45 }),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 6.0),
        blur: 16.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.dark { 100 } else { 40 }),
    };
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = Rounding::same(4.0);
        w.fg_stroke = Stroke::new(1.0, p.text);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.separator);
    v.widgets.inactive.bg_fill = p.control;
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_fill = p.hover;
    v.widgets.hovered.weak_bg_fill = if p.dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(10) };
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.bg_fill = p.selected;
    v.widgets.active.weak_bg_fill = if p.dark { Color32::from_white_alpha(10) } else { Color32::from_black_alpha(7) };
    v.widgets.active.bg_stroke = Stroke::NONE;
    v.widgets.active.expansion = 0.0;
    v.widgets.open.weak_bg_fill = if p.dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(10) };
    v.text_cursor.stroke = Stroke::new(1.5, p.text);
    v.striped = false;
    v.slider_trailing_fill = true;
    ctx.set_visuals(v);

    ctx.style_mut(|s| {
        use egui::TextStyle::*;
        let body = 12.5;
        s.text_styles = [
            (Heading, FontId::new(20.0, FontFamily::Proportional)),
            (Body, FontId::new(body, FontFamily::Proportional)),
            (Monospace, FontId::new(12.5, FontFamily::Monospace)),
            (Button, FontId::new(body, FontFamily::Proportional)),
            (Small, FontId::new(11.0, FontFamily::Proportional)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(4.0, 2.0);
        s.spacing.button_padding = egui::vec2(10.0, if compact { 3.0 } else { 5.0 });
        s.spacing.menu_margin = egui::Margin::same(4.0);
        s.spacing.interact_size.y = 24.0;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.scroll.floating_allocated_width = 0.0;
        s.spacing.scroll.bar_width = 8.0;
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.6;
        s.animation_time = 0.12;
    });
}
