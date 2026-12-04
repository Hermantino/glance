<img src="assets/glance.svg" width="64" alt="glance logo">

# glance

[![CI](https://github.com/Hermantino/glance/actions/workflows/ci.yml/badge.svg)](https://github.com/Hermantino/glance/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

**Glance** at your photos, make a quick fix, print them.

A fast, lightweight photo viewer for Linux with built-in photo-paper printing, written in Rust.

<p align="center"><img src="assets/screenshots/demo.gif?v=0.1.7" width="800" alt="glance demo: browsing photos with the arrow keys and the details panel, adding a photo to the print queue, cropping to 10×15, levelling, brightening and comparing with the original, queueing two more photos, then P opens the print dialog for all three: sheet thumbnails, paper size, ink levels, the printer's 360 dpi resolution, print sharpening set to High, and switching to black &amp; white"></p>

## Why

I'm a hobbyist photographer. For years I developed my Olympus E-M5 Mark II RAW files in Lightroom, RapidRAW or darktable and exported the final JPEGs into folders. When my daughter was born I got a Fujifilm X100VI, for the shortest path from taking a picture to sharing it with the family. And because I love analog photography, I soon wanted real prints and albums, so I bought an Epson ET-8500.

On Windows and macOS my routine was simple: browse with the system image viewer, open the ones I liked in Photoshop for a quick exposure tweak or crop, then print. On Linux I wanted one simple tool that does exactly that job well: fast browsing, quick last-minute edits, and printing. No albums, no filters, just that workflow.

None of the apps I tried clicked for me, so I made glance. Now I can sit with my daughter for five minutes, open a random folder, browse, mark the photos she likes, and print the whole batch at the end: for her to hang in her room, or for me to put in an album.

The apps I tried:

| | Browse folder with ←/→ | Crop to a ratio | Free rotation | Exposure / brightness | Photo details (EXIF) | Printing |
|---|---|---|---|---|---|---|
| [Editt](https://github.com/mirarr-app/editt) | ✓ | ✓ | ✓ | ✓ (filters and tuning) | – | – |
| [Loupe](https://apps.gnome.org/Loupe/) (GNOME Image Viewer) | ✓ | ✓ | 90° turns | – | ✓ | system print dialog |
| [gThumb](https://gitlab.gnome.org/GNOME/gthumb) | ✓ | ✓ | ✓ | ✓ | ✓ | system print dialog with a layout tab (several photos per page) |
| **glance** | ✓ | ✓ with paper sizes named | ✓ | ✓ + before/after | ✓ incl. RAW | photo-paper dialog, print queue, ink levels, print sharpening; one photo per sheet |

<sub>Based on each project's documentation, November 2026. If I got something wrong about an app you know, please tell me and I'll fix it.</sub>

- **Editt** is a fast, nice viewer and editor, but it has no printing and doesn't open RAW files.
- **Loupe** is a great viewer, but its editing stops at crop, rotate and flip.
- **gThumb** has most of the tools and can even put several photos on a page, which glance can't yet. It's a full photo organiser (catalogs, tags, slideshows), so it's more than I need for "open, adjust, print".

glance does only that: browse, fix, print. It browses a folder instantly, gives you a few quick fixes, and has a print dialog designed around photo paper: printer, feeder, paper type, ink levels, fill or fit, and a true-to-size preview. It never stretches the photo. Mark photos as you browse and print the whole batch in one go.

glance isn't meant to become yet another image editor or photo library manager. Feedback and ideas are very welcome with that in mind.

> **How it was made:** I designed glance and use it every day, but its code was written with AI assistance (Claude Code). I test each release on my own photos and printer before tagging it. If something breaks for you, an issue with your printer model or camera helps a lot.

## Features

- **Browse**: start with a photo, a folder, or nothing (the current folder), then open others from the toolbar (the desktop's own file chooser) or by dropping a photo or folder onto the window; ←/→ go through every photo in the folder. Neighbouring photos are preloaded, so stepping through is instant. Wheel zoom, drag to pan, double-click for 1:1, fullscreen. Drag the photo out of the window (when it fits) onto a file manager to copy it, or onto a terminal to type its path. Zooming in loads the full-resolution photo on demand, so you can check focus at true 100%; the status bar shows the zoom level and whether you're seeing full resolution, and clicking it offers Fit, 50%, 100% and 200%. Edited photos are shown at full resolution too, with the edits applied.
- **Formats**: JPEG, PNG, TIFF, WebP, GIF, BMP, HEIC/HEIF/AVIF (including Fujifilm `.HIF`, via the system's libheif), and RAW files through their embedded preview.
- **Edit**: crop in the photo's own shape (the default, so a 3:2 photo still fills 10×15 cm paper), freely, or with ratio presets (2:3 for 10×15 cm / 4×6″, 5:7, 4:5, A4, square…), free rotation up to ±45° in 0.1° steps (slider, or drag a knob next to a corner) plus 90° turns, rule-of-thirds guides, exposure and gamma. Undo and redo with Ctrl+Z / Ctrl+Shift+Z. Hold B to compare with the original. Edits are non-destructive until saved; saving makes a copy by default (overwrite, or overwrite with a backup, in Preferences). After Done, the toolbar says "edited, not saved" with a Save button (or Ctrl+S), and quitting offers to save them first.
- **Print**: any CUPS printer or saved preset; paper size, feeder, paper type, colour or black & white (picked from the photo), ink levels, fill or fit, orientation, margins, copies, and a live preview with print size and the photo's ppi. The page is composed at the exact paper size, at the resolution the printer's driver prints at (found from CUPS or the printer, shown in the dialog, and changeable), and sent as a PDF with no CUPS scaling, so photos are never stretched or resampled into jagged lines. Print sharpening (Off, Low, Standard or High) makes up for the ink spreading into the paper; only the print is sharpened, never the photo on screen or saved files (see [Tuning print sharpening](#tuning-print-sharpening)). Remembers the options last used with each printer.
- **Print queue**: mark photos with Space, or with "Add to print queue" in the photo's corner, while browsing (say, a freshly filled SD card), then print them all in one go, one per sheet: P or the toolbar's Print (it shows the count) prints the queue, and the print dialog can switch to only the photo on screen. Thumbnails under the print preview show every sheet; × leaves one out of that print. Once the printer has finished a job (glance follows it in CUPS), its photos leave the queue; if the job is cancelled they stay. Edits are kept per photo. With the queue panel open, the photo you're viewing is outlined in the list, which follows you as you browse.
- **Details**: a side panel with file size, dimensions, camera, lens, focal length, aperture, shutter speed, ISO, date taken and location, read from EXIF (including RAW files from most cameras), and the photo's colour space when it isn't sRGB.
- **Colours**: glance works in sRGB, the standard colour space of most screens, the web and photo printing. Photos taken in a wider colour space (Display P3 from most phones, Adobe RGB from cameras set to it, Rec. 2020) are converted to sRGB when opened, so what you see on screen is what gets printed, and phone photos don't look dull. Saving an edit keeps the photo's own colour space and profile, so nothing is lost.
- **Omarchy**: on [Omarchy](https://omarchy.org), glance follows your theme live (accent, background, corner style), like Omarchy's own apps. On other desktops it keeps its own amber look.
- **RAW**: shows the camera's embedded JPEG preview. A RAW shot together with a JPEG or HEIF (RAW+JPEG on the camera) is listed once, as the JPEG. "Develop RAW…", next to the file name, opens the file in an installed RAW developer (darktable, RapidRAW, RAWmakase, RawTherapee, ART…). glance does not develop RAW files itself.

## Known limitations

- **Colour management stops at sRGB.** glance shows and prints everything in sRGB (photos taken in wider colour spaces are converted, see [Colours](#features)), and takes the screen and the printer to be sRGB too: there are no monitor or printer profiles yet ([#11](https://github.com/Hermantino/glance/issues/11)). On a wide-gamut monitor set to its native colours, photos look more saturated than they are; colours very close to the edge of the printer's range may print slightly differently from the screen.
- **RAW files show the camera's embedded preview**, not a developed image. Some cameras embed a small one.
- **One photo per sheet** for now ([#1](https://github.com/Hermantino/glance/issues/1)).
- **Printing is tested on one printer**, an Epson ET-8500. Other printers should work through CUPS, but paper sizes and types may show raw driver names, and glance tells you when it doesn't recognise a paper size. See [Tested printers](#tested-printers).
- **Editing works in 8 bits per channel.** So edits to a 16-bit TIFF or PNG are saved as a JPEG copy, never over the original.
- **Edits last until you quit** unless you save them. glance asks before quitting with unsaved edits.
- **Dragging a photo out of glance works on Wayland only**; X11 support is planned. Dropping photos onto glance works on both.
- **"Overwrite, keep the original"** tells photos apart by when they were taken. If a different file with the same name and no capture date (a screenshot, a scan) replaces one that was already backed up, its original isn't backed up again. The default, saving a copy, never touches originals.
- The ready-made download is for x86_64 only.

## Tuning print sharpening

The default sharpening (Standard) was tuned on an Epson ET-8500 with glossy photo paper. Papers and printers differ, so it's worth printing the same photo at Low and at Standard and comparing them. If none of the levels suits you, change their strength by adding a `[sharpen]` section at the end of `~/.config/glance/config.toml` (these are the defaults):

```toml
[sharpen]
low = 0.4
standard = 0.55
high = 1.05
```

Only the values you write there are changed; the others keep glance's defaults, so they still improve with new releases. glance keeps the section when it saves its preferences (comments aren't kept). If a typo makes the file unreadable, glance says so when it starts, uses its defaults, and keeps your file as `config.toml.bad` to fix. Also available, for the curious: `radius_mm` (size of the sharpening on paper, 0.075), `threshold` (differences smaller than this, in 0–255 levels, are left alone so skies and skin stay smooth, 2.0), and `matte_amount` / `matte_radius` (how much stronger and wider it is on matte papers, 1.4 and 1.3). The matte values haven't been tested on real prints yet: if you print on matte paper, [tell us](https://github.com/Hermantino/glance/issues) how it looks.

## Tested printers

| Printer | Driver | Works | Notes |
|---|---|---|---|
| Epson ET-8500 | Epson escpr2 | ✅ borderless, colour, black & white, ink levels | 360 dpi |

Printed with glance on a printer not listed here? [Tell us how it went](https://github.com/Hermantino/glance/issues/new?template=printer_report.yml), good or bad: it helps others.

## Screenshots

| Browse | Edit | Print |
|---|---|---|
| ![Browsing with the details panel open](assets/screenshots/browse.png) | ![Editing: crop frame, rotation knobs and light sliders](assets/screenshots/edit.png) | ![Print dialog for three queued photos: the queue or only this photo, sheet thumbnails, preview, paper options, colour or black & white, print resolution, print sharpening and ink levels](assets/screenshots/print.png) |

## Keyboard shortcuts

| Key | Action |
|---|---|
| ← / → (or ↑ / ↓, Page Up / Page Down, Backspace for previous) | Previous / next photo |
| Home / End | First / last photo |
| Ctrl+O / Ctrl+Shift+O | Open a photo / a folder |
| Space | Add the photo to the print queue, or remove it |
| E | Edit |
| Ctrl+S | Save the edits (after Done in Edit) |
| P or Ctrl+P | Print: the print queue when it has photos (the dialog can switch to only this photo), otherwise this photo |
| Shift+P | Print only this photo |
| I | Photo details |
| F or F11 | Fullscreen (Esc leaves it) |
| 0 / 1 / 2 | Zoom: fit / 100% (actual pixels) / 200% (also from the zoom readout in the status bar) |
| F5 | Read the folder again (glance also does this whenever you come back to its window) |
| ? or F1 | List of keyboard shortcuts |
| Q | Quit |
| **In Edit** | |
| Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y) | Undo / redo |
| B (hold) | Show the original |
| Enter / Esc | Done / cancel |
| Shift while dragging a rotation knob | Fine rotation |

## Requirements

- Linux with a GPU that supports Vulkan or OpenGL (the UI is drawn with [egui](https://github.com/emilk/egui) and wgpu); Wayland or X11.
- [CUPS](https://openprinting.github.io/cups/) for printing: `lp`, `lpstat`, `lpoptions`, and `ipptool` for ink levels. On Debian and Ubuntu these come from `cups-client` and `cups-ipp-utils`.
- [xdg-desktop-portal](https://flatpak.github.io/xdg-desktop-portal/) with a file chooser (GTK, GNOME or KDE), for the Open dialog. Desktops normally have one; on Arch: `xdg-desktop-portal-gtk` or `-kde`.
- Optional: [libheif](https://github.com/strukturag/libheif), to open HEIC/HEIF/AVIF photos (loaded at runtime if installed; on Arch: `libheif`).
- Optional: [`exiftool`](https://exiftool.org/), to keep the camera metadata when saving edited photos. Without it, saved photos lose their camera information (date, camera, GPS); glance tells you when that happens.

## Install

### Download (x86_64, glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 and later)

Get `glance-<version>-x86_64-linux.tar.gz` from the [latest release](https://github.com/Hermantino/glance/releases/latest), then:

```sh
tar xzf glance-*-x86_64-linux.tar.gz
./glance-*-x86_64-linux/install.sh
```

This installs glance for your user (`~/.local/bin`, plus the launcher entry and icon). Make sure `~/.local/bin` is on your `PATH`.

### Arch Linux

A `PKGBUILD` is included (package name `glance-viewer`, since `glance` is already taken on the AUR). It builds the latest release and installs the app, launcher entry and icon:

```sh
git clone https://github.com/Hermantino/glance.git
cd glance/packaging/aur
makepkg -si
```

### From source

Build with Rust 1.95 or newer (install it with [rustup](https://rustup.rs/); distribution packages are often older):

```sh
git clone https://github.com/Hermantino/glance.git
cd glance
cargo build --release
install -Dm755 target/release/glance ~/.local/bin/glance
install -Dm644 glance.desktop ~/.local/share/applications/glance.desktop
install -Dm644 assets/glance.svg ~/.local/share/icons/hicolor/scalable/apps/glance.svg
```

Then open a photo with `glance photo.jpg`, a folder with `glance ~/Pictures`, or pick glance from your file manager's "Open with" menu.

To make glance your default image viewer:

```sh
xdg-mime default glance.desktop image/jpeg image/png image/tiff image/webp image/gif image/bmp image/heic image/heif image/avif
```

Preferences are stored in `~/.config/glance/config.toml`.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

To re-record the README demo, build with `cargo build --release --features demo`: glance then plays a short scripted tour of its features and closes. It can also be recorded offscreen, with no window on the desktop: `GLANCE_DEMO_PHOTOS=<folder> GLANCE_DEMO_OUT=<dir> cargo test --release --features demo demo_record -- --ignored` saves its frames, with a `frames.txt` list giving each frame's duration for ffmpeg's concat input. For screenshots, `GLANCE_DEMO=show:edit` (or `info`, `print`, `prefs`, `queue`) opens that screen and stays there.

A few tests can also run on real photos (JPEG and RAW): point them at a folder with `GLANCE_TEST_PHOTOS=/path/to/photos cargo test`. Without it they use generated images or are skipped.

Bug reports and pull requests are welcome. For larger changes, please open an issue first. glance aims to stay small and fast.

What's planned, and how to vote for it, is in the [Roadmap & ideas](https://github.com/Hermantino/glance/discussions/9) discussion. Small tasks for newcomers are labelled [good first issue](https://github.com/Hermantino/glance/labels/good%20first%20issue).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Acknowledgements

- [egui / eframe](https://github.com/emilk/egui) for the UI, [image](https://github.com/image-rs/image) for decoding, [kamadak-exif](https://github.com/kamadak/exif-rs) for EXIF, [moxcms](https://github.com/awxkee/moxcms) for colour conversion, [wayland-rs](https://github.com/Smithay/wayland-rs) for dragging photos in and out, [rfd](https://github.com/PolyMeilex/rfd) for the file chooser.
- Text font: [Noto Sans](https://notofonts.github.io/) (OFL, see [assets/NotoSans-LICENSE-OFL.txt](assets/NotoSans-LICENSE-OFL.txt)).
- Fonts bundled by egui: Ubuntu (Ubuntu Font Licence), Hack (MIT and Bitstream Vera licence), Noto Emoji (OFL), emoji-icon-font (MIT).
- Icons from [Phosphor Icons](https://phosphoricons.com/) (MIT, see [assets/Phosphor-LICENSE-MIT.txt](assets/Phosphor-LICENSE-MIT.txt)).
- Screenshot photo: Ogawara, Japan, by the author.
