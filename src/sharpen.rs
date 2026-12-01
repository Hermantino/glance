//! Output sharpening for prints.
//!
//! Ink spreads a little into paper, so a print looks softer than the same
//! pixels on screen. After a photo is scaled to the sheet's resolution, an
//! unsharp mask on brightness only puts that crispness back. Its size is a
//! physical one on paper, so it is worked out in pixels from the sheet's dpi,
//! made larger for matte papers (which spread ink more) and for big prints
//! (seen from further away). Only the print is touched: the screen and saved
//! files never are.
use crate::print::{self, Orient, Scale};
use image::{RgbImage, RgbaImage, imageops};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// How much to sharpen, as chosen in the print dialog.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Level {
    Off,
    Low,
    #[default]
    Standard,
    High,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Off, Level::Low, Level::Standard, Level::High];

    pub fn name(self) -> &'static str {
        match self {
            Level::Off => "Off",
            Level::Low => "Low",
            Level::Standard => "Standard",
            Level::High => "High",
        }
    }
}

/// The kind of paper surface, as far as sharpening is concerned.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paper {
    Glossy,
    /// Matte, fine-art and plain papers: ink spreads more.
    Matte,
}

impl Paper {
    pub fn name(self) -> &'static str {
        match self {
            Paper::Glossy => "glossy",
            Paper::Matte => "matte",
        }
    }
}

/// The paper surface from the chosen printer options (the paper type, e.g.
/// Epson's `PMMATT_HIGH` or a driverless printer's `photographic-matte`).
/// Unknown or absent paper types count as glossy, the gentler choice.
pub fn paper_of(options: &[(String, String)]) -> Paper {
    const MATTE: [&str; 10] = [
        "matt",
        "velvet",
        "sfine",
        "fine-art",
        "plain",
        "letterhead",
        "stationery",
        "thick",
        "env",
        "cardstock",
    ];
    let media = options
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("MediaType") || k == "media-type")
        .map(|(_, v)| v.to_ascii_lowercase());
    match media {
        Some(v) if MATTE.iter().any(|m| v.contains(m)) => Paper::Matte,
        _ => Paper::Glossy,
    }
}

/// The numbers behind the levels. Defaults are set from test prints; any of
/// them can be overridden in config.toml (see [`Overrides`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// Size of the mask (Gaussian sigma) on paper, in mm, for a 10×15 glossy print.
    pub radius_mm: f32,
    /// Strength of each level (1.0 adds the full difference from the blurred photo).
    pub low: f32,
    pub standard: f32,
    pub high: f32,
    /// Matte papers: strength and size multiplied by these.
    pub matte_amount: f32,
    pub matte_radius: f32,
    /// Differences smaller than this (in 0–255 levels) are left alone, so
    /// smooth skies and skin don't turn grainy.
    pub threshold: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            radius_mm: 0.075,
            low: 0.4,
            standard: 0.65,
            high: 1.05,
            matte_amount: 1.4,
            matte_radius: 1.3,
            threshold: 2.0,
        }
    }
}

/// Hand-set values from the `[sharpen]` table in config.toml, e.g.
///
/// ```toml
/// [sharpen]
/// standard = 0.9
/// radius_mm = 0.08
/// ```
///
/// Only what is written there replaces the built-in value, so later releases
/// can still retune the rest.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Overrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_mm: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standard: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub high: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matte_amount: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matte_radius: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f32>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The built-in tuning with these values put in (negative ones ignored).
    pub fn tuning(&self) -> Tuning {
        let d = Tuning::default();
        let pick = |o: Option<f32>, v: f32| o.filter(|x| x.is_finite() && *x >= 0.0).unwrap_or(v);
        Tuning {
            radius_mm: pick(self.radius_mm, d.radius_mm),
            low: pick(self.low, d.low),
            standard: pick(self.standard, d.standard),
            high: pick(self.high, d.high),
            matte_amount: pick(self.matte_amount, d.matte_amount),
            matte_radius: pick(self.matte_radius, d.matte_radius),
            threshold: pick(self.threshold, d.threshold),
        }
    }
}

/// Everything needed to sharpen the photos of one print job.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sharpening {
    pub level: Level,
    pub paper: Paper,
    pub tuning: Tuning,
}

