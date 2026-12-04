//! Coherent routes (`coherent_routes`): a dense multi-level hub made easy
//! to read without taking anything away that leads anywhere.
//!
//! [`plan_routes`] runs on one map before slicing, on the walkable hexes the
//! layer plan knows then (each elevation's standable hexes) and the map's
//! [`StairLink`]s. It returns a [`RoutePlan`]; the render side tints and
//! clears its corridor hexes, and the build applies it
//! ([`crate::BuildOptions::routes`]).
//!
//! 1. **The graph.** One node per walkable hex of each elevation. A step
//!    into a hex costs [`STEP_COST`] plus [`RouteOptions::wall_penalty`] for
//!    each hex of clearance it lacks below [`RouteOptions::open_clearance`]
//!    (clearance: hex steps to the nearest hex that is not walkable, 1 beside
//!    a wall), so a route keeps to the middle of streets and plazas. Every
//!    stair of the map with itself is a crossing: from each walkable hex its
//!    landing's exit grids would take on one elevation (the builder's own
//!    rule, `door_reach` steps at most) to the hex of the other end's grids
//!    nearest that landing, at [`RouteOptions::crossing_cost`]. A stair to
//!    another map is not a crossing here and is never changed.
//! 2. **The backbone.** From the entrances, each destination in order of its
//!    distance (then label) is joined to the routes made so far by the
//!    cheapest path, where a crossing no route uses yet costs
//!    [`RouteOptions::min_crossing_spacing_hexes`] twice over in steps more
//!    (and a prohibitive amount once [`RouteOptions::max_crossings`] are in
//!    use): a greedy Steiner tree that reuses crossings and streets. The
//!    crossings it uses are **canonical**. Unlisted things must stay
//!    reachable too: every hex of [`RouteInput::occupied`] (items, critters,
//!    doors) and every walkable component larger than
//!    [`RouteOptions::keep_regions_over_hexes`] that the entrances reached
//!    before; they may add crossings, never corridor.
//! 3. **Consolidation.** Crossings of one elevation pair whose landings lie
//!    within [`RouteOptions::cluster_radius_hexes`] of one another form a
//!    cluster. While fewer than [`RouteOptions::min_crossings`] are
//!    canonical, the most open crossing of a cluster no canonical one
//!    represents (nearest the backbone first) is added, if it lies at least
//!    the spacing from every canonical one. Every other crossing is
//!    **collapsed**: no exit grid, its hexes ordinary ground (or closed by
//!    the reach rule when they lead nowhere).
//!    **Floors stay joined** (3b, `join_floors`): while two groups of
//!    elevations the kept crossings leave apart both hold something (an
//!    entrance, a destination, an occupied hex) and a crossing joins them,
//!    the best such crossing is kept, whether or not the entrance reaches
//!    it: a floor reached only through another map's door keeps its only
//!    stair to the rest of the map.
//! 4. **Dead ends.** Per elevation, the open core (hexes whose clearance is
//!    above half [`RouteOptions::dead_end_neck_hexes`], at least 1) is
//!    widened back by the same radius; cores whose widened area holds more
//!    than [`RouteOptions::dead_end_max_hexes`] are the open ground (streets,
//!    plazas, decks). What is left over and hangs off that ground by one
//!    connected mouth of at most `dead_end_neck_hexes + 1` hexes, holds at
//!    most `dead_end_max_hexes`, reaches at least
//!    [`RouteOptions::dead_end_min_depth`] hexes deep, has fewer than
//!    [`RouteOptions::plaza_core_hexes`] open-core hexes (a small plaza is
//!    kept), and holds no destination, entrance, occupied hex, kept or
//!    foreign crossing hex and no hex of a route's centre line, is a
//!    **pocket** and is closed. The corridor's widening never enters one.
//! 5. **The guarantee.** With the collapsed crossings gone and the pockets
//!    closed, every destination, occupied hex and kept region reached before
//!    is reached again, checked by a walk from the entrances. Anything
//!    stranded gets back the cheapest collapsed crossings that reach it
//!    (`restored`), and failing that the pockets reopen.
//! 6. **Corridors.** The union of the shortest paths from the entrances to
//!    every listed destination over the final graph, widened by
//!    [`RouteOptions::widen_hexes`] rings of walkable hexes reached through
//!    walkable hexes (so never across a wall), per elevation.
//!
//! In the build ([`crate::BuildOptions::routes`]) the plan is applied
//! before the stairs are resolved: each collapsed stair (found among the
//! layer's stairs by equality) gets no grid and is reported as a skipped
//! teleport on both elevations ("collapsed by coherent routes"), each pocket
//! that still holds nothing on the written grid (no door, item, container,
//! critter or kept landing) is made not walkable and protected from
//! passages, and the guarantee of step 5 is run again on the builder's own
//! walkable grids, restoring a collapsed stair or reopening pockets as it
//! must. After the reach pass the destinations are checked against the
//! builder's own reach from the layer's start ([`RouteBuildReport`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::fmt::Write as _;

use vault_formats::HexGrid;

use crate::exits::hexes_around;
use crate::islands::on_border;
use crate::plan::MapPlan;
use crate::walk::{Frame, HEXES, neighbours};
use crate::{BuildError, LayerInput, Role, StairLink};

/// The cost of one hex step on open ground.
pub const STEP_COST: u32 = 10;
/// The extra cost of a new crossing once [`RouteOptions::max_crossings`]
/// are in use: only a destination no kept crossing reaches takes one.
const OVER_CAP: u32 = 1_000_000;

/// What a destination is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DestinationKind {
    /// A named person.
    Npc,
    /// An object a quest names.
    QuestObject,
    /// A door that teleports (into an interior or another map).
    TeleportDoor,
    Terminal,
    Container,
    /// A way off the map (a district seam, a worldspace edge).
    Exit,
}

impl DestinationKind {
    /// The word in reports.
    pub fn label(self) -> &'static str {
        match self {
            Self::Npc => "npc",
            Self::QuestObject => "quest object",
            Self::TeleportDoor => "door",
            Self::Terminal => "terminal",
            Self::Container => "container",
            Self::Exit => "exit",
        }
    }
}

/// A place the routes must lead to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDestination {
    /// The hex it stands on (a door's or a container's own hex is fine:
    /// the route ends on the nearest walkable hex within
    /// [`RouteOptions::approach_radius`]).
    pub hex: i32,
    pub elevation: u8,
    pub kind: DestinationKind,
    /// A short name for reports (an editor id, a person's name).
    pub label: String,
}

/// The pass's settings. Names follow the `[routes]` table's keys where it
/// has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteOptions {
    /// Rings of walkable hexes added around a route's centre line (0 to 3).
    /// Default 1.
    pub widen_hexes: u32,
    /// The most canonical crossings the backbone takes before a new one
    /// becomes prohibitive (reachability still wins). Default 8.
    pub max_crossings: usize,
    /// Canonical crossings the consolidation fills up to from clusters the
    /// backbone left out. Default 4.
    pub min_crossings: usize,
    /// The fewest hexes between two canonical crossings on one elevation
    /// for a filled one, and the detour (twice this, in steps) worth taking
    /// to reuse a crossing. Default 12.
    pub min_crossing_spacing_hexes: i32,
    /// Crossings of one elevation pair whose landings lie this close (hex
    /// steps) are one cluster. Default 6.
    pub cluster_radius_hexes: i32,
    /// Close dead-end pockets. Default `true`.
    pub prune_dead_ends: bool,
    /// The largest pocket closed, hexes. Default 24.
    pub dead_end_max_hexes: usize,
    /// The widest neck a pocket hangs off by, hexes. Default 2.
    pub dead_end_neck_hexes: usize,
    /// The shallowest pocket closed, in hex layers from its mouth (a notch
    /// one hex deep along a street stays). Default 2.
    pub dead_end_min_depth: u32,
    /// A leftover with at least this many open-core hexes is a small plaza
    /// and stays. Default 4.
    pub plaza_core_hexes: usize,
    /// Clearance (hex steps to a hex that is not walkable) from which a
    /// step costs only [`STEP_COST`]. Default 3.
    pub open_clearance: u32,
    /// Extra cost per hex of clearance missing below `open_clearance`.
    /// Default 6.
    pub wall_penalty: u32,
    /// The cost of a crossing. Default 40 (four open steps).
    pub crossing_cost: u32,
    /// How far (hex steps) a destination's hex may be from the walkable hex
    /// its route ends on. Default 3.
    pub approach_radius: i32,
    /// How far out a stair's landing looks for walkable hexes (as
    /// [`crate::BuildOptions::door_reach`]). Default
    /// [`crate::exits::DOOR_REACH`].
    pub landing_reach: i32,
    /// Walkable components larger than this that the entrances reached
    /// before stay reached. Default 24.
    pub keep_regions_over_hexes: usize,
}

impl Default for RouteOptions {
    fn default() -> Self {
        Self {
            widen_hexes: 1,
            max_crossings: 8,
            min_crossings: 4,
            min_crossing_spacing_hexes: 12,
            cluster_radius_hexes: 6,
            prune_dead_ends: true,
            dead_end_max_hexes: 24,
            dead_end_neck_hexes: 2,
            dead_end_min_depth: 2,
            plaza_core_hexes: 4,
            open_clearance: 3,
            wall_penalty: 6,
            crossing_cost: 40,
            approach_radius: 3,
            landing_reach: crate::exits::DOOR_REACH,
            keep_regions_over_hexes: 24,
        }
    }
}

