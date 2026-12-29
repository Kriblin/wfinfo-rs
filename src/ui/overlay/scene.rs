//! What the overlays show at one moment, and the surface that draws it: the part of the overlays
//! that the Wayland layer-shell backend uses.

use super::*;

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
pub(super) fn to_surface(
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
pub(super) fn scene_card_positions(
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
pub(super) fn from_surface(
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
