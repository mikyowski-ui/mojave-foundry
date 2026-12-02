//! Marker placement (module notes, "Markers").

use super::MarkerPlacement;

/// Isotonic (non-decreasing) least-squares fit of `u`, equal weights:
/// pool adjacent violators.
fn non_decreasing(u: &[f64]) -> Vec<f64> {
    // Blocks of (sum, count).
    let mut blocks: Vec<(f64, usize)> = Vec::with_capacity(u.len());
    for &v in u {
        blocks.push((v, 1));
        while blocks.len() > 1 {
            let (s1, n1) = blocks[blocks.len() - 1];
            let (s0, n0) = blocks[blocks.len() - 2];
            if s0 / n0 as f64 <= s1 / n1 as f64 {
                break;
            }
            blocks.pop();
            let last = blocks.len() - 1;
            blocks[last] = (s0 + s1, n0 + n1);
        }
    }
    blocks
        .iter()
        .flat_map(|&(s, n)| std::iter::repeat_n(s / n as f64, n))
        .collect()
}

/// The mean orientation of the axes (lines, so `a` and `-a` agree), by
/// doubled angles; `[1, 0]` (the picture's x) when they cancel or none is
/// given.
fn mean_axis(axes: &[[f32; 2]]) -> [f64; 2] {
    let (mut c, mut s) = (0.0f64, 0.0f64);
    for a in axes {
        let (x, y) = (f64::from(a[0]), f64::from(a[1]));
        let l = (x * x + y * y).sqrt();
        if !(l > 1e-9 && l.is_finite()) {
            continue;
        }
        let t = y.atan2(x);
        c += (2.0 * t).cos();
        s += (2.0 * t).sin();
    }
    if (c * c + s * s).sqrt() < 1e-6 {
        return [1.0, 0.0];
    }
    let t = 0.5 * s.atan2(c);
    [t.cos(), t.sin()]
}

/// [`place_markers_along`] with every axis the picture's x.
pub fn place_markers(
    points: &[[f32; 2]],
    width: u32,
    height: u32,
    spacing: f32,
    max_shift: f32,
    inset: f32,
) -> (Vec<MarkerPlacement>, usize) {
    let axes = vec![[1.0, 0.0]; points.len()];
    place_markers_along(points, &axes, width, height, spacing, max_shift, inset)
}

