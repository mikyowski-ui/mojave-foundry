//! The watched items of the build (contracts 11.12,
//! [`crate::item_events`]): the item bases placed in the slice and the
//! ones the code built so far hands to an item function
//! ([`crate::items::ITEM_FUNCTIONS`]: what `AddItem` gives, what
//! `GetItemCount` counts, ...), whose script has an `OnAdd`, `OnEquip`,
//! `OnUnequip` or `OnFire` block. Their scripts are compiled here (a placed
//! one's already is), so that what the blocks name (globals, quests,
//! messages, reputations) is built with the rest.

use std::collections::BTreeSet;

use super::Builder;
use crate::diag::{Category, Diag};
use crate::ir::{FormKey, PlacedKind, SimId, SimKind};
use crate::item_events::{ITEM_SIGS, is_item_event, text_has_blocks, watched_blocks};

impl Builder<'_> {
    /// Whether `form` is an item record.
    fn is_item(&self, form: &FormKey) -> bool {
        let names = &self.source.names;
        names
            .binary_search_by(|n| n.form.cmp(form))
            .ok()
            .and_then(|i| names.get(i))
            .or_else(|| names.iter().find(|n| &n.form == form))
            .is_some_and(|n| ITEM_SIGS.contains(&n.sig.as_str()))
    }

    /// Finds and compiles the watched items' scripts; run again after more
    /// code is built, it adds what that code names.
    pub(super) fn item_scripts(&mut self) {
        let mut bases: BTreeSet<FormKey> = self
            .placed
            .values()
            .flatten()
            .filter(|o| o.kind == PlacedKind::Item)
            .filter_map(|o| o.base.clone())
            .collect();
        bases.extend(crate::items::item_call_forms(&self.module));
        for base in bases {
            if self.module.item_scripts.contains_key(&base) || !self.is_item(&base) {
                continue;
            }
            let Some(script) = self.source.base_scripts.get(&base).cloned() else {
                continue;
            };
            let id = SimId::of(SimKind::Script, &script);
            if !self.module.scripts.contains_key(&id) {
                let has = self
                    .source
                    .scripts
                    .get(&script)
                    .is_some_and(|s| text_has_blocks(&s.body.source));
                if !has || self.compile_record(&script, None).is_none() {
                    continue;
                }
            }
            let Some(compiled) = self.module.scripts.get(&id) else {
                continue;
            };
            if !compiled.blocks.iter().any(|b| is_item_event(&b.event)) {
                continue;
            }
            // A block filtered on another actor or container is not
            // watched: reported here, as the watcher may not exist.
            let editor_id = compiled.editor_id.clone();
            for (event, why) in watched_blocks(compiled).dropped {
                self.diag(
                    Diag::warning(
                        Category::UnsupportedBlock,
                        format!("block {event} of {editor_id} is not run: {why}"),
                    )
                    .owned_by(&id)
                    .about(event),
                );
            }
            self.module.item_scripts.insert(base, id);
        }
    }
}
