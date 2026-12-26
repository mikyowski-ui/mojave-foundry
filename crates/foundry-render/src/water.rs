//! Water appearance decoded from `WATR` records (`docs/contracts.md` 14.227).
//!
//! Pure data and shading: read shallow/deep/reflection colours, opacity and
//! depth transition distance from `WATR` subrecords (`ANAM`, `DNAM` or legacy
//! `DATA`) and shade a flat water surface as translucent tint over the painted
//! floor or terrain underneath.

use std::collections::BTreeMap;

use crate::Projection;

/// Source units along one side of an exterior cell (`mir::CELL_UNITS`).
const CELL_UNITS: f32 = 4096.0;

/// Maximum water opacity so the painted floor underneath remains dimly visible
/// even in deep or high-`ANAM` water.
pub const MAX_WATER_ALPHA: f32 = 0.90;

/// Base opacity scale applied to `WATR` `ANAM` (`0..=100` percent) so puddles
/// with `ANAM = 80..100` stay see-through over their ground texture.
const BASE_OPACITY_SCALE: f32 = 0.75;

/// Depth-driven opacity scale applied to `sqrt(depth_t)`.
const DEPTH_OPACITY_SCALE: f32 = 0.85;

/// Distance in source units over which a terrain shoreline feathers from
/// transparent to full surface opacity, avoiding aliased edges where the land
/// height crosses the water plane.
const SHORELINE_FEATHER_UNITS: f32 = 2.0;

/// Maximum grazing Fresnel reflection mix onto the water body colour.
const MAX_REFLECTION_MIX: f32 = 0.35;

/// Minimum length of the visual properties block in `WATR` `DNAM` (184 or 196
/// bytes) and legacy `DATA` (184 bytes followed by a 2-byte `u16` damage).
const VISUAL_BLOCK_MIN: usize = 184;

/// Legacy `WATR` `DATA` length: 184-byte visual block plus 2-byte `u16` damage.
const LEGACY_DATA_LEN: usize = 186;

/// Visual properties of a `WATR` record, shared by placed water surfaces
/// (`PWAT`) and cell water (`CELL` `XCLW`/`XCWT`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterLook {
    /// Shallow water tint `(R, G, B)` (`buf[40..43]`).
    pub shallow_rgb: [u8; 3],
    /// Deep water tint `(R, G, B)` (`buf[44..47]`).
    pub deep_rgb: [u8; 3],
    /// Grazing reflection tint `(R, G, B)` (`buf[48..51]`).
    pub reflection_rgb: [u8; 3],
    /// Base opacity percent (`0..=100`, from `ANAM`).
    pub opacity: u8,
    /// Reflection weight (`0.0..=1.0`, from `buf[20..24]`).
    pub reflectivity: f32,
    /// Fresnel base amount (`0.0..=1.0`, from `buf[24..28]`).
    pub fresnel: f32,
    /// Above-water fog near distance in source units (`buf[32..36]`).
    pub fog_near: f32,
    /// Above-water fog far / shallow-to-deep transition distance in source
    /// units (`buf[36..40]`).
    pub fog_far: f32,
}

