//! The AI package runner's input (spec 7, task T6).
//!
//! [`compile`] makes one [`ActorRun`] per actor base placed in the slice
//! (`Module::runs`), and the team list (`Module::teams`):
//!
//! - **Slots** (spec 7.2, 7.3): the base's packages in `PKID` order, each
//!   with its runner (Travel, Sandbox, Follow, Guard, Wait), its schedule,
//!   its condition folded for the actor as the subject (spec 4.2's static
//!   terms), "always run" (general flag [`ALWAYS_RUN`], checked against the
//!   real packages: see the module's report) and its places. A type no
//!   runner covers (flee, use weapon, unknown), a location the slice cannot
//!   resolve, or a follow without a target is a counted fallback: the
//!   actor waits where it is ([`Category::PackageFallback`]). Eat and Sleep
//!   travel to their place and stand: their furniture action is gap F
//!   ([`Category::FurnitureAction`]).
//! - **Places** (spec 7.3, "Locations to hexes"): near a reference, on the
//!   map that reference is placed on; in a cell, on each map holding the
//!   cell's placed references (a cell of a source split into districts is
//!   on several), anchored at the actor's own hex when it stands there; near the editor location, the actor's own hex; near the
//!   current location, where it stands; the linked reference's hex; near
//!   the player's reference, wherever the player stands. The
//!   radius is `ceil(radius / u)` hexes at the map's own spacing `u`
//!   (`SimConfig::units_per_hex_on`; at least 10 for a whole cell on any
//!   map).
//!   Sandbox candidates: up to 16 walkable hexes within the radius in the
//!   anchor's component, open ones only when there are any (all six
//!   neighbours walkable: a talk reaches a person there from every side),
//!   sorted by distance then hex, spread evenly ([`sample`]), from the map
//!   stage's walkable masks
//!   (`SimSlice::walkable`). A sandbox with no wandering
//!   ([`SANDBOX_NO_WANDERING`]) has the anchor as its only candidate;
//!   without the masks the anchor is the only candidate
//!   ([`Category::NoWalkable`]).
//! - **Patrols** (spec 7.3): a patrol follows the chain of linked
//!   references from its start (its location's reference, else the
//!   actor's own linked reference), each once, looping where the chain
//!   loops back (to its first point when it ends); the points on each map
//!   are the place's `patrol`. What the references of the chain carry
//!   (`XPRD`: a wait, a script, a topic) is the place's `patrol_points`. A
//!   chain that runs a script or says a topic on a map and does not start
//!   over ([`crate::ir::Package::patrol_once`]) ends at its last point
//!   ([`PatrolEnd`]), and may have one point only.
//! - **Combat** (spec 7.5, owner decision 11): hostile to the player when
//!   aggression is at least 1 and a faction is an enemy of `PlayerFaction`
//!   (either side's relation), or aggression is at least 2 and no faction
//!   is a friend or ally of it, or the placement index marks it hostile;
//!   the team is the first of `SimConfig::team_factions` the actor is a
//!   member of (the town's own faction: all its members one team), else
//!   the non-crime faction (no "crime" in its editor id and no crime
//!   tracking) with the most relations, so townsfolk share a team and
//!   raiders share another.
//! - **Presence** (spec 7.6, owner decision 5): the maps holding a named
//!   actor, its presence copies included, when there is more than one, or
//!   when its own reference stands on no map of the layer (only copies of
//!   it do: its home is not built); a place on a map with no copy is
//!   dropped with a note. Such an actor gets the shared dead global
//!   ([`actor_sub::DEAD`]) and, per slot, one presence row per map
//!   ([`crate::ir::SlotPresence`], [`presence_rows`]), with its idle rows
//!   (no slot selected) on [`crate::ir::ActorRun::idle`]. A slot puts the
//!   actor on the maps of its places when its location is a fixed spot (a
//!   reference other than the player, a cell, the linked reference, a
//!   placed object), the same for a dialogue package with such a
//!   location, on the maps its target stands on for a dialogue package
//!   with no location aimed at another actor, on its home map for "near
//!   the editor location", and on its home map alone otherwise (a follow, a wait, a fallback, "near
//!   the current location", "near the player"; with no home, nowhere). A
//!   row on a map where the slot puts it is `here`, with the hex an
//!   instance not yet shown takes at map entry (the place's first sandbox
//!   candidate, fixed hex or first patrol point, else where the instance
//!   was placed) and, off the home map, the door it appears on while
//!   watched (the first door on the shortest door path back home,
//!   [`first_door`]); a row elsewhere has the first door on the shortest
//!   door path to the nearest map where the slot puts it. The door paths
//!   run over every entry of [`crate::ir::SimSlice::exits`], teleport doors
//!   and hub exits alike, through maps with no copy too. Such an actor
//!   takes no hub exit place ([`hub_exit_places`]): its rows do that work.
//!   The districts of a split source are maps like any other: a place or
//!   target in another district needs the map stage's presence copy there,
//!   and a package target named by its base prefers a reference on the
//!   actor's own maps.
//! - **Hubs** (contracts 12.6): the pockets and interiors of a town-map hub
//!   are maps like any other, each reference on the pocket owning its
//!   level. A town-map exit of a hub map is listed in
//!   [`crate::ir::SimSlice::exits`] with a door key starting
//!   [`HUB_EXIT_PREFIX`] (`hub:<crossing label or door reference>`), its
//!   hex, and the map it crosses to. A slot that needs a place and has none
//!   on a map the actor stands on, while one of its places is on a map
//!   such an exit there leads to, gets a place on the actor's map at that
//!   exit ([`hub_exit_places`], on the actor's home map only): the actor
//!   walks up to the former ramp and, there, hides (`set_obj_visibility`)
//!   until the slot ends; then it shows again on that exit and resumes its
//!   routine. Its places on other maps get the exit there that leads back
//!   home ([`crate::ir::Place::arrive`]): the map stage's presence copy
//!   there (written hidden) moves to that hex and shows itself when the
//!   slot starts on its map, walks its place as usual, and hides when the
//!   slot ends. Without a copy the actor is simply away while the slot
//!   holds. Teleport doors' entries (any other key) change no package of
//!   an actor without copies. An actor with copies goes by its presence
//!   rows instead (above), over hub exits and teleport doors alike.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vault_formats::geometry::HexGrid;

use crate::build::Pass;
use crate::cond;
use crate::diag::{Category, Diag};
use crate::ir::{
    ActorRun, Anchor, Combat, FormKey, Global, GlobalPurpose, HexAt, Location, Package,
    PackageKind, PatrolEnd, PatrolPoint, Place, PlacedKind, PlacedObject, RunSlot, RunTarget,
    Runner, SimId, SimKind, SlotPresence, Target, VarTy, actor_sub, global_name,
};

/// `PKDT` general flag "always run": run rather than walk. Measured on the
/// Fallout 3 master: set on 432 of 3,266 packages, mostly travel (222),
/// follow (37), guard and patrol, and on editor ids that say rush, flee,
/// hurry or follow; plausible.
pub const ALWAYS_RUN: u32 = 0x0000_2000;

