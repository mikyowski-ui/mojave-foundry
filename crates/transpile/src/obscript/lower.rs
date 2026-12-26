//! Statements and blocks to IR (spec 3.5, 5.3).

use super::ast::{BlockAst, ExprAst, Path, StmtAst, StmtKind};
use super::resolve::{Lowered, Resolver};
use crate::diag::{Category, Diag};
use crate::ir::{Block, Event, Expr, Func, RefExpr, Stmt};

/// Whether Pass 2 runs a block type (spec 5.3). `SayToDone` runs in a
/// critter program right after each line its `Say` or `SayTo` floats; an
/// item's `OnAdd`, `OnEquip`, `OnUnequip` and `OnFire` run in the item
/// watcher (`crate::item_events`, contracts 11.12).
pub fn is_supported(event: &Event) -> bool {
    !matches!(
        event,
        Event::MenuMode
            | Event::ScriptEffectStart
            | Event::ScriptEffectUpdate
            | Event::ScriptEffectFinish
            | Event::Other(_) if !crate::item_events::is_fire_event(event)
    )
}

impl Resolver<'_> {
    /// A block; its type and arguments become the [`Event`]. A message box
    /// menu's `MenuMode` block ([`message_box_menu`]) runs with the
    /// `GameMode` blocks.
    pub fn block(&mut self, ast: &BlockAst) -> Block {
        let mut event = self.event(ast);
        if event == Event::MenuMode && (message_box_menu(ast) || race_menu(ast)) {
            event = Event::GameMode;
        }
        if !is_supported(&event) {
            let name = if ast.name.text.is_empty() {
                "(none)".to_owned()
            } else {
                ast.name.text.clone()
            };
            let diag = Diag::warning(
                Category::UnsupportedBlock,
                format!("block {name} is not run in Pass 2"),
            )
            .owned_by(self.id)
            .at(ast.name.span)
            .about(name);
            self.diags.push(diag);
        }
        let body = self.stmts(&ast.body);
        if !body.is_empty() && only_unsupported(&body) {
            let diag = Diag::warning(
                Category::EmptyBlock,
                format!("every statement of block {} is unsupported", ast.name.text),
            )
            .owned_by(self.id)
            .at(ast.name.span)
            .about(ast.name.text.clone());
            self.diags.push(diag);
        }
        Block { event, body }
    }

    fn event_ref(&mut self, args: &[ExprAst]) -> Option<RefExpr> {
        match args.first() {
            Some(ExprAst::Path(Path::Simple(name))) => self.reference(name),
            Some(other) => {
                let diag =
                    Diag::warning(Category::BadBlock, "a block argument that is no reference")
                        .owned_by(self.id)
                        .at(other.span());
                self.diags.push(diag);
                None
            }
            None => None,
        }
    }

    fn event_form(&mut self, args: &[ExprAst]) -> Option<crate::ir::FormKey> {
        let arg = args.first()?;
        match self.expr(arg) {
            Expr::Form(form) => Some(form),
            _ => None,
        }
    }

    fn event(&mut self, ast: &BlockAst) -> Event {
        let args = &ast.args;
        match ast.name.key().as_str() {
            "gamemode" => Event::GameMode,
            "menumode" => Event::MenuMode,
            "onactivate" => Event::OnActivate,
            "onload" => Event::OnLoad,
            "ondestructionstagechange" => Event::OnDestructionStageChange {
                stage: args.first().and_then(|a| match self.expr(a) {
                    Expr::Int(v) => Some(v),
                    _ => None,
                }),
            },
            "ondeath" => Event::OnDeath {
                killer: self.event_ref(args),
            },
            "onhit" => Event::OnHit {
                by: self.event_ref(args),
            },
            "onhitwith" => Event::OnHitWith {
                weapon: self.event_form(args),
            },
            "ontrigger" => Event::OnTrigger {
                by: self.event_ref(args),
            },
            "ontriggerenter" => Event::OnTriggerEnter {
                by: self.event_ref(args),
            },
            "ontriggerleave" => Event::OnTriggerLeave {
                by: self.event_ref(args),
            },
            "onstartcombat" => Event::OnStartCombat,
            "oncombatend" => Event::OnCombatEnd,
            "saytodone" => Event::SayToDone(self.event_form(args)),
            "onpackagestart" => Event::OnPackageStart(self.event_form(args)),
            "onpackageend" => Event::OnPackageEnd(self.event_form(args)),
            "onpackagechange" => Event::OnPackageChange(self.event_form(args)),
            "onpackagedone" => Event::OnPackageDone(self.event_form(args)),
            "onadd" => Event::OnAdd {
                to: self.event_ref(args),
            },
            "onequip" => Event::OnEquip {
                by: self.event_ref(args),
            },
            "onunequip" => Event::OnUnequip {
                by: self.event_ref(args),
            },
            "scripteffectstart" => Event::ScriptEffectStart,
            "scripteffectupdate" => Event::ScriptEffectUpdate,
            "scripteffectfinish" => Event::ScriptEffectFinish,
            _ => Event::Other(ast.name.text.clone()),
        }
    }

    /// Statements, in order; lines that did not parse are left out (their
    /// diagnostic is already written).
    pub fn stmts(&mut self, stmts: &[StmtAst]) -> Vec<Stmt> {
        let mut out = Vec::new();
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::Set { target, value } => {
                    let value = self.expr(value);
                    if let Some(var) = self.target(target) {
                        out.push(Stmt::Set(var, value));
                    }
                }
                StmtKind::If { arms, otherwise } => {
                    let arms = arms
                        .iter()
                        .map(|(cond, body)| (self.expr(cond), self.stmts(body)))
                        .collect();
                    let otherwise = self.stmts(otherwise);
                    out.push(Stmt::If { arms, otherwise });
                }
                StmtKind::Call(call) => match self.call(call, true) {
                    Lowered::Call(call) => out.push(Stmt::Call(call)),
                    Lowered::Expr(Expr::Call(call)) => out.push(Stmt::Call(*call)),
                    Lowered::Expr(_) | Lowered::Nothing => {}
                },
                StmtKind::Return => out.push(Stmt::Return),
                StmtKind::Invalid => {}
            }
        }
        out
    }
}

