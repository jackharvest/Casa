//! The Linux desktop around the viewer: XDG directories, file URIs, the
//! clipboard, the file manager, the trash and the open dialog.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
}

pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}
pub fn data_home() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}
pub fn cache_home() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}

/// Percent-encodes a path the way GLib's `g_filename_to_uri` does, which is
/// what the thumbnail spec's MD5 keys are computed over.
pub fn encode_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn file_uri(path: &Path) -> String {
    format!("file://{}", encode_path(path))
}

/// Copies the file itself (paste in Dolphin makes a copy; paste in a chat
/// app attaches it).
pub fn copy_file_to_clipboard(path: &Path) -> bool {
    pipe_to("wl-copy", &["--type", "text/uri-list"], format!("{}\r\n", file_uri(path)).as_bytes())
}

pub fn copy_text_to_clipboard(text: &str) -> bool {
    pipe_to("wl-copy", &[], text.as_bytes())
}

fn pipe_to(cmd: &str, args: &[&str], data: &[u8]) -> bool {
    let Ok(mut child) = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(data);
    }
    // wl-copy forks to serve the selection; the parent exits promptly.
    child.wait().map(|s| s.success()).unwrap_or(false)
}

/// Opens the folder in the file manager with the file selected.
pub fn reveal(path: &Path) {
    let ok = Command::new("dbus-send")
        .args([
            "--session",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{}", file_uri(path)),
            "string:",
        ])
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        if let Some(dir) = path.parent() {
            let _ = Command::new("xdg-open").arg(dir).spawn();
        }
    }
}

