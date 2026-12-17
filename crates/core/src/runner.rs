use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::spoofer::{CleanupReport, StageOptions, StagedSession};
use crate::CoreError;

pub const QUEST_BASE_MINUTES: u32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StubWindowMode {
    #[default]
    Visible,
    Minimized,
    Hidden,
}

impl StubWindowMode {
    pub fn as_env_value(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Minimized => "minimized",
            Self::Hidden => "hidden",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Visible => "Visible (recommended)",
            Self::Minimized => "Minimized",
            Self::Hidden => "Hidden",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TimerMode {
    #[default]
    QuestPreset,
    Custom,
    Indefinite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimerConfig {
    pub mode: TimerMode,
    pub quest_jitter_min_minutes: u32,
    pub quest_jitter_max_minutes: u32,
    pub custom_base_minutes: u32,
    pub custom_jitter_min_minutes: u32,
    pub custom_jitter_max_minutes: u32,
}

impl Default for TimerConfig {
    fn default() -> Self {
        Self {
            mode: TimerMode::QuestPreset,
            quest_jitter_min_minutes: 2,
            quest_jitter_max_minutes: 8,
            custom_base_minutes: 15,
            custom_jitter_min_minutes: 0,
            custom_jitter_max_minutes: 5,
        }
    }
}

impl TimerConfig {
    pub fn minute_bounds(&self) -> Option<(u32, u32)> {
        match self.mode {
            TimerMode::QuestPreset => {
                let (lo, hi) = ordered(
                    self.quest_jitter_min_minutes,
                    self.quest_jitter_max_minutes,
                );
                Some((
                    QUEST_BASE_MINUTES.saturating_add(lo),
                    QUEST_BASE_MINUTES.saturating_add(hi),
                ))
            }
            TimerMode::Custom => {
                let (lo, hi) = ordered(
                    self.custom_jitter_min_minutes,
                    self.custom_jitter_max_minutes,
                );
                Some((
                    self.custom_base_minutes.saturating_add(lo),
                    self.custom_base_minutes.saturating_add(hi),
                ))
            }
            TimerMode::Indefinite => None,
        }
    }

    pub fn resolve_duration<R: Rng + ?Sized>(&self, rng: &mut R) -> Option<Duration> {
        let (min_minutes, max_minutes) = self.minute_bounds()?;
        let min_secs = u64::from(min_minutes) * 60;
        let max_secs = u64::from(max_minutes) * 60;
        let chosen = if min_secs == max_secs {
            min_secs
        } else {
            rng.random_range(min_secs..=max_secs)
        };
        Some(Duration::from_secs(chosen))
    }

    pub fn sample_duration(&self) -> Option<Duration> {
        let mut rng = rand::rng();
        self.resolve_duration(&mut rng)
    }
}

fn ordered(a: u32, b: u32) -> (u32, u32) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

pub fn split_arguments(raw: Option<&str>) -> Vec<String> {
    let Some(input) = raw.map(str::trim) else {
        return Vec::new();
    };
    if input.is_empty() {
        return Vec::new();
    }

    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == '\\' && q == '"' && chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    has_token = true;
                }
                c if c.is_whitespace() => {
                    if has_token {
                        args.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                c => {
                    current.push(c);
                    has_token = true;
                }
            },
        }
    }

    if has_token {
        args.push(current);
    }

    args
}

pub struct ActiveSession {
    pub game_id: String,
    pub game_name: String,
    pub executable_name: String,
    pub arguments: Vec<String>,
    pub pid: u32,
    pub started_at: Instant,
    pub started_at_utc: DateTime<Utc>,
    pub target_duration: Option<Duration>,
    pub wrote_steam_appid: bool,
    staged: StagedSession,
    child: Child,
    #[cfg(target_os = "windows")]
    job: Option<windows::JobObject>,
    cleanup_files_on_drop: bool,
    cleanup_empty_dirs_on_drop: bool,
    stopped: bool,
}

impl ActiveSession {
    pub fn start(
        stage_opts: &StageOptions,
        raw_arguments: Option<&str>,
        target_duration: Option<Duration>,
        window_mode: StubWindowMode,
    ) -> Result<Self, CoreError> {
        let mut staged = StagedSession::stage(stage_opts)?;
        let arguments = split_arguments(raw_arguments);

        let mut cmd = Command::new(&staged.executable_path);
        cmd.current_dir(&staged.working_dir)
            .args(&arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            cmd.env("QUESTRUNNER_WINDOW_TITLE", &stage_opts.game_name)
                .env("QUESTRUNNER_WINDOW_MODE", window_mode.as_env_value());
        }

        #[cfg(not(target_os = "windows"))]
        let _ = window_mode;

        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            let parent_pid = std::process::id() as libc::pid_t;
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(
                        libc::PR_SET_PDEATHSIG,
                        libc::SIGTERM as libc::c_ulong,
                        0 as libc::c_ulong,
                        0 as libc::c_ulong,
                        0 as libc::c_ulong,
                    ) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        libc::_exit(0);
                    }
                    Ok(())
                });
            }
        }

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = staged.cleanup(true, true);
                return Err(CoreError::Process(err.to_string()));
            }
        };

        #[cfg(target_os = "windows")]
        let job = match windows::JobObject::assign_child(&child) {
            Ok(job) => Some(job),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = staged.cleanup(true, true);
                return Err(err);
            }
        };

        let pid = child.id();
        let wrote_steam_appid = staged.wrote_steam_appid;

        Ok(Self {
            game_id: stage_opts.game_id.clone(),
            game_name: stage_opts.game_name.clone(),
            executable_name: stage_opts.executable_name.clone(),
            arguments,
            pid,
            started_at: Instant::now(),
            started_at_utc: Utc::now(),
            target_duration,
            wrote_steam_appid,
            staged,
            child,
            #[cfg(target_os = "windows")]
            job,
            cleanup_files_on_drop: stage_opts.cleanup_files_on_drop,
            cleanup_empty_dirs_on_drop: stage_opts.cleanup_empty_dirs_on_drop,
            stopped: false,
        })
    }

    pub fn staged_path(&self) -> &Path {
        &self.staged.executable_path
    }

    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.target_duration
            .map(|target| target.saturating_sub(self.elapsed()))
    }

    pub fn progress(&self) -> Option<f32> {
        let target = self.target_duration?;
        if target.is_zero() {
            return Some(1.0);
        }
        Some((self.elapsed().as_secs_f32() / target.as_secs_f32()).clamp(0.0, 1.0))
    }

    pub fn is_timer_expired(&self) -> bool {
        self.target_duration
            .is_some_and(|target| self.elapsed() >= target)
    }

    pub fn poll_exit(&mut self) -> Result<Option<ExitStatus>, CoreError> {
        self.child
            .try_wait()
            .map_err(|err| CoreError::Process(err.to_string()))
    }

    pub fn stop(mut self, cleanup_files: bool, cleanup_empty_dirs: bool) -> CleanupReport {
        self.terminate_child();
        self.stopped = true;
        self.staged.cleanup(cleanup_files, cleanup_empty_dirs)
    }

    fn terminate_child(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            #[cfg(target_os = "windows")]
            self.job.take();
            return;
        }

        #[cfg(unix)]
        {
            if let Ok(pid) = libc::pid_t::try_from(self.child.id()) {
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            for _ in 0..10 {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        let _ = self.child.kill();
        let _ = self.child.wait();

        #[cfg(target_os = "windows")]
        self.job.take();
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        if !self.stopped {
            self.terminate_child();
            self.stopped = true;
            let _ = self
                .staged
                .cleanup(self.cleanup_files_on_drop, self.cleanup_empty_dirs_on_drop);
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    use crate::CoreError;

    pub(super) struct JobObject {
        handle: HANDLE,
    }

    unsafe impl Send for JobObject {}

    impl JobObject {
        pub(super) fn assign_child(child: &Child) -> Result<Self, CoreError> {
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() {
                return Err(CoreError::ProcessGuard(format!(
                    "CreateJobObjectW failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let job = Self { handle };

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let ok = unsafe {
                SetInformationJobObject(
                    job.handle,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(CoreError::ProcessGuard(format!(
                    "SetInformationJobObject failed: {}",
                    std::io::Error::last_os_error()
                )));
            }

            let assigned = unsafe { AssignProcessToJobObject(job.handle, child.as_raw_handle()) };
            if assigned == 0 {
                return Err(CoreError::ProcessGuard(format!(
                    "AssignProcessToJobObject failed: {}",
                    std::io::Error::last_os_error()
                )));
            }

            Ok(job)
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::RngCore;

    struct XorShift64(u64);

    impl RngCore for XorShift64 {
        fn next_u32(&mut self) -> u32 {
            self.next_u64() as u32
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn fill_bytes(&mut self, dst: &mut [u8]) {
            for chunk in dst.chunks_mut(8) {
                let bytes = self.next_u64().to_le_bytes();
                chunk.copy_from_slice(&bytes[..chunk.len()]);
            }
        }
    }

    #[test]
    fn quest_preset_jitter_stays_within_bounds() {
        let cfg = TimerConfig::default();
        let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);
        let min_secs = (15 + 2) * 60;
        let max_secs = (15 + 8) * 60;

        let mut seen_distinct = std::collections::HashSet::new();
        for _ in 0..500 {
            let dur = cfg.resolve_duration(&mut rng).unwrap();
            assert!(dur.as_secs() >= min_secs && dur.as_secs() <= max_secs);
            seen_distinct.insert(dur.as_secs());
        }
        assert!(seen_distinct.len() > 20);
    }

    #[test]
    fn custom_and_indefinite_timers_handle_edge_cases() {
        let mut rng = XorShift64(42);

        let swapped = TimerConfig {
            mode: TimerMode::Custom,
            custom_base_minutes: 10,
            custom_jitter_min_minutes: 6,
            custom_jitter_max_minutes: 2,
            ..TimerConfig::default()
        };
        assert_eq!(swapped.minute_bounds(), Some((12, 16)));
        for _ in 0..100 {
            let secs = swapped.resolve_duration(&mut rng).unwrap().as_secs();
            assert!((12 * 60..=16 * 60).contains(&secs));
        }

        let exact = TimerConfig {
            mode: TimerMode::Custom,
            custom_base_minutes: 20,
            custom_jitter_min_minutes: 0,
            custom_jitter_max_minutes: 0,
            ..TimerConfig::default()
        };
        assert_eq!(
            exact.resolve_duration(&mut rng),
            Some(Duration::from_secs(20 * 60))
        );

        let indefinite = TimerConfig {
            mode: TimerMode::Indefinite,
            ..TimerConfig::default()
        };
        assert_eq!(indefinite.minute_bounds(), None);
        assert_eq!(indefinite.resolve_duration(&mut rng), None);
    }

    #[test]
    fn splits_cli_arguments_preserving_quotes_and_windows_paths() {
        assert!(split_arguments(None).is_empty());
        assert!(split_arguments(Some("   ")).is_empty());
        assert_eq!(
            split_arguments(Some(r#"-dx12 --config="C:\Games\My Game\cfg.ini" -windowed"#)),
            vec!["-dx12", r#"--config=C:\Games\My Game\cfg.ini"#, "-windowed"]
        );
        assert_eq!(
            split_arguments(Some(r#"--title "Hello World" 'single arg'"#)),
            vec!["--title", "Hello World", "single arg"]
        );
    }
}
