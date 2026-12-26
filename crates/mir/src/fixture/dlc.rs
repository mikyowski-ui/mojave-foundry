//! Two synthetic add-on masters for [`super::mini_town`]: a load order of
//! three plugins whose add-ons both name the town's master alone, as every
//! DLC of both games does. Everything in it is invented.
//!
//! - **Add-on A** (load index 1) adds an item, a script and an interior cell
//!   holding a reference to its item and one to a base static.
//! - **Add-on B** (load index 2) overrides the town's tin can (a new name
//!   and value), adds an item under the same local id as A's (so the two
//!   differ only by the plugin that owns them: an id whose high byte is 1
//!   means A in A's records and B in B's), places a reference to its item
//!   in the town's cell (0, 0) (overriding the worldspace and the cell
//!   records, as an add-on must to file a reference there), and adds a
//!   quest whose stage result script names its own item and the base tin
//!   can, with a quest condition on its own global.
//!
//! [`spliced_topic`] is a second, smaller load order of its own: a base
//! master with one topic of two infos, and an add-on that adds infos to
//! that topic, each naming its previous info.
//!
//! [`talking_console`] is one master with a talking activator (`TACT`) that
//! speaks, and no actor at all.

use std::fs;
use std::path::Path;

use fnv_esm::fixture::{CellSpec, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, Comparison, Condition, FormId, Global, GlobalType, Info, MiscItem, PlacedKind, PlacedRef,
    Quest, QuestLogEntry, QuestStage, RawRecord, Response, Script, ScriptBody, ScriptReference,
    Static, Topic, World,
};

use super::{MiniTown, PLUGIN, WORLDSPACE};
use crate::extract::ExtractOptions;
use crate::model::{RawStore, Slice};
use crate::paths::FormKey;

/// Add-on A's file name.
pub const DLC_A: &str = "TownAddOnA.esm";
/// Add-on B's file name.
pub const DLC_B: &str = "TownAddOnB.esm";
/// Add-on A's interior cell's editor id.
pub const DLC_A_INTERIOR: &str = "AddOnAVault";

/// The town's forms the add-ons name (the town's own ids, master index 0
/// in an add-on).
const TOWN_WORLD: u32 = 0x800;
const TOWN_CELL_00: u32 = 0x814;
const TOWN_SIGN: u32 = 0x853;
const TOWN_TIN_CAN: u32 = 0x85A;
const TOWN_DEPUTY: u32 = 0x887;

/// The condition function `GetItemCount`.
const GET_ITEM_COUNT: u32 = 47;

/// An add-on's own form: master index 1 (one past its one master).
const fn own(local: u32) -> u32 {
    0x0100_0000 | local
}

const COIN: u32 = 0xA00;
const A_SCRIPT: u32 = 0xA01;
const A_VAULT: u32 = 0xA10;
const A_COIN_REF: u32 = 0xA11;
const A_SIGN_REF: u32 = 0xA12;
const A_GUARD_REF: u32 = 0xA13;
const B_COIN_REF: u32 = 0xB00;
const B_QUEST: u32 = 0xB01;
const B_GLOBAL: u32 = 0xB02;
const B_PILLAR: u32 = 0xB03;

