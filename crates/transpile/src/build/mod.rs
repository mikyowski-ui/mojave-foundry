//! The build (spec 3.9): from the MIR records of the slice's placed set,
//! the placements and the configuration, to a [`Module`].
//!
//! [`build`] reads the MIR ([`crate::source::load`]) and calls
//! [`build_module`], which is a pure function of its inputs: every phase
//! walks its inputs in form or [`crate::ir::SimId`] order, so the module
//! (texts, ids, every map) is the same whatever order the records came in.
//!
//! The phases, in order: names; the converter labels; the object scripts of
//! the slice's bases; packages and the patrol points on their chains; INFOs and their result scripts; terminals;
//! the watched items' scripts ([`crate::item_events`]; again after the
//! quests and script packages, for the items their code names); quests (those the slice's code and dialogue name, then
//! [`SimConfig::quest_depth`] more levels of the quests their scripts
//! name); the other loaded packages that code gives an actor with
//! `AddScriptPackage`; topics; notes; globals; references; enable groups;
//! actors.
//!
//! Then the middle passes, each a module of its own taking a [`Pass`]:
//! [`crate::quest`] (quest state, variables, Pip-Boy rows, ordering
//! reports), [`crate::state`] (groups from the placement, the per-map
//! tables, actor globals), [`crate::terminals`] (terminal programs, locks,
//! holodisks, messages), [`crate::dialogue`] (per-speaker dialogues, checks,
//! once-flags), [`crate::packages`] (runners, teams, presence),
//! [`crate::actor_state`] (linked references, actor values used as state),
//! [`crate::barks`] (the ambient lines, shared between speakers)
//! and [`crate::package_bus`] (package bus, presence and arrival globals),
//! [`crate::runtime_state`] and [`crate::item_events`] (the item watcher's
//! globals).
//! Lowering is task T8's.

mod items;
mod patrols;
mod records;
mod scripts;
mod world;

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::Diag;
use crate::error::TranspileError;
use crate::ir::{FormKey, Module, PlacedObject, RefUses, SimConfig, SimSlice};
use crate::obscript::names::NameTable;
use crate::source::{self, SimSource};
use crate::texts::TextTable;

/// Reads the slice's records from a MIR and builds the module.
///
/// # Errors
///
/// When the MIR cannot be read, or the slice is inconsistent.
pub fn build(
    mir: &mir::Mir,
    slice: &SimSlice,
    config: &SimConfig,
) -> Result<Module, TranspileError> {
    let source = source::load(mir, slice)?;
    build_module(&source, slice, config)
}

/// Builds the module from what [`build`] read.
///
/// # Errors
///
/// When the slice is inconsistent: one reference placed twice on one map;
/// a door whose exit grids must move on a map with no place for them.
pub fn build_module(
    source: &SimSource,
    slice: &SimSlice,
    config: &SimConfig,
) -> Result<Module, TranspileError> {
    let mut placement = slice.placement.clone();
    for object in &mut placement.objects {
        // A presence copy's reference may still carry the index's
        // `@<stem>` suffix.
        if let Some(reference) = &mut object.reference
            && let Some((form, _)) = reference.0.split_once('@')
        {
            *reference = FormKey(form.to_owned());
            object.presence = true;
        }
    }
    placement.sort();
    let mut placed: BTreeMap<FormKey, Vec<PlacedObject>> = BTreeMap::new();
    for object in &placement.objects {
        if let Some(reference) = &object.reference {
            let list = placed.entry(reference.clone()).or_default();
            if list.iter().any(|o| o.map == object.map) {
                return Err(TranspileError::Slice(format!(
                    "reference {reference} is placed twice on map {}",
                    object.map
                )));
            }
            list.push(object.clone());
        }
    }
    let mut names = source.name_table();
    crate::list_injection::seed_dynamic_form_lists(source, &mut names);
    let played = placement.objects.iter().filter(|o| o.played);
    names.set_played(played.filter_map(|o| o.reference.clone()).collect());
    let mut builder = Builder {
        source,
        config,
        names,
        texts: TextTable::with_labels(),
        module: Module::default(),
        placed,
        uses: Uses::default(),
    };
    builder.run();
    builder.module.player_race = source.player_race.clone();
    builder.module.record_stats = source.record_stats.clone();
    builder.module.immobile = source.immobile.clone();
    builder.module.turrets = source.turrets.clone();
    builder.module.regions = source.regions.clone();
    builder.module.cell_grids = source.cell_grids.clone();
    let Builder {
        names,
        mut texts,
        mut module,
        placed,
        uses,
        ..
    } = builder;
    let mut pass = Pass {
        source,
        slice,
        config,
        names: &names,
        placed: &placed,
        messages: &uses.messages,
        texts: &mut texts,
        module: &mut module,
    };
    let mut setting_diags = Vec::new();
    pass.module.settings =
        crate::dialogue::checks::read_settings(&source.settings, &mut setting_diags);
    pass.module.diagnostics.extend(setting_diags);
    crate::bodies::compile(&mut pass);
    crate::immobile::compile(&mut pass);
    crate::shots_near::compile(&mut pass);
    crate::assault_alarm::compile(&mut pass);
    crate::afterlife::compile(&mut pass);
    crate::quest::compile(&mut pass);
    crate::state::compile(&mut pass);
    crate::terminals::compile(&mut pass);
    crate::list_injection::compile(&mut pass);
    crate::voices::compile(&mut pass);
    crate::dialogue::compile(&mut pass);
    crate::packages::compile(&mut pass);
    crate::conversation::compile(&mut pass);
    crate::lock_pairs::compile(&mut pass);
    crate::door_hours::compile(&mut pass);
    crate::actor_state::compile(&mut pass);
    crate::gates::compile(&mut pass)?;
    crate::barks::compile(&mut pass);
    crate::package_bus::compile(&mut pass);
    crate::runtime_state::compile(&mut pass);
    crate::helpers::compile(&mut pass);
    crate::enemies::compile(&mut pass);
    crate::companions::compile(&mut pass);
    crate::item_events::compile(&mut pass);
    crate::recordings::compile(&mut pass);
    crate::ending::compile(&mut pass);
    crate::chargen::compile(&mut pass);
    crate::fast_travel::compile(&mut pass);
    module.leveled = crate::items::leveled_of(&module, &source.leveled);
    module.texts = texts.into_texts();
    module.diagnostics.sort();
    module.diagnostics.dedup();
    Ok(module)
}

