//! Target B's flattened floorplates, authoritative floorplate and
//! structural filter, through the painting pass: a ramp between two
//! levels, a table on a plaza, a deck on stilts.

use std::collections::BTreeSet;

use foundry_render::{FloorReference, FloorReferenceOptions};
use nif::{Material, Primitive};

use super::*;
use crate::hex::{self, Plane};
use crate::{BackdropConfig, BackdropStatics, FloorMode, Floorplate, SkipReason, StructureFilter};

fn plane() -> Plane {
    let w = window();
    Plane::new(&projection(), w.x_west, w.y_north).unwrap()
}

/// The hexes whose centre lies within `[x0, x1] x [y0, y1]` (source units).
fn hexes_in_box(x: [f32; 2], y: [f32; 2]) -> BTreeSet<i32> {
    let plane = plane();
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
    let plane = plane();
    plane.source_of_tile(plane.hex_tile(hex).unwrap())
}

/// `(colour, depth)` of the backdrop at screen `(x, y)`.
fn at(b: &BackdropStatics, x: i64, y: i64) -> Option<(u8, u16)> {
    let (i, j) = (x - i64::from(b.origin[0]), y - i64::from(b.origin[1]));
    if i < 0 || j < 0 || i >= i64::from(b.width) || j >= i64::from(b.height) {
        return None;
    }
    let k = (j * i64::from(b.width) + i) as usize;
    Some((b.colour[k], b.depth[k]))
}

/// The ramp's profile: flat at 0 west of x = -350, rising 0.45 per unit to
/// 315 at x = 350, flat east of it.
fn profile(x: f32) -> f32 {
    (0.45 * (x + 350.0)).clamp(0.0, 315.0)
}

/// A walkable strip 560 wide from x = -1050 to 1050 along `profile`, as
/// one textured mesh (heights above its origin).
fn ramp_mesh() -> StaticMesh {
    let xs = [-1050.0f32, -700.0, -350.0, 0.0, 350.0, 700.0, 1050.0];
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for x in xs {
        for y in [-280.0f32, 280.0] {
            positions.push([x, y, profile(x)]);
            uvs.push([x / 280.0, y / 280.0]);
        }
    }
    let mut indices = Vec::new();
    for k in 0..xs.len() as u32 - 1 {
        let (a, b, c, d) = (2 * k, 2 * k + 1, 2 * k + 2, 2 * k + 3);
        indices.extend_from_slice(&[a, c, d, a, d, b]);
    }
    StaticMesh {
        primitives: vec![Primitive {
            name: "ramp".into(),
            positions,
            normals: None,
            uvs: Some(uvs),
            colors: None,
            indices,
            material: Material {
                textures: vec![ROOF.to_string()],
                ..Material::default()
            },
            skinned: false,
            skin: None,
        }],
        collision: None,
        skipped_blocks: Default::default(),
    }
}

/// The walkable surface of the ramp scene in source space (terrain at 100).
fn ramp_reference() -> FloorReference {
    let p = |x: f32, y: f32| [x, y, 100.0 + profile(x)];
    let mut t = Vec::new();
    let xs = [-1500.0f32, -350.0, 350.0, 1500.0];
    for k in 0..3 {
        let (x0, x1) = (xs[k], xs[k + 1]);
        t.push([p(x0, -600.0), p(x1, -600.0), p(x1, 600.0)]);
        t.push([p(x0, -600.0), p(x1, 600.0), p(x0, 600.0)]);
    }
    FloorReference::from_triangles(
        &t,
        &FloorReferenceOptions {
            cell_size: 50.0,
            fallback: Some(100.0),
            ..FloorReferenceOptions::default()
        },
    )
}

fn ramp_run(mode: FloorMode) -> BackdropStatics {
    let ground = flat();
    let refs = vec![reference(
        1,
        "STAT",
        "ramp.nif",
        "ramp",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    )];
    let assets = TestAssets::standard().with("ramp", ramp_mesh());
    let config = SlicerConfig {
        landmark_walkers: Some(hexes_in_box([-1000.0, 1000.0], [-240.0, 240.0])),
        backdrop: Some(BackdropConfig {
            fade: false,
            floor_mode: mode,
            ..BackdropConfig::default()
        }),
        ..SlicerConfig::default()
    };
    run(&assets, &refs, &ground, &big_budget(), &config)
        .expect("backdrop run")
        .backdrop
        .unwrap()
}

