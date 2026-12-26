//! The world planner's load order: which masters a world build reads
//! (`config`, "Load order"), and the facts of several masters read as one
//! world.
//!
//! # Several masters as one
//!
//! Each master is read alone (`crate::audit_story::load`), its form ids as
//! it stores them: the high byte indexes its own master list. The parts are
//! then merged into one [`Loaded`] whose ids are **load-order ids**: the
//! high byte is the load index of the owning plugin (the base master is 0,
//! so its ids are unchanged). The merged `Loaded` names the load order as
//! its masters and the last plugin as itself, so `Loaded::key` gives every
//! id its `file:form` key. A later plugin's record of a form replaces the
//! earlier one's (the last override wins); a placed reference or an INFO
//! keeps the place of its first version.
//!
//! The merge rewrites the forms the world planner reads: record and
//! reference ids, a reference's base, cell, worldspace, teleport door,
//! enable parent and key; a cell's worldspace; a worldspace's parent;
//! attached scripts; the references of every script body (script records,
//! quest stages, dialogue results, terminal items); quest objectives'
//! targets and next quests; an INFO's quest, topic and links; a topic's
//! quests; package locations and targets; actor templates, races, classes,
//! voices and packages; leveled list entries and form list entries.
//! Conditions and inventories keep their ids as stored: nothing in the
//! planner reads them.
//!
//! The navmeshes of each master are read from its own bytes, in its own
//! ids, and added to the merged facts by key ([`merge_navmeshes`]).
//!
//! # Base windows
//!
//! Loading more masters never removes, merges or moves an exterior window
//! of the base master. A merged load partitions the base master's facts
//! alone first, exactly as a base-only build does, and the merged
//! partition starts from those windows ([`Partition::windows`],
//! `partition::Request::base_windows`): same windows, same centres, same
//! order, each area still named after its base marker. The other masters'
//! markers and quest content then take windows only where no base window
//! stands, by the base-only rules: a marker standing in a base marker
//! window joins it (its area's satellite), the window unmoved; a quest or
//! anchor window never moves a base window to take an anchor. The quest
//! window cap counts the base windows.
//!
//! # Stable stems
//!
//! Scenarios, saves and reports name maps by stem, so a base map's stem
//! must not depend on which DLC are loaded. A merged load also computes the
//! base master's facts alone ([`world_facts`]); the planner partitions them
//! too and [`stable_stems`] gives every map of the merged plan that the
//! base-only plan has (an interior by its cell's form key, an exterior
//! window by its worldspace, its area's first marker and its place among
//! that area's windows; each base map to one map at most) the base-only
//! stem. Every other map keeps its stem unless a
//! base-only stem or an earlier map holds it; then it takes the next free
//! one ([`crate::layer::auto_stem`]). With one master nothing changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use fnv_esm::{FormId, ScriptBody, ScriptReference};

use super::config::{Masters, WorldConfig};
use super::facts::{self, WorldFacts, interior_id};
use super::partition::Partition;
use crate::audit_story::load::{Loaded, Placed};

/// The masters a run loads, and what was left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LoadOrder {
    /// File names as the world file writes them, in load order.
    pub plugins: Vec<String>,
    /// Which set was asked for, and by what (`world file` or the
    /// environment variable).
    pub masters: Masters,
    pub decided_by: &'static str,
    /// What was left out and why, for the report.
    pub notes: Vec<String>,
}

/// The load order of a run: the world file's `plugins`, and with
/// `masters = "all"` (or `MF_MASTERS=all`) every `dlc_plugins` entry the
/// data directory holds whose own masters load before it.
///
/// # Errors
///
/// When `env` is set to something other than `base` or `all`, or a
/// plugin's header does not read.
pub fn load_order(
    config: &WorldConfig,
    data_dir: &Path,
    env: Option<&str>,
) -> Result<LoadOrder, String> {
    let (masters, decided_by) = match env.map(str::trim).filter(|e| !e.is_empty()) {
        Some(text) => (
            Masters::parse(text).map_err(|e| format!("{}: {e}", super::config::MASTERS_ENV))?,
            super::config::MASTERS_ENV,
        ),
        None => (config.masters, "the world file"),
    };
    let mut out = LoadOrder {
        plugins: config.plugins.clone(),
        masters,
        decided_by,
        notes: Vec::new(),
    };
    if masters == Masters::Base {
        return Ok(out);
    }
    for dlc in &config.dlc_plugins {
        let Some(path) = crate::source::find_file(data_dir, dlc) else {
            out.notes
                .push(format!("{dlc} is not installed: not loaded"));
            continue;
        };
        let needs = crate::source::plugin_masters(&path)?;
        let missing: Vec<&String> = needs
            .iter()
            .filter(|m| !out.plugins.iter().any(|p| p.eq_ignore_ascii_case(m)))
            .collect();
        if missing.is_empty() {
            out.plugins.push(dlc.clone());
        } else {
            let names: Vec<&str> = missing.iter().map(|m| m.as_str()).collect();
            out.notes.push(format!(
                "{dlc} needs {}, not loaded before it: not loaded",
                names.join(", ")
            ));
        }
    }
    // Installed masters the world file does not name: reported, not
    // loaded (a mod's master is not the game's).
    let mut unnamed: Vec<String> = std::fs::read_dir(data_dir)
        .map_err(|e| format!("{}: {e}", data_dir.display()))?
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| n.to_ascii_lowercase().ends_with(".esm"))
        .filter(|n| {
            !config
                .plugins
                .iter()
                .chain(&config.dlc_plugins)
                .any(|p| p.eq_ignore_ascii_case(n))
        })
        .collect();
    unnamed.sort_by_key(|n| n.to_ascii_lowercase());
    for name in unnamed {
        out.notes.push(format!(
            "{name} is installed but not in dlc_plugins: not loaded"
        ));
    }
    Ok(out)
}

