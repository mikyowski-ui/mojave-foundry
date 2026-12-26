//! Scripted conversations in a critter program (`crate::conversation`):
//! the speaker's dialogue packages ([`Runner::Converse`],
//! [`Runner::Greet`]) and the `StartConversation` requests its mailbox
//! carries.
//!
//! **State.** Two instance locals after the script's variables, only in a
//! program whose actor has conversations ([`Gen::cv_local`]): the state,
//! `k * 1024 + step` while conversation k (1-based, in
//! `Module::conversations` order) runs, 0 idle, -1 done (no restart until
//! the runner selects another slot); and the game time the next line is
//! due. Step 0 is the approach; step `b + 1` is beat b.
//!
//! **Starting.** A slot of either runner starts its conversation when the
//! state is 0 (`pk_tick`'s behaviour); a change of slot clears a finished
//! one and abandons a package conversation still approaching its target;
//! one whose lines have begun runs to its end, as the source's does (its
//! lines often change what the package's own condition reads, so the
//! package stops being selected after the first line). A script request
//! (the mailbox, read and cleared first in `critter_p_proc`) starts its
//! conversation whatever runs.
//!
//! **Each tick** (`cv_tick`, from `critter_p_proc` while the state is
//! positive), one procedure per conversation (`cv_<k>`) and per beat
//! (`cvb_<k>_<b>`):
//!
//! - **With the player:** nothing from a disabled instance (one its
//!   groups hide, by its slot or the presence copy it is, or, for an actor
//!   with presence copies, one the presence rule does not show here: a
//!   disabled reference is not in the world), in combat or with the player
//!   on another elevation; farther than two hexes, the speaker walks to the player;
//!   then, once, the force-greet topic is noted for `talk_p_proc` (the
//!   program variable `d_fg`: its pick opens the dialogue instead of the
//!   greeting) and `dialogue_system_enter` asks the engine to open the
//!   speaker's dialogue (dropped in combat or while a dialogue is open; no
//!   program runs while a reader is open); the state is done and the
//!   packages are evaluated again.
//! - **With an actor:** nothing while the target's object is not on the
//!   current map or not on the speaker's elevation (never across maps);
//!   the approach walks to it until within two hexes; then every
//!   [`LINE_TICKS`] one beat: the first of its lines whose condition
//!   passes is said: its text floats over the party saying it, its begin
//!   and end result scripts run once, in order, and its next beat (or the
//!   end) is stored. No line passing ends it. At the end the packages are
//!   evaluated again, so that the next package can be selected.
//!
//! A line said once, or once a day, is not said again: its flags are asked
//! as in a talk ([`Gen::info_passes_false`], contracts 14.139).
//!
//! A conversation runs while its speaker's map is loaded, seen or not, and
//! never in a fight; the one that ends a fight does (`super::fights`).
//!
//! **Who talks stays** (contracts 14.231). From the approach's end to the
//! last line both keep the package they have: `pk_tick` chooses none
//! ([`Gen::held_by_talk`]), and chooses at the first tick after the talk. The
//! speaker reads his own state; the one spoken to a global
//! ([`crate::package_bus::talk_global`]) that each line sets to the game time
//! at which the line after the next would be due. Nobody clears it when a
//! talk breaks off (a death, a fight, the player gone): it runs out by
//! itself, and a map entry clears it ([`Gen::talk_lets_go`]). A talk whose
//! lines lead back to one another holds nobody longer than twice the time all
//! its lines take. A package a script gives is taken at once, and a script's
//! move is made: the presence rule runs on.
//!
//! **The greeting mark.** `dialogue_system_enter` opens the dialogue through
//! the talk entry, as the player's own click does, and `talk_p_proc` runs
//! the actor's `OnActivate` blocks first. In the source a greeting
//! activates nobody: those blocks run for the player's click only (one that
//! returns keeps the player from talking, not the actor). So in a program
//! with both, the greeting stores the game time in the program variable
//! `d_greet` just before its request, and `talk_p_proc` skips the blocks for
//! a talk opened at that moment. The mark cannot outlive its request: the
//! talk clears it, the actor's next `critter_p_proc` clears it first of all
//! (the engine opens or drops the request before that), and it counts only
//! within [`GREET_MARK_TICKS`].

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::ir::{Conversation, RefExpr, RunSlot, RunTarget, Runner};
use crate::lowered::Outcome;

