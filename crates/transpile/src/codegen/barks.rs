//! Barks ([`crate::barks`], contracts 14.28): the shared programs that
//! choose and say them, and the few procedures a speaker asks with.
//!
//! **A request.** A speaker's program tests its own terms into their
//! globals, writes itself, the time and the request (its voice and its
//! profile), and goes on. The shared programs are global scripts run every
//! [`crate::lower::BARK_REPEAT`] steps, in and out of combat and never in a
//! dialogue; the one that holds the profile clears the request, picks a
//! line, sets its once-flags, floats its text over the speaker and plays
//! its voice clip. One request waits at a time: while it does, another is
//! refused and its speaker tries again at its next turn. A request older
//! than [`FRESH`] ticks (a saved game, a dialogue since) is dropped.
//!
//! **The speaker's timers** are three instance locals, only in a program
//! with barks ([`Gen::bk_local`]): the hello's (0 armed, else the time it
//! may be armed again, once the player has gone), the next idle line's
//! (in a fight, the next hit line's) and the fight's (0 in peace, else the
//! next attack line's). The timers are the source's own
//! ([`crate::barks::BarkTiming`]).
//!
//! **The running package** may forbid the lines said in peace
//! ([`barks::package_forbids`]): the speaker asks for none while it runs.

use std::collections::{BTreeMap, BTreeSet};

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::quest::only_on_a_map;
use super::words as hw;
use crate::barks::{self, BarkKind, BarkLine, BarkSpeaker};
use crate::ir::SimId;
use crate::lowered::Outcome;

/// How long a request stays good, in game ticks (a combat round is 50).
const FRESH: i32 = 100;
/// The least time between two lines said in peace on a map, in ticks: two
/// of a crowd do not start together.
const APART: i32 = 15;
/// How far off an idle line is said: about what the screen shows.
const EARSHOT: i32 = 12;
/// The hexes between a hello's distance and the distance that arms it again.
const LEAVE: i32 = 2;
/// The message id of line n is `TEXT + n`.
const TEXT: i32 = 10_000;
/// The clip of line n in voice v is named by message `CLIP + v * CLIPS + n`.
pub(crate) const CLIP: i32 = 1_000_000;
const CLIPS: i32 = 20_000;
/// The profiles one dispatch procedure tells apart.
const FANOUT: usize = 32;

/// A speaker's locals.
const HELLO: u32 = 0;
const IDLE: u32 = 1;
const FIGHT: u32 = 2;

/// The reason line the lines a speaker can say are counted under.
pub const SAID_REASON: &str = "ambient line said on its source event";

fn ask_proc(kind: BarkKind) -> String {
    format!("bk_{}", kind.name())
}

impl Gen<'_, '_> {
    fn bark_speaker(&self) -> Option<&BarkSpeaker> {
        self.ctx.module.barks.speakers.get(self.actor.as_ref()?)
    }

    /// Whether the running actor says lines of `kind`.
    fn barks_on(&self, kind: BarkKind) -> bool {
        self.bk_local.is_some()
            && self
                .bark_speaker()
                .is_some_and(|s| s.asks.contains_key(&kind))
    }

    /// Whether the running actor has barks.
    pub(crate) fn barks_live(&self) -> bool {
        self.bk_local.is_some()
    }

    /// Whether it needs `combat_p_proc`.
    pub(crate) fn barks_in_fight(&self) -> bool {
        [
            BarkKind::CombatStart,
            BarkKind::Attack,
            BarkKind::AllyDeath,
            BarkKind::CombatEnd,
        ]
        .into_iter()
        .any(|k| self.barks_on(k))
    }

    /// Whether it needs `damage_p_proc`.
    pub(crate) fn barks_hit(&self) -> bool {
        self.barks_on(BarkKind::Hit)
    }

    /// Whether it needs `destroy_p_proc`: it says a line, or its team may.
    pub(crate) fn barks_death(&self) -> bool {
        self.barks_live() && (self.barks_on(BarkKind::Death) || self.bark_team().is_some())
    }

    fn bark_team(&self) -> Option<i32> {
        crate::packages::team_number(self.ctx.module, self.actor.as_ref()?)
    }

    /// Allocates the timers' locals when the actor has barks.
    pub(crate) fn declare_bark_locals(&mut self) {
        self.bk_local = None;
        if self.bark_speaker().is_some() {
            self.bk_local = Some(self.local_count);
            self.local_count += 3;
        }
    }

