//! `data/city.txt` for a hub layer: the base game's table with one area
//! added (SPEC-018 §4.3, §5.2, §5.8; SPEC-019 §3.12, §3.13).
//!
//! [`write_city`] takes the base file's bytes and a [`HubCity`] and returns
//! the layer's file:
//!
//! - **The base areas, hidden.** With [`CityOptions::hide_base_areas`] (on
//!   by default) every base area whose `start_state` reads On has that one
//!   value rewritten to `Off`; nothing else of the base file changes, byte
//!   for byte (comments, spacing, line ends and the other keys stay). At a
//!   new game the engine makes an area known only from `start_state`
//!   (SPEC-018 §5.8), draws and lists only known areas (SPEC-019 §3.12.2,
//!   §3.12.3) and reveals the discovery cells of known areas only, so the
//!   base areas then neither fill the side panel nor show on the world map.
//!   What data cannot hide: a script that runs `mark_area_known` (SPEC-017)
//!   still reveals an area, and a base area's circle still suppresses
//!   encounters inside it (SPEC-018 §5.6, known or not). `lock_state` and
//!   the base entrances' known items make nothing visible and are kept.
//! - **The hub's area,** appended as `[Area NN]` at the first number no
//!   area section of the base file uses (a used but invalid number would
//!   merge with it, §3.3 rule 9), its entrances in order (1 to 32).
//! - **Its world position,** given or chosen by [`choose_world_pos`]: the
//!   hub's circle keeps [`CIRCLE_GAP`] pixels clear of every base area's
//!   circle, because the first area in table order that contains the party
//!   is the one entered (SPEC-019 §3.12.2).
//!
//! The result is read back through the engine's own parsers before it is
//! returned: the base areas parse as before (only `start_state` changed),
//! the hub's area parses with every entrance valid, every map an entrance
//! names has the hub as its area (§5.2: the lowest-numbered area that names
//! a map wins), and the file has no diagnostic the base file lacks.
//! [`crate::ModLayer::set_hub`] makes [`crate::ModLayer::write`] check the
//! layer's own `data/city.txt` against its maps and `[[art]]` rows again.

use crate::EmitError;
use std::collections::BTreeSet;
use vault_formats::fallout2::city::{AreaSize, CityTable, MAX_ENTRANCES};
use vault_formats::fallout2::maps::MapsTable;
use vault_formats::fallout2::text::{self, Diagnostics, SectionedText};
use vault_formats::fallout2::worldmap::WorldmapTable;

/// The layer path of the area table.
pub const CITY_PATH: &str = "data/city.txt";
/// The world size of the base Fallout 2 world map (4 tiles a row, 20
/// tiles), for callers without `data/worldmap.txt` ([`world_size`]).
pub const DEFAULT_WORLD: [i32; 2] = [1400, 1500];
/// The clear distance, in world pixels, between the hub's circle and every
/// base area's circle when the position is chosen.
pub const CIRCLE_GAP: i32 = 40;
/// The largest offset, in world pixels on each axis, of the point the world
/// map heads for when a city is taken from its town list (SPEC-019
/// §3.12.3: on each axis a magnitude from 0 to this and a sign, each value
/// equally likely).
pub const TRAVEL_JITTER: i32 = 16;
/// The highest entry hex (SPEC-018 §4.3 item 6).
pub const MAX_HEX: i32 = 39_999;
/// The highest marker coordinate (items 2 and 3).
pub const MAX_MARKER: i32 = 1023;

/// One entrance of the hub (SPEC-018 §4.3's seven items, in order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubEntrance {
    /// Known at a new game (item 1).
    pub known: bool,
    /// The marker anchor on the town picture, 0 to 1023 each, or both -1
    /// for an entrance with no marker (items 2, 3).
    pub x: i32,
    pub y: i32,
    /// The destination map's `lookup_name` in `maps.txt` (item 4).
    pub lookup_name: String,
    /// -1 to 2 (item 5).
    pub elevation: i32,
    /// -1 to 39999 (item 6).
    pub hex: i32,
    /// -1 to 5 (item 7).
    pub orientation: i32,
}

/// The hub's area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubCity {
    /// `area_name`: ASCII, one line, no `;`, no leading or trailing space.
    pub name: String,
    /// `world_pos`; `None` chooses one with [`choose_world_pos`].
    pub world_pos: Option<[i32; 2]>,
    pub size: AreaSize,
    /// `townmap_art_idx`, the town picture's `intrface` row; `None` is -1.
    pub picture_row: Option<u32>,
    /// 1 to 32 entrances, written as `entrance_0` onward.
    pub entrances: Vec<HubEntrance>,
}

/// How [`write_city`] treats the base table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CityOptions {
    /// Rewrite every base area's `start_state=On` to `Off` (default on).
    pub hide_base_areas: bool,
    /// The hub's own `start_state` (default on: known at a new game).
    pub hub_known: bool,
    /// The world's size in pixels ([`world_size`]; default
    /// [`DEFAULT_WORLD`]).
    pub world: [i32; 2],
}

impl Default for CityOptions {
    fn default() -> Self {
        Self {
            hide_base_areas: true,
            hub_known: true,
            world: DEFAULT_WORLD,
        }
    }
}

/// What [`write_city`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CityWritten {
    /// The layer's `data/city.txt`.
    pub bytes: Vec<u8>,
    /// The hub's area number.
    pub area: u32,
    /// The hub's world position.
    pub world_pos: [i32; 2],
    /// The base areas whose `start_state` was rewritten to `Off`.
    pub hidden: Vec<u32>,
}

fn bad(message: impl Into<String>) -> EmitError {
    EmitError::Append(format!("city.txt: {}", message.into()))
}

/// The world's size in pixels from `data/worldmap.txt` (SPEC-018 §5.3),
/// read through the engine's parser with the layer's `maps.txt`.
pub fn world_size(worldmap_txt: &[u8], maps_txt: &[u8]) -> Result<[i32; 2], EmitError> {
    let mut notes = Diagnostics::default();
    let maps = MapsTable::parse(maps_txt, &mut notes).map_err(|e| bad(e.to_string()))?;
    let table =
        WorldmapTable::parse(worldmap_txt, &maps, &mut notes).map_err(|e| bad(e.to_string()))?;
    Ok(table.world_size())
}

