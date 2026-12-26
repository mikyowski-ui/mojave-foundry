//! The way the engine takes from one hex to another (SPEC-007 section 3.1
//! of the engine), for checks on what a click makes the player walk over.
//!
//! It is no shortest way: a hex keeps the first parent that reached it, a
//! turn costs extra, and the next hex is the one that looks nearest to the
//! goal on the screen. Nor does it avoid exit grids: whoever walks it onto
//! one leaves.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use vault_formats::HexGrid;

use crate::walk::{HEXES, neighbours};

/// The search gives up at this many hexes waiting or done.
const SLOTS: usize = 2000;
/// A step, and what a turn adds to it outside combat.
const STEP: i64 = 50;
const TURN: i64 = 10;

/// A hex reached: where from (index among the done, `None` at the start),
/// in which direction, at what cost.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Reached {
    hex: i32,
    parent: Option<usize>,
    direction: u8,
    cost: i64,
}

/// The hexes the player walks over from `from` to stand beside `goal`,
/// without both ends; `None` when the engine finds no way. `free`: ground
/// nothing blocks (exit grids are free). The goal itself may be blocked.
#[must_use]
pub fn walk_to(from: i32, goal: i32, free: impl Fn(i32) -> bool) -> Option<Vec<i32>> {
    let inside = |h: i32| (0..HEXES as i32).contains(&h);
    if !inside(from) || !inside(goal) {
        return None;
    }
    let grid = HexGrid::default();
    let [gx, gy] = grid.hex_reference(goal).ok()?;
    let left = |hex: i32| {
        grid.hex_reference(hex).map_or(i64::MAX / 4, |[x, y]| {
            let (dx, dy) = ((x - gx).abs(), (y - gy).abs());
            dx + dy - dx.min(dy) / 2
        })
    };
    let mut seen = vec![false; HEXES];
    seen[from as usize] = true;
    // Ordered by cost so far and left, then by slot; a hex takes the lowest
    // slot that is vacant.
    let start = Reached {
        hex: from,
        parent: None,
        direction: 0,
        cost: 0,
    };
    let mut waiting = BinaryHeap::from([Reverse((left(from), 0usize, start))]);
    let mut vacant: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
    let mut unused = 1;
    let mut done: Vec<Reached> = Vec::new();
    while let Some(Reverse((_, slot, at))) = waiting.pop() {
        vacant.push(Reverse(slot));
        if at.hex == goal {
            let mut way = Vec::new();
            let mut parent = at.parent;
            while let Some(k) = parent {
                way.push(done[k].hex);
                parent = done[k].parent;
            }
            way.pop();
            way.reverse();
            return Some(way);
        }
        let parent = done.len();
        done.push(at);
        if done.len() >= SLOTS {
            return None;
        }
        for direction in 0..6 {
            let Ok(next) = HexGrid::step(at.hex, direction, 1) else {
                continue;
            };
            if seen[next as usize] || (next != goal && !free(next)) {
                continue;
            }
            if waiting.len() + 1 >= SLOTS {
                return None;
            }
            seen[next as usize] = true;
            let slot = vacant.pop().map_or_else(
                || {
                    unused += 1;
                    unused - 1
                },
                |Reverse(slot)| slot,
            );
            let turn = if direction == at.direction { 0 } else { TURN };
            let cost = at.cost + STEP + turn;
            let reached = Reached {
                hex: next,
                parent: Some(parent),
                direction,
                cost,
            };
            waiting.push(Reverse((left(next) + cost, slot, reached)));
        }
    }
    None
}

/// Whether somebody who stands on `a`, in the middle of the screen of 640 by
/// 480, sees `b` and can click it.
#[must_use]
pub fn in_view(a: i32, b: i32) -> bool {
    let grid = HexGrid::default();
    match (grid.hex_reference(a), grid.hex_reference(b)) {
        (Ok([ax, ay]), Ok([bx, by])) => (ax - bx).abs() <= 320 && (ay - by).abs() <= 190,
        _ => false,
    }
}

