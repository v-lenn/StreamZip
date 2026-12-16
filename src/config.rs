use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchMode {
    #[default]
    Gui,
    Tui,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub default_launch_mode: LaunchMode,
    pub default_output_dir: Option<PathBuf>,
    pub last_output_dir: Option<PathBuf>,
    pub default_concurrency: Option<usize>,
    pub default_verify_first: bool,
    pub default_no_log: bool,
    pub default_keep: bool,
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        ProjectDirs::from("", "", "StreamZip").map(|dirs| dirs.config_dir().join("config.json"))
    }

    pub fn load() -> Self {
        match Self::config_path() {
            Some(path) => Self::load_from(&path),
            None => Self::default(),
        }
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::config_path()
            .ok_or_else(|| anyhow::anyhow!("could not determine user config directory"))?;
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = PathBuf::from(format!("{}.tmp", path.display()));
        {
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp_path)?;
            let mut writer = BufWriter::new(f);
            serde_json::to_writer_pretty(&mut writer, self)?;
            writer.flush()?;
            let inner = writer
                .into_inner()
                .map_err(|e| anyhow::anyhow!("config flush failed: {}", e.error()))?;
            inner.sync_all()?;
        }
        match fs::rename(&tmp_path, path) {
            Ok(()) => Ok(()),
            Err(e) => {
                if path.exists() {
                    let _ = fs::remove_file(path);
                    fs::rename(&tmp_path, path)?;
                    Ok(())
                } else {
                    Err(e.into())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_roundtrip() {
        let dir = std::env::temp_dir().join("strzip_test_config");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");

        let cfg = AppConfig {
            default_launch_mode: LaunchMode::Tui,
            default_output_dir: Some(PathBuf::from("E:\\Games")),
            last_output_dir: Some(PathBuf::from("E:\\Games\\Test")),
            default_concurrency: Some(6),
            default_verify_first: true,
            default_no_log: true,
            default_keep: false,
        };
        cfg.save_to(&path).unwrap();

        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }
}
