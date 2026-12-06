use std::path::PathBuf;

use anyhow::anyhow;

use crate::AppResult;

pub fn theme_path() -> AppResult<PathBuf> {
    std::env::home_dir()
        .map(|path| path.join(".config").join("tabiew").join("theme.toml"))
        .ok_or(anyhow!("Home dir not found"))
}

pub fn config_path() -> AppResult<PathBuf> {
    std::env::home_dir()
        .map(|path| path.join(".config").join("tabiew").join("config.toml"))
        .ok_or(anyhow!("Home dir not found"))
}

pub fn temp_dir_path() -> PathBuf {
    std::env::temp_dir().join(format!("tabiew-{}", std::process::id()))
}
