use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use eframe::egui;
use log::error;

use crate::{
    inventory::Inventory,
    ui::{overlay::Reward, theme::Tone},
};

#[derive(Debug, Default)]
pub struct LastCaptureState {
    rewards: Option<Vec<Reward>>,
}

impl LastCaptureState {
    pub fn update(&mut self, rewards: Vec<Reward>) {
        if !rewards.is_empty() {
            self.rewards = Some(rewards);
        }
    }

    pub fn rewards(&self) -> Option<&[Reward]> {
        self.rewards.as_deref()
    }

    pub fn rewards_mut(&mut self) -> Option<&mut [Reward]> {
        self.rewards.as_deref_mut()
    }
}

/// Inventory shared between the main window, the inventory window and the overlay.
///
/// Every change is saved right away. `revision` increases on each change, so views can tell
/// when derived data (such as reward ownership) has to be recomputed.
#[derive(Clone, Debug)]
pub struct InventoryState {
    inventory: Arc<Mutex<Inventory>>,
    /// The file changes are saved to. `None` if the inventory is not saved.
    path: Arc<Mutex<Option<PathBuf>>>,
    revision: Arc<AtomicU64>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl InventoryState {
    /// Inventory backed by the file at `path`.
    pub fn new(inventory: Inventory, path: PathBuf) -> Self {
        Self::build(inventory, Some(path))
    }

    /// Inventory that is never written to disk.
    pub fn in_memory(inventory: Inventory) -> Self {
        Self::build(inventory, None)
    }

    fn build(inventory: Inventory, path: Option<PathBuf>) -> Self {
        Self {
            inventory: Arc::new(Mutex::new(inventory)),
            path: Arc::new(Mutex::new(path)),
            revision: Arc::new(AtomicU64::new(0)),
            last_error: Arc::new(Mutex::new(None)),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&Inventory) -> R) -> R {
        let guard = self
            .inventory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&guard)
    }

    /// Applies `f` to the inventory and saves it if it changed.
    pub fn update<R>(&self, f: impl FnOnce(&mut Inventory) -> R) -> R {
        let mut guard = self
            .inventory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = guard.clone();
        let result = f(&mut guard);
        if *guard == before {
            return result;
        }
        self.revision.fetch_add(1, Ordering::SeqCst);

        if let Some(path) = self.path() {
            let save_result = guard.save(&path);
            drop(guard);
            let message = save_result.err().map(|err| {
                error!("Failed to save inventory: {err:#}");
                format!("Failed to save inventory: {err:#}")
            });
            if let Ok(mut last_error) = self.last_error.lock() {
                *last_error = message;
            }
        }
        result
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.path
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Shows `inventory`, loaded from `path`, from now on and saves changes there.
    pub fn replace(&self, inventory: Inventory, path: PathBuf) {
        *self
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = inventory;
        *self.path.lock().unwrap_or_else(PoisonError::into_inner) = Some(path);
        self.revision.fetch_add(1, Ordering::SeqCst);
        self.clear_error();
    }

    /// Shows an error in the UI, e.g. when the inventory file could not be loaded.
    pub fn set_error(&self, message: String) {
        if let Ok(mut last_error) = self.last_error.lock() {
            *last_error = Some(message);
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|error| error.clone())
    }

    /// Hides the last error until the next one.
    pub fn clear_error(&self) {
        if let Ok(mut last_error) = self.last_error.lock() {
            *last_error = None;
        }
    }
}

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
        all(
            not(test),
            not(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))
        ),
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

/// What started a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanKind {
    /// A reward screen was found in the game log.
    Reward,
    /// The detection hotkey was pressed.
    Manual,
    /// The Snap-it hotkey was pressed on the inventory screen.
    SnapIt,
}

/// How a scan ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanOutcome {
    /// This many rewards or parts were recognised.
    Found(usize),
    /// The screenshot was read, but nothing was recognised.
    Empty,
    /// The capture or the recognition failed.
    Failed(String),
}

/// The step of the detection pipeline the status is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanStage {
    Waiting,
    Screen,
    Scanning,
    Result,
}

