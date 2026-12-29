use strsim::levenshtein;

use crate::error::{DatabaseError, Result};

use super::{Database, Item, PrimeSet, SetPart};

/// Makes letters the same that OCR cannot tell apart in the game's font: a capital and its
/// small letter, and "I" and "l". A short first word ("Dual" read as "DUaI") would otherwise
/// have more errors than it may have.
fn fold_lookalikes(text: &str) -> String {
    text.chars()
        .map(|c| match c.to_ascii_lowercase() {
            'l' => 'i',
            other => other,
        })
        .collect()
}

impl Database {
    pub fn find_item(&self, needle: &str, threshold: Option<usize>) -> Option<&Item> {
        let needle_clean = needle.replace([' ', '\n'], "");
        let needle_is_set = needle_clean.ends_with("Set");
        self.items
            .iter()
            .zip(&self.match_keys)
            .filter(|(item, _)| needle_is_set || !item.name.ends_with("Set"))
            .filter_map(|(item, match_key)| {
                let distance = levenshtein(match_key, &needle_clean);
                let current_threshold = threshold.unwrap_or(item.drop_name.len() / 3);
                (distance <= current_threshold).then_some((item, distance))
            })
            .min_by_key(|(_, distance)| *distance)
            .map(|(item, _)| item)
    }

    /// Fuzzy-matches inventory text against the parts of all prime sets.
    ///
    /// Unlike [`Self::find_item`], this also finds parts without a known price. The inventory
    /// lists unbuilt parts as blueprints ("Sagek Prime Barrel Blueprint"), so each part is
    /// compared both with and without a trailing "Blueprint". A part that is a finished weapon
    /// ("Lex Prime", two of which make Aklex Prime) is the exception: its name with "Blueprint"
    /// is the blueprint of that weapon, which is a part of its own. `needle` is expected
    /// without spaces, like the output of `normalize_string`.
    pub fn find_part(&self, needle: &str) -> Option<(&PrimeSet, &SetPart)> {
        if needle.is_empty() {
            return None;
        }
        self.sets()
            .iter()
            .flat_map(|set| set.parts.iter().map(move |part| (set, part)))
            .filter_map(|(set, part)| {
                let key: String = part
                    .name
                    .chars()
                    .filter(char::is_ascii_alphabetic)
                    .collect();
                // The first word names the weapon or frame and must match on its own, so a
                // garbled name with a common ending ("… Prime Handle") is not taken for any
                // part with that ending.
                let first_word: String = part
                    .name
                    .split(' ')
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(char::is_ascii_alphabetic)
                    .collect();
                let first_word = fold_lookalikes(&first_word);
                // A stray letter from the item art may come first.
                let first_word_matches = (0..=2).any(|skip| {
                    let prefix: String = needle.chars().skip(skip).take(first_word.len()).collect();
                    levenshtein(&first_word, &fold_lookalikes(&prefix)) <= first_word.len() / 3
                });
                if !first_word_matches {
                    return None;
                }
                // Words over bright item art are sometimes lost; "Prime" is the one that
                // carries the least information.
                let without_prime = key.replacen("Prime", "", 1);
                let mut distance = levenshtein(&key, needle);
                let blueprint_is_another_part = self
                    .part_index
                    .contains_key(&format!("{} Blueprint", part.name));
                if !blueprint_is_another_part {
                    distance = distance.min(levenshtein(&format!("{key}Blueprint"), needle));
                }
                // Leaving out a word removes much of the evidence, so the rest must be close.
                let shortened = levenshtein(&without_prime, needle);
                if shortened <= without_prime.len().min(needle.len()) / 6 {
                    distance = distance.min(shortened);
                }
                // Measured against the shorter text, so a built item ("Acceltra Prime") is not
                // taken for one of its parts ("Acceltra Prime Stock").
                let limit = key.len().min(needle.len()) / 3;
                (distance <= limit).then_some(((set, part), distance))
            })
            .min_by_key(|(_, distance)| *distance)
            .map(|(found, _)| found)
    }

    pub fn find_item_exact(&self, needle: &str) -> Result<&Item> {
        self.items
            .iter()
            .find(|item| item.name == needle)
            .ok_or_else(|| DatabaseError::ItemNotFound(needle.to_string()).into())
    }
}
