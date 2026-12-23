//! Runtime form-list and leveled-list injection (`AddFormToFormList`,
//! `AddItemToLeveledList`; contracts 14.12).
//!
//! Provable game-start calls are folded statically at load time
//! ([`crate::source::startup`]) and recorded here as zero-cost compiled no-ops.
//! Calls that run later (quest stages, dialogue result scripts, terminal
//! scripts, conditional quest ticks) are lowered with campaign globals
//! ([`GlobalPurpose::Runtime`]):
//!
//! - **`AddFormToFormList list member`**: allocates a 0-initialised runtime
//!   flag global per dynamic `(list, member)` pair. `IsInList` conditions on
//!   `list` (or any form list transitively containing `list`) test
//!   `flag != 0 && GetIsID(member) == 1` alongside the static members. Any
//!   candidate flag seeded from a script not compiled in the slice is folded
//!   back to `Cond::False` before dialogue compilation, so slices without the
//!   caller stay bit-for-bit identical.
//! - **`AddItemToLeveledList list entry level [count [health]]`**: allocates a
//!   0-initialised trigger global per dynamic `(list, entry)` pair and
//!   bit-packed applied flags (31 bits per word) for every placed container in
//!   the slice whose base `CONT` inventory transitively draws `list`. When the
//!   trigger is set, the map script's `map_enter_p_proc` / `map_update_p_proc`
//!   stocks each matching container once without duplicating on re-entry.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{
    Call, Cond, Expr, FormKey, Func, Global, GlobalPurpose, PlacedKind, RefExpr, SimId, SimKind,
    VarRef, VarTy, global_name,
};
use crate::items::{LEVELED_DEPTH, resolve_leveled};
use crate::numbering::Walk;
use crate::obscript::names::NameTable;
use crate::source::SimSource;

/// Sub-code ranges for list-injection runtime globals under
/// [`FormKey::converter`].
pub mod sub {
    /// Dynamic `AddFormToFormList` membership flag globals (`BASE + ordinal`).
    pub const FORM_LIST_BASE: u32 = 0x0003_0000;
    /// Exclusive upper bound of [`FORM_LIST_BASE`].
    pub const FORM_LIST_END: u32 = 0x0003_4000;
    /// Dynamic `AddItemToLeveledList` trigger globals (`BASE + ordinal`).
    pub const LEVELED_TRIGGER_BASE: u32 = 0x0003_4000;
    /// Bit-packed per-container restock applied globals (`BASE + word`).
    pub const RESTOCK_APPLIED_BASE: u32 = 0x0003_8000;
}

/// One placed container restock entry emitted on map entry/update when a
/// runtime `AddItemToLeveledList` trigger becomes non-zero.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ContainerRestock {
    /// The map number holding the placed container.
    pub map_number: u32,
    /// The container's hex on that map.
    pub container_hex: u32,
    /// The container's elevation (0..=2).
    pub container_elevation: u8,
    /// The container's Fallout 2 prototype id in the written map.
    pub container_pid: u32,
    /// The trigger global set by `AddItemToLeveledList`.
    pub trigger: SimId,
    /// The bit-packed global tracking whether this container was already
    /// stocked for this injection.
    pub applied: SimId,
    /// Single positive bit (`1 << (0..31)`) inside [`Self::applied`].
    pub applied_mask: i32,
    /// Resolved concrete `(item_form, count)` pairs to add to the container.
    pub items: Vec<(FormKey, i32)>,
}

/// Module-level state for runtime form-list and leveled-list injection
/// (`Module::list_injection`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ListInjection {
    /// `(list -> members)` already statically in `source.form_lists`
    /// (including startup additions); `AddFormToFormList` compiles as a
    /// zero-instruction no-op.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub startup_form_lists: BTreeMap<FormKey, BTreeSet<FormKey>>,
    /// `(list -> entries)` already applied at startup by
    /// `source::startup::apply_startup_calls`; `AddItemToLeveledList` compiles
    /// as a zero-instruction no-op.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub startup_leveled_lists: BTreeMap<FormKey, BTreeSet<FormKey>>,
    /// Dynamic `AddFormToFormList(list, member)` -> flag global id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub form_list_flags: BTreeMap<FormKey, BTreeMap<FormKey, SimId>>,
    /// Dynamic `AddItemToLeveledList(list, entry, ...)` -> trigger global id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub leveled_triggers: BTreeMap<FormKey, BTreeMap<FormKey, SimId>>,
    /// Per-map container restock entries triggered by `leveled_triggers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restocks: Vec<ContainerRestock>,
}