/// The share of the walkable hexes over the ramp's footprint whose centre
/// pixel is painted floor (depth 0), among those east of `x`.
fn floor_over_hexes(b: &BackdropStatics, east_of: f64) -> f64 {
    let hexes: Vec<i32> = hexes_in_box([-1000.0, 1000.0], [-240.0, 240.0])
        .into_iter()
        .filter(|&h| source_of(h)[0] > east_of)
        .collect();
    let floor = hexes
        .iter()
        .filter(|&&h| {
            let c = hex::center(h).unwrap();
            at(b, c[0], c[1]).is_some_and(|(colour, depth)| colour != 0 && depth == 0)
        })
        .count();
    floor as f64 / hexes.len() as f64
}

#[test]
fn a_ramp_between_two_levels_paints_exactly_over_its_hexes_when_flattened() {
    let built = ramp_run(FloorMode::AsBuilt);
    let flat = ramp_run(FloorMode::NavmeshFlat(ramp_reference()));
    assert!(flat.stats.flattened_references == 1, "{:?}", flat.stats);
    // As built, the ramp rises above the floor band: the upper level and
    // the ramp are upright paint, sheared up the screen off their hexes.
    assert!(
        floor_over_hexes(&built, 400.0) < 0.2,
        "{}",
        floor_over_hexes(&built, 400.0)
    );
    // Flattened, every walkable hex of the strip, low level, ramp and high
    // level alike, has floor under its centre.
    for east_of in [-1100.0, -350.0, 400.0] {
        let share = floor_over_hexes(&flat, east_of);
        assert!(share > 0.98, "east of {east_of}: {share}");
    }
    // And the painted floor ends where the strip ends: a hex just north of
    // it has nothing painted at its centre (no floor sheared off it).
    for h in hexes_in_box([-900.0, 900.0], [330.0, 420.0]) {
        let c = hex::center(h).unwrap();
        assert!(
            at(&flat, c[0], c[1]).is_none_or(|(colour, _)| colour == 0),
            "{h} at {:?}",
            source_of(h)
        );
    }
}

/// The most common colour over the hex centres of the strip within
/// `x0..x1`.
fn mode_colour(b: &BackdropStatics, x0: f64, x1: f64) -> u8 {
    let mut counts = [0usize; 256];
    for h in hexes_in_box([-1000.0, 1000.0], [-200.0, 200.0]) {
        let s = source_of(h);
        if s[0] < x0 || s[0] > x1 {
            continue;
        }
        let c = hex::center(h).unwrap();
        for dy in -2..=2 {
            for dx in -4..=4 {
                if let Some((colour, 0)) = at(b, c[0] + dx, c[1] + dy)
                    && colour != 0
                {
                    counts[colour as usize] += 1;
                }
            }
        }
    }
    (0..256)
        .max_by_key(|&k| (counts[k], std::cmp::Reverse(k)))
        .unwrap() as u8
}

#[test]
fn the_flattened_ramp_keeps_the_shading_of_its_slope() {
    let flat = ramp_run(FloorMode::NavmeshFlat(ramp_reference()));
    let slope = mode_colour(&flat, -250.0, 250.0);
    let level = mode_colour(&flat, -950.0, -450.0);
    let high = mode_colour(&flat, 450.0, 950.0);
    // Both levels face up and look alike; the slope, flat on the plane
    // now, is still lit as the slope it is.
    assert_eq!(level, high);
    assert_ne!(slope, level, "the ramp lost its normal");
}

/// A plaza slab 45 high with walkable hexes inside it, flattened against a
/// floor reference on its top, or (`step`) 200 units higher on the east
/// half (whose slab then lies sunk under the plane, as a lower deck's
/// fragment would).
fn plaza_scene(plate: Option<Floorplate>, step: bool) -> BackdropStatics {
    let ground = flat();
    let refs = vec![reference(
        1,
        "STAT",
        "slab.nif",
        "slab",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    )];
    let assets = TestAssets::standard().with(
        "slab",
        mesh(&nif::fixture::box_mesh([2400.0, 2400.0, 45.0], ROOF)),
    );
    let walkable = hexes_in_box([-800.0, 800.0], [-800.0, 800.0]);
    let east = if step { 345.0 } else { 145.0 };
    let p = |x: f32, y: f32, z: f32| [x, y, z];
    let tris = vec![
        [
            p(-1500.0, -1500.0, 145.0),
            p(0.0, -1500.0, 145.0),
            p(0.0, 1500.0, 145.0),
        ],
        [
            p(-1500.0, -1500.0, 145.0),
            p(0.0, 1500.0, 145.0),
            p(-1500.0, 1500.0, 145.0),
        ],
        [
            p(200.0, -1500.0, east),
            p(1500.0, -1500.0, east),
            p(1500.0, 1500.0, east),
        ],
        [
            p(200.0, -1500.0, east),
            p(1500.0, 1500.0, east),
            p(200.0, 1500.0, east),
        ],
    ];
    let floor_mode = FloorMode::NavmeshFlat(FloorReference::from_triangles(
        &tris,
        &FloorReferenceOptions::default(),
    ));
    let config = SlicerConfig {
        landmark_walkers: Some(walkable),
        backdrop: Some(BackdropConfig {
            fade: false,
            floorplate: plate,
            floor_mode,
            ..BackdropConfig::default()
        }),
        ..SlicerConfig::default()
    };
    run(&assets, &refs, &ground, &big_budget(), &config)
        .expect("backdrop run")
        .backdrop
        .unwrap()
}

