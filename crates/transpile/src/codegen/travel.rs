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

use super::activation::OwnKey;
use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw, HostWord};
use crate::ir::{Call, Expr, FormKey, PlacedKind, RefExpr};
use crate::lowered::Outcome;
use crate::package_bus::{arrival_global, at, place_global, presence_global};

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

/// The most hexes a marker is moved aside of its target. The source sends help
/// from out of sight, 80 to 120 hexes away, and its compass leads there; here
/// nothing does, so it comes in sight.
const MAX_ASIDE: i32 = 8;

/// `MoveTo X east north`: the direction (0 north-east, then clockwise) and
/// the hexes, [`MAX_ASIDE`] at most; none for less than half a hex.
fn offset(call: &Call, units_per_hex: i32) -> Option<(i32, i32)> {
    let side = |at: usize| match call.args.get(at) {
        Some(Expr::Int(v)) => f64::from(*v),
        Some(Expr::Float(v)) => f64::from(*v),
        _ => 0.0,
    };
    let (east, north) = (side(1), side(2));
    let steps = (east.hypot(north) / f64::from(units_per_hex.max(1))).round() as i32;
    let direction = ((60.0 - north.atan2(east).to_degrees()) / 60.0).round() as i32;
    (steps > 0).then(|| (direction.rem_euclid(6), steps.min(MAX_ASIDE)))
}

