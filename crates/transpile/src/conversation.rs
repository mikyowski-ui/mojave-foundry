//! Scripted conversations (spec 7.3, dialogue packages; spec 5.9,
//! `StartConversation`): a middle pass after [`crate::packages`].
//!
//! The source has two kinds of dialogue package (type 15), told apart by
//! the package's target:
//!
//! - **With the player** (a force-greet): the actor walks to the player and
//!   opens the dialogue, on the package's topic or, with none, its
//!   greeting. The slot's runner becomes [`Runner::Greet`].
//! - **With another actor** (a conversation between two people): the
//!   speaker walks to the target, then the two say the topic's lines in
//!   turn. The slot's runner becomes [`Runner::Converse`].
//!
//! `X.StartConversation target [topic]` in a script is the same thing on
//! request: the speaker's program reads a mailbox (`<ACTOR>_CONV`, the
//! request's ordinal + 1 among the speaker's script requests,
//! [`mailbox_global`]) on its tick and runs the conversation.
//!
//! **The beats.** A conversation with another actor is compiled here into
//! [`Beat`]s, each the lines one party may say in turn, the first whose
//! condition passes being said: the first beat is the opening topic's
//! INFOs said by the speaker; an INFO's next beat is said by the other
//! party, or by the same one when the INFO says so
//! ([`crate::ir::InfoFlags::same_speaker`]): its follow-up INFOs (`TCFU`) when it has them, else the INFOs of
//! its choice topics (`TCLT`), in order; a goodbye INFO, or one with
//! neither, ends the conversation. A beat's lines are checked as the
//! player's dialogue checks a topic's (spec 4.1): quest by quest, higher
//! quest priority first, and each only while its quest runs (the INFO's
//! quest term, [`crate::dialogue::quest_terms`]); so on a shared topic such
//! as `GOODBYE` the scene's own line comes before a generic quest's. Each
//! line's condition is rewritten for
//! the side that says it, as the speaker's program reads it: the terms
//! run on the subject are the sayer's and the terms run on the target
//! (`RefExpr::Player` in a dialogue condition) are the other party's; the
//! identity terms (`GetIsID` and the others [`crate::cond::fold`] decides)
//! are folded for each party by its record, and a line that folds to false
//! for its side is left out. At most [`MAX_BEATS`] beats a conversation (a
//! longer chain ends there, counted).
//!
//! **Talking activators.** The other party of a conversation may be a
//! placed object that is no actor, such as an intercom: the source makes
//! it speak as an actor with `intercom.SetTalkingActivatorActor actor` in
//! a script. Its lines' identity terms are folded for that actor's record
//! when the scripts give the reference exactly one actor; its lines are
//! said at the object.
//!
//! **What falls back** (a diagnostic each, the slot waits): a dialogue
//! package with no target, or with an actor target the slice does not
//! place, or with an actor target and no line its speaker can say first.
//! A `StartConversation` whose speaker is not one actor base the lowering
//! can name, or whose target is no placed reference or the player.
//!
//! A layer with no dialogue package and no `StartConversation` gains
//! nothing: no conversation, no global.

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::cond::fold::{Facts, fold, simplify};
use crate::diag::{Category, Diag};
use crate::ir::once_sub;
use crate::ir::{
    ActorKind, Beat, BeatLine, Call, Cond, Conversation, Expr, FormKey, Func, Global,
    GlobalPurpose, PackageKind, RefExpr, RunTarget, Runner, SimId, SimKind, Stmt, VarTy,
    global_name,
};

/// The most beats one conversation compiles to.
pub const MAX_BEATS: usize = 48;

/// The sub-index base of a script request's id ([`Conversation::id`]).
pub const REQUEST_SUB: u32 = 0x0001_0000;

/// The sub-index of a speaker's mailbox global under its base's
/// [`SimKind::Actor`] id.
pub const MAILBOX_SUB: u32 = 0x0001_0900;

/// The mailbox global of a speaker with script requests: the request's
/// ordinal + 1 among its script requests, 0 for none.
pub fn mailbox_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Actor, base.clone(), MAILBOX_SUB)
}

