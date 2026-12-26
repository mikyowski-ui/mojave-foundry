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
//!   or no actor named, 2 another actor, and asks for a map update when the
//!   object is on the map in play ([`Gen::ask_reading`]). The object's
//!   program reads it in that update's `map_update_p_proc`, at the start of
//!   the next frame: also in a fight, when its timer stands still. What the
//!   update does not find due yet (a parent's delay) it reads on its timer
//!   tick (every second while its map is loaded). It clears the mailbox
//!   and runs `act_p` with the player (1) or no actor (2) as the action
//!   reference. A teleport door with no mailbox activated by the player
//!   takes the player through at once, when the current map is the
//!   door's.
//! - **Activation parents** ([`crate::activation_parents`]): wherever an
//!   object does its default action (`Activate` on itself; a use, or a
//!   mailbox read, of an object with no `OnActivate` block), it activates
//!   its children ([`Gen::pass_on`]): each child's mailbox, when empty,
//!   takes the parent's code (3 and up), which `act_p` hands on as the
//!   action reference when the child's script asks for it. A child marked
//!   "parent activate only" refuses the player's hand
//!   ([`Gen::refuse_hand`]).
//! - **The default action** of a teleport door ([`Module::door_exits`]) for
//!   the player: `move_to(dude_obj, grid, elevation)` onto one of its exit
//!   grids, which the engine treats as any placement of the player on a
//!   grid (the map transition). Of a door that leads nowhere, for anybody:
//!   it opens, or closes when open; locked, not for the player, and any
//!   other unlocks it. Of any other object none is lowered (counted).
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
use crate::activation_parents::{ActivationLink, DUE_AV, WAVE_AV};
use crate::actor_state::{ACTIVATION_AV, DOOR_AV, av_global};
use crate::ir::{
    BinOp, Call, CmpOp, Event, Expr, FormKey, Func, HexAt, PlacedKind, PlacedObject, RefExpr, Stmt,
};
use crate::mailbox::{self, BY_ITSELF, BY_NAMED, BY_OTHER, BY_PLAYER, BY_STEP, FIRST_PARENT};
use crate::numbering::ProgramKey;
use crate::runtime_state::open_state;

/// The procedure running an object's `OnActivate` blocks for a scripted
/// activation.
pub const ACT_PROC: &str = "act_p";

/// Where an own reference of an object program stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub map_number: u32,
    pub hex: u32,
    pub elevation: u8,
    /// Its PID, where another thing with its base stands on the same hex
    /// with a PID of its own: a door shown in the place of a like one
    /// (contracts 14.140).
    pub pid: Option<u32>,
}

/// One own reference of an object program that is a teleport door.
#[derive(Debug, Clone)]
pub struct OwnDoor {
    pub reference: FormKey,
    pub at: Spot,
    pub grid: HexAt,
}