/// Everything [`plan_routes`] reads.
pub struct RouteInput<'a> {
    /// This map's index in [`StairLink`] landings ([`crate::Landing::map`]).
    pub map: usize,
    /// The map's frame (its window and projection).
    pub frame: &'a Frame,
    /// Per elevation (one to three), 40,000 entries by hex: what a walker
    /// may stand on before slicing (`walk::standable_hexes` of each
    /// elevation's options; [`mask`] turns a hex list into this).
    pub walkable: &'a [Vec<bool>],
    /// The layer's stairs; those with both ends on [`RouteInput::map`] are
    /// the crossings.
    pub stairs: &'a [StairLink],
    /// Where a walker enters the map: (elevation, hex), snapped to the
    /// nearest walkable hex within the approach radius. Empty: the walkable
    /// hex of elevation 0 nearest the grid's centre.
    pub entrances: Vec<(u8, i32)>,
    /// The places the routes must lead to.
    pub destinations: Vec<RouteDestination>,
    /// Hexes (elevation, hex) that hold something (items, containers,
    /// critters, doors): never closed, kept reachable, given no corridor.
    pub occupied: Vec<(u8, i32)>,
    pub options: RouteOptions,
}

/// A walkable mask from a hex list (40,000 entries).
pub fn mask(hexes: &[i32]) -> Vec<bool> {
    let mut out = vec![false; HEXES];
    for hex in hexes {
        if let Some(slot) = usize::try_from(*hex).ok().and_then(|h| out.get_mut(h)) {
            *slot = true;
        }
    }
    out
}

/// What became of a stair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContactState {
    /// Kept: on the backbone, filled for spacing, or restored for reach.
    Canonical,
    /// Dropped: no exit grid, its hexes ordinary ground.
    Collapsed,
    /// One end on another map: not a crossing of this map, unchanged.
    Foreign,
    /// No walkable hex at one of its landings: the build skips it anyway.
    Unusable,
}

impl ContactState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::Collapsed => "collapsed",
            Self::Foreign => "other map",
            Self::Unusable => "no landing",
        }
    }
}

/// One stair of the layer that touches this map.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteContact {
    /// Its index in [`RouteInput::stairs`].
    pub stair: usize,
    /// The stair itself: the build finds it among its own by equality.
    pub link: StairLink,
    pub elevations: [u8; 2],
    /// Per end on this map: the walkable hex nearest its landing that its
    /// grids would take.
    pub hexes: [Option<i32>; 2],
    /// Its cluster (crossings only).
    pub cluster: Option<usize>,
    pub state: ContactState,
    /// Why (`backbone`, `filled`, `restored`, `redundant`, ...).
    pub why: String,
    /// Listed destinations whose final route crosses it.
    pub destinations: usize,
}

/// A dead-end pocket the pass closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pocket {
    pub elevation: u8,
    /// Its hexes, ascending.
    pub hexes: Vec<i32>,
    /// Hexes of its mouth onto the open ground, and its depth in hex layers.
    pub mouth: usize,
    pub depth: u32,
}

/// One elevation's routes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElevationRoutes {
    pub elevation: u8,
    /// The routes' centre lines, ascending.
    pub path: Vec<i32>,
    /// The centre lines widened by [`RouteOptions::widen_hexes`]: what the
    /// render side tints and clears. Ascending.
    pub corridor: Vec<i32>,
    /// Hexes of the closed pockets, ascending.
    pub closed: Vec<i32>,
}

/// One destination's route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationRoute {
    pub destination: RouteDestination,
    /// The walkable hex its route ends on; `None` when none lies within the
    /// approach radius.
    pub approach: Option<i32>,
    /// Reached from the entrances with every crossing, before the pass.
    pub reachable_before: bool,
    /// Reached after it (collapsed crossings gone, pockets closed).
    pub connected: bool,
    /// Hex steps along its route from the entrance (a crossing counts one).
    pub steps: Option<usize>,
    /// The crossings its route takes, by stair label, in order.
    pub crossings: Vec<String>,
}

/// The pass's account ([`RoutePlan::to_markdown`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteReport {
    pub destinations_listed: usize,
    pub destinations_connected: usize,
    /// Listed destinations no walk reached even with every crossing.
    pub unreachable_before: usize,
    /// Stairs between this map's elevations with both landings walkable.
    pub crossings: usize,
    pub clusters: usize,
    pub canonical: usize,
    pub collapsed: usize,
    /// Canonical because the guarantee needed them (step 5).
    pub restored: usize,
    /// Canonical by the fill (step 3).
    pub filled: usize,
    /// Canonical because no other kept stair joins its two floors, both of
    /// which hold something (step 3b).
    pub joined: usize,
    pub foreign: usize,
    pub unusable: usize,
    /// The backbone needed more than `max_crossings`.
    pub over_cap: bool,
    pub pockets_closed: usize,
    pub hexes_closed: usize,
    /// Pockets reopened by the guarantee.
    pub reopened: bool,
    /// Per elevation: corridor and centre-line hexes.
    pub corridor_hexes: Vec<usize>,
    pub path_hexes: Vec<usize>,
    /// Occupied hexes and kept regions that hold the guarantee too.
    pub anchors: usize,
}

/// What [`plan_routes`] returns.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePlan {
    /// The map index it was planned for.
    pub map: usize,
    pub options: RouteOptions,
    /// The entrances, snapped: (elevation, hex).
    pub entrances: Vec<(u8, i32)>,
    pub elevations: Vec<ElevationRoutes>,
    /// Every stair touching the map, in stair order.
    pub contacts: Vec<RouteContact>,
    pub destinations: Vec<DestinationRoute>,
    /// [`RouteInput::occupied`], as given.
    pub occupied: Vec<(u8, i32)>,
    pub pockets: Vec<Pocket>,
    pub report: RouteReport,
}

impl RoutePlan {
    /// The stairs the build drops.
    pub fn collapsed_stairs(&self) -> Vec<&StairLink> {
        self.contacts
            .iter()
            .filter(|c| c.state == ContactState::Collapsed)
            .map(|c| &c.link)
            .collect()
    }

    /// `stairs` without the collapsed ones (what the build keeps).
    pub fn kept_stairs(&self, stairs: &[StairLink]) -> Vec<StairLink> {
        let collapsed = self.collapsed_stairs();
        stairs
            .iter()
            .filter(|s| !collapsed.contains(s))
            .cloned()
            .collect()
    }

    /// Elevation `e`'s corridor hexes (empty past the last elevation).
    pub fn corridor(&self, elevation: u8) -> &[i32] {
        self.elevations
            .get(usize::from(elevation))
            .map_or(&[][..], |e| &e.corridor[..])
    }

    /// Per elevation, 40,000 entries: whether a hex is corridor.
    pub fn corridor_masks(&self) -> Vec<Vec<bool>> {
        self.elevations.iter().map(|e| mask(&e.corridor)).collect()
    }

    /// The `## Routes` section of `map-report.md`.
    pub fn to_markdown(&self) -> String {
        let r = &self.report;
        let mut out = String::from("## Routes\n\n");
        let _ = writeln!(
            out,
            "- destinations: {} listed, {} connected{}",
            r.destinations_listed,
            r.destinations_connected,
            if r.unreachable_before > 0 {
                format!(
                    ", {} reached by no walk from the entrance even before the pass",
                    r.unreachable_before
                )
            } else {
                String::new()
            }
        );
        let _ = writeln!(
            out,
            "- crossings: {} between this map's elevations in {} clusters: {} canonical ({} \
             filled for spacing, {} kept so that something stays reachable, {} kept to join \
             floors no other kept stair joins), {} collapsed{}; {} to other maps, {} without a \
             walkable landing",
            r.crossings,
            r.clusters,
            r.canonical,
            r.filled,
            r.restored,
            r.joined,
            r.collapsed,
            if r.over_cap {
                format!(
                    " (the backbone needed more than {})",
                    self.options.max_crossings
                )
            } else {
                String::new()
            },
            r.foreign,
            r.unusable
        );
        let _ = writeln!(
            out,
            "- dead ends: {} pockets closed, {} hexes{}",
            r.pockets_closed,
            r.hexes_closed,
            if r.reopened {
                " (pockets reopened: closing them stranded something)"
            } else {
                ""
            }
        );
        let corridor: Vec<String> = r
            .corridor_hexes
            .iter()
            .zip(&r.path_hexes)
            .enumerate()
            .map(|(e, (c, p))| format!("elevation {e} {c} hexes (centre line {p})"))
            .collect();
        let _ = writeln!(
            out,
            "- corridor (widened by {}): {}",
            self.options.widen_hexes,
            corridor.join(", ")
        );
        let _ = writeln!(
            out,
            "- also kept reachable: {} occupied hexes and large regions\n",
            r.anchors
        );
        out.push_str(
            "| destination | kind | elevation | hex | verdict | steps | crossings |\n|---|---|---:|---:|---|---:|---|\n",
        );
        for d in &self.destinations {
            let verdict = if d.connected {
                "connected"
            } else if !d.reachable_before {
                "unreachable before the pass"
            } else {
                "NOT CONNECTED"
            };
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {verdict} | {} | {} |",
                d.destination.label,
                d.destination.kind.label(),
                d.destination.elevation,
                d.destination.hex,
                d.steps.map_or_else(|| "-".to_owned(), |s| s.to_string()),
                if d.crossings.is_empty() {
                    "-".to_owned()
                } else {
                    d.crossings.join(", ")
                }
            );
        }
        if !self.contacts.is_empty() {
            out.push_str(
                "\n| stair | elevations | hexes | cluster | state | why |\n|---|---|---|---:|---|---|\n",
            );
            for c in &self.contacts {
                let hexes: Vec<String> = c
                    .hexes
                    .iter()
                    .map(|h| h.map_or_else(|| "-".to_owned(), |h| h.to_string()))
                    .collect();
                let _ = writeln!(
                    out,
                    "| {} | {}-{} | {} | {} | {} | {} |",
                    c.link.label,
                    c.elevations[0],
                    c.elevations[1],
                    hexes.join(", "),
                    c.cluster.map_or_else(|| "-".to_owned(), |k| k.to_string()),
                    c.state.label(),
                    c.why
                );
            }
        }
        out
    }
}

