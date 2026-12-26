//! Things that break (contracts 14.62): the destruction data of a base
//! record (`DEST`, `DSTD`) and the placed references whose damage the layer
//! keeps.
//!
//! - **Damage** is counted up from 0 to the record's health. A reference
//!   other code names (`X.DamageObject`, `X.GetDestroyed`, a scripted shot)
//!   keeps it in a campaign global ([`crate::actor_state::DAMAGE_AV`]); one
//!   only its own script asks about, in a local of its instance. Both are
//!   kept in a save and across maps.
//! - **Stages.** A stage is reached once the health left, in percent, is no
//!   more than the stage's. `GetDestructionStage` and the number of an
//!   `OnDestructionStageChange` block are the stage's *model damage stage*
//!   (0: no stage reached): the games' own scripts ask for numbers only that
//!   field has.
//! - **Flags.** A blow stops at the first stage it reaches with "cap damage";
//!   the thing counts as destroyed from the first stage with "destroy" on,
//!   and one with "disable" hides it. In a stage with self damage it loses
//!   that much health a second.
//! - **Explosions** (contracts 14.193). A stage may name one. It hurts whoever
//!   is near, and the things near that have destruction data of their own:
//!   those break too, and so on ([`breakables`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::actor_state::{Context, Found, calls_in, named, unplaced_contexts};
use crate::build::Pass;
use crate::ir::{Event, Expr, FormKey, Func, PlacedKind, RefExpr, ScriptKind, SimId, SimKind};

/// `DSTD` flag: a blow stops at this stage.
const CAP_DAMAGE: u8 = 0x01;
/// `DSTD` flag: the reference is disabled at this stage.
const DISABLE: u8 = 0x02;
/// `DSTD` flag: the reference counts as destroyed.
const DESTROY: u8 = 0x04;

/// The functions on a thing's damage.
pub const FUNCTIONS: &[&str] = &["DamageObject", "GetDestroyed", "GetDestructionStage"];

/// One stage (`DSTD`), in the record's order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Stage {
    /// The health left, in percent, at which it is reached.
    pub percent: u8,
    /// The model damage stage.
    pub number: u8,
    /// Flags.
    #[serde(default)]
    pub flags: u8,
    /// Health lost a second while in it.
    #[serde(default)]
    pub self_damage: i32,
    /// The explosion it begins with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explosion: Option<FormKey>,
}

/// An explosion a stage names (`EXPL`), as far as it hurts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Blast {
    /// Its radius, game units.
    pub units: i32,
    /// Its damage at the centre, in the source's points: things have the
    /// health their records say.
    pub damage: i32,
    /// Its radius in hexes; 0 until [`crate::source::SimSource::blasts`] is
    /// filled in by who knows the maps.
    #[serde(default)]
    pub radius: u32,
    /// The least and the most damage to a person at the centre, in the
    /// layer's points.
    #[serde(default)]
    pub people: [i32; 2],
    /// The same for anybody but the player when a quest's script sets it off
    /// (contracts 14.205); `None`: as `people`.
    #[serde(default)]
    pub others: Option<[i32; 2]>,
    /// It has a light or a sound. One without, and without damage, only
    /// pushes things about.
    #[serde(default)]
    pub noticed: bool,
}

/// What an explosion a script makes at one place breaks (contracts 14.205).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blown {
    /// The explosion.
    pub explosion: FormKey,
    /// The placed reference it is made at.
    pub at: FormKey,
    /// The things it reaches, with the blow each takes.
    pub near: Vec<(FormKey, i32)>,
}

impl Blast {
    /// What is left of `damage` some hexes off: less in equal steps, to
    /// nothing just beyond the edge.
    pub fn at(&self, hexes: u32) -> i32 {
        let steps = self.radius as i32 + 1;
        (steps - hexes as i32).max(0) * self.damage / steps
    }
}

/// The destruction data of a base record.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Destruction {
    /// Health (`DEST`).
    pub health: i32,
    /// The stages, from the least damaged on.
    #[serde(default)]
    pub stages: Vec<Stage>,
}

