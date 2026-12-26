//! People who are dead from the start (the first middle pass; contracts
//! 14.88).
//!
//! The source places bodies: actors without health, lying where the story
//! needs them. The map stage writes them dead ([`PlacedObject::body`]), and
//! nothing here may treat them as living:
//!
//! - `GetDead` of one is 1 from the first moment, wherever the player is and
//!   whether the body shows yet: its `_DEAD` flag starts at 1
//!   ([`Bodies::initial`]). So a `Kill` of it does nothing, counts nobody
//!   and runs no `OnDeath`.
//! - An actor whose every placed reference is a body ([`Bodies::bases`])
//!   keeps its script and nothing else: no lines, no packages, no fight, no
//!   death. Its program runs `OnLoad`, `GameMode` and `OnActivate` (a body
//!   is used before it is searched, `codegen::bodies`).
//! - One actor of several, some of them alive, keeps his whole program; it
//!   stops for the instance that lies dead.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{FormKey, PlacedKind, PlacedObject};

/// Who is dead from the start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bodies {
    /// The placed references that are bodies.
    pub people: BTreeSet<FormKey>,
    /// The actor bases placed only as bodies.
    pub bases: BTreeSet<FormKey>,
}

impl Bodies {
    /// Whether the slice places no body.
    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }

    /// What the `_DEAD` flag of `reference` holds at a new game.
    pub fn initial(&self, reference: &FormKey) -> i32 {
        i32::from(self.people.contains(reference))
    }
}

/// Finds the bodies and takes the packages from those who are nothing else.
pub fn compile(pass: &mut Pass<'_>) {
    let critter = |o: &&PlacedObject| o.kind == PlacedKind::Critter;
    let mut bodies = Bodies::default();
    let mut living: BTreeSet<&FormKey> = BTreeSet::new();
    let mut dead: BTreeSet<&FormKey> = BTreeSet::new();
    for (reference, objects) in pass.placed {
        for object in objects.iter().filter(critter) {
            if object.body {
                bodies.people.insert(reference.clone());
            }
            if let Some(base) = &object.base {
                if object.body {
                    dead.insert(base);
                } else {
                    living.insert(base);
                }
            }
        }
    }
    bodies.bases = dead.difference(&living).map(|b| (*b).clone()).collect();
    for base in &bodies.bases {
        if let Some(actor) = pass.module.actors.get_mut(base) {
            actor.packages.clear();
        }
    }
    pass.module.bodies = bodies;
}
