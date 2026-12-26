//! `GetFactionRelation` with the player on one side (contracts 14.208): 0
//! neutral, 1 enemy, 2 ally, 3 friend.

use super::asm::Proc;
use super::generator::Gen;
use super::runtime::Whom;
use crate::ir::{Call, Expr, FormKey, RefExpr};
use crate::lowered::Outcome;
use crate::runtime_state::{self as rt, hostility};

const ENEMY: i32 = 1;

impl Gen<'_, '_> {
    /// Pushes the relation of the player's faction and the other side's:
    /// an enemy when any faction of that side is one, else the closest.
    pub(crate) fn faction_relation(&mut self, p: &mut Proc, call: &Call) {
        let asked = match call.args.first() {
            Some(Expr::Ref(r)) => Some(r.clone()),
            _ => None,
        };
        let other = if self.on_player(&call.on) {
            Some(asked)
        } else if self.on_player(&asked) {
            Some(call.on.clone())
        } else {
            None
        };
        let relations = &self.ctx.module.runtime.player_relations;
        let factions: Vec<FormKey> = match &other {
            Some(Some(RefExpr::Placed(f))) if relations.contains_key(f) => vec![f.clone()],
            Some(on) => match self.whom(on) {
                Whom::Base(base) => self
                    .ctx
                    .module
                    .actors
                    .get(&base)
                    .map(|a| a.factions.iter().map(|(f, _)| f.clone()).collect())
                    .unwrap_or_default(),
                _ => {
                    self.fallback("GetFactionRelation of somebody not known here; read as 0");
                    Vec::new()
                }
            },
            None => {
                self.fallback("GetFactionRelation without the player on a side; read as 0");
                Vec::new()
            }
        };
        let rows: Vec<(i32, Option<u32>)> = factions
            .iter()
            .map(|f| {
                let says = relations.get(f).map_or(0, |r| *r as i32);
                (says, self.ctx.numbers.global(&rt::hostility_global(f)))
            })
            .collect();
        let (result, one) = (p.temp(), p.temp());
        p.push_i(0);
        p.store_local(result);
        for (says, global) in rows {
            p.push_i(says);
            p.store_local(one);
            // A script's word goes before the record's.
            if let Some(g) = global {
                for (state, gives) in [
                    (hostility::ENEMY, ENEMY),
                    (hostility::ALLY, 2),
                    (hostility::NEUTRAL, 0),
                    (hostility::FRIEND, 3),
                ] {
                    let not = p.label();
                    p.branch_false(&not, |p| {
                        p.push_i(g as i32);
                        p.host(super::words::GLOBAL_VAR);
                        p.push_i(state);
                        p.binary("eq");
                    });
                    p.push_i(gives);
                    p.store_local(one);
                    p.place(&not);
                }
            }
            let not = p.label();
            p.branch_false(&not, |p| {
                p.fetch_local(result);
                p.push_i(ENEMY);
                p.binary("ne");
            });
            let take = p.label();
            let same = p.label();
            p.branch_false(&same, |p| {
                p.fetch_local(one);
                p.push_i(ENEMY);
                p.binary("ne");
            });
            p.branch_false(&not, |p| {
                p.fetch_local(one);
                p.fetch_local(result);
                p.binary("gt");
            });
            p.place(&same);
            p.place(&take);
            p.fetch_local(one);
            p.store_local(result);
            p.place(&not);
        }
        p.fetch_local(result);
        self.count(Outcome::Compiled, "");
    }
}
