//! Colours. glance has its own amber look; on Omarchy it follows the active
//! Omarchy theme instead, live, the way Omarchy's own apps do. Nothing here is
//! required: if the Omarchy theme files aren't there, glance stays amber.
use eframe::egui::{self, Color32, CornerRadius, Stroke};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

/// glance's own accent, used whenever no Omarchy theme is active.
pub const AMBER: Color32 = Color32::from_rgb(230, 180, 80);

static ACCENT: AtomicU32 = AtomicU32::new(pack(AMBER));
static IMAGE_BG: AtomicU32 = AtomicU32::new(pack(Color32::from_gray(16)));

const fn pack(c: Color32) -> u32 {
    u32::from_be_bytes([c.r(), c.g(), c.b(), 255])
}

fn unpack(v: u32) -> Color32 {
    let [r, g, b, _] = v.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// The current highlight colour (amber, or the Omarchy theme's accent).
pub fn accent() -> Color32 {
    unpack(ACCENT.load(Ordering::Relaxed))
}

/// Background behind photos: a darker shade of the panels.
pub fn image_bg() -> Color32 {
    unpack(IMAGE_BG.load(Ordering::Relaxed))
}

/// Colours taken from an Omarchy theme.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub accent: Color32,
    pub background: Color32,
    pub foreground: Color32,
    pub selection: Color32,
    /// Hyprland's window corner rounding, if known (Omarchy's default is 0).
    pub rounding: Option<u8>,
}

/// Where Omarchy keeps the active theme.
fn theme_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("omarchy/current/theme"))
}

fn hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    let [_, r, g, b] = v.to_be_bytes();
    Some(Color32::from_rgb(r, g, b))
}

/// Parse an Omarchy `colors.toml`.
pub fn parse_colors(text: &str) -> Option<Palette> {
    let table: toml::Table = text.parse().ok()?;
    let get = |k: &str| table.get(k).and_then(|v| v.as_str()).and_then(hex);
    let background = get("background")?;
    let foreground = get("foreground")?;
    Some(Palette {
        accent: get("accent").or_else(|| get("color4")).unwrap_or(AMBER),
        background,
        foreground,
        selection: get("selection_background").unwrap_or(background),
        rounding: None,
    })
}

/// Hyprland's `decoration:rounding`, so corners match the windows.
fn hypr_rounding() -> Option<u8> {
    let out = std::process::Command::new("hyprctl")
        .args(["getoption", "decoration:rounding", "-j"])
        .output()
        .ok()?;
    parse_rounding(&String::from_utf8_lossy(&out.stdout))
}

/// Read `"int": N` from `hyprctl getoption … -j` output.
fn parse_rounding(json: &str) -> Option<u8> {
    let rest = &json[json.find("\"int\"")? + 5..];
    let digits: String = rest
        .trim_start_matches([':', ' '])
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok().map(|i| i.min(30) as u8)
}

/// The active Omarchy theme, or None when not running on Omarchy.
pub fn read_omarchy() -> Option<Palette> {
    let text = std::fs::read_to_string(theme_dir()?.join("colors.toml")).ok()?;
    let mut p = parse_colors(&text)?;
    p.rounding = hypr_rounding();
    Some(p)
}

/// A fingerprint of the theme files; it changes whenever the theme is switched.
fn stamp() -> Option<(SystemTime, Option<SystemTime>)> {
    let dir = theme_dir()?;
    let colors = std::fs::metadata(dir.join("colors.toml"))
        .ok()?
        .modified()
        .ok()?;
    let generation = dir
        .parent()
        .and_then(|d| std::fs::metadata(d.join("theme.generation")).ok())
        .and_then(|m| m.modified().ok());
    Some((colors, generation))
}

/// Check the theme files once a second on a background thread and call
/// `changed` with the new palette after a switch. Cheap: two `stat` calls.
pub fn watch(changed: impl Fn(Option<Palette>) + Send + 'static) {
    // Not on Omarchy: nothing to follow.
    if !theme_dir()
        .and_then(|d| d.parent()?.parent().map(|p| p.is_dir()))
        .unwrap_or(false)
    {
        return;
    }
    std::thread::spawn(move || {
        let mut last = stamp();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = stamp();
            if now != last {
                last = now;
                // A theme switch rewrites several files; let it settle.
                std::thread::sleep(Duration::from_millis(150));
                changed(read_omarchy());
            }
        }
    });
}

/// A slider with a track that stands out from the panel (egui draws the track
/// in the colour of an idle button, which nearly disappears on dark themes)
/// and a round handle. Double-clicking the track puts `value` back to `default`.
pub fn slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    default: N,
    make: impl FnOnce(&mut N) -> egui::Slider<'_>,
) -> egui::Response {
    let mut response = ui
        .scope(|ui| {
            let v = ui.visuals_mut();
            let track = mix(v.panel_fill, v.widgets.noninteractive.fg_stroke.color, 0.3);
            v.widgets.inactive.bg_fill = track;
            v.widgets.inactive.fg_stroke.color = v.strong_text_color();
            ui.add(make(value).handle_shape(egui::style::HandleShape::Circle))
        })
        .inner;
    // The track only senses drags, so a click on it ends a (zero-length) drag.
    // The value box beside it senses clicks instead, so double-clicking there
    // still edits the number rather than resetting it.
    if response.drag_stopped()
        && ui.input(|i| {
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary)
        })
    {
        *value = default;
        response.mark_changed();
    }
    response
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Relative luminance, as WCAG defines it.
fn luminance(c: Color32) -> f32 {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
}