/// A world position for a circle of `size` inside `world`, at least
/// [`CIRCLE_GAP`] pixels clear of each circle in `taken` (centre and
/// size): of the points on the lattice of multiples of 25 that keep the whole circle
/// and the gap inside the world, the one nearest the world's centre (ties
/// by y, then x). `None` when no point is clear.
pub fn choose_world_pos(
    taken: &[([i32; 2], AreaSize)],
    size: AreaSize,
    world: [i32; 2],
) -> Option<[i32; 2]> {
    let margin = size.radius() + CIRCLE_GAP;
    let centre = [i64::from(world[0] / 2), i64::from(world[1] / 2)];
    let mut best: Option<(i64, [i32; 2])> = None;
    // Lattice points are multiples of 25.
    let first = (margin + 24) / 25 * 25;
    let mut y = first;
    while y <= world[1] - 1 - margin {
        let mut x = first;
        while x <= world[0] - 1 - margin {
            if clear([x, y], size, taken) {
                let d = (i64::from(x) - centre[0]).pow(2) + (i64::from(y) - centre[1]).pow(2);
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, [x, y]));
                }
            }
            x += 25;
        }
        y += 25;
    }
    best.map(|(_, at)| at)
}

/// The share of town-list journeys to a city that end inside its circle of
/// `radius`, from where the next click enters it; the others end beside it
/// ([`TRAVEL_JITTER`]).
pub fn arrival_share(radius: i32) -> f64 {
    let axis = || (0..=TRAVEL_JITTER).flat_map(|m| [m, -m]);
    let inside = axis()
        .flat_map(|x| axis().map(move |y| x * x + y * y))
        .filter(|d| *d <= radius * radius)
        .count();
    inside as f64 / f64::from(2 * (TRAVEL_JITTER + 1)).powi(2)
}

/// Whether a circle of `size` at `at` keeps [`CIRCLE_GAP`] clear of every
/// circle in `taken`.
fn clear(at: [i32; 2], size: AreaSize, taken: &[([i32; 2], AreaSize)]) -> bool {
    taken.iter().all(|(p, s)| {
        let need = i64::from(size.radius() + s.radius() + CIRCLE_GAP);
        let d = (i64::from(at[0] - p[0])).pow(2) + (i64::from(at[1] - p[1])).pow(2);
        d >= need * need
    })
}

/// A value the table grammar keeps as written on one line: ASCII, no
/// line break, NUL or `;`, and nothing the trimming would remove.
fn plain(value: &str) -> bool {
    value.is_ascii()
        && !value.contains(['\n', '\r', '\0', ';'])
        && value.trim_matches([' ', '\t']) == value
}

/// Whether `name` is a `lookup_name` the tables keep as written (SPEC-018
/// §3.4 Name, and [`plain`]).
pub fn lookup_name_ok(name: &str) -> bool {
    plain(name) && text::name(name).is_some()
}

fn check_hub(hub: &HubCity, world: [i32; 2]) -> Result<(), EmitError> {
    if hub.name.is_empty() || !plain(&hub.name) {
        return Err(bad(format!(
            "area name {:?} is not one plain ASCII line without `;`",
            hub.name
        )));
    }
    if hub.entrances.is_empty() || hub.entrances.len() > MAX_ENTRANCES {
        return Err(bad(format!(
            "{} entrances; an area takes 1 to {MAX_ENTRANCES}",
            hub.entrances.len()
        )));
    }
    if let Some([x, y]) = hub.world_pos
        && !((0..world[0]).contains(&x) && (0..world[1]).contains(&y))
    {
        return Err(bad(format!(
            "world_pos ({x}, {y}) is outside the {} by {} world",
            world[0], world[1]
        )));
    }
    if hub.picture_row.is_some_and(|row| row > i32::MAX as u32) {
        return Err(bad("picture row above the signed 32-bit range"));
    }
    for (slot, e) in hub.entrances.iter().enumerate() {
        let fail = |m: String| Err(bad(format!("entrance_{slot}: {m}")));
        let marker_ok = (e.x == -1 && e.y == -1)
            || ((0..=MAX_MARKER).contains(&e.x) && (0..=MAX_MARKER).contains(&e.y));
        if !marker_ok {
            return fail(format!(
                "marker ({}, {}) is neither 0 to {MAX_MARKER} each nor (-1, -1)",
                e.x, e.y
            ));
        }
        if !lookup_name_ok(&e.lookup_name) {
            return fail(format!("{:?} is not a lookup name", e.lookup_name));
        }
        if !(-1..=2).contains(&e.elevation) {
            return fail(format!("elevation {} is not -1 to 2", e.elevation));
        }
        if !(-1..=MAX_HEX).contains(&e.hex) {
            return fail(format!("hex {} is not -1 to {MAX_HEX}", e.hex));
        }
        if !(-1..=5).contains(&e.orientation) {
            return fail(format!("orientation {} is not -1 to 5", e.orientation));
        }
    }
    Ok(())
}

/// The base file split into lines, each with its own line end (LF, or
/// none for an unterminated last line).
fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out: Vec<&[u8]> = bytes.split_inclusive(|b| *b == b'\n').collect();
    if out.is_empty() {
        out.push(&[]);
    }
    out
}

/// `line` with the value of its pair (between the first `=` and the
/// comment or line end, trimmed) replaced by `value`.
pub(crate) fn replace_value(line: &[u8], value: &[u8]) -> Option<Vec<u8>> {
    let end = line
        .iter()
        .position(|b| *b == b';' || *b == b'\n')
        .unwrap_or(line.len());
    let eq = line[..end].iter().position(|b| *b == b'=')?;
    let blank = |b: &u8| matches!(*b, b' ' | b'\t' | b'\r');
    let start = eq + 1 + line[eq + 1..end].iter().take_while(|b| blank(b)).count();
    let stop = end
        - line[start..end]
            .iter()
            .rev()
            .take_while(|b| blank(b))
            .count();
    let mut out = Vec::with_capacity(line.len() + value.len());
    out.extend_from_slice(&line[..start]);
    out.extend_from_slice(value);
    out.extend_from_slice(&line[stop..]);
    Some(out)
}

