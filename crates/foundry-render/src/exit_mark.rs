//! Exit grids painted into the floor: the red-brown hex patch of a 1990s
//! isometric RPG that says "walk here to leave", as plain data shared by
//! the painted statics (`map_slicer`) and the ground image (`map_terrain`),
//! as [`crate::Walkway`] and [`crate::Floorplate`] are.
//!
//! Every pixel of map screen space belongs to the hex
//! `HexGrid::pick_hex` returns for it, so the stamp is drawn in each hex's
//! exact screen outline, and only inside the exit hexes. A pixel of an exit
//! hex is filled lightly towards [`EXIT_FILL`]. Its distance to the patch's
//! outside is the fewest steps (left, right, up or down) to a pixel in no
//! exit hex: within [`EXIT_HALO_PX`] it is the patch's dark **halo**, drawn
//! solid in [`EXIT_HALO`]; within the next [`EXIT_BORDER_PX`] the bright
//! **outline**, drawn solid in [`EXIT_LINE`]; a pixel whose direct
//! neighbour lies in another exit hex is an inner hex edge, drawn lighter.
//! So adjacent exit hexes merge into one patch with a high-contrast rim (a
//! bright brick-red and ochre line inside a one-pixel near-black halo,
//! which reads on dark rust-brown metal as on pale dirt) and the hex
//! pattern showing through its middle.
//!
//! **Palette.** The halo and the outline are solid, not blended, so each
//! takes one colour whatever the floor under it and quantizes to one
//! palette entry without speckle. [`ExitStamp::with_palette`] snaps both to
//! the entries the layer's quantizer turns them into (the halo kept at
//! least [`EXIT_MIN_RIM_CONTRAST`] in luma under the outline), so a
//! dithering quantizer returns them exactly too. Only floor is stamped (the
//! caller applies it to floor pixels, after the floorplate's kerbs and
//! thresholds, so neither paints over it); upright geometry in front keeps
//! hiding it. Deterministic: no state but the table.

use vault_formats::geometry::HexGrid;

/// Hexes in a map.
const HEXES: usize = 40_000;

/// The fill colour, blended at [`EXIT_FILL_ALPHA`].
pub const EXIT_FILL: [u8; 3] = [118, 40, 24];
/// The fill's weight.
pub const EXIT_FILL_ALPHA: f32 = 0.32;
/// The outline's colour: a bright brick red leaning to ochre (luma about
/// 135: well above a dark metal floor, under pale dirt).
pub const EXIT_LINE: [u8; 3] = [214, 112, 42];
/// The halo's colour: a near-black brown (luma about 19).
pub const EXIT_HALO: [u8; 3] = [38, 14, 8];
/// The outline's weight: solid.
pub const EXIT_BORDER_ALPHA: f32 = 1.0;
/// An inner hex edge's weight (towards [`EXIT_LINE`]).
pub const EXIT_EDGE_ALPHA: f32 = 0.45;
/// The halo's width in pixels (the patch's outermost ring).
pub const EXIT_HALO_PX: i32 = 1;
/// The outline's width in pixels, inside the halo.
pub const EXIT_BORDER_PX: i32 = 2;
/// The least luma step (0 to 255) between the outline and the halo after
/// [`ExitStamp::with_palette`].
pub const EXIT_MIN_RIM_CONTRAST: f32 = 80.0;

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
    /// On the patch's bright outline.
    Border,
    /// On the patch's dark outer halo.
    Halo,
}

/// The per-hex table of a list of [`ExitMark`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitStamp {
    exit: Vec<bool>,
    any: bool,
    grid: HexGrid,
    line: [u8; 3],
    halo: [u8; 3],
}

