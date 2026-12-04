//! `audit-story` on a small synthetic New Vegas master built in code: two
//! quests with stages, objectives and variables, an item, an NPC, a
//! creature with a skeleton, a terminal, a message, a dialogue topic, a
//! map marker and an interior behind a door; calls of every class. Every
//! record is invented.

use fnv_esm::fixture::{CellSpec, PLUGIN_VERSION, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, Comparison, Condition, Creature, Faction, FormId, Global, GlobalType, Info, Message,
    MiscItem, Note, Npc, PlacedKind, PlacedRef, Quest, QuestLogEntry, QuestObjective, QuestStage,
    QuestTarget, RawRecord, RawSubrecord, Response, Script, ScriptBody, ScriptReference, Static,
    Terminal, TerminalMenuItem, Topic, World,
};
use mojave_convert::Install;
use mojave_convert::audit_story::{self, JSON, MARKDOWN};

const GLOBAL: u32 = 0x800;
const ITEM: u32 = 0x801;
const KEY: u32 = 0x802;
const TRADER: u32 = 0x810;
const TRADER_SCRIPT: u32 = 0x811;
const BEAST: u32 = 0x812;
const TERMINAL: u32 = 0x820;
const MESSAGE: u32 = 0x821;
const NOTE: u32 = 0x822;
const MARKER: u32 = 0x823;
const DOOR: u32 = 0x824;
const FACTION: u32 = 0x825;
const QUEST_A: u32 = 0x830;
const QUEST_A_SCRIPT: u32 = 0x831;
const QUEST_B: u32 = 0x832;
const TOPIC: u32 = 0x840;
const INFO: u32 = 0x841;
const WORLD: u32 = 0x900;
const EXTERIOR: u32 = 0x901;
const INTERIOR: u32 = 0x902;
const R_TRADER: u32 = 0xA01;
const R_BEAST: u32 = 0xA02;
const R_MARKER: u32 = 0xA03;
const R_DOOR_OUT: u32 = 0xA04;
const R_DOOR_IN: u32 = 0xA05;

fn zstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn body(source: &str, references: &[u32]) -> ScriptBody {
    ScriptBody {
        references: references
            .iter()
            .map(|&r| ScriptReference::Form(FormId(r)))
            .collect(),
        ..ScriptBody::from_source(source)
    }
}

fn named(mut r: PlacedRef, editor_id: &str) -> PlacedRef {
    r.common.editor_id = Some(editor_id.to_owned());
    r
}