impl ListInjection {
    /// Whether the module has no list-injection records at all.
    pub fn is_empty(&self) -> bool {
        self.startup_form_lists.is_empty()
            && self.startup_leveled_lists.is_empty()
            && self.form_list_flags.is_empty()
            && self.leveled_triggers.is_empty()
            && self.restocks.is_empty()
    }

    /// Whether `AddFormToFormList(list, member)` is already satisfied
    /// statically / at startup.
    pub fn is_startup_form_list(&self, list: &FormKey, member: &FormKey) -> bool {
        self.startup_form_lists
            .get(list)
            .is_some_and(|m| m.contains(member))
    }

    /// Whether `AddItemToLeveledList(list, entry, ...)` was already applied at
    /// startup.
    pub fn is_startup_leveled_list(&self, list: &FormKey, entry: &FormKey) -> bool {
        self.startup_leveled_lists
            .get(list)
            .is_some_and(|m| m.contains(entry))
    }

    /// The runtime flag global for a dynamic `AddFormToFormList(list, member)`.
    pub fn form_list_flag(&self, list: &FormKey, member: &FormKey) -> Option<&SimId> {
        self.form_list_flags.get(list)?.get(member)
    }

    /// The runtime trigger global for a dynamic
    /// `AddItemToLeveledList(list, entry, ...)`.
    pub fn leveled_trigger(&self, list: &FormKey, entry: &FormKey) -> Option<&SimId> {
        self.leveled_triggers.get(list)?.get(entry)
    }

    /// Every container restock entry belonging to `map_number`.
    pub fn restocks_for_map(&self, map_number: u32) -> impl Iterator<Item = &ContainerRestock> {
        self.restocks
            .iter()
            .filter(move |r| r.map_number == map_number)
    }
}

fn contains_ascii_ci(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len())
        .any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

fn resolve_word(names: &NameTable, word: &str, prefer_sig: Option<&str>) -> Option<FormKey> {
    let matches = names.forms(word);
    if let Some(sig) = prefer_sig {
        let mut typed = matches.iter().filter(|f| f.sig == sig);
        if let Some(first) = typed.next()
            && typed.next().is_none()
        {
            return Some(first.form.clone());
        }
    }
    if let [only] = matches {
        return Some(only.form.clone());
    }
    names.raw_form(word).map(|f| f.form)
}

fn scan_script_for_form_list_calls(
    text: &str,
    source: &SimSource,
    names: &NameTable,
    out: &mut BTreeSet<(FormKey, FormKey)>,
) {
    if !contains_ascii_ci(text, "addformtoformlist") {
        return;
    }
    for raw_line in text.lines() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.is_empty() || !contains_ascii_ci(line, "addformtoformlist") {
            continue;
        }
        let cleaned = line.replace(',', " ");
        let words: Vec<&str> = cleaned.split_whitespace().collect();
        if words.len() < 3 {
            continue;
        }
        let head = words[0].rsplit('.').next().unwrap_or(words[0]);
        if !head.eq_ignore_ascii_case("AddFormToFormList") {
            continue;
        }
        let Some(list) = resolve_word(names, words[1], Some("FLST")) else {
            continue;
        };
        let Some(existing) = source.form_lists.get(&list) else {
            continue;
        };
        let Some(member) = resolve_word(names, words[2], None) else {
            continue;
        };
        if !existing.contains(&member) {
            out.insert((list, member));
        }
    }
}

