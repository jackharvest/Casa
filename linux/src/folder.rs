//! The images that live alongside the one you opened, in the order your file
//! manager shows them.
//!
//! Trait 07, "respects the file manager's sort order", is the one Casa calls
//! its wedge: no other viewer walks a folder the way you sorted it. On KDE the
//! file manager is Dolphin, and Dolphin keeps per-folder view properties in
//! one of several places, tried here in the order Dolphin itself uses:
//!
//! 1. an extended attribute on the folder (`user.kde.fm.viewproperties#1`,
//!    Dolphin 24.05 and later),
//! 2. a `.directory` file inside the folder,
//! 3. a mirror under `~/.local/share/dolphin/view_properties/local/<path>`
//!    for folders Dolphin cannot write to,
//! 4. the global defaults (`…/view_properties/global/.directory`), which are
//!    also what every folder uses when "Use common display style for all
//!    folders" is on.
//!
//! Anything Dolphin does not tell us falls back to Dolphin's own default:
//! natural name order, ascending.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "webp", "tif", "tiff", "bmp", "dib", "ico",
    "tga", "qoi", "pnm", "pbm", "pgm", "ppm", "pam", "exr", "hdr", "heic", "heif", "hif", "avif",
    "svg", "svgz",
];

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Every MIME type we can open, for the desktop file.
pub const MIME_TYPES: &[&str] = &[
    "image/jpeg", "image/png", "image/apng", "image/gif", "image/webp", "image/tiff", "image/bmp",
    "image/x-bmp", "image/vnd.microsoft.icon", "image/x-icon", "image/x-tga", "image/x-qoi",
    "image/x-portable-anymap", "image/x-portable-bitmap", "image/x-portable-graymap",
    "image/x-portable-pixmap", "image/x-exr", "image/vnd.radiance", "image/heic", "image/heif",
    "image/avif", "image/svg+xml", "image/svg+xml-compressed",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortRole {
    Name,
    Type,
    Size,
    Modified,
    Created,
    Accessed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortOrder {
    pub role: SortRole,
    pub descending: bool,
}

impl Default for SortOrder {
    fn default() -> Self {
        SortOrder { role: SortRole::Name, descending: false }
    }
}

impl SortOrder {
    pub fn describe(&self) -> String {
        let role = match self.role {
            SortRole::Name => "name",
            SortRole::Type => "type",
            SortRole::Size => "size",
            SortRole::Modified => "date modified",
            SortRole::Created => "date created",
            SortRole::Accessed => "date accessed",
        };
        format!("{role}, {}", if self.descending { "descending" } else { "ascending" })
    }
}

pub struct Scan {
    pub files: Vec<PathBuf>,
    pub start: usize,
    pub order: SortOrder,
}

/// Lists the supported siblings of `file`, sorted the way Dolphin shows the
/// folder, and finds `file` among them.
pub fn scan_siblings(file: &Path) -> Scan {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let order = dolphin_sort_order(&dir);
    let mut files = list_images(&dir);
    sort(&mut files, order);
    // The opened file may be hidden or have an odd extension. Show it anyway
    // rather than silently substituting a different photo.
    let start = match files.iter().position(|p| *p == file) {
        Some(i) => i,
        None => {
            files.insert(0, file);
            0
        }
    };
    Scan { files, start, order }
}

pub fn scan_dir(dir: &Path) -> Scan {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let order = dolphin_sort_order(&dir);
    let mut files = list_images(&dir);
    sort(&mut files, order);
    Scan { files, start: 0, order }
}

fn list_images(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| e.file_type().map(|t| t.is_file() || t.is_symlink()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| is_supported(p) && p.is_file())
        .collect()
}

pub fn sort(files: &mut [PathBuf], order: SortOrder) {
    struct Keyed {
        name: String,
        ext: String,
        size: u64,
        modified: SystemTime,
        created: SystemTime,
        accessed: SystemTime,
    }
    let keyed = |p: &PathBuf| {
        let meta = std::fs::metadata(p).ok();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        Keyed {
            name,
            ext,
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH),
            created: meta.as_ref().and_then(|m| m.created().ok()).unwrap_or(SystemTime::UNIX_EPOCH),
            accessed: meta.as_ref().and_then(|m| m.accessed().ok()).unwrap_or(SystemTime::UNIX_EPOCH),
        }
    };
    let mut items: Vec<(Keyed, PathBuf)> = files.iter().map(|p| (keyed(p), p.clone())).collect();
    items.sort_by(|(a, _), (b, _)| {
        let by_name = natural_cmp(&a.name, &b.name);
        let primary = match order.role {
            SortRole::Name => Ordering::Equal,
            SortRole::Type => a.ext.cmp(&b.ext),
            SortRole::Size => a.size.cmp(&b.size),
            SortRole::Modified => a.modified.cmp(&b.modified),
            SortRole::Created => a.created.cmp(&b.created),
            SortRole::Accessed => a.accessed.cmp(&b.accessed),
        };
        // Dolphin breaks ties by name, in the same direction.
        let ordering = primary.then(by_name);
        if order.descending { ordering.reverse() } else { ordering }
    });
    for (slot, (_, path)) in files.iter_mut().zip(items) {
        *slot = path;
    }
}

/// Natural, case-insensitive: `IMG_2` before `IMG_10`, as Dolphin shows it.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    natord::compare_ignore_case(a, b).then_with(|| a.cmp(b))
}