/// The synthetic master's bytes.
fn plugin() -> Vec<u8> {
    let mut p = PluginBuilder::new();
    p.version(PLUGIN_VERSION)
        .master_file(true)
        .author("audit-story test");
    p.add(Global::new(GLOBAL, "AsGlobal", GlobalType::Short, 0.0));
    p.add(MiscItem::new(ITEM, "AsItem", "Item", "", 1, 1.0));
    p.add_raw(RawRecord::new(b"KEYM", KEY).with(b"EDID", zstr("AsKey")));
    let mut trader = Npc::new(TRADER, "AsTrader", "Trader");
    trader.common.script = Some(FormId(TRADER_SCRIPT));
    p.add(trader);
    p.add(Creature::new(
        BEAST,
        "AsBeast",
        "Beast",
        "Creatures\\Beast\\Skeleton.nif",
    ));
    let mut item = TerminalMenuItem::new("Open", "Opened.");
    item.script = body("SetStage AsQuestA 20", &[QUEST_A]);
    let mut terminal = Terminal::new(TERMINAL, "AsTerminal", "Terminal", "HELLO");
    terminal.items = vec![item];
    p.add(terminal);
    p.add(Message::new(MESSAGE, "AsMessage", "Title", "Text."));
    p.add(Note::text(NOTE, "AsNote", "Title", "Text."));
    p.add(Static::new(MARKER, "MapMarker", ""));
    p.add_raw(RawRecord::new(b"DOOR", DOOR).with(b"EDID", zstr("AsDoor")));

    let trader_script = Script::new(
        TRADER_SCRIPT,
        "AsTraderScript",
        "scn AsTraderScript\nshort mood\nbegin OnActivate\nset mood to 1\nend\n",
    );
    p.add(trader_script);
    // Supported: GetStage, SetObjectiveDisplayed. Given facts: AddItem (a
    // PID). Fallback: MoveTo. Dropped: PlaySound. Unknown: an invented
    // function. Dropped too: everything in a MenuMode block. Cosmetic
    // no-ops: PlaySound and PlayGroup (dropped) and stoplook (unknown, in
    // lower case) as statements; PlaySound read as a value is gating.
    let source = "scn AsQuestAScript\nshort count\nlong total\nfloat rate\nref target\n\
                  begin GameMode\n\
                  if GetStage AsQuestA >= 10\n\
                  set count to AsGlobal\n\
                  SetObjectiveDisplayed AsQuestA 10 1\n\
                  player.AddItem AsItem 1\n\
                  AsTraderRef.MoveTo player\n\
                  PlaySound AsItem\n\
                  AsNoSuchFunction 3\n\
                  PlayGroup Forward 1\n\
                  stoplook\n\
                  set rate to PlaySound AsItem\n\
                  endif\n\
                  end\n\
                  begin MenuMode\n\
                  SetStage AsQuestA 20\n\
                  end\n";
    let mut quest_script = Script::new(QUEST_A_SCRIPT, "AsQuestAScript", source);
    if let Some(header) = &mut quest_script.body.header {
        header.script_type = 1;
    }
    quest_script.body.references = vec![
        ScriptReference::Form(FormId(QUEST_A)),
        ScriptReference::Form(FormId(GLOBAL)),
        ScriptReference::Form(FormId(ITEM)),
        ScriptReference::Form(FormId(R_TRADER)),
    ];
    p.add(quest_script);

    let mut a = Quest::new(QUEST_A, "AsQuestA", "Quest A");
    a.common.script = Some(FormId(QUEST_A_SCRIPT));
    let mut gated = QuestLogEntry::new("Gated.");
    // GetIsID AsTrader on the subject: supported.
    gated.conditions = vec![Condition::float(72, Comparison::Equal, 1.0).with_params(TRADER, 0)];
    let done = QuestLogEntry {
        script: body("SetStage AsQuestB 10", &[QUEST_B]),
        ..QuestLogEntry::new("Done.")
    };
    a.stages = vec![
        QuestStage {
            index: 10,
            entries: vec![gated],
        },
        QuestStage {
            index: 20,
            entries: vec![done],
        },
    ];
    a.objectives = vec![
        QuestObjective {
            index: 10,
            description: Some("First.".into()),
            targets: vec![QuestTarget {
                target: FormId(R_TRADER),
                flags: 0,
                conditions: Vec::new(),
            }],
        },
        QuestObjective {
            index: 20,
            description: Some("Second.".into()),
            targets: Vec::new(),
        },
    ];
    // A quest condition gates the quest's dialogue: it is probed as the
    // speaker's, as the lowering folds it per speaker.
    a.conditions = vec![Condition::float(71, Comparison::Equal, 1.0).with_params(FACTION, 0)];
    p.add(a);
    p.add(Faction::new(FACTION, "AsFaction"));
    let mut b = Quest::new(QUEST_B, "AsQuestB", "Quest B");
    b.stages = vec![QuestStage {
        index: 10,
        entries: vec![QuestLogEntry::new("Begun.")],
    }];
    p.add(b);

    let mut info = Info::new(INFO, QUEST_A, vec![Response::new(1, "Hello.")]);
    info.speaker = Some(FormId(TRADER));
    info.conditions = vec![
        Condition::float(58, Comparison::Equal, 10.0).with_params(QUEST_A, 0),
        // A condition function index with no row in the table.
        Condition::float(999, Comparison::Equal, 1.0).with_params(QUEST_B, 0),
    ];
    info.result_begin = body("AddTopic AsTopic", &[TOPIC]);
    p.topic(Topic::new(TOPIC, "AsTopic", "Topic", QUEST_A), vec![info]);

    let marker = named(
        PlacedRef {
            unknown: vec![RawSubrecord::new(b"XMRK", Vec::new())],
            ..PlacedRef::new(
                PlacedKind::Object,
                R_MARKER,
                MARKER,
                [100.0, 100.0, 0.0],
                [0.0; 3],
            )
        },
        "AsMarkerRef",
    );
    let mut outside = CellSpec::new(Cell::exterior(EXTERIOR, 0, 0));
    outside.temporary = vec![
        named(
            PlacedRef::new(
                PlacedKind::Npc,
                R_TRADER,
                TRADER,
                [200.0, 200.0, 0.0],
                [0.0; 3],
            ),
            "AsTraderRef",
        ),
        PlacedRef::new(
            PlacedKind::Creature,
            R_BEAST,
            BEAST,
            [300.0, 300.0, 0.0],
            [0.0; 3],
        ),
        marker,
        PlacedRef::new(
            PlacedKind::Object,
            R_DOOR_OUT,
            DOOR,
            [400.0, 400.0, 0.0],
            [0.0; 3],
        )
        .with_teleport(R_DOOR_IN, [0.0; 3], [0.0; 3]),
    ];
    p.world(WorldSpec::new(World::new(WORLD, "AsWorld")).with_cell(outside));
    let mut inside = CellSpec::new(Cell::interior(INTERIOR, "AsInterior"));
    inside.temporary = vec![
        PlacedRef::new(PlacedKind::Object, R_DOOR_IN, DOOR, [0.0; 3], [0.0; 3]).with_teleport(
            R_DOOR_OUT,
            [400.0, 400.0, 0.0],
            [0.0; 3],
        ),
    ];
    p.interior(inside);
    p.build()
}

