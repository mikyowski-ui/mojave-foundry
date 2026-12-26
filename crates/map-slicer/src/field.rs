//! Target B's local floor: a height field of an elevation's walkable
//! surface ([`FloorField`], [`crate::BackdropConfig::floor_field`]) that the
//! ceiling cut is measured from at each fragment's own `(x, y)`, and the
//! corridor tone of the coherent routes ([`RouteTone`],
//! [`crate::BackdropConfig::routes`]).
//!
//! **The field.** A grid of square cells `cell_size` source units a side
//! over the walkable triangles' footprint plus `reach` all round. A cell
//! whose centre lies inside the footprint of a walkable triangle holds that
//! triangle's height there (barycentric interpolation; where triangles
//! overlap, the lowest, so the cut is never measured from a ramp or deck
//! passing over the floor). A cell outside every triangle holds the height
//! of the nearest inside cell whose centre lies within `reach` (ties to the
//! lower cell index), and none beyond. [`FloorField::height`] reads the
//! four cell centres around a point bilinearly, leaving out the empty ones
//! (and renormalising); with all four empty, or off the grid, it gives
//! `fallback` (the elevation band's floor), and with no fallback `None`:
//! the cut is then measured from the reference's own ground, as without a
//! field.
//!
//! All coordinates are in the space of the references the slicer is given
//! (`mir::Reference::transform`, the space `GroundSampler::height` answers
//! in, after any readability yaw).

/// Most cells a field holds; a finer `cell_size` is widened to fit.
pub const MAX_FIELD_CELLS: usize = 1 << 22;
/// Most cells the reach search looks across from an empty cell, per axis.
const MAX_REACH_CELLS: i64 = 32;

/// A height field of one elevation's walkable surface (module notes).
#[derive(Debug, Clone, PartialEq)]
pub struct FloorField {
    /// Source `(x, y)` of cell `(0, 0)`'s south-west corner.
    pub origin: [f32; 2],
    /// Cell side in source units, positive.
    pub cell_size: f32,
    pub columns: u32,
    pub rows: u32,
    /// `columns * rows` heights at the cell centres, row-major, rows
    /// growing north (+y); `NaN` for an empty cell.
    pub heights: Vec<f32>,
    /// How far outside the walkable triangles (source units) the nearest
    /// walkable height still holds. Informational once built: the fill is
    /// done by [`FloorField::from_triangles`] and
    /// [`FloorField::from_triangles_with_reach`].
    pub reach: f32,
    /// The height beyond `reach` and off the grid: the elevation band's
    /// floor Z. `None`: no field there (the reference's own ground).
    pub fallback: Option<f32>,
}

impl FloorField {
    /// The reach [`FloorField::from_triangles`] fills: 256 source units.
    pub const DEFAULT_REACH: f32 = 256.0;

    /// The field of walkable triangles (corners `[x, y, z]`), with
    /// [`FloorField::DEFAULT_REACH`] and no fallback. `cell_size` is
    /// clamped to at least 1 unit and widened while the grid would exceed
    /// [`MAX_FIELD_CELLS`]. Triangles with a non-finite corner or no
    /// horizontal area are ignored; with none left the field is empty and
    /// every query gives the fallback.
    pub fn from_triangles(triangles: &[[[f32; 3]; 3]], cell_size: f32) -> FloorField {
        Self::build(triangles, cell_size, Self::DEFAULT_REACH)
    }

    /// The same field filled to `reach` source units outside the triangles
    /// instead (rebuilt from `triangles`).
    pub fn from_triangles_with_reach(
        triangles: &[[[f32; 3]; 3]],
        cell_size: f32,
        reach: f32,
    ) -> FloorField {
        Self::build(triangles, cell_size, reach)
    }

    /// This field with `fallback` as the height beyond its reach.
    pub fn with_fallback(mut self, fallback: Option<f32>) -> FloorField {
        self.fallback = fallback.filter(|z| z.is_finite());
        self
    }

