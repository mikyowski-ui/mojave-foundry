//! Slope dressing (contracts 12.6, "Slope dressing"): on a map whose floors
//! are flattened (`floor_mode = "navmesh_flat"`, every hub pocket among
//! them), small decorative statics that lie on sloped terrain are not
//! painted: flattened, ground plates, planks and pipe runs laid along a
//! slope read as loose dark slats and stubs.
//!
//! A reference is **dressing** when all hold:
//!
//! - its base kind is a static (`STAT`, `MSTT`, `SCOL`);
//! - it is not an anchor: no script, no quest or script reference, not
//!   interactive or hidden ([`Piece::anchor`]);
//! - it is small: its placed box is at most [`DRESSING_MAX_SIDE`] across;
//! - it stands over known terrain (where none is known, as on a level
//!   above the ground, nothing is dressing) and is no raised walk surface:
//!   when a walkable navmesh vertex of its elevation lies on it (inside its
//!   box, [`DRESSING_TOUCH_UNITS`] around), the top of its box is at most
//!   [`DRESSING_LIFT_UNITS`] above the highest ground under it (a plate on
//!   a path is walked on and lies on the ground; a ramp up to a deck
//!   stands higher);
//! - on a slope: the piece itself is tilted by at least
//!   [`DRESSING_MIN_TILT_DEG`], or the ground under its box rises by at
//!   least [`DRESSING_MIN_SLOPE_DEG`] across it.
//!
//! **Kept:** dressing physically connected to an anchor (boxes touching
//! within [`DRESSING_TOUCH_UNITS`], transitively through dressing, at most
//! [`DRESSING_RUN_HOPS`] pieces from the anchor): the short pipe run of a
//! scripted leak stays attached to it. Everything here reads geometry and
//! the reference sets only; no name is special. The town picture draws
//! every reference as before.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Largest horizontal side of a dressing piece's placed box, units.
pub const DRESSING_MAX_SIDE: f32 = 512.0;
/// Least tilt of the piece itself that counts as lying on a slope, degrees.
pub const DRESSING_MIN_TILT_DEG: f32 = 6.0;
/// Least ground slope across the piece's box, degrees.
pub const DRESSING_MIN_SLOPE_DEG: f32 = 8.0;
/// How far above the highest ground under it a walked-on piece may reach
/// and still lie on the terrain, units.
pub const DRESSING_LIFT_UNITS: f32 = 128.0;
/// Two boxes closer than this touch, units.
pub const DRESSING_TOUCH_UNITS: f32 = 8.0;
/// Most pieces of a kept run, counted from its anchor.
pub const DRESSING_RUN_HOPS: usize = 3;

/// The base kinds that can be dressing.
pub const DRESSING_KINDS: [&str; 3] = ["STAT", "MSTT", "SCOL"];

/// One reference as the rule reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub key: String,
    /// The placed box, `[min, max]`.
    pub bounds: [[f32; 3]; 2],
    /// A walkable navmesh vertex lies on it.
    pub walk_surface: bool,
    /// The piece's own tilt from upright, degrees.
    pub tilt_deg: f32,
    /// The ground's slope across its box, degrees, and how far the box's
    /// top stands above the highest ground under it, where the ground is
    /// known.
    pub slope_deg: Option<f32>,
    pub lift: Option<f32>,
    /// A static (one of [`DRESSING_KINDS`]).
    pub static_kind: bool,
    /// Scripted, named by a quest or a script, interactive or hidden.
    pub anchor: bool,
}

impl Piece {
    fn small(&self) -> bool {
        let [lo, hi] = self.bounds;
        (hi[0] - lo[0]).max(hi[1] - lo[1]) <= DRESSING_MAX_SIDE
    }
    fn over_ground(&self) -> bool {
        self.slope_deg.is_some()
            && (!self.walk_surface || self.lift.is_some_and(|l| l <= DRESSING_LIFT_UNITS))
    }
    fn sloped(&self) -> bool {
        self.tilt_deg >= DRESSING_MIN_TILT_DEG
            || self.slope_deg.is_some_and(|s| s >= DRESSING_MIN_SLOPE_DEG)
    }
    /// Whether the rule takes it up at all.
    pub fn dressing(&self) -> bool {
        self.static_kind && !self.anchor && self.small() && self.over_ground() && self.sloped()
    }
    fn touches(&self, other: &Piece) -> bool {
        (0..3).all(|k| {
            self.bounds[0][k] <= other.bounds[1][k] + DRESSING_TOUCH_UNITS
                && other.bounds[0][k] <= self.bounds[1][k] + DRESSING_TOUCH_UNITS
        })
    }
}

/// What the rule decided for one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decision {
    pub dropped: BTreeSet<String>,
    /// Dressing kept: connected to an anchor.
    pub kept: BTreeSet<String>,
}

impl Decision {
    /// One report line.
    pub fn line(&self, label: &str) -> String {
        format!(
            "slope dressing on {label}: {} small statics on a slope not painted, {} kept \
             (connected to a scripted or quest reference within {DRESSING_RUN_HOPS} pieces)",
            self.dropped.len(),
            self.kept.len()
        )
    }
}

