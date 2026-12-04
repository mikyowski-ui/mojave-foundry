//! The two files: `storyline-audit.json` (the whole [`Audit`]) and
//! `storyline-audit.md` (a readable summary of it).

use std::fmt::Write as _;

use super::cosmetic;
use super::model::{Audit, CosmeticNoop, FunctionUsage, Shares, Usage};

/// How many rows the top-N tables show.
pub const TOP: usize = 15;

/// The JSON text: pretty-printed, with a final newline.
pub fn json(audit: &Audit) -> String {
    let mut text = serde_json::to_string_pretty(audit).unwrap_or_default();
    text.push('\n');
    text
}

fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        "-".to_owned()
    } else {
        format!("{:.1}%", part as f64 * 100.0 / whole as f64)
    }
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

fn class_row(out: &mut String, label: &str, usage: &Usage) {
    let get = |c: &str| usage.by_class.get(c).copied().unwrap_or(0);
    let dget = |c: &str| usage.distinct_by_class.get(c).copied().unwrap_or(0);
    let _ = writeln!(
        out,
        "| {label} calls | {} | {} | {} | {} | {} | {} |",
        usage.calls,
        pct(get("supported"), usage.calls),
        pct(get("supported_given_facts"), usage.calls),
        pct(get("fallback"), usage.calls),
        pct(get("dropped"), usage.calls),
        pct(get("unknown"), usage.calls),
    );
    let _ = writeln!(
        out,
        "| {label} distinct functions | {} | {} | {} | {} | {} | {} |",
        usage.distinct,
        pct(dget("supported"), usage.distinct),
        pct(dget("supported_given_facts"), usage.distinct),
        pct(dget("fallback"), usage.distinct),
        pct(dget("dropped"), usage.distinct),
        pct(dget("unknown"), usage.distinct),
    );
}

fn blocker_table(out: &mut String, title: &str, rows: &[&FunctionUsage]) {
    let _ = writeln!(out, "\n### {title}\n");
    if rows.is_empty() {
        let _ = writeln!(out, "None.");
        return;
    }
    let _ = writeln!(
        out,
        "| Function | Blocker calls | All calls | Main class | Quests blocked | Quests using | Commonest reason |"
    );
    let _ = writeln!(out, "|---|---:|---:|---|---:|---:|---|");
    for f in rows {
        // The commonest reason among the row's blocker calls.
        let reason = f.blocker_reasons.first().map_or("", |(r, _)| r.as_str());
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            cell(&f.name),
            f.gameplay_blocker_calls,
            f.calls,
            f.class,
            f.quests_gameplay_blocked,
            f.quests,
            cell(reason)
        );
    }
}

fn blockers(out: &mut String, label: &str, usage: &Usage) {
    let mut by_calls: Vec<&FunctionUsage> = usage
        .functions
        .iter()
        .filter(|f| f.gameplay_blocker_calls > 0)
        .collect();
    by_calls.sort_by(|a, b| {
        b.gameplay_blocker_calls
            .cmp(&a.gameplay_blocker_calls)
            .then(a.name.cmp(&b.name))
    });
    let total = by_calls.len();
    by_calls.truncate(TOP);
    let cosmetic_note = if usage.gameplay.is_some() {
        format!(
            " Calls in the {} class are left out of these tables (their own table is below).",
            cosmetic::NAME
        )
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "\n## {label} blockers\n\n{total} distinct functions have calls in a blocker class \
         (fallback, dropped or unknown); the full list is `{}` in the JSON.{cosmetic_note}",
        if label.starts_with("Script") {
            "scripts.functions"
        } else {
            "conditions.functions"
        }
    );
    blocker_table(out, &format!("Top {TOP} by blocker calls"), &by_calls);
    let mut by_quests: Vec<&FunctionUsage> = usage
        .functions
        .iter()
        .filter(|f| f.quests_gameplay_blocked > 0)
        .collect();
    by_quests.sort_by(|a, b| {
        b.quests_gameplay_blocked
            .cmp(&a.quests_gameplay_blocked)
            .then(b.gameplay_blocker_calls.cmp(&a.gameplay_blocker_calls))
            .then(a.name.cmp(&b.name))
    });
    by_quests.truncate(TOP);
    blocker_table(out, &format!("Top {TOP} by quests affected"), &by_quests);
    let mut facts: Vec<&FunctionUsage> = usage
        .functions
        .iter()
        .filter(|f| {
            f.by_class
                .get("supported_given_facts")
                .copied()
                .unwrap_or(0)
                > 0
        })
        .collect();
    facts.sort_by(|a, b| {
        let n = |f: &FunctionUsage| {
            f.by_class
                .get("supported_given_facts")
                .copied()
                .unwrap_or(0)
        };
        n(b).cmp(&n(a)).then(a.name.cmp(&b.name))
    });
    facts.truncate(TOP);
    let _ = writeln!(out, "\n### Top {TOP} supported given facts\n");
    if facts.is_empty() {
        let _ = writeln!(out, "None.");
    } else {
        let _ = writeln!(
            out,
            "| Function | Calls given facts | All calls | What is missing without facts |"
        );
        let _ = writeln!(out, "|---|---:|---:|---|");
        for f in facts {
            let n = f
                .by_class
                .get("supported_given_facts")
                .copied()
                .unwrap_or(0);
            let _ = writeln!(
                out,
                "| {} | {n} | {} | {} |",
                cell(&f.name),
                f.calls,
                cell(f.reasons.first().map_or("", |(r, _)| r.as_str()))
            );
        }
    }
}

