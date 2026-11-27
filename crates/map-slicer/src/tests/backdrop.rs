//! Target B: the painted backdrop's planes, depth rule, wall hexes, fade,
//! ceiling cut and interactive objects, on synthetic walls, counters and
//! walkers.

use std::collections::BTreeSet;

use foundry_render::Lighting;

use super::*;
use crate::hex::{self, Plane};
use crate::{ArtCategory, BackdropConfig, BackdropStatics, Role, SkipReason, estimate_with};

/// The hexes whose centre lies within `[x0, x1] x [y0, y1]` (source units).
fn hexes_in_box(x: [f32; 2], y: [f32; 2]) -> BTreeSet<i32> {
    let w = window();
    let plane = Plane::new(&projection(), w.x_west, w.y_north).unwrap();
    (0..40_000)
        .filter(|&h| {
            plane.hex_tile(h).is_some_and(|c| {
                let s = plane.source_of_tile(c);
                (x[0] as f64..=x[1] as f64).contains(&s[0])
                    && (y[0] as f64..=y[1] as f64).contains(&s[1])
            })
        })
        .collect()
}

fn source_of(hex: i32) -> [f64; 2] {
    let w = window();
    let plane = Plane::new(&projection(), w.x_west, w.y_north).unwrap();
    plane.source_of_tile(plane.hex_tile(hex).unwrap())
}

fn assets() -> TestAssets {
    TestAssets::standard()
        .with(
            "counter",
            mesh(&nif::fixture::box_mesh([280.0, 60.0, 100.0], WALL)),
        )
        .with(
            "kerb",
            mesh(&nif::fixture::box_mesh([700.0, 10.0, 40.0], WALL)),
        )
        .with(
            "porch",
            mesh(&nif::fixture::box_mesh([420.0, 420.0, 45.0], ROOF)),
        )
        .with(
            "deck",
            mesh(&nif::fixture::box_mesh([420.0, 420.0, 40.0], ROOF)),
        )
}

/// A backdrop run: the walkers are every hex of the test area except those
/// within `clear` units of a blocker's line (the navmesh's holes).
fn painted(refs: &[Reference], config: &SlicerConfig) -> Sliced {
    run(&assets(), refs, &flat(), &big_budget(), config).expect("backdrop run")
}

fn config_with(walkers: BTreeSet<i32>, backdrop: BackdropConfig) -> SlicerConfig {
    SlicerConfig {
        landmark_walkers: Some(walkers),
        backdrop: Some(backdrop),
        ..SlicerConfig::default()
    }
}

struct Pixel {
    colour: u8,
    depth: u16,
    fade: u8,
}

fn pixel(b: &BackdropStatics, x: i64, y: i64) -> Option<Pixel> {
    let (i, j) = (x - i64::from(b.origin[0]), y - i64::from(b.origin[1]));
    if i < 0 || j < 0 || i >= i64::from(b.width) || j >= i64::from(b.height) {
        return None;
    }
    let k = (j * i64::from(b.width) + i) as usize;
    Some(Pixel {
        colour: b.colour[k],
        depth: b.depth[k],
        fade: b.fade[k],
    })
}

/// Every painted upright pixel inside the walker box of hex `walker`, as
/// its group hex `B` and fade bit.
fn upright_in_box(b: &BackdropStatics, walker: i32) -> Vec<(i32, u8)> {
    let c = hex::center(walker).unwrap();
    let mut out = Vec::new();
    for y in c[1] - 80..c[1] {
        for x in c[0] - 24..c[0] + 24 {
            if let Some(p) = pixel(b, x, y)
                && p.colour != 0
                && p.depth >= 1
            {
                out.push((i32::from(p.depth) - 1, p.fade));
            }
        }
    }
    out
}

fn check_planes(b: &BackdropStatics) {
    let n = b.width as usize * b.height as usize;
    assert_eq!((b.colour.len(), b.depth.len(), b.fade.len()), (n, n, n));
    for k in 0..n {
        let (c, d, f) = (b.colour[k], b.depth[k], b.fade[k]);
        assert!(c <= quantize::LAST_STATIC_INDEX, "reserved index {c}");
        if c == 0 {
            assert_eq!(
                (d, f),
                (0, 0),
                "an unpainted pixel carries no depth or fade"
            );
        }
        assert!(d <= 40_000);
        assert!(f <= 1);
        if f == 1 {
            assert!(d >= 1, "only upright pixels fade");
        }
    }
    assert!(b.wall_hexes.windows(2).all(|w| w[0] < w[1]));
}

