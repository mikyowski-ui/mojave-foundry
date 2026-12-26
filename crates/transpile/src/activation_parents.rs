//! Activation parents (`XAPR`, `XAPD`): a placed reference may name others
//! whose activation activates it, after a delay. A switch opens a door, a
//! tripwire sets off a trap, a robot leaves its pod.
//!
//! The source's rule, as its own scripts use it:
//!
//! - The children follow the parent's **default action**: a parent with no
//!   `OnActivate` block passes any activation on; one with such a block
//!   passes it on only when a block calls `Activate` on itself (a tripwire
//!   that is disarmed does not, one that is tripped does).
//! - A child is activated **by the parent**: its `OnActivate` blocks run
//!   with the parent as the action reference (a secret door refuses the
//!   player and opens for its switch), and its own children follow in turn.
//! - A child marked **parent activate only** does not answer the player's
//!   hand. Its lock keeps the hand out, not its parent: the source has
//!   doors locked "needs a key" with no key, opened by a switch.
//!
//! This pass writes [`Activations`]; `codegen::activation` runs it. An
//! activation travels through the child's mailbox
//! ([`crate::actor_state::ACTIVATION_AV`], a campaign global), which the
//! child's program reads on its next tick on its own map, so that a child
//! on another map is activated when that map is loaded. The mailbox holds
//! 1 for the player, 2 for another object, and [`crate::mailbox::FIRST_PARENT`] + `n` for
//! the child's `n`th parent. One activation waits there at a time.
//!
//! - A **delay** is a due time ([`DUE_AV`]), only for a child with one.
//! - A **parent with no object** (a switch below the floor, a deleted
//!   reference) cannot be used. A script that activates it activates its
//!   children at once, when it has no `OnActivate` block; in a chain it is
//!   passed over, its delay added.
//! - A **loop** (two control panels that name each other) ends where the
//!   source ends it: a reference is not activated again by an activation it
//!   passed on itself. Each member of a loop has a mask
//!   ([`WAVE_AV`]) of the members the activation came through.
//! - **Parent activate only** is kept only for a child some parent can
//!   activate in the slice; with none the door would never open, so it
//!   answers the hand (reported).
//!
//! Not lowered, and reported: a child that is not placed and has no
//! children of its own (a light, a sound), and a child whose activation
//! would do nothing (an activator with neither script nor children).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::diag::{Category, Diag};
use crate::ir::{Call, Event, Expr, FormKey, Func, PlacedKind, RefExpr, Script, SimId, SimKind};

/// The pseudo actor value of a child's due time, in game ticks: when an
/// activation waiting in its mailbox from a parent is to run.
pub const DUE_AV: u32 = 0xFC;

/// The pseudo actor value of a loop member's mask: the bits
/// ([`LoopPlace::bit`]) of the members the waiting activation passed.
pub const WAVE_AV: u32 = 0xFB;

/// Game ticks in a second.
const TICKS: f64 = 10.0;

/// The most members of a loop a mask holds.
const LOOP_MEMBERS: usize = 30;

/// One child of a parent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivationLink {
    /// The reference activated.
    pub child: FormKey,
    /// The parent the child names: the activated one, or the last
    /// reference passed over between them.
    pub via: FormKey,
    /// Game ticks from the parent's activation to the child's.
    pub delay: u32,
}

/// A reference's place in a loop of links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopPlace {
    /// Which loop (from 0).
    pub group: u32,
    /// Its bit in the mask, or `None` past the mask's size: the loop's
    /// links to it are cut.
    pub bit: Option<u32>,
}

/// The activation links of the slice.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Activations {
    /// What each reference's activation activates, in the children's
    /// order. Also of references with no object, for the scripts that
    /// activate them.
    pub links: BTreeMap<FormKey, Vec<ActivationLink>>,
    /// Each child's parents ([`ActivationLink::via`]), sorted: the place in
    /// the list is the mailbox value's ([`crate::mailbox::FIRST_PARENT`]).
    pub parents: BTreeMap<FormKey, Vec<FormKey>>,
    /// The references the player's hand does not activate: children only
    /// their parents activate, and doors with no name.
    pub no_hand: BTreeSet<FormKey>,
    /// The inner doors whose open state is kept in a global
    /// ([`crate::actor_state::DOOR_AV`]), by their own program.
    pub doors: BTreeSet<FormKey>,
    /// The children with a delay on some link.
    pub delayed: BTreeSet<FormKey>,
    /// The children whose script asks which object activated them.
    pub asks: BTreeSet<FormKey>,
    /// The references on loops.
    pub loops: BTreeMap<FormKey, LoopPlace>,
}

