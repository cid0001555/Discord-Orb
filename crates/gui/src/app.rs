use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use eframe::egui::{
    self, Align, Align2, Button, CentralPanel, Color32, ComboBox, Context, CornerRadius, DragValue,
    Frame, Label, Layout, Margin, ProgressBar, RichText, ScrollArea, Sense, SidePanel, Stroke,
    TextEdit, TopBottomPanel, UserAttentionType, Vec2, ViewportCommand, Window,
};
use quest_core::catalog::{
    fetch_catalog, BrowserTab, CatalogCache, CatalogIndex, DetectableApp, ExecutableEntry,
};
use quest_core::config::{AppConfig, CustomGame};
use quest_core::runner::{ActiveSession, StubWindowMode, TimerMode, QUEST_BASE_MINUTES};
use quest_core::spoofer::{
    locate_stub_binary, resolve_staged_path, sanitize_executable_segments, CleanupReport,
    StageOptions,
};
use quest_core::{format_duration, host_discord_os};
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::log::{ActivityLog, LogLevel};
use crate::theme;

enum CatalogEvent {
    Loaded(CatalogCache),
    Failed(String),
}

struct StatusBanner {
    level: LogLevel,
    message: String,
}

struct CustomGameForm {
    open: bool,
    name: String,
    executable_path: String,
    arguments: String,
    steam_appid: String,
    os: String,
    error: Option<String>,
}

impl Default for CustomGameForm {
    fn default() -> Self {
        Self {
            open: false,
            name: String::new(),
            executable_path: String::new(),
            arguments: String::new(),
            steam_appid: String::new(),
            os: host_discord_os().to_string(),
            error: None,
        }
    }
}

impl CustomGameForm {
    fn reset_and_open(&mut self) {
        self.name.clear();
        self.executable_path.clear();
        self.arguments.clear();
        self.steam_appid.clear();
        self.os = host_discord_os().to_string();
        self.error = None;
        self.open = true;
    }
}

pub struct QuestRunnerApp {
    runtime: Runtime,
    config: AppConfig,
    config_dirty: bool,
    spoof_root_input: String,
    cached_apps: Vec<DetectableApp>,
    last_updated: Option<DateTime<Utc>>,
    index: CatalogIndex,
    filtered_indices: Vec<usize>,
    active_tab: BrowserTab,
    search_query: String,
    selected_game_id: Option<String>,
    selected_exe_index: usize,
    steam_appid_input: String,
    show_settings: bool,
    show_log: bool,
    custom_form: CustomGameForm,
    catalog_tx: Sender<CatalogEvent>,
    catalog_rx: Receiver<CatalogEvent>,
    is_refreshing: bool,
    active_session: Option<ActiveSession>,
    timer_wakeup: Option<JoinHandle<()>>,
    banner: Option<StatusBanner>,
    log: ActivityLog,
    detected_stub: Result<PathBuf, String>,
}

