//! Dimension 11, the load budget: each program's size against the
//! engine's load-time step budget (SPEC-017 section 8.2, Revision 6):
//! `budget = (16 × instructions).clamp(250_000, 1_000_000)` steps per
//! program, shared by its units, where a real script takes about one step
//! per instruction and a merge that re-explores a loop takes more.
//!
//! A program is read as the loader lays it out (SPEC-004 sections 2.1 to
//! 2.5): the procedure records, the identifier and literal tables, then
//! the code decoded linearly (two-byte words; the 32 constant pushes
//! `0x8001 + n × 0x0400` carry a four-byte payload). A procedure's
//! instructions are those from its body address to the next body address
//! of any record, or the end of the program.
//!
//! The steps are **estimated** at one per instruction, the real script's
//! rate: an upper bound of the budget's use only when the program has no
//! merges to re-explore. The engine's own check (its stack model) is the
//! measure; this one is the warning sign.

use std::collections::BTreeSet;

/// The engine's least and greatest budget, and steps per instruction.
pub const BUDGET_MIN: u64 = 250_000;
pub const BUDGET_MAX: u64 = 1_000_000;
pub const STEPS_PER_INSTRUCTION: u64 = 16;
/// The size of the bootstrap area.
const BOOTSTRAP: usize = 42;

/// The step budget of a program with `instructions` instructions.
pub fn budget(instructions: u64) -> u64 {
    (STEPS_PER_INSTRUCTION * instructions).clamp(BUDGET_MIN, BUDGET_MAX)
}

/// One program's size.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramSize {
    /// The file name.
    pub file: String,
    /// Instructions of the whole program (bootstrap included).
    pub instructions: u64,
    /// Its largest procedure: name (or record number) and instructions.
    pub largest: (String, u64),
}

impl ProgramSize {
    pub fn budget(&self) -> u64 {
        budget(self.instructions)
    }
}

fn be32(image: &[u8], at: usize) -> Result<u32, String> {
    image
        .get(at..at + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| format!("the program ends before byte {at:#x}"))
}

/// Whether a word is one of the 32 constant pushes (six bytes).
fn is_push(word: u16) -> bool {
    word & 0x83FF == 0x8001
}

/// Reads a program's instructions and its largest procedure.
pub fn measure(file: &str, image: &[u8]) -> Result<ProgramSize, String> {
    let count = be32(image, BOOTSTRAP)? as usize;
    if count > 65_536 {
        return Err(format!("{count} procedures"));
    }
    let records = BOOTSTRAP + 4;
    let identifiers = records + 24 * count;
    let names_len = be32(image, identifiers)? as usize;
    let literal_word = identifiers + 4 + names_len + 4;
    let literals = be32(image, literal_word)?;
    let code = if literals == u32::MAX {
        literal_word + 4
    } else {
        literal_word + 8 + literals as usize
    };
    if code > image.len() {
        return Err("the tables run past the program".to_owned());
    }
    // Instruction boundaries: the bootstrap's, then the code's.
    let mut starts = Vec::new();
    for (from, to) in [(0, BOOTSTRAP), (code, image.len())] {
        let mut at = from;
        while at + 2 <= to {
            starts.push(at);
            let word = u16::from_be_bytes([image[at], image[at + 1]]);
            at += if is_push(word) { 6 } else { 2 };
        }
    }
    let names = emit::int::procedure_names(image).unwrap_or_default();
    let mut bodies: Vec<(usize, usize)> = Vec::new();
    for k in 0..count {
        let body = be32(image, records + 24 * k + 16)? as usize;
        bodies.push((body, k));
    }
    let ends: BTreeSet<usize> = bodies
        .iter()
        .map(|b| b.0)
        .filter(|b| *b >= code)
        .chain([image.len()])
        .collect();
    let mut largest = (String::new(), 0u64);
    for &(body, k) in &bodies {
        if body < code {
            continue;
        }
        let end = ends
            .range(body + 1..)
            .next()
            .copied()
            .unwrap_or(image.len());
        let from = starts.partition_point(|s| *s < body);
        let to = starts.partition_point(|s| *s < end);
        let n = (to - from) as u64;
        if n > largest.1 {
            let name = names
                .get(k)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_else(|| format!("record {k}"));
            largest = (name, n);
        }
    }
    Ok(ProgramSize {
        file: file.to_owned(),
        instructions: starts.len() as u64,
        largest,
    })
}
