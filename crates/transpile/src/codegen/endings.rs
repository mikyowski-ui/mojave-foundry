//! The endgame slides' calls ([`crate::ending`], contracts 11.18): the
//! `SayTo` that starts a narrated chain, `PlayBink` and `ExitGame`.

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Call, Expr, RefExpr, SimId, SimKind};
use crate::lowered::Outcome;

impl Gen<'_, '_> {
    /// A `SayTo` (or `Say`) of a topic that starts an ending chain: for
    /// each slot in narration order, the 1-based index of the first line
    /// whose condition (folded for the speaker, as its dialogue keeps it)
    /// holds goes into the slot's global, 0 when none does; then the
    /// endgame slideshow is requested. `false` when the call starts no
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
            self.set_global(p, g, 0);
            p.place(&done);
        }
        p.host(hw::ENDGAME_SLIDESHOW);
        self.count(
            Outcome::Compiled,
            "SayTo starting an ending chain: each slot's line picked into its global, then the \
             endgame slideshow",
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
        p.push_i(0);
        p.host(hw::MOD_CHARACTER_EDITOR);
        let result = p.temp();
        p.store_local(result);
        p.branch_false(&skip, |p| {
            p.fetch_local(result);
            p.push_i(1);
            p.binary("eq");
        });
        self.set_global(p, done, 1);
        p.place(&skip);
        self.count(
            Outcome::Compiled,
            "character creation menu: the engine's character editor, until Done",
        );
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
