//! The reference software rasterizer.
//!
//! Vertices are snapped to a fixed-point grid of [`SUBSTEPS`] steps per
//! sub-sample in *absolute* screen coordinates. Edge functions are exact
//! integers, sub-sample centres sit at half steps, and ties go by the
//! top-left rule, so a sub-sample's coverage and attributes do not depend
//! on the window being rendered: adjacent `Window::Rect` renders tile one
//! large render exactly. Attributes are interpolated affinely (parallel
//! projection has no perspective).

use crate::prepare::{PixelRect, Prepared, SUBSTEPS, Tri, Vertex, prepare};
use crate::resolve::{ResolveSettings, Samples, resolve};
use crate::texture::MipChain;
use crate::{Backend, Calibration, Projection, RenderError, RenderOutput, Renderer, Scene, Window};

/// The reference path: deterministic everywhere, byte for byte.
#[derive(Debug, Clone)]
pub struct CpuRenderer {
    calibration: Calibration,
    projection: Projection,
}

impl CpuRenderer {
    /// A CPU renderer for a validated calibration.
    pub fn new(calibration: &Calibration) -> Result<Self, RenderError> {
        Ok(CpuRenderer {
            calibration: calibration.clone(),
            projection: Projection::new(calibration)?,
        })
    }

    /// A CPU renderer drawing through `projection` instead of the one the
    /// calibration gives (for instance [`Projection::orthographic`]).
    pub fn with_projection(
        calibration: &Calibration,
        projection: Projection,
    ) -> Result<Self, RenderError> {
        calibration.validate()?;
        Ok(CpuRenderer {
            calibration: calibration.clone(),
            projection,
        })
    }

    /// The projection in use.
    pub fn projection(&self) -> &Projection {
        &self.projection
    }

    /// [`Renderer::render`] plus an id buffer: per output pixel, the index
    /// in `scene.instances` of the instance whose sub-sample is nearest
    /// among the pixel's covered ones, [`NO_INSTANCE`] where the pixel is
    /// transparent. The image is the one [`Renderer::render`] returns.
    pub fn render_with_ids(
        &mut self,
        scene: &Scene,
        window: Window,
    ) -> Result<(RenderOutput, Vec<u32>), RenderError> {
        let prepared = prepare(&self.calibration, &self.projection, scene, window)?;
        let ss = self.calibration.supersample;
        let (samples, sample_ids) =
            rasterize_with(&prepared, &Shade::new(&self.calibration), ss, true);
        let alpha_threshold = scene_alpha_threshold(&self.calibration, scene);
        let output = finish(
            &self.calibration,
            prepared,
            &samples,
            alpha_threshold,
            Backend::Cpu,
        );
        let (w, h) = (output.width as usize, output.height as usize);
        let ss = ss.max(1) as usize;
        let mut ids = vec![NO_INSTANCE; w * h];
        for y in 0..h {
            for x in 0..w {
                if output.rgba[(y * w + x) * 4 + 3] == 0 {
                    continue;
                }
                let mut best = (f32::INFINITY, NO_INSTANCE);
                for sy in 0..ss {
                    let row = (y * ss + sy) * samples.width + x * ss;
                    for i in row..row + ss {
                        if samples.color[i][3] >= 128 && samples.depth[i] < best.0 {
                            best = (samples.depth[i], sample_ids[i]);
                        }
                    }
                }
                ids[y * w + x] = best.1;
            }
        }
        Ok((output, ids))
    }
}

/// The id of no instance in [`CpuRenderer::render_with_ids`].
pub const NO_INSTANCE: u32 = u32::MAX;

impl Renderer for CpuRenderer {
    fn render(&mut self, scene: &Scene, window: Window) -> Result<RenderOutput, RenderError> {
        let prepared = prepare(&self.calibration, &self.projection, scene, window)?;
        let samples = rasterize(
            &prepared,
            &Shade::new(&self.calibration),
            self.calibration.supersample,
        );
        let alpha_threshold = scene_alpha_threshold(&self.calibration, scene);
        Ok(finish(
            &self.calibration,
            prepared,
            &samples,
            alpha_threshold,
            Backend::Cpu,
        ))
    }

