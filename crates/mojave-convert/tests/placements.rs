//! The placement index's pure builder (`placements::build`): exact object
//! ids from the builder, enable groups, locks, links, presence copies,
//! triggers, and the omitted-never-null JSON.

use std::collections::{BTreeMap, BTreeSet};

use mojave_convert::placements::{
    self, EnableParent, GroupSource, MapInput, ObjectSpot, PlacedKind, PlacementIndex, SourceRef,
    TriggerSpot, UnplacedReason, WrittenObject, group_members,
};

fn source(reference: &str, base_kind: &str) -> SourceRef {
    SourceRef {
        reference: reference.to_owned(),
        editor_id: Some(format!("ed{reference}")),
        base: Some(format!("base:{reference}")),
        base_kind: Some(base_kind.to_owned()),
        critter: matches!(base_kind, "NPC_" | "CREA"),
        ..SourceRef::default()
    }
}

fn written(elevation: u8, hex: i32, id: u32) -> WrittenObject {
    WrittenObject {
        elevation,
        hex,
        id,
        pid: 0x0200_0000 + id,
        critter: false,
        door: false,
        exit_grid: false,
        holds_items: false,
        hidden: false,
        locked: false,
        team: None,
        ai_packet: None,
        body: false,
        goods: Vec::new(),
    }
}

fn spot(reference: &str, written: &WrittenObject) -> ObjectSpot {
    ObjectSpot {
        reference: reference.to_owned(),
        elevation: written.elevation,
        id: written.id,
        hex: written.hex,
        pid: written.pid,
        closes: None,
    }
}

fn group_source<'a>(
    form: &'a str,
    parent: Option<(&'a str, bool)>,
    own_disabled: bool,
) -> GroupSource<'a> {
    GroupSource {
        form,
        parent,
        own_disabled,
    }
}

#[test]
fn a_child_follows_its_parent_and_an_opposite_child_follows_it_inverted() {
    let refs = [
        group_source("p", None, true),
        group_source("normal", Some(("p", false)), false),
        group_source("opposite", Some(("p", true)), true),
        group_source("deep", Some(("normal", true)), false),
        group_source("alone", None, true),
        group_source("outside", Some(("elsewhere", false)), true),
    ];
    let groups = group_members(&refs);
    // The parent starts disabled; its normal child follows, the opposite
    // child (whose own flag is set) starts enabled.
    assert!(groups["p"].starts_disabled);
    assert_eq!(groups["p"].root, "p");
    assert!(groups["normal"].starts_disabled);
    assert!(!groups["opposite"].starts_disabled);
    assert!(groups["opposite"].opposite);
    // A chain is flattened: the root, with the opposite flags multiplied.
    assert_eq!(groups["deep"].root, "p");
    assert!(groups["deep"].opposite);
    assert!(
        !groups["deep"].starts_disabled,
        "off parent, opposite of an off child"
    );
    // A reference with no parent and no child is not in a group; a parent
    // outside the references counts as enabled.
    assert!(!groups.contains_key("alone"));
    assert!(!groups["outside"].starts_disabled);
    assert_eq!(groups["outside"].root, "elsewhere");
}

#[test]
fn a_cycle_is_cut() {
    let refs = [
        group_source("a", Some(("b", false)), false),
        group_source("b", Some(("a", false)), true),
    ];
    let groups = group_members(&refs);
    assert_eq!(groups.len(), 2);
    assert!(!groups["a"].starts_disabled);
}

