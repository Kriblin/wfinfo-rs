use std::{path::PathBuf, sync::mpsc, thread};

use eframe::egui;

use crate::{
    config::{CaptureMode, Config, MarketPlatform},
    database::{
        cache::{
            CacheRefreshState, CachedFileRefreshResult, DatabaseRefreshResult,
            database_cache_status, refresh_database_files_with_status, resolve_database_paths,
        },
        catalog::{Catalog, Search, load_catalog},
    },
    ui::theme::{
        self, Tone, palette,
        widgets::{self, CardStyle},
    },
};

mod catalog;
mod fields;

use catalog::{items_list, prices_list};
use fields::{
    capture_fields, detection_fields, files_fields, hotkeys_fields, logging_fields, market_fields,
};

/// A page of the settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Detection,
    Capture,
    Hotkeys,
    Market,
    Files,
    Logging,
    Database,
}

impl Section {
    const ALL: [Section; 7] = [
        Section::Detection,
        Section::Capture,
        Section::Hotkeys,
        Section::Market,
        Section::Files,
        Section::Logging,
        Section::Database,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::Detection => "Detection",
            Section::Capture => "Capture",
            Section::Hotkeys => "Hotkeys",
            Section::Market => "Market",
            Section::Files => "Files",
            Section::Logging => "Logging",
            Section::Database => "Database",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Section::Detection => "How reward screens are found and captured.",
            Section::Capture => "What is captured: the game window or the whole monitor.",
            Section::Hotkeys => "Keys that start a scan by hand.",
            Section::Market => "Which warframe.market prices are shown.",
            Section::Files => "Where prices, items and your inventory are kept.",
            Section::Logging => "What is written to the terminal.",
            Section::Database => "Prices and item data, downloaded from the internet.",
        }
    }
}

/// Which file the database browser lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogView {
    Prices,
    Items,
}

const LOG_LEVELS: [&str; 6] = ["error", "warn", "info", "debug", "trace", "off"];

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsState {
    pub game_log_file_path: String,
    pub window_name: String,
    pub hotkey: String,
    pub snapit_hotkey: String,
    pub capture_delay_ms: u64,
    pub prices_file_path: String,
    pub items_file_path: String,
    pub inventory_file_path: String,
    pub log_level: String,
    pub log_timestamps: bool,
    pub save_screenshots: bool,
    pub capture_mode: CaptureMode,
    pub market_platform: MarketPlatform,
    pub market_crossplay: bool,
    pub auto_add: bool,
    pub overlay_add_button: bool,
}

impl SettingsState {
    pub fn from_config(config: &Config) -> Self {
        Self {
            game_log_file_path: config
                .game_log_file_path
                .as_ref()
                .map_or_default(|p| p.display().to_string()),
            window_name: config.window_name.clone(),
            hotkey: config.hotkey.clone(),
            snapit_hotkey: config.snapit_hotkey.clone(),
            capture_delay_ms: config.capture_delay_ms,
            prices_file_path: config
                .prices_file_path
                .as_ref()
                .map_or_default(|p| p.display().to_string()),
            items_file_path: config
                .items_file_path
                .as_ref()
                .map_or_default(|p| p.display().to_string()),
            inventory_file_path: config
                .inventory_file_path
                .as_ref()
                .map_or_default(|p| p.display().to_string()),
            log_level: config.log_level.clone(),
            log_timestamps: config.log_timestamps,
            save_screenshots: config.save_screenshots,
            capture_mode: config.capture_mode.clone(),
            market_platform: config.market_platform,
            market_crossplay: config.market_crossplay,
            auto_add: config.auto_add,
            overlay_add_button: config.overlay_add_button,
        }
    }

    pub fn to_config(&self) -> Config {
        Config {
            game_log_file_path: Self::parse_optional_path(&self.game_log_file_path),
            window_name: self.window_name.trim().to_string(),
            hotkey: self.hotkey.trim().to_string(),
            snapit_hotkey: self.snapit_hotkey.trim().to_string(),
            capture_delay_ms: self.capture_delay_ms,
            prices_file_path: Self::parse_optional_path(&self.prices_file_path),
            items_file_path: Self::parse_optional_path(&self.items_file_path),
            inventory_file_path: Self::parse_optional_path(&self.inventory_file_path),
            log_level: self.log_level.trim().to_string(),
            log_timestamps: self.log_timestamps,
            save_screenshots: self.save_screenshots,
            capture_mode: self.capture_mode.clone(),
            market_platform: self.market_platform,
            market_crossplay: self.market_crossplay,
            auto_add: self.auto_add,
            overlay_add_button: self.overlay_add_button,
        }
    }

