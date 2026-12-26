//! Non-player characters: where they stand, which way they face, their
//! sprite set names, AI packet and team (contracts section 10).
//!
//! **Placement.** Critters are placed in input order. Each goes on the
//! walkable hex whose centre is nearest its source position on the ground,
//! among the hexes at most [`CRITTER_RADIUS`] steps from the hex under
//! that position, that holds no exit grid, no door, no earlier critter,
//! and is neither the map entrance nor any door's return hex (critter art
//! blocks movement in the engine, so those must stay clear). Ties go to
//! the lower hex. A critter with no such hex, a position off the grid, a
//! non-finite position or yaw, or hit points below 1 is skipped and
//! reported, never an error. Critters do not change walkability or the
//! sealing border: they can move, scenery cannot.
//!
//! **Facing.** [`crate::walk::Frame::orientation_of_yaw`] and
//! [`crate::walk::Frame::yaw_of_orientation`], both derived from the
//! projection.
//!
//! **Names.** Sprite set `n` (counting the sets placed critters use, in
//! ascending [`crate::BuildInput::critter_art`] index) is stem `mj` plus
//! `n` in four lowercase base-36 digits (contract 10.4), skipping a stem
//! the base list already holds; its files are
//! `art/critters/<stem><suffix>.frm`.
//!
//! **AI packet.** [`choose_ai_packet`]. **Team.** [`DEFAULT_CRITTER_TEAM`].

use std::collections::{BTreeMap, BTreeSet};

use emit::CritterList;
use vault_formats::ai::Packets;
use vault_formats::{FrmArchive, GameProfile, HexGrid};

use crate::exits::hexes_around;
use crate::walk::Frame;
use crate::{BuildError, CritterArt, CritterPlacement, SkippedCritter};

/// How far, in hex steps from the hex under its source position, a
/// critter may be moved to find a free walkable hex.
pub const CRITTER_RADIUS: i32 = 8;

/// The default team of every placed critter. Team 0 is the player's; the
/// base game's own critters use small team numbers, so a shared team well
/// above them keeps converted townsfolk out of base factions' fights while
/// an attack on one still brings in the rest (contract 10.4: one shared
/// team that is not the player's).
pub const DEFAULT_CRITTER_TEAM: i32 = 99;

/// The packet used when no base `data/ai.txt` is supplied (a synthetic
/// build). The engine falls back to the table's first packet for a number
/// it lacks, so any number loads.
pub const FALLBACK_AI_PACKET: i32 = 0;

/// The base AI table's path.
pub const AI_TXT: &str = "data/ai.txt";

/// The prefix of every sprite set stem (contract 10.4).
pub const STEM_PREFIX: &str = "mj";

/// The animations every sprite set must have: stand and walk. Without the
/// stand the critter is invisible; without the walk it vanishes while it
/// walks.
pub const REQUIRED_SUFFIXES: [&str; 2] = ["aa", "ab"];

/// Stem number `n`: [`STEM_PREFIX`] and four lowercase base-36 digits.
/// `None` from 36⁴ on.
pub fn critter_stem(number: u32) -> Option<String> {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if number >= 36u32.pow(4) {
        return None;
    }
    let mut digits = [b'0'; 4];
    let mut rest = number;
    for digit in digits.iter_mut().rev() {
        *digit = DIGITS[(rest % 36) as usize];
        rest /= 36;
    }
    Some(format!(
        "{STEM_PREFIX}{}",
        std::str::from_utf8(&digits).unwrap_or("0000")
    ))
}

/// The next stem from `*next` on that `list` does not hold.
pub(crate) fn next_stem(list: &CritterList, next: &mut u32) -> Result<String, BuildError> {
    loop {
        let stem = critter_stem(*next).ok_or_else(|| {
            BuildError::Input(format!("no unused {STEM_PREFIX}NNNN critter stem is left"))
        })?;
        *next += 1;
        if list.find(&stem).is_none() {
            return Ok(stem);
        }
    }
}

