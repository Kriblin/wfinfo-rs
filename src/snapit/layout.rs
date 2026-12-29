//! Groups OCR words into item names and finds the stack count of each item.
//!
//! On the inventory screen every item is a tile in a grid: the name sits centered at the
//! bottom (one or two lines), and the number of items is shown next to a check mark in the
//! top-left corner. Words are assigned to grid columns first, so a name stays together even
//! when a word in the middle was not read, and names of neighbouring tiles never merge.
//! Sizes are given for a 1080p screen and scaled by the screenshot height.
//!
//! The tiles are not the same size on every screen (188 px and 178 px have been seen at the
//! same UI scale), so nothing is placed from the edges of a tile: the count is looked for in a
//! window above the name that holds the check mark in either case.

use crate::ocr::Word;

/// Height the layout constants refer to.
const BASE_HEIGHT: f32 = 1080.0;
/// Width of one inventory tile, and distance between tile columns, at 1080p.
const TILE_WIDTH: f32 = 188.0;
const COLUMN_PITCH: f32 = 207.6;
/// The window with the check mark and the count, relative to the center of the tile column
/// and the bottom of the name, at 1080p.
///
/// The check mark is 22 px wide and high. On 188 px tiles it starts 85 px left of the center
/// and 175 px above the name (180 px if the name has a descender), on 178 px tiles 80 px left
/// and 164 px above. The window leaves at least 14 px around it in both cases, and ends above
/// the item art and below the names of the row above.
const COUNT_WINDOW_LEFT: f32 = -104.0;
const COUNT_WINDOW_RIGHT: f32 = 12.0;
const COUNT_WINDOW_TOP: f32 = -198.0;
const COUNT_WINDOW_BOTTOM: f32 = -125.0;
/// Where the center of a word must be to be the count, relative to the bottom of the name:
/// the middle of the check mark is between 170 and 153 px above it. Item art starts right
/// below.
const COUNT_WORD_TOP: f32 = -182.0;
const COUNT_WORD_BOTTOM: f32 = -148.0;
/// Right of this, relative to the center of the tile column, is item art.
const COUNT_WORD_RIGHT: f32 = 6.0;
/// The area with the name of a tile, relative to the center of its column and the bottom of
/// the names in its row. A name has at most two lines of 21 px; a descender reaches 5 px
/// lower.
const LABEL_HALF_WIDTH: f32 = 100.0;
const LABEL_TOP: f32 = -48.0;
const LABEL_BOTTOM: f32 = 8.0;
/// Names in one row of tiles end at the same height, give or take a descender.
const ROW_TOLERANCE: f32 = 12.0;
/// Left of this, relative to the center of the tile column, is the check mark, not the count.
const COUNT_NUMBER_LEFT: f32 = -64.0;
/// Height range of label words at 1080p; anything else is noise from the item art.
const MIN_WORD_HEIGHT: f32 = 9.0;
const MAX_WORD_HEIGHT: f32 = 45.0;
/// Lines shorter than this at 1080p are not used to find the grid columns.
const MIN_GRID_LINE_WIDTH: f32 = 60.0;

/// An axis-aligned rectangle in screenshot pixels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn of_word(word: &Word) -> Self {
        Self {
            left: word.left,
            top: word.top,
            right: word.right(),
            bottom: word.bottom(),
        }
    }

    pub fn union(self, other: Rect) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn center_x(&self) -> i32 {
        (self.left + self.right) / 2
    }

    pub fn center_y(&self) -> i32 {
        (self.top + self.bottom) / 2
    }

    fn contains_center_of(&self, other: Rect) -> bool {
        (self.left..=self.right).contains(&other.center_x())
            && (self.top..=self.bottom).contains(&other.center_y())
    }
}

/// Words that belong together: one item name on its tile.
#[derive(Clone, Debug, PartialEq)]
pub struct TextGroup {
    pub text: String,
    pub rect: Rect,
    /// Horizontal center of the tile column the name is in.
    pub column_center: i32,
}

