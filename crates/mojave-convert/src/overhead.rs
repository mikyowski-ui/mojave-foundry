//! Whole-piece overhead removal on a hub pocket (contracts 12.6, "Whole
//! buildings"): buildings stay whole with their roofs; a piece that stands
//! over the pocket's walk goes whole, with everything that only holds it up
//! or hangs from it. No part of a piece is cut away, so no stump, fragment
//! or orphaned pole is left.
//!
//! **Overhead.** A removable piece is overhead when at least
//! [`OVERHEAD_SHARE`] of its plan box's sample points (every
//! [`OVERHEAD_STEP`] units) lie over the walk (a walkable hex on the
//! pocket's own walkable surface), its bottom stands more than
//! [`OVERHEAD_CLEARANCE`] and its top more than the ceiling cut above the
//! highest walk surface under it. Heights are measured from the walk
//! surface, never the terrain: a ground piece or a raised walkway that
//! carries the walk has its bottom at or under the walk, so it stays.
//!
//! **Assembly.** Then, transitively, a removable piece touching a removed
//! one (boxes within [`ASSEMBLY_TOUCH`]) goes too when it only supports or
//! hangs from it:
//!
//! - it *hangs or rests*: its bottom stands more than
//!   [`OVERHEAD_CLEARANCE`] above the lowest floor under it (it does not
//!   reach the walk or the ground without the removed piece); or
//! - it *supports*: its top meets the removed piece (between its underside
//!   and its top, [`ASSEMBLY_TOUCH`] around) and it is support-sized (no
//!   side over [`ASSEMBLY_MAX_SIDE`]);
//!
//! and it is held by nothing that stays: it touches no kept piece that is
//! not a pole, other than one wholly under its own foot (the ground it
//! stands on). A wall or a house is never a support (it is wider).
//!
//! **Poles.** A slender piece (height at least [`POLE_MIN_SLENDERNESS`]
//! times the square root of its foot, the foot at most
//! [`POLE_MAX_FOOT_AREA`]) that touched a removed piece and whose top now
//! touches no kept piece but poles goes: a pole carrying nothing is not
//! left standing.
//!
//! **Never removed:** pieces that are not removable (interactive, hidden,
//! not a static) and the structures holding a way out ([`Piece::whole`]:
//! the gateway that holds a door out of the town is painted whole).
//!
//! Every loop runs in the pieces' order, so the result is deterministic.

use std::collections::BTreeSet;

/// Least share of a piece's plan box over the walk that makes it overhead.
pub const OVERHEAD_SHARE: f32 = 0.3;
/// How far above the walk an overhead piece's bottom must be, units (a
/// gate, an arch or a wall standing on the ground is not overhead).
pub const OVERHEAD_CLEARANCE: f32 = 64.0;
/// Spacing of the plan box's sample points, units.
pub const OVERHEAD_STEP: f32 = 32.0;
/// Two boxes this close touch, units.
pub const ASSEMBLY_TOUCH: f32 = 24.0;
/// Largest plan side of a support, units.
pub const ASSEMBLY_MAX_SIDE: f32 = 256.0;
/// Least `height / sqrt(foot area)` of a pole.
pub const POLE_MIN_SLENDERNESS: f32 = 3.0;
/// Largest foot of a pole, square units.
pub const POLE_MAX_FOOT_AREA: f32 = 150.0 * 150.0;

/// One painted reference of a pocket's run.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub key: String,
    /// Placed box, source units: `[min, max]`.
    pub bounds: [[f32; 3]; 2],
    /// A static that is not interactive or hidden.
    pub removable: bool,
    /// A structure holding a way out: painted whole.
    pub whole: bool,
}

impl Piece {
    fn side(&self) -> f32 {
        (self.bounds[1][0] - self.bounds[0][0]).max(self.bounds[1][1] - self.bounds[0][1])
    }

