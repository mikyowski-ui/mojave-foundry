//! People who stand just beyond every window of their worldspace (contracts
//! 14.96): which map's edge each belongs to, and in what order they are to
//! be placed. Where on the edge is [`map_builder::edge`]'s.

use std::collections::{BTreeMap, BTreeSet};

use mir::{CellDoc, MapWindow, RefReason, Reference};

/// How far outside the nearest window, in hexes, somebody may stand and
/// still be brought to its edge.
pub(super) const FURTHEST: f64 = 20.0;
/// How far inside the window's edge, in hexes, the point he is drawn to
/// lies: off the map's border.
const INSIDE: f32 = 1.5;

/// What the choice reads of one map.
pub(super) struct View<'a> {
    pub window: MapWindow,
    pub units_per_hex: f64,
    pub cells: &'a [CellDoc],
    /// Whether the map takes people from outside: the exterior itself, the
    /// first of a split one's districts, the lowest of a hub's levels.
    pub takes: bool,
}

/// One of them, for the map he goes to.
#[derive(Debug, Clone)]
pub(super) struct Beyond {
    /// The reference, its position drawn in to the window's edge.
    pub reference: Reference,
    /// Where the source has him.
    pub at: [f32; 2],
    /// Hexes outside the window.
    pub hexes: f64,
    /// Named by a script, a quest stage, a dialogue result or a package.
    pub scripted: bool,
}

/// The choice over every map.
#[derive(Debug, Default)]
pub(super) struct Choice {
    /// By map, each in the order of placement: the scripts' people first,
    /// then the nearest.
    pub maps: Vec<Vec<Beyond>>,
    /// Those who start switched off and whom nothing in the source ever
    /// switches on, by map.
    pub never: Vec<Vec<String>>,
}

/// Whether anything in the source can switch on somebody who starts off: an
/// enable parent, or a script, stage, package or link that names him.
fn may_appear(reference: &Reference, reasons: Option<&BTreeSet<RefReason>>) -> bool {
    use RefReason as R;
    !reference.flags.initially_disabled
        || reference.enable_parent.is_some()
        || reasons.is_some_and(|named| {
            named.iter().any(|reason| {
                matches!(
                    reason,
                    R::Script
                        | R::QuestTarget
                        | R::LinkedRef
                        | R::ActivateParent
                        | R::PackageTarget
                        | R::PackageLocation
                )
            })
        })
}

/// Everybody who stands in no window of a worldspace, but at most
/// [`FURTHEST`] hexes outside one: each for the map nearest to him (ties to
/// the first).
pub(super) fn choose(maps: &[View<'_>], reasons: &BTreeMap<String, BTreeSet<RefReason>>) -> Choice {
    let mut nearest: BTreeMap<String, (f64, usize, &Reference)> = BTreeMap::new();
    for (m, map) in maps.iter().enumerate() {
        for r in map.cells.iter().flat_map(|cell| &cell.references) {
            let person = matches!(r.base_kind.as_deref(), Some("NPC_" | "CREA"));
            if !person || r.flags.deleted || !r.transform.is_finite() {
                continue;
            }
            let [x, y, _] = r.transform.position;
            let hexes = super::distance_to_window(&map.window, x, y) / map.units_per_hex;
            // Inside a window he is that map's own, whatever it does with
            // him; a map that takes nobody only claims its own.
            if !map.takes && hexes > 0.0 {
                continue;
            }
            let best = nearest.entry(r.form.to_string()).or_insert((hexes, m, r));
            if hexes < best.0 {
                *best = (hexes, m, r);
            }
        }
    }
    let mut choice = Choice {
        maps: vec![Vec::new(); maps.len()],
        never: vec![Vec::new(); maps.len()],
    };
    for (key, (hexes, m, r)) in nearest {
        if hexes <= 0.0 || hexes > FURTHEST {
            continue;
        }
        let named = reasons.get(&key);
        if !may_appear(r, named) {
            choice.never[m].push(key);
            continue;
        }
        let map = &maps[m];
        let margin = INSIDE * map.units_per_hex as f32;
        let w = &map.window;
        let [x, y, _] = r.transform.position;
        let mut reference = r.clone();
        reference.transform.position[0] = x.clamp(w.x_west + margin, w.x_west + w.size - margin);
        reference.transform.position[1] = y.clamp(w.y_north - w.size + margin, w.y_north - margin);
        choice.maps[m].push(Beyond {
            reference,
            at: [x, y],
            hexes,
            scripted: named.is_some_and(|n| n.contains(&RefReason::Script)),
        });
    }
    for list in &mut choice.maps {
        list.sort_by(|a, b| {
            (!a.scripted, a.hexes)
                .partial_cmp(&(!b.scripted, b.hexes))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    choice
}
