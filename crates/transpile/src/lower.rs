//! The lowering (spec 10, task T8): a [`Module`] to the files of the layer,
//! the map attachments, the manifest rows and the report's counts.
//!
//! [`lower`] is the contract's entry point (files and diagnostics only);
//! [`lower_layer`] takes the facts the module does not carry
//! ([`LowerFacts`]: placement index, PIDs, the scripts of non-actor bases,
//! locks, game settings) and returns the plan as well.
//!
//! Pure and deterministic: no clock, no path, no hash-map order reaches
//! the output; programs are generated one by one in row order.

use std::collections::BTreeMap;

use emit::map::{ObjectScript, ScriptAttachment, ScriptSite};

use crate::codegen::{self, Ctx, Program};
use crate::diag::{Category, Diag};
use crate::error::TranspileError;
use crate::ir::{BaseFiles, Lowered, Module, PlacedKind, SimConfig};
use crate::lowered::{
    Counts, GlobalScriptRow, HookRow, LeveledPlan, LowerFacts, LowerOutput, LoweredPlan, MapPlan,
    Outcome, ProgramPlan, ScriptRowPlan, SectionCounts, Summary,
};
use crate::numbering::{self, ProgramKey, object_key};
use crate::tables;

/// The dispatcher's repeat, in steps (spec 5.11).
pub const DISPATCHER_REPEAT: u32 = 6;
/// The item watcher's repeat, in steps (contracts 11.12): as the
/// dispatcher's.
pub const ITEM_WATCH_REPEAT: u32 = 6;
/// The shared bark programs' repeat, in steps (contracts 14.28): a request
/// waits at most this long.
pub const BARK_REPEAT: u32 = 6;

/// Lowers a module with no facts beyond it: the programs and tables it
/// alone determines. Nothing is attached to a map (no placement index).
///
/// # Errors
///
/// When a base file does not parse, or a table cannot hold what the
/// module asks for (an id the base already holds).
pub fn lower(
    module: &Module,
    base: &BaseFiles,
    config: &SimConfig,
) -> Result<Lowered, TranspileError> {
    lower_layer(module, &LowerFacts::default(), base, config).map(|out| out.lowered)
}

fn failed(message: String) -> TranspileError {
    TranspileError::Slice(format!("lowering: {message}"))
}

fn merge(into: &mut SectionCounts, from: &SectionCounts) {
    into.compiled += from.compiled;
    into.folded += from.folded;
    into.dropped += from.dropped;
    into.fallback += from.fallback;
    for (reason, r) in &from.reasons {
        let entry = into.reasons.entry(reason.clone()).or_default();
        entry.count += r.count;
        for owner in &r.owners {
            if entry.owners.len() < crate::lowered::Reason::OWNERS && !entry.owners.contains(owner)
            {
                entry.owners.push(owner.clone());
            }
        }
    }
}

fn merge_counts(into: &mut Counts, from: &Counts) {
    merge(&mut into.dialogue, &from.dialogue);
    merge(&mut into.scripts, &from.scripts);
    merge(&mut into.quests, &from.quests);
    merge(&mut into.state, &from.state);
    merge(&mut into.terminals, &from.terminals);
    merge(&mut into.packages, &from.packages);
}

