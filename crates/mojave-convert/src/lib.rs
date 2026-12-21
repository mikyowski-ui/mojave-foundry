//! The mojave-convert pipeline as a library, for Fallout 3 and Fallout:
//! New Vegas installs alike (`source`). The binary in `main.rs` is a
//! thin argument parser over these stages, so integration tests can run
//! either.

pub mod audit_story;
pub mod backdrop_stage;
pub mod cache;
pub mod catalogue;
pub mod config;
pub mod critters;
pub mod declutter;
pub mod dressing;
pub mod gallery;
pub mod layer;
pub mod logic_only;
pub mod map;
pub mod overhead;
pub mod parity;
pub mod picks;
pub mod pipeline;
pub mod placements;
pub mod probe;
pub mod readability;
pub mod rebalance;
pub mod replay;
pub mod route;
pub mod sequence;
pub mod shots;
pub mod sim;
pub mod source;
pub mod sprites;
pub mod story;
pub mod target_b;
pub mod timings;
pub mod view_fit;
pub mod world;

pub use config::{ConvertError, Inputs, SliceSpec};
pub use mir::GameVariant;
pub use source::Install;
