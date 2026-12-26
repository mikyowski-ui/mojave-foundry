//! `SendAssaultAlarm` and `SetPCEnemyOfFaction` (contracts 14.207, 14.208):
//! said as what the converter already carries out, before any pass reads
//! the scripts.

use crate::build::Pass;
use crate::ir::{Call, Expr, FormKey, Func, FuncId, RefExpr, Stmt};

/// Rewrites every alarm over the player or over the one who raises it (the
/// named faction turns on the player, and the one who raises it attacks),
/// and every `SetPCEnemyOfFaction`.
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let player = crate::runtime_state::player_faction(pass);
    for script in pass.module.scripts.values_mut() {
        for block in &mut script.blocks {
            rewrite(&mut block.body, player.as_ref());
        }
    }
    for info in pass.module.infos.values_mut() {
        for block in info.begin.iter_mut().chain(&mut info.end) {
            rewrite(&mut block.body, player.as_ref());
        }
    }
}

fn rewrite(body: &mut Vec<Stmt>, player: Option<&FormKey>) {
    let mut out = Vec::with_capacity(body.len());
    for mut stmt in body.drain(..) {
        match &mut stmt {
            Stmt::If { arms, otherwise } => {
                for (_, arm) in arms.iter_mut() {
                    rewrite(arm, player);
                }
                rewrite(otherwise, player);
            }
            Stmt::Call(call) => {
                if let Some(said) = alarm(call, player).or_else(|| enemy_of(call, player)) {
                    out.extend(said);
                    continue;
                }
            }
            _ => {}
        }
        out.push(stmt);
    }
    *body = out;
}

fn alarm(call: &Call, player: Option<&FormKey>) -> Option<Vec<Stmt>> {
    if !matches!(&call.func, Func::Known(id) if id.name() == "SendAssaultAlarm") {
        return None;
    }
    let victim = match call.args.first() {
        None => None,
        Some(Expr::Ref(r)) => Some(r),
        Some(_) => return None,
    };
    // Over somebody else than these two there is nothing to say yet.
    if victim.is_some_and(|v| *v != RefExpr::Player && Some(v) != call.on.as_ref()) {
        return None;
    }
    let mut said = Vec::new();
    if let (Some(Expr::Form(faction)), Some(player)) = (call.args.get(1), player) {
        said.push(Stmt::Call(Call {
            func: Func::Known(FuncId::named("SetEnemy")?),
            on: None,
            args: vec![Expr::Form(faction.clone()), Expr::Form(player.clone())],
        }));
    }
    said.push(Stmt::Call(Call {
        func: Func::Known(FuncId::named("StartCombat")?),
        on: call.on.clone(),
        args: vec![Expr::Ref(RefExpr::Player)],
    }));
    Some(said)
}

/// `SetPCEnemyOfFaction f 1` is `SetEnemy f PlayerFaction`, and with 0 the
/// peace of the same two, by both neutral flags.
fn enemy_of(call: &Call, player: Option<&FormKey>) -> Option<Vec<Stmt>> {
    if !matches!(&call.func, Func::Known(id) if id.name() == "SetPCEnemyOfFaction") {
        return None;
    }
    let (Some(Expr::Form(faction)), Some(player)) = (call.args.first(), player) else {
        return None;
    };
    let mut args = vec![Expr::Form(faction.clone()), Expr::Form(player.clone())];
    if matches!(call.args.get(1), Some(Expr::Int(0))) {
        args.extend([Expr::Int(1), Expr::Int(1)]);
    }
    Some(vec![Stmt::Call(Call {
        func: Func::Known(FuncId::named("SetEnemy")?),
        on: None,
        args,
    })])
}
