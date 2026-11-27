//! The worn walkway of a painted map's circulation corridors: a soft
//! corridor weight per floor point and the floor tone it drives, shared by
//! the painted statics (`map-slicer`) and the ground image (`map-terrain`)
//! so the two meet without a seam.
//!
//! **Weight.** Hexes are numbered as the engine numbers them (200 by 200).
//! Each hex centre is placed on the ground by a mapping the caller gives
//! (map screen point to any metric ground space: tile space, source
//! units); `spacing` is the mean distance between a hex centre and its six
//! neighbours there. A floor point standing on hex `own` at ground point
//! `p` has weight `max(smoothstep((EDGE - d) / (EDGE - FULL)))` over the
//! corridor hexes within two steps of `own`, `d` the distance from `p` to
//! the corridor hex's centre in spacings: 1 within `FULL` (half a spacing,
//! the corridor itself), falling smoothly to 0 at `EDGE` (two spacings),
//! so the edge is a soft one to one and a half hex wide gradient, never an
//! outline. Threshold hexes (doorways, ramps) count as corridor.
//!
//! **Tone** ([`Walkway::apply_rgb`]), on a display colour `c` with luma
//! `y`: away from the corridor the ground calm of [`crate::Tone::calmed`]
//! at `calm · (1 − w)` (a little darker, flatter, less saturated); on it a
//! gain `1 + lift · w · (1 − y / 2)`, a product (the hue is kept), larger
//! on dark pixels than on light ones, so grime flattens a little and
//! nothing glows. With `lift` and `calm` both 0 nothing changes. Only IEEE
//! basic operations and the square root are used.

use vault_formats::geometry::HexGrid;

/// Hexes in a map.
const HEXES: usize = 40_000;
/// Within this many spacings of a corridor hex centre the weight is 1.
pub const WALKWAY_FULL: f64 = 0.5;
/// At this many spacings it has fallen to 0.
pub const WALKWAY_EDGE: f64 = 2.0;

/// The corridor weight and walkway tone of one elevation (module notes).
#[derive(Debug, Clone, PartialEq)]
pub struct Walkway {
    corridor: Vec<bool>,
    steps: Vec<u8>,
    centres: Vec<[f64; 2]>,
    spacing: f64,
    /// Luminance lift on the corridor, 0 to 0.5.
    pub lift: f32,
    /// Calm away from it, 0 to 1.
    pub calm: f32,
}

impl Walkway {
    /// The walkway of `corridor` and `thresholds` hexes (off-grid entries
    /// ignored), with every hex centre placed on the ground by `ground`
    /// (map screen point to ground point).
    pub fn new(
        corridor: &[i32],
        thresholds: &[i32],
        lift: f32,
        calm: f32,
        ground: impl Fn([f64; 2]) -> [f64; 2],
    ) -> Walkway {
        let grid = HexGrid::default();
        let mut on = vec![false; HEXES];
        for &h in corridor.iter().chain(thresholds) {
            if let Ok(h) = usize::try_from(h)
                && h < HEXES
            {
                on[h] = true;
            }
        }
        let mut steps = vec![3u8; HEXES];
        let mut edge: Vec<i32> = (0..HEXES as i32).filter(|&h| on[h as usize]).collect();
        for &h in &edge {
            steps[h as usize] = 0;
        }
        for step in 1..3u8 {
            let mut next = Vec::new();
            for h in edge {
                for n in neighbours(h) {
                    let n = n as usize;
                    if steps[n] > step {
                        steps[n] = step;
                        next.push(n as i32);
                    }
                }
            }
            edge = next;
        }
        let centres: Vec<[f64; 2]> = (0..HEXES as i32)
            .map(|h| {
                let c = grid.hex_center(h).unwrap_or([0, 0]);
                ground([c[0] as f64, c[1] as f64])
            })
            .collect();
        let middle = 100 * 200 + 100;
        let gaps: Vec<f64> = neighbours(middle)
            .map(|n| distance(centres[middle as usize], centres[n as usize]))
            .collect();
        let spacing = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
        Walkway {
            corridor: on,
            steps,
            centres,
            spacing: if spacing.is_finite() && spacing > 0.0 {
                spacing
            } else {
                1.0
            },
            lift: lift.clamp(0.0, 0.5),
            calm: calm.clamp(0.0, 1.0),
        }
    }

    /// Whether the tone changes nothing.
    pub fn is_identity(&self) -> bool {
        self.lift == 0.0 && self.calm == 0.0
    }

    /// Whether `hex` is a corridor (or threshold) hex.
    pub fn is_corridor(&self, hex: i32) -> bool {
        usize::try_from(hex)
            .ok()
            .and_then(|h| self.corridor.get(h).copied())
            .unwrap_or(false)
    }

    /// The mean hex spacing on the ground.
    pub fn spacing(&self) -> f64 {
        self.spacing
    }

