//! Enable groups (spec 8.3), locks (9.3), terminals (9.1) and notes (9.2).

use std::collections::BTreeMap;

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::ir::{FormKey, PlacedKind, RefExpr, SimId};
use crate::lowered::Outcome;

/// One child of a group as the reference table of spec 8.3 holds it.
#[derive(Debug, Clone)]
struct TableRow {
    reference: FormKey,
    map: u32,
    hex: u32,
    elevation: u8,
    pid: u32,
    opposite: bool,
}

/// A lock's required Lockpick level and its experience index (spec 9.3).
pub(crate) fn lock_requirement(level: u8) -> (i32, usize) {
    match level {
        0 => (0, 0),
        1..=25 => (25, 1),
        26..=50 => (50, 2),
        51..=75 => (75, 3),
        _ => (100, 4),
    }
}

impl Gen<'_, '_> {
    /// The group applier procedure's name, generated with the program.
    pub fn group_proc(&mut self, group: &SimId) -> String {
        let index = self
            .ctx
            .module
            .groups
            .keys()
            .position(|g| g == group)
            .unwrap_or(0);
        let name = format!("grp_{}", index + 1);
        self.pending_procs.insert(name.clone());
        name
    }

    fn group_rows(&mut self, group: &SimId) -> Vec<TableRow> {
        let module = self.ctx.module;
        let mut members: Vec<(FormKey, bool)> = module
            .state
            .values()
            .flatten()
            .filter(|row| &row.group == group && !row.mobile)
            .map(|row| (row.reference.clone(), row.opposite))
            .collect();
        if members.is_empty() {
            let Some(g) = module.groups.get(group) else {
                return Vec::new();
            };
            members = g.children.clone();
            if !members.iter().any(|(c, _)| c == &group.form) {
                members.push((group.form.clone(), false));
            }
        }
        let mut rows = Vec::new();
        for (child, opposite) in members {
            let Some(object) = self.ctx.facts.placement.of_reference(&child).next() else {
                continue;
            };
            if object.kind == PlacedKind::Critter {
                // Critters apply their own state (spec 8.3).
                continue;
            }
            if let Some(pid) = object.pid {
                rows.push(TableRow {
                    reference: child.clone(),
                    map: object.map_number,
                    hex: object.hex,
                    elevation: object.elevation,
                    pid,
                    opposite,
                });
            }
        }
        rows
    }

    /// The reference table of a group (spec 8.3): every child on the
    /// current map is shown or hidden by the group's state; `only` keeps
    /// the rows of one map.
    pub fn apply_group(&mut self, p: &mut Proc, group: &SimId, only: Option<u32>) {
        let rows = self.group_rows(group);
        if rows.iter().all(|r| only.is_some_and(|m| m != r.map)) {
            return;
        }
        let Some(g) = self.global(group) else {
            return;
        };
        let mut by_map: BTreeMap<u32, Vec<TableRow>> = BTreeMap::new();
        for row in rows {
            if only.is_none_or(|m| m == row.map) {
                by_map.entry(row.map).or_default().push(row);
            }
        }
        for (map, rows) in by_map {
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            for row in rows {
                p.push_i(row.hex as i32);
                p.push_i(i32::from(row.elevation));
                p.push_i(row.pid as i32);
                p.host(hw::TILE_CONTAINS_PID_OBJ);
                let list = self.memberships(&row.reference);
                if list.len() > 1 {
                    // A child with a state of its own: hidden when any of
                    // its groups' rules hides it.
                    self.push_hidden(p, &list);
                } else {
                    self.get_global(p, g);
                    p.push_i(0);
                    p.binary(if row.opposite { "ne" } else { "eq" });
                }
                p.host(hw::SET_OBJ_VISIBILITY);
                self.count_in(Section::State, Outcome::Compiled, "");
            }
            p.place(&skip);
        }
    }