// --- the graph ---------------------------------------------------------------

fn node(e: usize, hex: i32) -> usize {
    e * HEXES + hex as usize
}

fn split(n: usize) -> (usize, i32) {
    (n / HEXES, (n % HEXES) as i32)
}

/// Hex steps from each walkable hex to the nearest hex that is not (1
/// beside one or at the grid's edge), capped at `cap`; 0 off the walkable.
fn clearance(walk: &[bool], cap: u32) -> Vec<u32> {
    let mut dist = vec![u32::MAX; HEXES];
    let mut queue = VecDeque::new();
    for h in 0..HEXES as i32 {
        let i = h as usize;
        if !walk[i] {
            dist[i] = 0;
        } else if on_border(h) || neighbours(h).count() < 6 {
            dist[i] = 1;
            queue.push_back(h);
        }
    }
    for h in 0..HEXES as i32 {
        if dist[h as usize] == 0 && neighbours(h).any(|n| walk[n as usize]) {
            queue.push_back(h);
        }
    }
    while let Some(h) = queue.pop_front() {
        let d = dist[h as usize];
        if d >= cap {
            continue;
        }
        for n in neighbours(h) {
            if dist[n as usize] == u32::MAX {
                dist[n as usize] = d + 1;
                queue.push_back(n);
            }
        }
    }
    dist.iter()
        .map(|d| if *d == u32::MAX { cap } else { (*d).min(cap) })
        .collect()
}

/// Component labels of a walkable grid (in hex order) and their sizes.
fn label(walk: &[bool]) -> (Vec<u32>, Vec<usize>) {
    let mut out = vec![u32::MAX; HEXES];
    let mut sizes = Vec::new();
    for start in 0..HEXES as i32 {
        if !walk[start as usize] || out[start as usize] != u32::MAX {
            continue;
        }
        let id = sizes.len() as u32;
        let mut size = 0;
        out[start as usize] = id;
        let mut queue = VecDeque::from([start]);
        while let Some(h) = queue.pop_front() {
            size += 1;
            for n in neighbours(h) {
                if walk[n as usize] && out[n as usize] == u32::MAX {
                    out[n as usize] = id;
                    queue.push_back(n);
                }
            }
        }
        sizes.push(size);
    }
    (out, sizes)
}

/// The walkable hexes a route to `hex` may end on: the hex itself, else the
/// nearest ring (up to `radius`) that holds walkable hexes.
fn approach(walk: &[bool], hex: i32, radius: i32) -> Vec<i32> {
    if !(0..HEXES as i32).contains(&hex) {
        return Vec::new();
    }
    if walk[hex as usize] {
        return vec![hex];
    }
    for r in 1..=radius.max(0) {
        let ring: Vec<i32> = hexes_around(hex, r, true)
            .into_iter()
            .filter(|h| walk[*h as usize])
            .collect();
        if !ring.is_empty() {
            return ring;
        }
    }
    Vec::new()
}

/// A stair between two elevations of the map, as the graph sees it.
#[derive(Debug, Clone)]
struct Crossing {
    stair: usize,
    elevations: [usize; 2],
    grids: [Vec<i32>; 2],
    /// Per end: its grid hex nearest its landing (where the other end's
    /// walker arrives).
    arrival: [i32; 2],
}

/// The contacts of `map` and the crossings among them.
fn contacts_of(
    frame: &Frame,
    walk: &[Vec<bool>],
    stairs: &[StairLink],
    map: usize,
    reach: i32,
) -> (Vec<RouteContact>, Vec<Crossing>) {
    let mut contacts = Vec::new();
    let mut crossings = Vec::new();
    for (s, stair) in stairs.iter().enumerate() {
        let on_map = stair.ends.iter().filter(|end| end.map == map).count();
        if on_map == 0 {
            continue;
        }
        let elevations = stair.ends.map(|end| end.elevation);
        let mut contact = RouteContact {
            stair: s,
            link: stair.clone(),
            elevations,
            hexes: [None, None],
            cluster: None,
            state: ContactState::Foreign,
            why: String::new(),
            destinations: 0,
        };
        let mut grids: [Option<(Vec<i32>, i32)>; 2] = [None, None];
        for i in 0..2 {
            let end = stair.ends[i];
            if end.map != map {
                continue;
            }
            let Some(walkable) = walk.get(usize::from(end.elevation)) else {
                continue;
            };
            let found = crate::links::landing_grids(
                frame,
                walkable,
                end.point,
                stair.ends[1 - i].point,
                &BTreeSet::new(),
                reach.max(2),
            );
            if let Some((grid, _)) = found {
                let landing = frame
                    .hex_of_source(f64::from(end.point[0]), f64::from(end.point[1]))
                    .unwrap_or(grid[0]);
                let nearest = *grid
                    .iter()
                    .min_by_key(|h| {
                        (
                            HexGrid::lattice_distance(landing, **h).unwrap_or(i32::MAX),
                            **h,
                        )
                    })
                    .unwrap_or(&grid[0]);
                contact.hexes[i] = Some(nearest);
                grids[i] = Some((grid, nearest));
            }
        }
        if on_map == 1 {
            contact.why = "leads to another map: unchanged".into();
        } else if let [Some((g0, a0)), Some((g1, a1))] = grids {
            if elevations[0] == elevations[1] {
                contact.state = ContactState::Foreign;
                contact.why = "both ends on one elevation: unchanged".into();
            } else {
                contact.state = ContactState::Collapsed;
                crossings.push(Crossing {
                    stair: s,
                    elevations: elevations.map(usize::from),
                    grids: [g0, g1],
                    arrival: [a0, a1],
                });
            }
        } else {
            contact.state = ContactState::Unusable;
            contact.why = "no walkable hex at a landing: the build skips it".into();
        }
        contacts.push(contact);
    }
    (contacts, crossings)
}

struct Net {
    levels: usize,
    walk: Vec<Vec<bool>>,
    cost: Vec<Vec<u32>>,
    crossings: Vec<Crossing>,
    /// Node to its crossings: (crossing index, the end it stands on).
    exits: BTreeMap<usize, Vec<(usize, usize)>>,
}

struct Search {
    dist: Vec<u32>,
    prev: Vec<u32>,
    /// 0 for a step, crossing index + 1 for a crossing.
    via: Vec<u32>,
    goal: Option<usize>,
}

impl Search {
    /// The nodes from a source to `to`, and the crossings taken.
    fn path(&self, to: usize) -> (Vec<usize>, Vec<usize>) {
        let mut nodes = vec![to];
        let mut crossings = Vec::new();
        let mut at = to;
        while self.prev[at] != u32::MAX {
            if self.via[at] > 0 {
                crossings.push(self.via[at] as usize - 1);
            }
            at = self.prev[at] as usize;
            nodes.push(at);
        }
        nodes.reverse();
        crossings.reverse();
        (nodes, crossings)
    }
}

impl Net {
    fn new(walk: Vec<Vec<bool>>, crossings: Vec<Crossing>, options: &RouteOptions) -> Self {
        let cost = walk
            .iter()
            .map(|w| {
                clearance(w, options.open_clearance.max(1))
                    .into_iter()
                    .map(|c| {
                        STEP_COST + options.wall_penalty * options.open_clearance.saturating_sub(c)
                    })
                    .collect()
            })
            .collect();
        let mut exits: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (c, crossing) in crossings.iter().enumerate() {
            for i in 0..2 {
                for hex in &crossing.grids[i] {
                    exits
                        .entry(node(crossing.elevations[i], *hex))
                        .or_default()
                        .push((c, i));
                }
            }
        }
        Self {
            levels: walk.len(),
            walk,
            cost,
            crossings,
            exits,
        }
    }

    fn walkable(&self, n: usize) -> bool {
        let (e, h) = split(n);
        self.walk[e][h as usize]
    }

    /// `self` with `closed` hexes made not walkable (costs unchanged).
    fn closing(&self, closed: &[BTreeSet<i32>]) -> Net {
        let mut walk = self.walk.clone();
        for (e, hexes) in closed.iter().enumerate() {
            for h in hexes {
                walk[e][*h as usize] = false;
            }
        }
        Net {
            levels: self.levels,
            walk,
            cost: self.cost.clone(),
            crossings: self.crossings.clone(),
            exits: self.exits.clone(),
        }
    }

