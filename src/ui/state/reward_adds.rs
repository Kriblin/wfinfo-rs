//! The add buttons of the overlay reward cards: where they are, and what a click on one does.

use std::{
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::Instant,
};

use eframe::egui;

use super::InventoryState;

/// The add button of one overlay reward card, where it is on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct AddTarget {
    /// The place of the reward in its scan.
    pub index: usize,
    /// The part the button adds.
    pub item_name: String,
    /// The button, in X pixels: the coordinates the mouse is reported in.
    pub rect: egui::Rect,
}

/// The add buttons that are on the screen.
#[derive(Debug)]
struct ShownTargets {
    /// When the scan found the rewards; it tells the scans apart.
    scan: Instant,
    /// When the cards go away. Clicks after that are not for them.
    until: Instant,
    targets: Vec<AddTarget>,
}

#[derive(Debug, Default)]
struct AddsInner {
    /// The scan whose rewards were added, and which of them, by their place in the scan.
    added: Option<(Instant, Vec<usize>)>,
    shown: Option<ShownTargets>,
    /// Where the mouse was seen last, in X pixels.
    pointer: Option<egui::Pos2>,
    /// The reward of the shown scan whose button the mouse is on.
    hovered: Option<usize>,
}

impl AddsInner {
    /// The shown button at `pos`, if its cards are still there at `now`.
    fn target_at(&self, pos: egui::Pos2, now: Instant) -> Option<(Instant, &AddTarget)> {
        let shown = self.shown.as_ref().filter(|shown| now < shown.until)?;
        let target = shown
            .targets
            .iter()
            .find(|target| target.rect.contains(pos))?;
        Some((shown.scan, target))
    }

    /// Works out which button the mouse is on. Returns whether that changed.
    fn update_hover(&mut self, now: Instant) -> bool {
        let hovered = self
            .pointer
            .and_then(|pos| self.target_at(pos, now))
            .map(|(_, target)| target.index);
        let changed = hovered != self.hovered;
        self.hovered = hovered;
        changed
    }
}

/// A function called when what the add buttons show changes.
struct AddsListener(Box<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for AddsListener {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AddsListener")
    }
}

/// Adds rewards to the inventory from the "+" button on their overlay card.
///
/// The overlays let every click through to the game, and the game keeps the mouse to itself
/// while it has the focus, so a button cannot take clicks like a normal one. Instead the
/// overlay that draws the buttons says where they are ([`Self::show_buttons`]), and the global
/// mouse listener reports moves and clicks ([`Self::pointer_moved`], [`Self::click`]). A click
/// on a button therefore also reaches the game, where the cards are over nothing that reacts.
///
/// A reward is added once per scan: a second click on its button does nothing, so a double click
/// counts one part.
#[derive(Clone, Debug)]
pub struct RewardAdds {
    inventory: InventoryState,
    inner: Arc<Mutex<AddsInner>>,
    repaint: Arc<OnceLock<egui::Context>>,
    listeners: Arc<Mutex<Vec<AddsListener>>>,
}

impl RewardAdds {
    pub fn new(inventory: InventoryState) -> Self {
        Self {
            inventory,
            inner: Arc::default(),
            repaint: Arc::default(),
            listeners: Arc::default(),
        }
    }

    /// Repaints `ctx` on every change, so the main window shows the new count and sends it to
    /// the overlays.
    pub fn attach(&self, ctx: egui::Context) {
        let _ = self.repaint.set(ctx);
    }