    fn build(triangles: &[[[f32; 3]; 3]], cell_size: f32, reach: f32) -> FloorField {
        let reach = if reach.is_finite() {
            reach.max(0.0)
        } else {
            0.0
        };
        let usable: Vec<[[f64; 3]; 3]> = triangles
            .iter()
            .filter(|t| t.iter().flatten().all(|c| c.is_finite()))
            .map(|t| t.map(|p| p.map(f64::from)))
            .filter(|t| twice_area(t).abs() > 1.0e-6)
            .collect();
        let mut cell = if cell_size.is_finite() {
            f64::from(cell_size.max(1.0))
        } else {
            64.0
        };
        let empty = FloorField {
            origin: [0.0, 0.0],
            cell_size: cell as f32,
            columns: 0,
            rows: 0,
            heights: Vec::new(),
            reach,
            fallback: None,
        };
        if usable.is_empty() {
            return empty;
        }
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
        let margin = f64::from(reach);
        let lo = [lo[0] - margin, lo[1] - margin];
        let hi = [hi[0] + margin, hi[1] + margin];
        let (mut columns, mut rows);
        loop {
            columns = (((hi[0] - lo[0]) / cell).ceil() as usize).max(1);
            rows = (((hi[1] - lo[1]) / cell).ceil() as usize).max(1);
            if columns.saturating_mul(rows) <= MAX_FIELD_CELLS {
                break;
            }
            cell *= 2.0;
        }
        let origin = [lo[0] as f32, lo[1] as f32];
        let (ox, oy) = (f64::from(origin[0]), f64::from(origin[1]));
        let mut heights = vec![f32::NAN; columns * rows];
        for t in &usable {
            let (mut tlo, mut thi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for p in t {
                for k in 0..2 {
                    tlo[k] = tlo[k].min(p[k]);
                    thi[k] = thi[k].max(p[k]);
                }
            }
            // Cell centres inside the triangle's box.
            let c0 = (((tlo[0] - ox) / cell - 0.5).ceil().max(0.0)) as usize;
            let c1 = (((thi[0] - ox) / cell - 0.5).floor()).min(columns as f64 - 1.0);
            let r0 = (((tlo[1] - oy) / cell - 0.5).ceil().max(0.0)) as usize;
            let r1 = (((thi[1] - oy) / cell - 0.5).floor()).min(rows as f64 - 1.0);
            if c1 < 0.0 || r1 < 0.0 {
                continue;
            }
            for row in r0..=r1 as usize {
                for column in c0..=c1 as usize {
                    let x = ox + (column as f64 + 0.5) * cell;
                    let y = oy + (row as f64 + 0.5) * cell;
                    if let Some(z) = height_in(t, x, y) {
                        let slot = &mut heights[row * columns + column];
                        let z = z as f32;
                        if slot.is_nan() || z < *slot {
                            *slot = z;
                        }
                    }
                }
            }
        }
        // The reach: nearest inside cell within `reach`.
        let radius = ((f64::from(reach) / cell).ceil() as i64).min(MAX_REACH_CELLS);
        if radius > 0 {
            let inside = heights.clone();
            let reach2 = f64::from(reach) * f64::from(reach);
            for row in 0..rows as i64 {
                for column in 0..columns as i64 {
                    let at = row as usize * columns + column as usize;
                    if !inside[at].is_nan() {
                        continue;
                    }
                    let mut best: Option<(i64, usize)> = None;
                    for dr in -radius..=radius {
                        let r = row + dr;
                        if r < 0 || r >= rows as i64 {
                            continue;
                        }
                        for dc in -radius..=radius {
                            let c = column + dc;
                            if c < 0 || c >= columns as i64 {
                                continue;
                            }
                            let k = r as usize * columns + c as usize;
                            if inside[k].is_nan() {
                                continue;
                            }
                            let d2 = dr * dr + dc * dc;
                            if (d2 as f64) * cell * cell > reach2 {
                                continue;
                            }
                            if best.is_none_or(|(bd, bk)| d2 < bd || (d2 == bd && k < bk)) {
                                best = Some((d2, k));
                            }
                        }
                    }
                    if let Some((_, k)) = best {
                        heights[at] = inside[k];
                    }
                }
            }
        }
        FloorField {
            origin,
            cell_size: cell as f32,
            columns: columns as u32,
            rows: rows as u32,
            heights,
            reach,
            fallback: None,
        }
    }

    /// Whether every height and the fallback are finite or empty, and the
    /// grid matches its size.
    pub(crate) fn validate(&self) -> Result<(), String> {
        let cells = self.columns as usize * self.rows as usize;
        if self.heights.len() != cells {
            return Err(format!(
                "backdrop floor_field holds {} heights for {} by {} cells",
                self.heights.len(),
                self.columns,
                self.rows
            ));
        }
        if !(self.cell_size.is_finite() && self.cell_size > 0.0) {
            return Err("backdrop floor_field cell_size must be finite and positive".into());
        }
        if self.heights.iter().any(|h| h.is_infinite())
            || !self.origin.iter().all(|o| o.is_finite())
        {
            return Err(
                "backdrop floor_field heights and origin must be finite (NaN: empty)".into(),
            );
        }
        if self.fallback.is_some_and(|z| !z.is_finite()) {
            return Err("backdrop floor_field fallback must be finite".into());
        }
        Ok(())
    }

    /// The floor height under `(x, y)` (module notes); `None` off the
    /// field with no fallback.
    pub fn height(&self, x: f32, y: f32) -> Option<f32> {
        self.sample(x, y).or(self.fallback)
    }

    fn sample(&self, x: f32, y: f32) -> Option<f32> {
        if self.columns == 0 || self.rows == 0 || !(x.is_finite() && y.is_finite()) {
            return None;
        }
        let cell = f64::from(self.cell_size);
        let u = (f64::from(x) - f64::from(self.origin[0])) / cell - 0.5;
        let v = (f64::from(y) - f64::from(self.origin[1])) / cell - 0.5;
        let (columns, rows) = (i64::from(self.columns), i64::from(self.rows));
        if u < -1.0 || v < -1.0 || u > columns as f64 || v > rows as f64 {
            return None;
        }
        let (c0, r0) = (u.floor() as i64, v.floor() as i64);
        let (fu, fv) = (u - c0 as f64, v - r0 as f64);
        let mut sum = 0.0f64;
        let mut weight = 0.0f64;
        for (dc, dr, w) in [
            (0, 0, (1.0 - fu) * (1.0 - fv)),
            (1, 0, fu * (1.0 - fv)),
            (0, 1, (1.0 - fu) * fv),
            (1, 1, fu * fv),
        ] {
            let (c, r) = (c0 + dc, r0 + dr);
            if c < 0 || r < 0 || c >= columns || r >= rows || w <= 0.0 {
                continue;
            }
            let h = self.heights[(r * columns + c) as usize];
            if h.is_nan() {
                continue;
            }
            sum += w * f64::from(h);
            weight += w;
        }
        (weight > 1.0e-9).then_some((sum / weight) as f32)
    }
}

fn twice_area(t: &[[f64; 3]; 3]) -> f64 {
    (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0])
}