    /// The crossings leaving `n` that `allowed` lets through: (crossing,
    /// the node it arrives on).
    fn crossings_at(&self, n: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.exits
            .get(&n)
            .into_iter()
            .flatten()
            .filter_map(move |(c, i)| {
                let crossing = &self.crossings[*c];
                let to = node(crossing.elevations[1 - i], crossing.arrival[1 - i]);
                self.walkable(to).then_some((*c, to))
            })
    }

    /// Cheapest paths from `sources` (cost 0); `stair` gives a crossing's
    /// cost by stair index (`None`: closed). Stops at the first node `goal`
    /// accepts.
    fn search(
        &self,
        sources: &[usize],
        stair: &dyn Fn(usize) -> Option<u32>,
        goal: &dyn Fn(usize) -> bool,
    ) -> Search {
        let total = self.levels * HEXES;
        let mut dist = vec![u32::MAX; total];
        let mut prev = vec![u32::MAX; total];
        let mut via = vec![0u32; total];
        let mut heap = BinaryHeap::new();
        for s in sources {
            if *s < total && self.walkable(*s) && dist[*s] != 0 {
                dist[*s] = 0;
                heap.push(Reverse((0u32, *s)));
            }
        }
        while let Some(Reverse((d, n))) = heap.pop() {
            if d > dist[n] {
                continue;
            }
            if goal(n) {
                return Search {
                    dist,
                    prev,
                    via,
                    goal: Some(n),
                };
            }
            let (e, h) = split(n);
            for next in neighbours(h) {
                if !self.walk[e][next as usize] {
                    continue;
                }
                let m = node(e, next);
                let nd = d.saturating_add(self.cost[e][next as usize]);
                if nd < dist[m] {
                    dist[m] = nd;
                    prev[m] = n as u32;
                    via[m] = 0;
                    heap.push(Reverse((nd, m)));
                }
            }
            for (c, m) in self.crossings_at(n) {
                let Some(cost) = stair(self.crossings[c].stair) else {
                    continue;
                };
                let nd = d.saturating_add(cost);
                if nd < dist[m] {
                    dist[m] = nd;
                    prev[m] = n as u32;
                    via[m] = c as u32 + 1;
                    heap.push(Reverse((nd, m)));
                }
            }
        }
        Search {
            dist,
            prev,
            via,
            goal: None,
        }
    }

    /// The nodes a walk from `sources` reaches through the crossings
    /// `allowed` lets through (by stair index).
    fn reach(&self, sources: &[usize], allowed: &dyn Fn(usize) -> bool) -> Vec<bool> {
        let total = self.levels * HEXES;
        let mut seen = vec![false; total];
        let mut queue = VecDeque::new();
        for s in sources {
            if *s < total && self.walkable(*s) && !seen[*s] {
                seen[*s] = true;
                queue.push_back(*s);
            }
        }
        while let Some(n) = queue.pop_front() {
            let (e, h) = split(n);
            for next in neighbours(h) {
                let m = node(e, next);
                if self.walk[e][next as usize] && !seen[m] {
                    seen[m] = true;
                    queue.push_back(m);
                }
            }
            for (c, m) in self.crossings_at(n) {
                if allowed(self.crossings[c].stair) && !seen[m] {
                    seen[m] = true;
                    queue.push_back(m);
                }
            }
        }
        seen
    }
}

/// Something that must stay reachable: a listed destination (its index)
/// or an anchor, with the nodes a route may end on.
#[derive(Debug, Clone)]
struct Target {
    destination: Option<usize>,
    /// A large region (its nodes are no holdings).
    region: bool,
    nodes: Vec<usize>,
}

