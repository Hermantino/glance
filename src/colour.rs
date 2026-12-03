//! Photos made in a wider colour space than sRGB: Display P3 from phones,
//! Adobe RGB from cameras set to it. Screens and printers here are treated as
//! sRGB, so such a photo is converted to sRGB for showing and printing (shown
//! as-is it looks dull). Saving keeps the photo's own colours and profile.
use image::RgbaImage;
use moxcms::{ColorProfile, DataColorSpace, Layout, ProfileText, TransformOptions};
use rayon::prelude::*;

/// Where a photo's colours were said to be.
pub enum Source {
    /// An embedded ICC profile.
    Icc(Vec<u8>),
    /// Marked in the camera's EXIF (no profile embedded).
    AdobeRgb,
    /// From a HEIF's colour description (nclx) rather than a profile.
    DisplayP3,
    Bt2020,
}

/// A colour space to convert from: not sRGB, and one glance can convert.
pub struct Profile {
    cms: ColorProfile,
    /// Its name, for the Details panel (e.g. "Display P3").
    pub name: String,
}

impl Profile {
    /// None for sRGB (nothing to do) and for profiles that aren't RGB or
    /// can't be read: those photos are shown as before.
    pub fn new(src: Source) -> Option<Profile> {
        let (cms, name) = match src {
            Source::Icc(bytes) => {
                let cms = ColorProfile::new_from_slice(&bytes).ok()?;
                // Known spaces by their primaries: profile names can be long
                // ("DCI-P3 D65 Gamut with sRGB Transfer" is Display P3).
                let name = known_name(&cms)
                    .map(str::to_string)
                    .or_else(|| description(&cms))
                    .unwrap_or_else(|| "embedded profile".into());
                (cms, name)
            }
            Source::AdobeRgb => (ColorProfile::new_adobe_rgb(), "Adobe RGB".into()),
            Source::DisplayP3 => (ColorProfile::new_display_p3(), "Display P3".into()),
            Source::Bt2020 => (ColorProfile::new_bt2020(), "Rec. 2020".into()),
        };
        (cms.color_space == DataColorSpace::Rgb && !is_srgb(&cms)).then_some(Profile { cms, name })
    }

    /// Convert `img` to sRGB in place, on all cores. Colours outside sRGB are
    /// brought to the nearest it can show (relative colorimetric, as browsers do).
    pub fn to_srgb(&self, img: &mut RgbaImage) {
        let Ok(t) = self.cms.create_transform_8bit(
            Layout::Rgba,
            &ColorProfile::new_srgb(),
            Layout::Rgba,
            TransformOptions::default(),
        ) else {
            return;
        };
        // 64 rows a piece: large enough to be cheap, small enough to share out.
        let piece = (img.width() as usize * 4 * 64).max(4);
        img.as_mut().par_chunks_mut(piece).for_each(|chunk| {
            let src = chunk.to_vec();
            let _ = t.transform(&src, chunk);
        });
    }
}

/// Same primaries (to within ICC rounding).
fn same_primaries(p: &ColorProfile, s: &ColorProfile) -> bool {
    let near = |a: moxcms::Xyzd, b: moxcms::Xyzd| {
        (a.x - b.x).abs() < 0.003 && (a.y - b.y).abs() < 0.003 && (a.z - b.z).abs() < 0.003
    };
    near(p.red_colorant, s.red_colorant)
        && near(p.green_colorant, s.green_colorant)
        && near(p.blue_colorant, s.blue_colorant)
}

/// Same primaries as sRGB (a profile that is sRGB under another name, as
/// many cameras and editors embed): nothing to convert.
fn is_srgb(p: &ColorProfile) -> bool {
    same_primaries(p, &ColorProfile::new_srgb())
}

fn known_name(p: &ColorProfile) -> Option<&'static str> {
    [
        (ColorProfile::new_display_p3(), "Display P3"),
        (ColorProfile::new_adobe_rgb(), "Adobe RGB"),
        (ColorProfile::new_bt2020(), "Rec. 2020"),
    ]
    .into_iter()
    .find(|(k, _)| same_primaries(p, k))
    .map(|(_, n)| n)
}

