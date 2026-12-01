//! User preferences, stored in ~/.config/glance/config.toml.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub enum SaveMode {
    /// Write `name-edit.jpg` next to the original; the original is never touched.
    #[default]
    Copy,
    /// Replace the original file.
    Overwrite,
    /// Replace the original, but first keep it in a `.originals` folder next to it.
    OverwriteBackup,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub save_mode: SaveMode,
    pub jpeg_quality: u8,
    /// Name of the RAW developer to launch without asking (None = ask each time).
    pub raw_developer: Option<String>,
    pub last_printer: Option<String>,
    pub thirds: bool,
    /// Printer options last used with each printer or preset (e.g. paper type, feeder).
    pub print_options: BTreeMap<String, BTreeMap<String, String>>,
    /// Print resolution chosen by hand for a printer or preset (absent: the driver's own).
    pub print_dpi: BTreeMap<String, u32>,
    /// Sharpening for print chosen for a printer or preset (absent: Standard).
    pub print_sharpen: BTreeMap<String, crate::sharpen::Level>,
    /// Hand-set sharpening numbers, from a `[sharpen]` table written by hand.
    #[serde(skip_serializing_if = "crate::sharpen::Overrides::is_empty")]
    pub sharpen: crate::sharpen::Overrides,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            save_mode: SaveMode::Copy,
            jpeg_quality: 95,
            raw_developer: None,
            last_printer: None,
            thirds: true,
            print_options: BTreeMap::new(),
            print_dpi: BTreeMap::new(),
            print_sharpen: BTreeMap::new(),
            sharpen: Default::default(),
        }
    }
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("glance").join("config.toml"))
}

impl Config {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Through a temporary file, so a crash halfway never leaves a cut-off
        // file that would reset every preference on the next start.
        if let Ok(s) = toml::to_string_pretty(self) {
            let tmp = p.with_extension("toml.tmp");
            if std::fs::write(&tmp, s).is_ok() && std::fs::rename(&tmp, &p).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}
