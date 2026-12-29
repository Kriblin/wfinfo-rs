//! The overlays as egui windows over the game: the backend for X11 (which includes XWayland)
//! and Windows. On Wayland a layer surface draws them where the compositor offers one (see
//! `layer_overlay`).
//!
//! The main window decides what is shown and calls these from its `ui`; what both backends
//! have in common, such as the place of the cards, is in [`crate::ui::overlay`].

use std::time::{Duration, Instant};

use eframe::egui;

use crate::ui::{
    overlay::{
        AddButtons, REWARD_CARD_HEIGHT, REWARD_CARD_WIDTH, Reward, RewardPlacement,
        STATUS_PILL_SIZE, add_targets, card_positions, draw_placed_rewards, publish_add_buttons,
        status_pill_position,
    },
    snapit::{TileLabel, draw_tile_labels},
    state::{AddTarget, RewardAdds, ScanStatus},
    theme::widgets,
};

/// The reward overlay window, to repaint it.
pub fn reward_overlay_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("wfinfo-overlay")
}

/// How often the reward overlay window looks whether its add buttons changed: the mouse is
/// reported from another thread, which cannot repaint the window.
const ADD_BUTTON_REPAINT: Duration = Duration::from_millis(50);

/// A transparent, click-through window that stays above the game.
///
/// "Always on top" is not enough: window managers such as KWin stack an active fullscreen
/// window above it, so the overlay disappears as soon as the game is clicked. On X11 (which
/// includes XWayland) the window is therefore override-redirect: the window manager leaves it
/// alone, keeps it above all managed windows and uses its exact position. Native Wayland
/// ignores both settings; there an [`crate::ui::overlay::OverlaySink`] on a layer surface draws
/// the overlays.
fn overlay_viewport(title: &str) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_always_on_top()
        .with_decorations(false)
        .with_transparent(true)
        .with_mouse_passthrough(true)
        .with_taskbar(false)
        .with_override_redirect(true)
}

/// Where the reward overlay window goes and how big it is, in global points, and where each card
/// is inside it: one window from the first card to the last.
fn reward_window_layout(placement: &RewardPlacement) -> (egui::Pos2, egui::Vec2, Vec<egui::Pos2>) {
    let scale = placement.scale.max(0.1);
    let anchors: Vec<egui::Pos2> = placement
        .anchors
        .iter()
        .map(|anchor| (anchor.to_vec2() / scale).to_pos2())
        .collect();
    let positions = card_positions(&anchors, egui::Rect::EVERYTHING);
    let Some(origin) = positions.iter().copied().reduce(egui::Pos2::min) else {
        return (egui::Pos2::ZERO, egui::Vec2::ZERO, Vec::new());
    };
    let far = positions.iter().copied().fold(origin, egui::Pos2::max);
    let size = far - origin + egui::vec2(REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT);
    let cards = positions
        .iter()
        .map(|position| (*position - origin).to_pos2())
        .collect();
    (origin, size, cards)
}

/// The add buttons of the reward overlay window at `position` (in global points) with the cards
/// at `cards`, on the screen in X pixels at `scale` X pixels per point.
fn window_add_targets(
    rewards: &[Reward],
    cards: &[egui::Pos2],
    position: egui::Pos2,
    scale: f32,
) -> Vec<AddTarget> {
    let scale = scale.max(0.1);
    add_targets(rewards, cards, |point| {
        ((position + point.to_vec2()).to_vec2() * scale).to_pos2()
    })
}

/// The status pill, centred at the top of the monitor. It follows `status` by itself.
pub fn show_status(ctx: &egui::Context, status: ScanStatus) {
    let monitor = ctx.input(|input| input.viewport().monitor_size);
    let position = monitor.map_or(egui::pos2(16.0, 16.0), status_pill_position);
    ctx.show_viewport_deferred(
        egui::ViewportId::from_hash_of("wfinfo-status"),
        overlay_viewport("WFinfo-rs Status")
            .with_position(position)
            .with_inner_size(STATUS_PILL_SIZE),
        move |viewport_ui, _class| {
            let view = status.view(Instant::now());
            if let Some(next) = view.next_change {
                viewport_ui.ctx().request_repaint_after(next);
            }
            egui::CentralPanel::no_frame().show(viewport_ui, |ui| {
                ui.set_width(ui.available_width());
                widgets::status_pill(ui, &view);
            });
        },
    );
}

