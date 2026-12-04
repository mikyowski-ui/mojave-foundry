//! The lowering of the runtime-state functions (contracts 11.11, the
//! globals of [`crate::runtime_state`]): quest completion, reputations,
//! perks, faction membership and hostility, equipment, map markers,
//! barter, spawns, object state, and the actor values Fallout 2 keeps as
//! critter stats and skills.
//!
//! [`Gen::runtime_value`] and [`Gen::runtime_stmt`] get the first look at
//! every call (`codegen::calls`); a call they do not take (a faction read
//! no script changes, barter inside a dialogue, the state actor values
//! and Health) goes on to the lowering it had before.

use super::asm::Proc;
use super::generator::{Gen, Section, Ty};
use super::places::PlaceKind;
use super::words::{self as hw, HostWord};
use crate::ir::{
    ActorValue, Call, Expr, FormKey, RefExpr, SimId, SimKind, Stat, quest_flags, quest_sub,
};
use crate::lowered::Outcome;
use crate::numbering::ProgramKey;
use crate::runtime_state::{self as rt, BUMPS, THRESHOLDS, hostility};

/// The Fallout 2 words this lowering adds (checked against the engine's
/// table by `tests/runtime_words.rs`).
pub mod words {
    use super::HostWord;

    /// `set_critter_stat(who, stat, amount)`: adds `amount` to the player's
    /// base stat; -1 and no change for any other critter.
    pub const SET_CRITTER_STAT: HostWord = HostWord {
        name: "set_critter_stat",
        args: 3,
        push: true,
    };
    /// `critter_mod_skill(who, skill, amount)`: gives the player `amount`
    /// skill points and spends them on `skill`; nothing for others.
    pub const CRITTER_MOD_SKILL: HostWord = HostWord {
        name: "critter_mod_skill",
        args: 3,
        push: true,
    };
    /// `critter_inven_obj(who, where)`: 0 the worn armour, 1 the right
    /// hand, 2 the left hand (the player's active hand only); 0 for none.
    pub const CRITTER_INVEN_OBJ: HostWord = HostWord {
        name: "critter_inven_obj",
        args: 2,
        push: true,
    };
    /// `mark_area_known(type, index, state)`: type 0 a world map area.
    pub const MARK_AREA_KNOWN: HostWord = HostWord {
        name: "mark_area_known",
        args: 3,
        push: false,
    };
    /// `obj_is_open(obj)`.
    pub const OBJ_IS_OPEN: HostWord = HostWord {
        name: "obj_is_open",
        args: 1,
        push: true,
    };

    /// Every word above.
    pub const ALL: &[HostWord] = &[
        SET_CRITTER_STAT,
        CRITTER_MOD_SKILL,
        CRITTER_INVEN_OBJ,
        MARK_AREA_KNOWN,
        OBJ_IS_OPEN,
    ];
}

/// The most objects one spawn call creates (its count argument).
pub const MAX_SPAWN: i32 = 16;

fn form_at(call: &Call, index: usize) -> Option<&FormKey> {
    match call.args.get(index) {
        Some(Expr::Form(form)) | Some(Expr::Ref(RefExpr::Placed(form))) => Some(form),
        _ => None,
    }
}

fn int_at(call: &Call, index: usize) -> Option<i32> {
    match call.args.get(index) {
        Some(Expr::Int(v)) => Some(*v),
        Some(Expr::Float(v)) => Some(*v as i32),
        _ => None,
    }
}

/// Whose membership or perk a call reads or writes.
enum Whom {
    Player,
    Base(FormKey),
    Unknown,
}

impl Gen<'_, '_> {
    fn on_player(&self, on: &Option<RefExpr>) -> bool {
        matches!(on, Some(RefExpr::Player))
    }

    /// The actor base of a placed reference: the module's actor that lists
    /// it, else its placement's base.
    fn base_of_ref(&self, reference: &FormKey) -> Option<FormKey> {
        if let Some(actor) = self
            .ctx
            .module
            .actors
            .values()
            .find(|a| a.placements.contains(reference))
        {
            return Some(actor.base.clone());
        }
        if let Some(entry) = self.ctx.module.refs.get(reference) {
            return Some(entry.base.clone());
        }
        self.ctx
            .facts
            .placement
            .objects
            .iter()
            .find(|o| o.reference.as_ref() == Some(reference))
            .and_then(|o| o.base.clone())
    }

