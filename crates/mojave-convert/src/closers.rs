//! The things of a map that can close a way (contracts 14.82): what the map
//! stage hands the builder as [`map_builder::BuildOptions::closers`]. Which of
//! them closes one is the builder's to find out, by their shape.
//!
//! A thing is one when it has a solid body (a mesh with a collision object of
//! a layer that stops a walker) and
//!
//! - it can be **taken away or put there**: it is in an enable group that a
//!   script switches, or a script switches the thing itself; or
//! - it **opens** by itself ([`opens`]): an activator whose mesh has the two
//!   animations activators open and close with. One that scripts call
//!   `X.PlayGroup` on by name moves by that alone (`played`) and opens when
//!   some script plays it forward; one that plays its own (a plant, a lamp, a
//!   force field) is no gate.
//!
//! Doors are none of them: the engine has its own. Neither are people and
//! items, nor what opens but is narrower than a door leaf ([`LEAF`]: a
//! switch on a wall).

use std::collections::{BTreeMap, BTreeSet};

use map_builder::closers::Closer;
use mir::Mir;

use crate::ConvertError;
use crate::map::stage;
use crate::placements::Member;

/// The base record kind that opens and closes when it is activated.
const ACTIVATOR: &str = "ACTI";

/// The collision layers of bodies that stay where they are and stop a
/// walker (static, animated static, transparent, tree, props, terrain,
/// ground, transparent small, invisible wall, transparent small animated).
const SOLID_LAYERS: [u8; 10] = [1, 2, 3, 9, 10, 13, 17, 26, 27, 28];

/// The least width (source units) of a thing that opens and closes a way:
/// that of a narrow door leaf.
const LEAF: f32 = 96.0;

/// Whether a mesh of these skipped blocks has the two animations of a thing
/// that opens and closes. The extracted data keeps how many sequences a mesh
/// has, not their names: a trap has one, a pod with a sitter three.
fn two_sequences(skipped_blocks: &BTreeMap<String, u32>) -> bool {
    skipped_blocks.get("NiControllerSequence") == Some(&2)
}

/// Whether `reference` opens and closes when it is activated.
fn opens(reference: &mir::Reference, mesh: &nif::StaticMesh) -> bool {
    reference.base_kind.as_deref() == Some(ACTIVATOR) && two_sequences(&mesh.skipped_blocks)
}

/// The longer side of a body seen from above.
fn width(body: &[[[f32; 3]; 3]]) -> f32 {
    let side = |k: usize| {
        let at = || body.iter().flatten().map(|v| v[k]);
        at().fold(f32::NEG_INFINITY, f32::max) - at().fold(f32::INFINITY, f32::min)
    };
    side(0).max(side(1))
}

/// Whether the mesh has a body that stops a walker.
fn solid(mesh: &nif::StaticMesh) -> bool {
    mesh.collision
        .as_ref()
        .is_some_and(|c| c.layer.is_some_and(|l| SOLID_LAYERS.contains(&l)))
}