#[test]
fn the_index_lists_each_reference_with_its_exact_object() {
    let mut parent = source("p:000001", "STAT");
    parent.initially_disabled = true;
    let mut child = source("p:000002", "STAT");
    child.enable_parent = Some(EnableParent {
        reference: "p:000001".into(),
        opposite: false,
    });
    child.initially_disabled = true;
    let mut opposite = source("p:000003", "STAT");
    opposite.enable_parent = Some(EnableParent {
        reference: "p:000001".into(),
        opposite: true,
    });
    let mut door = source("p:000004", "DOOR");
    door.lock = Some((50, Some("key:000009".into())));
    door.linked_ref = Some("p:000005".into());
    let mut chest = source("p:000006", "CONT");
    chest.lock = Some((255, None));
    let clerk = source("p:000007", "NPC_");
    let plain = source("p:000008", "STAT");

    // The builder wrote the door as object 3 and the hidden child as 1;
    // object ids need not follow the reference order.
    let mut hidden_child = written(0, 100, 1);
    hidden_child.hidden = true;
    let visible = written(0, 101, 2);
    let mut door_object = written(0, 102, 3);
    door_object.door = true;
    door_object.locked = true;
    let mut chest_object = written(0, 103, 4);
    chest_object.pid = 0x0000_0300;
    chest_object.holds_items = true;
    let mut clerk_object = written(0, 104, 5);
    clerk_object.pid = 0x0100_0007;
    clerk_object.critter = true;
    clerk_object.team = Some(5);
    clerk_object.ai_packet = Some(136);
    let mut copy_object = written(0, 105, 6);
    copy_object.pid = 0x0100_0007;
    copy_object.critter = true;
    copy_object.hidden = true;
    let blocker = written(0, 9, 7);

    let references = [parent, child, opposite, door, chest, clerk, plain];
    let all_written = [
        hidden_child.clone(),
        visible.clone(),
        door_object.clone(),
        chest_object.clone(),
        clerk_object.clone(),
        copy_object.clone(),
        blocker,
    ];
    let objects = [
        spot("p:000002", &hidden_child),
        spot("p:000003", &visible),
        spot("p:000004", &door_object),
        spot("p:000006", &chest_object),
        spot("p:000007", &clerk_object),
        spot("p:000007@town", &copy_object),
    ];
    let hostile: BTreeSet<String> = ["p:000007".to_owned()].into();
    // The layer holds the door's key as prototype 0x0000_0123.
    let key_pids: BTreeMap<String, u32> = [("key:000009".to_owned(), 0x123)].into();
    let triggers = [TriggerSpot {
        reference: "p:000008".into(),
        elevation: 0,
        hex: 120,
        shape: Some("box".into()),
        radius: Some(3),
        sides: None,
        outside: Vec::new(),
        passed: Vec::new(),
        storeys: Vec::new(),
    }];
    let copies = [("p:000007@town".to_owned(), "p:000007".to_owned())];
    let skipped = [("p:000001".to_owned(), "slicer: a marker".to_owned())];
    let map = MapInput {
        stem: "town",
        number: 70,
        references: &references,
        objects: &objects,
        skipped: &skipped,
        written: &all_written,
        copies: &copies,
        triggers: &triggers,
        hostile: &hostile,
        key_pids: &key_pids,
    };
    let index = placements::build("test", "fallout3", &[map], &BTreeSet::new());

    assert_eq!(index.schema_version, 2);
    let placed = |reference: &str| {
        index
            .placed
            .iter()
            .find(|p| p.reference.as_deref() == Some(reference))
            .unwrap_or_else(|| panic!("{reference} is not placed"))
    };
    // The hidden child: exact id 1, hidden, in group p:000001 (disabled).
    let child = placed("p:000002");
    assert_eq!(child.object_id, Some(1));
    assert!(child.hidden);
    assert!(child.initially_disabled);
    let group = child.group.as_ref().unwrap();
    assert_eq!(group.root, "p:000001");
    assert!(!group.initially_enabled);
    // The opposite child starts enabled.
    let opposite = placed("p:000003");
    assert!(opposite.group.as_ref().unwrap().opposite);
    assert!(opposite.group.as_ref().unwrap().initially_enabled);
    assert!(!opposite.hidden);
    // The locked door: lock level, key base, and what was written; its link.
    let door = placed("p:000004");
    assert_eq!(door.kind, PlacedKind::Door);
    assert_eq!(door.object_id, Some(3));
    let lock = door.lock.as_ref().unwrap();
    assert!(lock.locked);
    assert_eq!(lock.level, 50);
    assert_eq!(lock.key.as_deref(), Some("key:000009"));
    assert_eq!(lock.key_pid, Some(0x123));
    assert!(
        !index.notes.iter().any(|n| n.contains("keys_missing")),
        "{:?}",
        index.notes
    );
    assert_eq!(door.linked_ref.as_deref(), Some("p:000005"));
    // A container whose lock was not written says so.
    let chest = placed("p:000006");
    assert_eq!(chest.kind, PlacedKind::Container);
    assert!(!chest.lock.as_ref().unwrap().locked);
    assert_eq!(chest.lock.as_ref().unwrap().level, 255);
    // The clerk and its copy.
    let clerk = placed("p:000007");
    assert!(clerk.hostile && clerk.critter);
    assert_eq!(clerk.team, Some(5));
    assert_eq!(clerk.ai_packet, Some(136));
    assert_eq!(clerk.presence_of, None);
    let copy = placed("p:000007@town");
    assert_eq!(copy.presence_of.as_deref(), Some("p:000007"));
    assert!(copy.hidden && copy.critter);
    assert_eq!(copy.base.as_deref(), Some("base:p:000007"));
    assert_eq!(copy.object_id, Some(6));
    // The parent was skipped by the slicer: listed apart with its reason;
    // plain scenery is not listed.
    assert!(
        index
            .placed
            .iter()
            .all(|p| p.reference.as_deref() != Some("p:000008"))
    );
    let parent = index
        .unplaced
        .iter()
        .find(|u| u.reference == "p:000001")
        .unwrap();
    assert_eq!(parent.reason, UnplacedReason::Skipped);
    assert_eq!(parent.group.as_ref().unwrap().root, "p:000001");
    // The linked door's target is listed even as scenery.
    assert_eq!(index.triggers.len(), 1);
    assert_eq!(index.triggers[0].radius, Some(3));
    assert!(index.notes.is_empty(), "{:?}", index.notes);
    // Sorted by map, elevation, object id.
    let ids: Vec<u32> = index.placed.iter().filter_map(|p| p.object_id).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5, 6]);

    // The text round-trips, and an omitted field is not `null`.
    let text = index.to_text();
    assert!(!text.contains("null"), "{text}");
    let again = PlacementIndex::from_text(&text).unwrap();
    assert_eq!(again, index);
    assert!(
        PlacementIndex::from_text(&text.replace("\"schema_version\": 2", "\"schema_version\": 1"))
            .is_err()
    );
}

