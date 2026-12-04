//! The world inventories: creature skeletons, worldspaces, interior
//! clusters joined by teleport doors, and the engine-limit totals.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fnv_esm::sigs;

use super::analyze::{Analysis, Places, form_ref};
use super::load::{ITEM_SIGS, Loaded};
use super::model::{Anchor, Cluster, Interiors, Limits, QuestAudit, Skeleton, Worldspace};

/// How deep templates and leveled lists are followed.
const MAX_DEPTH: usize = 8;

/// Where a creature's model comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Model {
    /// Its own skeleton, or a creature template's.
    Own(String),
    /// A leveled template list: the skeletons it can give.
    Leveled(BTreeSet<String>),
}

/// A creature's skeleton, following model templates; a template that is
/// a leveled list gives the skeletons of every creature it can give.
fn model_of(loaded: &Loaded, id: u32, depth: usize) -> Model {
    let Some(creature) = loaded.creatures.get(&id) else {
        return Model::Own("(not a creature)".to_owned());
    };
    if depth >= MAX_DEPTH {
        return Model::Own("(template chain too deep)".to_owned());
    }
    let flags = creature.base.map_or(0, |b| b.template_flags);
    if flags & mir::USE_MODEL != 0
        && let Some(template) = creature.template.filter(|t| !t.is_null())
    {
        return match loaded.sigs.get(&template.0) {
            Some(s) if *s == sigs::CREA => model_of(loaded, template.0, depth + 1),
            Some(s) if *s == sigs::LVLC => {
                let mut creatures = BTreeSet::new();
                leveled_creatures(loaded, template.0, depth + 1, &mut creatures);
                let mut paths = BTreeSet::new();
                for c in creatures {
                    match model_of(loaded, c, depth + 1) {
                        Model::Own(p) => {
                            paths.insert(p);
                        }
                        Model::Leveled(more) => paths.extend(more),
                    }
                }
                if paths.is_empty() {
                    paths.insert("(leveled template with no creature)".to_owned());
                }
                Model::Leveled(paths)
            }
            _ => Model::Own("(model template not in the plugin)".to_owned()),
        };
    }
    match creature
        .common
        .model
        .as_deref()
        .filter(|m| !m.trim().is_empty())
    {
        Some(model) => Model::Own(mir::normalize_mesh_path(model)),
        None => Model::Own("(no model)".to_owned()),
    }
}

/// The creatures a leveled creature list can give.
fn leveled_creatures(loaded: &Loaded, id: u32, depth: usize, out: &mut BTreeSet<u32>) {
    if depth >= MAX_DEPTH {
        return;
    }
    let Some(list) = loaded.leveled.get(&id) else {
        return;
    };
    for entry in &list.entries {
        match loaded.sigs.get(&entry.form.0) {
            Some(s) if *s == sigs::CREA => {
                out.insert(entry.form.0);
            }
            Some(s) if *s == sigs::LVLC => leveled_creatures(loaded, entry.form.0, depth + 1, out),
            _ => {}
        }
    }
}

