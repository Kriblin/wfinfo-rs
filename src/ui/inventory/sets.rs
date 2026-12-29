//! The prime sets as cards, as a list, and one of them in detail.

use eframe::egui;

use super::{
    CARD_CHROME, CARD_WIDTH, Change, DetailActions, SellForm,
    market::{MarketInfo, draw_price_history, live_price_label},
};
use crate::{
    database::PrimeSet,
    inventory::Inventory,
    market::market_url,
    models::item::EquipmentType,
    ui::theme::{
        self, Tone, palette,
        widgets::{self, CardStyle},
    },
};

/// Which parts of a set are complete, in the set's order.
fn part_flags(set: &PrimeSet, inventory: &Inventory) -> Vec<bool> {
    set.parts
        .iter()
        .map(|part| inventory.part_complete(part))
        .collect()
}

/// Tags for the state of a set: mastered, ready to build, vaulted.
fn set_tags(ui: &mut egui::Ui, set: &PrimeSet, mastered: bool, ready: bool) {
    if mastered {
        widgets::tag(ui, "Mastered", Tone::Neutral);
    } else if ready {
        widgets::tag(ui, "Ready", Tone::Success)
            .on_hover_text("Every part is owned: the set can be built");
    }
    if set.vaulted {
        widgets::tag(ui, "Vaulted", Tone::Neutral);
    }
}

/// Lays the sets out as cards, as many per row as fit the available width.
pub(super) fn draw_set_grid(
    ui: &mut egui::Ui,
    sets: &[&PrimeSet],
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    let spacing = ui.spacing().item_spacing.x;
    let columns = ((ui.available_width() + spacing) / (CARD_WIDTH + spacing))
        .floor()
        .max(1.0) as usize;
    for row in sets.chunks(columns) {
        ui.horizontal_top(|ui| {
            for set in row {
                draw_set_card(ui, set, inventory, selected, changes);
            }
        });
        ui.add_space(2.0);
    }
}

fn draw_set_card(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    let flags = part_flags(set, inventory);
    let ready = flags.iter().all(|done| *done);
    let mut mastered = inventory.is_mastered(&set.name);
    let is_selected = selected.as_deref() == Some(set.name.as_str());

    let style = if is_selected {
        CardStyle::highlighted(palette::GOLD)
    } else if ready && !mastered {
        CardStyle {
            accent: Some(palette::GREEN),
            ..CardStyle::default()
        }
    } else {
        CardStyle::default()
    };

    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(("inventory-card", &set.name))
                // The card sits in a horizontal row; its own content stacks vertically.
                .layout(egui::Layout::top_down(egui::Align::Min))
                .sense(egui::Sense::click()),
            |ui| {
                widgets::chamfer_card(ui, style, |ui| {
                    let inner_width = CARD_WIDTH - CARD_CHROME;
                    ui.set_width(inner_width);
                    ui.horizontal(|ui| {
                        if mastered_checkbox(ui, &mut mastered) {
                            changes.push(Change::Mastered(set.name.clone(), mastered));
                        }
                        ui.add(
                            egui::Label::new(set_name_text(set, mastered))
                                .selectable(false)
                                .truncate(),
                        );
                    });
                    let complete = flags.iter().filter(|done| **done).count();
                    widgets::parts_bar(
                        ui,
                        &flags,
                        inner_width,
                        if mastered {
                            palette::MUTED
                        } else if ready {
                            palette::GREEN
                        } else {
                            palette::CYAN
                        },
                    )
                    .on_hover_text(format!("{complete}/{} parts owned", flags.len()));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if let Some(platinum) = set.platinum {
                            widgets::platinum(ui, platinum, 14.0, palette::GOLD);
                        }
                        set_tags(ui, set, mastered, ready);
                    });
                });
            },
        )
        .response;

    if response.clicked() {
        *selected = Some(set.name.clone());
    }
}