    fn whom(&self, on: &Option<RefExpr>) -> Whom {
        if self.on_player(on) {
            return Whom::Player;
        }
        match on {
            None | Some(RefExpr::SelfRef) => match &self.actor {
                Some(base) => Whom::Base(base.clone()),
                None => Whom::Unknown,
            },
            Some(RefExpr::Placed(r)) => match self.base_of_ref(r) {
                Some(base) => Whom::Base(base),
                None => Whom::Unknown,
            },
            // A linked reference known at build time: the placement's or
            // the module's `XLKR` of a placed reference, or the one target
            // of the running object's own references.
            Some(RefExpr::Linked(inner)) => {
                let target = match &**inner {
                    RefExpr::Placed(r) => self.linked_target(r),
                    RefExpr::SelfRef if self.scope.has_self => match self.own_linked() {
                        Ok(targets) if targets.len() == 1 && targets[0].0.is_none() => {
                            Some(targets[0].1.clone())
                        }
                        _ => None,
                    },
                    _ => None,
                };
                match target.and_then(|t| self.base_of_ref(&t)) {
                    Some(base) => Whom::Base(base),
                    None => Whom::Unknown,
                }
            }
            _ => Whom::Unknown,
        }
    }

    /// The aggression global of the running actor, when a script sets it.
    fn own_aggression(&self) -> Option<u32> {
        let base = self.actor.as_ref()?;
        self.ctx.numbers.global(&rt::aggression_global(base))
    }

    /// The membership global of `faction` for `whom`, when a script
    /// changes it.
    fn member_global(&self, whom: &Whom, faction: &FormKey) -> Option<u32> {
        let numbers = self.ctx.numbers;
        match whom {
            Whom::Player => numbers.global(&rt::player_member_global(faction)),
            Whom::Base(base) => {
                let ordinal = self.ctx.module.runtime.ordinal(faction)?;
                numbers.global(&rt::actor_member_global(base, ordinal))
            }
            Whom::Unknown => None,
        }
    }