/// Every distinct creature skeleton.
pub fn skeletons(loaded: &Loaded, quest_characters: &[BTreeSet<u32>]) -> Vec<Skeleton> {
    let models: BTreeMap<u32, Model> = loaded
        .creatures
        .keys()
        .map(|id| (*id, model_of(loaded, *id, 0)))
        .collect();
    #[derive(Default)]
    struct Acc {
        creatures: u64,
        via_template: u64,
        placed: u64,
        via_leveled: u64,
        quests: u64,
    }
    let mut acc: BTreeMap<String, Acc> = BTreeMap::new();
    for model in models.values() {
        match model {
            Model::Own(p) => acc.entry(p.clone()).or_default().creatures += 1,
            Model::Leveled(paths) => {
                for p in paths {
                    acc.entry(p.clone()).or_default().via_template += 1;
                }
            }
        }
    }
    // The skeletons a base (a creature or a leveled creature list) can
    // stand for, and whether through a leveled list.
    let mut cache: HashMap<u32, (BTreeSet<String>, bool)> = HashMap::new();
    let mut resolve = |base: u32| -> (BTreeSet<String>, bool) {
        cache
            .entry(base)
            .or_insert_with(|| match loaded.sigs.get(&base) {
                Some(s) if *s == sigs::CREA => match models.get(&base) {
                    Some(Model::Own(p)) => ([p.clone()].into_iter().collect(), false),
                    Some(Model::Leveled(paths)) => (paths.clone(), true),
                    None => (BTreeSet::new(), false),
                },
                Some(s) if *s == sigs::LVLC => {
                    let mut creatures = BTreeSet::new();
                    leveled_creatures(loaded, base, 0, &mut creatures);
                    let mut paths = BTreeSet::new();
                    for c in creatures {
                        match models.get(&c) {
                            Some(Model::Own(p)) => {
                                paths.insert(p.clone());
                            }
                            Some(Model::Leveled(more)) => paths.extend(more.iter().cloned()),
                            None => {}
                        }
                    }
                    (paths, true)
                }
                _ => (BTreeSet::new(), false),
            })
            .clone()
    };
    for p in &loaded.placed {
        if p.sig != sigs::ACRE {
            continue;
        }
        let Some(base) = p.base else {
            continue;
        };
        let (paths, leveled) = resolve(base);
        for path in paths {
            let a = acc.entry(path).or_default();
            if leveled {
                a.via_leveled += 1;
            } else {
                a.placed += 1;
            }
        }
    }
    for characters in quest_characters {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for c in characters {
            seen.extend(resolve(*c).0);
        }
        for skeleton in seen {
            acc.entry(skeleton).or_default().quests += 1;
        }
    }
    let mut out: Vec<Skeleton> = acc
        .into_iter()
        .map(|(path, a)| Skeleton {
            folder: path
                .rsplit_once('\\')
                .map_or_else(String::new, |(f, _)| f.to_owned()),
            path,
            creatures: a.creatures,
            creatures_via_template: a.via_template,
            placed: a.placed,
            placed_via_leveled: a.via_leveled,
            quests: a.quests,
        })
        .collect();
    out.sort_by(|a, b| {
        (b.placed + b.placed_via_leveled)
            .cmp(&(a.placed + a.placed_via_leveled))
            .then(b.creatures.cmp(&a.creatures))
            .then(a.path.cmp(&b.path))
    });
    out
}

/// Where a door stands.
#[derive(Debug, Clone, Copy)]
enum Spot {
    Interior(u32),
    Exterior(u32, [f32; 2]),
}

/// Union-find over interior cells.
struct Sets {
    parent: HashMap<u32, u32>,
}

impl Sets {
    fn find(&mut self, x: u32) -> u32 {
        let mut root = x;
        while let Some(&p) = self.parent.get(&root) {
            if p == root {
                break;
            }
            root = p;
        }
        let mut node = x;
        while let Some(&p) = self.parent.get(&node) {
            if p == root {
                break;
            }
            self.parent.insert(node, root);
            node = p;
        }
        root
    }

    fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            // The smaller form id is the root, so the result is the same
            // whatever the order of the doors.
            let (low, high) = if ra < rb { (ra, rb) } else { (rb, ra) };
            self.parent.insert(high, low);
        }
    }
}

