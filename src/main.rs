//! glance — a fast photo viewer: browse a folder, make quick fixes, print.
mod config;
#[cfg(feature = "demo")]
mod demo;
mod dialog;
mod dnd;
mod edit;
mod edit_ui;
mod files;
mod heic;
mod info;
mod logo;
mod print;
mod print_ui;
mod raw;
mod sharpen;
mod tex;
mod theme;

use config::{Config, SaveMode};
use dialog::Kind;
use edit::EditParams;
use edit_ui::EditState;
use eframe::egui::{
    self, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions,
    Vec2,
};
use image::RgbaImage;
use print::PpdOption;
use print_ui::PrintUi;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tex::Tex;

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

/// An image as egui takes it for a texture.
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

struct Entry {
    tex: Tex,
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
    Edited(PathBuf, EditParams, Tex),
    /// Source, the edits saved, and (written file, whether its camera info was kept).
    Saved(PathBuf, EditParams, Result<(PathBuf, bool), String>),
    Printed(Result<String, String>),
    PrintProgress(String),
    FullRes(PathBuf, EditParams, Result<Tex, String>),
    /// The Omarchy theme was switched (None: no longer on an Omarchy theme).
    Theme(Option<theme::Palette>),
    Ink(String, Vec<(String, i32, [u8; 3])>),
    /// CUPS destinations and the default one (asked once, in the background).
    Printers(Vec<String>, Option<String>),
    /// Options and status of one destination.
    PrinterOptions(String, Vec<PpdOption>, String, print::DriverRes),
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
    tex: Tex,
    /// Edits the texture currently shows.
    shown: EditParams,
    /// The photo is black & white.
    bw: bool,
    /// The photo in greys with these edits, for the black & white print preview.
    grey: Option<(EditParams, Tex)>,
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
    edited_tex: HashMap<PathBuf, (EditParams, Tex)>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    zoom: f32,
    pan: Vec2,
    editing: Option<EditState>,
    printing: Option<PrintUi>,
    /// "Crop…" in the print dialog: the photo to open in Edit, and the name
    /// and shape (w/h) of the print it's cropped for.
    crop_for_print: Option<(PathBuf, String, f32)>,
    /// The print dialog, set aside while one of its photos is cropped.
    print_paused: Option<PrintUi>,
    prefs_open: bool,
    raw_prompt: Option<PathBuf>,
    raw_remember: bool,
    status: Option<(String, Instant)>,
    /// The status message is a problem: it stays until closed or replaced.
    status_error: bool,
    /// The keyboard shortcuts list is open.
    shortcuts_open: bool,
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
    fullres: Option<(PathBuf, EditParams, Option<Tex>)>,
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
    printer_options: HashMap<String, (Vec<PpdOption>, String, print::DriverRes)>,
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
            crop_for_print: None,
            print_paused: None,
            prefs_open: false,
            raw_prompt: None,
            raw_remember: false,
            status: None,
            status_error: false,
            shortcuts_open: false,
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
                let res = print::driver_res(&d);
                let _ = tx.send(Msg::PrinterOptions(d, opts, state, res));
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

    /// The current photo failed to load.
    fn current_failed(&self) -> bool {
        self.current()
            .is_some_and(|p| matches!(self.cache.get(p), Some(Slot::Failed(_))))
    }

    fn current_entry(&self) -> Option<Arc<Entry>> {
        match self.cache.get(self.current()?)? {
            Slot::Ready(e) => Some(e.clone()),
            _ => None,
        }
    }

