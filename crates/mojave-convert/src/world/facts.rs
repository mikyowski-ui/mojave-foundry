//! The facts the partitioner reads, from one pass over the game's master
//! plugin (`crate::audit_story::load`), the door graph the storyline audit
//! computes (`crate::audit_story::world::door_graph`), and one more pass
//! over the plugin's navmeshes.
//!
//! [`WorldFacts`] is plain data keyed by form-key text, so the synthetic
//! tests build it in memory without a plugin.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fnv_esm::{Event, Plugin, Record};
use serde::{Deserialize, Serialize};

use crate::audit_story::analyze::Places;
use crate::audit_story::load::Loaded;
use crate::audit_story::world::door_graph;

/// Source units per exterior cell side.
pub const CELL_UNITS: f32 = 4096.0;

/// A navmesh triangle: three corners in source units.
pub type Triangle = [[f32; 3]; 3];

/// A worldspace.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WorldRow {
    pub form: String,
    pub editor_id: String,
    /// Display name (`FULL`).
    pub name: Option<String>,
    /// The parent worldspace's form key.
    pub parent: Option<String>,
    /// The world map's cell rectangle (`MNAM`): north-west and south-east
    /// cells.
    pub map_cells: Option<[[i32; 2]; 2]>,
    /// Grid cells with at least one placed reference.
    pub cells_with_references: BTreeSet<(i32, i32)>,
}

/// A map marker.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MarkerRow {
    pub form: String,
    pub editor_id: Option<String>,
    /// The marker's display name (`FULL`).
    pub name: Option<String>,
    /// Its worldspace's form key.
    pub world: String,
    pub at: [f32; 2],
    /// The player never sees it (contracts 14.107): it starts switched off,
    /// has no enable parent, and no script, stage, line or objective names
    /// it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub never_shown: bool,
}

/// An interior cell.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct InteriorRow {
    pub form: String,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    /// The id the extract gives it (`mir`'s interior id rule).
    pub id: String,
    pub references: u64,
    /// References a quest or script names, or unique named people.
    pub quest_references: u64,
    pub named_people: u64,
    /// Navmesh triangles in the cell.
    pub navmesh_triangles: u64,
    /// The centre of its navmesh's plan box, the room's own coordinates.
    #[serde(default)]
    pub navmesh_centre: Option<[f32; 2]>,
    /// Its navmesh's plan box: west, south, east, north.
    #[serde(default)]
    pub navmesh_box: Option<[f32; 4]>,
}

/// A door between an interior cell and a worldspace.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExitRow {
    /// The interior cell's form key.
    pub cell: String,
    /// The worldspace side: its form key and the door's position.
    pub world: String,
    pub at: [f32; 2],
    /// The door standing in the worldspace, and its interior partner.
    pub outer_door: String,
    pub inner_door: String,
    /// Either side carries a lock.
    pub locked: bool,
    /// Either side's lock names a key.
    pub key: bool,
}

/// An interior cluster (cells joined by teleport doors between interiors).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ClusterRow {
    /// The root cell's form key (the smallest form id).
    pub root: String,
    pub cells: Vec<String>,
    pub exits: Vec<ExitRow>,
    /// The (worldspace, marker) nearest any exterior door.
    pub anchor_world: Option<String>,
    pub anchor_marker: Option<String>,
}

/// A door between two worldspaces.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CrossingRow {
    pub from_world: String,
    pub from: [f32; 2],
    pub to_world: String,
    pub to: [f32; 2],
}

/// An exterior reference, reduced to what the partition counts.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExteriorRef {
    pub form: String,
    pub world: String,
    pub at: [f32; 2],
    /// A quest or script names it (objective target, script reference).
    pub quest: bool,
    /// A person whose base has a name and is placed once.
    pub named_person: bool,
    /// A teleport door.
    pub door: bool,
    /// The quests whose own data names it (editor ids, sorted): a stage's
    /// result script, an objective's target, the quest's own script, a
    /// result script of the quest's dialogue, or the place or target of a
    /// package any of those names ([`quest_anchors`]). Such a reference is
    /// a **quest anchor**: the partition gives it a window even alone
    /// (`quest_anchor_min_points`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quests: Vec<String>,
}

