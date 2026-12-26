//! Where things are: `GetInCell`, `GetInWorldspace` and the spacing of
//! `GetDistance`, per map.
//!
//! **Cells.** A map stands for the source cells its own references stand in
//! ([`crate::lowered::LowerFacts::map_cells`]): an interior map one cell, a
//! district or a hub pocket several, a stub map none. `GetInCell C` holds on
//! a map when one of its cells is `C` or has an editor id that begins with
//! `C`'s (the source function's documented prefix rule: `GetInCell Vault`
//! holds in `Vault101Entrance`); `GetInWorldspace W` when one of its cells
//! is an exterior cell of `W`. `IsPlayerInRegion R` holds where the centre of
//! the player's exterior cell lies in one of `R`'s areas (by the cell's grid
//! place), never in an interior. A cell or worldspace that no map of the slice
//! matches gives a constant 0, counted as folded ("not in the slice"), not
//! as a fallback: nothing in the layer is ever there.
//!
//! **The subject.** The player, the running object and the action reference
//! are on the current map, so their answer is the current map's. A placed
//! reference is on the current map when it is placed there (a presence copy
//! counts), else on its home map (its first placement that is not a copy).
//!
//! **A copy.** A presence copy waits hidden on every map its actor may come
//! to. Where the actor is not at home in the cell, a copy that stands in it
//! puts the actor there only while it is shown, or while the actor travels
//! in the player's party (contracts 14.128). Asked of himself, in the program
//! of the copy, the same: hidden, he is not in the cell, unless his packages
//! lead him there ([`Gen::pick_procedure`], contracts 14.181).
//!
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
//!
//! **A fixed place.** A reference that is no object of the written map (a
//! marker, or a placement with no PID) has no slot, so `GetDistance` to it
//! measures from the other object's hex to the place's hex
//! ([`Gen::fixed_place`]): when the current map is the place's, the hex
//! distance times that map's units per hex; else far away, as for an object
//! of another map.
//!
//! **Another floor.** The engine's distance between objects on two
//! elevations is "far away" (SPEC-005, `tile_distance_objs`); the source's
//! is the way through the air. So on one map it is the hexes in plan, and a
//! storey ([`UNITS_PER_STOREY`]) for each floor between
//! ([`Gen::distance_between`], contracts 14.75). Someone hidden on another
//! floor, or carried (on no hex), is not there: far away.

use std::collections::{BTreeMap, BTreeSet};

use super::asm::Proc;
use super::generator::Gen;
use super::words::{self as hw};
use crate::ir::{Call, CmpOp, Cond, Expr, FormKey, Func, RefExpr, RunSlot};
use crate::lowered::{CellFact, Outcome};
use crate::packages::UNITS_PER_STOREY;

/// `GetDistance` to what is not on this map.
const FAR_AWAY: i32 = 1_000_000;
/// The hexes of one row of a map.
const ROW: i32 = 200;

/// `ranges` as disjoint blocks of columns and half rows: (first and last
/// column, first and last half row). The half row of a hex is
/// `2 * row - column % 2`: every other column stands half a hex higher, so a
/// straight edge between two source cells is one figure in half rows and a
/// zigzag of single hexes in rows.
fn blocks(ranges: &[[i32; 2]]) -> Vec<([i32; 2], [i32; 2])> {
    // Per column, its rows as runs.
    let mut columns: Vec<Vec<[i32; 2]>> = vec![Vec::new(); ROW as usize];
    let mut rows: Vec<(i32, i32, i32)> = Vec::new();
    for [a, b] in ranges {
        for row in a / ROW..=b / ROW {
            let first = (a - row * ROW).max(0);
            rows.push((row, first, (b - row * ROW).min(ROW - 1)));
        }
    }
    rows.sort_unstable();
    for (row, first, last) in rows {
        for column in first..=last {
            let runs = &mut columns[column as usize];
            match runs.last_mut() {
                Some(run) if run[1] + 1 >= row => run[1] = row,
                _ => runs.push([row, row]),
            }
        }
    }
    // A run's edge may lie at either of two half rows; columns side by side
    // are one block while both edges leave a common one.
    struct Open {
        columns: [i32; 2],
        first: [i32; 2],
        last: [i32; 2],
    }
    let both = |a: [i32; 2], b: [i32; 2]| [a[0].max(b[0]), a[1].min(b[1])];
    let mut found: Vec<Open> = Vec::new();
    for (column, runs) in (0i32..).zip(&columns) {
        for [r0, r1] in runs {
            let odd = column % 2;
            let first = [2 * r0 - odd - 1, 2 * r0 - odd];
            let last = [2 * r1 - odd, 2 * r1 - odd + 1];
            let joined = found.iter_mut().find_map(|o| {
                let (f, l) = (both(o.first, first), both(o.last, last));
                (o.columns[1] + 1 == column && f[0] <= f[1] && l[0] <= l[1]).then_some((o, f, l))
            });
            match joined {
                Some((o, f, l)) => (o.columns[1], o.first, o.last) = (column, f, l),
                None => found.push(Open {
                    columns: [column, column],
                    first,
                    last,
                }),
            }
        }
    }
    found
        .iter()
        .map(|o| (o.columns, [o.first[1], o.last[0]]))
        .collect()
}