/// Pre-scans `source` for candidate runtime `AddFormToFormList` calls and
/// registers deterministic flag global ids on `names` so condition lowering
/// (`IsInList`) can include dynamic members.
///
/// Any candidate flag whose caller is not compiled into the slice's `Module`
/// is folded back to `Cond::False` by [`compile`].
pub fn seed_dynamic_form_lists(source: &SimSource, names: &mut NameTable) {
    let mut pairs: BTreeSet<(FormKey, FormKey)> = BTreeSet::new();
    for script in source.scripts.values() {
        scan_script_for_form_list_calls(&script.body.source, source, names, &mut pairs);
    }
    for quest in source.quests.values() {
        for stage in &quest.stages {
            for entry in &stage.entries {
                if let Some(body) = &entry.script {
                    scan_script_for_form_list_calls(&body.source, source, names, &mut pairs);
                }
            }
        }
    }
    for info in source.infos.values() {
        for body in info.begin.iter().chain(&info.end) {
            scan_script_for_form_list_calls(&body.source, source, names, &mut pairs);
        }
    }
    for terminal in source.terminals.values() {
        for item in &terminal.items {
            if let Some(body) = &item.script {
                scan_script_for_form_list_calls(&body.source, source, names, &mut pairs);
            }
        }
    }
    for point in source.patrol_points.values() {
        if let Some(body) = &point.script {
            scan_script_for_form_list_calls(&body.source, source, names, &mut pairs);
        }
    }
    for package in source.packages.values() {
        for (_, body) in &package.events {
            if let Some(body) = body {
                scan_script_for_form_list_calls(&body.source, source, names, &mut pairs);
            }
        }
    }
    if pairs.is_empty() {
        return;
    }
    let mut by_list: BTreeMap<FormKey, Vec<(FormKey, SimId)>> = BTreeMap::new();
    for (ord, (list, member)) in pairs.into_iter().enumerate() {
        let Some(sub) = sub::FORM_LIST_BASE.checked_add(ord as u32) else {
            break;
        };
        if sub >= sub::FORM_LIST_END {
            break;
        }
        let flag = SimId::new(SimKind::Global, FormKey::converter(), sub);
        by_list.entry(list).or_default().push((member, flag));
    }
    for (list, members) in by_list {
        names.set_dynamic_form_list(list, members);
    }
}

fn form_arg(call: &Call, index: usize) -> Option<&FormKey> {
    match call.args.get(index) {
        Some(Expr::Form(form)) | Some(Expr::Ref(RefExpr::Placed(form))) => Some(form),
        _ => None,
    }
}

fn int_arg(call: &Call, index: usize) -> Option<i32> {
    match call.args.get(index) {
        Some(Expr::Int(v)) => Some(*v),
        Some(Expr::Float(v)) => Some(*v as i32),
        _ => None,
    }
}

fn editor_id(pass: &Pass<'_>, form: &FormKey) -> String {
    pass.source
        .names
        .binary_search_by(|n| n.form.cmp(form))
        .ok()
        .and_then(|i| pass.source.names.get(i))
        .map(|n| n.editor_id.clone())
        .or_else(|| {
            pass.source
                .names
                .iter()
                .find(|n| &n.form == form)
                .map(|n| n.editor_id.clone())
        })
        .unwrap_or_else(|| form.as_str().to_owned())
}

fn add_runtime_global(pass: &mut Pass<'_>, id: SimId, name: String) {
    pass.module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Runtime,
        name: global_name(&name),
        ty: VarTy::Int,
        initial: 0,
    });
}

fn is_form_list_flag(id: &SimId) -> bool {
    id.kind == SimKind::Global
        && id.form == FormKey::converter()
        && (sub::FORM_LIST_BASE..sub::FORM_LIST_END).contains(&id.sub)
}

fn cond_has_inactive_flag(cond: &Cond, active: &BTreeSet<SimId>) -> bool {
    match cond {
        Cond::True | Cond::False | Cond::Fallback { .. } => false,
        Cond::Not(inner) => cond_has_inactive_flag(inner, active),
        Cond::All(list) | Cond::Any(list) => list.iter().any(|c| cond_has_inactive_flag(c, active)),
        Cond::Cmp { lhs, .. } => {
            matches!(lhs, Expr::Var(VarRef::Global(id)) if is_form_list_flag(id) && !active.contains(id))
        }
    }
}

