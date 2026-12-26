//! Barks: the source's ambient lines as Fallout 2 floating text (parity P2,
//! contracts 14.28).
//!
//! The source engine says some topics itself, on an event and with no
//! dialogue open: a hello as the player comes near, idle chatter on a
//! timer, the lines of a fight. [`compile`] lowers the INFOs of the topics
//! whose event the target engine has ([`trigger_of`]), the way
//! [`crate::dialogue`] lowers a dialogue: the condition folded on the
//! speaker, quest by quest (higher priority first) and only while the quest
//! runs, random groups drawn. Every other such topic stays unlowered and
//! counted.
//!
//! **Shared, not inlined.** Thousands of speakers say the same few thousand
//! INFOs. After folding, what is left of a speaker's choice for one event is
//! a [`BarkProfile`]; speakers of one voice type, faction and so on have
//! equal ones, and equal ones are kept once. The profiles live in a few
//! global programs ([`Barks::programs`], `codegen::barks`) with one message
//! file each; a speaker's own program only asks for "profile p, in my
//! voice".
//!
//! **Terms on the speaker** (its script's variables, its current package,
//! what it carries) can only be read by the speaker's own program. They are
//! cut out of the condition, listed in [`BarkAsk::terms`], tested by the
//! speaker when it asks and passed in one global each ([`term_global`]), so
//! the rest of the condition stays shared.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::cond::{self, Facts};
use crate::diag::{Category, Diag};
use crate::ir::{
    ActorKind, Call, CmpOp, Cond, Expr, FormKey, Func, Global, GlobalPurpose, RefExpr, SimId,
    SimKind, SpeakerSet, VarRef, VarTy, visit,
};

/// The events a bark is said on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarkKind {
    /// The player comes near.
    Hello,
    /// The idle timer.
    Idle,
    /// The speaker's first turn of a fight.
    CombatStart,
    /// A later turn of its own, on the attack timer.
    Attack,
    /// It is hit.
    Hit,
    /// It dies in a fight.
    Death,
    /// One of its team died since its last turn.
    AllyDeath,
    /// The fight is over.
    CombatEnd,
}

impl BarkKind {
    /// Every kind.
    pub const ALL: [Self; 8] = [
        Self::Hello,
        Self::Idle,
        Self::CombatStart,
        Self::Attack,
        Self::Hit,
        Self::Death,
        Self::AllyDeath,
        Self::CombatEnd,
    ];

    /// The name used in procedures and the report.
    pub fn name(self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::Idle => "idle",
            Self::CombatStart => "start",
            Self::Attack => "attack",
            Self::Hit => "hit",
            Self::Death => "death",
            Self::AllyDeath => "ally",
            Self::CombatEnd => "end",
        }
    }
}

/// The event that says a topic, and the topic's rank among those of the
/// event (a speaker with no passing line of a lower rank says one of the
/// next). The names are the source engine's own fixed topics, as `GREETING`
/// is; a topic with no row is said by an event the target engine does not
/// give (a theft seen, an alert state).
pub fn trigger_of(editor_id: &str) -> Option<(BarkKind, u8)> {
    const TABLE: &[(&str, BarkKind, u8)] = &[
        ("HELLO", BarkKind::Hello, 0),
        ("IdleChatter", BarkKind::Idle, 0),
        ("NormalToCombat", BarkKind::CombatStart, 0),
        // The target has no alert state: a fight starts from calm.
        ("AlertToCombat", BarkKind::CombatStart, 1),
        ("Attack", BarkKind::Attack, 0),
        ("Hit", BarkKind::Hit, 0),
        ("Death", BarkKind::Death, 0),
        ("DeathResponse", BarkKind::AllyDeath, 0),
        ("CombatToNormal", BarkKind::CombatEnd, 0),
    ];
    TABLE
        .iter()
        .find(|(name, ..)| name.eq_ignore_ascii_case(editor_id))
        .map(|&(_, kind, rank)| (kind, rank))
}

