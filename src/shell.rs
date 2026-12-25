//! Windows shell integration: icons, thumbnails, file operations, clipboard,
//! native context menu, drag-out, known folders, drives and default-explorer registration.

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{Interface, GUID, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{BOOL, HANDLE, HGLOBAL, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, IDataObject, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::IImageList;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn set_main_hwnd(h: isize) {
    MAIN_HWND.store(h, Ordering::Relaxed);
}
pub fn main_hwnd() -> HWND {
    HWND(MAIN_HWND.load(Ordering::Relaxed) as *mut c_void)
}
pub fn main_hwnd_raw() -> isize {
    MAIN_HWND.load(Ordering::Relaxed)
}

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

pub fn com_init_sta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
}
pub fn com_init_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// An RGBA8 image produced by the shell.
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    pub premultiplied: bool,
}

// ---------------------------------------------------------------- icons

/// System image list sizes.
pub const SHIL_SMALL_: i32 = 1; // 16
pub const SHIL_LARGE_: i32 = 0; // 32
pub const SHIL_XL_: i32 = 2; // 48
pub const SHIL_JUMBO_: i32 = 4; // 256

pub enum IconSource<'a> {
    Path(&'a Path),
    Ext(&'a str),
    Folder,
    Drive(&'a Path),
}

pub fn icon(src: IconSource, shil: i32) -> Option<Rgba> {
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let (pathw, attrs, use_attr) = match src {
            IconSource::Path(p) | IconSource::Drive(p) => (wide(p), FILE_ATTRIBUTE_NORMAL, false),
            IconSource::Ext(e) => (wide(format!("file.{}", e)), FILE_ATTRIBUTE_NORMAL, true),
            IconSource::Folder => (wide("folder"), FILE_ATTRIBUTE_DIRECTORY, true),
        };
        let mut flags = SHGFI_SYSICONINDEX;
        if use_attr {
            flags |= SHGFI_USEFILEATTRIBUTES;
        }
        let r = SHGetFileInfoW(
            PCWSTR(pathw.as_ptr()),
            attrs,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if r == 0 {
            return None;
        }
        let il: IImageList = SHGetImageList(shil).ok()?;
        let hicon = il.GetIcon(sfi.iIcon, 0x1 /* ILD_TRANSPARENT */).ok()?;
        let img = hicon_to_rgba(hicon);
        let _ = DestroyIcon(hicon);
        let mut img = img?;
        if img.px.chunks_exact(4).all(|p| p[3] == 0) {
            return None; // blank: let the caller fall back to the generic icon
        }
        // Jumbo icons for files that only have a small icon come back as a 48px icon in the
        // top-left corner of a 256px canvas: crop to content so it scales nicely.
        if shil == SHIL_JUMBO_ {
            crop_small_jumbo(&mut img);
        }
        Some(img)
    }
}

fn crop_small_jumbo(img: &mut Rgba) {
    let (w, h) = (img.w, img.h);
    let mut maxx = 0;
    let mut maxy = 0;
    for y in 0..h {
        for x in 0..w {
            if img.px[(y * w + x) * 4 + 3] != 0 {
                maxx = maxx.max(x);
                maxy = maxy.max(y);
            }
        }
    }
    let side = maxx.max(maxy) + 1;
    if side <= 64 && side > 0 && w >= 256 {
        let s = side.max(48).min(w);
        let mut out = vec![0u8; s * s * 4];
        for y in 0..s {
            out[y * s * 4..(y + 1) * s * 4].copy_from_slice(&img.px[y * w * 4..y * w * 4 + s * 4]);
        }
        img.px = out;
        img.w = s;
        img.h = s;
    }
}

pub fn type_name(ext: &str) -> String {
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let p = wide(format!("file.{}", ext));
        let r = SHGetFileInfoW(
            PCWSTR(p.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        );
        if r == 0 {
            return String::new();
        }
        from_wide(&sfi.szTypeName)
    }
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Option<Rgba> {
    let mut ii = ICONINFO::default();
    GetIconInfo(hicon, &mut ii).ok()?;
    let color = ii.hbmColor;
    let mask = ii.hbmMask;
    let result = (|| {
        if color.is_invalid() {
            return None;
        }
        let (w, h) = bitmap_size(color)?;
        let mut px = bitmap_bits(color, w, h)?;
        let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
        if !has_alpha {
            if let Some(m) = bitmap_bits(mask, w, h) {
                for i in 0..(w * h) as usize {
                    px[i * 4 + 3] = if m[i * 4] == 0 { 255 } else { 0 };
                }
            } else {
                for i in 0..(w * h) as usize {
                    px[i * 4 + 3] = 255;
                }
            }
        }
        bgra_to_rgba(&mut px);
        Some(Rgba { w: w as usize, h: h as usize, px, premultiplied: false })
    })();
    if !color.is_invalid() {
        let _ = DeleteObject(color);
    }
    if !mask.is_invalid() {
        let _ = DeleteObject(mask);
    }
    result
}

unsafe fn bitmap_size(hbm: HBITMAP) -> Option<(i32, i32)> {
    let mut bm = BITMAP::default();
    let n = GetObjectW(hbm, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
    if n == 0 || bm.bmWidth <= 0 || bm.bmHeight == 0 {
        return None;
    }
    Some((bm.bmWidth, bm.bmHeight.abs()))
}

unsafe fn bitmap_bits(hbm: HBITMAP, w: i32, h: i32) -> Option<Vec<u8>> {
    let hdc = CreateCompatibleDC(HDC::default());
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let r = GetDIBits(hdc, hbm, 0, h as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
    let _ = DeleteDC(hdc);
    if r == 0 {
        None
    } else {
        Some(buf)
    }
}

fn bgra_to_rgba(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
}

/// Explorer's own thumbnail (or icon when `thumb_only` is false) for any file: images,
/// videos, PDFs, Office documents... uses the system thumbnail cache.
pub fn shell_image(path: &Path, size: i32, thumb_only: bool) -> Option<Rgba> {
    unsafe {
        let w = wide(path);
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let f: IShellItemImageFactory = item.cast().ok()?;
        let mut flags = SIIGBF_RESIZETOFIT;
        if thumb_only {
            flags |= SIIGBF_THUMBNAILONLY;
        }
        let hbm = f.GetImage(SIZE { cx: size, cy: size }, flags).ok()?;
        let res = (|| {
            let (w, h) = bitmap_size(hbm)?;
            let mut px = bitmap_bits(hbm, w, h)?;
            let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
            if !has_alpha {
                for p in px.chunks_exact_mut(4) {
                    p[3] = 255;
                }
            }
            bgra_to_rgba(&mut px);
            Some(Rgba { w: w as usize, h: h as usize, px, premultiplied: has_alpha })
        })();
        let _ = DeleteObject(hbm);
        res
    }
}

// ---------------------------------------------------------------- known folders & drives

pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), HANDLE::default()).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

pub struct UserFolders {
    pub items: Vec<(String, PathBuf)>,
}

pub fn user_folders() -> UserFolders {
    let list: [(&str, GUID); 6] = [
        ("Desktop", FOLDERID_Desktop),
        ("Downloads", FOLDERID_Downloads),
        ("Documents", FOLDERID_Documents),
        ("Pictures", FOLDERID_Pictures),
        ("Music", FOLDERID_Music),
        ("Videos", FOLDERID_Videos),
    ];
    let mut items = Vec::new();
    for (n, id) in list.iter() {
        if let Some(p) = known_folder(id) {
            items.push((n.to_string(), p));
        }
    }
    UserFolders { items }
}

pub fn recent_folder() -> Option<PathBuf> {
    known_folder(&FOLDERID_Recent)
}

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub label: String,
    pub total: u64,
    pub free: u64,
    pub kind: u32,
}

impl DriveInfo {
    pub fn display(&self) -> String {
        let letter = self.root.to_string_lossy().trim_end_matches('\\').to_string();
        let label = if self.label.is_empty() {
            match self.kind {
                2 => "USB Drive".to_string(),
                4 => "Network Drive".to_string(),
                5 => "DVD Drive".to_string(),
                _ => "Local Disk".to_string(),
            }
        } else {
            self.label.clone()
        };
        format!("{} ({})", label, letter)
    }
}

pub fn drive_roots() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i as u8) as char)))
        .collect()
}

