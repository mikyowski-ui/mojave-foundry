//! The endgame slides' calls ([`crate::ending`], contracts 11.18): the
//! `SayTo` that starts a narrated chain, `PlayBink` and `ExitGame`.

use super::asm::Proc;
use super::generator::Gen;
use super::runtime::STORE_PID;
use super::runtime::words::{CRITTER_INVEN_OBJ, SET_CRITTER_STAT, WIELD_OBJ_CRITTER};
use super::words as hw;
use crate::ir::{ActorValue, Call, Expr, RefExpr, SimId, SimKind, Stat};
use crate::lowered::Outcome;

/// The tags global while the choice waits for its editor (14.186); 1 once
/// it has had it.
const TAGS_ASKED: i32 = 2;

/// The engine's number of the stat "gender".
const SEX: i32 = 34;

/// The skills a source skill can be (14.152), under the names the editor
/// shows.
const TAG_SKILL_NAMES: [(i32, &str); 14] = [
    (0, "Small Guns"),
    (1, "Big Guns"),
    (2, "Energy Weapons"),
    (3, "Unarmed"),
    (4, "Melee Weapons"),
    (7, "Doctor"),
    (8, "Sneak"),
    (9, "Lockpick"),
    (11, "Traps"),
    (12, "Science"),
    (13, "Repair"),
    (14, "Speech"),
    (15, "Barter"),
    (17, "Outdoorsman"),
];

impl Gen<'_, '_> {
    /// A `SayTo` (or `Say`) of a topic that starts an ending chain: for
    /// each slot in narration order that the chain reaches, the 1-based
    /// index of the first line whose condition (folded for the speaker, as
    /// its dialogue keeps it) holds goes into the slot's global, -1 when
    /// none does and 0 for a slot not reached; then the endgame slideshow
    /// is requested. `false` when the call starts no
    /// chain.
    pub(crate) fn ending_chain(&mut self, p: &mut Proc, call: &Call, name: &str) -> bool {
        let topic = match (name, call.args.as_slice()) {
            ("SayTo", [_, Expr::Form(t), ..]) | ("Say", [Expr::Form(t), ..]) => t,
            _ => return false,
        };
        let Some(chain) = self
            .ctx
            .module
            .endings
            .chain_of(&SimId::of(SimKind::Topic, topic))
            .cloned()
        else {
            return false;
        };
        let speaker = match &call.on {
            Some(RefExpr::Placed(r)) => self.base_of_ref(r),
            None | Some(RefExpr::SelfRef) => self.actor.clone(),
            _ => None,
        };
        let dialogue = speaker.and_then(|b| self.ctx.module.dialogues.get(&b).cloned());
        for slot in &chain.slots {
            let Some(g) = self.ctx.numbers.global(&slot.global) else {
                continue;
            };
            let done = p.label();
            if !slot.ways.is_empty() {
                let reached = p.label();
                for way in &slot.ways {
                    let Some(from) = chain
                        .slots
                        .get(way.from)
                        .and_then(|s| self.ctx.numbers.global(&s.global))
                    else {
                        continue;
                    };
                    let other = p.label();
                    p.branch_false(&other, |p| {
                        p.push_i(from as i32);
                        p.host(hw::GLOBAL_VAR);
                    });
                    for (test, holds) in &way.when {
                        if *holds {
                            self.expr_false(p, test, &other);
                        } else {
                            self.expr_true(p, test, &other);
                        }
                    }
                    p.jump(&reached);
                    p.place(&other);
                }
                self.set_global(p, g, 0);
                p.jump(&done);
                p.place(&reached);
            }
            for (k, line) in slot.lines.iter().enumerate() {
                // A line folded away for the speaker is never said.
                let Some(cond) = dialogue
                    .as_ref()
                    .and_then(|d| d.nodes.iter().find(|n| n.info == line.info))
                    .map(|n| n.condition.clone())
                else {
                    continue;
                };
                let skip = p.label();
                self.cond_false(p, &cond, &skip);
                self.set_global(p, g, k as i32 + 1);
                p.jump(&done);
                p.place(&skip);
            }
            self.set_global(p, g, -1);
            p.place(&done);
        }
        p.host(hw::ENDGAME_SLIDESHOW);
        self.count(
            Outcome::Compiled,
            "SayTo starting an ending chain: the line of each slot it reaches picked into the \
             slot's global, then the endgame slideshow",
        );
        true
    }