fn is_player(pass: &Pass<'_>, form: &FormKey) -> bool {
    let first = pass
        .source
        .plugins
        .first()
        .map(String::as_str)
        .unwrap_or("");
    form.as_str()
        .rsplit_once(':')
        .is_some_and(|(p, id)| p == first && (id == "000014" || id == "000007"))
}

/// The base a placed reference stands for.
fn base_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placed
        .get(reference)
        .and_then(|list| list.iter().find_map(|o| o.base.clone()))
        .or_else(|| pass.names.ref_base(reference).cloned())
}

/// `on` with the subject and the target swapped (a condition's run-on
/// subject is `None` or `SelfRef`, its target `Player`).
fn swap_on(on: &Option<RefExpr>) -> Option<RefExpr> {
    match on {
        None | Some(RefExpr::SelfRef) => Some(RefExpr::Player),
        Some(RefExpr::Player) => Some(RefExpr::SelfRef),
        other => other.clone(),
    }
}

/// The calls of a condition with their `on` mapped.
pub(crate) fn map_on(cond: &Cond, f: &dyn Fn(&Option<RefExpr>) -> Option<RefExpr>) -> Cond {
    let call = |e: &Expr| -> Expr {
        match e {
            Expr::Call(c) => Expr::Call(Box::new(Call {
                func: c.func.clone(),
                on: f(&c.on),
                args: c.args.clone(),
            })),
            other => other.clone(),
        }
    };
    match cond {
        Cond::Not(inner) => Cond::Not(Box::new(map_on(inner, f))),
        Cond::All(items) => Cond::All(items.iter().map(|c| map_on(c, f)).collect()),
        Cond::Any(items) => Cond::Any(items.iter().map(|c| map_on(c, f)).collect()),
        Cond::Cmp { lhs, op, rhs } => Cond::Cmp {
            lhs: call(lhs),
            op: *op,
            rhs: call(rhs),
        },
        other => other.clone(),
    }
}

/// The identity terms of the person spoken to that [`heard_by`] decides.
/// Not `GetIsSex`: lines name the player's own sex by reference
/// (`PlayerRef.GetIsSex`) whoever listens, and a condition no longer tells
/// that from the listener's.
const LISTENER_TERMS: [&str; 7] = [
    "GetIsID",
    "GetIsVoiceType",
    "GetIsRace",
    "GetIsClass",
    "GetIsCreature",
    "GetInFaction",
    "GetIsReference",
];

/// The condition of a line said to `listener` instead of the player
/// (`SayTo`; contracts 14.45): the terms on the target that say who it is
/// ([`LISTENER_TERMS`]) are decided from the listener's facts. A term the
/// facts do not decide stays as it was.
pub fn heard_by(cond: &Cond, listener: &Facts) -> Cond {
    fn terms(cond: &Cond, listener: &Facts) -> Cond {
        match cond {
            Cond::Not(inner) => Cond::Not(Box::new(terms(inner, listener))),
            Cond::All(items) => Cond::All(items.iter().map(|c| terms(c, listener)).collect()),
            Cond::Any(items) => Cond::Any(items.iter().map(|c| terms(c, listener)).collect()),
            Cond::Cmp {
                lhs: Expr::Call(call),
                ..
            } if call.on == Some(RefExpr::Player)
                && matches!(&call.func, Func::Known(id) if LISTENER_TERMS.contains(&id.name())) =>
            {
                match fold(&map_on(cond, &swap_on), listener) {
                    decided @ (Cond::True | Cond::False) => decided,
                    _ => cond.clone(),
                }
            }
            other => other.clone(),
        }
    }
    simplify(&terms(cond, listener))
}

/// What is known of the actor or talking activator at `reference`.
pub(crate) fn listener_facts(
    pass: &Pass<'_>,
    reference: &FormKey,
    dynamic: &BTreeMap<FormKey, BTreeSet<FormKey>>,
) -> Facts {
    let own = base_of(pass, reference);
    let actor = own.as_ref().and_then(|b| pass.module.actors.get(b));
    if actor.is_none_or(|a| a.kind == ActorKind::Talking) {
        // A talking activator answers as the actor scripts give it.
        if let Some(b) = talking_actor(pass, reference)
            && pass.module.actors.contains_key(&b)
        {
            let mut facts = crate::dialogue::facts(pass, &b, dynamic);
            if let Some(subject) = &mut facts.subject {
                subject.activator = own;
            }
            return facts;
        }
    }
    match own {
        Some(b) if pass.module.actors.contains_key(&b) => crate::dialogue::facts(pass, &b, dynamic),
        _ => Facts::default(),
    }
}