/// An unsharp mask in pixels, ready to apply.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub sigma_px: f32,
    pub amount: f32,
    pub threshold: f32,
}

/// Largest change sharpening makes to a pixel, in 0–255 levels: keeps strong
/// edges from getting bright or dark halos.
const MAX_DELTA: f32 = 40.0;

impl Sharpening {
    /// The mask for a photo printed `size_mm` (w, h) big at `dpi`; None when off.
    pub fn spec(&self, dpi: f32, size_mm: (f32, f32)) -> Option<Spec> {
        let t = &self.tuning;
        let mut amount = match self.level {
            Level::Off => return None,
            Level::Low => t.low,
            Level::Standard => t.standard,
            Level::High => t.high,
        };
        let mut radius = t.radius_mm;
        if self.paper == Paper::Matte {
            amount *= t.matte_amount;
            radius *= t.matte_radius;
        }
        // Bigger prints are seen from further away: a 10×15 (180 mm across
        // the diagonal) is the reference, an A4 gets about 1.4× the size.
        let diag = size_mm.0.hypot(size_mm.1);
        radius *= (diag / 180.0).sqrt().clamp(1.0, 1.6);
        let sigma_px = radius / 25.4 * dpi;
        (amount > 0.0 && sigma_px > 0.05).then_some(Spec {
            sigma_px,
            amount,
            threshold: t.threshold,
        })
    }
}

/// Normalised Gaussian weights out to 3 sigma.
fn kernel(sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil().max(1.0) as i32;
    let w: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = w.iter().sum();
    w.into_iter().map(|x| x / sum).collect()
}

/// Separable Gaussian blur of a `w`×`h` plane, edges repeated.
fn blur(src: &[f32], w: usize, h: usize, k: &[f32]) -> Vec<f32> {
    let r = (k.len() / 2) as isize;
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &src[y * w..][..w];
        for (x, out) in row.iter_mut().enumerate() {
            *out = k
                .iter()
                .enumerate()
                .map(|(i, &kw)| {
                    let xx = (x as isize + i as isize - r).clamp(0, w as isize - 1) as usize;
                    kw * s[xx]
                })
                .sum();
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (i, &kw) in k.iter().enumerate() {
            let yy = (y as isize + i as isize - r).clamp(0, h as isize - 1) as usize;
            for (o, &s) in row.iter_mut().zip(&tmp[yy * w..][..w]) {
                *o += kw * s;
            }
        }
    });
    out
}

/// Sharpen `img` in place. Brightness only: the same change goes to all three
/// channels, so colours don't fringe and greys stay grey.
pub fn apply(img: &mut RgbImage, s: &Spec) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 {
        return;
    }
    let raw: &mut [u8] = img;
    let luma: Vec<f32> = raw
        .par_chunks(3)
        .map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
        .collect();
    let blurred = blur(&luma, w, h, &kernel(s.sigma_px));
    let t = s.threshold;
    raw.par_chunks_mut(3)
        .zip(luma.par_iter().zip(blurred.par_iter()))
        .for_each(|(p, (&y, &b))| {
            let d = y - b;
            let a = d.abs();
            // Fades in between the threshold and twice it, so there's no hard step.
            let weight = if t > 0.0 {
                ((a - t) / t).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if weight == 0.0 {
                return;
            }
            let delta = (s.amount * d * weight).clamp(-MAX_DELTA, MAX_DELTA);
            for c in p {
                *c = (*c as f32 + delta).round().clamp(0.0, 255.0) as u8;
            }
        });
}

/// Where the test sheet's strips are cut from: the most detailed part of the
/// photo, or around a point given as fractions of the printed photo (0.5, 0.5
/// is the middle).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct TestCrop(pub Option<(f32, f32)>);

impl TestCrop {
    /// From `GLANCE_SHARPEN_TEST`: unset → no test sheet; "1" → the most
    /// detailed part; "x,y" → around that point, e.g. "0.4,0.3".
    pub fn from_env() -> Option<Self> {
        Self::parse(&std::env::var("GLANCE_SHARPEN_TEST").ok()?)
    }

