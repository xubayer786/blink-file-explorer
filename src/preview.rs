//! DirectLook: instant previews of images, video, audio, PDFs, code, archives,
//! spreadsheets and documents, plus the two-image compare view.
//! Static previews are decoded off-thread, cached and prefetched on selection,
//! so pressing Space shows them on the very next frame.

use crate::fsmodel::Entry;
use crate::icons::{IconCache, IconKey, SZ_SMALL};
use crate::media::Player;
use crate::pdf::{PdfResp, PdfViewer};
use crate::theme::{g, icon_id, Palette};
use crate::util::{fmt_duration, fmt_size, fmt_time};
use egui::{
    pos2, vec2, Align2, Color32, ColorImage, Context, FontId, Pos2, Rect, Response, Rounding, Sense, Stroke, TextureHandle,
    TextureOptions, Ui, Vec2,
};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

// ------------------------------------------------------------------ kinds

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Image,
    Text,
    Archive,
    Pdf,
    Media,
    Sheet,
    Doc,
    Folder,
    Other,
}

pub const IMAGE_EXT: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "gif", "bmp", "webp", "tif", "tiff", "ico", "tga", "qoi", "pbm", "pgm", "ppm", "pnm",
];
/// Decoded through the Windows imaging/thumbnail stack (codecs installed on the PC).
pub const SHELL_IMAGE_EXT: &[&str] = &[
    "heic", "heif", "avif", "jxr", "wdp", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "psd", "svg", "jxl",
];
pub const MEDIA_EXT: &[&str] = &[
    "mp4", "m4v", "mkv", "mov", "avi", "wmv", "webm", "mpg", "mpeg", "3gp", "ts", "mts", "m2ts", "flv", "asf", "mp3",
    "wav", "flac", "m4a", "aac", "wma", "ogg", "opus", "aiff", "aif", "amr", "ac3",
];
pub const AUDIO_EXT: &[&str] =
    &["mp3", "wav", "flac", "m4a", "aac", "wma", "ogg", "opus", "aiff", "aif", "amr", "ac3"];
pub const ARCHIVE_EXT: &[&str] = &["zip", "tar", "gz", "tgz", "jar", "apk", "nupkg", "epub", "vsix", "whl", "crate"];
pub const SHEET_EXT: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv"];
pub const DOC_EXT: &[&str] = &["docx", "docm", "odt"];
pub const TEXT_EXT: &[&str] = &[
    "txt", "md", "markdown", "log", "ini", "cfg", "conf", "toml", "yaml", "yml", "json", "jsonc", "xml", "html", "htm",
    "css", "scss", "less", "js", "mjs", "cjs", "ts", "tsx", "jsx", "vue", "svelte", "rs", "c", "h", "cpp", "cc", "hpp",
    "cs", "java", "kt", "kts", "go", "py", "pyw", "rb", "php", "pl", "lua", "sh", "bash", "zsh", "ps1", "psm1", "bat",
    "cmd", "sql", "r", "swift", "m", "mm", "dart", "scala", "clj", "hs", "ex", "exs", "erl", "fs", "vb", "gradle",
    "cmake", "make", "mk", "dockerfile", "gitignore", "gitattributes", "editorconfig", "env", "properties", "csproj",
    "sln", "vcxproj", "props", "targets", "xaml", "plist", "srt", "vtt", "ass", "tex", "bib", "rst", "adoc", "diff",
    "patch", "lock", "nfo", "reg", "inf", "asm", "s", "zig", "nim", "v", "sv", "vhd", "glsl", "hlsl", "wgsl", "proto",
    "graphql", "gql", "tf", "hcl", "rtf",
];

pub fn kind_of(e: &Entry) -> Kind {
    if e.is_dir {
        return Kind::Folder;
    }
    let x = e.ext.as_str();
    if IMAGE_EXT.contains(&x) || SHELL_IMAGE_EXT.contains(&x) {
        Kind::Image
    } else if MEDIA_EXT.contains(&x) {
        Kind::Media
    } else if x == "pdf" {
        Kind::Pdf
    } else if ARCHIVE_EXT.contains(&x) || e.name.to_lowercase().ends_with(".tar.gz") {
        Kind::Archive
    } else if SHEET_EXT.contains(&x) {
        Kind::Sheet
    } else if DOC_EXT.contains(&x) {
        Kind::Doc
    } else if TEXT_EXT.contains(&x) || x.is_empty() {
        Kind::Text
    } else {
        Kind::Other
    }
}

pub fn is_video(e: &Entry) -> bool {
    !e.is_dir && MEDIA_EXT.contains(&e.ext.as_str()) && !AUDIO_EXT.contains(&e.ext.as_str())
}

pub fn is_image(e: &Entry) -> bool {
    !e.is_dir && (IMAGE_EXT.contains(&e.ext.as_str()) || SHELL_IMAGE_EXT.contains(&e.ext.as_str()))
}

// ------------------------------------------------------------------ loaded data

pub struct ImageData {
    pub frames: Vec<(TextureHandle, u32)>,
    pub w: u32,
    pub h: u32,
    pub has_alpha: bool,
    pub pixels: Option<Arc<ColorImage>>,
    pub note: String,
}

pub struct TextData {
    pub lines: Vec<Vec<(String, Color32)>>,
    pub truncated: bool,
    pub lang: String,
    pub encoding: &'static str,
}

pub struct ArchEntry {
    pub name: String,
    pub size: u64,
    pub packed: u64,
    pub is_dir: bool,
    pub ext: String,
}

pub struct ArchiveData {
    pub entries: Vec<ArchEntry>,
    pub total: u64,
    pub files: usize,
    pub kind: &'static str,
}

pub struct TableData {
    pub sheets: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

pub struct FolderData {
    pub files: usize,
    pub dirs: usize,
    pub size: u64,
}

#[derive(Clone)]
pub enum Content {
    Loading,
    Image(Arc<ImageData>),
    Text(Arc<TextData>),
    Archive(Arc<ArchiveData>),
    Table(Arc<TableData>),
    Doc(Arc<Vec<String>>),
    Folder(Arc<FolderData>),
    Shell(Option<TextureHandle>),
    Error(String),
}

enum Loaded {
    Image { frames: Vec<(ColorImage, u32)>, w: u32, h: u32, has_alpha: bool, note: String },
    Text(TextData),
    Archive(ArchiveData),
    Table(TableData),
    Doc(Vec<String>),
    Folder(FolderData),
    Shell(Option<ColorImage>),
    Error(String),
}

fn rgba_to_color(img: crate::shell::Rgba) -> ColorImage {
    if img.premultiplied {
        ColorImage::from_rgba_premultiplied([img.w, img.h], &img.px)
    } else {
        ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.px)
    }
}

const MAX_SIDE: u32 = 4096;

fn load_image(path: &Path, ext: &str) -> Loaded {
    use image::{AnimationDecoder, ImageDecoder};
    if IMAGE_EXT.contains(&ext) {
        let r = (|| -> Result<Loaded, String> {
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let br = std::io::BufReader::new(f);
            let reader = image::ImageReader::new(br).with_guessed_format().map_err(|e| e.to_string())?;
            let fmt = reader.format();
            if fmt == Some(image::ImageFormat::Gif) {
                let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
                let dec = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
                let (w, h) = dec.dimensions();
                let mut frames = Vec::new();
                let mut budget: u64 = 400_000_000;
                for fr in dec.into_frames() {
                    let fr = fr.map_err(|e| e.to_string())?;
                    let (n, d) = fr.delay().numer_denom_ms();
                    let delay = if d == 0 { 100 } else { (n / d).max(20) };
                    let buf = fr.into_buffer();
                    let ci = ColorImage::from_rgba_unmultiplied([buf.width() as usize, buf.height() as usize], buf.as_raw());
                    budget = budget.saturating_sub((w * h * 4) as u64);
                    frames.push((ci, delay));
                    if budget == 0 || frames.len() >= 500 {
                        break;
                    }
                }
                if frames.is_empty() {
                    return Err("empty gif".into());
                }
                let note = if frames.len() > 1 { format!("{} frames", frames.len()) } else { String::new() };
                return Ok(Loaded::Image { frames, w, h, has_alpha: true, note });
            }
            let mut dec = reader.into_decoder().map_err(|e| e.to_string())?;
            let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
            let mut img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
            img.apply_orientation(orient);
            let (ow, oh) = (img.width(), img.height());
            let has_alpha = img.color().has_alpha();
            if ow.max(oh) > MAX_SIDE {
                img = img.thumbnail(MAX_SIDE, MAX_SIDE);
            }
            let rgba = img.to_rgba8();
            let ci = ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
            Ok(Loaded::Image { frames: vec![(ci, 0)], w: ow, h: oh, has_alpha, note: String::new() })
        })();
        if let Ok(l) = r {
            return l;
        }
    }
    // HEIC, RAW, PSD, SVG, AVIF...: Windows codecs through the thumbnail pipeline.
    match crate::shell::shell_image(path, 2048, true) {
        Some(img) => {
            let (w, h) = (img.w as u32, img.h as u32);
            Loaded::Image { frames: vec![(rgba_to_color(img), 0)], w, h, has_alpha: false, note: "Preview via Windows codec".into() }
        }
        None => Loaded::Shell(crate::shell::shell_image(path, 512, false).map(rgba_to_color)),
    }
}

