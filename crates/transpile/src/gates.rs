//! Doors that do not let the player through ([`Gate`]): a teleport door set
//! destroyed (contracts 14.76), one with a lock of its own or its pair's, and
//! one that only scripts open (14.77), also a hatch over a stair, and one
//! that is not there: hidden at the start or by a script (14.140).
//!
//! A door to another map takes the player through by its exit grids, on open
//! ground in front of it. The engine fires a grid whenever the player is
//! moved onto its hex, whatever the door does (SPEC-013 3.22), so a door that
//! is only shut holds nobody. While a door is to hold the player, its own
//! program moves its grids to a hex of their own that nobody can stand on
//! ([`Gate::park`]), and back when it lets him through again
//! (`codegen::gates`). The engine keeps a moved object where it is, on
//! leaving the map and in a save, and the program looks again at every map
//! entry: nothing but the state decides.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use vault_formats::HexGrid;

use crate::actor_state::{DOOR_AV, av_global};
use crate::build::Pass;
use crate::error::TranspileError;
use crate::ir::{
    BinOp, CmpOp, Event, Expr, FormKey, HexAt, PlacedKind, RefExpr, Script, SimId, SimKind, Stmt,
    UnOp, VarRef,
};

/// A teleport door whose exit grids its program moves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gate {
    /// Its exit grids, on its own elevation; and those of both ends of a
    /// stair it lies flat over, each on its own.
    pub grids: Vec<HexAt>,
    /// Where they are while it holds the player. No other gate of the map
    /// uses the hex.
    pub park: u32,
    /// It holds the player while it is locked, not only when it is
    /// destroyed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_lock: bool,
    /// It holds the player while it is shut, by the open state its program
    /// keeps: an inner door over a stair that only scripts open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_state: bool,
    /// Its script never lets the player's hand open it: he goes through only
    /// when a script takes him.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    /// The door has a script of its own (contracts 14.124): its grids stay
    /// away for good. The player's step onto one of `grids` is his hand on
    /// the door, and the door's `Activate` takes him through by the grids on
    /// `park`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_step: bool,
    /// It holds the player while it is hidden, by the state of its enable
    /// groups (contracts 14.140).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_presence: bool,
}

/// How far two hexes are apart, in steps.
pub(crate) fn steps_apart(a: u32, b: u32) -> u32 {
    let [au, av] = crate::ir::TriggerBox::lattice(a as i32);
    let [bu, bv] = crate::ir::TriggerBox::lattice(b as i32);
    let (across, down) = (au.abs_diff(bu), av.abs_diff(bv));
    across + down.saturating_sub(across) / 2
}

/// The teleport doors with exit grids and `OnActivate` blocks of their own.
pub(crate) fn with_a_script(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    doors_of(&pass.slice.door_grids)
        .into_iter()
        .filter(|door| {
            pass.names
                .ref_script(door)
                .and_then(|form| pass.module.scripts.get(&SimId::of(SimKind::Script, form)))
                .is_some_and(|s| s.blocks.iter().any(|b| b.event == Event::OnActivate))
        })
        .cloned()
        .collect()
}

/// The teleport doors with exit grids that are not there at the start, or
/// that a script can hide.
fn comes_and_goes(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    let switched: BTreeSet<&SimId> = pass.module.group_users.values().flatten().collect();
    let hides = |door: &FormKey| {
        pass.module
            .groups
            .values()
            .filter(|g| g.id.form == *door || g.children.iter().any(|(c, _)| c == door))
            .any(|g| switched.contains(&g.id))
    };
    doors_of(&pass.slice.door_grids)
        .into_iter()
        .filter(|door| starts_hidden(pass, door) || hides(door))
        .cloned()
        .collect()
}

/// Whether the door is written hidden.
fn starts_hidden(pass: &Pass<'_>, door: &FormKey) -> bool {
    pass.placed
        .get(door)
        .is_some_and(|list| list.iter().any(|o| !o.presence && o.hidden))
}

/// Whether a group with a state of its own shows and hides the door.
fn has_group(pass: &Pass<'_>, door: &FormKey) -> bool {
    pass.module.groups.values().any(|g| {
        pass.module.globals.contains_key(&g.id)
            && (g.id.form == *door || g.children.iter().any(|(c, _)| c == door))
    })
}