fn install() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let data = dir.path().join("Data");
    std::fs::create_dir_all(&data).expect("data dir");
    std::fs::write(data.join("FalloutNV.esm"), plugin()).expect("plugin");
    dir
}

fn function<'a>(
    quest: &'a serde_json::Value,
    kind: &str,
    name: &str,
) -> Vec<&'a serde_json::Value> {
    quest["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .filter(|f| f["kind"] == kind && f["name"] == name)
        .collect()
}

fn classes(quest: &serde_json::Value, kind: &str, name: &str) -> Vec<String> {
    function(quest, kind, name)
        .iter()
        .map(|f| f["class"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn the_audit_reads_quests_references_and_classes() {
    let dir = install();
    let out = dir.path().join("out");
    let outcome = audit_story::run(&Install::new_vegas(dir.path()), &out, 2).expect("audit");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join(JSON)).expect("json"))
            .expect("parses");
    assert_eq!(json["game"], "falloutnv");
    assert_eq!(json["plugin"], "falloutnv.esm");
    let quests = json["quests"].as_array().expect("quests");
    assert_eq!(quests.len(), 2);
    let a = &quests[0];
    assert_eq!(a["editor_id"], "AsQuestA");
    assert_eq!(a["stages"], serde_json::json!([10, 20]));
    assert_eq!(a["objectives"], serde_json::json!([10, 20]));
    assert_eq!(a["stage_entries"], 2);
    let vars: Vec<(String, String)> = a["variables"]
        .as_array()
        .expect("variables")
        .iter()
        .map(|v| {
            (
                v["name"].as_str().unwrap_or_default().to_owned(),
                v["ty"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        vars,
        [
            ("count".to_owned(), "short".to_owned()),
            ("total".to_owned(), "long".to_owned()),
            ("rate".to_owned(), "float".to_owned()),
            ("target".to_owned(), "ref".to_owned()),
        ]
    );
    let ids = |list: &str| -> Vec<String> {
        a[list]
            .as_array()
            .expect("list")
            .iter()
            .map(|r| r["editor_id"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    assert_eq!(ids("globals"), ["AsGlobal"]);
    assert_eq!(ids("characters"), ["AsTrader"]);
    assert_eq!(ids("items"), ["AsItem"]);
    assert!(
        ids("locations").contains(&"AsWorld".to_owned()),
        "{:?}",
        ids("locations")
    );
    assert_eq!(a["infos"], 1);
    assert_eq!(a["topics"], 1);

    // Script calls of every class, by the real lowering.
    assert_eq!(classes(a, "script", "GetStage"), ["supported"]);
    assert_eq!(classes(a, "script", "SetObjectiveDisplayed"), ["supported"]);
    assert_eq!(classes(a, "script", "AddItem"), ["supported_given_facts"]);
    assert_eq!(classes(a, "script", "MoveTo"), ["fallback"]);
    let play_sound = classes(a, "script", "PlaySound");
    assert!(
        play_sound
            .iter()
            .all(|c| c != "supported" && c != "supported_given_facts"),
        "{play_sound:?}"
    );
    assert_eq!(classes(a, "script", "AsNoSuchFunction"), ["unknown"]);
    // SetStage: once in a stage script (supported), once in MenuMode
    // (dropped: the block is not run).
    assert_eq!(classes(a, "script", "SetStage"), ["supported", "dropped"]);
    // A stage-entry condition runs in the quest dispatcher: the subject's
    // identity needs the placement.
    assert_eq!(
        classes(a, "condition", "GetIsID"),
        ["supported_given_facts"]
    );
    assert_eq!(classes(a, "condition", "GetStage"), ["supported"]);
    // The quest's own condition is folded on the speaker, not read in the
    // quest dispatcher (where "on another actor" would be a fallback).
    assert_eq!(classes(a, "condition", "GetInFaction"), ["supported"]);
    assert_eq!(classes(a, "condition", "(index 999)"), ["unknown"]);
    assert_eq!(classes(a, "script", "AddTopic"), ["supported"]);

    // Whole-game usage counts the terminal's SetStage as well.
    let set_stage = json["scripts"]["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .find(|f| f["name"] == "SetStage")
        .expect("SetStage");
    assert_eq!(set_stage["calls"], 3);
    // A blocker row's reason is its blocker calls' own: the one dropped in
    // MenuMode, not a supported call's.
    let blocker_reasons = set_stage["blocker_reasons"]
        .as_array()
        .expect("blocker reasons");
    assert_eq!(blocker_reasons.len(), 1, "{blocker_reasons:?}");
    assert!(
        blocker_reasons[0][0]
            .as_str()
            .is_some_and(|r| r.contains("MenuMode")),
        "{blocker_reasons:?}"
    );
    assert_eq!(set_stage["by_class"]["dropped"], 1);

    // The creature's skeleton, the worldspace and the interior cluster.
    let skeletons = json["creature_skeletons"].as_array().expect("skeletons");
    assert_eq!(skeletons.len(), 1);
    assert_eq!(
        skeletons[0]["path"],
        "meshes\\creatures\\beast\\skeleton.nif"
    );
    assert_eq!(skeletons[0]["creatures"], 1);
    assert_eq!(skeletons[0]["placed"], 1);
    let interiors = &json["interiors"];
    assert_eq!(interiors["cells"], 1);
    assert_eq!(interiors["clusters"], 1);
    assert_eq!(interiors["isolated_clusters"], 0);
    assert_eq!(
        interiors["anchors"][0]["marker"]["editor_id"],
        "AsMarkerRef"
    );
    assert_eq!(
        interiors["anchors"][0]["worldspace"]["editor_id"],
        "AsWorld"
    );
    let limits = &json["engine_limits"];
    assert_eq!(limits["quests"], 2);
    assert_eq!(limits["quest_stages"], 3);
    assert_eq!(limits["dialogue_infos"], 1);
    // Quest state: A = 2 + 2 + 2 objectives, B = 2 + 2.
    assert_eq!(limits["globals"]["quest_state"], 10);
    assert_eq!(limits["globals"]["source_globals"], 1);
    assert_eq!(outcome.audit.quests.len(), 2);
    let markdown = std::fs::read_to_string(out.join(MARKDOWN)).expect("markdown");
    assert!(markdown.contains("| AsQuestA |"), "{markdown}");
    assert!(markdown.contains("**supported_given_facts**"));
}

fn count(value: &serde_json::Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

fn pct(part: u64, whole: u64) -> f64 {
    (part as f64 * 10_000.0 / whole as f64).round() / 100.0
}

#[test]
fn cosmetic_calls_are_reported_apart_from_blockers() {
    let dir = install();
    let out = dir.path().join("out");
    audit_story::run(&Install::new_vegas(dir.path()), &out, 2).expect("audit");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join(JSON)).expect("json"))
            .expect("parses");
    let a = &json["quests"][0];
    assert_eq!(a["editor_id"], "AsQuestA");

    // The statement PlaySound, PlayGroup and stoplook are cosmetic; the
    // PlaySound read as a value is not.
    let sounds = function(a, "script", "PlaySound");
    assert_eq!(sounds.len(), 2, "{sounds:?}");
    let cosmetic: Vec<bool> = sounds
        .iter()
        .map(|f| f["cosmetic_noop"].as_bool().unwrap_or(false))
        .collect();
    assert!(
        cosmetic.contains(&true) && cosmetic.contains(&false),
        "{sounds:?}"
    );
    for name in ["PlayGroup", "stoplook"] {
        let rows = function(a, "script", name);
        assert_eq!(rows.len(), 1, "{name}: {rows:?}");
        assert_eq!(rows[0]["cosmetic_noop"], true, "{name}");
    }
    assert_eq!(classes(a, "script", "stoplook"), ["unknown"]);
    // A gating blocker of a function outside the table stays a blocker.
    let move_to = function(a, "script", "MoveTo");
    assert!(move_to[0].get("cosmetic_noop").is_none(), "{move_to:?}");
    assert_eq!(a["script_cosmetic_noop"], 3);

    // The report-level class.
    let c = &json["cosmetic_noop"];
    assert_eq!(c["calls"], 3);
    let names: Vec<&str> = c["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .map(|f| f["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(names, ["PlayGroup", "PlaySound", "stoplook"]);
    assert!(
        c["table"]
            .as_array()
            .expect("table")
            .iter()
            .any(|t| t == "ApplyImageSpaceModifier (IMod)")
    );

    // Whole-plugin function rows: the cosmetic call is not a gameplay
    // blocker.
    let functions = json["scripts"]["functions"].as_array().expect("functions");
    let row = |name: &str| {
        functions
            .iter()
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    let sound = row("PlaySound");
    assert_eq!(sound["calls"], 2);
    assert_eq!(sound["blocker_calls"], 2);
    assert_eq!(sound["cosmetic_noop_calls"], 1);
    assert_eq!(sound["gameplay_blocker_calls"], 1);
    assert_eq!(row("PlayGroup")["gameplay_blocker_calls"], 0);
    assert_eq!(row("PlayGroup")["quests_gameplay_blocked"], 0);
    assert_eq!(row("PlayGroup")["quests_blocked"], 1);
    assert!(row("MoveTo").get("cosmetic_noop_calls").is_none());
    assert_eq!(row("MoveTo")["gameplay_blocker_calls"], 1);

    // Both figures, raw and gameplay-effective.
    let scripts = &json["scripts"];
    let calls = count(&scripts["calls"]);
    let by = |m: &serde_json::Value, k: &str| count(&m[k]);
    let raw = &scripts["by_class"];
    let g = &scripts["gameplay"];
    assert_eq!(g["cosmetic_noop"], 3);
    assert_eq!(count(&g["calls"]), calls - 3);
    let gb = &g["by_class"];
    assert_eq!(by(gb, "supported"), by(raw, "supported"));
    assert_eq!(
        by(gb, "supported_given_facts"),
        by(raw, "supported_given_facts")
    );
    assert_eq!(
        by(gb, "fallback") + by(gb, "dropped") + by(gb, "unknown") + 3,
        by(raw, "fallback") + by(raw, "dropped") + by(raw, "unknown")
    );
    assert_eq!(by(gb, "unknown") + 1, by(raw, "unknown"));
    let supported = by(raw, "supported");
    let facts = by(raw, "supported_given_facts");
    let blockers = calls - supported - facts;
    assert_eq!(
        scripts["shares"]["supported_pct"].as_f64(),
        Some(pct(supported, calls))
    );
    assert_eq!(
        scripts["shares"]["supported_or_given_facts_pct"].as_f64(),
        Some(pct(supported + facts, calls))
    );
    assert_eq!(
        scripts["shares"]["blocker_pct"].as_f64(),
        Some(pct(blockers, calls))
    );
    assert_eq!(
        g["shares"]["supported_pct"].as_f64(),
        Some(pct(supported, calls - 3))
    );
    assert_eq!(
        g["shares"]["supported_or_given_facts_pct"].as_f64(),
        Some(pct(supported + facts, calls - 3))
    );
    assert_eq!(
        g["shares"]["blocker_pct"].as_f64(),
        Some(pct(blockers - 3, calls - 3))
    );
    // The fixture's exact figures.
    assert_eq!((calls, supported, facts), (13, 5, 1));
    assert_eq!(g["shares"]["supported_pct"].as_f64(), Some(50.0));
    assert_eq!(
        g["shares"]["supported_or_given_facts_pct"].as_f64(),
        Some(60.0)
    );
    assert_eq!(g["shares"]["blocker_pct"].as_f64(), Some(40.0));
    // Conditions have no cosmetic class.
    assert!(json["conditions"].get("gameplay").is_none());
    assert!(
        json["conditions"]["shares"]["supported_pct"]
            .as_f64()
            .is_some()
    );

    // The markdown: both rows in the headline, the cosmetic table, and no
    // cosmetic function among the blockers.
    let markdown = std::fs::read_to_string(out.join(MARKDOWN)).expect("markdown");
    assert!(
        markdown.contains("| Script calls, raw | 13 |"),
        "{markdown}"
    );
    assert!(
        markdown.contains("| Script calls, gameplay-effective | 10 | 50.0% | 60.0% | 40.0% |"),
        "{markdown}"
    );
    assert!(markdown.contains("### Cosmetic no-ops (cosmetic_noop)"));
    assert!(
        markdown.contains("| PlayGroup | 1 | 0 | 1 | 0 |"),
        "{markdown}"
    );
    let blockers_section = markdown
        .split("## Script function blockers")
        .nth(1)
        .and_then(|s| s.split("### Top 15 supported given facts").next())
        .expect("blocker section");
    assert!(!blockers_section.contains("| PlayGroup |"));
    assert!(!blockers_section.contains("| stoplook |"));
    assert!(
        blockers_section.contains("| PlaySound | 1 | 2 |"),
        "{blockers_section}"
    );
}

#[test]
fn two_runs_are_byte_identical_whatever_the_jobs() {
    let dir = install();
    let one = dir.path().join("one");
    let two = dir.path().join("two");
    audit_story::run(&Install::new_vegas(dir.path()), &one, 1).expect("first run");
    audit_story::run(&Install::any(dir.path(), None), &two, 3).expect("second run");
    for file in [MARKDOWN, JSON] {
        let a = std::fs::read(one.join(file)).expect("first");
        let b = std::fs::read(two.join(file)).expect("second");
        assert!(a == b, "{file} differs between runs");
        let text = String::from_utf8(a).expect("utf-8");
        assert!(
            !text.contains(&dir.path().display().to_string()),
            "{file} holds a path"
        );
    }
}
