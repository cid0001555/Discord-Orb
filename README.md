# QuestRunner

A lightweight, native Rust desktop application that launches a zero-overhead idle dummy process (`quest_stub`) matching a Discord-detectable game's expected executable filename, relative directory layout, and optional command-line arguments.

## Safety & Architectural Boundaries

- **No Discord authentication tokens:** Never reads, requests, stores, or transmits user tokens or LocalStorage/LevelDB files.
- **No client injection or patching:** Never hooks into Electron, modifies `asar` archives, opens DevTools, or calls authenticated Quest endpoints.
- **Public catalog only:** Fetches only Discord's public, unauthenticated detectable applications list (`https://discord.com/api/v9/applications/detectable`) and caches it locally.
- **Clean teardown & non-destructive staging:** Tracks every file and folder it creates, refuses to overwrite differing pre-existing executables, and uses OS-level lifecycle guards so dummy processes terminate if the GUI exits unexpectedly.

## Workspace Layout

```text
.
├── Cargo.toml                 # Workspace manifest & release optimization profile
├── build.ps1                  # Windows helper (builds release stub alongside GUI)
├── build.sh                   # Linux/macOS helper (builds release stub alongside GUI)
└── crates/
    ├── core/                  # quest-core library
    │   └── src/
    │       ├── lib.rs         # Shared errors, OS detection, helpers
    │       ├── config.rs      # Persistent config.json (paths, favorites, recent, custom games, timer)
    │       ├── catalog.rs     # Public catalog fetch, disk cache, indexed search/filtering
    │       ├── spoofer.rs     # Path sanitization, stub discovery, staging, retry-based cleanup
    │       └── runner.rs      # Process spawn, Windows Job Object / Linux PR_SET_PDEATHSIG, jitter timers
    ├── stub/                  # quest-stub (tiny idle binary; minimal Win32 window on Windows -> quest_stub)
    │   └── src/main.rs
    └── gui/                   # quest-runner (eframe/egui desktop UI -> questrunner)
        └── src/
            ├── main.rs        # Native window entry point
            ├── app.rs         # Application state, async catalog refresh, panels & modals
            ├── theme.rs       # Dark-mode styling & card helpers
            └── log.rs         # In-memory timestamped activity log
```

## Building & Running

### Windows (PowerShell)

```powershell
# Debug GUI + release-optimized stub copied alongside it:
.\build.ps1
.\target\debug\questrunner.exe

# Or full release build (both binaries placed in target\release\):
.\build.ps1 -Release
.\target\release\questrunner.exe
```

### Linux / macOS

```bash
chmod +x build.sh

# Debug GUI + release-optimized stub copied alongside it:
./build.sh
./target/debug/questrunner

# Or full release build (both binaries placed in target/release/):
./build.sh --release
./target/release/questrunner
```

### Manual Cargo Commands

```bash
cargo build --release -p quest-stub
cargo build --release -p quest-runner
# Or run tests across the workspace:
cargo test --workspace
```

You can also override stub discovery with the `QUESTRUNNER_STUB_PATH` environment variable.

## Data & Config Locations

Managed via `directories::ProjectDirs` (`dev.QuestRunner.QuestRunner`):

- **Windows:**
  - Config: `%APPDATA%\QuestRunner\QuestRunner\config\config.json`
  - Catalog cache: `%LOCALAPPDATA%\QuestRunner\QuestRunner\data\catalog.json`
  - Default spoof root: `C:\Games\Library`
- **Linux:**
  - Config: `~/.config/questrunner/config.json`
  - Catalog cache: `~/.local/share/questrunner/catalog.json`
  - Default spoof root: `~/Games/Library`

## Platform Notes

- **Windows:** `quest_stub` uses `windows_subsystem = "windows"` (so no console window ever flashes) and opens a minimal titled Win32 window with a blocking `GetMessageW` loop (~0% CPU) so Discord's Windows game scanner can observe a real window handle and title without altering the process's CLI arguments (the title and `Visible` / `Minimized` / `Hidden` mode are passed via environment variables). Each spawned child is assigned to a Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. File deletion retries briefly to handle transient OS/antivirus file handle locks. Make sure Discord Desktop is running with **User Settings → Activity Privacy → Share your detected activities with others** enabled, and confirm detection under **Registered Games**.
- **Linux:** Copied stubs are assigned `0o755` permissions. Each spawned child configures `prctl(PR_SET_PDEATHSIG, SIGTERM)` via `pre_exec` (with a parent-PID race check) so the kernel stops it if `questrunner` dies unexpectedly. Note that the `eframe`/`rfd` GUI requires standard GTK/X11 or Wayland development libraries when compiling from source.