/// An own reference of an object program with an activation mailbox.
#[derive(Debug, Clone)]
pub struct OwnMailbox {
    pub reference: FormKey,
    /// Where it stands; `None` for a trigger volume, whose program runs for
    /// it alone and has no object.
    pub at: Option<Spot>,
    /// The mailbox's global.
    pub global: u32,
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

/// What an `OnActivate` condition is for the player: `Some` when it asks
/// only whether he is the action reference.
fn for_player(condition: &Expr) -> Option<bool> {
    let is = |x: &Expr, r: &RefExpr| matches!(x, Expr::Ref(e) if e == r);
    match condition {
        Expr::Binary(BinOp::Cmp(op @ (CmpOp::Eq | CmpOp::Ne)), x, y) => {
            let asks = is(x, &RefExpr::Action) && is(y, &RefExpr::Player)
                || is(x, &RefExpr::Player) && is(y, &RefExpr::Action);
            let same = *op == CmpOp::Eq;
            match (asks, &**y) {
                (true, _) => Some(same),
                (false, Expr::Int(n @ (0 | 1))) => Some((for_player(x)? == (*n == 1)) == same),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether some path the player can take through these statements ends in
/// the object's default action.
fn lets_player_through(body: &[Stmt]) -> bool {
    body.iter().any(|stmt| match stmt {
        Stmt::Call(call) => {
            matches!(&call.func, Func::Known(id) if id.name() == "Activate")
                && matches!(call.on, None | Some(RefExpr::SelfRef))
        }
        Stmt::If { arms, otherwise } => {
            for (condition, arm) in arms {
                match for_player(condition) {
                    Some(true) => return lets_player_through(arm),
                    Some(false) => {}
                    None if lets_player_through(arm) => return true,
                    None => {}
                }
            }
            lets_player_through(otherwise)
        }
        _ => false,
    })
}

/// Which of a program's own references the running object is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnKey {
    /// Any of them: they are alike.
    Any,
    /// The one with this slot, in a critter program.
    Slot(u32),
    /// The one that stands here, in an object program.
    At(Spot),
}

impl Spot {
    /// The spot as one number, map, elevation and hex.
    fn number(self) -> i32 {
        ((self.map_number * 3 + u32::from(self.elevation)) * HEXES + self.hex) as i32
    }
}

/// Hexes of an elevation.
const HEXES: u32 = 40_000;

impl Gen<'_, '_> {
    /// A temporary holding where the running object stands
    /// ([`Spot::number`]), when a key of `keys` asks for it.
    pub fn own_place(p: &mut Proc, mut keys: impl Iterator<Item = OwnKey>) -> Option<u32> {
        keys.any(|k| matches!(k, OwnKey::At(_))).then(|| {
            let place = p.temp();
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(3);
            p.binary("mul");
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.binary("add");
            p.push_i(HEXES as i32);
            p.binary("mul");
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.binary("add");
            p.store_local(place);
            place
        })
    }

    /// Jumps to `label` unless the running object is the one `key` names;
    /// `place` is [`Self::own_place`] of the keys asked for.
    pub fn unless_own(p: &mut Proc, key: OwnKey, place: Option<u32>, label: &str) {
        let (at, wanted) = match (key, place) {
            (OwnKey::Slot(k), _) => (None, k as i32),
            (OwnKey::At(spot), Some(place)) => (Some(place), spot.number()),
            (OwnKey::Any | OwnKey::At(_), _) => return,
        };
        p.branch_false(label, |p| {
            match at {
                Some(place) => p.fetch_local(place),
                None => {
                    p.push_i(super::generator::locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                }
            }
            p.push_i(wanted);
            p.binary("eq");
        });
    }

    /// The linked reference of each of an object program's own placements,
    /// by where it stands (contracts 14.133): two on one spot with
    /// different ones are not told apart and have none here.
    pub fn linked_by_spot(&self) -> Vec<(OwnKey, FormKey)> {
        let own: Vec<(Spot, Option<FormKey>)> = self
            .program_objects()
            .filter(|o| !o.presence && (!o.marker || o.trigger.is_some()))
            .filter_map(|o| {
                let spot = Spot {
                    map_number: o.map_number,
                    hex: o.hex,
                    elevation: o.elevation,
                    pid: None,
                };
                Some((spot, self.linked_target(o.reference.as_ref()?)))
            })
            .collect();
        let mut out: Vec<(OwnKey, FormKey)> = Vec::new();
        for (spot, target) in &own {
            let alone = own.iter().all(|(s, t)| s != spot || t == target);
            let key = OwnKey::At(*spot);
            if let (true, Some(target)) = (alone, target)
                && !out.iter().any(|(k, _)| *k == key)
            {
                out.push((key, target.clone()));
            }
        }
        out
    }

    /// Where a placed reference stands (its own placement, not a copy).
    pub fn spot_of(&self, reference: &FormKey) -> Option<Spot> {
        let placement = &self.ctx.facts.placement;
        let object = placement.of_reference(reference).find(|o| !o.presence)?;
        let place = |o: &PlacedObject| (o.map_number, o.hex, o.elevation);
        let like = object.kind == PlacedKind::Door
            && self.program_objects().any(|o| {
                !o.presence
                    && o.reference.as_ref() != Some(reference)
                    && place(o) == place(object)
                    && o.pid != object.pid
            });
        Some(Spot {
            map_number: object.map_number,
            hex: object.hex,
            elevation: object.elevation,
            pid: object.pid.filter(|_| like),
        })
    }

    /// A reference's door: where it stands and its first exit grid on its
    /// own map.
    fn door_of(&self, reference: &FormKey) -> Option<OwnDoor> {
        let grid = *self.ctx.module.door_exits.get(reference)?.first()?;
        Some(OwnDoor {
            reference: reference.clone(),
            at: self.spot_of(reference)?,
            grid,
        })
    }

    /// The running object program's own references with an activation
    /// mailbox, with their globals.
    pub fn own_mailboxes(&self) -> Vec<OwnMailbox> {
        if self.actor.is_some() || !self.scope.has_self {
            return Vec::new();
        }
        self.own_references()
            .iter()
            .filter_map(|r| {
                let alone = matches!(self.key, ProgramKey::Trigger(_));
                Some(OwnMailbox {
                    reference: r.clone(),
                    at: if alone { None } else { Some(self.spot_of(r)?) },
                    global: self.ctx.numbers.global(&av_global(r, ACTIVATION_AV))?,
                })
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

    /// Asks for the map update in which an object reads its mailbox (global
    /// `mailbox`), when it stands on the map in play. Nothing for a critter:
    /// its own turn reads it.
    pub fn ask_reading(&mut self, p: &mut Proc, mailbox: u32) {
        let Some(at) = self
            .ctx
            .numbers
            .globals
            .iter()
            .find(|(id, g)| g.index == mailbox && id.kind == crate::ir::SimKind::Ref)
            .map(|(id, _)| id.form.clone())
            .filter(|form| !self.is_critter_reference(form))
            .and_then(|form| self.spot_of(&form))
        else {
            return;
        };
        let away = p.label();
        p.branch_false(&away, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(at.map_number as i32);
            p.binary("eq");
        });
        p.host(hw::MOD_REQUEST_MAP_UPDATE);
        p.pop();
        p.place(&away);
    }

    /// Whether the mailbox global `index` is of a door that `X.Activate
    /// player` without the flag moves past its `OnActivate` blocks: one that
    /// keeps its open state ([`DOOR_AV`]), a talking activator, whose
    /// default action is its talk (contracts 14.137), and a teleport door
    /// whose blocks
    /// let the player through on no path ([`lets_player_through`]). A
    /// teleport door that does let him through keeps running them, though
    /// the source would not: they also set right what his passage changes
    /// (contracts 14.106).
    pub fn defaults_alone(&self, index: u32) -> bool {
        let Some(id) = self.mailbox_of(index) else {
            return false;
        };
        let kept = av_global(&id.form, DOOR_AV);
        if self.ctx.numbers.global(&kept).is_some() {
            return true;
        }
        let facts = &self.ctx.facts;
        let mut placed = facts.placement.of_reference(&id.form);
        let base = placed.find_map(|o| o.base.as_ref());
        if base.is_some_and(|b| self.ctx.module.talkers.contains_key(b)) {
            return true;
        }
        self.ctx.module.door_exits.contains_key(&id.form)
            && facts
                .placement
                .of_reference(&id.form)
                .find_map(|o| facts.base_scripts.get(o.base.as_ref()?))
                .and_then(|s| self.ctx.module.scripts.get(s))
                .is_some_and(|s| {
                    let mut blocks = s.blocks.iter().filter(|b| b.event == Event::OnActivate);
                    !blocks.any(|b| lets_player_through(&b.body))
                })
    }

    /// Whose mailbox the global `index` is.
    pub fn mailbox_of(&self, index: u32) -> Option<&crate::ir::SimId> {
        let mut numbers = self.ctx.numbers.globals.iter();
        numbers
            .find(|(id, g)| g.index == index && id.kind == crate::ir::SimKind::Ref)
            .map(|(id, _)| id)
    }

    /// The mailbox value of an activation that names no actor.
    pub fn by_nobody(&self, index: u32) -> i32 {
        let nobody = &self.ctx.module.asked_by_nobody;
        match self.mailbox_of(index) {
            Some(id) if nobody.contains(&id.form) => BY_ITSELF,
            _ => BY_PLAYER,
        }
    }

    fn is_critter_reference(&self, form: &FormKey) -> bool {
        self.ctx
            .facts
            .placement
            .of_reference(form)
            .any(|o| o.kind == PlacedKind::Critter)
    }

    /// On a map update or a timer tick: the mailbox of the own reference the running
    /// object is, when set (and due), is cleared and its activation runs
    /// (`act_p` with the player, the activation parent or no actor as the
    /// action reference, else the default action).
    pub fn read_mailboxes(&mut self, p: &mut Proc, mailboxes: &[OwnMailbox]) {
        if mailboxes.is_empty() {
            return;
        }
        // Two temporaries for all the references (a frame does not grow
        // with their number).
        let v = p.temp();
        let a = p.temp();
        for OwnMailbox {
            reference,
            at,
            global: g,
        } in mailboxes
        {
            let next = p.label();
            if let Some(at) = at {
                Self::unless_self_at(p, at, &next);
            }
            self.get_global(p, *g);
            p.store_local(v);
            p.branch_false(&next, |p| p.fetch_local(v));
            if self.talks_as_object() {
                // Nobody talks in a fight: the request waits.
                p.branch_false(&next, |p| {
                    p.host(hw::COMBAT_IS_INITIALIZED);
                    p.unary("not");
                });
            }
            self.unless_due(p, reference, v, &next);
            self.set_global(p, *g, 0);
            self.talks_when_asked(p, v, &next);
            let steps = self
                .ctx
                .module
                .gates
                .get(reference)
                .is_some_and(|g| g.by_step);
            if steps {
                self.walked_up(p, v, &next);
            }
            p.push_i(0);
            p.store_local(a);
            // The default action alone, for the player.
            let plain = self.defaults_alone(*g).then(|| {
                let plain = p.temp();
                p.fetch_local(v);
                p.push_i(0);
                p.binary("lt");
                p.store_local(plain);
                let blocks = p.label();
                p.branch_false(&blocks, |p| p.fetch_local(plain));
                p.push_i(0);
                p.fetch_local(v);
                p.binary("sub");
                p.store_local(v);
                p.place(&blocks);
                plain
            });
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(v);
                p.push_i(BY_PLAYER);
                p.binary("eq");
            });
            p.host(hw::DUDE_OBJ);
            p.store_local(a);
            p.place(&other);
            if self.ctx.module.asked_by_nobody.contains(reference) {
                let other = p.label();
                p.branch_false(&other, |p| {
                    p.fetch_local(v);
                    p.push_i(BY_ITSELF);
                    p.binary("eq");
                });
                p.host(hw::SELF_OBJ);
                p.store_local(a);
                p.place(&other);
            }
            for (n, parent) in self.asked_parents(reference) {
                let other = p.label();
                p.branch_false(&other, |p| {
                    p.fetch_local(v);
                    p.push_i(mailbox::by_parent(n));
                    p.binary("eq");
                });
                self.slot_object(p, &parent);
                p.store_local(a);
                p.place(&other);
            }
            self.who_did(p, reference, v, a);
            match self.act_local {
                Some(slot) => {
                    let done = p.label();
                    if let Some(plain) = plain {
                        let blocks = p.label();
                        p.branch_false(&blocks, |p| p.fetch_local(plain));
                        self.default_activation(p, |_, p| p.fetch_local(a));
                        self.pass_on(p);
                        p.jump(&done);
                        p.place(&blocks);
                    }
                    self.set_local_with(p, slot, |_, p| p.fetch_local(a));
                    p.call_stmt(ACT_PROC);
                    p.place(&done);
                }
                None => {
                    self.default_activation(p, |_, p| p.fetch_local(a));
                    self.pass_on(p);
                }
            }
            self.end_wave(p, reference);
            if let Some(slot) = self.step_local.filter(|_| steps) {
                self.set_local(p, slot, 0);
            }
            p.place(&next);
        }
    }

    /// Who activated `reference`, by the mailbox value in the temporary `v`:
    /// their object in the temporary `a`, when they are here, and their
    /// number in the program's own local ([`Gen::act_code`]).
    pub fn who_did(&mut self, p: &mut Proc, reference: &FormKey, v: u32, a: u32) {
        let Some(code) = self.act_code else {
            return;
        };
        self.set_local(p, code, 0);
        let Some(who) = self.ctx.module.activators.get(reference) else {
            return;
        };
        let player = p.label();
        p.branch_false(&player, |p| {
            p.fetch_local(v);
            p.push_i(BY_PLAYER);
            p.binary("eq");
        });
        self.set_local(p, code, -1);
        p.place(&player);
        let done = p.label();
        p.branch_false(&done, |p| {
            p.fetch_local(v);
            p.push_i(BY_NAMED);
            p.binary("gt");
        });
        self.set_local_with(p, code, |_, p| {
            p.fetch_local(v);
            p.push_i(BY_NAMED);
            p.binary("sub");
        });
        for form in who {
            let slots = &self.ctx.numbers.slots;
            let Some(slot) = slots.get(form).filter(|s| s.placed.is_some()) else {
                continue;
            };
            let other = p.label();
            let mark = p.mark_all();
            p.branch_false(&other, |p| {
                p.fetch_local(v);
                p.push_i(mailbox::by_named(slot.k as i32));
                p.binary("eq");
            });
            self.slot_object(p, form);
            p.store_local(a);
            p.jump(&done);
            p.place(&other);
            self.free_alternative(p, mark);
        }
        p.place(&done);
    }

    /// On a person's tick: the activation in the mailbox global `index` of
    /// `reference`, whose script asks who it was, is cleared and runs.
    pub fn act_by_name(&mut self, p: &mut Proc, reference: &FormKey, index: u32) {
        let Some(slot) = self.act_local else {
            return;
        };
        let v = p.temp();
        self.get_global(p, index);
        p.store_local(v);
        self.set_global(p, index, 0);
        let a = p.temp();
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
        self.who_did(p, reference, v, a);
        self.set_local_with(p, slot, |_, p| p.fetch_local(a));
        p.call_stmt(ACT_PROC);
    }

    /// The mailbox value of an activation of one whose script asks who it
    /// was, by `actor`, into a new temporary: his number, when he has one.
    pub fn named_code(&mut self, p: &mut Proc, actor: &RefExpr) -> u32 {
        let code = p.temp();
        self.identity(p, &Expr::Ref(actor.clone()));
        p.store_local(code);
        let nobody = p.label();
        let player = p.label();
        let end = p.label();
        p.branch_false(&nobody, |p| {
            p.fetch_local(code);
            p.push_i(0);
            p.binary("gt");
        });
        p.fetch_local(code);
        p.push_i(BY_NAMED);
        p.binary("add");
        p.store_local(code);
        p.jump(&end);
        p.place(&nobody);
        p.branch_false(&player, |p| {
            p.fetch_local(code);
            p.push_i(-1);
            p.binary("ne");
        });
        p.push_i(BY_OTHER);
        p.store_local(code);
        p.jump(&end);
        p.place(&player);
        p.push_i(BY_PLAYER);
        p.store_local(code);
        p.place(&end);
        code
    }

    /// Whether the mailbox global `index` is of a reference whose script
    /// asks who activated it, somebody else than the player among them.
    pub fn asks_for_names(&self, index: u32) -> bool {
        let who = &self.ctx.module.activators;
        !who.is_empty()
            && self
                .mailbox_of(index)
                .is_some_and(|id| who.contains_key(&id.form))
    }

    /// After the blocks of the player's hand on a door with a script of its
    /// own (contracts 14.124): their `Activate`, in the temporary `flag`,
    /// takes him through at once; jumps to `end` then. A locked one is left
    /// to the engine, which says so.
    pub fn hand_leads_through(&mut self, p: &mut Proc, flag: u32, end: &str) {
        let gates = &self.ctx.module.gates;
        let doors: Vec<OwnDoor> = self
            .own_doors()
            .into_iter()
            .filter(|d| gates.get(&d.reference).is_some_and(|g| g.by_step))
            .collect();
        if doors.is_empty() {
            return;
        }
        let other = p.label();
        p.branch_false(&other, |p| {
            p.fetch_local(flag);
            p.host(hw::SOURCE_OBJ);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
            p.binary("band");
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_IS_LOCKED);
            p.unary("not");
            p.binary("band");
        });
        for door in &doors {
            let next = p.label();
            Self::unless_self_at(p, &door.at, &next);
            p.host(hw::SCRIPT_OVERRIDES);
            self.take_through(p, door);
            p.jump(end);
            p.place(&next);
        }
        p.place(&other);
    }

    /// The mailbox value in the temporary `v` may be the player's step up to
    /// the door ([`BY_STEP`]): then it is his hand; jumps to `next` when the
    /// door is destroyed.
    fn walked_up(&mut self, p: &mut Proc, v: u32, next: &str) {
        let other = p.label();
        p.branch_false(&other, |p| {
            p.fetch_local(v);
            p.push_i(BY_STEP);
            p.binary("eq");
        });
        p.push_i(BY_PLAYER);
        p.store_local(v);
        if self.may_be_destroyed() {
            self.unless_destroyed(p, next);
        }
        if let ProgramKey::Object {
            lock: Some((_, key)),
            ..
        } = self.key.clone()
        {
            self.lock_use(p, &key);
        }
        if let Some(slot) = self.step_local {
            self.set_local(p, slot, 1);
        }
        p.place(&other);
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
    /// does (its map, hex and elevation: doors do not move), and is of its
    /// PID where a like one stands there too.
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
        if let Some(pid) = at.pid {
            p.branch_false(label, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::OBJ_PID);
                p.push_i(pid as i32);
                p.binary("eq");
            });
        }
    }

    /// The player through a teleport door: onto its exit grid, which stands
    /// where it is parked for a door with a script of its own.
    fn take_through(&mut self, p: &mut Proc, door: &OwnDoor) {
        match self.ctx.module.gates.get(&door.reference) {
            Some(gate) if gate.by_step => {
                let (hex, elevation) = (gate.park, door.grid.elevation);
                let end = p.label();
                if let Some(slot) = self.step_local {
                    let free = p.label();
                    p.branch_false(&free, |p| {
                        self.get_local(p, slot);
                        p.host(hw::SELF_OBJ);
                        p.host(hw::OBJ_IS_LOCKED);
                        p.binary("band");
                    });
                    let label = self.label(crate::texts::DOOR_LOCKED_LABEL);
                    self.message_str(p, label);
                    p.host(hw::DISPLAY_MSG);
                    p.jump(&end);
                    p.place(&free);
                }
                Self::through(p, HexAt { elevation, hex });
                p.place(&end);
            }
            _ => {
                self.grids_for(p, &door.reference);
                Self::through(p, door.grid);
            }
        }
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
    /// a teleport door takes the player through it; any other door opens or
    /// closes ([`Self::swing`]); furniture seats the player
    /// ([`Self::sit_default`]). False (nothing emitted) when the program
    /// runs none of them.
    pub fn default_activation(
        &mut self,
        p: &mut Proc,
        actor: impl Fn(&mut Self, &mut Proc),
    ) -> bool {
        if self.talks_as_object() {
            let end = p.label();
            p.branch_false(&end, |p| {
                actor(self, p);
                p.host(hw::DUDE_OBJ);
                p.binary("eq");
            });
            p.call_stmt(super::voices::TALK_PROC);
            p.place(&end);
            return true;
        }
        let doors = self.own_doors();
        let swinging = self.own_swinging_doors();
        if doors.is_empty() && swinging.is_empty() {
            return self.sit_default(p, actor);
        }
        let a = p.temp();
        actor(self, p);
        p.store_local(a);
        let end = p.label();
        // Which door the running object is matters only when the program
        // runs both kinds.
        if !doors.is_empty() {
            for at in &swinging {
                let next = p.label();
                Self::unless_self_at(p, at, &next);
                self.swing(p, a, &end);
                p.jump(&end);
                p.place(&next);
            }
        } else {
            self.swing(p, a, &end);
            p.place(&end);
            return true;
        }
        let nobody = &self.ctx.module.asked_by_nobody;
        let by_itself = doors.iter().any(|d| nobody.contains(&d.reference));
        p.branch_false(&end, |p| {
            p.fetch_local(a);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
            if by_itself {
                p.fetch_local(a);
                p.host(hw::SELF_OBJ);
                p.binary("eq");
                p.binary("bor");
            }
        });
        for door in &doors {
            let next = p.label();
            Self::unless_self_at(p, &door.at, &next);
            self.take_through(p, door);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        true
    }

    /// Where the running object program's own doors that lead nowhere
    /// stand.
    fn own_swinging_doors(&self) -> Vec<Spot> {
        if self.actor.is_some() || !self.scope.has_self {
            return Vec::new();
        }
        self.program_objects()
            .filter(|o| (o.kind == PlacedKind::Door || o.opens) && !o.marker && !o.presence)
            .filter(|o| !o.played)
            .filter_map(|o| o.reference.as_ref())
            .filter(|r| !self.ctx.module.door_exits.contains_key(*r))
            .filter_map(|r| self.spot_of(r))
            .collect()
    }

    /// The running door opens, or closes when it is open, for the actor in
    /// the temporary `a`. Locked, it stays shut for the player (jumps to
    /// `end`); any other's activation unlocks it: the source opens a door
    /// locked "needs a key" by its switch.
    fn swing(&mut self, p: &mut Proc, a: u32, end: &str) {
        let free = p.label();
        p.branch_false(&free, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_IS_LOCKED);
        });
        p.branch_false(end, |p| {
            p.fetch_local(a);
            p.host(hw::DUDE_OBJ);
            p.binary("ne");
        });
        p.host(hw::SELF_OBJ);
        p.host(hw::OBJ_UNLOCK);
        p.place(&free);
        let shut = p.label();
        let done = p.label();
        // A door that keeps its open state goes by it; `obj_is_open` does
        // not know ([`DOOR_AV`]).
        let kept = self.each_own_door(p, &mut |g, p, state| {
            if g.only_played(state) {
                return;
            }
            let open = p.label();
            let end = p.label();
            g.unless_state(p, state, open_state::OPEN, &open);
            g.set_global(p, state, open_state::CLOSED);
            g.move_own(p, state, hw::OBJ_CLOSE);
            p.jump(&end);
            p.place(&open);
            g.set_global(p, state, open_state::OPEN);
            g.move_own(p, state, hw::OBJ_OPEN);
            p.place(&end);
        });
        p.branch_false(&shut, |p| {
            p.host(hw::SELF_OBJ);
            p.host(super::runtime::words::OBJ_IS_OPEN);
        });
        p.host(hw::SELF_OBJ);
        p.host(hw::OBJ_CLOSE);
        p.jump(&done);
        p.place(&shut);
        p.host(hw::SELF_OBJ);
        p.host(hw::OBJ_OPEN);
        p.place(&done);
        p.place(&kept);
    }

    // ---- activation parents (`crate::activation_parents`)

    /// Jumps to `label` when the activation in the temporary `v` (a mailbox
    /// value of `child`) came from a parent and is not due yet.
    pub fn unless_due(&mut self, p: &mut Proc, child: &FormKey, v: u32, label: &str) {
        let Some(due) = self.ctx.numbers.global(&av_global(child, DUE_AV)) else {
            return;
        };
        p.branch_false(label, |p| {
            p.fetch_local(v);
            p.push_i(FIRST_PARENT);
            p.binary("lt");
            p.host(hw::GAME_TIME);
            p.push_i(due as i32);
            p.host(hw::GLOBAL_VAR);
            p.binary("ge");
            p.binary("bor");
        });
    }

    /// The activation child whose mailbox global `index` is, if any.
    pub fn mailbox_child(&self, index: u32) -> Option<FormKey> {
        self.ctx
            .module
            .activations
            .parents
            .keys()
            .find(|r| self.ctx.numbers.global(&av_global(r, ACTIVATION_AV)) == Some(index))
            .cloned()
    }

    /// The activation `child` answered is over: a later one starts anew.
    pub fn end_wave(&mut self, p: &mut Proc, child: &FormKey) {
        if let Some(wave) = self.ctx.numbers.global(&av_global(child, WAVE_AV)) {
            self.set_global(p, wave, 0);
        }
    }

    /// The parents of a child whose script asks which object activated it,
    /// with their places in its list: those with a slot.
    fn asked_parents(&self, child: &FormKey) -> Vec<(i32, FormKey)> {
        let activations = &self.ctx.module.activations;
        if !activations.asks.contains(child) {
            return Vec::new();
        }
        activations
            .parents
            .get(child)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, r)| {
                self.ctx
                    .numbers
                    .slots
                    .get(*r)
                    .is_some_and(|s| s.placed.is_some())
            })
            .map(|(n, r)| (n as i32, r.clone()))
            .collect()
    }