/// Whether a running package keeps its actor from saying lines of `kind`.
/// The behaviour bits count only in a package whose general flags drop the
/// default behaviour (measured on both masters: no other package has the
/// hello bit); elsewhere hellos and idle chatter are allowed.
pub fn package_forbids(package: &crate::ir::Package, kind: BarkKind) -> bool {
    use fnv_esm::PackageData;
    let bit = match kind {
        BarkKind::Hello => PackageData::HELLOS_TO_PLAYER,
        BarkKind::Idle => PackageData::ALLOW_IDLE_CHATTER,
        _ => return false,
    };
    package.flags & PackageData::SKIP_FALLOUT_BEHAVIOUR != 0 && package.behaviour_flags & bit == 0
}

/// One line a profile may choose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarkLine {
    /// The INFO.
    pub info: SimId,
    /// What is left of its condition, shared by the profile's speakers.
    pub cond: Cond,
}

/// The lines a speaker may say on one event, in the order they are tried:
/// the first group with a passing line says one of its passing lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarkProfile {
    /// The event.
    pub kind: BarkKind,
    /// The groups; one of several lines is a random group.
    pub groups: Vec<Vec<BarkLine>>,
    /// The voices of the speakers that share it, as positions in
    /// [`Barks::voices`].
    pub voices: BTreeSet<u32>,
}

/// What one speaker asks for on one event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarkAsk {
    /// The profile, as a position in [`Barks::profiles`].
    pub profile: u32,
    /// The terms only the speaker's program can test; term k is passed in
    /// [`term_global`] k.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<Cond>,
}

/// One speaker's barks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BarkSpeaker {
    /// Its voice type's position in [`Barks::voices`], when it has one.
    pub voice: Option<u32>,
    /// What it asks for, by event.
    pub asks: BTreeMap<BarkKind, BarkAsk>,
    /// How many INFOs its asks can say.
    pub lines: u32,
    /// Of those, how many its dialogue does not hold (a topic a script's
    /// `Say` names is lowered there too).
    pub only_barks: u32,
}

/// The source's timers, in game ticks (tenths of a second), and its hello
/// distance.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BarkTiming {
    /// How near the player must come for a hello, in source units.
    pub hello_units: f32,
    /// The least time between two hellos of one actor.
    pub hello_gap: i32,
    /// The least and most time between two idle lines of one actor.
    pub idle: (i32, i32),
    /// The least and most time between two attack lines of one actor.
    pub attack: (i32, i32),
}

impl Default for BarkTiming {
    fn default() -> Self {
        Self {
            hello_units: 200.0,
            hello_gap: 300,
            idle: (150, 600),
            attack: (50, 300),
        }
    }
}

/// Every bark of the module.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Barks {
    /// The profiles, ordered so that each program holds a run of them.
    pub profiles: Vec<BarkProfile>,
    /// The first profile of each program, ascending.
    pub programs: Vec<u32>,
    /// The voice types of the speakers.
    pub voices: Vec<FormKey>,
    /// The speakers, by base.
    pub speakers: BTreeMap<FormKey, BarkSpeaker>,
    /// The timers.
    pub timing: BarkTiming,
}

impl Barks {
    /// Whether the module has none.
    pub fn is_empty(&self) -> bool {
        self.speakers.is_empty()
    }

    /// The profiles of program `n`, as positions.
    pub fn program_range(&self, n: usize) -> std::ops::Range<usize> {
        let at = |n: usize| {
            self.programs
                .get(n)
                .map_or(self.profiles.len(), |&p| p as usize)
        };
        at(n)..at(n + 1)
    }

    /// The most terms an ask passes.
    pub fn max_terms(&self) -> usize {
        self.speakers
            .values()
            .flat_map(|s| s.asks.values())
            .map(|a| a.terms.len())
            .max()
            .unwrap_or(0)
    }
}

/// The most terms of one ask ([`term_global`]); a line that would need more
/// is left out and counted.
pub const MAX_TERMS: usize = 24;

/// The condition terms a program holds at most (an estimate of its size: a
/// term is about ten instructions), so that each stays far inside the
/// engine's load-time step budget.
pub const PROGRAM_TERMS: usize = 12_000;

/// The sub codes of the converter's pseudo-form for the bark globals.
const SUB: u32 = 0x4241_0000;

fn converter_global(sub: u32) -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), SUB + sub)
}