/// Whether blocks make the shorter test for `ranges`.
fn by_blocks(ranges: &[[i32; 2]]) -> Option<Vec<([i32; 2], [i32; 2])>> {
    let blocks = blocks(ranges);
    (blocks.len() * 3 < ranges.len()).then_some(blocks)
}

#[cfg(test)]
mod block_tests {
    use super::{ROW, blocks};

    /// How many blocks hold `hex`.
    fn holding(found: &[([i32; 2], [i32; 2])], hex: i32) -> usize {
        let (row, column) = (hex / ROW, hex % ROW);
        let half = 2 * row - column % 2;
        found
            .iter()
            .filter(|(c, h)| (c[0]..=c[1]).contains(&column) && (h[0]..=h[1]).contains(&half))
            .count()
    }

    fn check(ranges: &[[i32; 2]]) -> usize {
        let found = blocks(ranges);
        for hex in 0..40_000 {
            let inside = ranges.iter().any(|[a, b]| (*a..=*b).contains(&hex));
            assert_eq!(holding(&found, hex), usize::from(inside), "{hex}");
        }
        found.len()
    }

    #[test]
    fn a_cell_with_zigzag_edges_is_one_block_and_no_hex_is_lost() {
        // Rows 10 to 67 of columns 0 to 58, and the odd columns of row 68;
        // then the cell below it, from the even columns of row 68 on.
        let mut upper: Vec<[i32; 2]> = (10..68).map(|r| [r * 200, r * 200 + 58]).collect();
        let mut lower: Vec<[i32; 2]> = Vec::new();
        for c in 0..=58 {
            let cell = if c % 2 == 1 { &mut upper } else { &mut lower };
            cell.push([68 * 200 + c, 68 * 200 + c]);
        }
        lower.extend((69..127).map(|r| [r * 200, r * 200 + 58]));
        assert_eq!(check(&upper), 1);
        assert_eq!(check(&lower), 1);
        // Side by side with another column span they stay two.
        let mut two = upper.clone();
        two.extend((30..40).map(|r| [r * 200 + 59, r * 200 + 80]));
        two.sort_unstable();
        assert_eq!(check(&two), 2);
    }

    #[test]
    fn any_ranges_keep_their_hexes() {
        check(&[[400, 850], [1003, 1003], [1100, 1110], [1203, 1203]]);
        check(&[[0, 39_999]]);
        check(&[[0, 0], [2, 2], [201, 201], [39_999, 39_999]]);
        // A scattered pattern, the same on every run.
        let mut seed = 7u32;
        let mut scattered = Vec::new();
        let mut at = 0;
        loop {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let first = at + 1 + (seed >> 16) as i32 % 300;
            let last = first + (seed >> 8) as i32 % 250;
            if last >= 40_000 {
                break;
            }
            scattered.push([first, last]);
            at = last;
        }
        check(&scattered);
    }
}

/// What a place test asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaceKind {
    Cell,
    Worldspace,
    Region,
}

