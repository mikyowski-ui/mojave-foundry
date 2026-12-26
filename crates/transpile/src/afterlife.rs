//! What a dead person's script still does (a middle pass, before
//! [`crate::quest`]; contracts 14.66).
//!
//! In the source the `GameMode` blocks of a corpse go on: the script of one
//! of three guards waits there until all three are dead and then moves the
//! quest. The engine takes the script off a critter killed in a fight, and a
//! corpse of a scripted death keeps his; the order and the way of the deaths
//! must not matter. So there is one place: the quest dispatcher runs what is
//! left of those blocks ([`Afterlife`], `codegen::afterlife`), and the
//! person's own program stops at his death.
//!
//! What is left is the block with "he is dead" filled in:
//!
//! - `GetDead` of himself is 1, `IsInCombat` 0, `GetIsReference` known.
//! - What he does himself (speech, walks, fights, packages) is gone.
//! - A test of anything else of his own cannot be answered: that `if` goes,
//!   and when it held a `return`, the rest of the block with it.
//! - His script's variables become globals of his (hoisted), when he is the
//!   only one placed with the script; else a test of one goes too.
//!
//! A person with nothing left that anyone else could notice is left out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::diag::{Category, Diag};
use crate::ir::{
    BinOp, Call, Event, Expr, FormKey, Func, PlacedKind, RefExpr, SimId, SimKind, Stmt, UnOp,
    VarRef, VarTy, visit,
};
use crate::obscript::functions::Status;

/// What a dead person's `GameMode` blocks still do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Afterlife {
    /// The person.
    pub reference: FormKey,
    /// The script.
    pub script: SimId,
    /// What is left of each block.
    pub bodies: Vec<Vec<Stmt>>,
}

/// An expression with "he is dead" filled in.
enum Value {
    Known(f64),
    Open(Expr),
    /// It asks for something of the dead person's own.
    Lost,
}

/// Functions without a subject: they ask or change the world, not the
/// running person.
const NO_SUBJECT: &[&str] = &[
    "GetSecondsPassed",
    "GetGameSetting",
    "SetObjectiveDisplayed",
    "SetObjectiveCompleted",
    "ShowMessage",
    "PlaySound",
    "AddAchievement",
    "SetEnemy",
    "SetAlly",
    "CompleteAllObjectives",
    "FailQuest",
];

struct Reader<'a> {
    reference: &'a FormKey,
    base: Option<&'a FormKey>,
    script: &'a SimId,
    /// Whether his variables can be globals.
    alone: bool,
    /// Statements left out that asked or did something of his own.
    lost: usize,
}

