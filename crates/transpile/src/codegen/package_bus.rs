//! The package bus in code (`crate::package_bus`, spec 5.9, 7.2, 7.4):
//! package calls run on any actor (`EvaluatePackage`, `AddScriptPackage`,
//! `RemoveScriptPackage`, `ResetAI`), reads of an actor's current package
//! (`GetIsCurrentPackage`, `GetCurrentAIPackage`), the actor's own
//! consumer `pk_bus` (called at map entry and at the start of each
//! `critter_p_proc` tick) and the runner's publication of its selection.
//!
//! A call on an actor with a bus global writes the global; on the running
//! actor without one it writes the runner's locals as before (`ResetAI`
//! also restarts the running package's behaviour: `L_PHASE` and
//! `L_STUCK` to 0; its begin event does not run again, so a package whose
//! begin script resets its actor does not restart every tick). A call on
//! an actor that has no package at all has nothing to change and is
//! folded.

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::ir::{Call, Expr, FormKey, PackageKind, RefExpr, SimKind};
use crate::lowered::Outcome;
use crate::package_bus::{bits, bus_global};

/// Where the runner state of the actor a call names lives.
enum Bus {
    /// The running actor: per instance, its bus global (`Some(k)` for the
    /// instance in slot k, `None` for the only placement), else its locals.
    Own(Vec<(Option<u32>, u32)>),
    /// One placed actor's global, with its base.
    One(u32, FormKey),
    /// A reference known only at run time: the placed actors with a global,
    /// matched by object on the current map.
    ByObject(Vec<(FormKey, u32, FormKey)>),
    /// An actor with no package: nothing to change.
    Idle,
    /// Nothing the lowering can name.
    Nowhere(String),
}

/// The stored type number of a package kind (`PackageKind::from_code`).
fn kind_code(kind: PackageKind) -> i32 {
    match kind {
        PackageKind::Find => 0,
        PackageKind::Follow => 1,
        PackageKind::Escort => 2,
        PackageKind::Eat => 3,
        PackageKind::Sleep => 4,
        PackageKind::Wander => 5,
        PackageKind::Travel => 6,
        PackageKind::Accompany => 7,
        PackageKind::UseItemAt => 8,
        PackageKind::Ambush => 9,
        PackageKind::FleeNotCombat => 10,
        PackageKind::Sandbox => 12,
        PackageKind::Patrol => 13,
        PackageKind::Guard => 14,
        PackageKind::Dialogue => 15,
        PackageKind::UseWeapon => 16,
        PackageKind::Other(n) => i32::from(n),
    }
}

impl Gen<'_, '_> {
    /// The running actor's instances that keep a bus global.
    pub(crate) fn own_bus(&self) -> Vec<(Option<u32>, u32)> {
        let Some(base) = &self.actor else {
            return Vec::new();
        };
        let numbers = self.ctx.numbers;
        let placements = self
            .ctx
            .module
            .actors
            .get(base)
            .map(|a| a.placements.clone())
            .unwrap_or_default();
        if let [only] = placements.as_slice() {
            return numbers
                .global(&bus_global(only))
                .map(|g| vec![(None, g)])
                .unwrap_or_default();
        }
        placements
            .iter()
            .filter_map(|r| {
                let g = numbers.global(&bus_global(r))?;
                let k = numbers.slots.get(r)?.k;
                Some((Some(k), g))
            })
            .collect()
    }

    /// The 1-based ordinal of a package in an actor base's run.
    fn run_ordinal(&self, base: &FormKey, package: Option<&FormKey>) -> Option<i32> {
        let package = package?;
        let run = self.ctx.module.runs.get(base)?;
        run.slots
            .iter()
            .position(|s| &s.package.form == package)
            .map(|i| i as i32 + 1)
    }

    fn has_runner(&self, base: &FormKey) -> bool {
        self.ctx
            .module
            .runs
            .get(base)
            .is_some_and(|r| !r.slots.is_empty())
    }

    fn placed_base(&self, form: &FormKey) -> Option<FormKey> {
        self.ctx
            .numbers
            .slots
            .get(form)
            .and_then(|s| s.placed.as_ref())
            .and_then(|o| o.base.clone())
            .or_else(|| self.ctx.module.refs.get(form).map(|r| r.base.clone()))
    }