#[test]
fn an_object_the_written_map_does_not_bear_out_is_noted() {
    let sources = [source("p:000001", "STAT"), source("p:000002", "STAT")];
    let one = written(0, 10, 1);
    let mut moved = written(0, 11, 2);
    let spots = [spot("p:000001", &one), spot("p:000002", &moved)];
    // The map file says another hex than the builder named.
    moved.hex = 12;
    let all = [one, moved];
    let hostile = BTreeSet::new();
    let key_pids = BTreeMap::new();
    let referenced: BTreeSet<String> = sources.iter().map(|s| s.reference.clone()).collect();
    let map = MapInput {
        stem: "town",
        number: 70,
        references: &sources,
        objects: &spots,
        skipped: &[],
        written: &all,
        copies: &[],
        triggers: &[],
        hostile: &hostile,
        key_pids: &key_pids,
    };
    let index = placements::build("test", "fallout3", &[map], &referenced);
    assert_eq!(index.placed.len(), 2);
    assert_eq!(index.notes.len(), 1, "{:?}", index.notes);
    assert!(index.notes[0].contains("does not bear out"));
}

#[test]
fn a_multi_piece_reference_lists_every_object() {
    let sources = [source("p:000001", "AMMO")];
    let first = written(0, 10, 1);
    let second = written(0, 10, 2);
    let spots = [spot("p:000001", &first), spot("p:000001", &second)];
    let all = [first, second];
    let hostile = BTreeSet::new();
    let key_pids = BTreeMap::new();
    let map = MapInput {
        stem: "town",
        number: 70,
        references: &sources,
        objects: &spots,
        skipped: &[],
        written: &all,
        copies: &[],
        triggers: &[],
        hostile: &hostile,
        key_pids: &key_pids,
    };
    let index = placements::build("test", "fallout3", &[map], &BTreeSet::new());
    assert_eq!(index.placed.len(), 1);
    assert_eq!(index.placed[0].pieces, 2);
    assert_eq!(index.placed[0].piece_ids, [1, 2]);
    assert_eq!(index.placed[0].object_id, Some(1));
}

#[test]
fn building_twice_gives_the_same_bytes() {
    let sources = [source("p:000001", "DOOR"), source("p:000002", "NPC_")];
    let a = written(0, 10, 1);
    let b = written(0, 11, 2);
    let spots = [spot("p:000002", &b), spot("p:000001", &a)];
    let all = [a, b];
    let hostile = BTreeSet::new();
    let key_pids = BTreeMap::new();
    let make = || {
        let map = MapInput {
            stem: "town",
            number: 70,
            references: &sources,
            objects: &spots,
            skipped: &[],
            written: &all,
            copies: &[],
            triggers: &[],
            hostile: &hostile,
            key_pids: &key_pids,
        };
        placements::build("test", "fallout3", &[map], &BTreeSet::new()).to_text()
    };
    assert_eq!(make(), make());
}