    /// Calls `listener` when a button has to be drawn again, from the thread that changed it.
    #[cfg_attr(
        all(not(test), not(free_unix)),
        expect(
            dead_code,
            reason = "only the Wayland layer-shell overlay and the tests use it"
        )
    )]
    pub fn on_change(&self, listener: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push(AddsListener(Box::new(listener)));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AddsInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
        if let Ok(listeners) = self.listeners.lock() {
            for listener in listeners.iter() {
                (listener.0)();
            }
        }
    }

    /// The buttons of the scan at `scan` are on the screen at `targets`, until `until`.
    pub fn show_buttons(&self, scan: Instant, until: Instant, targets: Vec<AddTarget>) {
        let changed = {
            let mut inner = self.lock();
            inner.shown = Some(ShownTargets {
                scan,
                until,
                targets,
            });
            inner.update_hover(Instant::now())
        };
        if changed {
            self.changed();
        }
    }

    /// No buttons are on the screen.
    pub fn hide_buttons(&self) {
        let mut inner = self.lock();
        inner.shown = None;
        inner.hovered = None;
    }

    /// The mouse is at `(x, y)`, in X pixels.
    pub fn pointer_moved(&self, x: f64, y: f64) {
        let changed = {
            let mut inner = self.lock();
            inner.pointer = Some(egui::pos2(x as f32, y as f32));
            inner.update_hover(Instant::now())
        };
        if changed {
            self.changed();
        }
    }

    /// A left click at `(x, y)`, in X pixels, at `now`. On a button, it adds the button's reward.
    /// Returns whether a reward was added.
    pub fn click(&self, x: f64, y: f64, now: Instant) -> bool {
        let hit = self
            .lock()
            .target_at(egui::pos2(x as f32, y as f32), now)
            .map(|(scan, target)| (scan, target.index, target.item_name.clone()));
        hit.is_some_and(|(scan, index, item_name)| self.add(scan, index, &item_name))
    }

    /// Adds one `item_name` to the inventory for reward `index` of the scan at `scan`, unless
    /// that reward was added before. Returns whether it was added now.
    fn add(&self, scan: Instant, index: usize, item_name: &str) -> bool {
        {
            let mut inner = self.lock();
            if inner
                .added
                .as_ref()
                .is_none_or(|(added_scan, _)| *added_scan != scan)
            {
                inner.added = Some((scan, Vec::new()));
            }
            let Some((_, added)) = &mut inner.added else {
                return false;
            };
            if added.contains(&index) {
                return false;
            }
            added.push(index);
        }
        self.inventory
            .update(|inventory| inventory.adjust(item_name, 1));
        self.changed();
        true
    }

    /// Whether reward `index` of the scan at `scan` was added.
    pub fn is_added(&self, scan: Instant, index: usize) -> bool {
        self.lock()
            .added
            .as_ref()
            .is_some_and(|(added_scan, added)| *added_scan == scan && added.contains(&index))
    }

    /// Whether the mouse is on the button of reward `index` of the scan at `scan`.
    pub fn is_hovered(&self, scan: Instant, index: usize) -> bool {
        let inner = self.lock();
        inner.hovered == Some(index) && inner.shown.as_ref().is_some_and(|shown| shown.scan == scan)
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::atomic::Ordering, time::Duration};

    use super::*;
    use crate::inventory::Inventory;

    fn target(index: usize, x: f32) -> AddTarget {
        AddTarget {
            index,
            item_name: "Afuris Prime Barrel".to_string(),
            rect: egui::Rect::from_min_size(egui::pos2(x, 500.0), egui::vec2(28.0, 28.0)),
        }
    }

    fn owned(inventory: &InventoryState) -> u32 {
        inventory.read(|inventory| inventory.owned("Afuris Prime Barrel"))
    }

    #[test]
    fn click_on_a_button_adds_its_reward_once() {
        let inventory = InventoryState::in_memory(Inventory::default());
        let adds = RewardAdds::new(inventory.clone());
        let scan = Instant::now();
        let until = scan + Duration::from_secs(10);
        adds.show_buttons(scan, until, vec![target(0, 1000.0), target(2, 1300.0)]);

        // Beside the buttons.
        assert!(!adds.click(900.0, 510.0, scan));
        assert_eq!(owned(&inventory), 0);

        assert!(adds.click(1310.0, 510.0, scan));
        assert!(adds.is_added(scan, 2));
        assert!(!adds.is_added(scan, 0));
        assert_eq!(owned(&inventory), 1);

        // A double click counts one part; the other card still counts.
        assert!(!adds.click(1310.0, 510.0, scan));
        assert_eq!(owned(&inventory), 1);
        assert!(adds.click(1010.0, 510.0, scan));
        assert_eq!(owned(&inventory), 2);
    }

    #[test]
    fn clicks_count_only_while_the_buttons_are_shown() {
        let inventory = InventoryState::in_memory(Inventory::default());
        let adds = RewardAdds::new(inventory.clone());
        let scan = Instant::now();
        let until = scan + Duration::from_secs(10);

        assert!(!adds.click(1010.0, 510.0, scan));
        adds.show_buttons(scan, until, vec![target(0, 1000.0)]);
        assert!(!adds.click(1010.0, 510.0, until));
        adds.hide_buttons();
        assert!(!adds.click(1010.0, 510.0, scan));
        assert_eq!(owned(&inventory), 0);

        // The same card of the next scan can be added again.
        adds.show_buttons(scan, until, vec![target(0, 1000.0)]);
        assert!(adds.click(1010.0, 510.0, scan));
        let next = scan + Duration::from_secs(60);
        adds.show_buttons(
            next,
            next + Duration::from_secs(10),
            vec![target(0, 1000.0)],
        );
        assert!(!adds.is_added(next, 0));
        assert!(adds.click(1010.0, 510.0, next));
        assert_eq!(owned(&inventory), 2);
    }

    #[test]
    fn hover_follows_the_mouse_and_tells_the_overlay() {
        use std::sync::atomic::AtomicUsize;
        let adds = RewardAdds::new(InventoryState::in_memory(Inventory::default()));
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&changes);
        adds.on_change(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let scan = Instant::now();
        adds.show_buttons(
            scan,
            scan + Duration::from_secs(10),
            vec![target(0, 1000.0)],
        );
        assert!(!adds.is_hovered(scan, 0));

        adds.pointer_moved(1010.0, 510.0);
        assert!(adds.is_hovered(scan, 0));
        // Moving on the button changes nothing to draw.
        adds.pointer_moved(1012.0, 512.0);
        assert_eq!(changes.load(Ordering::SeqCst), 1);

        adds.pointer_moved(900.0, 510.0);
        assert!(!adds.is_hovered(scan, 0));
        assert_eq!(changes.load(Ordering::SeqCst), 2);

        // Buttons that appear under the mouse are hovered at once.
        adds.hide_buttons();
        adds.pointer_moved(1010.0, 510.0);
        adds.show_buttons(
            scan,
            scan + Duration::from_secs(10),
            vec![target(0, 1000.0)],
        );
        assert!(adds.is_hovered(scan, 0));
    }
}