/// A line's condition for the side that says it (module notes): the
/// sayer's identity terms folded on the subject, the other party's on the
/// target, then the terms mapped onto the speaker's program (`SelfRef` the
/// speaker, the target's placed reference the target).
pub fn side_cond(
    cond: &Cond,
    side: u8,
    speaker: &Facts,
    target: &Facts,
    target_ref: &FormKey,
) -> Cond {
    let (sayer, other) = if side == 0 {
        (speaker, target)
    } else {
        (target, speaker)
    };
    let folded = fold(cond, sayer);
    let swapped = map_on(&folded, &swap_on);
    let folded = map_on(&fold(&swapped, other), &swap_on);
    let target = RefExpr::Placed(target_ref.clone());
    let mapped = map_on(&folded, &|on| match on {
        None | Some(RefExpr::SelfRef) if side == 0 => on.clone(),
        None | Some(RefExpr::SelfRef) => Some(target.clone()),
        Some(RefExpr::Player) if side == 0 => Some(target.clone()),
        Some(RefExpr::Player) => Some(RefExpr::SelfRef),
        other => other.clone(),
    });
    simplify(&mapped)
}

/// The beats of a conversation opening on `start` (module notes).
#[allow(clippy::too_many_arguments)]
fn beats(
    pass: &Pass<'_>,
    quest_terms: &BTreeMap<SimId, Cond>,
    start: Vec<SimId>,
    speaker: &Facts,
    target: &Facts,
    target_ref: &FormKey,
    truncated: &mut bool,
) -> Vec<Beat> {
    let module = &*pass.module;
    let mut out: Vec<Beat> = Vec::new();
    let mut index: BTreeMap<(Vec<SimId>, u8), u32> = BTreeMap::new();
    let mut queue: Vec<(Vec<SimId>, u8)> = vec![(start, 0)];
    index.insert(queue[0].clone(), 0);
    out.push(Beat {
        side: 0,
        lines: Vec::new(),
    });
    let mut at = 0;
    while at < queue.len() {
        let (candidates, side) = queue[at].clone();
        let mut lines = Vec::new();
        for id in &by_quest_priority(pass, &candidates) {
            let Some(info) = module.infos.get(id) else {
                continue;
            };
            // An INFO is said only while its quest runs (spec 4.1), as in
            // the player's dialogue.
            let whole = match quest_terms.get(&info.quest) {
                Some(Cond::True) | None => info.condition.clone(),
                Some(term) => Cond::All(vec![info.condition.clone(), term.clone()]),
            };
            let cond = side_cond(&whole, side, speaker, target, target_ref);
            if cond == Cond::False {
                continue;
            }
            let follow: Vec<SimId> = if info.flags.goodbye {
                Vec::new()
            } else if !info.follow_ups.is_empty() {
                info.follow_ups.clone()
            } else {
                // Two topics can hold the same line: it is asked once.
                let mut asked = BTreeSet::new();
                info.choices
                    .iter()
                    .filter_map(|t| module.topics.get(t))
                    .flat_map(|t| t.infos.iter().cloned())
                    .filter(|line| asked.insert(line.clone()))
                    .collect()
            };
            let next = if follow.is_empty() {
                None
            } else {
                let next_side = if info.flags.same_speaker {
                    side
                } else {
                    1 - side
                };
                let key = (follow, next_side);
                match index.get(&key) {
                    Some(n) => Some(*n),
                    None if out.len() < MAX_BEATS => {
                        let n = out.len() as u32;
                        index.insert(key.clone(), n);
                        out.push(Beat {
                            side: key.1,
                            lines: Vec::new(),
                        });
                        queue.push(key);
                        Some(n)
                    }
                    None => {
                        *truncated = true;
                        None
                    }
                }
            };
            lines.push(BeatLine {
                info: id.clone(),
                cond,
                next,
                again: false,
            });
        }
        out[at].lines = lines;
        at += 1;
    }
    out
}

