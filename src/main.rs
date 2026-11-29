//! glance — a fast photo viewer: browse a folder, make quick fixes, print.
mod config;
mod dnd;
mod edit;
mod files;
mod heic;
mod info;
mod logo;
mod print;
mod raw;
mod theme;

use config::{Config, SaveMode};
use edit::{EditParams, Geo};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2,
};
use image::RgbaImage;
use print::{Orient, PpdOption, Scale, Sheet};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Longest side of the images kept for on-screen display.
const DISPLAY_MAX: u32 = 3840;
/// Longest side of the image used for live previews while editing.
const EDIT_MAX: u32 = 2048;
/// Images kept loaded on each side of the current one.
const KEEP: usize = 2;
/// Photos preloaded in the direction you're browsing (and one behind).
const AHEAD: usize = 3;

const TEX: TextureOptions = TextureOptions {
    magnification: egui::TextureFilter::Linear,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};

// Phosphor icon font (MIT, assets/Phosphor-LICENSE-MIT.txt), used as a fallback font.
const ICON_FONT: &[u8] = include_bytes!("../assets/Phosphor.ttf");
const ICON_PREV: &str = "\u{E138}";
const ICON_NEXT: &str = "\u{E13A}";
const ICON_EDIT: &str = "\u{E3B4}";
const ICON_PRINT: &str = "\u{E3DC}";
const ICON_GEAR: &str = "\u{E272}";
const ICON_CHECK: &str = "\u{E182}";
const ICON_SAVE: &str = "\u{E248}";
const ICON_CW: &str = "\u{E036}";
const ICON_CCW: &str = "\u{E038}";
const ICON_ROTATE: &str = "\u{E036}";
const ICON_INFO: &str = "\u{E2CE}";
const ICON_CLOSE: &str = "\u{E4F6}";
const ICON_QUEUE: &str = "\u{E466}";
const ICON_IN_QUEUE: &str = "\u{E184}";
const ICON_TRASH: &str = "\u{E4A6}";
const ICON_DROP: &str = "\u{E210}";
const ICON_EYE: &str = "\u{E220}";
const ICON_UNDO: &str = "\u{E08A}";
const ICON_REDO: &str = "\u{E08C}";
const ICON_OPEN: &str = "\u{E256}";

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "phosphor".into(),
        Arc::new(egui::FontData::from_static(ICON_FONT)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("phosphor".into());
    }
    ctx.set_fonts(fonts);
}

const RATIOS: &[(&str, f32)] = &[
    ("Free", 0.0),
    ("Original", -1.0),
    ("1:1 square", 1.0),
    ("2:3 · 10×15 cm / 4×6\"", 2.0 / 3.0),
    ("3:4", 3.0 / 4.0),
    ("4:5 · 8×10\"", 4.0 / 5.0),
    ("5:7 · 13×18 cm / 5×7\"", 5.0 / 7.0),
    ("A4 / A-series", 0.70710677),
    ("9:16", 9.0 / 16.0),
];

struct Entry {
    tex: TextureHandle,
    img: Arc<RgbaImage>,
    full: (u32, u32),
    file_size: u64,
    /// Details for the info panel, read in the background with the photo.
    info: Arc<info::Info>,
}

enum Slot {
    Loading,
    Ready(Arc<Entry>),
    Failed(String),
}

enum Msg {
    Loaded(PathBuf, Result<Entry, String>),
    Edited(PathBuf, EditParams, TextureHandle),
    /// Source, the edits saved, and (written file, whether its camera info was kept).
    Saved(PathBuf, EditParams, Result<(PathBuf, bool), String>),
    Printed(Result<String, String>),
    PrintProgress(String),
    FullRes(PathBuf, EditParams, Result<TextureHandle, String>),
    /// The Omarchy theme was switched (None: no longer on an Omarchy theme).
    Theme(Option<theme::Palette>),
    Ink(String, Vec<(String, i32, [u8; 3])>),
    /// CUPS destinations and the default one (asked once, in the background).
    Printers(Vec<String>, Option<String>),
    /// Options and status of one destination.
    PrinterOptions(String, Vec<PpdOption>, String),
    Thumb(PathBuf, Result<(RgbaImage, (u32, u32)), String>),
    /// The file chooser closed: what was picked, if anything.
    Picked(Option<PathBuf>),
    /// No file chooser could be shown.
    NoChooser,
    /// A fresh listing of a folder.
    Listed(PathBuf, Vec<PathBuf>),
}

/// Small preview of a photo (for the print queue and print preview of photos not loaded).
struct Thumb {
    img: RgbaImage,
    full: (u32, u32),
    tex: TextureHandle,
    /// Edits the texture currently shows.
    shown: EditParams,
    /// The photo is black & white.
    bw: bool,
    /// The photo in greys with these edits, for the black & white print preview.
    grey: Option<(EditParams, TextureHandle)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Move,
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
    /// Drag outside the crop (or on a corner knob) to rotate.
    Rotate,
}

/// Everything undo/redo restores in the editor.
#[derive(Clone, Copy, PartialEq, Default)]
struct Snap {
    params: EditParams,
    crop: [f32; 4],
    ratio: usize,
    ratio_portrait: bool,
    crop_auto: bool,
}

struct EditState {
    path: PathBuf,
    params: EditParams,
    base: RgbaImage,
    tex: TextureHandle,
    tone_shown: (f32, f32),
    /// Crop in canvas pixels of `base`.
    crop: [f32; 4],
    crop_auto: bool,
    ratio: usize,
    ratio_portrait: bool,
    /// Handle, crop at drag start, pointer at drag start (canvas), angle at drag start.
    drag: Option<(Handle, [f32; 4], Pos2, f32)>,
    /// Full-resolution image size, before quarter turns.
    full: (f32, f32),
    /// The unedited photo, for the before/after comparison.
    orig_tex: TextureHandle,
    /// Showing the original (held B key or compare button).
    before: bool,
    /// Before/after forced on by the demo tour.
    hold_before: bool,
    history: edit::History<Snap>,
}

/// A photo in the print preview: path, edited size in pixels (if known), texture (if loaded).
type PreviewItem = (PathBuf, Option<(f32, f32)>, Option<TextureHandle>);

struct PrintUi {
    /// Photos to print, in order.
    items: Vec<PathBuf>,
    dests: Vec<String>,
    dest: usize,
    opts: Vec<PpdOption>,
    sel: Vec<usize>,
    state: String,
    /// None while the printer is being asked.
    ink: Option<Vec<(String, i32, [u8; 3])>>,
    /// Waiting for CUPS to list printers or this printer's options.
    loading: bool,
    scale: Scale,
    orient: Orient,
    margin: f32,
    copies: u32,
    /// Black & white chosen by hand; None follows the photos.
    mono: Option<bool>,
    /// Every photo is black & white (as far as they're loaded).
    photos_bw: bool,
    /// Sheet shown in the preview.
    page: usize,
    busy: bool,
    progress: Option<String>,
    error: Option<String>,
}

