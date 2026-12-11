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

    /// The other language of `pair`, for the language shortcut. From a language outside the
    /// pair, it switches to the pair's first one.
    pub fn switched(self, pair: [Language; 2]) -> Language {
        if self == pair[0] { pair[1] } else { pair[0] }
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
    /// The Voca server (`services/api`) that turns recordings into text.
    pub server_url: String,
    /// The first-run setup guide was finished or skipped. Until then the window shows the guide
    /// instead of the settings, and opens at every launch.
    pub setup_complete: bool,
    /// The two languages the language shortcut switches between.
    pub language_pair: [Language; 2],
    /// A shortcut that switches between `language_pair`, e.g. `Control+Alt+KeyL`. Empty: none.
    pub language_shortcut: String,
    /// Mute the Mac's sound while the dictation shortcut is held.
    pub mute_while_dictating: bool,
    /// The microphone to record from (its device id, see `audio::microphones`). Empty: the Mac's
    /// default input, as set in System Settings → Sound.
    pub microphone: String,
    /// Keep a meeting's recording after it is transcribed (until the meeting is deleted), so it
    /// can still be saved as a sound file. Off: the recording is deleted once transcribed.
    pub keep_meeting_audio: bool,
}

/// The server started with `uv run voca-api` on this Mac.
pub const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:8787";

impl Default for Settings {
    fn default() -> Self {
        Settings {
            shortcut: shortcut::DEFAULT.to_string(),
            language: Language::En,
            auto_paste: true,
            restore_clipboard: true,
            keep_history: true,
            server_url: DEFAULT_SERVER_URL.to_string(),
            setup_complete: false,
            language_pair: [Language::En, Language::Cs],
            language_shortcut: String::new(),
            mute_while_dictating: true,
            microphone: String::new(),
            keep_meeting_audio: false,
        }
    }
}

impl Settings {
    /// Checks rules that involve more than one setting.
    pub fn check(&self) -> Result<(), String> {
        if !self.language_shortcut.is_empty() && self.language_shortcut == self.shortcut {
            return Err(
                "The language shortcut must be different from the dictation shortcut.".to_string(),
            );
        }
        Ok(())
    }
}

/// Accepts `https://` addresses, and plain `http://` only for this Mac: the access token must
/// never cross a network unencrypted.
pub fn validate_server_url(url: &str) -> Result<(), String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| format!("“{url}” isn't a valid server address."))?;
    let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match parsed.scheme() {
        "https" if parsed.host_str().is_some() => Ok(()),
        "http" if local => Ok(()),
        "http" => Err(
            "Use https:// for a server on another machine, so your access token is encrypted."
                .to_string(),
        ),
        _ => Err(format!("“{url}” isn't a valid server address.")),
    }
}

/// Trims spaces and trailing slashes, so `https://x/` and `https://x` are the same server.
pub fn normalize_server_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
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
    pub server_url: Option<String>,
    pub setup_complete: Option<bool>,
    pub language_pair: Option<[Language; 2]>,
    pub language_shortcut: Option<String>,
    pub mute_while_dictating: Option<bool>,
    pub microphone: Option<String>,
    pub keep_meeting_audio: Option<bool>,
}