/// What [`town_add_ons`] wrote, and the forms a test looks at.
#[derive(Debug, Clone, PartialEq)]
pub struct TownAddOns {
    /// The load order: the town's master, add-on A, add-on B.
    pub plugins: Vec<String>,
    /// The tin can: the town's record, overridden by B.
    pub tin_can: FormKey,
    /// The tin can's name and value after B's override.
    pub tin_can_override: (&'static str, i32),
    /// A's item (`townaddona.esm:000a00`).
    pub coin_a: FormKey,
    /// B's item, the same local id as A's.
    pub coin_b: FormKey,
    /// A's script.
    pub script_a: FormKey,
    /// A's interior cell.
    pub vault_a: FormKey,
    /// A's reference to its coin, in its vault.
    pub coin_a_ref: FormKey,
    /// A's reference to the town's sign, in its vault.
    pub sign_a_ref: FormKey,
    /// A's persistent reference to the town's deputy, in its vault.
    pub guard_a_ref: FormKey,
    /// B's reference to its coin, in the town's cell (0, 0).
    pub coin_b_ref: FormKey,
    /// B's quest.
    pub quest_b: FormKey,
    /// B's global, which its quest's condition compares with.
    pub global_b: FormKey,
    /// B's static, never placed.
    pub pillar_b: FormKey,
}

/// Writes add-ons A and B beside the town's master in `town`'s data
/// directory and returns the three-plugin load order with the forms.
///
/// # Panics
///
/// When a file cannot be written.
pub fn town_add_ons(town: &MiniTown) -> TownAddOns {
    write(&town.data_dir, DLC_A, &add_on_a());
    write(&town.data_dir, DLC_B, &add_on_b());
    let a = |local: u32| FormKey::new(DLC_A, local);
    let b = |local: u32| FormKey::new(DLC_B, local);
    TownAddOns {
        plugins: vec![PLUGIN.to_owned(), DLC_A.to_owned(), DLC_B.to_owned()],
        tin_can: FormKey::new(PLUGIN, TOWN_TIN_CAN),
        tin_can_override: ("Tin Can (Add-on B)", 7),
        coin_a: a(COIN),
        coin_b: b(COIN),
        script_a: a(A_SCRIPT),
        vault_a: a(A_VAULT),
        coin_a_ref: a(A_COIN_REF),
        guard_a_ref: a(A_GUARD_REF),
        sign_a_ref: a(A_SIGN_REF),
        coin_b_ref: b(B_COIN_REF),
        quest_b: b(B_QUEST),
        global_b: b(B_GLOBAL),
        pillar_b: b(B_PILLAR),
    }
}

fn write(dir: &Path, name: &str, bytes: &[u8]) {
    fs::write(dir.join(name), bytes).expect("write an add-on plugin");
}

fn header(plugin: &mut PluginBuilder) {
    plugin
        .master_file(true)
        .author("mojave-foundry fixture")
        .master(PLUGIN);
}

fn add_on_a() -> Vec<u8> {
    let mut plugin = PluginBuilder::new();
    header(&mut plugin);
    plugin.add(MiscItem::new(
        own(COIN),
        "AddOnACoin",
        "Add-on A Coin",
        "addona\\coin.nif",
        3,
        0.1,
    ));
    let mut script = Script::new(
        own(A_SCRIPT),
        "AddOnAScript",
        "scn AddOnAScript\n\nbegin OnActivate\n  player.AddItem AddOnACoin 1\nend\n",
    );
    script.body.references = vec![ScriptReference::Form(FormId(own(COIN)))];
    plugin.add(script);
    plugin.interior(
        CellSpec::new(Cell::interior(own(A_VAULT), DLC_A_INTERIOR))
            .with_persistent(
                PlacedRef::new(
                    PlacedKind::Npc,
                    own(A_GUARD_REF),
                    TOWN_DEPUTY,
                    [40.0, 40.0, 0.0],
                    [0.0; 3],
                )
                .persistent(),
            )
            .with_temporary(PlacedRef::new(
                PlacedKind::Object,
                own(A_COIN_REF),
                own(COIN),
                [100.0, 0.0, 0.0],
                [0.0; 3],
            ))
            .with_temporary(PlacedRef::new(
                PlacedKind::Object,
                own(A_SIGN_REF),
                TOWN_SIGN,
                [0.0, 100.0, 0.0],
                [0.0; 3],
            )),
    );
    plugin.build()
}

fn add_on_b() -> Vec<u8> {
    let mut plugin = PluginBuilder::new();
    header(&mut plugin);
    // The override keeps the town's editor id and model.
    plugin.add(MiscItem::new(
        TOWN_TIN_CAN,
        "MTTinCan",
        "Tin Can (Add-on B)",
        "minitown\\tincan.nif",
        7,
        0.5,
    ));
    plugin.add(MiscItem::new(
        own(COIN),
        "AddOnBCoin",
        "Add-on B Coin",
        "addonb\\coin.nif",
        9,
        0.1,
    ));
    plugin.add(Static::new(
        own(B_PILLAR),
        "AddOnBPillar",
        "addonb\\pillar.nif",
    ));
    plugin.add(Global::new(
        own(B_GLOBAL),
        "AddOnBReady",
        GlobalType::Short,
        1.0,
    ));
    let mut quest = Quest::new(own(B_QUEST), "AddOnBQuest", "The Add-on");
    let mut entry = QuestLogEntry::new("The add-on began.");
    entry.script =
        ScriptBody::from_source("player.AddItem AddOnBCoin 1\nplayer.RemoveItem MTTinCan 1");
    entry.script.references = vec![
        ScriptReference::Form(FormId(own(COIN))),
        ScriptReference::Form(FormId(TOWN_TIN_CAN)),
    ];
    quest.stages = vec![QuestStage {
        index: 10,
        entries: vec![entry],
    }];
    // GetItemCount AddOnBCoin >= AddOnBReady: a raw form id in a
    // parameter and a global, both the add-on's own.
    quest.conditions = vec![
        Condition::global(GET_ITEM_COUNT, Comparison::GreaterOrEqual, own(B_GLOBAL))
            .with_params(own(COIN), 0),
    ];
    plugin.add(quest);
    // A reference filed in the town's cell (0, 0): the add-on carries the
    // worldspace and the cell records, as it must.
    let mut cell = Cell::exterior(TOWN_CELL_00, 0, 0);
    cell.common.editor_id = Some("MTCell11".to_owned());
    let world = WorldSpec::new(World::new(TOWN_WORLD, WORLDSPACE)).with_cell(
        CellSpec::new(cell).with_temporary(PlacedRef::new(
            PlacedKind::Object,
            own(B_COIN_REF),
            own(COIN),
            [1500.0, 1500.0, 0.0],
            [0.0; 3],
        )),
    );
    plugin.world(world);
    plugin.build()
}

/// [`spliced_topic`]'s base master.
pub const TOPIC_BASE: &str = "TopicBase.esm";
/// [`spliced_topic`]'s add-on, whose one master is [`TOPIC_BASE`].
pub const TOPIC_ADD_ON: &str = "TopicAddOn.esm";

const T_WORLD: u32 = 0x800;
const T_CELL: u32 = 0x801;
const T_QUEST: u32 = 0x810;
const T_TOPIC: u32 = 0x811;
const T_FIRST: u32 = 0x812;
const T_SECOND: u32 = 0x813;

/// What [`spliced_topic`] wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct SplicedTopic {
    /// Extract options for the two plugins (a one-cell slice of the base's
    /// worldspace).
    pub options: ExtractOptions,
    /// The topic.
    pub topic: FormKey,
    /// The topic's infos in the order a reader must give them: the base's
    /// first info; the add-on's chain after it (its first added info,
    /// then the one naming that, then a second one naming the base's first
    /// info, in the add-on's file order); the base's second info; then the
    /// add-on's info with no previous info, and its two infos that name
    /// each other, in file order.
    pub expected: Vec<FormKey>,
    /// The same infos, base master alone: its two, in file order.
    pub expected_base: Vec<FormKey>,
}

