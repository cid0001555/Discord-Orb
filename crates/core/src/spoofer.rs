use std::fs;
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::CoreError;

const FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '|', '?', '*'];
const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn stub_filename() -> &'static str {
    if cfg!(target_os = "windows") {
        "quest_stub.exe"
    } else {
        "quest_stub"
    }
}

fn is_windows_reserved(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    RESERVED_WINDOWS_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

fn is_drive_prefix(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub fn sanitize_executable_segments(raw: &str) -> Result<Vec<String>, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidExecutablePath(
            raw.to_string(),
            "path is empty".to_string(),
        ));
    }
    if trimmed.ends_with('/') || trimmed.ends_with('\\') {
        return Err(CoreError::InvalidExecutablePath(
            raw.to_string(),
            "path must end with an executable filename".to_string(),
        ));
    }

    let normalized = trimmed.replace('\\', "/");
    let mut segments = Vec::new();

    for part in normalized.split('/') {
        let part = part.trim();
        if part.is_empty() || part == "." || part == ".." {
            continue;
        }
        if segments.is_empty() && is_drive_prefix(part) {
            continue;
        }
        let cleaned = part.trim_end_matches('.');
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            continue;
        }
        if cleaned
            .chars()
            .any(|c| c.is_control() || FORBIDDEN_CHARS.contains(&c))
        {
            return Err(CoreError::InvalidExecutablePath(
                raw.to_string(),
                format!("segment '{part}' contains invalid filename characters"),
            ));
        }
        if is_windows_reserved(cleaned) {
            return Err(CoreError::InvalidExecutablePath(
                raw.to_string(),
                format!("segment '{part}' is a reserved device name"),
            ));
        }
        segments.push(cleaned.to_string());
    }

    if segments.is_empty() {
        return Err(CoreError::InvalidExecutablePath(
            raw.to_string(),
            "no valid path segments remain after sanitization".to_string(),
        ));
    }

    let relative = segments.iter().collect::<PathBuf>();
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(CoreError::InvalidExecutablePath(
            raw.to_string(),
            "sanitized path contains non-normal components".to_string(),
        ));
    }

    Ok(segments)
}

pub fn sanitize_relative_path(raw: &str) -> Result<PathBuf, CoreError> {
    let segments = sanitize_executable_segments(raw)?;
    Ok(segments.into_iter().collect())
}