struct Syn {
    ss: syntect::parsing::SyntaxSet,
    ts: syntect::highlighting::ThemeSet,
}
fn syn() -> &'static Syn {
    static S: OnceLock<Syn> = OnceLock::new();
    S.get_or_init(|| Syn {
        ss: syntect::parsing::SyntaxSet::load_defaults_newlines(),
        ts: syntect::highlighting::ThemeSet::load_defaults(),
    })
}

/// Warm up the syntax highlighter in the background so the first code preview is instant.
pub fn warm_up() {
    std::thread::spawn(|| {
        let _ = syn();
    });
}

const TEXT_LIMIT: usize = 2 * 1024 * 1024;
const MAX_LINES: usize = 50_000;
const HL_LINES: usize = 4_000;

fn load_text(path: &Path, ext: &str, dark: bool) -> Loaded {
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return Loaded::Error(e.to_string()),
    };
    let mut buf = Vec::new();
    let _ = (&mut f).take(TEXT_LIMIT as u64).read_to_end(&mut buf);
    let truncated_bytes = f.metadata().map(|m| m.len() as usize > buf.len()).unwrap_or(false);
    let (text, encoding) = if buf.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = buf[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        (String::from_utf16_lossy(&u), "UTF-16 LE")
    } else if buf.starts_with(&[0xFE, 0xFF]) {
        let u: Vec<u16> = buf[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        (String::from_utf16_lossy(&u), "UTF-16 BE")
    } else {
        let probe = &buf[..buf.len().min(8192)];
        if probe.contains(&0) {
            return Loaded::Shell(crate::shell::shell_image(path, 512, false).map(rgba_to_color));
        }
        let b = if buf.starts_with(&[0xEF, 0xBB, 0xBF]) { &buf[3..] } else { &buf[..] };
        match std::str::from_utf8(b) {
            Ok(s) => (s.to_string(), "UTF-8"),
            Err(_) => (b.iter().map(|&c| c as char).collect::<String>(), "ANSI"),
        }
    };
    let s = syn();
    let first = text.lines().next().unwrap_or("");
    let syntax = s
        .ss
        .find_syntax_by_extension(ext)
        .or_else(|| match ext {
            "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "vue" | "svelte" | "jsonc" => s.ss.find_syntax_by_extension("js"),
            "toml" | "ini" | "cfg" | "conf" | "env" | "properties" | "editorconfig" | "gitignore" | "reg" | "inf" => {
                s.ss.find_syntax_by_extension("yaml")
            }
            "ps1" | "psm1" | "zsh" => s.ss.find_syntax_by_extension("sh"),
            "kt" | "kts" | "dart" | "swift" | "zig" | "v" | "wgsl" | "glsl" | "hlsl" => s.ss.find_syntax_by_extension("cpp"),
            "csproj" | "vcxproj" | "props" | "targets" | "xaml" | "plist" | "svg" => s.ss.find_syntax_by_extension("xml"),
            "scss" | "less" => s.ss.find_syntax_by_extension("css"),
            _ => None,
        })
        .or_else(|| s.ss.find_syntax_by_first_line(first))
        .unwrap_or_else(|| s.ss.find_syntax_plain_text());
    let theme_name = if dark { "base16-eighties.dark" } else { "InspiredGitHub" };
    let theme = s.ts.themes.get(theme_name).or_else(|| s.ts.themes.values().next()).unwrap();
    let mut hl = syntect::easy::HighlightLines::new(syntax, theme);
    let plain = if dark { Color32::from_rgb(0xD4, 0xD4, 0xD4) } else { Color32::from_rgb(0x24, 0x29, 0x2E) };
    let mut lines = Vec::new();
    let mut truncated = truncated_bytes;
    for (i, line) in syntect::util::LinesWithEndings::from(&text).enumerate() {
        if i >= MAX_LINES {
            truncated = true;
            break;
        }
        let line_trim = line.trim_end_matches(['\n', '\r']);
        let line_trim = line_trim.replace('\t', "    ");
        if i < HL_LINES && line.len() < 4000 && syntax.name != "Plain Text" {
            match hl.highlight_line(line, &s.ss) {
                Ok(ranges) => {
                    let spans: Vec<(String, Color32)> = ranges
                        .into_iter()
                        .map(|(st, t)| {
                            let c = st.foreground;
                            (t.trim_end_matches(['\n', '\r']).replace('\t', "    "), Color32::from_rgb(c.r, c.g, c.b))
                        })
                        .filter(|(t, _)| !t.is_empty())
                        .collect();
                    lines.push(spans);
                }
                Err(_) => lines.push(vec![(line_trim, plain)]),
            }
        } else {
            lines.push(vec![(line_trim, plain)]);
        }
    }
    Loaded::Text(TextData { lines, truncated, lang: syntax.name.clone(), encoding })
}

fn load_archive(path: &Path, name_lc: &str) -> Loaded {
    let r = (|| -> Result<ArchiveData, String> {
        let mut entries = Vec::new();
        let mut total = 0u64;
        let kind;
        if name_lc.ends_with(".tar") || name_lc.ends_with(".tar.gz") || name_lc.ends_with(".tgz") || name_lc.ends_with(".gz") {
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let rd: Box<dyn Read> = if name_lc.ends_with(".tar") {
                Box::new(std::io::BufReader::new(f))
            } else {
                Box::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)))
            };
            if name_lc.ends_with(".gz") && !name_lc.ends_with(".tar.gz") {
                // Single gzip stream (not a tarball).
                let inner = name_lc.trim_end_matches(".gz").to_string();
                let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                return Ok(ArchiveData {
                    entries: vec![ArchEntry { ext: crate::util::ext_lower(&inner), name: inner, size: 0, packed: size, is_dir: false }],
                    total: 0,
                    files: 1,
                    kind: "GZip",
                });
            }
            kind = if name_lc.ends_with(".tar") { "TAR" } else { "TAR.GZ" };
            let mut ar = tar::Archive::new(rd);
            for e in ar.entries().map_err(|e| e.to_string())? {
                let e = e.map_err(|e| e.to_string())?;
                let name = e.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                let size = e.header().size().unwrap_or(0);
                let is_dir = e.header().entry_type().is_dir();
                total += size;
                entries.push(ArchEntry { ext: crate::util::ext_lower(&name), name, size, packed: size, is_dir });
                if entries.len() >= 20000 {
                    break;
                }
            }
        } else {
            kind = "ZIP";
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
            for i in 0..z.len().min(20000) {
                if let Ok(e) = z.by_index_raw(i) {
                    let name = e.name().to_string();
                    total += e.size();
                    entries.push(ArchEntry {
                        ext: crate::util::ext_lower(&name),
                        is_dir: e.is_dir(),
                        size: e.size(),
                        packed: e.compressed_size(),
                        name,
                    });
                }
            }
        }
        let files = entries.iter().filter(|e| !e.is_dir).count();
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(ArchiveData { entries, total, files, kind })
    })();
    match r {
        Ok(a) => Loaded::Archive(a),
        Err(e) => Loaded::Error(format!("Can't read this archive: {}", e)),
    }
}