#[test]
fn a_key_the_layer_does_not_hold_is_counted_in_the_notes() {
    let mut door = source("p:000004", "DOOR");
    door.lock = Some((50, Some("key:000009".into())));
    let mut chest = source("p:000006", "CONT");
    chest.lock = Some((25, None));
    let mut shed = source("p:000007", "DOOR");
    shed.lock = Some((100, Some("key:00000a".into())));
    let mut a = written(0, 10, 1);
    a.door = true;
    let b = written(0, 11, 2);
    let mut c = written(0, 12, 3);
    c.door = true;
    let sources = [door, chest, shed];
    let spots = [
        spot("p:000004", &a),
        spot("p:000006", &b),
        spot("p:000007", &c),
    ];
    let all = [a, b, c];
    // The layer holds the shed's key only.
    let key_pids: BTreeMap<String, u32> = [("key:00000a".to_owned(), 0x77)].into();
    let hostile = BTreeSet::new();
    let map = MapInput {
        stem: "town",
        number: 70,
        references: &sources,
        objects: &spots,
        skipped: &[],
        written: &all,
        copies: &[],
        triggers: &[],
        hostile: &hostile,
        key_pids: &key_pids,
    };
    let index = placements::build("test", "fallout3", &[map], &BTreeSet::new());
    let lock = |reference: &str| {
        index
            .placed
            .iter()
            .find(|p| p.reference.as_deref() == Some(reference))
            .and_then(|p| p.lock.clone())
            .unwrap()
    };
    assert_eq!(lock("p:000004").key_pid, None);
    assert_eq!(lock("p:000004").key.as_deref(), Some("key:000009"));
    assert_eq!(lock("p:000006").key_pid, None);
    assert_eq!(lock("p:000007").key_pid, Some(0x77));
    // One lock names a key the layer lacks; the chest names none, so it
    // is not missing one.
    let missing: Vec<&String> = index
        .notes
        .iter()
        .filter(|n| n.contains("keys_missing"))
        .collect();
    assert_eq!(missing.len(), 1, "{:?}", index.notes);
    assert!(
        missing[0].starts_with("town: keys_missing 1:"),
        "{missing:?}"
    );
    let text = index.to_text();
    assert!(text.contains("\"key_pid\": 119"), "{text}");
    assert_eq!(text.matches("key_pid").count(), 1, "one lock has a key_pid");
}

fn trigger_reference(
    id: u32,
    position: [f32; 3],
    yaw: f32,
    scale: f32,
    primitive: Option<mir::PrimitiveDoc>,
) -> mir::Reference {
    let text = format!(
        r#"{{"form":"t.esm:{id:06x}","kind":"object","group":"temporary","base":"t.esm:000850","base_kind":"ACTI","transform":{{"position":[{},{},{}],"rotation":[0.0,0.0,{yaw}],"scale":{scale}}},"flags":{{"persistent":false,"initially_disabled":false,"deleted":false}},"trigger_volume":true}}"#,
        position[0], position[1], position[2]
    );
    let mut reference: mir::Reference = serde_json::from_str(&text).unwrap();
    reference.primitive = primitive;
    reference
}

