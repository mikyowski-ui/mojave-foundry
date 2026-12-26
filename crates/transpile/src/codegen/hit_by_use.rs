//! Using a thing with a weapon in the active hand is the hit with that
//! weapon (contracts 14.118).
//!
//! The engine attacks critters only, so an `OnHit` or `OnHitWith` block of
//! anything else would hear nothing but an explosion. A click on such a
//! thing with a weapon in hand runs them instead of its use or pickup; with
//! no weapon the click does what it did before.

use std::collections::BTreeSet;

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Block, Call, Event, FormKey, RefExpr};
use crate::lowered::Outcome;

/// What a use of one thing with a weapon in hand is.
pub(crate) struct HitUse {
    /// A block that hears any weapon.
    any: bool,
    /// The weapons the other blocks name.
    named: BTreeSet<u32>,
}

impl Gen<'_, '_> {
    /// Whether and with which weapons a use of an object of `base` is a
    /// hit. An `OnHit` block of a thing that is also activated (a trap one
    /// disarms) or of an item (a weapon's own blows) is left to explosions.
    pub(crate) fn hit_use(
        &mut self,
        base: &FormKey,
        blocks: &[Block],
        activated: bool,
    ) -> Option<HitUse> {
        let item = self.is_item(base);
        let mut hits = HitUse {
            any: false,
            named: BTreeSet::new(),
        };
        for block in blocks {
            match &block.event {
                Event::OnHit { .. } if !item && !activated => hits.any = true,
                Event::OnHitWith { weapon: None } => hits.any = true,
                Event::OnHitWith { weapon: Some(w) } => {
                    hits.named.extend(self.weapon_pids(w));
                }
                _ => {}
            }
        }
        (hits.any || !hits.named.is_empty()).then_some(hits)
    }

    /// Whether an object of `base` is an item.
    pub(crate) fn is_item(&self, base: &FormKey) -> bool {
        self.ctx
            .numbers
            .pids
            .get(base)
            .is_some_and(|pid| pid >> 24 == 0)
    }