/// What the calls that take a thing away or put it there (`Enable`,
/// `Disable`, `MarkForDelete`) of one script source are made on, lowercase;
/// empty for a call on the script's own object. A comment (from `;`) holds
/// none.
fn switches(source: &str) -> Vec<String> {
    source
        .lines()
        .flat_map(|line| {
            let code = line.split(';').next().unwrap_or("").to_ascii_lowercase();
            code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                .filter_map(|word| {
                    let (on, call) = word.rsplit_once('.').unwrap_or(("", word));
                    matches!(call, "enable" | "disable" | "markfordelete").then(|| on.to_owned())
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The animations the scripts play (`PlayGroup`) of one source: what the call
/// is made on, lowercase and empty for the script's own object, and whether
/// the group is the one that opens.
fn plays(source: &str) -> Vec<(String, bool)> {
    source
        .lines()
        .flat_map(|line| {
            let code = line.split(';').next().unwrap_or("").to_ascii_lowercase();
            let words: Vec<&str> = code
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                .filter(|word| !word.is_empty())
                .collect();
            words
                .iter()
                .enumerate()
                .filter_map(|(i, word)| {
                    let (on, call) = word.rsplit_once('.').unwrap_or(("", word));
                    let group = words.get(i + 1).copied().unwrap_or("");
                    (call == "playgroup")
                        .then(|| (on.to_owned(), matches!(group, "forward" | "open")))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What the scripts of a world play the animations of by name, and whether
/// one of them opens it.
fn played(records: &mir::Records) -> Result<BTreeMap<String, bool>, mir::MirError> {
    let mut out = BTreeMap::new();
    let mut take = |source: &str| {
        for (on, opens) in plays(source) {
            *out.entry(on).or_insert(false) |= opens;
        }
    };
    for script in records.scripts()? {
        take(script.source.as_deref().unwrap_or(""));
    }
    for (_, _, source) in records.embedded_scripts()? {
        take(&source);
    }
    out.remove("");
    Ok(out)
}

/// The references of `references` a script switches: by name, by their own
/// script, or as the linked reference of one whose script switches something
/// it holds in a variable.
fn switched(mir: &Mir, references: &[mir::Reference]) -> Result<BTreeSet<String>, ConvertError> {
    let named = crate::cache::records_memo(mir, "enable_switches", |records| {
        let mut names = BTreeSet::new();
        for script in records.scripts()? {
            names.extend(switches(script.source.as_deref().unwrap_or("")));
        }
        for (_, _, source) in records.embedded_scripts()? {
            names.extend(switches(&source));
        }
        Ok(names)
    })
    .map_err(stage)?;
    let records = mir.records().map_err(stage)?;
    let mut own: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = BTreeSet::new();
    for r in references {
        let calls = own.entry(r.base.to_string()).or_insert_with(|| {
            records
                .base_object(&r.base)
                .ok()
                .flatten()
                .and_then(|o| o.script)
                .and_then(|s| records.script_source(&s).ok().flatten())
                .map(|source| switches(&source))
                .unwrap_or_default()
        });
        let by_name = r
            .editor_id
            .as_ref()
            .is_some_and(|e| named.contains(&e.to_ascii_lowercase()));
        if by_name || calls.iter().any(String::is_empty) {
            out.insert(r.form.to_string());
        }
        if let Some(linked) = &r.linked_ref
            && calls.iter().any(|on| !on.is_empty())
        {
            out.insert(linked.to_string());
        }
    }
    Ok(out)
}

/// The triangles of a mesh where a reference places it.
fn placed_body(r: &mir::Reference, mesh: &nif::StaticMesh) -> Vec<[[f32; 3]; 3]> {
    let matrix = r.transform.matrix();
    let place =
        |p: [f32; 3]| matrix.map(|row| row[0] * p[0] + row[1] * p[1] + row[2] * p[2] + row[3]);
    let mut body = Vec::new();
    for primitive in mesh.primitives.iter().filter(|p| p.is_well_formed()) {
        for corners in primitive.indices.as_chunks::<3>().0 {
            let corners = corners.map(|i| place(primitive.positions[i as usize]));
            if corners.iter().flatten().all(|v| v.is_finite()) {
                body.push(corners);
            }
        }
    }
    body
}

/// The locked doors of `references` that lead to no other place, with their
/// placed bodies: such a door shuts the way it stands on.
pub(crate) fn locked_doors(
    mir: &Mir,
    references: &[mir::Reference],
) -> BTreeMap<String, Vec<[[f32; 3]; 3]>> {
    references
        .iter()
        .filter(|r| {
            r.base_kind.as_deref() == Some("DOOR")
                && r.lock.is_some()
                && r.teleport.is_none()
                && !r.flags.deleted
                && !r.flags.initially_disabled
                && r.transform.is_finite()
        })
        .filter_map(|r| {
            let mesh = mir.mesh(r.mesh.as_deref()?).ok()?;
            Some((r.form.to_string(), placed_body(r, &mesh)))
        })
        .collect()
}

/// The things of `references` that can close a way (module notes), with
/// their placed bodies. `hidden`: written hidden, so out of the way at the
/// start.
pub(crate) fn of(
    mir: &Mir,
    references: &[mir::Reference],
    members: &BTreeMap<String, Member>,
    hidden: &BTreeSet<String>,
) -> Result<BTreeMap<String, Closer>, ConvertError> {
    let switched = switched(mir, references)?;
    // The parent of a group may stand on another map: any script that names
    // it is taken to switch it.
    let named: BTreeSet<String> = crate::cache::records_memo(
        mir,
        "referenced_refs_all",
        mir::Records::referenced_refs_all,
    )
    .map_err(stage)?
    .iter()
    .map(ToString::to_string)
    .collect();
    let played = crate::cache::records_memo(mir, "played_by_name", played).map_err(stage)?;
    let records = mir.records().map_err(stage)?;
    let mut own: BTreeMap<String, bool> = BTreeMap::new();
    let mut plays_itself = |base: &mir::FormKey| {
        *own.entry(base.to_string()).or_insert_with(|| {
            records
                .base_object(base)
                .ok()
                .flatten()
                .and_then(|o| o.script)
                .and_then(|s| records.script_source(&s).ok().flatten())
                .is_some_and(|source| plays(&source).iter().any(|(on, _)| on.is_empty()))
        })
    };
    let mut out = BTreeMap::new();
    for r in references {
        let kind = r.base_kind.as_deref().unwrap_or("");
        if r.flags.deleted
            || !r.transform.is_finite()
            || matches!(kind, "" | "DOOR" | "NPC_" | "CREA")
        {
            continue;
        }
        let key = r.form.to_string();
        let moved = switched.contains(&key)
            || members
                .get(&key)
                .is_some_and(|m| switched.contains(&m.root) || named.contains(&m.root));
        if !moved && kind != ACTIVATOR {
            continue;
        }
        // A child of a group starts as its parent does, whatever its own flag.
        let starts_off = members
            .get(&key)
            .map_or(r.flags.initially_disabled, |m| m.starts_disabled);
        if starts_off && !hidden.contains(&key) {
            continue;
        }
        let Some(mesh) = r.mesh.as_deref().and_then(|hash| mir.mesh(hash).ok()) else {
            continue;
        };
        let by_name = r
            .editor_id
            .as_ref()
            .and_then(|e| played.get(&e.to_ascii_lowercase()));
        let opens = opens(r, &mesh) && by_name.is_none_or(|opens| *opens) && !plays_itself(&r.base);
        if !solid(&mesh) || !(moved || opens) {
            continue;
        }
        let body = placed_body(r, &mesh);
        if !body.is_empty() && (moved || width(&body) >= LEAF) {
            out.insert(
                key.clone(),
                Closer {
                    body,
                    open: hidden.contains(&key),
                    opens,
                    played: opens && by_name.is_some(),
                },
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_switches_what_it_names_and_itself() {
        let source = "scn S\nbegin OnActivate\n\tGateREF.Disable 1\n\tset x to y.GetDisabled\n\
                      \t; WallREF.Enable\n\tif a\n\t\tDisable\n\tendif\n\tBoxREF.markForDelete\nend";
        assert_eq!(switches(source), ["gateref", "", "boxref"]);
    }

    #[test]
    fn a_gate_is_played_by_name_and_a_plant_plays_itself() {
        let source = "begin OnActivate\n if x == 0 \n GateRef.PlayGroup Forward 1\n\
                      ;WallRef.playgroup forward 1\n GateRef.Playgroup Backward 1\n playgroup left 1\nend";
        assert_eq!(
            plays(source),
            [
                ("gateref".to_owned(), true),
                ("gateref".to_owned(), false),
                (String::new(), false)
            ]
        );
    }

    #[test]
    fn a_switch_on_a_wall_is_no_door_leaf() {
        let across = |x: f32, y: f32| [[[0.0, 0.0, 0.0], [x, 0.0, 0.0], [0.0, y, 90.0]]];
        assert!(width(&across(18.0, 9.0)) < LEAF);
        assert!(width(&across(20.0, 233.0)) >= LEAF);
    }

    #[test]
    fn two_animations_open_and_close() {
        let blocks = |n: u32| BTreeMap::from([("NiControllerSequence".to_owned(), n)]);
        assert!(two_sequences(&blocks(2)));
        assert!(!two_sequences(&blocks(1)) && !two_sequences(&blocks(3)));
        assert!(!two_sequences(&BTreeMap::new()));
    }
}
