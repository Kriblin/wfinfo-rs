//! Snap-it: values for the items on the inventory screen.
//!
//! The idea comes from WFinfo: one screenshot of the inventory, and every prime part on it gets
//! its value. The screenshot is filtered to the item name color, read with Tesseract word by
//! word, grouped into tile names, and matched against the prime parts of the database.

pub mod layout;
pub mod ocr;

use image::DynamicImage;
use log::debug;

use crate::{
    database::Database,
    error::Result,
    error::ThemeError,
    ocr::{Word, normalize_string},
    theme::Theme,
};

use layout::{Rect, TextGroup, count_window, find_count, find_names, label_area, unread_cells};

/// A prime part recognized on the inventory screen.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapItem {
    /// Canonical part name, e.g. "Sagek Prime Barrel".
    pub item_name: String,
    /// Set the part belongs to, e.g. "Sagek Prime Set".
    pub set_name: String,
    /// Number of this part shown on the tile.
    pub count: u32,
    /// Where the name is, in screenshot pixels.
    pub rect: Rect,
    pub platinum: f32,
    pub ducats: usize,
}

/// Everything recognized on one inventory screenshot.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapResult {
    pub items: Vec<SnapItem>,
    /// UI theme the screenshot was read with.
    pub theme: Theme,
    /// Size of the screenshot in pixels.
    pub image_width: u32,
    pub image_height: u32,
}

/// Whether a tile name ends with a rank such as "[30]". Brackets alone are no evidence: OCR
/// often reads them from item art.
fn has_rank(text: &str) -> bool {
    text.split('[')
        .skip(1)
        .any(|after| after.starts_with(|c: char| c.is_ascii_digit()))
}

/// Removes ranks such as "[30]" from tile names.
fn strip_brackets(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => result.push(c),
            _ => {}
        }
    }
    result
}

/// Matches tile names against the database and reads the count of each part.
///
/// `read_count` reads the count window of a tile on its own. It is tried first: only the
/// digits next to the check mark are read, which makes it more reliable than the words of the
/// whole screen, where icons and art sometimes change a digit. The words are the fallback when
/// the window cannot be read.
///
/// `read_label` reads the name of one tile on its own. It is asked for the tiles between the
/// recognized ones whose name matched no part: in the words of the whole screen a name is
/// sometimes garbled or missing.
pub fn recognize_items(
    words: &[Word],
    image_height: u32,
    database: &Database,
    mut read_count: impl FnMut(Rect) -> Option<u32>,
    mut read_label: impl FnMut(Rect) -> Option<(String, Rect)>,
) -> Vec<SnapItem> {
    let mut item_for = |name: &TextGroup| -> Option<SnapItem> {
        let needle = normalize_string(&strip_brackets(&name.text));
        let Some((set, part)) = database.find_part(&needle) else {
            debug!("Snap-it: no part for {:?}", name.text);
            return None;
        };
        let window = count_window(name, image_height);
        let from_window = read_count(window);
        let from_words = find_count(words, name, image_height);
        debug!(
            "Snap-it: {:?} at {:?} in the column at {} -> {}; count window {window:?}: \
             {from_window:?}, from the words: {from_words:?}",
            name.text, name.rect, name.column_center, part.name
        );
        Some(SnapItem {
            item_name: part.name.clone(),
            set_name: set.name.clone(),
            count: from_window.or(from_words).unwrap_or(1),
            rect: name.rect,
            platinum: part.platinum,
            ducats: part.ducats,
        })
    };

    let mut items: Vec<SnapItem> = Vec::new();
    // Names that need no second look: parts, and built items.
    let mut settled: Vec<TextGroup> = Vec::new();
    for name in find_names(words, image_height) {
        // Built items show their rank ("Ash Prime [30]"); parts never do.
        if has_rank(&name.text) {
            debug!("Snap-it: skipping built item {:?}", name.text);
            settled.push(name);
        } else if let Some(item) = item_for(&name) {
            items.push(item);
            settled.push(name);
        }
    }

    for (column_center, row_bottom) in unread_cells(&settled, image_height) {
        let Some((text, rect)) = read_label(label_area(column_center, row_bottom, image_height))
        else {
            continue;
        };
        debug!("Snap-it: read again at column {column_center}, row {row_bottom}: {text:?}");
        if has_rank(&text) {
            continue;
        }
        let name = TextGroup {
            text,
            rect,
            column_center,
        };
        items.extend(item_for(&name));
    }
    sort_in_screen_order(&mut items);
    items
}

