//! A height and colour grid of the land, as plain data: what the town map
//! renderer draws for terrain (`map_terrain::land_raster` fills it from the
//! land records; a test builds one by hand).

use nif::{Material, Primitive, StaticMesh};

/// Most samples a [`LandRaster`] may hold (2048 × 2048).
pub const MAX_RASTER_SAMPLES: usize = 1 << 22;

/// Land heights and colours on a regular grid in source space.
///
/// Sample `(i, j)` (column `i`, row `j`, row-major) stands at source
/// `(origin[0] + i · cell, origin[1] + j · cell)`; rows run north
/// (`+y`). A sample whose height is not finite is a hole: no triangle
/// touching it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct LandRaster {
    /// Source `(x, y)` of sample `(0, 0)`.
    pub origin: [f32; 2],
    /// Spacing in source units (positive).
    pub cell: f32,
    pub columns: usize,
    pub rows: usize,
    /// `columns · rows` heights (source `z`).
    pub heights: Vec<f32>,
    /// `columns · rows` colours: the land's own (texture layers times
    /// vertex colour), unshaded.
    pub rgb: Vec<[u8; 3]>,
}

impl LandRaster {
    /// Checks the sizes.
    pub fn validate(&self) -> Result<(), String> {
        let n = self.columns.saturating_mul(self.rows);
        if n > MAX_RASTER_SAMPLES {
            return Err(format!("land raster of {n} samples is too large"));
        }
        if self.heights.len() != n || self.rgb.len() != n {
            return Err(format!(
                "land raster {} x {} holds {} heights and {} colours",
                self.columns,
                self.rows,
                self.heights.len(),
                self.rgb.len()
            ));
        }
        if !(self.cell.is_finite() && self.cell > 0.0) || !self.origin.iter().all(|v| v.is_finite())
        {
            return Err("land raster origin and cell must be finite, cell positive".into());
        }
        Ok(())
    }

    /// The height at source `(x, y)`, bilinear; `None` outside or over a
    /// hole.
    pub fn height(&self, x: f32, y: f32) -> Option<f32> {
        if self.columns < 2 || self.rows < 2 {
            return None;
        }
        let u = (x - self.origin[0]) / self.cell;
        let v = (y - self.origin[1]) / self.cell;
        if !(u >= 0.0 && v >= 0.0) {
            return None;
        }
        let (i, j) = (u.floor() as usize, v.floor() as usize);
        if i + 1 >= self.columns || j + 1 >= self.rows {
            return None;
        }
        let (fu, fv) = (u - i as f32, v - j as f32);
        let h = |a: usize, b: usize| self.heights[b * self.columns + a];
        let value = h(i, j) * (1.0 - fu) * (1.0 - fv)
            + h(i + 1, j) * fu * (1.0 - fv)
            + h(i, j + 1) * (1.0 - fu) * fv
            + h(i + 1, j + 1) * fu * fv;
        value.is_finite().then_some(value)
    }

    /// The grid as a mesh in source space (identity placement): two
    /// triangles per cell, wound to face up, vertex colours, smooth
    /// normals, no texture. `None` when nothing is drawable.
    pub fn to_mesh(&self) -> Option<StaticMesh> {
        if self.validate().is_err() || self.columns < 2 || self.rows < 2 {
            return None;
        }
        let (c, r) = (self.columns, self.rows);
        let at = |i: usize, j: usize| j * c + i;
        let mut positions = Vec::with_capacity(c * r);
        let mut colors = Vec::with_capacity(c * r);
        let mut normals = Vec::with_capacity(c * r);
        for j in 0..r {
            for i in 0..c {
                let z = self.heights[at(i, j)];
                positions.push([
                    self.origin[0] + i as f32 * self.cell,
                    self.origin[1] + j as f32 * self.cell,
                    if z.is_finite() { z } else { 0.0 },
                ]);
                let rgb = self.rgb[at(i, j)];
                colors.push([
                    f32::from(rgb[0]) / 255.0,
                    f32::from(rgb[1]) / 255.0,
                    f32::from(rgb[2]) / 255.0,
                    1.0,
                ]);
                let h = |a: usize, b: usize| {
                    let z = self.heights[at(a, b)];
                    if z.is_finite() {
                        z
                    } else {
                        self.heights[at(i, j)]
                    }
                };
                let dx = (h((i + 1).min(c - 1), j) - h(i.saturating_sub(1), j))
                    / (self.cell * ((i + 1).min(c - 1) - i.saturating_sub(1)) as f32);
                let dy = (h(i, (j + 1).min(r - 1)) - h(i, j.saturating_sub(1)))
                    / (self.cell * ((j + 1).min(r - 1) - j.saturating_sub(1)) as f32);
                let n = [-dx, -dy, 1.0];
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                normals.push(if l.is_finite() && l > 0.0 {
                    [n[0] / l, n[1] / l, n[2] / l]
                } else {
                    [0.0, 0.0, 1.0]
                });
            }
        }
        let mut indices = Vec::new();
        for j in 0..r - 1 {
            for i in 0..c - 1 {
                let quad = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                if quad.iter().any(|&k| !self.heights[k].is_finite()) {
                    continue;
                }
                // Counter-clockwise seen from above (+z).
                for k in [quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]] {
                    indices.push(k as u32);
                }
            }
        }
        if indices.is_empty() {
            return None;
        }
        Some(StaticMesh {
            primitives: vec![Primitive {
                positions,
                normals: Some(normals),
                uvs: None,
                colors: Some(colors),
                indices,
                material: Material::default(),
                ..Primitive::default()
            }],
            ..StaticMesh::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raster() -> LandRaster {
        LandRaster {
            origin: [100.0, 200.0],
            cell: 10.0,
            columns: 3,
            rows: 2,
            heights: vec![0.0, 10.0, 20.0, 0.0, 10.0, f32::NAN],
            rgb: vec![[10, 20, 30]; 6],
        }
    }

    #[test]
    fn heights_are_bilinear_and_holes_drop_cells() {
        let r = raster();
        assert_eq!(r.height(105.0, 205.0), Some(5.0));
        assert_eq!(r.height(115.0, 205.0), None);
        assert_eq!(r.height(99.0, 205.0), None);
        let mesh = r.to_mesh().expect("mesh");
        assert_eq!(mesh.primitives[0].indices.len(), 6);
        assert!(mesh.primitives[0].is_well_formed());
    }

    #[test]
    fn wrong_sizes_are_refused() {
        let mut r = raster();
        r.rgb.pop();
        assert!(r.validate().is_err());
        assert!(r.to_mesh().is_none());
    }
}
