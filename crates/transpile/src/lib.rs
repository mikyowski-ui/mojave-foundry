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

pub mod actor_state;
pub mod audit;
pub mod build;
pub mod chargen;
pub mod codegen;
pub mod cond;
pub mod conversation;
pub mod diag;
pub mod dialogue;
pub mod ending;
mod error;
pub mod ir;
pub mod item_events;
pub mod items;
pub mod list_injection;
pub mod lower;
#[path = "ir/lowered.rs"]
pub mod lowered;
pub mod numbering;
pub mod obscript;
pub mod package_bus;
pub mod packages;
pub mod quest;
pub mod runtime_state;
pub mod source;
pub mod state;
pub mod tables;
pub mod terminals;
pub mod testkit;
pub mod texts;

pub use build::{build, build_module};
pub use error::TranspileError;
pub use lower::{lower, lower_layer};