    /// The value of a runtime-state function, or `None` when this lowering
    /// does not take the call.
    pub(crate) fn runtime_value(&mut self, p: &mut Proc, call: &Call, name: &str) -> Option<Ty> {
        let compiled = |g: &mut Self| g.count(Outcome::Compiled, "");
        match name {
            "GetQuestCompleted" => {
                match form_at(call, 0)
                    .cloned()
                    .and_then(|q| self.global(&SimId::quest_state(&q, quest_sub::FLAGS)))
                {
                    Some(g) => {
                        self.test_bits(p, g, quest_flags::COMPLETED);
                        compiled(self);
                    }
                    None => p.push_i(0),
                }
            }
            "GetReputation" | "GetReputationPct" | "GetReputationThreshold" => {
                self.reputation_read(p, call, name);
            }
            "HasPerk" => match form_at(call, 0).cloned() {
                Some(perk)
                    if self.on_player(&call.on) || call.on.is_none() && self.actor.is_none() =>
                {
                    match self.ctx.numbers.global(&rt::perk_global(&perk)) {
                        Some(g) => {
                            self.get_global(p, g);
                            p.push_i(0);
                            p.binary("gt");
                            compiled(self);
                        }
                        None => {
                            self.fallback("HasPerk of a form that is no perk; read as 0");
                            p.push_i(0);
                        }
                    }
                }
                _ => {
                    self.fallback(
                        "HasPerk of an actor other than the player: Fallout 2 keeps no perks \
                         for critters; read as 0",
                    );
                    p.push_i(0);
                }
            },
            "GetInFaction" | "GetFactionRank" => {
                let faction = form_at(call, 0)?.clone();
                let whom = self.whom(&call.on);
                let g = self.member_global(&whom, &faction);
                match (g, name) {
                    (Some(g), "GetInFaction") => {
                        self.get_global(p, g);
                        p.push_i(0);
                        p.binary("gt");
                        compiled(self);
                    }
                    (Some(g), _) => {
                        self.get_global(p, g);
                        p.push_i(1);
                        p.binary("sub");
                        compiled(self);
                    }
                    (None, "GetInFaction") => {
                        // Another actor than the running one, whose
                        // membership no script changes: its record's.
                        let other = match (&whom, &call.on) {
                            (Whom::Base(base), Some(RefExpr::Placed(_))) => {
                                self.ctx.module.actors.get(base)
                            }
                            _ => None,
                        };
                        let member =
                            other.map(|a| a.factions.iter().any(|(f, _)| *f == faction))?;
                        p.push_i(i32::from(member));
                        self.count(
                            Outcome::Folded,
                            "GetInFaction of a membership no script changes: the record's",
                        );
                    }
                    (None, _) => {
                        // No script changes it: the record's rank, or -1.
                        let rank = match &whom {
                            Whom::Base(base) => self.ctx.module.actors.get(base).map(|a| {
                                a.factions
                                    .iter()
                                    .find(|(f, _)| *f == faction)
                                    .map_or(-1, |(_, r)| i32::from(*r))
                            }),
                            Whom::Player => Some(-1),
                            Whom::Unknown => None,
                        };
                        match rank {
                            Some(rank) => {
                                p.push_i(rank);
                                self.count(
                                    Outcome::Folded,
                                    "GetFactionRank of a membership no script changes: the record's",
                                );
                            }
                            None => {
                                self.fallback(
                                    "GetFactionRank of an actor known only at run time; read as -1",
                                );
                                p.push_i(-1);
                            }
                        }
                    }
                }
            }
            "GetLevel" => {
                if self.on_player(&call.on) {
                    p.push_i(1);
                    p.host(hw::GET_PC_STAT);
                    compiled(self);
                } else {
                    self.fallback(
                        "GetLevel of a critter: Fallout 2 critters have no level; read as 1",
                    );
                    p.push_i(1);
                }
            }
            "GetOpenState" => {
                // 1 open, 3 closed (the source's 2 and 4 are the moving
                // states, which a Fallout 2 door does not report); 0 for
                // no object.
                let t = p.temp();
                self.subject(p, &call.on);
                p.store_local(t);
                self.nonzero_or(p, t, |_, p| {
                    p.push_i(3);
                    p.fetch_local(t);
                    p.host(words::OBJ_IS_OPEN);
                    p.push_i(2);
                    p.binary("mul");
                    p.binary("sub");
                });
                compiled(self);
            }
            "GetInCellParam" => {
                let trimmed = Call {
                    func: call.func.clone(),
                    on: call.on.clone(),
                    args: call.args.iter().take(1).cloned().collect(),
                };
                self.in_place(p, &trimmed, PlaceKind::Cell);
            }
            "GetMapMarkerVisible" => {
                let marker = match &call.on {
                    Some(RefExpr::Placed(m)) => Some(m.clone()),
                    _ => None,
                };
                match marker.and_then(|m| self.ctx.numbers.global(&rt::marker_global(&m))) {
                    Some(g) => {
                        self.get_global(p, g);
                        compiled(self);
                    }
                    None => {
                        self.fallback("GetMapMarkerVisible of no map marker; read as 0");
                        p.push_i(0);
                    }
                }
            }
            "GetEquipped" => self.get_equipped(p, call),
            "GetActorValue" | "GetBaseActorValue" | "GetPermanentActorValue"
                if matches!(call.args.first(), Some(Expr::Int(0))) =>
            {
                let Whom::Base(base) = self.whom(&call.on) else {
                    return None;
                };
                let g = self.ctx.numbers.global(&rt::aggression_global(&base))?;
                self.get_global(p, g);
                compiled(self);
            }
            "PlaceAtMe" | "PlaceLeveledActorAtMe" => {
                self.spawn(p, call, name);
                self.fallback(&format!(
                    "{name} as a value: spawned, but the new reference is not kept (a ref \
                     variable holds placed references only); read as 0"
                ));
                p.push_i(0);
            }
            _ => return None,
        }
        Some(Ty::Int)
    }