    fn bark_global(&mut self, id: &SimId) -> u32 {
        self.global(id).unwrap_or(0)
    }

    /// `local = game_time + random(low, high)`.
    fn bark_timer(&mut self, p: &mut Proc, local: u32, (low, high): (i32, i32)) {
        self.set_local_with(p, local, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(low);
            p.push_i(high);
            p.host(hw::RANDOM);
            p.binary("add");
        });
    }

    /// Pushes `game_time - global`.
    fn since(&mut self, p: &mut Proc, global: u32) {
        p.host(hw::GAME_TIME);
        self.get_global(p, global);
        p.binary("sub");
    }

    /// The speaker's procedures: `bk_tick` and one `bk_<event>` per event
    /// it has lines for.
    pub(crate) fn bark_procs(&mut self) {
        let (Some(first), Some(speaker)) = (self.bk_local, self.bark_speaker().cloned()) else {
            return;
        };
        let was = self.scope.section.replace(Section::Dialogue);
        for _ in 0..speaker.lines {
            self.count_in(Section::Dialogue, Outcome::Compiled, SAID_REASON);
        }
        let ask_g = self.bark_global(&barks::ask_global());
        let who_g = self.bark_global(&barks::who_global());
        let at_g = self.bark_global(&barks::at_global());
        for (&kind, ask) in &speaker.asks {
            let mut p = Proc::with_result(&ask_proc(kind));
            let result = p.result_slot().unwrap_or(0);
            self.scope.temps.clear();
            let end = p.label();
            // Someone who is not here says nothing.
            let me = p.temp();
            p.host(hw::SELF_OBJ);
            p.store_local(me);
            Self::unless_hidden(&mut p, me, &end);
            // The dying have no second turn to try again.
            if kind != BarkKind::Death {
                let free = p.label();
                p.branch_false(&free, |p| self.get_global(p, ask_g));
                p.branch_false(&free, |p| {
                    self.since(p, at_g);
                    p.push_i(FRESH);
                    p.binary("le");
                });
                p.jump(&end);
                p.place(&free);
            }
            if matches!(kind, BarkKind::Hello | BarkKind::Idle) {
                p.branch_false(&end, |p| {
                    self.since(p, at_g);
                    p.push_i(APART);
                    p.binary("ge");
                });
            }
            for (k, term) in ask.terms.iter().enumerate() {
                let g = self.bark_global(&barks::term_global(k));
                let mark = p.mark();
                let holds = p.temp();
                let fail = p.label();
                self.cond_false(&mut p, term, &fail);
                p.push_i(1);
                p.store_local(holds);
                p.place(&fail);
                self.set_global_with(&mut p, g, |_, p| p.fetch_local(holds));
                p.release(mark);
            }
            self.set_global_with(&mut p, who_g, |_, p| p.host(hw::SELF_OBJ));
            self.set_global_with(&mut p, at_g, |_, p| p.host(hw::GAME_TIME));
            let voice = speaker.voice.map_or(0, |v| v as i32 + 1);
            self.set_global(&mut p, ask_g, voice * 65_536 + ask.profile as i32 + 1);
            p.push_i(1);
            p.store_local(result);
            p.place(&end);
            self.asm.add(p);
        }
        self.bark_tick_proc(first);
        self.scope.section = was;
    }

    /// Pushes 1 while the running actor lives.
    fn bark_alive(p: &mut Proc) {
        p.host(hw::SELF_OBJ);
        p.host(hw::CRITTER_STATE);
        p.push_i(1);
        p.binary("band");
        p.unary("not");
    }

    /// Goes to `quiet` while the running package forbids lines of `kind`.
    fn bark_package_gate(&mut self, p: &mut Proc, kind: BarkKind, quiet: &str) {
        let module = self.ctx.module;
        let forbid: Vec<i32> = self
            .actor
            .as_ref()
            .and_then(|a| module.runs.get(a))
            .into_iter()
            .flat_map(|run| run.slots.iter().zip(1..))
            .filter(|(slot, _)| {
                module
                    .packages
                    .get(&slot.package)
                    .is_some_and(|pk| barks::package_forbids(pk, kind))
            })
            .map(|(_, ordinal)| ordinal)
            .collect();
        for ordinal in forbid {
            p.branch_false(quiet, |p| {
                self.get_local(p, locals::PKG);
                p.push_i(ordinal);
                p.binary("ne");
            });
        }
    }

    /// Asks for a line, whatever comes of it.
    fn bark_try(&mut self, p: &mut Proc, kind: BarkKind) {
        p.call_stmt(&ask_proc(kind));
    }

    /// `bk_tick`, from `critter_p_proc` (which the engine runs in peace
    /// only): the end of a fight, the hello, the idle line.
    fn bark_tick_proc(&mut self, first: u32) {
        let timing = self.ctx.module.barks.timing;
        let near = (f64::from(timing.hello_units) / f64::from(self.ctx.units_per_hex.max(1)))
            .round()
            .clamp(3.0, 6.0) as i32;
        let mut p = Proc::new("bk_tick");
        self.scope.temps.clear();
        let end = p.label();
        p.branch_false(&end, Self::bark_alive);
        if self.barks_in_fight() {
            let peace = p.label();
            p.branch_false(&peace, |p| self.get_local(p, first + FIGHT));
            self.set_local(&mut p, first + FIGHT, 0);
            if self.barks_on(BarkKind::CombatEnd) {
                self.bark_try(&mut p, BarkKind::CombatEnd);
            }
            p.jump(&end);
            p.place(&peace);
        }
        // Not over its own conversation with another actor.
        if let Some((state, _)) = self.cv_local {
            p.branch_false(&end, |p| {
                self.get_local(p, state);
                p.push_i(0);
                p.binary("le");
            });
        }
        p.branch_false(&end, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.host(hw::DUDE_OBJ);
            p.host(hw::ELEVATION);
            p.binary("eq");
        });
        let far = p.temp();
        p.keep(far);
        p.host(hw::SELF_OBJ);
        p.host(hw::DUDE_OBJ);
        p.host(hw::TILE_DISTANCE_OBJS);
        p.store_local(far);
        let idles = self.barks_on(BarkKind::Idle);
        if self.barks_on(BarkKind::Hello) {
            let quiet = p.label();
            let armed = p.label();
            p.branch_false(&armed, |p| self.get_local(p, first + HELLO));
            // Said: armed again once the player has gone and the time is up.
            p.branch_false(&quiet, |p| {
                p.fetch_local(far);
                p.push_i(near + LEAVE);
                p.binary("gt");
            });
            p.branch_false(&quiet, |p| {
                p.host(hw::GAME_TIME);
                self.get_local(p, first + HELLO);
                p.binary("ge");
            });
            self.set_local(&mut p, first + HELLO, 0);
            p.jump(&quiet);
            p.place(&armed);
            p.branch_false(&quiet, |p| {
                p.fetch_local(far);
                p.push_i(near);
                p.binary("le");
            });
            self.bark_package_gate(&mut p, BarkKind::Hello, &quiet);
            p.branch_false(&quiet, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::DUDE_OBJ);
                p.host(hw::OBJ_CAN_SEE_OBJ);
            });
            p.branch_false(&quiet, |p| p.call(&ask_proc(BarkKind::Hello)));
            self.set_local_with(&mut p, first + HELLO, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(timing.hello_gap);
                p.binary("add");
            });
            if idles {
                self.bark_timer(&mut p, first + IDLE, timing.idle);
            }
            p.jump(&end);
            p.place(&quiet);
        }
        if idles {
            let due = p.label();
            // The first turn on a map only starts the timer.
            p.branch_false(&due, |p| {
                self.get_local(p, first + IDLE);
                p.unary("not");
            });
            self.bark_timer(&mut p, first + IDLE, timing.idle);
            p.jump(&end);
            p.place(&due);
            p.branch_false(&end, |p| {
                p.host(hw::GAME_TIME);
                self.get_local(p, first + IDLE);
                p.binary("ge");
            });
            self.bark_timer(&mut p, first + IDLE, timing.idle);
            p.branch_false(&end, |p| {
                p.fetch_local(far);
                p.push_i(EARSHOT);
                p.binary("le");
            });
            self.bark_package_gate(&mut p, BarkKind::Idle, &end);
            self.bark_try(&mut p, BarkKind::Idle);
        }
        p.place(&end);
        self.asm.add(p);
    }

    /// In `combat_p_proc`: a turn of its own starts (fixed parameter 4).
    pub(crate) fn bark_turn(&mut self, p: &mut Proc) {
        let Some(first) = self.bk_local else {
            return;
        };
        let attack = self.ctx.module.barks.timing.attack;
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(4);
            p.binary("eq");
        });
        if self.barks_on(BarkKind::AllyDeath)
            && let Some(team) = self.bark_team()
        {
            let fallen = self.bark_global(&barks::fallen_global());
            let at = self.bark_global(&barks::fallen_at_global());
            let next = p.label();
            p.branch_false(&next, |p| {
                self.get_global(p, fallen);
                p.push_i(team);
                p.binary("eq");
            });
            self.set_global(p, fallen, 0);
            p.branch_false(&next, |p| {
                self.since(p, at);
                p.push_i(FRESH);
                p.binary("le");
            });
            self.bark_try(p, BarkKind::AllyDeath);
            p.place(&next);
        }
        let later = p.label();
        p.branch_false(&later, |p| {
            self.get_local(p, first + FIGHT);
            p.unary("not");
        });
        self.bark_timer(p, first + FIGHT, attack);
        if self.barks_on(BarkKind::CombatStart) {
            self.bark_try(p, BarkKind::CombatStart);
        }
        p.jump(&skip);
        p.place(&later);
        if self.barks_on(BarkKind::Attack) {
            p.branch_false(&skip, |p| {
                p.host(hw::GAME_TIME);
                self.get_local(p, first + FIGHT);
                p.binary("ge");
            });
            p.branch_false(&skip, |p| p.call(&ask_proc(BarkKind::Attack)));
            self.bark_timer(p, first + FIGHT, attack);
        }
        p.place(&skip);
    }

    /// In `damage_p_proc`: a hit it lives through.
    pub(crate) fn bark_hit(&mut self, p: &mut Proc) {
        let Some(first) = self.bk_local.filter(|_| self.barks_hit()) else {
            return;
        };
        let gap = self.ctx.module.barks.timing.attack.0;
        let skip = p.label();
        p.branch_false(&skip, Self::bark_alive);
        p.branch_false(&skip, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
        });
        p.branch_false(&skip, |p| {
            p.host(hw::GAME_TIME);
            self.get_local(p, first + IDLE);
            p.binary("ge");
        });
        p.branch_false(&skip, |p| p.call(&ask_proc(BarkKind::Hit)));
        self.set_local_with(p, first + IDLE, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(gap);
            p.binary("add");
        });
        p.place(&skip);
    }

    /// In `destroy_p_proc`: it died in a fight.
    pub(crate) fn bark_death(&mut self, p: &mut Proc) {
        if !self.barks_death() {
            return;
        }
        let skip = p.label();
        p.branch_false(&skip, |p| p.host(hw::COMBAT_IS_INITIALIZED));
        if let Some(team) = self.bark_team() {
            let fallen = self.bark_global(&barks::fallen_global());
            let at = self.bark_global(&barks::fallen_at_global());
            self.set_global(p, fallen, team);
            self.set_global_with(p, at, |_, p| p.host(hw::GAME_TIME));
        }
        if self.barks_on(BarkKind::Death) {
            self.bark_try(p, BarkKind::Death);
        }
        p.place(&skip);
    }

    /// The shared program `n` (module notes): `start` serves a request,
    /// `pick` finds the profile's procedure `k_<profile>`, that one tries
    /// its groups `g_<n>` in order, and `fx` marks the line said.
    pub fn bark_program(&mut self, n: usize) {
        let module = self.ctx.module;
        let all = &module.barks;
        let range = all.program_range(n);
        self.scope.owner = self.key.owner();
        self.scope.has_self = false;
        self.scope.section = Some(Section::Dialogue);
        self.local_count = 0;
        // A group tests many conditions: its frame must not grow with them.
        self.compact = true;

        let ask_g = self.bark_global(&barks::ask_global());
        let who_g = self.bark_global(&barks::who_global());
        let at_g = self.bark_global(&barks::at_global());
        let who = self.asm.pvar("b_who", 0);
        let id = self.asm.pvar("b_id", 0);
        let said = self.asm.pvar("b_said", 0);

        // The lines, in INFO order, with the voices each is said in.
        let mut lines: BTreeMap<&SimId, BTreeSet<u32>> = BTreeMap::new();
        for profile in &all.profiles[range.clone()] {
            for line in profile.groups.iter().flatten() {
                lines.entry(&line.info).or_default().extend(&profile.voices);
            }
        }
        let ordinal: BTreeMap<&SimId, i32> = lines
            .keys()
            .enumerate()
            .map(|(i, &info)| (info, i as i32 + 1))
            .collect();
        let mut clips = false;
        for (&info, voices) in &lines {
            let line = ordinal[info];
            let responses = &module.infos[info].responses;
            let text: Vec<String> = responses
                .iter()
                .map(|r| self.text(r.text).trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect();
            self.put_msg(TEXT + line, text.join(" "));
            let first = responses.iter().map(|r| r.number).min().unwrap_or(1);
            for &voice in voices {
                let clip = self
                    .ctx
                    .facts
                    .voices
                    .get(&(info.form.clone(), first))
                    .and_then(|v| v.get(&all.voices[voice as usize]))
                    .cloned();
                if let Some(clip) = clip
                    && line < CLIPS
                {
                    clips = true;
                    self.put_msg(CLIP + voice as i32 * CLIPS + line, clip);
                }
            }
        }

        // start
        let mut p = Proc::new("start");
        // With no map loaded nobody is there to say the line, and it would
        // count as said.
        let end = only_on_a_map(&mut p);
        let ask = p.temp();
        p.keep(ask);
        self.get_global(&mut p, ask_g);
        p.store_local(ask);
        p.branch_false(&end, |p| p.fetch_local(ask));
        p.fetch_local(ask);
        p.push_i(65_536);
        p.binary("mod");
        p.store_global(id);
        p.branch_false(&end, |p| {
            p.fetch_global(id);
            p.push_i(range.start as i32);
            p.binary("gt");
        });
        p.branch_false(&end, |p| {
            p.fetch_global(id);
            p.push_i(range.end as i32);
            p.binary("le");
        });
        self.set_global(&mut p, ask_g, 0);
        p.branch_false(&end, |p| {
            self.since(p, at_g);
            p.push_i(FRESH);
            p.binary("le");
        });
        self.get_global(&mut p, who_g);
        p.store_global(who);
        p.branch_false(&end, |p| p.fetch_global(who));
        p.call("pick");
        p.store_global(said);
        p.branch_false(&end, |p| p.fetch_global(said));
        p.call_stmt("fx");
        p.fetch_global(who);
        p.push_i(self.list);
        p.push_i(TEXT);
        p.fetch_global(said);
        p.binary("add");
        p.host(hw::MESSAGE_STR);
        p.push_i(0);
        p.host(hw::FLOAT_MSG);
        if clips && self.ctx.facts.voice_files {
            // A line with no clip in this voice has no message, which reads
            // "Error" (SPEC-005 0x8105).
            let missing = self.asm.literal("Error");
            let voice = p.temp();
            p.fetch_local(ask);
            p.push_i(65_536);
            p.binary("div");
            p.store_local(voice);
            p.branch_false(&end, |p| p.fetch_local(voice));
            let clip = p.temp();
            p.push_i(self.list);
            p.fetch_local(voice);
            p.push_i(1);
            p.binary("sub");
            p.push_i(CLIPS);
            p.binary("mul");
            p.push_i(CLIP);
            p.binary("add");
            p.fetch_global(said);
            p.binary("add");
            p.host(hw::MESSAGE_STR);
            p.store_local(clip);
            p.branch_false(&end, |p| {
                p.fetch_local(clip);
                p.push_s(&missing);
                p.binary("ne");
            });
            p.fetch_global(who);
            p.fetch_local(clip);
            p.host_stmt(hw::MOD_SPEAK);
        }
        p.place(&end);
        self.asm.add(p);

        // A request made on another map, or before a load, is stale.
        if n == 0 {
            let mut p = Proc::new("map_enter_p_proc");
            self.set_global(&mut p, ask_g, 0);
            self.asm.add(p);
        }

        // The groups, each once.
        let mut groups: Vec<&[BarkLine]> = Vec::new();
        let mut held: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
        let mut plans: Vec<Vec<usize>> = Vec::new();
        for profile in &all.profiles[range.clone()] {
            let mut plan = Vec::new();
            for group in &profile.groups {
                let bucket = held.entry(barks::group_print(group)).or_default();
                let g = match bucket.iter().find(|&&g| groups[g] == group.as_slice()) {
                    Some(&g) => g,
                    None => {
                        groups.push(group);
                        bucket.push(groups.len() - 1);
                        groups.len() - 1
                    }
                };
                plan.push(g);
            }
            plans.push(plan);
        }
        for (g, group) in groups.iter().enumerate() {
            self.bark_group(g, group, &ordinal);
        }

        // The profiles, and the two-level dispatch.
        for (i, plan) in plans.iter().enumerate() {
            let mut p = Proc::with_result(&format!("k_{}", range.start + i + 1));
            let result = p.result_slot().unwrap_or(0);
            let end = p.label();
            for (at, g) in plan.iter().enumerate() {
                p.call(&format!("g_{}", g + 1));
                p.store_local(result);
                if at + 1 < plan.len() {
                    p.branch_false(&end, |p| {
                        p.fetch_local(result);
                        p.unary("not");
                    });
                }
            }
            p.place(&end);
            self.asm.add(p);
        }
        let ids: Vec<usize> = range.clone().map(|i| i + 1).collect();
        let blocks: Vec<&[usize]> = ids.chunks(FANOUT).collect();
        for (b, block) in blocks.iter().enumerate() {
            let mut p = Proc::with_result(&format!("pick_{}", b + 1));
            let result = p.result_slot().unwrap_or(0);
            for k in *block {
                let next = p.label();
                p.branch_false(&next, |p| {
                    p.fetch_global(id);
                    p.push_i(*k as i32);
                    p.binary("eq");
                });
                p.call(&format!("k_{k}"));
                p.store_local(result);
                p.ret();
                p.place(&next);
            }
            self.asm.add(p);
        }
        let mut p = Proc::with_result("pick");
        let result = p.result_slot().unwrap_or(0);
        for (b, block) in blocks.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_global(id);
                p.push_i(block[block.len() - 1] as i32);
                p.binary("le");
            });
            p.call(&format!("pick_{}", b + 1));
            p.store_local(result);
            p.ret();
            p.place(&next);
        }
        self.asm.add(p);

        self.bark_effects(said, &ordinal);
    }

    /// `g_<n>`: a passing line of the group (its ordinal), each as likely
    /// as another, or 0.
    fn bark_group(&mut self, g: usize, group: &[BarkLine], ordinal: &BTreeMap<&SimId, i32>) {
        let mut p = Proc::with_result(&format!("g_{}", g + 1));
        let result = p.result_slot().unwrap_or(0);
        self.scope.temps.clear();
        let count = (group.len() > 1).then(|| p.temp());
        if let Some(count) = count {
            p.keep(count);
        }
        for (i, line) in group.iter().enumerate() {
            let mark = p.mark();
            let skip = p.label();
            self.info_passes_false(&mut p, &line.info, &line.cond, &skip);
            if let Some(count) = count {
                p.fetch_local(count);
                p.push_i(1);
                p.binary("add");
                p.store_local(count);
                if i > 0 {
                    // The k-th passing line takes the place with chance 1/k.
                    p.branch_false(&skip, |p| {
                        p.push_i(1);
                        p.fetch_local(count);
                        p.host(hw::RANDOM);
                        p.push_i(1);
                        p.binary("eq");
                    });
                }
            }
            p.push_i(ordinal[&line.info]);
            p.store_local(result);
            p.place(&skip);
            p.release(mark);
        }
        self.asm.add(p);
    }

    /// `fx`: the once-flags, given topics and result scripts of the line
    /// about to be said.
    fn bark_effects(&mut self, said: u32, ordinal: &BTreeMap<&SimId, i32>) {
        let module = self.ctx.module;
        let mut p = Proc::new("fx");
        self.scope.temps.clear();
        let was_float = std::mem::replace(&mut self.scope.in_float, true);
        let was_owner = self.scope.owner.clone();
        for (&id, &line) in ordinal {
            let info = &module.infos[id];
            if !(info.flags.say_once
                || info.flags.say_once_a_day
                || !info.add_topics.is_empty()
                || info
                    .begin
                    .iter()
                    .chain(&info.end)
                    .any(|b| !b.body.is_empty()))
            {
                continue;
            }
            self.scope.owner = id.form.to_string();
            let mark = p.mark();
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_global(said);
                p.push_i(line);
                p.binary("eq");
            });
            self.mark_said(&mut p, info);
            self.scope.section = Some(Section::Scripts);
            for block in info.begin.iter().chain(&info.end) {
                self.block(&mut p, &block.body);
            }
            self.scope.section = Some(Section::Dialogue);
            p.ret();
            p.place(&next);
            p.release(mark);
        }
        self.asm.add(p);
        self.scope.in_float = was_float;
        self.scope.owner = was_owner;
    }
}