/// `PKDT` general flag "once per day": a package that has completed is not
/// selected again until the next game day, so the actor moves on to its
/// next package (a switch, which runs the change event scenes chain on: a
/// robot's walk to the cake completes, the next package takes over, and
/// its change event moves the quest on). Measured on the Fallout 3 master:
/// set on 286 of 3,266 packages, mostly dialogue (172) and travel (52).
pub const ONCE_PER_DAY: u32 = 0x0000_0400;

/// The global of an actor base's once-per-day slot `slot`
/// ([`actor_sub::ONCE_A_DAY`]).
pub fn once_a_day_global(base: &FormKey, slot: usize) -> SimId {
    SimId::new(
        SimKind::Actor,
        base.clone(),
        actor_sub::ONCE_A_DAY + slot as u32,
    )
}

/// `PKDT` general flag "must reach location": recorded, not used (the
/// runner always walks to its goal).
pub const MUST_REACH_LOCATION: u32 = 0x0000_0002;

/// Most sandbox candidates per place.
pub const CANDIDATES: usize = 16;

/// Source units per hex (contracts section 4: a hex is half a floor
/// square of 140 units).
pub const UNITS_PER_HEX: i32 = 70;

/// The fewest hexes of a place that is a whole cell (`InCell`), on any
/// map whatever its spacing.
pub const WHOLE_CELL_HEXES: u32 = 10;

/// Hexes of a radius in source units: `ceil(radius / 70)`.
pub fn radius_hexes(radius: i32) -> u32 {
    radius_hexes_at(radius, f64::from(UNITS_PER_HEX))
}

/// Hexes of a radius in source units on a map of `units` source units per
/// hex (`units_per_hex`): `ceil(radius / units)`. At 70 it is
/// [`radius_hexes`], integer for integer.
pub fn radius_hexes_at(radius: i32, units: f64) -> u32 {
    if units == f64::from(UNITS_PER_HEX) || !(units.is_finite() && units > 0.0) {
        return u32::try_from(radius.max(0))
            .unwrap_or(0)
            .div_ceil(UNITS_PER_HEX as u32);
    }
    (f64::from(radius.max(0)) / units).ceil() as u32
}

/// Samples up to [`CANDIDATES`] walkable hexes within `radius` of `anchor`
/// in its component (spec 7.3): a breadth-first walk over the walkable
/// hexes from the anchor (or from the nearest walkable hex within the
/// radius when the anchor is not walkable), the hexes found sorted by
/// distance to the anchor and then by number, and 16 of them taken evenly
/// spread (the i-th at i·n/16 of n; all when n is 16 or fewer), so the
/// anchor comes first. Deterministic.
///
/// Only open hexes are sampled when there are any: hexes whose six
/// neighbours are all walkable (the anchor itself is always kept). A
/// person standing beside something that blocks (a wall, a desk) can be
/// out of reach of a talk from the far side: the engine's talk checks a
/// line of fire sampled every 32 pixels (SPEC-007 §3.11.1), which can step
/// past a person on the next hex onto the blocker behind them, and the
/// talk then ends in "You cannot get there." A place with no open hex
/// samples all of its walkable hexes, as before.
pub fn sample(anchor: u32, radius: u32, walkable: &BTreeSet<u32>) -> Vec<u32> {
    let distance = |a: u32, b: u32| {
        HexGrid::lattice_distance(a as i32, b as i32).map_or(u32::MAX, |d| d.max(0) as u32)
    };
    let start = if walkable.contains(&anchor) {
        Some(anchor)
    } else {
        walkable
            .iter()
            .copied()
            .filter(|h| distance(anchor, *h) <= radius)
            .min_by_key(|h| (distance(anchor, *h), *h))
    };
    let Some(start) = start else {
        return Vec::new();
    };
    let mut seen: BTreeSet<u32> = BTreeSet::from([start]);
    let mut queue: VecDeque<u32> = VecDeque::from([start]);
    let mut found: Vec<(u32, u32)> = Vec::new();
    while let Some(hex) = queue.pop_front() {
        found.push((distance(anchor, hex), hex));
        for orientation in 0..6u8 {
            let Ok(Some(next)) = HexGrid::neighbor(hex as i32, orientation) else {
                continue;
            };
            let next = next as u32;
            if walkable.contains(&next) && distance(anchor, next) <= radius && seen.insert(next) {
                queue.push_back(next);
            }
        }
    }
    found.sort_unstable();
    let open = |hex: u32| {
        (0..6u8).all(|orientation| {
            matches!(HexGrid::neighbor(hex as i32, orientation),
                Ok(Some(next)) if walkable.contains(&(next as u32)))
        })
    };
    if found.iter().any(|&(_, h)| h != anchor && open(h)) {
        found.retain(|&(_, h)| h == anchor || open(h));
    }
    // Evenly spread: the i-th of the most is the hex at i·n/16 (all of
    // them when there are no more than that).
    let n = found.len();
    let take = n.min(CANDIDATES);
    (0..take).map(|i| found[i * n / take].1).collect()
}

/// The sandbox type-specific flag "no wandering" (`PKDT` type flags
/// `0x20`; beside it `0x01` no eating, `0x02` no sleeping, `0x04` no
/// conversation, `0x08` no idle markers, `0x10` no furniture). A sandbox
/// with it keeps its actor at its own place: its only candidate is the
/// anchor hex.
///
/// The bits are "no ..." flags, as measured on both masters: the default
/// sandboxes have 0, `...NoSleep` 0x02, `...NoSleepNoWander` 0x22,
/// `...NoSleepNoWanderNoConv` 0x26 and `DefaultSandboxNoMove...` 0x3F.
/// (`fnv_esm::PackageData`'s `SANDBOX_ALLOW_*` names read them the other
/// way round; nothing acts on those names.)
pub const SANDBOX_NO_WANDERING: u16 = 0x20;

/// Whether a sandbox with these type-specific flags moves its actor
/// around its place ([`SANDBOX_NO_WANDERING`] clear).
#[must_use]
pub fn sandbox_wanders(type_flags: u16) -> bool {
    type_flags & SANDBOX_NO_WANDERING == 0
}

/// The door key prefix of a hub's town-map exit in
/// [`crate::ir::SimSlice::exits`] (module notes, "Hubs").
pub const HUB_EXIT_PREFIX: &str = "hub:";

/// The radius, in hexes, of a place at a hub's exit.
pub const HUB_EXIT_RADIUS: u32 = 1;

