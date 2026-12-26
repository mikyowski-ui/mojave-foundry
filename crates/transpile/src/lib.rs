//! The simulation layer's front end (Pass 2, `docs/simulation-layer-spec.md`,
//! contracts 11): dialogue, scripts, packages, quests, terminals and
//! enable-parent state, read from the MIR into one typed IR shared by
//! Fallout 3 and New Vegas.
//!
//! - [`ir`]: the IR types (contracts 11.1) and the module.
//! - [`build()`]: MIR records of the slice's placed set, placements and
//!   configuration to a [`ir::Module`]; [`source`] is what it reads.
//! - [`cond`]: condition lowering with the function table of spec 4.8 and
//!   the fallback policy of 4.9.
//! - [`obscript`]: the script language front end (spec 5): lexer, parser,
//!   names, the function signature table, lowering to IR statements.
//! - [`diag`]: diagnostics with line and column and counted categories.
//! - [`texts`]: the text table and the converter's own labels.
//!
//! Later modules (`dialogue`, `quest`, `state`, `terminals`, `packages`,
//! `codegen`, tasks T5, T6, T8) sit beside these and take a [`ir::Module`].
//! Malformed source never stops a build: it is a diagnostic.

pub mod activation_parents;
mod activators;
pub mod actor_state;
pub mod afterlife;
pub mod aim;
pub mod assault_alarm;
pub mod audit;
pub mod barks;
pub mod bodies;
pub mod build;
pub mod chargen;
pub mod codegen;
pub mod comes_in;
pub mod companions;
pub mod cond;
pub mod conversation;
pub mod deaths;
pub mod destruction;
pub mod diag;
pub mod dialogue;
pub mod door_hours;
pub mod effects;
pub mod ending;
pub mod enemies;
mod error;
pub mod exit_places;
pub mod fast_travel;
pub mod fights;
pub mod gates;
pub mod helpers;
pub mod immobile;
pub mod ir;
pub mod item_events;
pub mod items;
pub mod list_injection;
mod lock_pairs;
pub mod long_ways;
pub mod lower;
#[path = "ir/lowered.rs"]
pub mod lowered;
pub mod mailbox;
pub mod mines;
pub mod numbering;
pub mod obscript;
pub mod package_bus;
pub mod packages;
pub mod patrol_legs;
pub mod patrol_rounds;
pub mod quest;
pub mod recordings;
pub mod ref_flow;
pub mod runtime_state;
pub mod shooting;
pub mod shots_near;
pub mod source;
pub mod state;
pub mod tables;
pub mod terminals;
pub mod testkit;
pub mod texts;
pub mod voices;

pub use build::{build, build_module};
pub use error::TranspileError;
pub use lower::{lower, lower_layer};
