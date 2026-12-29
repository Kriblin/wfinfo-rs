use eframe::egui;
use std::time::{Duration, Instant};

use crate::{
    capture::monitors::XMonitor,
    database::Database,
    inventory::Ownership,
    ui::{
        snapit::{TileLabel, draw_tile_labels},
        state::{AddTarget, InventoryState, RewardAdds, StatusView},
        theme::{
            self, Tone, palette,
            widgets::{self, CardStyle},
        },
    },
};

mod scene;

pub use scene::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Reward {
    /// Name as shown on the reward screen.
    pub name: String,
    /// Canonical item name, used for inventory lookups.
    pub item_name: String,
    /// Inventory status, if the item is part of a prime set.
    pub ownership: Option<Ownership>,
    pub platinum: f32,
    pub ducats: usize,
    pub is_best: bool,
    pub set_info: String,
    /// Position of the reward's card on the reward screen, from the left. Unrecognised cards are
    /// not rewards, so this can differ from the reward's index.
    pub slot: usize,
}

#[cfg(test)]
impl Reward {
    /// A reward for the tests: worth nothing, not a prime part, in the first slot. A test sets
    /// what it is about with `..Reward::named(name)`.
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_string(),
            item_name: name.to_string(),
            ownership: None,
            platinum: 0.0,
            ducats: 0,
            is_best: false,
            set_info: String::new(),
            slot: 0,
        }
    }
}

/// The rewards of a scanned reward screen, sent to the UI.
#[derive(Clone, Debug)]
pub struct RewardScan {
    pub rewards: Vec<Reward>,
    /// When the scan found them; the reward overlay times out from here.
    pub at: Instant,
    /// Where their cards go on the screen.
    pub placement: RewardPlacement,
}

/// Where the reward cards go on the screen: each below the name of its reward.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RewardPlacement {
    /// The top centre of each reward's card, in the order of the rewards, in X pixels (the
    /// coordinates of [`XMonitor`]).
    pub anchors: Vec<egui::Pos2>,
    /// X pixels per point of the capture, to place the cards when the monitor is not known.
    pub scale: f32,
}

/// How long the reward cards stay over the game after a scan.
pub const REWARD_OVERLAY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct OverlayState {
    pub rewards: Vec<Reward>,
    pub placement: RewardPlacement,
    pub last_update: Option<Instant>,
}

impl OverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `rewards`, found by a scan at `at`, with their cards at `placement`.
    pub fn set_rewards(&mut self, rewards: Vec<Reward>, placement: RewardPlacement, at: Instant) {
        self.rewards = rewards;
        self.placement = placement;
        self.last_update = Some(at);
    }
}

/// Recomputes the inventory status of each reward.
pub fn refresh_ownership(rewards: &mut [Reward], database: &Database, inventory: &InventoryState) {
    inventory.read(|inventory| {
        for reward in rewards {
            reward.ownership = inventory.ownership(database, &reward.item_name);
        }
    });
}

/// Width of one reward card, in points.
pub const REWARD_CARD_WIDTH: f32 = 200.0;

/// Height an overlay reward card takes at most, in points.
pub const REWARD_CARD_HEIGHT: f32 = 240.0;

/// Space between two overlay reward cards, in points.
const REWARD_CARD_GAP: f32 = 8.0;

/// Size of the status pill over the game.
pub const STATUS_PILL_SIZE: egui::Vec2 = egui::vec2(400.0, 44.0);

/// Where the status pill goes: centred at the top, inside the monitor.
pub fn status_pill_position(monitor: egui::Vec2) -> egui::Pos2 {
    egui::pos2(((monitor.x - STATUS_PILL_SIZE.x) / 2.0).max(0.0), 16.0)
}