/// A fence (east-west, 120 high) and a counter (100 high), with walkers all
/// around but on their own hexes.
fn wall_and_counter() -> (Vec<Reference>, BTreeSet<i32>) {
    let ground = flat();
    let refs = vec![
        reference(
            1,
            "STAT",
            "fence.nif",
            "fence",
            &ground,
            [0.0, 0.0],
            0.0,
            0.0,
        ),
        reference(
            2,
            "STAT",
            "counter.nif",
            "counter",
            &ground,
            [0.0, -700.0],
            0.0,
            0.0,
        ),
    ];
    let mut walkers = hexes_in_box([-700.0, 700.0], [-1200.0, 500.0]);
    walkers.retain(|&h| {
        let s = source_of(h);
        let near_fence = s[0].abs() < 400.0 && s[1].abs() < 80.0;
        let near_counter = s[0].abs() < 190.0 && (s[1] + 700.0).abs() < 100.0;
        !(near_fence || near_counter)
    });
    (refs, walkers)
}

#[test]
fn walls_and_counters_sort_against_walkers_in_front_and_behind() {
    let (refs, walkers) = wall_and_counter();
    let config = config_with(walkers.clone(), BackdropConfig::default());
    let sliced = painted(&refs, &config);
    let b = sliced.backdrop.as_ref().expect("backdrop");
    check_planes(b);
    assert_eq!(b.stats.references, 2);
    assert!(b.stats.upright_pixels > 1000, "{:?}", b.stats);
    assert!(sliced.placements.is_empty() && sliced.art.is_empty());
    let walls: BTreeSet<i32> = b.wall_hexes.iter().copied().collect();
    assert!(!walls.is_empty());
    assert!(walls.is_disjoint(&walkers));
    // Every upright pixel carries a wall hex: nobody can stand on it.
    for &d in &b.depth {
        if d >= 1 {
            assert!(
                walls.contains(&(i32::from(d) - 1)),
                "group {} is no wall",
                d - 1
            );
        }
    }
    // In front (south) of a blocker a walker draws over it; behind (north)
    // the blocker hides it.
    let mut checked = [0usize; 2];
    for &w in &walkers {
        let s = source_of(w);
        let (front, behind) = if s[0].abs() < 250.0 && s[1].abs() < 300.0 {
            (s[1] < 0.0, s[1] > 0.0)
        } else if s[0].abs() < 100.0 && (s[1] + 700.0).abs() < 300.0 {
            (s[1] < -700.0, s[1] > -700.0)
        } else {
            continue;
        };
        let pixels = upright_in_box(b, w);
        if pixels.is_empty() {
            continue;
        }
        if front {
            checked[0] += 1;
            assert!(
                pixels.iter().all(|&(group, _)| w > group),
                "walker {w} in front is covered by its blocker"
            );
        }
        if behind {
            checked[1] += 1;
            assert!(
                pixels.iter().all(|&(group, _)| w <= group),
                "walker {w} behind is drawn over its blocker"
            );
        }
    }
    assert!(checked[0] >= 4 && checked[1] >= 4, "{checked:?}");
}

#[test]
fn the_depth_rule_snaps_a_wall_face_onto_its_own_hex() {
    use crate::backdrop::rules::{Found, group_of};
    // A wall hex and the walkable hex in front of it, one row later.
    let wall = 20_100;
    let front = 20_300;
    let c = |h: i32| {
        let plane = Plane::new(&projection(), 0.0, 0.0).unwrap();
        plane.hex_tile(h).unwrap()
    };
    let (w, f) = (c(wall), c(front));
    // A surface point on the wall's own hex keeps it.
    assert_eq!(
        group_of(&[wall], [w[0] as f32, w[1] as f32]),
        Some((wall, Found::Own))
    );
    // A face standing a little into the hex in front belongs to the wall.
    let p = [
        (w[0] + 0.6 * (f[0] - w[0])) as f32,
        (w[1] + 0.6 * (f[1] - w[1])) as f32,
    ];
    assert_eq!(group_of(&[wall], p), Some((wall, Found::Snapped)));
    // So a walker on the hex in front draws over it, one behind does not.
    assert!(front > wall && 19_900 < wall);
    // With no wall beside it (an eave), the hex it stands over.
    assert_eq!(
        group_of(&[], [f[0] as f32, f[1] as f32]),
        Some((front, Found::Own))
    );
}