impl WaterLook {
    /// Decodes a `WATR` record's visual fields from its raw subrecords.
    ///
    /// Supports both the standard layout (`DNAM` of 184 or 196 bytes) and the
    /// legacy layout (`DATA` of 186 bytes when `DNAM` is absent); both share
    /// identical offsets across Fallout 3 and Fallout: New Vegas.
    pub fn from_subrecords<'a>(
        subrecords: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Option<Self> {
        let mut opacity: Option<u8> = None;
        let mut dnam: Option<&'a [u8]> = None;
        let mut legacy_data: Option<&'a [u8]> = None;
        for (sig, data) in subrecords {
            match sig {
                "ANAM" if data.len() == 1 => opacity = Some(data[0].min(100)),
                "DNAM" if data.len() >= VISUAL_BLOCK_MIN => dnam = Some(data),
                "DATA" if data.len() == LEGACY_DATA_LEN => {
                    legacy_data = Some(&data[..VISUAL_BLOCK_MIN])
                }
                _ => {}
            }
        }
        let buf = dnam.or(legacy_data)?;
        let f32_at = |offset: usize| -> f32 {
            f32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ])
        };
        let reflectivity = {
            let v = f32_at(20);
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let fresnel = {
            let v = f32_at(24);
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.02
            }
        };
        let fog_near = {
            let v = f32_at(32);
            if v.is_finite() { v } else { 0.0 }
        };
        let fog_far = {
            let v = f32_at(36);
            if v.is_finite() && v > 0.0 { v } else { 64.0 }
        };
        Some(WaterLook {
            shallow_rgb: [buf[40], buf[41], buf[42]],
            deep_rgb: [buf[44], buf[45], buf[46]],
            reflection_rgb: [buf[48], buf[49], buf[50]],
            opacity: opacity.unwrap_or(50),
            reflectivity,
            fresnel,
            fog_near,
            fog_far,
        })
    }

    /// Computes `(water_rgb, alpha)` for water of vertical depth `water_depth`
    /// (in source units above the submerged floor/terrain) viewed at
    /// `cos_view = |n · view|`.
    ///
    /// When `shoreline_feather` is `true` (continuous terrain basin), the
    /// shallowest [`SHORELINE_FEATHER_UNITS`] ramp smoothly from transparent.
    pub fn shade(
        &self,
        water_depth: f32,
        cos_view: f32,
        shoreline_feather: bool,
    ) -> ([u8; 3], f32) {
        let d = water_depth.max(0.0);
        let near = self.fog_near.max(0.0);
        let span = (self.fog_far - near).max(1.0);
        let depth_t = ((d - near).max(0.0) / span).clamp(0.0, 1.0);

        let mut rgb = [0.0f32; 3];
        for k in 0..3 {
            let s = f32::from(self.shallow_rgb[k]);
            let dp = f32::from(self.deep_rgb[k]);
            rgb[k] = s + (dp - s) * depth_t;
        }

        let cos_v = cos_view.abs().clamp(0.0, 1.0);
        let schlick = self.fresnel + (1.0 - self.fresnel) * (1.0 - cos_v).powi(5);
        let refl_w = (self.reflectivity * schlick).clamp(0.0, MAX_REFLECTION_MIX);
        for (k, ch) in rgb.iter_mut().enumerate() {
            let r = f32::from(self.reflection_rgb[k]);
            *ch += (r - *ch) * refl_w;
        }

        let base_a = (f32::from(self.opacity.min(100)) / 100.0) * BASE_OPACITY_SCALE;
        let depth_a = depth_t.sqrt() * DEPTH_OPACITY_SCALE;
        let mut alpha = (base_a + (1.0 - base_a) * depth_a).clamp(0.0, MAX_WATER_ALPHA);
        if shoreline_feather {
            alpha *= (d / SHORELINE_FEATHER_UNITS).clamp(0.0, 1.0);
        }

        let out = rgb.map(|c| c.round().clamp(0.0, 255.0) as u8);
        (out, alpha)
    }

    /// Canonical 26-byte representation for deterministic map/ground cache keys.
    pub fn cache_bytes(&self) -> [u8; 26] {
        let mut out = [0u8; 26];
        out[0..3].copy_from_slice(&self.shallow_rgb);
        out[3..6].copy_from_slice(&self.deep_rgb);
        out[6..9].copy_from_slice(&self.reflection_rgb);
        out[9] = self.opacity;
        out[10..14].copy_from_slice(&self.reflectivity.to_bits().to_le_bytes());
        out[14..18].copy_from_slice(&self.fresnel.to_bits().to_le_bytes());
        out[18..22].copy_from_slice(&self.fog_near.to_bits().to_le_bytes());
        out[22..26].copy_from_slice(&self.fog_far.to_bits().to_le_bytes());
        out
    }
}

