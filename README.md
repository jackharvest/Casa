<div align="center">

<img src="docs/assets/icon.png" alt="Casa" width="128">

# Casa

**A fast, free photo viewer for the Mac, in the spirit of the old Picasa Photo Viewer.**

[**Download for macOS**](https://github.com/jackharvest/Casa/releases/latest) · [Linux (Wayland)](linux/README.md)

<img src="docs/assets/viewer.png" alt="Casa showing a photo over a dimmed desktop, with the toolbar and filmstrip below" width="100%">

</div>

---

Remember Picasa's photo viewer? You double-clicked a photo and it was just
*there*, floating over your desktop. The arrow keys flipped through the folder
instantly. The scroll wheel zoomed right where you pointed. Press Escape and it
was gone.

Nothing on the Mac has felt like that since. Casa does.

## It pops open instantly

<div align="center">
<img src="docs/assets/open.gif" alt="A photo zooming open from the middle of the screen, then closing back into it" width="90%">
</div>

Double-click a photo. The screen dims and the photo zooms out of the middle,
with your desktop still right there behind it. Press Escape and it shrinks
away.

## Flip through the whole folder

<div align="center">
<img src="docs/assets/navigation.gif" alt="Arrow keys flipping through a folder, the filmstrip sliding along underneath" width="90%">
</div>

Tap the arrow keys and the next photo is already there. There's no waiting,
even on huge camera files. The filmstrip slides along underneath: scroll over
it to fly through a folder, or click any thumbnail to jump straight to it.

Sort a folder in Finder, and Casa can walk it in that same order
(**View › Use Finder's Sort Order**).

## Zoom right where you point

<div align="center">
<img src="docs/assets/zoom.gif" alt="The scroll wheel zooming smoothly into the spot under the pointer, showing the zoom percentage" width="90%">
</div>

Scroll the wheel and it zooms smoothly into whatever is under your pointer. The
percentage shows beside it. Double-click to zoom in on a spot, and double-click
again to see the whole photo.

## Everything Preview does, without opening Preview

- **Crop, adjust color, resize, flip**, and **remove the background** from a
  photo. Nothing is written until you save, and saving puts the original in
  the Trash, so you can always get it back.
- **Mark up** photos with arrows, shapes, text, a highlighter and a cover-up
  box.
- **Select and copy the text** in any photo or screenshot.
- **Read PDFs properly**: every page, a thumbnail sidebar, search, text
  selection, form filling, highlights and annotations. Reorder, rotate,
  delete and merge pages. Export with a password or at a smaller size.
- **Print**, with the paper turned to suit the photo.
- **Export** to JPEG, PNG, HEIC, TIFF, PDF and whatever else your Mac can
  write.
- **Move to Trash** with ⌘⌫ and carry on to the next photo. ⌘Z brings it back.
- An **inspector** for camera, lens, exposure and location.

## Just enough buttons

Zoom, previous and next, a slideshow, rotate, crop, color, markup, info and
share, with the rest under a "more" button and a right-click. Everything
fades away when you stop moving the mouse, so it's just you and the photo.
Rotating saves to the file, without losing any quality.

## Full screen, or a window

Click the dark area beside the photo, or press Return, and Casa turns into a
normal window that hugs the picture. Press Return again to go back to full
screen.

<div align="center">
<img src="docs/assets/windowed.png" alt="Casa as a window hugging the photo" width="56%">
</div>

## Opens just about everything

JPEG, HEIC, PNG, GIF, WebP, AVIF, TIFF, PSD, and RAW files from nearly every
camera brand. PDF and SVG stay sharp however far you zoom. Animated GIFs and
videos play. Transparent images show a checkerboard behind them, so you can
see the edges.

## Keyboard

| Key | |
|---|---|
| `←` `→` | Previous / next photo |
| `↑` `↓` | Zoom in / out |
| `1` | Actual size, or back to fit |
| `S` | Slideshow |
| `Space` | Next photo, or play a video |
| `Return` | Full screen or window |
| `⇧⌘[` `⇧⌘]` | Rotate |
| `⌘C` | Copy the photo |
| `⌘R` | Show in Finder |
| `Esc` | Close |

Every shortcut is in [`docs/keyboard.md`](docs/keyboard.md).

## Install

1. Download the `.dmg` from
   [Releases](https://github.com/jackharvest/Casa/releases/latest), open it,
   and drag Casa into Applications.

   <img src="docs/assets/dmg.png" alt="The Casa disk image" width="60%">

2. Open Casa once. The first time, macOS will say it can't check the
   developer. Go to **System Settings › Privacy & Security** and click
   **Open Anyway**. On older versions of macOS, right-click Casa and choose
   **Open** instead.

3. Click **Make Casa the Default**, so double-clicking a photo opens Casa.

   <img src="docs/assets/settings.png" alt="Casa's settings window, with the button to make it the default photo viewer" width="76%">

That's it. Casa keeps itself up to date and tells you when there's something
new.

<div align="center">
<img src="docs/assets/update.png" alt="Casa's update window" width="56%">
</div>

Requires macOS 14 or later.

## Linux

There's a native Wayland port in [`linux/`](linux/README.md), written in Rust.
It has the same instant open, folder walking, zoom to the cursor and filmstrip.
Prebuilt x86-64 builds are on the
[Releases](https://github.com/jackharvest/Casa/releases) page, tagged `linux-v…`.

## For developers

Casa is written in Swift and builds with SwiftPM:

```sh
Scripts/build-app.sh release      # -> build/Casa.app
```

Everything else, including how it works, testing and releasing, is in
[`docs/NOTES.md`](docs/NOTES.md).

---

## Author

Built by **Jack Harvest**, software developer by day.

Casa is a personal project. I used AI coding tools heavily; the architecture,
the measurements and the calls are mine. Every number in the performance log was
measured on real hardware.

[MIT licensed](LICENSE). If it saved you time,
[buy me a coffee](https://buymeacoffee.com/jackharvest).

<sub>Casa is not affiliated with or endorsed by Google. Picasa is a trademark of
Google LLC.</sub>