/// Worldspaces and interior clusters.
pub fn places(loaded: &Loaded, places: &Places<'_>) -> (Vec<Worldspace>, Interiors) {
    let spot = |id: u32| -> Option<Spot> {
        let p = places.placed(id)?;
        let cell = p
            .cell
            .and_then(|c| loaded.cells.get(&c).map(|row| (c, row)));
        match cell {
            Some((c, row)) if row.interior => Some(Spot::Interior(c)),
            _ => Some(Spot::Exterior(
                places.world_of(p)?,
                [p.position[0], p.position[1]],
            )),
        }
    };
    let interiors: Vec<u32> = loaded
        .cells
        .iter()
        .filter(|(_, c)| c.interior)
        .map(|(id, _)| *id)
        .collect();
    let mut sets = Sets {
        parent: interiors.iter().map(|c| (*c, *c)).collect(),
    };
    // (interior cell, worldspace, door position)
    let mut exits: Vec<(u32, u32, [f32; 2])> = Vec::new();
    let mut doors = 0u64;
    let mut unresolved = 0u64;
    for p in &loaded.placed {
        let Some(dest) = p.teleport else {
            continue;
        };
        doors += 1;
        let (Some(from), Some(to)) = (spot(p.form), spot(dest)) else {
            unresolved += 1;
            continue;
        };
        match (from, to) {
            (Spot::Interior(a), Spot::Interior(b)) => sets.union(a, b),
            (Spot::Interior(a), Spot::Exterior(w, at))
            | (Spot::Exterior(w, at), Spot::Interior(a)) => {
                exits.push((a, w, at));
            }
            (Spot::Exterior(..), Spot::Exterior(..)) => {}
        }
    }
    // Map markers by worldspace.
    let mut markers: BTreeMap<u32, Vec<(u32, [f32; 2])>> = BTreeMap::new();
    for p in &loaded.placed {
        if p.marker
            && let Some(w) = places.world_of(p)
        {
            markers
                .entry(w)
                .or_default()
                .push((p.form, [p.position[0], p.position[1]]));
        }
    }
    let nearest = |w: u32, at: [f32; 2]| -> Option<(u32, f32)> {
        markers.get(&w)?.iter().fold(None, |best, (m, pos)| {
            let d = (pos[0] - at[0]).hypot(pos[1] - at[1]);
            match best {
                Some((_, bd)) if bd <= d => best,
                _ => Some((*m, d)),
            }
        })
    };
    let mut members: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for c in &interiors {
        let root = sets.find(*c);
        members.entry(root).or_default().push(*c);
    }
    // The anchor of each cluster: the (worldspace, marker) nearest any of
    // its exterior doors; ties go to the smaller form ids.
    let mut anchor_of: BTreeMap<u32, (u32, Option<u32>, f32, u64)> = BTreeMap::new();
    let mut exits_sorted = exits.clone();
    exits_sorted.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2[0].total_cmp(&b.2[0]))
            .then(a.2[1].total_cmp(&b.2[1]))
    });
    for (cell, w, at) in exits_sorted {
        let root = sets.find(cell);
        let (marker, distance) = match nearest(w, at) {
            Some((m, d)) => (Some(m), d),
            None => (None, f32::INFINITY),
        };
        let entry = anchor_of.entry(root).or_insert((w, marker, distance, 0));
        entry.3 += 1;
        if distance < entry.2 {
            entry.0 = w;
            entry.1 = marker;
            entry.2 = distance;
        }
    }
    let mut interiors_out = Interiors {
        cells: interiors.len() as u64,
        clusters: members.len() as u64,
        teleport_doors: doors,
        unresolved_doors: unresolved,
        ..Interiors::default()
    };
    let mut anchors: BTreeMap<(Option<u32>, Option<u32>), (u64, u64)> = BTreeMap::new();
    let mut clusters_by_world: BTreeMap<u32, u64> = BTreeMap::new();
    for (root, cells) in &members {
        let anchor = anchor_of.get(root);
        if anchor.is_none() {
            interiors_out.isolated_clusters += 1;
        }
        if cells.len() == 1 {
            interiors_out.single_cell_clusters += 1;
        }
        let key = (anchor.map(|a| a.0), anchor.and_then(|a| a.1));
        let entry = anchors.entry(key).or_default();
        entry.0 += 1;
        entry.1 += cells.len() as u64;
        if let Some(a) = anchor {
            *clusters_by_world.entry(a.0).or_default() += 1;
        }
        interiors_out.list.push(Cluster {
            id: loaded.key(*root).to_string(),
            cells: cells.iter().map(|c| form_ref(loaded, *c)).collect(),
            exterior_doors: anchor.map_or(0, |a| a.3),
            worldspace: anchor.map(|a| form_ref(loaded, a.0)),
            marker: anchor.and_then(|a| a.1).map(|m| form_ref(loaded, m)),
        });
    }
    let mut anchor_list: Vec<Anchor> = anchors
        .into_iter()
        .map(|((w, m), (clusters, cells))| Anchor {
            worldspace: w.map(|w| form_ref(loaded, w)),
            marker: m.map(|m| form_ref(loaded, m)),
            clusters,
            cells,
        })
        .collect();
    anchor_list.sort_by(|a, b| {
        b.clusters
            .cmp(&a.clusters)
            .then(b.cells.cmp(&a.cells))
            .then(a.worldspace.cmp(&b.worldspace))
            .then(a.marker.cmp(&b.marker))
    });
    interiors_out.anchors = anchor_list;

    // Worldspaces: one pass over the references.
    #[derive(Default)]
    struct WorldAcc {
        used: BTreeSet<u32>,
        references: u64,
        persistent: u64,
        markers: u64,
    }
    let mut acc: BTreeMap<u32, WorldAcc> = BTreeMap::new();
    for p in &loaded.placed {
        let Some(w) = places.world_of(p) else {
            continue;
        };
        let a = acc.entry(w).or_default();
        a.references += 1;
        if p.marker {
            a.markers += 1;
        }
        let in_grid = p
            .cell
            .and_then(|c| loaded.cells.get(&c))
            .is_some_and(|c| c.grid.is_some());
        if !in_grid {
            a.persistent += 1;
        }
        if let Some(cell) = places.standing_cell(p)
            && loaded.cells.get(&cell).is_some_and(|c| c.grid.is_some())
        {
            a.used.insert(cell);
        }
    }
    let mut grids: BTreeMap<u32, Vec<(i32, i32)>> = BTreeMap::new();
    for c in loaded.cells.values() {
        if let (Some(w), Some(g)) = (c.world, c.grid) {
            grids.entry(w).or_default().push(g);
        }
    }
    let mut worlds: Vec<Worldspace> = Vec::new();
    for (id, world) in &loaded.worlds {
        let grid_cells = grids.get(id).map_or(&[][..], Vec::as_slice);
        let grid = (!grid_cells.is_empty()).then(|| {
            let xs = grid_cells.iter().map(|g| g.0);
            let ys = grid_cells.iter().map(|g| g.1);
            [
                xs.clone().min().unwrap_or(0),
                ys.clone().min().unwrap_or(0),
                xs.max().unwrap_or(0),
                ys.max().unwrap_or(0),
            ]
        });
        let a = acc.remove(id).unwrap_or_default();
        worlds.push(Worldspace {
            form: loaded.key(*id).to_string(),
            editor_id: world.common.editor_id.clone(),
            parent: world
                .parent
                .filter(|p| !p.is_null())
                .map(|p| loaded.key(p.0).to_string()),
            cells: grid_cells.len() as u64,
            cells_with_references: a.used.len() as u64,
            grid,
            references: a.references,
            persistent_references: a.persistent,
            map_markers: a.markers,
            interior_clusters: clusters_by_world.get(id).copied().unwrap_or(0),
        });
    }
    (worlds, interiors_out)
}

