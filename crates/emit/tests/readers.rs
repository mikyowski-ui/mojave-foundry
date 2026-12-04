//! Readers in a mod layer (`[[readers]]`, SPEC-024a section 2.6): the
//! manifest row parsed back by the engine's manifest parser, the definition
//! file by the engine's reader parser, and the message file by its strict
//! message parser. Synthetic text only.

use emit::reader::{ENTRY_TEXT_BYTES, reader_files};
use emit::{
    Document, EmitError, EntryCondition, ModLayer, Reader, ReaderAction, ReaderBlock, ReaderEntry,
    ReaderStyle, SkillLock, Terminal,
};
use std::sync::Arc;
use vault_formats::mod_manifest::{MANIFEST, ModManifest, ModRegistry, ReaderRegistration};
use vault_formats::reader::{EntryAction, ReaderDefinition, ReaderKind};
use vault_formats::vfs::LocalDirProvider;
use vault_formats::{GameProfile, LayeredVfs, MsgCatalog, Vfs};

fn page(lines: &[&str]) -> ReaderAction {
    ReaderAction::Page(
        lines
            .iter()
            .map(|line| ReaderBlock::paragraph(*line))
            .collect(),
    )
}

/// A Science-locked terminal with a password and a sub-menu.
fn locked_terminal() -> Reader {
    Reader::Terminal(Terminal {
        header: vec![
            b"WELCOME TO THE TEST TERMINAL".to_vec(),
            b"Unit 7 records".to_vec(),
        ],
        footer: Some(b"Esc to log off".to_vec()),
        skill_lock: Some(SkillLock {
            skill: 12,
            modifier: -20,
        }),
        password: Some(b"swordfish".to_vec()),
        attempts: 4,
        attempts_gvar: Some(40),
        unlocked_gvar: Some(41),
        locked_text: Some(b"ACCESS RESTRICTED".to_vec()),
        lockout_text: Some(b"TERMINAL LOCKED".to_vec()),
        menu: vec![
            ReaderEntry::new(
                "logs",
                "Read the logs",
                ReaderAction::Menu(vec![
                    ReaderEntry::new("log-1", "Entry one", page(&["First log.", "Second line."])),
                    ReaderEntry::new(
                        "log-2",
                        "Entry two",
                        ReaderAction::Page(vec![
                            ReaderBlock::paragraph("Before the break."),
                            ReaderBlock::Blank,
                            ReaderBlock::PageBreak,
                            ReaderBlock::paragraph("After the break."),
                        ]),
                    ),
                ]),
            ),
            ReaderEntry {
                condition: Some(EntryCondition { gvar: 42, min: 2 }),
                ..ReaderEntry::new("door", "Open the door", ReaderAction::Unlock { result: 2 })
            },
            ReaderEntry::new(
                "alarm",
                "Silence the alarm",
                ReaderAction::SetGvar { gvar: 43, value: 0 },
            ),
            ReaderEntry::new("quit", "Log off", ReaderAction::Close),
        ],
        ..Terminal::default()
    })
}

/// A choice menu of three results and a close.
fn choice_menu() -> Reader {
    Reader::Terminal(Terminal {
        style: ReaderStyle::Paper,
        header: vec![b"Choose a reward.".to_vec()],
        menu: vec![
            ReaderEntry::new("caps", "Caps", ReaderAction::Result(1)),
            ReaderEntry::new("ammo", "Ammunition", ReaderAction::Result(2)),
            ReaderEntry::new("stims", "Stimpaks", ReaderAction::Result(3)),
            ReaderEntry::new("none", "Nothing", ReaderAction::Close),
        ],
        ..Terminal::default()
    })
}

fn text_of(catalog: &MsgCatalog, id: i32) -> &[u8] {
    &catalog
        .get(id)
        .unwrap_or_else(|| panic!("no message {id}"))
        .text
}

fn mount(dir: &std::path::Path) -> LayeredVfs {
    let base = vault_formats::vfs::MemoryMount {
        profile: GameProfile::Fallout2,
        ..vault_formats::vfs::MemoryMount::default()
    }
    .mount()
    .unwrap();
    let mounted = vault_formats::vfs::ModLayer::new(
        "mods/readers",
        Some(LocalDirProvider::mount(dir).unwrap()),
        None,
        None,
    );
    LayeredVfs::new(Arc::new(base), vec![mounted])
}

