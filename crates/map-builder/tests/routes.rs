//! Coherent routes (`map_builder::routes`) on a synthetic two-level town:
//! a street with a narrow alcove and a small plaza off it on the ground
//! storey, two decks over it on the upper storey reached by three stairs
//! each, and a balcony reached only by a seventh stair that lands beside
//! the west deck's three. Each storey is an interior band, its navmesh one
//! small triangle per walkable hex, so that the walkable hexes are exactly
//! the ones drawn here.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use common::*;
use map_builder::routes::{
    ContactState, DestinationKind, RouteDestination, RouteInput, RouteOptions, RoutePlan,
    plan_routes,
};
use map_builder::walk::{self, Frame, HEXES};
use map_builder::{
    BackdropBuild, BuildOptions, BuiltLayer, ElevationInput, GroundTiles, InteriorBuild, Landing,
    LayerInput, LayerOptions, LinkKind, MapInput, StairLink, build_layer,
};
use mir::{CellDoc, CellLocation, FormKey, GroundSampler, NavTriangleDoc, NavmeshDoc};

const DECK_Z: f32 = 400.0;

fn hex(c: i32, r: i32) -> i32 {
    c + 200 * r
}

fn rect(set: &mut BTreeSet<i32>, c0: i32, c1: i32, r0: i32, r1: i32) {
    for r in r0..=r1 {
        for c in c0..=c1 {
            set.insert(hex(c, r));
        }
    }
}

/// The ground storey's walkable hexes: street, alcove, plaza.
fn ground() -> BTreeSet<i32> {
    let mut set = BTreeSet::new();
    rect(&mut set, 60, 140, 96, 103); // the street
    rect(&mut set, 80, 81, 88, 95); // a narrow alcove off it
    rect(&mut set, 110, 119, 91, 95); // a small plaza, open along the street
    set
}

/// The upper storey's: two decks and a balcony.
fn upper() -> BTreeSet<i32> {
    let mut set = BTreeSet::new();
    rect(&mut set, 60, 79, 60, 75); // west deck
    rect(&mut set, 110, 135, 60, 75); // east deck
    rect(&mut set, 90, 93, 64, 67); // balcony
    set
}

/// One small triangle around each hex centre at height `z`.
fn navmesh_of(frame: &Frame, form: u32, hexes: &BTreeSet<i32>, z: f32) -> NavmeshDoc {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for h in hexes {
        let [x, y] = hex_point(frame, *h);
        let base = vertices.len() as u32;
        vertices.push([x - 12.0, y - 8.0, z]);
        vertices.push([x + 12.0, y - 8.0, z]);
        vertices.push([x, y + 14.0, z]);
        triangles.push(NavTriangleDoc {
            vertices: [base, base + 1, base + 2],
            links: [-1; 3],
            flags: 0,
        });
    }
    NavmeshDoc {
        form: FormKey::new(PLUGIN, form),
        vertices,
        triangles,
        cover_triangles: Vec::new(),
        door_links: Vec::new(),
        external_links: Vec::new(),
    }
}

struct Town {
    projection: foundry_render::Projection,
    window: mir::MapWindow,
    sampler: GroundSampler,
    tiles: Vec<Vec<u8>>,
    squares: Vec<u16>,
    cells: Vec<CellDoc>,
    stairs: Vec<StairLink>,
    base: BTreeMap<String, Vec<u8>>,
    entrance_elevation: u8,
    /// Per elevation, painted walls (Target B), when any.
    backdrops: [Option<BackdropBuild>; 2],
}

impl Town {
    fn frame(&self) -> Frame {
        frame(&self.window, &self.projection)
    }

    fn band(&self, e: usize) -> InteriorBuild {
        InteriorBuild::new(if e == 0 { 0.0 } else { DECK_Z })
    }

    /// The walkable masks the layer plan knows before slicing.
    fn masks(&self) -> Vec<Vec<bool>> {
        let frame = self.frame();
        (0..2)
            .map(|e| {
                let options = BuildOptions {
                    interior: Some(self.band(e)),
                    ..BuildOptions::default()
                };
                map_builder::routes::mask(&walk::standable_hexes(
                    &frame,
                    &self.sampler,
                    &self.cells,
                    &options,
                ))
            })
            .collect()
    }