/// The top-left corner of each reward card, for cards whose top centres are at `anchors`
/// (in points, from left to right), inside `screen`.
///
/// At a small in-game UI scale the reward names are closer together than the cards are wide:
/// then the cards are spread evenly around the middle of the anchors so they don't overlap.
pub fn card_positions(anchors: &[egui::Pos2], screen: egui::Rect) -> Vec<egui::Pos2> {
    let step = REWARD_CARD_WIDTH + REWARD_CARD_GAP;
    let crowded = anchors.windows(2).any(|pair| pair[1].x - pair[0].x < step);
    let middle = anchors.iter().map(|anchor| anchor.x).sum::<f32>() / anchors.len().max(1) as f32;
    let first = middle - (anchors.len().saturating_sub(1)) as f32 * step / 2.0;
    anchors
        .iter()
        .enumerate()
        .map(|(index, anchor)| {
            let centre = if crowded {
                first + index as f32 * step
            } else {
                anchor.x
            };
            let left = centre - REWARD_CARD_WIDTH / 2.0;
            let right_most = (screen.max.x - REWARD_CARD_WIDTH).max(screen.min.x);
            let top_most = (screen.max.y - REWARD_CARD_HEIGHT).max(screen.min.y);
            egui::pos2(
                left.clamp(screen.min.x, right_most),
                anchor.y.clamp(screen.min.y, top_most),
            )
        })
        .collect()
}

/// Side of the square button on an overlay card that adds its reward to the inventory, in
/// points.
const ADD_BUTTON_SIZE: f32 = 28.0;

/// Where the add button of the overlay card at `card` (its top-left corner) is: in the card's
/// top-right corner. The place is fixed, so it is known without laying out the card.
pub fn add_button_rect(card: egui::Pos2) -> egui::Rect {
    let margin = CardStyle::default().margin;
    egui::Rect::from_min_size(
        egui::pos2(
            card.x + REWARD_CARD_WIDTH - margin - ADD_BUTTON_SIZE,
            card.y + margin,
        ),
        egui::Vec2::splat(ADD_BUTTON_SIZE),
    )
}

/// The add button of each reward that has one, for overlay cards at `positions`: the index of
/// the reward and the button in the coordinates of the positions. Only parts of a prime set are
/// counted in the inventory, so only they have a button.
pub fn add_button_rects(rewards: &[Reward], positions: &[egui::Pos2]) -> Vec<(usize, egui::Rect)> {
    rewards
        .iter()
        .zip(positions)
        .enumerate()
        .filter(|(_, (reward, _))| reward.ownership.is_some())
        .map(|(index, (_, position))| (index, add_button_rect(*position)))
        .collect()
}

/// Draws the add button of an overlay card over `rect`: a "+", lit while the mouse is on it
/// (`hovered`), or a "✓" once the reward was `added`.
///
/// It is only painted: the overlays take no clicks, [`RewardAdds`] is told about them.
fn add_button(ui: &egui::Ui, rect: egui::Rect, added: bool, hovered: bool) {
    let (fill, stroke, text, glyph) = if added {
        (palette::RAISED, palette::HAIRLINE, palette::GREEN, "✓")
    } else if hovered {
        (palette::GOLD, palette::GOLD, palette::ON_GOLD, "+")
    } else {
        (
            palette::RAISED_HOVER,
            palette::HAIRLINE_STRONG,
            palette::TEXT,
            "+",
        )
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        4.0,
        fill,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        theme::body(18.0),
        text,
    );
}

/// The add buttons of overlay cards: where their rewards are added, and the scan the rewards
/// are from.
pub struct AddButtons<'a> {
    pub adds: &'a RewardAdds,
    /// When the scan found the rewards.
    pub scan: Instant,
}

/// Draws each of `rewards` as an overlay card with its top-left corner at the matching
/// position, in the coordinates of `ui`. With `buttons`, the cards of prime parts get the
/// button that adds the part to the inventory, at [`add_button_rect`].
pub fn draw_placed_rewards(
    ui: &mut egui::Ui,
    rewards: &[Reward],
    positions: &[egui::Pos2],
    buttons: Option<&AddButtons<'_>>,
) {
    for (index, (reward, position)) in rewards.iter().zip(positions).enumerate() {
        let rect =
            egui::Rect::from_min_size(*position, egui::vec2(REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT));
        let buttons = buttons.filter(|_| reward.ownership.is_some());
        ui.push_id(index, |ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                reward_card(
                    ui,
                    reward,
                    RewardListStyle::Overlay,
                    None,
                    buttons.is_some(),
                );
            });
        });
        if let Some(buttons) = buttons {
            add_button(
                ui,
                add_button_rect(*position),
                buttons.adds.is_added(buttons.scan, index),
                buttons.adds.is_hovered(buttons.scan, index),
            );
        }
    }
}