/// Snapped entrance nodes; the fallback when none is given or snaps.
fn entrance_nodes(walk: &[Vec<bool>], entrances: &[(u8, i32)], radius: i32) -> Vec<usize> {
    let mut out: Vec<usize> = entrances
        .iter()
        .filter(|(e, _)| usize::from(*e) < walk.len())
        .flat_map(|(e, h)| {
            approach(&walk[usize::from(*e)], *h, radius)
                .into_iter()
                .take(1)
                .map(move |a| node(usize::from(*e), a))
        })
        .collect();
    if out.is_empty()
        && let Some(first) = walk.first()
    {
        let centre = 100 * 200 + 100;
        if let Some(h) = (0..HEXES as i32)
            .filter(|h| first[*h as usize])
            .min_by_key(|h| {
                (
                    HexGrid::lattice_distance(centre, *h).unwrap_or(i32::MAX),
                    *h,
                )
            })
        {
            out.push(node(0, h));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The anchors and destinations as targets, explicit ones first.
fn targets_of(
    walk: &[Vec<bool>],
    destinations: &[RouteDestination],
    occupied: &[(u8, i32)],
    before_regions: Option<&[bool]>,
    options: &RouteOptions,
) -> Vec<Target> {
    let mut out = Vec::new();
    for (i, d) in destinations.iter().enumerate() {
        let e = usize::from(d.elevation);
        let nodes = walk.get(e).map_or_else(Vec::new, |w| {
            approach(w, d.hex, options.approach_radius)
                .into_iter()
                .map(|h| node(e, h))
                .collect()
        });
        out.push(Target {
            destination: Some(i),
            region: false,
            nodes,
        });
    }
    for (e, h) in occupied {
        let e = usize::from(*e);
        let Some(w) = walk.get(e) else {
            continue;
        };
        let nodes: Vec<usize> = approach(w, *h, 1).into_iter().map(|h| node(e, h)).collect();
        if !nodes.is_empty() {
            out.push(Target {
                destination: None,
                region: false,
                nodes,
            });
        }
    }
    // Large regions reached before.
    if let Some(reached) = before_regions {
        for (e, w) in walk.iter().enumerate() {
            let (labels, sizes) = label(w);
            let mut members: Vec<Vec<usize>> = vec![Vec::new(); sizes.len()];
            for h in 0..HEXES {
                if labels[h] != u32::MAX {
                    members[labels[h] as usize].push(node(e, h as i32));
                }
            }
            for (id, nodes) in members.into_iter().enumerate() {
                if sizes[id] > options.keep_regions_over_hexes && nodes.iter().any(|n| reached[*n])
                {
                    out.push(Target {
                        destination: None,
                        region: true,
                        nodes,
                    });
                }
            }
        }
    }
    out
}

/// Step 5: makes every target `before` reached reachable with `kept`
/// crossings and `closed` hexes, restoring crossings (cheapest first) and,
/// failing that, reopening every pocket. Returns the restored stairs.
#[allow(clippy::too_many_arguments)]
fn ensure(
    net: &Net,
    entry: &[usize],
    targets: &[Target],
    before: &[bool],
    kept: &mut BTreeSet<usize>,
    closed: &mut [BTreeSet<i32>],
    reopened: &mut bool,
    options: &RouteOptions,
) -> Vec<usize> {
    let mut restored = Vec::new();
    let penalty = new_crossing_penalty(options);
    for _ in 0..=net.crossings.len() + 1 {
        let current = net.closing(closed);
        let reach = current.reach(entry, &|s| kept.contains(&s));
        let Some(stranded) = targets
            .iter()
            .find(|t| t.nodes.iter().any(|n| before[*n]) && !t.nodes.iter().any(|n| reach[*n]))
        else {
            break;
        };
        let sources: Vec<usize> = (0..reach.len()).filter(|n| reach[*n]).collect();
        let goal: BTreeSet<usize> = stranded.nodes.iter().copied().collect();
        let search = current.search(
            &sources,
            &|s| {
                Some(if kept.contains(&s) {
                    options.crossing_cost
                } else {
                    options.crossing_cost.saturating_add(penalty)
                })
            },
            &|n| goal.contains(&n),
        );
        let added: Vec<usize> = match search.goal {
            Some(g) => search
                .path(g)
                .1
                .into_iter()
                .map(|c| net.crossings[c].stair)
                .filter(|s| !kept.contains(s))
                .collect(),
            None => Vec::new(),
        };
        if !added.is_empty() {
            for s in added {
                if kept.insert(s) {
                    restored.push(s);
                }
            }
            continue;
        }
        if closed.iter().any(|c| !c.is_empty()) {
            closed.iter_mut().for_each(BTreeSet::clear);
            *reopened = true;
            continue;
        }
        break;
    }
    restored
}

/// Step 3b: while two groups of elevations that `kept` crossings leave
/// apart both hold something (`holds`: an entrance, a destination or an
/// occupied hex on that elevation) and some crossing of the map joins them,
/// the best such crossing is kept: the most landings `before` reached, then
/// the most open, then the lowest stair. Reach from this map's entrance is
/// not asked: a floor may be reached only through another map (a door in),
/// and its stair is then still the only way between it and the rest of the
/// map. Returns the stairs kept here.
fn join_floors(
    net: &Net,
    holds: &[bool],
    before: &[bool],
    openness: &dyn Fn(&Crossing) -> u32,
    kept: &mut BTreeSet<usize>,
) -> BTreeSet<usize> {
    let mut joined = BTreeSet::new();
    loop {
        // Elevation groups under the kept crossings (one to three levels).
        let mut group: Vec<usize> = (0..net.levels).collect();
        let find = |group: &[usize], mut e: usize| {
            while group[e] != e {
                e = group[e];
            }
            e
        };
        for x in net.crossings.iter().filter(|x| kept.contains(&x.stair)) {
            let (a, b) = (find(&group, x.elevations[0]), find(&group, x.elevations[1]));
            group[a.max(b)] = a.min(b);
        }
        let holding =
            |g: usize| (0..net.levels).any(|e| holds.get(e) == Some(&true) && find(&group, e) == g);
        let best = net
            .crossings
            .iter()
            .filter(|x| {
                let (a, b) = (find(&group, x.elevations[0]), find(&group, x.elevations[1]));
                a != b && holding(a) && holding(b)
            })
            .max_by_key(|x| {
                (
                    (0..2)
                        .filter(|i| before[node(x.elevations[*i], x.arrival[*i])])
                        .count(),
                    openness(x),
                    Reverse(x.stair),
                )
            });
        let Some(x) = best else {
            break;
        };
        kept.insert(x.stair);
        joined.insert(x.stair);
    }
    joined
}

fn new_crossing_penalty(options: &RouteOptions) -> u32 {
    STEP_COST.saturating_mul(2 * options.min_crossing_spacing_hexes.max(0) as u32)
}

/// Hex steps between two crossings' landings on a shared elevation; `None`
/// when they share none.
fn spacing(a: &Crossing, b: &Crossing) -> Option<i32> {
    let mut best: Option<i32> = None;
    for i in 0..2 {
        for j in 0..2 {
            if a.elevations[i] == b.elevations[j] {
                let d = HexGrid::lattice_distance(a.arrival[i], b.arrival[j]).unwrap_or(i32::MAX);
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
    }
    best
}

/// Step 4 on one elevation: the pockets of `walk` holding nothing of
/// `holdings`.
fn pockets(walk: &[bool], holdings: &BTreeSet<i32>, options: &RouteOptions) -> Vec<Vec<i32>> {
    let radius = options.dead_end_neck_hexes.div_ceil(2).max(1) as u32;
    let clear = clearance(walk, radius + 2);
    let core: Vec<bool> = (0..HEXES).map(|h| walk[h] && clear[h] > radius).collect();
    let (core_labels, core_sizes) = label(&core);
    // Each core component widened back by the radius.
    let mut members: Vec<Vec<i32>> = vec![Vec::new(); core_sizes.len()];
    for h in 0..HEXES {
        if core_labels[h] != u32::MAX {
            members[core_labels[h] as usize].push(h as i32);
        }
    }
    let widen = |from: &[i32]| -> Vec<bool> {
        let mut seen = vec![false; HEXES];
        let mut queue = VecDeque::new();
        for h in from {
            seen[*h as usize] = true;
            queue.push_back((*h, 0u32));
        }
        while let Some((h, d)) = queue.pop_front() {
            if d >= radius {
                continue;
            }
            for n in neighbours(h) {
                if walk[n as usize] && !seen[n as usize] {
                    seen[n as usize] = true;
                    queue.push_back((n, d + 1));
                }
            }
        }
        seen
    };
    let mut big: Vec<i32> = Vec::new();
    for hexes in &members {
        let size = widen(hexes).iter().filter(|v| **v).count();
        if size > options.dead_end_max_hexes {
            big.extend(hexes);
        }
    }
    if big.is_empty() {
        return Vec::new();
    }
    let open = widen(&big);
    let rest: Vec<bool> = (0..HEXES).map(|h| walk[h] && !open[h]).collect();
    let (labels, sizes) = label(&rest);
    let mut groups: Vec<Vec<i32>> = vec![Vec::new(); sizes.len()];
    for h in 0..HEXES {
        if labels[h] != u32::MAX {
            groups[labels[h] as usize].push(h as i32);
        }
    }
    let mut out = Vec::new();
    for group in groups {
        if group.len() > options.dead_end_max_hexes
            || group.iter().any(|h| holdings.contains(h))
            || group.iter().filter(|h| core[**h as usize]).count() >= options.plaza_core_hexes
        {
            continue;
        }
        let mouth: Vec<i32> = group
            .iter()
            .copied()
            .filter(|h| neighbours(*h).any(|n| open[n as usize]))
            .collect();
        if mouth.is_empty() || mouth.len() > options.dead_end_neck_hexes + 1 {
            continue;
        }
        // One connected mouth: a loop back onto the open ground is no
        // dead end.
        let mouth_set: BTreeSet<i32> = mouth.iter().copied().collect();
        let mut seen = BTreeSet::from([mouth[0]]);
        let mut queue = VecDeque::from([mouth[0]]);
        while let Some(h) = queue.pop_front() {
            for n in neighbours(h) {
                if mouth_set.contains(&n) && seen.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        if seen.len() != mouth.len() {
            continue;
        }
        // Depth in hex layers from the mouth.
        let in_group: BTreeSet<i32> = group.iter().copied().collect();
        let mut depth: BTreeMap<i32, u32> = mouth.iter().map(|h| (*h, 1)).collect();
        let mut queue: VecDeque<i32> = mouth.iter().copied().collect();
        while let Some(h) = queue.pop_front() {
            let d = depth[&h];
            for n in neighbours(h) {
                if in_group.contains(&n) && !depth.contains_key(&n) {
                    depth.insert(n, d + 1);
                    queue.push_back(n);
                }
            }
        }
        let deepest = depth.values().copied().max().unwrap_or(0);
        if deepest < options.dead_end_min_depth {
            continue;
        }
        out.push(group);
    }
    out
}

/// The depth and mouth of a closed pocket, for the report.
fn pocket_shape(walk: &[bool], hexes: &[i32]) -> (usize, u32) {
    let set: BTreeSet<i32> = hexes.iter().copied().collect();
    let mouth: Vec<i32> = hexes
        .iter()
        .copied()
        .filter(|h| neighbours(*h).any(|n| walk[n as usize] && !set.contains(&n)))
        .collect();
    let mut depth: BTreeMap<i32, u32> = mouth.iter().map(|h| (*h, 1)).collect();
    let mut queue: VecDeque<i32> = mouth.iter().copied().collect();
    while let Some(h) = queue.pop_front() {
        let d = depth[&h];
        for n in neighbours(h) {
            if set.contains(&n) && !depth.contains_key(&n) {
                depth.insert(n, d + 1);
                queue.push_back(n);
            }
        }
    }
    (mouth.len(), depth.values().copied().max().unwrap_or(0))
}

/// `centre` widened by `rings` through `walk`.
fn widen(walk: &[bool], centre: &BTreeSet<i32>, rings: u32) -> BTreeSet<i32> {
    let mut seen: BTreeSet<i32> = centre.clone();
    let mut queue: VecDeque<(i32, u32)> = centre.iter().map(|h| (*h, 0)).collect();
    while let Some((h, d)) = queue.pop_front() {
        if d >= rings {
            continue;
        }
        for n in neighbours(h) {
            if walk[n as usize] && seen.insert(n) {
                queue.push_back((n, d + 1));
            }
        }
    }
    seen
}

/// The final routes: per listed destination, the path from the entrances
/// over `net` with `kept` crossings (one search: the cheapest-path tree).
fn final_routes(
    net: &Net,
    entry: &[usize],
    targets: &[Target],
    kept: &BTreeSet<usize>,
    options: &RouteOptions,
) -> Vec<Option<(Vec<usize>, Vec<usize>)>> {
    let search = net.search(
        entry,
        &|s| kept.contains(&s).then_some(options.crossing_cost),
        &|_| false,
    );
    targets
        .iter()
        .filter(|t| t.destination.is_some())
        .map(|t| {
            let best = t
                .nodes
                .iter()
                .copied()
                .filter(|n| search.dist[*n] != u32::MAX)
                .min_by_key(|n| (search.dist[*n], *n))?;
            Some(search.path(best))
        })
        .collect()
}

/// Plan the coherent routes of one map (module notes).
pub fn plan_routes(input: &RouteInput) -> Result<RoutePlan, BuildError> {
    let options = &input.options;
    let levels = input.walkable.len();
    if !(1..=3).contains(&levels) {
        return Err(BuildError::Input(format!(
            "coherent routes: {levels} elevations; a map has one to three"
        )));
    }
    if let Some(w) = input.walkable.iter().find(|w| w.len() != HEXES) {
        return Err(BuildError::Input(format!(
            "coherent routes: a walkable mask has {} entries; a map has 40000 hexes",
            w.len()
        )));
    }
    if let Some(d) = input
        .destinations
        .iter()
        .find(|d| usize::from(d.elevation) >= levels || !(0..HEXES as i32).contains(&d.hex))
    {
        return Err(BuildError::Input(format!(
            "coherent routes: destination {} is on elevation {} hex {}, outside the map",
            d.label, d.elevation, d.hex
        )));
    }
    if options.widen_hexes > 3 {
        return Err(BuildError::Input(format!(
            "coherent routes: widen_hexes {} (0 to 3)",
            options.widen_hexes
        )));
    }
    let walk: Vec<Vec<bool>> = input.walkable.to_vec();
    let (mut contacts, crossings) = contacts_of(
        input.frame,
        &walk,
        input.stairs,
        input.map,
        options.landing_reach,
    );
    let net = Net::new(walk.clone(), crossings, options);
    let entry = entrance_nodes(&walk, &input.entrances, options.approach_radius);
    let before = net.reach(&entry, &|_| true);
    let targets = targets_of(
        &walk,
        &input.destinations,
        &input.occupied,
        Some(&before),
        options,
    );
    let reached_before = |t: &Target| t.nodes.iter().any(|n| before[*n]);

    // Step 2: the backbone, destinations by their distance first.
    let open_search = net.search(&entry, &|_| Some(options.crossing_cost), &|_| false);
    let distance = |t: &Target| {
        t.nodes
            .iter()
            .map(|n| open_search.dist[*n])
            .min()
            .unwrap_or(u32::MAX)
    };
    let mut order: Vec<usize> = (0..targets.len()).collect();
    order.sort_by_key(|i| {
        let t = &targets[*i];
        (
            t.destination.is_none(),
            distance(t),
            t.destination
                .map(|d| input.destinations[d].label.clone())
                .unwrap_or_default(),
            *i,
        )
    });
    let comps: Vec<Vec<u32>> = walk.iter().map(|w| label(w).0).collect();
    let comp_of = |n: usize| {
        let (e, h) = split(n);
        (e, comps[e][h as usize])
    };
    let mut tree = vec![false; levels * HEXES];
    let mut tree_nodes: Vec<usize> = Vec::new();
    let mut tree_comps: BTreeSet<(usize, u32)> = BTreeSet::new();
    for n in &entry {
        tree[*n] = true;
        tree_nodes.push(*n);
        tree_comps.insert(comp_of(*n));
    }
    let mut kept: BTreeSet<usize> = BTreeSet::new();
    let mut backbone_uses: BTreeMap<usize, usize> = BTreeMap::new();
    let mut over_cap = false;
    let penalty = new_crossing_penalty(options);
    for i in order {
        let target = &targets[i];
        if !reached_before(target) || target.nodes.iter().any(|n| tree[*n]) {
            continue;
        }
        if target.destination.is_none()
            && target
                .nodes
                .iter()
                .any(|n| tree_comps.contains(&comp_of(*n)))
        {
            continue;
        }
        let goal: BTreeSet<usize> = target.nodes.iter().copied().collect();
        let full = kept.len() >= options.max_crossings;
        let search = net.search(
            &tree_nodes,
            &|s| {
                Some(if kept.contains(&s) {
                    options.crossing_cost
                } else if full {
                    options.crossing_cost.saturating_add(OVER_CAP)
                } else {
                    options.crossing_cost.saturating_add(penalty)
                })
            },
            &|n| goal.contains(&n),
        );
        let Some(g) = search.goal else {
            continue;
        };
        let (nodes, used) = search.path(g);
        for n in nodes {
            if !tree[n] {
                tree[n] = true;
                tree_nodes.push(n);
                tree_comps.insert(comp_of(n));
            }
        }
        for c in used {
            let s = net.crossings[c].stair;
            if !kept.contains(&s) && full {
                over_cap = true;
            }
            kept.insert(s);
            if target.destination.is_some() {
                *backbone_uses.entry(s).or_default() += 1;
            }
        }
    }
    let backbone: BTreeSet<usize> = kept.clone();

    // Step 3: clusters, and the fill.
    let crossing_of: BTreeMap<usize, usize> = net
        .crossings
        .iter()
        .enumerate()
        .map(|(c, x)| (x.stair, c))
        .collect();
    let mut parent: Vec<usize> = (0..net.crossings.len()).collect();
    fn root(parent: &mut [usize], mut a: usize) -> usize {
        while parent[a] != a {
            parent[a] = parent[parent[a]];
            a = parent[a];
        }
        a
    }
    for a in 0..net.crossings.len() {
        for b in a + 1..net.crossings.len() {
            let (x, y) = (&net.crossings[a], &net.crossings[b]);
            let mut pa = x.elevations;
            pa.sort_unstable();
            let mut pb = y.elevations;
            pb.sort_unstable();
            if pa == pb && spacing(x, y).is_some_and(|d| d <= options.cluster_radius_hexes) {
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                parent[ra.max(rb)] = ra.min(rb);
            }
        }
    }
    let mut cluster_ids: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cluster_of = vec![0usize; net.crossings.len()];
    for (c, slot) in cluster_of.iter_mut().enumerate() {
        let r = root(&mut parent, c);
        let next = cluster_ids.len();
        *slot = *cluster_ids.entry(r).or_insert(next);
    }
    let clusters = cluster_ids.len();
    let clearance_at: Vec<Vec<u32>> = walk.iter().map(|w| clearance(w, 8)).collect();
    let openness = |x: &Crossing| -> u32 {
        (0..2)
            .map(|i| clearance_at[x.elevations[i]][x.arrival[i] as usize])
            .sum()
    };
    // Distance (steps) from the backbone, per elevation.
    let mut from_backbone: Vec<Vec<u32>> = vec![vec![u32::MAX; HEXES]; levels];
    {
        let mut queue = VecDeque::new();
        for n in &tree_nodes {
            let (e, h) = split(*n);
            from_backbone[e][h as usize] = 0;
            queue.push_back((e, h));
        }
        while let Some((e, h)) = queue.pop_front() {
            let d = from_backbone[e][h as usize];
            for n in neighbours(h) {
                if walk[e][n as usize] && from_backbone[e][n as usize] == u32::MAX {
                    from_backbone[e][n as usize] = d + 1;
                    queue.push_back((e, n));
                }
            }
        }
    }
    let mut filled: BTreeSet<usize> = BTreeSet::new();
    if kept.len() < options.min_crossings {
        let represented: BTreeSet<usize> = kept
            .iter()
            .filter_map(|s| crossing_of.get(s).map(|c| cluster_of[*c]))
            .collect();
        // Each unrepresented cluster's most open crossing.
        let mut candidates: Vec<(u32, usize, usize)> = Vec::new();
        for k in 0..clusters {
            if represented.contains(&k) {
                continue;
            }
            let Some(best) = (0..net.crossings.len())
                .filter(|c| cluster_of[*c] == k)
                .filter(|c| {
                    let x = &net.crossings[*c];
                    (0..2).all(|i| before[node(x.elevations[i], x.arrival[i])])
                })
                .max_by_key(|c| {
                    (
                        openness(&net.crossings[*c]),
                        Reverse(net.crossings[*c].stair),
                    )
                })
            else {
                continue;
            };
            let x = &net.crossings[best];
            let near = (0..2)
                .map(|i| from_backbone[x.elevations[i]][x.arrival[i] as usize])
                .min()
                .unwrap_or(u32::MAX);
            candidates.push((near, x.stair, best));
        }
        candidates.sort_unstable();
        for (_, stair, c) in candidates {
            if kept.len() >= options.min_crossings.min(options.max_crossings) {
                break;
            }
            let x = &net.crossings[c];
            let spaced = kept.iter().all(|s| {
                crossing_of
                    .get(s)
                    .and_then(|k| spacing(x, &net.crossings[*k]))
                    .is_none_or(|d| d >= options.min_crossing_spacing_hexes)
            });
            if spaced {
                kept.insert(stair);
                filled.insert(stair);
            }
        }
    }

    // Step 3b: floors the map's stairs join stay joined.
    let holds: Vec<bool> = {
        let mut holds = vec![false; levels];
        for n in entry
            .iter()
            .chain(targets.iter().filter(|t| !t.region).flat_map(|t| &t.nodes))
        {
            holds[split(*n).0] = true;
        }
        holds
    };
    let joined = join_floors(&net, &holds, &before, &openness, &mut kept);

    // Step 5 first on the graph without pockets.
    let mut closed: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); levels];
    let mut reopened = false;
    let mut restored = ensure(
        &net,
        &entry,
        &targets,
        &before,
        &mut kept,
        &mut closed,
        &mut reopened,
        options,
    );

    // Step 4: pockets, holding nothing that matters.
    let mut routes = final_routes(&net, &entry, &targets, &kept, options);
    let mut pocket_list: Vec<Pocket> = Vec::new();
    if options.prune_dead_ends {
        let mut holdings: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); levels];
        for n in &entry {
            let (e, h) = split(*n);
            holdings[e].insert(h);
        }
        for t in &targets {
            if t.region {
                continue;
            }
            for n in &t.nodes {
                let (e, h) = split(*n);
                holdings[e].insert(h);
            }
        }
        for d in &input.destinations {
            holdings[usize::from(d.elevation)].insert(d.hex);
        }
        for (e, h) in &input.occupied {
            if let Some(set) = holdings.get_mut(usize::from(*e)) {
                set.insert(*h);
            }
        }
        for route in routes.iter().flatten() {
            for n in &route.0 {
                let (e, h) = split(*n);
                holdings[e].insert(h);
            }
        }
        for x in &net.crossings {
            if kept.contains(&x.stair) {
                for i in 0..2 {
                    holdings[x.elevations[i]].extend(x.grids[i].iter().copied());
                }
            }
        }
        for c in &contacts {
            if matches!(c.state, ContactState::Foreign | ContactState::Unusable) {
                for i in 0..2 {
                    if c.link.ends[i].map == input.map
                        && let (Some(h), Some(set)) =
                            (c.hexes[i], holdings.get_mut(usize::from(c.elevations[i])))
                    {
                        set.insert(h);
                        set.extend(neighbours(h));
                    }
                }
            }
        }
        for (e, w) in walk.iter().enumerate() {
            for hexes in pockets(w, &holdings[e], options) {
                closed[e].extend(hexes.iter().copied());
                let (mouth, depth) = pocket_shape(w, &hexes);
                pocket_list.push(Pocket {
                    elevation: e as u8,
                    hexes,
                    mouth,
                    depth,
                });
            }
        }
        let more = ensure(
            &net,
            &entry,
            &targets,
            &before,
            &mut kept,
            &mut closed,
            &mut reopened,
            options,
        );
        if reopened {
            pocket_list.clear();
        }
        if !more.is_empty() || reopened || !pocket_list.is_empty() {
            restored.extend(more);
            routes = final_routes(&net.closing(&closed), &entry, &targets, &kept, options);
        }
    }

    // Step 6: corridors.
    let after = net.closing(&closed);
    let mut path: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); levels];
    for route in routes.iter().flatten() {
        for n in &route.0 {
            let (e, h) = split(*n);
            path[e].insert(h);
        }
    }
    let elevations: Vec<ElevationRoutes> = (0..levels)
        .map(|e| ElevationRoutes {
            elevation: e as u8,
            path: path[e].iter().copied().collect(),
            corridor: widen(&after.walk[e], &path[e], options.widen_hexes)
                .into_iter()
                .collect(),
            closed: closed[e].iter().copied().collect(),
        })
        .collect();

    // The account.
    let mut crossing_uses: BTreeMap<usize, usize> = BTreeMap::new();
    let mut destinations = Vec::new();
    let reach_after = after.reach(&entry, &|s| kept.contains(&s));
    let mut route_iter = routes.into_iter();
    for target in &targets {
        let Some(d) = target.destination else {
            continue;
        };
        let route = route_iter.next().flatten();
        let mut used_labels = Vec::new();
        if let Some((_, used)) = &route {
            for c in used {
                let s = net.crossings[*c].stair;
                *crossing_uses.entry(s).or_default() += 1;
                used_labels.push(input.stairs[s].label.clone());
            }
        }
        destinations.push(DestinationRoute {
            destination: input.destinations[d].clone(),
            approach: route
                .as_ref()
                .and_then(|(nodes, _)| nodes.last().map(|n| split(*n).1))
                .or_else(|| target.nodes.first().map(|n| split(*n).1)),
            reachable_before: reached_before(target),
            connected: target.nodes.iter().any(|n| reach_after[*n]),
            steps: route
                .as_ref()
                .map(|(nodes, _)| nodes.len().saturating_sub(1)),
            crossings: used_labels,
        });
    }
    let restored_set: BTreeSet<usize> = restored.iter().copied().collect();
    for contact in &mut contacts {
        if contact.state != ContactState::Collapsed {
            continue;
        }
        let s = contact.stair;
        contact.cluster = crossing_of.get(&s).map(|c| cluster_of[*c]);
        contact.destinations = crossing_uses.get(&s).copied().unwrap_or(0);
        if kept.contains(&s) {
            contact.state = ContactState::Canonical;
            contact.why = if restored_set.contains(&s) {
                "restored: something is reached only through it".into()
            } else if filled.contains(&s) {
                "filled: the most open crossing of its cluster, well spaced".into()
            } else if joined.contains(&s) {
                format!(
                    "joins floors: no other kept stair of this map joins elevation {} to \
                     elevation {}, and both hold something",
                    contact.elevations[0], contact.elevations[1]
                )
            } else if backbone.contains(&s) {
                format!(
                    "backbone ({} destinations on it)",
                    backbone_uses.get(&s).copied().unwrap_or(0)
                )
            } else {
                "kept".into()
            };
        } else {
            let reached = crossing_of.get(&s).is_some_and(|c| {
                let x = &net.crossings[*c];
                (0..2).any(|i| before[node(x.elevations[i], x.arrival[i])])
            });
            contact.why = match contact.cluster {
                Some(k)
                    if kept
                        .iter()
                        .any(|t| crossing_of.get(t).is_some_and(|c| cluster_of[*c] == k)) =>
                {
                    format!("redundant: cluster {k} has a canonical crossing")
                }
                _ if !reached => "unused: no walk from this map's entrance reaches its \
                                  landings, and no floor needs it"
                    .into(),
                _ => "redundant: the backbone crosses elsewhere".into(),
            };
        }
    }
    let count = |state: ContactState| contacts.iter().filter(|c| c.state == state).count();
    let report = RouteReport {
        destinations_listed: destinations.len(),
        destinations_connected: destinations.iter().filter(|d| d.connected).count(),
        unreachable_before: destinations.iter().filter(|d| !d.reachable_before).count(),
        crossings: net.crossings.len(),
        clusters,
        canonical: count(ContactState::Canonical),
        collapsed: count(ContactState::Collapsed),
        restored: restored_set.len(),
        filled: filled.difference(&restored_set).count(),
        joined: joined.len(),
        foreign: count(ContactState::Foreign),
        unusable: count(ContactState::Unusable),
        over_cap,
        pockets_closed: pocket_list.len(),
        hexes_closed: closed.iter().map(BTreeSet::len).sum(),
        reopened,
        corridor_hexes: elevations.iter().map(|e| e.corridor.len()).collect(),
        path_hexes: elevations.iter().map(|e| e.path.len()).collect(),
        anchors: targets.iter().filter(|t| t.destination.is_none()).count(),
    };
    Ok(RoutePlan {
        map: input.map,
        options: options.clone(),
        entrances: entry
            .iter()
            .map(|n| {
                let (e, h) = split(*n);
                (e as u8, h)
            })
            .collect(),
        elevations,
        contacts,
        destinations,
        occupied: input.occupied.clone(),
        pockets: pocket_list,
        report,
    })
}

// --- in the build -------------------------------------------------------------

/// What the build made of a map's [`RoutePlan`] ([`crate::BuiltMap::routes`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteBuildReport {
    /// Stairs dropped (labels), as the plan collapsed them.
    pub collapsed: Vec<String>,
    /// Stairs the plan collapsed that the written grid still needs: kept.
    pub restored: Vec<String>,
    /// Plan contacts not found among the layer's stairs (labels).
    pub missing: Vec<String>,
    /// Per elevation, hexes made not walkable as pockets.
    pub closed_hexes: Vec<usize>,
    pub pockets_closed: usize,
    /// Pockets left open: `elevation e hex h: why`.
    pub pockets_kept: Vec<String>,
    /// Every pocket reopened by the guarantee on the written grid.
    pub reopened: bool,
    /// Every listed destination and whether the builder's own reach from
    /// the layer's start (after closing) gets there.
    pub destinations: Vec<(RouteDestination, bool)>,
    /// Destinations the plan connects that the builder's reach does not.
    pub disagreements: Vec<String>,
}