    fn backend(&self) -> Backend {
        Backend::Cpu
    }
}

/// The resolve coverage threshold for `scene`: the lowest finite override any
/// instance sets, else the calibration's own.
pub(crate) fn scene_alpha_threshold(calibration: &Calibration, scene: &Scene) -> f32 {
    scene
        .instances
        .iter()
        .filter_map(|i| i.alpha_threshold)
        .filter(|t| t.is_finite())
        .map(|t| t.clamp(0.0, 1.0))
        .fold(None::<f32>, |a, b| Some(a.map_or(b, |x| x.min(b))))
        .unwrap_or(calibration.alpha_threshold)
}

/// Builds the output from resolved samples; shared with the GPU path.
pub(crate) fn finish(
    calibration: &Calibration,
    prepared: Prepared,
    samples: &Samples,
    alpha_threshold: f32,
    backend: Backend,
) -> RenderOutput {
    let (rgba, depth) = resolve(
        samples,
        ResolveSettings {
            supersample: calibration.supersample,
            alpha_threshold,
            contrast: calibration.contrast,
        },
    );
    let PixelRect {
        x,
        y,
        width,
        height,
    } = prepared.rect;
    RenderOutput {
        origin: [x, y],
        width,
        height,
        rgba,
        depth,
        backend,
        missing_textures: prepared.missing,
        triangles: prepared.tris.len() as u32,
        skipped_triangles: prepared.skipped,
    }
}

/// The lighting constants.
pub(crate) struct Shade {
    pub light: [f32; 3],
    pub intensity: f32,
    pub ambient: f32,
}

impl Shade {
    pub fn new(calibration: &Calibration) -> Self {
        Shade {
            light: calibration.light(),
            intensity: calibration.key_light_intensity,
            ambient: calibration.ambient,
        }
    }

    fn factor(&self, n: [f32; 3]) -> f32 {
        let length2 = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
        let inv = 1.0 / length2.max(1.0e-20).sqrt();
        let lambert = (n[0] * self.light[0] + n[1] * self.light[1] + n[2] * self.light[2]) * inv;
        self.ambient + self.intensity * lambert.max(0.0)
    }
}

fn to_byte(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Edge `a → b` owns sub-samples exactly on it when it is a top or left
/// edge of a triangle with positive area (y down).
fn owns(a: [i64; 2], b: [i64; 2]) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    dy < 0 || (dy == 0 && dx > 0)
}

/// Rasterizes every prepared triangle into a sample buffer.
pub(crate) fn rasterize(prepared: &Prepared, shade: &Shade, supersample: u32) -> Samples {
    rasterize_with(prepared, shade, supersample, false).0
}

/// [`rasterize`], with the instance of every covered sub-sample when
/// `with_ids` (else the id list is empty).
fn rasterize_with(
    prepared: &Prepared,
    shade: &Shade,
    supersample: u32,
    with_ids: bool,
) -> (Samples, Vec<u32>) {
    let ss = i64::from(supersample);
    let rect = prepared.rect;
    let (ws, hs) = (
        rect.width as usize * ss as usize,
        rect.height as usize * ss as usize,
    );
    let mut samples = Samples::new(ws, hs);
    let mut ids = if with_ids {
        vec![NO_INSTANCE; ws * hs]
    } else {
        Vec::new()
    };
    if ws == 0 || hs == 0 {
        return (samples, ids);
    }
    let origin = [
        i64::from(rect.x) * ss * SUBSTEPS,
        i64::from(rect.y) * ss * SUBSTEPS,
    ];
    for (t, tri) in prepared.tris.iter().enumerate() {
        let v = &prepared.vertices[3 * t..3 * t + 3];
        draw(
            &mut samples,
            origin,
            [&v[0], &v[1], &v[2]],
            tri,
            &prepared.textures[tri.texture as usize],
            shade,
            &mut ids,
        );
    }
    (samples, ids)
}