pub fn drive_info(root: &Path) -> DriveInfo {
    unsafe {
        let w = wide(root);
        let kind = GetDriveTypeW(PCWSTR(w.as_ptr()));
        let mut label = [0u16; 261];
        let mut fs = [0u16; 64];
        let _ = GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, Some(&mut fs));
        let mut free = 0u64;
        let mut total = 0u64;
        let _ = GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), Some(&mut total), None);
        DriveInfo { root: root.to_path_buf(), label: from_wide(&label), total, free, kind }
    }
}

// ---------------------------------------------------------------- launching

pub fn open(path: &Path) -> Result<(), String> {
    shell_execute(None, path, None, path.parent())
}

pub fn open_with_dialog(path: &Path) -> Result<(), String> {
    shell_execute(Some("openas"), path, None, path.parent())
}

pub fn run_as_admin(path: &Path) -> Result<(), String> {
    shell_execute(Some("runas"), path, None, path.parent())
}

pub fn shell_execute(verb: Option<&str>, file: &Path, params: Option<&str>, dir: Option<&Path>) -> Result<(), String> {
    unsafe {
        let fw = wide(file);
        let vw = verb.map(wide);
        let pw = params.map(wide);
        let dw = dir.map(wide);
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
            hwnd: main_hwnd(),
            lpVerb: vw.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            lpFile: PCWSTR(fw.as_ptr()),
            lpParameters: pw.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            lpDirectory: dw.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if verb.is_none() {
            sei.fMask = SEE_MASK_FLAG_NO_UI;
        }
        ShellExecuteExW(&mut sei).map_err(|e| e.message().to_string())
    }
}