fn diagnostics_text(notes: &Diagnostics) -> Vec<String> {
    notes.0.iter().map(|d| d.to_string()).collect()
}

/// The layer's `data/city.txt`: `base` (the base game's file) with the base
/// areas hidden as `options` says and the hub's area appended (see the
/// module notes). `maps_txt` is the layer's `data/maps.txt`, which must
/// already carry every entrance's lookup name.
pub fn write_city(
    base: &[u8],
    maps_txt: &[u8],
    hub: &HubCity,
    options: &CityOptions,
) -> Result<CityWritten, EmitError> {
    check_hub(hub, options.world)?;
    let mut notes = Diagnostics::default();
    let maps = MapsTable::parse(maps_txt, &mut notes).map_err(|e| bad(e.to_string()))?;
    let mut base_notes = Diagnostics::default();
    let base_table = CityTable::parse(base, &maps, options.world, &mut base_notes)
        .map_err(|e| bad(format!("the base file: {e}")))?;
    let sections = SectionedText::parse(CITY_PATH, base, &mut Diagnostics::default())
        .map_err(|e| bad(e.to_string()))?;
    let area_sections = sections.numbered("area");

    // Each entrance's map, as the engine resolves its lookup name.
    let mut targets = Vec::new();
    for (slot, e) in hub.entrances.iter().enumerate() {
        let number = maps.by_lookup_name(&e.lookup_name).ok_or_else(|| {
            bad(format!(
                "entrance_{slot}: no maps.txt record has lookup_name {:?}",
                e.lookup_name
            ))
        })?;
        targets.push(number);
    }

    // The first number no area section uses.
    let used: BTreeSet<u32> = area_sections.iter().map(|(n, _)| *n).collect();
    let area = (0..=999u32)
        .find(|n| !used.contains(n))
        .ok_or_else(|| bad("every area number 0 to 999 is taken"))?;

    // The world position.
    let taken: Vec<([i32; 2], AreaSize)> =
        base_table.areas().map(|a| (a.world_pos, a.size)).collect();
    let world_pos = match hub.world_pos {
        Some(at) => {
            if !clear(at, hub.size, &taken) {
                return Err(bad(format!(
                    "world_pos ({}, {}) is within {CIRCLE_GAP} pixels of a base area's circle",
                    at[0], at[1]
                )));
            }
            at
        }
        None => choose_world_pos(&taken, hub.size, options.world)
            .ok_or_else(|| bad("no world position is clear of the base areas"))?,
    };

    // Hide the base areas: the effective `start_state` line of each valid
    // area known at a new game.
    let mut edits: std::collections::BTreeMap<usize, Vec<u8>> = Default::default();
    let mut hidden = Vec::new();
    let lines = split_lines(base);
    if options.hide_base_areas {
        for (number, section) in &area_sections {
            let known = base_table
                .get(*number as i32)
                .is_some_and(|a| a.start_known);
            if !known {
                continue;
            }
            let value = section
                .get("start_state")
                .ok_or_else(|| bad(format!("[Area {number}] is known without start_state")))?;
            let index = value.line - 1;
            let line = lines
                .get(index)
                .ok_or_else(|| bad(format!("line {} is past the file", value.line)))?;
            let edited = replace_value(line, b"Off")
                .ok_or_else(|| bad(format!("line {} holds no pair", value.line)))?;
            edits.insert(index, edited);
            hidden.push(*number);
        }
    }
    let mut out = Vec::with_capacity(base.len() + 512);
    for (index, line) in lines.iter().enumerate() {
        match edits.get(&index) {
            Some(edited) => out.extend_from_slice(edited),
            None => out.extend_from_slice(line),
        }
    }

    // Append the hub's area, with the base file's line end.
    let crlf = base.windows(2).any(|w| w == b"\r\n");
    let eol: &str = if crlf { "\r\n" } else { "\n" };
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.extend_from_slice(eol.as_bytes());
    }
    let on_off = |b: bool| if b { "On" } else { "Off" };
    let size = match hub.size {
        AreaSize::Small => "Small",
        AreaSize::Medium => "Medium",
        AreaSize::Large => "Large",
    };
    let mut section = Vec::new();
    if !out.is_empty() {
        section.push(String::new());
    }
    section.push(format!("[Area {area:02}]"));
    section.push(format!("area_name={}", hub.name));
    section.push(format!("world_pos={},{}", world_pos[0], world_pos[1]));
    section.push(format!("start_state={}", on_off(options.hub_known)));
    section.push(format!("size={size}"));
    section.push(format!(
        "townmap_art_idx={}",
        hub.picture_row.map_or(-1, i64::from)
    ));
    section.push("townmap_label_art_idx=-1".into());
    for (slot, e) in hub.entrances.iter().enumerate() {
        section.push(format!(
            "entrance_{slot}={},{},{},{},{},{},{}",
            on_off(e.known),
            e.x,
            e.y,
            e.lookup_name,
            e.elevation,
            e.hex,
            e.orientation
        ));
    }
    for line in section {
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(eol.as_bytes());
    }

    // Read back as the engine reads it.
    let mut out_notes = Diagnostics::default();
    let parsed = CityTable::parse(&out, &maps, options.world, &mut out_notes)
        .map_err(|e| bad(format!("the written file: {e}")))?;
    let (before, after) = (diagnostics_text(&base_notes), diagnostics_text(&out_notes));
    if before != after {
        let new: Vec<&String> = after.iter().filter(|d| !before.contains(d)).collect();
        return Err(bad(format!(
            "the written file has new diagnostics: {new:?}"
        )));
    }
    for old in base_table.areas() {
        let mut expected = old.clone();
        if hidden.contains(&old.number) {
            expected.start_known = false;
        }
        if parsed.get(old.number as i32) != Some(&expected) {
            return Err(bad(format!("base area {} reads back changed", old.number)));
        }
    }
    let ours = parsed
        .get(area as i32)
        .ok_or_else(|| bad(format!("the engine's parser dropped [Area {area:02}]")))?;
    let read_ok = ours.name == hub.name
        && ours.world_pos == world_pos
        && ours.start_known == options.hub_known
        && !ours.start_locked
        && ours.size == hub.size
        && ours.townmap_art == hub.picture_row.map_or(-1, |r| r as i32)
        && ours.entrances.len() == hub.entrances.len()
        && ours
            .entrances
            .iter()
            .zip(hub.entrances.iter().zip(&targets))
            .all(|(got, (e, map))| {
                got.is_some_and(|g| {
                    g.known == e.known
                        && g.marker == (e.x != -1).then_some([e.x, e.y])
                        && g.map == *map
                        && g.elevation == e.elevation
                        && g.tile == e.hex
                        && g.orientation == e.orientation
                })
            });
    if !read_ok {
        return Err(bad(format!(
            "[Area {area:02}] does not read back as written"
        )));
    }
    for (slot, map) in targets.iter().enumerate() {
        let owner = parsed.area_of_map(*map as i32);
        if owner != area as i32 {
            return Err(bad(format!(
                "entrance_{slot}'s map {map} belongs to area {owner} (a lower area names it), not the hub"
            )));
        }
    }
    Ok(CityWritten {
        bytes: out,
        area,
        world_pos,
        hidden,
    })
}