/// Everything the partitioner reads.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WorldFacts {
    /// `fo3` or `fnv`.
    pub game: String,
    /// The master plugin, lowercase.
    pub plugin: String,
    /// Worldspaces by form key.
    pub worlds: BTreeMap<String, WorldRow>,
    pub markers: Vec<MarkerRow>,
    /// Interior cells by form key.
    pub interiors: BTreeMap<String, InteriorRow>,
    pub clusters: Vec<ClusterRow>,
    pub crossings: Vec<CrossingRow>,
    pub exterior_refs: Vec<ExteriorRef>,
    /// Navmesh triangles of exterior cells, by (worldspace form key, x, y).
    pub navmesh: BTreeMap<(String, i32, i32), Vec<Triangle>>,
    /// Interior cells a placed reference's own script names a reference
    /// in (an elevator's or a pod's `MoveTo` to a marker of a cell no door
    /// leads to): where the scripted reference stands, and the cell.
    /// Sorted. Optional (serde default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub script_links: Vec<ScriptLink>,
}

/// A placed reference whose own script names a reference standing in an
/// interior cell other than its own ([`WorldFacts::script_links`]).
#[derive(Debug, Clone, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
pub struct ScriptLink {
    /// Where the scripted reference stands: its interior cell's form key,
    /// else its worldspace's editor id and position.
    pub from_interior: Option<String>,
    pub from_world: Option<String>,
    pub at: [f32; 2],
    /// The interior cell (form key) of the reference its script names.
    pub to_interior: String,
}

impl WorldFacts {
    /// A worldspace's form key by editor id (case folded).
    pub fn world_by_editor_id(&self, editor_id: &str) -> Option<&WorldRow> {
        self.worlds
            .values()
            .find(|w| w.editor_id.eq_ignore_ascii_case(editor_id))
    }

    /// The navmesh triangles of the exterior cells of `world` that a
    /// square of `side` units centred at `centre` touches.
    pub fn triangles_near(&self, world: &str, centre: [f32; 2], side: f32) -> Vec<&Triangle> {
        let half = side * 0.5;
        let x0 = ((centre[0] - half) / CELL_UNITS).floor() as i32;
        let x1 = ((centre[0] + half) / CELL_UNITS).floor() as i32;
        let y0 = ((centre[1] - half) / CELL_UNITS).floor() as i32;
        let y1 = ((centre[1] + half) / CELL_UNITS).floor() as i32;
        let mut out = Vec::new();
        for x in x0..=x1 {
            for y in y0..=y1 {
                if let Some(list) = self.navmesh.get(&(world.to_owned(), x, y)) {
                    out.extend(list.iter());
                }
            }
        }
        out
    }
}

/// The interior id `mir`'s extract gives a cell: its lowercase editor id
/// with anything but ASCII letters, digits, `_` and `-` replaced by `_`,
/// else `cell_<plugin>_<local id>` the same way (the rule of `mir`'s
/// `cells::interior_id`, which `Mir::interior` looks cells up by).
pub fn interior_id(editor_id: Option<&str>, plugin: &str, local_id: u32) -> String {
    let raw = match editor_id.map(str::trim).filter(|e| !e.is_empty()) {
        Some(editor_id) => editor_id.to_ascii_lowercase(),
        None => format!("cell_{plugin}_{:06x}", local_id & 0x00FF_FFFF),
    };
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Clusters anchored to a marker the player never sees anchor to the shown
/// one of its worldspace nearest any of their doors instead (contracts
/// 14.107): the other may have no area, and they would have no way in.
fn anchor_to_shown_markers(facts: &mut WorldFacts) {
    let WorldFacts {
        clusters, markers, ..
    } = facts;
    for cluster in clusters {
        let hidden = markers
            .iter()
            .find(|m| Some(&m.form) == cluster.anchor_marker.as_ref())
            .is_some_and(|m| m.never_shown);
        if !hidden {
            continue;
        }
        let nearest = markers
            .iter()
            .filter(|m| !m.never_shown && Some(&m.world) == cluster.anchor_world.as_ref())
            .flat_map(|m| {
                let doors = cluster.exits.iter().filter(|e| e.world == m.world);
                doors.map(move |e| ((e.at[0] - m.at[0]).hypot(e.at[1] - m.at[1]), m))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.form.cmp(&b.1.form)));
        if let Some((_, marker)) = nearest {
            cluster.anchor_marker = Some(marker.form.clone());
        }
    }
}

/// The forms a quest or a script names: every script's references
/// (`SCRO`: script records, quest stage, dialogue and terminal result
/// scripts) and every quest objective's targets.
fn quest_forms(loaded: &Loaded) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut take = |body: &fnv_esm::ScriptBody| {
        for r in &body.references {
            if let fnv_esm::ScriptReference::Form(f) = r
                && f.0 != 0
            {
                out.insert(f.0);
            }
        }
    };
    for script in loaded.scripts.values() {
        take(&script.body);
    }
    for quest in loaded.quests.values() {
        for stage in &quest.stages {
            for entry in &stage.entries {
                take(&entry.script);
            }
        }
    }
    for (_, _, info) in &loaded.infos {
        take(&info.result_begin);
        take(&info.result_end);
    }
    for terminal in loaded.terminals.values() {
        for item in &terminal.items {
            take(&item.script);
        }
    }
    for quest in loaded.quests.values() {
        for objective in &quest.objectives {
            for target in &objective.targets {
                if target.target.0 != 0 {
                    out.insert(target.target.0);
                }
            }
        }
    }
    out
}