    fn parse(v: &str) -> Option<Self> {
        let v = v.trim();
        if v.is_empty() || v == "0" {
            return None;
        }
        let at = v.split_once(',').and_then(|(x, y)| {
            let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
            Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
        });
        Some(Self(at))
    }
}

/// A test sheet for tuning the levels on real paper: the most detailed part of
/// the photo, at the size it would print on this sheet, once per level, one
/// strip under the other, each with its label.
#[allow(clippy::too_many_arguments)]
pub fn draw_test_sheet(
    canvas: &mut RgbImage,
    photo: &RgbaImage,
    cell: [f32; 4],
    scale: Scale,
    orient: Orient,
    dpi: f32,
    base: &Sharpening,
    at: TestCrop,
) {
    // The photo is scaled as on the real print, before the strips are laid out.
    let (_, img, size) = print::fit(photo, cell, scale, orient, dpi);
    let px = |mm: f32| (mm / 25.4 * dpi).round().max(0.0) as u32;
    // At least 4 mm from the paper edge: borderless printing crops a little
    // off every side, which could cut a label in half.
    let s = (4.0 - cell[0].min(cell[1])).max(0.0);
    let [cx, cy, cw, ch] = [
        cell[0] + s,
        cell[1] + s,
        cell[2] - 2.0 * s,
        cell[3] - 2.0 * s,
    ];
    let (x0, y0) = (px(cx), px(cy));
    let (label_h, gap, inset) = (px(5.0), px(2.0), px(2.0));
    let n = Level::ALL.len() as u32;
    let strip_h = (px(ch).saturating_sub(n * label_h + (n - 1) * gap) / n).min(img.height());
    let strip_w = px(cw).min(img.width());
    if strip_w == 0 || strip_h == 0 {
        return;
    }
    let (sx, sy) = match at.0 {
        None => busiest(&img, strip_w, strip_h),
        Some((fx, fy)) => {
            let c = |f: f32, full: u32, part: u32| {
                ((f * full as f32) as u32)
                    .saturating_sub(part / 2)
                    .min(full - part)
            };
            (c(fx, img.width(), strip_w), c(fy, img.height(), strip_h))
        }
    };
    let specs = Level::ALL.map(|level| Sharpening { level, ..*base }.spec(dpi, size));
    // Sharpen a little beyond the strip, so its edges match the real print.
    let pad = specs
        .iter()
        .flatten()
        .map(|s| (4.0 * s.sigma_px).ceil() as u32 + 1)
        .max()
        .unwrap_or(0);
    let (ax, ay) = (sx.saturating_sub(pad), sy.saturating_sub(pad));
    let (bx, by) = (
        (sx + strip_w + pad).min(img.width()),
        (sy + strip_h + pad).min(img.height()),
    );
    let around = imageops::crop_imm(&img, ax, ay, bx - ax, by - ay).to_image();
    let text_scale = (label_h as f32 * 0.5 / 7.0).round().max(1.0) as u32;
    for (i, (level, spec)) in Level::ALL.iter().zip(&specs).enumerate() {
        let top = y0 + i as u32 * (label_h + strip_h + gap);
        let label = format!(
            "{} - {} - {} DPI",
            level.name(),
            base.paper.name(),
            dpi.round() as u32
        )
        .to_uppercase();
        let ty = top + label_h.saturating_sub(7 * text_scale) / 2;
        draw_text(canvas, x0 + inset, ty, text_scale, &label);
        let mut s = around.clone();
        if let Some(spec) = spec {
            apply(&mut s, spec);
        }
        let strip = imageops::crop_imm(&s, sx - ax, sy - ay, strip_w, strip_h).to_image();
        imageops::overlay(canvas, &strip, x0 as i64, (top + label_h) as i64);
    }
}

