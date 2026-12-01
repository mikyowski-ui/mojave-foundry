//! Exit grids painted into the floor: the red-brown hex patch of a 1990s
//! isometric RPG that says "walk here to leave", as plain data shared by
//! the painted statics (`map_slicer`) and the ground image (`map_terrain`),
//! as [`crate::Walkway`] and [`crate::Floorplate`] are.
//!
//! Every pixel of map screen space belongs to the hex
//! `HexGrid::pick_hex` returns for it, so the stamp is drawn in each hex's
//! exact screen outline. A pixel of an exit hex is filled lightly towards
//! [`EXIT_FILL`]; one whose neighbour within [`EXIT_BORDER_PX`] pixels
//! (left, right, up or down) lies outside every exit hex is the patch's
//! border, drawn strongly in [`EXIT_LINE`]; one whose direct neighbour
//! lies in another exit hex is an inner hex edge, drawn lighter. So
//! adjacent exit hexes merge into one bordered patch with the hex pattern
//! showing through. Only floor is stamped (the caller applies it to floor
//! pixels, after the floorplate's kerbs and thresholds, so neither paints
//! over it); upright geometry in front keeps hiding it.

use vault_formats::geometry::HexGrid;

/// Hexes in a map.
const HEXES: usize = 40_000;

/// The fill colour, blended at [`EXIT_FILL_ALPHA`].
pub const EXIT_FILL: [u8; 3] = [118, 40, 24];
/// The fill's weight.
pub const EXIT_FILL_ALPHA: f32 = 0.32;
/// The line colour of the border and the inner hex edges.
pub const EXIT_LINE: [u8; 3] = [158, 56, 30];
/// The border's weight.
pub const EXIT_BORDER_ALPHA: f32 = 0.85;
/// An inner hex edge's weight.
pub const EXIT_EDGE_ALPHA: f32 = 0.45;
/// The border's width in pixels.
pub const EXIT_BORDER_PX: i32 = 2;

/// What an exit grid leads to. Every kind is painted alike today; the kind
/// is carried for reports and for a later variant of the look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ExitKind {
    /// Another map (a district, a pocket, an interior).
    #[default]
    Map,
    /// The town map screen.
    Town,
    /// The world map.
    World,
}

/// One exit grid: the hexes it covers (any order; off-grid ignored).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExitMark {
    pub hexes: Vec<i32>,
    pub kind: ExitKind,
}

/// How a pixel is stamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitPixel {
    /// Inside an exit hex, away from every edge.
    Fill,
    /// On an edge between two exit hexes.
    Edge,
    /// On the patch's border.
    Border,
}

/// The per-hex table of a list of [`ExitMark`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitStamp {
    exit: Vec<bool>,
    any: bool,
    grid: HexGrid,
}

fn blend(rgb: [u8; 3], to: [u8; 3], alpha: f32) -> [u8; 3] {
    [0, 1, 2].map(|k| {
        let a = f32::from(rgb[k]);
        (a + (f32::from(to[k]) - a) * alpha)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

impl ExitStamp {
    /// The table of `marks`.
    pub fn new(marks: &[ExitMark]) -> ExitStamp {
        let mut exit = vec![false; HEXES];
        let mut any = false;
        for h in marks.iter().flat_map(|m| m.hexes.iter()) {
            if let Some(slot) = usize::try_from(*h).ok().and_then(|h| exit.get_mut(h)) {
                *slot = true;
                any = true;
            }
        }
        ExitStamp {
            exit,
            any,
            grid: HexGrid::default(),
        }
    }

    /// Whether the stamp changes nothing.
    pub fn is_identity(&self) -> bool {
        !self.any
    }

    fn exit_at(&self, point: [i32; 2]) -> Option<i32> {
        self.grid
            .pick_hex(point)
            .filter(|&h| usize::try_from(h).is_ok_and(|h| self.exit.get(h) == Some(&true)))
    }

    /// How the pixel at integer map screen point `point` is stamped;
    /// `None` outside every exit hex.
    pub fn classify(&self, point: [i32; 2]) -> Option<ExitPixel> {
        if !self.any {
            return None;
        }
        let own = self.exit_at(point)?;
        let mut edge = false;
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for step in 1..=EXIT_BORDER_PX {
                let q = [point[0] + dx * step, point[1] + dy * step];
                match self.exit_at(q) {
                    None => return Some(ExitPixel::Border),
                    Some(h) if step == 1 && h != own => edge = true,
                    Some(_) => {}
                }
            }
        }
        Some(if edge {
            ExitPixel::Edge
        } else {
            ExitPixel::Fill
        })
    }

    /// The stamped colour of a floor pixel at `point`; `None` outside
    /// every exit hex.
    pub fn apply_rgb(&self, rgb: [u8; 3], point: [i32; 2]) -> Option<[u8; 3]> {
        let kind = self.classify(point)?;
        let filled = blend(rgb, EXIT_FILL, EXIT_FILL_ALPHA);
        Some(match kind {
            ExitPixel::Fill => filled,
            ExitPixel::Edge => blend(filled, EXIT_LINE, EXIT_EDGE_ALPHA),
            ExitPixel::Border => blend(filled, EXIT_LINE, EXIT_BORDER_ALPHA),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(grid: HexGrid, hexes: &[i32]) -> [i32; 4] {
        let mut b = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for &h in hexes {
            let c = grid.hex_center(h).expect("centre");
            b = [
                b[0].min(c[0] as i32 - 40),
                b[1].min(c[1] as i32 - 30),
                b[2].max(c[0] as i32 + 40),
                b[3].max(c[1] as i32 + 30),
            ];
        }
        b
    }

    #[test]
    fn stamped_pixels_are_exactly_the_exit_hexes() {
        let grid = HexGrid::default();
        let hexes = [20_100, 20_101, 20_301];
        let stamp = ExitStamp::new(&[ExitMark {
            hexes: hexes.to_vec(),
            kind: ExitKind::World,
        }]);
        let b = bounds(grid, &hexes);
        let (mut inside, mut border, mut edge) = (0, 0, 0);
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                let picked = grid.pick_hex([x, y]);
                let stamped = stamp.apply_rgb([100, 100, 100], [x, y]);
                assert_eq!(
                    stamped.is_some(),
                    picked.is_some_and(|h| hexes.contains(&h)),
                    "pixel {x},{y}"
                );
                match stamp.classify([x, y]) {
                    Some(ExitPixel::Fill) => inside += 1,
                    Some(ExitPixel::Border) => border += 1,
                    Some(ExitPixel::Edge) => edge += 1,
                    None => {}
                }
            }
        }
        assert!(
            inside > 0 && border > 0 && edge > 0,
            "{inside} {border} {edge}"
        );
        // Reddened, not a different hue family.
        let c = stamp
            .apply_rgb([100, 100, 100], {
                let c = grid.hex_center(20_100).unwrap();
                [c[0] as i32, c[1] as i32]
            })
            .unwrap();
        assert!(c[0] > c[1] && c[1] >= c[2].saturating_sub(10), "{c:?}");
        assert!(ExitStamp::new(&[]).is_identity());
    }
}
