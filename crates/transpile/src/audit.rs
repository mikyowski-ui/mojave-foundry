//! Whole-game classification for the storyline audit (`mojave-convert
//! audit-story`): every script function call and every condition function
//! of a plugin, classified by what this crate's own front end and lowering
//! do with it. Nothing here is a hand-kept list of functions: the front
//! end's signature table ([`crate::obscript::functions`]) and condition
//! table ([`crate::cond::functions`]) decide what they decide, and every
//! call they keep is lowered by [`crate::lower_layer`] in a small probe
//! module, whose counts say what the code generator did.
//!
//! # The five classes ([`Class`])
//!
//! - `supported`: lowered to real Fallout 2 words with no facts beyond the
//!   module (no placement index, no PIDs, no map cells), or folded by the
//!   front end into a plain expression (`GetSelf`, `GetGlobalValue`), or a
//!   condition that is a variable read.
//! - `supported_given_facts`: lowered to real words only when the map
//!   facts a built layer has are given (placed references with slots and
//!   object ids, PIDs, the cells each map stands for); without them the
//!   same call reads a constant or emits nothing.
//! - `fallback`: lowered to a constant or a notice with a recorded reason
//!   (the lowering's fallback count), also with every fact given; for a
//!   condition, a term the condition table takes with a fixed value, or
//!   one whose parameter or run-on target the lowering cannot name.
//! - `dropped`: the statement is removed (the lowering's dropped count, or
//!   nothing emitted), also with every fact given; and every call inside a
//!   block type the lowering does not run (`MenuMode`, the effect blocks,
//!   an `OnAdd`, `OnEquip` or `OnUnequip` filtered on another actor or
//!   container than the player, ...).
//! - `unknown`: the front end has no entry: a script function the
//!   signature table does not have, a call whose reference does not
//!   resolve, or a condition function index with no row in the condition
//!   table.
//!
//! # The probe
//!
//! A call the front end keeps is lowered by capability: its arguments are
//! mapped to stand-ins of the same record type in a synthetic module (a
//! quest with stages and objectives and a quest script, an actor with an
//! object script, a dialogue topic, a terminal, a note, a message, a
//! global, items, a leveled list, a door, a container, a cell and its
//! worldspace, a placed reference of each), placed in the probe actor's
//! object script ([`Host::Object`]) or the probe quest's script
//! ([`Host::Quest`]) as a statement or as a value, and lowered twice:
//! with [`LowerFacts::default`] (no facts) and with the probe's full
//! facts. The difference of the counts against the same module without
//! the call is the call's outcome. Probes are cached by their mapped form,
//! so a whole game lowers a few thousand small modules.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::cond::{self, CondUses};
use crate::diag::Category;
use crate::ir::{
    BaseFiles, Call, Cond, Event, Expr, FormKey, Func, Module, PlacedGroup, PlacedKind, PlacedLock,
    PlacedObject, Placement, RefExpr, SimConfig, SimId, SimKind, SimSlice, Stmt, TextId, VarRef,
    VarTy, visit,
};
use crate::lowered::{CellFact, Counts, LowerFacts, SectionCounts};
use crate::obscript::ast::{CallAst, ExprAst, StmtAst, StmtKind};
use crate::obscript::functions::{self, Status};
use crate::obscript::{Compiled, DeclaredVar, NameTable};
use crate::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceCell, SourceCondition, SourceFaction,
    SourceGlobal, SourceInfo, SourceLeveled, SourceLocation, SourceLogEntry, SourceMarker,
    SourceMenuItem, SourceMessage, SourceName, SourceNote, SourceObjective, SourcePackage,
    SourceQuest, SourceRef, SourceReputation, SourceResponse, SourceScript, SourceStage,
    SourceTerminal, SourceTopic,
};
use crate::{TranspileError, build_module, lower_layer};

/// What the lowering does with one call or condition term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// Lowered to real words with no facts beyond the module.
    Supported,
    /// Lowered to real words only with a built layer's map facts.
    SupportedGivenFacts,
    /// Lowered to a constant or a notice, with a recorded reason.
    Fallback,
    /// The statement is removed.
    Dropped,
    /// The front end has no entry for it.
    Unknown,
}

impl Class {
    /// Every class, in report order.
    pub const ALL: [Class; 5] = [
        Class::Supported,
        Class::SupportedGivenFacts,
        Class::Fallback,
        Class::Dropped,
        Class::Unknown,
    ];

    /// The name the report uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::SupportedGivenFacts => "supported_given_facts",
            Self::Fallback => "fallback",
            Self::Dropped => "dropped",
            Self::Unknown => "unknown",
        }
    }

    /// The class's definition, for the report header.
    pub fn definition(self) -> &'static str {
        match self {
            Self::Supported => {
                "lowered to real Fallout 2 words with no facts beyond the module (no placement \
                 index, no PIDs, no map cells), or folded by the front end into a plain \
                 expression; for a condition, also a variable read"
            }
            Self::SupportedGivenFacts => {
                "lowered to real words only when a built layer's map facts are given (placed \
                 references with slots and object ids, PIDs, the cells each map stands for); \
                 without them the call reads a constant or emits nothing"
            }
            Self::Fallback => {
                "lowered to a constant or a notice with a recorded reason, even with every fact \
                 given; for a condition, a term the condition table takes with a fixed value, or \
                 whose parameter or run-on target the lowering cannot name"
            }
            Self::Dropped => {
                "the statement is removed (counted as dropped, or nothing emitted), even with \
                 every fact given; also every call in a block type the lowering does not run"
            }
            Self::Unknown => {
                "the front end has no entry: a function not in the transpiler's signature table, \
                 a call whose reference does not resolve, or a condition function index with no \
                 row in the condition table"
            }
        }
    }

    /// Whether the class counts as a blocker in the report (everything but
    /// the two supported classes).
    pub fn is_blocker(self) -> bool {
        !matches!(self, Self::Supported | Self::SupportedGivenFacts)
    }
}

/// Where a probed call runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Host {
    /// A quest script or a stage result script (the quest dispatcher).
    Quest,
    /// An object script, a dialogue result script, a terminal item, a
    /// package event, a dialogue or package condition (a critter program).
    Object,
}

/// How a call's result is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Context {
    /// A statement: the value is not used.
    Statement,
    /// A value: an expression, a condition term.
    Value,
}

/// A classification and its reason.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Verdict {
    /// The class.
    pub class: Class,
    /// Why, in the lowering's own words where it gives some; empty for a
    /// plain compile.
    pub reason: String,
}

impl Verdict {
    fn new(class: Class, reason: impl Into<String>) -> Self {
        Self {
            class,
            reason: reason.into(),
        }
    }
}

/// One call or condition term to classify.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    /// The function: the table's canonical name, or the name as written
    /// for a function the table does not have, or `(index n)` for a
    /// condition function with no name.
    pub name: String,
    /// How its value is used.
    pub context: Context,
    /// Where it runs.
    pub host: Host,
    /// The classification; `None` until [`Auditor::classify`] probes
    /// [`Self::call`].
    pub verdict: Option<Verdict>,
    /// The call to probe, when the front end kept one.
    pub call: Option<Call>,
}

/// The call sites of one compiled script.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptSites {
    /// Every call, in order.
    pub sites: Vec<Site>,
    /// Statements that did not parse (their calls are not counted).
    pub unparsed: u32,
    /// Bare names in expressions that resolve to nothing: an unknown
    /// function with no arguments, or a misspelt variable (not counted as
    /// calls).
    pub unresolved: Vec<String>,
}

/// The name a block's event is written with.
fn event_name(event: &Event) -> String {
    match event {
        Event::Other(name) => name.clone(),
        other => {
            let text = format!("{other:?}");
            text.split(['(', ' ', '{'])
                .next()
                .unwrap_or_default()
                .to_owned()
        }
    }
}

