//! Target B: the layer-wide cap on under-floor tiles
//! ([`crate::LayerOptions::under_floor_tile_cap`]).
//!
//! The under-floor tiles ([`crate::UnderFloor`]) of every painted elevation
//! of a layer share the one floor art list with the ground tiles, and that
//! list holds 4,096 entries. Each map's tiles come already merged to a
//! library cap by whoever cut them, but the caps of several maps add up,
//! and one real layer filled the list. So where the layer's distinct
//! under-floor tiles are counted (after every ground library, equal tiles
//! sharing one entry across elevations and maps), at most
//! `min(cap, free - UNDER_FLOOR_TILE_RESERVE)` of them are written, `free`
//! being what the list has left after the existing entries, the padding
//! and every ground tile:
//!
//! 1. The tiles kept are the most used ones (squares that draw them,
//!    across the layer), ties to the first seen (map order, elevation
//!    order, tile order).
//! 2. Every other tile is drawn with its nearest kept tile: by a thumbnail
//!    of 8 by 4 cells (10 by 9 pixels each, index 0 pixels left out), the
//!    mean display colour of each cell compared by squared RGB distance
//!    when [`crate::LayerOptions::under_floor_palette`] is given, else the
//!    most frequent index of each cell compared cell by cell; ties to the
//!    first kept. With nothing kept (a full list) its squares are blank.
//!
//! Below the cap nothing changes. Every step is in a fixed order, so the
//! result does not depend on threads or hash order.

use std::collections::BTreeMap;

use crate::layer::{TILE_HEIGHT, TILE_WIDTH};

/// The default of [`crate::LayerOptions::under_floor_tile_cap`].
pub const UNDER_FLOOR_TILE_CAP: usize = 3_000;
/// Floor art list entries left free after the under-floor tiles, whatever
/// the cap: room for what a later layer or a hand edit adds.
pub const UNDER_FLOOR_TILE_RESERVE: usize = 64;

const CELLS_X: usize = 8;
const CELLS_Y: usize = 4;

/// What the cap did, layer-wide ([`crate::BackdropReport::under_floor_cap`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnderFloorCap {
    /// Distinct under-floor tiles the layer's squares name, before the cap
    /// (tiles equal to a ground tile not counted: they share its entry).
    pub distinct: usize,
    /// Tiles written.
    pub used: usize,
    /// The cap in force: the option, lowered to what the list has free
    /// less the reserve.
    pub cap: usize,
    /// The option as given.
    pub requested: usize,
    /// Entries the floor art list had free before the under-floor tiles.
    pub free: usize,
    /// Tiles drawn with another (kept) tile, and those drawn blank because
    /// nothing could be kept.
    pub merged: usize,
    pub blanked: usize,
}

impl UnderFloorCap {
    /// Whether any tile was merged or blanked.
    pub fn merging(&self) -> bool {
        self.merged + self.blanked > 0
    }

    /// One line for `map-report.md`.
    pub fn to_line(&self) -> String {
        let how = if self.merging() {
            format!(
                "merged {} into their nearest kept tile{}",
                self.merged,
                if self.blanked > 0 {
                    format!(", {} drawn blank", self.blanked)
                } else {
                    String::new()
                }
            )
        } else {
            "no merge".to_owned()
        };
        format!(
            "under-floor tile cap (layer): {} distinct, {} written, cap {} (option {}, {} free in \
             the tile list, {} kept in reserve): {how}",
            self.distinct, self.used, self.cap, self.requested, self.free, UNDER_FLOOR_TILE_RESERVE
        )
    }
}

/// The tiles kept and what each dropped tile is drawn with.
pub(crate) struct Capped<'t> {
    /// The kept tiles, in first-seen order.
    pub kept: Vec<&'t [u8]>,
    /// A dropped tile's replacement: `Some` a kept tile, `None` blank.
    pub remap: BTreeMap<&'t [u8], Option<&'t [u8]>>,
    pub report: UnderFloorCap,
}

/// Apply the cap (module notes). `fresh` holds each distinct tile with the
/// squares that draw it, in first-seen order; `free` the list's free
/// entries before them.
pub(crate) fn cap_tiles<'t>(
    fresh: &[(&'t [u8], usize)],
    requested: usize,
    free: usize,
    palette: Option<&[[u8; 3]; 256]>,
) -> Capped<'t> {
    let cap = requested.min(free.saturating_sub(UNDER_FLOOR_TILE_RESERVE));
    let mut report = UnderFloorCap {
        distinct: fresh.len(),
        used: fresh.len(),
        cap,
        requested,
        free,
        merged: 0,
        blanked: 0,
    };
    if fresh.len() <= cap {
        return Capped {
            kept: fresh.iter().map(|(t, _)| *t).collect(),
            remap: BTreeMap::new(),
            report,
        };
    }
    // The most used first, ties to the first seen.
    let mut order: Vec<usize> = (0..fresh.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(fresh[i].1), i));
    let mut keep = vec![false; fresh.len()];
    for &i in order.iter().take(cap) {
        keep[i] = true;
    }
    let kept: Vec<usize> = (0..fresh.len()).filter(|i| keep[*i]).collect();
    let thumbs: Vec<Thumb> = fresh.iter().map(|(t, _)| Thumb::of(t, palette)).collect();
    let mut remap = BTreeMap::new();
    for i in (0..fresh.len()).filter(|i| !keep[*i]) {
        let best = kept
            .iter()
            .map(|&k| (thumbs[i].distance(&thumbs[k]), k))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        match best {
            Some((_, k)) => {
                remap.insert(fresh[i].0, Some(fresh[k].0));
                report.merged += 1;
            }
            None => {
                remap.insert(fresh[i].0, None);
                report.blanked += 1;
            }
        }
    }
    report.used = kept.len();
    Capped {
        kept: kept.into_iter().map(|k| fresh[k].0).collect(),
        remap,
        report,
    }
}

