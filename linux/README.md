# Casa for Linux

A native Wayland port of [Casa](../README.md), the fast, chromeless
photo viewer in the spirit of the old Picasa Photo Viewer. It's written in Rust (winit,
EGL and femtovg), with no GTK or Qt.

Double-click a photo and the screen dims while the photo grows out of the middle, with
your desktop still behind it. The arrow keys walk the folder in **Dolphin's sort order**.
The wheel zooms where you point. Escape shrinks it away.

## Install

**Prebuilt (x86-64):** download `casa-<version>-linux-x86_64.tar.gz` from a `linux-v…`
release, unpack it, and run `scripts/install.sh --default`. It was built on Ubuntu 26.10.
It needs `libheif1` and `libturbojpeg` at runtime, and a glibc 2.43 or newer.
On an older distro, build from source.

**From source:**

```sh
scripts/install.sh            # ~/.local/bin/casa + desktop entry + icon
scripts/install.sh --default  # also make it the default image viewer
scripts/install.sh --uninstall
```

Build needs Rust plus the dev files for `libheif` and `libturbojpeg` (both are already on
Ubuntu desktops that have `libheif-dev`/`libturbojpeg0-dev`).

## The seven traits (from [`docs/NOTES.md`](../docs/NOTES.md))

| # | Trait | Linux port |
|---|---|---|
| 01 | Sub-100 ms cold start | **~87 ms** to the first photo frame (24 MP JPEG, release build) |
| 02 | Borderless translucent overlay | Maximised borderless transparent window, 0.45 veil; F11 covers the panels too |
| 03 | Arrow keys with neighbours preloaded | ±2 preloaded at screen size; full resolution only when you zoom past it |
| 04 | Scroll wheel zooms to the cursor | Continuous eased zoom, percentage badge beside the pointer |
| 05 | Toggleable filmstrip | `T`. The current thumbnail is lifted; thumbnails are shared with Dolphin via `~/.cache/thumbnails` |
| 06 | Escape / click dismisses | Escape shrinks it away; clicking the surround toggles a window that hugs the photo |
| 07 | Respects the file manager's sort order | Reads Dolphin's view properties: xattr, `.directory`, local mirror, global, `GlobalViewProps` |

Linux-specific details:

* **Plasma panels.** Wayland doesn't tell a window where panels are, and a floating
  dock that windows can sit under would hide the filmstrip. Casa asks plasmashell over
  D-Bus and lifts the toolbar and filmstrip above it.
* **KDE animation speed** (System Settings › Animation speed) scales every animation;
  "Instant" turns motion off, the same way Casa honours Reduce Motion on macOS.
* JPEG goes through libjpeg-turbo with DCT-domain scaling, so a 24 MP photo for the
  screen decodes in about 30 ms. HEIC, HEIF and AVIF go through the system libheif,
  and SVG through resvg. GIF, WebP and APNG animate.

## Keys

| Key | Action |
|---|---|
| `←` `→` `Space` `Backspace` | Previous / next (clamps at the ends). `Alt`+arrow, `PgUp`/`PgDn`: ±10. `Home`/`End` |
| `Ctrl`+wheel, mouse back/forward, `Ctrl+[` `Ctrl+]` | Previous / next |
| Wheel | Zoom about the pointer. A touchpad pans; `Ctrl`+touchpad zooms |
| `↑` `↓` `+` `-` | Zoom about the centre |
| `0` / `1` / `Ctrl+1` | Fit / actual size (or back to fit) / actual size |
| Double-click | Fit ⇄ 1:1 where you clicked |
| Drag | Pan |
| `Return`, click beside the photo | Floating ⇄ window hugging the photo |
| `F11` / `F` | Full screen over the panels |
| `S` | Slideshow (3.5 s per photo) |
| `T` | Show or hide the filmstrip |
| `R` / `Shift+R` (`L`), `Ctrl+{` `Ctrl+}` | Rotate right / left (view only, not written to the file) |
| `Delete` | Move to Trash (freedesktop spec). `Ctrl+Z` puts it back |
| `Ctrl+C` / `Ctrl+Alt+C` | Copy the file / its path |
| `Ctrl+R` | Show in Dolphin |
| `Ctrl+O` | Open… |
| `Esc`, `Ctrl+W`, `Ctrl+Q` | Close |

## Not ported (yet)

The Mac app's "Preview parity" work is not ported: editing, markup, PDF reading, Live Text,
printing, export and video. The signed self-updater isn't either, since a package or
`install.sh` covers that. Rotation is view-only. Camera RAW isn't supported (this
system has no libraw), and Wayland pinch gestures aren't available in winit 0.30.

## Development

```sh
cargo test                                  # geometry, easing, Dolphin props, URIs, panels
cargo run --release -- --selfcheck DIR      # headless decode of a folder, with timings
CASA_DEBUG=1 casa photo.jpg                 # sort order used, time to first frame
casa --perform "wheel:0.5/0.5/6,shot:/tmp/a.png,next,windowed,quit" photo.jpg
```

Releasing: `scripts/package.sh` builds `dist/casa-<version>-linux-x86_64.tar.gz` and its
`.SHA256SUMS`. Never name a Linux asset `*.zip`, `*.sha256` or `*.sig`, because the Mac updater
takes the first release asset with each of those endings.