/// The height of triangle `t` over `(x, y)`, if `(x, y)` lies inside its
/// footprint (edges included).
fn height_in(t: &[[f64; 3]; 3], x: f64, y: f64) -> Option<f64> {
    let d = twice_area(t);
    let w0 = ((t[1][0] - x) * (t[2][1] - y) - (t[1][1] - y) * (t[2][0] - x)) / d;
    let w1 = ((t[2][0] - x) * (t[0][1] - y) - (t[2][1] - y) * (t[0][0] - x)) / d;
    let w2 = 1.0 - w0 - w1;
    const EDGE: f64 = -1.0e-9;
    (w0 >= EDGE && w1 >= EDGE && w2 >= EDGE).then(|| w0 * t[0][2] + w1 * t[1][2] + w2 * t[2][2])
}

/// The coherent routes' corridor tone and clearance on one painted
/// elevation ([`crate::BackdropConfig::routes`]). Every default is the
/// identity: no lift, no calm, no clearance cut, no forced fade (with no
/// corridor hexes).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RouteTone {
    /// The hexes of the primary circulation corridors (any order,
    /// duplicates ignored, off-grid entries ignored).
    pub corridor_hexes: Vec<i32>,
    /// Luminance lift of floor pixels over a corridor hex, 0 to 0.5 (0.08
    /// to 0.12 reads as a worn walkway). Falls off softly over about one
    /// and a half hexes past the corridor edge.
    pub floor_lift: f32,
    /// How much calmer and darker floor away from every corridor is, 0 to
    /// 1 (the ground calm of `foundry_render::Tone::calmed`, scaled).
    pub off_route_calm: f32,
    /// A stricter ceiling cut (source units above the local floor) for
    /// geometry standing over a corridor hex. `None`: the ordinary cut.
    pub clearance_cut_z: Option<f32>,
    /// Doorway and ramp threshold hexes: their floor keeps the full
    /// corridor weight (never calmed), so a threshold reads as part of the
    /// walkway; the colour still goes through the static palette (1 to
    /// 228) like every painted pixel.
    pub threshold_hexes: Vec<i32>,
}

