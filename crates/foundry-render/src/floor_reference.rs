//! The floor reference `z_ref(x, y)` of a painted elevation: a smooth,
//! continuous height field of its walkable surface that Target B's
//! flattened floorplates subtract from every rendered vertex before the
//! oblique projection (`map_slicer::FloorMode::NavmeshFlat`), and that the
//! ground image is flattened against (`map_terrain::GroundPaint`).
//!
//! **Lattice.** Nodes on the multiples of `cell_size` source units over the
//! walkable triangles' footprint plus `reach` and four cells all round
//! (widened while the lattice would exceed [`MAX_REFERENCE_NODES`]). A
//! surface that bends between nodes (a ramp's foot off the lattice) is
//! followed to within the bend's slope change times a quarter cell. The field between nodes is
//! piecewise linear: lattice cell `(i, j)` is split along its diagonal from
//! node `(i, j)` to node `(i + 1, j + 1)` into two triangles, each
//! interpolated linearly. So the field is continuous everywhere, exactly
//! linear on each lattice triangle, and an affine surface (a flat floor, a
//! straight ramp) is reproduced exactly wherever its nodes are fixed by it.
//! Off the lattice a point takes the field at the nearest lattice point
//! (its coordinates clamped), which is continuous too.
//!
//! **Fixed nodes.** A node lies on the mesh when its point is inside a
//! walkable triangle's footprint or within half a cell of it (so a walkway
//! one cell wide still fixes its nodes); it takes that triangle's height at
//! the nearest point of the footprint. **Overlap rule:** where two walkable
//! surfaces of the elevation overlap in plan (a ramp or deck passing over a
//! floor), the *lowest* fixes the node, as the local floor of the ceiling
//! cut does: the upper surface then stands above the plane as upright
//! geometry (a bridge), never the other way round. Where the overlapping
//! surface runs on past the lower one, the field climbs to it over one cell:
//! steep, but continuous.
//!
//! **Far nodes.** Nodes farther than `reach` from every mesh node (by a
//! chamfer distance on the lattice) are fixed to the *far height*: the
//! caller's far field at the node (the terrain, on an exterior's ground
//! level), else [`FloorReferenceOptions::fallback`] (the band's floor).
//! With neither they stay free.
//!
//! **Free nodes** (between the mesh and the far nodes, under walls, props
//! and every navmesh hole) start at the height of the nearest fixed node and
//! are then relaxed toward the discrete harmonic interpolant of the fixed
//! ones (each free node the mean of its lattice neighbours, Gauss-Seidel
//! with over-relaxation, [`FloorReferenceOptions::relax_iterations`] sweeps
//! in row-major order; at the lattice edge only the neighbours that exist
//! count). A wall standing between floors at two heights therefore lies on
//! a smooth ramp between them instead of a tear, and the field fades
//! smoothly from the navmesh to the far heights over the reach.
//!
//! **Slope limit.** Every node off the mesh is finally held between the
//! highest cone under and the lowest cone over the mesh nodes
//! ([`FloorReferenceOptions::max_slope`], by the same chamfer distance;
//! where two mesh regions are closer than the limit allows, between them),
//! so the field never climbs or falls away from the walkable ground faster
//! than the limit, whatever the far heights say. The far nodes are held
//! before the fill too, so the fill stays inside the cones.
//!
//! **Fallback.** With no usable triangle the field is the constant fallback
//! (0 without one). Every height the field returns is finite. Only IEEE
//! basic operations are used and every loop runs in a fixed order, so the
//! field is the same on every machine.

/// Most nodes a reference lattice holds; a finer `cell_size` is widened.
pub const MAX_REFERENCE_NODES: usize = 1 << 21;
/// Over-relaxation factor of the harmonic fill.
const OMEGA: f64 = 1.85;

/// How [`FloorReference::from_triangles`] builds the field (module notes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorReferenceOptions {
    /// Lattice spacing in source units (default 64).
    pub cell_size: f32,
    /// How far (source units) the navmesh's own heights carry before the
    /// far heights take over (default 512).
    pub reach: f32,
    /// The far height without a far field, and the field's value with no
    /// triangle at all (the band's floor). `None`: far nodes stay free.
    pub fallback: Option<f32>,
    /// Gauss-Seidel sweeps of the harmonic fill (default 600).
    pub relax_iterations: u32,
    /// The steepest the field may climb or fall away from the walkable
    /// mesh, height per unit of distance (default 0.5): every node off the
    /// mesh is held within `max_slope` times its distance of every mesh
    /// node, so a far field that lies far below or above the walkable
    /// ground (land left at a default height under a town built on it)
    /// cannot drag geometry beyond the navmesh's edge up or down the
    /// screen. `None`: no limit.
    pub max_slope: Option<f32>,
}

