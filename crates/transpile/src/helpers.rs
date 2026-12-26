//! People who stand by the player in a fight (contracts 14.126).
//!
//! In the source an actor with "assistance" joins the fights of its allies
//! (1) or of its friends too (2). Fallout 2's critters join for their own
//! team only, so the layer asks for it:
//!
//! - **Who** is the records' and the scripts' word: the assistance (`AIDT`,
//!   or what a script last set), and the tie of one of the actor's factions
//!   to the player's (`XNAM` 2 ally, 3 friend; `SetAlly` and `SetEnemy`
//!   while the game runs; membership a script gives or takes). The factions
//!   a script puts the player in tie as his own does. Children
//!   (the race's own flag) stay out, and so do cowards, who only flee.
//! - **When**: only against somebody who struck at the player's side first
//!   in this fight ([`striker_global`]), never when the player's side began
//!   it with somebody at peace ([`doing_global`]).
//!
//! The program `mzzhelp` ([`crate::codegen`], `helpers`) notes both from
//! the engine's hit rolls; each helper's own program decides to join.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{FormKey, Global, GlobalPurpose, PlacedKind, RunTarget, SimId, SimKind, VarTy};
use crate::runtime_state as rt;

/// How near a helper stands to the player, or to the striker, in hexes. The
/// engine first asks those who wait in the second round. At the wells near
/// the first town the player's first friend stands 18 hexes from him when
/// the first creature strikes, and 24 when she is asked: he has gone to meet
/// it. A rifle's reach is more, a shout's less.
pub const REACH: i32 = 25;

/// The team a helper is on while its blow lands. For the rest of the fight
/// it is on the player's (0), whose kills the engine credits to him.
pub const TEAM: i32 = 67;

/// The race flag "child" (`RACE` `DATA`).
pub const RACE_CHILD: u32 = 0x4;

/// The hook at a roll to hit, misses too.
pub const ROLL_HOOK: &str = "HOOK_AFTERHITROLL";
/// Its procedure.
pub const ROLL: &str = "roll";
/// The hook at the start and the end of each turn, and of the fight.
pub const TURN_HOOK: &str = "HOOK_COMBATTURN";
/// Its procedure.
pub const TURN: &str = "turn";
/// The hook at a hit, before the damage is dealt.
pub const HIT_HOOK: &str = "HOOK_COMBATDAMAGE";
/// Its procedure.
pub const HIT: &str = "hit";

fn global(sub: u32) -> SimId {
    SimId::new(SimKind::Global, FormKey::new("layer", 0), sub)
}

/// Who struck at the player's side in this fight (an object), 0 nobody.
pub fn striker_global() -> SimId {
    global(0x0002_0310)
}

/// Whom at peace the player's side struck first in this fight (an object),
/// 0 nobody. While it is set nobody joins; the fight's end clears it.
pub fn doing_global() -> SimId {
    global(0x0002_0311)
}

/// The helper whose turn it is (an object), 0 nobody.
pub fn acting_global() -> SimId {
    global(0x0002_0312)
}

/// Whom the last roll to hit was aimed at (an object).
pub fn aimed_global() -> SimId {
    global(0x0002_0316)
}

/// Who stands on another's team for a stray shot (an object), 0 nobody.
pub fn lent_global() -> SimId {
    global(0x0002_0317)
}

/// The team that one goes back to.
pub fn lent_team_global() -> SimId {
    global(0x0002_0318)
}

/// How near a tie is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tie {
    /// An enemy of the player's.
    Enemy,
    /// None.
    Neutral,
    /// A friend: only assistance 2 helps.
    Friend,
    /// An ally, or the player's own faction.
    Ally,
}

/// A faction that may tie an actor to the player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bond {
    /// The faction.
    pub faction: FormKey,
    /// Its tie by the records.
    pub tie: Tie,
    /// Whether the actor is a member by its record.
    pub member: bool,
    /// Its ties to the factions a script puts the player in, sorted: they
    /// count while he is a member.
    pub through: Vec<(FormKey, Tie)>,
}