impl RouteTone {
    /// Whether this tone changes nothing at all.
    pub fn is_identity(&self) -> bool {
        self.floor_lift == 0.0
            && self.off_route_calm == 0.0
            && self.clearance_cut_z.is_none()
            && self.corridor_hexes.is_empty()
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !(self.floor_lift.is_finite() && (0.0..=0.5).contains(&self.floor_lift)) {
            return Err("backdrop routes floor_lift must be in 0 to 0.5".into());
        }
        if !(self.off_route_calm.is_finite() && (0.0..=1.0).contains(&self.off_route_calm)) {
            return Err("backdrop routes off_route_calm must be in 0 to 1".into());
        }
        if self
            .clearance_cut_z
            .is_some_and(|z| !(z.is_finite() && z > 0.0))
        {
            return Err("backdrop routes clearance_cut_z must be finite and positive".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles: a square from (0, 0) to (1000, 1000) whose height
    /// rises 0.1 per unit east.
    fn ramp() -> Vec<[[f32; 3]; 3]> {
        let p = |x: f32, y: f32| [x, y, 0.1 * x];
        vec![
            [p(0.0, 0.0), p(1000.0, 0.0), p(1000.0, 1000.0)],
            [p(0.0, 0.0), p(1000.0, 1000.0), p(0.0, 1000.0)],
        ]
    }

    #[test]
    fn the_field_interpolates_inside_and_holds_the_edge_within_reach() {
        let field = FloorField::from_triangles(&ramp(), 50.0).with_fallback(Some(-7.0));
        assert!(field.validate().is_ok());
        for (x, y) in [(100.0, 500.0), (500.0, 200.0), (900.0, 900.0)] {
            let h = field.height(x, y).unwrap();
            assert!((h - 0.1 * x).abs() < 0.6, "{x}, {y}: {h}");
        }
        // Just outside the east edge: the edge's height.
        let h = field.height(1100.0, 500.0).unwrap();
        assert!((h - 100.0).abs() < 6.0, "{h}");
        // Far outside: the fallback.
        assert_eq!(field.height(5000.0, 500.0), Some(-7.0));
        assert_eq!(field.height(1000.0 + 400.0, 500.0), Some(-7.0));
        let none = FloorField::from_triangles(&ramp(), 50.0);
        assert_eq!(none.height(5000.0, 500.0), None);
    }

    #[test]
    fn overlapping_triangles_keep_the_lowest_and_bad_input_is_ignored() {
        let mut t = ramp();
        t.push([
            [0.0, 0.0, 500.0],
            [1000.0, 0.0, 500.0],
            [0.0, 1000.0, 500.0],
        ]);
        t.push([[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        t.push([[0.0, 0.0, 0.0], [10.0, 0.0, 9.0], [20.0, 0.0, 3.0]]);
        let field = FloorField::from_triangles(&t, 50.0);
        let h = field.height(200.0, 200.0).unwrap();
        assert!((h - 20.0).abs() < 0.6, "{h}");
        let empty = FloorField::from_triangles(&[], 50.0).with_fallback(Some(3.0));
        assert_eq!(empty.height(0.0, 0.0), Some(3.0));
        assert!(empty.validate().is_ok());
    }

    #[test]
    fn a_huge_area_widens_the_cells_and_the_build_is_deterministic() {
        let p = |x: f32, y: f32| [x, y, 0.0];
        let t = vec![[p(0.0, 0.0), p(1.0e6, 0.0), p(0.0, 1.0e6)]];
        let field = FloorField::from_triangles(&t, 1.0);
        assert!(field.heights.len() <= MAX_FIELD_CELLS);
        assert!(field.cell_size > 1.0);
        let again = FloorField::from_triangles(&t, 1.0);
        let bits = |f: &FloorField| f.heights.iter().map(|h| h.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&field), bits(&again));
        assert_eq!((field.columns, field.rows), (again.columns, again.rows));
    }
}
