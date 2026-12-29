//! The live prices of the detail pane: what is read from the market, and the price history chart.

use std::collections::HashMap;

use eframe::egui;

use crate::{
    database::PrimeSet,
    market::{
        DailyStatistic, Fetched, HISTORY_DAYS, HistoryEntry, MarketHandle, PriceEntry, market_slug,
        service::StatusMessage,
    },
    ui::theme::{self, palette, widgets},
};

/// The warframe.market slugs of a set and its parts.
pub(super) fn set_slugs(set: &PrimeSet) -> impl Iterator<Item = String> + '_ {
    std::iter::once(set.name.as_str())
        .chain(set.parts.iter().map(|part| part.drop_name.as_str()))
        .map(market_slug)
}

/// What the detail pane needs from the market, copied out of its shared state.
pub(super) struct MarketInfo {
    pub(super) signed_in: bool,
    pub(super) message: Option<StatusMessage>,
    /// "Listed: 45p ×2" by item slug, for the items of the selected set.
    listed: HashMap<String, String>,
    /// Live prices by item slug, for the items of the selected set.
    prices: HashMap<String, PriceEntry>,
    /// Price history of the charted item.
    pub(super) history: Option<HistoryEntry>,
}

impl MarketInfo {
    pub(super) fn read(
        market: &MarketHandle,
        set: Option<&PrimeSet>,
        chart_slug: Option<&str>,
    ) -> Self {
        market.read(|state| {
            let mut listed = HashMap::new();
            let mut prices = HashMap::new();
            for slug in set.into_iter().flat_map(set_slugs) {
                let orders: Vec<String> = state
                    .sell_orders_for(&slug)
                    .map(|order| format!("{}p ×{}", order.platinum, order.quantity))
                    .collect();
                if !orders.is_empty() {
                    listed.insert(slug.clone(), format!("Listed: {}", orders.join(", ")));
                }
                if let Some(entry) = state.prices(&slug) {
                    prices.insert(slug, entry.clone());
                }
            }
            Self {
                signed_in: state.is_signed_in(),
                message: state.message.clone(),
                listed,
                prices,
                history: chart_slug.and_then(|slug| state.history(slug).cloned()),
            }
        })
    }

    pub(super) fn listing(&self, item_name: &str) -> Option<&str> {
        self.listed.get(&market_slug(item_name)).map(String::as_str)
    }

    pub(super) fn price(&self, item_name: &str) -> Option<&PriceEntry> {
        self.prices.get(&market_slug(item_name))
    }
}

/// "45p / 38p": the lowest sell and highest buy offer of online players. Highlighted when the
/// item's history is charted; returns true when clicked to chart it.
pub(super) fn live_price_label(
    ui: &mut egui::Ui,
    entry: Option<&PriceEntry>,
    charted: bool,
) -> bool {
    const HOVER: &str = "Lowest sell offer / highest buy offer of players online on \
                         warframe.market right now. Click to show the price history.";
    let response = match entry {
        None | Some(Fetched::Loading) => ui.spinner().on_hover_text("Loading live prices"),
        Some(Fetched::Failed { error, .. }) => ui
            .selectable_label(charted, egui::RichText::new("unavailable").weak())
            .on_hover_text(error),
        Some(Fetched::Loaded { value: top, .. }) => {
            let side =
                |price: Option<u32>| price.map_or_else(|| "–".to_string(), |p| format!("{p}p"));
            ui.selectable_label(
                charted,
                egui::RichText::new(format!(
                    "{} / {}",
                    side(top.best_sell()),
                    side(top.best_buy())
                ))
                .font(theme::mono(13.0)),
            )
            .on_hover_text(HOVER)
        }
    };
    response.clicked()
}

fn format_price(price: f32) -> String {
    format!("{price:.0}p")
}