impl Reader<'_> {
    fn is_self(&self, on: Option<&RefExpr>) -> bool {
        match on {
            None | Some(RefExpr::SelfRef) => true,
            Some(RefExpr::Placed(r)) => r == self.reference,
            Some(_) => false,
        }
    }

    fn var(&self, var: &VarRef) -> Option<VarRef> {
        match var {
            VarRef::Local { script, index, ty } => (self.alone
                && script == self.script
                && *ty != VarTy::Ref)
                .then(|| VarRef::Hoisted {
                    owner: self.reference.clone(),
                    script: script.clone(),
                    index: *index,
                    ty: *ty,
                }),
            VarRef::Temp(_) => None,
            other => Some(other.clone()),
        }
    }

    fn reference(&self, r: &RefExpr) -> Option<RefExpr> {
        match r {
            RefExpr::Player => Some(RefExpr::Player),
            RefExpr::SelfRef => Some(RefExpr::Placed(self.reference.clone())),
            RefExpr::Placed(_) => Some(r.clone()),
            RefExpr::Var(v) => self.var(v).map(RefExpr::Var),
            RefExpr::Action | RefExpr::Linked(_) => None,
        }
    }

    /// The call, for the dispatcher; `None` when it needs him.
    fn call(&mut self, call: &Call) -> Option<Call> {
        let Func::Known(id) = &call.func else {
            return None;
        };
        let on = match &call.on {
            None if NO_SUBJECT.contains(&id.name()) || crate::deaths::is_free_function(*id) => None,
            on if self.is_self(on.as_ref()) => {
                if !matches!(id.name(), "GetDisabled" | "Enable" | "Disable") {
                    return None;
                }
                Some(RefExpr::Placed(self.reference.clone()))
            }
            Some(on) => Some(self.reference(on)?),
            None => return None,
        };
        let mut args = Vec::new();
        for arg in &call.args {
            args.push(match self.value(arg) {
                Value::Open(e) => e,
                Value::Known(_) => arg.clone(),
                Value::Lost => return None,
            });
        }
        Some(Call {
            func: call.func.clone(),
            on,
            args,
        })
    }

    fn value(&mut self, expr: &Expr) -> Value {
        match expr {
            Expr::Int(v) => Value::Known(f64::from(*v)),
            Expr::Float(v) => Value::Known(f64::from(*v)),
            Expr::Str(_) | Expr::Form(_) => Value::Open(expr.clone()),
            Expr::Var(v) => self
                .var(v)
                .map_or(Value::Lost, |v| Value::Open(Expr::Var(v))),
            Expr::Ref(r) => self
                .reference(r)
                .map_or(Value::Lost, |r| Value::Open(Expr::Ref(r))),
            Expr::Call(call) => {
                if let Func::Known(id) = &call.func
                    && self.is_self(call.on.as_ref())
                {
                    let same = |form: &FormKey| f64::from(u8::from(form == self.reference));
                    match (id.name(), call.args.first()) {
                        ("GetDead", _) => return Value::Known(1.0),
                        ("IsInCombat", _) => return Value::Known(0.0),
                        ("GetIsReference", Some(Expr::Ref(RefExpr::Placed(r)))) => {
                            return Value::Known(same(r));
                        }
                        ("GetIsReference", Some(Expr::Ref(RefExpr::Player))) => {
                            return Value::Known(0.0);
                        }
                        ("GetIsID", Some(Expr::Form(form))) => {
                            return Value::Known(f64::from(u8::from(Some(form) == self.base)));
                        }
                        _ => {}
                    }
                }
                self.call(call)
                    .map_or(Value::Lost, |c| Value::Open(Expr::Call(Box::new(c))))
            }
            Expr::Unary(op, inner) => match (op, self.value(inner)) {
                (UnOp::Neg, Value::Known(v)) => Value::Known(-v),
                (UnOp::Not, Value::Known(v)) => Value::Known(f64::from(u8::from(v == 0.0))),
                (_, Value::Open(e)) => Value::Open(Expr::Unary(*op, Box::new(e))),
                (_, Value::Lost) => Value::Lost,
            },
            Expr::Binary(op, a, b) => {
                let (left, right) = (self.value(a), self.value(b));
                let truth = |v: &Value| match v {
                    Value::Known(v) => Some(*v != 0.0),
                    _ => None,
                };
                let bit = |on: bool| Value::Known(f64::from(u8::from(on)));
                match (op, truth(&left), truth(&right)) {
                    (BinOp::And, Some(false), _) | (BinOp::And, _, Some(false)) => {
                        return bit(false);
                    }
                    (BinOp::Or, Some(true), _) | (BinOp::Or, _, Some(true)) => return bit(true),
                    (BinOp::And | BinOp::Or, Some(l), Some(_)) => return bit(l),
                    _ => {}
                }
                if let (BinOp::Cmp(op), Value::Known(l), Value::Known(r)) = (op, &left, &right) {
                    return bit(op.holds(*l, *r));
                }
                let open = |v: Value, was: &Expr, asked: bool| match v {
                    Value::Open(e) => Some(e),
                    // A truth asked for as a number, or a literal as it was.
                    Value::Known(v) if asked => Some(Expr::Int(i32::from(v != 0.0))),
                    Value::Known(v) if v.fract() == 0.0 && !matches!(was, Expr::Float(_)) => {
                        Some(Expr::Int(v as i32))
                    }
                    Value::Known(v) => Some(Expr::Float(v as f32)),
                    Value::Lost => None,
                };
                let asked = matches!(op, BinOp::And | BinOp::Or);
                match (open(left, a, asked), open(right, b, asked)) {
                    (Some(l), Some(r)) => Value::Open(Expr::Binary(*op, Box::new(l), Box::new(r))),
                    _ => Value::Lost,
                }
            }
        }
    }

    /// What is left of `stmts`, and whether the block ends there.
    fn body(&mut self, stmts: &[Stmt]) -> (Vec<Stmt>, bool) {
        let mut out = Vec::new();
        for stmt in stmts {
            match stmt {
                Stmt::Set(var, value) => {
                    let value = match self.value(value) {
                        Value::Known(_) if visit_calls(value) => None,
                        Value::Known(_) => Some(value.clone()),
                        Value::Open(e) => Some(e),
                        Value::Lost => None,
                    };
                    match (self.var(var), value) {
                        (Some(var), Some(value)) => out.push(Stmt::Set(var, value)),
                        _ => self.lost += 1,
                    }
                }
                Stmt::Call(call) if is_dropped(call) => {}
                Stmt::Call(call) => match self.call(call) {
                    Some(call) => out.push(Stmt::Call(call)),
                    None => self.lost += 1,
                },
                Stmt::Return => {
                    out.push(Stmt::Return);
                    return (out, true);
                }
                Stmt::If { arms, otherwise } => {
                    if self.branch(arms, otherwise, &mut out) {
                        return (out, true);
                    }
                }
            }
        }
        (out, false)
    }

    /// An `if`, appended to `out`; whether the block ends with it.
    fn branch(
        &mut self,
        arms: &[(Expr, Vec<Stmt>)],
        otherwise: &[Stmt],
        out: &mut Vec<Stmt>,
    ) -> bool {
        let mut left = Vec::new();
        let mut rest = otherwise;
        let mut ends = false;
        for (i, (cond, body)) in arms.iter().enumerate() {
            match self.value(cond) {
                Value::Known(0.0) => {}
                Value::Known(_) => {
                    rest = body;
                    break;
                }
                // A cut in one arm must not end the block for the others:
                // the statements kept there are followed by a return.
                Value::Open(cond) => {
                    let (mut kept, cut) = self.body(body);
                    if cut && kept.last() != Some(&Stmt::Return) {
                        kept.push(Stmt::Return);
                    }
                    left.push((cond, kept));
                }
                Value::Lost => {
                    self.lost += 1;
                    let dropped = arms[i..].iter().map(|(_, b)| b.as_slice());
                    ends = dropped.chain([otherwise]).any(returns);
                    rest = &[];
                    break;
                }
            }
        }
        let (mut kept, cut) = self.body(rest);
        if left.is_empty() {
            out.append(&mut kept);
            return cut || ends;
        }
        if ends || (cut && kept.last() != Some(&Stmt::Return)) {
            kept.push(Stmt::Return);
        }
        out.push(Stmt::If {
            arms: left,
            otherwise: kept,
        });
        false
    }
}