/// One master's share of a merged load.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginCounts {
    /// The file name, lowercase.
    pub plugin: String,
    /// Records read.
    pub records: u64,
    /// Of those, forms an earlier plugin owns (overrides).
    pub overrides: u64,
    /// Records that did not decode.
    pub bad: u64,
}

/// The high byte of an id stored in `part` mapped to a load index: its
/// masters' load indexes, then its own, for every other byte too (the
/// engine reads an id past the master list as the plugin's own).
fn high_byte_map(part: &Loaded, own: usize, names: &[String]) -> Result<Vec<u32>, String> {
    let own32 = u32::try_from(own).map_err(|_| "more than 255 masters".to_owned())?;
    let mut map = vec![own32; 256];
    for (high, master) in part.masters.iter().enumerate().take(255) {
        let Some(at) = names.iter().position(|n| n == master) else {
            return Err(format!(
                "{} names the master {master}, which is not loaded",
                part.plugin
            ));
        };
        if at >= own {
            return Err(format!(
                "{} names the master {master}, which loads after it",
                part.plugin
            ));
        }
        map[high] = at as u32;
    }
    Ok(map)
}

/// Rewrites stored ids into load-order ids.
struct Remap {
    map: Vec<u32>,
}

impl Remap {
    fn id(&self, id: u32) -> u32 {
        if id == 0 {
            return 0;
        }
        let high = (id >> 24) as usize;
        (self.map[high] << 24) | (id & 0x00FF_FFFF)
    }

    fn form(&self, f: FormId) -> FormId {
        FormId(self.id(f.0))
    }

    fn opt(&self, f: Option<FormId>) -> Option<FormId> {
        f.map(|f| self.form(f))
    }

    fn list(&self, list: &mut [FormId]) {
        for f in list {
            *f = self.form(*f);
        }
    }

    fn body(&self, body: &mut ScriptBody) {
        for r in &mut body.references {
            if let ScriptReference::Form(f) = r {
                *f = self.form(*f);
            }
        }
    }

    fn common(&self, common: &mut fnv_esm::Common) {
        common.script = self.opt(common.script);
    }

    fn placed(&self, p: &mut Placed) {
        p.form = self.id(p.form);
        p.base = p.base.map(|b| self.id(b));
        p.cell = p.cell.map(|c| self.id(c));
        p.world = p.world.map(|w| self.id(w));
        p.teleport = p.teleport.map(|t| self.id(t));
        p.enable_parent = p.enable_parent.map(|e| self.id(e));
        p.lock = p.lock.map(|(level, key)| (level, key.map(|k| self.id(k))));
    }
}