/// Straight-alpha blends `water_rgb` over `dst_rgb` by `alpha` (`0.0..=1.0`).
pub fn blend_water(dst_rgb: [u8; 3], water_rgb: [u8; 3], alpha: f32) -> [u8; 3] {
    let a = alpha.clamp(0.0, 1.0);
    [0, 1, 2].map(|k| {
        let d = f32::from(dst_rgb[k]);
        let w = f32::from(water_rgb[k]);
        (d + (w - d) * a).round().clamp(0.0, 255.0) as u8
    })
}

/// Water level and appearance of one cell (`CELL` `HAS_WATER` + `XCLW`/`XCWT`
/// or worldspace `DNAM`/`NAM2`, contracts 14.227).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellWater {
    /// Water surface height `z_water` in source units.
    pub height: f32,
    /// Decoded `WATR` appearance.
    pub look: WaterLook,
}

/// Cell water coverage of one map (either a single interior cell or a table of
/// exterior `(cell_x, cell_y)` entries).
#[derive(Debug, Clone, PartialEq)]
pub enum CellWaterMap {
    /// One interior cell's water plane (applied only where painted indoor
    /// surfaces lie below `height` and `height` is below the storey's ceiling
    /// cut).
    Interior(CellWater),
    /// Exterior cells carrying cell water, keyed by `(cell_x, cell_y)`.
    Exterior(BTreeMap<(i32, i32), CellWater>),
}

impl CellWaterMap {
    /// Whether no cell has water.
    pub fn is_empty(&self) -> bool {
        match self {
            CellWaterMap::Interior(_) => false,
            CellWaterMap::Exterior(cells) => cells.is_empty(),
        }
    }

    /// Cell water at source coordinate `(x, y)`, if any.
    pub fn at(&self, x: f32, y: f32) -> Option<CellWater> {
        match self {
            CellWaterMap::Interior(cw) => Some(*cw),
            CellWaterMap::Exterior(cells) => {
                if !(x.is_finite() && y.is_finite()) {
                    return None;
                }
                let cx = (x / CELL_UNITS).floor() as i32;
                let cy = (y / CELL_UNITS).floor() as i32;
                cells.get(&(cx, cy)).copied()
            }
        }
    }

    /// Deterministic byte encoding for cache keys.
    pub fn cache_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            CellWaterMap::Interior(cw) => {
                out.push(1);
                out.extend_from_slice(&cw.height.to_bits().to_le_bytes());
                out.extend_from_slice(&cw.look.cache_bytes());
            }
            CellWaterMap::Exterior(cells) => {
                out.push(2);
                out.extend_from_slice(&(cells.len() as u64).to_le_bytes());
                for (&(cx, cy), cw) in cells {
                    out.extend_from_slice(&cx.to_le_bytes());
                    out.extend_from_slice(&cy.to_le_bytes());
                    out.extend_from_slice(&cw.height.to_bits().to_le_bytes());
                    out.extend_from_slice(&cw.look.cache_bytes());
                }
            }
        }
        out
    }
}

