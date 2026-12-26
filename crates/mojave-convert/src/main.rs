//! The mojave-convert command line.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use foundry_render::Backend;
use mojave_convert::{
    ConvertError, GameVariant, Inputs, Install, critters, gallery, map, pipeline, probe, sequence,
    shots, sim, sprites,
};

#[derive(Parser)]
#[command(
    name = "mojave-convert",
    about = "Converts your own Fallout 3 or Fallout: New Vegas install into a Fallout 2 format mod layer.",
    long_about = "Converts your own Fallout 3 or Fallout: New Vegas install into a Fallout 2 format\n\
                  mod layer.\n\n\
                  The source install (--game-dir, or --fo3 / --fnv) and a Fallout 2 install (--f2)\n\
                  are both required. The game is read from the install's master plugin unless\n\
                  --game names it. Nothing is downloaded, and output must stay on the machine\n\
                  that owns the games."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct Common {
    /// The source install directory (or its Data directory): Fallout 3 or
    /// Fallout: New Vegas, told apart by the master plugin it holds.
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    /// A slice, an install or an alias flag for the other game is an error.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// The Fallout 2 install directory (holding master.dat).
    #[arg(long)]
    f2: PathBuf,
    /// Output directory. Keep it outside git.
    #[arg(long)]
    out: PathBuf,
    /// A built-in slice name (goodsprings for New Vegas, springvale for
    /// Fallout 3), or a slice TOML file. Default: the game's built-in one.
    #[arg(long)]
    slice: Option<String>,
    /// Worker threads. Output never depends on this.
    #[arg(long)]
    jobs: Option<usize>,
    /// Calibration TOML (scale, supersampling, lighting). Defaults apply
    /// when absent.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Render path: cpu (same bytes on every machine), gpu, or auto.
    #[arg(long, default_value = "cpu")]
    backend: String,
    /// Draw a one-pixel dark inner edge on sprites.
    #[arg(long)]
    outline: bool,
    /// A rebalance TOML laid over the game's defaults. Default:
    /// rebalance/<game>.toml beside the slice file or above it, else the
    /// built-in tables.
    #[arg(long, value_name = "FILE")]
    rebalance: Option<PathBuf>,
    /// Print what each stage and step took (always written to
    /// <out>/timings.txt).
    #[arg(long)]
    timings: bool,
    /// Where the map stage keeps its cached renders and grounds; several
    /// --out directories may share one. Default: <out>/cache.
    #[arg(long, value_name = "DIR")]
    cache_dir: Option<PathBuf>,
}

/// The critter stage's options; each wins over the slice's key.
#[derive(Args, Default)]
struct CritterArgs {
    /// How many animations a sprite set carries: minimal (default; the
    /// first wave's stand, walk and stills), combat or full.
    #[arg(long, value_name = "LEVEL")]
    animations: Option<String>,
    /// Falls and corpses: ragdoll or game.
    #[arg(long, value_name = "SOURCE")]
    deaths: Option<String>,
    /// Walk travel against the grid: exact, matched or whole_hexes.
    #[arg(long, value_name = "RULE")]
    stride: Option<String>,
    /// How figures are drawn: default or readable.
    #[arg(long, value_name = "LOOK")]
    figure_look: Option<String>,
    /// Render only the actors with this editor id (repeatable).
    #[arg(long, value_name = "EDITOR_ID")]
    only: Vec<String>,
}

impl CritterArgs {
    fn apply(&self, inputs: &mut Inputs) -> Result<(), ConvertError> {
        let bad = |e: String| ConvertError::stage("arguments", format!("--{e}"));
        let settings = &mut inputs.critter;
        if let Some(level) = &self.animations {
            settings.level = Some(
                level
                    .parse::<critters::AnimationLevel>()
                    .map_err(|e| bad(format!("animations {e}")))?,
            );
        }
        if let Some(deaths) = &self.deaths {
            settings.deaths = Some(mojave_convert::config::parse_deaths(deaths).map_err(bad)?);
        }
        if let Some(stride) = &self.stride {
            settings.stride = Some(mojave_convert::config::parse_stride(stride).map_err(bad)?);
        }
        if let Some(look) = &self.figure_look {
            settings.look = Some(mojave_convert::config::parse_look(look).map_err(bad)?);
        }
        settings.only = self.only.clone();
        Ok(())
    }
}

/// How the map stage treats Fallout 2's art lists.
#[derive(Args)]
struct Mode {
    /// Replace Fallout 2's wall and floor-tile lists instead of extending
    /// them (about 4,090 entries each, for demonstration maps). Stock maps
    /// draw the wrong walls and floors while such a layer is mounted.
    #[arg(long)]
    standalone: bool,
    /// The declutter and readability pass: off or readable. Default: the
    /// slice's `[declutter] profile`, else off.
    #[arg(long, value_name = "PROFILE")]
    declutter: Option<String>,
    /// Items, filled containers, locked doors, armed and sided people: on
    /// or off. Default: the slice's `loot`, else off.
    #[arg(long, value_name = "ON|OFF")]
    loot: Option<String>,
    /// On an exterior slice: build every interior its doors lead to (depth
    /// 1) into the same layer, the doors linked both ways.
    #[arg(long)]
    with_interiors: bool,
    /// A readability dial, KEY=VALUE (repeatable; wins over the slice's and
    /// the layer's `[readability]` tables): world_yaw_deg, units_per_hex,
    /// wall_z_scale, lower_level_dim, lower_level_desaturate,
    /// foreground_kerb_narrow, narrow_width_hexes, ground_calm, mark_links.
    #[arg(long, value_name = "KEY=VALUE")]
    readability: Vec<String>,
    /// How static architecture is drawn: tiles (Target A, the default) or
    /// backdrop (Target B). Wins over the slice's and the layer's
    /// `render_target`.
    #[arg(long, value_name = "tiles|backdrop")]
    render_target: Option<String>,
    /// A backdrop setting, KEY=VALUE (repeatable; wins over the `[backdrop]`
    /// tables; needs the backdrop target): chunk_size, ceiling_cut_z (a
    /// height, 0 or off), fade, fade_kerb_z, lower_level_dim,
    /// lower_level_desaturate, ambient_lift, shadow_floor, floor_calm,
    /// clean_descriptions, extended_art.
    #[arg(long, value_name = "KEY=VALUE")]
    backdrop: Vec<String>,
    /// A logic-only build of a layer file (contracts 13): every placed
    /// person, item, door, container, terminal, exit and trigger on a blank
    /// floor with placeholder art, and nothing rendered, for testing quest
    /// logic in the engine (`test-story`). Marked as such; never mixed with
    /// a rendered build.
    #[arg(long)]
    logic_only: bool,
}

impl Common {
    fn inputs_in(&self, mode: &Mode) -> Result<Inputs, ConvertError> {
        let mut inputs = self.inputs()?;
        inputs.standalone = mode.standalone;
        inputs.with_interiors = mode.with_interiors;
        inputs.logic_only = mode.logic_only;
        for text in &mode.readability {
            let one = mojave_convert::readability::ReadabilitySpec::parse_assignment(text)
                .map_err(|e| ConvertError::stage("arguments", e))?;
            inputs.readability_cli = inputs.readability_cli.over(&one);
        }
        // Checked now, before any stage runs.
        mojave_convert::readability::Readability::from_spec(&inputs.readability_cli)
            .map_err(|e| ConvertError::stage("arguments", e))?;
        if let Some(text) = &mode.render_target {
            inputs.render_target_cli = Some(
                text.parse::<mojave_convert::target_b::RenderTarget>()
                    .map_err(|e| {
                        ConvertError::stage("arguments", format!("--render-target: {e}"))
                    })?,
            );
        }
        for text in &mode.backdrop {
            let one = mojave_convert::target_b::BackdropSpec::parse_assignment(text)
                .map_err(|e| ConvertError::stage("arguments", e))?;
            inputs.backdrop_cli = inputs.backdrop_cli.over(&one);
        }
        mojave_convert::target_b::Backdrop::from_spec(&inputs.backdrop_cli)
            .map_err(|e| ConvertError::stage("arguments", e))?;
        // The settings themselves, with the flags over each map's own, are
        // checked by `Inputs::check_mode`, which every stage that builds
        // maps (and `estimate`) calls before it starts.
        if let Some(name) = &mode.declutter {
            if !mojave_convert::declutter::PROFILES.contains(&name.as_str()) {
                return Err(ConvertError::stage(
                    "arguments",
                    format!(
                        "--declutter {name}: expected one of {}",
                        mojave_convert::declutter::PROFILES.join(", ")
                    ),
                ));
            }
            inputs.declutter = Some(name.clone());
        }
        inputs.loot = match mode.loot.as_deref() {
            None => None,
            Some("on") => Some(true),
            Some("off") => Some(false),
            Some(other) => {
                return Err(ConvertError::stage(
                    "arguments",
                    format!("--loot {other}: expected on or off"),
                ));
            }
        };
        Ok(inputs)
    }

