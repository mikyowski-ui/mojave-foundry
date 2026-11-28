//! Target B's flattened floorplates ([`FloorMode::NavmeshFlat`]): every
//! painted vertex lowered by the elevation's floor reference `z_ref(x, y)`
//! (`foundry_render::FloorReference`) at its own `(x, y)` before the oblique
//! projection.
//!
//! **Why.** The projection moves a point up the screen with its height,
//! while the engine lays out hexes from `(x, y)` alone. On a sloped,
//! multi-level exterior a ramp or angled walkway is then sheared hundreds of
//! pixels across lower ground and feet do not stand on the painted floor.
//! Lowered by `z_ref`, every walkable surface lies on the one hex plane: a
//! pixel of floor lies over the hex whose `(x, y)` it has, and upright
//! geometry keeps its true height above its own local floor.
//!
//! **The bake** ([`bake`]). A painted reference's mesh is placed in source
//! space (its full transform), and each triangle over which `z_ref` is not
//! one affine function is split along the reference's lattice lines
//! (`u = k`, `v = k` and the diagonals `u − v = k`, the lines along which
//! the field bends), so the warp is exact on every part and two triangles
//! sharing an edge split it at the same points (each crossing is computed
//! from the edge's endpoints in one canonical order). Every vertex is then
//! lowered by `z_ref` at its own `(x, y)`. Normals are those of the placed
//! geometry *before* the shift (the vertex normals turned by the transform,
//! or each triangle's own face normal), so the renderer's shading still
//! reads a ramp as a ramp. A mirroring transform's winding is turned back,
//! so the baked triangles face the way they did. The result is drawn with
//! an identity transform under the anchor `(x_west, y_north, 0)`: its
//! height is height above the local floor.
//!
//! **What follows.** Every rule of the `backdrop` module then works in the
//! flattened space unchanged: the floor band, the ceiling cut and the
//! corridor clearance are heights above the plane, the hex of a pixel is
//! the hex under its unprojected `(x, y)`, wall hexes come from the baked
//! triangles standing more than `step_height` above the plane, and the fade
//! and kerb tests read the same heights. The upward normal component the
//! legibility lighting uses is read from the unflattened surface (the
//! depths' surface points raised back by `z_ref`).
//!
//! **Objects.** References that stay map objects (doors, containers,
//! items, the interactive set) are not baked: their art is rendered as
//! before. Their frames stand on the hex of their own `(x, y)` with the
//! offset of their height above `z_ref` there (not above the terrain), so
//! they stand on the flattened paint exactly as a walker does.

use foundry_render::FloorReference;
use nif::{Primitive, StaticMesh};

/// How a painted elevation's floor is laid on the hex plane (module notes).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum FloorMode {
    /// Every reference stands on its own ground (the terrain under its
    /// origin, or the storey floor): the painting before this mode.
    #[default]
    AsBuilt,
    /// Every painted vertex lowered by this floor reference, in the space
    /// of the references (after any readability yaw).
    NavmeshFlat(FloorReference),
}

impl FloorMode {
    /// The floor reference, in `NavmeshFlat` mode.
    pub fn reference(&self) -> Option<&FloorReference> {
        match self {
            FloorMode::AsBuilt => None,
            FloorMode::NavmeshFlat(r) => Some(r),
        }
    }
}

/// Most lattice lines of one family a triangle is split along; a larger
/// triangle takes every n-th line.
const MAX_LINES: i64 = 96;

/// One vertex of the bake, in placed source space.
#[derive(Debug, Clone, Copy, PartialEq)]
struct V {
    p: [f64; 3],
    n: [f64; 3],
    uv: [f64; 2],
    c: [f64; 4],
}

