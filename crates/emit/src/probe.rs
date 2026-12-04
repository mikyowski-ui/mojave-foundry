//! The state probe of a scripted test run (`mojave-convert test-story`): a
//! manifest-scripting program (SPEC-024a) on the key-press hook that, on
//! each press of [`PROBE_KEY`], first applies that press's group of skill
//! settings (each skill below its value raised to it), then writes what a
//! test asserts on to the mod log, one line
//! per value:
//!
//! ```text
//! probe <n> begin
//! set <n> <skill> <value before> <value after>
//! map <n> <map number> <elevation> <hex>
//! g <n> <global index> <value>
//! p <n> <item PID> <count carried>
//! s <n> <skill> <value>
//! probe <n> end
//! ```
//!
//! `n` counts the presses from 1. The engine sends every mod log line to
//! its debug log (`RUST_LOG=vault_debug=debug`), prefixed with the layer's
//! id. The program reads only the player and the campaign globals and
//! changes nothing but the skills it is told to set; it hands the key on
//! unchanged.

use std::fmt::Write as _;

use crate::int::{AsmError, Words, assemble};

/// The physical key a test presses for a probe (its DirectX scan code is
/// [`PROBE_SCAN`]): F8, which no game action takes.
pub const PROBE_KEY: &str = "F8";
/// F8's scan code, as the key-press hook gets it.
pub const PROBE_SCAN: i32 = 66;
/// The procedure the manifest's `[[hooks]]` row names.
pub const PROCEDURE: &str = "on_key";
/// The hook point it joins.
pub const HOOK_POINT: &str = "HOOK_KEYPRESS";
/// The most values one probe may read (a bound on the program's size).
pub const MAX_VALUES: usize = 4096;

/// One skill to raise before a probe reads: a skill below `value` is
/// raised to it; one at or above it is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillSet {
    /// The Fallout 2 skill number, 0 to 17.
    pub skill: u32,
    /// The skill value wanted.
    pub value: i32,
}

/// What every probe reads, and the skill settings per press.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeSpec {
    /// Campaign global indices.
    pub globals: Vec<u32>,
    /// Item PIDs counted in the player's inventory.
    pub items: Vec<u32>,
    /// Skill numbers read.
    pub skills: Vec<u32>,
    /// Per press (the first press is index 0), the skills set before it
    /// reads; presses past the list set nothing.
    pub sets: Vec<Vec<SkillSet>>,
}

