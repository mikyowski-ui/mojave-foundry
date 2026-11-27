//! Legibility lighting for painted map images, applied before quantizing.
//!
//! The key light and ambient of a [`crate::Calibration`] light every
//! surface of a scene alike. Rust and sheet metal in shade then resolve to
//! a narrow band of dark browns, and the palette, which holds few dark
//! entries, crushes that band to black-brown noise. [`Lighting`] is a
//! small, deterministic post-process on the resolved RGBA8 of a render, in
//! the same place [`crate::Tone`] acts (after the resolve, before the
//! palette map), with three dials in `0..=1`. Every default is 0, the
//! identity, which leaves every byte as it was.
//!
//! Per opaque pixel, on display values `c` in `0..=1` with luma
//! `y = 0.2126 r + 0.7152 g + 0.0722 b`, given the pixel's [`Surface`]:
//!
//! 1. **Hemisphere ambient lift** (`ambient_lift`, `a`). A sky light from
//!    above: the surface's share of it is `h = clamp(0.5 + 0.5 · up, 0, 1)`
//!    (1 facing straight up, 0.5 for a vertical wall, 0 facing down), and
//!    the colour is multiplied by `1 + a · h · (1 − y)²`. The gain is
//!    largest on dark pixels and vanishes on bright ones, so shadows open
//!    up without washing out lit faces, and it keeps the hue (a product,
//!    not an added grey). At `a = 1` a floor pixel of luma 0.1 gains 81 %,
//!    a wall pixel of the same luma 40 %.
//! 2. **Floor calm** (`floor_calm`, `k`), on walkable surfaces only
//!    ([`Surface::floor`]): the ground calm of
//!    [`crate::ClassTones::calmed`], `Tone::IDENTITY.calmed(k)`: the floor a
//!    little darker, flatter and less saturated than the walls and props
//!    standing on it, so structure reads in front of the ground. Vertical
//!    walls and props are left as they are.
//! 3. **Shadow floor** (`shadow_floor`, `s`). The luma is raised softly to
//!    at least `f = 0.25 · s`: the target is `sqrt(y² + f²)`, reached by
//!    scaling the colour (at most 4 times, so hue survives) and, for what
//!    is still missing (near black), by adding grey. Bright pixels barely
//!    move; nothing ends darker than `f`. It comes last, so nothing the
//!    other steps do sinks below it.
//!
//! Results are clamped to `0..=1` and rounded. Alpha never changes and
//! transparent pixels are left alone. Only IEEE basic operations (and the
//! square root, which IEEE rounds exactly) are used, so the bytes are the
//! same on every machine.
//!
//! **Threshold cues.** Floor cues laid by later stages (door frames, stair
//! treads) are composited after this pass, so it never dims or calms them:
//! run it on the render, then lay the cues, then quantize.

use crate::{RenderError, Tone};

/// What a pixel's surface is, for [`Lighting`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    /// The upward component of the surface's unit normal, `-1..=1` (1 is a
    /// floor, 0 a vertical wall). Out of range values are clamped.
    pub up: f32,
    /// A walkable surface (floor, ground): it takes the floor calm.
    pub floor: bool,
}

impl Surface {
    /// A walkable floor facing straight up.
    pub const FLOOR: Surface = Surface {
        up: 1.0,
        floor: true,
    };
    /// A vertical wall.
    pub const WALL: Surface = Surface {
        up: 0.0,
        floor: false,
    };

    /// A non-walkable surface whose normal has this upward component.
    pub fn structure(up: f32) -> Surface {
        Surface { up, floor: false }
    }
}

/// The legibility dials (module documentation). [`Lighting::IDENTITY`]
/// (every dial 0) changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Lighting {
    /// Hemisphere ambient lift, 0 to 1.
    pub ambient_lift: f32,
    /// Shadow floor, 0 to 1: the darkest luma kept is a quarter of it.
    pub shadow_floor: f32,
    /// Floor calm against structure, 0 to 1.
    pub floor_calm: f32,
}

/// The luma one unit of [`Lighting::shadow_floor`] keeps.
const SHADOW_SPAN: f64 = 0.25;
/// The most the shadow floor scales a colour before it adds grey.
const SHADOW_MAX_GAIN: f64 = 4.0;

fn luma(c: [f64; 3]) -> f64 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