pub fn parse_csv(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut inq = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if inq {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    inq = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' {
            inq = true;
        } else if c == delim {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else if c != '\r' {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn load_sheet(path: &Path, ext: &str) -> Loaded {
    const MAX_R: usize = 1000;
    const MAX_C: usize = 60;
    if ext == "csv" || ext == "tsv" {
        let mut buf = Vec::new();
        if let Ok(f) = std::fs::File::open(path) {
            let _ = f.take(TEXT_LIMIT as u64).read_to_end(&mut buf);
        }
        let text = String::from_utf8_lossy(&buf);
        let mut rows = parse_csv(&text, if ext == "tsv" { '\t' } else { ',' });
        let truncated = rows.len() > MAX_R;
        rows.truncate(MAX_R);
        for r in rows.iter_mut() {
            r.truncate(MAX_C);
        }
        return Loaded::Table(TableData { sheets: vec![], rows, truncated });
    }
    use calamine::Reader;
    match calamine::open_workbook_auto(path) {
        Ok(mut wb) => {
            let sheets = wb.sheet_names().to_vec();
            let Some(first) = sheets.first().cloned() else {
                return Loaded::Error("Empty workbook".into());
            };
            match wb.worksheet_range(&first) {
                Ok(range) => {
                    let mut rows = Vec::new();
                    let mut truncated = false;
                    for (i, r) in range.rows().enumerate() {
                        if i >= MAX_R {
                            truncated = true;
                            break;
                        }
                        rows.push(r.iter().take(MAX_C).map(|c| c.to_string()).collect());
                    }
                    Loaded::Table(TableData { sheets, rows, truncated })
                }
                Err(e) => Loaded::Error(e.to_string()),
            }
        }
        Err(e) => Loaded::Error(format!("Can't open this workbook: {}", e)),
    }
}

/// Extracts paragraphs of text from a .docx / .odt (no external tools).
pub fn doc_paragraphs(path: &Path) -> Result<Vec<String>, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
    let (inner, para_end) = if z.by_name("word/document.xml").is_ok() {
        ("word/document.xml", "</w:p>")
    } else {
        ("content.xml", "</text:p>")
    };
    let mut xml = String::new();
    z.by_name(inner).map_err(|e| e.to_string())?.read_to_string(&mut xml).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for chunk in xml.split(para_end) {
        let mut s = String::new();
        let mut intag = false;
        let mut tag = String::new();
        for c in chunk.chars() {
            if c == '<' {
                intag = true;
                tag.clear();
            } else if c == '>' {
                intag = false;
                if tag.starts_with("w:tab") || tag.starts_with("text:tab") {
                    s.push('\t');
                } else if tag.starts_with("w:br") || tag.starts_with("text:line-break") {
                    s.push('\n');
                }
            } else if intag {
                tag.push(c);
            } else {
                s.push(c);
            }
        }
        let s = s
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        out.push(s);
    }
    while out.last().map(|s| s.trim().is_empty()).unwrap_or(false) {
        out.pop();
    }
    Ok(out)
}

fn load_folder(path: &Path) -> Loaded {
    let start = Instant::now();
    let (mut files, mut dirs, mut size) = (0usize, 0usize, 0u64);
    if let Ok(rd) = std::fs::read_dir(path) {
        for de in rd.flatten() {
            if let Ok(md) = de.metadata() {
                if md.is_dir() {
                    dirs += 1;
                } else {
                    files += 1;
                    size += md.len();
                }
            }
            if start.elapsed().as_millis() > 400 {
                break;
            }
        }
    }
    Loaded::Folder(FolderData { files, dirs, size })
}

fn load(entry: &Entry, dark: bool) -> Loaded {
    let p = &entry.path;
    match kind_of(entry) {
        Kind::Image => load_image(p, &entry.ext),
        Kind::Text => load_text(p, &entry.ext, dark),
        Kind::Archive => load_archive(p, &entry.lc),
        Kind::Sheet => load_sheet(p, &entry.ext),
        Kind::Doc => match doc_paragraphs(p) {
            Ok(v) => Loaded::Doc(v),
            Err(e) => Loaded::Error(e),
        },
        Kind::Folder => load_folder(p),
        Kind::Other => {
            // Unknown extension: show as text if it looks like text, else the shell thumbnail.
            if entry.size < TEXT_LIMIT as u64 {
                let mut head = [0u8; 4096];
                let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
                if n > 0 && !head[..n].contains(&0) && std::str::from_utf8(&head[..n.min(4000)]).is_ok() {
                    return load_text(p, &entry.ext, dark);
                }
            }
            Loaded::Shell(crate::shell::shell_image(p, 512, false).map(rgba_to_color))
        }
        Kind::Pdf | Kind::Media => Loaded::Shell(crate::shell::shell_image(p, 512, false).map(rgba_to_color)),
    }
}

// ------------------------------------------------------------------ cache / prefetch

pub struct Previewer {
    cache: VecDeque<(PathBuf, Option<std::time::SystemTime>, Content)>,
    inflight: HashMap<PathBuf, Receiver<Loaded>>,
    dark: bool,
}

impl Previewer {
    pub fn new(dark: bool) -> Self {
        Previewer { cache: VecDeque::new(), inflight: HashMap::new(), dark }
    }

    pub fn set_dark(&mut self, dark: bool) {
        if dark != self.dark {
            self.dark = dark;
            self.cache.retain(|(_, _, c)| !matches!(c, Content::Text(_)));
        }
    }

    pub fn request(&mut self, e: &Entry, ctx: &Context) {
        if self.inflight.contains_key(&e.path) || self.cache.iter().any(|(p, m, _)| p == &e.path && *m == e.modified) {
            return;
        }
        if self.inflight.len() > 6 {
            return;
        }
        let (tx, rx) = channel();
        let entry = e.clone();
        let ctx = ctx.clone();
        let dark = self.dark;
        std::thread::Builder::new()
            .name("preview-load".into())
            .spawn(move || {
                crate::shell::com_init_mta();
                let l = load(&entry, dark);
                let _ = tx.send(l);
                ctx.request_repaint();
            })
            .ok();
        self.inflight.insert(e.path.clone(), rx);
    }

    pub fn pump(&mut self, ctx: &Context, entries_mtime: impl Fn(&Path) -> Option<std::time::SystemTime>) {
        let mut done = Vec::new();
        for (p, rx) in self.inflight.iter() {
            if let Ok(l) = rx.try_recv() {
                done.push((p.clone(), l));
            }
        }
        for (p, l) in done {
            self.inflight.remove(&p);
            let content = to_content(l, ctx, &p);
            self.cache.retain(|(q, _, _)| q != &p);
            let m = entries_mtime(&p);
            self.cache.push_back((p, m, content));
            while self.cache.len() > 10 {
                self.cache.pop_front();
            }
        }
    }

    pub fn get(&self, p: &Path) -> Content {
        self.cache.iter().rev().find(|(q, _, _)| q == p).map(|(_, _, c)| c.clone()).unwrap_or(Content::Loading)
    }

    pub fn invalidate(&mut self, p: &Path) {
        self.cache.retain(|(q, _, _)| q != p);
    }
}

fn to_content(l: Loaded, ctx: &Context, p: &Path) -> Content {
    let name = p.to_string_lossy();
    match l {
        Loaded::Image { frames, w, h, has_alpha, note } => {
            let pixels = if frames.len() == 1 { Some(Arc::new(frames[0].0.clone())) } else { None };
            let opts = TextureOptions {
                magnification: egui::TextureFilter::Linear,
                minification: egui::TextureFilter::Linear,
                wrap_mode: egui::TextureWrapMode::ClampToEdge,
                mipmap_mode: Some(egui::TextureFilter::Linear),
            };
            let frames = frames
                .into_iter()
                .enumerate()
                .map(|(i, (ci, d))| (ctx.load_texture(format!("pv:{}:{}", name, i), ci, opts), d))
                .collect();
            Content::Image(Arc::new(ImageData { frames, w, h, has_alpha, pixels, note }))
        }
        Loaded::Text(t) => Content::Text(Arc::new(t)),
        Loaded::Archive(a) => Content::Archive(Arc::new(a)),
        Loaded::Table(t) => Content::Table(Arc::new(t)),
        Loaded::Doc(d) => Content::Doc(Arc::new(d)),
        Loaded::Folder(f) => Content::Folder(Arc::new(f)),
        Loaded::Shell(img) => Content::Shell(img.map(|ci| ctx.load_texture(format!("pvs:{}", name), ci, TextureOptions::LINEAR))),
        Loaded::Error(e) => Content::Error(e),
    }
}

// ------------------------------------------------------------------ stateful sessions

pub struct PdfState {
    pub viewer: PdfViewer,
    pub count: Option<u32>,
    pub page: u32,
    pub tex: Option<(u32, u32, TextureHandle)>,
    pub requested: Option<(u32, u32)>,
    pub error: Option<String>,
}

pub struct Session {
    pub entry: Entry,
    pub view: ImgView,
    pub pdf: Option<PdfState>,
    pub player: Option<Player>,
    pub opened: Instant,
    pub autoplay: bool,
    /// Set when the user clicks beside the picture in DirectLook (lightbox behaviour).
    pub close_requested: bool,
}

impl Session {
    pub fn new(entry: Entry, ctx: &Context, autoplay: bool) -> Session {
        let k = kind_of(&entry);
        let pdf = if k == Kind::Pdf {
            Some(PdfState { viewer: PdfViewer::open(entry.path.clone(), ctx.clone()), count: None, page: 0, tex: None, requested: None, error: None })
        } else {
            None
        };
        let player = if k == Kind::Media && autoplay { Some(Player::open(&entry.path, ctx, true)) } else { None };
        Session { entry, view: ImgView::default(), pdf, player, opened: Instant::now(), autoplay, close_requested: false }
    }
}

// ------------------------------------------------------------------ image view (zoom & pan)

#[derive(Default, Clone, Copy)]
pub struct ImgView {
    pub zoom: Option<f32>,
    pub pan: Vec2,
}

impl ImgView {
    pub fn rect(&self, area: Rect, img: Vec2) -> Rect {
        let fit = (area.width() / img.x).min(area.height() / img.y).min(1.0);
        let s = self.zoom.unwrap_or(fit);
        Rect::from_center_size(area.center() + self.pan, img * s)
    }
    pub fn scale(&self, area: Rect, img: Vec2) -> f32 {
        let fit = (area.width() / img.x).min(area.height() / img.y).min(1.0);
        self.zoom.unwrap_or(fit)
    }
    /// Wheel = zoom at cursor, drag = pan, double click = fit / 100%.
    pub fn interact(&mut self, ui: &Ui, area: Rect, resp: &Response, img: Vec2) {
        let s = self.scale(area, img);
        if resp.hovered() {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let mut f = zoom;
            if scroll != 0.0 {
                f *= (scroll * 0.004).exp();
            }
            if (f - 1.0).abs() > 1e-4 {
                let ns = (s * f).clamp(0.02, 40.0);
                let f = ns / s;
                if let Some(c) = resp.hover_pos() {
                    let center = area.center();
                    self.pan = (c - center) - (c - center - self.pan) * f;
                }
                self.zoom = Some(ns);
            }
        }
        if resp.dragged() {
            self.pan += resp.drag_delta();
            if self.zoom.is_none() {
                self.zoom = Some(s);
            }
        }
        if resp.double_clicked() {
            if self.zoom.is_some() {
                *self = ImgView::default();
            } else if let Some(c) = resp.hover_pos() {
                let center = area.center();
                let f = 1.0 / s;
                self.pan = (c - center) - (c - center) * f;
                self.zoom = Some(1.0);
            }
        }
    }
}

pub fn checkerboard(p: &egui::Painter, r: Rect, dark: bool) {
    let (a, b) = if dark { (Color32::from_gray(48), Color32::from_gray(60)) } else { (Color32::from_gray(255), Color32::from_gray(230)) };
    p.rect_filled(r, 0.0, a);
    let s = 10.0;
    let clip = p.clip_rect().intersect(r);
    if !clip.is_positive() {
        return;
    }
    let mut y = clip.min.y - ((clip.min.y - r.min.y) % s);
    while y < clip.max.y {
        let mut x = clip.min.x - ((clip.min.x - r.min.x) % s);
        while x < clip.max.x {
            let ix = ((x - r.min.x) / s).round() as i64;
            let iy = ((y - r.min.y) / s).round() as i64;
            if (ix + iy) % 2 == 0 {
                p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(s, s)).intersect(r), 0.0, b);
            }
            x += s;
        }
        y += s;
    }
}

