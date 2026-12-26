//! Scripted shots at things and markers (contracts 14.62): the packages that
//! use a weapon (type 16) and the script call `X.UseWeapon weapon from target
//! bursts ...`.
//!
//! - **Whom at.** A placed thing, a marker or a trigger volume; a person only
//!   when the record or the call says "do no damage", or when the shot is
//!   sure to hit and runs an `OnHit` block of his (below). Any other shot at
//!   a person is no gesture but an attack, and stays a counted loss
//!   ([`report_waiting`] names the packages).
//! - **How.** The record's own bursts, shots in a burst, pauses and repeat.
//!   A call's bursts are single shots, [`CALL_PAUSE`] apart, from where the
//!   shooter stands: the place it names to shoot from is not walked to.
//! - **What it does.** The shooter faces the target and plays the attack
//!   animation of the weapon's family. A thing that breaks
//!   ([`crate::destruction`]) and is itself the target loses the weapon's
//!   damage for each shot. A marker or a volume stops no shot: what is hit is
//!   the nearest thing at it whose script waits to be damaged, within the
//!   volume's radius or [`AT_MARKER`] hexes of the marker. What else stands in
//!   the way is not worked out.
//!   A person shot at by a record or call that always hits runs his `OnHit`
//!   blocks for this shooter, once a shot (once a burst of an automatic
//!   weapon); he loses no hit points by it ([`Aim::strikes`]).
//! - **Not made**: the projectile, its light and sound, the explosion where
//!   it lands, holding fire when somebody stands between, crouching.

use std::collections::{BTreeMap, BTreeSet};

use vault_formats::geometry::HexGrid;

use crate::actor_state::{Context, Found, is_critter, named, unplaced_contexts};
use crate::build::Pass;
use crate::diag::{Category, Diag};
use crate::ir::{
    Aim, Call, Event, Expr, FormKey, Func, HexAt, Package, PlacedKind, RefExpr, RefUses, RunTarget,
    ScriptedShot, Strike, Target,
};

/// Game ticks between the shots a script call asks for.
pub const CALL_PAUSE: u32 = 10;

/// How far from a marker, in hexes, the thing stands that a shot at the
/// marker is meant for.
const AT_MARKER: i32 = 5;

/// Fallout 2 animation numbers of an attack.
mod animation {
    /// Bare hands; every creature's attack.
    pub const PUNCH: u8 = 16;
    /// A blow with a weapon.
    pub const SWING: u8 = 42;
    /// A single shot.
    pub const SINGLE: u8 = 45;
    /// A burst.
    pub const BURST: u8 = 46;
}

/// The attack animation of an actor with a weapon.
fn animation(pass: &Pass<'_>, shooter: &FormKey, weapon: Option<&FormKey>) -> u8 {
    let creature = base_of(pass, shooter)
        .and_then(|b| pass.source.actors.get(&b))
        .is_some_and(|a| a.sig == "CREA" || a.sig == "LVLC");
    if creature {
        return animation::PUNCH;
    }
    match weapon
        .and_then(|w| pass.source.weapons.get(w))
        .map(|w| w.family.as_str())
    {
        Some("1hm" | "2hm") => animation::SWING,
        Some("2ha" | "2hh") => animation::BURST,
        Some("") => animation::PUNCH,
        Some(_) | None => animation::SINGLE,
    }
}

fn base_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placement(reference)
        .and_then(|o| o.base.clone())
        .or_else(|| pass.source.refs.get(reference).and_then(|r| r.base.clone()))
}

/// The thing a shot at a marker or a volume hits.
fn thing_at(pass: &Pass<'_>, target: &FormKey) -> Option<FormKey> {
    let mut best: Option<(i32, &FormKey)> = None;
    for at in pass.placed.get(target)? {
        if !at.marker && at.trigger.is_none() {
            continue;
        }
        let reach = at.trigger.map_or(AT_MARKER, |r| r as i32);
        for (thing, places) in pass.placed {
            for place in places {
                if place.map != at.map || place.elevation != at.elevation {
                    continue;
                }
                let Ok(far) = HexGrid::lattice_distance(at.hex as i32, place.hex as i32) else {
                    continue;
                };
                if far <= reach
                    && best.is_none_or(|b| (far, thing) < b)
                    && crate::destruction::data_of(pass, thing).is_some()
                    && crate::destruction::waits(pass, thing)
                {
                    best = Some((far, thing));
                }
            }
        }
    }
    best.map(|(_, thing)| thing.clone())
}

/// A shot at one target.
struct Shot<'s> {
    shooter: &'s FormKey,
    weapon: Option<&'s FormKey>,
    target: &'s FormKey,
    harmless: bool,
    always_hits: bool,
    holds_fire: bool,
    shots: (u16, u16),
    bursts: Option<u16>,
    pause: (u32, u32),
}

