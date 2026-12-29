use std::{
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, sleep},
    time::{Duration, Instant},
};

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use log::{debug, error, info, warn};

use super::{
    log_tail::{LogTail, TailState},
    panic_message,
};
use crate::ui::{
    auto_add::{AutoAddState, ClickTracking},
    state::{SCREEN_TIMEOUT, ScanStatus},
};

/// Log lines that mean a relic reward screen is shown. One screen writes several of them.
const OPEN_MARKERS: [&str; 3] = [
    "Created /Lotus/Interface/ProjectionRewardChoice.swf",
    "Got rewards",
    "Pause countdown done",
];
/// Log line written when the reward screen closes.
const CLOSE_MARKER: &str = "Relic reward screen shut down";
/// Log lines written when a mission ends, after which WFinfo shows the auto add window.
const MISSION_END_MARKERS: [&str; 2] = ["MatchingService::EndSession", "Relic timer closed"];

/// What started a capture.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum CaptureTrigger {
    /// A reward screen was found in the game log.
    Automatic,
    /// The detection hotkey was pressed.
    Manual,
    /// The Snap-it hotkey was pressed on the inventory screen.
    SnapIt,
}

/// Whether a reward screen is open, according to the game log. Shared with the capture thread,
/// which uses it to decide whether a capture without rewards is worth retrying.
#[derive(Clone, Debug, Default)]
pub(super) struct RewardScreenState(Arc<AtomicBool>);

