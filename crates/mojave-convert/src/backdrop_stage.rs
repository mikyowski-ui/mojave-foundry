//! Target B in the map stage (`docs/contracts.md` section 12): the glue
//! between the options of [`crate::target_b`] and the crates that paint,
//! build and write a backdrop. Nothing here runs for a map whose target is
//! `tiles`.
//!
//! - [`slicer_config`]: the slicer's [`map_slicer::BackdropConfig`] of one
//!   elevation from the effective `[backdrop]` table, the builder's
//!   interactive set and the storey floor.
//! - [`statics_planes`], [`ground_planes`]: the slicer's painted statics and
//!   the terrain's ground image as the composer's [`backdrop::Planes`].
//! - [`keep_context`]: a district keeps only the pixels over its context
//!   hexes (contracts 12.3).
//! - [`compose`]: every painted elevation of one map, lowest first, each
//!   finished elevation handed to the next as its lower context, written
//!   into the layer; the finished planes come back for the previews.
//! - [`preview`]: the map as the engine draws it (floor pixels, then per
//!   hex the objects of that hex and the upright pixels standing on it).

use std::collections::BTreeSet;

use vault_formats::geometry::HexGrid;

use crate::config::ConvertError;
use crate::target_b::Backdrop;

fn stage(error: impl std::fmt::Display) -> ConvertError {
    ConvertError::Stage {
        stage: "map",
        reason: error.to_string(),
    }
}

/// The slicer's painting options for one elevation. `interactive` stays
/// objects (the builder's interactive and hidden sets); `floor_z` is the
/// storey or level floor the ceiling cut is measured from (`None`: each
/// reference's own ground).
pub(crate) fn slicer_config(
    settings: &Backdrop,
    interactive: BTreeSet<String>,
    floor_z: Option<f32>,
) -> map_slicer::BackdropConfig {
    map_slicer::BackdropConfig {
        ceiling_cut_z: settings.ceiling_cut_z.map(|z| z as f32),
        fade: settings.fade,
        fade_kerb_z: settings.fade_kerb_z as f32,
        lighting: foundry_render::Lighting {
            ambient_lift: settings.ambient_lift as f32,
            shadow_floor: settings.shadow_floor as f32,
            floor_calm: settings.floor_calm as f32,
        },
        interactive,
        floor_z,
        ..map_slicer::BackdropConfig::default()
    }
}

/// Target B's clean examine text: the display name of every placed
/// reference's base record, by reference form key.
pub(crate) fn display_names<'a>(
    mir: &mir::Mir,
    references: &[mir::Reference],
    placed: impl Iterator<Item = &'a str>,
) -> std::collections::BTreeMap<String, String> {
    let mut names = std::collections::BTreeMap::new();
    let Ok(records) = mir.records() else {
        return names;
    };
    let placed: BTreeSet<&str> = placed.collect();
    for r in references {
        let key = r.form.to_string();
        if !placed.contains(key.as_str()) {
            continue;
        }
        if let Ok(Some(base)) = records.base_object(&r.base)
            && let Some(name) = base.name.filter(|n| !n.trim().is_empty())
        {
            names.insert(key, name);
        }
    }
    names
}

/// The composer's options of a map.
pub(crate) fn options(settings: &Backdrop) -> backdrop::Options {
    backdrop::Options {
        chunk_size: settings.chunk_size as u16,
        fade: settings.fade,
        lower_dim: settings.lower_level_dim as f32,
        lower_desaturate: settings.lower_level_desaturate as f32,
        ..backdrop::Options::default()
    }
}

/// The slicer's statics as planes; `None` when nothing was painted.
pub(crate) fn statics_planes(statics: &map_slicer::BackdropStatics) -> Option<backdrop::Planes> {
    (statics.width > 0 && statics.height > 0).then(|| backdrop::Planes {
        origin: statics.origin,
        width: statics.width,
        height: statics.height,
        colour: statics.colour.clone(),
        depth: statics.depth.clone(),
        fade: statics.fade.clone(),
    })
}

/// The ground image as planes (depth 0, no fade); `None` when it paints
/// nothing.
pub(crate) fn ground_planes(ground: &map_terrain::GroundImage) -> Option<backdrop::Planes> {
    ground
        .indexed
        .iter()
        .any(|c| *c != 0)
        .then(|| backdrop::Planes {
            origin: ground.origin,
            width: ground.width,
            height: ground.height,
            colour: ground.indexed.clone(),
            depth: Vec::new(),
            fade: Vec::new(),
        })
}

/// The hex a painted pixel belongs to: an upright pixel its depth's, a
/// floor pixel the hex under it.
fn pixel_hex(grid: HexGrid, planes: &backdrop::Planes, at: usize) -> Option<i32> {
    match planes.depth.get(at).copied().unwrap_or(0) {
        0 => {
            let width = planes.width as usize;
            let x = planes.origin[0] + (at % width) as i32;
            let y = planes.origin[1] + (at / width) as i32;
            grid.pick_hex([x, y])
        }
        d => Some(i32::from(d) - 1),
    }
}