    /// The source install, from whichever of --game-dir, --fnv and --fo3
    /// was given, and --game.
    fn install(&self) -> Result<Install, ConvertError> {
        let asked = match &self.game {
            Some(text) => Some(text.parse::<GameVariant>().map_err(|_| {
                ConvertError::stage("arguments", format!("--game {text}: expected fo3 or fnv"))
            })?),
            None => None,
        };
        let install = match (&self.game_dir, &self.fnv, &self.fo3) {
            (Some(dir), None, None) => Install::any(dir, asked),
            (None, Some(dir), None) => Install::new_vegas(dir),
            (None, None, Some(dir)) => Install::fallout3(dir),
            _ => {
                return Err(ConvertError::stage(
                    "arguments",
                    "give exactly one of --game-dir, --fnv and --fo3",
                ));
            }
        };
        if let (Some(asked), Some(fixed)) = (asked, install.game)
            && asked != fixed
        {
            return Err(ConvertError::stage(
                "arguments",
                format!(
                    "{} is a {} install, but --game asks for {}",
                    install.flag,
                    fixed.display_name(),
                    asked.display_name()
                ),
            ));
        }
        Ok(install)
    }

    fn inputs(&self) -> Result<Inputs, ConvertError> {
        self.inputs_for(self.slice.as_deref())
    }

    /// [`Common::inputs_in`] with `slice` instead of `--slice`.
    fn inputs_with(&self, mode: &Mode, slice: Option<&str>) -> Result<Inputs, ConvertError> {
        let base = self.inputs_for(slice)?;
        let mut inputs = self.inputs_in(mode)?;
        inputs.slice = base.slice;
        inputs.layer = base.layer;
        inputs.slice_file = base.slice_file;
        Ok(inputs)
    }

    fn inputs_for(&self, slice: Option<&str>) -> Result<Inputs, ConvertError> {
        let jobs = self
            .jobs
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
        let install = self.install()?;
        let mut inputs = Inputs::from_args(&install, slice, &self.f2, &self.out, jobs)?;
        if let Some(config) = &self.config {
            inputs = inputs.with_calibration_file(config)?;
        }
        inputs.backend = match self.backend.as_str() {
            "cpu" => Backend::Cpu,
            "gpu" => Backend::Gpu,
            "auto" => Backend::Auto,
            other => {
                return Err(ConvertError::stage(
                    "arguments",
                    format!("--backend {other}: expected cpu, gpu or auto"),
                ));
            }
        };
        inputs.outline = self.outline;
        inputs.rebalance = self.rebalance.clone();
        inputs.cache_dir = self.cache_dir.clone();
        Ok(inputs)
    }
}

#[derive(Subcommand)]
enum Command {
    /// Extract the slice to the intermediate directory and write report.md.
    Extract(Common),
    /// Render every prop mesh of the slice to a palettized FRM.
    Sprites(Common),
    /// Render every human appearance of the slice as a critter sprite set.
    Critters {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        animation: CritterArgs,
        /// Instead, write a large picture of this actor (by editor id) to
        /// gallery/actor-<id>.png, for tuning.
        #[arg(long, value_name = "EDITOR_ID")]
        preview: Option<String>,
    },
    /// Build the slice's Fallout 2 map and the mod layer that carries it.
    Map {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        mode: Mode,
    },
    /// Run every stage: extract, sprites, critters, map, gallery.
    All {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        mode: Mode,
        #[command(flatten)]
        animation: CritterArgs,
    },
    /// After extract: the slicer's pre-check of the map window against the
    /// art budget of the chosen mode, in seconds, rendering nothing.
    Estimate {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        mode: Mode,
    },
    /// Screenshots of a converted map, taken by the engine itself, headless.
    Shots(ShotsArgs),
    /// A frame sequence and animated GIF of one walk, taken by the engine.
    Walkthrough(sequence::WalkthroughArgs),
    /// Frames and a GIF of a recorded run (an autoplay log), replayed by
    /// the engine a prefix at a time.
    ReplayFrames(sequence::ReplayFramesArgs),
    /// A contact page of PNG files, each under its label, scaled to fit.
    Contact {
        /// The page to write.
        #[arg(long)]
        out: PathBuf,
        /// A title line.
        #[arg(long)]
        title: Option<String>,
        /// Pictures to a row.
        #[arg(long, default_value_t = 4)]
        columns: u32,
        /// Largest picture area per cell, `WIDTHxHEIGHT` pixels.
        #[arg(long, default_value = "480x270")]
        cell: String,
        /// `LABEL=FILE.png`, or a file alone (labelled by its name).
        pictures: Vec<String>,
    },
    /// A page pairing two runs' map previews (gallery/map-*.png): the
    /// declutter pass before and after.
    BeforeAfter {
        /// The --out directory of the run without the pass.
        #[arg(long)]
        before: PathBuf,
        /// The --out directory of the run with it.
        #[arg(long)]
        after: PathBuf,
        /// The page to write.
        #[arg(long)]
        out: PathBuf,
    },
    /// Write contact sheets of the rendered sprites.
    Gallery {
        #[command(flatten)]
        common: Common,
        /// Keep only sprites whose model path contains this text.
        #[arg(long, default_value = "")]
        filter: String,
    },
    /// The simulation stage (Pass 2): reads a finished --out directory,
    /// compiles dialogue, scripts, quests and packages into the layer
    /// (programs, tables, map script records, manifest rows) and writes
    /// sim-report.md. Needs --f2 for the base copies, unless --report-only.
    Sim {
        /// The --out directory of a finished run (holding mir/ and mods/mojave).
        #[arg(long)]
        out: PathBuf,
        /// The Fallout 2 install directory, for the base copies of
        /// scripts.lst, vault13.gam, quests.txt, holodisk.txt and the shared
        /// message files.
        #[arg(long)]
        f2: Option<PathBuf>,
        /// Build and lower in memory and write only sim-report.md: no
        /// install needed, the layer untouched.
        #[arg(long)]
        report_only: bool,
        /// Run even when the stage's cache key is unchanged.
        #[arg(long)]
        force: bool,
        /// A foundry.toml whose [sim] table sets the build options.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Print what the stage took (always written to <out>/timings.txt).
        #[arg(long)]
        timings: bool,
    },
    /// Read-only checks of the parsers against real files. Prints tallies only.
    #[command(subcommand)]
    Probe(Probe),
    /// A whole-master audit of the storyline: every quest, script, dialogue
    /// line and condition classified by what the transpiler lowers, with the
    /// creature skeletons, worldspaces, interior clusters and engine-limit
    /// totals. Writes <out>/storyline-audit.md and storyline-audit.json. No
    /// Fallout 2 install needed; read-only on the install.
    AuditStory(AuditStoryArgs),
    /// Partition the whole world of the install into one layer (contracts
    /// 14): an area per map marker and enclosed worldspace, a map per
    /// marker window and interior cell, the world map positions; writes
    /// <out>/world.layer.toml, world-plan.json, world-areas.json and
    /// world-report.md, then (unless --plan-only) builds the layer as `all`
    /// does with the same mode flags.
    World {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        mode: Mode,
        /// The world file (`slices/world/<game>.toml`).
        #[arg(long, value_name = "FILE")]
        world: PathBuf,
        /// Build only the areas matching this filter (area name, marker
        /// editor id or form key, worldspace editor id; `*` and `?`
        /// wildcards; repeatable).
        #[arg(long = "areas", value_name = "FILTER")]
        areas: Vec<String>,
        /// Write the plan files only; build nothing.
        #[arg(long)]
        plan_only: bool,
    },
    /// Build a layer logic-only (or take an existing build) and play a
    /// scenario through the headless engine: a pass/fail checklist per
    /// step, written with the raw evidence under <out>/story/<name>/.
    /// Exits non-zero on any failed check or engine error.
    TestStory(TestStoryArgs),
    /// Build an additive optional HD world-map mod layer
    /// (`mods/<game>-hd-worldmap`) with high-resolution `wrldmp00..19.frm`
    /// tiles and (when `--world-out` is given) regional `data/worldmap.txt`
    /// encounters plus self-contained Target B biome encounter arenas.
    HdWorldmap(HdWorldmapArgs),
    /// Populate endgame slideshow art (`art/intrface/<stem>.{frm,pal}`) and
    /// premade character-selection portraits (`combat`/`stealth`/`diplomat`)
    /// into `<out>/mods/mojave/` from `<out>/cache/sim/endgame-slides.json`
    /// (written by `sim`) or an explicit `--manifest`.
    Slides(SlidesArgs),
    /// One-command install (beta B2.7): builds the whole world, runs the
    /// simulation stage, populates endgame slides and premade portraits,
    /// optionally builds the stacked HD world-map + encounters layer, and
    /// writes `<out>/load_order.toml` ready for `vault-platform`.
    Install(InstallArgs),
    /// Build an additive optional `SPEC-025` seamless overland mod layer
    /// (`mods/<game>-overland`) with reciprocal cardinal `[[seamless_edges]]`
    /// tiles, Target B ground backdrops, and linked base-world entrances.
    Overland(OverlandArgs),
    /// Build the optional layer `mods/mojave-source-sounds` of a converted
    /// world: the source game's own weapon sounds in place of Fallout 2's.
    /// It is listed in `load_order.toml` switched off; the engine's launcher
    /// switches it on.
    SourceSounds(SourceSoundsArgs),
    /// The parity scoreboard of a built world (parity plan §3): eleven
    /// dimensions per content file, from the world's own outputs, the
    /// scenario files and the evidence of story runs. Writes
    /// parity-report.md and parity.json beside its sim-report.md.
    Parity(ParityArgs),
}