/// WCAG contrast ratio between two colours (1 to 21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The colour on the way from `from` to `to` that is nearest `from` and
/// still reaches `ratio` against each of `surfaces`; `to` if none does.
/// Lets any theme's text and controls stay readable on its own panels.
fn readable(from: Color32, to: Color32, surfaces: &[Color32], ratio: f32) -> Color32 {
    (0..=100)
        .map(|i| mix(from, to, i as f32 / 100.0))
        .find(|c| surfaces.iter().all(|s| contrast(*c, *s) >= ratio))
        .unwrap_or(to)
}

/// Text and control colours that read well on the panels and dialogs,
/// whatever the theme: body text at 7:1, secondary ("weak") text at 4.5:1
/// (WCAG AA), and radio/checkbox fills at 3:1 (WCAG's minimum for controls),
/// so an unticked option doesn't vanish into the dialog.
fn ensure_contrast(v: &mut egui::Visuals, fg: Color32) {
    let bg = v.panel_fill;
    let surfaces = [v.panel_fill, v.window_fill];
    v.widgets.noninteractive.fg_stroke.color = readable(bg, fg, &surfaces, 7.0);
    v.weak_text_color = Some(readable(bg, fg, &surfaces, 4.6));
    v.widgets.inactive.bg_fill = readable(bg, fg, &surfaces, 3.0);
}

