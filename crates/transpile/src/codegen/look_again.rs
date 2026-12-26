//! A trigger looks again when somebody it waits for appears
//! (contracts 14.119).
//!
//! A trigger volume looks for the people and things its blocks name at map
//! entry and at map updates, and who is hidden is not in it (contracts
//! 14.83). Whoever is shown after that look, or is put onto a hex without a
//! step, would wait for the next scheduled update (a minute of game time).
//! So the code that shows or moves one of them asks for a map update
//! (`mod_request_map_update`: one, once the running procedure has ended).
//! The volume's own flag keeps an entry one entry.
//!
//! Only who is named by a volume on a map he is placed on is asked for
//! ([`waited_for`]), and only when he really changes: hidden before and
//! shown now, or on another hex than before. Someone shown on every tick
//! asks once. What counts is the object's own state, not the program's
//! flag for it: on a map loaded from its saved state the engine takes no
//! visibility until the load has ended (`locals::ENTERED`).

use std::collections::BTreeSet;

use super::asm::Proc;
use super::generator::Gen;
use super::words::{self as hw};
use crate::ir::{Event, FormKey, Module, RefExpr};
use crate::lowered::LowerFacts;

/// The references some trigger volume waits for: named by a filter of its
/// trigger blocks, or by a block without one (contracts 14.60), and placed
/// (also as a presence copy) on the volume's map.
pub(crate) fn waited_for(module: &Module, facts: &LowerFacts) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    for volume in &facts.placement.objects {
        if volume.trigger.is_none() {
            continue;
        }
        let Some(script) = volume
            .base
            .as_ref()
            .and_then(|b| facts.base_scripts.get(b))
            .and_then(|s| module.scripts.get(s))
        else {
            continue;
        };
        let mut named = crate::numbering::trigger_names(&script.blocks);
        named.extend(script.blocks.iter().filter_map(|b| match &b.event {
            Event::OnTrigger {
                by: Some(RefExpr::Placed(r)),
            }
            | Event::OnTriggerEnter {
                by: Some(RefExpr::Placed(r)),
            }
            | Event::OnTriggerLeave {
                by: Some(RefExpr::Placed(r)),
            } => Some(r.clone()),
            _ => None,
        }));
        for form in named {
            if facts
                .placement
                .of_reference(&form)
                .any(|o| o.map == volume.map)
            {
                out.insert(form);
            }
        }
    }
    out
}

impl Gen<'_, '_> {
    /// Whether a trigger waits for `form`.
    pub(super) fn is_waited_for(&self, form: &FormKey) -> bool {
        self.ctx.waited_for.contains(form)
    }

    /// Whether a trigger waits for the running object (one of the
    /// program's references).
    pub(super) fn self_is_waited_for(&self) -> bool {
        self.scope.has_self
            && !self.ctx.waited_for.is_empty()
            && self.own_references().iter().any(|r| self.is_waited_for(r))
    }

    /// Whether a trigger waits for what `on` is, or may be at run time.
    pub(super) fn may_be_waited_for(&self, on: &Option<RefExpr>) -> bool {
        match on {
            None | Some(RefExpr::SelfRef) => self.self_is_waited_for(),
            Some(RefExpr::Placed(form)) => self.is_waited_for(form),
            Some(RefExpr::Player) => false,
            Some(_) => self.held_subjects(on).is_some_and(|(forms, own)| {
                forms.iter().any(|f| self.is_waited_for(f)) || (own && self.self_is_waited_for())
            }),
        }
    }

    /// Asks for the map update in which the triggers look again.
    pub(super) fn look_again(p: &mut Proc) {
        p.host(hw::MOD_REQUEST_MAP_UPDATE);
        p.pop();
    }

    /// `set_obj_visibility(object, hidden)`, `push` pushing `hidden`; with
    /// `asks`, a request to look again when it shows a hidden object.
    pub(super) fn set_hidden(
        &mut self,
        p: &mut Proc,
        asks: bool,
        object: impl Fn(&mut Proc),
        push: impl FnOnce(&mut Self, &mut Proc),
    ) {
        if !asks {
            object(p);
            push(self, p);
            p.host(hw::SET_OBJ_VISIBILITY);
            return;
        }
        let hidden = p.temp();
        push(self, p);
        p.store_local(hidden);
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            object(p);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
            p.unary("not");
            p.fetch_local(hidden);
            p.unary("not");
            p.binary("band");
        });
        Self::look_again(p);
        p.place(&skip);
        object(p);
        p.fetch_local(hidden);
        p.host(hw::SET_OBJ_VISIBILITY);
    }

    /// The running object shows itself.
    pub(super) fn show_self(&mut self, p: &mut Proc) {
        let asks = !self.scope.judging && self.self_is_waited_for();
        self.set_hidden(p, asks, |p| p.host(hw::SELF_OBJ), |_, p| p.push_i(0));
    }

    /// Pushes whether the running object is visible.
    pub(super) fn push_visible(p: &mut Proc) {
        p.push_i(hw::OBJECT_TRAIT);
        p.host(hw::SELF_OBJ);
        p.push_i(hw::VISIBLE);
        p.host(hw::HAS_TRAIT);
    }

    /// Runs `body`, several rules that show or hide the running object one
    /// after the other: a request to look again when it is visible after
    /// them all and was not before. A map update runs such rules itself, so
    /// one that only shows for the next to hide must not ask for another.
    pub(super) fn appearing(&mut self, p: &mut Proc, body: impl FnOnce(&mut Self, &mut Proc)) {
        if !self.self_is_waited_for() {
            body(self, p);
            return;
        }
        let before = p.temp();
        Self::push_visible(p);
        p.store_local(before);
        let outer = std::mem::replace(&mut self.scope.judging, true);
        body(self, p);
        self.scope.judging = outer;
        let skip = p.label();
        p.branch_false(&skip, |p| {
            Self::push_visible(p);
            p.fetch_local(before);
            p.unary("not");
            p.binary("band");
        });
        Self::look_again(p);
        p.place(&skip);
    }

    /// Runs `body`, which may move `object` without a step; with `asks`, a
    /// request to look again when it then stands on another hex.
    pub(super) fn moving(
        &mut self,
        p: &mut Proc,
        asks: bool,
        object: impl Fn(&mut Proc),
        body: impl FnOnce(&mut Self, &mut Proc),
    ) {
        if !asks {
            body(self, p);
            return;
        }
        let at = |p: &mut Proc| {
            object(p);
            p.host(hw::TILE_NUM);
            object(p);
            p.host(hw::ELEVATION);
            p.push_i(HEXES);
            p.binary("mul");
            p.binary("add");
        };
        let before = p.temp();
        at(p);
        p.store_local(before);
        body(self, p);
        let skip = p.label();
        p.branch_false(&skip, |p| {
            at(p);
            p.fetch_local(before);
            p.binary("ne");
        });
        Self::look_again(p);
        p.place(&skip);
    }
}

/// The hexes of one elevation.
const HEXES: i32 = 40_000;
