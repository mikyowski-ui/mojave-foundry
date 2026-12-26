//! The stages, in pipeline order. Each takes validated [`Inputs`] and
//! writes under its own subdirectory of `--out`.

use crate::config::{ConvertError, Inputs};

/// Extracts the slice to the MIR directory and writes `report.md`.
pub fn extract(inputs: &Inputs) -> Result<mir::ExtractSummary, ConvertError> {
    // Checked here, not only where it is first used: a run without a usable
    // Fallout 2 install should stop before minutes of extraction.
    inputs.palette()?;
    let options = mir::ExtractOptions {
        data_dir: inputs.data_dir.clone(),
        plugins: inputs.slice.plugins.clone(),
        out: inputs.mir_dir(),
        slice: inputs.slice.mir_slice(),
        jobs: inputs.jobs,
        raw_store: mir::RawStore::All,
    };
    // A whole-world layer (`crate::world`): every exterior map's window,
    // in its own worldspace, and every interior map's cell, named.
    if let Some(layer) = inputs.layer.as_ref().filter(|l| l.world.is_some()) {
        let mut world = mir::WorldWindows::default();
        for map in &layer.maps {
            match &map.slice.interior {
                Some(id) => world.interiors.push(id.clone()),
                None => world.windows.push(mir::Slice {
                    interior_depth: 0,
                    ..map.slice.mir_slice()
                }),
            }
        }
        world.people = layer
            .world
            .as_deref()
            .map(crate::world::rooms_not_built)
            .unwrap_or_default();
        let mut options = options;
        if let Some(first) = world.windows.first() {
            options.slice = mir::Slice {
                name: layer.name.clone(),
                ..first.clone()
            };
        }
        return mir::extract_world(&options, &world, Some(inputs.game))
            .map_err(|e| ConvertError::stage("extract", e));
    }
    // The game was decided (and checked against the first plugin's header)
    // when the inputs were made; the extract records it.
    mir::extract_for_game(&options, Some(inputs.game))
        .map_err(|e| ConvertError::stage("extract", e))
}

/// What [`all`] did, stage by stage.
#[derive(Debug, Clone)]
pub struct AllSummary {
    pub extract: mir::ExtractSummary,
    pub sprites: crate::sprites::SpritesSummary,
    pub critters: crate::critters::CrittersSummary,
    pub map: crate::map::MapSummary,
    pub gallery: crate::gallery::GallerySummary,
    /// The simulation stage, when the slice or layer file asks for it
    /// (`sim = true`).
    pub sim: Option<crate::sim::SimOutcome>,
}

/// Every stage in order: extract, sprites, critters, map, gallery, and sim
/// when the slice or layer file sets `sim = true`. Each stage skips the
/// work its content-hash cache already holds.
pub fn all(inputs: &Inputs) -> Result<AllSummary, ConvertError> {
    // An interior slice without --standalone stops before extract.
    inputs.check_mode()?;
    let extract = {
        let _t = crate::timings::span("extract");
        extract(inputs)?
    };
    let is_world = inputs.layer.as_ref().is_some_and(|l| l.world.is_some());
    if is_world {
        let _t = crate::timings::span("voice index");
        crate::world::voice::index_world_voices(
            &inputs.data_dir,
            &inputs.mir_dir(),
            inputs.game,
            &inputs.out,
        )?;
    }
    if inputs.logic_only {
        return logic_only(inputs, extract);
    }
    let sprites = {
        let _t = crate::timings::span("sprites");
        crate::sprites::sprites(inputs)?
    };
    let critters = {
        let _t = crate::timings::span("critters");
        crate::critters::critters(inputs)?
    };
    let map = crate::map::map(inputs)?;
    let gallery = {
        let _t = crate::timings::span("gallery");
        crate::gallery::gallery(inputs, "")?
    };
    let sim = if inputs.sim_on() {
        let _t = crate::timings::span("sim");
        let options = crate::sim::SimOptions {
            f2: Some(inputs.f2.clone()),
            report_only: false,
            force: false,
            config: inputs.sim.clone(),
        };
        Some(crate::sim::sim(&inputs.out, &options).map_err(|e| ConvertError::stage("sim", e))?)
    } else {
        None
    };
    if is_world {
        let _t = crate::timings::span("audio");
        crate::world::voice::emit_world_audio(inputs)?;
    }
    Ok(AllSummary {
        extract,
        sprites,
        critters,
        map,
        gallery,
        sim,
    })
}

/// [`all`] of a logic-only build (`crate::logic_only`): after extract, the
/// placeholder critter index, the map stage and the simulation stage
/// (when the layer asks for it); no sprite, critter render or gallery.
fn logic_only(inputs: &Inputs, extract: mir::ExtractSummary) -> Result<AllSummary, ConvertError> {
    if inputs.layer_spec().is_none() {
        return Err(ConvertError::stage(
            "arguments",
            "--logic-only builds a layer file (`<name>.layer.toml`)",
        ));
    }
    let critters = {
        let _t = crate::timings::span("critters (logic-only placeholder)");
        crate::logic_only::critter_stage(inputs)?
    };
    let map = crate::map::map(inputs)?;
    let sim = if inputs.sim_on() {
        let _t = crate::timings::span("sim");
        let options = crate::sim::SimOptions {
            f2: Some(inputs.f2.clone()),
            report_only: false,
            force: false,
            config: inputs.sim.clone(),
        };
        Some(crate::sim::sim(&inputs.out, &options).map_err(|e| ConvertError::stage("sim", e))?)
    } else {
        None
    };
    Ok(AllSummary {
        extract,
        sprites: crate::sprites::SpritesSummary::default(),
        critters,
        map,
        gallery: crate::gallery::GallerySummary::default(),
        sim,
    })
}
