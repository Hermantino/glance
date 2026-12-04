//! The Print dialog: printer and paper options, preview, ink levels.
use crate::config::Config;
use crate::dialog::{Dialog, Kind};
use crate::print::{self, Orient, PpdOption, Scale, Sheet};
use crate::sharpen;
use crate::tex::Tex;
use crate::theme;
use crate::{App, ICON_DROP, ICON_PRINT, Msg, files};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use std::path::PathBuf;

/// A photo in the print preview: path, edited size in pixels (if known), texture (if loaded).
type PreviewItem = (PathBuf, Option<(f32, f32)>, Option<Tex>);

pub(crate) struct PrintUi {
    /// Photos to print, in order.
    pub(crate) items: Vec<PathBuf>,
    pub(crate) dests: Vec<String>,
    pub(crate) dest: usize,
    pub(crate) opts: Vec<PpdOption>,
    pub(crate) sel: Vec<usize>,
    pub(crate) state: String,
    /// None while the printer is being asked.
    pub(crate) ink: Option<Vec<(String, i32, [u8; 3])>>,
    /// Waiting for CUPS to list printers or this printer's options.
    pub(crate) loading: bool,
    pub(crate) scale: Scale,
    pub(crate) orient: Orient,
    pub(crate) margin: f32,
    pub(crate) copies: u32,
    /// Black & white chosen by hand; None follows the photos.
    pub(crate) mono: Option<bool>,
    /// Every photo is black & white (as far as they're loaded).
    pub(crate) photos_bw: bool,
    /// Sheet shown in the preview.
    pub(crate) page: usize,
    pub(crate) busy: bool,
    pub(crate) progress: Option<String>,
    pub(crate) error: Option<String>,
    /// The resolution this printer's driver prints at, as found out.
    pub(crate) res: print::DriverRes,
    /// Resolution chosen by hand; None renders at the driver's own.
    pub(crate) dpi: Option<u32>,
    /// Sharpening for print, remembered per printer.
    pub(crate) sharpen: sharpen::Level,
    /// GLANCE_SHARPEN_TEST is set: print a sharpening test sheet instead.
    pub(crate) test_sheet: Option<sharpen::TestCrop>,
    /// The demo presses "Crop…" as soon as it shows.
    pub(crate) press_crop: bool,
    /// Opened with P while photos are queued: the queue, and the photo on
    /// screen, so the dialog can switch between them.
    pub(crate) choice: Option<PrintChoice>,
}

/// What P offers when the queue has photos: all of them, or only the one on screen.
pub(crate) struct PrintChoice {
    pub(crate) queue: Vec<PathBuf>,
    pub(crate) this: PathBuf,
    pub(crate) only_this: bool,
}