    fn layer(&self, routes: Option<Arc<RoutePlan>>) -> LayerInput<'_> {
        let elevations = (0..2)
            .map(|e| ElevationInput {
                sampler: &self.sampler,
                ground: GroundTiles {
                    tiles: &self.tiles,
                    squares: &self.squares,
                },
                art: &[],
                placements: &[],
                blocked_hexes: &[],
                interior: Some(self.band(e)),
                level: None,
                backdrop: self.backdrops[e].clone(),
            })
            .collect();
        let options = BuildOptions {
            routes,
            ..BuildOptions::default()
        };
        LayerInput {
            landing: None,
            layer_id: "routes",
            layer_name: "Routes",
            base_files: &self.base,
            critter_art: &[],
            maps: vec![MapInput {
                map_name: "rtown",
                map_number: None,
                window: self.window,
                projection: &self.projection,
                elevations,
                entrance_elevation: Some(self.entrance_elevation),
                cells: &self.cells,
                critters: &[],
                options,
            }],
            stairs: self.stairs.clone(),
            options: LayerOptions::default(),
        }
    }
}

fn stair(frame: &Frame, label: &str, low: i32, high: i32) -> StairLink {
    let point = |h: i32, z: f32| {
        let [x, y] = hex_point(frame, h);
        [x, y, z]
    };
    StairLink {
        label: label.into(),
        ends: [
            Landing {
                map: 0,
                elevation: 0,
                point: point(low, 0.0),
            },
            Landing {
                map: 0,
                elevation: 1,
                point: point(high, DECK_Z),
            },
        ],
    }
}

fn town() -> Town {
    let stairs = |frame: &Frame| {
        vec![
            // West: three stairs two hexes apart.
            stair(frame, "west a", hex(64, 97), hex(64, 74)),
            stair(frame, "west b", hex(66, 97), hex(66, 74)),
            stair(frame, "west c", hex(68, 97), hex(68, 74)),
            // East: three more.
            stair(frame, "east a", hex(120, 97), hex(120, 74)),
            stair(frame, "east b", hex(122, 97), hex(122, 74)),
            stair(frame, "east c", hex(124, 97), hex(124, 74)),
        ]
    };
    town_of(&ground(), &upper(), stairs, 0)
}

/// A two-storey interior of the given floors, stairs and entrance storey.
fn town_of(
    ground: &BTreeSet<i32>,
    upper: &BTreeSet<i32>,
    stairs: impl Fn(&Frame) -> Vec<StairLink>,
    entrance_elevation: u8,
) -> Town {
    let projection = projection();
    let window = window(&projection);
    let frame = frame(&window, &projection);
    let mut cell = CellDoc {
        schema_version: mir::SCHEMA_VERSION,
        form: FormKey::new(PLUGIN, 0x9000),
        editor_id: Some("SynthHub".into()),
        name: None,
        location: CellLocation::Interior,
        flags: 1,
        water_height: None,
        land: None,
        references: Vec::new(),
        navmeshes: Vec::new(),
    };
    cell.navmeshes.push(navmesh_of(&frame, 0x9001, ground, 0.0));
    cell.navmeshes
        .push(navmesh_of(&frame, 0x9002, upper, DECK_Z));
    let stairs = stairs(&frame);
    Town {
        projection,
        window,
        sampler: GroundSampler::default(),
        tiles: library(),
        squares: squares(),
        cells: vec![cell],
        stairs,
        base: base_files(10),
        entrance_elevation,
        backdrops: [None, None],
    }
}

/// The balcony's stair: it lands on the street right beside the west
/// three, so it looks like a fourth of them.
fn with_balcony(mut t: Town) -> Town {
    let frame = t.frame();
    t.stairs
        .push(stair(&frame, "balcony", hex(70, 97), hex(91, 66)));
    t
}