/// Clears every painted pixel whose hex is not in `keep` (40,000 entries):
/// a district draws its own region and the margin past it, nothing more.
/// Returns the pixels cleared.
pub(crate) fn keep_context(planes: &mut backdrop::Planes, keep: &[bool]) -> u64 {
    let grid = HexGrid::default();
    let mut cleared = 0;
    for at in 0..planes.colour.len() {
        if planes.colour[at] == 0 {
            continue;
        }
        let kept = pixel_hex(grid, planes, at)
            .and_then(|h| usize::try_from(h).ok())
            .and_then(|h| keep.get(h).copied())
            .unwrap_or(false);
        if !kept {
            planes.colour[at] = 0;
            if let Some(d) = planes.depth.get_mut(at) {
                *d = 0;
            }
            if let Some(f) = planes.fade.get_mut(at) {
                *f = 0;
            }
            cleared += 1;
        }
    }
    cleared
}

/// One painted elevation of a map, ready to compose.
pub(crate) struct Painted {
    pub(crate) elevation: u8,
    pub(crate) ground: Option<backdrop::Planes>,
    pub(crate) statics: Option<backdrop::Planes>,
}

/// The finished planes of a map's elevations, by elevation (`None` where
/// nothing was painted).
pub(crate) type Finished = Vec<(u8, Option<backdrop::Planes>)>;

/// Composes and writes the backdrop of `stem` (`maps/<stem>.bkd` and its
/// chunks): elevations lowest first, each finished one the lower context
/// of the next when `lower_level_dim` is above 0. Returns the report and
/// the finished planes by elevation (`None` where nothing was painted).
pub(crate) fn compose(
    layer: &mut emit::ModLayer,
    stem: &str,
    palette_file: &[u8],
    mut elevations: Vec<Painted>,
    settings: &Backdrop,
) -> Result<(backdrop::Report, Finished), ConvertError> {
    let options = options(settings);
    elevations.sort_by_key(|e| e.elevation);
    let with_context = settings.lower_level_dim > 0.0 && elevations.len() > 1;
    let table = if with_context {
        let palette = vault_formats::Palette::parse(palette_file).map_err(stage)?;
        Some(
            backdrop::lower_table(&palette, options.lower_dim, options.lower_desaturate)
                .map_err(|e| stage(format!("{stem}: {e}")))?,
        )
    } else {
        None
    };
    // Each elevation composed once here for the next one's context; the
    // writer composes the same inputs again, to the same planes.
    let mut finished: Finished = Vec::new();
    for e in &elevations {
        let lower = if with_context {
            finished.iter().rev().find_map(|(_, p)| p.as_ref())
        } else {
            None
        };
        let input = backdrop::ElevationInput {
            elevation: e.elevation,
            ground: e.ground.as_ref(),
            statics: e.statics.as_ref(),
            lower,
        };
        let done = backdrop::compose(&input, table.as_ref(), &options)
            .map_err(|err| stage(format!("{stem}: {err}")))?;
        finished.push((e.elevation, done.map(|c| c.planes)));
    }
    let mut inputs = Vec::new();
    for (k, e) in elevations.iter().enumerate() {
        let lower = if with_context {
            finished[..k].iter().rev().find_map(|(_, p)| p.as_ref())
        } else {
            None
        };
        inputs.push(backdrop::ElevationInput {
            elevation: e.elevation,
            ground: e.ground.as_ref(),
            statics: e.statics.as_ref(),
            lower,
        });
    }
    let report = backdrop::compose_and_write(layer, stem, palette_file, &inputs, &options)
        .map_err(|err| stage(format!("{stem}: {err}")))?;
    Ok((report, finished))
}