#[test]
fn the_floorplate_draws_kerbs_and_drops_paint_sunk_under_it() {
    let walkable: Vec<i32> = hexes_in_box([-800.0, 800.0], [-800.0, 800.0])
        .into_iter()
        .collect();
    let set: BTreeSet<i32> = walkable.iter().copied().collect();
    let edge: Vec<i32> = walkable
        .iter()
        .copied()
        .filter(|&h| {
            hex::neighbours(h)
                .into_iter()
                .flatten()
                .any(|n| !set.contains(&n))
        })
        .collect();
    let plate = Floorplate {
        walkable_hexes: walkable.clone(),
        ..Floorplate::default()
    };
    let plain = plaza_scene(None, false);
    let plated = plaza_scene(Some(plate.clone()), false);
    assert!(plated.stats.kerb_pixels > 0, "{:?}", plated.stats);
    assert_eq!(plated.stats.sunk_pixels, 0);
    // Deep inside the plate nothing changes.
    for h in hexes_in_box([-500.0, -300.0], [300.0, 500.0]) {
        let c = hex::center(h).unwrap();
        assert_eq!(at(&plain, c[0], c[1]), at(&plated, c[0], c[1]));
    }
    // Every edge hex has changed floor pixels around it: the kerb runs
    // along the whole boundary.
    let changed = |h: i32| {
        let c = hex::center(h).unwrap();
        let mut n = 0;
        for dy in -12..=12 {
            for dx in -24..=24 {
                let (a, b) = (
                    at(&plain, c[0] + dx, c[1] + dy),
                    at(&plated, c[0] + dx, c[1] + dy),
                );
                n += usize::from(a != b);
            }
        }
        n
    };
    let quiet: Vec<i32> = edge.iter().copied().filter(|&h| changed(h) == 0).collect();
    assert!(quiet.is_empty(), "{quiet:?}");
    // Flattened against a floor 200 above the slab's east half, that half
    // sinks under the plane: without the plate it is still depth-0 floor
    // (shifted down the screen over other hexes); with it, it is dropped.
    let sunk = plaza_scene(None, true);
    let sunk_plated = plaza_scene(Some(plate), true);
    assert!(sunk_plated.stats.sunk_pixels > 0, "{:?}", sunk_plated.stats);
    assert!(
        sunk_plated.stats.floor_pixels + sunk_plated.stats.sunk_pixels / 2
            < sunk.stats.floor_pixels + sunk.stats.below_plane_pixels + 1
    );
    // A sunk point shows up along the view direction, (2, -3) squares per
    // storey down: these hexes show slab points that are walkable too.
    for h in hexes_in_box([300.0, 450.0], [-300.0, 0.0]) {
        let c = hex::center(h).unwrap();
        assert!(
            at(&sunk_plated, c[0], c[1]).is_none_or(|p| p.0 == 0),
            "nothing sunk paints the walkable hex {h} at {:?}: {:?}",
            source_of(h),
            at(&sunk_plated, c[0], c[1])
        );
    }
}