/// The AI packet for peaceful townsfolk, chosen from a Fallout 2
/// `data/ai.txt` (parsed by `vault_formats::ai::Packets::parse_for`).
///
/// Rule: among the packets the engine can resolve by number (a
/// non-negative `packet_num`, and for a number several sections share,
/// the first in the table's sorted order, as `Packets::resolve` picks),
/// take the one with the **highest `min_hp`** (the engine makes a critter
/// flee whenever its hit points are below it, so the highest value fights
/// least), then the **lowest `chance`** (fewest combat taunts), then the
/// lowest packet number. It depends only on the table's bytes.
pub fn choose_ai_packet(ai_txt: &[u8]) -> Result<i32, BuildError> {
    let packets =
        Packets::parse_for(ai_txt, GameProfile::Fallout2).map_err(|e| BuildError::Base {
            file: AI_TXT.into(),
            message: e.to_string(),
        })?;
    let mut seen = BTreeSet::new();
    let mut best: Option<(i32, i32, i32)> = None;
    for packet in &packets.packets {
        if packet.packet_num < 0 || !seen.insert(packet.packet_num) {
            continue;
        }
        let candidate = (packet.min_hp, packet.chance, packet.packet_num);
        let better = best.is_none_or(|(min_hp, chance, number)| {
            (candidate.0, -candidate.1, -candidate.2) > (min_hp, -chance, -number)
        });
        if better {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, number)| number)
        .ok_or_else(|| BuildError::Base {
            file: AI_TXT.into(),
            message: "no packet has a non-negative number".into(),
        })
}

/// Whether a supplied `data/ai.txt` resolves `number` to a packet of that
/// number.
pub(crate) fn has_ai_packet(ai_txt: &[u8], number: i32) -> Result<bool, BuildError> {
    let packets =
        Packets::parse_for(ai_txt, GameProfile::Fallout2).map_err(|e| BuildError::Base {
            file: AI_TXT.into(),
            message: e.to_string(),
        })?;
    Ok(packets.resolve(number).1)
}

/// A sprite set's files by lowercase suffix, checked: every suffix two
/// ASCII letters (no two equal without case), [`REQUIRED_SUFFIXES`]
/// present, and every file an FRM whose six directions all resolve to the
/// same number of frames (a block shared between directions counts; the
/// format cannot tell one direction from six equal ones).
pub(crate) fn checked_art(
    index: usize,
    art: &CritterArt,
) -> Result<BTreeMap<String, Vec<u8>>, BuildError> {
    let bad = |message: String| {
        Err(BuildError::Input(format!(
            "critter art {index} ({}): {message}",
            art.label
        )))
    };
    let mut files = BTreeMap::new();
    for (suffix, bytes) in &art.frms {
        if suffix.len() != 2 || !suffix.bytes().all(|b| b.is_ascii_alphabetic()) {
            return bad(format!("suffix {suffix:?} is not two ASCII letters"));
        }
        let key = suffix.to_ascii_lowercase();
        if files.contains_key(&key) {
            return bad(format!("suffix {key:?} appears twice"));
        }
        let archive = match FrmArchive::parse(bytes) {
            Ok(archive) => archive,
            Err(error) => return bad(format!("{key}: {error}")),
        };
        if let Some(direction) = (0..6)
            .find(|d| (0..archive.frame_count()).any(|frame| archive.frame(*d, frame).is_none()))
        {
            return bad(format!("{key}: direction {direction} lacks frames"));
        }
        files.insert(key, bytes.clone());
    }
    for required in REQUIRED_SUFFIXES {
        if !files.contains_key(required) {
            return bad(format!(
                "has no {required:?} animation; a critter needs stand (aa) and walk (ab)"
            ));
        }
    }
    Ok(files)
}

/// Where one critter goes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spot {
    pub index: usize,
    pub hex: i32,
    pub orientation: u8,
    pub steps: i32,
    pub moved: f64,
}

