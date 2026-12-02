//! Where things are: `GetInCell`, `GetInWorldspace` and the spacing of
//! `GetDistance`, per map.
//!
//! **Cells.** A map stands for the source cells its own references stand in
//! ([`crate::lowered::LowerFacts::map_cells`]): an interior map one cell, a
//! district or a hub pocket several, a stub map none. `GetInCell C` holds on
//! a map when one of its cells is `C` or has an editor id that begins with
//! `C`'s (the source function's documented prefix rule: `GetInCell Vault`
//! holds in `Vault101Entrance`); `GetInWorldspace W` when one of its cells
//! is an exterior cell of `W`. A cell or worldspace that no map of the slice
//! matches gives a constant 0, counted as folded ("not in the slice"), not
//! as a fallback: nothing in the layer is ever there.
//!
//! **The subject.** The player, the running object and the action reference
//! are on the current map, so their answer is the current map's. A placed
//! reference is on the current map when it is placed there (a presence copy
//! counts), else on its home map (its first placement that is not a copy).
//! A reference held in a variable is on the current map when it resolves to
//! an object (the engine holds objects of the loaded map only), else nowhere.
//!
//! **Static or at run time.** A program bound to maps (a map script, an
//! object or critter program, by the maps of the objects that run it) can
//! only run on those maps: when the answer is the same on each, it is a
//! constant (folded, "static per map"). Otherwise, and for the dispatcher
//! and other programs bound to no map, it is a comparison of
//! `cur_map_index` with the numbers of the maps where it holds.
//!
//! **Spacing.** `GetDistance` returns hex distance times the source units
//! per hex of the map it is measured on ([`Ctx::units_by_map`]): a constant
//! when every map the program runs on has the same spacing, else the
//! current map's, looked up from `cur_map_index`.

use std::collections::{BTreeMap, BTreeSet};

use super::asm::Proc;
use super::generator::Gen;
use super::words::{self as hw};
use crate::ir::{Call, Expr, FormKey, RefExpr};
use crate::lowered::{CellFact, Outcome};

/// What a place test asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaceKind {
    Cell,
    Worldspace,
}

impl PlaceKind {
    fn function(self) -> &'static str {
        match self {
            Self::Cell => "GetInCell",
            Self::Worldspace => "GetInWorldspace",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Cell => "cell",
            Self::Worldspace => "worldspace",
        }
    }
}

impl Gen<'_, '_> {
    /// Whether map `stem` holds the place `form` asks for.
    fn map_matches(&self, stem: &str, kind: PlaceKind, form: &FormKey) -> bool {
        let facts = self.ctx.facts;
        let Some(cells) = facts.map_cells.get(stem) else {
            return false;
        };
        cells.iter().any(|cell| {
            let fact = facts.cells.get(cell);
            match kind {
                PlaceKind::Cell => CellFact::in_cell(cell, fact, form, facts.cells.get(form)),
                PlaceKind::Worldspace => {
                    fact.is_some_and(|f| !f.interior && f.worldspace.as_ref() == Some(form))
                }
            }
        })
    }

    /// The maps a program can run on: its own maps when it is bound to
    /// some, else every map of the slice.
    fn candidate_maps(&self) -> BTreeSet<String> {
        let own = self.program_maps();
        if own.is_empty() {
            self.ctx.numbers.maps.keys().cloned().collect()
        } else {
            own
        }
    }

    /// Pushes 1 when `cur_map_index` is one of `numbers`, else 0: a sum
    /// of comparisons (at most one holds), no branch.
    pub(crate) fn current_map_among(&mut self, p: &mut Proc, numbers: &BTreeSet<u32>) {
        if numbers.is_empty() {
            p.push_i(0);
            return;
        }
        let t = p.temp();
        p.host(hw::CUR_MAP_INDEX);
        p.store_local(t);
        for (i, n) in numbers.iter().enumerate() {
            p.fetch_local(t);
            p.push_i(*n as i32);
            p.binary("eq");
            if i > 0 {
                p.binary("add");
            }
        }
    }