    fn parse_optional_path(value: &str) -> Option<PathBuf> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }
}

/// What the settings window tells a running app.
#[derive(Debug)]
pub enum SettingsEvent {
    /// These settings were saved to the config file.
    Saved(Box<Config>),
    /// The database files were downloaded again.
    DatabaseUpdated,
}

pub struct SettingsApp {
    /// The running app that applies saved settings, if the window is part of one.
    events: Option<mpsc::Sender<SettingsEvent>>,
    state: SettingsState,
    /// The settings as last loaded or saved, to tell whether there are unsaved changes.
    saved: SettingsState,
    /// The config file could not be read, so Save stays enabled to write the shown values.
    config_load_failed: bool,
    section: Section,
    status: Option<(Tone, String)>,
    /// The config file this window loads and saves.
    config_path: PathBuf,
    database_refresh_result: Option<DatabaseRefreshResult>,
    database_refresh_receiver:
        Option<mpsc::Receiver<std::result::Result<DatabaseRefreshResult, String>>>,
    database_refresh_in_progress: bool,
    /// The prices and items files for browsing, loaded when the Database section is shown.
    catalog: Option<Result<Catalog, String>>,
    catalog_receiver: Option<mpsc::Receiver<Result<Catalog, String>>>,
    catalog_view: CatalogView,
    catalog_search: String,
}

impl SettingsApp {
    pub fn new(config_path: PathBuf) -> Self {
        let (config, status) = match Config::load_from_file(&config_path) {
            Ok(config) => (config, None),
            Err(err) => {
                eprintln!("Failed to load config: {err}");
                (
                    Config::default(),
                    Some((
                        Tone::Error,
                        format!("Could not read the config: {err}. Save writes the values shown."),
                    )),
                )
            }
        };
        let state = SettingsState::from_config(&config);
        Self {
            events: None,
            saved: state.clone(),
            state,
            config_load_failed: status.is_some(),
            section: Section::Detection,
            status,
            config_path,
            database_refresh_result: database_cache_status(&config).ok(),
            database_refresh_receiver: None,
            database_refresh_in_progress: false,
            catalog: None,
            catalog_receiver: None,
            catalog_view: CatalogView::Prices,
            catalog_search: String::new(),
        }
    }

    /// Sends saved settings to the running app, which applies them.
    pub fn set_events(&mut self, events: mpsc::Sender<SettingsEvent>) {
        self.events = Some(events);
    }

