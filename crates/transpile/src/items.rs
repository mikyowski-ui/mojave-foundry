//! What the module's code names as items and as cells, for the stages
//! around the lowering.
//!
//! [`item_forms`] is the inclusion rule of the item index (contracts
//! 11.2, 9.6): every base form the module's scripts, dialogue results and
//! conditions, quest stages, package conditions and terminal items hand
//! to an item function ([`ITEM_FUNCTIONS`]), and every key a lock of the
//! slice names. The map stage's items catalogue makes a prototype for each
//! one that is an item record, so that the lowered call finds a PID.
//! [`named_items`] builds the module from a MIR and a slice to get them.
//!
//! A leveled item list (`LVLI`) an item call names stands for the items of
//! its representative level-1 resolution ([`resolve_leveled`],
//! [`crate::ir::Module::leveled`]).
//!
//! [`cells_named`] is every cell a `GetInCell` names, and every worldspace
//! a `GetInWorldspace` names (the lowering looks their editor ids up).

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::{Call, Expr, FormKey, Func, Module, SimConfig, SimSlice};
use crate::numbering::Walk;
use crate::source::SourceLeveled;

/// The functions whose first argument is an item base: what `AddItem` /
/// `AddItemHealthPercent` gives, `RemoveItem` takes, `GetItemCount` counts,
/// `GetEquipped` and the equip words test or use, `Drop` drops.
pub const ITEM_FUNCTIONS: &[&str] = &[
    "AddItem",
    "AddItemHealthPercent",
    "RemoveItem",
    "GetItemCount",
    "GetEquipped",
    "EquipItem",
    "UnequipItem",
    "Drop",
];

fn form_at(call: &Call, index: usize) -> Option<&FormKey> {
    match call.args.get(index) {
        Some(Expr::Form(form)) => Some(form),
        _ => None,
    }
}

fn named_by<'a>(call: &'a Call, names: &[&str]) -> Option<&'a FormKey> {
    let Func::Known(id) = &call.func else {
        return None;
    };
    if !names.iter().any(|n| n.eq_ignore_ascii_case(id.name())) {
        return None;
    }
    form_at(call, 0)
}

/// Every form the module's item calls ([`ITEM_FUNCTIONS`], plus the second
/// argument of `AddItemToLeveledList`) name: item bases and leveled lists
/// alike, sorted.
pub fn item_call_forms(module: &Module) -> BTreeSet<FormKey> {
    Walk::module(module)
        .calls
        .iter()
        .filter_map(|call| {
            if let Some(form) = named_by(call, ITEM_FUNCTIONS) {
                return Some(form.clone());
            }
            if let Func::Known(id) = &call.func
                && id.name().eq_ignore_ascii_case("AddItemToLeveledList")
            {
                return form_at(call, 1).cloned();
            }
            None
        })
        .collect()
}

/// Every item base the module's code names ([`ITEM_FUNCTIONS`]), a leveled
/// list standing for the items of its resolution ([`Module::leveled`]),
/// and every key its locks name, sorted.
pub fn item_forms(module: &Module) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    for form in item_call_forms(module) {
        match module.leveled.get(&form) {
            Some(items) => out.extend(items.iter().map(|(item, _)| item.clone())),
            None => {
                out.insert(form);
            }
        }
    }
    out.extend(module.locks.values().filter_map(|l| l.key.clone()));
    out
}

/// The player level a leveled list is resolved at.
pub const LEVELED_LEVEL: i16 = 1;

/// How deep nested leveled lists are followed.
pub const LEVELED_DEPTH: usize = 8;

/// A leveled item list resolved to concrete items, deterministically (the
/// source draws at run time; a script's `AddItem` of a list needs fixed
/// prototypes): the representative level-1 draw.
///
/// - A list with chance-none 100 gives nothing; any lower chance gives.
/// - A "use all" list gives every entry.
/// - Otherwise the entries at or below level 1 are eligible, else those of
///   the lowest level present, and the **first eligible entry in list
///   order** is given.
/// - An entry gives its count (at least 1), multiplied down nested lists;
///   a nested list is followed to [`LEVELED_DEPTH`] levels, and a list
///   already being resolved (a cycle) gives nothing.
/// - Equal items are merged, in first-seen order.
///
/// `None` when `form` is not a leveled list.
pub fn resolve_leveled(
    lists: &BTreeMap<FormKey, SourceLeveled>,
    form: &FormKey,
) -> Option<Vec<(FormKey, i32)>> {
    fn walk(
        lists: &BTreeMap<FormKey, SourceLeveled>,
        form: &FormKey,
        count: i32,
        stack: &mut Vec<FormKey>,
        out: &mut Vec<(FormKey, i32)>,
    ) {
        let Some(list) = lists.get(form) else {
            match out.iter_mut().find(|(k, _)| k == form) {
                Some(slot) => slot.1 = slot.1.saturating_add(count),
                None => out.push((form.clone(), count)),
            }
            return;
        };
        if stack.len() >= LEVELED_DEPTH || stack.contains(form) || list.chance_none >= 100 {
            return;
        }
        let given: Vec<&(i16, FormKey, i16)> = if list.uses_all() {
            list.entries.iter().collect()
        } else {
            let mut eligible: Vec<&(i16, FormKey, i16)> = list
                .entries
                .iter()
                .filter(|(level, _, _)| *level <= LEVELED_LEVEL)
                .collect();
            if eligible.is_empty() {
                let low = list.entries.iter().map(|(level, _, _)| *level).min();
                eligible = list
                    .entries
                    .iter()
                    .filter(|(level, _, _)| Some(*level) == low)
                    .collect();
            }
            eligible.into_iter().take(1).collect()
        };
        stack.push(form.clone());
        for (_, entry, n) in given {
            let n = i32::from((*n).max(1)).saturating_mul(count);
            walk(lists, entry, n, stack, out);
        }
        stack.pop();
    }
    lists.get(form)?;
    let mut out = Vec::new();
    walk(lists, form, 1, &mut Vec::new(), &mut out);
    Some(out)
}

