//! Synthetic town maps: boxes on a flat land.

use super::*;
use foundry_render::NoTextures;
use nif::Primitive;

fn cuboid(lo: [f32; 3], hi: [f32; 3], rgb: [f32; 3]) -> StaticMesh {
    let c = |i: usize| {
        [
            if i & 1 == 0 { lo[0] } else { hi[0] },
            if i & 2 == 0 { lo[1] } else { hi[1] },
            if i & 4 == 0 { lo[2] } else { hi[2] },
        ]
    };
    StaticMesh {
        primitives: vec![Primitive {
            name: "box".into(),
            positions: (0..8).map(c).collect(),
            colors: Some(vec![[rgb[0], rgb[1], rgb[2], 1.0]; 8]),
            indices: vec![
                0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2,
                4, 6, 1, 3, 5, 3, 7, 5,
            ],
            ..Primitive::default()
        }],
        ..StaticMesh::default()
    }
}

fn land(size: f32) -> LandRaster {
    let n = 9;
    let cell = size / (n - 1) as f32;
    LandRaster {
        origin: [-size / 2.0, -size / 2.0],
        cell,
        columns: n,
        rows: n,
        heights: vec![0.0; n * n],
        rgb: (0..n * n)
            .map(|i| {
                if (i / n + i % n) % 2 == 0 {
                    [150, 130, 100]
                } else {
                    [140, 122, 96]
                }
            })
            .collect(),
    }
}

fn palette() -> PaletteMap {
    crate::tests::palette_map()
}

struct Town {
    meshes: Vec<StaticMesh>,
    land: LandRaster,
}

impl Town {
    /// A plaza 2000 units across with a tall tower and a low shed.
    fn standard() -> Town {
        Town {
            meshes: vec![
                cuboid(
                    [-500.0, -200.0, 0.0],
                    [-200.0, 100.0, 600.0],
                    [0.6, 0.5, 0.4],
                ),
                cuboid([200.0, 100.0, 0.0], [500.0, 300.0, 150.0], [0.4, 0.5, 0.6]),
            ],
            land: land(2000.0),
        }
    }

    fn pieces(&self) -> Vec<TownPiece<'_>> {
        self.meshes
            .iter()
            .enumerate()
            .map(|(i, mesh)| TownPiece {
                mesh,
                transform: Instance::IDENTITY,
                structure: i as u32,
                two_sided: true,
                alpha_cutoff: None,
            })
            .collect()
    }

    fn render(
        &self,
        region: &[[f32; 2]],
        entrances: &[TownEntrance],
        options: &TownMapOptions,
    ) -> TownMap {
        let pieces = self.pieces();
        render_town_map(
            &TownMapInput {
                pieces: &pieces,
                land: Some(&self.land),
                region,
                entrances,
                textures: &NoTextures,
            },
            &palette(),
            options,
        )
        .expect("town map")
    }
}

fn small() -> TownMapOptions {
    TownMapOptions {
        width: 150,
        height: 140,
        supersample: 2,
        ..TownMapOptions::default()
    }
}

const SQUARE: [[f32; 2]; 4] = [
    [-700.0, -700.0],
    [700.0, -700.0],
    [700.0, 700.0],
    [-700.0, 700.0],
];

#[test]
fn the_picture_is_static_palette_only_and_deterministic() {
    let town = Town::standard();
    let a = town.render(&SQUARE, &[], &small());
    let b = town.render(&SQUARE, &[], &small());
    assert_eq!(a, b);
    assert_eq!(a.indexed.len(), 150 * 140);
    assert!(
        a.indexed
            .iter()
            .all(|&i| (1..=LAST_STATIC_INDEX).contains(&i))
    );
    assert!(a.stats.covered_pixels > 0 && a.stats.structure_pixels > 0);
    assert!(a.stats.silhouette_pixels > 0);
    // The tower casts a shadow on the plaza.
    assert!(a.stats.shadowed_share > 0.01, "{}", a.stats.shadowed_share);
}

#[test]
fn projected_points_land_on_their_own_structure() {
    let town = Town::standard();
    let map = town.render(
        &SQUARE,
        &[TownEntrance {
            anchor: [-350.0, -50.0, 600.0],
            outline: EntranceOutline::Structures(vec![0]),
        }],
        &small(),
    );
    let t = &map.transform;
    // The centre of each roof projects inside that structure's mask.
    let outline = &map.outlines[0];
    let p = t.project([-350.0, -50.0, 600.0]);
    let (x, y) = (p[0] as usize, p[1] as usize);
    let at = y * map.width as usize + x;
    assert_eq!(
        outline.mask[at], 0,
        "the roof centre is inside, off the ring"
    );
    // Walking out from the roof centre crosses the light ring, then the
    // dark ring, then nothing.
    let row = &outline.mask[y * map.width as usize..(y + 1) * map.width as usize];
    let first = (0..x)
        .rev()
        .find(|&i| row[i] != 0)
        .expect("ring on the left");
    assert_eq!(row[first], 1);
    assert_eq!(row[first - 1], 2);
    assert!(outline.structure_pixels > 50 && outline.outer_pixels > 0);
    // The marker of a lone entrance is not moved.
    assert_eq!(map.markers[0].true_px, p);
    assert_eq!(map.markers[0].placed_px, p);
}

