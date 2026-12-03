//! HEIC / HEIF / AVIF decoding through the system's libheif, loaded at runtime.
//!
//! glance doesn't link libheif: the download runs on any Linux, and HEIF photos
//! (e.g. Fujifilm `.HIF`, iPhone `.HEIC`) open wherever libheif is installed.
use crate::colour::Source;
use image::RgbaImage;
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

/// `struct heif_error`, returned by value from most libheif calls.
#[repr(C)]
struct HeifError {
    code: c_int,
    subcode: c_int,
    message: *const c_char,
}

// Values from libheif's headers (stable across versions).
const COLORSPACE_RGB: c_int = 1;
const CHROMA_INTERLEAVED_RGBA: c_int = 11;
const CHANNEL_INTERLEAVED: c_int = 10;

type Ptr = *mut c_void;

struct Api {
    _lib: Library,
    context_alloc: unsafe extern "C" fn() -> Ptr,
    context_free: unsafe extern "C" fn(Ptr),
    read_from_file: unsafe extern "C" fn(Ptr, *const c_char, *const c_void) -> HeifError,
    primary_handle: unsafe extern "C" fn(Ptr, *mut Ptr) -> HeifError,
    decode_image: unsafe extern "C" fn(Ptr, *mut Ptr, c_int, c_int, *const c_void) -> HeifError,
    plane_readonly: unsafe extern "C" fn(Ptr, c_int, *mut c_int) -> *const u8,
    image_width: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    image_height: unsafe extern "C" fn(Ptr, c_int) -> c_int,
    image_release: unsafe extern "C" fn(Ptr),
    handle_release: unsafe extern "C" fn(Ptr),
    icc_size: unsafe extern "C" fn(Ptr) -> usize,
    icc_read: unsafe extern "C" fn(Ptr, *mut c_void) -> HeifError,
    nclx_get: unsafe extern "C" fn(Ptr, *mut *mut Nclx) -> HeifError,
    nclx_free: unsafe extern "C" fn(*mut Nclx),
}

/// The start of `struct heif_color_profile_nclx` (version 1 fields): colour
/// described by code points rather than by an ICC profile.
#[repr(C)]
struct Nclx {
    version: u8,
    color_primaries: c_int,
    transfer_characteristics: c_int,
    matrix_coefficients: c_int,
    full_range_flag: u8,
}

// The function pointers are plain C functions; libheif is safe to call from
// several threads as long as each uses its own context, which we do.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let lib = ["libheif.so.1", "libheif.so"]
            .iter()
            .find_map(|n| Library::new(*n).ok())?;
        macro_rules! sym {
            ($name:literal) => {
                *lib.get(concat!($name, "\0").as_bytes()).ok()?
            };
        }
        Some(Api {
            context_alloc: sym!("heif_context_alloc"),
            context_free: sym!("heif_context_free"),
            read_from_file: sym!("heif_context_read_from_file"),
            primary_handle: sym!("heif_context_get_primary_image_handle"),
            decode_image: sym!("heif_decode_image"),
            plane_readonly: sym!("heif_image_get_plane_readonly"),
            image_width: sym!("heif_image_get_width"),
            image_height: sym!("heif_image_get_height"),
            image_release: sym!("heif_image_release"),
            handle_release: sym!("heif_image_handle_release"),
            icc_size: sym!("heif_image_handle_get_raw_color_profile_size"),
            icc_read: sym!("heif_image_handle_get_raw_color_profile"),
            nclx_get: sym!("heif_image_handle_get_nclx_color_profile"),
            nclx_free: sym!("heif_nclx_color_profile_free"),
            _lib: lib,
        })
    })
    .as_ref()
}

/// Is libheif installed?
pub fn available() -> bool {
    api().is_some()
}

fn check(e: HeifError) -> Result<(), String> {
    if e.code == 0 {
        return Ok(());
    }
    let msg = if e.message.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(e.message) }
            .to_string_lossy()
            .into_owned()
    };
    Err(format!("libheif: {msg} (error {}/{})", e.code, e.subcode))
}

/// The colour space a HEIF image says it's in: its ICC profile (iPhone), or
/// else its nclx colour primaries (P3 or Rec. 2020 with an SDR curve).
///
/// # Safety
/// `handle` is a live image handle from `api`.
unsafe fn colour_source(api: &Api, handle: Ptr) -> Option<Source> {
    unsafe {
        let n = (api.icc_size)(handle);
        if n > 0 {
            let mut icc = vec![0u8; n];
            if check((api.icc_read)(handle, icc.as_mut_ptr().cast())).is_ok() {
                return Some(Source::Icc(icc));
            }
        }
        let mut nclx: *mut Nclx = std::ptr::null_mut();
        if check((api.nclx_get)(handle, &mut nclx)).is_err() || nclx.is_null() {
            return None;
        }
        let (primaries, transfer) = ((*nclx).color_primaries, (*nclx).transfer_characteristics);
        (api.nclx_free)(nclx);
        // HDR curves (PQ 16, HLG 18) aren't for an SDR screen: leave those.
        let sdr = matches!(transfer, 1 | 2 | 6 | 13 | 14 | 15);
        match primaries {
            12 if sdr => Some(Source::DisplayP3),
            9 if sdr => Some(Source::Bt2020),
            _ => None,
        }
    }
}

