//! `MoveTo`, `MoveToMarker` and `MoveToMarkerWithFade` (spec 5.9, 7.6;
//! `crate::package_bus`): to a target whose placement the layer knows.
//!
//! - **Same map**: `move_to(object, hex, elevation)`, the target's hex a
//!   constant (a marker, a static reference) or read at run time (a
//!   critter), when the current map is the target's.
//! - **The player to another built map**: the arrival global is set to the
//!   packed target and `load_map(map, 0)` runs; the destination's map
//!   script calls `override_map_start` in `map_enter_p_proc` and again in
//!   `map_update_p_proc`, which the engine runs once the load has placed
//!   the player (a map script's `map_enter_p_proc` did not move the player
//!   in the pinned engine: the player stayed on the entrance; measured
//!   2026-12-05) ([`Gen::arrival_check`]).
//! - **A named actor to another map holding its presence copy**: its
//!   presence global is set to the packed target; its instance on the
//!   current map hides (or, on the target's map, moves and shows), and each
//!   instance applies the global itself at map entry and on its ticks
//!   ([`Gen::presence_check`]).
//! - Anything else is a counted fallback naming why: a target on a map the
//!   layer does not build, an actor with no copy on the target's map (it
//!   stays), an object that is no critter (objects do not travel), or a
//!   subject or target known only at run time (same map only).

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw, HostWord};
use crate::ir::{Call, Expr, FormKey, PlacedKind, RefExpr};
use crate::lowered::Outcome;
use crate::package_bus::{arrival_global, at, presence_global};

/// `load_map(map, entrance)`: a transition to the map's default entrance.
pub const LOAD_MAP: HostWord = HostWord {
    name: "load_map",
    args: 2,
    push: false,
};

/// `override_map_start(x, y, elevation, orientation)`: places the player
/// on the entered map (hex `y * 200 + x`).
pub const OVERRIDE_MAP_START: HostWord = HostWord {
    name: "override_map_start",
    args: 4,
    push: false,
};

/// The travel words, for the table test.
pub const WORDS: &[HostWord] = &[LOAD_MAP, OVERRIDE_MAP_START];

/// Where a move goes, from the placement.
#[derive(Debug, Clone)]
struct Spot {
    map: String,
    number: u32,
    hex: u32,
    elevation: u8,
    /// The target reference.
    form: FormKey,
    /// A critter: on its own map its hex is read at run time.
    mobile: bool,
}

/// Who moves.
enum Mover {
    Player,
    /// A critter: its reference when the lowering names one placement.
    Actor(Option<FormKey>),
    /// An object that is no critter, with its maps.
    Object(Vec<String>),
    /// Known only at run time.
    Runtime,
}