fn fold_inactive_flags(cond: &Cond, active: &BTreeSet<SimId>) -> Cond {
    match cond {
        Cond::True | Cond::False | Cond::Fallback { .. } => cond.clone(),
        Cond::Not(inner) => Cond::Not(Box::new(fold_inactive_flags(inner, active))),
        Cond::All(list) => Cond::All(
            list.iter()
                .map(|c| fold_inactive_flags(c, active))
                .collect(),
        ),
        Cond::Any(list) => Cond::Any(
            list.iter()
                .map(|c| fold_inactive_flags(c, active))
                .collect(),
        ),
        Cond::Cmp {
            lhs: Expr::Var(VarRef::Global(id)),
            ..
        } if is_form_list_flag(id) && !active.contains(id) => Cond::False,
        Cond::Cmp { .. } => cond.clone(),
    }
}

fn prune_cond(cond: &mut Cond, active: &BTreeSet<SimId>) {
    if cond_has_inactive_flag(cond, active) {
        let folded = fold_inactive_flags(cond, active);
        *cond = crate::cond::simplify(&folded);
    }
}

/// Whether a container base's inventory transitively references `target_list`
/// through `source.leveled` up to [`LEVELED_DEPTH`] levels.
fn container_draws_list(source: &SimSource, base: &FormKey, target_list: &FormKey) -> bool {
    let Some(items) = source.container_inventories.get(base) else {
        return false;
    };
    let mut visited: BTreeSet<FormKey> = BTreeSet::new();
    let mut stack: Vec<(FormKey, usize)> = items.iter().cloned().map(|f| (f, 0)).collect();
    while let Some((current, depth)) = stack.pop() {
        if &current == target_list {
            return true;
        }
        if depth >= LEVELED_DEPTH || !visited.insert(current.clone()) {
            continue;
        }
        if let Some(leveled) = source.leveled.get(&current) {
            for (_, entry, _) in &leveled.entries {
                stack.push((entry.clone(), depth + 1));
            }
        }
    }
    false
}

