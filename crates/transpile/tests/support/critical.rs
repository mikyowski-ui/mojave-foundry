//! A program must not run long while the engine's critical bit is set: then
//! a slice does not end after its 1,000 instructions but goes on to
//! `vault_vm`'s hard limit of 100,000, where the program has ended for good
//! (contracts 14.72). The engine's bootstrap sets the bit, and every later
//! call inherits it.

use vault_vm::IntProgram;
use vault_vm::procedure_flags::CRITICAL;

/// `critical_on` and `critical_off`, each with its second number.
const ON: [u16; 2] = [0x8002, 0x804a];
const OFF: [u16; 2] = [0x8003, 0x804b];

/// Why the critical bit could be set in one of the program's procedures;
/// `None` when its opening code, which has no jump back, clears it and
/// nothing sets it again.
pub fn critical_fault(program: &IntProgram) -> Option<String> {
    if let Some(p) = program
        .procedures()
        .iter()
        .find(|p| p.flags & CRITICAL != 0)
    {
        let name = String::from_utf8_lossy(&p.name).into_owned();
        return Some(format!("procedure {name} is critical"));
    }
    let image = program.image();
    let word = |at: usize| u16::from_be_bytes([image[at], image[at + 1]]);
    let words: Vec<(usize, u16)> = (program.code_start..image.len().saturating_sub(1))
        .filter(|at| program.boundary(*at as u32))
        .map(|at| (at, word(at)))
        .collect();
    if let Some((at, _)) = words.iter().find(|(_, w)| ON.contains(w)) {
        return Some(format!("critical_on at {at:#x}"));
    }
    let offs: Vec<usize> = (words.iter().filter(|(_, w)| OFF.contains(w)))
        .map(|(at, _)| *at)
        .collect();
    let first_body = (program.procedures().iter())
        .map(|p| p.body as usize)
        .filter(|body| *body != 0)
        .min()
        .unwrap_or(image.len());
    match offs[..] {
        [at] if at < first_body => None,
        [at] => Some(format!(
            "critical_off at {at:#x}, after the first procedure"
        )),
        [] => Some("no critical_off".to_owned()),
        _ => Some(format!("{} critical_off", offs.len())),
    }
}