impl Default for FloorReferenceOptions {
    fn default() -> Self {
        FloorReferenceOptions {
            cell_size: 64.0,
            reach: 512.0,
            fallback: None,
            relax_iterations: 600,
            max_slope: Some(0.5),
        }
    }
}

/// The smooth floor reference of one elevation (module notes).
#[derive(Debug, Clone, PartialEq)]
pub struct FloorReference {
    /// Source `(x, y)` of node `(0, 0)`.
    pub origin: [f32; 2],
    /// Node spacing in source units, positive.
    pub cell_size: f32,
    /// Nodes along x and y (each at least 1).
    pub columns: u32,
    pub rows: u32,
    /// `columns * rows` node heights, row-major, rows growing north (+y);
    /// all finite.
    pub heights: Vec<f32>,
    /// Per node: fixed by the walkable mesh.
    pub on_mesh: Vec<bool>,
}

impl FloorReference {
    /// The constant field `z`.
    pub fn constant(z: f32) -> FloorReference {
        FloorReference {
            origin: [0.0, 0.0],
            cell_size: 1.0,
            columns: 1,
            rows: 1,
            heights: vec![if z.is_finite() { z } else { 0.0 }],
            on_mesh: vec![false],
        }
    }

    /// The field of walkable triangles (corners `[x, y, z]`) with no far
    /// field (module notes). Triangles with a non-finite corner or no
    /// horizontal area are ignored.
    pub fn from_triangles(
        triangles: &[[[f32; 3]; 3]],
        options: &FloorReferenceOptions,
    ) -> FloorReference {
        Self::build(triangles, options, None)
    }

    /// [`FloorReference::from_triangles`] with a far field: the height far
    /// from the navmesh at a source point (the terrain), `None` where it has
    /// none (the fallback then holds there).
    pub fn from_triangles_with(
        triangles: &[[[f32; 3]; 3]],
        options: &FloorReferenceOptions,
        far: &dyn Fn(f32, f32) -> Option<f32>,
    ) -> FloorReference {
        Self::build(triangles, options, Some(far))
    }