fn current_frame(img: &ImageData, start: Instant) -> &TextureHandle {
    if img.frames.len() <= 1 {
        return &img.frames[0].0;
    }
    let total: u64 = img.frames.iter().map(|f| f.1 as u64).sum::<u64>().max(1);
    let mut t = start.elapsed().as_millis() as u64 % total;
    for (tex, d) in &img.frames {
        if t < *d as u64 {
            return tex;
        }
        t -= *d as u64;
    }
    &img.frames[0].0
}

// ------------------------------------------------------------------ rendering

pub struct Ctx<'a> {
    pub pal: &'a Palette,
    pub icons: &'a mut IconCache,
    pub compact: bool,
}

pub fn info_line(e: &Entry, content: &Content, icons: &mut IconCache, s: &Session) -> String {
    let mut parts = vec![icons.type_name(e)];
    if !e.is_dir {
        parts.push(fmt_size(e.size));
    }
    match content {
        Content::Image(i) => {
            parts.push(format!("{} × {}", i.w, i.h));
            if !i.note.is_empty() {
                parts.push(i.note.clone());
            }
        }
        Content::Text(t) => {
            parts.push(format!("{} lines{}", t.lines.len(), if t.truncated { "+" } else { "" }));
            parts.push(t.lang.clone());
            parts.push(t.encoding.to_string());
        }
        Content::Archive(a) => parts.push(format!("{} · {} files · {} uncompressed", a.kind, a.files, fmt_size(a.total))),
        Content::Table(t) => {
            if !t.sheets.is_empty() {
                parts.push(format!("{} sheet{}", t.sheets.len(), if t.sheets.len() == 1 { "" } else { "s" }));
            }
        }
        Content::Folder(f) => parts.push(format!("{} folders, {} files", f.dirs, f.files)),
        _ => {}
    }
    if let Some(p) = &s.pdf {
        if let Some(c) = p.count {
            parts.push(format!("{} page{}", c, if c == 1 { "" } else { "s" }));
        }
    }
    if let Some(pl) = &s.player {
        let i = pl.info();
        if i.has_video {
            parts.push(format!("{} × {}", i.width, i.height));
        }
        if pl.duration_ms() > 0 {
            parts.push(fmt_duration(pl.duration_ms()));
        }
    }
    parts.push(fmt_time(e.modified));
    parts.join("  ·  ")
}

/// Draws the preview body of `s` into `rect`. `big` = DirectLook overlay (vs. side pane).
pub fn show_body(ui: &mut Ui, rect: Rect, s: &mut Session, content: &Content, c: &mut Ctx, big: bool) {
    let pal = *c.pal;
    let ctx = ui.ctx().clone();
    // Lazily create the media player in the side pane.
    if kind_of(&s.entry) == Kind::Media && s.player.is_none() && big {
        s.player = Some(Player::open(&s.entry.path, &ctx, s.autoplay));
    }
    if let Some(player) = &mut s.player {
        show_player(ui, rect, player, content, &pal, big);
        return;
    }
    if let Some(pdf) = &mut s.pdf {
        show_pdf(ui, rect, pdf, &mut s.view, &pal, big);
        return;
    }
    match content {
        Content::Loading => {
            // Pictures: show the cached thumbnail at once, the sharp image replaces it.
            let thumb = if is_image(&s.entry) { c.icons.quick_thumb(&s.entry.path) } else { None };
            if let Some(t) = thumb {
                let sz = t.size_vec2();
                let sc = (rect.width() / sz.x).min(rect.height() / sz.y);
                let r = Rect::from_center_size(rect.center(), sz * sc);
                ui.painter_at(rect).image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                let resp = ui.interact(rect, ui.id().with("loading"), Sense::click());
                if big && resp.clicked() && !resp.interact_pointer_pos().map(|p| r.contains(p)).unwrap_or(true) {
                    s.close_requested = true;
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
            } else if s.opened.elapsed().as_millis() > 150 {
                ui.put(Rect::from_center_size(rect.center(), vec2(24.0, 24.0)), egui::Spinner::new().size(24.0));
            } else {
                ui.ctx().request_repaint();
            }
        }
        Content::Image(img) => {
            let id = ui.id().with("img").with(&s.entry.path);
            let resp = ui.interact(rect, id, Sense::click_and_drag());
            let size = vec2(img.w as f32, img.h as f32);
            s.view.interact(ui, rect, &resp, size);
            let r = s.view.rect(rect, size);
            // Clicking beside the picture closes DirectLook, like a photo lightbox.
            if big && resp.clicked() && !resp.interact_pointer_pos().map(|p| r.contains(p)).unwrap_or(true) {
                s.close_requested = true;
            }
            let painter = ui.painter_at(rect);
            if img.has_alpha {
                checkerboard(&painter, r, pal.dark);
            }
            let tex = current_frame(img, s.opened);
            painter.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            if img.frames.len() > 1 {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(15));
            }
            if s.view.zoom.is_some() {
                let pct = (s.view.scale(rect, size) * 100.0).round();
                let t = format!("{}%", pct);
                let tr = Rect::from_min_size(rect.right_bottom() - vec2(70.0, 34.0), vec2(60.0, 24.0));
                painter.rect_filled(tr, 6.0, Color32::from_black_alpha(150));
                painter.text(tr.center(), Align2::CENTER_CENTER, t, FontId::proportional(12.0), Color32::WHITE);
            }
        }
        Content::Text(t) => show_text(ui, rect, t, &pal),
        Content::Archive(a) => show_archive(ui, rect, a, c),
        Content::Table(t) => show_table(ui, rect, t, &pal),
        Content::Doc(d) => show_doc(ui, rect, d, &pal),
        Content::Folder(_) | Content::Shell(_) | Content::Error(_) => {
            let tex = match content {
                Content::Shell(t) => t.clone(),
                _ => None,
            };
            let icon = tex.or_else(|| c.icons.icon_for(&s.entry, crate::icons::SZ_JUMBO));
            let side = (rect.width().min(rect.height()) * 0.5).clamp(64.0, 256.0);
            let mut y = rect.center().y - side * 0.6;
            if let Some(t) = icon {
                let ts = t.size_vec2();
                let sc = (side / ts.x.max(ts.y)).min(if big { 2.0 } else { 1.0 });
                let r = Rect::from_center_size(pos2(rect.center().x, y + side / 2.0), ts * sc);
                ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            y += side + 16.0;
            let msg = match content {
                Content::Error(e) => e.clone(),
                Content::Folder(f) => format!("{} folders  ·  {} files  ·  {}", f.dirs, f.files, fmt_size(f.size)),
                _ => {
                    if big {
                        "No preview available for this file type. Press Enter to open it.".to_string()
                    } else {
                        String::new()
                    }
                }
            };
            ui.painter().text(pos2(rect.center().x, y), Align2::CENTER_TOP, msg, FontId::proportional(13.0), pal.text_dim);
        }
    }
}

fn show_text(ui: &mut Ui, rect: Rect, t: &TextData, pal: &Palette) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let bg = if pal.dark { Color32::from_rgb(0x1E, 0x1E, 0x1E) } else { Color32::from_rgb(0xFB, 0xFB, 0xFB) };
    child.painter().rect_filled(rect, 0.0, bg);
    let font = FontId::monospace(12.5);
    let row_h = child.fonts(|f| f.row_height(&font)) + 2.0;
    let gutter_w = (t.lines.len().max(1) as f32).log10().floor() * 8.0 + 30.0;
    egui::ScrollArea::both().drag_to_scroll(false).auto_shrink([false, false]).id_salt("text").show_rows(&mut child, row_h, t.lines.len(), |ui, range| {
        for i in range {
            let line = &t.lines[i];
            let mut job = egui::text::LayoutJob::default();
            for (s, col) in line {
                job.append(s, 0.0, egui::TextFormat { font_id: font.clone(), color: *col, ..Default::default() });
            }
            if line.is_empty() {
                job.append(" ", 0.0, egui::TextFormat { font_id: font.clone(), ..Default::default() });
            }
            ui.horizontal(|ui| {
                ui.set_height(row_h);
                let (r, _) = ui.allocate_exact_size(vec2(gutter_w, row_h), Sense::hover());
                ui.painter().text(
                    r.right_center() - vec2(10.0, 0.0),
                    Align2::RIGHT_CENTER,
                    (i + 1).to_string(),
                    font.clone(),
                    pal.text_dim.linear_multiply(0.6),
                );
                ui.label(job);
            });
        }
        if t.truncated {
            ui.add_space(8.0);
            ui.label(egui::RichText::new("   … preview truncated").color(pal.text_dim).italics());
        }
    });
}

