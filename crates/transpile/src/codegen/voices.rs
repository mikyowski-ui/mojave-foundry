//! The voice of a talking activator and the talk a script asks it for
//! ([`crate::voices`]).

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::actor_state::{ACTIVATION_AV, av_global};
use crate::ir::{Call, Expr, FormKey, RefExpr, SimId, SimKind, Talker};
use crate::mailbox::{self, BY_NAMED, BY_TALK};
use crate::numbering::ProgramKey;
use crate::voices::{VOICE_AV, now_global};

/// The procedure an object talks in.
pub const TALK_PROC: &str = "talk_p_proc";

impl Gen<'_, '_> {
    /// What scripts make of the running object, when it is a talking
    /// activator with a dialogue.
    pub(crate) fn own_talker(&self) -> Option<&Talker> {
        match &self.key {
            ProgramKey::Object { base, .. } if self.dialogue.is_some() => {
                self.ctx.module.talkers.get(base)
            }
            _ => None,
        }
    }

    /// Whether the default action of the running object is its talk.
    pub(crate) fn talks_as_object(&self) -> bool {
        matches!(&self.key, ProgramKey::Object { .. }) && self.dialogue.is_some()
    }

    fn talker_at(&self, reference: &FormKey) -> Option<(FormKey, &Talker)> {
        let placement = &self.ctx.facts.placement;
        let object = placement.of_reference(reference).find(|o| !o.presence)?;
        let base = object.base.clone()?;
        let talker = self.ctx.module.talkers.get(&base)?;
        Some((base, talker))
    }

    /// `X.StartConversation player [topic]` of a talking activator: its
    /// mailbox takes the request.
    pub(crate) fn ask_to_talk(&mut self, p: &mut Proc, call: &Call) -> bool {
        let (Some(RefExpr::Placed(reference)), Some(Expr::Ref(RefExpr::Player))) =
            (&call.on, call.args.first())
        else {
            return false;
        };
        let Some((base, talker)) = self.talker_at(reference) else {
            return false;
        };
        let Some(dialogue) = self.ctx.module.dialogues.get(&base) else {
            return false;
        };
        let topic = match call.args.get(1) {
            Some(Expr::Form(form)) => Some(SimId::of(SimKind::Topic, form)),
            _ => None,
        }
        .filter(|t| talker.topics.contains(t))
        .and_then(|t| dialogue.topics.keys().position(|k| *k == t))
        .map_or(0, |t| t as i32 + 1);
        let Some(mailbox) = self
            .ctx
            .numbers
            .global(&av_global(reference, ACTIVATION_AV))
        else {
            return false;
        };
        self.set_global(p, mailbox, mailbox::by_talk(topic));
        self.ask_reading(p, mailbox);
        true
    }

    /// `X.SetTalkingActivatorActor [person]`: the voice X has from now on.
    pub(crate) fn set_voice(&mut self, p: &mut Proc, call: &Call) -> bool {
        let (talker, references) = match &call.on {
            Some(RefExpr::Placed(r)) => match self.talker_at(r) {
                Some((_, talker)) => (talker.clone(), vec![r.clone()]),
                None => return false,
            },
            None | Some(RefExpr::SelfRef) => match self.own_talker() {
                Some(talker) => (talker.clone(), self.own_references()),
                None => return false,
            },
            _ => return false,
        };
        let person = match call.args.first() {
            None => 0,
            Some(Expr::Ref(RefExpr::Placed(person))) => {
                match talker.voices.iter().position(|v| v.reference == *person) {
                    Some(k) => k as i32 + 1,
                    None => return false,
                }
            }
            _ => return false,
        };
        if talker.voices.is_empty() {
            return false;
        }
        let named = matches!(call.on, Some(RefExpr::Placed(_)));
        self.each_voice(p, &references, named, &mut |g, p, voice| {
            g.set_global(p, voice, person);
        });
        true
    }

    /// Runs `body` with the voice global of the reference that is meant: the
    /// one named, or the one the running object is.
    fn each_voice(
        &mut self,
        p: &mut Proc,
        references: &[FormKey],
        named: bool,
        body: &mut dyn FnMut(&mut Self, &mut Proc, u32),
    ) {
        let end = p.label();
        for reference in references {
            let Some(voice) = self.ctx.numbers.global(&av_global(reference, VOICE_AV)) else {
                continue;
            };
            if named || references.len() == 1 {
                body(self, p, voice);
                continue;
            }
            let Some(at) = self.spot_of(reference) else {
                continue;
            };
            let next = p.label();
            Self::unless_self_at(p, &at, &next);
            body(self, p, voice);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
    }

    /// At the start of a talk: whose voice it has. Jumps to `silent` when
    /// no script has given the activator one. Nothing, and false, for any
    /// other speaker.
    pub(crate) fn takes_voice(&mut self, p: &mut Proc, silent: &str) -> bool {
        if self.own_talker().is_none_or(|t| t.voices.is_empty()) {
            return false;
        }
        let Some(now) = self.ctx.numbers.global(&now_global()) else {
            return false;
        };
        self.set_global(p, now, 0);
        let references = self.own_references();
        self.each_voice(p, &references, false, &mut |g, p, voice| {
            g.set_global_with(p, now, |g, p| g.get_global(p, voice));
        });
        p.branch_false(silent, |p| {
            p.push_i(now as i32);
            p.host(hw::GLOBAL_VAR);
        });
        true
    }

    /// After a talk nobody speaks: the voice of the running talk is none.
    pub(crate) fn leaves_voice(&mut self, p: &mut Proc) {
        if let Some(now) = self.ctx.numbers.global(&now_global()) {
            self.set_global(p, now, 0);
        }
    }

    /// The request in the temporary `v`, when it is one to talk: the talk
    /// opens, on the topic asked for, and the read ends (`next`).
    pub(crate) fn talks_when_asked(&mut self, p: &mut Proc, v: u32, next: &str) {
        let Some(topics) = self.own_talker().map(|t| !t.topics.is_empty()) else {
            return;
        };
        let other = p.label();
        p.branch_false(&other, |p| {
            p.fetch_local(v);
            p.push_i(BY_TALK);
            p.binary("ge");
        });
        let who = &self.ctx.module.activators;
        if self.own_references().iter().any(|r| who.contains_key(r)) {
            // Its script asks who activates it: that is no request to talk.
            p.branch_false(&other, |p| {
                p.fetch_local(v);
                p.push_i(BY_NAMED);
                p.binary("lt");
            });
        }
        if topics {
            let fg = self.asm.pvar("d_fg", 0);
            p.fetch_local(v);
            p.push_i(BY_TALK);
            p.binary("sub");
            p.store_global(fg);
        }
        p.call_stmt(TALK_PROC);
        p.jump(next);
        p.place(&other);
    }
}
