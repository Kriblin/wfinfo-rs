use std::{
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, Frame};
use log::error;

use crate::input;

/// Shows a window that turns red for `timeout` seconds after the ability key is pressed.
///
/// # Errors
///
/// Returns an error if the window cannot be created.
pub fn run(arguments: Arguments) -> anyhow::Result<()> {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "Warframe Ability Timer",
        options,
        Box::new(|_cc| Ok(Box::<MyApp>::new(MyApp::new(arguments)))),
    )?;
    Ok(())
}

/// Arguments of `wfinfo-rs ability-timer`; the help text is on [`crate::config::Command`].
#[derive(clap::Args, Debug, Clone, Copy, PartialEq)]
pub struct Arguments {
    /// Which ability key to look out for
    #[arg(value_enum)]
    pub ability_key: AbilityKey,
    /// Minimum time between ability uses without angering Simaris
    pub timeout: f32,
}

/// The ability keys 1–4; clap rejects any other value.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbilityKey {
    #[value(name = "1")]
    One,
    #[value(name = "2")]
    Two,
    #[value(name = "3")]
    Three,
    #[value(name = "4")]
    Four,
}

impl AbilityKey {
    /// The digit on the key.
    fn digit(self) -> u8 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Three => 3,
            Self::Four => 4,
        }
    }
}

struct MyApp {
    timeout: Duration,
    /// The digit on the ability key.
    key: u8,

    last_activated: Option<Instant>,

    /// The digits of the pressed number keys.
    event_receiver: mpsc::Receiver<u8>,
    _listener: JoinHandle<()>,
}

impl MyApp {
    fn new(arguments: Arguments) -> Self {
        let (event_sender, event_receiver) = mpsc::channel();
        let listener = thread::spawn(move || {
            // A failed send only means the window, and with it the receiver, is gone.
            if let Err(err) = input::listen_digit_keys(move |digit| {
                let _ = event_sender.send(digit);
            }) {
                error!("Could not listen for key presses: {err:#}");
            }
        });

        Self {
            key: arguments.ability_key.digit(),
            timeout: Duration::from_secs_f32(arguments.timeout),
            last_activated: Default::default(),
            event_receiver,
            _listener: listener,
        }
    }
}

impl eframe::App for MyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint();

        while let Ok(digit) = self.event_receiver.try_recv() {
            if digit == self.key {
                self.last_activated = Some(Instant::now());
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let color = if self
            .last_activated
            .is_some_and(|last_activated| last_activated.elapsed() < self.timeout)
        {
            Color32::RED
        } else {
            Color32::GREEN
        };

        let frame = Frame::default().fill(color).inner_margin(4.0);
        frame.show(ui, |_ui| {});
    }
}
