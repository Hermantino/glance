//! The Edit screen: crop frame, rotation knobs, light sliders, undo.
use crate::config::SaveMode;
use crate::dialog::{self, Kind};
use crate::edit::{self, EditParams, Geo};
use crate::tex::Tex;
use crate::theme;
use crate::{
    App, EDIT_MAX, ICON_CCW, ICON_CHECK, ICON_CW, ICON_EYE, ICON_PRINT, ICON_REDO, ICON_ROTATE,
    ICON_SAVE, ICON_UNDO, files,
};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, Vec2,
};
use image::RgbaImage;
use std::path::PathBuf;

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

/// "Original" in RATIOS: what Edit starts with, so a quick crop keeps the
/// photo's shape, which is the print's (a 3:2 photo stays 10×15 cm).
pub(crate) const ORIGINAL: usize = 1;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Handle {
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
pub(crate) struct Snap {
    pub(crate) params: EditParams,
    pub(crate) crop: [f32; 4],
    pub(crate) ratio: usize,
    pub(crate) ratio_portrait: bool,
    pub(crate) crop_auto: bool,
}

/// What the Edit screen asks for when one of its buttons or keys is used.
#[derive(Clone, Copy)]
enum Action {
    /// Keep the edits (Enter).
    Done,
    /// Throw away the changes (Esc).
    Cancel,
    Save,
    Print,
}

pub(crate) struct EditState {
    pub(crate) path: PathBuf,
    pub(crate) params: EditParams,
    pub(crate) base: RgbaImage,
    pub(crate) tex: Tex,
    pub(crate) tone_shown: (f32, f32),
    /// Crop in canvas pixels of `base`.
    pub(crate) crop: [f32; 4],
    pub(crate) crop_auto: bool,
    pub(crate) ratio: usize,
    pub(crate) ratio_portrait: bool,
    /// Handle, crop at drag start, pointer at drag start (canvas), angle at drag start.
    pub(crate) drag: Option<(Handle, [f32; 4], Pos2, f32)>,
    /// Full-resolution image size, before quarter turns.
    pub(crate) full: (f32, f32),
    /// The unedited photo, for the before/after comparison.
    pub(crate) orig_tex: Tex,
    /// Showing the original (held B key or compare button).
    pub(crate) before: bool,
    /// Before/after forced on by the demo tour.
    pub(crate) hold_before: bool,
    pub(crate) history: edit::History<Snap>,
    /// This photo can only be saved as a JPEG copy (RAW, HEIF, 16-bit).
    pub(crate) copy_only: bool,
    /// The shape of the print it was opened for ("Crop…" in the print
    /// dialog): a name and w/h, offered after the usual ratios.
    pub(crate) print_ratio: Option<(String, f32)>,
}

/// What Save will do with the photo being edited.
#[derive(Clone, Copy)]
enum SaveAs {
    /// RAW, HEIF or 16-bit: always a JPEG copy, whatever Preferences say.
    JpegCopy,
    Mode(SaveMode),
}

impl SaveAs {
    /// The Save button's label, and its tooltip.
    fn describe(self) -> (&'static str, &'static str) {
        match self {
            SaveAs::JpegCopy => (
                "Save a JPEG copy",
                "This kind of file is always saved as a JPEG copy next to it; the original isn't touched",
            ),
            SaveAs::Mode(SaveMode::Copy) => (
                "Save a copy",
                "Saves name-edit next to the photo; the original isn't touched (change in Preferences)",
            ),
            SaveAs::Mode(SaveMode::OverwriteBackup) => (
                "Overwrite, keep original",
                "Replaces the photo; the original is kept in the .originals folder (change in Preferences)",
            ),
            SaveAs::Mode(SaveMode::Overwrite) => (
                "Overwrite the original",
                "Replaces the photo, with no backup (change in Preferences)",
            ),
        }
    }
}

/// The Save button's label and tooltip for a photo, as Edit and the toolbar show it.
pub(crate) fn save_label(copy_only: bool, mode: SaveMode) -> (&'static str, &'static str) {
    if copy_only {
        SaveAs::JpegCopy
    } else {
        SaveAs::Mode(mode)
    }
    .describe()
}

impl App {
    pub(crate) fn start_edit(&mut self) {
        let (Some(path), Some(e)) = (self.current().cloned(), self.current_entry()) else {
            return;
        };
        let base = if e.img.width().max(e.img.height()) > EDIT_MAX {
            files::shrink(image::DynamicImage::ImageRgba8((*e.img).clone()), EDIT_MAX).into_rgba8()
        } else {
            (*e.img).clone()
        };
        let params = self.edits.get(&path).copied().unwrap_or_default();
        // (Looks inside TIFF/PNG files for 16 bits: once, here, not every frame.)
        let copy_only = files::read_only_format(&path);
        let tex = Tex::new(&self.ctx, "edit", &base);
        let orig_tex = Tex::new(&self.ctx, "edit-orig", &base);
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
            copy_only,
            print_ratio: None,
        });
        if let Some(st) = self.editing.as_mut() {
            // Keep the photo's own shape, unless an earlier crop has another
            // one: then Free, so that crop isn't pushed into a new shape.
            st.ratio = ORIGINAL;
            if !st.crop_has_aspect() {
                st.ratio = 0;
            }
            // Undo history starts from the state the photo opened with.
            st.history = edit::History::new(st.snap());
        }
    }

    /// Store the edit session's params for its image.
    pub(crate) fn commit_edit(&mut self) -> Option<(PathBuf, EditParams)> {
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

    pub(crate) fn edit_ui(&mut self, ui: &mut egui::Ui) {
        let mut action = None::<Action>;
        {
            let ctx = ui.ctx().clone();
            let st = self.editing.as_mut().unwrap();
            if !ctx.egui_wants_keyboard_input() {
                ctx.input(|i| {
                    if i.key_pressed(Key::Escape) {
                        action = Some(Action::Cancel);
                    }
                    if i.key_pressed(Key::Enter) {
                        action = Some(Action::Done);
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
            let save = if st.copy_only {
                SaveAs::JpegCopy
            } else {
                SaveAs::Mode(self.config.save_mode)
            };
            let thirds = &mut self.config.thirds;
            egui::Panel::right("tools")
                .exact_size(300.0)
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    // Slider + its value box must fit the panel: 300 - margins - value box.
                    ui.spacing_mut().slider_width = 196.0;
                    ui.set_max_width(284.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        action = st.tools(ui, thirds, save).or(action);
                    });
                });
            egui::CentralPanel::default().show(ui, |ui| st.canvas(ui, *thirds));
            // A settled change (nothing being dragged) becomes one undo step.
            // Wait out the double-click window first: the first click of a
            // double-click on a slider moves it, the second resets it, and
            // that should undo as one step, not two.
            let window = ctx.options(|o| o.input_options.max_double_click_delay) as f32;
            let (down, since_click) =
                ctx.input(|i| (i.pointer.any_down(), i.pointer.time_since_last_click()));
            if !down {
                if since_click < window {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f32(
                        window - since_click + 0.01,
                    ));
                } else {
                    st.history.record(st.snap());
                }
            }
            st.refresh_tone(&ctx);
        }
        // Opened from the print dialog's "Crop…": back to it when done.
        let resume = if action.is_some() {
            self.print_paused.take()
        } else {
            None
        };
        match action {
            Some(Action::Cancel) => self.editing = None,
            Some(Action::Done) => {
                self.commit_edit();
            }
            Some(Action::Save) => {
                if let Some((p, params)) = self.commit_edit() {
                    self.save(p, params);
                }
            }
            Some(Action::Print) => {
                if let Some((p, _)) = self.commit_edit()
                    && resume.is_none()
                {
                    self.open_print(vec![p]);
                }
            }
            None => {}
        }
        if let Some(pu) = resume {
            self.printing = Some(pu);
        }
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

    /// The ratio at `i`: the usual ones, then the print's shape if any.
    fn ratio_entry(&self, i: usize) -> (&str, f32) {
        match (RATIOS.get(i), &self.print_ratio) {
            (Some(&(name, r)), _) => (name, r),
            (None, Some((name, r))) => (name.as_str(), *r),
            (None, None) => RATIOS[0],
        }
    }

    /// Choose the print's shape (w/h, as the photo reads) and fit the crop to it.
    pub(crate) fn crop_for_print(&mut self, name: String, aspect: f32) {
        self.print_ratio = Some((name, aspect.min(1.0 / aspect)));
        self.ratio = RATIOS.len();
        self.ratio_portrait = aspect <= 1.0;
        self.crop_auto = true;
        self.refit(false);
        // Opening with the print's shape is the starting point, not a step to undo.
        self.history = edit::History::new(self.snap());
    }

    fn aspect(&self) -> Option<f32> {
        let r = self.ratio_entry(self.ratio).1;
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

    /// The crop frame already has the chosen ratio's shape (to within 0.5%),
    /// or no ratio is chosen.
    fn crop_has_aspect(&self) -> bool {
        self.aspect()
            .is_none_or(|a| ((self.crop[2] / self.crop[3]) / a - 1.0).abs() < 0.005)
    }

    /// The crop frame takes in the whole (turned) photo, to within half a pixel.
    fn crop_is_whole_canvas(&self) -> bool {
        let g = self.geo();
        let [x, y, w, h] = self.crop;
        x.abs() < 0.5 && y.abs() < 0.5 && (w - g.cw).abs() < 0.5 && (h - g.ch).abs() < 0.5
    }

    pub(crate) fn committed_params(&self) -> EditParams {
        let mut p = self.params;
        let g = self.geo();
        let [x, y, w, h] = self.crop;
        p.crop = if p.angle == 0.0 && self.crop_is_whole_canvas() {
            None
        } else {
            Some([x / g.cw, y / g.ch, w / g.cw, h / g.ch])
        };
        p
    }

    /// Re-fit the crop after the rotation or ratio changed.
    pub(crate) fn refit(&mut self, reset: bool) {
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
        self.tex.set(&img);
        self.tone_shown = want;
        ctx.request_repaint();
    }

    fn tools(&mut self, ui: &mut egui::Ui, thirds: &mut bool, save: SaveAs) -> Option<Action> {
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
            .selected_text(self.ratio_entry(self.ratio).0.to_string())
            .show_ui(ui, |ui| {
                let n = RATIOS.len() + usize::from(self.print_ratio.is_some());
                for i in 0..n {
                    let name = self.ratio_entry(i).0.to_string();
                    ui.selectable_value(&mut self.ratio, i, name);
                }
            });
        let r = self.ratio_entry(self.ratio).1;
        if r > 0.0 && r != 1.0 {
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
            self.ratio = ORIGINAL;
            self.crop_auto = true;
            self.refit(true);
        }
        ui.checkbox(thirds, "Rule-of-thirds guides");

        ui.add_space(12.0);
        ui.heading("Rotate");
        let old_angle = self.params.angle;
        let old_q = self.params.quarter;
        theme::slider(ui, &mut self.params.angle, 0.0, |v| {
            egui::Slider::new(v, -45.0..=45.0)
                .step_by(0.1)
                .fixed_decimals(1)
                .suffix("°")
        });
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
        theme::slider(ui, &mut self.params.exposure, 0.0, |v| {
            egui::Slider::new(v, -3.0..=3.0)
                .step_by(0.05)
                .fixed_decimals(2)
        });
        ui.label("Gamma (midtones)");
        theme::slider(ui, &mut self.params.gamma, 1.0, |v| {
            egui::Slider::new(v, 0.4..=2.5)
                .step_by(0.01)
                .logarithmic(true)
                .fixed_decimals(2)
        });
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
            self.ratio = ORIGINAL;
            self.crop_auto = true;
            self.refit(true);
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        // Save says what it will do, so the Preferences setting needn't be remembered.
        let (save_label, save_hint) = save.describe();
        let wide = Vec2::new(284.0, 30.0);
        if ui
            .add(egui::Button::new(format!("{ICON_SAVE}  {save_label}")).min_size(wide))
            .on_hover_text(save_hint)
            .clicked()
        {
            action = Some(Action::Save);
        }
        if ui
            .add(egui::Button::new(format!("{ICON_PRINT}  Print…")).min_size(wide))
            .clicked()
        {
            action = Some(Action::Print);
        }
        ui.add_space(6.0);
        // Like the dialogs: Cancel, then the main button on the right.
        ui.horizontal(|ui| {
            let half = Vec2::new(138.0, 30.0);
            if ui
                .add(dialog::button("Cancel", Kind::Cancel).min_size(half))
                .on_hover_text("Discard changes (Esc)")
                .clicked()
            {
                action = Some(Action::Cancel);
            }
            if ui
                .add(dialog::button(format!("{ICON_CHECK} Done"), Kind::Main).min_size(half))
                .on_hover_text("Keep the edits (Enter)")
                .clicked()
            {
                action = Some(Action::Done);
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
            let ppp = ui.ctx().pixels_per_point();
            painter.image(
                self.orig_tex.id_for(k * ppp),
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
        let ppp = ui.ctx().pixels_per_point();
        let mut mesh = egui::Mesh::with_texture(self.tex.id_for(s * ppp));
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
        let [px, py] = if self.crop_is_whole_canvas() {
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
