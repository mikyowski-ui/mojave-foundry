//! Form-list and leveled-list additions made by script at game start,
//! applied to the lists when the build reads them.
//!
//! A DLC (and the base game) adds to existing lists by script, not by
//! record: `AddFormToFormList <list> <form>` and
//! `AddItemToLeveledList <list> <item> <level> [<count> [<health>]]`. Only a call
//! that provably runs once when a new game starts is applied:
//!
//! - it is in the script of a quest flagged start-game-enabled (`DATA`
//!   flag `0x01`);
//! - it is in a `Begin GameMode` block, before any `Return` of that block;
//! - it is unconditional, or its only enclosing `if` is the first branch
//!   of `if <var> == 0` on a variable the script declares and has not set
//!   before that `if` (a do-once guard: a quest variable starts at 0);
//! - its operands are editor ids naming one form each, the list a form
//!   list (`AddFormToFormList`) or a leveled list (`AddItemToLeveledList`),
//!   level and optional count written as whole numbers, and optional health
//!   percentage as a finite non-negative number.
//!
//! Every other call is a fallback: it is listed by [`startup_calls`] with
//! the reason, and the list is left as its records give it.
//!
//! Decisions (clean-room defaults, Team B): the quests run in load order
//! (the plugin that owns the quest, then its form id), each script's calls
//! in line order. A form list gains the form at its front (index 0); a
//! form already in the list is not added twice. A leveled list gains the
//! entry after the last entry of the same or a lower level, so the entries
//! stay ordered by level; a missing count is 1.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::SimSource;
use crate::ir::FormKey;

/// The function a call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum StartupKind {
    /// `AddFormToFormList`.
    FormList,
    /// `AddItemToLeveledList`.
    LeveledList,
}

/// One script call that adds to a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupCall {
    /// The script.
    pub script: FormKey,
    /// The start-game-enabled quest that runs it, if any.
    pub quest: Option<FormKey>,
    /// The line, from 1.
    pub line: usize,
    /// Which function.
    pub kind: StartupKind,
    /// The statement, as written (its comment removed).
    pub text: String,
    /// `None` when applied; otherwise why it is a fallback.
    pub fallback: Option<String>,
}

/// Classifies every `AddFormToFormList` and `AddItemToLeveledList` call of
/// `source`'s scripts (module notes), in application order: the calls of
/// start-game-enabled quests first, then every other script's by form,
/// then those of quest stage and dialogue result scripts (fallbacks).
/// `source` is not changed.
pub fn startup_calls(source: &SimSource) -> Vec<StartupCall> {
    let names = editor_ids(source);
    let load_index = |form: &FormKey| {
        let plugin = form.as_str().rsplit_once(':').map_or("", |(p, _)| p);
        source
            .plugins
            .iter()
            .position(|p| p == plugin)
            .unwrap_or(usize::MAX)
    };
    let mut quests: Vec<(&FormKey, &FormKey)> = source
        .quests
        .iter()
        .filter(|(_, q)| q.flags & 0x01 != 0)
        .filter_map(|(form, q)| Some((form, q.script.as_ref()?)))
        .collect();
    quests.sort_by_key(|(form, _)| (load_index(form), (*form).clone()));
    let mut out = Vec::new();
    let mut seen: BTreeSet<&FormKey> = BTreeSet::new();
    for (quest, script) in quests {
        if !seen.insert(script) {
            continue;
        }
        if let Some(s) = source.scripts.get(script) {
            out.extend(scan(source, &names, script, Ok(quest), &s.body.source));
        }
    }
    for (form, s) in &source.scripts {
        if !seen.contains(form) {
            let outside = Err("not in a start-game-enabled quest's script");
            out.extend(scan(source, &names, form, outside, &s.body.source));
        }
    }
    // Result scripts run when their stage is set or their line is said,
    // never provably at game start.
    for (form, quest) in &source.quests {
        for stage in &quest.stages {
            for body in stage.entries.iter().filter_map(|e| e.script.as_ref()) {
                let outside = Err("in a quest stage's result script");
                out.extend(scan(source, &names, form, outside, &body.source));
            }
        }
    }
    for (form, info) in &source.infos {
        for body in info.begin.iter().chain(&info.end) {
            let outside = Err("in a dialogue result script");
            out.extend(scan(source, &names, form, outside, &body.source));
        }
    }
    out
}

