//! Whom a bare `AddScriptPackage` sends somewhere (contracts 14.210).
//!
//! `X.AddScriptPackage p` says who is sent. Without a name in front it is
//! the one the script runs on: the actor whose object script it is, the
//! speaker of the line whose result it is, or who has the package whose
//! begin or end it is. The map stage reads the source texts for who goes to
//! which map, and it reads names. So each such call is written out once more
//! under its script, with the name of everybody it can be for: from there on
//! it is the named form.
//!
//! A person has a name when his reference has an editor id, or when he is
//! the only one placed of a base that has one. A line everybody can say, and
//! a script on forty nameless soldiers, name nobody here either.

use std::collections::{BTreeMap, BTreeSet};

use mir::{FormKey, GET_IS_ID, MirError, NamingFacts, PlacedPerson, Records};

/// A script: the record it is of or in, and where in that (empty for a
/// script record).
type Script = (FormKey, String);

/// The packages a script text adds without saying to whom, lowercase.
fn bare_calls(source: &str) -> BTreeSet<String> {
    let lines = source.lines().map(|l| l.split(';').next().unwrap_or(""));
    lines
        .filter_map(|line| {
            let mut words = line
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|w| !w.is_empty());
            let call = words.next()?;
            let package = words.next()?;
            (call.eq_ignore_ascii_case("addscriptpackage")
                && package
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .then(|| package.to_ascii_lowercase())
        })
        .collect()
}

/// The source texts' bare calls, with the names they are for.
#[derive(Debug, Default)]
pub(crate) struct OwnPackages {
    lines: BTreeMap<Script, BTreeSet<String>>,
}

impl OwnPackages {
    /// Reads who runs each script with a bare call.
    pub fn read(records: &Records) -> Result<Self, MirError> {
        let mut calls: BTreeMap<Script, BTreeSet<String>> = BTreeMap::new();
        for script in records.scripts()? {
            let bare = script.source.as_deref().map(bare_calls);
            if let Some(bare) = bare.filter(|b| !b.is_empty()) {
                calls.insert((script.form, String::new()), bare);
            }
        }
        for (owner, context, source) in records.embedded_scripts()? {
            let bare = bare_calls(&source);
            if !bare.is_empty() {
                calls.entry((owner, context)).or_default().extend(bare);
            }
        }
        if calls.is_empty() {
            return Ok(Self::default());
        }
        let facts = records.naming_facts()?;
        let mut asked: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
        for (owner, _) in calls.keys() {
            asked.insert(owner.clone(), asked_for(records, &facts, owner)?);
        }
        let mut packages: BTreeMap<String, FormKey> = BTreeMap::new();
        for row in records.packages()? {
            if let Some(name) = row.editor_id {
                let name = name.to_ascii_lowercase();
                packages.entry(name).or_insert(row.form);
            }
        }
        let people = records.placed_people()?;
        Ok(Self::of(&calls, &facts, &asked, &packages, &people))
    }

    /// The same from the facts: `asked`, the actors a line's conditions ask
    /// for; `packages` by editor id.
    fn of(
        calls: &BTreeMap<Script, BTreeSet<String>>,
        facts: &NamingFacts,
        asked: &BTreeMap<FormKey, BTreeSet<FormKey>>,
        packages: &BTreeMap<String, FormKey>,
        people: &[PlacedPerson],
    ) -> Self {
        let mut placed: BTreeMap<&FormKey, Vec<&PlacedPerson>> = BTreeMap::new();
        for person in people.iter().filter(|p| !p.deleted) {
            if let Some(base) = &person.base {
                placed.entry(base).or_default().push(person);
            }
        }
        let mut have: BTreeMap<&FormKey, BTreeSet<&FormKey>> = BTreeMap::new();
        for (actor, package) in &facts.actor_packages {
            have.entry(package).or_default().insert(actor);
        }
        // A package's own end may give the next one: until nothing changes.
        let mut runs: BTreeMap<&Script, BTreeSet<&FormKey>> = BTreeMap::new();
        loop {
            let mut changed = false;
            for (script, given) in calls {
                let owner = &script.0;
                let who: BTreeSet<&FormKey> = if script.1.is_empty() {
                    let of = facts.scripts.iter().filter(|(_, s)| *s == owner);
                    of.map(|(base, _)| base).collect()
                } else if let Some(speaker) = facts.info_speaker.get(owner) {
                    BTreeSet::from([speaker])
                } else if let Some(actors) = asked.get(owner).filter(|a| !a.is_empty()) {
                    actors.iter().collect()
                } else {
                    have.get(owner).cloned().unwrap_or_default()
                };
                for package in given.iter().filter_map(|name| packages.get(name)) {
                    let has = have.entry(package).or_default();
                    let before = has.len();
                    has.extend(who.iter().filter(|w| placed.contains_key(**w)));
                    changed |= has.len() > before;
                }
                runs.insert(script, who);
            }
            if !changed {
                break;
            }
        }
        let mut lines: BTreeMap<Script, BTreeSet<String>> = BTreeMap::new();
        for (script, who) in runs {
            let mut names: BTreeSet<&str> = BTreeSet::new();
            for of in who.iter().filter_map(|base| placed.get(*base)) {
                names.extend(of.iter().filter_map(|p| p.editor_id.as_deref()));
                if let [only] = of.as_slice()
                    && only.editor_id.is_none()
                {
                    names.extend(only.base_editor_id.as_deref());
                }
            }
            for package in &calls[script] {
                let written = names
                    .iter()
                    .map(|name| format!("{name}.AddScriptPackage {package}"));
                let of = lines.entry(script.clone()).or_default();
                of.extend(written);
            }
        }
        lines.retain(|_, l| !l.is_empty());
        Self { lines }
    }