impl RouteBuildReport {
    /// Whether the builder's reach agrees with the plan.
    pub fn agrees(&self) -> bool {
        self.disagreements.is_empty()
    }

    /// The build's lines for `map-report.md`, under the plan's section.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from("### Routes as built\n\n");
        let _ = writeln!(
            out,
            "- stairs dropped: {}{}",
            self.collapsed.len(),
            if self.restored.is_empty() {
                String::new()
            } else {
                format!(
                    "; kept because the written grid needs them: {}",
                    self.restored.join(", ")
                )
            }
        );
        if !self.missing.is_empty() {
            let _ = writeln!(
                out,
                "- plan stairs not among the layer's: {}",
                self.missing.join(", ")
            );
        }
        let _ = writeln!(
            out,
            "- pockets closed: {} ({} hexes){}",
            self.pockets_closed,
            self.closed_hexes.iter().sum::<usize>(),
            if self.reopened {
                ", every pocket reopened: closing stranded something"
            } else {
                ""
            }
        );
        for line in &self.pockets_kept {
            let _ = writeln!(out, "- pocket left open: {line}");
        }
        let reached = self.destinations.iter().filter(|(_, r)| *r).count();
        let _ = writeln!(
            out,
            "- builder reach: {reached} of {} destinations reached from the start",
            self.destinations.len()
        );
        for (d, r) in &self.destinations {
            if matches!(
                d.kind,
                DestinationKind::Npc | DestinationKind::TeleportDoor | DestinationKind::Exit
            ) || !r
            {
                let _ = writeln!(
                    out,
                    "  - {} {} (elevation {}, hex {}): {}",
                    d.kind.label(),
                    d.label,
                    d.elevation,
                    d.hex,
                    if *r { "reached" } else { "NOT reached" }
                );
            }
        }
        let _ = writeln!(
            out,
            "- **routes check: {} disagreements**",
            self.disagreements.len()
        );
        for line in &self.disagreements {
            let _ = writeln!(out, "  - {line}");
        }
        out
    }
}