#[test]
fn a_trigger_volume_has_its_shape_and_a_covering_radius() {
    let projection = foundry_render::Projection::new(&foundry_render::Calibration::default())
        .expect("projection");
    let window = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
    let frame = map_builder::walk::Frame::new(&window, &projection).expect("frame");
    let primitive = |bounds: [f32; 3], shape| Some(mir::PrimitiveDoc { bounds, shape });
    let references = [
        trigger_reference(
            1,
            [0.0, 0.0, 0.0],
            0.0,
            1.0,
            primitive([200.0, 200.0, 50.0], mir::PrimitiveShape::Box),
        ),
        trigger_reference(
            2,
            [0.0, 0.0, 0.0],
            0.0,
            1.0,
            primitive([200.0, 0.0, 0.0], mir::PrimitiveShape::Sphere),
        ),
        // The same box, twice the scale: a larger radius.
        trigger_reference(
            3,
            [0.0, 0.0, 0.0],
            0.0,
            2.0,
            primitive([200.0, 200.0, 50.0], mir::PrimitiveShape::Box),
        ),
        // A portal box, and a trigger without a primitive: listed, no shape.
        trigger_reference(
            4,
            [0.0, 0.0, 0.0],
            0.0,
            1.0,
            primitive([200.0, 200.0, 50.0], mir::PrimitiveShape::PortalBox),
        ),
        trigger_reference(5, [0.0, 0.0, 0.0], 0.0, 1.0, None),
    ];
    let spots = placements::trigger_spots(&references, &frame, |_| (0, Vec::new()));
    assert_eq!(spots.len(), 5);
    let by = |id: u32| {
        spots
            .iter()
            .find(|s| s.reference == format!("t.esm:{id:06x}"))
            .unwrap()
    };
    assert_eq!(by(1).shape.as_deref(), Some("box"));
    assert_eq!(by(2).shape.as_deref(), Some("sphere"));
    let (box_radius, sphere_radius, double) = (
        by(1).radius.expect("a box has a radius"),
        by(2).radius.expect("a sphere has a radius"),
        by(3).radius.expect("a scaled box has a radius"),
    );
    assert!(box_radius >= 1 && sphere_radius >= 1, "{spots:?}");
    // A box's corner is farther than a sphere's radius of the same size,
    // and scaling grows the cover.
    assert!(box_radius >= sphere_radius, "{spots:?}");
    assert!(double > box_radius, "{spots:?}");
    // A volume that reaches past the map's edge is cut at the edge, not lost.
    let huge = [trigger_reference(
        6,
        [0.0, 0.0, 0.0],
        0.0,
        1.0,
        primitive([1.0e7, 1.0e7, 50.0], mir::PrimitiveShape::Box),
    )];
    let spots = placements::trigger_spots(&huge, &frame, |_| (0, Vec::new()));
    assert!(spots[0].radius.is_some_and(|r| r > double), "{spots:?}");
    for plain in [by(4), by(5)] {
        assert_eq!((plain.shape.as_deref(), plain.radius), (None, None));
    }
}

/// The people beside a box are listed with it, those in it and the things
/// beside it are not.
#[test]
fn a_box_knows_who_stands_beside_it() {
    let projection = foundry_render::Projection::new(&foundry_render::Calibration::default())
        .expect("projection");
    let window = mir::MapWindow::from_center([0.0, 0.0], projection.tile_units());
    let frame = map_builder::walk::Frame::new(&window, &projection).expect("frame");
    let bounds = Some(mir::PrimitiveDoc {
        bounds: [100.0, 20.0, 50.0],
        shape: mir::PrimitiveShape::Box,
    });
    // Turned a quarter: 20 wide along x, 100 along y.
    let quarter = std::f32::consts::FRAC_PI_2;
    let mut references = vec![trigger_reference(1, [0.0; 3], quarter, 1.0, bounds)];
    for (id, at, person) in [
        (2, [40.0, 0.0, 0.0], true),
        (3, [0.0, 90.0, 0.0], true),
        (4, [40.0, 0.0, 0.0], false),
        (5, [5_000.0, 0.0, 0.0], true),
    ] {
        let mut reference = trigger_reference(id, at, 0.0, 1.0, None);
        reference.trigger_volume = false;
        if person {
            reference.base_kind = Some("NPC_".to_owned());
        }
        references.push(reference);
    }
    let spots = placements::trigger_spots(&references, &frame, |_| (0, Vec::new()));
    assert_eq!(spots.len(), 1);
    assert_eq!(spots[0].outside, ["t.esm:000002"]);
}

