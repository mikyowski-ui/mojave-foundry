//! Who is made by scripts: the bases `PlaceAtMe` and
//! `PlaceLeveledActorAtMe` name, where the call has a place on a built map
//! (contracts 14.163). Some of them stand nowhere in the world, and nothing
//! else would ask for their figure and their prototype.
//!
//! Read from the script texts. A call counts when its script can run and its
//! subject is found:
//!
//! - a reference by name that is on a built map;
//! - the running object, its link, or who activated it (also by a variable
//!   the same script sets to one), when the script's object stands on a
//!   built map or is made by a call that counts;
//! - anything else (a variable of another script) only for a base that
//!   stands somewhere built anyway: nothing says where the call would put it.
//!
//! A call on the player is left out: he has no place of his own.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::MirError;
use crate::model::Reference;
use crate::paths::FormKey;
use crate::reader::Records;

/// The words that make somebody or something.
const WORDS: [&str; 2] = ["placeatme", "placeleveledactoratme"];
/// `script_type` of a quest's script.
const QUEST_SCRIPT: i64 = 1;

/// One call: its subject in lower case (`None`: the running object) and the
/// editor id it makes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct MakeCall {
    on: Option<String>,
    what: String,
}

/// The words of a script line, lower case, without its comment.
fn words(line: &str) -> Vec<String> {
    let code = line.split(';').next().unwrap_or_default();
    code.split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | '"'))
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The making calls of a text, and what each variable is set to (the first
/// word after `to`).
fn read(text: &str) -> (Vec<MakeCall>, BTreeMap<String, BTreeSet<String>>) {
    let mut calls = Vec::new();
    let mut sets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in text.lines() {
        let words = words(line);
        if let [set, name, to, value, ..] = words.as_slice()
            && set == "set"
            && to == "to"
        {
            sets.entry(name.clone()).or_default().insert(value.clone());
        }
        for (i, word) in words.iter().enumerate() {
            let (on, call) = match word.rsplit_once('.') {
                Some((on, call)) => (Some(on.to_owned()), call),
                None => (None, word.as_str()),
            };
            if WORDS.contains(&call)
                && let Some(what) = words.get(i + 1)
            {
                let what = what.clone();
                calls.push(MakeCall { on, what });
            }
        }
    }
    (calls, sets)
}

/// Where a subject is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// At a reference on a built map.
    At(FormKey),
    /// Where the script's own object is.
    Own,
    Player,
    Unknown,
}

fn place_of(
    on: Option<&str>,
    sets: &BTreeMap<String, BTreeSet<String>>,
    named: &BTreeMap<String, FormKey>,
    depth: usize,
) -> Vec<Place> {
    let Some(on) = on else {
        return vec![Place::Own];
    };
    // `X.GetLinkedRef` is near X.
    let (on, link) = match on.rsplit_once('.') {
        Some((of, "getlinkedref")) => (of, true),
        _ => (on, false),
    };
    if !link
        && matches!(
            on,
            "getlinkedref" | "getactionref" | "getself" | "getparentref"
        )
    {
        return vec![Place::Own];
    }
    if on == "player" || on == "playerref" {
        return vec![Place::Player];
    }
    if let Some(form) = named.get(on) {
        return vec![Place::At(form.clone())];
    }
    match sets.get(on) {
        Some(values) if depth < 4 => values
            .iter()
            .filter(|v| *v != "0" && *v != on)
            .flat_map(|v| place_of(Some(v), sets, named, depth + 1))
            .collect(),
        _ => vec![Place::Unknown],
    }
}

