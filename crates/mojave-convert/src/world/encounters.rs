//! ESM-driven spatial encounter sampling and Fallout 2 `data/worldmap.txt`
//! writer for optional regional world-map encounters (Wave N+5 Mode 2).
//!
//! Samples non-disabled exterior `ACRE` and hostile `ACHR` placements from the
//! main worldspace (`audit_story::load::Loaded`), resolves `TPLT -> LVLC/LVLN`
//! template and leveled-list chains down to concrete leaf actor forms, buckets
//! spawns onto Fallout 2's exact `7 × 6`-per-tile encounter subtile grid
//! aligned with [`super::project::project`], carves safe travel halos around
//! peaceful settlements, clusters active subtiles into compact regional
//! `[Encounter Table N]` definitions, and emits a `vault_formats`-validated
//! `data/worldmap.txt`.

use std::collections::{BTreeMap, BTreeSet};

use fnv_esm::{AiData, sigs};
use serde::{Deserialize, Serialize};
use vault_formats::fallout2::maps::MapsTable;
use vault_formats::fallout2::text::Diagnostics;
use vault_formats::fallout2::worldmap::WorldmapTable;

use crate::audit_story::load::Loaded;
use crate::config::ConvertError;

use super::facts::CELL_UNITS;
use super::project::EDGE_MARGIN_PX;

/// Number of encounter subtiles across one `350 × 300` Fallout 2 world tile.
pub const SUBTILES_PER_TILE_X: usize = 7;
/// Number of encounter subtiles down one `350 × 300` Fallout 2 world tile.
pub const SUBTILES_PER_TILE_Y: usize = 6;
/// Pixel side of one Fallout 2 encounter subtile (`350 / 7 == 300 / 6 == 50`).
pub const SUBTILE_PX: i32 = 50;
/// Retail `intrface.lst` starting row for `WRLDMP00.FRM`..`WRLDMP19.FRM`.
pub const RETAIL_WORLDMAP_BASE_ROW: u32 = 339;
/// Maximum recursion depth when expanding `TPLT` and `LVLC`/`LVLN` chains.
const MAX_RESOLVE_DEPTH: usize = 8;

/// Coarse terrain classification for one `50 × 50` px encounter subtile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TerrainKind {
    Desert,
    Mountain,
    City,
}

impl TerrainKind {
    /// Fallout 2 `worldmap.txt` terrain token name.
    pub fn as_worldmap_str(self) -> &'static str {
        match self {
            Self::Desert => "Desert",
            Self::Mountain => "Mountain",
            Self::City => "City",
        }
    }
}

/// Encounter frequency level assigned to one subtile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EncounterFreq {
    None,
    Rare,
    Uncommon,
    Common,
    Frequent,
}

impl EncounterFreq {
    /// Fallout 2 `worldmap.txt` frequency token name.
    pub fn as_worldmap_str(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Rare => "Rare",
            Self::Uncommon => "Uncommon",
            Self::Common => "Common",
            Self::Frequent => "Frequent",
        }
    }
}

/// Options controlling [`sample_world_encounters`].
#[derive(Debug, Clone, PartialEq)]
pub struct EncounterGridOptions {
    /// World-map tile grid `[columns, rows]`. Defaults to `[4, 5]` (`28 × 30`
    /// subtiles, matching Fallout 2's `1400 × 1500` world map).
    pub tile_grid: [u16; 2],
    /// Margin in world-map pixels matching [`EDGE_MARGIN_PX`] (`60`).
    pub margin_px: i32,
    /// Radius in source units around peaceful map markers kept encounter-free.
    pub safe_marker_radius_units: f32,
    /// Maximum distinct regional `[Encounter Table N]` sections emitted.
    pub max_tables: usize,
    /// Maximum distinct encounter groups per regional table.
    pub max_groups_per_table: usize,
}

impl Default for EncounterGridOptions {
    fn default() -> Self {
        Self {
            tile_grid: [4, 5],
            margin_px: EDGE_MARGIN_PX,
            safe_marker_radius_units: 1.5 * CELL_UNITS,
            max_tables: 20,
            max_groups_per_table: 6,
        }
    }
}

/// One resolved leaf actor entry inside a regional encounter group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncounterActorEntry {
    /// Form key (`"<plugin>:<hex>"`) of the leaf `CREA` or `NPC_` record.
    pub form_key: String,
    /// Editor ID of the leaf actor (if present).
    pub editor_id: Option<String>,
    /// Minimum player level from leveled-list expansion (`1` if direct).
    pub min_level: u16,
    /// Relative weight within its regional table.
    pub weight: f32,
    /// Whether this actor is a `CREA` (`true`) or hostile `NPC_` (`false`).
    pub is_creature: bool,
}

/// One regional `[Encounter Table N]` planned from clustered subtiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalTable {
    /// Zero-based table index.
    pub index: usize,
    /// Short `lookup_name` token (e.g. `tbl_00`).
    pub lookup_name: String,
    /// Dominant terrain of subtiles referencing this table.
    pub terrain: TerrainKind,
    /// Number of subtiles mapped to this table.
    pub subtile_count: usize,
    /// Ranked leaf actor entries in this table.
    pub actors: Vec<EncounterActorEntry>,
}

/// One subtile (`50 × 50` px) of the planned Fallout 2 encounter grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedSubtile {
    pub col: usize,
    pub row: usize,
    pub terrain: TerrainKind,
    pub frequency: EncounterFreq,
    pub table_index: usize,
    pub hostile_spawns: usize,
    pub safe_halo: bool,
}

/// Summary statistics of [`sample_world_encounters`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncounterStats {
    pub total_subtiles: usize,
    pub active_subtiles: usize,
    pub safe_halo_subtiles: usize,
    pub peaceful_markers: usize,
    pub hostile_placements: usize,
    pub distinct_leaf_actors: usize,
    pub tables: usize,
}

/// Complete ESM-derived regional encounter plan for a worldspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncounterPlan {
    pub plugin: String,
    pub worldspace: String,
    pub tile_grid: [u16; 2],
    pub subtile_grid: [usize; 2],
    pub world_px: [i32; 2],
    pub mnam_rect: [f32; 4],
    pub tables: Vec<RegionalTable>,
    pub subtiles: Vec<PlannedSubtile>,
    pub stats: EncounterStats,
}

fn fail(reason: impl Into<String>) -> ConvertError {
    ConvertError::stage("encounters", reason.into())
}

#[derive(Debug, Clone)]
struct LeafCandidate {
    form_id: u32,
    min_level: u16,
    weight: f32,
    is_creature: bool,
}