    /// A short message, shown over the bottom of the photo for a few seconds.
    fn set_status(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), Instant::now()));
        self.status_error = false;
    }

    /// A problem, shown like a status message but kept until it's closed or
    /// another message replaces it, so it can't be missed.
    fn set_error(&mut self, s: impl Into<String>) {
        self.set_status(s);
        self.status_error = true;
    }

    // ---------------------------------------------------------------- loading

    /// Show a photo (and browse its folder) or a folder, as if glance had been
    /// started with it.
    fn open_path(&mut self, p: PathBuf) {
        if self.editing.is_some() || self.printing.is_some() {
            let busy = if self.editing.is_some() {
                "Finish editing first (Done or Cancel)"
            } else {
                "Close the print dialog first"
            };
            self.set_status(format!("{busy}, then open {} again", files::file_name(&p)));
            return;
        }
        if p.is_file() && !files::is_supported(&p) {
            self.set_error(format!("glance can't open {}", files::file_name(&p)));
            return;
        }
        if !p.exists() {
            self.set_error(format!("{} no longer exists", files::display_path(&p)));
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
                let tex = Tex::new(&ctx, &files::file_name(&path), &l.img);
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
                        Err(e) => self.set_error(format!("Save failed: {e}")),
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
                Msg::PrinterOptions(dest, opts, state, res) => {
                    // Also while the dialog is set aside for "Crop…".
                    if let Some(pu) = self.printing.as_mut().or(self.print_paused.as_mut())
                        && pu.dests.get(pu.dest) == Some(&dest)
                    {
                        let (o, s, r) = (opts.clone(), state.clone(), res.clone());
                        pu.apply_options(&dest, o, s, r, &self.config);
                    }
                    self.printer_options.insert(dest, (opts, state, res));
                }
                Msg::Ink(dest, levels) => {
                    if let Some(p) = self.printing.as_mut().or(self.print_paused.as_mut())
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
                        let tex = Tex::new(&self.ctx, "thumb", &img);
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
            let tex = Tex::new(&ctx, "edited", &out);
            let _ = tx.send(Msg::Edited(path, params, tex));
            ctx.request_repaint();
        });
    }

    fn shown_texture(&self, path: &Path, e: &Entry) -> Tex {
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
    fn preview_tex(&mut self, path: &Path) -> Option<Tex> {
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
            t.tex.set(&out);
            t.shown = params;
        }
        Some(t.tex.clone())
    }

    /// Like `preview_tex`, in greys (from the small preview).
    fn preview_grey_tex(&mut self, path: &Path) -> Option<Tex> {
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
        let tex = Tex::new(&self.ctx, "thumb-grey", &out);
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

    fn develop_raw(&mut self, raw_path: PathBuf) {
        let devs = raw::installed();
        if let Some(name) = &self.config.raw_developer
            && let Some((_, exe)) = devs.iter().find(|(n, _)| n == name)
        {
            match raw::launch(exe, &raw_path) {
                Ok(()) => self.set_status(format!("Opening in {name}…")),
                Err(e) => self.set_error(format!("Could not start {name}: {e}")),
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
            || self.prefs_open
            || self.shortcuts_open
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
        if ctx.input(|i| i.key_pressed(Key::Questionmark) || i.key_pressed(Key::F1)) {
            self.shortcuts_open = true;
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
                i.key_pressed(Key::P), // with or without Ctrl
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
                    format!("{ICON_QUEUE} Queue")
                } else {
                    format!("{ICON_QUEUE} Queue · {}", self.queue.len())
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
                .button(match self.queue.len() {
                    1 => format!("{ICON_PRINT} Print 1 photo…"),
                    n => format!("{ICON_PRINT} Print {n} photos…"),
                })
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
                        let ppp = ui.ctx().pixels_per_point();
                        ui.painter().image(
                            t.id_for(k * ppp),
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
                    // The same label width in every section, so the values line up.
                    .min_col_width(110.0)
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
                ui.weak(format!(
                    "{} × {} px · {}",
                    e.full.0,
                    e.full.1,
                    info::human_size(e.file_size)
                ));
                if !self.zoom_text.is_empty() {
                    ui.weak("·");
                    ui.menu_button(egui::RichText::new(&self.zoom_text).weak(), |ui| {
                        for (label, pct) in [
                            ("Fit  (0)", 0.0),
                            ("50%", 50.0),
                            ("100%  (1)", 100.0),
                            ("200%  (2)", 200.0),
                        ] {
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(egui::RichText::new("? Shortcuts").weak())
                    .on_hover_text("Keyboard shortcuts (?)")
                    .clicked()
                {
                    self.shortcuts_open = true;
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
                                    Tex::new(&ctx, "full", &img)
                                });
                            let _ = tx.send(Msg::FullRes(p, params, res));
                            ctx.request_repaint();
                        });
                    }
                    _ => {}
                }
                painter.image(
                    tex.id_for(img_rect.width() * ppp / tex.size_vec2().x),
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

    /// The status message, in a pill over the bottom of the window. Messages
    /// fade after a few seconds; problems stay until closed or replaced, and
    /// "Saving…" stays while the save runs.
    fn status_toast(&mut self, ctx: &egui::Context) {
        const SHOWN: f32 = 4.0;
        const FADE: f32 = 0.5;
        let Some((text, at)) = &self.status else {
            return;
        };
        let age = at.elapsed().as_secs_f32();
        let lasting = self.status_error || self.busy_saving;
        if !lasting && age > SHOWN + FADE {
            return;
        }
        let alpha = if lasting {
            1.0
        } else {
            ((SHOWN + FADE - age) / FADE).clamp(0.0, 1.0)
        };
        let (fill, fg) = if self.status_error {
            (Color32::from_rgb(120, 36, 30), Color32::WHITE)
        } else {
            (Color32::from_black_alpha(215), Color32::from_gray(235))
        };
        let mut close = false;
        egui::Area::new(egui::Id::unique("status-toast"))
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -48.0))
            .order(egui::Order::Foreground)
            .interactable(self.status_error)
            .show(ctx, |ui| {
                ui.set_opacity(alpha);
                egui::Frame::new()
                    .fill(fill)
                    .corner_radius(16.0)
                    .inner_margin(egui::Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if self.status_error {
                                ui.label(egui::RichText::new(ICON_INFO).color(fg));
                            }
                            ui.label(egui::RichText::new(text).color(fg));
                            if self.status_error
                                && ui
                                    .small_button(egui::RichText::new(ICON_CLOSE).color(fg))
                                    .on_hover_text("Close")
                                    .clicked()
                            {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.status = None;
            self.status_error = false;
        } else if !lasting {
            // Smooth while fading, otherwise just once when it starts to.
            let wait = if age > SHOWN { 0.03 } else { SHOWN - age };
            ctx.request_repaint_after(Duration::from_secs_f32(wait));
        }
    }

    fn shortcuts_window(&mut self, ctx: &egui::Context) {
        const KEYS: &[(&str, &[(&str, &str)])] = &[
            (
                "Browsing",
                &[
                    ("← / →", "Previous / next photo"),
                    ("Home / End", "First / last photo"),
                    ("Space", "Add to the print queue, or remove"),
                    ("E", "Edit"),
                    ("P", "Print this photo"),
                    ("Shift+P", "Print the queue"),
                    ("I", "Photo details"),
                    ("0 / 1 / 2", "Zoom: fit / 100% / 200%"),
                    ("F or F11", "Fullscreen (Esc leaves it)"),
                    ("Ctrl+O", "Open a photo"),
                    ("Ctrl+Shift+O", "Open a folder"),
                    ("F5", "Read the folder again"),
                    ("Q", "Quit"),
                ],
            ),
            (
                "Editing",
                &[
                    ("Ctrl+Z", "Undo"),
                    ("Ctrl+Shift+Z or Ctrl+Y", "Redo"),
                    ("B (hold)", "Show the original"),
                    ("Shift (dragging a knob)", "Fine rotation"),
                    ("Double-click a slider", "Back to its default"),
                    ("Enter / Esc", "Done / cancel"),
                ],
            ),
            ("Dialogs", &[("Enter / Esc", "Main button / cancel")]),
        ];
        let pressed = dialog::Dialog::new("shortcuts", "Keyboard shortcuts", 460.0)
            .button("Close", Kind::Main)
            .show(ctx, |ui| {
                for (section, keys) in KEYS {
                    dialog::section(ui, section);
                    egui::Grid::new(*section)
                        .num_columns(2)
                        .min_col_width(170.0)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            for (key, what) in *keys {
                                // The text font has no arrows; the icon font does.
                                ui.strong(key.replace('←', ICON_PREV).replace('→', ICON_NEXT));
                                ui.label(*what);
                                ui.end_row();
                            }
                        });
                    ui.add_space(6.0);
                }
            });
        if pressed.is_some() {
            self.shortcuts_open = false;
        }
    }

    fn quit_window(&mut self, ctx: &egui::Context) {
        let names = self.unsaved_names();
        if names.is_empty() {
            self.quit_prompt = false;
            return;
        }
        let list = match names.len() {
            1..=4 => names.join(", "),
            n => format!("{} and {} more", names[..3].join(", "), n - 3),
        };
        let pressed = dialog::Dialog::new("quit", "Unsaved edits", 420.0)
            .button("Cancel", Kind::Cancel)
            .button("Quit and lose the edits", Kind::Danger)
            .show(ctx, |ui| {
                ui.label(if names.len() == 1 {
                    "1 photo has unsaved edits:".to_string()
                } else {
                    format!("{} photos have unsaved edits:", names.len())
                });
                ui.add_space(4.0);
                ui.add(egui::Label::new(egui::RichText::new(&list).strong()).wrap());
                ui.add_space(10.0);
                ui.label("If you quit now, these edits are lost.");
            });
        match pressed {
            Some(1) => {
                self.quit_confirmed = true;
                self.quit_prompt = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(_) => self.quit_prompt = false,
            None => {}
        }
    }

    fn no_chooser_window(&mut self, ctx: &egui::Context) {
        let pressed = dialog::Dialog::new("no-chooser", "No file chooser found", 440.0)
            .button("OK", Kind::Main)
            .show(ctx, |ui| {
                ui.label(
                    "glance opens photos with your desktop's own file chooser, through \
                     xdg-desktop-portal, but none answered.",
                );
                ui.add_space(8.0);
                ui.label("Install one, for example:");
                ui.code("xdg-desktop-portal-gtk");
                ui.weak(
                    "(or xdg-desktop-portal-kde / -gnome on those desktops), then log out and back in.",
                );
                ui.add_space(8.0);
                ui.label("Meanwhile, drop a photo or folder onto the glance window to open it.");
            });
        if pressed.is_some() {
            self.no_chooser = false;
        }
    }

    fn prefs_window(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        let config = &mut self.config;
        let pressed = dialog::Dialog::new("prefs", "Preferences", 460.0)
            .note(format!("glance {}", env!("CARGO_PKG_VERSION")))
            .button("Close", Kind::Main)
            .show(ctx, |ui| {
                dialog::section(ui, "Saving edits");
                for (mode, label) in [
                    (
                        SaveMode::Copy,
                        "Save a copy (name-edit.jpg), keep the original",
                    ),
                    (
                        SaveMode::OverwriteBackup,
                        "Overwrite, keep the original in a .originals folder",
                    ),
                    (SaveMode::Overwrite, "Overwrite the original"),
                ] {
                    changed |= ui.radio_value(&mut config.save_mode, mode, label).changed();
                }
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "RAW, HEIC and 16-bit TIFF/PNG files are always saved as a JPEG copy.",
                        )
                        .weak(),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("JPEG quality");
                    ui.spacing_mut().slider_width = 300.0;
                    let quality = theme::slider(
                        ui,
                        &mut config.jpeg_quality,
                        Config::default().jpeg_quality,
                        |v| egui::Slider::new(v, 70..=100),
                    );
                    // Saved once the slider is let go, not on every step of the drag.
                    changed |= quality.drag_stopped() || (quality.changed() && !quality.dragged());
                });

                ui.add_space(10.0);
                dialog::section(ui, "RAW developer");
                let devs = raw::installed();
                if devs.is_empty() {
                    ui.weak("No RAW developer found. Develop RAW suggests some.");
                } else {
                    let label = config
                        .raw_developer
                        .clone()
                        .unwrap_or_else(|| "Ask each time".into());
                    egui::ComboBox::from_id_salt("rawdev")
                        .width(300.0)
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            changed |= ui
                                .selectable_value(&mut config.raw_developer, None, "Ask each time")
                                .changed();
                            for (name, _) in &devs {
                                changed |= ui
                                    .selectable_value(
                                        &mut config.raw_developer,
                                        Some(name.clone()),
                                        name,
                                    )
                                    .changed();
                            }
                        });
                }

                ui.add_space(10.0);
                dialog::section(ui, "Editing");
                changed |= ui
                    .checkbox(&mut config.thirds, "Show rule-of-thirds guides")
                    .changed();

                ui.add_space(10.0);
                dialog::section(ui, "Helpers");
                let helper = |ui: &mut egui::Ui, found: bool, yes: &str, no: &str| {
                    if found {
                        ui.label(format!("{ICON_CHECK}  {yes}"));
                    } else {
                        ui.colored_label(theme::accent(), format!("{ICON_INFO}  {no}"));
                    }
                };
                helper(
                    ui,
                    heic::available(),
                    "HEIC / HEIF / AVIF photos open (libheif found)",
                    "Install libheif to open HEIC / HEIF / AVIF photos",
                );
                helper(
                    ui,
                    files::exiftool_available(),
                    "Camera info is kept when saving (exiftool found)",
                    "Install exiftool to keep camera info (date, camera, GPS) when saving",
                );
            });
        if pressed.is_some() {
            self.prefs_open = false;
        }
        if changed {
            self.config.save();
        }
    }

    fn raw_window(&mut self, ctx: &egui::Context) {
        let Some(raw_path) = self.raw_prompt.clone() else {
            return;
        };
        let devs = raw::installed();
        let mut launch = None;
        let remember = &mut self.raw_remember;
        let pressed = dialog::Dialog::new("raw", "Develop RAW", 440.0)
            .button("Cancel", Kind::Cancel)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new(files::file_name(&raw_path)).strong());
                ui.add_space(8.0);
                if devs.is_empty() {
                    ui.label("No RAW developer is installed. Good options:");
                    ui.add_space(4.0);
                    for (name, how) in raw::suggestions() {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(*name);
                            ui.monospace(*how);
                        });
                    }
                } else {
                    ui.label("Open it in:");
                    ui.add_space(4.0);
                    for (name, exe) in &devs {
                        if ui
                            .add_sized([440.0, 32.0], egui::Button::new(name.as_str()))
                            .clicked()
                        {
                            launch = Some((name.clone(), exe.clone()));
                        }
                    }
                    ui.add_space(6.0);
                    ui.checkbox(remember, "Always use this app (change in Preferences)");
                }
            });
        if let Some((name, exe)) = launch {
            if self.raw_remember {
                self.config.raw_developer = Some(name.clone());
                self.config.save();
            }
            match raw::launch(&exe, &raw_path) {
                Ok(()) => self.set_status(format!("Opening in {name}…")),
                Err(e) => self.set_error(format!("Could not start {name}: {e}")),
            }
            self.raw_prompt = None;
        } else if pressed.is_some() {
            self.raw_prompt = None;
        }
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

        // Photos dropped onto the window. On Wayland glance takes them itself;
        // elsewhere winit hands them over.
        let dropped = self
            .dnd
            .as_ref()
            .and_then(|d| d.take_dropped())
            .or_else(|| ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())));
        // A photo dragged out of glance and let go over its own window opens nothing new.
        if let Some(p) = dropped
            && Some(&p) != self.current()
        {
            // While editing or printing, this says to finish that first.
            self.open_path(p);
        }

        self.poll_crop_for_print();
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
        if self.shortcuts_open {
            self.shortcuts_window(&ctx);
        }
        self.status_toast(&ctx);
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
}