pub fn sanitize_game_slug(name: &str, fallback_id: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut last_was_sep = false;

    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ' ' {
            if ch == ' ' || ch == '_' {
                if !last_was_sep {
                    slug.push(ch);
                    last_was_sep = true;
                }
            } else {
                slug.push(ch);
                last_was_sep = false;
            }
        } else if !last_was_sep {
            slug.push('_');
            last_was_sep = true;
        }
    }

    let trimmed = slug.trim_matches(|c| c == ' ' || c == '.' || c == '_');
    if trimmed.is_empty() {
        let safe_id: String = fallback_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_id.is_empty() {
            "Game".to_string()
        } else {
            format!("Game_{safe_id}")
        }
    } else if is_windows_reserved(trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

pub fn resolve_staged_path(
    spoof_root: &Path,
    game_name: &str,
    game_id: &str,
    raw_exec_name: &str,
) -> Result<PathBuf, CoreError> {
    if spoof_root.as_os_str().is_empty() {
        return Err(CoreError::InvalidExecutablePath(
            raw_exec_name.to_string(),
            "spoof root directory is empty".to_string(),
        ));
    }

    let segments = sanitize_executable_segments(raw_exec_name)?;
    let mut target = spoof_root.to_path_buf();
    if segments.len() == 1 {
        target.push(sanitize_game_slug(game_name, game_id));
    }
    for segment in segments {
        target.push(segment);
    }
    Ok(target)
}

pub fn locate_stub_binary() -> Result<PathBuf, CoreError> {
    let filename = stub_filename();
    let mut candidates = Vec::new();

    if let Ok(env_path) = std::env::var("QUESTRUNNER_STUB_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join(filename));
            if let Some(target_dir) = exe_dir.parent() {
                candidates.push(target_dir.join("release").join(filename));
                candidates.push(target_dir.join("debug").join(filename));
            }
            for ancestor in exe_dir.ancestors().take(5) {
                candidates.push(ancestor.join("target").join("release").join(filename));
                candidates.push(ancestor.join("target").join("debug").join(filename));
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("target").join("release").join(filename));
        candidates.push(cwd.join("target").join("debug").join(filename));
    }

    let mut unique = Vec::new();
    for path in candidates {
        if !unique.contains(&path) {
            unique.push(path);
        }
    }

    for path in &unique {
        if path.is_file() {
            return Ok(path.clone());
        }
    }

    let searched = unique
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(CoreError::StubNotFound { searched })
}

#[derive(Debug, Clone)]
pub struct StageOptions {
    pub spoof_root: PathBuf,
    pub game_name: String,
    pub game_id: String,
    pub executable_name: String,
    pub stub_path: PathBuf,
    pub steam_appid: Option<String>,
    pub cleanup_files_on_drop: bool,
    pub cleanup_empty_dirs_on_drop: bool,
}

#[derive(Debug, Default, Clone)]
pub struct CleanupReport {
    pub removed_files: Vec<PathBuf>,
    pub removed_dirs: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct StagedSession {
    pub executable_path: PathBuf,
    pub working_dir: PathBuf,
    pub created_files: Vec<PathBuf>,
    pub created_dirs: Vec<PathBuf>,
    pub wrote_steam_appid: bool,
    cleanup_files_on_drop: bool,
    cleanup_empty_dirs_on_drop: bool,
    cleaned: bool,
}

impl StagedSession {
    pub fn stage(opts: &StageOptions) -> Result<Self, CoreError> {
        let steam_appid = match opts.steam_appid.as_deref().map(str::trim) {
            Some("") | None => None,
            Some(id) if id.chars().all(|c| c.is_ascii_digit()) => Some(id.to_string()),
            Some(id) => return Err(CoreError::InvalidSteamAppId(id.to_string())),
        };

        if !opts.stub_path.is_file() {
            return Err(CoreError::StubNotFound {
                searched: opts.stub_path.display().to_string(),
            });
        }

        let executable_path = resolve_staged_path(
            &opts.spoof_root,
            &opts.game_name,
            &opts.game_id,
            &opts.executable_name,
        )?;
        let working_dir = executable_path
            .parent()
            .ok_or_else(|| {
                CoreError::InvalidExecutablePath(
                    opts.executable_name.clone(),
                    "target path has no parent directory".to_string(),
                )
            })?
            .to_path_buf();

        fs::create_dir_all(&opts.spoof_root)?;

        let mut session = Self {
            executable_path: executable_path.clone(),
            working_dir: working_dir.clone(),
            created_files: Vec::new(),
            created_dirs: Vec::new(),
            wrote_steam_appid: false,
            cleanup_files_on_drop: opts.cleanup_files_on_drop,
            cleanup_empty_dirs_on_drop: opts.cleanup_empty_dirs_on_drop,
            cleaned: false,
        };

        if let Err(err) = session.populate(opts, &steam_appid) {
            let _ = session.cleanup(true, true);
            return Err(err);
        }

        Ok(session)
    }

    fn populate(
        &mut self,
        opts: &StageOptions,
        steam_appid: &Option<String>,
    ) -> Result<(), CoreError> {
        let rel_dir = self
            .working_dir
            .strip_prefix(&opts.spoof_root)
            .unwrap_or_else(|_| Path::new(""));
        let mut cursor = opts.spoof_root.clone();
        for component in rel_dir.components() {
            cursor.push(component);
            if !cursor.exists() {
                fs::create_dir(&cursor)?;
                self.created_dirs.push(cursor.clone());
            }
        }

        let need_copy = if self.executable_path.exists() {
            if files_identical(&self.executable_path, &opts.stub_path)? {
                false
            } else {
                return Err(CoreError::TargetAlreadyExists(self.executable_path.clone()));
            }
        } else {
            true
        };

        if need_copy {
            fs::copy(&opts.stub_path, &self.executable_path)?;
        }
        set_executable_permissions(&self.executable_path)?;
        self.created_files.push(self.executable_path.clone());

        if let Some(appid) = steam_appid {
            let appid_path = self.working_dir.join("steam_appid.txt");
            if !appid_path.exists() {
                fs::write(&appid_path, appid)?;
                self.created_files.push(appid_path);
                self.wrote_steam_appid = true;
            }
        }

        Ok(())
    }

    pub fn cleanup(&mut self, remove_files: bool, remove_empty_dirs: bool) -> CleanupReport {
        if self.cleaned {
            return CleanupReport::default();
        }
        self.cleaned = true;

        let mut report = CleanupReport::default();
        if !remove_files {
            return report;
        }

        for file in self.created_files.iter().rev() {
            if !file.exists() {
                continue;
            }
            match remove_file_with_retry(file) {
                Ok(()) => report.removed_files.push(file.clone()),
                Err(err) => report
                    .warnings
                    .push(format!("failed to remove '{}': {err}", file.display())),
            }
        }

        if remove_empty_dirs {
            for dir in self.created_dirs.iter().rev() {
                match fs::remove_dir(dir) {
                    Ok(()) => report.removed_dirs.push(dir.clone()),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => report
                        .warnings
                        .push(format!("left directory '{}': {err}", dir.display())),
                }
            }
        }

        report
    }
}

impl Drop for StagedSession {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = self.cleanup(self.cleanup_files_on_drop, self.cleanup_empty_dirs_on_drop);
        }
    }
}