/// One area of a world layer ([`write_cities`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCity {
    /// The area; its `world_pos` must be given.
    pub city: HubCity,
    /// Its `start_state`: known at a new game.
    pub known: bool,
    /// Its entrances may lead to maps an earlier city of the list owns (a
    /// marker's own area entered on a map another area was made for): the
    /// lowest area naming a map owns it (SPEC-018 §5.2), so loading that
    /// map puts the party at the owner's world position. Otherwise every
    /// entrance's map must be this city's own.
    pub shared: bool,
}

/// How [`write_cities`] treats the base table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CitiesOptions {
    /// The world's size in pixels ([`world_size`]).
    pub world: [i32; 2],
    /// Move every base area's circle into the world's top-left corner
    /// (`world_pos` = its radius, twice), besides hiding it: a hidden
    /// area's circle still wins containment over a later area's
    /// (SPEC-019 §3.12.2), so a world of many areas would otherwise have to
    /// keep clear of every base circle. Default on.
    pub park_base_areas: bool,
}

impl Default for CitiesOptions {
    fn default() -> Self {
        Self {
            world: DEFAULT_WORLD,
            park_base_areas: true,
        }
    }
}

/// What [`write_cities`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitiesWritten {
    /// The layer's `data/city.txt`.
    pub bytes: Vec<u8>,
    /// Each city's area number, in the order given.
    pub areas: Vec<u32>,
    /// The base areas whose `start_state` was rewritten to `Off`.
    pub hidden: Vec<u32>,
    /// The base areas whose `world_pos` was moved to the corner.
    pub parked: Vec<u32>,
}