/// The request: `(voice + 1) << 16 | profile + 1`, 0 for none.
pub fn ask_global() -> SimId {
    converter_global(0)
}
/// The object that asked.
pub fn who_global() -> SimId {
    converter_global(1)
}
/// The game time of the last request.
pub fn at_global() -> SimId {
    converter_global(2)
}
/// The team of the last actor killed in a fight, 0 for none.
pub fn fallen_global() -> SimId {
    converter_global(3)
}
/// When it died.
pub fn fallen_at_global() -> SimId {
    converter_global(4)
}
/// Term `k` of the request: 1 when it holds.
pub fn term_global(k: usize) -> SimId {
    converter_global(16 + k as u32)
}

/// Functions with no running object: their call names none, and any program
/// can evaluate it.
const SUBJECTLESS: &[&str] = &[
    "GetPCIsSex",
    "GetStage",
    "GetStageDone",
    "GetQuestRunning",
    "GetQuestCompleted",
    "GetObjectiveCompleted",
    "GetObjectiveDisplayed",
    "GetDeadCount",
    "GetCurrentTime",
    "GetRandomPercent",
    "GetHasNote",
    "GetReputation",
    "GetReputationPct",
    "GetReputationThreshold",
];

/// Statements with no running object, for the lines' result scripts.
const SUBJECTLESS_STATEMENTS: &[&str] = &[
    "SetStage",
    "StartQuest",
    "StopQuest",
    "CompleteQuest",
    "SetObjectiveDisplayed",
    "SetObjectiveCompleted",
    "ShowMap",
    "AddTopic",
    "AddReputation",
    "RemoveReputation",
    "RewardXP",
    "RewardKarma",
    "ShowMessage",
];

fn speaker_ref(r: &RefExpr) -> bool {
    match r {
        RefExpr::SelfRef | RefExpr::Action => true,
        RefExpr::Var(var) => speaker_var(var),
        RefExpr::Linked(inner) => speaker_ref(inner),
        RefExpr::Player | RefExpr::Placed(_) => false,
    }
}

fn speaker_var(var: &VarRef) -> bool {
    matches!(var, VarRef::Local { .. } | VarRef::Temp(_))
}

fn speaker_call(call: &Call) -> bool {
    match &call.on {
        Some(on) => speaker_ref(on),
        None => !matches!(&call.func, Func::Known(id) if SUBJECTLESS.contains(&id.name())),
    }
}

/// Whether an expression reads the speaker.
fn needs_speaker(expr: &Expr) -> bool {
    let mut found = false;
    visit::exprs_in_expr(expr, &mut |e| {
        found |= match e {
            Expr::Var(var) => speaker_var(var),
            Expr::Ref(r) => speaker_ref(r),
            Expr::Call(call) => speaker_call(call),
            _ => false,
        };
    });
    found
}

/// Whether an INFO's result scripts read or change the speaker: the shared
/// program has no running object to run them on.
fn script_needs_speaker(info: &crate::ir::Info) -> bool {
    info.begin.iter().chain(&info.end).any(|block| {
        let mut found = visit::calls_in_stmts(&block.body).into_iter().any(|call| {
            match (&call.on, &call.func) {
                (Some(on), _) => speaker_ref(on),
                (None, Func::Known(id)) => {
                    !SUBJECTLESS.contains(&id.name())
                        && !SUBJECTLESS_STATEMENTS.contains(&id.name())
                }
                (None, Func::Unsupported { .. }) => false,
            }
        });
        visit::vars_in_stmts(&block.body, &mut |var| {
            // A result script's own variables live in the procedure.
            found |= matches!(var, VarRef::Local { script, .. }
                if script.sub == crate::ir::script_sub::RECORD);
        });
        visit::exprs_in_stmts(&block.body, &mut |e| {
            found |= matches!(e, Expr::Ref(r) if speaker_ref(r));
        });
        found
    })
}

/// Whether every leaf of `cond` reads the speaker.
fn all_speaker(cond: &Cond) -> bool {
    match cond {
        Cond::Not(inner) => all_speaker(inner),
        Cond::All(items) | Cond::Any(items) => items.iter().all(all_speaker),
        Cond::Cmp { lhs, rhs, .. } => needs_speaker(lhs) || needs_speaker(rhs),
        Cond::True | Cond::False | Cond::Fallback { .. } => false,
    }
}