    /// Shows `text` in the footer, e.g. how applying the saved settings went.
    pub fn set_status(&mut self, tone: Tone, text: String) {
        self.status = Some((tone, text));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.poll_database_refresh(ui.ctx());

        egui::Panel::left("settings-sections")
            .resizable(false)
            .exact_size(190.0)
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(10, 14)),
            )
            .show(ui, |ui| self.draw_sections(ui));

        egui::Panel::bottom("settings-footer")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| self.draw_footer(ui));

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.inner_margin(20))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(self.section.label().to_uppercase())
                                .font(theme::display(20.0))
                                .extra_letter_spacing(1.5),
                        );
                        ui.label(
                            egui::RichText::new(self.section.description()).color(palette::MUTED),
                        );
                        ui.add_space(12.0);
                        widgets::chamfer_card(ui, CardStyle::default().margin(16.0), |ui| {
                            ui.set_width((ui.available_width() - 32.0).min(560.0));
                            self.draw_section(ui);
                        });
                    });
            });
    }

    fn draw_sections(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("SETTINGS")
                .font(theme::display(16.0))
                .extra_letter_spacing(2.0),
        );
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            for section in Section::ALL {
                let selected = self.section == section;
                let text = egui::RichText::new(section.label()).color(if selected {
                    palette::GOLD
                } else {
                    palette::TEXT
                });
                let response = ui
                    .add(egui::Button::selectable(selected, text).min_size(egui::vec2(0.0, 28.0)));
                if selected {
                    let rect = response.rect;
                    ui.painter().line_segment(
                        [rect.left_top(), rect.left_bottom()],
                        egui::Stroke::new(2.0, palette::GOLD),
                    );
                }
                if response.clicked() {
                    self.section = section;
                }
            }
        });
        let path = self.config_path.display().to_string();
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&path)
                        .font(theme::mono(11.0))
                        .color(palette::MUTED),
                )
                .truncate(),
            )
            .on_hover_text(&path);
            ui.label(
                egui::RichText::new("CONFIG FILE")
                    .font(theme::display(10.0))
                    .color(palette::MUTED),
            );
        });
    }

    fn draw_footer(&mut self, ui: &mut egui::Ui) {
        let dirty = self.state != self.saved || self.config_load_failed;
        ui.horizontal(|ui| {
            let status_label = |ui: &mut egui::Ui, tone: Tone, text: &str| {
                let color = if tone == Tone::Neutral {
                    palette::MUTED
                } else {
                    tone.color()
                };
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).truncate());
            };
            if dirty {
                ui.label(egui::RichText::new("●").color(palette::AMBER));
                ui.label(egui::RichText::new("Unsaved changes").color(palette::AMBER));
                // A success message is stale once the form changes; errors and progress are not.
                if let Some((tone, text)) = &self.status
                    && *tone != Tone::Success
                {
                    ui.label(egui::RichText::new("·").color(palette::MUTED));
                    status_label(ui, *tone, text);
                }
            } else if let Some((tone, text)) = &self.status {
                status_label(ui, *tone, text);
            } else {
                ui.label(
                    egui::RichText::new(if self.events.is_some() {
                        "Changes apply when you save."
                    } else {
                        "A running WFinfo-rs needs a restart to use saved changes."
                    })
                    .color(palette::MUTED),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(dirty, widgets::primary_button("Save"))
                    .clicked()
                {
                    self.save_settings(ui.ctx());
                }
                if ui
                    .add_enabled(dirty, widgets::quiet_button("Revert"))
                    .on_hover_text("Discard the unsaved changes")
                    .clicked()
                {
                    self.state = self.saved.clone();
                    self.refresh_database_cache_status();
                }
            });
        });
    }

    fn draw_section(&mut self, ui: &mut egui::Ui) {
        match self.section {
            Section::Detection => detection_fields(ui, &mut self.state),
            Section::Capture => capture_fields(ui, &mut self.state),
            Section::Hotkeys => hotkeys_fields(ui, &mut self.state),
            Section::Market => market_fields(ui, &mut self.state),
            Section::Files => {
                if files_fields(ui, &mut self.state) {
                    self.refresh_database_cache_status();
                }
            }
            Section::Logging => logging_fields(ui, &mut self.state),
            Section::Database => self.database_section(ui),
        }
    }

    fn save_settings(&mut self, ctx: &egui::Context) {
        let config = self.state.to_config();
        self.status = Some(match config.validate() {
            Ok(()) => match config.save_to_file(&self.config_path) {
                Ok(()) => {
                    self.saved = self.state.clone();
                    self.config_load_failed = false;
                    if self.send_saved(config, ctx) {
                        (Tone::Working, "Saved. Applying…".to_string())
                    } else {
                        (
                            Tone::Success,
                            "Saved. Restart WFinfo-rs if it is running.".to_string(),
                        )
                    }
                }
                Err(err) => (Tone::Error, format!("Save failed: {err}")),
            },
            Err(err) => (Tone::Error, format!("Not saved: {err}")),
        });
    }

    /// Hands the saved settings to the running app. Returns false if there is none.
    fn send_saved(&self, config: Config, ctx: &egui::Context) -> bool {
        let Some(events) = &self.events else {
            return false;
        };
        let sent = events.send(SettingsEvent::Saved(Box::new(config))).is_ok();
        // The app applies them in the main window's pass, which may be idle.
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        sent
    }

    fn database_section(&mut self, ui: &mut egui::Ui) {
        if let Some(result) = &self.database_refresh_result {
            ui.horizontal_top(|ui| {
                let width = (ui.available_width() - 8.0) / 2.0;
                cached_file_tile(ui, "Prices", &result.prices, width);
                cached_file_tile(ui, "Items", &result.items, width);
            });
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let update_clicked = ui
                .add_enabled(
                    !self.database_refresh_in_progress,
                    widgets::primary_button("Update database"),
                )
                .clicked();
            if update_clicked {
                self.start_database_refresh(ui.ctx().clone());
            }

            if self.database_refresh_in_progress {
                ui.spinner();
                ui.label(egui::RichText::new("Downloading").color(palette::AMBER));
            }
        });

        self.catalog_browser(ui);
    }

    fn start_database_refresh(&mut self, ctx: egui::Context) {
        let config = self.state.to_config();
        let (sender, receiver) = mpsc::channel();
        self.database_refresh_receiver = Some(receiver);
        self.database_refresh_in_progress = true;
        self.status = Some((Tone::Working, "Updating the database…".to_string()));
        thread::spawn(move || {
            let result =
                refresh_database_files_with_status(&config).map_err(|err| format!("{err:#}"));
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    fn poll_database_refresh(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.database_refresh_receiver else {
            return;
        };

        match receiver.try_recv() {
            Ok(Ok(result)) => {
                let failed = [&result.prices, &result.items]
                    .iter()
                    .any(|file| file.state == CacheRefreshState::Failed);
                let tone = if failed { Tone::Error } else { Tone::Success };
                self.status = Some((tone, database_refresh_summary(&result)));
                self.database_refresh_result = Some(result);
                if !failed && let Some(events) = &self.events {
                    let _ = events.send(SettingsEvent::DatabaseUpdated);
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                self.reload_catalog();
                self.database_refresh_receiver = None;
                self.database_refresh_in_progress = false;
            }
            Ok(Err(err)) => {
                self.status = Some((Tone::Error, format!("Refresh failed: {err}")));
                self.refresh_database_cache_status();
                self.database_refresh_receiver = None;
                self.database_refresh_in_progress = false;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.status = Some((
                    Tone::Error,
                    "Refresh failed: worker stopped before reporting".to_string(),
                ));
                self.refresh_database_cache_status();
                self.database_refresh_receiver = None;
                self.database_refresh_in_progress = false;
            }
        }
    }

    fn refresh_database_cache_status(&mut self) {
        self.database_refresh_result = database_cache_status(&self.state.to_config()).ok();
        self.reload_catalog();
    }

    /// Drops the loaded catalog, so the Database section loads the files again.
    fn reload_catalog(&mut self) {
        self.catalog = None;
        self.catalog_receiver = None;
    }

    fn start_catalog_load(&mut self, ctx: egui::Context) {
        let config = self.state.to_config();
        let (sender, receiver) = mpsc::channel();
        self.catalog_receiver = Some(receiver);
        thread::spawn(move || {
            let catalog = resolve_database_paths(&config)
                .map(|(prices_path, items_path)| load_catalog(&prices_path, &items_path))
                .map_err(|err| format!("{err:#}"));
            let _ = sender.send(catalog);
            ctx.request_repaint();
        });
    }

    fn poll_catalog_load(&mut self) {
        let Some(receiver) = &self.catalog_receiver else {
            return;
        };
        match receiver.try_recv() {
            Ok(catalog) => {
                self.catalog = Some(catalog);
                self.catalog_receiver = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.catalog = Some(Err("Loading stopped before it finished".to_string()));
                self.catalog_receiver = None;
            }
        }
    }

    /// Search and list the prices or the items file.
    fn catalog_browser(&mut self, ui: &mut egui::Ui) {
        self.poll_catalog_load();
        if self.catalog.is_none() && self.catalog_receiver.is_none() {
            self.start_catalog_load(ui.ctx().clone());
        }

        ui.add_space(20.0);
        ui.horizontal(|ui| {
            widgets::segmented(
                ui,
                &mut self.catalog_view,
                &[
                    (CatalogView::Prices, "Prices"),
                    (CatalogView::Items, "Items"),
                ],
            );
            ui.add_space(8.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.catalog_search)
                    .hint_text(match self.catalog_view {
                        CatalogView::Prices => "Search prices",
                        CatalogView::Items => "Search sets and parts",
                    })
                    .desired_width(ui.available_width() - 28.0),
            );
            if !self.catalog_search.is_empty()
                && ui
                    .add(widgets::quiet_button("✕"))
                    .on_hover_text("Clear the search")
                    .clicked()
            {
                self.catalog_search.clear();
            }
        });
        ui.add_space(8.0);

        let catalog = match &self.catalog {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new("Loading").color(palette::MUTED));
                });
                return;
            }
            Some(Err(err)) => {
                widgets::banner(
                    ui,
                    Tone::Error,
                    &format!("Could not load the database: {err}"),
                );
                return;
            }
            Some(Ok(catalog)) => catalog,
        };
        let search = Search::new(&self.catalog_search);
        match self.catalog_view {
            CatalogView::Prices => prices_list(ui, catalog, &search),
            CatalogView::Items => items_list(ui, catalog, &search),
        }
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.ui(ui);
    }
}

