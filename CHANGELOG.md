# Changelog

All notable changes to glance are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- The note under Sharpening in the print dialog says it plainly: "Sized for glossy paper at 360 dpi. Only the printed copy is sharpened, not your photo." It used to end with a cryptic "· the print only".

## [0.1.7] - 2026-12-04

### Added
- RAWmakase is offered in "Develop RAW…" when it's installed (#13).
- Photos taken in a wider colour space than sRGB are shown and printed with their real colours: Display P3 (most phones: iPhone HEIC, Samsung JPEG), Adobe RGB (embedded, or marked in EXIF by cameras set to it) and Rec. 2020. They used to look dull and less saturated. They're converted to sRGB when opened, and Details shows "Colours: Display P3 (shown and printed as sRGB)". Saving still keeps the photo's own colours and profile. sRGB photos are unchanged. First step of #11.
- Sharpening for print: prints get a light sharpening that makes up for ink spreading into the paper, so they look as crisp as the photo on screen. Choose Off, Low, Standard or High in the print dialog (Standard by default, remembered per printer). The amount follows the print resolution, the paper type (matte papers get more) and the print size. Only the print is sharpened, never the photo on screen or saved files. The levels were tuned on glossy photo paper; matte settings are an estimate, so reports from matte printers are welcome. The numbers can be changed in a `[sharpen]` table in config.toml (see the README).
- When "Fill" has to trim a photo to fit the paper (a 2:3 photo on 13×18 cm, say), the print dialog says how much and where, with a Crop… button. It opens Edit with the exact shape of the print, and Done brings you back to the print dialog.
- "Add to print queue" in the photo's top-left corner when the pointer is over it: the queue can be filled with the mouse, not only with Space. Click "In print queue" to take it out again.
- After Done in Edit, the toolbar says "edited, not saved" with a Save button, and Ctrl+S saves while browsing.
- Thumbnails of every sheet under the print preview when printing several photos: click one to see its sheet, or × to leave it out of this print (it stays in the queue).

### Changed
- P and the toolbar's Print button print the print queue when it has photos (the button shows how many), so marking photos with Space and pressing P prints them all. A "Photos" switch at the top of the print dialog goes back to only the photo on screen. Shift+P now prints only the photo on screen.
- Easier to read: the text font is now Noto Sans at 14 px (it was Ubuntu Light at 13). Secondary text, such as the status bar, the details labels and the notes in the print dialog, now has at least 4.5:1 contrast (WCAG AA) in every theme, including Omarchy themes. Unticked radio buttons and checkboxes no longer fade into the dialog.
- A RAW file shot together with a JPEG or HEIF (RAW+JPEG on the camera) is listed once, as the JPEG, so a card's photos aren't shown, or queued and printed, twice. "Develop RAW…" moved next to the file name. A RAW on its own is still listed, and opening a RAW from the file manager shows its JPEG.
- Quitting with unsaved edits offers "Save and quit" ("Save copies and quit" when saving copies), next to "Quit without saving".
- Edit's crop starts in "Original" instead of "Free", so a quick crop keeps the photo's shape (a 3:2 photo still fills 10×15 cm paper). A photo whose earlier crop has another shape opens in Free, so that crop keeps its shape. Reset crop and Reset all go back to Original.
- The status bar shows an edited photo's size after the crop.
- Printed photos leave the print queue once CUPS reports the job finished, so the next P doesn't offer them again. While they print they're marked "printing…" in the queue and P leaves them out (P on another photo prints that photo). A cancelled job's photos stay in the queue.
- In narrow windows, the folder in the status bar is shortened from the start instead of running into the Shortcuts button.
- Details shows shutter speeds the way cameras do (1/337 s), not as phones store them (1/336.65068922495607 s).
- If config.toml can't be read (a typo after editing it by hand), glance says so when it starts and keeps the file as config.toml.bad, instead of quietly starting with default preferences and replacing the file on the next save.

## [0.1.6] - 2026-11-30