    /// The corridor weight, 0 to 1, of a floor point on hex `own` at
    /// ground point `p` (module notes).
    pub fn weight(&self, own: i32, p: [f64; 2]) -> f64 {
        let Some(&s) = usize::try_from(own).ok().and_then(|h| self.steps.get(h)) else {
            return 0.0;
        };
        if s > 2 {
            return 0.0;
        }
        let mut best = 0.0f64;
        let mut ring = vec![own];
        let mut seen = vec![own];
        for _ in 0..=2 {
            let mut next = Vec::new();
            for &h in &ring {
                if self.corridor[h as usize] {
                    let d = distance(self.centres[h as usize], p) / self.spacing;
                    let x = ((WALKWAY_EDGE - d) / (WALKWAY_EDGE - WALKWAY_FULL)).clamp(0.0, 1.0);
                    best = best.max(x * x * (3.0 - 2.0 * x));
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
        best
    }

    /// The tone of a floor colour of corridor weight `w` (module notes);
    /// `None` when it changes nothing.
    pub fn apply_rgb(&self, rgb: [u8; 3], w: f64) -> Option<[u8; 3]> {
        let w = if w.is_finite() {
            w.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let lift = f64::from(self.lift) * w;
        let calm = f64::from(self.calm) * (1.0 - w);
        if lift <= 0.0 && calm <= 0.0 {
            return None;
        }
        let mut out = rgb;
        if calm > 0.0 {
            // `Tone::IDENTITY.calmed(calm)` (gamma 1), without its table.
            let k = calm.min(1.0) as f32;
            let gain = f64::from(1.0 - crate::tone::CALM_GAIN * k);
            let saturation = f64::from(1.0 - crate::tone::CALM_SATURATION * k);
            let contrast = f64::from(1.0 - crate::tone::CALM_CONTRAST * k);
            let c = out.map(|v| (f64::from(v) / 255.0 * gain).clamp(0.0, 1.0));
            let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            out = c.map(|v| {
                let v = y + (v - y) * saturation;
                let v = (v - 0.5) * contrast + 0.5;
                (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
            });
        }
        if lift > 0.0 {
            let c = out.map(|v| f64::from(v) / 255.0);
            let y = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).clamp(0.0, 1.0);
            let gain = 1.0 + lift * (1.0 - 0.5 * y);
            out = c.map(|v| ((v * gain).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
        Some(out)
    }
}

fn neighbours(hex: i32) -> impl Iterator<Item = i32> {
    (0..6u8).filter_map(move |o| HexGrid::neighbor(hex, o).ok().flatten())
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(p: [f64; 2]) -> [f64; 2] {
        p
    }

    fn centre(h: i32) -> [f64; 2] {
        let c = HexGrid::default().hex_center(h).unwrap();
        [c[0] as f64, c[1] as f64]
    }

    #[test]
    fn the_weight_is_full_on_the_corridor_and_falls_off_softly() {
        let line: Vec<i32> = (90..110).map(|c| 100 * 200 + c).collect();
        let w = Walkway::new(&line, &[], 0.1, 0.2, screen);
        let on = 100 * 200 + 100;
        assert_eq!(w.weight(on, centre(on)), 1.0);
        // One step off the line: partly; three steps: nothing.
        let one = 101 * 200 + 100;
        let three = 103 * 200 + 100;
        let w1 = w.weight(one, centre(one));
        assert!(w1 > 0.0 && w1 < 1.0, "{w1}");
        assert_eq!(w.weight(three, centre(three)), 0.0);
        // Continuous: points between two centres change little.
        let (a, b) = (centre(on), centre(one));
        let mut last = 1.0;
        for k in 0..=20 {
            let t = f64::from(k) / 20.0;
            let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let own = if t < 0.5 { on } else { one };
            let now = w.weight(own, p);
            assert!((now - last).abs() < 0.35, "{t}: {last} -> {now}");
            last = now;
        }
    }

    #[test]
    fn the_tone_lifts_the_walkway_keeps_hue_and_calms_the_rest() {
        let w = Walkway::new(&[20100], &[], 0.12, 0.3, screen);
        let c = [90, 70, 50];
        let lit = w.apply_rgb(c, 1.0).unwrap();
        assert!(lit.iter().zip(c).all(|(a, b)| *a > b));
        assert!(lit[0] > lit[1] && lit[1] > lit[2]);
        let calm = w.apply_rgb(c, 0.0).unwrap();
        let luma = |c: [u8; 3]| 0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]);
        assert!(luma(calm) < luma(c));
        // Bright pixels gain relatively less than dark ones: no glow.
        let bright = [220, 220, 220];
        let gain = |c: [u8; 3]| luma(w.apply_rgb(c, 1.0).unwrap()) / luma(c);
        assert!(gain(bright) < gain([40, 40, 40]));
        // The calm is the ground calm of `Tone::calmed`.
        for k in [0.1f32, 0.3, 1.0] {
            let only = Walkway::new(&[20100], &[], 0.0, k, screen);
            assert_eq!(
                only.apply_rgb(c, 0.0),
                Some(crate::Tone::IDENTITY.calmed(k).apply_rgb(c))
            );
        }
        let none = Walkway::new(&[20100], &[], 0.0, 0.0, screen);
        assert!(none.is_identity());
        assert_eq!(none.apply_rgb(c, 1.0), None);
        assert_eq!(none.apply_rgb(c, 0.0), None);
    }
}