/// What the status bar and the in-game pill show, derived from [`ScanStatus`].
#[derive(Clone, Debug, PartialEq)]
pub struct StatusView {
    pub stage: ScanStage,
    pub tone: Tone,
    pub glyph: &'static str,
    pub label: String,
    pub detail: String,
    /// Share of the reward selection time that is left, from 1 to 0, while a screen is open.
    pub countdown: Option<f32>,
    /// When this view changes on its own, such as a result expiring. `None` if it only
    /// changes through a new event.
    pub next_change: Option<Duration>,
}

impl StatusView {
    /// Whether the pill over the game should be shown.
    pub fn shows_in_game(&self) -> bool {
        self.stage != ScanStage::Waiting
    }
}

/// How long the reward screen lets the player choose.
pub const SELECTION_TIME: Duration = Duration::from_secs(15);
/// After this long without a close line, a reward screen is taken as closed.
pub const SCREEN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a scan result stays in the status.
pub const RESULT_HOLD: Duration = Duration::from_secs(4);
/// How often an animated countdown is repainted.
const COUNTDOWN_FRAME: Duration = Duration::from_millis(100);

/// Whether the game log is watched for reward screens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LogWatch {
    /// No game log is configured.
    #[default]
    NotSet,
    /// The game log is not there yet, e.g. the game has not been started. It is tried again.
    Waiting,
    Watching,
    /// The game log is there but cannot be read. It is tried again.
    Failed(String),
}

#[derive(Debug, Default)]
struct ScanStatusInner {
    log: LogWatch,
    screen_since: Option<Instant>,
    scanning: Option<(Instant, ScanKind)>,
    last: Option<(Instant, ScanKind, ScanOutcome)>,
}

/// Where detection is: watching, reward screen open, scanning, or a result.
///
/// Shared by the log watcher, the capture thread and the UI. Every change repaints the UI once
/// a context is attached, and calls the listeners added with [`Self::on_change`].
#[derive(Clone, Debug, Default)]
pub struct ScanStatus {
    inner: Arc<Mutex<ScanStatusInner>>,
    repaint: Arc<OnceLock<egui::Context>>,
    listeners: Arc<Mutex<Vec<ChangeListener>>>,
}

/// A function called on every change of a [`ScanStatus`].
struct ChangeListener(Box<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for ChangeListener {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ChangeListener")
    }
}

impl ScanStatus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Repaints `ctx` on every change.
    pub fn attach(&self, ctx: egui::Context) {
        let _ = self.repaint.set(ctx);
    }

    /// Calls `listener` on every change, from the thread that makes it.
    #[cfg_attr(
        all(
            not(test),
            not(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))
        ),
        expect(
            dead_code,
            reason = "only the Wayland layer-shell overlay and the tests use it"
        )
    )]
    pub fn on_change(&self, listener: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push(ChangeListener(Box::new(listener)));
        }
    }

    fn change(&self, f: impl FnOnce(&mut ScanStatusInner)) {
        if let Ok(mut inner) = self.inner.lock() {
            f(&mut inner);
        }
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
        if let Ok(listeners) = self.listeners.lock() {
            for listener in listeners.iter() {
                (listener.0)();
            }
        }
    }

    /// The game log is being watched, so reward screens are found automatically.
    pub fn set_log_watching(&self) {
        self.change(|inner| inner.log = LogWatch::Watching);
    }

    /// No game log is configured (anymore).
    pub fn set_log_not_set(&self) {
        self.change(|inner| inner.log = LogWatch::NotSet);
    }

    /// The game log does not exist yet; the reader waits for it.
    pub fn set_log_waiting(&self) {
        self.change(|inner| inner.log = LogWatch::Waiting);
    }

    /// The game log cannot be read; the reader keeps trying.
    pub fn set_log_failed(&self, error: impl Into<String>) {
        let error = error.into();
        self.change(|inner| inner.log = LogWatch::Failed(error));
    }

    pub fn screen_opened(&self, now: Instant) {
        self.change(|inner| inner.screen_since = Some(now));
    }

    pub fn screen_closed(&self) {
        self.change(|inner| inner.screen_since = None);
    }

    pub fn scanning(&self, kind: ScanKind, now: Instant) {
        self.change(|inner| inner.scanning = Some((now, kind)));
    }

    pub fn finished(&self, outcome: ScanOutcome, now: Instant) {
        self.change(|inner| {
            let kind = inner
                .scanning
                .take()
                .map_or(ScanKind::Manual, |(_, kind)| kind);
            inner.last = Some((now, kind, outcome));
        });
    }

    /// Whether the game log is read.
    pub fn log(&self) -> LogWatch {
        self.inner
            .lock()
            .map_or(LogWatch::NotSet, |inner| inner.log.clone())
    }

    pub fn view(&self, now: Instant) -> StatusView {
        let Ok(inner) = self.inner.lock() else {
            return StatusView {
                stage: ScanStage::Waiting,
                tone: Tone::Error,
                glyph: "✕",
                label: "STATUS UNAVAILABLE".to_string(),
                detail: String::new(),
                countdown: None,
                next_change: None,
            };
        };
        status_view(&inner, now)
    }
}