/// A line of text: words with the same bottom edge.
#[derive(Clone, Debug)]
struct Line {
    words: Vec<String>,
    rect: Rect,
}

fn scale_for(image_height: u32) -> f32 {
    image_height as f32 / BASE_HEIGHT
}

fn is_label_word(word: &Word, scale: f32) -> bool {
    let height = word.height as f32 / scale;
    (MIN_WORD_HEIGHT..=MAX_WORD_HEIGHT).contains(&height)
        && word.text.chars().any(|c| c.is_alphanumeric() || c == '&')
}

/// Parses a stack count such as "2", "@2" (check mark read as a symbol) or "x12".
pub fn parse_count(text: &str) -> Option<u32> {
    // Ranks such as "[30]" are not counts.
    if text.contains(['[', ']']) {
        return None;
    }
    let trimmed = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let trimmed = trimmed
        .strip_prefix(['x', 'X'])
        .unwrap_or(trimmed)
        .trim_end_matches(|c: char| !c.is_alphanumeric());
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    trimmed.parse().ok().filter(|&count| count > 0)
}

/// Joins words into lines: same bottom edge, and horizontal gaps of at most `max_gap`
/// word heights.
fn group_lines(words: &[&Word], max_gap: f32) -> Vec<Line> {
    let mut sorted: Vec<&Word> = words.to_vec();
    sorted.sort_by_key(|word| (word.left, word.bottom()));

    let mut lines: Vec<Line> = Vec::new();
    for word in sorted {
        let rect = Rect::of_word(word);
        let height = rect.height().max(1);
        let joined = lines.iter_mut().find(|line| {
            let line_height = line.rect.height().max(1);
            // Words over item art often take some art above them into their box, so rows are
            // compared by the bottom edge, which stays on the text.
            let same_row = (line.rect.bottom - rect.bottom).abs() <= height.min(line_height) / 2;
            let gap = rect.left - line.rect.right;
            same_row && gap as f32 <= height.max(line_height) as f32 * max_gap
        });
        match joined {
            Some(line) => {
                line.words.push(word.text.clone());
                line.rect = line.rect.union(rect);
            }
            None => lines.push(Line {
                words: vec![word.text.clone()],
                rect,
            }),
        }
    }
    lines
}

/// Joins lines into names: a line directly below another one.
fn group_names(mut lines: Vec<Line>, column_center: i32) -> Vec<TextGroup> {
    lines.sort_by_key(|line| (line.rect.top, line.rect.left));

    let mut groups: Vec<(Vec<String>, Rect)> = Vec::new();
    for line in lines {
        let line_height = line.rect.height().max(1);
        let joined = groups.iter_mut().find(|(_, rect)| {
            let vertical_gap = line.rect.top - rect.bottom;
            (-line_height / 2..=line_height).contains(&vertical_gap)
        });
        let text = line.words.join(" ");
        match joined {
            Some((texts, rect)) => {
                texts.push(text);
                *rect = rect.union(line.rect);
            }
            None => groups.push((vec![text], line.rect)),
        }
    }

    groups
        .into_iter()
        .map(|(texts, rect)| TextGroup {
            text: texts.join(" "),
            rect,
            column_center,
        })
        .collect()
}

/// How far from the columns found so far a line may be to count in the next, finer fit, as a
/// part of the column pitch.
const COLUMN_FIT_TOLERANCES: [f32; 2] = [0.15, 0.08];

/// The mean of `centers` as positions within one `pitch`, each weighted by the width of its
/// line.
fn mean_phase(centers: impl Iterator<Item = (f32, f32)>, pitch: f32) -> Option<f32> {
    let (mut sin, mut cos) = (0.0f32, 0.0f32);
    for (center, width) in centers {
        let angle = center / pitch * std::f32::consts::TAU;
        sin += angle.sin() * width;
        cos += angle.cos() * width;
    }
    if sin == 0.0 && cos == 0.0 {
        return None;
    }
    Some(sin.atan2(cos).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * pitch)
}