fn lerp(a: &V, b: &V, t: f64) -> V {
    let mix = |x: f64, y: f64| x + (y - x) * t;
    let n = [0, 1, 2].map(|k| mix(a.n[k], b.n[k]));
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    V {
        p: [0, 1, 2].map(|k| mix(a.p[k], b.p[k])),
        n: if length > 1.0e-12 {
            n.map(|v| v / length)
        } else {
            a.n
        },
        uv: [0, 1].map(|k| mix(a.uv[k], b.uv[k])),
        c: [0, 1, 2, 3].map(|k| mix(a.c[k], b.c[k])),
    }
}

/// Edge `a`-`b` crossing level `k` of `f`: computed from the endpoints in
/// one order whichever way the edge is walked.
fn crossing(a: &V, b: &V, fa: f64, fb: f64, k: f64) -> V {
    let swap = (b.p[0], b.p[1], b.p[2]) < (a.p[0], a.p[1], a.p[2]);
    let (a, b, fa, fb) = if swap { (b, a, fb, fa) } else { (a, b, fa, fb) };
    let t = ((k - fa) / (fb - fa)).clamp(0.0, 1.0);
    let mut v = lerp(a, b, t);
    v.p = [0, 1, 2].map(|i| a.p[i] + (b.p[i] - a.p[i]) * t);
    v
}

/// The part of convex polygon `poly` where `f <= k` (`below`) or `f >= k`.
fn clip(poly: &[V], f: &dyn Fn(&V) -> f64, k: f64, below: bool) -> Vec<V> {
    let inside = |v: &V| if below { f(v) <= k } else { f(v) >= k };
    let mut out = Vec::with_capacity(poly.len() + 1);
    for i in 0..poly.len() {
        let (a, b) = (&poly[i], &poly[(i + 1) % poly.len()]);
        let (ia, ib) = (inside(a), inside(b));
        if ia {
            out.push(*a);
        }
        if ia != ib {
            out.push(crossing(a, b, f(a), f(b), k));
        }
    }
    out
}

/// Splits every polygon of `polys` along the integer levels of `f`.
fn split_family(polys: Vec<Vec<V>>, f: &dyn Fn(&V) -> f64) -> Vec<Vec<V>> {
    let mut out = Vec::new();
    for poly in polys {
        let (lo, hi) = poly
            .iter()
            .map(f)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
                (l.min(v), h.max(v))
            });
        let (k0, k1) = ((lo + 1.0e-9).ceil() as i64, (hi - 1.0e-9).floor() as i64);
        if !(lo.is_finite() && hi.is_finite()) || k0 > k1 {
            out.push(poly);
            continue;
        }
        let stride = ((k1 - k0 + 1) / MAX_LINES).max(1);
        let mut rest = poly;
        let mut k = k0;
        while k <= k1 {
            let low = clip(&rest, f, k as f64, true);
            let high = clip(&rest, f, k as f64, false);
            if low.len() >= 3 {
                out.push(low);
            }
            rest = high;
            if rest.len() < 3 {
                break;
            }
            k += stride;
        }
        if rest.len() >= 3 {
            out.push(rest);
        }
    }
    out
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (length.is_finite() && length > 1.0e-12).then(|| v.map(|c| c / length))
}