/// Draw rewards as cards in the main window, as many per row as fit.
///
/// With an `inventory`, rewards that belong to a prime set get buttons to change the owned count.
pub fn draw_reward_list(ui: &mut egui::Ui, rewards: &[Reward], inventory: Option<&InventoryState>) {
    let spacing = 8.0;
    let columns = ((ui.available_width() + spacing) / (REWARD_CARD_WIDTH + spacing))
        .floor()
        .clamp(1.0, 4.0) as usize;
    for (row_index, row) in rewards.chunks(columns).enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            for (index, reward) in row.iter().enumerate() {
                ui.push_id(row_index * columns + index, |ui| {
                    reward_card(ui, reward, RewardListStyle::MainWindow, inventory, false);
                });
            }
        });
        ui.add_space(spacing);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RewardListStyle {
    Overlay,
    MainWindow,
}

pub(crate) fn ownership_text(ownership: &Ownership) -> String {
    let mut text = format!("Owned {}/{}", ownership.owned, ownership.required);
    if ownership.set_mastered {
        text.push_str(" · Mastered");
    } else if ownership.is_needed() {
        text.push_str(" · NEEDED");
    }
    text
}

/// One reward: value first, then the name, then what the inventory says about it.
///
/// `add_button` keeps the place of the overlay's add button free (see [`add_button_rect`]).
fn reward_card(
    ui: &mut egui::Ui,
    reward: &Reward,
    style: RewardListStyle,
    inventory: Option<&InventoryState>,
    add_button: bool,
) {
    let mut card = if reward.is_best {
        CardStyle::highlighted(palette::GOLD)
    } else {
        CardStyle::default()
    };
    if style == RewardListStyle::Overlay {
        card = card.fill(palette::OVERLAY_FILL);
    }
    let inner_width = REWARD_CARD_WIDTH - 2.0 * card.margin;

    widgets::chamfer_card(ui, card, |ui| {
        ui.set_width(inner_width);
        ui.spacing_mut().item_spacing.y = 4.0;

        ui.horizontal(|ui| {
            let color = if reward.is_best {
                palette::GOLD
            } else {
                palette::TEXT
            };
            widgets::platinum(ui, reward.platinum, 26.0, color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if add_button {
                    ui.set_min_height(ADD_BUTTON_SIZE);
                    ui.add_space(ADD_BUTTON_SIZE + 6.0);
                }
                widgets::ducats(ui, reward.ducats, 14.0, palette::TEXT);
            });
        });

        ui.add(
            egui::Label::new(
                egui::RichText::new(&reward.name)
                    .font(theme::body(14.0))
                    .color(palette::TEXT),
            )
            .wrap(),
        );

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if reward.is_best {
                widgets::tag(ui, "Pick", Tone::Value);
            }
            if let Some(ownership) = &reward.ownership {
                if ownership.set_mastered {
                    widgets::tag(ui, "Mastered", Tone::Neutral);
                } else if ownership.is_needed() {
                    widgets::tag(ui, "Needed", Tone::Needed);
                }
                ui.label(
                    egui::RichText::new(format!(
                        "owned {}/{}",
                        ownership.owned, ownership.required
                    ))
                    .font(theme::mono(12.0))
                    .color(palette::MUTED),
                );
            }
        });

        if !reward.set_info.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&reward.set_info)
                        .font(theme::body(12.0))
                        .color(palette::MUTED),
                )
                .truncate(),
            );
        }

        if let Some(inventory) = inventory {
            draw_inventory_buttons(ui, reward, inventory);
        }
    });
}

