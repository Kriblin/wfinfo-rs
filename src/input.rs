//! Mouse and key presses anywhere on the screen, also while another window has the focus.
//!
//! Each listener asks the system only for what its caller uses: the mouse for auto add and the
//! add buttons of the overlay, the digit keys for the ability timer.

/// What [`listen_mouse`] reports. Positions are in the pixels of the X screen, from its top
/// left corner (on Windows: of the desktop).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseEvent {
    Moved { x: f64, y: f64 },
    LeftPressed { x: f64, y: f64 },
}

/// Calls `on_event` for every move and left click of the mouse. Blocks the thread for as long
/// as the listener runs; it cannot be stopped.
///
/// On Linux and the BSDs this needs an X server with the RECORD extension. XWayland is enough:
/// it sees the mouse while it is over one of its windows, such as the game.
///
/// # Errors
/// Fails if the system does not let the program listen, or stops it.
pub fn listen_mouse(on_event: impl FnMut(MouseEvent) + 'static) -> anyhow::Result<()> {
    backend::listen_mouse(on_event)
}

/// Calls `on_press` with the digit of every pressed key of the number row (not the number pad).
/// Blocks the thread for as long as the listener runs; it cannot be stopped.
///
/// # Errors
/// Fails if the system does not let the program listen, or stops it.
pub fn listen_digit_keys(on_press: impl FnMut(u8) + 'static) -> anyhow::Result<()> {
    backend::listen_digit_keys(on_press)
}

/// The X RECORD extension, over two connections of their own as the extension asks for: one
/// that owns the recording and one that the recorded events arrive on.
#[cfg(free_unix)]
mod backend {
    use anyhow::{Context as _, bail};
    use x11rb::{
        connection::{Connection as _, RequestConnection as _},
        protocol::{
            record::{self, ConnectionExt as _},
            xproto,
        },
        x11_utils::TryParse as _,
    };

    use super::MouseEvent;

    /// The reply category of events that come from the X server.
    const FROM_SERVER: u8 = 0;
    /// Every core event is this long.
    const EVENT_LENGTH: usize = 32;
    const LEFT_BUTTON: xproto::Button = 1;
    /// The key codes of the number row, `1` to `9` and then `0`. They are those of the evdev
    /// keyboard driver, which every current X server uses, XWayland included.
    const FIRST_DIGIT_KEYCODE: xproto::Keycode = 10;

    pub(super) fn listen_mouse(mut on_event: impl FnMut(MouseEvent)) -> anyhow::Result<()> {
        // Button presses, button releases and moves.
        record(
            xproto::BUTTON_PRESS_EVENT,
            xproto::MOTION_NOTIFY_EVENT,
            |event| {
                if let Some(event) = mouse_event(event) {
                    on_event(event);
                }
            },
        )
    }

    pub(super) fn listen_digit_keys(mut on_press: impl FnMut(u8)) -> anyhow::Result<()> {
        record(xproto::KEY_PRESS_EVENT, xproto::KEY_PRESS_EVENT, |event| {
            if let Some(digit) = pressed_digit(event) {
                on_press(digit);
            }
        })
    }

    /// Records the device events with codes from `first` to `last` and passes each one on as
    /// it came over the wire. Returns only with an error.
    fn record(first: u8, last: u8, mut on_event: impl FnMut(&[u8])) -> anyhow::Result<()> {
        let (control, _) = x11rb::connect(None).context("cannot connect to the X server")?;
        let (data, _) = x11rb::connect(None).context("cannot connect to the X server")?;
        control
            .extension_information(record::X11_EXTENSION_NAME)
            .context("cannot ask the X server for its extensions")?
            .context("the X server has no RECORD extension")?;

        let context = control.generate_id().context("no free X id")?;
        let range = record::Range {
            device_events: record::Range8 { first, last },
            ..Default::default()
        };
        // Device events are not tied to a client, so which clients are named does not matter.
        control
            .record_create_context(context, 0, &[record::CS::ALL_CLIENTS.into()], &[range])
            .context("cannot send to the X server")?
            .check()
            .context("the X server refused to record")?;

        // `control` must stay open: the server drops the recording with it.
        let replies = data
            .record_enable_context(context)
            .context("cannot send to the X server")?;
        for reply in replies {
            let reply = reply.context("the X server stopped the recording")?;
            if reply.category == FROM_SERVER {
                let (events, _) = reply.data.as_chunks::<EVENT_LENGTH>();
                for event in events {
                    on_event(event);
                }
            }
        }
        bail!("the X server ended the recording")
    }

    /// A recorded event as a move or a left click; `None` for anything else.
    fn mouse_event(event: &[u8]) -> Option<MouseEvent> {
        // Button and motion events have the same layout.
        let (event, _) = xproto::ButtonPressEvent::try_parse(event).ok()?;
        let (x, y) = (f64::from(event.root_x), f64::from(event.root_y));
        match event.response_type {
            xproto::MOTION_NOTIFY_EVENT => Some(MouseEvent::Moved { x, y }),
            xproto::BUTTON_PRESS_EVENT if event.detail == LEFT_BUTTON => {
                Some(MouseEvent::LeftPressed { x, y })
            }
            _ => None,
        }
    }

