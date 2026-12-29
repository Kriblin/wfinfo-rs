use std::{collections::HashMap, sync::Arc};

use eframe::egui;

use crate::{
    database::{Database, PrimeSet},
    inventory::Inventory,
    market::{
        DailyStatistic, Fetched, HISTORY_DAYS, HistoryEntry, MarketCommand, MarketHandle,
        OrderRequest, OrderType, PriceEntry, market_slug, market_url, service::StatusMessage,
    },
    models::item::EquipmentType,
    ui::{
        state::InventoryState,
        theme::{
            self, Tone, palette,
            widgets::{self, CardStyle},
        },
    },
};

mod market;
mod sets;

use market::*;
use sets::*;

/// Width of one set card in the grid view, including its frame.
const CARD_WIDTH: f32 = 230.0;
/// Inner margin on both sides of a card.
const CARD_CHROME: f32 = 20.0;
const MAX_PLATINUM: u32 = 900_000;
const MAX_QUANTITY: u32 = 9_999;

/// Window for tracking owned prime parts and mastered sets.
pub struct InventoryApp {
    database: Arc<Database>,
    inventory: InventoryState,
    market: MarketHandle,
    filter: InventoryFilter,
    view: ViewMode,
    /// Name of the set shown in the detail pane.
    selected: Option<String>,
    /// The sell order being filled in, if the form is open.
    sell_form: Option<SellForm>,
    /// The item whose price history is shown, with the set it belongs to. The set itself when
    /// unset or when another set is selected.
    chart_item: Option<(String, String)>,
}

/// What the user asked for in the detail pane, handled after drawing it.
#[derive(Debug, Default)]
struct DetailActions {
    reload_prices: bool,
    /// Show the price history of this item.
    chart: Option<String>,
    /// Open the sell form.
    sell: Option<SellForm>,
}

/// The form for a new sell order on warframe.market.
#[derive(Clone, Debug, PartialEq)]
struct SellForm {
    item_name: String,
    platinum: u32,
    quantity: u32,
    visible: bool,
}

impl SellForm {
    /// Starts at the cached average price, rounded up.
    fn new(item_name: &str, platinum: f32, quantity: u32) -> Self {
        Self {
            item_name: item_name.to_string(),
            platinum: (platinum.ceil() as u32).clamp(1, MAX_PLATINUM),
            quantity: quantity.clamp(1, MAX_QUANTITY),
            visible: true,
        }
    }

