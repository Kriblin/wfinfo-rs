//! Image preparation and OCR for the inventory screen.

use image::{DynamicImage, GenericImageView, GrayImage, Luma, Pixel, Rgb, imageops::FilterType};
use log::debug;
use palette::{FromColor, Hsl, Srgb};

use crate::{
    error::Result,
    ocr::{Word, block_to_words, image_to_words, line_to_words, with_ocr},
    snapit::layout::{Rect, parse_count},
    theme::Theme,
};

/// Factor the screenshot is scaled by before OCR. Inventory labels are small, and Tesseract
/// reads text best at a cap height of roughly 30 px.
pub const UPSCALE: u32 = 2;

/// Maximum difference per channel from the theme's text color.
const LABEL_TEXT_TOLERANCE: i16 = 22;

/// Area with the screen title and tabs ("INVENTORY", "MISCELLANEOUS") at 1080p. It is drawn
/// in the theme's text color on a dark background, without item art.
const HEADER_LEFT: f32 = 60.0;
const HEADER_RIGHT: f32 = 700.0;
const HEADER_TOP: f32 = 40.0;
const HEADER_BOTTOM: f32 = 140.0;
/// Pixels darker than this are background and say nothing about the theme.
const MIN_TEXT_LIGHTNESS: f32 = 0.3;

/// Color the theme draws the item names in: its primary color.
pub fn text_color(theme: &Theme) -> Rgb<u8> {
    let rgb = Srgb::from_color(theme.primary());
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb([channel(rgb.red), channel(rgb.green), channel(rgb.blue)])
}

/// Detects the UI theme from the header of the inventory screen, the way the reward screen
/// detection does: every text pixel votes for the theme with the closest primary color.
pub fn detect_inventory_theme(image: &DynamicImage) -> Option<Theme> {
    let scale = image.height() as f32 / 1080.0;
    let x_range = (HEADER_LEFT * scale) as u32..((HEADER_RIGHT * scale) as u32).min(image.width());
    let y_range = (HEADER_TOP * scale) as u32..((HEADER_BOTTOM * scale) as u32).min(image.height());

    let mut weights: Vec<(Theme, f32)> = Vec::new();
    for y in y_range {
        for x in x_range.clone() {
            let pixel = image.get_pixel(x, y).to_rgb();
            let rgb = Srgb::new(pixel[0], pixel[1], pixel[2]).into_format::<f32>();
            if Hsl::from_color(rgb).lightness < MIN_TEXT_LIGHTNESS {
                continue;
            }
            let (theme, distance) = Theme::closest_from_color(pixel);
            let weight = 1.0 / (1.0 + distance).powi(4);
            match weights.iter_mut().find(|(known, _)| *known == theme) {
                Some((_, total)) => *total += weight,
                None => weights.push((theme, weight)),
            }
        }
    }
    weights
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(theme, _)| theme)
}

/// Whether a pixel has the color of the item names.
///
/// The item art behind the names has a much wider range of colors, so a narrow band around
/// the name color separates the text best.
pub fn is_text_pixel(rgb: Rgb<u8>, text_color: Rgb<u8>) -> bool {
    rgb.0.iter().zip(text_color.0).all(|(&channel, target)| {
        (i16::from(channel) - i16::from(target)).abs() <= LABEL_TEXT_TOLERANCE
    })
}

/// Black where the screenshot has the theme's text color, white elsewhere.
fn text_mask(image: &DynamicImage, theme: &Theme) -> GrayImage {
    let color = text_color(theme);
    let rgb = image.to_rgb8();
    let mut mask = GrayImage::new(rgb.width(), rgb.height());
    for (x, y, pixel) in rgb.enumerate_pixels() {
        let value = if is_text_pixel(pixel.to_rgb(), color) {
            0
        } else {
            255
        };
        mask.put_pixel(x, y, Luma([value]));
    }
    mask
}

fn upscale(filtered: GrayImage) -> GrayImage {
    if UPSCALE > 1 {
        image::imageops::resize(
            &filtered,
            filtered.width() * UPSCALE,
            filtered.height() * UPSCALE,
            FilterType::Triangle,
        )
    } else {
        filtered
    }
}

/// Turns the screenshot into black text on white, scaled by [`UPSCALE`].
pub fn snapit_filter(image: &DynamicImage, theme: &Theme) -> GrayImage {
    upscale(text_mask(image, theme))
}