fn destinations(balcony: bool) -> Vec<RouteDestination> {
    let d = |hex: i32, elevation: u8, kind, label: &str| RouteDestination {
        hex,
        elevation,
        kind,
        label: label.into(),
    };
    let mut out = vec![
        d(hex(70, 65), 1, DestinationKind::Npc, "Westie"),
        d(hex(128, 66), 1, DestinationKind::Npc, "Eastie"),
        // A door in the street's south wall: its own hex is not walkable.
        d(
            hex(100, 104),
            0,
            DestinationKind::TeleportDoor,
            "Saloon door",
        ),
        d(hex(115, 93), 0, DestinationKind::Container, "Plaza crate"),
    ];
    if balcony {
        out.push(d(
            hex(91, 65),
            1,
            DestinationKind::Terminal,
            "Balcony terminal",
        ));
    }
    out
}

fn plan(t: &Town, balcony: bool, options: RouteOptions) -> RoutePlan {
    let masks = t.masks();
    let frame = t.frame();
    plan_routes(&RouteInput {
        map: 0,
        frame: &frame,
        walkable: &masks,
        stairs: &t.stairs,
        entrances: vec![(0, hex(62, 100))],
        destinations: destinations(balcony),
        occupied: Vec::new(),
        options,
    })
    .unwrap()
}

fn state_of<'a>(plan: &'a RoutePlan, label: &str) -> &'a map_builder::routes::RouteContact {
    plan.contacts
        .iter()
        .find(|c| c.link.label == label)
        .unwrap()
}

#[test]
fn the_masks_are_the_drawn_hexes() {
    let t = town();
    let masks = t.masks();
    let count = |m: &Vec<bool>| m.iter().filter(|w| **w).count();
    assert_eq!(count(&masks[0]), ground().len());
    assert_eq!(count(&masks[1]), upper().len());
}

#[test]
fn six_stairs_in_two_clusters_keep_two_canonical_crossings() {
    let t = town();
    let plan = plan(&t, false, RouteOptions::default());
    let r = &plan.report;
    assert_eq!((r.crossings, r.clusters), (6, 2), "{}", plan.to_markdown());
    assert_eq!((r.canonical, r.collapsed), (2, 4), "{}", plan.to_markdown());
    assert_eq!((r.filled, r.restored, r.over_cap), (0, 0, false));
    let canonical: Vec<&str> = plan
        .contacts
        .iter()
        .filter(|c| c.state == ContactState::Canonical)
        .map(|c| c.link.label.as_str())
        .collect();
    assert!(
        canonical.iter().any(|l| l.starts_with("west")),
        "{canonical:?}"
    );
    assert!(
        canonical.iter().any(|l| l.starts_with("east")),
        "{canonical:?}"
    );
    assert_eq!(plan.collapsed_stairs().len(), 4);
    assert_eq!(plan.kept_stairs(&t.stairs).len(), 2);
    // Every destination connected, with its route's steps and crossings.
    assert_eq!(r.destinations_listed, 4);
    assert_eq!(r.destinations_connected, 4);
    for d in &plan.destinations {
        assert!(d.connected && d.reachable_before, "{d:?}");
        assert!(d.steps.unwrap() > 0, "{d:?}");
        let crosses = usize::from(d.destination.elevation == 1);
        assert_eq!(d.crossings.len(), crosses, "{d:?}");
    }
    // The door's route ends beside it.
    let door = plan
        .destinations
        .iter()
        .find(|d| d.destination.label == "Saloon door")
        .unwrap();
    assert!(ground().contains(&door.approach.unwrap()));
    // The markdown names the counts and every destination.
    let text = plan.to_markdown();
    assert!(text.starts_with("## Routes\n"), "{text}");
    assert!(text.contains("2 canonical"), "{text}");
    assert!(text.contains("4 collapsed"), "{text}");
    for label in ["Westie", "Eastie", "Saloon door", "Plaza crate"] {
        assert!(text.contains(label), "{text}");
    }
}

