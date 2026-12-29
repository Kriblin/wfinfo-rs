use std::{fs, path::Path};

use image::DynamicImage;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{snapit::SnapResult, theme::Theme};

/// Expected OCR result of a reward screenshot in `test-images/`.
#[derive(Serialize, Deserialize)]
pub struct Label {
    pub theme: Theme,
    pub items: Vec<String>,
}

/// Expected Snap-it result of an inventory screenshot in `test-images/snapit/`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapLabel {
    pub theme: Theme,
    pub items: Vec<SnapLabelItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapLabelItem {
    pub name: String,
    pub count: u32,
}

impl From<&SnapResult> for SnapLabel {
    fn from(result: &SnapResult) -> Self {
        Self {
            theme: result.theme.clone(),
            items: result
                .items
                .iter()
                .map(|item| SnapLabelItem {
                    name: item.item_name.clone(),
                    count: item.count,
                })
                .collect(),
        }
    }
}

pub const SNAPIT_TEST_IMAGES_DIR: &str = "test-images/snapit";
pub const LABELS_FILE_NAME: &str = "labels.json";

/// Saves a reward screenshot and its OCR result for use as test data.
pub fn save_screenshot_and_label(
    image: &DynamicImage,
    theme: &Theme,
    items: &[String],
) -> anyhow::Result<()> {
    save_labeled_screenshot(
        Path::new("test-images"),
        "FullScreenShot",
        image,
        Label {
            theme: theme.clone(),
            items: items.to_vec(),
        },
    )
}

/// Saves an inventory screenshot and its Snap-it result for use as test data.
pub fn save_snapit_screenshot(image: &DynamicImage, result: &SnapResult) -> anyhow::Result<()> {
    save_labeled_screenshot(
        Path::new(SNAPIT_TEST_IMAGES_DIR),
        "SnapIt",
        image,
        SnapLabel::from(result),
    )
}

/// `now` as it goes into a file name: the date, the time and, right after the seconds, the
/// nine digits of the nanoseconds, so two captures of one second get different names.
fn file_timestamp(now: jiff::civil::DateTime) -> String {
    now.strftime("%Y-%m-%d %H-%M-%S%9f").to_string()
}

/// Saves `image` as `<prefix><timestamp>.png` in `dir` and records `label` for it in
/// `dir/labels.json`.
fn save_labeled_screenshot<L: Serialize + DeserializeOwned>(
    dir: &Path,
    prefix: &str,
    image: &DynamicImage,
    label: L,
) -> anyhow::Result<()> {
    fs::create_dir_all(dir)?;

    let timestamp = file_timestamp(jiff::ZonedDateTime::now().datetime());
    let filename = format!("{prefix}{timestamp}.png");
    image.save(dir.join(&filename))?;

    update_labels(&dir.join(LABELS_FILE_NAME), [(filename, label)])
}

/// Adds or replaces entries in a labels file. A file in another format is replaced.
pub fn update_labels<L: Serialize + DeserializeOwned>(
    labels_path: &Path,
    entries: impl IntoIterator<Item = (String, L)>,
) -> anyhow::Result<()> {
    let mut labels: IndexMap<String, L> = fs::read_to_string(labels_path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default();
    labels.extend(entries);
    fs::write(labels_path, serde_json::to_string_pretty(&labels)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_timestamp_has_nine_nanosecond_digits_after_the_seconds() {
        let now = jiff::civil::DateTime::constant(2026, 12, 29, 18, 5, 9, 1_234_500);
        assert_eq!(file_timestamp(now), "2026-12-29 18-05-09001234500");
    }

    #[test]
    fn saved_screenshot_is_named_after_the_local_time() {
        let dir = std::env::temp_dir().join(format!("wfinfo-rs-labels-{}", std::process::id()));
        let hour = |now: jiff::civil::DateTime| now.strftime("shot %Y-%m-%d %H-").to_string();
        let before = hour(jiff::ZonedDateTime::now().datetime());
        let image = DynamicImage::new_rgb8(2, 2);
        save_labeled_screenshot(&dir, "shot ", &image, "label".to_string()).unwrap();
        let after = hour(jiff::ZonedDateTime::now().datetime());

        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".png"))
            .collect();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(
            names[0].starts_with(&before) || names[0].starts_with(&after),
            "{names:?} should start with {before:?}"
        );
        // "shot ", the date and time, nine digits, ".png".
        assert_eq!(
            names[0].len(),
            "shot 2026-12-29 18-05-09001234500.png".len()
        );
    }
}