/// A deck on stilts over the plaza beside a wall: the deck and its stilts
/// leave the painting; a stilt standing in a navmesh hole keeps its hex
/// blocked and a stump.
#[test]
fn the_structural_filter_takes_out_the_deck_and_its_stilts() {
    let ground = flat();
    let mut refs = vec![
        reference(
            1,
            "STAT",
            "deck.nif",
            "deck",
            &ground,
            [0.0, 0.0],
            480.0,
            0.0,
        ),
        reference(
            2,
            "STAT",
            "wall.nif",
            "wall",
            &ground,
            [900.0, 0.0],
            0.0,
            0.0,
        ),
    ];
    let corners = [
        (-370.0, -370.0),
        (370.0, -370.0),
        (-370.0, 370.0),
        (370.0, 370.0),
    ];
    for (k, (x, y)) in corners.into_iter().enumerate() {
        refs.push(reference(
            10 + k as u32,
            "STAT",
            "stilt.nif",
            "stilt",
            &ground,
            [x, y],
            0.0,
            0.0,
        ));
    }
    let assets = TestAssets::standard()
        .with(
            "deck",
            mesh(&nif::fixture::box_mesh([800.0, 800.0, 40.0], ROOF)),
        )
        .with(
            "wall",
            mesh(&nif::fixture::box_mesh([400.0, 40.0, 300.0], WALL)),
        )
        .with(
            "stilt",
            mesh(&nif::fixture::box_mesh([30.0, 30.0, 480.0], WALL)),
        );
    let mut walkable = hexes_in_box([-1200.0, 1200.0], [-1200.0, 1200.0]);
    let wall_hexes_box = hexes_in_box([680.0, 1120.0], [-60.0, 60.0]);
    walkable.retain(|h| !wall_hexes_box.contains(h));
    // The navmesh has a hole where the first stilt stands.
    let hole: BTreeSet<i32> = {
        let (plane, projection) = (plane(), projection());
        let st = plane.tile_of_source([-370.0, -370.0]);
        let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
        [hex::pick([f64::from(g[0]), f64::from(g[1])]).unwrap()].into()
    };
    walkable.retain(|h| !hole.contains(h));
    let run_with = |structure: Option<StructureFilter>| {
        let config = SlicerConfig {
            landmark_walkers: Some(walkable.clone()),
            backdrop: Some(BackdropConfig {
                fade: false,
                structure,
                ..BackdropConfig::default()
            }),
            ..SlicerConfig::default()
        };
        run(&assets, &refs, &ground, &big_budget(), &config).expect("backdrop run")
    };
    let plain = run_with(None);
    let filtered = run_with(Some(StructureFilter::default()));
    let b = filtered.backdrop.as_ref().unwrap();
    let stats = b.stats.structure.as_ref().expect("structure stats");
    assert_eq!(stats.overhead_references, 1, "{stats:?}");
    assert_eq!(stats.support_references, 4, "{stats:?}");
    assert_eq!(stats.kept_references, 1, "{stats:?}");
    assert_eq!((stats.stumps, stats.obstacle_hexes), (1, 1), "{stats:?}");
    let reasons: Vec<&SkipReason> = filtered.skipped.iter().map(|s| &s.reason).collect();
    assert_eq!(
        reasons
            .iter()
            .filter(|r| ***r == SkipReason::Overhead)
            .count(),
        1
    );
    assert_eq!(
        reasons
            .iter()
            .filter(|r| ***r == SkipReason::Support)
            .count(),
        3
    );
    // Wall hexes: the wall's stay; the stilts' are gone but for the one in
    // the hole.
    let walls: BTreeSet<i32> = b.wall_hexes.iter().copied().collect();
    let plain_walls: BTreeSet<i32> = plain
        .backdrop
        .as_ref()
        .unwrap()
        .wall_hexes
        .iter()
        .copied()
        .collect();
    assert!(wall_hexes_box.iter().any(|h| walls.contains(h)));
    let stilt_hexes: Vec<i32> = plain_walls
        .iter()
        .copied()
        .filter(|&h| source_of(h)[0] < 500.0)
        .collect();
    assert!(stilt_hexes.len() >= 4, "{stilt_hexes:?}");
    let left: Vec<i32> = walls
        .iter()
        .copied()
        .filter(|&h| source_of(h)[0] < 500.0)
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(hole.contains(&left[0]));
    // The plaza under the deck is open to view: far fewer upright pixels,
    // and the stump is painted on its hex.
    assert!(b.stats.upright_pixels * 2 < plain.backdrop.as_ref().unwrap().stats.upright_pixels);
    let c = hex::center(left[0]).unwrap();
    let stump = (-30..=8).any(|dy| {
        (-24..=24).any(|dx| at(b, c[0] + dx, c[1] + dy).is_some_and(|p| p.0 != 0 && p.1 >= 1))
    });
    assert!(stump, "a stump on the hole hex");
}