### Added
- glance asks before quitting when photos have unsaved edits. If a save or print is still under way, it finishes first, then glance quits.
- New photos in the folder (a darktable export, an SD card import) show up when you come back to the glance window, or press F5. The photo you're viewing stays on screen, zoom included.
- Print resolution: the print dialog shows the resolution the sheets will be sent at, found from the printer's driver (or the printer itself), with Auto and a choice of 300, 360, 600 or 720 dpi, remembered per printer. Progress and the "Sent to printer" message say which was used.
- Double-click a slider (rotation, exposure, gamma, JPEG quality) to put it back to its default. One Ctrl+Z brings the value back.

### Changed
- Dialogs have one clearer look: a title with a line under it, the message, and the buttons at the bottom right, with the main one highlighted (red when something would be lost). Esc cancels, and Enter presses the main button, except Print, which takes a click. In a small window the message scrolls, so the buttons stay in view.
- Preferences opens as a centred dialog like the others, with sections for saving, RAW developer, editing and the helper programs glance uses.
- Sliders have a track you can see on dark themes, and a round handle.
- Edit: the Save button says what it will do ("Save a copy", "Overwrite, keep original", "Overwrite the original", or "Save a JPEG copy" for RAW, HEIC and 16-bit files), and Done is the highlighted button, next to Cancel, like in the dialogs.
- glance's own amber look shows selected options in amber instead of blue.
- Messages ("Saved", "Added to print queue", "2 new photos") appear in a pill over the bottom of the window instead of dim text in the status bar, and fade after a few seconds. Problems ("Save failed…") are shown in red and stay until you close them.
- The status bar's long line of shortcuts is replaced by a "? Shortcuts" button; ? or F1 opens the full list.
- The print queue button says "Queue" (with the count), and the Details panel lines up the values of its File and Camera sections.

### Fixed
- Edits to a 16-bit TIFF or PNG (e.g. a darktable export) are saved as a JPEG copy. "Overwrite" used to replace the photo with an 8-bit version.
- Saved TIFFs no longer get an extra transparency channel that other apps warn about.
- After saving, glance no longer jumps back to the saved photo if you've browsed on meanwhile.
- Preferences are written through a temporary file, so a crash while saving them can't reset them all.
- "Print 1 photos…" in the queue panel now reads "Print 1 photo…".
- A photo dropped onto glance while editing or printing no longer opens later by surprise; glance says to finish first.
- Prints are sharper on fine lines (wires, branches, text). Sheets used to be prepared at 300 dpi whatever the printer; drivers that print at another resolution (Epson's print at 360 dpi) stretched them by repeating rows of pixels, which put small steps in diagonal lines. Sheets are now prepared at the driver's own resolution.
- Photos shown smaller than their size (fitted to the window, in Edit, in the print preview and queue) no longer turn thin lines jagged or dotted: glance keeps smaller smoothed copies and shows the one that matches the screen.
- Browsing quickly through HEIF photos (Fujifilm `.HIF`, iPhone `.HEIC`) skips the ones you've already passed instead of decoding each one.

## [0.1.5] - 2026-11-28

### Added
- Print in colour or black & white, right in the print dialog. Black & white photos are recognised and printed in black & white by default, and the preview shows the photo the way it will print. Uses the printer's own black & white setting when it has one (e.g. Epson's black-ink-only mode), and asks CUPS for monochrome on printers that support it.
- Open a photo or folder from inside glance: the Open button in the toolbar (Ctrl+O for a photo, Ctrl+Shift+O for a folder) uses the desktop's own file chooser, and a photo or folder dropped onto the window opens too. An empty window shows an Open button, and if the desktop has no file chooser, glance says which package to install.

## [0.1.4] - 2026-11-21

### Added
- Drag the photo out of glance: drop it on a file manager to copy the file there, or on a terminal to type its path. Works when the photo fits the window (zoomed in, dragging still pans). Wayland only for now.

### Changed
- Print queue: with the queue panel open, the photo you're viewing is outlined in the list, and the list scrolls to it as you browse.

## [0.1.3] - 2026-11-16

### Changed
- Faster browsing, especially from an SD card: photos are shrunk to the display copy on all CPU cores (about 10× faster, and slightly more accurate), files are read one at a time so the photo you're looking at isn't slowed down by preloading, photos you've already browsed past are skipped instead of loaded, and preloading looks three photos ahead in the direction you're going.
- Fujifilm RAF files read only their embedded preview (about 6 MB of a 45 MB file), so they open several times faster.
- The details panel reads camera information in the background with the photo, so it no longer freezes glance briefly on slow storage.