struct App {
    ctx: egui::Context,
    config: Config,
    dir: PathBuf,
    files: Vec<PathBuf>,
    idx: usize,
    cache: HashMap<PathBuf, Slot>,
    /// The photos the cache window wants right now, shared with the loading
    /// threads so they can skip photos you've already browsed past.
    wanted: Arc<std::sync::Mutex<std::collections::HashSet<PathBuf>>>,
    /// Browsing direction: 1 forward, -1 backward.
    direction: isize,
    edits: HashMap<PathBuf, EditParams>,
    edited_tex: HashMap<PathBuf, (EditParams, TextureHandle)>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    zoom: f32,
    pan: Vec2,
    editing: Option<EditState>,
    printing: Option<PrintUi>,
    prefs_open: bool,
    raw_prompt: Option<PathBuf>,
    raw_remember: bool,
    status: Option<(String, Instant)>,
    busy_saving: bool,
    title: String,
    #[cfg(feature = "demo")]
    demo: (Instant, usize),
    /// GLANCE_DEMO=browse: when each step was taken, and how long its photo took.
    #[cfg(feature = "demo")]
    browse_log: Vec<(Instant, Option<f32>)>,
    logo: TextureHandle,
    info_open: bool,
    /// Photos marked for printing (Space), in the order they were added.
    queue: Vec<PathBuf>,
    queue_open: bool,
    /// Photo the queue list last scrolled to, so it follows browsing only on change.
    queue_scrolled: Option<PathBuf>,
    /// Full-resolution texture of the current photo, loaded only when zoomed in
    /// past the display copy: (photo, None while loading).
    fullres: Option<(PathBuf, EditParams, Option<TextureHandle>)>,
    /// Zoom asked for from the status-bar menu or keys: 0 = fit, else percent.
    zoom_request: Option<f32>,
    /// When the zoom last changed, and when the full-resolution photo arrived (for the zoom label).
    zoom_changed: Option<Instant>,
    full_arrived: Option<Instant>,
    /// Zoom readout for the status bar, e.g. "Fit · 17%".
    zoom_text: String,
    thumbs: HashMap<PathBuf, Option<Thumb>>,
    /// CUPS answers can take a second each, so they're fetched in the background and kept.
    printers: Option<(Vec<String>, Option<String>)>,
    printer_options: HashMap<String, (Vec<PpdOption>, String)>,
    /// Drags the shown photo out of the window (Wayland only).
    dnd: Option<dnd::Dnd>,
    /// Where the drag out of the window started, to release egui's button there
    /// once it ends (the compositor never sends glance that release).
    dnd_from: Option<Pos2>,
    /// The file chooser is open (it runs on its own thread).
    choosing: bool,
    /// No file chooser could be shown: explain why Open did nothing.
    no_chooser: bool,
    /// Edits last saved as a copy, per photo (the photo itself still has
    /// them as edits, but they aren't lost when glance quits).
    saved: HashMap<PathBuf, EditParams>,
    /// Asking whether to quit and lose unsaved edits.
    quit_prompt: bool,
    /// Quitting was confirmed: don't ask again.
    quit_confirmed: bool,
    /// Quit once the save or print under way has finished.
    close_when_idle: bool,
    /// When glance started (the folder was just read: no need to read it
    /// again when the window first gets focus).
    started: Instant,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, start: Option<PathBuf>) -> Self {
        // glance's own amber look, or the active Omarchy theme (followed live below).
        theme::apply(&cc.egui_ctx, theme::read_omarchy());
        install_fonts(&cc.egui_ctx);

        let (dir, files, idx) = resolve_start(start);
        let (tx, rx) = mpsc::channel();
        let mut app = App {
            ctx: cc.egui_ctx.clone(),
            config: Config::load(),
            dir,
            files,
            idx,
            cache: HashMap::new(),
            wanted: Default::default(),
            direction: 1,
            edits: HashMap::new(),
            edited_tex: HashMap::new(),
            tx,
            rx,
            zoom: 1.0,
            pan: Vec2::ZERO,
            editing: None,
            printing: None,
            prefs_open: false,
            raw_prompt: None,
            raw_remember: false,
            status: None,
            busy_saving: false,
            title: String::new(),
            #[cfg(feature = "demo")]
            demo: (Instant::now(), 0),
            #[cfg(feature = "demo")]
            browse_log: Vec::new(),
            logo: cc.egui_ctx.load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied([64, 64], &logo::rgba(64)),
                TEX,
            ),
            info_open: false,
            queue: Vec::new(),
            queue_open: false,
            queue_scrolled: None,
            fullres: None,
            zoom_request: None,
            zoom_changed: None,
            full_arrived: None,
            zoom_text: String::new(),
            thumbs: HashMap::new(),
            printers: None,
            printer_options: HashMap::new(),
            dnd: {
                use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
                match (cc.display_handle(), cc.window_handle()) {
                    (Ok(d), Ok(w)) => dnd::Dnd::new(d.as_raw(), w.as_raw(), &cc.egui_ctx),
                    _ => None,
                }
            },
            dnd_from: None,
            choosing: false,
            no_chooser: false,
            started: Instant::now(),
            saved: HashMap::new(),
            quit_prompt: false,
            quit_confirmed: false,
            close_when_idle: false,
        };
        app.go(idx);
        let (tx, ctx) = (app.tx.clone(), app.ctx.clone());
        theme::watch(move |p| {
            let _ = tx.send(Msg::Theme(p));
            ctx.request_repaint();
        });
        // Warm up the printer list and the last printer's options, so Print opens instantly.
        let (tx, ctx, last) = (
            app.tx.clone(),
            app.ctx.clone(),
            app.config.last_printer.clone(),
        );
        std::thread::spawn(move || {
            // Also find out whether exiftool is there, off the UI thread.
            files::exiftool_available();
            let (dests, default) = print::destinations();
            let first = last
                .filter(|l| dests.contains(l))
                .or(default.clone())
                .or_else(|| dests.first().cloned());
            let _ = tx.send(Msg::Printers(dests, default));
            ctx.request_repaint();
            if let Some(d) = first {
                let (opts, state) = (print::options(&d), print::state(&d));
                let _ = tx.send(Msg::PrinterOptions(d, opts, state));
                ctx.request_repaint();
            }
        });
        app
    }

    /// Photos whose edits would be lost by quitting now, by file name.
    fn unsaved_names(&self) -> Vec<String> {
        let mut paths = unsaved_edits(&self.edits, &self.saved);
        // The photo being edited, if it was changed since Edit was opened.
        if let Some(st) = &self.editing
            && st.committed_params() != self.edits.get(&st.path).copied().unwrap_or_default()
            && !paths.contains(&&st.path)
        {
            paths.push(&st.path);
        }
        let mut names: Vec<String> = paths.iter().map(|p| files::file_name(p)).collect();
        names.sort_by(|a, b| natord::compare_ignore_case(a, b));
        names
    }

    fn current(&self) -> Option<&PathBuf> {
        self.files.get(self.idx)
    }

    fn current_entry(&self) -> Option<Arc<Entry>> {
        match self.cache.get(self.current()?)? {
            Slot::Ready(e) => Some(e.clone()),
            _ => None,
        }
    }

    fn set_status(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), Instant::now()));
    }

    // ---------------------------------------------------------------- loading

    /// Show a photo (and browse its folder) or a folder, as if glance had been
    /// started with it.
    fn open_path(&mut self, p: PathBuf) {
        if self.editing.is_some() || self.printing.is_some() {
            return;
        }
        if p.is_file() && !files::is_supported(&p) {
            self.set_status(format!("glance can't open {}", files::file_name(&p)));
            return;
        }
        if !p.exists() {
            self.set_status(format!("{} no longer exists", files::display_path(&p)));
            return;
        }
        let (dir, list, idx) = resolve_start(Some(p));
        self.dir = dir;
        self.files = list;
        self.direction = 1;
        // Not next to the old position, so `go` doesn't take it for a step back.
        self.idx = usize::MAX / 2;
        self.go(idx);
        if self.files.is_empty() {
            self.cache.clear();
            self.idx = 0;
        }
    }

    /// Ask the desktop's file chooser for a photo, or a folder.
    fn choose(&mut self, folder: bool) {
        if self.choosing {
            return;
        }
        self.choosing = true;
        let (tx, ctx, dir) = (self.tx.clone(), self.ctx.clone(), self.dir.clone());
        std::thread::spawn(move || {
            CHOOSER_FAILED.store(false, std::sync::atomic::Ordering::Relaxed);
            let d = rfd::FileDialog::new().set_directory(&dir);
            let picked = if folder {
                d.set_title("Open a folder").pick_folder()
            } else {
                // Upper case too: the portal's patterns are case-sensitive.
                let lower = [files::IMAGE_EXTS, files::RAW_EXTS, files::HEIF_EXTS].concat();
                let upper: Vec<String> = lower.iter().map(|e| e.to_uppercase()).collect();
                let mut all: Vec<&str> = lower.clone();
                all.extend(upper.iter().map(String::as_str));
                d.set_title("Open a photo")
                    .add_filter("Photos", &all)
                    .pick_file()
            };
            let failed = CHOOSER_FAILED.swap(false, std::sync::atomic::Ordering::Relaxed);
            let _ = tx.send(if picked.is_none() && failed {
                Msg::NoChooser
            } else {
                Msg::Picked(picked)
            });
            ctx.request_repaint();
        });
    }

    fn go(&mut self, idx: usize) {
        if self.files.is_empty() {
            return;
        }
        let n = self.files.len();
        let idx = idx.min(n - 1);
        if idx == (self.idx + 1) % n {
            self.direction = 1;
        } else if idx == (self.idx + n - 1) % n {
            self.direction = -1;
        }
        self.idx = idx;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        // Free the full-resolution copy of the previous photo, and don't carry
        // its zoom label or "full resolution" cue over to this one.
        if self.fullres.as_ref().map(|f| &f.0) != self.files.get(self.idx) {
            self.fullres = None;
        }
        self.zoom_changed = None;
        self.full_arrived = None;
        self.update_cache_window();
    }

    /// Load the photos around the current one, and free those further away.
    fn update_cache_window(&mut self) {
        let n = self.files.len();
        if n == 0 {
            return;
        }
        // Current first, then the next ones in the direction you're browsing,
        // then one behind (photos already seen stay cached up to KEEP behind).
        let step = |d: usize, dir: isize| {
            (self.idx as isize + dir * d as isize).rem_euclid(n as isize) as usize
        };
        let mut want = vec![self.idx];
        for d in 1..=AHEAD {
            want.push(step(d, self.direction));
        }
        want.push(step(1, -self.direction));
        let mut keep_idx = want.clone();
        for d in 2..=KEEP {
            keep_idx.push(step(d, -self.direction));
        }
        want.dedup();
        *self.wanted.lock().unwrap_or_else(|e| e.into_inner()) =
            keep_idx.iter().map(|&i| self.files[i].clone()).collect();
        for &i in &want {
            self.request(self.files[i].clone());
        }
        let keep: Vec<&PathBuf> = keep_idx.iter().map(|&i| &self.files[i]).collect();
        self.cache.retain(|p, _| keep.contains(&p));
        // Edited display copies use graphics memory too; they're rebuilt from
        // the edits when the photo comes back into the window.
        self.edited_tex.retain(|p, _| keep.contains(&p));
    }

    fn request(&mut self, path: PathBuf) {
        if self.cache.contains_key(&path) {
            return;
        }
        self.cache.insert(path.clone(), Slot::Loading);
        let (tx, ctx, wanted) = (self.tx.clone(), self.ctx.clone(), self.wanted.clone());
        rayon::spawn(move || {
            let still_wanted = || {
                wanted
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&path)
            };
            let res = files::load_wanted(&path, Some(DISPLAY_MAX), &still_wanted).map(|l| {
                let ci = egui::ColorImage::from_rgba_unmultiplied(
                    [l.img.width() as usize, l.img.height() as usize],
                    l.img.as_raw(),
                );
                let tex = ctx.load_texture(files::file_name(&path), ci, TEX);
                let file_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let full = (l.full_w, l.full_h);
                Entry {
                    tex,
                    img: Arc::new(l.img),
                    full,
                    file_size,
                    // The file was just read, so this comes from memory, not the disk.
                    info: Arc::new(info::read(&path, full, file_size)),
                }
            });
            // Browsed past before it was read: nothing to report (it was
            // dropped from the cache, and is loaded again if you come back).
            if matches!(&res, Err(e) if e == files::SKIPPED) {
                return;
            }
            let _ = tx.send(Msg::Loaded(path, res));
            ctx.request_repaint();
        });
    }

    /// Read the folder again now (after a save, for the new copy).
    fn reload_dir(&mut self) {
        let list = files::list_dir(&self.dir);
        self.apply_listing(list);
    }

    /// Read the folder again in the background, to pick up photos added or
    /// removed by other apps (a darktable export, an SD card import).
    fn reload_dir_in_background(&mut self) {
        let (tx, ctx, dir) = (self.tx.clone(), self.ctx.clone(), self.dir.clone());
        std::thread::spawn(move || {
            let list = files::list_dir(&dir);
            let _ = tx.send(Msg::Listed(dir, list));
            ctx.request_repaint();
        });
    }

    /// Use a fresh listing of the folder. The photo on screen stays (with its
    /// zoom) if it's still there; otherwise the one that took its place is shown.
    fn apply_listing(&mut self, list: Vec<PathBuf>) {
        if list == self.files {
            return;
        }
        let before: std::collections::HashSet<&PathBuf> = self.files.iter().collect();
        let added = list.iter().filter(|p| !before.contains(p)).count();
        let idx = position_after_reload(&list, self.current().map(|p| p.as_path()), self.idx);
        let same_photo = list.get(idx) == self.current();
        self.files = list;
        if self.files.is_empty() {
            self.cache.clear();
            self.idx = 0;
        } else if same_photo {
            self.idx = idx;
            self.update_cache_window();
        } else {
            self.idx = idx;
            self.go(idx);
        }
        if added > 0
            && self
                .status
                .as_ref()
                .is_none_or(|(_, t)| t.elapsed() > Duration::from_secs(2))
        {
            self.set_status(match added {
                1 => "1 new photo in this folder".to_string(),
                n => format!("{n} new photos in this folder"),
            });
        }
    }

    fn handle_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Loaded(path, res) => {
                    // Ignore results for images that were evicted while loading.
                    if self.cache.contains_key(&path) {
                        let slot = match res {
                            Ok(e) => Slot::Ready(Arc::new(e)),
                            Err(e) => Slot::Failed(e),
                        };
                        self.cache.insert(path.clone(), slot);
                        if let Some(p) = self.edits.get(&path).copied()
                            && self.edited_tex.get(&path).map(|(q, _)| *q) != Some(p)
                        {
                            self.render_edited(path);
                        }
                    }
                }
                Msg::Edited(path, params, tex) => {
                    if self.edits.get(&path) == Some(&params) && self.cache.contains_key(&path) {
                        self.edited_tex.insert(path, (params, tex));
                    }
                }
                Msg::Saved(src, params, res) => {
                    self.busy_saving = false;
                    if self.close_when_idle {
                        // Quit was asked for while saving: now it can go ahead.
                        self.close_when_idle = false;
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    match res {
                        Ok((dst, meta)) => {
                            if dst != src {
                                // Saved as a copy: these edits are safe on disk.
                                self.saved.insert(src.clone(), params);
                            } else {
                                // The edits are now baked into the file itself:
                                // forget everything made from the old pixels.
                                self.edits.remove(&src);
                                self.edited_tex.remove(&src);
                                self.cache.remove(&src);
                                self.thumbs.remove(&src);
                                if self.fullres.as_ref().is_some_and(|f| f.0 == src) {
                                    self.fullres = None;
                                }
                                // Load the new version if it's in view.
                                self.update_cache_window();
                            }
                            let name = files::file_name(&dst);
                            if meta {
                                self.set_status(format!("Saved {name}"));
                            } else if !files::exiftool_available() {
                                self.set_status(format!(
                                    "Saved {name}, without camera info (install exiftool to keep it)"
                                ));
                            } else {
                                // e.g. BMP, which can't hold camera info.
                                self.set_status(format!("Saved {name}, without camera info"));
                            }
                            self.reload_dir();
                        }
                        Err(e) => self.set_status(format!("Save failed: {e}")),
                    }
                }
                Msg::Printed(res) => match res {
                    Ok(m) => {
                        self.printing = None;
                        self.set_status(format!("Sent to printer: {m}"));
                        if self.close_when_idle {
                            self.close_when_idle = false;
                            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    Err(e) => {
                        // Stay open so the problem can be read.
                        self.close_when_idle = false;
                        if let Some(p) = &mut self.printing {
                            p.busy = false;
                            p.progress = None;
                            p.error = Some(e);
                        }
                    }
                },
                Msg::Theme(p) => theme::apply(&self.ctx, p),
                Msg::FullRes(path, params, res) => {
                    // Keep it only if we're still on that photo, with the same edits.
                    if self.fullres.as_ref().map(|f| (&f.0, f.1)) == Some((&path, params)) {
                        self.fullres = res.ok().map(|t| (path, params, Some(t)));
                        if self.fullres.is_some() {
                            self.full_arrived = Some(Instant::now());
                        }
                    }
                }
                Msg::PrintProgress(m) => {
                    if let Some(p) = &mut self.printing {
                        p.progress = Some(m);
                    }
                }
                Msg::Printers(dests, default) => {
                    self.printers = Some((dests, default));
                    self.print_fill_dests();
                }
                Msg::PrinterOptions(dest, opts, state) => {
                    if let Some(pu) = self.printing.as_mut()
                        && pu.dests.get(pu.dest) == Some(&dest)
                    {
                        pu.apply_options(&dest, opts.clone(), state.clone(), &self.config);
                    }
                    self.printer_options.insert(dest, (opts, state));
                }
                Msg::Ink(dest, levels) => {
                    if let Some(p) = &mut self.printing
                        && p.dests.get(p.dest) == Some(&dest)
                    {
                        p.ink = Some(levels);
                    }
                }
                Msg::Listed(dir, list) => {
                    if dir == self.dir {
                        self.apply_listing(list);
                    }
                }
                Msg::NoChooser => {
                    self.choosing = false;
                    self.no_chooser = true;
                }
                Msg::Picked(p) => {
                    self.choosing = false;
                    if let Some(p) = p {
                        self.open_path(p);
                    }
                }
                Msg::Thumb(path, res) => {
                    let t = res.ok().map(|(img, full)| {
                        let ci = egui::ColorImage::from_rgba_unmultiplied(
                            [img.width() as usize, img.height() as usize],
                            img.as_raw(),
                        );
                        let tex = self.ctx.load_texture("thumb", ci, TEX);
                        Thumb {
                            bw: print::is_greyscale(&img),
                            img,
                            full,
                            tex,
                            shown: EditParams::default(),
                            grey: None,
                        }
                    });
                    self.thumbs.insert(path, t);
                }
            }
        }
    }

    /// Build the browse-view texture showing `path` with its edits applied.
    fn render_edited(&mut self, path: PathBuf) {
        let Some(params) = self.edits.get(&path).copied() else {
            return;
        };
        let Some(Slot::Ready(e)) = self.cache.get(&path) else {
            return;
        };
        let img = e.img.clone();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        rayon::spawn(move || {
            let out = edit::render(&img, &params);
            let ci = egui::ColorImage::from_rgba_unmultiplied(
                [out.width() as usize, out.height() as usize],
                out.as_raw(),
            );
            let tex = ctx.load_texture("edited", ci, TEX);
            let _ = tx.send(Msg::Edited(path, params, tex));
            ctx.request_repaint();
        });
    }

    fn shown_texture(&self, path: &Path, e: &Entry) -> TextureHandle {
        match (self.edits.get(path), self.edited_tex.get(path)) {
            (Some(p), Some((q, t))) if p == q => t.clone(),
            _ => e.tex.clone(),
        }
    }

    /// Start loading a small preview of `path` (for the queue and print preview).
    fn ensure_thumb(&mut self, path: &Path) {
        if self.thumbs.contains_key(path) {
            return;
        }
        self.thumbs.insert(path.to_path_buf(), None);
        let (tx, ctx, path) = (self.tx.clone(), self.ctx.clone(), path.to_path_buf());
        rayon::spawn(move || {
            let res = files::load(&path, Some(512)).map(|l| (l.img, (l.full_w, l.full_h)));
            let _ = tx.send(Msg::Thumb(path, res));
            ctx.request_repaint();
        });
    }

    /// Full-resolution size of `path`, if known yet.
    fn full_dims(&self, path: &Path) -> Option<(u32, u32)> {
        match self.cache.get(path) {
            Some(Slot::Ready(e)) => Some(e.full),
            _ => self.thumbs.get(path)?.as_ref().map(|t| t.full),
        }
    }

    /// A texture showing `path` with its current edits, from whatever is loaded.
    fn preview_tex(&mut self, path: &Path) -> Option<TextureHandle> {
        let params = self.edits.get(path).copied().unwrap_or_default();
        if let Some((q, t)) = self.edited_tex.get(path)
            && *q == params
        {
            return Some(t.clone());
        }
        if params.is_identity()
            && let Some(Slot::Ready(e)) = self.cache.get(path)
        {
            return Some(e.tex.clone());
        }
        self.ensure_thumb(path);
        let t = self.thumbs.get_mut(path)?.as_mut()?;
        if t.shown != params {
            let out = edit::render(&t.img, &params);
            t.tex.set(
                egui::ColorImage::from_rgba_unmultiplied(
                    [out.width() as usize, out.height() as usize],
                    out.as_raw(),
                ),
                TEX,
            );
            t.shown = params;
        }
        Some(t.tex.clone())
    }

    /// Like `preview_tex`, in greys (from the small preview).
    fn preview_grey_tex(&mut self, path: &Path) -> Option<TextureHandle> {
        let params = self.edits.get(path).copied().unwrap_or_default();
        self.ensure_thumb(path);
        let t = self.thumbs.get_mut(path)?.as_mut()?;
        if let Some((q, tex)) = &t.grey
            && *q == params
        {
            return Some(tex.clone());
        }
        let mut out = edit::render(&t.img, &params);
        print::greyscale(&mut out);
        let tex = self.ctx.load_texture(
            "thumb-grey",
            egui::ColorImage::from_rgba_unmultiplied(
                [out.width() as usize, out.height() as usize],
                out.as_raw(),
            ),
            TEX,
        );
        t.grey = Some((params, tex.clone()));
        Some(tex)
    }

    fn toggle_queue(&mut self) {
        let Some(p) = self.current().cloned() else {
            return;
        };
        if let Some(i) = self.queue.iter().position(|q| *q == p) {
            self.queue.remove(i);
            self.set_status(format!(
                "Removed from print queue ({} left)",
                self.queue.len()
            ));
        } else {
            self.queue.push(p.clone());
            self.ensure_thumb(&p);
            self.set_status(format!("Added to print queue ({})", self.queue.len()));
        }
    }

    // ---------------------------------------------------------------- actions

    fn start_edit(&mut self) {
        let (Some(path), Some(e)) = (self.current().cloned(), self.current_entry()) else {
            return;
        };
        let base = if e.img.width().max(e.img.height()) > EDIT_MAX {
            files::shrink(image::DynamicImage::ImageRgba8((*e.img).clone()), EDIT_MAX).into_rgba8()
        } else {
            (*e.img).clone()
        };
        let params = self.edits.get(&path).copied().unwrap_or_default();
        let ci = egui::ColorImage::from_rgba_unmultiplied(
            [base.width() as usize, base.height() as usize],
            base.as_raw(),
        );
        let tex = self.ctx.load_texture("edit", ci.clone(), TEX);
        let orig_tex = self.ctx.load_texture("edit-orig", ci, TEX);
        let (cw, ch) = edit::canvas_size(base.width() as f32, base.height() as f32, params.quarter);
        let crop = match params.crop {
            Some([x, y, w, h]) => [x * cw, y * ch, w * cw, h * ch],
            None => [0.0, 0.0, cw, ch],
        };
        self.editing = Some(EditState {
            path,
            params,
            base,
            tex,
            tone_shown: (0.0, 1.0),
            crop,
            crop_auto: params.crop.is_none(),
            ratio: 0,
            ratio_portrait: ch >= cw,
            drag: None,
            full: (e.full.0 as f32, e.full.1 as f32),
            orig_tex,
            before: false,
            hold_before: false,
            history: edit::History::new(Snap::default()),
        });
        if let Some(st) = self.editing.as_mut() {
            // Undo history starts from the state the photo opened with.
            st.history = edit::History::new(st.snap());
        }
    }

    /// Store the edit session's params for its image.
    fn commit_edit(&mut self) -> Option<(PathBuf, EditParams)> {
        let st = self.editing.take()?;
        let p = st.committed_params();
        if p.is_identity() {
            self.edits.remove(&st.path);
            self.edited_tex.remove(&st.path);
        } else {
            self.edits.insert(st.path.clone(), p);
            self.render_edited(st.path.clone());
        }
        Some((st.path, p))
    }

    fn save(&mut self, path: PathBuf, params: EditParams) {
        if params.is_identity() {
            self.set_status("Nothing to save: no edits");
            return;
        }
        // One save at a time: two saves of the same photo would race on its file.
        if self.busy_saving {
            self.set_status("Still saving the previous photo…");
            return;
        }
        let (chosen, quality) = (self.config.save_mode, self.config.jpeg_quality);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.busy_saving = true;
        self.set_status("Saving…");
        std::thread::spawn(move || {
            // (Looks inside the file for 16-bit TIFF/PNG, so not on the UI thread.)
            let mode = if files::read_only_format(&path) {
                SaveMode::Copy
            } else {
                chosen
            };
            let res = (|| {
                let full = files::load(&path, None)?;
                let out = edit::render(&full.img, &params);
                let dst = match mode {
                    SaveMode::Copy => files::copy_path(&path),
                    SaveMode::Overwrite => path.clone(),
                    SaveMode::OverwriteBackup => {
                        files::backup_original(&path)?;
                        path.clone()
                    }
                };
                // The metadata is copied from the original onto the new file
                // before it replaces anything, so overwriting needs no extra copy.
                let meta = files::write_image(&out, &dst, quality, Some(&path))?;
                Ok((dst, meta))
            })();
            let _ = tx.send(Msg::Saved(path, params, res));
            ctx.request_repaint();
        });
    }

    fn open_print(&mut self, items: Vec<PathBuf>) {
        if items.is_empty() {
            return;
        }
        for p in &items {
            self.ensure_thumb(p);
        }
        let ui = PrintUi {
            items,
            dests: vec![],
            dest: 0,
            opts: vec![],
            sel: vec![],
            state: String::new(),
            ink: None,
            loading: true,
            scale: Scale::Fill,
            orient: Orient::Auto,
            margin: 3.0,
            copies: 1,
            mono: None,
            photos_bw: false,
            page: 0,
            busy: false,
            progress: None,
            error: None,
        };
        self.printing = Some(ui);
        self.print_fill_dests();
    }

    /// Give the open print dialog the printer list, once known, and pick the printer.
    fn print_fill_dests(&mut self) {
        let Some((dests, default)) = self.printers.clone() else {
            return;
        };
        let Some(pu) = self.printing.as_mut() else {
            return;
        };
        if !pu.dests.is_empty() {
            return;
        }
        pu.dest = self
            .config
            .last_printer
            .as_ref()
            .and_then(|l| dests.iter().position(|d| d == l))
            .or_else(|| default.and_then(|d| dests.iter().position(|x| *x == d)))
            .unwrap_or(0);
        pu.dests = dests;
        if pu.dests.is_empty() {
            pu.loading = false;
        }
        self.print_select_dest();
    }

    /// Load the chosen printer's options (from the cache when possible) and ink levels.
    fn print_select_dest(&mut self) {
        let Some(pu) = self.printing.as_mut() else {
            return;
        };
        let Some(d) = pu.dests.get(pu.dest).cloned() else {
            return;
        };
        pu.ink = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let d2 = d.clone();
        std::thread::spawn(move || {
            let levels = print::ink_levels(&d2);
            let _ = tx.send(Msg::Ink(d2, levels));
            ctx.request_repaint();
        });
        if let Some((opts, state)) = self.printer_options.get(&d).cloned() {
            pu.apply_options(&d, opts, state, &self.config);
        } else {
            pu.loading = true;
            pu.opts.clear();
            pu.sel.clear();
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let (opts, state) = (print::options(&d), print::state(&d));
                let _ = tx.send(Msg::PrinterOptions(d, opts, state));
                ctx.request_repaint();
            });
        }
    }

    fn develop_raw(&mut self, raw_path: PathBuf) {
        let devs = raw::installed();
        if let Some(name) = &self.config.raw_developer
            && let Some((_, exe)) = devs.iter().find(|(n, _)| n == name)
        {
            match raw::launch(exe, &raw_path) {
                Ok(()) => self.set_status(format!("Opening in {name}…")),
                Err(e) => self.set_status(format!("Could not start {name}: {e}")),
            }
            return;
        }
        self.raw_remember = false;
        self.raw_prompt = Some(raw_path);
    }

    // ---------------------------------------------------------------- UI: browse

    fn keys_browse(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input()
            || self.printing.is_some()
            || self.raw_prompt.is_some()
            || self.quit_prompt
            || self.no_chooser
        {
            return;
        }
        let n = self.files.len();
        let (open_folder, open) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::O),
                i.consume_key(egui::Modifiers::COMMAND, Key::O),
            )
        });
        if open || open_folder {
            self.choose(open_folder);
        }
        let space = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space));
        if ctx.input(|i| i.key_pressed(Key::F5)) {
            self.reload_dir_in_background();
        }
        let (next, prev, home, end, e, p, f, esc, zero, q, info_key, z100, z200) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowRight)
                    || i.key_pressed(Key::ArrowDown)
                    || i.key_pressed(Key::PageDown),
                i.key_pressed(Key::ArrowLeft)
                    || i.key_pressed(Key::ArrowUp)
                    || i.key_pressed(Key::Backspace)
                    || i.key_pressed(Key::PageUp),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                i.key_pressed(Key::E),
                i.key_pressed(Key::P) || (i.modifiers.command && i.key_pressed(Key::P)),
                i.key_pressed(Key::F) || i.key_pressed(Key::F11),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Num0),
                i.key_pressed(Key::Q),
                i.key_pressed(Key::I),
                i.key_pressed(Key::Num1),
                i.key_pressed(Key::Num2),
            )
        });
        if n > 0 {
            if next {
                self.go((self.idx + 1) % n);
            }
            if prev {
                self.go((self.idx + n - 1) % n);
            }
            if home {
                self.go(0);
            }
            if end {
                self.go(n - 1);
            }
        }
        if e {
            self.start_edit();
        }
        if p {
            let shift = ctx.input(|i| i.modifiers.shift);
            if shift && !self.queue.is_empty() {
                self.open_print(self.queue.clone());
            } else if let Some(path) = self.current().cloned() {
                self.open_print(vec![path]);
            }
        }
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if f {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        }
        if esc && fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        if zero {
            self.zoom_request = Some(0.0);
        }
        if z100 {
            self.zoom_request = Some(100.0);
        }
        if z200 {
            self.zoom_request = Some(200.0);
        }
        if q {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if info_key {
            self.info_open = !self.info_open;
            self.queue_open &= !self.info_open;
        }
        if space {
            self.toggle_queue();
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((self.logo.id(), Vec2::splat(20.0))));
            ui.label(
                egui::RichText::new("glance")
                    .strong()
                    .color(theme::accent()),
            );
            ui.separator();
            ui.menu_button(ICON_OPEN, |ui| {
                if ui.button("Photo…  (Ctrl+O)").clicked() {
                    self.choose(false);
                    ui.close();
                }
                if ui.button("Folder…  (Ctrl+Shift+O)").clicked() {
                    self.choose(true);
                    ui.close();
                }
            })
            .response
            .on_hover_text("Open a photo or folder");
            let n = self.files.len();
            if ui
                .button(ICON_PREV)
                .on_hover_text("Previous (Left arrow)")
                .clicked()
                && n > 0
            {
                self.go((self.idx + n - 1) % n);
            }
            if ui
                .button(ICON_NEXT)
                .on_hover_text("Next (Right arrow)")
                .clicked()
                && n > 0
            {
                self.go((self.idx + 1) % n);
            }
            if let Some(p) = self.current().cloned() {
                ui.label(egui::RichText::new(files::file_name(&p)).strong());
                ui.weak(format!("{} / {}", self.idx + 1, n));
                if self.edits.contains_key(&p) {
                    ui.colored_label(theme::accent(), format!("{ICON_EDIT} edited"));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(ICON_GEAR).on_hover_text("Preferences").clicked() {
                    self.prefs_open = !self.prefs_open;
                }
                if ui
                    .selectable_label(self.info_open, ICON_INFO)
                    .on_hover_text("Photo details (I)")
                    .clicked()
                {
                    self.info_open = !self.info_open;
                    self.queue_open &= !self.info_open;
                }
                let qlabel = if self.queue.is_empty() {
                    ICON_QUEUE.to_string()
                } else {
                    format!("{ICON_QUEUE} {}", self.queue.len())
                };
                if ui
                    .selectable_label(self.queue_open, qlabel)
                    .on_hover_text("Print queue (Space adds the current photo)")
                    .clicked()
                {
                    self.queue_open = !self.queue_open;
                    self.info_open &= !self.queue_open;
                }
                let ready = self.current_entry().is_some();
                if ui
                    .add_enabled(ready, egui::Button::new(format!("{ICON_PRINT} Print")))
                    .on_hover_text("Print (P)")
                    .clicked()
                    && let Some(path) = self.current().cloned()
                {
                    self.open_print(vec![path]);
                }
                if ui
                    .add_enabled(ready, egui::Button::new(format!("{ICON_EDIT} Edit")))
                    .on_hover_text("Edit (E)")
                    .clicked()
                {
                    self.start_edit();
                }
                if let Some(p) = self.current()
                    && let Some(raw) = files::raw_sibling(p, &self.files)
                    && ui
                        .button("Develop RAW…")
                        .on_hover_text(files::file_name(&raw))
                        .clicked()
                {
                    self.develop_raw(raw);
                }
            });
        });
    }

    fn queue_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading(format!("Print queue ({})", self.queue.len()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(ICON_CLOSE).clicked() {
                    self.queue_open = false;
                }
            });
        });
        if self.queue.is_empty() {
            ui.add_space(8.0);
            ui.label("Press Space on a photo to add it here. Then print them all in one go, one photo per sheet.");
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .button(format!("{ICON_PRINT} Print {} photos…", self.queue.len()))
                .clicked()
            {
                self.open_print(self.queue.clone());
            }
            if ui.button(format!("{ICON_TRASH} Clear")).clicked() {
                self.queue.clear();
            }
        });
        ui.add_space(2.0);
        let mut remove = None;
        let mut goto = None;
        let items = self.queue.clone();
        let current = self.current().cloned();
        // Scroll to the photo being viewed once each time it changes, not every
        // frame, so the list can still be scrolled by hand.
        let follow = current != self.queue_scrolled;
        self.queue_scrolled = current.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Room for the current photo's outline, which sits just outside its
            // row and would be clipped at the top of the list.
            ui.add_space(4.0);
            for (i, path) in items.iter().enumerate() {
                let row = ui.horizontal(|ui| {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::click());
                    ui.painter().rect_filled(r, 4.0, Color32::from_gray(40));
                    if let Some(t) = self.preview_tex(path) {
                        let sz = t.size_vec2();
                        let k = (r.width() / sz.x).min(r.height() / sz.y);
                        let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                        ui.painter().image(
                            t.id(),
                            Rect::from_center_size(r.center(), sz * k),
                            full,
                            Color32::WHITE,
                        );
                    }
                    if resp.clicked() {
                        goto = Some(path.clone());
                    }
                    ui.vertical(|ui| {
                        ui.label(files::file_name(path));
                        if self.edits.contains_key(path) {
                            ui.colored_label(theme::accent(), "edited");
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(ICON_CLOSE)
                            .on_hover_text("Remove from queue")
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                });
                if current.as_ref() == Some(path) {
                    let r = row.response.rect.expand(3.0);
                    ui.painter().rect_stroke(
                        r,
                        6.0,
                        Stroke::new(2.0, theme::accent()),
                        egui::StrokeKind::Inside,
                    );
                    if follow {
                        ui.scroll_to_rect(r, None);
                    }
                }
            }
        });
        if let Some(i) = remove {
            self.queue.remove(i);
        }
        if let Some(p) = goto
            && let Some(i) = self.files.iter().position(|f| *f == p)
        {
            self.go(i);
        }
    }

    fn info_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading("Details");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(ICON_CLOSE)
                    .on_hover_text("Close (I)")
                    .clicked()
                {
                    self.info_open = false;
                }
            });
        });
        let Some(e) = self.current_entry() else {
            ui.weak("Loading…");
            return;
        };
        let inf = e.info.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (title, rows) in &inf.sections {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(*title).strong().color(theme::accent()));
                egui::Grid::new(*title)
                    .num_columns(2)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for (k, v) in rows {
                            ui.weak(*k);
                            ui.add(egui::Label::new(v.as_str()).wrap());
                            ui.end_row();
                        }
                    });
            }
            if inf.sections.len() == 1 {
                ui.add_space(8.0);
                ui.weak("No camera information (EXIF) in this file.");
            }
        });
    }

    fn statusbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(e) = self.current_entry() {
                ui.weak(format!("{} × {} px · {}", e.full.0, e.full.1, info::human_size(e.file_size)));
                if !self.zoom_text.is_empty() {
                    ui.weak("·");
                    ui.menu_button(egui::RichText::new(&self.zoom_text).weak(), |ui| {
                        for (label, pct) in [("Fit  (0)", 0.0), ("50%", 50.0), ("100%  (1)", 100.0), ("200%  (2)", 200.0)] {
                            if ui.button(label).clicked() {
                                self.zoom_request = Some(pct);
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text("Zoom: Fit, 50%, 100% (actual pixels), 200%");
                }
            }
            ui.weak(format!("· {}", files::display_path(&self.dir)));
            if let Some((s, t)) = &self.status
                && (t.elapsed() < Duration::from_secs(8) || self.busy_saving) {
                    ui.separator();
                    ui.label(s);
                }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.available_width() > 520.0 {
                    ui.weak(format!("{ICON_PREV}{ICON_NEXT} browse · Space queue · E edit · P print · Shift+P print queue · I info · 0/1/2 zoom · F fullscreen"));
                }
            });
        });
    }

    /// Starts dragging the shown photo's file out of the window, if the press
    /// was on the photo (`shown` is its size on screen, centred in `rect`).
    fn drag_out(&mut self, path: &Path, e: &Entry, rect: Rect, shown: Vec2) {
        let Some(dnd) = &self.dnd else { return };
        let photo = Rect::from_center_size(rect.center(), shown);
        let Some(from) = self.ctx.input(|i| i.pointer.press_origin()) else {
            return;
        };
        if !photo.contains(from) {
            return;
        }
        let ppp = self.ctx.pixels_per_point();
        let scale = ppp.round().max(1.0);
        let side = (160.0 * scale) as u32;
        let k = (side as f32 / e.img.width().max(e.img.height()) as f32).min(1.0);
        let (tw, th) = (
            ((e.img.width() as f32 * k).round() as u32).max(1),
            ((e.img.height() as f32 * k).round() as u32).max(1),
        );
        let thumb = image::imageops::thumbnail(&*e.img, tw, th);
        let rel = (from - photo.min) / photo.size();
        let hotspot = ((rel.x * tw as f32) as i32, (rel.y * th as f32) as i32);
        if dnd.start(path, Some((thumb.as_raw(), tw, th)), hotspot, scale as i32) {
            self.dnd_from = Some(from);
        }
    }

    fn view(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::image_bg());
        let Some(path) = self.current().cloned() else {
            painter.text(
                rect.center() - Vec2::new(0.0, 30.0),
                Align2::CENTER_CENTER,
                format!("No photos in {}", files::display_path(&self.dir)),
                FontId::proportional(18.0),
                Color32::GRAY,
            );
            let b = Rect::from_center_size(
                rect.center() + Vec2::new(0.0, 14.0),
                Vec2::new(220.0, 32.0),
            );
            if ui
                .put(
                    b,
                    egui::Button::new(format!("{ICON_OPEN} Open a photo or folder…")),
                )
                .clicked()
            {
                self.choose(false);
            }
            painter.text(
                rect.center() + Vec2::new(0.0, 50.0),
                Align2::CENTER_CENTER,
                "or drop one here",
                FontId::proportional(13.0),
                Color32::GRAY,
            );
            return;
        };
        match self.cache.get(&path) {
            Some(Slot::Ready(e)) => {
                let e = e.clone();
                let tex = self.shown_texture(&path, &e);
                let size = tex.size_vec2();
                let ppp = ui.ctx().pixels_per_point();
                // Fit to the window, but never enlarge past 1:1 screen pixels.
                let fit = (rect.width() / size.x)
                    .min(rect.height() / size.y)
                    .min(1.0 / ppp * e.full.0 as f32 / e.img.width() as f32);
                // The photo's real width, with edits (crop, rotation) applied.
                let params = self.edits.get(&path).copied().unwrap_or_default();
                let edited = !params.is_identity();
                let photo_w = params.output_size(e.full.0 as f32, e.full.1 as f32).0;
                // Zoom factor that shows the photo at `pct` percent of its real size.
                let zoom_for = |pct: f32| pct / 100.0 * photo_w / (ppp * size.x * fit);
                if let Some(t) = self.zoom_request.take() {
                    self.zoom = if t <= 0.0 {
                        1.0
                    } else {
                        zoom_for(t).clamp(0.2, 40.0)
                    };
                    self.pan = Vec2::ZERO;
                    self.zoom_changed = Some(Instant::now());
                }
                if resp.hovered() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll != 0.0 {
                        let old = self.zoom;
                        self.zoom = (self.zoom * (scroll * 0.003).exp()).clamp(0.2, 40.0);
                        self.zoom_changed = Some(Instant::now());
                        if let Some(ptr) = resp.hover_pos() {
                            let rel = ptr - rect.center() - self.pan;
                            self.pan += rel - rel * (self.zoom / old);
                        }
                    }
                }
                let fits = (self.zoom - 1.0).abs() < 0.01 && self.pan == Vec2::ZERO;
                if fits && resp.drag_started() {
                    self.drag_out(&path, &e, rect, size * fit);
                } else if resp.dragged() && !fits && self.dnd_from.is_none() {
                    self.pan += resp.drag_delta();
                }
                if resp.double_clicked() {
                    // Toggle between fit and 100% (one photo pixel per screen pixel).
                    let one = zoom_for(100.0);
                    if (self.zoom - 1.0).abs() < 0.01 {
                        self.zoom = one.max(1.0);
                    } else {
                        self.zoom = 1.0;
                        self.pan = Vec2::ZERO;
                    }
                    self.zoom_changed = Some(Instant::now());
                }
                let img_rect =
                    Rect::from_center_size(rect.center() + self.pan, size * fit * self.zoom);
                // Zoomed in past the shown copy's pixels: show the full-resolution
                // photo instead, built in the background (with the edits applied).
                let shown_w = tex.size_vec2().x;
                let needs_full =
                    photo_w > shown_w * 1.01 && img_rect.width() * ppp > shown_w * 1.05;
                let mut tex = tex;
                let mut loading_full = false;
                match &self.fullres {
                    Some((p, q, Some(t))) if *p == path && *q == params => tex = t.clone(),
                    Some((p, q, None)) if *p == path && *q == params => loading_full = needs_full,
                    _ if needs_full => {
                        self.fullres = Some((path.clone(), params, None));
                        loading_full = true;
                        let max = ui.ctx().input(|i| i.max_texture_side) as u32;
                        let (tx, ctx, p) = (self.tx.clone(), ui.ctx().clone(), path.clone());
                        rayon::spawn(move || {
                            let res =
                                files::load(&p, if edited { None } else { Some(max) }).map(|l| {
                                    let img = if edited {
                                        let out = edit::render(&l.img, &params);
                                        if out.width().max(out.height()) > max {
                                            files::shrink(image::DynamicImage::ImageRgba8(out), max)
                                                .into_rgba8()
                                        } else {
                                            out
                                        }
                                    } else {
                                        l.img
                                    };
                                    let ci = egui::ColorImage::from_rgba_unmultiplied(
                                        [img.width() as usize, img.height() as usize],
                                        img.as_raw(),
                                    );
                                    ctx.load_texture("full", ci, TEX)
                                });
                            let _ = tx.send(Msg::FullRes(p, params, res));
                            ctx.request_repaint();
                        });
                    }
                    _ => {}
                }
                painter.image(
                    tex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                // Zoom readout: 100% = one photo pixel per screen pixel.
                let pct = img_rect.width() * ppp / photo_w * 100.0;
                let tex_w = tex.size_vec2().x;
                let full_detail = tex_w >= photo_w * 0.99;
                // Zoomed further than the shown image has pixels for.
                let preview_only = !full_detail && img_rect.width() * ppp > tex_w * 1.05;
                let fit = (self.zoom - 1.0).abs() < 0.01;
                let using_full = full_detail && photo_w > shown_w * 1.01;
                self.zoom_text = if fit {
                    format!("Fit · {pct:.0}%")
                } else if using_full {
                    format!("{pct:.0}% · full resolution")
                } else if preview_only {
                    format!("{pct:.0}% · preview")
                } else {
                    format!("{pct:.0}%")
                };
                let since =
                    |t: Option<Instant>| t.map(|t| t.elapsed().as_secs_f32()).unwrap_or(f32::MAX);
                let arrived = since(self.full_arrived) < 2.0 && full_detail;
                let label: Option<(String, Color32)> = if loading_full {
                    Some((
                        format!("{pct:.0}% · loading full resolution…"),
                        Color32::LIGHT_GRAY,
                    ))
                } else if arrived {
                    Some((
                        format!("{pct:.0}% · {ICON_CHECK} full resolution"),
                        theme::accent(),
                    ))
                } else if since(self.zoom_changed) < 1.5 {
                    let extra = if preview_only { " · preview" } else { "" };
                    Some((format!("{pct:.0}%{extra}"), Color32::WHITE))
                } else {
                    None
                };
                if let Some((text, color)) = label {
                    // Fade out over the last half second.
                    let t = if loading_full {
                        0.0
                    } else {
                        since(self.zoom_changed).min(since(self.full_arrived))
                    };
                    let limit = if arrived { 2.0 } else { 1.5 };
                    let alpha = ((limit - t) / 0.5).clamp(0.0, 1.0);
                    let galley = painter.layout_no_wrap(
                        text,
                        FontId::proportional(13.0),
                        color.gamma_multiply(alpha),
                    );
                    let r = Rect::from_min_size(
                        rect.left_bottom() + Vec2::new(12.0, -38.0),
                        Vec2::new(galley.size().x + 24.0, 26.0),
                    );
                    painter.rect_filled(r, 13.0, Color32::from_black_alpha((180.0 * alpha) as u8));
                    painter.galley(r.center() - galley.size() / 2.0, galley, color);
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                }
                if self.queue.contains(&path) {
                    let r = Rect::from_min_size(
                        rect.min + Vec2::new(12.0, 12.0),
                        Vec2::new(150.0, 26.0),
                    );
                    painter.rect_filled(r, 13.0, Color32::from_black_alpha(180));
                    painter.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        format!("{ICON_IN_QUEUE} In print queue"),
                        FontId::proportional(13.0),
                        theme::accent(),
                    );
                }
            }
            Some(Slot::Failed(err)) => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    format!("Can't open {}\n{err}", files::file_name(&path)),
                    FontId::proportional(16.0),
                    Color32::LIGHT_RED,
                );
            }
            _ => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "Loading…",
                    FontId::proportional(16.0),
                    Color32::GRAY,
                );
            }
        }
    }

    // ---------------------------------------------------------------- UI: edit

    fn edit_ui(&mut self, ui: &mut egui::Ui) {
        let mut action = None::<&str>;
        {
            let ctx = ui.ctx().clone();
            let st = self.editing.as_mut().unwrap();
            if !ctx.egui_wants_keyboard_input() {
                ctx.input(|i| {
                    if i.key_pressed(Key::Escape) {
                        action = Some("cancel");
                    }
                    if i.key_pressed(Key::Enter) {
                        action = Some("done");
                    }
                });
                // Check redo first: egui also matches Ctrl+Shift+Z as Ctrl+Z.
                let (redo, undo) = ctx.input_mut(|i| {
                    let redo = i
                        .consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z)
                        || i.consume_key(egui::Modifiers::COMMAND, Key::Y);
                    (redo, i.consume_key(egui::Modifiers::COMMAND, Key::Z))
                });
                if redo {
                    st.redo();
                } else if undo {
                    st.undo();
                }
            }
            let thirds = &mut self.config.thirds;
            egui::Panel::right("tools")
                .exact_size(300.0)
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    // Slider + its value box must fit the panel: 300 - margins - value box.
                    ui.spacing_mut().slider_width = 196.0;
                    ui.set_max_width(284.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        action = st.tools(ui, thirds).or(action);
                    });
                });
            egui::CentralPanel::default().show(ui, |ui| st.canvas(ui, *thirds));
            // A settled change (nothing being dragged) becomes one undo step.
            if !ctx.input(|i| i.pointer.any_down()) {
                st.history.record(st.snap());
            }
            st.refresh_tone(&ctx);
        }
        match action {
            Some("cancel") => self.editing = None,
            Some("done") => {
                self.commit_edit();
            }
            Some("save") => {
                if let Some((p, params)) = self.commit_edit() {
                    self.save(p, params);
                }
            }
            Some("print") => {
                if let Some((p, _)) = self.commit_edit() {
                    self.open_print(vec![p]);
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- UI: dialogs

    fn print_window(&mut self, ctx: &egui::Context) {
        let Some(mut pu) = self.printing.take() else {
            return;
        };
        // Black & white by default when every photo is (colour until they're known).
        pu.photos_bw = pu
            .items
            .iter()
            .all(|p| matches!(self.thumbs.get(p), Some(Some(t)) if t.bw));
        pu.sync_colour();
        let mono = pu.is_mono();
        // Photo sizes and textures for the preview.
        let items: Vec<PreviewItem> = pu
            .items
            .iter()
            .map(|p| {
                let params = self.edits.get(p).copied().unwrap_or_default();
                let px = self
                    .full_dims(p)
                    .map(|(w, h)| params.output_size(w as f32, h as f32));
                let tex = if mono {
                    self.preview_grey_tex(p)
                } else {
                    self.preview_tex(p)
                };
                (p.clone(), px, tex)
            })
            .collect();
        let mut close = false;
        let mut submit = false;
        let mut dest_changed = false;
        egui::Modal::new(egui::Id::unique("print")).show(ctx, |ui| {
            ui.set_width(860.0);
            ui.heading(if items.len() == 1 {
                "Print".to_string()
            } else {
                format!("Print {} photos", items.len())
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(400.0), Sense::hover());
                    let n_pages = draw_print_preview(ui, rect, &pu, &items);
                    if n_pages > 1 {
                        ui.horizontal(|ui| {
                            ui.add_space(110.0);
                            if ui.button(ICON_PREV).clicked() && pu.page > 0 {
                                pu.page -= 1;
                            }
                            ui.label(format!("Sheet {} of {n_pages}", pu.page + 1));
                            if ui.button(ICON_NEXT).clicked() && pu.page + 1 < n_pages {
                                pu.page += 1;
                            }
                        });
                    }
                });

                ui.add_space(12.0);
                ui.vertical(|ui| {
                    egui::Grid::new("print-grid")
                        .num_columns(2)
                        .spacing([10.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Printer");
                            let cur = pu
                                .dests
                                .get(pu.dest)
                                .cloned()
                                .unwrap_or_else(|| "(none found)".into());
                            let mut new_dest = pu.dest;
                            egui::ComboBox::from_id_salt("dest")
                                .width(330.0)
                                .selected_text(dest_label(&cur))
                                .show_ui(ui, |ui| {
                                    for (i, d) in pu.dests.iter().enumerate() {
                                        ui.selectable_value(&mut new_dest, i, dest_label(d));
                                    }
                                });
                            if new_dest != pu.dest {
                                pu.dest = new_dest;
                                dest_changed = true;
                            }
                            ui.end_row();
                            if !pu.dests.is_empty() && !pu.loading {
                                ui.label("");
                                ui.vertical(|ui| {
                                    ui.weak(format!("Status: {}", pu.state));
                                    ink_bars(ui, pu.ink.as_deref());
                                });
                                ui.end_row();
                            }
                            if let Some(problem) = pu.problem() {
                                ui.label("");
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(problem).color(theme::accent()),
                                    )
                                    .wrap(),
                                );
                                ui.end_row();
                            }

                            for (key, name) in [
                                ("PageSize", "Paper size"),
                                ("InputSlot", "Feeder"),
                                ("MediaType", "Paper type"),
                            ] {
                                if let Some(i) = pu.opts.iter().position(|o| o.key == key) {
                                    ui.label(name);
                                    option_combo(ui, &pu.opts[i], &mut pu.sel[i]);
                                    ui.end_row();
                                }
                            }
                            if !pu.opts.is_empty() {
                                ui.label("Colour");
                                ui.horizontal(|ui| {
                                    let mut m = pu.is_mono();
                                    let a = ui.selectable_value(&mut m, false, "Colour");
                                    let b = ui.selectable_value(&mut m, true, "Black & white");
                                    if a.clicked() || b.clicked() {
                                        pu.mono = Some(m);
                                        pu.sync_colour();
                                    }
                                    if pu.mono.is_none() {
                                        ui.weak("matches the photo");
                                    }
                                });
                                ui.end_row();
                            }

                            ui.label("Scaling");
                            ui.vertical(|ui| {
                                ui.radio_value(
                                    &mut pu.scale,
                                    Scale::Fill,
                                    "Fill (crops what doesn't fit)",
                                );
                                ui.radio_value(
                                    &mut pu.scale,
                                    Scale::Fit,
                                    "Whole photo (white bands if shapes differ)",
                                );
                            });
                            ui.end_row();
                            ui.label("Orientation");
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut pu.orient, Orient::Auto, "Auto");
                                ui.selectable_value(&mut pu.orient, Orient::Portrait, "Portrait");
                                ui.selectable_value(&mut pu.orient, Orient::Landscape, "Landscape");
                            });
                            ui.end_row();
                            let borderless = pu.borderless();
                            ui.label("Margins");
                            ui.add_enabled_ui(!borderless, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut pu.margin)
                                            .range(0.0..=30.0)
                                            .speed(0.1)
                                            .suffix(" mm"),
                                    );
                                    if borderless {
                                        ui.weak("borderless paper size");
                                    }
                                });
                            });
                            ui.end_row();
                            ui.label("Copies");
                            ui.add(egui::DragValue::new(&mut pu.copies).range(1..=99));
                            ui.end_row();
                        });

                    let colour = print::colour_option(&pu.opts).map(|c| c.0);
                    let others: Vec<usize> = (0..pu.opts.len())
                        .filter(|&i| {
                            !["PageSize", "InputSlot", "MediaType"]
                                .contains(&pu.opts[i].key.as_str())
                                && Some(i) != colour
                        })
                        .collect();
                    if !others.is_empty() {
                        ui.collapsing("More printer options", |ui| {
                            egui::Grid::new("more").num_columns(2).show(ui, |ui| {
                                for i in others {
                                    ui.label(&pu.opts[i].label);
                                    option_combo(ui, &pu.opts[i], &mut pu.sel[i]);
                                    ui.end_row();
                                }
                            });
                        });
                    }
                    if let Some(e) = &pu.error {
                        ui.colored_label(Color32::LIGHT_RED, e);
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let sheets = if pu.sheet().is_some() { items.len() } else { 0 };
                        let can = !pu.busy && sheets > 0;
                        let label = if pu.busy {
                            "Printing…".to_string()
                        } else if sheets > 1 {
                            format!("{ICON_PRINT} Print {sheets} sheets")
                        } else {
                            format!("{ICON_PRINT} Print")
                        };
                        if ui.add_enabled(can, egui::Button::new(label)).clicked() {
                            submit = true;
                        }
                        if ui
                            .add_enabled(!pu.busy, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            close = true;
                        }
                        if pu.busy {
                            ui.spinner();
                            if let Some(m) = &pu.progress {
                                ui.weak(m);
                            }
                        }
                    });
                });
            });
            if ui.input(|i| i.key_pressed(Key::Escape)) && !pu.busy {
                close = true;
            }
        });
        if submit && let Some(sheet) = pu.sheet() {
            pu.busy = true;
            pu.error = None;
            let dest = pu.dests[pu.dest].clone();
            self.config.last_printer = Some(dest.clone());
            let chosen = pu
                .opts
                .iter()
                .zip(&pu.sel)
                .map(|(o, &s)| (o.key.clone(), o.values[s].clone()))
                .collect();
            self.config.print_options.insert(dest.clone(), chosen);
            self.config.save();
            let job = print::Job {
                items: pu
                    .items
                    .iter()
                    .map(|p| (p.clone(), self.edits.get(p).copied().unwrap_or_default()))
                    .collect(),
                sheet,
                dest,
                options: pu
                    .opts
                    .iter()
                    .zip(&pu.sel)
                    .map(|(o, &s)| (o.key.clone(), o.values[s].clone()))
                    .collect(),
                copies: pu.copies,
                mono: pu.is_mono(),
            };
            let (tx, ctx2) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let (tx2, ctx3) = (tx.clone(), ctx2.clone());
                let res = print::run_job(&job, move |m| {
                    let _ = tx2.send(Msg::PrintProgress(m));
                    ctx3.request_repaint();
                });
                let _ = tx.send(Msg::Printed(res));
                ctx2.request_repaint();
            });
        }
        if !close {
            self.printing = Some(pu);
            if dest_changed {
                self.print_select_dest();
            }
        }
    }

    fn quit_window(&mut self, ctx: &egui::Context) {
        let names = self.unsaved_names();
        if names.is_empty() {
            self.quit_prompt = false;
            return;
        }
        let list = match names.len() {
            1 => names[0].clone(),
            2..=4 => names.join(", "),
            n => format!("{} and {} more", names[..3].join(", "), n - 3),
        };
        let (mut quit, mut stay) = (false, false);
        egui::Modal::new(egui::Id::unique("quit")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Unsaved edits");
            ui.add_space(6.0);
            ui.label(if names.len() == 1 {
                format!("1 photo has unsaved edits: {list}.")
            } else {
                format!("{} photos have unsaved edits: {list}.", names.len())
            });
            ui.label("If you quit now, these edits are lost.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                quit = ui.button("Quit and lose the edits").clicked();
                stay = ui.button("Cancel").clicked();
            });
            stay |= ui.input(|i| i.key_pressed(Key::Escape));
        });
        if quit {
            self.quit_confirmed = true;
            self.quit_prompt = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if stay {
            self.quit_prompt = false;
        }
    }

    fn no_chooser_window(&mut self, ctx: &egui::Context) {
        egui::Modal::new(egui::Id::unique("no-chooser")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("No file chooser found");
            ui.add_space(6.0);
            ui.label(
                "glance opens photos with your desktop's own file chooser, through \
                 xdg-desktop-portal, but none answered.",
            );
            ui.add_space(4.0);
            ui.label("Install one, for example:");
            ui.code("xdg-desktop-portal-gtk");
            ui.weak(
                "(or xdg-desktop-portal-kde / -gnome on those desktops), then log out and back in.",
            );
            ui.add_space(4.0);
            ui.label("Meanwhile, drop a photo or folder onto the glance window to open it.");
            ui.add_space(8.0);
            if ui.button("OK").clicked()
                || ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter))
            {
                self.no_chooser = false;
            }
        });
    }

    fn prefs_window(&mut self, ctx: &egui::Context) {
        let mut open = self.prefs_open;
        let mut changed = false;
        egui::Window::new("Preferences")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.strong("When saving edits");
                changed |= ui
                    .radio_value(
                        &mut self.config.save_mode,
                        SaveMode::Copy,
                        "Save a copy (name-edit.jpg), keep the original",
                    )
                    .changed();
                changed |= ui
                    .radio_value(
                        &mut self.config.save_mode,
                        SaveMode::OverwriteBackup,
                        "Overwrite, keep the original in a .originals folder",
                    )
                    .changed();
                changed |= ui
                    .radio_value(
                        &mut self.config.save_mode,
                        SaveMode::Overwrite,
                        "Overwrite the original",
                    )
                    .changed();
                ui.weak("RAW, HEIC and 16-bit TIFF/PNG files are always saved as a JPEG copy.");
                if heic::available() {
                    ui.weak("HEIC / HEIF / AVIF support: on (libheif found).");
                } else {
                    ui.colored_label(
                        theme::accent(),
                        "HEIC / HEIF / AVIF support: install libheif to open these photos.",
                    );
                }
                if files::exiftool_available() {
                    ui.weak("Camera info is kept when saving (exiftool found).");
                } else {
                    ui.colored_label(
                        theme::accent(),
                        "Install exiftool to keep camera info (date, camera, GPS) when saving.",
                    );
                }
                ui.add_space(6.0);
                changed |= ui
                    .add(
                        egui::Slider::new(&mut self.config.jpeg_quality, 70..=100)
                            .text("JPEG quality"),
                    )
                    .changed();
                ui.add_space(10.0);
                ui.strong("RAW developer");
                let devs = raw::installed();
                let label = self
                    .config
                    .raw_developer
                    .clone()
                    .unwrap_or_else(|| "Ask each time".into());
                egui::ComboBox::from_id_salt("rawdev")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        changed |= ui
                            .selectable_value(&mut self.config.raw_developer, None, "Ask each time")
                            .changed();
                        for (name, _) in &devs {
                            changed |= ui
                                .selectable_value(
                                    &mut self.config.raw_developer,
                                    Some(name.clone()),
                                    name,
                                )
                                .changed();
                        }
                    });
                if devs.is_empty() {
                    ui.weak("No RAW developer found.");
                }
                ui.add_space(10.0);
                changed |= ui
                    .checkbox(
                        &mut self.config.thirds,
                        "Show rule-of-thirds guides when editing",
                    )
                    .changed();
                ui.add_space(10.0);
                ui.weak(format!("glance {}", env!("CARGO_PKG_VERSION")));
            });
        self.prefs_open = open;
        if changed {
            self.config.save();
        }
    }

    fn raw_window(&mut self, ctx: &egui::Context) {
        let Some(raw_path) = self.raw_prompt.clone() else {
            return;
        };
        let devs = raw::installed();
        let mut close = false;
        let mut launch = None;
        egui::Modal::new(egui::Id::unique("raw")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Develop RAW");
            ui.label(files::file_name(&raw_path));
            ui.add_space(8.0);
            if devs.is_empty() {
                ui.label("No RAW developer is installed. Good options:");
                for (name, how) in raw::suggestions() {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(*name);
                        ui.monospace(*how);
                    });
                }
            } else {
                ui.label("Open it in:");
                for (name, exe) in &devs {
                    if ui
                        .add_sized([400.0, 30.0], egui::Button::new(name.as_str()))
                        .clicked()
                    {
                        launch = Some((name.clone(), exe.clone()));
                    }
                }
                ui.checkbox(
                    &mut self.raw_remember,
                    "Always use this app (change in Preferences)",
                );
            }
            ui.add_space(6.0);
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
        });
        if let Some((name, exe)) = launch {
            if self.raw_remember {
                self.config.raw_developer = Some(name.clone());
                self.config.save();
            }
            match raw::launch(&exe, &raw_path) {
                Ok(()) => self.set_status(format!("Opening in {name}…")),
                Err(e) => self.set_status(format!("Could not start {name}: {e}")),
            }
            close = true;
        }
        if close {
            self.raw_prompt = None;
        }
    }
}