/// The people and creatures scripts make on the maps `built` holds the
/// references of: by base, the references they are made at (sorted; those of
/// an own object are the object's).
///
/// # Errors
///
/// SQLite errors.
pub fn made_by_scripts(
    records: &Records,
    built: &[&Reference],
) -> Result<BTreeMap<FormKey, BTreeSet<FormKey>>, MirError> {
    let mut named: BTreeMap<String, FormKey> = BTreeMap::new();
    let mut standing: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    for r in built.iter().filter(|r| !r.flags.deleted) {
        if let Some(name) = &r.editor_id {
            named
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| r.form.clone());
        }
        let at = standing.entry(r.base.clone()).or_default();
        at.insert(r.form.clone());
    }
    // Where each script's objects are.
    let mut owners: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    for (base, at) in &standing {
        if let Some(script) = records.base_object(base)?.and_then(|b| b.script) {
            owners.entry(script).or_default().extend(at.iter().cloned());
        }
    }
    // The texts: their script (`None`: a result script), whether it runs
    // without an object, their calls and sets.
    let mut texts = Vec::new();
    for script in records.scripts()? {
        let Some(source) = script.source else {
            continue;
        };
        let free = script.script_type == Some(QUEST_SCRIPT);
        texts.push((Some(script.form), free, read(&source)));
    }
    for (_, _, source) in records.embedded_scripts()? {
        texts.push((None, true, read(&source)));
    }
    texts.retain(|(_, _, (calls, _))| !calls.is_empty());

    let mut out: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    let mut bases: BTreeMap<String, Vec<(FormKey, Option<FormKey>)>> = BTreeMap::new();
    // What is made can have a script that makes: until nothing is added.
    loop {
        let before: usize = out.values().map(|at| at.len() + 1).sum();
        for (script, free, (calls, sets)) in &texts {
            let own: Option<BTreeSet<FormKey>> =
                script.as_ref().and_then(|s| owners.get(s).cloned());
            for call in calls {
                let mut at: BTreeSet<FormKey> = BTreeSet::new();
                let mut unknown = false;
                for place in place_of(call.on.as_deref(), sets, &named, 0) {
                    match place {
                        Place::At(form) if *free || own.is_some() => {
                            at.insert(form);
                        }
                        Place::Own => at.extend(own.iter().flatten().cloned()),
                        Place::Unknown => unknown = true,
                        Place::At(_) | Place::Player => {}
                    }
                }
                if !bases.contains_key(&call.what) {
                    let mut found = Vec::new();
                    for form in records.find_editor_id(&call.what)? {
                        if let Some(base) = records.base_object(&form)? {
                            found.push((form, base.script));
                        }
                    }
                    bases.insert(call.what.clone(), found);
                }
                for (form, script) in &bases[&call.what] {
                    let mut at = at.clone();
                    if unknown && let Some(standing) = standing.get(form) {
                        at.extend(standing.iter().cloned());
                    }
                    if at.is_empty() {
                        continue;
                    }
                    if let Some(script) = script {
                        let owner = owners.entry(script.clone()).or_default();
                        owner.extend(at.iter().cloned());
                    }
                    out.entry(form.clone()).or_default().extend(at);
                }
            }
        }
        if out.values().map(|at| at.len() + 1).sum::<usize>() == before {
            break;
        }
    }
    let mut people = BTreeMap::new();
    for (form, at) in out {
        let kind = records.base_object(&form)?.map(|b| b.kind);
        if matches!(kind.as_deref(), Some("NPC_" | "CREA")) {
            people.insert(form, at);
        }
    }
    Ok(people)
}

/// The containers scripts make (contracts 14.185): the bases the same words
/// name, wherever the call is made, since a prototype needs no place.
///
/// # Errors
///
/// SQLite errors.
pub fn containers_by_scripts(records: &Records) -> Result<BTreeSet<FormKey>, MirError> {
    let scripts = records.scripts()?.into_iter().filter_map(|s| s.source);
    let embedded = records.embedded_scripts()?;
    let texts = scripts.chain(embedded.into_iter().map(|(_, _, source)| source));
    let made: BTreeSet<String> = texts
        .flat_map(|text| read(&text).0)
        .map(|call| call.what)
        .collect();
    let mut out = BTreeSet::new();
    for what in made {
        for form in records.find_editor_id(&what)? {
            let kind = records.base_object(&form)?.map(|b| b.kind);
            if kind.as_deref() == Some("CONT") {
                out.insert(form);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_gives_its_calls_and_their_places() {
        let (calls, sets) = read(
            "scn S\nref spot\nset spot to GetLinkedRef ; PlaceAtMe No\n\
             spot.PlaceAtMe Roach 2\nif x == 1\n\tDoorMarker.placeLeveledActorAtMe Ghoul\n\
             endif\nplayer.placeatme Dog 1\nset far to Quest.marker\nfar.PlaceAtMe Ant\n\
             set made to PlaceAtMe Guard 1\n",
        );
        let named: BTreeMap<String, FormKey> =
            [("doormarker".to_owned(), FormKey::new("a.esm", 7))]
                .into_iter()
                .collect();
        let found: Vec<(String, Vec<Place>)> = calls
            .iter()
            .map(|c| (c.what.clone(), place_of(c.on.as_deref(), &sets, &named, 0)))
            .collect();
        assert_eq!(
            found,
            [
                ("roach", Place::Own),
                ("ghoul", Place::At(FormKey::new("a.esm", 7))),
                ("dog", Place::Player),
                ("ant", Place::Unknown),
                ("guard", Place::Own),
            ]
            .map(|(what, place)| (what.to_owned(), vec![place]))
        );
    }
}