/// The lying art of a body, the first of these its sprite set has: the
/// static pictures after a fall on the back and on the front (`ra`, `rb`).
pub const BODY_ART: [emit::Anim; 2] = [emit::Anim::DeadFallBack, emit::Anim::DeadFallFront];

/// Place every critter by the rule in the module notes. `reserved` holds
/// the hexes no critter may take besides those the earlier critters take:
/// exit grids, doors, the entrance and return hexes.
///
/// Each critter's search radius ([`CRITTER_RADIUS`] on an exterior build),
/// or the reason it is skipped (checked after its hit points, position and
/// rotation), is `radius` of its index. With `wide`
/// ([`crate::BuildOptions::place_every_critter`]) a critter with no free
/// walkable hex within its radius takes the nearest one further out, ring
/// by ring (the lowest hex of the first ring holding one).
///
/// Nobody stands on the map's rim ([`crate::islands::on_border`]): the engine lets
/// no critter step off it. Who stood there takes the nearest free walkable
/// hex further in, whatever `wide` says.
///
/// Once all stand, [`open_arrivals`] opens the `arrivals`
/// ([`crate::BuildOptions::arrival_markers`]) they close in.
pub(crate) fn place(
    frame: &Frame,
    critters: &[CritterPlacement],
    walkable: &[bool],
    reserved: &BTreeSet<i32>,
    radius: impl Fn(usize) -> Result<i32, String>,
    wide: bool,
    arrivals: &BTreeSet<i32>,
) -> (Vec<Spot>, Vec<SkippedCritter>) {
    let empty = BTreeSet::new();
    let (spots, skipped, _, _) = place_with_occupied(
        frame, critters, walkable, walkable, reserved, &empty, arrivals, radius, wide, arrivals,
    );
    (spots, skipped)
}