/// The engine-limit totals.
pub fn limits(
    loaded: &Loaded,
    analysis: &Analysis,
    quests: &[QuestAudit],
    worlds: &[Worldspace],
    interiors: &Interiors,
) -> Limits {
    let count = |sig: &str| loaded.counts.get(sig).copied().unwrap_or(0);
    let mut limits = Limits {
        exterior_cells: worlds.iter().map(|w| w.cells).sum(),
        exterior_cells_with_references: worlds.iter().map(|w| w.cells_with_references).sum(),
        interior_cells: interiors.cells,
        interior_clusters: interiors.clusters,
        ..Limits::default()
    };
    limits.maps_one_per_cell = limits.exterior_cells_with_references + limits.interior_cells;
    for script in loaded.scripts.values() {
        let kind = match script.body.header.map_or(0, |h| h.script_type) {
            1 => "quest",
            0x100 => "effect",
            _ => "object",
        };
        *limits.script_records.entry(kind.to_owned()).or_default() += 1;
    }
    limits.embedded_scripts = analysis.embedded.clone();
    let bits = u64::from(transpile::quest::BITS_PER_GLOBAL);
    let state: u64 = quests
        .iter()
        .map(|q| 2 + 2 * (q.stages.len() as u64).div_ceil(bits) + q.objectives.len() as u64)
        .sum();
    let vars: u64 = quests.iter().map(|q| q.variables.len() as u64).sum();
    let once = loaded
        .infos
        .iter()
        .filter(|(_, _, i)| {
            i.data.and_then(|d| d.flags).is_some_and(|f| {
                f & (fnv_esm::InfoData::SAY_ONCE | fnv_esm::InfoData::SAY_ONCE_A_DAY) != 0
            })
        })
        .count() as u64;
    limits.globals.insert("quest_state".to_owned(), state);
    limits.globals.insert("quest_variables".to_owned(), vars);
    limits
        .globals
        .insert("source_globals".to_owned(), loaded.globals.len() as u64);
    limits.globals.insert("say_once_flags".to_owned(), once);
    limits.globals_total = limits.globals.values().sum();
    limits.quests = quests.len() as u64;
    limits.quest_stages = quests.iter().map(|q| q.stages.len() as u64).sum();
    limits.quest_objectives = quests.iter().map(|q| q.objectives.len() as u64).sum();
    limits.dialogue_topics = count("DIAL");
    limits.dialogue_infos = loaded.infos.len() as u64;
    limits.dialogue_lines = loaded
        .infos
        .iter()
        .map(|(_, _, i)| i.responses.len() as u64)
        .sum();
    for sig in ITEM_SIGS {
        let n = count(sig);
        if n > 0 {
            limits.items.insert((*sig).to_owned(), n);
        }
    }
    limits.items_total = limits.items.values().sum();
    limits.npc_records = count("NPC_");
    limits.creature_records = count("CREA");
    limits.factions = count("FACT");
    limits.placed_references = loaded.placed.len() as u64;
    limits.placed_npcs = loaded.placed.iter().filter(|p| p.sig == sigs::ACHR).count() as u64;
    limits.placed_creatures = loaded.placed.iter().filter(|p| p.sig == sigs::ACRE).count() as u64;
    limits.terminals = count("TERM");
    limits.notes = count("NOTE");
    limits.messages = count("MESG");
    limits
}
