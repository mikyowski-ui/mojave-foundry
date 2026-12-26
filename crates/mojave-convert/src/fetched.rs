//! Which reference a script's `MoveTo` moves to which, by the source texts
//! alone: the map stage needs it before any script is compiled, for the
//! copies of the people no map of the layer holds (contracts 14.95).
//!
//! The mover and the target may be named, be the running object, be a `ref`
//! variable (of a script or a quest, `Quest.Var`), or a linked reference
//! (`X.GetLinkedRef`). What a variable can hold is everything any `set`
//! stores in it, followed through copies to a fixed point, as
//! `transpile::ref_flow` does on compiled scripts. What only the running
//! game knows (`GetActionRef`, something just created) is not followed.

use std::collections::{BTreeMap, BTreeSet};

/// The facts of the records the texts are read with. References and scripts
/// are form keys as text, editor ids lowercase.
#[derive(Debug, Default)]
pub(crate) struct Facts {
    /// Each text, the script record it is of (none for a result script), and
    /// what it is called in a report.
    pub texts: Vec<(Option<String>, String, String)>,
    /// The placed references, by editor id.
    pub by_name: BTreeMap<String, String>,
    /// The script of each quest, by the quest's editor id.
    pub quest_scripts: BTreeMap<String, String>,
    /// The script of each reference's base.
    pub script_of: BTreeMap<String, String>,
    /// Each reference's linked reference.
    pub linked: BTreeMap<String, String>,
}

/// A variable: the text it belongs to (a script's form, or the number of a
/// result script), and its name.
type Var = (String, String);

struct Reader<'f> {
    facts: &'f Facts,
    /// The references whose base runs a script, by script.
    running: BTreeMap<&'f str, BTreeSet<&'f str>>,
    held: BTreeMap<Var, BTreeSet<&'f str>>,
}

impl<'f> Reader<'f> {
    /// The variable `name` means in the text `own`.
    fn variable(&self, own: &str, name: &str) -> Var {
        let Some((owner, var)) = name.split_once('.') else {
            return (own.to_owned(), name.to_owned());
        };
        let script = self.facts.quest_scripts.get(owner).or_else(|| {
            let reference = self.facts.by_name.get(owner)?;
            self.facts.script_of.get(reference)
        });
        // An owner without a script holds nothing anywhere.
        let script = script.cloned().unwrap_or_else(|| format!("?{owner}"));
        (script, var.to_owned())
    }

    /// The references an expression of the text `own` can be.
    fn references(&self, own: &str, text: &str) -> BTreeSet<&'f str> {
        let text = text.trim();
        if let Some(of) = text.strip_suffix("getlinkedref") {
            let of = match of.strip_suffix('.') {
                Some(of) => self.references(own, of),
                None if of.is_empty() => self.own(own),
                None => return BTreeSet::new(),
            };
            return of
                .iter()
                .filter_map(|r| self.facts.linked.get(*r).map(String::as_str))
                .collect();
        }
        if text == "getself" || text == "self" {
            return self.own(own);
        }
        if let Some(r) = self.facts.by_name.get(text) {
            return BTreeSet::from([r.as_str()]);
        }
        self.held
            .get(&self.variable(own, text))
            .cloned()
            .unwrap_or_default()
    }

    /// The references a script runs on.
    fn own(&self, script: &str) -> BTreeSet<&'f str> {
        self.running.get(script).cloned().unwrap_or_default()
    }
}

/// The code of a source line, lowercase: no comment, brackets as blanks.
fn code(line: &str) -> String {
    let code = line.split(';').next().unwrap_or("");
    code.replace(['(', ')', ','], " ").to_ascii_lowercase()
}