    /// `source`, the text of the script `context` of `owner`, with its bare
    /// calls written out by name after it.
    pub fn written_out(&self, owner: &FormKey, context: &str, source: String) -> String {
        match self.lines.get(&(owner.clone(), context.to_owned())) {
            Some(lines) => lines.iter().fold(source, |text, line| text + "\n" + line),
            None => source,
        }
    }
}

/// The actors one of whom a line's own conditions ask the speaker to be.
fn asked_for(
    records: &Records,
    facts: &NamingFacts,
    owner: &FormKey,
) -> Result<BTreeSet<FormKey>, MirError> {
    if facts.kinds.get(owner).is_none_or(|kind| kind != "INFO") {
        return Ok(BTreeSet::new());
    }
    let rows = records.conditions(owner)?;
    let resolved = facts.conditions.iter().filter(|c| c.owner == *owner);
    Ok(resolved
        .zip(&rows)
        .filter(|(_, row)| {
            // What the speaker is, not whom he talks to or some reference.
            row.function == GET_IS_ID
                && row.run_on == 0
                && match row.comparison.as_str() {
                    "==" => row.value == Some(1.0),
                    "!=" => row.value == Some(0.0),
                    _ => false,
                }
        })
        .filter_map(|(c, _)| c.params[0].clone())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(id: u32) -> FormKey {
        FormKey::new("a.esm", id)
    }

    fn person(id: u32, name: Option<&str>, base: u32) -> PlacedPerson {
        PlacedPerson {
            form: form(id),
            editor_id: name.map(str::to_owned),
            base: Some(form(base)),
            base_sig: Some("NPC_".to_owned()),
            base_editor_id: Some(format!("Base{base}")),
            cell: None,
            worldspace: None,
            position: None,
            initially_disabled: false,
            deleted: false,
        }
    }

    #[test]
    fn only_a_call_without_a_name_is_bare() {
        let source = "; AddScriptPackage Not\nif x\n\taddscriptpackage  GoThere ; now\nendif\n\
                      KeithRef.AddScriptPackage Other\nRemoveScriptPackage GoThere";
        assert_eq!(bare_calls(source), BTreeSet::from(["gothere".to_owned()]));
    }

    #[test]
    fn a_bare_call_is_for_whom_the_script_runs_on() {
        let call = |owner, context: &str, package: &str| {
            let script = (form(owner), context.to_owned());
            (script, BTreeSet::from([package.to_owned()]))
        };
        // Line 1 asks for actor 10 or 11, line 2 for nobody, script 3 is on
        // actor 12, package 5's end is of whom line 1 gave it to.
        let calls = BTreeMap::from([
            call(1, "result end", "walk"),
            call(2, "result end", "walk"),
            call(3, "", "walk"),
            call(5, "on end", "back"),
        ]);
        let facts = NamingFacts {
            scripts: BTreeMap::from([(form(12), form(3))]),
            ..NamingFacts::default()
        };
        let asked = BTreeMap::from([(form(1), BTreeSet::from([form(10), form(11)]))]);
        let packages = BTreeMap::from([("walk".to_owned(), form(5)), ("back".to_owned(), form(6))]);
        let people = [
            person(20, Some("AnnRef"), 10),
            person(21, None, 11),
            // Two of one base: only the one with a name of his own.
            person(22, Some("GuardRef"), 12),
            person(23, None, 12),
        ];
        let own = OwnPackages::of(&calls, &facts, &asked, &packages, &people);
        let text = |owner, context: &str| own.written_out(&form(owner), context, "x".to_owned());
        assert_eq!(
            text(1, "result end"),
            "x\nAnnRef.AddScriptPackage walk\nBase11.AddScriptPackage walk"
        );
        assert_eq!(text(2, "result end"), "x");
        assert_eq!(text(3, ""), "x\nGuardRef.AddScriptPackage walk");
        assert_eq!(
            text(5, "on end"),
            "x\nAnnRef.AddScriptPackage back\nBase11.AddScriptPackage back\n\
             GuardRef.AddScriptPackage back"
        );
        assert_eq!(text(1, "result begin"), "x");
    }
}
