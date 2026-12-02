//! `mojave-convert probe picks`: every object of a written map with a
//! painted backdrop as the engine's pick test sees it (contracts 12.4,
//! "Interaction"), for `scripts/tb/interact.py` and by hand.
//!
//! Per object: its frame placed as the engine places it (the map's own
//! orientation and frame, default grid: map screen space), how many of
//! its drawn pixels the backdrop covers in the pick test (a group pixel,
//! colour not 0 and depth at least 1, of a group at or past the object's
//! hex, or any group over a flat object) and how many of those are faded,
//! the wall blockers (suppressed wall-category objects) on and around its
//! hex, whether a neighbour hex is open and joined to the entrance's open
//! area (every shown object that does not carry the non-blocking flag
//! blocks, but doors and critters), and the uncovered drawn pixel nearest
//! the sprite's centre that no later-drawn object covers: where a click
//! reaches it. With `--json` one JSON object per line; else a table.
//! Reads the install's `master.dat` (and `patch000.dat`) and `critter.dat`
//! under the layer directory; writes nothing.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::Arc;

use vault_formats::backdrop::{BackdropChunk, BackdropIndex, Suppression};
use vault_formats::map::{MapFile, MapObject};
use vault_formats::pro::{BasicFlags, Category};
use vault_formats::{
    ArtCatalog, ByteSource, Dat2Archive, Dat2Provider, Fid, FrmArchive, GameProfile, HexGrid,
    LayeredVfs, LocalPrototypeCatalog, MemoryDir, ModLayer, ModManifest, Vfs,
};

fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, ByteSource)>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            walk(&path, root, out)?;
        } else {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase();
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            out.push((rel, ByteSource::new(bytes).map_err(|e| e.to_string())?));
        }
    }
    Ok(())
}

struct Canvas {
    /// Map point of image pixel (0, 0).
    offset: [i64; 2],
    size: [u32; 2],
    colour: Vec<u8>,
    depth: Vec<u16>,
    fade: Vec<bool>,
    suppress: Suppression,
}

impl Canvas {
    fn at(&self, p: [i64; 2]) -> Option<(u8, u16, bool)> {
        let x = p[0] - self.offset[0];
        let y = p[1] - self.offset[1];
        if x < 0 || y < 0 || x >= i64::from(self.size[0]) || y >= i64::from(self.size[1]) {
            return None;
        }
        let i = y as usize * self.size[0] as usize + x as usize;
        Some((self.colour[i], self.depth[i], self.fade[i]))
    }
    fn hides(&self, o: &MapObject) -> bool {
        let wall = (o.art_id >> 24) & 0x0f == 3;
        match &self.suppress {
            Suppression::None => false,
            Suppression::Walls => wall,
            Suppression::Pids(p) => p.contains(&o.pid),
            Suppression::WallsAndPids(p) => wall || p.contains(&o.pid),
        }
    }
}

struct Sprite {
    left: i64,
    top: i64,
    width: i64,
    height: i64,
    mask: Vec<bool>,
}

impl Sprite {
    fn drawn(&self, p: [i64; 2]) -> bool {
        let (x, y) = (p[0] - self.left, p[1] - self.top);
        x >= 0
            && y >= 0
            && x < self.width
            && y < self.height
            && self.mask[(y * self.width + x) as usize]
    }
}

