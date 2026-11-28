//! The floorplate of a flattened painted elevation: contact-shadow kerbs
//! along every walkable-to-non-walkable boundary of the hex set, and a worn
//! sill frame on threshold hexes, shared by the painted statics
//! (`map-slicer`) and the ground image (`map-terrain`) so the two meet
//! without a seam. Plain data in [`Floorplate`]; the per-pixel tables in
//! [`FloorplateShade`].
//!
//! **A smooth outline.** Hex centres are placed in map screen space (the
//! engine's numbering, `HexGrid::default()`), measured with the vertical
//! axis doubled (a hex is twice as wide as it is tall on screen, so the
//! lattice is nearly regular there). At a pixel centre `q` the *walk
//! weight* is `W(q) = Σ k_h · walkable_h / Σ k_h` over the hexes within two
//! steps of the hex under `q`, with the kernel
//! `k = (1 − d² / R²)²` (`d` the doubled-vertical distance to the hex
//! centre, `R` = [`KERNEL_SPACINGS`] mean neighbour spacings, 0 beyond).
//! The boundary is the level line `W = 1/2`: it runs between walkable and
//! non-walkable centres and follows the hex outline as a smooth curve, not a
//! staircase of hex edges (a row strays from the straight line under a
//! slanted edge by under half a staircase step). The price of the
//! smoothing: a feature under about two hexes across is rounded away (a
//! single blocked hex in open ground gets no kerb; a support's stump is its
//! cue instead). The signed distance in pixels to it is read to
//! first order, `s = (W − 1/2) / |∇W|` (the gradient taken analytically, in
//! true pixels), positive on the walkable side.
//!
//! **Kerb** (`edge_strength` `e`, `edge_width_px` `w`): the colour is
//! multiplied by `1 − e · g(s)` (a product: hue and saturation kept, nothing
//! glows), `g(s) = 1 − smoothstep(0, w, s)` on the walkable side (the soft
//! contact shadow the drop casts back onto the floor) and
//! `g(s) = 1 − smoothstep(0, w / 2, −s)` on the other (a crisper lip
//! falling away from it); `g(0) = 1`, so the kerb is darkest on the line
//! itself and continuous across it. Near thresholds the kerb fades out: it
//! is scaled by `1 − smoothstep(0.02, 0.2, T(q))`, `T` the threshold weight
//! (a narrower kernel, [`THRESHOLD_SPACINGS`], over the threshold hexes, so a
//! single doorway hex keeps a frame of its own).
//!
//! **Threshold frame** (`threshold_strength` `t`): the outline of the
//! threshold hexes is the level line `T = 1/2` with its own signed distance
//! `u`; a thin frame darkens by `t · (1 − smoothstep(0, 1.5, |u|))`, and the
//! sill inside (from 1.5 to 4 pixels in) is worn lighter by a gain
//! `1 + 0.3 · t · smoothstep(1.5, 4, u) · (1 − y / 2)` (luma `y`), so every
//! doorway, landing and exit carries the same clean frame whatever stands
//! around it.
//!
//! Pixels farther than three hex steps from every boundary and threshold are
//! left exactly as they are; with every strength 0 nothing changes. Only
//! IEEE basic operations and the square root are used.

use vault_formats::geometry::HexGrid;

/// Hexes in a map.
const HEXES: usize = 40_000;
/// The kernel's radius in mean neighbour spacings.
pub const KERNEL_SPACINGS: f64 = 1.75;
/// Rings of hexes around the pixel's own that the kernel can reach.
const RINGS: usize = 3;
/// The threshold kernel's radius in spacings: narrow, so a single
/// threshold hex keeps its own frame.
pub const THRESHOLD_SPACINGS: f64 = 1.0;