fn show_doc(ui: &mut Ui, rect: Rect, d: &[String], pal: &Palette) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let page_bg = if pal.dark { Color32::from_rgb(0x2A, 0x2A, 0x2A) } else { Color32::WHITE };
    child.painter().rect_filled(rect, 0.0, if pal.dark { Color32::from_gray(20) } else { Color32::from_gray(235) });
    egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).id_salt("doc").show(&mut child, |ui| {
        let w = (rect.width() - 48.0).min(760.0);
        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            egui::Frame::none().fill(page_bg).inner_margin(egui::Margin::same(36.0)).rounding(4.0).show(ui, |ui| {
                ui.set_width(w - 72.0);
                for p in d.iter().take(5000) {
                    if p.trim().is_empty() {
                        ui.add_space(8.0);
                    } else {
                        ui.add(egui::Label::new(egui::RichText::new(p).size(13.5).color(pal.text)).wrap());
                        ui.add_space(4.0);
                    }
                }
            });
        });
        ui.add_space(16.0);
    });
}

fn show_table(ui: &mut Ui, rect: Rect, t: &TableData, pal: &Palette) {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let ncols = t.rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let col_w = 120.0;
    let row_h = 24.0;
    let head = if pal.dark { Color32::from_gray(40) } else { Color32::from_gray(242) };
    let grid = pal.separator;
    egui::ScrollArea::both().drag_to_scroll(false).auto_shrink([false, false]).id_salt("table").show_viewport(&mut child, |ui, vp| {
        let total = vec2(46.0 + ncols as f32 * col_w, (t.rows.len() + 1) as f32 * row_h);
        ui.set_min_size(total);
        let origin = ui.min_rect().min;
        let painter = ui.painter().clone();
        let first = ((vp.min.y / row_h).floor() as usize).saturating_sub(1);
        let last = (((vp.max.y / row_h).ceil() as usize) + 1).min(t.rows.len() + 1);
        let font = FontId::proportional(12.0);
        for ri in first..last {
            let y = origin.y + ri as f32 * row_h;
            let rr = Rect::from_min_size(pos2(origin.x, y), vec2(46.0, row_h));
            painter.rect_filled(rr, 0.0, head);
            if ri > 0 {
                painter.text(rr.center(), Align2::CENTER_CENTER, ri.to_string(), font.clone(), pal.text_dim);
            }
            for ci in 0..ncols {
                let x = origin.x + 46.0 + ci as f32 * col_w;
                if x + col_w < origin.x + vp.min.x || x > origin.x + vp.max.x {
                    continue;
                }
                let cr = Rect::from_min_size(pos2(x, y), vec2(col_w, row_h));
                if ri == 0 {
                    painter.rect_filled(cr, 0.0, head);
                    painter.text(cr.center(), Align2::CENTER_CENTER, col_name(ci), font.clone(), pal.text_dim);
                } else if let Some(v) = t.rows[ri - 1].get(ci) {
                    let numeric = v.parse::<f64>().is_ok();
                    let p = painter.with_clip_rect(cr.shrink(2.0));
                    if numeric {
                        p.text(cr.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER, v, font.clone(), pal.text);
                    } else {
                        p.text(cr.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, v, font.clone(), pal.text);
                    }
                }
                painter.rect_stroke(cr, 0.0, Stroke::new(1.0, grid));
            }
        }
    });
    if !t.sheets.is_empty() {
        let names = t.sheets.join("   ·   ");
        let r = Rect::from_min_size(rect.left_bottom() - vec2(0.0, 26.0), vec2(rect.width(), 26.0));
        ui.painter().rect_filled(r, 0.0, head);
        ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, names, FontId::proportional(12.0), pal.text_dim);
    }
}

fn col_name(mut i: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push((b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s.iter().rev().collect()
}

fn show_archive(ui: &mut Ui, rect: Rect, a: &ArchiveData, c: &mut Ctx) {
    let pal = *c.pal;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 4.0))));
    let row_h = 26.0;
    let font = FontId::proportional(12.5);
    let w = child.available_width();
    let header = child.allocate_exact_size(vec2(w, row_h), Sense::hover()).0;
    let p = child.painter().clone();
    p.text(header.left_center() + vec2(30.0, 0.0), Align2::LEFT_CENTER, "Name", font.clone(), pal.text_dim);
    p.text(header.right_center() - vec2(110.0, 0.0), Align2::RIGHT_CENTER, "Size", font.clone(), pal.text_dim);
    p.text(header.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, "Packed", font.clone(), pal.text_dim);
    p.hline(header.x_range(), header.bottom(), Stroke::new(1.0, pal.separator));
    egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).id_salt("arch").show_rows(&mut child, row_h, a.entries.len(), |ui, range| {
        for i in range {
            let e = &a.entries[i];
            let (r, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::hover());
            if resp.hovered() {
                ui.painter().rect_filled(r, 4.0, pal.hover);
            }
            let depth = e.name.trim_end_matches('/').matches('/').count() as f32;
            let key = if e.is_dir { IconKey::Folder(SZ_SMALL) } else { IconKey::Ext(e.ext.clone(), SZ_SMALL) };
            let x0 = r.min.x + 6.0 + depth * 14.0;
            if let Some(t) = c.icons.get(&key) {
                ui.painter().image(t.id(), Rect::from_min_size(pos2(x0, r.center().y - 8.0), vec2(16.0, 16.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            let name = e.name.trim_end_matches('/').rsplit('/').next().unwrap_or(&e.name);
            let clip = ui.painter().with_clip_rect(Rect::from_min_max(r.min, pos2(r.max.x - 200.0, r.max.y)));
            clip.text(pos2(x0 + 24.0, r.center().y), Align2::LEFT_CENTER, name, font.clone(), pal.text);
            if !e.is_dir {
                ui.painter().text(r.right_center() - vec2(110.0, 0.0), Align2::RIGHT_CENTER, fmt_size(e.size), font.clone(), pal.text_dim);
                ui.painter().text(r.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, fmt_size(e.packed), font.clone(), pal.text_dim);
            }
        }
    });
}

fn show_pdf(ui: &mut Ui, rect: Rect, pdf: &mut PdfState, view: &mut ImgView, pal: &Palette, big: bool) {
    while let Ok(r) = pdf.viewer.rx.try_recv() {
        match r {
            PdfResp::Opened(n) => pdf.count = Some(n),
            PdfResp::Page(i, img) => {
                let ci = ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                let w = img.width();
                let opts = TextureOptions {
                    magnification: egui::TextureFilter::Linear,
                    minification: egui::TextureFilter::Linear,
                    wrap_mode: egui::TextureWrapMode::ClampToEdge,
                    mipmap_mode: Some(egui::TextureFilter::Linear),
                };
                let t = ui.ctx().load_texture("pdf-page", ci, opts);
                pdf.tex = Some((i, w, t));
            }
            PdfResp::Error(e) => pdf.error = Some(e),
        }
    }
    if let Some(e) = &pdf.error {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, e, FontId::proportional(13.0), pal.text_dim);
        return;
    }
    let Some(count) = pdf.count else {
        ui.put(Rect::from_center_size(rect.center(), vec2(24.0, 24.0)), egui::Spinner::new().size(24.0));
        return;
    };
    if count == 0 {
        return;
    }
    let bar_h = if big { 40.0 } else { 32.0 };
    let area = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - bar_h));
    let ppp = ui.ctx().pixels_per_point();
    let resp = ui.interact(area, ui.id().with("pdfarea"), Sense::click_and_drag());
    // Request a render at the needed resolution.
    let scale = view.zoom.unwrap_or(1.0).max(1.0);
    let want_w = ((area.width() * ppp * scale).min(3200.0) as u32 / 64 * 64).max(256);
    if pdf.requested != Some((pdf.page, want_w)) {
        pdf.viewer.request(pdf.page, want_w);
        pdf.requested = Some((pdf.page, want_w));
    }
    // Page flip on wheel when not zoomed, or with keys.
    if resp.hovered() && view.zoom.is_none() {
        let (dy, zoom) = ui.input(|i| (i.raw_scroll_delta.y, i.zoom_delta()));
        if zoom == 1.0 && dy.abs() > 0.0 {
            if dy < 0.0 && pdf.page + 1 < count {
                pdf.page += 1;
            } else if dy > 0.0 && pdf.page > 0 {
                pdf.page -= 1;
            }
        } else if zoom != 1.0 {
            view.interact(ui, area, &resp, vec2(1.0, 1.4) * 600.0);
        }
    } else if let Some((_, _, t)) = &pdf.tex {
        let sz = t.size_vec2() / ppp;
        view.interact(ui, area, &resp, sz);
    }
    let keys = ui.input(|i| (i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::PageDown), i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::PageUp)));
    if keys.0 && pdf.page + 1 < count {
        pdf.page += 1;
    }
    if keys.1 && pdf.page > 0 {
        pdf.page -= 1;
    }
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, if pal.dark { Color32::from_gray(28) } else { Color32::from_gray(230) });
    if let Some((_, _, t)) = &pdf.tex {
        let sz = t.size_vec2();
        let fit_area = area.shrink(12.0);
        let fit = (fit_area.width() / sz.x).min(fit_area.height() / sz.y);
        let s = view.zoom.map(|z| z * fit).unwrap_or(fit);
        let r = Rect::from_center_size(fit_area.center() + view.pan, sz * s);
        painter.rect_filled(r.expand(1.0), 0.0, Color32::from_black_alpha(40));
        painter.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    // bottom bar
    let bar = Rect::from_min_max(pos2(rect.min.x, rect.max.y - bar_h), rect.max);
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
    bui.add_space((bar.width() / 2.0 - 90.0).max(8.0));
    if bui.add_enabled(pdf.page > 0, egui::Button::new(egui::RichText::new(g::CHEVRON_U).font(icon_id(12.0)))).clicked() {
        pdf.page -= 1;
    }
    bui.label(format!("Page {} of {}", pdf.page + 1, count));
    if bui.add_enabled(pdf.page + 1 < count, egui::Button::new(egui::RichText::new(g::CHEVRON_D).font(icon_id(12.0)))).clicked() {
        pdf.page += 1;
    }
}

