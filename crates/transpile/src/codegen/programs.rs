//! One program per [`ProgramKey`] (spec 5.5, 5.6, 5.8, 8.3, 9, 10.1):
//! which procedures it has and what each runs. A critter another
//! program's code activates (`X.Activate`, `use_obj`) runs its `OnActivate`
//! blocks in `use_p_proc`, with that program's object as the action
//! reference; a critter whose code calls `SetUnconscious` skips its
//! packages, its attack on sight and its talk while inactive; its
//! `SayToDone` blocks run at its next turn after a line `Say` floated.

use std::collections::{BTreeMap, BTreeSet};

use super::asm::Proc;
use super::entry_goods::{loads_and_makes, looks_and_makes};
use super::generator::{Gen, Section, locals};
use super::packages::Judged;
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
pub(super) struct TriggerVolume {
    pub(super) reference: FormKey,
    pub(super) map: String,
    pub(super) hex: i32,
    pub(super) elevation: i32,
    /// The further elevations people stand in it on (contracts 14.192).
    pub(super) storeys: Vec<u8>,
    pub(super) radius: i32,
    pub(super) sides: Option<crate::ir::TriggerBox>,
    /// The volume as placed, for who starts beside it.
    pub(super) object: crate::ir::PlacedObject,
    pub(super) first_flag: u32,
    /// The movers a block without a filter tells apart (contracts 14.60).
    pub(super) any: AnyMover,
    /// The local holding the game time of the last pass, when an
    /// `OnTrigger` block counts time.
    pub(super) last_pass: Option<u32>,
    /// Looks for the player after a map load only once he is where he
    /// arrives (contracts 14.109).
    pub(super) late: Option<Late>,
}

/// A volume that waits for the player's arrival (contracts 14.109): a map
/// load sets him down at the map's entrance, runs the entry and an update,
/// and only then moves him to where he arrives.
pub(super) struct Late {
    /// The local that counts the updates until he is there: 2 at the entry.
    local: u32,
    /// The arrival hexes that count as having been in the volume.
    passed: Vec<u32>,
}

/// In a pass of such a volume, in temporaries: whether the player is not
/// there yet, and whether this pass is the first after he came.
#[derive(Clone, Copy)]
pub(super) struct Coming {
    away: u32,
    now: u32,
}

/// The movers of a trigger volume's blocks without a filter: the player (the
/// filter's own flag), the people such a block names, each with a flag, and
/// everybody else with one between them.
pub(super) struct AnyMover {
    pub(super) named: Vec<FormKey>,
    /// The flag of the first of `named`; the others' follow, then everybody
    /// else's.
    pub(super) first_flag: u32,
}

/// What one mover did in a pass of a trigger volume, in temporaries.
pub(super) struct Seen {
    pub(super) mover: u32,
    pub(super) inside: u32,
    pub(super) entered: u32,
    pub(super) left: u32,
}

/// Moves whichever exit grid lies on `from` to `to`, on `elevation`.
fn move_grid(p: &mut Proc, elevation: u8, from: u32, to: u32) {
    let at = p.temp();
    // The eight exit-grid prototypes differ in their art alone.
    for pid in 0x0500_0010..=0x0500_0017 {
        let none = p.label();
        p.push_i(from as i32);
        p.push_i(i32::from(elevation));
        p.push_i(pid);
        p.host(hw::TILE_CONTAINS_PID_OBJ);
        p.store_local(at);
        p.branch_false(&none, |p| p.fetch_local(at));
        p.fetch_local(at);
        p.push_i(to as i32);
        p.push_i(i32::from(elevation));
        p.host_stmt(hw::MOVE_TO);
        p.place(&none);
    }
}

/// Whether a block adds up `GetSecondsPassed`.
fn counts_seconds(body: &[crate::ir::Stmt]) -> bool {
    let counts = |c: &&crate::ir::Call| matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "GetSecondsPassed");
    crate::ir::visit::calls_in_stmts(body).iter().any(counts)
}

/// Whether a volume's blocks move, hurt or kill the player or whoever comes
/// in: such a volume (a net under a scaffold, a trap) never counts for an
/// arrival (contracts 14.109).
fn moves_or_hurts_the_player(blocks: &[Block]) -> bool {
    use crate::ir::RefExpr;
    const DOES: [&str; 12] = [
        "MoveTo",
        "MoveToMarker",
        "MoveToMarkerWithFade",
        "SetPos",
        "Kill",
        "KillActor",
        "DamageActorValue",
        "DamageAV",
        "ModActorValue",
        "ModAV",
        "CastImmediateOnSelf",
        "PushActorAway",
    ];
    blocks
        .iter()
        .filter(|b| crate::numbering::is_trigger_event(&b.event))
        .flat_map(|b| crate::ir::visit::calls_in_stmts(&b.body))
        .any(|call| {
            let name = match &call.func {
                crate::ir::Func::Known(id) => id.name(),
                crate::ir::Func::Unsupported { name } => name.as_str(),
            };
            let him = |r: &RefExpr| matches!(r, RefExpr::Player | RefExpr::Action);
            DOES.contains(&name)
                && (call.on.as_ref().is_some_and(him)
                    || name == "PushActorAway"
                        && call
                            .args
                            .iter()
                            .any(|a| matches!(a, crate::ir::Expr::Ref(r) if him(r))))
        })
}

impl Gen<'_, '_> {
    pub(super) fn script_blocks(&self, script: Option<&SimId>) -> Vec<Block> {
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

    /// Runs the blocks of one event, one after the other.
    ///
    /// The source's `ShowMessage` does not wait for the answer, ours does: a
    /// box that several of the blocks open is asked for once, by the first
    /// that gets to it.
    pub(super) fn run_blocks(&mut self, p: &mut Proc, bodies: &[Vec<crate::ir::Stmt>]) {
        let saved = self.scope.section;
        self.scope.section = Some(Section::Scripts);
        let mut once = BTreeMap::new();
        for message in Self::boxes_of_several(bodies) {
            if self.ctx.message_readers.contains_key(&message) {
                let shown = p.temp();
                p.keep(shown);
                once.insert(message, shown);
            }
        }
        let outer = std::mem::replace(&mut self.scope.shown, once);
        for body in bodies {
            self.block(p, body);
            self.count_in(Section::Scripts, Outcome::Compiled, "block");
        }
        self.scope.shown = outer;
        self.scope.section = saved;
    }

    /// The messages more than one of `bodies` shows.
    fn boxes_of_several(bodies: &[Vec<crate::ir::Stmt>]) -> BTreeSet<SimId> {
        let mut seen = BTreeSet::new();
        let mut several = BTreeSet::new();
        for body in bodies {
            let shown: BTreeSet<SimId> = crate::ir::visit::calls_in_stmts(body)
                .into_iter()
                .filter(
                    |c| matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "ShowMessage"),
                )
                .filter_map(|c| match c.args.first() {
                    Some(crate::ir::Expr::Form(form)) => Some(SimId::of(SimKind::Message, form)),
                    _ => None,
                })
                .collect();
            several.extend(shown.intersection(&seen).cloned());
            seen.extend(shown);
        }
        several
    }

    /// Runs `OnHitWith [weapon]` blocks: unconditionally when no weapon is
    /// named, else gated on the attacker/user (`source_obj`, or `dude_obj`
    /// when `source_obj == 0`) carrying the weapon's PID.
    pub(super) fn run_hit_with_blocks(&mut self, p: &mut Proc, blocks: &[Block]) {
        for block in blocks {
            let Event::OnHitWith { weapon } = &block.event else {
                continue;
            };
            if self.scope.hit_weapon.is_some() {
                self.held_weapon_block(p, block, weapon.as_ref());
                continue;
            }
            if let Some(list) = weapon
                && let Some(members) = self.ctx.module.runtime.lists.get(list).cloned()
            {
                self.carried_list_block(p, block, &members);
                continue;
            }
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

    /// `L_SLOT` from the placed hex, on the first run (spec 5.8). With
    /// several placed references a presence copy finds its reference's slot
    /// the same way, by the hex the map stage put it on (no two people
    /// share one).
    fn find_slot(&mut self, p: &mut Proc) {
        let done = p.label();
        let several = self.several();
        let mut places: Vec<(u32, (u32, u32, u8))> = Vec::new();
        for (form, slot) in self.own_slots() {
            let Some(placed) = &slot.placed else {
                continue;
            };
            let own = (placed.map_number, placed.hex, placed.elevation);
            places.push((slot.k, own));
            if several {
                let copies = self.copy_places(&form).into_iter();
                places.extend(copies.filter(|c| *c != own).map(|c| (slot.k, c)));
            }
        }
        for (k, (map, hex, elevation)) in places {
            let next = p.label();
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
            self.set_local(p, locals::SLOT, k as i32);
            p.jump(&done);
            p.place(&next);
        }
        p.place(&done);
    }

    /// `r<k> = self_obj` for this instance's slot (spec 5.8, mobile).
    fn store_self(&mut self, p: &mut Proc) {
        let several = self.several();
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
            if several && !copies.is_empty() {
                // One of several references, with copies: an instance with
                // its slot is on its map or a copy's.
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(slot.k as i32);
                    p.binary("eq");
                });
                p.host(hw::SELF_OBJ);
                p.push_n(&name);
                p.core("store_external", 2, 0);
                p.place(&next);
                continue;
            }
            // On a map holding a presence copy of it (an actor of one
            // placement: the copy is its only instance there).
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
        self.store_made_self(p);
    }

