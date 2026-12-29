//! What the overlays show at one moment, and the surface that draws it: the part of the overlays
//! that the Wayland layer-shell backend uses.

use std::time::{Duration, Instant};

use eframe::egui;

use super::{
    AddButtons, REWARD_OVERLAY_TIMEOUT, Reward, RewardPlacement, STATUS_PILL_SIZE,
    add_button_rects, card_positions, draw_placed_rewards, status_pill_position,
};
use crate::{
    capture::monitors::XMonitor,
    ui::{
        snapit::{TileLabel, draw_tile_labels},
        state::{AddTarget, RewardAdds, StatusView},
        theme::widgets,
    },
};

/// Everything drawn over the game at one time, for a backend that draws all overlays on one
/// fullscreen surface (see [`OverlaySink`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayScene {
    /// The status pill, when it shows in game.
    pub status: Option<StatusView>,
    /// The reward cards; empty when none are shown.
    pub rewards: Vec<Reward>,
    /// Where the reward cards go.
    pub reward_placement: RewardPlacement,
    /// When the scan found the rewards, while they are shown.
    pub rewards_at: Option<Instant>,
    /// Whether the reward cards of prime parts have a button that adds the part to the
    /// inventory.
    pub add_buttons: bool,
    /// The Snap-it tile labels.
    pub snapit: Option<SnapLabels>,
    /// The monitor the game is on, where the overlays go. `None` if it is not known.
    pub monitor: Option<XMonitor>,
}

/// Snap-it tile labels at their place on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapLabels {
    /// The labels, positioned in X pixels (the coordinates of [`XMonitor`]).
    pub labels: Vec<TileLabel>,
    /// X pixels per point of the capture, to place the labels when the monitor is not known.
    pub scale: f32,
}

impl OverlayScene {
    /// Whether nothing is shown.
    #[cfg_attr(
        all(not(test), not(free_unix)),
        expect(
            dead_code,
            reason = "only the Wayland layer-shell overlay and the tests use it"
        )
    )]
    pub fn is_empty(&self) -> bool {
        self.status.is_none() && self.rewards.is_empty() && self.snapit.is_none()
    }
}

/// What the main window decides about the overlays, for an [`OverlaySink`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayUi {
    /// Whether the overlays are on.
    pub enabled: bool,
    /// Whether the reward cards have a button that adds the reward to the inventory.
    pub add_buttons: bool,
    /// The Snap-it tile labels, while they are shown.
    pub snapit: Option<SnapLabels>,
    /// The monitor the game is on. `None` if it is not known.
    pub monitor: Option<XMonitor>,
}

/// The rewards of one scan, for an [`OverlaySink`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShownRewards {
    pub rewards: Vec<Reward>,
    /// Where their cards go on the screen.
    pub placement: RewardPlacement,
    /// When the scan found them. Rewards of an older scan never replace these.
    pub at: Instant,
}

/// Draws the overlays somewhere other than in egui viewports, such as on a Wayland layer
/// surface, without waiting for the main window's frames: a hidden main window gets them late.
///
/// The sink follows the scan status by itself. The scan thread sends it the rewards the moment
/// it finds them, and the main window sends the rest.
pub trait OverlaySink: Send + Sync {
    /// Uses `ui` from now on.
    fn set_ui(&self, ui: OverlayUi);
    /// Shows `rewards` until [`REWARD_OVERLAY_TIMEOUT`] after their scan, unless they are older
    /// than the rewards shown now.
    fn show_rewards(&self, rewards: ShownRewards);
    /// Whether the sink still draws. Once it stops, it does not start again.
    fn is_alive(&self) -> bool;
}

/// What the overlays show at `now`, and how long until that changes by itself (such as the
/// countdown moving or the rewards timing out). `status` is the scan status at `now`.
#[cfg_attr(
    all(not(test), not(free_unix)),
    expect(
        dead_code,
        reason = "only the Wayland layer-shell overlay and the tests use it"
    )
)]
pub fn compose_scene(
    ui: &OverlayUi,
    rewards: Option<&ShownRewards>,
    status: StatusView,
    now: Instant,
) -> (OverlayScene, Option<Duration>) {
    if !ui.enabled {
        return (OverlayScene::default(), None);
    }
    let mut next = status.next_change;
    let status = status.shows_in_game().then_some(status);
    let (rewards, reward_placement, rewards_at) = rewards
        .and_then(|shown| {
            let remaining =
                REWARD_OVERLAY_TIMEOUT.checked_sub(now.saturating_duration_since(shown.at))?;
            (!remaining.is_zero() && !shown.rewards.is_empty()).then_some((shown, remaining))
        })
        .map_or_else(Default::default, |(shown, remaining)| {
            next = Some(next.map_or(remaining, |next| next.min(remaining)));
            (
                shown.rewards.clone(),
                shown.placement.clone(),
                Some(shown.at),
            )
        });
    let scene = OverlayScene {
        status,
        rewards,
        reward_placement,
        rewards_at,
        add_buttons: ui.add_buttons,
        snapit: ui.snapit.clone(),
        monitor: ui.monitor.clone(),
    };
    (scene, next)
}