/// The floorplate of one painted elevation (module notes), as plain data.
#[derive(Debug, Clone, PartialEq)]
pub struct Floorplate {
    /// The authoritative walkable hexes (any order; off-grid ignored).
    pub walkable_hexes: Vec<i32>,
    /// Doorways, kept ramp and stair landings, exits: no kerb, a sill frame.
    pub threshold_hexes: Vec<i32>,
    /// Darkening on the boundary line, 0 to 0.8 (default 0.32).
    pub edge_strength: f32,
    /// Width of the soft inner shadow in pixels, 1 to 32 (default 6).
    pub edge_width_px: f32,
    /// The threshold frame's darkening, 0 to 0.8 (default 0.22).
    pub threshold_strength: f32,
}

impl Default for Floorplate {
    fn default() -> Self {
        Floorplate {
            walkable_hexes: Vec::new(),
            threshold_hexes: Vec::new(),
            edge_strength: 0.32,
            edge_width_px: 6.0,
            threshold_strength: 0.22,
        }
    }
}

impl Floorplate {
    /// Checks every dial against its range.
    pub fn validate(&self) -> Result<(), String> {
        for (key, v, lo, hi) in [
            ("edge_strength", self.edge_strength, 0.0, 0.8),
            ("edge_width_px", self.edge_width_px, 1.0, 32.0),
            ("threshold_strength", self.threshold_strength, 0.0, 0.8),
        ] {
            if !(v.is_finite() && (lo..=hi).contains(&v)) {
                return Err(format!("floorplate {key} {v} is outside [{lo}, {hi}]"));
            }
        }
        Ok(())
    }

    /// Whether the shade changes nothing.
    pub fn is_identity(&self) -> bool {
        (self.edge_strength == 0.0 || self.walkable_hexes.is_empty())
            && (self.threshold_strength == 0.0 || self.threshold_hexes.is_empty())
    }
}

/// What the floorplate does to one pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorplateEffect {
    /// Darkening of the kerb, 0 to `edge_strength`.
    pub kerb: f64,
    /// Darkening of the threshold frame.
    pub frame: f64,
    /// Worn lift inside a threshold, before the luma term.
    pub sill: f64,
}

/// The floorplate's per-pixel tables (module notes).
#[derive(Debug, Clone, PartialEq)]
pub struct FloorplateShade {
    walk: Vec<bool>,
    threshold: Vec<bool>,
    /// Within three steps of a boundary or threshold.
    near: Vec<bool>,
    centres: Vec<[f64; 2]>,
    radius: f64,
    threshold_radius: f64,
    edge: f64,
    width: f64,
    sill: f64,
}