/// Like [`place`], but judges floor cuts against `floor_walkable` with
/// `occupied_living` already standing on the elevation and `floor_needed`
/// holding exits, arrivals, doors, and usable objects. Returns the
/// moved/kept/spared counts and plain-language notes for every move or kept
/// cut.
#[allow(clippy::too_many_arguments)]
pub(crate) fn place_with_occupied(
    frame: &Frame,
    critters: &[CritterPlacement],
    walkable: &[bool],
    floor_walkable: &[bool],
    reserved: &BTreeSet<i32>,
    occupied_living: &BTreeSet<i32>,
    floor_needed: &BTreeSet<i32>,
    radius: impl Fn(usize) -> Result<i32, String>,
    wide: bool,
    arrivals: &BTreeSet<i32>,
) -> (
    Vec<Spot>,
    Vec<SkippedCritter>,
    crate::PlaceCutCounts,
    Vec<String>,
) {
    let ground = crate::walk::without_rim(walkable);
    let walkable = ground.as_slice();
    let floor = crate::walk::without_rim(floor_walkable);
    // The player is sent to where the marker stands in the end.
    let inside = arrivals.iter().map(|a| crate::walk::inward(*a, walkable));
    let arrivals: &BTreeSet<i32> = &inside.collect();
    let mut taken: BTreeSet<i32> = BTreeSet::new();
    let mut living_taken: BTreeSet<i32> = occupied_living.clone();
    let mut spots = Vec::new();
    let mut skipped = Vec::new();
    let mut counts = crate::PlaceCutCounts::default();
    let mut notes = Vec::new();
    // Bodies last: nobody alive steps aside for one.
    let (living, dead): (Vec<_>, Vec<_>) = critters.iter().enumerate().partition(|(_, c)| !c.dead);
    // Seed each living critter's projected hex so other living critters count
    // as needed destinations before they are finalized.
    let mut current_living_hex: BTreeMap<usize, i32> = BTreeMap::new();
    for &(index, critter) in &living {
        if critter.hit_points < 1 {
            continue;
        }
        let [x, y] = critter.position.map(f64::from);
        if !x.is_finite() || !y.is_finite() || frame.orientation_of_yaw(critter.yaw).is_none() {
            continue;
        }
        if radius(index).is_err() {
            continue;
        }
        if let Some(origin) = frame.hex_of_tile(frame.tile_of_source(x, y))
            && (0..crate::walk::HEXES as i32).contains(&origin)
        {
            current_living_hex.insert(index, origin);
        }
    }
    for (index, critter) in living.into_iter().chain(dead) {
        let skip = |reason: String| SkippedCritter {
            reference: critter.reference.clone(),
            index,
            reason,
        };
        if critter.hit_points < 1 {
            current_living_hex.remove(&index);
            skipped.push(skip(format!(
                "hit points {}; a critter at 0 or below is dead",
                critter.hit_points
            )));
            continue;
        }
        let [x, y] = critter.position.map(f64::from);
        if !x.is_finite() || !y.is_finite() {
            current_living_hex.remove(&index);
            skipped.push(skip("its position is not finite".into()));
            continue;
        }
        let Some(orientation) = frame.orientation_of_yaw(critter.yaw) else {
            current_living_hex.remove(&index);
            skipped.push(skip("its rotation is not finite".into()));
            continue;
        };
        let target = frame.tile_of_source(x, y);
        let Some(origin) = frame.hex_of_tile(target) else {
            current_living_hex.remove(&index);
            skipped.push(skip(format!(
                "its position ({x:.1}, {y:.1}) is outside the map"
            )));
            continue;
        };
        let reach = match radius(index) {
            Ok(reach) => reach,
            Err(reason) => {
                current_living_hex.remove(&index);
                skipped.push(skip(reason));
                continue;
            }
        };
        let free = |hex: i32| {
            walkable.get(hex as usize).copied().unwrap_or(false)
                && !reserved.contains(&hex)
                && !taken.contains(&hex)
        };
        let needed_for_me: BTreeSet<i32> = if critter.dead {
            BTreeSet::new()
        } else {
            let mut set = floor_needed.clone();
            set.extend(occupied_living.iter().copied());
            for (&other_idx, &h) in &current_living_hex {
                if other_idx != index {
                    set.insert(h);
                }
            }
            set
        };
        let pick_best = |require_no_cut: bool| -> Option<(f64, i32)> {
            let mut best: Option<(f64, i32)> = None;
            for hex in hexes_around(origin, reach, false) {
                if !free(hex)
                    || (require_no_cut
                        && (arrivals.contains(&hex)
                            || crate::cuts_ground(&floor, &living_taken, &needed_for_me, hex)))
                {
                    continue;
                }
                let Some(c) = frame.hex_centre_tile(hex) else {
                    continue;
                };
                let d = (c[0] - target[0]).powi(2) + (c[1] - target[1]).powi(2);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, hex));
                }
            }
            if best.is_none() && (wide || crate::islands::on_border(origin)) {
                best = (reach + 1..=199).find_map(|r| {
                    let hex = hexes_around(origin, r, true)
                        .into_iter()
                        .filter(|h| {
                            free(*h)
                                && (!require_no_cut
                                    || (!arrivals.contains(h)
                                        && !crate::cuts_ground(
                                            &floor,
                                            &living_taken,
                                            &needed_for_me,
                                            *h,
                                        )))
                        })
                        .min()?;
                    let c = frame.hex_centre_tile(hex)?;
                    Some(((c[0] - target[0]).powi(2) + (c[1] - target[1]).powi(2), hex))
                });
            }
            best
        };
        let Some((nat_distance, nat_hex)) = pick_best(false) else {
            current_living_hex.remove(&index);
            skipped.push(skip(format!(
                "no free walkable hex within {reach} steps of hex {origin}"
            )));
            continue;
        };
        let (distance, hex) = if critter.dead {
            (nat_distance, nat_hex)
        } else {
            match crate::classify_ground_cut(&floor, &living_taken, &needed_for_me, nat_hex) {
                crate::CutVerdict::None => (nat_distance, nat_hex),
                crate::CutVerdict::Spared => {
                    counts.spared += 1;
                    (nat_distance, nat_hex)
                }
                crate::CutVerdict::Cuts => {
                    if let Some((alt_distance, alt_hex)) = pick_best(true) {
                        counts.moved += 1;
                        notes.push(format!(
                            "{}: hex {nat_hex} -> {alt_hex} (kept walkable ground in one piece)",
                            critter.reference
                        ));
                        (alt_distance, alt_hex)
                    } else {
                        counts.kept += 1;
                        notes.push(format!(
                            "{}: kept on hex {nat_hex} (cuts walkable ground; no free hex avoids it)",
                            critter.reference
                        ));
                        (nat_distance, nat_hex)
                    }
                }
            }
        };
        taken.insert(hex);
        if !critter.dead {
            living_taken.insert(hex);
            current_living_hex.insert(index, hex);
        }
        spots.push(Spot {
            index,
            hex,
            orientation,
            steps: HexGrid::lattice_distance(origin, hex).unwrap_or(0),
            moved: distance.sqrt() * frame.tile_units(),
        });
    }
    spots.sort_by_key(|s: &Spot| s.index);
    skipped.sort_by_key(|s: &SkippedCritter| s.index);
    let kept =
        |hex: i32| walkable.get(hex as usize).copied().unwrap_or(false) && !reserved.contains(&hex);
    open_arrivals(frame, critters, &mut spots, &kept, arrivals);
    (spots, skipped, counts, notes)
}

