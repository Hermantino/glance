//! A screenshot tour of every screen, rendered offscreen with egui_kittest:
//! no window opens, and keys are pressed inside the test, not on the desktop.
//!
//! ```sh
//! GLANCE_TOUR_PHOTOS=/folder/with/photos GLANCE_TOUR_OUT=/tmp/shots \
//!   XDG_CONFIG_HOME=/tmp/cfg XDG_STATE_HOME=/tmp/nostate \
//!   cargo test ui_tour -- --ignored --nocapture
//! ```
//! The folder should hold a few JPEGs and one JPEG + RAW pair. Point
//! XDG_CONFIG_HOME at a copy of the config: the print dialog saves to it.
//! `GLANCE_TOUR_ONLY=05,12` takes only the screens whose names start so.
//! Nothing is printed or saved: the tour never presses Print or Save.
use crate::App;
use crate::edit::EditParams;
use eframe::egui::{self, Key, Modifiers, Pos2, Vec2};
use egui_kittest::Harness;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Let background work (decoding, printer queries) arrive: step frames for `secs`.
fn settle(h: &mut Harness<'_, App>, secs: f32) {
    let end = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < end {
        step(h);
        std::thread::sleep(Duration::from_millis(30));
    }
    step(h);
}

/// One frame, with a real GPU's texture limit (the harness says 2048, which
/// a display copy of a photo outgrows).
fn step(h: &mut Harness<'_, App>) {
    h.input_mut().max_texture_side = Some(8192);
    h.step();
}

fn shot(h: &mut Harness<'_, App>, out: &Path, name: &str) {
    let img = h.render().expect("render");
    let p = out.join(format!("{name}.png"));
    img.save(&p).expect("save png");
    eprintln!("wrote {}", p.display());
}

fn press(h: &mut Harness<'_, App>, key: Key) {
    press_mod(h, Modifiers::NONE, key);
}

fn press_mod(h: &mut Harness<'_, App>, m: Modifiers, key: Key) {
    h.key_press_modifiers(m, key);
    step(h);
    step(h);
}

fn click_at(h: &mut Harness<'_, App>, pos: Pos2) {
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        step(h);
    }
    step(h);
}

fn open(size: Vec2, photo: &Path) -> Harness<'static, App> {
    let photo = photo.to_path_buf();
    let mut h = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(std::env::var("GLANCE_TOUR_PPP").map_or(1.0, |v| v.parse().unwrap()))
        .wgpu()
        .build_eframe(move |cc| App::new(cc, Some(photo)));
    step(&mut h);
    // Printers and the first photo.
    settle(&mut h, 3.0);
    h
}

/// Space on the first three photos (the queue), coming back to the first.
fn queue_three(h: &mut Harness<'_, App>) {
    for _ in 0..3 {
        press(h, Key::Space);
        press(h, Key::ArrowRight);
        settle(h, 0.6);
    }
    press(h, Key::Home);
    settle(h, 1.0);
}