    /// The PIDs `OnHitWith w` names: a weapon, or a form list's members.
    pub(super) fn weapon_pids(&self, w: &FormKey) -> Vec<u32> {
        let members = self
            .ctx
            .module
            .runtime
            .lists
            .get(w)
            .cloned()
            .unwrap_or_else(|| vec![w.clone()]);
        let mut pids: Vec<u32> = members
            .iter()
            .filter_map(|m| self.ctx.numbers.pids.get(m).copied())
            .collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    /// When the player uses it with a weapon the blocks hear: they run, the
    /// default is overridden, and the procedure goes to `end`.
    pub(crate) fn hit_by_use(&mut self, p: &mut Proc, blocks: &[Block], hits: &HitUse, end: &str) {
        let weapons: Vec<(u32, u32)> = self
            .ctx
            .module
            .runtime
            .hit_weapons
            .iter()
            .filter_map(|(form, kind)| Some((*self.ctx.numbers.pids.get(form)?, *kind)))
            .collect();
        // `GetWeaponAnimType`'s value (the record's type and 1; 0 for no
        // weapon) and the PID of the weapon in the active hand.
        let (kind, held) = (p.temp(), p.temp());
        p.push_i(0);
        p.store_local(kind);
        p.push_i(0);
        p.store_local(held);
        let none = p.label();
        p.branch_false(&none, |p| {
            p.host(hw::SOURCE_OBJ);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        // The player's hand queries answer for the active hand only.
        for hand in [1, 2] {
            let item = p.temp();
            p.host(hw::DUDE_OBJ);
            p.push_i(hand);
            p.host(super::runtime::words::CRITTER_INVEN_OBJ);
            p.store_local(item);
            let next = p.label();
            p.branch_false(&next, |p| p.fetch_local(item));
            for &(pid, anim) in &weapons {
                let miss = p.label();
                p.branch_false(&miss, |p| {
                    p.fetch_local(item);
                    p.host(hw::OBJ_PID);
                    p.push_i(pid as i32);
                    p.binary("eq");
                });
                p.push_i(anim as i32 + 1);
                p.store_local(kind);
                p.push_i(pid as i32);
                p.store_local(held);
                p.place(&miss);
            }
            p.place(&next);
        }
        p.place(&none);
        let other = p.label();
        if hits.any {
            p.branch_false(&other, |p| p.fetch_local(kind));
        } else {
            let heard = p.temp();
            p.push_i(0);
            p.store_local(heard);
            for &pid in &hits.named {
                Self::flag_if_held(p, held, pid, heard);
            }
            p.branch_false(&other, |p| p.fetch_local(heard));
        }
        p.host(hw::SCRIPT_OVERRIDES);
        self.scope.hit_weapon = Some((kind, held));
        self.hit_blocks(p, blocks);
        self.run_hit_with_blocks(p, blocks);
        self.scope.hit_weapon = None;
        p.jump(end);
        p.place(&other);
    }

    /// `flag = 1` when the temporary `held` is `pid`.
    fn flag_if_held(p: &mut Proc, held: u32, pid: u32, flag: u32) {
        let miss = p.label();
        p.branch_false(&miss, |p| {
            p.fetch_local(held);
            p.push_i(pid as i32);
            p.binary("eq");
        });
        p.push_i(1);
        p.store_local(flag);
        p.place(&miss);
    }

    /// One `OnHitWith` block in a use with a weapon: the weapon in hand is
    /// the one it names, or a member of its list.
    pub(crate) fn held_weapon_block(&mut self, p: &mut Proc, block: &Block, w: Option<&FormKey>) {
        let Some((_, held)) = self.scope.hit_weapon else {
            return;
        };
        let Some(w) = w else {
            self.run_blocks(p, std::slice::from_ref(&block.body));
            return;
        };
        let heard = p.temp();
        p.push_i(0);
        p.store_local(heard);
        for pid in self.weapon_pids(w) {
            Self::flag_if_held(p, held, pid, heard);
        }
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(heard));
        self.run_blocks(p, std::slice::from_ref(&block.body));
        p.place(&skip);
    }

    /// One `OnHitWith list` block in `damage_p_proc`: the attacker (the
    /// player when the engine names none) carries a member.
    pub(crate) fn carried_list_block(&mut self, p: &mut Proc, block: &Block, members: &[FormKey]) {
        let pids: Vec<u32> = members
            .iter()
            .filter_map(|m| self.ctx.numbers.pids.get(m).copied())
            .collect();
        if pids.is_empty() {
            return;
        }
        let (actor, found) = (p.temp(), p.temp());
        p.host(hw::SOURCE_OBJ);
        p.store_local(actor);
        let named = p.label();
        p.branch_false(&named, |p| {
            p.fetch_local(actor);
            p.push_i(0);
            p.binary("eq");
        });
        p.host(hw::DUDE_OBJ);
        p.store_local(actor);
        p.place(&named);
        p.push_i(0);
        p.store_local(found);
        for pid in pids {
            let miss = p.label();
            p.branch_false(&miss, |p| {
                p.fetch_local(actor);
                p.push_i(pid as i32);
                p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
                p.push_i(0);
                p.binary("gt");
            });
            p.push_i(1);
            p.store_local(found);
            p.place(&miss);
        }
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(found));
        self.run_blocks(p, std::slice::from_ref(&block.body));
        p.place(&skip);
    }

    /// `IsWeaponOut` and `GetWeaponAnimType` of the player inside a use with
    /// a weapon; anywhere else they stay unsupported (the engine has no
    /// holster, so a weapon in hand would wake every guard who asks).
    pub(crate) fn hit_weapon_value(&mut self, p: &mut Proc, call: &Call, name: &str) -> bool {
        let Some((kind, _)) = self.scope.hit_weapon else {
            return false;
        };
        if call.on != Some(RefExpr::Player) {
            return false;
        }
        if name.eq_ignore_ascii_case("IsWeaponOut") {
            p.fetch_local(kind);
            p.push_i(0);
            p.binary("gt");
        } else if name.eq_ignore_ascii_case("GetWeaponAnimType") {
            p.fetch_local(kind);
        } else {
            return false;
        }
        self.count(Outcome::Compiled, "");
        true
    }
}