/// The layer's `data/city.txt` for a world layer: `base` with every base
/// area hidden (as [`write_city`]) and, with
/// [`CitiesOptions::park_base_areas`], its circle moved into the world's
/// top-left corner; then every city of `cities` appended in order, each at
/// the next area number no section uses, with its own `start_state`.
/// Every city's position must lie in the world, its circle clear of every
/// other city's and, by [`CIRCLE_GAP`], of every base circle where it now
/// stands. The file is read back through the engine's parser as
/// [`write_city`] does, every entrance of every city resolving to a map
/// that city owns.
///
/// # Errors
///
/// When a city or entrance is invalid (as [`write_city`]), two cities'
/// circles meet, a city is too near a base circle, there are not enough
/// free area numbers, or the file does not read back as written.
#[allow(clippy::too_many_lines)]
pub fn write_cities(
    base: &[u8],
    maps_txt: &[u8],
    cities: &[WorldCity],
    options: &CitiesOptions,
) -> Result<CitiesWritten, EmitError> {
    let world = options.world;
    for (k, c) in cities.iter().enumerate() {
        check_hub(&c.city, world).map_err(|e| bad(format!("city {k} ({}): {e}", c.city.name)))?;
        if c.city.world_pos.is_none() {
            return Err(bad(format!("city {k} ({}) has no world_pos", c.city.name)));
        }
    }
    let mut notes = Diagnostics::default();
    let maps = MapsTable::parse(maps_txt, &mut notes).map_err(|e| bad(e.to_string()))?;
    let mut base_notes = Diagnostics::default();
    let base_table = CityTable::parse(base, &maps, world, &mut base_notes)
        .map_err(|e| bad(format!("the base file: {e}")))?;
    let sections = SectionedText::parse(CITY_PATH, base, &mut Diagnostics::default())
        .map_err(|e| bad(e.to_string()))?;
    let area_sections = sections.numbered("area");
    let mut targets: Vec<Vec<u32>> = Vec::new();
    for c in cities {
        let mut list = Vec::new();
        for (slot, e) in c.city.entrances.iter().enumerate() {
            let number = maps.by_lookup_name(&e.lookup_name).ok_or_else(|| {
                bad(format!(
                    "{} entrance_{slot}: no maps.txt record has lookup_name {:?}",
                    c.city.name, e.lookup_name
                ))
            })?;
            list.push(number);
        }
        targets.push(list);
    }
    let used: BTreeSet<u32> = area_sections.iter().map(|(n, _)| *n).collect();
    let free: Vec<u32> = (0..=999u32).filter(|n| !used.contains(n)).collect();
    if free.len() < cities.len() {
        return Err(bad(format!(
            "{} cities but only {} free area numbers (0 to 999, the base uses {})",
            cities.len(),
            free.len(),
            used.len()
        )));
    }
    let numbers: Vec<u32> = free[..cities.len()].to_vec();
    // Edits of the base: start_state Off, world_pos parked.
    let mut edits: std::collections::BTreeMap<usize, Vec<u8>> = Default::default();
    let mut hidden = Vec::new();
    let mut parked = Vec::new();
    let mut base_circles: Vec<([i32; 2], AreaSize)> = Vec::new();
    let lines = split_lines(base);
    for (number, section) in &area_sections {
        let Some(area) = base_table.get(*number as i32) else {
            continue;
        };
        if area.start_known {
            let value = section
                .get("start_state")
                .ok_or_else(|| bad(format!("[Area {number}] is known without start_state")))?;
            let index = value.line - 1;
            let line = lines
                .get(index)
                .ok_or_else(|| bad(format!("line {} is past the file", value.line)))?;
            let edited = replace_value(line, b"Off")
                .ok_or_else(|| bad(format!("line {} holds no pair", value.line)))?;
            edits.insert(index, edited);
            hidden.push(*number);
        }
        let mut at = area.world_pos;
        if options.park_base_areas
            && let Some(value) = section.get("world_pos")
        {
            let r = area.size.radius();
            let index = value.line - 1;
            let line = lines
                .get(index)
                .ok_or_else(|| bad(format!("line {} is past the file", value.line)))?;
            let edited = replace_value(line, format!("{r},{r}").as_bytes())
                .ok_or_else(|| bad(format!("line {} holds no pair", value.line)))?;
            edits.insert(index, edited);
            parked.push(*number);
            at = [r, r];
        }
        base_circles.push((at, area.size));
    }
    // Every city clear of the base circles and of each other.
    for (k, c) in cities.iter().enumerate() {
        let at = c.city.world_pos.unwrap_or_default();
        if !clear(at, c.city.size, &base_circles) {
            return Err(bad(format!(
                "{} at ({}, {}) is within {CIRCLE_GAP} pixels of a base area's circle",
                c.city.name, at[0], at[1]
            )));
        }
        for o in &cities[..k] {
            let p = o.city.world_pos.unwrap_or_default();
            let need = i64::from(c.city.size.radius() + o.city.size.radius() + 1);
            let d = i64::from(at[0] - p[0]).pow(2) + i64::from(at[1] - p[1]).pow(2);
            if d < need * need {
                return Err(bad(format!(
                    "the circles of {} ({}, {}) and {} ({}, {}) meet",
                    c.city.name, at[0], at[1], o.city.name, p[0], p[1]
                )));
            }
        }
    }
    let mut out = Vec::with_capacity(base.len() + 256 * cities.len());
    for (index, line) in lines.iter().enumerate() {
        match edits.get(&index) {
            Some(edited) => out.extend_from_slice(edited),
            None => out.extend_from_slice(line),
        }
    }
    let crlf = base.windows(2).any(|w| w == b"\r\n");
    let eol: &str = if crlf { "\r\n" } else { "\n" };
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.extend_from_slice(eol.as_bytes());
    }
    let on_off = |b: bool| if b { "On" } else { "Off" };
    for (c, area) in cities.iter().zip(&numbers) {
        let hub = &c.city;
        let at = hub.world_pos.unwrap_or_default();
        let size = match hub.size {
            AreaSize::Small => "Small",
            AreaSize::Medium => "Medium",
            AreaSize::Large => "Large",
        };
        let mut section = Vec::new();
        if !out.is_empty() {
            section.push(String::new());
        }
        section.push(format!("[Area {area:02}]"));
        section.push(format!("area_name={}", hub.name));
        section.push(format!("world_pos={},{}", at[0], at[1]));
        section.push(format!("start_state={}", on_off(c.known)));
        section.push(format!("size={size}"));
        section.push(format!(
            "townmap_art_idx={}",
            hub.picture_row.map_or(-1, i64::from)
        ));
        section.push("townmap_label_art_idx=-1".into());
        for (slot, e) in hub.entrances.iter().enumerate() {
            section.push(format!(
                "entrance_{slot}={},{},{},{},{},{},{}",
                on_off(e.known),
                e.x,
                e.y,
                e.lookup_name,
                e.elevation,
                e.hex,
                e.orientation
            ));
        }
        for line in section {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(eol.as_bytes());
        }
    }
    // Read back as the engine reads it.
    let mut out_notes = Diagnostics::default();
    let parsed = CityTable::parse(&out, &maps, world, &mut out_notes)
        .map_err(|e| bad(format!("the written file: {e}")))?;
    let (before, after) = (diagnostics_text(&base_notes), diagnostics_text(&out_notes));
    if before != after {
        let new: Vec<&String> = after.iter().filter(|d| !before.contains(d)).collect();
        return Err(bad(format!(
            "the written file has new diagnostics: {new:?}"
        )));
    }
    for old in base_table.areas() {
        let mut expected = old.clone();
        if hidden.contains(&old.number) {
            expected.start_known = false;
        }
        if parked.contains(&old.number) {
            let r = old.size.radius();
            expected.world_pos = [r, r];
        }
        if parsed.get(old.number as i32) != Some(&expected) {
            return Err(bad(format!("base area {} reads back changed", old.number)));
        }
    }
    for ((c, area), list) in cities.iter().zip(&numbers).zip(&targets) {
        let hub = &c.city;
        let ours = parsed
            .get(*area as i32)
            .ok_or_else(|| bad(format!("the engine's parser dropped [Area {area:02}]")))?;
        let read_ok = ours.name == hub.name
            && Some(ours.world_pos) == hub.world_pos
            && ours.start_known == c.known
            && !ours.start_locked
            && ours.size == hub.size
            && ours.townmap_art == hub.picture_row.map_or(-1, |r| r as i32)
            && ours.entrances.len() == hub.entrances.len()
            && ours
                .entrances
                .iter()
                .zip(hub.entrances.iter().zip(list))
                .all(|(got, (e, map))| {
                    got.is_some_and(|g| {
                        g.known == e.known
                            && g.marker == (e.x != -1).then_some([e.x, e.y])
                            && g.map == *map
                            && g.elevation == e.elevation
                            && g.tile == e.hex
                            && g.orientation == e.orientation
                    })
                });
        if !read_ok {
            return Err(bad(format!(
                "[Area {area:02}] ({}) does not read back as written",
                hub.name
            )));
        }
        for (slot, map) in list.iter().enumerate() {
            let owner = parsed.area_of_map(*map as i32);
            let ours = owner >= 0 && numbers.contains(&(owner as u32)) && owner <= *area as i32;
            if owner != *area as i32 && !(c.shared && ours) {
                return Err(bad(format!(
                    "{} entrance_{slot}'s map {map} belongs to area {owner} (a lower area names \
                     it), not area {area}",
                    hub.name
                )));
            }
        }
    }
    Ok(CitiesWritten {
        bytes: out,
        areas: numbers,
        hidden,
        parked,
    })
}

