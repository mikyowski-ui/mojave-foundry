//! Hatches over stairs (contracts 14.77): a door that lies flat over the
//! landing of a stair, whose grids lead through it whether it is open or not.

use std::collections::BTreeSet;

use map_builder::walk::Frame;
use map_builder::{BuiltMap, LinkKind};

use crate::placements::ExitFact;

/// A base's shape, `[min, max]` in its own axes.
type Bounds = [[i16; 3]; 2];

/// A door that lies flat: less than half as high as it is wide and long.
fn lies_flat([min, max]: Bounds) -> bool {
    let size = |axis: usize| i32::from(max[axis]) - i32::from(min[axis]);
    size(0) > 0 && size(1) > 0 && 2 * size(2) < size(0).min(size(1))
}

/// How far the point `(x, y)` lies outside the shape of a reference, seen
/// from above; 0 within.
fn outside(reference: &mir::Reference, [min, max]: Bounds, x: f64, y: f64) -> f64 {
    let [px, py, _] = reference.transform.position.map(f64::from);
    let (sin, cos) = f64::from(reference.transform.rotation[2]).sin_cos();
    let scale = f64::from(reference.transform.scale);
    let (dx, dy) = (x - px, y - py);
    let local = [dx * cos - dy * sin, dx * sin + dy * cos];
    let over = |axis: usize| {
        let (lo, hi) = (f64::from(min[axis]) * scale, f64::from(max[axis]) * scale);
        (lo - local[axis]).max(local[axis] - hi).max(0.0)
    };
    over(0).hypot(over(1))
}

/// The doors of the map that lie flat over a stair between two of its own
/// elevations, each with the grids of both ends, one entry per end. A grid is
/// under the door when it is at most one hex off its shape.
pub(super) fn over_stairs(
    built: &BuiltMap,
    references: &[mir::Reference],
    frame: &Frame,
    bounds: &dyn Fn(&mir::FormKey) -> Option<Bounds>,
) -> Vec<ExitFact> {
    let stairs: Vec<_> = built
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::Stairs && l.to_file == built.file)
        .collect();
    if stairs.is_empty() {
        return Vec::new();
    }
    let reach = frame.tile_units() / 2.0;
    let stem = built
        .file
        .trim_start_matches("maps/")
        .trim_end_matches(".map");
    let mut out = Vec::new();
    for reference in references {
        if reference.base_kind.as_deref() != Some("DOOR") || reference.teleport.is_some() {
            continue;
        }
        let form = reference.form.to_string();
        let Some(object) = built.objects.iter().find(|o| o.reference == form) else {
            continue;
        };
        let Some(shape) = bounds(&reference.base).filter(|b| lies_flat(*b)) else {
            continue;
        };
        let under = |hex: &i32| {
            frame.hex_centre_tile(*hex).is_some_and(|at| {
                let [x, y] = frame.source_of_tile(at);
                outside(reference, shape, x, y) <= reach
            })
        };
        let labels: BTreeSet<&str> = stairs
            .iter()
            .filter(|l| l.elevation == object.elevation && l.grid_hexes.iter().any(under))
            .map(|l| l.from.as_str())
            .collect();
        for link in stairs.iter().filter(|l| labels.contains(l.from.as_str())) {
            out.push(ExitFact {
                door: form.clone(),
                elevation: link.elevation,
                hex: object.hex,
                to: stem.to_owned(),
                grids: link.grid_hexes.clone(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hatch_lies_flat_and_a_door_stands() {
        assert!(lies_flat([[-112, -357, -18], [112, 63, -15]]));
        assert!(!lies_flat([[-64, -8, 0], [64, 8, 128]]));
        assert!(!lies_flat([[0; 3]; 2]));
    }
}