#[test]
#[ignore]
fn ui_tour() {
    let (Some(dir), Some(out)) = (
        std::env::var_os("GLANCE_TOUR_PHOTOS").map(PathBuf::from),
        std::env::var_os("GLANCE_TOUR_OUT").map(PathBuf::from),
    ) else {
        eprintln!("set GLANCE_TOUR_PHOTOS and GLANCE_TOUR_OUT");
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::var("GLANCE_TOUR_ONLY").ok();
    let want = |name: &str| {
        only.as_deref()
            .is_none_or(|o| o.split(',').any(|w| name.starts_with(w)))
    };
    let mut jpegs: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")))
        .collect();
    jpegs.sort();
    let first = jpegs[0].clone();
    // The JPEG that has a RAW next to it.
    let with_raw = jpegs
        .iter()
        .find(|p| {
            ["RAF", "raf", "ORF", "NEF", "CR3", "ARW", "DNG"]
                .iter()
                .any(|e| p.with_extension(e).exists())
        })
        .cloned();
    let w = std::env::var("GLANCE_TOUR_SIZE").ok();
    let size = match w.as_deref().and_then(|s| s.split_once('x')) {
        Some((a, b)) => Vec2::new(a.parse().unwrap(), b.parse().unwrap()),
        None => Vec2::new(1440.0, 900.0),
    };

    if want("01") {
        // Browsing: toolbar, photo, status bar, then the panels and zoom.
        let mut h = open(size, &first);
        // RAW+JPEG pairs are listed once.
        let raws = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| crate::files::is_raw(&e.path()))
            .count();
        let all = crate::files::list_dir(&dir).len();
        assert_eq!(
            h.state().files.len(),
            all - raws.min(1),
            "the RAW twin isn't listed"
        );
        shot(&mut h, &out, "01-browse");
        press(&mut h, Key::I);
        settle(&mut h, 0.5);
        shot(&mut h, &out, "02-details");
        press(&mut h, Key::I);
        press(&mut h, Key::Num1);
        settle(&mut h, 2.5);
        shot(&mut h, &out, "03-zoom-100");
        press(&mut h, Key::Num0);
        press(&mut h, Key::F1);
        settle(&mut h, 0.3);
        shot(&mut h, &out, "04-shortcuts");
    }
    if want("05") {
        // The queue badge: shown over the photo on hover, a click adds the
        // photo (and a second click takes it out again).
        let mut h = open(size, &first);
        h.hover_at(Pos2::new(size.x / 2.0, size.y / 2.0));
        settle(&mut h, 0.3);
        shot(&mut h, &out, "05a-badge-on-hover");
        let badge = Pos2::new(60.0, 60.0);
        h.hover_at(badge);
        settle(&mut h, 0.8);
        shot(&mut h, &out, "05b-badge-hovered");
        click_at(&mut h, badge);
        assert_eq!(
            h.state().queue.len(),
            1,
            "a click on the badge queues the photo"
        );
        settle(&mut h, 0.3);
        shot(&mut h, &out, "05c-badge-queued");
        click_at(&mut h, badge);
        assert!(h.state().queue.is_empty(), "a second click takes it out");
        h.remove_cursor();
        settle(&mut h, 0.3);
        // The print queue, empty: the toolbar button opens it.
        h.state_mut().queue_open = true;
        settle(&mut h, 0.3);
        shot(&mut h, &out, "05-queue-empty");
        h.state_mut().queue_open = false;
        // Three photos picked with Space; the toast and the badge.
        queue_three(&mut h);
        shot(&mut h, &out, "06-queue-picked-closed");
        h.state_mut().queue_open = true;
        settle(&mut h, 0.5);
        shot(&mut h, &out, "07-queue-open");
        // P with a queue prints the queue; the dialog can switch to this photo.
        h.state_mut().queue_open = false;
        press(&mut h, Key::P);
        settle(&mut h, 2.5);
        let n = |h: &Harness<'_, App>| h.state().printing.as_ref().map(|p| p.items.len());
        assert_eq!(n(&h), Some(3), "P with three queued prints the three");
        shot(&mut h, &out, "08-p-with-queue");
        // The batch row under the preview (laid out for 1440×900): hover the
        // second photo, then leave it out of this print with its ×.
        if size == Vec2::new(1440.0, 900.0) {
            h.hover_at(Pos2::new(376.0, 650.0));
            settle(&mut h, 0.8);
            shot(&mut h, &out, "08a-batch-hover");
            click_at(&mut h, Pos2::new(392.0, 635.0));
            settle(&mut h, 0.5);
            assert_eq!(n(&h), Some(2), "× leaves a photo out of the print");
            assert_eq!(h.state().queue.len(), 3, "but not out of the queue");
            h.remove_cursor();
            shot(&mut h, &out, "08b-batch-dropped");
        }
        if let Some(c) = h
            .state_mut()
            .printing
            .as_mut()
            .and_then(|p| p.choice.as_mut())
        {
            c.only_this = true;
        }
        // The switch reacts to its own click; set it as a click would.
        if let Some(pu) = h.state_mut().printing.as_mut() {
            let this = pu.choice.as_ref().unwrap().this.clone();
            pu.items = vec![this];
        }
        settle(&mut h, 1.5);
        assert_eq!(n(&h), Some(1));
        shot(&mut h, &out, "09-p-switched-to-this");
        press(&mut h, Key::Escape);
        settle(&mut h, 0.3);
        assert_eq!(n(&h), None, "Esc closes the print dialog");
        // P on a photo that isn't in the queue: still the queue, with the switch.
        press(&mut h, Key::End);
        settle(&mut h, 1.0);
        press(&mut h, Key::P);
        settle(&mut h, 2.0);
        assert_eq!(n(&h), Some(3));
        shot(&mut h, &out, "10-p-current-not-queued");
        press(&mut h, Key::Escape);
        settle(&mut h, 0.3);
        // Shift+P: only the photo on screen.
        press_mod(&mut h, Modifiers::SHIFT, Key::P);
        settle(&mut h, 2.0);
        assert_eq!(n(&h), Some(1), "Shift+P prints only this photo");
        assert!(h.state().printing.as_ref().unwrap().choice.is_none());
        shot(&mut h, &out, "10b-shift-p-this");
    }
    if want("10c") {
        // After a batch goes to the printer: while CUPS prints it, its photos
        // are marked in the queue and P on another photo prints just that one;
        // once printed they leave the queue. (Jobs simulated: nothing prints.)
        let n = |h: &Harness<'_, App>| h.state().printing.as_ref().map(|p| p.items.len());
        let mut h = open(size, &first);
        queue_three(&mut h);
        let batch = h.state().queue.clone();
        let tx = h.state().tx.clone();
        tx.send(crate::Msg::Printed(Ok("3 sheets".into()), batch.clone()))
            .unwrap();
        settle(&mut h, 0.3);
        assert_eq!(
            h.state().waiting().len(),
            0,
            "a batch being printed isn't offered again"
        );
        press(&mut h, Key::End);
        settle(&mut h, 1.0);
        h.state_mut().queue_open = true;
        settle(&mut h, 1.0);
        shot(&mut h, &out, "10c-printing");
        h.state_mut().queue_open = false;
        settle(&mut h, 0.3);
        press(&mut h, Key::P);
        settle(&mut h, 2.0);
        assert_eq!(
            n(&h),
            Some(1),
            "P prints the new photo, not the batch again"
        );
        shot(&mut h, &out, "10d-p-while-printing");
        press(&mut h, Key::Escape);
        settle(&mut h, 0.5);
        // One photo's job was cancelled, the other two printed.
        tx.send(crate::Msg::PrintDone(
            batch[..1].to_vec(),
            Err("was cancelled".into()),
        ))
        .unwrap();
        tx.send(crate::Msg::PrintDone(batch[1..].to_vec(), Ok(())))
            .unwrap();
        settle(&mut h, 0.5);
        assert_eq!(
            h.state().queue,
            batch[..1],
            "printed photos leave the queue"
        );
        assert!(h.state().in_print.is_empty());
        h.state_mut().queue_open = true;
        settle(&mut h, 1.0);
        shot(&mut h, &out, "10e-printed");
    }
    if want("11") {
        // Single-photo print dialog, then Crop… from the trim note.
        let mut h = open(size, &first);
        press(&mut h, Key::P);
        settle(&mut h, 3.0);
        shot(&mut h, &out, "11-print-one");
        if let Some(pu) = h.state_mut().printing.as_mut() {
            pu.press_crop = true;
        }
        settle(&mut h, 2.0);
        shot(&mut h, &out, "12-print-crop");
    }
    if want("13") {
        // Editing: straight in, then with a crop ratio and changes.
        let mut h = open(size, &first);
        press(&mut h, Key::E);
        settle(&mut h, 1.0);
        let ratio = |h: &Harness<'_, App>| h.state().editing.as_ref().map(|st| st.ratio);
        assert_eq!(
            ratio(&h),
            Some(crate::edit_ui::ORIGINAL),
            "Edit starts in Original"
        );
        shot(&mut h, &out, "13-edit");
        if let Some(st) = h.state_mut().editing.as_mut() {
            st.params.angle = 1.5;
            st.params.exposure = 0.3;
            // Straightened in the photo's own shape (whatever the photo is).
            st.ratio = crate::edit_ui::ORIGINAL;
            st.crop_auto = true;
            st.refit(false);
        }
        settle(&mut h, 1.0);
        shot(&mut h, &out, "14-edit-changed");
        press(&mut h, Key::Enter);
        settle(&mut h, 1.5);
        shot(&mut h, &out, "15-after-edit");
        // Edit again: that crop is the photo's own shape, so
        // Original. Square it and come back: another shape, so Free (its
        // crop isn't pushed back to the photo's shape on the next drag).
        press(&mut h, Key::E);
        settle(&mut h, 1.0);
        assert_eq!(
            ratio(&h),
            Some(crate::edit_ui::ORIGINAL),
            "same shape: Original"
        );
        let before = h
            .state()
            .edits
            .get(&h.state().current().cloned().unwrap())
            .copied();
        if let Some(st) = h.state_mut().editing.as_mut() {
            st.ratio = 2;
            st.crop_auto = true;
            st.refit(false);
        }
        settle(&mut h, 0.5);
        press(&mut h, Key::Enter);
        settle(&mut h, 1.5);
        press(&mut h, Key::E);
        settle(&mut h, 1.0);
        assert_eq!(ratio(&h), Some(0), "a crop of another shape opens in Free");
        shot(&mut h, &out, "15a-re-edit-free");
        // Back to the straightened edit the rest of the tour expects.
        press(&mut h, Key::Escape);
        settle(&mut h, 0.5);
        let p = h.state().current().cloned().unwrap();
        h.state_mut().edits.insert(p, before.unwrap());
        settle(&mut h, 1.0);
        // Quit with that edit unsaved.
        h.state_mut().quit_prompt = true;
        settle(&mut h, 0.3);
        shot(&mut h, &out, "16-quit-unsaved");
        h.state_mut().quit_prompt = false;
        settle(&mut h, 0.3);
        // Ctrl+S saves it (a copy, in the tour's folder of copies).
        press_mod(&mut h, Modifiers::COMMAND, Key::S);
        settle(&mut h, 4.0);
        let p = h.state().current().cloned().unwrap();
        assert_eq!(
            h.state().saved.get(&p),
            h.state().edits.get(&p),
            "Ctrl+S saved the edit"
        );
        shot(&mut h, &out, "16b-saved");
    }
    if want("17") {
        let mut h = open(size, &first);
        h.state_mut().prefs_open = true;
        settle(&mut h, 0.3);
        shot(&mut h, &out, "17-prefs");
        h.state_mut().prefs_open = false;
        h.state_mut()
            .set_error("Save failed: the disk is full (tour)");
        settle(&mut h, 0.3);
        shot(&mut h, &out, "18-error");
        h.state_mut().no_chooser = true;
        settle(&mut h, 0.3);
        shot(&mut h, &out, "19-no-chooser");
    }
    if want("20")
        && let Some(p) = &with_raw
    {
        let mut h = open(size, p);
        shot(&mut h, &out, "20-raw-pair");
        let raw = ["RAF", "raf", "ORF", "NEF", "CR3", "ARW", "DNG"]
            .iter()
            .map(|e| p.with_extension(e))
            .find(|r| r.exists());
        h.state_mut().raw_remember = false;
        h.state_mut().raw_prompt = raw;
        settle(&mut h, 0.3);
        shot(&mut h, &out, "21-raw-prompt");
    }
    if want("22") {
        // A small window: does the toolbar still fit?
        let mut h = open(Vec2::new(960.0, 640.0), &first);
        let e = EditParams {
            exposure: 0.3,
            ..Default::default()
        };
        let p = first.clone();
        h.state_mut().edits.insert(p.clone(), e);
        h.state_mut().render_edited(p);
        queue_three(&mut h);
        settle(&mut h, 0.5);
        shot(&mut h, &out, "22-small-window");
        press(&mut h, Key::E);
        settle(&mut h, 1.0);
        shot(&mut h, &out, "23-small-edit");
    }
}