    /// A runtime-state statement; `false` when this lowering does not take
    /// the call.
    pub(crate) fn runtime_stmt(&mut self, p: &mut Proc, call: &Call, name: &str) -> bool {
        let compiled = |g: &mut Self| g.count(Outcome::Compiled, "");
        match name {
            "CompleteQuest" | "CompleteAllObjectives" => {
                let Some(q) = form_at(call, 0).cloned() else {
                    self.fallback(&format!("{name} of no quest; dropped"));
                    return true;
                };
                if name == "CompleteQuest"
                    && let Some(flags) = self.global(&SimId::quest_state(&q, quest_sub::FLAGS))
                {
                    self.set_bits(p, flags, quest_flags::COMPLETED);
                    self.clear_bits(p, flags, quest_flags::RUNNING);
                }
                let objectives: Vec<SimId> = self
                    .ctx
                    .module
                    .quests
                    .get(&SimId::of(SimKind::Quest, &q))
                    .map(|quest| quest.objectives.iter().map(|o| o.id.clone()).collect())
                    .unwrap_or_default();
                for objective in objectives {
                    if let Some(g) = self.ctx.numbers.global(&objective) {
                        // A displayed objective becomes completed.
                        let keep = p.label();
                        p.branch_false(&keep, |p| {
                            p.push_i(g as i32);
                            p.host(hw::GLOBAL_VAR);
                            p.push_i(1);
                            p.binary("eq");
                        });
                        self.set_global(p, g, 2);
                        p.place(&keep);
                    }
                }
                self.count_in(Section::Quests, Outcome::Compiled, "");
                compiled(self);
            }
            "AddReputation"
            | "AddReputationExact"
            | "RemoveReputation"
            | "RemoveReputationExact"
            | "SetReputation" => self.reputation_write(p, call, name),
            "AddPerk" | "RemovePerk" => {
                let Some(perk) = form_at(call, 0).cloned() else {
                    self.fallback(&format!("{name} of no perk; dropped"));
                    return true;
                };
                if !(self.on_player(&call.on) || call.on.is_none() && self.actor.is_none()) {
                    self.fallback(&format!(
                        "{name} on an actor other than the player: Fallout 2 keeps no perks for \
                         critters; dropped"
                    ));
                    return true;
                }
                match self.ctx.numbers.global(&rt::perk_global(&perk)) {
                    Some(g) if name == "AddPerk" => {
                        self.set_global_with(p, g, |gw, p| {
                            gw.get_global(p, g);
                            p.push_i(1);
                            p.binary("add");
                        });
                        compiled(self);
                    }
                    Some(g) => {
                        self.set_global(p, g, 0);
                        compiled(self);
                    }
                    None => self.fallback(&format!("{name} of a form that is no perk; dropped")),
                }
            }
            "AddToFaction" | "SetFactionRank" | "RemoveFromFaction" => {
                self.membership_write(p, call, name);
            }
            "SetEnemy" | "SetAlly" => {
                let (a, b) = (form_at(call, 0).cloned(), form_at(call, 1).cloned());
                let player = self.ctx.module.runtime.player_faction.clone();
                let other = match (a, b, player) {
                    (Some(a), Some(b), Some(pl)) if a == pl && b != pl => Some(b),
                    (Some(a), Some(b), Some(pl)) if b == pl && a != pl => Some(a),
                    _ => None,
                };
                match other.and_then(|f| self.ctx.numbers.global(&rt::hostility_global(&f))) {
                    Some(g) => {
                        let value = if name == "SetEnemy" {
                            hostility::ENEMY
                        } else {
                            hostility::ALLY
                        };
                        self.set_global(p, g, value);
                        self.count_in(Section::Packages, Outcome::Compiled, "");
                        compiled(self);
                    }
                    None => self.fallback(&format!(
                        "{name} between two factions neither of which is the player's: Fallout \
                         2's AI keeps no faction relations; dropped"
                    )),
                }
            }
            "ShowBarterMenu" => {
                if self.scope.dialogue {
                    return false;
                }
                let whom = self.whom(&call.on);
                let g = match &whom {
                    Whom::Base(base) => self.ctx.numbers.global(&rt::barter_global(base)),
                    _ => None,
                };
                match g {
                    Some(g) => {
                        // The merchant's next talk opens the barter screen
                        // (`talk_p_proc`), as Fallout 2 barters only from a
                        // dialogue.
                        self.set_global(p, g, 1);
                        self.count(
                            Outcome::Compiled,
                            "ShowBarterMenu outside dialogue: opened at the merchant's next talk",
                        );
                    }
                    None => self.fallback(
                        "ShowBarterMenu outside dialogue on no actor of the module; dropped",
                    ),
                }
            }
            "ShowMap" => {
                let Some(marker) = form_at(call, 0).cloned() else {
                    self.fallback("ShowMap of no marker; dropped");
                    return true;
                };
                let travel = int_at(call, 1).unwrap_or(0) != 0;
                let value = if travel { 2 } else { 1 };
                match self.ctx.numbers.global(&rt::marker_global(&marker)) {
                    Some(g) => {
                        let skip = p.label();
                        p.branch_false(&skip, |p| {
                            p.push_i(g as i32);
                            p.host(hw::GLOBAL_VAR);
                            p.push_i(value);
                            p.binary("lt");
                        });
                        self.set_global(p, g, value);
                        p.place(&skip);
                        if let Some(&area) = self.ctx.facts.marker_areas.get(&marker) {
                            p.push_i(0);
                            p.push_i(area as i32);
                            p.push_i(1);
                            p.host(words::MARK_AREA_KNOWN);
                        }
                        compiled(self);
                    }
                    None => self.fallback("ShowMap of a reference that is no map marker; dropped"),
                }
            }
            "PlaceAtMe" | "PlaceLeveledActorAtMe" => self.spawn(p, call, name),
            "SetActorValue" | "ModActorValue" | "RestoreActorValue" => {
                return self.stat_write(p, call, name);
            }
            _ => return false,
        }
        true
    }

    /// The fame (`axis` 1) or infamy (0) global of a reputation.
    fn reputation_globals(&mut self, rep: &FormKey) -> Option<(u32, u32, f32)> {
        let value = *self.ctx.module.runtime.reputations.get(rep)?;
        let fame = self.ctx.numbers.global(&rt::reputation_global(rep, true))?;
        let infamy = self
            .ctx
            .numbers
            .global(&rt::reputation_global(rep, false))?;
        Some((fame, infamy, value))
    }

