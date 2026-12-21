//! A load order of three masters (`mir::fixture::town_add_ons`): the base
//! town and two add-ons that each name the town alone as their master.
//! The last plugin wins a form, every stored form id resolves through the
//! master list of the plugin that stores it, and records keep their
//! `file:form` key.

use mir::fixture::{DLC_A_INTERIOR, mini_town, spliced_topic, town_add_ons};
use mir::{FormKey, Mir, Slice, WorldWindows, extract, extract_world};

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
    assert_eq!(winners("townaddona.esm"), 5);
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