// ---------------------------------------------------------------------------
// Dolphin view properties

const XATTR: &str = "user.kde.fm.viewproperties#1";

pub fn dolphin_sort_order(dir: &Path) -> SortOrder {
    let data = crate::platform::data_home().join("dolphin/view_properties");
    let dolphinrc = std::fs::read_to_string(crate::platform::config_home().join("dolphinrc")).unwrap_or_default();
    let general = ini_group(&dolphinrc, "General");
    let global_only = general.iter().any(|(k, v)| k == "GlobalViewProps" && v == "true");
    let reset_stamp = general.iter().find(|(k, _)| k == "ViewPropsTimestamp").map(|(_, v)| v.clone());

    let global = std::fs::read_to_string(data.join("global/.directory")).ok();
    let base = global.as_deref().map(parse_view_props).unwrap_or_default();

    if global_only {
        return base.resolve();
    }

    let candidates = [
        read_xattr(dir, XATTR),
        std::fs::read_to_string(dir.join(".directory")).ok(),
        std::fs::read_to_string(data.join(format!("local{}/.directory", dir.display()))).ok(),
    ];
    for text in candidates.into_iter().flatten() {
        let props = parse_view_props(&text);
        if !props.has_sorting() {
            continue;
        }
        // Dolphin ignores per-folder properties older than the last time the
        // user reset view properties everywhere.
        if let (Some(reset), Some(stamp)) = (&reset_stamp, &props.timestamp) {
            if timestamp_key(stamp) < timestamp_key(reset) {
                continue;
            }
        }
        return props.over(base).resolve();
    }
    base.resolve()
}

#[derive(Default, Clone, Debug)]
struct ViewProps {
    role: Option<String>,
    order: Option<String>,
    timestamp: Option<String>,
}

impl ViewProps {
    fn has_sorting(&self) -> bool {
        self.role.is_some() || self.order.is_some()
    }
    fn over(self, base: ViewProps) -> ViewProps {
        ViewProps {
            role: self.role.or(base.role),
            order: self.order.or(base.order),
            timestamp: self.timestamp,
        }
    }
    fn resolve(&self) -> SortOrder {
        let role = match self.role.as_deref() {
            Some("type") => SortRole::Type,
            Some("size") => SortRole::Size,
            Some("modificationtime") => SortRole::Modified,
            Some("creationtime") => SortRole::Created,
            Some("accesstime") => SortRole::Accessed,
            _ => SortRole::Name,
        };
        // Qt::SortOrder: 0 ascending, 1 descending.
        let descending = self.order.as_deref() == Some("1");
        SortOrder { role, descending }
    }
}

fn parse_view_props(text: &str) -> ViewProps {
    let group = ini_group(text, "Dolphin");
    let get = |key: &str| group.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    ViewProps { role: get("SortRole"), order: get("SortOrder"), timestamp: get("Timestamp") }
}

fn ini_group(text: &str, name: &str) -> Vec<(String, String)> {
    let header = format!("[{name}]");
    let mut inside = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == header;
            continue;
        }
        if inside {
            if let Some((k, v)) = line.split_once('=') {
                out.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
    }
    out
}

/// `2026,4,26,11,13,29.004` → comparable numbers.
fn timestamp_key(stamp: &str) -> Vec<f64> {
    stamp.split(',').map(|p| p.trim().parse::<f64>().unwrap_or(0.0)).collect()
}

fn read_xattr(path: &Path, name: &str) -> Option<String> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let cname = CString::new(name).ok()?;
    // SAFETY: valid NUL-terminated strings; buffer sized from the first call.
    unsafe {
        let len = libc::getxattr(cpath.as_ptr(), cname.as_ptr(), std::ptr::null_mut(), 0);
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let got = libc::getxattr(cpath.as_ptr(), cname.as_ptr(), buf.as_mut_ptr().cast(), buf.len());
        if got <= 0 {
            return None;
        }
        buf.truncate(got as usize);
        String::from_utf8(buf).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["IMG_10.jpg", "img_2.jpg", "IMG_1.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["IMG_1.jpg", "img_2.jpg", "IMG_10.jpg"]);
    }

    #[test]
    fn parses_dolphin_props() {
        let text = "[Dolphin]\nSortRole=modificationtime\nSortOrder=1\nTimestamp=2026,5,1,10,0,0\nVersion=4\n\n[Settings]\nHiddenFilesShown=false\n";
        let props = parse_view_props(text);
        assert_eq!(props.resolve(), SortOrder { role: SortRole::Modified, descending: true });
        assert!(timestamp_key("2026,4,26,11,13,29.004") < timestamp_key(props.timestamp.as_deref().unwrap()));
    }

    #[test]
    fn folder_props_override_global_only_where_given() {
        let global = parse_view_props("[Dolphin]\nSortRole=size\n");
        let local = parse_view_props("[Dolphin]\nSortOrder=1\n");
        assert_eq!(local.over(global).resolve(), SortOrder { role: SortRole::Size, descending: true });
    }

    #[test]
    fn defaults_to_name_ascending() {
        assert_eq!(parse_view_props("").resolve(), SortOrder::default());
    }
}
