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
    /// The preferences, or the defaults if there are none yet. The file may
    /// be edited by hand (a `[sharpen]` table), so if it can't be read it's
    /// copied to config.toml.bad first, since the next save would replace it
    /// with the defaults. Returns what went wrong, to show.
    pub fn load_checked() -> (Self, Option<String>) {
        match path() {
            Some(p) => Self::load_checked_from(&p),
            None => (Self::default(), None),
        }
    }

    fn load_checked_from(p: &std::path::Path) -> (Self, Option<String>) {
        let Ok(text) = std::fs::read_to_string(p) else {
            return (Self::default(), None);
        };
        match toml::from_str(&text) {
            Ok(c) => (c, None),
            Err(e) => {
                let bad = p.with_extension("toml.bad");
                let kept = std::fs::copy(p, &bad).is_ok();
                let why = e.to_string();
                let why = why.lines().next().unwrap_or("").trim_end_matches(':');
                (
                    Self::default(),
                    Some(format!(
                        "Couldn't read config.toml ({why}): using default preferences.{}",
                        if kept {
                            format!(" Your file is kept as {}.", bad.display())
                        } else {
                            String::new()
                        }
                    )),
                )
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A `[sharpen]` section added by hand at the end of the file (as the
    /// README says) is read, and kept when glance saves its preferences.
    #[test]
    fn hand_written_sharpen_section_survives_a_save() {
        let file = "save_mode = \"Copy\"\njpeg_quality = 95\nthirds = true\n\n\
                    [print_options.EPSON]\nMediaType = \"Glossy\"\n\n\
                    [print_sharpen]\nEPSON = \"Low\"\n\n\
                    [sharpen]\nstandard = 0.7\n";
        let c: Config = toml::from_str(file).unwrap();
        assert_eq!(c.sharpen.tuning().standard, 0.7);
        let again: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(again.sharpen.tuning().standard, 0.7);
        assert_eq!(
            again.sharpen.tuning().low,
            crate::sharpen::Tuning::default().low
        );
        assert_eq!(again.jpeg_quality, 95);
    }

    /// A typo in a hand-edited file: glance starts with the defaults, says
    /// why, and keeps the file as config.toml.bad before any save replaces it.
    #[test]
    fn unreadable_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("glance-config-{}", std::process::id()));
        let file = dir.join("glance").join("config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "jpeg_quality = 95\n[sharpen]\nstandard = 0,7\n").unwrap();
        let (c, problem) = Config::load_checked_from(&file);
        let problem = problem.expect("the problem is reported");
        assert!(problem.contains("line 3"), "{problem}");
        assert!(problem.contains("config.toml.bad"), "{problem}");
        assert_eq!(c.jpeg_quality, Config::default().jpeg_quality);
        assert_eq!(
            std::fs::read(file.with_extension("toml.bad")).unwrap(),
            std::fs::read(&file).unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