/// Runs a command line string the way the Run box / Explorer address bar does (e.g. "cmd", a URL).
pub fn run_command(cmd: &str) -> bool {
    unsafe {
        let w = wide(cmd);
        let r = ShellExecuteW(main_hwnd(), PCWSTR::null(), PCWSTR(w.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        r.0 as isize > 32
    }
}

pub fn properties(paths: &[PathBuf]) {
    if paths.len() == 1 {
        let _ = shell_execute(Some("properties"), &paths[0], None, None);
        return;
    }
    unsafe {
        if let Some(dobj) = data_object(paths) {
            let _ = SHMultiFileProperties(&dobj, 0);
        }
    }
}

pub fn open_terminal(dir: &Path) {
    use std::os::windows::process::CommandExt;
    let ok = std::process::Command::new("wt.exe").arg("-d").arg(dir).creation_flags(0x08000000).spawn().is_ok();
    if !ok {
        let _ = std::process::Command::new("powershell.exe").current_dir(dir).spawn();
    }
}

pub fn open_in_real_explorer(arg: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(arg).spawn();
}

// ---------------------------------------------------------------- file operations

fn multi_sz(paths: &[PathBuf]) -> Vec<u16> {
    let mut v = Vec::new();
    for p in paths {
        v.extend(p.as_os_str().encode_wide());
        v.push(0);
    }
    v.push(0);
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileOp {
    Copy,
    Move,
    Recycle,
    DeletePermanently,
}

/// Runs a shell file operation (native progress + conflict dialogs). Blocking: call from a worker.
pub fn file_op(op: FileOp, from: &[PathBuf], to: Option<&Path>, hwnd: isize) -> Result<bool, String> {
    if from.is_empty() {
        return Ok(true);
    }
    unsafe {
        let src = multi_sz(from);
        let dst = to.map(|t| multi_sz(&[t.to_path_buf()]));
        let mut flags: u32 = FOF_ALLOWUNDO.0 as u32;
        let func = match op {
            FileOp::Copy => FO_COPY,
            FileOp::Move => FO_MOVE,
            FileOp::Recycle => {
                if !CONFIRM_RECYCLE.load(std::sync::atomic::Ordering::Relaxed) {
                    flags |= FOF_NOCONFIRMATION.0 as u32;
                }
                FO_DELETE
            }
            FileOp::DeletePermanently => {
                flags &= !(FOF_ALLOWUNDO.0 as u32);
                FO_DELETE
            }
        };
        // Pasting into the same folder: create "name - Copy" like Explorer.
        if op == FileOp::Copy {
            if let Some(t) = to {
                if from.iter().any(|f| f.parent() == Some(t)) {
                    flags |= FOF_RENAMEONCOLLISION.0 as u32;
                }
            }
        }
        let mut s = SHFILEOPSTRUCTW {
            hwnd: HWND(hwnd as *mut c_void),
            wFunc: func,
            pFrom: PCWSTR(src.as_ptr()),
            pTo: dst.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
            fFlags: flags as u16,
            ..Default::default()
        };
        let r = SHFileOperationW(&mut s);
        if r != 0 && r != 0x4C7 {
            return Err(format!("The operation could not be completed (error 0x{:X}).", r));
        }
        Ok(!s.fAnyOperationsAborted.as_bool() && r == 0)
    }
}

// ---------------------------------------------------------------- clipboard

fn cf_drop_effect() -> u32 {
    unsafe { RegisterClipboardFormatW(windows::core::w!("Preferred DropEffect")) }
}

const CF_HDROP: u32 = 15;
const CF_UNICODETEXT: u32 = 13;

pub fn clipboard_set_files(paths: &[PathBuf], cut: bool) -> bool {
    unsafe {
        // DROPFILES header (20 bytes) followed by a double-null terminated wide list.
        let list = multi_sz(paths);
        let header = 20usize;
        let size = header + list.len() * 2;
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, size) else { return false };
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return false;
        }
        std::ptr::write_bytes(p, 0, header);
        *(p as *mut u32) = header as u32; // pFiles
        *(p.add(16) as *mut u32) = 1; // fWide
        std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, p.add(header), list.len() * 2);
        let _ = GlobalUnlock(h);

        let Ok(h2) = GlobalAlloc(GMEM_MOVEABLE, 4) else { return false };
        let p2 = GlobalLock(h2) as *mut u32;
        *p2 = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0 };
        let _ = GlobalUnlock(h2);

        if OpenClipboard(main_hwnd()).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_HDROP, HANDLE(h.0)).is_ok();
        let _ = SetClipboardData(cf_drop_effect(), HANDLE(h2.0));
        let _ = CloseClipboard();
        ok
    }
}