impl Gen<'_, '_> {
    fn move_target(&self, r: &RefExpr) -> Result<Spot, &'static str> {
        let form = match r {
            RefExpr::Placed(form) => form.clone(),
            RefExpr::Linked(inner) => match &**inner {
                RefExpr::Placed(form) => self
                    .linked_target(form)
                    .ok_or("a target with no linked reference in the slice")?,
                RefExpr::SelfRef if self.scope.has_self => match self.own_linked() {
                    Ok(list) if list.len() == 1 => list[0].1.clone(),
                    _ => return Err("a target known only at run time"),
                },
                _ => return Err("a target known only at run time"),
            },
            _ => return Err("a target known only at run time"),
        };
        let placement = &self.ctx.facts.placement;
        let object = placement
            .of_reference(&form)
            .find(|o| !o.presence)
            .or_else(|| placement.of_reference(&form).next())
            .ok_or("the target is on a map the layer does not build")?;
        Ok(Spot {
            map: object.map.clone(),
            number: object.map_number,
            hex: object.hex,
            elevation: object.elevation,
            mobile: object.kind == PlacedKind::Critter && !object.marker,
            form,
        })
    }

    fn mover(&self, on: &Option<RefExpr>) -> Mover {
        let placement = &self.ctx.facts.placement;
        let of = |form: &FormKey| -> Mover {
            let objects: Vec<_> = placement.of_reference(form).collect();
            match objects.first() {
                Some(o) if o.kind == PlacedKind::Critter => Mover::Actor(Some(form.clone())),
                Some(_) => Mover::Object(objects.iter().map(|o| o.map.clone()).collect()),
                None => Mover::Runtime,
            }
        };
        match on {
            Some(RefExpr::Player) => Mover::Player,
            None | Some(RefExpr::SelfRef) => match &self.actor {
                Some(base) => {
                    let placements = self
                        .ctx
                        .module
                        .actors
                        .get(base)
                        .map(|a| a.placements.clone())
                        .unwrap_or_default();
                    match placements.as_slice() {
                        [only] => Mover::Actor(Some(only.clone())),
                        _ => Mover::Actor(None),
                    }
                }
                None if self.scope.has_self => {
                    Mover::Object(self.program_maps().into_iter().collect())
                }
                None => Mover::Runtime,
            },
            Some(RefExpr::Placed(form)) => of(form),
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(form) => {
                    self.linked_target(form).map_or(Mover::Runtime, |t| of(&t))
                }
                _ => Mover::Runtime,
            },
            Some(RefExpr::Var(_) | RefExpr::Action) => Mover::Runtime,
        }
    }

    /// Jumps to `label` unless the current map is `number`.
    fn unless_map(p: &mut Proc, number: u32, label: &str) {
        p.branch_false(label, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(number as i32);
            p.binary("eq");
        });
    }

    /// `move_to(t, hex, elevation)` of the object in temporary `t` onto the
    /// spot, on the spot's own map (the caller checks it).
    fn move_onto(&mut self, p: &mut Proc, t: u32, spot: &Spot) {
        if spot.mobile {
            let d = p.temp();
            self.slot_object(p, &spot.form);
            p.store_local(d);
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(d));
            p.fetch_local(t);
            p.fetch_local(d);
            p.host(hw::TILE_NUM);
            p.fetch_local(d);
            p.host(hw::ELEVATION);
            p.host_stmt(hw::MOVE_TO);
            p.place(&skip);
        } else {
            p.fetch_local(t);
            p.push_i(spot.hex as i32);
            p.push_i(i32::from(spot.elevation));
            p.host_stmt(hw::MOVE_TO);
        }
    }

    /// The move as before: both objects read at run time, on the current
    /// map only.
    fn move_at_run_time(&mut self, p: &mut Proc, on: &Option<RefExpr>, target: &RefExpr) {
        let d = p.temp();
        self.object(p, target);
        p.store_local(d);
        self.with_object(p, on, |_, p, t| {
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(d));
            p.fetch_local(t);
            p.fetch_local(d);
            p.host(hw::TILE_NUM);
            p.fetch_local(d);
            p.host(hw::ELEVATION);
            p.host_stmt(hw::MOVE_TO);
            p.place(&skip);
        });
    }

    /// The subject moved onto the spot when the current map is the
    /// spot's.
    fn move_here(&mut self, p: &mut Proc, on: &Option<RefExpr>, spot: &Spot) {
        let skip = p.label();
        Self::unless_map(p, spot.number, &skip);
        let spot = spot.clone();
        self.with_object(p, on, |g, p, t| g.move_onto(p, t, &spot));
        p.place(&skip);
    }

    fn moved(&mut self) {
        self.count_in(Section::State, Outcome::Compiled, "");
        self.count(Outcome::Compiled, "");
    }

    /// `MoveTo` and its marker forms (module notes).
    pub(crate) fn move_to(&mut self, p: &mut Proc, call: &Call) {
        let name = match &call.func {
            crate::ir::Func::Known(id) => id.name(),
            crate::ir::Func::Unsupported { .. } => "MoveTo",
        };
        let Some(Expr::Ref(target)) = call.args.first() else {
            self.fallback(&format!("{name} of no reference; dropped"));
            return;
        };
        let spot = match self.move_target(target) {
            Ok(spot) => spot,
            Err(reason @ "the target is on a map the layer does not build") => {
                self.fallback(&format!("{name}: {reason}; skipped (gap M)"));
                return;
            }
            Err(reason) => {
                self.move_at_run_time(p, &call.on, target);
                self.fallback(&format!("{name}: {reason}; same map only"));
                return;
            }
        };
        match self.mover(&call.on) {
            Mover::Player => {
                let other = p.label();
                let end = p.label();
                Self::unless_map(p, spot.number, &other);
                let t = p.temp();
                p.host(hw::DUDE_OBJ);
                p.store_local(t);
                self.move_onto(p, t, &spot);
                p.jump(&end);
                p.place(&other);
                if let Some(g) = self.ctx.numbers.global(&arrival_global()) {
                    self.set_global(p, g, at::pack(spot.number, spot.hex, spot.elevation));
                    p.push_i(spot.number as i32);
                    p.push_i(0);
                    p.host(LOAD_MAP);
                }
                p.place(&end);
                self.moved();
            }
            Mover::Actor(reference) => {
                let presence = reference
                    .as_ref()
                    .and_then(|r| self.ctx.numbers.global(&presence_global(r)));
                let maps: Vec<String> = match &reference {
                    Some(r) => self
                        .ctx
                        .facts
                        .placement
                        .of_reference(r)
                        .map(|o| o.map.clone())
                        .collect(),
                    None => self.program_maps().into_iter().collect(),
                };
                if let Some(g) = presence {
                    self.set_global(p, g, at::pack(spot.number, spot.hex, spot.elevation));
                    let spot2 = spot.clone();
                    self.with_object(p, &call.on, |g2, p, t| {
                        let other = p.label();
                        let end = p.label();
                        Self::unless_map(p, spot2.number, &other);
                        g2.move_onto(p, t, &spot2);
                        g2.set_global(p, g, (spot2.number as i32) * at::MAP_UNIT + at::SETTLED);
                        p.fetch_local(t);
                        p.push_i(0);
                        p.host(hw::SET_OBJ_VISIBILITY);
                        p.jump(&end);
                        p.place(&other);
                        p.fetch_local(t);
                        p.push_i(1);
                        p.host(hw::SET_OBJ_VISIBILITY);
                        p.place(&end);
                    });
                    self.moved();
                } else if maps.contains(&spot.map) {
                    self.move_here(p, &call.on, &spot);
                    self.moved();
                } else {
                    self.fallback(&format!(
                        "{name} of an actor to a map where it has no presence copy: it stays \
                         (gap P)"
                    ));
                }
            }
            Mover::Object(maps) => {
                if maps.contains(&spot.map) {
                    self.move_here(p, &call.on, &spot);
                    self.moved();
                } else {
                    self.fallback(&format!(
                        "{name} of an object that is no critter to another map: objects do not \
                         travel; skipped (gap M)"
                    ));
                }
            }
            Mover::Runtime => {
                self.move_here(p, &call.on, &spot);
                self.fallback(&format!(
                    "{name} of an object known only at run time: moved when it stands on the \
                     target's map"
                ));
            }
        }
    }

    /// A map script's arrival (`map_enter_p_proc` and `map_update_p_proc`):
    /// applies any pending runtime `AddItemToLeveledList` container restocks
    /// for this map, then `override_map_start` onto the packed hex when the
    /// arrival names this map. In `map_enter_p_proc`, an arrival naming another
    /// map is also cleared to -1; in `map_update_p_proc` it is preserved,
    /// because a `mod_request_map_update` broadcast can run on the old map
    /// before a queued `load_map` transition enters the destination map.
    pub(crate) fn arrival_check(&mut self, p: &mut Proc, number: u32) {
        self.apply_list_restocks(p, number);
        let Some(g) = self.ctx.numbers.global(&arrival_global()) else {
            return;
        };
        let v = p.temp();
        self.get_global(p, g);
        p.store_local(v);
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.fetch_local(v);
            p.push_i(0);
            p.binary("ge");
        });
        let clear = p.label();
        let mismatch = if p.name == "map_enter_p_proc" {
            &clear
        } else {
            &skip
        };
        p.branch_false(mismatch, |p| {
            p.fetch_local(v);
            p.push_i(at::MAP_UNIT);
            p.binary("div");
            p.push_i(number as i32);
            p.binary("eq");
        });
        let hex = p.temp();
        p.fetch_local(v);
        p.push_i(at::HEX_UNIT);
        p.binary("div");
        p.push_i(at::HEX_FIELD);
        p.binary("mod");
        p.store_local(hex);
        p.fetch_local(hex);
        p.push_i(200);
        p.binary("mod");
        p.fetch_local(hex);
        p.push_i(200);
        p.binary("div");
        p.fetch_local(v);
        p.push_i(at::HEX_UNIT);
        p.binary("mod");
        p.push_i(0);
        p.host(OVERRIDE_MAP_START);
        p.place(&clear);
        self.set_global(p, g, -1);
        p.place(&skip);
        self.count_in(Section::State, Outcome::Compiled, "");
    }

    /// Applies any pending runtime `AddItemToLeveledList` restocks to placed
    /// containers on map `number` (`crate::list_injection`): each matching
    /// container is stocked once when its trigger global becomes non-zero.
    fn apply_list_restocks(&mut self, p: &mut Proc, number: u32) {
        let restocks: Vec<_> = self
            .ctx
            .module
            .list_injection
            .restocks_for_map(number)
            .cloned()
            .collect();
        if restocks.is_empty() {
            return;
        }
        let obj = p.temp();
        for r in restocks {
            let pids: Vec<(u32, i32)> = r
                .items
                .iter()
                .filter_map(|(form, count)| {
                    self.ctx.numbers.pids.get(form).map(|&pid| (pid, *count))
                })
                .collect();
            if pids.is_empty() {
                continue;
            }
            let (Some(trigger_g), Some(applied_g)) = (
                self.ctx.numbers.global(&r.trigger),
                self.ctx.numbers.global(&r.applied),
            ) else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(trigger_g as i32);
                p.host(hw::GLOBAL_VAR);
            });
            p.branch_false(&next, |p| {
                p.push_i(applied_g as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(r.applied_mask);
                p.binary("band");
                p.unary("not");
            });
            p.push_i(r.container_hex as i32);
            p.push_i(i32::from(r.container_elevation));
            p.push_i(r.container_pid as i32);
            p.host(hw::TILE_CONTAINS_PID_OBJ);
            p.store_local(obj);
            p.branch_false(&next, |p| p.fetch_local(obj));
            self.set_bits(p, applied_g, r.applied_mask);
            for (pid, count) in pids {
                p.fetch_local(obj);
                p.push_i(pid as i32);
                p.push_i(0);
                p.push_i(0);
                p.push_i(-1);
                p.host(hw::CREATE_OBJECT_SID);
                p.push_i(count);
                p.host(hw::ADD_MULT_OBJS_TO_INVEN);
            }
            p.place(&next);
            self.count_in(Section::State, Outcome::Compiled, "");
        }
    }

    /// The running actor's presence move global, for a named actor.
    pub(crate) fn own_presence(&self) -> Option<u32> {
        let base = self.actor.as_ref()?;
        let actor = self.ctx.module.actors.get(base)?;
        let [only] = actor.placements.as_slice() else {
            return None;
        };
        self.ctx.numbers.global(&presence_global(only))
    }

    /// In a named actor's program: applies its presence move. On the
    /// destination map an instance not yet there moves onto the hex,
    /// settles the global and shows itself (`entering`: it also shows
    /// itself when settled); on any other map it hides.
    pub(crate) fn presence_check(&mut self, p: &mut Proc, entering: bool) {
        let Some(g) = self.own_presence() else {
            return;
        };
        let v = p.temp();
        self.get_global(p, g);
        p.store_local(v);
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(v));
        let away = p.label();
        let end = p.label();
        p.branch_false(&away, |p| {
            p.fetch_local(v);
            p.push_i(at::MAP_UNIT);
            p.binary("div");
            p.host(hw::CUR_MAP_INDEX);
            p.binary("eq");
        });
        let settled = p.label();
        p.branch_false(&settled, |p| {
            p.fetch_local(v);
            p.push_i(at::HEX_UNIT);
            p.binary("mod");
            p.push_i(at::SETTLED);
            p.binary("ne");
        });
        p.host(hw::SELF_OBJ);
        p.fetch_local(v);
        p.push_i(at::HEX_UNIT);
        p.binary("div");
        p.push_i(at::HEX_FIELD);
        p.binary("mod");
        p.fetch_local(v);
        p.push_i(at::HEX_UNIT);
        p.binary("mod");
        p.host_stmt(hw::MOVE_TO);
        self.set_global_with(p, g, |_, p| {
            p.fetch_local(v);
            p.push_i(at::MAP_UNIT);
            p.binary("div");
            p.push_i(at::MAP_UNIT);
            p.binary("mul");
            p.push_i(at::SETTLED);
            p.binary("add");
        });
        p.host(hw::SELF_OBJ);
        p.push_i(0);
        p.host(hw::SET_OBJ_VISIBILITY);
        // With presence copies, the rule's own state follows (spec 7.6).
        let copied = self.copied();
        if copied {
            self.flag_bit(p, locals::HERE, true);
        }
        p.jump(&end);
        p.place(&settled);
        if entering {
            p.host(hw::SELF_OBJ);
            p.push_i(0);
            p.host(hw::SET_OBJ_VISIBILITY);
            if copied {
                self.flag_bit(p, locals::HERE, true);
            }
        }
        p.jump(&end);
        p.place(&away);
        p.host(hw::SELF_OBJ);
        p.push_i(1);
        p.host(hw::SET_OBJ_VISIBILITY);
        if copied {
            self.flag_bit(p, locals::HERE | locals::LEAVING, false);
        }
        p.place(&end);
        p.place(&skip);
    }
}
