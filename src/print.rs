//! Printing through CUPS: printer/option discovery, page layout, and job submission.
//!
//! The page is composed here at the exact paper size and sent as a one-page PDF
//! with `print-scaling=none`, so CUPS never rescales (and never stretches) the photo.
use crate::edit::{self, EditParams};
use crate::files;
use crate::sharpen::{self, Sharpening};
use image::{DynamicImage, RgbImage, RgbaImage, imageops};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Resolution used when the printer's own can't be found.
pub const DPI: f32 = 300.0;

#[derive(Clone, Debug)]
pub struct PpdOption {
    pub key: String,
    pub label: String,
    pub values: Vec<String>,
    pub default: usize,
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// All CUPS destinations including saved presets ("Printer/Preset"), and the default one.
pub fn destinations() -> (Vec<String>, Option<String>) {
    let list: Vec<String> = run("lpstat", &["-e"])
        .map(|s| {
            s.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let default =
        run("lpstat", &["-d"]).and_then(|s| s.split(": ").nth(1).map(|d| d.trim().to_string()));
    (list, default)
}

/// Options of a destination, with the preset's saved values as defaults.
pub fn options(dest: &str) -> Vec<PpdOption> {
    run("lpoptions", &["-p", dest, "-l"])
        .map(|s| parse_options(&s))
        .unwrap_or_default()
}

/// Parse `lpoptions -l` output: `Key/Label: value *default value`.
fn parse_options(s: &str) -> Vec<PpdOption> {
    s.lines()
        .filter_map(|l| {
            let (head, vals) = l.split_once(": ")?;
            let (key, label) = head.split_once('/').unwrap_or((head, head));
            let mut default = 0;
            let values = vals
                .split_whitespace()
                .enumerate()
                .map(|(i, v)| match v.strip_prefix('*') {
                    Some(v) => {
                        default = i;
                        v.to_string()
                    }
                    None => v.to_string(),
                })
                .collect::<Vec<String>>();
            if values.is_empty() {
                return None;
            }
            Some(PpdOption {
                key: key.into(),
                label: label.into(),
                values,
                default,
            })
        })
        .collect()
}

/// One-line printer state, e.g. "idle" or "disabled".
pub fn state(dest: &str) -> String {
    let base = dest.split('/').next().unwrap_or(dest);
    run("lpstat", &["-p", base])
        .and_then(|s| s.lines().next().map(|l| l.to_string()))
        .map(|l| {
            let l = l
                .strip_prefix(&format!("printer {base} "))
                .unwrap_or(&l)
                .to_string();
            let l = l.strip_prefix("is ").unwrap_or(&l).to_string();
            l.split(".  ")
                .next()
                .unwrap_or(&l)
                .trim_end_matches('.')
                .to_string()
        })
        .unwrap_or_else(|| "unknown (is CUPS running?)".into())
}

/// Where a printer's resolution was learnt.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ResSource {
    /// The driver's description (PPD) in CUPS.
    Driver,
    /// The printer's own report, through CUPS.
    Printer,
    /// Nothing found: glance's standard.
    #[default]
    Standard,
}

/// The resolution a printer's driver turns pages into dots at. Sheets are
/// rendered at that resolution (or an exact fraction of it), so CUPS never
/// resamples them: resampling by an odd factor such as 300 → 360 dpi repeats
/// rows of pixels and puts visible steps into fine diagonal lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DriverRes {
    /// Resolutions set by a choice of some option, e.g. a paper type: (key, choice, (x, y)).
    by_choice: Vec<(String, String, (u32, u32))>,
    /// Used when no chosen option sets one.
    default: Option<(u32, u32)>,
    pub source: ResSource,
}

impl DriverRes {
    /// The resolution (x, y dpi) the driver prints at with these options.
    pub fn native(&self, chosen: &[(String, String)]) -> Option<(u32, u32)> {
        self.by_choice
            .iter()
            .filter(|(k, c, _)| chosen.iter().any(|(ck, cv)| ck == k && cv == c))
            .map(|r| r.2)
            .max_by_key(|&(x, y)| x.min(y))
            .or(self.default)
    }
}

/// Highest resolution glance renders sheets at. A full A4 sheet at 720 dpi is
/// already 50 megapixels; finer drivers get an exact fraction of theirs.
pub const MAX_DPI: u32 = 720;

/// The resolution to render sheets at for a driver printing at `native`: the
/// driver's own (the finer axis' coarser twin, e.g. 1440×720 → 720), divided by
/// a whole number when above `MAX_DPI`, so the driver only ever repeats pixels
/// evenly.
pub fn sheet_dpi(native: Option<(u32, u32)>) -> u32 {
    let Some((x, y)) = native else {
        return DPI as u32;
    };
    let r = x.min(y);
    if r < 150 {
        return DPI as u32;
    }
    (1..)
        .map(|n| r / n)
        .find(|&d| d <= MAX_DPI)
        .unwrap_or(DPI as u32)
}

/// Find out what resolution `dest` prints at: from its driver description in
/// CUPS, else from what the printer reports.
pub fn driver_res(dest: &str) -> DriverRes {
    let base = dest.split('/').next().unwrap_or(dest);
    if let Some(ppd) = fetch_ppd(base) {
        let r = parse_ppd_res(&ppd);
        if r.default.is_some() || !r.by_choice.is_empty() {
            return r;
        }
    }
    let reported = reported_res(&run(
        "ipptool",
        &[
            "-tv",
            &format!("ipp://localhost/printers/{base}"),
            "get-printer-attributes.test",
        ],
    ))
    .or_else(|| ask_device(base));
    match reported {
        Some(r) => DriverRes {
            by_choice: vec![],
            default: Some(r),
            source: ResSource::Printer,
        },
        None => DriverRes::default(),
    }
}

/// `printer-resolution-default` in ipptool's output.
fn reported_res(out: &Option<String>) -> Option<(u32, u32)> {
    out.as_ref()?
        .lines()
        .find(|l| l.trim_start().starts_with("printer-resolution-default "))
        .and_then(|l| l.split_once("= "))
        .and_then(|(_, v)| parse_dpi(v.trim()))
}

/// Ask the printer itself, for a printer found on the network that CUPS has
/// no queue for yet (it makes one only when printing).
fn ask_device(base: &str) -> Option<(u32, u32)> {
    let opts = run("lpoptions", &["-p", base])?;
    let uri = opts
        .split_whitespace()
        .find_map(|o| o.strip_prefix("device-uri="))?
        .to_string();
    let attrs = "get-printer-attributes.test";
    if uri.starts_with("ipp://") || uri.starts_with("ipps://") {
        return reported_res(&run("ipptool", &["-T", "5", "-tv", &uri, attrs]));
    }
    // dnssd://<name>._ipps._tcp.local/?uuid=…: look the name up, then ask.
    let host = uri.strip_prefix("dnssd://")?.split('/').next()?;
    let name = percent_decode(host.split("._ipp").next()?);
    let pattern: String = name
        .chars()
        .flat_map(|c| {
            let special = "\\^$.|?*+()[]{}".contains(c);
            special.then_some('\\').into_iter().chain([c])
        })
        .collect();
    let out = run(
        "ippfind",
        &[
            "-T",
            "4",
            "--name",
            &format!("^{pattern}$"),
            "_ipps._tcp",
            "_ipp._tcp",
            "--exec",
            "ipptool",
            "-T",
            "5",
            "-tv",
            "{}",
            attrs,
            ";",
        ],
    );
    reported_res(&out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The queue's PPD, from the local CUPS server (the files under /etc/cups are
/// readable only by root).
fn fetch_ppd(base: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;
    let addr = "127.0.0.1:631".parse().ok()?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(
        s,
        "GET /printers/{base}.ppd HTTP/1.0\r\nHost: localhost\r\n\r\n"
    )
    .ok()?;
    let mut body = Vec::new();
    s.read_to_end(&mut body).ok()?;
    let text = String::from_utf8_lossy(&body);
    let (head, ppd) = text.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.")
        .then_some(())
        .filter(|_| head.split_whitespace().nth(1) == Some("200"))?;
    ppd.starts_with("*PPD-Adobe").then(|| ppd.to_string())
}

/// Resolutions in a PPD: `*DefaultResolution`, the choices of a `Resolution`
/// option, and any choice whose code sets `HWResolution` (Epson's paper types do).
fn parse_ppd_res(ppd: &str) -> DriverRes {
    let mut r = DriverRes {
        source: ResSource::Driver,
        ..Default::default()
    };
    for line in ppd.lines() {
        let Some(l) = line.strip_prefix('*') else {
            continue;
        };
        if let Some(v) = l.strip_prefix("DefaultResolution:") {
            r.default = parse_dpi(v.trim());
            continue;
        }
        // `Key Choice/Label: "code"`
        let Some((head, code)) = l.split_once(':') else {
            continue;
        };
        let Some((key, choice)) = head.split_once(' ') else {
            continue;
        };
        let choice = choice.split('/').next().unwrap_or(choice).trim();
        let res = hw_resolution(code).or_else(|| {
            if key == "Resolution" {
                parse_dpi(choice)
            } else {
                None
            }
        });
        if let Some(res) = res {
            r.by_choice.push((key.to_string(), choice.to_string(), res));
        }
    }
    r
}

/// `HWResolution[360 360]` in PostScript code.
fn hw_resolution(code: &str) -> Option<(u32, u32)> {
    let rest = code.split_once("HWResolution")?.1;
    let inner = rest.trim_start().strip_prefix('[')?.split(']').next()?;
    let mut n = inner.split_whitespace().map(|v| v.parse::<f32>().ok());
    let (x, y) = (n.next()??, n.next()??);
    Some((x.round() as u32, y.round() as u32))
}

/// "300dpi", "600x1200dpi" or "360" → (x, y).
fn parse_dpi(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().trim_end_matches("dpi");
    match s.split_once('x') {
        Some((x, y)) => Some((x.parse().ok()?, y.parse().ok()?)),
        None => {
            let v = s.parse().ok()?;
            Some((v, v))
        }
    }
}

/// How drivers mark a borderless paper size at the end of its name.
const BORDERLESS_SUFFIXES: [&str; 5] = [
    ".Borderless",
    ".FB",
    ".Fullbleed",
    "Borderless",
    ".FullBleed",
];

/// Paper size in mm (portrait) for a PageSize keyword, and whether it is borderless.
pub fn paper_mm(key: &str) -> Option<(f32, f32, bool)> {
    let mut k = key.to_string();
    let mut borderless = false;
    for suf in BORDERLESS_SUFFIXES {
        if let Some(s) = k.strip_suffix(suf) {
            k = s.to_string();
            borderless = true;
        }
    }
    if let Some((w, h)) = known_size(&k) {
        return Some((w, h, borderless));
    }
    // Epson: a leading T means borderless ("T4X6FULL").
    if let Some(rest) = k.strip_prefix('T')
        && let Some((w, h)) = known_size(rest)
    {
        return Some((w, h, true));
    }
    // A size written in the name: "100x150mm", "iso_a4_210x297mm", "na_index-4x6_4x6in".
    if let Some((w, h)) = size_in_name(&k) {
        return Some((w, h, borderless));
    }
    // Generic "w288h432" (PostScript points).
    let lower = k.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('w')
        && let Some((w, h)) = rest.split_once('h')
    {
        let pt = |s: &str| {
            s.trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse::<f32>()
                .ok()
        };
        if let (Some(w), Some(h)) = (pt(w), pt(h)) {
            return Some((w / 72.0 * 25.4, h / 72.0 * 25.4, borderless));
        }
    }
    None
}

/// A trailing "<width>x<height>" followed by "mm", "cm" or "in", in mm.
fn size_in_name(k: &str) -> Option<(f32, f32)> {
    let lower = k.to_ascii_lowercase();
    let (rest, unit) = [("mm", 1.0), ("cm", 10.0), ("in", 25.4)]
        .into_iter()
        .find_map(|(u, f)| lower.strip_suffix(u).map(|r| (r, f)))?;
    let start = rest
        .rfind(|c: char| !(c.is_ascii_digit() || c == '.' || c == 'x'))
        .map_or(0, |i| i + 1);
    let (w, h) = rest[start..].split_once('x')?;
    let (w, h) = (w.parse::<f32>().ok()? * unit, h.parse::<f32>().ok()? * unit);
    let ok = |v: f32| (20.0..=2000.0).contains(&v);
    (ok(w) && ok(h)).then_some((w.min(h), w.max(h)))
}

fn known_size(k: &str) -> Option<(f32, f32)> {
    let mm = match k.to_ascii_lowercase().as_str() {
        "a2" => (420.0, 594.0),
        "a3" => (297.0, 420.0),
        "a3+" | "a3plus" | "super_b" | "superb" => (329.0, 483.0),
        "a4" => (210.0, 297.0),
        "a5" => (148.0, 210.0),
        "a6" => (105.0, 148.0),
        "b5" | "jb5" => (182.0, 257.0),
        "isob5" => (176.0, 250.0),
        "b6" => (128.0, 182.0),
        "letter" => (215.9, 279.4),
        "legal" => (215.9, 355.6),
        "executive" => (184.15, 266.7),
        "tabloid" | "ledger" | "11x17" => (279.4, 431.8),
        "4x6full" | "4x6" | "4x6in" | "photo4x6" | "10x15cm" | "10x15" | "w288h432" => {
            (101.6, 152.4)
        }
        "2l" | "5x7" | "5x7in" | "photo5x7" | "13x18cm" | "13x18" => (127.0, 177.8),
        "l" | "3.5x5" | "3.5x5in" | "photol" | "9x13cm" => (88.9, 127.0),
        "8x10" | "8x10in" => (203.2, 254.0),
        "4x7" => (101.6, 177.8),
        "index5" | "5x8" | "5x8in" => (127.0, 203.2),
        "postcard" | "hagaki" => (100.0, 148.0),
        "16k" => (195.0, 270.0),
        "env10" => (104.8, 241.3),
        "envdl" => (110.0, 220.0),
        "envc6" => (114.0, 162.0),
        _ => return None,
    };
    Some(mm)
}

/// Human name for an option value.
pub fn value_label(key: &str, v: &str) -> String {
    let named = match (key, v) {
        ("PageSize", _) => {
            return match paper_mm(v) {
                Some((w, h, b)) => {
                    // The name without the borderless marks (Epson's leading T, ".Borderless", …).
                    let mut name = v;
                    for suf in BORDERLESS_SUFFIXES {
                        name = name.strip_suffix(suf).unwrap_or(name);
                    }
                    if b && known_size(name).is_none() {
                        name = name.strip_prefix('T').unwrap_or(name);
                    }
                    let base = match name {
                        "4X6FULL" => "10×15 cm (4×6\")".to_string(),
                        "2L" => "13×18 cm (5×7\")".to_string(),
                        "L" => "9×13 cm (3.5×5\")".to_string(),
                        "8x10" => "20×25 cm (8×10\")".to_string(),
                        "4X7" => "10×18 cm (4×7\")".to_string(),
                        _ => format!("{name} ({w:.0}×{h:.0} mm)"),
                    };
                    if b {
                        format!("{base} – borderless")
                    } else {
                        base
                    }
                }
                None => v.to_string(),
            };
        }
        ("InputSlot", "Auto") => "Automatic",
        ("InputSlot", "Cassette1") => "Cassette 1",
        ("InputSlot", "Cassette2") => "Cassette 2",
        ("InputSlot", "RearPaperFeed") => "Rear paper feed",
        ("MediaType", "PLAIN_HIGH") => "Plain paper – high",
        ("MediaType", "PLAIN_NORMAL") => "Plain paper – standard",
        ("MediaType", "PLAIN_DRAFT") => "Plain paper – draft",
        ("MediaType", "PMPHOTO_HIGH") => "Epson Premium Glossy – high",
        ("MediaType", "PMPHOTO_NORMAL") => "Epson Premium Glossy – standard",
        ("MediaType", "PSGLOS_HIGH") => "Epson Premium Semigloss – high",
        ("MediaType", "PSGLOS_NORMAL") => "Epson Premium Semigloss – standard",
        ("MediaType", "PLATINA_HIGH") => "Epson Ultra Glossy – max quality",
        ("MediaType", "PLATINA_NORMAL") => "Epson Ultra Glossy – high",
        ("MediaType", "PLATINA_DRAFT") => "Epson Ultra Glossy – standard",
        ("MediaType", "PMMATT_HIGH") => "Epson Matte – high",
        ("MediaType", "PMMATT_NORMAL") => "Epson Matte – standard",
        ("MediaType", "VELVET_FINE_HIGH") => "Epson Velvet Fine Art",
        ("MediaType", "LCPP_HIGH") => "Epson Photo Paper Glossy – high",
        ("MediaType", "LCPP_NORMAL") => "Epson Photo Paper Glossy – standard",
        ("MediaType", "SFINE_HIGH") => "Epson Bright White / Super Fine – high",
        ("MediaType", "SFINE_NORMAL") => "Epson Bright White / Super Fine – standard",
        ("MediaType", "MINIPHOTO_HIGH") => "Photo stickers",
        ("MediaType", "THICK1_HIGH") => "Thick paper 1",
        ("MediaType", "THICK2_HIGH") => "Thick paper 2",
        ("MediaType", "ENV_HIGH") => "Envelope – high",
        ("MediaType", "ENV_NORMAL") => "Envelope – standard",
        ("MediaType", "LETTERHEAD_HIGH") => "Letterhead – high",
        ("MediaType", "LETTERHEAD_NORMAL") => "Letterhead – standard",
        ("MediaType", "LETTERHEAD_DRAFT") => "Letterhead – draft",
        _ => return v.to_string(),
    };
    named.to_string()
}

/// Driver options that switch between colour and black-and-white printing.
const COLOUR_KEYS: [&str; 5] = [
    "Ink",
    "ColorModel",
    "print-color-mode",
    "ColorMode",
    "BRMonoColor",
];

/// Whether a value of a colour option prints in black & white (Some(true)), in colour
/// (Some(false)), or is something else (None).
fn is_mono_value(v: &str) -> Option<bool> {
    let v = v.to_ascii_lowercase();
    if ["gray", "grey", "mono", "black"]
        .iter()
        .any(|w| v.contains(w))
    {
        Some(true)
    } else if ["color", "colour", "rgb", "cmy"]
        .iter()
        .any(|w| v.contains(w))
    {
        Some(false)
    } else {
        None
    }
}

/// The driver option that picks colour or black & white, if the printer has one:
/// (option index, value index for colour, value index for black & white).
pub fn colour_option(opts: &[PpdOption]) -> Option<(usize, usize, usize)> {
    opts.iter().enumerate().find_map(|(i, o)| {
        if !COLOUR_KEYS.contains(&o.key.as_str()) {
            return None;
        }
        let find = |mono: bool| {
            // The driver's default first, when it is the right kind.
            std::iter::once(o.default)
                .chain(0..o.values.len())
                .find(|&j| o.values.get(j).and_then(|v| is_mono_value(v)) == Some(mono))
        };
        Some((i, find(false)?, find(true)?))
    })
}

/// Whether a photo is black & white: almost no pixel has visible colour.
pub fn is_greyscale(img: &RgbaImage) -> bool {
    let n = img.pixels().len().max(1);
    let coloured = img
        .pixels()
        .filter(|p| {
            let [r, g, b, _] = p.0;
            r.max(g).max(b) - r.min(g).min(b) > 8
        })
        .count();
    coloured * 100 < n
}

/// Turn a photo into greys (Rec. 709 luma), as it will print in black & white.
pub fn greyscale(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let [r, g, b, a] = p.0;
        let y = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32).round() as u8;
        p.0 = [y, y, y, a];
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scale {
    /// Whole photo visible; white bands where the shapes differ.
    Fit,
    /// Fill the printable area; trims the photo where the shapes differ.
    Fill,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Orient {
    Auto,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    /// Paper size in mm, portrait.
    pub paper: (f32, f32),
    /// Margin in mm on every side (0 for borderless).
    pub margin: f32,
    pub scale: Scale,
    pub orient: Orient,
}

/// The printable area of the (portrait) sheet, in mm: [x, y, w, h].
pub fn area(s: &Sheet) -> [f32; 4] {
    let (pw, ph) = s.paper;
    let m = s.margin.clamp(0.0, pw.min(ph) / 3.0);
    [m, m, pw - 2.0 * m, ph - 2.0 * m]
}

/// How a photo sits in its slot.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    /// The photo is turned 90° clockwise to match the slot.
    pub rotate: bool,
    /// Photo rectangle on the sheet in mm.
    pub dest: [f32; 4],
    /// Part of the (turned) photo used, normalised [x, y, w, h].
    pub src: [f32; 4],
}

pub fn place_in(
    photo_w: f32,
    photo_h: f32,
    cell: [f32; 4],
    scale: Scale,
    orient: Orient,
) -> Placed {
    let [cx, cy, cw, ch] = cell;
    let rotate = match orient {
        Orient::Auto => (cw - ch).abs() > 0.5 && (photo_w > photo_h) != (cw > ch),
        Orient::Portrait => false,
        Orient::Landscape => true,
    };
    let (w, h) = if rotate {
        (photo_h, photo_w)
    } else {
        (photo_w, photo_h)
    };
    let (pa, ca) = (w / h, cw / ch);
    match scale {
        Scale::Fit => {
            let (dw, dh) = if pa > ca {
                (cw, cw / pa)
            } else {
                (ch * pa, ch)
            };
            Placed {
                rotate,
                dest: [cx + (cw - dw) / 2.0, cy + (ch - dh) / 2.0, dw, dh],
                src: [0.0, 0.0, 1.0, 1.0],
            }
        }
        Scale::Fill => {
            let src = if pa > ca {
                let f = ca / pa;
                [(1.0 - f) / 2.0, 0.0, f, 1.0]
            } else {
                let f = pa / ca;
                [0.0, (1.0 - f) / 2.0, 1.0, f]
            };
            Placed {
                rotate,
                dest: cell,
                src,
            }
        }
    }
}

/// What "Fill" trims off a `photo_w`×`photo_h` photo to fill `cell`: the
/// share of the photo cut away (0.06 = 6%), and whether it comes off the top
/// and bottom (else the sides), as the photo reads. None below 1%.
pub fn fill_trim(
    photo_w: f32,
    photo_h: f32,
    cell: [f32; 4],
    orient: Orient,
) -> Option<(f32, bool)> {
    let pl = place_in(photo_w, photo_h, cell, Scale::Fill, orient);
    let (sw, sh) = (pl.src[2], pl.src[3]);
    let (cut, across) = if sw < 1.0 {
        (1.0 - sw, true)
    } else {
        (1.0 - sh, false)
    };
    // Across the turned photo is down the photo as it reads.
    (cut > 0.01).then_some((cut, across == pl.rotate))
}

pub struct Job {
    pub items: Vec<(PathBuf, EditParams)>,
    pub sheet: Sheet,
    pub dest: String,
    pub options: Vec<(String, String)>,
    pub copies: u32,
    /// Print in black & white: the photos are sent in greys.
    pub mono: bool,
    /// Resolution the sheets are rendered at.
    pub dpi: u32,
    /// Output sharpening; the paper surface is taken from `options`.
    pub sharpen: sharpen::Level,
    pub tuning: sharpen::Tuning,
    /// Print a sharpening test sheet instead of the photos (see sharpen::draw_test_sheet).
    pub test_sheet: Option<sharpen::TestCrop>,
}

/// Render every sheet at full quality and send them to CUPS as one job.
pub fn run_job(job: &Job, progress: impl Fn(String)) -> Result<String, String> {
    let (pdf, n) = render_pdf(job, &progress)?;
    progress("Sending to the printer…".into());
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let tmp = dir.join(format!("glance-print-{}.pdf", std::process::id()));
    std::fs::write(&tmp, pdf).map_err(|e| e.to_string())?;
    let title = match job.items.as_slice() {
        [(p, _)] => files::file_name(p),
        items => format!("{} photos", items.len()),
    };
    let mut options = job.options.clone();
    // Also ask CUPS itself for black & white, for printers that understand it
    // (driverless printers have no driver option of their own for it).
    if job.mono
        && !options.iter().any(|(k, _)| k == "print-color-mode")
        && supports_monochrome(&job.dest)
    {
        options.push(("print-color-mode".into(), "monochrome".into()));
    }
    let res = submit(&job.dest, &options, job.copies, &title, &tmp);
    let _ = std::fs::remove_file(&tmp);
    res.map(|m| {
        format!(
            "{n} sheet{} at {} dpi — {m}",
            if n == 1 { "" } else { "s" },
            job.dpi
        )
    })
}

/// Whether the printer accepts `print-color-mode=monochrome`.
fn supports_monochrome(dest: &str) -> bool {
    let base = dest.split('/').next().unwrap_or(dest);
    run(
        "ipptool",
        &[
            "-tv",
            &format!("ipp://localhost/printers/{base}"),
            "get-printer-attributes.test",
        ],
    )
    .is_some_and(|out| monochrome_listed(&out))
}

/// Whether ipptool's printer attributes list monochrome among the colour modes.
fn monochrome_listed(attrs: &str) -> bool {
    attrs
        .lines()
        .find(|l| l.trim_start().starts_with("print-color-mode-supported "))
        .and_then(|l| l.split_once("= "))
        .is_some_and(|(_, v)| v.split(',').any(|x| x.trim() == "monochrome"))
}

/// All sheets of a job as a PDF, and the number of sheets.
pub fn render_pdf(job: &Job, progress: &impl Fn(String)) -> Result<(Vec<u8>, usize), String> {
    let cell = area(&job.sheet);
    let dpi = job.dpi as f32;
    let px = |mm: f32| (mm / 25.4 * dpi).round().max(1.0) as u32;
    let (pw, ph) = (px(job.sheet.paper.0), px(job.sheet.paper.1));
    let n = job.items.len();
    let sharp = Sharpening {
        level: job.sharpen,
        paper: sharpen::paper_of(&job.options),
        tuning: job.tuning,
    };
    let mut sheets = Vec::with_capacity(n);
    for (i, (path, params)) in job.items.iter().enumerate() {
        progress(format!(
            "Preparing sheet {} of {n} at {} dpi…",
            i + 1,
            job.dpi
        ));
        let full =
            files::load(path, None).map_err(|e| format!("{}: {e}", files::file_name(path)))?;
        let mut photo = edit::render(&full.img, params);
        if job.mono {
            greyscale(&mut photo);
        }
        let mut canvas = RgbImage::from_pixel(pw, ph, image::Rgb([255, 255, 255]));
        let (scale, orient) = (job.sheet.scale, job.sheet.orient);
        match job.test_sheet {
            Some(at) => {
                sharpen::draw_test_sheet(&mut canvas, &photo, cell, scale, orient, dpi, &sharp, at)
            }
            None => draw_into(&mut canvas, &photo, cell, scale, orient, dpi, Some(&sharp)),
        }
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&canvas)
            .map_err(|e| e.to_string())?;
        sheets.push((jpeg, pw, ph));
    }
    let pt = |mm: f32| mm / 25.4 * 72.0;
    Ok((
        write_pdf(&sheets, pt(job.sheet.paper.0), pt(job.sheet.paper.1)),
        n,
    ))
}

/// Draw `photo` into `cell` (mm) on a sheet rendered at `dpi`, sharpened for
/// print if asked.
pub fn draw_into(
    canvas: &mut RgbImage,
    photo: &RgbaImage,
    cell: [f32; 4],
    scale: Scale,
    orient: Orient,
    dpi: f32,
    sharp: Option<&Sharpening>,
) {
    let ((x0, y0), mut img, size) = fit(photo, cell, scale, orient, dpi);
    // After scaling to the sheet: the mask is sized in printer pixels.
    if let Some(spec) = sharp.and_then(|s| s.spec(dpi, size)) {
        sharpen::apply(&mut img, &spec);
    }
    imageops::overlay(canvas, &img, x0 as i64, y0 as i64);
}

/// `photo` turned, cropped and scaled to sit in `cell` (mm) on a sheet at
/// `dpi`: its top-left pixel on the sheet, its pixels, and its size in mm.
pub fn fit(
    photo: &RgbaImage,
    cell: [f32; 4],
    scale: Scale,
    orient: Orient,
    dpi: f32,
) -> ((u32, u32), RgbImage, (f32, f32)) {
    let pl = place_in(
        photo.width() as f32,
        photo.height() as f32,
        cell,
        scale,
        orient,
    );
    let rotated;
    let img: &RgbaImage = if pl.rotate {
        rotated = imageops::rotate90(photo);
        &rotated
    } else {
        photo
    };
    let (sw, sh) = (img.width() as f32, img.height() as f32);
    let [sx, sy, sw_n, sh_n] = pl.src;
    let crop = imageops::crop_imm(
        img,
        (sx * sw).round() as u32,
        (sy * sh).round() as u32,
        ((sw_n * sw).round() as u32).max(1),
        ((sh_n * sh).round() as u32).max(1),
    )
    .to_image();
    let rgb = DynamicImage::ImageRgba8(crop).into_rgb8();
    // Edges are rounded to whole pixels and the size taken between them, so a
    // photo placed at the paper edge starts at pixel 0 and reaches the far edge.
    let pos = |mm: f32| (mm / 25.4 * dpi).round().max(0.0) as u32;
    let [x, y, w, h] = pl.dest;
    let (x0, y0) = (pos(x), pos(y));
    let (x1, y1) = (pos(x + w).max(x0 + 1), pos(y + h).max(y0 + 1));
    let resized = imageops::resize(&rgb, x1 - x0, y1 - y0, imageops::FilterType::CatmullRom);
    ((x0, y0), resized, (w, h))
}

/// Ink levels reported by the printer: (name, percent, colour as RGB).
pub fn ink_levels(dest: &str) -> Vec<(String, i32, [u8; 3])> {
    let base = dest.split('/').next().unwrap_or(dest);
    let Some(out) = run(
        "ipptool",
        &[
            "-tv",
            &format!("ipp://localhost/printers/{base}"),
            "get-printer-attributes.test",
        ],
    ) else {
        return vec![];
    };
    let attr = |name: &str| -> Vec<String> {
        out.lines()
            .find(|l| l.trim_start().starts_with(&format!("{name} ")))
            .and_then(|l| l.split_once("= "))
            .map(|(_, v)| v.split(',').map(|x| x.trim().to_string()).collect())
            .unwrap_or_default()
    };
    let (names, levels, colors) = (
        attr("marker-names"),
        attr("marker-levels"),
        attr("marker-colors"),
    );
    names
        .iter()
        .zip(&levels)
        .enumerate()
        .filter_map(|(i, (n, l))| {
            let level = l.parse().ok()?;
            let hex = colors
                .get(i)
                .map(|c| c.trim_start_matches('#'))
                .unwrap_or("888888");
            let c = |k: usize| {
                u8::from_str_radix(hex.get(k..k + 2).unwrap_or("88"), 16).unwrap_or(0x88)
            };
            let label = match n.as_str() {
                "MB" => "Matte black",
                "PB" => "Photo black",
                "C" => "Cyan",
                "M" => "Magenta",
                "Y" => "Yellow",
                "GY" => "Gray",
                "K" | "BK" => "Black",
                other => other,
            };
            Some((label.to_string(), level, [c(0), c(2), c(4)]))
        })
        .collect()
}

/// The CUPS job id in lp's answer: "request id is EPSON-46 (1 file(s))".
pub fn job_id(lp_out: &str) -> Option<String> {
    let rest = lp_out.split("request id is ").nth(1)?;
    rest.split_whitespace().next().map(str::to_string)
}

/// How job `id` ended, from `lpstat -o` (`active`: jobs not done yet) and
/// `lpstat -l -W completed -o` (`done`). None while it's waiting or printing,
/// or held by the printer (out of paper, say): it can still finish.
pub(crate) fn job_outcome(id: &str, active: &str, done: &str) -> Option<Result<(), String>> {
    let is_job = |l: &str| l.split_whitespace().next() == Some(id);
    if active.lines().any(is_job) {
        return None;
    }
    let mut lines = done.lines().skip_while(|l| !is_job(l));
    if lines.next().is_none() {
        // Gone from both lists: CUPS keeps no history here, so it finished.
        return Some(Ok(()));
    }
    let alerts = lines
        .take_while(|l| l.starts_with(char::is_whitespace))
        .find_map(|l| l.trim().strip_prefix("Alerts:"))
        .unwrap_or("")
        .trim();
    Some(if alerts.contains("job-completed") {
        Ok(())
    } else if alerts.contains("canceled") {
        Err("was cancelled".into())
    } else if alerts.contains("aborted") {
        Err("was stopped by the print system".into())
    } else {
        Err(format!("ended without printing ({alerts})"))
    })
}

/// Wait until CUPS is done with job `id`: Ok once it printed.
pub fn wait_job(id: &str) -> Result<(), String> {
    let mut failures = 0;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let lists = run("lpstat", &["-o"]).zip(run("lpstat", &["-l", "-W", "completed", "-o"]));
        let Some((active, done)) = lists else {
            failures += 1;
            if failures > 20 {
                return Err("couldn't be followed (lpstat fails)".into());
            }
            continue;
        };
        failures = 0;
        if let Some(res) = job_outcome(id, &active, &done) {
            return res;
        }
    }
}

fn submit(
    dest: &str,
    options: &[(String, String)],
    copies: u32,
    title: &str,
    file: &Path,
) -> Result<String, String> {
    let mut cmd = Command::new("lp");
    cmd.env("LC_ALL", "C")
        .args(["-d", dest, "-n", &copies.max(1).to_string(), "-t", title]);
    for (k, v) in options {
        cmd.args(["-o", &format!("{k}={v}")]);
    }
    cmd.args([
        "-o",
        "print-scaling=none",
        "-o",
        "nopdfAutoRotate",
        "-o",
        "fit-to-page=false",
    ])
    .arg(file);
    let out = cmd.output().map_err(|e| format!("could not run lp: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// A minimal PDF with one full-page JPEG per sheet.
fn write_pdf(sheets: &[(Vec<u8>, u32, u32)], page_w: f32, page_h: f32) -> Vec<u8> {
    let mut pdf: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<usize> = Vec::new();
    let obj = |pdf: &mut Vec<u8>, offsets: &mut Vec<usize>, body: &[u8]| {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };
    let n = sheets.len();
    // Objects: 1 catalog, 2 pages, then per sheet k: page 3+3k, image 4+3k, contents 5+3k.
    obj(&mut pdf, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..n).map(|k| format!("{} 0 R", 3 + 3 * k)).collect();
    obj(
        &mut pdf,
        &mut offsets,
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).as_bytes(),
    );
    for (k, (jpeg, w, h)) in sheets.iter().enumerate() {
        let (img, content) = (4 + 3 * k, 5 + 3 * k);
        obj(
            &mut pdf,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.3} {page_h:.3}] \
                 /Resources << /XObject << /Im0 {img} 0 R >> >> /Contents {content} 0 R >>"
            )
            .as_bytes(),
        );
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            jpeg.len()
        )
        .into_bytes();
        body.extend_from_slice(jpeg);
        body.extend_from_slice(b"\nendstream");
        obj(&mut pdf, &mut offsets, &body);
        let c = format!("q {page_w:.3} 0 0 {page_h:.3} 0 0 cm /Im0 Do Q");
        obj(
            &mut pdf,
            &mut offsets,
            format!("<< /Length {} >>\nstream\n{c}\nendstream", c.len()).as_bytes(),
        );
    }
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for o in &offsets {
        pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_outcome_reads_lpstat() {
        let id = "EPSON_ET-8500_Series-46";
        assert_eq!(
            job_id("request id is EPSON_ET-8500_Series-46 (1 file(s))\n").as_deref(),
            Some(id)
        );
        let active = "EPSON_ET-8500_Series-46 me 2371584 Thu Dec  3 15:18:12 2026\n";
        let done = "EPSON_ET-8500_Series-46 me 2371584 Thu Dec  3 15:18:12 2026\n\tStatus: \n\tAlerts: job-completed-successfully\n\tqueued for EPSON_ET-8500_Series\nEPSON_ET-8500_Series-45 me 811008 Wed\n\tAlerts: job-canceled-by-user\n";
        assert_eq!(job_outcome(id, active, done), None, "still printing");
        // Job "-4" isn't the "-46" still printing (and isn't in the history).
        assert_eq!(
            job_outcome("EPSON_ET-8500_Series-4", active, ""),
            Some(Ok(()))
        );
        assert_eq!(job_outcome(id, "", done), Some(Ok(())));
        assert_eq!(
            job_outcome("EPSON_ET-8500_Series-45", "", done),
            Some(Err("was cancelled".into()))
        );
    }

    #[test]
    fn ppd_resolution_epson_paper_types() {
        // Epson's escpr2 PPD sets the resolution per paper type.
        let ppd = "*PPD-Adobe: \"4.3\"\n\
*DefaultMediaType: PMPHOTO_NORMAL\n\
*MediaType PLAIN_HIGH/Plain paper-Best Quality: \"<</HWResolution[360 360]>>setpagedevice\"\n\
*MediaType PMPHOTO_NORMAL/Epson Premium Glossy-Standard: \"<</HWResolution[360 360]>>setpagedevice\"\n\
*MediaType FINE/Fine: \"<</HWResolution[720 720]>>setpagedevice\"\n";
        let r = parse_ppd_res(ppd);
        assert_eq!(r.source, ResSource::Driver);
        let pick = |v: &str| r.native(&[("MediaType".into(), v.into())]);
        assert_eq!(pick("PMPHOTO_NORMAL"), Some((360, 360)));
        assert_eq!(pick("FINE"), Some((720, 720)));
        assert_eq!(pick("UNKNOWN"), None);
    }

    #[test]
    fn ppd_resolution_option_and_default() {
        let ppd = "*PPD-Adobe: \"4.3\"\n\
*DefaultResolution: 600dpi\n\
*Resolution 300dpi/300 DPI: \"\"\n\
*Resolution 1200x600dpi/High: \"\"\n";
        let r = parse_ppd_res(ppd);
        assert_eq!(r.native(&[]), Some((600, 600)));
        assert_eq!(
            r.native(&[("Resolution".into(), "1200x600dpi".into())]),
            Some((1200, 600))
        );
    }

    #[test]
    fn sheet_dpi_is_an_exact_fraction_of_the_driver() {
        assert_eq!(sheet_dpi(Some((360, 360))), 360);
        assert_eq!(sheet_dpi(Some((600, 600))), 600);
        assert_eq!(sheet_dpi(Some((1200, 600))), 600);
        assert_eq!(sheet_dpi(Some((1440, 720))), 720);
        assert_eq!(sheet_dpi(Some((5760, 1440))), 720);
        assert_eq!(sheet_dpi(Some((1200, 1200))), 600);
        assert_eq!(sheet_dpi(Some((4800, 1200))), 600);
        assert_eq!(sheet_dpi(None), 300);
        assert_eq!(parse_dpi("600x1200dpi"), Some((600, 1200)));
        assert_eq!(parse_dpi("360dpi"), Some((360, 360)));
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
        let cell = area(&sheet((101.6, 152.4), Scale::Fit));
        let p = place_in(3000.0, 4000.0, cell, Scale::Fit, Orient::Auto);
        assert!(!p.rotate);
        assert!((p.dest[2] / p.dest[3] - 0.75).abs() < 1e-3);
        let p = place_in(3000.0, 4000.0, cell, Scale::Fill, Orient::Auto);
        let used = (3000.0 * p.src[2]) / (4000.0 * p.src[3]);
        assert!(
            (used - p.dest[2] / p.dest[3]).abs() < 1e-3,
            "fill crop matches area shape"
        );
    }

    #[test]
    fn fill_trim_says_how_much_and_where() {
        // A 2:3 portrait photo on 5×7 paper with 3 mm borders (a 121×172 mm
        // area): about 5% off the top and bottom.
        let cell = area(&Sheet {
            paper: (127.0, 178.0),
            margin: 3.0,
            scale: Scale::Fill,
            orient: Orient::Auto,
        });
        let (cut, top_bottom) = fill_trim(4000.0, 6000.0, cell, Orient::Auto).unwrap();
        assert!((cut - 0.052).abs() < 0.002, "{cut}");
        assert!(top_bottom);
        // The same photo in landscape is turned onto the sheet, and loses its
        // left and right as it reads.
        let (_, top_bottom) = fill_trim(6000.0, 4000.0, cell, Orient::Auto).unwrap();
        assert!(!top_bottom);
        // Cropped to the cell's own shape: nothing to say.
        assert!(fill_trim(cell[2], cell[3], cell, Orient::Auto).is_none());
    }

    #[test]
    fn landscape_photo_turned_into_cell() {
        // A landscape photo in a portrait whole-sheet slot gets turned, and the page stays portrait.
        let s = sheet((101.6, 152.4), Scale::Fill);
        let cell = area(&s);
        let photo = RgbaImage::from_pixel(1500, 1000, image::Rgba([10, 20, 30, 255]));
        assert!(place_in(1500.0, 1000.0, cell, Scale::Fill, Orient::Auto).rotate);
        let px = |mm: f32| (mm / 25.4 * DPI).round() as u32;
        let mut page =
            image::RgbImage::from_pixel(px(101.6), px(152.4), image::Rgb([255, 255, 255]));
        draw_into(
            &mut page,
            &photo,
            cell,
            Scale::Fill,
            Orient::Auto,
            DPI,
            None,
        );
        let mid = page.get_pixel(page.width() / 2, page.height() / 2).0;
        assert_eq!(mid, [10, 20, 30], "photo covers the middle of the sheet");
    }

    #[test]
    fn paper_names() {
        let mm = |k: &str| paper_mm(k).map(|(w, h, b)| (w.round(), h.round(), b));
        // Epson ET-8500 names.
        assert_eq!(mm("T4X6FULL"), Some((102.0, 152.0, true)));
        assert_eq!(mm("4X6FULL"), Some((102.0, 152.0, false)));
        assert_eq!(mm("A4"), Some((210.0, 297.0, false)));
        assert_eq!(mm("TA4"), Some((210.0, 297.0, true)));
        assert_eq!(mm("T2L"), Some((127.0, 178.0, true)));
        // Other drivers.
        assert_eq!(mm("A4.Borderless"), Some((210.0, 297.0, true)));
        assert_eq!(mm("w288h432"), Some((102.0, 152.0, false)));
        assert_eq!(mm("100x150mm"), Some((100.0, 150.0, false)));
        assert_eq!(mm("iso_a4_210x297mm"), Some((210.0, 297.0, false)));
        assert_eq!(mm("na_index-4x6_4x6in"), Some((102.0, 152.0, false)));
        assert_eq!(mm("Executive"), Some((184.0, 267.0, false)));
        assert_eq!(mm("Tabloid"), Some((279.0, 432.0, false)));
        assert_eq!(mm("A3+"), Some((329.0, 483.0, false)));
        assert_eq!(mm("Custom.WIDTHxHEIGHT"), None);
        // Labels drop only Epson's borderless T.
        assert_eq!(
            value_label("PageSize", "TA4"),
            "A4 (210×297 mm) – borderless"
        );
        assert_eq!(value_label("PageSize", "Tabloid"), "Tabloid (279×432 mm)");
        assert_eq!(
            value_label("PageSize", "T4X6FULL"),
            "10×15 cm (4×6\") – borderless"
        );
    }

    #[test]
    fn colour_options() {
        let opt = |key: &str, values: &[&str], default: usize| PpdOption {
            key: key.into(),
            label: key.into(),
            values: values.iter().map(|v| v.to_string()).collect(),
            default,
        };
        // Epson ET-8500.
        assert_eq!(
            colour_option(&[
                opt("PageSize", &["A4"], 0),
                opt("Ink", &["COLOR", "MONO"], 0)
            ]),
            Some((1, 0, 1))
        );
        // Gutenprint / HP style, keeping the driver's default colour model.
        assert_eq!(
            colour_option(&[opt("ColorModel", &["Gray", "KGray", "RGB", "CMYK"], 3)]),
            Some((0, 3, 0))
        );
        assert_eq!(
            colour_option(&[opt("print-color-mode", &["monochrome", "color"], 1)]),
            Some((0, 1, 0))
        );
        // No black & white value, or no colour option at all.
        assert_eq!(
            colour_option(&[opt("ColorModel", &["RGB", "CMYK"], 0)]),
            None
        );
        assert_eq!(colour_option(&[opt("MediaType", &["PLAIN_HIGH"], 0)]), None);
    }

    #[test]
    fn monochrome_support_is_read() {
        let attrs = "        print-color-mode-default (keyword) = color\n        \
                     print-color-mode-supported (1setOf keyword) = monochrome,color\n";
        assert!(monochrome_listed(attrs));
        assert!(!monochrome_listed(
            "        print-color-mode-supported (keyword) = color\n"
        ));
        assert!(!monochrome_listed(""));
    }

    #[test]
    fn black_and_white_photos_are_recognised() {
        let grey = RgbaImage::from_fn(64, 64, |x, y| {
            let v = (x * 4) as u8;
            // JPEG noise of a point or two.
            image::Rgba([v, v.saturating_add((y % 2) as u8), v, 255])
        });
        assert!(is_greyscale(&grey));
        let mut colour = grey.clone();
        for x in 0..64 {
            for y in 0..8 {
                colour.put_pixel(x, y, image::Rgba([200, 60, 40, 255]));
            }
        }
        assert!(!is_greyscale(&colour));
        greyscale(&mut colour);
        assert!(is_greyscale(&colour));
    }

    #[test]
    fn printer_options_are_parsed() {
        let o = parse_options(
            "PageSize/Media Size: A4 *T4X6FULL Letter\nInputSlot/Paper Source: Auto *Cassette1\nEmpty/Nothing: \n",
        );
        assert_eq!(o.len(), 2, "an option with no values is skipped");
        assert_eq!(o[0].key, "PageSize");
        assert_eq!(o[0].label, "Media Size");
        assert_eq!(o[0].values, ["A4", "T4X6FULL", "Letter"]);
        assert_eq!(o[0].default, 1);
        assert_eq!(o[1].values[o[1].default], "Cassette1");
    }

    /// Borderless: the photo covers the whole sheet, from the first pixel to the last.
    #[test]
    fn borderless_photo_reaches_every_edge() {
        let (pw, ph) = (1200u32, 1800u32); // 10×15 cm at 300 dpi
        let mut canvas = RgbImage::from_pixel(pw, ph, image::Rgb([255, 255, 255]));
        let photo = RgbaImage::from_pixel(400, 300, image::Rgba([0, 0, 0, 255]));
        let cell = [0.0, 0.0, 101.6, 152.4];
        draw_into(
            &mut canvas,
            &photo,
            cell,
            Scale::Fill,
            Orient::Auto,
            DPI,
            None,
        );
        for (x, y) in [(0, 0), (pw - 1, 0), (0, ph - 1), (pw - 1, ph - 1)] {
            assert_eq!(canvas.get_pixel(x, y).0, [0, 0, 0], "corner ({x}, {y})");
        }
    }

    /// Builds a 3-photo job as a PDF (nothing is printed), from real photos when
    /// GLANCE_TEST_PHOTOS is set, otherwise from generated ones.
    #[test]
    fn queue_job_pdf() {
        let generated =
            std::env::temp_dir().join(format!("glance-pdf-test-{}", std::process::id()));
        let dir = match crate::tests::test_photos() {
            Some(d) => d,
            None => {
                std::fs::create_dir_all(&generated).unwrap();
                for (i, (w, h)) in [(400, 300), (300, 400), (500, 500)].into_iter().enumerate() {
                    RgbImage::from_pixel(w, h, image::Rgb([30 * i as u8, 90, 160]))
                        .save(generated.join(format!("p{i}.jpg")))
                        .unwrap();
                }
                generated.clone()
            }
        };
        let items: Vec<_> = files::list_dir(&dir)
            .into_iter()
            .filter(|p| !files::is_raw(p))
            .take(3)
            .map(|p| (p, EditParams::default()))
            .collect();
        if items.len() < 3 {
            return;
        }
        let job = Job {
            items,
            sheet: Sheet {
                paper: (101.6, 152.4),
                margin: 3.0,
                scale: Scale::Fill,
                orient: Orient::Auto,
            },
            dest: String::new(),
            options: vec![],
            copies: 1,
            mono: false,
            dpi: 300,
            sharpen: sharpen::Level::Standard,
            tuning: sharpen::Tuning::default(),
            test_sheet: None,
        };
        let (pdf, n) = render_pdf(&job, &|_| {}).unwrap();
        assert_eq!(n, 3);
        let out = std::env::var("GLANCE_TEST_PDF").unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("glance-test.pdf")
                .display()
                .to_string()
        });
        std::fs::write(&out, &pdf).unwrap();
        // Every xref offset must point at its object.
        let text = String::from_utf8_lossy(&pdf);
        let xref = text.rfind("xref\n").unwrap();
        for (i, line) in text[xref..]
            .lines()
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .enumerate()
        {
            let off: usize = line[..10].parse().unwrap();
            assert!(
                text[off..].starts_with(&format!("{} 0 obj", i + 1)),
                "object {} offset",
                i + 1
            );
        }
        assert_eq!(
            text.matches("/Type /Page /Parent").count(),
            3,
            "three pages"
        );
        let _ = std::fs::remove_dir_all(&generated);
    }
}

