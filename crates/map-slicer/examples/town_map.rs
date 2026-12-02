//! Renders a hub's town map picture from a real MIR extraction with
//! `map_slicer::townmap`, to tune the look. Writes the picture at 1x, a 3x
//! enlargement with the markers drawn (true anchor: a dot; placed: a
//! triangle) and the 453 x 444 frame, under the workspace's ignored `out/`.
//!
//! ```text
//! cargo run --release -p map-slicer --example town_map -- \
//!     --mir out/<build>/mir --f2 <fallout 2> --worldspace MegatonWorld \
//!     --centre -2048,-26624 --radius 3600 --yaw 90 --out out/hub-v1/work-townmap/megaton
//! ```
//!
//! - `--centre x,y --radius r`: the references and navmesh triangles used.
//! - `--navmesh-above z`: frame only navmesh triangles standing more than `z`
//!   above the land (a ship's deck over water); default: every triangle.
//! - `--margin u`: widen the framed region by `u` source units (default 64).
//! - `--pitch d`, `--yaw d`: the camera pitch and the world's turn.
//! - `--no-turn`: keep the gameplay orientation.
//! - `--doors form,...` / `--anchors "x,y,z ..."`: the hub's entrances (a
//!   door may repeat); `--region-poly "x,y ..."`: the converter's region.
//!   Both as `MF_TOWNMAP_DEBUG=1` prints them from a converter run (that
//!   run's points are in turned source space: pass them with `--yaw 0`
//!   only when the pieces are turned too).
//! - `--outline holders|owner|none`, `--holders`, `--holders-all`: outline
//!   rule and probes.
//!
//! `MF_TOWNMAP_DEBUG=1` (here or in the converter) prints the framing
//! pass's units, the walk's units and the region; `MF_TOWNMAP_DEBUG_DIR`
//! also writes each framing pass's unit map as a PPM there. Probes only:
//! no output changes.
//!
//! The land here is a stand-in (vertex colour times each quadrant's mean
//! base texture colour, on the land's 128-unit grid): the converter uses
//! `map_terrain::land_raster`, which map-slicer cannot call. Entrances are
//! the teleport doors in the region; each is outlined with the large
//! references whose plan box holds it. Nothing is written outside `out/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use foundry_render::{LandRaster, Texture, TextureSource};
use map_slicer::townmap::{
    EntranceOutline, TownEntrance, TownMapInput, TownMapOptions, TownPiece, render_town_map,
};
use mir::{GroundSampler, MapWindow, Mir};
use nif::StaticMesh;
use quantize::PaletteMap;
use vault_formats::{Dat2Archive, Palette, Vfs};

struct Textures<'a> {
    mir: &'a Mir,
    cache: std::cell::RefCell<BTreeMap<String, Option<Texture>>>,
}

impl TextureSource for Textures<'_> {
    fn texture(&self, path: &str) -> Option<std::borrow::Cow<'_, Texture>> {
        let mut cache = self.cache.borrow_mut();
        let slot = cache.entry(path.to_owned()).or_insert_with(|| {
            let hash = self.mir.texture_hash(path)?;
            let image = self.mir.texture(hash).ok()?;
            Some(Texture {
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            })
        });
        slot.clone().map(std::borrow::Cow::Owned)
    }
}

fn pair(text: &str) -> [f32; 2] {
    let v: Vec<f32> = text
        .split(',')
        .map(|v| v.trim().parse().expect("number"))
        .collect();
    [v[0], v[1]]
}

