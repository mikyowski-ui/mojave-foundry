//! What the scripts, quests, dialogue, packages and terminals that belong
//! to a set of placed things name.
//!
//! [`Records::script_named_forms`] is every form any script of the plugin
//! list names. That is too wide to keep an item by: a generic item (a tin
//! can) is named by some workbench or some far-off dialogue result, and
//! would be kept wherever it lies. [`NamingFacts::named_by_present`]
//! starts from what a map actually places (its references and their
//! bases) and names only what their own logic names:
//!
//! - **Present owners**: the script of a present base; a present
//!   terminal; the packages of a present actor; a quest with a target
//!   among the present references; a dialogue line (`INFO`) whose speaker
//!   is present or whose conditions pick a present actor (`GetIsID` on its
//!   base, `GetIsReference` on it, or a condition run on it). Then, one
//!   hop further, every script, package, terminal, quest or topic one of
//!   those names (the robot's script names its ID-check topic). A
//!   terminal's sub-terminals, a topic's lines (those for a present
//!   speaker, or for anyone: a line whose speaker or `GetIsID` names only
//!   absent actors is someone else's) and a quest's own script belong to
//!   their owner at its hop. No second hop: quests and scripts
//!   name one another in long chains (a stage starts the next quest),
//!   and two hops from a car park already reach most of the game.
//! - **Named forms**: every form a present owner's script reference list
//!   (`SCRO`) names, and every form a present owner's conditions name as a
//!   parameter (the item a `GetItemCount` counts).
//!
//! A quest is not present because one of its lines is: a town's generic
//! quest holds the lines of every settler, and its stages would name the
//! whole town's errands.

use std::collections::{BTreeMap, BTreeSet};

use crate::{FormKey, MirError, Records};

/// `GetIsID`: its first parameter is a base form.
pub const GET_IS_ID: u32 = 72;
/// `GetIsReference`: its first parameter is a placed reference.
pub const GET_IS_REFERENCE: u32 = 136;
/// The record-header flag an item base carries when it is a quest item.
pub const QUEST_ITEM_FLAG: u32 = 0x400;
/// The item signatures [`QUEST_ITEM_FLAG`] means "quest item" on.
pub const QUEST_ITEM_KINDS: &[&str] = &[
    "ALCH", "AMMO", "ARMO", "BOOK", "KEYM", "MISC", "NOTE", "WEAP",
];

/// One condition, reduced to what naming needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamingCondition {
    /// The record the condition belongs to.
    pub owner: FormKey,
    /// The function index.
    pub function: u32,
    /// The parameters as forms of the plugin list, where they are ones.
    pub params: [Option<FormKey>; 2],
    /// The reference the condition runs on (run on 2).
    pub reference: Option<FormKey>,
}

/// The tables [`NamingFacts::named_by_present`] reads, in memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamingFacts {
    /// The signature of every form an owner rule needs to tell apart
    /// (scripts, packages, terminals, quests, topics, lines).
    pub kinds: BTreeMap<FormKey, String>,
    /// `(owner, form)` of every script reference list (`SCRO`).
    pub script_refs: Vec<(FormKey, FormKey)>,
    /// Every condition.
    pub conditions: Vec<NamingCondition>,
    /// A base's (or a quest's) attached script.
    pub scripts: BTreeMap<FormKey, FormKey>,
    /// `(actor base, package)`.
    pub actor_packages: Vec<(FormKey, FormKey)>,
    /// A line's topic.
    pub info_topic: BTreeMap<FormKey, FormKey>,
    /// A line's speaker (New Vegas `ANAM`).
    pub info_speaker: BTreeMap<FormKey, FormKey>,
    /// `(quest, target reference)` of every objective target.
    pub quest_targets: Vec<(FormKey, FormKey)>,
    /// `(terminal, sub-terminal)` of every menu item that opens one.
    pub sub_terminals: Vec<(FormKey, FormKey)>,
}

/// What the logic of a set of present things names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresentNames {
    /// The present owners: scripts, packages, terminals, quests, topics
    /// and lines that belong to what is present.
    pub owners: BTreeSet<FormKey>,
    /// Every form they name.
    pub forms: BTreeSet<FormKey>,
}

impl NamingFacts {
    fn is(&self, form: &FormKey, kind: &str) -> bool {
        self.kinds.get(form).is_some_and(|k| k == kind)
    }

