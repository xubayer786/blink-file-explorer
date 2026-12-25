//! Directory listing, sorting and recursive search.

use crate::config::SortCol;
use crate::util::{ext_lower, natural_cmp};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::SystemTime;

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE: u32 = 0x400;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    /// lowercase name, for sorting / type-ahead / filtering
    pub lc: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub attrs: u32,
    pub ext: String,
}

impl Entry {
    pub fn from_path(path: &Path) -> Option<Entry> {
        let md = std::fs::symlink_metadata(path).ok()?;
        let name = crate::util::file_name(path);
        Some(Self::build(name, path.to_path_buf(), &md))
    }

    pub fn build(name: String, path: PathBuf, md: &std::fs::Metadata) -> Entry {
        let attrs = md.file_attributes();
        let is_dir = attrs & ATTR_DIRECTORY != 0;
        let ext = if is_dir { String::new() } else { ext_lower(&name) };
        Entry {
            lc: name.to_lowercase(),
            name,
            path,
            is_dir,
            size: if is_dir { 0 } else { md.file_size() },
            modified: md.modified().ok(),
            created: md.created().ok(),
            attrs,
            ext,
        }
    }

    pub fn hidden(&self) -> bool {
        self.attrs & ATTR_HIDDEN != 0
    }
    /// "Protected operating system file" (hidden + system): hidden even when showing hidden items.
    pub fn protected(&self) -> bool {
        self.attrs & (ATTR_HIDDEN | ATTR_SYSTEM) == (ATTR_HIDDEN | ATTR_SYSTEM)
    }
    pub fn parent(&self) -> PathBuf {
        self.path.parent().map(|p| p.to_path_buf()).unwrap_or_default()
    }
    /// Name as shown when extensions are hidden.
    pub fn display_name(&self, show_ext: bool) -> &str {
        if show_ext || self.is_dir || self.ext.is_empty() {
            &self.name
        } else {
            let cut = self.name.len() - self.ext.len() - 1;
            if cut == 0 {
                &self.name
            } else {
                &self.name[..cut]
            }
        }
    }
}

pub fn list_dir(path: &Path) -> std::io::Result<Vec<Entry>> {
    let rd = std::fs::read_dir(path)?;
    let mut out = Vec::with_capacity(256);
    for de in rd.flatten() {
        // On Windows DirEntry::metadata comes straight from FindNextFileW: no extra syscalls.
        if let Ok(md) = de.metadata() {
            let name = de.file_name().to_string_lossy().into_owned();
            out.push(Entry::build(name, de.path(), &md));
        }
    }
    Ok(out)
}

pub fn sort_entries(v: &mut [Entry], col: SortCol, asc: bool) {
    use std::cmp::Ordering as O;
    v.sort_unstable_by(|a, b| {
        // Folders first when sorting by name, type, size or folder. Sorting by date mixes
        // folders and files purely by time, so the newest item is on top whatever it is.
        if col != SortCol::Modified {
            let dirs = b.is_dir.cmp(&a.is_dir);
            if dirs != O::Equal {
                return dirs;
            }
        }
        let o = match col {
            SortCol::Name => natural_cmp(&a.lc, &b.lc),
            SortCol::Modified => a.modified.cmp(&b.modified).then_with(|| natural_cmp(&a.lc, &b.lc)),
            SortCol::Type => a.ext.cmp(&b.ext).then_with(|| natural_cmp(&a.lc, &b.lc)),
            SortCol::Size => a.size.cmp(&b.size).then_with(|| natural_cmp(&a.lc, &b.lc)),
            SortCol::Folder => a.path.parent().cmp(&b.path.parent()).then_with(|| natural_cmp(&a.lc, &b.lc)),
        };
        if asc {
            o
        } else {
            o.reverse()
        }
    });
}

pub enum SearchMsg {
    Batch(Vec<Entry>),
    Done,
}

/// Recursive, parallel file name search. Matches if every whitespace separated term is contained
/// in the name (case-insensitive). Supports simple `*.ext` wildcards.
pub fn search(root: PathBuf, query: String, show_hidden: bool, cancel: Arc<AtomicBool>, tx: Sender<SearchMsg>, wake: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("search".into())
        .spawn(move || {
            let q = query.to_lowercase();
            let terms: Vec<String> = q.split_whitespace().map(|s| s.to_string()).collect();
            let mut batch = Vec::with_capacity(64);
            let mut last = std::time::Instant::now();
            let walker = jwalk::WalkDir::new(&root)
                .skip_hidden(!show_hidden)
                .follow_links(false)
                .parallelism(jwalk::Parallelism::RayonNewPool(0));
            for de in walker {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(de) = de else { continue };
                if de.depth() == 0 {
                    continue;
                }
                let name = de.file_name().to_string_lossy();
                let lc = name.to_lowercase();
                if terms.iter().all(|t| term_matches(&lc, t)) {
                    if let Some(e) = Entry::from_path(&de.path()) {
                        batch.push(e);
                    }
                }
                if !batch.is_empty() && (batch.len() >= 256 || last.elapsed().as_millis() > 120) {
                    if tx.send(SearchMsg::Batch(std::mem::take(&mut batch))).is_err() {
                        return;
                    }
                    wake();
                    last = std::time::Instant::now();
                }
            }
            if !batch.is_empty() {
                let _ = tx.send(SearchMsg::Batch(batch));
            }
            let _ = tx.send(SearchMsg::Done);
            wake();
        })
        .ok();
}

pub fn term_matches(name_lc: &str, term: &str) -> bool {
    if term.contains('*') || term.contains('?') {
        wildcard(name_lc.as_bytes(), term.as_bytes())
    } else {
        name_lc.contains(term)
    }
}

fn wildcard(s: &[u8], p: &[u8]) -> bool {
    let (mut si, mut pi) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == s[si]) {
            si += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            mark = si;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// Lists only subfolders (for the navigation tree and breadcrumb dropdowns).
pub fn list_subdirs(path: &Path, show_hidden: bool) -> Vec<PathBuf> {
    let mut v: Vec<(String, PathBuf)> = match std::fs::read_dir(path) {
        Ok(rd) => rd
            .flatten()
            .filter_map(|de| {
                let md = de.metadata().ok()?;
                let a = md.file_attributes();
                if a & ATTR_DIRECTORY == 0 {
                    return None;
                }
                if a & ATTR_HIDDEN != 0 && (!show_hidden || a & ATTR_SYSTEM != 0) {
                    return None;
                }
                Some((de.file_name().to_string_lossy().to_lowercase(), de.path()))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    v.into_iter().map(|x| x.1).collect()
}
