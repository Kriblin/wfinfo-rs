//! The lists of the database section: the prices and the items that were loaded.

use eframe::egui;

use crate::{
    database::catalog::{Catalog, CatalogSet, Search},
    ui::theme::{self, Tone, palette, widgets},
};

const CATALOG_LIST_HEIGHT: f32 = 380.0;

/// How many of how many entries are shown, such as `42 of 715`.
fn match_count(ui: &mut egui::Ui, shown: usize, total: usize) {
    ui.label(
        egui::RichText::new(format!("{shown} of {total}"))
            .font(theme::mono(11.0))
            .color(palette::MUTED),
    );
}

fn no_matches(ui: &mut egui::Ui) {
    widgets::empty_state(ui, "No matches", "Try another search.", &[]);
}

/// A row with the name on the left and `add_right` laid out from the right edge.
fn catalog_row(ui: &mut egui::Ui, name: egui::RichText, add_right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add_right(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate());
            });
        });
    });
}

/// A platinum price, or a muted `no price` when the prices file has none.
fn price_or_none(ui: &mut egui::Ui, platinum: Option<f32>, color: egui::Color32) {
    match platinum {
        Some(platinum) => {
            widgets::platinum(ui, platinum, 13.0, color);
        }
        None => {
            ui.label(
                egui::RichText::new("no price")
                    .font(theme::body(12.0))
                    .color(palette::MUTED),
            );
        }
    }
}

pub(super) fn prices_list(ui: &mut egui::Ui, catalog: &Catalog, search: &Search) {
    let prices = match &catalog.prices {
        Ok(prices) => prices,
        Err(err) => {
            widgets::banner(
                ui,
                Tone::Error,
                &format!("Could not load the prices: {err}"),
            );
            return;
        }
    };
    let matching: Vec<_> = prices
        .iter()
        .filter(|entry| search.matches(&entry.name))
        .collect();
    match_count(ui, matching.len(), prices.len());
    if matching.is_empty() {
        no_matches(ui);
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("catalog-prices")
        .max_height(CATALOG_LIST_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for entry in matching {
                catalog_row(ui, egui::RichText::new(&entry.name), |ui| {
                    widgets::platinum(ui, entry.platinum, 13.0, palette::GOLD);
                });
            }
        });
}

pub(super) fn items_list(ui: &mut egui::Ui, catalog: &Catalog, search: &Search) {
    let items = match &catalog.items {
        Ok(items) => items,
        Err(err) => {
            widgets::banner(ui, Tone::Error, &format!("Could not load the items: {err}"));
            return;
        }
    };
    if let Err(err) = &catalog.prices {
        widgets::banner(
            ui,
            Tone::Error,
            &format!("Could not load the prices, so none are shown: {err}"),
        );
        ui.add_space(6.0);
    }
    let sets: Vec<&CatalogSet> = items
        .sets
        .iter()
        .filter(|set| search.matches_set(set))
        .collect();
    let other: Vec<_> = items
        .other
        .iter()
        .filter(|item| search.matches(&item.name))
        .collect();
    match_count(
        ui,
        sets.len() + other.len(),
        items.sets.len() + items.other.len(),
    );
    if sets.is_empty() && other.is_empty() {
        no_matches(ui);
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("catalog-items")
        .max_height(CATALOG_LIST_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for set in sets {
                set_rows(ui, set);
                ui.add_space(8.0);
            }
            if !other.is_empty() {
                widgets::section_label(ui, "Other");
                for item in other {
                    catalog_row(ui, egui::RichText::new(&item.name), |ui| {
                        price_or_none(ui, item.platinum, palette::GOLD);
                    });
                }
            }
        });
}

/// A set's name, type and price, then one row per part.
fn set_rows(ui: &mut egui::Ui, set: &CatalogSet) {
    catalog_row(
        ui,
        egui::RichText::new(&set.name).color(palette::TEXT).strong(),
        |ui| {
            price_or_none(ui, set.platinum, palette::GOLD);
            if set.vaulted {
                widgets::tag(ui, "Vaulted", Tone::Neutral);
            }
            ui.label(
                egui::RichText::new(set.item_type.label())
                    .font(theme::body(12.0))
                    .color(palette::MUTED),
            );
        },
    );
    ui.indent(&set.name, |ui| {
        for part in &set.parts {
            let name = if part.required > 1 {
                format!("{} ×{}", part.name, part.required)
            } else {
                part.name.clone()
            };
            catalog_row(ui, egui::RichText::new(name).color(palette::MUTED), |ui| {
                price_or_none(ui, part.platinum, palette::TEXT);
                ui.add_space(8.0);
                widgets::ducats(ui, part.ducats, 12.0, palette::MUTED);
            });
        }
    });
}