impl Destruction {
    /// Reads a record's `DEST` and `DSTD` subrecords, in file order. `None`
    /// without a health to lose. `form` finds what a form id of it names.
    pub fn read<'d>(
        subrecords: impl Iterator<Item = (&'d str, &'d [u8])>,
        form: impl Fn(u32) -> Option<FormKey>,
    ) -> Option<Self> {
        let mut out: Option<Self> = None;
        for (sig, data) in subrecords {
            match (sig, &mut out) {
                ("DEST", None) => {
                    let health = i32::from_le_bytes(data.get(..4)?.try_into().ok()?);
                    out = Some(Self {
                        health,
                        stages: Vec::new(),
                    });
                }
                ("DSTD", Some(d)) => {
                    if let [percent, _, number, flags, a, b, c, e, ref more @ ..] = *data {
                        let id = more.get(..4).and_then(|id| id.try_into().ok());
                        let id = id.map_or(0, u32::from_le_bytes);
                        d.stages.push(Stage {
                            percent,
                            number,
                            flags,
                            self_damage: i32::from_le_bytes([a, b, c, e]).max(0),
                            explosion: Some(id).filter(|id| *id != 0).and_then(&form),
                        });
                    }
                }
                _ => {}
            }
        }
        out.filter(|d| d.health > 0).map(|mut d| {
            d.stages.sort_by_key(|s| std::cmp::Reverse(s.percent));
            d
        })
    }

    /// The damage at which each stage is reached; at least 1, so that a
    /// whole thing is in none.
    pub fn reached_at(&self) -> Vec<i32> {
        self.stages
            .iter()
            .map(|s| {
                let lost = i64::from(100 - s.percent.min(100)) * i64::from(self.health);
                i32::try_from((lost + 99) / 100).unwrap_or(i32::MAX).max(1)
            })
            .collect()
    }

    fn first_with(&self, flag: u8) -> Option<i32> {
        self.reached_at()
            .into_iter()
            .zip(&self.stages)
            .find(|(_, s)| s.flags & flag != 0)
            .map(|(at, _)| at)
    }

    /// The damage from which it counts as destroyed: the first stage that
    /// says so, else all its health.
    pub fn destroyed_at(&self) -> i32 {
        self.first_with(DESTROY).unwrap_or(self.health)
    }

    /// The damage from which it is disabled.
    pub fn disabled_at(&self) -> Option<i32> {
        self.first_with(DISABLE)
    }

    /// The damages a single blow does not go past, in order.
    pub fn caps(&self) -> Vec<i32> {
        self.reached_at()
            .into_iter()
            .zip(&self.stages)
            .filter(|(_, s)| s.flags & CAP_DAMAGE != 0)
            .map(|(at, _)| at)
            .collect()
    }

    /// Whether anything happens to it with time or at a stage by itself.
    pub fn runs(&self) -> bool {
        let acts = |s: &Stage| s.self_damage > 0 || s.explosion.is_some();
        self.disabled_at().is_some() || self.stages.iter().any(acts)
    }
}

/// A placed reference whose damage the layer keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakable {
    /// Its base's data.
    pub data: Destruction,
    /// Other code names it: its damage is in its global, not in a local of
    /// its instance.
    pub shared: bool,
    /// What the explosions of its stages break: the stage's place in the
    /// record, the thing, and the blow it takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near: Vec<(usize, FormKey, i32)>,
}

