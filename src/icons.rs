//! Asynchronous icon / thumbnail / type-name cache backed by the Windows shell.
//! Requests are served LIFO (most recently drawn first) by background COM threads,
//! so the visible rows always resolve first, even in 100k item folders.

use crate::fsmodel::{Entry, ATTR_READONLY, ATTR_SYSTEM};
use crate::shell::{self, IconSource};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum IconKey {
    Ext(String, u8),
    Path(PathBuf, u8),
    Folder(u8),
    Thumb(PathBuf, u16),
}

/// Size classes for the system image list.
pub const SZ_SMALL: u8 = 0; // 16/32 px depending on DPI
pub const SZ_XL: u8 = 1; // 48
pub const SZ_JUMBO: u8 = 2; // 256

enum Slot {
    Pending,
    Ready(TextureHandle),
    Failed,
}

struct Queue {
    items: Mutex<Vec<(IconKey, u64)>>,
    cv: Condvar,
}

enum Resp {
    Image(IconKey, Option<shell::Rgba>),
    TypeName(String, String),
}

pub struct IconCache {
    map: HashMap<IconKey, Slot>,
    pub type_names: HashMap<String, String>,
    type_pending: std::collections::HashSet<String>,
    icon_q: Arc<Queue>,
    thumb_q: Arc<Queue>,
    type_tx: Sender<String>,
    rx: Receiver<Resp>,
    generation: Arc<std::sync::atomic::AtomicU64>,
    small_shil: i32,
    /// Most recent thumbnail of any size per file, used as an instant preview placeholder.
    latest_thumb: HashMap<PathBuf, TextureHandle>,
}

impl IconCache {
    pub fn new(ctx: &Context) -> Self {
        let (tx, rx) = channel::<Resp>();
        let icon_q = Arc::new(Queue { items: Mutex::new(Vec::new()), cv: Condvar::new() });
        let thumb_q = Arc::new(Queue { items: Mutex::new(Vec::new()), cv: Condvar::new() });
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let ppp = ctx.pixels_per_point();
        let small_shil = if ppp > 1.25 { shell::SHIL_LARGE_ } else { shell::SHIL_SMALL_ };

        for i in 0..2 {
            let q = icon_q.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name(format!("icons-{}", i))
                .spawn(move || {
                    shell::com_init_sta();
                    worker(q, tx, ctx, small_shil, None);
                })
                .ok();
        }
        for i in 0..4 {
            let q = thumb_q.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            let g = generation.clone();
            std::thread::Builder::new()
                .name(format!("thumbs-{}", i))
                .spawn(move || {
                    // MTA: thumbnail handlers (video, Office...) marshal calls across
                    // apartments, which deadlocks an STA thread that pumps no messages.
                    shell::com_init_mta();
                    worker(q, tx, ctx, small_shil, Some(g));
                })
                .ok();
        }
        let (type_tx, type_rx) = channel::<String>();
        {
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("typenames".into())
                .spawn(move || {
                    shell::com_init_sta();
                    while let Ok(ext) = type_rx.recv() {
                        let n = shell::type_name(&ext);
                        let _ = tx.send(Resp::TypeName(ext, n));
                        ctx.request_repaint();
                    }
                })
                .ok();
        }
        IconCache {
            map: HashMap::new(),
            type_names: HashMap::new(),
            type_pending: Default::default(),
            icon_q,
            thumb_q,
            type_tx,
            rx,
            generation,
            small_shil,
            latest_thumb: HashMap::new(),
        }
    }

    pub fn small_shil(&self) -> i32 {
        self.small_shil
    }