/// Applies the provable calls of [`startup_calls`] to `source`'s form lists
/// and leveled lists and returns every call, applied or not.
pub fn apply_startup_calls(source: &mut SimSource) -> Vec<StartupCall> {
    let calls = startup_calls(source);
    let names = editor_ids(source);
    for call in calls.iter().filter(|c| c.fallback.is_none()) {
        let words = words(&call.text);
        let form = |i: usize| one_form(&names, words.get(i).copied()?).cloned();
        match call.kind {
            StartupKind::FormList => {
                let (Some(list), Some(member)) = (form(1), form(2)) else {
                    continue;
                };
                if let Some(members) = source.form_lists.get_mut(&list)
                    && !members.contains(&member)
                {
                    members.insert(0, member);
                }
            }
            StartupKind::LeveledList => {
                let (Some(list), Some(item)) = (form(1), form(2)) else {
                    continue;
                };
                let Some(level) = words.get(3).and_then(|w| w.parse::<i16>().ok()) else {
                    continue;
                };
                let count = words
                    .get(4)
                    .and_then(|w| w.parse::<i16>().ok())
                    .unwrap_or(1);
                let target = match source.leveled.get_mut(&list) {
                    Some(l) => Some(l),
                    None => source.leveled_actors.get_mut(&list),
                };
                if let Some(target) = target {
                    let at = target
                        .entries
                        .iter()
                        .rposition(|(l, _, _)| *l <= level)
                        .map_or(0, |i| i + 1);
                    target.entries.insert(at, (level, item.clone(), count));
                    source.startup_leveled_applied.insert((list, item));
                }
            }
        }
    }
    calls
}

/// Every editor id of the plugin list, lowercase, with the forms that
/// carry it.
fn editor_ids(source: &SimSource) -> BTreeMap<String, Vec<FormKey>> {
    let mut names: BTreeMap<String, Vec<FormKey>> = BTreeMap::new();
    for n in &source.names {
        let forms = names.entry(n.editor_id.to_ascii_lowercase()).or_default();
        if !forms.contains(&n.form) {
            forms.push(n.form.clone());
        }
    }
    names
}

fn one_form<'a>(names: &'a BTreeMap<String, Vec<FormKey>>, word: &str) -> Option<&'a FormKey> {
    match names.get(&word.to_ascii_lowercase())?.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

/// A statement's words: split at blanks and commas, parentheses dropped.
fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
        .filter(|w| !w.is_empty())
        .collect()
}

/// An `if` being read.
struct Frame {
    /// The first branch of a do-once guard.
    guard: bool,
}

