//! Pixel masks of the town picture: distances, closing, holes, connected
//! parts and principal axes. Plain `width * height` boolean rasters in row
//! order; every loop runs in a fixed order, so every result is
//! deterministic.

/// Squared Euclidean distance (pixels²) from every pixel to the nearest
/// `true` pixel of `mask` (0 on the mask; `f32::INFINITY` everywhere when
/// the mask is empty). Exact (separable lower envelope of parabolas).
pub(crate) fn squared_distance(mask: &[bool], width: usize, height: usize) -> Vec<f32> {
    const FAR: f32 = 1.0e20;
    let mut d: Vec<f32> = mask.iter().map(|&m| if m { 0.0 } else { FAR }).collect();
    let mut f = vec![0.0f32; width.max(height)];
    let mut out = vec![0.0f32; width.max(height)];
    let mut v = vec![0usize; width.max(height)];
    let mut z = vec![0.0f32; width.max(height) + 1];
    let mut pass = |f: &[f32], n: usize, out: &mut [f32]| {
        // Felzenszwalb and Huttenlocher's one-dimensional transform.
        let meet = |q: usize, p: usize| -> f32 {
            let (qf, pf) = (q as f64, p as f64);
            (((f64::from(f[q]) + qf * qf) - (f64::from(f[p]) + pf * pf)) / (2.0 * (qf - pf))) as f32
        };
        let mut k = 0usize;
        v[0] = 0;
        z[0] = f32::NEG_INFINITY;
        z[1] = f32::INFINITY;
        for q in 1..n {
            let mut s = meet(q, v[k]);
            while s <= z[k] {
                k -= 1;
                s = meet(q, v[k]);
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f32::INFINITY;
        }
        k = 0;
        for (q, o) in out.iter_mut().enumerate().take(n) {
            while z[k + 1] < q as f32 {
                k += 1;
            }
            let p = v[k];
            let dq = q as f32 - p as f32;
            *o = dq * dq + f[p];
        }
    };
    for x in 0..width {
        for y in 0..height {
            f[y] = d[y * width + x];
        }
        pass(&f, height, &mut out);
        for y in 0..height {
            d[y * width + x] = out[y];
        }
    }
    for y in 0..height {
        f[..width].copy_from_slice(&d[y * width..(y + 1) * width]);
        pass(&f, width, &mut out);
        d[y * width..(y + 1) * width].copy_from_slice(&out[..width]);
    }
    if !mask.iter().any(|&m| m) {
        d.iter_mut().for_each(|v| *v = f32::INFINITY);
    }
    d
}

/// `mask` closed by a disc of `radius` pixels: grown by it, then shrunk
/// by it (gaps narrower than twice the radius joined, outline kept).
pub(crate) fn close(mask: &[bool], width: usize, height: usize, radius: f32) -> Vec<bool> {
    if radius <= 0.0 {
        return mask.to_vec();
    }
    // Padded by the radius and a pixel, so that beyond the picture's edge
    // is outside: a mask near the edge shrinks back from it too.
    let pad = radius.ceil() as usize + 1;
    let (pw, ph) = (width + 2 * pad, height + 2 * pad);
    let mut padded = vec![false; pw * ph];
    for y in 0..height {
        padded[(y + pad) * pw + pad..(y + pad) * pw + pad + width]
            .copy_from_slice(&mask[y * width..(y + 1) * width]);
    }
    let r2 = radius * radius;
    let grown: Vec<bool> = squared_distance(&padded, pw, ph)
        .iter()
        .map(|&d| d <= r2)
        .collect();
    let outside: Vec<bool> = grown.iter().map(|&g| !g).collect();
    let to_outside = squared_distance(&outside, pw, ph);
    (0..width * height)
        .map(|i| {
            let j = (i / width + pad) * pw + i % width + pad;
            mask[i] || (grown[j] && to_outside[j] > r2)
        })
        .collect()
}

/// `mask` with every hole filled: the pixels outside it that no
/// 4-connected path of outside pixels joins to the picture's edge.
pub(crate) fn fill_holes(mask: &[bool], width: usize, height: usize) -> Vec<bool> {
    let mut reached = vec![false; width * height];
    let mut stack: Vec<usize> = Vec::new();
    let seed = |i: usize, reached: &mut Vec<bool>, stack: &mut Vec<usize>| {
        if !mask[i] && !reached[i] {
            reached[i] = true;
            stack.push(i);
        }
    };
    for x in 0..width {
        seed(x, &mut reached, &mut stack);
        seed((height - 1) * width + x, &mut reached, &mut stack);
    }
    for y in 0..height {
        seed(y * width, &mut reached, &mut stack);
        seed(y * width + width - 1, &mut reached, &mut stack);
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % width, i / width);
        let mut visit = |j: usize| {
            if !mask[j] && !reached[j] {
                reached[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < width {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - width);
        }
        if y + 1 < height {
            visit(i + width);
        }
    }
    (0..width * height)
        .map(|i| mask[i] || !reached[i])
        .collect()
}

/// `mask` cut at its necks into units: per pixel its unit (0 none, else
/// 1-based) and the count. The cores are the parts of the mask shrunk by
/// `radius` (a bridge or walkway narrower than twice it vanishes); every
/// mask pixel then joins the core nearest it along the mask; a part with
/// no core is a unit of its own.
pub(crate) fn split_necks(
    mask: &[bool],
    width: usize,
    height: usize,
    radius: f32,
) -> (Vec<u32>, u32) {
    // The cores: the mask shrunk by the radius (a neck narrower than twice
    // it vanishes), cut into parts.
    let outside: Vec<bool> = mask.iter().map(|m| !m).collect();
    let to_outside = squared_distance(&outside, width, height);
    let r2 = radius * radius;
    let core: Vec<bool> = (0..width * height)
        .map(|i| mask[i] && to_outside[i] > r2)
        .collect();
    let (mut label, mut count) = components(&core, width, height);
    // Grown back over the mask, breadth first from every core at once
    // (4-connected, cores seeded in row order): each mask pixel joins the
    // core nearest it along the mask.
    let mut queue: std::collections::VecDeque<usize> =
        (0..width * height).filter(|&i| label[i] != 0).collect();
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % width, i / width);
        let l = label[i];
        let mut visit = |j: usize, queue: &mut std::collections::VecDeque<usize>| {
            if mask[j] && label[j] == 0 {
                label[j] = l;
                queue.push_back(j);
            }
        };
        if x > 0 {
            visit(i - 1, &mut queue);
        }
        if x + 1 < width {
            visit(i + 1, &mut queue);
        }
        if y > 0 {
            visit(i - width, &mut queue);
        }
        if y + 1 < height {
            visit(i + width, &mut queue);
        }
    }
    // Parts with no core at all (thin throughout) are units of their own.
    let rest: Vec<bool> = (0..width * height)
        .map(|i| mask[i] && label[i] == 0)
        .collect();
    let (extra, n) = components(&rest, width, height);
    for i in 0..width * height {
        if extra[i] != 0 {
            label[i] = count + extra[i];
        }
    }
    count += n;
    (label, count)
}

