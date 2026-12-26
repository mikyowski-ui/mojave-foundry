//! The weapon a critter has out (contracts 14.207): `IsWeaponOut`,
//! `GetWeaponAnimType` and `IsWeaponInList`. Fallout 2 has no holster: the
//! player's weapon is out while it is in his active hand, and he puts it
//! away by changing hands. Anybody else has his weapon out in a fight.

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Call, Expr, RefExpr};
use crate::lowered::Outcome;

/// The one switch: off, these words are read as 0 again, as for somebody
/// who never draws.
const DRAWN_WEAPONS: bool = true;

/// The shared procedure of `GetWeaponAnimType`'s numbers, and the program
/// variable with the weapon it is asked about.
pub(crate) const ANIM_PROC: &str = "wpn_anim";
const ANIM_ITEM: &str = "wpn_item";

impl Gen<'_, '_> {
    /// Pushes the answer of one of the three words.
    pub(crate) fn drawn_weapon(&mut self, p: &mut Proc, call: &Call, name: &str) {
        if !DRAWN_WEAPONS {
            self.fallback(&format!("{name} is switched off; read as 0"));
            p.push_i(0);
            return;
        }
        let listed: Vec<u32> = match (name, call.args.first()) {
            ("IsWeaponInList", Some(Expr::Form(list) | Expr::Ref(RefExpr::Placed(list)))) => {
                let members = self.ctx.module.runtime.weapon_lists.get(list);
                members
                    .into_iter()
                    .flatten()
                    .filter_map(|form| self.ctx.numbers.pids.get(form).copied())
                    .collect()
            }
            _ => Vec::new(),
        };
        let (who, item) = (p.temp(), p.temp());
        self.subject(p, &call.on);
        p.store_local(who);
        p.push_i(0);
        p.store_local(item);
        held(p, who, item);
        match name {
            "IsWeaponInList" => {
                let found = p.temp();
                p.push_i(0);
                p.store_local(found);
                let none = p.label();
                p.branch_false(&none, |p| p.fetch_local(item));
                for pid in listed {
                    let other = p.label();
                    p.branch_false(&other, |p| {
                        p.fetch_local(item);
                        p.host(hw::OBJ_PID);
                        p.push_i(pid as i32);
                        p.binary("eq");
                    });
                    p.push_i(1);
                    p.store_local(found);
                    p.place(&other);
                }
                p.place(&none);
                p.fetch_local(found);
            }
            _ => {
                let item_of = self.asm.pvar(ANIM_ITEM, 0);
                p.fetch_local(item);
                p.store_global(item_of);
                p.call(ANIM_PROC);
                self.pending_procs.insert(ANIM_PROC.to_owned());
                if name == "IsWeaponOut" {
                    p.push_i(0);
                    p.binary("gt");
                }
            }
        }
        self.count(Outcome::Compiled, "");
    }

    /// The body of [`ANIM_PROC`]: the source record's animation type and 1
    /// of the weapon asked about, 0 for anything else.
    pub(crate) fn weapon_anim_body(&mut self, p: &mut Proc) {
        let weapons: Vec<(u32, u32)> = self
            .ctx
            .module
            .runtime
            .hit_weapons
            .iter()
            .filter_map(|(form, kind)| Some((*self.ctx.numbers.pids.get(form)?, *kind)))
            .collect();
        let item_of = self.asm.pvar(ANIM_ITEM, 0);
        let Some(result) = p.result_slot() else {
            return;
        };
        let pid = p.temp();
        let none = p.label();
        p.branch_false(&none, |p| p.fetch_global(item_of));
        p.fetch_global(item_of);
        p.host(hw::OBJ_PID);
        p.store_local(pid);
        for (weapon, kind) in weapons {
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(pid);
                p.push_i(weapon as i32);
                p.binary("eq");
            });
            p.push_i(kind as i32 + 1);
            p.store_local(result);
            p.place(&other);
        }
        p.place(&none);
    }
}

/// Puts into `item` what `who` has out: the player what is in his active
/// hand, anybody else what he holds while a fight runs.
pub(super) fn held(p: &mut Proc, who: u32, item: u32) {
    let done = p.label();
    p.branch_false(&done, |p| p.fetch_local(who));
    let drawn = p.label();
    let player = p.label();
    p.branch_false(&player, |p| {
        p.fetch_local(who);
        p.host(hw::DUDE_OBJ);
        p.binary("ne");
    });
    p.branch_false(&done, |p| p.host(hw::COMBAT_IS_INITIALIZED));
    p.jump(&drawn);
    p.place(&player);
    p.place(&drawn);
    // The player's hand queries answer for the active hand alone.
    for hand in [1, 2] {
        let next = p.label();
        p.branch_false(&next, |p| {
            p.fetch_local(item);
            p.push_i(0);
            p.binary("eq");
        });
        p.fetch_local(who);
        p.push_i(hand);
        p.host(super::runtime::words::CRITTER_INVEN_OBJ);
        p.store_local(item);
        p.place(&next);
    }
    p.place(&done);
}