#[test]
fn a_destination_only_a_redundant_looking_stair_reaches_keeps_it() {
    let t = with_balcony(town());
    let plan = plan(&t, true, RouteOptions::default());
    let balcony = state_of(&plan, "balcony");
    assert_eq!(
        balcony.state,
        ContactState::Canonical,
        "{}",
        plan.to_markdown()
    );
    // It shares the west cluster, and one west stair is still kept.
    let west = state_of(&plan, "west a");
    assert_eq!(balcony.cluster, west.cluster);
    assert_eq!(plan.report.canonical, 3, "{}", plan.to_markdown());
    let terminal = plan
        .destinations
        .iter()
        .find(|d| d.destination.label == "Balcony terminal")
        .unwrap();
    assert!(terminal.connected);
    assert_eq!(terminal.crossings, ["balcony"]);
    // Even with a cap of one crossing, everything stays reachable.
    let capped = plan_routes_with(
        &t,
        RouteOptions {
            max_crossings: 1,
            ..RouteOptions::default()
        },
    );
    assert!(capped.report.over_cap);
    assert_eq!(capped.report.destinations_connected, 5);
    assert_eq!(capped.report.canonical, 3);
}

fn plan_routes_with(t: &Town, options: RouteOptions) -> RoutePlan {
    plan(t, true, options)
}

#[test]
fn an_unlisted_balcony_reached_only_through_a_stair_is_left_to_the_reach_rule() {
    // Without its terminal the balcony is a pocket of 16 hexes (under the
    // kept-region size): its stair collapses with the others.
    let t = with_balcony(town());
    let plan = plan(&t, false, RouteOptions::default());
    assert_eq!(state_of(&plan, "balcony").state, ContactState::Collapsed);
    // Listing it as occupied (an item there) keeps the stair.
    let masks = t.masks();
    let frame = t.frame();
    let occupied = plan_routes(&RouteInput {
        map: 0,
        frame: &frame,
        walkable: &masks,
        stairs: &t.stairs,
        entrances: vec![(0, hex(62, 100))],
        destinations: destinations(false),
        occupied: vec![(1, hex(92, 66))],
        options: RouteOptions::default(),
    })
    .unwrap();
    assert_eq!(
        state_of(&occupied, "balcony").state,
        ContactState::Canonical,
        "{}",
        occupied.to_markdown()
    );
    assert!(
        occupied.elevations[1]
            .corridor
            .iter()
            .all(|h| (h % 200) < 90 || (h % 200) > 93)
    );
}

#[test]
fn the_alcove_is_closed_and_the_plaza_is_kept() {
    let t = town();
    let plan = plan(&t, false, RouteOptions::default());
    let mut alcove = BTreeSet::new();
    rect(&mut alcove, 80, 81, 88, 95);
    let mut plaza = BTreeSet::new();
    rect(&mut plaza, 110, 119, 91, 95);
    let closed: BTreeSet<i32> = plan.elevations[0].closed.iter().copied().collect();
    assert!(!closed.is_empty(), "{}", plan.to_markdown());
    assert!(closed.is_subset(&alcove), "{closed:?}");
    // Most of the alcove goes (its mouth row may count as street).
    assert!(closed.len() >= alcove.len() - 4, "{closed:?}");
    assert!(closed.is_disjoint(&plaza));
    assert_eq!(plan.report.pockets_closed, 1);
    assert_eq!(plan.pockets[0].elevation, 0);
    assert!(plan.pockets[0].mouth <= 3 && plan.pockets[0].depth >= 2);
    // Off, nothing closes.
    let open = plan_routes(&RouteInput {
        map: 0,
        frame: &t.frame(),
        walkable: &t.masks(),
        stairs: &t.stairs,
        entrances: vec![(0, hex(62, 100))],
        destinations: destinations(false),
        occupied: Vec::new(),
        options: RouteOptions {
            prune_dead_ends: false,
            ..RouteOptions::default()
        },
    })
    .unwrap();
    assert!(open.elevations.iter().all(|e| e.closed.is_empty()));
    // A destination in the alcove keeps it.
    let mut listed = destinations(false);
    listed.push(RouteDestination {
        hex: hex(80, 90),
        elevation: 0,
        kind: DestinationKind::QuestObject,
        label: "Hidden stash".into(),
    });
    let kept = plan_routes(&RouteInput {
        map: 0,
        frame: &t.frame(),
        walkable: &t.masks(),
        stairs: &t.stairs,
        entrances: vec![(0, hex(62, 100))],
        destinations: listed,
        occupied: Vec::new(),
        options: RouteOptions::default(),
    })
    .unwrap();
    assert!(
        kept.elevations[0].closed.is_empty(),
        "{}",
        kept.to_markdown()
    );
}