impl App {
    pub(crate) fn open_print(&mut self, items: Vec<PathBuf>) {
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
            res: print::DriverRes::default(),
            dpi: None,
            sharpen: sharpen::Level::default(),
            test_sheet: sharpen::TestCrop::from_env(),
            press_crop: false,
            choice: None,
        };
        self.printing = Some(ui);
        self.print_fill_dests();
    }

    /// P and the toolbar's Print: the print queue when it has photos (with a
    /// switch to only the photo on screen), otherwise the photo on screen.
    /// `only_this` (Shift+P) prints the photo on screen whatever is queued.
    pub(crate) fn print_shown_or_queue(&mut self, only_this: bool) {
        let Some(this) = self.current().cloned() else {
            return;
        };
        let queue = self.waiting();
        if only_this || queue.is_empty() || queue == [this.clone()] {
            self.open_print(vec![this]);
            return;
        }
        self.ensure_thumb(&this);
        self.open_print(queue.clone());
        if let Some(pu) = self.printing.as_mut() {
            pu.choice = Some(PrintChoice {
                queue,
                this,
                only_this: false,
            });
        }
    }

    /// Give the open print dialog the printer list, once known, and pick the printer.
    pub(crate) fn print_fill_dests(&mut self) {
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
        if let Some((opts, state, res)) = self.printer_options.get(&d).cloned() {
            pu.apply_options(&d, opts, state, res, &self.config);
        } else {
            pu.loading = true;
            pu.opts.clear();
            pu.sel.clear();
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let (opts, state) = (print::options(&d), print::state(&d));
                let res = print::driver_res(&d);
                let _ = tx.send(Msg::PrinterOptions(d, opts, state, res));
                ctx.request_repaint();
            });
        }
    }

    pub(crate) fn print_window(&mut self, ctx: &egui::Context) {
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
        let mut dest_changed = false;
        let mut crop_req = None;
        let title = if items.len() == 1 {
            "Print".to_string()
        } else {
            format!("Print {} photos", items.len())
        };
        let sheets = if pu.sheet().is_some() { items.len() } else { 0 };
        let print_label = if pu.busy {
            "Printing…".to_string()
        } else if sheets > 1 {
            format!("{ICON_PRINT} Print {sheets} sheets")
        } else {
            format!("{ICON_PRINT} Print")
        };
        let mut dialog = Dialog::new("print", title, 860.0)
            .button_if("Cancel", Kind::Cancel, !pu.busy)
            .button_if(print_label, Kind::Main, !pu.busy && sheets > 0)
            // Paper and ink cost money: printing takes a click, not a stray Enter.
            .no_enter()
            .busy(pu.busy);
        if let Some(m) = pu.progress.as_ref().filter(|_| pu.busy) {
            dialog = dialog.note(m.clone());
        }
        let pressed = dialog.show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(400.0), Sense::hover());
                    let n_pages = draw_print_preview(ui, rect, &pu, &items);
                    // Fill trims a photo whose shape differs from the paper's:
                    // say so, and offer to choose what's kept.
                    let ii = pu.page.min(items.len().saturating_sub(1));
                    if let (Some(sheet), Some((path, Some((w, h)), _))) = (pu.sheet(), items.get(ii))
                        && sheet.scale == Scale::Fill
                    {
                        let cell = print::area(&sheet);
                        if let Some((cut, top_bottom)) = print::fill_trim(*w, *h, cell, sheet.orient)
                        {
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.weak(format!(
                                    "Trims {:.0}% off the {} to fill the paper",
                                    (cut * 100.0).max(1.0),
                                    if top_bottom { "top and bottom" } else { "sides" }
                                ));
                                let b = ui
                                    .add_enabled(!pu.busy, egui::Button::new("Crop…").small())
                                    .on_hover_text("Choose what's kept: opens Edit with the print's shape, then comes back here");
                                if b.clicked() || std::mem::take(&mut pu.press_crop) {
                                    let turned = print::place_in(*w, *h, cell, Scale::Fill, sheet.orient).rotate;
                                    let (aw, ah) = if turned { (cell[3], cell[2]) } else { (cell[2], cell[3]) };
                                    crop_req = Some((
                                        path.clone(),
                                        format!("This print · {:.1}×{:.1} cm", aw / 10.0, ah / 10.0),
                                        aw / ah,
                                    ));
                                }
                            });
                        }
                    }
                    if n_pages > 1 {
                        ui.add_space(6.0);
                        if let Some(drop) = batch_strip(ui, &mut pu, &items) {
                            // Out of this print only: the queue keeps it.
                            pu.items.remove(drop);
                            pu.page = pu.page.min(pu.items.len() - 1);
                        }
                    }
                });

                ui.add_space(12.0);
                ui.vertical(|ui| {
                    egui::Grid::new("print-grid")
                        .num_columns(2)
                        .spacing([10.0, 8.0])
                        .show(ui, |ui| {
                            if let Some(c) = pu.choice.as_mut() {
                                ui.label("Photos");
                                let mut only = c.only_this;
                                let in_queue = c.queue.contains(&c.this);
                                ui.horizontal(|ui| {
                                    ui.add_enabled_ui(!pu.busy, |ui| {
                                        ui.selectable_value(
                                            &mut only,
                                            false,
                                            format!("The queue · {}", c.queue.len()),
                                        )
                                        .on_hover_text("Every photo in the print queue, one per sheet");
                                        ui.selectable_value(&mut only, true, "Only this photo")
                                            .on_hover_text(format!(
                                                "{}{}\nShift+P opens the print on it directly",
                                                files::file_name(&c.this),
                                                if in_queue { "" } else { " (not in the queue)" }
                                            ));
                                    });
                                    // On screen is another photo than the preview
                                    // shows: say so, at full strength, as printing
                                    // the wrong photos wastes paper.
                                    if !in_queue && !c.only_this {
                                        ui.label("the photo on screen isn't in it");
                                    }
                                });
                                if only != c.only_this {
                                    c.only_this = only;
                                    pu.items = if only {
                                        vec![c.this.clone()]
                                    } else {
                                        c.queue.clone()
                                    };
                                    pu.page = 0;
                                }
                                ui.end_row();
                            }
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
                            if !pu.opts.is_empty() {
                                ui.label("Resolution");
                                let old = pu.dpi;
                                resolution_combo(ui, &mut pu);
                                if pu.dpi != old
                                    && let Some(d) = pu.dests.get(pu.dest)
                                {
                                    match pu.dpi {
                                        Some(v) => self.config.print_dpi.insert(d.clone(), v),
                                        None => self.config.print_dpi.remove(d),
                                    };
                                    self.config.save();
                                }
                                ui.end_row();
                            }
                            ui.label("Sharpening");
                            let old = pu.sharpen;
                            sharpen_row(ui, &mut pu);
                            if pu.sharpen != old
                                && let Some(d) = pu.dests.get(pu.dest)
                            {
                                match pu.sharpen {
                                    sharpen::Level::Standard => self.config.print_sharpen.remove(d),
                                    l => self.config.print_sharpen.insert(d.clone(), l),
                                };
                                self.config.save();
                            }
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
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(egui::RichText::new(e).color(Color32::LIGHT_RED))
                                .wrap(),
                        );
                    }
                });
            });
        });
        let (close, submit) = (pressed == Some(0), pressed == Some(1));
        if submit && let Some(sheet) = pu.sheet() {
            pu.busy = true;
            pu.error = None;
            let dest = pu.dests[pu.dest].clone();
            self.config.last_printer = Some(dest.clone());
            let options: Vec<(String, String)> = pu
                .opts
                .iter()
                .zip(&pu.sel)
                .map(|(o, &s)| (o.key.clone(), o.values[s].clone()))
                .collect();
            // Remembered for this printer, for next time.
            self.config
                .print_options
                .insert(dest.clone(), options.iter().cloned().collect());
            self.config.save();
            let job = print::Job {
                items: pu
                    .items
                    .iter()
                    .map(|p| (p.clone(), self.edits.get(p).copied().unwrap_or_default()))
                    .collect(),
                sheet,
                dest,
                options,
                copies: pu.copies,
                mono: pu.is_mono(),
                dpi: pu.sheet_dpi(),
                sharpen: pu.sharpen,
                tuning: self.config.sharpen.tuning(),
                test_sheet: pu.test_sheet,
            };
            let (tx, ctx2) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let (tx2, ctx3) = (tx.clone(), ctx2.clone());
                let res = print::run_job(&job, move |m| {
                    let _ = tx2.send(Msg::PrintProgress(m));
                    ctx3.request_repaint();
                });
                // Follow the job until it's printed, so its photos can leave
                // the queue then (and stay in it if it's cancelled).
                let id = res.as_ref().ok().and_then(|m| print::job_id(m));
                let watched: Vec<PathBuf> = match (&id, job.test_sheet) {
                    (Some(_), None) => job.items.iter().map(|(p, _)| p.clone()).collect(),
                    _ => Vec::new(),
                };
                let _ = tx.send(Msg::Printed(res, watched.clone()));
                ctx2.request_repaint();
                if let Some(id) = id
                    && !watched.is_empty()
                {
                    let res = print::wait_job(&id);
                    let _ = tx.send(Msg::PrintDone(watched, res));
                    ctx2.request_repaint();
                }
            });
        }
        if !close {
            if crop_req.is_some() {
                self.crop_for_print = crop_req;
                self.print_paused = Some(pu);
                return;
            }
            self.printing = Some(pu);
            if dest_changed {
                self.print_select_dest();
            }
        }
    }

    /// After "Crop…" in the print dialog: go to that photo, and once it's
    /// loaded open it in Edit with the print's shape chosen. Done or Cancel
    /// there brings the print dialog back.
    pub(crate) fn poll_crop_for_print(&mut self) {
        let Some((path, name, aspect)) = self.crop_for_print.clone() else {
            return;
        };
        if self.current() != Some(&path) {
            match self.files.iter().position(|p| *p == path) {
                Some(i) => self.go(i),
                None => {
                    self.crop_for_print = None;
                    self.printing = self.print_paused.take();
                    self.set_error(format!(
                        "{} isn't in the folder being viewed: crop it from there",
                        files::file_name(&path)
                    ));
                    return;
                }
            }
        }
        if self.current_entry().is_none() && !self.current_failed() {
            return; // Still loading.
        }
        self.crop_for_print = None;
        self.start_edit();
        match self.editing.as_mut() {
            Some(st) => st.crop_for_print(name, aspect),
            None => self.printing = self.print_paused.take(),
        }
    }
}