    fn pole(&self) -> bool {
        let area = (self.bounds[1][0] - self.bounds[0][0]).max(1.0)
            * (self.bounds[1][1] - self.bounds[0][1]).max(1.0);
        let height = self.bounds[1][2] - self.bounds[0][2];
        area <= POLE_MAX_FOOT_AREA && height >= POLE_MIN_SLENDERNESS * area.sqrt()
    }

    fn touches(&self, other: &Piece) -> bool {
        (0..3).all(|k| {
            self.bounds[0][k] <= other.bounds[1][k] + ASSEMBLY_TOUCH
                && other.bounds[0][k] <= self.bounds[1][k] + ASSEMBLY_TOUCH
        })
    }

    /// The plan box's sample points.
    fn samples(&self) -> Vec<[f32; 2]> {
        let b = &self.bounds;
        let mut out = Vec::new();
        let mut y = b[0][1];
        while y <= b[1][1] {
            let mut x = b[0][0];
            while x <= b[1][0] {
                out.push([x, y]);
                x += OVERHEAD_STEP;
            }
            y += OVERHEAD_STEP;
        }
        if out.is_empty() {
            out.push([(b[0][0] + b[1][0]) / 2.0, (b[0][1] + b[1][1]) / 2.0]);
        }
        out
    }
}

/// What the pocket's ground says at a plan point.
pub trait Ground {
    /// The walk surface's height when the point lies over the walk.
    fn walk(&self, x: f32, y: f32) -> Option<f32>;
    /// The floor's height there (the walk, else the smooth floor field).
    fn floor(&self, x: f32, y: f32) -> f32;
}

/// The removal and its counts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decision {
    /// Overhead pieces.
    pub overhead: BTreeSet<String>,
    /// Pieces that only held up or hung from a removed piece.
    pub assembly: BTreeSet<String>,
    /// Poles left carrying nothing.
    pub poles: BTreeSet<String>,
    /// Structures holding a way out that the overhead rule would have
    /// taken, painted whole.
    pub kept_whole: BTreeSet<String>,
}

impl Decision {
    /// Every removed piece.
    pub fn removed(&self) -> BTreeSet<String> {
        self.overhead
            .iter()
            .chain(&self.assembly)
            .chain(&self.poles)
            .cloned()
            .collect()
    }
}