/// What [`crate::ModLayer::write`] checks for a hub layer: the layer's
/// `data/city.txt` parses with its `data/maps.txt`; area `area` exists;
/// each of its entrances names a `lookup_name` of a record whose map file
/// is in the layer, with a hex of 0 to 39999 (or -1, the header's
/// entrance); and its picture row is an `[[art]]` interface row of the
/// layer (or a row of the layer's own `art/intrface/intrface.lst`).
pub(crate) fn check_layer(
    files: &std::collections::BTreeMap<String, Vec<u8>>,
    art: &[vault_formats::ArtRegistration],
    area: u32,
    world: [i32; 2],
) -> Result<(), EmitError> {
    let fail = |m: String| Err(EmitError::Manifest(format!("hub area {area}: {m}")));
    let (Some(city), Some(maps_txt)) = (files.get(CITY_PATH), files.get("data/maps.txt")) else {
        return fail("the layer needs both data/city.txt and data/maps.txt".into());
    };
    let mut notes = Diagnostics::default();
    let maps = match MapsTable::parse(maps_txt, &mut notes) {
        Ok(maps) => maps,
        Err(e) => return fail(format!("data/maps.txt: {e}")),
    };
    let table = match CityTable::parse(city, &maps, world, &mut notes) {
        Ok(table) => table,
        Err(e) => return fail(format!("data/city.txt: {e}")),
    };
    let Some(hub) = table.get(area as i32) else {
        return fail("data/city.txt has no such valid area".into());
    };
    if hub.entrances.is_empty() {
        return fail("it has no entrance".into());
    }
    // The parser drops an entrance whose lookup name no record has; a
    // dropped slot is `None`.
    for (slot, entrance) in hub.entrances.iter().enumerate() {
        let Some(entrance) = entrance else {
            return fail(format!(
                "entrance_{slot} is dropped by the engine (no such lookup_name, or an invalid item)"
            ));
        };
        let record = maps.get(entrance.map as i32);
        let path = record.map(|r| r.path());
        if !path.as_ref().is_some_and(|p| files.contains_key(p)) {
            return fail(format!(
                "entrance_{slot} leads to map {} ({}), which is not a map of the layer",
                entrance.map,
                path.unwrap_or_default()
            ));
        }
        if !(-1..=MAX_HEX).contains(&entrance.tile) {
            return fail(format!(
                "entrance_{slot} hex {} is out of range",
                entrance.tile
            ));
        }
    }
    if hub.townmap_art >= 0 {
        let row = hub.townmap_art as u32;
        let registered = art
            .iter()
            .any(|r| r.category == crate::townmap::INTERFACE_CATEGORY && r.index == row);
        let listed = files
            .get(crate::townmap::INTERFACE_LIST)
            .and_then(|list| vault_formats::LstTable::parse(list, vault_formats::LstKind::Art).ok())
            .is_some_and(|t| (row as usize) < t.entries().len());
        if !registered && !listed {
            return fail(format!(
                "its picture row {row} is neither an [[art]] interface row nor a row of the layer's intrface.lst"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPS: &str = "[Map 000]\nmap_name=artemple\nlookup_name=Temple\n\n\
        [Map 001]\nmap_name=arcaves\nlookup_name=Caves\n\n\
        [Map 002]\nmap_name=hubgate\nlookup_name=Gate\n\n\
        [Map 003]\nmap_name=hubbar\nlookup_name=Bar\n";

    /// A base table: a known area with a comment and odd spacing, an
    /// unknown one, an invalid one (no world_pos), a locked known one, and
    /// a final line without a line end.
    const BASE: &str = "; synthetic\n\
        [Area 00]\n\
        area_name=First\n\
        world_pos=700,750\n\
        start_state =  On   ; known at start\n\
        size=Large\n\
        entrance_0=On,10,10,Temple,0,100,0\n\
        \n\
        [Area 01]\n\
        area_name=Second\n\
        world_pos=200,200\n\
        start_state=Off\n\
        entrance_0=Off,10,10,Caves,0,100,0\n\
        \n\
        [Area 3]\n\
        area_name=Broken\n\
        start_state=On\n\
        \n\
        [Area 04]\n\
        area_name=Fourth\n\
        world_pos=1000,300\n\
        start_state=Yes\n\
        lock_state=On\n\
        size=Small";

    fn hub() -> HubCity {
        HubCity {
            name: "Hubtown".into(),
            world_pos: None,
            size: AreaSize::Medium,
            picture_row: Some(469),
            entrances: vec![
                HubEntrance {
                    known: true,
                    x: 100,
                    y: 200,
                    lookup_name: "Gate".into(),
                    elevation: 0,
                    hex: 18850,
                    orientation: 2,
                },
                HubEntrance {
                    known: true,
                    x: -1,
                    y: -1,
                    lookup_name: "bar".into(),
                    elevation: -1,
                    hex: -1,
                    orientation: -1,
                },
            ],
        }
    }

    fn parse(bytes: &[u8]) -> CityTable {
        let mut notes = Diagnostics::default();
        let maps = MapsTable::parse(MAPS.as_bytes(), &mut notes).unwrap();
        CityTable::parse(bytes, &maps, DEFAULT_WORLD, &mut notes).unwrap()
    }

    #[test]
    fn base_areas_are_hidden_and_the_hub_is_appended_at_the_first_free_number() {
        let out = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &hub(),
            &CityOptions::default(),
        )
        .unwrap();
        assert_eq!(
            out.area, 2,
            "0, 1, 3 and 4 are used (3 is invalid but used)"
        );
        assert_eq!(out.hidden, vec![0, 4]);
        let text = String::from_utf8(out.bytes.clone()).unwrap();
        // Only the two values changed; comment and spacing stay.
        assert!(text.contains("start_state =  Off   ; known at start\n"));
        assert!(text.contains("start_state=Off\nlock_state=On\nsize=Small\n\n[Area 02]\n"));
        let expected_prefix = BASE
            .replace("start_state =  On ", "start_state =  Off ")
            .replace("start_state=Yes", "start_state=Off");
        assert!(text.starts_with(&expected_prefix));
        // The invalid area keeps its On: the engine drops it anyway.
        assert!(text.contains("area_name=Broken\nstart_state=On\n"));
        let table = parse(&out.bytes);
        let known: Vec<u32> = table
            .areas()
            .filter(|a| a.start_known)
            .map(|a| a.number)
            .collect();
        assert_eq!(known, vec![2]);
        let ours = table.get(2).unwrap();
        assert_eq!(ours.name, "Hubtown");
        assert_eq!(ours.townmap_art, 469);
        assert_eq!(ours.entrances.len(), 2);
        assert_eq!(ours.entrances[0].unwrap().map, 2);
        assert_eq!(ours.entrances[1].unwrap().marker, None);
        assert_eq!(table.area_of_map(3), 2);
        assert!(table.get(4).unwrap().start_locked);
    }

    #[test]
    fn hiding_is_an_option_and_the_output_is_deterministic() {
        let options = CityOptions {
            hide_base_areas: false,
            ..CityOptions::default()
        };
        let a = write_city(BASE.as_bytes(), MAPS.as_bytes(), &hub(), &options).unwrap();
        let b = write_city(BASE.as_bytes(), MAPS.as_bytes(), &hub(), &options).unwrap();
        assert_eq!(a, b);
        assert!(a.hidden.is_empty());
        assert!(a.bytes.starts_with(BASE.as_bytes()));
        assert_eq!(a.bytes[BASE.len()], b'\n', "the unterminated line is ended");
    }

    #[test]
    fn crlf_files_keep_crlf() {
        let base = BASE.replace('\n', "\r\n");
        let out = write_city(
            base.as_bytes(),
            MAPS.as_bytes(),
            &hub(),
            &CityOptions::default(),
        )
        .unwrap();
        let text = String::from_utf8(out.bytes).unwrap();
        assert!(text.contains("start_state =  Off   ; known at start\r\n"));
        assert!(text.contains("\r\n[Area 02]\r\narea_name=Hubtown\r\n"));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn the_chosen_position_is_clear_of_every_base_circle() {
        let out = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &hub(),
            &CityOptions::default(),
        )
        .unwrap();
        let [x, y] = out.world_pos;
        // Area 0 (Large) sits at the world's centre, so the hub moves off it.
        let d2 = (x - 700).pow(2) + (y - 750).pow(2);
        let need = 20 + 13 + CIRCLE_GAP;
        assert!(d2 >= need * need, "{:?}", out.world_pos);
        assert!(d2 <= (need + 25).pow(2) * 2, "nearest clear lattice point");
        assert_eq!(
            choose_world_pos(&[], AreaSize::Small, [1400, 1500]),
            Some([700, 750])
        );
        assert_eq!(
            choose_world_pos(&[([50, 50], AreaSize::Large)], AreaSize::Large, [100, 100]),
            None
        );
    }

    #[test]
    fn a_given_position_inside_a_base_circle_is_refused() {
        let mut h = hub();
        h.world_pos = Some([705, 750]);
        let error = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &h,
            &CityOptions::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("base area's circle"), "{error}");
        h.world_pos = Some([300, 1200]);
        let out = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &h,
            &CityOptions::default(),
        )
        .unwrap();
        assert_eq!(out.world_pos, [300, 1200]);
    }

    #[test]
    fn bad_entrances_are_refused() {
        type Change = fn(&mut HubEntrance);
        let cases: Vec<(Change, &str)> = vec![
            (|e| e.lookup_name = "Nowhere".into(), "no maps.txt record"),
            (|e| e.lookup_name = "Bad,Name".into(), "not a lookup name"),
            (|e| e.hex = 40_000, "hex 40000"),
            (|e| e.elevation = 3, "elevation 3"),
            (|e| e.orientation = 6, "orientation 6"),
            (|e| e.x = -1, "marker"),
            (|e| e.y = 1024, "marker"),
        ];
        for (change, message) in cases {
            let mut h = hub();
            change(&mut h.entrances[0]);
            let error = write_city(
                BASE.as_bytes(),
                MAPS.as_bytes(),
                &h,
                &CityOptions::default(),
            )
            .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        let mut h = hub();
        h.entrances = (0..33).map(|_| hub().entrances[0].clone()).collect();
        assert!(
            write_city(
                BASE.as_bytes(),
                MAPS.as_bytes(),
                &h,
                &CityOptions::default()
            )
            .is_err()
        );
        h.entrances.truncate(32);
        let out = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &h,
            &CityOptions::default(),
        )
        .unwrap();
        assert_eq!(parse(&out.bytes).get(2).unwrap().entrances.len(), 32);
        h.name = "Semi;colon".into();
        assert!(
            write_city(
                BASE.as_bytes(),
                MAPS.as_bytes(),
                &h,
                &CityOptions::default()
            )
            .is_err()
        );
    }

    #[test]
    fn a_map_a_base_area_already_names_is_refused() {
        let mut h = hub();
        h.entrances[1].lookup_name = "Temple".into();
        let error = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &h,
            &CityOptions::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("belongs to area 0"), "{error}");
    }

    #[test]
    fn replace_value_keeps_everything_but_the_value() {
        assert_eq!(
            replace_value(b"  start_state\t= On \t; c=1\r\n", b"Off").unwrap(),
            b"  start_state\t= Off \t; c=1\r\n"
        );
        assert_eq!(replace_value(b"a=", b"x").unwrap(), b"a=x");
        assert_eq!(replace_value(b"a=b", b"Off").unwrap(), b"a=Off");
        assert!(replace_value(b"; a=b", b"x").is_none());
    }

    #[test]
    fn the_layer_write_checks_the_hub() {
        let out = write_city(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &hub(),
            &CityOptions::default(),
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("emit-hub-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let build = |with_bar: bool, with_art: bool| {
            let mut layer = crate::ModLayer::new("hub-check", "Hub check", "1").unwrap();
            layer.insert(CITY_PATH, out.bytes.clone()).unwrap();
            layer
                .insert("data/maps.txt", MAPS.as_bytes().to_vec())
                .unwrap();
            layer.insert("maps/hubgate.map", vec![0]).unwrap();
            if with_bar {
                layer.insert("maps/hubbar.map", vec![0]).unwrap();
            }
            if with_art {
                layer.insert("art/intrface/twnhub.frm", vec![0]).unwrap();
                layer
                    .register_art(crate::townmap::INTERFACE_CATEGORY, "twnhub.frm", 469)
                    .unwrap();
            }
            layer.set_hub(out.area, DEFAULT_WORLD);
            layer
        };
        build(true, true).write(&dir).unwrap();
        let error = build(false, true).write(&dir).unwrap_err().to_string();
        assert!(error.contains("not a map of the layer"), "{error}");
        let error = build(true, false).write(&dir).unwrap_err().to_string();
        assert!(error.contains("picture row 469"), "{error}");
        let mut wrong = build(true, true);
        wrong.set_hub(1, DEFAULT_WORLD);
        let error = wrong.write(&dir).unwrap_err().to_string();
        assert!(error.contains("not a map of the layer"), "{error}");
        let mut absent = build(true, true);
        absent.set_hub(7, DEFAULT_WORLD);
        assert!(absent.write(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn world_city(name: &str, at: [i32; 2], lookup: &str, known: bool) -> WorldCity {
        WorldCity {
            city: HubCity {
                name: name.into(),
                world_pos: Some(at),
                size: AreaSize::Small,
                picture_row: Some(469),
                entrances: vec![HubEntrance {
                    known: true,
                    x: 40,
                    y: 30,
                    lookup_name: lookup.into(),
                    elevation: -1,
                    hex: -1,
                    orientation: -1,
                }],
            },
            known,
            shared: false,
        }
    }

    #[test]
    fn world_cities_are_appended_in_order_with_the_base_parked() {
        let cities = vec![
            world_city("Gate Town", [300, 300], "Gate", true),
            world_city("Bar Town", [600, 900], "Bar", false),
        ];
        let out = write_cities(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &cities,
            &CitiesOptions::default(),
        )
        .unwrap();
        assert_eq!(out.areas, vec![2, 5], "the free numbers, in order");
        assert_eq!(out.hidden, vec![0, 4]);
        assert_eq!(out.parked, vec![0, 1, 4]);
        let table = parse(&out.bytes);
        assert_eq!(
            table.get(0).unwrap().world_pos,
            [20, 20],
            "Large parked at its radius"
        );
        assert_eq!(table.get(4).unwrap().world_pos, [7, 7]);
        assert!(table.get(2).unwrap().start_known);
        assert!(!table.get(5).unwrap().start_known);
        assert_eq!(table.area_of_map(2), 2);
        assert_eq!(table.area_of_map(3), 5);
        let again = write_cities(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &cities,
            &CitiesOptions::default(),
        )
        .unwrap();
        assert_eq!(out, again);
    }

    #[test]
    fn a_shared_world_city_may_enter_an_earlier_citys_map() {
        let mut second = world_city("Gate Post", [600, 900], "Gate", false);
        let cities = vec![
            world_city("Gate Town", [300, 300], "Gate", true),
            second.clone(),
        ];
        let error = write_cities(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &cities,
            &CitiesOptions::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("belongs to area 2"), "{error}");
        second.shared = true;
        second.city.entrances[0].hex = 12345;
        second.city.entrances[0].elevation = 0;
        let cities = vec![world_city("Gate Town", [300, 300], "Gate", true), second];
        let out = write_cities(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &cities,
            &CitiesOptions::default(),
        )
        .unwrap();
        let table = parse(&out.bytes);
        assert_eq!(table.area_of_map(2), 2, "the first city owns the map");
        assert_eq!(table.get(5).unwrap().entrances[0].unwrap().tile, 12345);
    }

    #[test]
    fn world_cities_whose_circles_meet_are_refused() {
        let cities = vec![
            world_city("One", [300, 300], "Gate", true),
            world_city("Two", [305, 300], "Bar", false),
        ];
        let error = write_cities(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &cities,
            &CitiesOptions::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("meet"), "{error}");
        // Unparked, a city on a base circle is refused.
        let error = write_cities(
            BASE.as_bytes(),
            MAPS.as_bytes(),
            &[world_city("Centre", [700, 750], "Gate", true)],
            &CitiesOptions {
                park_base_areas: false,
                ..CitiesOptions::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("base area's circle"), "{error}");
    }

    #[test]
    fn world_size_reads_the_grid() {
        let worldmap = "[Tile Data]\nnum_horizontal_tiles=2\n\n[Tile 0]\nart_idx=0\n\n[Tile 1]\nart_idx=1\n\n[Tile 2]\nart_idx=2\n";
        let size = world_size(worldmap.as_bytes(), MAPS.as_bytes());
        // Two tiles a row, three tiles: 700 by 600.
        assert_eq!(size.unwrap(), [700, 600]);
    }

    /// The share a journey from the town list ends inside the circle, by the
    /// three sizes, as measured over 400,000 journeys of the engine's draws
    /// (0.1554, 0.5060 and 0.9652).
    #[test]
    fn a_circle_holds_its_share_of_the_town_list_journeys() {
        for (size, want) in [
            (AreaSize::Small, 0.1557),
            (AreaSize::Medium, 0.5052),
            (AreaSize::Large, 0.9654),
        ] {
            let share = arrival_share(size.radius());
            assert!((share - want).abs() < 1e-4, "{size:?} {share}");
        }
        assert_eq!(arrival_share(0), 4.0 / 1156.0);
        assert_eq!(arrival_share(23), 1.0);
    }
}
