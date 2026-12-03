//! Settings profiles as JSON files. Per-game profiles are just named files in
//! the profile directory (`<config dir>/profiles/<name>.json`).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use protocol::Settings;
use serde::{Deserialize, Serialize};

/// Current profile file format.
pub const PROFILE_FORMAT: u32 = 1;

/// On-disk profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileFile {
    /// File format version ([`PROFILE_FORMAT`]).
    pub format: u32,
    /// Free-text note (e.g. which game, car).
    #[serde(default)]
    pub note: String,
    /// The settings.
    pub settings: Settings,
}

/// Write `settings` to `path` as JSON.
pub fn save_file(path: &Path, settings: &Settings, note: &str) -> Result<()> {
    let p = ProfileFile {
        format: PROFILE_FORMAT,
        note: note.to_owned(),
        settings: *settings,
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let json = serde_json::to_string_pretty(&p)?;
    fs::write(path, json).with_context(|| format!("writing {}", path.display()))
}

/// Read a profile from `path` and validate its settings.
pub fn load_file(path: &Path) -> Result<ProfileFile> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text).with_context(|| format!("in {}", path.display()))
}

/// Parse profile JSON. A bare `Settings` object is accepted as well.
pub fn parse(text: &str) -> Result<ProfileFile> {
    let p: ProfileFile = match serde_json::from_str(text) {
        Ok(p) => p,
        Err(e) => match serde_json::from_str::<Settings>(text) {
            Ok(settings) => ProfileFile {
                format: PROFILE_FORMAT,
                note: String::new(),
                settings,
            },
            Err(_) => return Err(e.into()),
        },
    };
    if p.format > PROFILE_FORMAT {
        bail!(
            "profile format {} is newer than this app ({PROFILE_FORMAT})",
            p.format
        );
    }
    p.settings
        .validate()
        .map_err(|e| anyhow::anyhow!("invalid settings: {e}"))?;
    Ok(p)
}

/// Check a profile name: non-empty, no path separators or leading dot.
pub fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        bail!("profile name is empty");
    }
    if name.starts_with('.')
        || name.chars().any(|c| {
            matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
        })
    {
        bail!("profile name contains characters not allowed in file names");
    }
    Ok(name)
}

/// The profile directory.
#[derive(Clone, Debug)]
pub struct ProfileStore {
    dir: PathBuf,
}

impl ProfileStore {
    /// Store in `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Platform config dir, e.g. `~/.config/open-ff-wheel/profiles` on Linux.
    pub fn default_dir() -> Option<PathBuf> {
        directories::ProjectDirs::from("org", "open-ff-wheel", "open-ff-wheel")
            .map(|d| d.config_dir().join("profiles"))
    }

    /// Directory path.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// File path for profile `name`.
    pub fn path(&self, name: &str) -> Result<PathBuf> {
        Ok(self.dir.join(format!("{}.json", check_name(name)?)))
    }

    /// Sorted profile names (missing directory = no profiles).
    pub fn list(&self) -> Result<Vec<String>> {
        let rd = match fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", self.dir.display())),
        };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    /// Save (overwrite) profile `name`.
    pub fn save(&self, name: &str, settings: &Settings, note: &str) -> Result<()> {
        save_file(&self.path(name)?, settings, note)
    }

    /// Load profile `name`.
    pub fn load(&self, name: &str) -> Result<ProfileFile> {
        load_file(&self.path(name)?)
    }

    /// Delete profile `name`.
    pub fn delete(&self, name: &str) -> Result<()> {
        let p = self.path(name)?;
        fs::remove_file(&p).with_context(|| format!("deleting {}", p.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_list_load_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(tmp.path().join("profiles"));
        assert!(store.list().unwrap().is_empty());
        let mut s = Settings::default();
        s.wheel.rotation_range_deg = 540.0;
        store.save("iRacing GT3", &s, "gt3 cars").unwrap();
        store.save("acc", &Settings::default(), "").unwrap();
        std::fs::write(store.dir().join("notes.txt"), "x").unwrap();
        assert_eq!(store.list().unwrap(), ["acc", "iRacing GT3"]);
        let p = store.load("iRacing GT3").unwrap();
        assert_eq!(p.settings, s);
        assert_eq!(p.note, "gt3 cars");
        store.delete("acc").unwrap();
        assert_eq!(store.list().unwrap(), ["iRacing GT3"]);
        assert!(store.load("acc").is_err());
    }

    #[test]
    fn rejects_bad_names_and_settings() {
        assert!(check_name("").is_err());
        assert!(check_name("../evil").is_err());
        assert!(check_name(".hidden").is_err());
        assert_eq!(check_name(" ok name ").unwrap(), "ok name");
        let mut s = Settings::default();
        s.brake.full_v = 1.0;
        let json = serde_json::to_string(&ProfileFile {
            format: 1,
            note: String::new(),
            settings: s,
        })
        .unwrap();
        assert!(parse(&json)
            .unwrap_err()
            .to_string()
            .contains("invalid settings"));
        let future = serde_json::to_string(&ProfileFile {
            format: 99,
            note: String::new(),
            settings: Settings::default(),
        })
        .unwrap();
        assert!(parse(&future).is_err());
    }

    #[test]
    fn accepts_bare_settings_json() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert_eq!(parse(&json).unwrap().settings, Settings::default());
        assert!(parse("{}").is_err());
    }
}
