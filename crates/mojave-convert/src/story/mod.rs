//! `mojave-convert test-story` (contracts 13): a layer built logic-only
//! (`crate::logic_only`), or an existing build, played headless in the
//! engine through a declarative scenario, with a pass/fail checklist.
//!
//! - [`scenario`]: the scenario file and its strict parser;
//! - [`index`]: the build's names (`story-index.json`);
//! - [`plan`]: the scenario compiled to the engine's input log, the state
//!   probe's spec and each step's check (pure);
//! - [`play`]: the steps that play a screen by what it shows, while the
//!   engine runs;
//! - [`engine`]: the run directory and the headless replay;
//! - [`evidence`]: the engine's stderr read back, and the checklist.
//!
//! **How the engine is driven.** One headless replay (`--replay-inputs`)
//! of a whole new game (`--game --sfall`, the enhanced preset): the start
//! movies skipped, New Game, a premade, the game starting on the scenario's
//! map (`StartingMap` of a start layer's `ddraw.ini`). Steps are the
//! engine's own logged input records: the autoplay agent's actions (walk,
//! use, talk, look, a dialogue option, a reader entry, Esc, a town map
//! entrance, a world map travel), which the engine carries out through the
//! rules its interface uses, debug commands for setup (teleports, map
//! transitions, items, globals), keys, and a click on the town map's
//! Town/World button.
//!
//! **How it is observed.** A replay keeps its saves in memory, so no saved
//! game can be read. A generated manifest-scripting layer (`story-probe`,
//! SPEC-024a) puts a program on the key-press hook (`emit::probe`): at each
//! checkpoint the log presses F8 and the program writes the player's map,
//! elevation and hex, every global, item count and skill an assertion
//! needs to the mod log, which the engine prints on stderr, the world map
//! areas' known state and the current map's area, and the objects an
//! `assert_visible` looks up by id (their flags, elevation and hex, with
//! sfall's object words). It also sets the skills a `set_skill` step asks
//! for, gives the experience of a `give_xp` step (`give_exp_points`),
//! marks known the world map areas a `set_area_known` step names
//! (`mark_area_known`, act-boundary state), puts on or takes off the items
//! an `equip_item` or `unequip_item` step names (`wield_obj_critter`,
//! sfall's `unwield_slot`: what a script can do, since no agent action
//! equips), and reads the slot of each item an `assert_equipped` names
//! (`critter_inven_obj`). Refusals, world diagnostics,
//! debug-command outcomes and map loads come from the same stderr.

pub mod engine;
pub mod evidence;
pub mod index;
pub mod plan;
pub mod play;
pub mod scenario;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{ConvertError, Inputs};
use crate::source::Install;

/// What `test-story` is asked.
#[derive(Debug, Clone)]
pub struct StoryOptions {
    pub layer: PathBuf,
    pub scenario: PathBuf,
    pub engine: PathBuf,
    pub install: Install,
    pub f2: PathBuf,
    pub out: PathBuf,
    /// An existing build to test instead of a logic-only build.
    pub built: Option<PathBuf>,
    pub jobs: usize,
    pub standalone: bool,
    pub timeout: Duration,
    /// Keep a cached simulation stage instead of running it again.
    pub keep_sim: bool,
}