/// `Module::gates`: the doors with exit grids, or flat over a stair's, that
/// can hold the player: set destroyed, with a pair's lock, opened by scripts
/// alone, or hidden.
///
/// # Errors
///
/// When a door's map has no hex out of reach on its elevation, or its
/// walkable hexes are not known: nothing is guessed.
pub(crate) fn compile(pass: &mut Pass<'_>) -> Result<(), TranspileError> {
    let on_stairs: BTreeSet<&FormKey> = doors_of(&pass.slice.door_stairs);
    let scripted = with_a_script(pass);
    let passing = comes_and_goes(pass);
    let doors: BTreeSet<FormKey> = pass
        .module
        .destroyed
        .keys()
        .chain(pass.module.lock_pairs.keys())
        .chain(on_stairs.iter().copied())
        .chain(
            doors_of(&pass.slice.door_grids)
                .into_iter()
                .filter(|door| refuses_the_hand(pass, door)),
        )
        .chain(&scripted)
        .chain(&passing)
        .cloned()
        .collect();
    let mut taken: BTreeSet<(String, u8, u32)> = BTreeSet::new();
    for reference in doors {
        let Some(door) = pass
            .placed
            .get(&reference)
            .and_then(|list| list.iter().find(|o| !o.presence))
            .filter(|o| o.kind == PlacedKind::Door && !o.marker)
        else {
            continue;
        };
        let own = |grids: &BTreeMap<String, Vec<(FormKey, HexAt)>>| -> Vec<HexAt> {
            grids
                .get(&door.map)
                .into_iter()
                .flatten()
                .filter(|(d, _)| *d == reference)
                .map(|(_, at)| *at)
                .collect()
        };
        let mut grids = own(&pass.slice.door_grids);
        grids.retain(|at| at.elevation == door.elevation);
        let stairs = own(&pass.slice.door_stairs);
        let passage = !grids.is_empty();
        grids.extend(stairs);
        if grids.is_empty() {
            continue;
        }
        let by_lock = pass.module.lock_pairs.contains_key(&reference)
            && !pass.module.inner_sides.contains(&reference)
            || !passage
                && pass
                    .module
                    .locks
                    .get(&reference)
                    .is_some_and(|lock| lock.locked_bit);
        let refuses = refuses_the_hand(pass, &reference)
            || !passage && pass.module.activations.no_hand.contains(&reference);
        // An inner door is open or shut by the state its program keeps; one
        // without is left as it is.
        let by_state = !passage
            && refuses
            && pass
                .module
                .globals
                .contains_key(&av_global(&reference, DOOR_AV));
        let by_presence = passage && passing.contains(&reference) && has_group(pass, &reference);
        // One no script can show never lets him through.
        let never = passage && !by_presence && starts_hidden(pass, &reference);
        let always = passage && refuses || never;
        let by_step = passage && scripted.contains(&reference);
        if !(by_lock
            || by_state
            || always
            || by_step
            || by_presence
            || pass.module.destroyed.contains_key(&reference))
        {
            continue;
        }
        let elevations: BTreeSet<u8> = grids.iter().map(|at| at.elevation).collect();
        let park =
            out_of_reach(pass, &door.map, &elevations, &taken, by_step).ok_or_else(|| {
                TranspileError::Slice(format!(
                    "door {reference} on map {}, elevation {}: no hex out of reach for its exit \
                 grids while it holds the player",
                    door.map, door.elevation
                ))
            })?;
        taken.extend(elevations.iter().map(|e| (door.map.clone(), *e, park)));
        pass.module.gates.insert(
            reference,
            Gate {
                grids,
                park,
                by_lock,
                by_state,
                always,
                by_step,
                by_presence,
            },
        );
    }
    Ok(())
}

fn doors_of(grids: &BTreeMap<String, Vec<(FormKey, HexAt)>>) -> BTreeSet<&FormKey> {
    grids.values().flatten().map(|(door, _)| door).collect()
}

/// Whether the player's hand never opens the door by its script: its
/// `OnActivate` blocks never do its default action for him.
fn refuses_the_hand(pass: &Pass<'_>, door: &FormKey) -> bool {
    pass.names
        .ref_script(door)
        .and_then(|form| pass.module.scripts.get(&SimId::of(SimKind::Script, form)))
        .is_some_and(never_for_the_player)
}

/// Whether a script has `OnActivate` blocks and none of them reaches
/// `Activate` on itself when the player is the action reference. What is not
/// known when the layer is built (a quest's stage) may hold: then it does.
fn never_for_the_player(script: &Script) -> bool {
    let mut blocks = script
        .blocks
        .iter()
        .filter(|b| b.event == Event::OnActivate)
        .peekable();
    blocks.peek().is_some() && blocks.all(|b| end_of(&b.body, &mut Vec::new()) != End::Activates)
}

/// How statements end when the player activates.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// They can do the default action.
    Activates,
    /// They surely return without it.
    Returns,
    /// What follows runs, or may.
    GoesOn,
}

