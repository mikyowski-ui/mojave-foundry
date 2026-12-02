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
    // The region rule (the architecture footprint off).
    let options = TownMapOptions {
        world_yaw_deg: 0.0,
        frame_architecture: false,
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
            frame_architecture: false,
            ..small()
        },
    );
    assert!(
        (turned.transform.azimuth_deg - (GAMEPLAY_UP_AZIMUTH_DEG - 90.0).rem_euclid(360.0)).abs()
            < 1e-9
    );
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

/// Meshes placed by translation and turn: `(mesh, [x, y], yaw degrees
/// anticlockwise, structure)`.
struct Placed {
    meshes: Vec<StaticMesh>,
    at: Vec<(usize, [f32; 2], f32, u32)>,
    land: LandRaster,
}

impl Placed {
    fn pieces(&self) -> Vec<TownPiece<'_>> {
        self.at
            .iter()
            .map(|&(m, [x, y], yaw, structure)| {
                let (s, c) = yaw.to_radians().sin_cos();
                TownPiece {
                    mesh: &self.meshes[m],
                    transform: [[c, -s, 0.0, x], [s, c, 0.0, y], [0.0, 0.0, 1.0, 0.0]],
                    structure,
                    two_sided: true,
                    alpha_cutoff: None,
                }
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

    /// Every placed corner of the pieces of `structures`.
    fn corners(&self, structures: &[u32]) -> Vec<[f32; 3]> {
        let pieces = self.pieces();
        pieces
            .iter()
            .filter(|p| structures.contains(&p.structure))
            .flat_map(|p| {
                p.mesh.primitives[0]
                    .positions
                    .iter()
                    .map(|&v| place(&p.transform, v))
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

/// A walled town: a square ring of eight wall segments (two meshes, each
/// placed four times: generic) round a plaza of land, with a house (1) and
/// a unique long wall piece (2) lying along the outside of the east wall.
/// Structures: house 1, long wall 2, segments 10 to 17.
fn walled() -> Placed {
    let wall_ns = cuboid(
        [-400.0, -20.0, 0.0],
        [400.0, 20.0, 200.0],
        [0.45, 0.4, 0.35],
    );
    let wall_ew = cuboid(
        [-20.0, -400.0, 0.0],
        [20.0, 400.0, 200.0],
        [0.45, 0.4, 0.35],
    );
    let house = cuboid(
        [-150.0, -150.0, 0.0],
        [150.0, 150.0, 260.0],
        [0.6, 0.45, 0.3],
    );
    let long = cuboid(
        [-15.0, -700.0, 0.0],
        [15.0, 700.0, 240.0],
        [0.35, 0.35, 0.4],
    );
    let mut at = vec![(2, [250.0, 150.0], 0.0, 1), (3, [835.0, 0.0], 0.0, 2)];
    let mut id = 10;
    for y in [780.0, -780.0] {
        for x in [-400.0, 400.0] {
            at.push((0, [x, y], 0.0, id));
            id += 1;
        }
    }
    for x in [780.0, -780.0] {
        for y in [-400.0, 400.0] {
            at.push((1, [x, y], 0.0, id));
            id += 1;
        }
    }
    Placed {
        meshes: vec![wall_ns, wall_ew, house, long],
        at,
        land: land(4000.0),
    }
}

const PLAZA: [[f32; 2]; 4] = [
    [-860.0, -860.0],
    [860.0, -860.0],
    [860.0, 860.0],
    [-860.0, 860.0],
];

fn rgb_of(index: u8) -> [i32; 3] {
    static RGB: std::sync::OnceLock<Vec<[u8; 4]>> = std::sync::OnceLock::new();
    let rgb = RGB.get_or_init(|| {
        vault_formats::Palette::parse(&quantize::fixture::synthetic_palette())
            .unwrap()
            .rgba8()
            .to_vec()
    });
    let c = rgb[index as usize];
    [i32::from(c[0]), i32::from(c[1]), i32::from(c[2])]
}

#[test]
fn terrain_beyond_the_footprint_ends_in_the_background_and_inside_stays() {
    let town = walled();
    let options = TownMapOptions {
        width: 160,
        height: 150,
        ..small()
    };
    let map = town.render(&PLAZA, &[], &options);
    let plain = town.render(
        &PLAZA,
        &[],
        &TownMapOptions {
            mask_terrain: false,
            ..options.clone()
        },
    );
    let (w, h) = (map.width as usize, map.height as usize);
    let d2 = footprint::squared_distance(&map.footprint, w, h);
    let bg = options.background_rgb.map(i32::from);
    let off = |c: [i32; 3]| (0..3).map(|k| (c[k] - bg[k]).abs()).max().unwrap();
    let far = options.terrain_keep_px + options.terrain_fade_px;
    let (mut faded, mut was_land) = (0, 0);
    for i in 0..w * h {
        if d2[i].sqrt() > far + 1.0 {
            // Beyond the falloff: the background, though the plain render
            // shows land there.
            assert!(off(rgb_of(map.indexed[i])) <= 24, "pixel {i}");
            faded += 1;
            was_land += usize::from(off(rgb_of(plain.indexed[i])) > 40);
        }
    }
    assert!(faded > 500 && was_land * 2 > faded, "{faded} {was_land}");
    assert!(
        map.stats.background_pixels > 0 && map.stats.faded_pixels >= map.stats.background_pixels
    );
    // The plaza inside the ring is the footprint (a hole filled) and keeps
    // its land: the ground point between the house and the west wall.
    let p = map.transform.project([-350.0, -300.0, 0.0]);
    let at = p[1] as usize * w + p[0] as usize;
    assert!(map.footprint[at]);
    assert!(
        off(rgb_of(map.indexed[at])) > 40,
        "{:?}",
        rgb_of(map.indexed[at])
    );
    // Land just outside the wall, within the keep distance, stays too.
    let edge = (0..w * h)
        .filter(|&i| !map.footprint[i] && d2[i].sqrt() <= options.terrain_keep_px - 0.5)
        .filter(|&i| off(rgb_of(plain.indexed[i])) > 40)
        .collect::<Vec<_>>();
    assert!(!edge.is_empty());
    let kept = edge
        .iter()
        .filter(|&&i| off(rgb_of(map.indexed[i])) > 40)
        .count();
    assert!(kept * 10 >= edge.len() * 8, "{kept} of {}", edge.len());
}

#[test]
fn only_the_structure_owning_the_entrance_is_outlined_never_a_wall() {
    let town = walled();
    let door = [250.0, 0.0, 100.0];
    // The caller's list holds generic wall segments, the unique long
    // perimeter wall and the house: only the house is outlined.
    let map = town.render(
        &PLAZA,
        &[
            TownEntrance {
                anchor: door,
                outline: EntranceOutline::Structures(vec![1, 2, 12, 13, 16]),
            },
            TownEntrance {
                anchor: [835.0, 0.0, 100.0],
                outline: EntranceOutline::Structures(vec![2, 14, 15]),
            },
            TownEntrance {
                anchor: door,
                outline: EntranceOutline::Owner,
            },
        ],
        &small(),
    );
    assert_eq!(map.outlines.len(), 2, "{:?}", map.stats.outline_drops);
    assert_eq!(map.outlines[0].entrance, 0);
    assert_eq!(map.outlines[0].structures, vec![1]);
    // The owner rule finds the house by itself.
    assert_eq!(map.outlines[1].entrance, 2);
    assert_eq!(map.outlines[1].structures, vec![1]);
    assert_eq!(map.outlines[0].mask, map.outlines[1].mask);
    let [generic, walls, _] = map.stats.outline_drops;
    assert!(generic >= 5 && walls >= 2, "{:?}", map.stats.outline_drops);
    // The house's ring is drawn, the wall's pixels are not ringed.
    let o = &map.outlines[0];
    assert!(o.inner_pixels > 0 && o.outer_pixels > 0);
    let wall = map.transform.project([835.0, -500.0, 240.0]);
    let at = wall[1] as usize * map.width as usize + wall[0] as usize;
    assert_eq!(o.mask[at], 0);
}

/// A town of a tower and a shed with a detached bow (structure 2) lying
/// wholly outside the region and holding an entrance, and a rock (3) far
/// out that holds nothing.
fn with_bow() -> Placed {
    Placed {
        meshes: vec![
            cuboid(
                [-500.0, -200.0, 0.0],
                [-200.0, 100.0, 600.0],
                [0.6, 0.5, 0.4],
            ),
            cuboid([200.0, 100.0, 0.0], [500.0, 300.0, 150.0], [0.4, 0.5, 0.6]),
            cuboid(
                [900.0, -650.0, 0.0],
                [2600.0, -350.0, 140.0],
                [0.5, 0.45, 0.4],
            ),
            cuboid(
                [-2800.0, 2600.0, 0.0],
                [-2600.0, 2800.0, 90.0],
                [0.5, 0.5, 0.5],
            ),
        ],
        at: vec![
            (0, [0.0, 0.0], 0.0, 0),
            (1, [0.0, 0.0], 0.0, 1),
            (2, [0.0, 0.0], 0.0, 2),
            (3, [0.0, 0.0], 0.0, 3),
        ],
        land: land(6000.0),
    }
}

#[test]
fn the_crop_holds_the_whole_footprint_fills_the_window_and_projects_exactly() {
    let town = with_bow();
    let options = TownMapOptions {
        allow_quarter_turn: false,
        ..small()
    };
    let bow_door = TownEntrance {
        anchor: [2400.0, -500.0, 140.0],
        outline: EntranceOutline::None,
    };
    let map = town.render(&SQUARE, std::slice::from_ref(&bow_door), &options);
    let t = &map.transform;
    assert!(map.stats.framed_by_architecture);
    assert_eq!(map.stats.architecture_pieces, 3);
    // Every corner of the tower, the shed and the bow is in the window,
    // and the bounds fill it on one side.
    let m = options.margin_px as f32;
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for p in town.corners(&[0, 1, 2]) {
        let q = t.project(p);
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    let (w, h) = (options.width as f32, options.height as f32);
    assert!(lo[0] >= m - 2.0 && lo[1] >= m - 2.0, "{lo:?}");
    assert!(hi[0] <= w - m + 2.0 && hi[1] <= h - m + 2.0, "{hi:?}");
    let fill = ((hi[0] - lo[0]) / (w - 2.0 * m)).max((hi[1] - lo[1]) / (h - 2.0 * m));
    assert!(fill >= 0.95, "{fill} {lo:?} {hi:?}");
    // The rock holds nothing and is not framed.
    let rock = t.project([-2700.0, 2700.0, 45.0]);
    assert!(
        rock[0] < 0.0 || rock[1] < 0.0 || rock[0] > w || rock[1] > h,
        "{rock:?}"
    );
    // The region's corners do not widen the frame: a far larger region
    // frames the same town the same way.
    let huge = [
        [-1800.0, -1800.0],
        [1800.0, -1800.0],
        [1800.0, 1800.0],
        [-1800.0, 1800.0],
    ];
    let wide = town.render(&huge, std::slice::from_ref(&bow_door), &options);
    assert!(
        (wide.transform.pixels_per_unit / t.pixels_per_unit - 1.0).abs() < 0.03,
        "{} {}",
        wide.transform.pixels_per_unit,
        t.pixels_per_unit
    );
    // The projection is exact: a marker sits on its anchor's projection,
    // and projecting and unprojecting round-trip.
    assert_eq!(map.markers[0].true_px, t.project(bow_door.anchor));
    for p in town.corners(&[0, 1, 2]) {
        let q = t.unproject(t.project(p), p[2]);
        assert!((0..3).all(|k| (q[k] - p[k]).abs() < 0.05), "{p:?} {q:?}");
    }
    let back = t.project(t.unproject([37.25, 91.5], 120.0));
    assert!((back[0] - 37.25).abs() < 1e-3 && (back[1] - 91.5).abs() < 1e-3);
    // The bow's own pixels show it: its middle projects onto the picture.
    let mid = t.project([1750.0, -500.0, 140.0]);
    assert!(mid[0] > 0.0 && mid[0] < w && mid[1] > 0.0 && mid[1] < h);
}

#[test]
fn stacked_markers_spread_along_the_axis_and_stay_near_their_door() {
    let axis = [0.8f32, -0.6];
    let door = [200.0f32, 220.0];
    let points = [door, door, door, door, [60.0, 60.0]];
    let axes = [axis, axis, axis, axis, [1.0, 0.0]];
    let (placed, overlaps) = place_markers_along(&points, &axes, 450, 442, 26.0, 40.0, 8.0);
    assert_eq!(overlaps, 0);
    for i in 0..4 {
        for j in i + 1..4 {
            let d = ((placed[i].placed_px[0] - placed[j].placed_px[0]).powi(2)
                + (placed[i].placed_px[1] - placed[j].placed_px[1]).powi(2))
            .sqrt();
            assert!(d >= 26.0 - 1e-3, "{i} {j} {d}");
        }
        // Moved along the axis only, by at most one and a half spacings.
        let v = [
            placed[i].placed_px[0] - door[0],
            placed[i].placed_px[1] - door[1],
        ];
        assert!((v[0] * axis[1] - v[1] * axis[0]).abs() < 1e-3, "{v:?}");
        assert!(placed[i].shift_px <= 1.5 * 26.0 + 1e-3);
        assert_eq!(placed[i].axis, axis);
    }
    // Centred on the door: the row's mean is the door.
    let mean = (0..4).fold([0.0f32; 2], |m, i| {
        [
            m[0] + placed[i].placed_px[0] / 4.0,
            m[1] + placed[i].placed_px[1] / 4.0,
        ]
    });
    assert!((mean[0] - door[0]).abs() < 1e-3 && (mean[1] - door[1]).abs() < 1e-3);
    // The lone marker is untouched.
    assert_eq!(placed[4].placed_px, [60.0, 60.0]);
    // Deterministic.
    assert_eq!(
        place_markers_along(&points, &axes, 450, 442, 26.0, 40.0, 8.0).0,
        placed
    );
    // At the window's edge the row slides back inside.
    let edge = [[12.0f32, 100.0]; 3];
    let (placed, overlaps) =
        place_markers_along(&edge, &[[1.0, 0.0]; 3], 450, 442, 26.0, 60.0, 8.0);
    assert_eq!(overlaps, 0);
    assert!(placed.iter().all(|p| p.placed_px[0] >= 8.0 - 1e-3));
    assert!(placed.iter().all(|p| (p.placed_px[1] - 100.0).abs() < 1e-3));
}

#[test]
fn markers_stacked_on_a_long_hull_spread_along_it() {
    // A long low hull at 30 degrees, three entrances at one door on it.
    let hull = cuboid(
        [-900.0, -140.0, 0.0],
        [900.0, 140.0, 120.0],
        [0.5, 0.45, 0.4],
    );
    let town = Placed {
        meshes: vec![hull],
        at: vec![(0, [0.0, 0.0], 30.0, 0)],
        land: land(4000.0),
    };
    let door = [0.0, 0.0, 120.0];
    let entrances = vec![
        TownEntrance {
            anchor: door,
            outline: EntranceOutline::None,
        };
        3
    ];
    let options = TownMapOptions {
        marker_spacing_px: 26.0,
        marker_max_shift_px: 40.0,
        ..small()
    };
    let map = town.render(&SQUARE, &entrances, &options);
    let t = &map.transform;
    assert_eq!(map.stats.marker_overlaps, 0);
    // The hull's long axis in the picture.
    let (s, c) = 30f32.to_radians().sin_cos();
    let a = t.project([-900.0 * c, -900.0 * s, 120.0]);
    let b = t.project([900.0 * c, 900.0 * s, 120.0]);
    let along = {
        let v = [b[0] - a[0], b[1] - a[1]];
        let l = v[0].hypot(v[1]);
        [v[0] / l, v[1] / l]
    };
    let truth = t.project(door);
    for m in &map.markers {
        let v = [m.placed_px[0] - truth[0], m.placed_px[1] - truth[1]];
        let l = v[0].hypot(v[1]);
        if l > 1.0 {
            let cos = (v[0] * along[0] + v[1] * along[1]).abs() / l;
            assert!(cos > 0.97, "{v:?} {along:?}");
        }
        assert!(m.shift_px <= 26.0 + 1e-3);
    }
}

/// A deck with two entrances (0); a thin bridge (1) east to a larger ruin
/// (2) that holds none; a thin bridge (3) north to a second deck (4) with
/// an entrance.
fn bridged() -> Placed {
    Placed {
        meshes: vec![
            cuboid(
                [-600.0, -200.0, 0.0],
                [600.0, 200.0, 150.0],
                [0.55, 0.45, 0.4],
            ),
            cuboid([600.0, -30.0, 0.0], [950.0, 30.0, 100.0], [0.5, 0.5, 0.5]),
            cuboid(
                [950.0, -800.0, 0.0],
                [2600.0, 800.0, 300.0],
                [0.6, 0.6, 0.55],
            ),
            cuboid([-30.0, 200.0, 0.0], [30.0, 900.0, 100.0], [0.5, 0.5, 0.5]),
            cuboid(
                [-300.0, 900.0, 0.0],
                [300.0, 1300.0, 150.0],
                [0.45, 0.5, 0.55],
            ),
        ],
        at: (0..5).map(|i| (i, [0.0, 0.0], 0.0, i as u32)).collect(),
        land: land(9000.0),
    }
}

#[test]
fn a_ruin_across_a_thin_bridge_is_pruned_and_masked_and_a_bridged_entrance_kept() {
    let town = bridged();
    let entrances: Vec<TownEntrance> =
        [[0.0, 0.0, 150.0], [300.0, 0.0, 150.0], [0.0, 1100.0, 150.0]]
            .iter()
            .map(|&anchor| TownEntrance {
                anchor,
                outline: EntranceOutline::None,
            })
            .collect();
    // The caller's region: the deck's ground and the anchors, grown.
    let region = [
        [-700.0, -300.0],
        [700.0, -300.0],
        [700.0, 300.0],
        [100.0, 1200.0],
        [-100.0, 1200.0],
        [-700.0, 300.0],
    ];
    // The engine's window: necks are measured in its pixels.
    let options = TownMapOptions {
        allow_quarter_turn: false,
        supersample: 1,
        ..TownMapOptions::default()
    };
    let map = town.render(&region, &entrances, &options);
    let t = &map.transform;
    let (w, h) = (options.width as f32, options.height as f32);
    let inside = |q: [f32; 2]| q[0] >= -2.0 && q[1] >= -2.0 && q[0] <= w + 2.0 && q[1] <= h + 2.0;
    // Both decks are framed whole.
    for p in town.corners(&[0, 4]) {
        assert!(inside(t.project(p)), "{p:?} {:?}", t.project(p));
    }
    // The ruin is not: its far side is off the picture...
    assert!(!inside(t.project([2600.0, 0.0, 300.0])));
    // ... and wherever it shows it is masked to the background, not cut.
    let wu = map.width as usize;
    let d2 = footprint::squared_distance(&map.footprint, wu, map.height as usize);
    let bg = options.background_rgb.map(i32::from);
    let mut seen = 0;
    for y in [-700.0, -500.0, -300.0, 300.0, 500.0, 700.0] {
        for x in [1100.0, 1200.0, 1300.0, 1500.0] {
            let q = t.project([x, y, 300.0]);
            if q[0] < 0.0 || q[1] < 0.0 || q[0] >= w || q[1] >= h {
                continue;
            }
            let at = q[1] as usize * wu + q[0] as usize;
            assert!(!map.footprint[at], "ruin at {x},{y} in the footprint");
            if d2[at].sqrt() > options.terrain_keep_px + options.terrain_fade_px {
                let c = rgb_of(map.indexed[at]);
                assert!(
                    (0..3).all(|k| (c[k] - bg[k]).abs() <= 24),
                    "ruin at {x},{y} shows {c:?}"
                );
                seen += 1;
            }
        }
    }
    assert!(seen > 0, "no ruin point lay in the picture");
    // The second deck is the town: its middle is in the footprint.
    let q = t.project([0.0, 1100.0, 150.0]);
    assert!(map.footprint[q[1] as usize * wu + q[0] as usize]);
    // Markers exact and apart.
    for (m, e) in map.markers.iter().zip(&entrances) {
        assert_eq!(m.true_px, t.project(e.anchor));
    }
    assert_eq!(map.stats.marker_overlaps, 0);
    // Without the bridges' necks cut, the ruin's broad contact would keep
    // it: here it lies far from the region and holds nothing.
    assert!(
        map.stats.architecture_pieces <= 4,
        "{}",
        map.stats.architecture_pieces
    );
}

#[test]
fn a_ruin_on_a_shore_the_walk_reaches_over_a_bridge_is_pruned_given_the_walk() {
    // A deck with the entrances (0), a broad rock bank (2) joining it to a
    // ruin (1) on a plaza; the region polygon holds deck and plaza (the
    // walk crosses a narrow bridge to the plaza).
    let town = Placed {
        meshes: vec![
            cuboid(
                [-800.0, -250.0, 0.0],
                [800.0, 250.0, 150.0],
                [0.55, 0.45, 0.4],
            ),
            cuboid(
                [1300.0, -600.0, 0.0],
                [2100.0, 600.0, 220.0],
                [0.6, 0.6, 0.55],
            ),
            cuboid(
                [800.0, -320.0, 0.0],
                [1300.0, 320.0, 60.0],
                [0.5, 0.5, 0.45],
            ),
        ],
        at: (0..3).map(|i| (i, [0.0, 0.0], 0.0, i as u32)).collect(),
        land: land(9000.0),
    };
    let entrances: Vec<TownEntrance> = [[0.0, 0.0, 150.0], [400.0, 0.0, 150.0]]
        .iter()
        .map(|&anchor| TownEntrance {
            anchor,
            outline: EntranceOutline::None,
        })
        .collect();
    let region = [
        [-900.0, -700.0],
        [2200.0, -700.0],
        [2200.0, 700.0],
        [-900.0, 700.0],
    ];
    let mut samples: Vec<[f32; 2]> = Vec::new();
    let grid = |x0: i32, x1: i32, y0: i32, y1: i32, out: &mut Vec<[f32; 2]>| {
        for x in (x0..=x1).step_by(50) {
            for y in (y0..=y1).step_by(50) {
                out.push([x as f32, y as f32]);
            }
        }
    };
    grid(-750, 750, -200, 200, &mut samples); // the deck
    grid(800, 1250, -25, 25, &mut samples); // the bridge, two samples wide
    grid(1300, 2050, -550, 550, &mut samples); // the plaza
    let walk = TownWalk {
        samples: &samples,
        spacing: 50.0,
    };
    let options = TownMapOptions {
        allow_quarter_turn: false,
        supersample: 1,
        ..TownMapOptions::default()
    };
    let pieces = town.pieces();
    let input = TownMapInput {
        pieces: &pieces,
        land: Some(&town.land),
        region: &region,
        entrances: &entrances,
        textures: &NoTextures,
    };
    let with = render_town_map_with_walk(&input, Some(&walk), &palette(), &options).unwrap();
    let without = render_town_map(&input, &palette(), &options).unwrap();
    let ruin = [1700.0, 0.0, 220.0];
    let on = |m: &TownMap| {
        let q = m.transform.project(ruin);
        q[0] >= 0.0
            && q[1] >= 0.0
            && q[0] < m.width as f32
            && q[1] < m.height as f32
            && m.footprint[q[1] as usize * m.width as usize + q[0] as usize]
    };
    // Without the walk the ruin is the town (it lies over the region)...
    assert!(on(&without));
    // ... with it the plaza beyond the bridge holds no entrance: the ruin
    // is pruned and the deck framed larger.
    assert!(!on(&with));
    assert!(with.transform.pixels_per_unit > without.transform.pixels_per_unit * 1.2);
    for p in town.corners(&[0]) {
        let q = with.transform.project(p);
        assert!(
            q[0] >= -2.0 && q[1] >= -2.0 && q[0] <= 452.0 && q[1] <= 444.0,
            "{q:?}"
        );
    }
    // Deterministic, markers exact.
    assert_eq!(
        render_town_map_with_walk(&input, Some(&walk), &palette(), &options).unwrap(),
        with
    );
    assert_eq!(
        with.markers[0].true_px,
        with.transform.project(entrances[0].anchor)
    );
}
