//! Joining islands to the largest component (crate notes, "Passages").

use std::collections::{BTreeMap, BTreeSet};

use mir::{CellDoc, GroundSampler};

use crate::closers::Sides;
use crate::cover::Cover;
use crate::islands::{self, Components, OpenCost, Passage, on_border, shortest_passage, widen};
use crate::walk::{self, Frame, HEXES, Verdict, neighbours};
use crate::{BuildOptions, IslandReport, PassageReport, Placement, Role};

/// Longest relaxed bridge opened for an island that holds a link (`stairs`,
/// `exit`, or `seam`) when [`BuildOptions::bridge_link_islands`] is enabled:
/// covers islands pushed outside the engine's view border while their partner
/// arrivals were pulled inside it (`Arrival::find`).
pub(crate) const LINK_BRIDGE_MAX_LENGTH: usize = 24;

/// Why an island was left alone that only a passage round a thing that closes
/// a way would join.
pub(crate) const ROUND: &str =
    "it is reached through what closes a way; a passage would lead round";

/// [`shortest_passage`], but never round what closes a way
/// ([`Sides::round`]): from no hex to one that is joined only through it,
/// nor along the ground of another side.
fn passage_on_one_side(
    sides: Option<&(&mut Sides, usize)>,
    reached: &[bool],
    target: &[bool],
    cost: &[Option<OpenCost>],
    limit: Option<usize>,
) -> Option<Passage> {
    let Some((sides, e)) = sides else {
        return shortest_passage(reached, target, cost, limit);
    };
    let round = |a: i32, b: i32| sides.round(*e, a, b);
    // The sides the target's ground lies on, a hex of each.
    let mut on: Vec<i32> = Vec::new();
    for h in (0..HEXES as i32).filter(|h| target[*h as usize]) {
        if !sides.closed(*e, h) && !on.iter().any(|seed| sides.same(*e, *seed, h)) {
            on.push(h);
        }
    }
    let found = on.iter().filter_map(|seed| {
        let of = |mask: &[bool]| -> Vec<bool> {
            let own = |(h, m): (usize, &bool)| *m && !round(*seed, h as i32);
            mask.iter().enumerate().map(own).collect()
        };
        let cost: Vec<Option<OpenCost>> = cost
            .iter()
            .enumerate()
            .map(|(h, c)| c.filter(|_| !neighbours(h as i32).any(|n| round(*seed, n))))
            .collect();
        shortest_passage(&of(reached), &of(target), &cost, limit)
    });
    found.min_by_key(|p| (p.hexes.len(), p.off_navmesh))
}

/// Something a walker must reach: any one of `hexes`, described by `what`.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub hexes: Vec<i32>,
    pub what: String,
    /// Whether this target is an outgoing link (`exit`, `stairs`, `seam`)
    /// rather than a standalone arrival or critter.
    pub is_link: bool,
    /// Whether this target is a map/storey entry or exit (not a critter-only
    /// marker): a secondary wing holding one can receive bridges from smaller
    /// pockets beside it on the same elevation.
    pub is_entry: bool,
}

/// The hexes no passage opens: what blocks, wall strips, doors and what is
/// beside a door, and those the caller names.
pub(crate) fn protected(
    options: &BuildOptions,
    placements: &[Placement],
    blocks: impl Fn(&Placement) -> bool,
) -> Vec<bool> {
    let mut protected = vec![false; HEXES];
    for placement in placements {
        let hex = placement.hex as usize;
        if placement.role == Role::WallStrip || placement.role == Role::Door || blocks(placement) {
            protected[hex] = true;
        }
        if placement.role == Role::Door {
            for next in neighbours(placement.hex) {
                protected[next as usize] = true;
            }
        }
    }
    for hex in &options.protected_hexes {
        if let Some(slot) = usize::try_from(*hex)
            .ok()
            .and_then(|h| protected.get_mut(h))
        {
            *slot = true;
        }
    }
    protected
}