/// The things something breaks (a `DamageObject`, a scripted shot at them:
/// `aimed`; an explosion a script makes: `blown_up`), and those the
/// explosions of these reach, one after another, with
/// their destruction data. Nothing else hurts a thing here, so any other is
/// whole for good, needs no storage and answers 0. The shared ones, which
/// other code names, get a global (`actor_state::compile`).
pub(crate) fn breakables(
    pass: &Pass<'_>,
    contexts: &[Context],
    aimed: &BTreeSet<FormKey>,
    blown_up: &[Blown],
) -> BTreeMap<FormKey, Breakable> {
    let mut broken = aimed.clone();
    let near = blown_up.iter().flat_map(|b| &b.near);
    broken.extend(near.map(|(thing, _)| thing.clone()));
    let mut shared = broken.clone();
    for context in unplaced_contexts(pass).iter().chain(contexts) {
        for call in &Found::of(context).calls {
            let Func::Known(id) = &call.func else {
                continue;
            };
            if !FUNCTIONS.contains(&id.name()) {
                continue;
            }
            let things = match call.on.as_ref().unwrap_or(&RefExpr::SelfRef) {
                RefExpr::SelfRef => context.selves.clone(),
                on => {
                    let named: Vec<FormKey> = named(pass, context, on).into_iter().collect();
                    shared.extend(named.iter().cloned());
                    named
                }
            };
            if id.name() == "DamageObject" {
                broken.extend(things);
            }
        }
    }
    let mut near: BTreeMap<FormKey, Vec<(usize, FormKey, i32)>> = BTreeMap::new();
    let mut open: Vec<FormKey> = broken.iter().cloned().collect();
    while let Some(reference) = open.pop() {
        let reached = blown(pass, &reference);
        for (_, thing, _) in &reached {
            shared.insert(thing.clone());
            if broken.insert(thing.clone()) {
                open.push(thing.clone());
            }
        }
        if !reached.is_empty() {
            near.insert(reference, reached);
        }
    }
    broken
        .into_iter()
        .filter_map(|reference| {
            let breakable = Breakable {
                data: data_of(pass, &reference)?.clone(),
                shared: shared.contains(&reference),
                near: near.remove(&reference).unwrap_or_default(),
            };
            Some((reference, breakable))
        })
        .collect()
}