/// The bounding box of a black shape in a mask; all edges are inside the shape.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Shape {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Shape {
    fn width(&self) -> u32 {
        self.right - self.left + 1
    }

    fn height(&self) -> u32 {
        self.bottom - self.top + 1
    }

    fn union(self, other: Shape) -> Shape {
        Shape {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// Whether the boxes overlap or are next to each other.
    fn touches(&self, other: &Shape) -> bool {
        self.left <= other.right + 1
            && other.left <= self.right + 1
            && self.top <= other.bottom + 1
            && other.top <= self.bottom + 1
    }
}

/// The 8-connected black shapes of the mask.
fn shapes(mask: &GrayImage) -> Vec<Shape> {
    let (width, height) = mask.dimensions();
    let mut seen = vec![false; (width * height) as usize];
    let mut found = Vec::new();
    for start_y in 0..height {
        for start_x in 0..width {
            let index = (start_y * width + start_x) as usize;
            if seen[index] || mask.get_pixel(start_x, start_y).0[0] != 0 {
                continue;
            }
            seen[index] = true;
            let mut shape = Shape {
                left: start_x,
                top: start_y,
                right: start_x,
                bottom: start_y,
            };
            let mut stack = vec![(start_x, start_y)];
            while let Some((x, y)) = stack.pop() {
                shape = shape.union(Shape {
                    left: x,
                    top: y,
                    right: x,
                    bottom: y,
                });
                for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        let neighbour = (ny * width + nx) as usize;
                        if !seen[neighbour] && mask.get_pixel(nx, ny).0[0] == 0 {
                            seen[neighbour] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            found.push(shape);
        }
    }
    found
}

/// Joins shapes whose boxes overlap or touch into one box each. The check mark is a ring
/// with a tick in it, which the color filter often leaves in two to four pieces.
fn merge_touching(shapes: &[Shape]) -> Vec<Shape> {
    let mut merged: Vec<Shape> = Vec::new();
    for &shape in shapes {
        let mut joined = shape;
        // A box that grew may reach others that were apart before.
        while let Some(index) = merged.iter().position(|other| other.touches(&joined)) {
            joined = joined.union(merged.swap_remove(index));
        }
        merged.push(joined);
    }
    merged
}

/// Sizes at 1080p. The check mark is about 22 px wide and high; other icons in the corner are
/// up to 26 px.
const MIN_ICON_SIZE: f32 = 16.0;
const MAX_ICON_SIZE: f32 = 32.0;
/// Digits are about 16 px high and at most 11 px wide; smaller ink is a speck of art.
const MIN_DIGIT_HEIGHT: f32 = 11.0;
const MAX_DIGIT_WIDTH: f32 = 14.0;
/// The first digit starts about 8 px right of the check mark, the next ones follow closely.
const MAX_ICON_TO_DIGIT_GAP: f32 = 16.0;
const MAX_DIGIT_GAP: f32 = 8.0;
/// How far a digit may reach above or below the check mark.
const DIGIT_BAND_MARGIN: f32 = 2.0;

/// Finds the digits of the count among the shapes of a count window (`width` x `height`): the
/// digit-sized shapes right of an icon, at its height.
///
/// Returns `None` if there are none: a tile with one item shows no count, and the icons some
/// tiles show instead of the check mark have no number next to them. Item art and lines that
/// reach into the window are cut off by its edge and are left out.
fn count_digits(shapes: &[Shape], width: u32, height: u32, scale: f32) -> Option<Vec<Shape>> {
    let inside: Vec<Shape> = shapes
        .iter()
        .copied()
        .filter(|shape| {
            shape.left > 0 && shape.top > 0 && shape.right + 1 < width && shape.bottom + 1 < height
        })
        .collect();
    let icon_size = (MIN_ICON_SIZE * scale)..=(MAX_ICON_SIZE * scale);
    let mut icons: Vec<Shape> = merge_touching(&inside)
        .into_iter()
        .filter(|shape| {
            icon_size.contains(&(shape.width() as f32))
                && icon_size.contains(&(shape.height() as f32))
        })
        .collect();
    icons.sort_by_key(|icon| (icon.left, icon.top));

    icons.iter().find_map(|icon| {
        let margin = (DIGIT_BAND_MARGIN * scale) as u32;
        let mut candidates: Vec<Shape> = inside
            .iter()
            .copied()
            .filter(|shape| {
                shape.left > icon.right
                    && shape.top + margin >= icon.top
                    && shape.bottom <= icon.bottom + margin
                    && shape.height() as f32 >= MIN_DIGIT_HEIGHT * scale
                    && shape.width() as f32 <= MAX_DIGIT_WIDTH * scale
            })
            .collect();
        candidates.sort_by_key(|shape| shape.left);

        let mut digits: Vec<Shape> = Vec::new();
        for shape in candidates {
            let (previous_right, max_gap) = match digits.last() {
                Some(digit) => (digit.right, MAX_DIGIT_GAP),
                None => (icon.right, MAX_ICON_TO_DIGIT_GAP),
            };
            if (shape.left.saturating_sub(previous_right)) as f32 > max_gap * scale {
                break;
            }
            digits.push(shape);
        }
        (!digits.is_empty()).then_some(digits)
    })
}

/// The digits alone, black on white, with everything else in the mask left out.
fn digits_image(mask: &GrayImage, digits: &[Shape]) -> Option<GrayImage> {
    let bounds = digits.iter().copied().reduce(Shape::union)?;
    let mut image = GrayImage::from_pixel(bounds.width(), bounds.height(), Luma([255]));
    for digit in digits {
        for y in digit.top..=digit.bottom {
            for x in digit.left..=digit.right {
                image.put_pixel(x - bounds.left, y - bounds.top, *mask.get_pixel(x, y));
            }
        }
    }
    Some(image)
}

/// Reads the count of a tile from its count window (`window`, see
/// [`crate::snapit::layout::count_window`]), if it shows one.
pub fn read_count(image: &DynamicImage, theme: &Theme, window: Rect) -> Result<Option<u32>> {
    let scale = image.height() as f32 / 1080.0;
    let left = window.left.clamp(0, image.width() as i32) as u32;
    let top = window.top.clamp(0, image.height() as i32) as u32;
    let right = window.right.clamp(0, image.width() as i32) as u32;
    let bottom = window.bottom.clamp(0, image.height() as i32) as u32;
    if right <= left || bottom <= top {
        return Ok(None);
    }
    let crop = image.crop_imm(left, top, right - left, bottom - top);
    let mask = text_mask(&crop, theme);
    // Without digit-sized ink next to an icon Tesseract would only guess.
    let found = shapes(&mask);
    let Some(digits) = count_digits(&found, mask.width(), mask.height(), scale) else {
        debug!(
            "Snap-it: no count in {window:?}; shapes of at least digit height: {:?}",
            found
                .iter()
                .filter(|shape| shape.height() as f32 >= MIN_DIGIT_HEIGHT * scale)
                .collect::<Vec<_>>()
        );
        return Ok(None);
    };
    debug!("Snap-it: digits in {window:?}: {digits:?}");
    let Some(digits) = digits_image(&mask, &digits) else {
        return Ok(None);
    };
    let filtered = upscale(digits);
    // A white border helps Tesseract with text that touches the edge.
    let border = 10;
    let mut padded = GrayImage::from_pixel(
        filtered.width() + 2 * border,
        filtered.height() + 2 * border,
        Luma([255]),
    );
    image::imageops::replace(&mut padded, &filtered, i64::from(border), i64::from(border));
    let words = with_ocr(|ocr| line_to_words(ocr, &padded))?;
    let text: String = words.iter().map(|word| word.text.as_str()).collect();
    debug!("Snap-it: count in {window:?} read as {text:?}");
    Ok(parse_count(&text))
}

/// Text-colored pixels a label area needs at 1080p to be read: less is an empty tile or a
/// speck of art, and far less than the shortest name.
const MIN_LABEL_INK: f32 = 30.0;

/// Reads the name in `area` of the screenshot (see [`crate::snapit::layout::label_area`]) on
/// its own. Returns the text and where it is in the screenshot, or `None` if the area is
/// empty.
///
/// Read alone, a name comes out right more often than in the pass over the whole screen,
/// where its neighbours and the item art take part in how Tesseract splits the page.
pub fn read_label(
    image: &DynamicImage,
    theme: &Theme,
    area: Rect,
) -> Result<Option<(String, Rect)>> {
    let scale = image.height() as f32 / 1080.0;
    let left = area.left.clamp(0, image.width() as i32) as u32;
    let top = area.top.clamp(0, image.height() as i32) as u32;
    let right = area.right.clamp(0, image.width() as i32) as u32;
    let bottom = area.bottom.clamp(0, image.height() as i32) as u32;
    if right <= left || bottom <= top {
        return Ok(None);
    }
    let crop = image.crop_imm(left, top, right - left, bottom - top);
    let mask = text_mask(&crop, theme);
    let ink = mask.pixels().filter(|pixel| pixel.0[0] == 0).count();
    if (ink as f32) < MIN_LABEL_INK * scale * scale {
        return Ok(None);
    }
    let filtered = upscale(mask);
    let border = 10;
    let mut padded = GrayImage::from_pixel(
        filtered.width() + 2 * border,
        filtered.height() + 2 * border,
        Luma([255]),
    );
    image::imageops::replace(&mut padded, &filtered, i64::from(border), i64::from(border));
    let words = with_ocr(|ocr| block_to_words(ocr, &padded))?;

    let to_screen = |word: &Word| {
        let (x, y) = (word.left - border as i32, word.top - border as i32);
        let upscale = UPSCALE as i32;
        Rect {
            left: left as i32 + x / upscale,
            top: top as i32 + y / upscale,
            right: left as i32 + (x + word.width) / upscale,
            bottom: top as i32 + (y + word.height) / upscale,
        }
    };
    let read: Vec<&Word> = words
        .iter()
        .filter(|word| word.text.chars().any(char::is_alphanumeric))
        .collect();
    let Some(rect) = read.iter().map(|word| to_screen(word)).reduce(Rect::union) else {
        return Ok(None);
    };
    let text: Vec<&str> = read.iter().map(|word| word.text.as_str()).collect();
    Ok(Some((text.join(" "), rect)))
}

/// Reads all words of the screenshot. Positions are in screenshot pixels.
pub fn read_words(image: &DynamicImage, theme: &Theme) -> Result<Vec<Word>> {
    let filtered = snapit_filter(image, theme);
    let words = with_ocr(|ocr| image_to_words(ocr, &filtered))?;
    let scale = UPSCALE as i32;
    Ok(words
        .into_iter()
        .map(|word| Word {
            left: word.left / scale,
            top: word.top / scale,
            width: word.width / scale,
            height: word.height / scale,
            ..word
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    #[test]
    fn keeps_only_the_name_color() {
        let color = text_color(&Theme::Equinox);
        assert_eq!(color, Rgb([158, 159, 167]));
        assert!(is_text_pixel(Rgb([155, 155, 165]), color));
        assert!(is_text_pixel(Rgb([140, 142, 150]), color));
        // White highlights and colored art.
        assert!(!is_text_pixel(Rgb([200, 200, 200]), color));
        assert!(!is_text_pixel(Rgb([150, 140, 110]), color));
        assert!(!is_text_pixel(Rgb([20, 15, 30]), color));
    }

    #[test]
    fn detects_theme_from_the_header() {
        for theme in [Theme::Equinox, Theme::Vitruvian, Theme::Stalker] {
            let mut image = image::RgbImage::from_pixel(1920, 1080, Rgb([15, 8, 19]));
            // Title text in the theme color, and some unrelated bright art below the header.
            for y in 60..80 {
                for x in 160..450 {
                    if x % 3 != 0 {
                        image.put_pixel(x, y, text_color(&theme));
                    }
                }
            }
            for y in 300..600 {
                for x in 100..600 {
                    image.put_pixel(x, y, Rgb([250, 120, 40]));
                }
            }
            let detected = detect_inventory_theme(&DynamicImage::ImageRgb8(image));
            assert_eq!(detected, Some(theme));
        }
    }

    #[test]
    fn dark_header_has_no_theme() {
        let image = image::RgbImage::from_pixel(1920, 1080, Rgb([15, 8, 19]));
        assert_eq!(
            detect_inventory_theme(&DynamicImage::ImageRgb8(image)),
            None
        );
    }

    #[test]
    fn filter_upscales_and_binarizes() {
        let mut image = image::RgbImage::from_pixel(4, 2, Rgb([20, 15, 30]));
        image.put_pixel(1, 0, text_color(&Theme::Equinox));
        let filtered = snapit_filter(&DynamicImage::ImageRgb8(image), &Theme::Equinox);
        assert_eq!(filtered.dimensions(), (4 * UPSCALE, 2 * UPSCALE));
        assert_eq!(filtered.get_pixel(0, 0).0, [255]);
        assert!(filtered.get_pixel(UPSCALE + UPSCALE / 2, 0).0[0] < 128);
    }

    /// A count window at 1080p (116 x 73).
    const WINDOW: (u32, u32) = (116, 73);

    fn shape(left: u32, top: u32, width: u32, height: u32) -> Shape {
        Shape {
            left,
            top,
            right: left + width - 1,
            bottom: top + height - 1,
        }
    }

    fn digits(shapes: &[Shape]) -> Option<Vec<Shape>> {
        count_digits(shapes, WINDOW.0, WINDOW.1, 1.0)
    }

    #[test]
    fn digits_right_of_the_check_mark_are_the_count() {
        // 188 px tiles: the check mark starts 19 px into the window, 23 px down.
        let check_mark = shape(19, 23, 22, 21);
        let (one, two) = (shape(49, 26, 6, 16), shape(58, 26, 10, 16));
        assert_eq!(digits(&[check_mark, one, two]), Some(vec![one, two]));

        // 178 px tiles: 5 px further right and 11 px lower.
        let check_mark = shape(24, 34, 22, 22);
        let two = shape(54, 37, 10, 16);
        assert_eq!(digits(&[check_mark, two]), Some(vec![two]));
    }

    #[test]
    fn check_mark_in_pieces_is_still_the_icon() {
        // The ring in two parts and the tick inside it.
        let pieces = [
            shape(19, 23, 14, 21),
            shape(27, 29, 14, 15),
            shape(25, 30, 9, 10),
        ];
        let two = shape(49, 26, 10, 16);
        let mut shapes = pieces.to_vec();
        shapes.push(two);
        assert_eq!(digits(&shapes), Some(vec![two]));
        assert_eq!(merge_touching(&pieces), [shape(19, 23, 22, 21)]);
    }

    #[test]
    fn icon_without_a_number_has_no_count() {
        // Tiles with one item show no check mark, some show another icon in its place.
        assert_eq!(digits(&[]), None);
        assert_eq!(digits(&[shape(21, 20, 20, 26)]), None);
        // A digit-like speck of art without an icon left of it.
        assert_eq!(digits(&[shape(49, 26, 10, 16)]), None);
    }

    #[test]
    fn art_around_the_count_is_not_a_digit() {
        let check_mark = shape(19, 23, 22, 21);
        let two = shape(49, 26, 10, 16);
        let shapes = [
            check_mark,
            two,
            // Below the check mark, too far right, too wide, and too small.
            shape(49, 50, 10, 16),
            shape(90, 26, 10, 16),
            shape(62, 26, 30, 16),
            shape(60, 30, 4, 5),
            // Lines of the tile that run out of the window.
            shape(0, 60, 116, 2),
            shape(110, 0, 2, 73),
        ];
        assert_eq!(digits(&shapes), Some(vec![two]));
    }

    #[test]
    fn sizes_scale_with_the_screenshot() {
        let check_mark = shape(38, 46, 44, 44);
        let two = shape(98, 52, 20, 32);
        assert_eq!(
            count_digits(&[check_mark, two], 232, 146, 2.0),
            Some(vec![two])
        );
        // At 1080p these would be far too big.
        assert_eq!(count_digits(&[check_mark, two], 232, 146, 1.0), None);
    }

    #[test]
    fn finds_shapes_and_keeps_only_the_digits() {
        let mut mask = GrayImage::from_pixel(60, 30, Luma([255]));
        // A check-mark-sized ring, then a narrow digit.
        for y in 5..27 {
            for x in 4..26 {
                if y == 5 || y == 26 || x == 4 || x == 25 {
                    mask.put_pixel(x, y, Luma([0]));
                }
            }
        }
        for y in 8..24 {
            for x in 33..43 {
                mask.put_pixel(x, y, Luma([0]));
            }
        }
        let found = shapes(&mask);
        assert_eq!(found, [shape(4, 5, 22, 22), shape(33, 8, 10, 16)]);

        let digits = count_digits(&found, 60, 30, 1.0).expect("the digit should be found");
        let image = digits_image(&mask, &digits).expect("there is a digit");
        assert_eq!(image.dimensions(), (10, 16));
        assert!(image.pixels().all(|pixel| pixel.0[0] == 0));
    }
}