/// The names before the dot of every `Name.variable` stored or read in a
/// `set`, less those of placed references: the quests to look up.
pub(crate) fn owners(facts: &Facts) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in facts.texts.iter().flat_map(|(_, text, _)| text.lines()) {
        let line = code(line);
        let words: Vec<&str> = line.split_ascii_whitespace().collect();
        let names = match words[..] {
            ["set", var, "to", value] => [var, value],
            _ => continue,
        };
        for (owner, _) in names.iter().filter_map(|n| n.split_once('.')) {
            if !facts.by_name.contains_key(owner) {
                out.insert(owner.to_owned());
            }
        }
    }
    out
}

/// What the texts do with references.
#[derive(Debug, Default)]
pub(crate) struct Done {
    /// Every pair (moved, target) a `MoveTo` can mean, and the texts that
    /// make the move.
    pub moves: BTreeMap<(String, String), BTreeSet<String>>,
    /// Who is moved to the player, or to what a variable holds: a place only
    /// the running game knows.
    pub anywhere: BTreeSet<String>,
    /// Everything an `Enable` can mean.
    pub enabled: BTreeSet<String>,
}

/// The subject of the call `verb` a word makes, the running object when it
/// names none; `None` for any other word.
fn subject<'w>(word: &'w str, verb: &str) -> Option<&'w str> {
    match word.strip_suffix(verb)? {
        "" => Some("getself"),
        subject => subject.strip_suffix('.'),
    }
}