/// `cond` with its terms on the speaker cut out into `terms`; `None` when
/// they do not fit.
fn share(cond: &Cond, terms: &mut Vec<Cond>) -> Option<Cond> {
    if all_speaker(cond) {
        let k = match terms.iter().position(|t| t == cond) {
            Some(k) => k,
            None if terms.len() < MAX_TERMS => {
                terms.push(cond.clone());
                terms.len() - 1
            }
            None => return None,
        };
        return Some(Cond::Cmp {
            lhs: Expr::Var(VarRef::Global(term_global(k))),
            op: CmpOp::Ne,
            rhs: Expr::Int(0),
        });
    }
    Some(match cond {
        Cond::Not(inner) => Cond::Not(Box::new(share(inner, terms)?)),
        Cond::All(items) => Cond::All(
            items
                .iter()
                .map(|c| share(c, terms))
                .collect::<Option<_>>()?,
        ),
        Cond::Any(items) => Cond::Any(
            items
                .iter()
                .map(|c| share(c, terms))
                .collect::<Option<_>>()?,
        ),
        other => other.clone(),
    })
}

/// Decides the identity terms on the listener, who is always the player: a
/// line kept for another actor's ears (`GetIsID` of that actor, run on the
/// target) is not a line to the player.
fn fold_listener(cond: &Cond, player: &FormKey) -> Cond {
    match cond {
        Cond::Not(inner) => Cond::Not(Box::new(fold_listener(inner, player))),
        Cond::All(items) => Cond::All(items.iter().map(|c| fold_listener(c, player)).collect()),
        Cond::Any(items) => Cond::Any(items.iter().map(|c| fold_listener(c, player)).collect()),
        Cond::Cmp {
            lhs: Expr::Call(call),
            op,
            rhs,
        } if call.on == Some(RefExpr::Player) => {
            let Func::Known(id) = &call.func else {
                return cond.clone();
            };
            let value = match (id.name(), call.args.first()) {
                ("GetIsID", Some(Expr::Form(form))) => i32::from(form == player),
                ("GetIsVoiceType" | "GetIsCreature", _) => 0,
                _ => return cond.clone(),
            };
            Cond::Cmp {
                lhs: Expr::Int(value),
                op: *op,
                rhs: rhs.clone(),
            }
        }
        other => other.clone(),
    }
}

/// The size of a condition, in terms.
fn weight(cond: &Cond) -> usize {
    match cond {
        Cond::Not(inner) => weight(inner),
        Cond::All(items) | Cond::Any(items) => items.iter().map(weight).sum(),
        Cond::Cmp { .. } => 1,
        Cond::True | Cond::False | Cond::Fallback { .. } => 0,
    }
}

/// Splits INFOs, in the order they are tried, into groups: a run of one
/// quest's random INFOs up to and including a random-end one is one group,
/// every other INFO a group of its own.
pub(crate) fn random_groups<T>(
    items: Vec<T>,
    flags: impl Fn(&T) -> (SimId, bool, bool),
) -> Vec<Vec<T>> {
    let mut out: Vec<Vec<T>> = Vec::new();
    let mut group: Vec<T> = Vec::new();
    let mut quest: Option<SimId> = None;
    for item in items {
        let (q, random, random_end) = flags(&item);
        if quest.as_ref() != Some(&q) && !group.is_empty() {
            out.push(std::mem::take(&mut group));
        }
        quest = Some(q);
        if random || (random_end && !group.is_empty()) {
            group.push(item);
            if random_end {
                out.push(std::mem::take(&mut group));
            }
        } else {
            if !group.is_empty() {
                out.push(std::mem::take(&mut group));
            }
            out.push(vec![item]);
        }
    }
    if !group.is_empty() {
        out.push(group);
    }
    out
}

/// A fingerprint of one group, equal for equal groups.
pub(crate) fn group_print(group: &[BarkLine]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    print_lines(group, &mut hasher);
    hasher.finish()
}

fn print_lines(group: &[BarkLine], hasher: &mut impl Hasher) {
    group.len().hash(hasher);
    for line in group {
        line.info.hash(hasher);
        weight(&line.cond).hash(hasher);
    }
}