#[test]
fn a_long_region_across_the_view_turns_a_quarter() {
    let town = Town::standard();
    let options = TownMapOptions {
        world_yaw_deg: 0.0,
        ..small()
    };
    // Long across the gameplay view (along its screen's right): framed as
    // the gameplay looks, a wide flat band; turned, it runs up the picture
    // and the pitch's foreshortening lets it fill more.
    let (s, c) = GAMEPLAY_UP_AZIMUTH_DEG.to_radians().sin_cos();
    let (along, across) = ([s as f32, c as f32], [c as f32, -s as f32]);
    let corner = |a: f32, b: f32| [a * along[0] + b * across[0], a * along[1] + b * across[1]];
    let long = [
        corner(-150.0, -900.0),
        corner(150.0, -900.0),
        corner(150.0, 900.0),
        corner(-150.0, 900.0),
    ];
    let map = town.render(&long, &[], &options);
    assert_eq!(map.transform.quarter_turn, 1);
    assert!(map.stats.scale_by_turn[1] > map.stats.scale_by_turn[0] * QUARTER_TURN_GAIN);
    // A square region keeps the gameplay orientation.
    let square = town.render(&SQUARE, &[], &options);
    assert_eq!(square.transform.quarter_turn, 0);
    assert!((square.transform.azimuth_deg - GAMEPLAY_UP_AZIMUTH_DEG).abs() < 1e-9);
    // The world's turn moves the camera with it.
    let turned = town.render(
        &SQUARE,
        &[],
        &TownMapOptions {
            world_yaw_deg: 90.0,
            ..small()
        },
    );
    assert!(
        (turned.transform.azimuth_deg - (GAMEPLAY_UP_AZIMUTH_DEG - 90.0).rem_euclid(360.0)).abs()
            < 1e-9
    );
}

#[test]
fn the_crop_fills_the_window() {
    let town = Town::standard();
    let options = small();
    let map = town.render(&SQUARE, &[], &options);
    let t = &map.transform;
    // Every region corner and roof corner inside the region is within the
    // window, and some reach the margin.
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in SQUARE {
        let q = t.project([p[0], p[1], 0.0]);
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    let m = options.margin_px as f32;
    assert!(lo[0] >= m - 1.0 && lo[1] >= m - 1.0, "{lo:?}");
    assert!(
        hi[0] <= 150.0 - m + 1.0 && hi[1] <= 140.0 - m + 1.0,
        "{hi:?}"
    );
    let filled =
        (hi[0] - lo[0]) / (150.0 - 2.0 * m) >= 0.97 || (hi[1] - lo[1]) / (140.0 - 2.0 * m) >= 0.97;
    assert!(filled, "{lo:?} {hi:?}");
}

#[test]
fn a_footprint_outline_goes_round_the_shed() {
    let town = Town::standard();
    let map = town.render(
        &SQUARE,
        &[TownEntrance {
            anchor: [350.0, 200.0, 150.0],
            outline: EntranceOutline::Footprint(vec![
                [180.0, 80.0],
                [520.0, 80.0],
                [520.0, 320.0],
                [180.0, 320.0],
            ]),
        }],
        &small(),
    );
    let o = &map.outlines[0];
    assert!(o.structure_pixels > 20 && o.inner_pixels > 0 && o.outer_pixels > 0);
    let p = map.transform.project([350.0, 200.0, 150.0]);
    let at = p[1] as usize * map.width as usize + p[0] as usize;
    assert_eq!(o.mask[at], 0);
}

#[test]
fn markers_part_by_the_smallest_move_and_stay_inside() {
    let (placed, overlaps) = place_markers(
        &[[100.0, 100.0], [104.0, 100.0], [300.0, 300.0], [2.0, 50.0]],
        450,
        442,
        18.0,
        14.0,
        8.0,
    );
    assert_eq!(overlaps, 0);
    let d = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
    assert!(d(placed[0].placed_px, placed[1].placed_px) >= 18.0 - 1e-3);
    // Symmetric: each moves about half of the missing 14 pixels.
    assert!((placed[0].shift_px - 7.0).abs() < 0.5 && (placed[1].shift_px - 7.0).abs() < 0.5);
    // Far away: untouched.
    assert_eq!(placed[2].placed_px, [300.0, 300.0]);
    assert_eq!(placed[2].shift_px, 0.0);
    // Outside the inset: pulled in.
    assert!(placed[3].pulled_inside);
    assert_eq!(placed[3].placed_px, [8.0, 50.0]);
    // Two coincident anchors with no room to move report the overlap.
    let (_, left) = place_markers(&[[50.0, 50.0], [50.0, 50.0]], 450, 442, 18.0, 2.0, 8.0);
    assert_eq!(left, 1);
}

#[test]
fn framing_puts_the_picture_in_the_middle() {
    let town = Town::standard();
    let map = town.render(&SQUARE, &[], &small());
    let (frame, off) = map.framed(153, 142, 7);
    assert_eq!(off, [1, 1]);
    assert_eq!(frame.len(), 153 * 142);
    assert_eq!(frame[0], 7);
    assert_eq!(frame[153 + 1], map.indexed[0]);
}

#[test]
fn bad_options_are_refused() {
    let town = Town::standard();
    let pieces = town.pieces();
    let input = TownMapInput {
        pieces: &pieces,
        land: None,
        region: &SQUARE,
        entrances: &[],
        textures: &NoTextures,
    };
    for options in [
        TownMapOptions {
            pitch_deg: 80.0,
            ..small()
        },
        TownMapOptions {
            supersample: 9,
            ..small()
        },
    ] {
        assert!(render_town_map(&input, &palette(), &options).is_err());
    }
    let empty = TownMapInput {
        region: &[],
        ..input
    };
    assert!(render_town_map(&empty, &palette(), &small()).is_err());
}
