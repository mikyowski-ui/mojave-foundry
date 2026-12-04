//! Checks a directory of `.int` programs the way the engine checks a mod
//! layer's scripts: each must load under the Fallout 2 word set with the
//! manifest scripting words (`WordSet::FALLOUT2.with_mods(true)`: a layer
//! with `[[scripts]]` or `[[readers]]` rows is scripted, so the reader words
//! `0x8320..=0x8322` load; `vault_vm::IntProgram::parse_in`), and under the
//! sfall mode set (`WordSet::FALLOUT2_SFALL`) likewise, and pass the
//! SPEC-017 section 8 stack model (`vault_vm::stack_check`, with the
//! table's recorded exceptions) under both with no finding. Prints one line per
//! program and exits non-zero when any fails.
//!
//! ```text
//! cargo run -p transpile --example check_ints -- <dir>
//! ```
//!
//! `vault-vm` is a dev-dependency of `transpile`; examples may use it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vault_vm::stack_check::{self, Table};
use vault_vm::{IntProgram, WordSet};

/// The `.int` files under `dir`, recursively, sorted.
fn programs(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            programs(&path, out)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("int"))
        {
            out.push(path);
        }
    }
    Ok(())
}

/// `Ok` with the procedure count, or why the program fails under one of
/// the two word sets a layer's scripts may load with: Fallout 2's, and
/// Fallout 2's with sfall mode on (`WordSet::FALLOUT2_SFALL`, whose table
/// pops and pushes some words differently). Each is checked as the engine
/// checks a mod layer's script at load: decoded with every bit-15 word
/// accepted, the stack model with the table's recorded exceptions, then
/// parsed under the word set.
fn check(path: &Path) -> Result<usize, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let every = WordSet {
        words: 0x8000..=0xffff,
        mods: false,
    };
    let decoded =
        IntProgram::parse_in(&bytes, &every, false).map_err(|e| format!("undecodable: {e}"))?;
    let mut procedures = 0;
    for (label, set) in [
        ("", WordSet::FALLOUT2),
        (" (sfall)", WordSet::FALLOUT2_SFALL),
    ] {
        let words = set.with_mods(true);
        let table = Table::new(words.clone());
        let findings = stack_check::check(&name, &decoded, &table, stack_check::exceptions(&words));
        if !findings.is_empty() {
            return Err(format!(
                "stack model{label}: {}",
                stack_check::summary(&findings)
            ));
        }
        let program = IntProgram::parse_in(&bytes, &words, false)
            .map_err(|e| format!("refused by the loader{label}: {e}"))?;
        procedures = program.procedures().len();
    }
    Ok(procedures)
}

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1) else {
        eprintln!("usage: check_ints <dir>");
        return ExitCode::from(2);
    };
    let mut paths = Vec::new();
    if let Err(error) = programs(Path::new(&dir), &mut paths) {
        eprintln!("reading {}: {error}", Path::new(&dir).display());
        return ExitCode::from(2);
    }
    let mut failed = 0;
    println!("{:<40} {:<6} detail", "program", "result");
    for path in &paths {
        let shown = path
            .strip_prefix(&dir)
            .unwrap_or(path)
            .display()
            .to_string();
        match check(path) {
            Ok(procedures) => println!("{shown:<40} {:<6} {procedures} procedures", "pass"),
            Err(why) => {
                failed += 1;
                println!("{shown:<40} {:<6} {why}", "FAIL");
            }
        }
    }
    println!(
        "{} programs, {} pass, {failed} fail",
        paths.len(),
        paths.len() - failed
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