fn files_identical(a: &Path, b: &Path) -> Result<bool, std::io::Error> {
    let meta_a = fs::metadata(a)?;
    let meta_b = fs::metadata(b)?;
    if !meta_a.is_file() || !meta_b.is_file() || meta_a.len() != meta_b.len() {
        return Ok(false);
    }
    Ok(fs::read(a)? == fs::read(b)?)
}

fn remove_file_with_retry(path: &Path) -> Result<(), std::io::Error> {
    const MAX_ATTEMPTS: usize = 15;
    let mut last_err = None;

    for attempt in 0..MAX_ATTEMPTS {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                let retryable = err.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(err.raw_os_error(), Some(5 | 32 | 33));
                last_err = Some(err);
                if !retryable || attempt + 1 == MAX_ATTEMPTS {
                    break;
                }
                thread::sleep(Duration::from_millis(50 + (attempt as u64) * 25));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| std::io::Error::other("unknown file removal error")))
}

#[cfg(unix)]
fn set_executable_permissions(path: &Path) -> Result<(), std::io::Error> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)
}

#[cfg(not(unix))]
fn set_executable_permissions(_path: &Path) -> Result<(), std::io::Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn make_temp_dir(label: &str) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "questrunner_test_{label}_{}_{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sanitizes_traversal_slashes_and_prefixes() {
        let segments = sanitize_executable_segments(r" /../../Binaries\Win64/./Game.exe ").unwrap();
        assert_eq!(segments, vec!["Binaries", "Win64", "Game.exe"]);

        let drive = sanitize_executable_segments(r"C:\Program Files\MyGame\game.exe").unwrap();
        assert_eq!(drive, vec!["Program Files", "MyGame", "game.exe"]);

        let unix_abs = sanitize_executable_segments("/usr/local/bin/game").unwrap();
        assert_eq!(unix_abs, vec!["usr", "local", "bin", "game"]);

        assert!(sanitize_executable_segments("../../../").is_err());
        assert!(sanitize_executable_segments("").is_err());
        assert!(sanitize_executable_segments("foo/bar/").is_err());
        assert!(sanitize_executable_segments("game.exe:ads").is_err());
        assert!(sanitize_executable_segments("dir/CON.exe").is_err());
    }

    #[test]
    fn resolves_nested_and_flat_staged_paths() {
        let root = Path::new("library");

        let nested = resolve_staged_path(
            root,
            "My Game: Deluxe",
            "42",
            r"MyGame\Binaries\Win64\Game-Win64-Shipping.exe",
        )
        .unwrap();
        assert_eq!(
            nested,
            root.join("MyGame")
                .join("Binaries")
                .join("Win64")
                .join("Game-Win64-Shipping.exe")
        );

        let flat = resolve_staged_path(root, "My Game: Deluxe!", "42", "game.exe").unwrap();
        assert_eq!(flat, root.join("My Game_Deluxe").join("game.exe"));

        let reserved = resolve_staged_path(root, "NUL", "99", "game.exe").unwrap();
        assert_eq!(reserved, root.join("_NUL").join("game.exe"));

        let fallback = resolve_staged_path(root, "!!!", "99", "game.exe").unwrap();
        assert_eq!(fallback, root.join("Game_99").join("game.exe"));
    }

    #[test]
    fn stages_and_cleans_up_without_removing_existing_files() {
        let base = make_temp_dir("lifecycle");
        let spoof_root = base.join("Library");
        let stub_path = base.join("dummy_stub.exe");
        fs::write(&stub_path, b"dummy-stub-bytes").unwrap();

        let existing_dir = spoof_root.join("SharedDir");
        fs::create_dir_all(&existing_dir).unwrap();
        let existing_file = existing_dir.join("keep.txt");
        fs::write(&existing_file, b"keep").unwrap();

        let opts = StageOptions {
            spoof_root: spoof_root.clone(),
            game_name: "Test Game".into(),
            game_id: "100".into(),
            executable_name: "SharedDir/Binaries/Win64/TestGame.exe".into(),
            stub_path: stub_path.clone(),
            steam_appid: Some("480".into()),
            cleanup_files_on_drop: true,
            cleanup_empty_dirs_on_drop: true,
        };

        let mut session = StagedSession::stage(&opts).unwrap();
        assert_eq!(
            session.executable_path,
            spoof_root.join("SharedDir/Binaries/Win64/TestGame.exe")
        );
        assert_eq!(
            fs::read(&session.executable_path).unwrap(),
            b"dummy-stub-bytes"
        );
        let appid_path = session.working_dir.join("steam_appid.txt");
        assert_eq!(fs::read_to_string(&appid_path).unwrap(), "480");
        assert!(session.wrote_steam_appid);

        let report = session.cleanup(true, true);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert!(!session.executable_path.exists());
        assert!(!appid_path.exists());
        assert!(!spoof_root.join("SharedDir/Binaries").exists());
        assert!(existing_dir.exists());
        assert!(existing_file.exists());
        assert!(spoof_root.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn refuses_to_overwrite_existing_different_binary() {
        let base = make_temp_dir("no_clobber");
        let spoof_root = base.join("Library");
        let stub_path = base.join("dummy_stub.exe");
        fs::write(&stub_path, b"stub").unwrap();

        let real_exe = spoof_root.join("RealGame").join("real.exe");
        fs::create_dir_all(real_exe.parent().unwrap()).unwrap();
        fs::write(&real_exe, b"real-game-binary").unwrap();

        let opts = StageOptions {
            spoof_root,
            game_name: "RealGame".into(),
            game_id: "1".into(),
            executable_name: "RealGame/real.exe".into(),
            stub_path,
            steam_appid: None,
            cleanup_files_on_drop: true,
            cleanup_empty_dirs_on_drop: true,
        };

        let err = StagedSession::stage(&opts).unwrap_err();
        assert!(matches!(err, CoreError::TargetAlreadyExists(_)));
        assert_eq!(fs::read(&real_exe).unwrap(), b"real-game-binary");

        let _ = fs::remove_dir_all(&base);
    }
}