/// The 7-day summary and graph of the charted item.
pub(super) fn draw_price_history(ui: &mut egui::Ui, item_name: &str, entry: Option<&HistoryEntry>) {
    widgets::section_label(ui, &format!("Last {HISTORY_DAYS} days"));
    ui.label(egui::RichText::new(item_name).color(palette::MUTED));
    match entry {
        None | Some(Fetched::Loading) => {
            ui.spinner();
        }
        Some(Fetched::Failed { error, .. }) => {
            ui.weak("Price history unavailable").on_hover_text(error);
        }
        Some(Fetched::Loaded { value: history, .. }) => match history.summary() {
            None => {
                ui.weak("No trades in this time.");
            }
            Some(summary) => {
                ui.horizontal_wrapped(|ui| {
                    for (label, price) in [
                        ("Low", summary.low),
                        ("Avg", summary.average),
                        ("Median", summary.median),
                        ("High", summary.high),
                    ] {
                        ui.label(egui::RichText::new(label).color(palette::MUTED));
                        ui.label(
                            egui::RichText::new(format_price(price))
                                .font(theme::mono(13.0))
                                .color(if label == "Median" {
                                    palette::GOLD
                                } else {
                                    palette::TEXT
                                }),
                        );
                    }
                    ui.weak(format!("· {} trades", summary.volume));
                })
                .response
                .on_hover_text(
                    "Completed trades on warframe.market. Avg is weighted by daily volume; \
                     Median is the median of the daily medians.",
                );
                draw_price_chart(ui, &history.days);
            }
        },
    }
}

/// A small graph: the daily low–high range as bars, the median and average as lines.
fn draw_price_chart(ui: &mut egui::Ui, days: &[DailyStatistic]) {
    const HEIGHT: f32 = 80.0;
    const MAX_WIDTH: f32 = 420.0;
    const PADDING: f32 = 8.0;
    let Some(first) = days.first() else {
        return;
    };

    let width = ui.available_width().clamp(120.0, MAX_WIDTH);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 3.0, visuals.extreme_bg_color);

    let low = days
        .iter()
        .map(|d| d.min_price)
        .fold(first.min_price, f32::min);
    let high = days
        .iter()
        .map(|d| d.max_price)
        .fold(first.max_price, f32::max);
    let span = (high - low).max(1.0);
    // Leave room on the left for the axis labels.
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(PADDING + 28.0, PADDING),
        rect.max - egui::vec2(PADDING, PADDING),
    );
    let x = |index: usize| {
        if days.len() == 1 {
            plot.center().x
        } else {
            plot.left() + plot.width() * index as f32 / (days.len() - 1) as f32
        }
    };
    let y = |price: f32| plot.bottom() - (price - low) / span * plot.height();

    let axis_font = theme::mono(10.0);
    let axis_color = visuals.weak_text_color();
    for (price, anchor) in [
        (high, egui::Align2::LEFT_TOP),
        (low, egui::Align2::LEFT_BOTTOM),
    ] {
        let pos = egui::pos2(rect.left() + 4.0, y(price));
        painter.text(
            pos,
            anchor,
            format_price(price),
            axis_font.clone(),
            axis_color,
        );
    }

    let range_color = palette::HAIRLINE_STRONG;
    let average_color = visuals.warn_fg_color;
    for (index, day) in days.iter().enumerate() {
        painter.line_segment(
            [
                egui::pos2(x(index), y(day.min_price)),
                egui::pos2(x(index), y(day.max_price)),
            ],
            egui::Stroke::new(5.0, range_color),
        );
    }
    let line = |price: fn(&DailyStatistic) -> f32| -> Vec<egui::Pos2> {
        days.iter()
            .enumerate()
            .map(|(index, day)| egui::pos2(x(index), y(price(day))))
            .collect()
    };
    painter.add(egui::Shape::line(
        line(|day| day.avg_price),
        egui::Stroke::new(1.5, average_color),
    ));
    painter.add(egui::Shape::line(
        line(|day| day.median),
        egui::Stroke::new(2.0, palette::GOLD),
    ));

    if let Some(pointer) = response.hover_pos() {
        let index = ((pointer.x - plot.left()) / plot.width() * (days.len() - 1) as f32)
            .round()
            .clamp(0.0, (days.len() - 1) as f32) as usize;
        let day = &days[index];
        painter.line_segment(
            [
                egui::pos2(x(index), plot.top()),
                egui::pos2(x(index), plot.bottom()),
            ],
            egui::Stroke::new(1.0, axis_color),
        );
        response.on_hover_ui_at_pointer(|ui| {
            ui.strong(day.date());
            egui::Grid::new("price-chart-tooltip").show(ui, |ui| {
                for (label, price) in [
                    ("Low", day.min_price),
                    ("Avg", day.avg_price),
                    ("Median", day.median),
                    ("High", day.max_price),
                ] {
                    ui.label(label);
                    ui.label(format_price(price));
                    ui.end_row();
                }
                ui.label("Trades");
                ui.label(day.volume.to_string());
                ui.end_row();
            });
        });
    }

    ui.horizontal(|ui| {
        ui.colored_label(palette::GOLD, "— median");
        ui.colored_label(average_color, "— average");
        ui.colored_label(range_color, "▮ low–high");
    });
}