/// What a middle pass reads and writes: the source, the slice, the names,
/// the placements by reference, the text table and the module the front
/// end built.
pub struct Pass<'a> {
    /// What the build read.
    pub source: &'a SimSource,
    /// The slice, as given.
    pub slice: &'a SimSlice,
    /// The options.
    pub config: &'a SimConfig,
    /// The names of the plugin list.
    pub names: &'a NameTable,
    /// The slice's references and their placements (one per map),
    /// sorted; presence copies are placements of the copied reference.
    pub placed: &'a BTreeMap<FormKey, Vec<PlacedObject>>,
    /// The messages (`MESG`) the compiled scripts name.
    pub messages: &'a BTreeSet<FormKey>,
    /// The text table.
    pub texts: &'a mut TextTable,
    /// The module.
    pub module: &'a mut Module,
}

impl Pass<'_> {
    /// Records a finding.
    pub fn diag(&mut self, diag: Diag) {
        self.module.diagnostics.push(diag);
    }

    /// The first placement of a reference.
    pub fn placement(&self, reference: &FormKey) -> Option<&PlacedObject> {
        self.placed.get(reference).and_then(|list| list.first())
    }

    /// A numeric game setting.
    pub fn setting(&self, name: &str) -> Option<f64> {
        self.source.settings.get(name).copied()
    }
}

/// What the compiled code and conditions name, gathered across phases.
#[derive(Debug, Default)]
struct Uses {
    /// References and why.
    refs: BTreeMap<FormKey, RefUses>,
    /// Globals.
    globals: BTreeSet<FormKey>,
    /// Quests.
    quests: BTreeSet<FormKey>,
    /// Notes.
    notes: BTreeSet<FormKey>,
    /// References an `Enable` or `Disable` runs on.
    enabled: BTreeSet<FormKey>,
    /// Messages a script shows.
    messages: BTreeSet<FormKey>,
}

impl Uses {
    fn mark(&mut self, reference: &FormKey, why: RefUses) {
        self.refs.entry(reference.clone()).or_default().insert(why);
    }
}

struct Builder<'a> {
    source: &'a SimSource,
    config: &'a SimConfig,
    names: NameTable,
    texts: TextTable,
    module: Module,
    /// The slice's references and their placements, sorted.
    placed: BTreeMap<FormKey, Vec<PlacedObject>>,
    uses: Uses,
}

impl Builder<'_> {
    fn run(&mut self) {
        self.object_scripts();
        self.packages(false);
        self.infos();
        self.terminals();
        // The watched items placed or named so far, before the quests, so
        // that the quests their blocks name are built; then those the
        // quests' and packages' code names.
        self.item_scripts();
        self.quests();
        self.packages(true);
        self.item_scripts();
        self.topics();
        self.notes();
        self.globals();
        self.refs();
        self.groups();
        self.actors();
    }

    fn diag(&mut self, diag: Diag) {
        self.module.diagnostics.push(diag);
    }
}