/// `mesh` placed by `matrix` (rows of the full placement, translation
/// included), split where the warp bends and lowered by `reference`
/// (module notes). Returns the baked mesh, to be drawn with the identity
/// transform, and the number of triangles that were split. Malformed
/// primitives are left out.
pub(crate) fn bake(
    mesh: &StaticMesh,
    matrix: &[[f32; 4]; 3],
    reference: &FloorReference,
) -> (StaticMesh, usize) {
    let m = matrix.map(|row| row.map(f64::from));
    let linear = [0, 1, 2].map(|r| [m[r][0], m[r][1], m[r][2]]);
    let det = linear[0][0] * (linear[1][1] * linear[2][2] - linear[1][2] * linear[2][1])
        - linear[0][1] * (linear[1][0] * linear[2][2] - linear[1][2] * linear[2][0])
        + linear[0][2] * (linear[1][0] * linear[2][1] - linear[1][1] * linear[2][0]);
    let sign = if det < 0.0 { -1.0 } else { 1.0 };
    // The cofactor matrix turns normals: rows are cross products of rows.
    let cof = [
        cross(linear[1], linear[2]),
        cross(linear[2], linear[0]),
        cross(linear[0], linear[1]),
    ];
    let place = |p: [f32; 3]| {
        let p = p.map(f64::from);
        [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
    };
    let turn = |n: [f32; 3]| {
        let n = n.map(f64::from);
        unit([0, 1, 2].map(|r| sign * (cof[r][0] * n[0] + cof[r][1] * n[1] + cof[r][2] * n[2])))
    };
    let lattice = |v: &V| reference.lattice(v.p[0], v.p[1]);
    let fu = |v: &V| lattice(v)[0];
    let fv = |v: &V| lattice(v)[1];
    let fd = |v: &V| {
        let [u, w] = lattice(v);
        u - w
    };
    let mut splits = 0usize;
    let mut primitives = Vec::new();
    for primitive in mesh.primitives.iter().filter(|p| p.is_well_formed()) {
        let placed: Vec<[f64; 3]> = primitive.positions.iter().map(|p| place(*p)).collect();
        let normals: Option<Vec<Option<[f64; 3]>>> = primitive
            .normals
            .as_ref()
            .map(|n| n.iter().map(|n| turn(*n)).collect());
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut out_normals: Vec<[f32; 3]> = Vec::new();
        let mut uvs: Vec<[f32; 2]> = Vec::new();
        let mut colors: Vec<[f32; 4]> = Vec::new();
        for tri in primitive.indices.as_chunks::<3>().0 {
            let idx = tri.map(|i| i as usize);
            let p = idx.map(|i| placed[i]);
            if p.iter().flatten().any(|c| !c.is_finite()) {
                continue;
            }
            let face = unit(cross(
                [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]],
                [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]],
            ))
            .unwrap_or([0.0, 0.0, 1.0]);
            // A mirrored placement turned the winding: the face normal of
            // the placed corners then points inward.
            let face = face.map(|c| c * sign);
            let corners: Vec<V> = idx
                .iter()
                .map(|&i| V {
                    p: placed[i],
                    n: normals.as_ref().and_then(|n| n[i]).unwrap_or(face),
                    uv: primitive
                        .uvs
                        .as_ref()
                        .map_or([0.0; 2], |uv| uv[i].map(f64::from)),
                    c: primitive
                        .colors
                        .as_ref()
                        .map_or([1.0; 4], |c| c[i].map(f64::from)),
                })
                .collect();
            let lo = [
                p[0][0].min(p[1][0]).min(p[2][0]),
                p[0][1].min(p[1][1]).min(p[2][1]),
            ];
            let hi = [
                p[0][0].max(p[1][0]).max(p[2][0]),
                p[0][1].max(p[1][1]).max(p[2][1]),
            ];
            let polys = if reference.is_affine_over(lo, hi) {
                vec![corners]
            } else {
                let parts = split_family(vec![corners], &fu);
                let parts = split_family(parts, &fv);
                let parts = split_family(parts, &fd);
                if parts.len() > 1 {
                    splits += 1;
                }
                parts
            };
            for poly in polys {
                for k in 1..poly.len() - 1 {
                    let mut t = [poly[0], poly[k], poly[k + 1]];
                    if sign < 0.0 {
                        t.swap(1, 2);
                    }
                    for v in t {
                        let z = v.p[2] - reference.height_f64(v.p[0], v.p[1]);
                        positions.push([v.p[0] as f32, v.p[1] as f32, z as f32]);
                        out_normals.push(v.n.map(|c| c as f32));
                        uvs.push(v.uv.map(|c| c as f32));
                        colors.push(v.c.map(|c| c as f32));
                    }
                }
            }
        }
        if positions.is_empty() {
            continue;
        }
        let count = positions.len() as u32;
        primitives.push(Primitive {
            positions,
            normals: Some(out_normals),
            uvs: primitive.uvs.as_ref().map(|_| uvs),
            colors: primitive.colors.as_ref().map(|_| colors),
            indices: (0..count).collect(),
            skinned: false,
            skin: None,
            ..primitive.clone()
        });
    }
    (
        StaticMesh {
            primitives,
            collision: mesh.collision.clone(),
            skipped_blocks: mesh.skipped_blocks.clone(),
        },
        splits,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundry_render::FloorReferenceOptions;

    /// A ramp from 0 (x = 0) up to 400 (x = 1000) between two flat
    /// levels: 0 west of x = 0 and 400 east of x = 1000.
    pub(crate) fn ramp_height(x: f32) -> f32 {
        (0.4 * x).clamp(0.0, 400.0)
    }

    pub(crate) fn ramp_reference() -> FloorReference {
        let p = |x: f32, y: f32| [x, y, ramp_height(x)];
        let mut t = Vec::new();
        for i in -4..9 {
            let x = i as f32 * 250.0;
            for j in -2..2 {
                let y = j as f32 * 250.0;
                t.push([p(x, y), p(x + 250.0, y), p(x + 250.0, y + 250.0)]);
                t.push([p(x, y), p(x + 250.0, y + 250.0), p(x, y + 250.0)]);
            }
        }
        FloorReference::from_triangles(
            &t,
            &FloorReferenceOptions {
                cell_size: 50.0,
                ..FloorReferenceOptions::default()
            },
        )
    }

    fn primitive(positions: Vec<[f32; 3]>, indices: Vec<u32>) -> Primitive {
        Primitive {
            name: "t".into(),
            positions,
            normals: None,
            uvs: None,
            colors: None,
            indices,
            material: nif::Material::default(),
            skinned: false,
            skin: None,
        }
    }

    fn mesh_of(p: Primitive) -> StaticMesh {
        StaticMesh {
            primitives: vec![p],
            collision: None,
            skipped_blocks: Default::default(),
        }
    }

    const IDENTITY: [[f32; 4]; 3] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];

    #[test]
    fn a_ramp_mesh_lands_on_the_plane_with_its_own_normals() {
        let reference = ramp_reference();
        // The walkable surface itself, as one big quad from x = -500 to
        // 1500: a kinked strip the reference bends along.
        let xs = [-500.0f32, 0.0, 1000.0, 1500.0];
        let mut positions = Vec::new();
        for x in xs {
            positions.push([x, -100.0, ramp_height(x)]);
            positions.push([x, 100.0, ramp_height(x)]);
        }
        let indices = vec![0, 2, 3, 0, 3, 1, 2, 4, 5, 2, 5, 3, 4, 6, 7, 4, 7, 5];
        let (baked, splits) = bake(
            &mesh_of(primitive(positions, indices)),
            &IDENTITY,
            &reference,
        );
        // Its triangles end on the bends: nothing to split.
        assert_eq!(splits, 0);
        let p = &baked.primitives[0];
        for (q, n) in p.positions.iter().zip(p.normals.as_ref().unwrap()) {
            assert!(q[2].abs() < 0.05, "on the plane: {q:?}");
            // The ramp's own normal (rising 0.4 per unit east) on the slope,
            // straight up on the levels.
            let slope = q[0] > 1.0 && q[0] < 999.0;
            if slope {
                let expected = [-0.4f32, 0.0, 1.0].map(|c| c / 1.16f32.sqrt());
                assert!(
                    n.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1.0e-3),
                    "{n:?}"
                );
            } else if q[0] < -1.0 || q[0] > 1001.0 {
                assert!((n[2] - 1.0).abs() < 1.0e-4, "{n:?}");
            }
        }
    }

    #[test]
    fn a_slab_across_the_bends_is_split_and_follows_the_warp_exactly() {
        let reference = ramp_reference();
        let slab = primitive(
            vec![
                [-500.0, -100.0, 0.0],
                [1500.0, -100.0, 0.0],
                [1500.0, 100.0, 0.0],
                [-500.0, 100.0, 0.0],
            ],
            vec![0, 1, 2, 0, 2, 3],
        );
        let (baked, splits) = bake(&mesh_of(slab), &IDENTITY, &reference);
        assert_eq!(splits, 2);
        let p = &baked.primitives[0].positions;
        assert!(p.len() > 6);
        for q in p {
            assert!((q[2] + ramp_height(q[0])).abs() < 0.05, "{q:?}");
        }
        // Each part is flat in the warp: the vertices of every triangle,
        // lowered by the field, are one plane (checked at the centroid).
        for t in p.chunks(3) {
            let c = [0, 1, 2].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
            assert!((c[2] + ramp_height(c[0])).abs() < 0.05, "{t:?}");
        }
    }

    #[test]
    fn upright_geometry_keeps_its_height_and_mirrors_keep_their_faces() {
        let reference = ramp_reference();
        // A post 300 high standing on the ramp at x = 500 (floor 200).
        let post = primitive(
            vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 300.0]],
            vec![0, 1, 2],
        );
        let placed = [
            [1.0, 0.0, 0.0, 500.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 200.0],
        ];
        let (baked, _) = bake(&mesh_of(post.clone()), &placed, &reference);
        let z: Vec<f32> = baked.primitives[0].positions.iter().map(|p| p[2]).collect();
        assert!(z.iter().any(|z| (z - 300.0).abs() < 2.5), "{z:?}");
        // The post's east corner stands 4 units further up the ramp.
        assert!(z.iter().all(|z| *z > -4.5 && *z < 302.5), "{z:?}");
        // Mirrored in x: the winding turns back, the normal stays outward.
        let mirrored = [
            [-1.0, 0.0, 0.0, 500.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 200.0],
        ];
        let (plain, _) = bake(
            &mesh_of(post.clone()),
            &placed,
            &FloorReference::constant(0.0),
        );
        let (flip, _) = bake(&mesh_of(post), &mirrored, &FloorReference::constant(0.0));
        let n = |m: &StaticMesh| m.primitives[0].normals.as_ref().unwrap()[0];
        assert!((n(&plain)[1] + 1.0).abs() < 1.0e-5, "{:?}", n(&plain));
        assert!((n(&flip)[1] + 1.0).abs() < 1.0e-5, "{:?}", n(&flip));
        // The baked corners wind so that their own face normal is the
        // stored, outward one: the renderer culls and lights them alike.
        for m in [&plain, &flip] {
            let p = &m.primitives[0].positions;
            let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let w = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let face_y = u[2] * w[0] - u[0] * w[2];
            assert!(face_y < 0.0, "{p:?}");
        }
    }

    #[test]
    fn shared_edges_split_at_the_same_points() {
        let reference = ramp_reference();
        // Two triangles sharing the long edge (0, 50) - (1200, -50).
        let positions = vec![
            [-100.0, -150.0, 0.0],
            [0.0, 50.0, 0.0],
            [1200.0, -50.0, 400.0],
            [1300.0, 150.0, 400.0],
        ];
        let (baked, _) = bake(
            &mesh_of(primitive(positions, vec![0, 2, 1, 1, 2, 3])),
            &IDENTITY,
            &reference,
        );
        // Every vertex lying on the shared edge's line appears at least
        // twice, bit for bit (once from each side) unless it is an end.
        let p = &baked.primitives[0].positions;
        let on_edge: Vec<[u32; 3]> = p
            .iter()
            .filter(|q| {
                let t = (q[0] - 0.0) / 1200.0;
                let y = 50.0 - 100.0 * t;
                (0.001..0.999).contains(&t) && (q[1] - y).abs() < 1.0e-2
            })
            .map(|q| q.map(f32::to_bits))
            .collect();
        assert!(!on_edge.is_empty());
        for v in &on_edge {
            let seen = on_edge.iter().filter(|w| *w == v).count();
            assert!(seen >= 2, "{v:?} only on one side");
        }
    }
}