fn ir_calls(stmts: &[Stmt], f: &mut dyn FnMut(&Call, Context)) {
    fn expr(e: &Expr, f: &mut dyn FnMut(&Call, Context)) {
        visit::exprs_in_expr(e, &mut |inner| {
            if let Expr::Call(call) = inner {
                f(call, Context::Value);
            }
        });
    }
    for stmt in stmts {
        match stmt {
            Stmt::Set(_, value) => expr(value, f),
            Stmt::If { arms, otherwise } => {
                for (cond, body) in arms {
                    expr(cond, f);
                    ir_calls(body, f);
                }
                ir_calls(otherwise, f);
            }
            Stmt::Call(call) => {
                f(call, Context::Statement);
                for arg in &call.args {
                    expr(arg, f);
                }
            }
            Stmt::Return => {}
        }
    }
}

fn ast_calls(stmts: &[StmtAst], f: &mut dyn FnMut(&CallAst, Context), invalid: &mut u32) {
    fn expr(e: &ExprAst, f: &mut dyn FnMut(&CallAst, Context)) {
        match e {
            ExprAst::Call(call) => {
                f(call, Context::Value);
                call.args.iter().for_each(|a| expr(a, f));
            }
            ExprAst::Unary(_, inner, _) => expr(inner, f),
            ExprAst::Binary(_, a, b, _) => {
                expr(a, f);
                expr(b, f);
            }
            _ => {}
        }
    }
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Set { value, .. } => expr(value, f),
            StmtKind::If { arms, otherwise } => {
                for (cond, body) in arms {
                    expr(cond, f);
                    ast_calls(body, f, invalid);
                }
                ast_calls(otherwise, f, invalid);
            }
            StmtKind::Call(call) => {
                f(call, Context::Statement);
                call.args.iter().for_each(|a| expr(a, f));
            }
            StmtKind::Return => {}
            StmtKind::Invalid => *invalid += 1,
        }
    }
}

/// Every call of a compiled script: the calls the front end kept (from the
/// IR, to be probed unless the front end already decided them) and the
/// calls it folded (from the syntax tree).
pub fn script_sites(compiled: &Compiled, host: Host) -> ScriptSites {
    let mut out = ScriptSites::default();
    let ast_bodies: Vec<&[StmtAst]> = if compiled.ast.blocks.is_empty() {
        vec![compiled.ast.body.as_slice()]
    } else {
        compiled
            .ast
            .blocks
            .iter()
            .map(|b| b.body.as_slice())
            .collect()
    };
    for (i, block) in compiled.script.blocks.iter().enumerate() {
        let watched = crate::item_events::watcher_runs(&block.event);
        let runs = crate::obscript::is_supported(&block.event) && watched;
        let not_run = || {
            Verdict::new(
                Class::Dropped,
                if watched {
                    format!(
                        "in a {} block, which the lowering does not run",
                        event_name(&block.event)
                    )
                } else {
                    format!(
                        "in a {} block filtered on another actor or container than the player, \
                         which the item watcher does not run",
                        event_name(&block.event)
                    )
                },
            )
        };
        ir_calls(&block.body, &mut |call, context| {
            let written = match &call.func {
                Func::Known(id) => id.name().to_owned(),
                Func::Unsupported { name } => name.clone(),
            };
            let sig = functions::lookup(&written);
            if sig.is_some_and(|s| s.status == Status::Folded) {
                // Counted from the syntax tree below.
                return;
            }
            let verdict = match (&call.func, sig) {
                _ if !runs => Some(not_run()),
                (_, None) => Some(Verdict::new(
                    Class::Unknown,
                    "not in the transpiler's signature table",
                )),
                (Func::Unsupported { .. }, Some(s)) if s.status == Status::Compiled => Some(
                    Verdict::new(Class::Unknown, "the reference it runs on does not resolve"),
                ),
                _ => None,
            };
            out.sites.push(Site {
                name: sig.map_or(written, |s| s.name.to_owned()),
                context,
                host,
                call: verdict.is_none().then(|| call.clone()),
                verdict,
            });
        });
        if let Some(body) = ast_bodies.get(i) {
            let mut invalid = 0;
            ast_calls(
                body,
                &mut |call, context| {
                    let Some(sig) = functions::lookup(&call.name.text) else {
                        return;
                    };
                    if sig.status != Status::Folded {
                        return;
                    }
                    let verdict = if !runs {
                        not_run()
                    } else if context == Context::Statement {
                        Verdict::new(
                            Class::Dropped,
                            "a folded function has no effect as a statement",
                        )
                    } else {
                        Verdict::new(Class::Supported, "folded by the front end")
                    };
                    out.sites.push(Site {
                        name: sig.name.to_owned(),
                        context,
                        host,
                        verdict: Some(verdict),
                        call: None,
                    });
                },
                &mut invalid,
            );
            out.unparsed += invalid;
        }
    }
    for diag in &compiled.script.diagnostics {
        if diag.category == Category::UnresolvedName && !diag.subject.is_empty() {
            out.unresolved.push(diag.subject.clone());
        }
    }
    out
}

/// The name of a condition function: the signature table's, else the
/// condition table's, else `(index n)`.
pub fn condition_name(index: u16) -> String {
    functions::by_index(index)
        .map_or_else(|| cond::functions::name_of(index), |s| s.name.to_owned())
}

fn has_fallback(cond: &Cond) -> bool {
    match cond {
        Cond::Fallback { .. } => true,
        Cond::Not(inner) => has_fallback(inner),
        Cond::All(list) | Cond::Any(list) => list.iter().any(has_fallback),
        _ => false,
    }
}

/// One condition term (`CTDA`) as the condition lowering reads it: decided
/// there (a table fallback, a parameter or run-on it cannot name, no row),
/// or a call to probe in value context.
pub fn condition_site(
    condition: &SourceCondition,
    owner: &SimId,
    names: &NameTable,
    host: Host,
) -> Site {
    let mut single = condition.clone();
    single.is_or = false;
    let mut uses = CondUses::default();
    let lowered = cond::lower(std::slice::from_ref(&single), owner, names, &mut uses);
    let name = condition_name(condition.function);
    let site = |verdict: Option<Verdict>, call: Option<Call>| Site {
        name: name.clone(),
        context: Context::Value,
        host,
        verdict,
        call,
    };
    let has = |category: Category| uses.diags.iter().any(|d| d.category == category);
    if has(Category::ConditionUnknownFunction) {
        return site(
            Some(Verdict::new(
                Class::Unknown,
                "no row in the transpiler's condition table",
            )),
            None,
        );
    }
    if has(Category::ConditionComparison) {
        return site(
            Some(Verdict::new(
                Class::Fallback,
                "a comparison code outside 0 to 5; the term is false",
            )),
            None,
        );
    }
    if has_fallback(&lowered) {
        let reason = if has(Category::ConditionRunOn) {
            "runs on the combat target, which the lowering cannot name; taken as 0".to_owned()
        } else if has(Category::ConditionBadParameter) {
            "a parameter or run-on reference names no usable form; taken as 0".to_owned()
        } else {
            let value = fallback_value(&lowered).unwrap_or(0.0);
            format!("the condition table takes it as {value}")
        };
        return site(Some(Verdict::new(Class::Fallback, reason)), None);
    }
    let mut calls: Vec<Call> = Vec::new();
    visit::exprs_in_cond(&lowered, &mut |e| {
        if let Expr::Call(call) = e {
            calls.push((**call).clone());
        }
    });
    match calls.into_iter().next() {
        Some(call) => site(None, Some(call)),
        None => site(
            Some(Verdict::new(
                Class::Supported,
                "a variable read, or decided when the condition is read",
            )),
            None,
        ),
    }
}

fn fallback_value(cond: &Cond) -> Option<f32> {
    match cond {
        Cond::Fallback { value, .. } => Some(*value),
        Cond::Not(inner) => fallback_value(inner),
        Cond::All(list) | Cond::Any(list) => list.iter().find_map(fallback_value),
        _ => None,
    }
}

/// What the probe needs to know of the plugin's forms to map a call's
/// arguments to stand-ins.
pub trait Forms {
    /// The record signature of a form of the plugin (`QUST`, `NPC_`, ...).
    fn sig(&self, form: &FormKey) -> Option<&str>;
    /// The record signature of a placed reference's base.
    fn base_sig(&self, reference: &FormKey) -> Option<&str>;
    /// A placed reference's place in the enable groups: a root (it parents
    /// others, or starts disabled with no parent), a child (it has an
    /// enable parent), or neither. Its stand-in has the same place.
    fn group_role(&self, _reference: &FormKey) -> GroupRole {
        GroupRole::None
    }
}