#[derive(Args)]
struct ParityArgs {
    /// The world: a --out of `world` or `install` (holding mir/,
    /// sim-report.md and mods/mojave).
    world: PathBuf,
    /// The scenario files' directory.
    #[arg(long, default_value = "scripts/story")]
    scenarios: PathBuf,
    /// A directory of story-run evidence (a test-story --out, or a folder
    /// of them; repeatable). Without one, the dimensions that need runs
    /// read as not measured.
    #[arg(long, value_name = "DIR")]
    runs: Vec<PathBuf>,
    /// The main quests per content file (TOML: `[[content]]` with `file`
    /// and `main_quests`). Without it the set is provisional: the
    /// player-visible quests a log entry's next-quest link joins.
    #[arg(long, value_name = "FILE")]
    main_quests: Option<PathBuf>,
    /// Write the report here instead of the world directory.
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,
    /// Skip the walk of the written maps (dimension 8).
    #[arg(long)]
    no_walk: bool,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct InstallArgs {
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// The Fallout 2 install directory (holding master.dat).
    #[arg(long, value_name = "DIR")]
    f2: PathBuf,
    /// Output directory. Keep it outside git.
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
    /// Optional world config TOML (`slices/world/<game>.toml` auto-discovered
    /// by default).
    #[arg(long, value_name = "FILE")]
    world: Option<PathBuf>,
    /// Build a fast logic-only layer (blank floor + placeholder art, full
    /// quests/dialogue/scripts). Omit for a rendered build.
    #[arg(long)]
    logic_only: bool,
    /// Render target for rendered builds: backdrop (default) or tiles.
    #[arg(long, value_name = "tiles|backdrop")]
    render_target: Option<String>,
    /// Also build and mount the optional stacked HD world-map + regional
    /// encounters + Target B biome arenas layer (`mods/<game>-hd-worldmap`).
    #[arg(long)]
    with_hd_worldmap: bool,
    /// Skip writing endgame slides and premade character-selection portraits.
    #[arg(long)]
    skip_slides: bool,
    /// Build only the areas matching this filter (repeatable; useful for fast
    /// regional smoke tests).
    #[arg(long = "areas", value_name = "FILTER")]
    areas: Vec<String>,
    /// Worker threads. Output never depends on this.
    #[arg(long)]
    jobs: Option<usize>,
    /// Render path for rendered builds: cpu (default), gpu, or auto.
    #[arg(long, default_value = "cpu")]
    backend: String,
    /// Shared map render/ground cache directory (default: `<out>/cache`).
    #[arg(long, value_name = "DIR")]
    cache_dir: Option<PathBuf>,
    /// Print stage timings (always written to `<out>/timings.txt`).
    #[arg(long)]
    timings: bool,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct SlidesArgs {
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// Output directory of a converted build (reads
    /// `<out>/cache/sim/endgame-slides.json` by default and writes into
    /// `<out>/mods/mojave/art/intrface/`).
    #[arg(long)]
    out: PathBuf,
    /// Optional Fallout 2 install directory (holding master.dat) to also write
    /// the three premade character-selection portraits quantized to `color.pal`.
    #[arg(long, value_name = "DIR")]
    f2: Option<PathBuf>,
    /// Optional explicit slide manifest JSON file. Default:
    /// `<out>/cache/sim/endgame-slides.json`.
    #[arg(long, value_name = "FILE")]
    manifest: Option<PathBuf>,
    /// Skip writing premade character-selection portraits even when `--f2` is
    /// passed.
    #[arg(long)]
    skip_portraits: bool,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct HdWorldmapArgs {
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// The Fallout 2 install directory (holding master.dat).
    #[arg(long)]
    f2: PathBuf,
    /// Output directory (writes `<out>/mods/<game>-hd-worldmap/` and
    /// `<out>/gallery/<game>-hd-worldmap.png`). Keep it outside git.
    #[arg(long)]
    out: PathBuf,
    /// Optional base world build directory (holding `map-placements.json` and
    /// `mods/mojave/data/maps.txt`) to bind regional `data/worldmap.txt`
    /// encounters and converted biome encounter arenas.
    #[arg(long, value_name = "DIR")]
    world_out: Option<PathBuf>,
    /// World-map cartographic style: parchment (default) or raw.
    #[arg(long, default_value = "parchment")]
    style: String,
    /// Write only the 20 HD `wrldmp00..19.frm` tiles; omit regional encounters.
    #[arg(long)]
    no_encounters: bool,
    /// Reference stock Fallout 2 `Desert/Mountain/City Encounter *` maps
    /// instead of generating self-contained Target B biome encounter arenas.
    #[arg(long)]
    stock_encounter_maps: bool,
    /// Worker threads for reading the master plugin.
    #[arg(long)]
    jobs: Option<usize>,
}

#[derive(Args)]
struct SourceSoundsArgs {
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: PathBuf,
    /// The converted world (it has `mir/` and `mods/mojave`).
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
    /// The rebalance file the world was built with, when it was not the
    /// built-in one.
    #[arg(long, value_name = "FILE")]
    rebalance: Option<PathBuf>,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct OverlandArgs {
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// The Fallout 2 install directory (holding master.dat).
    #[arg(long, value_name = "DIR")]
    f2: PathBuf,
    /// Output mod layer directory (e.g. `<world-out>/mods/<game>-overland`).
    /// Keep it outside git.
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
    /// Optional built base world directory (holding `world-plan.json` and
    /// `mods/*/data/maps.txt`) to allocate non-overlapping map numbers and
    /// link exterior locations onto overland tiles.
    #[arg(long, value_name = "DIR")]
    world_out: Option<PathBuf>,
    /// Optional area, label, or map stem filter in `world-plan.json` to
    /// centre the overland tile grid around.
    #[arg(long, value_name = "NAME")]
    around: Option<String>,
    /// Overland tile grid dimensions `<cols>x<rows>` (default `2x2`).
    #[arg(long, default_value = "2x2", value_name = "COLSxROWS")]
    grid: String,
    /// Skip Target B ground backdrops (blank-floor logic-only overland tiles).
    #[arg(long)]
    logic_only: bool,
    /// Append this overland layer to `<world-out>/load_order.toml`.
    #[arg(long)]
    update_load_order: bool,
    /// Override manifest `id` (default `<game>-overland`).
    #[arg(long, value_name = "ID")]
    mod_id: Option<String>,
    /// Override human-readable manifest `name`.
    #[arg(long, value_name = "NAME")]
    mod_name: Option<String>,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct TestStoryArgs {
    /// The layer file (`<name>.layer.toml`) to build logic-only.
    #[arg(long)]
    layer: PathBuf,
    /// The scenario (JSON; contracts 13.3).
    #[arg(long)]
    scenario: PathBuf,
    /// A vault-platform executable.
    #[arg(long)]
    engine: PathBuf,
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// The Fallout 2 install directory (holding master.dat and critter.dat).
    #[arg(long)]
    f2: PathBuf,
    /// Output: the logic-only build, `story-index.json` and
    /// `story/<scenario>/`. Keep it outside git.
    #[arg(long)]
    out: PathBuf,
    /// Test this existing build (a --out of `all`) instead of building one;
    /// it is only read.
    #[arg(long, value_name = "DIR")]
    built: Option<PathBuf>,
    /// Build the layer standalone (as the town-map hubs are built).
    #[arg(long)]
    standalone: bool,
    /// Keep a cached simulation stage (default: it runs again, so that
    /// the transpiler's current output is tested).
    #[arg(long)]
    keep_sim: bool,
    /// Worker threads of the build. Output never depends on this.
    #[arg(long)]
    jobs: Option<usize>,
    /// Seconds the engine run may take.
    #[arg(long, default_value_t = 900)]
    timeout: u64,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["game_dir", "fnv", "fo3"])))]
struct AuditStoryArgs {
    /// The source install directory (or its Data directory).
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,
    /// The source game, when the install should not decide it: fo3 or fnv.
    #[arg(long, value_name = "GAME")]
    game: Option<String>,
    /// A Fallout: New Vegas install: --game-dir with --game fnv.
    #[arg(long, value_name = "DIR")]
    fnv: Option<PathBuf>,
    /// A Fallout 3 install: --game-dir with --game fo3.
    #[arg(long, value_name = "DIR")]
    fo3: Option<PathBuf>,
    /// Output directory. Keep it outside git.
    #[arg(long)]
    out: PathBuf,
    /// Worker threads. Output never depends on this.
    #[arg(long)]
    jobs: Option<usize>,
}

#[derive(Args)]
struct ShotsArgs {
    /// A vault-platform executable.
    #[arg(long)]
    engine: PathBuf,
    /// The Fallout 2 install directory (holding master.dat and critter.dat).
    #[arg(long)]
    f2: PathBuf,
    /// The --out directory of a converted slice (holding mods/mojave).
    /// Shots go to <out>/shots/.
    #[arg(long)]
    out: PathBuf,
    /// A hex to walk to and photograph (repeatable). An unreachable hex is
    /// replaced by the reachable hex nearest it.
    #[arg(long, value_name = "HEX")]
    at: Vec<i32>,
    /// Pick up to N viewpoints that show the map off: the entry, then the
    /// reachable hexes nearest its largest landmarks and buildings (on an
    /// interior demo, nearest its people first).
    #[arg(long, value_name = "N", default_value_t = 0)]
    auto: usize,
    /// The map's file name under maps/ (default: the map stage's exterior
    /// map).
    #[arg(long)]
    map: Option<String>,
    /// Steps per walk command; the engine's route search gives up on long
    /// ones.
    #[arg(long, default_value_t = 15)]
    hop: usize,
    /// Fewest hex steps between two automatic viewpoints (default 30, or
    /// 5 on an interior demo).
    #[arg(long)]
    spread: Option<i32>,
    /// The wide view's zoom (default 0.5, or 0.75 on an interior demo).
    #[arg(long)]
    wide_zoom: Option<f32>,
    /// Engine processes at once.
    #[arg(long, default_value_t = 2)]
    jobs: usize,
    /// Seconds an engine run may take before it is stopped.
    #[arg(long, default_value_t = 600)]
    timeout: u64,
    #[command(flatten)]
    views: shots::ViewArgs,
}

#[derive(Subcommand)]
enum Probe {
    /// Open an archive, verify name hashes, read every entry.
    Bsa {
        archive: PathBuf,
        #[arg(long, default_value_t = 1)]
        step: usize,
        /// Also decode every texture.
        #[arg(long)]
        dds: bool,
    },
    /// Parse every mesh in an archive and round-trip a sample through glb.
    Nif {
        archive: PathBuf,
        #[arg(long, default_value_t = 1)]
        step: usize,
        #[arg(long, default_value = "")]
        prefix: String,
    },
    /// Walk a plugin (either game), show its game, and decode every record.
    Esm {
        plugin: PathBuf,
        /// Cell editor id substring to look at more closely.
        #[arg(long, default_value = "")]
        cell: String,
        /// Cell editor id substring: break the matching cells' placed
        /// references down by the record type of their base.
        #[arg(long, default_value = "")]
        cells: String,
    },
    /// Open a Fallout 2 install and read its palette.
    F2 { dir: PathBuf },
    /// Every object of a written map as the engine's pick test sees it
    /// over its painted backdrop: covered pixels, wall blockers around it,
    /// whether a neighbour is open and reached, and a pixel to click.
    Picks {
        /// The Fallout 2 install (its master.dat and critter.dat).
        #[arg(long)]
        f2: PathBuf,
        /// The mod layer directory (the one holding vault-mod.toml).
        layer: PathBuf,
        /// The map's file name under maps/.
        map: String,
        /// One JSON object per line instead of a table.
        #[arg(long)]
        json: bool,
        /// A hex of the map's elevation to route from (JSON `route`).
        #[arg(long)]
        from: Option<i32>,
    },
    /// Decode a written map's backdrop and dump each elevation's planes
    /// (colour, depth, fade) as raw files into DUMP, for pixel checks.
    Backdrop {
        /// The mod layer directory (the one holding vault-mod.toml).
        layer: PathBuf,
        /// The map's file name under maps/.
        map: String,
        /// Where the planes go.
        dump: PathBuf,
        /// A color.pal: also write the display palette and the tables.
        #[arg(long)]
        palette: Option<PathBuf>,
        /// A lower-level tone `dim,desaturate,ceiling,contrast,cool` to
        /// write the composer's table of (repeatable; needs --palette).
        #[arg(long)]
        tone: Vec<String>,
    },
    /// The decorative-item rule's keep decisions on a finished output
    /// directory (its MIR and map-placements.json): per map, the cheap
    /// items kept by the earlier rule (any script names the base) and by
    /// the present rule (the logic of what the map places names it).
    Items {
        /// The output directory (holding mir/ and map-placements.json).
        out: PathBuf,
    },
    /// Read a map of a written mod layer and report what a walker can
    /// reach from its entry hex, with waypoints to every exit.
    Walk {
        /// The mod layer directory (the one holding vault-mod.toml).
        layer: PathBuf,
        /// The map's file name under maps/.
        map: String,
        /// The elevation to walk (0 to 2); on one that is not the map's
        /// entry elevation the walk starts at its stairs' first arrival.
        #[arg(long, default_value_t = 0)]
        elevation: usize,
        /// Steps between printed waypoints.
        #[arg(long, default_value_t = 20)]
        hop: usize,
        /// An arrival hex to test (repeatable): what it reaches without
        /// stepping on an exit grid.
        #[arg(long)]
        from: Vec<i32>,
        /// A hex to walk to (repeatable): the waypoints from the first
        /// `--from`, else from the start hex, to it or the free hex beside
        /// it with the shortest way, clear of exit grids
        #[arg(long, value_name = "HEX")]
        to: Vec<i32>,
    },
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Extract(common) => {
            let inputs = common.inputs().map_err(|e| e.to_string())?;
            let summary = pipeline::extract(&inputs).map_err(|e| e.to_string())?;
            println!("extract: {summary:#?}");
            println!("report: {}", inputs.mir_dir().join("report.md").display());
            Ok(())
        }
        Command::Sprites(common) => {
            let inputs = common.inputs().map_err(|e| e.to_string())?;
            let summary = sprites::sprites(&inputs).map_err(|e| e.to_string())?;
            println!("sprites: {summary:?}");
            println!("output: {}", inputs.sprites_dir().display());
            Ok(())
        }
        Command::Critters {
            common,
            animation,
            preview,
        } => {
            let mut inputs = common.inputs().map_err(|e| e.to_string())?;
            animation.apply(&mut inputs).map_err(|e| e.to_string())?;
            if let Some(id) = preview {
                let (rgba, width, height) =
                    critters::preview(&inputs, &id, 5.0, &[2, 1, 5]).map_err(|e| e.to_string())?;
                let dir = inputs.gallery_dir();
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let path = dir.join(format!("actor-{}.png", id.to_ascii_lowercase()));
                let png =
                    foundry_gallery::encode_png(&rgba, width, height).map_err(|e| e.to_string())?;
                std::fs::write(&path, png).map_err(|e| e.to_string())?;
                println!("preview: {}", path.display());
                return Ok(());
            }
            let summary = critters::critters(&inputs).map_err(|e| e.to_string())?;
            for line in &summary.lines {
                println!("  {line}");
            }
            println!(
                "critters: {} actors, {} sets ({} rendered, {} reused, {} failed)",
                summary.actors, summary.sets, summary.rendered, summary.reused, summary.failed
            );
            println!("output: {}", inputs.critters_dir().display());
            Ok(())
        }
        Command::Map { common, mode } => {
            let inputs = common.inputs_in(&mode).map_err(|e| e.to_string())?;
            let summary = map::map(&inputs).map_err(|e| e.to_string())?;
            println!("map: {summary:#?}");
            println!("layer: {}", inputs.mod_dir().display());
            println!("report: {}", inputs.out.join("map-report.md").display());
            Ok(())
        }
        Command::All {
            common,
            mode,
            animation,
        } => {
            let mut inputs = common.inputs_in(&mode).map_err(|e| e.to_string())?;
            animation.apply(&mut inputs).map_err(|e| e.to_string())?;
            let summary = pipeline::all(&inputs).map_err(|e| e.to_string())?;
            println!("sprites: {:?}", summary.sprites);
            for line in &summary.critters.lines {
                println!("  {line}");
            }
            let c = &summary.critters;
            println!(
                "critters: {} actors, {} sets ({} rendered, {} reused, {} failed)",
                c.actors, c.sets, c.rendered, c.reused, c.failed
            );
            println!("map: {:#?}", summary.map);
            println!("gallery: {:?}", summary.gallery);
            match &summary.sim {
                None => {}
                Some(outcome) if outcome.cached => {
                    println!("sim: cache hit ({})", outcome.cache_key);
                }
                Some(outcome) => {
                    for line in outcome.report.iter().flat_map(|r| r.console_lines()) {
                        println!("sim: {line}");
                    }
                    println!(
                        "sim report: {}",
                        inputs.out.join(sim::REPORT_FILE).display()
                    );
                }
            }
            println!("report: {}", inputs.mir_dir().join("report.md").display());
            println!("layer: {}", inputs.mod_dir().display());
            // The report is written; a build error of the sim stage still
            // fails the run.
            if let Some(report) = summary.sim.as_ref().and_then(|o| o.report.as_ref())
                && let Some(failure) = report.failure()
            {
                for error in &report.errors {
                    eprintln!("build error: {error}");
                }
                return Err(failure);
            }
            Ok(())
        }
        Command::Estimate { common, mode } => {
            let started = std::time::Instant::now();
            let inputs = common.inputs_in(&mode).map_err(|e| e.to_string())?;
            if let Some(layer) = inputs.layer_spec() {
                inputs.check_mode().map_err(|e| e.to_string())?;
                let text = mojave_convert::layer::estimate_layer(&inputs, &layer)
                    .map_err(|e| e.to_string())?;
                println!("estimate for the layer {}:\n{text}", layer.name);
                println!("time: {:.1} s", started.elapsed().as_secs_f64());
                return Ok(());
            }
            let summary = map::estimate(&inputs).map_err(|e| e.to_string())?;
            println!("{summary}");
            println!("\nDetail:\n{}", summary.report);
            println!("time: {:.1} s", started.elapsed().as_secs_f64());
            Ok(())
        }
        Command::Shots(args) => {
            let options = shots::ShotsOptions {
                engine: args.engine,
                f2: args.f2,
                out: args.out,
                map: args.map,
                at: args.at,
                auto: args.auto,
                hop: args.hop.max(1),
                spread: args.spread,
                wide_zoom: args.wide_zoom,
                jobs: args.jobs,
                timeout: std::time::Duration::from_secs(args.timeout),
                framing: args.views.framing()?,
                dest: args.views.dest,
            };
            let summary = shots::shots(&options).map_err(|e| e.to_string())?;
            for shot in &summary.shots {
                println!(
                    "{:02} {:<7} hex {:>5} ({:>3} steps) arrived {:<3} camera {:<21} {} {}",
                    shot.viewpoint,
                    shot.view,
                    shot.hex,
                    shot.steps,
                    if shot.arrived { "yes" } else { "no" },
                    shot.camera,
                    if shot.file.is_empty() {
                        "-"
                    } else {
                        &shot.file
                    },
                    shot.error.as_deref().unwrap_or("")
                );
            }
            println!(
                "shots: {} viewpoints of {}; index {}",
                summary.viewpoints,
                summary.map,
                summary.dir.join("index.json").display()
            );
            Ok(())
        }
        Command::Walkthrough(args) => sequence::walkthrough_cli(&args),
        Command::ReplayFrames(args) => sequence::replay_frames_cli(&args),
        Command::Contact {
            out,
            title,
            columns,
            cell,
            pictures,
        } => {
            let max_cell = cell
                .split_once('x')
                .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]))
                .ok_or_else(|| format!("--cell {cell}: expected WIDTHxHEIGHT"))?;
            let entries: Vec<(String, PathBuf)> = pictures
                .iter()
                .map(|p| match p.split_once('=') {
                    Some((label, file)) => (label.to_owned(), PathBuf::from(file)),
                    None => {
                        let path = PathBuf::from(p);
                        let label = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        (label, path)
                    }
                })
                .collect();
            shots::contact_page(&entries, title.as_deref(), columns, max_cell, &out)
                .map_err(|e| e.to_string())?;
            println!("contact: {}", out.display());
            Ok(())
        }
        Command::BeforeAfter { before, after, out } => {
            gallery::before_after_page(&before, &after, ["before", "after"], &out)
                .map_err(|e| e.to_string())?;
            println!("before/after: {}", out.display());
            Ok(())
        }
        Command::Gallery { common, filter } => {
            let inputs = common.inputs().map_err(|e| e.to_string())?;
            let summary = gallery::gallery(&inputs, &filter).map_err(|e| e.to_string())?;
            println!("gallery: {summary:?}");
            println!("output: {}", inputs.gallery_dir().display());
            Ok(())
        }
        Command::Sim {
            out,
            f2,
            report_only,
            force,
            config,
            ..
        } => {
            let _t = mojave_convert::timings::span("sim");
            let config = match config {
                Some(path) => {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    mojave_convert::config::split_config(&text)
                        .map_err(|e| format!("{}: {e}", path.display()))?
                        .1
                }
                None => Default::default(),
            };
            sim::cli(
                &out,
                &sim::SimOptions {
                    f2,
                    report_only,
                    force,
                    config,
                },
            )
        }
        Command::Probe(Probe::Bsa { archive, step, dds }) => probe::bsa(&archive, step, dds),
        Command::Probe(Probe::Nif {
            archive,
            step,
            prefix,
        }) => probe::nif(&archive, step, &prefix),
        Command::Probe(Probe::Esm {
            plugin,
            cell,
            cells,
        }) => probe::esm(&plugin, &cell, &cells),
        Command::Probe(Probe::F2 { dir }) => probe::f2(&dir),
        Command::Probe(Probe::Picks {
            f2,
            layer,
            map,
            json,
            from,
        }) => mojave_convert::picks::picks(&f2, &layer, &map, json, from),
        Command::Probe(Probe::Items { out }) => probe::items(&out),
        Command::Probe(Probe::Backdrop {
            layer,
            map,
            dump,
            palette,
            tone,
        }) => probe::backdrop(&layer, &map, &dump, palette.as_deref(), &tone),
        Command::Probe(Probe::Walk {
            layer,
            map,
            elevation,
            hop,
            from,
            to,
        }) => probe::walk(&layer, &map, elevation, hop, &from, &to),
        Command::AuditStory(args) => audit_story_cli(&args),
        Command::World {
            common,
            mode,
            world,
            areas,
            plan_only,
        } => world_cli(&common, &mode, &world, &areas, plan_only),
        Command::TestStory(args) => test_story_cli(&args),
        Command::HdWorldmap(args) => hd_worldmap_cli(&args),
        Command::Slides(args) => slides_cli(&args),
        Command::Install(args) => install_cli(&args),
        Command::SourceSounds(args) => source_sounds_cli(&args),
        Command::Overland(args) => overland_cli(&args),
        Command::Parity(args) => parity_cli(&args),
    }
}

