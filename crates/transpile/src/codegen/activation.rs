//! Scripted activations of objects (spec 5.5): `X.Activate actor flag` from
//! another script, and an object's `Activate actor flag` on itself outside
//! its `OnActivate` blocks (a `GameMode` block, a timer).
//!
//! The source's rule: activating an object runs its `OnActivate` blocks
//! with `actor` as the action reference; on itself it does the object's
//! default action instead, unless `flag` is 1, when its `OnActivate`
//! blocks run. The default action of a teleport door activated by the
//! player takes the player through it.
//!
//! - **The blocks** of an object program run in `act_p`, a procedure that
//!   reads the action reference from an instance local
//!   ([`Gen::act_local`], the program's last) its caller stores the actor
//!   in; an `Activate` there does the default action after the blocks.
//! - **Another script's activation** of a placed object with `OnActivate`
//!   blocks sets the object's activation mailbox
//!   ([`crate::actor_state::ACTIVATION_AV`], as an actor's): 1 the player
//!   or no actor named, 2 another actor. The object's program reads it on
//!   its next timer tick (every second while its map is loaded), clears
//!   it and runs `act_p` with the player (1) or no actor (2) as the action
//!   reference. A teleport door with no mailbox activated by the player
//!   takes the player through at once, when the current map is the
//!   door's.
//! - **The default action** of a teleport door ([`Module::door_exits`]) for
//!   the player: `move_to(dude_obj, grid, elevation)` onto one of its exit
//!   grids, which the engine treats as any placement of the player on a
//!   grid (the map transition). Of any other object, or for another actor,
//!   none is lowered (counted).
//!
//! - **Sitting** (the sitting model; Fallout 2 has no seat): the default
//!   action of a piece of furniture ([`Module::furniture`]) for the player
//!   is to sit on it: the player's seat global
//!   ([`crate::actor_state::sit_global`]) takes the furniture's place,
//!   packed as an arrival is (`map * 262144 + hex * 4 + elevation`), both
//!   when an `Activate` in its `OnActivate` blocks lets the default action
//!   run after a use and when a scripted activation does. `GetSitting` of
//!   the player reads 3 (seated) while the player stands within one hex
//!   of that seat on its map and elevation, else 0: walking away is
//!   standing up. Another actor's `GetSitting` stays 0 (gap F).
//!
//! [`Module::door_exits`]: crate::ir::Module::door_exits
//! [`Module::furniture`]: crate::ir::Module::furniture

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Call, Expr, FormKey, HexAt, RefExpr};

/// The procedure running an object's `OnActivate` blocks for a scripted
/// activation.
pub const ACT_PROC: &str = "act_p";

/// A mailbox value: activated by the player (or no actor named).
pub const BY_PLAYER: i32 = 1;
/// A mailbox value: activated by another actor.
pub const BY_OTHER: i32 = 2;

/// Where an own reference of an object program stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub map_number: u32,
    pub hex: u32,
    pub elevation: u8,
}

/// One own reference of an object program that is a teleport door.
#[derive(Debug, Clone, Copy)]
pub struct OwnDoor {
    pub at: Spot,
    pub grid: HexAt,
}

/// The actor of an `Activate` call: its first argument, a reference.
pub fn actor_of(call: &Call) -> Option<RefExpr> {
    match call.args.first() {
        Some(Expr::Ref(r)) => Some(r.clone()),
        _ => None,
    }
}

/// The `flag` of an `Activate` call: 1 runs the blocks of the object
/// activating itself (a literal; anything else reads as 0).
pub fn run_blocks_flag(call: &Call) -> bool {
    matches!(call.args.get(1), Some(Expr::Int(v)) if *v != 0)
}

impl Gen<'_, '_> {
    /// Where a placed reference stands (its own placement, not a copy).
    pub fn spot_of(&self, reference: &FormKey) -> Option<Spot> {
        let object = self
            .ctx
            .facts
            .placement
            .of_reference(reference)
            .find(|o| !o.presence)?;
        Some(Spot {
            map_number: object.map_number,
            hex: object.hex,
            elevation: object.elevation,
        })
    }