/// Finds the horizontal offset of the tile grid: names are centered on their tiles, so the
/// centers of well-read lines repeat with the column pitch.
///
/// Other text on the screen (the title, the panel at the side) is not on the grid and would
/// pull the offset away from the tiles. Lines wider than a tile are left out, and the fit is
/// repeated with only the lines near the columns found so far.
fn column_phase(lines: &[Line], pitch: f32, scale: f32) -> Option<f32> {
    let grid_lines: Vec<(f32, f32)> = lines
        .iter()
        .map(|line| (line.rect.center_x() as f32, line.rect.width() as f32))
        .filter(|(_, width)| (MIN_GRID_LINE_WIDTH * scale..=TILE_WIDTH * scale).contains(width))
        .collect();
    let mut phase = mean_phase(grid_lines.iter().copied(), pitch)?;
    for tolerance in COLUMN_FIT_TOLERANCES {
        let near = grid_lines.iter().copied().filter(|(center, _)| {
            let offset = (center - phase).rem_euclid(pitch);
            offset.min(pitch - offset) <= tolerance * pitch
        });
        if let Some(finer) = mean_phase(near, pitch) {
            phase = finer;
        }
    }
    Some(phase)
}

/// Groups the OCR words of an inventory screenshot into item names.
pub fn find_names(words: &[Word], image_height: u32) -> Vec<TextGroup> {
    let scale = scale_for(image_height);
    let pitch = COLUMN_PITCH * scale;
    let label_words: Vec<&Word> = words
        .iter()
        .filter(|word| is_label_word(word, scale))
        .collect();

    let Some(phase) = column_phase(&group_lines(&label_words, 1.5), pitch, scale) else {
        return Vec::new();
    };
    let column_of = |word: &Word| ((word.left + word.width / 2) as f32 - phase) / pitch;

    let mut columns: Vec<(i32, Vec<&Word>)> = Vec::new();
    for word in label_words {
        let column = column_of(word).round() as i32;
        match columns.iter_mut().find(|(known, _)| *known == column) {
            Some((_, words)) => words.push(word),
            None => columns.push((column, vec![word])),
        }
    }

    let mut names: Vec<TextGroup> = columns
        .into_iter()
        .flat_map(|(column, words)| {
            let center = (phase + column as f32 * pitch).round() as i32;
            // Within a column, words on one row belong to the same name, however far apart.
            group_names(group_lines(&words, f32::INFINITY), center)
        })
        .collect();
    names.sort_by_key(|name| (name.rect.top, name.rect.left));
    names
}

/// The part of the screenshot where the tile with `name` shows its check mark (or another
/// icon) with the count right of it. It is wider than both, so they are in it whole on tiles
/// of either size and when the column is a few pixels off.
pub fn count_window(name: &TextGroup, image_height: u32) -> Rect {
    let scale = scale_for(image_height);
    let (center, bottom) = (name.column_center as f32, name.rect.bottom as f32);
    Rect {
        left: (center + COUNT_WINDOW_LEFT * scale) as i32,
        top: (bottom + COUNT_WINDOW_TOP * scale) as i32,
        right: (center + COUNT_WINDOW_RIGHT * scale) as i32,
        bottom: (bottom + COUNT_WINDOW_BOTTOM * scale) as i32,
    }
}