/// Per hex, whether and at what cost it may be opened (crate notes).
/// `blocks` says whether a placement blocks movement in the walkability
/// pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_costs(
    frame: &Frame,
    sampler: &GroundSampler,
    cells: &[CellDoc],
    options: &BuildOptions,
    walkable: &[bool],
    placements: &[Placement],
    blocks: impl Fn(&Placement) -> bool,
    cover: &Cover,
) -> Vec<Option<OpenCost>> {
    let protected = protected(options, placements, blocks);
    // Walkability with nothing blocking: what the ground itself allows.
    let (free, _) = walk::verdicts(frame, sampler, cells, &[], options);
    (0..HEXES as i32)
        .map(|hex| {
            let h = hex as usize;
            if walkable[h] || protected[h] || on_border(hex) {
                return None;
            }
            let cost = match free[h] {
                Verdict::Walkable => OpenCost::Standable,
                // An interior's ground is its floor level's navmesh only:
                // off it there is wall or void, never ground to open.
                Verdict::OffNavmesh if options.interior.is_some() => return None,
                // Nor above an exterior's ground level.
                Verdict::OffNavmesh if options.level.as_ref().is_some_and(|l| l.level > 0) => {
                    return None;
                }
                Verdict::OffNavmesh => {
                    let [x, y] = frame.source_of_tile(frame.hex_centre_tile(hex)?);
                    let slope = sampler.slope(x as f32, y as f32)?;
                    if slope > options.slope_limit {
                        return None;
                    }
                    OpenCost::OffNavmesh
                }
                _ => return None,
            };
            (!cover.stands_on(hex)).then_some(cost)
        })
        .collect()
}

/// Relaxed passage costs (`BuildOptions::bridge_link_islands`), evaluated only
/// when strict [`open_costs`] finds no passage for an island holding a link,
/// arrival, exit or critter: allows any non-walkable inner hex (inside the
/// engine's view border unless `allow_outside_view` is set for a link-holding
/// island) that is neither in `protected_hexes` nor a `Role::Door` hex,
/// preferring ground that walks without blockers (`Standable`) over
/// off-navmesh doorway gaps, steep exterior banks or non-door scenery
/// (`OffNavmesh`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn relaxed_open_costs(
    frame: &Frame,
    sampler: &GroundSampler,
    cells: &[CellDoc],
    options: &BuildOptions,
    walkable: &[bool],
    placements: &[Placement],
    blocks: impl Fn(&Placement) -> bool,
    allow_outside_view: bool,
) -> Vec<Option<OpenCost>> {
    let mut blocked = vec![false; HEXES];
    let mut forbidden = vec![false; HEXES];
    for placement in placements {
        let hex = placement.hex as usize;
        if placement.role == Role::Door {
            forbidden[hex] = true;
        }
        if placement.role == Role::WallStrip || placement.role == Role::Door || blocks(placement) {
            blocked[hex] = true;
        }
    }
    for hex in &options.protected_hexes {
        if let Some(slot) = usize::try_from(*hex)
            .ok()
            .and_then(|h| forbidden.get_mut(h))
        {
            *slot = true;
        }
    }
    let (free, _) = walk::verdicts(frame, sampler, cells, &[], options);
    (0..HEXES as i32)
        .map(|hex| {
            let h = hex as usize;
            if walkable[h]
                || forbidden[h]
                || on_border(hex)
                || (!allow_outside_view && !crate::plan::inside_view_border(hex))
                || matches!(free[h], Verdict::OffGrid)
            {
                return None;
            }
            if free[h] == Verdict::Walkable && !blocked[h] {
                Some(OpenCost::Standable)
            } else {
                Some(OpenCost::OffNavmesh)
            }
        })
        .collect()
}

/// The island a target should be joined through: `None` when one of its
/// hexes is already in `main` (or none is walkable), else the
/// lowest-numbered (largest) component among its hexes.
fn island_of(comps: &Components, main: usize, target: &Target) -> Option<usize> {
    let ids: Vec<usize> = target.hexes.iter().filter_map(|h| comps.of(*h)).collect();
    if ids.contains(&main) {
        return None;
    }
    ids.into_iter().min()
}