/// A placed reference's place in the enable groups ([`Forms::group_role`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GroupRole {
    /// In no group.
    None,
    /// A group's root: the parent of others, or a reference that starts
    /// disabled.
    Root,
    /// A child of a group.
    Child,
}

// ---- the probe world -------------------------------------------------------

/// The probe module's plugin.
const PROBE: &str = "auditprobe.esm";
/// The probe module's map.
const PROBE_MAP: &str = "auditprobe";

mod p {
    pub const QUEST: u32 = 0x100;
    pub const QUEST_SCRIPT: u32 = 0x101;
    pub const ACTOR: u32 = 0x110;
    pub const ACTOR_SCRIPT: u32 = 0x111;
    pub const CREATURE: u32 = 0x112;
    pub const MISC: u32 = 0x120;
    pub const WEAP: u32 = 0x121;
    pub const ARMO: u32 = 0x122;
    pub const ALCH: u32 = 0x123;
    pub const KEYM: u32 = 0x124;
    pub const AMMO: u32 = 0x125;
    pub const BOOK: u32 = 0x126;
    pub const NOTE: u32 = 0x130;
    pub const TERMINAL: u32 = 0x131;
    pub const MESSAGE: u32 = 0x132;
    pub const GLOBAL: u32 = 0x133;
    pub const TOPIC: u32 = 0x134;
    pub const INFO: u32 = 0x135;
    pub const LEVELED: u32 = 0x136;
    pub const FORM_LIST: u32 = 0x137;
    pub const PACKAGE: u32 = 0x138;
    pub const CELL: u32 = 0x139;
    pub const WORLD: u32 = 0x13A;
    pub const DOOR: u32 = 0x13B;
    pub const CONTAINER: u32 = 0x13C;
    pub const ACTIVATOR: u32 = 0x13D;
    pub const MARKER: u32 = 0x13E;
    pub const FACTION: u32 = 0x140;
    pub const VOICE: u32 = 0x141;
    pub const RACE: u32 = 0x142;
    pub const CLASS: u32 = 0x143;
    pub const PERK: u32 = 0x144;
    pub const REPUTATION: u32 = 0x145;
    pub const PLAYER_FACTION: u32 = 0x146;
    pub const LEVELED_ACTOR: u32 = 0x147;
    pub const R_ACTOR: u32 = 0x200;
    pub const R_CREATURE: u32 = 0x201;
    pub const R_DOOR: u32 = 0x202;
    pub const R_CONTAINER: u32 = 0x203;
    pub const R_TERMINAL: u32 = 0x204;
    pub const R_ACTIVATOR: u32 = 0x205;
    pub const R_MARKER: u32 = 0x206;
    pub const R_ITEM: u32 = 0x207;
    /// Added to a reference stand-in: its twin in an enable group.
    pub const GROUPED: u32 = 0x10;
    pub const R_PARENT: u32 = 0x220;
}

fn pk(id: u32) -> FormKey {
    FormKey::new(PROBE, id)
}

/// The stand-in of a base form, by its signature.
fn stand_in_form(sig: &str) -> Option<u32> {
    Some(match sig {
        "QUST" => p::QUEST,
        "NPC_" => p::ACTOR,
        "CREA" => p::CREATURE,
        "LVLN" | "LVLC" => p::LEVELED_ACTOR,
        "PERK" => p::PERK,
        "REPU" => p::REPUTATION,
        "MISC" => p::MISC,
        "WEAP" => p::WEAP,
        "ARMO" => p::ARMO,
        "ALCH" => p::ALCH,
        "KEYM" => p::KEYM,
        "AMMO" => p::AMMO,
        "BOOK" => p::BOOK,
        "NOTE" => p::NOTE,
        "TERM" => p::TERMINAL,
        "MESG" => p::MESSAGE,
        "GLOB" => p::GLOBAL,
        "DIAL" => p::TOPIC,
        "INFO" => p::INFO,
        "LVLI" => p::LEVELED,
        "FLST" => p::FORM_LIST,
        "PACK" => p::PACKAGE,
        "CELL" => p::CELL,
        "WRLD" => p::WORLD,
        "DOOR" => p::DOOR,
        "CONT" => p::CONTAINER,
        "ACTI" | "TACT" => p::ACTIVATOR,
        "STAT" => p::MARKER,
        "FACT" => p::FACTION,
        "VTYP" => p::VOICE,
        "RACE" => p::RACE,
        "CLAS" => p::CLASS,
        _ => return None,
    })
}

/// The stand-in of a placed reference, by its base's signature.
fn stand_in_ref(base_sig: Option<&str>) -> u32 {
    match base_sig {
        Some("NPC_" | "LVLN") => p::R_ACTOR,
        Some("CREA" | "LVLC") => p::R_CREATURE,
        Some("DOOR") => p::R_DOOR,
        Some("CONT") => p::R_CONTAINER,
        Some("TERM") => p::R_TERMINAL,
        Some("ACTI" | "TACT") => p::R_ACTIVATOR,
        Some("MISC" | "WEAP" | "ARMO" | "ALCH" | "KEYM" | "AMMO" | "BOOK" | "NOTE") => p::R_ITEM,
        _ => p::R_MARKER,
    }
}

/// The probe variables: `(index, ty)` of the object script's and the
/// quest script's `short`, `float` and `ref` variables.
fn probe_var(ty: VarTy) -> u32 {
    match ty {
        VarTy::Int => 1,
        VarTy::Float => 2,
        VarTy::Ref => 3,
    }
}

struct Mapper<'a> {
    forms: &'a dyn Forms,
    host: Host,
}

impl Mapper<'_> {
    fn var(&self, var: &VarRef) -> VarRef {
        let ty = match var {
            VarRef::Local { ty, .. } | VarRef::Quest { ty, .. } | VarRef::Hoisted { ty, .. } => *ty,
            VarRef::Global(_) => {
                return VarRef::Global(SimId::of(SimKind::Global, &pk(p::GLOBAL)));
            }
            VarRef::Temp(n) => return VarRef::Temp(*n),
        };
        let index = probe_var(ty);
        match self.host {
            Host::Quest => VarRef::Quest {
                quest: SimId::of(SimKind::Quest, &pk(p::QUEST)),
                index,
                ty,
            },
            Host::Object => VarRef::Local {
                script: SimId::of(SimKind::Script, &pk(p::ACTOR_SCRIPT)),
                index,
                ty,
            },
        }
    }

    fn reference(&self, r: &RefExpr) -> RefExpr {
        match r {
            RefExpr::Player => RefExpr::Player,
            RefExpr::SelfRef => RefExpr::SelfRef,
            RefExpr::Action => RefExpr::Action,
            RefExpr::Placed(form) => RefExpr::Placed(self.placed(form)),
            RefExpr::Var(var) => RefExpr::Var(self.var(var)),
            RefExpr::Linked(inner) => RefExpr::Linked(Box::new(self.reference(inner))),
        }
    }

    /// The stand-in of a placed reference: of its base's kind, with the
    /// same place in the enable groups (a root is the stand-in group's
    /// parent marker, a child the twin of its kind in that group).
    fn placed(&self, form: &FormKey) -> FormKey {
        match self.forms.group_role(form) {
            GroupRole::Root => pk(p::R_PARENT),
            GroupRole::Child => pk(stand_in_ref(self.forms.base_sig(form)) + p::GROUPED),
            GroupRole::None => pk(stand_in_ref(self.forms.base_sig(form))),
        }
    }

    fn form(&self, form: &FormKey) -> FormKey {
        match self.forms.sig(form) {
            Some(sig) if crate::obscript::is_placed_sig(sig) => self.placed(form),
            // The player's own faction keeps a stand-in of its own, so that
            // `SetEnemy` and `SetAlly` with it are probed as such.
            Some("FACT") if is_player_faction(form) => pk(p::PLAYER_FACTION),
            Some(sig) => stand_in_form(sig).map_or_else(|| form.clone(), pk),
            None => form.clone(),
        }
    }

    /// An argument; a nested call is replaced by a literal (it is a site
    /// of its own).
    fn expr(&self, e: &Expr) -> Expr {
        match e {
            Expr::Int(v) => Expr::Int(*v),
            Expr::Float(v) => Expr::Float(*v),
            Expr::Str(_) => Expr::Str(TextId(0)),
            Expr::Var(var) => Expr::Var(self.var(var)),
            Expr::Form(form) => Expr::Form(self.form(form)),
            Expr::Ref(r) => Expr::Ref(self.reference(r)),
            Expr::Call(_) => Expr::Int(1),
            Expr::Unary(op, inner) => Expr::Unary(*op, Box::new(self.expr(inner))),
            Expr::Binary(op, a, b) => {
                Expr::Binary(*op, Box::new(self.expr(a)), Box::new(self.expr(b)))
            }
        }
    }

    fn call(&self, call: &Call) -> Call {
        Call {
            func: call.func.clone(),
            on: call.on.as_ref().map(|r| self.reference(r)),
            args: call.args.iter().map(|a| self.expr(a)).collect(),
        }
    }
}