/// Resolves an actor/leveled-list form id through `TPLT` and `LVLC`/`LVLN`
/// references to concrete hostile leaf `CREA`/`NPC_` candidates.
#[allow(clippy::too_many_arguments)]
fn resolve_hostile_leaves(
    loaded: &Loaded,
    root_id: u32,
    inherited_ai: Option<AiData>,
    min_level: u16,
    weight: f32,
    depth: usize,
    visiting: &mut BTreeSet<u32>,
    out: &mut Vec<LeafCandidate>,
) {
    if depth > MAX_RESOLVE_DEPTH || root_id == 0 || !visiting.insert(root_id) {
        return;
    }

    if let Some(lvl) = loaded.leveled.get(&root_id) {
        if !lvl.entries.is_empty() {
            let share = weight / (lvl.entries.len() as f32);
            for entry in &lvl.entries {
                let next_lvl = min_level.max(entry.level.max(1) as u16);
                resolve_hostile_leaves(
                    loaded,
                    entry.form.0,
                    inherited_ai,
                    next_lvl,
                    share,
                    depth + 1,
                    visiting,
                    out,
                );
            }
        }
        visiting.remove(&root_id);
        return;
    }

    if let Some(crea) = loaded.creatures.get(&root_id) {
        let ai = crea.ai.or(inherited_ai);
        if let Some(tplt) = crea.template.map(|f| f.0).filter(|&id| id != 0)
            && (loaded.leveled.contains_key(&tplt) || loaded.creatures.contains_key(&tplt))
        {
            let prev_len = out.len();
            resolve_hostile_leaves(
                loaded,
                tplt,
                ai,
                min_level,
                weight,
                depth + 1,
                visiting,
                out,
            );
            if out.len() > prev_len {
                visiting.remove(&root_id);
                return;
            }
        }
        let aggression = ai.map_or(AiData::AGGRESSIVE, |a| a.aggression);
        if aggression >= AiData::AGGRESSIVE {
            out.push(LeafCandidate {
                form_id: root_id,
                min_level,
                weight,
                is_creature: true,
            });
        }
        visiting.remove(&root_id);
        return;
    }

    if let Some(npc) = loaded.npcs.get(&root_id) {
        let ai = npc.ai.or(inherited_ai);
        if let Some(tplt) = npc.template.map(|f| f.0).filter(|&id| id != 0)
            && (loaded.leveled.contains_key(&tplt) || loaded.npcs.contains_key(&tplt))
        {
            let prev_len = out.len();
            resolve_hostile_leaves(
                loaded,
                tplt,
                ai,
                min_level,
                weight,
                depth + 1,
                visiting,
                out,
            );
            if out.len() > prev_len {
                visiting.remove(&root_id);
                return;
            }
        }
        let aggression = ai.map_or(AiData::UNAGGRESSIVE, |a| a.aggression);
        if aggression >= AiData::VERY_AGGRESSIVE {
            out.push(LeafCandidate {
                form_id: root_id,
                min_level,
                weight,
                is_creature: false,
            });
        }
        visiting.remove(&root_id);
        return;
    }

    visiting.remove(&root_id);
}