/// The hub exit hex of `map` leading to `to` nearest `from`, ties to the
/// lower hex.
fn hub_exit(
    exits: &BTreeMap<String, Vec<(FormKey, HexAt, String)>>,
    map: &str,
    to: &str,
    from: Option<u32>,
) -> Option<HexAt> {
    exits
        .get(map)?
        .iter()
        .filter(|(door, _, dest)| door.0.starts_with(HUB_EXIT_PREFIX) && dest == to)
        .min_by_key(|(_, at, _)| {
            (
                from.map_or(0, |f| {
                    HexGrid::lattice_distance(f as i32, at.hex as i32).unwrap_or(i32::MAX)
                }),
                at.hex,
            )
        })
        .map(|(_, at, _)| *at)
}

/// The vanish-at-the-exit rule (module notes, "Hubs"). On the actor's
/// `home` map (where its own reference, not a presence copy, stands), a
/// slot that needs a place and has none there, while one of its places is
/// on a map a hub exit of home leads to, gets a place at that exit (the
/// exit hex nearest the actor, ties to the lower hex, radius
/// [`HUB_EXIT_RADIUS`], [`Place::exit_to`] the map): the actor walks there
/// and hides. Each of the slot's places on another map then gets
/// [`Place::arrive`], the hub exit there leading back home (nearest the
/// place's own hex when it has a fixed one): a presence copy there shows
/// itself on it. Returns how many exit places it added.
fn hub_exit_places(
    exits: &BTreeMap<String, Vec<(FormKey, HexAt, String)>>,
    objects: &[PlacedObject],
    slot: &mut RunSlot,
) -> usize {
    if !needs_place(slot.runner) || slot.places.is_empty() {
        return 0;
    }
    let Some(home) = objects.iter().find(|o| !o.presence) else {
        return 0;
    };
    if slot.places.iter().any(|p| p.map == home.map) {
        return 0;
    }
    let Some((to, at)) = slot.places.iter().find_map(|place| {
        hub_exit(exits, &home.map, &place.map, Some(home.hex)).map(|at| (place.map.clone(), at))
    }) else {
        return 0;
    };
    for place in &mut slot.places {
        let fixed = match &place.anchor {
            Anchor::Hex(h) => Some(h.hex),
            _ => None,
        };
        place.arrive = hub_exit(exits, &place.map, &home.map, fixed);
    }
    slot.places.push(Place {
        map: home.map.clone(),
        anchor: Anchor::Hex(at),
        radius: HUB_EXIT_RADIUS,
        candidates: Vec::new(),
        patrol: Vec::new(),
        patrol_loop: 0,
        patrol_points: Vec::new(),
        patrol_end: PatrolEnd::Loop,
        exit_to: Some(to),
        arrive: None,
    });
    slot.places.sort_by(|a, b| a.map.cmp(&b.map));
    1
}

/// Adds the actors' runs, the teams and the presence copies.
pub fn compile(pass: &mut Pass<'_>) {
    let dynamic = crate::dialogue::dynamic_factions(pass);
    let player_faction = pass
        .source
        .factions
        .iter()
        .find(|(_, f)| {
            f.editor_id
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case("PlayerFaction"))
        })
        .map(|(k, _)| k.clone());
    let actors: Vec<FormKey> = pass
        .module
        .actors
        .values()
        .filter(|a| !a.placements.is_empty())
        .map(|a| a.base.clone())
        .collect();
    let walkable: BTreeMap<(String, u8), BTreeSet<u32>> = pass
        .slice
        .walkable
        .iter()
        .flat_map(|(map, masks)| {
            masks.iter().map(move |m| {
                (
                    (map.clone(), m.elevation),
                    m.hexes.iter().copied().collect(),
                )
            })
        })
        .collect();
    let mut no_walk: BTreeSet<String> = BTreeSet::new();
    let mut teams: BTreeSet<FormKey> = BTreeSet::new();
    let script_packages = crate::package_bus::script_packages(pass);
    for base in actors {
        let facts = crate::dialogue::facts(pass, &base, &dynamic);
        let actor = pass.module.actors[&base].clone();
        // Where the actor stands: its placements, copies included.
        let mut objects: Vec<PlacedObject> = actor
            .placements
            .iter()
            .flat_map(|r| pass.placed.get(r).cloned().unwrap_or_default())
            .collect();
        objects.sort();
        let maps: BTreeSet<String> = objects.iter().map(|o| o.map.clone()).collect();
        let named = actor.placements.len() == 1;
        let mut slots = Vec::new();
        for package_id in &actor.packages {
            let Some(package) = pass.module.packages.get(package_id).cloned() else {
                continue;
            };
            let slot = slot(
                pass,
                &actor.base,
                &package,
                &objects,
                &facts,
                &walkable,
                &mut no_walk,
            );
            slots.push(slot);
        }
        // The script packages other code gives the actor
        // (`AddScriptPackage`, `crate::package_bus`) that are not in its own
        // list: selected only while a script holds one.
        for package_id in script_packages.get(&base).into_iter().flatten() {
            if actor.packages.contains(package_id) {
                continue;
            }
            let Some(package) = pass.module.packages.get(package_id).cloned() else {
                continue;
            };
            let mut slot = slot(
                pass,
                &actor.base,
                &package,
                &objects,
                &facts,
                &walkable,
                &mut no_walk,
            );
            slot.script_only = true;
            slots.push(slot);
        }
        // A place on another pocket of a town-map hub ends at the exit
        // that crosses there (module notes, "Hubs"); an actor with copies
        // goes by its presence rows instead (module notes, "Presence").
        // Copied: a named actor on more than one map, or one whose own
        // reference stands on no map of the layer (only copies of it do).
        let copied = named && (maps.len() > 1 || objects.iter().all(|o| o.presence));
        for slot in slots.iter_mut().filter(|_| !copied) {
            let added = hub_exit_places(&pass.slice.exits, &objects, slot);
            if added > 0 {
                pass.module.diagnostics.push(
                    Diag::note(
                        Category::LocationOutsideSlice,
                        format!(
                            "{added} place(s) on another pocket of the hub: the actor walks to \
                             the exit that crosses there and vanishes until the package ends"
                        ),
                    )
                    .owned_by(&slot.package)
                    .about(actor.editor_id.clone().unwrap_or_default()),
                );
            }
        }
        // Places on a map with no copy of the actor.
        for slot in &mut slots {
            let before = slot.places.len();
            slot.places.retain(|p| maps.contains(&p.map));
            if slot.places.len() < before {
                let dropped = before - slot.places.len();
                pass.module.diagnostics.push(
                    Diag::warning(
                        Category::LocationOutsideSlice,
                        format!("{dropped} place(s) on a map where the actor has no copy; dropped"),
                    )
                    .owned_by(&slot.package)
                    .about(actor.editor_id.clone().unwrap_or_default()),
                );
                if slot.places.is_empty() && slot.fallback.is_none() && needs_place(slot.runner) {
                    slot.fallback = Some("its place is on a map without a copy".into());
                    slot.runner = Runner::Wait;
                }
            }
        }
        // Where each slot puts an actor with copies, map by map.
        let mut idle = Vec::new();
        if copied && !maps.is_empty() {
            for slot in &mut slots {
                slot.presence = presence_rows(pass, Some(slot), &objects, &maps);
            }
            // An actor no package takes from home is only ever there, and
            // one with several placements has no one map it was seen on.
            let home = objects.iter().find(|o| !o.presence).map(|o| &o.map);
            let away = slots.iter().any(|slot| {
                slot.presence
                    .iter()
                    .any(|row| row.here && !row.stays && Some(&row.map) != home)
            });
            if !away || actor.placements.len() != 1 {
                for row in slots.iter_mut().flat_map(|slot| &mut slot.presence) {
                    row.stays = false;
                }
            }
            idle = presence_rows(pass, None, &objects, &maps);
        }
        let combat = combat(pass, &actor.base, &objects, player_faction.as_ref());
        teams.extend(combat.team.clone());
        let presence: Vec<String> = if copied && !maps.is_empty() {
            maps.iter().cloned().collect()
        } else {
            Vec::new()
        };
        if !presence.is_empty() {
            let name = actor.editor_id.clone().unwrap_or_default();
            pass.diag(
                Diag::note(
                    Category::PresenceCopy,
                    format!(
                        "present on {} maps: {}",
                        presence.len(),
                        presence.join(", ")
                    ),
                )
                .owned_by(&SimId::of(SimKind::Actor, &base))
                .about(name.clone()),
            );
            if named && let Some(reference) = actor.placements.first() {
                let id = SimId::new(SimKind::Ref, reference.clone(), actor_sub::DEAD);
                pass.module.globals.entry(id.clone()).or_insert(Global {
                    id,
                    purpose: GlobalPurpose::Actor,
                    name: global_name(&format!("{name}_DEAD")),
                    ty: VarTy::Int,
                    initial: 0,
                });
            }
        }
        // The day a once-per-day slot last completed.
        for (i, slot) in slots.iter().enumerate() {
            if slot.once_a_day && slot.fallback.is_none() && !slot.script_only {
                let id = once_a_day_global(&base, i);
                let label = actor.editor_id.clone().unwrap_or_else(|| base.to_string());
                pass.module.globals.entry(id.clone()).or_insert(Global {
                    id,
                    purpose: GlobalPurpose::Runtime,
                    name: global_name(&format!("{label}_DAY{i}")),
                    ty: VarTy::Int,
                    initial: 0,
                });
            }
        }
        pass.module.runs.insert(
            base.clone(),
            ActorRun {
                base: base.clone(),
                slots,
                combat,
                factions: actor.factions.iter().map(|(f, _)| f.clone()).collect(),
                presence,
                idle,
            },
        );
    }
    for map in no_walk {
        pass.diag(
            Diag::warning(
                Category::NoWalkable,
                format!(
                    "no walkable hex near a sandbox anchor on map {map} (or no walkable data): \
                     the anchor is its only candidate"
                ),
            )
            .about(map),
        );
    }
    pass.module.teams = teams.into_iter().collect();
    for wanted in &pass.config.team_factions {
        let known = pass.source.factions.values().any(|f| {
            f.editor_id
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(wanted))
        });
        if !known {
            pass.diag(
                Diag::warning(
                    Category::UnknownTeamFaction,
                    "a configured team faction is not a faction of the plugin list; ignored",
                )
                .about(wanted.clone()),
            );
        }
    }
}