fn fingerprint(kind: BarkKind, groups: &[Vec<BarkLine>]) -> u64 {
    // Fixed keys: the same on every run (only used to find equals).
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    kind.hash(&mut hasher);
    for group in groups {
        print_lines(group, &mut hasher);
    }
    hasher.finish()
}

/// Reads the timers from the plugin's settings, each with its default.
fn timing(pass: &Pass<'_>) -> BarkTiming {
    let d = BarkTiming::default();
    let ticks = |name: &str, default: i32| {
        pass.setting(name)
            .filter(|v| v.is_finite() && *v > 0.0)
            .map_or(default, |v| (v * 10.0).round() as i32)
    };
    let span = |low: &str, high: &str, (a, b): (i32, i32)| {
        let low = ticks(low, a);
        (low, ticks(high, b).max(low))
    };
    BarkTiming {
        hello_units: d.hello_units,
        hello_gap: ticks("fAISocialTimerForConversationsMin", d.hello_gap),
        idle: span(
            "fIdleChatterCommentTimer",
            "fIdleChatterCommentTimerMax",
            d.idle,
        ),
        attack: span(
            "fCombatDialogueAttackMinElapsedTime",
            "fCombatDialogueAttackMaxElapsedTime",
            d.attack,
        ),
    }
}

/// The pass (module notes).
pub fn compile(pass: &mut Pass<'_>) {
    if !pass.config.hello_barks {
        return;
    }
    // The barks' INFOs by event, in the order the source tries them: by
    // topic rank, then quest priority, then file order.
    let mut by_kind: BTreeMap<BarkKind, Vec<(u8, i32, SimId)>> = BTreeMap::new();
    let mut silent = 0u32;
    for topic in pass.module.topics.values() {
        let Some((kind, rank)) = trigger_of(&topic.editor_id) else {
            continue;
        };
        for info in &topic.infos {
            let Some(i) = pass.module.infos.get(info) else {
                continue;
            };
            if script_needs_speaker(i) {
                silent += 1;
                continue;
            }
            let priority = pass
                .module
                .quests
                .get(&i.quest)
                .map_or(0, |q| i32::from(q.priority));
            by_kind
                .entry(kind)
                .or_default()
                .push((rank, -priority, info.clone()));
        }
    }
    if silent > 0 {
        pass.diag(Diag::note(
            Category::DialogueBark,
            format!("{silent} ambient lines whose scripts run on their speaker are not said"),
        ));
    }
    for list in by_kind.values_mut() {
        list.sort_by_key(|(rank, priority, _)| (*rank, *priority));
    }
    if by_kind.is_empty() {
        return;
    }
    let dynamic = crate::dialogue::dynamic_factions(pass);
    let quest_terms = crate::dialogue::quest_terms(pass);
    // The player's base record: form 7 of the first master.
    let player = FormKey::new(pass.source.plugins.first().map_or("", |p| p.as_str()), 7);
    let module = &*pass.module;
    // Each INFO's whole condition once: its own and its quest's.
    let mut whole: BTreeMap<&SimId, Cond> = BTreeMap::new();
    for (_, _, info) in by_kind.values().flatten() {
        let i = &module.infos[info];
        let term = quest_terms.get(&i.quest).cloned().unwrap_or(Cond::True);
        let cond = cond::simplify(&fold_listener(
            &Cond::All(vec![i.condition.clone(), term]),
            &player,
        ));
        if cond != Cond::False {
            whole.insert(info, cond);
        }
    }
    let mut barks = Barks {
        timing: timing(pass),
        ..Barks::default()
    };
    let voices: BTreeSet<FormKey> = module
        .actors
        .values()
        .filter(|a| !a.placements.is_empty())
        .filter_map(|a| a.voice.clone())
        .collect();
    barks.voices = voices.into_iter().collect();
    let mut known: HashMap<u64, Vec<u32>> = HashMap::new();
    let mut overflow = 0u32;
    for actor in module.actors.values() {
        if actor.placements.is_empty()
            || matches!(actor.kind, ActorKind::Leveled | ActorKind::Talking)
            || module.bodies.bases.contains(&actor.base)
        {
            continue;
        }
        let facts: Facts = crate::dialogue::facts(pass, &actor.base, &dynamic);
        let mut speaker = BarkSpeaker {
            voice: actor
                .voice
                .as_ref()
                .and_then(|v| barks.voices.binary_search(v).ok())
                .map(|v| v as u32),
            ..BarkSpeaker::default()
        };
        for (&kind, infos) in &by_kind {
            let mut terms = Vec::new();
            let mut lines = Vec::new();
            for (_, _, info) in infos {
                let (Some(cond), Some(i)) = (whole.get(info), module.infos.get(info)) else {
                    continue;
                };
                if matches!(&i.speakers, SpeakerSet::Bases(b) if !b.contains(&actor.base)) {
                    continue;
                }
                let folded = cond::fold(cond, &facts);
                if folded == Cond::False {
                    continue;
                }
                let Some(cond) = share(&folded, &mut terms) else {
                    overflow += 1;
                    continue;
                };
                lines.push(BarkLine {
                    info: info.clone(),
                    cond,
                });
            }
            if lines.is_empty() {
                continue;
            }
            speaker.lines += lines.len() as u32;
            let spoken = module.dialogues.get(&actor.base).map(|d| &d.topics);
            speaker.only_barks += lines
                .iter()
                .filter(|l| !spoken.is_some_and(|t| t.contains_key(&module.infos[&l.info].topic)))
                .count() as u32;
            let groups = random_groups(lines, |l| {
                let i = &module.infos[&l.info];
                (i.quest.clone(), i.flags.random, i.flags.random_end)
            });
            let bucket = known.entry(fingerprint(kind, &groups)).or_default();
            let found = bucket.iter().copied().find(|&p| {
                let p = &barks.profiles[p as usize];
                p.kind == kind && p.groups == groups
            });
            let profile = found.unwrap_or_else(|| {
                let p = barks.profiles.len() as u32;
                bucket.push(p);
                barks.profiles.push(BarkProfile {
                    kind,
                    groups,
                    voices: BTreeSet::new(),
                });
                p
            });
            barks.profiles[profile as usize]
                .voices
                .extend(speaker.voice);
            speaker.asks.insert(kind, BarkAsk { profile, terms });
        }
        if !speaker.asks.is_empty() {
            barks.speakers.insert(actor.base.clone(), speaker);
        }
    }
    if barks.is_empty() {
        return;
    }
    arrange(&mut barks);
    if overflow > 0 {
        pass.diag(Diag::warning(
            Category::DialogueBark,
            format!(
                "{overflow} ambient lines left out: their speaker would pass more than \
                 {MAX_TERMS} terms"
            ),
        ));
    }
    globals(pass, &barks);
    count(pass, &barks);
    pass.module.barks = barks;
}