/// Applies every map's plan before the stairs are resolved (module
/// notes): closes pockets on the builder's grids and returns the stairs to
/// drop, with why.
pub(crate) fn apply(plans: &mut [MapPlan], layer: &LayerInput) -> BTreeMap<usize, String> {
    let mut drop: BTreeMap<usize, String> = BTreeMap::new();
    for (m, map) in plans.iter_mut().enumerate() {
        let Some(plan) = map.input.options.routes.clone() else {
            continue;
        };
        let levels = map.elevations.len();
        let walk: Vec<Vec<bool>> = map.elevations.iter().map(|e| e.walkable.clone()).collect();
        let options = &plan.options;
        let mut report = RouteBuildReport::default();
        // The plan's contacts among the layer's stairs.
        let mut collapsed: BTreeSet<usize> = BTreeSet::new();
        for contact in &plan.contacts {
            let found = layer.stairs.iter().position(|s| *s == contact.link);
            match (found, contact.state) {
                (Some(s), ContactState::Collapsed)
                    if contact.link.ends.iter().all(|end| end.map == m) =>
                {
                    collapsed.insert(s);
                }
                (None, _) => report.missing.push(contact.link.label.clone()),
                _ => {}
            }
        }
        let (_, crossings) =
            contacts_of(&map.frame, &walk, &layer.stairs, m, options.landing_reach);
        let net = Net::new(walk.clone(), crossings, options);
        let entry = entrance_nodes(&walk, &plan.entrances, options.approach_radius);
        let before = net.reach(&entry, &|_| true);
        let destinations: Vec<RouteDestination> = plan
            .destinations
            .iter()
            .map(|d| d.destination.clone())
            .collect();
        let targets = targets_of(&walk, &destinations, &plan.occupied, Some(&before), options);
        // Pockets that still hold nothing on the written grid.
        let mut holds: Vec<BTreeMap<i32, String>> = vec![BTreeMap::new(); levels];
        for (e, elevation) in map.elevations.iter().enumerate() {
            for hex in &elevation.door_hexes {
                holds[e].insert(*hex, "a door".into());
                for n in neighbours(*hex) {
                    holds[e].entry(n).or_insert_with(|| "a door".into());
                }
            }
            for p in elevation
                .placements
                .iter()
                .chain(elevation.hidden_placements.iter())
            {
                if matches!(p.role, Role::Item | Role::Container | Role::Door) {
                    holds[e]
                        .entry(p.hex)
                        .or_insert_with(|| format!("{} {}", p.role.label(), p.reference));
                }
            }
        }
        for (i, critter) in map.input.critters.iter().enumerate() {
            let e = map.critter_elevation.get(i).copied().unwrap_or(0);
            if let (Some(hex), Some(set)) = (
                map.frame.hex_of_source(
                    f64::from(critter.position[0]),
                    f64::from(critter.position[1]),
                ),
                holds.get_mut(e),
            ) {
                set.entry(hex)
                    .or_insert_with(|| format!("critter {}", critter.reference));
            }
        }
        for x in &net.crossings {
            if !collapsed.contains(&x.stair) {
                for i in 0..2 {
                    for h in &x.grids[i] {
                        holds[x.elevations[i]]
                            .entry(*h)
                            .or_insert_with(|| format!("stairs {}", layer.stairs[x.stair].label));
                    }
                }
            }
        }
        let mut closed: Vec<BTreeSet<i32>> = vec![BTreeSet::new(); levels];
        let mut closed_pockets = 0;
        for pocket in &plan.pockets {
            let e = usize::from(pocket.elevation);
            if e >= levels {
                continue;
            }
            if let Some((hex, what)) = pocket
                .hexes
                .iter()
                .find_map(|h| holds[e].get(h).map(|w| (*h, w)))
            {
                report.pockets_kept.push(format!(
                    "elevation {e} hex {}: hex {hex} holds {what}",
                    pocket.hexes[0]
                ));
                continue;
            }
            let walkable: Vec<i32> = pocket
                .hexes
                .iter()
                .copied()
                .filter(|h| walk[e][*h as usize])
                .collect();
            if walkable.is_empty() {
                continue;
            }
            closed[e].extend(walkable);
            closed_pockets += 1;
        }
        let mut kept: BTreeSet<usize> = net
            .crossings
            .iter()
            .map(|x| x.stair)
            .filter(|s| !collapsed.contains(s))
            .collect();
        let mut reopened = false;
        let restored = ensure(
            &net,
            &entry,
            &targets,
            &before,
            &mut kept,
            &mut closed,
            &mut reopened,
            options,
        );
        for s in &collapsed {
            if kept.contains(s) {
                continue;
            }
            let why = plan
                .contacts
                .iter()
                .find(|c| c.link == layer.stairs[*s])
                .map_or_else(|| "redundant".to_owned(), |c| c.why.clone());
            drop.insert(*s, why);
            report.collapsed.push(layer.stairs[*s].label.clone());
        }
        report.restored = restored
            .iter()
            .map(|s| layer.stairs[*s].label.clone())
            .collect();
        report.reopened = reopened;
        report.pockets_closed = if reopened { 0 } else { closed_pockets };
        report.closed_hexes = closed.iter().map(BTreeSet::len).collect();
        report.destinations = destinations.into_iter().map(|d| (d, false)).collect();
        for (e, hexes) in closed.iter().enumerate() {
            if hexes.is_empty() {
                continue;
            }
            let elevation = &mut map.elevations[e];
            for h in hexes {
                elevation.walkable[*h as usize] = false;
            }
            elevation
                .options
                .protected_hexes
                .extend(hexes.iter().copied());
            elevation.border = crate::walk::sealing_border(
                &elevation.walkable,
                &elevation.engine_blocked,
                &elevation.open,
            );
        }
        map.routes = Some(report);
    }
    drop
}