pub fn clipboard_set_text(text: &str) -> bool {
    unsafe {
        let w = wide(text);
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) else { return false };
        let p = GlobalLock(h) as *mut u16;
        std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
        let _ = GlobalUnlock(h);
        if OpenClipboard(main_hwnd()).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_UNICODETEXT, HANDLE(h.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

pub fn clipboard_has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP).is_ok() }
}

/// Returns (files, is_cut).
pub fn clipboard_get_files() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP).is_err() {
            return None;
        }
        OpenClipboard(main_hwnd()).ok()?;
        let res = (|| {
            let h = GetClipboardData(CF_HDROP).ok()?;
            let hdrop = HDROP(h.0);
            let n = DragQueryFileW(hdrop, 0xFFFFFFFF, None);
            let mut files = Vec::with_capacity(n as usize);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None);
                let mut buf = vec![0u16; len as usize + 1];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                files.push(PathBuf::from(from_wide(&buf)));
            }
            let mut cut = false;
            if let Ok(he) = GetClipboardData(cf_drop_effect()) {
                let hg = HGLOBAL(he.0);
                if GlobalSize(hg) >= 4 {
                    let p = GlobalLock(hg) as *const u32;
                    if !p.is_null() {
                        cut = *p & DROPEFFECT_MOVE.0 != 0 && *p & DROPEFFECT_COPY.0 == 0;
                        let _ = GlobalUnlock(hg);
                    }
                }
            }
            Some((files, cut))
        })();
        let _ = CloseClipboard();
        res
    }
}

// ---------------------------------------------------------------- pidl helpers

struct Pidls {
    abs: Vec<*mut ITEMIDLIST>,
}
impl Drop for Pidls {
    fn drop(&mut self) {
        for p in &self.abs {
            unsafe { CoTaskMemFree(Some(*p as *const c_void)) };
        }
    }
}

unsafe fn parse_pidls(paths: &[PathBuf]) -> Option<Pidls> {
    let mut abs = Vec::with_capacity(paths.len());
    for p in paths {
        let w = wide(p);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_err() || pidl.is_null() {
            let pid = Pidls { abs };
            drop(pid);
            return None;
        }
        abs.push(pidl);
    }
    Some(Pidls { abs })
}