/// The first team number (spec 7.5): the faction `module.teams[i]` is team
/// `TEAM_BASE + i`, above the player's 0 and the map stage's hostile (66)
/// and friendly (99) defaults.
pub const TEAM_BASE: i32 = 100;

/// The team number of an actor base: its faction's place in
/// `Module::teams`, from [`TEAM_BASE`]; `None` when it has no team.
pub fn team_number(module: &crate::ir::Module, base: &FormKey) -> Option<i32> {
    let team = module.runs.get(base)?.combat.team.as_ref()?;
    let index = module.teams.iter().position(|t| t == team)?;
    Some(TEAM_BASE + i32::try_from(index).ok()?)
}

fn needs_place(runner: Runner) -> bool {
    matches!(runner, Runner::Travel | Runner::Sandbox | Runner::Guard)
}

/// The player's reference (`PlayerRef`, local id `0x14` of the first
/// plugin) or base (`Player`, `0x07`).
fn is_player(pass: &Pass<'_>, form: &FormKey) -> bool {
    let first = pass
        .source
        .plugins
        .first()
        .map(String::as_str)
        .unwrap_or("");
    form.as_str()
        .rsplit_once(':')
        .is_some_and(|(p, id)| p == first && (id == "000014" || id == "000007"))
}

/// A resolved location on one map: the map, the anchor, and its hex
/// when known.
type Spot = (String, Anchor, Option<HexAt>);