fn draw_inventory_buttons(ui: &mut egui::Ui, reward: &Reward, inventory: &InventoryState) {
    let Some(ownership) = &reward.ownership else {
        return;
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .add_enabled(ownership.owned > 0, egui::Button::new("−").small())
            .on_hover_text("Remove one from the inventory")
            .clicked()
        {
            inventory.update(|inventory| inventory.adjust(&reward.item_name, -1));
        }
        if ui
            .add(egui::Button::new("+").small())
            .on_hover_text("Add one to the inventory")
            .clicked()
        {
            inventory.update(|inventory| inventory.adjust(&reward.item_name, 1));
        }
        ui.label(
            egui::RichText::new("inventory")
                .font(theme::body(12.0))
                .color(palette::MUTED),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_pill_is_centred_on_screen() {
        let wide = status_pill_position(egui::vec2(2560.0, 1440.0));
        assert_eq!(wide, egui::pos2((2560.0 - STATUS_PILL_SIZE.x) / 2.0, 16.0));
        let tiny = status_pill_position(egui::vec2(300.0, 200.0));
        assert_eq!(tiny.x, 0.0);
    }

    #[test]
    fn cards_hang_centred_below_their_anchors() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let anchors = [egui::pos2(597.0, 491.0), egui::pos2(839.0, 491.0)];
        let positions = card_positions(&anchors, screen);
        assert_eq!(
            positions,
            vec![egui::pos2(497.0, 491.0), egui::pos2(739.0, 491.0)]
        );
    }

    #[test]
    fn crowded_cards_are_spread_around_their_middle() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        // Half UI scale: the names are 121 px apart, the cards 208.
        let anchors: Vec<_> = (0..4)
            .map(|index| egui::pos2(778.5 + 121.0 * index as f32, 515.0))
            .collect();
        let positions = card_positions(&anchors, screen);
        let step = REWARD_CARD_WIDTH + REWARD_CARD_GAP;
        for pair in positions.windows(2) {
            assert_eq!(pair[1].x - pair[0].x, step);
        }
        // Still centred where the names are.
        let middle = (positions[0].x + positions[3].x) / 2.0 + REWARD_CARD_WIDTH / 2.0;
        assert_eq!(middle, 960.0);
    }

    #[test]
    fn cards_stay_on_screen() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0));
        let positions = card_positions(&[egui::pos2(20.0, 500.0)], screen);
        assert_eq!(positions, vec![egui::pos2(0.0, 600.0 - REWARD_CARD_HEIGHT)]);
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

    fn reward(name: &str) -> Reward {
        Reward::named(name)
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
            rewards: vec![reward("Forma Blueprint")],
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

    fn prime_part(name: &str) -> Reward {
        Reward {
            ownership: Some(Ownership {
                owned: 0,
                required: 1,
                set_mastered: false,
            }),
            ..reward(name)
        }
    }

    #[test]
    fn add_button_is_inside_its_card() {
        let card = egui::pos2(497.0, 491.0);
        let card_rect =
            egui::Rect::from_min_size(card, egui::vec2(REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT));
        let button = add_button_rect(card);
        assert!(card_rect.contains_rect(button), "{button:?}");
        assert_eq!(button.size(), egui::Vec2::splat(ADD_BUTTON_SIZE));
    }

    #[test]
    fn only_prime_parts_have_an_add_button() {
        let rewards = [reward("Forma Blueprint"), prime_part("Afuris Prime Barrel")];
        let positions = [egui::pos2(0.0, 0.0), egui::pos2(242.0, 0.0)];
        assert_eq!(
            add_button_rects(&rewards, &positions),
            vec![(1, add_button_rect(positions[1]))]
        );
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
            rewards: vec![prime_part("Afuris Prime Barrel"), reward("Forma Blueprint")],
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

    #[test]
    fn test_set_rewards() {
        let mut state = OverlayState::new();
        let rewards = vec![Reward {
            platinum: 10.0,
            ducats: 15,
            is_best: true,
            ..Reward::named("Test Item")
        }];
        state.set_rewards(rewards.clone(), RewardPlacement::default(), Instant::now());
        assert_eq!(state.rewards, rewards);
    }

    #[test]
    fn ownership_text_marks_needed_and_mastered() {
        let mut ownership = Ownership {
            owned: 1,
            required: 2,
            set_mastered: false,
        };
        assert_eq!(ownership_text(&ownership), "Owned 1/2 · NEEDED");

        ownership.owned = 2;
        assert_eq!(ownership_text(&ownership), "Owned 2/2");

        ownership.set_mastered = true;
        assert_eq!(ownership_text(&ownership), "Owned 2/2 · Mastered");
    }

    #[test]
    fn refresh_ownership_uses_inventory() {
        use crate::inventory::Inventory;

        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = InventoryState::in_memory(Inventory::default());
        inventory.update(|inventory| inventory.adjust("Afuris Prime Barrel", 1));

        let mut rewards = vec![
            Reward::named("Afuris Prime Barrel"),
            Reward::named("Forma Blueprint"),
        ];
        refresh_ownership(&mut rewards, &db, &inventory);

        assert_eq!(
            rewards[0].ownership,
            Some(Ownership {
                owned: 1,
                required: 2,
                set_mastered: false
            })
        );
        assert_eq!(rewards[1].ownership, None);
    }
}