fn cosmetic_table(out: &mut String, c: &CosmeticNoop) {
    let _ = writeln!(out, "\n### Cosmetic no-ops ({})\n", cosmetic::NAME);
    let _ = writeln!(
        out,
        "{} script calls, written as statements, of pure visual, audio or engine-effect \
         functions that the lowering does not carry (the table is `cosmetic_noop.table` in the \
         JSON). They are counted in their lowering class in the raw totals and left out of the \
         gameplay-effective figures and the blocker tables.\n",
        c.calls
    );
    if c.functions.is_empty() {
        let _ = writeln!(out, "None.");
        return;
    }
    let mut rows: Vec<_> = c.functions.iter().collect();
    rows.sort_by(|a, b| b.calls.cmp(&a.calls).then(a.name.cmp(&b.name)));
    let _ = writeln!(
        out,
        "| Function | Cosmetic calls | Fallback | Dropped | Unknown |\n|---|---:|---:|---:|---:|"
    );
    for f in rows {
        let get = |k: &str| f.by_class.get(k).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            cell(&f.name),
            f.calls,
            get("fallback"),
            get("dropped"),
            get("unknown")
        );
    }
}

fn shares_row(out: &mut String, label: &str, calls: u64, s: &Shares) {
    let _ = writeln!(
        out,
        "| {label} | {calls} | {:.1}% | {:.1}% | {:.1}% |",
        s.supported_pct, s.supported_or_given_facts_pct, s.blocker_pct
    );
}