/// A beat's candidate INFOs in the order the source checks them: quest by
/// quest, higher quest priority first, each quest's in their own order (a
/// stable sort; spec 4.1, as the player's dialogue picks them). A shared
/// topic such as `GOODBYE` holds lines of many quests: the scene's own
/// quest, of a higher priority than the generic dialogue quests, is
/// checked first.
fn by_quest_priority(pass: &Pass<'_>, candidates: &[SimId]) -> Vec<SimId> {
    let module = &*pass.module;
    let priority = |info: &SimId| {
        module
            .infos
            .get(info)
            .and_then(|i| module.quests.get(&i.quest))
            .map_or(0, |q| q.priority)
    };
    let mut ordered = candidates.to_vec();
    ordered.sort_by_key(|info| std::cmp::Reverse(priority(info)));
    ordered
}

/// The opening INFOs of a conversation: its topic's, else the greeting's.
fn opening(pass: &Pass<'_>, topic: Option<&SimId>) -> Vec<SimId> {
    let module = &*pass.module;
    let topic = topic.cloned().or_else(|| {
        module
            .topics
            .values()
            .find(|t| t.editor_id.eq_ignore_ascii_case(crate::dialogue::GREETING))
            .map(|t| t.id.clone())
    });
    topic
        .and_then(|t| module.topics.get(&t))
        .map(|t| t.infos.clone())
        .unwrap_or_default()
}

/// What [`build`] makes of one request.
enum Built {
    Ok(Conversation),
    Fallback(String),
}

#[allow(clippy::too_many_arguments)]
fn build(
    pass: &Pass<'_>,
    dynamic: &BTreeMap<FormKey, BTreeSet<FormKey>>,
    quest_terms: &BTreeMap<SimId, Cond>,
    id: SimId,
    speaker: &FormKey,
    target: Option<&FormKey>,
    topic: Option<SimId>,
    by_script: bool,
    truncated: &mut bool,
) -> Built {
    let Some(target) = target else {
        return Built::Fallback("a dialogue with no target".to_owned());
    };
    if is_player(pass, target) {
        return Built::Ok(Conversation {
            id,
            speaker: speaker.clone(),
            target: RunTarget::Player,
            topic,
            beats: Vec::new(),
            by_script,
        });
    }
    if !pass.placed.contains_key(target) {
        return Built::Fallback("a conversation with an actor the slice does not place".to_owned());
    }
    let speaker_facts = if pass.module.actors.contains_key(speaker) {
        crate::dialogue::facts(pass, speaker, dynamic)
    } else {
        Facts::default()
    };
    let target_facts = listener_facts(pass, target, dynamic);
    let start = opening(pass, topic.as_ref());
    let beats = beats(
        pass,
        quest_terms,
        start,
        &speaker_facts,
        &target_facts,
        target,
        truncated,
    );
    if beats.first().is_none_or(|b| b.lines.is_empty()) {
        return Built::Fallback(
            "a conversation whose speaker can say none of its lines".to_owned(),
        );
    }
    Built::Ok(Conversation {
        id,
        speaker: speaker.clone(),
        target: RunTarget::Ref(target.clone()),
        topic,
        beats,
        by_script,
    })
}