/// Nobody closes in a hex scripts send the player to: where no neighbour
/// of one of `arrivals` is free and critters stand on some, one of them
/// moves to a free hex within [`CRITTER_RADIUS`] steps that closes no
/// arrival. A critter placement already shifted off the hex under its
/// source position moves before one standing on its own; then the move is
/// made that leaves the player the most critters to walk up to from the
/// arrival, then the one that takes its critter the least further from its
/// source position (ties to the lower new hex, then to the earlier
/// critter); with none, everyone stays.
/// `open` says whether a hex may hold a critter at all. Nobody else moves.
fn open_arrivals(
    frame: &Frame,
    critters: &[CritterPlacement],
    spots: &mut [Spot],
    open: &impl Fn(i32) -> bool,
    arrivals: &BTreeSet<i32>,
) {
    for arrival in arrivals {
        // A body stands in nobody's way.
        let mut taken: BTreeSet<i32> = spots
            .iter()
            .filter(|s| !critters[s.index].dead)
            .map(|s| s.hex)
            .collect();
        let closed = |a: i32, taken: &BTreeSet<i32>| {
            !crate::walk::neighbours(a).any(|n| open(n) && !taken.contains(&n))
        };
        if !closed(*arrival, &taken) {
            continue;
        }
        let beside: BTreeSet<i32> = crate::walk::neighbours(*arrival).collect();
        // How many critters have a free neighbour the arrival walks to.
        let met = |taken: &BTreeSet<i32>| {
            let mut seen = BTreeSet::from([*arrival]);
            let mut queue = vec![*arrival];
            while let Some(hex) = queue.pop() {
                for n in crate::walk::neighbours(hex) {
                    if open(n) && !taken.contains(&n) && seen.insert(n) {
                        queue.push(n);
                    }
                }
            }
            let near = |hex: &&i32| crate::walk::neighbours(**hex).any(|n| seen.contains(&n));
            taken.iter().filter(near).count()
        };
        type BestMove = ((bool, usize), f64, i32, usize, f64);
        let mut best: Option<BestMove> = None;
        for (i, spot) in spots.iter().enumerate() {
            if !beside.contains(&spot.hex) || critters[spot.index].dead {
                continue;
            }
            let [x, y] = critters[spot.index].position.map(f64::from);
            let target = frame.tile_of_source(x, y);
            let away = |hex: i32| {
                let c = frame.hex_centre_tile(hex)?;
                Some((c[0] - target[0]).hypot(c[1] - target[1]))
            };
            let Some(now) = away(spot.hex) else { continue };
            taken.remove(&spot.hex);
            for hex in hexes_around(spot.hex, CRITTER_RADIUS, false) {
                if !open(hex) || taken.contains(&hex) || beside.contains(&hex) || hex == *arrival {
                    continue;
                }
                taken.insert(hex);
                let closes = arrivals.iter().any(|a| closed(*a, &taken));
                let rank = (spot.steps > 0, if closes { 0 } else { met(&taken) });
                taken.remove(&hex);
                let Some(d) = away(hex).filter(|_| !closes) else {
                    continue;
                };
                let better = best.is_none_or(|(most, further, to, _, _)| {
                    rank > most || (rank == most && (d - now, hex) < (further, to))
                });
                if better {
                    best = Some((rank, d - now, hex, i, d));
                }
            }
            taken.insert(spot.hex);
        }
        if let Some((_, _, hex, i, d)) = best {
            let [x, y] = critters[spots[i].index].position.map(f64::from);
            let origin = frame.hex_of_tile(frame.tile_of_source(x, y));
            spots[i].hex = hex;
            spots[i].moved = d * frame.tile_units();
            spots[i].steps = origin
                .and_then(|o| HexGrid::lattice_distance(o, hex).ok())
                .unwrap_or(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_are_mj_and_four_base_36_digits() {
        assert_eq!(critter_stem(0).unwrap(), "mj0000");
        assert_eq!(critter_stem(35).unwrap(), "mj000z");
        assert_eq!(critter_stem(36).unwrap(), "mj0010");
        assert_eq!(critter_stem(36u32.pow(4) - 1).unwrap(), "mjzzzz");
        assert!(critter_stem(36u32.pow(4)).is_none());
        let list = CritterList::from_base(b"MJ0000,0\nmj0002,1\n").unwrap();
        let mut next = 0;
        assert_eq!(next_stem(&list, &mut next).unwrap(), "mj0001");
        assert_eq!(next_stem(&list, &mut next).unwrap(), "mj0003");
    }

    #[test]
    fn one_person_steps_aside_where_people_close_in_an_arrival() {
        let projection =
            foundry_render::Projection::new(&foundry_render::Calibration::default()).unwrap();
        let window = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = Frame::new(&window, &projection).unwrap();
        let mut walkable = vec![false; 40_000];
        for y in 90..110 {
            for x in 90..110 {
                walkable[y * 200 + x] = true;
            }
        }
        let arrival = 100 * 200 + 100;
        let beside: Vec<i32> = crate::walk::neighbours(arrival).collect();
        let person = |n: usize, hex: i32| {
            let [x, y] = frame.source_of_tile(frame.hex_centre_tile(hex).unwrap());
            CritterPlacement {
                art: 0,
                reference: format!("test.esm:{n:06x}"),
                name: String::new(),
                description: String::new(),
                position: [x as f32, y as f32],
                yaw: 0.0,
                hit_points: 10,
                female: false,
                hidden: false,
                presence_of: None,
                with: None,
                z: None,
                dead: false,
            }
        };
        let crowd: Vec<CritterPlacement> = beside
            .iter()
            .enumerate()
            .map(|(n, h)| person(n, *h))
            .collect();
        let stand = |crowd: &[CritterPlacement], walkable: &[bool], arrivals: &BTreeSet<i32>| {
            let kept = BTreeSet::new();
            let (spots, _) = place(&frame, crowd, walkable, &kept, |_| Ok(8), false, arrivals);
            spots.iter().map(|s| s.hex).collect::<Vec<i32>>()
        };
        let arrivals = BTreeSet::from([arrival]);
        // Without arrivals everyone keeps their place; with one, exactly
        // one person leaves the ring and the player has a way out.
        assert_eq!(stand(&crowd, &walkable, &BTreeSet::new()), beside);
        let opened = stand(&crowd, &walkable, &arrivals);
        let moved: Vec<(i32, i32)> = beside
            .iter()
            .copied()
            .zip(opened.iter().copied())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(!beside.contains(&moved[0].1) && moved[0].1 != arrival);
        // A free neighbour is a way out already: nobody moves.
        assert_eq!(stand(&crowd[1..], &walkable, &arrivals), beside[1..]);
        // Nowhere to go: everyone stays.
        let mut ring = vec![false; 40_000];
        for h in &beside {
            ring[*h as usize] = true;
        }
        assert_eq!(stand(&crowd, &ring, &arrivals), beside);
    }

    #[test]
    fn nobody_is_placed_on_the_rim_of_the_map() {
        let projection =
            foundry_render::Projection::new(&foundry_render::Calibration::default()).unwrap();
        let window = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
        let frame = Frame::new(&window, &projection).unwrap();
        let person = |hex: i32| {
            let [x, y] = frame.source_of_tile(frame.hex_centre_tile(hex).unwrap());
            CritterPlacement {
                art: 0,
                reference: format!("test.esm:{hex:06x}"),
                name: String::new(),
                description: String::new(),
                position: [x as f32, y as f32],
                yaw: 0.0,
                hit_points: 10,
                female: false,
                hidden: false,
                presence_of: None,
                with: None,
                z: None,
                dead: false,
            }
        };
        let stand = |hex: i32, walkable: &[bool]| {
            let none = BTreeSet::new();
            let who = [person(hex)];
            let (spots, _) = place(&frame, &who, walkable, &none, |_| Ok(8), false, &none);
            spots.iter().map(|s| s.hex).collect::<Vec<i32>>()
        };
        let all = vec![true; 40_000];
        for hex in [100, 39_900, 100 * 200, 100 * 200 + 199, 0, 39_999] {
            let stood = stand(hex, &all);
            assert_eq!(stood.len(), 1);
            assert!(
                !crate::islands::on_border(stood[0]),
                "{hex} -> {}",
                stood[0]
            );
            assert!(HexGrid::lattice_distance(hex, stood[0]).unwrap() <= 2);
        }
        // The next column in is as good as any other hex.
        assert_eq!(stand(100 * 200 + 198, &all), [100 * 200 + 198]);
        // The ground further in is beyond the radius: from the rim one goes
        // there all the same, from elsewhere nobody does.
        let mut far = vec![false; 40_000];
        far[100 * 200 + 199] = true;
        far[100 * 200 + 180] = true;
        assert_eq!(stand(100 * 200 + 199, &far), [100 * 200 + 180]);
        assert!(stand(100 * 200 + 198, &far).is_empty());
    }

    fn packet(name: &str, number: i32, min_hp: i32, chance: i32) -> String {
        let mut text = format!("[{name}]\npacket_num={number}\nmin_hp={min_hp}\nchance={chance}\n");
        for key in vault_formats::ai::KEYS
            .iter()
            .chain(vault_formats::ai::END_KEYS.iter())
        {
            if !["packet_num", "min_hp", "chance"].contains(key) {
                text.push_str(&format!("{key}=0\n"));
            }
        }
        text
    }

    #[test]
    fn the_packet_rule_prefers_fleeing_then_quiet_then_low_numbers() {
        let table = [
            packet("aaa", 1, 10, 50),
            packet("bbb", 4, 30, 20),
            packet("ccc", 2, 30, 20),
            packet("ddd", 3, 30, 40),
            packet("eee", -1, 99, 0),
        ]
        .concat();
        assert_eq!(choose_ai_packet(table.as_bytes()).unwrap(), 2);
        // A number two sections share is judged by the first in sorted
        // order, as the engine resolves it.
        let shared = [
            packet("aaa", 5, 1, 0),
            packet("zzz", 5, 90, 0),
            packet("mmm", 6, 2, 0),
        ]
        .concat();
        assert_eq!(choose_ai_packet(shared.as_bytes()).unwrap(), 6);
        assert!(has_ai_packet(shared.as_bytes(), 5).unwrap());
        assert!(!has_ai_packet(shared.as_bytes(), 7).unwrap());
        assert!(choose_ai_packet(packet("x", -2, 1, 1).as_bytes()).is_err());
        assert!(choose_ai_packet(b"[broken]\npacket_num=1\n").is_err());
    }
}