## [0.1.2] - 2026-11-16

### Added
- HEIC / HEIF / AVIF photos, including Fujifilm `.HIF`, decoded with the system's libheif when it's installed. Edits to them are saved as a JPEG copy.
- Full-resolution zoom: zooming in loads the photo at full size in the background (e.g. 7728 px for a 40 MP Fujifilm photo, instead of the 3840 px display copy), with the edits applied for edited photos.
- Zoom readout and presets: the status bar shows the zoom as a percentage of the photo's real size and whether full resolution is loaded; click it for Fit, 50%, 100% or 200%, or press 0 / 1 / 2.
- On Omarchy, glance follows the active theme live: accent, background and corner rounding. Elsewhere it keeps its own amber look.
- Undo and redo in Edit (Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y, and buttons). A whole slider or crop drag undoes in one step.
- `glance --version` and `glance --help`; the version is also shown in Preferences.
- Preferences say whether exiftool is installed, and saving says so when camera information couldn't be kept.

### Fixed
- Straightened photos no longer get thin white slivers along the edges when saved or printed.
- Portrait Fujifilm RAF photos are turned upright, and their camera details are shown (RAF files keep both in the embedded preview, not in a TIFF header).
- Saving keeps the photo's colour profile (e.g. Adobe RGB).
- "Overwrite, keep the original": the backup is written safely, and a different photo with the same name gets its own backup instead of being skipped.
- Saving a photo again while the previous save is still running is refused instead of racing on the same file.
- After overwriting a photo, the view, print queue thumbnail and details show the new version.
- Borderless prints start at the very edge of the paper (they were shifted by one pixel).
- The print dialog explains what's wrong when no printer is found, when a printer's options can't be read, or when a paper size isn't recognised. More paper size names are recognised (e.g. `iso_a4_210x297mm`, `na_index-4x6_4x6in`, Tabloid, A3+).
- Graphics memory no longer grows with every edited photo you browse past.
- The "edited" marker in the toolbar showed an empty box.
- The "full resolution" label no longer flashes on the next photo.
- A garbled date in a photo's EXIF, or a printer option without values, can no longer crash glance.
- The print queue panel no longer mentions several photos per sheet.

## [0.1.1] - 2026-11-15

### Added
- Arch Linux `PKGBUILD` in `packaging/aur/` (package `glance-viewer`).
- Ready-to-run Linux download attached to each release.
- README: why glance exists, demo GIF, roadmap link.

### Fixed
- The print dialog froze glance for about 2 seconds while CUPS listed printers and their options. Printers are now read in the background at startup and remembered, so the dialog opens instantly.

## [0.1.0] - 2026-11-15

First public release.

### Added
- Browse every photo in a folder with the arrow keys; neighbouring photos are preloaded. Zoom, pan, fullscreen.
- Quick edits: crop with print ratio presets, free rotation (slider or drag a corner knob), rule-of-thirds guides, exposure and gamma, before/after comparison. Edits stay non-destructive until saved; saving makes a copy by default.
- Print dialog built for photo paper: any CUPS printer or preset, paper size, feeder, paper type, ink levels, fill or fit, orientation, margins, copies, and a true-to-size preview. Pages are composed at the exact paper size, so photos are never stretched. Remembers the options last used with each printer.
- Print queue: mark photos with Space while browsing and print them all in one job.
- Photo details panel: file facts plus camera, lens, exposure, date and location from EXIF, including RAW files.
- RAW files show the camera's embedded preview; "Develop RAW…" opens them in an installed RAW developer.

[Unreleased]: https://github.com/Hermantino/glance/compare/v0.1.7...HEAD
[0.1.7]: https://github.com/Hermantino/glance/compare/v0.1.6...v0.1.7
[0.1.6]: https://github.com/Hermantino/glance/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/Hermantino/glance/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/Hermantino/glance/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/Hermantino/glance/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/Hermantino/glance/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Hermantino/glance/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Hermantino/glance/releases/tag/v0.1.0