#[allow(clippy::too_many_arguments)]
fn slot(
    pass: &mut Pass<'_>,
    base: &FormKey,
    package: &Package,
    objects: &[PlacedObject],
    facts: &cond::Facts,
    walkable: &BTreeMap<(String, u8), BTreeSet<u32>>,
    no_walk: &mut BTreeSet<String>,
) -> RunSlot {
    let mut runner = package.kind.runner();
    let mut fallback: Option<String> = None;
    if runner == Runner::None {
        fallback = Some(format!("package type {:?} has no runner", package.kind));
        runner = Runner::Wait;
    }
    if matches!(package.kind, PackageKind::Eat | PackageKind::Sleep) {
        pass.diag(
            Diag::note(
                Category::FurnitureAction,
                format!(
                    "{:?}: travels to its place and stands (gap F)",
                    package.kind
                ),
            )
            .owned_by(&package.id)
            .about(format!("{:?}", package.kind)),
        );
    }
    // Places.
    let mut places: Vec<Place> = Vec::new();
    let own_hex = |map: &str| {
        objects.iter().find(|o| o.map == map).map(|o| HexAt {
            elevation: o.elevation,
            hex: o.hex,
        })
    };
    let actor_maps: BTreeSet<String> = objects.iter().map(|o| o.map.clone()).collect();
    let near_ref = |pass: &Pass<'_>, r: &FormKey| -> Vec<(String, Anchor, HexAt)> {
        pass.placed
            .get(r)
            .into_iter()
            .flatten()
            .map(|o| {
                let at = HexAt {
                    elevation: o.elevation,
                    hex: o.hex,
                };
                // A marker has no object: its hex is a constant.
                let anchor = if o.marker {
                    Anchor::Hex(at)
                } else {
                    Anchor::Ref(r.clone())
                };
                (o.map.clone(), anchor, at)
            })
            .collect()
    };
    let linked = objects
        .iter()
        .find_map(|o| o.linked_ref.clone())
        .or_else(|| {
            pass.module.actors[base]
                .placements
                .iter()
                .find_map(|r| pass.source.refs.get(r).and_then(|s| s.linked_ref.clone()))
        });
    let whole_cell = matches!(package.location, Some(Location::InCell { .. }));
    let resolved: Option<(Vec<Spot>, i32)> = match &package.location {
        None => None,
        // Near the player: wherever the player stands, on each of the
        // actor's maps.
        Some(Location::NearRef { r, radius }) if is_player(pass, r) => Some((
            actor_maps
                .iter()
                .map(|m| (m.clone(), Anchor::Player, None))
                .collect(),
            *radius,
        )),
        Some(Location::NearRef { r, radius }) => Some((
            near_ref(pass, r)
                .into_iter()
                .map(|(m, a, h)| (m, a, Some(h)))
                .collect(),
            *radius,
        )),
        Some(Location::InCell { cell, radius }) => {
            let mut on: BTreeMap<String, HexAt> = BTreeMap::new();
            for (reference, placed) in pass.placed {
                if pass
                    .source
                    .refs
                    .get(reference)
                    .and_then(|r| r.cell.as_ref())
                    == Some(cell)
                {
                    for o in placed {
                        on.entry(o.map.clone()).or_insert(HexAt {
                            elevation: o.elevation,
                            hex: o.hex,
                        });
                    }
                }
            }
            let list = on
                .into_iter()
                .map(|(map, hex)| match own_hex(&map) {
                    Some(own) => (map, Anchor::Editor, Some(own)),
                    None => (map, Anchor::Hex(hex), Some(hex)),
                })
                .collect();
            Some((list, *radius))
        }
        Some(Location::NearEditor { radius }) => Some((
            actor_maps
                .iter()
                .map(|m| (m.clone(), Anchor::Editor, own_hex(m)))
                .collect(),
            *radius,
        )),
        Some(Location::NearCurrent { radius }) => Some((
            actor_maps
                .iter()
                .map(|m| (m.clone(), Anchor::Current, None))
                .collect(),
            *radius,
        )),
        Some(Location::AtPackageLocation) => Some((
            actor_maps
                .iter()
                .map(|m| (m.clone(), Anchor::Current, None))
                .collect(),
            0,
        )),
        Some(Location::NearLinkedRef { radius }) => Some((
            linked
                .iter()
                .flat_map(|r| near_ref(pass, r))
                .map(|(m, a, h)| (m, a, Some(h)))
                .collect(),
            *radius,
        )),
        Some(Location::ObjectId(form)) => {
            // The placed references of that base on the actor's maps.
            let mut list = Vec::new();
            for (reference, placed) in pass.placed {
                for o in placed {
                    if o.base.as_ref() == Some(form) && actor_maps.contains(&o.map) {
                        list.push((
                            o.map.clone(),
                            Anchor::Ref(reference.clone()),
                            Some(HexAt {
                                elevation: o.elevation,
                                hex: o.hex,
                            }),
                        ));
                    }
                }
            }
            list.dedup_by(|a, b| a.0 == b.0);
            Some((list, 0))
        }
        Some(Location::ObjectType(_)) => Some((Vec::new(), 0)),
    };
    if let Some((list, radius)) = &resolved {
        for (map, anchor, at) in list {
            // Each map converts at its own spacing; a whole cell is at
            // least 10 hexes on any map.
            let mut hexes = radius_hexes_at(*radius, pass.config.units_per_hex_on(map));
            if whole_cell {
                hexes = hexes.max(WHOLE_CELL_HEXES);
            }
            let candidates = match (runner, at) {
                (Runner::Sandbox, Some(at)) if !sandbox_wanders(package.type_flags) => {
                    vec![*at]
                }
                (Runner::Sandbox, Some(at)) => {
                    let found: Vec<HexAt> = walkable
                        .get(&(map.clone(), at.elevation))
                        .map(|mask| sample(at.hex, hexes, mask))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|hex| HexAt {
                            elevation: at.elevation,
                            hex,
                        })
                        .collect();
                    if found.is_empty() {
                        no_walk.insert(map.clone());
                        vec![*at]
                    } else {
                        found
                    }
                }
                _ => Vec::new(),
            };
            places.push(Place {
                map: map.clone(),
                anchor: anchor.clone(),
                radius: hexes,
                candidates,
                patrol: Vec::new(),
                patrol_loop: 0,
                patrol_points: Vec::new(),
                patrol_end: PatrolEnd::Loop,
                exit_to: None,
                arrive: None,
            });
        }
    }
    places.sort_by(|a, b| a.map.cmp(&b.map));
    places.dedup_by(|a, b| a.map == b.map);
    if package.kind == PackageKind::Patrol {
        let start = match &package.location {
            Some(Location::NearRef { r, .. }) if !is_player(pass, r) => Some(r.clone()),
            _ => linked.clone(),
        };
        if let Some(start) = start {
            patrol(pass, &start, &mut places, package);
        }
    }
    if needs_place(runner) && places.is_empty() && fallback.is_none() {
        fallback = Some(match &package.location {
            None => "no location".to_owned(),
            Some(l) => format!("location {l:?} is not placed in the slice"),
        });
        runner = Runner::Wait;
    }
    // Target.
    let target = match &package.target {
        Some(Target::Ref(r) | Target::Object(r)) if is_player(pass, r) => Some(RunTarget::Player),
        Some(Target::Ref(r)) => Some(RunTarget::Ref(r.clone())),
        // A placed reference of that base, one on a map the actor stands
        // on first (a source split into districts places the base on
        // several maps).
        Some(Target::Object(form)) => {
            let of_base = |on_actor_maps: bool| {
                pass.placed.iter().find(|(_, objs)| {
                    objs.iter().any(|o| {
                        o.base.as_ref() == Some(form)
                            && (!on_actor_maps || actor_maps.contains(&o.map))
                    })
                })
            };
            of_base(true)
                .or_else(|| of_base(false))
                .map(|(r, _)| RunTarget::Ref(r.clone()))
        }
        Some(Target::LinkedRef) => linked.map(RunTarget::Ref),
        Some(Target::ObjectType(_)) | None => None,
    };
    if runner == Runner::Follow && target.is_none() && fallback.is_none() {
        fallback = Some("a follow without a usable target".to_owned());
        runner = Runner::Wait;
    }
    if let Some(reason) = &fallback {
        pass.diag(
            Diag::warning(
                Category::PackageFallback,
                format!("{reason}: the actor waits"),
            )
            .owned_by(&package.id)
            .about(format!("{:?}", package.kind)),
        );
    }
    RunSlot {
        package: package.id.clone(),
        runner,
        kind: package.kind,
        run: package.flags & ALWAYS_RUN != 0,
        condition: cond::fold(&package.condition, facts),
        schedule: package.schedule,
        places,
        target,
        fallback,
        script_only: false,
        once_a_day: package.flags & ONCE_PER_DAY != 0,
        presence: Vec::new(),
    }
}

/// The radius, in hexes, within which an instance leaving by a door has
/// reached it (module notes, "Presence").
pub const DOOR_RADIUS: u32 = 1;