    /// The bus of a placed reference.
    fn bus_of_placed(&self, form: &FormKey) -> Bus {
        if let Some(g) = self.ctx.numbers.global(&bus_global(form)) {
            return match self.placed_base(form) {
                Some(base) => Bus::One(g, base),
                None => Bus::Nowhere(format!("reference {form} has no base")),
            };
        }
        match self.placed_base(form) {
            Some(base) if !self.has_runner(&base) => Bus::Idle,
            Some(_) => Bus::Nowhere(
                "an actor with packages and no bus global (not a critter of the layer); dropped"
                    .to_owned(),
            ),
            None => Bus::Nowhere("an actor the layer does not place; dropped".to_owned()),
        }
    }

    fn bus_of(&self, on: &Option<RefExpr>) -> Bus {
        match on {
            None | Some(RefExpr::SelfRef) => match &self.actor {
                Some(base) if !self.has_runner(base) => Bus::Idle,
                Some(_) => Bus::Own(self.own_bus()),
                None => Bus::Nowhere(
                    "run on the running object of a program that is no actor's; dropped".to_owned(),
                ),
            },
            Some(RefExpr::Placed(form)) => self.bus_of_placed(form),
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(form) => match self.linked_target(form) {
                    Some(target) => self.bus_of_placed(&target),
                    None => Bus::Nowhere(
                        "a reference with no linked reference in the slice; dropped".to_owned(),
                    ),
                },
                _ => Bus::Nowhere(
                    "the linked reference of a reference known only at run time; dropped"
                        .to_owned(),
                ),
            },
            Some(RefExpr::Player) => Bus::Idle,
            Some(RefExpr::Var(_) | RefExpr::Action) => {
                let list: Vec<(FormKey, u32, FormKey)> = self
                    .ctx
                    .numbers
                    .globals
                    .iter()
                    .filter(|(id, _)| {
                        id.kind == SimKind::Ref && id.sub == crate::package_bus::PKG_SUB
                    })
                    .filter_map(|(id, g)| {
                        let base = self.placed_base(&id.form)?;
                        Some((id.form.clone(), g.index, base))
                    })
                    .collect();
                if list.is_empty() {
                    Bus::Nowhere(
                        "an actor known only at run time, and no actor keeps a bus global; dropped"
                            .to_owned(),
                    )
                } else {
                    Bus::ByObject(list)
                }
            }
        }
    }

    /// Writes a package call to bus global `g`, for the actor base `base`.
    fn write_bus(&mut self, p: &mut Proc, name: &str, g: u32, ordinal: Option<i32>) {
        match name {
            "AddScriptPackage" => {
                let n = ordinal.unwrap_or(0);
                self.set_global_with(p, g, |gw, p| {
                    gw.get_global(p, g);
                    p.push_i(!bits::SCRIPT_MASK);
                    p.binary("band");
                    p.push_i(n * bits::SCRIPT_UNIT + bits::EVALUATE);
                    p.binary("bor");
                });
            }
            "RemoveScriptPackage" => {
                self.set_global_with(p, g, |gw, p| {
                    gw.get_global(p, g);
                    p.push_i(!bits::SCRIPT_MASK);
                    p.binary("band");
                    p.push_i(bits::EVALUATE);
                    p.binary("bor");
                });
            }
            "ResetAI" => self.set_bits(p, g, bits::REQUESTS),
            _ => self.set_bits(p, g, bits::EVALUATE),
        }
    }

    /// Writes a package call to the running actor's locals.
    fn write_locals(&mut self, p: &mut Proc, name: &str, ordinal: Option<i32>) {
        match name {
            "AddScriptPackage" => {
                self.set_local(p, locals::SCRIPTPKG, ordinal.unwrap_or(0));
                self.given_again(p);
            }
            "RemoveScriptPackage" => self.set_local(p, locals::SCRIPTPKG, 0),
            "ResetAI" => {
                self.set_local(p, locals::PHASE, 0);
                self.set_local(p, locals::STUCK, 0);
            }
            _ => {}
        }
        self.set_local(p, locals::EVP, 1);
    }

    /// `EvaluatePackage`, `AddScriptPackage`, `RemoveScriptPackage` and
    /// `ResetAI` (spec 5.9, 7.2).
    pub(crate) fn package_call(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let package = match call.args.first() {
            Some(Expr::Form(form)) => Some(form.clone()),
            _ => None,
        };
        let compiled = |g: &mut Self| {
            g.count_in(Section::Packages, Outcome::Compiled, "");
            g.count(Outcome::Compiled, "");
        };
        let ordinal_of = |g: &Self, base: &FormKey| -> Result<Option<i32>, String> {
            if name != "AddScriptPackage" {
                return Ok(None);
            }
            match g.run_ordinal(base, package.as_ref()) {
                Some(n) if n as usize <= bits::MAX_ORDINAL => Ok(Some(n)),
                _ => Err(format!(
                    "{name} of a package not in the actor's run (not loaded, or no package \
                     argument); dropped"
                )),
            }
        };
        match self.bus_of(&call.on) {
            Bus::Idle => {
                self.count_in(
                    Section::Packages,
                    Outcome::Folded,
                    "a package call on an actor with no package: nothing to change",
                );
                self.count(Outcome::Folded, "");
            }
            Bus::Nowhere(reason) => self.fallback(&format!("{name}: {reason}")),
            Bus::Own(list) => {
                let Some(base) = self.actor.clone() else {
                    return;
                };
                let ordinal = match ordinal_of(self, &base) {
                    Ok(n) => n,
                    Err(reason) => {
                        self.fallback(&reason);
                        return;
                    }
                };
                match list.as_slice() {
                    [(None, g)] => {
                        let g = *g;
                        self.write_bus(p, name, g, ordinal);
                    }
                    _ => {
                        let end = p.label();
                        for (k, g) in list {
                            let next = p.label();
                            let k = k.unwrap_or(0) as i32;
                            p.branch_false(&next, |p| {
                                p.push_i(locals::SLOT as i32);
                                p.host(hw::LOCAL_VAR);
                                p.push_i(k);
                                p.binary("eq");
                            });
                            self.write_bus(p, name, g, ordinal);
                            p.jump(&end);
                            p.place(&next);
                        }
                        self.write_locals(p, name, ordinal);
                        p.place(&end);
                    }
                }
                compiled(self);
            }
            Bus::One(g, base) => match ordinal_of(self, &base) {
                Ok(ordinal) => {
                    self.write_bus(p, name, g, ordinal);
                    compiled(self);
                }
                Err(reason) => self.fallback(&reason),
            },
            Bus::ByObject(list) => {
                let t = p.temp();
                let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
                self.object(p, &on);
                p.store_local(t);
                let end = p.label();
                p.branch_false(&end, |p| p.fetch_local(t));
                for (form, g, base) in list {
                    let Ok(ordinal) = ordinal_of(self, &base) else {
                        continue;
                    };
                    let next = p.label();
                    p.branch_false(&next, |p| {
                        p.fetch_local(t);
                        self.slot_object(p, &form);
                        p.binary("eq");
                    });
                    self.write_bus(p, name, g, ordinal);
                    p.jump(&end);
                    p.place(&next);
                }
                p.place(&end);
                compiled(self);
            }
        }
    }

    /// The running actor's consumer `pk_bus`, when one of its instances
    /// keeps a bus global: takes the script package, and the request bits
    /// (cleared once taken). Returns whether it was made.
    pub(crate) fn bus_procedure(&mut self) -> bool {
        let list = self.own_bus();
        if list.is_empty() {
            return false;
        }
        let mut p = Proc::new("pk_bus");
        let end = p.label();
        for (k, g) in list {
            let next = p.label();
            if let Some(k) = k {
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            // One of several people: what it takes is given back (14.72).
            let mark = p.mark_all();
            let v = p.temp();
            self.get_global(&mut p, g);
            p.store_local(v);
            self.set_local_with(&mut p, locals::SCRIPTPKG, |_, p| {
                p.fetch_local(v);
                p.push_i(bits::SCRIPT_UNIT);
                p.binary("div");
                p.push_i(bits::MAX_ORDINAL as i32);
                p.binary("band");
            });
            let done = p.label();
            p.branch_false(&done, |p| {
                p.fetch_local(v);
                p.push_i(bits::REQUESTS);
                p.binary("band");
            });
            let evaluate = p.label();
            p.branch_false(&evaluate, |p| {
                p.fetch_local(v);
                p.push_i(bits::RESET);
                p.binary("band");
            });
            self.set_local(&mut p, locals::PHASE, 0);
            self.set_local(&mut p, locals::STUCK, 0);
            p.place(&evaluate);
            self.given_again(&mut p);
            self.set_local(&mut p, locals::EVP, 1);
            self.set_global_with(&mut p, g, |_, p| {
                p.fetch_local(v);
                p.push_i(!bits::REQUESTS);
                p.binary("band");
            });
            p.place(&done);
            p.jump(&end);
            p.place(&next);
            self.free_alternative(&mut p, mark);
        }
        p.place(&end);
        self.count_in(Section::Packages, Outcome::Compiled, "");
        self.asm.add(p);
        true
    }

    /// In the runner, after a selection: the running instance's bus global
    /// gets the selected slot (the temporary `selected`).
    pub(crate) fn publish_package(&mut self, p: &mut Proc, selected: u32) {
        let list = self.own_bus();
        if list.is_empty() {
            return;
        }
        let end = p.label();
        for (k, g) in list {
            let next = p.label();
            if let Some(k) = k {
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            self.set_global_with(p, g, |gw, p| {
                gw.get_global(p, g);
                p.push_i(!bits::CURRENT_MASK);
                p.binary("band");
                p.fetch_local(selected);
                p.push_i(bits::CURRENT_UNIT);
                p.binary("mul");
                p.binary("bor");
            });
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
    }

    /// Pushes the selected slot ordinal another actor published (0 none).
    pub(crate) fn push_current(p: &mut Proc, g: u32) {
        p.push_i(g as i32);
        p.host(hw::GLOBAL_VAR);
        p.push_i(bits::CURRENT_UNIT);
        p.binary("div");
        p.push_i(bits::MAX_ORDINAL as i32);
        p.binary("band");
    }

    /// `GetIsCurrentPackage p` run on another actor (spec 4.8): the slot
    /// its runner published, or 0 for a package not in its run (it can
    /// never be current). `None` when the lowering cannot name the actor.
    pub(crate) fn current_package_elsewhere(&mut self, p: &mut Proc, call: &Call) -> Option<()> {
        let package = match call.args.first() {
            Some(Expr::Form(form)) => Some(form.clone()),
            _ => None,
        };
        let (g, base) = match self.bus_of(&call.on) {
            Bus::One(g, base) => (g, base),
            Bus::Idle => {
                p.push_i(0);
                self.count(Outcome::Folded, "");
                return Some(());
            }
            // The running actor, and a package not in its run: never
            // current.
            Bus::Own(_)
                if self
                    .actor
                    .as_ref()
                    .is_some_and(|b| self.run_ordinal(b, package.as_ref()).is_none()) =>
            {
                p.push_i(0);
                self.count(Outcome::Folded, "");
                return Some(());
            }
            _ => return None,
        };
        match self.run_ordinal(&base, package.as_ref()) {
            Some(n) => {
                Self::push_current(p, g);
                p.push_i(n);
                p.binary("eq");
                self.count(Outcome::Compiled, "");
            }
            None => {
                p.push_i(0);
                self.count(Outcome::Folded, "");
            }
        }
        Some(())
    }

    /// `GetCurrentAIPackage` (the type number of the running package,
    /// -1 when none): the running actor's `L_PKG`, or another actor's
    /// published slot.
    pub(crate) fn current_ai_package(&mut self, p: &mut Proc, call: &Call) {
        let (base, from_global) = match (&call.on, &self.actor) {
            (None | Some(RefExpr::SelfRef), Some(base)) => (base.clone(), None),
            _ => match self.bus_of(&call.on) {
                Bus::One(g, base) => (base, Some(g)),
                Bus::Idle => {
                    p.push_i(-1);
                    self.count(Outcome::Folded, "");
                    return;
                }
                Bus::Own(_) | Bus::ByObject(_) | Bus::Nowhere(_) => {
                    self.fallback(
                        "GetCurrentAIPackage of an actor the lowering cannot name; read as -1",
                    );
                    p.push_i(-1);
                    return;
                }
            },
        };
        let kinds: Vec<i32> = self
            .ctx
            .module
            .runs
            .get(&base)
            .map(|r| r.slots.iter().map(|s| kind_code(s.kind)).collect())
            .unwrap_or_default();
        let current = p.temp();
        match from_global {
            Some(g) => Self::push_current(p, g),
            None => {
                p.push_i(locals::PKG as i32);
                p.host(hw::LOCAL_VAR);
            }
        }
        p.store_local(current);
        let result = p.temp();
        p.push_i(-1);
        p.store_local(result);
        let end = p.label();
        for (i, code) in kinds.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(current);
                p.push_i(i as i32 + 1);
                p.binary("eq");
            });
            p.push_i(*code);
            p.store_local(result);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        p.fetch_local(result);
        self.count(Outcome::Compiled, "");
    }
}
