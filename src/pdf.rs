//! PDF rendering through the built-in Windows.Data.Pdf engine (no external DLLs).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::HSTRING;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};

pub enum PdfResp {
    Opened(u32),
    Page(u32, image::RgbaImage),
    Error(String),
}

pub struct PdfViewer {
    tx: Sender<(u32, u32)>,
    pub rx: Receiver<PdfResp>,
}

fn load(path: &Path) -> windows::core::Result<PdfDocument> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.get()?;
    PdfDocument::LoadFromFileAsync(&file)?.get()
}

fn render(doc: &PdfDocument, index: u32, width: u32) -> Result<image::RgbaImage, String> {
    let r = (|| -> windows::core::Result<Vec<u8>> {
        let page = doc.GetPage(index)?;
        let size = page.Size()?;
        let opts = PdfPageRenderOptions::new()?;
        let w = width.max(16);
        let h = ((w as f32) * size.Height / size.Width.max(1.0)).max(16.0) as u32;
        opts.SetDestinationWidth(w)?;
        opts.SetDestinationHeight(h)?;
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &opts)?.get()?;
        let n = stream.Size()? as u32;
        let input = stream.GetInputStreamAt(0)?;
        let reader = DataReader::CreateDataReader(&input)?;
        reader.LoadAsync(n)?.get()?;
        let mut buf = vec![0u8; n as usize];
        reader.ReadBytes(&mut buf)?;
        Ok(buf)
    })()
    .map_err(|e| e.message().to_string())?;
    let img = image::load_from_memory(&r).map_err(|e| e.to_string())?;
    Ok(img.to_rgba8())
}

impl PdfViewer {
    pub fn open(path: PathBuf, ctx: egui::Context) -> PdfViewer {
        let (tx, req_rx) = channel::<(u32, u32)>();
        let (resp_tx, rx) = channel();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || {
                crate::shell::com_init_mta();
                let doc = match load(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = resp_tx.send(PdfResp::Error(format!("Can't open this PDF: {}", e.message())));
                        ctx.request_repaint();
                        return;
                    }
                };
                let count = doc.PageCount().unwrap_or(0);
                let _ = resp_tx.send(PdfResp::Opened(count));
                ctx.request_repaint();
                while let Ok(mut req) = req_rx.recv() {
                    // Only render the latest request (fast page flipping).
                    while let Ok(r) = req_rx.try_recv() {
                        req = r;
                    }
                    let (page, width) = req;
                    if page >= count {
                        continue;
                    }
                    match render(&doc, page, width) {
                        Ok(img) => {
                            let _ = resp_tx.send(PdfResp::Page(page, img));
                        }
                        Err(e) => {
                            let _ = resp_tx.send(PdfResp::Error(e));
                        }
                    }
                    ctx.request_repaint();
                }
            })
            .ok();
        PdfViewer { tx, rx }
    }

    pub fn request(&self, page: u32, width: u32) {
        let _ = self.tx.send((page, width));
    }
}

/// Blocking: renders every page (for conversion). Calls `f(page_index, page_count, image)`.
pub fn render_all(path: &Path, width: u32, mut f: impl FnMut(u32, u32, image::RgbaImage) -> Result<(), String>) -> Result<u32, String> {
    crate::shell::com_init_mta();
    let doc = load(path).map_err(|e| e.message().to_string())?;
    let count = doc.PageCount().map_err(|e| e.message().to_string())?;
    for i in 0..count {
        let img = render(&doc, i, width)?;
        f(i, count, img)?;
    }
    Ok(count)
}
