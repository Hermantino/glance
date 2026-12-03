//! Photo details for the info panel: file facts plus EXIF (camera, lens, exposure, date, GPS).
use crate::files;
use exif::{In, Tag, Value};
use std::io::Read;
use std::path::Path;

pub struct Info {
    /// (section title, [(label, value)])
    pub sections: Vec<(&'static str, Vec<(&'static str, String)>)>,
}

impl Info {
    /// Say which colour space the photo was converted to sRGB from, under File.
    pub fn with_colour(mut self, colour: Option<String>) -> Self {
        if let Some(c) = colour
            && let Some((_, file)) = self.sections.iter_mut().find(|(t, _)| *t == "File")
        {
            file.push(("Colours", format!("{c} (shown and printed as sRGB)")));
        }
        self
    }
}

/// An exposure time as photographers write it: 1/336 s, 1/2.5 s, 0.8 s, 30 s.
/// (Phones store the exact time, e.g. 1/336.65068922495607 s.)
fn shutter(secs: f64) -> String {
    if secs.is_nan() || secs <= 0.0 {
        return String::new();
    }
    if secs >= 0.75 {
        let s = format!("{:.1}", secs);
        return format!("{} s", s.trim_end_matches(".0"));
    }
    let d = 1.0 / secs;
    if d < 10.0 {
        let s = format!("{d:.1}");
        format!("1/{} s", s.trim_end_matches(".0"))
    } else {
        format!("1/{} s", d.round())
    }
}

pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}

pub fn read(path: &Path, full: (u32, u32), size: u64) -> Info {
    let mut file = vec![("Name", files::file_name(path))];
    if let Some(dir) = path.parent() {
        file.push(("Folder", files::display_path(dir)));
    }
    let mp = full.0 as f64 * full.1 as f64 / 1e6;
    file.push((
        "Dimensions",
        format!("{} × {} px  ({mp:.1} MP)", full.0, full.1),
    ));
    file.push(("File size", human_size(size)));
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    file.push((
        "Format",
        if files::is_raw(path) {
            format!("{ext} (RAW, showing embedded preview)")
        } else if files::is_heif(path) {
            format!("{ext} (HEIF)")
        } else {
            ext
        },
    ));

    let mut sections = vec![("File", file)];
    if let Some(ex) = read_exif(path) {
        let get = |t: Tag| -> Option<String> {
            let f = ex.get_field(t, In::PRIMARY)?;
            // Text fields can hold several NUL-padded strings; keep the first real one.
            if let Value::Ascii(v) = &f.value {
                let s = v
                    .iter()
                    .map(|b| {
                        String::from_utf8_lossy(b)
                            .trim_matches(char::from(0))
                            .trim()
                            .to_string()
                    })
                    .find(|s| !s.is_empty())?;
                return Some(s);
            }
            let s = f.display_value().with_unit(&ex).to_string();
            let s = s.trim().trim_matches('"').trim().to_string();
            (!s.is_empty() && s != "unknown").then_some(s)
        };
        let mut cam = Vec::new();
        let mut make = get(Tag::Make).unwrap_or_default();
        for suffix in [
            " IMAGING CORP.",
            " CORPORATION",
            " Corporation",
            " CORP.",
            " Co., Ltd.",
            " COMPANY, LIMITED",
        ] {
            if let Some(m) = make.strip_suffix(suffix) {
                make = m.to_string();
            }
        }
        let model = get(Tag::Model).unwrap_or_default();
        let camera = if model.to_lowercase().starts_with(&make.to_lowercase()) || make.is_empty() {
            model
        } else {
            format!("{make} {model}")
        };
        if !camera.is_empty() {
            cam.push(("Camera", camera));
        }
        if let Some(l) = get(Tag::LensModel) {
            cam.push(("Lens", l));
        }
        if let Some(fl) = get(Tag::FocalLength) {
            let eq = get(Tag::FocalLengthIn35mmFilm)
                .map(|e| format!("  (35 mm equiv. {e})"))
                .unwrap_or_default();
            cam.push(("Focal length", format!("{fl}{eq}")));
        }
        if let Some(f) = get(Tag::FNumber) {
            cam.push(("Aperture", f));
        }
        if let Some(t) = ex
            .get_field(Tag::ExposureTime, In::PRIMARY)
            .and_then(|f| match &f.value {
                Value::Rational(v) => v.first().map(|r| shutter(r.to_f64())),
                _ => None,
            })
            .or_else(|| get(Tag::ExposureTime))
        {
            cam.push(("Shutter", t));
        }
        if let Some(i) = get(Tag::PhotographicSensitivity) {
            cam.push(("ISO", i));
        }
        if let Some(b) = get(Tag::ExposureBiasValue) {
            cam.push(("Exposure comp.", b));
        }
        if let Some(f) = get(Tag::Flash) {
            cam.push((
                "Flash",
                if f.starts_with("fired") {
                    "Fired".into()
                } else {
                    "Not fired".into()
                },
            ));
        }
        if let Some(d) = get(Tag::DateTimeOriginal).or_else(|| get(Tag::DateTime)) {
            cam.push(("Taken", pretty_date(&d)));
        }
        if let Some(gps) = gps(&ex) {
            cam.push(("Location", gps));
        }
        if !cam.is_empty() {
            sections.push(("Camera", cam));
        }
    }
    Info { sections }
}