/// Lowers a module with the facts of the placement and the plugin.
///
/// # Errors
///
/// As [`lower`].
pub fn lower_layer(
    module: &Module,
    facts: &LowerFacts,
    base: &BaseFiles,
    config: &SimConfig,
) -> Result<LowerOutput, TranspileError> {
    let mut diagnostics: Vec<Diag> = Vec::new();
    if config.sfall {
        diagnostics.push(Diag::note(
            Category::IgnoredFlag,
            "sfall mode asked for; Pass 2 emits plain Fallout 2 words only",
        ));
    }
    let numbers = numbering::number(module, facts, base, &mut diagnostics).map_err(failed)?;
    let mut ctx = Ctx::new(module, &numbers, facts);
    ctx.units_per_hex = config.units_per_hex_or_default().round() as i32;
    ctx.units_by_map = numbers
        .maps
        .keys()
        .map(|stem| (stem.clone(), config.units_per_hex_on(stem).round() as i32))
        .collect();

    for held in &ctx.held_back {
        let name = module.scripts.get(&held.script);
        let name = name.map_or_else(String::new, |s| s.editor_id.clone());
        let some: Vec<&str> = held.missing.iter().take(3).map(|b| b.as_str()).collect();
        diagnostics.push(Diag::warning(
            Category::HeldBack,
            format!(
                "{name} makes nobody at the places its variables hold ({} calls): {} of its {} \
                 kinds of people have no prototype (first: {})",
                held.calls.len(),
                held.missing.len(),
                held.kinds,
                some.join(", ")
            ),
        ));
    }

    // The layer's message boxes with buttons, as readers.
    let (message_readers, message_book) = codegen::message_book(module, &numbers);
    ctx.message_readers = message_readers;

    // A program that cannot be compiled falls back alone (counted, named):
    // the rest of the layer is written.
    let mut programs: Vec<Program> = Vec::with_capacity(numbers.programs.len());
    let mut fallbacks = Vec::new();
    for number in &numbers.programs {
        match codegen::program(&ctx, number) {
            Ok(program) => programs.push(program),
            Err(why) => {
                fallbacks.push(crate::lowered::ProgramFallback {
                    stem: number.stem.clone(),
                    kind: number.key.kind(),
                    owner: number.key.owner(),
                    reason: why.clone(),
                });
                programs.push(codegen::fallback_program(number, &why).map_err(failed)?);
            }
        }
    }

    let mut counts = Counts::default();
    for program in &programs {
        merge_counts(&mut counts, &program.counts);
        diagnostics.extend(program.diagnostics.iter().cloned());
    }
    count_static(module, facts, &mut counts);

    let ship_list = facts.script_rows == crate::lowered::ScriptRows::List;
    let tables = tables::build(module, &numbers, &programs, base, ship_list).map_err(failed)?;
    let script_rows = if ship_list {
        Vec::new()
    } else {
        programs
            .iter()
            .map(|p| ScriptRowPlan {
                file: format!("{}.int", p.stem),
                index: p.row,
                local_vars: p.local_vars,
            })
            .collect()
    };
    diagnostics.extend(tables.diagnostics.iter().cloned());
    let mut files = tables.files;
    // The readers (the `sim` stage registers them, with their text).
    let mut readers = Vec::new();
    let mut reader_notes = Vec::new();
    for book in programs
        .iter()
        .filter_map(|p| p.book.as_ref())
        .chain(std::iter::once(&message_book))
    {
        readers.extend(book.readers.iter().cloned());
        reader_notes.extend(book.notes.iter().cloned());
    }
    readers.sort_by(|a, b| a.id.cmp(&b.id));
    reader_notes.sort();
    let mut sources = BTreeMap::new();
    for program in &programs {
        files.insert(
            format!("scripts/{}.int", program.stem),
            program.bytes.clone(),
        );
        sources.insert(program.stem.clone(), program.source.clone());
    }

    // Map attachments (spec 10.4).
    let mut maps: BTreeMap<String, MapPlan> = BTreeMap::new();
    for (stem, number) in &numbers.maps {
        maps.insert(
            stem.clone(),
            MapPlan {
                map: stem.clone(),
                map_number: *number,
                map_script: numbers
                    .program(&ProgramKey::Map(stem.clone()))
                    .map(|p| p.row),
                attachments: Vec::new(),
                low: Vec::new(),
            },
        );
    }
    // The steps in front of the doors with a script of their own, one hex
    // wider than their hexes, as a trigger volume.
    for (door, gate) in module.gates.iter().filter(|(_, gate)| gate.by_step) {
        let map = facts.placement.of_reference(door).find(|o| !o.presence);
        let program = numbers.program(&ProgramKey::Step(door.clone()));
        let (Some(object), Some(program), Some(first)) = (map, program, gate.grids.first()) else {
            continue;
        };
        let reach = gate
            .grids
            .iter()
            .map(|g| crate::gates::steps_apart(first.hex, g.hex));
        if let Some(plan) = maps.get_mut(&object.map) {
            plan.attachments.push(ScriptAttachment {
                site: ScriptSite::Spatial {
                    hex: first.hex as i32,
                    elevation: first.elevation,
                    radius: codegen::trigger_reach(reach.max().unwrap_or(0)),
                },
                script_index: program.row,
                local_vars: programs
                    .iter()
                    .find(|p| p.row == program.row)
                    .map_or(0, |p| p.local_vars),
            });
        }
    }
    let mut placement = facts.placement.clone();
    placement.sort();
    let row_of =
        |key: &ProgramKey| -> Option<&Program> { numbers.by_key.get(key).map(|&i| &programs[i]) };
    for object in &placement.objects {
        // A trigger volume: a spatial script one hex wider than the
        // volume, so that the step out of it is seen (spec 5.7).
        if let Some(radius) = object.trigger {
            let program = object_key(module, facts, object).as_ref().and_then(&row_of);
            if let (Some(program), Some(plan)) = (program, maps.get_mut(&object.map)) {
                plan.attachments.push(ScriptAttachment {
                    site: ScriptSite::Spatial {
                        hex: object.hex as i32,
                        elevation: object.elevation,
                        radius: codegen::trigger_reach(radius),
                    },
                    script_index: program.row,
                    local_vars: program.local_vars,
                });
                // Its further storeys tell that program to look.
                for elevation in &object.trigger_storeys {
                    let volume = object.reference.clone().map(|r| (r, *elevation));
                    let key = volume.map(|(r, e)| ProgramKey::Storey(r, e));
                    if let Some(program) = key.as_ref().and_then(&row_of) {
                        plan.attachments.push(ScriptAttachment {
                            site: ScriptSite::Spatial {
                                hex: object.hex as i32,
                                elevation: *elevation,
                                radius: codegen::trigger_reach(radius),
                            },
                            script_index: program.row,
                            local_vars: program.local_vars,
                        });
                    }
                }
            }
            continue;
        }
        let key = if object.kind == PlacedKind::Critter {
            object
                .base
                .clone()
                .map(ProgramKey::Critter)
                .filter(|k| numbers.by_key.contains_key(k))
        } else {
            object_key(module, facts, object)
        };
        let Some(key) = key else {
            continue;
        };
        let Some(program) = row_of(&key) else {
            continue;
        };
        let Some(id) = object.object_id else {
            diagnostics.push(
                Diag::warning(
                    Category::RefOutsideSlice,
                    format!(
                        "a placed object of {} on {} has no object id; no script attached",
                        key.owner(),
                        object.map
                    ),
                )
                .about(object.map.clone()),
            );
            continue;
        };
        let kind = if object.kind == PlacedKind::Critter {
            ObjectScript::Critter
        } else {
            ObjectScript::Item
        };
        if let Some(plan) = maps.get_mut(&object.map) {
            // Around a mine, its program also sees who comes near.
            if let (ProgramKey::Mine(mines), true) = (&key, object.hex > 0) {
                plan.attachments.push(ScriptAttachment {
                    site: ScriptSite::Spatial {
                        hex: object.hex as i32,
                        elevation: object.elevation,
                        radius: mines.mine.reach as i32,
                    },
                    script_index: program.row,
                    local_vars: program.local_vars,
                });
            }
            // Around a thing that notices a step, a program of its own.
            let tread = object.reference.as_ref().filter(|_| !object.presence);
            let tread = tread.and_then(|r| Some((r, facts.treads.get(r)?)));
            if let Some((reference, tread)) = tread
                && let Some(around) = row_of(&ProgramKey::Tread(reference.clone()))
            {
                plan.attachments.push(ScriptAttachment {
                    site: ScriptSite::Spatial {
                        hex: object.hex as i32,
                        elevation: object.elevation,
                        radius: codegen::trigger_reach(tread.radius),
                    },
                    script_index: around.row,
                    local_vars: around.local_vars,
                });
                plan.low.extend(tread.low.then_some(id));
            }
            plan.attachments.push(ScriptAttachment {
                site: ScriptSite::Object { id, kind },
                script_index: program.row,
                local_vars: program.local_vars,
            });
        }
    }

    let dispatcher = numbers.program(&ProgramKey::Dispatcher);
    let mut global_scripts: Vec<GlobalScriptRow> = dispatcher
        .map(|p| {
            vec![GlobalScriptRow {
                file: format!("{}.int", p.stem),
                repeat: DISPATCHER_REPEAT,
                kind: 0,
            }]
        })
        .unwrap_or_default();
    // The item watcher (contracts 11.12), after the dispatcher's row.
    if let Some(p) = numbers.program(&ProgramKey::ItemWatch) {
        global_scripts.push(GlobalScriptRow {
            file: format!("{}.int", p.stem),
            repeat: ITEM_WATCH_REPEAT,
            kind: 0,
        });
    }
    // What a fight is about, for those who help, what holds the creatures
    // that cannot move, who shoots, and the shots through gas: they have
    // nothing to repeat.
    let help = numbers.program(&ProgramKey::Help);
    let hold = numbers.program(&ProgramKey::Hold);
    let aim = numbers.program(&ProgramKey::Aim);
    let shots = numbers.program(&ProgramKey::Shots);
    for p in [help, hold, aim, shots].into_iter().flatten() {
        global_scripts.push(GlobalScriptRow {
            file: format!("{}.int", p.stem),
            repeat: 0,
            kind: 0,
        });
    }
    // The shared bark programs.
    for p in &numbers.programs {
        if matches!(p.key, ProgramKey::Barks(_)) {
            global_scripts.push(GlobalScriptRow {
                file: format!("{}.int", p.stem),
                repeat: BARK_REPEAT,
                kind: 0,
            });
        }
    }
    let mut hooks = dispatcher
        .map(|p| {
            vec![HookRow {
                point: "HOOK_GAMEMODECHANGE".to_owned(),
                file: format!("{}.int", p.stem),
                procedure: "mode_changed".to_owned(),
            }]
        })
        .unwrap_or_default();
    // The item watcher's hooks, each when it has the procedure.
    if let Some(p) = programs.iter().find(|p| p.key == ProgramKey::ItemWatch) {
        use crate::item_events as items;
        for (point, procedure) in [
            (items::USE_HOOK, items::ITEM_USED),
            (items::TREAT_HOOK, items::LIMB_USED),
            (items::REST_HOOK, items::RESTED),
            (items::HIT_HOOK, items::AIDED_HIT),
        ] {
            if p.procedures.iter().any(|n| n == procedure) {
                hooks.push(HookRow {
                    point: point.to_owned(),
                    file: format!("{}.int", p.stem),
                    procedure: procedure.to_owned(),
                });
            }
        }
    }

    if let Some(p) = help {
        for (point, procedure) in [
            (crate::helpers::ROLL_HOOK, crate::helpers::ROLL),
            (crate::helpers::HIT_HOOK, crate::helpers::HIT),
            (crate::helpers::TURN_HOOK, crate::helpers::TURN),
        ] {
            hooks.push(HookRow {
                point: point.to_owned(),
                file: format!("{}.int", p.stem),
                procedure: procedure.to_owned(),
            });
        }
    }
    if let Some(p) = hold {
        for (point, procedure) in [
            (crate::immobile::TURN_HOOK, crate::immobile::TURN),
            (crate::immobile::HIT_HOOK, crate::immobile::HIT),
        ] {
            hooks.push(HookRow {
                point: point.to_owned(),
                file: format!("{}.int", p.stem),
                procedure: procedure.to_owned(),
            });
        }
    }

    if let Some(p) = aim {
        hooks.push(HookRow {
            point: crate::aim::HOOK.to_owned(),
            file: format!("{}.int", p.stem),
            procedure: crate::aim::CHANCE.to_owned(),
        });
    }
    if let Some(p) = shots {
        hooks.push(HookRow {
            point: crate::shots_near::HOOK.to_owned(),
            file: format!("{}.int", p.stem),
            procedure: crate::shots_near::SHOT.to_owned(),
        });
    }

    let summary = Summary {
        programs: programs.len() as u32,
        rows: programs.len() as u32,
        globals: numbers.globals.len() as u32,
        messages: tables.messages,
        holodisks: tables.holodisks,
        quest_rows: tables.quest_rows,
        text_changes: tables.text_changes,
    };
    let plan = LoweredPlan {
        programs: programs
            .iter()
            .map(|p| ProgramPlan {
                stem: p.stem.clone(),
                row: p.row,
                kind: p.key.kind(),
                owner: p.key.owner(),
                editor_id: p.editor_id.clone(),
                local_vars: p.local_vars,
                procedures: p.procedures.clone(),
                messages: !p.messages.is_empty(),
                size: p.size.clone(),
            })
            .collect(),
        maps: maps.into_values().collect(),
        global_scripts,
        hooks,
        script_rows,
        readers,
        reader_notes,
        leveled: module
            .leveled
            .iter()
            .map(|(list, items)| LeveledPlan {
                list: list.clone(),
                items: items
                    .iter()
                    .map(|(item, n)| (item.clone(), *n, numbers.pids.get(item).copied()))
                    .collect(),
            })
            .collect(),
        counts,
        summary,
        sources,
        fallbacks,
    };
    diagnostics.sort();
    diagnostics.dedup();
    Ok(LowerOutput {
        lowered: Lowered { files, diagnostics },
        plan,
    })
}

/// Counts what no program counts: group children and notes.
fn count_static(module: &Module, facts: &LowerFacts, counts: &mut Counts) {
    for group in module.groups.values() {
        for (child, _) in &group.children {
            let placed = facts.placement.of_reference(child).next();
            let owner = child.to_string();
            match placed {
                Some(o) if o.pid.is_some() || o.kind == PlacedKind::Critter => {
                    counts.state.count(Outcome::Compiled, "", &owner);
                }
                Some(_) => counts.state.count(
                    Outcome::Dropped,
                    "group child placed with no PID in the index",
                    &owner,
                ),
                None => counts.state.count(
                    Outcome::Dropped,
                    "group child not placed (the map stage leaves disabled children out until T7)",
                    &owner,
                ),
            }
        }
    }
    for note in module.notes.values() {
        counts
            .terminals
            .count(Outcome::Compiled, "", &note.id.form.to_string());
    }
}