/// The first door on the shortest door path from `from` to the nearest map
/// of `targets` (module notes, "Presence"): a breadth-first walk over the
/// maps the entries of [`crate::ir::SimSlice::exits`] join (teleport doors
/// and hub exits alike, through maps with no copy too), neighbours in name
/// order; of `from`'s entries leading to the first map on that path, the
/// hex nearest `near`, ties to the lower hex. `None` when `from` is a
/// target or no path leads to one.
pub fn first_door(
    exits: &BTreeMap<String, Vec<(FormKey, HexAt, String)>>,
    from: &str,
    near: Option<u32>,
    targets: &BTreeSet<String>,
) -> Option<HexAt> {
    if targets.is_empty() || targets.contains(from) {
        return None;
    }
    // The first hop on the way to each map reached.
    let mut hop: BTreeMap<String, String> = BTreeMap::new();
    let mut queue: VecDeque<String> = VecDeque::from([from.to_owned()]);
    let mut seen: BTreeSet<String> = BTreeSet::from([from.to_owned()]);
    let mut found: Option<String> = None;
    while let Some(map) = queue.pop_front() {
        if targets.contains(&map) {
            found = hop.get(&map).cloned();
            break;
        }
        let next: BTreeSet<&String> = exits
            .get(&map)
            .into_iter()
            .flatten()
            .map(|(_, _, dest)| dest)
            .collect();
        for dest in next {
            if seen.insert(dest.clone()) {
                let first = if map == from {
                    dest.clone()
                } else {
                    hop[&map].clone()
                };
                hop.insert(dest.clone(), first);
                queue.push_back(dest.clone());
            }
        }
    }
    let to = found?;
    exits
        .get(from)?
        .iter()
        .filter(|(_, _, dest)| *dest == to)
        .min_by_key(|(_, at, _)| {
            (
                near.map_or(0, |f| {
                    HexGrid::lattice_distance(f as i32, at.hex as i32).unwrap_or(i32::MAX)
                }),
                at.hex,
            )
        })
        .map(|(_, at, _)| *at)
}

/// The maps a slot puts a presence actor on (module notes, "Presence"):
/// those of its places when its location is a fixed spot (a reference
/// other than the player, a cell, the linked reference, a placed object);
/// home for "near the editor location"; for a dialogue package with no
/// place, aimed at another actor, the maps that actor stands on; none
/// (home, by the caller) for a follow, a wait, a fallback, "near the
/// current location" and "near the player".
fn pinned(pass: &Pass<'_>, slot: &RunSlot, home: Option<&str>) -> BTreeSet<String> {
    // A dialogue package (a conversation or a force-greet, whatever runner
    // it has before `crate::conversation` gives it one) is where its
    // location is when it has one, else, aimed at another actor, where
    // that actor stands.
    let dialogue = slot.kind == PackageKind::Dialogue;
    if (!needs_place(slot.runner) && !dialogue) || slot.fallback.is_some() {
        return BTreeSet::new();
    }
    if dialogue && slot.places.is_empty() {
        return match &slot.target {
            Some(RunTarget::Ref(r)) if !is_player(pass, r) => pass
                .placed
                .get(r)
                .into_iter()
                .flatten()
                .filter(|o| !o.marker)
                .map(|o| o.map.clone())
                .collect(),
            _ => BTreeSet::new(),
        };
    }
    let maps = || slot.places.iter().map(|p| p.map.clone()).collect();
    match pass
        .module
        .packages
        .get(&slot.package)
        .and_then(|p| p.location.as_ref())
    {
        Some(Location::NearRef { r, .. }) if !is_player(pass, r) => maps(),
        Some(Location::InCell { .. } | Location::NearLinkedRef { .. } | Location::ObjectId(_)) => {
            maps()
        }
        Some(Location::NearEditor { .. }) => home
            .filter(|h| slot.places.iter().any(|p| p.map == *h))
            .map(|h| BTreeSet::from([h.to_owned()]))
            .unwrap_or_default(),
        _ => BTreeSet::new(),
    }
}

/// Whether a slot leaves the actor where it is: its package names no place,
/// or its current location (a wander, a force-greet of the player).
fn stays(pass: &Pass<'_>, slot: &RunSlot) -> bool {
    let dialogue = slot.kind == PackageKind::Dialogue;
    (needs_place(slot.runner) || dialogue)
        && slot.fallback.is_none()
        && pass
            .module
            .packages
            .get(&slot.package)
            .is_some_and(|p| matches!(p.location, None | Some(Location::NearCurrent { .. })))
}

/// One slot's presence rows (module notes, "Presence"), one per map of
/// `maps`; `slot` `None` for the actor's idle rows (no slot selected).
fn presence_rows(
    pass: &Pass<'_>,
    slot: Option<&RunSlot>,
    objects: &[PlacedObject],
    maps: &BTreeSet<String>,
) -> Vec<SlotPresence> {
    let exits = &pass.slice.exits;
    let home = objects.iter().find(|o| !o.presence).map(|o| o.map.clone());
    let mut targets = slot.map_or_else(BTreeSet::new, |s| pinned(pass, s, home.as_deref()));
    let stays = targets.is_empty() && slot.is_some_and(|s| stays(pass, s));
    if targets.is_empty() {
        targets.extend(home.clone());
    }
    let own = |map: &str| objects.iter().find(|o| o.map == map);
    let homes: BTreeSet<String> = home.iter().cloned().collect();
    maps.iter()
        .map(|map| {
            let near = own(map).map(|o| o.hex);
            if targets.contains(map) {
                let place = slot.and_then(|s| s.places.iter().find(|p| p.map == *map));
                let enter = place
                    .and_then(|p| {
                        p.candidates
                            .first()
                            .or_else(|| p.patrol.first())
                            .copied()
                            .or(match &p.anchor {
                                Anchor::Hex(at) => Some(*at),
                                _ => None,
                            })
                    })
                    .or_else(|| {
                        own(map).map(|o| HexAt {
                            elevation: o.elevation,
                            hex: o.hex,
                        })
                    });
                SlotPresence {
                    map: map.clone(),
                    here: true,
                    enter,
                    arrive: first_door(exits, map, near, &homes),
                    door: None,
                    stays,
                }
            } else {
                SlotPresence {
                    map: map.clone(),
                    here: false,
                    enter: None,
                    arrive: None,
                    door: first_door(exits, map, near, &targets),
                    stays,
                }
            }
        })
        .collect()
}

/// The most points a patrol chain is followed for.
pub const MAX_PATROL: usize = 64;

/// A reference's linked reference: the placement index's, else the MIR's.
fn linked_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placement(reference)
        .and_then(|o| o.linked_ref.clone())
        .or_else(|| {
            pass.source
                .refs
                .get(reference)
                .and_then(|r| r.linked_ref.clone())
        })
}