fn show_player(ui: &mut Ui, rect: Rect, player: &mut Player, content: &Content, pal: &Palette, big: bool) {
    let ctx = ui.ctx().clone();
    if let Some(err) = player.error() {
        let tex = if let Content::Shell(t) = content { t.clone() } else { None };
        if let Some(t) = tex {
            let s = t.size_vec2();
            let r = Rect::from_center_size(rect.center() - vec2(0.0, 30.0), s.min(vec2(256.0, 256.0)));
            ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        ui.painter().text(rect.center() + vec2(0.0, 120.0), Align2::CENTER_CENTER, err, FontId::proportional(13.0), pal.text_dim);
        return;
    }
    let info = player.info();
    if !info.ready {
        ui.put(Rect::from_center_size(rect.center(), vec2(24.0, 24.0)), egui::Spinner::new().size(24.0));
        return;
    }
    let bar_h = if big { 52.0 } else { 44.0 };
    let area = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - bar_h));
    let resp = ui.interact(area, ui.id().with("video"), Sense::click());
    if resp.clicked() {
        player.toggle();
    }
    if info.has_video {
        ui.painter().rect_filled(area, 0.0, Color32::BLACK);
        if let Some(t) = player.texture(&ctx) {
            let sz = t.size_vec2();
            let s = (area.width() / sz.x).min(area.height() / sz.y);
            let r = Rect::from_center_size(area.center(), sz * s);
            ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    } else {
        // Audio: album art (shell thumbnail) + name.
        let art = if let Content::Shell(t) = content { t.clone() } else { None };
        let side = (area.height() * 0.55).min(area.width() * 0.6).min(320.0);
        let ar = Rect::from_center_size(area.center() - vec2(0.0, 20.0), vec2(side, side));
        match art {
            Some(t) => {
                let s = t.size_vec2();
                let sc = (side / s.x).min(side / s.y);
                ui.painter().image(t.id(), Rect::from_center_size(ar.center(), s * sc), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                ui.painter().rect_filled(ar, 12.0, pal.accent.linear_multiply(0.25));
                ui.painter().text(ar.center(), Align2::CENTER_CENTER, g::MUSIC, icon_id(side * 0.35), pal.accent);
            }
        }
        ui.painter().text(
            pos2(area.center().x, ar.max.y + 22.0),
            Align2::CENTER_CENTER,
            crate::util::file_stem(&player.path),
            FontId::proportional(15.0),
            pal.text,
        );
        if info.sample_rate > 0 {
            ui.painter().text(
                pos2(area.center().x, ar.max.y + 42.0),
                Align2::CENTER_CENTER,
                format!("{} kHz · {} ch", info.sample_rate as f32 / 1000.0, info.channels),
                FontId::proportional(12.0),
                pal.text_dim,
            );
        }
    }
    // Controls
    let bar = Rect::from_min_max(pos2(rect.min.x, rect.max.y - bar_h), rect.max);
    ui.painter().rect_filled(bar, 0.0, pal.toolbar);
    let pos = player.position_ms();
    let dur = player.duration_ms();
    let btn = Rect::from_center_size(pos2(bar.min.x + 28.0, bar.center().y), vec2(32.0, 32.0));
    let br = ui.interact(btn, ui.id().with("play"), Sense::click());
    if br.hovered() {
        ui.painter().rect_filled(btn, 6.0, pal.hover);
    }
    ui.painter().text(btn.center(), Align2::CENTER_CENTER, if player.playing() { g::PAUSE } else { g::PLAY }, icon_id(16.0), pal.text);
    if br.clicked() {
        player.toggle();
    }
    let time = format!("{} / {}", fmt_duration(pos), fmt_duration(dur));
    let tw = 110.0;
    ui.painter().text(pos2(btn.max.x + 10.0, bar.center().y), Align2::LEFT_CENTER, time, FontId::proportional(12.0), pal.text_dim);
    // volume
    let vol_w = if big { 90.0 } else { 0.0 };
    let mute_r = Rect::from_center_size(pos2(bar.max.x - vol_w - 30.0, bar.center().y), vec2(28.0, 28.0));
    let mr = ui.interact(mute_r, ui.id().with("mute"), Sense::click());
    if mr.hovered() {
        ui.painter().rect_filled(mute_r, 6.0, pal.hover);
    }
    let muted = player.shared.muted.load(std::sync::atomic::Ordering::Relaxed);
    ui.painter().text(mute_r.center(), Align2::CENTER_CENTER, if muted { g::MUTE } else { g::VOLUME }, icon_id(15.0), pal.text);
    if mr.clicked() {
        player.toggle_mute();
    }
    if big {
        let vr = Rect::from_min_max(pos2(bar.max.x - vol_w - 10.0, bar.center().y - 10.0), pos2(bar.max.x - 14.0, bar.center().y + 10.0));
        let v = player.volume();
        if let Some(nv) = slider(ui, vr, v, pal, "vol") {
            player.set_volume(nv);
        }
    }
    // seek bar
    let sr = Rect::from_min_max(pos2(btn.max.x + 16.0 + tw, bar.center().y - 10.0), pos2(mute_r.min.x - 12.0, bar.center().y + 10.0));
    if sr.width() > 30.0 && dur > 0 {
        let frac = pos as f32 / dur as f32;
        if let Some((f, dragging)) = seek_slider(ui, sr, frac, pal, "seek") {
            let ms = (f * dur as f32) as i64;
            if dragging {
                player.scrub_to(ms);
            } else {
                player.end_scrub(ms);
            }
        }
    }
    if player.playing() {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}

/// Like `slider`, but reports whether the knob is still being dragged so the player can
/// scrub cheaply and do one precise seek on release.
pub fn seek_slider(ui: &mut Ui, r: Rect, v: f32, pal: &Palette, id: &str) -> Option<(f32, bool)> {
    let resp = ui.interact(r, ui.id().with(id), Sense::click_and_drag());
    let track = Rect::from_center_size(r.center(), vec2(r.width(), 4.0));
    let at = |p: Pos2| ((p.x - track.min.x) / track.width()).clamp(0.0, 1.0);
    // While dragging, draw the knob under the pointer rather than at the (throttled) clock.
    let shown = if resp.dragged() { resp.interact_pointer_pos().map(at).unwrap_or(v) } else { v };
    ui.painter().rect_filled(track, 2.0, pal.separator);
    let fx = track.min.x + track.width() * shown.clamp(0.0, 1.0);
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(fx, track.max.y)), 2.0, pal.accent);
    let knob = if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 };
    ui.painter().circle(pos2(fx, track.center().y), knob, pal.control, Stroke::new(1.0, pal.control_border));
    ui.painter().circle_filled(pos2(fx, track.center().y), knob - 3.0, pal.accent);
    let p = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()));
    if resp.drag_stopped() || resp.clicked() {
        return p.map(|p| (at(p), false));
    }
    if resp.dragged() {
        return p.map(|p| (at(p), true));
    }
    None
}

fn slider(ui: &mut Ui, r: Rect, v: f32, pal: &Palette, id: &str) -> Option<f32> {
    let resp = ui.interact(r, ui.id().with(id), Sense::click_and_drag());
    let track = Rect::from_center_size(r.center(), vec2(r.width(), 4.0));
    ui.painter().rect_filled(track, 2.0, pal.separator);
    let fx = track.min.x + track.width() * v.clamp(0.0, 1.0);
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(fx, track.max.y)), 2.0, pal.accent);
    let knob = if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 };
    ui.painter().circle(pos2(fx, track.center().y), knob, pal.control, Stroke::new(1.0, pal.control_border));
    ui.painter().circle_filled(pos2(fx, track.center().y), knob - 3.0, pal.accent);
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            return Some(((p.x - track.min.x) / track.width()).clamp(0.0, 1.0));
        }
    }
    None
}

// ------------------------------------------------------------------ compare

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    SideBySide,
    Slider,
    Difference,
}

pub struct Compare {
    pub a: Entry,
    pub b: Entry,
    pub mode: CompareMode,
    pub view: ImgView,
    pub split: f32,
    pub diff: Option<(TextureHandle, f32)>,
    /// Two videos: both play in sync on one timeline.
    pub videos: Option<Box<(Player, Player)>>,
    /// Which side is heard (false = A, true = B).
    pub sound_b: bool,
}