#[test]
fn corridors_are_widened_walkable_hexes_off_the_closed_pockets() {
    let t = town();
    let masks = t.masks();
    for widen in [0, 1, 2] {
        let plan = plan(
            &t,
            false,
            RouteOptions {
                widen_hexes: widen,
                ..RouteOptions::default()
            },
        );
        for (e, routes) in plan.elevations.iter().enumerate() {
            let closed: BTreeSet<i32> = routes.closed.iter().copied().collect();
            for h in &routes.corridor {
                assert!(masks[e][*h as usize], "corridor hex {h} is not walkable");
                assert!(!closed.contains(h));
                // Within `widen` steps of the centre line.
                let near = routes.path.iter().any(|p| {
                    vault_formats::HexGrid::lattice_distance(*p, *h).unwrap() <= widen as i32
                });
                assert!(near);
            }
            let path: BTreeSet<i32> = routes.path.iter().copied().collect();
            assert!(path.iter().all(|h| routes.corridor.contains(h)));
            if widen == 0 {
                assert_eq!(routes.corridor.len(), routes.path.len());
            }
        }
        assert_eq!(
            plan.report.corridor_hexes,
            plan.elevations
                .iter()
                .map(|e| e.corridor.len())
                .collect::<Vec<_>>()
        );
    }
    // A wider corridor holds more.
    let one = plan(&t, false, RouteOptions::default());
    let two = plan(
        &t,
        false,
        RouteOptions {
            widen_hexes: 2,
            ..RouteOptions::default()
        },
    );
    assert!(two.report.corridor_hexes[0] > one.report.corridor_hexes[0]);
    // The route keeps off the street's edges where it can: the centre line
    // along the street stays inside its middle rows.
    let edge = one.elevations[0]
        .path
        .iter()
        .filter(|h| {
            let (c, r) = (*h % 200, *h / 200);
            (r == 96 || r == 103) && (72..=90).contains(&c)
        })
        .count();
    assert_eq!(edge, 0, "{:?}", one.elevations[0].path);
}

#[test]
fn the_plan_is_deterministic() {
    let t = with_balcony(town());
    let a = plan(&t, true, RouteOptions::default());
    let b = plan(&t, true, RouteOptions::default());
    assert_eq!(a, b);
    assert_eq!(a.to_markdown(), b.to_markdown());
}

fn collapsed_links(built: &BuiltLayer) -> BTreeSet<String> {
    built.maps[0]
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::Stairs)
        .map(|l| l.from.clone())
        .collect()
}

#[test]
fn the_build_drops_the_collapsed_stairs_and_closes_the_pockets() {
    let t = with_balcony(town());
    let plan = Arc::new(plan(&t, true, RouteOptions::default()));
    let built = build_layer(&t.layer(Some(plan.clone()))).unwrap();
    let map = &built.maps[0];
    let routes = map.routes.as_ref().expect("a route report");
    assert_eq!(routes.collapsed.len(), plan.report.collapsed);
    assert!(routes.restored.is_empty() && routes.missing.is_empty());
    assert!(routes.agrees(), "{}", routes.to_markdown());
    assert!(routes.destinations.iter().all(|(_, reached)| *reached));
    // Only the canonical stairs have grids.
    let linked = collapsed_links(&built);
    let canonical: BTreeSet<String> = plan
        .contacts
        .iter()
        .filter(|c| c.state == ContactState::Canonical)
        .map(|c| c.link.label.clone())
        .collect();
    assert_eq!(linked, canonical);
    let dropped = map
        .report
        .skipped_teleports
        .iter()
        .filter(|s| s.reason.starts_with("collapsed by coherent routes"))
        .count();
    assert_eq!(dropped, 2 * plan.report.collapsed);
    // The alcove is no longer walkable; the plaza is.
    for h in &plan.elevations[0].closed {
        assert!(!map.walkable[0][*h as usize]);
    }
    let mut plaza = BTreeSet::new();
    rect(&mut plaza, 110, 119, 91, 95);
    assert!(plaza.iter().all(|h| map.walkable[0][*h as usize]));
    // The builder's own reach agrees: nothing closed as unreached on the
    // decks or the balcony, and the written links check out.
    for e in &map.elevations {
        assert!(
            e.closed.is_empty(),
            "elevation {}: {:?}",
            e.elevation,
            e.closed
        );
        assert!(e.perches.is_empty());
    }
    assert!(built.links.one_way.is_empty());
    // The report text.
    let text = routes.to_markdown();
    assert!(text.contains("**routes check: 0 disagreements**"), "{text}");
    // Determinism through the build.
    let again = build_layer(&t.layer(Some(plan))).unwrap();
    assert_eq!(again.layer.files(), built.layer.files());
}