    /// The digit of a recorded press of a number-row key; `None` for anything else.
    fn pressed_digit(event: &[u8]) -> Option<u8> {
        let (event, _) = xproto::KeyPressEvent::try_parse(event).ok()?;
        if event.response_type != xproto::KEY_PRESS_EVENT {
            return None;
        }
        match event.detail.checked_sub(FIRST_DIGIT_KEYCODE)? {
            9 => Some(0),
            index @ 0..9 => Some(index + 1),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A core input event as the X server sends it, at root position (`x`, `y`).
        fn wire_event(code: u8, detail: u8, x: i16, y: i16) -> [u8; EVENT_LENGTH] {
            let mut event = [0; EVENT_LENGTH];
            event[0] = code;
            event[1] = detail;
            event[20..22].copy_from_slice(&x.to_ne_bytes());
            event[22..24].copy_from_slice(&y.to_ne_bytes());
            event
        }

        #[test]
        fn moves_and_left_clicks_carry_the_root_position() {
            let moved = wire_event(xproto::MOTION_NOTIFY_EVENT, 0, 1920, -3);
            assert_eq!(
                mouse_event(&moved),
                Some(MouseEvent::Moved { x: 1920.0, y: -3.0 })
            );
            let pressed = wire_event(xproto::BUTTON_PRESS_EVENT, LEFT_BUTTON, 7, 2160);
            assert_eq!(
                mouse_event(&pressed),
                Some(MouseEvent::LeftPressed { x: 7.0, y: 2160.0 })
            );
        }

        #[test]
        fn other_buttons_and_releases_are_ignored() {
            // Right button, wheel up, and the release of the left button.
            assert_eq!(
                mouse_event(&wire_event(xproto::BUTTON_PRESS_EVENT, 3, 1, 1)),
                None
            );
            assert_eq!(
                mouse_event(&wire_event(xproto::BUTTON_PRESS_EVENT, 4, 1, 1)),
                None
            );
            assert_eq!(
                mouse_event(&wire_event(xproto::BUTTON_RELEASE_EVENT, LEFT_BUTTON, 1, 1)),
                None
            );
            assert_eq!(mouse_event(&[0; 8]), None);
        }

        #[test]
        fn number_row_keys_give_their_digit() {
            let digit =
                |keycode| pressed_digit(&wire_event(xproto::KEY_PRESS_EVENT, keycode, 0, 0));
            assert_eq!(digit(10), Some(1));
            assert_eq!(digit(13), Some(4));
            assert_eq!(digit(18), Some(9));
            assert_eq!(digit(19), Some(0));
            // Escape, minus, and a key of the number pad.
            assert_eq!(digit(9), None);
            assert_eq!(digit(20), None);
            assert_eq!(digit(87), None);
            // The release of the `1` key.
            assert_eq!(
                pressed_digit(&wire_event(xproto::KEY_RELEASE_EVENT, 10, 0, 0)),
                None
            );
        }
    }
}

/// Windows and macOS: rdev, which installs the system's input hook.
#[cfg(not(free_unix))]
mod backend {
    use anyhow::anyhow;
    use rdev::{Button, EventType, Key};

    use super::MouseEvent;

    pub(super) fn listen_mouse(
        mut on_event: impl FnMut(MouseEvent) + 'static,
    ) -> anyhow::Result<()> {
        // A press carries no position, so it is that of the last move.
        let mut position = (0.0, 0.0);
        listen(move |event| match event {
            EventType::MouseMove { x, y } => {
                position = (x, y);
                on_event(MouseEvent::Moved { x, y });
            }
            EventType::ButtonPress(Button::Left) => on_event(MouseEvent::LeftPressed {
                x: position.0,
                y: position.1,
            }),
            _ => {}
        })
    }

    pub(super) fn listen_digit_keys(mut on_press: impl FnMut(u8) + 'static) -> anyhow::Result<()> {
        listen(move |event| {
            let EventType::KeyPress(key) = event else {
                return;
            };
            let digit = match key {
                Key::Num0 => 0,
                Key::Num1 => 1,
                Key::Num2 => 2,
                Key::Num3 => 3,
                Key::Num4 => 4,
                Key::Num5 => 5,
                Key::Num6 => 6,
                Key::Num7 => 7,
                Key::Num8 => 8,
                Key::Num9 => 9,
                _ => return,
            };
            on_press(digit);
        })
    }

    fn listen(mut on_event: impl FnMut(EventType) + 'static) -> anyhow::Result<()> {
        rdev::listen(move |event| on_event(event.event_type))
            .map_err(|err| anyhow!("the system input hook failed: {err:?}"))
    }
}