/// Why nobody shoots at a person.
const MAY_BE_HURT: &str = "a weapon used at a person who may be hurt: the actor waits";

/// Whether the person has an `OnHit` block that a hit by `shooter` runs.
fn has_hit_block(pass: &Pass<'_>, person: &FormKey, shooter: &FormKey) -> bool {
    let module = &pass.module;
    base_of(pass, person)
        .and_then(|b| module.actors.get(&b)?.script.as_ref())
        .and_then(|s| module.scripts.get(s))
        .is_some_and(|s| {
            s.blocks.iter().any(|b| match &b.event {
                Event::OnHit { by: None } => true,
                Event::OnHit { by: Some(by) } => *by == RefExpr::Placed(shooter.clone()),
                _ => false,
            })
        })
}

/// The aim of a shot.
///
/// # Errors
///
/// The reason it is none: a person who may be hurt, or a target that stands
/// nowhere.
fn aim_at(pass: &Pass<'_>, shot: &Shot<'_>) -> Result<Aim, &'static str> {
    let animation = animation(pass, shot.shooter, shot.weapon);
    let burst = animation == animation::BURST;
    let volley = if burst { (1, 1) } else { shot.shots };
    let mut aim = Aim {
        spots: Vec::new(),
        person: None,
        animation,
        volley,
        bursts: shot.bursts,
        pause: shot.pause,
        breaks: None,
        strikes: None,
    };
    let person = is_player(pass, shot.target) || is_critter(pass, shot.target);
    if person {
        if shot.always_hits && has_hit_block(pass, shot.target, shot.shooter) {
            aim.strikes = Some(Strike {
                by: shot.shooter.clone(),
                holds_fire: shot.holds_fire,
            });
        } else if !shot.harmless {
            return Err(MAY_BE_HURT);
        }
        aim.person = Some(if is_player(pass, shot.target) {
            RunTarget::Player
        } else {
            RunTarget::Ref(shot.target.clone())
        });
        return Ok(aim);
    }
    for object in pass.placed.get(shot.target).into_iter().flatten() {
        if object.kind == PlacedKind::Critter {
            continue;
        }
        let at = HexAt {
            elevation: object.elevation,
            hex: object.hex,
        };
        aim.spots.push((object.map.clone(), at));
    }
    if aim.spots.is_empty() {
        return Err("a weapon used at something the slice does not place: the actor waits");
    }
    let damage = shot
        .weapon
        .and_then(|w| pass.source.weapons.get(w))
        .map_or(0, |w| w.damage);
    let hit = if crate::destruction::data_of(pass, shot.target).is_some() {
        Some(shot.target.clone())
    } else {
        thing_at(pass, shot.target)
    };
    if !shot.harmless
        && damage > 0
        && let Some(hit) = hit
    {
        let each = if burst { i32::from(shot.shots.1) } else { 1 };
        aim.breaks = Some((hit, damage.saturating_mul(each)));
    }
    Ok(aim)
}

/// The aim of a package that uses a weapon.
///
/// # Errors
///
/// The reason the actor waits instead.
pub(crate) fn aim(
    pass: &Pass<'_>,
    references: &[FormKey],
    package: &Package,
) -> Result<Aim, &'static str> {
    let shooting = package
        .shooting
        .as_ref()
        .ok_or("a weapon used at no target: the actor waits")?;
    let shooter = references
        .first()
        .ok_or("a weapon used by nobody: the actor waits")?;
    let target = match &shooting.target {
        Target::Ref(r) | Target::Object(r) => r.clone(),
        Target::LinkedRef => references
            .iter()
            .find_map(|r| crate::actor_state::linked_of(pass, r))
            .ok_or("a weapon used at a linked reference there is none of: the actor waits")?,
        Target::ObjectType(_) => {
            return Err("a weapon used at a kind of thing: the actor waits");
        }
    };
    let weapon = match &package.target {
        Some(Target::Object(w) | Target::Ref(w)) if pass.source.weapons.contains_key(w) => Some(w),
        _ => None,
    };
    aim_at(
        pass,
        &Shot {
            shooter,
            weapon,
            target: &target,
            harmless: shooting.harmless,
            always_hits: shooting.always_hits,
            holds_fire: shooting.holds_fire,
            shots: shooting.shots,
            bursts: shooting.bursts,
            pause: shooting.pause,
        },
    )
}

/// Whether a `UseWeapon` call always hits, and holds its fire.
fn sure(call: &Call) -> (bool, bool) {
    let set = |at: usize| matches!(call.args.get(at), Some(Expr::Int(v)) if *v != 0);
    (set(4), set(6))
}