fn description(p: &ColorProfile) -> Option<String> {
    let s = match p.description.as_ref()? {
        ProfileText::PlainString(s) => s.clone(),
        ProfileText::Localizable(l) => l.first()?.value.clone(),
        ProfileText::Description(d) => d.ascii_string.clone(),
    };
    let s = s.trim_matches(char::from(0)).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// A camera JPEG in Adobe RGB usually carries no profile: the camera marks it
/// in EXIF instead (colour space "uncalibrated" and interoperability index
/// "R03", the DCF rule for Adobe RGB).
pub fn exif_says_adobe_rgb(data: &[u8]) -> bool {
    let Ok(ex) = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(data)) else {
        return false;
    };
    let uncalibrated = ex
        .get_field(exif::Tag::ColorSpace, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        == Some(0xFFFF);
    let r03 = ex
        .get_field(exif::Tag::InteroperabilityIndex, exif::In::PRIMARY)
        .is_some_and(|f| matches!(&f.value, exif::Value::Ascii(v) if v.first().is_some_and(|s| s.starts_with(b"R03"))));
    uncalibrated && r03
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real photo (GLANCE_COLOUR_PHOTO=path): what it's converted from, and
    /// how much more saturated it is converted than read as-is.
    #[test]
    fn real_photo_saturation() {
        let Some(p) = std::env::var_os("GLANCE_COLOUR_PHOTO") else {
            return;
        };
        let p = std::path::Path::new(&p);
        let t = std::time::Instant::now();
        let full = crate::files::load(p, None).unwrap();
        let converted = t.elapsed();
        let t = std::time::Instant::now();
        let _ = crate::files::load_original(p).unwrap();
        eprintln!(
            "full size {}×{}: {:?} converted, {:?} as read",
            full.full_w,
            full.full_h,
            converted,
            t.elapsed()
        );
        let shown = crate::files::load(p, Some(1024)).unwrap();
        let raw = crate::files::load_original(p).unwrap();
        let raw = crate::files::shrink(image::DynamicImage::ImageRgba8(raw.img), 1024).into_rgba8();
        let sat = |img: &RgbaImage| {
            let (mut sum, mut n) = (0.0, 0.0);
            for px in img.pixels() {
                let [r, g, b, _] = px.0.map(|c| c as f32 / 255.0);
                let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
                if mx > 0.0 {
                    sum += (mx - mn) / mx;
                    n += 1.0;
                }
            }
            sum / n
        };
        let luma = |img: &RgbaImage| {
            img.pixels()
                .map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
                .sum::<f32>()
                / img.pixels().len() as f32
        };
        eprintln!(
            "{}: colours {:?}; saturation {:.3} as read, {:.3} shown (+{:.1}%); brightness {:.1} → {:.1}",
            p.display(),
            shown.colour,
            sat(&raw),
            sat(&shown.img),
            (sat(&shown.img) / sat(&raw) - 1.0) * 100.0,
            luma(&raw),
            luma(&shown.img),
        );
    }

    /// Pure P3 red is outside sRGB: converted, it stays a full red but loses
    /// nothing else; a mid grey stays the same grey.
    #[test]
    fn display_p3_is_converted_and_srgb_left_alone() {
        let p3 = Profile::new(Source::DisplayP3).unwrap();
        let mut img =
            RgbaImage::from_raw(2, 1, vec![200, 60, 60, 255, 128, 128, 128, 255]).unwrap();
        p3.to_srgb(&mut img);
        let [r, g, b, a] = img.get_pixel(0, 0).0;
        // Shown in sRGB the same red is more saturated: red up, green/blue down.
        assert!(r > 200 && g < 60 && b < 60, "{r} {g} {b}");
        assert_eq!(a, 255);
        let grey = img.get_pixel(1, 0).0;
        assert!(grey[..3].iter().all(|&c| c.abs_diff(128) <= 1), "{grey:?}");

        // An embedded sRGB profile (as written by moxcms) means no conversion.
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        assert!(Profile::new(Source::Icc(srgb)).is_none());
        // And a P3 one does, named by its primaries.
        let p3_icc = ColorProfile::new_display_p3().encode().unwrap();
        assert_eq!(
            Profile::new(Source::Icc(p3_icc)).unwrap().name,
            "Display P3"
        );
        assert!(Profile::new(Source::Icc(b"not a profile".to_vec())).is_none());
    }
}