/// Whether a `MenuMode` block is the race and sex menu's
/// ([`crate::chargen::RACE_MENU`]): character creation opens the engine's
/// editor there, which the program waits on, so the block runs with the
/// `GameMode` blocks after it closes (contracts 11.20).
pub(crate) fn race_menu(ast: &BlockAst) -> bool {
    matches!(
        ast.args.as_slice(),
        [ExprAst::Int(crate::chargen::RACE_MENU, _)]
    )
}

/// Whether every statement is an unsupported call.
/// The source engine's menu code of a message box (`MenuMode 1001`).
const MESSAGE_BOX_MENU: i64 = 1001;

/// Whether a `MenuMode` block handles a message box's buttons: its
/// argument is the message box menu (1001), or it has none and its body
/// reads `GetButtonPressed`. A message box is lowered to a modal reader
/// whose button `GetButtonPressed` gives once, after the reader closes
/// (`crate::codegen::readers`), so the block's button handling runs on the
/// program's next `GameMode` tick; run while the menu is open, as the
/// source does, it would only ever read -1. A `MenuMode` block of another
/// menu stays unsupported.
pub(crate) fn message_box_menu(ast: &BlockAst) -> bool {
    match ast.args.as_slice() {
        [ExprAst::Int(MESSAGE_BOX_MENU, _)] => true,
        [] => ast.body.iter().any(stmt_reads_button),
        _ => false,
    }
}

fn stmt_reads_button(stmt: &StmtAst) -> bool {
    match &stmt.kind {
        StmtKind::Set { value, .. } => expr_reads_button(value),
        StmtKind::If { arms, otherwise } => {
            arms.iter()
                .any(|(cond, body)| expr_reads_button(cond) || body.iter().any(stmt_reads_button))
                || otherwise.iter().any(stmt_reads_button)
        }
        StmtKind::Call(call) => call_reads_button(call),
        StmtKind::Return | StmtKind::Invalid => false,
    }
}

fn call_reads_button(call: &super::ast::CallAst) -> bool {
    call.name.key() == "getbuttonpressed" || call.args.iter().any(expr_reads_button)
}

fn expr_reads_button(expr: &ExprAst) -> bool {
    match expr {
        ExprAst::Call(call) => call_reads_button(call),
        ExprAst::Unary(_, e, _) => expr_reads_button(e),
        ExprAst::Binary(_, a, b, _) => expr_reads_button(a) || expr_reads_button(b),
        ExprAst::Int(..) | ExprAst::Float(..) | ExprAst::Str(..) | ExprAst::Path(_) => false,
    }
}

fn only_unsupported(stmts: &[Stmt]) -> bool {
    stmts.iter().all(|s| {
        matches!(
            s,
            Stmt::Call(crate::ir::Call {
                func: Func::Unsupported { .. },
                ..
            })
        )
    })
}