/// The photos of a batch as a row of thumbnails under the preview: the one
/// shown is outlined, a click shows another, and × leaves one out of this
/// print. Returns the photo to leave out.
fn batch_strip(ui: &mut egui::Ui, pu: &mut PrintUi, items: &[PreviewItem]) -> Option<usize> {
    const SIDE: f32 = 52.0;
    let mut drop = None;
    egui::ScrollArea::horizontal()
        .id_salt("batch")
        .max_width(400.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, (path, _, tex)) in items.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(SIDE), Sense::click());
                    let p = ui.painter();
                    p.rect_filled(r, 4.0, Color32::from_gray(40));
                    if let Some(t) = tex {
                        let sz = t.size_vec2();
                        let k = (r.width() / sz.x).min(r.height() / sz.y);
                        p.image(
                            t.id_for(k * ui.ctx().pixels_per_point()),
                            Rect::from_center_size(r.center(), sz * k),
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    let shown = i == pu.page;
                    // By the pointer's position, not `hovered()`: over the ×
                    // the thumbnail itself isn't hovered, and the × would
                    // vanish the frame after it appears.
                    let over = ui.rect_contains_pointer(r);
                    if shown || over {
                        let c = if shown {
                            theme::accent()
                        } else {
                            ui.visuals().widgets.hovered.fg_stroke.color
                        };
                        p.rect_stroke(r, 4.0, Stroke::new(2.0, c), egui::StrokeKind::Outside);
                    }
                    let resp = resp.on_hover_text(format!(
                        "{} · sheet {} of {}",
                        files::file_name(path),
                        i + 1,
                        items.len()
                    ));
                    if resp.clicked() && !pu.busy {
                        pu.page = i;
                    }
                    // × in the corner while the pointer is over the thumbnail.
                    if over && !pu.busy {
                        let x = Rect::from_min_size(
                            r.right_top() + Vec2::new(-18.0, 2.0),
                            Vec2::splat(16.0),
                        );
                        let xr = ui
                            .interact(x, ui.scope_id().with(("drop", i)), Sense::click())
                            .on_hover_text("Leave out of this print (it stays in the queue)");
                        p.circle_filled(x.center(), 8.0, Color32::from_black_alpha(200));
                        p.text(
                            x.center(),
                            Align2::CENTER_CENTER,
                            crate::ICON_CLOSE,
                            FontId::proportional(11.0),
                            Color32::WHITE,
                        );
                        if xr.clicked() {
                            drop = Some(i);
                        }
                    }
                }
            });
        });
    ui.weak(format!("Sheet {} of {}", pu.page + 1, items.len()));
    drop
}

