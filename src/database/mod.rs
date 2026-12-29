pub mod cache;
pub mod catalog;
mod load;
mod matching;
mod valuation;

use std::collections::HashMap;

use serde::Deserialize;

use crate::models::item::{EquipmentType, Relics};

#[derive(Clone, Debug)]
pub struct Database {
    items: Vec<Item>,
    /// `items[i].drop_name` without spaces, precomputed for fuzzy matching.
    match_keys: Vec<String>,
    sets: Vec<PrimeSet>,
    /// Part name -> (index into `sets`, index into that set's `parts`).
    part_index: HashMap<String, (usize, usize)>,
    pub relics: Relics,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Item {
    pub name: String,
    pub drop_name: String,
    pub platinum: f32,
    pub ducats: usize,
}

/// A prime set together with the parts needed to build it.
#[derive(Clone, Debug, PartialEq)]
pub struct PrimeSet {
    /// Set name, e.g. "Titania Prime Set".
    pub name: String,
    pub item_type: EquipmentType,
    pub vaulted: bool,
    pub platinum: Option<f32>,
    pub parts: Vec<SetPart>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetPart {
    /// Canonical part name, e.g. "Titania Prime Systems".
    pub name: String,
    /// Name as shown on the reward screen, e.g. "Titania Prime Systems Blueprint".
    pub drop_name: String,
    /// How many of this part one set needs.
    pub required: u32,
    pub platinum: f32,
    pub ducats: usize,
    pub vaulted: bool,
}

impl Database {
    fn new(items: Vec<Item>, sets: Vec<PrimeSet>, relics: Relics) -> Self {
        let part_index = sets
            .iter()
            .enumerate()
            .flat_map(|(set_index, set)| {
                set.parts
                    .iter()
                    .enumerate()
                    .map(move |(part_index, part)| (part.name.clone(), (set_index, part_index)))
            })
            .collect();

        let match_keys = items
            .iter()
            .map(|item| item.drop_name.replace(' ', ""))
            .collect();

        Self {
            items,
            match_keys,
            sets,
            part_index,
            relics,
        }
    }

    /// All prime sets, sorted by name.
    pub fn sets(&self) -> &[PrimeSet] {
        &self.sets
    }

    /// Finds the set a part belongs to, by canonical part name.
    pub fn set_for_part(&self, part_name: &str) -> Option<(&PrimeSet, &SetPart)> {
        let (set_index, part_index) = *self.part_index.get(part_name)?;
        let set = &self.sets[set_index];
        Some((set, &set.parts[part_index]))
    }
}

#[cfg(test)]
mod test {
    use approx::assert_relative_eq;

    use crate::models::item::Refinement;

    use super::*;

    #[test]
    pub fn can_load_database() {
        Database::load_test_data().expect("Failed to load database");
    }

    #[test]
    pub fn can_find_items() {
        let db = Database::load_test_data().expect("Failed to load database");

        let item = db
            .find_item("TitaniaPrimeBlueprint", Some(0))
            .expect("Failed to find Titania Prime Blueprint in database");
        assert_eq!(item.name, "Titania Prime Blueprint");

        let item = db
            .find_item("OctaviaPrimeBlueprint", Some(0))
            .expect("Failed to find Octavia Prime Blueprint in database");
        assert_eq!(item.name, "Octavia Prime Blueprint");
    }

    #[test]
    fn builds_sets_with_required_counts() {
        let db = Database::load_test_data().expect("Failed to load database");

        let (set, part) = db
            .set_for_part("Afuris Prime Barrel")
            .expect("Afuris Prime Barrel should belong to a set");
        assert_eq!(set.name, "Afuris Prime Set");
        assert_eq!(set.item_type, EquipmentType::Secondary);
        assert_eq!(part.required, 2);
        assert_eq!(set.parts.len(), 4);

        let (set, part) = db
            .set_for_part("Titania Prime Systems")
            .expect("Titania Prime Systems should belong to a set");
        assert_eq!(set.name, "Titania Prime Set");
        assert_eq!(part.drop_name, "Titania Prime Systems Blueprint");
        assert_eq!(part.required, 1);

        assert!(db.set_for_part("Forma Blueprint").is_none());
        assert!(db.sets().windows(2).all(|w| w[0].name <= w[1].name));
    }

    #[test]
    fn finds_parts_as_shown_in_the_inventory() {
        let db = Database::load_test_data().expect("Failed to load database");
        let name = |needle: &str| db.find_part(needle).map(|(_, part)| part.name.clone());

        assert_eq!(
            name("SagekPrimeBarrelBlueprint").as_deref(),
            Some("Sagek Prime Barrel")
        );
        assert_eq!(
            name("SagekPrimeBlueprint").as_deref(),
            Some("Sagek Prime Blueprint")
        );
        assert_eq!(
            name("GalariakPrlmeHandleBluepnnt").as_deref(),
            Some("Galariak Prime Handle")
        );
        assert_eq!(
            name("CobraCranePrimeBlade").as_deref(),
            Some("Cobra & Crane Prime Blade")
        );
        assert_eq!(
            name("kSagekPrimeBlueprint").as_deref(),
            Some("Sagek Prime Blueprint")
        );
        assert_eq!(name("AkboltoLink").as_deref(), Some("Akbolto Prime Link"));
        // Capitals and "I" for "l" in a short first word.
        assert_eq!(
            name("DUaIZorenPrimeBlade").as_deref(),
            Some("Dual Zoren Prime Blade")
        );
        // "Prime" lost: the part with "Blueprint" added is closer than the set's blueprint.
        assert_eq!(
            name("SagekBarrelBlueprint").as_deref(),
            Some("Sagek Prime Barrel")
        );
        assert_eq!(name("AyatanAmberStarBlueprint"), None);
        // Only the common ending matches.
        assert_eq!(name("AlentisPrimeHandle"), None);
        // Built weapons are not their parts.
        assert_eq!(name("AcceltraPrime"), None);
        assert_eq!(name("BoltorPrime"), None);
        assert_eq!(name("CorpusShipHangarScene"), None);
        assert_eq!(name(""), None);
    }