impl PlaceKind {
    fn function(self) -> &'static str {
        match self {
            Self::Cell => "GetInCell",
            Self::Worldspace => "GetInWorldspace",
            Self::Region => "IsPlayerInRegion",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Cell => "cell",
            Self::Worldspace => "worldspace",
            Self::Region => "region",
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
        // A whole-world exterior may hold a region's cells without one of
        // its own references standing in them.
        let by_hex = facts
            .cell_hexes
            .get(stem)
            .filter(|_| kind == PlaceKind::Region);
        cells
            .iter()
            .chain(by_hex.into_iter().flat_map(|c| c.iter().map(|(c, _)| c)))
            .any(|cell| self.cell_matches(cell, kind, form))
    }

    /// Whether source cell `cell` is part of the place `form`.
    fn cell_matches(&self, cell: &FormKey, kind: PlaceKind, form: &FormKey) -> bool {
        let facts = self.ctx.facts;
        let fact = facts.cells.get(cell);
        match kind {
            PlaceKind::Cell => CellFact::in_cell(cell, fact, form, facts.cells.get(form)),
            PlaceKind::Worldspace => {
                fact.is_some_and(|f| !f.interior && f.worldspace.as_ref() == Some(form))
            }
            PlaceKind::Region => {
                let module = self.ctx.module;
                module.regions.get(form).is_some_and(|region| {
                    fact.is_some_and(|f| {
                        !f.interior && f.worldspace.as_ref() == Some(&region.worldspace)
                    }) && module
                        .cell_grids
                        .get(cell)
                        .is_some_and(|g| region.holds_cell(*g))
                })
            }
        }
    }

    /// The hexes of map `stem` that are in the cell `form` asks for, when
    /// the map knows its hexes' cells ([`crate::lowered::LowerFacts::
    /// cell_hexes`]) and some of its cells are in it and some not: the
    /// matching cells' hex ranges, sorted and merged. `None`: the map's
    /// answer is its cells' as a whole.
    fn cell_hex_ranges(
        &self,
        stem: &str,
        kind: PlaceKind,
        form: &FormKey,
    ) -> Option<Vec<[i32; 2]>> {
        if kind == PlaceKind::Worldspace {
            return None;
        }
        let cells = self.ctx.facts.cell_hexes.get(stem)?;
        let (matching, other): (Vec<_>, Vec<_>) = cells
            .iter()
            .partition(|(cell, _)| self.cell_matches(cell, kind, form));
        if matching.is_empty() || other.is_empty() {
            return None;
        }
        let mut ranges: Vec<[i32; 2]> = matching
            .iter()
            .flat_map(|(_, r)| r.iter().copied())
            .collect();
        ranges.sort_unstable();
        let mut merged: Vec<[i32; 2]> = Vec::new();
        for r in ranges {
            match merged.last_mut() {
                Some(last) if r[0] <= last[1] + 1 => last[1] = last[1].max(r[1]),
                _ => merged.push(r),
            }
        }
        Some(merged)
    }

    /// Pushes 1 when hex local `t` lies in one of `ranges`, else 0. A source
    /// cell is a span of columns and half rows ([`blocks`]); written hex
    /// range by hex range, a region over many maps makes a program the engine
    /// refuses at load (contracts 14.113). `place` holds the hex's column and
    /// half row, when a map asks for them.
    fn hex_among(p: &mut Proc, t: u32, place: Option<[u32; 2]>, ranges: &[[i32; 2]]) {
        let (Some([column, half]), Some(blocks)) = (place, by_blocks(ranges)) else {
            Self::among(p, t, ranges);
            return;
        };
        if blocks.is_empty() {
            p.push_i(0);
        }
        for (i, (columns, halves)) in blocks.iter().enumerate() {
            Self::among(p, column, &[*columns]);
            Self::among(p, half, &[*halves]);
            p.binary("band");
            if i > 0 {
                p.binary("add");
            }
        }
    }

    /// The column and half row ([`blocks`]) of hex local `t`, in two locals.
    /// Nowhere (hex -1) has column -1, which no block holds.
    fn column_and_half_row(p: &mut Proc, t: u32) -> [u32; 2] {
        let (column, half) = (p.temp(), p.temp());
        p.fetch_local(t);
        p.push_i(ROW);
        p.binary("mod");
        p.store_local(column);
        p.fetch_local(t);
        p.push_i(ROW);
        p.binary("div");
        p.push_i(2);
        p.binary("mul");
        p.fetch_local(column);
        p.push_i(2);
        p.binary("mod");
        p.binary("sub");
        p.store_local(half);
        [column, half]
    }