/// The 8-connected parts of `mask`: per pixel its part (0 none, else
/// 1-based, numbered in row order of their first pixel) and the count.
pub(crate) fn components(mask: &[bool], width: usize, height: usize) -> (Vec<u32>, u32) {
    let mut label = vec![0u32; width * height];
    let mut next = 0u32;
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..width * height {
        if !mask[start] || label[start] != 0 {
            continue;
        }
        next += 1;
        label[start] = next;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = ((i % width) as i64, (i / width) as i64);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (xx, yy) = (x + dx, y + dy);
                    if (dx, dy) == (0, 0)
                        || xx < 0
                        || yy < 0
                        || xx as usize >= width
                        || yy as usize >= height
                    {
                        continue;
                    }
                    let j = yy as usize * width + xx as usize;
                    if mask[j] && label[j] == 0 {
                        label[j] = next;
                        stack.push(j);
                    }
                }
            }
        }
    }
    (label, next)
}

/// The principal axis (unit vector, x right, y down) of the pixels of
/// `mask` within `radius` of `centre`, and the ratio of the larger to the
/// smaller spread (standard deviations; infinite for a line). `None` with
/// fewer than three such pixels.
pub(crate) fn principal_axis(
    mask: &[bool],
    width: usize,
    height: usize,
    centre: [f32; 2],
    radius: f32,
) -> Option<([f32; 2], f32)> {
    let r2 = f64::from(radius) * f64::from(radius);
    let (cx, cy) = (f64::from(centre[0]), f64::from(centre[1]));
    let x0 = ((cx - f64::from(radius)).floor().max(0.0)) as usize;
    let y0 = ((cy - f64::from(radius)).floor().max(0.0)) as usize;
    let x1 = ((cx + f64::from(radius)).ceil().max(0.0) as usize).min(width);
    let y1 = ((cy + f64::from(radius)).ceil().max(0.0) as usize).min(height);
    let (mut n, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64);
    let mut pts: Vec<[f64; 2]> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            if mask[y * width + x] && (px - cx).powi(2) + (py - cy).powi(2) <= r2 {
                n += 1.0;
                sx += px;
                sy += py;
                pts.push([px, py]);
            }
        }
    }
    if n < 3.0 {
        return None;
    }
    let (mx, my) = (sx / n, sy / n);
    let (mut a, mut b, mut c) = (0.0f64, 0.0f64, 0.0f64);
    for p in &pts {
        let (dx, dy) = (p[0] - mx, p[1] - my);
        a += dx * dx;
        b += dx * dy;
        c += dy * dy;
    }
    let (a, b, c) = (a / n, b / n, c / n);
    let mid = 0.5 * (a + c);
    let root = (0.25 * (a - c) * (a - c) + b * b).sqrt();
    let (l1, l2) = (mid + root, (mid - root).max(0.0));
    let theta = 0.5 * (2.0 * b).atan2(a - c);
    let ratio = if l2 > 1e-12 {
        (l1 / l2).sqrt()
    } else {
        f64::INFINITY
    };
    Some(([theta.cos() as f32, theta.sin() as f32], ratio as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: usize, h: usize, r: [usize; 4]) -> Vec<bool> {
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
            })
            .collect()
    }

    #[test]
    fn distances_are_exact_and_empty_is_far() {
        let (w, h) = (20, 10);
        let mut m = vec![false; w * h];
        m[5 * w + 4] = true;
        let d = squared_distance(&m, w, h);
        assert_eq!(d[5 * w + 4], 0.0);
        assert_eq!(d[5 * w + 7], 9.0);
        assert_eq!(d[2 * w + 8], 9.0 + 16.0);
        assert!(squared_distance(&[false; 4], 2, 2)[0].is_infinite());
    }

    #[test]
    fn closing_joins_a_gap_and_holes_fill() {
        let (w, h) = (40, 20);
        let mut m = rect(w, h, [4, 4, 15, 16]);
        let right = rect(w, h, [18, 4, 30, 16]);
        for (a, b) in m.iter_mut().zip(&right) {
            *a |= *b;
        }
        let (_, parts) = components(&m, w, h);
        assert_eq!(parts, 2);
        let closed = close(&m, w, h, 2.5);
        let (_, parts) = components(&closed, w, h);
        assert_eq!(parts, 1);
        // A ring's inside is a hole.
        let ring: Vec<bool> = (0..w * h)
            .map(|i| rect(w, h, [2, 2, 20, 18])[i] && !rect(w, h, [5, 5, 17, 15])[i])
            .collect();
        let filled = fill_holes(&ring, w, h);
        assert!(filled[10 * w + 10] && !filled[10 * w + 30]);
    }

    #[test]
    fn a_long_strip_has_its_axis_along_it() {
        let (w, h) = (60, 30);
        let m = rect(w, h, [5, 12, 55, 18]);
        let (axis, ratio) = principal_axis(&m, w, h, [30.0, 15.0], 40.0).unwrap();
        assert!(axis[0].abs() > 0.99 && ratio > 3.0, "{axis:?} {ratio}");
    }
}