#[test]
fn a_locked_password_terminal_and_a_choice_menu_are_written_and_read_back() {
    let mut layer = ModLayer::new("readers-test", "Readers", "1.0.0").unwrap();
    let files = layer
        .register_reader("cell_console", &locked_terminal(), "English")
        .unwrap();
    assert_eq!(files.definition_path, "data/readers/cell_console.toml");
    assert_eq!(
        files.messages_path,
        "text/english/game/rdr_cell_console.msg"
    );
    layer
        .register_reader("reward", &choice_menu(), "english")
        .unwrap();

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("layer");
    layer.write(&dir).unwrap();

    // The manifest.
    let text = std::fs::read_to_string(dir.join(MANIFEST)).unwrap();
    let manifest = ModManifest::parse(&text).unwrap();
    assert_eq!(&manifest, layer.manifest());
    assert!(manifest.scripted());
    assert_eq!(
        manifest.readers,
        [
            ReaderRegistration {
                id: "cell_console".into(),
                file: "data/readers/cell_console.toml".into(),
            },
            ReaderRegistration {
                id: "reward".into(),
                file: "data/readers/reward.toml".into(),
            },
        ]
    );

    // Mounted, the registry knows both and the files are served.
    let vfs = mount(&dir);
    let registry = ModRegistry::from_vfs(&vfs).unwrap();
    assert_eq!(
        registry.reader("cell_console").unwrap().file,
        "data/readers/cell_console.toml"
    );
    assert!(registry.reader("reward").is_some());

    // The locked terminal.
    let definition = vfs.read("data/readers/cell_console.toml").unwrap();
    let definition = ReaderDefinition::parse(std::str::from_utf8(&definition).unwrap()).unwrap();
    let messages = vfs.read("text/english/game/rdr_cell_console.msg").unwrap();
    let catalog = MsgCatalog::parse_strict(&messages).unwrap();
    assert_eq!(definition.kind, ReaderKind::Terminal);
    assert_eq!(definition.messages, "rdr_cell_console.msg");
    assert_eq!(
        (definition.header, definition.header_lines),
        (100, 2),
        "header ids come first"
    );
    assert_eq!(
        text_of(&catalog, definition.header),
        b"WELCOME TO THE TEST TERMINAL"
    );
    assert_eq!(text_of(&catalog, definition.header + 1), b"Unit 7 records");
    assert_eq!(text_of(&catalog, definition.footer), b"Esc to log off");
    assert_eq!(
        (
            definition.lock_skill,
            definition.lock_modifier,
            definition.attempts,
            definition.attempts_gvar,
            definition.unlocked_gvar
        ),
        (12, -20, 4, 40, 41)
    );
    assert_eq!(text_of(&catalog, definition.password), b"swordfish");
    assert_eq!(
        text_of(&catalog, definition.locked_text),
        b"ACCESS RESTRICTED"
    );
    assert_eq!(
        text_of(&catalog, definition.lockout_text),
        b"TERMINAL LOCKED"
    );
    let ids: Vec<(&str, &str)> = definition
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry.menu.as_str()))
        .collect();
    assert_eq!(
        ids,
        [
            ("logs", ""),
            ("log-1", "logs"),
            ("log-2", "logs"),
            ("door", ""),
            ("alarm", ""),
            ("quit", ""),
        ]
    );
    let entry = |id: &str| definition.entry_by_id(id).unwrap();
    assert_eq!(entry("logs").action, EntryAction::Menu);
    assert_eq!(text_of(&catalog, entry("logs").text), b"Read the logs");
    assert_eq!(entry("door").action, EntryAction::Unlock { result: 2 });
    assert_eq!(
        (entry("door").condition_gvar, entry("door").condition_min),
        (42, 2)
    );
    assert_eq!(
        entry("alarm").action,
        EntryAction::SetGvar { gvar: 43, value: 0 }
    );
    assert_eq!(entry("quit").action, EntryAction::Close);
    let EntryAction::Page { first } = entry("log-2").action else {
        panic!("log-2 is a page");
    };
    let body: Vec<&[u8]> = (first..first + 5).map(|id| text_of(&catalog, id)).collect();
    assert_eq!(
        body,
        [
            b"Before the break.".as_slice(),
            b"**END-PAR**",
            b"**END-PAGE**",
            b"After the break.",
            b"**END-DISK**",
        ]
    );
    let EntryAction::Page { first } = entry("log-1").action else {
        panic!("log-1 is a page");
    };
    assert_eq!(text_of(&catalog, first + 2), b"**END-DISK**");
    assert_eq!(definition.menu_entries("logs").count(), 2);
    assert_eq!(definition.menu_entries("").count(), 4);
    assert_eq!(
        definition
            .globals()
            .iter()
            .map(|(_, global)| *global)
            .collect::<Vec<_>>(),
        [40, 41, 42, 43]
    );

    // The choice menu: its definition is pinned byte for byte.
    let reward = vfs.read("data/readers/reward.toml").unwrap();
    assert_eq!(
        std::str::from_utf8(&reward).unwrap(),
        "# Reader reward (SPEC-024a section 2.6).
kind = \"terminal\"
messages = \"rdr_reward.msg\"
style = \"paper\"
header = 100
header_lines = 1
attempts = 3

[[entry]]
id = \"caps\"
text = 101
action = \"result\"
result = 1

[[entry]]
id = \"ammo\"
text = 102
action = \"result\"
result = 2

[[entry]]
id = \"stims\"
text = 103
action = \"result\"
result = 3

[[entry]]
id = \"none\"
text = 104
action = \"close\"
"
    );
    let definition = ReaderDefinition::parse(std::str::from_utf8(&reward).unwrap()).unwrap();
    let results: Vec<EntryAction> = definition
        .entries
        .iter()
        .map(|entry| entry.action)
        .collect();
    assert_eq!(
        results,
        [
            EntryAction::Result { result: 1 },
            EntryAction::Result { result: 2 },
            EntryAction::Result { result: 3 },
            EntryAction::Close,
        ]
    );
    assert_eq!(
        vfs.read("text/english/game/rdr_reward.msg").unwrap(),
        b"{100}{}{Choose a reward.}\n{101}{}{Caps}\n{102}{}{Ammunition}\n\
          {103}{}{Stimpaks}\n{104}{}{Nothing}\n"
    );

    // Byte-deterministic: the same layer writes the same folder.
    let mut again = ModLayer::new("readers-test", "Readers", "1.0.0").unwrap();
    again
        .register_reader("cell_console", &locked_terminal(), "english")
        .unwrap();
    again
        .register_reader("reward", &choice_menu(), "english")
        .unwrap();
    assert_eq!(again.files(), layer.files());
    assert_eq!(again.manifest_text().unwrap(), text);
}