/// Samples hostile exterior placements in `main_worldspace` and builds a
/// clustered regional [`EncounterPlan`] aligned with `project::project`.
pub fn sample_world_encounters(
    loaded: &Loaded,
    main_worldspace: &str,
    options: &EncounterGridOptions,
) -> Result<EncounterPlan, ConvertError> {
    if options.tile_grid[0] == 0 || options.tile_grid[1] == 0 {
        return Err(fail("tile_grid dimensions must be non-zero"));
    }
    let (&world_id, world_rec) = loaded
        .worlds
        .iter()
        .find(|(_, w)| {
            w.common
                .editor_id
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(main_worldspace))
        })
        .ok_or_else(|| fail(format!("worldspace {main_worldspace:?} not found")))?;

    let cols = usize::from(options.tile_grid[0]) * SUBTILES_PER_TILE_X;
    let rows = usize::from(options.tile_grid[1]) * SUBTILES_PER_TILE_Y;
    let world_px = [cols as i32 * SUBTILE_PX, rows as i32 * SUBTILE_PX];

    let mut markers: Vec<[f32; 2]> = Vec::new();
    let mut non_hostile_npcs: Vec<[f32; 2]> = Vec::new();
    let mut hostile_points: Vec<([f32; 3], Vec<LeafCandidate>)> = Vec::new();
    let mut all_positions: Vec<[f32; 2]> = Vec::new();

    for p in &loaded.placed {
        if p.disabled || p.world != Some(world_id) {
            continue;
        }
        let xy = [p.position[0], p.position[1]];
        if p.marker {
            markers.push(xy);
            all_positions.push(xy);
            continue;
        }
        if p.sig != sigs::ACRE && p.sig != sigs::ACHR {
            continue;
        }
        let Some(base) = p.base else { continue };
        all_positions.push(xy);
        let mut leaves = Vec::new();
        let mut visiting = BTreeSet::new();
        resolve_hostile_leaves(loaded, base, None, 1, 1.0, 0, &mut visiting, &mut leaves);
        if leaves.is_empty() {
            if p.sig == sigs::ACHR {
                non_hostile_npcs.push(xy);
            }
        } else {
            hostile_points.push((p.position, leaves));
        }
    }

    // Source rectangle: WRLD.MNAM when valid, else placed extent.
    let mnam_rect = world_rec
        .map_data
        .and_then(|m| {
            let west = f32::from(m.north_west[0].min(m.south_east[0])) * CELL_UNITS;
            let east = f32::from(m.north_west[0].max(m.south_east[0]) + 1) * CELL_UNITS;
            let south = f32::from(m.north_west[1].min(m.south_east[1])) * CELL_UNITS;
            let north = f32::from(m.north_west[1].max(m.south_east[1]) + 1) * CELL_UNITS;
            (east - west > CELL_UNITS && north - south > CELL_UNITS)
                .then_some([west, south, east, north])
        })
        .unwrap_or_else(|| {
            if all_positions.is_empty() {
                [0.0, 0.0, CELL_UNITS, CELL_UNITS]
            } else {
                let w = all_positions.iter().map(|q| q[0]).fold(f32::MAX, f32::min);
                let e = all_positions.iter().map(|q| q[0]).fold(f32::MIN, f32::max);
                let s = all_positions.iter().map(|q| q[1]).fold(f32::MAX, f32::min);
                let n = all_positions.iter().map(|q| q[1]).fold(f32::MIN, f32::max);
                [
                    w - CELL_UNITS,
                    s - CELL_UNITS,
                    e + CELL_UNITS,
                    n + CELL_UNITS,
                ]
            }
        });

    // Exact uniform-scale projection matching world::project::project.
    let inner = [
        (world_px[0] - 2 * options.margin_px).max(1) as f64,
        (world_px[1] - 2 * options.margin_px).max(1) as f64,
    ];
    let span = [
        f64::from((mnam_rect[2] - mnam_rect[0]).max(1.0)),
        f64::from((mnam_rect[3] - mnam_rect[1]).max(1.0)),
    ];
    let scale = (inner[0] / span[0]).min(inner[1] / span[1]);
    let pad = [
        (inner[0] - span[0] * scale) * 0.5,
        (inner[1] - span[1] * scale) * 0.5,
    ];

    let to_subtile = |xy: [f32; 2]| -> Option<(usize, usize)> {
        if xy[0] < mnam_rect[0]
            || xy[0] > mnam_rect[2]
            || xy[1] < mnam_rect[1]
            || xy[1] > mnam_rect[3]
        {
            return None;
        }
        let px = (f64::from(options.margin_px) + pad[0] + f64::from(xy[0] - mnam_rect[0]) * scale)
            .floor() as i32;
        let py = (f64::from(options.margin_px) + pad[1] + f64::from(mnam_rect[3] - xy[1]) * scale)
            .floor() as i32;
        let c = (px / SUBTILE_PX).clamp(0, (cols - 1) as i32) as usize;
        let r = (py / SUBTILE_PX).clamp(0, (rows - 1) as i32) as usize;
        Some((c, r))
    };

    let subtile_center_world = |c: usize, r: usize| -> [f32; 2] {
        let px = (c as f64 + 0.5) * f64::from(SUBTILE_PX);
        let py = (r as f64 + 0.5) * f64::from(SUBTILE_PX);
        let wx = mnam_rect[0] as f64 + (px - f64::from(options.margin_px) - pad[0]) / scale;
        let wy = mnam_rect[3] as f64 - (py - f64::from(options.margin_px) - pad[1]) / scale;
        [wx as f32, wy as f32]
    };

    // Identify peaceful settlement markers (more friendly NPCs than hostile spawns within radius).
    let r2 = options.safe_marker_radius_units * options.safe_marker_radius_units;
    let peaceful_markers: Vec<[f32; 2]> = markers
        .iter()
        .copied()
        .filter(|&m| {
            let friendly = non_hostile_npcs
                .iter()
                .filter(|p| {
                    let dx = p[0] - m[0];
                    let dy = p[1] - m[1];
                    dx * dx + dy * dy <= r2
                })
                .count();
            if friendly == 0 {
                return false;
            }
            let hostile = hostile_points
                .iter()
                .filter(|(p, _)| {
                    let dx = p[0] - m[0];
                    let dy = p[1] - m[1];
                    dx * dx + dy * dy <= r2
                })
                .count();
            friendly > hostile
        })
        .collect();

    // Per-subtile accumulators.
    let total_subtiles = cols * rows;
    let mut subtile_spawns: Vec<usize> = vec![0; total_subtiles];
    let mut subtile_markers: Vec<usize> = vec![0; total_subtiles];
    let mut subtile_z_sum: Vec<f64> = vec![0.0; total_subtiles];
    let mut subtile_z_cnt: Vec<usize> = vec![0; total_subtiles];
    let mut subtile_pools: Vec<BTreeMap<u32, (f32, u16, bool)>> =
        vec![BTreeMap::new(); total_subtiles];
    let mut distinct_leaves: BTreeSet<u32> = BTreeSet::new();

    for &m in &markers {
        if let Some((c, r)) = to_subtile(m) {
            subtile_markers[r * cols + c] += 1;
        }
    }

    for (pos, leaves) in &hostile_points {
        let Some((c, r)) = to_subtile([pos[0], pos[1]]) else {
            continue;
        };
        let idx = r * cols + c;
        subtile_spawns[idx] += 1;
        subtile_z_sum[idx] += f64::from(pos[2]);
        subtile_z_cnt[idx] += 1;
        for leaf in leaves {
            distinct_leaves.insert(leaf.form_id);
            let slot = subtile_pools[idx].entry(leaf.form_id).or_insert((
                0.0,
                leaf.min_level,
                leaf.is_creature,
            ));
            slot.0 += leaf.weight;
            slot.1 = slot.1.min(leaf.min_level);
        }
    }

    // Compute world-wide median & upper-quartile elevation to classify mountain terrain.
    let mut mean_zs: Vec<f64> = (0..total_subtiles)
        .filter(|&i| subtile_z_cnt[i] > 0)
        .map(|i| subtile_z_sum[i] / subtile_z_cnt[i] as f64)
        .collect();
    mean_zs.sort_by(f64::total_cmp);
    let mountain_z = if mean_zs.is_empty() {
        f64::INFINITY
    } else {
        mean_zs[(mean_zs.len() * 3) / 4]
    };

    // Build terrain, safe halo, frequency, and 1-ring smoothed pool per subtile.
    let mut safe_flags = vec![false; total_subtiles];
    let mut terrains = vec![TerrainKind::Desert; total_subtiles];
    let mut freqs = vec![EncounterFreq::None; total_subtiles];
    let mut smoothed_pools: Vec<BTreeMap<u32, (f32, u16, bool)>> =
        vec![BTreeMap::new(); total_subtiles];

    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            let center = subtile_center_world(c, r);
            let inside_mnam = center[0] >= mnam_rect[0]
                && center[0] <= mnam_rect[2]
                && center[1] >= mnam_rect[1]
                && center[1] <= mnam_rect[3];
            let safe = peaceful_markers.iter().any(|&m| {
                let dx = center[0] - m[0];
                let dy = center[1] - m[1];
                dx * dx + dy * dy <= r2
            });
            safe_flags[idx] = safe;

            terrains[idx] = if subtile_markers[idx] >= 3 {
                TerrainKind::City
            } else if subtile_z_cnt[idx] > 0
                && (subtile_z_sum[idx] / subtile_z_cnt[idx] as f64) >= mountain_z
            {
                TerrainKind::Mountain
            } else {
                TerrainKind::Desert
            };

            if !inside_mnam || safe {
                continue;
            }

            // Combine own subtile (weight 1.0) with 4 cardinal neighbors (weight 0.25)
            // so travel corridors between dense pockets still carry regional encounters.
            let mut neighbor_spawns = 0usize;
            for (&fid, &(w, lvl, is_crea)) in &subtile_pools[idx] {
                let slot = smoothed_pools[idx]
                    .entry(fid)
                    .or_insert((0.0, lvl, is_crea));
                slot.0 += w;
                slot.1 = slot.1.min(lvl);
            }
            for (dc, dr) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                let nc = c as isize + dc;
                let nr = r as isize + dr;
                if nc >= 0 && nc < cols as isize && nr >= 0 && nr < rows as isize {
                    let nidx = nr as usize * cols + nc as usize;
                    neighbor_spawns += subtile_spawns[nidx];
                    for (&fid, &(w, lvl, is_crea)) in &subtile_pools[nidx] {
                        let slot = smoothed_pools[idx]
                            .entry(fid)
                            .or_insert((0.0, lvl, is_crea));
                        slot.0 += w * 0.25;
                        slot.1 = slot.1.min(lvl);
                    }
                }
            }

            let own = subtile_spawns[idx];
            freqs[idx] = if own >= 10 {
                EncounterFreq::Frequent
            } else if own >= 5 {
                EncounterFreq::Common
            } else if own >= 2 || neighbor_spawns >= 6 {
                EncounterFreq::Uncommon
            } else if own >= 1 || neighbor_spawns >= 2 {
                EncounterFreq::Rare
            } else {
                EncounterFreq::None
            };
        }
    }

    // Cluster active subtiles by (TerrainKind, dominant leaf actor) and cap at max_tables.
    let mut cluster_members: BTreeMap<(TerrainKind, u32), Vec<usize>> = BTreeMap::new();
    for idx in 0..total_subtiles {
        if freqs[idx] == EncounterFreq::None || smoothed_pools[idx].is_empty() {
            continue;
        }
        let dominant = smoothed_pools[idx]
            .iter()
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0).then_with(|| b.0.cmp(a.0)))
            .map(|(&fid, _)| fid)
            .unwrap_or(0);
        cluster_members
            .entry((terrains[idx], dominant))
            .or_default()
            .push(idx);
    }

    let mut ranked_clusters: Vec<((TerrainKind, u32), Vec<usize>)> =
        cluster_members.into_iter().collect();
    ranked_clusters.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));

    let max_tables = options.max_tables.max(1);
    if ranked_clusters.len() > max_tables {
        let overflow = ranked_clusters.split_off(max_tables);
        for ((terrain, _), indices) in overflow {
            let target = ranked_clusters
                .iter()
                .position(|((t, _), _)| *t == terrain)
                .unwrap_or(0);
            ranked_clusters[target].1.extend(indices);
        }
    }

    // Always emit at least one table so valid subtiles with `None` frequency still
    // reference a defined `lookup_name` in `worldmap.txt`.
    if ranked_clusters.is_empty() {
        ranked_clusters.push(((TerrainKind::Desert, 0), Vec::new()));
    }

    let mut tables = Vec::with_capacity(ranked_clusters.len());
    let mut subtile_table = vec![0usize; total_subtiles];

    for (t_idx, ((terrain, _), indices)) in ranked_clusters.into_iter().enumerate() {
        let mut agg: BTreeMap<u32, (f32, u16, bool)> = BTreeMap::new();
        for &s_idx in &indices {
            subtile_table[s_idx] = t_idx;
            for (&fid, &(w, lvl, is_crea)) in &smoothed_pools[s_idx] {
                let slot = agg.entry(fid).or_insert((0.0, lvl, is_crea));
                slot.0 += w;
                slot.1 = slot.1.min(lvl);
            }
        }
        let mut actors: Vec<EncounterActorEntry> = agg
            .into_iter()
            .map(
                |(fid, (weight, min_level, is_creature))| EncounterActorEntry {
                    form_key: loaded.key(fid).as_str().to_owned(),
                    editor_id: loaded.editor_ids.get(&fid).cloned(),
                    min_level,
                    weight,
                    is_creature,
                },
            )
            .collect();
        actors.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.form_key.cmp(&b.form_key))
        });
        actors.truncate(options.max_groups_per_table.max(1));

        tables.push(RegionalTable {
            index: t_idx,
            lookup_name: format!("tbl_{t_idx:02}"),
            terrain,
            subtile_count: indices.len(),
            actors,
        });
    }

    let mut subtiles = Vec::with_capacity(total_subtiles);
    let mut active_subtiles = 0usize;
    let mut safe_halo_subtiles = 0usize;
    for r in 0..rows {
        for c in 0..cols {
            let idx = r * cols + c;
            if freqs[idx] != EncounterFreq::None {
                active_subtiles += 1;
            }
            if safe_flags[idx] {
                safe_halo_subtiles += 1;
            }
            subtiles.push(PlannedSubtile {
                col: c,
                row: r,
                terrain: terrains[idx],
                frequency: freqs[idx],
                table_index: subtile_table[idx],
                hostile_spawns: subtile_spawns[idx],
                safe_halo: safe_flags[idx],
            });
        }
    }

    let stats = EncounterStats {
        total_subtiles,
        active_subtiles,
        safe_halo_subtiles,
        peaceful_markers: peaceful_markers.len(),
        hostile_placements: hostile_points.len(),
        distinct_leaf_actors: distinct_leaves.len(),
        tables: tables.len(),
    };

    Ok(EncounterPlan {
        // The base master: of a merged load of several masters, its first
        // (`masters::load_merged`); of one master, that master.
        plugin: loaded.masters.first().unwrap_or(&loaded.plugin).clone(),
        worldspace: world_rec
            .common
            .editor_id
            .clone()
            .unwrap_or_else(|| main_worldspace.to_owned()),
        tile_grid: options.tile_grid,
        subtile_grid: [cols, rows],
        world_px,
        mnam_rect,
        tables,
        subtiles,
        stats,
    })
}