impl Compare {
    pub fn new(a: Entry, b: Entry) -> Self {
        Compare { a, b, mode: CompareMode::SideBySide, view: ImgView::default(), split: 0.5, diff: None, videos: None, sound_b: false }
    }

    pub fn new_video(a: Entry, b: Entry, ctx: &Context, autoplay: bool) -> Self {
        let pa = Player::open(&a.path, ctx, autoplay);
        let pb = Player::open(&b.path, ctx, autoplay);
        pb.shared.muted.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut c = Compare::new(a, b);
        c.videos = Some(Box::new((pa, pb)));
        c
    }

    pub fn is_video(&self) -> bool {
        self.videos.is_some()
    }

    /// Play/pause both videos together.
    pub fn toggle_play(&mut self) {
        if let Some(v) = &self.videos {
            let play = !v.0.playing();
            for p in [&v.0, &v.1] {
                if p.playing() != play {
                    p.toggle();
                }
            }
        }
    }

    pub fn seek_rel(&mut self, delta: i64) {
        if let Some(v) = &self.videos {
            let t = v.0.position_ms() + delta;
            v.0.seek(t);
            v.1.seek(t);
        }
    }
}

fn compute_diff(ctx: &Context, a: &ColorImage, b: &ColorImage) -> Option<(TextureHandle, f32)> {
    if a.size != b.size {
        return None;
    }
    let mut out = Vec::with_capacity(a.pixels.len());
    let mut changed = 0usize;
    for (pa, pb) in a.pixels.iter().zip(b.pixels.iter()) {
        let d = (pa.r() as i32 - pb.r() as i32).abs() + (pa.g() as i32 - pb.g() as i32).abs() + (pa.b() as i32 - pb.b() as i32).abs();
        if d > 24 {
            changed += 1;
            let v = (d.min(255 * 3) as f32 / 3.0 * 2.0).min(255.0) as u8;
            out.push(Color32::from_rgb(255, 60u8.saturating_add(v / 4), 60));
        } else {
            let gray = ((pa.r() as u32 + pa.g() as u32 + pa.b() as u32) / 3 / 3 + 20) as u8;
            out.push(Color32::from_gray(gray));
        }
    }
    let img = ColorImage { size: a.size, pixels: out };
    Some((ctx.load_texture("diff", img, TextureOptions::LINEAR), changed as f32 / a.pixels.len().max(1) as f32))
}

