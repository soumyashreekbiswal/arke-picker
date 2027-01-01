//! UI translations. Catalogues are embedded so the program still runs as a single exe.

use std::{collections::HashMap, ptr::null_mut, sync::OnceLock};
use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

const ENGLISH: &str = include_str!("../locales/en.json");
const CHINESE_SIMPLIFIED: &str = include_str!("../locales/zh-CN.json");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    BarCancel,
    BarWindowsBox,
    LabelOpen,
    LabelSaveAs,
    LabelFolder,
    LabelReplace,
    ButtonReplace,
    HintOpenFolder,
    HintSelectFile,
    HintSelectOneFile,
    HintSelectFilesOnly,
    TextFileCount,
    ReplacePrompt,
    ButtonOpen,
    ButtonSave,
    ButtonSelectFolder,
    MessageSwitchOff,
    MessageSecondInstance,
    MessageStarted,
    MessageStartedWithoutStartup,
    TaskDescription,
}

impl Key {
    #[cfg(test)]
    const ALL: [Self; 21] = [
        Self::BarCancel,
        Self::BarWindowsBox,
        Self::LabelOpen,
        Self::LabelSaveAs,
        Self::LabelFolder,
        Self::LabelReplace,
        Self::ButtonReplace,
        Self::HintOpenFolder,
        Self::HintSelectFile,
        Self::HintSelectOneFile,
        Self::HintSelectFilesOnly,
        Self::TextFileCount,
        Self::ReplacePrompt,
        Self::ButtonOpen,
        Self::ButtonSave,
        Self::ButtonSelectFolder,
        Self::MessageSwitchOff,
        Self::MessageSecondInstance,
        Self::MessageStarted,
        Self::MessageStartedWithoutStartup,
        Self::TaskDescription,
    ];

    const fn id(self) -> &'static str {
        match self {
            Self::BarCancel => "bar.cancel",
            Self::BarWindowsBox => "bar.windows_box",
            Self::LabelOpen => "label.open",
            Self::LabelSaveAs => "label.save_as",
            Self::LabelFolder => "label.folder",
            Self::LabelReplace => "label.replace",
            Self::ButtonReplace => "button.replace",
            Self::HintOpenFolder => "hint.open_folder",
            Self::HintSelectFile => "hint.select_file",
            Self::HintSelectOneFile => "hint.select_one_file",
            Self::HintSelectFilesOnly => "hint.select_files_only",
            Self::TextFileCount => "text.file_count",
            Self::ReplacePrompt => "replace.prompt",
            Self::ButtonOpen => "button.open",
            Self::ButtonSave => "button.save",
            Self::ButtonSelectFolder => "button.select_folder",
            Self::MessageSwitchOff => "message.switch_off",
            Self::MessageSecondInstance => "message.second_instance",
            Self::MessageStarted => "message.started",
            Self::MessageStartedWithoutStartup => "message.started_without_startup",
            Self::TaskDescription => "task.description",
        }
    }
}

struct Locale {
    tag: &'static str,
    source: &'static str,
    font: &'static str,
}

const TRANSLATIONS: &[Locale] = &[Locale { tag: "zh-CN", source: CHINESE_SIMPLIFIED, font: "Microsoft YaHei UI" }];

static LOCALE: OnceLock<Option<&'static Locale>> = OnceLock::new();
static CATALOG: OnceLock<Catalog> = OnceLock::new();

pub fn tr(key: Key) -> &'static str {
    catalog().tr(key)
}

pub fn format(key: Key, values: &[(&str, &str)]) -> String {
    interpolate(tr(key), values)
}

/// The bar's font. Where Windows wasn't installed in Chinese, the usual one borrows some Chinese
/// characters from Japanese fonts, and the others from another.
pub fn font() -> &'static str {
    locale().map_or("Segoe UI Variable Text", |locale| locale.font)
}

/// None for English.
fn locale() -> Option<&'static Locale> {
    *LOCALE.get_or_init(|| {
        let tag = configured_tag();
        TRANSLATIONS.iter().find(|locale| locale.tag == tag)
    })
}

fn catalog() -> &'static Catalog {
    CATALOG.get_or_init(|| Catalog::new(locale().map(|locale| locale.source)))
}

