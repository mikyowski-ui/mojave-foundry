//! The script of a person or creature who takes it from a template
//! (`docs/contracts.md` 14.93), read from `records.sqlite`.
//!
//! An actor whose `ACBS` has the script bit ([`USE_SCRIPT`]) and who names a
//! template has the template's script, whatever its own record stores; a
//! template without a script leaves it with none. The walk is the one the
//! actor documents make for the other groups (`crate::actors`): each group
//! on its own, a leveled list by its first entry at the lowest level, and a
//! chain that ends nowhere leaves the actor its own data.
//!
//! It reads the raw store, so that a file already written serves; one
//! without raw data for the actors gives every actor its own script.

use std::collections::{BTreeMap, BTreeSet};

use crate::actors::MAX_CHAIN;
use crate::error::MirError;
use crate::paths::FormKey;
use crate::reader::Records;

/// Template flag: the script (`SCRI`).
pub const USE_SCRIPT: u16 = 0x0200;

/// The length of an `ACBS`, and where its template flags are.
const ACBS_LEN: usize = 24;
const TEMPLATE_FLAGS_AT: usize = 22;

/// What a record of the walk is.
enum Step {
    /// An actor: its template flags and the template it names.
    Actor(u16, Option<FormKey>),
    /// A leveled list: the entry it stands for.
    List(Option<FormKey>),
}

/// Finds the suppliers of the template groups; keeps the master lists.
pub struct Templates<'r> {
    records: &'r Records,
    masters: BTreeMap<String, Vec<String>>,
}

impl<'r> Templates<'r> {
    /// Over an open records file.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn new(records: &'r Records) -> Result<Self, MirError> {
        let masters = match records.plugin_masters() {
            Ok(list) => list.into_iter().collect(),
            // A file from before the master lists: nobody is followed.
            Err(MirError::MissingTable(_)) => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { records, masters })
    }

    /// The actor that supplies the group of the template flag `flag` for
    /// `start` (an actor, or a leveled list of actors): `start` itself when
    /// it takes the group from nobody.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn supplier(&self, start: &FormKey, flag: u16) -> Result<FormKey, MirError> {
        let mut seen = BTreeSet::new();
        let Some(mut current) = self.through_lists(start.clone(), &mut seen)? else {
            return Ok(start.clone());
        };
        seen.insert(current.clone());
        for _ in 0..MAX_CHAIN {
            let Some(Step::Actor(flags, Some(template))) = self.step(&current)? else {
                break;
            };
            if flags & flag == 0 {
                break;
            }
            let Some(next) = self.through_lists(template, &mut seen)? else {
                break;
            };
            if !seen.insert(next.clone()) {
                break;
            }
            current = next;
        }
        Ok(current)
    }

    /// The script `actor` runs.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn script(&self, actor: &FormKey) -> Result<Option<FormKey>, MirError> {
        let supplier = self.supplier(actor, USE_SCRIPT)?;
        let object = self.records.base_object(&supplier)?;
        Ok(object.and_then(|o| o.script))
    }

    fn through_lists(
        &self,
        mut key: FormKey,
        seen: &mut BTreeSet<FormKey>,
    ) -> Result<Option<FormKey>, MirError> {
        for _ in 0..MAX_CHAIN {
            match self.step(&key)? {
                Some(Step::Actor(..)) => return Ok(Some(key)),
                Some(Step::List(Some(entry))) if seen.insert(key) => key = entry,
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    fn step(&self, key: &FormKey) -> Result<Option<Step>, MirError> {
        let Some(row) = self.records.record(key)? else {
            return Ok(None);
        };
        let form = |data: &[u8]| {
            let raw = u32::from_le_bytes(*data.first_chunk::<4>()?);
            self.resolve(&row.plugin, raw)
        };
        match row.sig.as_str() {
            "NPC_" | "CREA" => {
                let (mut flags, mut template) = (0, None);
                for (sig, data) in self.records.raw_subrecords(key)? {
                    if sig == "ACBS" && data.len() == ACBS_LEN {
                        let at = TEMPLATE_FLAGS_AT;
                        flags = u16::from_le_bytes([data[at], data[at + 1]]);
                    } else if sig == "TPLT" {
                        template = form(&data);
                    }
                }
                Ok(Some(Step::Actor(flags, template)))
            }
            "LVLN" | "LVLC" => {
                // An entry: the level, two unused bytes, the form.
                let mut first: Option<(i16, FormKey)> = None;
                for (sig, data) in self.records.raw_subrecords(key)? {
                    if sig != "LVLO" || data.len() < 8 {
                        continue;
                    }
                    let level = i16::from_le_bytes([data[0], data[1]]);
                    if let Some(entry) = form(&data[4..])
                        && first.as_ref().is_none_or(|(lowest, _)| level < *lowest)
                    {
                        first = Some((level, entry));
                    }
                }
                Ok(Some(Step::List(first.map(|(_, entry)| entry))))
            }
            _ => Ok(None),
        }
    }

    /// A raw form of a record of `plugin`: the high byte is a place in the
    /// plugin's master list, one past its end the plugin itself.
    fn resolve(&self, plugin: &str, raw: u32) -> Option<FormKey> {
        if raw == 0 {
            return None;
        }
        let plugin = plugin.to_ascii_lowercase();
        let masters = self.masters.get(&plugin)?;
        let owner = masters.get((raw >> 24) as usize).unwrap_or(&plugin);
        Some(FormKey::new(owner, raw & 0x00ff_ffff))
    }
}

impl Records {
    /// The script every actor and leveled list of actors runs, by its
    /// template; `None` for one without a script. An actor that takes the
    /// script from a template never has its own.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn actor_scripts(&self) -> Result<BTreeMap<FormKey, Option<FormKey>>, MirError> {
        let templates = Templates::new(self)?;
        let mut statement = self.connection().prepare(
            "SELECT form FROM records WHERE sig IN ('NPC_', 'CREA', 'LVLN', 'LVLC') ORDER BY form",
        )?;
        let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = BTreeMap::new();
        for row in rows {
            if let Ok(actor) = row?.parse::<FormKey>() {
                let script = templates.script(&actor)?;
                out.insert(actor, script);
            }
        }
        Ok(out)
    }
}