/// Merges `part` (load index `own`) into `merged`, its ids rewritten.
fn absorb(
    merged: &mut Loaded,
    mut part: Loaded,
    own: usize,
    names: &[String],
) -> Result<PluginCounts, String> {
    let map = high_byte_map(&part, own, names)?;
    let r = Remap { map };
    let own_high = part.masters.len().min(255);
    let mut counts = PluginCounts {
        plugin: part.plugin.clone(),
        records: part.counts.values().sum(),
        overrides: part
            .sigs
            .keys()
            .filter(|id| ((**id >> 24) as usize) < own_high)
            .count() as u64,
        bad: part.bad.len() as u64,
    };
    if own == 0 {
        // The base master's ids are load-order ids already.
        counts.overrides = 0;
    }
    for (sig, n) in std::mem::take(&mut part.counts) {
        *merged.counts.entry(sig).or_default() += n;
    }
    for (id, sig) in part.sigs.drain() {
        merged.sigs.insert(r.id(id), sig);
    }
    for (id, e) in part.editor_ids.drain() {
        merged.editor_ids.insert(r.id(id), e);
    }
    for id in std::mem::take(&mut part.radio_stations) {
        merged.radio_stations.insert(r.id(id));
    }
    for (id, s) in part.scripts_of.drain() {
        merged.scripts_of.insert(r.id(id), r.id(s));
    }
    for (id, mut q) in std::mem::take(&mut part.quests) {
        r.common(&mut q.common);
        for stage in &mut q.stages {
            for entry in &mut stage.entries {
                r.body(&mut entry.script);
                entry.next_quest = r.opt(entry.next_quest);
            }
        }
        for objective in &mut q.objectives {
            for target in &mut objective.targets {
                target.target = r.form(target.target);
            }
        }
        merged.quests.insert(r.id(id), q);
    }
    for (id, mut s) in std::mem::take(&mut part.scripts) {
        r.body(&mut s.body);
        merged.scripts.insert(r.id(id), s);
    }
    for (id, mut t) in std::mem::take(&mut part.topics) {
        r.list(&mut t.quests);
        r.list(&mut t.removed_quests);
        merged.topics.insert(r.id(id), t);
    }
    let mut info_at: HashMap<u32, usize> = merged
        .infos
        .iter()
        .enumerate()
        .map(|(i, (id, _, _))| (*id, i))
        .collect();
    for (id, topic, mut info) in std::mem::take(&mut part.infos) {
        let id = r.id(id);
        info.quest = r.opt(info.quest);
        info.topic = r.opt(info.topic);
        info.previous_info = r.opt(info.previous_info);
        info.speaker = r.opt(info.speaker);
        r.list(&mut info.add_topics);
        r.list(&mut info.choices);
        r.list(&mut info.link_from);
        r.list(&mut info.follow_up);
        r.body(&mut info.result_begin);
        r.body(&mut info.result_end);
        let row = (id, topic.map(|t| r.id(t)), info);
        match info_at.get(&id) {
            Some(&i) => merged.infos[i] = row,
            None => {
                info_at.insert(id, merged.infos.len());
                merged.infos.push(row);
            }
        }
    }
    for (id, mut t) in std::mem::take(&mut part.terminals) {
        r.common(&mut t.common);
        for item in &mut t.items {
            r.body(&mut item.script);
            item.display_note = r.opt(item.display_note);
            item.sub_terminal = r.opt(item.sub_terminal);
        }
        t.password_note = r.opt(t.password_note);
        merged.terminals.insert(r.id(id), t);
    }
    for (id, n) in std::mem::take(&mut part.notes) {
        merged.notes.insert(r.id(id), n);
    }
    for (id, m) in std::mem::take(&mut part.messages) {
        merged.messages.insert(r.id(id), m);
    }
    for (id, g) in std::mem::take(&mut part.globals) {
        merged.globals.insert(r.id(id), g);
    }
    for (id, f) in std::mem::take(&mut part.factions) {
        merged.factions.insert(r.id(id), f);
    }
    for (id, mut n) in std::mem::take(&mut part.npcs) {
        r.common(&mut n.common);
        n.template = r.opt(n.template);
        n.race = r.opt(n.race);
        n.class = r.opt(n.class);
        n.voice = r.opt(n.voice);
        r.list(&mut n.packages);
        merged.npcs.insert(r.id(id), n);
    }
    for (id, mut c) in std::mem::take(&mut part.creatures) {
        r.common(&mut c.common);
        c.template = r.opt(c.template);
        c.voice = r.opt(c.voice);
        r.list(&mut c.packages);
        merged.creatures.insert(r.id(id), c);
    }
    for (id, mut l) in std::mem::take(&mut part.leveled) {
        for entry in &mut l.entries {
            entry.form = r.form(entry.form);
        }
        l.global = r.opt(l.global);
        merged.leveled.insert(r.id(id), l);
    }
    for (id, mut l) in std::mem::take(&mut part.form_lists) {
        r.list(&mut l.forms);
        merged.form_lists.insert(r.id(id), l);
    }
    for (id, mut p) in std::mem::take(&mut part.packages) {
        for location in [&mut p.location, &mut p.location2].into_iter().flatten() {
            if location.form().is_some() {
                location.value = r.id(location.value);
            }
        }
        for target in [&mut p.target, &mut p.target2].into_iter().flatten() {
            if target.form().is_some() {
                target.value = r.id(target.value);
            }
        }
        merged.packages.insert(r.id(id), p);
    }
    for (id, mut c) in std::mem::take(&mut part.cells) {
        c.world = c.world.map(|w| r.id(w));
        merged.cells.insert(r.id(id), c);
    }
    for (id, mut w) in std::mem::take(&mut part.worlds) {
        r.common(&mut w.common);
        w.parent = r.opt(w.parent);
        merged.worlds.insert(r.id(id), w);
    }
    let mut placed_at: HashMap<u32, usize> = merged
        .placed
        .iter()
        .enumerate()
        .map(|(i, p)| (p.form, i))
        .collect();
    for mut p in std::mem::take(&mut part.placed) {
        r.placed(&mut p);
        match placed_at.get(&p.form) {
            Some(&i) => merged.placed[i] = p,
            None => {
                placed_at.insert(p.form, merged.placed.len());
                merged.placed.push(p);
            }
        }
    }
    let plugin = part.plugin.clone();
    merged.bad.extend(
        std::mem::take(&mut part.bad)
            .into_iter()
            .map(|(sig, offset, error)| (sig, offset, format!("{plugin}: {error}"))),
    );
    Ok(counts)
}

/// Adds the navmeshes of one master's own facts to the merged facts: an
/// exterior cell's triangles by worldspace key and grid, an interior's
/// triangle count and box by cell key.
pub fn merge_navmeshes(facts: &mut WorldFacts, part: WorldFacts) {
    for (key, triangles) in part.navmesh {
        facts.navmesh.entry(key).or_default().extend(triangles);
    }
    for (key, row) in part.interiors {
        if row.navmesh_triangles == 0 {
            continue;
        }
        let Some(into) = facts.interiors.get_mut(&key) else {
            continue;
        };
        into.navmesh_triangles += row.navmesh_triangles;
        if let Some(b) = row.navmesh_box {
            let merged = match into.navmesh_box {
                Some(a) => [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ],
                None => b,
            };
            into.navmesh_box = Some(merged);
            into.navmesh_centre =
                Some([(merged[0] + merged[2]) * 0.5, (merged[1] + merged[3]) * 0.5]);
        }
    }
}

/// An interior with no editor id is named after the plugin that owns its
/// form (`cell_<plugin>_<local id>`, as `mir` names it), not after the
/// merged load's last plugin.
fn fix_unnamed_interiors(facts: &mut WorldFacts) {
    for (key, row) in &mut facts.interiors {
        if row
            .editor_id
            .as_deref()
            .is_some_and(|e| !e.trim().is_empty())
        {
            continue;
        }
        if let Some((plugin, local)) = key.rsplit_once(':')
            && let Ok(local) = u32::from_str_radix(local, 16)
        {
            row.id = interior_id(None, plugin, local);
        }
    }
}