/// What a call takes as a place: what a distance is measured from or to, what
/// somebody is moved onto, and where a gun stands; those known at run time only.
pub(crate) fn places(call: &Call) -> Vec<&RefExpr> {
    let crate::ir::Func::Known(id) = &call.func else {
        return Vec::new();
    };
    let target = match call.args.first() {
        Some(Expr::Ref(target)) => Some(target),
        _ => None,
    };
    let on = call.on.as_ref();
    let subject = on.filter(|_| matches!(id.name(), "GetDistance" | "FireWeapon"));
    let asks = matches!(
        id.name(),
        "GetDistance" | "MoveTo" | "MoveToMarker" | "MoveToMarkerWithFade"
    );
    let target = target.into_iter().filter(|_| asks);
    target
        .chain(subject)
        .filter(|r| matches!(r, RefExpr::Var(_) | RefExpr::Linked(_)))
        .collect()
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
                    Ok(list) if list.len() == 1 && !matches!(list[0].0, OwnKey::At(_)) => {
                        list[0].1.clone()
                    }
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
    pub(super) fn unless_map(p: &mut Proc, number: u32, label: &str) {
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
        let asks = self.may_be_waited_for(on);
        self.with_object(p, on, |g, p, t| {
            let skip = p.label();
            p.branch_false(&skip, |p| p.fetch_local(d));
            g.moving(
                p,
                asks,
                |p| p.fetch_local(t),
                |_, p| {
                    p.fetch_local(t);
                    p.fetch_local(d);
                    p.host(hw::TILE_NUM);
                    p.fetch_local(d);
                    p.host(hw::ELEVATION);
                    p.host_stmt(hw::MOVE_TO);
                },
            );
            p.place(&skip);
        });
    }

    /// The subject moved onto the spot when the current map is the
    /// spot's.
    fn move_here(&mut self, p: &mut Proc, on: &Option<RefExpr>, spot: &Spot) {
        let skip = p.label();
        Self::unless_map(p, spot.number, &skip);
        let spot = spot.clone();
        let asks = self.may_be_waited_for(on);
        self.with_object(p, on, |g, p, t| {
            g.moving(
                p,
                asks,
                |p| p.fetch_local(t),
                |g, p| g.move_onto(p, t, &spot),
            );
        });
        p.place(&skip);
    }

    /// Whether an instance of `reference`, the original or a presence copy,
    /// is placed on map `map`.
    fn stands_on(&self, reference: &FormKey, map: &str) -> bool {
        self.ctx
            .facts
            .placement
            .of_reference(reference)
            .any(|o| o.map == map)
    }

    /// A presence move (module notes): global `g` set to the packed spot;
    /// the instance on the current map moves there and shows when the map
    /// is the spot's, else hides.
    fn presence_move(&mut self, p: &mut Proc, on: &Option<RefExpr>, g: u32, spot: &Spot) {
        self.set_global(p, g, at::pack(spot.number, spot.hex, spot.elevation));
        let spot2 = spot.clone();
        let asks = self.may_be_waited_for(on);
        self.with_object(p, on, |g2, p, t| {
            let other = p.label();
            let end = p.label();
            Self::unless_map(p, spot2.number, &other);
            g2.moving(
                p,
                asks,
                |p| p.fetch_local(t),
                |g2, p| {
                    g2.move_onto(p, t, &spot2);
                },
            );
            g2.set_global(p, g, (spot2.number as i32) * at::MAP_UNIT + at::SETTLED);
            g2.set_hidden(p, asks, |p| p.fetch_local(t), |_, p| p.push_i(0));
            p.jump(&end);
            p.place(&other);
            p.fetch_local(t);
            p.push_i(1);
            p.host(hw::SET_OBJ_VISIBILITY);
            p.place(&end);
        });
    }

    /// Whether the home of `reference` is on no map of the layer: only
    /// copies of it stand there.
    fn homeless(&self, reference: &FormKey) -> bool {
        let mut objects = self.ctx.facts.placement.of_reference(reference).peekable();
        objects.peek().is_some() && objects.all(|o| o.presence)
    }

    /// The move of what a `ref` variable holds (contracts 14.95): for each
    /// reference with copies it can hold, a presence move as for one named,
    /// then a jump to `end`. To no spot (a place no map has) for those
    /// whose own home is on no map either. What is none of them goes on
    /// after this. Returns whether some reference was served.
    fn moves_by_variable(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        spot: Option<&Spot>,
        end: &str,
    ) -> bool {
        let Some((mut forms, _)) = self.held_subjects(on) else {
            return false;
        };
        let Some(subject) = on else {
            return false;
        };
        let numbers = self.ctx.numbers;
        forms.retain(|r| {
            numbers.global(&presence_global(r)).is_some()
                && match spot {
                    Some(spot) => self.stands_on(r, &spot.map),
                    None => self.homeless(r),
                }
        });
        if forms.is_empty() {
            return false;
        }
        self.by_held(
            p,
            subject,
            &forms,
            end,
            |g, p, form| {
                let Some((form, global)) =
                    form.and_then(|r| Some((r, numbers.global(&presence_global(r))?)))
                else {
                    return false;
                };
                let on = Some(RefExpr::Placed(form.clone()));
                match spot {
                    Some(spot) => g.presence_move(p, &on, global, spot),
                    None => g.move_nowhere(p, &on, global),
                }
                true
            },
            false,
        );
        true
    }

    /// Sends a person away from every map ([`at::NOWHERE`]).
    fn move_nowhere(&mut self, p: &mut Proc, on: &Option<RefExpr>, g: u32) {
        self.set_global(p, g, at::NOWHERE);
        self.with_object(p, on, |_, p, t| {
            p.fetch_local(t);
            p.push_i(1);
            p.host(hw::SET_OBJ_VISIBILITY);
        });
    }

    /// A move to a target on no map of the layer, of someone whose home is
    /// on none: the source keeps people there while it has no use for them,
    /// so he leaves (contracts 14.95). False, with nothing emitted, for
    /// anybody else.
    fn moved_nowhere(&mut self, p: &mut Proc, on: &Option<RefExpr>) -> bool {
        match self.mover(on) {
            Mover::Actor(Some(r)) if self.homeless(&r) => {
                let Some(g) = self.ctx.numbers.global(&presence_global(&r)) else {
                    return false;
                };
                self.move_nowhere(p, on, g);
                true
            }
            Mover::Runtime => {
                let end = p.label();
                let served = self.moves_by_variable(p, on, None, &end);
                p.place(&end);
                served
            }
            _ => false,
        }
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
        if let Some(g) = self.moved_place(&call.on) {
            self.move_place(p, call, g, target);
            self.moved();
            return;
        }
        if self.moved_place(&Some(target.clone())).is_some() {
            self.move_to_moved(p, &call.on, target);
            self.moved();
            return;
        }
        let spot = match self.move_target(target) {
            Ok(spot) => spot,
            Err("the target is on a map the layer does not build")
                if self.moved_nowhere(p, &call.on) =>
            {
                self.moved();
                return;
            }
            Err(reason @ "the target is on a map the layer does not build") => {
                self.fallback(&format!("{name}: {reason}; skipped (gap M)"));
                return;
            }
            Err(_) if self.move_to_held(p, name, &call.on, target) => return,
            Err(reason) => {
                self.move_at_run_time(p, &call.on, target);
                self.fallback(&format!("{name}: {reason}; same map only"));
                return;
            }
        };
        self.move_to_spot(p, name, &call.on, &spot);
    }

    /// The global of the place of a marker scripts move (contracts 14.169).
    pub(super) fn moved_place(&self, r: &Option<RefExpr>) -> Option<u32> {
        match r {
            Some(RefExpr::Placed(form)) => self.ctx.numbers.global(&place_global(form)),
            _ => None,
        }
    }

    /// `<marker>.MoveTo target`: the marker's global takes the target's
    /// place. A target that is nowhere here leaves it where it is.
    fn move_place(&mut self, p: &mut Proc, call: &Call, g: u32, target: &RefExpr) {
        let (at, t) = (p.temp(), p.temp());
        let skip = p.label();
        let known = self.move_target(target).ok().filter(|spot| !spot.mobile);
        let held = Some(target.clone());
        match known.filter(|_| self.moved_place(&held).is_none()) {
            Some(spot) => {
                p.push_i(at::pack(spot.number, spot.hex, spot.elevation));
                p.store_local(at);
            }
            None => {
                p.push_i(-1);
                p.store_local(at);
                if let Some(place) = self.place_procedure(&held) {
                    p.call(&place);
                    p.store_local(at);
                }
                let there = p.label();
                p.branch_false(&there, |p| {
                    p.fetch_local(at);
                    p.push_i(0);
                    p.binary("lt");
                });
                self.object_there(p, target);
                p.store_local(t);
                p.branch_false(&skip, |p| p.fetch_local(t));
                Self::unless_there(p, t, &skip);
                p.fetch_local(t);
                p.host(hw::TILE_NUM);
                p.push_i(at::HEX_UNIT);
                p.binary("mul");
                p.fetch_local(t);
                p.host(hw::ELEVATION);
                p.binary("add");
                p.store_local(at);
                p.place(&there);
                p.fetch_local(at);
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(at::MAP_UNIT);
                p.binary("mul");
                p.binary("add");
                p.store_local(at);
            }
        }
        if let Some((direction, steps)) = offset(call, self.ctx.units_per_hex) {
            // at + (the hex so far off - the hex) * HEX_UNIT
            let hex = p.temp();
            p.fetch_local(at);
            p.push_i(at::MAP_UNIT);
            p.binary("mod");
            p.push_i(at::HEX_UNIT);
            p.binary("div");
            p.store_local(hex);
            p.fetch_local(at);
            p.fetch_local(hex);
            p.push_i(direction);
            p.push_i(steps);
            p.host(hw::TILE_NUM_IN_DIRECTION);
            p.fetch_local(hex);
            p.binary("sub");
            p.push_i(at::HEX_UNIT);
            p.binary("mul");
            p.binary("add");
            p.store_local(at);
        }
        self.set_global_with(p, g, |_, p| p.fetch_local(at));
        p.place(&skip);
    }

    /// `X.MoveTo <a marker scripts move>`: on the current map only.
    fn move_to_moved(&mut self, p: &mut Proc, on: &Option<RefExpr>, target: &RefExpr) {
        let skip = p.label();
        self.move_to_place(p, on, target, &skip, None);
        p.place(&skip);
    }

    /// The move of `on` to where `target`'s procedure says it is, then a jump
    /// to `done`; to `skip` when it is nowhere on the current map.
    fn move_to_place(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        target: &RefExpr,
        skip: &str,
        done: Option<&str>,
    ) {
        let Some(place) = self.place_procedure(&Some(target.clone())) else {
            return;
        };
        let at = p.temp();
        p.call(&place);
        p.store_local(at);
        p.branch_false(skip, |p| {
            p.fetch_local(at);
            p.push_i(0);
            p.binary("ge");
        });
        let asks = self.may_be_waited_for(on);
        self.with_object(p, on, |g, p, t| {
            g.moving(
                p,
                asks,
                |p| p.fetch_local(t),
                |_, p| {
                    p.fetch_local(t);
                    for part in ["div", "mod"] {
                        p.fetch_local(at);
                        p.push_i(at::HEX_UNIT);
                        p.binary(part);
                    }
                    p.host_stmt(hw::MOVE_TO);
                },
            );
        });
        if let Some(done) = done {
            p.jump(done);
        }
    }

    /// Whether `on` can be moved to `spot` from another map: the player, and
    /// who has a copy there.
    fn comes_from_afar(&self, on: &Option<RefExpr>, spot: &Spot) -> bool {
        let copy = |r: &FormKey| {
            let kept = self.ctx.numbers.global(&presence_global(r));
            kept.is_some() && self.stands_on(r, &spot.map)
        };
        match self.mover(on) {
            Mover::Player => true,
            Mover::Actor(Some(r)) => copy(&r),
            Mover::Actor(None) => {
                let own = self.own_presences();
                own.iter().any(|(_, _, r)| self.stands_on(r, &spot.map))
            }
            Mover::Object(_) => false,
            Mover::Runtime => {
                let held = self.held_subjects(on);
                held.is_some_and(|(forms, _)| forms.iter().any(copy))
            }
        }
    }

    /// `X.MoveTo <variable>` when the variable can hold a marker (contracts
    /// 14.169). To one on another map, for whoever can come from afar, the
    /// move as to one named, marker by marker; else, for all of them at once,
    /// onto where the marker is on this map. An object the variable holds is
    /// asked for its place at run time. False, with nothing emitted, when it
    /// holds no marker.
    fn move_to_held(
        &mut self,
        p: &mut Proc,
        name: &str,
        on: &Option<RefExpr>,
        target: &RefExpr,
    ) -> bool {
        let held = Some(target.clone());
        if !self.made_at_a_place(&held) {
            return false;
        }
        let (mut forms, _) = self.held_subjects(&held).unwrap_or_default();
        forms.retain(|form| {
            let spot = self.is_place(form).then(|| {
                let named = RefExpr::Placed(form.clone());
                self.move_target(&named).ok()
            });
            spot.flatten()
                .is_some_and(|spot| self.comes_from_afar(on, &spot))
        });
        let end = p.label();
        self.by_held(
            p,
            target,
            &forms,
            &end,
            |g, p, form| {
                let spot = form.map(|form| g.move_target(&RefExpr::Placed(form.clone())));
                let Some(Ok(spot)) = spot else {
                    return false;
                };
                g.move_to_spot(p, name, on, &spot);
                true
            },
            false,
        );
        let object = p.label();
        self.move_to_place(p, on, target, &object, Some(&end));
        p.place(&object);
        self.move_at_run_time(p, on, target);
        p.place(&end);
        self.moved();
        true
    }

    /// The move of `on` to a spot known at build time.
    fn move_to_spot(&mut self, p: &mut Proc, name: &str, on: &Option<RefExpr>, spot: &Spot) {
        match self.mover(on) {
            Mover::Player => {
                let other = p.label();
                let end = p.label();
                Self::unless_map(p, spot.number, &other);
                let t = p.temp();
                p.host(hw::DUDE_OBJ);
                p.store_local(t);
                self.move_onto(p, t, spot);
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
                // One of several references moving itself: each instance by
                // its slot, those with a copy on the target's map.
                let own: Vec<(u32, u32)> = if reference.is_none() {
                    self.own_presences()
                        .into_iter()
                        .filter(|(_, _, r)| self.stands_on(r, &spot.map))
                        .filter_map(|(k, g, _)| Some((k?, g)))
                        .collect()
                } else {
                    Vec::new()
                };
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
                // With no copy there it stays where it is: moved, it would
                // stand nowhere.
                let presence = presence.filter(|_| {
                    reference
                        .as_ref()
                        .is_none_or(|r| self.stands_on(r, &spot.map))
                });
                if let Some(g) = presence {
                    self.presence_move(p, on, g, spot);
                    self.moved();
                } else if !own.is_empty() {
                    let end = p.label();
                    for (k, g) in own {
                        let next = p.label();
                        p.branch_false(&next, |p| {
                            p.push_i(locals::SLOT as i32);
                            p.host(hw::LOCAL_VAR);
                            p.push_i(k as i32);
                            p.binary("eq");
                        });
                        self.presence_move(p, on, g, spot);
                        p.jump(&end);
                        p.place(&next);
                    }
                    self.move_here(p, on, spot);
                    p.place(&end);
                    self.moved();
                } else if maps.contains(&spot.map) {
                    self.move_here(p, on, spot);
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
                    self.move_here(p, on, spot);
                    self.moved();
                } else {
                    self.fallback(&format!(
                        "{name} of an object that is no critter to another map: objects do not \
                         travel; skipped (gap M)"
                    ));
                }
            }
            Mover::Runtime => {
                let end = p.label();
                self.moves_by_variable(p, on, Some(spot), &end);
                self.move_here(p, on, spot);
                p.place(&end);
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
                    self.ctx
                        .numbers
                        .pids
                        .get(form)
                        .map(|&pid| (pid, self.objects_of(pid, *count)))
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

    /// The presence move globals of the running actor's placed references,
    /// each with its reference: with no slot for its only one, with the
    /// slot that tells its instances for one of several.
    pub(crate) fn own_presences(&self) -> Vec<(Option<u32>, u32, FormKey)> {
        let placements = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .map(|a| a.placements.as_slice())
            .unwrap_or_default();
        let numbers = self.ctx.numbers;
        placements
            .iter()
            .filter_map(|r| {
                let g = numbers.global(&presence_global(r))?;
                let k = match placements {
                    [_] => None,
                    _ => Some(numbers.slots.get(r)?.k),
                };
                Some((k, g, r.clone()))
            })
            .collect()
    }

    /// In an actor's program: applies its presence move. On the
    /// destination map an instance not yet there moves onto the hex,
    /// settles the global and shows itself (`entering`: it also shows
    /// itself when settled); on any other map it hides. With several
    /// placed references, only the instances of the moved one.
    pub(crate) fn presence_check(&mut self, p: &mut Proc, entering: bool) {
        for (k, g, _) in self.own_presences() {
            let mark = p.mark();
            let next = p.label();
            if let Some(k) = k {
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            self.apply_presence(p, g, entering);
            if k.is_some() {
                p.place(&next);
                p.release(mark);
            }
        }
    }

    /// The presence move in global `g`, applied by the running instance
    /// ([`Gen::presence_check`]).
    fn apply_presence(&mut self, p: &mut Proc, g: u32, entering: bool) {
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
        let asks = self.self_is_waited_for();
        self.moving(
            p,
            asks,
            |p| p.host(hw::SELF_OBJ),
            |_, p| {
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
            },
        );
        self.set_global_with(p, g, |_, p| {
            p.fetch_local(v);
            p.push_i(at::MAP_UNIT);
            p.binary("div");
            p.push_i(at::MAP_UNIT);
            p.binary("mul");
            p.push_i(at::SETTLED);
            p.binary("add");
        });
        self.show_self(p);
        // With presence copies, the rule's own state follows (spec 7.6).
        let copied = self.copied();
        if copied {
            self.flag_bit(p, locals::HERE, true);
        }
        p.jump(&end);
        p.place(&settled);
        if entering {
            self.show_self(p);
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