/// The rule over `pieces` (module notes).
pub fn decide(pieces: &[Piece]) -> Decision {
    let dressing: Vec<bool> = pieces.iter().map(Piece::dressing).collect();
    // Hops from the nearest anchor, through dressing only.
    let mut hops: BTreeMap<usize, usize> = BTreeMap::new();
    let mut queue: VecDeque<usize> = VecDeque::new();
    for (k, p) in pieces.iter().enumerate() {
        if p.anchor {
            hops.insert(k, 0);
            queue.push_back(k);
        }
    }
    while let Some(k) = queue.pop_front() {
        let h = hops[&k];
        if h >= DRESSING_RUN_HOPS {
            continue;
        }
        for (j, q) in pieces.iter().enumerate() {
            if dressing[j] && !hops.contains_key(&j) && pieces[k].touches(q) {
                hops.insert(j, h + 1);
                queue.push_back(j);
            }
        }
    }
    let mut out = Decision::default();
    for (k, p) in pieces.iter().enumerate() {
        if !dressing[k] {
            continue;
        }
        if hops.contains_key(&k) {
            out.kept.insert(p.key.clone());
        } else {
            out.dropped.insert(p.key.clone());
        }
    }
    out
}

/// The tilt from upright of Euler angles `(rx, ry, rz)` in radians,
/// degrees.
pub fn tilt_deg(rotation: [f32; 3]) -> f32 {
    let c = (rotation[0].cos() * rotation[1].cos()).clamp(-1.0, 1.0);
    c.acos().to_degrees()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(key: &str, lo: [f32; 3], hi: [f32; 3], tilt: f32, anchor: bool) -> Piece {
        Piece {
            key: key.into(),
            bounds: [lo, hi],
            walk_surface: false,
            tilt_deg: tilt,
            slope_deg: Some(0.0),
            lift: Some(hi[2] - lo[2]),
            static_kind: true,
            anchor,
        }
    }

    #[test]
    fn plates_on_a_slope_go_and_a_prop_on_flat_ground_stays() {
        let mut plate = piece("plate", [0.0; 3], [120.0, 60.0, 10.0], 12.0, false);
        let prop = piece("crate", [500.0, 0.0, 0.0], [560.0, 60.0, 50.0], 0.0, false);
        let d = decide(&[plate.clone(), prop.clone()]);
        assert_eq!(d.dropped, BTreeSet::from(["plate".to_owned()]));
        assert!(d.kept.is_empty());
        // The ground's slope counts as well as the piece's own tilt.
        plate.tilt_deg = 0.0;
        plate.slope_deg = Some(15.0);
        assert!(decide(&[plate.clone()]).dropped.contains("plate"));
        plate.slope_deg = Some(2.0);
        assert!(decide(&[plate]).dropped.is_empty());
        // A wall is not small; a door or an activator is no static.
        let wall = piece("wall", [0.0; 3], [600.0, 20.0, 300.0], 20.0, false);
        assert!(!wall.dressing(), "larger than a dressing piece");
        // A ramp up to a deck is walked on and stands high over the ground;
        // a plate on a path is walked on and lies on it.
        let mut ramp = piece("ramp", [0.0; 3], [200.0, 60.0, 160.0], 25.0, false);
        ramp.walk_surface = true;
        ramp.lift = Some(160.0);
        assert!(decide(&[ramp.clone()]).dropped.is_empty());
        let mut path_plate = piece("path", [0.0; 3], [200.0, 60.0, 30.0], 12.0, false);
        path_plate.walk_surface = true;
        assert!(decide(&[path_plate]).dropped.contains("path"));
        // Where no ground is known nothing is dressing.
        ramp.walk_surface = false;
        ramp.slope_deg = None;
        assert!(!ramp.dressing());
        let mut door = piece("door", [0.0; 3], [60.0, 20.0, 50.0], 20.0, false);
        door.static_kind = false;
        assert!(decide(&[wall, door]).dropped.is_empty());
    }

    #[test]
    fn a_pipe_run_touching_a_scripted_leak_stays_and_a_loose_one_goes() {
        let leak = piece("leak", [0.0; 3], [40.0, 40.0, 40.0], 10.0, true);
        // A run of five segments from the leak, each touching the next.
        let mut pieces = vec![leak];
        for k in 0..5 {
            let x = 40.0 + 100.0 * k as f32;
            pieces.push(piece(
                &format!("run{k}"),
                [x + 2.0, 0.0, 0.0],
                [x + 100.0, 30.0, 30.0],
                10.0,
                false,
            ));
        }
        // A run of three touching nothing scripted.
        for k in 0..3 {
            let x = 2000.0 + 100.0 * k as f32;
            pieces.push(piece(
                &format!("loose{k}"),
                [x, 0.0, 0.0],
                [x + 100.0, 30.0, 30.0],
                10.0,
                false,
            ));
        }
        let d = decide(&pieces);
        let kept: Vec<&str> = d.kept.iter().map(String::as_str).collect();
        assert_eq!(
            kept,
            ["run0", "run1", "run2"],
            "the short run, {DRESSING_RUN_HOPS} pieces"
        );
        for k in ["run3", "run4", "loose0", "loose1", "loose2"] {
            assert!(d.dropped.contains(k), "{k}");
        }
        assert!(!d.dropped.contains("leak") && !d.kept.contains("leak"));
    }

    #[test]
    fn the_tilt_of_euler_angles() {
        assert!(tilt_deg([0.0, 0.0, 1.3]) < 1e-3);
        assert!((tilt_deg([0.2_f32.to_radians() * 50.0, 0.0, 0.0]) - 10.0).abs() < 1e-3);
    }
}