/// The world facts of a load order of several masters (module notes):
/// each master read alone, merged into load-order ids, the facts computed
/// once over the merge, and each later master's navmeshes added. Also
/// the records each master gave.
///
/// # Errors
///
/// When a master is missing or does not read, or names a master that is
/// not loaded before it.
pub fn world_facts(
    data_dir: &Path,
    plugins: &[String],
    game: &str,
    jobs: usize,
    skip: &dyn Fn(&str) -> bool,
) -> Result<MergedFacts, String> {
    let mut base_bytes: Vec<u8> = Vec::new();
    let mut base: Option<WorldFacts> = None;
    let mut parts: Vec<WorldFacts> = Vec::new();
    let (merged, counts) = merge_masters(data_dir, plugins, jobs, &mut |own, part, bytes| {
        if own == 0 {
            // The base master alone, for stable stems (module notes).
            base = Some(facts::from_loaded(part, &bytes, game, skip)?);
            base_bytes = bytes;
        } else {
            // Its navmeshes, keyed by form key: its own ids are read by
            // its own walk only.
            parts.push(facts::from_loaded(part, &bytes, game, skip)?);
        }
        Ok(())
    })?;
    let mut out = facts::from_loaded(&merged, &base_bytes, game, skip)?;
    drop(merged);
    for part in parts {
        merge_navmeshes(&mut out, part);
    }
    fix_unnamed_interiors(&mut out);
    out.plugin = plugins[0].to_ascii_lowercase();
    Ok(MergedFacts {
        facts: out,
        counts,
        base: base.ok_or_else(|| "no plugin to load".to_owned())?,
    })
}

/// What [`world_facts`] read.
pub struct MergedFacts {
    /// The facts of the whole load order.
    pub facts: WorldFacts,
    /// The records each master gave.
    pub counts: Vec<PluginCounts>,
    /// The facts of the base master alone.
    pub base: WorldFacts,
}

/// Each map's identity across two plans of one world (module notes): an
/// interior by its cell, an exterior window by its area's first marker (or
/// name) and its place among that area's windows, anything else by stem.
fn map_keys(p: &Partition) -> Vec<String> {
    let mut seen: BTreeMap<usize, usize> = BTreeMap::new();
    p.maps
        .iter()
        .map(|m| {
            if let Some(form) = &m.interior_form {
                return format!("i:{form}");
            }
            match (
                m.is_exterior(),
                m.area.and_then(|a| Some((a, p.areas.get(a)?))),
            ) {
                (true, Some((a, area))) => {
                    let n = seen.entry(a).or_default();
                    let key = area.markers.first().unwrap_or(&area.name);
                    let world = m.worldspace.as_deref().unwrap_or("");
                    let out = format!("x:{world}:{key}:{n}");
                    *n += 1;
                    out
                }
                _ => format!("s:{}", m.stem),
            }
        })
        .collect()
}

/// Gives the maps of `full` that `base` (the base master's plan) has their
/// base-only stems, and moves every other map off a base-only stem (module
/// notes). Returns how many maps matched and how many were renamed.
pub fn stable_stems(full: &mut Partition, base: &Partition) -> (usize, usize) {
    let mut base_stems: BTreeMap<String, String> = map_keys(base)
        .into_iter()
        .zip(base.maps.iter().map(|m| m.stem.clone()))
        .collect();
    let reserved: BTreeSet<String> = base_stems.values().cloned().collect();
    let keys = map_keys(full);
    // Each base map gives its stem to one map at most.
    let mut new: Vec<Option<String>> = keys.iter().map(|k| base_stems.remove(k)).collect();
    let matched = new.iter().flatten().count();
    let mut taken: BTreeSet<String> = new.iter().flatten().cloned().collect();
    for (m, slot) in full.maps.iter().zip(new.iter_mut()) {
        if slot.is_some() {
            continue;
        }
        let stem = if reserved.contains(&m.stem) || taken.contains(&m.stem) {
            let all: BTreeSet<String> = taken
                .iter()
                .cloned()
                .chain(reserved.iter().cloned())
                .collect();
            crate::layer::auto_stem(&m.stem, "", &all)
        } else {
            m.stem.clone()
        };
        taken.insert(stem.clone());
        *slot = Some(stem);
    }
    let rename: BTreeMap<String, String> = full
        .maps
        .iter()
        .zip(new)
        .filter_map(|(m, n)| Some((m.stem.clone(), n?)))
        .filter(|(old, new)| old != new)
        .collect();
    if rename.is_empty() {
        return (matched, 0);
    }
    let to = |s: &mut String| {
        if let Some(n) = rename.get(s.as_str()) {
            *s = n.clone();
        }
    };
    for m in &mut full.maps {
        to(&mut m.stem);
    }
    for a in &mut full.areas {
        a.maps.iter_mut().for_each(to);
        a.entrances.iter_mut().for_each(to);
        for (stem, _) in &mut a.no_entrance {
            to(stem);
        }
    }
    to(&mut full.start);
    (matched, rename.len())
}

/// Each master of `plugins` read alone and merged into load-order ids
/// (module notes): the base master's ids unchanged, each later master's
/// through its own master list, the last override winning. The merge's
/// `plugin` is the last master and its `masters` the ones before, so
/// [`Loaded::key`] names the owning file of every id. Also the records
/// each master gave.
///
/// # Errors
///
/// As [`world_facts`].
pub fn load_merged(
    data_dir: &Path,
    plugins: &[String],
    jobs: usize,
) -> Result<(Loaded, Vec<PluginCounts>), String> {
    merge_masters(data_dir, plugins, jobs, &mut |_, _, _| Ok(()))
}