fn configured_tag() -> &'static str {
    if let Some(tag) = std::env::var("ARKE_PICKER_LANG").ok().filter(|tag| !tag.trim().is_empty()) {
        return resolve(&tag);
    }
    preferred_ui_languages().iter().find_map(|tag| match_locale(tag)).unwrap_or("en")
}

struct Catalog {
    english: HashMap<String, String>,
    messages: Option<HashMap<String, String>>,
}

impl Catalog {
    fn new(source: Option<&str>) -> Self {
        Self { english: parse(ENGLISH).unwrap_or_default(), messages: source.map(|source| parse(source).unwrap_or_default()) }
    }

    fn tr(&self, key: Key) -> &str {
        let id = key.id();
        self.messages.as_ref().and_then(|messages| usable(messages, id)).or_else(|| usable(&self.english, id)).unwrap_or(id)
    }
}

fn parse(source: &str) -> Result<HashMap<String, String>, serde_json::Error> {
    serde_json::from_str(source)
}

fn usable<'a>(messages: &'a HashMap<String, String>, id: &str) -> Option<&'a str> {
    messages.get(id).map(String::as_str).filter(|text| !text.trim().is_empty())
}

fn resolve(tag: &str) -> &'static str {
    match_locale(tag).unwrap_or("en")
}

fn match_locale(tag: &str) -> Option<&'static str> {
    let normalized = tag.trim().replace('_', "-").to_ascii_lowercase();
    let mut parts = normalized.split('-');
    match parts.next().unwrap_or_default() {
        "zh" if matches!(parts.next().unwrap_or_default(), "" | "cn" | "sg" | "hans") => Some("zh-CN"),
        "en" => Some("en"),
        _ => None,
    }
}

fn preferred_ui_languages() -> Vec<String> {
    unsafe {
        let (mut count, mut length) = (0u32, 0u32);
        // The first call may report ERROR_INSUFFICIENT_BUFFER after writing the required size.
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, null_mut(), &mut length);
        if length == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u16; length as usize];
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut length) == 0 {
            return Vec::new();
        }
        let text = String::from_utf16_lossy(&buffer);
        text.split('\0').filter(|tag| !tag.is_empty()).map(str::to_string).collect()
    }
}

fn interpolate(template: &str, values: &[(&str, &str)]) -> String {
    let mut text = template.to_string();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_exists_in_each_catalogue() {
        let english = parse(ENGLISH).unwrap();
        let chinese = parse(CHINESE_SIMPLIFIED).unwrap();
        assert_eq!(english.len(), Key::ALL.len());
        assert_eq!(chinese.len(), Key::ALL.len());
        for key in Key::ALL {
            assert!(english.contains_key(key.id()), "missing English key {}", key.id());
            assert!(chinese.contains_key(key.id()), "missing zh-CN key {}", key.id());
        }
    }

    #[test]
    fn translations_override_english_and_blank_values_fall_back() {
        let translated = Catalog::new(Some(r#"{"bar.cancel":"Never mind"}"#));
        assert_eq!(translated.tr(Key::BarCancel), "Never mind");
        let blank = Catalog::new(Some(r#"{"bar.cancel":"  "}"#));
        assert_eq!(blank.tr(Key::BarCancel), "Cancel");
    }

    #[test]
    fn resolves_supported_language_tags() {
        assert_eq!(resolve("zh-CN"), "zh-CN");
        assert_eq!(resolve("zh_Hans_CN"), "zh-CN");
        assert_eq!(resolve("zh-SG"), "zh-CN");
        assert_eq!(resolve("zh-TW"), "en");
        assert_eq!(resolve("en-GB"), "en");
        assert_eq!(resolve("fr-FR"), "en");
        assert_eq!(["de-DE", "zh-CN"].into_iter().find_map(match_locale), Some("zh-CN"));
        assert_eq!(["fr-FR", "de-DE"].into_iter().find_map(match_locale), None);
    }

    #[test]
    fn interpolates_named_values() {
        assert_eq!(interpolate("{count} files", &[("count", "3")]), "3 files");
        assert_eq!(interpolate("{name} is already there", &[("name", "report.txt")]), "report.txt is already there");
    }
}