/// The Snap-it `labels` in a window at `position` of `size`, in global points; the labels are
/// placed inside it.
pub fn show_snapit_labels(
    ctx: &egui::Context,
    position: egui::Pos2,
    size: egui::Vec2,
    labels: Vec<TileLabel>,
) {
    // Native Wayland ignores window positions and "always on top"; the app runs on
    // X11/XWayland where it can (see `prefer_x11_backend`) so the labels line up.
    ctx.show_viewport_deferred(
        egui::ViewportId::from_hash_of("wfinfo-snapit-overlay"),
        overlay_viewport("WFinfo-rs Snap-it Labels")
            .with_position(position)
            .with_inner_size(size),
        move |viewport_ui, _class| {
            egui::CentralPanel::no_frame().show(viewport_ui, |ui| draw_tile_labels(ui, &labels));
        },
    );
}

/// The reward cards, each below the name of its reward. With the time of their `scan`, the
/// cards of prime parts have an add button, which `adds` is told about: the window takes no
/// clicks, so the mouse listener needs to know where the buttons are.
pub fn show_rewards(
    ctx: &egui::Context,
    rewards: Vec<Reward>,
    placement: &RewardPlacement,
    adds: &RewardAdds,
    scan: Option<Instant>,
) {
    let (position, size, cards) = reward_window_layout(placement);
    let targets = window_add_targets(&rewards, &cards, position, placement.scale);
    publish_add_buttons(adds, scan, targets);

    let adds = adds.clone();
    ctx.show_viewport_deferred(
        reward_overlay_id(),
        overlay_viewport("WFinfo-rs Overlay")
            .with_position(position)
            .with_inner_size(size),
        move |viewport_ui, _class| {
            egui::CentralPanel::no_frame().show(viewport_ui, |ui| {
                let buttons = scan.map(|scan| AddButtons { adds: &adds, scan });
                if buttons.is_some() {
                    ui.ctx().request_repaint_after(ADD_BUTTON_REPAINT);
                }
                draw_placed_rewards(ui, &rewards, &cards, buttons.as_ref());
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reward_window_spans_the_cards_in_points() {
        // Two names 484 X pixels apart on a 2x monitor: 242 points apart in the window.
        let placement = RewardPlacement {
            anchors: vec![egui::pos2(1194.0, 982.0), egui::pos2(1678.0, 982.0)],
            scale: 2.0,
        };
        let (position, size, cards) = reward_window_layout(&placement);
        assert_eq!(position, egui::pos2(597.0 - REWARD_CARD_WIDTH / 2.0, 491.0));
        assert_eq!(
            size,
            egui::vec2(242.0 + REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT)
        );
        assert_eq!(cards, vec![egui::pos2(0.0, 0.0), egui::pos2(242.0, 0.0)]);

        let (_, size, cards) = reward_window_layout(&RewardPlacement::default());
        assert_eq!(size, egui::Vec2::ZERO);
        assert!(cards.is_empty());
    }

    #[test]
    fn window_add_buttons_are_reported_in_x_pixels() {
        use crate::inventory::Ownership;
        let reward = |ownership| Reward {
            ownership,
            ..Reward::named("Afuris Prime Barrel")
        };
        let rewards = [
            reward(None),
            reward(Some(Ownership {
                owned: 0,
                required: 2,
                set_mastered: false,
            })),
        ];
        let placement = RewardPlacement {
            anchors: vec![egui::pos2(1194.0, 982.0), egui::pos2(1678.0, 982.0)],
            scale: 2.0,
        };
        let (position, _, cards) = reward_window_layout(&placement);

        let targets = window_add_targets(&rewards, &cards, position, placement.scale);
        assert_eq!(targets.len(), 1, "only the prime part has a button");
        assert_eq!(targets[0].index, 1);
        // The second card hangs centred below its anchor, 200 points (400 X pixels) wide; the
        // button is in its top-right corner.
        let card = egui::Rect::from_min_size(
            egui::pos2(1678.0 - REWARD_CARD_WIDTH, 982.0),
            egui::vec2(2.0 * REWARD_CARD_WIDTH, 2.0 * REWARD_CARD_HEIGHT),
        );
        assert!(card.contains_rect(targets[0].rect), "{:?}", targets[0].rect);
        assert!(targets[0].rect.center().x > card.center().x);
        assert_eq!(targets[0].rect.width(), targets[0].rect.height());
    }
}
