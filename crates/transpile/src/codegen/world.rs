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
                self.get_global(p, g);
                p.push_i(0);
                p.binary(if row.opposite { "ne" } else { "eq" });
                p.host(hw::SET_OBJ_VISIBILITY);
                self.count_in(Section::State, Outcome::Compiled, "");
            }
            p.place(&skip);
        }
    }

    /// `Enable` / `Disable` (spec 8.3).
    pub fn enable(&mut self, p: &mut Proc, on: &Option<RefExpr>, enable: bool) {
        let on = &match on {
            // The linked reference of a placed one, when the slice knows it.
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(form) => self
                    .linked_target(form)
                    .map(RefExpr::Placed)
                    .or_else(|| on.clone()),
                _ => on.clone(),
            },
            _ => on.clone(),
        };
        if let Some(RefExpr::Placed(form)) = on
            && let Some(group) = self.group_of(form)
        {
            if let Some(g) = self.global(&group) {
                self.set_global(p, g, i32::from(enable));
                let proc = self.group_proc(&group);
                p.call_stmt(&proc);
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
                    self.with_object(p, on, |_, p, t| {
                        p.fetch_local(t);
                        p.push_i(i32::from(!enable));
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
    /// emitted, when one of the program's references parents no group, or
    /// an object program runs several (it keeps no slot).
    fn enable_self(&mut self, p: &mut Proc, enable: bool) -> bool {
        if !self.scope.has_self {
            return false;
        }
        let own = self.own_references();
        let mut groups: Vec<(u32, SimId)> = Vec::new();
        for reference in &own {
            let Some(group) = self.group_of(reference) else {
                return false;
            };
            let k = self.ctx.numbers.slots.get(reference).map_or(0, |s| s.k);
            groups.push((k, group));
        }
        let critter = self.actor.is_some();
        match groups.as_slice() {
            [] => return false,
            [(_, group)] => {
                let group = group.clone();
                let Some(g) = self.ctx.numbers.global(&group) else {
                    return false;
                };
                self.set_global(p, g, i32::from(enable));
                let proc = self.group_proc(&group);
                p.call_stmt(&proc);
            }
            _ if !critter || groups.iter().any(|(k, _)| *k == 0) => return false,
            _ => {
                let end = p.label();
                for (k, group) in groups {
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
                    p.jump(&end);
                    p.place(&next);
                }
                p.place(&end);
            }
        }
        if critter {
            p.host(hw::SELF_OBJ);
            p.push_i(i32::from(!enable));
            p.host(hw::SET_OBJ_VISIBILITY);
        }
        true
    }

    /// In a critter program: hide or show this instance by the groups its
    /// placements are children of (spec 8.3, critter children).
    pub fn apply_self_groups(&mut self, p: &mut Proc) {
        let Some(base) = self.actor.clone() else {
            return;
        };
        let entries: Vec<(u32, SimId, bool)> = self
            .ctx
            .numbers
            .slots
            .iter()
            .filter(|(_, s)| s.placed.as_ref().and_then(|o| o.base.as_ref()) == Some(&base))
            .flat_map(|(form, s)| {
                self.ctx
                    .groups_of_child
                    .get(form)
                    .into_iter()
                    .flatten()
                    .map(move |(g, o)| (s.k, g.clone(), *o))
            })
            .collect();
        for (k, group, opposite) in entries {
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