/// Top-left corner of the `w`×`h` window of `img` with the most fine detail.
fn busiest(img: &RgbImage, w: u32, h: u32) -> (u32, u32) {
    let (iw, ih) = img.dimensions();
    let (fx, fy) = (iw - w, ih - h);
    let steps = 8;
    let step = ((w.min(h) / 64).max(1)) as usize;
    (0..=steps)
        .flat_map(|i| (0..=steps).map(move |j| (fx * i / steps, fy * j / steps)))
        .map(|(x, y)| {
            let g = |x: u32, y: u32| img.get_pixel(x, y).0[1] as i32;
            let mut score = 0i64;
            for yy in (y..y + h - 1).step_by(step) {
                for xx in (x..x + w - 1).step_by(step) {
                    let c = g(xx, yy);
                    score += ((g(xx + 1, yy) - c).abs() + (g(xx, yy + 1) - c).abs()) as i64;
                }
            }
            ((x, y), score)
        })
        .max_by_key(|&(_, s)| s)
        .map(|(p, _)| p)
        .unwrap_or((0, 0))
}

/// A 5×7 pixel letter, one byte per row (low 5 bits), for test sheet labels.
fn glyph(c: char) -> [u8; 7] {
    match c {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        _ => [0; 7],
    }
}

/// Black text, each glyph pixel drawn as a `scale`×`scale` square.
fn draw_text(canvas: &mut RgbImage, x: u32, y: u32, scale: u32, text: &str) {
    for (i, c) in text.chars().enumerate() {
        let gx = x + i as u32 * 6 * scale;
        for (row, bits) in glyph(c).iter().enumerate() {
            for col in 0..5 {
                if bits & (16 >> col) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (px, py) = (gx + col * scale + dx, y + row as u32 * scale + dy);
                        if px < canvas.width() && py < canvas.height() {
                            canvas.put_pixel(px, py, image::Rgb([0, 0, 0]));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(v: &str) -> Vec<(String, String)> {
        vec![("MediaType".into(), v.into())]
    }

    #[test]
    fn paper_types() {
        for v in ["PMPHOTO_NORMAL", "PLATINA_HIGH", "PSGLOS_HIGH", "LCPP_HIGH"] {
            assert_eq!(paper_of(&opts(v)), Paper::Glossy, "{v}");
        }
        for v in [
            "PMMATT_HIGH",
            "VELVET_FINE_HIGH",
            "SFINE_NORMAL",
            "PLAIN_HIGH",
        ] {
            assert_eq!(paper_of(&opts(v)), Paper::Matte, "{v}");
        }
        let ipp = |v: &str| paper_of(&[("media-type".into(), v.into())]);
        assert_eq!(ipp("photographic-glossy"), Paper::Glossy);
        assert_eq!(ipp("photographic-matte"), Paper::Matte);
        assert_eq!(ipp("stationery"), Paper::Matte);
        assert_eq!(paper_of(&[]), Paper::Glossy, "unknown paper: gentler");
    }

    fn with(level: Level, paper: Paper) -> Sharpening {
        Sharpening {
            level,
            paper,
            tuning: Tuning::default(),
        }
    }

    #[test]
    fn spec_follows_paper_size_and_dpi() {
        let small = (100.0, 150.0);
        assert!(with(Level::Off, Paper::Glossy).spec(360.0, small).is_none());
        let g = with(Level::Standard, Paper::Glossy)
            .spec(360.0, small)
            .unwrap();
        let m = with(Level::Standard, Paper::Matte)
            .spec(360.0, small)
            .unwrap();
        assert!(m.sigma_px > g.sigma_px && m.amount > g.amount);
        let at300 = with(Level::Standard, Paper::Glossy)
            .spec(300.0, small)
            .unwrap();
        assert!(
            (g.sigma_px / at300.sigma_px - 1.2).abs() < 1e-3,
            "same size on paper"
        );
        let a4 = with(Level::Standard, Paper::Glossy)
            .spec(360.0, (210.0, 297.0))
            .unwrap();
        assert!(a4.sigma_px > g.sigma_px);
        let lo = with(Level::Low, Paper::Glossy).spec(360.0, small).unwrap();
        let hi = with(Level::High, Paper::Glossy).spec(360.0, small).unwrap();
        assert!(lo.amount < g.amount && g.amount < hi.amount);
    }

    fn edge() -> RgbImage {
        RgbImage::from_fn(40, 20, |x, _| {
            if x < 20 {
                image::Rgb([80, 80, 80])
            } else {
                image::Rgb([160, 160, 160])
            }
        })
    }

    #[test]
    fn sharpens_edges_and_leaves_flat_areas() {
        let spec = with(Level::Standard, Paper::Glossy)
            .spec(360.0, (100.0, 150.0))
            .unwrap();
        let mut img = edge();
        apply(&mut img, &spec);
        let p = |x| img.get_pixel(x, 10).0;
        assert!(p(19)[0] < 80, "dark side of the edge gets darker");
        assert!(p(20)[0] > 160, "light side gets lighter");
        assert_eq!(p(2), [80, 80, 80], "flat areas untouched");
        assert_eq!(p(37), [160, 160, 160]);
        assert!(
            img.pixels().all(|p| p[0] == p[1] && p[1] == p[2]),
            "greys stay grey"
        );

        let mut flat = RgbImage::from_pixel(30, 30, image::Rgb([10, 200, 90]));
        let before = flat.clone();
        apply(&mut flat, &spec);
        assert_eq!(flat, before);
    }

    #[test]
    fn threshold_spares_fine_noise() {
        let spec = Spec {
            sigma_px: 1.0,
            amount: 1.0,
            threshold: 4.0,
        };
        // ±1 level of noise stays as it is.
        let mut img = RgbImage::from_fn(20, 20, |x, y| {
            let v = 100 + ((x + y) % 2) as u8;
            image::Rgb([v, v, v])
        });
        let before = img.clone();
        apply(&mut img, &spec);
        assert_eq!(img, before);
    }

    #[test]
    fn overrides_replace_only_what_is_set() {
        let o: Overrides = toml::from_str("standard = 1.0\nradius_mm = 0.1\nhigh = -3").unwrap();
        let t = o.tuning();
        assert_eq!(t.standard, 1.0);
        assert_eq!(t.radius_mm, 0.1);
        assert_eq!(t.high, Tuning::default().high, "negative ignored");
        assert_eq!(t.low, Tuning::default().low);
        assert!(Overrides::default().is_empty());
        assert_eq!(Overrides::default().tuning(), Tuning::default());
    }

    #[test]
    fn test_crop_from_text() {
        assert_eq!(TestCrop::parse("0"), None);
        assert_eq!(TestCrop::parse("1"), Some(TestCrop(None)));
        assert_eq!(
            TestCrop::parse("0.4, 0.3"),
            Some(TestCrop(Some((0.4, 0.3))))
        );
        assert_eq!(TestCrop::parse("2,-1"), Some(TestCrop(Some((1.0, 0.0)))));
    }

    #[test]
    fn test_sheet_has_four_different_strips() {
        // A photo with detail on the right half only.
        let photo = RgbaImage::from_fn(600, 900, |x, y| {
            let v = if x > 300 && (x / 3 + y / 3) % 2 == 0 {
                200
            } else {
                90
            };
            image::Rgba([v, v, v, 255])
        });
        let dpi = 300.0;
        let px = |mm: f32| (mm / 25.4 * dpi).round() as u32;
        let mut canvas = RgbImage::from_pixel(px(101.6), px(152.4), image::Rgb([255; 3]));
        let cell = [4.0, 4.0, 93.6, 144.4];
        let base = with(Level::Standard, Paper::Glossy);
        draw_test_sheet(
            &mut canvas,
            &photo,
            cell,
            Scale::Fill,
            Orient::Portrait,
            dpi,
            &base,
            TestCrop::default(),
        );
        let label_h = px(5.0);
        let strip_h = (px(144.4) - 4 * label_h - 3 * px(2.0)) / 4;
        let row = |i: u32| {
            let y = px(4.0) + i * (label_h + strip_h + px(2.0)) + label_h + strip_h / 2;
            (px(4.0)..px(4.0) + px(93.6))
                .map(|x| canvas.get_pixel(x, y).0[0])
                .collect::<Vec<_>>()
        };
        let rows: Vec<_> = (0..4).map(row).collect();
        for i in 1..4 {
            assert_ne!(rows[i - 1], rows[i], "strip {i} differs from the one above");
        }
        // Labels are drawn: some black in the first label band.
        let y = px(4.0) + label_h / 2;
        assert!((0..canvas.width()).any(|x| canvas.get_pixel(x, y).0 == [0, 0, 0]));
    }
}