    /// Pushes the fame or infamy points of axis `axis` (an expression):
    /// 1 fame, anything else infamy.
    fn push_axis(&mut self, p: &mut Proc, axis: &Expr, fame: u32, infamy: u32) {
        match axis {
            Expr::Int(1) => self.get_global(p, fame),
            Expr::Int(_) => self.get_global(p, infamy),
            other => {
                let t = p.temp();
                let a = p.temp();
                self.expr_int(p, other);
                p.store_local(a);
                self.get_global(p, infamy);
                p.store_local(t);
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.fetch_local(a);
                    p.push_i(1);
                    p.binary("eq");
                });
                self.get_global(p, fame);
                p.store_local(t);
                p.place(&skip);
                p.fetch_local(t);
            }
        }
    }

    /// Pushes the level 0 to 3 of the points global `g` on scale `value`.
    fn push_level(&mut self, p: &mut Proc, g: u32, value: f32) {
        for (i, t) in THRESHOLDS.iter().enumerate() {
            let at = (value * t).max(1.0).ceil() as i32;
            self.get_global(p, g);
            p.push_i(at);
            p.binary("ge");
            if i > 0 {
                p.binary("add");
            }
        }
    }

    fn reputation_read(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let found = form_at(call, 0)
            .cloned()
            .and_then(|rep| self.reputation_globals(&rep));
        let Some((fame, infamy, value)) = found else {
            self.fallback(&format!(
                "{name} of a form that is no reputation; read as 0"
            ));
            p.push_i(0);
            return;
        };
        let axis = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
        match name {
            "GetReputation" => self.push_axis(p, &axis, fame, infamy),
            "GetReputationPct" => {
                self.push_axis(p, &axis, fame, infamy);
                p.push_i(100);
                p.binary("mul");
                p.push_i((value.round() as i32).max(1));
                p.binary("div");
            }
            _ => {
                let Expr::Int(kind) = axis else {
                    self.fallback(
                        "GetReputationThreshold of a kind that is not a literal; read as 1",
                    );
                    p.push_i(1);
                    return;
                };
                let f = p.temp();
                let i = p.temp();
                self.push_level(p, fame, value);
                p.store_local(f);
                self.push_level(p, infamy, value);
                p.store_local(i);
                // threshold(kind, f, i), contracts 11.11: lead = max(0, x - y).
                let (x, y) = match kind {
                    1 => (f, i),
                    2 => (i, f),
                    _ => (f, i),
                };
                let out = p.temp();
                if kind == 1 || kind == 2 {
                    p.push_i(1);
                    p.fetch_local(x);
                    p.binary("add");
                    p.store_local(out);
                    let skip = p.label();
                    p.branch_false(&skip, |p| {
                        p.fetch_local(x);
                        p.fetch_local(y);
                        p.binary("gt");
                    });
                    p.fetch_local(out);
                    p.fetch_local(x);
                    p.binary("add");
                    p.fetch_local(y);
                    p.binary("sub");
                    p.store_local(out);
                    p.place(&skip);
                } else {
                    // 1 + 2 min(f, i)
                    p.fetch_local(f);
                    p.store_local(out);
                    let skip = p.label();
                    p.branch_false(&skip, |p| {
                        p.fetch_local(i);
                        p.fetch_local(f);
                        p.binary("lt");
                    });
                    p.fetch_local(i);
                    p.store_local(out);
                    p.place(&skip);
                    p.fetch_local(out);
                    p.push_i(2);
                    p.binary("mul");
                    p.push_i(1);
                    p.binary("add");
                    p.store_local(out);
                }
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.fetch_local(out);
                    p.push_i(6);
                    p.binary("gt");
                });
                p.push_i(6);
                p.store_local(out);
                p.place(&skip);
                p.fetch_local(out);
            }
        }
        self.count(Outcome::Compiled, "");
    }

    fn reputation_write(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let found = form_at(call, 0)
            .cloned()
            .and_then(|rep| self.reputation_globals(&rep));
        let Some((fame, infamy, _)) = found else {
            self.fallback(&format!("{name} of a form that is no reputation; dropped"));
            return;
        };
        let axis = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
        let amount = call.args.get(2).cloned().unwrap_or(Expr::Int(1));
        // The points: a bump's for amount 1 to 5 of the inexact forms.
        let amount = match (name, &amount) {
            ("AddReputation" | "RemoveReputation", Expr::Int(n)) if (1..=5).contains(n) => {
                Expr::Int(BUMPS[*n as usize - 1])
            }
            ("AddReputation" | "RemoveReputation", Expr::Float(v))
                if (1.0..=5.0).contains(v) && v.fract() == 0.0 =>
            {
                Expr::Int(BUMPS[*v as usize - 1])
            }
            _ => amount,
        };
        let points = p.temp();
        self.expr_int(p, &amount);
        p.store_local(points);
        let write = |g: &mut Self, p: &mut Proc, index: u32| {
            g.set_global_with(p, index, |gw, p| match name {
                "SetReputation" => p.fetch_local(points),
                n if n.starts_with("Add") => {
                    gw.get_global(p, index);
                    p.fetch_local(points);
                    p.binary("add");
                }
                _ => {
                    gw.get_global(p, index);
                    p.fetch_local(points);
                    p.binary("sub");
                }
            });
            // Never below 0.
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.push_i(index as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(0);
                p.binary("lt");
            });
            g.set_global(p, index, 0);
            p.place(&skip);
        };
        match axis {
            Expr::Int(1) => write(self, p, fame),
            Expr::Int(_) => write(self, p, infamy),
            other => {
                let end = p.label();
                let a = p.temp();
                self.expr_int(p, &other);
                p.store_local(a);
                let not_fame = p.label();
                p.branch_false(&not_fame, |p| {
                    p.fetch_local(a);
                    p.push_i(1);
                    p.binary("eq");
                });
                write(self, p, fame);
                p.jump(&end);
                p.place(&not_fame);
                write(self, p, infamy);
                p.place(&end);
            }
        }
        self.count(Outcome::Compiled, "");
    }

    fn membership_write(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let Some(faction) = form_at(call, 0).cloned() else {
            self.fallback(&format!("{name} of no faction; dropped"));
            return;
        };
        let whom = self.whom(&call.on);
        let Some(g) = self.member_global(&whom, &faction) else {
            self.fallback(&format!(
                "{name} on an actor known only at run time, or of a form that is no faction; \
                 dropped"
            ));
            return;
        };
        if name == "RemoveFromFaction" {
            self.set_global(p, g, 0);
        } else {
            let rank = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
            self.set_global_with(p, g, |gw, p| {
                gw.expr_int(p, &rank);
                p.push_i(1);
                p.binary("add");
            });
            // A critter joining a faction with a team takes its team
            // (spec 7.5; the player's team stays 0).
            if matches!(whom, Whom::Base(_))
                && let Some(team) = team_number_of(self.ctx.module, &faction)
            {
                self.with_object(p, &call.on, |_, p, t| {
                    p.fetch_local(t);
                    p.push_i(1);
                    p.push_i(6);
                    p.push_i(team);
                    p.host_stmt(hw::CRITTER_ADD_TRAIT);
                });
            }
        }
        self.count_in(Section::Packages, Outcome::Compiled, "");
        self.count(Outcome::Compiled, "");
    }

    /// `GetEquipped item`: whether the worn armour or a hand holds the item
    /// (`critter_inven_obj` 0, 1, 2 and `obj_pid`), or a member of a form
    /// list, or an item of a leveled list's level-1 resolution.
    fn get_equipped(&mut self, p: &mut Proc, call: &Call) {
        let Some(form) = form_at(call, 0).cloned() else {
            self.fallback("GetEquipped of no item; read as 0");
            p.push_i(0);
            return;
        };
        let mut items: Vec<FormKey> = Vec::new();
        let mut list = false;
        if let Some(members) = self.list_items(&form) {
            items = members;
            list = true;
        } else if let Some(resolved) = self.ctx.module.leveled.get(&form) {
            items = resolved.iter().map(|(i, _)| i.clone()).collect();
            list = true;
        } else {
            items.push(form.clone());
        }
        let mut pids: Vec<u32> = items
            .iter()
            .filter_map(|i| self.ctx.numbers.pids.get(i).copied())
            .collect();
        pids.sort_unstable();
        pids.dedup();
        if pids.is_empty() {
            self.fallback("GetEquipped of an item with no PID; read as 0");
            p.push_i(0);
            return;
        }
        let who = p.temp();
        let found = p.temp();
        self.subject(p, &call.on);
        p.store_local(who);
        let end = p.label();
        p.branch_false(&end, |p| p.fetch_local(who));
        for slot in 0..3 {
            let item = p.temp();
            p.fetch_local(who);
            p.push_i(slot);
            p.host(words::CRITTER_INVEN_OBJ);
            p.store_local(item);
            let next = p.label();
            p.branch_false(&next, |p| p.fetch_local(item));
            for &pid in &pids {
                let miss = p.label();
                p.branch_false(&miss, |p| {
                    p.fetch_local(item);
                    p.host(hw::OBJ_PID);
                    p.push_i(pid as i32);
                    p.binary("eq");
                });
                p.push_i(1);
                p.store_local(found);
                p.place(&miss);
            }
            p.place(&next);
        }
        p.place(&end);
        p.fetch_local(found);
        if list {
            self.count(Outcome::Compiled, "GetEquipped of a list: any member");
        } else {
            self.count(Outcome::Compiled, "");
        }
    }

    /// The members of a form list a `GetEquipped` names (flattened).
    fn list_items(&self, list: &FormKey) -> Option<Vec<FormKey>> {
        self.ctx.module.runtime.lists.get(list).cloned()
    }

    /// `PlaceAtMe` / `PlaceLeveledActorAtMe`: `create_object_sid` of each
    /// resolved prototype at the caller's tile and elevation, with the
    /// actor's program attached where the layer has one.
    fn spawn(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let Some(form) = form_at(call, 0).cloned() else {
            self.fallback(&format!("{name} of no form; dropped"));
            return;
        };
        let bases: Vec<(FormKey, i32)> = if let Some(r) = self.ctx.module.runtime.spawns.get(&form)
        {
            r.clone()
        } else if let Some(r) = self.ctx.module.leveled.get(&form) {
            r.clone()
        } else {
            vec![(form.clone(), 1)]
        };
        let count = match name {
            "PlaceAtMe" => int_at(call, 1).unwrap_or(1),
            _ => 1,
        }
        .clamp(1, MAX_SPAWN);
        let mut units: Vec<(u32, i32, i32)> = Vec::new();
        for (base, times) in &bases {
            // The list form itself, when the layer placed it with a PID.
            let pid = self
                .ctx
                .numbers
                .pids
                .get(base)
                .or_else(|| self.ctx.numbers.pids.get(&form))
                .copied();
            let Some(pid) = pid else {
                continue;
            };
            let sid = self
                .ctx
                .numbers
                .program(&ProgramKey::Critter(base.clone()))
                .map_or(-1, |n| n.row as i32);
            units.push((pid, sid, (times * count).clamp(1, MAX_SPAWN)));
        }
        if units.is_empty() {
            if bases.is_empty() {
                self.count(
                    Outcome::Folded,
                    &format!("{name} of a leveled list that gives nothing at level 1"),
                );
            } else {
                self.fallback(&format!(
                    "{name} of a form with no PID in the layer; dropped"
                ));
            }
            return;
        }
        self.with_object(p, &call.on, |_, p, t| {
            for &(pid, sid, n) in &units {
                for _ in 0..n {
                    p.push_i(pid as i32);
                    p.fetch_local(t);
                    p.host(hw::TILE_NUM);
                    p.fetch_local(t);
                    p.host(hw::ELEVATION);
                    p.push_i(sid);
                    p.host_stmt(hw::CREATE_OBJECT_SID);
                }
            }
        });
        self.count(Outcome::Compiled, "");
    }

    /// `SetActorValue`, `ModActorValue`, `RestoreActorValue` of a SPECIAL
    /// stat or a skill (`set_critter_stat`, `critter_mod_skill`, which
    /// change the player only). `false` for Health and the state values,
    /// which keep their lowering.
    fn stat_write(&mut self, p: &mut Proc, call: &Call, name: &str) -> bool {
        let av = match call.args.first() {
            Some(Expr::Int(v)) => ActorValue(*v as u32),
            _ => return false,
        };
        if av.0 == 16 || av.is_state() {
            return false;
        }
        if name == "RestoreActorValue" && (25..=31).contains(&av.0) {
            self.count(
                Outcome::Folded,
                "RestoreActorValue of a body-part condition: conditions read 100 (spec 4.7), so \
                 restoring one changes nothing",
            );
            return true;
        }
        if av.0 == 0 {
            return self.aggression_write(p, call, name);
        }
        let Some(stat) = av.stat() else {
            return false;
        };
        let amount = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
        if name == "RestoreActorValue" {
            self.count(
                Outcome::Folded,
                "RestoreActorValue of a stat or skill: Fallout 2 keeps no damage to restore",
            );
            return true;
        }
        if !self.on_player(&call.on) {
            self.fallback(&format!(
                "{name} of a stat or skill of a critter: Fallout 2 changes the player's only; \
                 dropped"
            ));
            return true;
        }
        let delta = p.temp();
        self.expr_int(p, &amount);
        if name == "SetActorValue" {
            self.player_stat(p, stat);
            p.binary("sub");
        }
        p.store_local(delta);
        match stat {
            Stat::Special(n) => {
                p.host(hw::DUDE_OBJ);
                p.push_i(i32::from(n));
                p.fetch_local(delta);
                p.host_stmt(words::SET_CRITTER_STAT);
            }
            Stat::Skill(skill) => {
                // Skill points can only be given (a negative grant would
                // take unspent points without lowering the skill).
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.fetch_local(delta);
                    p.push_i(0);
                    p.binary("gt");
                });
                p.host(hw::DUDE_OBJ);
                p.push_i(skill as i32);
                p.fetch_local(delta);
                p.host_stmt(words::CRITTER_MOD_SKILL);
                p.place(&skip);
            }
        }
        self.count(Outcome::Compiled, "");
        true
    }

    /// `SetActorValue` / `ModActorValue Aggression` of an actor whose
    /// aggression a script sets: its aggression global, which the critter
    /// program's hostility reads ([`Gen::faction_hostile_tick`]).
    fn aggression_write(&mut self, p: &mut Proc, call: &Call, name: &str) -> bool {
        let Whom::Base(base) = self.whom(&call.on) else {
            return false;
        };
        let Some(g) = self.ctx.numbers.global(&rt::aggression_global(&base)) else {
            return false;
        };
        if name == "RestoreActorValue" {
            self.count(
                Outcome::Folded,
                "RestoreActorValue Aggression: no damage to restore",
            );
            return true;
        }
        let amount = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
        let set = name == "SetActorValue";
        self.set_global_with(p, g, |gw, p| {
            if !set {
                gw.get_global(p, g);
            }
            gw.expr_int(p, &amount);
            if !set {
                p.binary("add");
            }
        });
        self.count_in(Section::Packages, Outcome::Compiled, "");
        self.count(Outcome::Compiled, "");
        true
    }

    /// The faction hostility globals of the running actor: one per faction
    /// of its record that a `SetEnemy` or `SetAlly` with the player's
    /// faction names.
    pub(crate) fn hostility_globals(&self) -> Vec<u32> {
        let Some(actor) = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
        else {
            return Vec::new();
        };
        let mut out: Vec<u32> = actor
            .factions
            .iter()
            .filter_map(|(f, _)| self.ctx.numbers.global(&rt::hostility_global(f)))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether a script can make the running actor hostile at run time.
    pub(crate) fn faction_hostility_live(&self) -> bool {
        !self.hostility_globals().is_empty() || self.own_aggression().is_some()
    }

    /// The hostile tick of a critter program, under its factions'
    /// hostility: an actor hostile by its records attacks unless one of its
    /// factions was made the player's ally; any other attacks once one of
    /// them was made the player's enemy.
    ///
    /// The aggression a script sets counts the same way: an actor hostile
    /// by its records stops at aggression 0, any other starts at 2 (the
    /// source's "very aggressive", which attacks anyone it sees).
    pub(crate) fn faction_hostile_tick(&mut self, p: &mut Proc) {
        let globals = self.hostility_globals();
        let aggression = self.own_aggression();
        if globals.is_empty() && aggression.is_none() {
            self.hostile_tick(p);
            return;
        }
        let by_records = self.hostile();
        let (watch, want) = if by_records {
            (hostility::ALLY, false)
        } else {
            (hostility::ENEMY, true)
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            let mut terms = 0;
            for g in &globals {
                p.push_i(*g as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(watch);
                p.binary("eq");
                if terms > 0 {
                    p.binary("bor");
                }
                terms += 1;
            }
            if let Some(g) = aggression {
                p.push_i(g as i32);
                p.host(hw::GLOBAL_VAR);
                if by_records {
                    p.push_i(0);
                    p.binary("eq");
                } else {
                    p.push_i(2);
                    p.binary("ge");
                }
                if terms > 0 {
                    p.binary("bor");
                }
            }
            if !want {
                p.unary("not");
            }
        });
        self.hostile_tick(p);
        p.place(&skip);
    }

    /// A deferred barter: when the running actor's barter flag is set, it
    /// is cleared and the barter screen opens (in its talk procedure,
    /// after the dialogue started).
    pub(crate) fn deferred_barter(&mut self, p: &mut Proc) {
        let Some(g) = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.numbers.global(&rt::barter_global(b)))
        else {
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(g as i32);
            p.host(hw::GLOBAL_VAR);
        });
        self.set_global(p, g, 0);
        p.push_i(0);
        p.host(hw::GDIALOG_BARTER);
        p.place(&skip);
    }
}

/// The team number of a faction (spec 7.5): `TEAM_BASE` plus its rank in
/// `Module::teams`; `None` when it has no team.
fn team_number_of(module: &crate::ir::Module, faction: &FormKey) -> Option<i32> {
    let index = module.teams.iter().position(|t| t == faction)?;
    Some(crate::packages::TEAM_BASE + i32::try_from(index).ok()?)
}