/// The things the explosions of `reference`'s stages reach, with the stage's
/// place in the record and the blow each takes.
fn blown(pass: &Pass<'_>, reference: &FormKey) -> Vec<(usize, FormKey, i32)> {
    let Some(data) = data_of(pass, reference) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (stage, s) in data.stages.iter().enumerate() {
        if let Some(explosion) = &s.explosion {
            let reached = reached(pass, reference, explosion).into_iter();
            out.extend(reached.map(|(thing, blow)| (stage, thing, blow)));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The things an explosion at `reference` reaches, by where the map has them,
/// with the blow each takes; not `reference` itself. Not what can be picked
/// up: nobody knows where it is by then. Nor what a hit sets off by its script
/// (gas): that is its script's, which hears the explosion.
fn reached(pass: &Pass<'_>, reference: &FormKey, explosion: &FormKey) -> Vec<(FormKey, i32)> {
    let blast = pass.source.blasts.get(explosion).filter(|b| b.damage > 0);
    let (Some(blast), Some(at)) = (blast, pass.placement(reference)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for o in &pass.slice.placement.objects {
        let Some(other) = o.reference.as_ref().filter(|r| *r != reference) else {
            continue;
        };
        if o.map != at.map
            || o.elevation != at.elevation
            || o.presence
            || o.kind == PlacedKind::Item
        {
            continue;
        }
        let far = vault_formats::HexGrid::lattice_distance(at.hex as i32, o.hex as i32);
        let Some(far) = far.ok().and_then(|d| u32::try_from(d).ok()) else {
            continue;
        };
        let blow = blast.at(far);
        if blow > 0 && data_of(pass, other).is_some() && !hears_hits(pass, other) {
            out.push((other.clone(), blow));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The explosions scripts make (`PlaceAtMe` of one), each with the placed
/// references it is made at: a reference the code names, or the code's own.
/// Where a variable says the place, nobody knows it here.
pub(crate) fn made_blasts(
    pass: &Pass<'_>,
    contexts: &[Context],
) -> BTreeMap<FormKey, BTreeSet<FormKey>> {
    let mut out: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    for context in unplaced_contexts(pass).iter().chain(contexts) {
        for call in &Found::of(context).calls {
            if !matches!(&call.func, Func::Known(id) if id.name() == "PlaceAtMe") {
                continue;
            }
            let Some(Expr::Form(form)) = call.args.first() else {
                continue;
            };
            if !pass.source.blasts.contains_key(form) {
                continue;
            }
            let at = out.entry(form.clone()).or_default();
            match call.on.as_ref().unwrap_or(&RefExpr::SelfRef) {
                RefExpr::SelfRef => at.extend(context.selves.iter().cloned()),
                RefExpr::Placed(reference) => {
                    at.insert(reference.clone());
                }
                _ => {}
            }
        }
    }
    out
}

/// An explosion a script makes that is no quest's (contracts 14.205): a
/// trap's, a creature's that bursts, scenery's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnBlast {
    /// The explosion.
    pub explosion: FormKey,
    /// Where the call makes it.
    pub on: Option<RefExpr>,
    /// The bases that run the script, and their references.
    pub owners: BTreeSet<FormKey>,
}

/// The calls of an object's script that names no quest with objectives (a
/// quest without any only keeps count, as the traps' `NQlvl`), and those at
/// the thing itself as it dies, is hit or breaks. All others are a quest's:
/// those of its script, stages, lines and packages, and of a thing whose
/// script has to do with it.
pub(crate) fn own_blasts(pass: &Pass<'_>) -> Vec<OwnBlast> {
    let source = pass.source;
    let has_objectives = |f: &FormKey| {
        let quest = source.quests.get(f);
        quest.is_some_and(|q| !q.objectives.is_empty())
    };
    let mut out = Vec::new();
    for (form, record) in &source.scripts {
        let id = SimId::of(SimKind::Script, form);
        let Some(script) = pass.module.scripts.get(&id) else {
            continue;
        };
        if script.kind == ScriptKind::Quest {
            continue;
        }
        let of_quest = record.body.references.iter().any(has_objectives);
        let mut calls = Vec::new();
        for block in &script.blocks {
            let bursts = matches!(
                block.event,
                Event::OnDeath { .. }
                    | Event::OnHit { .. }
                    | Event::OnHitWith { .. }
                    | Event::OnDestructionStageChange { .. }
            );
            for call in calls_in(&block.body) {
                let (Func::Known(func), Some(Expr::Form(explosion))) =
                    (&call.func, call.args.first())
                else {
                    continue;
                };
                if func.name() != "PlaceAtMe" || !source.blasts.contains_key(explosion) {
                    continue;
                }
                let itself = matches!(call.on, None | Some(RefExpr::SelfRef));
                if !of_quest || bursts && itself {
                    calls.push((explosion.clone(), call.on.clone()));
                }
            }
        }
        if calls.is_empty() {
            continue;
        }
        let runs = |base: &FormKey| {
            let base = source.bases.get(base);
            base.is_some_and(|b| b.script.as_ref() == Some(form))
        };
        let bases = source.bases.keys().filter(|b| runs(b)).cloned();
        let placed = source.refs.iter();
        let placed = placed.filter(|(_, r)| r.base.as_ref().is_some_and(runs));
        let owners: BTreeSet<FormKey> = bases.chain(placed.map(|(r, _)| r.clone())).collect();
        out.extend(calls.into_iter().map(|(explosion, on)| OwnBlast {
            explosion,
            on,
            owners: owners.clone(),
        }));
    }
    out
}

/// What each of those breaks.
pub(crate) fn blown_by_scripts(
    pass: &Pass<'_>,
    made: &BTreeMap<FormKey, BTreeSet<FormKey>>,
) -> Vec<Blown> {
    let pairs = made
        .iter()
        .flat_map(|(e, at)| at.iter().map(move |a| (e, a)));
    pairs
        .map(|(explosion, at)| Blown {
            explosion: explosion.clone(),
            at: at.clone(),
            near: reached(pass, at, explosion),
        })
        .filter(|b| !b.near.is_empty())
        .collect()
}

/// The placed things and persons some code sets destroyed, each with
/// whether other programs than its own must know it. A person's, a
/// terminal's and a talking thing's always count as shared: their lines run
/// in more than one place.
pub(crate) fn set_destroyed(pass: &Pass<'_>, contexts: &[Context]) -> BTreeMap<FormKey, bool> {
    let mut out: BTreeSet<FormKey> = BTreeSet::new();
    let mut shared: BTreeSet<FormKey> = BTreeSet::new();
    for context in unplaced_contexts(pass).iter().chain(contexts) {
        for call in &Found::of(context).calls {
            let Func::Known(id) = &call.func else {
                continue;
            };
            let sets = id.name() == "SetDestroyed";
            if !sets && id.name() != "GetDestroyed" {
                continue;
            }
            match call.on.as_ref().unwrap_or(&RefExpr::SelfRef) {
                RefExpr::SelfRef if sets => out.extend(context.selves.iter().cloned()),
                RefExpr::SelfRef => {}
                on => {
                    let named = named(pass, context, on);
                    shared.extend(named.iter().cloned());
                    if sets {
                        out.extend(named);
                    }
                }
            }
        }
    }
    out.into_iter()
        .filter_map(|r| {
            let object = pass.placement(&r).filter(|o| !o.marker)?;
            let base = object.base.as_ref().and_then(|b| pass.source.bases.get(b));
            let known = object.kind == PlacedKind::Critter
                || base.is_none_or(|b| matches!(b.sig.as_str(), "TERM" | "TACT"))
                || shared.contains(&r);
            Some((r, known))
        })
        .collect()
}

/// Whether a thing's script does something when it is damaged.
pub(crate) fn waits(pass: &Pass<'_>, reference: &FormKey) -> bool {
    crate::actor_state::object_script(pass, reference).is_some_and(|s| {
        s.blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnDestructionStageChange { .. }))
    })
}

/// Whether a thing's script does something when it is hit.
fn hears_hits(pass: &Pass<'_>, reference: &FormKey) -> bool {
    crate::actor_state::object_script(pass, reference).is_some_and(|s| {
        s.blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnHitWith { .. }))
    })
}

/// The destruction data of a placed thing (no actor, no marker).
pub(crate) fn data_of<'p>(pass: &'p Pass<'_>, reference: &FormKey) -> Option<&'p Destruction> {
    let object = pass.placement(reference)?;
    if object.kind == PlacedKind::Critter || object.marker {
        return None;
    }
    let base = object.base.as_ref().or_else(|| {
        pass.source
            .refs
            .get(reference)
            .and_then(|r| r.base.as_ref())
    })?;
    pass.source.destruction.get(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(percent: u8, index: u8, number: u8, flags: u8, hurt: i32) -> Vec<u8> {
        let mut out = vec![percent, index, number, flags];
        out.extend(hurt.to_le_bytes());
        out.extend([0; 12]);
        out
    }

    #[test]
    fn the_party_bus_reads_as_its_record_says() {
        let mut head = 750i32.to_le_bytes().to_vec();
        head.extend([4, 0, 0, 0]);
        let stages = [
            stage(80, 0, 1, 0, 0),
            stage(65, 1, 2, 0, 2),
            stage(50, 2, 3, 5, 4),
            stage(0, 3, 4, 0, 0),
        ];
        let rows = std::iter::once(("DEST", head.as_slice()))
            .chain(stages.iter().map(|s| ("DSTD", s.as_slice())));
        let bus = Destruction::read(rows, |_| None).unwrap();
        assert_eq!(bus.reached_at(), [150, 263, 375, 750]);
        assert_eq!(bus.caps(), [375]);
        assert_eq!(bus.destroyed_at(), 375);
        assert_eq!(bus.disabled_at(), None);
        assert!(bus.runs());
        assert_eq!(bus.stages[2].number, 3);
    }

    #[test]
    fn a_whole_thing_is_in_no_stage() {
        let gas = Destruction {
            health: 10,
            stages: vec![Stage {
                percent: 100,
                number: 1,
                ..Stage::default()
            }],
        };
        assert_eq!(gas.reached_at(), [1]);
        assert_eq!(gas.destroyed_at(), 10);
        assert!(Destruction::read([("DEST", [0u8; 8].as_slice())].into_iter(), |_| None).is_none());
    }
}