fn blend(rgb: [u8; 3], to: [u8; 3], alpha: f32) -> [u8; 3] {
    [0, 1, 2].map(|k| {
        let a = f32::from(rgb[k]);
        (a + (f32::from(to[k]) - a) * alpha)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

/// Luma (0 to 255).
fn luma(c: [u8; 3]) -> f32 {
    0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])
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
            line: EXIT_LINE,
            halo: EXIT_HALO,
        }
    }

    /// The stamp with its outline and halo snapped to the palette (module
    /// notes, "Palette"): `nearest` is the quantizer's own nearest-colour
    /// step (a colour to the palette entry it becomes), so the rim
    /// quantizes to exactly those entries, dither or not. The outline is
    /// the entry [`EXIT_LINE`] becomes; the halo the entry [`EXIT_HALO`]
    /// becomes, or black's when that is not [`EXIT_MIN_RIM_CONTRAST`]
    /// darker than the outline.
    pub fn with_palette(mut self, nearest: impl Fn([u8; 3]) -> [u8; 3]) -> ExitStamp {
        let line = nearest(EXIT_LINE);
        let mut halo = nearest(EXIT_HALO);
        if luma(line) - luma(halo) < EXIT_MIN_RIM_CONTRAST {
            halo = nearest([0, 0, 0]);
        }
        self.line = line;
        self.halo = halo;
        self
    }

    /// The outline's and the halo's colours.
    pub fn rim_colours(&self) -> ([u8; 3], [u8; 3]) {
        (self.line, self.halo)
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
        let reach = EXIT_HALO_PX + EXIT_BORDER_PX;
        let mut to_outside = i32::MAX;
        let mut edge = false;
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for step in 1..=reach {
                let q = [point[0] + dx * step, point[1] + dy * step];
                match self.exit_at(q) {
                    None => {
                        to_outside = to_outside.min(step);
                        break;
                    }
                    Some(h) if step == 1 && h != own => edge = true,
                    Some(_) => {}
                }
            }
        }
        Some(if to_outside <= EXIT_HALO_PX {
            ExitPixel::Halo
        } else if to_outside <= reach {
            ExitPixel::Border
        } else if edge {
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
            ExitPixel::Edge => blend(filled, self.line, EXIT_EDGE_ALPHA),
            ExitPixel::Border => blend(filled, self.line, EXIT_BORDER_ALPHA),
            ExitPixel::Halo => self.halo,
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
        let (mut inside, mut border, mut edge, mut halo) = (0, 0, 0, 0);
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
                    Some(ExitPixel::Halo) => halo += 1,
                    None => {}
                }
            }
        }
        assert!(
            inside > 0 && border > 0 && edge > 0 && halo > 0,
            "{inside} {border} {edge} {halo}"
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

    #[test]
    fn a_dark_halo_rings_the_bright_outline() {
        let grid = HexGrid::default();
        let hexes = [20_100, 20_101, 20_102, 20_301, 20_302];
        let stamp = ExitStamp::new(&[ExitMark {
            hexes: hexes.to_vec(),
            kind: ExitKind::Town,
        }]);
        let b = bounds(grid, &hexes);
        let outside = |p: [i32; 2]| grid.pick_hex(p).is_none_or(|h| !hexes.contains(&h));
        let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        let (mut halo, mut border) = (0, 0);
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                let next_to_outside = dirs.iter().any(|(dx, dy)| outside([x + dx, y + dy]));
                match stamp.classify([x, y]) {
                    // Every halo pixel touches the outside; every pixel of
                    // the patch that touches it is halo.
                    Some(ExitPixel::Halo) => {
                        halo += 1;
                        assert!(next_to_outside, "{x},{y}");
                    }
                    Some(ExitPixel::Border) => {
                        border += 1;
                        assert!(!next_to_outside, "{x},{y}");
                        // The outline lies inside the halo: one step
                        // further out along some direction is halo or
                        // outline, never the outside.
                        assert!(dirs.iter().any(|(dx, dy)| matches!(
                            stamp.classify([x + dx, y + dy]),
                            Some(ExitPixel::Halo)
                        ) || matches!(
                            stamp.classify([x + 2 * dx, y + 2 * dy]),
                            Some(ExitPixel::Halo)
                        )));
                    }
                    Some(_) => assert!(!next_to_outside, "{x},{y}"),
                    None => {}
                }
            }
        }
        assert!(halo > 20 && border > halo, "{halo} {border}");
        // Solid rim colours, whatever the floor: on dark rust metal and on
        // pale dirt the outline and the halo are the same two colours, the
        // outline far from both floors' darkness, the halo far darker than
        // dirt.
        let rim = |floor: [u8; 3]| {
            let (mut line, mut dark) = (None, None);
            for y in b[1]..b[3] {
                for x in b[0]..b[2] {
                    match stamp.classify([x, y]) {
                        Some(ExitPixel::Border) => line = stamp.apply_rgb(floor, [x, y]),
                        Some(ExitPixel::Halo) => dark = stamp.apply_rgb(floor, [x, y]),
                        _ => {}
                    }
                }
            }
            (line.unwrap(), dark.unwrap())
        };
        let (metal, dirt) = ([74, 44, 32], [206, 186, 150]);
        assert_eq!(rim(metal), rim(dirt));
        let (line, dark) = rim(metal);
        assert_eq!((line, dark), (EXIT_LINE, EXIT_HALO));
        assert!(luma(line) - luma(metal) >= 60.0, "{line:?}");
        assert!(luma(dirt) - luma(dark) >= 150.0, "{dark:?}");
        assert!(luma(line) - luma(dark) >= EXIT_MIN_RIM_CONTRAST);
        assert!(line[0] > line[1] && line[1] > line[2] && dark[0] > dark[1]);
    }

    #[test]
    fn the_rim_snaps_to_the_palette_and_keeps_its_contrast() {
        // A synthetic palette: a grey ramp, a red ramp, an ochre ramp, and
        // its nearest colour by plain squared RGB distance.
        let mut palette: Vec<[u8; 3]> = Vec::new();
        for i in 0..16u8 {
            palette.push([i * 16, i * 16, i * 16]);
            palette.push([i * 16, i * 6, i * 3]);
            palette.push([i * 15, i * 9, i * 3]);
        }
        let nearest = |c: [u8; 3]| {
            *palette
                .iter()
                .min_by_key(|p| {
                    (0..3)
                        .map(|k| (i32::from(p[k]) - i32::from(c[k])).pow(2))
                        .sum::<i32>()
                })
                .unwrap()
        };
        let marks = [ExitMark {
            hexes: vec![20_100],
            kind: ExitKind::Map,
        }];
        let stamp = ExitStamp::new(&marks).with_palette(nearest);
        let (line, halo) = stamp.rim_colours();
        assert_eq!((line, halo), (nearest(EXIT_LINE), nearest(EXIT_HALO)));
        assert!(palette.contains(&line) && palette.contains(&halo));
        assert!(line[0] > line[1] && line[1] > line[2], "{line:?}");
        assert!(
            luma(line) - luma(halo) >= EXIT_MIN_RIM_CONTRAST,
            "{line:?} {halo:?}"
        );
        // A palette whose halo would be too pale falls back to black's.
        let pale = |c: [u8; 3]| {
            if c == EXIT_HALO {
                [120, 100, 90]
            } else {
                nearest(c)
            }
        };
        let (_, fallback) = ExitStamp::new(&marks).with_palette(pale).rim_colours();
        assert_eq!(fallback, nearest([0, 0, 0]));
        // Deterministic.
        assert_eq!(stamp, ExitStamp::new(&marks).with_palette(nearest));
    }
}