impl Activations {
    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && self.no_hand.is_empty() && self.doors.is_empty()
    }

    /// Whether a placed object needs a program for its links: it activates
    /// something, something activates it, it refuses the hand, or it
    /// keeps its open state.
    pub fn runs(&self, reference: &FormKey) -> bool {
        self.links.contains_key(reference)
            || self.parents.contains_key(reference)
            || self.no_hand.contains(reference)
            || self.doors.contains(reference)
    }

    /// The mailbox value of an activation of `child` by `via`.
    pub fn code(&self, child: &FormKey, via: &FormKey) -> i32 {
        self.parents
            .get(child)
            .and_then(|list| list.iter().position(|p| p == via))
            .map_or(crate::mailbox::BY_OTHER, |i| {
                crate::mailbox::by_parent(i as i32)
            })
    }

    /// The bits of `parent` and `child` when both are on one loop.
    pub fn on_one_loop(
        &self,
        parent: &FormKey,
        child: &FormKey,
    ) -> Option<(Option<u32>, Option<u32>)> {
        let (a, b) = (self.loops.get(parent)?, self.loops.get(child)?);
        (a.group == b.group).then_some((a.bit, b.bit))
    }
}

/// What stands for a reference in the slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stand {
    /// An object with a program of its own.
    Object,
    /// A critter.
    Critter,
    /// A trigger volume.
    Trigger,
    /// Nothing that can be used.
    Nothing,
}

pub(crate) fn is_activate_on_self(call: &Call) -> bool {
    matches!(&call.func, Func::Known(id) if id.name() == "Activate")
        && matches!(call.on, None | Some(RefExpr::SelfRef))
}

/// Whether some block of a script does the object's default action.
fn passes_on(script: &Script) -> bool {
    script.blocks.iter().any(|b| {
        crate::ir::visit::calls_in_stmts(&b.body)
            .into_iter()
            .any(is_activate_on_self)
    })
}

fn has_on_activate(script: &Script) -> bool {
    script.blocks.iter().any(|b| b.event == Event::OnActivate)
}

/// Whether an `OnActivate` block asks for more of the action reference
/// than whether it is the player.
pub(crate) fn asks_who(script: &Script) -> bool {
    let action = Expr::Ref(RefExpr::Action);
    let player = Expr::Ref(RefExpr::Player);
    script
        .blocks
        .iter()
        .filter(|b| b.event == Event::OnActivate)
        .any(|b| {
            let (mut all, mut of_player) = (0, 0);
            crate::ir::visit::exprs_in_stmts(&b.body, &mut |e| {
                if *e == action {
                    all += 1;
                }
                if let Expr::Binary(_, x, y) = e
                    && ((**x == action && **y == player) || (**x == player && **y == action))
                {
                    of_player += 1;
                }
            });
            all > of_player
                || crate::ir::visit::calls_in_stmts(&b.body)
                    .iter()
                    .any(|c| c.on == Some(RefExpr::Action))
        })
}

/// Whether a script's text has an `OnActivate` block: for a reference with
/// no object, whose script the build does not compile.
fn text_has_on_activate(text: &str) -> bool {
    text.lines().any(|line| {
        let mut words = line.split_whitespace();
        words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("begin"))
            && words
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case("onactivate"))
    })
}

/// The links as the source states them, with what the pass needs to know
/// of each reference.
struct Links<'p, 'a> {
    pass: &'p Pass<'a>,
    /// Children and delays in seconds, by parent.
    children: BTreeMap<&'a FormKey, Vec<(&'a FormKey, f64)>>,
    /// The base of each reference on a link.
    bases: BTreeMap<&'a FormKey, &'a FormKey>,
}

impl Links<'_, '_> {
    fn stand(&self, reference: &FormKey) -> Stand {
        match self.pass.placement(reference) {
            Some(o) if o.trigger.is_some() => Stand::Trigger,
            Some(o) if o.marker => Stand::Nothing,
            Some(o) if o.kind == PlacedKind::Critter => Stand::Critter,
            Some(o) if o.kind == PlacedKind::Item => Stand::Nothing,
            Some(_) => Stand::Object,
            None => Stand::Nothing,
        }
    }

    fn script(&self, reference: &FormKey) -> Option<&Script> {
        let form = self.pass.source.base_scripts.get(self.base(reference)?)?;
        self.pass
            .module
            .scripts
            .get(&SimId::of(SimKind::Script, form))
    }

    fn base(&self, reference: &FormKey) -> Option<&FormKey> {
        self.pass
            .placement(reference)
            .and_then(|o| o.base.as_ref())
            .or_else(|| self.bases.get(reference).copied())
    }

    fn is_terminal(&self, reference: &FormKey) -> bool {
        self.pass
            .placement(reference)
            .is_some_and(|o| o.kind == PlacedKind::Terminal)
    }