fn scan(
    source: &SimSource,
    names: &BTreeMap<String, Vec<FormKey>>,
    script: &FormKey,
    quest: Result<&FormKey, &str>,
    text: &str,
) -> Vec<StartupCall> {
    let mut out = Vec::new();
    let mut declared: Vec<String> = Vec::new();
    let mut set: Vec<String> = Vec::new();
    // The block being read: whether it is GameMode, and whether a Return
    // has been seen in it.
    let mut block: Option<(bool, bool)> = None;
    let mut frames: Vec<Frame> = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let line = raw.split(';').next().unwrap_or("").trim();
        let w = words(line);
        let Some(first) = w.first().map(|f| f.to_ascii_lowercase()) else {
            continue;
        };
        match first.as_str() {
            "short" | "int" | "long" | "float" | "ref" | "reference" => {
                if let Some(name) = w.get(1) {
                    declared.push(name.to_ascii_lowercase());
                }
                continue;
            }
            "begin" => {
                let game_mode = w.get(1).is_some_and(|b| b.eq_ignore_ascii_case("gamemode"));
                block = Some((game_mode, false));
                frames.clear();
                continue;
            }
            "end" => {
                block = None;
                frames.clear();
                continue;
            }
            "if" => {
                let guard = frames.is_empty()
                    && matches!(w.as_slice(), [_, var, "==", "0"]
                        if declared.contains(&var.to_ascii_lowercase())
                            && !set.contains(&var.to_ascii_lowercase()));
                frames.push(Frame { guard });
                continue;
            }
            "elseif" | "else" => {
                if let Some(frame) = frames.last_mut() {
                    frame.guard = false;
                }
                continue;
            }
            "endif" => {
                frames.pop();
                continue;
            }
            "return" => {
                if let Some(b) = block.as_mut() {
                    b.1 = true;
                }
                continue;
            }
            "set" => {
                if let Some(var) = w.get(1) {
                    set.push(var.to_ascii_lowercase());
                }
                continue;
            }
            _ => {}
        }
        let kind = if first.ends_with("addformtoformlist") {
            StartupKind::FormList
        } else if first.ends_with("additemtoleveledlist") {
            StartupKind::LeveledList
        } else {
            continue;
        };
        let fallback = if let Err(outside) = quest {
            Some(outside.to_owned())
        } else if first.contains('.') {
            Some("called on a reference".to_owned())
        } else {
            match block {
                None => Some("outside a block".to_owned()),
                Some((false, _)) => Some("not in a GameMode block".to_owned()),
                Some((true, true)) => Some("after a Return".to_owned()),
                Some((true, false)) => match frames.as_slice() {
                    [] => None,
                    [f] if f.guard => None,
                    _ => Some("conditional".to_owned()),
                },
            }
        }
        .or_else(|| operands(source, names, kind, &w));
        out.push(StartupCall {
            script: script.clone(),
            quest: quest.ok().cloned(),
            line: number + 1,
            kind,
            text: line.to_owned(),
            fallback,
        });
    }
    out
}