#[test]
fn a_plan_that_changes_nothing_writes_the_same_bytes_and_off_is_unchanged() {
    let t = town();
    let plain = build_layer(&t.layer(None)).unwrap();
    assert!(plain.maps[0].routes.is_none());
    let everything = plan(
        &t,
        false,
        RouteOptions {
            prune_dead_ends: false,
            min_crossings: 10,
            max_crossings: 10,
            min_crossing_spacing_hexes: 0,
            cluster_radius_hexes: 0,
            ..RouteOptions::default()
        },
    );
    assert_eq!(
        everything.report.collapsed,
        0,
        "{}",
        everything.to_markdown()
    );
    let built = build_layer(&t.layer(Some(Arc::new(everything)))).unwrap();
    assert_eq!(built.layer.files(), plain.layer.files());
    assert_eq!(collapsed_links(&built).len(), 6);
}

#[test]
fn the_build_restores_a_stair_its_own_grid_needs() {
    // A plan made on a grid where the west deck reached the east one (a
    // bridge the build does not have): it collapses every east stair, and
    // the build, finding the east deck cut off, keeps one.
    let t = town();
    let mut masks = t.masks();
    for r in 64..=70 {
        for c in 80..110 {
            masks[1][hex(c, r) as usize] = true;
        }
    }
    let people: Vec<RouteDestination> = destinations(false)
        .into_iter()
        .filter(|d| d.kind == DestinationKind::Npc)
        .collect();
    let frame = t.frame();
    let plan = plan_routes(&RouteInput {
        map: 0,
        frame: &frame,
        walkable: &masks,
        stairs: &t.stairs,
        entrances: vec![(0, hex(62, 100))],
        destinations: people,
        occupied: Vec::new(),
        options: RouteOptions {
            min_crossings: 0,
            ..RouteOptions::default()
        },
    })
    .unwrap();
    let east_kept = plan
        .contacts
        .iter()
        .filter(|c| c.link.label.starts_with("east") && c.state == ContactState::Canonical)
        .count();
    assert_eq!(east_kept, 0, "{}", plan.to_markdown());
    let built = build_layer(&t.layer(Some(Arc::new(plan)))).unwrap();
    let routes = built.maps[0].routes.as_ref().unwrap();
    assert_eq!(routes.restored.len(), 1, "{}", routes.to_markdown());
    assert!(routes.restored[0].starts_with("east"));
    assert!(
        routes.destinations.iter().all(|(_, r)| *r),
        "{}",
        routes.to_markdown()
    );
    assert!(routes.agrees());
    assert_eq!(HEXES, 40_000);
}

// --- floors the stairs join ---------------------------------------------------

/// A deck with the entrance (elevation 1), a lower room under its west end
/// (elevation 0), and the stair between them landing on a small patch of
/// the deck storey that the deck's own floor does not reach: the lower
/// room is reached through another map in a layer (a door in), never from
/// this map's entrance, as an upper deck whose lower floor holds a
/// laboratory door. `stairs` stairs, the first at the west end.
fn split_deck(stairs: usize) -> Town {
    let mut lower = BTreeSet::new();
    rect(&mut lower, 60, 75, 96, 103);
    let mut deck = BTreeSet::new();
    rect(&mut deck, 100, 140, 60, 75); // the deck
    rect(&mut deck, 58, 68, 70, 75); // the patch at the stair's top
    town_of(
        &lower,
        &deck,
        move |frame| {
            (0..stairs as i32)
                .map(|i| {
                    stair(
                        frame,
                        &format!("deck stairs {i}"),
                        hex(62 + 8 * i, 98),
                        hex(60 + 6 * i, 72),
                    )
                })
                .collect()
        },
        1,
    )
}