/// The chain of linked references from `start`, each once, and the index
/// it loops back to (0 when it ends instead).
pub fn patrol_chain(
    start: &FormKey,
    linked: impl Fn(&FormKey) -> Option<FormKey>,
) -> (Vec<FormKey>, u32) {
    let mut chain: Vec<FormKey> = Vec::new();
    let mut at = Some(start.clone());
    while let Some(reference) = at {
        if let Some(i) = chain.iter().position(|r| *r == reference) {
            return (chain, i as u32);
        }
        if chain.len() >= MAX_PATROL {
            break;
        }
        at = linked(&reference);
        chain.push(reference);
    }
    (chain, 0)
}

/// A patrol's points (spec 7.3): the chain of linked references from the
/// package's start, on each place's map and on the elevation of its first
/// point there; a map with fewer than two points keeps the plain travel to
/// its anchor, unless the one there runs a script.
fn patrol(pass: &mut Pass<'_>, start: &FormKey, places: &mut [Place], package: &Package) {
    let (chain, loop_at) = patrol_chain(start, |r| linked_of(pass, r));
    let ended = chain.last().is_some_and(|r| linked_of(pass, r).is_none());
    let mut short = Vec::new();
    // The points that run a script, less those some map walks to.
    let mut unwalked: BTreeSet<usize> = chain
        .iter()
        .enumerate()
        .filter(|(_, r)| package.points.get(*r).is_some_and(|p| p.script.is_some()))
        .map(|(i, _)| i)
        .collect();
    let scripted = !unwalked.is_empty();
    for place in places.iter_mut() {
        let mut points: Vec<HexAt> = Vec::new();
        let mut data: Vec<PatrolPoint> = Vec::new();
        let mut last = 0;
        let mut loop_to = 0;
        for (i, reference) in chain.iter().enumerate() {
            let Some(object) = pass
                .placed
                .get(reference)
                .and_then(|list| list.iter().find(|o| o.map == place.map))
            else {
                continue;
            };
            // The runner walks on one elevation: the first point's.
            if points
                .first()
                .is_some_and(|p| p.elevation != object.elevation)
            {
                continue;
            }
            if i as u32 == loop_at {
                loop_to = points.len() as u32;
            }
            points.push(HexAt {
                elevation: object.elevation,
                hex: object.hex,
            });
            data.push(package.points.get(reference).cloned().unwrap_or_default());
            last = i;
            unwalked.remove(&i);
        }
        let runs_script = data.iter().any(|d| d.script.is_some());
        if points.len() >= 2 || runs_script {
            // Only a chain that runs a script ends: any other walks its
            // round, as the source's guards do under a schedule.
            let ends = ended && package.patrol_once;
            place.patrol_end = match (runs_script, ends, points.len()) {
                (true, true, _) if last + 1 == chain.len() => PatrolEnd::Complete,
                (true, true, _) | (true, false, 1) => PatrolEnd::Stand,
                _ => PatrolEnd::Loop,
            };
            place.patrol = points;
            place.patrol_loop = loop_to;
            if data.iter().any(|d| !d.is_empty()) {
                place.patrol_points = data;
            }
        } else if chain.len() >= 2 {
            short.push(place.map.clone());
        }
    }
    for map in short {
        pass.diag(
            Diag::note(
                Category::PackageFallback,
                format!(
                    "patrol chain of {} reference(s) has fewer than two points on map {map}: \
                     it travels to its start and stands",
                    chain.len()
                ),
            )
            .owned_by(&package.id)
            .about("Patrol"),
        );
    }
    if scripted && !unwalked.is_empty() && !places.is_empty() {
        pass.diag(
            Diag::warning(
                Category::PackageFallback,
                format!(
                    "{} point(s) of the patrol chain run a script but are not on the map and \
                     elevation the patrol walks: they never run",
                    unwalked.len()
                ),
            )
            .owned_by(&package.id)
            .about("Patrol"),
        );
    }
}

/// The scripts an actor base runs at the points of its patrols: those its
/// run walks to, or, before the runs are compiled, those of every patrol
/// package it lists.
pub fn patrol_scripts(module: &crate::ir::Module, base: &FormKey) -> BTreeSet<SimId> {
    match module.runs.get(base) {
        Some(run) => run
            .slots
            .iter()
            .flat_map(|s| s.places.iter())
            .flat_map(|p| p.patrol_points.iter())
            .filter_map(|p| p.script.clone())
            .collect(),
        None => module
            .actors
            .get(base)
            .into_iter()
            .flat_map(|a| a.packages.iter())
            .filter_map(|p| module.packages.get(p))
            .flat_map(|p| p.points.values())
            .filter_map(|p| p.script.clone())
            .collect(),
    }
}

/// The actor bases that run a patrol point's script ([`patrol_scripts`]).
pub fn patrollers(module: &crate::ir::Module, script: &SimId) -> Vec<FormKey> {
    module
        .actors
        .keys()
        .filter(|base| patrol_scripts(module, base).contains(script))
        .cloned()
        .collect()
}

/// Whether a faction is a crime faction: its editor id says so.
fn is_crime(pass: &Pass<'_>, faction: &FormKey) -> bool {
    pass.source.factions.get(faction).is_some_and(|f| {
        f.editor_id
            .as_deref()
            .is_some_and(|e| e.to_ascii_lowercase().contains("crime"))
    })
}

/// How many relations name a faction or are its own: the factions that
/// matter to combat have them; voice, idle and quest-marker factions do
/// not.
fn relation_weight(pass: &Pass<'_>, faction: &FormKey) -> usize {
    let own = pass
        .source
        .factions
        .get(faction)
        .map_or(0, |f| f.relations.len());
    let inbound = pass
        .source
        .factions
        .values()
        .flat_map(|f| f.relations.iter())
        .filter(|r| &r.other == faction)
        .count();
    own + inbound
}

