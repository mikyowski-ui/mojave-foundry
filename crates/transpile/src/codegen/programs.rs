//! One program per [`ProgramKey`] (spec 5.5, 5.6, 5.8, 8.3, 9, 10.1):
//! which procedures it has and what each runs. A critter another
//! program's code activates (`X.Activate`, `use_obj`) runs its `OnActivate`
//! blocks in `use_p_proc`, with that program's object as the action
//! reference; a critter whose code calls `SetUnconscious` skips its
//! packages, its attack on sight and its talk while inactive; its
//! `SayToDone` blocks run at its next turn after a line `Say` floated.

use std::collections::BTreeMap;

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::diag::{Category, Diag};
use crate::ir::{Block, Event, FormKey, PlacedKind, SimId, SimKind};
use crate::lowered::Outcome;
use crate::numbering::{ProgramKey, RefSlot};

fn event_name(event: &Event) -> String {
    serde_json::to_value(event)
        .ok()
        .and_then(|v| match v {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Object(map) => map.keys().next().cloned(),
            _ => None,
        })
        .unwrap_or_else(|| format!("{event:?}"))
}

/// A trigger volume's facts its program reads (spec 5.7).
struct TriggerVolume {
    reference: FormKey,
    map: String,
    hex: i32,
    elevation: i32,
    radius: i32,
    first_flag: u32,
    /// The local holding the game time of the last pass, when an
    /// `OnTrigger` block counts time.
    last_pass: Option<u32>,
}

impl Gen<'_, '_> {
    fn script_blocks(&self, script: Option<&SimId>) -> Vec<Block> {
        script
            .and_then(|s| self.ctx.module.scripts.get(s))
            .map(|s| s.blocks.clone())
            .unwrap_or_default()
    }

    fn blocks_of(blocks: &[Block], f: impl Fn(&Event) -> bool) -> Vec<Vec<crate::ir::Stmt>> {
        blocks
            .iter()
            .filter(|b| f(&b.event))
            .map(|b| b.body.clone())
            .collect()
    }

    fn run_blocks(&mut self, p: &mut Proc, bodies: &[Vec<crate::ir::Stmt>]) {
        let saved = self.scope.section;
        self.scope.section = Some(Section::Scripts);
        for body in bodies {
            self.block(p, body);
            self.count_in(Section::Scripts, Outcome::Compiled, "block");
        }
        self.scope.section = saved;
    }

    /// Runs `OnHitWith [weapon]` blocks: unconditionally when no weapon is
    /// named, else gated on the attacker/user (`source_obj`, or `dude_obj`
    /// when `source_obj == 0`) carrying the weapon's PID.
    fn run_hit_with_blocks(&mut self, p: &mut Proc, blocks: &[Block]) {
        for block in blocks {
            let Event::OnHitWith { weapon } = &block.event else {
                continue;
            };
            match weapon {
                None => self.run_blocks(p, std::slice::from_ref(&block.body)),
                Some(form) => {
                    let Some(&pid) = self.ctx.numbers.pids.get(form) else {
                        self.count_in(
                            Section::Scripts,
                            Outcome::Fallback,
                            "OnHitWith weapon has no PID in the slice; skipped",
                        );
                        continue;
                    };
                    let actor = p.temp();
                    p.host(hw::SOURCE_OBJ);
                    p.store_local(actor);
                    let skip_dude = p.label();
                    p.branch_false(&skip_dude, |p| {
                        p.fetch_local(actor);
                        p.push_i(0);
                        p.binary("eq");
                    });
                    p.host(hw::DUDE_OBJ);
                    p.store_local(actor);
                    p.place(&skip_dude);
                    let skip = p.label();
                    p.branch_false(&skip, |p| {
                        p.fetch_local(actor);
                        p.push_i(pid as i32);
                        p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
                        p.push_i(0);
                        p.binary("gt");
                    });
                    self.run_blocks(p, std::slice::from_ref(&block.body));
                    p.place(&skip);
                }
            }
        }
    }

    /// Counts the blocks no procedure of the program runs.
    fn drop_blocks(&mut self, blocks: &[Block], handled: impl Fn(&Event) -> bool, why: &str) {
        for block in blocks {
            if !handled(&block.event) {
                let reason = format!("block {}: {why}", event_name(&block.event));
                self.count_in(Section::Scripts, Outcome::Dropped, &reason);
            }
        }
    }

    /// The slots of this actor's placements.
    fn own_slots(&self) -> Vec<(FormKey, RefSlot)> {
        self.ctx
            .numbers
            .slots
            .iter()
            .filter(|(_, s)| {
                s.placed
                    .as_ref()
                    .is_some_and(|o| self.program_owns(o) && o.kind == PlacedKind::Critter)
            })
            .map(|(f, s)| (f.clone(), s.clone()))
            .collect()
    }