/// Sorts items the way the tiles are on the screen: row by row, left to right.
///
/// Names are aligned at the bottom of their tiles; a two-line name starts higher than a
/// one-line name in the same row. Rows are therefore told apart by the bottom edge, with a
/// tolerance for descenders.
fn sort_in_screen_order(items: &mut [SnapItem]) {
    items.sort_by_key(|item| item.rect.bottom);
    let mut row = 0;
    let mut row_bottom = None;
    let mut rows = Vec::with_capacity(items.len());
    for item in items.iter() {
        let tolerance = item.rect.height().max(1);
        if row_bottom.is_some_and(|bottom: i32| item.rect.bottom - bottom > tolerance) {
            row += 1;
        }
        if row_bottom.is_none_or(|bottom| item.rect.bottom - bottom > tolerance) {
            row_bottom = Some(item.rect.bottom);
        }
        rows.push(row);
    }
    let mut keyed: Vec<(usize, SnapItem)> = rows.into_iter().zip(items.iter().cloned()).collect();
    keyed.sort_by_key(|(row, item)| (*row, item.rect.left));
    for (slot, (_, item)) in items.iter_mut().zip(keyed) {
        *slot = item;
    }
}

/// Runs Snap-it on an inventory screenshot. The theme is detected from the screen header.
pub fn snap(image: &DynamicImage, database: &Database) -> Result<SnapResult> {
    let theme = ocr::detect_inventory_theme(image).ok_or_else(|| {
        ThemeError::DetectionError("No theme colored text on the inventory screen".to_string())
    })?;
    snap_with_theme(image, theme, database)
}

