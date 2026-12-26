//! The text table behind `Module::texts`, and the converter's own labels
//! (spec 3.2, 4.10): the only text this repository writes.

use std::collections::HashMap;

use crate::ir::{SimId, Text, TextId, TextRole};

/// The converter labels: number and English text. Numbers 1 to 99 are the
/// dialogue message ids of spec 4.10; they are stable, and a later pass
/// adds labels after the last one.
pub const LABELS: &[(u32, &str)] = &[
    (1, "[Continue]"),
    (2, "Goodbye."),
    (3, "[Done]"),
    (4, "Back"),
    (5, "Exit"),
    (6, "[Speech "),
    (7, "%] "),
    (8, "["),
    (9, "] "),
    (10, "/"),
    (11, "[Password]"),
    (12, "[Science "),
    (13, "] Hack"),
    (14, "Note added: "),
    (15, "Unlocked with the key."),
    (16, "The lock is too hard."),
    (17, "Speech"),
    (18, "Barter"),
    (19, "Medicine"),
    (20, "Science"),
    (21, "Explosives"),
    (22, "Lockpick"),
    (23, "Repair"),
    (24, "Sneak"),
    (25, "Strength"),
    (26, "Perception"),
    (27, "Endurance"),
    (28, "Charisma"),
    (29, "Intelligence"),
    (30, "Agility"),
    (31, "Luck"),
    (32, "(Waits for you to speak.)"),
    (33, "More"),
    (34, "Terminal locked."),
    (35, "Terminal locked out."),
    (36, "Full text"),
    (37, "It is locked."),
];

/// A reader menu's "More" entry (more than nine items).
pub const MORE_LABEL: u32 = 33;
/// A locked terminal's screen text, and the notice of a password-only
/// terminal opened without its note.
pub const LOCKED_LABEL: u32 = 34;
/// A locked-out terminal's screen text.
pub const LOCKED_OUT_LABEL: u32 = 35;
/// A reader's entry showing a whole text that did not fit (a header, a
/// button line) as a page.
pub const FULL_TEXT_LABEL: u32 = 36;
/// What a locked door says to the player who walks up to it.
pub const DOOR_LOCKED_LABEL: u32 = 37;

/// The text of converter label `number` (empty when there is none).
pub fn label_text(number: u32) -> &'static str {
    LABELS
        .iter()
        .find(|(n, _)| *n == number)
        .map_or("", |(_, t)| t)
}

/// The label said when no greeting INFO passes (spec 4.9): the reply
/// above the hub.
pub const GREETING_LABEL: u32 = 32;

/// What a listener sees of a spoken line or topic name: the source hides
/// `{...}`, its notes to the voice actors (`{angry}`, a pronunciation
/// before a name). Spaces are folded. A note closed by `)` by mistake ends
/// there; a `{` that nothing closes before the next one, and a stray `}`,
/// are dropped alone, so no words are lost. A line that is only a note
/// comes out empty.
pub fn without_directions(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let note = rest[at..].starts_with('{');
        rest = &rest[at + 1..];
        if note {
            let span = &rest[..rest.find('{').unwrap_or(rest.len())];
            if let Some(end) = span.find('}').or_else(|| span.find(')')) {
                rest = &rest[end + 1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Builds `Module::texts`: interns each (owner, role, text) once, in the
/// order of the calls. The build calls it in [`SimId`] order, so the
/// numbering is stable under reordering of the input records.
#[derive(Debug, Default)]
pub struct TextTable {
    texts: Vec<Text>,
    seen: HashMap<(SimId, TextRole, String), TextId>,
}

impl TextTable {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// A table holding the converter labels first.
    pub fn with_labels() -> Self {
        let mut table = Self::new();
        for &(number, text) in LABELS {
            table.intern(&SimId::label(number), TextRole::Label, text);
        }
        table
    }

    /// The text of an id, when it has one.
    pub fn source(&self, id: TextId) -> Option<&str> {
        self.texts.get(id.0 as usize).map(|t| t.source.as_str())
    }

    /// The id of a text, added if new.
    pub fn intern(&mut self, owner: &SimId, role: TextRole, source: &str) -> TextId {
        let key = (owner.clone(), role, source.to_owned());
        if let Some(&id) = self.seen.get(&key) {
            return id;
        }
        let id = TextId(u32::try_from(self.texts.len()).unwrap_or(u32::MAX));
        self.texts.push(Text {
            owner: owner.clone(),
            source: source.to_owned(),
            role,
        });
        self.seen.insert(key, id);
        id
    }

    /// The id of an optional text; `None` for an absent or empty one.
    pub fn intern_opt(
        &mut self,
        owner: &SimId,
        role: TextRole,
        source: Option<&str>,
    ) -> Option<TextId> {
        source
            .filter(|s| !s.is_empty())
            .map(|s| self.intern(owner, role, s))
    }

    /// The id of a label by number.
    pub fn label(&mut self, number: u32) -> Option<TextId> {
        LABELS
            .iter()
            .find(|(n, _)| *n == number)
            .map(|&(n, text)| self.intern(&SimId::label(n), TextRole::Label, text))
    }

    /// How many texts it holds.
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// The texts, by id.
    pub fn into_texts(self) -> Vec<Text> {
        self.texts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{FormKey, SimKind};

    #[test]
    fn notes_to_the_voice_actors_are_hidden_and_no_words_are_lost() {
        for (source, heard) in [
            (
                "{Narration}As the  battle {emph}ended, he left.",
                "As the battle ended, he left.",
            ),
            (
                "{a name}Marcus awaits you in {a place}Rome.",
                "Marcus awaits you in Rome.",
            ),
            ("{LATIN}{\"way\"}Vale.", "Vale."),
            ("{laughter}", ""),
            // Mistyped closings, as the masters hold them.
            ("{thrilled}}It is? It will?", "It is? It will?"),
            ("{explaining)It's cramped in here.", "It's cramped in here."),
            ("{angry}You! {a name)Marcus awaits!", "You! Marcus awaits!"),
            (
                "An open { brace stays harmless",
                "An open brace stays harmless",
            ),
            ("No notes (but an aside).", "No notes (but an aside)."),
        ] {
            assert_eq!(without_directions(source), heard, "{source}");
        }
    }

    #[test]
    fn interning_dedupes_per_owner_and_role() {
        let mut table = TextTable::with_labels();
        let base = table.len();
        let a = SimId::of(SimKind::Info, &FormKey::new("x.esm", 1));
        let first = table.intern(&a, TextRole::Response, "Hello.");
        assert_eq!(first, TextId(base as u32));
        assert_eq!(table.intern(&a, TextRole::Response, "Hello."), first);
        assert_ne!(table.intern(&a, TextRole::Prompt, "Hello."), first);
        assert_eq!(table.intern_opt(&a, TextRole::Prompt, Some("")), None);
        assert_eq!(table.label(1), Some(TextId(0)));
        let numbers: Vec<u32> = LABELS.iter().map(|(n, _)| *n).collect();
        let mut sorted = numbers.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(numbers, sorted);
        assert!(numbers.iter().all(|n| (1..=99).contains(n)));
    }
}