#[test]
fn a_document_writes_its_title_body_and_copy_global() {
    let document = Reader::Document(Document {
        title: b"Field notes".to_vec(),
        body: vec![
            ReaderBlock::paragraph("Day one."),
            ReaderBlock::Blank,
            ReaderBlock::paragraph(vec![b'x'; 200]),
        ],
        copy_gvar: Some(7),
        ..Document::default()
    });
    let files = reader_files("notes", &document, "english").unwrap();
    let definition = ReaderDefinition::parse(&files.definition).unwrap();
    assert_eq!(definition.kind, ReaderKind::Document);
    assert_eq!(
        (definition.title, definition.first, definition.copy_gvar),
        (100, 101, 7)
    );
    let catalog = MsgCatalog::parse_strict(&files.messages).unwrap();
    assert_eq!(text_of(&catalog, 100), b"Field notes");
    assert_eq!(text_of(&catalog, 102), b"**END-PAR**");
    assert_eq!(text_of(&catalog, 104), b"**END-DISK**");
    assert_eq!(catalog.entries().len(), 5);
}

#[test]
fn a_layer_without_readers_is_unchanged() {
    let layer = ModLayer::new("plain", "Plain", "1.0.0").unwrap();
    let text = layer.manifest_text().unwrap();
    assert!(!text.contains("readers"));
    assert!(!layer.manifest().scripted());
    assert!(layer.files().is_empty());
}

fn refused(id: &str, reader: &Reader) -> String {
    match reader_files(id, reader, "english") {
        Err(EmitError::Reader { message, .. }) => message,
        other => panic!("{id}: {other:?}"),
    }
}

fn terminal_with(change: impl FnOnce(&mut Terminal)) -> Reader {
    let Reader::Terminal(mut terminal) = locked_terminal() else {
        unreachable!()
    };
    change(&mut terminal);
    Reader::Terminal(terminal)
}