/// Somebody who may come to help.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Helper {
    /// The assistance of the record.
    pub assistance: u8,
    /// The factions that count, sorted.
    pub bonds: Vec<Bond>,
}

/// The tie of `faction` to the player's by the records, of either side.
fn tie(pass: &Pass<'_>, faction: &FormKey, player: &FormKey) -> Tie {
    if faction == player {
        return Tie::Ally;
    }
    between(pass, faction, player)
}

/// The tie of two factions by the records, of either side. The records say
/// of a faction itself, too, whether its members are allies.
fn between(pass: &Pass<'_>, faction: &FormKey, player: &FormKey) -> Tie {
    let reaction = |a: &FormKey, b: &FormKey| {
        pass.source
            .factions
            .get(a)
            .and_then(|f| f.relations.iter().find(|r| &r.other == b))
            .and_then(|r| r.reaction)
    };
    let both = [reaction(faction, player), reaction(player, faction)];
    if both.contains(&Some(1)) {
        Tie::Enemy
    } else if both.contains(&Some(2)) {
        Tie::Ally
    } else if both.contains(&Some(3)) {
        Tie::Friend
    } else {
        Tie::Neutral
    }
}

/// The factions a script puts the player in or takes him out of, but his own.
fn joined(pass: &Pass<'_>, player: &FormKey) -> Vec<FormKey> {
    let module = &*pass.module;
    module
        .runtime
        .factions
        .iter()
        .filter(|f| *f != player && module.globals.contains_key(&rt::player_member_global(f)))
        .cloned()
        .collect()
}

/// The factions of `base` that tie it to the player: by the records, or by
/// what a script may make of them.
fn bonds(pass: &Pass<'_>, base: &FormKey, player: &FormKey, joined: &[FormKey]) -> Vec<Bond> {
    let module = &*pass.module;
    let Some(actor) = module.actors.get(base) else {
        return Vec::new();
    };
    let mut factions: BTreeSet<(FormKey, bool)> = actor
        .factions
        .iter()
        .map(|(f, _)| (f.clone(), true))
        .collect();
    for (ordinal, faction) in module.runtime.factions.iter().enumerate() {
        if module
            .globals
            .contains_key(&rt::actor_member_global(base, ordinal))
            && !factions.contains(&(faction.clone(), true))
        {
            factions.insert((faction.clone(), false));
        }
    }
    factions
        .into_iter()
        .map(|(faction, member)| Bond {
            tie: tie(pass, &faction, player),
            through: joined
                .iter()
                .map(|his| (his.clone(), between(pass, &faction, his)))
                .filter(|(his, tie)| *tie != Tie::Neutral || set(pass, &faction, his))
                .collect(),
            faction,
            member,
        })
        .filter(|b| b.tie != Tie::Neutral || live(pass, &b.faction) || !b.through.is_empty())
        .collect()
}

/// Whether a script sets the relation of `faction` with the player's.
fn live(pass: &Pass<'_>, faction: &FormKey) -> bool {
    pass.module
        .globals
        .contains_key(&rt::hostility_global(faction))
}

/// Whether a script sets the relation of the two factions.
fn set(pass: &Pass<'_>, a: &FormKey, b: &FormKey) -> bool {
    pass.module
        .runtime
        .faction_pairs
        .contains(&crate::enemies::pair(a, b))
}

/// The helper `base` may be, if any script or record can make it one.
fn helper(pass: &Pass<'_>, base: &FormKey, player: &FormKey, joined: &[FormKey]) -> Option<Helper> {
    let module = &*pass.module;
    let actor = module.actors.get(base)?;
    let ai = actor.ai?;
    let by_script = module.globals.contains_key(&rt::assistance_global(base));
    if ai.assistance == 0 && !by_script || ai.confidence == 0 {
        return None;
    }
    if actor
        .race
        .as_ref()
        .is_some_and(|race| pass.source.child_races.contains(race))
    {
        return None;
    }
    let bonds = bonds(pass, base, player, joined);
    // Assistance 1 is for allies; what a script sets may be more.
    let friends = ai.assistance >= 2 || by_script;
    let willing = |tie: Tie| tie == Tie::Ally || tie == Tie::Friend && friends;
    let can = bonds.iter().any(|b| {
        willing(b.tie)
            || live(pass, &b.faction)
            || b.through
                .iter()
                .any(|(his, tie)| willing(*tie) || set(pass, &b.faction, his))
    });
    can.then_some(Helper {
        assistance: ai.assistance,
        bonds,
    })
}

