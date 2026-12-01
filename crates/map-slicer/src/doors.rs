//! Exit doors whose own model shows nothing (Target B,
//! [`crate::BackdropConfig::exit_door_twins`]).
//!
//! A teleport door's base model is sometimes only an activation surface (a
//! single small triangle, a hit plane), while the visible leaves are a
//! separate static placed with the very same transform: the town gate case.
//! Rendered as the door's sprite, such a model has no opaque pixel and the
//! door is skipped ("empty render"), so the way out is neither drawn nor
//! clickable. The rule, by geometry alone:
//!
//! - a door is *bare* when it leads somewhere (`teleport`) and its mesh's
//!   surface is under [`BARE_DOOR_AREA`] square units or it has fewer than
//!   four triangles;
//! - its *twin* is a non-door reference with a mesh placed within
//!   [`TWIN_REACH`] units of it, turned the same way within [`TWIN_TURN`]
//!   radians and scaled alike within 1%; of several (a gate and its
//!   gatehouse), the one with the smallest plan footprint;
//! - the twin's projected size (its bounds at the map's projection) within
//!   [`crate::SlicerConfig::landmark_piece_max`]: the door takes the twin's
//!   model as its own sprite (`DoorOutcome::Sprite`) and the twin is not
//!   painted ([`crate::SkipReason::DoorTwin`]), so the closed leaves are
//!   drawn once, as the door the player clicks;
//! - larger: the twin stays painted into the backdrop in its pose with its
//!   hex depth, and the door keeps its own model (`DoorOutcome::Painted`).
//!
//! Each case is listed in [`crate::BackdropStats::door_twins`]; a bare door
//! without a twin is listed as `DoorOutcome::NoTwin`.

use mir::Reference;

use crate::render::Assets;
use crate::{Footprint, MeshFacts};

/// Surface (square source units) under which a door's model is bare.
pub const BARE_DOOR_AREA: f64 = 4000.0;
/// Most distance (source units) between a door and its twin.
pub const TWIN_REACH: f32 = 8.0;
/// Most difference of turn (radians) between a door and its twin.
pub const TWIN_TURN: f32 = 0.02;

/// What became of a bare exit door.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DoorOutcome {
    /// Drawn as its own sprite, with its twin's model.
    Sprite,
    /// Its twin is too large for one object: painted into the backdrop.
    Painted,
    /// No twin found: still empty.
    NoTwin,
}

/// One bare exit door and what the rule did.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DoorTwin {
    /// The door's form key.
    pub door: String,
    /// The twin's form key, if any.
    pub twin: Option<String>,
    pub outcome: DoorOutcome,
}

fn angle_gap(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(std::f32::consts::TAU);
    d.min(std::f32::consts::TAU - d)
}

/// The adjusted references (a bare door carrying its twin's model when it
/// becomes a sprite), the twins to leave out (form keys), and the list.
pub(crate) fn adopt_twins(
    references: &[Reference],
    assets: &dyn Assets,
    projection: &foundry_render::Projection,
    limit: [u32; 2],
) -> (Vec<Reference>, Vec<String>, Vec<DoorTwin>) {
    let mut out = references.to_vec();
    let mut drop = Vec::new();
    let mut list = Vec::new();
    let facts = |r: &Reference| -> Option<MeshFacts> {
        r.mesh
            .as_ref()
            .and_then(|h| assets.mesh(h).ok())
            .map(|m| MeshFacts::of(&m))
    };
    for (i, door) in references.iter().enumerate() {
        if door.teleport.is_none() || door.base_kind.as_deref() != Some("DOOR") {
            continue;
        }
        let Some(own) = facts(door) else {
            continue;
        };
        let bare = own.triangles < 4 || own.surface_area.is_none_or(|a| a < BARE_DOOR_AREA);
        if !bare {
            continue;
        }
        let p = door.transform.position;
        let mut best: Option<(f64, usize, [[f32; 3]; 2])> = None;
        for (k, t) in references.iter().enumerate() {
            if k == i
                || t.base_kind.as_deref() == Some("DOOR")
                || t.mesh.is_none()
                || t.flags.deleted
                || t.flags.initially_disabled
            {
                continue;
            }
            let q = t.transform.position;
            let near = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2))
                .sqrt()
                <= TWIN_REACH;
            let turned = (0..3).all(|a| {
                angle_gap(door.transform.rotation[a], t.transform.rotation[a]) <= TWIN_TURN
            });
            let scaled = (door.transform.scale - t.transform.scale).abs()
                <= 0.01 * door.transform.scale.abs().max(1e-6);
            if !(near && turned && scaled) {
                continue;
            }
            let Some(bounds) = facts(t).and_then(|f| f.bounds) else {
                continue;
            };
            let area = Footprint::of(&t.transform, bounds).area;
            if best.is_none_or(|(a, bk, _)| area < a || (area == a && k < bk)) {
                best = Some((area, k, bounds));
            }
        }
        let Some((_, k, bounds)) = best else {
            list.push(DoorTwin {
                door: door.form.to_string(),
                twin: None,
                outcome: DoorOutcome::NoTwin,
            });
            continue;
        };
        let twin = &references[k];
        // Its size on screen: the placed bounds' corners projected.
        let m = twin.transform.matrix();
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for c in 0..8 {
            let v = [
                bounds[c & 1][0],
                bounds[(c >> 1) & 1][1],
                bounds[(c >> 2) & 1][2],
            ];
            let w = [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3]);
            let s = projection.screen(projection.tile_from_source([0.0; 3], w));
            for a in 0..2 {
                lo[a] = lo[a].min(s[a]);
                hi[a] = hi[a].max(s[a]);
            }
        }
        let fits = hi[0] - lo[0] <= limit[0] as f32 && hi[1] - lo[1] <= limit[1] as f32;
        let outcome = if fits {
            out[i].mesh = twin.mesh.clone();
            out[i].model = twin.model.clone();
            drop.push(twin.form.to_string());
            DoorOutcome::Sprite
        } else {
            DoorOutcome::Painted
        };
        list.push(DoorTwin {
            door: door.form.to_string(),
            twin: Some(twin.form.to_string()),
            outcome,
        });
    }
    drop.sort();
    drop.dedup();
    list.sort();
    (out, drop, list)
}
