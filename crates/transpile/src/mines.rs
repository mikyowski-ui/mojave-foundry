//! The mines the world laid (contracts 14.112).
//!
//! The map stage puts such a mine down as the item it is taken up as, and
//! says what it does ([`PlacedMine`]). One program serves all mines of a
//! kind, on two sites: on the item itself, and as a spatial script around
//! it. The spatial script sees who comes near and gives the item its time;
//! the item goes off, or is taken up. Nothing looks for anybody in between.

use std::collections::BTreeSet;

use crate::ir::{Module, PlacedKind, PlacedMine, PlacedObject};
use crate::numbering::ProgramKey;

/// The mines one program serves.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MineKind {
    /// The item's PID.
    pub pid: u32,
    /// What it does.
    pub mine: PlacedMine,
}

/// The key of a placed mine's program: an item on a map that is one.
pub fn key(object: &PlacedObject) -> Option<ProgramKey> {
    let (mine, pid) = (object.mine.as_ref()?, object.pid?);
    (object.kind == PlacedKind::Item && object.object_id.is_some() && !object.presence).then(|| {
        ProgramKey::Mine(MineKind {
            pid,
            mine: mine.clone(),
        })
    })
}

/// The PIDs of the people who do not set off a mine `mine.owner` laid: the
/// owner, and whoever shares the owner's faction. Which mines the source
/// lets them pass is not known; this is a reading.
pub fn owner_side(module: &Module, objects: &[PlacedObject], mine: &PlacedMine) -> Vec<u32> {
    let Some(owner) = &mine.owner else {
        return Vec::new();
    };
    let sides: BTreeSet<_> = match module.actors.get(owner) {
        Some(person) => person.factions.iter().map(|(f, _)| f).collect(),
        None => std::iter::once(owner).collect(),
    };
    objects
        .iter()
        .filter(|o| o.kind == PlacedKind::Critter)
        .filter(|o| {
            o.base.as_ref().is_some_and(|base| {
                base == owner
                    || module
                        .actors
                        .get(base)
                        .is_some_and(|a| a.factions.iter().any(|(f, _)| sides.contains(f)))
            })
        })
        .filter_map(|o| o.pid)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
