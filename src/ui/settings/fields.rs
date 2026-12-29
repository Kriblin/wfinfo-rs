//! The fields of each settings section.

use eframe::egui;

use super::{LOG_LEVELS, SettingsState};
use crate::{
    config::{CaptureMode, MarketPlatform},
    ui::theme::{self, palette, widgets},
};

/// How reward screens are found and what happens with their rewards.
pub(super) fn detection_fields(ui: &mut egui::Ui, state: &mut SettingsState) {
    field(
        ui,
        "Game log file (EE.log)",
        "Reward screens are found in this log, so scans start by themselves. Usually \
         ~/.local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/\
         steamuser/AppData/Local/Warframe/EE.log",
        |ui| path_edit(ui, &mut state.game_log_file_path, "not set: hotkey only"),
    );
    field(
        ui,
        "Capture delay",
        "Wait this long after the reward screen appears before capturing it.",
        |ui| {
            ui.add(
                egui::DragValue::new(&mut state.capture_delay_ms)
                    .speed(50)
                    .range(0..=10_000)
                    .clamp_existing_to_range(false)
                    .suffix(" ms"),
            )
        },
    );
    field(
        ui,
        "Save screenshots",
        "Keep every capture in test-images, to report recognition problems.",
        |ui| widgets::toggle(ui, &mut state.save_screenshots, "Save to test-images"),
    );
    field(
        ui,
        "Auto add",
        "After a mission, list the rewards of each relic you opened so the one you \
         picked can be added to your inventory. Opens by itself when the game log is \
         set.",
        |ui| widgets::toggle(ui, &mut state.auto_add, "Queue relic rewards"),
    );
    field(
        ui,
        "Add from the overlay",
        "Show a + on each reward card over the game that adds the reward to your \
         inventory. Only prime parts have it. Hidden while auto add is on.",
        |ui| widgets::toggle(ui, &mut state.overlay_add_button, "Show the + button"),
    );
}

/// What is captured for a scan.
pub(super) fn capture_fields(ui: &mut egui::Ui, state: &mut SettingsState) {
    field(
        ui,
        "Capture mode",
        "Monitor captures the primary monitor; use it when the window is not found.",
        |ui| {
            widgets::segmented(
                ui,
                &mut state.capture_mode,
                &[
                    (CaptureMode::Window, "Window"),
                    (CaptureMode::Monitor, "Monitor"),
                ],
            )
        },
    );
    field(
        ui,
        "Window name",
        "Title of the game window. Some setups, such as gamescope, need a different one.",
        |ui| {
            ui.add(egui::TextEdit::singleline(&mut state.window_name).desired_width(f32::INFINITY))
        },
    );
}

/// The global hotkeys.
pub(super) fn hotkeys_fields(ui: &mut egui::Ui, state: &mut SettingsState) {
    field(
        ui,
        "Scan reward screen",
        "Scans the reward screen now, for example when the game log is not set.",
        |ui| hotkey_edit(ui, &mut state.hotkey),
    );
    field(
        ui,
        "Snap-it",
        "Reads the prime parts on the inventory screen.",
        |ui| hotkey_edit(ui, &mut state.snapit_hotkey),
    );
}

/// Whose prices warframe.market is asked for.
pub(super) fn market_fields(ui: &mut egui::Ui, state: &mut SettingsState) {
    field(
        ui,
        "Platform",
        "Prices are those of this platform's players.",
        |ui| {
            let options: Vec<(MarketPlatform, &str)> = MarketPlatform::ALL
                .iter()
                .map(|platform| (*platform, platform.label()))
                .collect();
            widgets::segmented(ui, &mut state.market_platform, &options)
        },
    );
    field(
        ui,
        "Crossplay",
        "Include orders from players on other platforms who trade crossplay.",
        |ui| widgets::toggle(ui, &mut state.market_crossplay, "Include crossplay"),
    );
}

/// Where the data files are. Returns whether the prices or the items file changed.
pub(super) fn files_fields(ui: &mut egui::Ui, state: &mut SettingsState) -> bool {
    let mut changed = false;
    changed |= field(
        ui,
        "Prices file",
        "prices.json. Empty uses the downloaded copy.",
        |ui| path_edit(ui, &mut state.prices_file_path, "default"),
    )
    .changed();
    changed |= field(
        ui,
        "Items file",
        "filtered_items.json. Empty uses the downloaded copy.",
        |ui| path_edit(ui, &mut state.items_file_path, "default"),
    )
    .changed();
    field(
        ui,
        "Inventory file",
        "Your owned prime parts and mastered sets. Empty uses the default location.",
        |ui| path_edit(ui, &mut state.inventory_file_path, "default"),
    );
    changed
}

/// What is written to the terminal.
pub(super) fn logging_fields(ui: &mut egui::Ui, state: &mut SettingsState) {
    field(
        ui,
        "Log level",
        "How much is written to the terminal.",
        |ui| {
            let options: Vec<(String, &str)> = LOG_LEVELS
                .iter()
                .map(|level| (level.to_string(), *level))
                .collect();
            widgets::segmented(ui, &mut state.log_level, &options)
        },
    );
    field(
        ui,
        "Timestamps",
        "Start each log line with the time.",
        |ui| widgets::toggle(ui, &mut state.log_timestamps, "Show timestamps"),
    );
}

/// A setting: its name, the control and a hint below.
fn field<R>(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    add_control: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.label(egui::RichText::new(label).color(palette::TEXT).strong());
    let response = add_control(ui);
    if !hint.is_empty() {
        ui.add(
            egui::Label::new(
                egui::RichText::new(hint)
                    .font(theme::body(12.0))
                    .color(palette::MUTED),
            )
            .wrap(),
        );
    }
    ui.add_space(14.0);
    response
}

/// A full-width field for a file path, in the monospaced face.
fn path_edit(ui: &mut egui::Ui, value: &mut String, placeholder: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .font(theme::mono(12.0))
            .hint_text(placeholder)
            .desired_width(f32::INFINITY),
    )
}

/// A field for a hotkey such as `Shift+F12`, with an error when it cannot be parsed.
fn hotkey_edit(ui: &mut egui::Ui, value: &mut String) -> egui::Response {
    let valid = value
        .trim()
        .parse::<global_hotkey::hotkey::HotKey>()
        .is_ok();
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .font(theme::mono(13.0))
            .desired_width(180.0),
    );
    if !valid {
        ui.label(
            egui::RichText::new("Not a valid hotkey, for example F12 or Shift+F12.")
                .font(theme::body(12.0))
                .color(palette::RED),
        );
    }
    response
}