    /// The shared procedures the program's statements asked for
    /// (`pending_procs`): the group appliers `grp_<n>`, the appliers of what
    /// opens a way `way_<n>`, the typed-item movers `rti_<code>[_<list>]`
    /// (`RemoveAllTypedItems`) and the stage setters `sst_<quest>_<stage>`
    /// (`SetStage`).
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
                if let Some(rest) = name.strip_prefix("rti_")
                    && let Some((code, spared)) = match rest.split_once('_') {
                        Some((c, l)) => c.parse::<i32>().ok().zip(l.parse().ok().map(Some)),
                        None => rest.parse::<i32>().ok().map(|c| (c, None)),
                    }
                {
                    let mut p = Proc::new(&name);
                    self.typed_items_body(&mut p, code, spared);
                    self.asm.add(p);
                    continue;
                }
                if name == super::drawn::ANIM_PROC {
                    let mut p = Proc::with_result(&name);
                    self.weapon_anim_body(&mut p);
                    self.asm.add(p);
                    continue;
                }
                if name == super::companions::HURT {
                    let mut p = Proc::new(&name);
                    self.hurt_body(&mut p);
                    self.asm.add(p);
                    continue;
                }
                if name == super::guns::LINE {
                    let mut p = Proc::with_result(&name);
                    self.gun_line_body(&mut p);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("mp_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::with_result(&name);
                    self.place_body(&mut p, n);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("boom_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::new(&name);
                    self.blast_body(&mut p, n, false, false);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("boomsite_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::new(&name);
                    self.site_body(&mut p, n);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("boomat_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::new(&name);
                    self.blast_body(&mut p, n, true, false);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("boomqu_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::new(&name);
                    self.blast_body(&mut p, n, true, true);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("mk_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::with_result(&name);
                    self.person_body(&mut p, n);
                    self.asm.add(p);
                    continue;
                }
                if let Some(n) = name.strip_prefix("way_").and_then(|n| n.parse().ok()) {
                    let mut p = Proc::new(&name);
                    self.way_body(&mut p, n);
                    self.asm.add(p);
                    continue;
                }
                if let Some((quest, stage)) = name
                    .strip_prefix("sst_")
                    .and_then(|n| n.split_once('_'))
                    .and_then(|(q, s)| Some((q.parse::<usize>().ok()?, s.parse::<i32>().ok()?)))
                {
                    let module = self.ctx.module;
                    if let Some(form) = module.quests.values().nth(quest).map(|q| q.id.form.clone())
                    {
                        let mut p = Proc::new(&name);
                        self.set_stage_body(&mut p, &form, &crate::ir::Expr::Int(stage));
                        self.asm.add(p);
                    }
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

    pub(super) fn init_guard(&mut self, p: &mut Proc, body: impl FnOnce(&mut Self, &mut Proc)) {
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
        self.asm.reserve_locals(locals::ENGINE);
        self.local_count = locals::CRITTER;
        if let Some(script) = &script {
            self.local_count = self.declare_script_locals(script, locals::CRITTER);
        }
        // Scripted conversations (`super::conversation`).
        self.declare_conversation_locals();
        // The timers of its ambient lines (`super::barks`).
        self.declare_bark_locals();
        self.declare_death_local();
        self.declare_side_local();
        self.declare_ended_locals();
        self.declare_help_local();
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
            g.dead_from_the_start(p);
        });
        self.store_self(&mut p);
        self.appearing(&mut p, |g, p| g.apply_self_groups(p));
        self.asm.add(p);

        // The package bus consumer and the presence move
        // (`crate::package_bus`).
        let bus = self.bus_procedure();
        let presence = !self.own_presences().is_empty();
        // An actor with presence copies judges where it belongs at map
        // entry by its own selection (spec 7.6).
        self.pick_procedure();

        self.stock_procedure();

        let game_mode = Self::blocks_of(&blocks, |e| *e == Event::GameMode);

        // map_enter_p_proc
        // A critter whose visibility its entry decides: its group state or
        // its presence rule. The first tick after the entry decides again
        // (`locals::ENTERED`).
        let reapply = self.has_self_groups() || presence || self.copied();
        let mut p = Proc::new("map_enter_p_proc");
        self.scope.temps.clear();
        self.store_self(&mut p);
        self.set_local(&mut p, locals::EVP, 1);
        self.talk_lets_go(&mut p);
        // The source runs no script of an unloaded cell, so the seconds a
        // `GameMode` block counts begin with the entry (contracts 14.215).
        if game_mode.iter().any(|b| counts_seconds(b)) {
            self.set_local_with(&mut p, locals::LAST_GM, |_, p| p.host(hw::GAME_TIME));
        }
        // Where a patrol over several maps has come to meanwhile.
        self.legs_step(&mut p, super::packages::Judged::Entering);
        self.round_step(&mut p);
        self.presence_check(&mut p, true);
        if bus {
            p.call_stmt("pk_bus");
        }
        self.appearing(&mut p, |g, p| {
            g.apply_self_groups(p);
            g.presence_rule(p, Judged::Entering);
        });
        if reapply {
            self.flag_bit(&mut p, locals::ENTERED, true);
        }
        let on_load = Self::blocks_of(&blocks, |e| *e == Event::OnLoad);
        // What gives or makes a thing waits, on a return, for the update.
        let waits = loads_and_makes(&blocks).then(|| self.entry_counter());
        self.load_blocks(&mut p, &on_load, waits);
        self.asm.add(p);
        self.loaded_procedure(&on_load, waits);

        // map_update_p_proc: a group switched while the player is on this
        // map (the scheduled map update, or `mod_request_map_update` after
        // an `Enable` or `Disable`, gap U) shows or hides this instance
        // without a new map entry, by the slot the entry selected.
        // Who goes with another joins here at the entry (contracts 14.201).
        let joins = self.goes_with_another();
        if self.has_self_groups() || joins || waits.is_some() {
            let mut p = Proc::new("map_update_p_proc");
            self.scope.temps.clear();
            self.store_self(&mut p);
            if joins {
                self.join_leader(&mut p);
            }
            if self.has_self_groups() {
                self.appearing(&mut p, |g, p| {
                    g.apply_self_groups(p);
                    g.presence_rule(p, Judged::Again);
                });
            }
            self.late_load_blocks(&mut p, waits);
            self.asm.add(p);
        }

        // The inactive state (`SetUnconscious`): only a program whose code
        // sets it tests it.
        let switches = |c: &crate::ir::Call| matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "SetUnconscious");
        // Another's code switches it: taken up by its own program.
        let switched =
            !self.is_body() && self.state_known(&None, crate::actor_state::UNCONSCIOUS_AV);
        let inactive_aware =
            switched || self.actor_calls(base, script.as_ref(), |_, c| switches(c));
        // `SayToDone` runs at the critter's next turn after a line its
        // `Say` floats (the line takes that long to say).
        let say_done = Self::say_done_blocks(&blocks);
        // Its lines are floated by its own `Say` or by another program's
        // request in its say mailbox (`X.SayTo`): a scene of two actors
        // answering each other is the second.
        self.say_done_live = !say_done.is_empty()
            && (self.actor_calls(base, script.as_ref(), |g, c| g.floats_topic(c))
                || self.say_requests_live(base));

        // talk_p_proc
        let activate = Self::blocks_of(&blocks, |e| *e == Event::OnActivate);
        // A greeting of the player opens this talk too, without the blocks.
        self.greet_mark = !activate.is_empty() && self.dialogue.is_some() && self.greets_player();
        let body = self.is_body();
        if self.some_body() && !activate.is_empty() {
            self.search_body(&activate);
        }
        if !body && (!activate.is_empty() || self.dialogue.is_some()) {
            let mut p = Proc::new("talk_p_proc");
            self.scope.temps.clear();
            self.no_talk_lying(&mut p);
            self.stock_traded(&mut p);
            let skip = p.label();
            let greeting = p.label();
            self.unless_destroyed(&mut p, &skip);
            self.skip_activation_for_greeting(&mut p, &greeting);
            if !activate.is_empty() {
                let flag = p.temp();
                self.scope.activation = Some(flag);
                self.scope.action_player = true;
                self.run_blocks(&mut p, &activate);
                self.scope.action_player = false;
                self.scope.activation = None;
                p.branch_false(&skip, |p| p.fetch_local(flag));
            }
            if self.greet_mark {
                p.place(&greeting);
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
        // Who left it there, when its script asks (contracts 14.142).
        let who = &self.ctx.module.activators;
        let named = mailbox && self.own_references().iter().any(|r| who.contains_key(r));
        if named {
            self.act_local = Some(self.local_count);
            self.act_code = Some(self.local_count + 1);
            self.local_count += 2;
        }
        // Lines other programs ask it to say (`runtime_state` say mailbox).
        let said = !body && self.say_requests_live(base);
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
        if named {
            self.scope.scripted_use = true;
            self.act_procedure(&activate);
            self.scope.scripted_use = false;
        }

        // critter_p_proc
        let has_runner = self.runner();
        let hostile = !body && (self.hostile() || self.faction_hostility_live());
        let combat_end = Self::blocks_of(&blocks, |e| *e == Event::OnCombatEnd);
        let fights = self.fights_on_call();
        if fights {
            self.fight_tick();
        }
        let meets = !body && self.meets_enemies();
        if meets {
            self.enemy_procs();
        }
        if has_runner
            || hostile
            || !game_mode.is_empty()
            || !combat_end.is_empty()
            || self.say_done_live
            || mailbox
            || said
            || presence
            || self.conversations_live()
            || self.barks_live()
            || reapply
            || self.shoots_on_call()
            || fights
            || self.doom_local.is_some()
            || self.help_local.is_some()
            || meets
            || switched
            || self.fallen().is_some()
        {
            self.lying_proc();
            let mut p = Proc::new("critter_p_proc");
            self.scope.temps.clear();
            self.unless_lying(&mut p);
            self.help_over(&mut p);
            self.drop_greet_mark(&mut p);
            self.stock_step(&mut p, false);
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
                self.appearing(&mut p, |g, p| {
                    g.apply_self_groups(p);
                    // By the slot the entry selected (no fresh selection).
                    g.first_tick = true;
                    g.presence_rule(p, Judged::Again);
                    g.first_tick = false;
                });
                self.stock_entered(&mut p);
                p.place(&skip);
            }
            if self.doom_local.is_some() {
                p.call_stmt("dk_tick");
                // What his script still does is the dispatcher's
                // (`codegen::afterlife`).
                Self::unless_dead(&mut p);
            } else if !body && self.some_body() {
                Self::unless_dead(&mut p);
            }
            if switched {
                self.take_up_switch(&mut p);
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
                        // An activation parent's may come later.
                        let child = g.mailbox_child(index);
                        if let Some(child) = &child {
                            let v = p.temp();
                            p.push_i(index as i32);
                            p.host(hw::GLOBAL_VAR);
                            p.store_local(v);
                            g.unless_due(p, child, v, &skip);
                        }
                        let by = g.mailbox_of(index).map(|id| id.form.clone());
                        if let Some(by) = by.filter(|_| named) {
                            g.act_by_name(p, &by, index);
                        } else {
                            g.set_global(p, index, 0);
                            p.call_stmt("use_p_proc");
                        }
                        if let Some(child) = &child {
                            g.end_wave(p, child);
                        }
                        p.place(&skip);
                    },
                    |_, _| {},
                );
            }
            // An attack a line asked for in a talk.
            if fights {
                p.call_stmt(super::fights::TICK);
            }
            if said {
                self.say_requests_tick(&mut p, base);
            }
            self.say_done_tick(&mut p, &say_done);
            let awake = inactive_aware.then(|| p.label());
            // A script that switches its actor off has had its first pass
            // before he attacks or takes up a package (14.176).
            let switches_itself = crate::ir::visit::calls_in_stmts(&game_mode.concat())
                .iter()
                .any(|c| {
                    switches(c)
                        && matches!(c.on, None | Some(crate::ir::RefExpr::SelfRef))
                        && c.args.first() != Some(&crate::ir::Expr::Int(0))
                });
            if let Some(awake) = &awake
                && (hostile || has_runner || meets)
            {
                // Inactive: no package and no attack until woken.
                p.branch_false(awake, |p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::INACTIVE);
                    p.binary("band");
                    p.unary("not");
                });
                if switches_itself {
                    p.branch_false(awake, |p| {
                        p.push_i(locals::FLAGS as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(locals::PASSED);
                        p.binary("band");
                    });
                }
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
                self.unless_here(&mut p, &quiet);
                self.faction_hostile_tick(&mut p);
                p.place(&quiet);
            }
            if meets {
                p.call_stmt(super::enemies::TICK);
            }
            // A shot a script asked for comes before the packages.
            let shooting = p.label();
            self.shot_tick(&mut p, &shooting);
            if has_runner {
                p.call_stmt("pk_tick");
            }
            p.place(&shooting);
            self.conversation_tick(&mut p);
            if self.barks_live() {
                p.call_stmt("bk_tick");
            }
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
                let skip = p.label();
                self.unless_running(&mut p, &skip);
                // At most once per 10 ticks (spec 5.6).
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
                if switches_itself {
                    self.set_local_with(&mut p, locals::FLAGS, |_, p| {
                        p.push_i(locals::FLAGS as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(locals::PASSED);
                        p.binary("bor");
                    });
                }
                self.scope.seconds = Some(seconds);
                self.run_blocks(&mut p, &game_mode);
                self.scope.seconds = None;
                p.place(&skip);
            }
            self.asm.add(p);
        }

        self.conversation_procs();
        self.points_procedure();
        self.bark_procs();

        // combat_p_proc
        let start_combat = Self::blocks_of(&blocks, |e| *e == Event::OnStartCombat);
        if !body
            && (!start_combat.is_empty()
                || !combat_end.is_empty()
                || self.barks_in_fight()
                || self.speaks_in_fight()
                || self.help_local.is_some()
                || self.takes_back_doing()
                || self.guard_may_turn()
                || meets
                || inactive_aware)
        {
            let mut p = Proc::new("combat_p_proc");
            self.scope.temps.clear();
            if self.doom_local.is_some() {
                p.call_stmt("dk_tick");
            }
            self.turned_enemy(&mut p);
            self.take_back_doing(&mut p);
            if inactive_aware {
                self.leave_while_inactive(&mut p, switched);
            }
            self.help_fight(&mut p);
            if meets {
                p.call_stmt(super::enemies::TURN);
            }
            if self.barks_in_fight() {
                self.bark_turn(&mut p);
            }
            if self.speaks_in_fight() {
                p.call_stmt(super::fights::SPEAK);
            }
            let skip = p.label();
            // The script's own blocks, when it has some.
            if start_combat.is_empty() && combat_end.is_empty() {
                p.jump(&skip);
            }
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
            if self.speaks_in_fight() {
                self.speak_proc();
            }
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
        // Every instance of an actor of one reference with presence copies
        // is that reference: whichever dies sets the shared dead global
        // (spec 7.6), a reference no code names (no slot) included. With
        // several, the instance's slot tells whose it sets.
        let copied = self.copied() && !self.several();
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
        let marks = counter.is_some() || !dead.is_empty();
        let mark = |g: &mut Self, p: &mut Proc| {
            for (k, flag) in dead {
                let skip = p.label();
                if !copied {
                    p.branch_false(&skip, |p| {
                        p.push_i(locals::SLOT as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(k as i32);
                        p.binary("eq");
                    });
                }
                g.set_global(p, flag, 1);
                p.place(&skip);
            }
            if let Some(count) = counter {
                g.set_global_with(p, count, |gw, p| {
                    gw.get_global(p, count);
                    p.push_i(1);
                    p.binary("add");
                });
            }
        };
        let doom = self.doom_local;
        if !body && (!death.is_empty() || marks || self.barks_death() || doom.is_some()) {
            let mut p = Proc::new("destroy_p_proc");
            self.scope.temps.clear();
            let end = p.label();
            if let Some(doom) = doom {
                // A death by script has run, or is marked and counted.
                Self::when_died(&mut p, &end);
                let marked = p.label();
                p.branch_false(&marked, |p| {
                    self.get_local(p, doom);
                    p.unary("not");
                });
                p.call_stmt("dk_mark");
                p.place(&marked);
                self.flag_bit(&mut p, locals::DIED, true);
                self.bark_death(&mut p);
                self.death_blocks(&mut p, &blocks);
                p.place(&end);
                self.asm.add(p);
                self.death_procs(&blocks, mark);
            } else {
                mark(self, &mut p);
                self.bark_death(&mut p);
                self.death_blocks(&mut p, &blocks);
                self.asm.add(p);
            }
        }
        self.person_timer(&blocks, body);

        // damage_p_proc
        let hit = Self::blocks_of(&blocks, |e| matches!(e, Event::OnHit { .. }));
        let has_hit_with = blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnHitWith { .. }));
        if !body
            && (!hit.is_empty()
                || has_hit_with
                || self.barks_hit()
                || self.help_local.is_some()
                || meets)
        {
            let mut p = Proc::new("damage_p_proc");
            self.scope.temps.clear();
            self.help_hit(&mut p);
            self.enemy_hit(&mut p);
            self.bark_hit(&mut p);
            self.hit_blocks(&mut p, &blocks);
            self.run_hit_with_blocks(&mut p, &blocks);
            self.die_if_doomed(&mut p);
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

    /// What another's `SetUnconscious` left for this actor: the inactive
    /// bit set, or cleared with the packages looked at anew; taken once.
    fn take_up_switch(&mut self, p: &mut Proc) {
        self.with_state(
            p,
            &None,
            crate::actor_state::UNCONSCIOUS_AV,
            |g, p, index| {
                let none = p.label();
                p.branch_false(&none, |p| {
                    p.push_i(index as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(crate::actor_state::IS_OFF);
                    p.binary("mod");
                });
                let wake = p.label();
                let taken = p.label();
                p.branch_false(&wake, |p| {
                    p.push_i(index as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(crate::actor_state::IS_OFF);
                    p.binary("mod");
                    p.push_i(crate::actor_state::SLEEP);
                    p.binary("eq");
                });
                g.set_local_with(p, locals::FLAGS, |_, p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::INACTIVE);
                    p.binary("bor");
                });
                p.jump(&taken);
                p.place(&wake);
                g.clear_local_bit(p, locals::FLAGS, locals::INACTIVE);
                g.set_local(p, locals::EVP, 1);
                p.place(&taken);
                p.place(&none);
                // What he is now, for whoever asks.
                g.set_global_with(p, index, |_, p| {
                    p.push_i(locals::FLAGS as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(locals::INACTIVE);
                    p.binary("band");
                    p.push_i(0);
                    p.binary("ne");
                    p.push_i(crate::actor_state::IS_OFF);
                    p.binary("mul");
                });
            },
            |_, _| {},
        );
    }

    /// An inactive actor whose turn comes in a fight leaves it: the turn is
    /// not taken, and a change of floor ends his part in the fight (the
    /// engine's rule for `move_to`); back at once, on his own hex.
    fn leave_while_inactive(&mut self, p: &mut Proc, switched: bool) {
        let stays = p.label();
        p.branch_false(&stays, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(4);
            p.binary("eq");
        });
        if switched {
            self.take_up_switch(p);
        }
        p.branch_false(&stays, |p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::INACTIVE);
            p.binary("band");
        });
        p.host(hw::SCRIPT_OVERRIDES);
        Self::leave_fight(p, |p| p.host(hw::SELF_OBJ));
        p.place(&stays);
    }

    /// Takes the critter `who` pushes out of the fight: to another storey and
    /// back, which the engine takes for leaving (SPEC-005, `move_to`). It is
    /// on the list no more, and nobody has it for his enemy.
    pub(super) fn leave_fight(p: &mut Proc, who: impl Fn(&mut Proc)) {
        let floor = p.temp();
        who(p);
        p.host(hw::ELEVATION);
        p.store_local(floor);
        let hex = p.temp();
        who(p);
        p.host(hw::TILE_NUM);
        p.store_local(hex);
        for other in [true, false] {
            who(p);
            p.fetch_local(hex);
            p.fetch_local(floor);
            if other {
                p.push_i(1);
                p.binary("add");
                p.push_i(3);
                p.binary("mod");
            }
            p.host_stmt(hw::MOVE_TO);
        }
    }

    fn clear_local_bit(&mut self, p: &mut Proc, slot: u32, mask: i32) {
        self.set_local_with(p, slot, |_, p| {
            p.push_i(slot as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(!mask);
            p.binary("band");
        });
    }

    /// The `SayToDone` blocks of a script, with the topic each names.
    fn say_done_blocks(
        blocks: &[crate::ir::Block],
    ) -> Vec<(Option<FormKey>, Vec<crate::ir::Stmt>)> {
        blocks
            .iter()
            .filter_map(|b| match &b.event {
                Event::SayToDone(topic) => Some((topic.clone(), b.body.clone())),
                _ => None,
            })
            .collect()
    }

    /// The program's `SayToDone` blocks, on its tick after a floated line
    /// (`fl_<t>` marks it in the flags local).
    fn say_done_tick(
        &mut self,
        p: &mut Proc,
        say_done: &[(Option<FormKey>, Vec<crate::ir::Stmt>)],
    ) {
        if !self.say_done_live {
            return;
        }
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
        self.set_local_with(p, locals::FLAGS, |_, p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i((locals::SAID_TOPIC_UNIT - 1) & !locals::SAY_DONE);
            p.binary("band");
        });
        for (topic, body) in say_done {
            match topic {
                None => self.run_blocks(p, std::slice::from_ref(body)),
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
                    self.run_blocks(p, std::slice::from_ref(body));
                    p.place(&next);
                }
            }
        }
        p.place(&skip);
    }

    /// Scales a drinking activator's source health and radiation through
    /// `emit::rebalance::aid_spec` so water and aid share one rule
    /// (contracts 14.170). Returns `(hp_gain, rad_gain)` where positive
    /// `rad_gain` calls `radiation_inc` and negative calls `radiation_dec`.
    fn water_amounts(&self, effect: crate::effects::WaterEffect) -> Option<(i32, i32)> {
        let aid = emit::rebalance::SourceAid {
            health: effect.health,
            radiation: effect.radiation,
            ..emit::rebalance::SourceAid::default()
        };
        let mut table = emit::rebalance::Rebalance::default();
        table.aid.health_scale = self.ctx.facts.health.aid_health;
        table.aid.radiation_scale = self.ctx.facts.health.rads;
        let spec = emit::rebalance::aid_spec(&aid, &table);
        let mut hp = 0;
        let mut rad = 0;
        for (slot, &amount) in spec.slots.iter().zip(&spec.immediate) {
            match *slot {
                emit::items::DrugStat::Stat(emit::items::drug_stat::CURRENT_HP) => {
                    hp += amount;
                }
                emit::items::DrugStat::Stat(emit::items::drug_stat::RADIATION) => {
                    rad += amount;
                }
                _ => {}
            }
        }
        (hp != 0 || rad != 0).then_some((hp, rad))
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
        let hits = self.hit_use(base, &blocks, !activate.is_empty());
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
        self.act_code = None;
        let who = &self.ctx.module.activators;
        if self.act_local.is_some() && mailboxes.iter().any(|m| who.contains_key(&m.reference)) {
            self.act_code = Some(self.local_count);
            self.local_count += 1;
        }
        // The player's step up to one of its doors, when they have a lock.
        self.step_local = None;
        if lock.is_some() && self.own_gates().iter().any(|(_, _, _, gate)| gate.by_step) {
            self.step_local = Some(self.local_count);
            self.local_count += 1;
        }
        // Doors that keep their open state (`super::activation`).
        let doors = self.keeps_doors();
        // The damage of a thing that breaks (`super::destruction`).
        self.damage = self.keeps_damage();
        self.destroyed = self.keeps_destroyed().then(|| {
            self.local_count += 1;
            self.local_count - 1
        });
        let wears = self.damage.is_some() && self.damage_ticks(&blocks);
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
        // The lines other programs ask it to say (its say mailbox), read on
        // its tick as an actor's are, and its `SayToDone` blocks after a
        // line it floats.
        let said = self.dialogue.is_some() && self.say_requests_live(base);
        let say_done = Self::say_done_blocks(&blocks);
        self.say_done_live = !say_done.is_empty()
            && (said
                || blocks.iter().any(|b| {
                    crate::ir::visit::calls_in_stmts(&b.body)
                        .iter()
                        .any(|c| self.floats_topic(c))
                }));
        // A door that holds the player (`super::gates`).
        let gate = self.has_gate();
        let ticks = !game_mode.is_empty()
            || !mailboxes.is_empty()
            || said
            || self.say_done_live
            || wears
            || gate;
        if ticks {
            self.tick_local = Some(self.local_count);
            self.local_count += 1;
        }

        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);

        let on_load = Self::blocks_of(&blocks, |e| *e == Event::OnLoad);
        // What gives or makes a thing waits, on a return, for the update.
        let waits = loads_and_makes(&blocks).then(|| self.entry_counter());
        if !on_load.is_empty() || ticks || doors {
            let mut p = Proc::new("map_enter_p_proc");
            self.scope.temps.clear();
            if doors {
                self.apply_own_doors(&mut p);
            }
            if gate {
                p.call_stmt(super::gates::GATE_PROC);
            }
            self.load_blocks(&mut p, &on_load, waits);
            self.arm_tick(&mut p);
            self.asm.add(p);
            self.loaded_procedure(&on_load, waits);
        }
        if !mailboxes.is_empty() || ticks || waits.is_some() {
            // Whoever activates it asks for this update: the timer below
            // stands still in a fight.
            let mut p = Proc::new("map_update_p_proc");
            self.scope.temps.clear();
            self.read_mailboxes(&mut p, &mailboxes);
            self.late_load_blocks(&mut p, waits);
            if ticks {
                // A tick lost while the program waited comes back.
                self.arm_tick(&mut p);
            }
            self.asm.add(p);
        }
        let trodden = self.trodden();
        if trodden.is_some() && !ticks {
            let mut p = Proc::new("timed_event_p_proc");
            self.scope.temps.clear();
            let end = p.label();
            self.when_trodden(&mut p, &end);
            p.place(&end);
            self.asm.add(p);
        }
        if let Some(reach) = trodden {
            self.tread_procedure(&blocks, reach);
        }
        if ticks {
            let mut p = Proc::new("timed_event_p_proc");
            self.scope.temps.clear();
            let skip = p.label();
            if trodden.is_some() {
                self.when_trodden(&mut p, &skip);
            }
            self.unless_tick_due(&mut p, &skip);
            self.read_mailboxes(&mut p, &mailboxes);
            if gate {
                p.call_stmt(super::gates::GATE_PROC);
            }
            if wears {
                self.damage_tick(&mut p, &blocks);
            }
            // Before the request: a line is done one tick after it began.
            self.say_done_tick(&mut p, &say_done);
            if said {
                self.say_requests_tick(&mut p, base);
            }
            self.scope.seconds = None;
            self.scope.seconds_const = 1.0;
            self.run_blocks(&mut p, &game_mode);
            self.arm_tick(&mut p);
            p.place(&skip);
            self.asm.add(p);
        }

        self.damage_procedure();
        self.gate_procedure();
        let destroyed = self.may_be_destroyed();
        let talks = self.dialogue.clone();
        let has_hit_with = blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnHitWith { .. }));
        // Activation parents and children (`crate::activation_parents`).
        let linked = self.is_linked();
        // Unscripted water activator (`ACTI` `WNAM`, contracts 14.170): uses
        // the exact same `emit::rebalance::aid_spec` scaling as food/drink.
        let water = if script.is_none() && activate.is_empty() && talks.is_none() && !doors {
            self.ctx
                .module
                .water_sources
                .get(base)
                .and_then(|effect| self.water_amounts(*effect))
        } else {
            None
        };
        if lock.is_some()
            || !activate.is_empty()
            || talks.is_some()
            || hits.is_some()
            || linked
            || destroyed
            || water.is_some()
        {
            let mut p = Proc::new("use_p_proc");
            self.scope.temps.clear();
            let refused = p.label();
            // Before the destroyed refusal: a thing shot at may be one the
            // player cannot take or use.
            if let Some(hits) = &hits {
                self.hit_by_use(&mut p, &blocks, hits, &refused);
            }
            if destroyed {
                self.refuse_destroyed(&mut p, &refused);
            }
            if linked {
                self.refuse_hand(&mut p, &refused);
            }
            if self.talks_as_object() {
                // The engine opens no talk in a fight: a talking activator
                // does nothing then, so its blocks' "once" is not spent.
                p.branch_false(&refused, |p| {
                    p.host(hw::COMBAT_IS_INITIALIZED);
                    p.unary("not");
                });
            }
            if let Some((_, key)) = lock {
                self.lock_use(&mut p, key);
            }
            if linked && activate.is_empty() {
                self.use_plain_parent(&mut p, lock.is_some());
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
                if self.runs_bed() {
                    let skip = p.label();
                    p.branch_false(&skip, |p| p.fetch_local(flag));
                    self.sleep_default(&mut p);
                    p.place(&skip);
                }
                self.hand_leads_through(&mut p, flag, &refused);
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
                } else if doors {
                    p.jump(&refused);
                    p.place(&skip);
                    self.own_door_used(&mut p);
                } else {
                    p.place(&skip);
                }
            } else if let Some(plan) = &talks {
                p.host(hw::SCRIPT_OVERRIDES);
                self.talk(&mut p, plan);
            } else if doors {
                self.own_door_used(&mut p);
            } else if let Some((hp, rad)) = water {
                p.host(hw::SCRIPT_OVERRIDES);
                if hp != 0 {
                    p.host(hw::SOURCE_OBJ);
                    p.push_i(hp);
                    p.host_stmt(hw::CRITTER_HEAL);
                }
                if rad > 0 {
                    p.host(hw::DUDE_OBJ);
                    p.push_i(rad);
                    p.host_stmt(super::runtime::words::RADIATION_INC);
                } else if rad < 0 {
                    p.host(hw::DUDE_OBJ);
                    p.push_i(-rad);
                    p.host_stmt(super::runtime::words::RADIATION_DEC);
                }
            }
            p.place(&refused);
            self.asm.add(p);
            if !activate.is_empty() && self.runs_bed() {
                self.sleep_procedure();
            }
        }
        // A click on an item on the map is a pickup, never its use.
        if self.is_item(base) && (hits.is_some() || destroyed) {
            let mut p = Proc::new("pickup_p_proc");
            self.scope.temps.clear();
            let end = p.label();
            if let Some(hits) = &hits {
                self.hit_by_use(&mut p, &blocks, hits, &end);
            }
            if destroyed {
                self.refuse_destroyed(&mut p, &end);
            }
            p.place(&end);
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
        self.act_procedure(&activate);
        if let Some((level, _)) = lock {
            let mut p = Proc::new("use_skill_on_p_proc");
            self.scope.temps.clear();
            let refused = p.label();
            if destroyed {
                self.refuse_destroyed(&mut p, &refused);
            }
            self.lock_skill(&mut p, *level);
            p.place(&refused);
            self.asm.add(p);
        }
        let death = Self::blocks_of(&blocks, |e| matches!(e, Event::OnDeath { .. }));
        if !death.is_empty() {
            let mut p = Proc::new("destroy_p_proc");
            self.scope.temps.clear();
            self.death_blocks(&mut p, &blocks);
            self.asm.add(p);
        }
        let hit = Self::blocks_of(&blocks, |e| matches!(e, Event::OnHit { .. }));
        if !hit.is_empty() || has_hit_with {
            let mut p = Proc::new("damage_p_proc");
            self.scope.temps.clear();
            self.hit_blocks(&mut p, &blocks);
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
        let says = self.say_done_live;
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
                ) || (trodden.is_some() && crate::numbering::is_trigger_event(e))
                    || (wears && matches!(e, Event::OnDestructionStageChange { .. }))
                    || (says && matches!(e, Event::SayToDone(_)))
                    || (watched && crate::item_events::is_item_event(e))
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
    /// A block with no filter runs for any mover stepping; looked for are the
    /// player and the people it asks for by name (contracts 14.60).
    ///
    /// With `storey` it is the watchman of a further elevation of the volume
    /// (contracts 14.192): it runs none of the script and only asks for a map
    /// update when somebody the blocks wait for goes in or out there, and in
    /// that update the volume's own program sees them.
    pub fn trigger_program(&mut self, reference: &FormKey, storey: Option<u8>) {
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
        let (filters, named) = self.movers(&blocks);
        let first_flag = self.local_count;
        self.local_count += filters.len() as u32;
        // An `OnTrigger` block that counts time (`GetSecondsPassed`) has the
        // time of the volume's last pass in a local of its own: a `GameMode`
        // block's `L_LAST_GM` runs on map updates only.
        let counts_time = blocks
            .iter()
            .any(|b| matches!(b.event, Event::OnTrigger { .. }) && counts_seconds(&b.body));
        let last_pass = (counts_time && storey.is_none()).then(|| {
            self.local_count += 1;
            self.local_count - 1
        });
        let any = AnyMover {
            named,
            first_flag: self.local_count,
        };
        if filters.contains(&None) {
            self.local_count += any.named.len() as u32 + 1;
        }
        if let (Some(storey), Some(object)) = (storey, &object) {
            let volume = TriggerVolume {
                reference: reference.clone(),
                map: object.map.clone(),
                hex: object.hex as i32,
                elevation: i32::from(storey),
                storeys: Vec::new(),
                radius: object.trigger.unwrap_or(0) as i32,
                sides: object.trigger_box,
                object: object.clone(),
                first_flag,
                any,
                last_pass,
                late: None,
            };
            self.storey_watch(&volume, &filters);
            return;
        }

        // What other scripts activate it for (contracts 14.142).
        let mailboxes = self.own_mailboxes();
        let activate = Self::blocks_of(&blocks, |e| *e == Event::OnActivate);
        if !activate.is_empty() && !mailboxes.is_empty() {
            self.act_local = Some(self.local_count);
            self.local_count += 1;
            if self.ctx.module.activators.contains_key(reference) {
                self.act_code = Some(self.local_count);
                self.local_count += 1;
            }
        }

        // Its `OnLoad` blocks (contracts 14.149), and, where a script can
        // switch the volume, whether they have run since it came up.
        let on_load = Self::blocks_of(&blocks, |e| *e == Event::OnLoad);
        let comes_up = !on_load.is_empty() && !self.memberships(reference).is_empty();
        let up = comes_up.then(|| {
            self.local_count += 1;
            self.local_count - 1
        });

        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);

        if let Some(object) = object.filter(|o| o.trigger.is_some()) {
            let player = filters
                .iter()
                .any(|f| matches!(f, None | Some(crate::ir::RefExpr::Player)));
            let passed = if player && !moves_or_hurts_the_player(&blocks) {
                object.trigger_passed.clone()
            } else {
                Vec::new()
            };
            let late = (!passed.is_empty()).then(|| {
                self.local_count += 1;
                Late {
                    local: self.local_count - 1,
                    passed,
                }
            });
            let volume = TriggerVolume {
                reference: reference.clone(),
                map: object.map.clone(),
                hex: object.hex as i32,
                elevation: i32::from(object.elevation),
                storeys: object.trigger_storeys.clone(),
                radius: object.trigger.unwrap_or(0) as i32,
                sides: object.trigger_box,
                object: object.clone(),
                first_flag,
                any,
                last_pass,
                late,
            };
            let game_mode = Self::blocks_of(&blocks, |e| *e == Event::GameMode);
            // What gives or makes a thing waits, on a return, for the update.
            let counter = (looks_and_makes(&blocks) || loads_and_makes(&blocks))
                .then(|| self.entry_counter());
            for (name, look) in [
                ("spatial_p_proc", false),
                ("map_enter_p_proc", true),
                ("map_update_p_proc", true),
            ] {
                let mut p = Proc::new(name);
                self.scope.temps.clear();
                let entry = name == "map_enter_p_proc";
                let wait = p.label();
                let counter = counter.filter(|_| look);
                let mut coming = None;
                if let Some(counter) = counter {
                    // Whoever has just arrived is counted in any case.
                    coming = volume
                        .late
                        .as_ref()
                        .map(|late| self.count_to_arrival(&mut p, late, entry));
                    if entry {
                        self.first_entry_or(&mut p, counter, &wait);
                    } else {
                        let now = self.update_after_entry(&mut p, counter, &wait);
                        if !on_load.is_empty() {
                            let other = p.label();
                            p.branch_false(&other, |p| p.fetch_local(now));
                            self.volume_loads(&mut p, reference, &on_load, up, true);
                            p.place(&other);
                        }
                    }
                }
                if look {
                    self.volume_loads(&mut p, reference, &on_load, up, entry);
                }
                if name == "map_update_p_proc" && self.act_local.is_some() {
                    self.read_mailboxes(&mut p, &mailboxes);
                }
                if counter.is_none() {
                    coming = volume
                        .late
                        .as_ref()
                        .filter(|_| look)
                        .map(|late| self.count_to_arrival(&mut p, late, entry));
                }
                self.trigger_body(&mut p, &volume, &filters, &blocks, look, coming);
                p.place(&wait);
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
        self.act_procedure(&activate);
        let activated = self.act_local.is_some();
        self.drop_blocks(
            &blocks,
            |e| {
                crate::numbering::is_trigger_event(e)
                    || matches!(e, Event::GameMode | Event::OnLoad)
                    || activated && *e == Event::OnActivate
            },
            "not run by a trigger volume's spatial script (it has no object)",
        );
    }

    /// A trigger volume's `OnLoad` blocks (contracts 14.149): at each map
    /// entry, before anybody is looked for, as an object's; a hidden volume
    /// runs none, and runs them when a script switches it on while its map
    /// is there (the local `up` says that they have run since it came up).
    fn volume_loads(
        &mut self,
        p: &mut Proc,
        reference: &FormKey,
        on_load: &[Vec<crate::ir::Stmt>],
        up: Option<u32>,
        entry: bool,
    ) {
        if on_load.is_empty() || up.is_none() && !entry {
            return;
        }
        let end = p.label();
        if let Some(up) = up {
            if entry {
                self.set_local(p, up, 0);
            }
            let list = self.memberships(reference);
            let shown = p.label();
            let hidden = p.temp();
            if self.push_hidden(p, &list) {
                p.store_local(hidden);
                p.branch_false(&shown, |p| p.fetch_local(hidden));
                self.set_local(p, up, 0);
                p.jump(&end);
            }
            p.place(&shown);
            p.branch_false(&end, |p| {
                self.get_local(p, up);
                p.unary("not");
            });
            self.set_local(p, up, 1);
        }
        self.run_blocks(p, on_load);
        p.place(&end);
    }

    /// `act_p`: a scripted activation runs the `OnActivate` blocks with the
    /// stored actor as the action reference, then, after an `Activate`
    /// there, the default action.
    fn act_procedure(&mut self, activate: &[Vec<crate::ir::Stmt>]) {
        let Some(slot) = self.act_local else {
            return;
        };
        let mut p = Proc::new(super::activation::ACT_PROC);
        self.scope.temps.clear();
        let flag = p.temp();
        self.scope.activation = Some(flag);
        self.scope.action_local = Some(slot);
        self.scope.action_code = self.act_code;
        self.run_blocks(&mut p, activate);
        self.scope.activation = None;
        self.scope.action_local = None;
        self.scope.action_code = None;
        if self.actor.is_none() {
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(flag));
            self.default_activation(&mut p, |g, p| g.get_local(p, slot));
            p.place(&skip);
        }
        self.asm.add(p);
    }

    /// The procedures of a further storey's watchman: whoever comes or goes
    /// by a step is told on, and the looks at map entry and update keep its
    /// flags right (somebody set down there, or gone without a step).
    fn storey_watch(&mut self, volume: &TriggerVolume, filters: &[Option<crate::ir::RefExpr>]) {
        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);
        for (name, look) in [
            ("spatial_p_proc", false),
            ("map_enter_p_proc", true),
            ("map_update_p_proc", true),
        ] {
            let mut p = Proc::new(name);
            self.scope.temps.clear();
            for (i, filter) in filters.iter().enumerate() {
                let flag = volume.first_flag + i as u32;
                let mark = p.mark_all();
                let seen = self.watch(&mut p, volume, filter, flag, look, None);
                if !look {
                    let same = p.label();
                    p.branch_false(&same, |p| {
                        p.fetch_local(seen.entered);
                        p.fetch_local(seen.left);
                        p.binary("bor");
                    });
                    p.host(hw::MOD_REQUEST_MAP_UPDATE);
                    p.pop();
                    p.place(&same);
                }
                self.free_alternative(&mut p, mark);
            }
            if look && filters.contains(&None) {
                for (n, form) in volume.any.named.iter().enumerate() {
                    let mark = p.mark_all();
                    let who = Some(crate::ir::RefExpr::Placed(form.clone()));
                    let flag = volume.any.first_flag + n as u32;
                    self.watch(&mut p, volume, &who, flag, true, None);
                    self.free_alternative(&mut p, mark);
                }
            }
            self.asm.add(p);
        }
    }

    /// The filters of the trigger blocks, each once, and the people those
    /// without one ask for by name (contracts 14.60).
    pub(super) fn movers(
        &self,
        blocks: &[Block],
    ) -> (Vec<Option<crate::ir::RefExpr>>, Vec<FormKey>) {
        let mut filters: Vec<Option<crate::ir::RefExpr>> = Vec::new();
        for block in blocks {
            if let Event::OnTrigger { by }
            | Event::OnTriggerEnter { by }
            | Event::OnTriggerLeave { by } = &block.event
                && !filters.contains(by)
            {
                filters.push(by.clone());
            }
        }
        let named = crate::numbering::trigger_names(blocks)
            .into_iter()
            .filter(|form| {
                let mut placed = self.ctx.facts.placement.of_reference(form);
                placed.any(|o| o.kind == PlacedKind::Critter)
            })
            .collect();
        (filters, named)
    }

    /// Jumps to `end` when a rule of its groups hides `reference`.
    pub(super) fn unless_switched_off(&mut self, p: &mut Proc, reference: &FormKey, end: &str) {
        let list = self.memberships(reference);
        let hidden = p.temp();
        p.keep(hidden);
        if self.push_hidden(p, &list) {
            p.store_local(hidden);
            p.branch_false(end, |p| {
                p.fetch_local(hidden);
                p.unary("not");
            });
        }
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
        coming: Option<Coming>,
    ) {
        let end = p.label();
        self.unless_switched_off(p, &volume.reference, &end);
        let seen: Vec<Seen> = filters
            .iter()
            .enumerate()
            .map(|(i, filter)| {
                let flag = volume.first_flag + i as u32;
                self.watch(p, volume, filter, flag, look, coming)
            })
            .collect();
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
            let by = match &block.event {
                Event::OnTrigger { by }
                | Event::OnTriggerEnter { by }
                | Event::OnTriggerLeave { by } => by,
                _ => continue,
            };
            let i = filters.iter().position(|f| f == by).unwrap_or(0);
            self.trigger_block(p, block, &seen[i], since, look);
        }
        // Whom a block without a filter names: a mover of his own, looked
        // for as a filter's is.
        if look && filters.contains(&None) {
            for (n, form) in volume.any.named.iter().enumerate() {
                let mark = p.mark_all();
                let who = Some(crate::ir::RefExpr::Placed(form.clone()));
                let flag = volume.any.first_flag + n as u32;
                let seen = self.watch(p, volume, &who, flag, true, None);
                for block in blocks {
                    if let Event::OnTrigger { by: None }
                    | Event::OnTriggerEnter { by: None }
                    | Event::OnTriggerLeave { by: None } = &block.event
                    {
                        self.trigger_block(p, block, &seen, since, true);
                    }
                }
                self.free_alternative(p, mark);
            }
        }
        p.place(&end);
    }

    /// One block of a trigger volume, run when its mover did what it waits
    /// for. When he was looked for, he is the action reference.
    fn trigger_block(
        &mut self,
        p: &mut Proc,
        block: &Block,
        seen: &Seen,
        since: Option<u32>,
        look: bool,
    ) {
        let gate = match &block.event {
            Event::OnTrigger { .. } => seen.inside,
            Event::OnTriggerEnter { .. } => seen.entered,
            _ => seen.left,
        };
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(gate));
        if let (Some(since), Event::OnTrigger { .. }) = (since, &block.event) {
            // The time before the mover came in does not count.
            let seconds = p.temp();
            p.keep(seconds);
            p.fetch_local(since);
            p.store_local(seconds);
            let stayed = p.label();
            p.branch_false(&stayed, |p| p.fetch_local(seen.entered));
            p.push_f(0.0);
            p.store_local(seconds);
            p.place(&stayed);
            self.scope.seconds = Some(seconds);
        }
        self.scope.action_mover = look.then_some(seen.mover);
        self.run_blocks(p, std::slice::from_ref(&block.body));
        self.scope.action_mover = None;
        self.scope.seconds = None;
        p.place(&skip);
    }

    /// Whether the mover of `filter` is inside the volume, has entered and
    /// has left, and the update of his flag: whoever stepped (`look`
    /// false), or the one looked for.
    pub(super) fn watch(
        &mut self,
        p: &mut Proc,
        volume: &TriggerVolume,
        filter: &Option<crate::ir::RefExpr>,
        flag: u32,
        look: bool,
        coming: Option<Coming>,
    ) -> Seen {
        let coming = coming.filter(|_| matches!(filter, None | Some(crate::ir::RefExpr::Player)));
        let mover = p.temp();
        p.keep(mover);
        let matched = p.temp();
        p.keep(matched);
        // What the search and the tests take below is free again: a volume
        // that names a dozen actors has no room for it (160 values a frame).
        let scratch = p.mark();
        if look {
            self.push_looked_for(p, volume, filter);
            p.store_local(mover);
            p.fetch_local(mover);
            p.push_i(0);
            p.binary("ne");
            if let Some(coming) = coming {
                // Not there yet: he neither enters nor leaves.
                p.fetch_local(coming.away);
                p.unary("not");
                p.binary("band");
            }
        } else {
            p.host(hw::SOURCE_OBJ);
            p.store_local(mover);
            self.push_mover_is(p, filter);
        }
        p.store_local(matched);
        if let Some(crate::ir::RefExpr::Placed(form)) = filter
            && !look
            && self.comes_with_player(form)
        {
            // A companion has an object of his own beside the hidden copy:
            // what the copy does is no step of his.
            p.fetch_local(matched);
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(mover);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
            p.binary("band");
            p.store_local(matched);
        }
        self.free_test(p, scratch);
        let inside = p.temp();
        p.keep(inside);
        let scratch = p.mark();
        let far = p.label();
        p.branch_false(&far, |p| p.fetch_local(matched));
        // Who is not here is in no trigger (contracts 14.83): one his enable
        // group switched off, before his object shows it, and a hidden
        // object (disabled, or a copy of someone who is elsewhere). Hidden
        // inside, he has left.
        if let Some(crate::ir::RefExpr::Placed(form)) = filter {
            let groups = self.memberships(form);
            let off = p.temp();
            if self.push_hidden(p, &groups) {
                p.store_local(off);
                p.branch_false(&far, |p| {
                    p.fetch_local(off);
                    p.unary("not");
                });
            }
        }
        if Self::may_be_hidden(filter, look) {
            Self::unless_hidden(p, mover, &far);
        }
        p.fetch_local(mover);
        p.host(hw::TILE_NUM);
        p.push_i(volume.hex);
        p.host(hw::TILE_DISTANCE);
        p.push_i(volume.radius);
        p.binary("le");
        // On the volume's elevations only: a mover above or below it
        // stands outside, however near its hex.
        p.fetch_local(mover);
        p.host(hw::ELEVATION);
        p.push_i(volume.elevation);
        p.binary("eq");
        for storey in &volume.storeys {
            p.fetch_local(mover);
            p.host(hw::ELEVATION);
            p.push_i(i32::from(*storey));
            p.binary("eq");
            p.binary("bor");
        }
        p.binary("band");
        p.store_local(inside);
        if let Some(sides) = &volume.sides {
            p.branch_false(&far, |p| p.fetch_local(inside));
            Self::push_in_box(p, mover, sides);
            p.store_local(inside);
            if let Some(crate::ir::RefExpr::Placed(form)) = filter {
                self.outside_at_start(p, volume, form, (mover, inside), &far);
            }
        }
        p.place(&far);
        if let (Some(coming), Some(late)) = (coming, &volume.late) {
            Self::passed_on_the_way(p, volume, late, coming, (mover, inside));
        }
        self.free_test(p, scratch);
        // His flag: the player's, for a block without a filter; a step of
        // somebody else has another.
        let anybody = !look && filter.is_none();
        let own = anybody.then(|| self.stepped_flags(p, volume, mover, flag));
        let was = own.as_ref().map(|own| {
            let was = p.temp();
            p.keep(was);
            for (whose, flag) in own {
                let next = p.label();
                p.branch_false(&next, |p| p.fetch_local(*whose));
                self.get_local(p, *flag);
                p.store_local(was);
                p.place(&next);
            }
            was
        });
        let push_flag = |g: &mut Self, p: &mut Proc| match was {
            Some(was) => p.fetch_local(was),
            None => g.get_local(p, flag),
        };
        let entered = p.temp();
        p.keep(entered);
        p.fetch_local(inside);
        push_flag(self, p);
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
        push_flag(self, p);
        p.push_i(0);
        p.binary("ne");
        p.binary("band");
        p.store_local(left);
        for (did, value) in [(entered, 1), (left, 0)] {
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(did));
            match &own {
                Some(own) => {
                    for (whose, flag) in own {
                        let next = p.label();
                        p.branch_false(&next, |p| p.fetch_local(*whose));
                        self.set_local(p, *flag, value);
                        p.place(&next);
                    }
                }
                None => self.set_local(p, flag, value),
            }
            p.place(&skip);
        }
        Seen {
            mover,
            inside,
            entered,
            left,
        }
    }

    /// Where the player is after a map load ([`Late`]): the entry asks for a
    /// map update of its own, which the engine runs once he stands where he
    /// arrives; the load's own update comes before that.
    fn count_to_arrival(&mut self, p: &mut Proc, late: &Late, entry: bool) -> Coming {
        let away = p.temp();
        p.keep(away);
        let now = p.temp();
        p.keep(now);
        if entry {
            self.set_local(p, late.local, 2);
            p.host(hw::MOD_REQUEST_MAP_UPDATE);
            p.pop();
            p.push_i(1);
            p.store_local(away);
            p.push_i(0);
            p.store_local(now);
            return Coming { away, now };
        }
        for (temp, value) in [(away, 2), (now, 1)] {
            self.get_local(p, late.local);
            p.push_i(value);
            p.binary("eq");
            p.store_local(temp);
        }
        for (temp, next) in [(away, 1), (now, 0)] {
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(temp));
            self.set_local(p, late.local, next);
            p.place(&skip);
        }
        Coming { away, now }
    }

    /// Just come in at one of the volume's `passed` hexes, the player counts
    /// as inside for this one pass; the next, asked for here, sees him
    /// outside, and he has left.
    fn passed_on_the_way(
        p: &mut Proc,
        volume: &TriggerVolume,
        late: &Late,
        coming: Coming,
        (mover, inside): (u32, u32),
    ) {
        let done = p.label();
        p.branch_false(&done, |p| {
            p.fetch_local(coming.now);
            p.fetch_local(mover);
            p.host(hw::ELEVATION);
            p.push_i(volume.elevation);
            p.binary("eq");
            p.binary("band");
        });
        for hex in &late.passed {
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(mover);
                p.host(hw::TILE_NUM);
                p.push_i(*hex as i32);
                p.binary("eq");
            });
            p.push_i(1);
            p.store_local(inside);
            p.host(hw::MOD_REQUEST_MAP_UPDATE);
            p.pop();
            p.place(&other);
        }
        p.place(&done);
    }

    /// Whether the mover of `filter` can be a hidden object: anybody but
    /// the player.
    fn may_be_hidden(filter: &Option<crate::ir::RefExpr>, look: bool) -> bool {
        match filter {
            None => !look,
            Some(crate::ir::RefExpr::Player) => false,
            Some(_) => true,
        }
    }

    /// The flags whoever stepped may own, for the blocks without a filter
    /// (one inside must not hide another's entry): with each a temporary
    /// that says whether it is his. The player has one, everybody the
    /// blocks name has one, and all others share the last.
    fn stepped_flags(
        &mut self,
        p: &mut Proc,
        volume: &TriggerVolume,
        mover: u32,
        player: u32,
    ) -> Vec<(u32, u32)> {
        let known = p.temp();
        p.keep(known);
        p.fetch_local(mover);
        p.host(hw::DUDE_OBJ);
        p.binary("eq");
        p.store_local(known);
        let mut out = Vec::new();
        let first = p.temp();
        p.keep(first);
        p.fetch_local(known);
        p.store_local(first);
        out.push((first, player));
        let mut flag = volume.any.first_flag;
        for form in &volume.any.named {
            let his = p.temp();
            p.keep(his);
            self.push_mover_is(p, &Some(crate::ir::RefExpr::Placed(form.clone())));
            p.store_local(his);
            p.fetch_local(known);
            p.fetch_local(his);
            p.binary("bor");
            p.store_local(known);
            out.push((his, flag));
            flag += 1;
        }
        let other = p.temp();
        p.keep(other);
        p.fetch_local(known);
        p.unary("not");
        p.store_local(other);
        out.push((other, flag));
        out
    }

    /// Someone the source places beside the box, on a hex it covers here
    /// ([`crate::ir::PlacedObject::trigger_outside`], contracts 14.54): on
    /// that hex he is not in it, unless the package he runs has its goal in
    /// the box and is fulfilled there without a step
    /// ([`crate::package_bus::fulfilled_in_box`]). `inside` is set to 0.
    fn outside_at_start(
        &mut self,
        p: &mut Proc,
        volume: &TriggerVolume,
        form: &FormKey,
        (mover, inside): (u32, u32),
        far: &str,
    ) {
        if !volume.object.trigger_outside.contains(form) {
            return;
        }
        let starts: Vec<crate::ir::PlacedObject> = self
            .ctx
            .facts
            .placement
            .of_reference(form)
            .filter(|o| {
                !o.presence
                    && o.map == volume.map
                    && (i32::from(o.elevation) == volume.elevation
                        || volume.storeys.contains(&o.elevation))
                    && volume.object.trigger_covers(o.hex)
            })
            .cloned()
            .collect();
        for start in starts {
            p.branch_false(far, |p| {
                p.fetch_local(mover);
                p.host(hw::TILE_NUM);
                p.push_i(start.hex as i32);
                p.binary("eq");
                p.fetch_local(inside);
                p.binary("band");
            });
            let at = crate::ir::HexAt {
                elevation: start.elevation,
                hex: start.hex,
            };
            let bus = self
                .ctx
                .numbers
                .global(&crate::package_bus::bus_global(form));
            let run = start
                .base
                .as_ref()
                .and_then(|b| self.ctx.module.runs.get(b));
            let slots = match (bus, run) {
                (Some(_), Some(run)) => {
                    crate::package_bus::fulfilled_in_box(run, &volume.map, at, |hex| {
                        volume.object.trigger_covers(hex)
                    })
                }
                _ => Vec::new(),
            };
            match bus {
                Some(g) if !slots.is_empty() => {
                    for (n, slot) in slots.iter().enumerate() {
                        Self::push_current(p, g);
                        p.push_i(*slot as i32 + 1);
                        p.binary("eq");
                        if n > 0 {
                            p.binary("bor");
                        }
                    }
                }
                _ => p.push_i(0),
            }
            p.store_local(inside);
        }
    }

    /// Pushes the object of the mover a filter names, looked for on the
    /// volume's map, or 0: the player for no filter or `player`; an actor
    /// placed once by its PID on the hexes its instances stand on this map
    /// (`tile_contains_pid_obj`), then in the player's party, then by its
    /// slot, the first that is shown: beside the hidden copy of a map a
    /// companion has an object of his own. Any other reference by its slot
    /// or value.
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
                let shown = p.temp();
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
                        Self::unless_found(p, (found, shown), |p| {
                            p.push_i(hex as i32);
                            p.push_i(i32::from(elevation));
                            p.push_i(pid as i32);
                            p.host(hw::TILE_CONTAINS_PID_OBJ);
                        });
                    }
                    if self.comes_with_player(form) {
                        Self::unless_found(p, (found, shown), |p| {
                            p.push_i(pid as i32);
                            p.host(super::runtime::words::PARTY_MEMBER_OBJ);
                        });
                    }
                }
                Self::unless_found(p, (found, shown), |p| self.slot_object(p, form));
                p.fetch_local(found);
            }
            Some(r) => self.object(p, r),
        }
    }

    /// Unless somebody shown was found, the object `next` pushes: `found`
    /// becomes it when it is one, `shown` whether it is not hidden.
    fn unless_found(p: &mut Proc, (found, shown): (u32, u32), next: impl FnOnce(&mut Proc)) {
        let done = p.label();
        p.branch_false(&done, |p| {
            p.fetch_local(shown);
            p.unary("not");
        });
        let one = p.temp();
        next(p);
        p.store_local(one);
        p.branch_false(&done, |p| p.fetch_local(one));
        p.fetch_local(one);
        p.store_local(found);
        Self::unless_hidden(p, one, &done);
        p.push_i(1);
        p.store_local(shown);
        p.place(&done);
    }

    /// Whether somebody with copies has a package that follows the player:
    /// who may join his party.
    fn comes_with_player(&self, form: &FormKey) -> bool {
        use crate::ir::{Company, RunTarget};
        let run = self
            .ctx
            .facts
            .placement
            .of_reference(form)
            .find_map(|o| o.base.as_ref())
            .and_then(|b| self.ctx.module.runs.get(b));
        !self.copy_places(form).is_empty()
            && run.is_some_and(|run| {
                let rows = run.slots.iter().flat_map(|slot| &slot.presence);
                rows.chain(&run.idle).any(|row| {
                    matches!(
                        row.with,
                        Some(Company {
                            target: RunTarget::Player,
                            ..
                        })
                    )
                })
            })
    }

    /// Pushes whether `mover` stands in a trigger box:
    /// [`crate::ir::TriggerBox::covers`] of its hex.
    fn push_in_box(p: &mut Proc, mover: u32, sides: &crate::ir::TriggerBox) {
        let hex = p.temp();
        p.keep(hex);
        p.fetch_local(mover);
        p.host(hw::TILE_NUM);
        p.store_local(hex);
        Self::push_hex_in_box(p, hex, sides);
    }

    /// The same of the hex in a temporary.
    pub(super) fn push_hex_in_box(p: &mut Proc, hex: u32, sides: &crate::ir::TriggerBox) {
        let at = p.temp();
        p.keep(at);
        for (i, [a, b, c, d]) in sides.sides.iter().enumerate() {
            // a * column
            p.fetch_local(hex);
            p.push_i(200);
            p.binary("mod");
            p.push_i(*a);
            p.binary("mul");
            // + b * half rows: 2 * (hex / 200) + (hex + 1) % 2, the first
            // part as (hex - column) / 100, an exact whole number.
            p.fetch_local(hex);
            p.fetch_local(hex);
            p.push_i(200);
            p.binary("mod");
            p.binary("sub");
            p.push_i(100);
            p.binary("div");
            p.fetch_local(hex);
            p.push_i(1);
            p.binary("add");
            p.push_i(2);
            p.binary("mod");
            p.binary("add");
            p.push_i(*b);
            p.binary("mul");
            p.binary("add");
            p.push_i(*c);
            p.binary("add");
            p.store_local(at);
            p.fetch_local(at);
            p.push_i(*d);
            p.binary("le");
            p.fetch_local(at);
            p.push_i(d.saturating_neg());
            p.binary("ge");
            p.binary("band");
            if i > 0 {
                p.binary("band");
            }
        }
    }

    /// The PID of an actor reference whose base no other reference of the
    /// slice places (its presence copies share the PID).
    pub(crate) fn unique_actor_pid(&self, form: &FormKey) -> Option<u32> {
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
        let trodden = self.trodden();
        if let Some(reach) = trodden {
            self.tread_procedure(&blocks, reach);
        }
        if trodden.is_some() && game_mode.is_empty() {
            let mut p = Proc::new("timed_event_p_proc");
            self.scope.temps.clear();
            let end = p.label();
            self.when_trodden(&mut p, &end);
            p.place(&end);
            self.asm.add(p);
        }
        if !game_mode.is_empty() {
            self.tick_local = Some(self.local_count);
            self.local_count += 1;
            for name in ["map_enter_p_proc", "map_update_p_proc"] {
                let mut p = Proc::new(name);
                self.scope.temps.clear();
                self.arm_tick(&mut p);
                self.asm.add(p);
            }
            let mut p = Proc::new("timed_event_p_proc");
            self.scope.temps.clear();
            let skip = p.label();
            if trodden.is_some() {
                self.when_trodden(&mut p, &skip);
            }
            self.unless_tick_due(&mut p, &skip);
            self.scope.seconds = None;
            self.scope.seconds_const = 1.0;
            self.run_blocks(&mut p, &game_mode);
            self.arm_tick(&mut p);
            p.place(&skip);
            self.asm.add(p);
        }
        let activate = Self::blocks_of(&blocks, |e| *e == Event::OnActivate);
        self.terminal_readers(terminal, &activate);
        if script.is_some() {
            self.drop_blocks(
                &blocks,
                |e| {
                    matches!(e, Event::GameMode | Event::OnActivate)
                        || trodden.is_some() && crate::numbering::is_trigger_event(e)
                },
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
        for name in self.made_exports(number) {
            self.asm.export(&name);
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
        let hours = self.has_door_hours(number);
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
                self.arrived_on_map(&mut p, &slots, hours);
                self.world_exits(&mut p, map);
            }
            if name == "map_update_p_proc" {
                if hours {
                    p.call_stmt(super::door_hours::HOURS_PROC);
                }
                self.world_exits(&mut p, map);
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
                self.arrived_on_map(&mut p, &slots, hours);
                self.world_exits(&mut p, map);
                p.place(&later);
            }
            self.asm.add(p);
        }
        if hours {
            self.door_hours_procedure(map, number);
            if self.has_inner_door_hours(number) {
                self.leaves_the_doors();
            }
        }
    }

    /// Contracts 14.115: each of the map's world-map exit grids is at its
    /// own hex, or, while fast travel is off, at its park.
    fn world_exits(&mut self, p: &mut Proc, map: &str) {
        let Some(off) = self.ctx.numbers.global(&crate::fast_travel::off_global()) else {
            return;
        };
        let Some(grids) = self.ctx.module.world_exits.get(map) else {
            return;
        };
        let back = p.label();
        let end = p.label();
        p.branch_false(&back, |p| {
            p.push_i(off as i32);
            p.host(hw::GLOBAL_VAR);
        });
        for grid in grids {
            move_grid(p, grid.elevation, grid.hex, grid.park);
        }
        p.jump(&end);
        p.place(&back);
        for grid in grids {
            move_grid(p, grid.elevation, grid.park, grid.hex);
        }
        p.place(&end);
    }

    /// A map script's work at the map's entry, after its objects are bound
    /// and its groups applied: the locks, and on a map the player comes
    /// back to (`fixed_param` 0) a map update right after. The engine
    /// changes no visibility there until the load has ended (SPEC-005
    /// `0x80E3`), so what was switched while the player was away is shown
    /// and hidden, by this script and by the critters', in that update.
    fn arrived_on_map(&mut self, p: &mut Proc, slots: &[RefSlot], hours: bool) {
        if hours {
            p.call_stmt(super::door_hours::HOURS_PROC);
        }
        self.apply_locks(p, slots);
        self.deliver_parcels(p, slots);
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
            let Some(g) = self.lock_state(&reference) else {
                continue;
            };
            let obj = p.temp();
            p.push_n(&slot.name());
            p.core("fetch_external", 1, 1);
            p.store_local(obj);
            let end = p.label();
            p.branch_false(&end, |p| p.fetch_local(obj));
            if self.ctx.module.inner_sides.contains(&reference) {
                // It always opens from inside, whatever the lock says.
                p.fetch_local(obj);
                p.host(hw::OBJ_UNLOCK);
                p.place(&end);
                continue;
            }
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
            self.gate_at_once(p, &Some(crate::ir::RefExpr::Placed(reference.clone())));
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
            ProgramKey::Hold => self.hold_program(),
            ProgramKey::Help => self.help_program(),
            ProgramKey::Aim => self.aim_program(),
            ProgramKey::Shots => self.shot_program(),
            ProgramKey::Mine(kind) => self.mine_program(&kind),
            ProgramKey::Barks(n) => self.bark_program(n as usize),
            ProgramKey::Trigger(reference) => self.trigger_program(&reference, None),
            ProgramKey::Storey(volume, e) => self.trigger_program(&volume, Some(e)),
            ProgramKey::Step(door) => self.step_program(&door),
            ProgramKey::Tread(reference) => self.tread_program(&reference),
        }
        // Every kind: the floated lines its `Say` calls asked for (a
        // critter program emits them itself; an object program of a
        // talking activator asks too), then the group appliers its
        // statements asked for (`Enable`/`Disable` of a group parent calls
        // `grp_<n>`) and the typed-item movers (`rti_<code>`).
        self.float_procs();
        self.free_death_procs();
        self.pending_group_procs();
        // A creature that cannot move takes no step, whoever asks.
        if let ProgramKey::Critter(base) = &self.key
            && self.ctx.module.immobile.contains(base)
        {
            self.asm.leave_out(hw::ANIMATE_MOVE_OBJ_TO_TILE);
        }
    }
}