/// Children pidls (relative to a common parent) + the parent IShellFolder.
unsafe fn parent_and_children(pidls: &Pidls) -> Option<(IShellFolder, Vec<*const ITEMIDLIST>)> {
    let mut folder: Option<IShellFolder> = None;
    let mut kids = Vec::new();
    for &p in &pidls.abs {
        let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
        let f: IShellFolder = SHBindToParent(p, Some(&mut last)).ok()?;
        if folder.is_none() {
            folder = Some(f);
        }
        kids.push(last as *const ITEMIDLIST);
    }
    folder.map(|f| (f, kids))
}

pub fn data_object(paths: &[PathBuf]) -> Option<IDataObject> {
    unsafe {
        let pidls = parse_pidls(paths)?;
        let (folder, kids) = parent_and_children(&pidls)?;
        folder.GetUIObjectOf(main_hwnd(), &kids, None).ok()
    }
}

/// Shows the real Windows shell context menu ("Show more options") at screen coordinates.
pub fn show_native_context_menu(paths: &[PathBuf], screen_x: i32, screen_y: i32) -> Result<(), String> {
    unsafe {
        let pidls = parse_pidls(paths).ok_or("Could not resolve items")?;
        let (folder, kids) = parent_and_children(&pidls).ok_or("Could not resolve parent folder")?;
        let cm: IContextMenu = folder.GetUIObjectOf(main_hwnd(), &kids, None).map_err(|e| e.message().to_string())?;
        let menu = CreatePopupMenu().map_err(|e| e.message().to_string())?;
        const FIRST: u32 = 1;
        const LAST: u32 = 0x7FFF;
        let shift = windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0;
        let mut flags = CMF_NORMAL | CMF_CANRENAME;
        if shift {
            flags |= CMF_EXTENDEDVERBS;
        }
        cm.QueryContextMenu(menu, 0, FIRST, LAST, flags).map_err(|e| e.message().to_string())?;
        let hwnd = main_hwnd();
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, screen_x, screen_y, hwnd, None);
        let id = cmd.0 as u32;
        if id >= FIRST {
            let info = CMINVOKECOMMANDINFO {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                hwnd,
                lpVerb: PCSTR((id - FIRST) as usize as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let _ = cm.InvokeCommand(&info);
        }
        let _ = DestroyMenu(menu);
        Ok(())
    }
}

/// OLE drag of files out of the window (to Explorer, desktop, mail, chat apps...).
/// Blocking: runs the system drag loop. Returns the performed effect.
pub fn drag_out(paths: &[PathBuf]) -> Option<DROPEFFECT> {
    unsafe {
        let dobj = data_object(paths)?;
        SHDoDragDrop(main_hwnd(), &dobj, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK).ok()
    }
}

pub fn cursor_pos() -> (i32, i32) {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        (p.x, p.y)
    }
}

pub fn left_button_down() -> bool {
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x01) < 0 }
}