/// See the module notes.
pub fn picks(
    f2: &Path,
    layer: &Path,
    map_file: &str,
    json: bool,
    from: Option<i32>,
) -> Result<(), String> {
    let open = |p: &Path| Dat2Archive::open(p).map_err(|e| format!("{}: {e}", p.display()));
    let mut masters = vec![Arc::new(open(&f2.join("master.dat"))?)];
    let patch = f2.join("patch000.dat");
    if patch.is_file() {
        masters.push(Arc::new(open(&patch)?));
    }
    let critter = Arc::new(open(&f2.join("critter.dat"))?);
    let base = Dat2Provider::new(None, masters, Some(critter));
    let mut files = Vec::new();
    walk(layer, layer, &mut files)?;
    let tree = MemoryDir::new(files).map_err(|e| e.to_string())?;
    let vfs = LayeredVfs::new(Arc::new(base), vec![ModLayer::from_tree("layer", tree)]);
    let catalog = LocalPrototypeCatalog::for_game(&vfs, GameProfile::Fallout2);
    let mut art = ArtCatalog::load(&vfs).map_err(|e| e.to_string())?;
    if let Ok(text) = std::fs::read_to_string(layer.join("vault-mod.toml"))
        && let Ok(manifest) = ModManifest::parse(&text)
    {
        art.register(&manifest.art)?;
    }
    let bytes = vfs
        .read(&format!("maps/{map_file}"))
        .map_err(|e| format!("maps/{map_file}: {e}"))?;
    let map = MapFile::parse_for(&bytes, &catalog, GameProfile::Fallout2)
        .map_err(|e| format!("maps/{map_file}: {e}"))?;
    let stem = map_file.trim_end_matches(".map");
    let grid = HexGrid::default();
    let index = match vfs.read(&vault_formats::backdrop::index_path(stem)) {
        Ok(b) => Some(BackdropIndex::parse(&b).map_err(|e| e.to_string())?),
        Err(_) => None,
    };
    let mut frms: BTreeMap<String, Option<FrmArchive>> = BTreeMap::new();
    let (entry_hex, entry_elevation) = (map.header.entry_hex, map.header.entry_elevation);
    if !json {
        println!(
            "map {map_file}: entry hex {entry_hex} elevation {entry_elevation}; backdrop {}",
            index.is_some()
        );
    }
    for (e, objects) in map.objects.elevations.iter().enumerate() {
        let elevation = e as u8;
        let canvas = match index
            .as_ref()
            .and_then(|i| Some((i, i.elevation(elevation)?)))
        {
            Some((index, el)) => {
                let r = grid
                    .hex_reference(el.origin_hex)
                    .map_err(|e| e.to_string())?;
                let n = el.size[0] as usize * el.size[1] as usize;
                let mut c = Canvas {
                    offset: [
                        r[0] - i64::from(el.origin_px[0]),
                        r[1] - i64::from(el.origin_px[1]),
                    ],
                    size: el.size,
                    colour: vec![0; n],
                    depth: vec![0; n],
                    fade: vec![false; n],
                    suppress: el.suppress.clone(),
                };
                for row in 0..el.chunks[1] {
                    for column in 0..el.chunks[0] {
                        if !el.is_present(column, row) {
                            continue;
                        }
                        let path =
                            vault_formats::backdrop::chunk_path(stem, elevation, column, row);
                        let bytes = vfs.read(&path).map_err(|e| format!("{path}: {e}"))?;
                        let chunk = BackdropChunk::parse(&bytes, index, elevation)
                            .map_err(|e| format!("{path}: {e}"))?;
                        for y in 0..chunk.size[1] {
                            for x in 0..chunk.size[0] {
                                let k =
                                    usize::from(y) * usize::from(chunk.size[0]) + usize::from(x);
                                let g = (chunk.origin[1] as usize + usize::from(y))
                                    * el.size[0] as usize
                                    + chunk.origin[0] as usize
                                    + usize::from(x);
                                c.colour[g] = chunk.colour[k];
                                c.depth[g] = chunk.depth.as_ref().map_or(0, |d| d[k]);
                                c.fade[g] = chunk.fade_at(x, y);
                            }
                        }
                    }
                }
                Some(c)
            }
            None => None,
        };
        let suppressed = |o: &MapObject| canvas.as_ref().is_some_and(|c| c.hides(o));
        if objects.is_empty() {
            continue;
        }
        // Open hexes: no shown blocking object but a door or a critter.
        let mut blocked = vec![false; 40_000];
        let mut wall_blocker = vec![false; 40_000];
        for o in objects {
            let Some(h) = o.hex else { continue };
            if suppressed(o) {
                wall_blocker[h as usize] = true;
            } else if o.flags.contains(BasicFlags::HIDDEN) {
                continue;
            }
            let door = format!("{:?}", o.state).starts_with("Door");
            if !o.flags.contains(BasicFlags::NONBLOCKING) && !door && o.pid >> 24 != 1 {
                blocked[h as usize] = true;
            }
        }
        // The exit grids and the hexes next to them: a walk keeps off them
        // where it can (stepping on a grid leaves the map; the engine's own
        // path between two waypoints may cut a corner across one beside
        // the way).
        let mut grids = vec![false; 40_000];
        let mut near_grids = vec![false; 40_000];
        for o in objects {
            let Some(h) = o.hex.filter(|h| (0..40_000).contains(h)) else {
                continue;
            };
            if matches!(
                &o.state,
                vault_formats::map::ObjectState::Other {
                    detail: vault_formats::map::ObjectDetail::ExitGrid { .. },
                    ..
                }
            ) {
                grids[h as usize] = true;
                near_grids[h as usize] = true;
                for d in 0..6 {
                    if let Ok(Some(m)) = HexGrid::neighbor(h, d) {
                        near_grids[m as usize] = true;
                    }
                }
            }
        }
        let mut comp = vec![u32::MAX; 40_000];
        let mut sizes: Vec<u32> = Vec::new();
        for start in 0..40_000usize {
            if blocked[start] || comp[start] != u32::MAX {
                continue;
            }
            let id = sizes.len() as u32;
            comp[start] = id;
            let mut queue = VecDeque::from([start as i32]);
            let mut n = 0;
            while let Some(h) = queue.pop_front() {
                n += 1;
                for d in 0..6 {
                    if let Ok(Some(m)) = HexGrid::neighbor(h, d)
                        && !blocked[m as usize]
                        && comp[m as usize] == u32::MAX
                    {
                        comp[m as usize] = id;
                        queue.push_back(m);
                    }
                }
            }
            sizes.push(n);
        }
        let main = if elevation == entry_elevation && (0..40_000).contains(&entry_hex) {
            comp[entry_hex as usize]
        } else {
            sizes
                .iter()
                .enumerate()
                .max_by_key(|(_, s)| **s)
                .map_or(0, |(i, _)| i as u32)
        };
        // Draw order: flat objects first, then by hex, then map order.
        let key =
            |k: usize, o: &MapObject| (!o.flags.contains(BasicFlags::FLAT), o.hex.unwrap_or(-1), k);
        let mut sprites: Vec<Option<Sprite>> = Vec::with_capacity(objects.len());
        for o in objects {
            let mut got = None;
            if let Some(hex) = o.hex
                && !o.flags.contains(BasicFlags::HIDDEN)
                && !suppressed(o)
                && Category::from_pid(o.pid).is_ok()
                && let Ok(path) = art.path(Fid(o.art_id))
            {
                let frm = frms.entry(path.clone()).or_insert_with(|| {
                    vfs.read(&path)
                        .ok()
                        .and_then(|b| FrmArchive::parse(&b).ok())
                });
                if let Some(frm) = frm {
                    let dir = usize::from(o.orientation);
                    if let Some(frame) = frm.frame(dir, o.frame).or_else(|| frm.frame(dir, 0)) {
                        let shift = frm.shifts.get(dir).copied().unwrap_or([0, 0]);
                        let centre = grid.hex_center(hex).map_err(|e| e.to_string())?;
                        let x = centre[0] + i64::from(shift[0]) + i64::from(o.displacement[0]);
                        let bottom = centre[1] + i64::from(shift[1]) + i64::from(o.displacement[1]);
                        got = Some(Sprite {
                            left: x - i64::from(frame.width / 2),
                            top: bottom - i64::from(frame.height) + 1,
                            width: i64::from(frame.width),
                            height: i64::from(frame.height),
                            mask: frame.pixels().iter().map(|p| *p != 0).collect(),
                        });
                    }
                }
            }
            sprites.push(got);
        }
        for (k, o) in objects.iter().enumerate() {
            let category = o.pid >> 24;
            if !(0..=2).contains(&category) {
                continue;
            }
            let Some(hex) = o.hex else { continue };
            let flat = o.flags.contains(BasicFlags::FLAT);
            let (mut opaque, mut covered, mut faded, mut under) = (0u32, 0u32, 0u32, 0u32);
            let mut best: Option<(i64, [i64; 2])> = None;
            if let Some(s) = &sprites[k] {
                // Aim at the middle of the figure over its own hex: the
                // column the sprite is anchored on (its frames, walking or
                // standing, keep their body there), a little above half its
                // height; sideways distance counts three times.
                let centre = [s.left + s.width / 2, s.top + s.height * 9 / 20];
                for y in 0..s.height {
                    for x in 0..s.width {
                        if !s.mask[(y * s.width + x) as usize] {
                            continue;
                        }
                        opaque += 1;
                        let p = [s.left + x, s.top + y];
                        let cover = canvas.as_ref().and_then(|c| c.at(p)).filter(|(c, d, _)| {
                            *c != 0 && *d >= 1 && (flat || i64::from(*d) > i64::from(hex))
                        });
                        if let Some((_, _, f)) = cover {
                            covered += 1;
                            faded += u32::from(f);
                        }
                        let over = objects.iter().enumerate().any(|(j, other)| {
                            key(j, other) > key(k, o)
                                && sprites[j].as_ref().is_some_and(|t| t.drawn(p))
                        });
                        under += u32::from(over);
                        if cover.is_none() && !over {
                            let d = 3 * (p[0] - centre[0]).abs() + (p[1] - centre[1]).abs();
                            if best.is_none_or(|(b, _)| d < b) {
                                best = Some((d, p));
                            }
                        }
                    }
                }
            }
            let (mut walls_around, mut open, mut reach) = (0, 0, false);
            for d in 0..6 {
                if let Ok(Some(m)) = HexGrid::neighbor(hex, d) {
                    walls_around += u32::from(wall_blocker[m as usize]);
                    if !blocked[m as usize] {
                        open += 1;
                        reach |= comp[m as usize] == main;
                    }
                }
            }
            let on_wall = wall_blocker[hex as usize];
            // Open hexes of the entrance's area 2 to 4 steps away, nearest
            // first: where a player can stand to approach it.
            let mut stand: Vec<i32> = Vec::new();
            let mut seen = std::collections::BTreeSet::from([hex]);
            let mut ring = vec![hex];
            for step in 1..=4 {
                let mut next = Vec::new();
                for h in &ring {
                    for d in 0..6 {
                        if let Ok(Some(m)) = HexGrid::neighbor(*h, d)
                            && seen.insert(m)
                        {
                            next.push(m);
                        }
                    }
                }
                next.sort_unstable();
                if step >= 2 {
                    stand.extend(
                        next.iter()
                            .filter(|m| !blocked[**m as usize] && comp[**m as usize] == main)
                            .take(4),
                    );
                }
                ring = next;
            }
            // A walk from `from` (on this elevation) to the nearest stand
            // hex: every sixth hex of the shortest open way, and its end.
            let route = from
                .filter(|h| (0..40_000).contains(h) && !stand.is_empty())
                .and_then(|start| {
                    let with = |avoid: &[bool]| {
                        let b: Vec<bool> = blocked
                            .iter()
                            .zip(avoid)
                            .enumerate()
                            .map(|(i, (b, a))| *b || (*a && i as i32 != start))
                            .collect();
                        route_to(&b, start, &stand)
                    };
                    with(&near_grids)
                        .or_else(|| with(&grids))
                        .or_else(|| route_to(&blocked, start, &stand))
                });
            if json {
                let click = best.map_or("null".to_owned(), |(_, p)| format!("[{},{}]", p[0], p[1]));
                let stand: Vec<String> = stand.iter().map(ToString::to_string).collect();
                let route: Vec<String> = route
                    .unwrap_or_default()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                println!(
                    "{{\"elevation\":{e},\"id\":{},\"pid\":{},\"hex\":{hex},\"flags\":{},\"script\":{},\"art\":{},\"opaque\":{opaque},\"covered\":{covered},\"faded\":{faded},\"under_objects\":{under},\"wall_on_hex\":{on_wall},\"walls_around\":{walls_around},\"open_neighbours\":{open},\"reachable\":{reach},\"click\":{click},\"stand\":[{}],\"route\":[{}]}}",
                    o.id,
                    o.pid,
                    o.flags.0,
                    o.script_id,
                    sprites[k].is_some(),
                    stand.join(","),
                    route.join(",")
                );
            } else {
                println!(
                    "e{e} id {:5} pid {:#010x} hex {hex:5} flags {:#07x} script {:#010x} art {} px {opaque:5} covered {covered:5} faded {faded:5} under {under:5} wall_on_hex {on_wall} walls_around {walls_around} open {open} reach {reach}",
                    o.id,
                    o.pid,
                    o.flags.0,
                    o.script_id,
                    if sprites[k].is_some() { "ok" } else { "none" },
                );
            }
        }
    }
    Ok(())
}

/// The shortest way over open hexes from `start` to the first of `goals`
/// it reaches, as every sixth hex of it and its last; `None` when none is
/// reached.
fn route_to(blocked: &[bool], start: i32, goals: &[i32]) -> Option<Vec<i32>> {
    let mut parent: BTreeMap<i32, i32> = BTreeMap::from([(start, start)]);
    let mut queue = VecDeque::from([start]);
    let goal = loop {
        let h = queue.pop_front()?;
        if goals.contains(&h) {
            break h;
        }
        for d in 0..6 {
            if let Ok(Some(m)) = HexGrid::neighbor(h, d)
                && !blocked[m as usize]
                && !parent.contains_key(&m)
            {
                parent.insert(m, h);
                queue.push_back(m);
            }
        }
    };
    let mut path = vec![goal];
    let mut h = goal;
    while h != start {
        h = parent[&h];
        path.push(h);
    }
    path.reverse();
    let mut out: Vec<i32> = path.iter().skip(1).step_by(6).copied().collect();
    if out.last() != Some(&goal) {
        out.push(goal);
    }
    Some(out)
}