    /// Pushes 1 when local `t` lies in one of `ranges`, else 0: a sum of
    /// range tests (the ranges are disjoint, at most one holds).
    fn among(p: &mut Proc, t: u32, ranges: &[[i32; 2]]) {
        if ranges.is_empty() {
            p.push_i(0);
            return;
        }
        for (i, [a, b]) in ranges.iter().enumerate() {
            p.fetch_local(t);
            if a == b {
                p.push_i(*a);
                p.binary("eq");
            } else {
                p.push_i(*a);
                p.binary("ge");
                p.fetch_local(t);
                p.push_i(*b);
                p.binary("le");
                p.binary("band");
            }
            if i > 0 {
                p.binary("add");
            }
        }
    }

    /// The maps a program can run on: its own maps when it is bound to
    /// some, else every map of the slice.
    pub(super) fn candidate_maps(&self) -> BTreeSet<String> {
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
        // Maps of several exterior cells, some in the place and some not:
        // their answer is the subject's hex's cell.
        let partial: BTreeMap<String, Vec<[i32; 2]>> = self
            .candidate_maps()
            .iter()
            .filter_map(|m| self.cell_hex_ranges(m, kind, &form).map(|r| (m.clone(), r)))
            .collect();
        if self.asks_of_a_copy(&call.on)
            && self
                .candidate_maps()
                .iter()
                .any(|m| holds.get(m).copied().unwrap_or(false) || partial.contains_key(m))
        {
            // His hidden copy in the place is not him (module notes, "A
            // copy"): not there, unless his packages lead him here
            // ([`Gen::pick_procedure`]).
            let t = p.temp();
            self.object_there(p, &RefExpr::SelfRef);
            p.store_local(t);
            if let Some(arrived) = self.arrived {
                p.fetch_local(t);
                p.fetch_local(arrived);
                p.binary("bor");
                p.store_local(t);
            }
            self.nonzero_or(p, t, |g, p| {
                g.subject_in_place(p, call, kind, &holds, &partial)
            });
            return;
        }
        self.subject_in_place(p, call, kind, &holds, &partial);
    }

    /// Whether a package leads its actor into a larger place that map `stem`
    /// is part of: its condition wants the actor outside that place, and it
    /// has a goal there. Whoever walks in is in the place at its first room,
    /// and the package is over (contracts 14.181).
    pub(crate) fn leads_into(&self, slot: &RunSlot, stem: &str) -> bool {
        self.left_out_of(&slot.condition)
            .iter()
            .any(|(kind, form)| {
                let within = |m: &str| self.map_matches(m, *kind, form);
                within(stem) && slot.places.iter().any(|p| within(&p.map))
            })
    }