/// Why the operands cannot be applied, if they cannot.
fn operands(
    source: &SimSource,
    names: &BTreeMap<String, Vec<FormKey>>,
    kind: StartupKind,
    w: &[&str],
) -> Option<String> {
    let form = |i: usize| -> Result<&FormKey, String> {
        let word = w.get(i).ok_or_else(|| "an operand is missing".to_owned())?;
        one_form(names, word).ok_or_else(|| format!("{word} is not one form's editor id"))
    };
    let check = || -> Result<(), String> {
        let list = form(1)?;
        form(2)?;
        match kind {
            StartupKind::FormList => {
                if w.len() != 3 {
                    return Err("not two operands".to_owned());
                }
                if !source.form_lists.contains_key(list) {
                    return Err(format!("{} is not a form list", w[1]));
                }
            }
            StartupKind::LeveledList => {
                if !(4..=6).contains(&w.len()) {
                    return Err("not three to five operands".to_owned());
                }
                if w[3].parse::<i16>().is_err()
                    || w.get(4).is_some_and(|n| n.parse::<i16>().is_err())
                {
                    return Err("a level or count is not a whole number".to_owned());
                }
                if let Some(health) = w.get(5) {
                    let ok = health
                        .parse::<f64>()
                        .is_ok_and(|h| h.is_finite() && h >= 0.0);
                    if !ok {
                        return Err("health is not a finite non-negative number".to_owned());
                    }
                }
                if !source.leveled.contains_key(list) && !source.leveled_actors.contains_key(list) {
                    return Err(format!("{} is not a leveled list", w[1]));
                }
            }
        }
        Ok(())
    };
    check().err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{SourceBody, SourceLeveled, SourceName, SourceQuest, SourceScript};

    fn key(local: u32) -> FormKey {
        FormKey::new("addon.esm", local)
    }

    fn base(local: u32) -> FormKey {
        FormKey::new("base.esm", local)
    }

    fn name(source: &mut SimSource, form: FormKey, sig: &str, editor_id: &str) {
        source.names.push(SourceName {
            form,
            sig: sig.to_owned(),
            editor_id: editor_id.to_owned(),
        });
    }

    fn script(source: &mut SimSource, form: FormKey, text: &str) {
        source.scripts.insert(
            form,
            SourceScript {
                editor_id: None,
                script_type: 1,
                body: SourceBody {
                    source: text.to_owned(),
                    vars: Vec::new(),
                    references: Vec::new(),
                },
            },
        );
    }

    fn quest(source: &mut SimSource, form: FormKey, script: FormKey, flags: u8) {
        source.quests.insert(
            form,
            SourceQuest {
                editor_id: None,
                name: None,
                script: Some(script),
                flags,
                priority: 0,
                delay: None,
                stages: Vec::new(),
                objectives: Vec::new(),
                conditions: Vec::new(),
            },
        );
    }

    /// A base form list and leveled list, items, and an add-on whose
    /// start-game quest adds to both.
    fn source() -> SimSource {
        let mut s = SimSource {
            plugins: vec!["base.esm".to_owned(), "addon.esm".to_owned()],
            ..SimSource::default()
        };
        name(&mut s, base(0x10), "FLST", "BaseGuns");
        name(&mut s, base(0x11), "WEAP", "BasePistol");
        name(&mut s, base(0x12), "LVLI", "BaseLoot");
        name(&mut s, key(0x20), "WEAP", "AddOnRifle");
        name(&mut s, key(0x21), "WEAP", "AddOnCarbine");
        name(&mut s, key(0x22), "MISC", "AddOnCoin");
        name(&mut s, key(0x23), "MISC", "AddOnGem");
        name(&mut s, key(0x24), "WEAP", "AddOnLance");
        s.form_lists.insert(base(0x10), vec![base(0x11)]);
        s.leveled.insert(
            base(0x12),
            SourceLeveled {
                chance_none: 0,
                flags: 0,
                entries: vec![(1, base(0x11), 1), (10, base(0x11), 2)],
            },
        );
        script(
            &mut s,
            key(0x30),
            "scn AddOnStart\n\
             short doOnce\n\
             short later\n\
             begin GameMode\n\
             \x20 AddFormToFormList BaseGuns, AddOnRifle ; unconditional\n\
             \x20 if doOnce == 0\n\
             \x20   AddFormToFormList BaseGuns AddOnCarbine\n\
             \x20   AddItemToLeveledList BaseLoot AddOnCoin 5 3\n\
             \x20   set doOnce to 1\n\
             \x20 else\n\
             \x20   AddFormToFormList BaseGuns AddOnLance\n\
             \x20 endif\n\
             \x20 if GetStage BaseQuest >= 10\n\
             \x20   AddItemToLeveledList BaseLoot AddOnGem 1\n\
             \x20 endif\n\
             \x20 if doOnce == 0\n\
             \x20   AddFormToFormList BaseGuns AddOnLance\n\
             \x20 endif\n\
             \x20 AddFormToFormList BaseGuns NoSuchForm\n\
             \x20 Return\n\
             \x20 AddFormToFormList BaseGuns AddOnLance\n\
             end\n",
        );
        quest(&mut s, key(0x40), key(0x30), 0x01);
        // Not start-game-enabled.
        script(
            &mut s,
            key(0x31),
            "scn AddOnLater\nbegin GameMode\n  AddFormToFormList BaseGuns AddOnLance\nend\n",
        );
        quest(&mut s, key(0x41), key(0x31), 0x00);
        s
    }

    #[test]
    fn only_the_calls_that_run_at_game_start_are_applied() {
        let mut s = source();
        let calls = apply_startup_calls(&mut s);
        let summary: Vec<(usize, Option<&str>)> = calls
            .iter()
            .map(|c| (c.line, c.fallback.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (5, None),
                (7, None),
                (8, None),
                (11, Some("conditional")),
                (14, Some("conditional")),
                // The guard's variable was set before this `if`.
                (17, Some("conditional")),
                (19, Some("NoSuchForm is not one form's editor id")),
                (21, Some("after a Return")),
                (3, Some("not in a start-game-enabled quest's script")),
            ]
        );
        assert_eq!(calls[0].quest, Some(key(0x40)));
        // Each addition at the front, in line order.
        assert_eq!(
            s.form_lists[&base(0x10)],
            [key(0x21), key(0x20), base(0x11)]
        );
        // The entry after the last of a lower level.
        assert_eq!(
            s.leveled[&base(0x12)].entries,
            [(1, base(0x11), 1), (5, key(0x22), 3), (10, base(0x11), 2)]
        );
    }

    #[test]
    fn no_call_leaves_the_lists_as_they_are() {
        let mut s = source();
        s.scripts.clear();
        let before = s.clone();
        assert!(apply_startup_calls(&mut s).is_empty());
        assert_eq!(s, before);
    }

    #[test]
    fn five_operand_add_item_to_leveled_list_with_float_health_is_applied() {
        let mut s = source();
        s.scripts.clear();
        script(
            &mut s,
            key(0x30),
            "scn AddOnFiveArg\n\
             short done\n\
             begin GameMode\n\
             \x20 if done == 0\n\
             \x20   AddItemToLeveledList BaseLoot AddOnCoin 1 4 .25\n\
             \x20   AddItemToLeveledList BaseLoot AddOnGem 5 2 100\n\
             \x20   AddItemToLeveledList BaseLoot AddOnGem 5 2 -1\n\
             \x20   set done to 1\n\
             \x20 endif\n\
             end\n",
        );
        let calls = apply_startup_calls(&mut s);
        let summary: Vec<(usize, Option<&str>)> = calls
            .iter()
            .map(|c| (c.line, c.fallback.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (5, None),
                (6, None),
                (7, Some("health is not a finite non-negative number")),
            ]
        );
        assert_eq!(
            s.leveled[&base(0x12)].entries,
            [
                (1, base(0x11), 1),
                (1, key(0x22), 4),
                (5, key(0x23), 2),
                (10, base(0x11), 2),
            ]
        );
    }

    /// A probe on a real MIR (not run by default): `MF_STARTUP_MIR=<mir dir>
    /// cargo test -p transpile --lib startup_calls_of_a_real_mir -- --ignored
    /// --nocapture` prints each call's script, line and fallback.
    #[test]
    #[ignore = "reads a local MIR named by MF_STARTUP_MIR"]
    fn startup_calls_of_a_real_mir() {
        let Some(dir) = std::env::var_os("MF_STARTUP_MIR") else {
            return;
        };
        let mir = mir::Mir::open(std::path::Path::new(&dir)).expect("open the MIR");
        let source = crate::source::load(&mir, &crate::ir::SimSlice::default()).expect("load");
        let calls = startup_calls(&source);
        let mut by_reason: BTreeMap<(String, &str), usize> = BTreeMap::new();
        for c in &calls {
            let plugin = c.script.as_str().rsplit_once(':').map_or("", |(p, _)| p);
            let reason = c.fallback.as_deref().unwrap_or("applied");
            let reason = reason.split_once(" is not ").map_or(reason, |(_, r)| r);
            *by_reason.entry((plugin.to_owned(), reason)).or_default() += 1;
            println!(
                "{}\t{}\t{:?}\t{}\t{}",
                c.script,
                c.line,
                c.kind,
                c.fallback.as_deref().unwrap_or("applied"),
                c.text
            );
        }
        for ((plugin, reason), n) in by_reason {
            println!("summary\t{plugin}\t{reason}\t{n}");
        }
    }
}