fn deck_plan(t: &Town, lower_destination: bool, occupied: Vec<(u8, i32)>) -> RoutePlan {
    let masks = t.masks();
    let frame = t.frame();
    let mut destinations = vec![RouteDestination {
        hex: hex(130, 66),
        elevation: 1,
        kind: DestinationKind::Npc,
        label: "Deckhand".into(),
    }];
    if lower_destination {
        destinations.push(RouteDestination {
            hex: hex(66, 100),
            elevation: 0,
            kind: DestinationKind::Npc,
            label: "Scientist".into(),
        });
    }
    plan_routes(&RouteInput {
        map: 0,
        frame: &frame,
        walkable: &masks,
        stairs: &t.stairs,
        entrances: vec![(1, hex(120, 68))],
        destinations,
        occupied,
        options: RouteOptions::default(),
    })
    .unwrap()
}

#[test]
fn the_only_stair_between_two_floors_that_hold_something_is_kept_unreached_or_not() {
    let t = split_deck(1);
    let plan = deck_plan(&t, true, Vec::new());
    let scientist = plan
        .destinations
        .iter()
        .find(|d| d.destination.label == "Scientist")
        .unwrap();
    // No walk from this map's entrance gets down there...
    assert!(!scientist.reachable_before, "{}", plan.to_markdown());
    // ...and still the stair stays: it is the only way between the floors.
    let only = state_of(&plan, "deck stairs 0");
    assert_eq!(
        only.state,
        ContactState::Canonical,
        "{}",
        plan.to_markdown()
    );
    assert!(only.why.starts_with("joins floors"), "{}", only.why);
    assert_eq!(plan.report.joined, 1);
    assert_eq!(plan.collapsed_stairs().len(), 0);
    assert!(
        plan.to_markdown()
            .contains("1 kept to join floors no other kept stair joins"),
        "{}",
        plan.to_markdown()
    );
    // An occupied hex below holds something too.
    let occupied = deck_plan(&t, false, vec![(0, hex(70, 101))]);
    assert_eq!(
        state_of(&occupied, "deck stairs 0").state,
        ContactState::Canonical
    );
}

#[test]
fn a_stair_to_a_floor_that_holds_nothing_still_collapses_and_says_why() {
    let t = split_deck(1);
    let plan = deck_plan(&t, false, Vec::new());
    let only = state_of(&plan, "deck stairs 0");
    assert_eq!(
        only.state,
        ContactState::Collapsed,
        "{}",
        plan.to_markdown()
    );
    // Not "the backbone crosses elsewhere": nothing reached its landings.
    assert!(only.why.starts_with("unused"), "{}", only.why);
    assert_eq!(plan.report.joined, 0);
}

#[test]
fn of_several_unreached_stairs_between_two_floors_one_is_kept() {
    let t = split_deck(2);
    let plan = deck_plan(&t, true, Vec::new());
    let kept: Vec<&str> = plan
        .contacts
        .iter()
        .filter(|c| c.state == ContactState::Canonical)
        .map(|c| c.link.label.as_str())
        .collect();
    assert_eq!(kept.len(), 1, "{}", plan.to_markdown());
    assert_eq!(plan.report.joined, 1);
    // Deterministic.
    assert_eq!(plan, deck_plan(&t, true, Vec::new()));
}