/// The forms each quest's own data names (form id to the quests' form
/// ids): its stages' result scripts, its objectives' targets, its own
/// attached script, the result scripts of the dialogue that belongs to it
/// (an INFO's quest, else its topic's quests), and the places and targets
/// of the packages any of those name. Unlike [`quest_forms`] (any script),
/// an object's own script does not make a quest anchor.
pub fn quest_anchors(loaded: &Loaded) -> BTreeMap<u32, BTreeSet<u32>> {
    let mut out: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let take = |out: &mut BTreeMap<u32, BTreeSet<u32>>, quest: u32, body: &fnv_esm::ScriptBody| {
        for r in &body.references {
            if let fnv_esm::ScriptReference::Form(f) = r
                && f.0 != 0
            {
                out.entry(f.0).or_default().insert(quest);
            }
        }
    };
    for (&q, quest) in &loaded.quests {
        for stage in &quest.stages {
            for entry in &stage.entries {
                take(&mut out, q, &entry.script);
            }
        }
        for objective in &quest.objectives {
            for target in &objective.targets {
                if target.target.0 != 0 {
                    out.entry(target.target.0).or_default().insert(q);
                }
            }
        }
        if let Some(script) = loaded
            .scripts_of
            .get(&q)
            .and_then(|s| loaded.scripts.get(s))
        {
            take(&mut out, q, &script.body);
        }
    }
    for (_, topic, info) in &loaded.infos {
        let quests: Vec<u32> = match info.quest.filter(|q| !q.is_null()) {
            Some(q) => vec![q.0],
            None => topic
                .and_then(|t| loaded.topics.get(&t))
                .map(|t| {
                    t.quests
                        .iter()
                        .filter(|q| !q.is_null())
                        .map(|q| q.0)
                        .collect()
                })
                .unwrap_or_default(),
        };
        for q in quests {
            take(&mut out, q, &info.result_begin);
            take(&mut out, q, &info.result_end);
        }
    }
    // The packages named so far: their places and targets.
    let mut more: Vec<(u32, BTreeSet<u32>)> = Vec::new();
    for (form, quests) in &out {
        let Some(package) = loaded.packages.get(form) else {
            continue;
        };
        let forms = [
            package.location.as_ref().and_then(|l| l.form()),
            package.location2.as_ref().and_then(|l| l.form()),
            package.target.as_ref().and_then(|t| t.form()),
            package.target2.as_ref().and_then(|t| t.form()),
        ];
        for f in forms.into_iter().flatten() {
            more.push((f.0, quests.clone()));
        }
    }
    for (f, quests) in more {
        out.entry(f).or_default().extend(quests);
    }
    out
}