impl RewardScreenState {
    pub(super) fn is_open(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn set_open(&self, open: bool) {
        self.0.store(open, Ordering::SeqCst);
    }
}

/// Makes sure one reward screen starts only one capture.
///
/// A screen without a close line counts as closed after [`SCREEN_TIMEOUT`].
struct RewardScreenTracker {
    open_since: Option<Instant>,
    state: RewardScreenState,
    /// Shows the open screen in the UI.
    status: ScanStatus,
    /// Learns when the screen closes and the mission ends.
    auto_add: AutoAddState,
}

impl RewardScreenTracker {
    /// Returns true if this line should start a capture.
    fn on_line(&mut self, line: &str, now: Instant) -> bool {
        if line.contains(CLOSE_MARKER) {
            self.open_since = None;
            self.state.set_open(false);
            self.status.screen_closed();
            self.auto_add.screen_closed();
            return false;
        }
        if MISSION_END_MARKERS
            .iter()
            .any(|marker| line.contains(marker))
        {
            debug!("Mission ended: {line}");
            self.auto_add.mission_ended();
            return false;
        }
        if !OPEN_MARKERS.iter().any(|marker| line.contains(marker)) {
            return false;
        }

        let already_open = self
            .open_since
            .is_some_and(|since| now.saturating_duration_since(since) < SCREEN_TIMEOUT);
        if already_open {
            debug!("Reward screen already being handled, ignoring: {line}");
            return false;
        }
        self.open_since = Some(now);
        self.state.set_open(true);
        self.status.screen_opened(now);
        true
    }
}

/// How often the game log is read while it is there.
const TAIL_INTERVAL: Duration = Duration::from_millis(100);
/// How often a missing or unreadable game log is tried again.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// Reads the game log at `path` and sends a trigger for every reward screen in it.
///
/// The reading never stops: a log that is missing, unreadable or replaced is tried again, so
/// the app can be started before the game. `status` shows what the reader is doing.
pub(super) fn log_watcher(
    path: PathBuf,
    event_sender: mpsc::Sender<CaptureTrigger>,
    capture_delay_ms: u64,
    screen_state: RewardScreenState,
    status: &ScanStatus,
    auto_add: AutoAddState,
) {
    let thread_status = status.clone();
    let spawned = thread::Builder::new()
        .name("game-log".to_string())
        .spawn(move || {
            let status = thread_status;
            let mut tracker = RewardScreenTracker {
                open_since: None,
                state: screen_state,
                status: status.clone(),
                auto_add,
            };
            let mut tail = LogTail::new(path.clone());
            let mut shown: Option<TailState> = None;
            loop {
                // A panic must not end the reading or leave the status at "watching".
                let step = panic::catch_unwind(AssertUnwindSafe(|| {
                    let lines = tail.poll();
                    let now = Instant::now();
                    let mut triggered = false;
                    for line in &lines {
                        triggered |= tracker.on_line(line, now);
                    }
                    triggered
                }));
                let triggered = match step {
                    Ok(triggered) => triggered,
                    Err(payload) => {
                        error!("Reading the game log crashed: {}", panic_message(&*payload));
                        tail = LogTail::new(path.clone());
                        shown = None;
                        status.set_log_failed("Reading the game log crashed, trying again");
                        sleep(RETRY_INTERVAL);
                        continue;
                    }
                };

                if shown.as_ref() != Some(tail.state()) {
                    show_tail_state(&path, tail.state(), &status);
                    shown = Some(tail.state().clone());
                }

                if triggered {
                    info!("Detected, waiting for {capture_delay_ms} ms...");
                    let event_sender = event_sender.clone();
                    // Wait in a separate thread so the log is still read meanwhile.
                    thread::spawn(move || {
                        sleep(Duration::from_millis(capture_delay_ms));
                        if let Err(err) = event_sender.send(CaptureTrigger::Automatic) {
                            error!("Failed to send event: {err}");
                        }
                    });
                }

                sleep(if *tail.state() == TailState::Watching {
                    TAIL_INTERVAL
                } else {
                    RETRY_INTERVAL
                });
            }
        });
    if let Err(err) = spawned {
        error!("Failed to start the game log reader: {err}");
        status.set_log_failed(format!("Cannot start the log reader: {err}"));
    }
}

/// Logs a change of the reader's state and shows it in the UI.
fn show_tail_state(path: &Path, state: &TailState, status: &ScanStatus) {
    match state {
        TailState::Watching => {
            info!("Reading the game log {}", path.display());
            status.set_log_watching();
        }
        TailState::Missing => {
            info!("Game log {} not found, waiting for it", path.display());
            status.set_log_waiting();
        }
        TailState::Unreadable(err) => {
            error!("Cannot read the game log {}: {err}", path.display());
            status.set_log_failed(format!("Cannot read {}: {err}", path.display()));
        }
    }
}

/// Listens for left clicks anywhere on the screen and reports them to auto add, which uses
/// them to tell which reward was picked. Called once, when auto add is first enabled: the
/// listener cannot be stopped, and it ignores clicks while auto add is off.
///
/// rdev needs an X server (XWayland is enough, as the game runs there). If it cannot listen,
/// auto add selects the best pick instead.
pub(super) fn click_watcher(auto_add: AutoAddState) {
    thread::spawn(move || {
        let mut position = (0.0, 0.0);
        auto_add.set_click_tracking(ClickTracking::Active);
        let listener = auto_add.clone();
        let result = rdev::listen(move |event| match event.event_type {
            rdev::EventType::MouseMove { x, y } => position = (x, y),
            rdev::EventType::ButtonPress(rdev::Button::Left) => {
                listener.click(position.0, position.1, Instant::now());
            }
            _ => {}
        });
        if let Err(err) = result {
            warn!("Cannot listen for clicks, auto add selects the best pick: {err:?}");
            auto_add.set_click_tracking(ClickTracking::Unavailable(format!("{err:?}")));
        }
    });
}

/// Registers the global hotkeys and sends the trigger bound to each one when it is pressed.
///
/// Call this on the thread that runs the UI event loop, and keep the returned manager alive
/// while the loop runs: dropping it unregisters the hotkeys. On Windows a press arrives as a
/// message to a hidden window of the thread that created the manager, so that thread must
/// handle its messages, which the UI event loop does (macOS also needs the main thread).
/// Returns `None` if no hotkey could be registered.
#[must_use = "dropping the manager unregisters the hotkeys"]
pub(super) fn hotkey_watcher(
    hotkeys: Vec<(HotKey, CaptureTrigger)>,
    event_sender: mpsc::Sender<CaptureTrigger>,
) -> Option<GlobalHotKeyManager> {
    debug!("Watching hotkeys: {hotkeys:?}");
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(err) => {
            error!("Failed to create hotkey manager: {err}");
            return None;
        }
    };

    // A hotkey that cannot be registered (e.g. taken by another program) does not stop the
    // others from working.
    let registered: Vec<(u32, CaptureTrigger)> = hotkeys
        .into_iter()
        .filter_map(|(hotkey, trigger)| match manager.register(hotkey) {
            Ok(()) => Some((hotkey.id(), trigger)),
            Err(err) => {
                error!("Failed to register hotkey {hotkey:?}: {err}");
                None
            }
        })
        .collect();
    if registered.is_empty() {
        return None;
    }

    thread::spawn(move || {
        while let Ok(event) = GlobalHotKeyEvent::receiver().recv() {
            debug!("Hotkey event: {event:?}");
            if event.state != HotKeyState::Pressed {
                continue;
            }
            let Some(&(_, trigger)) = registered.iter().find(|(id, _)| *id == event.id) else {
                continue;
            };
            if let Err(err) = event_sender.send(trigger) {
                error!("Failed to send event: {err}");
            }
        }
    });
    Some(manager)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::state::ScanStage;

