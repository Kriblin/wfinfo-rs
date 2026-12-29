//! The prices and items files as they are, for browsing them.
//!
//! [`Database`] keeps only what the scans need: it drops parts without a price and counts a
//! missing price as zero. The catalog keeps every entry and tells a missing price apart.

use std::{collections::HashMap, path::Path};

use crate::models::item::EquipmentType;

use super::{Database, load::part_price};

/// An entry of `prices.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct PriceEntry {
    pub name: String,
    pub platinum: f32,
}

/// A part of a set in `filtered_items.json`, with its price if `prices.json` has one.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogPart {
    pub name: String,
    /// How many of this part one set needs.
    pub required: u32,
    pub ducats: usize,
    pub vaulted: bool,
    pub platinum: Option<f32>,
}

/// A set in `filtered_items.json`, with its price if `prices.json` has one.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogSet {
    /// Set name, e.g. "Titania Prime Set".
    pub name: String,
    pub item_type: EquipmentType,
    pub vaulted: bool,
    pub platinum: Option<f32>,
    /// Sorted by name.
    pub parts: Vec<CatalogPart>,
}

/// An item outside the sets, such as Forma Blueprint.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogItem {
    pub name: String,
    pub platinum: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CatalogItems {
    /// Sorted by name.
    pub sets: Vec<CatalogSet>,
    /// Sorted by name.
    pub other: Vec<CatalogItem>,
}

/// Both files, each loaded on its own so one that fails leaves the other usable.
#[derive(Clone, Debug)]
pub struct Catalog {
    /// Sorted by name.
    pub prices: Result<Vec<PriceEntry>, String>,
    pub items: Result<CatalogItems, String>,
}

pub fn load_catalog(prices_path: &Path, items_path: &Path) -> Catalog {
    let price_table = Database::load_prices(prices_path).map_err(|err| format!("{err:#}"));
    let empty = HashMap::new();
    let table = price_table.as_ref().unwrap_or(&empty);

    let items = Database::load_filtered_items(items_path)
        .map(|filtered| {
            let mut sets: Vec<CatalogSet> = filtered
                .eqmt
                .into_iter()
                .map(|(equipment_name, equipment)| {
                    let name = format!("{equipment_name} Set");
                    let mut parts: Vec<CatalogPart> = equipment
                        .parts
                        .into_iter()
                        .map(|(part_name, part)| CatalogPart {
                            platinum: part_price(table, &part_name),
                            name: part_name,
                            required: part.count.max(1),
                            ducats: part.ducats,
                            vaulted: part.vaulted,
                        })
                        .collect();
                    parts.sort_by(|a, b| a.name.cmp(&b.name));
                    CatalogSet {
                        platinum: table.get(&name).copied(),
                        name,
                        item_type: equipment.item_type,
                        vaulted: equipment.vaulted,
                        parts,
                    }
                })
                .collect();
            sets.sort_by(|a, b| a.name.cmp(&b.name));

            let mut other: Vec<CatalogItem> = filtered
                .ignored_items
                .into_keys()
                .map(|name| CatalogItem {
                    platinum: part_price(table, &name),
                    name,
                })
                .collect();
            other.sort_by(|a, b| a.name.cmp(&b.name));

            CatalogItems { sets, other }
        })
        .map_err(|err| format!("{err:#}"));

    let prices = price_table.map(|table| {
        let mut prices: Vec<PriceEntry> = table
            .into_iter()
            .map(|(name, platinum)| PriceEntry { name, platinum })
            .collect();
        prices.sort_by(|a, b| a.name.cmp(&b.name));
        prices
    });

    Catalog { prices, items }
}

/// A search as typed: matches names that contain it, ignoring case and surrounding spaces.
#[derive(Clone, Debug)]
pub struct Search(String);

impl Search {
    pub fn new(text: &str) -> Self {
        Self(text.trim().to_lowercase())
    }

    pub fn matches(&self, name: &str) -> bool {
        self.0.is_empty() || name.to_lowercase().contains(&self.0)
    }

    /// A set matches by its own name or the name of any of its parts.
    pub fn matches_set(&self, set: &CatalogSet) -> bool {
        self.matches(&set.name) || set.parts.iter().any(|part| self.matches(&part.name))
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn test_catalog() -> Catalog {
        load_catalog(
            Path::new("test-data/prices.json"),
            Path::new("test-data/filtered_items.json"),
        )
    }

    fn set<'a>(items: &'a CatalogItems, name: &str) -> &'a CatalogSet {
        items
            .sets
            .iter()
            .find(|set| set.name == name)
            .unwrap_or_else(|| panic!("{name} should be in the test data"))
    }

    fn part<'a>(items: &'a CatalogItems, name: &str) -> &'a CatalogPart {
        items
            .sets
            .iter()
            .flat_map(|set| &set.parts)
            .find(|part| part.name == name)
            .unwrap_or_else(|| panic!("{name} should be in the test data"))
    }

    #[test]
    fn lists_every_price_sorted() {
        let prices = test_catalog().prices.unwrap();
        assert_eq!(prices.len(), 715);
        assert!(prices.windows(2).all(|w| w[0].name <= w[1].name));
    }

    #[test]
    fn prices_the_parts_of_a_set() {
        let items = test_catalog().items.unwrap();
        let titania = set(&items, "Titania Prime Set");
        assert!(titania.platinum.is_some());
        assert_eq!(titania.parts.len(), 4);
        assert!(titania.parts.iter().all(|part| part.platinum.is_some()));
        assert!(titania.parts.windows(2).all(|w| w[0].name <= w[1].name));
    }

    #[test]
    fn finds_a_price_listed_as_blueprint() {
        let items = test_catalog().items.unwrap();
        assert!(part(&items, "Bronco Prime").platinum.is_some());
    }

    #[test]
    fn keeps_parts_without_a_price() {
        let items = test_catalog().items.unwrap();
        assert_eq!(part(&items, "Galariak Prime Blade").platinum, None);
    }

    #[test]
    fn items_still_load_without_prices() {
        let catalog = load_catalog(
            Path::new("test-data/missing-prices.json"),
            Path::new("test-data/filtered_items.json"),
        );
        assert!(catalog.prices.is_err());
        let items = catalog.items.unwrap();
        assert_eq!(set(&items, "Titania Prime Set").platinum, None);
    }

    #[test]
    fn a_set_matches_by_its_parts() {
        let items = test_catalog().items.unwrap();
        let search = Search::new("  NEUROPTICS ");
        assert!(search.matches_set(set(&items, "Titania Prime Set")));
        assert!(!search.matches_set(set(&items, "Afuris Prime Set")));
        assert!(Search::new("titania").matches_set(set(&items, "Titania Prime Set")));
    }

    #[test]
    fn an_empty_search_matches_everything() {
        let items = test_catalog().items.unwrap();
        let search = Search::new("   ");
        assert!(items.sets.iter().all(|set| search.matches_set(set)));
    }
}