    /// Upload finished images as textures. Call once per frame.
    pub fn pump(&mut self, ctx: &Context) {
        let start = std::time::Instant::now();
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Resp::Image(k, img) => {
                    let slot = match img {
                        Some(img) => {
                            let ci = if img.premultiplied {
                                ColorImage::from_rgba_premultiplied([img.w, img.h], &img.px)
                            } else {
                                ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.px)
                            };
                            let opts = TextureOptions {
                                magnification: egui::TextureFilter::Linear,
                                minification: egui::TextureFilter::Linear,
                                wrap_mode: egui::TextureWrapMode::ClampToEdge,
                                mipmap_mode: Some(egui::TextureFilter::Linear),
                            };
                            let t = ctx.load_texture(format!("{:?}", k), ci, opts);
                            if let IconKey::Thumb(p, _) = &k {
                                self.latest_thumb.insert(p.clone(), t.clone());
                            }
                            Slot::Ready(t)
                        }
                        None => Slot::Failed,
                    };
                    self.map.insert(k, slot);
                }
                Resp::TypeName(ext, name) => {
                    self.type_pending.remove(&ext);
                    self.type_names.insert(ext, name);
                }
            }
            if start.elapsed().as_millis() > 6 {
                ctx.request_repaint();
                break;
            }
        }
        if self.map.len() > 6000 {
            // Drop thumbnails first; icons are cheap and few.
            self.map.retain(|k, _| !matches!(k, IconKey::Thumb(..)));
            self.latest_thumb.clear();
        }
    }

    /// Invalidate pending thumbnail work (e.g. after navigating away).
    pub fn new_generation(&mut self) {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.thumb_q.items.lock().unwrap().clear();
        self.map.retain(|_, v| !matches!(v, Slot::Pending));
    }

    pub fn get(&mut self, key: &IconKey) -> Option<TextureHandle> {
        match self.map.get(key) {
            Some(Slot::Ready(t)) => Some(t.clone()),
            Some(Slot::Pending) | Some(Slot::Failed) => None,
            None => {
                self.map.insert(key.clone(), Slot::Pending);
                let q = if matches!(key, IconKey::Thumb(..)) { &self.thumb_q } else { &self.icon_q };
                let g = self.generation.load(std::sync::atomic::Ordering::Relaxed);
                q.items.lock().unwrap().push((key.clone(), g));
                q.cv.notify_one();
                None
            }
        }
    }

    /// Any thumbnail already decoded for `path`; otherwise queue a 256 px one.
    pub fn quick_thumb(&mut self, path: &std::path::Path) -> Option<TextureHandle> {
        if let Some(t) = self.latest_thumb.get(path) {
            return Some(t.clone());
        }
        self.get(&IconKey::Thumb(path.to_path_buf(), 256))
    }

    pub fn failed(&self, key: &IconKey) -> bool {
        matches!(self.map.get(key), Some(Slot::Failed))
    }

    pub fn forget(&mut self, key: &IconKey) {
        self.map.remove(key);
    }

    pub fn key_for(e: &Entry, size: u8) -> IconKey {
        if e.is_dir {
            // Customised folders (desktop.ini) carry the read-only or system attribute.
            if e.attrs & (ATTR_READONLY | ATTR_SYSTEM) != 0 {
                IconKey::Path(e.path.clone(), size)
            } else {
                IconKey::Folder(size)
            }
        } else if matches!(e.ext.as_str(), "exe" | "lnk" | "ico" | "url" | "cpl" | "msc" | "scr" | "appref-ms" | "cur" | "ani") {
            IconKey::Path(e.path.clone(), size)
        } else {
            IconKey::Ext(e.ext.clone(), size)
        }
    }

    pub fn icon_for(&mut self, e: &Entry, size: u8) -> Option<TextureHandle> {
        let k = Self::key_for(e, size);
        if let Some(t) = self.get(&k) {
            return Some(t);
        }
        // While a per-file icon loads (or if the shell has none), show the generic one.
        match k {
            IconKey::Path(..) if e.is_dir => self.get(&IconKey::Folder(size)),
            IconKey::Path(..) => self.get(&IconKey::Ext(e.ext.clone(), size)),
            _ => None,
        }
    }

    pub fn type_name(&mut self, e: &Entry) -> String {
        if e.is_dir {
            return "File folder".into();
        }
        if e.ext.is_empty() {
            return "File".into();
        }
        if let Some(n) = self.type_names.get(&e.ext) {
            if !n.is_empty() {
                return n.clone();
            }
            return format!("{} File", e.ext.to_uppercase());
        }
        if self.type_pending.insert(e.ext.clone()) {
            let _ = self.type_tx.send(e.ext.clone());
        }
        format!("{} File", e.ext.to_uppercase())
    }

    pub fn has_thumbnail(ext: &str) -> bool {
        matches!(
            ext,
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "heic" | "heif" | "avif" | "jfif"
                | "ico" | "jxr" | "dng" | "cr2" | "nef" | "arw" | "raf" | "orf" | "rw2" | "psd" | "svg"
                | "mp4" | "mkv" | "mov" | "avi" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg" | "3gp" | "ts" | "flv"
                | "pdf" | "mp3" | "flac" | "m4a" | "wma"
                | "docx" | "xlsx" | "pptx"
        )
    }
}

fn worker(q: Arc<Queue>, tx: Sender<Resp>, ctx: Context, small_shil: i32, gen: Option<Arc<std::sync::atomic::AtomicU64>>) {
    loop {
        let (key, g) = {
            let mut items = q.items.lock().unwrap();
            while items.is_empty() {
                items = q.cv.wait(items).unwrap();
            }
            items.pop().unwrap()
        };
        if let Some(cur) = &gen {
            if cur.load(std::sync::atomic::Ordering::Relaxed) != g {
                continue;
            }
        }
        let shil = |s: u8| match s {
            SZ_SMALL => small_shil,
            SZ_XL => shell::SHIL_XL_,
            _ => shell::SHIL_JUMBO_,
        };
        let img = match &key {
            IconKey::Ext(e, s) => shell::icon(IconSource::Ext(e), shil(*s)),
            IconKey::Folder(s) => shell::icon(IconSource::Folder, shil(*s)),
            IconKey::Path(p, s) => shell::icon(IconSource::Path(p), shil(*s)),
            IconKey::Thumb(p, px) => shell::shell_image(p, *px as i32, true),
        };
        if tx.send(Resp::Image(key, img)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}
