//! The test-story state probe (`emit::probe`) against the pinned engine's
//! loader and stack model (`vault-vm`, a dev-dependency).

use emit::probe::{ProbeSpec, SkillSet, probe_program};
use vault_vm::stack_check::{self, Table};
use vault_vm::{IntProgram, WordSet};

fn words() -> WordSet {
    WordSet::FALLOUT2.with_mods(true)
}

#[test]
fn the_probe_loads_and_the_stack_model_finds_nothing() {
    for spec in [
        ProbeSpec::default(),
        ProbeSpec {
            globals: vec![0, 1, 2457],
            items: vec![41, 0x0000_0300],
            skills: vec![12, 0],
            sets: vec![
                Vec::new(),
                vec![
                    SkillSet {
                        skill: 12,
                        value: 100,
                    },
                    SkillSet { skill: 9, value: 5 },
                ],
            ],
        },
    ] {
        let bytes = probe_program(&spec).unwrap();
        let program = IntProgram::parse_in(&bytes, &words(), false).unwrap();
        let names: Vec<&[u8]> = program
            .procedures()
            .iter()
            .map(|p| p.name.as_slice())
            .collect();
        assert_eq!(names, [b"root".as_slice(), b"start", b"on_key"]);
        let findings = stack_check::check("probe.int", &program, &Table::new(words()), &[]);
        assert!(findings.is_empty(), "{findings:?}");
    }
}