/// Finds the stack count of the tile with `name` among the OCR words: a number in the
/// [`count_window`] of the tile, at the height of the check mark.
///
/// The check mark in front of the number is often read as a symbol ("@2"), so such a word may
/// start where the check mark is. A plain number must start right of it: other icons in that
/// corner are sometimes read as digits.
pub fn find_count(words: &[Word], name: &TextGroup, image_height: u32) -> Option<u32> {
    let scale = scale_for(image_height);
    let (center, bottom) = (name.column_center as f32, name.rect.bottom as f32);
    let window = count_window(name, image_height);
    let area = Rect {
        top: (bottom + COUNT_WORD_TOP * scale) as i32,
        bottom: (bottom + COUNT_WORD_BOTTOM * scale) as i32,
        right: (center + COUNT_WORD_RIGHT * scale) as i32,
        ..window
    };
    let number_left = (center + COUNT_NUMBER_LEFT * scale) as i32;
    words
        .iter()
        .filter(|word| {
            let rect = Rect::of_word(word);
            let starts_with_digit = word.text.starts_with(|c: char| c.is_ascii_digit());
            area.contains_center_of(rect) && (!starts_with_digit || rect.left >= number_left)
        })
        .find_map(|word| parse_count(&word.text))
}

/// The area of the screenshot with the name of the tile in the column at `column_center`,
/// in the row whose names end at `row_bottom`.
pub fn label_area(column_center: i32, row_bottom: i32, image_height: u32) -> Rect {
    let scale = scale_for(image_height);
    let (center, bottom) = (column_center as f32, row_bottom as f32);
    Rect {
        left: (center - LABEL_HALF_WIDTH * scale) as i32,
        top: (bottom + LABEL_TOP * scale) as i32,
        right: (center + LABEL_HALF_WIDTH * scale) as i32,
        bottom: (bottom + LABEL_BOTTOM * scale) as i32,
    }
}