/// A tile's thumbnail (module notes).
enum Thumb {
    /// Mean RGB per cell, and whether the cell has any pixel.
    Colour(Vec<([f64; 3], bool)>),
    /// The most frequent nonzero index per cell (0 for an empty cell).
    Index(Vec<u8>),
}

impl Thumb {
    fn of(tile: &[u8], palette: Option<&[[u8; 3]; 256]>) -> Thumb {
        let (cw, ch) = (TILE_WIDTH / CELLS_X, TILE_HEIGHT / CELLS_Y);
        let cell = |cx: usize, cy: usize| {
            (cy * ch..(cy + 1) * ch).flat_map(move |y| {
                (cx * cw..(cx + 1) * cw)
                    .filter_map(move |x| tile.get(y * TILE_WIDTH + x).copied().filter(|p| *p != 0))
            })
        };
        let cells = (0..CELLS_Y).flat_map(|cy| (0..CELLS_X).map(move |cx| (cx, cy)));
        match palette {
            Some(palette) => Thumb::Colour(
                cells
                    .map(|(cx, cy)| {
                        let (mut sum, mut n) = ([0.0f64; 3], 0usize);
                        for p in cell(cx, cy) {
                            for (k, s) in sum.iter_mut().enumerate() {
                                *s += f64::from(palette[usize::from(p)][k]);
                            }
                            n += 1;
                        }
                        if n == 0 {
                            ([0.0; 3], false)
                        } else {
                            (sum.map(|s| s / n as f64), true)
                        }
                    })
                    .collect(),
            ),
            None => Thumb::Index(
                cells
                    .map(|(cx, cy)| {
                        let mut count = [0u32; 256];
                        for p in cell(cx, cy) {
                            count[usize::from(p)] += 1;
                        }
                        (1..256)
                            .max_by_key(|&i| (count[i], std::cmp::Reverse(i)))
                            .filter(|&i| count[i] > 0)
                            .map_or(0, |i| i as u8)
                    })
                    .collect(),
            ),
        }
    }

    fn distance(&self, other: &Thumb) -> f64 {
        match (self, other) {
            (Thumb::Colour(a), Thumb::Colour(b)) => a
                .iter()
                .zip(b)
                .map(|((x, xs), (y, ys))| match (xs, ys) {
                    (true, true) => (0..3).map(|k| (x[k] - y[k]).powi(2)).sum::<f64>(),
                    (false, false) => 0.0,
                    // A cell painted in one and empty in the other.
                    _ => 3.0 * 255.0 * 255.0,
                })
                .sum(),
            (Thumb::Index(a), Thumb::Index(b)) => {
                a.iter().zip(b).filter(|(x, y)| x != y).count() as f64
            }
            _ => f64::INFINITY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(index: u8) -> Vec<u8> {
        vec![index; TILE_WIDTH * TILE_HEIGHT]
    }

    #[test]
    fn below_the_cap_nothing_changes() {
        let (a, b) = (tile(3), tile(4));
        let fresh = [(&a[..], 5), (&b[..], 1)];
        let out = cap_tiles(&fresh, 10, 4000, None);
        assert_eq!(out.kept, vec![&a[..], &b[..]]);
        assert!(out.remap.is_empty());
        assert!(!out.report.merging());
        assert_eq!(out.report.used, 2);
    }

    #[test]
    fn the_most_used_are_kept_and_the_rest_merge_into_the_nearest() {
        // Grey levels by index: 10 and 11 are near each other, 200 far.
        let mut palette = [[0u8; 3]; 256];
        for (i, entry) in palette.iter_mut().enumerate() {
            *entry = [i as u8; 3];
        }
        let (a, b, c, d) = (tile(10), tile(200), tile(11), tile(190));
        let fresh = [(&a[..], 9), (&b[..], 7), (&c[..], 1), (&d[..], 1)];
        let out = cap_tiles(&fresh, 2, 4000, Some(&palette));
        assert_eq!(out.kept, vec![&a[..], &b[..]]);
        assert_eq!(out.remap[&c[..]], Some(&a[..]));
        assert_eq!(out.remap[&d[..]], Some(&b[..]));
        assert_eq!((out.report.used, out.report.merged), (2, 2));
        assert!(out.report.to_line().contains("merged 2"));
        // Without a palette, by each cell's index: still deterministic.
        let plain = cap_tiles(&fresh, 2, 4000, None);
        assert_eq!(plain.kept, out.kept);
        assert_eq!(plain.remap.len(), 2);
    }

    #[test]
    fn the_cap_never_exceeds_the_free_list_less_the_reserve() {
        let tiles: Vec<Vec<u8>> = (1..=10).map(tile).collect();
        let fresh: Vec<(&[u8], usize)> = tiles.iter().map(|t| (&t[..], 1)).collect();
        let out = cap_tiles(&fresh, 3_000, UNDER_FLOOR_TILE_RESERVE + 4, None);
        assert_eq!(out.report.cap, 4);
        assert_eq!(out.kept.len(), 4);
        // Ties keep the first seen.
        assert_eq!(out.kept, fresh[..4].iter().map(|f| f.0).collect::<Vec<_>>());
        // A full list keeps nothing: every square is blank.
        let full = cap_tiles(&fresh, 3_000, 10, None);
        assert_eq!(full.report.cap, 0);
        assert_eq!(full.report.blanked, 10);
        assert!(full.remap.values().all(Option::is_none));
    }
}
