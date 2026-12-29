use std::{collections::HashMap, fs::read_to_string, path::Path};

use log::warn;
use serde_json::Value;

use crate::{
    error::{DatabaseError, Result},
    models::{
        item::{DucatItem, EquipmentItem, EquipmentType, FilteredItems, Relic},
        price::PriceItem,
    },
};

use super::{Database, Item, PrimeSet, SetPart};

impl Database {
    pub fn load_from_file(prices_path: &Path, filtered_items_path: &Path) -> Result<Database> {
        let price_table = Self::load_prices(prices_path)?;
        let mut filtered_items = Self::load_filtered_items(filtered_items_path)?;
        let missing_sets = sets_missing_from_items(&price_table, &filtered_items.eqmt);
        filtered_items.eqmt.extend(missing_sets);

        let (mut items, sets) = Self::process_items(
            filtered_items.eqmt,
            filtered_items.ignored_items,
            &price_table,
        );

        if let Some(item) = items.iter_mut().find(|item| item.name == "Forma Blueprint") {
            item.platinum = 35.0 / 3.0;
        };

        Ok(Database::new(items, sets, filtered_items.relics))
    }

    /// Loads the database from the snapshot in `test-data/`.
    #[cfg(test)]
    pub(crate) fn load_test_data() -> Result<Database> {
        Self::load_from_file(
            Path::new("test-data/prices.json"),
            Path::new("test-data/filtered_items.json"),
        )
    }

    pub(super) fn load_prices(prices_path: &Path) -> Result<HashMap<String, f32>> {
        let text = read_to_string(prices_path).map_err(|e| {
            DatabaseError::FileNotFound(prices_path.to_path_buf(), Some(e.to_string()))
        })?;

        let price_list: Vec<PriceItem> = serde_json::from_str(&text).map_err(|e| {
            DatabaseError::InvalidFormat(format!("Failed to parse prices JSON: {e}"))
        })?;

        Ok(price_list
            .into_iter()
            .map(|item| (item.name, item.custom_avg))
            .collect())
    }

    pub(super) fn load_filtered_items(filtered_items_path: &Path) -> Result<FilteredItems> {
        let text = read_to_string(filtered_items_path).map_err(|e| {
            DatabaseError::FileNotFound(filtered_items_path.to_path_buf(), Some(e.to_string()))
        })?;

        let mut json = serde_json::from_str(&text).map_err(|e| {
            DatabaseError::InvalidFormat(format!("Failed to parse filtered items JSON: {e}"))
        })?;

        remove_empty_relics_from_json(&mut json)?;

        serde_json::from_value(json).map_err(|e| {
            DatabaseError::InvalidFormat(format!("Failed to convert JSON to FilteredItems: {e}"))
                .into()
        })
    }

    fn process_items(
        eqmt: HashMap<String, EquipmentItem>,
        ignored_items: HashMap<String, DucatItem>,
        price_table: &HashMap<String, f32>,
    ) -> (Vec<Item>, Vec<PrimeSet>) {
        let mut items = Vec::new();
        let mut sets = Vec::new();

        for (equipment_name, equipment_item) in eqmt {
            let item_type = equipment_item.item_type;
            let set_name = format!("{equipment_name} Set");
            let set_platinum = price_table.get(&set_name).copied();
            if set_platinum.is_none() {
                warn!("Failed to find price for item: {set_name}");
            }

            let mut parts = Vec::new();
            for (name, ducat_item) in equipment_item.parts {
                let drop_name = drop_name_for(&name, item_type);
                let platinum = part_price(price_table, &name);

                match platinum {
                    Some(platinum) => items.push(Item {
                        name: name.clone(),
                        drop_name: drop_name.clone(),
                        platinum,
                        ducats: ducat_item.ducats,
                    }),
                    None => warn!("Failed to find price for item: {name}"),
                }

                parts.push(SetPart {
                    name,
                    drop_name,
                    required: ducat_item.count.max(1),
                    platinum: platinum.unwrap_or(0.0),
                    ducats: ducat_item.ducats,
                    vaulted: ducat_item.vaulted,
                });
            }
            parts.sort_by(|a, b| a.name.cmp(&b.name));

            if let Some(platinum) = set_platinum {
                items.push(Item {
                    name: set_name.clone(),
                    drop_name: set_name.clone(),
                    platinum,
                    ducats: 0,
                });
            }

            sets.push(PrimeSet {
                name: set_name,
                item_type,
                vaulted: equipment_item.vaulted,
                platinum: set_platinum,
                parts,
            });
        }

        items.extend(ignored_items.into_keys().map(|name| Item {
            name: name.clone(),
            drop_name: name,
            platinum: 0.0,
            ducats: 0,
        }));
        sets.sort_by(|a, b| a.name.cmp(&b.name));

        (items, sets)
    }
}