fn status_view(inner: &ScanStatusInner, now: Instant) -> StatusView {
    let screen_age = inner
        .screen_since
        .map(|since| now.saturating_duration_since(since))
        .filter(|age| *age < SCREEN_TIMEOUT);
    let countdown = screen_age
        .filter(|age| *age < SELECTION_TIME)
        .map(|age| 1.0 - age.as_secs_f32() / SELECTION_TIME.as_secs_f32());
    let screen_expiry = screen_age.map(|age| SCREEN_TIMEOUT.saturating_sub(age));
    let animate = |other: Option<Duration>| {
        if countdown.is_some() {
            Some(COUNTDOWN_FRAME)
        } else {
            other
        }
    };

    if let Some((_, kind)) = inner.scanning {
        let (label, detail) = match kind {
            ScanKind::SnapIt => ("SNAP-IT", "Reading the inventory"),
            ScanKind::Reward | ScanKind::Manual => ("SCANNING", "Reading the reward screen"),
        };
        return StatusView {
            stage: ScanStage::Scanning,
            tone: Tone::Working,
            glyph: "◌",
            label: label.to_string(),
            detail: detail.to_string(),
            countdown,
            next_change: animate(screen_expiry),
        };
    }

    if let Some((at, kind, outcome)) = &inner.last {
        let age = now.saturating_duration_since(*at);
        // A reward scan of the open screen stays shown until the screen closes: no other scan
        // follows for it.
        let scanned_this_screen = *kind != ScanKind::SnapIt
            && screen_age.is_some()
            && inner.screen_since.is_some_and(|since| *at >= since);
        if age < RESULT_HOLD || scanned_this_screen {
            let parts = if *kind == ScanKind::SnapIt {
                "PART"
            } else {
                "REWARD"
            };
            let (tone, glyph, label, detail) = match outcome {
                ScanOutcome::Found(count) => (
                    Tone::Success,
                    "✓",
                    format!("{count} {parts}{}", if *count == 1 { "" } else { "S" }),
                    if *kind == ScanKind::SnapIt {
                        "See the Snap-it window".to_string()
                    } else {
                        "Values are on screen".to_string()
                    },
                ),
                ScanOutcome::Empty => (
                    Tone::Working,
                    "!",
                    format!("NO {parts}S FOUND"),
                    "Is the screen fully visible?".to_string(),
                ),
                ScanOutcome::Failed(message) => {
                    (Tone::Error, "✕", "SCAN FAILED".to_string(), message.clone())
                }
            };
            return StatusView {
                stage: ScanStage::Result,
                tone,
                glyph,
                label,
                detail,
                countdown,
                next_change: if scanned_this_screen {
                    animate(screen_expiry)
                } else {
                    animate(Some(RESULT_HOLD.saturating_sub(age)))
                },
            };
        }
    }

    if screen_age.is_some() {
        return StatusView {
            stage: ScanStage::Screen,
            tone: Tone::Value,
            glyph: "◆",
            label: "REWARD SCREEN".to_string(),
            detail: "Scan starts in a moment".to_string(),
            countdown,
            next_change: animate(screen_expiry),
        };
    }

    let (tone, label, detail) = match inner.log {
        LogWatch::Watching => (Tone::Neutral, "WATCHING", "Waiting for a reward screen"),
        LogWatch::NotSet => (
            Tone::Neutral,
            "HOTKEY ONLY",
            "Game log not set: scans start by hotkey",
        ),
        LogWatch::Waiting => (
            Tone::Neutral,
            "WAITING FOR GAME",
            "Game log not found yet: scans start by hotkey",
        ),
        LogWatch::Failed(_) => (
            Tone::Working,
            "LOG NOT WATCHED",
            "Game log unreadable, retrying: scans start by hotkey",
        ),
    };
    StatusView {
        stage: ScanStage::Waiting,
        tone,
        glyph: "●",
        label: label.to_string(),
        detail: detail.to_string(),
        countdown: None,
        next_change: None,
    }
}