/// The program's source text (the assembler format of [`crate::int`]).
pub fn probe_source(spec: &ProbeSpec) -> Result<String, AsmError> {
    let values = spec.globals.len()
        + spec.items.len()
        + spec.skills.len()
        + spec.sets.iter().map(Vec::len).sum::<usize>();
    if values > MAX_VALUES {
        return Err(AsmError {
            line: 0,
            message: format!("{values} probe values; at most {MAX_VALUES}"),
        });
    }
    if let Some(bad) = spec
        .skills
        .iter()
        .copied()
        .chain(spec.sets.iter().flatten().map(|s| s.skill))
        .find(|s| *s > 17)
    {
        return Err(AsmError {
            line: 0,
            message: format!("skill {bad} is not a Fallout 2 skill (0 to 17)"),
        });
    }
    let mut s = String::new();
    let _ = writeln!(s, "; test-story state probe");
    let _ = writeln!(s, ".procedure root body=start");
    let _ = writeln!(s, ".procedure start");
    let _ = writeln!(s, ".procedure {PROCEDURE}");
    for (label, text) in [
        ("l_probe", "probe "),
        ("l_begin", " begin"),
        ("l_end", " end"),
        ("l_map", "map "),
        ("l_g", "g "),
        ("l_p", "p "),
        ("l_s", "s "),
        ("l_set", "set "),
        ("l_sp", " "),
    ] {
        let _ = writeln!(s, ".literal {label} \"{text}\"");
    }
    let _ = writeln!(s, ".entry init");
    let _ = writeln!(s, "init:");
    let _ = writeln!(s, "    global_area");
    // Program variable 0: presses so far.
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    critical_off");
    let _ = writeln!(s, "    push.a start");
    let _ = writeln!(s, "    jmp");
    // start: nothing to do.
    let _ = writeln!(s, "start:");
    let _ = writeln!(s, "    frame");
    epilogue(&mut s);
    // on_key: the hook's arguments (pressed, scan code, virtual key) are
    // read with mod_get_hook_arg.
    let _ = writeln!(s, "{PROCEDURE}:");
    let _ = writeln!(s, "    frame");
    // Only a press of the probe key.
    let _ = writeln!(s, "    push.a done");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    push.i {PROBE_SCAN}");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    and");
    let _ = writeln!(s, "    bz");
    // presses += 1
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    store_global");
    // "probe <n> begin"
    log_line(&mut s, &["l_probe"], &["n"], Some("l_begin"));
    // The skill settings of this press.
    for (k, group) in spec.sets.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_set_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for (j, set) in group.iter().enumerate() {
            // set <n> <skill> <before> <after>, with the change between.
            let _ = writeln!(s, "    push.s l_set");
            push_n(&mut s);
            let _ = writeln!(s, "    add");
            sep_int(&mut s, &format!("    push.i {}", set.skill));
            sep_int(&mut s, &skill_of(set.skill));
            // Only a skill below the value is raised (critter_mod_skill
            // does not lower one): critter_mod_skill(dude, skill, value -
            // has_skill(dude, skill)).
            let kept = format!("kept_{k}_{j}");
            let _ = writeln!(s, "    push.a {kept}");
            let _ = writeln!(s, "{}", skill_of(set.skill));
            let _ = writeln!(s, "    push.i {}", set.value);
            let _ = writeln!(s, "    lt");
            let _ = writeln!(s, "    bz");
            let _ = writeln!(s, "    dude_obj");
            let _ = writeln!(s, "    push.i {}", set.skill);
            let _ = writeln!(s, "    push.i {}", set.value);
            let _ = writeln!(s, "{}", skill_of(set.skill));
            let _ = writeln!(s, "    sub");
            let _ = writeln!(s, "    critter_mod_skill");
            let _ = writeln!(s, "    pop");
            let _ = writeln!(s, "{kept}:");
            sep_int(&mut s, &skill_of(set.skill));
            let _ = writeln!(s, "    mod_log");
        }
        let _ = writeln!(s, "{skip}:");
    }
    // map <n> <map> <elevation> <hex>
    let _ = writeln!(s, "    push.s l_map");
    push_n(&mut s);
    let _ = writeln!(s, "    add");
    sep_int(&mut s, "    cur_map_index");
    sep_int(&mut s, "    dude_obj\n    elevation");
    sep_int(&mut s, "    dude_obj\n    tile_num");
    let _ = writeln!(s, "    mod_log");
    for g in &spec.globals {
        value_line(
            &mut s,
            "l_g",
            *g,
            &format!("    push.i {g}\n    global_var"),
        );
    }
    for pid in &spec.items {
        value_line(
            &mut s,
            "l_p",
            *pid,
            &format!("    dude_obj\n    push.i {pid}\n    obj_is_carrying_obj_pid"),
        );
    }
    for skill in &spec.skills {
        value_line(&mut s, "l_s", *skill, &skill_of(*skill));
    }
    log_line(&mut s, &["l_probe"], &["n"], Some("l_end"));
    let _ = writeln!(s, "done:");
    epilogue(&mut s);
    Ok(s)
}

/// `has_skill(dude_obj, skill)`, as lines.
fn skill_of(skill: u32) -> String {
    format!("    dude_obj\n    push.i {skill}\n    has_skill")
}

/// Pushes the press count.
fn push_n(s: &mut String) {
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    fetch_global");
}

/// Appends `" " + <value>` to the text on top; `value` pushes one integer.
fn sep_int(s: &mut String, value: &str) {
    let _ = writeln!(s, "    push.s l_sp");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "{value}");
    let _ = writeln!(s, "    add");
}

/// `<prefix><n> <key> <value>` to the log.
fn value_line(s: &mut String, prefix: &str, key: u32, value: &str) {
    let _ = writeln!(s, "    push.s {prefix}");
    push_n(s);
    let _ = writeln!(s, "    add");
    sep_int(s, &format!("    push.i {key}"));
    sep_int(s, value);
    let _ = writeln!(s, "    mod_log");
}