/// Join every island that holds a target to the largest component (crate
/// notes), or to the component of `hub` when that hex is walkable,
/// opening hexes in `walkable`. `costs` is only called when some island
/// needs a passage. With `enabled` false nothing is opened and every such
/// island is reported as left alone.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reconnect(
    walkable: &mut [bool],
    targets: &[Target],
    costs: impl FnOnce() -> Vec<Option<OpenCost>>,
    relaxed_costs: impl Fn(bool) -> Vec<Option<OpenCost>>,
    options: &BuildOptions,
    enabled: bool,
    hub: Option<i32>,
    mut sides: Option<(&mut Sides, usize)>,
) -> (Vec<PassageReport>, Vec<IslandReport>) {
    let comps = islands::components(|h| walkable[h as usize]);
    let mut passages = Vec::new();
    let mut left = Vec::new();
    let hub = hub.and_then(|hex| comps.of(hex).map(|id| (hex, id)));
    let Some((main_hex, main)) = hub.or_else(|| comps.first_hex(0).map(|hex| (hex, 0))) else {
        return (passages, left);
    };
    let mut holdings: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut link_islands: BTreeSet<usize> = BTreeSet::new();
    let mut entry_seeds: Vec<i32> = Vec::new();
    for target in targets {
        if let Some(id) = island_of(&comps, main, target) {
            holdings.entry(id).or_default().push(target.what.clone());
            if target.is_link {
                link_islands.insert(id);
            }
            if target.is_entry
                && let Some(seed) = comps.first_hex(id)
                && !entry_seeds.contains(&seed)
            {
                entry_seeds.push(seed);
            }
        }
    }
    if holdings.is_empty() {
        return (passages, left);
    }
    let limit = options.passage_max_length;
    if !enabled {
        for (id, holds) in holdings {
            left.push(IslandReport {
                island_hex: comps.first_hex(id).unwrap_or(-1),
                island_size: comps.sizes()[id],
                holds,
                reason: "reconnecting is off (BuildOptions::reconnect)".into(),
            });
        }
        return (passages, left);
    }
    let mut cost = costs();
    let mut relaxed: Option<Vec<Option<OpenCost>>> = None;
    let mut relaxed_link: Option<Vec<Option<OpenCost>>> = None;
    let mut current = comps.clone();
    for (id, holds) in holdings {
        let island_hex = comps.first_hex(id).unwrap_or(-1);
        let island_size = comps.sizes()[id];
        let (Some(main_now), Some(now)) = (current.of(main_hex), current.of(island_hex)) else {
            continue;
        };
        if now == main_now {
            // An earlier passage joined it as well.
            continue;
        }
        let leave = |reason: String| IslandReport {
            island_hex,
            island_size,
            holds: holds.clone(),
            reason,
        };
        if current.members(now).all(on_border) {
            left.push(leave(
                "it lies on the map's outer border, which the engine never steps off".into(),
            ));
            continue;
        }
        let reached = current.mask(main_now);
        let target = current.mask(now);
        let on = sides.as_ref();
        let strict = passage_on_one_side(on, &reached, &target, &cost, Some(limit));
        let found = match strict {
            Some(p) => Some((p, false)),
            None if options.bridge_link_islands => {
                let r = relaxed.get_or_insert_with(|| relaxed_costs(false));
                passage_on_one_side(on, &reached, &target, r, Some(limit))
                    .map(|p| (p, true))
                    .or_else(|| {
                        if !link_islands.contains(&id) {
                            return None;
                        }
                        let link_limit = limit.max(LINK_BRIDGE_MAX_LENGTH);
                        let rl = relaxed_link.get_or_insert_with(|| relaxed_costs(true));
                        passage_on_one_side(on, &reached, &target, rl, Some(link_limit))
                            .map(|p| (p, true))
                    })
                    .or_else(|| {
                        // A multi-wing elevation can hold a secondary wing
                        // entered by its own stair or door that never reaches
                        // `main`. Bridge a smaller pocket beside it into that
                        // secondary wing across a narrow gap.
                        let mut wings = vec![false; HEXES];
                        let mut any_wing = false;
                        for &seed in &entry_seeds {
                            let Some(wing_id) = current.of(seed) else {
                                continue;
                            };
                            if wing_id == now
                                || wing_id == main_now
                                || current.sizes()[wing_id] <= island_size
                            {
                                continue;
                            }
                            for h in current.members(wing_id) {
                                wings[h as usize] = true;
                                any_wing = true;
                            }
                        }
                        any_wing
                            .then(|| passage_on_one_side(on, &wings, &target, r, Some(limit)))
                            .flatten()
                            .map(|p| (p, true))
                    })
            }
            None => None,
        };
        match found {
            Some((passage, is_relaxed)) => {
                let opened = if is_relaxed {
                    // Keep relaxed bridges narrow (single-hex path) so only
                    // the minimal off-navmesh or scenery gap is opened.
                    passage.hexes.clone()
                } else {
                    let mut wide = widen(&passage.hexes, options.passage_rings, &reached, &cost);
                    if let Some((sides, e)) = &sides {
                        let round = |h: i32| neighbours(h).any(|n| sides.round(*e, passage.to, n));
                        wide.retain(|h| passage.hexes.contains(h) || !round(*h));
                    }
                    wide
                };
                if let Some((sides, e)) = &mut sides {
                    sides.join(*e, passage.from, passage.to);
                }
                for hex in &opened {
                    walkable[*hex as usize] = true;
                    cost[*hex as usize] = None;
                    if let Some(r) = relaxed.as_mut() {
                        r[*hex as usize] = None;
                    }
                    if let Some(rl) = relaxed_link.as_mut() {
                        rl[*hex as usize] = None;
                    }
                }
                passages.push(PassageReport {
                    from: passage.from,
                    to: passage.to,
                    length: passage.hexes.len(),
                    off_navmesh: passage.off_navmesh,
                    opened,
                    island_size,
                    island_hex,
                    holds: holds.clone(),
                });
                current = islands::components(|h| walkable[h as usize]);
            }
            None => {
                // Would there be one round what closes a way?
                let apart = sides.is_some()
                    && [
                        (Some(&cost), limit),
                        (relaxed.as_ref(), limit),
                        (relaxed_link.as_ref(), limit.max(LINK_BRIDGE_MAX_LENGTH)),
                    ]
                    .into_iter()
                    .any(|(cost, limit)| {
                        cost.is_some_and(|c| {
                            shortest_passage(&reached, &target, c, Some(limit)).is_some()
                        })
                    });
                if apart {
                    left.push(leave(ROUND.into()));
                    continue;
                }
                let reason = match shortest_passage(&reached, &target, &cost, None) {
                    Some(longer) => format!(
                        "the shortest passage through openable hexes is {} hexes long; the \
                         limit is {limit}",
                        longer.hexes.len()
                    ),
                    None => "no passage through openable hexes: every way crosses wall art, \
                             blocking scenery, a door's doorstep, steep ground or the map border"
                        .into(),
                };
                left.push(leave(reason));
            }
        }
    }
    (passages, left)
}