/// A value that can be replaced while other threads use it.
///
/// [`Self::get`] gives the value of that moment; a holder keeps working with it until it asks
/// again, so one scan never sees two versions.
#[derive(Debug)]
pub struct Shared<T>(Arc<Mutex<Arc<T>>>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(Arc::new(value))))
    }

    pub fn get(&self) -> Arc<T> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn set(&self, value: T) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(value);
    }
}

#[derive(Clone, Debug, Default)]
pub struct WindowTitleState {
    title: Arc<Mutex<String>>,
}

impl WindowTitleState {
    pub fn new(initial: String) -> Self {
        Self {
            title: Arc::new(Mutex::new(initial)),
        }
    }

    pub fn get(&self) -> String {
        self.title.lock().map_or_default(|guard| guard.clone())
    }

    pub fn set(&self, value: String) {
        if let Ok(mut guard) = self.title.lock() {
            *guard = value;
        }
    }
}

#[derive(Clone, Debug)]
pub struct WindowCaptureState {
    status: Arc<Mutex<WindowCaptureStatus>>,
}

#[derive(Clone, Debug)]
struct WindowCaptureStatus {
    found: bool,
    window_title: String,
}

impl WindowCaptureState {
    pub fn new(initial_window: String) -> Self {
        Self {
            status: Arc::new(Mutex::new(WindowCaptureStatus {
                found: false,
                window_title: initial_window,
            })),
        }
    }

    pub fn set_found(&self, window_title: String) {
        self.set_status(true, window_title);
    }

    pub fn set_not_found(&self, window_title: String) {
        self.set_status(false, window_title);
    }

    /// Whether the window (or monitor) to capture was found.
    pub fn is_found(&self) -> bool {
        self.status.lock().is_ok_and(|status| status.found)
    }

    pub fn status_label(&self) -> String {
        self.status.lock().map_or_else(
            |_| "Capture status unavailable".to_string(),
            |status| {
                if status.found {
                    if status.window_title == "Primary Monitor" {
                        "Monitor Capture attached".to_string()
                    } else {
                        "Window Capture attached".to_string()
                    }
                } else {
                    format!("No Window '{}' found", status.window_title)
                }
            },
        )
    }

    fn set_status(&self, found: bool, window_title: String) {
        if let Ok(mut guard) = self.status.lock() {
            guard.found = found;
            guard.window_title = window_title;
        }
    }
}

pub struct MainUiState {
    pub scan: ScanStatus,
    pub last_error: Option<String>,
}

impl MainUiState {
    pub fn new(scan: ScanStatus) -> Self {
        Self {
            scan,
            last_error: None,
        }
    }