fn dest_label(d: &str) -> String {
    match d.split_once('/') {
        Some((printer, preset)) => format!("{preset}   ({printer})"),
        None => d.replace('_', " "),
    }
}

fn option_combo(ui: &mut egui::Ui, o: &PpdOption, sel: &mut usize) {
    egui::ComboBox::from_id_salt(&o.key)
        .width(330.0)
        .selected_text(print::value_label(&o.key, &o.values[*sel]))
        .show_ui(ui, |ui| {
            for (i, v) in o.values.iter().enumerate() {
                ui.selectable_value(sel, i, print::value_label(&o.key, v));
            }
        });
}

/// Coloured ink level bars, like the printer's own display.
fn ink_bars(ui: &mut egui::Ui, ink: Option<&[(String, i32, [u8; 3])]>) {
    match ink {
        None => {
            ui.weak("Reading ink levels…");
        }
        Some([]) => {
            ui.weak("No ink information from this printer yet.");
        }
        Some(levels) => {
            ui.horizontal(|ui| {
                ui.weak(ICON_DROP);
                for (name, level, c) in levels {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(14.0, 30.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 2.0, Color32::from_gray(50));
                    let h = r.height() * (*level as f32 / 100.0).clamp(0.0, 1.0);
                    let col = if *c == [0, 0, 0] {
                        Color32::from_gray(15)
                    } else {
                        Color32::from_rgb(c[0], c[1], c[2])
                    };
                    p.rect_filled(
                        Rect::from_min_max(Pos2::new(r.min.x, r.max.y - h), r.max),
                        2.0,
                        col,
                    );
                    p.rect_stroke(
                        r,
                        2.0,
                        Stroke::new(
                            1.0,
                            if *level <= 15 {
                                Color32::from_rgb(255, 120, 60)
                            } else {
                                Color32::from_gray(90)
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    resp.on_hover_text(format!("{name}: {level}%"));
                }
                if let Some((name, level, _)) = levels.iter().min_by_key(|l| l.1) {
                    let txt = format!("lowest: {name} {level}%");
                    if *level <= 15 {
                        ui.colored_label(Color32::from_rgb(255, 150, 80), txt)
                    } else {
                        ui.weak(txt)
                    };
                }
            });
        }
    }
}

/// Draw the current preview sheet; returns the number of sheets.
fn draw_print_preview(ui: &egui::Ui, rect: Rect, pu: &PrintUi, items: &[PreviewItem]) -> usize {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, Color32::from_gray(40));
    let Some(sheet) = pu.sheet() else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            if pu.loading {
                "Reading printer options…"
            } else if pu.dests.is_empty() {
                "No printer"
            } else {
                "No paper size to preview"
            },
            FontId::proportional(14.0),
            Color32::GRAY,
        );
        return 0;
    };
    if items.is_empty() {
        return 0;
    }
    // One photo per sheet.
    let ii = pu.page.min(items.len() - 1);
    let (w, h) = items[ii].1.unwrap_or((3.0, 2.0));
    let placed = [(
        ii,
        print::place_in(w, h, print::area(&sheet), sheet.scale, sheet.orient),
    )];
    // Show the sheet the way the photo reads.
    let turned = placed[0].1.rotate;
    let (pw, ph) = sheet.paper;
    let (vw, vh) = if turned { (ph, pw) } else { (pw, ph) };
    let s = (rect.width() - 30.0) / vw.max(vh);
    let origin = rect.center() - Vec2::new(vw, vh) * s / 2.0 - Vec2::new(0.0, 8.0);
    let tx = |x: f32, y: f32| -> Pos2 {
        let (x, y) = if turned { (y, pw - x) } else { (x, y) };
        origin + Vec2::new(x, y) * s
    };
    let mm_rect = |r: [f32; 4]| Rect::from_two_pos(tx(r[0], r[1]), tx(r[0] + r[2], r[1] + r[3]));
    let page_r = mm_rect([0.0, 0.0, pw, ph]);
    painter.rect_filled(
        page_r.translate(Vec2::splat(3.0)),
        0.0,
        Color32::from_black_alpha(120),
    );
    painter.rect_filled(page_r, 0.0, Color32::WHITE);
    if sheet.margin > 0.0 {
        let m = sheet.margin;
        painter.rect_stroke(
            mm_rect([m, m, pw - 2.0 * m, ph - 2.0 * m]),
            0.0,
            Stroke::new(0.5, Color32::from_rgba_unmultiplied(0, 120, 255, 90)),
            egui::StrokeKind::Inside,
        );
    }
    let mut min_dpi = f32::MAX;
    for (ii, pl) in &placed {
        let [dx, dy, dw, dh] = pl.dest;
        let corners = [(dx, dy), (dx + dw, dy), (dx + dw, dy + dh), (dx, dy + dh)];
        let [sx, sy, sw, sh] = pl.src;
        let uvs = [(sx, sy), (sx + sw, sy), (sx + sw, sy + sh), (sx, sy + sh)].map(|(u, v)| {
            // Undo the 90° clockwise turn to find the spot in the original texture.
            if pl.rotate {
                Pos2::new(v, 1.0 - u)
            } else {
                Pos2::new(u, v)
            }
        });
        match &items[*ii].2 {
            Some(t) => {
                let mut mesh = egui::Mesh::with_texture(t.id());
                for (c, uv) in corners.iter().zip(uvs) {
                    mesh.vertices.push(egui::epaint::Vertex {
                        pos: tx(c.0, c.1),
                        uv,
                        color: Color32::WHITE,
                    });
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                painter.add(egui::Shape::mesh(mesh));
            }
            None => {
                painter.rect_filled(mm_rect(pl.dest), 0.0, Color32::from_gray(200));
            }
        }
        if let Some((w, h)) = items[*ii].1 {
            let src_w = if pl.rotate { h } else { w };
            min_dpi = min_dpi.min(src_w * sw / (dw / 25.4));
        }
    }
    let first = placed[0].1.dest;
    let (cw, chh) = if turned {
        (first[3], first[2])
    } else {
        (first[2], first[3])
    };
    let mut info = format!("{:.1} × {:.1} cm", cw / 10.0, chh / 10.0);
    let col = if min_dpi < 180.0 {
        Color32::from_rgb(255, 170, 60)
    } else {
        Color32::LIGHT_GRAY
    };
    if min_dpi < f32::MAX {
        info.push_str(&format!(" · {:.0} dpi", min_dpi));
    }
    painter.text(
        rect.center_bottom() - Vec2::new(0.0, 4.0),
        Align2::CENTER_BOTTOM,
        info,
        FontId::proportional(13.0),
        col,
    );
    items.len()
}

impl PrintUi {
    fn apply_options(&mut self, dest: &str, opts: Vec<PpdOption>, state: String, config: &Config) {
        self.opts = opts;
        self.sel = self.opts.iter().map(|o| o.default).collect();
        // Use what was chosen last time with this printer/preset.
        if let Some(saved) = config.print_options.get(dest) {
            for (o, sel) in self.opts.iter().zip(self.sel.iter_mut()) {
                if let Some(i) = saved
                    .get(&o.key)
                    .and_then(|v| o.values.iter().position(|x| x == v))
                {
                    *sel = i;
                }
            }
        }
        self.state = state;
        self.loading = false;
    }

    fn is_mono(&self) -> bool {
        self.mono.unwrap_or(self.photos_bw)
    }

    /// Set the printer's colour option to the colour or black & white choice.
    fn sync_colour(&mut self) {
        if let Some((i, colour, mono)) = print::colour_option(&self.opts) {
            self.sel[i] = if self.is_mono() { mono } else { colour };
        }
    }

    /// Why nothing can be printed, in words a user can act on.
    fn problem(&self) -> Option<String> {
        if self.loading {
            return None;
        }
        if self.dests.is_empty() {
            return Some(
                "No printers found. glance prints through CUPS: check that it is installed \
                 and running, and that a printer is added (http://localhost:631)."
                    .into(),
            );
        }
        let Some(key) = self.page_key() else {
            return Some(
                "glance couldn't read this printer's paper sizes from CUPS. Check that the \
                 printer is set up with a driver (http://localhost:631)."
                    .into(),
            );
        };
        if print::paper_mm(key).is_none() {
            return Some(format!(
                "glance doesn't know the paper size \"{key}\" yet. Pick another, and please \
                 report it: github.com/Hermantino/glance/issues"
            ));
        }
        None
    }

    fn page_key(&self) -> Option<&str> {
        let i = self.opts.iter().position(|o| o.key == "PageSize")?;
        Some(self.opts[i].values[self.sel[i]].as_str())
    }

    fn borderless(&self) -> bool {
        self.page_key()
            .and_then(print::paper_mm)
            .map(|p| p.2)
            .unwrap_or(false)
    }

    /// Paper (portrait mm) and effective margin.
    fn paper(&self) -> Option<((f32, f32), f32)> {
        let (w, h, borderless) = print::paper_mm(self.page_key()?)?;
        Some((
            (w.min(h), w.max(h)),
            if borderless { 0.0 } else { self.margin },
        ))
    }

    fn sheet(&self) -> Option<Sheet> {
        let (paper, margin) = self.paper()?;
        Some(Sheet {
            paper,
            margin,
            scale: self.scale,
            orient: self.orient,
        })
    }
}

impl EditState {
    fn snap(&self) -> Snap {
        Snap {
            params: self.params,
            crop: self.crop,
            ratio: self.ratio,
            ratio_portrait: self.ratio_portrait,
            crop_auto: self.crop_auto,
        }
    }

    fn restore(&mut self, s: Snap) {
        self.params = s.params;
        self.crop = s.crop;
        self.ratio = s.ratio;
        self.ratio_portrait = s.ratio_portrait;
        self.crop_auto = s.crop_auto;
        self.drag = None;
    }

    fn undo(&mut self) {
        if let Some(s) = self.history.undo(self.snap()) {
            self.restore(s);
        }
    }

    fn redo(&mut self) {
        if let Some(s) = self.history.redo(self.snap()) {
            self.restore(s);
        }
    }

    fn geo(&self) -> Geo {
        let (cw, ch) = edit::canvas_size(
            self.base.width() as f32,
            self.base.height() as f32,
            self.params.quarter,
        );
        Geo {
            cw,
            ch,
            angle: self.params.angle.to_radians(),
        }
    }

    fn aspect(&self) -> Option<f32> {
        let r = RATIOS[self.ratio].1;
        let g = self.geo();
        if r == 0.0 {
            None
        } else if r < 0.0 {
            let (w, h) = (self.base.width() as f32, self.base.height() as f32);
            let (cw, ch) = if g.cw >= g.ch {
                (w.max(h), w.min(h))
            } else {
                (w.min(h), w.max(h))
            };
            Some(cw / ch)
        } else if self.ratio_portrait {
            Some(r)
        } else {
            Some(1.0 / r)
        }
    }

    fn committed_params(&self) -> EditParams {
        let mut p = self.params;
        let g = self.geo();
        let [x, y, w, h] = self.crop;
        let full = p.angle == 0.0
            && x.abs() < 0.5
            && y.abs() < 0.5
            && (w - g.cw).abs() < 0.5
            && (h - g.ch).abs() < 0.5;
        p.crop = if full {
            None
        } else {
            Some([x / g.cw, y / g.ch, w / g.cw, h / g.ch])
        };
        p
    }

    /// Re-fit the crop after the rotation or ratio changed.
    fn refit(&mut self, reset: bool) {
        let g = self.geo();
        let aspect = self.aspect().unwrap_or(if reset || self.crop_auto {
            g.cw / g.ch
        } else {
            self.crop[2] / self.crop[3]
        });
        if reset || self.crop_auto {
            self.crop = if self.params.angle == 0.0 && self.aspect().is_none() {
                [0.0, 0.0, g.cw, g.ch]
            } else {
                g.max_rect(aspect)
            };
        } else {
            self.crop = g.fit_rect(self.crop);
        }
    }

    fn refresh_tone(&mut self, ctx: &egui::Context) {
        let want = (self.params.exposure, self.params.gamma);
        if want == self.tone_shown {
            return;
        }
        let mut img = self.base.clone();
        if !self.params.tone_is_identity() {
            edit::apply_lut(&mut img, &edit::lut(want.0, want.1));
        }
        let ci = egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        );
        self.tex.set(ci, TEX);
        self.tone_shown = want;
        ctx.request_repaint();
    }

    fn tools(&mut self, ui: &mut egui::Ui, thirds: &mut bool) -> Option<&'static str> {
        let mut action = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.history.can_undo(),
                    egui::Button::new(format!("{ICON_UNDO} Undo")),
                )
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(
                    self.history.can_redo(),
                    egui::Button::new(format!("{ICON_REDO} Redo")),
                )
                .on_hover_text("Ctrl+Shift+Z or Ctrl+Y")
                .clicked()
            {
                self.redo();
            }
        });
        ui.add_space(6.0);
        ui.heading("Crop");
        let old_ratio = (self.ratio, self.ratio_portrait);
        egui::ComboBox::from_id_salt("ratio")
            .width(270.0)
            .selected_text(RATIOS[self.ratio].0)
            .show_ui(ui, |ui| {
                for (i, (name, _)) in RATIOS.iter().enumerate() {
                    ui.selectable_value(&mut self.ratio, i, *name);
                }
            });
        if RATIOS[self.ratio].1 > 0.0 && RATIOS[self.ratio].1 != 1.0 {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.ratio_portrait, true, "Portrait");
                ui.selectable_value(&mut self.ratio_portrait, false, "Landscape");
            });
        }
        if (self.ratio, self.ratio_portrait) != old_ratio && self.aspect().is_some() {
            self.crop_auto = true;
            self.refit(false);
        }
        if ui.button("Reset crop").clicked() {
            self.ratio = 0;
            self.crop_auto = true;
            self.refit(true);
        }
        ui.checkbox(thirds, "Rule-of-thirds guides");

        ui.add_space(12.0);
        ui.heading("Rotate");
        let old_angle = self.params.angle;
        let old_q = self.params.quarter;
        ui.add(
            egui::Slider::new(&mut self.params.angle, -45.0..=45.0)
                .step_by(0.1)
                .fixed_decimals(1)
                .suffix("°"),
        );
        ui.horizontal(|ui| {
            if ui.button("−0.1°").clicked() {
                self.params.angle = (self.params.angle - 0.1).max(-45.0);
            }
            if ui.button("+0.1°").clicked() {
                self.params.angle = (self.params.angle + 0.1).min(45.0);
            }
            if ui.button("Level").on_hover_text("Back to 0°").clicked() {
                self.params.angle = 0.0;
            }
        });
        ui.horizontal(|ui| {
            if ui.button(format!("{ICON_CCW} 90°")).clicked() {
                self.params.quarter = (self.params.quarter + 3) % 4;
            }
            if ui.button(format!("{ICON_CW} 90°")).clicked() {
                self.params.quarter = (self.params.quarter + 1) % 4;
            }
        });
        if self.params.quarter != old_q {
            self.ratio_portrait = !self.ratio_portrait;
            self.crop_auto = true;
            self.refit(true);
        } else if self.params.angle != old_angle {
            self.refit(false);
        }

        ui.add_space(12.0);
        ui.heading("Light");
        ui.label("Exposure (EV)");
        ui.add(
            egui::Slider::new(&mut self.params.exposure, -3.0..=3.0)
                .step_by(0.05)
                .fixed_decimals(2),
        );
        ui.label("Gamma (midtones)");
        ui.add(
            egui::Slider::new(&mut self.params.gamma, 0.4..=2.5)
                .step_by(0.01)
                .logarithmic(true)
                .fixed_decimals(2),
        );
        if ui.button("Reset light").clicked() {
            self.params.exposure = 0.0;
            self.params.gamma = 1.0;
        }

        ui.add_space(16.0);
        ui.separator();
        let cmp = ui.add(
            egui::Button::new(format!("{ICON_EYE} Hold to compare")).sense(Sense::click_and_drag()),
        );
        self.before = cmp.is_pointer_button_down_on() || self.hold_before;
        cmp.on_hover_text("Shows the original while held (or hold B)");
        ui.add_space(4.0);
        if ui.button("Reset all").clicked() {
            self.params = EditParams::default();
            self.ratio = 0;
            self.crop_auto = true;
            self.refit(true);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(format!("{ICON_CHECK} Done")).min_size(Vec2::new(90.0, 28.0)),
                )
                .on_hover_text("Keep edits (Enter)")
                .clicked()
            {
                action = Some("done");
            }
            if ui
                .add(egui::Button::new("Cancel").min_size(Vec2::new(90.0, 28.0)))
                .on_hover_text("Discard changes (Esc)")
                .clicked()
            {
                action = Some("cancel");
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new(format!("{ICON_SAVE} Save")).min_size(Vec2::new(90.0, 28.0)))
                .clicked()
            {
                action = Some("save");
            }
            if ui
                .add(
                    egui::Button::new(format!("{ICON_PRINT} Print…"))
                        .min_size(Vec2::new(90.0, 28.0)),
                )
                .clicked()
            {
                action = Some("print");
            }
        });
        action
    }

    fn canvas(&mut self, ui: &mut egui::Ui, thirds: bool) {
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::image_bg());
        if self.before || ui.input(|i| i.key_down(Key::B)) && !ui.ctx().egui_wants_keyboard_input()
        {
            // The untouched original, for comparison.
            let view = rect.shrink(44.0);
            let sz = Vec2::new(self.base.width() as f32, self.base.height() as f32);
            let k = (view.width() / sz.x).min(view.height() / sz.y);
            painter.image(
                self.orig_tex.id(),
                Rect::from_center_size(view.center(), sz * k),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            let r = Rect::from_min_size(rect.min + Vec2::new(12.0, 12.0), Vec2::new(96.0, 26.0));
            painter.rect_filled(r, 13.0, Color32::from_black_alpha(180));
            painter.text(
                r.center(),
                Align2::CENTER_CENTER,
                format!("{ICON_EYE} Before"),
                FontId::proportional(13.0),
                theme::accent(),
            );
            ui.ctx().request_repaint();
            return;
        }
        let g = self.geo();
        let view = rect.shrink(44.0);
        let s = (view.width() / g.cw).min(view.height() / g.ch);
        let origin = view.center() - Vec2::new(g.cw, g.ch) * s / 2.0;
        let to_screen = |x: f32, y: f32| origin + Vec2::new(x, y) * s;
        let to_canvas = |p: Pos2| ((p - origin) / s).to_pos2();

        // The image, turned by quarter turns + free angle about the canvas centre.
        let (bw, bh) = (self.base.width() as f32 * s, self.base.height() as f32 * s);
        let center = to_screen(g.cw / 2.0, g.ch / 2.0);
        let mut mesh = egui::Mesh::with_texture(self.tex.id());
        mesh.add_rect_with_uv(
            Rect::from_center_size(center, Vec2::new(bw, bh)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        mesh.rotate(
            egui::emath::Rot2::from_angle(self.params.total_rotation()),
            center,
        );
        painter.add(egui::Shape::mesh(mesh));

        // Darken everything outside the crop.
        let [cx, cy, cw, ch] = self.crop;
        let c = Rect::from_min_max(to_screen(cx, cy), to_screen(cx + cw, cy + ch));
        let shade = Color32::from_black_alpha(170);
        painter.rect_filled(
            Rect::from_min_max(rect.min, Pos2::new(rect.max.x, c.min.y)),
            0.0,
            shade,
        );
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(rect.min.x, c.max.y), rect.max),
            0.0,
            shade,
        );
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(rect.min.x, c.min.y), Pos2::new(c.min.x, c.max.y)),
            0.0,
            shade,
        );
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(c.max.x, c.min.y), Pos2::new(rect.max.x, c.max.y)),
            0.0,
            shade,
        );
        painter.rect_stroke(
            c,
            0.0,
            Stroke::new(1.5, Color32::WHITE),
            egui::StrokeKind::Middle,
        );
        if thirds {
            let st = Stroke::new(1.0, Color32::from_white_alpha(140));
            for k in 1..3 {
                let fx = c.min.x + c.width() * k as f32 / 3.0;
                let fy = c.min.y + c.height() * k as f32 / 3.0;
                painter.line_segment([Pos2::new(fx, c.min.y), Pos2::new(fx, c.max.y)], st);
                painter.line_segment([Pos2::new(c.min.x, fy), Pos2::new(c.max.x, fy)], st);
            }
        }
        let rotating = matches!(self.drag, Some((Handle::Rotate, ..)));
        if rotating {
            // A finer grid helps line up horizons and verticals.
            let st = Stroke::new(1.0, Color32::from_white_alpha(70));
            for k in 1..8 {
                let fx = c.min.x + c.width() * k as f32 / 8.0;
                let fy = c.min.y + c.height() * k as f32 / 8.0;
                painter.line_segment([Pos2::new(fx, c.min.y), Pos2::new(fx, c.max.y)], st);
                painter.line_segment([Pos2::new(c.min.x, fy), Pos2::new(c.max.x, fy)], st);
            }
            painter.text(
                c.center(),
                Align2::CENTER_CENTER,
                format!("{:+.1}°", self.params.angle),
                FontId::proportional(22.0),
                Color32::WHITE,
            );
        }
        for p in [
            c.left_top(),
            c.right_top(),
            c.left_bottom(),
            c.right_bottom(),
        ] {
            painter.rect_filled(
                Rect::from_center_size(p, Vec2::splat(10.0)),
                1.0,
                Color32::WHITE,
            );
        }
        // Rotation knobs just outside each corner.
        let knobs: Vec<Pos2> = [
            c.left_top(),
            c.right_top(),
            c.left_bottom(),
            c.right_bottom(),
        ]
        .iter()
        .map(|&p| p + (p - c.center()).normalized() * 26.0)
        .collect();
        for &k in &knobs {
            painter.circle(
                k,
                10.0,
                Color32::from_black_alpha(160),
                Stroke::new(1.0, Color32::from_white_alpha(200)),
            );
            painter.text(
                k,
                Align2::CENTER_CENTER,
                ICON_ROTATE,
                FontId::proportional(13.0),
                Color32::WHITE,
            );
        }
        // Crop size in full-resolution pixels.
        let (fw, _) = edit::canvas_size(self.full.0, self.full.1, self.params.quarter);
        let k = fw / g.cw;
        let full_crop =
            cx.abs() < 0.5 && cy.abs() < 0.5 && (cw - g.cw).abs() < 0.5 && (ch - g.ch).abs() < 0.5;
        let [px, py] = if full_crop {
            let (a, b) = edit::canvas_size(self.full.0, self.full.1, self.params.quarter);
            [a, b]
        } else {
            [(cw * k).round(), (ch * k).round()]
        };
        painter.text(
            c.center_bottom() + Vec2::new(0.0, 6.0),
            Align2::CENTER_TOP,
            format!("{px:.0} × {py:.0}"),
            FontId::proportional(12.0),
            Color32::LIGHT_GRAY,
        );

        // Interaction
        let hit = |p: Pos2| -> Option<Handle> {
            let r = 12.0;
            if knobs.iter().any(|k| k.distance(p) < 14.0) {
                return Some(Handle::Rotate);
            }
            let near = |a: f32, b: f32| (a - b).abs() < r;
            let free = self.aspect().is_none();
            let (l, rr, t, b) = (
                near(p.x, c.min.x),
                near(p.x, c.max.x),
                near(p.y, c.min.y),
                near(p.y, c.max.y),
            );
            let inx = p.x > c.min.x - r && p.x < c.max.x + r;
            let iny = p.y > c.min.y - r && p.y < c.max.y + r;
            Some(match (l, rr, t, b) {
                (true, _, true, _) => Handle::NW,
                (_, true, true, _) => Handle::NE,
                (true, _, _, true) => Handle::SW,
                (_, true, _, true) => Handle::SE,
                (true, _, _, _) if free && iny => Handle::W,
                (_, true, _, _) if free && iny => Handle::E,
                (_, _, true, _) if free && inx => Handle::N,
                (_, _, _, true) if free && inx => Handle::S,
                _ if c.contains(p) => Handle::Move,
                _ if rect.contains(p) => Handle::Rotate,
                _ => return None,
            })
        };
        if let Some(p) = resp.hover_pos()
            && let Some(h) = self.drag.map(|d| d.0).or_else(|| hit(p))
        {
            ui.ctx().set_cursor_icon(match h {
                Handle::Move => CursorIcon::Grab,
                Handle::N | Handle::S => CursorIcon::ResizeVertical,
                Handle::E | Handle::W => CursorIcon::ResizeHorizontal,
                Handle::NW | Handle::SE => CursorIcon::ResizeNwSe,
                Handle::NE | Handle::SW => CursorIcon::ResizeNeSw,
                Handle::Rotate => CursorIcon::Alias,
            });
        }
        if resp.drag_started()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.drag = hit(p).map(|h| (h, self.crop, to_canvas(p), self.params.angle));
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        if let (Some((h, start, p0, a0)), Some(p)) = (self.drag, resp.interact_pointer_pos()) {
            if h == Handle::Rotate {
                // Angle swept around the image centre; hold Shift for fine control.
                let v0 = to_screen(p0.x, p0.y) - center;
                let v1 = p - center;
                if v0.length() > 8.0 && v1.length() > 8.0 {
                    let mut delta = (v1.y.atan2(v1.x) - v0.y.atan2(v0.x)).to_degrees();
                    if delta > 180.0 {
                        delta -= 360.0
                    }
                    if delta < -180.0 {
                        delta += 360.0
                    }
                    if ui.input(|i| i.modifiers.shift) {
                        delta *= 0.2;
                    }
                    let a = ((a0 + delta) * 10.0).round() / 10.0;
                    let a = a.clamp(-45.0, 45.0);
                    if a != self.params.angle {
                        self.params.angle = a;
                        self.refit(false);
                    }
                }
            } else {
                let d = to_canvas(p) - p0;
                let target = self.drag_target(h, start, d);
                self.apply_crop(target);
            }
        }
    }

    fn drag_target(&self, h: Handle, s: [f32; 4], d: Vec2) -> [f32; 4] {
        let [x, y, w, hh] = s;
        let min = 24.0;
        if h == Handle::Move {
            return [x + d.x, y + d.y, w, hh];
        }
        // Edges/corners: move the dragged sides, keep the opposite ones.
        let (mut l, mut t, mut r, mut b) = (x, y, x + w, y + hh);
        match h {
            Handle::W | Handle::NW | Handle::SW => l = (l + d.x).min(r - min),
            Handle::E | Handle::NE | Handle::SE => r = (r + d.x).max(l + min),
            _ => {}
        }
        match h {
            Handle::N | Handle::NW | Handle::NE => t = (t + d.y).min(b - min),
            Handle::S | Handle::SW | Handle::SE => b = (b + d.y).max(t + min),
            _ => {}
        }
        if let Some(a) = self.aspect() {
            let (mut nw, mut nh) = (r - l, b - t);
            if nw / nh > a {
                nw = nh * a
            } else {
                nh = nw / a
            }
            // Anchor at the opposite corner.
            match h {
                Handle::NW => {
                    l = r - nw;
                    t = b - nh;
                }
                Handle::NE => {
                    r = l + nw;
                    t = b - nh;
                }
                Handle::SW => {
                    l = r - nw;
                    b = t + nh;
                }
                _ => {
                    r = l + nw;
                    b = t + nh;
                }
            }
        }
        [l, t, r - l, b - t]
    }

    /// Move the crop toward `target`, as far as it can go while staying on the image.
    fn apply_crop(&mut self, target: [f32; 4]) {
        let g = self.geo();
        self.crop_auto = false;
        if g.rect_inside(target) {
            self.crop = target;
            return;
        }
        let cur = self.crop;
        let lerp =
            |t: f32| -> [f32; 4] { std::array::from_fn(|i| cur[i] + (target[i] - cur[i]) * t) };
        // For a move, slide along each axis separately so it glides along edges.
        if (target[2] - cur[2]).abs() < 1e-3 && (target[3] - cur[3]).abs() < 1e-3 {
            for cand in [
                [target[0], cur[1], cur[2], cur[3]],
                [cur[0], target[1], cur[2], cur[3]],
            ] {
                if g.rect_inside(cand) {
                    self.crop = cand;
                    return;
                }
            }
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..16 {
            let m = (lo + hi) / 2.0;
            if g.rect_inside(lerp(m)) {
                lo = m
            } else {
                hi = m
            }
        }
        self.crop = lerp(lo);
    }
}