/// Reads the moves and switches of the texts.
pub(crate) fn read(facts: &Facts) -> Done {
    let mut running: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (reference, script) in &facts.script_of {
        running.entry(script).or_default().insert(reference);
    }
    let mut sets: Vec<(String, String, String)> = Vec::new();
    let mut calls: Vec<(String, String, String, &str)> = Vec::new();
    let mut switches: Vec<(String, String)> = Vec::new();
    for (n, (script, text, label)) in facts.texts.iter().enumerate() {
        let own = script.clone().unwrap_or_else(|| format!("result {n}"));
        for line in text.lines() {
            let line = code(line);
            let words: Vec<&str> = line.split_ascii_whitespace().collect();
            if let ["set", var, "to", value] = words[..] {
                sets.push((own.clone(), var.to_owned(), value.to_owned()));
            }
            for pair in words.windows(2) {
                if let Some(mover) = subject(pair[0], "moveto") {
                    calls.push((own.clone(), mover.to_owned(), pair[1].to_owned(), label));
                }
            }
            for who in words.iter().filter_map(|w| subject(w, "enable")) {
                switches.push((own.clone(), who.to_owned()));
            }
        }
    }
    let mut reader = Reader {
        facts,
        running,
        held: BTreeMap::new(),
    };
    loop {
        let mut more = false;
        for (own, var, value) in &sets {
            let values = reader.references(own, value);
            let held = reader.held.entry(reader.variable(own, var)).or_default();
            let before = held.len();
            held.extend(values);
            more |= held.len() > before;
        }
        if !more {
            break;
        }
    }
    let mut out = Done::default();
    for (own, mover, target, label) in &calls {
        let fixed = target == "getself"
            || target == "self"
            || target.ends_with("getlinkedref")
            || facts.by_name.contains_key(target);
        let targets = if fixed {
            reader.references(own, target)
        } else {
            BTreeSet::new()
        };
        for moved in reader.references(own, mover) {
            if targets.is_empty() {
                out.anywhere.insert(moved.to_owned());
            }
            for target in &targets {
                out.moves
                    .entry((moved.to_owned(), (*target).to_owned()))
                    .or_default()
                    .insert((*label).to_owned());
            }
        }
    }
    for (own, who) in &switches {
        let who = reader.references(own, who);
        out.enabled.extend(who.into_iter().map(str::to_owned));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(texts: &[(Option<&str>, &str)]) -> Facts {
        let map = |rows: &[(&str, &str)]| {
            rows.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        Facts {
            texts: texts
                .iter()
                .map(|(script, text)| {
                    let script = script.map(str::to_owned);
                    (script, (*text).to_owned(), "a text".to_owned())
                })
                .collect(),
            by_name: map(&[
                ("rat01ref", "r:rat1"),
                ("rat02ref", "r:rat2"),
                ("pitmark", "r:pit"),
                ("sidemark", "r:side"),
                ("boxref", "r:box"),
            ]),
            quest_scripts: map(&[("fights", "s:fights")]),
            script_of: map(&[("r:rat1", "s:rat"), ("r:rat2", "s:rat"), ("r:box", "s:box")]),
            linked: map(&[("r:box", "r:side")]),
        }
    }

    fn pairs(texts: &[(Option<&str>, &str)]) -> Vec<(String, String)> {
        read(&facts(texts)).moves.into_keys().collect()
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_owned(), b.to_owned())
    }

    #[test]
    fn a_named_move_is_read_and_a_comment_is_not() {
        let text = "begin gamemode\r\n\tRat01REF.MoveTo PitMark ; Rat02REF.MoveTo PitMark\r\n\
                    ;Rat02REF.MoveTo SideMark\r\nif (x == 1) Rat02REF.moveto(SideMark, 0, 5)\r\nend";
        assert_eq!(
            pairs(&[(None, text)]),
            [pair("r:rat1", "r:pit"), pair("r:rat2", "r:side")]
        );
    }

    #[test]
    fn a_variable_holds_what_any_script_stores_in_it() {
        let choice = "set Fights.First to Rat01REF";
        let other = "Set Fights.First to Rat02REF";
        let mover = "ref Fighter\nSet Fighter to Fights.First\nFighter.MoveTo PitMark";
        assert_eq!(
            pairs(&[(None, choice), (None, other), (Some("s:door"), mover)]),
            [pair("r:rat1", "r:pit"), pair("r:rat2", "r:pit")]
        );
        // Another script's variable of the same name is another variable.
        assert!(pairs(&[(None, choice), (Some("s:x"), "First.MoveTo PitMark")]).is_empty());
    }

    #[test]
    fn a_place_only_the_game_knows_is_no_place() {
        let text = "Set Spot to GetLinkedRef\nRat01REF.MoveTo Spot\nRat02REF.MoveTo player 90 0";
        let done = read(&facts(&[(Some("s:box"), text)]));
        assert!(done.moves.is_empty(), "{done:?}");
        let who: Vec<&str> = done.anywhere.iter().map(String::as_str).collect();
        assert_eq!(who, ["r:rat1", "r:rat2"]);
    }

    #[test]
    fn a_box_moves_people_to_what_it_is_linked_to() {
        let text = "Rat01REF.MoveTo GetLinkedRef";
        assert_eq!(pairs(&[(Some("s:box"), text)]), [pair("r:rat1", "r:side")]);
        let text = "Rat01REF.MoveTo BoxREF.GetLinkedRef";
        assert_eq!(pairs(&[(None, text)]), [pair("r:rat1", "r:side")]);
    }

    #[test]
    fn the_running_object_is_whoever_runs_the_script() {
        assert_eq!(
            pairs(&[(Some("s:rat"), "MoveTo PitMark")]),
            [pair("r:rat1", "r:pit"), pair("r:rat2", "r:pit")]
        );
    }

    #[test]
    fn the_player_and_the_unknown_are_no_places() {
        let text = "Rat01REF.MoveTo Player\nset Who to GetActionRef\nWho.MoveTo PitMark\n\
                    Rat02REF.MoveTo Nowhere.Mark";
        assert!(pairs(&[(None, text)]).is_empty());
    }

    #[test]
    fn who_is_switched_on_is_read_like_who_is_moved() {
        let texts = [
            (Some("s:door"), "ref Who\nset Who to Rat01REF\nWho.Enable 0"),
            (Some("s:rat"), "Disable\n; Enable"),
        ];
        let enabled = read(&facts(&texts)).enabled;
        assert_eq!(enabled.into_iter().collect::<Vec<_>>(), ["r:rat1"]);
        let enabled = read(&facts(&[(Some("s:rat"), "Enable")])).enabled;
        assert_eq!(enabled.len(), 2);
    }
}