    fn build(
        triangles: &[[[f32; 3]; 3]],
        options: &FloorReferenceOptions,
        far: Option<&dyn Fn(f32, f32) -> Option<f32>>,
    ) -> FloorReference {
        let fallback = options.fallback.filter(|z| z.is_finite());
        let usable: Vec<[[f64; 3]; 3]> = triangles
            .iter()
            .filter(|t| t.iter().flatten().all(|c| c.is_finite()))
            .map(|t| t.map(|p| p.map(f64::from)))
            .filter(|t| twice_area(t).abs() > 1.0e-6)
            .collect();
        if usable.is_empty() {
            return FloorReference::constant(fallback.unwrap_or(0.0));
        }
        let reach = if options.reach.is_finite() {
            f64::from(options.reach.max(0.0))
        } else {
            0.0
        };
        let mut cell = if options.cell_size.is_finite() {
            f64::from(options.cell_size.max(1.0))
        } else {
            64.0
        };
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for t in &usable {
            for p in t {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        // Four cells past the reach, so the far ring exists.
        let margin = reach + 4.0 * cell;
        let lo = [lo[0] - margin, lo[1] - margin];
        let hi = [hi[0] + margin, hi[1] + margin];
        // Nodes on multiples of the cell, so the lattice does not depend on
        // where the triangles happen to end (and round coordinates, where
        // surfaces often bend, are nodes).
        let (mut columns, mut rows, mut start);
        loop {
            start = [(lo[0] / cell).floor() * cell, (lo[1] / cell).floor() * cell];
            columns = ((hi[0] - start[0]) / cell).ceil() as usize + 1;
            rows = ((hi[1] - start[1]) / cell).ceil() as usize + 1;
            if columns.saturating_mul(rows) <= MAX_REFERENCE_NODES {
                break;
            }
            cell *= 2.0;
        }
        let origin = [start[0] as f32, start[1] as f32];
        let (ox, oy) = (f64::from(origin[0]), f64::from(origin[1]));
        let n = columns * rows;
        let mut heights = vec![f64::NAN; n];
        let tolerance = 0.5 * cell;
        // Inside a footprint first; then, for nodes still empty, within
        // half a cell of one (so a narrow walkway fixes its nodes).
        for pass in [0.0, tolerance] {
            let before = heights.clone();
            for t in &usable {
                let (mut tlo, mut thi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
                for p in t {
                    for k in 0..2 {
                        tlo[k] = tlo[k].min(p[k]);
                        thi[k] = thi[k].max(p[k]);
                    }
                }
                let c0 = ((tlo[0] - pass - ox) / cell).ceil().max(0.0) as usize;
                let c1 = ((thi[0] + pass - ox) / cell).floor();
                let r0 = ((tlo[1] - pass - oy) / cell).ceil().max(0.0) as usize;
                let r1 = ((thi[1] + pass - oy) / cell).floor();
                if c1 < 0.0 || r1 < 0.0 {
                    continue;
                }
                let c1 = (c1 as usize).min(columns - 1);
                let r1 = (r1 as usize).min(rows - 1);
                for row in r0..=r1 {
                    for column in c0..=c1 {
                        let at = row * columns + column;
                        if !before[at].is_nan() {
                            continue;
                        }
                        let x = ox + column as f64 * cell;
                        let y = oy + row as f64 * cell;
                        if let Some(z) = height_near(t, x, y, pass) {
                            let slot = &mut heights[at];
                            if slot.is_nan() || z < *slot {
                                *slot = z;
                            }
                        }
                    }
                }
            }
        }
        let on_mesh: Vec<bool> = heights.iter().map(|h| !h.is_nan()).collect();
        // Chamfer distance (in cells, 1 and sqrt 2 steps) to the nearest
        // mesh node, carrying that node's height as the first guess.
        let mut distance = vec![f64::INFINITY; n];
        let mut guess = vec![f64::NAN; n];
        for k in 0..n {
            if on_mesh[k] {
                distance[k] = 0.0;
                guess[k] = heights[k];
            }
        }
        let diagonal = std::f64::consts::SQRT_2;
        let relax = |distance: &mut [f64], guess: &mut [f64], at: usize, from: usize, step: f64| {
            let d = distance[from] + step;
            if d < distance[at] {
                distance[at] = d;
                guess[at] = guess[from];
            }
        };
        for row in 0..rows {
            for column in 0..columns {
                let at = row * columns + column;
                if column > 0 {
                    relax(&mut distance, &mut guess, at, at - 1, 1.0);
                }
                if row > 0 {
                    relax(&mut distance, &mut guess, at, at - columns, 1.0);
                    if column > 0 {
                        relax(&mut distance, &mut guess, at, at - columns - 1, diagonal);
                    }
                    if column + 1 < columns {
                        relax(&mut distance, &mut guess, at, at - columns + 1, diagonal);
                    }
                }
            }
        }
        for row in (0..rows).rev() {
            for column in (0..columns).rev() {
                let at = row * columns + column;
                if column + 1 < columns {
                    relax(&mut distance, &mut guess, at, at + 1, 1.0);
                }
                if row + 1 < rows {
                    relax(&mut distance, &mut guess, at, at + columns, 1.0);
                    if column + 1 < columns {
                        relax(&mut distance, &mut guess, at, at + columns + 1, diagonal);
                    }
                    if column > 0 {
                        relax(&mut distance, &mut guess, at, at + columns - 1, diagonal);
                    }
                }
            }
        }
        // The slope limit's envelopes: the lowest cone over the mesh nodes
        // and the highest cone under them.
        let slope = options
            .max_slope
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map(|s| f64::from(s) * cell);
        let envelope = slope.map(|k| {
            let mut upper: Vec<f64> = (0..n)
                .map(|i| {
                    if on_mesh[i] {
                        heights[i]
                    } else {
                        f64::INFINITY
                    }
                })
                .collect();
            let mut lower: Vec<f64> = (0..n)
                .map(|i| {
                    if on_mesh[i] {
                        heights[i]
                    } else {
                        f64::NEG_INFINITY
                    }
                })
                .collect();
            let steps: [(i64, i64, f64); 4] = [
                (-1, 0, 1.0),
                (0, -1, 1.0),
                (-1, -1, diagonal),
                (1, -1, diagonal),
            ];
            for pass in 0..2 {
                for r in 0..rows {
                    for c in 0..columns {
                        let (row, column) = if pass == 0 {
                            (r, c)
                        } else {
                            (rows - 1 - r, columns - 1 - c)
                        };
                        let at = row * columns + column;
                        for (dc, dr, step) in steps {
                            let (dc, dr) = if pass == 0 { (dc, dr) } else { (-dc, -dr) };
                            let (fc, fr) = (column as i64 + dc, row as i64 + dr);
                            if fc < 0 || fr < 0 || fc >= columns as i64 || fr >= rows as i64 {
                                continue;
                            }
                            let from = fr as usize * columns + fc as usize;
                            upper[at] = upper[at].min(upper[from] + k * step);
                            lower[at] = lower[at].max(lower[from] - k * step);
                        }
                    }
                }
            }
            (upper, lower)
        });
        let limit = |at: usize, h: f64| -> f64 {
            match &envelope {
                Some((upper, lower)) if !on_mesh[at] => {
                    let (a, b) = (upper[at].min(lower[at]), upper[at].max(lower[at]));
                    if a.is_finite() && b.is_finite() {
                        h.clamp(a, b)
                    } else {
                        h
                    }
                }
                _ => h,
            }
        };
        // Fixed: the mesh, and the far nodes.
        let reach_cells = reach / cell;
        let mut fixed = on_mesh.clone();
        for row in 0..rows {
            for column in 0..columns {
                let at = row * columns + column;
                if on_mesh[at] {
                    continue;
                }
                if distance[at] > reach_cells {
                    let (x, y) = (ox + column as f64 * cell, oy + row as f64 * cell);
                    let far_z = far
                        .and_then(|f| f(x as f32, y as f32))
                        .filter(|z| z.is_finite())
                        .or(fallback);
                    if let Some(z) = far_z {
                        heights[at] = limit(at, f64::from(z));
                        fixed[at] = true;
                        continue;
                    }
                }
                heights[at] = limit(at, guess[at]);
            }
        }
        // Harmonic fill of the free nodes.
        if fixed.iter().any(|f| !f) {
            for _ in 0..options.relax_iterations {
                for row in 0..rows {
                    for column in 0..columns {
                        let at = row * columns + column;
                        if fixed[at] {
                            continue;
                        }
                        let mut sum = 0.0;
                        let mut count = 0.0;
                        if column > 0 {
                            sum += heights[at - 1];
                            count += 1.0;
                        }
                        if column + 1 < columns {
                            sum += heights[at + 1];
                            count += 1.0;
                        }
                        if row > 0 {
                            sum += heights[at - columns];
                            count += 1.0;
                        }
                        if row + 1 < rows {
                            sum += heights[at + columns];
                            count += 1.0;
                        }
                        if count > 0.0 {
                            let mean = sum / count;
                            heights[at] += OMEGA * (mean - heights[at]);
                        }
                    }
                }
            }
        }
        for (at, h) in heights.iter_mut().enumerate() {
            *h = limit(at, *h);
        }
        FloorReference {
            origin,
            cell_size: cell as f32,
            columns: columns as u32,
            rows: rows as u32,
            heights: heights
                .iter()
                .map(|h| if h.is_finite() { *h as f32 } else { 0.0 })
                .collect(),
            on_mesh,
        }
    }

    /// Whether the grid matches its size and every value is finite.
    pub fn validate(&self) -> Result<(), String> {
        let n = self.columns as usize * self.rows as usize;
        if self.columns == 0 || self.rows == 0 || self.heights.len() != n {
            return Err(format!(
                "floor reference holds {} heights for {} by {} nodes",
                self.heights.len(),
                self.columns,
                self.rows
            ));
        }
        if self.on_mesh.len() != n {
            return Err("floor reference on_mesh does not match its nodes".into());
        }
        if !(self.cell_size.is_finite() && self.cell_size > 0.0) {
            return Err("floor reference cell_size must be finite and positive".into());
        }
        if !self
            .heights
            .iter()
            .chain(&self.origin)
            .all(|v| v.is_finite())
        {
            return Err("floor reference heights and origin must be finite".into());
        }
        Ok(())
    }

    /// Lattice coordinates `(u, v)` of a source point: node `(i, j)` is at
    /// `(i, j)`.
    pub fn lattice(&self, x: f64, y: f64) -> [f64; 2] {
        let c = f64::from(self.cell_size);
        [
            (x - f64::from(self.origin[0])) / c,
            (y - f64::from(self.origin[1])) / c,
        ]
    }

    /// The source point of lattice coordinates `(u, v)`.
    pub fn source(&self, u: f64, v: f64) -> [f64; 2] {
        let c = f64::from(self.cell_size);
        [
            f64::from(self.origin[0]) + u * c,
            f64::from(self.origin[1]) + v * c,
        ]
    }

    /// The field at source `(x, y)` (module notes); finite everywhere (the
    /// field at the nearest lattice point for a non-finite input).
    pub fn height(&self, x: f32, y: f32) -> f32 {
        self.height_f64(f64::from(x), f64::from(y)) as f32
    }

    /// [`FloorReference::height`] in double precision.
    pub fn height_f64(&self, x: f64, y: f64) -> f64 {
        let [u, v] = self.lattice(x, y);
        let (columns, rows) = (self.columns as usize, self.rows as usize);
        let clamp = |w: f64, n: usize| {
            if w.is_finite() {
                w.clamp(0.0, (n - 1) as f64)
            } else {
                0.0
            }
        };
        let (u, v) = (clamp(u, columns), clamp(v, rows));
        let i = (u.floor() as usize).min(columns.saturating_sub(2));
        let j = (v.floor() as usize).min(rows.saturating_sub(2));
        let at = |i: usize, j: usize| {
            let (i, j) = (i.min(columns - 1), j.min(rows - 1));
            f64::from(self.heights[j * columns + i])
        };
        let (fu, fv) = (u - i as f64, v - j as f64);
        let h00 = at(i, j);
        let h11 = at(i + 1, j + 1);
        if fu >= fv {
            let h10 = at(i + 1, j);
            h00 + fu * (h10 - h00) + fv * (h11 - h10)
        } else {
            let h01 = at(i, j + 1);
            h00 + fv * (h01 - h00) + fu * (h11 - h01)
        }
    }

    /// Whether the node nearest `(x, y)` was fixed by the walkable mesh.
    pub fn on_mesh_near(&self, x: f32, y: f32) -> bool {
        let [u, v] = self.lattice(f64::from(x), f64::from(y));
        if !(u.is_finite() && v.is_finite()) {
            return false;
        }
        let i = u.round().clamp(0.0, f64::from(self.columns - 1)) as usize;
        let j = v.round().clamp(0.0, f64::from(self.rows - 1)) as usize;
        self.on_mesh[j * self.columns as usize + i]
    }

    /// Whether the field is one affine function over the source box
    /// `[lo, hi]` (inside the lattice): then a triangle in it needs no
    /// split for the warp to be exact.
    pub fn is_affine_over(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        let (a, b) = (self.lattice(lo[0], lo[1]), self.lattice(hi[0], hi[1]));
        let (columns, rows) = (f64::from(self.columns), f64::from(self.rows));
        if self.columns == 1 && self.rows == 1 {
            return true;
        }
        if !(a.iter().chain(&b).all(|v| v.is_finite())
            && a[0] >= 0.0
            && a[1] >= 0.0
            && b[0] <= columns - 1.0
            && b[1] <= rows - 1.0)
        {
            return false;
        }
        let (i0, j0) = (a[0].floor() as usize, a[1].floor() as usize);
        let i1 = (b[0].ceil() as usize).min(self.columns as usize - 1);
        let j1 = (b[1].ceil() as usize).min(self.rows as usize - 1);
        let w = self.columns as usize;
        let h = |i: usize, j: usize| f64::from(self.heights[j * w + i]);
        let base = h(i0, j0);
        let du = if i1 > i0 { h(i0 + 1, j0) - base } else { 0.0 };
        let dv = if j1 > j0 { h(i0, j0 + 1) - base } else { 0.0 };
        for j in j0..=j1 {
            for i in i0..=i1 {
                let expected = base + du * (i - i0) as f64 + dv * (j - j0) as f64;
                if (h(i, j) - expected).abs() > 1.0e-3 {
                    return false;
                }
            }
        }
        true
    }
}

fn twice_area(t: &[[f64; 3]; 3]) -> f64 {
    (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0])
}

/// The height of triangle `t` at the point of its footprint nearest
/// `(x, y)`, when that point lies within `tolerance`.
fn height_near(t: &[[f64; 3]; 3], x: f64, y: f64, tolerance: f64) -> Option<f64> {
    let d = twice_area(t);
    let bary = |x: f64, y: f64| {
        let w0 = ((t[1][0] - x) * (t[2][1] - y) - (t[1][1] - y) * (t[2][0] - x)) / d;
        let w1 = ((t[2][0] - x) * (t[0][1] - y) - (t[2][1] - y) * (t[0][0] - x)) / d;
        [w0, w1, 1.0 - w0 - w1]
    };
    let at = |w: [f64; 3]| w[0] * t[0][2] + w[1] * t[1][2] + w[2] * t[2][2];
    let w = bary(x, y);
    if w.iter().all(|v| *v >= -1.0e-9) {
        return Some(at(w));
    }
    // The nearest point on the three edges.
    let mut best: Option<(f64, [f64; 2])> = None;
    for k in 0..3 {
        let (a, b) = (t[k], t[(k + 1) % 3]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let length2 = ex * ex + ey * ey;
        let s = if length2 > 0.0 {
            (((x - a[0]) * ex + (y - a[1]) * ey) / length2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = [a[0] + s * ex, a[1] + s * ey];
        let d2 = (p[0] - x).powi(2) + (p[1] - y).powi(2);
        if best.is_none_or(|(bd, _)| d2 < bd) {
            best = Some((d2, p));
        }
    }
    let (d2, p) = best?;
    (d2 <= tolerance * tolerance).then(|| {
        let w = bary(p[0], p[1]).map(|v| v.max(0.0));
        let sum = w[0] + w[1] + w[2];
        at(w.map(|v| v / sum))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square from `x0` to `x1` (y from 0 to 1000) at height `z(x, y)`.
    fn patch(x0: f32, x1: f32, z: impl Fn(f32, f32) -> f32) -> Vec<[[f32; 3]; 3]> {
        let p = |x: f32, y: f32| [x, y, z(x, y)];
        let mut out = Vec::new();
        let step = (x1 - x0) / 4.0;
        for i in 0..4 {
            for j in 0..4 {
                let (x, y) = (x0 + i as f32 * step, j as f32 * 250.0);
                out.push([p(x, y), p(x + step, y), p(x + step, y + 250.0)]);
                out.push([p(x, y), p(x + step, y + 250.0), p(x, y + 250.0)]);
            }
        }
        out
    }

    fn options() -> FloorReferenceOptions {
        FloorReferenceOptions {
            cell_size: 50.0,
            reach: 400.0,
            fallback: Some(-20.0),
            relax_iterations: 600,
            max_slope: Some(0.5),
        }
    }

    #[test]
    fn a_ramp_is_reproduced_exactly_and_the_field_is_continuous() {
        let field = FloorReference::from_triangles(&patch(0.0, 1000.0, |x, _| 0.3 * x), &options());
        assert!(field.validate().is_ok());
        for (x, y) in [(100.0, 500.0), (333.0, 777.0), (999.0, 1.0)] {
            let h = field.height(x, y);
            assert!((h - 0.3 * x).abs() < 1.0e-2, "{x}, {y}: {h}");
        }
        // Continuous: a fine walk across the whole field never jumps more
        // than the steepest slope allows.
        let mut last = field.height(-1000.0, 500.0);
        let mut x = -1000.0;
        while x < 2500.0 {
            x += 5.0;
            let h = field.height(x, 520.0);
            assert!((h - last).abs() < 5.0, "{x}: {last} -> {h}");
            last = h;
        }
    }

    #[test]
    fn a_wall_between_two_floors_lies_on_a_smooth_ramp_and_far_ground_takes_the_fallback() {
        // Low floor west of x = 400, high floor east of x = 600, a gap (a
        // wall) between.
        let mut t = patch(0.0, 400.0, |_, _| 0.0);
        t.extend(patch(600.0, 1000.0, |_, _| 200.0));
        let field = FloorReference::from_triangles(&t, &options());
        let at = |x: f32| field.height(x, 500.0);
        assert!(at(200.0).abs() < 1.0e-3);
        assert!((at(800.0) - 200.0).abs() < 1.0e-3);
        // Across the gap: between the two, rising monotonically, no step
        // bigger than a smooth ramp's.
        let mut last = at(400.0);
        for k in 1..=20 {
            let h = at(400.0 + 10.0 * k as f32);
            assert!(h >= last - 1.0e-3 && h - last < 25.0, "{k}: {last} -> {h}");
            last = h;
        }
        assert!(at(500.0) > 50.0 && at(500.0) < 150.0, "{}", at(500.0));
        // Far away: the fallback.
        assert!((field.height(-600.0, 500.0) + 20.0).abs() < 1.0e-3);
        assert!((field.height(5000.0, 5000.0) + 20.0).abs() < 1.0e-3);
        // A far field (terrain) wins over the fallback where it answers.
        let with =
            FloorReference::from_triangles_with(&t, &options(), &|x, _| (x < 0.0).then_some(-50.0));
        assert!((with.height(-600.0, 500.0) + 50.0).abs() < 1.0e-3);
        assert!((with.height(1600.0, 500.0) + 20.0).abs() < 1.0e-3);
    }

    #[test]
    fn a_far_field_far_below_is_held_by_the_slope_limit() {
        let t = patch(0.0, 1000.0, |_, _| 5000.0);
        let deep = |_: f32, _: f32| Some(0.0);
        let held = FloorReference::from_triangles_with(&t, &options(), &deep);
        // 300 units off the mesh at most 150 lower, and never a step.
        let h = held.height(1300.0, 500.0);
        assert!(h >= 5000.0 - 0.5 * 300.0 - 1.0, "{h}");
        let mut last = held.height(1000.0, 500.0);
        for k in 1..=60 {
            let now = held.height(1000.0 + 10.0 * k as f32, 500.0);
            assert!(
                (last - now).abs() <= 0.5 * 10.0 * 1.5 + 1.0,
                "{k}: {last} -> {now}"
            );
            last = now;
        }
        let free = FloorReference::from_triangles_with(
            &t,
            &FloorReferenceOptions {
                max_slope: None,
                ..options()
            },
            &deep,
        );
        assert!(free.height(1500.0, 500.0) < held.height(1500.0, 500.0) - 100.0);
    }

    #[test]
    fn overlapping_surfaces_keep_the_lowest_and_stay_continuous() {
        let mut t = patch(0.0, 1000.0, |_, _| 0.0);
        // A deck at 500 over the east half, running 300 past the floor.
        t.extend(patch(500.0, 1300.0, |_, _| 500.0));
        let field = FloorReference::from_triangles(&t, &options());
        assert!(
            field.height(700.0, 500.0).abs() < 1.0e-3,
            "the floor under it"
        );
        assert!((field.height(1200.0, 500.0) - 500.0).abs() < 1.0e-3);
        let (a, b) = (field.height(1000.0, 500.0), field.height(1050.0, 500.0));
        assert!(a.abs() < 1.0e-3 && (b - 500.0).abs() < 1.0e-3, "{a} {b}");
        let mid = field.height(1025.0, 500.0);
        assert!(mid > 100.0 && mid < 400.0, "climbs within one cell: {mid}");
    }

    #[test]
    fn empty_input_is_constant_and_the_build_is_deterministic() {
        let empty = FloorReference::from_triangles(&[], &options());
        assert_eq!(empty.height(1.0e5, -3.0), -20.0);
        assert_eq!(FloorReference::constant(7.0).height(1.0, 2.0), 7.0);
        assert!(FloorReference::constant(7.0).is_affine_over([0.0; 2], [5.0; 2]));
        let t = patch(0.0, 400.0, |x, y| 0.1 * x + 0.05 * y);
        let a = FloorReference::from_triangles(&t, &options());
        let b = FloorReference::from_triangles(&t, &options());
        assert_eq!(a, b);
        let (lo, hi) = ([50.0, 50.0], [350.0, 900.0]);
        for (x, y) in [(50.0, 50.0), (200.0, 425.0), (350.0, 900.0)] {
            assert!(
                (a.height(x, y) - (0.1 * x + 0.05 * y)).abs() < 1.0e-3,
                "{x} {y} {}",
                a.height(x, y)
            );
        }
        assert!(a.is_affine_over(lo, hi), "{:?}", a.lattice(50.0, 50.0));
        let wavy = FloorReference::from_triangles(
            &patch(0.0, 400.0, |x, _| if x < 200.0 { 0.0 } else { x - 200.0 }),
            &options(),
        );
        assert!(!wavy.is_affine_over([50.0, 50.0], [350.0, 900.0]));
        assert!(a.height(f32::NAN, 0.0).is_finite());
    }
}