/// Photos with edits that are neither saved over the photo nor saved as a copy.
fn unsaved_edits<'a>(
    edits: &'a HashMap<PathBuf, EditParams>,
    saved: &HashMap<PathBuf, EditParams>,
) -> Vec<&'a PathBuf> {
    edits
        .iter()
        .filter(|(p, e)| saved.get(*p) != Some(e))
        .map(|(p, _)| p)
        .collect()
}

/// Where the photo that was on screen is in a fresh listing of its folder:
/// its new place, or, if it's gone, the photo that took its place.
fn position_after_reload(list: &[PathBuf], shown: Option<&Path>, old_idx: usize) -> usize {
    shown
        .and_then(|p| list.iter().position(|f| f == p))
        .unwrap_or_else(|| old_idx.min(list.len().saturating_sub(1)))
}

fn resolve_start(start: Option<PathBuf>) -> (PathBuf, Vec<PathBuf>, usize) {
    let start = start.map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    match start {
        Some(p) if p.is_file() => {
            let dir = p
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let mut list = files::list_dir(&dir);
            let idx = match list.iter().position(|f| *f == p) {
                Some(i) => i,
                None => {
                    list.insert(0, p);
                    0
                }
            };
            (dir, list, idx)
        }
        Some(d) if d.is_dir() => {
            let list = files::list_dir(&d);
            (d, list, 0)
        }
        _ => {
            let d = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let list = files::list_dir(&d);
            (d, list, 0)
        }
    }
}