#[test]
fn tall_geometry_fades_where_it_hides_a_walker_and_kerbs_never_do() {
    let (refs, walkers) = wall_and_counter();
    let config = config_with(walkers.clone(), BackdropConfig::default());
    let sliced = painted(&refs, &config);
    let b = sliced.backdrop.as_ref().unwrap();
    assert!(b.stats.faded_pixels > 0);
    // Each walker hidden behind the fence has faded pixels over it.
    let mut hidden = 0;
    for &w in &walkers {
        let s = source_of(w);
        if !(s[0].abs() < 250.0 && s[1] > 0.0 && s[1] < 300.0) {
            continue;
        }
        let pixels = upright_in_box(b, w);
        if pixels.iter().any(|&(group, _)| w < group) {
            hidden += 1;
            assert!(
                pixels.iter().any(|&(_, f)| f == 1),
                "walker {w} has no fade"
            );
        }
    }
    assert!(hidden >= 4);
    // Without fade, no bit.
    let off = config_with(
        walkers.clone(),
        BackdropConfig {
            fade: false,
            ..BackdropConfig::default()
        },
    );
    let quiet = painted(&refs, &off);
    assert!(quiet.backdrop.unwrap().fade.iter().all(|&f| f == 0));
    // A kerb lower than `fade_kerb_z` never fades.
    let ground = flat();
    let kerb = [reference(
        5,
        "STAT",
        "kerb.nif",
        "kerb",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    )];
    let mut around = hexes_in_box([-700.0, 700.0], [-500.0, 500.0]);
    around.retain(|&h| {
        let s = source_of(h);
        !(s[0].abs() < 400.0 && s[1].abs() < 80.0)
    });
    let low = painted(&kerb, &config_with(around, BackdropConfig::default()));
    let low = low.backdrop.unwrap();
    assert!(low.stats.upright_pixels > 0);
    assert_eq!(low.stats.faded_pixels, 0);
}