/// "2024:07:11 14:03:22" → "2024-07-11 14:03"
fn pretty_date(s: &str) -> String {
    let s = s.trim();
    if s.is_ascii() && s.len() >= 16 && s.as_bytes()[4] == b':' {
        format!("{} {}", s[..10].replace(':', "-"), &s[11..16])
    } else {
        s.to_string()
    }
}

fn read_exif(path: &Path) -> Option<exif::Exif> {
    let reader = exif::Reader::new();
    if files::is_raw(path) {
        // Most RAW formats are TIFF inside, some with their own magic number
        // (Olympus ORF uses "IIRO"/"IIRS"). Patch it to plain TIFF and parse.
        // Fujifilm RAF: only its embedded preview (where the camera info is).
        if files::is_raf(path)
            && let Ok(jpeg) = files::raw_preview_bytes(path, &|| true)
        {
            return reader
                .read_from_container(&mut std::io::Cursor::new(jpeg))
                .ok();
        }
        let mut data = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(16 << 20)
            .read_to_end(&mut data)
            .ok()?;
        if !files::is_tiff_based(&data) {
            // Not TIFF-based (Fujifilm RAF): the camera info is in the embedded JPEG.
            return files::embedded_jpegs(&data).into_iter().find_map(|j| {
                reader
                    .read_from_container(&mut std::io::Cursor::new(j))
                    .ok()
            });
        }
        if data.len() > 8 && &data[0..2] == b"II" {
            data[2] = 42;
            data[3] = 0;
        } else if data.len() > 8 && &data[0..2] == b"MM" {
            data[2] = 0;
            data[3] = 42;
        }
        reader.read_raw(data).ok()
    } else {
        let f = std::fs::File::open(path).ok()?;
        reader
            .read_from_container(&mut std::io::BufReader::new(f))
            .ok()
    }
}

fn gps(ex: &exif::Exif) -> Option<String> {
    let coord = |tag: Tag, rtag: Tag| -> Option<f64> {
        let f = ex.get_field(tag, In::PRIMARY)?;
        let Value::Rational(v) = &f.value else {
            return None;
        };
        if v.len() < 3 {
            return None;
        }
        let deg = v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0;
        let r = ex.get_field(rtag, In::PRIMARY)?.display_value().to_string();
        Some(if r.contains('S') || r.contains('W') {
            -deg
        } else {
            deg
        })
    };
    let lat = coord(Tag::GPSLatitude, Tag::GPSLatitudeRef)?;
    let lon = coord(Tag::GPSLongitude, Tag::GPSLongitudeRef)?;
    Some(format!("{lat:.5}, {lon:.5}"))
}

#[cfg(test)]
mod date_tests {
    use super::pretty_date;

    #[test]
    fn dates_are_tidied_and_garbled_ones_shown_as_is() {
        assert_eq!(pretty_date("2024:07:11 14:03:22"), "2024-07-11 14:03");
        // Not plain text: must not crash, shown unchanged.
        assert_eq!(pretty_date("2024:07:1é 14:03:22"), "2024:07:1é 14:03:22");
        assert_eq!(pretty_date("    "), "");
    }
}

#[cfg(test)]
mod exif_tests {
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

#[cfg(test)]
mod tests {
    use super::shutter;

    #[test]
    fn shutter_speeds_read_like_a_camera() {
        assert_eq!(shutter(1.0 / 336.65068922495607), "1/337 s");
        assert_eq!(shutter(1.0 / 250.0), "1/250 s");
        assert_eq!(shutter(0.4), "1/2.5 s");
        assert_eq!(shutter(0.5), "1/2 s");
        assert_eq!(shutter(0.8), "0.8 s");
        assert_eq!(shutter(30.0), "30 s");
    }
}