/// The facts of a loaded plugin. `bytes` is the plugin again, for the
/// navmesh pass; `skip` says which worldspaces (by editor id) the pass may
/// leave out.
pub fn from_loaded(
    loaded: &Loaded,
    bytes: &[u8],
    game: &str,
    skip: &dyn Fn(&str) -> bool,
) -> Result<WorldFacts, String> {
    let places = Places::new(loaded);
    let graph = door_graph(loaded, &places);
    let key = |id: u32| loaded.key(id).to_string();
    let mut facts = WorldFacts {
        game: game.to_owned(),
        plugin: loaded.plugin.clone(),
        ..WorldFacts::default()
    };
    for (id, world) in &loaded.worlds {
        facts.worlds.insert(
            key(*id),
            WorldRow {
                form: key(*id),
                editor_id: world.common.editor_id.clone().unwrap_or_else(|| key(*id)),
                name: world
                    .common
                    .full_name
                    .clone()
                    .filter(|n| !n.trim().is_empty()),
                parent: world.parent.filter(|p| !p.is_null()).map(|p| key(p.0)),
                map_cells: world.map_data.map(|m| {
                    [
                        [i32::from(m.north_west[0]), i32::from(m.north_west[1])],
                        [i32::from(m.south_east[0]), i32::from(m.south_east[1])],
                    ]
                }),
                cells_with_references: BTreeSet::new(),
            },
        );
    }
    // Unique named people: a named NPC or creature base placed once.
    let mut placed_count: HashMap<u32, u32> = HashMap::new();
    for p in &loaded.placed {
        if let Some(b) = p.base {
            *placed_count.entry(b).or_default() += 1;
        }
    }
    let named_base = |base: u32| -> bool {
        let named = loaded
            .npcs
            .get(&base)
            .map(|n| n.common.full_name.as_deref())
            .or_else(|| {
                loaded
                    .creatures
                    .get(&base)
                    .map(|c| c.common.full_name.as_deref())
            })
            .flatten()
            .is_some_and(|n| !n.trim().is_empty());
        named && placed_count.get(&base).copied().unwrap_or(0) == 1
    };
    let quest = quest_forms(loaded);
    let anchors = quest_anchors(loaded);
    let quest_editor =
        |q: u32| -> String { loaded.editor_ids.get(&q).cloned().unwrap_or_else(|| key(q)) };
    let local = |id: u32| id & 0x00FF_FFFF;
    for (id, row) in &loaded.cells {
        if !row.interior {
            continue;
        }
        facts.interiors.insert(
            key(*id),
            InteriorRow {
                form: key(*id),
                editor_id: row.editor_id.clone(),
                name: row.name.clone(),
                id: interior_id(row.editor_id.as_deref(), &loaded.plugin, local(*id)),
                ..InteriorRow::default()
            },
        );
    }
    for p in &loaded.placed {
        let person = (p.sig == fnv_esm::sigs::ACHR || p.sig == fnv_esm::sigs::ACRE)
            && p.base.is_some_and(named_base);
        let is_quest = quest.contains(&p.form);
        let door = p.teleport.is_some();
        let cell = p.cell.and_then(|c| loaded.cells.get(&c));
        if cell.is_some_and(|c| c.interior) {
            if let Some(row) = p.cell.and_then(|c| facts.interiors.get_mut(&key(c))) {
                row.references += 1;
                if is_quest || person {
                    row.quest_references += 1;
                }
                if person {
                    row.named_people += 1;
                }
            }
            continue;
        }
        let Some(world) = places.world_of(p) else {
            continue;
        };
        let world_key = key(world);
        let grid = (
            (p.position[0] / CELL_UNITS).floor() as i32,
            (p.position[1] / CELL_UNITS).floor() as i32,
        );
        if let Some(w) = facts.worlds.get_mut(&world_key) {
            w.cells_with_references.insert(grid);
        }
        if p.marker {
            facts.markers.push(MarkerRow {
                form: key(p.form),
                editor_id: loaded.editor_ids.get(&p.form).cloned(),
                name: p.name.clone(),
                world: world_key.clone(),
                at: [p.position[0], p.position[1]],
                never_shown: p.disabled && p.enable_parent.is_none() && !is_quest,
            });
        }
        // Nobody goes to a radio station's sender: it asks for no window
        // (contracts 14.107).
        let sender = p.base.is_some_and(|b| loaded.radio_stations.contains(&b));
        let mut quests: Vec<String> = anchors
            .get(&p.form)
            .filter(|_| !sender)
            .map(|q| q.iter().map(|q| quest_editor(*q)).collect())
            .unwrap_or_default();
        quests.sort();
        quests.dedup();
        facts.exterior_refs.push(ExteriorRef {
            form: key(p.form),
            world: world_key,
            at: [p.position[0], p.position[1]],
            quest: is_quest,
            named_person: person,
            door,
            quests,
        });
    }
    facts.markers.sort_by(|a, b| a.form.cmp(&b.form));
    facts.exterior_refs.sort_by(|a, b| a.form.cmp(&b.form));
    // Interior cells a reference's own script names a reference in.
    let interior_of = |form: u32| -> Option<u32> {
        let cell = places.placed(form)?.cell?;
        loaded.cells.get(&cell).filter(|c| c.interior).map(|_| cell)
    };
    for p in &loaded.placed {
        let Some(script) = p
            .base
            .and_then(|b| loaded.scripts_of.get(&b))
            .and_then(|s| loaded.scripts.get(s))
        else {
            continue;
        };
        let from_cell = p
            .cell
            .filter(|c| loaded.cells.get(c).is_some_and(|c| c.interior));
        for r in &script.body.references {
            let fnv_esm::ScriptReference::Form(f) = r else {
                continue;
            };
            let Some(to) = interior_of(f.0) else {
                continue;
            };
            if Some(to) == from_cell {
                continue;
            }
            let (from_interior, from_world) = match from_cell {
                Some(c) => (Some(key(c)), None),
                None => match places.world_of(p) {
                    Some(w) => (None, facts.worlds.get(&key(w)).map(|w| w.editor_id.clone())),
                    None => continue,
                },
            };
            facts.script_links.push(ScriptLink {
                from_interior,
                from_world,
                at: [p.position[0], p.position[1]],
                to_interior: key(to),
            });
        }
    }
    facts
        .script_links
        .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    facts.script_links.dedup();
    // Clusters and their doors.
    let lock_of = |door: u32| -> (bool, bool) {
        let lock = places.placed(door).and_then(|p| p.lock);
        (lock.is_some(), lock.is_some_and(|(_, k)| k.is_some()))
    };
    let mut exits_of: BTreeMap<u32, Vec<ExitRow>> = BTreeMap::new();
    for e in &graph.exits {
        let root = graph.root_of.get(&e.cell).copied().unwrap_or(e.cell);
        let (lo, ko) = lock_of(e.outer_door);
        let (li, ki) = lock_of(e.inner_door);
        exits_of.entry(root).or_default().push(ExitRow {
            cell: key(e.cell),
            world: key(e.world),
            at: e.at,
            outer_door: key(e.outer_door),
            inner_door: key(e.inner_door),
            locked: lo || li,
            key: ko || ki,
        });
    }
    for (root, cells) in &graph.clusters {
        let anchor = graph.anchors.get(root);
        facts.clusters.push(ClusterRow {
            root: key(*root),
            cells: cells.iter().map(|c| key(*c)).collect(),
            exits: exits_of.remove(root).unwrap_or_default(),
            anchor_world: anchor.map(|a| key(a.world)),
            anchor_marker: anchor.and_then(|a| a.marker).map(key),
        });
    }
    anchor_to_shown_markers(&mut facts);
    for c in &graph.crossings {
        facts.crossings.push(CrossingRow {
            from_world: key(c.from.0),
            from: c.from.1,
            to_world: key(c.to.0),
            to: c.to.1,
        });
    }
    navmesh_pass(loaded, bytes, skip, &mut facts)?;
    Ok(facts)
}

