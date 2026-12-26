//! Target B: the painted backdrop's planes, depth rule, wall hexes, fade,
//! ceiling cut and interactive objects, on synthetic walls, counters and
//! walkers.

use std::collections::BTreeSet;

use foundry_render::Lighting;

use super::*;
use crate::hex::{self, Plane};
use crate::{
    ArtCategory, BackdropConfig, BackdropStatics, FloorField, Role, RouteTone, SkipReason,
    estimate_with,
};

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

#[test]
fn the_ceiling_cut_clips_a_wire_prop_too() {
    // A tall lattice (a fence on a deck, a cable mast) named a wire prop:
    // drawn without floor, and cut like any upright geometry.
    let ground = flat();
    let mast = reference(3, "STAT", "post.nif", "post", &ground, [0.0, 0.0], 0.0, 0.0);
    let assets = assets().with(
        "post",
        mesh(&nif::fixture::box_mesh([20.0, 20.0, 500.0], WALL)),
    );
    let run_with = |cut: Option<f32>| {
        let mut config = config_with(
            BTreeSet::new(),
            BackdropConfig {
                ceiling_cut_z: cut,
                ..BackdropConfig::default()
            },
        );
        config.wire = Some(crate::WireRule {
            patterns: vec!["post".to_owned()],
            ..crate::WireRule::default()
        });
        run(
            &assets,
            std::slice::from_ref(&mast),
            &flat(),
            &big_budget(),
            &config,
        )
        .expect("backdrop run")
    };
    let whole = run_with(None);
    assert_eq!(whole.report.wire_props, 1, "the mast is a wire prop");
    let whole = whole.backdrop.unwrap();
    let cut = run_with(Some(180.0)).backdrop.unwrap();
    check_planes(&cut);
    assert!(cut.stats.cut_triangles > 0, "{:?}", cut.stats);
    assert!(cut.stats.upright_pixels > 0);
    assert_eq!(cut.stats.floor_triangles, 0, "no lattice is floor");
    assert!(
        cut.height + 40 <= whole.height,
        "{} high cut, {} whole",
        cut.height,
        whole.height
    );
}

/// The display luma (0 to 1) of every index of the synthetic palette.
fn lumas() -> Vec<f64> {
    let palette = vault_formats::Palette::parse(&quantize::fixture::synthetic_palette()).unwrap();
    palette
        .rgba8()
        .iter()
        .map(|[r, g, b, _]| {
            (0.2126 * f64::from(*r) + 0.7152 * f64::from(*g) + 0.0722 * f64::from(*b)) / 255.0
        })
        .collect()
}

/// A painted run over `ground` with these extra assets.
fn painted_on(
    extra: &[(&str, nif::StaticMesh)],
    refs: &[Reference],
    ground: &mir::GroundSampler,
    config: &SlicerConfig,
) -> Sliced {
    let mut a = assets();
    for (hash, m) in extra {
        a = a.with(hash, m.clone());
    }
    run(&a, refs, ground, &big_budget(), config).expect("backdrop run")
}

