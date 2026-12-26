//! `world-report.md`: the partition table, the classification
//! measurements, the limits and everything left out.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::facts::WorldFacts;
use super::partition::{Entry, OverrideLayer, Partition};
use super::project::Projection;

/// Counts of the facts read, for the report's head.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FactsSummary {
    pub worlds: usize,
    pub markers: usize,
    pub interiors: usize,
    pub clusters: usize,
    pub isolated_clusters: usize,
    pub exterior_refs: usize,
    pub navmesh_cells: usize,
}

impl FactsSummary {
    pub fn of(f: &WorldFacts) -> Self {
        Self {
            worlds: f.worlds.len(),
            markers: f.markers.len(),
            interiors: f.interiors.len(),
            clusters: f.clusters.len(),
            isolated_clusters: f.clusters.iter().filter(|c| c.exits.is_empty()).count(),
            exterior_refs: f.exterior_refs.len(),
            navmesh_cells: f.navmesh.len(),
        }
    }
}

/// Build facts the report adds after a build.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuiltCounts {
    pub lines: Vec<String>,
}

/// The report.
pub fn markdown(
    p: &Partition,
    projection: &Projection,
    facts: &FactsSummary,
    layers: &BTreeMap<usize, OverrideLayer>,
    world_px: [i32; 2],
    built: Option<&BuiltCounts>,
) -> String {
    let mut out = String::new();
    let numbers = super::area_numbers(p);
    let _ = writeln!(out, "# World partition: {} ({})\n", p.name, p.game);
    if !p.filter.is_empty() {
        let _ = writeln!(
            out,
            "Subset: `--areas {}`; links to areas outside it are stub maps.\n",
            p.filter.join(" ")
        );
    }
    let _ = writeln!(
        out,
        "Read: {} worldspaces, {} map markers, {} interior cells in {} clusters ({} with no door \
         to a worldspace), {} exterior references, navmesh of {} exterior cells.\n",
        facts.worlds,
        facts.markers,
        facts.interiors,
        facts.clusters,
        facts.isolated_clusters,
        facts.exterior_refs,
        facts.navmesh_cells
    );
    let exteriors = p.maps.iter().filter(|m| m.is_exterior()).count();
    let count = |e: Entry| p.maps.iter().filter(|m| m.entry == Some(e)).count();
    let hubs = p
        .areas
        .iter()
        .filter(|a| a.kind == super::config::Kind::Hub)
        .count();
    let open = p
        .areas
        .iter()
        .filter(|a| a.kind == super::config::Kind::Open)
        .count();
    let interior_areas = p.areas.len() - hubs - open;
    let _ = writeln!(out, "## Counts\n");
    let _ = writeln!(out, "| What | Count |\n|---|---:|");
    for (what, n) in [
        ("areas", p.areas.len()),
        ("areas: hub", hubs),
        ("areas: open", open),
        ("areas: interior only", interior_areas),
        ("maps", p.maps.len()),
        ("maps: exterior windows", exteriors),
        (
            "maps: interiors linked by a door of a window",
            count(Entry::Door),
        ),
        (
            "maps: interiors reached from the town map (doors outside every window)",
            count(Entry::Remote),
        ),
        (
            "maps: isolated interiors (no door out; script MoveTo only)",
            count(Entry::Isolated),
        ),
        (
            "maps: interiors of no area (their area had no entrance)",
            p.maps
                .iter()
                .filter(|m| m.area.is_none() && m.entry != Some(Entry::Isolated))
                .count(),
        ),
        (
            "stub maps (estimate: doors to cells no map is built from)",
            p.stub_estimate,
        ),
        ("entrances", p.areas.iter().map(|a| a.entrances.len()).sum()),
    ] {
        let _ = writeln!(out, "| {what} | {n} |");
    }
    out.push('\n');
    let _ = writeln!(out, "## Limits\n");
    let _ = writeln!(
        out,
        "| Limit | Constant | Used | Room | Headroom |\n|---|---|---:|---:|---:|"
    );
    let maps_used = p.maps.len() + p.stub_estimate;
    let maps_room = p.limits.free_maps();
    let _ = writeln!(
        out,
        "| `data/maps.txt` maps 0 to 999, the layer's from {} | `vault_formats::fallout2::maps::MAX_MAP` = 999 | {} | {} | {} |",
        p.limits.first_map,
        maps_used,
        maps_room,
        maps_room as i64 - maps_used as i64
    );
    let areas_room = p.limits.free_areas();
    let _ = writeln!(
        out,
        "| `data/city.txt` areas 0 to 999, {} used by the base | `vault_formats::fallout2::city::MAX_AREA` = 999 | {} | {} | {} |",
        p.limits.base_areas.len(),
        p.areas.len(),
        areas_room,
        areas_room as i64 - p.areas.len() as i64
    );
    let most = p.areas.iter().map(|a| a.entrances.len()).max().unwrap_or(0);
    let _ = writeln!(
        out,
        "| entrances of one area | `vault_formats::fallout2::city::MAX_ENTRANCES` = 32 | {most} (most) | 32 | {} |",
        32 - most as i64
    );
    out.push('\n');
    if let Some(b) = built {
        let _ = writeln!(out, "## Build\n");
        for l in &b.lines {
            let _ = writeln!(out, "- {l}");
        }
        out.push('\n');
    }
    let _ = writeln!(out, "## World map\n");
    let _ = writeln!(
        out,
        "- world {} by {} pixels; source rectangle west {:.0}, south {:.0}, east {:.0}, north {:.0} ({}); {:.5} pixels per unit",
        world_px[0],
        world_px[1],
        projection.rect[0],
        projection.rect[1],
        projection.rect[2],
        projection.rect[3],
        projection.rect_from,
        projection.scale
    );
    for (world, (offset, from)) in &projection.offsets {
        let _ = writeln!(
            out,
            "- worldspace {world}: offset ({:.0}, {:.0}) from {from}",
            offset[0], offset[1]
        );
    }
    for inset in &projection.insets {
        let _ = writeln!(
            out,
            "- inset {}: {} areas ({}) in pixels ({}, {}) to ({}, {})",
            inset.group,
            inset.areas,
            inset.worldspaces.join(", "),
            inset.box_px[0],
            inset.box_px[1],
            inset.box_px[2],
            inset.box_px[3]
        );
    }
    let _ = writeln!(
        out,
        "- unplaced (no source position at all; drawn along the bottom edge): {}",
        if projection.unplaced.is_empty() {
            "none".to_owned()
        } else {
            projection.unplaced.join(", ")
        }
    );
    let _ = writeln!(
        out,
        "- beyond the game's world map rectangle (drawn on its edge): {}",
        if projection.clamped.is_empty() {
            "none".to_owned()
        } else {
            projection.clamped.join(", ")
        }
    );
    let moved: Vec<String> = projection
        .moved
        .iter()
        .map(|(n, d)| format!("{n} {d:.0} px"))
        .collect();
    let _ = writeln!(
        out,
        "- moved off a taken pixel (circles may not meet): {}",
        if moved.is_empty() {
            "none".to_owned()
        } else {
            moved.join(", ")
        }
    );
    if let Some(spacing) = &projection.spacing {
        let _ = writeln!(out, "- city spacing {spacing}");
    }
    out.push('\n');
    let _ = writeln!(out, "## Areas\n");
    let _ = writeln!(
        out,
        "| Area | Name | Kind | Worldspace | Markers | Maps | Entrances | Covered share | Walk samples | Interiors at doors | Max levels | Map pixel | Known | Why |\n|---:|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|---|---|"
    );
    for (a, n) in p.areas.iter().zip(&numbers) {
        let m = a.measure.as_ref();
        let _ = writeln!(
            out,
            "| {n} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | ({}, {}) | {} | {} |",
            a.name.replace('|', "/"),
            a.kind.name(),
            a.worldspace,
            a.markers.len(),
            a.maps.len(),
            a.entrances.len(),
            m.map_or("-".to_owned(), |m| format!(
                "{:.1} %",
                m.covered_share * 100.0
            )),
            m.map_or("-".to_owned(), |m| m.walk_samples.to_string()),
            m.map_or("-".to_owned(), |m| m.interiors_in_window.to_string()),
            m.map_or("-".to_owned(), |m| m.max_levels.to_string()),
            a.map_xy[0],
            a.map_xy[1],
            if a.start_known { "yes" } else { "" },
            a.kind_from.replace('|', "/"),
        );
    }
    out.push('\n');
    let hubs: Vec<&str> = p
        .areas
        .iter()
        .filter(|a| a.kind == super::config::Kind::Hub)
        .map(|a| a.name.as_str())
        .collect();
    if !hubs.is_empty() {
        let _ = writeln!(out, "## Hub areas in a world layer\n");
        let _ = writeln!(out, "Hubs: {}.\n", hubs.join(", "));
        out.push_str(HUB_NOTE);
        out.push('\n');
    }
    let _ = writeln!(out, "## Maps\n");
    let _ = writeln!(out, "Start map: `{}`.\n", p.start);
    let _ = writeln!(out, "| Stem | Area | What | Where |\n|---|---|---|---|");
    for m in &p.maps {
        let area = m
            .area
            .and_then(|a| {
                numbers
                    .get(a)
                    .map(|n| format!("{n} {}", p.areas[a].name.replace('|', "/")))
            })
            .unwrap_or_else(|| "-".to_owned());
        let (what, at) = if m.is_exterior() {
            let c = m.centre.unwrap_or_default();
            (
                "exterior".to_owned(),
                format!(
                    "{} centre ({:.0}, {:.0})",
                    m.worldspace.clone().unwrap_or_default(),
                    c[0],
                    c[1]
                ),
            )
        } else {
            (
                match m.entry {
                    Some(Entry::Door) => "interior (door)",
                    Some(Entry::Remote) => "interior (town map)",
                    Some(Entry::Isolated) => "interior (isolated)",
                    None => "interior",
                }
                .to_owned(),
                m.interior_editor_id
                    .clone()
                    .unwrap_or_else(|| m.interior_form.clone().unwrap_or_default()),
            )
        };
        let _ = writeln!(out, "| `{}` | {area} | {what} | {at} |", m.stem);
    }
    out.push('\n');
    let _ = writeln!(out, "## Left out\n");
    let l = &p.left_out;
    let _ = writeln!(
        out,
        "- exterior references outside every window (kept worldspaces): {}; quest references {}, unique named people {}, teleport doors {}",
        l.exterior_references, l.exterior_quest, l.exterior_named_people, l.exterior_doors
    );
    for (world, [r, q, n, d]) in &l.by_world {
        let _ = writeln!(
            out,
            "  - {world}: {r} references, {q} quest, {n} named people, {d} doors"
        );
    }
    // Quest anchors (references a quest's own data names) still outside:
    // every one, with its quests, and the count by quest.
    let mut by_quest: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, _, quests) in &l.quest_anchors {
        for q in quests {
            *by_quest.entry(q.as_str()).or_default() += 1;
        }
    }
    let _ = writeln!(
        out,
        "- quest anchors outside every window (references a quest's own stages, objectives, script, dialogue or packages name): {}{}",
        l.quest_anchors.len(),
        if by_quest.is_empty() {
            String::new()
        } else {
            format!(
                "; by quest: {}",
                by_quest
                    .iter()
                    .map(|(q, n)| format!("{q} {n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    );
    for (form, world, quests) in &l.quest_anchors {
        let _ = writeln!(out, "  - {form} ({world}): {}", quests.join(", "));
    }
    let skipped: Vec<String> = l
        .worlds_skipped
        .iter()
        .map(|(w, n)| format!("{w} ({n} references)"))
        .collect();
    let _ = writeln!(
        out,
        "- worldspaces skipped by the world file: {}",
        if skipped.is_empty() {
            "none".to_owned()
        } else {
            skipped.join(", ")
        }
    );
    let _ = writeln!(
        out,
        "- map markers of skipped worldspaces: {}",
        l.markers_skipped
    );
    let _ = writeln!(
        out,
        "- map markers standing in another marker's window (each its own area, entered on that window's map at the marker; the window's interiors stay with the first area): {}",
        l.markers_sharing.len()
    );
    for (m, a) in &l.markers_sharing {
        let _ = writeln!(out, "  - {m} -> {a}");
    }
    let _ = writeln!(out, "- interior cells not built: {}", l.interiors.len());
    for (c, why) in &l.interiors {
        let _ = writeln!(out, "  - {c}: {why}");
    }
    let _ = writeln!(out, "- areas dropped: {}", l.areas.len());
    for (a, why) in &l.areas {
        let _ = writeln!(out, "  - {a}: {why}");
    }
    let no_entrance: usize = p.areas.iter().map(|a| a.no_entrance.len()).sum();
    let _ = writeln!(
        out,
        "- interiors of hub or remote areas given no town-map entrance: {no_entrance}"
    );
    for a in &p.areas {
        for (stem, why) in &a.no_entrance {
            let _ = writeln!(out, "  - {} `{stem}`: {why}", a.name);
        }
    }
    out.push('\n');
    if !layers.is_empty() {
        let _ = writeln!(out, "## Overrides\n");
        for l in layers.values() {
            let _ = writeln!(
                out,
                "- `{}`: {} exterior and {} interior maps taken; not applied in a world layer: {}",
                l.file,
                l.exteriors.len(),
                l.interiors.len(),
                if l.not_applied.is_empty() {
                    "nothing".to_owned()
                } else {
                    l.not_applied.join(", ")
                }
            );
        }
        out.push('\n');
    }
    if !p.notes.is_empty() {
        let _ = writeln!(out, "## Notes\n");
        for n in &p.notes {
            let _ = writeln!(out, "- {n}");
        }
        out.push('\n');
    }
    out
}

/// What a hub area is and lacks in a world layer (the town-map hub
/// machinery, `crate::layer`'s `hub = true`, builds one hub per layer, its
/// first map and start).
pub const HUB_NOTE: &str = "\
A hub area of a world layer has: its exterior window as one map (`levels = \"auto\"`: \
each stacked walk its own elevation, joined by stair grids), every interior with an \
unlocked door to the outside as a town-map entrance (town map first), every door linked \
both ways, and a `[Area NN]` with those entrances. It lacks what the town-map hub \
machinery (`hub = true`, contracts 12.6) builds for one hub per layer, which must be the \
layer's first map and its start:\n\
- no plaza vignette: the exterior is the whole window, every outdoor person and object \
placed where it stands, nothing moved onto a plaza, nothing faded;\n\
- no pocket maps: the levels are elevations of one map, not single-elevation pockets \
joined by town-map exits; upper-level content is not relocated;\n\
- no town-map exits on the exterior (its edges and ways up lead nowhere; the town map is \
reached from the world map only), no pocket fallback exit;\n\
- no painted town picture: every area shares one flat picture, the entrance markers in \
rows of four, not at their buildings;\n\
- no hub arrival check (`settle_hub_arrivals`), no ladders between parts, no hub play \
settings (`roof_peek`, `camera_follow` in `vault-mod.toml`), no `hub-report.md`.\n";