#[test]
fn the_ceiling_cut_clips_per_triangle_and_drops_what_lies_above() {
    let ground = flat();
    let house = reference(
        1,
        "STAT",
        "house.nif",
        "house",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    let deck = reference(
        2,
        "STAT",
        "deck.nif",
        "deck",
        &ground,
        [1400.0, 0.0],
        250.0,
        0.0,
    );
    let walkers = BTreeSet::new();
    let whole = painted(
        &[house.clone(), deck.clone()],
        &config_with(walkers.clone(), BackdropConfig::default()),
    );
    let cut = painted(
        &[house, deck],
        &config_with(
            walkers,
            BackdropConfig {
                ceiling_cut_z: Some(180.0),
                ..BackdropConfig::default()
            },
        ),
    );
    let (whole, cut_b) = (whole.backdrop.unwrap(), cut.backdrop.as_ref().unwrap());
    check_planes(cut_b);
    assert!(cut_b.stats.cut_triangles > 0, "{:?}", cut_b.stats);
    // The house's walls keep their foot; the top of the painted image drops
    // by the clipped height or more (100 units of wall, its roof).
    let top = |b: &BackdropStatics| {
        (0..b.height as usize)
            .find(|&y| (0..b.width as usize).any(|x| b.colour[y * b.width as usize + x] != 0))
            .map(|y| i64::from(b.origin[1]) + y as i64)
            .unwrap()
    };
    let drop = top(cut_b) - top(&whole);
    assert!(drop >= 40, "the top moved {drop} pixels");
    assert!(cut_b.stats.upright_pixels > 0);
    // The deck lies wholly above the cut: skipped, not painted.
    let deck_key = reference(2, "STAT", "deck.nif", "deck", &flat(), [0.0; 2], 0.0, 0.0)
        .form
        .to_string();
    assert!(
        cut.skipped
            .iter()
            .any(|s| s.reference == deck_key && s.reason == SkipReason::AboveCut),
        "{:?}",
        cut.skipped
    );
    assert_eq!(cut.report.skips.get("above the ceiling cut"), Some(&1));
    assert_eq!(cut_b.stats.references, 1);
    assert_eq!(whole.stats.references, 2);
}

#[test]
fn walking_surfaces_are_floor_and_their_sides_upright() {
    let ground = flat();
    let porch = reference(
        1,
        "STAT",
        "porch.nif",
        "porch",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    let on_porch = hexes_in_box([-150.0, 150.0], [-150.0, 150.0]);
    let mut walkers = hexes_in_box([-700.0, 700.0], [-700.0, 700.0]);
    walkers.retain(|h| {
        let s = source_of(*h);
        !(s[0].abs() < 260.0 && s[1].abs() < 260.0) || on_porch.contains(h)
    });
    let config = SlicerConfig {
        open_hexes: on_porch.clone(),
        ..config_with(walkers, BackdropConfig::default())
    };
    let sliced = painted(&[porch], &config);
    let b = sliced.backdrop.unwrap();
    check_planes(&b);
    assert!(
        b.stats.floor_pixels > 0 && b.stats.upright_pixels > 0,
        "{:?}",
        b.stats
    );
    // The porch top's centre is floor; its open hexes are not walls.
    let p = projection();
    let w = window();
    let top = p.screen(p.tile_from_source([w.x_west, w.y_north, 100.0], [0.0, 0.0, 145.0]));
    let at = pixel(&b, top[0].floor() as i64, top[1].floor() as i64).unwrap();
    assert!(at.colour != 0);
    assert_eq!(at.depth, 0);
    assert!(on_porch.iter().all(|h| !b.wall_hexes.contains(h)));
    // Its south face, just above the ground, is upright.
    let face = p.screen(p.tile_from_source([w.x_west, w.y_north, 100.0], [0.0, -212.0, 108.0]));
    let at = pixel(&b, face[0].floor() as i64, face[1].floor() as i64).unwrap();
    assert!(at.colour != 0);
    assert!(at.depth >= 1, "the porch's side is drawn under walkers");
}

#[test]
fn interactive_references_stay_objects_and_nothing_else_does() {
    let ground = flat();
    let refs = vec![
        reference(
            1,
            "STAT",
            "fence.nif",
            "fence",
            &ground,
            [0.0, 0.0],
            0.0,
            0.0,
        ),
        reference(
            2,
            "DOOR",
            "door.nif",
            "crate",
            &ground,
            [0.0, -400.0],
            0.0,
            0.0,
        ),
        reference(
            3,
            "CONT",
            "chest.nif",
            "crate",
            &ground,
            [300.0, -400.0],
            0.0,
            0.0,
        ),
        reference(
            4,
            "MISC",
            "can.nif",
            "crate",
            &ground,
            [-300.0, -400.0],
            0.0,
            0.0,
        ),
        // Would be sliced: a terminal bank.
        reference(
            5,
            "TERM",
            "terminals.nif",
            "counter",
            &ground,
            [0.0, 600.0],
            0.0,
            0.0,
        ),
        // Would be sliced: named interactive by the caller.
        reference(
            6,
            "STAT",
            "lever.nif",
            "counter",
            &ground,
            [700.0, 600.0],
            0.0,
            0.0,
        ),
        // A road, flat: a ground overlay as in Target A.
        reference(
            7,
            "STAT",
            "road.nif",
            "road",
            &ground,
            [-900.0, 900.0],
            0.0,
            0.0,
        ),
    ];
    let lever = refs[5].form.to_string();
    let config = SlicerConfig {
        backdrop: Some(BackdropConfig {
            interactive: [lever.clone()].into_iter().collect(),
            ..BackdropConfig::default()
        }),
        ..SlicerConfig::default()
    };
    let sliced = painted(&refs, &config);
    let b = sliced.backdrop.as_ref().unwrap();
    assert_eq!(b.stats.references, 1, "only the fence is painted");
    assert_eq!(b.stats.interactive_sprites, 2);
    let roles: BTreeSet<Role> = sliced.placements.iter().map(|p| p.role).collect();
    assert_eq!(
        roles,
        [Role::Door, Role::Container, Role::Item, Role::Scenery]
            .into_iter()
            .collect()
    );
    let scenery: BTreeSet<&str> = sliced
        .placements
        .iter()
        .filter(|p| p.role == Role::Scenery)
        .map(|p| p.reference.as_str())
        .collect();
    assert_eq!(scenery.len(), 2);
    assert!(scenery.contains(lever.as_str()));
    assert!(sliced.art.iter().all(|a| a.category != ArtCategory::Walls));
    assert_eq!(sliced.overlays.len(), 1, "the road stays a ground overlay");
    // The same placements as a Target A run gives them, once the painted
    // classes are taken out.
    let plain = run(
        &assets(),
        &refs[1..4],
        &flat(),
        &big_budget(),
        &SlicerConfig::default(),
    )
    .unwrap();
    let ours: Vec<_> = sliced
        .placements
        .iter()
        .filter(|p| p.role != Role::Scenery)
        .map(|p| (p.hex, p.displacement, p.role, p.reference.clone()))
        .collect();
    let theirs: Vec<_> = plain
        .placements
        .iter()
        .map(|p| (p.hex, p.displacement, p.role, p.reference.clone()))
        .collect();
    assert_eq!(ours, theirs);
    // Estimates count no entry for what is painted.
    let w = window();
    let estimate = estimate_with(
        &assets(),
        &refs,
        &w,
        &flat(),
        &projection(),
        &big_budget(),
        &config,
    )
    .unwrap();
    assert_eq!(estimate.category(ArtCategory::Walls).used, 0);
}

#[test]
fn the_image_is_seamless_and_does_not_depend_on_the_window_size() {
    let (refs, walkers) = wall_and_counter();
    let mut refs = refs;
    let ground = flat();
    refs.push(reference(
        3,
        "STAT",
        "house.nif",
        "house",
        &ground,
        [900.0, 300.0],
        0.0,
        0.4,
    ));
    let big = painted(
        &refs,
        &config_with(walkers.clone(), BackdropConfig::default()),
    );
    let small = painted(
        &refs,
        &SlicerConfig {
            render_tile: 96,
            ..config_with(walkers, BackdropConfig::default())
        },
    );
    let (big, small) = (big.backdrop.unwrap(), small.backdrop.unwrap());
    assert!(small.stats.windows > big.stats.windows);
    assert_eq!(
        (big.origin, big.width, big.height),
        (small.origin, small.width, small.height)
    );
    assert_eq!(big.colour, small.colour);
    assert_eq!(big.depth, small.depth);
    assert_eq!(big.fade, small.fade);
    assert_eq!(big.wall_hexes, small.wall_hexes);
}

#[test]
fn lighting_changes_colours_only() {
    let (refs, walkers) = wall_and_counter();
    let plain = painted(
        &refs,
        &config_with(walkers.clone(), BackdropConfig::default()),
    );
    let lit = painted(
        &refs,
        &config_with(
            walkers,
            BackdropConfig {
                lighting: Lighting {
                    ambient_lift: 1.0,
                    shadow_floor: 0.6,
                    floor_calm: 0.5,
                },
                ..BackdropConfig::default()
            },
        ),
    );
    let (plain, lit) = (plain.backdrop.unwrap(), lit.backdrop.unwrap());
    check_planes(&lit);
    assert_eq!(plain.depth, lit.depth);
    assert_eq!(plain.fade, lit.fade);
    assert_ne!(plain.colour, lit.colour);
    let map = palette_map();
    let luma = |i: u8| map.oklab(i)[0];
    let mean = |b: &BackdropStatics| {
        let painted: Vec<f64> = b
            .colour
            .iter()
            .filter(|&&c| c != 0)
            .map(|&c| luma(c))
            .collect();
        painted.iter().sum::<f64>() / painted.len() as f64
    };
    assert!(mean(&lit) > mean(&plain));
}

#[test]
fn target_a_has_no_backdrop() {
    let (refs, _) = wall_and_counter();
    let sliced = run(
        &assets(),
        &refs,
        &flat(),
        &big_budget(),
        &SlicerConfig::default(),
    )
    .unwrap();
    assert!(sliced.backdrop.is_none());
    assert!(sliced.placements.iter().any(|p| p.role == Role::WallStrip));
}

#[test]
fn a_wall_across_the_rows_sorts_its_walkers_too() {
    let ground = flat();
    let refs = [reference(
        1,
        "STAT",
        "fence.nif",
        "fence",
        &ground,
        [0.0, 0.0],
        0.0,
        std::f32::consts::FRAC_PI_2,
    )];
    let mut walkers = hexes_in_box([-600.0, 600.0], [-700.0, 700.0]);
    walkers.retain(|&h| {
        let s = source_of(h);
        !(s[0].abs() < 80.0 && s[1].abs() < 400.0)
    });
    let sliced = painted(
        &refs,
        &config_with(walkers.clone(), BackdropConfig::default()),
    );
    let b = sliced.backdrop.unwrap();
    check_planes(&b);
    let walls: BTreeSet<i32> = b.wall_hexes.iter().copied().collect();
    for &d in &b.depth {
        if d >= 1 {
            assert!(walls.contains(&(i32::from(d) - 1)));
        }
    }
    let (mut wrong, mut checked) = (Vec::new(), 0);
    for &w in &walkers {
        let s = source_of(w);
        if s[1].abs() > 250.0 || s[0].abs() > 300.0 {
            continue;
        }
        // West of the wall is nearer the viewer.
        let front = s[0] < 0.0;
        let pixels = upright_in_box(&b, w);
        if pixels.is_empty() {
            continue;
        }
        checked += 1;
        let ok = if front {
            pixels.iter().all(|&(g, _)| w > g)
        } else {
            pixels.iter().all(|&(g, _)| w <= g)
        };
        if !ok {
            wrong.push((w, s, front));
        }
    }
    assert!(checked >= 4);
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn an_interior_room_loses_its_ceiling_and_keeps_its_floor() {
    use super::interior::room_mesh;
    let floor_z = 3456.0;
    let assets = TestAssets::new().with("room", room_mesh());
    let ground = sampler(|_, _| floor_z);
    let room = reference(1, "STAT", "room.nif", "room", &ground, [0.0, 0.0], 0.0, 0.0);
    let inside = hexes_in_box([-90.0, 90.0], [-90.0, 90.0]);
    let config = SlicerConfig {
        interior: Some(crate::InteriorSlice::at(floor_z)),
        open_hexes: inside.clone(),
        // Low enough that the near walls do not hide the floor's far part.
        backdrop: Some(BackdropConfig {
            ceiling_cut_z: Some(60.0),
            ..BackdropConfig::default()
        }),
        ..SlicerConfig::default()
    };
    let sliced = run(&assets, &[room], &ground, &big_budget(), &config).unwrap();
    let b = sliced.backdrop.unwrap();
    check_planes(&b);
    assert!(
        b.stats.cut_triangles > 0 && b.stats.floor_pixels > 0,
        "{:?}",
        b.stats
    );
    assert!(sliced.overlays.is_empty(), "indoors the floor is painted");
    // The room's far corner shows its floor (the ceiling is gone), at
    // depth 0.
    let p = projection();
    let w = window();
    let c = p.screen(p.tile_from_source([w.x_west, w.y_north, floor_z], [60.0, 80.0, floor_z]));
    let at = pixel(&b, c[0].floor() as i64, c[1].floor() as i64).unwrap();
    assert_ne!(at.colour, 0);
    assert_eq!(at.depth, 0);
    // Its walls block; its floor does not.
    assert!(!b.wall_hexes.is_empty());
    assert!(inside.iter().all(|h| !b.wall_hexes.contains(h)));
}

/// Outdoors the ceiling cut reaches scenery sprites too: a tall post (a
/// stilt under a deck) keeps its foot and loses what stands above the cut.
#[test]
fn the_ceiling_cut_clips_a_tall_scenery_post_outdoors() {
    let ground = flat();
    let post = reference(3, "STAT", "post.nif", "post", &ground, [0.0, 0.0], 0.0, 0.0);
    let assets = assets().with(
        "post",
        mesh(&nif::fixture::box_mesh([20.0, 20.0, 500.0], WALL)),
    );
    let run_with = |cut: Option<f32>| {
        run(
            &assets,
            std::slice::from_ref(&post),
            &flat(),
            &big_budget(),
            &config_with(
                BTreeSet::new(),
                BackdropConfig {
                    ceiling_cut_z: cut,
                    ..BackdropConfig::default()
                },
            ),
        )
        .expect("backdrop run")
    };
    let whole = run_with(None).backdrop.unwrap();
    let cut = run_with(Some(180.0)).backdrop.unwrap();
    check_planes(&cut);
    assert!(cut.stats.cut_triangles > 0, "{:?}", cut.stats);
    assert!(cut.stats.upright_pixels > 0);
    assert!(
        cut.height + 40 <= whole.height,
        "{} high cut, {} whole",
        cut.height,
        whole.height
    );
}
