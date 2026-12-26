//! Talking activators that speak for a person (contracts 14.137): the
//! intercoms, radios and locked doors of base `TACT` a script gives a voice
//! with `X.SetTalkingActivatorActor person`.
//!
//! - **Who.** A placed `TACT` a script gives a person. It becomes a speaker
//!   placed as an object ([`ActorKind::Talking`]) whose dialogue is that of
//!   its persons. One that a dialogue line names (`crate::build`) has lines
//!   of its own: it speaks for a person only if some line of the person is
//!   for an activator alone; then the lines that name the activator are said
//!   in the person's voice too.
//! - **Whose lines.** The lines the person's record allows, its identity
//!   terms folded for the person, `IsActorTalkingThroughActivator` true (it
//!   is false for everybody who speaks for himself). The other terms on the
//!   subject read the person, wherever he is: his script's own checks say
//!   whether a dead one still answers, not the activator. What a line leaves
//!   behind (said once, topics given, its result scripts) is kept by the
//!   line, so it counts for the person too.
//! - **Which voice.** The one set last, kept for each placed reference in a
//!   campaign global ([`VOICE_AV`]): the person's place in the activator's
//!   list, from 1; 0 before any script has set one, or after one took it
//!   away (`SetTalkingActivatorActor` with no person): then using it opens
//!   nothing. With several persons, each line also asks who speaks
//!   ([`now_global`]).
//! - **Asked by a script.** `X.StartConversation player [topic]` and
//!   `X.Activate player` of a talking activator (one with lines of its own
//!   too) leave a request in its activation mailbox, which its program
//!   answers by opening the talk.
//!
//! And for everybody: `player.StartConversation X [topic]` is
//! `X.StartConversation player [topic]`; the player has no lines.

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::cond::{self, Facts};
use crate::ir::{
    Actor, ActorKind, Call, CmpOp, Cond, Expr, FormKey, Func, Global, GlobalPurpose, RefExpr,
    SimId, SimKind, SpeakerSet, Stmt, Talker, VarRef, VarTy, Voice, visit,
};

/// The state value of a placed talking activator that keeps its voice.
pub const VOICE_AV: u32 = 0xF3;

/// The global that says whose voice the talk that is open has.
pub fn now_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::new("layer", 0), 0x0002_0400)
}

/// Whether `call` is of the function `name`.
fn is_call(call: &Call, name: &str) -> bool {
    match &call.func {
        Func::Known(id) => id.name() == name,
        Func::Unsupported { name: n } => n.eq_ignore_ascii_case(name),
    }
}

/// `player.StartConversation X` as `X.StartConversation player`.
fn turn_round(stmts: &mut [Stmt]) {
    for stmt in stmts {
        match stmt {
            Stmt::Call(call) => {
                if is_call(call, "StartConversation")
                    && call.on == Some(RefExpr::Player)
                    && let Some(Expr::Ref(other)) = call.args.first().cloned()
                    && other != RefExpr::Player
                {
                    call.on = Some(other);
                    call.args[0] = Expr::Ref(RefExpr::Player);
                }
            }
            Stmt::If { arms, otherwise } => {
                for (_, body) in arms {
                    turn_round(body);
                }
                turn_round(otherwise);
            }
            Stmt::Set(..) | Stmt::Return => {}
        }
    }
}

/// The base of a placed reference, when it is a talking activator's.
fn activator(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    let base = pass.placement(reference)?.base.clone()?;
    (pass.source.bases.get(&base)?.sig == "TACT").then_some(base)
}

/// The base record of a reference, placed or not.
fn base_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placement(reference)
        .and_then(|o| o.base.clone())
        .or_else(|| pass.names.ref_base(reference).cloned())
}

/// Whether `person` has a line that is said through an activator alone.
fn speaks_through(pass: &Pass<'_>, person: &FormKey) -> bool {
    fn alone(cond: &Cond) -> bool {
        match cond {
            Cond::All(items) | Cond::Any(items) => items.iter().any(alone),
            Cond::Cmp {
                lhs: Expr::Call(call),
                op,
                rhs: Expr::Int(v),
            } => {
                is_call(call, "IsActorTalkingThroughActivator")
                    && op.holds(1.0, f64::from(*v))
                    && !op.holds(0.0, f64::from(*v))
            }
            _ => false,
        }
    }
    pass.module.infos.values().any(|info| {
        matches!(&info.speakers, SpeakerSet::Bases(b) if b.contains(person))
            && alone(&info.condition)
    })
}