/// The state of one downloaded database file.
fn cached_file_tile(ui: &mut egui::Ui, label: &str, result: &CachedFileRefreshResult, width: f32) {
    widgets::chamfer_card(ui, CardStyle::default().fill(palette::PANEL), |ui| {
        ui.set_width(width - 20.0);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(label.to_uppercase())
                    .font(theme::display(13.0))
                    .extra_letter_spacing(1.0),
            );
            let tone = match result.state {
                CacheRefreshState::Updated | CacheRefreshState::NotModified => Tone::Success,
                CacheRefreshState::Skipped => Tone::Neutral,
                CacheRefreshState::Failed => Tone::Error,
            };
            widgets::tag(ui, refresh_state_label(&result.state), tone);
            if let Some(status) = result.http_status {
                ui.label(
                    egui::RichText::new(format!("HTTP {status}"))
                        .font(theme::mono(11.0))
                        .color(palette::MUTED),
                );
            }
        });
        let path = result.path.display().to_string();
        ui.add(
            egui::Label::new(
                egui::RichText::new(&path)
                    .font(theme::mono(11.0))
                    .color(palette::MUTED),
            )
            .truncate(),
        )
        .on_hover_text(path);
        ui.label(
            egui::RichText::new(format!(
                "Version {}",
                result.etag.as_deref().unwrap_or("unknown")
            ))
            .font(theme::mono(11.0))
            .color(palette::MUTED),
        );
        ui.add(
            egui::Label::new(egui::RichText::new(&result.message).font(theme::body(12.0))).wrap(),
        );
    });
}