/// Shows the sets as a compact table, one row per set.
pub(super) fn draw_set_list(
    ui: &mut egui::Ui,
    item_type: EquipmentType,
    sets: &[&PrimeSet],
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    egui::Grid::new(("inventory-list", item_type.label()))
        .striped(true)
        .num_columns(6)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            for header in ["", "SET", "PARTS", "PLAT", "STATUS", ""] {
                ui.label(
                    egui::RichText::new(header)
                        .font(theme::display(11.0))
                        .color(palette::MUTED)
                        .extra_letter_spacing(1.0),
                );
            }
            ui.end_row();

            for set in sets {
                let flags = part_flags(set, inventory);
                let complete = flags.iter().filter(|done| **done).count();
                let ready = complete == flags.len();
                let mut mastered = inventory.is_mastered(&set.name);
                let is_selected = selected.as_deref() == Some(set.name.as_str());

                if mastered_checkbox(ui, &mut mastered) {
                    changes.push(Change::Mastered(set.name.clone(), mastered));
                }
                if ui
                    .selectable_label(is_selected, set_name_text(set, mastered))
                    .clicked()
                {
                    *selected = Some(set.name.clone());
                }
                ui.horizontal(|ui| {
                    widgets::parts_bar(
                        ui,
                        &flags,
                        48.0,
                        if ready { palette::GREEN } else { palette::CYAN },
                    );
                    ui.label(
                        egui::RichText::new(format!("{complete}/{}", flags.len()))
                            .font(theme::mono(12.0))
                            .color(palette::MUTED),
                    );
                });
                match set.platinum {
                    Some(platinum) => {
                        widgets::platinum(ui, platinum, 13.0, palette::GOLD);
                    }
                    None => {
                        ui.label(egui::RichText::new("–").color(palette::MUTED));
                    }
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    set_tags(ui, set, mastered, ready);
                });
                market_link(ui, &set.name);
                ui.end_row();
            }
        });
}

/// The selected set with its parts and their owned counts.
pub(super) fn draw_set_detail(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    market: &MarketInfo,
    chart_name: &str,
    actions: &mut DetailActions,
    changes: &mut Vec<Change>,
) {
    let mastered = draw_set_heading(ui, set, inventory, changes);
    ui.add_space(10.0);

    draw_set_value(ui, set, market, chart_name, actions);
    ui.add_space(10.0);
    draw_price_history(ui, chart_name, market.history.as_ref());
    ui.add_space(10.0);

    let shown = ShownSet {
        set,
        inventory,
        market,
        chart_name,
    };
    draw_set_parts(ui, &shown, mastered, actions, changes);

    if let Some(message) = &market.message {
        ui.add_space(8.0);
        let color = if message.is_error {
            palette::RED
        } else {
            palette::MUTED
        };
        ui.add(egui::Label::new(egui::RichText::new(&message.text).color(color)).wrap());
    }
}

/// The name of `set`, how complete it is and the switch that marks it as mastered. Returns
/// whether it is mastered after this frame's click, if any.
fn draw_set_heading(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    changes: &mut Vec<Change>,
) -> bool {
    let flags = part_flags(set, inventory);
    let complete = flags.iter().filter(|done| **done).count();
    let ready = complete == flags.len();
    let mut mastered = inventory.is_mastered(&set.name);

    ui.label(egui::RichText::new(&set.name).font(theme::display(20.0)));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        set_tags(ui, set, mastered, ready);
        ui.label(
            egui::RichText::new(format!("{complete}/{} parts", flags.len()))
                .font(theme::mono(12.0))
                .color(palette::MUTED),
        );
    });
    ui.add_space(4.0);
    widgets::parts_bar(
        ui,
        &flags,
        ui.available_width().min(420.0),
        if ready { palette::GREEN } else { palette::CYAN },
    );
    ui.add_space(6.0);
    if widgets::toggle(ui, &mut mastered, "Mastered").changed() {
        changes.push(Change::Mastered(set.name.clone(), mastered));
    }
    mastered
}

/// What `set` is worth: the average and the live prices, with the buttons to reload and sell.
fn draw_set_value(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    market: &MarketInfo,
    chart_name: &str,
    actions: &mut DetailActions,
) {
    widgets::section_label(ui, "Value");
    ui.horizontal(|ui| {
        if let Some(platinum) = set.platinum {
            widgets::platinum(ui, platinum, 24.0, palette::GOLD)
                .on_hover_text("Average price from the WFinfo price data");
        }
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("LIVE SELL / BUY")
                    .font(theme::display(10.0))
                    .color(palette::MUTED),
            );
            if live_price_label(ui, market.price(&set.name), chart_name == set.name) {
                actions.chart = Some(set.name.clone());
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(widgets::quiet_button("Reload"))
            .on_hover_text("Reload the live prices and the price history")
            .clicked()
        {
            actions.reload_prices = true;
        }
        market_link(ui, &set.name);
        if sell_button(ui, market) {
            actions.sell = Some(SellForm::new(&set.name, set.platinum.unwrap_or(1.0), 1));
        }
        if let Some(listing) = market.listing(&set.name) {
            ui.label(egui::RichText::new(listing).color(palette::MUTED));
        }
    });
}