/// Writes [`TOPIC_BASE`] and [`TOPIC_ADD_ON`] into `dir/Data` and returns
/// the extract options and the expected info order.
///
/// # Panics
///
/// When a file cannot be written.
pub fn spliced_topic(dir: &Path, out: &Path) -> SplicedTopic {
    let data = dir.join("Data");
    fs::create_dir_all(&data).expect("create the data directory");
    let info = |id: u32, previous: Option<u32>, text: &str| {
        let mut info = Info::new(id, T_QUEST, vec![Response::new(1, text)]);
        info.topic = Some(FormId(T_TOPIC));
        info.previous_info = previous.map(FormId);
        info
    };
    let topic = || Topic::new(T_TOPIC, "SpliceTopic", "Hello", T_QUEST);

    let mut base = PluginBuilder::new();
    base.master_file(true).author("mojave-foundry fixture");
    base.add(Quest::new(T_QUEST, "SpliceQuest", "Splice"));
    base.topic(
        topic(),
        vec![
            info(T_FIRST, None, "First."),
            info(T_SECOND, Some(T_FIRST), "Second."),
        ],
    );
    base.world(
        WorldSpec::new(World::new(T_WORLD, "SpliceWorld"))
            .with_cell(CellSpec::new(Cell::exterior(T_CELL, 0, 0))),
    );
    write(&data, TOPIC_BASE, &base.build());

    // The add-on's infos, in its file order.
    const CHAIN_1: u32 = 0xC00;
    const CHAIN_2: u32 = 0xC01;
    const ALSO_FIRST: u32 = 0xC02;
    const LOOSE: u32 = 0xC03;
    const CYCLE_1: u32 = 0xC04;
    const CYCLE_2: u32 = 0xC05;
    const ABSENT: u32 = 0xCFF;
    let mut add_on = PluginBuilder::new();
    add_on
        .master_file(true)
        .author("mojave-foundry fixture")
        .master(TOPIC_BASE);
    add_on.topic(
        topic(),
        vec![
            info(own(CHAIN_1), Some(T_FIRST), "Added after the first."),
            info(own(CHAIN_2), Some(own(CHAIN_1)), "Added after that."),
            info(own(ALSO_FIRST), Some(T_FIRST), "Also after the first."),
            info(
                own(LOOSE),
                Some(own(ABSENT)),
                "Its previous info is absent.",
            ),
            info(own(CYCLE_1), Some(own(CYCLE_2)), "A cycle, one."),
            info(own(CYCLE_2), Some(own(CYCLE_1)), "A cycle, two."),
        ],
    );
    write(&data, TOPIC_ADD_ON, &add_on.build());

    let b = |id: u32| FormKey::new(TOPIC_BASE, id);
    let a = |id: u32| FormKey::new(TOPIC_ADD_ON, id);
    SplicedTopic {
        options: ExtractOptions {
            data_dir: data,
            plugins: vec![TOPIC_BASE.to_owned(), TOPIC_ADD_ON.to_owned()],
            out: out.to_path_buf(),
            slice: Slice {
                name: "spliced topic".to_owned(),
                worldspace: "SpliceWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: RawStore::All,
        },
        topic: b(T_TOPIC),
        expected: vec![
            b(T_FIRST),
            a(CHAIN_1),
            a(CHAIN_2),
            a(ALSO_FIRST),
            b(T_SECOND),
            a(LOOSE),
            a(CYCLE_1),
            a(CYCLE_2),
        ],
        expected_base: vec![b(T_FIRST), b(T_SECOND)],
    }
}

/// [`talking_console`]'s master.
pub const CONSOLE_PLUGIN: &str = "TalkingConsole.esm";

const C_WORLD: u32 = 0x800;
const C_CELL: u32 = 0x801;
const C_ROOM: u32 = 0x802;
const C_QUEST: u32 = 0x810;
const C_GREETING: u32 = 0x811;
const C_TOPIC: u32 = 0x812;
const C_HELLO: u32 = 0x813;
const C_ANSWER: u32 = 0x814;
const C_OTHER_HELLO: u32 = 0x815;
const C_CONSOLE: u32 = 0x820;
const C_CONSOLE_REF: u32 = 0x821;
const C_OTHER: u32 = 0x822;

/// What [`talking_console`] wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct TalkingConsole {
    /// Extract options for the one plugin.
    pub options: ExtractOptions,
    /// The talking activator, and its one reference, in an interior.
    pub console: FormKey,
    /// See [`Self::console`].
    pub console_ref: FormKey,
    /// Its greeting (`GetIsID` console), which offers a topic.
    pub hello: FormKey,
    /// Its line in that topic.
    pub answer: FormKey,
    /// The greeting of a second talking activator, which is never placed.
    pub other_hello: FormKey,
}