/// Draws the compare view. Returns nothing; all state lives in `cmp`.
pub fn show_compare(ui: &mut Ui, rect: Rect, cmp: &mut Compare, ca: &Content, cb: &Content, pal: &Palette) {
    let (Content::Image(ia), Content::Image(ib)) = (ca, cb) else {
        ui.put(Rect::from_center_size(rect.center(), vec2(24.0, 24.0)), egui::Spinner::new().size(24.0));
        return;
    };
    // Use the bigger image's size as the common frame so both align at the same scale.
    let size = vec2(ia.w.max(ib.w) as f32, ia.h.max(ib.h) as f32);
    let ta = current_frame(ia, Instant::now());
    let tb = current_frame(ib, Instant::now());
    let info_h = 34.0;
    let area = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - info_h));
    let font = FontId::proportional(12.0);
    let fit_rect = |view: &ImgView, half: Rect, w: u32, h: u32| {
        let sc = view.scale(half, size);
        Rect::from_center_size(half.center() + view.pan, vec2(w as f32, h as f32) * sc)
    };
    match cmp.mode {
        CompareMode::SideBySide => {
            let gap = 4.0;
            let la = Rect::from_min_max(area.min, pos2(area.center().x - gap / 2.0, area.max.y));
            let lb = Rect::from_min_max(pos2(area.center().x + gap / 2.0, area.min.y), area.max);
            let ra = ui.interact(la, ui.id().with("cmpA"), Sense::click_and_drag());
            let rb = ui.interact(lb, ui.id().with("cmpB"), Sense::click_and_drag());
            // Synced zoom & pan: whichever side is used drives both.
            if ra.hovered() || ra.dragged() {
                cmp.view.interact(ui, la, &ra, size);
            } else if rb.hovered() || rb.dragged() {
                cmp.view.interact(ui, lb, &rb, size);
            }
            for (half, img, tex) in [(la, ia, ta), (lb, ib, tb)] {
                let p = ui.painter_at(half);
                let r = fit_rect(&cmp.view, half, img.w, img.h);
                if img.has_alpha {
                    checkerboard(&p, r, pal.dark);
                }
                p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            ui.painter().vline(area.center().x, area.y_range(), Stroke::new(1.0, pal.separator));
        }
        CompareMode::Slider => {
            let resp = ui.interact(area, ui.id().with("cmpS"), Sense::click_and_drag());
            let split_x = area.min.x + area.width() * cmp.split;
            let near = resp.hover_pos().map(|p| (p.x - split_x).abs() < 12.0).unwrap_or(false);
            let dragging_split = ui.memory(|m| m.data.get_temp::<bool>(ui.id().with("dragsplit"))).unwrap_or(false);
            if resp.drag_started() && near {
                ui.memory_mut(|m| m.data.insert_temp(ui.id().with("dragsplit"), true));
            }
            if resp.drag_stopped() {
                ui.memory_mut(|m| m.data.insert_temp(ui.id().with("dragsplit"), false));
            }
            if dragging_split || (near && resp.dragged()) {
                if let Some(p) = resp.interact_pointer_pos() {
                    cmp.split = ((p.x - area.min.x) / area.width()).clamp(0.0, 1.0);
                }
            } else {
                cmp.view.interact(ui, area, &resp, size);
            }
            if near || dragging_split {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let split_x = area.min.x + area.width() * cmp.split;
            let left = Rect::from_min_max(area.min, pos2(split_x, area.max.y));
            let right = Rect::from_min_max(pos2(split_x, area.min.y), area.max);
            for (clip, img, tex) in [(left, ia, ta), (right, ib, tb)] {
                let p = ui.painter_at(clip);
                let r = fit_rect(&cmp.view, area, img.w, img.h);
                if img.has_alpha {
                    checkerboard(&p, r, pal.dark);
                }
                p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            let p = ui.painter();
            p.vline(split_x, area.y_range(), Stroke::new(2.0, Color32::WHITE));
            let knob = pos2(split_x, area.center().y);
            p.circle(knob, 14.0, Color32::WHITE, Stroke::new(1.0, Color32::from_black_alpha(80)));
            p.text(knob, Align2::CENTER_CENTER, "◀ ▶", FontId::proportional(9.0), Color32::from_gray(40));
            p.text(area.left_top() + vec2(12.0, 12.0), Align2::LEFT_TOP, "A", FontId::proportional(14.0), Color32::WHITE);
            p.text(area.right_top() + vec2(-12.0, 12.0), Align2::RIGHT_TOP, "B", FontId::proportional(14.0), Color32::WHITE);
        }
        CompareMode::Difference => {
            if cmp.diff.is_none() {
                if let (Some(pa), Some(pb)) = (&ia.pixels, &ib.pixels) {
                    cmp.diff = compute_diff(ui.ctx(), pa, pb);
                }
            }
            match &cmp.diff {
                Some((tex, frac)) => {
                    let resp = ui.interact(area, ui.id().with("cmpD"), Sense::click_and_drag());
                    cmp.view.interact(ui, area, &resp, size);
                    let r = fit_rect(&cmp.view, area, ia.w, ia.h);
                    ui.painter_at(area).image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    let t = format!("{:.2}% of pixels differ", frac * 100.0);
                    let tr = Rect::from_min_size(area.left_top() + vec2(12.0, 12.0), vec2(190.0, 26.0));
                    ui.painter().rect_filled(tr, 6.0, Color32::from_black_alpha(160));
                    ui.painter().text(tr.center(), Align2::CENTER_CENTER, t, font.clone(), Color32::WHITE);
                }
                None => {
                    ui.painter().text(
                        area.center(),
                        Align2::CENTER_CENTER,
                        "Difference needs two images with the same dimensions.",
                        FontId::proportional(13.0),
                        pal.text_dim,
                    );
                }
            }
        }
    }
    // Info strip: name, size, dimensions with the bigger value highlighted.
    let strip = Rect::from_min_max(pos2(rect.min.x, rect.max.y - info_h), rect.max);
    ui.painter().rect_filled(strip, 0.0, pal.toolbar);
    let half_w = strip.width() / 2.0;
    let px_a = ia.w as u64 * ia.h as u64;
    let px_b = ib.w as u64 * ib.h as u64;
    for (i, (e, img, more_px, more_size)) in [
        (&cmp.a, ia, px_a > px_b, cmp.a.size > cmp.b.size),
        (&cmp.b, ib, px_b > px_a, cmp.b.size > cmp.a.size),
    ]
    .into_iter()
    .enumerate()
    {
        let x = strip.min.x + half_w * i as f32 + 14.0;
        let y = strip.center().y;
        let mut job = egui::text::LayoutJob::default();
        let tf = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
        job.append(&format!("{}  ", if i == 0 { "A" } else { "B" }), 0.0, tf(pal.accent));
        job.append(&e.name, 0.0, tf(pal.text));
        job.append("   ", 0.0, tf(pal.text));
        job.append(&format!("{} × {}", img.w, img.h), 0.0, tf(if more_px { pal.ok } else { pal.text_dim }));
        job.append("   ", 0.0, tf(pal.text));
        job.append(&fmt_size(e.size), 0.0, tf(if more_size { pal.danger } else { pal.text_dim }));
        job.wrap.max_width = half_w - 20.0;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = ui.fonts(|f| f.layout_job(job));
        ui.painter().galley(pos2(x, y - galley.size().y / 2.0), galley, pal.text);
    }
}

/// Compare two videos: side by side or with a slider, one shared timeline.
pub fn show_video_compare(ui: &mut Ui, rect: Rect, cmp: &mut Compare, pal: &Palette) {
    let ctx = ui.ctx().clone();
    let Some(v) = cmp.videos.as_mut() else { return };
    let (pa, pb) = (&mut v.0, &mut v.1);
    let ta = pa.texture(&ctx);
    let tb = pb.texture(&ctx);
    let ia = pa.info();
    let ib = pb.info();
    let bar_h = 52.0;
    let info_h = 30.0;
    let area = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - bar_h - info_h));
    let size = vec2(ia.width.max(ib.width).max(1) as f32, ia.height.max(ib.height).max(1) as f32);
    let fit = |view: &ImgView, frame: Rect, w: u32, h: u32| {
        let sc = view.scale(frame, size);
        Rect::from_center_size(frame.center() + view.pan, vec2(w.max(1) as f32, h.max(1) as f32) * sc)
    };
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let spinner = |ui: &mut Ui, r: Rect| {
        ui.put(Rect::from_center_size(r.center(), vec2(22.0, 22.0)), egui::Spinner::new().size(22.0));
    };
    match cmp.mode {
        CompareMode::Slider => {
            let resp = ui.interact(area, ui.id().with("vcmpS"), Sense::click_and_drag());
            if let Some(p) = resp.interact_pointer_pos() {
                if resp.dragged() || resp.clicked() {
                    cmp.split = ((p.x - area.min.x) / area.width()).clamp(0.0, 1.0);
                }
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let split_x = area.min.x + area.width() * cmp.split;
            let left = Rect::from_min_max(area.min, pos2(split_x, area.max.y));
            let right = Rect::from_min_max(pos2(split_x, area.min.y), area.max);
            for (clip, tex, info) in [(left, &ta, &ia), (right, &tb, &ib)] {
                match tex {
                    Some(t) => {
                        ui.painter_at(clip).image(t.id(), fit(&cmp.view, area, info.width, info.height), uv, Color32::WHITE);
                    }
                    None => spinner(ui, clip),
                }
            }
            let p = ui.painter();
            p.vline(split_x, area.y_range(), Stroke::new(2.0, Color32::WHITE));
            let knob = pos2(split_x, area.center().y);
            p.circle(knob, 14.0, Color32::WHITE, Stroke::new(1.0, Color32::from_black_alpha(80)));
            p.text(knob, Align2::CENTER_CENTER, "◀ ▶", FontId::proportional(9.0), Color32::from_gray(40));
            p.text(area.left_top() + vec2(12.0, 12.0), Align2::LEFT_TOP, "A", FontId::proportional(14.0), Color32::WHITE);
            p.text(area.right_top() + vec2(-12.0, 12.0), Align2::RIGHT_TOP, "B", FontId::proportional(14.0), Color32::WHITE);
        }
        _ => {
            let gap = 4.0;
            let la = Rect::from_min_max(area.min, pos2(area.center().x - gap / 2.0, area.max.y));
            let lb = Rect::from_min_max(pos2(area.center().x + gap / 2.0, area.min.y), area.max);
            for (half, tex, info) in [(la, &ta, &ia), (lb, &tb, &ib)] {
                match tex {
                    Some(t) => {
                        ui.painter_at(half).image(t.id(), fit(&ImgView::default(), half, info.width, info.height), uv, Color32::WHITE);
                    }
                    None => spinner(ui, half),
                }
            }
            ui.painter().vline(area.center().x, area.y_range(), Stroke::new(1.0, pal.separator));
        }
    }
    // Names and resolutions
    let strip = Rect::from_min_max(pos2(rect.min.x, area.max.y), pos2(rect.max.x, area.max.y + info_h));
    ui.painter().rect_filled(strip, 0.0, pal.toolbar);
    let half_w = strip.width() / 2.0;
    for (i, (e, info, p)) in [(&cmp.a, &ia, &*pa), (&cmp.b, &ib, &*pb)].into_iter().enumerate() {
        let txt = format!("{}  {}   {} × {}   {}", if i == 0 { "A" } else { "B" }, e.name, info.width, info.height, fmt_duration(p.duration_ms()));
        crate::view::text_at(
            ui.painter(),
            pos2(strip.min.x + half_w * i as f32 + 14.0, strip.center().y),
            Align2::LEFT_CENTER,
            &txt,
            FontId::proportional(12.0),
            pal.text,
            half_w - 24.0,
        );
    }
    // Shared transport
    let bar = Rect::from_min_max(pos2(rect.min.x, rect.max.y - bar_h), rect.max);
    ui.painter().rect_filled(bar, 0.0, pal.toolbar);
    let dur = pa.duration_ms().max(pb.duration_ms());
    let pos = pa.position_ms().max(if pa.duration_ms() <= pa.position_ms() { pb.position_ms() } else { 0 });
    let playing = pa.playing() || pb.playing();
    let btn = Rect::from_center_size(pos2(bar.min.x + 28.0, bar.center().y), vec2(32.0, 32.0));
    let br = ui.interact(btn, ui.id().with("vplay"), Sense::click());
    if br.hovered() {
        ui.painter().rect_filled(btn, 6.0, pal.hover);
    }
    ui.painter().text(btn.center(), Align2::CENTER_CENTER, if playing { g::PAUSE } else { g::PLAY }, icon_id(16.0), pal.text);
    let time = format!("{} / {}", fmt_duration(pos), fmt_duration(dur));
    ui.painter().text(pos2(btn.max.x + 10.0, bar.center().y), Align2::LEFT_CENTER, time, FontId::proportional(12.0), pal.text_dim);
    // Sound: A / B / off
    let snd_w = 150.0;
    let snd = Rect::from_min_size(pos2(bar.max.x - snd_w - 14.0, bar.center().y - 15.0), vec2(snd_w, 30.0));
    ui.painter().rect(snd, 6.0, pal.control, Stroke::new(1.0, pal.control_border));
    let muted_all = pa.shared.muted.load(std::sync::atomic::Ordering::Relaxed) && pb.shared.muted.load(std::sync::atomic::Ordering::Relaxed);
    let mut new_sound: Option<Option<bool>> = None;
    for (k, (label, which)) in [("Sound A", Some(false)), ("B", Some(true)), (g::MUTE, None)].iter().enumerate() {
        let w = [70.0, 40.0, 40.0][k];
        let x = snd.min.x + 2.0 + [0.0, 70.0, 110.0][k];
        let r = Rect::from_min_size(pos2(x, snd.min.y + 2.0), vec2(w - 2.0, 26.0));
        let resp = ui.interact(r, ui.id().with(("snd", k)), Sense::click());
        let sel = match which {
            None => muted_all,
            Some(b) => !muted_all && cmp.sound_b == *b,
        };
        if sel {
            ui.painter().rect_filled(r, 4.0, pal.accent);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 4.0, pal.hover);
        }
        let font = if k == 2 { icon_id(13.0) } else { FontId::proportional(12.0) };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, font, if sel { pal.accent_text } else { pal.text });
        if resp.clicked() {
            new_sound = Some(*which);
        }
    }
    if let Some(w) = new_sound {
        use std::sync::atomic::Ordering::Relaxed;
        match w {
            None => {
                pa.shared.muted.store(true, Relaxed);
                pb.shared.muted.store(true, Relaxed);
            }
            Some(b) => {
                cmp.sound_b = b;
                pa.shared.muted.store(b, Relaxed);
                pb.shared.muted.store(!b, Relaxed);
            }
        }
    }
    let sr = Rect::from_min_max(pos2(btn.max.x + 126.0, bar.center().y - 10.0), pos2(snd.min.x - 16.0, bar.center().y + 10.0));
    if sr.width() > 30.0 && dur > 0 {
        if let Some((f, dragging)) = seek_slider(ui, sr, pos as f32 / dur as f32, pal, "vseek") {
            let ms = (f * dur as f32) as i64;
            for p in [&*pa, &*pb] {
                if dragging {
                    p.scrub_to(ms);
                } else {
                    p.end_scrub(ms);
                }
            }
        }
    }
    if br.clicked() {
        cmp.toggle_play();
    }
    // Keep B locked to A (different decoders drift a little over time).
    let (pa, pb) = match cmp.videos.as_ref() {
        Some(v) => (&v.0, &v.1),
        None => return,
    };
    if pa.playing() && pb.playing() {
        let (a, b) = (pa.position_ms(), pb.position_ms());
        if a < pb.duration_ms() && (a - b).abs() > 250 {
            pb.seek(a);
        }
    }
    if pa.playing() || pb.playing() {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}

pub fn rounded(r: f32) -> Rounding {
    Rounding::same(r)
}

#[allow(dead_code)]
fn _unused(_: Pos2) {}