/// Cosine of the angle between the horizontal water surface normal `(0, 0, 1)`
/// and `projection`'s view direction in physical metres.
pub fn water_view_cos(projection: &Projection) -> f32 {
    let v = projection.view_direction();
    let tm = f64::from(projection.tile_units());
    let sm = f64::from(projection.storey_units());
    let vx = f64::from(v[0]) * tm;
    let vy = f64::from(v[1]) * tm;
    let vz = f64::from(v[2]) * sm;
    let len = (vx * vx + vy * vy + vz * vz).sqrt();
    if len.is_finite() && len > 0.0 {
        (vz.abs() / len).clamp(0.0, 1.0) as f32
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn sample_visual(
        len: usize,
        reflectivity: f32,
        fresnel: f32,
        fog_near: f32,
        fog_far: f32,
        shallow: [u8; 3],
        deep: [u8; 3],
        refl: [u8; 3],
    ) -> Vec<u8> {
        let mut buf = vec![0u8; len];
        buf[20..24].copy_from_slice(&reflectivity.to_le_bytes());
        buf[24..28].copy_from_slice(&fresnel.to_le_bytes());
        buf[32..36].copy_from_slice(&fog_near.to_le_bytes());
        buf[36..40].copy_from_slice(&fog_far.to_le_bytes());
        buf[40..43].copy_from_slice(&shallow);
        buf[44..47].copy_from_slice(&deep);
        buf[48..51].copy_from_slice(&refl);
        buf
    }

    #[test]
    fn decodes_standard_dnam_196_and_184_and_legacy_data_186() {
        let dnam196 = sample_visual(
            196,
            0.7,
            0.02,
            0.0,
            8.0,
            [38, 41, 14],
            [104, 83, 55],
            [116, 209, 88],
        );
        let look = WaterLook::from_subrecords([("ANAM", &[80u8][..]), ("DNAM", &dnam196[..])])
            .expect("decode DNAM 196");
        assert_eq!(look.opacity, 80);
        assert_eq!(look.shallow_rgb, [38, 41, 14]);
        assert_eq!(look.deep_rgb, [104, 83, 55]);
        assert_eq!(look.reflection_rgb, [116, 209, 88]);
        assert_eq!(look.fog_far, 8.0);

        let dnam184 = dnam196[..184].to_vec();
        let look184 = WaterLook::from_subrecords([("ANAM", &[0u8][..]), ("DNAM", &dnam184[..])])
            .expect("decode DNAM 184");
        assert_eq!(look184.opacity, 0);
        assert_eq!(look184.shallow_rgb, [38, 41, 14]);

        let mut data186 = dnam184.clone();
        data186.extend_from_slice(&5u16.to_le_bytes());
        let look186 = WaterLook::from_subrecords([("ANAM", &[50u8][..]), ("DATA", &data186[..])])
            .expect("decode legacy DATA 186");
        assert_eq!(look186.opacity, 50);
        assert_eq!(look186.deep_rgb, [104, 83, 55]);

        // Modern 2-byte DATA alone without DNAM is not a visual block.
        assert!(
            WaterLook::from_subrecords([("ANAM", &[50u8][..]), ("DATA", &[0, 0][..])]).is_none()
        );
    }

    #[test]
    fn shading_ramps_shallow_to_deep_and_stays_translucent() {
        let look = WaterLook {
            shallow_rgb: [60, 71, 37],
            deep_rgb: [47, 128, 81],
            reflection_rgb: [80, 100, 60],
            opacity: 0,
            reflectivity: 0.5,
            fresnel: 0.02,
            fog_near: 0.0,
            fog_far: 80.0,
        };
        let (_, a0) = look.shade(0.0, 0.5, true);
        let (c_mid, a_mid) = look.shade(26.0, 0.5, true);
        let (c_deep, a_deep) = look.shade(200.0, 0.5, true);
        assert_eq!(a0, 0.0, "ANAM=0 at shoreline must be fully transparent");
        assert!(a_mid > 0.3 && a_mid < a_deep);
        assert!(a_deep <= MAX_WATER_ALPHA);
        assert!(c_deep[1] > c_mid[1], "green channel deepens with depth");

        let opaque_puddle = WaterLook {
            opacity: 100,
            ..look
        };
        let (_, a_flat) = opaque_puddle.shade(0.0, 0.5, false);
        assert!(a_flat > 0.5 && a_flat <= MAX_WATER_ALPHA);
        let (_, a_shore) = opaque_puddle.shade(0.0, 0.5, true);
        assert_eq!(
            a_shore, 0.0,
            "terrain shoreline feathers to 0 at zero depth"
        );
    }
}