/// Writes [`CONSOLE_PLUGIN`] into `dir/Data`: a console that speaks, in a
/// room with no actor.
///
/// # Panics
///
/// When a file cannot be written.
pub fn talking_console(dir: &Path, out: &Path) -> TalkingConsole {
    /// The condition function `GetIsID`.
    const GET_IS_ID: u32 = 72;
    let data = dir.join("Data");
    fs::create_dir_all(&data).expect("create the data directory");
    let line = |id: u32, topic: u32, speaker: u32, text: &str| {
        let mut info = Info::new(id, C_QUEST, vec![Response::new(1, text)]);
        info.topic = Some(FormId(topic));
        info.conditions =
            vec![Condition::float(GET_IS_ID, Comparison::Equal, 1.0).with_params(speaker, 0)];
        info
    };
    let mut hello = line(C_HELLO, C_GREETING, C_CONSOLE, "Console ready.");
    hello.choices = vec![FormId(C_TOPIC)];

    let mut plugin = PluginBuilder::new();
    plugin.master_file(true).author("mojave-foundry fixture");
    for (id, name) in [
        (C_CONSOLE, &b"TCConsole\0"[..]),
        (C_OTHER, &b"TCOtherConsole\0"[..]),
    ] {
        plugin.add(
            RawRecord::new(b"TACT", id)
                .with(b"EDID", name)
                .with(b"MODL", &b"minitown\\fence.nif\0"[..]),
        );
    }
    let mut quest = Quest::new(C_QUEST, "TCQuest", "Console");
    quest.data = Some(fnv_esm::QuestData {
        flags: 1,
        ..fnv_esm::QuestData::default()
    });
    plugin.add(quest);
    plugin.topic(
        Topic::new(C_GREETING, "GREETING", "GREETING", C_QUEST),
        vec![
            hello,
            line(C_OTHER_HELLO, C_GREETING, C_OTHER, "Not placed."),
        ],
    );
    plugin.topic(
        Topic::new(C_TOPIC, "TCStatus", "Status?", C_QUEST),
        vec![line(C_ANSWER, C_TOPIC, C_CONSOLE, "All systems idle.")],
    );
    plugin.world(
        WorldSpec::new(World::new(C_WORLD, "ConsoleWorld"))
            .with_cell(CellSpec::new(Cell::exterior(C_CELL, 0, 0))),
    );
    plugin.interior(
        CellSpec::new(Cell::interior(C_ROOM, "TCRoom")).with_temporary(PlacedRef::new(
            PlacedKind::Object,
            C_CONSOLE_REF,
            C_CONSOLE,
            [0.0; 3],
            [0.0; 3],
        )),
    );
    write(&data, CONSOLE_PLUGIN, &plugin.build());

    let key = |id: u32| FormKey::new(CONSOLE_PLUGIN, id);
    TalkingConsole {
        options: ExtractOptions {
            data_dir: data,
            plugins: vec![CONSOLE_PLUGIN.to_owned()],
            out: out.to_path_buf(),
            slice: Slice {
                name: "talking console".to_owned(),
                worldspace: "ConsoleWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: RawStore::All,
        },
        console: key(C_CONSOLE),
        console_ref: key(C_CONSOLE_REF),
        hello: key(C_HELLO),
        answer: key(C_ANSWER),
        other_hello: key(C_OTHER_HELLO),
    }
}
