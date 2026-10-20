//! Recent dictations, kept as a backup so text is never lost when pasting goes wrong.
//! Saved as `history.json` next to the settings; turned off with the "Keep recent dictations"
//! setting. Audio is never stored.

use serde::{Deserialize, Serialize};

use crate::settings::Language;

/// How many dictations to keep.
pub const LIMIT: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: u64,
    pub text: String,
    pub language: Language,
    /// Unix time in milliseconds.
    pub created_at_ms: u64,
}

/// Newest first, at most [`LIMIT`] entries.
#[derive(Debug, Default)]
pub struct History {
    entries: Vec<Entry>,
}

impl History {
    pub fn from_entries(mut entries: Vec<Entry>) -> Self {
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.id));
        entries.truncate(LIMIT);
        History { entries }
    }

    pub fn add(&mut self, text: String, language: Language, created_at_ms: u64) -> &Entry {
        let id = self.entries.first().map_or(1, |newest| newest.id + 1);
        self.entries.insert(
            0,
            Entry {
                id,
                text,
                language,
                created_at_ms,
            },
        );
        self.entries.truncate(LIMIT);
        &self.entries[0]
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_newest_first_and_caps_the_list() {
        let mut history = History::default();
        for i in 0..(LIMIT + 5) {
            history.add(format!("dictation {i}"), Language::En, i as u64);
        }
        assert_eq!(history.entries().len(), LIMIT);
        assert_eq!(
            history.entries()[0].text,
            format!("dictation {}", LIMIT + 4)
        );
        assert_eq!(history.entries()[LIMIT - 1].text, "dictation 5");
    }

    #[test]
    fn ids_stay_unique_after_reloading() {
        let mut history = History::default();
        history.add("one".into(), Language::En, 0);
        history.add("two".into(), Language::Cs, 0);

        let mut reloaded = History::from_entries(history.entries().to_vec());
        let id = reloaded.add("three".into(), Language::Es, 0).id;
        assert_eq!(id, 3);
        assert_eq!(
            reloaded.get(2).map(|entry| entry.text.as_str()),
            Some("two")
        );
    }

    #[test]
    fn clear_removes_everything() {
        let mut history = History::default();
        history.add("one".into(), Language::En, 0);
        history.clear();
        assert!(history.entries().is_empty());
    }
}