    /// The places a condition wants its own actor to be outside of.
    fn left_out_of(&self, condition: &Cond) -> Vec<(PlaceKind, FormKey)> {
        match condition {
            Cond::All(items) => items.iter().flat_map(|c| self.left_out_of(c)).collect(),
            Cond::Cmp { lhs, op, rhs } => {
                let Expr::Call(call) = lhs else {
                    return Vec::new();
                };
                let value = match rhs {
                    Expr::Int(v) => *v as f32,
                    Expr::Float(v) => *v,
                    _ => return Vec::new(),
                };
                let outside = matches!(op, CmpOp::Eq) && value == 0.0
                    || matches!(op, CmpOp::Ne) && value == 1.0;
                match (self.place_asked_of_a_copy(call), outside) {
                    (Some(place), true) => vec![place],
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// Whether a condition asks for a place its own actor, who has presence
    /// copies, is in or not.
    pub(crate) fn asks_where_he_is(&self, condition: &Cond) -> bool {
        match condition {
            Cond::Not(inner) => self.asks_where_he_is(inner),
            Cond::All(items) | Cond::Any(items) => items.iter().any(|c| self.asks_where_he_is(c)),
            Cond::Cmp { lhs, rhs, .. } => [lhs, rhs].into_iter().any(
                |side| matches!(side, Expr::Call(call) if self.place_asked_of_a_copy(call).is_some()),
            ),
            _ => false,
        }
    }

    /// The place a call asks for of the running actor, who has presence
    /// copies.
    fn place_asked_of_a_copy(&self, call: &Call) -> Option<(PlaceKind, FormKey)> {
        let kind = match &call.func {
            Func::Known(id) if id.name() == "GetInCell" => PlaceKind::Cell,
            Func::Known(id) if id.name() == "GetInWorldspace" => PlaceKind::Worldspace,
            _ => return None,
        };
        match call.args.first() {
            Some(Expr::Form(form)) if self.asks_of_a_copy(&call.on) => Some((kind, form.clone())),
            _ => None,
        }
    }

    /// Whether a call without a name, or of the running object, is asked in
    /// the program of somebody with presence copies.
    fn asks_of_a_copy(&self, on: &Option<RefExpr>) -> bool {
        self.scope.has_self && matches!(on, None | Some(RefExpr::SelfRef)) && self.copied()
    }

    /// [`Gen::in_place`] by the maps the place `holds` on; `partial` are the
    /// maps of several cells, with the hexes of those in the place.
    fn subject_in_place(
        &mut self,
        p: &mut Proc,
        call: &Call,
        kind: PlaceKind,
        holds: &BTreeMap<String, bool>,
        partial: &BTreeMap<String, Vec<[i32; 2]>>,
    ) {
        let name = kind.function();
        let number = |stem: &str| self.ctx.numbers.maps.get(stem).copied();
        match &call.on {
            None | Some(RefExpr::SelfRef | RefExpr::Player | RefExpr::Action)
                if !partial.is_empty() =>
            {
                let subject = match &call.on {
                    Some(r) => r.clone(),
                    None if self.scope.has_self => RefExpr::SelfRef,
                    None => RefExpr::Player,
                };
                let hex = p.temp();
                self.object(p, &subject);
                p.host(hw::TILE_NUM);
                p.store_local(hex);
                let place = partial
                    .values()
                    .any(|r| by_blocks(r).is_some())
                    .then(|| Self::column_and_half_row(p, hex));
                let yes: BTreeSet<u32> = holds
                    .iter()
                    .filter(|(m, v)| **v && !partial.contains_key(*m))
                    .filter_map(|(m, _)| number(m))
                    .collect();
                self.current_map_among(p, &yes);
                for (m, ranges) in partial {
                    let Some(n) = number(m) else {
                        continue;
                    };
                    p.host(hw::CUR_MAP_INDEX);
                    p.push_i(n as i32);
                    p.binary("eq");
                    Self::hex_among(p, hex, place, ranges);
                    p.binary("band");
                    p.binary("add");
                }
                self.count(
                    Outcome::Compiled,
                    &format!("{name}, the subject's hex on a map of several cells"),
                );
            }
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
                let placed: Vec<(String, bool, u32)> = self
                    .ctx
                    .facts
                    .placement
                    .of_reference(reference)
                    .filter(|o| !o.marker)
                    .map(|o| (o.map.clone(), o.presence, o.hex))
                    .collect();
                let Some(home) = placed
                    .iter()
                    .find(|(_, copy, _)| !copy)
                    .or_else(|| placed.first())
                    .map(|(m, _, _)| m.clone())
                else {
                    self.count(
                        Outcome::Folded,
                        &format!("{name} on a reference not in the slice: 0"),
                    );
                    p.push_i(0);
                    return;
                };
                let on: BTreeSet<&str> = placed.iter().map(|(m, _, _)| m.as_str()).collect();
                // On a map of several cells, the cell of the hex it is
                // placed on.
                let holds_on = |m: &str| match partial.get(m) {
                    Some(ranges) => placed.iter().any(|(pm, _, hex)| {
                        pm == m
                            && ranges
                                .iter()
                                .any(|[a, b]| (*a..=*b).contains(&(*hex as i32)))
                    }),
                    None => holds.get(m).copied().unwrap_or(false),
                };
                let at_home = holds_on(&home);
                let value_on = |m: &str| {
                    if on.contains(m) { holds_on(m) } else { at_home }
                };
                let candidates = self.candidate_maps();
                // Where only a copy of it would make it so: the copy has to
                // be the one it stands as (module notes, "A copy").
                let judged: BTreeSet<u32> = candidates
                    .iter()
                    .filter(|m| **m != home && !at_home && on.contains(m.as_str()) && holds_on(m))
                    .filter_map(|m| number(m))
                    .collect();
                if !judged.is_empty() {
                    let t = p.temp();
                    let away = p.label();
                    let end = p.label();
                    p.branch_false(&away, |p| self.current_map_among(p, &judged));
                    // In the party he is where the player is, and his copy
                    // stays hidden.
                    let here = p.label();
                    if let Some(pid) = self.unique_actor_pid(reference) {
                        let alone = p.label();
                        p.branch_false(&alone, |p| {
                            p.push_i(pid as i32);
                            p.host(super::runtime::words::PARTY_MEMBER_OBJ);
                        });
                        p.jump(&here);
                        p.place(&alone);
                    }
                    self.object(p, &RefExpr::Placed(reference.clone()));
                    p.store_local(t);
                    p.branch_false(&away, |p| p.fetch_local(t));
                    Self::unless_hidden(p, t, &away);
                    p.place(&here);
                    p.push_i(1);
                    p.jump(&end);
                    p.place(&away);
                    p.push_i(0);
                    p.place(&end);
                    self.count(
                        Outcome::Compiled,
                        &format!("{name}, by whether its copy on the map is the one shown"),
                    );
                    return;
                }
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

    /// A reference that is no object of the written map (a marker, or a
    /// placement with no PID; the slice's own placement, not a presence
    /// copy) at one place: its (map stem, map number, hex, elevation). An
    /// object, a reference on no map or at two places gives none.
    pub(crate) fn fixed_place(&self, r: &RefExpr) -> Option<(String, u32, u32, u8)> {
        let form = match r {
            RefExpr::Placed(form) => form.clone(),
            RefExpr::Linked(inner) => match &**inner {
                RefExpr::Placed(form) => self.linked_target(form)?,
                _ => return None,
            },
            _ => return None,
        };
        // One that scripts move has no fixed place.
        if self
            .moved_place(&Some(RefExpr::Placed(form.clone())))
            .is_some()
        {
            return None;
        }
        let placed: Vec<_> = self
            .ctx
            .facts
            .placement
            .of_reference(&form)
            .filter(|o| !o.presence && o.trigger.is_none())
            .collect();
        match placed.as_slice() {
            [only] if only.marker || only.pid.is_none() => {
                Some((only.map.clone(), only.map_number, only.hex, only.elevation))
            }
            _ => None,
        }
    }

    /// `GetDistance` between the objects in locals `a` and `b` (module
    /// notes): on one floor the engine's hexes times the units per hex of the
    /// map it runs on; on two, the hexes in plan and a storey for each floor
    /// between; else [`FAR_AWAY`].
    pub(crate) fn distance_between(&mut self, p: &mut Proc, a: u32, b: u32) {
        let far = p.label();
        let end = p.label();
        let apart = p.label();
        let floor = |of: u32| {
            move |p: &mut Proc| {
                p.fetch_local(of);
                p.host(hw::ELEVATION);
            }
        };
        p.branch_false(&far, |p| p.fetch_local(a));
        p.branch_false(&far, |p| p.fetch_local(b));
        p.branch_false(&apart, |p| {
            floor(a)(p);
            floor(b)(p);
            p.binary("eq");
        });
        p.fetch_local(a);
        p.fetch_local(b);
        p.host(hw::TILE_DISTANCE_OBJS);
        self.push_units(p);
        p.binary("mul");
        p.jump(&end);
        p.place(&apart);
        Self::unless_there(p, a, &far);
        Self::unless_there(p, b, &far);
        for of in [a, b] {
            p.fetch_local(of);
            p.host(hw::TILE_NUM);
        }
        p.host(hw::TILE_DISTANCE);
        self.push_units(p);
        p.binary("mul");
        Self::add_storeys(p, floor(a), floor(b));
        p.jump(&end);
        p.place(&far);
        p.push_i(FAR_AWAY);
        p.place(&end);
    }

    /// Jumps to `label` when the object in local `obj` is on no hex (carried
    /// by someone) or hidden.
    pub(super) fn unless_there(p: &mut Proc, obj: u32, label: &str) {
        p.branch_false(label, |p| {
            p.fetch_local(obj);
            p.host(hw::TILE_NUM);
            p.push_i(0);
            p.binary("ge");
        });
        Self::unless_hidden(p, obj, label);
    }

    /// Adds [`UNITS_PER_STOREY`] to the number on the stack for each floor
    /// between the elevations `a` and `b` push.
    fn add_storeys(p: &mut Proc, a: impl Fn(&mut Proc), b: impl Fn(&mut Proc)) {
        let pair = |p: &mut Proc, mnemonic: &str| {
            a(p);
            b(p);
            p.binary(mnemonic);
        };
        // The difference times its sign.
        pair(p, "sub");
        pair(p, "gt");
        pair(p, "lt");
        p.binary("sub");
        p.binary("mul");
        p.push_i(UNITS_PER_STOREY);
        p.binary("mul");
        p.binary("add");
    }

    /// `GetDistance` between the object in local `obj` and a fixed place
    /// (module notes): the hex distance times the place's map's units per
    /// hex, and a storey for each floor between, when the object is on that
    /// map; else [`FAR_AWAY`].
    pub(crate) fn distance_to_place(
        &mut self,
        p: &mut Proc,
        obj: u32,
        place: &(String, u32, u32, u8),
    ) {
        let (stem, number, hex, elevation) = place;
        let units = self
            .ctx
            .units_by_map
            .get(stem)
            .copied()
            .unwrap_or(self.ctx.units_per_hex);
        let far = p.label();
        p.branch_false(&far, |p| p.fetch_local(obj));
        p.branch_false(&far, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(*number as i32);
            p.binary("eq");
        });
        let (hex, elevation) = (*hex as i32, i32::from(*elevation));
        Self::distance_here(
            p,
            obj,
            |p| p.push_i(hex),
            |p| p.push_i(elevation),
            |p| p.push_i(units),
            &far,
        );
        self.count(Outcome::Compiled, "GetDistance to a fixed place (a marker)");
    }

    /// The distance between the object in local `obj` and the hex and
    /// elevation pushed, both on the current map; [`FAR_AWAY`] at `far`,
    /// which it places, and for an object on no hex or hidden on another floor.
    fn distance_here(
        p: &mut Proc,
        obj: u32,
        hex: impl Fn(&mut Proc),
        elevation: impl Fn(&mut Proc),
        units: impl FnOnce(&mut Proc),
        far: &str,
    ) {
        let end = p.label();
        let floor = |p: &mut Proc| {
            p.fetch_local(obj);
            p.host(hw::ELEVATION);
        };
        let same = p.label();
        p.branch_false(&same, |p| {
            floor(p);
            elevation(p);
            p.binary("ne");
        });
        Self::unless_there(p, obj, far);
        p.place(&same);
        p.fetch_local(obj);
        p.host(hw::TILE_NUM);
        hex(p);
        p.host(hw::TILE_DISTANCE);
        units(p);
        p.binary("mul");
        Self::add_storeys(p, floor, elevation);
        p.jump(&end);
        p.place(far);
        p.push_i(FAR_AWAY);
        p.place(&end);
    }

    /// `GetDistance` between the object in local `obj` and what `held` is at
    /// run time, when that can be a marker (contracts 14.169): `place` is the
    /// procedure that says where it is. What is no marker of this map is
    /// measured as an object.
    pub(crate) fn distance_to_held(&mut self, p: &mut Proc, obj: u32, held: &RefExpr, place: &str) {
        let at = p.temp();
        p.call(place);
        p.store_local(at);
        let (object, far, end) = (p.label(), p.label(), p.label());
        p.branch_false(&object, |p| {
            p.fetch_local(at);
            p.push_i(0);
            p.binary("ge");
        });
        p.branch_false(&far, |p| p.fetch_local(obj));
        let part = |mnemonic: &'static str| {
            move |p: &mut Proc| {
                p.fetch_local(at);
                p.push_i(4);
                p.binary(mnemonic);
            }
        };
        Self::distance_here(
            p,
            obj,
            part("div"),
            part("mod"),
            |p| self.push_units(p),
            &far,
        );
        p.jump(&end);
        p.place(&object);
        let other = p.temp();
        self.object_there(p, held);
        p.store_local(other);
        self.distance_between(p, obj, other);
        p.place(&end);
        self.count(
            Outcome::Compiled,
            "GetDistance to a marker a variable holds",
        );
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