/// Price of a part, which `prices.json` may list with a trailing " Blueprint".
pub(super) fn part_price(price_table: &HashMap<String, f32>, name: &str) -> Option<f32> {
    price_table
        .get(name)
        .or_else(|| price_table.get(&format!("{name} Blueprint")))
        .copied()
}

/// Prime sets that `prices.json` lists but `filtered_items.json` does not have yet.
///
/// The items file is updated later than the prices, so the newest primes would otherwise be
/// unknown and their parts read as whatever known part looks most alike ("Rauta Prime Barrel"
/// as "Vasto Prime Barrel"). Their parts come from the price names; ducats and relics are not
/// known, and each part is taken as needed once.
fn sets_missing_from_items(
    price_table: &HashMap<String, f32>,
    eqmt: &HashMap<String, EquipmentItem>,
) -> HashMap<String, EquipmentItem> {
    let known_parts: std::collections::HashSet<&str> = eqmt
        .values()
        .flat_map(|equipment| equipment.parts.keys().map(String::as_str))
        .collect();

    price_table
        .keys()
        .filter_map(|name| name.strip_suffix(" Set"))
        .filter(|equipment_name| !eqmt.contains_key(*equipment_name))
        .filter_map(|equipment_name| {
            // Parts share the name up to "Prime": "Kavasa Prime Buckle" belongs to
            // "Kavasa Prime Kubrow Collar".
            let prime_at = equipment_name.find(" Prime")?;
            let prefix = format!("{} ", &equipment_name[..prime_at + " Prime".len()]);
            let part_names: Vec<&str> = price_table
                .keys()
                .map(String::as_str)
                .filter(|name| name.starts_with(&prefix) && !name.ends_with(" Set"))
                .filter(|name| !known_parts.contains(name))
                .collect();
            if part_names.is_empty() {
                return None;
            }

            let item_type = equipment_type_from_parts(&part_names);
            let parts = part_names
                .into_iter()
                .map(|name| {
                    // The items file names warframe components without " Blueprint".
                    let name = match item_type {
                        EquipmentType::Warframes | EquipmentType::Archwing
                            if name != format!("{equipment_name} Blueprint") =>
                        {
                            name.strip_suffix(" Blueprint").unwrap_or(name)
                        }
                        _ => name,
                    };
                    let part = DucatItem {
                        ducats: 0,
                        count: 1,
                        vaulted: false,
                    };
                    (name.to_owned(), part)
                })
                .collect();
            warn!("{equipment_name} is missing from the items file, built it from the prices");

            let equipment = EquipmentItem {
                item_type,
                vaulted: false,
                parts,
            };
            Some((equipment_name.to_owned(), equipment))
        })
        .collect()
}

