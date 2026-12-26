//! Scripted patrols over several maps, leg by leg (contracts 14.69).
//!
//! The source walks a patrol's chain of linked references wherever they
//! lie. A place holds the points of one map only, so a chain that goes on
//! elsewhere ended with the map it starts on, and the scripts of the later
//! points never ran. For a chain that crosses maps and runs a script at a
//! point the slot carries its [`Leg`]s: each a stretch on one storey of one
//! map.
//!
//! - **Where the actor is** says one global of the reference
//!   ([`crate::package_bus::leg_global`]); its presence move
//!   ([`crate::package_bus::presence_global`]) puts it onto the first point
//!   of each leg on another map, so it is on one map at a time, for its
//!   followers too.
//! - **With the player on the leg's map** it walks
//!   (`codegen::patrol_legs`).
//! - **Without him** the leg is over after the time the way takes; the
//!   scripts of its points run then, in order. A leg whose scripts the
//!   player should see or hear waits for him ([`Leg::waits`]).

use std::collections::BTreeSet;

use vault_formats::geometry::HexGrid;

use crate::build::Pass;
use crate::ir::{
    Call, FormKey, Func, HexAt, Leg, Module, Package, PatrolPoint, PlacedObject, SimId, visit,
};

/// Game ticks of one hex on foot, for a leg nobody watches.
pub const HEX_TICKS: u32 = 5;

/// The most legs of one patrol.
pub const MAX_LEGS: usize = 64;

/// What a silent script may call: nothing the player would hear or see.
/// Reads (`Get...`, `Is...`) and calls that do nothing here are silent too.
const SILENT: &[&str] = &[
    "Look",
    "StopLook",
    "EvaluatePackage",
    "SetStage",
    "SetObjectiveCompleted",
    "SetObjectiveDisplayed",
];

/// A slot's legs and the one that follows the last.
#[derive(Default)]
pub struct Legs {
    pub list: Vec<Leg>,
    pub loop_to: Option<u32>,
}

/// The legs of a patrol package's `chain`; none for a chain on one map, one
/// without a script, or an actor that stands on fewer than two of its maps
/// (`maps`: those it stands on). `ended`: the chain does not loop by itself.
pub fn plan(
    pass: &Pass<'_>,
    package: &Package,
    chain: &[FormKey],
    loop_at: u32,
    ended: bool,
    maps: &BTreeSet<String>,
) -> Legs {
    let scripted = chain
        .iter()
        .any(|r| package.points.get(r).is_some_and(|p| p.script.is_some()));
    if !scripted {
        return Legs::default();
    }
    let mut list: Vec<Leg> = Vec::new();
    let mut loop_to = 0;
    for (i, reference) in chain.iter().enumerate() {
        let Some(objects) = pass.placed.get(reference) else {
            continue;
        };
        let last = list.last().map(|l| l.map.as_str());
        let at = |known: &dyn Fn(&PlacedObject) -> bool| objects.iter().find(|o| known(o));
        let Some(object) = at(&|o| Some(o.map.as_str()) == last)
            .or_else(|| at(&|o| maps.contains(&o.map)))
            .or_else(|| objects.first())
        else {
            continue;
        };
        let hex = HexAt {
            elevation: object.elevation,
            hex: object.hex,
        };
        let same = list
            .last()
            .is_some_and(|l| l.map == object.map && l.points[0].elevation == hex.elevation);
        if !same {
            list.push(Leg {
                map: object.map.clone(),
                points: Vec::new(),
                data: Vec::new(),
                rest: Vec::new(),
                waits: false,
                back: false,
            });
        }
        if i as u32 == loop_at {
            loop_to = list.len() as u32 - 1;
        }
        if let Some(leg) = list.last_mut() {
            leg.points.push(hex);
            leg.data
                .push(package.points.get(reference).cloned().unwrap_or_default());
        }
    }
    let on: BTreeSet<&String> = list.iter().map(|l| &l.map).collect();
    if on.len() < 2 || on.iter().filter(|m| maps.contains(**m)).count() < 2 || list.len() > MAX_LEGS
    {
        return Legs::default();
    }
    for leg in &mut list {
        let loud = |p: &PatrolPoint| p.script.as_ref().is_some_and(|s| !silent(pass.module, s));
        if maps.contains(&leg.map) {
            leg.waits = leg.data.iter().any(loud);
        } else {
            // Nobody can ever see it there.
            for point in leg.data.iter_mut().filter(|p| loud(p)) {
                point.script = None;
            }
        }
        leg.rest = rest(&leg.points, &leg.data);
    }
    Legs {
        list,
        loop_to: (!(ended && package.patrol_once)).then_some(loop_to),
    }
}

/// From each point to the end of the leg: the waits from there on, and the
/// way. At least a tick, so that a leg always takes time.
fn rest(points: &[HexAt], data: &[PatrolPoint]) -> Vec<u32> {
    let mut out = vec![0; points.len()];
    let mut left = 1;
    for i in (0..points.len()).rev() {
        left += data[i].idle;
        if let Some(next) = points.get(i + 1) {
            let hexes = HexGrid::lattice_distance(points[i].hex as i32, next.hex as i32);
            left += hexes.map_or(0, |h| h.max(0) as u32) * HEX_TICKS;
        }
        out[i] = left;
    }
    out
}

/// Whether a point's script does nothing the player would hear or see.
fn silent(module: &Module, script: &SimId) -> bool {
    let quiet = |call: &Call| match &call.func {
        Func::Known(id) => {
            let name = id.name();
            name.starts_with("Get") || name.starts_with("Is") || SILENT.contains(&name)
        }
        Func::Unsupported { .. } => true,
    };
    module.scripts.get(script).is_none_or(|s| {
        s.blocks
            .iter()
            .flat_map(|b| visit::calls_in_stmts(&b.body))
            .all(quiet)
    })
}

/// The placed references whose patrol goes over several maps: those of the
/// actors with such a slot that have presence copies.
pub fn walkers(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    for run in pass.module.runs.values() {
        if run.slots.iter().all(|s| s.legs.is_empty()) {
            continue;
        }
        if !run.presence.is_empty() {
            let only = pass.module.actors.get(&run.base);
            out.extend(only.and_then(|a| a.placements.first()).cloned());
        }
        out.extend(run.references.iter().map(|r| r.reference.clone()));
    }
    out
}