#[test]
fn what_the_engine_would_refuse_or_cut_is_refused() {
    assert!(refused("Bad Id", &choice_menu()).contains("reader id"));
    assert!(refused("x", &terminal_with(|t| t.attempts_gvar = None)).contains("attempts"));
    assert!(refused("x", &terminal_with(|t| t.attempts = 0)).contains("attempts"));
    assert!(refused("x", &terminal_with(|t| t.attempts = 100)).contains("attempts"));
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.skill_lock = Some(SkillLock {
                skill: 18,
                modifier: 0
            }))
        )
        .contains("skill 18")
    );
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.password = Some(b"seventeen bytes!!".to_vec()))
        )
        .contains("password")
    );
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.password = Some(b"tab\t".to_vec()))
        )
        .contains("password")
    );
    assert!(refused("x", &terminal_with(|t| t.password = Some(Vec::new()))).contains("password"));
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.menu[0].text = vec![b'a'; ENTRY_TEXT_BYTES + 1])
        )
        .contains("at most 60")
    );
    assert!(refused("x", &terminal_with(|t| t.menu[1].id = "logs".into())).contains("two entries"));
    assert!(refused("x", &terminal_with(|t| t.menu[1].id = "Door".into())).contains("entry id"));
    assert!(
        refused(
            "x",
            &terminal_with(|t| {
                let extra = t.menu[3].clone();
                for n in 0..6 {
                    t.menu.push(ReaderEntry {
                        id: format!("extra{n}"),
                        ..extra.clone()
                    });
                }
            })
        )
        .contains("at most 9")
    );
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.menu[0].action = ReaderAction::Menu(Vec::new()))
        )
        .contains("no entries")
    );
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.menu[3].action = page(&["**END-DISK**"]))
        )
        .contains("marker")
    );
    assert!(refused("x", &terminal_with(|t| t.menu[3].action = page(&[""]))).contains("empty"));
    assert!(
        refused("x", &terminal_with(|t| t.header[0] = b"a}b".to_vec()))
            .contains("cannot be carried")
    );
    assert!(
        refused("x", &terminal_with(|t| t.header[0] = b"a\rb".to_vec()))
            .contains("cannot be carried")
    );
    // Thirteen rows of header: one paragraph of 12 full rows, then one more.
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.header = vec![vec![b'h'; 64 * 12], b"more".to_vec()])
        )
        .contains("13 rows")
    );
    assert!(refused("x", &terminal_with(|t| t.footer = Some(vec![b'f'; 65]))).contains("footer"));
    assert!(
        refused(
            "x",
            &terminal_with(|t| t.menu[1].condition = Some(EntryCondition {
                gvar: u32::MAX,
                min: 1
            }))
        )
        .contains("above")
    );
    let long_body = Reader::Document(Document {
        body: vec![ReaderBlock::Blank; 500],
        ..Document::default()
    });
    assert!(refused("x", &long_body).contains("500"));
    assert!(matches!(
        reader_files("x", &choice_menu(), "eng/lish"),
        Err(EmitError::Reader { .. })
    ));

    // A second registration of one id, or a clashing file, leaves the
    // layer unchanged.
    let mut layer = ModLayer::new("readers-test", "Readers", "1.0.0").unwrap();
    layer
        .register_reader("reward", &choice_menu(), "english")
        .unwrap();
    let before = (layer.manifest().clone(), layer.files().clone());
    assert!(
        layer
            .register_reader("reward", &choice_menu(), "english")
            .is_err()
    );
    layer
        .insert("text/english/game/rdr_other.msg", b"{1}{}{x}\n".to_vec())
        .unwrap();
    let with_msg = layer.files().clone();
    assert!(
        layer
            .register_reader("other", &choice_menu(), "english")
            .is_err()
    );
    assert_eq!(layer.manifest(), &before.0);
    assert_eq!(layer.files(), &with_msg);
    assert_eq!(with_msg.len(), before.1.len() + 1);

    // A definition replaced by something the engine refuses stops the write.
    layer
        .insert("data/readers/reward.toml", b"kind = \"poster\"\n".to_vec())
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    assert!(matches!(
        layer.write(&temp.path().join("out")),
        Err(EmitError::Reader { .. })
    ));
}