/// Rounded corners for our undecorated window (Windows 11).
pub fn style_window(hwnd: isize) {
    use windows::Win32::Graphics::Dwm::*;
    unsafe {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            HWND(hwnd as *mut c_void),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const c_void,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

// ---------------------------------------------------------------- registry

fn reg_read_dword(root: HKEY, sub: &str, name: &str) -> Option<u32> {
    unsafe {
        let s = wide(sub);
        let n = wide(name);
        let mut data = 0u32;
        let mut len = 4u32;
        let r = RegGetValueW(
            root,
            PCWSTR(s.as_ptr()),
            PCWSTR(n.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut len),
        );
        if r.is_ok() {
            Some(data)
        } else {
            None
        }
    }
}

fn reg_set_sz(root: HKEY, sub: &str, name: Option<&str>, value: &str) -> bool {
    unsafe {
        let s = wide(sub);
        let mut key = HKEY::default();
        if RegCreateKeyExW(root, PCWSTR(s.as_ptr()), 0, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
            .is_err()
        {
            return false;
        }
        let v = wide(value);
        let n = name.map(wide);
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let r = RegSetValueExW(key, n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()), 0, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        r.is_ok()
    }
}

fn reg_delete_value(root: HKEY, sub: &str, name: Option<&str>) {
    unsafe {
        let s = wide(sub);
        let n = name.map(wide);
        let _ = RegDeleteKeyValueW(root, PCWSTR(s.as_ptr()), n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()));
    }
}

fn reg_delete_tree(root: HKEY, sub: &str) {
    unsafe {
        let s = wide(sub);
        let _ = RegDeleteTreeW(root, PCWSTR(s.as_ptr()));
        let _ = RegDeleteKeyW(root, PCWSTR(s.as_ptr()));
    }
}

fn reg_read_sz(root: HKEY, sub: &str, name: Option<&str>) -> Option<String> {
    unsafe {
        let s = wide(sub);
        let n = name.map(wide);
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let r = RegGetValueW(
            root,
            PCWSTR(s.as_ptr()),
            n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut len),
        );
        if r.is_ok() {
            Some(from_wide(&buf))
        } else {
            None
        }
    }
}

/// (show hidden files, show file extensions) as configured in Windows Explorer.
pub fn explorer_view_defaults() -> (bool, bool) {
    let k = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    let hidden = reg_read_dword(HKEY_CURRENT_USER, k, "Hidden").map(|v| v == 1).unwrap_or(false);
    let ext = reg_read_dword(HKEY_CURRENT_USER, k, "HideFileExt").map(|v| v == 0).unwrap_or(false);
    (hidden, ext)
}

pub fn system_uses_dark() -> bool {
    reg_read_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    )
    .map(|v| v == 0)
    .unwrap_or(false)
}

pub fn accent_color() -> Option<[u8; 3]> {
    // AccentColor is ABGR.
    let v = reg_read_dword(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\DWM", "AccentColor")?;
    Some([(v & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, ((v >> 16) & 0xFF) as u8])
}

const VERB: &str = "blink";
const LEGACY_VERB: &str = "flint";
const THIS_PC_CLSID: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

/// Makes Blink the handler for opening folders and drives (and Win+E) for the current user.
/// Fully reversible with `unset_default_explorer`; no admin rights needed.
pub fn set_default_explorer() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy().to_string();
    let cmd = format!("\"{}\" \"%1\"", exe);
    let hk = HKEY_CURRENT_USER;
    let mut ok = true;
    for cls in ["Directory", "Drive"] {
        ok &= reg_set_sz(hk, &format!(r"Software\Classes\{}\shell", cls), None, VERB);
        ok &= reg_set_sz(hk, &format!(r"Software\Classes\{}\shell\{}", cls, VERB), None, "Open in Blink");
        ok &= reg_set_sz(hk, &format!(r"Software\Classes\{}\shell\{}\command", cls, VERB), None, &cmd);
    }
    // Win+E and "This PC"
    ok &= reg_set_sz(hk, &format!(r"{}\shell\opennewwindow\command", THIS_PC_CLSID), None, &format!("\"{}\"", exe));
    ok &= reg_set_sz(hk, &format!(r"{}\shell\opennewwindow\command", THIS_PC_CLSID), Some("DelegateExecute"), "");
    if ok {
        Ok(())
    } else {
        Err("Could not write the registry keys.".into())
    }
}

pub fn unset_default_explorer() {
    let hk = HKEY_CURRENT_USER;
    for cls in ["Directory", "Drive"] {
        let shell = format!(r"Software\Classes\{}\shell", cls);
        if reg_read_sz(hk, &shell, None).as_deref() == Some(VERB) {
            reg_delete_value(hk, &shell, None);
        }
        reg_delete_tree(hk, &format!(r"{}\{}", shell, VERB));
        // Registration left by the old name of the app (Flint).
        if reg_read_sz(hk, &shell, None).as_deref() == Some(LEGACY_VERB) {
            reg_delete_value(hk, &shell, None);
        }
        reg_delete_tree(hk, &format!(r"{}\{}", shell, LEGACY_VERB));
    }
    reg_delete_tree(hk, THIS_PC_CLSID);
}

pub fn is_default_explorer() -> bool {
    reg_read_sz(HKEY_CURRENT_USER, r"Software\Classes\Directory\shell", None).as_deref() == Some(VERB)
}

/// Keeps the registered path current if the exe was moved.
pub fn refresh_default_registration() {
    if is_default_explorer() {
        let _ = set_default_explorer();
    }
}

pub fn has_com_class(progid: &str) -> bool {
    reg_read_sz(HKEY_CLASSES_ROOT, &format!(r"{}\CLSID", progid), None).is_some()
}

#[allow(dead_code)]
fn _unused(_: BOOL, _: FILE_FLAGS_AND_ATTRIBUTES, _: HSTRING) {}

// ---------------------------------------------------------------- "Open with" apps

/// Apps Windows recommends for an extension (the "Open with" submenu), cached per
/// extension: the context menu is redrawn every frame while open.
pub fn open_with_apps(ext: &str) -> Vec<(String, Option<PathBuf>)> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<String, Vec<(String, Option<PathBuf>)>>>> = Mutex::new(None);
    if let Some(v) = CACHE.lock().unwrap().get_or_insert_with(HashMap::new).get(ext) {
        return v.clone();
    }
    let v = enum_handlers(ext).into_iter().map(|(name, icon, _)| (name, icon)).collect::<Vec<_>>();
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(ext.to_string(), v.clone());
    v
}