    /// After `group`'s state changed: asks the engine to run the map-update
    /// scripts once the running procedure returns (`mod_request_map_update`,
    /// gap U) when a critter other than `except` is a child of the group. A
    /// critter applies its own group state (spec 8.3) at map entry and in
    /// its `map_update_p_proc`, so without the request it would show or hide
    /// only at the next scheduled map update or map entry. `except` is the
    /// reference the caller shows or hides at once. Emits nothing for a
    /// group with no other critter child.
    fn request_update_for(&mut self, p: &mut Proc, group: &SimId, except: Option<&FormKey>) {
        let is_mobile_other = |form: &FormKey| {
            Some(form) != except
                && self
                    .ctx
                    .numbers
                    .slots
                    .get(form)
                    .is_some_and(|s| s.mobile && s.placed.is_some())
        };
        let critter_member = is_mobile_other(&group.form)
            || self.ctx.groups_of_child.iter().any(|(child, groups)| {
                groups.iter().any(|(g, _)| g == group) && is_mobile_other(child)
            });
        if critter_member {
            p.host(hw::MOD_REQUEST_MAP_UPDATE);
            p.pop();
        }
    }

    /// The groups whose rules decide whether `form` shows, with the
    /// opposite flag: the group it parents (its own state; a child some
    /// code switches on its own has one, `build::groups`) first, then the
    /// groups it is a child of. Shown only when every rule says shown.
    pub(crate) fn memberships(&self, form: &FormKey) -> Vec<(SimId, bool)> {
        let own = self.group_of(form);
        let mut out: Vec<(SimId, bool)> = own.iter().map(|g| (g.clone(), false)).collect();
        for (group, opposite) in self.ctx.groups_of_child.get(form).into_iter().flatten() {
            if !out.iter().any(|(g, _)| g == group) {
                out.push((group.clone(), *opposite));
            }
        }
        out
    }

    /// Pushes 1 when a rule of `list` hides the reference (its group's
    /// state 0, or not 0 for an opposite child), else 0. False, with
    /// nothing pushed, when no group of the list has a global.
    pub(crate) fn push_hidden(&mut self, p: &mut Proc, list: &[(SimId, bool)]) -> bool {
        let mut pushed = 0;
        for (group, opposite) in list {
            let Some(g) = self.ctx.numbers.global(group) else {
                continue;
            };
            self.get_global(p, g);
            p.push_i(0);
            p.binary(if *opposite { "ne" } else { "eq" });
            if pushed > 0 {
                p.binary("bor");
            }
            pushed += 1;
        }
        pushed > 0
    }

    /// Pushes whether `form` is hidden after its own state was set to
    /// `enable`: the constant when its own group alone decides, else the
    /// rules of all its groups.
    fn push_hidden_after(&mut self, p: &mut Proc, form: &FormKey, enable: bool) {
        let list = self.memberships(form);
        if list.len() <= 1 || !self.push_hidden(p, &list) {
            p.push_i(i32::from(!enable));
        }
    }