/// Where an exit with the hexes `grid` stands so that few ways to other
/// things run over it; `crossed` counts them by hex. On every piece of ground
/// it stands on (`piece`): its hexes no such way runs over; or else one hex
/// beside them that none does and `may` allows; or else its hex the fewest
/// run over.
#[must_use]
pub fn off_the_ways(
    grid: &[i32],
    crossed: &BTreeMap<i32, usize>,
    piece: impl Fn(i32) -> Option<usize>,
    may: impl Fn(i32) -> bool,
) -> Vec<i32> {
    let count = |hex: &i32| crossed.get(hex).copied().unwrap_or(0);
    let pieces: BTreeSet<Option<usize>> = grid.iter().map(|h| piece(*h)).collect();
    let mut stands = BTreeSet::new();
    for on in pieces {
        let here: Vec<i32> = grid.iter().copied().filter(|h| piece(*h) == on).collect();
        let clear: Vec<i32> = here.iter().copied().filter(|h| count(h) == 0).collect();
        if !clear.is_empty() {
            stands.extend(clear);
            continue;
        }
        let aside = here
            .iter()
            .flat_map(|h| neighbours(*h))
            .filter(|h| !grid.contains(h) && piece(*h) == on && count(h) == 0 && may(*h))
            .min();
        stands.extend(aside.or_else(|| here.iter().copied().min_by_key(|h| count(h))));
    }
    stands.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(column: i32, row: i32) -> i32 {
        row * 200 + column
    }

    #[test]
    fn a_way_ends_beside_the_goal_and_goes_round_what_blocks() {
        let (from, goal) = (hex(100, 100), hex(100, 106));
        let straight = walk_to(from, goal, |_| true).unwrap();
        assert_eq!(
            straight,
            (101..106).map(|r| hex(100, r)).collect::<Vec<_>>()
        );
        // The goal is a thing that blocks: the way still ends beside it.
        assert_eq!(walk_to(from, goal, |h| h != goal), Some(straight));
        let wall = |h: i32| h / 200 != 103 || !(95..105).contains(&(h % 200));
        let round = walk_to(from, goal, wall).unwrap();
        assert!(round.len() > 5 && round.iter().all(|h| wall(*h)));
        // Beside it already: nothing is walked over.
        assert_eq!(walk_to(hex(100, 105), goal, |_| true), Some(Vec::new()));
        // Closed in: no way.
        let closed = |h: i32| h == from;
        assert_eq!(walk_to(from, goal, closed), None);
    }

    #[test]
    fn an_exit_gives_up_the_hexes_others_walk_over() {
        let crossed = BTreeMap::from([(11, 4), (12, 1), (21, 3), (22, 2)]);
        let piece = |h: i32| Some((h / 10) as usize);
        let stay = |_: i32| false;
        assert_eq!(
            off_the_ways(&[10, 11, 12, 13], &crossed, piece, stay),
            [10, 13]
        );
        // Every hex on a way: one stays on each piece, the least walked.
        assert_eq!(
            off_the_ways(&[11, 12, 21, 22], &crossed, piece, stay),
            [12, 22]
        );
        assert_eq!(off_the_ways(&[10, 13], &crossed, piece, stay), [10, 13]);
        // Or it steps aside, one hex, where that is allowed: to no hex a way
        // runs over either.
        let at = hex(100, 100);
        let beside: Vec<i32> = neighbours(at).collect();
        let mut crossed = BTreeMap::from([(at, 2)]);
        crossed.extend(beside[1..].iter().map(|h| (*h, 1)));
        let ground = |_: i32| Some(0);
        assert_eq!(off_the_ways(&[at], &crossed, ground, |_| true), beside[..1]);
        assert_eq!(off_the_ways(&[at], &crossed, ground, stay), [at]);
    }

    #[test]
    fn an_exit_on_every_way_steps_aside_where_it_may() {
        let at = hex(100, 100);
        let beside: Vec<i32> = neighbours(at).collect();
        // Ways run over the exit and all but two hexes beside it.
        let mut crossed: BTreeMap<i32, usize> = beside[2..].iter().map(|h| (*h, 1)).collect();
        crossed.insert(at, 5);
        let one_piece = |_: i32| Some(0);
        let moved = off_the_ways(&[at], &crossed, one_piece, |h| h != beside[0]);
        assert_eq!(moved, [beside[1]]);
        // Not onto other ground, nor where it must not stand.
        let other = |h: i32| Some(usize::from(h != at));
        assert_eq!(off_the_ways(&[at], &crossed, other, |_| true), [at]);
        assert_eq!(off_the_ways(&[at], &crossed, one_piece, |_| false), [at]);
    }
}