/// The map as the engine draws it over a painted elevation: the floor
/// pixels (depth 0), then hex by hex the objects on that hex (bottom-centre
/// at the hex centre plus shift and displacement) and the upright pixels
/// standing on it. In map screen space over [`map_terrain::Ground::bounds`],
/// as `map::compose_preview`. Wall blockers are never drawn.
pub(crate) fn preview(
    planes: Option<&backdrop::Planes>,
    art: &[map_slicer::ArtImage],
    placements: &[map_slicer::Placement],
) -> (Vec<u8>, u32, u32) {
    let (origin, width, height) = map_terrain::Ground::bounds();
    let mut canvas = vec![0u8; width as usize * height as usize];
    let put = |canvas: &mut Vec<u8>, x: i64, y: i64, c: u8| {
        let (cx, cy) = (x - i64::from(origin[0]), y - i64::from(origin[1]));
        if c != 0 && cx >= 0 && cy >= 0 && cx < i64::from(width) && cy < i64::from(height) {
            canvas[(cy * i64::from(width) + cx) as usize] = c;
        }
    };
    // Upright pixels by hex, in pixel order.
    let mut upright: Vec<(u16, usize)> = Vec::new();
    if let Some(p) = planes {
        let w = p.width as usize;
        for (at, c) in p.colour.iter().enumerate() {
            if *c == 0 {
                continue;
            }
            match p.depth.get(at).copied().unwrap_or(0) {
                0 => put(
                    &mut canvas,
                    i64::from(p.origin[0]) + (at % w) as i64,
                    i64::from(p.origin[1]) + (at / w) as i64,
                    *c,
                ),
                d => upright.push((d, at)),
            }
        }
    }
    upright.sort_unstable();
    let grid = HexGrid::default();
    let mut order: Vec<&map_slicer::Placement> = placements.iter().collect();
    order.sort_by_key(|p| p.hex);
    let mut next = 0usize;
    let mut draw_upright_to = |canvas: &mut Vec<u8>, hex: i64| {
        // Every upright pixel standing on a hex up to `hex`.
        let Some(p) = planes else { return };
        let w = p.width as usize;
        while next < upright.len() && i64::from(upright[next].0) - 1 <= hex {
            let at = upright[next].1;
            put(
                canvas,
                i64::from(p.origin[0]) + (at % w) as i64,
                i64::from(p.origin[1]) + (at / w) as i64,
                p.colour[at],
            );
            next += 1;
        }
    };
    for placement in order {
        draw_upright_to(&mut canvas, i64::from(placement.hex) - 1);
        let Some(art) = art.get(placement.art) else {
            continue;
        };
        let Ok(centre) = grid.hex_center(placement.hex) else {
            continue;
        };
        let x = centre[0] + i64::from(art.shift[0]) + i64::from(placement.displacement[0]);
        let bottom = centre[1] + i64::from(art.shift[1]) + i64::from(placement.displacement[1]);
        let left = x - i64::from(art.width / 2);
        let top = bottom - i64::from(art.height) + 1;
        for row in 0..i64::from(art.height) {
            for column in 0..i64::from(art.width) {
                let pixel = art.pixels[(row * i64::from(art.width) + column) as usize];
                put(&mut canvas, left + column, top + row, pixel);
            }
        }
    }
    draw_upright_to(&mut canvas, i64::MAX);
    (canvas, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes(origin: [i32; 2], width: u32, height: u32) -> backdrop::Planes {
        backdrop::Planes::blank(origin, width, height)
    }

    #[test]
    fn a_district_keeps_only_its_context_hexes() {
        let grid = HexGrid::default();
        let a = grid.hex_center(20_100).unwrap();
        let b = grid.hex_center(20_150).unwrap();
        let origin = [a[0].min(b[0]) as i32 - 4, a[1].min(b[1]) as i32 - 4];
        let width = (a[0].max(b[0]) - a[0].min(b[0])) as u32 + 9;
        let height = (a[1].max(b[1]) - a[1].min(b[1])) as u32 + 9;
        let mut p = planes(origin, width, height);
        let at = |c: [i64; 2]| {
            ((c[1] as i32 - origin[1]) as usize) * width as usize
                + (c[0] as i32 - origin[0]) as usize
        };
        // A floor pixel at each hex centre, and an upright pixel of hex
        // 20,150 drawn over hex 20,100's centre's neighbour.
        p.colour[at(a)] = 5;
        p.colour[at(b)] = 6;
        let up = at([a[0] + 1, a[1]]);
        p.colour[up] = 7;
        p.depth[up] = 20_151;
        p.fade[up] = 1;
        let mut keep = vec![false; 40_000];
        keep[20_100] = true;
        let cleared = keep_context(&mut p, &keep);
        assert_eq!(cleared, 2);
        assert_eq!(p.colour[at(a)], 5);
        assert_eq!(p.colour[at(b)], 0);
        assert_eq!((p.colour[up], p.depth[up], p.fade[up]), (0, 0, 0));
    }

    #[test]
    fn the_preview_sorts_upright_pixels_by_their_hex() {
        let grid = HexGrid::default();
        let hex = 20_100;
        let c = grid.hex_center(hex).unwrap();
        let mut p = planes([c[0] as i32, c[1] as i32 - 2], 1, 3);
        // Floor at the top pixel, then two upright pixels: one of a hex
        // before the object's (drawn under it), one after (over it).
        p.colour = vec![3, 4, 5];
        p.depth = vec![0, hex as u16, hex as u16 + 2];
        let art = vec![map_slicer::ArtImage {
            category: map_slicer::ArtCategory::Scenery,
            width: 1,
            height: 3,
            pixels: vec![9, 9, 9],
            shift: [0, 0],
            source: "s".into(),
        }];
        let placements = vec![map_slicer::Placement {
            art: 0,
            hex,
            displacement: [0, 0],
            role: map_slicer::Role::Scenery,
            reference: "r".into(),
            blocking: true,
            run: None,
        }];
        let (canvas, width, _) = preview(Some(&p), &art, &placements);
        let (origin, _, _) = map_terrain::Ground::bounds();
        let px = |x: i64, y: i64| {
            canvas[((y - i64::from(origin[1])) * i64::from(width) + x - i64::from(origin[0]))
                as usize]
        };
        // The object covers every pixel but the last, which stands later.
        assert_eq!(px(c[0], c[1] - 2), 9);
        assert_eq!(px(c[0], c[1] - 1), 9);
        assert_eq!(px(c[0], c[1]), 5);
    }
}