fn refresh_state_label(state: &CacheRefreshState) -> &'static str {
    match state {
        CacheRefreshState::Updated => "Updated",
        CacheRefreshState::NotModified => "Current",
        CacheRefreshState::Skipped => "Not refreshed",
        CacheRefreshState::Failed => "Failed",
    }
}

fn database_refresh_summary(result: &DatabaseRefreshResult) -> String {
    let updated_count = [&result.prices, &result.items]
        .iter()
        .filter(|file| file.state == CacheRefreshState::Updated)
        .count();
    let failed_count = [&result.prices, &result.items]
        .iter()
        .filter(|file| file.state == CacheRefreshState::Failed)
        .count();

    if failed_count > 0 {
        format!("Refresh completed with {failed_count} failed file(s)")
    } else if updated_count > 0 {
        format!("Refresh complete: {updated_count} file(s) updated")
    } else {
        "Refresh complete: database already current".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "wfinfo-rs-settings-test-{}-{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("failed to create temp dir");
        dir
    }

    #[test]
    fn settings_round_trip_preserves_config_values() {
        let config = Config {
            game_log_file_path: Some(PathBuf::from("/tmp/EE.log")),
            window_name: "WarframeTest".to_string(),
            hotkey: "F9".to_string(),
            snapit_hotkey: "shift+F9".to_string(),
            capture_delay_ms: 2500,
            prices_file_path: Some(PathBuf::from("/tmp/prices.json")),
            items_file_path: Some(PathBuf::from("/tmp/items.json")),
            inventory_file_path: Some(PathBuf::from("/tmp/inventory.json")),
            log_level: "debug".to_string(),
            log_timestamps: true,
            save_screenshots: false,
            capture_mode: CaptureMode::Window,
            market_platform: MarketPlatform::Pc,
            market_crossplay: false,
            auto_add: true,
            overlay_add_button: false,
        };

        let state = SettingsState::from_config(&config);
        let rebuilt = state.to_config();

        assert_eq!(rebuilt.game_log_file_path, config.game_log_file_path);
        assert_eq!(rebuilt.window_name, config.window_name);
        assert_eq!(rebuilt.hotkey, config.hotkey);
        assert_eq!(rebuilt.snapit_hotkey, config.snapit_hotkey);
        assert_eq!(rebuilt.capture_delay_ms, config.capture_delay_ms);
        assert_eq!(rebuilt.prices_file_path, config.prices_file_path);
        assert_eq!(rebuilt.items_file_path, config.items_file_path);
        assert_eq!(rebuilt.inventory_file_path, config.inventory_file_path);
        assert_eq!(rebuilt.log_level, config.log_level);
        assert_eq!(rebuilt.log_timestamps, config.log_timestamps);
        assert_eq!(rebuilt.capture_mode, config.capture_mode);
        assert_eq!(rebuilt.auto_add, config.auto_add);
        assert_eq!(rebuilt.overlay_add_button, config.overlay_add_button);
    }

    #[test]
    fn empty_paths_clear_optional_fields() {
        let mut state = SettingsState::from_config(&Config::default());
        state.game_log_file_path = "   ".to_string();
        state.prices_file_path = "".to_string();
        state.items_file_path = "\n\t".to_string();

        let config = state.to_config();
        assert!(config.game_log_file_path.is_none());
        assert!(config.prices_file_path.is_none());
        assert!(config.items_file_path.is_none());
    }

    #[test]
    fn saved_settings_round_trip_through_config_toml() {
        let config = Config {
            game_log_file_path: Some(PathBuf::from("/tmp/EE.log")),
            window_name: "WarframeTest".to_string(),
            hotkey: "F10".to_string(),
            snapit_hotkey: "shift+F10".to_string(),
            capture_delay_ms: 1750,
            prices_file_path: None,
            items_file_path: None,
            inventory_file_path: None,
            log_level: "info".to_string(),
            log_timestamps: false,
            save_screenshots: false,
            capture_mode: CaptureMode::Window,
            market_platform: MarketPlatform::Pc,
            market_crossplay: false,
            auto_add: false,
            overlay_add_button: true,
        };
        let state = SettingsState::from_config(&config);
        let dir = unique_temp_dir();
        let path = dir.join("config.toml");

        state.to_config().save_to_file(&path).expect("save failed");

        let loaded = Config::load_from_file(&path).expect("load failed");
        assert_eq!(loaded.window_name, config.window_name);
        assert_eq!(loaded.hotkey, config.hotkey);
        assert_eq!(loaded.capture_delay_ms, config.capture_delay_ms);
        assert_eq!(loaded.log_level, config.log_level);
        assert_eq!(loaded.log_timestamps, config.log_timestamps);
        assert_eq!(loaded.capture_mode, config.capture_mode);
        assert_eq!(loaded.game_log_file_path, config.game_log_file_path);
    }

    #[test]
    fn save_sends_the_settings_to_the_running_app() {
        let mut app = SettingsApp::new(unique_temp_dir().join("config.toml"));
        let (sender, receiver) = mpsc::channel();
        app.set_events(sender);
        app.state.window_name = "Warframe on gamescope".to_string();

        app.save_settings(&egui::Context::default());

        let Ok(SettingsEvent::Saved(config)) = receiver.try_recv() else {
            panic!("the saved settings were not sent");
        };
        assert_eq!(config.window_name, "Warframe on gamescope");
        assert_eq!(
            app.status,
            Some((Tone::Working, "Saved. Applying…".to_string()))
        );
    }

    #[test]
    fn save_without_a_running_app_mentions_a_restart() {
        let mut app = SettingsApp::new(unique_temp_dir().join("config.toml"));

        app.save_settings(&egui::Context::default());

        let (tone, text) = app.status.expect("no status after saving");
        assert_eq!(tone, Tone::Success);
        assert_eq!(text, "Saved. Restart WFinfo-rs if it is running.");
    }
}