    /// A reference's door: where it stands and its first exit grid on its
    /// own map.
    fn door_of(&self, reference: &FormKey) -> Option<OwnDoor> {
        let grid = *self.ctx.module.door_exits.get(reference)?.first()?;
        Some(OwnDoor {
            at: self.spot_of(reference)?,
            grid,
        })
    }

    /// The running object program's own references with an activation
    /// mailbox, with their globals.
    pub fn own_mailboxes(&self) -> Vec<(Spot, u32)> {
        if self.actor.is_some() || !self.scope.has_self {
            return Vec::new();
        }
        self.own_references()
            .iter()
            .filter_map(|r| {
                let g = self.ctx.numbers.global(&crate::actor_state::av_global(
                    r,
                    crate::actor_state::ACTIVATION_AV,
                ))?;
                Some((self.spot_of(r)?, g))
            })
            .collect()
    }

    /// Where each own reference of an object program with several stands:
    /// what tells the running object apart (objects do not move). `None`
    /// for a critter program (it has slots), and when two of them share a
    /// hex. References on no built map are left out: they never run.
    pub fn own_spots(&self) -> Option<Vec<(FormKey, Spot)>> {
        if self.actor.is_some() || !self.scope.has_self {
            return None;
        }
        let spots: Vec<(FormKey, Spot)> = self
            .own_references()
            .into_iter()
            .filter_map(|r| self.spot_of(&r).map(|s| (r, s)))
            .collect();
        let shared = spots
            .iter()
            .enumerate()
            .any(|(i, (_, a))| spots[..i].iter().any(|(_, b)| a == b));
        (!spots.is_empty() && !shared).then_some(spots)
    }