/// Orders the profiles by event and content, so that those sharing groups
/// are neighbours, and cuts them into programs of at most
/// [`PROGRAM_TERMS`]; a group shared inside a program counts once.
fn arrange(barks: &mut Barks) {
    let mut order: Vec<u32> = (0..barks.profiles.len() as u32).collect();
    let key = |p: &BarkProfile| {
        let first = p
            .groups
            .iter()
            .max_by_key(|g| g.len())
            .and_then(|g| g.first())
            .map(|l| l.info.clone());
        (p.kind, first)
    };
    order.sort_by_cached_key(|&p| (key(&barks.profiles[p as usize]), p));
    let mut moved = vec![0u32; order.len()];
    for (to, &from) in order.iter().enumerate() {
        moved[from as usize] = to as u32;
    }
    let mut old: Vec<Option<BarkProfile>> = std::mem::take(&mut barks.profiles)
        .into_iter()
        .map(Some)
        .collect();
    barks.profiles = order
        .iter()
        .filter_map(|&from| old[from as usize].take())
        .collect();
    for ask in barks
        .speakers
        .values_mut()
        .flat_map(|s| s.asks.values_mut())
    {
        ask.profile = moved[ask.profile as usize];
    }
    let mut held: BTreeSet<(u64, usize)> = BTreeSet::new();
    let mut size = 0;
    for (p, profile) in barks.profiles.iter().enumerate() {
        let groups: Vec<((u64, usize), usize)> = profile
            .groups
            .iter()
            .map(|g| {
                let w: usize = g.iter().map(|l| 2 + weight(&l.cond)).sum();
                ((group_print(g), w), w)
            })
            .collect();
        let adds: usize = groups
            .iter()
            .filter(|(k, _)| !held.contains(k))
            .map(|(_, w)| w)
            .sum();
        if barks.programs.is_empty() || size + adds > PROGRAM_TERMS {
            barks.programs.push(p as u32);
            held.clear();
            size = 0;
        }
        for (k, w) in groups {
            if held.insert(k) {
                size += w;
            }
        }
    }
}