/// What [`merge_masters`] shows each master: its load index, its own
/// `Loaded` and its bytes.
type EachMaster<'a> = dyn FnMut(usize, &Loaded, Vec<u8>) -> Result<(), String> + 'a;

/// [`load_merged`], with `each` shown every master as read, before it is
/// merged.
fn merge_masters(
    data_dir: &Path,
    plugins: &[String],
    jobs: usize,
    each: &mut EachMaster<'_>,
) -> Result<(Loaded, Vec<PluginCounts>), String> {
    let names: Vec<String> = plugins.iter().map(|p| p.to_ascii_lowercase()).collect();
    let Some((last, before)) = names.split_last() else {
        return Err("no plugin to load".to_owned());
    };
    let mut merged = Loaded {
        plugin: last.clone(),
        masters: before.to_vec(),
        ..Loaded::default()
    };
    let mut counts = Vec::new();
    for (own, name) in plugins.iter().enumerate() {
        let path = crate::source::find_file(data_dir, name)
            .ok_or_else(|| format!("no {name} in the data directory"))?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let part = crate::audit_story::load::load(&bytes, name, jobs)?;
        each(own, &part, bytes)?;
        counts.push(absorb(&mut merged, part, own, &names)?);
    }
    Ok((merged, counts))
}

/// The plugin list a world build extracted: the `plugins` of the first map
/// of its `world.layer.toml` (every map of a world carries the same list).
/// `None` when the file is missing or names none.
pub fn layer_plugins(world_out: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(world_out.join("world.layer.toml")).ok()?;
    let value: toml::Value = toml::from_str(&text).ok()?;
    let plugins: Vec<String> = value
        .get("maps")?
        .as_array()?
        .first()?
        .get("plugins")?
        .as_array()?
        .iter()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    (!plugins.is_empty()).then_some(plugins)
}