fn find_default_world_file(game: GameVariant) -> Result<PathBuf, String> {
    let rel = format!(
        "slices/world/{}.toml",
        mojave_convert::source::short_id(game)
    );
    let mut roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.to_path_buf());
    }
    for root in roots {
        for ancestor in root.ancestors() {
            let candidate = ancestor.join(&rel);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(format!(
        "could not locate {rel}; pass --world <FILE> explicitly"
    ))
}

fn install_cli(args: &InstallArgs) -> Result<(), String> {
    use mojave_convert::world::hd_worldmap::{
        HdWorldmapCliOptions, WorldMapStyle, run_cli as run_hd_worldmap,
    };
    use mojave_convert::world::slides::{
        DEFAULT_PORTRAIT_SIZE, SIM_SLIDES_MANIFEST_REL, SlidesCliOptions, run_cli as run_slides,
        run_portraits_only,
    };

    let started = std::time::Instant::now();
    let asked = match &args.game {
        Some(text) => Some(
            text.parse::<GameVariant>()
                .map_err(|_| format!("--game {text}: expected fo3 or fnv"))?,
        ),
        None => None,
    };
    let install = match (&args.game_dir, &args.fnv, &args.fo3) {
        (Some(dir), None, None) => Install::any(dir, asked),
        (None, Some(dir), None) => Install::new_vegas(dir),
        (None, None, Some(dir)) => Install::fallout3(dir),
        _ => return Err("give exactly one of --game-dir, --fnv and --fo3".to_owned()),
    };
    if let (Some(asked), Some(fixed)) = (asked, install.game)
        && asked != fixed
    {
        return Err(format!(
            "{} is a {} install, but --game asks for {}",
            install.flag,
            fixed.display_name(),
            asked.display_name()
        ));
    }
    let resolved = mojave_convert::source::resolve(&install, None).map_err(|e| e.to_string())?;
    let world_file = match &args.world {
        Some(path) => path.clone(),
        None => find_default_world_file(resolved.game)?,
    };

    let common = Common {
        game_dir: args.game_dir.clone(),
        game: args.game.clone(),
        fnv: args.fnv.clone(),
        fo3: args.fo3.clone(),
        f2: args.f2.clone(),
        out: args.out.clone(),
        slice: None,
        jobs: args.jobs,
        config: None,
        backend: args.backend.clone(),
        outline: false,
        rebalance: None,
        timings: args.timings,
        cache_dir: args.cache_dir.clone(),
    };
    let mode = Mode {
        standalone: true,
        declutter: None,
        loot: None,
        with_interiors: false,
        readability: Vec::new(),
        render_target: if args.logic_only {
            None
        } else {
            Some(
                args.render_target
                    .clone()
                    .unwrap_or_else(|| "backdrop".to_owned()),
            )
        },
        backdrop: Vec::new(),
        logic_only: args.logic_only,
    };

    println!(
        "install [1/3]: building {} world layer ({}) from {}",
        resolved.game.display_name(),
        if args.logic_only {
            "logic-only"
        } else {
            mode.render_target.as_deref().unwrap_or("backdrop")
        },
        world_file.display()
    );
    world_cli(&common, &mode, &world_file, &args.areas, false)?;

    if !args.skip_slides {
        let manifest_path = args.out.join(SIM_SLIDES_MANIFEST_REL);
        if manifest_path.is_file() {
            println!("install [2/3]: populating endgame slides and premade portraits");
            let summary = run_slides(&SlidesCliOptions {
                install: install.clone(),
                out: args.out.clone(),
                f2: Some(args.f2.clone()),
                manifest: Some(manifest_path),
                portrait_size: DEFAULT_PORTRAIT_SIZE,
                skip_portraits: false,
            })
            .map_err(|e| e.to_string())?;
            println!(
                "  slides: {} distinct stems ({} texture, {} video, {} placeholder); narration: {} single, {} chained, {} reused, {} unnarrated ({} voice clips resolved)",
                summary.distinct_stems,
                summary.slides_report.from_texture,
                summary.slides_report.from_video,
                summary.slides_report.placeholders,
                summary.narration_report.copied_single,
                summary.narration_report.chained,
                summary.narration_report.reused,
                summary.narration_report.missing,
                summary.resolved_voice_clips
            );
            if let Some(p) = &summary.portraits_report {
                println!(
                    "  portraits: {} from texture, {} fallback (212x187)",
                    p.from_texture, p.fallback
                );
            }
        } else {
            println!("install [2/3]: no endgame slides manifest; populating premade portraits");
            let p = run_portraits_only(&install, &args.f2, &args.out, DEFAULT_PORTRAIT_SIZE)
                .map_err(|e| e.to_string())?;
            println!(
                "  portraits: {} from texture, {} fallback (212x187)",
                p.from_texture, p.fallback
            );
        }
    }

    let mut layers = vec!["mods/mojave".to_owned()];
    if args.with_hd_worldmap {
        println!("install [3/3]: building optional HD world map and regional encounters");
        let jobs = args
            .jobs
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
        let hd = run_hd_worldmap(&HdWorldmapCliOptions {
            install,
            f2: args.f2.clone(),
            out: args.out.clone(),
            world_out: Some(args.out.clone()),
            style: WorldMapStyle::Parchment,
            no_encounters: false,
            stock_encounter_maps: false,
            jobs,
        })
        .map_err(|e| e.to_string())?;
        let dir_name = hd
            .mod_dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("invalid mod dir {}", hd.mod_dir.display()))?;
        layers.push(format!("mods/{dir_name}"));
        println!(
            "  hd-worldmap: {} tiles, {} bound critter PIDs, {} Target B biome arenas -> {}",
            hd.report.tiles,
            hd.bound_actor_pids,
            hd.arena_count,
            hd.mod_dir.display()
        );
    } else {
        println!("install [3/3]: writing load_order.toml");
    }

    let load_order_path = args.out.join("load_order.toml");
    let listed = layers
        .iter()
        .map(|l| format!("\"{l}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let load_order_text = format!("# Generated by `mojave-convert install`\nlayers = [{listed}]\n");
    std::fs::write(&load_order_path, load_order_text)
        .map_err(|e| format!("write {}: {e}", load_order_path.display()))?;

    println!("install: the source game's own weapon sounds (a layer switched off)");
    source_sounds(&resolved.data_dir, &args.out, None)?;
    let listed = format!("mods/{}", mojave_convert::weapon_sounds::LAYER_ID);
    mojave_convert::world::overland::add_to_load_order(&args.out, &listed, false)
        .map_err(|e| e.to_string())?;

    println!("load_order: {}", load_order_path.display());
    println!(
        "play: vault-platform --game-profile fallout2 --master-dat \"{}\" --critter-dat \"{}\" --mod-list \"{}\"",
        args.f2.join("master.dat").display(),
        args.f2.join("critter.dat").display(),
        load_order_path.display()
    );
    println!(
        "install complete in {:.2} s",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn slides_cli(args: &SlidesArgs) -> Result<(), String> {
    use mojave_convert::world::slides::{DEFAULT_PORTRAIT_SIZE, SlidesCliOptions, run_cli};

    let asked = match &args.game {
        Some(text) => Some(
            text.parse::<GameVariant>()
                .map_err(|_| format!("--game {text}: expected fo3 or fnv"))?,
        ),
        None => None,
    };
    let install = match (&args.game_dir, &args.fnv, &args.fo3) {
        (Some(dir), None, None) => Install::any(dir, asked),
        (None, Some(dir), None) => Install::new_vegas(dir),
        (None, None, Some(dir)) => Install::fallout3(dir),
        _ => return Err("give exactly one of --game-dir, --fnv and --fo3".to_owned()),
    };
    if let (Some(asked), Some(fixed)) = (asked, install.game)
        && asked != fixed
    {
        return Err(format!(
            "{} is a {} install, but --game asks for {}",
            install.flag,
            fixed.display_name(),
            asked.display_name()
        ));
    }
    let started = std::time::Instant::now();
    let summary = run_cli(&SlidesCliOptions {
        install,
        out: args.out.clone(),
        f2: args.f2.clone(),
        manifest: args.manifest.clone(),
        portrait_size: DEFAULT_PORTRAIT_SIZE,
        skip_portraits: args.skip_portraits,
    })
    .map_err(|e| e.to_string())?;
    println!(
        "slides: {} distinct stems ({} manifest rows: {} from texture, {} from video, {} placeholder) -> {}",
        summary.distinct_stems,
        summary.manifest_entries,
        summary.slides_report.from_texture,
        summary.slides_report.from_video,
        summary.slides_report.placeholders,
        summary.mod_dir.display()
    );
    if let Some(portraits) = &summary.portraits_report {
        println!(
            "portraits: {} from texture, {} fallback (212x187)",
            portraits.from_texture, portraits.fallback
        );
    }
    if summary.narration_report.requested > 0 || summary.resolved_voice_clips > 0 {
        println!(
            "narration: {} single, {} chained, {} reused, {} unnarrated ({} voice clips resolved)",
            summary.narration_report.copied_single,
            summary.narration_report.chained,
            summary.narration_report.reused,
            summary.narration_report.missing,
            summary.resolved_voice_clips
        );
    }
    println!("manifest: {}", summary.manifest_path.display());
    println!("time: {:.2} s", started.elapsed().as_secs_f64());
    Ok(())
}

/// Builds the source's own weapon sounds beside a world and lists them, off.
fn source_sounds_cli(args: &SourceSoundsArgs) -> Result<(), String> {
    let install = Install::any(&args.game_dir, None);
    let resolved = mojave_convert::source::resolve(&install, None).map_err(|e| e.to_string())?;
    source_sounds(&resolved.data_dir, &args.out, args.rebalance.as_deref())?;
    let listed = format!("mods/{}", mojave_convert::weapon_sounds::LAYER_ID);
    let path = mojave_convert::world::overland::add_to_load_order(&args.out, &listed, false)
        .map_err(|e| e.to_string())?;
    println!("load_order: {}", path.display());
    Ok(())
}

fn source_sounds(data: &Path, out: &Path, rebalance: Option<&Path>) -> Result<(), String> {
    let made =
        mojave_convert::weapon_sounds::build(data, out, rebalance).map_err(|e| e.to_string())?;
    println!(
        "  source sounds: {} letters, {} figures, {} files, {:.1} MB ({:.1} MB stored) -> {}",
        made.report.letters.len(),
        made.report.figures.len(),
        made.files,
        made.bytes as f64 / 1e6,
        made.stored as f64 / 1e6,
        made.mod_dir.display()
    );
    for note in &made.report.notes {
        println!("  left out: {note}");
    }
    Ok(())
}

fn hd_worldmap_cli(args: &HdWorldmapArgs) -> Result<(), String> {
    use mojave_convert::world::hd_worldmap::{HdWorldmapCliOptions, WorldMapStyle, run_cli};

    let asked = match &args.game {
        Some(text) => Some(
            text.parse::<GameVariant>()
                .map_err(|_| format!("--game {text}: expected fo3 or fnv"))?,
        ),
        None => None,
    };
    let install = match (&args.game_dir, &args.fnv, &args.fo3) {
        (Some(dir), None, None) => Install::any(dir, asked),
        (None, Some(dir), None) => Install::new_vegas(dir),
        (None, None, Some(dir)) => Install::fallout3(dir),
        _ => return Err("give exactly one of --game-dir, --fnv and --fo3".to_owned()),
    };
    if let (Some(asked), Some(fixed)) = (asked, install.game)
        && asked != fixed
    {
        return Err(format!(
            "{} is a {} install, but --game asks for {}",
            install.flag,
            fixed.display_name(),
            asked.display_name()
        ));
    }
    let style = match args.style.to_ascii_lowercase().as_str() {
        "parchment" => WorldMapStyle::Parchment,
        "raw" => WorldMapStyle::Raw,
        other => return Err(format!("--style {other}: expected parchment or raw")),
    };
    let jobs = args
        .jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
    let started = std::time::Instant::now();
    let summary = run_cli(&HdWorldmapCliOptions {
        install,
        f2: args.f2.clone(),
        out: args.out.clone(),
        world_out: args.world_out.clone(),
        style,
        no_encounters: args.no_encounters,
        stock_encounter_maps: args.stock_encounter_maps,
        jobs,
    })
    .map_err(|e| e.to_string())?;
    println!(
        "hd-worldmap: {} tiles ({}x{}, source {:?}) -> {}",
        summary.report.tiles,
        summary.report.world_px[0],
        summary.report.world_px[1],
        summary.report.source_texture.as_deref().unwrap_or("none"),
        summary.mod_dir.display()
    );
    if let Some(stats) = &summary.encounter_stats {
        println!(
            "encounters: {} active subtiles / {}, {} regional tables, {} bound critter PIDs, {} Target B biome arenas",
            stats.active_subtiles,
            stats.total_subtiles,
            stats.tables,
            summary.bound_actor_pids,
            summary.arena_count
        );
    }
    println!("preview: {}", summary.preview_png.display());
    println!("time: {:.2} s", started.elapsed().as_secs_f64());
    Ok(())
}

fn overland_cli(args: &OverlandArgs) -> Result<(), String> {
    use mojave_convert::world::overland::{OverlandCliOptions, parse_grid, run_cli};

    let asked = match &args.game {
        Some(text) => Some(
            text.parse::<GameVariant>()
                .map_err(|_| format!("--game {text}: expected fo3 or fnv"))?,
        ),
        None => None,
    };
    let install = match (&args.game_dir, &args.fnv, &args.fo3) {
        (Some(dir), None, None) => Install::any(dir, asked),
        (None, Some(dir), None) => Install::new_vegas(dir),
        (None, None, Some(dir)) => Install::fallout3(dir),
        _ => return Err("give exactly one of --game-dir, --fnv and --fo3".to_owned()),
    };
    if let (Some(asked), Some(fixed)) = (asked, install.game)
        && asked != fixed
    {
        return Err(format!(
            "{} is a {} install, but --game asks for {}",
            install.flag,
            fixed.display_name(),
            asked.display_name()
        ));
    }
    let grid = parse_grid(&args.grid)?;
    let started = std::time::Instant::now();
    let summary = run_cli(&OverlandCliOptions {
        install,
        f2: args.f2.clone(),
        out: args.out.clone(),
        world_out: args.world_out.clone(),
        around: args.around.clone(),
        grid,
        logic_only: args.logic_only,
        update_load_order: args.update_load_order,
        mod_id: args.mod_id.clone(),
        mod_name: args.mod_name.clone(),
    })
    .map_err(|e| e.to_string())?;
    let r = &summary.report;
    let last_map = r.first_map_number + r.tiles.len().saturating_sub(1) as u32;
    println!(
        "overland: {}x{} grid ({} tiles, maps {}..={}), {} seamless edges, {} linked locations, {} painted backdrops -> {}",
        r.grid[0],
        r.grid[1],
        r.tiles.len(),
        r.first_map_number,
        last_map,
        r.seamless_edges,
        r.linked_locations,
        r.painted_backdrops,
        summary.mod_dir.display()
    );
    if let Some(path) = &summary.load_order_path {
        println!("load_order: {}", path.display());
    }
    println!("time: {:.2} s", started.elapsed().as_secs_f64());
    Ok(())
}

fn world_cli(
    common: &Common,
    mode: &Mode,
    world: &std::path::Path,
    areas: &[String],
    plan_only: bool,
) -> Result<(), String> {
    if !plan_only {
        mojave_convert::map::check_output_dir(&common.out).map_err(|e| e.to_string())?;
    }
    let install = common.install().map_err(|e| e.to_string())?;
    let jobs = common
        .jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
    let started = std::time::Instant::now();
    // A map the map stage cannot build (no walkable hex, no entrance hex,
    // a failed clearance check) is built on one elevation, and when that
    // fails too left out of the plan; the build is run again each time.
    // Both lists are kept in <out>/world-excluded.json and reported.
    let mut retries = mojave_convert::world::read_excluded(&common.out);
    for attempt in 0..=MAX_WORLD_RETRIES {
        let planned = mojave_convert::world::plan(&mojave_convert::world::WorldRun {
            install: &install,
            f2: &common.f2,
            out: &common.out,
            config: world,
            filter: areas,
            jobs,
            retries: &retries,
        })
        .map_err(|e| e.to_string())?;
        match world_build(common, mode, world, &planned, plan_only, started) {
            Err(e) if attempt < MAX_WORLD_RETRIES => {
                let stems = mojave_convert::world::failing_maps(&e, &planned.partition);
                if stems.is_empty() {
                    return Err(e);
                }
                for stem in stems {
                    let own = e
                        .split("; ")
                        .find(|part| part.contains(&format!("map {stem}:")))
                        .unwrap_or(&e)
                        .to_owned();
                    let what = retries.take(stem.clone(), own);
                    println!("map stage: {e}; {what}: map {stem}, and building again");
                }
                mojave_convert::world::write_excluded(&common.out, &retries)
                    .map_err(|e| e.to_string())?;
            }
            other => return other,
        }
    }
    Err("too many maps the map stage could not build".to_owned())
}

/// How many times `world` leaves a map out and builds again.
const MAX_WORLD_RETRIES: usize = 40;

fn world_build(
    common: &Common,
    mode: &Mode,
    world: &std::path::Path,
    planned: &mojave_convert::world::Planned,
    plan_only: bool,
    started: std::time::Instant,
) -> Result<(), String> {
    for (step, took) in &planned.timings {
        println!("  {:>7.2}s  {step}", took.as_secs_f64());
    }
    let p = &planned.partition;
    println!(
        "world {}: {} areas, {} maps ({} exterior), about {} stub maps; start map {}",
        p.name,
        p.areas.len(),
        p.maps.len(),
        p.maps.iter().filter(|m| m.is_exterior()).count(),
        p.stub_estimate,
        p.start
    );
    println!("layer file: {}", planned.layer_file.display());
    if plan_only {
        println!("plan: {:.1} s", started.elapsed().as_secs_f64());
        return Ok(());
    }
    let slice = planned.layer_file.to_string_lossy().into_owned();
    let mut inputs = common
        .inputs_with(mode, Some(&slice))
        .map_err(|e| e.to_string())?;
    if inputs.rebalance.is_none()
        && let Some(path) = mojave_convert::rebalance::find_default(
            inputs.game,
            world.parent().unwrap_or(std::path::Path::new(".")),
        )
    {
        inputs.rebalance = Some(path);
    }
    // The simulation stage's build errors are reported, not hidden: the
    // maps are built and counted either way.
    let result = pipeline::all(&inputs);
    let counts = mojave_convert::world::built_counts(&common.out, p).map_err(|e| e.to_string())?;
    mojave_convert::world::append_build(&common.out, &counts).map_err(|e| e.to_string())?;
    for line in &counts.lines {
        println!("{line}");
    }
    let summary = result.map_err(|e| e.to_string())?;
    if let Some(report) = summary.sim.as_ref().and_then(|s| s.report.as_ref()) {
        println!(
            "sim: {} programs, {} build errors",
            report.program_count,
            report.errors.len()
        );
        for e in &report.errors {
            println!("sim build error: {e}");
        }
        if !report.errors.is_empty() {
            println!("world: {:.1} s", started.elapsed().as_secs_f64());
            return Err(format!(
                "the simulation stage had {} build errors (sim-report.md)",
                report.errors.len()
            ));
        }
    }
    println!("world: {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

fn test_story_cli(args: &TestStoryArgs) -> Result<(), String> {
    let asked = match &args.game {
        Some(text) => Some(
            text.parse::<GameVariant>()
                .map_err(|_| format!("--game {text}: expected fo3 or fnv"))?,
        ),
        None => None,
    };
    let install = match (&args.game_dir, &args.fnv, &args.fo3) {
        (Some(dir), None, None) => Install::any(dir, asked),
        (None, Some(dir), None) => Install::new_vegas(dir),
        (None, None, Some(dir)) => Install::fallout3(dir),
        _ => return Err("give exactly one of --game-dir, --fnv and --fo3".to_owned()),
    };
    let jobs = args
        .jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
    let outcome = mojave_convert::story::run(&mojave_convert::story::StoryOptions {
        layer: args.layer.clone(),
        scenario: args.scenario.clone(),
        engine: args.engine.clone(),
        install,
        f2: args.f2.clone(),
        out: args.out.clone(),
        built: args.built.clone(),
        jobs,
        standalone: args.standalone,
        timeout: std::time::Duration::from_secs(args.timeout),
        keep_sim: args.keep_sim,
    })?;
    print!("{}", outcome.table);
    println!(
        "time: build {:.1} s, run {:.1} s; evidence: {}",
        outcome.build_seconds,
        outcome.run_seconds,
        outcome.evidence_dir.display()
    );
    if outcome.failed > 0 {
        return Err(format!(
            "{}: {} checks failed",
            outcome.name, outcome.failed
        ));
    }
    Ok(())
}

fn parity_cli(args: &ParityArgs) -> Result<(), String> {
    let started = std::time::Instant::now();
    let (report, out) = mojave_convert::parity::run(&mojave_convert::parity::ParityOptions {
        world: args.world.clone(),
        scenarios: args.scenarios.clone(),
        runs: args.runs.clone(),
        main_quests: args.main_quests.clone(),
        out: args.out.clone(),
        no_walk: args.no_walk,
    })?;
    for line in mojave_convert::parity::console_lines(&report) {
        println!("{line}");
    }
    print!("{}", mojave_convert::timings::table());
    println!(
        "wrote {} and {} in {} ({:.1} s)",
        mojave_convert::parity::REPORT_MD,
        mojave_convert::parity::REPORT_JSON,
        out.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn audit_story_cli(args: &AuditStoryArgs) -> Result<(), String> {
    let asked = match &args.game {
        Some(text) => Some(
            text.parse::<GameVariant>()
                .map_err(|_| format!("--game {text}: expected fo3 or fnv"))?,
        ),
        None => None,
    };
    let install = match (&args.game_dir, &args.fnv, &args.fo3) {
        (Some(dir), None, None) => Install::any(dir, asked),
        (None, Some(dir), None) => Install::new_vegas(dir),
        (None, None, Some(dir)) => Install::fallout3(dir),
        _ => return Err("give exactly one of --game-dir, --fnv and --fo3".to_owned()),
    };
    if let (Some(asked), Some(fixed)) = (asked, install.game)
        && asked != fixed
    {
        return Err(format!(
            "{} is a {} install, but --game asks for {}",
            install.flag,
            fixed.display_name(),
            asked.display_name()
        ));
    }
    let jobs = args
        .jobs
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().min(8)));
    let started = std::time::Instant::now();
    let outcome =
        mojave_convert::audit_story::run(&install, &args.out, jobs).map_err(|e| e.to_string())?;
    for line in mojave_convert::audit_story::console_lines(&outcome) {
        println!("{line}");
    }
    for (step, took) in &outcome.timings {
        println!("  {:>7.2}s  {step}", took.as_secs_f64());
    }
    println!("time: {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

impl Command {
    /// Where a stage's timings go, and whether to print them.
    fn timings(&self) -> Option<(PathBuf, bool)> {
        let common = match self {
            Command::Extract(c) | Command::Sprites(c) => c,
            Command::Critters { common, .. }
            | Command::Map { common, .. }
            | Command::All { common, .. }
            | Command::Estimate { common, .. }
            | Command::Gallery { common, .. }
            | Command::World { common, .. } => common,
            Command::Sim { out, timings, .. } => return Some((out.clone(), *timings)),
            Command::Install(args) => return Some((args.out.clone(), args.timings)),
            _ => return None,
        };
        Some((common.out.clone(), common.timings))
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let timings = cli.command.timings();
    let result = {
        let _total = mojave_convert::timings::span("total");
        run(cli)
    };
    if let Some((out, print)) = timings {
        if out.is_dir() {
            mojave_convert::timings::write(&out);
        }
        if print {
            println!("timings:\n{}", mojave_convert::timings::table());
        }
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
