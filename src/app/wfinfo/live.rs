//! Applies settings saved in the settings window to the running app.

use std::{path::PathBuf, sync::mpsc, thread};

use eframe::egui;
use global_hotkey::hotkey::HotKey;
use log::{error, info, warn};

use super::{
    logging::LogControl,
    triggers::{CaptureTrigger, Hotkeys, LogWatchSettings, LogWatcherHandle},
};

use crate::{
    config::{Args, Config},
    database::{
        Database,
        cache::{ensure_database_files, resolve_database_paths},
    },
    inventory::{Inventory, inventory_path},
    ui::{
        auto_add::AutoAddState,
        main_window::MainApp,
        settings::SettingsEvent,
        state::{InventoryState, Shared, WindowTitleState},
        theme::Tone,
    },
};

/// How applying saved settings went, for the footer of the settings window.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ApplyReport {
    /// Settings that could not be applied; their old values stay in use.
    problems: Vec<String>,
    /// Things worth knowing that are not failures.
    notes: Vec<String>,
}

impl ApplyReport {
    fn status(&self) -> (Tone, String) {
        let mut text = if self.problems.is_empty() {
            "Saved and applied.".to_string()
        } else {
            format!("Saved, but not applied: {}.", self.problems.join("; "))
        };
        for note in &self.notes {
            text.push(' ');
            text.push_str(note);
        }
        let tone = if self.problems.is_empty() {
            Tone::Success
        } else {
            Tone::Error
        };
        (tone, text)
    }
}

/// The parts of the running app that follow the settings.
pub(super) struct LiveSettings {
    /// The command line, whose values stay in effect over saved ones.
    pub(super) args: Args,
    /// The settings as last saved, without the command line.
    pub(super) saved: Config,
    /// The settings in effect: `saved` with the command line applied.
    pub(super) current: Config,
    pub(super) events: mpsc::Receiver<SettingsEvent>,
    /// Read by the scan thread for each scan.
    pub(super) scan_config: Shared<Config>,
    pub(super) window_title: WindowTitleState,
    pub(super) auto_add: AutoAddState,
    pub(super) hotkeys: Hotkeys,
    pub(super) log_watcher: LogWatcherHandle,
    pub(super) log_control: LogControl,
    /// Read by the scan thread for each scan.
    pub(super) database: Shared<Database>,
    /// The database being loaded again, if one is.
    pub(super) database_reload: Option<DatabaseReload>,
    pub(super) inventory: InventoryState,
}

/// A database loading in the background.
pub(super) struct DatabaseReload {
    receiver: mpsc::Receiver<Result<Database, String>>,
    /// The configured paths it is loaded from, in effect once it is loaded.
    prices_file_path: Option<PathBuf>,
    items_file_path: Option<PathBuf>,
    /// How applying the settings that asked for it went so far. `None` if the settings window
    /// asked for it after downloading the files, which it reports itself.
    report: Option<ApplyReport>,
}

