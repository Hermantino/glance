//! Finding and launching an installed RAW developer. glance itself never develops RAW.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Known RAW developers: display name and the executables that start them.
const DEVELOPERS: &[(&str, &[&str])] = &[
    ("darktable", &["darktable"]),
    ("RapidRAW", &["RapidRAW", "rapidraw"]),
    ("RAWmakase", &["rawmakase"]),
    ("RawTherapee", &["rawtherapee"]),
    ("ART", &["ART", "art"]),
    ("Ansel", &["ansel"]),
    ("digiKam", &["digikam"]),
    ("Adobe Lightroom", &["lightroom"]),
    ("Capture One", &["captureone", "CaptureOne"]),
];

fn find_in_path(bin: &str, paths: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(paths)
        .map(|d| d.join(bin))
        .find(|p| p.is_file())
}

/// Installed developers as (name, executable). Asked every frame while the
/// Preferences or Develop RAW window is open, so the search of PATH is
/// reused for a couple of seconds (long enough to stay cheap, short enough to
/// notice a developer installed meanwhile).
pub fn installed() -> Vec<(String, PathBuf)> {
    type Found = Option<(Instant, Vec<(String, PathBuf)>)>;
    static CACHE: Mutex<Found> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, devs)) = &*cache
        && t.elapsed() < Duration::from_secs(2)
    {
        return devs.clone();
    }
    let devs = search();
    *cache = Some((Instant::now(), devs.clone()));
    devs
}

fn search() -> Vec<(String, PathBuf)> {
    search_in(&std::env::var_os("PATH").unwrap_or_default())
}

/// The developers found in `paths` (a PATH-style list of folders).
fn search_in(paths: &std::ffi::OsStr) -> Vec<(String, PathBuf)> {
    DEVELOPERS
        .iter()
        .filter_map(|(name, bins)| {
            bins.iter()
                .find_map(|b| find_in_path(b, paths))
                .map(|p| (name.to_string(), p))
        })
        .collect()
}

/// What to suggest when nothing is installed: (name, how to get it).
pub fn suggestions() -> &'static [(&'static str, &'static str)] {
    if cfg!(target_os = "linux") {
        &[
            (
                "darktable",
                "sudo pacman -S darktable  (or your distribution's package manager)",
            ),
            ("RawTherapee", "sudo pacman -S rawtherapee"),
        ]
    } else if cfg!(target_os = "macos") {
        &[
            ("darktable", "https://www.darktable.org/install/"),
            (
                "Adobe Lightroom Classic",
                "https://www.adobe.com/products/photoshop-lightroom-classic.html",
            ),
        ]
    } else {
        &[
            ("darktable", "https://www.darktable.org/install/"),
            ("RawTherapee", "https://rawtherapee.com/downloads/"),
        ]
    }
}

pub fn launch(exe: &Path, file: &Path) -> Result<(), String> {
    let mut child = Command::new(exe)
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Reap it when it exits so it doesn't linger as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A developer installed in a folder on PATH is listed, under its name.
    #[test]
    fn finds_rawmakase_on_path() {
        let dir = std::env::temp_dir().join(format!("glance-raw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(search_in(dir.as_os_str()).is_empty());
        std::fs::write(dir.join("rawmakase"), b"#!/bin/sh\n").unwrap();
        let found = search_in(dir.as_os_str());
        assert_eq!(found, [("RAWmakase".to_string(), dir.join("rawmakase"))]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