    /// On a timer tick: the mailbox of the own reference the running
    /// object is, when set, is cleared and its activation runs (`act_p`
    /// with the player or no actor as the action reference, else the
    /// default action).
    pub fn read_mailboxes(&mut self, p: &mut Proc, mailboxes: &[(Spot, u32)]) {
        if mailboxes.is_empty() {
            return;
        }
        // Two temporaries for all the references (a frame does not grow
        // with their number).
        let v = p.temp();
        let a = p.temp();
        for (spot, g) in mailboxes {
            let next = p.label();
            Self::unless_self_at(p, spot, &next);
            self.get_global(p, *g);
            p.store_local(v);
            p.branch_false(&next, |p| p.fetch_local(v));
            self.set_global(p, *g, 0);
            p.push_i(0);
            p.store_local(a);
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(v);
                p.push_i(BY_PLAYER);
                p.binary("eq");
            });
            p.host(hw::DUDE_OBJ);
            p.store_local(a);
            p.place(&other);
            match self.act_local {
                Some(slot) => {
                    self.set_local_with(p, slot, |_, p| p.fetch_local(a));
                    p.call_stmt(ACT_PROC);
                }
                None => {
                    self.default_activation(p, |_, p| p.fetch_local(a));
                }
            }
            p.place(&next);
        }
    }

    /// The running object program's own references that are teleport
    /// doors.
    pub fn own_doors(&self) -> Vec<OwnDoor> {
        if self.actor.is_some() || !self.scope.has_self {
            return Vec::new();
        }
        self.own_references()
            .iter()
            .filter_map(|r| self.door_of(r))
            .collect()
    }

    /// Jumps to `label` unless the running object stands where `door`
    /// does (its map, hex and elevation: doors do not move).
    pub fn unless_self_at(p: &mut Proc, at: &Spot, label: &str) {
        p.branch_false(label, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(at.map_number as i32);
            p.binary("eq");
        });
        p.branch_false(label, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.push_i(at.hex as i32);
            p.binary("eq");
        });
        p.branch_false(label, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.push_i(i32::from(at.elevation));
            p.binary("eq");
        });
    }

    /// The player onto `grid`, the exit grid of a teleport door.
    fn through(p: &mut Proc, grid: HexAt) {
        p.host(hw::DUDE_OBJ);
        p.push_i(grid.hex as i32);
        p.push_i(i32::from(grid.elevation));
        p.host_stmt(hw::MOVE_TO);
    }

    /// Whether the running object program runs a piece of furniture the
    /// player can sit on ([`crate::ir::Module::furniture`]).
    pub fn runs_furniture(&self) -> bool {
        if self.actor.is_some() || !self.scope.has_self {
            return false;
        }
        let seats = &self.ctx.module.furniture;
        !seats.is_empty() && self.own_references().iter().any(|r| seats.contains(r))
    }

    /// The default action of furniture for the actor `actor` pushes: the
    /// player sits on the running object (the seat global takes its
    /// place). False (nothing emitted) when the program runs no furniture
    /// or the layer has no seat global.
    pub fn sit_default(&mut self, p: &mut Proc, actor: impl FnOnce(&mut Self, &mut Proc)) -> bool {
        if !self.runs_furniture() {
            return false;
        }
        let Some(g) = self.ctx.numbers.global(&crate::actor_state::sit_global()) else {
            return false;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            actor(self, p);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        self.set_global_with(p, g, |_, p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(crate::package_bus::at::MAP_UNIT);
            p.binary("mul");
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.push_i(4);
            p.binary("mul");
            p.binary("add");
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.binary("add");
        });
        p.place(&skip);
        self.count(
            crate::lowered::Outcome::Compiled,
            "furniture's default action: the player sits on it",
        );
        true
    }

    /// Pushes `GetSitting` of the player from the seat global `g`: 3 while
    /// the player stands within one hex of the seat on its map and
    /// elevation, else 0.
    pub fn player_sitting(&mut self, p: &mut Proc, g: u32) {
        let v = p.temp();
        self.get_global(p, g);
        p.store_local(v);
        let no = p.label();
        let end = p.label();
        p.branch_false(&no, |p| {
            p.fetch_local(v);
            p.push_i(0);
            p.binary("ge");
        });
        p.branch_false(&no, |p| {
            p.fetch_local(v);
            p.push_i(crate::package_bus::at::MAP_UNIT);
            p.binary("div");
            p.host(hw::CUR_MAP_INDEX);
            p.binary("eq");
        });
        p.branch_false(&no, |p| {
            p.fetch_local(v);
            p.push_i(4);
            p.binary("mod");
            p.host(hw::DUDE_OBJ);
            p.host(hw::ELEVATION);
            p.binary("eq");
        });
        p.branch_false(&no, |p| {
            p.host(hw::DUDE_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(v);
            p.push_i(4);
            p.binary("div");
            p.push_i(crate::package_bus::at::HEX_FIELD);
            p.binary("mod");
            p.host(super::words::TILE_DISTANCE);
            p.push_i(1);
            p.binary("le");
        });
        p.push_i(3);
        p.jump(&end);
        p.place(&no);
        p.push_i(0);
        p.place(&end);
    }

    /// The running object's default action for the actor `actor` pushes:
    /// a teleport door takes the player through it; furniture seats the
    /// player ([`Self::sit_default`]). False (nothing emitted) when the
    /// program runs neither.
    pub fn default_activation(
        &mut self,
        p: &mut Proc,
        actor: impl Fn(&mut Self, &mut Proc),
    ) -> bool {
        let doors = self.own_doors();
        if doors.is_empty() {
            return self.sit_default(p, actor);
        }
        let a = p.temp();
        actor(self, p);
        p.store_local(a);
        let end = p.label();
        p.branch_false(&end, |p| {
            p.fetch_local(a);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        for door in &doors {
            let next = p.label();
            Self::unless_self_at(p, &door.at, &next);
            Self::through(p, door.grid);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        true
    }

    /// `X.Activate player` of a teleport door with no mailbox: the player
    /// goes through it when the current map is the door's. False when `X`
    /// is no such door.
    pub fn activate_door_from_outside(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        actor: &Option<RefExpr>,
    ) -> bool {
        if !matches!(actor, None | Some(RefExpr::Player)) {
            return false;
        }
        let Some(RefExpr::Placed(form)) = on else {
            return false;
        };
        let Some(door) = self.door_of(form) else {
            return false;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(door.at.map_number as i32);
            p.binary("eq");
        });
        Self::through(p, door.grid);
        p.place(&skip);
        true
    }

    /// The mailbox value of an activation by `actor`.
    pub fn activation_code(actor: &Option<RefExpr>) -> i32 {
        match actor {
            None | Some(RefExpr::Player) => BY_PLAYER,
            Some(_) => BY_OTHER,
        }
    }
}