impl Lighting {
    /// The dials that change nothing.
    pub const IDENTITY: Lighting = Lighting {
        ambient_lift: 0.0,
        shadow_floor: 0.0,
        floor_calm: 0.0,
    };

    /// Whether every dial is exactly 0.
    pub fn is_identity(&self) -> bool {
        *self == Lighting::IDENTITY
    }

    /// Checks every dial against `0..=1`.
    pub fn validate(&self) -> Result<(), RenderError> {
        for (key, value) in [
            ("ambient_lift", self.ambient_lift),
            ("shadow_floor", self.shadow_floor),
            ("floor_calm", self.floor_calm),
        ] {
            if !(value.is_finite() && (0.0..=1.0).contains(&value)) {
                return Err(RenderError::InvalidCalibration {
                    key,
                    reason: format!("lighting {key} {value} is outside [0, 1]"),
                });
            }
        }
        Ok(())
    }

    /// The floor calm's tone.
    fn calm(&self) -> Tone {
        Tone::IDENTITY.calmed(self.floor_calm)
    }

    /// The dials applied to one colour on `surface`.
    pub fn apply_rgb(&self, rgb: [u8; 3], surface: Surface) -> [u8; 3] {
        if self.is_identity() {
            return rgb;
        }
        self.curve(rgb, surface, &self.calm())
    }

