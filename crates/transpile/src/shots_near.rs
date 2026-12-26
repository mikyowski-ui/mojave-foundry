//! What a shot sets alight by passing through it: gas (contracts 14.229).
//!
//! In the source a cloud of gas has a script with an `OnHitWith` block that
//! names the weapons with a flame, a beam or a spark. The engine's fights hit
//! people only and tell no thing of a shot. But it tells of each attack who
//! makes it and at whom ([`HOOK`], misses too): the program `mzzzzzzzshot`
//! ([`crate::codegen`], `shots_near`) writes down from where to where a shot
//! with such a weapon goes, and asks for a map update; what stands around
//! each cloud for the steps into it (contracts 14.187) finds in that update
//! whether the shot went through, and tells the cloud.

use std::collections::BTreeSet;

use crate::build::Pass;
use crate::ir::{Event, FormKey, Global, GlobalPurpose, Module, SimId, SimKind, VarTy};

/// The hook at each attack's roll to hit.
pub const HOOK: &str = "HOOK_AFTERHITROLL";
/// Its procedure.
pub const SHOT: &str = "shot";
/// So many ticks after the attack it is news.
pub const NEWS: i32 = 5;

/// The globals: from where the last such shot went and to where (hex times 4
/// and elevation), when (the game's ticks), and with what weapon (a PID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    From,
    To,
    When,
    Weapon,
}

impl Note {
    /// All of them.
    pub const ALL: [Self; 4] = [Self::From, Self::To, Self::When, Self::Weapon];

    /// Its global.
    pub fn global(self) -> SimId {
        SimId::new(
            SimKind::Global,
            FormKey::new("layer", 0),
            0x0002_0320 + self as u32,
        )
    }

    fn name(self) -> &'static str {
        match self {
            Self::From => "SHOT_FROM",
            Self::To => "SHOT_TO",
            Self::When => "SHOT_WHEN",
            Self::Weapon => "SHOT_WEAPON",
        }
    }
}

/// The weapons the `OnHitWith` blocks of `blocks` name, one entry a block.
pub fn named(blocks: &[crate::ir::Block]) -> impl Iterator<Item = (&crate::ir::Block, &FormKey)> {
    blocks.iter().filter_map(|b| match &b.event {
        Event::OnHitWith { weapon: Some(w) } => Some((b, w)),
        _ => None,
    })
}

/// The scripts of what notices both a step and a weapon: gas.
fn scripts(module: &Module) -> impl Iterator<Item = (&SimId, &crate::ir::Script)> {
    module.scripts.iter().filter(|(_, s)| {
        let steps = |b: &crate::ir::Block| crate::numbering::is_trigger_event(&b.event);
        s.blocks.iter().any(steps) && named(&s.blocks).next().is_some()
    })
}

/// The weapons and lists such scripts name.
pub fn weapons(module: &Module) -> BTreeSet<FormKey> {
    let all = scripts(module).flat_map(|(_, s)| named(&s.blocks).map(|(_, w)| w.clone()));
    all.collect()
}

/// Allocates the globals when the slice places such a thing.
pub fn compile(pass: &mut Pass<'_>) {
    let gas: BTreeSet<&FormKey> = scripts(pass.module).map(|(id, _)| &id.form).collect();
    let mut trodden = pass.source.trodden.keys();
    let placed = trodden.any(|r| {
        pass.placement(r).is_some() && pass.names.ref_script(r).is_some_and(|s| gas.contains(s))
    });
    if !placed {
        return;
    }
    for note in Note::ALL {
        let id = note.global();
        let global = Global {
            id: id.clone(),
            purpose: GlobalPurpose::Held,
            name: note.name().to_owned(),
            ty: VarTy::Int,
            initial: 0,
        };
        pass.module.globals.insert(id, global);
    }
}
