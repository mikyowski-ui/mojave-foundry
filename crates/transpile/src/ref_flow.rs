//! What a `ref` variable can hold: the placed references every `set` of
//! the module's scripts can store in it, followed through copies and
//! linked references (`set Next to Current.GetLinkedRef`), to a fixed
//! point.
//!
//! The running object is no one reference (its script may run on many), so
//! a stored `GetSelf` is kept as the script that stored it, and
//! [`Env::running`] says which references that is. An object known only at
//! run time (`GetActionRef`, a spawned one) is not followed: a variable
//! such code writes can hold more than is listed here.
//!
//! Three readers: the enable groups and the slots of what
//! `X.Enable`, `X.GetLinkedRef.Disable` and the like can reach
//! ([`crate::package_bus::state_targets`], [`crate::actor_state`]), and
//! the lowering, which makes such a call a choice over these references
//! (`codegen`, "A reference held in a variable"). A program narrows its
//! own script's variables to what its own references can store
//! ([`RefFlow::narrowed`]).

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::visit;
use crate::ir::{Expr, FormKey, Module, RefExpr, SimId, Stmt, VarRef};

/// The facts of the slice the flow asks for.
pub struct Env<'e> {
    /// A reference's linked reference (`XLKR`).
    pub linked: &'e dyn Fn(&FormKey) -> Option<FormKey>,
    /// The placed references whose base runs a script.
    pub running: &'e dyn Fn(&SimId) -> Vec<FormKey>,
    /// Who activates which reference ([`Module::activators`]).
    pub activators: &'e BTreeMap<FormKey, BTreeSet<FormKey>>,
}

impl Env<'_> {
    /// Who activates the things of a script by another one's code: its
    /// action reference, when that is not the player.
    fn activators_of(&self, script: &SimId) -> BTreeSet<FormKey> {
        if self.activators.is_empty() {
            return BTreeSet::new();
        }
        (self.running)(script)
            .iter()
            .filter_map(|r| self.activators.get(r))
            .flatten()
            .cloned()
            .collect()
    }
}

/// A variable, however it is named: a script's own code and other code
/// (`X.var`) mean the same one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Script(SimId, u32),
    Quest(SimId, u32),
}

fn key_of(var: &VarRef) -> Option<Key> {
    match var {
        VarRef::Local { script, index, .. } | VarRef::Hoisted { script, index, .. } => {
            Some(Key::Script(script.clone(), *index))
        }
        VarRef::Quest { quest, index, .. } => Some(Key::Quest(quest.clone(), *index)),
        VarRef::Global(_) | VarRef::Temp(_) => None,
    }
}

/// What a variable or an expression can be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held {
    /// Placed references.
    pub refs: BTreeSet<FormKey>,
    /// The scripts whose running object it can be.
    pub own: BTreeSet<SimId>,
    /// Those of them that came through a quest's variable, which keeps who
    /// stored itself as the placed reference it is (contracts 14.106).
    pub placed: BTreeSet<SimId>,
}

/// What every `ref` variable of a module can hold.
#[derive(Debug, Clone, Default)]
pub struct RefFlow {
    held: BTreeMap<Key, Held>,
}

/// Every `set` of a statement list.
pub(crate) fn sets_in<'s>(stmts: &'s [Stmt], f: &mut dyn FnMut(&'s VarRef, &'s Expr)) {
    for stmt in stmts {
        match stmt {
            Stmt::Set(var, value) => f(var, value),
            Stmt::If { arms, otherwise } => {
                arms.iter().for_each(|(_, body)| sets_in(body, f));
                sets_in(otherwise, f);
            }
            Stmt::Call(_) | Stmt::Return => {}
        }
    }
}

impl RefFlow {
    /// The flow of a module.
    pub fn of(module: &Module, env: &Env<'_>) -> Self {
        let mut flow = Self::default();
        flow.fill(module, env, None);
        flow
    }

    /// This flow with the variables of `script` followed again, `env`
    /// saying what its running object is in one program.
    pub fn narrowed(&self, module: &Module, script: &SimId, env: &Env<'_>) -> Self {
        let mut flow = self.clone();
        flow.held
            .retain(|key, _| !matches!(key, Key::Script(s, _) if s == script));
        flow.fill(module, env, Some(script));
        flow
    }

    /// Follows every `set` (of `only`'s variables) until nothing changes.
    fn fill(&mut self, module: &Module, env: &Env<'_>, only: Option<&SimId>) {
        let mut sets: Vec<(Key, &SimId, &Expr)> = Vec::new();
        for (script, body) in visit::module_bodies(module) {
            sets_in(body, &mut |var, value| {
                let reference = matches!(value, Expr::Ref(_) | Expr::Var(_));
                if let Some(key) = key_of(var).filter(|_| reference)
                    && only.is_none_or(|o| matches!(&key, Key::Script(s, _) if s == o))
                {
                    sets.push((key, script, value));
                }
            });
        }
        loop {
            let mut changed = false;
            for (key, script, value) in &sets {
                let mut add = match value {
                    Expr::Ref(r) => self.held(script, r, env),
                    Expr::Var(var) => self.of_var(var),
                    _ => continue,
                };
                if add == Held::default() {
                    continue;
                }
                if matches!(key, Key::Quest(..)) {
                    add.placed.extend(add.own.iter().cloned());
                }
                let entry = self.held.entry(key.clone()).or_default();
                let size = |h: &Held| (h.refs.len(), h.own.len(), h.placed.len());
                let before = size(entry);
                entry.refs.extend(add.refs);
                entry.own.extend(add.own);
                entry.placed.extend(add.placed);
                changed |= before != size(entry);
            }
            if !changed {
                break;
            }
        }
    }

    /// What a variable can hold.
    pub fn of_var(&self, var: &VarRef) -> Held {
        key_of(var)
            .and_then(|key| self.held.get(&key))
            .cloned()
            .unwrap_or_default()
    }

    /// What a reference expression in the code of `script` can be.
    pub fn held(&self, script: &SimId, r: &RefExpr, env: &Env<'_>) -> Held {
        match r {
            RefExpr::Placed(form) => Held {
                refs: BTreeSet::from([form.clone()]),
                ..Held::default()
            },
            RefExpr::SelfRef => Held {
                own: BTreeSet::from([script.clone()]),
                ..Held::default()
            },
            RefExpr::Var(var) => self.of_var(var),
            RefExpr::Linked(inner) => Held {
                refs: self
                    .references(script, inner, env)
                    .iter()
                    .filter_map(|r| (env.linked)(r))
                    .collect(),
                ..Held::default()
            },
            // Who activates a thing of this script by another one's code.
            RefExpr::Action => Held {
                refs: env.activators_of(script),
                ..Held::default()
            },
            RefExpr::Player => Held::default(),
        }
    }

    /// The placed references a reference expression in the code of
    /// `script` can be, the running object's included.
    pub fn references(&self, script: &SimId, r: &RefExpr, env: &Env<'_>) -> BTreeSet<FormKey> {
        let held = self.held(script, r, env);
        let mut out = held.refs;
        for script in &held.own {
            out.extend((env.running)(script));
        }
        out
    }
}
