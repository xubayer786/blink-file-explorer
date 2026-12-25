//! "Convert to" — pictures, sound, video, documents, tables and archives.
//! Native Rust for images, PDF output, text, CSV/XLSX, archives and WAV; FFmpeg (if installed)
//! for other audio/video formats; Microsoft Office or LibreOffice (if installed) for Office documents.

use crate::fsmodel::Entry;
use crate::preview;
use crate::util::{file_stem, unique_path};
use std::io::{BufRead, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Image(&'static str),
    ImagesToPdf,
    Ffmpeg(&'static str),
    WavNative,
    Office(&'static str),
    TextToPdf,
    TextToDocx,
    DocToTxt,
    SheetToCsv,
    CsvToXlsx,
    PdfToImages(&'static str),
    Zip,
    TarGz,
    Extract,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub label: &'static str,
    pub ext: &'static str,
    pub action: Action,
    /// Missing external tool (entry shown disabled with this hint).
    pub missing: Option<&'static str>,
}

impl Target {
    fn new(label: &'static str, ext: &'static str, action: Action) -> Self {
        Target { label, ext, action, missing: None }
    }
    pub fn is_format(&self) -> bool {
        !matches!(self.action, Action::Zip | Action::Extract)
    }
}

pub struct Tools {
    pub ffmpeg: Option<PathBuf>,
    pub soffice: Option<PathBuf>,
    pub word: bool,
    pub excel: bool,
    pub powerpoint: bool,
}

pub fn tools() -> &'static Tools {
    static T: OnceLock<Tools> = OnceLock::new();
    T.get_or_init(|| {
        let find_in_path = |exe: &str| -> Option<PathBuf> {
            if let Ok(dir) = std::env::current_exe() {
                let p = dir.with_file_name(exe);
                if p.exists() {
                    return Some(p);
                }
            }
            let path = std::env::var_os("PATH")?;
            std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.exists())
        };
        let ffmpeg = find_in_path("ffmpeg.exe");
        let soffice = find_in_path("soffice.exe").or_else(|| {
            ["C:\\Program Files\\LibreOffice\\program\\soffice.exe", "C:\\Program Files (x86)\\LibreOffice\\program\\soffice.exe"]
                .iter()
                .map(PathBuf::from)
                .find(|p| p.exists())
        });
        Tools {
            ffmpeg,
            soffice,
            word: crate::shell::has_com_class("Word.Application"),
            excel: crate::shell::has_com_class("Excel.Application"),
            powerpoint: crate::shell::has_com_class("PowerPoint.Application"),
        }
    })
}

/// Detect tools in the background at startup so menus open instantly.
pub fn warm_up() {
    std::thread::spawn(|| {
        let _ = tools();
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cat {
    Image,
    Audio,
    Video,
    Doc,
    Text,
    Sheet,
    Csv,
    Slides,
    Pdf,
    Archive,
    Other,
}

fn cat(e: &Entry) -> Cat {
    if e.is_dir {
        return Cat::Other;
    }
    let x = e.ext.as_str();
    if preview::IMAGE_EXT.contains(&x) || preview::SHELL_IMAGE_EXT.contains(&x) {
        Cat::Image
    } else if preview::AUDIO_EXT.contains(&x) {
        Cat::Audio
    } else if preview::MEDIA_EXT.contains(&x) {
        Cat::Video
    } else if matches!(x, "docx" | "doc" | "rtf" | "odt" | "docm" | "wpd") {
        Cat::Doc
    } else if matches!(x, "txt" | "md" | "markdown" | "log") {
        Cat::Text
    } else if matches!(x, "csv" | "tsv") {
        Cat::Csv
    } else if matches!(x, "xlsx" | "xls" | "xlsm" | "xlsb" | "ods") {
        Cat::Sheet
    } else if matches!(x, "pptx" | "ppt" | "odp") {
        Cat::Slides
    } else if x == "pdf" {
        Cat::Pdf
    } else if matches!(x, "zip" | "tar" | "tgz" | "gz") {
        Cat::Archive
    } else {
        Cat::Other
    }
}

fn office_target(label: &'static str, ext: &'static str, fmt: &'static str, have_ms: bool) -> Target {
    let t = tools();
    let mut tg = Target::new(label, ext, Action::Office(fmt));
    if !have_ms && t.soffice.is_none() {
        tg.missing = Some("Needs Microsoft Office or LibreOffice");
    }
    tg
}

/// Conversion targets valid for every selected item.
/// JPEG quality for conversions (Settings > Convert).
pub static JPEG_QUALITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(92);

pub fn targets(sel: &[Entry]) -> Vec<Target> {
    if sel.is_empty() {
        return vec![];
    }
    let t = tools();
    let c0 = cat(&sel[0]);
    let same = sel.iter().all(|e| cat(e) == c0);
    let mut out = Vec::new();
    let ff = |label: &'static str, ext: &'static str| {
        let mut tg = Target::new(label, ext, Action::Ffmpeg(ext));
        if t.ffmpeg.is_none() {
            tg.missing = Some("Needs FFmpeg (winget install ffmpeg)");
        }
        tg
    };
    if same {
        let ext0 = sel[0].ext.as_str();
        match c0 {
            Cat::Image => {
                for (l, e) in [("JPEG", "jpg"), ("PNG", "png"), ("WebP", "webp"), ("BMP", "bmp"), ("TIFF", "tiff"), ("GIF", "gif"), ("ICO", "ico")] {
                    let same_fmt = ext0 == e || (e == "jpg" && ext0 == "jpeg") || (e == "tiff" && ext0 == "tif");
                    if !same_fmt || sel.len() > 1 {
                        out.push(Target::new(l, e, Action::Image(e)));
                    }
                }
                out.push(Target::new("PDF", "pdf", Action::ImagesToPdf));
            }
            Cat::Audio => {
                for (l, e) in [("MP3", "mp3"), ("M4A", "m4a"), ("FLAC", "flac"), ("OGG", "ogg")] {
                    if ext0 != e {
                        out.push(ff(l, e));
                    }
                }
                if ext0 != "wav" {
                    out.push(if t.ffmpeg.is_some() { ff("WAV", "wav") } else { Target::new("WAV", "wav", Action::WavNative) });
                }
            }
            Cat::Video => {
                for (l, e) in [("MP4", "mp4"), ("MKV", "mkv"), ("WebM", "webm"), ("MOV", "mov"), ("GIF", "gif")] {
                    if ext0 != e {
                        out.push(ff(l, e));
                    }
                }
                out.push(ff("MP3 (audio)", "mp3"));
                out.push(if t.ffmpeg.is_some() { ff("WAV (audio)", "wav") } else { Target::new("WAV (audio)", "wav", Action::WavNative) });
            }
            Cat::Doc => {
                out.push(office_target("PDF", "pdf", "pdf", t.word));
                if ext0 != "docx" {
                    out.push(office_target("DOCX", "docx", "docx", t.word));
                }
                if matches!(ext0, "docx" | "odt" | "docm") {
                    out.push(Target::new("TXT", "txt", Action::DocToTxt));
                } else {
                    out.push(office_target("TXT", "txt", "txt", t.word));
                }
            }
            Cat::Text => {
                out.push(Target::new("PDF", "pdf", Action::TextToPdf));
                out.push(Target::new("DOCX", "docx", Action::TextToDocx));
            }
            Cat::Csv => {
                out.push(Target::new("XLSX", "xlsx", Action::CsvToXlsx));
                out.push(office_target("PDF", "pdf", "pdf", t.excel));
            }
            Cat::Sheet => {
                out.push(office_target("PDF", "pdf", "pdf", t.excel));
                if ext0 != "xlsx" {
                    out.push(office_target("XLSX", "xlsx", "xlsx", t.excel));
                }
                out.push(Target::new("CSV", "csv", Action::SheetToCsv));
            }
            Cat::Slides => {
                out.push(office_target("PDF", "pdf", "pdf", t.powerpoint));
                if ext0 != "pptx" {
                    out.push(office_target("PPTX", "pptx", "pptx", t.powerpoint));
                }
            }
            Cat::Pdf => {
                out.push(Target::new("PNG", "png", Action::PdfToImages("png")));
                out.push(Target::new("JPEG", "jpg", Action::PdfToImages("jpg")));
                let mut d = Target::new("DOCX", "docx", Action::Office("docx"));
                if !t.word {
                    d.missing = Some("Needs Microsoft Word");
                }
                out.push(d);
            }
            Cat::Archive => {
                if ext0 == "zip" {
                    out.push(Target::new("TAR.GZ", "tar.gz", Action::TarGz));
                } else {
                    out.push(Target::new("ZIP", "zip", Action::Zip));
                }
                out.push(Target::new("Extract here", "", Action::Extract));
            }
            Cat::Other => {}
        }
    }
    if !(same && c0 == Cat::Archive) {
        out.push(Target::new("Compress to ZIP", "zip", Action::Zip));
    }
    out
}

// ------------------------------------------------------------------ jobs

#[derive(Clone, Debug)]
pub enum JobState {
    Running,
    Done(Vec<PathBuf>),
    Failed(String),
}

pub struct Job {
    pub id: u64,
    pub title: String,
    pub progress: Arc<Mutex<f32>>,
    pub state: Arc<Mutex<JobState>>,
    pub started: Instant,
    pub finished_at: Option<Instant>,
}

pub fn start(id: u64, sel: Vec<Entry>, target: Target, ctx: egui::Context) -> Job {
    let progress = Arc::new(Mutex::new(0.0f32));
    let state = Arc::new(Mutex::new(JobState::Running));
    let title = match target.action {
        Action::Zip if sel.len() == 1 && sel[0].ext != "tar" && sel[0].ext != "tgz" && sel[0].ext != "gz" => {
            format!("Compressing {}", sel[0].name)
        }
        Action::Zip => format!("Compressing {} items", sel.len()),
        Action::Extract => format!("Extracting {}", sel[0].name),
        _ if sel.len() == 1 => format!("Converting {} to {}", sel[0].name, target.label),
        _ => format!("Converting {} files to {}", sel.len(), target.label),
    };
    {
        let progress = progress.clone();
        let state = state.clone();
        std::thread::Builder::new()
            .name("convert".into())
            .spawn(move || {
                crate::shell::com_init_mta();
                let r = run(&sel, &target, &|f| {
                    *progress.lock().unwrap() = f;
                    ctx.request_repaint();
                });
                *state.lock().unwrap() = match r {
                    Ok(v) => JobState::Done(v),
                    Err(e) => JobState::Failed(e),
                };
                ctx.request_repaint();
            })
            .ok();
    }
    Job { id, title, progress, state, started: Instant::now(), finished_at: None }
}

fn run(sel: &[Entry], t: &Target, progress: &dyn Fn(f32)) -> Result<Vec<PathBuf>, String> {
    if let Some(m) = t.missing {
        return Err(m.to_string());
    }
    let n = sel.len() as f32;
    let mut outs = Vec::new();
    match t.action {
        Action::ImagesToPdf => {
            let first = &sel[0];
            let dir = first.parent();
            let stem = if sel.len() == 1 { file_stem(&first.path) } else { dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or("Images".into()) };
            let out = unique_path(&dir, &stem, "pdf");
            let mut pages = Vec::new();
            for (i, e) in sel.iter().enumerate() {
                let img = open_image(&e.path)?;
                pages.push(jpeg_page(&img)?);
                progress((i + 1) as f32 / n * 0.9);
            }
            write_image_pdf(&pages, &out)?;
            outs.push(out);
        }
        Action::Zip if sel.iter().all(|e| matches!(e.ext.as_str(), "tar" | "tgz" | "gz")) && sel.len() == 1 => {
            outs.push(tar_to_zip(&sel[0].path, progress)?);
        }
        Action::Zip => outs.push(compress_zip(sel, progress)?),
        _ => {
            for (i, e) in sel.iter().enumerate() {
                let sub = |f: f32| progress((i as f32 + f) / n);
                outs.extend(convert_one(e, t, &sub)?);
                progress((i + 1) as f32 / n);
            }
        }
    }
    Ok(outs)
}

fn convert_one(e: &Entry, t: &Target, progress: &dyn Fn(f32)) -> Result<Vec<PathBuf>, String> {
    let dir = e.parent();
    let stem = file_stem(&e.path);
    let out = || unique_path(&dir, &stem, t.ext);
    match t.action {
        Action::Image(fmt) => {
            let img = open_image(&e.path)?;
            let o = out();
            save_image(&img, &o, fmt)?;
            Ok(vec![o])
        }
        Action::Ffmpeg(fmt) => {
            let o = out();
            ffmpeg(&e.path, &o, fmt, progress)?;
            Ok(vec![o])
        }
        Action::WavNative => {
            let o = out();
            crate::media::decode_to_wav(&e.path, &o, progress)?;
            Ok(vec![o])
        }
        Action::Office(fmt) => {
            let o = out();
            office(&e.path, &o, fmt, &e.ext)?;
            Ok(vec![o])
        }
        Action::TextToPdf => {
            let text = read_text_lossy(&e.path)?;
            let o = out();
            write_text_pdf(&text, &o)?;
            Ok(vec![o])
        }
        Action::TextToDocx => {
            let text = read_text_lossy(&e.path)?;
            let o = out();
            write_docx(&text.lines().map(|s| s.to_string()).collect::<Vec<_>>(), &o)?;
            Ok(vec![o])
        }
        Action::DocToTxt => {
            let paras = preview::doc_paragraphs(&e.path)?;
            let o = out();
            std::fs::write(&o, paras.join("\r\n")).map_err(|e| e.to_string())?;
            Ok(vec![o])
        }
        Action::SheetToCsv => sheet_to_csv(&e.path, &dir, &stem),
        Action::CsvToXlsx => {
            let o = out();
            csv_to_xlsx(&e.path, &o, &e.ext)?;
            Ok(vec![o])
        }
        Action::PdfToImages(fmt) => pdf_to_images(&e.path, &dir, &stem, fmt, progress),
        Action::TarGz => Ok(vec![zip_to_targz(&e.path, progress)?]),
        Action::Extract => Ok(vec![extract(&e.path, progress)?]),
        Action::ImagesToPdf | Action::Zip => unreachable!(),
    }
}

// ------------------------------------------------------------------ images

fn open_image(p: &Path) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder;
    let r = (|| -> Result<image::DynamicImage, String> {
        let reader = image::ImageReader::open(p).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
        let mut dec = reader.into_decoder().map_err(|e| e.to_string())?;
        let o = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
        img.apply_orientation(o);
        Ok(img)
    })();
    match r {
        Ok(i) => Ok(i),
        Err(e) => {
            // HEIC / RAW / PSD...: decode through Windows codecs at full size.
            match crate::shell::shell_image(p, 8192, true) {
                Some(s) => {
                    let mut px = s.px;
                    if s.premultiplied {
                        for c in px.chunks_exact_mut(4) {
                            let a = c[3] as u32;
                            if a > 0 && a < 255 {
                                for k in 0..3 {
                                    c[k] = ((c[k] as u32 * 255 + a / 2) / a).min(255) as u8;
                                }
                            }
                        }
                    }
                    image::RgbaImage::from_raw(s.w as u32, s.h as u32, px)
                        .map(image::DynamicImage::ImageRgba8)
                        .ok_or_else(|| "Unsupported image".to_string())
                }
                None => Err(format!("Can't read this image: {}", e)),
            }
        }
    }
}

fn flatten_white(img: &image::DynamicImage) -> image::RgbImage {
    let rgba = img.to_rgba8();
    let mut out = image::RgbImage::new(rgba.width(), rgba.height());
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = p[3] as u32;
        for k in 0..3 {
            o[k] = ((p[k] as u32 * a + 255 * (255 - a)) / 255) as u8;
        }
    }
    out
}

fn save_image(img: &image::DynamicImage, out: &Path, fmt: &str) -> Result<(), String> {
    let f = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let mut w = std::io::BufWriter::new(f);
    let r = match fmt {
        "jpg" => {
            let rgb = flatten_white(img);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, JPEG_QUALITY.load(std::sync::atomic::Ordering::Relaxed)).encode_image(&rgb).map_err(|e| e.to_string())
        }
        "webp" => {
            let rgba = img.to_rgba8();
            image::codecs::webp::WebPEncoder::new_lossless(&mut w)
                .encode(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
                .map_err(|e| e.to_string())
        }
        "ico" => {
            let mut frames = Vec::new();
            for s in [16u32, 32, 48, 256] {
                let r = img.resize(s, s, image::imageops::FilterType::Lanczos3).to_rgba8();
                let mut canvas = image::RgbaImage::new(s, s);
                image::imageops::overlay(&mut canvas, &r, ((s - r.width()) / 2) as i64, ((s - r.height()) / 2) as i64);
                frames.push(
                    image::codecs::ico::IcoFrame::as_png(canvas.as_raw(), s, s, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?,
                );
            }
            image::codecs::ico::IcoEncoder::new(&mut w).encode_images(&frames).map_err(|e| e.to_string())
        }
        "bmp" => img.to_rgba8().write_to(&mut w, image::ImageFormat::Bmp).map_err(|e| e.to_string()),
        "gif" => img.to_rgba8().write_to(&mut w, image::ImageFormat::Gif).map_err(|e| e.to_string()),
        "tiff" => img.to_rgba8().write_to(&mut w, image::ImageFormat::Tiff).map_err(|e| e.to_string()),
        _ => img.write_to(&mut w, image::ImageFormat::Png).map_err(|e| e.to_string()),
    };
    if r.is_err() {
        drop(w);
        let _ = std::fs::remove_file(out);
    }
    r
}

// ------------------------------------------------------------------ PDF writing

struct JpegPage {
    data: Vec<u8>,
    w: u32,
    h: u32,
}

fn jpeg_page(img: &image::DynamicImage) -> Result<JpegPage, String> {
    let rgb = flatten_white(img);
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90).encode_image(&rgb).map_err(|e| e.to_string())?;
    Ok(JpegPage { data, w: rgb.width(), h: rgb.height() })
}

struct PdfW {
    buf: Vec<u8>,
    offsets: Vec<usize>,
}
impl PdfW {
    fn new() -> Self {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        PdfW { buf, offsets: vec![0] }
    }
    fn obj(&mut self, id: usize, body: &[u8]) {
        while self.offsets.len() <= id {
            self.offsets.push(0);
        }
        self.offsets[id] = self.buf.len();
        self.buf.extend_from_slice(format!("{} 0 obj\n", id).as_bytes());
        self.buf.extend_from_slice(body);
        self.buf.extend_from_slice(b"\nendobj\n");
    }
    fn stream(&mut self, id: usize, dict: &str, data: &[u8]) {
        let mut body = Vec::new();
        body.extend_from_slice(format!("<< {} /Length {} >>\nstream\n", dict, data.len()).as_bytes());
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.obj(id, &body);
    }
    fn finish(mut self, root: usize) -> Vec<u8> {
        let xref = self.buf.len();
        let n = self.offsets.len();
        self.buf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", n).as_bytes());
        for o in &self.offsets[1..] {
            self.buf.extend_from_slice(format!("{:010} 00000 n \n", o).as_bytes());
        }
        self.buf.extend_from_slice(format!("trailer\n<< /Size {} /Root {} 0 R >>\nstartxref\n{}\n%%EOF\n", n, root, xref).as_bytes());
        self.buf
    }
}

fn write_image_pdf(pages: &[JpegPage], out: &Path) -> Result<(), String> {
    let mut w = PdfW::new();
    // 1 catalog, 2 pages, then 3 objects per page.
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    w.obj(1, b"<< /Type /Catalog /Pages 2 0 R >>");
    w.obj(2, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).as_bytes());
    for (i, p) in pages.iter().enumerate() {
        let (pid, cid, iid) = (3 + i * 3, 4 + i * 3, 5 + i * 3);
        // 96 dpi pixels -> points, capped to a sensible page size.
        let mut pw = p.w as f32 * 0.75;
        let mut ph = p.h as f32 * 0.75;
        let m = pw.max(ph);
        if m > 1440.0 {
            pw *= 1440.0 / m;
            ph *= 1440.0 / m;
        }
        w.obj(
            pid,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>",
                pw, ph, iid, cid
            )
            .as_bytes(),
        );
        let content = format!("q {:.2} 0 0 {:.2} 0 0 cm /Im0 Do Q", pw, ph);
        w.stream(cid, "", content.as_bytes());
        w.stream(
            iid,
            &format!("/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", p.w, p.h),
            &p.data,
        );
    }
    std::fs::write(out, w.finish(1)).map_err(|e| e.to_string())
}

fn pdf_escape_latin1(s: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for c in s.chars() {
        let b = match c {
            '(' | ')' | '\\' => {
                v.push(b'\\');
                c as u8
            }
            '\u{2018}' | '\u{2019}' => b'\'',
            '\u{201C}' | '\u{201D}' => b'"',
            '\u{2013}' | '\u{2014}' => b'-',
            '\u{2026}' => b'.',
            c if (c as u32) < 256 && (c as u32) >= 32 => c as u32 as u8,
            '\t' => b' ',
            _ => b'?',
        };
        v.push(b);
    }
    v
}

fn write_text_pdf(text: &str, out: &Path) -> Result<(), String> {
    // A4, Courier 10pt, wrapped at 92 columns.
    let (pw, ph) = (595.0f32, 842.0f32);
    let (margin, size, lead) = (48.0f32, 9.5f32, 12.0f32);
    let cols = 92usize;
    let per_page = ((ph - margin * 2.0) / lead) as usize;
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        let l = l.replace('\t', "    ");
        let chars: Vec<char> = l.chars().collect();
        if chars.is_empty() {
            lines.push(String::new());
        }
        for chunk in chars.chunks(cols) {
            lines.push(chunk.iter().collect());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    let pages: Vec<&[String]> = lines.chunks(per_page).collect();
    let mut w = PdfW::new();
    let font_id = 3;
    w.obj(1, b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
    w.obj(2, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).as_bytes());
    w.obj(font_id, b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>");
    for (i, pl) in pages.iter().enumerate() {
        let (pid, cid) = (4 + i * 2, 5 + i * 2);
        w.obj(
            pid,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 {} 0 R >> >> /Contents {} 0 R >>", pw, ph, font_id, cid).as_bytes(),
        );
        let mut c = Vec::new();
        c.extend_from_slice(format!("BT /F1 {} Tf {} TL {} {} Td\n", size, lead, margin, ph - margin - size).as_bytes());
        for l in pl.iter() {
            c.push(b'(');
            c.extend(pdf_escape_latin1(l));
            c.extend_from_slice(b") Tj T*\n");
        }
        c.extend_from_slice(b"ET");
        w.stream(cid, "", &c);
    }
    std::fs::write(out, w.finish(1)).map_err(|e| e.to_string())
}

fn read_text_lossy(p: &Path) -> Result<String, String> {
    let b = std::fs::read(p).map_err(|e| e.to_string())?;
    if b.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = b[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Ok(String::from_utf16_lossy(&u));
    }
    let b = if b.starts_with(&[0xEF, 0xBB, 0xBF]) { &b[3..] } else { &b[..] };
    Ok(match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn write_docx(paras: &[String], out: &Path) -> Result<(), String> {
    let f = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let mut z = zip::ZipWriter::new(f);
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let mut body = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#);
    for p in paras {
        body.push_str(r#"<w:p><w:r><w:t xml:space="preserve">"#);
        body.push_str(&xml_escape(p));
        body.push_str("</w:t></w:r></w:p>");
    }
    body.push_str(r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#);
    for (name, data) in [("[Content_Types].xml", ct.to_string()), ("_rels/.rels", rels.to_string()), ("word/document.xml", body)] {
        z.start_file(name, o).map_err(|e| e.to_string())?;
        z.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
    }
    z.finish().map_err(|e| e.to_string())?;
    Ok(())
}

// ------------------------------------------------------------------ tables

fn sheet_to_csv(path: &Path, dir: &Path, stem: &str) -> Result<Vec<PathBuf>, String> {
    use calamine::Reader;
    let mut wb = calamine::open_workbook_auto(path).map_err(|e| e.to_string())?;
    let names = wb.sheet_names().to_vec();
    let mut outs = Vec::new();
    for name in &names {
        let range = wb.worksheet_range(name).map_err(|e| e.to_string())?;
        let mut s = String::new();
        for row in range.rows() {
            let cells: Vec<String> = row
                .iter()
                .map(|c| {
                    let v = c.to_string();
                    if v.contains([',', '"', '\n', '\r']) {
                        format!("\"{}\"", v.replace('"', "\"\""))
                    } else {
                        v
                    }
                })
                .collect();
            s.push_str(&cells.join(","));
            s.push_str("\r\n");
        }
        let fname = if names.len() == 1 { stem.to_string() } else { format!("{} - {}", stem, name) };
        let o = unique_path(dir, &fname, "csv");
        // UTF-8 BOM so Excel opens it with the right encoding.
        let mut data = vec![0xEF, 0xBB, 0xBF];
        data.extend_from_slice(s.as_bytes());
        std::fs::write(&o, data).map_err(|e| e.to_string())?;
        outs.push(o);
    }
    Ok(outs)
}

fn csv_to_xlsx(path: &Path, out: &Path, ext: &str) -> Result<(), String> {
    let text = read_text_lossy(path)?;
    let rows = preview::parse_csv(&text, if ext == "tsv" { '\t' } else { ',' });
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet();
    for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let (r, c) = (r as u32, c as u16);
            if let Ok(n) = v.trim().parse::<f64>() {
                if !v.trim().is_empty() && !(v.starts_with('0') && v.len() > 1 && !v.contains('.')) {
                    ws.write_number(r, c, n).map_err(|e| e.to_string())?;
                    continue;
                }
            }
            ws.write_string(r, c, v).map_err(|e| e.to_string())?;
        }
    }
    let _ = ws.autofit();
    wb.save(out).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ PDF to images

fn pdf_to_images(path: &Path, dir: &Path, stem: &str, fmt: &str, progress: &dyn Fn(f32)) -> Result<Vec<PathBuf>, String> {
    let mut outs = Vec::new();
    let mut folder: Option<PathBuf> = None;
    crate::pdf::render_all(path, 1700, |i, count, img| {
        let o = if count == 1 {
            unique_path(dir, stem, fmt)
        } else {
            if folder.is_none() {
                let f = unique_path(dir, stem, "");
                std::fs::create_dir_all(&f).map_err(|e| e.to_string())?;
                outs.push(f.clone());
                folder = Some(f);
            }
            folder.as_ref().unwrap().join(format!("Page {:03}.{}", i + 1, fmt))
        };
        save_image(&image::DynamicImage::ImageRgba8(img), &o, fmt)?;
        if count == 1 {
            outs.push(o);
        }
        progress((i + 1) as f32 / count as f32);
        Ok(())
    })?;
    Ok(outs)
}

// ------------------------------------------------------------------ external tools

fn ffmpeg(input: &Path, out: &Path, fmt: &str, progress: &dyn Fn(f32)) -> Result<(), String> {
    let exe = tools().ffmpeg.clone().ok_or("FFmpeg not found")?;
    let dur_ms = crate::media::probe_duration_ms(input).max(1);
    let args: Vec<&str> = match fmt {
        "mp3" => vec!["-vn", "-c:a", "libmp3lame", "-q:a", "2"],
        "wav" => vec!["-vn", "-c:a", "pcm_s16le"],
        "m4a" => vec!["-vn", "-c:a", "aac", "-b:a", "192k"],
        "flac" => vec!["-vn", "-c:a", "flac"],
        "ogg" => vec!["-vn", "-c:a", "libvorbis", "-q:a", "5"],
        "mp4" | "mov" => vec!["-c:v", "libx264", "-preset", "fast", "-crf", "20", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"],
        "mkv" => vec!["-map", "0", "-c", "copy"],
        "webm" => vec!["-c:v", "libvpx-vp9", "-crf", "32", "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4", "-c:a", "libopus"],
        "gif" => vec!["-an", "-vf", "fps=12,scale='min(640,iw)':-2:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse", "-loop", "0"],
        _ => vec![],
    };
    let mut child = Command::new(exe)
        .args(["-hide_banner", "-nostdin", "-y", "-i"])
        .arg(input)
        .args(&args)
        .args(["-progress", "pipe:1", "-nostats", "-loglevel", "error"])
        .arg(out)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let stderr = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    if let Some(so) = child.stdout.take() {
        for line in std::io::BufReader::new(so).lines().map_while(Result::ok) {
            if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                if let Ok(us) = v.trim().parse::<i64>() {
                    progress((us as f32 / 1000.0 / dur_ms as f32).clamp(0.0, 0.99));
                }
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err_thread.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        let _ = std::fs::remove_file(out);
        Err(format!("FFmpeg failed: {}", err.lines().last().unwrap_or("unknown error")))
    }
}

fn office(input: &Path, out: &Path, fmt: &str, ext: &str) -> Result<(), String> {
    let t = tools();
    let is_sheet = matches!(ext, "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "csv" | "tsv");
    let is_slides = matches!(ext, "pptx" | "ppt" | "odp");
    let use_ms = if is_sheet { t.excel } else if is_slides { t.powerpoint } else { t.word };
    if use_ms {
        let script = if is_sheet {
            let code = match fmt {
                "pdf" => "$wb.ExportAsFixedFormat(0, $env:FL_OUT)",
                "xlsx" => "$wb.SaveAs($env:FL_OUT, 51)",
                _ => "$wb.SaveAs($env:FL_OUT, 6)",
            };
            format!("$ErrorActionPreference='Stop'; $x=New-Object -ComObject Excel.Application; $x.Visible=$false; $x.DisplayAlerts=$false; try {{ $wb=$x.Workbooks.Open($env:FL_IN, 0, $true); {}; $wb.Close($false) }} finally {{ $x.Quit() }}", code)
        } else if is_slides {
            let code = if fmt == "pdf" { "$p.SaveAs($env:FL_OUT, 32)" } else { "$p.SaveAs($env:FL_OUT, 24)" };
            format!("$ErrorActionPreference='Stop'; $a=New-Object -ComObject PowerPoint.Application; try {{ $p=$a.Presentations.Open($env:FL_IN, -1, 0, 0); {}; $p.Close() }} finally {{ $a.Quit() }}", code)
        } else {
            let code = match fmt {
                "pdf" => "$d.ExportAsFixedFormat($env:FL_OUT, 17)",
                "docx" => "$d.SaveAs2($env:FL_OUT, 16)",
                _ => "$d.SaveAs2($env:FL_OUT, 7)",
            };
            format!("$ErrorActionPreference='Stop'; $w=New-Object -ComObject Word.Application; $w.Visible=$false; $w.DisplayAlerts=0; try {{ $d=$w.Documents.Open($env:FL_IN, $false, $true, $false); {}; $d.Close(0) }} finally {{ $w.Quit() }}", code)
        };
        let o = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .env("FL_IN", input)
            .env("FL_OUT", out)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if o.status.success() && out.exists() {
            return Ok(());
        }
        if t.soffice.is_none() {
            let err = String::from_utf8_lossy(&o.stderr);
            return Err(format!("Office conversion failed: {}", err.lines().find(|l| !l.trim().is_empty()).unwrap_or("unknown error")));
        }
    }
    let so = t.soffice.clone().ok_or("Needs Microsoft Office or LibreOffice")?;
    let tmp = std::env::temp_dir().join(format!("blink-conv-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let filter = match fmt {
        "txt" => "txt:Text",
        f => f,
    };
    let o = Command::new(so)
        .args(["--headless", "--norestore", "--convert-to", filter, "--outdir"])
        .arg(&tmp)
        .arg(input)
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    let produced = tmp.join(format!("{}.{}", file_stem(input), fmt));
    if o.status.success() && produced.exists() {
        std::fs::rename(&produced, out).or_else(|_| std::fs::copy(&produced, out).map(|_| ())).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(())
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
        Err("LibreOffice could not convert this file.".into())
    }
}

// ------------------------------------------------------------------ archives

fn walk_files(root: &Path, base: &Path, out: &mut Vec<(PathBuf, String, bool)>) {
    let rel = root.strip_prefix(base).unwrap_or(root).to_string_lossy().replace('\\', "/");
    if root.is_dir() {
        out.push((root.to_path_buf(), format!("{}/", rel), true));
        if let Ok(rd) = std::fs::read_dir(root) {
            let mut v: Vec<_> = rd.flatten().map(|d| d.path()).collect();
            v.sort();
            for p in v {
                walk_files(&p, base, out);
            }
        }
    } else {
        out.push((root.to_path_buf(), rel, false));
    }
}

fn compress_zip(sel: &[Entry], progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let dir = sel[0].parent();
    let stem = if sel.len() == 1 {
        if sel[0].is_dir { sel[0].name.clone() } else { file_stem(&sel[0].path) }
    } else {
        dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Archive".into())
    };
    let out = unique_path(&dir, &stem, "zip");
    let mut files = Vec::new();
    for e in sel {
        walk_files(&e.path, &dir, &mut files);
    }
    let total: u64 = files.iter().filter(|f| !f.2).map(|f| std::fs::metadata(&f.0).map(|m| m.len()).unwrap_or(0)).sum::<u64>().max(1);
    let f = std::fs::File::create(&out).map_err(|e| e.to_string())?;
    let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let mut done = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    for (path, name, is_dir) in &files {
        if *is_dir {
            z.add_directory(name.trim_end_matches('/'), opts).map_err(|e| e.to_string())?;
            continue;
        }
        let ext = crate::util::ext_lower(name);
        let o = if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "mp4" | "mkv" | "mp3" | "zip" | "7z" | "rar" | "gz" | "webp" | "mov" | "m4a") {
            opts.compression_method(zip::CompressionMethod::Stored)
        } else {
            opts
        };
        z.start_file(name.as_str(), o).map_err(|e| e.to_string())?;
        let mut src = std::fs::File::open(path).map_err(|e| format!("{}: {}", name, e))?;
        loop {
            let n = src.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            z.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            progress(done as f32 / total as f32);
        }
    }
    z.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

fn archive_stem(p: &Path) -> String {
    let n = crate::util::file_name(p);
    let l = n.to_lowercase();
    for suf in [".tar.gz", ".tgz", ".tar", ".zip", ".gz"] {
        if l.ends_with(suf) {
            return n[..n.len() - suf.len()].to_string();
        }
    }
    file_stem(p)
}

fn safe_join(base: &Path, name: &str) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    for comp in Path::new(&name.replace('\\', "/")).components() {
        match comp {
            std::path::Component::Normal(c) => out.push(c),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn extract(path: &Path, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let dest = unique_path(dir, &archive_stem(path), "");
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let l = path.to_string_lossy().to_lowercase();
    if l.ends_with(".zip") {
        let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
        let n = z.len().max(1);
        for i in 0..z.len() {
            let mut e = z.by_index(i).map_err(|e| e.to_string())?;
            let Some(rel) = e.enclosed_name() else { continue };
            let p = dest.join(rel);
            if e.is_dir() {
                std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
            } else {
                if let Some(pp) = p.parent() {
                    std::fs::create_dir_all(pp).map_err(|e| e.to_string())?;
                }
                let mut o = std::fs::File::create(&p).map_err(|e| e.to_string())?;
                std::io::copy(&mut e, &mut o).map_err(|e| e.to_string())?;
            }
            progress((i + 1) as f32 / n as f32);
        }
    } else {
        let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let total = f.metadata().map(|m| m.len()).unwrap_or(1).max(1);
        let rd: Box<dyn Read> = if l.ends_with(".tar") { Box::new(std::io::BufReader::new(f)) } else { Box::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f))) };
        if l.ends_with(".gz") && !l.ends_with(".tar.gz") {
            let _ = std::fs::remove_dir(&dest);
            let out = unique_path(dir, &archive_stem(path), "");
            let mut o = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            let mut rd = rd;
            std::io::copy(&mut rd, &mut o).map_err(|e| e.to_string())?;
            return Ok(out);
        }
        let mut ar = tar::Archive::new(rd);
        let mut done = 0u64;
        for e in ar.entries().map_err(|e| e.to_string())? {
            let mut e = e.map_err(|e| e.to_string())?;
            let name = e.path().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
            let Some(p) = safe_join(&dest, &name) else { continue };
            if let Some(pp) = p.parent() {
                std::fs::create_dir_all(pp).map_err(|e| e.to_string())?;
            }
            done += e.header().size().unwrap_or(0);
            e.unpack(&p).map_err(|e| e.to_string())?;
            progress((done as f32 / (total as f32 * 3.0)).min(0.99));
        }
    }
    Ok(dest)
}

fn zip_to_targz(path: &Path, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let out = unique_path(dir, &archive_stem(path), "tar.gz");
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
    let of = std::fs::File::create(&out).map_err(|e| e.to_string())?;
    let gz = flate2::write::GzEncoder::new(std::io::BufWriter::new(of), flate2::Compression::default());
    let mut tb = tar::Builder::new(gz);
    let n = z.len().max(1);
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = e.enclosed_name() else { continue };
        let name = name.to_string_lossy().replace('\\', "/");
        let mut h = tar::Header::new_gnu();
        if e.is_dir() {
            h.set_entry_type(tar::EntryType::Directory);
            h.set_size(0);
            h.set_mode(0o755);
            h.set_cksum();
            tb.append_data(&mut h, &name, std::io::empty()).map_err(|e| e.to_string())?;
        } else {
            h.set_size(e.size());
            h.set_mode(0o644);
            h.set_cksum();
            tb.append_data(&mut h, &name, &mut e).map_err(|e| e.to_string())?;
        }
        progress((i + 1) as f32 / n as f32);
    }
    tb.into_inner().map_err(|e| e.to_string())?.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

fn tar_to_zip(path: &Path, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let out = unique_path(dir, &archive_stem(path), "zip");
    let l = path.to_string_lossy().to_lowercase();
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let total = f.metadata().map(|m| m.len()).unwrap_or(1).max(1);
    let rd: Box<dyn Read> = if l.ends_with(".tar") { Box::new(std::io::BufReader::new(f)) } else { Box::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f))) };
    let mut ar = tar::Archive::new(rd);
    let of = std::fs::File::create(&out).map_err(|e| e.to_string())?;
    let mut z = zip::ZipWriter::new(std::io::BufWriter::new(of));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    let mut done = 0u64;
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        let name = e.path().map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        if safe_join(Path::new("x"), &name).is_none() {
            continue;
        }
        if e.header().entry_type().is_dir() {
            z.add_directory(name.trim_end_matches('/'), opts).map_err(|e| e.to_string())?;
        } else if e.header().entry_type().is_file() {
            z.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut z).map_err(|e| e.to_string())?;
        }
        done += e.header().size().unwrap_or(0);
        progress((done as f32 / (total as f32 * 3.0)).min(0.99));
    }
    z.finish().map_err(|e| e.to_string())?;
    Ok(out)
}