/// The actor a talking activator speaks as (module notes, "Talking
/// activators"): the one actor base that the source's scripts give the
/// placed reference with `reference.SetTalkingActivatorActor actor`; none
/// when they give none or several.
fn talking_actor(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    let on = Some(RefExpr::Placed(reference.clone()));
    let mut bases = BTreeSet::new();
    for script in pass.module.scripts.values() {
        for block in &script.blocks {
            for call in crate::ir::visit::calls_in_stmts(&block.body) {
                let name = match &call.func {
                    Func::Known(id) => id.name(),
                    Func::Unsupported { name } => name.as_str(),
                };
                if !name.eq_ignore_ascii_case("SetTalkingActivatorActor") || call.on != on {
                    continue;
                }
                if let Some(Expr::Ref(RefExpr::Placed(actor))) = call.args.first()
                    && let Some(base) = base_of(pass, actor)
                {
                    bases.insert(base);
                }
            }
        }
    }
    let mut bases = bases.into_iter();
    match (bases.next(), bases.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}

/// The speaker bases a script's `SelfRef` stands for: the actors running
/// it as their object script or at a patrol point, or the one speaker of
/// an INFO whose result script it is.
fn self_bases(pass: &Pass<'_>, script: &SimId) -> Vec<FormKey> {
    let mut out: Vec<FormKey> = pass
        .module
        .actors
        .values()
        .filter(|a| a.script.as_ref() == Some(script))
        .map(|a| a.base.clone())
        .collect();
    if out.is_empty()
        && let Some(crate::ir::ScriptKind::Result(
            crate::ir::ResultOwner::InfoBegin(info) | crate::ir::ResultOwner::InfoEnd(info),
        )) = pass.module.scripts.get(script).map(|s| s.kind.clone())
        && let Some(crate::ir::SpeakerSet::Bases(bases)) =
            pass.module.infos.get(&info).map(|i| i.speakers.clone())
        && let [one] = bases.as_slice()
    {
        out.push(one.clone());
    }
    if script.sub == crate::ir::script_sub::PATROL_POINT {
        out = crate::packages::patrollers(pass.module, script);
    }
    out
}

/// A `StartConversation` call's speaker, target and topic, as the module
/// names them.
pub fn request_of(call: &Call) -> (Option<RefExpr>, Option<RefExpr>, Option<FormKey>) {
    let target = match call.args.first() {
        Some(Expr::Ref(r)) => Some(r.clone()),
        _ => None,
    };
    let topic = match call.args.get(1) {
        Some(Expr::Form(f)) => Some(f.clone()),
        _ => None,
    };
    (call.on.clone(), target, topic)
}

/// The speaker bases of a `StartConversation` run on `on` in `script`.
pub fn speakers_of(pass: &Pass<'_>, script: &SimId, on: &Option<RefExpr>) -> Vec<FormKey> {
    match on {
        Some(RefExpr::Placed(r)) => base_of(pass, r).into_iter().collect(),
        None | Some(RefExpr::SelfRef) => self_bases(pass, script),
        _ => Vec::new(),
    }
}

pub(crate) fn calls_named<'a>(stmts: &'a [Stmt], name: &str) -> Vec<&'a Call> {
    crate::ir::visit::calls_in_stmts(stmts)
        .into_iter()
        .filter(|c| matches!(&c.func, Func::Known(id) if id.name() == name))
        .collect()
}