#[test]
fn the_floor_only_plane_matches_the_visible_floor_and_runs_on_under_walls() {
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
    let fence = reference(
        2,
        "STAT",
        "fence.nif",
        "fence",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    let on_porch = hexes_in_box([-150.0, 150.0], [-150.0, 150.0]);
    let config = |under: bool| SlicerConfig {
        open_hexes: on_porch.clone(),
        ..config_with(
            hexes_in_box([-700.0, 700.0], [-700.0, 700.0]),
            BackdropConfig {
                under_floor: under,
                ..BackdropConfig::default()
            },
        )
    };
    let refs = [porch, fence];
    let plain = painted(&refs, &config(false)).backdrop.unwrap();
    let with = painted(&refs, &config(true)).backdrop.unwrap();
    assert!(plain.under_floor.is_none());
    let under = with.under_floor.clone().expect("the floor-only plane");
    // The visible planes are the same bytes either way.
    assert_eq!(
        (&plain.colour, &plain.depth, &plain.fade, plain.origin),
        (&with.colour, &with.depth, &with.fade, with.origin)
    );
    assert_eq!(plain.stats, with.stats);
    let under_at = |x: i64, y: i64| -> u8 {
        let (i, j) = (
            x - i64::from(under.origin[0]),
            y - i64::from(under.origin[1]),
        );
        if i < 0 || j < 0 || i >= i64::from(under.width) || j >= i64::from(under.height) {
            return 0;
        }
        under.colour[(j * i64::from(under.width) + i) as usize]
    };
    assert!(
        under
            .colour
            .iter()
            .all(|c| *c <= quantize::LAST_STATIC_INDEX)
    );
    let (mut same, mut beneath) = (0, 0);
    for j in 0..with.height as i64 {
        for i in 0..with.width as i64 {
            let k = (j * i64::from(with.width) + i) as usize;
            let (x, y) = (i64::from(with.origin[0]) + i, i64::from(with.origin[1]) + j);
            let u = under_at(x, y);
            if with.colour[k] != 0 && with.depth[k] == 0 {
                // Every visible floor pixel: the same index, so the floor
                // tiles under a faded wall meet the floor without a seam.
                assert_eq!(u, with.colour[k], "floor pixel ({x}, {y})");
                same += 1;
            } else if with.depth[k] >= 1 && u != 0 {
                beneath += 1;
            }
        }
    }
    assert!(same > 500, "{same} floor pixels");
    assert!(beneath > 100, "{beneath} floor pixels under the fence");
}

/// A long plank: 1,400 units east-west.
fn plank() -> nif::StaticMesh {
    mesh(&nif::fixture::box_mesh([1400.0, 300.0, 40.0], ROOF))
}

/// The walkable surface of `height` over the test area, as triangles.
fn surface(height: impl Fn(f32, f32) -> f32) -> Vec<[[f32; 3]; 3]> {
    let p = |x: f32, y: f32| [x, y, height(x, y)];
    let mut out = Vec::new();
    let step = 500.0;
    for i in -8..8 {
        for j in -8..8 {
            let (x, y) = (i as f32 * step, j as f32 * step);
            out.push([p(x, y), p(x + step, y), p(x + step, y + step)]);
            out.push([p(x, y), p(x + step, y + step), p(x, y + step)]);
        }
    }
    out
}

/// The ceiling cut measured from the local floor: a sloping floor with a
/// deck anchored on its high side and overhanging the low side. Measured
/// from its own anchor the deck stands under the cut; measured from the
/// floor under each fragment, its overhang lies far above it and goes,
/// while the part over the high side stays.
#[test]
fn the_local_floor_cut_removes_a_deck_overhanging_the_low_side() {
    let slope = |x: f32, _y: f32| 100.0 + 0.4 * x;
    let ground = sampler(slope);
    let deck = reference(
        1,
        "STAT",
        "plank.nif",
        "plank",
        &ground,
        [600.0, 0.0],
        100.0,
        0.0,
    );
    let run_with = |field: Option<FloorField>| {
        painted_on(
            &[("plank", plank())],
            std::slice::from_ref(&deck),
            &ground,
            &config_with(
                BTreeSet::new(),
                BackdropConfig {
                    ceiling_cut_z: Some(180.0),
                    floor_field: field,
                    ..BackdropConfig::default()
                },
            ),
        )
        .backdrop
        .unwrap()
    };
    let anchored = run_with(None);
    let field = FloorField::from_triangles(&surface(slope), 50.0).with_fallback(Some(100.0));
    let local = run_with(Some(field));
    check_planes(&local);
    assert_eq!(anchored.stats.cut_triangles, 0, "{:?}", anchored.stats);
    assert!(local.stats.cut_triangles > 0, "{:?}", local.stats);
    assert!(local.stats.field_splits > 0, "{:?}", local.stats);
    let (a, l) = (anchored.stats.upright_pixels, local.stats.upright_pixels);
    assert!(l > 0, "the high side stays");
    assert!(l * 10 < a * 8, "{l} of {a} pixels left");
    // The local floor that is the anchor's own everywhere changes nothing
    // that matters: a flat field at the anchor's ground keeps the deck.
    let flat_field = FloorField::from_triangles(&surface(|_, _| 100.0 + 0.4 * 600.0), 50.0);
    let level = run_with(Some(flat_field));
    assert_eq!(level.stats.cut_triangles, 0);
}

/// The varying cut leaves a wall's lower part with a clean top: every
/// kept corner lies under the cut surface, and the top edge follows it.
#[test]
fn the_varying_cut_follows_the_surface_along_a_wall() {
    use crate::interior::{InteriorSlice, split_by_surface};
    let wall = mesh(&nif::fixture::box_mesh([1000.0, 10.0, 400.0], WALL));
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let settings = InteriorSlice {
        floor_z: 0.0,
        cut_height: f32::INFINITY,
        floor_band: [-1.0e9, 8.0],
        hang_clearance: f32::INFINITY,
    };
    let cut = |p: [f32; 3]| 150.0 + 0.1 * p[0];
    let s = split_by_surface(
        &wall,
        &identity,
        0.0,
        &settings,
        0.7,
        &|p| [cut(p), cut(p)],
        100.0,
        f32::NEG_INFINITY,
    );
    assert!(s.cut_triangles > 0 && s.subdivided_triangles > 0, "{s:?}");
    let walls = s.walls.expect("the lower part stays");
    let mut top_at = [f32::NEG_INFINITY; 2];
    for p in &walls.primitives {
        for t in p.indices.as_chunks::<3>().0 {
            for &i in t {
                let v = p.positions[i as usize];
                assert!(v[2] <= cut(v) + 0.5, "{v:?} above the cut");
                let end = usize::from(v[0] > 0.0);
                if (v[0].abs() - 500.0).abs() < 1.0 {
                    top_at[end] = top_at[end].max(v[2]);
                }
            }
        }
    }
    // The top edge at both ends of the wall stands at the cut there.
    assert!(
        (top_at[0] - cut([-500.0, 0.0, 0.0])).abs() < 1.0,
        "{top_at:?}"
    );
    assert!(
        (top_at[1] - cut([500.0, 0.0, 0.0])).abs() < 1.0,
        "{top_at:?}"
    );
    // A constant cut is the plain split, byte for byte.
    let flat = split_by_surface(
        &wall,
        &identity,
        0.0,
        &settings,
        0.7,
        &|_| [150.0, 150.0],
        f32::INFINITY,
        f32::NEG_INFINITY,
    );
    let plain = crate::interior::split_between(
        &wall,
        &identity,
        0.0,
        &settings,
        0.7,
        150.0,
        f32::NEG_INFINITY,
    );
    assert_eq!(flat.walls, plain.walls);
    assert_eq!(flat.cut_triangles, plain.cut_triangles);
}

/// A plaza floor 2,000 units a side, 45 high: floor pixels everywhere.
fn plaza() -> nif::StaticMesh {
    mesh(&nif::fixture::box_mesh([2000.0, 2000.0, 45.0], ROOF))
}

/// The corridor of the route tests: hexes within 100 units of y = 0.
fn corridor() -> Vec<i32> {
    hexes_in_box([-900.0, 900.0], [-100.0, 100.0])
        .into_iter()
        .collect()
}

#[test]
fn the_route_tone_lifts_the_walkway_softly_and_calms_the_rest() {
    let ground = flat();
    let floor = reference(
        1,
        "STAT",
        "plaza.nif",
        "plaza",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    // Its top is walkable.
    let on_plaza = hexes_in_box([-950.0, 950.0], [-950.0, 950.0]);
    let run_with = |routes: Option<RouteTone>| {
        painted_on(
            &[("plaza", plaza())],
            std::slice::from_ref(&floor),
            &ground,
            &SlicerConfig {
                open_hexes: on_plaza.clone(),
                ..config_with(
                    on_plaza.clone(),
                    BackdropConfig {
                        routes,
                        ..BackdropConfig::default()
                    },
                )
            },
        )
        .backdrop
        .unwrap()
    };
    let plain = run_with(None);
    // The identity tone is no tone.
    let identity = run_with(Some(RouteTone::default()));
    assert_eq!(
        (&plain.colour, &plain.depth, &plain.fade),
        (&identity.colour, &identity.depth, &identity.fade)
    );
    let toned = run_with(Some(RouteTone {
        corridor_hexes: corridor(),
        floor_lift: 0.12,
        off_route_calm: 0.3,
        ..RouteTone::default()
    }));
    check_planes(&toned);
    assert!(toned.stats.route_toned_pixels > 0, "{:?}", toned.stats);
    assert_eq!(toned.stats.floor_pixels, plain.stats.floor_pixels);
    // Mean luma by distance from the corridor's centre line (source y).
    let p = projection();
    let w = window();
    let plane = Plane::new(&p, w.x_west, w.y_north).unwrap();
    let luma = lumas();
    let bands = |b: &BackdropStatics| {
        let mut sums = [(0.0f64, 0usize); 4];
        for j in 0..b.height as usize {
            for i in 0..b.width as usize {
                let k = j * b.width as usize + i;
                if b.colour[k] == 0 || b.depth[k] != 0 {
                    continue;
                }
                let q = [
                    f64::from(b.origin[0]) + i as f64 + 0.5,
                    f64::from(b.origin[1]) + j as f64 + 0.5,
                ];
                // The plaza's top stands 45 units up; near enough.
                let s = plane.source_of_tile(plane.tile_of_screen(q));
                if s[0].abs() > 700.0 {
                    continue;
                }
                let band = match s[1].abs() {
                    d if d < 60.0 => 0,
                    d if d < 200.0 => 1,
                    d if d > 450.0 && d < 900.0 => 3,
                    _ => 2,
                };
                sums[band].0 += luma[usize::from(b.colour[k])];
                sums[band].1 += 1;
            }
        }
        sums.map(|(s, n)| s / n.max(1) as f64)
    };
    let (before, after) = (bands(&plain), bands(&toned));
    assert!(after[0] > before[0] + 0.02, "{before:?} -> {after:?}");
    assert!(after[3] < before[3] - 0.01, "{before:?} -> {after:?}");
    // A soft edge: the band just past the corridor lies between.
    let gain = |k: usize| after[k] - before[k];
    assert!(
        gain(1) < gain(0) && gain(1) > gain(3),
        "{before:?} -> {after:?}"
    );
}

#[test]
fn a_corridor_gets_its_clearance_cut_and_fades_what_stands_in_front() {
    let ground = flat();
    // A fence across the corridor, and one in front of it (south).
    let across = reference(
        1,
        "STAT",
        "fence.nif",
        "fence",
        &ground,
        [0.0, 0.0],
        0.0,
        std::f32::consts::FRAC_PI_2,
    );
    let front = reference(
        2,
        "STAT",
        "fence.nif",
        "fence",
        &ground,
        [0.0, -260.0],
        0.0,
        0.0,
    );
    let run_with = |refs: &[Reference], routes: Option<RouteTone>| {
        painted(
            refs,
            &config_with(
                BTreeSet::new(),
                BackdropConfig {
                    fade_kerb_z: 200.0,
                    routes,
                    ..BackdropConfig::default()
                },
            ),
        )
        .backdrop
        .unwrap()
    };
    let tone = RouteTone {
        corridor_hexes: corridor(),
        clearance_cut_z: Some(40.0),
        ..RouteTone::default()
    };
    let whole = run_with(std::slice::from_ref(&across), None);
    let cleared = run_with(std::slice::from_ref(&across), Some(tone.clone()));
    check_planes(&cleared);
    assert_eq!(whole.stats.cut_triangles, 0);
    assert!(cleared.stats.cut_triangles > 0, "{:?}", cleared.stats);
    assert!(cleared.stats.upright_pixels < whole.stats.upright_pixels);
    // Off the corridor the fence keeps its full height: some of it is left
    // above the clearance.
    assert!(cleared.stats.upright_pixels * 2 > whole.stats.upright_pixels);

    let unfaded = run_with(std::slice::from_ref(&front), None);
    assert_eq!(unfaded.stats.faded_pixels, 0, "under the kerb height");
    let faded = run_with(std::slice::from_ref(&front), Some(tone));
    check_planes(&faded);
    assert!(faded.stats.corridor_faded_pixels > 50, "{:?}", faded.stats);
    assert_eq!(faded.stats.faded_pixels, faded.stats.corridor_faded_pixels);
}

/// A bare shape (untextured, no shader, no alpha property, vertex
/// colours) is left out of the painting; with the switch off it is drawn.
#[test]
fn bare_shapes_are_left_out_of_the_painting() {
    let mut slab = mesh(&nif::fixture::box_mesh([600.0, 100.0, 150.0], WALL));
    for p in &mut slab.primitives {
        p.material.textures.clear();
        p.material.shader = None;
        p.material.alpha_flags = None;
        p.colors = Some(vec![[0.65, 0.65, 0.63, 1.0]; p.positions.len()]);
        assert!(crate::is_bare_shape(p));
    }
    let ground = flat();
    let r = reference(
        1,
        "STAT",
        "apron.nif",
        "apron",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    let run_with = |drop: bool| {
        painted_on(
            &[("apron", slab.clone())],
            std::slice::from_ref(&r),
            &ground,
            &config_with(
                BTreeSet::new(),
                BackdropConfig {
                    drop_bare_shapes: drop,
                    ..BackdropConfig::default()
                },
            ),
        )
    };
    let dropped = run_with(true);
    let b = dropped.backdrop.as_ref().unwrap();
    assert_eq!(b.stats.references, 0);
    assert_eq!(b.stats.bare_shapes, 1);
    assert!(b.colour.is_empty());
    assert!(
        dropped
            .skipped
            .iter()
            .any(|s| s.reason == SkipReason::NoGeometry)
    );
    let kept = run_with(false).backdrop.unwrap();
    assert_eq!(kept.stats.references, 1);
    assert!(kept.stats.floor_pixels + kept.stats.upright_pixels > 0);
    // A textured shape is never bare.
    let walls = mesh(&nif::fixture::box_mesh([10.0, 10.0, 10.0], WALL));
    assert!(walls.primitives.iter().all(|p| !crate::is_bare_shape(p)));
}

/// A ramp: a box whose top rises from the floor at its west end to `rise`
/// at its east end.
fn wedge(length: f32, width: f32, rise: f32) -> nif::StaticMesh {
    let mut m = mesh(&nif::fixture::box_mesh([length, width, 4.0], WALL));
    for p in &mut m.primitives {
        for q in &mut p.positions {
            if q[2] > 2.0 {
                q[2] = 4.0 + rise * (q[0] + length / 2.0) / length;
            }
        }
        p.normals = None;
    }
    m
}

#[test]
fn a_pocket_leaves_out_a_ramp_to_nowhere() {
    let ground = flat();
    let refs = [
        reference(
            1,
            "STAT",
            "plaza.nif",
            "plaza",
            &ground,
            [0.0, 0.0],
            0.0,
            0.0,
        ),
        reference(
            2,
            "STAT",
            "ramp.nif",
            "ramp",
            &ground,
            [-200.0, 300.0],
            0.0,
            0.0,
        ),
    ];
    // The ramp's upper half stands over hexes this level does not walk.
    let holes = hexes_in_box([-200.0, 200.0], [220.0, 380.0]);
    let walkers: BTreeSet<i32> = hexes_in_box([-950.0, 950.0], [-950.0, 950.0])
        .into_iter()
        .filter(|h| !holes.contains(h))
        .collect();
    let extra = [("plaza", plaza()), ("ramp", wedge(800.0, 160.0, 340.0))];
    let run_with = |pocket: Option<crate::Pocket>| {
        painted_on(
            &extra,
            &refs,
            &ground,
            &SlicerConfig {
                open_hexes: walkers.clone(),
                ..config_with(
                    walkers.clone(),
                    BackdropConfig {
                        pocket,
                        ..BackdropConfig::default()
                    },
                )
            },
        )
    };
    let before = run_with(None);
    let after = run_with(Some(crate::Pocket {
        walkable_hexes: walkers.iter().copied().collect(),
        ..crate::Pocket::default()
    }));
    let (b, a) = (before.backdrop.unwrap(), after.backdrop.unwrap());
    let stats = a.stats.pocket.clone().expect("pocket stats");
    assert_eq!(
        (stats.ramps, stats.stairs, stats.dropped_references),
        (1, 0, 1),
        "{stats:?}"
    );
    assert!(
        after
            .skipped
            .iter()
            .any(|s| s.reason == SkipReason::FalseWayUp)
    );
    assert!(
        !before
            .skipped
            .iter()
            .any(|s| s.reason == SkipReason::FalseWayUp)
    );
    // No upright pixel is left where the ramp stood, and no stump: every
    // pixel the ramp painted is floor (the plaza) or nothing now.
    let differing = if (b.origin, b.width, b.height) == (a.origin, a.width, a.height) {
        b.colour
            .iter()
            .zip(&a.colour)
            .filter(|(x, y)| x != y)
            .count()
    } else {
        usize::MAX
    };
    assert!(differing > 100, "{differing}");
    // A clean edge: exactly the plaza alone, no stump of the ramp left.
    let alone = painted_on(
        &extra,
        &refs[..1],
        &ground,
        &SlicerConfig {
            open_hexes: walkers.clone(),
            ..config_with(walkers.clone(), BackdropConfig::default())
        },
    )
    .backdrop
    .unwrap();
    assert_eq!(
        (a.origin, a.width, a.height),
        (alone.origin, alone.width, alone.height)
    );
    assert!(a.colour == alone.colour && a.depth == alone.depth);
    assert!(b.stats.pocket.is_none());
}

#[test]
fn exit_grids_are_stamped_exactly_over_their_hexes() {
    let ground = flat();
    let refs = [reference(
        1,
        "STAT",
        "plaza.nif",
        "plaza",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    )];
    let walkers = hexes_in_box([-950.0, 950.0], [-950.0, 950.0]);
    let exit: Vec<i32> = hexes_in_box([-120.0, 120.0], [-60.0, 60.0])
        .into_iter()
        .collect();
    assert!(exit.len() >= 4);
    let run_with = |marks: Vec<foundry_render::ExitMark>| {
        painted_on(
            &[("plaza", plaza())],
            &refs,
            &ground,
            &SlicerConfig {
                open_hexes: walkers.clone(),
                ..config_with(
                    walkers.clone(),
                    BackdropConfig {
                        exit_marks: marks,
                        floorplate: Some(crate::Floorplate {
                            walkable_hexes: walkers.iter().copied().collect(),
                            threshold_hexes: exit.clone(),
                            ..crate::Floorplate::default()
                        }),
                        ..BackdropConfig::default()
                    },
                )
            },
        )
        .backdrop
        .unwrap()
    };
    let plain = run_with(Vec::new());
    let marked = run_with(vec![foundry_render::ExitMark {
        hexes: exit.clone(),
        kind: foundry_render::ExitKind::World,
    }]);
    assert_eq!((plain.origin, plain.width), (marked.origin, marked.width));
    let grid = vault_formats::geometry::HexGrid::default();
    let (mut changed, mut inside) = (0, 0);
    for j in 0..plain.height as i32 {
        for i in 0..plain.width as i32 {
            let at = (j * plain.width as i32 + i) as usize;
            let point = [plain.origin[0] + i, plain.origin[1] + j];
            let in_exit = grid.pick_hex(point).is_some_and(|h| exit.contains(&h));
            if plain.colour[at] != 0 && plain.depth[at] == 0 && in_exit {
                inside += 1;
            }
            if plain.colour[at] != marked.colour[at] {
                assert!(in_exit, "pixel {point:?} changed outside the exit hexes");
                assert_eq!(marked.depth[at], 0, "only floor is stamped");
                changed += 1;
            }
        }
    }
    assert!(
        inside > 0 && changed * 10 >= inside * 9,
        "{changed} of {inside}: {:?}",
        marked.stats
    );
    assert_eq!(marked.stats.exit_pixels, inside as u64);
    // The stamp reads red-brown: redder than green on the stamped pixels.
    let palette = vault_formats::Palette::parse(&quantize::fixture::synthetic_palette()).unwrap();
    let rgb = palette.rgba8();
    let reddish = (0..marked.colour.len())
        .filter(|&k| marked.colour[k] != plain.colour[k])
        .filter(|&k| {
            let c = rgb[marked.colour[k] as usize];
            c[0] > c[1]
        })
        .count();
    assert!(reddish * 2 > changed, "{reddish} of {changed}");
}

/// One small triangle: a door model that is only an activation surface.
fn hit_plane() -> nif::StaticMesh {
    let mut m = mesh(&nif::fixture::box_mesh([30.0, 2.0, 40.0], WALL));
    for p in &mut m.primitives {
        p.indices.truncate(3);
    }
    m
}

/// Two gate leaves, `leaf` wide each, either side of the origin.
fn two_leaves(leaf: f32, height: f32) -> nif::StaticMesh {
    let mut m = mesh(&nif::fixture::box_mesh([leaf, 20.0, height], WALL));
    let mut right = m.primitives[0].clone();
    for q in &mut m.primitives[0].positions {
        q[0] -= leaf / 2.0 + 2.0;
    }
    for q in &mut right.positions {
        q[0] += leaf / 2.0 + 2.0;
    }
    m.primitives.push(right);
    m
}

#[test]
fn a_bare_exit_door_is_drawn_with_its_twin_gate() {
    let ground = flat();
    let mut door = reference(
        1,
        "DOOR",
        "gatedoor.nif",
        "hit",
        &ground,
        [0.0, 0.0],
        0.0,
        0.3,
    );
    door.teleport = Some(mir::TeleportDoc {
        door: mir::FormKey::new("test.esm", 0x77),
        cell: None,
        position: [0.0; 3],
        rotation: [0.0; 3],
    });
    let gate = reference(
        2,
        "STAT",
        "gates.nif",
        "leaves",
        &ground,
        [0.0, 0.0],
        0.0,
        0.3,
    );
    let house = reference(
        3,
        "STAT",
        "gatehouse.nif",
        "house",
        &ground,
        [2.0, 1.0],
        0.0,
        0.3,
    );
    let elsewhere = reference(
        4,
        "STAT",
        "gates.nif",
        "leaves",
        &ground,
        [600.0, 0.0],
        0.0,
        0.3,
    );
    let refs = [door.clone(), gate, house, elsewhere];
    let walkers = hexes_in_box([-900.0, 900.0], [-900.0, 900.0]);
    let run_with = |twins: bool, leaf: f32| {
        painted_on(
            &[
                ("hit", hit_plane()),
                ("leaves", two_leaves(leaf, 260.0)),
                (
                    "house",
                    mesh(&nif::fixture::box_mesh([1400.0, 300.0, 420.0], WALL)),
                ),
            ],
            &refs,
            &ground,
            &config_with(
                walkers.clone(),
                BackdropConfig {
                    exit_door_twins: twins,
                    ..BackdropConfig::default()
                },
            ),
        )
    };
    let door_key = door.form.to_string();
    // Without the rule: the door renders empty and is skipped.
    let off = run_with(false, 160.0);
    assert!(
        off.skipped
            .iter()
            .any(|s| s.reference == door_key && s.reason == SkipReason::EmptyRender)
    );
    assert!(off.backdrop.as_ref().unwrap().stats.door_twins.is_empty());
    // With it: the door is a sprite of the leaves (the smaller twin), the
    // leaves at the door are not painted again, the gatehouse is.
    let on = run_with(true, 160.0);
    let placed = on
        .placements
        .iter()
        .find(|p| p.reference == door_key)
        .expect("the door is placed");
    assert_eq!(placed.role, Role::Door);
    let art = &on.art[placed.art];
    assert!(art.pixels.iter().filter(|&&i| i != 0).count() > 200);
    let twins = &on.backdrop.as_ref().unwrap().stats.door_twins;
    assert_eq!(twins.len(), 1);
    assert_eq!(twins[0].outcome, crate::doors::DoorOutcome::Sprite);
    assert_eq!(
        twins[0].twin.as_deref(),
        Some(refs[1].form.to_string().as_str())
    );
    assert!(on.skipped.iter().any(|s| s.reason == SkipReason::DoorTwin));
    assert!(
        !on.skipped
            .iter()
            .any(|s| s.reference == refs[2].form.to_string())
    );
    // Leaves too large for one object: painted, the door left as it was.
    let wide = run_with(true, 2400.0);
    let twins = &wide.backdrop.as_ref().unwrap().stats.door_twins;
    assert_eq!(twins[0].outcome, crate::doors::DoorOutcome::Painted);
    assert!(
        !wide
            .skipped
            .iter()
            .any(|s| s.reason == SkipReason::DoorTwin)
    );
}

#[test]
fn a_cut_wall_is_drawn_solid_with_a_capped_top() {
    let ground = flat();
    let wall = reference(
        1,
        "STAT",
        "townwall.nif",
        "townwall",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    let walkers: BTreeSet<i32> = hexes_in_box([-900.0, 900.0], [-900.0, 900.0])
        .into_iter()
        .filter(|h| {
            let s = source_of(*h);
            s[1].abs() > 80.0
        })
        .collect();
    let run_with = |caps: bool| {
        painted_on(
            &[(
                "townwall",
                mesh(&nif::fixture::box_mesh([1200.0, 60.0, 500.0], WALL)),
            )],
            std::slice::from_ref(&wall),
            &ground,
            &config_with(
                walkers.clone(),
                BackdropConfig {
                    ceiling_cut_z: Some(150.0),
                    cut_caps: caps,
                    ..BackdropConfig::default()
                },
            ),
        )
        .backdrop
        .unwrap()
    };
    let plain = run_with(false);
    let capped = run_with(true);
    assert_eq!(plain.stats.capped_references, 0);
    assert_eq!(plain.stats.cap_pixels, 0);
    assert_eq!(capped.stats.capped_references, 1);
    assert!(capped.stats.cap_pixels > 50, "{}", capped.stats.cap_pixels);
    // Front faces only (the back faces of cut roofs lit white on real
    // data): the cut adds no inner face, and takes none away.
    assert!(
        capped.stats.upright_pixels >= plain.stats.upright_pixels,
        "{} vs {}",
        capped.stats.upright_pixels,
        plain.stats.upright_pixels
    );
    // The lip is lighter than the wall face under it.
    let lumas = lumas();
    let mut lifted = 0;
    let (w, h) = (capped.width as usize, capped.height as usize);
    for x in 0..w {
        let top = (0..h).find(|&y| capped.depth[y * w + x] > 0);
        if let Some(y) = top
            && y + 8 < h
            && capped.depth[(y + 8) * w + x] > 0
        {
            let a = lumas[capped.colour[y * w + x] as usize];
            let b = lumas[capped.colour[(y + 8) * w + x] as usize];
            lifted += usize::from(a > b);
        }
    }
    assert!(lifted > 20, "{lifted}");
}

#[test]
fn thin_and_rear_facing_sprites_rescue_empty_render_while_invisible_still_skips() {
    let ground = flat();
    let walkers = hexes_in_box([-900.0, 900.0], [-900.0, 900.0]);
    // 1. Sub-pixel thin utensil (0.8 units wide x 12 units long x 0.2 units thick).
    let thin_mesh = mesh(&nif::fixture::box_mesh([0.8, 12.0, 0.2], WALL));
    // 2. Single-sided open-backed vertical picture frame facing -Y in local space;
    //    rotated pi around Z so it faces +Y (away from the isometric camera).
    let frame_mesh = nif::StaticMesh {
        primitives: vec![nif::Primitive {
            positions: vec![
                [-12.0, 0.0, -12.0],
                [12.0, 0.0, -12.0],
                [12.0, 0.0, 12.0],
                [-12.0, 0.0, 12.0],
            ],
            normals: Some(vec![[0.0, -1.0, 0.0]; 4]),
            colors: Some(vec![[0.7, 0.5, 0.3, 1.0]; 4]),
            indices: vec![0, 1, 2, 0, 2, 3],
            ..nif::Primitive::default()
        }],
        ..nif::StaticMesh::default()
    };
    // 3. Fully alpha-zero mesh (opacity 0.0, Mask): still renders empty.
    let mut invisible_mesh = mesh(&nif::fixture::box_mesh([20.0, 20.0, 20.0], WALL));
    invisible_mesh.primitives[0].material.alpha = nif::AlphaMode::Mask { cutoff: 0.5 };
    invisible_mesh.primitives[0].material.opacity = 0.0;

    let thin_ref = reference(
        0x9001,
        "MISC",
        "meshes\\clutter\\thin.nif",
        "thin",
        &ground,
        [0.0, 0.0],
        0.0,
        0.4,
    );
    let frame_ref = reference(
        0x9002,
        "CONT",
        "meshes\\clutter\\frame.nif",
        "frame",
        &ground,
        [140.0, 0.0],
        60.0,
        std::f32::consts::PI,
    );
    let invis_ref = reference(
        0x9003,
        "MISC",
        "meshes\\clutter\\invis.nif",
        "invis",
        &ground,
        [-140.0, 0.0],
        0.0,
        0.0,
    );

    let refs = [thin_ref.clone(), frame_ref.clone(), invis_ref.clone()];
    let mut cfg = config_with(walkers, BackdropConfig::default());
    cfg.item_kinds.push("MISC".to_owned());
    let sliced = painted_on(
        &[
            ("thin", thin_mesh.clone()),
            ("frame", frame_mesh.clone()),
            ("invis", invisible_mesh.clone()),
        ],
        &refs,
        &ground,
        &cfg,
    );

    let thin_key = thin_ref.form.to_string();
    let frame_key = frame_ref.form.to_string();
    let invis_key = invis_ref.form.to_string();

    assert!(
        sliced.placements.iter().any(|p| p.reference == thin_key),
        "thin MISC prop must be rescued by single-subsample fallback"
    );
    assert!(
        sliced.placements.iter().any(|p| p.reference == frame_key),
        "rear-facing single-sided CONT must be rescued by two-sided fallback"
    );
    assert!(
        sliced
            .skipped
            .iter()
            .any(|s| s.reference == invis_key && s.reason == SkipReason::EmptyRender),
        "fully invisible mesh must still skip as EmptyRender"
    );

    // Target A (`backdrop: None`) keeps the default threshold so frozen reference builds do not change.
    let mut target_a_cfg = cfg.clone();
    target_a_cfg.backdrop = None;
    let target_a = painted_on(
        &[
            ("thin", thin_mesh),
            ("frame", frame_mesh),
            ("invis", invisible_mesh),
        ],
        &refs,
        &ground,
        &target_a_cfg,
    );
    assert!(
        target_a
            .skipped
            .iter()
            .any(|s| s.reference == frame_key && s.reason == SkipReason::EmptyRender),
        "Target A keeps original single-sided EmptyRender behavior for reference baselines"
    );
}

#[test]
fn target_b_interactive_scenery_drops_triangles_below_floor_band() {
    let ground = flat();
    let walkers = hexes_in_box([-900.0, 900.0], [-900.0, 900.0]);
    // A floor-mounted desk [0, +48] with a deep underground shaft [-140, -30].
    let mut top = mesh(&nif::fixture::box_mesh([60.0, 60.0, 48.0], WALL));
    let mut shaft = mesh(&nif::fixture::box_mesh([40.0, 40.0, 110.0], WALL));
    for p in &mut shaft.primitives[0].positions {
        p[2] -= 140.0;
    }
    top.primitives.extend(shaft.primitives);

    let desk_ref = reference(
        0x9010,
        "ACTI",
        "meshes\\dungeons\\desk.nif",
        "desk",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    let desk_key = desk_ref.form.to_string();
    let mut cfg = config_with(
        walkers,
        BackdropConfig {
            interactive: BTreeSet::from([desk_key.clone()]),
            ..BackdropConfig::default()
        },
    );
    cfg.interior = Some(crate::InteriorSlice::at(100.0));

    let sliced = painted_on(&[("desk", top)], &[desk_ref], &ground, &cfg);
    let placed = sliced
        .placements
        .iter()
        .find(|p| p.reference == desk_key)
        .expect("interactive desk placed on its floor");
    let art = &sliced.art[placed.art];
    // Without below-floor trimming, the 140-unit shaft adds ~45 pixels of height
    // below the floor; trimmed to [0, 48] the sprite stays compact (< 70 px tall).
    assert!(
        art.height < 70,
        "below-floor shaft must be trimmed from interactive scenery sprite; got height {}",
        art.height
    );
}

/// A flat horizontal helper quad (`PWAT`-like: no texture, no shader, no alpha).
fn flat_water_quad(half: f32) -> nif::StaticMesh {
    nif::StaticMesh {
        primitives: vec![nif::Primitive {
            positions: vec![
                [-half, -half, 0.0],
                [half, -half, 0.0],
                [half, half, 0.0],
                [-half, half, 0.0],
            ],
            normals: Some(vec![[0.0, 0.0, 1.0]; 4]),
            uvs: Some(vec![[0.0, 0.0]; 4]),
            colors: None,
            indices: vec![0, 1, 2, 0, 2, 3],
            material: nif::Material::default(),
            ..nif::Primitive::default()
        }],
        collision: None,
        skipped_blocks: std::collections::BTreeMap::new(),
    }
}

#[test]
fn target_b_pwat_paints_coloured_translucent_water_only_where_ground_is_below() {
    // Sloped ground: z = 90 on the west (x < 0), rising to z = 130 on the east.
    let ground = super::sampler(|x, _| if x < 0.0 { 90.0 } else { 130.0 });

    let mut pwat = reference(
        0x9100,
        "PWAT",
        "meshes\\water_placeable\\puddle.nif",
        "pwat",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    pwat.transform.position = [0.0, 0.0, 105.0];
    let look = foundry_render::WaterLook {
        shallow_rgb: [30, 80, 120],
        deep_rgb: [10, 40, 80],
        reflection_rgb: [40, 90, 130],
        opacity: 80,
        reflectivity: 0.4,
        fresnel: 0.02,
        fog_near: 0.0,
        fog_far: 30.0,
    };
    let mut water_types = std::collections::BTreeMap::new();
    water_types.insert(pwat.base.to_string(), look);

    let walkers = hexes_in_box([-900.0, 900.0], [-900.0, 900.0]);
    let cfg = config_with(
        walkers,
        BackdropConfig {
            water_types,
            ..BackdropConfig::default()
        },
    );
    let sliced = painted_on(
        &[("pwat", flat_water_quad(200.0))],
        &[pwat.clone()],
        &ground,
        &cfg,
    );
    assert!(sliced.placements.is_empty(), "PWAT places no map object");
    assert!(sliced.blocked_hexes.is_empty(), "PWAT blocks no hexes");
    assert!(
        !sliced.overlays.is_empty(),
        "exterior PWAT emits a translucent overlay"
    );

    // Every drawn overlay pixel must be coloured (not white) and translucent
    // (alpha < 255), and the east half (z_land = 130 > z_pwat = 105) must not
    // be painted at all.
    let mut drawn = 0usize;
    let mut transparent = 0usize;
    for o in &sliced.overlays {
        for px in o.rgba.as_chunks::<4>().0 {
            if px[3] == 0 {
                transparent += 1;
                continue;
            }
            drawn += 1;
            assert!(
                px[3] < 255,
                "water overlay must stay see-through, got alpha {}",
                px[3]
            );
            assert!(
                px[2] > px[0] && px[0] < 120,
                "water pixel must carry blue WATR tint, not white: {:?}",
                px
            );
        }
    }
    assert!(
        drawn > 50,
        "west basin below z_pwat must be painted, got {drawn}"
    );
    assert!(
        transparent > 0,
        "east ground above z_pwat must be clipped out"
    );

    // Target A (backdrop: None) stays unchanged (still draws its white fallback).
    let target_a = SlicerConfig {
        skip_helper_shapes: true,
        ..SlicerConfig::default()
    };
    let sliced_a = painted_on(
        &[("pwat", flat_water_quad(200.0))],
        &[pwat],
        &ground,
        &target_a,
    );
    let white_a = sliced_a
        .overlays
        .iter()
        .flat_map(|o| o.rgba.as_chunks::<4>().0)
        .any(|px| px[3] == 255 && px[0] > 200 && px[1] > 200 && px[2] > 200);
    assert!(white_a, "Target A must remain unchanged");
}

#[test]
fn target_b_indoor_pwat_tints_submerged_floor_at_depth_zero_and_keeps_actor_visible() {
    let ground = flat();
    let walkers = hexes_in_box([-900.0, 900.0], [-900.0, 900.0]);
    // Indoor floor slab at z = 100.
    let floor_mesh = mesh(&nif::fixture::box_mesh([500.0, 500.0, 4.0], WALL));
    let mut floor_ref = reference(
        0x9200,
        "STAT",
        "meshes\\dungeons\\floor.nif",
        "floor",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    floor_ref.transform.position = [0.0, 0.0, 96.0];
    // Waist-deep indoor PWAT at z = 180 (+80 above floor_z=100, below cut_z=250).
    let mut pwat = reference(
        0x9201,
        "PWAT",
        "meshes\\water_placeable\\sewer.nif",
        "pwat",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    pwat.transform.position = [0.0, 0.0, 180.0];
    let look = foundry_render::WaterLook {
        shallow_rgb: [15, 70, 20],
        deep_rgb: [10, 90, 25],
        reflection_rgb: [20, 60, 20],
        opacity: 60,
        reflectivity: 0.1,
        fresnel: 0.02,
        fog_near: 0.0,
        fog_far: 120.0,
    };
    let mut water_types = std::collections::BTreeMap::new();
    water_types.insert(pwat.base.to_string(), look);

    let mut cfg = config_with(
        walkers,
        BackdropConfig {
            water_types,
            ..BackdropConfig::default()
        },
    );
    let mut interior = crate::InteriorSlice::at(100.0);
    interior.cut_height = 150.0;
    cfg.interior = Some(interior);

    let sliced = painted_on(
        &[("floor", floor_mesh), ("pwat", flat_water_quad(180.0))],
        &[floor_ref, pwat],
        &ground,
        &cfg,
    );
    assert!(
        sliced.blocked_hexes.is_empty(),
        "indoor PWAT blocks no hexes"
    );
    let b = sliced.backdrop.as_ref().expect("backdrop painted");
    assert!(b.wall_hexes.is_empty(), "indoor PWAT adds no wall hexes");
    // Every painted pixel over the flooded floor must remain at depth 0 so a
    // person standing in the water stays visible (never upright depth B + 1).
    let painted_px = b.colour.iter().filter(|&&c| c != 0).count();
    let upright_px = b
        .colour
        .iter()
        .zip(&b.depth)
        .filter(|&(&c, &d)| c != 0 && d != 0)
        .count();
    assert!(painted_px > 100);
    assert_eq!(
        upright_px, 0,
        "waist-deep indoor PWAT must stay at depth 0, not upright"
    );
}

#[test]
fn target_b_indoor_cell_water_ignores_levels_under_floor_or_above_cut_and_keeps_void_empty() {
    let ground = flat();
    let walkers = hexes_in_box([-900.0, 900.0], [-900.0, 900.0]);
    // An interior room piece tall enough to classify as `Class::Sliced`:
    // floor slab at local z = 0..4 plus a low side wall at local z = 0..100
    // so Target B paints its floor into `BackdropStatics` (floor layer).
    let mut room_mesh = mesh(&nif::fixture::box_mesh([300.0, 300.0, 4.0], WALL));
    let mut wall_side = mesh(&nif::fixture::box_mesh([20.0, 300.0, 100.0], WALL));
    for p in &mut wall_side.primitives[0].positions {
        p[0] -= 140.0;
    }
    room_mesh.primitives.extend(wall_side.primitives);
    let mut room_ref = reference(
        0x9300,
        "STAT",
        "meshes\\dungeons\\room.nif",
        "room",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    );
    room_ref.transform.position = [0.0, 0.0, 100.0];
    let look = foundry_render::WaterLook {
        shallow_rgb: [20, 80, 120],
        deep_rgb: [10, 50, 110],
        reflection_rgb: [40, 100, 140],
        opacity: 50,
        reflectivity: 0.2,
        fresnel: 0.02,
        fog_near: 0.0,
        fog_far: 80.0,
    };

    let run_with = |height: Option<f32>| {
        let mut cfg = config_with(
            walkers.clone(),
            BackdropConfig {
                cell_water: height.map(|h| {
                    foundry_render::CellWaterMap::Interior(foundry_render::CellWater {
                        height: h,
                        look,
                    })
                }),
                ..BackdropConfig::default()
            },
        );
        let mut interior = crate::InteriorSlice::at(100.0);
        interior.cut_height = 150.0;
        cfg.interior = Some(interior);
        painted_on(
            &[("room", room_mesh.clone())],
            &[room_ref.clone()],
            &ground,
            &cfg,
        )
    };

    let dry = run_with(None);
    let under_floor = run_with(Some(90.0));
    let above_cut = run_with(Some(400.0));
    let flooded = run_with(Some(140.0));

    let b_dry = dry.backdrop.as_ref().unwrap();
    let b_under = under_floor.backdrop.as_ref().unwrap();
    let b_above = above_cut.backdrop.as_ref().unwrap();
    let b_flooded = flooded.backdrop.as_ref().unwrap();

    assert!(
        b_dry.colour.iter().any(|&c| c != 0),
        "room floor must be painted in BackdropStatics"
    );
    assert_eq!(
        b_under.colour, b_dry.colour,
        "indoor cell water below the floor must paint nothing"
    );
    assert_eq!(
        b_above.colour, b_dry.colour,
        "indoor cell water above the ceiling cut must paint nothing"
    );
    assert_eq!(
        (b_flooded.width, b_flooded.height),
        (b_dry.width, b_dry.height),
        "indoor cell water must never paint empty void outside the floor"
    );
    let floor_diff = b_flooded
        .colour
        .iter()
        .zip(&b_dry.colour)
        .zip(&b_flooded.depth)
        .filter(|&((a, b), &d)| d == 0 && a != b)
        .count();
    assert!(
        floor_diff > 100,
        "flooded indoor floor (depth 0) must be tinted by cell water, got {floor_diff}"
    );
    assert_eq!(
        b_flooded.depth, b_dry.depth,
        "cell water must not change pixel depths so actors standing in it stay visible"
    );
}