/// The player's faction: local id `0x01B2A4` of the first master, the same
/// in both games (as `PlayerRef` is `0x14`).
fn is_player_faction(form: &FormKey) -> bool {
    form.as_str()
        .rsplit_once(':')
        .is_some_and(|(_, id)| u32::from_str_radix(id, 16) == Ok(PLAYER_FACTION_ID))
}

/// The local id of the player's faction.
const PLAYER_FACTION_ID: u32 = 0x01_B2A4;

/// The counts of one probe lowering.
#[derive(Debug, Clone, Default, PartialEq)]
struct Tally {
    compiled: i64,
    folded: i64,
    dropped: i64,
    fallback: i64,
    reasons: BTreeMap<String, i64>,
    asm: String,
}

impl Tally {
    fn of(counts: &Counts, sources: &BTreeMap<String, String>) -> Self {
        let mut tally = Self::default();
        for section in [
            &counts.dialogue,
            &counts.scripts,
            &counts.quests,
            &counts.state,
            &counts.terminals,
            &counts.packages,
        ] {
            tally.add(section);
        }
        tally.asm = sources.values().cloned().collect::<Vec<_>>().join("\n");
        tally
    }

    fn add(&mut self, section: &SectionCounts) {
        self.compiled += i64::from(section.compiled);
        self.folded += i64::from(section.folded);
        self.dropped += i64::from(section.dropped);
        self.fallback += i64::from(section.fallback);
        for (reason, r) in &section.reasons {
            *self.reasons.entry(reason.clone()).or_default() += i64::from(r.count);
        }
    }

    /// The outcome of the difference `self - base`.
    fn verdict(&self, base: &Tally, context: Context) -> Verdict {
        let compiled = self.compiled - base.compiled;
        let folded = self.folded - base.folded;
        let dropped = self.dropped - base.dropped;
        let fallback = self.fallback - base.fallback;
        let mut grown: Vec<(i64, &String)> = self
            .reasons
            .iter()
            .filter_map(|(reason, n)| {
                let d = n - base.reasons.get(reason).copied().unwrap_or(0);
                (d > 0).then_some((d, reason))
            })
            .collect();
        grown.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        let reason = grown.first().map(|(_, r)| scrub(r)).unwrap_or_default();
        // The lowering's loss counts win over its compile count: a call
        // can count as compiled and also report that what it wrote has no
        // effect or a fallback.
        if fallback > 0 {
            Verdict::new(Class::Fallback, reason)
        } else if dropped > 0 {
            Verdict::new(Class::Dropped, reason)
        } else if compiled > 0 || folded > 0 {
            Verdict::new(Class::Supported, reason)
        } else if self.asm != base.asm {
            Verdict::new(Class::Supported, "lowered with no count")
        } else if context == Context::Value {
            Verdict::new(Class::Fallback, "read as a constant, with no report line")
        } else {
            Verdict::new(Class::Dropped, "emits nothing, with no report line")
        }
    }
}

/// A reason with the probe's own names taken out.
fn scrub(reason: &str) -> String {
    let mut out = reason.to_owned();
    for (from, to) in [
        ("AuditProbeQuest", "the quest"),
        ("AuditProbeActor", "the actor"),
        ("auditprobe.esm:", "form "),
    ] {
        out = out.replace(from, to);
    }
    out
}

/// The probe module and its baselines.
struct Prober {
    module: Module,
    facts: LowerFacts,
    /// `(host, context, with facts)` to the tally of the module without
    /// the call.
    base: BTreeMap<(Host, Context, bool), Tally>,
}

fn host_script(host: Host) -> SimId {
    match host {
        Host::Quest => SimId::of(SimKind::Script, &pk(p::QUEST_SCRIPT)),
        Host::Object => SimId::of(SimKind::Script, &pk(p::ACTOR_SCRIPT)),
    }
}

fn body_for(host: Host, context: Context, value: Option<Expr>, stmt: Option<Call>) -> Vec<Stmt> {
    let target = Mapper {
        forms: &NoForms,
        host,
    }
    .var(&VarRef::Local {
        script: host_script(host),
        index: 1,
        ty: VarTy::Int,
    });
    match context {
        Context::Statement => stmt.map(Stmt::Call).into_iter().collect(),
        Context::Value => vec![Stmt::Set(target, value.unwrap_or(Expr::Int(0)))],
    }
}

struct NoForms;

impl Forms for NoForms {
    fn sig(&self, _: &FormKey) -> Option<&str> {
        None
    }
    fn base_sig(&self, _: &FormKey) -> Option<&str> {
        None
    }
}

impl Prober {
    fn new(stages: &BTreeSet<i16>, objectives: &BTreeSet<i32>) -> Result<Self, TranspileError> {
        let (source, slice) = probe_world(stages, objectives);
        let mut module = build_module(&source, &slice, &SimConfig::default())?;
        // The generated block has done its work (the build's state for
        // every function); the probes lower without it.
        for host in [Host::Quest, Host::Object] {
            if let Some(script) = module.scripts.get_mut(&host_script(host)) {
                for block in &mut script.blocks {
                    if block.event == Event::OnLoad {
                        block.body.clear();
                    }
                }
            }
        }
        let mut facts = LowerFacts {
            placement: slice.placement.clone(),
            ..LowerFacts::default()
        };
        for (id, pid) in [
            (p::MISC, 0x0000_0101),
            (p::WEAP, 0x0000_0102),
            (p::ARMO, 0x0000_0103),
            (p::ALCH, 0x0000_0104),
            (p::KEYM, 0x0000_0105),
            (p::AMMO, 0x0000_0106),
            (p::BOOK, 0x0000_0107),
            (p::NOTE, 0x0000_0108),
        ] {
            facts.pids.insert(pk(id), pid);
        }
        facts.map_cells.insert(
            PROBE_MAP.to_owned(),
            [pk(p::CELL)].into_iter().collect::<BTreeSet<_>>(),
        );
        facts.cells.insert(
            pk(p::CELL),
            CellFact {
                editor_id: Some("AuditProbeCell".to_owned()),
                worldspace: Some(pk(p::WORLD)),
                interior: false,
            },
        );
        let mut prober = Self {
            module,
            facts,
            base: BTreeMap::new(),
        };
        for host in [Host::Quest, Host::Object] {
            for context in [Context::Statement, Context::Value] {
                for with_facts in [false, true] {
                    let body = body_for(host, context, Some(Expr::Int(0)), None);
                    let tally = prober.lower(host, body, with_facts)?;
                    prober.base.insert((host, context, with_facts), tally);
                }
            }
        }
        Ok(prober)
    }

    fn lower(
        &self,
        host: Host,
        body: Vec<Stmt>,
        with_facts: bool,
    ) -> Result<Tally, TranspileError> {
        let mut module = self.module.clone();
        let script = module
            .scripts
            .get_mut(&host_script(host))
            .ok_or_else(|| TranspileError::Slice("audit probe: no host script".to_owned()))?;
        let block = script
            .blocks
            .iter_mut()
            .find(|b| b.event == Event::GameMode)
            .ok_or_else(|| TranspileError::Slice("audit probe: no GameMode block".to_owned()))?;
        block.body = body;
        let none = LowerFacts::default();
        let facts = if with_facts { &self.facts } else { &none };
        let out = lower_layer(&module, facts, &BaseFiles::default(), &SimConfig::default())?;
        Ok(Tally::of(&out.plan.counts, &out.plan.sources))
    }