/// Resolutions offered besides the driver's own.
const DPI_CHOICES: [u32; 4] = [300, 360, 600, 720];

/// Auto (the driver's resolution, and where it was learnt) or a fixed one.
fn resolution_combo(ui: &mut egui::Ui, pu: &mut PrintUi) {
    let auto = print::sheet_dpi(pu.native());
    let from = match pu.res.source {
        print::ResSource::Driver => "matches the printer driver",
        print::ResSource::Printer => "reported by the printer",
        print::ResSource::Standard => "printer didn't say",
    };
    let label = |d: Option<u32>| match d {
        None => format!("Auto · {auto} dpi ({from})"),
        Some(v) => format!("{v} dpi"),
    };
    ui.vertical(|ui| {
        egui::ComboBox::from_id_salt("dpi")
            .width(330.0)
            .selected_text(label(pu.dpi))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut pu.dpi, None, label(None));
                for v in DPI_CHOICES {
                    ui.selectable_value(&mut pu.dpi, Some(v), label(Some(v)));
                }
            });
        if let (Some(v), Some((nx, ny))) = (pu.dpi, pu.native()) {
            let n = nx.min(ny);
            if n % v != 0 && v != auto {
                ui.weak(format!(
                    "The driver prints at {n} dpi: {v} dpi will be resampled to it, \
                     which can put small steps in fine lines."
                ));
            }
        }
    });
}