#[cfg(feature = "demo")]
impl App {
    /// A timed tour of the main features, for recording the README demo.
    fn demo_step(&mut self, ctx: &egui::Context) {
        // GLANCE_DEMO=zoom / zoomedit: jump to 100% after a second (zoomedit edits the
        // photo first), to check full-resolution loading.
        let mode = std::env::var("GLANCE_DEMO").unwrap_or_default();
        // GLANCE_DEMO=browse (or browse-info, with the details panel open): step
        // through the folder like a person pressing the arrow keys, and print how
        // long each photo took to appear.
        if mode == "browse" || mode == "browse-info" {
            self.info_open |= mode == "browse-info";
            ctx.request_repaint();
            let ready = self.current_entry().is_some();
            if let Some(last) = self.browse_log.last_mut()
                && last.1.is_none()
                && ready
            {
                last.1 = Some(last.0.elapsed().as_secs_f32());
            }
            // (direction, seconds to wait after the previous step)
            let plan: Vec<(isize, f32)> = std::iter::repeat_n((1, 0.8), 12)
                .chain(std::iter::repeat_n((-1, 0.8), 6))
                .chain(std::iter::repeat_n((1, 0.3), 12))
                .chain(std::iter::repeat_n((1, 1.5), 4))
                .collect();
            let i = self.browse_log.len();
            let since = self
                .browse_log
                .last()
                .map_or(self.demo.0.elapsed().as_secs_f32() - 2.0, |l| {
                    l.0.elapsed().as_secs_f32()
                });
            if i < plan.len() {
                if since >= plan[i].1 && (i > 0 || ready) {
                    let n = self.files.len();
                    let next = (self.idx as isize + plan[i].0).rem_euclid(n as isize) as usize;
                    self.browse_log.push((Instant::now(), None));
                    self.go(next);
                }
            } else if since > 3.0 {
                for (k, (_, t)) in self.browse_log.iter().enumerate() {
                    let pace = if plan[k].0 < 0 { "back" } else { "fwd " };
                    eprintln!(
                        "step {:2} {pace} every {:.1}s: {}",
                        k + 1,
                        plan[k].1,
                        t.map_or("not shown before the next step".into(), |t| format!(
                            "{:.2} s",
                            t
                        ))
                    );
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        // GLANCE_DEMO=show:<screen>: open one screen and stay there, for
        // screenshots and checking dialogs (info, edit, print, prefs, queue, quit).
        if let Some(what) = mode.strip_prefix("show:") {
            let t = self.demo.0.elapsed().as_secs_f32();
            if self.demo.1 == 0 && t > 0.8 && self.current_entry().is_some() {
                match what {
                    "info" => self.info_open = true,
                    "prefs" => self.prefs_open = true,
                    "queue" => {
                        self.toggle_queue();
                        self.queue_open = true;
                        self.info_open = false;
                    }
                    "edit" => {
                        self.start_edit();
                        if let Some(st) = self.editing.as_mut() {
                            st.params.angle = 1.5;
                            st.params.exposure = 0.3;
                            st.ratio = 3;
                            st.ratio_portrait = false;
                            st.crop_auto = true;
                            st.refit(false);
                        }
                    }
                    "print" => {
                        if let Some(p) = self.current().cloned() {
                            self.open_print(vec![p]);
                        }
                    }
                    // Quit with an unsaved edit: glance asks first.
                    "quit" => {
                        if let Some(p) = self.current().cloned() {
                            let e = EditParams {
                                exposure: 0.3,
                                ..Default::default()
                            };
                            self.edits.insert(p.clone(), e);
                            self.render_edited(p);
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    _ => {}
                }
                self.demo.1 = 1;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        if mode == "zoom" || mode == "zoomedit" {
            let t = self.demo.0.elapsed().as_secs_f32();
            if mode == "zoomedit" && self.demo.1 == 0 && t > 0.6 && self.current_entry().is_some() {
                if let Some(path) = self.current().cloned() {
                    let p = EditParams {
                        exposure: 0.6,
                        crop: Some([0.2, 0.2, 0.6, 0.6]),
                        ..Default::default()
                    };
                    self.edits.insert(path.clone(), p);
                    self.render_edited(path);
                }
                self.demo.1 = 1;
            }
            if self.demo.1 <= 1 && t > 1.5 {
                self.zoom_request = Some(100.0);
                self.demo.1 = 2;
            }
            ctx.request_repaint();
            return;
        }
        // (time in seconds, event)
        const EVENTS: &[f32] = &[
            2.0, 3.2, 4.4, 5.6, 7.4, 8.0, 9.0, 10.0, 14.6, 15.8, 16.6, 18.2, 20.0, 23.0, 23.8,
        ];
        ctx.request_repaint();
        let t = self.demo.0.elapsed().as_secs_f32();
        let ease = |a: f32, b: f32| ((t - a) / (b - a)).clamp(0.0, 1.0);
        // Continuous moves while editing: level the horizon, then brighten.
        if let Some(st) = self.editing.as_mut() {
            if (10.4..=12.8).contains(&t) {
                // Swing the rotation out and back to level, with the alignment grid showing.
                let k = ease(10.4, 12.4);
                st.params.angle = (2.0 * (std::f32::consts::PI * k).sin() * 10.0).round() / 10.0;
                st.drag =
                    (k < 1.0).then_some((Handle::Rotate, st.crop, Pos2::ZERO, st.params.angle));
                st.refit(false);
            }
            if (12.8..=14.4).contains(&t) {
                let k = ease(12.8, 14.2);
                st.params.exposure = (0.45 * k * 20.0).round() / 20.0;
                st.params.gamma = 1.0 + 0.08 * k;
            }
        }
        let i = self.demo.1;
        if i >= EVENTS.len() || t < EVENTS[i] {
            return;
        }
        let n = self.files.len().max(1);
        match i {
            0 | 1 => self.go((self.idx + 1) % n),
            2 => self.go((self.idx + n - 1) % n),
            3 => self.info_open = true,
            4 => self.info_open = false,
            5 => self.toggle_queue(),
            6 => self.start_edit(),
            7 => {
                // Crop to 10x15 (2:3), landscape.
                if let Some(st) = self.editing.as_mut() {
                    st.ratio = 3;
                    st.ratio_portrait = false;
                    st.crop_auto = true;
                    st.refit(false);
                }
            }
            8 => {
                if let Some(st) = self.editing.as_mut() {
                    st.hold_before = true;
                }
            }
            9 => {
                if let Some(st) = self.editing.as_mut() {
                    st.hold_before = false;
                }
            }
            10 => {
                self.commit_edit();
            }
            11 => {
                if let Some(p) = self.current().cloned() {
                    self.open_print(vec![p]);
                }
            }
            12 => {
                // Switch to black & white: the preview turns grey.
                if let Some(pu) = self.printing.as_mut() {
                    pu.mono = Some(true);
                    pu.sync_colour();
                }
            }
            13 => self.printing = None,
            _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
        self.demo.1 += 1;
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Runs even while the window is hidden or minimised (when `ui` doesn't),
        // so no close slips past.

        // Back in glance (say, after exporting from darktable): pick up new
        // photos. Watched as an event: while glance's window is hidden, it may
        // not run at all, so it can't count on seeing itself lose focus.
        let refocused = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(true)))
        });
        if refocused && self.started.elapsed() > Duration::from_secs(1) {
            self.reload_dir_in_background();
        }

        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let printing = self.printing.as_ref().is_some_and(|p| p.busy);
        if self.busy_saving || printing {
            // Let the save or print finish first: stopping it halfway loses it.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_when_idle = true;
            self.set_status(if printing {
                "Finishing the print job, then glance quits…"
            } else {
                "Finishing the save, then glance quits…"
            });
        } else if !self.quit_confirmed && !self.unsaved_names().is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_prompt = true;
        }
    }

    fn on_exit(&mut self) {
        // Free glance's Wayland objects while winit's connection still exists.
        self.dnd = None;
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        // A drag out of the window ended: the button was released somewhere
        // else, so tell egui, or it would think it's still held.
        if let Some(dnd) = &self.dnd
            && dnd.take_ended()
            && let Some(pos) = self.dnd_from.take()
        {
            raw.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            });
            raw.events.push(egui::Event::PointerGone);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_messages();
        #[cfg(feature = "demo")]
        self.demo_step(&ctx);

        let title = match self.current() {
            Some(p) => format!("{} — glance", files::file_name(p)),
            None => "glance".into(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        if self.editing.is_some() {
            egui::Panel::top("edit-top").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Editing");
                    if let Some(st) = &self.editing {
                        ui.label(files::file_name(&st.path));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.weak("Ctrl+Z undo · Hold B to compare · Enter done · Esc cancel");
                    });
                });
            });
            self.edit_ui(ui);
        } else {
            self.keys_browse(&ctx);
            // On Wayland glance takes drops itself; elsewhere winit hands them over.
            let dropped = self
                .dnd
                .as_ref()
                .and_then(|d| d.take_dropped())
                .or_else(|| {
                    ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
                });
            // A photo dragged out of glance and let go over its own window opens nothing new.
            if let Some(p) = dropped
                && Some(&p) != self.current()
            {
                self.open_path(p);
            }
            egui::Panel::top("top").show(ui, |ui| self.toolbar(ui));
            egui::Panel::bottom("status").show(ui, |ui| self.statusbar(ui));
            if self.info_open {
                egui::Panel::right("info")
                    .exact_size(320.0)
                    .show(ui, |ui| self.info_panel(ui));
            } else if self.queue_open {
                egui::Panel::right("queue")
                    .exact_size(320.0)
                    .show(ui, |ui| self.queue_panel(ui));
            }
            egui::CentralPanel::default().show(ui, |ui| self.view(ui));
        }
        self.print_window(&ctx);
        self.raw_window(&ctx);
        if self.no_chooser {
            self.no_chooser_window(&ctx);
        }
        if self.quit_prompt {
            self.quit_window(&ctx);
        }
        if self.prefs_open {
            self.prefs_window(&ctx);
        }
        if let Some((_, t)) = &self.status
            && t.elapsed() < Duration::from_secs(9)
        {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}

const HELP: &str = "glance: browse, quickly fix and print photos.

Usage: glance [PHOTO or FOLDER]

With a photo, glance opens it and browses its folder; with a folder, the first
photo in it; with nothing, the current folder.

Options:
  -h, --help       Show this help
  -V, --version    Show the version

Keys: Left/Right browse, E edit, P print, Space print queue, I details,
F fullscreen, 0/1/2 zoom. More in the README:
https://github.com/Hermantino/glance";

/// rfd says only in its log that no file chooser could be shown: the desktop
/// portal failed and so did its fallback, zenity. Otherwise it returns
/// "nothing picked", just like a cancel.
static CHOOSER_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct ChooserLog;

impl log::Log for ChooserLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() == log::Level::Error && m.target().starts_with("rfd")
    }

    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) && r.args().to_string().contains("zenity") {
            CHOOSER_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn flush(&self) {}
}