    /// Whether the reference has no `OnActivate` block: any activation of
    /// it goes to its children. Read from the compiled script, else (no
    /// object runs it) from its text.
    fn is_plain(&self, reference: &FormKey) -> bool {
        if let Some(script) = self.script(reference) {
            return !has_on_activate(script);
        }
        self.base(reference)
            .and_then(|b| self.pass.source.base_scripts.get(b))
            .and_then(|s| self.pass.source.scripts.get(s))
            .is_none_or(|s| !text_has_on_activate(&s.body.source))
    }

    /// Whether the reference can pass an activation on by itself: used, or
    /// by its own code.
    fn can_pass(&self, reference: &FormKey) -> bool {
        let script = self.script(reference);
        match self.stand(reference) {
            Stand::Object => self.is_plain(reference) || script.is_some_and(passes_on),
            Stand::Critter | Stand::Trigger => script.is_some_and(passes_on),
            Stand::Nothing => false,
        }
    }

    /// Whether an activation of the reference does something of its own.
    fn answers(&self, reference: &FormKey) -> bool {
        let blocks = || self.script(reference).is_some_and(has_on_activate);
        match self.stand(reference) {
            Stand::Object => {
                !self.is_terminal(reference)
                    && (blocks()
                        || self.children.contains_key(reference)
                        || self
                            .pass
                            .placement(reference)
                            .is_some_and(|o| o.kind == PlacedKind::Door || o.opens))
            }
            Stand::Critter => blocks(),
            Stand::Trigger | Stand::Nothing => false,
        }
    }

    /// The children an activation of `parent` reaches: each child that
    /// answers, and through each that does not, its own.
    fn reach(
        &self,
        parent: &FormKey,
        delay: f64,
        seen: &mut BTreeSet<FormKey>,
        out: &mut Vec<ActivationLink>,
        lost: &mut BTreeMap<FormKey, &'static str>,
    ) {
        for (child, more) in self.children.get(parent).into_iter().flatten() {
            let delay = delay + more;
            if seen.contains(*child) {
                continue;
            }
            if self.answers(child) {
                out.push(ActivationLink {
                    child: (*child).clone(),
                    via: parent.clone(),
                    delay: (delay * TICKS).round().min(f64::from(i32::MAX / 2)) as u32,
                });
            } else if self.children.contains_key(*child) && self.is_plain(child) {
                seen.insert((*child).clone());
                self.reach(child, delay, seen, out, lost);
            } else {
                let why = match self.stand(child) {
                    Stand::Nothing | Stand::Trigger => {
                        "activated by its activation parent but not placed: nothing happens"
                    }
                    _ => "its activation parent's activation does nothing to it",
                };
                lost.insert((*child).clone(), why);
            }
        }
    }
}

/// Compiles the slice's links. `named` holds the references some code
/// activates by name (`X.Activate`), `opened` those some code opens
/// (`X.SetOpenState`).
pub fn compile(pass: &mut Pass<'_>, named: &BTreeSet<FormKey>, opened: &BTreeSet<FormKey>) {
    if pass.source.activate_parents.is_empty() && pass.source.nameless_doors.is_empty() {
        return;
    }
    let mut out = Activations::default();
    let mut lost: BTreeMap<FormKey, &'static str> = BTreeMap::new();
    let mut open_by_hand = Vec::new();
    {
        let source = pass.source;
        let mut links = Links {
            pass,
            children: BTreeMap::new(),
            bases: BTreeMap::new(),
        };
        for row in &source.activate_parents {
            links
                .children
                .entry(&row.parent)
                .or_default()
                .push((&row.child, row.delay));
            for (form, base) in [
                (&row.child, &row.child_base),
                (&row.parent, &row.parent_base),
            ] {
                if let Some(base) = base {
                    links.bases.insert(form, base);
                }
            }
        }
        // The parents that can act: by themselves, or for a script that
        // names one with no object.
        let mut live: BTreeSet<FormKey> = BTreeSet::new();
        for parent in links.children.keys().copied() {
            let by_script = named.contains(parent)
                && matches!(links.stand(parent), Stand::Nothing | Stand::Trigger)
                && links.is_plain(parent);
            if !links.can_pass(parent) && !by_script {
                continue;
            }
            let mut reached = Vec::new();
            let mut seen = BTreeSet::from([parent.clone()]);
            links.reach(parent, 0.0, &mut seen, &mut reached, &mut lost);
            if !reached.is_empty() {
                live.insert(parent.clone());
                out.links.insert(parent.clone(), reached);
            }
        }
        for link in out.links.values().flatten() {
            let vias = out.parents.entry(link.child.clone()).or_default();
            if !vias.contains(&link.via) {
                vias.push(link.via.clone());
                vias.sort();
            }
            if link.delay > 0 {
                out.delayed.insert(link.child.clone());
            }
        }
        for child in out.parents.keys() {
            if links.script(child).is_some_and(asks_who) {
                out.asks.insert(child.clone());
            }
        }
        // What the source keeps from the hand refuses it here, unless
        // nothing could open it then.
        let kept: BTreeSet<&FormKey> = source
            .activate_parents
            .iter()
            .filter(|r| r.parent_only)
            .map(|r| &r.child)
            .chain(&source.nameless_doors)
            .collect();
        for form in kept {
            if links.stand(form) != Stand::Object {
                continue;
            }
            let open = source.open_doors.contains(form);
            if open
                || out.parents.contains_key(form)
                || named.contains(form)
                || opened.contains(form)
            {
                out.no_hand.insert(form.clone());
            } else if links.answers(form) {
                open_by_hand.push(form.clone());
            }
        }
        out.loops = loops(&out.links);
    }
    for (child, why) in lost {
        if !out.parents.contains_key(&child) {
            pass.diag(
                Diag::warning(Category::RefOutsideSlice, why.to_owned()).about(child.to_string()),
            );
        }
    }
    for child in open_by_hand {
        pass.diag(
            Diag::warning(
                Category::RefOutsideSlice,
                "the source keeps it from the hand, and nothing here can open it: left to the hand",
            )
            .about(child.to_string()),
        );
    }
    pass.module.activations = out;
}

