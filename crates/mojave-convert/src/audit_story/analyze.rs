//! The analysis: the plugin's records as the transpiler's source types,
//! every script compiled by its front end, every call and condition term
//! classified by `transpile::audit`, and the per-quest and whole-plugin
//! tallies.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use transpile::audit::{self, Auditor, Class, Forms, GroupRole, Host, Site};
use transpile::ir::{
    FormKey, PackageEvent, ResultOwner, ScriptKind, SimId, SimKind, VarRef, visit,
};
use transpile::obscript::{self, Compiled, DeclaredVar, NameTable, ScriptInput};
use transpile::source::{
    CondValue, SimSource, SourceBody, SourceCondition, SourceName, SourceScript,
};
use transpile::texts::TextTable;

use super::cosmetic;
use super::load::{ITEM_SIGS, Loaded, Placed};
use super::model::{
    CosmeticFunction, CosmeticNoop, FormRef, FrontEnd, FunctionUsage, Gameplay, QuestAudit,
    QuestFunction, Shares, Usage, Variable,
};

/// The condition function `GetIsID`.
const GET_IS_ID: u16 = 72;

/// Who a call site belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Owner {
    /// A script record.
    Script(u32),
    /// A quest's stage result scripts and stage-entry conditions.
    Stage(u32),
    /// A quest's own and objective-target conditions.
    Quest(u32),
    /// An INFO's result scripts and conditions.
    Info(u32),
    /// A terminal's item scripts and conditions.
    Terminal(u32),
    /// A package's event scripts and conditions.
    Package(u32),
    /// A message's button conditions.
    Message(u32),
}

/// A script call or a condition term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Script,
    Condition,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Condition => "condition",
        }
    }
}

/// Every site, its owner and kind, and what each owner names.
pub struct Analysis {
    pub sites: Vec<Site>,
    pub tags: Vec<(Owner, Kind)>,
    /// The forms each owner's code and conditions name.
    pub named: HashMap<Owner, BTreeSet<FormKey>>,
    pub front: FrontEnd,
    /// INFOs by quest.
    pub quest_infos: BTreeMap<u32, Vec<u32>>,
    /// The script of each quest that has one.
    pub quest_script: BTreeMap<u32, u32>,
    /// Embedded scripts with source, by owner kind.
    pub embedded: BTreeMap<String, u64>,
}

/// What the probe needs of the plugin's forms.
pub struct PluginForms<'a> {
    pub loaded: &'a Loaded,
    pub ref_base: HashMap<u32, u32>,
    /// Enable-group roots: parents of others, and references that start
    /// disabled with no parent.
    pub roots: std::collections::HashSet<u32>,
    /// References with an enable parent.
    pub children: std::collections::HashSet<u32>,
}

impl<'a> PluginForms<'a> {
    pub fn new(loaded: &'a Loaded) -> Self {
        Self {
            loaded,
            ref_base: loaded
                .placed
                .iter()
                .filter_map(|p| Some((p.form, p.base?)))
                .collect(),
            roots: loaded
                .placed
                .iter()
                .flat_map(|p| {
                    let lonely = (p.enable_parent.is_none() && p.disabled).then_some(p.form);
                    lonely.into_iter().chain(p.enable_parent)
                })
                .collect(),
            children: loaded
                .placed
                .iter()
                .filter(|p| p.enable_parent.is_some())
                .map(|p| p.form)
                .collect(),
        }
    }

    fn sig_text(&self, id: u32) -> Option<&str> {
        self.loaded
            .sigs
            .get(&id)
            .and_then(|s| std::str::from_utf8(s.as_bytes()).ok())
    }
}

impl Forms for PluginForms<'_> {
    fn sig(&self, form: &FormKey) -> Option<&str> {
        self.sig_text(self.loaded.id_of(form)?)
    }

    fn base_sig(&self, reference: &FormKey) -> Option<&str> {
        let id = self.loaded.id_of(reference)?;
        self.sig_text(*self.ref_base.get(&id)?)
    }

    fn group_role(&self, reference: &FormKey) -> GroupRole {
        match self.loaded.id_of(reference) {
            Some(id) if self.roots.contains(&id) => GroupRole::Root,
            Some(id) if self.children.contains(&id) => GroupRole::Child,
            _ => GroupRole::None,
        }
    }
}

fn exists(loaded: &Loaded, raw: u32) -> bool {
    raw != 0 && loaded.sigs.contains_key(&raw)
}

fn form(loaded: &Loaded, raw: u32) -> Option<FormKey> {
    exists(loaded, raw).then(|| loaded.key(raw))
}

fn declared(locals: &[fnv_esm::LocalVariable]) -> Vec<DeclaredVar> {
    locals
        .iter()
        .map(|l| DeclaredVar {
            index: l.index,
            name: l.name.clone().unwrap_or_default(),
            flags: l.flags,
        })
        .collect()
}