fn main() -> eframe::Result {
    if log::set_logger(&ChooserLog).is_ok() {
        log::set_max_level(log::LevelFilter::Error);
    }
    let mut start = None;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{HELP}");
                return Ok(());
            }
            Some("-V" | "--version") => {
                println!("glance {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some(s) if s.starts_with('-') && s.len() > 1 && !std::path::Path::new(s).exists() => {
                eprintln!("glance: unknown option {s}\n\n{HELP}");
                std::process::exit(2);
            }
            _ => {
                if start.is_none() {
                    start = Some(PathBuf::from(arg));
                }
            }
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("glance")
            .with_title("glance")
            .with_inner_size([1280.0, 860.0])
            .with_min_inner_size([640.0, 420.0])
            .with_icon(egui::IconData {
                rgba: logo::rgba(128),
                width: 128,
                height: 128,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "glance",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, start)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no session bus and no zenity, picking a file must be reported as a
    /// failure, not a cancel. Changes the environment, so it runs on its own:
    /// `cargo test no_file_chooser_is_noticed -- --ignored`.
    #[test]
    #[ignore]
    fn no_file_chooser_is_noticed() {
        let _ = log::set_logger(&ChooserLog);
        log::set_max_level(log::LevelFilter::Error);
        unsafe {
            std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
            std::env::set_var("PATH", "/nonexistent");
        }
        assert_eq!(rfd::FileDialog::new().pick_file(), None);
        assert!(CHOOSER_FAILED.load(std::sync::atomic::Ordering::Relaxed));
    }

    /// Folder with sample photos (JPEG and RAW) for the tests that need real files:
    /// `GLANCE_TEST_PHOTOS=/path/to/photos cargo test`. Those tests are skipped otherwise.
    pub fn test_photos() -> Option<PathBuf> {
        std::env::var_os("GLANCE_TEST_PHOTOS").map(PathBuf::from)
    }

    fn sheet(paper: (f32, f32), scale: Scale) -> Sheet {
        Sheet {
            paper,
            margin: 3.0,
            scale,
            orient: Orient::Auto,
        }
    }

    #[test]
    fn fit_keeps_shape_on_10x15() {
        // 4:3 portrait photo on 10x15 paper with 3 mm margins.
        let cell = print::area(&sheet((101.6, 152.4), Scale::Fit));
        let p = print::place_in(3000.0, 4000.0, cell, Scale::Fit, Orient::Auto);
        assert!(!p.rotate);
        assert!((p.dest[2] / p.dest[3] - 0.75).abs() < 1e-3);
        let p = print::place_in(3000.0, 4000.0, cell, Scale::Fill, Orient::Auto);
        let used = (3000.0 * p.src[2]) / (4000.0 * p.src[3]);
        assert!(
            (used - p.dest[2] / p.dest[3]).abs() < 1e-3,
            "fill crop matches area shape"
        );
    }

    #[test]
    fn landscape_photo_turned_into_cell() {
        // A landscape photo in a portrait whole-sheet slot gets turned, and the page stays portrait.
        let s = sheet((101.6, 152.4), Scale::Fill);
        let cell = print::area(&s);
        let photo = RgbaImage::from_pixel(1500, 1000, image::Rgba([10, 20, 30, 255]));
        assert!(print::place_in(1500.0, 1000.0, cell, Scale::Fill, Orient::Auto).rotate);
        let px = |mm: f32| (mm / 25.4 * print::DPI).round() as u32;
        let mut page =
            image::RgbImage::from_pixel(px(101.6), px(152.4), image::Rgb([255, 255, 255]));
        print::draw_into(&mut page, &photo, cell, Scale::Fill, Orient::Auto);
        let mid = page.get_pixel(page.width() / 2, page.height() / 2).0;
        assert_eq!(mid, [10, 20, 30], "photo covers the middle of the sheet");
    }

    #[test]
    fn quarter_turn_moves_corner() {
        let mut img = RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 0, 255]));
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255])); // top-left red
        let p = EditParams {
            quarter: 1,
            ..Default::default()
        };
        let out = edit::render(&img, &p);
        assert_eq!((out.width(), out.height()), (2, 4));
        assert_eq!(
            out.get_pixel(1, 0).0,
            [255, 0, 0, 255],
            "top-left goes to top-right after 90° clockwise"
        );
    }

    #[test]
    fn rotated_crop_stays_on_image() {
        let g = Geo {
            cw: 4000.0,
            ch: 3000.0,
            angle: 10f32.to_radians(),
        };
        let r = g.max_rect(4.0 / 3.0);
        assert!(g.rect_inside(r));
        assert!(r[2] < 4000.0 && r[2] > 3000.0);
        assert!(!g.rect_inside([0.0, 0.0, 4000.0, 3000.0]));
    }

    /// A crop chosen on the small edit preview must stay on the photo when it is
    /// rendered at full size (no empty slivers along the edges), at any angle.
    #[test]
    fn straightened_crop_has_no_empty_edges_at_full_size() {
        let (fw, fh) = (7728.0f32, 5152.0f32);
        let (pw, ph) = (2048.0f32, 2048.0 * fh / fw);
        for deg in [0.1f32, 0.2, 0.5, 1.0, 3.0, 10.0, -7.0, 45.0] {
            let a = deg.to_radians();
            let preview = Geo {
                cw: pw,
                ch: ph,
                angle: a,
            };
            let r = preview.max_rect(pw / ph);
            let n = [r[0] / pw, r[1] / ph, r[2] / pw, r[3] / ph];
            // Corners of the crop at full size, turned back onto the photo.
            let (s, c) = (-a).sin_cos();
            for (x, y) in [
                (n[0], n[1]),
                (n[0] + n[2], n[1]),
                (n[0], n[1] + n[3]),
                (n[0] + n[2], n[1] + n[3]),
            ] {
                let (dx, dy) = (x * fw - fw / 2.0, y * fh - fh / 2.0);
                let ux = c * dx - s * dy + fw / 2.0;
                let uy = s * dx + c * dy + fh / 2.0;
                assert!(
                    ux >= 0.5 && uy >= 0.5 && ux <= fw - 0.5 && uy <= fh - 0.5,
                    "{deg}°: crop corner ({ux}, {uy}) is off the photo"
                );
            }
        }
        // Unrotated, the whole photo is still a valid crop.
        let g = Geo {
            cw: fw,
            ch: fh,
            angle: 0.0,
        };
        assert!(g.rect_inside([0.0, 0.0, fw, fh]));
        // …but a crop dragged even a fraction of a pixel past an edge is not.
        let p = Geo {
            cw: pw,
            ch: ph,
            angle: 0.0,
        };
        assert!(p.rect_inside([0.0, 0.0, pw, ph]));
        assert!(!p.rect_inside([0.0, 0.0, pw + 0.05, ph]));
        assert!(!p.rect_inside([-0.05, 0.0, pw, ph]));
    }

    /// Edits saved as a copy aren't lost by quitting; changing them again is.
    #[test]
    fn unsaved_edits_are_those_not_saved_as_they_are() {
        let e = |exposure: f32| EditParams {
            exposure,
            ..Default::default()
        };
        let (a, b) = (PathBuf::from("/p/a.jpg"), PathBuf::from("/p/b.jpg"));
        let mut edits = HashMap::from([(a.clone(), e(0.5)), (b.clone(), e(1.0))]);
        let mut saved = HashMap::new();
        let unsaved = |edits: &HashMap<_, _>, saved: &HashMap<_, _>| {
            let mut v: Vec<PathBuf> = unsaved_edits(edits, saved).into_iter().cloned().collect();
            v.sort();
            v
        };
        assert_eq!(unsaved(&edits, &saved), [a.clone(), b.clone()]);
        saved.insert(a.clone(), e(0.5));
        assert_eq!(
            unsaved(&edits, &saved),
            std::slice::from_ref(&b),
            "a was saved as a copy"
        );
        edits.insert(a.clone(), e(0.7));
        assert_eq!(unsaved(&edits, &saved), [a, b], "a changed after its save");
    }

    /// After the folder is read again, the photo on screen stays on screen; if it
    /// was deleted, the one that took its place is shown.
    #[test]
    fn reload_keeps_the_photo_on_screen() {
        let l = |names: &[&str]| -> Vec<PathBuf> { names.iter().map(PathBuf::from).collect() };
        let shown = Path::new("c");
        // New photos before it: it moves along.
        assert_eq!(
            position_after_reload(&l(&["a", "b", "b2", "c"]), Some(shown), 2),
            3
        );
        // Deleted: the next one, or the last if it was the last.
        assert_eq!(
            position_after_reload(&l(&["a", "b", "d"]), Some(shown), 2),
            2
        );
        assert_eq!(position_after_reload(&l(&["a", "b"]), Some(shown), 2), 1);
        assert_eq!(position_after_reload(&[], Some(shown), 2), 0);
    }

    #[test]
    fn lut_identity() {
        let t = edit::lut(0.0, 1.0);
        assert!(
            t.iter()
                .enumerate()
                .all(|(i, &v)| (v as i32 - i as i32).abs() <= 1)
        );
    }

    #[test]
    fn orf_preview_loads() {
        let Some(dir) = test_photos() else { return };
        let Some(orf) = files::list_dir(&dir).into_iter().find(|p| files::is_raw(p)) else {
            return;
        };
        let l = files::load(&orf, Some(1000)).expect("embedded preview");
        assert!(
            l.full_w >= 1000 && l.full_h >= 700,
            "got {}x{}",
            l.full_w,
            l.full_h
        );
    }
}

#[cfg(test)]
mod info_tests {
    #[test]
    fn exif_from_jpeg_and_orf() {
        let Some(dir) = crate::tests::test_photos() else {
            return;
        };
        let list = crate::files::list_dir(&dir);
        for p in list
            .iter()
            .filter(|p| !crate::files::is_raw(p))
            .take(1)
            .chain(list.iter().filter(|p| crate::files::is_raw(p)).take(1))
        {
            let inf = crate::info::read(p, (1, 1), 0);
            println!("== {}", p.display());
            for (t, rows) in &inf.sections {
                for (k, v) in rows {
                    println!("{t:7} {k:15} {v}");
                }
            }
        }
    }
}