/// The rule (module notes) over one run's pieces. `cut` is the ceiling cut
/// height above the walk.
pub fn decide(pieces: &[Piece], ground: &dyn Ground, cut: f32) -> Decision {
    let mut d = Decision::default();
    let mut gone = vec![false; pieces.len()];
    for (i, p) in pieces.iter().enumerate() {
        if !p.removable {
            continue;
        }
        let samples = p.samples();
        let walks: Vec<f32> = samples
            .iter()
            .filter_map(|s| ground.walk(s[0], s[1]))
            .collect();
        let Some(high) = walks.iter().copied().reduce(f32::max) else {
            continue;
        };
        let overhead = walks.len() as f32 >= OVERHEAD_SHARE * samples.len() as f32
            && p.bounds[0][2] - high > OVERHEAD_CLEARANCE
            && p.bounds[1][2] - high > cut;
        if !overhead {
            continue;
        }
        if p.whole {
            d.kept_whole.insert(p.key.clone());
        } else {
            gone[i] = true;
            d.overhead.insert(p.key.clone());
        }
    }
    if d.overhead.is_empty() {
        return d;
    }
    let floor_under = |p: &Piece| -> f32 {
        p.samples()
            .iter()
            .map(|s| ground.floor(s[0], s[1]))
            .fold(f32::INFINITY, f32::min)
    };
    let lowest: Vec<f32> = pieces.iter().map(floor_under).collect();
    let free = |i: usize| pieces[i].removable && !pieces[i].whole;
    // Held by a kept piece that is not a pole and not wholly under its foot.
    let held = |i: usize, gone: &[bool]| -> bool {
        let p = &pieces[i];
        pieces.iter().enumerate().any(|(k, q)| {
            k != i
                && !gone[k]
                && !q.pole()
                && q.bounds[1][2] > p.bounds[0][2] + ASSEMBLY_TOUCH
                && p.touches(q)
        })
    };
    let mut touched = vec![false; pieces.len()];
    loop {
        let mut changed = false;
        for i in 0..pieces.len() {
            if gone[i] || !free(i) {
                continue;
            }
            let p = &pieces[i];
            let mut takes = false;
            for (k, q) in pieces.iter().enumerate() {
                if !gone[k] || !p.touches(q) {
                    continue;
                }
                touched[i] = true;
                let hangs = p.bounds[0][2] - lowest[i] > OVERHEAD_CLEARANCE;
                let supports = p.side() <= ASSEMBLY_MAX_SIDE
                    && p.bounds[1][2] >= q.bounds[0][2] - ASSEMBLY_TOUCH
                    && p.bounds[1][2] <= q.bounds[1][2] + ASSEMBLY_TOUCH;
                if hangs || supports {
                    takes = true;
                    break;
                }
            }
            if takes && !held(i, &gone) {
                gone[i] = true;
                d.assembly.insert(p.key.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Poles carrying nothing.
    for i in 0..pieces.len() {
        if gone[i] || !free(i) || !touched[i] || !pieces[i].pole() {
            continue;
        }
        let p = &pieces[i];
        let top = Piece {
            bounds: [
                [p.bounds[0][0], p.bounds[0][1], p.bounds[1][2]],
                p.bounds[1],
            ],
            ..p.clone()
        };
        let carries = pieces
            .iter()
            .enumerate()
            .any(|(k, q)| k != i && !gone[k] && !q.pole() && top.touches(q));
        if !carries {
            gone[i] = true;
            d.poles.insert(p.key.clone());
        }
    }
    d
}

/// How far a walkable navmesh vertex may lie from a piece's surface and
/// still lie on it, units ([`carries_walk`]).
pub const WALK_ON_UNITS: f32 = 24.0;
/// Least share of the walkable vertices inside a piece's box that lie on
/// it for the piece to carry the walk ([`carries_walk`]).
pub const WALK_ON_SHARE: f32 = 0.25;
/// Least number of them.
pub const WALK_ON_MIN: usize = 3;
/// Least share of a walk piece's surface area that faces up (a deck, a
/// ramp, a ground piece, a stair; a gateway, a house or a hull whose floor
/// is walked is mostly upright and keeps its shape).
pub const WALK_PIECE_MIN_UP_SHARE: f32 = 0.4;

/// Whether a piece is a walk piece (contracts 12.6, "Whole buildings",
/// flattened floors): of the walkable navmesh vertices `inside` its box,
/// at least [`WALK_ON_MIN`] and [`WALK_ON_SHARE`] lie on one of its
/// upward-facing triangles (`triangles`, placed: normal at least half
/// upward, the vertex over the triangle's plan and within
/// [`WALK_ON_UNITS`] of its plane), and at least
/// [`WALK_PIECE_MIN_UP_SHARE`] of its surface area faces up. A ground
/// piece, a deck or a ramp is flattened vertex by vertex; any other piece
/// is an upright structure and is lowered as one piece, keeping its shape.
pub fn carries_walk(triangles: &[[[f32; 3]; 3]], inside: &[[f32; 3]]) -> bool {
    if inside.len() < WALK_ON_MIN {
        return false;
    }
    // Twice the area and whether it faces up (either winding: a face is
    // upward when its plane is).
    let face = |t: &[[f32; 3]; 3]| -> (f32, bool) {
        let a = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
        let b = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
        let n = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        (length, length > 1.0e-6 && n[2].abs() / length >= 0.5)
    };
    let (total, upward) = triangles.iter().fold((0.0f32, 0.0f32), |(t, u), tri| {
        let (area, up) = face(tri);
        (t + area, if up { u + area } else { u })
    });
    if total <= 0.0 || upward < WALK_PIECE_MIN_UP_SHARE * total {
        return false;
    }
    // Upward faces with their plan boxes.
    let up: Vec<([[f32; 3]; 3], [f32; 4])> = triangles
        .iter()
        .filter(|t| face(t).1)
        .map(|t| {
            let b = [
                t[0][0].min(t[1][0]).min(t[2][0]),
                t[0][1].min(t[1][1]).min(t[2][1]),
                t[0][0].max(t[1][0]).max(t[2][0]),
                t[0][1].max(t[1][1]).max(t[2][1]),
            ];
            (*t, b)
        })
        .collect();
    let on = |v: &[f32; 3]| {
        up.iter().any(|(t, b)| {
            if v[0] < b[0] || v[0] > b[2] || v[1] < b[1] || v[1] > b[3] {
                return false;
            }
            // Barycentric in plan.
            let d = (t[1][1] - t[2][1]) * (t[0][0] - t[2][0])
                + (t[2][0] - t[1][0]) * (t[0][1] - t[2][1]);
            if d.abs() < 1.0e-6 {
                return false;
            }
            let l0 = ((t[1][1] - t[2][1]) * (v[0] - t[2][0])
                + (t[2][0] - t[1][0]) * (v[1] - t[2][1]))
                / d;
            let l1 = ((t[2][1] - t[0][1]) * (v[0] - t[2][0])
                + (t[0][0] - t[2][0]) * (v[1] - t[2][1]))
                / d;
            let l2 = 1.0 - l0 - l1;
            let e = -1.0e-3;
            l0 >= e
                && l1 >= e
                && l2 >= e
                && (l0 * t[0][2] + l1 * t[1][2] + l2 * t[2][2] - v[2]).abs() <= WALK_ON_UNITS
        })
    };
    let count = inside.iter().filter(|v| on(v)).count();
    count >= WALK_ON_MIN && count as f32 >= WALK_ON_SHARE * inside.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walk at height 0 over x in [0, 1000], no walk elsewhere; the floor
    /// is 0 everywhere.
    struct Flat;
    impl Ground for Flat {
        fn walk(&self, x: f32, _y: f32) -> Option<f32> {
            (0.0..=1000.0).contains(&x).then_some(0.0)
        }
        fn floor(&self, _x: f32, _y: f32) -> f32 {
            0.0
        }
    }

    fn piece(key: &str, lo: [f32; 3], hi: [f32; 3]) -> Piece {
        Piece {
            key: key.into(),
            bounds: [lo, hi],
            removable: true,
            whole: false,
        }
    }

    #[test]
    fn a_deck_over_the_walk_goes_with_its_poles_and_lantern() {
        let pieces = vec![
            // A deck 200 over the walk, 300 thick (top above the cut).
            piece("deck", [100.0, 100.0, 200.0], [500.0, 500.0, 500.0]),
            // Two poles holding it up from the walk.
            piece("pole-a", [100.0, 100.0, 0.0], [120.0, 120.0, 210.0]),
            piece("pole-b", [480.0, 480.0, 0.0], [500.0, 500.0, 200.0]),
            // A lantern hanging under it.
            piece("lantern", [300.0, 300.0, 140.0], [320.0, 320.0, 178.0]),
            // A pole standing through it, carrying nothing else.
            piece("mast", [250.0, 250.0, 0.0], [270.0, 270.0, 800.0]),
            // A house beside the walk touching the deck: it stays.
            piece("house", [-600.0, 400.0, 0.0], [90.0, 500.0, 400.0]),
            // The ground piece carrying the walk: its bottom is under the
            // walk, so it is no overhead and no support.
            piece("ground", [-50.0, -50.0, -300.0], [1050.0, 1050.0, 0.0]),
        ];
        let d = decide(&pieces, &Flat, 180.0);
        assert_eq!(d.overhead, BTreeSet::from(["deck".to_string()]));
        assert!(d.assembly.contains("pole-a"), "{d:?}");
        assert!(d.assembly.contains("pole-b"), "{d:?}");
        assert!(d.assembly.contains("lantern"), "{d:?}");
        assert!(
            d.poles.contains("mast") || d.assembly.contains("mast"),
            "{d:?}"
        );
        let removed = d.removed();
        assert!(!removed.contains("house"));
        assert!(!removed.contains("ground"));
    }

    #[test]
    fn a_way_out_structure_and_unremovable_pieces_stay_whole() {
        let mut gate = piece("gate", [100.0, 100.0, 200.0], [500.0, 500.0, 500.0]);
        gate.whole = true;
        let mut sign = piece("sign", [600.0, 100.0, 200.0], [900.0, 500.0, 500.0]);
        sign.removable = false;
        let post = piece("post", [100.0, 100.0, 0.0], [120.0, 120.0, 210.0]);
        let d = decide(&[gate, sign, post], &Flat, 180.0);
        assert!(d.removed().is_empty(), "{d:?}");
        assert_eq!(d.kept_whole, BTreeSet::from(["gate".to_string()]));
    }

    #[test]
    fn a_deck_carries_the_walk_and_a_house_beside_it_does_not() {
        // A deck: one flat square at height 100 (two triangles).
        let deck = [
            [
                [0.0, 0.0, 100.0],
                [100.0, 0.0, 100.0],
                [100.0, 100.0, 100.0],
            ],
            [
                [0.0, 0.0, 100.0],
                [100.0, 100.0, 100.0],
                [0.0, 100.0, 100.0],
            ],
        ];
        let on_deck = [[10.0, 10.0, 101.0], [50.0, 50.0, 99.0], [90.0, 20.0, 100.0]];
        assert!(carries_walk(&deck, &on_deck));
        // A house: walls only (vertical faces), the walk around its foot.
        let house = [
            [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 0.0, 300.0]],
            [[0.0, 0.0, 0.0], [100.0, 0.0, 300.0], [0.0, 0.0, 300.0]],
        ];
        let around = [[10.0, -5.0, 0.0], [50.0, 5.0, 0.0], [90.0, -2.0, 0.0]];
        assert!(!carries_walk(&house, &around));
        // A gateway with a walked floor but mostly upright: not a walk piece.
        let mut gateway = deck.to_vec();
        for k in 0..4 {
            let x = 100.0 * k as f32;
            gateway.push([[x, 0.0, 0.0], [x, 100.0, 0.0], [x, 100.0, 400.0]]);
            gateway.push([[x, 0.0, 0.0], [x, 100.0, 400.0], [x, 0.0, 400.0]]);
        }
        assert!(!carries_walk(&gateway, &on_deck));
        // Too few walk vertices: no walk surface.
        assert!(!carries_walk(&deck, &on_deck[..2]));
        // Walk vertices far under the deck are not on it.
        let under = [[10.0, 10.0, 0.0], [50.0, 50.0, 0.0], [90.0, 20.0, 0.0]];
        assert!(!carries_walk(&deck, &under));
    }

    #[test]
    fn a_piece_away_from_the_walk_or_low_is_no_overhead() {
        let pieces = vec![
            // Over no walk.
            piece("far", [2000.0, 0.0, 300.0], [2400.0, 400.0, 700.0]),
            // Over the walk but its bottom on it (a wall).
            piece("wall", [100.0, 100.0, 10.0], [500.0, 140.0, 500.0]),
            // Over the walk, high bottom, but low top (under the cut).
            piece("beam", [100.0, 100.0, 100.0], [500.0, 140.0, 150.0]),
        ];
        assert!(decide(&pieces, &Flat, 180.0).removed().is_empty());
    }
}