    /// The owners and named forms of `present` (placed references and
    /// their bases): see the module documentation.
    pub fn named_by_present(&self, present: &BTreeSet<FormKey>) -> PresentNames {
        let mut owners: BTreeSet<FormKey> = BTreeSet::new();
        for form in present {
            if let Some(script) = self.scripts.get(form) {
                owners.insert(script.clone());
            }
            if self.is(form, "TERM") {
                owners.insert(form.clone());
            }
        }
        for (actor, package) in &self.actor_packages {
            if present.contains(actor) {
                owners.insert(package.clone());
            }
        }
        for (quest, target) in &self.quest_targets {
            if present.contains(target) {
                owners.insert(quest.clone());
            }
        }
        for (info, speaker) in &self.info_speaker {
            if present.contains(speaker) {
                owners.insert(info.clone());
            }
        }
        for c in &self.conditions {
            if !self.is(&c.owner, "INFO") {
                continue;
            }
            let picks = match c.function {
                GET_IS_ID | GET_IS_REFERENCE => {
                    c.params[0].as_ref().is_some_and(|p| present.contains(p))
                }
                _ => false,
            } || c.reference.as_ref().is_some_and(|r| present.contains(r));
            if picks {
                owners.insert(c.owner.clone());
            }
        }

        let mut by_owner: BTreeMap<&FormKey, Vec<&FormKey>> = BTreeMap::new();
        for (owner, form) in &self.script_refs {
            by_owner.entry(owner).or_default().push(form);
        }
        let mut params_of: BTreeMap<&FormKey, Vec<&FormKey>> = BTreeMap::new();
        for c in &self.conditions {
            for p in c.params.iter().flatten() {
                params_of.entry(&c.owner).or_default().push(p);
            }
        }
        // Who a line is for: its speaker and the actors its conditions
        // pick. A present topic's line for someone absent is not present.
        let mut speakers: BTreeMap<&FormKey, Vec<&FormKey>> = BTreeMap::new();
        for (info, speaker) in &self.info_speaker {
            speakers.entry(info).or_default().push(speaker);
        }
        for c in &self.conditions {
            if matches!(c.function, GET_IS_ID | GET_IS_REFERENCE)
                && let Some(p) = &c.params[0]
            {
                speakers.entry(&c.owner).or_default().push(p);
            }
        }
        let for_present = |info: &FormKey| {
            speakers
                .get(info)
                .is_none_or(|s| s.iter().any(|p| present.contains(*p)))
        };
        let mut lines_of: BTreeMap<&FormKey, Vec<&FormKey>> = BTreeMap::new();
        for (info, topic) in &self.info_topic {
            if for_present(info) {
                lines_of.entry(topic).or_default().push(info);
            }
        }
        let mut subs_of: BTreeMap<&FormKey, Vec<&FormKey>> = BTreeMap::new();
        for (terminal, sub) in &self.sub_terminals {
            subs_of.entry(terminal).or_default().push(sub);
        }

        // Each owner with its hop from what is present: 0 for the seeds,
        // 1 for what a seed names. A terminal's sub-terminals, a topic's
        // lines and a quest's own script share their owner's hop.
        let mut hops: BTreeMap<FormKey, u8> = owners.iter().map(|o| (o.clone(), 0)).collect();
        let mut queue: Vec<(FormKey, u8)> = owners.iter().map(|o| (o.clone(), 0)).collect();
        fn add(
            hops: &mut BTreeMap<FormKey, u8>,
            queue: &mut Vec<(FormKey, u8)>,
            f: &FormKey,
            hop: u8,
        ) {
            if hops.get(f).is_none_or(|h| *h > hop) {
                hops.insert(f.clone(), hop);
                queue.push((f.clone(), hop));
            }
        }
        let mut forms: BTreeSet<FormKey> = BTreeSet::new();
        while let Some((owner, hop)) = queue.pop() {
            if hops.get(&owner).is_some_and(|h| *h < hop) {
                continue;
            }
            let mut attached: Vec<&FormKey> = Vec::new();
            attached.extend(subs_of.get(&owner).into_iter().flatten().copied());
            if self.is(&owner, "DIAL") {
                attached.extend(lines_of.get(&owner).into_iter().flatten().copied());
            }
            if self.is(&owner, "QUST") {
                attached.extend(self.scripts.get(&owner));
            }
            for f in attached {
                add(&mut hops, &mut queue, f, hop);
            }
            let named = by_owner
                .get(&owner)
                .into_iter()
                .flatten()
                .chain(params_of.get(&owner).into_iter().flatten());
            for form in named.copied().collect::<Vec<_>>() {
                forms.insert(form.clone());
                let owning = self.kinds.get(form).is_some_and(|k| {
                    matches!(k.as_str(), "SCPT" | "PACK" | "TERM" | "QUST" | "DIAL")
                });
                if owning && hop == 0 {
                    add(&mut hops, &mut queue, form, 1);
                }
            }
        }
        let owners: BTreeSet<FormKey> = hops.into_keys().collect();
        PresentNames { owners, forms }
    }
}