/// The targets of a build: exits (any grid hex), return hexes, and
/// critters where they would stand; with links, after the stub exits' grids, each link's grids
/// (`(what, hexes)`); after the return hexes, every arrival hex other
/// links lead to here (`(hex, what)`), each hex once.
pub(crate) fn targets_with(
    exits: &[crate::exits::DoorExit],
    links: &[(String, Vec<i32>)],
    arrivals: &[(i32, String)],
    critters: &[(String, i32)],
) -> Vec<Target> {
    let mut out = Vec::new();
    for exit in exits {
        out.push(Target {
            hexes: exit.grid_hexes.clone(),
            what: format!("exit {}", exit.door),
            is_link: true,
            is_entry: true,
        });
    }
    for (what, hexes) in links {
        out.push(Target {
            hexes: hexes.clone(),
            what: what.clone(),
            is_link: true,
            is_entry: true,
        });
    }
    let mut returns = BTreeSet::new();
    for exit in exits {
        if returns.insert(exit.return_hex) {
            out.push(Target {
                hexes: vec![exit.return_hex],
                what: format!("return of {}", exit.door),
                is_link: false,
                is_entry: true,
            });
        }
    }
    for (hex, what) in arrivals {
        if returns.insert(*hex) {
            out.push(Target {
                hexes: vec![*hex],
                what: what.clone(),
                is_link: false,
                is_entry: true,
            });
        }
    }
    for (reference, hex) in critters {
        out.push(Target {
            hexes: vec![*hex],
            what: format!("critter {reference}"),
            is_link: false,
            is_entry: false,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A room of rows 100 to 104 whose column 110 a gate closes, and an
    /// island above it that a stair joins to the column `stair` of the room.
    fn a_gate_and_an_island(stair: i32) -> (Vec<PassageReport>, Vec<IslandReport>) {
        let mut walkable = vec![false; HEXES];
        let at = |r: i32, c: i32| r * 200 + c;
        for c in 100..=120 {
            for r in 100..=104 {
                walkable[at(r, c) as usize] = true;
            }
        }
        // Nearer to the room's right side than to its left one.
        for c in 108..=114 {
            walkable[at(95, c) as usize] = true;
        }
        let gate: BTreeSet<i32> = (100..=104).map(|r| at(r, 110)).collect();
        let (up, down) = ((0, at(95, 114)), (0, at(102, stair)));
        let joins = BTreeMap::from([(up, vec![down]), (down, vec![up])]);
        let mut sides = Sides::new(&[(walkable.clone(), gate)], &joins);
        let target = Target {
            hexes: vec![at(95, 114)],
            what: "stairs".into(),
            is_link: true,
            is_entry: true,
        };
        let cost: Vec<Option<OpenCost>> = (0..HEXES as i32)
            .map(|h| (!walkable[h as usize] && !on_border(h)).then_some(OpenCost::Standable))
            .collect();
        let options = BuildOptions {
            passage_rings: 1,
            ..BuildOptions::default()
        };
        let relaxed = |_: bool| vec![None; HEXES];
        let hub = Some(at(102, 101));
        let sides = Some((&mut sides, 0));
        reconnect(
            &mut walkable,
            &[target],
            || cost,
            relaxed,
            &options,
            true,
            hub,
            sides,
        )
    }

    #[test]
    fn a_passage_joins_what_lies_on_one_side_of_a_closed_way() {
        for (stair, right) in [(118, true), (102, false)] {
            let (passages, left) = a_gate_and_an_island(stair);
            assert!(left.is_empty(), "{left:?}");
            let [passage] = passages.as_slice() else {
                panic!("{passages:?}");
            };
            // It starts on the side the stair comes from, and nothing it
            // opens touches the other.
            assert_eq!(passage.from % 200 > 110, right, "{passage:?}");
            for hex in &passage.opened {
                assert!(
                    neighbours(*hex)
                        .filter(|n| *n / 200 >= 100)
                        .all(|n| (n % 200 > 110) == right && n % 200 != 110),
                    "{hex}"
                );
            }
        }
    }

    #[test]
    fn bridge_link_islands_opens_narrow_relaxed_passage_when_strict_fails() {
        // Main room at rows 100..104 cols 100..105; island holding an exit at
        // rows 100..104 cols 108..110 separated by a 2-hex gap (cols 106..107).
        let mut walkable = vec![false; HEXES];
        for r in 100..=104 {
            for c in 100..=105 {
                walkable[r * 200 + c] = true;
            }
            for c in 108..=110 {
                walkable[r * 200 + c] = true;
            }
        }
        let target = Target {
            hexes: vec![102 * 200 + 109],
            what: "exit door".into(),
            is_link: true,
            is_entry: true,
        };
        let strict = || vec![None; HEXES];
        let relaxed = |_allow_outside: bool| {
            let mut c = vec![None; HEXES];
            for r in 100..=104 {
                for col in 106..=107 {
                    c[r * 200 + col] = Some(OpenCost::OffNavmesh);
                }
            }
            c
        };
        // With bridge_link_islands off, the island stays unbridged.
        let mut w_off = walkable.clone();
        let (p_off, l_off) = reconnect(
            &mut w_off,
            std::slice::from_ref(&target),
            strict,
            relaxed,
            &BuildOptions::default(),
            true,
            None,
            None,
        );
        assert!(p_off.is_empty());
        assert_eq!(l_off.len(), 1);

        // With bridge_link_islands on, a 2-hex bridge connects the exit island.
        let mut w_on = walkable;
        let opts = BuildOptions {
            bridge_link_islands: true,
            ..BuildOptions::default()
        };
        let (p_on, l_on) = reconnect(
            &mut w_on,
            std::slice::from_ref(&target),
            strict,
            relaxed,
            &opts,
            true,
            None,
            None,
        );
        assert_eq!(p_on.len(), 1, "{p_on:?} {l_on:?}");
        assert!(l_on.is_empty());
        let comps = islands::components(|h| w_on[h as usize]);
        assert_eq!(comps.of(102 * 200 + 102), comps.of(102 * 200 + 109));
    }

    #[test]
    fn a_link_island_outside_the_view_border_is_bridged_when_bridge_link_islands_is_on() {
        // Main component inside view border (cols 145..152, rows 100..104);
        // disconnected island outside view border (cols 172..176, rows 100..104),
        // separated by a 19-hex gap (cols 153..171).
        let mut walkable = vec![false; HEXES];
        for r in 100..=104 {
            for c in 145..=152 {
                walkable[r * 200 + c] = true;
            }
            for c in 172..=176 {
                walkable[r * 200 + c] = true;
            }
        }
        let strict = || vec![None; HEXES];
        let relaxed = |allow_outside: bool| {
            let mut c = vec![None; HEXES];
            for r in 100..=104 {
                for col in 153..=171 {
                    let h = r * 200 + col;
                    if allow_outside || crate::plan::inside_view_border(h) {
                        c[h as usize] = Some(OpenCost::OffNavmesh);
                    }
                }
            }
            c
        };
        let opts = BuildOptions {
            bridge_link_islands: true,
            ..BuildOptions::default()
        };

        // A critter-only island 19 hexes away outside the view border stays
        // unbridged (respects passage_max_length and view border).
        let critter_target = Target {
            hexes: vec![102 * 200 + 174],
            what: "critter synth:000001".into(),
            is_link: false,
            is_entry: false,
        };
        let mut w_critter = walkable.clone();
        let (p_critter, l_critter) = reconnect(
            &mut w_critter,
            std::slice::from_ref(&critter_target),
            strict,
            relaxed,
            &opts,
            true,
            None,
            None,
        );
        assert!(p_critter.is_empty());
        assert_eq!(l_critter.len(), 1);

        // An island holding a stair or door link is bridged across the view
        // border up to LINK_BRIDGE_MAX_LENGTH.
        let link_target = Target {
            hexes: vec![102 * 200 + 174],
            what: "stairs levels 0-1 #1".into(),
            is_link: true,
            is_entry: true,
        };
        let mut w_link = walkable;
        let (p_link, l_link) = reconnect(
            &mut w_link,
            std::slice::from_ref(&link_target),
            strict,
            relaxed,
            &opts,
            true,
            None,
            None,
        );
        assert_eq!(p_link.len(), 1, "{p_link:?} {l_link:?}");
        assert!(l_link.is_empty());
        assert_eq!(p_link[0].length, 19);
        let comps = islands::components(|h| w_link[h as usize]);
        assert_eq!(comps.of(102 * 200 + 148), comps.of(102 * 200 + 174));
    }

    #[test]
    fn pocket_beside_secondary_entry_wing_bridges_to_wing() {
        // Main wing (largest): rows 60..70, cols 60..70 (121 hexes), far away.
        // Secondary wing (entered via its own stair): rows 130..136, cols 109..118 (70 hexes).
        // Target/critter pocket: rows 132..135, cols 104..107 (16 hexes),
        // separated from the secondary wing by a 1-hex gap at col 108.
        let mut walkable = vec![false; HEXES];
        for r in 60..=70 {
            for c in 60..=70 {
                walkable[r * 200 + c] = true;
            }
        }
        for r in 130..=136 {
            for c in 109..=118 {
                walkable[r * 200 + c] = true;
            }
        }
        for r in 132..=135 {
            for c in 104..=107 {
                walkable[r * 200 + c] = true;
            }
        }
        let targets = vec![
            Target {
                hexes: vec![133 * 200 + 115],
                what: "stairs wing 0-1".into(),
                is_link: true,
                is_entry: true,
            },
            Target {
                hexes: vec![134 * 200 + 105],
                what: "critter synth:000099".into(),
                is_link: false,
                is_entry: false,
            },
        ];
        let strict = || vec![None; HEXES];
        let relaxed = |_allow_outside: bool| {
            let mut c = vec![None; HEXES];
            for r in 132..=135 {
                c[r * 200 + 108] = Some(OpenCost::OffNavmesh);
            }
            c
        };
        let opts = BuildOptions {
            bridge_link_islands: true,
            ..BuildOptions::default()
        };
        let (passages, left) = reconnect(
            &mut walkable,
            &targets,
            strict,
            relaxed,
            &opts,
            true,
            None,
            None,
        );
        // Secondary wing stays separate from the far main wing, while the
        // 16-hex pocket bridges across the 1-hex gap into the secondary wing.
        assert_eq!(passages.len(), 1, "{passages:?} {left:?}");
        assert_eq!(passages[0].length, 1);
        let comps = islands::components(|h| walkable[h as usize]);
        assert_eq!(comps.of(133 * 200 + 115), comps.of(134 * 200 + 105));
        assert_ne!(comps.of(65 * 200 + 65), comps.of(133 * 200 + 115));
    }
}