/// The markdown summary.
pub fn markdown(audit: &Audit, game_name: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Storyline audit: {game_name}\n");
    let records: u64 = audit.records.values().sum();
    let _ = writeln!(
        out,
        "Plugin `{}`, read whole: {records} records ({} did not decode). Every list and \
         count below is from this one file; the full per-quest detail is in \
         `storyline-audit.json`.\n",
        audit.plugin, audit.front_end.bad_records
    );
    let _ = writeln!(out, "## Method\n");
    for line in &audit.method {
        let _ = writeln!(out, "- {line}");
    }
    let _ = writeln!(out, "\nThe classes:\n");
    for c in &audit.classes {
        let _ = writeln!(out, "- **{}**: {}.", c.name, c.definition);
    }
    let _ = writeln!(
        out,
        "\nAnd at the report level:\n\n- **{}**: {}.",
        cosmetic::NAME,
        audit.cosmetic_noop.definition
    );

    let l = &audit.engine_limits;
    let _ = writeln!(out, "\n## Headline\n");
    let _ = writeln!(out, "| What | Count |\n|---|---:|");
    let vars: u64 = audit.quests.iter().map(|q| q.variables.len() as u64).sum();
    let quest_infos: u64 = audit.quests.iter().map(|q| u64::from(q.infos)).sum();
    for (label, n) in [
        ("Quests", l.quests),
        ("Quest stages", l.quest_stages),
        (
            "Stage log entries",
            audit
                .quests
                .iter()
                .map(|q| u64::from(q.stage_entries))
                .sum(),
        ),
        ("Quest objectives", l.quest_objectives),
        ("Quest script variables", vars),
        ("INFOs belonging to a quest", quest_infos),
        ("Script calls (whole plugin)", audit.scripts.calls),
        (
            "Of them, cosmetic no-ops (cosmetic_noop)",
            audit.cosmetic_noop.calls,
        ),
        ("Condition terms (whole plugin)", audit.conditions.calls),
        ("Scripts compiled", audit.front_end.scripts),
        ("Distinct lowering probes", audit.front_end.probes),
    ] {
        let _ = writeln!(out, "| {label} | {n} |");
    }
    let _ = writeln!(
        out,
        "\n| | Total | Supported | Supported given facts | Fallback | Dropped | Unknown |"
    );
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|");
    class_row(&mut out, "Script", &audit.scripts);
    class_row(&mut out, "Condition", &audit.conditions);
    let _ = writeln!(
        out,
        "\nA distinct function counts under the class most of its calls have."
    );
    let _ = writeln!(
        out,
        "\nRaw and gameplay-effective support. The gameplay-effective row leaves the {} \
         {} calls out of the denominator.\n",
        audit.cosmetic_noop.calls,
        cosmetic::NAME
    );
    let _ = writeln!(
        out,
        "| | Calls | Supported | Supported + given facts | Fallback, dropped, unknown |\n|---|---:|---:|---:|---:|"
    );
    shares_row(
        &mut out,
        "Script calls, raw",
        audit.scripts.calls,
        &audit.scripts.shares,
    );
    if let Some(g) = &audit.scripts.gameplay {
        shares_row(
            &mut out,
            "Script calls, gameplay-effective",
            g.calls,
            &g.shares,
        );
    }
    shares_row(
        &mut out,
        "Condition terms",
        audit.conditions.calls,
        &audit.conditions.shares,
    );

    blockers(&mut out, "Script function", &audit.scripts);
    cosmetic_table(&mut out, &audit.cosmetic_noop);
    blockers(&mut out, "Condition function", &audit.conditions);

    let f = &audit.front_end;
    let _ = writeln!(out, "\n## What the front end could not read\n");
    let _ = writeln!(
        out,
        "- {} of {} scripts have an error diagnostic; {} statements did not parse (their \
         calls are not counted).",
        f.scripts_with_errors, f.scripts, f.unparsed_statements
    );
    let _ = writeln!(
        out,
        "- {} bare names in expressions resolve to nothing: unknown functions without \
         arguments, or misspelt variables. They are not counted as calls. Commonest: {}.",
        f.unresolved_names,
        f.unresolved_top
            .iter()
            .take(10)
            .map(|(n, c)| format!("`{n}` ({c})"))
            .collect::<Vec<_>>()
            .join(", ")
    );

    let _ = writeln!(out, "\n## Creature skeletons\n");
    let _ = writeln!(
        out,
        "{} distinct skeletons over {} creature records. A creature whose model comes from a \
         leveled template list, and each placement of it, counts once for every skeleton the \
         list can give (the via columns).\n",
        audit.creature_skeletons.len(),
        l.creature_records
    );
    let _ = writeln!(
        out,
        "| Skeleton | Creatures | Via template lists | Placed | Placed via leveled lists | Quests |\n|---|---:|---:|---:|---:|---:|"
    );
    for s in &audit.creature_skeletons {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} |",
            cell(&s.path),
            s.creatures,
            s.creatures_via_template,
            s.placed,
            s.placed_via_leveled,
            s.quests
        );
    }

    let _ = writeln!(out, "\n## Worldspaces\n");
    let _ = writeln!(
        out,
        "| Worldspace | Grid cells | Cells with references | References | Persistent | Map markers | Interior clusters |"
    );
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|");
    for w in &audit.worldspaces {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            cell(w.editor_id.as_deref().unwrap_or(&w.form)),
            w.cells,
            w.cells_with_references,
            w.references,
            w.persistent_references,
            w.map_markers,
            w.interior_clusters
        );
    }

    let i = &audit.interiors;
    let _ = writeln!(out, "\n## Interior clusters\n");
    let _ = writeln!(
        out,
        "{} interior cells in {} clusters joined by teleport doors ({} of one cell; {} with \
         no door to a worldspace). {} teleport doors read, {} with a destination that is not \
         in the plugin. Each cluster hangs off the map marker nearest any of its doors to a \
         worldspace.\n",
        i.cells,
        i.clusters,
        i.single_cell_clusters,
        i.isolated_clusters,
        i.teleport_doors,
        i.unresolved_doors
    );
    let _ = writeln!(
        out,
        "| Worldspace | Map marker | Clusters | Cells |\n|---|---|---:|---:|"
    );
    for a in i.anchors.iter().take(40) {
        let name = |r: &Option<super::model::FormRef>, none: &str| {
            r.as_ref().map_or(none.to_owned(), |r| {
                r.editor_id.clone().unwrap_or_else(|| r.form.clone())
            })
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} |",
            cell(&name(&a.worldspace, "(no door out)")),
            cell(&name(&a.marker, "-")),
            a.clusters,
            a.cells
        );
    }
    if i.anchors.len() > 40 {
        let _ = writeln!(
            out,
            "\n{} more groups in `interiors.anchors` in the JSON.",
            i.anchors.len() - 40
        );
    }

    let _ = writeln!(out, "\n## Engine limits (raw totals)\n");
    let _ = writeln!(out, "| What | Total |\n|---|---:|");
    let mut rows: Vec<(String, u64)> = vec![
        ("Exterior grid cells".into(), l.exterior_cells),
        (
            "Exterior cells with references".into(),
            l.exterior_cells_with_references,
        ),
        ("Interior cells".into(), l.interior_cells),
        ("Interior clusters".into(), l.interior_clusters),
        (
            "Maps, one per used exterior cell and per interior".into(),
            l.maps_one_per_cell,
        ),
    ];
    for (k, v) in &l.script_records {
        rows.push((format!("Script records: {k}"), *v));
    }
    for (k, v) in &l.embedded_scripts {
        rows.push((format!("Embedded scripts: {k}"), *v));
    }
    for (k, v) in &l.globals {
        rows.push((format!("Globals the lowering would create: {k}"), *v));
    }
    rows.push((
        "Globals the lowering would create: total".into(),
        l.globals_total,
    ));
    rows.extend([
        ("Quests".into(), l.quests),
        ("Quest stages".into(), l.quest_stages),
        ("Quest objectives".into(), l.quest_objectives),
        ("Dialogue topics".into(), l.dialogue_topics),
        ("Dialogue INFOs".into(), l.dialogue_infos),
        ("Dialogue response lines".into(), l.dialogue_lines),
    ]);
    for (k, v) in &l.items {
        rows.push((format!("Items: {k}"), *v));
    }
    rows.extend([
        ("Items: total".into(), l.items_total),
        ("NPC records".into(), l.npc_records),
        ("Creature records".into(), l.creature_records),
        ("Factions".into(), l.factions),
        ("Placed references".into(), l.placed_references),
        ("Placed NPCs".into(), l.placed_npcs),
        ("Placed creatures".into(), l.placed_creatures),
        ("Terminals".into(), l.terminals),
        ("Notes".into(), l.notes),
        ("Messages".into(), l.messages),
    ]);
    for (label, n) in rows {
        let _ = writeln!(out, "| {label} | {n} |");
    }

    let _ = writeln!(out, "\n## Quests\n");
    let _ = writeln!(
        out,
        "One row per quest. Script calls cover the quest script, its stage result scripts \
         and its INFOs' result scripts; condition terms the quest's, its stage entries', its \
         objective targets' and its INFOs' conditions. Supported counts both supported \
         classes. Cosmetic is the quest's cosmetic_noop script calls; the script Supported \
         share and Blocked count leave them out, and so does the top blocker.\n"
    );
    let _ = writeln!(
        out,
        "| Quest | Form | Pri | Stages | Obj | Vars | INFOs | Calls | Cosmetic | Supported | Blocked | Terms | Supported | Blocked | Top blocker |"
    );
    let _ = writeln!(
        out,
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|"
    );
    for q in &audit.quests {
        let sum = |m: &std::collections::BTreeMap<String, u64>, names: &[&str]| -> u64 {
            names.iter().map(|n| m.get(*n).copied().unwrap_or(0)).sum()
        };
        let calls: u64 = q.script_classes.values().sum();
        let terms: u64 = q.condition_classes.values().sum();
        let ok = ["supported", "supported_given_facts"];
        let bad = ["fallback", "dropped", "unknown"];
        let top = q
            .functions
            .iter()
            .filter(|f| bad.contains(&f.class.as_str()) && !f.cosmetic_noop)
            .max_by(|a, b| a.calls.cmp(&b.calls).then(b.name.cmp(&a.name)))
            .map_or_else(String::new, |f| {
                format!("{} ({} {}, {})", f.name, f.kind, f.class, f.calls)
            });
        // Cosmetic calls are all in blocker classes.
        let cosmetic = q.script_cosmetic_noop;
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            cell(q.editor_id.as_deref().unwrap_or("-")),
            q.form,
            q.priority,
            q.stages.len(),
            q.objectives.len(),
            q.variables.len(),
            q.infos,
            calls,
            cosmetic,
            pct(sum(&q.script_classes, &ok), calls - cosmetic),
            sum(&q.script_classes, &bad) - cosmetic,
            terms,
            pct(sum(&q.condition_classes, &ok), terms),
            sum(&q.condition_classes, &bad),
            cell(&top)
        );
    }
    out
}
