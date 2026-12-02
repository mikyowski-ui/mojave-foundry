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
//! [`cells_named`] is every cell a `GetInCell` names, and every worldspace
//! a `GetInWorldspace` names (the lowering looks their editor ids up).

use std::collections::BTreeSet;

use crate::ir::{Call, Expr, FormKey, Func, Module, SimConfig, SimSlice};
use crate::numbering::Walk;

/// The functions whose first argument is an item base: what `AddItem`
/// gives, `RemoveItem` takes, `GetItemCount` counts, `GetEquipped` and the
/// equip words test or use, `Drop` drops.
pub const ITEM_FUNCTIONS: &[&str] = &[
    "AddItem",
    "RemoveItem",
    "GetItemCount",
    "GetEquipped",
    "EquipItem",
    "UnequipItem",
    "Drop",
];

fn first_form(call: &Call) -> Option<&FormKey> {
    match call.args.first() {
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
    first_form(call)
}

/// Every item base the module's code names ([`ITEM_FUNCTIONS`]) and every
/// key its locks name, sorted.
pub fn item_forms(module: &Module) -> BTreeSet<FormKey> {
    let walk = Walk::module(module);
    let mut out: BTreeSet<FormKey> = walk
        .calls
        .iter()
        .filter_map(|call| named_by(call, ITEM_FUNCTIONS))
        .cloned()
        .collect();
    out.extend(module.locks.values().filter_map(|l| l.key.clone()));
    out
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