/// What a run gave.
#[derive(Debug, Clone)]
pub struct StoryOutcome {
    pub name: String,
    pub rows: Vec<evidence::Row>,
    pub table: String,
    pub failed: usize,
    pub build_seconds: f64,
    pub run_seconds: f64,
    pub evidence_dir: PathBuf,
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// Builds the layer logic-only into `out` (or takes `built`), then runs
/// the scenario. A failed assertion is in the outcome; an error is a build
/// or engine that could not run, or a scenario that does not parse or
/// resolve.
pub fn run(options: &StoryOptions) -> Result<StoryOutcome, String> {
    let text = std::fs::read_to_string(&options.scenario).map_err(io(&options.scenario))?;
    let scenario =
        scenario::parse(&text).map_err(|e| format!("{}: {e}", options.scenario.display()))?;
    let build_started = Instant::now();
    let build_dir = match &options.built {
        Some(dir) => {
            if !dir
                .join("mods")
                .join("mojave")
                .join("vault-mod.toml")
                .is_file()
            {
                return Err(format!(
                    "{}: no mods/mojave layer (not a build)",
                    dir.display()
                ));
            }
            dir.clone()
        }
        None => {
            build_logic_only(options).map_err(|e| e.to_string())?;
            options.out.clone()
        }
    };
    let build_seconds = build_started.elapsed().as_secs_f64();
    let run_started = Instant::now();
    let index = index::StoryIndex::build(&build_dir, &options.f2)?;
    std::fs::create_dir_all(&options.out).map_err(io(&options.out))?;
    let index_path = options.out.join(index::FILE_NAME);
    let json = serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?;
    std::fs::write(&index_path, json + "\n").map_err(io(&index_path))?;
    let slug: String = scenario
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dir = options.out.join("story").join(&slug);
    let run_dir = dir.join("run");
    std::fs::create_dir_all(&run_dir).map_err(io(&run_dir))?;
    // The stack needs the probe's bytes, the probe the plan: plan once
    // without the stack to learn the probe, then again with it.
    // Every probe also reads the quest stages, objectives and ending
    // slides' globals, for `stages.json` (parity plan P0.2).
    let watch = evidence::StageWatch::read(&index, &build_dir.join("mods").join("mojave"));
    let first = plan::compile(&scenario, &index, &[])?;
    let mut probe_spec = first.probe;
    let left_out = watch.extend_probe(&mut probe_spec);
    let probe = emit::probe::probe_program(&probe_spec).map_err(|e| e.to_string())?;
    // Steps played live look at the screens through a program of their own.
    let look_spec = emit::look::LookSpec {
        steps: first.live.iter().map(|s| s.play.group()).collect(),
        barter: first
            .live
            .iter()
            .any(|s| matches!(s.play, play::Play::Barter { .. })),
        vitals: first.live.iter().any(|s| {
            matches!(
                s.play,
                play::Play::UseItem {
                    only_below: Some(_),
                    ..
                } | play::Play::UseItem {
                    if_injured: true,
                    ..
                }
            )
        }),
        fight: first
            .live
            .iter()
            .any(|s| matches!(s.play, play::Play::Fight { .. })),
    };
    let look = match first.live.is_empty() {
        true => None,
        false => Some(emit::look::look_program(&look_spec).map_err(|e| e.to_string())?),
    };
    let stack = engine::stage(
        &run_dir,
        &build_dir.join("mods").join("mojave"),
        &scenario
            .start_map
            .clone()
            .unwrap_or_else(|| index.start_map.clone()),
        &probe,
        look.as_deref().map(|bytes| (bytes, &look_spec)),
        scenario.simulated_health,
    )?;
    let mut plan = plan::compile(&scenario, &index, &stack)?;
    watch.extend_probe(&mut plan.probe);
    let log_path = dir.join("input.jsonl");
    std::fs::write(&log_path, plan.lines.join("\n") + "\n").map_err(io(&log_path))?;
    let source = emit::probe::probe_source(&plan.probe).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("probe.asm"), source).map_err(io(&dir))?;
    let frame = dir.join("final.ppm");
    let launch = engine::Launch {
        engine: &options.engine,
        f2: &options.f2,
        run: &run_dir,
        frame: &frame,
        timeout: options.timeout,
    };
    let mut played = std::collections::BTreeMap::new();
    let mut slices = std::collections::BTreeMap::new();
    // A click may meet a busy player: it is then sent again, live.
    let ran = if plan.live.is_empty() && !plan.lines.iter().any(|l| play::clicks(l)) {
        launch.replay(&log_path)?
    } else {
        let live = launch.play(&plan)?;
        std::fs::write(&log_path, live.lines.join("\n") + "\n").map_err(io(&log_path))?;
        for (id, _, _) in plan.steps.iter_mut().filter_map(|s| s.fight.as_mut()) {
            *id = live.renumbered.get(id).copied().unwrap_or(*id);
        }
        for step in plan.steps.iter_mut() {
            for id in step
                .command
                .iter_mut()
                .chain(&mut step.bots)
                .chain(&mut step.alive)
                .chain(&mut step.open_query)
            {
                *id = live.renumbered.get(id).copied().unwrap_or(*id);
            }
        }
        plan.elapsed_ms = live.elapsed_ms;
        played = live.played;
        slices = live.slices;
        live.ran
    };
    for name in ["engine.err", "engine.out"] {
        let from = run_dir.join(name);
        let _ = std::fs::rename(&from, dir.join(name));
    }
    if let Ok(bytes) = std::fs::read(&frame) {
        if let Some((rgba, w, h)) = engine::ppm_rgba(&bytes)
            && let Ok(png) = foundry_gallery::encode_png(&rgba, w, h)
        {
            let _ = std::fs::write(dir.join("final.png"), png);
        }
        let _ = std::fs::remove_file(&frame);
    }
    let mut found = evidence::read(&ran.stderr, ran.exit_code, ran.timed_out);
    found.fights = evidence::fights(&ran.stdout);
    found.played = played;
    for step in plan.steps.iter_mut().filter(|s| s.sliced) {
        if let (Some(fight), Some(slices)) = (&mut step.fight, slices.get(&step.number)) {
            fight.0 = evidence::join_slices(&mut found.fights, slices).unwrap_or(0);
        }
    }
    let rows = evidence::evaluate(&plan, &index, &found);
    let mut table = evidence::table(&scenario.name, &rows);
    if scenario.simulated_health {
        let list = evidence::obstacles(&plan, &index, &found);
        table = format!(
            "SIMULATED HEALTH: the hero does not die; this run is not a played run and no \
             checkpoint\n{table}{}",
            evidence::obstacle_table(&list, found.died.is_some())
        );
        std::fs::write(
            dir.join("obstacles.json"),
            serde_json::to_string_pretty(&list).map_err(|e| e.to_string())? + "\n",
        )
        .map_err(io(&dir))?;
    }
    let failed = rows.iter().filter(|r| r.verdict.failed()).count();
    let run_seconds = run_started.elapsed().as_secs_f64();
    let evidence_json = serde_json::json!({
        "scenario": scenario.name,
        "build": if options.built.is_some() { "built" } else { "logic-only" },
        "logic_only": index.logic_only,
        "rows": rows,
        "evidence": found,
        "probes": plan.probes,
    });
    std::fs::write(
        dir.join("evidence.json"),
        serde_json::to_string_pretty(&evidence_json).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(io(&dir))?;
    std::fs::write(dir.join("table.txt"), &table).map_err(io(&dir))?;
    let mut stages = evidence::stage_log(
        &scenario.name,
        &index.game,
        scenario.no_shortcuts,
        &watch,
        &evidence::probe_labels(&plan),
        &found,
    );
    stages.left_out = left_out;
    std::fs::write(
        dir.join(evidence::STAGES_FILE),
        serde_json::to_string_pretty(&stages).map_err(|e| e.to_string())? + "\n",
    )
    .map_err(io(&dir))?;
    let report = format!(
        "# test-story: {}\n\n{}build: {} ({})\n\n```\n{table}```\n\n\
         Engine: exit {}, {:.1} s of replay, {} simulated ms. Evidence: `engine.err` (the \
         engine's log), `evidence.json` (the probes' values and every outcome), `stages.json` \
         (the quest stages, objectives and ending slides at each probe), `input.jsonl` \
         (the input log), `probe.asm` (the probe program), `final.png` (the last frame), \
         `../../story-index.json` (the names).\n",
        scenario.name,
        scenario
            .description
            .as_ref()
            .map_or(String::new(), |d| format!("{d}\n\n")),
        if options.built.is_some() {
            "an existing build"
        } else {
            "logic-only"
        },
        if index.logic_only {
            "marked logic-only"
        } else {
            "rendered"
        },
        ran.exit_code.map_or("none".to_owned(), |c| c.to_string()),
        ran.seconds,
        plan.elapsed_ms,
    );
    std::fs::write(dir.join("story-report.md"), report).map_err(io(&dir))?;
    Ok(StoryOutcome {
        name: scenario.name,
        rows,
        table,
        failed,
        build_seconds,
        run_seconds,
        evidence_dir: dir,
    })
}

/// The logic-only build of `options.layer` into `options.out`: extract,
/// the placeholder critter index, the map stage and the simulation stage
/// (run again unless `keep_sim`).
fn build_logic_only(options: &StoryOptions) -> Result<(), ConvertError> {
    let layer = options.layer.to_string_lossy().into_owned();
    let mut inputs = Inputs::from_args(
        &options.install,
        Some(&layer),
        &options.f2,
        &options.out,
        options.jobs,
    )?;
    inputs.logic_only = true;
    inputs.standalone = options.standalone;
    if inputs.layer_spec().is_none() {
        return Err(ConvertError::stage(
            "test-story",
            format!("{layer}: --layer takes a layer file (`<name>.layer.toml`)"),
        ));
    }
    let summary = crate::pipeline::all(&inputs)?;
    if let Some(report) = summary.sim.as_ref().and_then(|o| o.report.as_ref())
        && let Some(failure) = report.failure()
    {
        return Err(ConvertError::stage("sim", failure));
    }
    let cached = summary.sim.as_ref().is_some_and(|o| o.cached);
    if cached && !options.keep_sim {
        let sim = crate::sim::SimOptions {
            f2: Some(inputs.f2.clone()),
            report_only: false,
            force: true,
            config: inputs.sim.clone(),
        };
        crate::sim::sim(&inputs.out, &sim).map_err(|e| ConvertError::stage("sim", e))?;
    }
    if summary.sim.is_none() {
        return Err(ConvertError::stage(
            "test-story",
            format!("{layer}: the layer has no `sim = true`: nothing to test"),
        ));
    }
    Ok(())
}