/// Where a point in X pixels is on a surface of size `screen` (in points) that covers
/// `monitor`. Without a monitor, the surface is taken to start at the X origin, at `scale` X
/// pixels per point.
fn to_surface(
    point: egui::Pos2,
    monitor: Option<&XMonitor>,
    screen: egui::Vec2,
    scale: f32,
) -> egui::Pos2 {
    match monitor.filter(|monitor| monitor.width > 0 && monitor.height > 0) {
        Some(monitor) => egui::pos2(
            (point.x - monitor.x as f32) * screen.x / monitor.width as f32,
            (point.y - monitor.y as f32) * screen.y / monitor.height as f32,
        ),
        None => (point.to_vec2() / scale.max(0.1)).to_pos2(),
    }
}

/// The top-left corner of each reward card of `scene` on a surface of size `screen`, in points,
/// that covers `monitor` (see [`draw_scene`]).
fn scene_card_positions(
    scene: &OverlayScene,
    screen: egui::Vec2,
    monitor: Option<&XMonitor>,
) -> Vec<egui::Pos2> {
    let placement = &scene.reward_placement;
    let anchors: Vec<egui::Pos2> = placement
        .anchors
        .iter()
        .map(|anchor| to_surface(*anchor, monitor, screen, placement.scale))
        .collect();
    card_positions(
        &anchors,
        egui::Rect::from_min_size(egui::Pos2::ZERO, screen),
    )
}

/// Where a point of a surface of size `screen` (in points) that covers `monitor` is in X pixels:
/// the reverse of [`to_surface`].
fn from_surface(
    point: egui::Pos2,
    monitor: Option<&XMonitor>,
    screen: egui::Vec2,
    scale: f32,
) -> egui::Pos2 {
    match monitor.filter(|_| screen.x > 0.0 && screen.y > 0.0) {
        Some(monitor) => egui::pos2(
            point.x * monitor.width as f32 / screen.x + monitor.x as f32,
            point.y * monitor.height as f32 / screen.y + monitor.y as f32,
        ),
        None => (point.to_vec2() * scale.max(0.1)).to_pos2(),
    }
}

/// The add buttons of `rewards` whose cards are at `cards`, for the mouse listener: `to_screen`
/// gives where a point of the cards' surface or window is on the screen, in X pixels.
pub fn add_targets(
    rewards: &[Reward],
    cards: &[egui::Pos2],
    to_screen: impl Fn(egui::Pos2) -> egui::Pos2,
) -> Vec<AddTarget> {
    add_button_rects(rewards, cards)
        .into_iter()
        .map(|(index, rect)| AddTarget {
            index,
            item_name: rewards[index].item_name.clone(),
            rect: egui::Rect::from_min_max(to_screen(rect.min), to_screen(rect.max)),
        })
        .collect()
}

/// Tells the mouse listener, through `adds`, which add buttons are on the screen: `targets`,
/// drawn for the rewards of `scan` until those time out. Without a scan or a button there is
/// nothing to click.
pub fn publish_add_buttons(adds: &RewardAdds, scan: Option<Instant>, targets: Vec<AddTarget>) {
    match scan.filter(|_| !targets.is_empty()) {
        Some(scan) => adds.show_buttons(scan, scan + REWARD_OVERLAY_TIMEOUT, targets),
        None => adds.hide_buttons(),
    }
}

/// The add buttons [`draw_scene`] draws, where they are on the screen (see
/// [`RewardAdds::show_buttons`]).
#[cfg_attr(
    all(not(test), not(free_unix)),
    expect(
        dead_code,
        reason = "only the Wayland layer-shell overlay and the tests use it"
    )
)]
pub fn scene_add_targets(
    scene: &OverlayScene,
    screen: egui::Vec2,
    monitor: Option<&XMonitor>,
) -> Vec<AddTarget> {
    if !scene.add_buttons {
        return Vec::new();
    }
    let scale = scene.reward_placement.scale;
    let positions = scene_card_positions(scene, screen, monitor);
    add_targets(&scene.rewards, &positions, |point| {
        from_surface(point, monitor, screen, scale)
    })
}