    fn curve(&self, rgb: [u8; 3], surface: Surface, calm: &Tone) -> [u8; 3] {
        let round = |c: [f64; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        let mut c = rgb.map(|v| f64::from(v) / 255.0);
        // 1. Hemisphere lift.
        let lift = f64::from(self.ambient_lift);
        if lift > 0.0 {
            let up = f64::from(surface.up);
            let up = if up.is_finite() {
                up.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let h = (0.5 + 0.5 * up).clamp(0.0, 1.0);
            let dark = 1.0 - luma(c).clamp(0.0, 1.0);
            let gain = 1.0 + lift * h * dark * dark;
            c = c.map(|v| (v * gain).min(1.0));
        }
        // 2. Floor calm.
        if surface.floor && !calm.is_identity() {
            let toned = calm.apply_rgb(round(c));
            c = toned.map(|v| f64::from(v) / 255.0);
        }
        // 3. Shadow floor.
        let floor = SHADOW_SPAN * f64::from(self.shadow_floor);
        if floor > 0.0 {
            let y = luma(c);
            let target = (y * y + floor * floor).sqrt();
            if target > y {
                if y > 1.0e-6 {
                    let gain = (target / y).min(SHADOW_MAX_GAIN);
                    c = c.map(|v| (v * gain).min(1.0));
                }
                let missing = target - luma(c);
                if missing > 0.0 {
                    c = c.map(|v| (v + missing).min(1.0));
                }
            }
        }
        round(c)
    }

    /// Applies the dials to every opaque pixel (alpha not 0) of a straight
    /// RGBA8 buffer, all on one `surface`, in place.
    pub fn apply(&self, rgba: &mut [u8], surface: Surface) {
        self.apply_with(rgba, |_| surface);
    }

    /// [`Lighting::apply`] with each pixel's own surface: `surface(i)` for
    /// pixel `i` (bytes `4 i .. 4 i + 4`). A buffer whose length is not a
    /// multiple of 4 leaves its last bytes alone.
    pub fn apply_with(&self, rgba: &mut [u8], surface: impl Fn(usize) -> Surface) {
        if self.is_identity() {
            return;
        }
        let calm = self.calm();
        for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if px[3] != 0 {
                let [r, g, b] = self.curve([px[0], px[1], px[2]], surface(i), &calm);
                px[0] = r;
                px[1] = g;
                px[2] = b;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luma8(c: [u8; 3]) -> f64 {
        luma(c.map(|v| f64::from(v) / 255.0))
    }

    #[test]
    fn identity_changes_nothing() {
        let mut rgba: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, 255]).collect();
        let before = rgba.clone();
        Lighting::IDENTITY.apply(&mut rgba, Surface::FLOOR);
        Lighting::default().apply_with(&mut rgba, |_| Surface::WALL);
        assert_eq!(rgba, before);
        assert!(Lighting::default().is_identity());
        assert_eq!(
            Lighting::IDENTITY.apply_rgb([1, 2, 3], Surface::WALL),
            [1, 2, 3]
        );
    }

    #[test]
    fn the_lift_opens_shadows_more_than_highlights_and_floors_more_than_walls() {
        let lighting = Lighting {
            ambient_lift: 1.0,
            ..Lighting::IDENTITY
        };
        let dark = [40, 28, 20];
        let bright = [220, 200, 180];
        let gain = |c: [u8; 3], s: Surface| luma8(lighting.apply_rgb(c, s)) / luma8(c);
        assert!(gain(dark, Surface::WALL) > gain(bright, Surface::WALL));
        assert!(gain(dark, Surface::FLOOR) > gain(dark, Surface::WALL));
        assert!(gain(dark, Surface::structure(-1.0)) <= 1.0 + 1.0e-9);
        // Hue survives: the channel order and rough ratios stay.
        let lit = lighting.apply_rgb(dark, Surface::FLOOR);
        assert!(lit[0] > lit[1] && lit[1] > lit[2]);
        assert!((f64::from(lit[0]) / f64::from(lit[2]) - 2.0).abs() < 0.15);
    }

    #[test]
    fn the_shadow_floor_keeps_every_pixel_off_black() {
        let lighting = Lighting {
            shadow_floor: 0.4,
            ..Lighting::IDENTITY
        };
        let floor = SHADOW_SPAN * 0.4;
        for c in [[0, 0, 0], [3, 2, 1], [20, 10, 5], [12, 12, 12]] {
            let out = lighting.apply_rgb(c, Surface::WALL);
            assert!(luma8(out) >= floor - 1.0 / 255.0, "{c:?} -> {out:?}");
        }
        // Bright pixels barely move.
        let out = lighting.apply_rgb([200, 180, 160], Surface::WALL);
        assert!(
            out.iter()
                .zip([200u8, 180, 160])
                .all(|(a, b)| a.abs_diff(b) <= 3)
        );
        // A dark brown stays brown, not grey.
        let out = lighting.apply_rgb([30, 15, 5], Surface::WALL);
        assert!(out[0] > out[1] && out[1] > out[2], "{out:?}");
    }

    #[test]
    fn floor_calm_sets_walkable_ground_back_from_walls() {
        let lighting = Lighting {
            floor_calm: 1.0,
            ..Lighting::IDENTITY
        };
        let c = [150, 110, 80];
        let floor = lighting.apply_rgb(c, Surface::FLOOR);
        let wall = lighting.apply_rgb(c, Surface::WALL);
        assert_eq!(wall, c);
        assert!(luma8(floor) < luma8(wall));
        let chroma = |c: [u8; 3]| c.iter().max().unwrap() - c.iter().min().unwrap();
        assert!(chroma(floor) < chroma(wall));
        assert_eq!(floor, Tone::IDENTITY.calmed(1.0).apply_rgb(c));
    }

    #[test]
    fn buffers_keep_alpha_and_transparent_pixels() {
        let lighting = Lighting {
            ambient_lift: 0.5,
            shadow_floor: 0.5,
            floor_calm: 0.5,
        };
        let mut rgba = vec![10, 10, 10, 255, 10, 10, 10, 0, 90, 60, 30, 255];
        lighting.apply_with(&mut rgba, |i| {
            if i == 0 {
                Surface::FLOOR
            } else {
                Surface::WALL
            }
        });
        assert_eq!(rgba[3], 255);
        assert_eq!(&rgba[4..8], &[10, 10, 10, 0]);
        assert_ne!(&rgba[0..3], &[10, 10, 10]);
        let again = {
            let mut b = vec![10, 10, 10, 255, 10, 10, 10, 0, 90, 60, 30, 255];
            lighting.apply_with(&mut b, |i| {
                if i == 0 {
                    Surface::FLOOR
                } else {
                    Surface::WALL
                }
            });
            b
        };
        assert_eq!(rgba, again);
    }

    #[test]
    fn validation_rejects_out_of_range_dials() {
        assert!(Lighting::IDENTITY.validate().is_ok());
        for bad in [
            Lighting {
                ambient_lift: -0.1,
                ..Lighting::IDENTITY
            },
            Lighting {
                shadow_floor: 1.5,
                ..Lighting::IDENTITY
            },
            Lighting {
                floor_calm: f32::NAN,
                ..Lighting::IDENTITY
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }
}