/// After the reach pass: each destination against the builder's own reach
/// from the layer's start (whole components, as `close_unreached` judges).
pub(crate) fn check(plans: &mut [MapPlan]) {
    if plans.iter().all(|p| p.routes.is_none()) {
        return;
    }
    let reach = crate::reach::planned_reach(plans);
    for (m, plan) in plans.iter_mut().enumerate() {
        let radius = plan
            .input
            .options
            .routes
            .as_ref()
            .map_or(3, |r| r.options.approach_radius);
        let connected: Vec<bool> = plan
            .input
            .options
            .routes
            .as_ref()
            .map(|r| r.destinations.iter().map(|d| d.connected).collect())
            .unwrap_or_default();
        let walk: Vec<Vec<bool>> = plan.elevations.iter().map(|e| e.walkable.clone()).collect();
        let Some(report) = plan.routes.as_mut() else {
            continue;
        };
        report.disagreements.clear();
        for (i, (d, reached)) in report.destinations.iter_mut().enumerate() {
            let e = usize::from(d.elevation);
            *reached = match (&reach, walk.get(e)) {
                (Some(reach), Some(w)) => approach(w, d.hex, radius)
                    .into_iter()
                    .any(|h| reach[m][e][h as usize]),
                _ => false,
            };
            if !*reached && connected.get(i).copied().unwrap_or(false) {
                report.disagreements.push(format!(
                    "{} {} (elevation {}, hex {}): the plan connects it, the builder's reach \
                     from the start does not",
                    d.kind.label(),
                    d.label,
                    d.elevation,
                    d.hex
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(walk: &mut [bool], c0: i32, c1: i32, r0: i32, r1: i32) {
        for r in r0..=r1 {
            for c in c0..=c1 {
                walk[(c + 200 * r) as usize] = true;
            }
        }
    }

    #[test]
    fn clearance_counts_steps_to_the_nearest_wall() {
        let mut walk = vec![false; HEXES];
        rect(&mut walk, 50, 60, 50, 60);
        let clear = clearance(&walk, 9);
        assert_eq!(clear[50 + 200 * 55], 1);
        assert!(clear[55 + 200 * 55] >= 3);
        assert_eq!(clear[10], 0);
    }

    #[test]
    fn a_narrow_alcove_off_a_wide_street_is_a_pocket_and_a_wide_bay_is_not() {
        let mut walk = vec![false; HEXES];
        // A street 8 rows deep.
        rect(&mut walk, 40, 120, 100, 107);
        // An alcove two columns wide, eight rows long, off its top.
        rect(&mut walk, 60, 61, 92, 99);
        // A bay twelve columns wide and five rows deep.
        rect(&mut walk, 90, 101, 95, 99);
        let found = pockets(&walk, &BTreeSet::new(), &RouteOptions::default());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].iter().all(|h| (60..=61).contains(&(h % 200))));
        // Something in it keeps it.
        let holds = BTreeSet::from([60 + 200 * 93]);
        assert!(pockets(&walk, &holds, &RouteOptions::default()).is_empty());
    }

    #[test]
    fn widening_never_crosses_a_wall() {
        // Two streets with a wall one hex thick between them (row 104): a
        // centre line along the north street's last row widened by two
        // reaches two rows of hexes on its own side only, though the south
        // street lies two steps away across the wall.
        let mut walk = vec![false; HEXES];
        rect(&mut walk, 40, 80, 96, 103);
        rect(&mut walk, 40, 80, 105, 110);
        let centre: BTreeSet<i32> = (50..70).map(|c| c + 200 * 103).collect();
        let wide = widen(&walk, &centre, 2);
        assert!(wide.iter().all(|h| walk[*h as usize]));
        assert!(wide.iter().all(|h| h / 200 <= 103), "{wide:?}");
        assert!(wide.iter().any(|h| h / 200 == 101));
        let lattice = HexGrid::lattice_distance(60 + 200 * 103, 60 + 200 * 105).unwrap();
        assert!(
            lattice <= 2,
            "the south street is within reach in a straight line"
        );
        // Without the wall it would spill over.
        rect(&mut walk, 40, 80, 104, 104);
        assert!(widen(&walk, &centre, 2).iter().any(|h| h / 200 == 105));
    }
}