/// `<literal>n<suffix>` to the log.
fn log_line(s: &mut String, literals: &[&str], _values: &[&str], suffix: Option<&str>) {
    for (k, l) in literals.iter().enumerate() {
        let _ = writeln!(s, "    push.s {l}");
        if k > 0 {
            let _ = writeln!(s, "    add");
        }
    }
    push_n(s);
    let _ = writeln!(s, "    add");
    if let Some(suffix) = suffix {
        let _ = writeln!(s, "    push.s {suffix}");
        let _ = writeln!(s, "    add");
    }
    let _ = writeln!(s, "    mod_log");
}

/// The one epilogue: a placeholder result, then the frame unwound.
fn epilogue(s: &mut String) {
    for word in [
        "push.i 0",
        "v_to_r",
        "drop_frame",
        "r_to_v",
        "restore_base",
        "ret",
    ] {
        let _ = writeln!(s, "    {word}");
    }
}

/// The program's bytes, for the Fallout 2 words with manifest scripting.
pub fn probe_program(spec: &ProbeSpec) -> Result<Vec<u8>, AsmError> {
    assemble(&probe_source(spec)?, &Words::FALLOUT2.with_mods(true))
}

/// One parsed probe log line (the text after the layer id and `: `).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeLine {
    Begin(u32),
    End(u32),
    Set {
        press: u32,
        skill: u32,
        before: i32,
        after: i32,
    },
    Map {
        press: u32,
        map: i32,
        elevation: i32,
        hex: i32,
    },
    Global {
        press: u32,
        index: u32,
        value: i32,
    },
    Item {
        press: u32,
        pid: u32,
        count: i32,
    },
    Skill {
        press: u32,
        skill: u32,
        value: i32,
    },
}

/// Reads one probe log line; `None` for any other text.
pub fn parse_line(text: &str) -> Option<ProbeLine> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let int = |k: usize| words.get(k)?.parse::<i64>().ok();
    let i32_at = |k: usize| int(k).and_then(|v| i32::try_from(v).ok());
    let u32_at = |k: usize| int(k).and_then(|v| u32::try_from(v).ok());
    match (words.first().copied(), words.len()) {
        (Some("probe"), 3) if words[2] == "begin" => Some(ProbeLine::Begin(u32_at(1)?)),
        (Some("probe"), 3) if words[2] == "end" => Some(ProbeLine::End(u32_at(1)?)),
        (Some("set"), 5) => Some(ProbeLine::Set {
            press: u32_at(1)?,
            skill: u32_at(2)?,
            before: i32_at(3)?,
            after: i32_at(4)?,
        }),
        (Some("map"), 5) => Some(ProbeLine::Map {
            press: u32_at(1)?,
            map: i32_at(2)?,
            elevation: i32_at(3)?,
            hex: i32_at(4)?,
        }),
        (Some("g"), 4) => Some(ProbeLine::Global {
            press: u32_at(1)?,
            index: u32_at(2)?,
            value: i32_at(3)?,
        }),
        (Some("p"), 4) => Some(ProbeLine::Item {
            press: u32_at(1)?,
            pid: u32_at(2)?,
            count: i32_at(3)?,
        }),
        (Some("s"), 4) => Some(ProbeLine::Skill {
            press: u32_at(1)?,
            skill: u32_at(2)?,
            value: i32_at(3)?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_assembles_and_its_lines_parse() {
        let spec = ProbeSpec {
            globals: vec![3, 700],
            items: vec![41],
            skills: vec![12],
            sets: vec![vec![SkillSet {
                skill: 12,
                value: 100,
            }]],
        };
        let bytes = probe_program(&spec).unwrap();
        assert!(bytes.len() > 100);
        assert_eq!(bytes, probe_program(&spec).unwrap());
        assert_eq!(parse_line("probe 2 begin"), Some(ProbeLine::Begin(2)));
        assert_eq!(
            parse_line("g 1 700 -5"),
            Some(ProbeLine::Global {
                press: 1,
                index: 700,
                value: -5
            })
        );
        assert_eq!(parse_line("probe x begin"), None);
        assert_eq!(parse_line("hello"), None);
    }

    #[test]
    fn bad_skills_are_refused() {
        let spec = ProbeSpec {
            skills: vec![18],
            ..ProbeSpec::default()
        };
        assert!(probe_source(&spec).is_err());
    }
}
