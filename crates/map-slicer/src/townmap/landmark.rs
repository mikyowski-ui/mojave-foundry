//! Who owns an entrance (module notes, "Who is outlined").

use std::collections::{BTreeMap, BTreeSet};

use super::{
    LAND_STRUCTURE, OUTLINE_MAX_PERIMETER_SHARE, OUTLINE_MIN_PIXELS, OUTLINE_WALL_ELONGATION,
    OWNER_AREA_FACTOR, OWNER_GENERIC_REPEATS, OWNER_MAX_SIDE_UNITS, OWNER_MIN_SIDE_UNITS,
    OWNER_REACH_UNITS, PERIMETER_BAND_PX, TownPiece, footprint, place,
};
use foundry_render::NO_INSTANCE;
use nif::StaticMesh;

/// A content fingerprint of a mesh (FNV-1a over its primitives' sizes and
/// vertex positions): equal meshes placed twice are one model.
fn fingerprint(mesh: &StaticMesh) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |v: u64| {
        for b in v.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(mesh.primitives.len() as u64);
    for p in &mesh.primitives {
        eat(p.positions.len() as u64);
        eat(p.indices.len() as u64);
        for v in &p.positions {
            for c in v {
                eat(u64::from(c.to_bits()));
            }
        }
    }
    h
}

/// The per-structure facts the outline rule reads.
pub(crate) struct Landmarks {
    /// Per piece: its structure, plan box and height range.
    pieces: Vec<(u32, [f32; 4], [f32; 2])>,
    /// Per structure: the most times one of its meshes is placed.
    repeats: BTreeMap<u32, usize>,
    /// Per structure: the plan area of the box of all its pieces.
    area: BTreeMap<u32, f32>,
    /// Per structure: its pixels (the pixels it mostly covers), and those
    /// in the footprint's outer band.
    pixels: BTreeMap<u32, usize>,
    band: BTreeMap<u32, usize>,
    /// Per structure: the principal axis of its pixels and the ratio of the
    /// larger to the smaller spread (its elongation in the picture).
    shape: BTreeMap<u32, ([f32; 2], f32)>,
}

