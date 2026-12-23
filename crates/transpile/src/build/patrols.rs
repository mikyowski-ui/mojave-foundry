//! Patrol points: what an actor walking a patrol does at the references of
//! its chain (`XPRD` and what follows it), compiled for the packages that
//! walk over them. Codegen runs a point's script when the actor arrives
//! there (`crate::codegen::packages`, "Patrol points").

use std::collections::{BTreeMap, BTreeSet};

use super::Builder;
use crate::ir::{
    Block, Call, Event, Expr, FormKey, Func, FuncId, Location, PatrolPoint, RefExpr, ResultOwner,
    Script, ScriptKind, SimId, Stmt, VarRef, VarTy, script_sub, visit,
};
use crate::packages::patrol_chain;

/// Game ticks per second.
const TICKS_PER_SECOND: f64 = 10.0;

/// The longest wait at a point, game ticks: a day.
const MAX_IDLE: f64 = 864_000.0;

/// An idle time in game ticks; 0 for one that is no time.
fn idle_ticks(seconds: f64) -> u32 {
    let ticks = (seconds * TICKS_PER_SECOND).round();
    if ticks.is_finite() {
        ticks.clamp(0.0, MAX_IDLE) as u32
    } else {
        0
    }
}

impl Builder<'_> {
    /// The points with data on the chains a patrol package walks, compiled.
    /// The chains start as `crate::packages` starts them: at the package's
    /// reference, else at the linked reference of an actor that runs it (one
    /// whose list names it, or one a script gives it to by its reference).
    pub(super) fn patrol_points(
        &mut self,
        package: &SimId,
        location: Option<&Location>,
    ) -> BTreeMap<FormKey, PatrolPoint> {
        if self.source.patrol_points.is_empty() {
            return BTreeMap::new();
        }
        let starts: BTreeSet<FormKey> = match location {
            Some(Location::NearRef { r, .. }) if !self.names.is_player(r) => {
                BTreeSet::from([r.clone()])
            }
            _ => self
                .patrollers(package)
                .iter()
                .filter_map(|r| self.linked_of(r))
                .collect(),
        };
        let mut on_chain: BTreeSet<FormKey> = BTreeSet::new();
        for start in &starts {
            on_chain.extend(patrol_chain(start, |r| self.linked_of(r)).0);
        }
        let mut out = BTreeMap::new();
        for reference in on_chain {
            let Some(data) = self.source.patrol_points.get(&reference) else {
                continue;
            };
            let point = PatrolPoint {
                idle: idle_ticks(data.idle_time),
                script: self.point_script(package, &reference),
            };
            if !point.is_empty() {
                out.insert(reference, point);
            }
        }
        out
    }

    /// The placed actors that run a package: those whose base lists it, and
    /// those a script gives it to by name.
    fn patrollers(&self, package: &SimId) -> BTreeSet<FormKey> {
        let mut out: BTreeSet<FormKey> = BTreeSet::new();
        for (reference, objects) in &self.placed {
            let base = objects[0].base.as_ref().or_else(|| {
                self.source
                    .refs
                    .get(reference)
                    .and_then(|r| r.base.as_ref())
            });
            if base
                .and_then(|b| self.source.actors.get(b))
                .is_some_and(|a| a.packages.contains(&package.form))
            {
                out.insert(reference.clone());
            }
        }
        for (_, body) in visit::module_bodies(&self.module) {
            for call in visit::calls_in_stmts(body) {
                if matches!(&call.func, Func::Known(id) if id.name() == "AddScriptPackage")
                    && let Some(RefExpr::Placed(r)) = &call.on
                    && matches!(call.args.first(), Some(Expr::Form(f)) if *f == package.form)
                {
                    out.insert(r.clone());
                }
            }
        }
        out
    }

    /// A reference's linked reference: the placement's, else the MIR's.
    fn linked_of(&self, reference: &FormKey) -> Option<FormKey> {
        self.placed
            .get(reference)
            .and_then(|list| list.first())
            .and_then(|o| o.linked_ref.clone())
            .or_else(|| {
                self.source
                    .refs
                    .get(reference)
                    .and_then(|r| r.linked_ref.clone())
            })
    }

    /// The script of one point, once however many packages walk over it: its
    /// own, then a block that says its topic (so that a `return` of the
    /// script does not skip it, and the topic counts as said like any other).
    fn point_script(&mut self, package: &SimId, reference: &FormKey) -> Option<SimId> {
        let id = SimId::result_script(reference, script_sub::PATROL_POINT);
        if self.module.scripts.contains_key(&id) {
            return Some(id);
        }
        let data = self.source.patrol_points.get(reference)?;
        if data.script.is_none() && data.topic.is_none() {
            return None;
        }
        let editor_id = self
            .source
            .refs
            .get(reference)
            .and_then(|r| r.editor_id.clone())
            .unwrap_or_else(|| reference.to_string());
        let kind = ScriptKind::Result(ResultOwner::PatrolPoint(package.clone()));
        match &data.script {
            Some(body) => {
                self.compile_body(id.clone(), &editor_id, kind, body, None, None);
            }
            None => {
                self.module.scripts.insert(
                    id.clone(),
                    Script {
                        id: id.clone(),
                        editor_id,
                        kind,
                        vars: Vec::new(),
                        blocks: Vec::new(),
                        diagnostics: Vec::new(),
                    },
                );
            }
        }
        let script = self.module.scripts.get_mut(&id)?;
        name_self(script);
        if let Some(topic) = &data.topic {
            script.blocks.push(Block {
                event: Event::Result,
                body: vec![Stmt::Call(Call {
                    func: Func::Known(FuncId::named("Say")?),
                    on: None,
                    args: vec![Expr::Form(topic.clone())],
                })],
            });
        }
        Some(id)
    }
}