/// The report's lines for a merged load: each master's records and
/// overrides.
pub fn count_lines(counts: &[PluginCounts]) -> Vec<String> {
    counts
        .iter()
        .enumerate()
        .map(|(i, c)| {
            format!(
                "load order {i}: {} ({} records, {} overrides of earlier masters, {} that did not decode)",
                c.plugin, c.records, c.overrides, c.bad
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::config::Kind;

    fn config(masters: Masters, dlc: &[&str]) -> WorldConfig {
        WorldConfig {
            name: "w".to_owned(),
            game: "fnv".to_owned(),
            plugins: vec![mir::fixture::PLUGIN.to_owned()],
            dlc_plugins: dlc.iter().map(|d| (*d).to_owned()).collect(),
            masters,
            main_worldspace: mir::fixture::WORLDSPACE.to_owned(),
            ..WorldConfig::default()
        }
    }

    #[test]
    fn the_load_order_takes_the_installed_dlc_in_the_listed_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        let town = mir::fixture::mini_town(dir.path());
        mir::fixture::town_add_ons(&town);
        // A DLC whose master is not loaded.
        let mut orphan = fnv_esm::fixture::PluginBuilder::new();
        orphan.master_file(true).master("Elsewhere.esm");
        std::fs::write(town.data_dir.join("Orphan.esm"), orphan.build()).expect("write");
        let dlc = [
            mir::fixture::DLC_B,
            "Absent.esm",
            "orphan.esm",
            mir::fixture::DLC_A,
        ];

        let base = load_order(&config(Masters::Base, &dlc), &town.data_dir, None).expect("base");
        assert_eq!(base.plugins, [mir::fixture::PLUGIN]);
        assert!(base.notes.is_empty());

        let all = load_order(&config(Masters::Base, &dlc), &town.data_dir, Some("all"))
            .expect("all by the environment");
        assert_eq!(
            all.plugins,
            [
                mir::fixture::PLUGIN,
                mir::fixture::DLC_B,
                mir::fixture::DLC_A
            ]
        );
        assert_eq!(all.decided_by, crate::world::config::MASTERS_ENV);
        assert_eq!(all.notes.len(), 2, "{:?}", all.notes);
        assert!(all.notes[0].contains("Absent.esm is not installed"));
        assert!(all.notes[1].contains("needs Elsewhere.esm"));

        // The world file's own setting, and an installed master it does
        // not name.
        let listed = load_order(
            &config(Masters::All, &[mir::fixture::DLC_A]),
            &town.data_dir,
            None,
        )
        .expect("all by the world file");
        assert_eq!(listed.plugins, [mir::fixture::PLUGIN, mir::fixture::DLC_A]);
        assert_eq!(listed.decided_by, "the world file");
        assert_eq!(
            listed.notes,
            [
                "Orphan.esm is installed but not in dlc_plugins: not loaded",
                "TownAddOnB.esm is installed but not in dlc_plugins: not loaded",
            ]
        );
        // The environment can also turn it off; a bad value is an error.
        let off = load_order(&config(Masters::All, &dlc), &town.data_dir, Some("BASE"))
            .expect("base by the environment");
        assert_eq!(off.plugins, [mir::fixture::PLUGIN]);
        assert!(load_order(&config(Masters::All, &dlc), &town.data_dir, Some("most")).is_err());
    }

    #[test]
    fn three_masters_merge_into_one_world() {
        let dir = tempfile::tempdir().expect("temp dir");
        let town = mir::fixture::mini_town(dir.path());
        let dlc = mir::fixture::town_add_ons(&town);
        let no_skip = |_: &str| false;
        let MergedFacts {
            facts,
            counts,
            base,
        } = world_facts(&town.data_dir, &dlc.plugins, "fnv", 2, &no_skip).expect("merged");
        let (alone, _) = {
            let path = town.data_dir.join(mir::fixture::PLUGIN);
            let bytes = std::fs::read(path).expect("read");
            let loaded =
                crate::audit_story::load::load(&bytes, mir::fixture::PLUGIN, 1).expect("load");
            (
                facts::from_loaded(&loaded, &bytes, "fnv", &no_skip).expect("facts"),
                (),
            )
        };
        // The base master's own facts are those of a base-only load.
        assert_eq!(base, alone);

        // Each master's share: B overrides the tin can, the worldspace and
        // the cell it files its reference in.
        let shares: Vec<(&str, u64, u64)> = counts
            .iter()
            .map(|c| (c.plugin.as_str(), c.records, c.overrides))
            .collect();
        assert_eq!(shares[1], ("townaddona.esm", 6, 0));
        assert_eq!(shares[2], ("townaddonb.esm", 8, 3));
        assert_eq!(shares[0].0, "minitown.esm");
        assert_eq!(count_lines(&counts).len(), 3);
        assert_eq!(facts.plugin, "minitown.esm");

        // A's interior is a cell of the world, with its three references,
        // keyed and named by its own file.
        let vault = facts
            .interiors
            .get(&dlc.vault_a.to_string())
            .expect("A's vault");
        assert_eq!(vault.id, "addonavault");
        assert_eq!(vault.references, 3);
        // B's reference stands in the town's worldspace, its own key; the
        // town's references are all there too.
        let world = FormKey::new(mir::fixture::PLUGIN, 0x800).to_string();
        let coin = facts
            .exterior_refs
            .iter()
            .find(|r| r.form == dlc.coin_b_ref.to_string())
            .expect("B's coin");
        assert_eq!(coin.world, world);
        for r in &alone.exterior_refs {
            assert!(
                facts.exterior_refs.iter().any(|m| m.form == r.form),
                "{} lost in the merge",
                r.form
            );
        }
        assert_eq!(facts.exterior_refs.len(), alone.exterior_refs.len() + 1);
        // The town's navmesh is kept; the worldspace is the town's.
        assert_eq!(facts.navmesh, alone.navmesh);
        assert_eq!(facts.worlds.keys().collect::<Vec<_>>(), [&world]);
        // Clusters: the town's house, joined as before; A's vault has no
        // door and is a cluster of its own.
        assert_eq!(facts.clusters.len(), alone.clusters.len() + 1);
    }

    use mir::FormKey;

    #[test]
    fn a_merged_load_keys_every_form_by_its_own_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let town = mir::fixture::mini_town(dir.path());
        let dlc = mir::fixture::town_add_ons(&town);
        let (merged, counts) = load_merged(&town.data_dir, &dlc.plugins, 2).expect("merged");
        let k = |m: &FormKey| transpile::ir::FormKey::from(m);
        assert_eq!(counts.len(), 3);
        for key in [&dlc.coin_a, &dlc.coin_b, &dlc.tin_can, &dlc.coin_b_ref] {
            let id = merged.id_of(&k(key)).expect("an id of the load order");
            assert_eq!(merged.key(id), k(key));
            assert!(merged.sigs.contains_key(&id), "{key} not merged");
        }
        // B's reference stands in the town's worldspace.
        let world = merged
            .id_of(&k(&FormKey::new(mir::fixture::PLUGIN, 0x800)))
            .expect("world");
        let coin_ref = merged.id_of(&k(&dlc.coin_b_ref)).expect("ref");
        assert!(
            merged
                .placed
                .iter()
                .any(|p| p.form == coin_ref && p.world == Some(world))
        );
        // The encounter sampler reads the merge and names the base master.
        let plan = super::super::encounters::sample_world_encounters(
            &merged,
            mir::fixture::WORLDSPACE,
            &super::super::encounters::EncounterGridOptions::default(),
        )
        .expect("sample");
        assert_eq!(plan.plugin, "minitown.esm");
    }

    #[test]
    fn a_world_builds_plugin_list_is_its_first_maps() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(layer_plugins(dir.path()), None);
        std::fs::write(
            dir.path().join("world.layer.toml"),
            "name = \"w\"\n\n[[maps]]\nmap = \"a\"\nplugins = [\"Base.esm\", \"AddOn.esm\"]\n\n[[maps]]\nmap = \"b\"\nplugins = [\"Base.esm\", \"AddOn.esm\"]\n",
        )
        .expect("write");
        assert_eq!(
            layer_plugins(dir.path()),
            Some(vec!["Base.esm".to_owned(), "AddOn.esm".to_owned()])
        );
    }

    fn planned(
        stem: &str,
        area: usize,
        interior: Option<&str>,
    ) -> super::super::partition::PlannedMap {
        super::super::partition::PlannedMap {
            stem: stem.to_owned(),
            area: Some(area),
            worldspace: interior.is_none().then(|| "DCworld09".to_owned()),
            centre: None,
            cells: None,
            window_side: None,
            interior_form: interior.map(str::to_owned),
            interior_id: None,
            interior_editor_id: None,
            entry: None,
            cluster: None,
            label: "Museum".to_owned(),
            table: None,
            flat: false,
            interior_centre: None,
        }
    }

    fn plan(maps: Vec<super::super::partition::PlannedMap>) -> Partition {
        let stems: Vec<String> = maps.iter().map(|m| m.stem.clone()).collect();
        Partition {
            game: "fo3".to_owned(),
            main_worldspace: "Wasteland".to_owned(),
            name: "w".to_owned(),
            areas: vec![super::super::partition::Area {
                name: "Museum".to_owned(),
                markers: vec!["base.esm:000100".to_owned()],
                editor_id: "MuseumMarker".to_owned(),
                worldspace: "DCworld09".to_owned(),
                kind: Kind::Open,
                kind_from: String::new(),
                measure: None,
                entrances: stems
                    .iter()
                    .zip(&maps)
                    .filter(|(_, m)| m.is_exterior())
                    .map(|(s, _)| s.clone())
                    .collect(),
                maps: stems.clone(),
                no_entrance: Vec::new(),
                world_xy: None,
                map_xy: [0, 0],
                moved_px: 0.0,
                start_known: false,
                override_of: None,
                satellite_of: None,
                entrance_marker: None,
            }],
            start: stems[0].clone(),
            maps,
            left_out: Default::default(),
            stub_estimate: 0,
            limits: super::super::partition::Limits {
                first_map: 152,
                base_areas: BTreeSet::new(),
                window_side: 8192.0,
            },
            notes: Vec::new(),
            filter: Vec::new(),
            marker_areas: BTreeMap::new(),
            discovery_radius: 0.0,
            windows: Vec::new(),
        }
    }

    #[test]
    fn a_further_map_joins_its_first_ones_area_and_name() {
        let mut p = plan(vec![
            planned("museumam", 0, None),
            planned("museum02", 0, Some("base.esm:000a03")),
            planned("museum03", 0, Some("base.esm:000a01")),
        ]);
        p.maps[1].label = "Upper Hall".to_owned();
        let two = [("museum02", "muse02u2"), ("museum02", "muse02u3")];
        let two = two.map(|(a, b)| (a.to_owned(), b.to_owned()));
        super::super::add_further(&mut p, &two);
        assert_eq!(
            p.areas[0].maps,
            ["museumam", "museum02", "muse02u2", "muse02u3", "museum03"]
        );
        assert_eq!(p.areas[0].entrances, ["museumam"]);
        let stems: Vec<&str> = p.maps[3..].iter().map(|m| m.stem.as_str()).collect();
        assert_eq!(stems, ["muse02u2", "muse02u3"]);
        assert!(
            p.maps[3..]
                .iter()
                .all(|m| m.label == "Upper Hall" && m.area == Some(0))
        );
    }

    /// The case of a DLC whose quest windows join a base area and take the
    /// next stems before the base interiors are named.
    #[test]
    fn a_base_map_keeps_its_base_only_stem_when_dlc_load() {
        let base = plan(vec![
            planned("museumam", 0, None),
            planned("museum02", 0, Some("base.esm:000a03")),
            planned("museum03", 0, Some("base.esm:000a01")),
        ]);
        // The merged plan as the partitioner names it: two DLC windows
        // first, so every base interior's stem moved by one.
        let mut full = plan(vec![
            planned("museumam", 0, None),
            planned("museumof", 0, None),
            planned("museum02", 0, None),
            planned("museum03", 0, Some("base.esm:000a03")),
            planned("museum04", 0, Some("base.esm:000a01")),
            planned("dlc03gho", 0, Some("dlc.esm:000b01")),
        ]);
        assert_eq!(stable_stems(&mut full, &base), (3, 3));
        let stems: Vec<&str> = full.maps.iter().map(|m| m.stem.as_str()).collect();
        assert_eq!(
            stems,
            [
                "museumam", "museumof", "museum04", "museum02", "museum03", "dlc03gho"
            ]
        );
        // Every base map has its base-only stem; no stem is used twice.
        let keys: BTreeMap<String, String> = map_keys(&full)
            .into_iter()
            .zip(stems.iter().map(|s| (*s).to_owned()))
            .collect();
        for (key, m) in map_keys(&base).into_iter().zip(&base.maps) {
            assert_eq!(keys.get(&key), Some(&m.stem), "{key}");
        }
        assert_eq!(stems.iter().collect::<BTreeSet<_>>().len(), stems.len());
        // The area's lists and the start follow.
        assert_eq!(full.areas[0].maps, stems);
        assert_eq!(
            full.areas[0].entrances,
            ["museumam", "museumof", "museum04"]
        );
        assert_eq!(full.start, "museumam");
        // A plan with nothing new is left alone.
        let mut same = base.clone();
        assert_eq!(stable_stems(&mut same, &base), (3, 0));
        assert_eq!(same, base);
    }

    /// Two areas with one marker, in two worldspaces (a DLC's copy of a
    /// base worldspace): only the window of the base's worldspace takes
    /// the base stem, and no stem is given twice.
    #[test]
    fn a_dlc_copy_of_a_worldspace_does_not_take_the_base_stem() {
        let mut base = plan(vec![planned("thecitad", 0, None)]);
        base.maps[0].worldspace = Some("CitadelWorld".to_owned());
        let mut full = plan(vec![
            planned("thecitad", 0, None),
            planned("thecit02", 1, None),
        ]);
        full.maps[0].worldspace = Some("DLC03CitadelWorld".to_owned());
        full.maps[1].worldspace = Some("CitadelWorld".to_owned());
        let mut second = full.areas[0].clone();
        second.maps = vec!["thecit02".to_owned()];
        second.entrances = vec!["thecit02".to_owned()];
        full.areas[0].maps = vec!["thecitad".to_owned()];
        full.areas[0].entrances = vec!["thecitad".to_owned()];
        full.areas.push(second);
        assert_eq!(stable_stems(&mut full, &base), (1, 2));
        let stems: Vec<&str> = full.maps.iter().map(|m| m.stem.as_str()).collect();
        assert_eq!(stems, ["thecit02", "thecitad"]);
        assert_eq!(full.areas[1].entrances, ["thecitad"]);
    }

    /// The facts of one worldspace with base markers at `x = 0` and
    /// `x = 10000`, and two markers of an add-on: one between them, its
    /// quest content beside it (so it is placed first without the base
    /// rule), and one named marker standing in the first base window.
    fn crowded() -> (WorldFacts, WorldFacts) {
        let world = "base.esm:000800";
        let marker = |form: &str, name: Option<&str>, at: [f32; 2]| facts::MarkerRow {
            form: form.to_owned(),
            editor_id: Some(format!("M{}", &form[form.len() - 3..])),
            name: name.map(str::to_owned),
            world: world.to_owned(),
            at,
            never_shown: false,
        };
        let reference = |form: &str, at: [f32; 2], quest: bool| facts::ExteriorRef {
            form: form.to_owned(),
            world: world.to_owned(),
            at,
            quest,
            ..Default::default()
        };
        let mut base = WorldFacts {
            game: "fo3".to_owned(),
            plugin: "base.esm".to_owned(),
            ..Default::default()
        };
        base.worlds.insert(
            world.to_owned(),
            facts::WorldRow {
                form: world.to_owned(),
                editor_id: "Wasteland".to_owned(),
                ..Default::default()
            },
        );
        base.markers = vec![
            marker("base.esm:000100", None, [0.0, 0.0]),
            marker("base.esm:000101", None, [10_000.0, 0.0]),
        ];
        base.exterior_refs = vec![
            reference("base.esm:000200", [0.0, 100.0], false),
            reference("base.esm:000201", [10_000.0, 100.0], false),
        ];
        let mut full = base.clone();
        full.markers
            .push(marker("dlc.esm:000100", Some("Between"), [5_000.0, 0.0]));
        full.markers
            .push(marker("dlc.esm:000101", Some("Inside"), [500.0, 300.0]));
        full.exterior_refs
            .push(reference("dlc.esm:000200", [5_000.0, 200.0], true));
        (base, full)
    }

    #[test]
    fn a_dlc_marker_between_base_markers_keeps_both_base_windows() {
        let (base_facts, full_facts) = crowded();
        let config = WorldConfig::from_toml(
            "name = \"w\"\ngame = \"fo3\"\nplugins = [\"base.esm\"]\nmain_worldspace = \"Wasteland\"\n",
        )
        .expect("config");
        let limits = super::super::partition::Limits {
            first_map: 152,
            base_areas: BTreeSet::new(),
            window_side: 8192.0,
        };
        let layers = BTreeMap::new();
        let request = super::super::partition::Request {
            facts: &base_facts,
            config: &config,
            limits: &limits,
            override_layers: &layers,
            filter: &[],
            base_windows: None,
        };
        let base = super::super::partition::partition(&request).expect("base plan");
        let exteriors = |p: &Partition| -> Vec<(String, [f32; 2], String)> {
            p.maps
                .iter()
                .filter(|m| m.is_exterior())
                .map(|m| {
                    let area = &p.areas[m.area.expect("area")];
                    (
                        m.stem.clone(),
                        m.centre.expect("centre"),
                        area.markers[0].clone(),
                    )
                })
                .collect()
        };
        let base_exteriors = exteriors(&base);
        assert_eq!(base_exteriors.len(), 2, "{base_exteriors:?}");

        // Without the base windows the add-on's marker takes the middle
        // and the base windows move: what the rule forbids.
        let unruled = super::super::partition::partition(&super::super::partition::Request {
            facts: &full_facts,
            ..request
        })
        .expect("merged plan");
        let unruled_centres: Vec<[f32; 2]> = exteriors(&unruled).iter().map(|e| e.1).collect();
        assert!(
            base_exteriors
                .iter()
                .any(|b| !unruled_centres.contains(&b.1)),
            "the fixture must move a base window without the rule: {unruled_centres:?}"
        );

        let mut full = super::super::partition::partition(&super::super::partition::Request {
            facts: &full_facts,
            base_windows: Some(&base.windows),
            ..request
        })
        .expect("merged plan");
        stable_stems(&mut full, &base);
        let full_exteriors = exteriors(&full);
        // Both base windows, first, at their centres, named after their
        // base markers, with their stems.
        assert_eq!(full_exteriors[..2], base_exteriors[..]);
        assert_eq!(full.windows[..2].len(), 2);
        for (b, f) in base.windows.iter().zip(&full.windows) {
            assert_eq!((&b.world, b.centre, b.side), (&f.world, f.centre, f.side));
            assert_eq!(f.markers[..b.markers.len()], b.markers[..]);
        }
        // The marker inside the first base window joined it; the one
        // between found no room and joined the nearest, unmoved.
        assert!(
            full.windows[0]
                .markers
                .contains(&"dlc.esm:000101".to_owned())
        );
        let base_areas: Vec<&str> = base.areas.iter().map(|a| a.name.as_str()).collect();
        let full_areas: Vec<&str> = full.areas.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(full_areas[..2], base_areas[..]);
        assert!(full_areas.contains(&"Between") && full_areas.contains(&"Inside"));
        assert!(
            full.notes
                .iter()
                .any(|n| n.starts_with("1 markers of the other masters")),
            "{:?}",
            full.notes
        );
    }
}