    /// The reference a state call runs on, with a linked reference the
    /// slice knows (of a placed reference, or the running object's single
    /// one) resolved to it.
    pub(crate) fn state_subject(&self, on: &Option<RefExpr>) -> Option<RefExpr> {
        match on {
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(form) => self
                    .linked_target(form)
                    .map(RefExpr::Placed)
                    .or_else(|| on.clone()),
                RefExpr::SelfRef if self.scope.has_self => match self.own_linked() {
                    Ok(list) if list.len() == 1 && list[0].0.is_none() => {
                        Some(RefExpr::Placed(list[0].1.clone()))
                    }
                    _ => on.clone(),
                },
                _ => on.clone(),
            },
            _ => on.clone(),
        }
    }

    /// `Enable` / `Disable` (spec 8.3).
    pub fn enable(&mut self, p: &mut Proc, on: &Option<RefExpr>, enable: bool) {
        let on = &self.state_subject(on);
        if let Some(RefExpr::Placed(form)) = on
            && let Some(group) = self.group_of(form)
        {
            if let Some(g) = self.global(&group) {
                self.set_global(p, g, i32::from(enable));
                let proc = self.group_proc(&group);
                p.call_stmt(&proc);
                self.request_update_for(p, &group, Some(form));
                // A critter shows or hides itself at once when it stands
                // here (its own program applies the state on its other
                // maps).
                let critter = self
                    .ctx
                    .numbers
                    .slots
                    .get(form)
                    .is_some_and(|s| s.mobile && s.placed.is_some());
                if critter {
                    let form = form.clone();
                    self.with_object(p, on, |g, p, t| {
                        p.fetch_local(t);
                        g.push_hidden_after(p, &form, enable);
                        p.host(hw::SET_OBJ_VISIBILITY);
                    });
                }
            }
            self.count_in(Section::State, Outcome::Compiled, "");
            return;
        }
        if matches!(on, None | Some(RefExpr::SelfRef)) && self.enable_self(p, enable) {
            self.count_in(Section::State, Outcome::Compiled, "");
            return;
        }
        if let Some(RefExpr::Placed(form)) = on
            && self
                .ctx
                .numbers
                .slots
                .get(form)
                .and_then(|s| s.placed.as_ref())
                .is_none()
        {
            // Placed on a map the slice does not build: nothing to show
            // or hide here (and no group: a group needs a child in the
            // slice).
            self.count_in(
                Section::State,
                Outcome::Dropped,
                "Enable/Disable of a reference outside the slice: no effect",
            );
            return;
        }
        self.with_object(p, on, |_, p, t| {
            p.fetch_local(t);
            p.push_i(i32::from(!enable));
            p.host(hw::SET_OBJ_VISIBILITY);
        });
        self.count_in(
            Section::State,
            Outcome::Fallback,
            "Enable/Disable of a reference in no group: applied on the current map only",
        );
    }

    /// `Enable` / `Disable` run on the running object: the group of its own
    /// reference (a critter's instance by its slot). False, with nothing
    /// emitted, when one of the program's references parents no group. An
    /// object program with several (it keeps no slot) finds the running
    /// one by where it stands ([`Self::own_spots`]).
    fn enable_self(&mut self, p: &mut Proc, enable: bool) -> bool {
        if !self.scope.has_self {
            return false;
        }
        let own = self.own_references();
        let mut groups: Vec<(u32, SimId, FormKey)> = Vec::new();
        for reference in &own {
            let Some(group) = self.group_of(reference) else {
                return false;
            };
            let k = self.ctx.numbers.slots.get(reference).map_or(0, |s| s.k);
            groups.push((k, group, reference.clone()));
        }
        let critter = self.actor.is_some();
        match groups.as_slice() {
            [] => return false,
            [(_, group, reference)] => {
                let (group, reference) = (group.clone(), reference.clone());
                let Some(g) = self.ctx.numbers.global(&group) else {
                    return false;
                };
                self.set_global(p, g, i32::from(enable));
                let proc = self.group_proc(&group);
                p.call_stmt(&proc);
                self.request_update_for(p, &group, Some(&reference));
                if critter {
                    p.host(hw::SELF_OBJ);
                    self.push_hidden_after(p, &reference, enable);
                    p.host(hw::SET_OBJ_VISIBILITY);
                }
            }
            _ if !critter => {
                let Some(spots) = self.own_spots() else {
                    return false;
                };
                let end = p.label();
                for (reference, spot) in spots {
                    let Some((group, g)) =
                        groups.iter().find(|(_, _, r)| *r == reference).and_then(
                            |(_, group, _)| Some((group.clone(), self.ctx.numbers.global(group)?)),
                        )
                    else {
                        continue;
                    };
                    let next = p.label();
                    Self::unless_self_at(p, &spot, &next);
                    self.set_global(p, g, i32::from(enable));
                    let proc = self.group_proc(&group);
                    p.call_stmt(&proc);
                    self.request_update_for(p, &group, Some(&reference));
                    p.jump(&end);
                    p.place(&next);
                }
                p.place(&end);
            }
            _ if groups.iter().any(|(k, _, _)| *k == 0) => return false,
            _ => {
                let end = p.label();
                for (k, group, reference) in groups {
                    let Some(g) = self.ctx.numbers.global(&group) else {
                        continue;
                    };
                    let next = p.label();
                    p.branch_false(&next, |p| {
                        p.push_i(locals::SLOT as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(k as i32);
                        p.binary("eq");
                    });
                    self.set_global(p, g, i32::from(enable));
                    let proc = self.group_proc(&group);
                    p.call_stmt(&proc);
                    self.request_update_for(p, &group, Some(&reference));
                    p.host(hw::SELF_OBJ);
                    self.push_hidden_after(p, &reference, enable);
                    p.host(hw::SET_OBJ_VISIBILITY);
                    p.jump(&end);
                    p.place(&next);
                }
                p.place(&end);
            }
        }
        true
    }

    /// Whether [`Self::apply_self_groups`] emits anything: some placement
    /// of this critter program's base belongs to (parents or is a child of)
    /// a group with a global.
    pub fn has_self_groups(&self) -> bool {
        let Some(base) = self.actor.as_ref() else {
            return false;
        };
        self.ctx
            .numbers
            .slots
            .iter()
            .filter(|(_, s)| s.placed.as_ref().and_then(|o| o.base.as_ref()) == Some(base))
            .any(|(form, _)| {
                self.memberships(form)
                    .iter()
                    .any(|(g, _)| self.ctx.numbers.global(g).is_some())
            })
    }

    /// In a critter program: hide or show this instance by every group its
    /// placements belong to (either as group parent or as enable child,
    /// spec 8.3).
    pub fn apply_self_groups(&mut self, p: &mut Proc) {
        let Some(base) = self.actor.clone() else {
            return;
        };
        let entries: Vec<(u32, SimId, bool, FormKey)> = self
            .ctx
            .numbers
            .slots
            .iter()
            .filter(|(_, s)| s.placed.as_ref().and_then(|o| o.base.as_ref()) == Some(&base))
            .flat_map(|(form, s)| {
                self.memberships(form)
                    .into_iter()
                    .map(move |(g, o)| (s.k, g, o, form.clone()))
            })
            .collect();
        let mut done: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        for (k, group, opposite, form) in entries {
            // A child with a state of its own: one rule over all its
            // groups, once per instance.
            let list = self.memberships(&form);
            if list.len() > 1 {
                if !done.insert(k) {
                    continue;
                }
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
                p.host(hw::SELF_OBJ);
                if self.push_hidden(p, &list) {
                    p.host(hw::SET_OBJ_VISIBILITY);
                } else {
                    p.pop();
                }
                p.place(&skip);
                self.count_in(Section::State, Outcome::Compiled, "");
                continue;
            }
            let Some(g) = self.global(&group) else {
                continue;
            };
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k as i32);
                p.binary("eq");
            });
            p.host(hw::SELF_OBJ);
            self.get_global(p, g);
            p.push_i(0);
            p.binary(if opposite { "ne" } else { "eq" });
            p.host(hw::SET_OBJ_VISIBILITY);
            p.place(&skip);
            self.count_in(Section::State, Outcome::Compiled, "");
        }
    }

    /// Jumps to `label` while the running critter instance is disabled by
    /// its enable groups (the rule [`Self::apply_self_groups`] applies):
    /// a disabled actor neither fights nor runs its packages. Emits
    /// nothing for an actor in no group.
    pub fn when_disabled(&mut self, p: &mut Proc, label: &str) -> bool {
        let Some(base) = self.actor.clone() else {
            return false;
        };
        let entries: Vec<(u32, FormKey)> = self
            .ctx
            .numbers
            .slots
            .iter()
            .filter(|(_, s)| s.placed.as_ref().and_then(|o| o.base.as_ref()) == Some(&base))
            .filter(|(form, _)| !self.memberships(form).is_empty())
            .map(|(form, s)| (s.k, form.clone()))
            .collect();
        let mut any = false;
        for (k, form) in entries {
            let list = self.memberships(&form);
            if list.is_empty() {
                continue;
            }
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k as i32);
                p.binary("eq");
            });
            let mut pushed = false;
            p.branch_false(&next, |p| {
                pushed = self.push_hidden(p, &list);
                if !pushed {
                    p.push_i(0);
                }
            });
            p.jump(label);
            any |= pushed;
            p.place(&next);
        }
        any
    }

    // ---- locks -------------------------------------------------------------

    /// `use_p_proc` part of a lock: the key opens it (spec 9.3).
    pub fn lock_use(&mut self, p: &mut Proc, key: &Option<FormKey>) {
        let Some(key) = key else {
            return;
        };
        let Some(&pid) = self.ctx.numbers.pids.get(key) else {
            self.count_in(
                Section::Terminals,
                Outcome::Dropped,
                "lock key with no PID: the lock is left to the skill",
            );
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_IS_LOCKED);
        });
        p.branch_false(&skip, |p| {
            p.host(hw::DUDE_OBJ);
            p.push_i(pid as i32);
            p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
        });
        p.host(hw::SELF_OBJ);
        p.host(hw::OBJ_UNLOCK);
        let label = self.label(15);
        self.message_str(p, label);
        p.host(hw::DISPLAY_MSG);
        p.place(&skip);
        self.count_in(Section::Terminals, Outcome::Compiled, "");
    }

    /// `use_skill_on_p_proc` part of a lock: Lockpick at the level.
    pub fn lock_skill(&mut self, p: &mut Proc, level: u8) {
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::ACTION_BEING_USED);
            p.push_i(9);
            p.binary("eq");
        });
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_IS_LOCKED);
        });
        let hard = p.label();
        let done = p.label();
        if level == 255 {
            p.jump(&hard);
        } else {
            let (required, xp) = lock_requirement(level);
            let xp = self.ctx.settings.lockpick_xp[xp];
            p.branch_false(&hard, |p| {
                p.host(hw::DUDE_OBJ);
                p.push_i(9);
                p.host(hw::HAS_SKILL);
                p.push_i(required);
                p.binary("ge");
            });
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_UNLOCK);
            if xp > 0 {
                p.push_i(xp);
                p.host(hw::GIVE_EXP_POINTS);
            }
            p.jump(&done);
        }
        p.place(&hard);
        let label = self.label(16);
        self.message_str(p, label);
        p.host(hw::DISPLAY_MSG);
        p.place(&done);
        p.host(hw::SCRIPT_OVERRIDES);
        p.place(&skip);
        self.count_in(Section::Terminals, Outcome::Compiled, "");
    }

    // ---- terminals ---------------------------------------------------------

    /// The menus of a terminal program, each with the first menu that
    /// opens it.
    pub(super) fn menu_nodes(&self, menus: &[SimId]) -> Vec<(SimId, Option<usize>)> {
        menus
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let parent = (i > 0)
                    .then(|| {
                        menus.iter().position(|m| {
                            self.ctx.module.terminals.get(m).is_some_and(|t| {
                                t.items.iter().any(|item| item.submenu.as_ref() == Some(id))
                            })
                        })
                    })
                    .flatten();
                (id.clone(), parent)
            })
            .collect()
    }

    /// The terminal and its sub-terminals, breadth first, with each node's
    /// parent.
    pub(super) fn terminal_nodes(&self, root: &SimId) -> Vec<(SimId, Option<usize>)> {
        let mut nodes: Vec<(SimId, Option<usize>)> = vec![(root.clone(), None)];
        let mut at = 0;
        while at < nodes.len() {
            let id = nodes[at].0.clone();
            if let Some(t) = self.ctx.module.terminals.get(&id) {
                for item in &t.items {
                    if let Some(sub) = &item.submenu
                        && self.ctx.module.terminals.contains_key(sub)
                        && !nodes.iter().any(|(n, _)| n == sub)
                    {
                        nodes.push((sub.clone(), Some(at)));
                    }
                }
            }
            at += 1;
        }
        nodes
    }

    // ---- notes -------------------------------------------------------------

    /// A note's text as one reply (its first 899 bytes are shown).
    pub fn note_text(&self, note: &SimId) -> Option<String> {
        let note = self.ctx.module.notes.get(note)?;
        match &note.body {
            crate::ir::NoteBody::Text(t) => Some(self.text(*t)),
            crate::ir::NoteBody::Voice { topic: Some(topic) } => {
                let text = self.topic_text(topic);
                (!text.is_empty()).then_some(text)
            }
            _ => note.title.map(|t| self.text(t)),
        }
    }

    /// A topic's responses joined, for voice notes (spec 9.2).
    pub fn topic_text(&self, topic: &SimId) -> String {
        let Some(topic) = self.ctx.module.topics.get(topic) else {
            return String::new();
        };
        let mut lines = Vec::new();
        for info in &topic.infos {
            if let Some(info) = self.ctx.module.infos.get(info) {
                for response in &info.responses {
                    lines.push(self.text(response.text));
                }
            }
        }
        lines.join(" ")
    }
}