fn combat(
    pass: &Pass<'_>,
    base: &FormKey,
    objects: &[PlacedObject],
    player: Option<&FormKey>,
) -> Combat {
    let actor = &pass.module.actors[base];
    let ai = actor.ai.unwrap_or_default();
    let factions: Vec<&FormKey> = actor.factions.iter().map(|(f, _)| f).collect();
    let reaction = |a: &FormKey, b: &FormKey| {
        pass.source
            .factions
            .get(a)
            .and_then(|f| f.relations.iter().find(|r| &r.other == b))
            .and_then(|r| r.reaction)
    };
    let (mut enemy, mut friend) = (false, false);
    if let Some(player) = player {
        for f in &factions {
            if *f == player {
                friend = true;
            }
            for code in [reaction(f, player), reaction(player, f)]
                .into_iter()
                .flatten()
            {
                match code {
                    1 => enemy = true,
                    2 | 3 => friend = true,
                    _ => {}
                }
            }
        }
    }
    let marked = objects
        .iter()
        .any(|o| o.hostile && o.kind == PlacedKind::Critter);
    let (hostile, reason) = if ai.aggression >= 1 && enemy {
        (
            true,
            "aggressive, and a faction is an enemy of the player's".to_owned(),
        )
    } else if ai.aggression >= 2 && !friend {
        (
            true,
            "very aggressive, and no faction is a friend or ally".to_owned(),
        )
    } else if marked {
        (true, "the placement index marks it hostile".to_owned())
    } else {
        (
            false,
            format!(
                "aggression {}, {}",
                ai.aggression,
                if enemy {
                    "enemy faction"
                } else {
                    "no enemy faction"
                }
            ),
        )
    };
    // The team: the first configured team faction the actor is a member
    // of (`SimConfig::team_factions`, the town's own faction); else the
    // non-crime faction with the most relations, the first such in the
    // actor's order on a tie (spec 7.5's "first non-crime faction", made
    // robust to the order of templated actors' lists).
    let listed = pass.config.team_factions.iter().find_map(|wanted| {
        factions.iter().copied().find(|f| {
            pass.source
                .factions
                .get(*f)
                .and_then(|x| x.editor_id.as_deref())
                .is_some_and(|e| e.eq_ignore_ascii_case(wanted))
        })
    });
    let team = listed.cloned().or_else(|| {
        let mut team: Option<(&FormKey, usize)> = None;
        for f in factions
            .iter()
            .filter(|f| !is_crime(pass, f) && Some(**f) != player)
        {
            let weight = relation_weight(pass, f);
            if team.is_none_or(|(_, best)| weight > best) {
                team = Some((f, weight));
            }
        }
        team.map(|(f, _)| f.clone())
    });
    Combat {
        hostile,
        reason,
        team,
        aggression: ai.aggression,
        confidence: ai.confidence,
        assistance: ai.assistance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_in_hexes() {
        assert_eq!(radius_hexes(0), 0);
        assert_eq!(radius_hexes(1), 1);
        assert_eq!(radius_hexes(70), 1);
        assert_eq!(radius_hexes(512), 8);
        assert_eq!(radius_hexes(-5), 0);
        // Spread out (`units_per_hex` 56): more hexes for the same radius;
        // at 70 exactly the plain rule.
        assert_eq!(radius_hexes_at(512, 56.0), 10);
        assert_eq!(radius_hexes_at(56, 56.0), 1);
        assert_eq!(radius_hexes_at(512, 70.0), radius_hexes(512));
        assert_eq!(radius_hexes_at(-5, 56.0), 0);
    }

    #[test]
    fn a_patrol_chain_stops_where_it_loops_or_ends() {
        let k = |i: u32| FormKey::new("t.esm", i);
        // 1 -> 2 -> 3 -> 4 -> 2: four points, back to the second.
        let next = |r: &FormKey| match r.as_str() {
            "t.esm:000001" => Some(k(2)),
            "t.esm:000002" => Some(k(3)),
            "t.esm:000003" => Some(k(4)),
            "t.esm:000004" => Some(k(2)),
            _ => None,
        };
        assert_eq!(patrol_chain(&k(1), next), (vec![k(1), k(2), k(3), k(4)], 1));
        // A chain that ends restarts from its first point.
        let ends = |r: &FormKey| (r == &k(1)).then(|| k(2));
        assert_eq!(patrol_chain(&k(1), ends), (vec![k(1), k(2)], 0));
        // A loop onto itself is one point; a long chain is cut.
        assert_eq!(patrol_chain(&k(5), |_| Some(k(5))), (vec![k(5)], 0));
        let long = |r: &FormKey| {
            let n = u32::from_str_radix(r.as_str().rsplit_once(':').unwrap().1, 16).unwrap();
            Some(k(n + 1))
        };
        assert_eq!(patrol_chain(&k(1), long).0.len(), MAX_PATROL);
    }

    #[test]
    fn sampling_is_deterministic_and_stays_in_the_component() {
        // A 12 by 12 block, and a separate island far from it.
        let mut walkable: BTreeSet<u32> = (0..12u32)
            .flat_map(|r| (0..12u32).map(move |c| (50 + r) * 200 + 100 + c))
            .collect();
        let island = 50 * 200 + 120;
        walkable.insert(island);
        let anchor = 55 * 200 + 105;
        let a = sample(anchor, 8, &walkable);
        assert_eq!(a, sample(anchor, 8, &walkable));
        assert_eq!(a.len(), CANDIDATES);
        assert_eq!(a[0], anchor, "the anchor itself comes first");
        assert!(!a.contains(&island));
        assert!(a.iter().all(|h| walkable.contains(h)));
        assert!(
            a.iter()
                .all(|h| HexGrid::lattice_distance(anchor as i32, *h as i32).unwrap() <= 8)
        );
        // An anchor off the mask starts from the nearest walkable hex.
        let off = 49 * 200 + 105;
        let b = sample(off, 3, &walkable);
        assert!(!b.is_empty() && !b.contains(&off));
        // Nothing walkable in range.
        assert!(sample(10, 2, &walkable).is_empty());
    }

    #[test]
    fn a_sandbox_with_no_wandering_keeps_its_actor_at_its_place() {
        // The measured flag sets of the masters' default sandboxes.
        for (flags, wanders) in [
            (0x00, true),  // DefaultSandboxCurrentLocation1024
            (0x02, true),  // ...NoSleep
            (0x03, true),  // no eating, no sleeping
            (0x22, false), // ...NoSleepNoWander
            (0x26, false), // ...NoSleepNoWanderNoConv
            (0x3F, false), // DefaultSandboxNoMoveCurrentLocation200
        ] {
            assert_eq!(sandbox_wanders(flags), wanders, "{flags:#x}");
        }
    }

    #[test]
    fn sandbox_candidates_are_open_hexes_beside_nothing_that_blocks() {
        // A 12 by 12 room with a desk (two blocked hexes) inside it; the
        // anchor stands right beside the desk.
        let room: BTreeSet<u32> = (0..12u32)
            .flat_map(|r| (0..12u32).map(move |c| (50 + r) * 200 + 100 + c))
            .collect();
        let desk = [55 * 200 + 106, 56 * 200 + 106];
        let walkable: BTreeSet<u32> = room.iter().copied().filter(|h| !desk.contains(h)).collect();
        let anchor = 55 * 200 + 105;
        let neighbours = |h: u32| {
            (0..6u8)
                .filter_map(move |o| HexGrid::neighbor(h as i32, o).ok().flatten())
                .map(|n| n as u32)
        };
        assert!(neighbours(anchor).any(|n| desk.contains(&n)));
        let found = sample(anchor, 8, &walkable);
        assert_eq!(found.len(), CANDIDATES);
        assert_eq!(found[0], anchor, "the actor's own spot is kept");
        for h in &found[1..] {
            assert!(
                neighbours(*h).all(|n| walkable.contains(&n)),
                "candidate {h} stands beside a blocked hex"
            );
        }
        // A corridor one hex wide has no open hex: every walkable hex is a
        // candidate, as before.
        let corridor: BTreeSet<u32> = (0..30u32).map(|c| 80 * 200 + 50 + c).collect();
        let along = sample(80 * 200 + 60, 5, &corridor);
        assert!(!along.is_empty());
        assert!(along.iter().all(|h| corridor.contains(h)));
    }
}