/// Asks for a file with the desktop's own dialog.
pub fn choose_file(start_dir: Option<&Path>) -> Option<PathBuf> {
    let start = start_dir.map(Path::to_path_buf).unwrap_or_else(|| {
        let pictures = home().join("Pictures");
        if pictures.is_dir() { pictures } else { home() }
    });
    let patterns: Vec<String> = [
        "jpg", "jpeg", "png", "gif", "webp", "tif", "tiff", "bmp", "heic", "heif", "avif", "svg", "ico",
        "tga", "qoi", "exr", "hdr", "pnm", "ppm",
    ]
    .iter()
    .map(|e| format!("*.{e} *.{}", e.to_uppercase()))
    .collect();
    let attempts: Vec<(&str, Vec<String>)> = vec![
        (
            "kdialog",
            vec![
                "--getopenfilename".into(),
                start.display().to_string(),
                format!("Images ({})", patterns.join(" ")),
                "--title".into(),
                "Open".into(),
            ],
        ),
        (
            "zenity",
            vec![
                "--file-selection".into(),
                format!("--filename={}/", start.display()),
                format!("--file-filter=Images | {}", patterns.join(" ")),
            ],
        ),
    ];
    for (cmd, args) in attempts {
        match Command::new(cmd).args(&args).stderr(Stdio::null()).output() {
            Ok(out) => {
                if !out.status.success() {
                    return None; // cancelled
                }
                let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return if chosen.is_empty() { None } else { Some(PathBuf::from(chosen)) };
            }
            Err(_) => continue,
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Trash, per the freedesktop.org Trash specification, so it can be undone.

#[derive(Clone, Debug)]
pub struct Trashed {
    pub original: PathBuf,
    pub in_trash: Option<PathBuf>,
    pub info: Option<PathBuf>,
}

impl Trashed {
    pub fn can_restore(&self) -> bool {
        self.in_trash.is_some()
    }
}

pub fn trash(path: &Path) -> Result<Trashed, String> {
    let trash = data_home().join("Trash");
    let files = trash.join("files");
    let info = trash.join("info");
    let direct = (|| -> std::io::Result<Trashed> {
        std::fs::create_dir_all(&files)?;
        std::fs::create_dir_all(&info)?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let (stem, ext) = match name.rfind('.') {
            Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
            _ => (name.clone(), String::new()),
        };
        for n in 0..10_000 {
            let candidate = if n == 0 { name.clone() } else { format!("{stem} ({n}){ext}") };
            let info_path = info.join(format!("{candidate}.trashinfo"));
            // Creating the .trashinfo exclusively reserves the name.
            let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&info_path) else {
                continue;
            };
            write!(
                f,
                "[Trash Info]\nPath={}\nDeletionDate={}\n",
                encode_path(path),
                local_timestamp()
            )?;
            drop(f);
            let target = files.join(&candidate);
            if let Err(e) = std::fs::rename(path, &target) {
                let _ = std::fs::remove_file(&info_path);
                return Err(e);
            }
            return Ok(Trashed { original: path.to_path_buf(), in_trash: Some(target), info: Some(info_path) });
        }
        Err(std::io::Error::other("no free name in trash"))
    })();
    match direct {
        Ok(t) => Ok(t),
        Err(_) => {
            // Another filesystem: let GIO find that volume's trash. It cannot
            // be undone from here, but it is still recoverable from the trash.
            let ok = Command::new("gio").arg("trash").arg(path).status().map(|s| s.success()).unwrap_or(false);
            if ok {
                Ok(Trashed { original: path.to_path_buf(), in_trash: None, info: None })
            } else {
                Err("Could not move to Trash".into())
            }
        }
    }
}

pub fn restore(t: &Trashed) -> Result<(), String> {
    let Some(from) = &t.in_trash else { return Err("Restore it from the Trash".into()) };
    if t.original.exists() {
        return Err("A file with that name is back in the folder".into());
    }
    std::fs::rename(from, &t.original).map_err(|e| e.to_string())?;
    if let Some(info) = &t.info {
        let _ = std::fs::remove_file(info);
    }
    Ok(())
}

fn local_timestamp() -> String {
    // SAFETY: plain libc time calls with stack-allocated outputs.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_glib() {
        assert_eq!(encode_path(Path::new("/home/a b/ü#.jpg")), "/home/a%20b/%C3%BC%23.jpg");
        assert_eq!(file_uri(Path::new("/x/(1).png")), "file:///x/(1).png");
    }

    #[test]
    fn parses_panels() {
        let p = parse_panels("top 30 false 800 0 3440 1440\nbottom 68 true 800 0 3440 1440\njunk\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].location, "bottom");
        assert!(p[1].floating);
        assert_eq!(p[1].screen, (800.0, 0.0, 3440.0, 1440.0));
    }
}

// ---------------------------------------------------------------------------
// Plasma panels. Wayland does not tell a window where the panels are, and a
// floating dock that windows may sit beneath would hide the filmstrip, the
// problem Casa solves on macOS by leaving the Dock alone. Plasma will say,
// over D-Bus.

#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub location: String,
    pub thickness: f32,
    pub floating: bool,
    /// The panel's screen, in logical pixels.
    pub screen: (f32, f32, f32, f32),
}

pub fn plasma_panels() -> Vec<Panel> {
    const SCRIPT: &str = "panels().forEach(function(p){ var g=screenGeometry(p.screen); \
        print(p.location+' '+p.height+' '+p.floating+' '+g.x+' '+g.y+' '+g.width+' '+g.height+'\\n') })";
    for cmd in ["qdbus6", "qdbus"] {
        let Ok(out) = Command::new(cmd)
            .args(["org.kde.plasmashell", "/PlasmaShell", "org.kde.PlasmaShell.evaluateScript", SCRIPT])
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            return Vec::new();
        }
        return parse_panels(&String::from_utf8_lossy(&out.stdout));
    }
    Vec::new()
}

fn parse_panels(text: &str) -> Vec<Panel> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() != 7 {
                return None;
            }
            let n = |i: usize| f[i].parse::<f32>().ok();
            Some(Panel {
                location: f[0].to_string(),
                thickness: n(1)?,
                floating: f[2] == "true",
                screen: (n(3)?, n(4)?, n(5)?, n(6)?),
            })
        })
        .collect()
}