impl Landmarks {
    pub(crate) fn new(
        pieces: &[TownPiece<'_>],
        owner: &[u32],
        footprint: &[bool],
        width: usize,
        height: usize,
    ) -> Landmarks {
        let mut by_address: BTreeMap<usize, u64> = BTreeMap::new();
        let keys: Vec<u64> = pieces
            .iter()
            .map(|p| {
                *by_address
                    .entry(std::ptr::from_ref(p.mesh) as usize)
                    .or_insert_with(|| fingerprint(p.mesh))
            })
            .collect();
        let mut placed: BTreeMap<u64, usize> = BTreeMap::new();
        for k in &keys {
            *placed.entry(*k).or_insert(0) += 1;
        }
        let mut repeats: BTreeMap<u32, usize> = BTreeMap::new();
        let mut boxes: BTreeMap<u32, [f32; 4]> = BTreeMap::new();
        let mut out = Vec::with_capacity(pieces.len());
        for (piece, key) in pieces.iter().zip(&keys) {
            let r = repeats.entry(piece.structure).or_insert(0);
            *r = (*r).max(placed[key]);
            let mut b = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            let mut z = [f32::INFINITY, f32::NEG_INFINITY];
            for primitive in &piece.mesh.primitives {
                for &v in &primitive.positions {
                    let q = place(&piece.transform, v);
                    if q.iter().all(|c| c.is_finite()) {
                        b = [
                            b[0].min(q[0]),
                            b[1].min(q[1]),
                            b[2].max(q[0]),
                            b[3].max(q[1]),
                        ];
                        z = [z[0].min(q[2]), z[1].max(q[2])];
                    }
                }
            }
            let s = boxes.entry(piece.structure).or_insert([
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ]);
            *s = [
                s[0].min(b[0]),
                s[1].min(b[1]),
                s[2].max(b[2]),
                s[3].max(b[3]),
            ];
            out.push((piece.structure, b, z));
        }
        let area = boxes
            .iter()
            .map(|(s, b)| (*s, ((b[2] - b[0]) * (b[3] - b[1])).max(0.0)))
            .collect();
        // The outer band: footprint pixels near its outside.
        let outside: Vec<bool> = footprint.iter().map(|f| !f).collect();
        let to_outside = footprint::squared_distance(&outside, width, height);
        let band2 = PERIMETER_BAND_PX * PERIMETER_BAND_PX;
        let (mut pixels, mut band) = (BTreeMap::new(), BTreeMap::new());
        // Moments per structure: x, y, xx, xy, yy.
        let mut moments: BTreeMap<u32, [f64; 5]> = BTreeMap::new();
        for (i, &o) in owner.iter().enumerate() {
            if o == NO_INSTANCE || o == LAND_STRUCTURE {
                continue;
            }
            *pixels.entry(o).or_insert(0usize) += 1;
            if footprint[i] && to_outside[i] <= band2 {
                *band.entry(o).or_insert(0usize) += 1;
            }
            let (x, y) = ((i % width) as f64, (i / width) as f64);
            let m = moments.entry(o).or_insert([0.0; 5]);
            *m = [m[0] + x, m[1] + y, m[2] + x * x, m[3] + x * y, m[4] + y * y];
        }
        let shape = moments
            .iter()
            .map(|(s, m)| {
                let n = pixels[s] as f64;
                let (mx, my) = (m[0] / n, m[1] / n);
                let (a, b, c) = (m[2] / n - mx * mx, m[3] / n - mx * my, m[4] / n - my * my);
                let mid = 0.5 * (a + c);
                let root = (0.25 * (a - c) * (a - c) + b * b).sqrt();
                let (l1, l2) = (mid + root, (mid - root).max(0.0));
                let ratio = if l2 > 1e-12 {
                    (l1 / l2).sqrt()
                } else {
                    f64::INFINITY
                };
                let theta = 0.5 * (2.0 * b).atan2(a - c);
                (*s, ([theta.cos() as f32, theta.sin() as f32], ratio as f32))
            })
            .collect();
        Landmarks {
            pieces: out,
            repeats,
            area,
            pixels,
            band,
            shape,
        }
    }

    /// The structures of `ids` that may be outlined; counts the drops
    /// (generic, a perimeter wall, too small).
    pub(crate) fn keep(
        &self,
        ids: impl Iterator<Item = u32>,
        drops: &mut [usize; 3],
    ) -> BTreeSet<u32> {
        let mut kept = BTreeSet::new();
        for s in ids.collect::<BTreeSet<u32>>() {
            let pixels = self.pixels.get(&s).copied().unwrap_or(0);
            let band = self.band.get(&s).copied().unwrap_or(0);
            if self.repeats.get(&s).copied().unwrap_or(0) >= OWNER_GENERIC_REPEATS {
                drops[0] += 1;
            } else if pixels < OUTLINE_MIN_PIXELS {
                drops[2] += 1;
            } else if band as f32 >= OUTLINE_MAX_PERIMETER_SHARE * pixels as f32
                && self.shape.get(&s).map_or(0.0, |v| v.1) >= OUTLINE_WALL_ELONGATION
            {
                drops[1] += 1;
            } else {
                kept.insert(s);
            }
        }
        kept
    }

    /// The structures owning an entrance at `anchor`: the candidates
    /// around it that [`Landmarks::keep`] keeps, of plan area at most
    /// [`OWNER_AREA_FACTOR`] times the smallest's.
    pub(crate) fn owners(&self, anchor: [f32; 3], drops: &mut [usize; 3]) -> BTreeSet<u32> {
        let r = OWNER_REACH_UNITS;
        let near = self.pieces.iter().filter(|(_, b, z)| {
            let side = (b[2] - b[0]).max(b[3] - b[1]);
            (OWNER_MIN_SIDE_UNITS..=OWNER_MAX_SIDE_UNITS).contains(&side)
                && anchor[0] >= b[0] - r
                && anchor[0] <= b[2] + r
                && anchor[1] >= b[1] - r
                && anchor[1] <= b[3] + r
                && anchor[2] >= z[0] - r
                && anchor[2] <= z[1] + r
        });
        let kept = self.keep(near.map(|(s, _, _)| *s), drops);
        let area = |s: &u32| self.area.get(s).copied().unwrap_or(f32::INFINITY);
        let smallest = kept.iter().map(area).fold(f32::INFINITY, f32::min);
        kept.into_iter()
            .filter(|s| area(s) <= OWNER_AREA_FACTOR * smallest)
            .collect()
    }

    /// The largest structure (most pixels in the whole picture; ties: the
    /// lower id) showing a pixel within `radius` of `centre`, with at least
    /// `min_pixels`: its principal axis and elongation.
    pub(crate) fn under(
        &self,
        owner: &[u32],
        width: usize,
        height: usize,
        centre: [f32; 2],
        radius: f32,
        min_pixels: usize,
    ) -> Option<([f32; 2], f32)> {
        let mut votes: BTreeMap<u32, usize> = BTreeMap::new();
        let (cx, cy) = (centre[0], centre[1]);
        let x0 = (cx - radius).floor().max(0.0) as usize;
        let y0 = (cy - radius).floor().max(0.0) as usize;
        let x1 = ((cx + radius).ceil().max(0.0) as usize).min(width);
        let y1 = ((cy + radius).ceil().max(0.0) as usize).min(height);
        for y in y0..y1 {
            for x in x0..x1 {
                let o = owner[y * width + x];
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                if o != NO_INSTANCE && o != LAND_STRUCTURE && d <= radius {
                    *votes.entry(o).or_insert(0) += 1;
                }
            }
        }
        let size = |s: &u32| self.pixels.get(s).copied().unwrap_or(0);
        let best = votes
            .keys()
            .max_by(|a, b| size(a).cmp(&size(b)).then(b.cmp(a)))
            .copied()?;
        if size(&best) < min_pixels {
            return None;
        }
        self.shape.get(&best).copied()
    }
}