    const CREATED: &str = "781.183 Sys [Info]: Created /Lotus/Interface/ProjectionRewardChoice.swf";
    const GOT_REWARDS: &str = "781.586 Script [Info]: ProjectionRewardChoice.lua: Got rewards";
    const COUNTDOWN_DONE: &str =
        "796.587 Script [Info]: ProjectionRewardChoice.lua: Selection countdown done";
    const SHUT_DOWN: &str =
        "796.587 Script [Info]: ProjectionRewardChoice.lua: Relic reward screen shut down";

    impl Default for RewardScreenTracker {
        fn default() -> Self {
            Self {
                open_since: None,
                state: RewardScreenState::default(),
                status: ScanStatus::default(),
                auto_add: AutoAddState::new(true, |_| {}),
            }
        }
    }

    fn triggers(tracker: &mut RewardScreenTracker, lines: &[&str], now: Instant) -> usize {
        lines
            .iter()
            .filter(|line| tracker.on_line(line, now))
            .count()
    }

    #[test]
    fn one_reward_screen_triggers_once() {
        let mut tracker = RewardScreenTracker::default();
        let start = Instant::now();

        assert_eq!(triggers(&mut tracker, &[CREATED], start), 1);
        // The rest of the screen arrives in a late batch, 15 s later.
        let late = start + Duration::from_secs(15);
        assert_eq!(
            triggers(
                &mut tracker,
                &[GOT_REWARDS, COUNTDOWN_DONE, SHUT_DOWN],
                late
            ),
            0
        );

        // The next screen triggers again.
        let next = late + Duration::from_secs(60);
        assert_eq!(triggers(&mut tracker, &[CREATED, GOT_REWARDS], next), 1);
    }

    #[test]
    fn shared_state_follows_the_screen() {
        let mut tracker = RewardScreenTracker::default();
        let state = tracker.state.clone();
        let status = tracker.status.clone();
        let now = Instant::now();
        assert!(!state.is_open());
        assert_eq!(status.view(now).stage, ScanStage::Waiting);

        tracker.on_line(CREATED, now);
        assert!(state.is_open());
        assert_eq!(status.view(now).stage, ScanStage::Screen);

        tracker.on_line(SHUT_DOWN, now);
        assert!(!state.is_open());
        assert_eq!(status.view(now).stage, ScanStage::Waiting);
    }

    #[test]
    fn open_screen_times_out_without_close_line() {
        let mut tracker = RewardScreenTracker::default();
        let start = Instant::now();

        assert!(tracker.on_line(CREATED, start));
        assert!(!tracker.on_line(GOT_REWARDS, start + Duration::from_secs(15)));
        assert!(tracker.on_line(GOT_REWARDS, start + Duration::from_secs(31)));
    }

    #[test]
    fn mission_end_is_passed_to_auto_add() {
        use crate::{
            capture::source::CaptureOrigin,
            ui::{auto_add::RewardScreen, overlay::Reward},
        };

        let mut tracker = RewardScreenTracker::default();
        let auto_add = tracker.auto_add.clone();
        let now = Instant::now();
        let reward = Reward {
            name: "Afuris Prime Barrel".to_string(),
            item_name: "Afuris Prime Barrel".to_string(),
            ownership: None,
            platinum: 0.0,
            ducats: 0,
            is_best: true,
            set_info: String::new(),
            slot: 0,
        };
        let screen = RewardScreen {
            origin: CaptureOrigin::default(),
            width: 1920,
            height: 1080,
            slot_count: 4,
            ui_scaling: 1.0,
        };

        tracker.on_line(CREATED, now);
        auto_add.record(vec![reward], screen, now);
        tracker.on_line(SHUT_DOWN, now);
        // The screen closed: a click on the first card no longer counts.
        auto_add.click(597.0, 300.0, now);
        assert_eq!(
            auto_add.entries()[0].selection,
            crate::ui::auto_add::Selection::Pick
        );

        assert!(!auto_add.take_pending_show());
        assert!(!tracker.on_line("1015.200 Net [Info]: MatchingService::EndSession", now));
        assert!(auto_add.take_pending_show());
    }

    #[test]
    fn unrelated_lines_do_not_trigger() {
        let mut tracker = RewardScreenTracker::default();
        let now = Instant::now();
        assert!(!tracker.on_line(
            "781.179 Sys [Info]: Created /Lotus/Interface/ProjectionsCountdown.swf",
            now
        ));
        assert!(!tracker.on_line(COUNTDOWN_DONE, now));
        assert!(tracker.open_since.is_none());
    }
}