/// Middle pass: records startup no-ops, allocates runtime list-injection
/// globals and per-map container restocks, and prunes inactive candidate
/// `IsInList` dynamic flags before dialogue compilation.
pub fn compile(pass: &mut Pass<'_>) {
    let mut state = ListInjection::default();
    let mut dynamic_flst: BTreeSet<(FormKey, FormKey)> = BTreeSet::new();
    let mut dynamic_lvli: BTreeMap<(FormKey, FormKey), i32> = BTreeMap::new();

    for call in Walk::module(pass.module).calls {
        let Func::Known(id) = &call.func else {
            continue;
        };
        match id.name() {
            "AddFormToFormList" => {
                let (Some(list), Some(member)) = (form_arg(call, 0), form_arg(call, 1)) else {
                    continue;
                };
                if let Some(existing) = pass.source.form_lists.get(list) {
                    if existing.contains(member) {
                        state
                            .startup_form_lists
                            .entry(list.clone())
                            .or_default()
                            .insert(member.clone());
                    } else {
                        dynamic_flst.insert((list.clone(), member.clone()));
                    }
                }
            }
            "AddItemToLeveledList" => {
                let (Some(list), Some(entry)) = (form_arg(call, 0), form_arg(call, 1)) else {
                    continue;
                };
                if pass
                    .source
                    .startup_leveled_applied
                    .contains(&(list.clone(), entry.clone()))
                {
                    state
                        .startup_leveled_lists
                        .entry(list.clone())
                        .or_default()
                        .insert(entry.clone());
                } else if pass.source.leveled.contains_key(list) {
                    let count = int_arg(call, 3).unwrap_or(1).max(1);
                    let slot = dynamic_lvli
                        .entry((list.clone(), entry.clone()))
                        .or_insert(count);
                    if count > *slot {
                        *slot = count;
                    }
                }
            }
            _ => {}
        }
    }

    // Allocate active dynamic form-list membership flags.
    let mut used_subs: BTreeSet<u32> = BTreeSet::new();
    for list in pass.source.form_lists.keys() {
        for (_, flag) in pass.names.dynamic_form_list(list) {
            used_subs.insert(flag.sub);
        }
    }
    let mut next_flst_sub = used_subs
        .iter()
        .copied()
        .max()
        .map_or(sub::FORM_LIST_BASE, |m| m + 1);
    let mut active_flags: BTreeSet<SimId> = BTreeSet::new();

    for (ord, (list, member)) in dynamic_flst.into_iter().enumerate() {
        let flag = if let Some(seeded) = pass.names.dynamic_form_list_flag(&list, &member) {
            seeded.clone()
        } else {
            if next_flst_sub >= sub::FORM_LIST_END {
                continue;
            }
            let id = SimId::new(SimKind::Global, FormKey::converter(), next_flst_sub);
            next_flst_sub += 1;
            id
        };
        let name = format!(
            "FLST_{ord}_{}_{}",
            editor_id(pass, &list),
            editor_id(pass, &member)
        );
        add_runtime_global(pass, flag.clone(), name);
        active_flags.insert(flag.clone());
        state
            .form_list_flags
            .entry(list)
            .or_default()
            .insert(member, flag);
    }

    // Prune any candidate dynamic form-list flag whose caller was not compiled
    // into this module, so single-master and partial slices keep identical IR.
    for info in pass.module.infos.values_mut() {
        prune_cond(&mut info.condition, &active_flags);
    }
    for quest in pass.module.quests.values_mut() {
        prune_cond(&mut quest.condition, &active_flags);
        for stage in &mut quest.stages {
            for entry in &mut stage.entries {
                prune_cond(&mut entry.condition, &active_flags);
            }
        }
        for objective in &mut quest.objectives {
            for (_, cond) in &mut objective.targets {
                prune_cond(cond, &active_flags);
            }
        }
    }
    for package in pass.module.packages.values_mut() {
        prune_cond(&mut package.condition, &active_flags);
    }
    for terminal in pass.module.terminals.values_mut() {
        for item in &mut terminal.items {
            prune_cond(&mut item.condition, &active_flags);
        }
    }

    // Allocate dynamic AddItemToLeveledList triggers and per-map container restocks.
    let mut applied_bit: usize = 0;
    for (ord, ((list, entry), count)) in dynamic_lvli.into_iter().enumerate() {
        let trigger = SimId::new(
            SimKind::Global,
            FormKey::converter(),
            sub::LEVELED_TRIGGER_BASE + ord as u32,
        );
        let name = format!(
            "LVLI_{ord}_{}_{}",
            editor_id(pass, &list),
            editor_id(pass, &entry)
        );
        add_runtime_global(pass, trigger.clone(), name);
        state
            .leveled_triggers
            .entry(list.clone())
            .or_default()
            .insert(entry.clone(), trigger.clone());

        let items: Vec<(FormKey, i32)> = if pass.source.leveled.contains_key(&entry) {
            resolve_leveled(&pass.source.leveled, &entry)
                .unwrap_or_default()
                .into_iter()
                .map(|(item, n)| (item, n.saturating_mul(count).max(1)))
                .collect()
        } else {
            vec![(entry.clone(), count)]
        };
        if items.is_empty() {
            continue;
        }

        let mut targets: BTreeSet<(u32, u32, u8, u32)> = BTreeSet::new();
        for placed_list in pass.placed.values() {
            for obj in placed_list {
                if obj.kind != PlacedKind::Container || obj.marker {
                    continue;
                }
                let (Some(container_pid), Some(base)) = (obj.pid, &obj.base) else {
                    continue;
                };
                if container_draws_list(pass.source, base, &list) {
                    targets.insert((obj.map_number, obj.hex, obj.elevation, container_pid));
                }
            }
        }

        for (map_number, container_hex, container_elevation, container_pid) in targets {
            let word = (applied_bit / 31) as u32;
            let bit = (applied_bit % 31) as u32;
            applied_bit += 1;
            let applied = SimId::new(
                SimKind::Global,
                FormKey::converter(),
                sub::RESTOCK_APPLIED_BASE + word,
            );
            add_runtime_global(pass, applied.clone(), format!("LVLI_APPLIED_{word}"));
            state.restocks.push(ContainerRestock {
                map_number,
                container_hex,
                container_elevation,
                container_pid,
                trigger: trigger.clone(),
                applied,
                applied_mask: 1i32 << bit,
                items: items.clone(),
            });
        }
    }

    state.restocks.sort();
    pass.module.list_injection = state;
}