    /// `L_SLOT` from the placed hex, on the first run (spec 5.8).
    fn find_slot(&mut self, p: &mut Proc) {
        let done = p.label();
        for (_, slot) in self.own_slots() {
            let Some(placed) = &slot.placed else {
                continue;
            };
            let next = p.label();
            let (map, hex, elevation) = (placed.map_number, placed.hex, placed.elevation);
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            p.branch_false(&next, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::TILE_NUM);
                p.push_i(hex as i32);
                p.binary("eq");
            });
            p.branch_false(&next, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::ELEVATION);
                p.push_i(i32::from(elevation));
                p.binary("eq");
            });
            self.set_local(p, locals::SLOT, slot.k as i32);
            p.jump(&done);
            p.place(&next);
        }
        p.place(&done);
    }

    /// `r<k> = self_obj` for this instance's slot (spec 5.8, mobile).
    fn store_self(&mut self, p: &mut Proc) {
        for (form, slot) in self.own_slots() {
            let Some(placed) = &slot.placed else {
                continue;
            };
            let name = slot.name();
            self.asm.name(&name);
            let next = p.label();
            let map = placed.map_number;
            let copies: Vec<u32> = self
                .copy_places(&form)
                .into_iter()
                .map(|(m, _, _)| m)
                .filter(|m| *m != map)
                .collect();
            // On a map holding a presence copy of it (a copied actor has
            // one placement: the copy is its only instance there).
            let here = p.label();
            for m in &copies {
                let other = p.label();
                p.branch_false(&other, |p| {
                    p.host(hw::CUR_MAP_INDEX);
                    p.push_i(*m as i32);
                    p.binary("eq");
                });
                p.jump(&here);
                p.place(&other);
            }
            p.branch_false(&next, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(slot.k as i32);
                p.binary("eq");
            });
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            p.place(&here);
            p.host(hw::SELF_OBJ);
            p.push_n(&name);
            p.core("store_external", 2, 0);
            p.place(&next);
        }
    }

    /// The shared procedures the program's statements asked for
    /// (`pending_procs`): the group appliers `grp_<n>` and the typed-item
    /// movers `rti_<code>` (`RemoveAllTypedItems`).
    fn pending_group_procs(&mut self) {
        let mut done = std::collections::BTreeSet::new();
        loop {
            let todo: Vec<String> = self
                .pending_procs
                .iter()
                .filter(|n| !done.contains(*n))
                .cloned()
                .collect();
            if todo.is_empty() {
                break;
            }
            for name in todo {
                done.insert(name.clone());
                if let Some(code) = name
                    .strip_prefix("rti_")
                    .and_then(|c| c.parse::<i32>().ok())
                {
                    let mut p = Proc::new(&name);
                    self.typed_items_body(&mut p, code);
                    self.asm.add(p);
                    continue;
                }
                let index: usize = name
                    .strip_prefix("grp_")
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(1);
                let Some(group) = self.ctx.module.groups.keys().nth(index - 1).cloned() else {
                    continue;
                };
                let mut p = Proc::new(&name);
                self.apply_group(&mut p, &group, None);
                self.asm.add(p);
            }
        }
    }

    fn init_guard(&mut self, p: &mut Proc, body: impl FnOnce(&mut Self, &mut Proc)) {
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(locals::INIT as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
        self.set_local(p, locals::INIT, 1);
        body(self, p);
        p.place(&skip);
    }

    /// An actor base's program (spec 4, 5.5, 5.6, 7).
    pub fn critter_program(&mut self, base: &FormKey) {
        self.actor = Some(base.clone());
        self.scope.has_self = true;
        let actor = self.ctx.module.actors.get(base).cloned();
        let script = actor.as_ref().and_then(|a| a.script.clone());
        self.scope.owner = actor
            .as_ref()
            .and_then(|a| a.editor_id.clone())
            .unwrap_or_else(|| base.to_string());
        self.local_count = locals::CRITTER;
        if let Some(script) = &script {
            self.local_count = self.declare_script_locals(script, locals::CRITTER);
        }
        // Scripted conversations (`super::conversation`).
        self.declare_conversation_locals();
        let plan = self.plan_dialogue(base);
        self.dialogue = (!plan.is_empty()).then(|| plan.clone());
        let blocks = self.script_blocks(script.as_ref());

        // start
        let mut p = Proc::new("start");
        self.init_guard(&mut p, |g, p| {
            g.find_slot(p);
            g.set_local_with(p, locals::ANCHOR, |_, p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::TILE_NUM);
            });
            g.set_local_with(p, locals::LAST_GM, |_, p| p.host(hw::GAME_TIME));
            g.set_local(p, locals::EVP, 1);
            // The faction team (spec 7.5), once per critter, before its
            // first turn: a later change (the party, a faction switch) is
            // kept.
            g.set_team(p);
        });
        self.store_self(&mut p);
        self.apply_self_groups(&mut p);
        self.asm.add(p);

        // The package bus consumer and the presence move
        // (`crate::package_bus`).
        let bus = self.bus_procedure();
        let presence = self.own_presence().is_some();
        // An actor with presence copies judges where it belongs at map
        // entry by its own selection (spec 7.6).
        self.pick_procedure();

        // map_enter_p_proc
        // A critter whose visibility its entry decides: its group state or
        // its presence rule. The first tick after the entry decides again
        // (`locals::ENTERED`).
        let reapply = self.has_self_groups() || presence || self.copied_run().is_some();
        let mut p = Proc::new("map_enter_p_proc");
        self.scope.temps.clear();
        self.store_self(&mut p);
        self.set_local(&mut p, locals::EVP, 1);
        self.presence_check(&mut p, true);
        if bus {
            p.call_stmt("pk_bus");
        }
        self.apply_self_groups(&mut p);
        self.presence_rule(&mut p, true);
        if reapply {
            self.flag_bit(&mut p, locals::ENTERED, true);
        }
        let on_load = Self::blocks_of(&blocks, |e| *e == Event::OnLoad);
        self.run_blocks(&mut p, &on_load);
        self.asm.add(p);

        // map_update_p_proc: a group switched while the player is on this
        // map (the scheduled map update, or `mod_request_map_update` after
        // an `Enable` or `Disable`, gap U) shows or hides this instance
        // without a new map entry, by the slot the entry selected.
        if self.has_self_groups() {
            let mut p = Proc::new("map_update_p_proc");
            self.scope.temps.clear();
            self.store_self(&mut p);
            self.apply_self_groups(&mut p);
            self.presence_rule(&mut p, false);
            self.asm.add(p);
        }

        // The inactive state (`SetUnconscious`): only a program whose code
        // sets it tests it.
        let inactive_aware = self.actor_calls(
            base,
            script.as_ref(),
            |_, c| matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "SetUnconscious"),
        );
        // `SayToDone` runs at the critter's next turn after a line its
        // `Say` floats (the line takes that long to say).
        let say_done: Vec<(Option<FormKey>, Vec<crate::ir::Stmt>)> = blocks
            .iter()
            .filter_map(|b| match &b.event {
                Event::SayToDone(topic) => Some((topic.clone(), b.body.clone())),
                _ => None,
            })
            .collect();
        // Its lines are floated by its own `Say` or by another program's
        // request in its say mailbox (`X.SayTo`): a scene of two actors
        // answering each other is the second.
        self.say_done_live = !say_done.is_empty()
            && (self.actor_calls(base, script.as_ref(), |g, c| g.floats_topic(c))
                || self.say_requests_live());

        // talk_p_proc
        let activate = Self::blocks_of(&blocks, |e| *e == Event::OnActivate);
        if !activate.is_empty() || self.dialogue.is_some() {
            let mut p = Proc::new("talk_p_proc");
            self.scope.temps.clear();
            let skip = p.label();
            if !activate.is_empty() {
                let flag = p.temp();
                self.scope.activation = Some(flag);
                self.scope.action_player = true;
                self.run_blocks(&mut p, &activate);
                self.scope.action_player = false;
                self.scope.activation = None;
                p.branch_false(&skip, |p| p.fetch_local(flag));
            }
            if inactive_aware && self.dialogue.is_some() {
                // An inactive actor does not talk.
                p.branch_false(&skip, |p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::INACTIVE);
                    p.binary("band");
                    p.unary("not");
                });
            }
            if let Some(plan) = self.dialogue.clone() {
                self.talk(&mut p, &plan);
            }
            p.place(&skip);
            self.asm.add(p);
        }

        // use_p_proc: another object's code activates this actor
        // (`X.Activate`, `use_obj`): its `OnActivate` blocks run with that
        // object as the action reference; nothing else happens.
        let used = !activate.is_empty() && self.ctx.activated.contains(base);
        // Its activation mailbox (`actor_state::ACTIVATION_AV`): what other
        // objects' code activates it waits there for its next tick.
        let mailbox = used && self.state_known(&None, crate::actor_state::ACTIVATION_AV);
        // Lines other programs ask it to say (`runtime_state` say mailbox).
        let said = self.say_requests_live();
        if used {
            let mut p = Proc::new("use_p_proc");
            self.scope.temps.clear();
            let flag = p.temp();
            self.scope.activation = Some(flag);
            self.scope.scripted_use = true;
            self.run_blocks(&mut p, &activate);
            self.scope.scripted_use = false;
            self.scope.activation = None;
            p.host(hw::SCRIPT_OVERRIDES);
            self.asm.add(p);
        }

        // critter_p_proc
        let has_runner = self.runner();
        let hostile = self.hostile() || self.faction_hostility_live();
        let game_mode = Self::blocks_of(&blocks, |e| *e == Event::GameMode);
        let combat_end = Self::blocks_of(&blocks, |e| *e == Event::OnCombatEnd);
        if has_runner
            || hostile
            || !game_mode.is_empty()
            || !combat_end.is_empty()
            || self.say_done_live
            || mailbox
            || said
            || presence
            || self.conversations_live()
            || reapply
        {
            let mut p = Proc::new("critter_p_proc");
            self.scope.temps.clear();
            self.presence_check(&mut p, false);
            if bus {
                p.call_stmt("pk_bus");
            }
            if reapply {
                // The entry's visibility again, once the load has ended.
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::ENTERED);
                    p.binary("band");
                });
                self.clear_local_bit(&mut p, locals::FLAGS, locals::ENTERED);
                self.apply_self_groups(&mut p);
                // By the slot the entry selected (no fresh selection).
                self.presence_rule(&mut p, false);
                p.place(&skip);
            }
            if mailbox {
                // An activation another object left: cleared, then the
                // `OnActivate` blocks run (`use_p_proc`), before anything
                // else of the tick (they may wake it).
                self.with_state(
                    &mut p,
                    &None,
                    crate::actor_state::ACTIVATION_AV,
                    |g, p, index| {
                        let skip = p.label();
                        p.branch_false(&skip, |p| {
                            p.push_i(index as i32);
                            p.host(hw::GLOBAL_VAR);
                        });
                        g.set_global(p, index, 0);
                        p.call_stmt("use_p_proc");
                        p.place(&skip);
                    },
                    |_, _| {},
                );
            }
            if said {
                self.say_requests_tick(&mut p);
            }
            if self.say_done_live {
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::SAY_DONE);
                    p.binary("band");
                });
                // The floated line's topic (`fl_<t>` keeps t + 1 in the
                // flags' high half): a block naming a topic runs only after
                // a line of it.
                let said = p.temp();
                p.push_i(locals::FLAGS as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(locals::SAID_TOPIC_UNIT);
                p.binary("div");
                p.store_local(said);
                self.set_local_with(&mut p, locals::FLAGS, |_, p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i((locals::SAID_TOPIC_UNIT - 1) & !locals::SAY_DONE);
                    p.binary("band");
                });
                for (topic, body) in &say_done {
                    match topic {
                        None => self.run_blocks(&mut p, std::slice::from_ref(body)),
                        Some(form) => {
                            let id = SimId::of(SimKind::Topic, form);
                            let Some(t) = self.float_topic_index(&id) else {
                                self.count(
                                    Outcome::Dropped,
                                    "SayToDone of a topic the actor never floats",
                                );
                                continue;
                            };
                            let next = p.label();
                            p.branch_false(&next, |p| {
                                p.fetch_local(said);
                                p.push_i(t as i32 + 1);
                                p.binary("eq");
                            });
                            self.run_blocks(&mut p, std::slice::from_ref(body));
                            p.place(&next);
                        }
                    }
                }
                p.place(&skip);
            }
            let awake = inactive_aware.then(|| p.label());
            if let Some(awake) = &awake
                && (hostile || has_runner)
            {
                // Inactive: no package and no attack until woken.
                p.branch_false(awake, |p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::INACTIVE);
                    p.binary("band");
                    p.unary("not");
                });
            }
            // A disabled actor (its enable groups) neither fights nor runs
            // its packages and conversations.
            let enabled = p.label();
            self.when_disabled(&mut p, &enabled);
            if hostile {
                // A presence copy the presence rule keeps hidden attacks no
                // one (an instance its enable groups switch off was skipped
                // above by `when_disabled`).
                let quiet = p.label();
                if self.copied() {
                    p.branch_false(&quiet, |p| {
                        p.push_i(locals::FLAGS as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(locals::HERE);
                        p.binary("band");
                    });
                }
                self.faction_hostile_tick(&mut p);
                p.place(&quiet);
            }
            if has_runner {
                p.call_stmt("pk_tick");
            }
            self.conversation_tick(&mut p);
            p.place(&enabled);
            if let Some(awake) = &awake {
                p.place(awake);
            }
            if !combat_end.is_empty() {
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(1);
                    p.binary("band");
                });
                self.clear_local_bit(&mut p, locals::FLAGS, 1);
                self.run_blocks(&mut p, &combat_end);
                p.place(&skip);
            }
            if !game_mode.is_empty() {
                // At most once per 10 ticks (spec 5.6).
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.host(hw::GAME_TIME);
                    p.push_i(locals::LAST_GM as i32);
                    p.host(hw::LOCAL_VAR);
                    p.binary("sub");
                    p.push_i(10);
                    p.binary("ge");
                });
                let seconds = p.temp();
                p.host(hw::GAME_TIME);
                p.push_i(locals::LAST_GM as i32);
                p.host(hw::LOCAL_VAR);
                p.binary("sub");
                p.push_f(10.0);
                p.binary("div");
                p.store_local(seconds);
                self.set_local_with(&mut p, locals::LAST_GM, |_, p| p.host(hw::GAME_TIME));
                self.scope.seconds = Some(seconds);
                self.run_blocks(&mut p, &game_mode);
                self.scope.seconds = None;
                p.place(&skip);
            }
            self.asm.add(p);
        }

        self.conversation_procs();

        // combat_p_proc
        let start_combat = Self::blocks_of(&blocks, |e| *e == Event::OnStartCombat);
        if !start_combat.is_empty() || !combat_end.is_empty() {
            let mut p = Proc::new("combat_p_proc");
            self.scope.temps.clear();
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.host(hw::FIXED_PARAM);
                p.push_i(4);
                p.binary("eq");
            });
            p.branch_false(&skip, |p| {
                p.push_i(locals::FLAGS as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(1);
                p.binary("band");
                p.unary("not");
            });
            self.set_local_with(&mut p, locals::FLAGS, |_, p| {
                p.push_i(locals::FLAGS as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(1);
                p.binary("bor");
            });
            self.run_blocks(&mut p, &start_combat);
            p.place(&skip);
            self.asm.add(p);
        }

        // destroy_p_proc
        let death = Self::blocks_of(&blocks, |e| matches!(e, Event::OnDeath { .. }));
        let counter = self
            .ctx
            .numbers
            .global(&crate::numbering::derived::dead_count(base));
        let dead: Vec<(u32, u32)> = self
            .own_slots()
            .iter()
            .filter_map(|(form, slot)| {
                self.ctx
                    .numbers
                    .global(&crate::numbering::derived::dead(form))
                    .map(|g| (slot.k, g))
            })
            .collect();
        // Every instance of an actor with presence copies is its one
        // reference: whichever dies sets the shared dead global (spec 7.6),
        // a reference no code names (no slot) included.
        let copied = self.copied();
        let mut dead = dead;
        if copied
            && dead.is_empty()
            && let Some([only]) = actor.as_ref().map(|a| a.placements.as_slice())
            && let Some(g) = self
                .ctx
                .numbers
                .global(&crate::numbering::derived::dead(only))
        {
            dead.push((0, g));
        }
        if !death.is_empty() || counter.is_some() || !dead.is_empty() {
            let mut p = Proc::new("destroy_p_proc");
            self.scope.temps.clear();
            for (k, g) in dead {
                let skip = p.label();
                if !copied {
                    p.branch_false(&skip, |p| {
                        p.push_i(locals::SLOT as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(k as i32);
                        p.binary("eq");
                    });
                }
                self.set_global(&mut p, g, 1);
                p.place(&skip);
            }
            if let Some(g) = counter {
                self.set_global_with(&mut p, g, |gw, p| {
                    gw.get_global(p, g);
                    p.push_i(1);
                    p.binary("add");
                });
            }
            self.run_blocks(&mut p, &death);
            self.asm.add(p);
        }

        // damage_p_proc
        let hit = Self::blocks_of(&blocks, |e| matches!(e, Event::OnHit { .. }));
        let has_hit_with = blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnHitWith { .. }));
        if !hit.is_empty() || has_hit_with {
            let mut p = Proc::new("damage_p_proc");
            self.scope.temps.clear();
            self.run_blocks(&mut p, &hit);
            self.run_hit_with_blocks(&mut p, &blocks);
            self.asm.add(p);
        }

        // The owner the dropped blocks are reported under, as before the
        // dialogue's procedures change it.
        let owner = self.scope.owner.clone();
        if let Some(plan) = self.dialogue.clone() {
            self.dialogue_procs(&plan);
        }
        // The lines `Say` floats.
        self.float_procs();
        let floats = self.say_done_live;
        let after = std::mem::replace(&mut self.scope.owner, owner);
        self.drop_blocks(
            &blocks,
            |e| {
                matches!(
                    e,
                    Event::OnLoad
                        | Event::OnActivate
                        | Event::GameMode
                        | Event::OnCombatEnd
                        | Event::OnStartCombat
                        | Event::OnDeath { .. }
                        | Event::OnHit { .. }
                        | Event::OnHitWith { .. }
                        | Event::OnPackageStart(_)
                        | Event::OnPackageEnd(_)
                        | Event::OnPackageChange(_)
                        | Event::OnPackageDone(_)
                ) || (floats && matches!(e, Event::SayToDone(_)))
            },
            "not run by a critter program in Pass 2",
        );
        // The program's `scripts.lst` comment is the owner left at the end.
        self.scope.owner = after;
    }

    /// Whether a call of an actor's code passes `test`: its script, its
    /// package event and patrol point scripts, or the INFOs it says.
    fn actor_calls(
        &self,
        base: &FormKey,
        script: Option<&SimId>,
        test: impl Fn(&Self, &crate::ir::Call) -> bool,
    ) -> bool {
        let module = self.ctx.module;
        let mut bodies: Vec<&[crate::ir::Stmt]> = Vec::new();
        let scripts = script.into_iter().cloned().chain(
            module
                .actors
                .get(base)
                .into_iter()
                .flat_map(|a| a.packages.iter())
                .filter_map(|p| module.packages.get(p))
                .flat_map(|p| p.events.iter().filter_map(|(_, s)| s.clone()))
                .chain(crate::packages::patrol_scripts(module, base)),
        );
        let scripts: Vec<SimId> = scripts.collect();
        for id in &scripts {
            if let Some(s) = module.scripts.get(id) {
                bodies.extend(s.blocks.iter().map(|b| b.body.as_slice()));
            }
        }
        if let Some(dialogue) = module.dialogues.get(base) {
            for node in &dialogue.nodes {
                if let Some(info) = module.infos.get(&node.info) {
                    bodies.extend(
                        info.begin
                            .iter()
                            .chain(&info.end)
                            .map(|b| b.body.as_slice()),
                    );
                }
            }
        }
        bodies.iter().any(|body| {
            crate::ir::visit::calls_in_stmts(body)
                .iter()
                .any(|c| test(self, c))
        })
    }

    fn clear_local_bit(&mut self, p: &mut Proc, slot: u32, mask: i32) {
        self.set_local_with(p, slot, |_, p| {
            p.push_i(slot as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(!mask);
            p.binary("band");
        });
    }

    /// A non-actor base's program: its script, and its lock (spec 5.5,
    /// 5.6, 9.3).
    pub fn object_program(&mut self, base: &FormKey, lock: &Option<(u8, Option<FormKey>)>) {
        self.scope.has_self = true;
        let script = self.ctx.facts.base_scripts.get(base).cloned();
        self.scope.owner = script
            .as_ref()
            .and_then(|s| self.ctx.module.scripts.get(s))
            .map(|s| s.editor_id.clone())
            .unwrap_or_else(|| base.to_string());
        self.local_count = locals::OBJECT;
        if let Some(script) = &script {
            self.local_count = self.declare_script_locals(script, locals::OBJECT);
        }
        let blocks = self.script_blocks(script.as_ref());
        let game_mode = Self::blocks_of(&blocks, |e| *e == Event::GameMode);
        let activate = Self::blocks_of(&blocks, |e| *e == Event::OnActivate);
        // Scripted activations (`super::activation`): the own references'
        // mailboxes, and whether code outside the `OnActivate` blocks runs
        // them (`Activate` on self with flag 1).
        let mailboxes = self.own_mailboxes();
        let runs_own = blocks.iter().any(|b| {
            b.event != Event::OnActivate
                && crate::ir::visit::calls_in_stmts(&b.body).iter().any(|c| {
                    matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "Activate")
                        && matches!(c.on, None | Some(crate::ir::RefExpr::SelfRef))
                        && super::activation::run_blocks_flag(c)
                })
        });
        self.act_local = None;
        if !activate.is_empty() && (runs_own || !mailboxes.is_empty()) {
            self.act_local = Some(self.local_count);
            self.local_count += 1;
        }
        let ticks = !game_mode.is_empty() || !mailboxes.is_empty();
        // A talking activator's dialogue (`ActorKind::Talking`): using it
        // talks, as activating one does in the source.
        let talking = self
            .ctx
            .module
            .actors
            .get(base)
            .is_some_and(|a| a.kind == crate::ir::ActorKind::Talking);
        if talking {
            let plan = self.plan_dialogue(base);
            self.dialogue = (!plan.is_empty()).then_some(plan);
            if let Some(script) = &script {
                // The dialogue's report scope moved the owner.
                self.scope.owner = self
                    .ctx
                    .module
                    .scripts
                    .get(script)
                    .map_or_else(|| base.to_string(), |s| s.editor_id.clone());
            }
        }

        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);

        let on_load = Self::blocks_of(&blocks, |e| *e == Event::OnLoad);
        if !on_load.is_empty() || ticks {
            let mut p = Proc::new("map_enter_p_proc");
            self.scope.temps.clear();
            self.run_blocks(&mut p, &on_load);
            if ticks {
                p.host(hw::SELF_OBJ);
                p.push_i(10);
                p.push_i(1);
                p.host(hw::ADD_TIMER_EVENT);
            }
            self.asm.add(p);
        }
        if ticks {
            let mut p = Proc::new("timed_event_p_proc");
            self.scope.temps.clear();
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.host(hw::FIXED_PARAM);
                p.push_i(1);
                p.binary("eq");
            });
            self.read_mailboxes(&mut p, &mailboxes);
            self.scope.seconds = None;
            self.scope.seconds_const = 1.0;
            self.run_blocks(&mut p, &game_mode);
            p.host(hw::SELF_OBJ);
            p.push_i(10);
            p.push_i(1);
            p.host(hw::ADD_TIMER_EVENT);
            p.place(&skip);
            self.asm.add(p);
        }

        let talks = self.dialogue.clone();
        let has_hit_with = blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnHitWith { .. }));
        let use_hit_with = has_hit_with
            && lock.is_none()
            && activate.is_empty()
            && talks.is_none()
            && !self.runs_furniture();
        if lock.is_some() || !activate.is_empty() || talks.is_some() || use_hit_with {
            let mut p = Proc::new("use_p_proc");
            self.scope.temps.clear();
            if let Some((_, key)) = lock {
                self.lock_use(&mut p, key);
            }
            if !activate.is_empty() {
                let flag = p.temp();
                self.scope.activation = Some(flag);
                self.run_blocks(&mut p, &activate);
                self.scope.activation = None;
                if self.runs_furniture() {
                    // The default action of furniture: the user sits.
                    let skip = p.label();
                    p.branch_false(&skip, |p| p.fetch_local(flag));
                    self.sit_default(&mut p, |_, p| p.host(hw::SOURCE_OBJ));
                    p.place(&skip);
                }
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.fetch_local(flag);
                    p.unary("not");
                });
                p.host(hw::SCRIPT_OVERRIDES);
                if let Some(plan) = &talks {
                    // The default activation of a talking activator is
                    // its conversation.
                    let done = p.label();
                    p.jump(&done);
                    p.place(&skip);
                    p.host(hw::SCRIPT_OVERRIDES);
                    self.talk(&mut p, plan);
                    p.place(&done);
                } else {
                    p.place(&skip);
                }
            } else if let Some(plan) = &talks {
                p.host(hw::SCRIPT_OVERRIDES);
                self.talk(&mut p, plan);
            } else if use_hit_with {
                p.host(hw::SCRIPT_OVERRIDES);
                self.run_hit_with_blocks(&mut p, &blocks);
            }
            self.asm.add(p);
        }
        if let Some(plan) = &talks {
            // The engine dispatches `talk_p_proc` to a critter only; kept
            // for a script's `dialogue_system_enter`.
            let mut p = Proc::new("talk_p_proc");
            self.scope.temps.clear();
            self.talk(&mut p, plan);
            self.asm.add(p);
        }
        if let Some(slot) = self.act_local {
            // A scripted activation: the blocks with the stored actor as
            // the action reference, then, after an `Activate` there, the
            // default action.
            let mut p = Proc::new(super::activation::ACT_PROC);
            self.scope.temps.clear();
            let flag = p.temp();
            self.scope.activation = Some(flag);
            self.scope.action_local = Some(slot);
            self.run_blocks(&mut p, &activate);
            self.scope.activation = None;
            self.scope.action_local = None;
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(flag));
            self.default_activation(&mut p, |g, p| g.get_local(p, slot));
            p.place(&skip);
            self.asm.add(p);
        }
        if let Some((level, _)) = lock {
            let mut p = Proc::new("use_skill_on_p_proc");
            self.scope.temps.clear();
            self.lock_skill(&mut p, *level);
            self.asm.add(p);
        }
        let death = Self::blocks_of(&blocks, |e| matches!(e, Event::OnDeath { .. }));
        if !death.is_empty() {
            let mut p = Proc::new("destroy_p_proc");
            self.scope.temps.clear();
            self.run_blocks(&mut p, &death);
            self.asm.add(p);
        }
        let hit = Self::blocks_of(&blocks, |e| matches!(e, Event::OnHit { .. }));
        if !hit.is_empty() || has_hit_with {
            let mut p = Proc::new("damage_p_proc");
            self.scope.temps.clear();
            self.run_blocks(&mut p, &hit);
            self.run_hit_with_blocks(&mut p, &blocks);
            self.asm.add(p);
        }
        if let Some(plan) = talks {
            let owner = self.scope.owner.clone();
            self.dialogue_procs(&plan);
            self.scope.owner = owner;
        }
        // A watched item's `OnAdd`, `OnEquip` and `OnUnequip` blocks are the
        // item watcher's (`crate::item_events`).
        let watched = self.ctx.module.item_scripts.contains_key(base);
        self.drop_blocks(
            &blocks,
            |e| {
                matches!(
                    e,
                    Event::OnLoad
                        | Event::OnActivate
                        | Event::GameMode
                        | Event::OnDeath { .. }
                        | Event::OnHit { .. }
                        | Event::OnHitWith { .. }
                ) || (watched && crate::item_events::is_item_event(e))
            },
            "not run by an object program in Pass 2 (trigger volumes have no geometry in the IR)",
        );
    }

    /// A trigger volume's program (spec 5.7). The engine runs a spatial
    /// script's `spatial_p_proc` for each step a critter takes onto a hex
    /// within its radius ([`super::trigger_reach`]: the volume's covering
    /// radius and one hex more), the mover being `source_obj`; and every
    /// script's `map_enter_p_proc` and `map_update_p_proc`, where the
    /// program looks for the movers its blocks name (the player; an actor
    /// by its slot or, placed once, by its PID on the hexes its instances
    /// stand on this map: a presence copy shown there at once never steps
    /// in). A disabled volume (a rule of its groups hides it) does
    /// nothing. For each distinct mover filter an instance local says
    /// whether that mover is inside: seen within the volume's radius with
    /// the flag clear sets it and runs the `OnTriggerEnter` blocks, seen
    /// outside it with the flag set clears it and runs the
    /// `OnTriggerLeave` blocks. `OnTrigger` blocks run each time the mover
    /// is seen inside (the source runs them every frame it stands inside).
    /// A block with no filter runs for any mover stepping (the player when
    /// looked for).
    pub fn trigger_program(&mut self, reference: &FormKey) {
        self.scope.has_self = true;
        let object = self
            .ctx
            .facts
            .placement
            .of_reference(reference)
            .find(|o| o.trigger.is_some())
            .cloned();
        let script = object
            .as_ref()
            .and_then(|o| o.base.as_ref())
            .and_then(|b| self.ctx.facts.base_scripts.get(b))
            .cloned();
        self.scope.owner = script
            .as_ref()
            .and_then(|s| self.ctx.module.scripts.get(s))
            .map(|s| s.editor_id.clone())
            .unwrap_or_else(|| reference.to_string());
        self.local_count = locals::OBJECT;
        if let Some(script) = &script {
            self.local_count = self.declare_script_locals(script, locals::OBJECT);
        }
        let blocks = self.script_blocks(script.as_ref());
        let mut filters: Vec<Option<crate::ir::RefExpr>> = Vec::new();
        for block in &blocks {
            if let Event::OnTrigger { by }
            | Event::OnTriggerEnter { by }
            | Event::OnTriggerLeave { by } = &block.event
                && !filters.contains(by)
            {
                filters.push(by.clone());
            }
        }
        let first_flag = self.local_count;
        self.local_count += filters.len() as u32;
        // An `OnTrigger` block that counts time (`GetSecondsPassed`) has the
        // time of the volume's last pass in a local of its own: a `GameMode`
        // block's `L_LAST_GM` runs on map updates only.
        let counts_time = blocks.iter().any(|b| {
            matches!(b.event, Event::OnTrigger { .. })
                && crate::ir::visit::calls_in_stmts(&b.body).iter().any(
                    |c| matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "GetSecondsPassed"),
                )
        });
        let last_pass = counts_time.then(|| {
            self.local_count += 1;
            self.local_count - 1
        });

        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);

        if let Some(object) = object.filter(|o| o.trigger.is_some()) {
            let volume = TriggerVolume {
                reference: reference.clone(),
                map: object.map.clone(),
                hex: object.hex as i32,
                elevation: i32::from(object.elevation),
                radius: object.trigger.unwrap_or(0) as i32,
                first_flag,
                last_pass,
            };
            let game_mode = Self::blocks_of(&blocks, |e| *e == Event::GameMode);
            for (name, look) in [
                ("spatial_p_proc", false),
                ("map_enter_p_proc", true),
                ("map_update_p_proc", true),
            ] {
                let mut p = Proc::new(name);
                self.scope.temps.clear();
                self.trigger_body(&mut p, &volume, &filters, &blocks, look);
                // A code box's `GameMode` blocks: run while the volume's map
                // is loaded and the volume enabled, at map entry and at
                // each map update (a spatial script has no object to time).
                // `GetSecondsPassed` is the game time since the last run
                // (`L_LAST_GM`, in seconds: ten ticks each); at map entry,
                // one second (the source does not run an unloaded cell's
                // scripts).
                if look && !game_mode.is_empty() {
                    let end = p.label();
                    let list = self.memberships(&volume.reference);
                    let hidden = p.temp();
                    p.keep(hidden);
                    if self.push_hidden(&mut p, &list) {
                        p.store_local(hidden);
                        p.branch_false(&end, |p| {
                            p.fetch_local(hidden);
                            p.unary("not");
                        });
                    }
                    if name == "map_update_p_proc" {
                        let seconds = p.temp();
                        p.keep(seconds);
                        p.host(hw::GAME_TIME);
                        p.push_i(locals::LAST_GM as i32);
                        p.host(hw::LOCAL_VAR);
                        p.binary("sub");
                        p.push_f(10.0);
                        p.binary("div");
                        p.store_local(seconds);
                        self.scope.seconds = Some(seconds);
                    } else {
                        self.scope.seconds = None;
                        self.scope.seconds_const = 1.0;
                    }
                    self.set_local_with(&mut p, locals::LAST_GM, |_, p| p.host(hw::GAME_TIME));
                    self.run_blocks(&mut p, &game_mode);
                    self.scope.seconds = None;
                    p.place(&end);
                }
                self.asm.add(p);
            }
        }
        self.drop_blocks(
            &blocks,
            |e| crate::numbering::is_trigger_event(e) || *e == Event::GameMode,
            "not run by a trigger volume's spatial script (it has no object)",
        );
    }

    /// One pass of a trigger volume's blocks: for the mover that stepped
    /// (`look` false) or for each mover the filters name, looked for
    /// (`look` true).
    fn trigger_body(
        &mut self,
        p: &mut Proc,
        volume: &TriggerVolume,
        filters: &[Option<crate::ir::RefExpr>],
        blocks: &[Block],
        look: bool,
    ) {
        let end = p.label();
        let list = self.memberships(&volume.reference);
        let hidden = p.temp();
        p.keep(hidden);
        if self.push_hidden(p, &list) {
            p.store_local(hidden);
            p.branch_false(&end, |p| {
                p.fetch_local(hidden);
                p.unary("not");
            });
        }
        // Per filter: inside, entered, left (and the flag updated).
        let mut seen: Vec<(u32, u32, u32)> = Vec::new();
        for (i, filter) in filters.iter().enumerate() {
            let flag = volume.first_flag + i as u32;
            let mover = p.temp();
            p.keep(mover);
            let matched = p.temp();
            p.keep(matched);
            if look {
                self.push_looked_for(p, volume, filter);
                p.store_local(mover);
                p.fetch_local(mover);
                p.push_i(0);
                p.binary("ne");
            } else {
                p.host(hw::SOURCE_OBJ);
                p.store_local(mover);
                self.push_mover_is(p, filter);
            }
            p.store_local(matched);
            // A disabled enable-group mover does not exist in the world and
            // must not fire trigger enter/stay/leave events while hidden.
            if let Some(crate::ir::RefExpr::Placed(form)) = filter {
                let mover_groups = self.memberships(form);
                if !mover_groups.is_empty() {
                    let mover_hidden = p.temp();
                    if self.push_hidden(p, &mover_groups) {
                        p.store_local(mover_hidden);
                        p.fetch_local(matched);
                        p.fetch_local(mover_hidden);
                        p.unary("not");
                        p.binary("band");
                        p.store_local(matched);
                    }
                }
            }
            let inside = p.temp();
            p.keep(inside);
            let far = p.label();
            p.branch_false(&far, |p| p.fetch_local(matched));
            p.fetch_local(mover);
            p.host(hw::TILE_NUM);
            p.push_i(volume.hex);
            p.host(hw::TILE_DISTANCE);
            p.push_i(volume.radius);
            p.binary("le");
            // On the volume's elevation only: a mover above or below it
            // stands outside, however near its hex.
            p.fetch_local(mover);
            p.host(hw::ELEVATION);
            p.push_i(volume.elevation);
            p.binary("eq");
            p.binary("band");
            p.store_local(inside);
            p.place(&far);
            let entered = p.temp();
            p.keep(entered);
            p.fetch_local(inside);
            self.get_local(p, flag);
            p.push_i(0);
            p.binary("eq");
            p.binary("band");
            p.store_local(entered);
            let left = p.temp();
            p.keep(left);
            p.fetch_local(matched);
            p.fetch_local(inside);
            p.push_i(0);
            p.binary("eq");
            p.binary("band");
            self.get_local(p, flag);
            p.push_i(0);
            p.binary("ne");
            p.binary("band");
            p.store_local(left);
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(entered));
            self.set_local(p, flag, 1);
            p.place(&skip);
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(left));
            self.set_local(p, flag, 0);
            p.place(&skip);
            seen.push((inside, entered, left));
        }
        // `GetSecondsPassed`: the game time since the last pass (in seconds,
        // ten ticks each).
        let since = volume.last_pass.map(|local| {
            let since = p.temp();
            p.keep(since);
            p.host(hw::GAME_TIME);
            self.get_local(p, local);
            p.binary("sub");
            p.push_f(10.0);
            p.binary("div");
            p.store_local(since);
            self.set_local_with(p, local, |_, p| p.host(hw::GAME_TIME));
            since
        });
        // The blocks, in the script's order.
        for block in blocks {
            let (by, which) = match &block.event {
                Event::OnTrigger { by } => (by, 0),
                Event::OnTriggerEnter { by } => (by, 1),
                Event::OnTriggerLeave { by } => (by, 2),
                _ => continue,
            };
            let i = filters.iter().position(|f| f == by).unwrap_or(0);
            let gate = match which {
                0 => seen[i].0,
                1 => seen[i].1,
                _ => seen[i].2,
            };
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(gate));
            if let (Some(since), 0) = (since, which) {
                // The time before the mover came in does not count.
                let seconds = p.temp();
                p.keep(seconds);
                p.fetch_local(since);
                p.store_local(seconds);
                let stayed = p.label();
                p.branch_false(&stayed, |p| p.fetch_local(seen[i].1));
                p.push_f(0.0);
                p.store_local(seconds);
                p.place(&stayed);
                self.scope.seconds = Some(seconds);
            }
            self.run_blocks(p, std::slice::from_ref(&block.body));
            self.scope.seconds = None;
            p.place(&skip);
        }
        p.place(&end);
    }

    /// Pushes the object of the mover a filter names, looked for on the
    /// volume's map, or 0: the player for no filter or `player`; an actor
    /// placed once by its PID on the hexes its instances stand on this map
    /// (`tile_contains_pid_obj`), then by its slot; any other reference by
    /// its slot or value.
    fn push_looked_for(
        &mut self,
        p: &mut Proc,
        volume: &TriggerVolume,
        filter: &Option<crate::ir::RefExpr>,
    ) {
        use crate::ir::RefExpr;
        match filter {
            None | Some(RefExpr::Player) => p.host(hw::DUDE_OBJ),
            Some(RefExpr::Placed(form)) => {
                let found = p.temp();
                if let Some(pid) = self.unique_actor_pid(form) {
                    let spots: Vec<(u32, u8)> = self
                        .ctx
                        .facts
                        .placement
                        .of_reference(form)
                        .filter(|o| o.map == volume.map && o.kind == PlacedKind::Critter)
                        .map(|o| (o.hex, o.elevation))
                        .collect();
                    for (hex, elevation) in spots {
                        let skip = p.label();
                        p.branch_false(&skip, |p| {
                            p.fetch_local(found);
                            p.push_i(0);
                            p.binary("eq");
                        });
                        p.push_i(hex as i32);
                        p.push_i(i32::from(elevation));
                        p.push_i(pid as i32);
                        p.host(hw::TILE_CONTAINS_PID_OBJ);
                        p.store_local(found);
                        p.place(&skip);
                    }
                }
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.fetch_local(found);
                    p.push_i(0);
                    p.binary("eq");
                });
                self.slot_object(p, form);
                p.store_local(found);
                p.place(&skip);
                p.fetch_local(found);
            }
            Some(r) => self.object(p, r),
        }
    }

    /// The PID of an actor reference whose base no other reference of the
    /// slice places (its presence copies share the PID).
    fn unique_actor_pid(&self, form: &FormKey) -> Option<u32> {
        let object = self
            .ctx
            .facts
            .placement
            .of_reference(form)
            .find(|o| o.kind == PlacedKind::Critter && o.pid.is_some())?;
        let base = object.base.as_ref()?;
        let actor = self.ctx.module.actors.get(base)?;
        (actor.placements.len() == 1 && actor.placements[0] == *form)
            .then_some(object.pid)
            .flatten()
    }

    /// Pushes whether the mover (`source_obj`) is the filter's reference
    /// (1 with no filter).
    fn push_mover_is(&mut self, p: &mut Proc, filter: &Option<crate::ir::RefExpr>) {
        match filter {
            None => p.push_i(1),
            Some(crate::ir::RefExpr::Placed(form)) if self.unique_actor_pid(form).is_some() => {
                // An actor placed once: whichever of its instances (the
                // original or a presence copy on another map) moves, by
                // its PID; its slot names an object on its own map only.
                let pid = self.unique_actor_pid(form).unwrap_or(0);
                p.host(hw::SOURCE_OBJ);
                p.host(hw::OBJ_PID);
                p.push_i(pid as i32);
                p.binary("eq");
            }
            Some(r) => {
                self.object(p, r);
                p.host(hw::SOURCE_OBJ);
                p.binary("eq");
            }
        }
    }

    /// A terminal's program (spec 9.1), with its base's own script: its
    /// `GameMode` blocks run as an object program's do, and its
    /// `OnActivate` blocks run when the terminal is used, before the
    /// terminal opens; the terminal opens only when they call `Activate`
    /// (the source's rule for a scripted activation: a script that shows a
    /// message box instead of the menu decides). A terminal with no
    /// `OnActivate` block opens as before.
    pub fn terminal_program(&mut self, terminal: &SimId) {
        self.scope.has_self = true;
        self.scope.owner = terminal.form.to_string();
        self.local_count = locals::UNLOCKED + 1;
        let script = self
            .ctx
            .facts
            .base_scripts
            .get(&terminal.form)
            .filter(|s| self.ctx.module.scripts.contains_key(s))
            .cloned();
        if let Some(script) = &script {
            self.local_count = self.declare_script_locals(script, locals::UNLOCKED + 1);
        }
        let blocks = self.script_blocks(script.as_ref());
        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);
        let game_mode = Self::blocks_of(&blocks, |e| *e == Event::GameMode);
        if !game_mode.is_empty() {
            let mut p = Proc::new("map_enter_p_proc");
            p.host(hw::SELF_OBJ);
            p.push_i(10);
            p.push_i(1);
            p.host(hw::ADD_TIMER_EVENT);
            self.asm.add(p);
            let mut p = Proc::new("timed_event_p_proc");
            self.scope.temps.clear();
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.host(hw::FIXED_PARAM);
                p.push_i(1);
                p.binary("eq");
            });
            self.scope.seconds = None;
            self.scope.seconds_const = 1.0;
            self.run_blocks(&mut p, &game_mode);
            p.host(hw::SELF_OBJ);
            p.push_i(10);
            p.push_i(1);
            p.host(hw::ADD_TIMER_EVENT);
            p.place(&skip);
            self.asm.add(p);
        }
        let activate = Self::blocks_of(&blocks, |e| *e == Event::OnActivate);
        self.terminal_readers(terminal, &activate);
        if script.is_some() {
            self.drop_blocks(
                &blocks,
                |e| matches!(e, Event::GameMode | Event::OnActivate),
                "not run by a terminal program in Pass 2",
            );
        }
    }

    /// A note item's program (spec 9.2).
    pub fn note_item_program(&mut self, note: &SimId) {
        self.scope.has_self = true;
        self.scope.owner = note.form.to_string();
        self.local_count = 0;
        let p = Proc::new("start");
        self.asm.add(p);
        self.note_reader_program(note);
    }

    /// A map's script (spec 5.8, 8.3): exports the map's slots, resolves the
    /// static ones, and applies the groups' reference table.
    pub fn map_program(&mut self, map: &str) {
        self.scope.has_self = false;
        self.scope.owner = map.to_owned();
        self.scope.section = Some(Section::State);
        self.local_count = 0;
        let number = self.ctx.numbers.map_number(map).unwrap_or(0);
        let slots: Vec<RefSlot> = self
            .ctx
            .numbers
            .slots
            .values()
            .filter(|s| s.placed.as_ref().is_some_and(|o| o.map == map))
            .cloned()
            .collect();
        for slot in &slots {
            self.asm.export(&slot.name());
        }
        // The slots of the actors a presence copy on this map stands for
        // (their copies store themselves there).
        let copied: Vec<String> = self
            .ctx
            .numbers
            .slots
            .iter()
            .filter(|(_, s)| s.placed.as_ref().is_some_and(|o| o.map != map))
            .filter(|(form, _)| {
                self.ctx
                    .facts
                    .placement
                    .of_reference(form)
                    .any(|o| o.presence && o.map == map)
            })
            .map(|(_, s)| s.name())
            .collect();
        for name in &copied {
            self.asm.export(name);
        }
        let mut seen: BTreeMap<(u32, u8, u32), u32> = BTreeMap::new();
        let mut statics = Vec::new();
        for slot in &slots {
            if slot.mobile {
                continue;
            }
            let Some(placed) = &slot.placed else {
                continue;
            };
            let Some(pid) = placed.pid else {
                self.count_in(
                    Section::State,
                    Outcome::Dropped,
                    "static reference with no PID: its slot stays none",
                );
                continue;
            };
            let key = (placed.hex, placed.elevation, pid);
            if let Some(other) = seen.get(&key) {
                self.diags.push(
                    Diag::error(
                        Category::RefOutsideSlice,
                        format!(
                            "slots r{other} and r{} have one PID on one hex and elevation of map {map}",
                            slot.k
                        ),
                    )
                    .about(map),
                );
                continue;
            }
            seen.insert(key, slot.k);
            statics.push((slot.name(), placed.hex, placed.elevation, pid));
        }
        let groups: Vec<SimId> = self.ctx.module.groups.keys().cloned().collect();
        for name in ["start", "map_enter_p_proc", "map_update_p_proc"] {
            let mut p = Proc::new(name);
            if name != "start" {
                // The player's arrival (`MoveTo` from another map), also
                // on the first map update after the load has placed the
                // player (`super::travel`).
                self.arrival_check(&mut p, number);
            }
            if name != "map_update_p_proc" {
                for (var, hex, elevation, pid) in &statics {
                    p.push_i(*hex as i32);
                    p.push_i(i32::from(*elevation));
                    p.push_i(*pid as i32);
                    p.host(hw::TILE_CONTAINS_PID_OBJ);
                    p.push_n(var);
                    p.core("store_external", 2, 0);
                }
            }
            for group in &groups {
                self.apply_group(&mut p, group, Some(number));
            }
            if name == "map_enter_p_proc" {
                self.arrived_on_map(&mut p, &slots);
            }
            if name == "start" {
                // The map script's entry is its first request, which runs
                // `start` alone (SPEC-006 section 3.5, "First request"):
                // the entry's own work is done here.
                let later = p.label();
                p.branch_false(&later, |p| {
                    p.host(hw::SCRIPT_ACTION);
                    p.push_i(hw::MAP_ENTER_ACTION);
                    p.binary("eq");
                });
                self.arrived_on_map(&mut p, &slots);
                p.place(&later);
            }
            self.asm.add(p);
        }
    }

    /// A map script's work at the map's entry, after its objects are bound
    /// and its groups applied: the locks, and on a map the player comes
    /// back to (`fixed_param` 0) a map update right after. The engine
    /// changes no visibility there until the load has ended (SPEC-005
    /// `0x80E3`), so what was switched while the player was away is shown
    /// and hidden, by this script and by the critters', in that update.
    fn arrived_on_map(&mut self, p: &mut Proc, slots: &[RefSlot]) {
        self.apply_locks(p, slots);
        let fresh = p.label();
        p.branch_false(&fresh, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(0);
            p.binary("eq");
        });
        p.host(hw::MOD_REQUEST_MAP_UPDATE);
        p.pop();
        p.place(&fresh);
    }

    /// The lock states scripts gave this map's objects
    /// (`runtime_state::lock_state_global`): each object a script locked
    /// or unlocked, while its map was not loaded too, is locked or unlocked
    /// at map entry (a state of -1 changes nothing).
    fn apply_locks(&mut self, p: &mut Proc, slots: &[RefSlot]) {
        for slot in slots {
            let Some(reference) = slot.placed.as_ref().and_then(|o| o.reference.clone()) else {
                continue;
            };
            let Some(g) = self
                .ctx
                .numbers
                .global(&crate::runtime_state::lock_state_global(&reference))
            else {
                continue;
            };
            let obj = p.temp();
            p.push_n(&slot.name());
            p.core("fetch_external", 1, 1);
            p.store_local(obj);
            let end = p.label();
            p.branch_false(&end, |p| p.fetch_local(obj));
            let unlock = p.label();
            p.branch_false(&unlock, |p| {
                p.push_i(g as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(1);
                p.binary("eq");
            });
            p.fetch_local(obj);
            p.host(hw::OBJ_LOCK);
            p.jump(&end);
            p.place(&unlock);
            p.branch_false(&end, |p| {
                p.push_i(g as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(0);
                p.binary("eq");
            });
            p.fetch_local(obj);
            p.host(hw::OBJ_UNLOCK);
            p.place(&end);
            self.count_in(Section::State, Outcome::Compiled, "");
        }
    }

    /// The quest dispatcher's program.
    pub fn dispatcher_program(&mut self) {
        self.local_count = 0;
        self.scope.owner = "mfquest".to_owned();
        self.dispatcher();
    }

    /// Generates the program of `self.key`.
    pub fn generate(&mut self) {
        match self.key.clone() {
            ProgramKey::Map(map) => self.map_program(&map),
            ProgramKey::Critter(base) => self.critter_program(&base),
            ProgramKey::Object { base, lock } => self.object_program(&base, &lock),
            ProgramKey::Note(note) => self.note_item_program(&note),
            ProgramKey::Terminal(terminal) => self.terminal_program(&terminal),
            ProgramKey::Dispatcher => self.dispatcher_program(),
            ProgramKey::ItemWatch => self.item_watch_program(),
            ProgramKey::Trigger(reference) => self.trigger_program(&reference),
        }
        // Every kind: the floated lines its `Say` calls asked for (a
        // critter program emits them itself; an object program of a
        // talking activator asks too), then the group appliers its
        // statements asked for (`Enable`/`Disable` of a group parent calls
        // `grp_<n>`) and the typed-item movers (`rti_<code>`).
        self.float_procs();
        self.pending_group_procs();
    }
}