/// The pass (module notes).
pub fn compile(pass: &mut Pass<'_>) {
    let dynamic = crate::dialogue::dynamic_factions(pass);
    let quest_terms = crate::dialogue::quest_terms(pass);
    let mut out: BTreeMap<FormKey, Vec<Conversation>> = BTreeMap::new();
    let mut diags: Vec<Diag> = Vec::new();
    let mut truncated: BTreeSet<SimId> = BTreeSet::new();
    // Dialogue packages.
    let bases: Vec<FormKey> = pass.module.runs.keys().cloned().collect();
    for base in &bases {
        let slots = pass.module.runs[base].slots.clone();
        let mut runners: Vec<(usize, Runner, Option<String>)> = Vec::new();
        for (i, slot) in slots.iter().enumerate() {
            if slot.kind != PackageKind::Dialogue {
                continue;
            }
            let Some(package) = pass.module.packages.get(&slot.package).cloned() else {
                continue;
            };
            let target = match &package.target {
                Some(crate::ir::Target::Ref(r) | crate::ir::Target::Object(r)) => Some(r.clone()),
                _ => None,
            };
            let target = match (&target, &slot.target) {
                (Some(t), _) if is_player(pass, t) => Some(t.clone()),
                (_, Some(RunTarget::Ref(r))) => Some(r.clone()),
                _ => target,
            };
            let mut cut = false;
            match build(
                pass,
                &dynamic,
                &quest_terms,
                package.id.clone(),
                base,
                target.as_ref(),
                package.topic.clone(),
                false,
                &mut cut,
            ) {
                Built::Ok(conversation) => {
                    if cut {
                        truncated.insert(package.id.clone());
                    }
                    let runner = match conversation.target {
                        RunTarget::Player => Runner::Greet,
                        RunTarget::Ref(_) => Runner::Converse,
                    };
                    if !out
                        .get(base)
                        .is_some_and(|l| l.iter().any(|c| c.id == conversation.id))
                    {
                        out.entry(base.clone()).or_default().push(conversation);
                    }
                    runners.push((i, runner, None));
                }
                Built::Fallback(reason) => {
                    diags.push(
                        Diag::warning(
                            Category::PackageFallback,
                            format!("{reason}: the actor waits"),
                        )
                        .owned_by(&package.id)
                        .about("Dialogue"),
                    );
                    runners.push((i, Runner::Wait, Some(reason)));
                }
            }
        }
        // An actor with presence copies is where its target is while a
        // conversation with it runs (the slot has no place of its own):
        // its rows there say "here", it stays where it stands.
        let target_maps = |slot: &crate::ir::RunSlot| -> BTreeSet<String> {
            match &slot.target {
                Some(RunTarget::Ref(r)) => pass
                    .placed
                    .get(r)
                    .into_iter()
                    .flatten()
                    .map(|o| o.map.clone())
                    .collect(),
                _ => BTreeSet::new(),
            }
        };
        let maps: Vec<BTreeSet<String>> = slots.iter().map(target_maps).collect();
        if let Some(run) = pass.module.runs.get_mut(base) {
            for (i, runner, fallback) in runners {
                run.slots[i].runner = runner;
                if fallback.is_some() {
                    run.slots[i].fallback = fallback;
                }
                if runner == Runner::Converse && run.slots[i].all_places().next().is_none() {
                    let own = run.references.iter_mut().map(|r| &mut r.slots[i]);
                    for row in own.chain([&mut run.slots[i].presence]).flatten() {
                        if maps[i].contains(&row.map) {
                            row.here = true;
                            row.enter = None;
                            row.arrive = None;
                            row.door = None;
                        }
                    }
                }
            }
        }
    }
    // `StartConversation` requests.
    let mut requests: Vec<(FormKey, FormKey, Option<SimId>)> = Vec::new();
    let scripts: Vec<SimId> = pass.module.scripts.keys().cloned().collect();
    for script in &scripts {
        let blocks = pass.module.scripts[script].blocks.clone();
        for block in &blocks {
            for call in calls_named(&block.body, "StartConversation") {
                let (on, target, topic) = request_of(call);
                let target = match target {
                    Some(RefExpr::Placed(r)) => Some(r),
                    Some(RefExpr::Player) => {
                        pass.source.plugins.first().map(|p| FormKey::new(p, 0x14))
                    }
                    _ => None,
                };
                let speakers = speakers_of(pass, script, &on);
                let (Some(target), [speaker]) = (target, speakers.as_slice()) else {
                    diags.push(
                        Diag::warning(
                            Category::PackageFallback,
                            "StartConversation: a speaker or target the lowering cannot name; \
                             dropped",
                        )
                        .owned_by(script)
                        .about("StartConversation"),
                    );
                    continue;
                };
                // A talking activator opens its talk itself (`crate::voices`).
                if is_player(pass, &target) && pass.module.talkers.contains_key(speaker) {
                    continue;
                }
                let topic = topic
                    .filter(|t| {
                        pass.module
                            .topics
                            .contains_key(&SimId::of(SimKind::Topic, t))
                    })
                    .map(|t| SimId::of(SimKind::Topic, &t));
                let key = (speaker.clone(), target, topic);
                if !requests.contains(&key) {
                    requests.push(key);
                }
            }
        }
    }
    requests.sort();
    let mut ordinals: BTreeMap<FormKey, u32> = BTreeMap::new();
    for (speaker, target, topic) in requests {
        let n = ordinals.entry(speaker.clone()).or_insert(0);
        let id = SimId::new(SimKind::Package, speaker.clone(), REQUEST_SUB + *n);
        let mut cut = false;
        match build(
            pass,
            &dynamic,
            &quest_terms,
            id.clone(),
            &speaker,
            Some(&target),
            topic,
            true,
            &mut cut,
        ) {
            Built::Ok(conversation) => {
                if cut {
                    truncated.insert(id);
                }
                *n += 1;
                out.entry(speaker.clone()).or_default().push(conversation);
            }
            Built::Fallback(reason) => diags.push(
                Diag::warning(
                    Category::PackageFallback,
                    format!("StartConversation: {reason}; dropped"),
                )
                .owned_by(&id)
                .about("StartConversation"),
            ),
        }
    }
    for id in truncated {
        diags.push(
            Diag::note(
                Category::PackageFallback,
                format!("a conversation longer than {MAX_BEATS} beats ends there"),
            )
            .owned_by(&id)
            .about("Dialogue"),
        );
    }
    // A speaker with script requests gets its mailbox.
    for (base, list) in &out {
        if list.iter().any(|c| c.by_script) {
            let id = mailbox_global(base);
            let label = pass
                .module
                .actors
                .get(base)
                .and_then(|a| a.editor_id.clone())
                .unwrap_or_else(|| base.to_string());
            pass.module.globals.entry(id.clone()).or_insert(Global {
                id,
                purpose: GlobalPurpose::Runtime,
                name: global_name(&format!("{label}_CONV")),
                ty: VarTy::Int,
                initial: 0,
            });
        }
    }
    for d in diags {
        pass.diag(d);
    }
    pass.module.conversations = out;
    once_marks(pass);
    holds(pass);
}