/// A condition parameter as stored (a load-order form id) read as a form
/// of the plugin list: master index 0 is the first plugin of the load
/// order (the game's master, the only master of every retail plugin), any
/// other index the owner's own plugin (a retail add-on names its own
/// forms with the index after its one master). `None` for 0.
#[must_use]
pub fn param_form(raw: u32, owner: &FormKey, first_plugin: &str) -> Option<FormKey> {
    if raw == 0 {
        return None;
    }
    let plugin = if raw >> 24 == 0 {
        first_plugin
    } else {
        owner.plugin.as_str()
    };
    Some(FormKey::new(plugin, raw & 0x00ff_ffff))
}

impl Records {
    /// The tables of [`NamingFacts`], read whole. A condition parameter is
    /// kept as a form only when the plugin list has a record of it.
    ///
    /// # Errors
    ///
    /// SQLite errors, and [`MirError::MissingTable`] on an older file.
    pub fn naming_facts(&self) -> Result<NamingFacts, MirError> {
        for table in [
            "script_refs",
            "conditions",
            "infos",
            "actor_packages",
            "quest_targets",
            "terminal_items",
            "plugins",
        ] {
            self.require(table)?;
        }
        let conn = self.connection();
        let key = |text: String| text.parse::<FormKey>().ok();
        let mut facts = NamingFacts::default();
        let mut statement = conn.prepare(
            "SELECT form, sig, script FROM records WHERE sig IN \
             ('SCPT', 'PACK', 'TERM', 'QUST', 'DIAL', 'INFO') OR script IS NOT NULL",
        )?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (form, sig, script) = row?;
            let Some(form) = key(form) else { continue };
            if let Some(script) = script.and_then(key) {
                facts.scripts.insert(form.clone(), script);
            }
            if matches!(
                sig.as_str(),
                "SCPT" | "PACK" | "TERM" | "QUST" | "DIAL" | "INFO"
            ) {
                facts.kinds.insert(form, sig);
            }
        }
        // A templated actor runs its template's script (contracts 14.93).
        for (actor, script) in self.actor_scripts()? {
            match script {
                Some(script) => facts.scripts.insert(actor, script),
                None => facts.scripts.remove(&actor),
            };
        }
        let mut statement = conn.prepare("SELECT owner, form FROM script_refs ORDER BY rowid")?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (owner, form) = row?;
            if let (Some(owner), Some(form)) = (key(owner), key(form)) {
                facts.script_refs.push((owner, form));
            }
        }
        let first: Option<String> = conn
            .query_row(
                "SELECT name FROM plugins ORDER BY load_order LIMIT 1",
                [],
                |r| r.get(0),
            )
            .ok();
        let first = first.unwrap_or_default().to_lowercase();
        let p1 = self.column_or_null("conditions", "param1_ref")?;
        let mut statement = conn.prepare(&format!(
            "SELECT owner, function, param1, param2, reference, {p1} FROM conditions \
             ORDER BY owner, seq"
        ))?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? as u32,
                r.get::<_, i64>(2)? as u32,
                r.get::<_, i64>(3)? as u32,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut exists = conn.prepare("SELECT 1 FROM records WHERE form = ?1")?;
        let mut placed = conn.prepare("SELECT 1 FROM placed_refs WHERE form = ?1")?;
        let mut known = |form: &FormKey| -> Result<bool, MirError> {
            let text = form.to_string();
            Ok(exists.exists([text.as_str()])? || placed.exists([text.as_str()])?)
        };
        for row in rows {
            let (owner, function, param1, param2, reference, param1_ref) = row?;
            let Some(owner) = key(owner) else { continue };
            let mut params = [None, None];
            for (slot, raw) in [param1, param2].into_iter().enumerate() {
                if let Some(form) = param_form(raw, &owner, &first)
                    && known(&form)?
                {
                    params[slot] = Some(form);
                }
            }
            if let Some(r) = param1_ref.and_then(key) {
                params[0] = Some(r);
            }
            facts.conditions.push(NamingCondition {
                owner,
                function,
                params,
                reference: reference.and_then(key),
            });
        }
        let mut statement = conn.prepare("SELECT form, topic, speaker FROM infos")?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (info, topic, speaker) = row?;
            let Some(info) = key(info) else { continue };
            if let Some(topic) = topic.and_then(key) {
                facts.info_topic.insert(info.clone(), topic);
            }
            if let Some(speaker) = speaker.and_then(key) {
                facts.info_speaker.insert(info, speaker);
            }
        }
        let mut statement =
            conn.prepare("SELECT actor, package FROM actor_packages ORDER BY actor, seq")?;
        let rows = statement.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (actor, package) = row?;
            if let (Some(actor), Some(package)) = (key(actor), package.and_then(key)) {
                facts.actor_packages.push((actor, package));
            }
        }
        let mut statement = conn.prepare(
            "SELECT quest, target FROM quest_targets WHERE target IS NOT NULL \
             ORDER BY quest, objective, seq",
        )?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (quest, target) = row?;
            if let (Some(quest), Some(target)) = (key(quest), key(target)) {
                facts.quest_targets.push((quest, target));
            }
        }
        let mut statement = conn.prepare(
            "SELECT terminal, sub_terminal FROM terminal_items WHERE sub_terminal IS NOT NULL \
             ORDER BY terminal, seq",
        )?;
        let rows =
            statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (terminal, sub) = row?;
            if let (Some(terminal), Some(sub)) = (key(terminal), key(sub)) {
                facts.sub_terminals.push((terminal, sub));
            }
        }
        Ok(facts)
    }

    /// The item bases flagged as quest items ([`QUEST_ITEM_FLAG`] on a
    /// record of [`QUEST_ITEM_KINDS`]), sorted.
    ///
    /// # Errors
    ///
    /// SQLite errors.
    pub fn quest_item_forms(&self) -> Result<BTreeSet<FormKey>, MirError> {
        let kinds = QUEST_ITEM_KINDS
            .iter()
            .map(|k| format!("'{k}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut statement = self.connection().prepare(&format!(
            "SELECT form FROM records WHERE sig IN ({kinds}) AND (flags & {QUEST_ITEM_FLAG}) != 0"
        ))?;
        let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = BTreeSet::new();
        for row in rows {
            if let Ok(form) = row?.parse::<FormKey>() {
                out.insert(form);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(id: u32) -> FormKey {
        FormKey::new("fallout3.esm", id)
    }

    /// A robot that asks for an ID through its own topic, a settler with
    /// a package, a workbench script that names a generic can, and a
    /// far-off line that names the can too.
    fn facts() -> NamingFacts {
        let mut f = NamingFacts::default();
        for (id, sig) in [
            (0x10, "SCPT"), // the robot's script
            (0x11, "DIAL"), // its ID-check topic
            (0x12, "INFO"), // the line of that topic
            (0x13, "SCPT"), // a workbench's script
            (0x14, "INFO"), // a line of someone absent
            (0x15, "PACK"), // the settler's package
            (0x16, "QUST"), // a quest with a present target
            (0x17, "SCPT"), // that quest's script
            (0x18, "TERM"), // a terminal
            (0x19, "TERM"), // its sub-terminal
            (0x1a, "INFO"), // a line picked by GetIsID on the settler
            (0x40, "QUST"), // a quest the ID-check line starts
            (0x41, "INFO"), // a line of the ID topic for another robot
        ] {
            f.kinds.insert(k(id), sig.to_owned());
        }
        f.scripts.insert(k(0x100), k(0x10)); // robot base -> script
        f.scripts.insert(k(0x101), k(0x13)); // workbench base -> script
        f.scripts.insert(k(0x16), k(0x17)); // quest -> script
        f.script_refs = vec![
            (k(0x10), k(0x11)),  // robot script names its topic
            (k(0x12), k(0x200)), // the topic's line names the ID
            (k(0x13), k(0x201)), // workbench names the can
            (k(0x14), k(0x201)), // the absent line names the can
            (k(0x15), k(0x202)), // the package names a cup
            (k(0x17), k(0x203)), // the quest script names a plate
            (k(0x19), k(0x204)), // the sub-terminal names a fuse
            (k(0x1a), k(0x205)), // the settler's line names a spoon
            (k(0x12), k(0x40)),  // the ID line starts a quest (a second hop)
            (k(0x40), k(0x207)), // which names a lamp
            (k(0x41), k(0x208)), // the other robot's line names a badge
        ];
        f.info_topic.insert(k(0x12), k(0x11));
        f.info_topic.insert(k(0x41), k(0x11));
        f.info_topic.insert(k(0x14), k(0x30));
        f.info_topic.insert(k(0x1a), k(0x31));
        f.actor_packages.push((k(0x102), k(0x15)));
        f.quest_targets.push((k(0x16), k(0x300)));
        f.sub_terminals.push((k(0x18), k(0x19)));
        f.conditions = vec![
            // The ID check: on the robot, counting the ID.
            NamingCondition {
                owner: k(0x12),
                function: 47,
                params: [Some(k(0x206)), None],
                reference: None,
            },
            NamingCondition {
                owner: k(0x41),
                function: GET_IS_ID,
                params: [Some(k(0x500)), None],
                reference: None,
            },
            NamingCondition {
                owner: k(0x1a),
                function: GET_IS_ID,
                params: [Some(k(0x102)), None],
                reference: None,
            },
            // The absent line counts the can: no presence from that.
            NamingCondition {
                owner: k(0x14),
                function: 47,
                params: [Some(k(0x201)), None],
                reference: None,
            },
        ];
        f
    }

    #[test]
    fn only_the_logic_of_what_is_present_names_forms() {
        let f = facts();
        // Robot (base 0x100), settler (0x102), the quest target 0x300,
        // the terminal 0x18 and the can's base 0x201 itself are placed.
        let present: BTreeSet<FormKey> = [k(0x100), k(0x102), k(0x300), k(0x18), k(0x201)].into();
        let names = f.named_by_present(&present);
        for (form, what) in [
            (0x200, "the ID the robot's own topic names"),
            (0x206, "the ID its condition counts"),
            (0x202, "the settler's package's cup"),
            (0x203, "the present quest's script's plate"),
            (0x204, "the sub-terminal's fuse"),
            (0x205, "the line GetIsID picks for the settler"),
        ] {
            assert!(names.forms.contains(&k(form)), "{what}");
        }
        // The can: its workbench is not placed and the line that names it
        // belongs to someone absent; that the can itself lies here is no
        // reason.
        assert!(!names.forms.contains(&k(0x201)));
        assert!(!names.owners.contains(&k(0x13)));
        assert!(!names.owners.contains(&k(0x14)));
        // One hop only: the quest the robot's line starts is named (it is
        // a form the line names) but its own names are not followed.
        assert!(names.forms.contains(&k(0x40)));
        assert!(!names.owners.contains(&k(0x40)));
        assert!(!names.forms.contains(&k(0x207)));
        // The topic's line for an absent robot is not present.
        assert!(!names.owners.contains(&k(0x41)));
        assert!(!names.forms.contains(&k(0x208)));
        // With the workbench placed, its script names the can.
        let mut with_bench = present.clone();
        with_bench.insert(k(0x101));
        assert!(f.named_by_present(&with_bench).forms.contains(&k(0x201)));
        // Nothing present, nothing named.
        assert!(f.named_by_present(&BTreeSet::new()).forms.is_empty());
    }

    #[test]
    fn parameters_resolve_to_the_first_plugin_or_the_owner() {
        let owner = FormKey::new("dlc.esm", 0x10);
        assert_eq!(
            param_form(0x0003_997e, &owner, "fallout3.esm"),
            Some(FormKey::new("fallout3.esm", 0x3997e))
        );
        assert_eq!(
            param_form(0x0100_0abc, &owner, "fallout3.esm"),
            Some(FormKey::new("dlc.esm", 0xabc))
        );
        assert_eq!(param_form(0, &owner, "fallout3.esm"), None);
    }
}