/// What a `UseWeapon` call names: the weapon, the target, the bursts and
/// whether it does no damage.
pub fn asked(call: &Call) -> Option<(Option<FormKey>, FormKey, u16, bool)> {
    if !matches!(&call.func, Func::Known(id) if id.name() == "UseWeapon") {
        return None;
    }
    let weapon = match call.args.first() {
        Some(Expr::Form(form)) => Some(form.clone()),
        _ => None,
    };
    let Some(Expr::Ref(RefExpr::Placed(target))) = call.args.get(2) else {
        return None;
    };
    let int = |at: usize| match call.args.get(at) {
        Some(Expr::Int(v)) => *v,
        _ => 0,
    };
    let bursts = u16::try_from(int(3).clamp(1, crate::actor_state::SHOT_UNIT - 1)).unwrap_or(1);
    Some((weapon, target.clone(), bursts, int(7) != 0))
}

/// Lists the shots scripts ask of an actor (`Module::shots`) and returns
/// the things shots of scripts and packages break.
pub(crate) fn compile(pass: &mut Pass<'_>, contexts: &[Context]) -> BTreeSet<FormKey> {
    let mut found: BTreeMap<(FormKey, Option<FormKey>, FormKey, u16, bool), Aim> = BTreeMap::new();
    for context in unplaced_contexts(pass).iter().chain(contexts) {
        for call in &Found::of(context).calls {
            let Some((weapon, target, bursts, harmless)) = asked(call) else {
                continue;
            };
            for shooter in named(pass, context, call.on.as_ref().unwrap_or(&RefExpr::SelfRef)) {
                if !is_critter(pass, &shooter) {
                    continue;
                }
                let shot = Shot {
                    shooter: &shooter,
                    weapon: weapon.as_ref(),
                    target: &target,
                    harmless,
                    always_hits: sure(call).0,
                    holds_fire: sure(call).1,
                    shots: (1, 1),
                    bursts: Some(bursts),
                    pause: (CALL_PAUSE, CALL_PAUSE),
                };
                if let Ok(aim) = aim_at(pass, &shot) {
                    let key = (shooter, weapon.clone(), target.clone(), bursts, harmless);
                    found.insert(key, aim);
                }
            }
        }
    }
    pass.module.shots = found
        .into_iter()
        .map(
            |((shooter, weapon, target, _, harmless), aim)| ScriptedShot {
                shooter,
                weapon,
                target,
                harmless,
                aim,
            },
        )
        .collect();
    pass.module.strikers = strikers(pass);
    for (person, by) in pass.module.strikers.clone() {
        for reference in by.iter().chain([&person]) {
            crate::actor_state::need_ref(pass, reference, RefUses::PACKAGE);
        }
    }
    report_waiting(pass);
    let slots = pass.module.runs.values().flat_map(|run| &run.slots);
    slots
        .filter_map(|slot| slot.aim.as_ref())
        .chain(pass.module.shots.iter().map(|s| &s.aim))
        .filter_map(|aim| aim.breaks.as_ref().map(|(r, _)| r.clone()))
        .collect()
}

/// Who shoots at whom so that his `OnHit` blocks run.
fn strikers(pass: &Pass<'_>) -> BTreeMap<FormKey, Vec<FormKey>> {
    let mut found: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    let slots = pass.module.runs.values().flat_map(|run| &run.slots);
    for aim in slots
        .filter_map(|slot| slot.aim.as_ref())
        .chain(pass.module.shots.iter().map(|s| &s.aim))
    {
        if let (Some(strike), Some(RunTarget::Ref(person))) = (&aim.strikes, &aim.person) {
            let by = found.entry(person.clone()).or_default();
            by.insert(strike.by.clone());
        }
    }
    found
        .into_iter()
        .map(|(person, by)| (person, by.into_iter().collect()))
        .collect()
}

/// Names the packages whose shooter waits because the person shot at may be
/// hurt.
fn report_waiting(pass: &mut Pass<'_>) {
    let waiting: BTreeSet<String> = pass
        .module
        .runs
        .values()
        .flat_map(|run| &run.slots)
        .filter(|slot| slot.fallback.as_deref() == Some(MAY_BE_HURT))
        .map(|slot| {
            let package = pass.module.packages.get(&slot.package);
            package.map_or_else(|| slot.package.to_string(), |p| p.editor_id.clone())
        })
        .collect();
    if waiting.is_empty() {
        return;
    }
    let names: Vec<String> = waiting.into_iter().collect();
    pass.diag(Diag::warning(
        Category::ShotWaits,
        format!(
            "{} packages shoot at a person who may be hurt; the shooter waits: {}",
            names.len(),
            names.join(", ")
        ),
    ));
}

/// The player's reference or base.
fn is_player(pass: &Pass<'_>, form: &FormKey) -> bool {
    crate::packages::is_player(pass, form)
}