/// Who guards the player by a package and may be, or become, his enemy
/// (contracts 14.173): with the factions that decide.
fn guards(pass: &Pass<'_>, player: &FormKey, joined: &[FormKey]) -> BTreeMap<FormKey, Vec<Bond>> {
    let may = |b: &Bond| {
        b.tie == Tie::Enemy
            || live(pass, &b.faction)
            || b.through
                .iter()
                .any(|(his, tie)| *tie == Tie::Enemy || set(pass, &b.faction, his))
    };
    pass.module
        .runs
        .iter()
        .filter(|(_, run)| {
            run.slots
                .iter()
                .any(|s| s.guards.is_some() && matches!(s.target, Some(RunTarget::Player)))
        })
        .map(|(base, _)| (base.clone(), bonds(pass, base, player, joined)))
        .filter(|(_, bonds)| bonds.iter().any(may))
        .collect()
}

/// Whom a script may make "very aggressive" and who may be the player's
/// friend: with the factions that decide (contracts 14.190).
fn tempers(pass: &Pass<'_>, player: &FormKey, joined: &[FormKey]) -> BTreeMap<FormKey, Vec<Bond>> {
    let friendly = |tie: Tie| matches!(tie, Tie::Friend | Tie::Ally);
    let may = |b: &Bond| {
        friendly(b.tie)
            || live(pass, &b.faction)
            || b.through
                .iter()
                .any(|(his, tie)| friendly(*tie) || set(pass, &b.faction, his))
    };
    let module = &*pass.module;
    module
        .actors
        .keys()
        .filter(|base| module.globals.contains_key(&rt::aggression_global(base)))
        .map(|base| (base.clone(), bonds(pass, base, player, joined)))
        .filter(|(_, bonds)| bonds.iter().any(may))
        .collect()
}

/// Finds who may help, and allocates the globals when somebody does.
pub fn compile(pass: &mut Pass<'_>) {
    let Some(player) = rt::player_faction(pass) else {
        return;
    };
    let joined = joined(pass, &player);
    pass.module.guards = guards(pass, &player, &joined);
    pass.module.tempers = tempers(pass, &player, &joined);
    let placed: BTreeSet<FormKey> = pass
        .placed
        .values()
        .flatten()
        .filter(|o| o.kind == PlacedKind::Critter && o.object_id.is_some())
        .filter_map(|o| o.base.clone())
        .collect();
    let found: Vec<(FormKey, Helper)> = placed
        .into_iter()
        .filter_map(|base| helper(pass, &base, &player, &joined).map(|h| (base, h)))
        .collect();
    if found.is_empty() {
        return;
    }
    pass.module.helpers.extend(found);
    fight_globals(pass);
}

/// Allocates what `mzzhelp` notes of a fight.
pub(crate) fn fight_globals(pass: &mut Pass<'_>) {
    for (id, name) in [
        (striker_global(), "FIGHT_STRIKER"),
        (doing_global(), "FIGHT_DOING"),
        (acting_global(), "FIGHT_HELPING"),
        (aimed_global(), "FIGHT_AIMED"),
        (lent_global(), "FIGHT_LENT"),
        (lent_team_global(), "FIGHT_LENT_TEAM"),
    ] {
        pass.module.globals.insert(
            id.clone(),
            Global {
                id,
                purpose: GlobalPurpose::Held,
                name: name.to_owned(),
                ty: VarTy::Int,
                initial: 0,
            },
        );
    }
}
