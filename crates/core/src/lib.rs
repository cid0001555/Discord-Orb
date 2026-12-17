pub mod catalog;
pub mod config;
pub mod runner;
pub mod spoofer;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use directories::ProjectDirs;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("could not determine OS application data directory")]
    ProjectDirsUnavailable,

    #[error("network request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("failed to parse or serialize JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid executable path '{0}': {1}")]
    InvalidExecutablePath(String, String),

    #[error("invalid Steam AppID '{0}': expected digits only")]
    InvalidSteamAppId(String),

    #[error("could not locate quest_stub binary; searched: {searched}")]
    StubNotFound { searched: String },

    #[error("refusing to overwrite existing non-stub file at '{0}'")]
    TargetAlreadyExists(PathBuf),

    #[error("failed to configure process lifecycle guard: {0}")]
    ProcessGuard(String),

    #[error("failed to wait on or spawn process: {0}")]
    Process(String),
}

pub fn host_discord_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "unknown"
    }
}

pub fn project_dirs() -> Result<ProjectDirs, CoreError> {
    ProjectDirs::from("dev", "QuestRunner", "QuestRunner").ok_or(CoreError::ProjectDirsUnavailable)
}

pub fn format_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub(crate) fn write_json_file(path: &Path, value: &impl Serialize) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value)?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, bytes)?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            if let Err(retry_err) = fs::rename(&tmp_path, path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(retry_err.into());
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
    }
    Ok(())
}