    /// The running object passes its activation on to its children. False
    /// (nothing emitted) when no own reference has any.
    pub fn pass_on(&mut self, p: &mut Proc) -> bool {
        if !self.scope.has_self || self.ctx.module.activations.is_empty() {
            return false;
        }
        let own = self.own_references();
        let parents: Vec<(FormKey, Vec<ActivationLink>)> = own
            .iter()
            .filter_map(|r| {
                let links = self.ctx.module.activations.links.get(r)?;
                Some((r.clone(), links.clone()))
            })
            .collect();
        for (parent, links) in &parents {
            let next = p.label();
            if own.len() > 1 {
                if self.actor.is_some() {
                    let Some(k) = self.ctx.numbers.slots.get(parent).map(|s| s.k) else {
                        continue;
                    };
                    p.branch_false(&next, |p| {
                        p.push_i(super::generator::locals::SLOT as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(k as i32);
                        p.binary("eq");
                    });
                } else {
                    let Some(at) = self.spot_of(parent) else {
                        continue;
                    };
                    Self::unless_self_at(p, &at, &next);
                }
            }
            for link in links {
                self.activate_child(p, parent, link);
            }
            p.place(&next);
        }
        !parents.is_empty()
    }

    /// Leaves an activation by `parent` in the mailbox of one child, when
    /// none waits there and the activation has not passed it before.
    fn activate_child(&mut self, p: &mut Proc, parent: &FormKey, link: &ActivationLink) {
        let numbers = self.ctx.numbers;
        let activations = &self.ctx.module.activations;
        let child = &link.child;
        let Some(mailbox) = numbers.global(&av_global(child, ACTIVATION_AV)) else {
            return;
        };
        let skip = p.label();
        let wave = numbers.global(&av_global(child, WAVE_AV));
        match activations.on_one_loop(parent, child) {
            Some((Some(from), Some(to))) => {
                let (Some(wave), Some(own)) = (wave, numbers.global(&av_global(parent, WAVE_AV)))
                else {
                    return;
                };
                p.branch_false(&skip, |p| {
                    p.push_i(own as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(to as i32);
                    p.binary("band");
                    p.unary("not");
                });
                Self::unless_waiting(p, mailbox, &skip);
                self.set_global_with(p, wave, |_, p| {
                    p.push_i(own as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(from as i32);
                    p.binary("bor");
                });
            }
            // Past the mask: the loop is cut here.
            Some(_) => {
                self.fallback("a loop of activation parents too long to follow: cut");
                return;
            }
            None => {
                Self::unless_waiting(p, mailbox, &skip);
                if let Some(wave) = wave {
                    self.set_global(p, wave, 0);
                }
            }
        }
        if let Some(due) = numbers.global(&av_global(child, DUE_AV)) {
            let delay = link.delay as i32;
            self.set_global_with(p, due, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(delay);
                p.binary("add");
            });
        }
        let code = activations.code(child, &link.via);
        self.set_global(p, mailbox, code);
        if link.delay == 0 {
            self.ask_reading(p, mailbox);
        }
        p.place(&skip);
        self.count(
            crate::lowered::Outcome::Compiled,
            "activation parent: its activation passed on to a child",
        );
    }

    fn unless_waiting(p: &mut Proc, mailbox: u32, label: &str) {
        p.branch_false(label, |p| {
            p.push_i(mailbox as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
    }

    /// `X.Activate` of a reference with no object of its own that passes
    /// any activation on: its children are activated at once. False when
    /// `X` is no such reference.
    pub fn pass_on_from_outside(&mut self, p: &mut Proc, on: &Option<RefExpr>) -> bool {
        let Some(RefExpr::Placed(form)) = self.state_subject(on) else {
            return false;
        };
        let stands = self
            .ctx
            .facts
            .placement
            .of_reference(&form)
            .any(|o| !o.marker);
        let Some(links) = self.ctx.module.activations.links.get(&form).cloned() else {
            return false;
        };
        if stands {
            return false;
        }
        for link in &links {
            self.activate_child(p, &form, link);
        }
        true
    }

    /// The use of an own reference the source keeps from the hand, by the
    /// player: nothing happens, and the use procedure ends (jumps to
    /// `end`). A script's `use_obj` runs with the calling object as the user
    /// and is let through. False (nothing emitted) when the program has no
    /// such reference.
    pub fn refuse_hand(&mut self, p: &mut Proc, end: &str) -> bool {
        let own = self.own_references();
        let only: Vec<Spot> = own
            .iter()
            .filter(|r| self.ctx.module.activations.no_hand.contains(*r))
            .filter_map(|r| self.spot_of(r))
            .collect();
        for at in &only {
            let next = p.label();
            if own.len() > 1 {
                Self::unless_self_at(p, at, &next);
            }
            p.branch_false(&next, |p| {
                p.host(hw::SOURCE_OBJ);
                p.host(hw::DUDE_OBJ);
                p.binary("eq");
            });
            p.host(hw::SCRIPT_OVERRIDES);
            p.jump(end);
            p.place(&next);
        }
        !only.is_empty()
    }

    /// The running object program's own doors that keep their open state
    /// ([`DOOR_AV`]): where each stands, and its global.
    fn own_kept_doors(&self) -> Vec<(Spot, u32)> {
        if self.actor.is_some() || !self.scope.has_self {
            return Vec::new();
        }
        self.own_references()
            .iter()
            .filter_map(|r| {
                let global = self.ctx.numbers.global(&av_global(r, DOOR_AV))?;
                Some((self.spot_of(r)?, global))
            })
            .collect()
    }

    /// The running object, whose open state is the global `state`, after that
    /// was set: a door does `word`, a thing that closes a way goes or comes.
    fn move_own(&mut self, p: &mut Proc, state: u32, word: hw::HostWord) {
        match self.way_proc(state) {
            Some(way) => p.call_stmt(&way),
            None => {
                p.host(hw::SELF_OBJ);
                p.host(word);
            }
        }
        if self.has_gate() {
            p.call_stmt(super::gates::GATE_PROC);
        }
    }

    /// Whether the program keeps the open state of an own door.
    pub fn keeps_doors(&self) -> bool {
        !self.own_kept_doors().is_empty()
    }

    /// Runs `body` for the own door the running object is, with its open
    /// state's global, and jumps to the label returned, which the caller
    /// places; any other object goes on behind it.
    fn each_own_door(
        &mut self,
        p: &mut Proc,
        body: &mut dyn FnMut(&mut Self, &mut Proc, u32),
    ) -> String {
        let end = p.label();
        let several = self.own_references().len() > 1;
        for (at, global) in self.own_kept_doors() {
            let next = p.label();
            if several {
                Self::unless_self_at(p, &at, &next);
            }
            body(self, p, global);
            p.jump(&end);
            p.place(&next);
        }
        end
    }

    /// Jumps to `label` unless the global `state` is `value`.
    fn unless_state(&mut self, p: &mut Proc, state: u32, value: i32, label: &str) {
        p.branch_false(label, |p| {
            p.push_i(state as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(value);
            p.binary("eq");
        });
    }

    /// Whether the open state of `on` is kept in a global here.
    pub(crate) fn door_known(&self, on: &Option<RefExpr>) -> bool {
        match on {
            None | Some(RefExpr::SelfRef) => self.keeps_doors(),
            _ => self.state_known(on, DOOR_AV),
        }
    }

    /// Runs `body` with the open state's global of the door `on` is, or
    /// `missing` when it is none that keeps one.
    pub(crate) fn with_door(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        mut body: impl FnMut(&mut Self, &mut Proc, u32),
        missing: impl FnOnce(&mut Self, &mut Proc),
    ) {
        if matches!(on, None | Some(RefExpr::SelfRef)) {
            let end = self.each_own_door(p, &mut body);
            missing(self, p);
            p.place(&end);
        } else {
            self.with_state(p, on, DOOR_AV, body, missing);
        }
    }

    /// At map entry: an own door takes the state its global has, which a
    /// script may have set on another map, or the source at the start. The
    /// engine leaves a door alone that stands so already.
    pub fn apply_own_doors(&mut self, p: &mut Proc) {
        let end = self.each_own_door(p, &mut |g, p, state| {
            if let Some(way) = g.way_proc(state) {
                p.call_stmt(&way);
                return;
            }
            let door = p.temp();
            p.host(hw::SELF_OBJ);
            p.store_local(door);
            let shut = p.label();
            let end = p.label();
            g.unless_state(p, state, open_state::OPEN, &shut);
            super::calls::set_open(p, door, hw::OBJ_OPEN);
            p.jump(&end);
            p.place(&shut);
            super::calls::set_open(p, door, hw::OBJ_CLOSE);
            p.place(&end);
        });
        p.place(&end);
    }

    /// The default action of an own door in use, for its open state. The
    /// player shuts an open one (the engine leaves a door whose picture has
    /// one frame open), and gets nowhere with a locked one. Anybody else
    /// leaves an open one open: a second walker comes to it while it still
    /// swings, and the engine would shut one with two frames. A shut one the
    /// engine opens now, also for somebody who walks through.
    pub fn own_door_used(&mut self, p: &mut Proc) {
        let end = self.each_own_door(p, &mut |g, p, state| {
            if g.only_played(state) {
                return;
            }
            let shut = p.label();
            let stays = p.label();
            let end = p.label();
            let by_player = |p: &mut Proc| {
                p.host(hw::SOURCE_OBJ);
                p.host(hw::DUDE_OBJ);
                p.binary("eq");
            };
            let free = p.label();
            p.branch_false(&free, |p| {
                by_player(p);
                p.host(hw::SELF_OBJ);
                p.host(hw::OBJ_IS_LOCKED);
                p.binary("band");
            });
            p.jump(&stays);
            p.place(&free);
            g.unless_state(p, state, open_state::OPEN, &shut);
            p.branch_false(&stays, by_player);
            g.set_global(p, state, open_state::CLOSED);
            g.move_own(p, state, hw::OBJ_CLOSE);
            p.place(&stays);
            p.host(hw::SCRIPT_OVERRIDES);
            p.jump(&end);
            p.place(&shut);
            g.set_global(p, state, open_state::OPEN);
            if let Some(way) = g.way_proc(state) {
                p.call_stmt(&way);
                p.host(hw::SCRIPT_OVERRIDES);
            }
            if g.has_gate() {
                p.call_stmt(super::gates::GATE_PROC);
            }
            p.place(&end);
        });
        p.place(&end);
    }

    /// Whether the object program's own references have links.
    pub fn is_linked(&self) -> bool {
        matches!(self.key, ProgramKey::Object { .. })
            && !self.ctx.module.activations.is_empty()
            && self
                .own_references()
                .iter()
                .any(|r| self.ctx.module.activations.runs(r))
    }

    /// The use of an object with no `OnActivate` block, which activates its
    /// children, unless it is locked. Scenery then does nothing else.
    pub fn use_plain_parent(&mut self, p: &mut Proc, locked: bool) {
        let links = &self.ctx.module.activations.links;
        if !self.own_references().iter().any(|r| links.contains_key(r)) {
            return;
        }
        let shut = p.label();
        if locked {
            p.branch_false(&shut, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::OBJ_IS_LOCKED);
                p.unary("not");
            });
        }
        self.pass_on(p);
        if self
            .program_objects()
            .all(|o| o.kind == PlacedKind::Scenery)
        {
            p.host(hw::SCRIPT_OVERRIDES);
        }
        p.place(&shut);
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
        self.take_through(p, &door);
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
