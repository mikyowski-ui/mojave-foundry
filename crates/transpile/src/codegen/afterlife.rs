//! What dead persons' scripts still do ([`crate::afterlife`]), run by the
//! quest dispatcher: once a second, for each person whose `_DEAD` flag is
//! set, while the player is on a map he was placed on and he is not
//! disabled. One procedure a person, so that `start` stays short.

use std::collections::BTreeSet;

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::words as hw;
use crate::ir::{SimId, SimKind, actor_sub};
use crate::lowered::Outcome;

/// Ticks between two runs: an object script's own period.
const PERIOD: i32 = 10;

impl Gen<'_, '_> {
    /// The call that runs them, at the end of the dispatcher's turn; the
    /// procedures wait in `polls`.
    pub(super) fn afterlives(&mut self, p: &mut Proc) {
        let module = self.ctx.module;
        if module.afterlives.is_empty() {
            return;
        }
        let due = self.asm.pvar("al_due", 0);
        let mut all = Proc::new("al_poll");
        self.scope.temps.clear();
        let end = all.label();
        all.branch_false(&end, |p| {
            p.host(hw::GAME_TIME);
            p.fetch_global(due);
            p.binary("ge");
        });
        all.host(hw::GAME_TIME);
        all.push_i(PERIOD);
        all.binary("add");
        all.store_global(due);
        for (i, life) in module.afterlives.iter().enumerate() {
            let maps: BTreeSet<u32> = self
                .ctx
                .facts
                .placement
                .of_reference(&life.reference)
                .map(|o| o.map_number)
                .collect();
            let dead = SimId::new(SimKind::Ref, life.reference.clone(), actor_sub::DEAD);
            let Some(dead) = self.ctx.numbers.global(&dead) else {
                continue;
            };
            let name = format!("al_{i}");
            all.call_stmt(&name);

            let mut own = Proc::new(&name);
            self.scope.temps.clear();
            let end = own.label();
            own.branch_false(&end, |p| {
                p.push_i(dead as i32);
                p.host(hw::GLOBAL_VAR);
            });
            own.branch_false(&end, |p| {
                for (i, map) in maps.iter().enumerate() {
                    p.host(hw::CUR_MAP_INDEX);
                    p.push_i(*map as i32);
                    p.binary("eq");
                    if i > 0 {
                        p.binary("bor");
                    }
                }
                if maps.is_empty() {
                    p.push_i(0);
                }
            });
            let shown = own.temp();
            if self.push_disabled(&mut own, &life.reference) {
                own.store_local(shown);
                own.branch_false(&end, |p| {
                    p.fetch_local(shown);
                    p.unary("not");
                });
            }
            self.scope.owner = life.reference.as_str().to_owned();
            self.scope.seconds = None;
            self.scope.seconds_const = PERIOD as f32 / 10.0;
            self.scope.section = Some(Section::Scripts);
            for body in &life.bodies {
                self.block(&mut own, body);
            }
            self.scope.section = Some(Section::Quests);
            own.place(&end);
            self.polls.push(own);
            self.count_in(
                Section::Scripts,
                Outcome::Compiled,
                "GameMode of a dead person, by the quest dispatcher",
            );
        }
        all.place(&end);
        self.polls.push(all);
        p.call_stmt("al_poll");
    }
}