/// The resolution of every leveled list the module's item calls name.
pub fn leveled_of(
    module: &Module,
    lists: &BTreeMap<FormKey, SourceLeveled>,
) -> BTreeMap<FormKey, Vec<(FormKey, i32)>> {
    item_call_forms(module)
        .into_iter()
        .filter_map(|form| {
            let items = resolve_leveled(lists, &form)?;
            Some((form, items))
        })
        .collect()
}

/// Every cell a `GetInCell` and every worldspace a `GetInWorldspace` of
/// the module names, sorted.
pub fn cells_named(module: &Module) -> BTreeSet<FormKey> {
    Walk::module(module)
        .calls
        .iter()
        .filter_map(|call| named_by(call, &["GetInCell", "GetInWorldspace"]))
        .cloned()
        .collect()
}

/// Builds the module of `slice` from `mir` ([`crate::build()`]) and
/// returns its [`item_forms`].
///
/// # Errors
///
/// As [`crate::build()`].
pub fn named_items(
    mir: &mir::Mir,
    slice: &SimSlice,
    config: &SimConfig,
) -> Result<BTreeSet<FormKey>, crate::TranspileError> {
    let module = crate::build(mir, slice, config)?;
    Ok(item_forms(&module))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(id: u32) -> FormKey {
        FormKey::new("lists.esm", id)
    }

    fn list(chance_none: u8, flags: u8, entries: &[(i16, u32, i16)]) -> SourceLeveled {
        SourceLeveled {
            chance_none,
            flags,
            entries: entries.iter().map(|&(l, f, n)| (l, k(f), n)).collect(),
        }
    }

    #[test]
    fn leveled_lists_resolve_at_level_one_first_entry_first() {
        let mut lists = BTreeMap::new();
        // Level 1 entries: the first one in list order wins.
        lists.insert(
            k(1),
            list(0, 0, &[(5, 0x10, 1), (1, 0x11, 2), (1, 0x12, 1)]),
        );
        // No entry at level 1: the lowest level present.
        lists.insert(
            k(2),
            list(0, 0, &[(10, 0x13, 1), (4, 0x14, 3), (4, 0x15, 1)]),
        );
        // Use all, with a nested list and a count.
        lists.insert(k(3), list(0, 0x04, &[(20, 0x16, 1), (1, 1, 2)]));
        // Chance-none 100 gives nothing; 50 gives.
        lists.insert(k(4), list(100, 0, &[(1, 0x17, 1)]));
        lists.insert(k(5), list(50, 0, &[(1, 0x18, 0)]));
        // A cycle.
        lists.insert(k(6), list(0, 0x04, &[(1, 7, 1), (1, 0x19, 1)]));
        lists.insert(k(7), list(0, 0, &[(1, 6, 1)]));
        assert_eq!(resolve_leveled(&lists, &k(1)), Some(vec![(k(0x11), 2)]));
        assert_eq!(resolve_leveled(&lists, &k(2)), Some(vec![(k(0x14), 3)]));
        assert_eq!(
            resolve_leveled(&lists, &k(3)),
            Some(vec![(k(0x16), 1), (k(0x11), 4)])
        );
        assert_eq!(resolve_leveled(&lists, &k(4)), Some(vec![]));
        assert_eq!(resolve_leveled(&lists, &k(5)), Some(vec![(k(0x18), 1)]));
        assert_eq!(resolve_leveled(&lists, &k(6)), Some(vec![(k(0x19), 1)]));
        assert_eq!(
            resolve_leveled(&lists, &k(0x10)),
            None,
            "an item is no list"
        );
        // Depth bound: a chain deeper than the bound gives nothing.
        let mut deep = BTreeMap::new();
        for i in 0..20u32 {
            deep.insert(k(100 + i), list(0, 0, &[(1, 101 + i, 1)]));
        }
        assert_eq!(resolve_leveled(&deep, &k(100)), Some(vec![]));
    }
}