impl SettingsPatch {
    /// Checks the changed fields before they are applied. Only those: a bad value saved earlier
    /// (say, a hand-edited server address) must not block an unrelated change like the language.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(shortcut) = &self.shortcut {
            shortcut::validate(shortcut)?;
        }
        if let Some(url) = &self.server_url {
            validate_server_url(&normalize_server_url(url))?;
        }
        if let Some([first, second]) = self.language_pair
            && first == second
        {
            return Err("Pick two different languages to switch between.".to_string());
        }
        if let Some(accelerator) = self.language_shortcut.as_deref().filter(|a| !a.is_empty()) {
            shortcut::parse(accelerator)?;
        }
        Ok(())
    }

    pub fn apply_to(self, settings: &Settings) -> Settings {
        Settings {
            shortcut: self.shortcut.unwrap_or_else(|| settings.shortcut.clone()),
            language: self.language.unwrap_or(settings.language),
            auto_paste: self.auto_paste.unwrap_or(settings.auto_paste),
            restore_clipboard: self.restore_clipboard.unwrap_or(settings.restore_clipboard),
            keep_history: self.keep_history.unwrap_or(settings.keep_history),
            server_url: self
                .server_url
                .map(|url| normalize_server_url(&url))
                .unwrap_or_else(|| settings.server_url.clone()),
            setup_complete: self.setup_complete.unwrap_or(settings.setup_complete),
            language_pair: self.language_pair.unwrap_or(settings.language_pair),
            language_shortcut: self
                .language_shortcut
                .unwrap_or_else(|| settings.language_shortcut.clone()),
            mute_while_dictating: self
                .mute_while_dictating
                .unwrap_or(settings.mute_while_dictating),
            microphone: self
                .microphone
                .unwrap_or_else(|| settings.microphone.clone()),
            keep_meeting_audio: self
                .keep_meeting_audio
                .unwrap_or(settings.keep_meeting_audio),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_guide_shows_until_finished() {
        // A new install, and one from before the guide existed, both get the guide once.
        assert!(!Settings::default().setup_complete);
        let older: Settings = serde_json::from_str(r#"{ "language": "cs" }"#).unwrap();
        assert!(!older.setup_complete);

        let finish: SettingsPatch = serde_json::from_str(r#"{ "setupComplete": true }"#).unwrap();
        let finished = finish.apply_to(&older);
        assert!(finished.setup_complete);
        assert_eq!(finished.language, Language::Cs);
        // Other changes leave it alone.
        let language: SettingsPatch = serde_json::from_str(r#"{ "language": "en" }"#).unwrap();
        assert!(language.apply_to(&finished).setup_complete);
    }

    #[test]
    fn the_language_shortcut_switches_within_the_pair() {
        let pair = [Language::En, Language::Cs];
        assert_eq!(Language::En.switched(pair), Language::Cs);
        assert_eq!(Language::Cs.switched(pair), Language::En);
        // From a language outside the pair, back to its first one.
        assert_eq!(Language::Es.switched(pair), Language::En);
    }

    #[test]
    fn language_shortcut_settings_are_checked() {
        let same_twice: SettingsPatch =
            serde_json::from_str(r#"{ "languagePair": ["cs", "cs"] }"#).unwrap();
        assert!(same_twice.validate().is_err());
        let typing: SettingsPatch =
            serde_json::from_str(r#"{ "languageShortcut": "KeyL" }"#).unwrap();
        assert!(typing.validate().is_err());
        let off: SettingsPatch = serde_json::from_str(r#"{ "languageShortcut": "" }"#).unwrap();
        assert!(off.validate().is_ok());

        let clash = Settings {
            language_shortcut: shortcut::DEFAULT.into(),
            ..Settings::default()
        };
        assert!(clash.check().is_err());
        let fine = Settings {
            language_shortcut: "Control+Alt+KeyL".into(),
            ..Settings::default()
        };
        assert!(fine.check().is_ok());
        assert_eq!(
            Settings::default().language_pair,
            [Language::En, Language::Cs]
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let settings: Settings = serde_json::from_str(r#"{ "language": "cs" }"#).unwrap();
        assert_eq!(settings.language, Language::Cs);
        assert_eq!(settings.shortcut, shortcut::DEFAULT);
        assert!(settings.auto_paste);
        // Settings saved before muting existed get it on.
        assert!(settings.mute_while_dictating);
        assert!(settings.microphone.is_empty());
        assert!(!settings.keep_meeting_audio);
        let off: SettingsPatch =
            serde_json::from_str(r#"{ "muteWhileDictating": false }"#).unwrap();
        assert!(!off.apply_to(&settings).mute_while_dictating);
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
    fn server_addresses_must_protect_the_token() {
        assert!(validate_server_url(DEFAULT_SERVER_URL).is_ok());
        assert!(validate_server_url("http://localhost:8787").is_ok());
        assert!(validate_server_url("https://voca.example.com").is_ok());
        assert!(validate_server_url("http://voca.example.com").is_err());
        assert!(validate_server_url("ftp://voca.example.com").is_err());
        assert!(validate_server_url("not a url").is_err());
    }

    #[test]
    fn server_addresses_are_normalized() {
        let patch = SettingsPatch {
            server_url: Some(" https://voca.example.com/ ".into()),
            ..SettingsPatch::default()
        };
        assert_eq!(
            patch.apply_to(&Settings::default()).server_url,
            "https://voca.example.com"
        );
    }

    #[test]
    fn rejects_shortcuts_that_would_interfere_with_typing() {
        let patch = SettingsPatch {
            shortcut: Some("Shift+A".into()),
            ..SettingsPatch::default()
        };
        assert!(patch.validate().is_err());
        let patch = SettingsPatch {
            shortcut: Some(shortcut::DEFAULT.into()),
            ..SettingsPatch::default()
        };
        assert!(patch.validate().is_ok());
    }

    #[test]
    fn validates_only_the_changed_fields() {
        let bad_url = SettingsPatch {
            server_url: Some(" http://192.168.1.5:8787/ ".into()),
            ..SettingsPatch::default()
        };
        assert!(bad_url.validate().is_err());
        // Changing the language works even if the saved address is bad.
        let language = SettingsPatch {
            language: Some(Language::Cs),
            ..SettingsPatch::default()
        };
        assert!(language.validate().is_ok());
        let good_url = SettingsPatch {
            server_url: Some(" https://voca.example.com/ ".into()),
            ..SettingsPatch::default()
        };
        assert!(good_url.validate().is_ok());
    }
}
