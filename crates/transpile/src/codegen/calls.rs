//! Function calls: the statement lowering of spec 5.9 and the condition
//! functions of spec 4.8, on Fallout 2 words. A call the table drops, or
//! one with nothing to lower it to, is a counted fallback: as a statement
//! it emits nothing, as a value it reads its fallback (0 unless the table
//! says otherwise).
//!
//! Additions for an activation chain between programs: the state actor
//! values (`Variable01` to `Variable10`) read and write their campaign
//! globals ([`crate::actor_state`]: one known global, one per slot of the
//! running critter, or one per candidate object compared at run time),
//! and fall back as any actor value with no engine read when no global
//! holds them; `SetUnconscious` sets or clears the critter program's
//! inactive bit (`L_FLAGS` 8; waking sets `L_EVP`), as the engine has no
//! word that knocks a critter out; `SetRestrained` on an actor whose patrol
//! runs scripts sets the global that holds it at its point; `Say` and `SayTo` call the topic's
//! `fl_<t>`, which picks its INFO at run time and runs its scripts.

use super::activation::OwnKey;
use super::asm::Proc;
use super::generator::{Gen, Section, Ty, locals};
use super::places::PlaceKind;
use super::runtime::Whom;
use super::words::{self as hw};
use crate::ir::{
    ActorValue, Call, CmpOp, Expr, FormKey, Func, RefExpr, SimId, SimKind, Stat, quest_sub,
};
use crate::lowered::Outcome;
use crate::numbering::derived;

/// The actor value number of Fatigue.
const FATIGUE: u32 = 22;

/// Where a state actor value lives ([`Gen::state_at`]).
pub(super) enum StateAt {
    /// One global.
    One(u32),
    /// Per own reference of the running program: (which one, global).
    ByOwn(Vec<(OwnKey, u32)>),
    /// Per object, compared at run time: (reference, global).
    ByObject(Vec<(FormKey, u32)>),
    /// None: the reason, for the report.
    Nowhere(&'static str),
}

/// The quest a call's first argument names.
fn quest_arg(call: &Call) -> Option<&FormKey> {
    match call.args.first() {
        Some(Expr::Form(form)) => Some(form),
        _ => None,
    }
}

fn form_arg(call: &Call, index: usize) -> Option<&FormKey> {
    match call.args.get(index) {
        Some(Expr::Form(form)) => Some(form),
        Some(Expr::Ref(RefExpr::Placed(form))) => Some(form),
        _ => None,
    }
}

fn int_arg(call: &Call, index: usize) -> Option<i32> {
    match call.args.get(index) {
        Some(Expr::Int(v)) => Some(*v),
        Some(Expr::Float(v)) => Some(*v as i32),
        _ => None,
    }
}

impl Gen<'_, '_> {
    /// A quest's stage position: the global word and the bit of `stage`.
    pub fn stage_bit(&self, quest: &FormKey, stage: i32) -> Option<(u32, i32)> {
        let q = self
            .ctx
            .module
            .quests
            .get(&SimId::of(SimKind::Quest, quest))?;
        let index = i16::try_from(stage).ok()?;
        let (word, bit) = crate::quest::stage_bit(q, index)?;
        Some((word, 1 << bit))
    }

    fn quest_global(&mut self, quest: &FormKey, sub: u32) -> Option<u32> {
        self.global(&SimId::quest_state(quest, sub))
    }

    /// The open state global of the reference `on` names, when the build
    /// placed no object of it (`crate::runtime_state`, `OPEN_<ref>`).
    pub fn open_state_global(&self, on: &Option<RefExpr>) -> Option<u32> {
        match on {
            Some(RefExpr::Placed(r)) => self
                .ctx
                .numbers
                .global(&crate::runtime_state::open_state_global(r)),
            _ => None,
        }
    }

    /// `SetStage q s` (spec 6.2): the stage global to the maximum, the
    /// done and pending bits, and the running flag, at once. Of a quest
    /// without "allow repeated stages", a stage that is done is left
    /// alone, and nothing of this happens (contracts 14.91).
    ///
    /// A call naming a stage of the quest goes to the program's one
    /// procedure for that stage, `sst_<quest>_<stage>`: a program with many
    /// calls stays within the engine's load-time step budget (SPEC-017
    /// section 8.2).
    pub fn set_stage(&mut self, p: &mut Proc, quest: &FormKey, stage: &Expr) {
        if let Expr::Int(v) = stage
            && self.stage_bit(quest, *v).is_some()
            && let Some(index) = self
                .ctx
                .module
                .quests
                .keys()
                .position(|q| *q == SimId::of(SimKind::Quest, quest))
        {
            let name = format!("sst_{index}_{v}");
            p.call_stmt(&name);
            self.pending_procs.insert(name);
            return;
        }
        self.set_stage_body(p, quest, stage);
    }