/// The pass before the dialogue compiler (module notes).
pub fn compile(pass: &mut Pass<'_>) {
    for script in pass.module.scripts.values_mut() {
        for block in &mut script.blocks {
            turn_round(&mut block.body);
        }
    }
    for info in pass.module.infos.values_mut() {
        for block in info.begin.iter_mut().chain(info.end.iter_mut()) {
            turn_round(&mut block.body);
        }
    }
    let mut placed: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    for reference in pass.placed.keys() {
        if let Some(base) = activator(pass, reference) {
            placed.entry(base).or_default().insert(reference.clone());
        }
    }
    if placed.is_empty() {
        return;
    }
    // The activators that run each script as their own.
    let mut runs: BTreeMap<SimId, Vec<FormKey>> = BTreeMap::new();
    for base in placed.keys() {
        if let Some(script) = pass.source.bases[base].script.as_ref() {
            runs.entry(SimId::of(SimKind::Script, script))
                .or_default()
                .push(base.clone());
        }
    }
    let mut persons: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    let mut talkers: BTreeMap<FormKey, Talker> = BTreeMap::new();
    for (script, body) in visit::module_bodies(pass.module) {
        for call in visit::calls_in_stmts(body) {
            let bases: Vec<FormKey> = match &call.on {
                None | Some(RefExpr::SelfRef) => runs.get(script).cloned().unwrap_or_default(),
                Some(RefExpr::Placed(r)) => activator(pass, r).into_iter().collect(),
                _ => Vec::new(),
            };
            if is_call(call, "SetTalkingActivatorActor") {
                if let Some(Expr::Ref(RefExpr::Placed(person))) = call.args.first() {
                    for base in bases {
                        persons.entry(base).or_default().insert(person.clone());
                    }
                }
            } else if let (true, Some(RefExpr::Placed(reference)), [base]) =
                (asks(call), &call.on, bases.as_slice())
            {
                let talker = talkers.entry(base.clone()).or_default();
                talker.asked.insert(reference.clone());
                if let Some(topic) = asked_topic(pass, call)
                    && !talker.topics.contains(&topic)
                {
                    talker.topics.push(topic);
                }
            }
        }
    }
    for (base, list) in persons {
        // One with lines of its own speaks for itself, unless the person
        // has lines for an activator alone: then it has both.
        let own = pass.module.actors.contains_key(&base);
        let voices: Vec<Voice> = list
            .into_iter()
            .filter_map(|reference| {
                let person = base_of(pass, &reference)?;
                pass.module
                    .actors
                    .get(&person)
                    .is_some_and(|a| a.kind != ActorKind::Leveled)
                    .then_some(Voice {
                        reference,
                        base: person,
                    })
            })
            .collect();
        if voices.is_empty() || own && !voices.iter().any(|v| speaks_through(pass, &v.base)) {
            continue;
        }
        pass.module
            .actors
            .entry(base.clone())
            .or_insert_with(|| Actor {
                base: base.clone(),
                editor_id: pass.source.bases[&base].editor_id.clone(),
                kind: ActorKind::Talking,
                script: None,
                packages: Vec::new(),
                factions: Vec::new(),
                voice: None,
                race: None,
                class: None,
                female: false,
                essential: false,
                ai: None,
                placements: placed[&base].iter().cloned().collect(),
            });
        talkers.entry(base).or_default().voices = voices;
    }
    talkers.retain(|base, _| pass.module.actors.contains_key(base));
    if talkers.values().any(|t| !t.voices.is_empty()) {
        let id = now_global();
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Runtime,
            name: "MF_RT_VOICE_NOW".to_owned(),
            ty: VarTy::Int,
            initial: 0,
        });
    }
    pass.module.talkers = talkers;
}

/// Whether `call` asks its reference to talk with the player.
fn asks(call: &Call) -> bool {
    let player = matches!(call.args.first(), Some(Expr::Ref(RefExpr::Player)));
    (is_call(call, "StartConversation") && player)
        || (is_call(call, "Activate") && (player || call.args.is_empty()))
}

/// The topic a `StartConversation` opens on, when it is not the greeting.
fn asked_topic(pass: &Pass<'_>, call: &Call) -> Option<SimId> {
    let Some(Expr::Form(form)) = call.args.get(1) else {
        return None;
    };
    let id = SimId::of(SimKind::Topic, form);
    let topic = pass.module.topics.get(&id)?;
    (!topic
        .editor_id
        .eq_ignore_ascii_case(crate::dialogue::GREETING))
    .then_some(id)
}

/// A line's condition when `voices` speak through an activator: for one of
/// them, folded as the person; with several, the line passes for the one
/// whose voice it is.
pub fn cond_of(
    whole: &Cond,
    voices: &[(Voice, Facts)],
    allowed: &dyn Fn(&FormKey) -> bool,
) -> Cond {
    let mut any = Vec::new();
    for (k, (voice, facts)) in voices.iter().enumerate() {
        if !allowed(&voice.base) {
            continue;
        }
        let folded = cond::fold(whole, facts);
        if folded == Cond::False {
            continue;
        }
        let person = RefExpr::Placed(voice.reference.clone());
        let read = crate::conversation::map_on(&folded, &|on| match on {
            None | Some(RefExpr::SelfRef) => Some(person.clone()),
            other => other.clone(),
        });
        any.push(if voices.len() == 1 {
            read
        } else {
            Cond::All(vec![
                Cond::Cmp {
                    lhs: Expr::Var(VarRef::Global(now_global())),
                    op: CmpOp::Eq,
                    rhs: Expr::Int(k as i32 + 1),
                },
                read,
            ])
        });
    }
    cond::simplify(&Cond::Any(any))
}