    fn request(&self) -> OrderRequest {
        OrderRequest {
            slug: market_slug(&self.item_name),
            order_type: OrderType::Sell,
            platinum: self.platinum,
            quantity: self.quantity,
            visible: self.visible,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ViewMode {
    #[default]
    Grid,
    List,
}

/// Which sets to show by how many of their parts are owned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Completion {
    #[default]
    All,
    /// Every part of the set is owned.
    Complete,
    /// At least one part is still missing.
    Incomplete,
}

#[derive(Clone, Debug, Default)]
struct InventoryFilter {
    search: String,
    item_type: Option<EquipmentType>,
    completion: Completion,
    hide_mastered: bool,
    only_vaulted: bool,
}

impl InventoryFilter {
    fn matches(&self, set: &PrimeSet, inventory: &Inventory) -> bool {
        if self
            .item_type
            .is_some_and(|item_type| item_type != set.item_type)
        {
            return false;
        }
        if self.hide_mastered && inventory.is_mastered(&set.name) {
            return false;
        }
        if self.only_vaulted && !set.vaulted {
            return false;
        }
        if self.completion != Completion::All {
            let (complete, total) = inventory.set_progress(set);
            let is_complete = complete >= total;
            if is_complete != (self.completion == Completion::Complete) {
                return false;
            }
        }

        let search = self.search.trim().to_lowercase();
        search.is_empty()
            || set.name.to_lowercase().contains(&search)
            || set
                .parts
                .iter()
                .any(|part| part.name.to_lowercase().contains(&search))
    }
}

/// A change requested by the UI, applied after drawing so the inventory is not locked meanwhile.
enum Change {
    Adjust(String, i64),
    SetOwned(String, u32),
    Mastered(String, bool),
}

impl InventoryApp {
    pub fn new(database: Arc<Database>, inventory: InventoryState, market: MarketHandle) -> Self {
        Self {
            database,
            inventory,
            market,
            filter: InventoryFilter::default(),
            view: ViewMode::default(),
            selected: None,
            sell_form: None,
            chart_item: None,
        }
    }

    /// Shows the sets and values of `database` from now on.
    pub fn set_database(&mut self, database: Arc<Database>) {
        self.database = database;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let snapshot = self.inventory.read(Inventory::clone);
        let database = Arc::clone(&self.database);
        let mut changes = Vec::new();

        egui::Panel::left("inventory-rail")
            .resizable(false)
            .exact_size(220.0)
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(12, 14)),
            )
            .show(ui, |ui| self.draw_rail(ui));

        egui::Panel::right("inventory-detail")
            .resizable(true)
            .default_size(400.0)
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 14)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("inventory-detail-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.draw_detail(ui, &database, &snapshot, &mut changes);
                    });
            });

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.inner_margin(16))
            .show(ui, |ui| {
                self.draw_summary(ui, &snapshot);
                if let Some(error) = self.inventory.last_error()
                    && widgets::banner(ui, Tone::Error, &error)
                {
                    self.inventory.clear_error();
                }
                ui.add_space(8.0);

                // Scroll both ways so a wide list scrolls instead of spilling under the detail pane.
                egui::ScrollArea::both()
                    .id_salt("inventory-sets-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.draw_sets(ui, &database, &snapshot, &mut changes);
                    });
            });

        self.draw_sell_form(ui.ctx());

        if !changes.is_empty() {
            self.inventory.update(|inventory| {
                for change in changes {
                    match change {
                        Change::Adjust(part, delta) => inventory.adjust(&part, delta),
                        Change::SetOwned(part, count) => inventory.set_owned(&part, count),
                        Change::Mastered(set, mastered) => inventory.set_mastered(&set, mastered),
                    }
                }
            });
            // Let the main window refresh the owned counts it shows for the last capture.
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    /// The right pane: the selected set with its parts, prices and price chart.
    fn draw_detail(
        &mut self,
        ui: &mut egui::Ui,
        database: &Database,
        snapshot: &Inventory,
        changes: &mut Vec<Change>,
    ) {
        let selected = self
            .selected
            .as_deref()
            .and_then(|name| database.sets().iter().find(|set| set.name == name));
        // The charted item: a part picked in this set, otherwise the set.
        let chart_name = selected.map(|set| match &self.chart_item {
            Some((chart_set, item)) if *chart_set == set.name => item.clone(),
            _ => set.name.clone(),
        });
        let chart_slug = chart_name.as_deref().map(market_slug);
        // Loads what is missing or stale; a no-op while it is fresh.
        if let (Some(set), Some(slug)) = (selected, &chart_slug) {
            self.market.request_prices(ui.ctx(), set_slugs(set), false);
            self.market.request_history(ui.ctx(), slug.clone(), false);
        }
        let market = MarketInfo::read(&self.market, selected, chart_slug.as_deref());
        match (selected, chart_name) {
            (Some(set), Some(chart_name)) => {
                let mut actions = DetailActions::default();
                draw_set_detail(
                    ui,
                    set,
                    snapshot,
                    &market,
                    &chart_name,
                    &mut actions,
                    changes,
                );
                if let Some(form) = actions.sell {
                    self.sell_form = Some(form);
                }
                if actions.reload_prices {
                    self.market.request_prices(ui.ctx(), set_slugs(set), true);
                    if let Some(slug) = chart_slug {
                        self.market.request_history(ui.ctx(), slug, true);
                    }
                }
                if let Some(item) = actions.chart {
                    self.chart_item = Some((set.name.clone(), item));
                }
            }
            _ => widgets::empty_state(
                ui,
                "No set selected",
                "Pick a set to edit its parts and see live prices.",
                &[],
            ),
        }
    }

    /// The middle: the sets that match the filter, grouped by equipment type.
    fn draw_sets(
        &mut self,
        ui: &mut egui::Ui,
        database: &Database,
        snapshot: &Inventory,
        changes: &mut Vec<Change>,
    ) {
        let mut any_shown = false;
        for item_type in EquipmentType::ALL {
            let sets: Vec<&PrimeSet> = database
                .sets()
                .iter()
                .filter(|set| set.item_type == item_type)
                .filter(|set| self.filter.matches(set, snapshot))
                .collect();
            if sets.is_empty() {
                continue;
            }
            any_shown = true;

            widgets::section_label(ui, &format!("{}  {}", item_type.label(), sets.len()));
            ui.add_space(4.0);
            match self.view {
                ViewMode::Grid => draw_set_grid(ui, &sets, snapshot, &mut self.selected, changes),
                ViewMode::List => {
                    draw_set_list(ui, item_type, &sets, snapshot, &mut self.selected, changes);
                }
            }
            ui.add_space(14.0);
        }
        if !any_shown {
            widgets::empty_state(
                ui,
                "No matching sets",
                "Change the search or the filters on the left.",
                &[],
            );
        }
    }

    fn draw_sell_form(&mut self, ctx: &egui::Context) {
        let Some(form) = self.sell_form.as_mut() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("inventory-sell-order")).show(ctx, |ui| {
            ui.label(
                egui::RichText::new("SELL ORDER")
                    .font(theme::display(13.0))
                    .color(palette::MUTED)
                    .extra_letter_spacing(1.5),
            );
            ui.label(egui::RichText::new(&form.item_name).font(theme::display(18.0)));
            ui.add_space(8.0);
            egui::Grid::new("inventory-sell-form")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Price");
                    ui.add(
                        egui::DragValue::new(&mut form.platinum)
                            .range(1..=MAX_PLATINUM)
                            .suffix("p"),
                    );
                    ui.end_row();

                    ui.label("Quantity");
                    ui.add(egui::DragValue::new(&mut form.quantity).range(1..=MAX_QUANTITY));
                    ui.end_row();

                    ui.label("Visible");
                    widgets::toggle(ui, &mut form.visible, "")
                        .on_hover_text("Hidden orders are only shown to you");
                    ui.end_row();
                });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                submit = ui.add(widgets::primary_button("Create order")).clicked();
                cancel = ui.add(widgets::quiet_button("Cancel")).clicked();
            });
        });

        if submit {
            self.market
                .send(ctx, MarketCommand::CreateOrder(form.request()));
        }
        if submit || cancel || modal.should_close() {
            self.sell_form = None;
        }
    }

    fn draw_summary(&self, ui: &mut egui::Ui, inventory: &Inventory) {
        let sets = self.database.sets();
        let mastered = sets
            .iter()
            .filter(|set| inventory.is_mastered(&set.name))
            .count();
        let buildable = sets
            .iter()
            .filter(|set| {
                let (complete, total) = inventory.set_progress(set);
                complete == total && !inventory.is_mastered(&set.name)
            })
            .count();
        let (platinum, ducats) = inventory.owned_value(&self.database);

        ui.horizontal(|ui| {
            widgets::stat_tile(
                ui,
                "Mastered",
                format!("{mastered}/{}", sets.len()),
                Tone::Neutral,
            );
            widgets::stat_tile(
                ui,
                "Ready to build",
                buildable.to_string(),
                if buildable > 0 {
                    Tone::Success
                } else {
                    Tone::Neutral
                },
            )
            .on_hover_text("Every part is owned and the set is not mastered yet");
            widgets::stat_tile(
                ui,
                "Owned parts worth",
                format!("{platinum:.0}p · {ducats}d"),
                Tone::Value,
            );
        });
    }

    /// Search, type, completion and view: everything that decides which sets are listed.
    fn draw_rail(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("INVENTORY")
                .font(theme::display(16.0))
                .extra_letter_spacing(2.0),
        );
        let saved = match self.inventory.path() {
            Some(path) => path.display().to_string(),
            None => "Not saved: the inventory file could not be read.".to_string(),
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(&saved)
                    .font(theme::mono(10.0))
                    .color(palette::MUTED),
            )
            .truncate(),
        )
        .on_hover_text(format!("Saved to {saved}"));
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter.search)
                    .hint_text("Search sets and parts")
                    .desired_width(ui.available_width() - 28.0),
            );
            if !self.filter.search.is_empty()
                && ui
                    .add(widgets::quiet_button("✕"))
                    .on_hover_text("Clear the search")
                    .clicked()
            {
                self.filter.search.clear();
            }
        });
        ui.add_space(12.0);

        widgets::section_label(ui, "Type");
        let sets = self.database.sets();
        let type_button = |ui: &mut egui::Ui, selected: bool, label: &str, count: usize| {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                label,
                0.0,
                egui::TextFormat::simple(
                    theme::body(14.0),
                    if selected {
                        palette::GOLD
                    } else {
                        palette::TEXT
                    },
                ),
            );
            job.append(
                &count.to_string(),
                6.0,
                egui::TextFormat::simple(theme::mono(11.0), palette::MUTED),
            );
            let response = ui
                .with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.add(egui::Button::selectable(selected, job).min_size(egui::vec2(0.0, 24.0)))
                })
                .inner;
            if selected {
                ui.painter().line_segment(
                    [response.rect.left_top(), response.rect.left_bottom()],
                    egui::Stroke::new(2.0, palette::GOLD),
                );
            }
            response.clicked()
        };
        if type_button(ui, self.filter.item_type.is_none(), "All types", sets.len()) {
            self.filter.item_type = None;
        }
        for item_type in EquipmentType::ALL {
            let count = sets.iter().filter(|set| set.item_type == item_type).count();
            if count == 0 {
                continue;
            }
            if type_button(
                ui,
                self.filter.item_type == Some(item_type),
                item_type.label(),
                count,
            ) {
                self.filter.item_type = Some(item_type);
            }
        }
        ui.add_space(12.0);

        widgets::section_label(ui, "Sets");
        widgets::segmented(
            ui,
            &mut self.filter.completion,
            &[
                (Completion::All, "All"),
                (Completion::Complete, "Complete"),
                (Completion::Incomplete, "Missing"),
            ],
        );
        ui.add_space(4.0);
        widgets::toggle(ui, &mut self.filter.hide_mastered, "Hide mastered");
        widgets::toggle(ui, &mut self.filter.only_vaulted, "Only vaulted");
        ui.add_space(12.0);

        widgets::section_label(ui, "View");
        widgets::segmented(
            ui,
            &mut self.view,
            &[(ViewMode::Grid, "Cards"), (ViewMode::List, "List")],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn afuris(db: &Database) -> &PrimeSet {
        db.set_for_part("Afuris Prime Barrel").unwrap().0
    }

    #[test]
    fn filter_matches_set_and_part_names() {
        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = Inventory::default();
        let set = afuris(&db);

        let mut filter = InventoryFilter {
            search: "afuris".to_string(),
            ..Default::default()
        };
        assert!(filter.matches(set, &inventory));

        filter.search = "prime link".to_string();
        assert!(filter.matches(set, &inventory));

        filter.search = "titania".to_string();
        assert!(!filter.matches(set, &inventory));
    }

    #[test]
    fn filter_respects_type_mastered_and_incomplete() {
        let db = Database::load_test_data().expect("Failed to load database");
        let set = afuris(&db);
        let mut inventory = Inventory::default();

        let filter = InventoryFilter {
            item_type: Some(EquipmentType::Warframes),
            ..Default::default()
        };
        assert!(!filter.matches(set, &inventory));

        let filter = InventoryFilter {
            hide_mastered: true,
            completion: Completion::Incomplete,
            ..Default::default()
        };
        assert!(filter.matches(set, &inventory));

        inventory.set_mastered(&set.name, true);
        assert!(!filter.matches(set, &inventory));

        inventory.set_mastered(&set.name, false);
        for part in &set.parts {
            inventory.set_owned(&part.name, part.required);
        }
        assert!(!filter.matches(set, &inventory));
    }

    #[test]
    fn complete_filter_only_shows_fully_owned_sets() {
        let db = Database::load_test_data().expect("Failed to load database");
        let set = afuris(&db);
        let mut inventory = Inventory::default();
        let filter = InventoryFilter {
            completion: Completion::Complete,
            ..Default::default()
        };

        assert!(!filter.matches(set, &inventory));

        for part in &set.parts {
            inventory.set_owned(&part.name, part.required);
        }
        assert!(filter.matches(set, &inventory));
    }

    #[test]
    fn sell_form_starts_at_rounded_price_and_valid_quantity() {
        let form = SellForm::new("Titania Prime Set", 64.2, 0);
        assert_eq!(form.platinum, 65);
        assert_eq!(form.quantity, 1);
        assert!(form.visible);

        let request = SellForm::new("Titania Prime Systems Blueprint", 0.0, 3).request();
        assert_eq!(request.slug, "titania_prime_systems_blueprint");
        assert_eq!(request.platinum, 1);
        assert_eq!(request.quantity, 3);
        assert_eq!(request.order_type, OrderType::Sell);
    }
}