    /// [`Gen::set_stage`]'s code, in line.
    pub(crate) fn set_stage_body(&mut self, p: &mut Proc, quest: &FormKey, stage: &Expr) {
        let Some(stage_g) = self.quest_global(quest, quest_sub::STAGE) else {
            return;
        };
        let t = p.temp();
        self.expr_int(p, stage);
        p.store_local(t);
        let (stages, repeat): (Vec<i16>, bool) = self
            .ctx
            .module
            .quests
            .get(&SimId::of(SimKind::Quest, quest))
            .map(|q| {
                let indices = q.stages.iter().map(|s| s.index).collect();
                (indices, q.repeat_stages)
            })
            .unwrap_or_default();
        let done_before = p.label();
        if !repeat {
            self.unless_done(p, quest, stage, t, &stages, &done_before);
        }
        // STAGE = max(STAGE, s)
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(stage_g as i32);
            p.host(hw::GLOBAL_VAR);
            p.fetch_local(t);
            p.binary("lt");
        });
        p.push_i(stage_g as i32);
        p.fetch_local(t);
        p.host(hw::SET_GLOBAL_VAR);
        p.place(&skip);
        if let Some(flags) = self.quest_global(quest, quest_sub::FLAGS) {
            self.set_bits(p, flags, 1);
        }
        for index in stages {
            let Some((word, bit)) = self.stage_bit(quest, i32::from(index)) else {
                continue;
            };
            let next = p.label();
            if let Expr::Int(v) = stage {
                if *v != i32::from(index) {
                    continue;
                }
            } else {
                p.branch_false(&next, |p| {
                    p.fetch_local(t);
                    p.push_i(i32::from(index));
                    p.binary("eq");
                });
            }
            if let Some(done) = self.quest_global(quest, quest_sub::DONE + word) {
                self.set_bits(p, done, bit);
            }
            if let Some(pend) = self.quest_global(quest, quest_sub::PEND + word) {
                self.set_bits(p, pend, bit);
            }
            p.place(&next);
        }
        p.place(&done_before);
    }

    /// Goes to `skip` when the stage `SetStage` names is done already: the
    /// literal one, or whichever of `stages` the local `t` holds.
    fn unless_done(
        &mut self,
        p: &mut Proc,
        quest: &FormKey,
        stage: &Expr,
        t: u32,
        stages: &[i16],
        skip: &str,
    ) {
        for &index in stages {
            let literal = match stage {
                Expr::Int(v) if *v != i32::from(index) => continue,
                Expr::Int(_) => true,
                _ => false,
            };
            let Some((word, bit)) = self.stage_bit(quest, i32::from(index)) else {
                continue;
            };
            let Some(done) = self.quest_global(quest, quest_sub::DONE + word) else {
                continue;
            };
            p.branch_false(skip, |p| {
                p.push_i(done as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(bit);
                p.binary("band");
                p.push_i(0);
                p.binary("eq");
                if !literal {
                    // Or the local names another stage.
                    p.fetch_local(t);
                    p.push_i(i32::from(index));
                    p.binary("ne");
                    p.binary("bor");
                }
            });
        }
    }

    /// `SetObjectiveDisplayed q n 1`: marks known the world map area of
    /// each of objective n's targets whose map has one
    /// ([`crate::lowered::LowerFacts::reference_areas`]), as the source
    /// shows a displayed objective's target on its world map. Each area
    /// once, in order; nothing without the table.
    fn mark_target_areas(&mut self, p: &mut Proc, quest: &FormKey, call: &Call) {
        let Some(index) = int_arg(call, 1) else {
            return;
        };
        let areas: std::collections::BTreeSet<u32> = self
            .ctx
            .module
            .quests
            .get(&SimId::of(SimKind::Quest, quest))
            .and_then(|q| q.objectives.iter().find(|o| o.index == index))
            .map(|o| {
                o.targets
                    .iter()
                    .filter_map(|(target, _)| self.ctx.facts.reference_areas.get(target).copied())
                    .collect()
            })
            .unwrap_or_default();
        for area in areas {
            p.push_i(0);
            p.push_i(area as i32);
            p.push_i(1);
            p.host(super::runtime::words::MARK_AREA_KNOWN);
            self.count_in(
                Section::Quests,
                Outcome::Compiled,
                "a displayed objective's target marks its area known",
            );
        }
    }

    fn objective_global(&mut self, quest: &FormKey, call: &Call) -> Option<u32> {
        let Some(index) = int_arg(call, 1) else {
            self.fallback("objective index is not a literal");
            return None;
        };
        self.global(&SimId::objective(quest, index))
    }

    /// Where state value `av` of the actor `on` names is stored
    /// ([`crate::actor_state`]).
    pub(super) fn state_at(&self, on: &Option<RefExpr>, av: u32) -> StateAt {
        let numbers = self.ctx.numbers;
        let global = |r: &FormKey| numbers.global(&crate::actor_state::av_global(r, av));
        let by_own = |pairs: Vec<(OwnKey, FormKey)>| -> StateAt {
            let list: Vec<(OwnKey, u32)> = pairs
                .iter()
                .filter_map(|(k, r)| Some((*k, global(r)?)))
                .collect();
            if list.is_empty() {
                StateAt::Nowhere("an actor value of an actor with no global for it; read as 0")
            } else {
                StateAt::ByOwn(list)
            }
        };
        match on {
            None | Some(RefExpr::SelfRef) => {
                let Some(base) = &self.actor else {
                    return StateAt::Nowhere(
                        "an actor value of an object that is no actor; read as 0",
                    );
                };
                let placements = self
                    .ctx
                    .module
                    .actors
                    .get(base)
                    .map(|a| a.placements.clone())
                    .unwrap_or_default();
                if let [only] = placements.as_slice()
                    && let Some(g) = global(only)
                {
                    return StateAt::One(g);
                }
                let own = self
                    .ctx
                    .numbers
                    .slots
                    .iter()
                    .filter(|(_, s)| {
                        s.placed.as_ref().is_some_and(|o| {
                            o.kind == crate::ir::PlacedKind::Critter && self.program_owns(o)
                        })
                    })
                    .map(|(f, s)| (OwnKey::Slot(s.k), f.clone()))
                    .collect();
                by_own(own)
            }
            Some(RefExpr::Placed(form)) => match global(form) {
                Some(g) => StateAt::One(g),
                None => StateAt::Nowhere(
                    "an actor value of a reference with no global for it; read as 0",
                ),
            },
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(form) => match self.linked_target(form).and_then(|t| global(&t)) {
                    Some(g) => StateAt::One(g),
                    None => StateAt::Nowhere(
                        "an actor value of a linked reference with no global for it; read as 0",
                    ),
                },
                RefExpr::SelfRef if self.scope.has_self => match self.own_linked() {
                    Ok(targets) if targets.len() == 1 && targets[0].0 == OwnKey::Any => {
                        match global(&targets[0].1) {
                            Some(g) => StateAt::One(g),
                            None => StateAt::Nowhere(
                                "an actor value of a linked reference with no global for it; \
                                 read as 0",
                            ),
                        }
                    }
                    Ok(targets) => by_own(targets),
                    Err(reason) => StateAt::Nowhere(reason),
                },
                _ => StateAt::Nowhere(
                    "an actor value of the linked reference of a reference known only at run \
                     time; read as 0",
                ),
            },
            Some(RefExpr::Player) => {
                StateAt::Nowhere("a general-purpose actor value of the player; read as 0")
            }
            Some(RefExpr::Var(_) | RefExpr::Action) => {
                let list: Vec<(FormKey, u32)> = numbers
                    .globals
                    .iter()
                    .filter(|(id, _)| {
                        id.kind == SimKind::Ref && id.sub == crate::ir::actor_sub::AV + av
                    })
                    .filter(|(id, _)| numbers.slots.contains_key(&id.form))
                    .filter(|(id, _)| !self.is_numbered_volume(&id.form))
                    .filter(|(id, _)| !self.ctx.module.held_things.contains(&id.form))
                    .map(|(id, g)| (id.form.clone(), g.index))
                    .collect();
                if list.is_empty() && self.held_by_number(on, av).is_empty() {
                    StateAt::Nowhere(
                        "an actor value of a reference no global is kept for; read as 0",
                    )
                } else {
                    StateAt::ByObject(list)
                }
            }
        }
    }

    /// What the variable `on` can hold with state value `av`, told by its
    /// number, with that value's global: trigger volumes (contracts 14.142)
    /// and the things code activates by a variable alone (14.229).
    fn held_by_number(&self, on: &Option<RefExpr>, av: u32) -> Vec<(FormKey, u32)> {
        let Some(RefExpr::Var(var)) = on else {
            return Vec::new();
        };
        // A volume is no object.
        let object = self.temp_key(var).is_some();
        let things = &self.ctx.module.held_things;
        let global = |r: &FormKey| {
            self.ctx
                .numbers
                .global(&crate::actor_state::av_global(r, av))
        };
        let held = self.held(var).refs.into_iter();
        held.filter(|r| things.contains(r) || !object && self.is_numbered_volume(r))
            .filter_map(|r| {
                let index = global(&r)?;
                Some((r, index))
            })
            .collect()
    }

    /// Whether what `on` names can be one whose script asks who activated
    /// it (`Module::activators`).
    fn may_ask_for_names(&self, on: &Option<RefExpr>) -> bool {
        match self.state_at(on, crate::actor_state::ACTIVATION_AV) {
            StateAt::One(g) => self.asks_for_names(g),
            StateAt::ByOwn(list) => list.iter().any(|(_, g)| self.asks_for_names(*g)),
            StateAt::ByObject(list) => {
                let volumes = self.held_by_number(on, crate::actor_state::ACTIVATION_AV);
                let mut all = list.iter().chain(&volumes);
                all.any(|(_, g)| self.asks_for_names(*g))
            }
            StateAt::Nowhere(_) => false,
        }
    }

    /// Whether state value `av` of `on` has a global here; else the value
    /// lowers as any actor value with no engine read (a reported 0, and a
    /// write dropped), as before [`crate::actor_state`].
    pub(crate) fn state_known(&self, on: &Option<RefExpr>, av: u32) -> bool {
        !matches!(self.state_at(on, av), StateAt::Nowhere(_))
    }

    /// Runs `body` with the global of state value `av` of `on` (its index
    /// pushed by `index`'s caller as a constant): once for a known one,
    /// per slot or per object otherwise. `missing` runs when none matches.
    pub(crate) fn with_state(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        av: u32,
        mut body: impl FnMut(&mut Self, &mut Proc, u32),
        missing: impl FnOnce(&mut Self, &mut Proc),
    ) -> bool {
        match self.state_at(on, av) {
            StateAt::One(g) => {
                body(self, p, g);
                true
            }
            StateAt::ByOwn(list) => {
                let end = p.label();
                let place = Self::own_place(p, list.iter().map(|(k, _)| *k));
                for (key, g) in list {
                    let next = p.label();
                    Self::unless_own(p, key, place, &next);
                    body(self, p, g);
                    p.jump(&end);
                    p.place(&next);
                }
                missing(self, p);
                p.place(&end);
                true
            }
            StateAt::ByObject(list) => {
                let t = p.temp();
                let end = p.label();
                // A trigger volume is no object: told by its number. So is a
                // thing only variables name.
                let volumes = self.held_by_number(on, av);
                if let (Some(RefExpr::Var(var)), false) = (on, volumes.is_empty()) {
                    let object = self.held_value(p, var);
                    p.store_local(t);
                    for (form, g) in volumes {
                        let next = p.label();
                        self.unless_held(p, object, t, Some(&form), &next);
                        body(self, p, g);
                        p.jump(&end);
                        p.place(&next);
                    }
                }
                let on = on.clone().unwrap_or(RefExpr::SelfRef);
                self.object(p, &on);
                p.store_local(t);
                for (form, g) in list {
                    let next = p.label();
                    p.branch_false(&next, |p| p.fetch_local(t));
                    p.branch_false(&next, |p| {
                        p.fetch_local(t);
                        self.slot_object(p, &form);
                        p.binary("eq");
                    });
                    body(self, p, g);
                    p.jump(&end);
                    p.place(&next);
                }
                missing(self, p);
                p.place(&end);
                true
            }
            StateAt::Nowhere(reason) => {
                self.fallback(reason);
                missing(self, p);
                false
            }
        }
    }

    fn actor_value(&mut self, p: &mut Proc, call: &Call) -> Ty {
        let av = match call.args.first() {
            Some(Expr::Int(v)) => ActorValue(*v as u32),
            _ => {
                self.fallback("actor value is not a constant; read as 0");
                p.push_i(0);
                return Ty::Int;
            }
        };
        if av.is_state() && self.state_known(&call.on, av.0) {
            // The value is the result temporary every path stores.
            let t = p.temp();
            let found = self.with_state(
                p,
                &call.on,
                av.0,
                |g, p, index| {
                    g.get_global(p, index);
                    p.store_local(t);
                },
                |_, _| {},
            );
            p.fetch_local(t);
            if found {
                self.count(Outcome::Compiled, "");
            }
            return Ty::Int;
        }
        match (av.stat(), av.0) {
            (Some(Stat::Special(n)), _) => {
                self.subject(p, &call.on);
                p.push_i(i32::from(n));
                p.host(hw::GET_CRITTER_STAT);
            }
            (Some(Stat::Skill(skill)), _) => {
                self.subject(p, &call.on);
                p.push_i(skill as i32);
                p.host(hw::HAS_SKILL);
            }
            (None, 16) => {
                self.subject(p, &call.on);
                p.push_i(35);
                p.host(hw::GET_CRITTER_STAT);
            }
            (None, 23) => {
                p.push_i(4);
                p.host(hw::GET_PC_STAT);
                if let Some(karma) = self.ctx.numbers.global(&derived::karma()) {
                    self.get_global(p, karma);
                    p.binary("add");
                }
            }
            (None, 25..=30) => p.push_i(100),
            // The player's rads, in the source's scale (contracts 14.79).
            (None, 54) if matches!(call.on, Some(RefExpr::Player)) => {
                p.host(hw::DUDE_OBJ);
                p.push_i(37);
                p.host(hw::GET_CRITTER_STAT);
                p.push_f(self.ctx.facts.health.rads);
                p.binary("div");
                p.push_f(0.5);
                p.binary("add");
                p.unary("ftoi");
            }
            _ if self.record_value(&call.on, av.0).is_some() => {
                let value = self.record_value(&call.on, av.0).unwrap_or_default();
                // Fatigue is what a blow takes: nothing left of it in one
                // who lies knocked out (or dead).
                if av.0 == FATIGUE
                    && matches!(&call.func, Func::Known(f) if f.name() == "GetActorValue")
                {
                    let t = p.temp();
                    self.subject(p, &call.on);
                    p.store_local(t);
                    let up = p.label();
                    let end = p.label();
                    p.branch_false(&up, |p| p.fetch_local(t));
                    p.branch_false(&up, |p| {
                        p.fetch_local(t);
                        p.host(hw::CRITTER_STATE);
                        p.push_i(1);
                        p.binary("band");
                    });
                    p.push_i(0);
                    p.jump(&end);
                    p.place(&up);
                    p.push_i(value);
                    p.place(&end);
                } else {
                    p.push_i(value);
                }
            }
            _ => {
                self.fallback(&format!(
                    "actor value {} has no engine read; read as 0",
                    av.0
                ));
                p.push_i(0);
            }
        }
        self.count(Outcome::Compiled, "");
        Ty::Int
    }

    /// Actor value `av` of `on` as its record has it, for a value the layer
    /// keeps nothing of; `None` when the person or the figure is not known.
    fn record_value(&self, on: &Option<RefExpr>, av: u32) -> Option<i32> {
        let Whom::Base(base) = self.whom(on) else {
            return None;
        };
        let module = self.ctx.module;
        let stats = || module.record_stats.get(&base);
        let ai = || module.actors.get(&base).and_then(|a| a.ai);
        Some(match av {
            0 => ai()?.aggression.into(),
            1 => ai()?.confidence.into(),
            2 => ai()?.energy.into(),
            3 => ai()?.responsibility.into(),
            4 => ai()?.mood.into(),
            57 => ai()?.assistance.into(),
            21 => stats()?.speed.into(),
            FATIGUE => stats()?.fatigue.into(),
            _ => return None,
        })
    }

    /// Whether `on` is the running object of an actor program for `base`.
    fn on_self_base(&self, on: &Option<RefExpr>) -> Option<&FormKey> {
        match on {
            None | Some(RefExpr::SelfRef) => self.actor.as_ref(),
            _ => None,
        }
    }

    /// A call whose value is used.
    pub fn call_value(&mut self, p: &mut Proc, call: &Call) -> Ty {
        let name = match &call.func {
            Func::Known(id) => id.name(),
            Func::Unsupported { name } => {
                let name = name.clone();
                self.fallback(&format!("{name} is not supported; read as 0"));
                p.push_i(0);
                return Ty::Int;
            }
        };
        // Inside a use with a weapon the weapon is the one that is used.
        if matches!(name, "IsWeaponOut" | "GetWeaponAnimType" | "IsWeaponInList") {
            if !self.hit_weapon_value(p, call, name) {
                self.drawn_weapon(p, call, name);
            }
            return Ty::Int;
        }
        if name == "GetFactionRelation" {
            self.faction_relation(p, call);
            return Ty::Int;
        }
        if let Some(ty) = self.runtime_value(p, call, name) {
            return ty;
        }
        if matches!(name, "GetDestroyed" | "GetDestructionStage") {
            self.destruction_value(p, call, name);
            return Ty::Int;
        }
        let compiled = |g: &mut Self| g.count(Outcome::Compiled, "");
        match name {
            "GetStage" => {
                if let Some(q) = quest_arg(call).cloned()
                    && let Some(g) = self.quest_global(&q, quest_sub::STAGE)
                {
                    self.get_global(p, g);
                    compiled(self);
                } else {
                    p.push_i(0);
                }
            }
            "GetStageDone" => {
                let quest = quest_arg(call).cloned();
                let stage = int_arg(call, 1);
                match (quest, stage) {
                    (Some(q), Some(s)) => match self.stage_bit(&q, s) {
                        Some((word, bit)) => match self.quest_global(&q, quest_sub::DONE + word) {
                            Some(g) => {
                                self.test_bits(p, g, bit);
                                compiled(self);
                            }
                            None => p.push_i(0),
                        },
                        None => {
                            self.count(
                                Outcome::Folded,
                                "GetStageDone of a stage the quest does not have",
                            );
                            p.push_i(0);
                        }
                    },
                    _ => {
                        self.fallback("GetStageDone with a non-literal argument; read as 0");
                        p.push_i(0);
                    }
                }
            }
            "GetQuestRunning" => match quest_arg(call).cloned() {
                Some(q) => match self.quest_global(&q, quest_sub::FLAGS) {
                    Some(g) => {
                        self.test_bits(p, g, 1);
                        compiled(self);
                    }
                    None => p.push_i(0),
                },
                None => p.push_i(0),
            },
            "GetObjectiveDisplayed" | "GetObjectiveCompleted" => {
                let threshold = if name == "GetObjectiveDisplayed" {
                    1
                } else {
                    2
                };
                match quest_arg(call).cloned() {
                    Some(q) => match self.objective_global(&q, call) {
                        Some(g) => {
                            self.get_global(p, g);
                            p.push_i(threshold);
                            p.binary("ge");
                            compiled(self);
                        }
                        None => p.push_i(0),
                    },
                    None => p.push_i(0),
                }
            }
            "GetDisabled" => self.get_disabled(p, &call.on),
            "GetItemCount" => match self.item_units(call, "GetItemCount") {
                Some(units) if units.is_empty() => p.push_i(0),
                Some(units) => {
                    let t = p.temp();
                    self.holder(p, &call.on, false);
                    p.store_local(t);
                    self.nonzero_or(p, t, |g, p| {
                        for (i, &(pid, _)) in units.iter().enumerate() {
                            p.fetch_local(t);
                            p.push_i(pid as i32);
                            p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
                            g.source_count(p, pid);
                            if i > 0 {
                                p.binary("add");
                            }
                        }
                    });
                }
                None => {
                    self.fallback("GetItemCount of an item with no PID; read as 0");
                    p.push_i(0);
                }
            },
            "GetHasNote" => match form_arg(call, 0) {
                Some(note) => {
                    let note = SimId::of(SimKind::Note, note);
                    match self.global(&note) {
                        Some(g) => {
                            self.get_global(p, g);
                            p.push_i(0);
                            p.binary("gt");
                            compiled(self);
                        }
                        None => p.push_i(0),
                    }
                }
                None => p.push_i(0),
            },
            "GetDead" => {
                if let Some(RefExpr::Placed(r)) = &call.on
                    && let Some(g) = self.ctx.numbers.global(&derived::dead(r))
                {
                    self.get_global(p, g);
                    compiled(self);
                    return Ty::Int;
                }
                let t = p.temp();
                self.subject(p, &call.on);
                p.store_local(t);
                self.nonzero_or(p, t, |_, p| {
                    p.fetch_local(t);
                    p.host(hw::CRITTER_STATE);
                    p.push_i(1);
                    p.binary("band");
                });
                // One who has just killed himself dies when the block ends.
                if matches!(call.on, None | Some(RefExpr::SelfRef))
                    && let Some(doom) = self.doom_local
                {
                    self.get_local(p, doom);
                    p.push_i(0);
                    p.binary("ne");
                    p.binary("bor");
                }
                compiled(self);
            }
            "IsKiller" => self.is_killer(p, call),
            "GetDeadCount" => match form_arg(call, 0).cloned() {
                Some(base) => match self.global(&derived::dead_count(&base)) {
                    Some(g) => {
                        self.get_global(p, g);
                        compiled(self);
                    }
                    None => p.push_i(0),
                },
                None => p.push_i(0),
            },
            "GetActorValue" | "GetBaseActorValue" | "GetPermanentActorValue" => {
                if matches!(call.args.first(), Some(Expr::Int(16))) {
                    let maximum = name != "GetActorValue";
                    compiled(self);
                    return self.health_read(p, &call.on, maximum);
                }
                return self.actor_value(p, call);
            }
            "GetSecondsPassed" => {
                match self.scope.seconds {
                    Some(t) => p.fetch_local(t),
                    None => p.push_f(self.scope.seconds_const),
                }
                compiled(self);
                return Ty::Float;
            }
            "GetCurrentTime" => {
                p.host(hw::GAME_TIME_HOUR);
                p.push_i(100);
                p.binary("div");
                p.host(hw::GAME_TIME_HOUR);
                p.push_i(100);
                p.binary("mod");
                p.push_f(60.0);
                p.binary("div");
                p.binary("add");
                compiled(self);
                return Ty::Float;
            }
            // `METARULE_SKILL_CHECK_TAG` by the engine skill the source
            // skill is (14.152).
            "IsPlayerTagSkill" => {
                let skill = match call.args.first() {
                    Some(Expr::Int(v)) => ActorValue(*v as u32).stat(),
                    _ => None,
                };
                if let Some(Stat::Skill(skill)) = skill {
                    p.push_i(40);
                    p.push_i(skill as i32);
                    p.host(hw::METARULE);
                    compiled(self);
                } else {
                    self.fallback("IsPlayerTagSkill of no skill; read as 0");
                    p.push_i(0);
                }
            }
            // The value without its sign (14.151).
            "abs" => {
                let Some(value) = call.args.first() else {
                    p.push_i(0);
                    return Ty::Int;
                };
                let ty = self.expr(p, value);
                let t = p.temp();
                p.store_local(t);
                let plus = p.label();
                let end = p.label();
                p.branch_false(&plus, |p| {
                    p.fetch_local(t);
                    p.push_i(0);
                    p.binary("lt");
                });
                p.push_i(0);
                p.fetch_local(t);
                p.binary("sub");
                p.jump(&end);
                p.place(&plus);
                p.fetch_local(t);
                p.place(&end);
                compiled(self);
                return ty;
            }
            "GetRandomPercent" => {
                p.push_i(0);
                p.push_i(99);
                p.host(hw::RANDOM);
                compiled(self);
            }
            "GetIsID" => {
                let form = form_arg(call, 0).cloned();
                if let (Some(base), Some(form)) = (self.on_self_base(&call.on).cloned(), &form) {
                    p.push_i(i32::from(&base == form));
                    self.count(Outcome::Folded, "GetIsID on the speaker, folded");
                } else {
                    match form
                        .as_ref()
                        .and_then(|f| self.ctx.numbers.pids.get(f))
                        .copied()
                    {
                        Some(pid) => {
                            let t = p.temp();
                            self.subject(p, &call.on);
                            p.store_local(t);
                            self.nonzero_or(p, t, |_, p| {
                                p.fetch_local(t);
                                p.host(hw::OBJ_PID);
                                p.push_i(pid as i32);
                                p.binary("eq");
                            });
                            compiled(self);
                        }
                        None => {
                            self.fallback("GetIsID of a base with no PID; read as 0");
                            p.push_i(0);
                        }
                    }
                }
            }
            "GetIsSex" | "GetPCIsSex" => {
                let female = int_arg(call, 0).unwrap_or(0);
                let on = if name == "GetPCIsSex" {
                    Some(RefExpr::Player)
                } else {
                    call.on.clone()
                };
                let folded = self
                    .on_self_base(&on)
                    .and_then(|b| self.ctx.module.actors.get(b))
                    .map(|a| a.female);
                match folded {
                    Some(is_female) if name == "GetIsSex" => {
                        p.push_i(i32::from(is_female == (female == 1)));
                        self.count(Outcome::Folded, "GetIsSex on the speaker, folded");
                    }
                    _ => {
                        self.subject(p, &on);
                        p.push_i(34);
                        p.host(hw::GET_CRITTER_STAT);
                        p.push_i(female);
                        p.binary("eq");
                        compiled(self);
                    }
                }
            }
            "GetPCIsRace" | "GetIsRace"
                if name == "GetPCIsRace" || call.on == Some(RefExpr::Player) =>
            {
                match (form_arg(call, 0), &self.ctx.module.player_race) {
                    (Some(form), Some(race)) => {
                        let is_race = form == race;
                        p.push_i(i32::from(is_race));
                        self.count(
                            Outcome::Folded,
                            &format!("{name} of the player: his base record's race"),
                        );
                    }
                    _ => {
                        self.fallback(&format!(
                            "{name}: the player's race is not known; read as 0"
                        ));
                        p.push_i(0);
                    }
                }
            }
            "IsPlayerInRegion" | "PlayerInRegion" => {
                let of_player = Call {
                    on: Some(RefExpr::Player),
                    ..call.clone()
                };
                self.in_place(p, &of_player, PlaceKind::Region);
            }
            "IsPlayerMovingIntoNewSpace" => {
                p.push_i(0);
                self.count(
                    Outcome::Folded,
                    "IsPlayerMovingIntoNewSpace: nothing runs during a map change: 0",
                );
            }
            "GetInFaction" | "GetIsVoiceType" | "GetIsRace" | "GetIsClass" | "GetIsCreature" => {
                let actor = self
                    .on_self_base(&call.on)
                    .and_then(|b| self.ctx.module.actors.get(b));
                let form = form_arg(call, 0);
                let value = actor.map(|a| match name {
                    "GetInFaction" => form.is_some_and(|f| a.factions.iter().any(|(x, _)| x == f)),
                    "GetIsVoiceType" => form.is_some() && a.voice.as_ref() == form,
                    "GetIsRace" => form.is_some() && a.race.as_ref() == form,
                    "GetIsClass" => form.is_some() && a.class.as_ref() == form,
                    _ => a.kind == crate::ir::ActorKind::Creature,
                });
                match value {
                    Some(v) => {
                        p.push_i(i32::from(v));
                        self.count(Outcome::Folded, &format!("{name} on the speaker, folded"));
                    }
                    None => {
                        self.fallback(&format!("{name} on another actor; read as 0"));
                        p.push_i(0);
                    }
                }
            }
            "GetTalkedToPC" => {
                if self.actor.is_some() && matches!(call.on, None | Some(RefExpr::SelfRef)) {
                    self.get_local(p, locals::TALKED);
                    compiled(self);
                } else {
                    self.fallback("GetTalkedToPC outside the speaker's program; read as 0");
                    p.push_i(0);
                }
            }
            "GetIsCurrentPackage" => {
                let ordinal = self.package_ordinal(form_arg(call, 0));
                match (ordinal, self.actor.is_some()) {
                    (Some(n), true) if matches!(call.on, None | Some(RefExpr::SelfRef)) => {
                        self.get_local(p, locals::PKG);
                        p.push_i(n);
                        p.binary("eq");
                        compiled(self);
                    }
                    _ => {
                        if self.current_package_elsewhere(p, call).is_none() {
                            self.fallback(
                                "GetIsCurrentPackage outside the actor's program; read as 0",
                            );
                            p.push_i(0);
                        }
                    }
                }
            }
            "GetCurrentAIPackage" => self.current_ai_package(p, call),
            "GetHealthPercentage" => {
                self.health_fraction(p, &call.on);
                compiled(self);
                return Ty::Float;
            }
            "IsCurrentFurnitureRef" => {
                // The sitting model (contracts 11.16, 11.21): an actor is
                // in the furniture while it stands within one hex of it on
                // its elevation; walking away is standing up.
                match call.args.first() {
                    Some(Expr::Ref(seat)) => {
                        let a = p.temp();
                        let b = p.temp();
                        self.subject_there(p, &call.on);
                        p.store_local(a);
                        self.object_there(p, &seat.clone());
                        p.store_local(b);
                        let no = p.label();
                        let end = p.label();
                        p.branch_false(&no, |p| p.fetch_local(a));
                        p.branch_false(&no, |p| p.fetch_local(b));
                        p.branch_false(&no, |p| {
                            p.fetch_local(a);
                            p.host(hw::ELEVATION);
                            p.fetch_local(b);
                            p.host(hw::ELEVATION);
                            p.binary("eq");
                        });
                        p.fetch_local(a);
                        p.fetch_local(b);
                        p.host(hw::TILE_DISTANCE_OBJS);
                        p.push_i(1);
                        p.binary("le");
                        p.jump(&end);
                        p.place(&no);
                        p.push_i(0);
                        p.place(&end);
                        compiled(self);
                    }
                    _ => {
                        self.fallback("IsCurrentFurnitureRef of something that is no reference");
                        p.push_i(0);
                    }
                }
            }
            "GetDistance" => {
                let other = match call.args.first() {
                    Some(Expr::Ref(r)) => Some(r.clone()),
                    _ => None,
                };
                let subject_place = call.on.as_ref().and_then(|r| self.fixed_place(r));
                let other_place = other.as_ref().and_then(|r| self.fixed_place(r));
                match (other, subject_place, other_place) {
                    // A marker on either side: measured to its hex.
                    (Some(_), None, Some(place)) => {
                        let a = p.temp();
                        self.subject_there(p, &call.on);
                        p.store_local(a);
                        self.distance_to_place(p, a, &place);
                    }
                    (Some(other), Some(place), None) => {
                        let b = p.temp();
                        self.object_there(p, &other);
                        p.store_local(b);
                        self.distance_to_place(p, b, &place);
                    }
                    (Some(other), _, _) => {
                        let a = p.temp();
                        // A marker in a variable, on either side.
                        let target = Some(other.clone());
                        if let Some(place) = self.place_procedure(&target) {
                            self.subject_there(p, &call.on);
                            p.store_local(a);
                            self.distance_to_held(p, a, &other, &place);
                        } else if let Some(place) = self.place_procedure(&call.on) {
                            self.object_there(p, &other);
                            p.store_local(a);
                            let held = call.on.clone().unwrap_or(RefExpr::SelfRef);
                            self.distance_to_held(p, a, &held, &place);
                        } else {
                            let b = p.temp();
                            self.subject_there(p, &call.on);
                            p.store_local(a);
                            self.object_there(p, &other);
                            p.store_local(b);
                            self.distance_between(p, a, b);
                        }
                    }
                    (None, _, _) => {
                        self.fallback("GetDistance to something that is no reference");
                        p.push_i(0);
                    }
                }
            }
            "GetInCell" => self.in_place(p, call, PlaceKind::Cell),
            "GetInWorldspace" => self.in_place(p, call, PlaceKind::Worldspace),
            "IsInCombat" => {
                p.host(hw::COMBAT_IS_INITIALIZED);
                compiled(self);
            }
            "IsInInterior" => {
                // Static when every map the program runs on agrees: a
                // source split into districts runs one program on several
                // exterior maps.
                let interior = self.program_interior();
                match interior {
                    Some(v) => {
                        p.push_i(i32::from(v));
                        self.count(Outcome::Folded, "IsInInterior, static per map");
                    }
                    None => {
                        self.fallback(
                            "IsInInterior in a program bound to no map, or to interiors and \
                             exteriors both; read as 0",
                        );
                        p.push_i(0);
                    }
                }
            }
            "GetIsReference" => match call.args.first() {
                Some(Expr::Ref(r)) => {
                    let r = r.clone();
                    // Of the running reference: `GetSelf == r`, which a
                    // trigger volume (no object) knows at build time only.
                    let me = Expr::Ref(call.on.clone().unwrap_or(RefExpr::SelfRef));
                    self.compare(p, &me, CmpOp::Eq, &Expr::Ref(r));
                    compiled(self);
                }
                _ => p.push_i(0),
            },
            "GetDetected" => match call.args.first() {
                Some(Expr::Ref(r)) => {
                    let r = r.clone();
                    let a = p.temp();
                    let b = p.temp();
                    self.subject(p, &call.on);
                    p.store_local(a);
                    self.object(p, &r);
                    p.store_local(b);
                    let no = p.label();
                    let end = p.label();
                    p.branch_false(&no, |p| p.fetch_local(a));
                    p.branch_false(&no, |p| p.fetch_local(b));
                    Self::unless_hidden(p, a, &no);
                    Self::unless_hidden(p, b, &no);
                    p.fetch_local(a);
                    p.fetch_local(b);
                    p.host(hw::OBJ_CAN_SEE_OBJ);
                    p.jump(&end);
                    p.place(&no);
                    p.push_i(0);
                    p.place(&end);
                    compiled(self);
                }
                _ => p.push_i(0),
            },
            // Contracts 14.206: the party's member of its prototype is
            // the one asked about; the player is nobody's teammate.
            "GetPlayerTeammate" => {
                let t = p.temp();
                self.subject(p, &call.on);
                p.store_local(t);
                let no = p.label();
                let end = p.label();
                p.branch_false(&no, |p| p.fetch_local(t));
                p.branch_false(&no, |p| {
                    p.fetch_local(t);
                    p.host(hw::DUDE_OBJ);
                    p.binary("ne");
                });
                p.fetch_local(t);
                p.host(hw::OBJ_PID);
                p.host(super::runtime::words::PARTY_MEMBER_OBJ);
                p.fetch_local(t);
                p.binary("eq");
                p.jump(&end);
                p.place(&no);
                p.push_i(0);
                p.place(&end);
                compiled(self);
            }
            // Line of sight (contracts 14.194): who asks sees the other.
            "GetLOS" => match call.args.first() {
                Some(Expr::Ref(r)) => {
                    let r = r.clone();
                    self.line_of_sight(p, &call.on, &r);
                    compiled(self);
                }
                _ => p.push_i(0),
            },
            "GetLocked" => {
                let t = p.temp();
                self.subject(p, &call.on);
                p.store_local(t);
                self.nonzero_or(p, t, |_, p| {
                    p.fetch_local(t);
                    p.host(hw::OBJ_IS_LOCKED);
                });
                compiled(self);
            }
            "GetButtonPressed" => {
                if self.button_pressed(p) {
                    compiled(self);
                } else {
                    self.count(
                        Outcome::Folded,
                        "GetButtonPressed with no message box with buttons in the slice: -1",
                    );
                    p.push_i(-1);
                }
            }
            other => {
                self.fallback(&format!("{other} has no value lowering; read as 0"));
                p.push_i(0);
            }
        }
        Ty::Int
    }

    /// The concrete items an item call's first argument stands for, each
    /// with the multiple of the call's count it gives: the item itself, or
    /// the items of a leveled list's level-1 resolution
    /// ([`crate::ir::Module::leveled`]) that have PIDs. Counts the call:
    /// compiled for an item; for a list, compiled with the resolution
    /// named, a fallback for each resolved item without a PID, folded when
    /// the list gives nothing. `None` (nothing counted) when the form is
    /// neither an item with a PID nor a resolved list.
    fn item_units(&mut self, call: &Call, what: &str) -> Option<Vec<(u32, i32)>> {
        let form = form_arg(call, 0)?.clone();
        if let Some(&pid) = self.ctx.numbers.pids.get(&form) {
            self.count(Outcome::Compiled, "");
            return Some(vec![(pid, 1)]);
        }
        let items = self.ctx.module.leveled.get(&form)?.clone();
        if items.is_empty() {
            self.count(
                Outcome::Folded,
                &format!("{what} of a leveled list that gives nothing at level 1; dropped"),
            );
            return Some(Vec::new());
        }
        let mut units = Vec::new();
        for (item, times) in &items {
            match self.ctx.numbers.pids.get(item) {
                Some(&pid) => units.push((pid, *times)),
                None => self.fallback(&format!(
                    "{what}: an item of a leveled list's resolution has no PID; left out"
                )),
            }
        }
        if !units.is_empty() {
            self.count(
                Outcome::Compiled,
                &format!("{what} of a leveled list: its level-1 resolution"),
            );
        }
        Some(units)
    }

    /// The rounds one object of `pid` holds: an ammunition prototype's
    /// pack size, 1 for anything else.
    fn pack(&self, pid: u32) -> i32 {
        self.ctx
            .numbers
            .packs
            .get(&pid)
            .copied()
            .unwrap_or(1)
            .max(1)
    }

    /// The objects of `pid` that hold `count` source units: the count, or
    /// for ammunition the packs that hold so many rounds, rounded up.
    pub(crate) fn objects_of(&self, pid: u32, count: i32) -> i32 {
        let pack = self.pack(pid);
        if pack == 1 || count <= 0 {
            return count;
        }
        (count - 1) / pack + 1
    }

    /// Pushes the objects of `pid` that `count` times `times` source units
    /// are ([`Self::objects_of`], at run time when the count is no literal).
    pub(crate) fn objects(&mut self, p: &mut Proc, count: &Expr, pid: u32, times: i32) {
        let pack = self.pack(pid);
        if pack != 1
            && let Expr::Int(n) = count
        {
            p.push_i(self.objects_of(pid, n.saturating_mul(times)));
            return;
        }
        self.expr_int(p, count);
        if times != 1 {
            p.push_i(times);
            p.binary("mul");
        }
        if pack != 1 {
            p.push_i(pack - 1);
            p.binary("add");
            p.push_i(pack);
            p.binary("div");
        }
    }

    /// Turns the pushed quantity of `pid` an inventory holds into source
    /// units: rounds for ammunition. No script word reads the rounds of a
    /// partly used front pack (SPEC-011 section 3.13), so every pack
    /// counts as full, and what [`Self::objects`] gave for a count reads
    /// back as at least that count and is removed whole by it.
    fn source_count(&self, p: &mut Proc, pid: u32) {
        let pack = self.pack(pid);
        if pack != 1 {
            p.push_i(pack);
            p.binary("mul");
        }
    }

    /// Pushes `value` when the temporary `t` is not 0, else 0.
    pub fn nonzero_or(&mut self, p: &mut Proc, t: u32, value: impl FnOnce(&mut Self, &mut Proc)) {
        let zero = p.label();
        let end = p.label();
        p.branch_false(&zero, |p| p.fetch_local(t));
        value(self, p);
        p.jump(&end);
        p.place(&zero);
        p.push_i(0);
        p.place(&end);
    }

    /// The maps a program runs on: its own map, or the maps of the objects
    /// that run it.
    pub(super) fn program_maps(&self) -> std::collections::BTreeSet<String> {
        use crate::numbering::ProgramKey;
        match &self.key {
            ProgramKey::Map(m) => std::iter::once(m.clone()).collect(),
            _ => self.program_objects().map(|o| o.map.clone()).collect(),
        }
    }

    /// Whether the program runs indoors: `Some` when it runs on at least
    /// one map and every map it runs on is an interior, or none is.
    fn program_interior(&self) -> Option<bool> {
        let maps = self.program_maps();
        let mut flags = maps.iter().map(|m| self.ctx.facts.interiors.contains(m));
        let first = flags.next()?;
        flags.all(|f| f == first).then_some(first)
    }

    /// Whether a placed object runs this program.
    pub fn program_owns(&self, object: &crate::ir::PlacedObject) -> bool {
        use crate::numbering::{ProgramKey, object_key};
        match &self.key {
            ProgramKey::Dispatcher
            | ProgramKey::ItemWatch
            | ProgramKey::Hold
            | ProgramKey::Shots
            | ProgramKey::Help
            | ProgramKey::Aim
            | ProgramKey::Map(_) => false,
            ProgramKey::Critter(base) => {
                object.kind == crate::ir::PlacedKind::Critter && object.base.as_ref() == Some(base)
            }
            key => object_key(self.ctx.module, self.ctx.facts, object).as_ref() == Some(key),
        }
    }

    /// The 1-based ordinal of a package in this actor's list.
    pub fn package_ordinal(&self, package: Option<&FormKey>) -> Option<i32> {
        let package = package?;
        let run = self.ctx.module.runs.get(self.actor.as_ref()?)?;
        run.slots
            .iter()
            .position(|s| &s.package.form == package)
            .map(|i| i as i32 + 1)
    }

    /// [`Self::get_disabled_by_slot`] for an object program.
    fn get_disabled_by_spot(&mut self, p: &mut Proc) -> bool {
        let own: Vec<_> = self
            .own_spots()
            .unwrap_or_default()
            .into_iter()
            .map(|(r, spot)| (spot, self.memberships(&r)))
            .filter(|(_, list)| !list.is_empty())
            .collect();
        if own.is_empty() {
            return false;
        }
        let result = p.temp();
        p.push_i(0);
        p.store_local(result);
        let end = p.label();
        for (spot, list) in own {
            let next = p.label();
            Self::unless_self_at(p, &spot, &next);
            if self.push_hidden(p, &list) {
                p.store_local(result);
            }
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        p.fetch_local(result);
        true
    }

    /// `GetDisabled` (spec 8): the group's state, or a reported 0.
    pub(super) fn get_disabled(&mut self, p: &mut Proc, on: &Option<RefExpr>) {
        let on = &self.state_subject(on);
        let form = match on {
            Some(RefExpr::Placed(form)) => Some(form.clone()),
            // The running object's own reference, when it has one.
            None | Some(RefExpr::SelfRef) if self.scope.has_self => {
                match self.own_references().as_slice() {
                    [only] => Some(only.clone()),
                    _ => None,
                }
            }
            _ => None,
        };
        if form.is_none()
            && matches!(on, None | Some(RefExpr::SelfRef))
            && self.get_disabled_by_slot(p)
        {
            self.count(Outcome::Compiled, "");
            return;
        }
        if let Some(form) = &form
            && self.push_disabled(p, form)
        {
            self.count(Outcome::Compiled, "");
            return;
        }
        if self.held_disabled(p, on) {
            self.count(Outcome::Compiled, "");
            return;
        }
        self.fallback("GetDisabled of a reference in no group; read as 0");
        p.push_i(0);
    }

    /// Pushes whether a placed reference's groups hide it; false, with
    /// nothing pushed, for one in no group.
    pub(super) fn push_disabled(&mut self, p: &mut Proc, form: &FormKey) -> bool {
        // A child with a state of its own: disabled when any of its
        // groups' rules hides it.
        let list = self.memberships(form);
        if list.len() > 1 && self.push_hidden(p, &list) {
            return true;
        }
        let own = self.group_of(form).map(|group| (group, false));
        let parent = self
            .ctx
            .groups_of_child
            .get(form)
            .and_then(|v| v.first())
            .cloned();
        for (group, opposite) in own.into_iter().chain(parent) {
            if let Some(g) = self.global(&group) {
                self.get_global(p, g);
                p.push_i(0);
                p.binary(if opposite { "ne" } else { "eq" });
                return true;
            }
        }
        false
    }

    /// `GetDisabled` of a running object with several placements: the rules
    /// of its instance's groups (0 for an instance in no group), found by
    /// its slot in a critter program and by where it stands in an object's.
    /// False, with nothing pushed, when none of its placements is in a
    /// group.
    pub(crate) fn get_disabled_by_slot(&mut self, p: &mut Proc) -> bool {
        if !self.scope.has_self {
            return false;
        }
        if self.actor.is_none() {
            return self.get_disabled_by_spot(p);
        }
        let own: Vec<(u32, Vec<(SimId, bool)>)> = self
            .own_references()
            .iter()
            .filter_map(|r| {
                let k = self.ctx.numbers.slots.get(r)?.k;
                let list = self.memberships(r);
                (!list.is_empty()).then_some((k, list))
            })
            .collect();
        if own.is_empty() {
            return false;
        }
        let result = p.temp();
        p.push_i(0);
        p.store_local(result);
        let end = p.label();
        for (k, list) in own {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k as i32);
                p.binary("eq");
            });
            if self.push_hidden(p, &list) {
                p.store_local(result);
            }
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        p.fetch_local(result);
        true
    }

    /// A call whose value is not used.
    pub fn call_stmt(&mut self, p: &mut Proc, call: &Call) {
        let name = match &call.func {
            Func::Known(id) => id.name(),
            Func::Unsupported { name } => {
                let name = name.clone();
                self.count(Outcome::Dropped, &format!("{name}: not supported"));
                return;
            }
        };
        if self.lost_on_a_body(call, name) {
            self.count(Outcome::Compiled, "nothing: a body cannot");
            return;
        }
        if self.runtime_stmt(p, call, name) {
            return;
        }
        let compiled = |g: &mut Self| g.count(Outcome::Compiled, "");
        match name {
            "SetStage" => match quest_arg(call).cloned() {
                Some(q) => {
                    let stage = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
                    self.set_stage(p, &q, &stage);
                    compiled(self);
                }
                None => self.fallback("SetStage of no quest; dropped"),
            },
            "StartQuest" | "StopQuest" => match quest_arg(call).cloned() {
                Some(q) => {
                    if let Some(g) = self.quest_global(&q, quest_sub::FLAGS) {
                        if name == "StartQuest" {
                            self.set_bits(p, g, 1);
                        } else {
                            self.clear_bits(p, g, 1);
                        }
                        compiled(self);
                    }
                }
                None => self.fallback(&format!("{name} of no quest; dropped")),
            },
            "SetObjectiveDisplayed" | "SetObjectiveCompleted" => {
                let Some(q) = quest_arg(call).cloned() else {
                    self.fallback(&format!("{name} of no quest; dropped"));
                    return;
                };
                let Some(g) = self.objective_global(&q, call) else {
                    return;
                };
                let flag = call.args.get(2).cloned().unwrap_or(Expr::Int(1));
                let (on_value, off_value) = if name == "SetObjectiveDisplayed" {
                    (1, 0)
                } else {
                    (2, 1)
                };
                let off = p.label();
                let end = p.label();
                self.expr_false(p, &flag, &off);
                if on_value == 1 {
                    // Displayed: 0 becomes 1; a completed objective stays.
                    let skip = p.label();
                    p.branch_false(&skip, |p| {
                        p.push_i(g as i32);
                        p.host(hw::GLOBAL_VAR);
                        p.push_i(1);
                        p.binary("lt");
                    });
                    self.set_global(p, g, 1);
                    p.place(&skip);
                    self.mark_target_areas(p, &q, call);
                    // Showing an objective starts its quest, as `SetStage`
                    // does: a quest that only objectives start (no
                    // `StartQuest`, no stage) is running for
                    // `GetQuestRunning` from then on.
                    if let Some(flags) = self.quest_global(&q, quest_sub::FLAGS) {
                        self.set_bits(p, flags, crate::ir::quest_flags::RUNNING);
                    }
                } else {
                    self.set_global(p, g, 2);
                }
                p.jump(&end);
                p.place(&off);
                if on_value == 1 {
                    self.set_global(p, g, off_value);
                } else {
                    let skip = p.label();
                    p.branch_false(&skip, |p| {
                        p.push_i(g as i32);
                        p.host(hw::GLOBAL_VAR);
                        p.push_i(2);
                        p.binary("eq");
                    });
                    self.set_global(p, g, off_value);
                    p.place(&skip);
                }
                p.place(&end);
                self.count_in(Section::Quests, Outcome::Compiled, "");
                compiled(self);
            }
            "Enable" | "Disable" => {
                self.enable(p, &call.on, name == "Enable");
                compiled(self);
            }
            // A permanent disable: the reference never comes back.
            "MarkForDelete" => {
                self.enable(p, &call.on, false);
                compiled(self);
            }
            "AddItem" => match self.item_units(call, "AddItem") {
                Some(units) => {
                    let count = call.args.get(1).cloned().unwrap_or(Expr::Int(1));
                    if units.is_empty() {
                        return;
                    }
                    self.with_holder(p, &call.on, true, |g, p, t| {
                        for &(pid, times) in &units {
                            p.fetch_local(t);
                            p.push_i(pid as i32);
                            p.push_i(0);
                            p.push_i(0);
                            p.push_i(-1);
                            p.host(hw::CREATE_OBJECT_SID);
                            g.objects(p, &count, pid, times);
                            p.host(hw::ADD_MULT_OBJS_TO_INVEN);
                        }
                    });
                }
                None => self.fallback("AddItem of an item with no PID; dropped"),
            },
            "RemoveItem" => match self.item_units(call, "RemoveItem") {
                Some(units) => {
                    let count = call.args.get(1).cloned().unwrap_or(Expr::Int(1));
                    if units.is_empty() {
                        return;
                    }
                    self.with_holder(p, &call.on, false, |g, p, t| {
                        for &(pid, times) in &units {
                            let item = p.temp();
                            p.fetch_local(t);
                            p.push_i(pid as i32);
                            p.host(hw::OBJ_CARRYING_PID_OBJ);
                            p.store_local(item);
                            let skip = p.label();
                            p.branch_false(&skip, |p| p.fetch_local(item));
                            p.fetch_local(t);
                            p.fetch_local(item);
                            g.objects(p, &count, pid, times);
                            p.host_stmt(hw::RM_MULT_OBJS_FROM_INVEN);
                            p.fetch_local(item);
                            p.host(hw::DESTROY_OBJECT);
                            p.place(&skip);
                        }
                    });
                }
                None => self.fallback("RemoveItem of an item with no PID; dropped"),
            },
            "RemoveAllItems" => {
                let target = match call.args.first() {
                    Some(Expr::Ref(r)) => Some(r.clone()),
                    _ => None,
                };
                match target {
                    Some(target) => {
                        self.move_all(p, &call.on, &target);
                        compiled(self);
                    }
                    None => self.fallback(
                        "RemoveAllItems without a destination: items are not destroyed; dropped",
                    ),
                }
            }
            "AddNote" | "RemoveNote" => match form_arg(call, 0).cloned() {
                Some(note) => {
                    let note = SimId::of(SimKind::Note, &note);
                    if name == "AddNote" {
                        self.add_note(p, &note);
                    } else if let Some(g) = self.global(&note) {
                        self.set_global(p, g, 0);
                    }
                    self.count_in(Section::Terminals, Outcome::Compiled, "");
                    compiled(self);
                }
                None => self.fallback(&format!("{name} of no note; dropped")),
            },
            "AddFormToFormList" | "AddItemToLeveledList" => {
                self.list_injection_stmt(p, call, name);
            }
            "AddTopic" => match form_arg(call, 0).cloned() {
                Some(topic) => {
                    if let Some(g) = self.global(&derived::topic_given(&topic)) {
                        self.set_global(p, g, 1);
                        compiled(self);
                    }
                }
                None => self.fallback("AddTopic of no topic; dropped"),
            },
            "MoveTo" | "MoveToMarker" | "MoveToMarkerWithFade" => self.move_to(p, call),
            "Kill" => self.kill(p, call),
            "EvaluatePackage" | "ResetAI" | "AddScriptPackage" | "RemoveScriptPackage" => {
                self.package_call(p, call, name);
            }
            "StartCombat" if self.scope.in_window => self.fight_after_talk(p, call),
            "StartCombat" => {
                let target = match call.args.first() {
                    Some(Expr::Ref(r)) => r.clone(),
                    _ => RefExpr::Player,
                };
                let d = p.temp();
                self.object(p, &target);
                p.store_local(d);
                self.with_object(p, &call.on, |g, p, t| {
                    let skip = p.label();
                    p.branch_false(&skip, |p| p.fetch_local(d));
                    Self::unless_hidden(p, t, &skip);
                    Self::unless_hidden(p, d, &skip);
                    g.began_it_by_script(p, t, d);
                    p.fetch_local(t);
                    p.fetch_local(d);
                    p.host(hw::ATTACK_SETUP);
                    p.place(&skip);
                });
                compiled(self);
            }
            "SetActorValue" | "ModActorValue" | "RestoreActorValue"
                if crate::actor_state::state_av(call)
                    .is_some_and(|av| self.state_known(&call.on, av)) =>
            {
                let av = crate::actor_state::state_av(call).unwrap_or(0);
                let amount = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
                let value = p.temp();
                self.expr_int(p, &amount);
                p.store_local(value);
                let set = name == "SetActorValue";
                let found = self.with_state(
                    p,
                    &call.on,
                    av,
                    |g, p, index| {
                        g.set_global_with(p, index, |gw, p| {
                            if !set {
                                gw.get_global(p, index);
                            }
                            p.fetch_local(value);
                            if !set {
                                p.binary("add");
                            }
                        });
                    },
                    |_, _| {},
                );
                if found {
                    compiled(self);
                }
            }
            "SetRestrained" if self.state_known(&call.on, crate::actor_state::RESTRAINED_AV) => {
                // Holds a patrolling actor (`crate::actor_state`); on any
                // other the call has no effect (below).
                let flag = call.args.first().cloned().unwrap_or(Expr::Int(1));
                self.with_state(
                    p,
                    &call.on,
                    crate::actor_state::RESTRAINED_AV,
                    |g, p, index| match &flag {
                        Expr::Int(v) => g.set_global(p, index, i32::from(*v != 0)),
                        _ => g.set_global_with(p, index, |g, p| g.expr_int(p, &flag)),
                    },
                    |_, _| {},
                );
                compiled(self);
            }
            "DamageObject" => self.damage_object(p, call),
            "SetDestroyed" => self.set_destroyed(p, call),
            "UseWeapon" => self.ask_for_shot(p, call),
            "SetUnconscious" => {
                let on_self = matches!(call.on, None | Some(RefExpr::SelfRef));
                let flag = call.args.first().cloned().unwrap_or(Expr::Int(1));
                let av = crate::actor_state::UNCONSCIOUS_AV;
                if !on_self && self.state_known(&call.on, av) {
                    // His own program takes it up (14.176).
                    let asked = p.temp();
                    p.push_i(crate::actor_state::WAKE);
                    self.expr_int(p, &flag);
                    p.push_i(0);
                    p.binary("ne");
                    p.binary("sub");
                    p.store_local(asked);
                    self.with_state(
                        p,
                        &call.on,
                        av,
                        |g, p, index| g.set_global_with(p, index, |_, p| p.fetch_local(asked)),
                        |_, _| {},
                    );
                    self.count_in(Section::Packages, Outcome::Compiled, "");
                    compiled(self);
                    return;
                }
                if self.actor.is_none() || !on_self {
                    self.fallback(
                        "SetUnconscious on somebody who is no placed actor, or of an object's \
                         own; dropped",
                    );
                    return;
                }
                let wake = p.label();
                let end = p.label();
                self.expr_false(p, &flag, &wake);
                self.set_local_with(p, locals::FLAGS, |_, p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::INACTIVE);
                    p.binary("bor");
                });
                p.jump(&end);
                p.place(&wake);
                // Waking re-evaluates the packages at once.
                self.set_local_with(p, locals::FLAGS, |_, p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(!locals::INACTIVE);
                    p.binary("band");
                });
                self.set_local(p, locals::EVP, 1);
                p.place(&end);
                self.count_in(Section::Packages, Outcome::Compiled, "");
                compiled(self);
            }
            "SetActorValue" | "ModActorValue" | "RestoreActorValue" => {
                let health = matches!(call.args.first(), Some(Expr::Int(16)));
                if !health {
                    self.fallback(&format!(
                        "{name} of an actor value other than Health; dropped"
                    ));
                    return;
                }
                self.health_write(p, call, name);
            }
            "RewardXP" => {
                let amount = call.args.first().cloned().unwrap_or(Expr::Int(0));
                self.expr_int(p, &amount);
                p.host(hw::GIVE_EXP_POINTS);
                compiled(self);
            }
            "RewardKarma" => match self.ctx.numbers.global(&derived::karma()) {
                Some(g) => {
                    let amount = call.args.first().cloned().unwrap_or(Expr::Int(0));
                    self.set_global_with(p, g, |gw, p| {
                        gw.get_global(p, g);
                        gw.expr_int(p, &amount);
                        p.binary("add");
                    });
                    // Every karma read adds this shadow to the player
                    // sheet's karma, so quests and dialogue see the reward;
                    // only the character screen does not (gap K: no Fallout 2
                    // script word writes the sheet's karma).
                    self.count(
                        Outcome::Compiled,
                        "RewardKarma: kept in the karma shadow global; read back by every karma \
                         condition, not shown on the character screen (gap K)",
                    );
                }
                None => self.fallback("RewardKarma without the karma global; dropped"),
            },
            "SetTagSkills" => self.tag_skills_editor(p),
            menu if crate::chargen::is_menu(menu) => self.character_editor(p),
            "SetPlayerTagSkill" => self.propose_tag_skill(p, call),
            "SexChange" => self.sex_change(p, call),
            "ShowBarterMenu" => {
                if self.scope.dialogue {
                    p.push_i(0);
                    p.host(hw::GDIALOG_BARTER);
                    compiled(self);
                } else {
                    self.fallback("ShowBarterMenu outside dialogue; dropped");
                }
            }
            "Lock" | "Unlock" => {
                let word = if name == "Lock" {
                    hw::OBJ_LOCK
                } else {
                    hw::OBJ_UNLOCK
                };
                // No lock holds on the inner side (contracts 14.141).
                let inner = matches!(&call.on, Some(RefExpr::Placed(r))
                    if self.ctx.module.inner_sides.contains(r));
                if name == "Unlock" || !inner {
                    self.with_object(p, &call.on, |_, p, t| {
                        p.fetch_local(t);
                        p.host(word);
                    });
                }
                // Kept for the object's map, which applies it when it loads
                // (the object may stand on another map).
                if let Some(RefExpr::Placed(r)) = &call.on
                    && let Some(g) = self.lock_state(r)
                {
                    self.set_global(p, g, i32::from(name == "Lock"));
                    self.hours_forgotten(p, r);
                    self.gate_at_once(p, &call.on);
                    self.lock_other_side(p, r, name == "Lock");
                }
                self.count_in(Section::Terminals, Outcome::Compiled, "");
                compiled(self);
            }
            "SetOpenState" => {
                use crate::runtime_state::open_state;
                // A literal goes by the rule of `open_state::opens`.
                let state = match call.args.first() {
                    None => Expr::Int(1),
                    Some(Expr::Int(v)) => Expr::Int(i32::from(open_state::opens(*v))),
                    Some(other) => other.clone(),
                };
                let write = |g: &mut Self, p: &mut Proc, index: u32| {
                    let close = p.label();
                    let end = p.label();
                    g.expr_false(p, &state, &close);
                    g.set_global(p, index, open_state::OPEN);
                    p.jump(&end);
                    p.place(&close);
                    g.set_global(p, index, open_state::CLOSED);
                    p.place(&end);
                    if let Some(way) = g.way_proc(index) {
                        p.call_stmt(&way);
                    }
                };
                if let Some(index) = self.open_state_global(&call.on) {
                    // No object of the reference: its open state global.
                    write(self, p, index);
                    compiled(self);
                    return;
                }
                if self.door_known(&call.on) {
                    // Kept also for the door's map, which applies it when it
                    // loads (the door may stand on another map).
                    self.with_door(p, &call.on, write, |_, _| {});
                    self.gate_at_once(p, &call.on);
                    if self.only_ways(&call.on) {
                        compiled(self);
                        return;
                    }
                }
                self.with_object(p, &call.on, |g, p, t| {
                    let close = p.label();
                    let end = p.label();
                    g.expr_false(p, &state, &close);
                    set_open(p, t, hw::OBJ_OPEN);
                    p.jump(&end);
                    p.place(&close);
                    set_open(p, t, hw::OBJ_CLOSE);
                    p.place(&end);
                });
                compiled(self);
            }
            "Activate" => {
                let on_self = matches!(call.on, None | Some(RefExpr::SelfRef));
                if on_self {
                    // The default action activates the object's activation
                    // children (`crate::activation_parents`).
                    let passed = (self.scope.activation.is_some()
                        || !super::activation::run_blocks_flag(call))
                        && self.pass_on(p);
                    match self.scope.activation {
                        Some(t) if self.scope.scripted_use => {
                            p.push_i(1);
                            p.store_local(t);
                            if passed {
                                compiled(self);
                            } else {
                                self.count(
                                    Outcome::Folded,
                                    "Activate of an actor another object activated: it has no \
                                     activation children, nothing else follows",
                                );
                            }
                        }
                        Some(t) => {
                            p.push_i(1);
                            p.store_local(t);
                            compiled(self);
                        }
                        // An object activating itself outside its
                        // `OnActivate` blocks (`super::activation`): with
                        // flag 1 its blocks run for the actor; else its
                        // default action (a teleport door takes the player
                        // through).
                        None if self.actor.is_none() && self.scope.has_self => {
                            let actor = super::activation::actor_of(call);
                            let by = actor.clone().unwrap_or(RefExpr::SelfRef);
                            if super::activation::run_blocks_flag(call) {
                                match self.act_local {
                                    Some(slot) => {
                                        self.set_local_with(p, slot, |g, p| g.object(p, &by));
                                        if let Some(code) = self.act_code {
                                            let by = Expr::Ref(by.clone());
                                            self.set_local_with(p, code, |g, p| g.identity(p, &by));
                                        }
                                        p.call_stmt(super::activation::ACT_PROC);
                                        compiled(self);
                                    }
                                    None => self.count(
                                        Outcome::Folded,
                                        "Activate on self with flag 1 of an object with no \
                                         OnActivate block: nothing runs",
                                    ),
                                }
                            } else if self.default_activation(p, |g, p| g.object(p, &by)) || passed
                            {
                                compiled(self);
                            } else {
                                self.count(
                                    Outcome::Folded,
                                    "Activate on self outside an activation: the default action \
                                     of an object that is no door is not lowered",
                                );
                            }
                        }
                        None if passed => compiled(self),
                        None => self.count(
                            Outcome::Folded,
                            "Activate on self outside an activation: the default action runs",
                        ),
                    }
                } else if self.state_known(&call.on, crate::actor_state::ACTIVATION_AV) {
                    // A critter or an object with `OnActivate` blocks that
                    // has an activation mailbox: set it (1 the player, 2
                    // another actor); its own program runs its `OnActivate`
                    // blocks, an object's in the map update asked for here, a
                    // critter's on its next tick (the engine's `use_obj` on a
                    // critter loots it, and runs an object's use procedure
                    // with the calling object, not the actor, as the
                    // user). Any other object is used as before.
                    let on = call.on.clone();
                    let actor = super::activation::actor_of(call);
                    let code = Self::activation_code(&actor);
                    let by_player = actor == Some(RefExpr::Player);
                    let unnamed = actor.is_none();
                    // One whose script asks who did it is told (contracts
                    // 14.142).
                    let named = actor
                        .clone()
                        .filter(|r| !matches!(r, RefExpr::Player | RefExpr::Action))
                        .filter(|_| self.may_ask_for_names(&on))
                        .map(|r| self.named_code(p, &r));
                    self.with_state(
                        p,
                        &on,
                        crate::actor_state::ACTIVATION_AV,
                        |g, p, index| {
                            // For the player without the flag its default
                            // action, not its blocks
                            // (`crate::mailbox::BY_PLAYER`).
                            let plain = by_player
                                && !super::activation::run_blocks_flag(call)
                                && g.defaults_alone(index);
                            let code = if unnamed { g.by_nobody(index) } else { code };
                            match named.filter(|_| g.asks_for_names(index)) {
                                Some(name) => {
                                    g.set_global_with(p, index, |_, p| p.fetch_local(name))
                                }
                                None => g.set_global(p, index, if plain { -code } else { code }),
                            }
                            g.ask_reading(p, index);
                        },
                        |g, p| {
                            g.with_object(p, &on, |_, p, t| {
                                p.fetch_local(t);
                                p.host(hw::USE_OBJ);
                            });
                        },
                    );
                    compiled(self);
                } else if self.pass_on_from_outside(p, &call.on) {
                    // A switch with no object of its own.
                    compiled(self);
                } else if self.activate_door_from_outside(
                    p,
                    &call.on,
                    &super::activation::actor_of(call),
                ) {
                    // A teleport door with no script blocks, activated by
                    // the player: through it.
                    compiled(self);
                } else {
                    self.with_object(p, &call.on, |_, p, t| {
                        p.fetch_local(t);
                        p.host(hw::USE_OBJ);
                    });
                    compiled(self);
                }
            }
            "StartConversation" if self.ask_to_talk(p, call) => compiled(self),
            "SetTalkingActivatorActor" => {
                if self.set_voice(p, call) {
                    compiled(self);
                } else {
                    self.count(
                        Outcome::Dropped,
                        "SetTalkingActivatorActor: the activator has lines of its own, or \
                         nobody the lowering can name",
                    );
                }
            }
            "StartConversation" => match self.conversation_request(call) {
                Some((g, n)) => {
                    self.set_global(p, g, n);
                    compiled(self);
                }
                None => self
                    .fallback("StartConversation: no conversation of the speaker matches; dropped"),
            },
            "DisablePlayerControls" => {
                p.host(hw::GAME_UI_DISABLE);
                compiled(self);
            }
            "EnablePlayerControls" => {
                p.host(hw::GAME_UI_ENABLE);
                compiled(self);
            }
            "Say" | "SayTo" if self.ending_chain(p, call, name) => {}
            "Say" | "SayTo" => self.say_float(p, call),
            "PlayBink" => self.play_bink(p, call),
            "ExitGame" => self.exit_game(p),
            "ShowMessage" => {
                let message = form_arg(call, 0)
                    .and_then(|f| {
                        self.ctx
                            .module
                            .messages
                            .get(&SimId::of(SimKind::Message, f))
                    })
                    .cloned();
                let with_buttons = message.as_ref().is_some_and(|m| !m.buttons.is_empty());
                if with_buttons
                    && let Some(m) = &message
                    && self.show_message_reader(p, &m.id)
                {
                    self.count(
                        Outcome::Compiled,
                        "ShowMessage of a message box with buttons: a reader menu",
                    );
                    return;
                }
                match message.and_then(|m| m.text.map(|t| (m.buttons.is_empty(), t))) {
                    Some((plain, text)) => {
                        // A message without buttons (or one whose reader is
                        // missing): a notice. Format codes stay as written.
                        let text = self.text(text);
                        let id = self.msg(&text);
                        self.display(p, None, id);
                        if plain {
                            compiled(self);
                        } else {
                            self.count(
                                Outcome::Fallback,
                                "ShowMessage of a message box with buttons and no reader: a notice",
                            );
                        }
                    }
                    None => {
                        self.fallback("ShowMessage of a message the module does not hold; dropped")
                    }
                }
            }
            "PlaceLeveledActorAtMe" | "AddToFaction" | "RemoveFromFaction" | "SetFactionRank" => {
                self.fallback(&format!(
                    "{name}: the IR does not carry what it needs; dropped"
                ));
            }
            other => {
                // A value function used as a statement: evaluate nothing.
                self.count(
                    Outcome::Dropped,
                    &format!("{other} as a statement has no effect"),
                );
            }
        }
    }

    /// `Say`/`SayTo`: a floating line of the topic's first INFO for this
    /// speaker (spec 5.9), in the speaker's own program only.
    fn say_float(&mut self, p: &mut Proc, call: &Call) {
        let topic = match (call.func.clone(), call.args.as_slice()) {
            (_, [Expr::Form(t), ..]) => Some(t.clone()),
            (_, [_, Expr::Form(t), ..]) => Some(t.clone()),
            _ => None,
        };
        let on_self = matches!(call.on, None | Some(RefExpr::SelfRef));
        if self.scope.in_float && on_self {
            self.fallback("Say inside the scripts of a floated line; dropped");
            return;
        }
        if let (Some(topic), true) = (&topic, on_self)
            && let Some(t) = self.float_topic_index(&SimId::of(SimKind::Topic, topic))
        {
            // The topic's pick at run time: the first INFO that passes
            // floats its line and runs its scripts (`fl_<t>`).
            let heard = crate::runtime_state::addressed(call).and_then(|r| self.heard_index(t, r));
            self.pending_floats.insert((t, heard));
            p.call_stmt(&Self::said_proc("fl", t, heard));
            self.count(Outcome::Compiled, "");
            return;
        }
        let line = match (&topic, on_self) {
            (Some(topic), true) => self.first_line(&SimId::of(SimKind::Topic, topic)),
            _ => None,
        };
        match line {
            Some(id) => {
                self.self_obj(p);
                self.message_str(p, id);
                p.push_i(0);
                p.host(hw::FLOAT_MSG);
                self.count(
                    Outcome::Fallback,
                    "Say: the topic's first line as a floating message",
                );
            }
            None => self.fallback("Say of a topic this program cannot say; dropped"),
        }
    }

    /// `AddFormToFormList` and `AddItemToLeveledList` (`crate::list_injection`):
    /// startup-folded calls are zero-instruction compiled no-ops; dynamic calls
    /// set their runtime flag or restock trigger global to 1.
    fn list_injection_stmt(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let (Some(list), Some(item)) = (form_arg(call, 0).cloned(), form_arg(call, 1).cloned())
        else {
            self.fallback(&format!("{name} without list and item forms; dropped"));
            return;
        };
        let li = &self.ctx.module.list_injection;
        if name == "AddFormToFormList" {
            if li.is_startup_form_list(&list, &item) {
                self.count(Outcome::Compiled, "AddFormToFormList applied at startup");
                return;
            }
            if let Some(flag) = li.form_list_flag(&list, &item).cloned() {
                if let Some(g) = self.global(&flag) {
                    self.set_global(p, g, 1);
                    self.count(Outcome::Compiled, "");
                }
                return;
            }
            self.fallback("AddFormToFormList of no known form list; dropped");
        } else {
            if li.is_startup_leveled_list(&list, &item) {
                self.count(Outcome::Compiled, "AddItemToLeveledList applied at startup");
                return;
            }
            if let Some(trigger) = li.leveled_trigger(&list, &item).cloned() {
                if let Some(g) = self.global(&trigger) {
                    self.set_global(p, g, 1);
                    self.count(Outcome::Compiled, "");
                }
                return;
            }
            self.fallback("AddItemToLeveledList of no known leveled item list; dropped");
        }
    }

    /// `AddNote` (spec 9.2): the note's global, and a message-line notice.
    pub fn add_note(&mut self, p: &mut Proc, note: &SimId) {
        let Some(g) = self.global(note) else {
            return;
        };
        self.set_global(p, g, 1);
        let title = self
            .ctx
            .module
            .notes
            .get(note)
            .and_then(|n| n.title)
            .map(|t| self.text(t));
        if let Some(title) = title {
            let id = self.msg(&title);
            self.display(p, Some(14), id);
        }
    }

    /// Compares a stat read of the player with a value (spec 4.7).
    pub fn player_stat(&mut self, p: &mut Proc, stat: Stat) {
        p.host(hw::DUDE_OBJ);
        match stat {
            Stat::Skill(skill) => {
                p.push_i(skill as i32);
                p.host(hw::HAS_SKILL);
            }
            Stat::Special(n) => {
                p.push_i(i32::from(n));
                p.host(hw::GET_CRITTER_STAT);
            }
        }
    }

    /// Jumps to `label` unless `stat op value` holds for the player.
    pub fn stat_false(&mut self, p: &mut Proc, stat: Stat, op: CmpOp, value: i32, label: &str) {
        p.branch_false(label, |p| {
            self.player_stat(p, stat);
            p.push_i(value);
            p.binary(super::generator::cmp_word(op));
        });
    }
}

/// `SetOpenState` on the object in local `t`: `word` opens or closes it. A
/// lock does not hold a script in the source, but the engine's `obj_open` and
/// `obj_close` refuse a locked object, so the lock is lifted for the call.
pub(super) fn set_open(p: &mut Proc, t: u32, word: hw::HostWord) {
    let plain = p.label();
    let end = p.label();
    p.branch_false(&plain, |p| {
        p.fetch_local(t);
        p.host(hw::OBJ_IS_LOCKED);
    });
    for word in [hw::OBJ_UNLOCK, word, hw::OBJ_LOCK] {
        p.fetch_local(t);
        p.host(word);
    }
    p.jump(&end);
    p.place(&plain);
    p.fetch_local(t);
    p.host(word);
    p.place(&end);
}