fn neighbours(hex: i32) -> impl Iterator<Item = i32> {
    (0..6u8).filter_map(move |o| HexGrid::neighbor(hex, o).ok().flatten())
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl FloorplateShade {
    /// The tables of `plate`.
    pub fn new(plate: &Floorplate) -> FloorplateShade {
        let grid = HexGrid::default();
        let mark = |list: &[i32]| {
            let mut v = vec![false; HEXES];
            for &h in list {
                if let Some(slot) = usize::try_from(h).ok().and_then(|h| v.get_mut(h)) {
                    *slot = true;
                }
            }
            v
        };
        let walk = mark(&plate.walkable_hexes);
        let threshold = mark(&plate.threshold_hexes);
        let centres: Vec<[f64; 2]> = (0..HEXES as i32)
            .map(|h| {
                let c = grid.hex_center(h).unwrap_or([0, 0]);
                [c[0] as f64, c[1] as f64]
            })
            .collect();
        let middle = 100 * 200 + 100;
        let gaps: Vec<f64> = neighbours(middle)
            .map(|n| {
                let (a, b) = (centres[middle as usize], centres[n as usize]);
                ((a[0] - b[0]).powi(2) + (2.0 * (a[1] - b[1])).powi(2)).sqrt()
            })
            .collect();
        let spacing = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
        // Seeds: hexes on a boundary, and thresholds; then two steps out.
        let mut near = vec![false; HEXES];
        let mut ring: Vec<i32> = (0..HEXES as i32)
            .filter(|&h| {
                threshold[h as usize] || neighbours(h).any(|n| walk[n as usize] != walk[h as usize])
            })
            .collect();
        for &h in &ring {
            near[h as usize] = true;
        }
        for _ in 0..RINGS {
            let mut next = Vec::new();
            for h in ring {
                for n in neighbours(h) {
                    if !near[n as usize] {
                        near[n as usize] = true;
                        next.push(n);
                    }
                }
            }
            ring = next;
        }
        let edge = if plate.walkable_hexes.is_empty() {
            0.0
        } else {
            f64::from(plate.edge_strength.clamp(0.0, 0.8))
        };
        FloorplateShade {
            walk,
            threshold,
            near,
            centres,
            radius: KERNEL_SPACINGS * spacing.max(1.0),
            threshold_radius: THRESHOLD_SPACINGS * spacing.max(1.0),
            edge,
            width: f64::from(plate.edge_width_px.clamp(1.0, 32.0)),
            sill: f64::from(plate.threshold_strength.clamp(0.0, 0.8)),
        }
    }

    /// Whether `hex` is walkable in the floorplate.
    pub fn is_walkable(&self, hex: i32) -> bool {
        usize::try_from(hex)
            .ok()
            .and_then(|h| self.walk.get(h).copied())
            .unwrap_or(false)
    }

    /// The weights `(W, ∇W)` and `(T, ∇T)` at screen point `q`.
    fn weights(&self, own: i32, q: [f64; 2]) -> ([f64; 3], [f64; 3]) {
        // Sums of k, dk/dx, dk/dy: over all hexes, the walkable ones, and
        // (narrow kernel) all hexes and the thresholds.
        let mut all = [0.0f64; 3];
        let mut walk = [0.0f64; 3];
        let mut all_t = [0.0f64; 3];
        let mut thr = [0.0f64; 3];
        let kernel = |r2: f64, dx: f64, dy: f64| -> Option<[f64; 3]> {
            let d2 = dx * dx + 4.0 * dy * dy;
            (d2 < r2).then(|| {
                let m = 1.0 - d2 / r2;
                // dk/dq = 2 m · (−1 / R²) · d(d²)/dq.
                let g = -2.0 * m / r2;
                [m * m, g * 2.0 * dx, g * 8.0 * dy]
            })
        };
        let add = |sum: &mut [f64; 3], k: [f64; 3]| {
            for i in 0..3 {
                sum[i] += k[i];
            }
        };
        let (r2, rt2) = (self.radius * self.radius, self.threshold_radius.powi(2));
        let mut ring = vec![own];
        let mut seen = vec![own];
        for _ in 0..=RINGS {
            let mut next = Vec::new();
            for &h in &ring {
                let c = self.centres[h as usize];
                let (dx, dy) = (q[0] - c[0], q[1] - c[1]);
                if let Some(k) = kernel(r2, dx, dy) {
                    add(&mut all, k);
                    if self.walk[h as usize] {
                        add(&mut walk, k);
                    }
                }
                if let Some(k) = kernel(rt2, dx, dy) {
                    add(&mut all_t, k);
                    if self.threshold[h as usize] {
                        add(&mut thr, k);
                    }
                }
                for n in neighbours(h) {
                    if !seen.contains(&n) {
                        seen.push(n);
                        next.push(n);
                    }
                }
            }
            ring = next;
        }
        let ratio = |a: [f64; 3], s: [f64; 3]| {
            if s[0] <= 1.0e-12 {
                return [0.0; 3];
            }
            [
                a[0] / s[0],
                (a[1] * s[0] - a[0] * s[1]) / (s[0] * s[0]),
                (a[2] * s[0] - a[0] * s[2]) / (s[0] * s[0]),
            ]
        };
        (ratio(walk, all), ratio(thr, all_t))
    }

    /// What the floorplate does at the pixel centre `q` (map screen
    /// space); `None` far from every boundary and threshold.
    pub fn effect(&self, q: [f64; 2]) -> Option<FloorplateEffect> {
        if self.edge == 0.0 && self.sill == 0.0 {
            return None;
        }
        if !(q[0].is_finite() && q[1].is_finite()) {
            return None;
        }
        let point = [q[0].floor() as i32, q[1].floor() as i32];
        let own = HexGrid::default().pick_hex(point)?;
        if !self.near[own as usize] {
            return None;
        }
        let (w, t) = self.weights(own, q);
        let distance = |v: [f64; 3]| {
            let g = (v[1] * v[1] + v[2] * v[2]).sqrt();
            if g > 1.0e-9 {
                (v[0] - 0.5) / g
            } else if v[0] >= 0.5 {
                f64::INFINITY
            } else {
                f64::NEG_INFINITY
            }
        };
        let mut out = FloorplateEffect {
            kerb: 0.0,
            frame: 0.0,
            sill: 0.0,
        };
        if self.edge > 0.0 && w[0] > 0.0 && w[0] < 1.0 {
            let s = distance(w);
            let g = if s >= 0.0 {
                1.0 - smoothstep(0.0, self.width, s)
            } else {
                1.0 - smoothstep(0.0, 0.5 * self.width, -s)
            };
            out.kerb = self.edge * g * (1.0 - smoothstep(0.02, 0.2, t[0]));
        }
        if self.sill > 0.0 && t[0] > 0.0 {
            let u = distance(t);
            if u.is_finite() {
                out.frame = self.sill * (1.0 - smoothstep(0.0, 1.5, u.abs()));
            }
            if u > 0.0 {
                out.sill = 0.3 * self.sill * smoothstep(1.5, 4.0, u);
            }
        }
        (out.kerb > 0.0 || out.frame > 0.0 || out.sill > 0.0).then_some(out)
    }

    /// The floorplate applied to a floor colour at pixel centre `q`;
    /// `None` when it changes nothing.
    pub fn apply_rgb(&self, rgb: [u8; 3], q: [f64; 2]) -> Option<[u8; 3]> {
        let e = self.effect(q)?;
        let c = rgb.map(|v| f64::from(v) / 255.0);
        let y = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).clamp(0.0, 1.0);
        let gain = (1.0 - e.kerb) * (1.0 - e.frame) * (1.0 + e.sill * (1.0 - 0.5 * y));
        let out = c.map(|v| ((v * gain).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        (out != rgb).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn centre(h: i32) -> [f64; 2] {
        let c = HexGrid::default().hex_center(h).unwrap();
        [c[0] as f64, c[1] as f64]
    }

    /// Every hex whose centre lies left of a slanted line (x below
    /// `x0 + 0.5 y`) inside a box around the map's middle.
    fn half_plane() -> Vec<i32> {
        let mid = centre(100 * 200 + 100);
        (0..HEXES as i32)
            .filter(|&h| {
                let c = centre(h);
                (c[1] - mid[1]).abs() < 400.0
                    && (c[0] - mid[0]).abs() < 600.0
                    && c[0] < mid[0] + 0.5 * (c[1] - mid[1])
            })
            .collect()
    }

    fn plate(walk: Vec<i32>, thresholds: Vec<i32>) -> Floorplate {
        Floorplate {
            walkable_hexes: walk,
            threshold_hexes: thresholds,
            ..Floorplate::default()
        }
    }

    #[test]
    fn the_kerb_is_darkest_on_the_smooth_boundary_and_leaves_the_rest_alone() {
        let walk = half_plane();
        let shade = FloorplateShade::new(&plate(walk.clone(), vec![]));
        let grey = [120, 110, 100];
        // Deep inside and far outside: untouched.
        let inside = centre(100 * 200 + 80);
        assert_eq!(shade.apply_rgb(grey, inside), None);
        let mid = centre(100 * 200 + 100);
        // Along a horizontal scan the darkening rises to the line and falls
        // past it, without jumps; its minimum follows the slanted line
        // smoothly from row to row (no staircase).
        let mut minima = Vec::new();
        for row in 0..40 {
            let y = mid[1] - 100.0 + 5.0 * row as f64 + 0.5;
            let mut best = (0.0f64, 0.0f64);
            let mut last: Option<f64> = None;
            for k in 0..400 {
                let x = mid[0] - 200.0 + k as f64 + 0.5;
                let kerb = shade.effect([x, y]).map_or(0.0, |e| e.kerb);
                if let Some(l) = last {
                    assert!((kerb - l).abs() < 0.2, "({x}, {y}): {l} -> {kerb}");
                }
                last = Some(kerb);
                if kerb > best.0 {
                    best = (kerb, x);
                }
            }
            assert!(best.0 > 0.25, "row {row}: {best:?}");
            minima.push(best.1);
        }
        // The darkest column follows the slanted line: a least-squares
        // line through it has the slope of the boundary, and no row strays
        // from it by more than 7 pixels, under half the 16 pixel step of a
        // staircase of hex edges.
        let n = minima.len() as f64;
        let ys: Vec<f64> = (0..minima.len()).map(|r| 5.0 * r as f64).collect();
        let (my, mx) = (ys.iter().sum::<f64>() / n, minima.iter().sum::<f64>() / n);
        let slope = ys
            .iter()
            .zip(&minima)
            .map(|(y, x)| (y - my) * (x - mx))
            .sum::<f64>()
            / ys.iter().map(|y| (y - my).powi(2)).sum::<f64>();
        assert!((slope - 0.5).abs() < 0.1, "{slope}");
        let worst = ys
            .iter()
            .zip(&minima)
            .map(|(y, x)| (x - (mx + slope * (y - my))).abs())
            .fold(0.0f64, f64::max);
        assert!(worst < 7.0, "{worst}: {minima:?}");
        // Hue kept: a product.
        let dark = shade
            .apply_rgb(grey, [minima[10], mid[1] - 100.0 + 50.5])
            .unwrap();
        assert!(dark[0] < grey[0] && dark[0] >= dark[1] && dark[1] >= dark[2]);
    }

    #[test]
    fn thresholds_get_a_frame_instead_of_a_kerb() {
        let walk = half_plane();
        // A threshold hex on the boundary: a walkable hex with a
        // non-walkable neighbour.
        let set: std::collections::BTreeSet<i32> = walk.iter().copied().collect();
        let mid = centre(20100);
        let door = *walk
            .iter()
            .find(|&&h| {
                let c = centre(h);
                (c[0] - mid[0]).abs() < 60.0
                    && (c[1] - mid[1]).abs() < 30.0
                    && neighbours(h).any(|n| !set.contains(&n))
            })
            .unwrap();
        let outside = neighbours(door).find(|n| !set.contains(n)).unwrap();
        let with = FloorplateShade::new(&plate(walk.clone(), vec![door]));
        let without = FloorplateShade::new(&plate(walk, vec![]));
        let (c, o) = (centre(door), centre(outside));
        let m = [(c[0] + o[0]) / 2.0, (c[1] + o[1]) / 2.0];
        let mut kerb_with = 0.0f64;
        let mut kerb_without = 0.0f64;
        let mut frame = 0.0f64;
        for dy in -5..=5 {
            for dx in -10..=10 {
                let q = [m[0] + dx as f64 + 0.5, m[1] + dy as f64 + 0.5];
                if let Some(e) = with.effect(q) {
                    kerb_with = kerb_with.max(e.kerb);
                    frame = frame.max(e.frame);
                }
                if let Some(e) = without.effect(q) {
                    kerb_without = kerb_without.max(e.kerb);
                }
            }
        }
        assert!(kerb_without > 0.2, "{kerb_without}");
        assert!(
            kerb_with < kerb_without / 4.0,
            "the kerb skips the threshold: {kerb_with} of {kerb_without}"
        );
        assert!(frame > 0.15, "{frame}");
        // Identity without strengths.
        let none = Floorplate {
            edge_strength: 0.0,
            threshold_strength: 0.0,
            ..plate(half_plane(), vec![door])
        };
        assert!(none.is_identity());
        assert_eq!(FloorplateShade::new(&none).effect(c), None);
        assert!(Floorplate::default().validate().is_ok());
        assert!(
            Floorplate {
                edge_strength: 2.0,
                ..Floorplate::default()
            }
            .validate()
            .is_err()
        );
    }
}