/// Whether the layer does nothing for the call, for anyone.
fn is_dropped(call: &Call) -> bool {
    match &call.func {
        Func::Known(id) => id.signature().status == Status::Dropped,
        Func::Unsupported { .. } => true,
    }
}

/// Whether an expression calls anything.
fn visit_calls(expr: &Expr) -> bool {
    let mut any = false;
    visit::exprs_in_expr(expr, &mut |e| any |= matches!(e, Expr::Call(_)));
    any
}

/// Whether statements hold a `return`, nested ones included.
fn returns(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Return => true,
        Stmt::If { arms, otherwise } => arms.iter().any(|(_, b)| returns(b)) || returns(otherwise),
        _ => false,
    })
}

/// Whether anyone but the dead person could notice what `stmts` do.
fn matters(stmts: &[Stmt], own: &FormKey) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Set(VarRef::Hoisted { owner, .. }, _) => owner != own,
        Stmt::Set(..) | Stmt::Call(_) => true,
        Stmt::If { arms, otherwise } => {
            arms.iter().any(|(_, b)| matters(b, own)) || matters(otherwise, own)
        }
        Stmt::Return => false,
    })
}

/// Finds what each dead person's script still does.
pub fn compile(pass: &mut Pass<'_>) {
    let mut by_script: BTreeMap<SimId, Vec<&FormKey>> = BTreeMap::new();
    for reference in pass.placed.keys() {
        if let Some(script) = pass.names.ref_script(reference) {
            let script = SimId::of(SimKind::Script, script);
            by_script.entry(script).or_default().push(reference);
        }
    }
    let mut found = Vec::new();
    let mut lost = Vec::new();
    for (id, references) in &by_script {
        let Some(script) = pass.module.scripts.get(id) else {
            continue;
        };
        for reference in references {
            let Some(object) = pass.placement(reference) else {
                continue;
            };
            // The program of someone who is only ever a body runs his script
            // itself (`crate::bodies`).
            if object.kind != PlacedKind::Critter
                || object
                    .base
                    .as_ref()
                    .is_some_and(|b| pass.module.bodies.bases.contains(b))
            {
                continue;
            }
            let mut reader = Reader {
                reference,
                base: object.base.as_ref(),
                script: id,
                alone: references.len() == 1,
                lost: 0,
            };
            let bodies: Vec<Vec<Stmt>> = script
                .blocks
                .iter()
                .filter(|b| b.event == Event::GameMode)
                .map(|b| reader.body(&b.body).0)
                .filter(|b| matters(b, reference))
                .collect();
            if bodies.is_empty() {
                continue;
            }
            if reader.lost > 0 {
                lost.push((id.clone(), (*reference).clone(), reader.lost));
            }
            found.push(Afterlife {
                reference: (*reference).clone(),
                script: id.clone(),
                bodies,
            });
        }
    }
    for (script, reference, count) in lost {
        pass.diag(
            Diag::note(
                Category::AfterDeath,
                format!("{count} statements of a dead person's own left out of what his script still does"),
            )
            .owned_by(&script)
            .about(reference.as_str()),
        );
    }
    for life in &found {
        crate::state::dead_global(pass, &life.reference);
    }
    pass.module.afterlives = found;
}