/// The loops of the links: the references each of which reaches the other,
/// numbered by their first member.
fn loops(links: &BTreeMap<FormKey, Vec<ActivationLink>>) -> BTreeMap<FormKey, LoopPlace> {
    let reach = |from: &FormKey| -> BTreeSet<FormKey> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![from.clone()];
        while let Some(at) = todo.pop() {
            for link in links.get(&at).into_iter().flatten() {
                if seen.insert(link.child.clone()) {
                    todo.push(link.child.clone());
                }
            }
        }
        seen
    };
    let reached: BTreeMap<&FormKey, BTreeSet<FormKey>> =
        links.keys().map(|k| (k, reach(k))).collect();
    let mut out: BTreeMap<FormKey, LoopPlace> = BTreeMap::new();
    let mut group = 0;
    for (from, set) in &reached {
        if !set.contains(*from) || out.contains_key(*from) {
            continue;
        }
        let members = set
            .iter()
            .filter(|m| reached.get(*m).is_some_and(|back| back.contains(*from)));
        for (i, member) in members.enumerate() {
            out.insert(
                member.clone(),
                LoopPlace {
                    group,
                    bit: (i < LOOP_MEMBERS).then(|| 1 << i),
                },
            );
        }
        group += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32) -> FormKey {
        FormKey(format!("testhall.esm:{n:06x}"))
    }

    fn graph(edges: &[(u32, u32)]) -> BTreeMap<FormKey, Vec<ActivationLink>> {
        let mut out: BTreeMap<FormKey, Vec<ActivationLink>> = BTreeMap::new();
        for (a, b) in edges {
            out.entry(key(*a)).or_default().push(ActivationLink {
                child: key(*b),
                via: key(*a),
                delay: 0,
            });
        }
        out
    }

    #[test]
    fn only_references_that_reach_each_other_are_on_a_loop() {
        // 1 leads into the loop 2, 3, 4; 5 hangs off it; 6 and 7 are two.
        let found = loops(&graph(&[
            (1, 2),
            (2, 3),
            (3, 4),
            (4, 2),
            (4, 5),
            (6, 7),
            (7, 6),
        ]));
        let place = |group, bit| LoopPlace {
            group,
            bit: Some(bit),
        };
        assert_eq!(
            found,
            BTreeMap::from([
                (key(2), place(0, 1)),
                (key(3), place(0, 2)),
                (key(4), place(0, 4)),
                (key(6), place(1, 1)),
                (key(7), place(1, 2)),
            ])
        );
    }

    #[test]
    fn a_loop_longer_than_the_mask_is_cut() {
        let ring: Vec<(u32, u32)> = (0..40).map(|i| (i, (i + 1) % 40)).collect();
        let found = loops(&graph(&ring));
        assert_eq!(found.len(), 40);
        assert_eq!(found.values().filter(|p| p.bit.is_some()).count(), 30);
        assert_eq!(found[&key(29)].bit, Some(1 << 29));
        assert_eq!(found[&key(30)].bit, None);
    }

    #[test]
    fn a_scripts_text_shows_an_on_activate_block() {
        assert!(text_has_on_activate(
            "scn A\n\n  BEGIN  OnActivate ; used\nend"
        ));
        assert!(!text_has_on_activate(
            "scn A\n; begin OnActivate\nbegin GameMode\nend"
        ));
        assert!(!text_has_on_activate("begin OnActivated\nend"));
    }
}