fn enum_handlers(ext: &str) -> Vec<(String, Option<PathBuf>, IAssocHandler)> {
    let mut out = Vec::new();
    if ext.is_empty() {
        return out;
    }
    unsafe {
        let e = wide(format!(".{}", ext));
        let Ok(en) = SHAssocEnumHandlers(PCWSTR(e.as_ptr()), ASSOC_FILTER_RECOMMENDED) else { return out };
        loop {
            let mut slot: [Option<IAssocHandler>; 1] = [None];
            let mut got = 0u32;
            if en.Next(&mut slot, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(h) = slot[0].take() else { break };
            let Ok(n) = h.GetUIName() else { continue };
            let name = n.to_string().unwrap_or_default();
            CoTaskMemFree(Some(n.0 as *const c_void));
            let mut ip = windows::core::PWSTR::null();
            let mut idx = 0i32;
            let icon = if h.GetIconLocation(&mut ip, &mut idx).is_ok() && !ip.is_null() {
                let s = ip.to_string().unwrap_or_default();
                CoTaskMemFree(Some(ip.0 as *const c_void));
                let p = PathBuf::from(expand_env_str(&s));
                p.is_file().then_some(p)
            } else {
                None
            };
            // Internal handlers report ids like "Windows.System.Launcher" instead of names.
            let internal = !name.contains(' ') && name.matches('.').count() >= 2;
            if !name.is_empty() && !internal && !out.iter().any(|(n, _, _)| *n == name) {
                out.push((name, icon, h));
            }
            if out.len() >= 12 {
                break;
            }
        }
    }
    out
}

fn expand_env_str(s: &str) -> String {
    crate::util::expand_env(s)
}

/// Opens `paths` with the "Open with" app called `name`.
pub fn open_with_app(ext: &str, name: &str, paths: &[PathBuf]) -> Result<(), String> {
    let handlers = enum_handlers(ext);
    let Some((_, _, h)) = handlers.into_iter().find(|(n, _, _)| n == name) else {
        return Err(format!("{} is no longer available", name));
    };
    let dobj = data_object(paths).ok_or("Couldn't hand the files to the app")?;
    unsafe { h.Invoke(&dobj).map_err(|e| e.message().to_string()) }
}

/// Sets an image as the desktop wallpaper.
pub fn set_wallpaper(path: &Path) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let mut w = wide(path);
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(w.as_mut_ptr() as *mut c_void), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE).is_ok()
    }
}

/// Ask before sending items to the Recycle Bin (Settings > Files).
pub static CONFIRM_RECYCLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Standard Windows "Select folder" / "Open file" dialog. Blocks until the user picks or cancels.
pub fn pick_path(folder: bool) -> Option<PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let mut opts = dlg.GetOptions().ok()?;
        opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        if folder {
            opts |= FOS_PICKFOLDERS;
        } else {
            opts |= FOS_FILEMUSTEXIST;
        }
        let _ = dlg.SetOptions(opts);
        let _ = dlg.SetTitle(&HSTRING::from(if folder { "Pin a folder to the sidebar" } else { "Pin a file to the sidebar" }));
        dlg.Show(main_hwnd()).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(PathBuf::from)
    }
}
