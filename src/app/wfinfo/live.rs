//! Applies settings saved in the settings window to the running app.

use std::sync::mpsc;

use eframe::egui;
use log::{info, warn};

use crate::{
    config::{Args, Config},
    ui::{
        auto_add::AutoAddState,
        main_window::MainApp,
        settings::SettingsEvent,
        state::{Shared, WindowTitleState},
        theme::Tone,
    },
};

/// How applying saved settings went, for the footer of the settings window.
#[derive(Debug, Default, PartialEq, Eq)]
struct ApplyReport {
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
    args: Args,
    /// The settings as last saved, without the command line.
    saved: Config,
    /// The settings in effect.
    current: Config,
    events: mpsc::Receiver<SettingsEvent>,
    /// Read by the scan thread for each scan.
    scan_config: Shared<Config>,
    window_title: WindowTitleState,
    auto_add: AutoAddState,
}

impl LiveSettings {
    /// `saved` is the config file as loaded, `current` the same with the command line applied.
    pub(super) fn new(
        args: Args,
        saved: Config,
        current: Config,
        events: mpsc::Receiver<SettingsEvent>,
        scan_config: Shared<Config>,
        window_title: WindowTitleState,
        auto_add: AutoAddState,
    ) -> Self {
        Self {
            args,
            saved,
            current,
            events,
            scan_config,
            window_title,
            auto_add,
        }
    }

    /// Applies what the settings window sent since the last call.
    fn pump(&mut self, main: &mut MainApp) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                SettingsEvent::Saved(saved) => {
                    let report = self.apply(*saved, main);
                    let (tone, text) = report.status();
                    main.show_settings_status(tone, text);
                }
            }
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
        if wanted == self.current {
            return report;
        }
        info!("Applying the saved settings");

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
        self.live.pump(&mut self.main);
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
