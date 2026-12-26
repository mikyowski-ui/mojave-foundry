//! `EnableFastTravel` (contracts 14.115): while a script has fast travel
//! off, the world-map exits of a map are moved out of reach.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{FormKey, Func, Global, GlobalPurpose, SimId, SimKind, VarTy, visit};

const OFF_SUB: u32 = 0x00e3_0001;

/// The global that is 1 while fast travel is off.
pub fn off_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), OFF_SUB)
}

/// The first hex tried as the park of a world-map exit grid: near the
/// northern corner of the grid, off its edge rows.
const PARK_FROM: u32 = 1005;

/// One world-map exit grid of a map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldExit {
    pub elevation: u8,
    pub hex: u32,
    /// Where it lies while fast travel is off: a hex nobody walks on.
    pub park: u32,
}

/// Adds the global and the maps' parks when some code switches fast travel
/// (build pass).
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let switches = visit::module_bodies(pass.module).iter().any(|(_, body)| {
        visit::calls_in_stmts(body)
            .iter()
            .any(|call| matches!(&call.func, Func::Known(id) if id.name() == "EnableFastTravel"))
    });
    if switches {
        let id = off_global();
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name: "FAST_TRAVEL_OFF".to_owned(),
            ty: VarTy::Int,
            initial: 0,
        });
        let maps = pass.slice.world_exits.iter();
        pass.module.world_exits = maps
            .map(|(map, grids)| {
                let mut parks: BTreeMap<u8, u32> = BTreeMap::new();
                let masks = pass.slice.walkable.get(map);
                let exits = grids.iter().map(|grid| {
                    let walkable =
                        masks.and_then(|m| m.iter().find(|w| w.elevation == grid.elevation));
                    let next = parks.entry(grid.elevation).or_insert(PARK_FROM);
                    while walkable.is_some_and(|w| w.hexes.binary_search(next).is_ok())
                        || grids
                            .iter()
                            .any(|g| g.elevation == grid.elevation && g.hex == *next)
                    {
                        *next += 1;
                    }
                    let park = *next;
                    *next += 1;
                    WorldExit {
                        elevation: grid.elevation,
                        hex: grid.hex,
                        park,
                    }
                });
                (map.clone(), exits.collect())
            })
            .collect();
    }
}