impl LiveSettings {
    /// Applies what the settings window sent since the last call.
    fn pump(&mut self, main: &mut MainApp, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                SettingsEvent::Saved(saved) => {
                    let report = self.apply(*saved, main);
                    if self.database_paths_differ() {
                        main.show_settings_status(
                            Tone::Working,
                            "Saved. Loading the database…".to_string(),
                        );
                        self.reload_database(Some(report), ctx);
                    } else {
                        let (tone, text) = report.status();
                        main.show_settings_status(tone, text);
                    }
                }
                SettingsEvent::DatabaseUpdated => self.reload_database(None, ctx),
            }
        }
        self.finish_database_reload(main);
    }

    /// Whether the saved database paths are not those of the database in use.
    fn database_paths_differ(&self) -> bool {
        let mut wanted = self.saved.clone();
        wanted.update_from_args(&self.args);
        (&wanted.prices_file_path, &wanted.items_file_path)
            != (
                &self.current.prices_file_path,
                &self.current.items_file_path,
            )
    }

    /// Loads the database from the saved paths in the background. A reload that is still
    /// running is given up for this one.
    fn reload_database(&mut self, report: Option<ApplyReport>, ctx: &egui::Context) {
        let config = self.saved.clone();
        let download_missing = report.is_some();
        let (sender, receiver) = mpsc::channel();
        self.database_reload = Some(DatabaseReload {
            receiver,
            prices_file_path: config.prices_file_path.clone(),
            items_file_path: config.items_file_path.clone(),
            report,
        });
        let ctx = ctx.clone();
        thread::spawn(move || {
            let database = load_database(&config, download_missing);
            let _ = sender.send(database.map_err(|err| format!("{err:#}")));
            ctx.request_repaint();
        });
    }

    /// Puts a database that finished loading to use.
    fn finish_database_reload(&mut self, main: &mut MainApp) {
        let Some(reload) = &self.database_reload else {
            return;
        };
        let loaded = match reload.receiver.try_recv() {
            Ok(loaded) => loaded,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("loading stopped before it finished".to_string())
            }
        };
        let Some(reload) = self.database_reload.take() else {
            return;
        };
        let mut report = reload.report;
        match loaded {
            Ok(database) => {
                info!("Loaded the database again");
                self.database.set(database);
                main.set_database(self.database.get());
                self.current.prices_file_path = reload.prices_file_path;
                self.current.items_file_path = reload.items_file_path;
            }
            Err(err) => {
                error!("Failed to load the database again: {err}");
                report.get_or_insert_default().problems.push(format!(
                    "the database could not be loaded ({err}), the previous one stays in use"
                ));
            }
        }
        if let Some(report) = report {
            let (tone, text) = report.status();
            main.show_settings_status(tone, text);
        }
    }

    /// Makes `saved` the settings in effect, as far as they can be applied. A setting that
    /// cannot be applied keeps its old value.
    fn apply(&mut self, saved: Config, main: &mut MainApp) -> ApplyReport {
        let mut wanted = saved.clone();
        wanted.update_from_args(&self.args);
        let mut report = ApplyReport {
            problems: Vec::new(),
            notes: override_notes(&self.saved, &saved, &wanted),
        };
        self.saved = saved;

        if let Err(err) = wanted.validate() {
            warn!("Saved settings not applied: {err}");
            report.problems.push(err.to_string());
            return report;
        }
        // The database is loaded in the background; its paths are in effect once it is.
        wanted
            .prices_file_path
            .clone_from(&self.current.prices_file_path);
        wanted
            .items_file_path
            .clone_from(&self.current.items_file_path);
        if wanted == self.current {
            return report;
        }
        info!("Applying the saved settings");

        if (&wanted.hotkey, &wanted.snapit_hotkey)
            != (&self.current.hotkey, &self.current.snapit_hotkey)
            && let Err(problem) = self.rebind_hotkeys(&wanted)
        {
            report.problems.push(problem);
            wanted.hotkey.clone_from(&self.current.hotkey);
            wanted.snapit_hotkey.clone_from(&self.current.snapit_hotkey);
        }

        if (&wanted.game_log_file_path, wanted.capture_delay_ms)
            != (
                &self.current.game_log_file_path,
                self.current.capture_delay_ms,
            )
        {
            self.log_watcher.set(LogWatchSettings {
                path: wanted.game_log_file_path.clone(),
                capture_delay_ms: wanted.capture_delay_ms,
            });
        }
        if (&wanted.log_level, wanted.log_timestamps)
            != (&self.current.log_level, self.current.log_timestamps)
        {
            let level_applied = self
                .log_control
                .apply(&wanted.log_level, wanted.log_timestamps);
            if !level_applied && wanted.log_level != self.current.log_level {
                report
                    .notes
                    .push("WFINFO_RS_LOG sets the log level.".to_string());
            }
        }
        if wanted.inventory_file_path != self.current.inventory_file_path
            && let Err(err) = self.load_inventory(&wanted)
        {
            warn!("Inventory not loaded from the saved path: {err:#}");
            report.problems.push(format!(
                "the inventory could not be loaded ({err:#}), the previous one stays in use"
            ));
            wanted
                .inventory_file_path
                .clone_from(&self.current.inventory_file_path);
        }
        if wanted.window_name != self.current.window_name {
            self.window_title.set(wanted.window_name.clone());
        }
        if wanted.auto_add != self.current.auto_add {
            self.auto_add.set_enabled(wanted.auto_add);
        }

        self.scan_config.set(wanted.clone());
        main.apply_config(&wanted);
        self.current = wanted;
        report
    }
}

impl LiveSettings {
    /// Shows the inventory of the file `wanted` names and saves changes there from now on.
    fn load_inventory(&self, wanted: &Config) -> anyhow::Result<()> {
        let path = inventory_path(wanted)?;
        let inventory = Inventory::load(&path)?;
        info!("Loaded inventory from {}", path.display());
        self.inventory.replace(inventory, path);
        Ok(())
    }