/// Contracts 14.88: whoever is on no map is listed, with the reason.
#[test]
fn nobody_is_missing_without_a_line() {
    let key = |n: u32| mir::FormKey::new("a.esm", n);
    let (land, room, attic) = (key(1), key(2), key(3));
    let person = |n: u32, home: (&mir::FormKey, bool), x: f64| mir::PlacedPerson {
        form: key(n),
        editor_id: None,
        base: Some(key(0x50)),
        base_sig: Some("NPC_".to_owned()),
        base_editor_id: Some("Someone".to_owned()),
        cell: Some(if home.1 { key(9) } else { home.0.clone() }),
        worldspace: home.1.then(|| home.0.clone()),
        position: Some([x, 0.0]),
        initially_disabled: n == 0x11,
        deleted: false,
    };
    // 200 hexes of 70 units: 7,000 to either side of the centre.
    let shows = |x: f32| placements::Shows {
        window: mir::MapWindow::from_center([x, 0.0], 140.0),
        yaw: mir::WorldYaw::identity(),
    };
    let sources = [
        ("west", land.to_string(), shows(0.0)),
        ("east", land.to_string(), shows(20_000.0)),
        ("room", room.to_string(), shows(0.0)),
    ];
    let mut index = placements::PlacementIndex::default();
    index.placed.push(placements::PlacedRef {
        reference: Some(key(0x10).to_string()),
        ..placements::PlacedRef::default()
    });
    let mut lost = person(0x15, (&room, false), 0.0);
    lost.base_sig = None;
    let mut gone = person(0x16, (&room, false), 0.0);
    gone.deleted = true;
    let people = [
        person(0x10, (&land, true), 0.0),
        person(0x11, (&land, true), 7_300.0),
        person(0x12, (&land, true), 12_900.0),
        person(0x13, (&room, false), -8_400.0),
        person(0x14, (&attic, false), 0.0),
        lost,
        gone,
    ];
    placements::missing_people(&mut index, &people, &sources);
    let line = |n: u32| {
        let row = index
            .unplaced
            .iter()
            .find(|u| u.reference == key(n).to_string());
        row.map(|u| (u.reason, u.detail.clone().unwrap_or_default()))
    };
    assert_eq!(line(0x10), None, "placed");
    let outside = |text: &str| {
        let detail = format!("{text}, the nearest window");
        Some((UnplacedReason::OutsideWindow, detail))
    };
    assert_eq!(line(0x11), outside("5 hexes outside west"));
    assert_eq!(line(0x12), outside("2 hexes outside east"));
    assert_eq!(line(0x13), outside("20 hexes outside room"));
    let no_map = format!("cell {attic} has no map");
    assert_eq!(line(0x14), Some((UnplacedReason::NoMap, no_map)));
    let no_base = format!("its base {} is not in the data", key(0x50));
    assert_eq!(line(0x15), Some((UnplacedReason::Skipped, no_base)));
    assert_eq!(line(0x16), Some((UnplacedReason::Deleted, String::new())));
    let off = index.unplaced.iter().filter(|u| u.initially_disabled);
    assert_eq!(off.count(), 1);
    // A second pass finds nobody new.
    let before = index.unplaced.len();
    placements::missing_people(&mut index, &people, &sources);
    assert_eq!(index.unplaced.len(), before);
}

/// Contracts 14.95: who a hidden copy is of, when no built map has the
/// person's own cell, the records say. Without its base a copy never learns
/// whom it stands for.
#[test]
fn a_copy_of_somebody_no_map_holds_is_named_from_the_records() {
    let key = |n: u32| mir::FormKey::new("a.esm", n);
    let person = |n: u32, base: Option<u32>| mir::PlacedPerson {
        form: key(n),
        editor_id: Some(format!("Ref{n:x}")),
        base: base.map(key),
        base_sig: Some("CREA".to_owned()),
        base_editor_id: Some("Fighter".to_owned()),
        cell: Some(key(9)),
        worldspace: None,
        position: Some([0.0, 0.0]),
        initially_disabled: true,
        deleted: false,
    };
    let copy = |n: u32, base: Option<&str>| placements::PlacedRef {
        reference: Some(format!("{}@pit", key(n))),
        presence_of: Some(key(n).to_string()),
        base: base.map(str::to_owned),
        hidden: true,
        ..placements::PlacedRef::default()
    };
    let mut index = placements::PlacementIndex {
        placed: vec![copy(0x10, None), copy(0x11, Some("b.esm:000007"))],
        ..placements::PlacementIndex::default()
    };
    index.placed.extend([copy(0x12, None), copy(0x13, None)]);
    placements::name_the_homeless(&mut index, &[person(0x10, Some(0x50)), person(0x12, None)]);
    let bases: Vec<_> = index.placed.iter().map(|p| p.base.clone()).collect();
    let (own, other) = (Some(key(0x50).to_string()), Some("b.esm:000007".to_owned()));
    assert_eq!(bases, [own, other, None, None]);
    let first = &index.placed[0];
    assert_eq!(first.base_kind.as_deref(), Some("CREA"));
    assert_eq!(first.base_editor_id.as_deref(), Some("Fighter"));
    assert_eq!(first.editor_id.as_deref(), Some("Ref10"));
    assert!(!first.initially_disabled, "a copy has no switch of its own");
    assert_eq!(
        index.notes,
        ["2 presence copies of people no record names: they stay hidden"]
    );
}
