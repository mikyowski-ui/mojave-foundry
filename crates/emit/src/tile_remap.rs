//! The `VTLX` tile remap sidecar of a map (`[[tile_remap]]`; the engine's
//! `vault_formats::tile_remap`, `docs/extended-art-namespaces.md` section
//! 3.5 at the pin).
//!
//! A map's tile words keep their 12-bit floor and roof indexes; the sidecar
//! maps some of those local indexes to rows of the resolved tile list
//! (which may lie past row 4095, registered through `[[art]]`). Layout,
//! big-endian: magic `VTLX`, version 1 (2 bytes), entry count N (2 bytes,
//! at most 4096), then N entries of local index (2 bytes) and row (4 bytes):
//! exactly `8 + 6N` bytes. Register it with [`crate::ModLayer::add_tile_remap`]
//! after adding the map and the sidecar to the layer.

use crate::EmitError;
use vault_formats::tile_remap::{BLANK_TILE, MAX_ENTRIES, MAX_LOCAL, MAX_ROW, TileRemap};

/// The sidecar bytes for `(local index, row)` pairs, in any order: they
/// are written ascending by local index. Refused: more than 4096 pairs, a
/// local index above 4095, local index 1 (the blank tile), one local index
/// twice, and a row above 16,777,215 (24 bits).
pub fn bytes(pairs: &[(u16, u32)]) -> Result<Vec<u8>, EmitError> {
    let bad = |message: String| Err(EmitError::Art(format!("tile remap: {message}")));
    if pairs.len() > MAX_ENTRIES {
        return bad(format!(
            "{} entries; a sidecar holds at most {MAX_ENTRIES}",
            pairs.len()
        ));
    }
    let mut sorted = pairs.to_vec();
    sorted.sort_unstable();
    for (at, &(local, row)) in sorted.iter().enumerate() {
        if local > MAX_LOCAL {
            return bad(format!("local index {local} is above {MAX_LOCAL}"));
        }
        if local == BLANK_TILE {
            return bad(format!(
                "local index {BLANK_TILE} is the blank tile and cannot be remapped"
            ));
        }
        if row > MAX_ROW {
            return bad(format!("local index {local}: row {row} is above {MAX_ROW}"));
        }
        if at > 0 && sorted[at - 1].0 == local {
            return bad(format!("local index {local} is listed twice"));
        }
    }
    let remap = TileRemap::from_pairs(sorted.iter().copied())?;
    let out = remap.to_bytes();
    // What the engine reads back must be this remap, in 8 + 6N bytes.
    if out.len() != 8 + 6 * sorted.len() || TileRemap::parse(&out)? != remap {
        return bad("the sidecar does not read back".into());
    }
    Ok(out)
}