    /// A character creation menu (contracts 11.20): the engine's character
    /// editor on the player's sheet, until the player has left it once
    /// with Done.
    pub(crate) fn character_editor(&mut self, p: &mut Proc) {
        let Some(done) = self.ctx.numbers.global(&crate::chargen::done_global()) else {
            self.fallback("character creation menu with no done global; dropped");
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(done as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
        self.editor_until_done(p, done, &skip);
        p.place(&skip);
        self.count(
            Outcome::Compiled,
            "character creation menu: the engine's character editor, until Done",
        );
    }

    /// `SetTagSkills` (contracts 14.186): the choice comes after play in the
    /// opening, so it has an editor of its own although creation is done,
    /// once. What the source proposed is named first: the engine has no word
    /// that tags a skill. Esc keeps the sheet, and the choice is made. The
    /// engine refuses the editor in a talk and in a fight: the choice then
    /// stays asked, and the dispatcher opens it afterwards.
    pub(crate) fn tag_skills_editor(&mut self, p: &mut Proc) {
        let ids = (
            self.ctx.numbers.global(&crate::chargen::done_global()),
            self.ctx.numbers.global(&crate::chargen::tags_global()),
        );
        let (Some(done), Some(tags)) = ids else {
            self.fallback("SetTagSkills with no global of its own; dropped");
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(tags as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
        self.name_proposals(p);
        self.set_global(p, tags, TAGS_ASKED);
        self.tags_editor_now(p, done, tags);
        p.place(&skip);
        self.count(
            Outcome::Compiled,
            "SetTagSkills: the character editor once more, once",
        );
    }

    /// The dispatcher's part of [`Self::tag_skills_editor`]: a choice still
    /// asked for has its editor as soon as no fight is on.
    pub(super) fn open_asked_tags(&mut self, p: &mut Proc) {
        let ids = (
            self.ctx.numbers.global(&crate::chargen::done_global()),
            self.ctx.numbers.global(&crate::chargen::tags_global()),
        );
        let (Some(done), Some(tags)) = ids else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| {
            p.push_i(tags as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(TAGS_ASKED);
            p.binary("eq");
        });
        p.branch_false(&end, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        self.tags_editor_now(p, done, tags);
        p.place(&end);
    }

    /// Opens the editor of the choice; unless the engine refuses (-1), the
    /// choice is made.
    fn tags_editor_now(&mut self, p: &mut Proc, done: u32, tags: u32) {
        let refused = p.label();
        let result = self.editor_until_done(p, done, &refused);
        p.place(&refused);
        let still = p.label();
        p.branch_false(&still, |p| {
            p.fetch_local(result);
            p.push_i(-1);
            p.binary("ne");
        });
        self.set_global(p, tags, 1);
        p.place(&still);
    }

    /// One line for each proposed tag skill.
    fn name_proposals(&mut self, p: &mut Proc) {
        for slot in 0..3 {
            let id = crate::chargen::proposal_global(slot);
            let Some(global) = self.ctx.numbers.global(&id) else {
                return;
            };
            for (skill, name) in TAG_SKILL_NAMES {
                let line = self.msg(&format!("Suggested tag skill: {name}."));
                let other = p.label();
                p.branch_false(&other, |p| {
                    p.push_i(global as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(skill + 1);
                    p.binary("eq");
                });
                self.display(p, None, line);
                p.place(&other);
            }
        }
    }

    /// `SetPlayerTagSkill skill slot` (contracts 14.186): kept as the
    /// proposal the choice names; the sheet is not changed.
    pub(crate) fn propose_tag_skill(&mut self, p: &mut Proc, call: &Call) {
        let skill = match call.args.first() {
            Some(Expr::Int(v)) => match ActorValue(*v as u32).stat() {
                Some(Stat::Skill(skill)) => Some(skill as i32),
                _ => None,
            },
            _ => None,
        };
        let global = match call.args.get(1) {
            Some(Expr::Int(slot @ 0..=2)) => self
                .ctx
                .numbers
                .global(&crate::chargen::proposal_global(*slot as u32)),
            _ => None,
        };
        match (skill, global) {
            (Some(skill), Some(global)) => {
                self.set_global(p, global, skill + 1);
                self.count(
                    Outcome::Compiled,
                    "SetPlayerTagSkill: the proposal the choice of tags names",
                );
            }
            _ => self.fallback("SetPlayerTagSkill with no choice of tags to name it; dropped"),
        }
    }

    /// Opens the editor; Done marks creation done and renews the figure,
    /// anything else jumps to `skip`. The local with the engine's result.
    fn editor_until_done(&mut self, p: &mut Proc, done: u32, skip: &str) -> u32 {
        let before = p.temp();
        Self::push_sex(p);
        p.store_local(before);
        p.push_i(0);
        p.host(hw::MOD_CHARACTER_EDITOR);
        let result = p.temp();
        p.store_local(result);
        self.arm_tick(p);
        p.branch_false(skip, |p| {
            p.fetch_local(result);
            p.push_i(1);
            p.binary("eq");
        });
        self.set_global(p, done, 1);
        self.ask_for_figure(p, |p| {
            Self::push_sex(p);
            p.fetch_local(before);
            p.binary("ne");
        });
        result
    }

    /// `player.SexChange [Male|Female]` (contracts 14.150): the player's sex
    /// becomes the one named, or the other one when none is. The engine's
    /// word adds to a base value, so what is added is the difference.
    /// Nobody else's sex can change: a prototype holds it.
    pub(crate) fn sex_change(&mut self, p: &mut Proc, call: &Call) {
        if !self.on_player(&call.on) {
            self.fallback("SexChange of somebody else than the player; dropped");
            return;
        }
        let change = p.temp();
        match call.args.first() {
            Some(Expr::Int(sex)) => p.push_i(*sex),
            _ => {
                p.push_i(1);
                Self::push_sex(p);
                p.binary("sub");
            }
        }
        Self::push_sex(p);
        p.binary("sub");
        p.store_local(change);
        p.host(hw::DUDE_OBJ);
        p.push_i(SEX);
        p.fetch_local(change);
        p.host_stmt(SET_CRITTER_STAT);
        self.ask_for_figure(p, |p| p.fetch_local(change));
        self.count(
            Outcome::Compiled,
            "SexChange: the player's sex in the character sheet",
        );
    }

    /// Pushes the player's sex, 0 male and 1 female.
    fn push_sex(p: &mut Proc) {
        p.host(hw::DUDE_OBJ);
        p.push_i(SEX);
        p.host(hw::GET_CRITTER_STAT);
    }

    /// When `changed` holds, the player's figure waits to be renewed
    /// ([`Gen::renew_figure`]).
    fn ask_for_figure(&mut self, p: &mut Proc, changed: impl FnOnce(&mut Proc)) {
        let Some(waits) = self.ctx.numbers.global(&crate::chargen::figure_global()) else {
            return;
        };
        let same = p.label();
        p.branch_false(&same, changed);
        // Which map it was: an animation does not outlast its map.
        self.set_global_with(p, waits, |_, p| Self::push_map_mark(p));
        p.place(&same);
    }

    /// Pushes what the mark says while the player is still on the map it
    /// was set on; above 0 on every map.
    fn push_map_mark(p: &mut Proc) {
        p.host(hw::CUR_MAP_INDEX);
        p.push_i(2);
        p.binary("add");
    }

    /// The player's figure takes the shape of the sex on the sheet, once
    /// after it changed. The engine looks at the sex only when everything
    /// the player carries goes to somebody else, so it does, to a hidden
    /// object and back in the same moment, and the armor is put on again.
    /// Not in a fight, and not with something in a hand: no word says which
    /// hand is the active one, the only one a script can fill. It waits
    /// for that; the dispatcher stands still while a talk is open. It waits
    /// too while the player is animated: the engine gives an animation that
    /// ends the figure it began with. Not beyond the map the mark was set
    /// on, where no animation of that map is left.
    pub(super) fn renew_figure(&mut self, p: &mut Proc) {
        let Some(waits) = self.ctx.numbers.global(&crate::chargen::figure_global()) else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| {
            p.push_i(waits as i32);
            p.host(hw::GLOBAL_VAR);
        });
        p.branch_false(&end, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        p.branch_false(&end, |p| {
            p.host(hw::DUDE_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
            p.push_i(waits as i32);
            p.host(hw::GLOBAL_VAR);
            Self::push_map_mark(p);
            p.binary("ne");
            p.binary("add");
        });
        for hand in [1, 2] {
            p.branch_false(&end, |p| {
                p.host(hw::DUDE_OBJ);
                p.push_i(hand);
                p.host(CRITTER_INVEN_OBJ);
                p.unary("not");
            });
        }
        let armor = p.temp();
        p.host(hw::DUDE_OBJ);
        p.push_i(0);
        p.host(CRITTER_INVEN_OBJ);
        p.store_local(armor);
        let keeper = p.temp();
        p.push_i(STORE_PID);
        p.push_i(0);
        p.push_i(0);
        p.push_i(-1);
        p.host(hw::CREATE_OBJECT_SID);
        p.store_local(keeper);
        p.branch_false(&end, |p| p.fetch_local(keeper));
        p.host(hw::DUDE_OBJ);
        p.fetch_local(keeper);
        p.host(hw::MOVE_OBJ_INVEN_TO_OBJ);
        p.fetch_local(keeper);
        p.host(hw::DUDE_OBJ);
        p.host(hw::MOVE_OBJ_INVEN_TO_OBJ);
        p.fetch_local(keeper);
        p.host(hw::DESTROY_OBJECT);
        let bare = p.label();
        p.branch_false(&bare, |p| p.fetch_local(armor));
        p.host(hw::DUDE_OBJ);
        p.fetch_local(armor);
        p.host(WIELD_OBJ_CRITTER);
        p.place(&bare);
        self.set_global(p, waits, 0);
        p.place(&end);
    }

    /// `PlayBink "<file>"`: sets the video's flag.
    pub(crate) fn play_bink(&mut self, p: &mut Proc, call: &Call) {
        let file = match call.args.first() {
            Some(Expr::Str(id)) => self
                .ctx
                .module
                .texts
                .get(id.0 as usize)
                .map(|t| t.source.clone()),
            _ => None,
        };
        let global = file
            .and_then(|f| self.ctx.module.endings.bink(&f).map(|b| b.global.clone()))
            .and_then(|g| self.ctx.numbers.global(&g));
        match global {
            Some(g) => {
                self.set_global(p, g, 1);
                self.count(
                    Outcome::Compiled,
                    "PlayBink: the video's slide flag set; the slideshow shows it",
                );
            }
            None => self.fallback("PlayBink of a video with no slide; dropped"),
        }
    }

    /// `ExitGame`: the endgame slideshow, when the module has played
    /// videos to show.
    pub(crate) fn exit_game(&mut self, p: &mut Proc) {
        if self.ctx.module.endings.binks.is_empty() {
            self.fallback("ExitGame with no ending videos; dropped");
            return;
        }
        p.host(hw::ENDGAME_SLIDESHOW);
        self.count(
            Outcome::Compiled,
            "ExitGame: the endgame slideshow of the played videos",
        );
    }
}
