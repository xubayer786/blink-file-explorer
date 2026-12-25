//! Self-update from GitHub Releases.
//!
//! Blink asks GitHub for the latest release of the repository below. If its version is
//! newer than this build, the user can update in one click: the new Blink.exe is downloaded
//! next to the running one, swapped in (a running exe can be renamed on Windows) and started.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::core::HSTRING;
use windows::Win32::System::Com::Urlmon::URLDownloadToFileW;

pub const REPO: &str = "xubayer786/blink-file-explorer";
pub const ASSET: &str = "Blink.exe";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub page: String,
}

#[derive(Clone, Debug)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release),
    /// New version is in place; restart to use it.
    Ready(Release),
    Failed(String),
}

#[derive(Clone)]
pub struct Updater {
    pub state: Arc<Mutex<State>>,
}

impl Default for Updater {
    fn default() -> Self {
        Updater { state: Arc::new(Mutex::new(State::Idle)) }
    }
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn releases_page() -> String {
    format!("https://github.com/{}/releases", REPO)
}

fn parse_version(s: &str) -> (u32, u32, u32) {
    let mut it = s.trim().trim_start_matches(['v', 'V']).split(|c: char| c == '.' || c == '-').map(|p| p.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

fn download(url: &str, dest: &Path) -> Result<(), String> {
    unsafe { URLDownloadToFileW(None, &HSTRING::from(url), &HSTRING::from(dest.as_os_str()), 0, None) }.map_err(|e| format!("Download failed: {}", e.message()))
}

fn fetch_latest() -> Result<Option<Release>, String> {
    let tmp = std::env::temp_dir().join(format!("blink-update-{}.json", std::process::id()));
    // The query string keeps Windows' download cache from serving an old answer.
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let url = format!("https://api.github.com/repos/{}/releases/latest?t={}", REPO, stamp);
    download(&url, &tmp).map_err(|_| "Couldn't reach GitHub. Check your internet connection.".to_string())?;
    let bytes = std::fs::read(&tmp).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp);
    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| "GitHub sent an unexpected answer.".to_string())?;
    let Some(tag) = v.get("tag_name").and_then(|t| t.as_str()) else {
        return Ok(None);
    };
    let asset = v.get("assets").and_then(|a| a.as_array()).and_then(|a| {
        a.iter().find(|x| x.get("name").and_then(|n| n.as_str()).map(|n| n.eq_ignore_ascii_case(ASSET)).unwrap_or(false))
    });
    let Some(url) = asset.and_then(|a| a.get("browser_download_url")).and_then(|u| u.as_str()) else {
        return Ok(None);
    };
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        notes: v.get("body").and_then(|b| b.as_str()).unwrap_or("").trim().to_string(),
        url: url.to_string(),
        page: v.get("html_url").and_then(|u| u.as_str()).map(|s| s.to_string()).unwrap_or_else(releases_page),
    }))
}

impl Updater {
    pub fn get(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn set(&self, s: State) {
        *self.state.lock().unwrap() = s;
    }

    /// Checks GitHub in the background. `delay_ms` lets startup finish first.
    pub fn check(&self, ctx: &egui::Context, delay_ms: u64) {
        if matches!(self.get(), State::Checking | State::Downloading(_) | State::Ready(_)) {
            return;
        }
        self.set(State::Checking);
        let me = self.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let s = match fetch_latest() {
                    Ok(Some(r)) if is_newer(&r.version, current_version()) => State::Available(r),
                    Ok(_) => State::UpToDate,
                    Err(e) => State::Failed(e),
                };
                me.set(s);
                ctx.request_repaint();
            })
            .ok();
    }

    /// Downloads the release and swaps it in place of the running exe.
    pub fn install(&self, ctx: &egui::Context, rel: Release) {
        self.set(State::Downloading(rel.clone()));
        let me = self.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("update-install".into())
            .spawn(move || {
                let s = match install_now(&rel) {
                    Ok(()) => State::Ready(rel),
                    Err(e) => State::Failed(e),
                };
                me.set(s);
                ctx.request_repaint();
            })
            .ok();
    }
}

fn install_now(rel: &Release) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("No folder for Blink.exe")?.to_path_buf();
    let tmp = dir.join("Blink.update.tmp");
    let _ = std::fs::remove_file(&tmp);
    download(&rel.url, &tmp).map_err(|e| {
        if std::fs::write(dir.join(".blink-write-test"), b"").is_err() {
            "Blink can't write to its own folder. Download the new version from GitHub instead.".to_string()
        } else {
            e
        }
    })?;
    let _ = std::fs::remove_file(dir.join(".blink-write-test"));
    // Sanity check: a real Windows program, not an error page.
    let head = std::fs::read(&tmp).map_err(|e| e.to_string())?;
    if head.len() < 1_000_000 || &head[..2] != b"MZ" {
        let _ = std::fs::remove_file(&tmp);
        return Err("The downloaded file doesn't look like Blink. Try again later.".into());
    }
    let old = old_exe_path(&exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("Couldn't replace Blink.exe: {}", e))?;
    if let Err(e) = std::fs::rename(&tmp, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("Couldn't replace Blink.exe: {}", e));
    }
    Ok(())
}

fn old_exe_path(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.old", exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ASSET.into())))
}

/// Removes the previous version left behind by an update (it was still running then).
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_exe_path(&exe));
        if let Some(d) = exe.parent() {
            let _ = std::fs::remove_file(d.join("Blink.update.tmp"));
        }
    }
}