/// Gives everybody spoken to in a talk between two people, who has packages
/// of his own, the global that keeps him at the one he has until the talk
/// ends (contracts 14.231).
fn holds(pass: &mut Pass<'_>) {
    let mut held: BTreeSet<FormKey> = BTreeSet::new();
    for c in pass.module.conversations.values().flatten() {
        if let RunTarget::Ref(r) = &c.target
            && let Some(base) = base_of(pass, r)
            && pass
                .module
                .runs
                .get(&base)
                .is_some_and(|run| !run.slots.is_empty())
        {
            held.insert(r.clone());
        }
    }
    for reference in held {
        crate::package_bus::need_ref(pass, &reference);
        let id = crate::package_bus::talk_global(&reference);
        let label = crate::package_bus::label(pass, &reference);
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name: global_name(&format!("{label}_TALK")),
            ty: VarTy::Int,
            initial: 0,
        });
    }
}

/// Gives a line said once, or once a day, its mark when it is said only
/// between two people (contracts 14.154): a line the player hears has one.
/// An answer so marked gives way to the others and comes again when none is
/// left: nobody falls silent in the middle of a talk because of the mark.
fn once_marks(pass: &mut Pass<'_>) {
    let mut once: BTreeSet<SimId> = BTreeSet::new();
    let mut conversations = std::mem::take(&mut pass.module.conversations);
    for c in conversations.values_mut().flatten() {
        if c.target == RunTarget::Player {
            continue;
        }
        for beat in &mut c.beats {
            for line in &mut beat.lines {
                let info = &pass.module.infos[&line.info];
                let marked = |sub| pass.module.globals.contains_key(&line.info.with_sub(sub));
                let new = info.flags.say_once && !marked(once_sub::SAY_ONCE)
                    || info.flags.say_once_a_day && !marked(once_sub::SAY_DAY);
                if new {
                    line.again = beat.side == 1;
                    once.insert(line.info.clone());
                }
            }
        }
    }
    pass.module.conversations = conversations;
    crate::dialogue::once_globals(pass, &once);
}