/// Decode the primary image of a HEIF file as 8-bit RGBA, rotated/mirrored as
/// stored, with the colour space it says it's in.
pub fn decode(path: &Path) -> Result<(RgbaImage, Option<Source>), String> {
    let api = api().ok_or(
        "HEIC/HEIF photos need libheif — install it with your package manager (e.g. libheif)",
    )?;
    let cpath = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    unsafe {
        let ctx = (api.context_alloc)();
        if ctx.is_null() {
            return Err("libheif: out of memory".into());
        }
        let mut handle: Ptr = std::ptr::null_mut();
        let mut img: Ptr = std::ptr::null_mut();
        let result = (|| {
            check((api.read_from_file)(ctx, cpath.as_ptr(), std::ptr::null()))?;
            check((api.primary_handle)(ctx, &mut handle))?;
            check((api.decode_image)(
                handle,
                &mut img,
                COLORSPACE_RGB,
                CHROMA_INTERLEAVED_RGBA,
                std::ptr::null(),
            ))?;
            let w = (api.image_width)(img, CHANNEL_INTERLEAVED);
            let h = (api.image_height)(img, CHANNEL_INTERLEAVED);
            let mut stride: c_int = 0;
            let data = (api.plane_readonly)(img, CHANNEL_INTERLEAVED, &mut stride);
            if data.is_null() || w <= 0 || h <= 0 || stride < w * 4 {
                return Err("libheif: no image data".to_string());
            }
            let (w, h, stride) = (w as usize, h as usize, stride as usize);
            let mut out = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                out.extend_from_slice(std::slice::from_raw_parts(data.add(y * stride), w * 4));
            }
            let img = RgbaImage::from_raw(w as u32, h as u32, out)
                .ok_or_else(|| "libheif: bad image size".to_string())?;
            Ok((img, colour_source(api, handle)))
        })();
        if !img.is_null() {
            (api.image_release)(img);
        }
        if !handle.is_null() {
            (api.handle_release)(handle);
        }
        (api.context_free)(ctx);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes a small photo with heif-enc (8-bit and 10-bit, like a Fujifilm .HIF)
    /// and checks it decodes at the right size with sensible colours.
    #[test]
    fn decodes_heic_written_by_heif_enc() {
        if !available()
            || std::process::Command::new("heif-enc")
                .arg("--help")
                .output()
                .is_err()
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!("glance-heic-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("src.png");
        let mut img = RgbaImage::new(320, 200);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x < 160 {
                image::Rgba([220, 40, 40, 255])
            } else {
                image::Rgba([40, 60, 220, 255])
            };
        }
        img.save(&png).unwrap();
        let mut decoded = 0;
        // 8-bit HEIC (iPhone-like), 10-bit .hif (like a Fujifilm X100VI), and AVIF.
        let cases: [(&str, &[&str]); 3] = [
            ("a.heic", &[]),
            ("b.hif", &["-b", "10"]),
            ("c.avif", &["--avif"]),
        ];
        for (name, extra) in cases {
            let out = dir.join(name);
            let ok = std::process::Command::new("heif-enc")
                .args(["-q", "90"])
                .args(extra)
                .arg("-o")
                .arg(&out)
                .arg(&png)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !ok {
                // This system's heif-enc can't write this format (no encoder for it).
                eprintln!("skipping {name}: heif-enc couldn't encode it here");
                continue;
            }
            let d = crate::files::load(&out, None).expect("decodes");
            assert_eq!((d.full_w, d.full_h), (320, 200), "{name}");
            let left = d.img.get_pixel(40, 100).0;
            let right = d.img.get_pixel(280, 100).0;
            assert!(
                left[0] > 150 && left[2] < 110,
                "{name}: left half red, got {left:?}"
            );
            assert!(
                right[2] > 150 && right[0] < 110,
                "{name}: right half blue, got {right:?}"
            );
            decoded += 1;
        }
        // Tagged Display P3 with nclx (as phones that don't embed a profile do):
        // shown converted to sRGB, so the red is redder.
        let p3 = dir.join("p3.heic");
        let ok = std::process::Command::new("heif-enc")
            .args([
                "-q",
                "90",
                "--colour_primaries",
                "12",
                "--transfer_characteristic",
                "13",
            ])
            .args(["--matrix_coefficients", "6", "-o"])
            .arg(&p3)
            .arg(&png)
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            let d = crate::files::load(&p3, None).expect("decodes");
            assert_eq!(d.colour.as_deref(), Some("Display P3"));
            let red = d.img.get_pixel(40, 100).0;
            assert!(
                red[0] > 230 && red[1] < 40,
                "P3 red shown in sRGB, got {red:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            decoded > 0,
            "heif-enc is installed but none of HEIC, 10-bit HIF or AVIF could be tested"
        );
    }
}
