use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

use crate::config::{AppConfig, CustomGame};
use crate::{project_dirs, write_json_file, CoreError};

pub const DETECTABLE_URL: &str = "https://discord.com/api/v9/applications/detectable";

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableEntry {
    pub os: String,
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub is_launcher: bool,
    #[serde(default)]
    pub arguments: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ThirdPartySku {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub distributor: String,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectableApp {
    pub id: String,
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub aliases: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub executables: Vec<ExecutableEntry>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub third_party_skus: Vec<ThirdPartySku>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCache {
    pub last_updated: DateTime<Utc>,
    pub applications: Vec<DetectableApp>,
}

impl CatalogCache {
    pub fn default_path() -> Result<PathBuf, CoreError> {
        Ok(project_dirs()?.data_local_dir().join("catalog.json"))
    }

    pub fn load() -> Result<Option<Self>, CoreError> {
        let path = Self::default_path()?;
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Result<Option<Self>, CoreError> {
        if !path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(path)?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    pub fn save(&self) -> Result<(), CoreError> {
        let path = Self::default_path()?;
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), CoreError> {
        write_json_file(path, self)
    }
}

pub fn parse_catalog_json(bytes: &[u8]) -> Result<Vec<DetectableApp>, CoreError> {
    let mut apps: Vec<DetectableApp> = serde_json::from_slice(bytes)?;
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(apps)
}

pub async fn fetch_catalog() -> Result<CatalogCache, CoreError> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("QuestRunner/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?;

    let response = client.get(DETECTABLE_URL).send().await?.error_for_status()?;
    let bytes = response.bytes().await?;
    let applications = parse_catalog_json(&bytes)?;

    Ok(CatalogCache {
        last_updated: Utc::now(),
        applications,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserTab {
    All,
    Favorites,
    Recent,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub executables: Vec<ExecutableEntry>,
    pub steam_skus: Vec<String>,
    pub is_custom: bool,
    pub default_steam_appid: Option<String>,
}

impl GameEntry {
    pub fn from_detectable(app: &DetectableApp) -> Self {
        let mut steam_skus = Vec::new();
        for sku in &app.third_party_skus {
            if sku.distributor.eq_ignore_ascii_case("steam") {
                if let Some(id) = sku.id.as_deref().map(str::trim) {
                    if !id.is_empty()
                        && id.chars().all(|c| c.is_ascii_digit())
                        && !steam_skus.iter().any(|s| s == id)
                    {
                        steam_skus.push(id.to_string());
                    }
                }
            }
        }
        Self {
            id: app.id.clone(),
            name: app.name.clone(),
            aliases: app.aliases.clone(),
            executables: app.executables.clone(),
            steam_skus,
            is_custom: false,
            default_steam_appid: None,
        }
    }

    pub fn from_custom(custom: &CustomGame) -> Self {
        Self {
            id: custom.id.clone(),
            name: custom.name.clone(),
            aliases: Vec::new(),
            executables: vec![ExecutableEntry {
                os: custom.os.clone(),
                name: custom.executable_path.clone(),
                is_launcher: false,
                arguments: custom.arguments.clone(),
            }],
            steam_skus: Vec::new(),
            is_custom: true,
            default_steam_appid: custom.steam_appid.clone(),
        }
    }

    pub fn matching_executables(
        &self,
        host_os: &str,
        include_all_os: bool,
        include_launchers: bool,
    ) -> Vec<&ExecutableEntry> {
        self.executables
            .iter()
            .filter(|exe| {
                let os_ok = include_all_os || exe.os.eq_ignore_ascii_case(host_os);
                let launcher_ok = include_launchers || !exe.is_launcher;
                os_ok && launcher_ok
            })
            .collect()
    }
}

struct IndexedGame {
    entry: GameEntry,
    name_lower: String,
    id_lower: String,
    aliases_lower: Vec<String>,
    exec_names_lower: Vec<String>,
}

#[derive(Default)]
pub struct CatalogIndex {
    items: Vec<IndexedGame>,
    by_id: HashMap<String, usize>,
}

impl CatalogIndex {
    pub fn build(apps: &[DetectableApp], custom_games: &[CustomGame]) -> Self {
        let mut items = Vec::with_capacity(apps.len() + custom_games.len());
        let mut by_id = HashMap::with_capacity(apps.len() + custom_games.len());

        for custom in custom_games {
            Self::push_entry(&mut items, &mut by_id, GameEntry::from_custom(custom));
        }
        for app in apps {
            Self::push_entry(&mut items, &mut by_id, GameEntry::from_detectable(app));
        }

        items.sort_by(|a, b| {
            a.name_lower
                .cmp(&b.name_lower)
                .then_with(|| a.id_lower.cmp(&b.id_lower))
        });

        by_id.clear();
        for (idx, item) in items.iter().enumerate() {
            by_id.insert(item.entry.id.clone(), idx);
        }

        Self { items, by_id }
    }

    fn push_entry(
        items: &mut Vec<IndexedGame>,
        by_id: &mut HashMap<String, usize>,
        entry: GameEntry,
    ) {
        if by_id.contains_key(&entry.id) {
            return;
        }
        let name_lower = entry.name.to_lowercase();
        let id_lower = entry.id.to_lowercase();
        let aliases_lower = entry.aliases.iter().map(|a| a.to_lowercase()).collect();
        let exec_names_lower = entry
            .executables
            .iter()
            .map(|e| e.name.to_lowercase())
            .collect();
        let idx = items.len();
        by_id.insert(entry.id.clone(), idx);
        items.push(IndexedGame {
            entry,
            name_lower,
            id_lower,
            aliases_lower,
            exec_names_lower,
        });
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&GameEntry> {
        self.items.get(index).map(|item| &item.entry)
    }

    pub fn get_by_id(&self, id: &str) -> Option<&GameEntry> {
        self.by_id.get(id).and_then(|&idx| self.get(idx))
    }

    pub fn filter(
        &self,
        tab: BrowserTab,
        query: &str,
        config: &AppConfig,
        host_os: &str,
    ) -> Vec<usize> {
        let query_lower = query.trim().to_lowercase();
        let tokens: Vec<&str> = query_lower.split_whitespace().collect();

        match tab {
            BrowserTab::Recent => config
                .recent
                .iter()
                .filter_map(|id| self.by_id.get(id).copied())
                .filter(|&idx| matches_query(&self.items[idx], &tokens))
                .collect(),
            BrowserTab::Favorites => self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| config.is_favorite(&item.entry.id))
                .filter(|(_, item)| matches_query(item, &tokens))
                .map(|(idx, _)| idx)
                .collect(),
            BrowserTab::Custom => self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.entry.is_custom)
                .filter(|(_, item)| matches_query(item, &tokens))
                .map(|(idx, _)| idx)
                .collect(),
            BrowserTab::All => self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    item.entry.is_custom
                        || !item
                            .entry
                            .matching_executables(host_os, config.show_all_os, config.show_launchers)
                            .is_empty()
                })
                .filter(|(_, item)| matches_query(item, &tokens))
                .map(|(idx, _)| idx)
                .collect(),
        }
    }
}

fn matches_query(item: &IndexedGame, tokens: &[&str]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    tokens.iter().all(|token| {
        item.name_lower.contains(token)
            || item.id_lower.contains(token)
            || item.aliases_lower.iter().any(|a| a.contains(token))
            || item.exec_names_lower.iter().any(|e| e.contains(token))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_detectable_payload_with_missing_and_null_fields() {
        let json = br#"[
            {
                "id": "123456",
                "name": "Example Quest Game",
                "aliases": ["EQG", "Example"],
                "icon": "ignored_hash",
                "executables": [
                    {
                        "os": "win32",
                        "name": "bin/win64/game.exe",
                        "is_launcher": false,
                        "arguments": "-dx12"
                    },
                    {
                        "os": "win32",
                        "name": "launcher.exe",
                        "is_launcher": true
                    },
                    {
                        "os": "linux",
                        "name": "game.x86_64"
                    }
                ],
                "third_party_skus": [
                    { "distributor": "steam", "id": "3230960" },
                    { "distributor": "epic", "id": "FF2E32" },
                    { "distributor": "steam", "id": null }
                ]
            },
            {
                "id": "789",
                "name": "Minimal Entry",
                "aliases": null,
                "executables": null
            },
            {
                "id": "001",
                "name": "Bare Entry"
            }
        ]"#;

        let apps = parse_catalog_json(json).expect("valid payload");
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0].name, "Bare Entry");
        assert!(apps[0].aliases.is_empty());
        assert!(apps[0].executables.is_empty());

        let example = apps.iter().find(|a| a.id == "123456").unwrap();
        assert_eq!(example.aliases, vec!["EQG", "Example"]);
        assert_eq!(example.executables.len(), 3);
        assert_eq!(example.executables[0].arguments.as_deref(), Some("-dx12"));
        assert!(!example.executables[0].is_launcher);
        assert!(example.executables[1].is_launcher);
        assert!(!example.executables[2].is_launcher);
        assert!(example.executables[2].arguments.is_none());
        assert_eq!(GameEntry::from_detectable(example).steam_skus, vec!["3230960"]);

        let minimal = apps.iter().find(|a| a.id == "789").unwrap();
        assert!(minimal.aliases.is_empty());
        assert!(minimal.executables.is_empty());
    }

    #[test]
    fn filters_by_os_launcher_query_and_tabs() {
        let apps = vec![
            DetectableApp {
                id: "1".into(),
                name: "Alpha Space".into(),
                aliases: vec!["StarAlpha".into()],
                executables: vec![
                    ExecutableEntry {
                        os: "win32".into(),
                        name: "alpha/space.exe".into(),
                        is_launcher: false,
                        arguments: None,
                    },
                    ExecutableEntry {
                        os: "win32".into(),
                        name: "alpha/launcher.exe".into(),
                        is_launcher: true,
                        arguments: None,
                    },
                ],
                third_party_skus: vec![],
            },
            DetectableApp {
                id: "2".into(),
                name: "Linux Only".into(),
                aliases: vec![],
                executables: vec![ExecutableEntry {
                    os: "linux".into(),
                    name: "linux_game".into(),
                    is_launcher: false,
                    arguments: None,
                }],
                third_party_skus: vec![],
            },
            DetectableApp {
                id: "3".into(),
                name: "Launcher Only".into(),
                aliases: vec![],
                executables: vec![ExecutableEntry {
                    os: "win32".into(),
                    name: "setup_launcher.exe".into(),
                    is_launcher: true,
                    arguments: None,
                }],
                third_party_skus: vec![],
            },
        ];

        let mut config = AppConfig::default();
        config.custom_games.push(CustomGame {
            id: "custom-1".into(),
            name: "My New Game".into(),
            executable_path: "New/Game.exe".into(),
            ..CustomGame::default()
        });
        config.toggle_favorite("2");
        config.record_recent("1");
        config.record_recent("custom-1");

        let index = CatalogIndex::build(&apps, &config.custom_games);

        let all_win = index.filter(BrowserTab::All, "", &config, "win32");
        assert_eq!(all_win.len(), 2);

        let alias_hit = index.filter(BrowserTab::All, "staralpha", &config, "win32");
        assert_eq!(alias_hit.len(), 1);
        assert_eq!(index.get(alias_hit[0]).unwrap().id, "1");

        let exe_hit = index.filter(BrowserTab::All, "space.exe", &config, "win32");
        assert_eq!(exe_hit.len(), 1);

        let recent = index.filter(BrowserTab::Recent, "", &config, "win32");
        assert_eq!(
            recent
                .iter()
                .map(|&i| index.get(i).unwrap().id.as_str())
                .collect::<Vec<_>>(),
            vec!["custom-1", "1"]
        );

        let favs = index.filter(BrowserTab::Favorites, "", &config, "win32");
        assert_eq!(favs.len(), 1);
        assert_eq!(index.get(favs[0]).unwrap().id, "2");

        let custom = index.filter(BrowserTab::Custom, "", &config, "win32");
        assert_eq!(custom.len(), 1);
        assert_eq!(index.get(custom[0]).unwrap().id, "custom-1");

        config.show_all_os = true;
        config.show_launchers = true;
        let all_everything = index.filter(BrowserTab::All, "", &config, "win32");
        assert_eq!(all_everything.len(), 4);
    }
}