#[test]
fn the_kept_floor_stair_is_written_with_walkable_landings_on_both_floors() {
    let t = split_deck(1);
    let plan = Arc::new(deck_plan(&t, true, Vec::new()));
    let built = build_layer(&t.layer(Some(plan))).unwrap();
    let map = &built.maps[0];
    let routes = map.routes.as_ref().unwrap();
    assert!(routes.collapsed.is_empty(), "{}", routes.to_markdown());
    let stairs: Vec<_> = map
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::Stairs && l.from == "deck stairs 0")
        .collect();
    let elevations: BTreeSet<u8> = stairs.iter().map(|l| l.elevation).collect();
    assert_eq!(elevations, BTreeSet::from([0, 1]), "{stairs:?}");
    for link in &stairs {
        let e = usize::from(link.elevation);
        assert!(!link.grid_hexes.is_empty());
        let grids: BTreeSet<i32> = link.grid_hexes.iter().copied().collect();
        // A walkable hex beside a grid to step on from.
        let beside = link.grid_hexes.iter().any(|g| {
            walk::neighbours(*g).any(|n| !grids.contains(&n) && map.walkable[e][n as usize])
        });
        assert!(beside, "{link:?}");
        // The arrival on the other floor is walkable.
        assert!(map.walkable[usize::from(link.to_elevation)][link.to_hex as usize]);
        assert!(link.returns, "{link:?}");
    }
}

// --- stair landings walled off from their floor (Target B) -------------------

/// A lower room and a deck; the stair's top lands on a patch at the deck's
/// west end, its navmesh running on into the deck, but the painted walls
/// of the stairwell cover the two columns between (98 and 99). With
/// `void`, those columns have no navmesh at all.
fn walled_landing(void: bool) -> Town {
    let mut lower = BTreeSet::new();
    rect(&mut lower, 60, 75, 96, 103);
    let mut deck = BTreeSet::new();
    rect(&mut deck, 100, 140, 60, 75);
    rect(&mut deck, 92, 97, 70, 75); // the landing
    if !void {
        rect(&mut deck, 98, 99, 70, 75); // under the stairwell's wall
    }
    let mut t = town_of(
        &lower,
        &deck,
        |frame| vec![stair(frame, "well stairs", hex(66, 99), hex(94, 72))],
        1,
    );
    let mut walls = BTreeSet::new();
    rect(&mut walls, 98, 99, 66, 79);
    t.backdrops[1] = Some(BackdropBuild {
        wall_hexes: walls.into_iter().collect(),
        under_floor: None,
    });
    t
}

fn landing_component(built: &BuiltLayer, e: usize) -> (bool, Vec<i32>) {
    let map = &built.maps[0];
    let link = map
        .links
        .iter()
        .find(|l| l.kind == LinkKind::Stairs && usize::from(l.elevation) == e)
        .expect("the stair's grids");
    let comps = map_builder::islands::components(|h| map.walkable[e][h as usize]);
    let on_main = link.grid_hexes.iter().any(|g| comps.of(*g) == Some(0));
    (on_main, link.grid_hexes.clone())
}

#[test]
fn a_landing_walled_off_from_its_floor_is_joined_through_the_painted_wall() {
    let t = walled_landing(false);
    let built = build_layer(&t.layer(None)).unwrap();
    let (on_main, grids) = landing_component(&built, 1);
    assert!(on_main, "grids {grids:?}: {:?}", built.maps[0].report.notes);
    let notes = &built.maps[0].report.notes;
    let note = notes
        .iter()
        .find(|n| n.contains("landing of stairs well stairs"))
        .expect("a landing note");
    assert!(
        note.contains("joined to the floor through 2 painted wall hexes"),
        "{note}"
    );
    // Only wall hexes of the mouth opened: the rest of the wall stands.
    let map = &built.maps[0];
    for r in [66, 67, 68, 69, 76, 77, 78, 79] {
        assert!(!map.walkable[1][hex(98, r) as usize]);
    }
    // The deck reaches the lower room through the stair: nothing closed.
    assert!(map.elevations.iter().all(|e| e.closed.is_empty()));
    // Deterministic.
    let again = build_layer(&t.layer(None)).unwrap();
    assert_eq!(again.layer.files(), built.layer.files());
}

#[test]
fn a_landing_with_no_ground_under_the_wall_stays_apart_and_says_so() {
    let t = walled_landing(true);
    let built = build_layer(&t.layer(None)).unwrap();
    let (on_main, _) = landing_component(&built, 1);
    assert!(!on_main);
    assert!(
        built.maps[0]
            .report
            .notes
            .iter()
            .any(|n| n.contains("landing of stairs well stairs") && n.contains("stays apart")),
        "{:?}",
        built.maps[0].report.notes
    );
}