/// Guesses the kind of equipment from the names of its parts.
fn equipment_type_from_parts(part_names: &[&str]) -> EquipmentType {
    let has = |words: &[&str]| {
        part_names.iter().any(|name| {
            let name = name.strip_suffix(" Blueprint").unwrap_or(name);
            words.iter().any(|word| name.ends_with(word))
        })
    };

    if has(&["Chassis", "Neuroptics"]) {
        EquipmentType::Warframes
    } else if has(&["Harness", "Wings"]) {
        EquipmentType::Archwing
    } else if has(&["Carapace", "Cerebrum"]) {
        EquipmentType::Sentinels
    } else if has(&["Collar", "Buckle", "Band"]) {
        EquipmentType::Skins
    } else if has(&[
        "Blade", "Blades", "Handle", "Hilt", "Head", "Guard", "Gauntlet", "Disc", "Ornament",
        "Chain", "Boot",
    ]) {
        EquipmentType::Melee
    } else if has(&["Stock", "String", "Limb", "Grip"]) {
        EquipmentType::Primary
    } else if has(&["Barrel", "Receiver", "Link", "Pouch", "Stars"]) {
        EquipmentType::Secondary
    } else {
        EquipmentType::Primary
    }
}

/// Name of a part as it appears on the reward screen.
///
/// Warframe and Archwing components drop as blueprints, e.g. "Titania Prime Systems Blueprint".
fn drop_name_for(name: &str, item_type: EquipmentType) -> String {
    let item_is_part = name.ends_with("Systems")
        || name.ends_with("Neuroptics")
        || name.ends_with("Chassis")
        || name.ends_with("Harness")
        || name.ends_with("Wings");

    match item_type {
        EquipmentType::Warframes | EquipmentType::Archwing
            if item_is_part && !name.ends_with("Blueprint") =>
        {
            format!("{name} Blueprint")
        }
        _ => name.to_owned(),
    }
}

fn remove_empty_relics_from_json(value: &mut Value) -> Result<()> {
    let relics = value
        .get_mut("relics")
        .and_then(|value| value.as_object_mut())
        .ok_or_else(|| DatabaseError::InvalidFormat("relics field is not an object".to_string()))?;

    for kind in relics.values_mut() {
        if let Some(kind) = kind.as_object_mut() {
            kind.retain(|_, relic| serde_json::from_value::<Relic>(relic.clone()).is_ok());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prices(names: &[&str]) -> HashMap<String, f32> {
        names.iter().map(|name| (name.to_string(), 1.0)).collect()
    }

    #[test]
    fn builds_sets_the_items_file_lacks_from_the_prices() {
        let price_table = prices(&[
            "Rauta Prime Set",
            "Rauta Prime Blueprint",
            "Rauta Prime Barrel",
            "Rauta Prime Receiver",
            "Rauta Prime Stock",
            "Kullervo Prime Set",
            "Kullervo Prime Blueprint",
            "Kullervo Prime Chassis Blueprint",
            "Kullervo Prime Neuroptics Blueprint",
            "Kullervo Prime Systems Blueprint",
        ]);

        let sets = sets_missing_from_items(&price_table, &HashMap::new());

        let rauta = &sets["Rauta Prime"];
        assert_eq!(rauta.item_type, EquipmentType::Primary);
        assert_eq!(rauta.parts.len(), 4);
        assert!(rauta.parts.contains_key("Rauta Prime Barrel"));

        let kullervo = &sets["Kullervo Prime"];
        assert_eq!(kullervo.item_type, EquipmentType::Warframes);
        assert!(kullervo.parts.contains_key("Kullervo Prime Chassis"));
        assert!(kullervo.parts.contains_key("Kullervo Prime Blueprint"));
    }

    #[test]
    fn keeps_sets_the_items_file_has() {
        let price_table = prices(&["Vasto Prime Set", "Vasto Prime Barrel"]);
        let eqmt = HashMap::from([(
            "Vasto Prime".to_string(),
            EquipmentItem {
                item_type: EquipmentType::Secondary,
                vaulted: true,
                parts: HashMap::new(),
            },
        )]);

        assert!(sets_missing_from_items(&price_table, &eqmt).is_empty());
    }
}