/// How the statements end; `players` are the variables that hold the action
/// reference, who is the player.
fn end_of(body: &[Stmt], players: &mut Vec<VarRef>) -> End {
    for stmt in body {
        match stmt {
            Stmt::Set(var, value) => {
                players.retain(|v| v != var);
                if *value == Expr::Ref(RefExpr::Action) {
                    players.push(var.clone());
                }
            }
            Stmt::Call(call) if crate::activation_parents::is_activate_on_self(call) => {
                return End::Activates;
            }
            Stmt::Call(_) => {}
            Stmt::Return => return End::Returns,
            Stmt::If { arms, otherwise } => {
                // The bodies that may run: up to the first that surely does.
                let mut bodies: Vec<&[Stmt]> = Vec::new();
                let mut sure = false;
                for (cond, body) in arms {
                    let holds = known(cond, players);
                    if holds != Some(false) {
                        bodies.push(body);
                    }
                    sure = holds == Some(true);
                    if sure {
                        break;
                    }
                }
                if !sure {
                    bodies.push(otherwise);
                }
                let before = players.clone();
                let mut all_return = true;
                for body in bodies {
                    let mut inside = before.clone();
                    match end_of(body, &mut inside) {
                        End::Activates => return End::Activates,
                        End::Returns => {}
                        End::GoesOn => {
                            all_return = false;
                            // What one body sets may hold after it, or not.
                            players.retain(|v| inside.contains(v));
                        }
                    }
                }
                if all_return {
                    return End::Returns;
                }
            }
        }
    }
    End::GoesOn
}

/// Whether a condition holds for the player, when that alone decides it.
fn known(cond: &Expr, players: &[VarRef]) -> Option<bool> {
    let is_player = |e: &Expr| match e {
        Expr::Ref(RefExpr::Player | RefExpr::Action) => true,
        Expr::Ref(RefExpr::Var(v)) | Expr::Var(v) => players.contains(v),
        _ => false,
    };
    match cond {
        Expr::Int(v) => Some(*v != 0),
        Expr::Unary(UnOp::Not, e) => known(e, players).map(|v| !v),
        Expr::Binary(BinOp::And, a, b) => match (known(a, players), known(b, players)) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        },
        Expr::Binary(BinOp::Or, a, b) => match (known(a, players), known(b, players)) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        },
        Expr::Binary(BinOp::Cmp(op @ (CmpOp::Eq | CmpOp::Ne)), a, b) => {
            let same = if is_player(a) && is_player(b) {
                true
            } else {
                // `IsActionRef player == 1`: an answer against a number.
                let number = |e: &Expr| match e {
                    Expr::Int(v) => Some(*v),
                    Expr::Binary(BinOp::Cmp(_) | BinOp::And | BinOp::Or, ..)
                    | Expr::Unary(UnOp::Not, _) => known(e, players).map(i32::from),
                    _ => None,
                };
                number(a)? == number(b)?
            };
            Some(same == (*op == CmpOp::Eq))
        }
        _ => None,
    }
}

/// The first hex with nothing on it, not walkable and with no walkable
/// neighbour on any of the `elevations` of a map. For good (`far`), the one
/// farthest from all ground, out of the player's sight, and never hex 0,
/// where the engine puts nobody.
fn out_of_reach(
    pass: &Pass<'_>,
    map: &str,
    elevations: &BTreeSet<u8>,
    taken: &BTreeSet<(String, u8, u32)>,
    far: bool,
) -> Option<u32> {
    let masks = pass.slice.walkable.get(map)?;
    let mut walkable: BTreeSet<u32> = BTreeSet::new();
    for elevation in elevations {
        let mask = masks.iter().find(|m| m.elevation == *elevation)?;
        walkable.extend(&mask.hexes);
    }
    let mut used: BTreeSet<u32> = pass
        .slice
        .placement
        .objects
        .iter()
        .filter(|o| o.map == map && elevations.contains(&o.elevation))
        .map(|o| o.hex)
        .collect();
    for grids in [&pass.slice.door_grids, &pass.slice.door_stairs] {
        used.extend(grids.get(map).into_iter().flatten().map(|(_, at)| at.hex));
    }
    let free = |hex: &u32| {
        !used.contains(hex)
            && !walkable.contains(hex)
            && elevations
                .iter()
                .all(|e| !taken.contains(&(map.to_owned(), *e, *hex)))
            && (0..6).all(|side| {
                !matches!(HexGrid::neighbor(*hex as i32, side), Ok(Some(next))
                    if walkable.contains(&(next as u32)))
            })
    };
    if !far {
        return (0..40_000u32).find(free);
    }
    let away = steps_from(&walkable);
    (1..40_000u32)
        .filter(free)
        .max_by_key(|hex| (away[*hex as usize], std::cmp::Reverse(*hex)))
}

/// How many steps each hex of the grid is from the nearest of `ground`.
fn steps_from(ground: &BTreeSet<u32>) -> Vec<u32> {
    let mut away = vec![u32::MAX; 40_000];
    let mut next: std::collections::VecDeque<u32> = ground.iter().copied().collect();
    for hex in ground {
        away[*hex as usize] = 0;
    }
    while let Some(hex) = next.pop_front() {
        for side in 0..6 {
            if let Ok(Some(beside)) = HexGrid::neighbor(hex as i32, side)
                && away[beside as usize] == u32::MAX
            {
                away[beside as usize] = away[hex as usize] + 1;
                next.push_back(beside as u32);
            }
        }
    }
    away
}