/// The set in the detail pane, with what its table shows next to it.
#[derive(Clone, Copy)]
struct ShownSet<'a> {
    set: &'a PrimeSet,
    inventory: &'a Inventory,
    market: &'a MarketInfo,
    /// The item whose price history is charted.
    chart_name: &'a str,
}

/// The parts of the set as a table: how many are owned, with buttons to change that, and what
/// each is worth.
fn draw_set_parts(
    ui: &mut egui::Ui,
    shown: &ShownSet,
    mastered: bool,
    actions: &mut DetailActions,
    changes: &mut Vec<Change>,
) {
    let ShownSet {
        set,
        inventory,
        market,
        chart_name,
    } = *shown;
    widgets::section_label(ui, "Parts");
    egui::Grid::new(("inventory-parts", &set.name))
        .striped(true)
        .num_columns(6)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            let header = |ui: &mut egui::Ui, text: &str| {
                ui.label(
                    egui::RichText::new(text)
                        .font(theme::display(11.0))
                        .color(palette::MUTED)
                        .extra_letter_spacing(1.0),
                )
            };
            header(ui, "PART");
            header(ui, "OWNED");
            header(ui, "PLAT").on_hover_text("Average price from the WFinfo price data");
            header(ui, "LIVE").on_hover_text(
                "Lowest sell / highest buy offer on warframe.market right now. \
                 Click a price to show that part's history.",
            );
            header(ui, "DUCATS");
            header(ui, "");
            ui.end_row();

            for part in &set.parts {
                let owned = inventory.owned(&part.name);
                let missing = owned < part.required;
                let label = egui::RichText::new(&part.name);
                if missing && !mastered {
                    ui.label(label.color(palette::CYAN))
                        .on_hover_text("Still needed for this set");
                } else {
                    ui.label(label);
                }

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if ui
                        .add_enabled(owned > 0, egui::Button::new("−").small())
                        .clicked()
                    {
                        changes.push(Change::Adjust(part.name.clone(), -1));
                    }
                    let mut count = owned;
                    if ui
                        .add(egui::DragValue::new(&mut count).range(0..=999))
                        .changed()
                    {
                        changes.push(Change::SetOwned(part.name.clone(), count));
                    }
                    if ui.add(egui::Button::new("+").small()).clicked() {
                        changes.push(Change::Adjust(part.name.clone(), 1));
                    }
                    ui.label(
                        egui::RichText::new(format!("/{}", part.required))
                            .font(theme::mono(12.0))
                            .color(palette::MUTED),
                    );
                });

                widgets::platinum(ui, part.platinum, 13.0, palette::TEXT);
                if live_price_label(
                    ui,
                    market.price(&part.drop_name),
                    chart_name == part.drop_name,
                ) {
                    actions.chart = Some(part.drop_name.clone());
                }
                widgets::ducats(ui, part.ducats, 13.0, palette::TEXT);
                ui.horizontal(|ui| {
                    if part.vaulted {
                        widgets::tag(ui, "Vaulted", Tone::Neutral);
                    }
                    market_link(ui, &part.drop_name);
                    if sell_button(ui, market) {
                        actions.sell = Some(SellForm::new(&part.drop_name, part.platinum, owned));
                    }
                    if let Some(listing) = market.listing(&part.drop_name) {
                        ui.label(egui::RichText::new(listing).color(palette::MUTED));
                    }
                });
                ui.end_row();
            }
        });
}

/// Returns true when the user wants to sell the item.
fn sell_button(ui: &mut egui::Ui, market: &MarketInfo) -> bool {
    let response = ui.add_enabled(market.signed_in, widgets::quiet_button("Sell").small());
    if market.signed_in {
        response
            .on_hover_text("Create a sell order on warframe.market")
            .clicked()
    } else {
        response.on_disabled_hover_text(
            "Creating orders needs a warframe.market sign-in, which isn't available for \
             third-party apps yet. Use the Market link to sell on the website.",
        );
        false
    }
}

/// Returns true when the checkbox was toggled.
fn mastered_checkbox(ui: &mut egui::Ui, mastered: &mut bool) -> bool {
    ui.checkbox(mastered, "")
        .on_hover_text("Mastered")
        .changed()
}

/// A set name: muted once the set is mastered.
fn set_name_text(set: &PrimeSet, mastered: bool) -> egui::RichText {
    let name = egui::RichText::new(&set.name);
    if mastered {
        name.color(palette::MUTED)
    } else {
        name.color(palette::TEXT)
    }
}

fn market_link(ui: &mut egui::Ui, item_name: &str) {
    ui.hyperlink_to(
        egui::RichText::new("Market ↗").font(theme::body(12.0)),
        market_url(item_name),
    )
    .on_hover_text("Open the item on warframe.market");
}
