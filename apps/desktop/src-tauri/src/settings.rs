//! User preferences, saved as `settings.json` in the app's config folder.

use serde::{Deserialize, Serialize};

use crate::shortcut;

/// Dictation language, chosen per recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    Cs,
    Es,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::En, Language::Cs, Language::Es];

    /// ISO 639-1 code, as sent to the transcription service.
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Cs => "cs",
            Language::Es => "es",
        }
    }

    /// The language's own name, for menus.
    pub fn name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Cs => "Čeština",
            Language::Es => "Español",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Hold-to-talk shortcut as an accelerator string, e.g. `Control+Alt+Space`.
    pub shortcut: String,
    pub language: Language,
    /// Paste into the focused app. When off, the text is only copied to the clipboard.
    pub auto_paste: bool,
    /// Put back whatever was on the clipboard before Voca pasted.
    pub restore_clipboard: bool,
    /// Keep recent dictations so they can be copied again if a paste goes wrong.
    pub keep_history: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            shortcut: shortcut::DEFAULT.to_string(),
            language: Language::En,
            auto_paste: true,
            restore_clipboard: true,
            keep_history: true,
        }
    }
}

impl Settings {
    /// Checks settings coming from the UI before they are applied.
    pub fn validate(&self) -> Result<(), String> {
        shortcut::parse(&self.shortcut).map(|_| ())
    }
}

/// A change to some settings. The UI and the menu send only what changed, so two quick edits
/// (or a menu click during a UI edit) can't overwrite each other with stale values.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SettingsPatch {
    pub shortcut: Option<String>,
    pub language: Option<Language>,
    pub auto_paste: Option<bool>,
    pub restore_clipboard: Option<bool>,
    pub keep_history: Option<bool>,
}

impl SettingsPatch {
    pub fn apply_to(self, settings: &Settings) -> Settings {
        Settings {
            shortcut: self.shortcut.unwrap_or_else(|| settings.shortcut.clone()),
            language: self.language.unwrap_or(settings.language),
            auto_paste: self.auto_paste.unwrap_or(settings.auto_paste),
            restore_clipboard: self.restore_clipboard.unwrap_or(settings.restore_clipboard),
            keep_history: self.keep_history.unwrap_or(settings.keep_history),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let settings: Settings = serde_json::from_str(r#"{ "language": "cs" }"#).unwrap();
        assert_eq!(settings.language, Language::Cs);
        assert_eq!(settings.shortcut, shortcut::DEFAULT);
        assert!(settings.auto_paste);
    }

    #[test]
    fn serializes_with_camel_case_keys() {
        let json = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(json["restoreClipboard"], true);
        assert_eq!(json["language"], "en");
    }

    #[test]
    fn patches_only_change_what_they_name() {
        let patch: SettingsPatch = serde_json::from_str(r#"{ "autoPaste": false }"#).unwrap();
        let current = Settings {
            language: Language::Cs,
            ..Settings::default()
        };
        let updated = patch.apply_to(&current);
        assert!(!updated.auto_paste);
        assert_eq!(updated.language, Language::Cs);
        assert_eq!(updated.shortcut, current.shortcut);
    }

    #[test]
    fn rejects_shortcuts_that_would_interfere_with_typing() {
        let settings = Settings {
            shortcut: "Shift+A".into(),
            ..Settings::default()
        };
        assert!(settings.validate().is_err());
        assert!(Settings::default().validate().is_ok());
    }
}