/// A shelf with a shadow skirt: a near-black, alpha-blended, untextured
/// quad fading out around its foot.
fn shelf_with_skirt() -> StaticMesh {
    let mut shelf = mesh(&nif::fixture::box_mesh([300.0, 80.0, 180.0], WALL));
    let (hx, hy) = (210.0f32, 120.0f32);
    shelf.primitives.push(Primitive {
        name: "skirt".into(),
        positions: vec![
            [-hx, -hy, 1.0],
            [hx, -hy, 1.0],
            [hx, hy, 1.0],
            [-hx, hy, 1.0],
        ],
        normals: None,
        uvs: None,
        colors: Some(vec![
            [0.02, 0.02, 0.02, 0.8],
            [0.02, 0.02, 0.02, 0.0],
            [0.02, 0.02, 0.02, 0.8],
            [0.02, 0.02, 0.02, 0.0],
        ]),
        indices: vec![0, 1, 2, 0, 2, 3],
        // Blending on, source alpha over inverse source alpha: an alpha
        // property, so not a bare shape.
        material: Material {
            alpha: nif::AlphaMode::Blend,
            alpha_flags: Some(0x00ed),
            ..Material::default()
        },
        skinned: false,
        skin: None,
    });
    shelf
}

#[test]
fn shadow_skirts_are_left_out_not_painted_black() {
    let ground = flat();
    let refs = vec![reference(
        1,
        "STAT",
        "shelf.nif",
        "shelf",
        &ground,
        [0.0, 0.0],
        0.0,
        0.0,
    )];
    let assets = TestAssets::standard().with("shelf", shelf_with_skirt());
    let run_with = |drop: bool| {
        let config = SlicerConfig {
            landmark_walkers: Some(hexes_in_box([-800.0, 800.0], [-800.0, 800.0])),
            backdrop: Some(BackdropConfig {
                fade: false,
                under_floor: true,
                drop_shadow_skirts: drop,
                ..BackdropConfig::default()
            }),
            ..SlicerConfig::default()
        };
        run(&assets, &refs, &ground, &big_budget(), &config)
            .expect("backdrop run")
            .backdrop
            .unwrap()
    };
    let kept = run_with(false);
    let dropped = run_with(true);
    assert_eq!(
        (kept.stats.shadow_skirts, kept.stats.shadow_skirt_references),
        (0, 0)
    );
    assert_eq!(
        (
            dropped.stats.shadow_skirts,
            dropped.stats.shadow_skirt_references
        ),
        (1, 1)
    );
    // Drawn, the skirt is opaque floor paint around the shelf (in the
    // floor-only plane too); left out, nothing of it is painted.
    assert!(kept.stats.floor_pixels > 0, "{:?}", kept.stats);
    assert_eq!(dropped.stats.floor_pixels, 0, "{:?}", dropped.stats);
    let under = |b: &BackdropStatics| {
        b.under_floor
            .as_ref()
            .map_or(0, |u| u.colour.iter().filter(|&&c| c != 0).count())
    };
    assert!(under(&kept) > 0);
    assert_eq!(under(&dropped), 0);
    // The shelf itself is painted either way (more of its foot without
    // the skirt over it).
    assert!(dropped.stats.upright_pixels >= kept.stats.upright_pixels);
}

#[test]
fn the_shadow_skirt_rule_needs_blending_darkness_and_no_texture() {
    let skirt = shelf_with_skirt().primitives.pop().unwrap();
    let textures = TestAssets::standard();
    let source = crate::render::Assets::textures(&textures);
    assert!(crate::is_shadow_skirt(&skirt, source));
    let mut opaque = skirt.clone();
    opaque.material.alpha = nif::AlphaMode::Opaque;
    opaque.material.alpha_flags = None;
    assert!(!crate::is_shadow_skirt(&opaque, source));
    let mut bright = skirt.clone();
    bright.colors.as_mut().unwrap()[0] = [0.5, 0.5, 0.5, 1.0];
    assert!(!crate::is_shadow_skirt(&bright, source));
    let mut textured = skirt.clone();
    textured.material.textures = vec![WALL.to_string()];
    assert!(!crate::is_shadow_skirt(&textured, source));
    let mut uncoloured = skirt;
    uncoloured.colors = None;
    assert!(!crate::is_shadow_skirt(&uncoloured, source));
}

#[test]
fn nothing_paints_below_the_flattened_plane_even_off_the_floorplate() {
    // Without a floorplate the east slab, 300 units under the floor
    // reference there, hung down the screen over the ground: dropped now.
    let flat = plaza_scene(None, false);
    let sunk = plaza_scene(None, true);
    assert_eq!(flat.stats.below_plane_pixels, 0, "{:?}", flat.stats);
    assert!(sunk.stats.below_plane_pixels > 0, "{:?}", sunk.stats);
    assert!(
        sunk.stats.floor_pixels + sunk.stats.upright_pixels
            < flat.stats.floor_pixels + flat.stats.upright_pixels,
        "{:?} against {:?}",
        sunk.stats,
        flat.stats
    );
}