    /// `GetInCell` and `GetInWorldspace` (module notes).
    pub(crate) fn in_place(&mut self, p: &mut Proc, call: &Call, kind: PlaceKind) {
        let name = kind.function();
        if self.ctx.facts.map_cells.is_empty() {
            self.fallback(&format!(
                "{name}: the maps' source cells are not known; read as 0"
            ));
            p.push_i(0);
            return;
        }
        let Some(form) = (match call.args.first() {
            Some(Expr::Form(form)) => Some(form.clone()),
            _ => None,
        }) else {
            self.fallback(&format!("{name} with no {} named; read as 0", kind.noun()));
            p.push_i(0);
            return;
        };
        let holds: BTreeMap<String, bool> = self
            .ctx
            .numbers
            .maps
            .keys()
            .map(|stem| (stem.clone(), self.map_matches(stem, kind, &form)))
            .collect();
        if !holds.values().any(|v| *v) {
            self.count(
                Outcome::Folded,
                &format!("{name} of a {} not in the slice: 0", kind.noun()),
            );
            p.push_i(0);
            return;
        }
        let number = |stem: &str| self.ctx.numbers.maps.get(stem).copied();
        match &call.on {
            None | Some(RefExpr::SelfRef | RefExpr::Player | RefExpr::Action) => {
                let candidates = self.candidate_maps();
                let values: BTreeSet<bool> = candidates
                    .iter()
                    .map(|m| holds.get(m).copied().unwrap_or(false))
                    .collect();
                if values.len() == 1 {
                    let v = values.into_iter().next().unwrap_or(false);
                    p.push_i(i32::from(v));
                    self.count(Outcome::Folded, &format!("{name}, static per map"));
                    return;
                }
                let yes: BTreeSet<u32> = holds
                    .iter()
                    .filter(|(_, v)| **v)
                    .filter_map(|(m, _)| number(m))
                    .collect();
                self.current_map_among(p, &yes);
                self.count(
                    Outcome::Compiled,
                    &format!("{name}, compared with the current map at run time"),
                );
            }
            Some(RefExpr::Placed(reference)) => {
                let placed: Vec<(String, bool)> = self
                    .ctx
                    .facts
                    .placement
                    .of_reference(reference)
                    .filter(|o| !o.marker)
                    .map(|o| (o.map.clone(), o.presence))
                    .collect();
                let Some(home) = placed
                    .iter()
                    .find(|(_, copy)| !copy)
                    .or_else(|| placed.first())
                    .map(|(m, _)| m.clone())
                else {
                    self.count(
                        Outcome::Folded,
                        &format!("{name} on a reference not in the slice: 0"),
                    );
                    p.push_i(0);
                    return;
                };
                let on: BTreeSet<&str> = placed.iter().map(|(m, _)| m.as_str()).collect();
                let at_home = holds.get(&home).copied().unwrap_or(false);
                let value_on = |m: &str| {
                    if on.contains(m) {
                        holds.get(m).copied().unwrap_or(false)
                    } else {
                        at_home
                    }
                };
                let candidates = self.candidate_maps();
                let values: BTreeSet<bool> = candidates.iter().map(|m| value_on(m)).collect();
                if values.len() <= 1 {
                    let v = values.into_iter().next().unwrap_or(at_home);
                    p.push_i(i32::from(v));
                    self.count(Outcome::Folded, &format!("{name}, static per map"));
                    return;
                }
                let yes: BTreeSet<u32> = holds
                    .keys()
                    .filter(|m| value_on(m))
                    .filter_map(|m| number(m))
                    .collect();
                self.current_map_among(p, &yes);
                self.count(
                    Outcome::Compiled,
                    &format!("{name}, compared with the current map at run time"),
                );
            }
            Some(other) => {
                let other = other.clone();
                let yes: BTreeSet<u32> = holds
                    .iter()
                    .filter(|(_, v)| **v)
                    .filter_map(|(m, _)| number(m))
                    .collect();
                let t = p.temp();
                self.object(p, &other);
                p.store_local(t);
                self.nonzero_or(p, t, |g, p| g.current_map_among(p, &yes));
                self.count(
                    Outcome::Compiled,
                    &format!("{name}, compared with the current map at run time"),
                );
            }
        }
    }

    /// Pushes the source units per hex of the map the program runs on:
    /// a constant when its maps agree, else the current map's. Counts the
    /// call (`GetDistance`) as compiled, with which of the two it is.
    pub(crate) fn push_units(&mut self, p: &mut Proc) {
        let default = self.ctx.units_per_hex;
        let units_of = |stem: &str| self.ctx.units_by_map.get(stem).copied().unwrap_or(default);
        let candidates = self.candidate_maps();
        let values: BTreeSet<i32> = candidates.iter().map(|m| units_of(m)).collect();
        if values.len() <= 1 {
            p.push_i(values.into_iter().next().unwrap_or(default));
            self.count(Outcome::Compiled, "GetDistance at its map's spacing");
            return;
        }
        self.count(
            Outcome::Compiled,
            "GetDistance at the current map's spacing, looked up at run time",
        );
        // default + Σ (cur == m) × (units(m) − default), over the maps
        // whose spacing differs: at most one comparison holds.
        let t = p.temp();
        p.host(hw::CUR_MAP_INDEX);
        p.store_local(t);
        p.push_i(default);
        for stem in &candidates {
            let units = units_of(stem);
            let Some(number) = self.ctx.numbers.maps.get(stem).copied() else {
                continue;
            };
            if units == default {
                continue;
            }
            p.fetch_local(t);
            p.push_i(number as i32);
            p.binary("eq");
            p.push_i(units - default);
            p.binary("mul");
            p.binary("add");
        }
    }
}
