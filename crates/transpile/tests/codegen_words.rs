//! The host words code generation emits are the engine's: each assembles
//! under `emit::int::Words::FALLOUT2` to a word whose Fallout 2 row
//! (`vault_vm::extensions::opcode_in`) pops as many operands and pushes as
//! the codegen table says; none is an sfall or manifest scripting word, and
//! none stands in `0x8156..=0x8183`, the overlap the engine's sfall mode
//! gives to SPEC-024b's words (where `inven_cmds` and the three
//! `reg_anim_*` words of SPEC-017 section 4.1 cannot be reached): every
//! engine run of a converted layer is in sfall mode (`--sfall`), so a word
//! there would refuse its whole program at load.

use transpile::codegen::words::ALL;
use vault_vm::WordSet;
use vault_vm::extensions::{self, PushKind};

#[test]
fn the_codegen_word_table_is_the_engines() {
    for word in ALL {
        let number = emit::int::Words::FALLOUT2
            .word_named(word.name)
            .unwrap_or_else(|| panic!("{} does not assemble under Fallout 2", word.name));
        assert!((0x80a1..0x8156).contains(&number), "{}", word.name);
        assert_eq!(
            extensions::opcode_in(&WordSet::FALLOUT2_SFALL, number).map(|s| s.name),
            Some(word.name),
            "{} is not the same word under sfall mode",
            word.name
        );
        let spec = extensions::opcode_in(&WordSet::FALLOUT2, number)
            .unwrap_or_else(|| panic!("{} has no Fallout 2 row", word.name));
        assert!(spec.registered && !spec.variable, "{}", word.name);
        assert_eq!(spec.name, word.name);
        assert_eq!(spec.operands.len(), usize::from(word.args), "{}", word.name);
        assert_eq!(spec.push != PushKind::None, word.push, "{}", word.name);
    }
}

#[test]
fn the_manifest_words_are_the_engines() {
    let words = WordSet::FALLOUT2.with_mods(true);
    for word in transpile::codegen::words::MOD {
        let number = transpile::codegen::WORDS
            .word_named(word.name)
            .unwrap_or_else(|| panic!("{} does not assemble", word.name));
        // The reader words (Revision 7), the editor word (Revision 9) and
        // the map-update request and the injury heal (Revision 12).
        assert!(
            (0x8320..=0x8322).contains(&number)
                || number == 0x830b
                || number == 0x8311
                || number == 0x8312,
            "{}",
            word.name
        );
        let spec = extensions::opcode_in(&words, number)
            .unwrap_or_else(|| panic!("{} has no row with manifest scripting", word.name));
        assert_eq!(spec.name, word.name);
        assert_eq!(spec.operands.len(), usize::from(word.args), "{}", word.name);
        assert_eq!(spec.push != PushKind::None, word.push, "{}", word.name);
    }
}