/// Resolves planned encounter leaf actor form keys to real converted critter
/// PIDs present in a base world layer's `map-placements.json`.
///
/// Direct matches on `PlacedRef::base` always win (choosing the lowest PID for
/// determinism). When `allow_family_fallback` is `true`, an encounter actor
/// whose exact base form was not placed in the base layer (for example in a
/// subset `--areas` build) falls back to a placed hostile critter of the same
/// `CreatureData::creature_type` (or any placed hostile creature/NPC), so every
/// emitted PID is still guaranteed to exist in the mounted base layer.
pub fn actor_pids_from_placements(
    placements: &crate::placements::PlacementIndex,
    loaded: &Loaded,
    plan: &EncounterPlan,
    allow_family_fallback: bool,
) -> BTreeMap<String, u32> {
    let mut exact: BTreeMap<String, u32> = BTreeMap::new();
    let mut by_crea_type: BTreeMap<u8, u32> = BTreeMap::new();
    let mut any_hostile_crea: Option<u32> = None;
    let mut any_hostile_npc: Option<u32> = None;

    let mut form_by_key: BTreeMap<String, u32> = BTreeMap::new();
    for &id in loaded.creatures.keys().chain(loaded.npcs.keys()) {
        form_by_key.insert(loaded.key(id).as_str().to_owned(), id);
    }

    for p in &placements.placed {
        if !p.critter || !p.hostile {
            continue;
        }
        let Some(pid) = p.pid else { continue };
        let Some(base) = p.base.as_deref() else {
            continue;
        };
        exact
            .entry(base.to_owned())
            .and_modify(|cur| *cur = (*cur).min(pid))
            .or_insert(pid);
        if let Some(&fid) = form_by_key.get(base) {
            if let Some(crea) = loaded.creatures.get(&fid) {
                any_hostile_crea = Some(any_hostile_crea.map_or(pid, |c| c.min(pid)));
                if let Some(data) = crea.data {
                    by_crea_type
                        .entry(data.creature_type)
                        .and_modify(|cur| *cur = (*cur).min(pid))
                        .or_insert(pid);
                }
            } else if loaded.npcs.contains_key(&fid) {
                any_hostile_npc = Some(any_hostile_npc.map_or(pid, |c| c.min(pid)));
            }
        }
    }

    let mut out = BTreeMap::new();
    for table in &plan.tables {
        for actor in &table.actors {
            if out.contains_key(&actor.form_key) {
                continue;
            }
            if let Some(&pid) = exact.get(&actor.form_key) {
                out.insert(actor.form_key.clone(), pid);
                continue;
            }
            if !allow_family_fallback {
                continue;
            }
            let fallback = if actor.is_creature {
                form_by_key
                    .get(&actor.form_key)
                    .and_then(|fid| loaded.creatures.get(fid))
                    .and_then(|c| c.data)
                    .and_then(|d| by_crea_type.get(&d.creature_type).copied())
                    .or(any_hostile_crea)
                    .or(any_hostile_npc)
            } else {
                any_hostile_npc.or(any_hostile_crea)
            };
            if let Some(pid) = fallback {
                out.insert(actor.form_key.clone(), pid);
            }
        }
    }
    out
}

/// Discovers native encounter map `lookup_name`s from `data/maps.txt` grouped
/// by [`TerrainKind`] (`Desert Encounter *`, `Mountain Encounter *`,
/// `City Encounter *`).
pub fn terrain_maps_from_maps_txt(
    maps_txt: &[u8],
) -> Result<BTreeMap<TerrainKind, Vec<String>>, ConvertError> {
    let mut notes = Diagnostics::default();
    let table =
        MapsTable::parse(maps_txt, &mut notes).map_err(|e| fail(format!("parse maps.txt: {e}")))?;
    let mut desert = Vec::new();
    let mut mountain = Vec::new();
    let mut city = Vec::new();
    for rec in table.records() {
        let Some(name) = rec.lookup_name.as_deref() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("desert encounter") {
            desert.push(name.to_owned());
        } else if lower.starts_with("mountain encounter") {
            mountain.push(name.to_owned());
        } else if lower.starts_with("city encounter") {
            city.push(name.to_owned());
        }
    }
    let mut out = BTreeMap::new();
    if !desert.is_empty() {
        out.insert(TerrainKind::Desert, desert);
    }
    if !mountain.is_empty() {
        out.insert(TerrainKind::Mountain, mountain);
    }
    if !city.is_empty() {
        out.insert(TerrainKind::City, city);
    }
    if out.is_empty() {
        return Err(fail(
            "maps.txt contains no Desert/Mountain/City Encounter lookup_name entries",
        ));
    }
    Ok(out)
}

/// Entry hex at the center of each generated Target B biome encounter arena.
pub const ARENA_ENTRY_HEX: i32 = 20_100;
/// Hex lattice radius of the closed 360-degree world-map exit ring.
pub const ARENA_EXIT_RADIUS: i32 = 16;
/// Retail Fallout 2 misc exit-grid prototype id (`proto/misc/00000016.pro`).
const EXIT_GRID_PID: u32 = 0x0500_0010;
/// Retail Fallout 2 `art/misc/misc.lst` row 17 (`exitgrd1.frm`).
const EXIT_GRID_ART_ROW: u32 = 17;
/// Art category index for `art/misc/`.
const MISC_CATEGORY: u8 = 5;
/// Fallout 2 exit-grid destination map code that returns straight to the world map.
const WORLD_MAP_EXIT: i32 = -2;
/// Width of each painted biome encounter arena backdrop in map screen pixels.
const ARENA_BACKDROP_W: u32 = 1536;
/// Height of each painted biome encounter arena backdrop in map screen pixels.
const ARENA_BACKDROP_H: u32 = 1152;

/// Descriptor for one self-contained Target B biome encounter arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BiomeArenaSpec {
    pub terrain: TerrainKind,
    pub stem: &'static str,
    pub lookup_name: &'static str,
    pub primary_textures: &'static [&'static str],
    pub secondary_textures: &'static [&'static str],
    pub base_rgb: [u8; 3],
    pub accent_rgb: [u8; 3],
    pub has_road: bool,
}