/// A summary of the module's conversations for the report: the dialogue
/// packages by outcome, the fallbacks by reason, and the
/// `StartConversation` calls and requests.
pub fn summary(module: &crate::ir::Module) -> Vec<String> {
    let dialogue: BTreeSet<&SimId> = module
        .packages
        .values()
        .filter(|p| p.kind == PackageKind::Dialogue)
        .map(|p| &p.id)
        .collect();
    let all: Vec<&Conversation> = module.conversations.values().flatten().collect();
    let greets: BTreeSet<&SimId> = all
        .iter()
        .filter(|c| !c.by_script && c.target == RunTarget::Player)
        .map(|c| &c.id)
        .collect();
    let converse: BTreeSet<&SimId> = all
        .iter()
        .filter(|c| !c.by_script && c.target != RunTarget::Player)
        .map(|c| &c.id)
        .collect();
    let lines: usize = all
        .iter()
        .flat_map(|c| c.beats.iter())
        .map(|b| b.lines.len())
        .sum();
    let mut reasons: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for d in &module.diagnostics {
        let owner = d
            .owner
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        if d.category == Category::PackageFallback
            && d.owner.as_ref().is_some_and(|o| {
                dialogue.contains(o) && !greets.contains(o) && !converse.contains(o)
            })
        {
            reasons
                .entry(format!("dialogue package: {}", d.message))
                .or_default()
                .insert(owner);
        } else if d.category == Category::PackageFallback
            && d.message.starts_with("StartConversation")
        {
            reasons.entry(d.message.clone()).or_default().insert(owner);
        }
    }
    let calls = crate::ir::visit::module_bodies(module)
        .into_iter()
        .flat_map(|(_, body)| calls_named(body, "StartConversation"))
        .count();
    let requests = all.iter().filter(|c| c.by_script).count();
    let mut out = vec![
        format!(
            "dialogue packages (type 15) in the module: {}; lowered as force-greets: {}, as \
             conversations with an actor: {} ({} candidate lines); falling back: {}",
            dialogue.len(),
            greets.len(),
            converse.len(),
            lines,
            dialogue.len() - greets.len() - converse.len()
        ),
        format!(
            "StartConversation calls in the module's scripts: {calls}; requests lowered (distinct \
             speaker, target, topic): {requests}"
        ),
    ];
    for (reason, owners) in reasons {
        out.push(format!("{} x {reason}", owners.len()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cond::fold::SubjectFacts;
    use crate::ir::{CmpOp, FuncId};

    fn key(n: u32) -> FormKey {
        FormKey::new("t.esm", n)
    }

    fn is_id(on: Option<RefExpr>, base: u32) -> Cond {
        Cond::Cmp {
            lhs: Expr::Call(Box::new(Call {
                func: Func::Known(FuncId::named("GetIsID").unwrap()),
                on,
                args: vec![Expr::Form(key(base))],
            })),
            op: CmpOp::Eq,
            rhs: Expr::Int(1),
        }
    }

    fn facts(base: u32) -> Facts {
        Facts {
            subject: Some(SubjectFacts {
                base: key(base),
                ..SubjectFacts::default()
            }),
            interior: None,
        }
    }

    #[test]
    fn a_listener_decides_who_is_spoken_to_and_nothing_else() {
        let term = |name: &str, on: Option<RefExpr>, value: i32| Cond::Cmp {
            lhs: Expr::Call(Box::new(Call {
                func: Func::Known(FuncId::named(name).unwrap()),
                on,
                args: vec![Expr::Int(1)],
            })),
            op: CmpOp::Eq,
            rhs: Expr::Int(value),
        };
        let to = is_id(Some(RefExpr::Player), 2);
        assert_eq!(heard_by(&to, &facts(2)), Cond::True);
        assert_eq!(heard_by(&to, &facts(3)), Cond::False);
        // The speaker's own terms, and the sex, which may be the player's
        // own (`PlayerRef.GetIsSex`), stay as they are.
        for kept in [is_id(None, 2), term("GetIsSex", Some(RefExpr::Player), 1)] {
            assert_eq!(heard_by(&kept, &facts(2)), kept);
        }
    }

    #[test]
    fn a_line_s_identity_terms_fold_for_the_side_that_says_it() {
        // Said by A (subject) to B (target).
        let line = Cond::All(vec![is_id(None, 1), is_id(Some(RefExpr::Player), 2)]);
        let (a, b) = (facts(1), facts(2));
        assert_eq!(side_cond(&line, 0, &a, &b, &key(20)), Cond::True);
        assert_eq!(side_cond(&line, 1, &a, &b, &key(20)), Cond::False);
        // A runtime term on the target reads the target's placed reference
        // on side 0, and the speaker itself on side 1.
        let runtime = Cond::Cmp {
            lhs: Expr::Call(Box::new(Call {
                func: Func::Known(FuncId::named("GetDead").unwrap()),
                on: Some(RefExpr::Player),
                args: Vec::new(),
            })),
            op: CmpOp::Eq,
            rhs: Expr::Int(0),
        };
        let on = |c: &Cond| match c {
            Cond::Cmp {
                lhs: Expr::Call(call),
                ..
            } => call.on.clone(),
            _ => None,
        };
        assert_eq!(
            on(&side_cond(&runtime, 0, &a, &b, &key(20))),
            Some(RefExpr::Placed(key(20)))
        );
        assert_eq!(
            on(&side_cond(&runtime, 1, &a, &b, &key(20))),
            Some(RefExpr::SelfRef)
        );
    }
}