fn draw(
    samples: &mut Samples,
    origin: [i64; 2],
    v: [&Vertex; 3],
    tri: &Tri,
    texture: &MipChain,
    shade: &Shade,
    ids: &mut [u32],
) {
    let mut v = v;
    let mut p = v.map(|v| [v.fixed[0] - origin[0], v.fixed[1] - origin[1]]);
    let mut area =
        (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    if area == 0 {
        return;
    }
    if area < 0 {
        v.swap(1, 2);
        p.swap(1, 2);
        area = -area;
    }
    let half = SUBSTEPS / 2;
    let (ws, hs) = (samples.width as i64, samples.height as i64);
    let min_x = p[0][0].min(p[1][0]).min(p[2][0]);
    let max_x = p[0][0].max(p[1][0]).max(p[2][0]);
    let min_y = p[0][1].min(p[1][1]).min(p[2][1]);
    let max_y = p[0][1].max(p[1][1]).max(p[2][1]);
    // Sub-sample i has its centre at i · SUBSTEPS + half.
    let i0 = (min_x - half + SUBSTEPS - 1).div_euclid(SUBSTEPS).max(0);
    let i1 = (max_x - half).div_euclid(SUBSTEPS).min(ws - 1);
    let j0 = (min_y - half + SUBSTEPS - 1).div_euclid(SUBSTEPS).max(0);
    let j1 = (max_y - half).div_euclid(SUBSTEPS).min(hs - 1);
    if i0 > i1 || j0 > j1 {
        return;
    }
    // Edge k is opposite vertex k; its value at a point is that vertex's
    // barycentric weight times the area.
    let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
    let value = |(a, b): ([i64; 2], [i64; 2]), q: [i64; 2]| {
        (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])
    };
    let step_x = edges.map(|(a, b)| -(b[1] - a[1]) * SUBSTEPS);
    let limit = edges.map(|(a, b)| if owns(a, b) { 0 } else { 1 });
    let inv_area = (1.0 / area as f64) as f32;
    let z = v.map(|v| v.depth);
    let lit = tri.lit;
    let level = tri.level;
    let cutoff = tri.cutoff;

    for j in j0..=j1 {
        let qy = j * SUBSTEPS + half;
        let q = [i0 * SUBSTEPS + half, qy];
        let mut e = [value(edges[0], q), value(edges[1], q), value(edges[2], q)];
        let row = j as usize * samples.width;
        for i in i0..=i1 {
            if e[0] >= limit[0] && e[1] >= limit[1] && e[2] >= limit[2] {
                let l = [
                    e[0] as f32 * inv_area,
                    e[1] as f32 * inv_area,
                    e[2] as f32 * inv_area,
                ];
                let index = row + i as usize;
                let depth = l[0] * z[0] + l[1] * z[1] + l[2] * z[2];
                if depth < samples.depth[index] {
                    let lerp2 = |f: fn(&Vertex) -> [f32; 2]| {
                        let (a, b, c) = (f(v[0]), f(v[1]), f(v[2]));
                        [
                            l[0] * a[0] + l[1] * b[0] + l[2] * c[0],
                            l[0] * a[1] + l[1] * b[1] + l[2] * c[1],
                        ]
                    };
                    let uv = lerp2(|v| v.uv);
                    let texel = texture.sample(level, uv);
                    let mut color = [0.0f32; 4];
                    for (k, c) in color.iter_mut().enumerate() {
                        let vc = l[0] * v[0].color[k] + l[1] * v[1].color[k] + l[2] * v[2].color[k];
                        *c = texel[k] * vc;
                    }
                    if cutoff < 0.0 || color[3] >= cutoff {
                        let factor = if lit {
                            let n = [0, 1, 2].map(|k| {
                                l[0] * v[0].normal[k]
                                    + l[1] * v[1].normal[k]
                                    + l[2] * v[2].normal[k]
                            });
                            shade.factor(n)
                        } else {
                            1.0
                        };
                        samples.color[index] = [
                            to_byte(color[0] * factor),
                            to_byte(color[1] * factor),
                            to_byte(color[2] * factor),
                            255,
                        ];
                        samples.depth[index] = depth;
                        if let Some(slot) = ids.get_mut(index) {
                            *slot = tri.instance;
                        }
                    }
                }
            }
            for k in 0..3 {
                e[k] += step_x[k];
            }
        }
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;
    use crate::{Instance, LandRaster, NoTextures};

    fn tile(x: f32, z: f32) -> nif::StaticMesh {
        LandRaster {
            origin: [x, 0.0],
            cell: 100.0,
            columns: 2,
            rows: 2,
            heights: vec![z; 4],
            rgb: vec![[200, 100, 50]; 4],
        }
        .to_mesh()
        .expect("mesh")
    }

    #[test]
    fn a_top_down_orthographic_view_with_ids() {
        let calibration = Calibration {
            supersample: 2,
            ..Calibration::default()
        };
        // Straight down: east right, north up, one pixel per unit.
        let projection = Projection::orthographic(
            &calibration,
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, -1.0],
            1.0,
        )
        .expect("projection");
        let (a, b) = (tile(0.0, 0.0), tile(50.0, 10.0));
        let scene = Scene {
            anchor: [0.0; 3],
            instances: vec![
                Instance::new(&a, Instance::IDENTITY, &NoTextures),
                Instance::new(&b, Instance::IDENTITY, &NoTextures),
            ],
        };
        let mut renderer = CpuRenderer::with_projection(&calibration, projection).unwrap();
        let window = Window::Rect {
            x: 0,
            y: -100,
            width: 150,
            height: 100,
        };
        let (out, ids) = renderer.render_with_ids(&scene, window).expect("render");
        let plain = renderer.render(&scene, window).expect("render");
        assert_eq!(out, plain, "the image is the plain render's");
        let id = |x: usize, y: usize| ids[y * 150 + x];
        assert_eq!(id(20, 50), 0);
        assert_eq!(id(80, 50), 1, "the higher tile is nearer");
        assert_eq!(id(140, 50), 1);
        assert!(out.pixel(20, 50).unwrap()[3] == 255);
        // Nothing at all beyond the tiles.
        let wide = Window::Rect {
            x: 0,
            y: -120,
            width: 160,
            height: 10,
        };
        let (_, none) = renderer.render_with_ids(&scene, wide).expect("render");
        assert!(none.iter().all(|&i| i == NO_INSTANCE));
    }

    #[test]
    fn alpha_threshold_override_rescues_sub_pixel_thin_strip() {
        let calibration = Calibration {
            supersample: 4,
            alpha_threshold: 0.5,
            ..Calibration::default()
        };
        let projection = Projection::orthographic(
            &calibration,
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, -1.0],
            1.0,
        )
        .expect("projection");
        // A 0.25-pixel-wide horizontal strip across x in [0, 8], y in [0.0, 0.25]:
        // covers only 1 of 4 sub-sample rows (4 of 16 sub-samples < 8 needed at 0.5).
        let strip = nif::StaticMesh {
            primitives: vec![nif::Primitive {
                positions: vec![
                    [0.0, 0.0, 0.0],
                    [8.0, 0.0, 0.0],
                    [8.0, 0.25, 0.0],
                    [0.0, 0.25, 0.0],
                ],
                normals: Some(vec![[0.0, 0.0, 1.0]; 4]),
                colors: Some(vec![[0.8, 0.4, 0.2, 1.0]; 4]),
                indices: vec![0, 1, 2, 0, 2, 3],
                ..nif::Primitive::default()
            }],
            ..nif::StaticMesh::default()
        };
        let window = Window::Rect {
            x: -1,
            y: -2,
            width: 10,
            height: 4,
        };
        let mut renderer = CpuRenderer::with_projection(&calibration, projection).unwrap();
        let default_scene = Scene {
            anchor: [0.0; 3],
            instances: vec![Instance::new(&strip, Instance::IDENTITY, &NoTextures)],
        };
        let empty = renderer.render(&default_scene, window).expect("render");
        assert_eq!(empty.opaque_pixels(), 0);

        let rescued_scene = Scene {
            anchor: [0.0; 3],
            instances: vec![
                Instance::new(&strip, Instance::IDENTITY, &NoTextures)
                    .with_alpha_threshold(Some(0.0)),
            ],
        };
        let rescued = renderer.render(&rescued_scene, window).expect("render");
        assert!(
            rescued.opaque_pixels() >= 6,
            "expected rescued strip pixels, got {}",
            rescued.opaque_pixels()
        );
    }
}