/// The state's conversation unit.
pub const UNIT: i32 = 1024;
/// The ticks between two lines (a line floats this long).
pub const LINE_TICKS: i32 = 40;
/// The hexes within which the speaker starts talking.
pub const NEAR_HEXES: i32 = 2;
/// The game ticks after its request within which a talk is the greeting's.
pub const GREET_MARK_TICKS: i32 = 1;

impl Gen<'_, '_> {
    /// The running actor's conversations.
    pub(crate) fn conversations(&self) -> Vec<Conversation> {
        self.actor
            .as_ref()
            .and_then(|b| self.ctx.module.conversations.get(b))
            .cloned()
            .unwrap_or_default()
    }

    /// Allocates the two locals when the actor has conversations.
    pub(crate) fn declare_conversation_locals(&mut self) {
        self.cv_local = None;
        self.cv_limit = None;
        let list = self.conversations();
        if !list.is_empty() {
            self.cv_local = Some((self.local_count, self.local_count + 1));
            self.local_count += 2;
        }
        if list.iter().any(|c| c.target != RunTarget::Player) {
            self.cv_limit = Some(self.local_count);
            self.local_count += 1;
        }
    }

    fn package_conversations(&self) -> i32 {
        self.conversations().iter().filter(|c| !c.by_script).count() as i32
    }

    /// In `pk_tick`'s behaviour of a [`Runner::Converse`] or
    /// [`Runner::Greet`] slot: starts its conversation when idle.
    pub(crate) fn start_slot_conversation(&mut self, p: &mut Proc, slot: &RunSlot) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let Some(k) = self
            .conversations()
            .iter()
            .position(|c| !c.by_script && c.id == slot.package)
        else {
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
        self.set_local(p, state, (k as i32 + 1) * UNIT);
        p.place(&skip);
        let what = if slot.runner == Runner::Greet {
            "dialogue package with the player: a force-greet"
        } else {
            "dialogue package with an actor: a conversation"
        };
        self.count_in(Section::Packages, Outcome::Compiled, what);
    }