/// The request globals, and the once-flags of the INFOs said.
fn globals(pass: &mut Pass<'_>, barks: &Barks) {
    let mut own = vec![
        (ask_global(), "BARK_ASK".to_owned()),
        (who_global(), "BARK_WHO".to_owned()),
        (at_global(), "BARK_AT".to_owned()),
        (fallen_global(), "BARK_FALLEN".to_owned()),
        (fallen_at_global(), "BARK_FALLEN_AT".to_owned()),
    ];
    own.extend((0..barks.max_terms()).map(|k| (term_global(k), format!("BARK_TERM_{k}"))));
    for (id, name) in own {
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Runtime,
            name,
            ty: VarTy::Int,
            initial: 0,
        });
    }
    let said: BTreeSet<SimId> = barks
        .profiles
        .iter()
        .flat_map(|p| p.groups.iter().flatten())
        .map(|l| l.info.clone())
        .collect();
    crate::dialogue::once_globals(pass, &said);
}

/// Moves the lines now said out of the dialogue counts' unlowered barks,
/// and out of the speakers' notes.
fn count(pass: &mut Pass<'_>, barks: &Barks) {
    let mut said: BTreeMap<SimId, u32> = BTreeMap::new();
    for (base, speaker) in &barks.speakers {
        if let Some(d) = pass.module.dialogues.get_mut(base) {
            d.counts.barks = d.counts.barks.saturating_sub(speaker.only_barks);
        }
        said.insert(SimId::of(SimKind::Actor, base), speaker.only_barks);
    }
    pass.module.diagnostics.retain_mut(|d| {
        if d.category != Category::DialogueBark {
            return true;
        }
        let Some(said) = d.owner.as_ref().and_then(|o| said.get(o)) else {
            return true;
        };
        let left = crate::dialogue::barks_message_count(&d.message).saturating_sub(*said);
        d.message = crate::dialogue::barks_message(left);
        left > 0
    });
}

/// What the report says of the module's ambient lines: per topic the source
/// engine says itself, its INFOs and those some speaker can say; the shared
/// programs; empty when the module has none.
pub fn summary(module: &crate::ir::Module) -> Vec<String> {
    let barks = &module.barks;
    if barks.is_empty() {
        return Vec::new();
    }
    let said: BTreeSet<&SimId> = barks
        .profiles
        .iter()
        .flat_map(|p| p.groups.iter().flatten())
        .map(|l| &l.info)
        .collect();
    let mut out = vec![format!(
        "{} speakers, {} speaker lines from {} INFOs, in {} distinct choices ({}) and {} shared \
         programs; at most {} terms passed by a speaker",
        barks.speakers.len(),
        barks
            .speakers
            .values()
            .map(|s| u64::from(s.lines))
            .sum::<u64>(),
        said.len(),
        barks.profiles.len(),
        BarkKind::ALL
            .iter()
            .map(|k| {
                let n = barks.profiles.iter().filter(|p| p.kind == *k).count();
                format!("{} {n}", k.name())
            })
            .collect::<Vec<_>>()
            .join(", "),
        barks.programs.len(),
        barks.max_terms(),
    )];
    let mut unsaid = (0usize, 0usize);
    for topic in module.topics.values() {
        if trigger_of(&topic.editor_id).is_some() {
            let n = topic.infos.iter().filter(|i| said.contains(i)).count();
            out.push(format!(
                "{}: {n} of {} INFOs said",
                topic.editor_id,
                topic.infos.len()
            ));
        } else if crate::dialogue::is_bark_kind(topic.kind) {
            unsaid.0 += 1;
            unsaid.1 += topic.infos.len();
        }
    }
    out.push(format!(
        "no event of the target engine: {} topics with {} INFOs (said only where a script or a \
         conversation names them)",
        unsaid.0, unsaid.1
    ));
    out
}