    #[test]
    fn weapon_blueprint_is_not_the_weapon_another_set_is_built_from() {
        let db = Database::load_test_data().expect("Failed to load database");
        let found = |needle: &str| {
            db.find_part(needle)
                .map(|(set, part)| (set.name.clone(), part.name.clone(), part.ducats))
        };
        let part =
            |set: &str, name: &str, ducats| Some((set.to_string(), name.to_string(), ducats));

        // Two Lex Primes make Aklex Prime, so "Lex Prime" is a part of that set.
        assert_eq!(
            found("LexPrimeBlueprint"),
            part("Lex Prime Set", "Lex Prime Blueprint", 25)
        );
        assert_eq!(
            found("LexPrimeBluepnnt"),
            part("Lex Prime Set", "Lex Prime Blueprint", 25)
        );
        assert_eq!(
            found("BroncoPrimeBlueprint"),
            part("Bronco Prime Set", "Bronco Prime Blueprint", 15)
        );
        assert_eq!(
            found("VastoPrimeBlueprint"),
            part("Vasto Prime Set", "Vasto Prime Blueprint", 45)
        );
        assert_eq!(
            found("MagnusPrimeBlueprint"),
            part("Magnus Prime Set", "Magnus Prime Blueprint", 15)
        );
        // The finished weapon still is the part of the set it is built into.
        assert_eq!(found("LexPrime"), part("Aklex Prime Set", "Lex Prime", 0));
        assert_eq!(
            found("AklexPrimeBlueprint"),
            part("Aklex Prime Set", "Aklex Prime Blueprint", 45)
        );
    }

    #[test]
    pub fn can_find_fuzzy_items() {
        let db = Database::load_test_data().expect("Failed to load database");

        let item = db
            .find_item("Akstlett Prlme Recver", None)
            .expect("Failed to fuzzy find Akstiletto Prime Receiver in database");
        assert_eq!(item.name, "Akstiletto Prime Receiver");

        let item = db
            .find_item("ctavio Prlme Blueprnt", None)
            .expect("Failed to fuzzy find Octavia Prime Blueprint in database");
        assert_eq!(item.name, "Octavia Prime Blueprint");

        let item = db
            .find_item("Oclavia Prime Syslems\nBlueprint\n", None)
            .expect("Failed to fuzzy find Octavia Prime Blueprint in database");
        assert_eq!(item.name, "Octavia Prime Systems");
    }

    #[test]
    fn validate_shared_relic_values() {
        let database = Database::load_test_data().expect("Failed to load database");

        for (name, relic) in &database.relics.lith {
            println!("{name} {relic:#?}");
            assert_relative_eq!(
                database.shared_relic_value(relic, Refinement::Radiant, 4),
                database.shared_relic_value_bruteforce(relic, Refinement::Radiant, 4),
                epsilon = 0.01
            );
        }
        for (name, relic) in &database.relics.meso {
            println!("{name} {relic:#?}");
            assert_relative_eq!(
                database.shared_relic_value(relic, Refinement::Radiant, 4),
                database.shared_relic_value_bruteforce(relic, Refinement::Radiant, 4),
                epsilon = 0.01
            );
        }
        for (name, relic) in &database.relics.neo {
            println!("{name} {relic:#?}");
            assert_relative_eq!(
                database.shared_relic_value(relic, Refinement::Radiant, 4),
                database.shared_relic_value_bruteforce(relic, Refinement::Radiant, 4),
                epsilon = 0.01
            );
        }
        for (name, relic) in &database.relics.axi {
            println!("{name} {relic:#?}");
            assert_relative_eq!(
                database.shared_relic_value(relic, Refinement::Radiant, 4),
                database.shared_relic_value_bruteforce(relic, Refinement::Radiant, 4),
                epsilon = 0.01
            );
        }
    }

    #[test]
    fn relic_with_an_unpriced_reward_keeps_the_value_of_the_others() {
        let database = Database::load_test_data().expect("Failed to load database");
        let mut relic = database
            .relics
            .lith
            .values()
            .find(|relic| database.shared_relic_value(relic, Refinement::Radiant, 4) > 0.0)
            .expect("test data has a valued relic")
            .clone();
        relic.common1 = "Unpriced Prime Part".to_string();

        let value = database.shared_relic_value(&relic, Refinement::Radiant, 4);
        assert!(value > 0.0);
        assert_relative_eq!(
            value,
            database.shared_relic_value_bruteforce(&relic, Refinement::Radiant, 4),
            epsilon = 0.01
        );
    }
}
