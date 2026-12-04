//! A scripted tour for recording the README demo, and test modes for
//! screenshots and timings (`GLANCE_DEMO=…`). Built only with `--features demo`.
use crate::App;
use crate::edit::EditParams;
use crate::edit_ui::Handle;
use eframe::egui::{self, Pos2};
use std::time::Instant;

impl App {
    /// A timed tour of the main features, for recording the README demo.
    pub(crate) fn demo_step(&mut self, ctx: &egui::Context) {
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
        // screenshots and checking dialogs (info, edit, print, printcrop, prefs, queue, quit,
        // raw, nochooser, shortcuts, error).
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
                    // The print dialog's "Crop…", pressed once the trim note shows.
                    "printcrop" => {
                        if let Some(p) = self.current().cloned() {
                            self.open_print(vec![p]);
                            if let Some(pu) = self.printing.as_mut() {
                                pu.press_crop = true;
                            }
                        }
                    }
                    "raw" => {
                        if let Some(p) = self.current().cloned() {
                            self.raw_remember = false;
                            self.raw_prompt = Some(p);
                        }
                    }
                    "nochooser" => self.no_chooser = true,
                    "shortcuts" => self.shortcuts_open = true,
                    // A problem message, which stays until closed.
                    "error" => self.set_error("Save failed: the disk is full (demo)"),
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
            2.0, 3.2, 4.4, 5.6, 7.4, 8.0, 9.0, 10.0, 14.6, 15.8, 16.6, 17.6, 18.3, 19.1, 19.8,
            20.8, 23.2, 25.0, 27.0, 29.0, 29.8,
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
            // Pick two more photos for the print queue.
            11 | 13 => self.go((self.idx + 1) % n),
            12 | 14 => self.toggle_queue(),
            // P prints the queue: stay on paper, resolution and ink levels.
            15 => self.print_shown_or_queue(false),
            // The next sheet, as clicking its thumbnail does.
            16 => {
                if let Some(pu) = self.printing.as_mut() {
                    pu.page = 1;
                }
            }
            // More print sharpening.
            17 => {
                if let Some(pu) = self.printing.as_mut() {
                    pu.sharpen = crate::sharpen::Level::High;
                }
            }
            18 => {
                // Switch to black & white: the preview turns grey.
                if let Some(pu) = self.printing.as_mut() {
                    pu.mono = Some(true);
                    pu.sync_colour();
                }
            }
            19 => self.printing = None,
            _ => {
                // The tour's edit is for show: quit without asking about it.
                self.quit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.demo.1 += 1;
    }
}