/// Apply glance's own look (None) or an Omarchy palette.
pub fn apply(ctx: &egui::Context, palette: Option<Palette>) {
    let mut v = egui::Visuals::dark();
    match palette {
        None => {
            v.panel_fill = Color32::from_gray(24);
            // Selected options in amber too, not egui's default blue.
            v.selection.bg_fill = mix(v.panel_fill, AMBER, 0.55);
            v.selection.stroke = Stroke::new(1.0, Color32::from_gray(235));
            ACCENT.store(pack(AMBER), Ordering::Relaxed);
            IMAGE_BG.store(pack(Color32::from_gray(16)), Ordering::Relaxed);
            ensure_contrast(&mut v, Color32::from_gray(235));
        }
        Some(p) => {
            let (bg, fg) = (p.background, p.foreground);
            v.panel_fill = bg;
            v.window_fill = mix(bg, fg, 0.06);
            v.extreme_bg_color = mix(bg, Color32::BLACK, 0.35);
            v.faint_bg_color = mix(bg, fg, 0.04);
            v.code_bg_color = mix(bg, fg, 0.08);
            v.hyperlink_color = p.accent;
            v.selection.bg_fill = mix(bg, p.accent, 0.55);
            v.selection.stroke = Stroke::new(1.0, fg);
            v.window_stroke = Stroke::new(1.0, mix(bg, fg, 0.15));
            let w = &mut v.widgets;
            w.noninteractive.bg_fill = bg;
            w.noninteractive.weak_bg_fill = bg;
            w.noninteractive.bg_stroke = Stroke::new(1.0, mix(bg, fg, 0.12));
            w.noninteractive.fg_stroke = Stroke::new(1.0, mix(bg, fg, 0.8));
            for (wv, k) in [
                (&mut w.inactive, 0.10),
                (&mut w.hovered, 0.18),
                (&mut w.active, 0.26),
                (&mut w.open, 0.14),
            ] {
                wv.bg_fill = mix(bg, fg, k);
                wv.weak_bg_fill = mix(bg, fg, k);
                wv.fg_stroke = Stroke::new(1.0, fg);
            }
            w.hovered.bg_stroke = Stroke::new(1.0, mix(bg, p.accent, 0.6));
            w.active.bg_stroke = Stroke::new(1.0, p.accent);
            if let Some(r) = p.rounding {
                let small = CornerRadius::same(r.min(4));
                for wv in [
                    &mut w.noninteractive,
                    &mut w.inactive,
                    &mut w.hovered,
                    &mut w.active,
                    &mut w.open,
                ] {
                    wv.corner_radius = small;
                }
                v.window_corner_radius = CornerRadius::same(r);
                v.menu_corner_radius = small;
            }
            ACCENT.store(pack(p.accent), Ordering::Relaxed);
            IMAGE_BG.store(pack(mix(bg, Color32::BLACK, 0.3)), Ordering::Relaxed);
            ensure_contrast(&mut v, fg);
        }
    }
    ctx.set_visuals(v);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omarchy_colors() {
        let p = parse_colors(
            "accent = \"#a277ff\"\nforeground = \"#edecee\"\nbackground = \"#15141b\"\nselection_background = \"#29263c\"\ncolor4 = \"#000000\"\n",
        )
        .unwrap();
        assert_eq!(p.accent, Color32::from_rgb(0xa2, 0x77, 0xff));
        assert_eq!(p.background, Color32::from_rgb(0x15, 0x14, 0x1b));
        assert_eq!(p.selection, Color32::from_rgb(0x29, 0x26, 0x3c));
    }

    #[test]
    fn missing_or_broken_theme_means_no_palette() {
        assert!(parse_colors("").is_none());
        assert!(parse_colors("background = \"nope\"\nforeground = \"#ffffff\"").is_none());
        // No accent: falls back to color4, then amber.
        let p = parse_colors("background = \"#000000\"\nforeground = \"#ffffff\"").unwrap();
        assert_eq!(p.accent, AMBER);
    }

    #[test]
    fn reads_hyprland_rounding() {
        assert_eq!(
            parse_rounding(r#"{"option": "decoration:rounding", "int": 0, "set": true }"#),
            Some(0)
        );
        assert_eq!(
            parse_rounding(r#"{"option": "decoration:rounding", "int": 10, "set": true }"#),
            Some(10)
        );
        assert_eq!(parse_rounding("error"), None);
    }
}

#[cfg(test)]
mod slider_tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    /// Runs one frame with a slider at the top-left; returns its response rect.
    fn frame(ctx: &egui::Context, t: f64, events: Vec<Event>, v: &mut f32) -> Rect {
        let input = RawInput {
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 100.0))),
            events,
            ..Default::default()
        };
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            rect = slider(ui, v, 1.0, |v| egui::Slider::new(v, 0.0..=4.0)).rect;
        });
        // No GPU here to upload the font texture to (debug builds check this).
        out.textures_delta.clear();
        rect
    }

    fn click(p: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    fn double_click_at(ctx: &egui::Context, x_frac: f32, track: bool, v: &mut f32) {
        let r = frame(ctx, 0.0, vec![], v);
        let p = if track {
            pos2(r.left() + 10.0 + (r.width() - 80.0) * x_frac, r.center().y)
        } else {
            pos2(r.right() - 10.0, r.center().y) // value box
        };
        let mut t = 1.0;
        frame(ctx, t, vec![Event::PointerMoved(p)], v);
        for _ in 0..2 {
            t += 0.05;
            frame(ctx, t, vec![click(p, true)], v);
            t += 0.05;
            frame(ctx, t, vec![click(p, false)], v);
        }
    }

    #[test]
    fn double_click_on_track_resets() {
        let ctx = egui::Context::default();
        let mut v = 3.5;
        double_click_at(&ctx, 0.1, true, &mut v);
        assert_eq!(v, 1.0);
    }

    #[test]
    fn single_click_on_track_does_not_reset() {
        let ctx = egui::Context::default();
        let mut v = 3.5;
        let r = frame(&ctx, 0.0, vec![], &mut v);
        let p = pos2(r.left() + 20.0, r.center().y);
        frame(&ctx, 1.0, vec![Event::PointerMoved(p)], &mut v);
        frame(&ctx, 1.05, vec![click(p, true)], &mut v);
        frame(&ctx, 1.1, vec![click(p, false)], &mut v);
        assert_ne!(v, 1.0);
        assert_ne!(v, 3.5); // the click moved it
    }

    #[test]
    fn double_click_on_value_box_does_not_reset() {
        let ctx = egui::Context::default();
        let mut v = 3.5;
        double_click_at(&ctx, 0.0, false, &mut v);
        assert_eq!(v, 3.5);
    }

    /// Text and controls reach their contrast on glance's own look, a dark
    /// Omarchy theme (the olive one) and a light one.
    #[test]
    fn text_and_controls_are_readable_in_every_theme() {
        let palettes = [
            None,
            parse_colors(
                "background = \"#222222\"\nforeground = \"#c2c2b0\"\naccent = \"#78824b\"",
            ),
            parse_colors(
                "background = \"#faf4ed\"\nforeground = \"#575279\"\naccent = \"#d7827e\"",
            ),
        ];
        for p in palettes {
            let ctx = egui::Context::default();
            apply(&ctx, p);
            let v = ctx.global_style().visuals.clone();
            for s in [v.panel_fill, v.window_fill] {
                // 7:1 where the theme's own foreground allows it, AA at least.
                let text = v.widgets.noninteractive.fg_stroke.color;
                let fg = p.map_or(Color32::from_gray(235), |p| p.foreground);
                let want = contrast(fg, s).clamp(4.5, 7.0) - 0.05;
                assert!(contrast(text, s) >= want, "{p:?}: text {text:?} on {s:?}");
                let weak = v.weak_text_color();
                assert!(contrast(weak, s) >= 4.5, "{p:?}: weak {weak:?} on {s:?}");
                let fill = v.widgets.inactive.bg_fill;
                assert!(contrast(fill, s) >= 3.0, "{p:?}: control {fill:?} on {s:?}");
            }
        }
    }
}