/// The three built-in Target B biome encounter arenas (`Desert`, `Mountain`, `City`).
pub const BIOME_ARENAS: [BiomeArenaSpec; 3] = [
    BiomeArenaSpec {
        terrain: TerrainKind::Desert,
        stem: "mfencdes",
        lookup_name: "Wasteland Desert Arena",
        primary_textures: &[
            r"textures\landscape\crackeddirtwastes01.dds",
            r"textures\landscape\dirtwastes01.dds",
        ],
        secondary_textures: &[
            r"textures\landscape\dirtwasteland01.dds",
            r"textures\landscape\pebblesdirtwasteland01.dds",
        ],
        base_rgb: [132, 110, 78],
        accent_rgb: [104, 88, 62],
        has_road: false,
    },
    BiomeArenaSpec {
        terrain: TerrainKind::Mountain,
        stem: "mfencmnt",
        lookup_name: "Wasteland Mountain Arena",
        primary_textures: &[
            r"textures\landscape\looserockswastes01.dds",
            r"textures\landscape\dirtpebblescanyon01.dds",
        ],
        secondary_textures: &[
            r"textures\landscape\pebblesdirtwasteland01.dds",
            r"textures\landscape\crackeddirtwastes01.dds",
        ],
        base_rgb: [112, 102, 86],
        accent_rgb: [78, 72, 64],
        has_road: false,
    },
    BiomeArenaSpec {
        terrain: TerrainKind::City,
        stem: "mfenccty",
        lookup_name: "Wasteland Ruins Arena",
        primary_textures: &[
            r"textures\landscape\groundlitterheavy01.dds",
            r"textures\landscape\asphaltwasteland01.dds",
        ],
        secondary_textures: &[
            r"textures\landscape\roads\roadwasteland01.dds",
            r"textures\landscape\asphalt02.dds",
        ],
        base_rgb: [96, 92, 84],
        accent_rgb: [68, 68, 66],
        has_road: true,
    },
];

/// Summary of the Target B biome encounter arenas emitted into an optional layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltBiomeArenas {
    /// Updated `data/maps.txt` bytes (already inserted into `layer`).
    pub maps_txt: Vec<u8>,
    /// Encounter map `lookup_name`s grouped by [`TerrainKind`].
    pub terrain_maps: BTreeMap<TerrainKind, Vec<String>>,
    /// `(stem, map_number, lookup_name)` of each registered arena map.
    pub arenas: Vec<(String, u32, String)>,
}