/// An embedded or record script as the transpiler reads it; `None` when
/// blank.
pub fn body(loaded: &Loaded, b: &fnv_esm::ScriptBody) -> Option<SourceBody> {
    let source = b.source.as_deref()?;
    if source.trim().is_empty() {
        return None;
    }
    Some(SourceBody {
        source: source.to_owned(),
        vars: declared(&b.locals),
        references: b
            .references
            .iter()
            .filter_map(|r| match r {
                fnv_esm::ScriptReference::Form(id) => Some(loaded.key(id.0)),
                fnv_esm::ScriptReference::Local(_) => None,
            })
            .collect(),
    })
}

/// A condition as the transpiler reads it.
pub fn condition(loaded: &Loaded, c: &fnv_esm::Condition) -> SourceCondition {
    let comparison = match c.comparison {
        fnv_esm::Comparison::Equal => "==".to_owned(),
        fnv_esm::Comparison::NotEqual => "!=".to_owned(),
        fnv_esm::Comparison::Greater => ">".to_owned(),
        fnv_esm::Comparison::GreaterOrEqual => ">=".to_owned(),
        fnv_esm::Comparison::Less => "<".to_owned(),
        fnv_esm::Comparison::LessOrEqual => "<=".to_owned(),
        fnv_esm::Comparison::Reserved(code) => code.to_string(),
    };
    let value = match c.value {
        fnv_esm::ConditionValue::Float(v) => CondValue::Literal(f64::from(v)),
        fnv_esm::ConditionValue::Global(id) => match form(loaded, id.0) {
            Some(global) => CondValue::Global(global),
            None => CondValue::Literal(0.0),
        },
    };
    SourceCondition {
        function: c.function_index(),
        comparison,
        value,
        param1: c.param1,
        param2: c.param2,
        param1_form: form(loaded, c.param1),
        param2_form: form(loaded, c.param2),
        run_on: c.run_on,
        // As the transpiler's loader: the run-on reference resolves
        // whether or not the plugin holds it (the player's reference is
        // no record).
        reference: (!c.reference.is_null()).then(|| loaded.key(c.reference.0)),
        is_or: c.is_or(),
    }
}

/// The source the name table is built from: every editor id, script,
/// quest script, reference base, base script, unique actor reference and
/// form list of the plugin.
pub fn sim_source(loaded: &Loaded, game: &str) -> SimSource {
    let mut source = SimSource {
        game: game.to_owned(),
        plugins: std::iter::once(loaded.plugin.clone())
            .chain(loaded.masters.iter().cloned())
            .collect(),
        ..SimSource::default()
    };
    // The plugin list puts masters first.
    source.plugins.rotate_left(1);
    let mut names: Vec<SourceName> = loaded
        .editor_ids
        .iter()
        .filter_map(|(id, editor_id)| {
            Some(SourceName {
                form: loaded.key(*id),
                sig: loaded.sig(*id)?,
                editor_id: editor_id.clone(),
            })
        })
        .collect();
    names.sort();
    source.names = names;
    let mut placed_actors: HashMap<u32, (u32, u32)> = HashMap::new();
    for p in &loaded.placed {
        let Some(base) = p.base else {
            continue;
        };
        if loaded.editor_ids.contains_key(&p.form) {
            source
                .ref_bases
                .insert(loaded.key(p.form), loaded.key(base));
        }
        if p.sig == fnv_esm::sigs::ACHR || p.sig == fnv_esm::sigs::ACRE {
            let entry = placed_actors.entry(base).or_insert((0, p.form));
            entry.0 += 1;
            entry.1 = entry.1.min(p.form);
        }
    }
    for (base, (count, reference)) in placed_actors {
        if count == 1 {
            source
                .unique_refs
                .insert(loaded.key(base), loaded.key(reference));
        }
    }
    for (record, script) in &loaded.scripts_of {
        source
            .base_scripts
            .insert(loaded.key(*record), loaded.key(*script));
    }
    for (id, script) in &loaded.scripts {
        source.scripts.insert(
            loaded.key(*id),
            SourceScript {
                editor_id: script.common.editor_id.clone(),
                script_type: script.body.header.map_or(0, |h| u32::from(h.script_type)),
                body: body(loaded, &script.body).unwrap_or_default(),
            },
        );
    }
    for (id, quest) in &loaded.quests {
        source.quests.insert(
            loaded.key(*id),
            transpile::source::SourceQuest {
                editor_id: quest.common.editor_id.clone(),
                name: None,
                script: quest
                    .common
                    .script
                    .filter(|s| !s.is_null())
                    .map(|s| loaded.key(s.0)),
                flags: quest.data.map_or(0, |d| d.flags),
                priority: quest.data.map_or(0, |d| d.priority),
                delay: quest.data.and_then(|d| d.delay),
                stages: Vec::new(),
                objectives: Vec::new(),
                conditions: Vec::new(),
            },
        );
    }
    for (id, list) in &loaded.form_lists {
        source.form_lists.insert(
            loaded.key(*id),
            list.forms.iter().map(|f| loaded.key(f.0)).collect(),
        );
    }
    source
}