/// Runs Snap-it on an inventory screenshot with a known theme.
pub fn snap_with_theme(
    image: &DynamicImage,
    theme: Theme,
    database: &Database,
) -> Result<SnapResult> {
    let words = ocr::read_words(image, &theme)?;
    debug!("Snap-it: {} words with theme {theme:?}", words.len());
    let read_count = |area: Rect| match ocr::read_count(image, &theme, area) {
        Ok(count) => count,
        Err(err) => {
            debug!("Snap-it: failed to read count at {area:?}: {err}");
            None
        }
    };
    let read_label = |area: Rect| match ocr::read_label(image, &theme, area) {
        Ok(label) => label,
        Err(err) => {
            debug!("Snap-it: failed to read the name at {area:?}: {err}");
            None
        }
    };
    Ok(SnapResult {
        items: recognize_items(&words, image.height(), database, read_count, read_label),
        theme,
        image_width: image.width(),
        image_height: image.height(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item_at(name: &str, left: i32, top: i32, bottom: i32) -> SnapItem {
        SnapItem {
            item_name: name.to_string(),
            set_name: String::new(),
            count: 1,
            rect: Rect {
                left,
                top,
                right: left + 130,
                bottom,
            },
            platinum: 0.0,
            ducats: 0,
        }
    }

    #[test]
    fn items_are_in_screen_order() {
        let mut items = vec![
            // Second row.
            item_at("D", 100, 787, 830),
            // First row: a two-line name, a one-line name, and one with a descender.
            item_at("C", 500, 365, 386),
            item_at("B", 300, 343, 381),
            item_at("A", 100, 365, 381),
        ];
        sort_in_screen_order(&mut items);
        let names: Vec<_> = items.iter().map(|item| item.item_name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C", "D"]);
    }

    #[test]
    fn detects_ranks() {
        assert!(has_rank("Ash Prime [30]"));
        assert!(has_rank("Dethcube Prime [30"));
        assert!(!has_rank("Akarius P\\I'il;’](} Link"));
        assert!(!has_rank("Akjagal Pr‘i]m Link"));
    }

    #[test]
    fn strips_ranks() {
        assert_eq!(strip_brackets("Ash Prime [30]"), "Ash Prime ");
        assert_eq!(strip_brackets("Dethcube Prime [30"), "Dethcube Prime ");
        assert_eq!(
            strip_brackets("Sagek Prime Blueprint"),
            "Sagek Prime Blueprint"
        );
    }

    fn word(text: &str, left: i32, top: i32, width: i32) -> Word {
        Word {
            text: text.to_string(),
            left,
            top,
            width,
            height: 16,
            confidence: 90.0,
        }
    }

    /// The words of a two-line name ("Sagek Prime" over `part`) on the tile centered at
    /// `center`, in the row whose names end at 381.
    fn name_words(center: i32, first: &str, part: &str) -> Vec<Word> {
        vec![
            word(first, center - 62, 343, 60),
            word("Prime", center + 4, 343, 58),
            word(part, center - 39, 365, 78),
        ]
    }

    fn names(items: &[SnapItem]) -> Vec<&str> {
        items.iter().map(|item| item.item_name.as_str()).collect()
    }

    #[test]
    fn name_that_matched_no_part_is_read_again() {
        let db = Database::load_test_data().expect("Failed to load database");
        // Three tiles; the name in the middle was garbled.
        let mut words = name_words(170, "Sagek", "Barrel");
        words.extend(name_words(378, "Sa", "ek"));
        words.extend(name_words(585, "Sagek", "Receiver"));

        let mut asked = Vec::new();
        let items = recognize_items(
            &words,
            1080,
            &db,
            |_| None,
            |area| {
                asked.push(area);
                let rect = Rect {
                    left: 316,
                    top: 343,
                    right: 440,
                    bottom: 381,
                };
                Some(("Sagek Prime Blueprint".to_string(), rect))
            },
        );
        assert_eq!(
            names(&items),
            [
                "Sagek Prime Barrel",
                "Sagek Prime Blueprint",
                "Sagek Prime Receiver"
            ]
        );
        assert_eq!(asked.len(), 1);
        assert!((asked[0].center_x() - 378).abs() <= 2, "{asked:?}");
        assert!(asked[0].top < 343 && asked[0].bottom > 381, "{asked:?}");
    }

    #[test]
    fn read_again_counts_like_any_other_tile() {
        let db = Database::load_test_data().expect("Failed to load database");
        let mut words = name_words(170, "Sagek", "Barrel");
        words.extend(name_words(585, "Sagek", "Receiver"));
        let rect = Rect {
            left: 316,
            top: 343,
            right: 440,
            bottom: 381,
        };
        let items = recognize_items(
            &words,
            1080,
            &db,
            // The count window of the tile in the middle.
            |window| ((window.center_x() - 332).abs() < 20).then_some(3),
            |_| Some(("Sagek Prime Blueprint".to_string(), rect)),
        );
        let counts: Vec<u32> = items.iter().map(|item| item.count).collect();
        assert_eq!(counts, [1, 3, 1]);
        assert_eq!(items[1].rect, rect);
    }

    #[test]
    fn built_items_and_empty_tiles_are_not_parts() {
        let db = Database::load_test_data().expect("Failed to load database");
        let mut words = name_words(170, "Sagek", "Barrel");
        // A built item with its rank: nothing to read again.
        words.extend([word("Ash", 340, 365, 30), word("Prime", 376, 365, 50)]);
        words.push(word("[30]", 432, 365, 30));
        words.extend(name_words(793, "Sagek", "Receiver"));

        let mut asked = 0;
        let items = recognize_items(
            &words,
            1080,
            &db,
            |_| None,
            |_| {
                asked += 1;
                // The tile in the third column is empty; a rank read on a second look is
                // no part either.
                (asked > 1).then(|| ("Sagek Prime [30]".to_string(), Rect::of_word(&words[0])))
            },
        );
        assert_eq!(
            names(&items),
            ["Sagek Prime Barrel", "Sagek Prime Receiver"]
        );
        assert_eq!(asked, 1);
    }

    /// Runs Snap-it on every screenshot in `test-images/snapit/` and compares the result with
    /// the checked `labels.json`. Skipped while there are no labels.
    #[test]
    fn snapit_images_match_labels() {
        use std::collections::BTreeMap;

        use crate::capture::labels::{LABELS_FILE_NAME, SNAPIT_TEST_IMAGES_DIR, SnapLabel};
        use indexmap::IndexMap;

        let dir = std::path::Path::new(SNAPIT_TEST_IMAGES_DIR);
        let Ok(content) = std::fs::read_to_string(dir.join(LABELS_FILE_NAME)) else {
            eprintln!("Skipping: no {SNAPIT_TEST_IMAGES_DIR}/{LABELS_FILE_NAME}");
            return;
        };
        let labels: IndexMap<String, SnapLabel> =
            serde_json::from_str(&content).expect("labels.json should be in the Snap-it format");
        let db = Database::load_test_data().expect("Failed to load database");

        let (mut expected_total, mut found_correct, mut found_wrong) = (0, 0, 0);
        for (file_name, label) in labels {
            let path = dir.join(&file_name);
            let bytes = std::fs::read(&path).expect("labelled image should exist");
            assert!(
                !bytes.starts_with(b"version https://git-lfs"),
                "{} is a Git LFS pointer. Run `git lfs pull`.",
                path.display()
            );
            let image = image::load_from_memory(&bytes).expect("image should decode");
            let result = snap(&image, &db).expect("Snap-it should run");
            assert_eq!(result.theme, label.theme, "{file_name}: theme");

            let mut expected: BTreeMap<(String, u32), usize> = BTreeMap::new();
            for item in &label.items {
                *expected.entry((item.name.clone(), item.count)).or_default() += 1;
            }
            expected_total += label.items.len();
            for item in &result.items {
                let key = (item.item_name.clone(), item.count);
                match expected.get_mut(&key).filter(|left| **left > 0) {
                    Some(left) => {
                        *left -= 1;
                        found_correct += 1;
                    }
                    None => {
                        eprintln!("{file_name}: unexpected {key:?}");
                        found_wrong += 1;
                    }
                }
            }
            for ((name, count), left) in expected {
                if left > 0 {
                    eprintln!("{file_name}: missed {left} x ({name}, {count})");
                }
            }
        }

        // Most labelled parts found, and at most one wrong result per ten expected parts.
        // Tesseract versions differ in a few words on these screenshots (5.5.0 in CI finds two
        // parts fewer than 5.5.5), so the bar leaves room for that and catches regressions.
        let recall = found_correct as f32 / expected_total.max(1) as f32;
        assert!(
            recall >= 0.85,
            "found {found_correct} of {expected_total} parts"
        );
        assert!(
            found_wrong * 10 <= expected_total.max(1),
            "{found_wrong} wrong results for {expected_total} parts"
        );
    }
}