/// Places markers apart (module notes, "Markers"): every anchor is first
/// pulled inside `[inset, width - inset] x [inset, height - inset]` (its
/// home); markers whose homes lie closer than `spacing` form a group, and a
/// group is laid out along its axis (the mean of its members' `axes`, each
/// the long axis of the structure under that marker): ordered by their
/// homes along the axis (then across it, then by index), each moved along
/// the axis by the least squared distance that leaves consecutive markers
/// `spacing` apart, the row slid along the axis back inside the window when
/// it pokes out, each marker held within `max_shift` of its home and inside
/// the window. Groups whose rows meet are merged and laid out again, until
/// none meet. Returns the placements and the pairs still closer than
/// `spacing` (only when `max_shift` or the window leaves no room).
pub fn place_markers_along(
    points: &[[f32; 2]],
    axes: &[[f32; 2]],
    width: u32,
    height: u32,
    spacing: f32,
    max_shift: f32,
    inset: f32,
) -> (Vec<MarkerPlacement>, usize) {
    let lo = [f64::from(inset), f64::from(inset)];
    let hi = [
        (f64::from(width) - f64::from(inset)).max(lo[0]),
        (f64::from(height) - f64::from(inset)).max(lo[1]),
    ];
    let truth: Vec<[f64; 2]> = points.iter().map(|p| p.map(f64::from)).collect();
    let home: Vec<[f64; 2]> = truth
        .iter()
        .map(|p| [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1])])
        .collect();
    let n = home.len();
    let s = f64::from(spacing);
    let reach = f64::from(max_shift);
    let hold = |k: usize, mut p: [f64; 2]| {
        let d = [p[0] - home[k][0], p[1] - home[k][1]];
        let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if l > reach && l > 0.0 {
            p = [home[k][0] + d[0] * reach / l, home[k][1] + d[1] * reach / l];
        }
        [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1])]
    };
    let close = |a: [f64; 2], b: [f64; 2]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() < s - 1e-6
    };
    // Groups as a union-find over marker indexes; groups only merge.
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut x = home.clone();
    let mut used: Vec<[f32; 2]> = (0..n)
        .map(|k| axes.get(k).copied().unwrap_or([1.0, 0.0]))
        .collect();
    for _ in 0..=n {
        // Merge every pair that meets now.
        let mut merged = false;
        for i in 0..n {
            for j in i + 1..n {
                if close(x[i], x[j]) {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                        merged = true;
                    }
                }
            }
        }
        if !merged {
            break;
        }
        // Lay out every group of two or more.
        let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        for i in 0..n {
            let r = root(&mut parent, i);
            groups.entry(r).or_default().push(i);
        }
        for members in groups.values().filter(|m| m.len() > 1) {
            let own: Vec<[f32; 2]> = members
                .iter()
                .map(|&k| axes.get(k).copied().unwrap_or([1.0, 0.0]))
                .collect();
            let axis = mean_axis(&own);
            let normal = [-axis[1], axis[0]];
            let along = |p: [f64; 2]| p[0] * axis[0] + p[1] * axis[1];
            let across = |p: [f64; 2]| p[0] * normal[0] + p[1] * normal[1];
            let mut order = members.clone();
            order.sort_by(|&a, &b| {
                along(home[a])
                    .total_cmp(&along(home[b]))
                    .then(across(home[a]).total_cmp(&across(home[b])))
                    .then(a.cmp(&b))
            });
            let t: Vec<f64> = order.iter().map(|&k| along(home[k])).collect();
            let u: Vec<f64> = t
                .iter()
                .enumerate()
                .map(|(i, v)| v - i as f64 * s)
                .collect();
            let fitted = non_decreasing(&u);
            let mut row: Vec<[f64; 2]> = order
                .iter()
                .enumerate()
                .map(|(i, &k)| {
                    let d = fitted[i] + i as f64 * s - t[i];
                    [home[k][0] + d * axis[0], home[k][1] + d * axis[1]]
                })
                .collect();
            // Slide the row along the axis back inside the window.
            let (mut dlo, mut dhi) = (f64::NEG_INFINITY, f64::INFINITY);
            for p in &row {
                for c in 0..2 {
                    if axis[c].abs() < 1e-9 {
                        continue;
                    }
                    let a = (lo[c] - p[c]) / axis[c];
                    let b = (hi[c] - p[c]) / axis[c];
                    dlo = dlo.max(a.min(b));
                    dhi = dhi.min(a.max(b));
                }
            }
            let delta = if dlo <= dhi {
                0.0f64.clamp(dlo, dhi)
            } else {
                0.5 * (dlo + dhi)
            };
            for p in &mut row {
                *p = [p[0] + delta * axis[0], p[1] + delta * axis[1]];
            }
            for (i, &k) in order.iter().enumerate() {
                x[k] = hold(k, row[i]);
                used[k] = [axis[0] as f32, axis[1] as f32];
            }
        }
    }
    let mut overlaps = 0;
    for i in 0..n {
        for j in i + 1..n {
            let l = ((x[j][0] - x[i][0]).powi(2) + (x[j][1] - x[i][1]).powi(2)).sqrt();
            if l < s - 1e-3 {
                overlaps += 1;
            }
        }
    }
    let placements = (0..n)
        .map(|k| {
            let shift = ((x[k][0] - truth[k][0]).powi(2) + (x[k][1] - truth[k][1]).powi(2)).sqrt();
            MarkerPlacement {
                true_px: points[k],
                placed_px: [x[k][0] as f32, x[k][1] as f32],
                shift_px: shift as f32,
                pulled_inside: home[k] != truth[k],
                axis: used[k],
            }
        })
        .collect();
    (placements, overlaps)
}