/// Draws `scene` on a surface that covers a whole monitor of size `screen`, in points.
/// `monitor` is the game's monitor when the surface is on it, and `None` when the surface is on
/// some other output (such as when the game's monitor is not known). The add buttons of the
/// reward cards show what `adds` knows; [`scene_add_targets`] gives where they are.
///
/// The areas do not fade in: the surface is drawn only when the scene changes or egui asks, so a
/// fade would only add frames.
#[cfg_attr(
    not(free_unix),
    expect(dead_code, reason = "only the Wayland layer-shell overlay uses it")
)]
pub fn draw_scene(
    ui: &mut egui::Ui,
    scene: &OverlayScene,
    screen: egui::Vec2,
    monitor: Option<&XMonitor>,
    adds: Option<&RewardAdds>,
) {
    let ctx = ui.ctx().clone();

    if let Some(snapit) = &scene.snapit {
        let placed: Vec<TileLabel> = snapit
            .labels
            .iter()
            .map(|label| TileLabel {
                position: to_surface(label.position, monitor, screen, snapit.scale),
                ..label.clone()
            })
            .collect();
        draw_tile_labels(ui, &placed);
    }

    if !scene.rewards.is_empty() {
        let positions = scene_card_positions(scene, screen, monitor);
        let buttons = adds
            .zip(scene.rewards_at)
            .filter(|_| scene.add_buttons)
            .map(|(adds, scan)| AddButtons { adds, scan });
        // One area over the whole surface, so the cards are drawn above the Snap-it labels.
        egui::Area::new(egui::Id::unique("wfinfo-overlay-rewards"))
            .fixed_pos(egui::Pos2::ZERO)
            .fade_in(false)
            .interactable(false)
            .show(&ctx, |ui| {
                draw_placed_rewards(ui, &scene.rewards, &positions, buttons.as_ref());
            });
    }

    if let Some(view) = &scene.status {
        egui::Area::new(egui::Id::unique("wfinfo-overlay-status"))
            .fixed_pos(status_pill_position(screen))
            .fade_in(false)
            .interactable(false)
            .show(&ctx, |ui| {
                ui.set_width(STATUS_PILL_SIZE.x);
                widgets::status_pill(ui, view);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        inventory::Ownership,
        ui::{overlay::add_button_rect, theme::Tone},
    };

    fn prime_part(name: &str) -> Reward {
        Reward {
            ownership: Some(Ownership {
                owned: 0,
                required: 1,
                set_mastered: false,
            }),
            ..Reward::named(name)
        }
    }

    #[test]
    fn empty_scene_is_empty() {
        assert!(OverlayScene::default().is_empty());
        let scene = OverlayScene {
            snapit: Some(SnapLabels {
                labels: Vec::new(),
                scale: 1.0,
            }),
            ..OverlayScene::default()
        };
        assert!(!scene.is_empty());
        // Knowing the monitor alone shows nothing.
        let scene = OverlayScene {
            monitor: Some(XMonitor {
                name: "DP-1".to_string(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }),
            ..OverlayScene::default()
        };
        assert!(scene.is_empty());
    }

    #[test]
    fn x_pixels_map_onto_the_monitor_surface() {
        let right = XMonitor {
            name: "HDMI-A-1".to_string(),
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let screen = egui::vec2(1920.0, 1080.0);
        assert_eq!(
            to_surface(egui::pos2(2020.0, 50.0), Some(&right), screen, 1.0),
            egui::pos2(100.0, 50.0)
        );
        // XWayland at 2x physical pixels, surface in logical points.
        let scaled = XMonitor {
            width: 3840,
            height: 2160,
            x: 0,
            ..right
        };
        assert_eq!(
            to_surface(egui::pos2(200.0, 100.0), Some(&scaled), screen, 2.0),
            egui::pos2(100.0, 50.0)
        );
        assert_eq!(
            to_surface(egui::pos2(200.0, 100.0), None, screen, 2.0),
            egui::pos2(100.0, 50.0)
        );
    }

    fn status(stage: crate::ui::state::ScanStage, next_change: Option<Duration>) -> StatusView {
        StatusView {
            stage,
            tone: Tone::Neutral,
            glyph: "",
            label: String::new(),
            detail: String::new(),
            countdown: None,
            next_change,
        }
    }

    #[test]
    fn scene_shows_rewards_until_they_time_out() {
        use crate::ui::state::ScanStage;
        let ui = OverlayUi {
            enabled: true,
            ..OverlayUi::default()
        };
        let at = Instant::now();
        let shown = ShownRewards {
            rewards: vec![Reward::named("Forma Blueprint")],
            placement: RewardPlacement {
                anchors: vec![egui::pos2(960.0, 491.0)],
                scale: 1.0,
            },
            at,
        };
        let waiting = status(ScanStage::Waiting, None);

        let (scene, next) = compose_scene(&ui, Some(&shown), waiting.clone(), at);
        assert_eq!(scene.rewards, shown.rewards);
        assert_eq!(scene.reward_placement, shown.placement);
        assert_eq!(scene.status, None);
        assert_eq!(next, Some(REWARD_OVERLAY_TIMEOUT));

        let later = at + Duration::from_secs(4);
        let (_, next) = compose_scene(&ui, Some(&shown), waiting.clone(), later);
        assert_eq!(next, Some(Duration::from_secs(6)));

        let expired = at + REWARD_OVERLAY_TIMEOUT;
        let (scene, next) = compose_scene(&ui, Some(&shown), waiting, expired);
        assert!(scene.is_empty());
        assert_eq!(next, None);
    }

    #[test]
    fn scene_buttons_follow_the_switch_and_the_rewards() {
        use crate::ui::state::ScanStage;
        let mut ui = OverlayUi {
            enabled: true,
            add_buttons: true,
            ..OverlayUi::default()
        };
        let at = Instant::now();
        let shown = ShownRewards {
            rewards: vec![
                prime_part("Afuris Prime Barrel"),
                Reward::named("Forma Blueprint"),
            ],
            placement: RewardPlacement {
                anchors: vec![egui::pos2(597.0, 491.0), egui::pos2(839.0, 491.0)],
                scale: 1.0,
            },
            at,
        };
        let waiting = status(ScanStage::Waiting, None);
        let screen = egui::vec2(1920.0, 1080.0);

        let (scene, _) = compose_scene(&ui, Some(&shown), waiting.clone(), at);
        assert!(scene.add_buttons);
        assert_eq!(scene.rewards_at, Some(at));
        assert_eq!(
            scene_add_targets(&scene, screen, None),
            vec![AddTarget {
                index: 0,
                item_name: "Afuris Prime Barrel".to_string(),
                rect: add_button_rect(egui::pos2(497.0, 491.0)),
            }]
        );

        // Once the cards are gone, so are the buttons.
        let expired = at + REWARD_OVERLAY_TIMEOUT;
        let (scene, _) = compose_scene(&ui, Some(&shown), waiting.clone(), expired);
        assert_eq!(scene.rewards_at, None);
        assert!(scene_add_targets(&scene, screen, None).is_empty());

        ui.add_buttons = false;
        let (scene, _) = compose_scene(&ui, Some(&shown), waiting, at);
        assert!(scene_add_targets(&scene, screen, None).is_empty());
    }

    #[test]
    fn scene_buttons_are_reported_in_x_pixels() {
        // A 2x monitor to the right of another: the surface is 1920 points wide, the mouse is
        // reported in the 3840 X pixels after the first monitor's 1920.
        let monitor = XMonitor {
            name: "DP-2".to_string(),
            x: 1920,
            y: 0,
            width: 3840,
            height: 2160,
        };
        let screen = egui::vec2(1920.0, 1080.0);
        let scene = OverlayScene {
            rewards: vec![prime_part("Afuris Prime Barrel")],
            reward_placement: RewardPlacement {
                anchors: vec![egui::pos2(1920.0 + 1194.0, 982.0)],
                scale: 2.0,
            },
            add_buttons: true,
            ..OverlayScene::default()
        };
        // The card is at (497, 491) points on the surface.
        let on_surface = add_button_rect(egui::pos2(497.0, 491.0));
        let targets = scene_add_targets(&scene, screen, Some(&monitor));
        assert_eq!(targets.len(), 1);
        assert_eq!(
            targets[0].rect,
            egui::Rect::from_min_max(
                egui::pos2(1920.0 + on_surface.min.x * 2.0, on_surface.min.y * 2.0),
                egui::pos2(1920.0 + on_surface.max.x * 2.0, on_surface.max.y * 2.0),
            )
        );
        let point = egui::pos2(659.0, 501.0);
        assert_eq!(
            to_surface(
                from_surface(point, Some(&monitor), screen, 2.0),
                Some(&monitor),
                screen,
                2.0
            ),
            point
        );
    }

    #[test]
    fn scene_follows_the_status_and_the_switch() {
        use crate::ui::state::ScanStage;
        let mut ui = OverlayUi {
            enabled: true,
            ..OverlayUi::default()
        };
        let now = Instant::now();
        let scanning = status(ScanStage::Scanning, Some(Duration::from_millis(100)));

        let (scene, next) = compose_scene(&ui, None, scanning.clone(), now);
        assert_eq!(scene.status, Some(scanning.clone()));
        assert_eq!(next, Some(Duration::from_millis(100)));

        ui.enabled = false;
        let (scene, next) = compose_scene(&ui, None, scanning, now);
        assert!(scene.is_empty());
        assert_eq!(next, None);
    }
}