/// Off / Low / Standard / High, and what it's sized for.
fn sharpen_row(ui: &mut egui::Ui, pu: &mut PrintUi) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            for l in sharpen::Level::ALL {
                ui.selectable_value(&mut pu.sharpen, l, l.name());
            }
        });
        if pu.sharpen != sharpen::Level::Off {
            let paper = sharpen::paper_of(&pu.chosen());
            ui.weak(format!(
                "Sized for {} paper at {} dpi.\nOnly the printed copy is sharpened, not your photo.",
                paper.name(),
                pu.sheet_dpi()
            ));
        }
        if pu.test_sheet.is_some() {
            ui.label(
                egui::RichText::new("Test sheet: every level side by side (GLANCE_SHARPEN_TEST)")
                    .color(theme::accent()),
            );
        }
    });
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
                // Screen pixels per texture pixel, along the photo's width on paper.
                let tex_w = if pl.rotate {
                    t.size_vec2().y
                } else {
                    t.size_vec2().x
                };
                let scale = s * ui.ctx().pixels_per_point() * dw / (tex_w * sw).max(1.0);
                let mut mesh = egui::Mesh::with_texture(t.id_for(scale));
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
        info.push_str(&format!(" · photo {:.0} ppi", min_dpi));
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
    pub(crate) fn apply_options(
        &mut self,
        dest: &str,
        opts: Vec<PpdOption>,
        state: String,
        res: print::DriverRes,
        config: &Config,
    ) {
        self.res = res;
        self.dpi = config.print_dpi.get(dest).copied();
        self.sharpen = config.print_sharpen.get(dest).copied().unwrap_or_default();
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

    /// The options as chosen now, as (key, value).
    fn chosen(&self) -> Vec<(String, String)> {
        self.opts
            .iter()
            .zip(&self.sel)
            .map(|(o, &s)| (o.key.clone(), o.values[s].clone()))
            .collect()
    }

    /// The driver's resolution with the options chosen now (it can depend on the paper type).
    pub(crate) fn native(&self) -> Option<(u32, u32)> {
        self.res.native(&self.chosen())
    }

    /// The resolution sheets will be rendered at.
    pub(crate) fn sheet_dpi(&self) -> u32 {
        self.dpi.unwrap_or_else(|| print::sheet_dpi(self.native()))
    }

    pub(crate) fn is_mono(&self) -> bool {
        self.mono.unwrap_or(self.photos_bw)
    }

    /// Set the printer's colour option to the colour or black & white choice.
    pub(crate) fn sync_colour(&mut self) {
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