/// Records the README demo offscreen: the scripted tour (`--features demo`)
/// runs in the harness on wall-clock time, and frames are captured about 12
/// times a second with their real times, so nothing of the desktop can end
/// up in a frame. GLANCE_DEMO_PHOTOS (a photo or folder) and GLANCE_DEMO_OUT
/// are required; GLANCE_TOUR_SIZE sets the window (1150x720).
#[cfg(feature = "demo")]
#[test]
#[ignore]
fn demo_record() {
    let (Some(start), Some(out)) = (
        std::env::var_os("GLANCE_DEMO_PHOTOS").map(PathBuf::from),
        std::env::var_os("GLANCE_DEMO_OUT").map(PathBuf::from),
    ) else {
        eprintln!("set GLANCE_DEMO_PHOTOS and GLANCE_DEMO_OUT");
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let size = std::env::var("GLANCE_TOUR_SIZE")
        .ok()
        .map_or(Vec2::new(1150.0, 720.0), |s| {
            let (w, h) = s.split_once('x').unwrap();
            Vec2::new(w.parse().unwrap(), h.parse().unwrap())
        });
    let mut h = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_eframe(move |cc| App::new(cc, Some(start)));
    let t0 = Instant::now();
    let mut frames: Vec<(f32, image::RgbaImage)> = Vec::new();
    let mut next = 0.0;
    // The tour ends at 29.8 s.
    while t0.elapsed().as_secs_f32() < 29.7 {
        step(&mut h);
        let t = t0.elapsed().as_secs_f32();
        if t >= next {
            frames.push((t, h.render().expect("render")));
            next += 1.0 / 12.0;
        } else {
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    // Each frame lasts until the next one; a list for ffmpeg's concat.
    let mut list = String::new();
    for (i, (t, img)) in frames.iter().enumerate() {
        let name = format!("f{i:04}.png");
        img.save(out.join(&name)).unwrap();
        let end = frames.get(i + 1).map_or(t + 1.0 / 12.0, |f| f.0);
        list += &format!("file '{name}'\nduration {:.4}\n", end - t);
    }
    std::fs::write(out.join("frames.txt"), list).unwrap();
    eprintln!(
        "{} frames in {:.1} s",
        frames.len(),
        t0.elapsed().as_secs_f32()
    );
}

/// The README screenshots (browse with Details, Edit, a batch print),
/// rendered offscreen. GLANCE_SHOTS_PHOTO (the photo to show; its folder is
/// queued for the print) and GLANCE_SHOTS_OUT are required.
#[test]
#[ignore]
fn readme_shots() {
    let (Some(photo), Some(out)) = (
        std::env::var_os("GLANCE_SHOTS_PHOTO").map(PathBuf::from),
        std::env::var_os("GLANCE_SHOTS_OUT").map(PathBuf::from),
    ) else {
        eprintln!("set GLANCE_SHOTS_PHOTO and GLANCE_SHOTS_OUT");
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let size = std::env::var("GLANCE_TOUR_SIZE")
        .ok()
        .map_or(Vec2::new(1261.0, 720.0), |s| {
            let (w, h) = s.split_once('x').unwrap();
            Vec2::new(w.parse().unwrap(), h.parse().unwrap())
        });
    let mut h = open(size, &photo);
    let photo = std::fs::canonicalize(&photo).unwrap_or(photo);
    h.state_mut().info_open = true;
    settle(&mut h, 1.0);
    shot(&mut h, &out, "browse");
    h.state_mut().info_open = false;
    h.state_mut().start_edit();
    if let Some(st) = h.state_mut().editing.as_mut() {
        st.params.angle = 1.5;
        st.params.exposure = 0.3;
        st.ratio = 3;
        st.ratio_portrait = false;
        st.crop_auto = true;
        st.refit(false);
    }
    settle(&mut h, 1.5);
    shot(&mut h, &out, "edit");
    press(&mut h, Key::Escape);
    settle(&mut h, 0.5);
    // A batch: every photo of the folder queued, the one shown first, then P.
    let mut all = h.state().files.clone();
    all.sort_by_key(|p| *p != photo);
    h.state_mut().queue = all;
    press(&mut h, Key::P);
    settle(&mut h, 3.0);
    shot(&mut h, &out, "print");
}
