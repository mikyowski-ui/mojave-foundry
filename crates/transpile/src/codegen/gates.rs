//! The exit grids of a door that does not let the player through
//! ([`crate::gates`]).

use super::asm::Proc;
use super::destruction::Destroyed;
use super::generator::Gen;
use super::generator::locals;
use super::words as hw;
use crate::actor_state::{ACTIVATION_AV, DESTROYED_AV, DOOR_AV, av_global};
use crate::gates::Gate;
use crate::ir::{FormKey, RefExpr};

/// The prototype every exit grid of the layer is placed from.
pub(super) const EXIT_GRID_PID: i32 = 0x0500_0010;

/// The procedure that puts the running door's grids where they belong.
pub const GATE_PROC: &str = "gate_p";

impl Gen<'_, '_> {
    /// Whether the running object program has a gate.
    pub fn has_gate(&self) -> bool {
        !self.own_gates().is_empty()
    }

    /// The procedure [`GATE_PROC`]: a door that holds the player is shut,
    /// and its grids stand on their own hex; else they stand in front of it.
    pub fn gate_procedure(&mut self) {
        let gates = self.own_gates();
        if gates.is_empty() {
            return;
        }
        let mut p = Proc::new(GATE_PROC);
        self.scope.temps.clear();
        let grid = p.temp();
        let end = p.label();
        for (at, state, form, gate) in &gates {
            let next = p.label();
            Self::unless_self_at(&mut p, at, &next);
            let open = p.label();
            let own = p.temp();
            p.host(hw::SELF_OBJ);
            p.store_local(own);
            self.unless_it_holds(&mut p, own, (*state, form, gate), &open);
            // Of a door that is shut already nothing.
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_CLOSE);
            Self::grids_away(&mut p, grid, gate);
            p.jump(&end);
            p.place(&open);
            Self::grids_home(&mut p, grid, gate);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        self.asm.add(p);
    }

    /// Jumps to `label` unless the door `form` in the temporary `door` holds
    /// the player: destroyed, locked, hidden, or shut and opened by scripts
    /// alone.
    fn unless_it_holds(
        &mut self,
        p: &mut Proc,
        door: u32,
        (state, form, gate): (Option<Destroyed>, &FormKey, &Gate),
        label: &str,
    ) {
        if gate.always || gate.by_step {
            return;
        }
        let open = self.ctx.numbers.global(&av_global(form, DOOR_AV));
        let groups = if gate.by_presence {
            self.memberships(form)
        } else {
            Vec::new()
        };
        p.branch_false(label, |p| {
            match state {
                Some(state) => self.push_destroyed(p, state),
                None => p.push_i(0),
            }
            if gate.by_lock {
                p.fetch_local(door);
                p.host(hw::OBJ_IS_LOCKED);
                p.binary("bor");
            }
            if let Some(open) = open.filter(|_| gate.by_state) {
                self.get_global(p, open);
                p.push_i(crate::runtime_state::open_state::OPEN);
                p.binary("ne");
                p.binary("bor");
            }
            if self.push_hidden(p, &groups) {
                p.binary("bor");
            }
        });
    }

    /// The grids of a gate back in front of its door.
    fn grids_home(p: &mut Proc, grid: u32, gate: &Gate) {
        for home in &gate.grids {
            Self::move_grid(p, grid, gate.park, home.hex, home.elevation);
        }
    }