    fn probe(&self, host: Host, context: Context, call: &Call) -> Verdict {
        let body = match context {
            Context::Statement => body_for(host, context, None, Some(call.clone())),
            Context::Value => body_for(
                host,
                context,
                Some(Expr::Call(Box::new(call.clone()))),
                None,
            ),
        };
        let mut outcome = [None, None];
        for (slot, with_facts) in [false, true].into_iter().enumerate() {
            let base = &self.base[&(host, context, with_facts)];
            outcome[slot] = Some(guarded_verdict(
                || self.lower(host, body.clone(), with_facts),
                base,
                context,
            ));
        }
        let [Some(bare), Some(full)] = outcome else {
            return Verdict::new(Class::Unknown, "not probed");
        };
        match (bare.class, full.class) {
            (Class::Supported, _) => bare,
            (_, Class::Supported) => Verdict::new(
                Class::SupportedGivenFacts,
                if bare.reason.is_empty() {
                    "needs the map facts".to_owned()
                } else {
                    format!("without map facts: {}", bare.reason)
                },
            ),
            _ => full,
        }
    }
}

/// The verdict of one probe lowering. A lowering that panics costs this
/// probe only: its call gets an `unknown` verdict naming the panic, and the
/// other probes of the worker's chunk run on.
fn guarded_verdict(
    lower: impl FnOnce() -> Result<Tally, TranspileError>,
    base: &Tally,
    context: Context,
) -> Verdict {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(lower)) {
        Ok(Ok(tally)) => tally.verdict(base, context),
        Ok(Err(e)) => Verdict::new(Class::Unknown, format!("the lowering failed on it: {e}")),
        Err(payload) => Verdict::new(
            Class::Unknown,
            format!(
                "the lowering panicked on it: {}",
                panic_text(payload.as_ref())
            ),
        ),
    }
}

/// The message of a caught panic.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "a panic without a message".to_owned())
}

/// Classifies call sites: decided ones stay, the rest are probed.
pub struct Auditor {
    prober: Prober,
    cache: Mutex<BTreeMap<String, Verdict>>,
}

impl Auditor {
    /// Builds the probe module and its baselines. The stand-in quest has
    /// every stage index in `stages` and every objective index in
    /// `objectives` (the plugin's own, so that a call naming a stage or
    /// objective finds one), and 0, 10 and 20 of each.
    ///
    /// # Errors
    ///
    /// When the probe module does not build or lower (a defect of this
    /// crate, not of the input).
    pub fn new(stages: &BTreeSet<i16>, objectives: &BTreeSet<i32>) -> Result<Self, TranspileError> {
        Ok(Self {
            prober: Prober::new(stages, objectives)?,
            cache: Mutex::new(BTreeMap::new()),
        })
    }