/// Replaces a script's own `ref` variables that only ever hold `GetSelf`
/// (`set rMe to GetSelf`) by the running reference wherever they are used:
/// a line said, a restraint or a package on the actor itself lowers in its
/// own program only when the code says so.
fn name_self(script: &mut Script) {
    fn sets<'s>(stmts: &'s [Stmt], out: &mut Vec<(&'s VarRef, &'s Expr)>) {
        for stmt in stmts {
            match stmt {
                Stmt::Set(var, value) => out.push((var, value)),
                Stmt::If { arms, otherwise } => {
                    arms.iter().for_each(|(_, body)| sets(body, out));
                    sets(otherwise, out);
                }
                Stmt::Call(_) | Stmt::Return => {}
            }
        }
    }
    let mut found = Vec::new();
    for block in &script.blocks {
        sets(&block.body, &mut found);
    }
    let mut selves: BTreeSet<VarRef> = BTreeSet::new();
    let mut others: BTreeSet<VarRef> = BTreeSet::new();
    for (var, value) in found {
        if !matches!(var, VarRef::Local { script: s, ty: VarTy::Ref, .. } if *s == script.id) {
            continue;
        }
        if matches!(value, Expr::Ref(RefExpr::SelfRef)) {
            selves.insert(var.clone());
        } else {
            others.insert(var.clone());
        }
    }
    selves.retain(|v| !others.contains(v));
    if selves.is_empty() {
        return;
    }
    fn reference(r: &mut RefExpr, selves: &BTreeSet<VarRef>) {
        match r {
            RefExpr::Var(var) if selves.contains(var) => *r = RefExpr::SelfRef,
            RefExpr::Linked(inner) => reference(inner, selves),
            _ => {}
        }
    }
    fn call(c: &mut Call, selves: &BTreeSet<VarRef>) {
        if let Some(on) = &mut c.on {
            reference(on, selves);
        }
        c.args.iter_mut().for_each(|a| expr(a, selves));
    }
    fn expr(e: &mut Expr, selves: &BTreeSet<VarRef>) {
        match e {
            Expr::Ref(r) => reference(r, selves),
            Expr::Var(var) if selves.contains(var) => *e = Expr::Ref(RefExpr::SelfRef),
            Expr::Call(c) => call(c, selves),
            Expr::Unary(_, inner) => expr(inner, selves),
            Expr::Binary(_, a, b) => {
                expr(a, selves);
                expr(b, selves);
            }
            _ => {}
        }
    }
    fn stmts(list: &mut [Stmt], selves: &BTreeSet<VarRef>) {
        for stmt in list {
            match stmt {
                Stmt::Set(_, value) => expr(value, selves),
                Stmt::If { arms, otherwise } => {
                    for (cond, body) in arms {
                        expr(cond, selves);
                        stmts(body, selves);
                    }
                    stmts(otherwise, selves);
                }
                Stmt::Call(c) => call(c, selves),
                Stmt::Return => {}
            }
        }
    }
    for block in &mut script.blocks {
        stmts(&mut block.body, &selves);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_seconds_become_game_ticks() {
        assert_eq!(idle_ticks(5.0), 50);
        assert_eq!(idle_ticks(0.04), 0);
        assert_eq!(idle_ticks(-3.0), 0);
        assert_eq!(idle_ticks(f64::NAN), 0);
        assert_eq!(idle_ticks(1.0e12), 864_000);
    }
}
