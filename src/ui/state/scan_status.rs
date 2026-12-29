//! The state of the reward scan, as the status pill and the main window show it.

use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use eframe::egui;

use crate::ui::theme::Tone;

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
        all(not(test), not(free_unix)),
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