/// One script to compile, with where its calls run and who owns them.
struct Job {
    owner: Owner,
    host: Host,
    id: SimId,
    editor_id: String,
    kind: ScriptKind,
    body: SourceBody,
    quest: Option<FormKey>,
    implicit: Option<(SimId, Vec<transpile::ir::VarDecl>)>,
}

/// The single speaker base of an INFO: `ANAM`, else its `GetIsID` terms
/// on the subject, when they name one base.
fn speaker(loaded: &Loaded, info: &fnv_esm::Info) -> Option<u32> {
    let mut bases: BTreeSet<u32> = info
        .conditions
        .iter()
        .filter(|c| c.function_index() == GET_IS_ID && c.run_on == 0 && exists(loaded, c.param1))
        .map(|c| c.param1)
        .collect();
    bases.extend(info.speaker.map(|s| s.0).filter(|s| exists(loaded, *s)));
    match bases.len() {
        1 => bases.into_iter().next(),
        _ => None,
    }
}

fn implicit(names: &NameTable, base: &FormKey) -> Option<(SimId, Vec<transpile::ir::VarDecl>)> {
    let script = names.base_script(base)?;
    let vars = names.script_vars(script)?.to_vec();
    Some((SimId::of(SimKind::Script, script), vars))
}

/// Compiles every script, gathers every condition, and classifies all of
/// them.
pub fn analyze(loaded: &Loaded, names: &NameTable, auditor: &Auditor, jobs: usize) -> Analysis {
    let mut analysis = Analysis {
        sites: Vec::new(),
        tags: Vec::new(),
        named: HashMap::new(),
        front: FrontEnd::default(),
        quest_infos: BTreeMap::new(),
        quest_script: BTreeMap::new(),
        embedded: BTreeMap::new(),
    };
    let mut work: Vec<Job> = Vec::new();
    // Quest scripts run in the dispatcher; one script may serve several
    // quests, and its bare names mean the first quest's variables.
    let mut quest_of_script: BTreeMap<u32, u32> = BTreeMap::new();
    for (id, quest) in &loaded.quests {
        if let Some(script) = quest.common.script.filter(|s| !s.is_null()) {
            analysis.quest_script.insert(*id, script.0);
            quest_of_script.entry(script.0).or_insert(*id);
        }
    }
    for (id, script) in &loaded.scripts {
        let Some(body) = body(loaded, &script.body) else {
            continue;
        };
        let kind = match script.body.header.map_or(0, |h| h.script_type) {
            1 => ScriptKind::Quest,
            0x100 => ScriptKind::Effect,
            _ => ScriptKind::Object,
        };
        let quest = match kind {
            ScriptKind::Quest => quest_of_script.get(id).map(|q| loaded.key(*q)),
            _ => None,
        };
        let host = if kind == ScriptKind::Quest {
            Host::Quest
        } else {
            Host::Object
        };
        let key = loaded.key(*id);
        work.push(Job {
            owner: Owner::Script(*id),
            host,
            id: SimId::of(SimKind::Script, &key),
            editor_id: script.common.editor_id.clone().unwrap_or_default(),
            kind,
            body,
            quest,
            implicit: None,
        });
    }
    let mut conditions: Vec<(Owner, Host, SimId, SourceCondition)> = Vec::new();
    for (id, quest) in &loaded.quests {
        let key = loaded.key(*id);
        let quest_id = SimId::of(SimKind::Quest, &key);
        let editor_id = quest.common.editor_id.clone().unwrap_or_default();
        // A quest's own conditions gate its dialogue: the lowering adds
        // them to every INFO of the quest and folds them per speaker, in
        // the speaker's program (`transpile::dialogue::quest_terms`, added
        // to each INFO's condition by `speaker_dialogue`); the quest
        // dispatcher never evaluates them. Probed as an INFO's condition.
        for c in &quest.conditions {
            conditions.push((
                Owner::Quest(*id),
                Host::Object,
                quest_id.clone(),
                condition(loaded, c),
            ));
        }
        for stage in &quest.stages {
            let stage_id = SimId::stage(&key, stage.index);
            for (n, entry) in stage.entries.iter().enumerate() {
                for c in &entry.conditions {
                    conditions.push((
                        Owner::Stage(*id),
                        Host::Quest,
                        stage_id.clone(),
                        condition(loaded, c),
                    ));
                }
                if let Some(b) = body(loaded, &entry.script) {
                    *analysis.embedded.entry("stage".to_owned()).or_default() += 1;
                    work.push(Job {
                        owner: Owner::Stage(*id),
                        host: Host::Quest,
                        id: SimId::stage_script(&key, stage.index, n as u32),
                        editor_id: editor_id.clone(),
                        kind: ScriptKind::Result(ResultOwner::Stage(stage_id.clone())),
                        body: b,
                        quest: Some(key.clone()),
                        implicit: None,
                    });
                }
            }
        }
        for objective in &quest.objectives {
            for target in &objective.targets {
                for c in &target.conditions {
                    conditions.push((
                        Owner::Quest(*id),
                        Host::Quest,
                        quest_id.clone(),
                        condition(loaded, c),
                    ));
                }
            }
        }
    }
    for (id, _topic, info) in &loaded.infos {
        let key = loaded.key(*id);
        let info_id = SimId::of(SimKind::Info, &key);
        if let Some(q) = info.quest.filter(|q| !q.is_null()) {
            analysis.quest_infos.entry(q.0).or_default().push(*id);
        }
        let speaker_vars = speaker(loaded, info).and_then(|s| implicit(names, &loaded.key(s)));
        for c in &info.conditions {
            conditions.push((
                Owner::Info(*id),
                Host::Object,
                info_id.clone(),
                condition(loaded, c),
            ));
        }
        for (sub, owner, script) in [
            (
                transpile::ir::script_sub::INFO_BEGIN,
                ResultOwner::InfoBegin(info_id.clone()),
                &info.result_begin,
            ),
            (
                transpile::ir::script_sub::INFO_END,
                ResultOwner::InfoEnd(info_id.clone()),
                &info.result_end,
            ),
        ] {
            if let Some(b) = body(loaded, script) {
                *analysis.embedded.entry("info".to_owned()).or_default() += 1;
                work.push(Job {
                    owner: Owner::Info(*id),
                    host: Host::Object,
                    id: SimId::result_script(&key, sub),
                    editor_id: key.as_str().to_owned(),
                    kind: ScriptKind::Result(owner),
                    body: b,
                    quest: None,
                    implicit: speaker_vars.clone(),
                });
            }
        }
    }
    for (id, terminal) in &loaded.terminals {
        let key = loaded.key(*id);
        for (seq, item) in terminal.items.iter().enumerate() {
            let item_id = SimId::new(SimKind::MenuItem, key.clone(), seq as u32);
            for c in &item.conditions {
                conditions.push((
                    Owner::Terminal(*id),
                    Host::Object,
                    item_id.clone(),
                    condition(loaded, c),
                ));
            }
            if let Some(b) = body(loaded, &item.script) {
                *analysis.embedded.entry("terminal".to_owned()).or_default() += 1;
                work.push(Job {
                    owner: Owner::Terminal(*id),
                    host: Host::Object,
                    id: SimId::result_script(
                        &key,
                        transpile::ir::script_sub::MENU_ITEM + seq as u32,
                    ),
                    editor_id: terminal.common.editor_id.clone().unwrap_or_default(),
                    kind: ScriptKind::Result(ResultOwner::MenuItem(item_id)),
                    body: b,
                    quest: None,
                    implicit: None,
                });
            }
        }
    }
    for (id, package) in &loaded.packages {
        let key = loaded.key(*id);
        let package_id = SimId::of(SimKind::Package, &key);
        for c in &package.conditions {
            conditions.push((
                Owner::Package(*id),
                Host::Object,
                package_id.clone(),
                condition(loaded, c),
            ));
        }
        for (name, event) in package.events() {
            let (sub, which) = match name {
                "on begin" => (
                    transpile::ir::script_sub::PACKAGE_BEGIN,
                    PackageEvent::Begin,
                ),
                "on end" => (transpile::ir::script_sub::PACKAGE_END, PackageEvent::End),
                _ => (
                    transpile::ir::script_sub::PACKAGE_CHANGE,
                    PackageEvent::Change,
                ),
            };
            if let Some(b) = body(loaded, &event.script) {
                *analysis.embedded.entry("package".to_owned()).or_default() += 1;
                work.push(Job {
                    owner: Owner::Package(*id),
                    host: Host::Object,
                    id: SimId::result_script(&key, sub),
                    editor_id: package.common.editor_id.clone().unwrap_or_default(),
                    kind: ScriptKind::Result(ResultOwner::PackageEvent(package_id.clone(), which)),
                    body: b,
                    quest: None,
                    implicit: None,
                });
            }
        }
    }
    for (id, message) in &loaded.messages {
        let key = loaded.key(*id);
        let message_id = SimId::of(SimKind::Text, &key);
        for button in &message.buttons {
            for c in &button.conditions {
                conditions.push((
                    Owner::Message(*id),
                    Host::Object,
                    message_id.clone(),
                    condition(loaded, c),
                ));
            }
        }
    }

    // Compile, on up to `jobs` threads; each keeps its own text table
    // (texts are not part of the audit).
    let threads = jobs.max(1).min(work.len().max(1));
    let chunk = work.len().div_ceil(threads).max(1);
    let compiled: Vec<(usize, Compiled)> = std::thread::scope(|scope| {
        let handles: Vec<_> = work
            .chunks(chunk)
            .enumerate()
            .map(|(part_index, part)| {
                scope.spawn(move || {
                    let mut texts = TextTable::with_labels();
                    part.iter()
                        .enumerate()
                        .map(|(i, job)| {
                            let input = ScriptInput {
                                id: job.id.clone(),
                                editor_id: job.editor_id.clone(),
                                kind: job.kind.clone(),
                                source: &job.body.source,
                                declared: &job.body.vars,
                                references: &job.body.references,
                                quest: job.quest.clone(),
                                implicit: job.implicit.clone(),
                            };
                            (
                                part_index * chunk + i,
                                obscript::compile(&input, names, &mut texts),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    let mut unresolved: BTreeMap<String, u64> = BTreeMap::new();
    for (index, compiled) in &compiled {
        let job = &work[*index];
        let sites = audit::script_sites(compiled, job.host);
        analysis.front.scripts += 1;
        if compiled
            .script
            .diagnostics
            .iter()
            .any(|d| d.severity == transpile::diag::Severity::Error)
        {
            analysis.front.scripts_with_errors += 1;
        }
        analysis.front.unparsed_statements += u64::from(sites.unparsed);
        for name in sites.unresolved {
            *unresolved.entry(name.to_ascii_lowercase()).or_default() += 1;
        }
        for site in sites.sites {
            analysis.sites.push(site);
            analysis.tags.push((job.owner, Kind::Script));
        }
        let named = analysis.named.entry(job.owner).or_default();
        named.extend(compiled.named.iter().map(|n| n.form.clone()));
        for block in &compiled.script.blocks {
            visit::vars_in_stmts(&block.body, &mut |var| {
                if let VarRef::Global(id) = var {
                    named.insert(id.form.clone());
                }
            });
        }
    }
    analysis.front.unresolved_names = unresolved.values().sum();
    let mut top: Vec<(String, u64)> = unresolved.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(25);
    analysis.front.unresolved_top = top;

    for (owner, host, id, c) in &conditions {
        analysis
            .sites
            .push(audit::condition_site(c, id, names, *host));
        analysis.tags.push((*owner, Kind::Condition));
        let named = analysis.named.entry(*owner).or_default();
        named.extend(c.param1_form.iter().cloned());
        named.extend(c.param2_form.iter().cloned());
        named.extend(c.reference.iter().cloned());
        if let CondValue::Global(g) = &c.value {
            named.insert(g.clone());
        }
    }

    let forms = PluginForms::new(loaded);
    auditor.classify(&mut analysis.sites, &forms, jobs);
    analysis.front.probes = auditor.probes() as u64;
    analysis.front.bad_records = loaded.bad.len() as u64;
    analysis
}

/// A form as the report names it.
pub fn form_ref(loaded: &Loaded, id: u32) -> FormRef {
    FormRef {
        form: loaded.key(id).to_string(),
        sig: loaded.sig(id).unwrap_or_default(),
        editor_id: loaded.editor_ids.get(&id).cloned(),
    }
}

/// The class of a site (unclassified ones are unknown).
pub fn class_of(site: &Site) -> Class {
    site.verdict.as_ref().map_or(Class::Unknown, |v| v.class)
}

fn reason_of(site: &Site) -> String {
    site.verdict
        .as_ref()
        .map(|v| v.reason.clone())
        .unwrap_or_default()
}

/// The display name of a function: names the table does not have are
/// grouped without case and shown in their commonest spelling.
fn grouping_key(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Whole-plugin usage of one kind.
pub fn usage(analysis: &Analysis, kind: Kind, quest_owners: &HashMap<Owner, Vec<u32>>) -> Usage {
    #[derive(Default)]
    struct Acc {
        spellings: BTreeMap<String, u64>,
        by_class: BTreeMap<Class, u64>,
        cosmetic: u64,
        reasons: BTreeMap<String, u64>,
        blocker_reasons: BTreeMap<String, u64>,
        quests: BTreeSet<u32>,
        quests_blocked: BTreeSet<u32>,
        quests_gameplay_blocked: BTreeSet<u32>,
    }
    let mut acc: BTreeMap<String, Acc> = BTreeMap::new();
    let mut usage = Usage::default();
    let mut gameplay = Gameplay::default();
    for class in Class::ALL {
        usage.by_class.insert(class.name().to_owned(), 0);
        usage.distinct_by_class.insert(class.name().to_owned(), 0);
        gameplay.by_class.insert(class.name().to_owned(), 0);
    }
    for (site, (owner, k)) in analysis.sites.iter().zip(&analysis.tags) {
        if *k != kind {
            continue;
        }
        let class = class_of(site);
        let cosmetic = cosmetic::site_is_cosmetic(kind, site);
        usage.calls += 1;
        *usage.by_class.entry(class.name().to_owned()).or_default() += 1;
        if cosmetic {
            gameplay.cosmetic_noop += 1;
        } else {
            gameplay.calls += 1;
            *gameplay
                .by_class
                .entry(class.name().to_owned())
                .or_default() += 1;
        }
        let a = acc.entry(grouping_key(&site.name)).or_default();
        *a.spellings.entry(site.name.clone()).or_default() += 1;
        *a.by_class.entry(class).or_default() += 1;
        a.cosmetic += u64::from(cosmetic);
        let reason = reason_of(site);
        if !reason.is_empty() {
            if class.is_blocker() && !cosmetic {
                *a.blocker_reasons.entry(reason.clone()).or_default() += 1;
            }
            *a.reasons.entry(reason).or_default() += 1;
        }
        if let Some(quests) = quest_owners.get(owner) {
            a.quests.extend(quests.iter().copied());
            if class.is_blocker() {
                a.quests_blocked.extend(quests.iter().copied());
                if !cosmetic {
                    a.quests_gameplay_blocked.extend(quests.iter().copied());
                }
            }
        }
    }
    for a in acc.into_values() {
        let name = a
            .spellings
            .iter()
            .max_by(|x, y| x.1.cmp(y.1).then(y.0.cmp(x.0)))
            .map(|(s, _)| s.clone())
            .unwrap_or_default();
        let calls: u64 = a.by_class.values().sum();
        let class = a
            .by_class
            .iter()
            .max_by(|x, y| x.1.cmp(y.1).then(x.0.cmp(y.0)))
            .map_or(Class::Unknown, |(c, _)| *c);
        *usage
            .distinct_by_class
            .entry(class.name().to_owned())
            .or_default() += 1;
        let top = |map: BTreeMap<String, u64>| {
            let mut out: Vec<(String, u64)> = map.into_iter().collect();
            out.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
            out.truncate(3);
            out
        };
        let reasons = top(a.reasons);
        let blocker_reasons = top(a.blocker_reasons);
        let blocker_calls: u64 = a
            .by_class
            .iter()
            .filter(|(c, _)| c.is_blocker())
            .map(|(_, n)| n)
            .sum();
        usage.functions.push(FunctionUsage {
            name,
            calls,
            by_class: a
                .by_class
                .iter()
                .map(|(c, n)| (c.name().to_owned(), *n))
                .collect(),
            class: class.name().to_owned(),
            blocker_calls,
            quests: a.quests.len() as u64,
            quests_blocked: a.quests_blocked.len() as u64,
            reasons,
            blocker_reasons,
            cosmetic_noop_calls: a.cosmetic,
            gameplay_blocker_calls: blocker_calls - a.cosmetic,
            quests_gameplay_blocked: a.quests_gameplay_blocked.len() as u64,
        });
    }
    usage.distinct = usage.functions.len() as u64;
    usage.functions.sort_by(|a, b| a.name.cmp(&b.name));
    usage.shares = Shares::of(&usage.by_class, usage.calls);
    if kind == Kind::Script {
        gameplay.shares = Shares::of(&gameplay.by_class, gameplay.calls);
        usage.gameplay = Some(gameplay);
    }
    usage
}

/// The `cosmetic_noop` class over every script call.
pub fn cosmetic_noop(analysis: &Analysis, scripts: &Usage) -> CosmeticNoop {
    // Grouped as the script function list groups names, and shown with
    // its spelling.
    let shown: BTreeMap<String, &str> = scripts
        .functions
        .iter()
        .map(|f| (grouping_key(&f.name), f.name.as_str()))
        .collect();
    let mut by_function: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut calls = 0;
    for (site, (_, kind)) in analysis.sites.iter().zip(&analysis.tags) {
        if !cosmetic::site_is_cosmetic(*kind, site) {
            continue;
        }
        calls += 1;
        let key = grouping_key(&site.name);
        let name = shown.get(&key).map_or(site.name.as_str(), |s| s);
        *by_function
            .entry(name.to_owned())
            .or_default()
            .entry(class_of(site).name().to_owned())
            .or_default() += 1;
    }
    CosmeticNoop {
        definition: cosmetic::DEFINITION.to_owned(),
        table: cosmetic::listing(),
        calls,
        functions: by_function
            .into_iter()
            .map(|(name, by_class)| CosmeticFunction {
                name,
                calls: by_class.values().sum(),
                by_class,
            })
            .collect(),
    }
}

/// The type words of a script's declarations, by lowercase name.
fn declared_types(source: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in source.lines() {
        let line = line.split(';').next().unwrap_or_default();
        let mut words = line.split_whitespace();
        let (Some(first), Some(name)) = (words.next(), words.next()) else {
            continue;
        };
        let ty = match first.to_ascii_lowercase().as_str() {
            "short" | "int" => "short",
            "long" => "long",
            "float" => "float",
            "ref" | "reference" => "ref",
            _ => continue,
        };
        out.entry(name.to_ascii_lowercase())
            .or_insert_with(|| ty.to_owned());
    }
    out
}

/// A quest script's variables with their types.
pub fn quest_variables(loaded: &Loaded, script: u32) -> Vec<Variable> {
    let Some(record) = loaded.scripts.get(&script) else {
        return Vec::new();
    };
    let Some(b) = body(loaded, &record.body) else {
        // No source: the record's variable list alone.
        return record
            .body
            .locals
            .iter()
            .map(|l| Variable {
                index: l.index,
                name: l.name.clone().unwrap_or_default(),
                ty: if l.flags & 1 != 0 { "int" } else { "float" }.to_owned(),
            })
            .collect();
    };
    let types = declared_types(&b.source);
    obscript::declarations(&b.source, &b.vars)
        .into_iter()
        .map(|v| Variable {
            index: v.index,
            ty: types
                .get(&v.name.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| {
                    match v.ty {
                        transpile::ir::VarTy::Int => "int",
                        transpile::ir::VarTy::Float => "float",
                        transpile::ir::VarTy::Ref => "ref",
                    }
                    .to_owned()
                }),
            name: v.name,
        })
        .collect()
}

/// Where placed references stand, for the location lists.
pub struct Places<'a> {
    loaded: &'a Loaded,
    placed: HashMap<u32, &'a Placed>,
    grid: HashMap<(u32, i32, i32), u32>,
}

impl<'a> Places<'a> {
    pub fn new(loaded: &'a Loaded) -> Self {
        Self {
            loaded,
            placed: loaded.placed.iter().map(|p| (p.form, p)).collect(),
            grid: loaded
                .cells
                .iter()
                .filter_map(|(id, c)| {
                    let (x, y) = c.grid?;
                    Some(((c.world?, x, y), *id))
                })
                .collect(),
        }
    }

    pub fn placed(&self, id: u32) -> Option<&'a Placed> {
        self.placed.get(&id).copied()
    }

    /// The cell a reference stands in: its own cell, or, filed in a
    /// worldspace's persistent cell, the grid cell of its position.
    pub fn standing_cell(&self, p: &Placed) -> Option<u32> {
        let cell = p.cell?;
        let row = self.loaded.cells.get(&cell)?;
        if row.interior || row.grid.is_some() {
            return Some(cell);
        }
        let world = row.world.or(p.world)?;
        let x = (p.position[0] / 4096.0).floor() as i32;
        let y = (p.position[1] / 4096.0).floor() as i32;
        self.grid.get(&(world, x, y)).copied().or(Some(cell))
    }

    /// The worldspace of an exterior reference.
    pub fn world_of(&self, p: &Placed) -> Option<u32> {
        let cell = p.cell.and_then(|c| self.loaded.cells.get(&c));
        if cell.is_some_and(|c| c.interior) {
            return None;
        }
        cell.and_then(|c| c.world).or(p.world)
    }
}

/// Calls of one function and their reasons.
type FunctionTally = (u64, BTreeMap<String, u64>);

/// The per-quest rows.
pub fn quests(loaded: &Loaded, analysis: &Analysis, places: &Places<'_>) -> Vec<QuestAudit> {
    // Sites by owner.
    let mut by_owner: HashMap<Owner, Vec<usize>> = HashMap::new();
    for (i, (owner, _)) in analysis.tags.iter().enumerate() {
        by_owner.entry(*owner).or_default().push(i);
    }
    let character_sigs = ["NPC_", "CREA", "LVLN", "LVLC"];
    let item_sigs: BTreeSet<&str> = ITEM_SIGS.iter().copied().chain(["TERM", "LVLI"]).collect();
    let info_rows: HashMap<u32, (Option<u32>, &fnv_esm::Info)> = loaded
        .infos
        .iter()
        .map(|(id, topic, info)| (*id, (*topic, info)))
        .collect();
    let mut out = Vec::new();
    for (id, quest) in &loaded.quests {
        let mut owners = vec![Owner::Stage(*id), Owner::Quest(*id)];
        let script = analysis.quest_script.get(id).copied();
        if let Some(s) = script {
            owners.push(Owner::Script(s));
        }
        let infos = analysis.quest_infos.get(id).cloned().unwrap_or_default();
        owners.extend(infos.iter().map(|i| Owner::Info(*i)));
        let mut topics: BTreeSet<u32> = BTreeSet::new();
        for info_id in &infos {
            if let Some((topic, _)) = info_rows.get(info_id) {
                topics.extend(topic.iter().copied());
            }
        }
        // Named forms, with the objective targets and the INFO speakers.
        let mut named: BTreeSet<u32> = BTreeSet::new();
        for owner in &owners {
            if let Some(forms) = analysis.named.get(owner) {
                named.extend(forms.iter().filter_map(|f| loaded.id_of(f)));
            }
        }
        for objective in &quest.objectives {
            for target in &objective.targets {
                if exists(loaded, target.target.0) {
                    named.insert(target.target.0);
                }
            }
        }
        for info_id in &infos {
            if let Some((_, info)) = info_rows.get(info_id)
                && let Some(s) = info.speaker.filter(|s| exists(loaded, s.0))
            {
                named.insert(s.0);
            }
        }
        named.remove(id);
        let mut globals = BTreeSet::new();
        let mut characters = BTreeSet::new();
        let mut items = BTreeSet::new();
        let mut locations = BTreeSet::new();
        for form in &named {
            let Some(sig) = loaded.sig(*form) else {
                continue;
            };
            match sig.as_str() {
                "GLOB" => {
                    globals.insert(*form);
                }
                "CELL" | "WRLD" => {
                    locations.insert(*form);
                }
                s if character_sigs.contains(&s) => {
                    characters.insert(*form);
                }
                s if item_sigs.contains(s) => {
                    items.insert(*form);
                }
                "REFR" | "ACHR" | "ACRE" => {
                    let Some(p) = places.placed(*form) else {
                        continue;
                    };
                    if let Some(base) = p.base
                        && let Some(base_sig) = loaded.sig(base)
                    {
                        if character_sigs.contains(&base_sig.as_str()) {
                            characters.insert(base);
                        } else if item_sigs.contains(base_sig.as_str()) {
                            items.insert(base);
                        }
                    }
                    if let Some(cell) = places.standing_cell(p) {
                        locations.insert(cell);
                    }
                    if let Some(world) = places.world_of(p) {
                        locations.insert(world);
                    }
                }
                _ => {}
            }
        }
        let mut functions: BTreeMap<(String, String, Class, bool), FunctionTally> = BTreeMap::new();
        let mut script_classes: BTreeMap<String, u64> = Class::ALL
            .iter()
            .map(|c| (c.name().to_owned(), 0))
            .collect();
        let mut condition_classes = script_classes.clone();
        let mut script_cosmetic_noop = 0;
        for owner in &owners {
            for &i in by_owner.get(owner).map_or(&[][..], Vec::as_slice) {
                let site = &analysis.sites[i];
                let kind = analysis.tags[i].1;
                let class = class_of(site);
                let cosmetic = cosmetic::site_is_cosmetic(kind, site);
                script_cosmetic_noop += u64::from(cosmetic);
                let tally = match kind {
                    Kind::Script => &mut script_classes,
                    Kind::Condition => &mut condition_classes,
                };
                *tally.entry(class.name().to_owned()).or_default() += 1;
                let entry = functions
                    .entry((kind.name().to_owned(), site.name.clone(), class, cosmetic))
                    .or_default();
                entry.0 += 1;
                let reason = reason_of(site);
                if !reason.is_empty() {
                    *entry.1.entry(reason).or_default() += 1;
                }
            }
        }
        let functions = functions
            .into_iter()
            .map(
                |((kind, name, class, cosmetic_noop), (calls, reasons))| QuestFunction {
                    kind,
                    name,
                    class: class.name().to_owned(),
                    calls,
                    reason: reasons
                        .into_iter()
                        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
                        .map(|(r, _)| r)
                        .unwrap_or_default(),
                    cosmetic_noop,
                },
            )
            .collect();
        let data = quest.data.unwrap_or_default();
        out.push(QuestAudit {
            form: loaded.key(*id).to_string(),
            editor_id: quest.common.editor_id.clone(),
            priority: data.priority,
            flags: data.flags,
            start_enabled: data.flags & 1 != 0,
            delay: data.delay,
            script: script.map(|s| form_ref(loaded, s)),
            stages: quest.stages.iter().map(|s| s.index).collect(),
            stage_entries: quest.stages.iter().map(|s| s.entries.len() as u32).sum(),
            objectives: quest.objectives.iter().map(|o| o.index).collect(),
            variables: script.map_or_else(Vec::new, |s| quest_variables(loaded, s)),
            globals: globals.iter().map(|f| form_ref(loaded, *f)).collect(),
            characters: characters.iter().map(|f| form_ref(loaded, *f)).collect(),
            items: items.iter().map(|f| form_ref(loaded, *f)).collect(),
            locations: locations.iter().map(|f| form_ref(loaded, *f)).collect(),
            infos: infos.len() as u32,
            topics: topics.len() as u32,
            script_classes,
            script_cosmetic_noop,
            condition_classes,
            functions,
        });
    }
    out
}

/// For each owner, the quests whose rows include it.
pub fn quest_owners(analysis: &Analysis, loaded: &Loaded) -> HashMap<Owner, Vec<u32>> {
    let mut out: HashMap<Owner, Vec<u32>> = HashMap::new();
    for id in loaded.quests.keys() {
        out.entry(Owner::Stage(*id)).or_default().push(*id);
        out.entry(Owner::Quest(*id)).or_default().push(*id);
        if let Some(s) = analysis.quest_script.get(id) {
            out.entry(Owner::Script(*s)).or_default().push(*id);
        }
        for info in analysis.quest_infos.get(id).map_or(&[][..], Vec::as_slice) {
            out.entry(Owner::Info(*info)).or_default().push(*id);
        }
    }
    for list in out.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    out
}

/// The characters each quest references, as form ids (for the skeleton
/// inventory).
pub fn quest_characters(rows: &[QuestAudit], loaded: &Loaded) -> Vec<BTreeSet<u32>> {
    rows.iter()
        .map(|q| {
            q.characters
                .iter()
                .filter_map(|c| loaded.id_of(&FormKey(c.form.clone())))
                .collect()
        })
        .collect()
}