/// Reads every navmesh of the plugin: an exterior cell's triangles (of a
/// worldspace `skip` keeps) into [`WorldFacts::navmesh`], an interior
/// cell's triangle count into its row.
fn navmesh_pass(
    loaded: &Loaded,
    bytes: &[u8],
    skip: &dyn Fn(&str) -> bool,
    facts: &mut WorldFacts,
) -> Result<(), String> {
    let plugin = Plugin::parse(bytes).map_err(|e| e.to_string())?;
    let mut walker = plugin.walk();
    let key = |id: u32| loaded.key(id).to_string();
    while let Some(event) = walker.next_event().map_err(|e| e.to_string())? {
        let Event::Record(record) = event else {
            continue;
        };
        if record.sig() != fnv_esm::sigs::NAVM {
            continue;
        }
        let Some(cell) = walker.context().cell().map(|f| f.0) else {
            continue;
        };
        let Some(row) = loaded.cells.get(&cell) else {
            continue;
        };
        let world = if row.interior {
            None
        } else {
            match row.world {
                Some(w) => {
                    let id = loaded
                        .worlds
                        .get(&w)
                        .and_then(|r| r.common.editor_id.clone())
                        .unwrap_or_default();
                    if skip(&id) {
                        continue;
                    }
                    Some(w)
                }
                None => continue,
            }
        };
        let Ok(data) = record.data() else {
            continue;
        };
        let Ok(Record::Navmesh(nav)) = data.decode() else {
            continue;
        };
        let corner = |v: i16| -> Option<[f32; 3]> {
            let v = usize::try_from(v).ok()?;
            nav.vertices
                .get(v)
                .copied()
                .filter(|p| p.iter().all(|c| c.is_finite()))
        };
        let triangles: Vec<Triangle> = nav
            .triangles
            .iter()
            .filter_map(|t| {
                Some([
                    corner(t.vertices[0])?,
                    corner(t.vertices[1])?,
                    corner(t.vertices[2])?,
                ])
            })
            .collect();
        match world {
            None => {
                if let Some(r) = facts.interiors.get_mut(&key(cell)) {
                    r.navmesh_triangles += triangles.len() as u64;
                    let corners = triangles.iter().flat_map(|t| t.iter());
                    let mut lo = [f32::MAX; 2];
                    let mut hi = [f32::MIN; 2];
                    for c in corners {
                        lo = [lo[0].min(c[0]), lo[1].min(c[1])];
                        hi = [hi[0].max(c[0]), hi[1].max(c[1])];
                    }
                    if lo[0] <= hi[0] {
                        // Several navmeshes of one cell: the union's box.
                        let (plo, phi) = match r.navmesh_centre.zip(r.navmesh_box) {
                            Some((_, b)) => (
                                [b[0].min(lo[0]), b[1].min(lo[1])],
                                [b[2].max(hi[0]), b[3].max(hi[1])],
                            ),
                            None => (lo, hi),
                        };
                        r.navmesh_box = Some([plo[0], plo[1], phi[0], phi[1]]);
                        r.navmesh_centre = Some([(plo[0] + phi[0]) * 0.5, (plo[1] + phi[1]) * 0.5]);
                    }
                }
            }
            Some(w) => {
                // Persistent-cell navmeshes do not exist; a grid cell's
                // triangles are filed by its grid position.
                let Some((x, y)) = row.grid else {
                    continue;
                };
                facts
                    .navmesh
                    .entry((key(w), x, y))
                    .or_default()
                    .extend(triangles);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An interior anchored to a marker the player never sees anchors to the
    /// shown one of its worldspace nearest a door of it; any other stays.
    #[test]
    fn an_interior_is_not_anchored_to_a_marker_the_player_never_sees() {
        let marker = |form: &str, world: &str, x: f32, never_shown: bool| MarkerRow {
            form: form.to_owned(),
            world: world.to_owned(),
            at: [x, 0.0],
            never_shown,
            ..MarkerRow::default()
        };
        let cluster = |anchor: &str| ClusterRow {
            exits: vec![ExitRow {
                world: "w".to_owned(),
                at: [100.0, 0.0],
                ..ExitRow::default()
            }],
            anchor_world: Some("w".to_owned()),
            anchor_marker: Some(anchor.to_owned()),
            ..ClusterRow::default()
        };
        let mut facts = WorldFacts {
            markers: vec![
                marker("hidden", "w", 100.0, true),
                marker("elsewhere", "v", 101.0, false),
                marker("near", "w", 300.0, false),
                marker("far", "w", 900.0, false),
            ],
            clusters: vec![cluster("hidden"), cluster("far")],
            ..WorldFacts::default()
        };
        anchor_to_shown_markers(&mut facts);
        let anchors: Vec<_> = facts
            .clusters
            .iter()
            .map(|c| c.anchor_marker.as_deref())
            .collect();
        assert_eq!(anchors, [Some("near"), Some("far")]);
    }
}
