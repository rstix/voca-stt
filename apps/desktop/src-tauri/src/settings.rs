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
    fn rejects_shortcuts_that_would_interfere_with_typing() {
        let settings = Settings {
            shortcut: "Shift+A".into(),
            ..Settings::default()
        };
        assert!(settings.validate().is_err());
        assert!(Settings::default().validate().is_ok());
    }
}
