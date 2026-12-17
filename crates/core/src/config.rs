use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use directories::UserDirs;
use serde::{Deserialize, Serialize};

use crate::runner::{StubWindowMode, TimerConfig};
use crate::{host_discord_os, project_dirs, write_json_file, CoreError};

const MAX_RECENT_ITEMS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomGame {
    pub id: String,
    pub name: String,
    pub executable_path: String,
    pub arguments: Option<String>,
    pub steam_appid: Option<String>,
    pub os: String,
}

impl Default for CustomGame {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            executable_path: String::new(),
            arguments: None,
            steam_appid: None,
            os: host_discord_os().to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub spoof_root: PathBuf,
    pub favorites: Vec<String>,
    pub recent: Vec<String>,
    pub custom_games: Vec<CustomGame>,
    pub show_launchers: bool,
    pub show_all_os: bool,
    pub cleanup_files_on_stop: bool,
    pub cleanup_empty_dirs: bool,
    pub stub_window_mode: StubWindowMode,
    pub write_steam_appid: bool,
    pub steam_appids: BTreeMap<String, String>,
    pub timer: TimerConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            spoof_root: default_spoof_root(),
            favorites: Vec::new(),
            recent: Vec::new(),
            custom_games: Vec::new(),
            show_launchers: false,
            show_all_os: false,
            cleanup_files_on_stop: true,
            cleanup_empty_dirs: true,
            stub_window_mode: StubWindowMode::default(),
            write_steam_appid: false,
            steam_appids: BTreeMap::new(),
            timer: TimerConfig::default(),
        }
    }
}

pub fn default_spoof_root() -> PathBuf {
    if cfg!(target_os = "windows") {
        PathBuf::from(r"C:\Games\Library")
    } else {
        UserDirs::new()
            .map(|dirs| dirs.home_dir().join("Games").join("Library"))
            .unwrap_or_else(|| PathBuf::from("Games/Library"))
    }
}

impl AppConfig {
    pub fn default_path() -> Result<PathBuf, CoreError> {
        Ok(project_dirs()?.config_dir().join("config.json"))
    }

    pub fn load() -> Result<Self, CoreError> {
        let path = Self::default_path()?;
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let data = fs::read(path)?;
        Ok(serde_json::from_slice(&data)?)
    }

    pub fn save(&self) -> Result<(), CoreError> {
        let path = Self::default_path()?;
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), CoreError> {
        write_json_file(path, self)
    }

    pub fn is_favorite(&self, game_id: &str) -> bool {
        self.favorites.iter().any(|id| id == game_id)
    }

    pub fn toggle_favorite(&mut self, game_id: &str) -> bool {
        if let Some(pos) = self.favorites.iter().position(|id| id == game_id) {
            self.favorites.remove(pos);
            false
        } else {
            self.favorites.push(game_id.to_string());
            true
        }
    }

    pub fn record_recent(&mut self, game_id: &str) {
        self.recent.retain(|id| id != game_id);
        self.recent.insert(0, game_id.to_string());
        self.recent.truncate(MAX_RECENT_ITEMS);
    }

    pub fn next_custom_id(&self) -> String {
        let mut counter = 1u64;
        loop {
            let candidate = format!("custom-{counter}");
            if !self.custom_games.iter().any(|g| g.id == candidate) {
                return candidate;
            }
            counter += 1;
        }
    }

    pub fn remove_custom_game(&mut self, game_id: &str) -> bool {
        let before = self.custom_games.len();
        self.custom_games.retain(|g| g.id != game_id);
        if self.custom_games.len() != before {
            self.favorites.retain(|id| id != game_id);
            self.recent.retain(|id| id != game_id);
            self.steam_appids.remove(game_id);
            true
        } else {
            false
        }
    }
}
