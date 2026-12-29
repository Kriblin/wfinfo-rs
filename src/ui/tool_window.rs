//! The secondary windows of the app, such as the inventory.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use eframe::egui;

use crate::ui::theme::{Tone, palette, widgets};

/// A secondary window of the app and what it shows. It is closed until [`Self::open`].
pub struct ToolWindow<A> {
    id: &'static str,
    title: &'static str,
    size: [f32; 2],
    is_open: Arc<AtomicBool>,
    /// What the window shows. The window draws on its own, so this is shared with it.
    pub app: Arc<Mutex<A>>,
    draw: fn(&mut A, &mut egui::Ui),
}

impl<A: Send + 'static> ToolWindow<A> {
    /// A closed window titled `title`, of `size` points when it opens, that shows `app` with
    /// `draw`. `id` tells the windows apart.
    pub fn new(
        id: &'static str,
        title: &'static str,
        size: [f32; 2],
        app: A,
        draw: fn(&mut A, &mut egui::Ui),
    ) -> Self {
        Self {
            id,
            title,
            size,
            is_open: Arc::new(AtomicBool::new(false)),
            app: Arc::new(Mutex::new(app)),
            draw,
        }
    }

    /// Opens the window; it is shown from the next frame on.
    pub fn open(&self) {
        self.is_open.store(true, Ordering::SeqCst);
    }

    /// Shows the window while it is open. The window lays out its own panels on a filled
    /// background.
    pub fn show(&self, ctx: &egui::Context) {
        if !self.is_open.load(Ordering::SeqCst) {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(self.title)
            .with_inner_size(self.size);
        let title = self.title;
        let draw = self.draw;
        let is_open = Arc::clone(&self.is_open);
        let app = Arc::clone(&self.app);
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of(self.id),
            builder,
            move |viewport_ui, _class| {
                if viewport_ui
                    .ctx()
                    .input(|input| input.viewport().close_requested())
                {
                    is_open.store(false, Ordering::SeqCst);
                    viewport_ui.ctx().request_repaint();
                    return;
                }
                viewport_ui
                    .painter()
                    .rect_filled(viewport_ui.max_rect(), 0.0, palette::BG);
                match app.lock() {
                    Ok(mut app) => draw(&mut app, viewport_ui),
                    Err(_) => {
                        widgets::banner(
                            viewport_ui,
                            Tone::Error,
                            &format!("{title} is unavailable after an internal error."),
                        );
                    }
                }
            },
        );
    }
}
