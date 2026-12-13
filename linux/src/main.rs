//! Casa for Linux: a fast, chromeless photo viewer for Wayland, in the spirit
//! of the old Picasa Photo Viewer. A port of the macOS original.

mod anim;
mod app;
mod chrome;
mod decode;
mod folder;
mod geometry;
mod pipeline;
mod platform;

use std::path::PathBuf;

use winit::event_loop::EventLoop;

const USAGE: &str = "\
Casa — a fast, chromeless photo viewer

Usage: casa [OPTIONS] [FILE|FOLDER]...

  One file opens it and lets you walk its folder, in Dolphin's sort order.
  A folder opens its first image. Several files are walked in the order given.
  With nothing, asks for a file.

Options:
  --perform STEPS   Comma-separated scripted steps, 1.2 s apart (for testing):
                    next prev first last zoomin zoomout wheel:x/y/n fit actual
                    rotate windowed fullscreen slideshow filmstrip chrome
                    nochrome hover:x/y shot:FILE.png close quit
  --selfcheck DIR   Decode every image in DIR without a window, report timings
  -h, --help        Show this help
  -V, --version     Show the version
";

pub static LAUNCHED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() {
    LAUNCHED.get_or_init(std::time::Instant::now);
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut perform: Vec<String> = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                print!("{USAGE}");
                return;
            }
            Some("-V" | "--version") => {
                println!("casa {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            Some("--print-mime-types") => {
                println!("{}", folder::MIME_TYPES.join(";"));
                return;
            }
            Some("--selfcheck") => {
                let dir = args.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                std::process::exit(selfcheck(&dir));
            }
            Some("--perform") => {
                if let Some(steps) = args.next() {
                    perform.extend(steps.to_string_lossy().split(',').map(|s| s.trim().to_string()));
                }
            }
            Some(s) if s.starts_with("file://") => {
                paths.push(PathBuf::from(percent_decode(&s["file://".len()..])));
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    if paths.is_empty() {
        match platform::choose_file(None) {
            Some(p) => paths.push(p),
            None => return,
        }
    }
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
        .collect();

    let options = if paths.len() == 1 && paths[0].is_dir() {
        let scan = folder::scan_dir(&paths[0]);
        if scan.files.is_empty() {
            eprintln!("casa: no images in {}", paths[0].display());
            std::process::exit(1);
        }
        app::Options { files: scan.files, start: 0, siblings_of: None, perform }
    } else if paths.len() == 1 {
        if !paths[0].exists() {
            eprintln!("casa: {}: no such file", paths[0].display());
            std::process::exit(1);
        }
        // The opened file alone for now; its siblings are listed once the
        // window is up, so the scan never stands between you and the photo.
        app::Options { files: paths.clone(), start: 0, siblings_of: Some(paths[0].clone()), perform }
    } else {
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        app::Options { files, start: 0, siblings_of: None, perform }
    };

    let event_loop = match EventLoop::<app::UserEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("casa: cannot connect to the display: {e}");
            std::process::exit(1);
        }
    };
    let mut app = app::App::new(options, event_loop.create_proxy());
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("casa: {e}");
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 0 && i + 2 <= bytes.len() - 1 {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decodes a folder headlessly: the order Dolphin would show it in, each
/// file's size, and how long the screen-sized and thumbnail decodes take.
fn selfcheck(dir: &std::path::Path) -> i32 {
    use std::time::Instant;
    let scan = folder::scan_dir(dir);
    println!("{} images, sorted by {}", scan.files.len(), scan.order.describe());
    let mut failures = 0;
    for p in &scan.files {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let t = Instant::now();
        match decode::decode(p, Some((2560, 1300))) {
            Ok(d) => {
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                let f = &d.frames[0].rgba;
                let t2 = Instant::now();
                let thumb = decode::thumbnail(p).map(|t| format!("{}x{}", t.width(), t.height()));
                println!(
                    "  {name:28} {:>5}x{:<5} -> {:>4}x{:<4} {:>3} frame(s) alpha={:<5} {ms:7.1} ms  thumb {} {:.1} ms",
                    d.native.0, d.native.1, f.width(), f.height(), d.frames.len(), d.has_alpha,
                    thumb.unwrap_or_else(|e| format!("ERR {e}")), t2.elapsed().as_secs_f64() * 1000.0
                );
            }
            Err(e) => {
                failures += 1;
                println!("  {name:28} ERROR {e}");
            }
        }
    }
    failures
}