    /// After a script set the state of what `on` names, its lock or its open
    /// state: on the door's map its grids go where they belong at once. The
    /// door's own look comes by a timer, and time stands still in a fight.
    pub fn gate_at_once(&mut self, p: &mut Proc, on: &Option<RefExpr>) {
        let Some(RefExpr::Placed(door)) = on else {
            if self.has_gate() {
                p.call_stmt(GATE_PROC);
            }
            return;
        };
        let Some(gate) = self.ctx.module.gates.get(door).cloned() else {
            return;
        };
        let state = self.ctx.numbers.global(&av_global(door, DESTROYED_AV));
        let Some(at) = self.spot_of(door) else {
            return;
        };
        let state = state.map(Destroyed::Global);
        let grid = p.temp();
        let own = p.temp();
        let end = p.label();
        p.branch_false(&end, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(at.map_number as i32);
            p.binary("eq");
        });
        let open = p.label();
        if gate.by_lock {
            self.slot_object(p, door);
            p.store_local(own);
            p.branch_false(&end, |p| p.fetch_local(own));
        }
        self.unless_it_holds(p, own, (state, door, &gate), &open);
        Self::grids_away(p, grid, &gate);
        p.jump(&end);
        p.place(&open);
        Self::grids_home(p, grid, &gate);
        p.place(&end);
    }

    /// The grids of a gate out of reach.
    fn grids_away(p: &mut Proc, grid: u32, gate: &Gate) {
        for home in &gate.grids {
            Self::move_grid(p, grid, home.hex, gate.park, home.elevation);
        }
    }

    /// The exit grid on `from`, if one is there, to `to`.
    fn move_grid(p: &mut Proc, grid: u32, from: u32, to: u32, elevation: u8) {
        let next = p.label();
        p.push_i(from as i32);
        p.push_i(i32::from(elevation));
        p.push_i(EXIT_GRID_PID);
        p.host(hw::TILE_CONTAINS_PID_OBJ);
        p.store_local(grid);
        p.branch_false(&next, |p| p.fetch_local(grid));
        p.fetch_local(grid);
        p.push_i(to as i32);
        p.push_i(i32::from(elevation));
        p.host_stmt(hw::MOVE_TO);
        p.place(&next);
    }

    /// The step in front of a door with a script of its own
    /// ([`Gate::by_step`]): the player who comes onto one of its hexes
    /// activates the door, once until he is off them again. Set down on them
    /// at his arrival he counts as there already: the engine moves him to his
    /// place only after the load's own update, so that is seen in the second
    /// one, asked for here (as `Late` of a trigger volume, 14.109). Each
    /// update also sees when a script has moved him off them.
    pub fn step_program(&mut self, door: &FormKey) {
        self.scope.has_self = true;
        self.scope.owner = door.to_string();
        let there = locals::OBJECT;
        let arrives = there + 1;
        self.local_count = arrives + 1;
        let mut p = Proc::new("start");
        self.init_guard(&mut p, |_, _| {});
        self.asm.add(p);
        let (grids, by_presence) = match self.ctx.module.gates.get(door) {
            Some(gate) => (gate.grids.clone(), gate.by_presence),
            None => return,
        };
        let Some(mailbox) = self.ctx.numbers.global(&av_global(door, ACTIVATION_AV)) else {
            return;
        };
        let on_them = |p: &mut Proc| {
            p.push_i(0);
            for at in &grids {
                p.host(hw::DUDE_OBJ);
                p.host(hw::TILE_NUM);
                p.push_i(at.hex as i32);
                p.binary("eq");
                p.host(hw::DUDE_OBJ);
                p.host(hw::ELEVATION);
                p.push_i(i32::from(at.elevation));
                p.binary("eq");
                p.binary("band");
                p.binary("bor");
            }
        };

        let mut p = Proc::new("spatial_p_proc");
        self.scope.temps.clear();
        let end = p.label();
        p.branch_false(&end, |p| {
            p.host(hw::SOURCE_OBJ);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        let off = p.label();
        p.branch_false(&off, on_them);
        p.branch_false(&end, |p| {
            self.get_local(p, there);
            p.unary("not");
        });
        self.set_local(&mut p, there, 1);
        // Nobody lays a hand on a door that is not there.
        if by_presence {
            let groups = self.memberships(door);
            p.branch_false(&end, |p| {
                if self.push_hidden(p, &groups) {
                    p.unary("not");
                } else {
                    p.push_i(1);
                }
            });
        }
        self.set_global(&mut p, mailbox, crate::mailbox::BY_STEP);
        self.ask_reading(&mut p, mailbox);
        p.jump(&end);
        p.place(&off);
        self.set_local(&mut p, there, 0);
        p.place(&end);
        self.asm.add(p);

        let mut p = Proc::new("map_enter_p_proc");
        self.scope.temps.clear();
        self.set_local(&mut p, there, 0);
        self.set_local(&mut p, arrives, 2);
        p.host(hw::MOD_REQUEST_MAP_UPDATE);
        p.pop();
        self.asm.add(p);

        let mut p = Proc::new("map_update_p_proc");
        self.scope.temps.clear();
        let end = p.label();
        // Moved off them by a script he took no step: the next one counts.
        let still = p.label();
        p.branch_false(&still, |p| self.get_local(p, there));
        let gone = p.label();
        p.branch_false(&gone, on_them);
        p.jump(&still);
        p.place(&gone);
        self.set_local(&mut p, there, 0);
        p.place(&still);
        p.branch_false(&end, |p| self.get_local(p, arrives));
        self.set_local_with(&mut p, arrives, |g, p| {
            g.get_local(p, arrives);
            p.push_i(1);
            p.binary("sub");
        });
        p.branch_false(&end, |p| {
            self.get_local(p, arrives);
            p.unary("not");
        });
        p.branch_false(&end, on_them);
        self.set_local(&mut p, there, 1);
        p.place(&end);
        self.asm.add(p);
    }

    /// Before a script takes the player through `door`: its grids must be
    /// where he is put. The door's program looks again at the next entry.
    pub fn grids_for(&mut self, p: &mut Proc, door: &FormKey) {
        let Some(gate) = self.ctx.module.gates.get(door).cloned() else {
            return;
        };
        let grid = p.temp();
        Self::grids_home(p, grid, &gate);
    }
}
