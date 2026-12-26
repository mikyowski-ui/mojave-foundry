//! Recordings with a result script, and carried notes (contracts 14.111).
//!
//! A voice note plays a line of its topic, and the source runs that line's
//! result scripts when it has played. The player plays it from his Pip-Boy.
//! The target's Pip-Boy page of a holodisk is text and runs nothing, and
//! the engine runs no `use_p_proc` for an item the player carries. So a
//! recording the player had picked up, found in a container or been given
//! never ran its script; only the reader of one lying in the world did.
//!
//! The item watcher (`mxitems`, `crate::codegen`) fills both gaps:
//!
//! - **A recording whose line has a result script** ([`scripted_notes`])
//!   opens once by itself after the player gained it, however he did: its
//!   holodisk global is set (a pickup, a script, a talk) or he carries the
//!   item (a container, a body). The result scripts run when it closes.
//!   Not in a fight; the watcher does not run in a talk, and the world
//!   stands still behind an open window, so there it waits by itself.
//! - **Using a carried note** opens its reader: the watcher's procedure on
//!   `HOOK_USEOBJ` keeps the item and asks ([`used_global`]), as a hook may
//!   not wait for a reader, and the watcher opens it on its next run.
//!
//! One global per recording ([`played_global`]) says what has happened:
//! [`SHOWN`] once it opened by itself, [`PLAYED`] once its script ran.
//! Every way of reading it (where it lies, used, by itself) goes by it, so
//! the script runs once and the reader opens by itself once, also after a
//! save and load.
//!
//! A topic the engine speaks on its own ([`own_topic`]) is no recording's:
//! its lines are everybody's, and playing "the first that passes" would run
//! a stranger's script.

use std::collections::BTreeMap;

use crate::build::Pass;
use crate::ir::{
    FormKey, Global, GlobalPurpose, Info, Module, NoteBody, SimId, SimKind, VarTy, global_name,
};

/// The recording has opened by itself.
pub const SHOWN: i32 = 1;
/// The recording's result script has run.
pub const PLAYED: i32 = 2;

/// Subrecord numbers of this module's globals.
pub mod sub {
    /// What has happened to a recording, under the note's
    /// [`super::SimKind::Global`] id.
    pub const PLAYED: u32 = 0x0002_0300;
    /// The PID of the carried note the player used, waiting to open, under
    /// the converter's id.
    pub const USED: u32 = 0x0002_0400;
}

/// The global that says what has happened to a recording: 0, [`SHOWN`] or
/// [`PLAYED`].
pub fn played_global(note: &SimId) -> SimId {
    SimId::new(SimKind::Global, note.form.clone(), sub::PLAYED)
}

/// The global a use of a carried note is asked in: its PID, else 0.
pub fn used_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), sub::USED)
}

/// Whether a topic can be a recording's own, by its editor id: not the
/// greeting and not one the engine says by itself ([`crate::barks`]).
pub fn own_topic(editor_id: &str) -> bool {
    !editor_id.eq_ignore_ascii_case(crate::dialogue::GREETING)
        && crate::barks::trigger_of(editor_id).is_none()
}

/// The lines of a recording that have a result script, in topic order;
/// empty for any other note.
pub fn scripted_lines<'m>(module: &'m Module, note: &SimId) -> Vec<&'m Info> {
    let Some(NoteBody::Voice { topic: Some(topic) }) = module.notes.get(note).map(|n| &n.body)
    else {
        return Vec::new();
    };
    let Some(topic) = module.topics.get(topic) else {
        return Vec::new();
    };
    if !own_topic(&topic.editor_id) {
        return Vec::new();
    }
    topic
        .infos
        .iter()
        .filter_map(|i| module.infos.get(i))
        .filter(|info| {
            info.begin
                .iter()
                .chain(info.end.iter())
                .any(|b| !b.body.is_empty())
        })
        .collect()
}

/// The recordings whose line has a result script, in id order.
pub fn scripted_notes(module: &Module) -> Vec<SimId> {
    module
        .notes
        .keys()
        .filter(|note| !scripted_lines(module, note).is_empty())
        .cloned()
        .collect()
}

/// Whether the item watcher has a note to see to: a scripted recording, or
/// a note that is an item.
pub fn watched(module: &Module, pids: &BTreeMap<FormKey, u32>) -> bool {
    module.notes.keys().any(|n| pids.contains_key(&n.form)) || !scripted_notes(module).is_empty()
}

/// The globals: one per scripted recording, and the used note's when the
/// layer has notes.
pub fn compile(pass: &mut Pass<'_>) {
    if pass.module.notes.is_empty() {
        return;
    }
    add(pass.module, used_global(), "NOTE_USED".to_owned());
    for note in scripted_notes(pass.module) {
        let editor = pass
            .source
            .notes
            .get(&note.form)
            .and_then(|n| n.editor_id.clone())
            .unwrap_or_else(|| note.form.as_str().to_owned());
        let name = global_name(&format!("{editor}_PLAYED"));
        add(pass.module, played_global(&note), name);
    }
}

fn add(module: &mut Module, id: SimId, name: String) {
    module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Item,
        name,
        ty: VarTy::Int,
        initial: 0,
    });
}

#[cfg(test)]
mod tests {
    use super::own_topic;

    #[test]
    fn a_topic_the_engine_speaks_is_no_recordings_own() {
        assert!(own_topic("SomeJournalEntry10"));
        assert!(!own_topic("GREETING"));
        assert!(!own_topic("greeting"));
        assert!(!own_topic("HELLO"));
        assert!(!own_topic("Attack"));
    }
}