const KINDS: [&str; 9] = [
    "STAT", "SCOL", "MSTT", "TREE", "DOOR", "ACTI", "TACT", "FURN", "LIGH",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let mir_dir = PathBuf::from(get("--mir").expect("--mir"));
    let f2 = PathBuf::from(get("--f2").expect("--f2"));
    let worldspace = get("--worldspace")
        .expect("--worldspace")
        .to_ascii_lowercase();
    let centre = pair(&get("--centre").expect("--centre"));
    let radius: f32 = get("--radius").map_or(4000.0, |v| v.parse().unwrap());
    let above: Option<f32> = get("--navmesh-above").map(|v| v.parse().unwrap());
    let margin: f32 = get("--margin").map_or(64.0, |v| v.parse().unwrap());
    let out = PathBuf::from(get("--out").expect("--out"));
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out_root = workspace.join("out").canonicalize().expect("out/");
    std::fs::create_dir_all(&out).expect("create output");
    let out = out.canonicalize().expect("output");
    assert!(out.starts_with(&out_root), "--out must sit under out/");
    let mut options = TownMapOptions::default();
    if let Some(p) = get("--pitch") {
        options.pitch_deg = p.parse().unwrap();
    }
    if let Some(y) = get("--yaw") {
        options.world_yaw_deg = y.parse().unwrap();
    }
    options.allow_quarter_turn = !args.iter().any(|a| a == "--no-turn");

    let dat = Dat2Archive::open(f2.join("master.dat")).expect("master.dat");
    let palette = Palette::parse(&dat.read("color.pal").expect("color.pal")).expect("palette");
    let map = PaletteMap::try_new(&palette).expect("palette map");
    let mir = Mir::open(&mir_dir).expect("mir");
    let window = MapWindow::from_center(centre, 140.0);
    let sampler = GroundSampler::load(&mir, &worldspace, &window).expect("sampler");

    let near = |x: f32, y: f32| (x - centre[0]).hypot(y - centre[1]) <= radius;
    let piece_radius: f32 = get("--piece-radius").map_or(radius + 1500.0, |v| v.parse().unwrap());
    let near_piece = |x: f32, y: f32| (x - centre[0]).hypot(y - centre[1]) <= piece_radius;
    let mut meshes: BTreeMap<String, Option<StaticMesh>> = BTreeMap::new();
    let mut placed: Vec<(String, [[f32; 4]; 3], u32)> = Vec::new();
    let mut doors: Vec<[f32; 3]> = Vec::new();
    let mut door_names: Vec<String> = Vec::new();
    let mut names: BTreeMap<u32, String> = BTreeMap::new();
    let mut region_lo = [f32::INFINITY; 2];
    let mut region_hi = [f32::NEG_INFINITY; 2];
    let mut lands: Vec<(i32, i32, mir::LandDoc)> = Vec::new();
    let mut index = 0u32;
    for key in mir.cells() {
        if !key.worldspace.eq_ignore_ascii_case(&worldspace) {
            continue;
        }
        let Some(cell) = mir.cell(&worldspace, key.x, key.y).expect("cell") else {
            continue;
        };
        if let Some(land) = &cell.land {
            lands.push((key.x, key.y, land.clone()));
        }
        for n in &cell.navmeshes {
            for t in 0..n.triangles.len() {
                let Some(c) = n.corners(t) else { continue };
                if !c.iter().all(|v| near(v[0], v[1])) {
                    continue;
                }
                if let Some(z) = above
                    && !c
                        .iter()
                        .all(|v| sampler.height(v[0], v[1]).is_none_or(|g| v[2] - g > z))
                {
                    continue;
                }
                for v in c {
                    region_lo = [region_lo[0].min(v[0]), region_lo[1].min(v[1])];
                    region_hi = [region_hi[0].max(v[0]), region_hi[1].max(v[1])];
                }
            }
        }
        for r in &cell.references {
            index += 1;
            let p = r.transform.position;
            if !near_piece(p[0], p[1])
                || r.flags.deleted
                || r.flags.initially_disabled
                || r.trigger_volume
            {
                continue;
            }
            if let Some(t) = &r.teleport
                && near(p[0], p[1])
            {
                doors.push(p);
                door_names.push(format!(
                    "{} -> {}",
                    r.form,
                    t.cell
                        .as_ref()
                        .and_then(|c| c.editor_id.clone())
                        .unwrap_or_default()
                ));
            }
            let kind = r.base_kind.as_deref().unwrap_or("");
            if !KINDS.contains(&kind) {
                continue;
            }
            let model = r.model.as_deref().unwrap_or("").to_ascii_lowercase();
            if model.contains("marker") || model.contains("effects\\") || model.contains("fx") {
                continue;
            }
            let Some(hash) = &r.mesh else { continue };
            meshes
                .entry(hash.clone())
                .or_insert_with(|| mir.mesh(hash).ok());
            names.insert(
                index,
                format!(
                    "{} {} {}",
                    r.form,
                    kind,
                    r.base_editor_id.as_deref().unwrap_or("?")
                ),
            );
            placed.push((hash.clone(), r.transform.matrix(), index));
        }
    }
    assert!(region_lo[0].is_finite(), "no navmesh in the region");
    let region = [
        [region_lo[0] - margin, region_lo[1] - margin],
        [region_hi[0] + margin, region_lo[1] - margin],
        [region_hi[0] + margin, region_hi[1] + margin],
        [region_lo[0] - margin, region_hi[1] + margin],
    ];
    // `--region-poly "x,y x,y ..."`: the converter's region polygon
    // (`MF_TOWNMAP_DEBUG` prints it), instead of the navmesh's box.
    let region_poly: Vec<[f32; 2]> = get("--region-poly").map_or(region.to_vec(), |list| {
        list.split_whitespace().map(pair).collect()
    });
    println!(
        "{} pieces, {} meshes, {} doors, region {:.0} x {:.0}",
        placed.len(),
        meshes.len(),
        doors.len(),
        region_hi[0] - region_lo[0],
        region_hi[1] - region_lo[1]
    );

    // The stand-in land on its own 128-unit grid.
    let textures = Textures {
        mir: &mir,
        cache: Default::default(),
    };
    let mut means: BTreeMap<String, [f32; 3]> = BTreeMap::new();
    let land_margin: f32 = get("--land-margin").map_or(600.0, |v| v.parse().unwrap());
    let lo = [region_lo[0] - land_margin, region_lo[1] - land_margin];
    let hi = [region_hi[0] + land_margin, region_hi[1] + land_margin];
    let cell = 128.0f32;
    let (cols, rows) = (
        ((hi[0] - lo[0]) / cell) as usize + 1,
        ((hi[1] - lo[1]) / cell) as usize + 1,
    );
    let mut heights = vec![f32::NAN; cols * rows];
    let mut rgb = vec![[90u8, 80, 64]; cols * rows];
    for (cx, cy, land) in &lands {
        let mut quad_mean = [[0.6f32, 0.55, 0.45]; 4];
        for layer in land.layers.iter().filter(|l| l.layer < 0) {
            if let Some(path) = &layer.texture {
                let mean = *means.entry(path.clone()).or_insert_with(|| {
                    textures.texture(path).map_or([0.6, 0.55, 0.45], |t| {
                        let n = (t.rgba.len() / 4).max(1) as f32;
                        let mut s = [0.0f32; 3];
                        for c in t.rgba.chunks(4) {
                            for k in 0..3 {
                                s[k] += f32::from(c[k]) / 255.0;
                            }
                        }
                        s.map(|v| v / n)
                    })
                });
                quad_mean[layer.quadrant as usize & 3] = mean;
            }
        }
        for row in 0..33usize {
            for col in 0..33usize {
                let x = *cx as f32 * 4096.0 + col as f32 * 128.0;
                let y = *cy as f32 * 4096.0 + row as f32 * 128.0;
                let (i, j) = (((x - lo[0]) / cell).round(), ((y - lo[1]) / cell).round());
                if i < 0.0 || j < 0.0 || i as usize >= cols || j as usize >= rows {
                    continue;
                }
                let at = j as usize * cols + i as usize;
                let Some(z) = land.height(row, col) else {
                    continue;
                };
                heights[at] = z;
                let q = usize::from(row >= 16) * 2 + usize::from(col >= 16);
                let vc = land
                    .colors
                    .as_ref()
                    .and_then(|c| c.get(row * 33 + col).copied())
                    .unwrap_or([255; 3]);
                rgb[at] =
                    [0, 1, 2].map(|k| (quad_mean[q][k] * f32::from(vc[k])).clamp(0.0, 255.0) as u8);
            }
        }
    }
    {
        let mut inside: Vec<f32> = Vec::new();
        for j in 0..rows {
            for i in 0..cols {
                let (x, y) = (lo[0] + i as f32 * cell, lo[1] + j as f32 * cell);
                let z = heights[j * cols + i];
                if z.is_finite()
                    && x >= region_lo[0]
                    && x <= region_hi[0]
                    && y >= region_lo[1]
                    && y <= region_hi[1]
                {
                    inside.push(z);
                }
            }
        }
        inside.sort_by(f32::total_cmp);
        if !inside.is_empty() {
            let q = |f: f32| inside[((inside.len() - 1) as f32 * f) as usize];
            println!(
                "land z in region: min {:.0} p10 {:.0} p50 {:.0} p90 {:.0} max {:.0}",
                q(0.0),
                q(0.1),
                q(0.5),
                q(0.9),
                q(1.0)
            );
        }
    }
    let land = LandRaster {
        origin: lo,
        cell,
        columns: cols,
        rows,
        heights,
        rgb,
    };

    let pieces: Vec<TownPiece<'_>> = placed
        .iter()
        .filter_map(|(hash, m, id)| {
            meshes
                .get(hash)
                .and_then(|m| m.as_ref())
                .map(|mesh| (mesh, *m, *id))
        })
        .map(|(mesh, transform, structure)| TownPiece {
            mesh,
            transform,
            structure,
            two_sided: false,
            alpha_cutoff: Some(0.3),
        })
        .collect();
    // Entrances: doors in the region, outlined with the large pieces whose
    // plan box holds them.
    let boxes: Vec<([f32; 4], f32, u32)> = pieces
        .iter()
        .map(|p| {
            let mut b = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            let mut z = [f32::INFINITY, f32::NEG_INFINITY];
            for prim in &p.mesh.primitives {
                for v in &prim.positions {
                    let m = &p.transform;
                    let q = [0, 1, 2]
                        .map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3]);
                    b = [
                        b[0].min(q[0]),
                        b[1].min(q[1]),
                        b[2].max(q[0]),
                        b[3].max(q[1]),
                    ];
                    z = [z[0].min(q[2]), z[1].max(q[2])];
                }
            }
            (b, z[1] - z[0], p.structure)
        })
        .collect();
    if args.iter().any(|a| a == "--holders") {
        // Probe: the converter's outline rule (`hub::holders`: taller than
        // 150, each side under 1400, plan box within 48 of the door).
        // `--holders-all`: every piece whose plan box is within 48.
        let all = args.iter().any(|a| a == "--holders-all");
        for (d, name) in doors.iter().zip(&door_names) {
            println!("door {name} at ({:.0}, {:.0}, {:.0})", d[0], d[1], d[2]);
            for (b, height, id) in &boxes {
                if (all || (*height > 150.0 && (b[2] - b[0]) < 1400.0 && (b[3] - b[1]) < 1400.0))
                    && d[0] >= b[0] - 48.0
                    && d[0] <= b[2] + 48.0
                    && d[1] >= b[1] - 48.0
                    && d[1] <= b[3] + 48.0
                {
                    let inside = d[0] >= b[0] && d[0] <= b[2] && d[1] >= b[1] && d[1] <= b[3];
                    println!(
                        "  holder {id}: {} box {:.0} x {:.0}, height {:.0}{}",
                        names.get(id).map_or("?", String::as_str),
                        b[2] - b[0],
                        b[3] - b[1],
                        height,
                        if inside { ", door inside" } else { "" }
                    );
                }
            }
        }
    }
    let inside_region = |p: [f32; 3]| {
        p[0] >= region[0][0] && p[0] <= region[2][0] && p[1] >= region[0][1] && p[1] <= region[2][1]
    };
    // `--doors form,form,...`: these doors, in this order (a form may
    // repeat: interiors entered through one door share its anchor), as the
    // hub's entrances; default every door in the region.
    // `--anchors "x,y,z x,y,z ..."`: the hub's entrance anchors as the
    // converter printed them (`MF_TOWNMAP_DEBUG`), instead of doors.
    let anchors_arg: Option<Vec<[f32; 3]>> = get("--anchors").map(|list| {
        list.split_whitespace()
            .map(|t| {
                let v: Vec<f32> = t.split(',').map(|c| c.parse().expect("number")).collect();
                [v[0], v[1], v[2]]
            })
            .collect()
    });
    let chosen: Vec<[f32; 3]> = match get("--doors") {
        _ if anchors_arg.is_some() => anchors_arg.clone().unwrap_or_default(),
        Some(list) => list
            .split(',')
            .map(|form| {
                let k = door_names
                    .iter()
                    .position(|n| n.starts_with(&format!("{form} ")))
                    .unwrap_or_else(|| panic!("no door {form} in the region"));
                doors[k]
            })
            .collect(),
        None => doors
            .iter()
            .copied()
            .filter(|d| inside_region(*d))
            .collect(),
    };
    // `--outline holders|owner|none`: the converter's holders (default),
    // the renderer's own owner rule, or none.
    let mode = get("--outline").unwrap_or_else(|| "holders".into());
    let entrances: Vec<TownEntrance> = chosen
        .iter()
        .map(|d| {
            if mode == "owner" {
                return TownEntrance {
                    anchor: *d,
                    outline: EntranceOutline::Owner,
                };
            }
            if mode == "none" {
                return TownEntrance {
                    anchor: *d,
                    outline: EntranceOutline::None,
                };
            }
            let holders: Vec<u32> = boxes
                .iter()
                .filter(|(b, height, _)| {
                    // As the converter's `hub::holders`.
                    *height > 150.0
                        && (b[2] - b[0]) < 1400.0
                        && (b[3] - b[1]) < 1400.0
                        && d[0] >= b[0] - 48.0
                        && d[0] <= b[2] + 48.0
                        && d[1] >= b[1] - 48.0
                        && d[1] <= b[3] + 48.0
                })
                .map(|(_, _, id)| *id)
                .collect();
            TownEntrance {
                anchor: *d,
                outline: if holders.is_empty() {
                    EntranceOutline::None
                } else {
                    EntranceOutline::Structures(holders)
                },
            }
        })
        .collect();
    println!("{} entrances in the region", entrances.len());

    let started = std::time::Instant::now();
    let town = render_town_map(
        &TownMapInput {
            pieces: &pieces,
            land: Some(&land),
            region: &region_poly,
            entrances: &entrances,
            textures: &textures,
        },
        &map,
        &options,
    )
    .expect("town map");
    println!("rendered in {:.1} s", started.elapsed().as_secs_f32());
    print!("{}", town.stats.to_markdown(&town.transform));
    for o in &town.outlines {
        let list: Vec<&str> = o
            .structures
            .iter()
            .map(|s| names.get(s).map_or("?", String::as_str))
            .collect();
        println!(
            "entrance {} outlined ({} pixels): {}",
            o.entrance,
            o.structure_pixels,
            list.join("; ")
        );
    }
    for (e, m) in town.markers.iter().enumerate() {
        println!(
            "entrance {e}: true ({:.1}, {:.1}) placed ({:.1}, {:.1}) shift {:.1} axis ({:.2}, {:.2}){}",
            m.true_px[0],
            m.true_px[1],
            m.placed_px[0],
            m.placed_px[1],
            m.shift_px,
            m.axis[0],
            m.axis[1],
            if m.pulled_inside {
                " (pulled inside)"
            } else {
                ""
            }
        );
    }
    let rgba = quantize::to_rgba(&town.indexed, &palette);
    let write = |name: &str, rgba: &[u8], w: u32, h: u32| {
        let png = foundry_gallery::encode_png(rgba, w, h).expect("png");
        std::fs::write(out.join(name), png).expect("write");
    };
    write("town.png", &rgba, town.width, town.height);
    let (frame, _) = town.framed(453, 444, town.indexed[0]);
    write(
        "town-frame.png",
        &quantize::to_rgba(&frame, &palette),
        453,
        444,
    );
    // 3x with markers.
    let (w, h) = (town.width as usize, town.height as usize);
    let mut big = vec![0u8; w * h * 9 * 4];
    for y in 0..h * 3 {
        for x in 0..w * 3 {
            let s = ((y / 3) * w + x / 3) * 4;
            let d = (y * w * 3 + x) * 4;
            big[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    let (w3, h3) = (w as i64 * 3, h as i64 * 3);
    let mut put = |px: i64, py: i64, c: [u8; 3]| {
        if px >= 0 && py >= 0 && px < w3 && py < h3 {
            let d = ((py * w3 + px) * 4) as usize;
            big[d..d + 3].copy_from_slice(&c);
        }
    };
    for m in &town.markers {
        let (tx, ty) = ((m.true_px[0] * 3.0) as i64, (m.true_px[1] * 3.0) as i64);
        for dy in -2..=2 {
            for dx in -2..=2 {
                put(tx + dx, ty + dy, [255, 255, 0]);
            }
        }
        // A small green triangle pointing down at the placed anchor.
        let (px, py) = ((m.placed_px[0] * 3.0) as i64, (m.placed_px[1] * 3.0) as i64);
        for row in 0..12i64 {
            let half = 12 - row;
            for col in -half..=half {
                if row == 0 || col.abs() == half {
                    put(px + col, py - 24 + row * 2, [40, 255, 40]);
                    put(px + col, py - 23 + row * 2, [40, 255, 40]);
                }
            }
        }
    }
    write("town-3x.png", &big, town.width * 3, town.height * 3);
    println!("wrote {}", out.display());
}
