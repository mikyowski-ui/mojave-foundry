//! A load order of three masters (`mir::fixture::town_add_ons`): the base
//! town and two add-ons that each name the town alone as their master.
//! The last plugin wins a form, every stored form id resolves through the
//! master list of the plugin that stores it, and records keep their
//! `file:form` key.

use std::fs;

use fnv_esm::fixture::{CellSpec, PluginBuilder, WorldSpec};
use fnv_esm::{Cell, FormId, Info, Quest, Response, SharedLine, Topic, World};
use mir::fixture::{DLC_A_INTERIOR, INTERIOR, mini_town, spliced_topic, town_add_ons};
use mir::{ExtractOptions, FormKey, Mir, RawStore, Slice, WorldWindows, extract, extract_world};

fn rows(mir: &Mir, sql: &str, key: &FormKey) -> Vec<Vec<Option<String>>> {
    let records = mir.records().unwrap();
    let conn = records.connection();
    let mut statement = conn.prepare(sql).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([key.to_string()], |r| {
            (0..columns)
                .map(|i| {
                    let v = r.get_ref(i)?;
                    Ok(v.as_str()
                        .map(str::to_owned)
                        .ok()
                        .or_else(|| v.as_i64().ok().map(|n| n.to_string()))
                        .or_else(|| v.as_f64().ok().map(|n| n.to_string())))
                })
                .collect()
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_last_master_wins_and_forms_resolve_through_their_own_masters() {
    let install = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let town = mini_town(install.path());
    let dlc = town_add_ons(&town);
    let out = out_dir.path().join("mir");
    let mut options = town.options(&out, 2);
    options.plugins = dlc.plugins.clone();
    let world = WorldWindows {
        windows: vec![Slice {
            interior_depth: 0,
            ..town.slice.clone()
        }],
        interiors: vec![DLC_A_INTERIOR.to_owned()],
        people: Vec::new(),
    };
    let summary = extract_world(&options, &world, None).unwrap();
    assert!(summary.records_rebuilt);
    let mir = Mir::open(&out).unwrap();
    let records = mir.records().unwrap();

    // Each plugin with its own master list.
    assert_eq!(
        records.plugin_masters().unwrap(),
        vec![
            ("minitown.esm".to_owned(), vec![]),
            ("townaddona.esm".to_owned(), vec!["minitown.esm".to_owned()]),
            ("townaddonb.esm".to_owned(), vec!["minitown.esm".to_owned()]),
        ]
    );
    assert_eq!(mir.manifest().plugins.len(), 3);

    // The override: the town's key, add-on B's record.
    let can = records.record(&dlc.tin_can).unwrap().expect("the tin can");
    assert_eq!(can.plugin, "townaddonb.esm");
    assert_eq!(can.name.as_deref(), Some(dlc.tin_can_override.0));
    let value = rows(
        &mir,
        "SELECT value FROM misc_items WHERE form = ?1",
        &dlc.tin_can,
    );
    assert_eq!(value, vec![vec![Some(dlc.tin_can_override.1.to_string())]]);

    // Two new records under one local id, told apart by their file.
    assert_ne!(dlc.coin_a, dlc.coin_b);
    let coin_a = records.record(&dlc.coin_a).unwrap().expect("A's coin");
    let coin_b = records.record(&dlc.coin_b).unwrap().expect("B's coin");
    assert_eq!(
        (coin_a.plugin.as_str(), coin_a.editor_id.as_deref()),
        ("townaddona.esm", Some("AddOnACoin"))
    );
    assert_eq!(
        (coin_b.plugin.as_str(), coin_b.editor_id.as_deref()),
        ("townaddonb.esm", Some("AddOnBCoin"))
    );

    // Stored ids resolve through the storing plugin's master list: high
    // byte 1 is A in A's records and B in B's (never A for B, which loads
    // third), high byte 0 is the town.
    let refs = |owner: &FormKey| -> Vec<String> {
        rows(
            &mir,
            "SELECT form FROM script_refs WHERE owner = ?1 ORDER BY context, seq",
            owner,
        )
        .into_iter()
        .filter_map(|r| r[0].clone())
        .collect()
    };
    assert_eq!(refs(&dlc.script_a), vec![dlc.coin_a.to_string()]);
    assert_eq!(
        refs(&dlc.quest_b),
        vec![dlc.coin_b.to_string(), dlc.tin_can.to_string()]
    );
    let condition = rows(
        &mir,
        "SELECT global, param1 FROM conditions WHERE owner = ?1",
        &dlc.quest_b,
    );
    assert_eq!(
        condition,
        vec![vec![
            Some(dlc.global_b.to_string()),
            Some(0x0100_0A00.to_string())
        ]]
    );

    // B's reference stands in the town's cell, beside the town's own.
    let placed = records
        .placed_ref(&dlc.coin_b_ref)
        .unwrap()
        .expect("B's ref");
    assert_eq!(placed.base.as_ref(), Some(&dlc.coin_b));
    assert_eq!(placed.cell.as_ref(), Some(&town.centre_cell));
    let centre = mir
        .cell(mir::fixture::WORLDSPACE, 0, 0)
        .unwrap()
        .expect("cell (0, 0)");
    let forms: Vec<&FormKey> = centre.references.iter().map(|r| &r.form).collect();
    assert!(forms.contains(&&dlc.coin_b_ref), "{forms:?}");
    assert!(forms.contains(&&town.house), "{forms:?}");
    assert_eq!(centre.editor_id.as_deref(), Some("MTCell11"));

    // A's interior: its own coin and the town's sign.
    let vault = mir.interior(DLC_A_INTERIOR).unwrap().expect("A's vault");
    assert_eq!(vault.form, dlc.vault_a);
    let bases: Vec<(FormKey, FormKey)> = vault
        .references
        .iter()
        .map(|r| (r.form.clone(), r.base.clone()))
        .collect();
    assert!(bases.contains(&(dlc.coin_a_ref.clone(), dlc.coin_a.clone())));
    assert!(bases.contains(&(
        dlc.sign_a_ref.clone(),
        FormKey::new(mir::fixture::PLUGIN, 0x853)
    )));

    // The winners by plugin: the town's records less B's override, A's
    // own, and B's own plus its override and the worldspace and cell it
    // carries.
    let winners = |plugin: &str| -> i64 {
        records
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM records WHERE plugin = ?1",
                [plugin],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(winners("townaddona.esm"), 6);
    assert_eq!(winners("townaddonb.esm"), 8);

    // The report's load order table: B wins 8, 5 its own, 3 overrides.
    let report = mir.report_text().unwrap();
    assert!(report.contains("## Load order"), "{report}");
    assert!(
        report.contains("| `townaddonb.esm` | `minitown.esm` | 8 | 5 | 3 |"),
        "{report}"
    );
    assert!(report.contains("| `minitown.esm` | none |"), "{report}");
}

#[test]
fn a_room_without_a_map_gives_its_persistent_people_and_nothing_else() {
    let install = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let town = mini_town(install.path());
    let dlc = town_add_ons(&town);
    let out = out_dir.path().join("mir");
    let mut options = town.options(&out, 1);
    options.plugins = dlc.plugins.clone();
    let mut world = WorldWindows {
        windows: vec![Slice {
            interior_depth: 0,
            ..town.slice.clone()
        }],
        // The house's people are not persistent; the last room is none.
        people: [INTERIOR, DLC_A_INTERIOR, "NoSuchRoom"]
            .map(str::to_owned)
            .to_vec(),
        ..WorldWindows::default()
    };
    extract_world(&options, &world, None).unwrap();
    let mir = Mir::open(&out).unwrap();
    let rooms: Vec<(String, u32)> = mir.interiors().map(|e| (e.id.clone(), e.depth)).collect();
    assert_eq!(rooms, [(DLC_A_INTERIOR.to_ascii_lowercase(), 0)]);
    let vault = mir.interior(&rooms[0].0).unwrap().expect("A's vault");
    let who: Vec<&FormKey> = vault.references.iter().map(|r| &r.form).collect();
    assert_eq!(who, [&dlc.guard_a_ref]);
    assert!(vault.navmeshes.is_empty());
    let deputy = &vault.references[0].base;
    assert!(mir.actor(deputy).unwrap().is_some(), "the figure too");

    // A room that is a map is whole, whoever else asks for its people.
    world.interiors = vec![DLC_A_INTERIOR.to_owned()];
    extract_world(&options, &world, None).unwrap();
    let mir = Mir::open(&out).unwrap();
    let vault = mir.interior(&rooms[0].0).unwrap().expect("A's vault");
    assert_eq!(vault.references.len(), 3);
}

#[test]
fn the_base_master_alone_ignores_the_add_ons() {
    let install = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let town = mini_town(install.path());
    let dlc = town_add_ons(&town);
    let out = out_dir.path().join("mir");
    extract(&town.options(&out, 1)).unwrap();
    let mir = Mir::open(&out).unwrap();
    let records = mir.records().unwrap();
    let can = records.record(&dlc.tin_can).unwrap().expect("the tin can");
    assert_eq!(
        (can.plugin.as_str(), can.name.as_deref()),
        ("minitown.esm", Some("Tin Can"))
    );
    assert!(records.record(&dlc.coin_a).unwrap().is_none());
    assert_eq!(
        records.plugin_masters().unwrap(),
        vec![("minitown.esm".to_owned(), vec![])]
    );
    // One plugin: no load order table, the report as it was.
    assert!(!mir.report_text().unwrap().contains("## Load order"));
}

#[test]
fn an_add_ons_infos_follow_their_previous_info() {
    let install = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let fixture = spliced_topic(install.path(), &out_dir.path().join("mir"));
    extract(&fixture.options).unwrap();
    let mir = Mir::open(&fixture.options.out).unwrap();
    let order: Vec<FormKey> = mir
        .records()
        .unwrap()
        .topic_info_rows(&fixture.topic)
        .unwrap()
        .into_iter()
        .map(|r| r.form)
        .collect();
    assert_eq!(order, fixture.expected);

    // The base master alone: its own file order.
    let base_dir = tempfile::tempdir().unwrap();
    let mut options = fixture.options.clone();
    options.plugins.truncate(1);
    options.out = base_dir.path().join("mir");
    extract(&options).unwrap();
    let mir = Mir::open(&options.out).unwrap();
    let order: Vec<FormKey> = mir
        .records()
        .unwrap()
        .topic_info_rows(&fixture.topic)
        .unwrap()
        .into_iter()
        .map(|r| r.form)
        .collect();
    assert_eq!(order, fixture.expected_base);
}

/// Topics that name lines of other topics (contracts 14.159): the line goes
/// to its place, by rising place where some are missing, and to the end
/// without one. A topic that lists its own lines changes nothing, and an
/// add-on's topic can borrow from its master.
#[test]
fn a_borrowed_line_stands_at_its_place_in_every_topic_that_names_it() {
    const QUEST: u32 = 0x800;
    const SHELF: u32 = 0x810;
    let install = tempfile::tempdir().unwrap();
    let data = install.path().join("Data");
    fs::create_dir_all(&data).unwrap();
    let lines = |forms: &[u32]| -> Vec<Info> {
        forms
            .iter()
            .map(|&form| Info::new(form, QUEST, vec![Response::new(1, "A line.")]))
            .collect()
    };
    let topic = |form: u32, shared: &[(u32, Option<i32>)]| {
        let mut topic = Topic::new(form, &format!("Topic{form:x}"), "Ask", QUEST);
        topic.shared = shared
            .iter()
            .map(|&(info, place)| SharedLine {
                quest: Some(0),
                info: FormId(info),
                place,
            })
            .collect();
        topic
    };
    let mut base = PluginBuilder::new();
    base.master_file(true);
    base.add(Quest::new(QUEST, "LendingQuest", "Lending"));
    base.topic(topic(SHELF, &[]), lines(&[0x811, 0x812, 0x813]));
    // Between the own first and second line; behind them all; with gaps.
    base.topic(
        topic(0x820, &[(0x811, Some(1))]),
        lines(&[0x821, 0x822, 0x823]),
    );
    base.topic(
        topic(0x830, &[(0x811, Some(3))]),
        lines(&[0x831, 0x832, 0x833]),
    );
    base.topic(
        topic(
            0x840,
            &[
                (0x813, Some(9)),
                (0x812, Some(4)),
                (0x811, Some(-1)),
                (0x8FF, Some(0)),
            ],
        ),
        lines(&[0x841]),
    );
    // Its own lines, in another order and without places.
    base.topic(
        topic(0x850, &[(0x852, None), (0x851, None)]),
        lines(&[0x851, 0x852]),
    );
    base.world(
        WorldSpec::new(World::new(0x900u32, "LendingWorld"))
            .with_cell(CellSpec::new(Cell::exterior(0x901u32, 0, 0))),
    );
    fs::write(data.join("Base.esm"), base.build()).unwrap();
    let mut add_on = PluginBuilder::new();
    add_on.master_file(true).master("Base.esm");
    add_on.topic(
        topic(0x0100_0A00, &[(0x812, Some(0))]),
        lines(&[0x0100_0A01]),
    );
    fs::write(data.join("AddOn.esm"), add_on.build()).unwrap();
    let options = ExtractOptions {
        data_dir: data,
        plugins: vec!["Base.esm".to_owned(), "AddOn.esm".to_owned()],
        out: install.path().join("mir"),
        slice: Slice {
            name: "lending".to_owned(),
            worldspace: "LendingWorld".to_owned(),
            x: 0..=0,
            y: 0..=0,
            interior_depth: 0,
        },
        jobs: 1,
        raw_store: RawStore::All,
    };
    extract(&options).unwrap();
    let mir = Mir::open(&options.out).unwrap();
    let records = mir.records().unwrap();
    let order = |plugin: &str, topic: u32| -> Vec<u32> {
        records
            .topic_info_rows(&FormKey::new(plugin, topic))
            .unwrap()
            .into_iter()
            .map(|r| r.form.local_id)
            .collect()
    };
    assert_eq!(order("Base.esm", 0x820), [0x821, 0x811, 0x822, 0x823]);
    assert_eq!(order("Base.esm", 0x830), [0x831, 0x832, 0x833, 0x811]);
    assert_eq!(order("Base.esm", 0x840), [0x841, 0x812, 0x813, 0x811]);
    assert_eq!(order("Base.esm", 0x850), [0x851, 0x852]);
    assert_eq!(order("Base.esm", SHELF), [0x811, 0x812, 0x813]);
    assert_eq!(order("AddOn.esm", 0xA00), [0x812, 0xA01]);
    let all = records.borrowed_lines(None).unwrap();
    assert_eq!(all.len(), 7, "the own lines are not borrowed: {all:?}");
    let lost: Vec<u32> = all
        .iter()
        .filter(|l| !l.stands)
        .map(|l| l.info.local_id)
        .collect();
    assert_eq!(lost, [0x8FF]);
}