/// Builds three self-contained Target B backdrop encounter arenas
/// (`mfencdes`, `mfencmnt`, `mfenccty`) into `layer`, registers their
/// `[[maps]]` numbers past `base_maps_txt`'s highest record, and writes an
/// extended `data/maps.txt` with zero new parser diagnostics.
///
/// Each arena uses `blank_tiles()` plus a `color.pal`-quantized `.bkd`/`.bkc`
/// ground backdrop painted from the source install's `textures\landscape\*.dds`
/// diffuse textures (with deterministic procedural fallback), so it stacks
/// cleanly above both `--logic-only` and `--standalone` rendered `mods/mojave`
/// layers with zero `tiles.lst`/`walls.lst`/`scenery.lst` collision.
pub fn build_biome_arenas_into_layer(
    layer: &mut emit::ModLayer,
    source: Option<&super::slides::TextureSource>,
    palette_bytes: &[u8],
    palette_map: &quantize::PaletteMap,
    base_maps_txt: &[u8],
) -> Result<BuiltBiomeArenas, ConvertError> {
    let mut base_notes = Diagnostics::default();
    let base_table = MapsTable::parse(base_maps_txt, &mut base_notes)
        .map_err(|e| fail(format!("parse base maps.txt: {e}")))?;
    let next_contiguous = base_table
        .records()
        .map(|r| r.number + 1)
        .max()
        .unwrap_or(0);
    let max_in_manifest = layer
        .manifest()
        .maps
        .iter()
        .map(|m| m.number)
        .max()
        .unwrap_or(0);
    let first_num = next_contiguous.max(max_in_manifest + 1).max(66);

    let static_map = palette_map
        .capped(quantize::LAST_STATIC_INDEX)
        .map_err(|e| fail(format!("cap palette map for arenas: {e}")))?;
    let exit_fid = emit::art_fid(MISC_CATEGORY, EXIT_GRID_ART_ROW)
        .map_err(|e| fail(format!("exit grid FID: {e}")))?;
    let exit_flags = emit::proto::ObjectFlags::DECAL.bits();
    let ring = map_builder::exits::hexes_around(ARENA_ENTRY_HEX, ARENA_EXIT_RADIUS, true);
    let center_ref = vault_formats::HexGrid::default()
        .hex_reference(ARENA_ENTRY_HEX)
        .map_err(|e| fail(format!("arena center hex: {e}")))?;
    let origin = [
        (center_ref[0] - i64::from(ARENA_BACKDROP_W / 2)) as i32,
        (center_ref[1] - i64::from(ARENA_BACKDROP_H / 2)) as i32,
    ];

    let crlf = base_maps_txt.windows(2).any(|w| w == b"\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut maps_out = base_maps_txt.to_vec();
    if !maps_out.is_empty() && !maps_out.ends_with(b"\n") {
        maps_out.extend_from_slice(eol.as_bytes());
    }

    let mut terrain_maps: BTreeMap<TerrainKind, Vec<String>> = BTreeMap::new();
    let mut arenas = Vec::with_capacity(BIOME_ARENAS.len());

    for (map_number, spec) in (first_num..).zip(BIOME_ARENAS.iter()) {
        // 1. Paint Target B ground backdrop from real landscape DDS textures (or fallback).
        let primary = load_first_dds(source, spec.primary_textures)?;
        let secondary = load_first_dds(source, spec.secondary_textures)?;
        let rgba = paint_arena_ground(
            ARENA_BACKDROP_W,
            ARENA_BACKDROP_H,
            spec,
            primary.as_ref(),
            secondary.as_ref(),
        );
        let indexed = quantize::quantize(
            &rgba,
            ARENA_BACKDROP_W,
            ARENA_BACKDROP_H,
            &static_map,
            quantize::Dither::ordered(),
        )
        .map_err(|e| fail(format!("quantize arena {}: {e}", spec.stem)))?;
        emit::backdrop::write(
            layer,
            spec.stem,
            emit::backdrop::DEFAULT_CHUNK_SIZE,
            palette_bytes,
            &[emit::backdrop::ElevationPlanes {
                elevation: 0,
                origin,
                width: ARENA_BACKDROP_W,
                height: ARENA_BACKDROP_H,
                colour: &indexed,
                depth: &[],
                fade: &[],
                suppress: vault_formats::backdrop::Suppression::None,
                under_floor: &[],
            }],
        )
        .map_err(|e| fail(format!("write arena backdrop {}: {e}", spec.stem)))?;

        // 2. Build elevation-0 .map with blank_tiles() and a closed 360-degree world-exit ring.
        let mut map = emit::map::empty_map(
            &spec.stem.to_ascii_uppercase(),
            map_number as i32,
            ARENA_ENTRY_HEX,
        )
        .map_err(|e| fail(format!("empty arena map {}: {e}", spec.stem)))?;
        let mut objects = Vec::with_capacity(ring.len());
        for (i, &hex) in ring.iter().enumerate() {
            let mut obj = emit::map::plain_object(
                (i + 1) as u32,
                EXIT_GRID_PID,
                exit_fid,
                hex,
                0,
                exit_flags,
            );
            obj.state = vault_formats::map::ObjectState::Other {
                word: 0,
                detail: vault_formats::map::ObjectDetail::ExitGrid {
                    map: WORLD_MAP_EXIT,
                    hex: -1,
                    elevation: 0,
                    orientation: 0,
                },
            };
            objects.push(obj);
        }
        map.objects.total = objects.len();
        map.objects.elevations[0] = objects;

        let map_bytes = map
            .write()
            .map_err(|e| fail(format!("serialize arena map {}: {e}", spec.stem)))?;
        let parsed_map = vault_formats::map::MapFile::parse_for(
            &map_bytes,
            &emit::ProtoSet::new(),
            vault_formats::GameProfile::Fallout2,
        )
        .map_err(|e| fail(format!("verify arena map {}: {e}", spec.stem)))?;
        if parsed_map.objects.elevations[0].len() != ring.len() {
            return Err(fail(format!(
                "arena map {} lost exit grids on round-trip",
                spec.stem
            )));
        }

        let file_name = format!("{}.map", spec.stem);
        layer
            .insert(&format!("maps/{file_name}"), map_bytes)
            .map_err(|e| fail(format!("insert maps/{file_name}: {e}")))?;
        layer
            .register_map(&file_name, map_number)
            .map_err(|e| fail(format!("register {file_name}: {e}")))?;

        // 3. Append [Map NNN] record to data/maps.txt.
        let block = format!(
            "{eol}[Map {map_number:03}]{eol}\
             lookup_name={lookup}{eol}\
             map_name={stem}{eol}\
             saved=No{eol}\
             dead_bodies_age=No{eol}\
             can_rest_here=No,No,No{eol}\
             random_start_point_0=elev:0, tile_num:{p0}{eol}\
             random_start_point_1=elev:0, tile_num:{p1}{eol}\
             random_start_point_2=elev:0, tile_num:{p2}{eol}",
            lookup = spec.lookup_name,
            stem = spec.stem,
            p0 = ARENA_ENTRY_HEX,
            p1 = ARENA_ENTRY_HEX - 600,
            p2 = ARENA_ENTRY_HEX + 600,
        );
        maps_out.extend_from_slice(block.as_bytes());

        terrain_maps
            .entry(spec.terrain)
            .or_default()
            .push(spec.lookup_name.to_owned());
        arenas.push((
            spec.stem.to_owned(),
            map_number,
            spec.lookup_name.to_owned(),
        ));
    }

    // Verify updated data/maps.txt adds zero new diagnostics over base_maps_txt.
    let mut out_notes = Diagnostics::default();
    let parsed = MapsTable::parse(&maps_out, &mut out_notes)
        .map_err(|e| fail(format!("parse updated maps.txt: {e}")))?;
    for (_, num, lookup) in &arenas {
        let rec = parsed
            .get(*num as i32)
            .ok_or_else(|| fail(format!("appended map {num} missing after MapsTable::parse")))?;
        if rec.lookup_name.as_deref() != Some(lookup.as_str()) {
            return Err(fail(format!(
                "appended map {num} lookup_name mismatch: {:?}",
                rec.lookup_name
            )));
        }
    }
    if out_notes.0.len() > base_notes.0.len() {
        return Err(fail(format!(
            "updated maps.txt added {} new diagnostic(s)",
            out_notes.0.len() - base_notes.0.len()
        )));
    }

    layer
        .insert("data/maps.txt", maps_out.clone())
        .map_err(|e| fail(format!("insert data/maps.txt: {e}")))?;

    Ok(BuiltBiomeArenas {
        maps_txt: maps_out,
        terrain_maps,
        arenas,
    })
}

fn load_first_dds(
    source: Option<&super::slides::TextureSource>,
    candidates: &[&str],
) -> Result<Option<dds::Image>, ConvertError> {
    let Some(src) = source else {
        return Ok(None);
    };
    for &path in candidates {
        if let Some(img) = src.decode_dds(path)? {
            return Ok(Some(img));
        }
    }
    Ok(None)
}

/// Paints a tileable, subtly weathered isometric ground canvas for one biome
/// arena with soft transparent vignette edges outside the combat clearing.
fn paint_arena_ground(
    w: u32,
    h: u32,
    spec: &BiomeArenaSpec,
    primary: Option<&dds::Image>,
    secondary: Option<&dds::Image>,
) -> Vec<u8> {
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let cx = (w as f32) * 0.5;
    let cy = (h as f32) * 0.5;
    let rx = (w as f32) * 0.48;
    let ry = (h as f32) * 0.48;

    let sample = |img: Option<&dds::Image>, u: u32, v: u32, fallback: [u8; 3]| -> [f32; 3] {
        if let Some(tex) = img {
            let tx = (u % tex.width.max(1)) as usize;
            let ty = (v % tex.height.max(1)) as usize;
            let off = (ty * (tex.width as usize) + tx) * 4;
            [
                f32::from(tex.rgba[off]),
                f32::from(tex.rgba[off + 1]),
                f32::from(tex.rgba[off + 2]),
            ]
        } else {
            // Deterministic micro-grain procedural ground fallback for synthetic tests.
            let h = u.wrapping_mul(374_761_393) ^ v.wrapping_mul(668_265_263);
            let jitter = (((h ^ (h >> 13)) & 31) as f32) - 16.0;
            [
                (f32::from(fallback[0]) + jitter).clamp(0.0, 255.0),
                (f32::from(fallback[1]) + jitter).clamp(0.0, 255.0),
                (f32::from(fallback[2]) + jitter).clamp(0.0, 255.0),
            ]
        }
    };

    for y in 0..h {
        let ny = (y as f32 - cy) / ry;
        for x in 0..w {
            let nx = (x as f32 - cx) / rx;
            let r2 = nx * nx + ny * ny;
            if r2 > 1.0 {
                continue;
            }
            // Isometric foreshortening (2:1 squash along Y) for ground tiling.
            let u = x.wrapping_mul(2);
            let v = y.wrapping_mul(4);
            let c1 = sample(primary, u, v, spec.base_rgb);
            let c2 = sample(
                secondary,
                u.wrapping_add(137),
                v.wrapping_add(89),
                spec.accent_rgb,
            );

            // Smooth low-frequency blend between primary and secondary ground textures.
            let wave = ((x as f32 * 0.011).sin() * (y as f32 * 0.015).cos() + 1.0) * 0.5;
            let mut blend = 0.25 + 0.5 * wave;

            // Optional cracked diagonal pre-war highway band across the City/Ruins arena.
            if spec.has_road {
                let diag = (nx * 0.65 - ny * 0.85).abs();
                if diag < 0.16 {
                    blend = 0.92;
                } else if diag < 0.22 {
                    let edge = (0.22 - diag) / 0.06;
                    blend = blend + (0.92 - blend) * edge;
                }
            }

            // Gentle darken near outer perimeter so the clearing reads naturally.
            let rim = if r2 > 0.72 {
                1.0 - ((r2 - 0.72) / 0.28) * 0.38
            } else {
                1.0
            };
            let off = ((y as usize) * (w as usize) + (x as usize)) * 4;
            for ch in 0..3 {
                let val = (c1[ch] * (1.0 - blend) + c2[ch] * blend) * rim;
                out[off + ch] = val.round().clamp(1.0, 255.0) as u8;
            }
            out[off + 3] = 255;
        }
    }
    out
}

/// Renders `plan` into a complete Fallout 2 `data/worldmap.txt` and validates it
/// through `vault_formats::fallout2::worldmap::WorldmapTable::parse` with zero
/// parser diagnostics.
pub fn write_worldmap_txt(
    plan: &EncounterPlan,
    actor_pids: &BTreeMap<String, u32>,
    terrain_maps: &BTreeMap<TerrainKind, Vec<String>>,
    maps_txt: &[u8],
    first_tile_art_idx: u32,
) -> Result<Vec<u8>, ConvertError> {
    let default_maps = terrain_maps
        .get(&TerrainKind::Desert)
        .or_else(|| terrain_maps.values().next())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| fail("terrain_maps must provide at least one encounter map lookup_name"))?;

    let maps_for = |t: TerrainKind| -> &[String] {
        terrain_maps
            .get(&t)
            .filter(|v| !v.is_empty())
            .map_or(default_maps.as_slice(), Vec::as_slice)
    };

    let mut out = String::with_capacity(32 * 1024);
    out.push_str("; Generated by mojave-convert optional regional encounters\n\n");
    out.push_str("[Data]\n");
    out.push_str("Forced=100%\n");
    out.push_str("Frequent=32%\n");
    out.push_str("Common=18%\n");
    out.push_str("Uncommon=10%\n");
    out.push_str("Rare=4%\n");
    out.push_str("None=0%\n");
    out.push_str("terrain_types=Desert:1, Mountain:2, City:1, Ocean:1\n");
    out.push_str("terrain_short_names=DES, MNT, CTY, OCN\n\n");

    for (name, maps) in [
        ("Desert", maps_for(TerrainKind::Desert)),
        ("Mountain", maps_for(TerrainKind::Mountain)),
        ("City", maps_for(TerrainKind::City)),
        ("Ocean", maps_for(TerrainKind::Desert)),
    ] {
        out.push_str(&format!("[Random Maps: {name}]\n"));
        for (i, m) in maps.iter().enumerate() {
            out.push_str(&format!("map_{i:02}={m}\n"));
        }
        out.push('\n');
    }

    // Collect distinct resolved actor PIDs to emit clean [Encounter: grp_NNN] blocks.
    let mut group_names: BTreeMap<String, String> = BTreeMap::new();
    let mut next_group = 0usize;
    for table in &plan.tables {
        for actor in &table.actors {
            if let Some(&pid) = actor_pids.get(&actor.form_key)
                && !group_names.contains_key(&actor.form_key)
            {
                let gname = format!("grp_{next_group:03}");
                next_group += 1;
                out.push_str(&format!("[Encounter: {gname}]\n"));
                out.push_str(&format!("type_00=Ratio:100%, pid:{pid}\n\n"));
                group_names.insert(actor.form_key.clone(), gname);
            }
        }
    }

    let mut table_has_encounters = vec![false; plan.tables.len()];
    for table in &plan.tables {
        let resolved: Vec<(&EncounterActorEntry, &str)> = table
            .actors
            .iter()
            .filter_map(|a| group_names.get(&a.form_key).map(|g| (a, g.as_str())))
            .collect();
        let table_maps = maps_for(table.terrain).join(", ");
        out.push_str(&format!("[Encounter Table {}]\n", table.index));
        out.push_str(&format!("lookup_name={}\n", table.lookup_name));
        out.push_str(&format!("maps={table_maps}\n"));
        if !resolved.is_empty() {
            table_has_encounters[table.index] = true;
            let total_w: f32 = resolved.iter().map(|(a, _)| a.weight.max(0.01)).sum();
            let mut assigned = 0u32;
            let last = resolved.len() - 1;
            for (i, (actor, gname)) in resolved.iter().enumerate() {
                let pct = if i == last {
                    100u32.saturating_sub(assigned).max(1)
                } else {
                    let raw = ((actor.weight.max(0.01) / total_w) * 100.0).round() as u32;
                    let max_here =
                        100u32.saturating_sub(assigned + (resolved.len() - 1 - i) as u32);
                    raw.clamp(1, max_here.max(1))
                };
                assigned += pct;
                let count = if actor.is_creature { "(1-3)" } else { "(2-4)" };
                let cond = if actor.min_level > 1 && i < last {
                    format!(",If(Player(Level) > {})", actor.min_level - 1)
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    "enc_{i:02}=Chance:{pct}%,Enc:{count} {gname} AMBUSH Player{cond}\n"
                ));
            }
        }
        out.push('\n');
    }

    let tile_cols = usize::from(plan.tile_grid[0]);
    let tile_rows = usize::from(plan.tile_grid[1]);
    let sub_cols = plan.subtile_grid[0];
    out.push_str("[Tile Data]\n");
    out.push_str(&format!("num_horizontal_tiles={tile_cols}\n\n"));

    for tr in 0..tile_rows {
        for tc in 0..tile_cols {
            let tile_idx = tr * tile_cols + tc;
            out.push_str(&format!("[Tile {tile_idx}]\n"));
            out.push_str(&format!(
                "art_idx={}\n",
                first_tile_art_idx + tile_idx as u32
            ));
            out.push_str("encounter_difficulty=0\n");
            out.push_str("walk_mask_name=\n");
            for sx in 0..SUBTILES_PER_TILE_X {
                for sy in 0..SUBTILES_PER_TILE_Y {
                    let c = tc * SUBTILES_PER_TILE_X + sx;
                    let r = tr * SUBTILES_PER_TILE_Y + sy;
                    let sub = &plan.subtiles[r * sub_cols + c];
                    let freq = if table_has_encounters[sub.table_index] {
                        sub.frequency
                    } else {
                        EncounterFreq::None
                    };
                    let f = freq.as_worldmap_str();
                    let tname = &plan.tables[sub.table_index].lookup_name;
                    out.push_str(&format!(
                        "{sx}_{sy}={},No_Fill,{f},{f},{f},{tname}\n",
                        sub.terrain.as_worldmap_str()
                    ));
                }
            }
            out.push('\n');
        }
    }

    let bytes = out.into_bytes();
    // Self-verify against vault_formats parser (0 errors, 0 diagnostics).
    let mut map_notes = Diagnostics::default();
    let maps = MapsTable::parse(maps_txt, &mut map_notes)
        .map_err(|e| fail(format!("parse maps.txt: {e}")))?;
    let mut wm_notes = Diagnostics::default();
    let parsed = WorldmapTable::parse(&bytes, &maps, &mut wm_notes)
        .map_err(|e| fail(format!("parse generated worldmap.txt: {e}")))?;
    if !wm_notes.0.is_empty() {
        let msgs: Vec<String> = wm_notes.0.iter().map(ToString::to_string).collect();
        return Err(fail(format!(
            "generated worldmap.txt produced diagnostics: {}",
            msgs.join("; ")
        )));
    }
    if parsed.world_size() != plan.world_px {
        return Err(fail(format!(
            "parsed world_size {:?} != planned {:?}",
            parsed.world_size(),
            plan.world_px
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_story::load::Placed;
    use fnv_esm::{Creature, FormId, LeveledEntry, LeveledKind, LeveledList, MapData, Npc, World};

    fn make_world(id: u32, editor_id: &str) -> World {
        let mut w = World::new(id, editor_id);
        w.map_data = Some(MapData {
            usable_width: 2048,
            usable_height: 2048,
            north_west: [-10, 10],
            south_east: [10, -10],
        });
        w
    }

    #[test]
    fn synthetic_loaded_builds_regional_tables_and_parses_via_vault_formats() {
        let mut loaded = Loaded {
            plugin: "test.esm".into(),
            ..Loaded::default()
        };
        loaded.worlds.insert(0x10, make_world(0x10, "TestWorld"));

        // Peaceful town NPCs around (0, 0).
        let mut villager = Npc::new(0x100, "TownVillager", "Villager");
        villager.ai = Some(AiData {
            aggression: AiData::UNAGGRESSIVE,
            ..AiData::default()
        });
        loaded.npcs.insert(0x100, villager);

        // Hostile wilderness creature A (direct) and leveled creature B (via TPLT -> LVLC).
        let mut beast = Creature::default();
        beast.common.editor_id = Some("WildBeast".into());
        beast.ai = Some(AiData {
            aggression: AiData::AGGRESSIVE,
            ..AiData::default()
        });
        loaded.creatures.insert(0x200, beast);
        loaded.editor_ids.insert(0x200, "WildBeast".into());

        let mut alpha = Creature::default();
        alpha.common.editor_id = Some("ApexBeast".into());
        alpha.ai = Some(AiData {
            aggression: AiData::VERY_AGGRESSIVE,
            ..AiData::default()
        });
        loaded.creatures.insert(0x201, alpha);
        loaded.editor_ids.insert(0x201, "ApexBeast".into());

        let lvlc = LeveledList::new(
            LeveledKind::Creature,
            0x250,
            "LvlWild",
            vec![LeveledEntry::new(5, FormId(0x201), 1)],
        );
        loaded.leveled.insert(0x250, lvlc);

        let mut template_spawn = Creature::default();
        template_spawn.common.editor_id = Some("SpawnTemplate".into());
        template_spawn.template = Some(FormId(0x250));
        loaded.creatures.insert(0x260, template_spawn);

        let place = |form: u32, sig, base: Option<u32>, pos: [f32; 3], marker: bool| Placed {
            form,
            sig,
            base,
            cell: None,
            world: Some(0x10),
            position: pos,
            teleport: None,
            marker,
            enable_parent: None,
            disabled: false,
            name: None,
            lock: None,
        };

        // Peaceful settlement marker + 3 villagers at centre (0, 0).
        loaded
            .placed
            .push(place(0x1000, sigs::REFR, None, [0.0, 0.0, 0.0], true));
        for i in 0..3 {
            loaded.placed.push(place(
                0x1010 + i,
                sigs::ACHR,
                Some(0x100),
                [200.0 * i as f32, 0.0, 0.0],
                false,
            ));
        }
        // Dense beast pack in the north-west (-25000, 25000).
        for i in 0..6 {
            loaded.placed.push(place(
                0x2000 + i,
                sigs::ACRE,
                Some(0x200),
                [-25_000.0 + 50.0 * i as f32, 25_000.0, 0.0],
                false,
            ));
        }
        // High-level template pack in the south-east (25000, -25000, elevated).
        for i in 0..4 {
            loaded.placed.push(place(
                0x3000 + i,
                sigs::ACRE,
                Some(0x260),
                [25_000.0 + 50.0 * i as f32, -25_000.0, 5000.0],
                false,
            ));
        }

        let plan = sample_world_encounters(&loaded, "TestWorld", &EncounterGridOptions::default())
            .unwrap();
        assert_eq!(plan.subtile_grid, [28, 30]);
        assert_eq!(plan.stats.peaceful_markers, 1);
        assert_eq!(plan.stats.hostile_placements, 10);
        assert_eq!(plan.stats.distinct_leaf_actors, 2);
        assert!(plan.stats.active_subtiles > 0);
        assert!(plan.stats.safe_halo_subtiles > 0);
        // Centre subtile (14, 15) sits inside the peaceful town halo -> None.
        let center = plan
            .subtiles
            .iter()
            .find(|s| s.col == 14 && s.row == 15)
            .unwrap();
        assert!(center.safe_halo);
        assert_eq!(center.frequency, EncounterFreq::None);

        let mut actor_pids = BTreeMap::new();
        actor_pids.insert(loaded.key(0x200).as_str().to_owned(), 16777252);
        actor_pids.insert(loaded.key(0x201).as_str().to_owned(), 16777249);

        let mut terrain_maps = BTreeMap::new();
        terrain_maps.insert(TerrainKind::Desert, vec!["Desert Encounter 1".into()]);
        terrain_maps.insert(TerrainKind::Mountain, vec!["Mountain Encounter 1".into()]);
        terrain_maps.insert(TerrainKind::City, vec!["City Encounter 1".into()]);

        let maps_txt = concat!(
            "[Map 000]\nmap_name=desert1\nlookup_name=Desert Encounter 1\n",
            "[Map 001]\nmap_name=mountn1\nlookup_name=Mountain Encounter 1\n",
            "[Map 002]\nmap_name=city1\nlookup_name=City Encounter 1\n",
        );

        let bytes = write_worldmap_txt(
            &plan,
            &actor_pids,
            &terrain_maps,
            maps_txt.as_bytes(),
            RETAIL_WORLDMAP_BASE_ROW,
        )
        .expect("generated worldmap.txt validates cleanly");

        let mut notes = Diagnostics::default();
        let maps = MapsTable::parse(maps_txt.as_bytes(), &mut notes).unwrap();
        let table = WorldmapTable::parse(&bytes, &maps, &mut notes).unwrap();
        assert!(notes.0.is_empty(), "expected 0 diagnostics: {:?}", notes.0);
        assert_eq!(table.world_size(), [1400, 1500]);
        assert!(table.tiles.iter().all(|t| t.walk_mask.is_none()));
        assert_eq!(table.subtile([14, 15]).frequency, [0, 0, 0]);
        assert!(
            (0..28).any(|c| (0..30).any(|r| table.subtile([c, r]).frequency[0] > 0)),
            "expected at least one active wilderness subtile with non-zero frequency"
        );
    }

    #[test]
    #[ignore = "real-install ESM encounter sampling: set MOJAVE_FO3_DATA, MOJAVE_FNV_DATA, MOJAVE_ENCOUNTERS_OUT"]
    fn real_install_fo3_and_fnv_encounter_plans() {
        let out_dir = std::path::PathBuf::from(
            std::env::var("MOJAVE_ENCOUNTERS_OUT").expect("MOJAVE_ENCOUNTERS_OUT"),
        );
        std::fs::create_dir_all(&out_dir).unwrap();

        let maps_txt = concat!(
            "[Map 000]\nmap_name=desert1\nlookup_name=Desert Encounter 1\n",
            "[Map 001]\nmap_name=mountn1\nlookup_name=Mountain Encounter 1\n",
            "[Map 002]\nmap_name=city1\nlookup_name=City Encounter 1\n",
        );
        let mut terrain_maps = BTreeMap::new();
        terrain_maps.insert(TerrainKind::Desert, vec!["Desert Encounter 1".into()]);
        terrain_maps.insert(TerrainKind::Mountain, vec!["Mountain Encounter 1".into()]);
        terrain_maps.insert(TerrainKind::City, vec!["City Encounter 1".into()]);

        let jobs = [
            ("MOJAVE_FO3_DATA", "Fallout3.esm", "Wasteland", "fo3"),
            ("MOJAVE_FNV_DATA", "FalloutNV.esm", "WastelandNV", "fnv"),
        ];
        let mut ran = 0usize;
        for (env_key, esm_name, worldspace, tag) in jobs {
            let Ok(data_dir) = std::env::var(env_key) else {
                continue;
            };
            ran += 1;
            let t0 = std::time::Instant::now();
            let bytes = std::fs::read(std::path::Path::new(&data_dir).join(esm_name)).unwrap();
            let loaded = crate::audit_story::load::load(&bytes, esm_name, 2).unwrap();
            let plan =
                sample_world_encounters(&loaded, worldspace, &EncounterGridOptions::default())
                    .unwrap();
            assert!(plan.stats.hostile_placements > 500);
            assert!(plan.stats.active_subtiles > 100);
            assert!(plan.stats.safe_halo_subtiles > 0);

            // Bind synthetic PIDs for all planned leaf actors and validate full worldmap.txt parse.
            let mut actor_pids = BTreeMap::new();
            for (i, key) in plan
                .tables
                .iter()
                .flat_map(|t| t.actors.iter().map(|a| a.form_key.clone()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .enumerate()
            {
                actor_pids.insert(key, 0x0100_0001 + i as u32);
            }
            let wm_bytes = write_worldmap_txt(
                &plan,
                &actor_pids,
                &terrain_maps,
                maps_txt.as_bytes(),
                RETAIL_WORLDMAP_BASE_ROW,
            )
            .expect("real-ESM generated worldmap.txt validates cleanly with 0 diagnostics");

            std::fs::write(
                out_dir.join(format!("{tag}-encounters-plan.json")),
                serde_json::to_string_pretty(&plan).unwrap(),
            )
            .unwrap();
            std::fs::write(
                out_dir.join(format!("{tag}-worldmap-preview.txt")),
                &wm_bytes,
            )
            .unwrap();
            eprintln!(
                "{tag} ({worldspace}): hostile_placements={} distinct_leaves={} active_subtiles={}/{} safe_halo={} peaceful_markers={} tables={} worldmap_bytes={} in {:.2}s",
                plan.stats.hostile_placements,
                plan.stats.distinct_leaf_actors,
                plan.stats.active_subtiles,
                plan.stats.total_subtiles,
                plan.stats.safe_halo_subtiles,
                plan.stats.peaceful_markers,
                plan.stats.tables,
                wm_bytes.len(),
                t0.elapsed().as_secs_f64()
            );
        }
        assert!(ran > 0, "set MOJAVE_FO3_DATA and/or MOJAVE_FNV_DATA");
    }
}