impl QuestRunnerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);

        let runtime = Runtime::new().expect("failed to initialize tokio runtime");
        let mut log = ActivityLog::default();

        let config = match AppConfig::load() {
            Ok(cfg) => cfg,
            Err(err) => {
                log.warn(format!("Could not read config.json ({err}); using defaults."));
                AppConfig::default()
            }
        };
        let spoof_root_input = config.spoof_root.display().to_string();

        let (catalog_tx, catalog_rx) = mpsc::channel();
        let (cached_apps, last_updated, should_fetch) = match CatalogCache::load() {
            Ok(Some(cache)) => {
                log.info(format!(
                    "Loaded {} detectable applications from local cache.",
                    cache.applications.len()
                ));
                (cache.applications, Some(cache.last_updated), false)
            }
            Ok(None) => {
                log.info("No local catalog cache found. Fetching from Discord public API...");
                (Vec::new(), None, true)
            }
            Err(err) => {
                log.warn(format!(
                    "Failed to load cached catalog ({err}). Fetching fresh copy..."
                ));
                (Vec::new(), None, true)
            }
        };

        let detected_stub = locate_stub_binary().map_err(|e| e.to_string());
        if let Err(err) = &detected_stub {
            log.warn(err.clone());
        }

        let mut app = Self {
            runtime,
            config,
            config_dirty: false,
            spoof_root_input,
            cached_apps,
            last_updated,
            index: CatalogIndex::default(),
            filtered_indices: Vec::new(),
            active_tab: BrowserTab::All,
            search_query: String::new(),
            selected_game_id: None,
            selected_exe_index: 0,
            steam_appid_input: String::new(),
            show_settings: false,
            show_log: true,
            custom_form: CustomGameForm::default(),
            catalog_tx,
            catalog_rx,
            is_refreshing: false,
            active_session: None,
            timer_wakeup: None,
            banner: None,
            log,
            detected_stub,
        };

        app.rebuild_index();
        if should_fetch {
            app.start_catalog_refresh(&cc.egui_ctx);
        }

        app
    }

    fn rebuild_index(&mut self) {
        self.index = CatalogIndex::build(&self.cached_apps, &self.config.custom_games);
        self.rebuild_filter();
    }

    fn rebuild_filter(&mut self) {
        self.filtered_indices = self.index.filter(
            self.active_tab,
            &self.search_query,
            &self.config,
            host_discord_os(),
        );
    }

    fn select_game(&mut self, game_id: String) {
        if self.selected_game_id.as_deref() == Some(game_id.as_str()) {
            return;
        }
        self.selected_exe_index = 0;
        self.steam_appid_input = self
            .config
            .steam_appids
            .get(&game_id)
            .cloned()
            .or_else(|| {
                self.index
                    .get_by_id(&game_id)
                    .and_then(|g| g.default_steam_appid.clone())
            })
            .unwrap_or_default();
        self.selected_game_id = Some(game_id);
    }

    fn flush_config_if_dirty(&mut self, ctx: &Context) {
        if self.config_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.save_config();
        }
    }

    fn save_config(&mut self) {
        self.config_dirty = false;
        if let Err(err) = self.config.save() {
            self.log.error(format!("Failed to save config.json: {err}"));
        }
    }

    fn start_catalog_refresh(&mut self, ctx: &Context) {
        if self.is_refreshing {
            return;
        }
        self.is_refreshing = true;
        let tx = self.catalog_tx.clone();
        let repaint_ctx = ctx.clone();
        self.runtime.spawn(async move {
            let event = match fetch_catalog().await {
                Ok(cache) => CatalogEvent::Loaded(cache),
                Err(err) => CatalogEvent::Failed(err.to_string()),
            };
            let _ = tx.send(event);
            repaint_ctx.request_repaint();
        });
    }

    fn poll_background_events(&mut self, ctx: &Context) {
        while let Ok(event) = self.catalog_rx.try_recv() {
            self.is_refreshing = false;
            match event {
                CatalogEvent::Loaded(cache) => {
                    let count = cache.applications.len();
                    if let Err(err) = cache.save() {
                        self.log
                            .warn(format!("Fetched {count} games, but failed to write cache: {err}"));
                    } else {
                        self.log
                            .success(format!("Catalog refreshed: {count} applications cached."));
                    }
                    self.cached_apps = cache.applications;
                    self.last_updated = Some(cache.last_updated);
                    self.rebuild_index();
                }
                CatalogEvent::Failed(err) => {
                    self.log.error(format!("Catalog refresh failed: {err}"));
                    self.banner = Some(StatusBanner {
                        level: LogLevel::Error,
                        message: format!("Catalog refresh failed: {err}"),
                    });
                }
            }
        }

        let mut finish_reason: Option<(LogLevel, String)> = None;
        if let Some(session) = self.active_session.as_mut() {
            match session.poll_exit() {
                Ok(Some(status)) => {
                    if status.success() {
                        finish_reason = Some((
                            LogLevel::Info,
                            format!(
                                "Placeholder window for '{}' (PID {}) was closed.",
                                session.game_name, session.pid
                            ),
                        ));
                    } else {
                        finish_reason = Some((
                            LogLevel::Warn,
                            format!(
                                "Process for '{}' (PID {}) exited externally ({status}).",
                                session.game_name, session.pid
                            ),
                        ));
                    }
                }
                Ok(None) => {
                    if session.is_timer_expired() {
                        let elapsed = format_duration(session.elapsed());
                        finish_reason = Some((
                            LogLevel::Success,
                            format!(
                                "Session complete for '{}' after {elapsed}. Stopped and cleaned up.",
                                session.game_name
                            ),
                        ));
                    }
                }
                Err(err) => {
                    self.log.warn(format!("Error checking child status: {err}"));
                }
            }
        }

        if let Some((level, message)) = finish_reason {
            self.stop_active_session(level, &message);
            if level == LogLevel::Success {
                ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                    UserAttentionType::Informational,
                ));
            }
        }
    }

    fn start_emulation(&mut self, ctx: &Context, game_id: &str, exe: &ExecutableEntry) {
        if self.active_session.is_some() {
            return;
        }
        let Some(game) = self.index.get_by_id(game_id).cloned() else {
            return;
        };

        let stub_path = match locate_stub_binary() {
            Ok(path) => {
                self.detected_stub = Ok(path.clone());
                path
            }
            Err(err) => {
                let msg = err.to_string();
                self.detected_stub = Err(msg.clone());
                self.log.error(msg.clone());
                self.banner = Some(StatusBanner {
                    level: LogLevel::Error,
                    message: msg,
                });
                return;
            }
        };

        let trimmed_appid = self.steam_appid_input.trim().to_string();
        if trimmed_appid.is_empty() {
            self.config.steam_appids.remove(&game.id);
        } else {
            self.config
                .steam_appids
                .insert(game.id.clone(), trimmed_appid.clone());
        }

        let steam_appid = if self.config.write_steam_appid && !trimmed_appid.is_empty() {
            Some(trimmed_appid)
        } else {
            None
        };

        let target_duration = self.config.timer.sample_duration();
        let opts = StageOptions {
            spoof_root: self.config.spoof_root.clone(),
            game_name: game.name.clone(),
            game_id: game.id.clone(),
            executable_name: exe.name.clone(),
            stub_path: stub_path.clone(),
            steam_appid,
            cleanup_files_on_drop: self.config.cleanup_files_on_stop,
            cleanup_empty_dirs_on_drop: self.config.cleanup_empty_dirs,
        };

        match ActiveSession::start(
            &opts,
            exe.arguments.as_deref(),
            target_duration,
            self.config.stub_window_mode,
        ) {
            Ok(session) => {
                self.banner = None;
                self.log.info(format!(
                    "Staged stub '{}' -> '{}'",
                    stub_path.display(),
                    session.staged_path().display()
                ));
                if session.wrote_steam_appid {
                    self.log.info("Wrote placeholder steam_appid.txt in target folder.");
                }
                let args_note = if session.arguments.is_empty() {
                    String::new()
                } else {
                    format!(" with args {:?}", session.arguments)
                };
                let timer_note = match session.target_duration {
                    Some(dur) => format!("target {}", format_duration(dur)),
                    None => "indefinite timer".to_string(),
                };
                self.log.success(format!(
                    "Started '{}' (PID {}){args_note} · {timer_note}.",
                    session.game_name, session.pid
                ));

                if let Some(handle) = self.timer_wakeup.take() {
                    handle.abort();
                }
                if let Some(dur) = session.target_duration {
                    let repaint_ctx = ctx.clone();
                    self.timer_wakeup = Some(self.runtime.spawn(async move {
                        tokio::time::sleep(dur + Duration::from_millis(50)).await;
                        repaint_ctx.request_repaint();
                    }));
                }

                self.config.record_recent(&game.id);
                self.save_config();
                if self.active_tab == BrowserTab::Recent {
                    self.rebuild_filter();
                }
                self.active_session = Some(session);
            }
            Err(err) => {
                let msg = format!("Failed to start '{}': {err}", game.name);
                self.log.error(msg.clone());
                self.banner = Some(StatusBanner {
                    level: LogLevel::Error,
                    message: msg,
                });
            }
        }
    }

    fn stop_active_session(&mut self, level: LogLevel, summary: &str) {
        if let Some(handle) = self.timer_wakeup.take() {
            handle.abort();
        }
        let Some(session) = self.active_session.take() else {
            return;
        };
        let pid = session.pid;
        let report = session.stop(
            self.config.cleanup_files_on_stop,
            self.config.cleanup_empty_dirs,
        );
        self.log.push(level, summary.to_string());
        self.log_cleanup_report(pid, &report);

        if level == LogLevel::Success || level == LogLevel::Warn {
            self.banner = Some(StatusBanner {
                level,
                message: summary.to_string(),
            });
        }
    }

    fn log_cleanup_report(&mut self, pid: u32, report: &CleanupReport) {
        if !self.config.cleanup_files_on_stop {
            self.log.info(format!(
                "Stopped PID {pid}; automatic file cleanup is disabled."
            ));
            return;
        }
        if !report.removed_files.is_empty() || !report.removed_dirs.is_empty() {
            self.log.info(format!(
                "Cleaned up {} file(s) and {} empty folder(s).",
                report.removed_files.len(),
                report.removed_dirs.len()
            ));
        }
        for warning in &report.warnings {
            self.log.warn(warning.clone());
        }
    }

    fn render_header(&mut self, ctx: &Context) {
        TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .fill(theme::BG_SIDEBAR)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let dot_color = if self.active_session.is_some() {
                        theme::SUCCESS
                    } else {
                        theme::ACCENT
                    };
                    theme::draw_dot(ui, dot_color, 5.5);
                    ui.label(
                        RichText::new("QuestRunner")
                            .size(17.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(10.0);

                    if self.is_refreshing {
                        ui.spinner();
                        ui.label(
                            RichText::new("Refreshing catalog...")
                                .size(12.5)
                                .color(theme::TEXT_MUTED),
                        );
                    } else {
                        let status = match self.last_updated {
                            Some(ts) => {
                                let local: DateTime<Local> = ts.into();
                                format!(
                                    "{} games cached · Updated {}",
                                    format_count(self.cached_apps.len()),
                                    local.format("%Y-%m-%d %H:%M")
                                )
                            }
                            None => "No catalog cached".to_string(),
                        };
                        ui.label(RichText::new(status).size(12.5).color(theme::TEXT_MUTED));
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let settings_btn = Button::new("Settings")
                            .fill(if self.show_settings {
                                theme::ACCENT
                            } else {
                                Color32::from_rgb(35, 40, 54)
                            });
                        if ui.add(settings_btn).clicked() {
                            self.show_settings = !self.show_settings;
                            if self.show_settings {
                                self.detected_stub =
                                    locate_stub_binary().map_err(|e| e.to_string());
                            }
                        }

                        if ui
                            .add_enabled(!self.is_refreshing, Button::new("Refresh Catalog"))
                            .clicked()
                        {
                            self.log
                                .info("Refreshing catalog from Discord public API...");
                            self.start_catalog_refresh(ctx);
                        }
                    });
                });
            });
    }

    fn render_browser(&mut self, ctx: &Context) {
        SidePanel::left("game_browser")
            .default_width(310.0)
            .min_width(240.0)
            .max_width(480.0)
            .frame(
                Frame::new()
                    .fill(theme::BG_SIDEBAR)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                let mut filter_changed = false;

                ui.horizontal(|ui| {
                    let available = (ui.available_width()
                        - if self.search_query.is_empty() { 0.0 } else { 30.0 })
                    .max(80.0);
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.search_query)
                            .desired_width(available)
                            .hint_text("Search name, alias, ID, or exe..."),
                    );
                    if resp.changed() {
                        filter_changed = true;
                    }
                    if !self.search_query.is_empty()
                        && ui.add_sized([24.0, 26.0], Button::new("×")).clicked()
                    {
                        self.search_query.clear();
                        filter_changed = true;
                    }
                });

                ui.add_space(4.0);

                ui.columns(4, |cols| {
                    let tabs = [
                        (BrowserTab::All, "All"),
                        (BrowserTab::Favorites, "Favorites"),
                        (BrowserTab::Recent, "Recent"),
                        (BrowserTab::Custom, "Custom"),
                    ];
                    for (col, (tab, label)) in cols.iter_mut().zip(tabs) {
                        let selected = self.active_tab == tab;
                        let btn = Button::new(
                            RichText::new(label).size(12.0).color(if selected {
                                Color32::WHITE
                            } else {
                                theme::TEXT_MUTED
                            }),
                        )
                        .fill(if selected {
                            theme::ACCENT
                        } else {
                            theme::BG_INSET
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if selected {
                                theme::ACCENT
                            } else {
                                theme::BORDER
                            },
                        ))
                        .min_size(Vec2::new(col.available_width(), 26.0));
                        if col.add(btn).clicked() && !selected {
                            self.active_tab = tab;
                            filter_changed = true;
                        }
                    }
                });

                if filter_changed {
                    self.rebuild_filter();
                }

                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let count_text = format!("{} shown", format_count(self.filtered_indices.len()));
                    ui.label(RichText::new(count_text).size(11.5).color(theme::TEXT_MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let os_tag = if self.config.show_all_os {
                            "all OS".to_string()
                        } else {
                            host_discord_os().to_string()
                        };
                        ui.label(RichText::new(os_tag).size(11.5).color(theme::TEXT_MUTED));
                    });
                });

                ui.add_space(4.0);

                let footer_height = 38.0;
                let list_height = (ui.available_height() - footer_height).max(80.0);
                let mut clicked_id: Option<String> = None;
                let running_id = self.active_session.as_ref().map(|s| s.game_id.as_str());

                Frame::new()
                    .fill(theme::BG_INSET)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_height(list_height - 10.0);
                        ui.set_width(ui.available_width());

                        if self.filtered_indices.is_empty() {
                            ui.centered_and_justified(|ui| {
                                let msg = if self.is_refreshing && self.cached_apps.is_empty() {
                                    "Downloading catalog..."
                                } else {
                                    "No matching games."
                                };
                                ui.label(RichText::new(msg).color(theme::TEXT_MUTED));
                            });
                        } else {
                            let row_height = 30.0;
                            let total = self.filtered_indices.len();
                            ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show_rows(ui, row_height, total, |ui, range| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    for row in range {
                                        let Some(entry) = self.index.get(self.filtered_indices[row])
                                        else {
                                            continue;
                                        };
                                        let is_selected =
                                            self.selected_game_id.as_deref() == Some(entry.id.as_str());
                                        let is_running = running_id == Some(entry.id.as_str());
                                        let is_fav = self.config.is_favorite(&entry.id);

                                        let desired = Vec2::new(ui.available_width(), row_height - 2.0);
                                        let (rect, response) =
                                            ui.allocate_exact_size(desired, Sense::click());

                                        if response.clicked() {
                                            clicked_id = Some(entry.id.clone());
                                        }

                                        let bg = if is_selected {
                                            theme::BG_SELECTED
                                        } else if response.hovered() {
                                            theme::BG_HOVER
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        ui.painter()
                                            .rect_filled(rect, CornerRadius::same(5), bg);

                                        let inner = rect.shrink2(Vec2::new(8.0, 2.0));
                                        let mut child_ui = ui.new_child(
                                            egui::UiBuilder::new()
                                                .max_rect(inner)
                                                .layout(Layout::left_to_right(Align::Center)),
                                        );
                                        child_ui.spacing_mut().item_spacing.x = 6.0;

                                        if is_running {
                                            theme::draw_dot(&mut child_ui, theme::SUCCESS, 3.5);
                                        }

                                        let right_reserve =
                                            if is_fav { 18.0 } else { 0.0 }
                                                + if entry.is_custom { 46.0 } else { 0.0 };
                                        let name_width =
                                            (child_ui.available_width() - right_reserve).max(40.0);
                                        child_ui.allocate_ui_with_layout(
                                            Vec2::new(name_width, inner.height()),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(&entry.name)
                                                            .size(13.0)
                                                            .color(if is_selected {
                                                                Color32::WHITE
                                                            } else {
                                                                theme::TEXT_PRIMARY
                                                            }),
                                                    )
                                                    .truncate()
                                                    .selectable(false),
                                                );
                                            },
                                        );

                                        child_ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if is_fav {
                                                    ui.add(
                                                        Label::new(
                                                            RichText::new("★")
                                                                .size(12.0)
                                                                .color(theme::STAR_GOLD),
                                                        )
                                                        .selectable(false),
                                                    );
                                                }
                                                if entry.is_custom {
                                                    ui.add(
                                                        Label::new(
                                                            RichText::new("CUSTOM")
                                                                .size(9.5)
                                                                .color(theme::ACCENT),
                                                        )
                                                        .selectable(false),
                                                    );
                                                }
                                            },
                                        );
                                    }
                                });
                        }
                    });

                if let Some(id) = clicked_id {
                    self.select_game(id);
                }

                ui.add_space(6.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 30.0],
                        Button::new(RichText::new("+ Add Custom Game").strong()),
                    )
                    .clicked()
                {
                    self.custom_form.reset_and_open();
                }
            });
    }

    fn render_activity_log(&mut self, ctx: &Context) {
        let mut panel = TopBottomPanel::bottom("activity_log").frame(
            Frame::new()
                .fill(theme::BG_SIDEBAR)
                .stroke(Stroke::new(1.0_f32, theme::BORDER))
                .inner_margin(Margin::symmetric(14, 8)),
        );
        if self.show_log {
            panel = panel.resizable(true).default_height(145.0).min_height(90.0).max_height(320.0);
        }

        panel.show(ctx, |ui| {
            ui.horizontal(|ui| {
                let arrow = if self.show_log { "v" } else { ">" };
                let label = format!("{arrow} Activity Log ({})", self.log.len());
                if ui
                    .add(
                        Button::new(RichText::new(label).size(12.5).strong())
                            .frame(false),
                    )
                    .clicked()
                {
                    self.show_log = !self.show_log;
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.show_log
                        && self.log.len() > 0
                        && ui
                            .add(Button::new(RichText::new("Clear").size(11.5)).frame(false))
                            .clicked()
                    {
                        self.log.clear();
                    }
                });
            });

            if self.show_log {
                ui.add_space(4.0);
                theme::inset_frame().show(ui, |ui| {
                    ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if self.log.entries().is_empty() {
                                ui.label(
                                    RichText::new("No events yet.")
                                        .size(11.5)
                                        .color(theme::TEXT_MUTED),
                                );
                            }
                            for entry in self.log.entries() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(
                                        RichText::new(&entry.timestamp)
                                            .monospace()
                                            .size(11.0)
                                            .color(theme::TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(entry.level.label())
                                            .monospace()
                                            .size(11.0)
                                            .strong()
                                            .color(entry.level.color()),
                                    );
                                    ui.label(
                                        RichText::new(&entry.message)
                                            .monospace()
                                            .size(11.0)
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                });
                            }
                        });
                });
            }
        });
    }

    fn render_main_panel(&mut self, ctx: &Context) {
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BG_BASE)
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;

                        self.render_banner(ui);

                        if self.show_settings {
                            self.render_settings_card(ui);
                        }

                        self.render_active_session_card(ui);
                        self.render_selected_game_card(ctx, ui);
                        self.render_timer_card(ui);
                        self.render_action_button(ctx, ui);
                    });
            });
    }

    fn render_banner(&mut self, ui: &mut egui::Ui) {
        let mut dismiss = false;
        if let Some(banner) = &self.banner {
            theme::banner_frame(banner.level.color()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::draw_dot(ui, banner.level.color(), 4.5);
                    ui.label(RichText::new(&banner.message).size(13.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::new("×").frame(false)).clicked() {
                            dismiss = true;
                        }
                    });
                });
            });
        }
        if dismiss {
            self.banner = None;
        }
    }

    fn render_settings_card(&mut self, ui: &mut egui::Ui) {
        let locked = self.active_session.is_some();
        theme::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Settings").size(14.5).strong());
                if locked {
                    ui.label(
                        RichText::new("(stop active session to change spoof root)")
                            .size(11.5)
                            .color(theme::TEXT_MUTED),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new("Close").frame(false)).clicked() {
                        self.show_settings = false;
                    }
                });
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new("Spoof Root Directory")
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 90.0).max(160.0);
                let resp = ui.add_enabled(
                    !locked,
                    TextEdit::singleline(&mut self.spoof_root_input).desired_width(width),
                );
                if resp.changed() {
                    self.config.spoof_root = PathBuf::from(self.spoof_root_input.trim());
                    self.config_dirty = true;
                }
                if ui
                    .add_enabled(!locked, Button::new("Browse..."))
                    .clicked()
                {
                    let mut dialog = rfd::FileDialog::new();
                    if self.config.spoof_root.is_dir() {
                        dialog = dialog.set_directory(&self.config.spoof_root);
                    }
                    if let Some(folder) = dialog.pick_folder() {
                        self.spoof_root_input = folder.display().to_string();
                        self.config.spoof_root = folder;
                        self.save_config();
                        self.log.info(format!(
                            "Updated spoof root directory to '{}'.",
                            self.config.spoof_root.display()
                        ));
                    }
                }
            });

            ui.add_space(4.0);
            let mut filter_dirty = false;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(
                        &mut self.config.cleanup_files_on_stop,
                        "Remove staged stub files on stop/exit",
                    )
                    .changed()
                {
                    self.config_dirty = true;
                }
                if ui
                    .add_enabled(
                        self.config.cleanup_files_on_stop,
                        egui::Checkbox::new(
                            &mut self.config.cleanup_empty_dirs,
                            "Remove empty created folders",
                        ),
                    )
                    .changed()
                {
                    self.config_dirty = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut self.config.show_launchers, "Show launchers")
                    .changed()
                {
                    self.config_dirty = true;
                    filter_dirty = true;
                }
                if ui
                    .checkbox(&mut self.config.show_all_os, "Show all OS entries")
                    .changed()
                {
                    self.config_dirty = true;
                    filter_dirty = true;
                }
            });
            if filter_dirty {
                self.rebuild_filter();
            }

            if cfg!(target_os = "windows") {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Stub Window Mode:")
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                    ui.add_enabled_ui(!locked, |ui| {
                        ComboBox::from_id_salt("stub_window_mode")
                            .selected_text(self.config.stub_window_mode.label())
                            .show_ui(ui, |ui| {
                                for mode in [
                                    StubWindowMode::Visible,
                                    StubWindowMode::Minimized,
                                    StubWindowMode::Hidden,
                                ] {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.stub_window_mode,
                                            mode,
                                            mode.label(),
                                        )
                                        .changed()
                                    {
                                        self.config_dirty = true;
                                    }
                                }
                            });
                    });
                    ui.label(
                        RichText::new("(Discord on Windows expects a real window)")
                            .size(11.0)
                            .color(theme::TEXT_MUTED),
                    );
                });
            }

            ui.add_space(2.0);
            match &self.detected_stub {
                Ok(path) => {
                    ui.label(
                        RichText::new(format!("Stub binary: {}", path.display()))
                            .size(11.5)
                            .monospace()
                            .color(theme::TEXT_MUTED),
                    );
                }
                Err(err) => {
                    ui.label(
                        RichText::new(err)
                            .size(11.5)
                            .color(theme::WARNING),
                    );
                }
            }
        });
    }

    fn render_active_session_card(&mut self, ui: &mut egui::Ui) {
        let Some(session) = &self.active_session else {
            theme::card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::draw_dot(ui, theme::TEXT_MUTED, 4.5);
                    ui.label(
                        RichText::new("Idle")
                            .size(13.5)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("No dummy process is currently running.")
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                    );
                });
            });
            return;
        };

        let frame = Frame::new()
            .fill(Color32::from_rgb(24, 34, 32))
            .stroke(Stroke::new(1.0_f32, theme::SUCCESS.gamma_multiply(0.75)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(14));

        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::draw_dot(ui, theme::SUCCESS, 5.0);
                ui.label(
                    RichText::new(format!("Active Session · {}", session.game_name))
                        .size(14.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("PID {}", session.pid))
                            .monospace()
                            .size(12.5)
                            .color(theme::SUCCESS),
                    );
                });
            });

            ui.add_space(6.0);
            let elapsed = session.elapsed();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Elapsed: {}", format_duration(elapsed)))
                        .monospace()
                        .size(13.5)
                        .strong(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| match (
                    session.target_duration,
                    session.remaining(),
                ) {
                    (Some(target), Some(remaining)) => {
                        let eta = session.started_at_utc
                            + chrono::Duration::from_std(target).unwrap_or_default();
                        let eta_local: DateTime<Local> = eta.into();
                        ui.label(
                            RichText::new(format!(
                                "Target: {} ({} left · stops ~{})",
                                format_duration(target),
                                format_duration(remaining),
                                eta_local.format("%H:%M:%S")
                            ))
                            .monospace()
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                        );
                    }
                    _ => {
                        ui.label(
                            RichText::new("Target: Manual stop")
                                .monospace()
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    }
                });
            });

            if let Some(progress) = session.progress() {
                ui.add(
                    ProgressBar::new(progress)
                        .desired_height(8.0)
                        .corner_radius(CornerRadius::same(4))
                        .fill(theme::SUCCESS)
                        .animate(true),
                );
            } else {
                ui.add(
                    ProgressBar::new(1.0)
                        .desired_height(6.0)
                        .corner_radius(CornerRadius::same(3))
                        .fill(theme::SUCCESS.gamma_multiply(0.55))
                        .animate(true),
                );
            }

            ui.add_space(4.0);
            theme::inset_frame().show(ui, |ui| {
                ui.label(
                    RichText::new(session.staged_path().display().to_string())
                        .monospace()
                        .size(11.5)
                        .color(theme::TEXT_PRIMARY),
                );
                if !session.arguments.is_empty() {
                    ui.label(
                        RichText::new(format!("Args: {}", session.arguments.join(" ")))
                            .monospace()
                            .size(11.0)
                            .color(theme::TEXT_MUTED),
                    );
                }
            });
            ui.label(
                RichText::new(
                    "Check Discord → Settings → Registered Games to confirm detection (~5–15s).",
                )
                .size(11.0)
                .color(theme::TEXT_MUTED),
            );
        });
    }

    fn render_selected_game_card(&mut self, ctx: &Context, ui: &mut egui::Ui) {
        let selected = self
            .selected_game_id
            .as_deref()
            .and_then(|id| self.index.get_by_id(id))
            .cloned();

        let Some(game) = selected else {
            theme::card_frame().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new("Select a game from the left panel")
                            .size(15.0)
                            .strong(),
                    );
                    ui.label(
                        RichText::new(
                            "Choose any Discord-detectable title or add a custom executable entry.",
                        )
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                    );
                    ui.add_space(18.0);
                });
            });
            return;
        };

        let host_os = host_discord_os();
        let matching: Vec<ExecutableEntry> = game
            .matching_executables(host_os, self.config.show_all_os, self.config.show_launchers)
            .into_iter()
            .cloned()
            .collect();
        if self.selected_exe_index >= matching.len() {
            self.selected_exe_index = 0;
        }
        let locked = self.active_session.is_some();
        let is_fav = self.config.is_favorite(&game.id);
        let mut delete_custom = false;

        theme::card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&game.name).size(19.0).strong());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("App ID: {}", game.id))
                                .monospace()
                                .size(11.5)
                                .color(theme::TEXT_MUTED),
                        );
                        if ui
                            .add(Button::new(RichText::new("Copy").size(10.5)).frame(false))
                            .clicked()
                        {
                            ctx.copy_text(game.id.clone());
                        }
                        if game.is_custom {
                            ui.label(
                                RichText::new("· Custom Entry")
                                    .size(11.5)
                                    .color(theme::ACCENT),
                            );
                        }
                    });
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if game.is_custom {
                        let running_this = self
                            .active_session
                            .as_ref()
                            .is_some_and(|s| s.game_id == game.id);
                        if ui
                            .add_enabled(
                                !running_this,
                                Button::new(RichText::new("Delete").color(theme::DANGER)),
                            )
                            .clicked()
                        {
                            delete_custom = true;
                        }
                    }

                    let star_label = if is_fav { "★ Favorited" } else { "☆ Favorite" };
                    let star_color = if is_fav {
                        theme::STAR_GOLD
                    } else {
                        theme::TEXT_PRIMARY
                    };
                    if ui
                        .add(Button::new(RichText::new(star_label).color(star_color)))
                        .clicked()
                    {
                        self.config.toggle_favorite(&game.id);
                        self.save_config();
                        if self.active_tab == BrowserTab::Favorites {
                            self.rebuild_filter();
                        }
                    }
                });
            });

            if !game.aliases.is_empty() {
                ui.label(
                    RichText::new(format!("Aliases: {}", game.aliases.join(", ")))
                        .size(11.5)
                        .color(theme::TEXT_MUTED),
                );
            }

            ui.separator();

            if matching.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "No executable entries match the current filters (OS: {host_os}). Enable 'Show launchers' or 'Show all OS entries' in Settings to inspect others."
                    ))
                    .size(12.5)
                    .color(theme::WARNING),
                );
                return;
            }

            ui.label(
                RichText::new("Executable Target")
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
            let current_exe = &matching[self.selected_exe_index];
            let format_exe_label = |exe: &ExecutableEntry| -> String {
                let mut tags = Vec::new();
                if self.config.show_all_os || !exe.os.eq_ignore_ascii_case(host_os) {
                    tags.push(exe.os.as_str());
                }
                if exe.is_launcher {
                    tags.push("launcher");
                }
                if tags.is_empty() {
                    exe.name.clone()
                } else {
                    format!("{}  [{}]", exe.name, tags.join(", "))
                }
            };

            ui.add_enabled_ui(!locked, |ui| {
                ComboBox::from_id_salt("executable_selector")
                    .width(ui.available_width())
                    .selected_text(format_exe_label(current_exe))
                    .show_ui(ui, |ui| {
                        for (idx, exe) in matching.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.selected_exe_index,
                                idx,
                                format_exe_label(exe),
                            );
                        }
                    });
            });

            let current_exe = &matching[self.selected_exe_index];
            if !current_exe.os.eq_ignore_ascii_case(host_os) {
                ui.label(
                    RichText::new(format!(
                        "This entry targets '{}', which differs from the host OS ('{host_os}') and cannot be launched here.",
                        current_exe.os
                    ))
                    .size(12.0)
                    .color(theme::WARNING),
                );
            }

            ui.add_space(4.0);
            ui.label(
                RichText::new("Staged Executable Path Preview")
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
            theme::inset_frame().show(ui, |ui| {
                match resolve_staged_path(
                    &self.config.spoof_root,
                    &game.name,
                    &game.id,
                    &current_exe.name,
                ) {
                    Ok(path) => {
                        ui.label(
                            RichText::new(path.display().to_string())
                                .monospace()
                                .size(12.0)
                                .color(theme::TEXT_PRIMARY),
                        );
                    }
                    Err(err) => {
                        ui.label(RichText::new(err.to_string()).size(12.0).color(theme::DANGER));
                    }
                }
                if let Some(args) = current_exe.arguments.as_deref().filter(|s| !s.trim().is_empty()) {
                    ui.label(
                        RichText::new(format!("Arguments: {args}"))
                            .monospace()
                            .size(11.5)
                            .color(theme::TEXT_MUTED),
                    );
                }
            });

            ui.add_space(6.0);
            ui.add_enabled_ui(!locked, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .checkbox(
                            &mut self.config.write_steam_appid,
                            "Write placeholder steam_appid.txt in game folder",
                        )
                        .changed()
                    {
                        self.config_dirty = true;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("Steam AppID:").size(12.0).color(theme::TEXT_MUTED));
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.steam_appid_input)
                            .desired_width(110.0)
                            .hint_text("e.g. 480"),
                    );
                    if resp.changed() {
                        let trimmed = self.steam_appid_input.trim();
                        if trimmed.is_empty() {
                            self.config.steam_appids.remove(&game.id);
                        } else {
                            self.config
                                .steam_appids
                                .insert(game.id.clone(), trimmed.to_string());
                        }
                        self.config_dirty = true;
                    }
                    for sku in &game.steam_skus {
                        if self.steam_appid_input.trim() != sku
                            && ui
                                .add(Button::new(RichText::new(format!("Use {sku}")).size(11.0)))
                                .clicked()
                        {
                            self.steam_appid_input = sku.clone();
                            self.config.steam_appids.insert(game.id.clone(), sku.clone());
                            self.config_dirty = true;
                        }
                    }
                });
            });
            let trimmed_id = self.steam_appid_input.trim();
            if self.config.write_steam_appid
                && !trimmed_id.is_empty()
                && !trimmed_id.chars().all(|c| c.is_ascii_digit())
            {
                ui.label(
                    RichText::new("Steam AppID must contain digits only.")
                        .size(11.5)
                        .color(theme::DANGER),
                );
            }
        });

        if delete_custom {
            self.config.remove_custom_game(&game.id);
            self.save_config();
            self.selected_game_id = None;
            self.rebuild_index();
            self.log
                .info(format!("Removed custom game '{}'.", game.name));
        }
    }

    fn render_timer_card(&mut self, ui: &mut egui::Ui) {
        let locked = self.active_session.is_some();

        theme::card_frame().show(ui, |ui| {
            ui.label(RichText::new("Session Timer").size(14.5).strong());
            ui.add_space(4.0);

            ui.add_enabled_ui(!locked, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let modes = [
                        (TimerMode::QuestPreset, "Quest Preset (15m + jitter)"),
                        (TimerMode::Custom, "Custom + Jitter"),
                        (TimerMode::Indefinite, "Run Until Stopped"),
                    ];
                    for (mode, label) in modes {
                        if ui
                            .radio_value(&mut self.config.timer.mode, mode, label)
                            .changed()
                        {
                            self.config_dirty = true;
                        }
                    }
                });

                ui.add_space(4.0);
                match self.config.timer.mode {
                    TimerMode::QuestPreset => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Base: {QUEST_BASE_MINUTES} min"))
                                    .color(theme::TEXT_MUTED),
                            );
                            ui.add_space(8.0);
                            ui.label("Jitter min:");
                            if ui
                                .add(
                                    DragValue::new(&mut self.config.timer.quest_jitter_min_minutes)
                                        .range(0..=180)
                                        .suffix(" m"),
                                )
                                .changed()
                            {
                                if self.config.timer.quest_jitter_min_minutes
                                    > self.config.timer.quest_jitter_max_minutes
                                {
                                    self.config.timer.quest_jitter_max_minutes =
                                        self.config.timer.quest_jitter_min_minutes;
                                }
                                self.config_dirty = true;
                            }
                            ui.label("max:");
                            if ui
                                .add(
                                    DragValue::new(&mut self.config.timer.quest_jitter_max_minutes)
                                        .range(0..=180)
                                        .suffix(" m"),
                                )
                                .changed()
                            {
                                if self.config.timer.quest_jitter_max_minutes
                                    < self.config.timer.quest_jitter_min_minutes
                                {
                                    self.config.timer.quest_jitter_min_minutes =
                                        self.config.timer.quest_jitter_max_minutes;
                                }
                                self.config_dirty = true;
                            }
                        });
                    }
                    TimerMode::Custom => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Base:");
                            if ui
                                .add(
                                    DragValue::new(&mut self.config.timer.custom_base_minutes)
                                        .range(1..=1440)
                                        .suffix(" m"),
                                )
                                .changed()
                            {
                                self.config_dirty = true;
                            }
                            ui.add_space(8.0);
                            ui.label("Jitter min:");
                            if ui
                                .add(
                                    DragValue::new(
                                        &mut self.config.timer.custom_jitter_min_minutes,
                                    )
                                    .range(0..=180)
                                    .suffix(" m"),
                                )
                                .changed()
                            {
                                if self.config.timer.custom_jitter_min_minutes
                                    > self.config.timer.custom_jitter_max_minutes
                                {
                                    self.config.timer.custom_jitter_max_minutes =
                                        self.config.timer.custom_jitter_min_minutes;
                                }
                                self.config_dirty = true;
                            }
                            ui.label("max:");
                            if ui
                                .add(
                                    DragValue::new(
                                        &mut self.config.timer.custom_jitter_max_minutes,
                                    )
                                    .range(0..=180)
                                    .suffix(" m"),
                                )
                                .changed()
                            {
                                if self.config.timer.custom_jitter_max_minutes
                                    < self.config.timer.custom_jitter_min_minutes
                                {
                                    self.config.timer.custom_jitter_min_minutes =
                                        self.config.timer.custom_jitter_max_minutes;
                                }
                                self.config_dirty = true;
                            }
                        });
                    }
                    TimerMode::Indefinite => {
                        ui.label(
                            RichText::new(
                                "The dummy process runs until you click Stop & Clean Up or close QuestRunner.",
                            )
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                        );
                    }
                }
            });

            if let Some((min_m, max_m)) = self.config.timer.minute_bounds() {
                let summary = if min_m == max_m {
                    format!("Stops after exactly {min_m} minutes.")
                } else {
                    format!("Stops after a fresh random duration between {min_m} and {max_m} minutes.")
                };
                ui.label(RichText::new(summary).size(11.5).color(theme::TEXT_MUTED));
            }
        });
    }

    fn render_action_button(&mut self, ctx: &Context, ui: &mut egui::Ui) {
        if self.active_session.is_some() {
            let label = if self.config.cleanup_files_on_stop {
                "Stop & Clean Up"
            } else {
                "Stop Emulation"
            };
            let btn = Button::new(RichText::new(label).size(15.0).strong().color(Color32::WHITE))
                .fill(theme::DANGER)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(ui.available_width(), 42.0));
            if ui.add(btn).clicked() {
                let name = self
                    .active_session
                    .as_ref()
                    .map(|s| s.game_name.clone())
                    .unwrap_or_default();
                let elapsed = self
                    .active_session
                    .as_ref()
                    .map(|s| format_duration(s.elapsed()))
                    .unwrap_or_default();
                self.stop_active_session(
                    LogLevel::Info,
                    &format!("Stopped '{name}' manually after {elapsed}."),
                );
                self.banner = None;
            }
            return;
        }

        let launch_target = self
            .selected_game_id
            .as_deref()
            .and_then(|id| self.index.get_by_id(id))
            .and_then(|game| {
                let matching = game.matching_executables(
                    host_discord_os(),
                    self.config.show_all_os,
                    self.config.show_launchers,
                );
                let idx = if self.selected_exe_index < matching.len() {
                    self.selected_exe_index
                } else {
                    0
                };
                let exe = matching.get(idx).copied()?.clone();
                let os_ok = exe.os.eq_ignore_ascii_case(host_discord_os());
                let path_ok = resolve_staged_path(
                    &self.config.spoof_root,
                    &game.name,
                    &game.id,
                    &exe.name,
                )
                .is_ok();
                let appid_ok = !self.config.write_steam_appid
                    || self.steam_appid_input.trim().is_empty()
                    || self
                        .steam_appid_input
                        .trim()
                        .chars()
                        .all(|c| c.is_ascii_digit());
                (os_ok && path_ok && appid_ok).then(|| (game.id.clone(), exe))
            });

        let can_start = launch_target.is_some();
        let btn = Button::new(
            RichText::new("Start Emulation")
                .size(15.0)
                .strong()
                .color(if can_start {
                    Color32::WHITE
                } else {
                    theme::TEXT_MUTED
                }),
        )
        .fill(if can_start {
            theme::ACCENT
        } else {
            Color32::from_rgb(38, 42, 56)
        })
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(ui.available_width(), 42.0));

        if ui.add_enabled(can_start, btn).clicked() {
            if let Some((game_id, exe)) = launch_target {
                self.start_emulation(ctx, &game_id, &exe);
            }
        }
    }

    fn render_custom_game_modal(&mut self, ctx: &Context) {
        if !self.custom_form.open {
            return;
        }

        let mut open = true;
        let mut submitted = false;

        Window::new("Add Custom Game")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(460.0, 0.0))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;

                ui.label(RichText::new("Game Name *").size(12.0).color(theme::TEXT_MUTED));
                ui.add(
                    TextEdit::singleline(&mut self.custom_form.name)
                        .desired_width(f32::INFINITY)
                        .hint_text("e.g. My New Game"),
                );

                ui.label(
                    RichText::new("Relative Executable Path *")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
                ui.add(
                    TextEdit::singleline(&mut self.custom_form.executable_path)
                        .desired_width(f32::INFINITY)
                        .hint_text("MyGame/Binaries/Win64/Game-Win64-Shipping.exe"),
                );

                if !self.custom_form.executable_path.trim().is_empty() {
                    let preview_name = if self.custom_form.name.trim().is_empty() {
                        "CustomGame"
                    } else {
                        self.custom_form.name.trim()
                    };
                    match resolve_staged_path(
                        &self.config.spoof_root,
                        preview_name,
                        "custom",
                        &self.custom_form.executable_path,
                    ) {
                        Ok(path) => {
                            ui.label(
                                RichText::new(format!("Preview: {}", path.display()))
                                    .monospace()
                                    .size(11.0)
                                    .color(theme::TEXT_MUTED),
                            );
                        }
                        Err(err) => {
                            ui.label(RichText::new(err.to_string()).size(11.0).color(theme::DANGER));
                        }
                    }
                }

                ui.label(
                    RichText::new("CLI Arguments (optional)")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
                ui.add(
                    TextEdit::singleline(&mut self.custom_form.arguments)
                        .desired_width(f32::INFINITY)
                        .hint_text("e.g. -dx12 -windowed"),
                );

                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Steam AppID (optional)")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                        ui.add(
                            TextEdit::singleline(&mut self.custom_form.steam_appid)
                                .desired_width(180.0)
                                .hint_text("e.g. 480"),
                        );
                    });
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Target OS").size(12.0).color(theme::TEXT_MUTED));
                        ComboBox::from_id_salt("custom_game_os")
                            .selected_text(&self.custom_form.os)
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for os in ["win32", "linux", "darwin"] {
                                    ui.selectable_value(
                                        &mut self.custom_form.os,
                                        os.to_string(),
                                        os,
                                    );
                                }
                            });
                    });
                });

                if let Some(err) = &self.custom_form.error {
                    ui.label(RichText::new(err).size(12.0).color(theme::DANGER));
                }

                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            Button::new(RichText::new("Save Game").color(Color32::WHITE))
                                .fill(theme::ACCENT)
                                .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        submitted = true;
                    }
                    if ui.button("Cancel").clicked() {
                        self.custom_form.open = false;
                    }
                });
            });

        if !open {
            self.custom_form.open = false;
        }

        if submitted {
            let name = self.custom_form.name.trim().to_string();
            let raw_path = self.custom_form.executable_path.trim().to_string();
            let appid = self.custom_form.steam_appid.trim().to_string();

            if name.is_empty() {
                self.custom_form.error = Some("Game name is required.".to_string());
                return;
            }
            if let Err(err) = sanitize_executable_segments(&raw_path) {
                self.custom_form.error = Some(err.to_string());
                return;
            }
            if !appid.is_empty() && !appid.chars().all(|c| c.is_ascii_digit()) {
                self.custom_form.error = Some("Steam AppID must contain digits only.".to_string());
                return;
            }

            let id = self.config.next_custom_id();
            let normalized_path = sanitize_executable_segments(&raw_path)
                .map(|segs| segs.join("/"))
                .unwrap_or(raw_path);
            let arguments = {
                let trimmed = self.custom_form.arguments.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            };
            let steam_appid = (!appid.is_empty()).then_some(appid);

            self.config.custom_games.push(CustomGame {
                id: id.clone(),
                name: name.clone(),
                executable_path: normalized_path,
                arguments,
                steam_appid: steam_appid.clone(),
                os: self.custom_form.os.clone(),
            });
            if let Some(aid) = steam_appid {
                self.config.steam_appids.insert(id.clone(), aid);
            }
            self.save_config();
            self.rebuild_index();
            self.select_game(id);
            self.custom_form.open = false;
            self.log.success(format!("Added custom game '{name}'."));
        }
    }
}

impl eframe::App for QuestRunnerApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_background_events(ctx);

        self.render_header(ctx);
        self.render_browser(ctx);
        self.render_activity_log(ctx);
        self.render_main_panel(ctx);
        self.render_custom_game_modal(ctx);

        self.flush_config_if_dirty(ctx);

        if self.active_session.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if self.is_refreshing {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.active_session.is_some() {
            self.stop_active_session(LogLevel::Info, "Shutting down active session on exit.");
        }
        if self.config_dirty {
            self.save_config();
        }
    }
}

impl Drop for QuestRunnerApp {
    fn drop(&mut self) {
        if let Some(handle) = self.timer_wakeup.take() {
            handle.abort();
        }
        if let Some(session) = self.active_session.take() {
            let _ = session.stop(
                self.config.cleanup_files_on_stop,
                self.config.cleanup_empty_dirs,
            );
        }
    }
}

fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