/// Tiles whose name is not among `settled`, the names that were made sense of, as (center of
/// the column, bottom of the names in the row).
///
/// Only rows and the span of columns with a settled name are looked at: there the grid is
/// known. Such a tile is empty, or its name was read badly in the pass over the whole screen.
pub fn unread_cells(settled: &[TextGroup], image_height: u32) -> Vec<(i32, i32)> {
    let scale = scale_for(image_height);
    let pitch = COLUMN_PITCH * scale;
    let tolerance = (ROW_TOLERANCE * scale) as i32;
    let centers = settled.iter().map(|name| name.column_center);
    let (Some(first), Some(last)) = (centers.clone().min(), centers.max()) else {
        return Vec::new();
    };
    let mut rows: Vec<i32> = Vec::new();
    for name in settled {
        if !rows
            .iter()
            .any(|row| (row - name.rect.bottom).abs() <= tolerance)
        {
            rows.push(name.rect.bottom);
        }
    }
    rows.sort_unstable();

    let columns = ((last - first) as f32 / pitch).round() as i32;
    let mut cells = Vec::new();
    for row in rows {
        for column in 0..=columns {
            let center = first + (column as f32 * pitch).round() as i32;
            let read = settled.iter().any(|name| {
                ((name.column_center - center).abs() as f32) < pitch / 2.0
                    && (name.rect.bottom - row).abs() <= tolerance
            });
            if !read {
                cells.push((center, row));
            }
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, left: i32, top: i32, width: i32, height: i32) -> Word {
        Word {
            text: text.to_string(),
            left,
            top,
            width,
            height,
            confidence: 90.0,
        }
    }

    fn texts(names: &[TextGroup]) -> Vec<&str> {
        names.iter().map(|name| name.text.as_str()).collect()
    }

    #[test]
    fn parses_counts() {
        assert_eq!(parse_count("2"), Some(2));
        assert_eq!(parse_count("@2"), Some(2));
        assert_eq!(parse_count("©230"), Some(230));
        assert_eq!(parse_count("x12"), Some(12));
        assert_eq!(parse_count("[30]"), None);
        assert_eq!(parse_count("Prime"), None);
        assert_eq!(parse_count("0"), None);
    }

    #[test]
    fn two_line_name_on_one_tile() {
        // "Galariak Prime" / "Blade Blueprint", centered at the bottom of the first tile.
        let words = [
            word("Galariak", 105, 787, 70, 20),
            word("Prime", 182, 787, 52, 20),
            word("Blade", 103, 809, 50, 20),
            word("Blueprint", 160, 809, 78, 20),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Galariak Prime Blade Blueprint"]);
        assert_eq!(
            names[0].rect,
            Rect {
                left: 103,
                top: 787,
                right: 238,
                bottom: 829
            }
        );
        assert!((names[0].column_center - 170).abs() <= 2);
    }

    #[test]
    fn neighbouring_tiles_stay_separate() {
        let words = [
            word("Sagek", 500, 787, 50, 20),
            word("Prime", 556, 787, 50, 20),
            word("Barrel", 612, 787, 58, 20),
            word("Blueprint", 548, 809, 74, 20),
            word("Sagek", 737, 787, 50, 20),
            word("Prime", 793, 787, 50, 20),
            word("Receiver", 712, 809, 72, 20),
            word("Blueprint", 790, 809, 84, 20),
            // A short word at the right edge of a tile and one at the left edge of the next.
            word("Link", 834, 365, 34, 16),
            word("Akarius", 938, 365, 62, 16),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(
            texts(&names),
            [
                "Link",
                "Akarius",
                "Sagek Prime Barrel Blueprint",
                "Sagek Prime Receiver Blueprint"
            ]
        );
    }

    #[test]
    fn name_with_an_unread_word_stays_together() {
        let words = [
            // "Akbolto Prime Link" with "Prime" lost over the item art.
            word("Akbolto", 502, 587, 66, 21),
            word("Link", 634, 587, 35, 16),
            // A well-read name on the tile to the left.
            word("Akbolto", 316, 566, 66, 16),
            word("Prime", 388, 566, 52, 16),
            word("Barrel", 349, 587, 52, 16),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Akbolto Prime Barrel", "Akbolto Link"]);
    }

    #[test]
    fn ampersand_is_kept() {
        let words = [
            word("Cobra", 108, 567, 50, 16),
            word("&", 164, 567, 14, 16),
            word("Crane", 184, 567, 49, 16),
            word("Prime", 115, 588, 50, 16),
            word("Blade", 171, 588, 52, 16),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Cobra & Crane Prime Blade"]);
    }

    #[test]
    fn rows_of_tiles_stay_separate() {
        let words = [
            word("Sagek", 945, 343, 50, 20),
            word("Prime", 1001, 343, 50, 20),
            word("Blueprint", 960, 365, 78, 20),
            // Name on the tile below, one tile height further down.
            word("Ambulas", 933, 787, 70, 20),
            word("Arena", 1010, 787, 58, 20),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Sagek Prime Blueprint", "Ambulas Arena"]);
    }

    #[test]
    fn noise_words_are_ignored() {
        let words = [
            word("Sagek", 945, 343, 50, 20),
            word("Prime", 1001, 343, 50, 20),
            // Tiny specks and huge blobs from the item art.
            word("i", 980, 300, 3, 5),
            word("BBBB", 900, 100, 200, 120),
            word("—", 950, 330, 20, 12),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Sagek Prime"]);
    }

    #[test]
    fn text_outside_the_grid_does_not_move_the_columns() {
        // Names centered on the first three columns (170, 378, 585), in two rows.
        let mut words = Vec::new();
        for top in [365, 587] {
            for center in [170, 378, 585] {
                words.push(word("Sagek", center - 62, top, 60, 16));
                words.push(word("Prime", center + 4, top, 58, 16));
            }
        }
        let alone = find_names(&words, 1080);
        assert!(alone.iter().all(|name| name.text == "Sagek Prime"));

        // The screen title, wider than a tile, and lines of the panel at the side, which are
        // between the columns.
        words.push(word("INVENTORY/MISCELLANEOUS", 90, 60, 311, 28));
        for top in [300, 330] {
            words.push(word("Ducats", 1650, top, 100, 16));
            words.push(word("Credits", 1672, top + 500, 100, 16));
        }
        let names = find_names(&words, 1080);

        for center in [170, 378, 585] {
            let in_column: Vec<_> = names
                .iter()
                .filter(|name| name.text == "Sagek Prime")
                .filter(|name| (name.rect.center_x() - center).abs() < 20)
                .collect();
            assert_eq!(in_column.len(), 2, "column at {center}");
            for name in in_column {
                assert!(
                    (name.column_center - center).abs() <= 2,
                    "column center {} for a name at {center}",
                    name.column_center
                );
            }
        }
    }

    fn name_at(left: i32, top: i32, right: i32, bottom: i32) -> TextGroup {
        TextGroup {
            text: String::new(),
            rect: Rect {
                left,
                top,
                right,
                bottom,
            },
            column_center: (left + right) / 2,
        }
    }

    #[test]
    fn count_is_taken_from_the_top_left_of_the_tile() {
        // Third row, first column: the tile starts at y 644.
        let name = name_at(104, 787, 237, 830);
        let words = [
            // Count of the tile to the right, and of the tile below.
            word("@3", 292, 650, 40, 21),
            word("95", 85, 872, 30, 21),
            // Digits read from the item art in the middle of the tile.
            word("7", 160, 700, 12, 18),
            // Count of this tile, read together with the check mark.
            word("@2", 85, 650, 40, 21),
        ];
        assert_eq!(find_count(&words, &name, 1080), Some(2));
    }

    #[test]
    fn tile_without_number_has_no_count() {
        let name = name_at(945, 343, 1057, 385);
        // The number belongs to the tile below, art digits are in the middle, and another
        // icon in the corner is read as a digit.
        let words = [
            word("@2", 915, 429, 40, 21),
            word("7", 990, 260, 12, 18),
            word("3", 916, 206, 20, 21),
        ];
        assert_eq!(find_count(&words, &name, 1080), None);
    }

    #[test]
    fn count_window_holds_the_check_mark_on_tiles_of_both_sizes() {
        // Name bottom 830 in the column centered at 170.
        let window = count_window(&name_at(104, 787, 237, 830), 1080);
        assert_eq!(
            window,
            Rect {
                left: 66,
                top: 632,
                right: 182,
                bottom: 705
            }
        );
        let holds = |left: i32, top: i32| {
            let margin = 10;
            window.left + margin <= left
                && left + 22 + margin <= window.right
                && window.top + margin <= top
                && top + 22 + margin <= window.bottom
        };
        // 188 px tiles, name without and with a descender; then 178 px tiles.
        assert!(holds(170 - 85, 830 - 175));
        assert!(holds(170 - 85, 830 - 180));
        assert!(holds(170 - 80, 830 - 164));
    }

    #[test]
    fn cells_without_a_settled_name_are_unread() {
        // Two rows of three columns (170, 378, 585); a one-line name ends higher up than one
        // with a descender in the same row.
        let settled = [
            name_at(104, 343, 237, 381),
            name_at(520, 343, 650, 386),
            name_at(312, 787, 444, 830),
        ];
        let cells = unread_cells(&settled, 1080);
        assert_eq!(cells.len(), 3);
        let near = |cell: (i32, i32), center: i32, bottom: i32| {
            (cell.0 - center).abs() <= 2 && cell.1 == bottom
        };
        assert!(near(cells[0], 378, 381), "{cells:?}");
        assert!(near(cells[1], 170, 830), "{cells:?}");
        assert!(near(cells[2], 585, 830), "{cells:?}");
        assert_eq!(unread_cells(&[], 1080), []);
    }

    #[test]
    fn label_area_holds_a_two_line_name() {
        let area = label_area(170, 830, 1080);
        assert_eq!(
            area,
            Rect {
                left: 70,
                top: 782,
                right: 270,
                bottom: 838
            }
        );
    }

    #[test]
    fn count_window_scales_with_the_screenshot() {
        let window = count_window(&name_at(208, 1574, 474, 1660), 2160);
        assert_eq!(
            window,
            Rect {
                left: 341 - 208,
                top: 1660 - 396,
                right: 341 + 24,
                bottom: 1660 - 250
            }
        );
    }
}