    /// The probe of one call, mapped and cached.
    pub fn probe_one(&self, site: &Site, forms: &dyn Forms) -> Option<Verdict> {
        let call = site.call.as_ref()?;
        let mapped = Mapper {
            forms,
            host: site.host,
        }
        .call(call);
        let key = probe_key(site.host, site.context, &mapped);
        if let Some(found) = self.cache.lock().ok()?.get(&key) {
            return Some(found.clone());
        }
        let verdict = self.prober.probe(site.host, site.context, &mapped);
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(key, verdict.clone());
        }
        Some(verdict)
    }

    /// Fills every site's verdict: the probes of the distinct mapped calls
    /// run on up to `jobs` threads; the result does not depend on `jobs`.
    pub fn classify(&self, sites: &mut [Site], forms: &dyn Forms, jobs: usize) {
        let mut pending: BTreeMap<String, (Host, Context, Call)> = BTreeMap::new();
        let mut keys: Vec<Option<String>> = Vec::with_capacity(sites.len());
        for site in sites.iter() {
            match (&site.verdict, &site.call) {
                (None, Some(call)) => {
                    let mapped = Mapper {
                        forms,
                        host: site.host,
                    }
                    .call(call);
                    let key = probe_key(site.host, site.context, &mapped);
                    pending
                        .entry(key.clone())
                        .or_insert((site.host, site.context, mapped));
                    keys.push(Some(key));
                }
                _ => keys.push(None),
            }
        }
        if let Ok(cache) = self.cache.lock() {
            pending.retain(|k, _| !cache.contains_key(k));
        }
        let work: Vec<(String, (Host, Context, Call))> = pending.into_iter().collect();
        let jobs = jobs.max(1).min(work.len().max(1));
        let chunk = work.len().div_ceil(jobs).max(1);
        let results: Vec<(String, Verdict)> = std::thread::scope(|scope| {
            let handles: Vec<_> = work
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|(key, (host, context, call))| {
                                (key.clone(), self.prober.probe(*host, *context, call))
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
        if let Ok(mut cache) = self.cache.lock() {
            cache.extend(results);
            for (site, key) in sites.iter_mut().zip(keys) {
                if let Some(key) = key {
                    site.verdict = Some(cache.get(&key).cloned().unwrap_or_else(|| {
                        Verdict::new(Class::Unknown, "the probe did not finish")
                    }));
                }
            }
        }
    }

    /// How many distinct probes have run.
    pub fn probes(&self) -> usize {
        self.cache.lock().map_or(0, |c| c.len())
    }
}

fn probe_key(host: Host, context: Context, call: &Call) -> String {
    serde_json::to_string(&(host, context, call)).unwrap_or_default()
}

/// The probe module's source and slice: invented records only.
/// The probe script's generated block: one use of every function of the
/// signature table, once per stand-in of the kind its first form,
/// reference or actor-value argument takes, and once run on each stand-in
/// reference and on the player, so that the build makes every global,
/// group and slot any lowering reads. Cleared after the build.
fn every_function(target: &str) -> String {
    use functions::Arg;
    let forms: Vec<&str> = BASE_STAND_INS.iter().map(|(_, name)| *name).collect();
    let refs: Vec<&str> = REF_STAND_INS
        .iter()
        .map(|(_, name)| *name)
        .chain(["player"])
        .collect();
    let values: Vec<String> = (0..=255u32)
        .filter_map(|n| crate::ir::ActorValue(n).name().map(str::to_owned))
        .collect();
    let varies = |a: &Arg| matches!(a, Arg::Form | Arg::Ref | Arg::ActorValue);
    let mut lines = Vec::new();
    for sig in functions::TABLE {
        let render = |first: Option<&str>| -> String {
            let mut used_first = false;
            let mut args = Vec::new();
            for arg in sig.args {
                let text = match first {
                    Some(f) if varies(arg) && !used_first => {
                        used_first = true;
                        f.to_owned()
                    }
                    _ => match arg {
                        Arg::Int | Arg::Number | Arg::Any => "10".to_owned(),
                        Arg::Float => "1.0".to_owned(),
                        Arg::Str => "\"probe\"".to_owned(),
                        Arg::Form => "AuditProbeMisc".to_owned(),
                        Arg::Ref => "AuditProbeActorRef".to_owned(),
                        Arg::Quest => "AuditProbeQuest".to_owned(),
                        Arg::Global => "AuditProbeGlobal".to_owned(),
                        Arg::ActorValue => "Health".to_owned(),
                        Arg::Var => "qs".to_owned(),
                        Arg::Keyword => "X".to_owned(),
                    },
                };
                args.push(text);
            }
            if args.is_empty() {
                sig.name.to_owned()
            } else {
                format!("{} {}", sig.name, args.join(" "))
            }
        };
        let variants: Vec<String> = match sig.args.iter().find(|a| varies(a)) {
            Some(Arg::Form) => forms.iter().map(|f| render(Some(f))).collect(),
            Some(Arg::Ref) => refs.iter().map(|r| render(Some(r))).collect(),
            Some(Arg::ActorValue) => values.iter().map(|v| render(Some(v))).collect(),
            _ => vec![render(None)],
        };
        for call in &variants {
            lines.push(format!("set {target} to {call}"));
        }
        let plain = render(None);
        for r in &refs {
            lines.push(format!("set {target} to {r}.{plain}"));
        }
    }
    lines.join("\n")
}

/// Runtime-state uses the generated block cannot spell (a form other than
/// the first argument's, a call on the player or a reference with a form
/// argument): so that the build makes the globals of membership, perks,
/// hostility and deferred barter any probe reads ([`crate::runtime_state`]).
const RUNTIME_USES: &str = "player.AddToFaction AuditProbeFaction 0\n\
     AuditProbeActorRef.AddToFaction AuditProbeFaction 0\n\
     AuditProbeCreatureRef.AddToFaction AuditProbeFaction 0\n\
     SetEnemy AuditProbeFaction PlayerFaction\n\
     AuditProbeActorRef.ShowBarterMenu\n\
     player.AddPerk AuditProbePerk\n\
     player.HasPerk AuditProbePerk\n\
     ShowMap AuditProbeMarkerRef\n\
     ShowMap AuditProbeMarkerRefInGroup\n\
     ShowMap AuditProbeParentRef\n\
     GetEquipped AuditProbeList\n\
     PlaceLeveledActorAtMe AuditProbeLeveledActor\n\
     GetReputation AuditProbeReputation 0\n\
     AuditProbeActorRef.Say AuditProbeTopic\n\
     AuditProbeActorRef.SayTo player AuditProbeTopic";

/// The stand-in base forms the generated block names.
const BASE_STAND_INS: &[(u32, &str)] = &[
    (p::QUEST, "AuditProbeQuest"),
    (p::ACTOR, "AuditProbeActor"),
    (p::CREATURE, "AuditProbeCreature"),
    (p::MISC, "AuditProbeMisc"),
    (p::WEAP, "AuditProbeWeapon"),
    (p::ARMO, "AuditProbeArmor"),
    (p::ALCH, "AuditProbeAid"),
    (p::KEYM, "AuditProbeKey"),
    (p::AMMO, "AuditProbeAmmo"),
    (p::BOOK, "AuditProbeBook"),
    (p::NOTE, "AuditProbeNote"),
    (p::TERMINAL, "AuditProbeTerminal"),
    (p::MESSAGE, "AuditProbeMessage"),
    (p::GLOBAL, "AuditProbeGlobal"),
    (p::TOPIC, "AuditProbeTopic"),
    (p::LEVELED, "AuditProbeLeveled"),
    (p::FORM_LIST, "AuditProbeList"),
    (p::PACKAGE, "AuditProbePackage"),
    (p::CELL, "AuditProbeCell"),
    (p::WORLD, "AuditProbeWorld"),
    (p::DOOR, "AuditProbeDoor"),
    (p::CONTAINER, "AuditProbeContainer"),
    (p::ACTIVATOR, "AuditProbeActivator"),
    (p::MARKER, "AuditProbeMarker"),
    (p::FACTION, "AuditProbeFaction"),
    (p::VOICE, "AuditProbeVoice"),
    (p::RACE, "AuditProbeRace"),
    (p::CLASS, "AuditProbeClass"),
    (p::PERK, "AuditProbePerk"),
    (p::REPUTATION, "AuditProbeReputation"),
    (p::PLAYER_FACTION, "PlayerFaction"),
    (p::LEVELED_ACTOR, "AuditProbeLeveledActor"),
];

/// The stand-in references the generated block names.
const REF_STAND_INS: &[(u32, &str)] = &[
    (p::R_ACTOR, "AuditProbeActorRef"),
    (p::R_CREATURE, "AuditProbeCreatureRef"),
    (p::R_DOOR, "AuditProbeDoorRef"),
    (p::R_CONTAINER, "AuditProbeContainerRef"),
    (p::R_TERMINAL, "AuditProbeTerminalRef"),
    (p::R_ACTIVATOR, "AuditProbeActivatorRef"),
    (p::R_MARKER, "AuditProbeMarkerRef"),
    (p::R_ITEM, "AuditProbeItemRef"),
    (p::R_ACTOR + p::GROUPED, "AuditProbeActorRefInGroup"),
    (p::R_CREATURE + p::GROUPED, "AuditProbeCreatureRefInGroup"),
    (p::R_DOOR + p::GROUPED, "AuditProbeDoorRefInGroup"),
    (p::R_CONTAINER + p::GROUPED, "AuditProbeContainerRefInGroup"),
    (p::R_TERMINAL + p::GROUPED, "AuditProbeTerminalRefInGroup"),
    (p::R_ACTIVATOR + p::GROUPED, "AuditProbeActivatorRefInGroup"),
    (p::R_MARKER + p::GROUPED, "AuditProbeMarkerRefInGroup"),
    (p::R_ITEM + p::GROUPED, "AuditProbeItemRefInGroup"),
    (p::R_PARENT, "AuditProbeParentRef"),
];

fn probe_world(stages: &BTreeSet<i16>, objectives: &BTreeSet<i32>) -> (SimSource, SimSlice) {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![PROBE.to_owned()],
        ..SimSource::default()
    };
    let named: &[(u32, &str, &str)] = &[
        (p::QUEST, "QUST", "AuditProbeQuest"),
        (p::QUEST_SCRIPT, "SCPT", "AuditProbeQuestScript"),
        (p::ACTOR, "NPC_", "AuditProbeActor"),
        (p::ACTOR_SCRIPT, "SCPT", "AuditProbeActorScript"),
        (p::CREATURE, "CREA", "AuditProbeCreature"),
        (p::MISC, "MISC", "AuditProbeMisc"),
        (p::WEAP, "WEAP", "AuditProbeWeapon"),
        (p::ARMO, "ARMO", "AuditProbeArmor"),
        (p::ALCH, "ALCH", "AuditProbeAid"),
        (p::KEYM, "KEYM", "AuditProbeKey"),
        (p::AMMO, "AMMO", "AuditProbeAmmo"),
        (p::BOOK, "BOOK", "AuditProbeBook"),
        (p::NOTE, "NOTE", "AuditProbeNote"),
        (p::TERMINAL, "TERM", "AuditProbeTerminal"),
        (p::MESSAGE, "MESG", "AuditProbeMessage"),
        (p::GLOBAL, "GLOB", "AuditProbeGlobal"),
        (p::TOPIC, "DIAL", "AuditProbeTopic"),
        (p::LEVELED, "LVLI", "AuditProbeLeveled"),
        (p::FORM_LIST, "FLST", "AuditProbeList"),
        (p::PACKAGE, "PACK", "AuditProbePackage"),
        (p::CELL, "CELL", "AuditProbeCell"),
        (p::WORLD, "WRLD", "AuditProbeWorld"),
        (p::DOOR, "DOOR", "AuditProbeDoor"),
        (p::CONTAINER, "CONT", "AuditProbeContainer"),
        (p::ACTIVATOR, "ACTI", "AuditProbeActivator"),
        (p::MARKER, "STAT", "AuditProbeMarker"),
        (p::FACTION, "FACT", "AuditProbeFaction"),
        (p::VOICE, "VTYP", "AuditProbeVoice"),
        (p::RACE, "RACE", "AuditProbeRace"),
        (p::CLASS, "CLAS", "AuditProbeClass"),
        (p::PERK, "PERK", "AuditProbePerk"),
        (p::REPUTATION, "REPU", "AuditProbeReputation"),
        (p::PLAYER_FACTION, "FACT", "PlayerFaction"),
        (p::LEVELED_ACTOR, "LVLN", "AuditProbeLeveledActor"),
        (p::R_ACTOR, "ACHR", "AuditProbeActorRef"),
        (p::R_CREATURE, "ACRE", "AuditProbeCreatureRef"),
        (p::R_DOOR, "REFR", "AuditProbeDoorRef"),
        (p::R_CONTAINER, "REFR", "AuditProbeContainerRef"),
        (p::R_TERMINAL, "REFR", "AuditProbeTerminalRef"),
        (p::R_ACTIVATOR, "REFR", "AuditProbeActivatorRef"),
        (p::R_MARKER, "REFR", "AuditProbeMarkerRef"),
        (p::R_ITEM, "REFR", "AuditProbeItemRef"),
        (p::R_ACTOR + p::GROUPED, "ACHR", "AuditProbeActorRefInGroup"),
        (
            p::R_CREATURE + p::GROUPED,
            "ACRE",
            "AuditProbeCreatureRefInGroup",
        ),
        (p::R_DOOR + p::GROUPED, "REFR", "AuditProbeDoorRefInGroup"),
        (
            p::R_CONTAINER + p::GROUPED,
            "REFR",
            "AuditProbeContainerRefInGroup",
        ),
        (
            p::R_TERMINAL + p::GROUPED,
            "REFR",
            "AuditProbeTerminalRefInGroup",
        ),
        (
            p::R_ACTIVATOR + p::GROUPED,
            "REFR",
            "AuditProbeActivatorRefInGroup",
        ),
        (
            p::R_MARKER + p::GROUPED,
            "REFR",
            "AuditProbeMarkerRefInGroup",
        ),
        (p::R_ITEM + p::GROUPED, "REFR", "AuditProbeItemRefInGroup"),
        (p::R_PARENT, "REFR", "AuditProbeParentRef"),
    ];
    let mut editor: BTreeMap<u32, &str> = BTreeMap::new();
    for &(id, sig, name) in named {
        editor.insert(id, name);
        s.names.push(SourceName {
            form: pk(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    let refs: &[(u32, &str, u32, PlacedKind)] = &[
        (p::R_ACTOR, "ACHR", p::ACTOR, PlacedKind::Critter),
        (p::R_CREATURE, "ACRE", p::CREATURE, PlacedKind::Critter),
        (p::R_DOOR, "REFR", p::DOOR, PlacedKind::Door),
        (p::R_CONTAINER, "REFR", p::CONTAINER, PlacedKind::Container),
        (p::R_TERMINAL, "REFR", p::TERMINAL, PlacedKind::Terminal),
        (p::R_ACTIVATOR, "REFR", p::ACTIVATOR, PlacedKind::Scenery),
        (p::R_MARKER, "REFR", p::MARKER, PlacedKind::Scenery),
        (p::R_ITEM, "REFR", p::MISC, PlacedKind::Item),
    ];
    // Each reference stand-in has a twin in an enable group under one
    // parent marker.
    let mut refs: Vec<(u32, &str, u32, PlacedKind)> = refs.to_vec();
    let twins: Vec<(u32, &str, u32, PlacedKind)> = refs
        .iter()
        .map(|&(r, sig, base, kind)| (r + p::GROUPED, sig, base, kind))
        .collect();
    refs.extend(twins);
    refs.push((p::R_PARENT, "REFR", p::MARKER, PlacedKind::Scenery));
    let grouped = |r: u32| r >= p::R_ACTOR + p::GROUPED;
    let base_sig = |id: u32| {
        named
            .iter()
            .find(|(i, _, _)| *i == id)
            .map_or("STAT", |(_, sig, _)| *sig)
    };
    let mut objects = Vec::new();
    for (n, &(reference, sig, base, kind)) in refs.iter().enumerate() {
        let locked = reference == p::R_DOOR;
        s.refs.insert(
            pk(reference),
            SourceRef {
                sig: sig.to_owned(),
                editor_id: editor.get(&reference).map(|e| (*e).to_owned()),
                base: Some(pk(base)),
                linked_ref: (reference == p::R_ACTOR).then(|| pk(p::R_MARKER)),
                enable_parent: (grouped(reference) && reference != p::R_PARENT)
                    .then(|| (pk(p::R_PARENT), false)),
                initially_disabled: false,
                persistent: true,
                lock: locked.then(|| (25, Some(pk(p::KEYM)))),
                cell: Some(pk(p::CELL)),
                grid_cell: None,
            },
        );
        s.ref_bases.insert(pk(reference), pk(base));
        s.bases.insert(
            pk(base),
            SourceBase {
                sig: base_sig(base).to_owned(),
                editor_id: editor.get(&base).map(|e| (*e).to_owned()),
                script: (base == p::ACTOR).then(|| pk(p::ACTOR_SCRIPT)),
            },
        );
        let pid = match kind {
            PlacedKind::Critter => Some(0x0100_0001 + n as u32),
            PlacedKind::Item => Some(0x0000_0101),
            _ => Some(0x0200_0001 + n as u32),
        };
        objects.push(PlacedObject {
            map: PROBE_MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex: 10_000 + 2 * n as u32,
            kind,
            object_id: Some(n as u32 + 1),
            pid,
            reference: Some(pk(reference)),
            base: Some(pk(base)),
            lock: locked.then(|| PlacedLock {
                locked: true,
                level: 25,
                key: Some(pk(p::KEYM)),
                key_pid: Some(0x0000_0105),
            }),
            linked_ref: (reference == p::R_ACTOR).then(|| pk(p::R_MARKER)),
            group: grouped(reference).then(|| PlacedGroup {
                root: pk(p::R_PARENT),
                opposite: false,
                initially_enabled: true,
            }),
            ..PlacedObject::default()
        });
    }
    s.base_scripts.insert(pk(p::ACTOR), pk(p::ACTOR_SCRIPT));
    s.unique_refs.insert(pk(p::ACTOR), pk(p::R_ACTOR));
    s.unique_refs.insert(pk(p::CREATURE), pk(p::R_CREATURE));
    s.actors.insert(
        pk(p::ACTOR),
        SourceActor {
            editor_id: Some("AuditProbeActor".to_owned()),
            sig: "NPC_".to_owned(),
            script: Some(pk(p::ACTOR_SCRIPT)),
            packages: vec![pk(p::PACKAGE)],
            factions: vec![(pk(p::FACTION), 0)],
            voice: Some(pk(p::VOICE)),
            race: Some(pk(p::RACE)),
            class: Some(pk(p::CLASS)),
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    s.actors.insert(
        pk(p::CREATURE),
        SourceActor {
            editor_id: Some("AuditProbeCreature".to_owned()),
            sig: "CREA".to_owned(),
            script: None,
            packages: Vec::new(),
            factions: vec![(pk(p::FACTION), 0)],
            voice: None,
            race: None,
            class: None,
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    let vars = |prefix: &str| {
        vec![
            DeclaredVar {
                index: 1,
                name: format!("{prefix}s"),
                flags: 1,
            },
            DeclaredVar {
                index: 2,
                name: format!("{prefix}f"),
                flags: 0,
            },
            DeclaredVar {
                index: 3,
                name: format!("{prefix}r"),
                flags: 0,
            },
        ]
    };
    let actor_script = format!(
        "scn AuditProbeActorScript\nshort s\nfloat f\nref r\nbegin OnLoad\n{}\n{RUNTIME_USES}\nend\nbegin GameMode\nend\n",
        every_function("f")
    );
    let quest_script = format!(
        "scn AuditProbeQuestScript\nshort qs\nfloat qf\nref qr\nbegin OnLoad\nset qf to qs + qr\n{}\nend\nbegin GameMode\nend\n",
        every_function("qf")
    );
    s.scripts.insert(
        pk(p::ACTOR_SCRIPT),
        SourceScript {
            editor_id: Some("AuditProbeActorScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: actor_script,
                vars: vars(""),
                references: Vec::new(),
            },
        },
    );
    s.scripts.insert(
        pk(p::QUEST_SCRIPT),
        SourceScript {
            editor_id: Some("AuditProbeQuestScript".to_owned()),
            script_type: 1,
            body: SourceBody {
                source: quest_script,
                vars: vars("q"),
                references: Vec::new(),
            },
        },
    );
    let entry = |text: &str| SourceLogEntry {
        flags: 0,
        conditions: Vec::new(),
        text: Some(text.to_owned()),
        script: None,
        next_quest: None,
    };
    s.quests.insert(
        pk(p::QUEST),
        SourceQuest {
            editor_id: Some("AuditProbeQuest".to_owned()),
            name: Some("Probe".to_owned()),
            script: Some(pk(p::QUEST_SCRIPT)),
            flags: 1,
            priority: 50,
            delay: None,
            stages: [0i16, 10, 20]
                .into_iter()
                .chain(stages.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|index| SourceStage {
                    index,
                    entries: vec![entry("Stage.")],
                })
                .collect(),
            objectives: [10, 20]
                .into_iter()
                .chain(objectives.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|index| SourceObjective {
                    index,
                    text: Some("Objective.".to_owned()),
                    targets: vec![(pk(p::R_ACTOR), Vec::new())],
                })
                .collect(),
            conditions: Vec::new(),
        },
    );
    s.globals.insert(
        pk(p::GLOBAL),
        SourceGlobal {
            editor_id: Some("AuditProbeGlobal".to_owned()),
            kind: 's',
            value: 0.0,
        },
    );
    s.topics.insert(
        pk(p::TOPIC),
        SourceTopic {
            editor_id: Some("AuditProbeTopic".to_owned()),
            name: Some("Probe".to_owned()),
            topic_type: 0,
            flags: 0,
            priority: 50.0,
        },
    );
    s.infos.insert(
        pk(p::INFO),
        SourceInfo {
            topic: pk(p::TOPIC),
            quest: Some(pk(p::QUEST)),
            order: (0, 0),
            info_type: 0,
            next_speaker: 0,
            flags: 0,
            speaker: Some(pk(p::ACTOR)),
            prompt: None,
            responses: vec![SourceResponse {
                number: 1,
                emotion_type: 0,
                emotion_value: 0,
                text: "Probe.".to_owned(),
            }],
            conditions: Vec::new(),
            choices: Vec::new(),
            link_from: Vec::new(),
            add_topics: Vec::new(),
            begin: None,
            end: None,
            challenge: None,
            label: None,
            knam: None,
            knam_sig: None,
            follow_up: Vec::new(),
        },
    );
    s.terminals.insert(
        pk(p::TERMINAL),
        SourceTerminal {
            editor_id: Some("AuditProbeTerminal".to_owned()),
            header: Some("PROBE".to_owned()),
            difficulty: 0,
            flags: 0,
            server: 0,
            password_note: None,
            items: vec![SourceMenuItem {
                text: Some("Probe".to_owned()),
                result: Some("Probe.".to_owned()),
                flags: 0,
                display_note: None,
                sub_terminal: None,
                script: None,
                conditions: Vec::new(),
            }],
        },
    );
    s.notes.insert(
        pk(p::NOTE),
        SourceNote {
            editor_id: Some("AuditProbeNote".to_owned()),
            title: Some("Probe".to_owned()),
            note_type: 1,
            text: Some("Probe.".to_owned()),
            topic: None,
            sound: None,
            texture: None,
        },
    );
    s.messages.insert(
        pk(p::MESSAGE),
        SourceMessage {
            editor_id: Some("AuditProbeMessage".to_owned()),
            title: Some("Probe".to_owned()),
            text: Some("Probe.".to_owned()),
            flags: 1,
            buttons: vec![
                ("Yes".to_owned(), Vec::new()),
                ("No".to_owned(), Vec::new()),
            ],
        },
    );
    s.packages.insert(
        pk(p::PACKAGE),
        SourcePackage {
            editor_id: Some("AuditProbePackage".to_owned()),
            package_type: 12,
            flags: 0,
            behaviour_flags: 0,
            type_flags: 0,
            schedule: None,
            location: Some(SourceLocation {
                location_type: 0,
                form: Some(pk(p::R_MARKER)),
                value: 0,
                radius: 256,
            }),
            target: None,
            conditions: Vec::new(),
            events: Vec::new(),
            topic: None,
            patrol_repeats: None,
        },
    );
    s.factions.insert(
        pk(p::FACTION),
        SourceFaction {
            editor_id: Some("AuditProbeFaction".to_owned()),
            flags: 0,
            flags2: 0,
            relations: Vec::new(),
        },
    );
    s.form_lists.insert(pk(p::FORM_LIST), vec![pk(p::MISC)]);
    s.factions.insert(
        pk(p::PLAYER_FACTION),
        SourceFaction {
            editor_id: Some("PlayerFaction".to_owned()),
            flags: 0,
            flags2: 0,
            relations: Vec::new(),
        },
    );
    s.reputations.insert(
        pk(p::REPUTATION),
        SourceReputation {
            editor_id: Some("AuditProbeReputation".to_owned()),
            value: 50.0,
        },
    );
    s.leveled_actors.insert(
        pk(p::LEVELED_ACTOR),
        SourceLeveled {
            chance_none: 0,
            flags: 0,
            entries: vec![(1, pk(p::ACTOR), 1)],
        },
    );
    for marker in [p::R_MARKER, p::R_MARKER + p::GROUPED, p::R_PARENT] {
        s.map_markers.insert(
            pk(marker),
            SourceMarker {
                editor_id: None,
                flags: 0,
                cell: Some(pk(p::CELL)),
            },
        );
    }
    s.leveled.insert(
        pk(p::LEVELED),
        SourceLeveled {
            chance_none: 0,
            flags: 0,
            entries: vec![(1, pk(p::MISC), 1)],
        },
    );
    s.cells.insert(
        pk(p::CELL),
        SourceCell {
            editor_id: Some("AuditProbeCell".to_owned()),
            worldspace: Some(pk(p::WORLD)),
            interior: false,
        },
    );
    let slice = SimSlice {
        name: PROBE_MAP.to_owned(),
        placement: Placement::new(objects),
        ..SimSlice::default()
    };
    (s, slice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::FuncId;

    struct Sigs(BTreeMap<FormKey, String>);

    impl Forms for Sigs {
        fn sig(&self, form: &FormKey) -> Option<&str> {
            self.0.get(form).map(String::as_str)
        }
        fn base_sig(&self, _: &FormKey) -> Option<&str> {
            Some("NPC_")
        }
    }

    fn site(name: &str, context: Context, host: Host, args: Vec<Expr>) -> Site {
        Site {
            name: name.to_owned(),
            context,
            host,
            verdict: None,
            call: Some(Call {
                func: Func::Known(FuncId::named(name).expect("a table function")),
                on: None,
                args,
            }),
        }
    }

    #[test]
    fn a_panicking_probe_costs_only_its_own_call() {
        let base = Tally::default();
        let verdict = guarded_verdict(|| panic!("probe boom"), &base, Context::Value);
        assert_eq!(verdict.class, Class::Unknown);
        assert!(verdict.reason.contains("panicked") && verdict.reason.contains("probe boom"));
        // The next lowering on the same thread still runs.
        let fine = guarded_verdict(|| Ok(Tally::default()), &base, Context::Statement);
        assert_eq!(fine.class, Class::Dropped);
    }

    #[test]
    fn the_probe_tells_the_classes_apart() {
        let auditor = Auditor::new(&BTreeSet::new(), &[30].into_iter().collect())
            .expect("the probe module builds");
        let quest = FormKey::new("game.esm", 0x10);
        let item = FormKey::new("game.esm", 0x11);
        let forms = Sigs(
            [
                (quest.clone(), "QUST".to_owned()),
                (item.clone(), "MISC".to_owned()),
            ]
            .into_iter()
            .collect(),
        );
        let mut sites = vec![
            site(
                "SetStage",
                Context::Statement,
                Host::Quest,
                vec![Expr::Form(quest.clone()), Expr::Int(10)],
            ),
            site(
                "GetStage",
                Context::Value,
                Host::Object,
                vec![Expr::Form(quest.clone())],
            ),
            site(
                "AddItem",
                Context::Statement,
                Host::Object,
                vec![Expr::Form(item.clone()), Expr::Int(1)],
            ),
            // A statement function read as a value has no value lowering.
            site("RewardXP", Context::Value, Host::Object, vec![Expr::Int(5)]),
            site("PlaySound", Context::Statement, Host::Object, Vec::new()),
        ];
        // A table "dropped" function is an unsupported call in the IR.
        sites[4].call = Some(Call {
            func: Func::Unsupported {
                name: "PlaySound".to_owned(),
            },
            on: None,
            args: Vec::new(),
        });
        auditor.classify(&mut sites, &forms, 2);
        let classes: Vec<Class> = sites
            .iter()
            .map(|s| s.verdict.as_ref().expect("classified").class)
            .collect();
        assert_eq!(
            classes,
            [
                Class::Supported,
                Class::Supported,
                Class::SupportedGivenFacts,
                Class::Fallback,
                Class::Dropped
            ],
            "{sites:#?}"
        );
        let again = auditor.probes();
        auditor.classify(&mut sites, &forms, 1);
        assert_eq!(auditor.probes(), again, "probes are cached");
    }
}