    /// On a change of slot: a finished conversation is cleared, and a
    /// package conversation still approaching (step 0) is abandoned; one
    /// whose lines have begun is kept to its end.
    pub(crate) fn reset_slot_conversation(&mut self, p: &mut Proc) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let packages = self.package_conversations();
        let clear = p.label();
        let keep = p.label();
        p.branch_false(&clear, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(0);
            p.binary("ge");
        });
        p.branch_false(&keep, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i((packages + 1) * UNIT);
            p.binary("lt");
        });
        p.branch_false(&keep, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(UNIT);
            p.binary("mod");
            p.push_i(0);
            p.binary("eq");
        });
        p.place(&clear);
        self.set_local(p, state, 0);
        p.place(&keep);
    }

    /// Jumps to `label` while a package conversation's lines are under way
    /// (kept across a change of slot, [`Gen::reset_slot_conversation`]):
    /// its `End` runs at its last line, not at the change.
    pub(crate) fn skip_while_talking(&mut self, p: &mut Proc, label: &str) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let packages = self.package_conversations();
        let not = p.label();
        p.branch_false(&not, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(0);
            p.binary("gt");
        });
        p.branch_false(&not, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i((packages + 1) * UNIT);
            p.binary("lt");
        });
        p.branch_false(&not, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(UNIT);
            p.binary("mod");
            p.push_i(0);
            p.binary("ne");
        });
        p.jump(label);
        p.place(&not);
    }

    /// The globals that hold this program's people while somebody talks to
    /// them, each with the slot it is for (none: its one reference).
    fn talk_holds(&self) -> Vec<(Option<u32>, u32)> {
        let own = self.own_references();
        let several = own.len() > 1;
        own.iter()
            .filter_map(|r| {
                let g = self
                    .ctx
                    .numbers
                    .global(&crate::package_bus::talk_global(r))?;
                let slot = if several {
                    Some(self.ctx.numbers.slots.get(r)?.k)
                } else {
                    None
                };
                Some((slot, g))
            })
            .collect()
    }

    /// In `pk_tick`, before the packages are chosen: jumps to `held` when the
    /// actor takes part in a talk between two people whose lines are under
    /// way (module notes, "Who talks stays"). Falls through when nothing
    /// holds him, when he has no package, and when a script gave him another.
    /// Whether there is any such talk: without one it writes nothing.
    pub(crate) fn held_by_talk(&mut self, p: &mut Proc, held: &str) -> bool {
        let holds = self.talk_holds();
        if holds.is_empty() && self.cv_limit.is_none() {
            return false;
        }
        let free = p.label();
        p.branch_false(&free, |p| {
            p.push_i(locals::PKG as i32);
            p.host(hw::LOCAL_VAR);
        });
        let by_script = p.label();
        p.branch_false(&by_script, |p| {
            p.push_i(locals::SCRIPTPKG as i32);
            p.host(hw::LOCAL_VAR);
        });
        p.branch_false(&free, |p| {
            p.push_i(locals::SCRIPTPKG as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::PKG as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("eq");
        });
        p.place(&by_script);
        for (slot, g) in holds {
            let next = p.label();
            if let Some(k) = slot {
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            p.branch_false(&next, |p| {
                p.host(hw::GAME_TIME);
                self.get_global(p, g);
                p.binary("lt");
            });
            p.jump(held);
            p.place(&next);
        }
        if let (Some((state, time)), Some(limit)) = (self.cv_local, self.cv_limit) {
            // His own talk: its lines have begun, the next is not overdue,
            // and the talk has not lasted longer than all its lines take.
            p.branch_false(&free, |p| {
                p.push_i(state as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(0);
                p.binary("gt");
            });
            p.branch_false(&free, |p| {
                p.push_i(state as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(UNIT);
                p.binary("mod");
            });
            p.branch_false(&free, |p| {
                p.host(hw::GAME_TIME);
                p.push_i(time as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(LINE_TICKS);
                p.binary("add");
                p.binary("lt");
            });
            p.branch_false(&free, |p| {
                p.host(hw::GAME_TIME);
                p.push_i(limit as i32);
                p.host(hw::LOCAL_VAR);
                p.binary("lt");
            });
            p.jump(held);
        }
        p.place(&free);
        true
    }

    /// In `map_enter_p_proc`: a talk the player walked out of holds nobody.
    pub(crate) fn talk_lets_go(&mut self, p: &mut Proc) {
        for (slot, g) in self.talk_holds() {
            let next = p.label();
            if let Some(k) = slot {
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            self.set_global(p, g, 0);
            p.place(&next);
        }
        if let Some(limit) = self.cv_limit {
            self.set_local(p, limit, 0);
        }
    }

    /// Holds the one spoken to until a line after this one is overdue, but
    /// not past the talk's own limit.
    fn hold_listener(&mut self, p: &mut Proc, target: &crate::ir::FormKey) {
        let (Some(limit), Some(g)) = (
            self.cv_limit,
            self.ctx
                .numbers
                .global(&crate::package_bus::talk_global(target)),
        ) else {
            return;
        };
        let over = p.label();
        p.branch_false(&over, |p| {
            p.host(hw::GAME_TIME);
            p.push_i(limit as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("lt");
        });
        self.set_global_with(p, g, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(2 * LINE_TICKS);
            p.binary("add");
        });
        p.place(&over);
    }

    /// The talk is over: the one spoken to is free.
    fn free_listener(&mut self, p: &mut Proc, target: &crate::ir::FormKey) {
        if let Some(g) = self
            .ctx
            .numbers
            .global(&crate::package_bus::talk_global(target))
        {
            self.set_global(p, g, 0);
        }
    }

    /// Whether the program needs `critter_p_proc` for conversations.
    pub(crate) fn conversations_live(&self) -> bool {
        self.cv_local.is_some()
    }

    /// Whether the actor has a conversation with the player.
    pub(crate) fn greets_player(&self) -> bool {
        self.cv_local.is_some()
            && self
                .conversations()
                .iter()
                .any(|c| c.target == RunTarget::Player)
    }

    /// First in `critter_p_proc`: a greeting mark whose dialogue did not
    /// open is dropped (module notes, "The greeting mark").
    pub(crate) fn drop_greet_mark(&mut self, p: &mut Proc) {
        if self.greet_mark {
            let mark = self.asm.pvar("d_greet", 0);
            p.push_i(0);
            p.store_global(mark);
        }
    }

    /// In `talk_p_proc`, before the `OnActivate` blocks: jumps to `talk`
    /// when this talk is the greeting's own, and clears the mark.
    pub(crate) fn skip_activation_for_greeting(&mut self, p: &mut Proc, talk: &str) {
        if !self.greet_mark {
            return;
        }
        let mark = self.asm.pvar("d_greet", 0);
        let at = p.temp();
        p.fetch_global(mark);
        p.store_local(at);
        p.push_i(0);
        p.store_global(mark);
        let click = p.label();
        p.branch_false(&click, |p| p.fetch_local(at));
        p.branch_false(&click, |p| {
            p.host(hw::GAME_TIME);
            p.fetch_local(at);
            p.binary("sub");
            p.push_i(GREET_MARK_TICKS);
            p.binary("le");
        });
        p.jump(talk);
        p.place(&click);
    }

    /// In `critter_p_proc`: the mailbox (a script's request) and the tick.
    pub(crate) fn conversation_tick(&mut self, p: &mut Proc) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let packages = self.package_conversations();
        if let Some(g) = self.actor.as_ref().and_then(|b| {
            self.ctx
                .numbers
                .global(&crate::conversation::mailbox_global(b))
        }) {
            let v = p.temp();
            self.get_global(p, g);
            p.store_local(v);
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(v));
            self.set_global(p, g, 0);
            self.set_local_with(p, state, |_, p| {
                p.fetch_local(v);
                p.push_i(packages);
                p.binary("add");
                p.push_i(UNIT);
                p.binary("mul");
            });
            p.place(&skip);
        }
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(0);
            p.binary("gt");
        });
        p.call_stmt("cv_tick");
        p.place(&skip);
    }

    /// The procedures `cv_tick`, `cv_<k>` and `cvb_<k>_<b>`.
    pub(crate) fn conversation_procs(&mut self) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let list = self.conversations();
        let mut p = Proc::new("cv_tick");
        self.scope.temps.clear();
        let end = p.label();
        for k in 1..=list.len() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(state as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(UNIT);
                p.binary("div");
                p.push_i(k as i32);
                p.binary("eq");
            });
            p.call_stmt(&format!("cv_{k}"));
            p.jump(&end);
            p.place(&next);
        }
        // An unknown state: idle.
        self.set_local(&mut p, state, 0);
        p.place(&end);
        self.asm.add(p);
        let was = self.scope.section;
        for (i, c) in list.iter().enumerate() {
            let k = i as i32 + 1;
            match &c.target {
                RunTarget::Player => self.greet_proc(k, c),
                RunTarget::Ref(target) => {
                    self.converse_proc(k, c, target);
                    for b in 0..c.beats.len() {
                        self.beat_proc(k, c, b, target);
                    }
                }
            }
            if c.by_script {
                self.count_in(
                    Section::Scripts,
                    Outcome::Compiled,
                    "StartConversation: the speaker's mailbox runs the conversation",
                );
            }
        }
        self.scope.section = was;
    }

    /// `state = -1` and the packages evaluated again.
    fn conversation_done(&mut self, p: &mut Proc) {
        let (state, _) = self.cv_local.expect("conversation locals");
        self.set_local(p, state, -1);
        self.set_local(p, locals::EVP, 1);
    }

    /// Walks toward the hex `hex` pushes when the speaker is not busy.
    fn walk_toward(&mut self, p: &mut Proc, hex: impl Fn(&mut Proc)) {
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
        });
        p.host(hw::SELF_OBJ);
        hex(p);
        p.push_i(0);
        p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
        self.or_by_points(p, &hex, |p| p.push_i(0));
        p.place(&skip);
    }

    fn greet_proc(&mut self, k: i32, c: &Conversation) {
        let mut p = Proc::new(&format!("cv_{k}"));
        self.scope.temps.clear();
        self.scope.section = Some(Section::Packages);
        let end = p.label();
        // A disabled actor is not in the world: an instance its groups
        // hide, or (with presence copies) one not shown here, neither walks
        // up to the player nor opens a dialogue.
        if self.push_instance_disabled(&mut p) {
            let t = p.temp();
            p.store_local(t);
            p.branch_false(&end, |p| {
                p.fetch_local(t);
                p.unary("not");
            });
        }
        self.unless_here(&mut p, &end);
        p.branch_false(&end, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        p.branch_false(&end, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.host(hw::DUDE_OBJ);
            p.host(hw::ELEVATION);
            p.binary("eq");
        });
        let near = p.label();
        p.branch_false(&near, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::DUDE_OBJ);
            p.host(hw::TILE_DISTANCE_OBJS);
            p.push_i(NEAR_HEXES);
            p.binary("gt");
        });
        self.walk_toward(&mut p, |p| {
            p.host(hw::DUDE_OBJ);
            p.host(hw::TILE_NUM);
        });
        p.jump(&end);
        p.place(&near);
        if let Some(t) = c.topic.as_ref().and_then(|t| self.float_topic_index(t)) {
            let fg = self.asm.pvar("d_fg", 0);
            p.push_i(t as i32 + 1);
            p.store_global(fg);
        }
        if self.greet_mark {
            let mark = self.asm.pvar("d_greet", 0);
            p.host(hw::GAME_TIME);
            p.store_global(mark);
        }
        p.host(hw::DIALOGUE_SYSTEM_ENTER);
        self.conversation_done(&mut p);
        self.package_conversation_completed(&mut p, c);
        p.place(&end);
        self.asm.add(p);
    }

    /// A dialogue package's completion (`super::packages` notes,
    /// "Completion"): the source ends a dialogue package once its dialogue
    /// with the player has happened, or its conversation with another
    /// actor has been said, running its `End` event (scenes chain on it: a
    /// sheriff's walk-up clears its own trigger there; an elder's talk with
    /// a doctor hands her the next greeting). Once: the `DONE` bit keeps a
    /// later switch away from running it again. Nothing for a conversation
    /// a script asked for.
    fn package_conversation_completed(&mut self, p: &mut Proc, c: &Conversation) {
        let slots = self.run_slots();
        let let_go = slots.iter().any(|s| s.package == c.id && self.lets_go(s));
        if c.by_script || !(let_go || self.has_completion_event(&c.id)) {
            return;
        }
        let not = p.label();
        self.unless_it_ends(p, &c.id, &not);
        self.flag_bit(p, locals::DONE, true);
        self.package_completed(p, &c.id);
        self.set_local(p, locals::EVP, 1);
        p.place(&not);
    }

    /// In `talk_p_proc`, before anything is said: a talk the player starts
    /// with the actor while one of its force-greets is selected and has not
    /// opened its dialogue yet (idle, or walking up) is that force-greet's
    /// dialogue, as in the source: it opens on the package's topic when it
    /// has one, and the force-greet is done and completes
    /// ([`Self::package_conversation_completed`]), so it does not open a second
    /// dialogue afterwards. Emits nothing for an actor with no force-greet.
    pub(crate) fn talk_completes_force_greet(&mut self, p: &mut Proc) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let slots = self.run_slots();
        let conversations = self.conversations();
        for (i, c) in conversations.iter().enumerate() {
            if c.by_script || c.target != RunTarget::Player {
                continue;
            }
            let ordinals: Vec<i32> = slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.runner == Runner::Greet && s.package == c.id)
                .map(|(o, _)| o as i32 + 1)
                .collect();
            if ordinals.is_empty() {
                continue;
            }
            let k = i as i32 + 1;
            let skip = p.label();
            let take = p.label();
            // Walking up to the player (this conversation, its approach).
            let idle = p.label();
            p.branch_false(&idle, |p| {
                p.push_i(state as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k * UNIT);
                p.binary("eq");
            });
            p.jump(&take);
            p.place(&idle);
            // Idle, with this force-greet's slot selected.
            p.branch_false(&skip, |p| {
                p.push_i(state as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(0);
                p.binary("eq");
            });
            for (n, ordinal) in ordinals.iter().enumerate() {
                let next = p.label();
                p.branch_false(&next, |p| {
                    p.push_i(locals::PKG as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(*ordinal);
                    p.binary("eq");
                });
                p.jump(&take);
                p.place(&next);
                if n + 1 == ordinals.len() {
                    p.jump(&skip);
                }
            }
            p.place(&take);
            // The talk opens on the package's topic, as the force-greet
            // would have ([`Self::talk_force_greet`] reads it next).
            if let Some(t) = c.topic.as_ref().and_then(|t| self.float_topic_index(t)) {
                let fg = self.asm.pvar("d_fg", 0);
                p.push_i(t as i32 + 1);
                p.store_global(fg);
            }
            self.conversation_done(p);
            self.package_conversation_completed(p, c);
            p.place(&skip);
        }
    }

    fn converse_proc(&mut self, k: i32, c: &Conversation, target: &crate::ir::FormKey) {
        let (state, time) = self.cv_local.expect("conversation locals");
        let mut p = Proc::new(&format!("cv_{k}"));
        self.scope.temps.clear();
        self.scope.section = Some(Section::Packages);
        let t = p.temp();
        self.slot_object(&mut p, target);
        p.store_local(t);
        let end = p.label();
        p.branch_false(&end, |p| p.fetch_local(t));
        p.branch_false(&end, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.fetch_local(t);
            p.host(hw::ELEVATION);
            p.binary("eq");
        });
        let step = p.temp();
        p.push_i(state as i32);
        p.host(hw::LOCAL_VAR);
        p.push_i(UNIT);
        p.binary("mod");
        p.store_local(step);
        // The approach.
        let talking = p.label();
        p.branch_false(&talking, |p| {
            p.fetch_local(step);
            p.push_i(0);
            p.binary("eq");
        });
        let arrived = p.label();
        p.branch_false(&arrived, |p| {
            p.host(hw::SELF_OBJ);
            p.fetch_local(t);
            p.host(hw::TILE_DISTANCE_OBJS);
            p.push_i(NEAR_HEXES);
            p.binary("gt");
        });
        self.walk_toward(&mut p, |p| {
            p.fetch_local(t);
            p.host(hw::TILE_NUM);
        });
        p.jump(&end);
        p.place(&arrived);
        self.set_local(&mut p, state, k * UNIT + 1);
        self.set_local_with(&mut p, time, |_, p| p.host(hw::GAME_TIME));
        if let Some(limit) = self.cv_limit {
            let lines: usize = c.beats.iter().map(|b| b.lines.len()).sum();
            self.set_local_with(&mut p, limit, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(2 * LINE_TICKS * (lines as i32 + 1));
                p.binary("add");
            });
        }
        self.hold_listener(&mut p, target);
        p.jump(&end);
        p.place(&talking);
        // A beat when due.
        p.branch_false(&end, |p| {
            p.host(hw::GAME_TIME);
            p.push_i(time as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("ge");
        });
        for b in 0..c.beats.len() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(step);
                p.push_i(b as i32 + 1);
                p.binary("eq");
            });
            p.call_stmt(&format!("cvb_{k}_{b}"));
            p.jump(&end);
            p.place(&next);
        }
        self.free_listener(&mut p, target);
        self.conversation_done(&mut p);
        self.package_conversation_completed(&mut p, c);
        p.place(&end);
        self.asm.add(p);
    }

    fn beat_proc(&mut self, k: i32, c: &Conversation, b: usize, target: &crate::ir::FormKey) {
        let (state, time) = self.cv_local.expect("conversation locals");
        let beat = c.beats[b].clone();
        let mut p = Proc::new(&format!("cvb_{k}_{b}"));
        self.scope.temps.clear();
        let was_owner = self.scope.owner.clone();
        let end = p.label();
        let again = beat.lines.iter().filter(|l| l.again).map(|l| (l, true));
        for (line, again) in beat.lines.iter().map(|l| (l, false)).chain(again) {
            let Some(info) = self.ctx.module.infos.get(&line.info).cloned() else {
                continue;
            };
            self.scope.owner = info.id.form.to_string();
            self.scope.section = Some(Section::Packages);
            let mark = p.mark();
            let next = p.label();
            if again {
                self.cond_false(&mut p, &line.cond, &next);
            } else {
                self.info_passes_false(&mut p, &info.id, &line.cond, &next);
            }
            if info.flags.say_once
                && let Some(g) = self
                    .ctx
                    .numbers
                    .global(&crate::numbering::derived::say_once(&info.id))
            {
                self.set_global(&mut p, g, 1);
            }
            if info.flags.say_once_a_day
                && let Some(g) = self
                    .ctx
                    .numbers
                    .global(&crate::numbering::derived::say_day(&info.id))
            {
                self.set_global_with(&mut p, g, |gw, p| gw.game_day(p));
            }
            let text: Vec<String> = info
                .responses
                .iter()
                .map(|r| self.text(r.text))
                .filter(|t| !t.trim().is_empty())
                .collect();
            if !text.is_empty() {
                let id = self.msg(&text.join(" "));
                if beat.side == 0 {
                    p.host(hw::SELF_OBJ);
                } else {
                    self.object(&mut p, &RefExpr::Placed(target.clone()));
                }
                self.message_str(&mut p, id);
                p.push_i(0);
                p.host(hw::FLOAT_MSG);
            }
            self.scope.section = Some(Section::Scripts);
            self.scope.ends_fight = b == 0 && self.stops_a_fight(c);
            for block in info.begin.iter().chain(&info.end) {
                self.block(&mut p, &block.body);
                p.at_statement();
            }
            self.scope.ends_fight = false;
            self.scope.section = Some(Section::Packages);
            match line.next {
                Some(n) => {
                    self.set_local(&mut p, state, k * UNIT + n as i32 + 1);
                    self.hold_listener(&mut p, target);
                }
                None => {
                    self.free_listener(&mut p, target);
                    self.conversation_done(&mut p);
                    self.package_conversation_completed(&mut p, c);
                }
            }
            self.set_local_with(&mut p, time, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(LINE_TICKS);
                p.binary("add");
            });
            if !again {
                self.count_in(Section::Packages, Outcome::Compiled, "conversation line");
            }
            p.jump(&end);
            p.place(&next);
            p.release(mark);
        }
        // No line passes: the conversation ends.
        self.free_listener(&mut p, target);
        self.conversation_done(&mut p);
        self.package_conversation_completed(&mut p, c);
        p.place(&end);
        self.scope.owner = was_owner;
        self.asm.add(p);
    }

    /// A `StartConversation` call: the speaker's mailbox global and the
    /// value that asks for the matching request (its ordinal + 1 among the
    /// speaker's script requests).
    pub(crate) fn conversation_request(&self, call: &crate::ir::Call) -> Option<(u32, i32)> {
        let (on, target, topic) = crate::conversation::request_of(call);
        let base = match on {
            Some(RefExpr::Placed(r)) => self
                .ctx
                .facts
                .placement
                .of_reference(&r)
                .find(|o| !o.presence)
                .and_then(|o| o.base.clone())
                .or_else(|| self.ctx.module.refs.get(&r).map(|e| e.base.clone()))?,
            None | Some(RefExpr::SelfRef) => self.actor.clone()?,
            _ => return None,
        };
        let target = match target? {
            RefExpr::Player => RunTarget::Player,
            RefExpr::Placed(r) => RunTarget::Ref(r),
            _ => return None,
        };
        let topic = topic
            .map(|t| crate::ir::SimId::of(crate::ir::SimKind::Topic, &t))
            .filter(|t| self.ctx.module.topics.contains_key(t));
        let list = self.ctx.module.conversations.get(&base)?;
        let n = list
            .iter()
            .filter(|c| c.by_script)
            .position(|c| c.target == target && c.topic == topic)?;
        let g = self
            .ctx
            .numbers
            .global(&crate::conversation::mailbox_global(&base))?;
        Some((g, n as i32 + 1))
    }

    /// The force-greet part of `talk_p_proc`: when `d_fg` names a topic,
    /// its pick is said instead of the greeting. Jumps to `done` when it
    /// said one.
    pub(crate) fn talk_force_greet(&mut self, p: &mut Proc, done: &str) {
        let topics: Vec<usize> = self
            .conversations()
            .iter()
            .filter(|c| c.target == RunTarget::Player)
            .filter_map(|c| c.topic.as_ref())
            .chain(self.own_talker().into_iter().flat_map(|t| &t.topics))
            .filter_map(|t| self.float_topic_index(t))
            .collect();
        if topics.is_empty() {
            return;
        }
        let fg = self.asm.pvar("d_fg", 0);
        let k_sel = self.asm.pvar("d_k", 0);
        let mut seen = std::collections::BTreeSet::new();
        for t in topics {
            if !seen.insert(t) {
                continue;
            }
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_global(fg);
                p.push_i(t as i32 + 1);
                p.binary("eq");
            });
            p.push_i(0);
            p.store_global(fg);
            let k = p.temp();
            p.call(&format!("p_{}", t + 1));
            p.store_local(k);
            p.branch_false(&next, |p| p.fetch_local(k));
            p.fetch_local(k);
            p.store_global(k_sel);
            p.call_stmt("say");
            p.jump(done);
            p.place(&next);
        }
        // A stale request is dropped.
        p.push_i(0);
        p.store_global(fg);
    }
}
