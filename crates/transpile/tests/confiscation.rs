//! Things a script takes and gives back (contracts 14.101):
//! `RemoveAllTypedItems` with and without a type, with a list of items to
//! spare, and to a container that stands on another map. Synthetic data,
//! run in the VM.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, f, facts, key, object, pid, source};
use transpile::ir::{
    BaseFiles, FormKey, PlacedKind, PlacedObject, SimConfig, SimId, SimKind, SimSlice,
};
use transpile::obscript::DeclaredVar;
use transpile::source::{SimSource, SourceBase, SourceBody, SourceName, SourceRef, SourceScript};
use transpile::{build_module, lower_layer};

/// A locker on map 2; the player and the merchant are on map 1.
const R_LOCKER: u32 = 0xC10;
const SPARE: u32 = 0x860;
const LOCKER: u32 = 0x861;

/// The script elsewhere that gives the things back (never run): a container
/// filled and emptied again is a store.
const RETURNS: &str = "if RtResult == 99\nRtLockerRef.RemoveAllItems player\nendif\n";

fn build(script: &str) -> Built {
    let text = format!("if RtResult == 0\nset RtResult to 1\n{script}endif\n");
    build_with(&text, |_, _| None)
}

/// [`build`] with the merchant's `GameMode` body as it is, and `edit`, which
/// may name the script of a base it adds.
fn build_with(
    text: &str,
    edit: impl FnOnce(&mut SimSource, &mut SimSlice) -> Option<(FormKey, FormKey)>,
) -> Built {
    let (mut s, mut slice) = source(text);
    for (id, sig, name) in [
        (R_LOCKER, "REFR", "RtLockerRef"),
        (SPARE, "FLST", "RtSpare"),
        (LOCKER, "CONT", "RtLocker"),
    ] {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    s.form_lists.insert(key(SPARE), vec![key(f::PISTOL)]);
    s.refs.insert(
        key(R_LOCKER),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: Some("RtLockerRef".to_owned()),
            base: Some(key(LOCKER)),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    s.ref_bases.insert(key(R_LOCKER), key(LOCKER));
    slice.placement.objects.push(PlacedObject {
        map: "elsewhere".to_owned(),
        map_number: 2,
        hex: 20_300,
        kind: PlacedKind::Container,
        object_id: Some(40),
        reference: Some(key(R_LOCKER)),
        base: Some(key(LOCKER)),
        ..PlacedObject::default()
    });
    let script = edit(&mut s, &mut slice);
    let mut facts = facts(&slice);
    if let Some((base, script)) = script {
        facts
            .base_scripts
            .insert(base, SimId::of(SimKind::Script, &script));
    }
    let config = SimConfig::default();
    let module = build_module(&s, &slice, &config).expect("the world builds");
    let out =
        lower_layer(&module, &facts, &BaseFiles::default(), &config).expect("the world lowers");
    Built { module, out }
}

fn pids(world: &World, who: u32) -> Vec<i32> {
    let mut all = world.carried(who);
    all.sort_unstable();
    all
}

fn of(bases: &[u32]) -> Vec<i32> {
    let mut all: Vec<i32> = bases.iter().map(|b| pid(*b) as i32).collect();
    all.sort_unstable();
    all
}

/// The hidden party object that keeps a store's things.
fn store(world: &World) -> u32 {
    assert_eq!(world.party.len(), 1, "one store");
    *world.party.iter().next().unwrap()
}

fn again(built: &Built, world: &mut World, merchant: &mut Instance) {
    world.globals[built.result(1)] = 0;
    built.tick(world, merchant);
}

const ALL_GEAR: [u32; 5] = [f::ARMOR, f::RIFLE, f::PISTOL, f::MISC, f::PISTOL];

fn dress(world: &mut World) {
    for base in ALL_GEAR {
        world.give(DUDE, base);
    }
}

#[test]
fn every_type_goes_to_a_locker_on_another_map_and_comes_back() {
    // No type argument: everything. The locker is not on this map: the
    // things are kept, not destroyed, and come back from the same map.
    let take = build(&format!(
        "player.RemoveAllTypedItems RtLockerRef 1 1\n\
         set RtResult2 to RtLockerRef.GetItemCount RtPistol\n{RETURNS}"
    ));
    let back = build(
        "player.RemoveAllTypedItems RtLockerRef 1 1\n\
                      RtLockerRef.RemoveAllTypedItems player 1 1\n",
    );
    let (mut world, mut merchant) = take.run_merchant();
    dress(&mut world);
    take.tick(&mut world, &mut merchant);
    assert!(world.carried(DUDE).is_empty());
    assert_eq!(pids(&world, store(&world)), of(&ALL_GEAR));
    assert!(
        world.hidden.contains(&store(&world)) || !world.calls_of("set_obj_visibility").is_empty()
    );
    assert_eq!(world.globals[take.result(2)], 2, "the store is counted");
    let (mut world, mut merchant) = back.run_merchant();
    dress(&mut world);
    let mut had = world.objects[&DUDE].inventory.clone();
    back.tick(&mut world, &mut merchant);
    let mut have = world.objects[&DUDE].inventory.clone();
    had.sort_unstable();
    have.sort_unstable();
    assert_eq!(had, have, "the same objects, each once");
    assert!(world.carried(store(&world)).is_empty());
}

#[test]
fn what_is_taken_by_type_spares_the_list_and_returns() {
    let built = build(&format!(
        "player.RemoveAllTypedItems RtLockerRef 1 0 40 RtSpare\n\
         player.RemoveAllTypedItems RtLockerRef 1 0 24\n{RETURNS}"
    ));
    let (mut world, mut merchant) = built.run_merchant();
    dress(&mut world);
    let worn = world.give(DUDE, f::ARMOR);
    world.objects.get_mut(&DUDE).unwrap().slots[0] = worn;
    built.tick(&mut world, &mut merchant);
    assert_eq!(pids(&world, DUDE), of(&[f::PISTOL, f::PISTOL, f::MISC]));
    assert_eq!(
        pids(&world, store(&world)),
        of(&[f::RIFLE, f::ARMOR, f::ARMOR])
    );
    assert_eq!(world.objects[&DUDE].slots[0], 0, "taken off");
    assert!(world.calls_of("destroy_object").is_empty());
    // A second time: nothing twice, the same store.
    again(&built, &mut world, &mut merchant);
    assert_eq!(
        pids(&world, store(&world)),
        of(&[f::RIFLE, f::ARMOR, f::ARMOR])
    );
}

#[test]
fn a_target_that_is_not_found_leaves_the_things() {
    // The guard is no store (nothing is taken back from it), and its
    // object is not exported: unfindable. Only a call without a target
    // destroys.
    let kept = build("player.RemoveAllTypedItems RtGuardRef 1 0 40\n");
    let (mut world, mut merchant) = kept.run_merchant();
    dress(&mut world);
    kept.tick(&mut world, &mut merchant);
    assert_eq!(pids(&world, DUDE), of(&ALL_GEAR));
    assert!(world.calls_of("destroy_object").is_empty());
    assert_eq!(
        world
            .objects
            .get(&object(f::R_GUARD))
            .map(|o| o.inventory.len()),
        Some(0)
    );
}

#[test]
fn what_is_sent_to_a_container_nobody_takes_from_arrives_on_its_map() {
    // Nothing takes from the locker: the player empties it by hand. Sent
    // there from map 1 the things wait in the party; the map's script puts
    // them into the locker when the player arrives.
    let built = build("player.RemoveAllItems RtLockerRef\n");
    assert!(built.module.runtime.stores.is_empty());
    assert_eq!(built.module.runtime.parcels, [key(R_LOCKER)]);
    let (mut world, mut merchant) = built.run_merchant();
    dress(&mut world);
    built.tick(&mut world, &mut merchant);
    assert!(world.carried(DUDE).is_empty(), "not left with the player");
    let waiting = store(&world);
    assert_eq!(pids(&world, waiting), of(&ALL_GEAR));
    let plan = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "map" && p.owner == "elsewhere")
        .expect("the locker's map has a script");
    let locker = 300;
    world.objects.insert(locker, rt_support::Obj::default());
    world.map_index = 2;
    let mut map = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    // The locker's slot, which the map script exports.
    world.exports.insert(b"r2".to_vec(), locker as i32);
    map.call(&mut world, "map_enter_p_proc");
    assert_eq!(pids(&world, locker), of(&ALL_GEAR));
    assert!(world.carried(waiting).is_empty());
}

#[test]
fn a_read_or_a_taking_makes_no_hidden_object() {
    let built = build(&format!(
        "set RtResult2 to RtLockerRef.GetItemCount RtPistol\n\
         RtLockerRef.RemoveAllItems player\n{RETURNS}"
    ));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert!(world.party.is_empty() && world.created.is_empty());
}

const R_ROOM: u32 = 0xC20;
const ROOM: u32 = 0x870;
const ROOM_SCRIPT: u32 = 0x871;

fn placed(s: &mut SimSource, reference: u32, base: u32, sig: &str, name: &str) {
    s.names.push(SourceName {
        form: key(reference),
        sig: sig.to_owned(),
        editor_id: name.to_owned(),
    });
    s.refs.insert(
        key(reference),
        SourceRef {
            sig: sig.to_owned(),
            editor_id: Some(name.to_owned()),
            base: Some(key(base)),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    s.ref_bases.insert(key(reference), key(base));
}

/// [`build`] with a trigger volume whose script is `body`, and `actors`
/// people `RtW<n>Ref` on its map.
fn room_with(body: String, actors: u32) -> Built {
    build_with(RETURNS, |s, slice| {
        let map = slice.placement.objects[0].map.clone();
        for i in 0..actors {
            let r = 0xD00 + i;
            placed(s, r, f::GUARD, "ACHR", &format!("RtW{i}Ref"));
            slice.placement.objects.push(PlacedObject {
                map: map.clone(),
                map_number: 1,
                hex: 16_000 + i,
                kind: PlacedKind::Critter,
                object_id: Some(100 + i),
                pid: Some(0x0100_0100 + i),
                reference: Some(key(r)),
                base: Some(key(f::GUARD)),
                ..PlacedObject::default()
            });
        }
        placed(s, R_ROOM, ROOM, "REFR", "RtRoomRef");
        s.bases.insert(
            key(ROOM),
            SourceBase {
                sig: "ACTI".to_owned(),
                editor_id: Some("RtRoom".to_owned()),
                script: Some(key(ROOM_SCRIPT)),
            },
        );
        s.base_scripts.insert(key(ROOM), key(ROOM_SCRIPT));
        s.scripts.insert(
            key(ROOM_SCRIPT),
            SourceScript {
                editor_id: Some("RtRoomScript".to_owned()),
                script_type: 0,
                body: SourceBody {
                    source: body,
                    vars: vec![DeclaredVar {
                        index: 1,
                        name: "who".to_owned(),
                        flags: 0,
                    }],
                    references: Vec::new(),
                },
            },
        );
        slice.placement.objects.push(PlacedObject {
            map,
            map_number: 1,
            hex: 15_000,
            kind: PlacedKind::Scenery,
            reference: Some(key(R_ROOM)),
            base: Some(key(ROOM)),
            marker: true,
            trigger: Some(3),
            ..PlacedObject::default()
        });
        slice.placement.sort();
        Some((key(ROOM), key(ROOM_SCRIPT)))
    })
}

#[test]
fn a_volume_that_takes_things_and_names_many_actors_compiles() {
    // As the source's interrogation room: the player's things are taken on
    // entering, and twenty actors have a block each.
    let mut body = "scn RtRoomScript\nref who\nbegin OnTriggerEnter player\n\
                    player.RemoveAllTypedItems RtLockerRef 1 0 40 RtSpare\nend\n"
        .to_owned();
    for i in 0..20 {
        body += &format!(
            "begin OnTriggerEnter RtW{i}Ref\nset who to GetActionRef\n\
             who.MoveTo RtMarkerRef\nend\n"
        );
    }
    let built = room_with(body, 20);
    let room = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "trigger")
        .expect("the room's program");
    assert!(
        built.out.plan.fallbacks.is_empty(),
        "{:?}",
        built.out.plan.fallbacks
    );
    assert!(
        room.size.compact && room.size.held <= 160,
        "{:?}",
        room.size
    );
    assert!(built.asm(room).contains("party_member_obj"), "it takes");
}

#[test]
fn a_volume_near_the_limit_is_made_compact() {
    // As the scaffolding of the last battle: whoever enters, and one block
    // for each who stays. Plain code fits, but with few values to spare.
    let mut body = "scn RtRoomScript\nref who\nbegin OnTriggerEnter\n\
                    set who to GetActionRef\nwho.MoveTo RtMarkerRef\nend\n\
                    begin OnTrigger player\nplayer.MoveTo RtMarkerRef\nend\n"
        .to_owned();
    for i in 0..15 {
        body += &format!("begin OnTrigger RtW{i}Ref\nRtW{i}Ref.MoveTo RtMarkerRef\nend\n");
    }
    let built = room_with(body, 15);
    let room = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "trigger")
        .expect("the room's program");
    assert!(built.out.plan.fallbacks.is_empty());
    assert!(room.size.compact && room.size.held < 120, "{:?}", room.size);
}