    /// Registers the hotkeys of `wanted`. On failure the previous ones stay.
    fn rebind_hotkeys(&mut self, wanted: &Config) -> Result<(), String> {
        let parse = |hotkey: &str| {
            hotkey
                .parse::<HotKey>()
                .map_err(|err| format!("the hotkey {hotkey} is not valid ({err})"))
        };
        let bindings = [
            (CaptureTrigger::Manual, parse(&wanted.hotkey)?),
            (CaptureTrigger::SnapIt, parse(&wanted.snapit_hotkey)?),
        ];
        self.hotkeys.rebind(&bindings).map_err(|(trigger, err)| {
            let hotkey = if trigger == CaptureTrigger::SnapIt {
                &wanted.snapit_hotkey
            } else {
                &wanted.hotkey
            };
            format!(
                "the hotkey {hotkey} could not be registered ({err}), the previous hotkeys stay"
            )
        })
    }
}

/// Loads the database from the files `config` names. `download_missing` fetches files that are
/// not there yet, as the app does when it starts.
fn load_database(config: &Config, download_missing: bool) -> anyhow::Result<Database> {
    let (prices_path, items_path) = if download_missing {
        ensure_database_files(config)?
    } else {
        resolve_database_paths(config)?
    };
    Ok(Database::load_from_file(&prices_path, &items_path)?)
}

/// Says which of the settings changed by this save stay overridden by the command line.
fn override_notes(before: &Config, saved: &Config, wanted: &Config) -> Vec<String> {
    let overridden = [
        (
            "--game-log-file-path",
            saved.game_log_file_path != before.game_log_file_path
                && saved.game_log_file_path != wanted.game_log_file_path,
        ),
        (
            "--window-name",
            saved.window_name != before.window_name && saved.window_name != wanted.window_name,
        ),
        (
            "--hotkey",
            saved.hotkey != before.hotkey && saved.hotkey != wanted.hotkey,
        ),
        (
            "--snapit-hotkey",
            saved.snapit_hotkey != before.snapit_hotkey
                && saved.snapit_hotkey != wanted.snapit_hotkey,
        ),
        (
            "--capture-delay-ms",
            saved.capture_delay_ms != before.capture_delay_ms
                && saved.capture_delay_ms != wanted.capture_delay_ms,
        ),
        (
            "--log-level",
            saved.log_level != before.log_level && saved.log_level != wanted.log_level,
        ),
        (
            "--log-timestamps",
            saved.log_timestamps != before.log_timestamps
                && saved.log_timestamps != wanted.log_timestamps,
        ),
    ];
    overridden
        .into_iter()
        .filter(|(_, overridden)| *overridden)
        .map(|(flag, _)| format!("{flag} from the command line stays in effect."))
        .collect()
}

/// The main window together with what keeps it in step with the settings.
pub(super) struct WfinfoApp {
    main: MainApp,
    live: LiveSettings,
}

impl WfinfoApp {
    pub(super) fn new(main: MainApp, live: LiveSettings) -> Self {
        Self { main, live }
    }
}

impl eframe::App for WfinfoApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.live.pump(&mut self.main, ctx);
        self.main.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.main.ui(ui, frame);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.main.clear_color(visuals)
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[test]
    fn a_changed_setting_that_the_command_line_overrides_is_noted() {
        let args = Args::parse_from(["wfinfo-rs", "--hotkey", "F10"]);
        let before = Config::default();
        let saved = Config {
            hotkey: "F9".to_string(),
            window_name: "Other".to_string(),
            ..Config::default()
        };
        let mut wanted = saved.clone();
        wanted.update_from_args(&args);

        assert_eq!(wanted.hotkey, "F10");
        assert_eq!(
            override_notes(&before, &saved, &wanted),
            ["--hotkey from the command line stays in effect."]
        );
        // Saving again without touching the hotkey does not repeat the note.
        assert!(override_notes(&saved, &saved, &wanted).is_empty());
    }

    #[test]
    fn database_is_loaded_from_the_configured_files() {
        let config = Config {
            prices_file_path: Some("test-data/prices.json".into()),
            items_file_path: Some("test-data/filtered_items.json".into()),
            ..Config::default()
        };
        let database = load_database(&config, false).expect("the test data should load");
        assert!(!database.sets().is_empty());

        let missing = Config {
            prices_file_path: Some("test-data/no-such-prices.json".into()),
            ..config
        };
        assert!(load_database(&missing, false).is_err());
    }

    #[test]
    fn report_names_what_was_not_applied() {
        let applied = ApplyReport::default();
        assert_eq!(
            applied.status(),
            (Tone::Success, "Saved and applied.".to_string())
        );

        let failed = ApplyReport {
            problems: vec!["the hotkey F9 is taken; F12 stays".to_string()],
            notes: vec!["--log-level from the command line stays in effect.".to_string()],
        };
        assert_eq!(
            failed.status(),
            (
                Tone::Error,
                "Saved, but not applied: the hotkey F9 is taken; F12 stays. --log-level from the \
                 command line stays in effect."
                    .to_string()
            )
        );
    }
}