    pub fn open_settings(&mut self) {
        self.last_error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reward(name: &str) -> Reward {
        Reward {
            name: name.to_string(),
            item_name: name.to_string(),
            ownership: None,
            platinum: 10.0,
            ducats: 15,
            is_best: false,
            set_info: String::new(),
            slot: 0,
        }
    }

    #[test]
    fn last_capture_state_replaces_previous_rewards() {
        let mut state = LastCaptureState::default();
        assert!(state.rewards().is_none());

        state.update(vec![reward("First")]);
        state.update(vec![reward("Second")]);

        assert_eq!(state.rewards(), Some(&[reward("Second")][..]));
    }

    #[test]
    fn last_capture_state_ignores_empty_capture_without_previous_result() {
        let mut state = LastCaptureState::default();
        assert!(state.rewards().is_none());

        state.update(Vec::new());

        assert!(state.rewards().is_none());
    }

    #[test]
    fn last_capture_state_keeps_previous_result_after_empty_capture() {
        let mut state = LastCaptureState::default();
        state.update(vec![reward("Previous")]);

        state.update(Vec::new());

        assert_eq!(state.rewards(), Some(&[reward("Previous")][..]));
    }

    #[test]
    fn inventory_state_shares_changes_and_tracks_revision() {
        let state = InventoryState::in_memory(Inventory::default());
        let clone = state.clone();
        assert_eq!(state.revision(), 0);

        clone.update(|inventory| inventory.adjust("Afuris Prime Barrel", 1));
        assert_eq!(
            state.read(|inventory| inventory.owned("Afuris Prime Barrel")),
            1
        );
        assert_eq!(state.revision(), 1);

        // A no-op update does not bump the revision.
        state.update(|inventory| inventory.adjust("Afuris Prime Link", -1));
        assert_eq!(state.revision(), 1);
    }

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

    fn view_at(status: &ScanStatus, start: Instant, seconds: f32) -> StatusView {
        status.view(start + Duration::from_secs_f32(seconds))
    }

    #[test]
    fn scan_status_calls_its_listeners_on_every_change() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let status = ScanStatus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        status.on_change(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        status.screen_opened(Instant::now());
        status.screen_closed();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn scan_status_waits_until_a_screen_opens() {
        let status = ScanStatus::new();
        let now = Instant::now();
        let view = status.view(now);
        assert_eq!(view.stage, ScanStage::Waiting);
        assert_eq!(view.label, "HOTKEY ONLY");
        assert!(!view.shows_in_game());

        status.set_log_watching();
        assert_eq!(status.view(now).label, "WATCHING");
        assert_eq!(status.view(now).next_change, None);
        assert_eq!(status.log(), LogWatch::Watching);

        status.set_log_waiting();
        assert_eq!(status.view(now).label, "WAITING FOR GAME");
        assert_eq!(status.log(), LogWatch::Waiting);

        status.set_log_failed("Permission denied");
        let view = status.view(now);
        assert_eq!(view.label, "LOG NOT WATCHED");
        assert_eq!(view.tone, Tone::Working);
        assert_eq!(
            status.log(),
            LogWatch::Failed("Permission denied".to_string())
        );
    }

    #[test]
    fn scan_status_follows_a_reward_screen() {
        let status = ScanStatus::new();
        let start = Instant::now();

        status.screen_opened(start);
        let view = view_at(&status, start, 3.0);
        assert_eq!(view.stage, ScanStage::Screen);
        assert_eq!(view.tone, Tone::Value);
        assert!(view.shows_in_game());
        let countdown = view.countdown.unwrap();
        assert!((countdown - 0.8).abs() < 0.001, "{countdown}");

        status.scanning(ScanKind::Reward, start + Duration::from_secs(4));
        let view = view_at(&status, start, 4.5);
        assert_eq!(view.stage, ScanStage::Scanning);
        assert!(view.countdown.is_some());

        status.finished(ScanOutcome::Found(4), start + Duration::from_secs(5));
        let view = view_at(&status, start, 6.0);
        assert_eq!(view.stage, ScanStage::Result);
        assert_eq!(view.tone, Tone::Success);
        assert_eq!(view.label, "4 REWARDS");

        // The result stays while the screen is open, past the usual hold.
        let view = view_at(&status, start, 11.0);
        assert_eq!(view.stage, ScanStage::Result);
        assert_eq!(view.label, "4 REWARDS");
        assert!(view.next_change.is_some());
        status.screen_closed();
        assert_eq!(view_at(&status, start, 11.5).stage, ScanStage::Waiting);
    }

    #[test]
    fn scan_status_does_not_hold_an_earlier_result_for_a_new_screen() {
        let status = ScanStatus::new();
        let start = Instant::now();

        status.scanning(ScanKind::Manual, start);
        status.finished(ScanOutcome::Found(2), start);
        status.screen_opened(start + Duration::from_secs(1));

        assert_eq!(view_at(&status, start, 2.0).stage, ScanStage::Result);
        let view = view_at(&status, start, 5.0);
        assert_eq!(view.stage, ScanStage::Screen);
        assert_eq!(view.detail, "Scan starts in a moment");
    }

    #[test]
    fn scan_status_expires_a_screen_without_close_line() {
        let status = ScanStatus::new();
        let start = Instant::now();
        status.screen_opened(start);

        let view = view_at(&status, start, 20.0);
        assert_eq!(view.stage, ScanStage::Screen);
        assert_eq!(view.countdown, None, "the selection time is over");
        assert_eq!(view.next_change, Some(Duration::from_secs(10)));

        assert_eq!(view_at(&status, start, 30.0).stage, ScanStage::Waiting);
    }

    #[test]
    fn scan_status_reports_empty_and_failed_scans() {
        let status = ScanStatus::new();
        let start = Instant::now();

        status.scanning(ScanKind::SnapIt, start);
        assert_eq!(status.view(start).label, "SNAP-IT");
        status.finished(ScanOutcome::Found(1), start);
        assert_eq!(status.view(start).label, "1 PART");

        status.scanning(ScanKind::Manual, start);
        status.finished(ScanOutcome::Empty, start);
        let view = status.view(start);
        assert_eq!(view.tone, Tone::Working);
        assert_eq!(view.label, "NO REWARDS FOUND");

        status.finished(ScanOutcome::Failed("No window".to_string()), start);
        let view = status.view(start);
        assert_eq!(view.tone, Tone::Error);
        assert_eq!(view.detail, "No window");
        assert_eq!(view.next_change, Some(RESULT_HOLD));

        assert_eq!(view_at(&status, start, 4.0).stage, ScanStage::Waiting);
    }

    #[test]
    fn open_settings_clears_previous_error() {
        let mut state = MainUiState::new(ScanStatus::new());
        state.last_error = Some("previous".to_string());

        state.open_settings();

        assert!(state.last_error.is_none());
    }

    #[test]
    fn window_title_state_updates_across_clones() {
        let state = WindowTitleState::new("Warframe".to_string());
        let clone = state.clone();

        assert_eq!(state.get(), "Warframe");
        clone.set("Warframe Test".to_string());

        assert_eq!(state.get(), "Warframe Test");
        assert_eq!(clone.get(), "Warframe Test");
    }

    #[test]
    fn window_capture_state_reports_status() {
        let state = WindowCaptureState::new("Warframe".to_string());
        assert_eq!(state.status_label(), "No Window 'Warframe' found");

        state.set_found("Warframe".to_string());
        assert_eq!(state.status_label(), "Window Capture attached");

        state.set_found("Primary Monitor".to_string());
        assert_eq!(state.status_label(), "Monitor Capture attached");

        state.set_not_found("Warframe Test".to_string());
        assert_eq!(state.status_label(), "No Window 'Warframe Test' found");
    }

    #[test]
    fn replaced_inventory_is_shown_and_saved_to_its_file() {
        let state = InventoryState::in_memory(Inventory::default());
        let clone = state.clone();
        state.set_error("Failed to load inventory".to_string());
        let revision = state.revision();
        let path = std::env::temp_dir().join(format!(
            "wfinfo-rs-state-test-{}-inventory.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut other = Inventory::default();
        other.set_mastered("Titania Prime", true);

        state.replace(other.clone(), path.clone());

        assert_eq!(clone.read(Inventory::clone), other);
        assert_eq!(clone.path(), Some(path.clone()));
        assert!(clone.revision() > revision);
        assert_eq!(clone.last_error(), None);

        clone.update(|inventory| inventory.set_mastered("Titania Prime", false));
        assert!(path.exists(), "the change was not saved to the new file");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn shared_value_is_replaced_for_all_clones() {
        let shared = Shared::new(1);
        let clone = shared.clone();
        let held = clone.get();

        shared.set(2);

        assert_eq!(*clone.get(), 2);
        // A holder keeps the value it took.
        assert_eq!(*held, 1);
    }
}