#[cfg(test)]
mod live {
    /// Prints what glance finds for each local printer (run with --ignored).
    #[test]
    #[ignore]
    fn show_printer_resolutions() {
        for d in super::destinations().0 {
            let r = super::driver_res(&d);
            let opts: Vec<(String, String)> = super::options(&d)
                .into_iter()
                .map(|o| (o.key, o.values[o.default].clone()))
                .collect();
            let n = r.native(&opts);
            println!(
                "{d}: {:?} native {:?} → sheet {} dpi",
                r.source,
                n,
                super::sheet_dpi(n)
            );
        }
    }
}

#[cfg(test)]
mod pipeline {
    /// Writes the PDF glance would send for $GLANCE_PHOTO at $GLANCE_DPI on
    /// 10×15 borderless paper to $GLANCE_OUT (run with --ignored). Also
    /// $GLANCE_SHARPEN (off/low/standard/high), $GLANCE_MEDIA (a paper type
    /// such as PMMATT_HIGH), $GLANCE_SHARPEN_TEST (a test sheet), $GLANCE_PAPER
    /// (mm, e.g. 127x178), $GLANCE_MARGIN (mm) and $GLANCE_SCALE (fill/fit).
    #[test]
    #[ignore]
    fn write_sheet_pdf() {
        let (Ok(photo), Ok(out), Ok(dpi)) = (
            std::env::var("GLANCE_PHOTO"),
            std::env::var("GLANCE_OUT"),
            std::env::var("GLANCE_DPI"),
        ) else {
            return;
        };
        let paper = std::env::var("GLANCE_PAPER").unwrap_or("101.6x152.4".into());
        let (w, h) = paper.split_once('x').unwrap();
        let job = super::Job {
            items: vec![(photo.into(), Default::default())],
            sheet: super::Sheet {
                paper: (w.parse().unwrap(), h.parse().unwrap()),
                margin: std::env::var("GLANCE_MARGIN").map_or(0.0, |m| m.parse().unwrap()),
                scale: match std::env::var("GLANCE_SCALE").as_deref() {
                    Ok("fit") => super::Scale::Fit,
                    _ => super::Scale::Fill,
                },
                orient: super::Orient::Auto,
            },
            dest: String::new(),
            options: std::env::var("GLANCE_MEDIA")
                .map(|m| vec![("MediaType".to_string(), m)])
                .unwrap_or_default(),
            copies: 1,
            mono: false,
            dpi: dpi.parse().unwrap(),
            sharpen: match std::env::var("GLANCE_SHARPEN").as_deref() {
                Ok("off") => crate::sharpen::Level::Off,
                Ok("low") => crate::sharpen::Level::Low,
                Ok("high") => crate::sharpen::Level::High,
                _ => crate::sharpen::Level::Standard,
            },
            tuning: crate::config::Config::load_checked().0.sharpen.tuning(),
            test_sheet: crate::sharpen::TestCrop::from_env(),
        };
        let (pdf, _) = super::render_pdf(&job, &|_| {}).unwrap();
        std::fs::write(out, pdf).unwrap();
    }
}
