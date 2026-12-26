//! Item events (contracts 11.12): the item watcher `mxitems` runs a watched
//! item's `OnEquip` once when it goes on the player, `OnUnequip` once when
//! it comes off, and `OnAdd` once each time the player's count of it
//! rises, with its state in campaign globals, so that a reloaded program
//! (a map change, a saved game loaded) fires nothing again. Synthetic
//! data, run in the VM.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build, build_with, f, key};
use transpile::ir::{SimId, SimKind};
use transpile::item_events::{count_global, equipped_global, var_global};
use transpile::obscript::DeclaredVar;
use transpile::runtime_state as rt;
use transpile::source::{SourceBody, SourceName, SourceScript};

const ARMOR_SCRIPT: u32 = 0x860;
const MISC_SCRIPT: u32 = 0x861;
const RIFLE_SCRIPT: u32 = 0x862;
const PISTOL_SCRIPT: u32 = 0x863;

/// The merchant's code names the four items (so the layer carries them);
/// the armour's script has `OnEquip player` (a reputation, a count in
/// `RtResult`, a variable) and `OnUnequip` (a count in `RtResult2`), the
/// misc item's `OnAdd player` (a count in `RtResult`), the rifle's an
/// `OnEquip` filtered on the guard, the pistol's only `GameMode`.
fn world() -> Built {
    world_with(
        "set RtResult to player.GetItemCount RtArmor\n\
         set RtResult to player.GetItemCount RtMisc\n\
         set RtResult to player.GetItemCount RtRifle\n\
         set RtResult to player.GetItemCount RtPistol\n",
    )
}

/// [`world`] with the merchant's `GameMode` body `merchant`.
fn world_with(merchant: &str) -> Built {
    build_with(merchant, |s, _| {
        let scripts = [
            (
                ARMOR_SCRIPT,
                f::ARMOR,
                "RtArmorScript",
                "scn RtArmorScript\nshort worn\n\
                     begin OnEquip player\n  SetReputation RtRep 1 10\n  \
                     set RtResult to RtResult + 1\n  set worn to worn + 1\nend\n\
                     begin OnUnequip\n  set RtResult2 to RtResult2 + 1\nend\n",
                vec![DeclaredVar {
                    index: 1,
                    name: "worn".to_owned(),
                    flags: 1,
                }],
            ),
            (
                MISC_SCRIPT,
                f::MISC,
                "RtMiscScript",
                "scn RtMiscScript\nbegin OnAdd player\n  set RtResult to RtResult + 1\nend\n",
                Vec::new(),
            ),
            (
                RIFLE_SCRIPT,
                f::RIFLE,
                "RtRifleScript",
                "scn RtRifleScript\nbegin OnEquip RtGuardRef\n  \
                     set RtResult2 to RtResult2 + 100\nend\n",
                Vec::new(),
            ),
            (
                PISTOL_SCRIPT,
                f::PISTOL,
                "RtPistolScript",
                "scn RtPistolScript\nbegin GameMode\n  set RtResult2 to 7\nend\n",
                Vec::new(),
            ),
        ];
        for (form, base, name, source, vars) in scripts {
            s.names.push(SourceName {
                form: key(form),
                sig: "SCPT".to_owned(),
                editor_id: name.to_owned(),
            });
            s.base_scripts.insert(key(base), key(form));
            s.scripts.insert(
                key(form),
                SourceScript {
                    editor_id: Some(name.to_owned()),
                    script_type: 0,
                    body: SourceBody {
                        source: source.to_owned(),
                        vars,
                        references: Vec::new(),
                    },
                },
            );
        }
        s.names.sort();
    })
}

/// The watcher loaded (its initial stream run) in `world`.
fn load_watcher(built: &Built, world: &mut World) -> Instance {
    let plan = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "items")
        .expect("the item watcher");
    assert_eq!(plan.stem, "mxitems");
    Instance::load(&plan.stem, built.bytes(plan), world)
}

/// The watcher in a world at the initial globals.
fn watcher(built: &Built) -> (World, Instance) {
    let mut world = World::new(&built.module, 0);
    let instance = load_watcher(built, &mut world);
    (world, instance)
}

fn poll(world: &mut World, watcher: &mut Instance) {
    world.game_time += 60;
    watcher.call(world, "start");
}

#[test]
fn equip_and_unequip_fire_once_each_and_not_again_after_a_reload() {
    let built = world();
    let fame = built.global(&rt::reputation_global(&key(f::REP), true));
    let worn = built.global(&var_global(
        &SimId::of(SimKind::Script, &key(ARMOR_SCRIPT)),
        1,
    ));
    let (mut world, mut watcher) = watcher(&built);
    let (on, off) = (built.result(1), built.result(2));
    poll(&mut world, &mut watcher);
    assert_eq!(
        (world.globals[on], world.globals[off]),
        (0, 0),
        "nothing on yet"
    );
    // The armour goes on: OnEquip once, however many polls follow.
    world.equip(DUDE, 0, f::ARMOR);
    for _ in 0..3 {
        poll(&mut world, &mut watcher);
    }
    assert_eq!(world.globals[on], 1);
    assert_eq!(world.globals[fame], 10, "SetReputation in OnEquip ran");
    assert_eq!(world.globals[worn], 1, "the script's variable is a global");
    assert_eq!(
        world.globals[built.global(&equipped_global(&key(f::ARMOR)))],
        1
    );
    // A reloaded watcher (a map change, a loaded game: program variables
    // gone, campaign globals kept) fires nothing again.
    let mut reloaded = load_watcher(&built, &mut world);
    poll(&mut world, &mut reloaded);
    // A saved game loaded into a new session: only the globals and the
    // player's slots carry over.
    let mut loaded = World::new(&built.module, 0);
    loaded.globals = world.globals.clone();
    loaded.objects = world.objects.clone();
    let mut fresh = load_watcher(&built, &mut loaded);
    poll(&mut loaded, &mut fresh);
    assert_eq!(loaded.globals[on], 1);
    assert_eq!(world.globals[on], 1);
    // The armour comes off: OnUnequip once.
    if let Some(dude) = world.objects.get_mut(&DUDE) {
        dude.slots[0] = 0;
    }
    for _ in 0..3 {
        poll(&mut world, &mut reloaded);
    }
    assert_eq!((world.globals[on], world.globals[off]), (1, 1));
    // On again: OnEquip a second time.
    world.equip(DUDE, 0, f::ARMOR);
    poll(&mut world, &mut reloaded);
    assert_eq!(world.globals[on], 2);
    assert_eq!(world.globals[worn], 2);
}

#[test]
fn on_add_fires_each_time_the_count_rises() {
    let built = world();
    let (mut world, mut watcher) = watcher(&built);
    let added = built.result(1);
    poll(&mut world, &mut watcher);
    assert_eq!(world.globals[added], 0);
    // Picked up (or given by `AddItem`, bought, taken from a container):
    // the player carries one.
    world.give(DUDE, f::MISC);
    poll(&mut world, &mut watcher);
    poll(&mut world, &mut watcher);
    assert_eq!(world.globals[added], 1, "once");
    assert_eq!(world.globals[built.global(&count_global(&key(f::MISC)))], 1);
    // A second one: again. Dropping one fires nothing, nor does a reload.
    let second = world.give(DUDE, f::MISC);
    poll(&mut world, &mut watcher);
    assert_eq!(world.globals[added], 2);
    if let Some(dude) = world.objects.get_mut(&DUDE) {
        dude.inventory.retain(|i| *i != second);
    }
    poll(&mut world, &mut watcher);
    let mut reloaded = load_watcher(&built, &mut world);
    poll(&mut world, &mut reloaded);
    assert_eq!(world.globals[added], 2);
    // Picked up again after the drop: it entered the inventory again.
    world.give(DUDE, f::MISC);
    poll(&mut world, &mut reloaded);
    assert_eq!(world.globals[added], 3);
}

#[test]
fn an_actor_filter_other_than_the_player_and_items_without_blocks_are_left() {
    let built = world();
    // The rifle's `OnEquip RtGuardRef` is not watched (only the player's
    // slots are): reported dropped, no global.
    assert!(!built.has_global(&equipped_global(&key(f::RIFLE))));
    assert!(
        built
            .fallbacks()
            .iter()
            .any(|r| r.contains("OnEquip filtered on an actor other than the player")),
        "{:?}",
        built.fallbacks()
    );
    let (mut world, mut watcher) = watcher(&built);
    world.equip(DUDE, 1, f::RIFLE);
    poll(&mut world, &mut watcher);
    assert_eq!(world.globals[built.result(2)], 0);
    // The pistol's script has no item block: no global, no procedure.
    assert!(!built.has_global(&equipped_global(&key(f::PISTOL))));
    assert!(!built.has_global(&count_global(&key(f::PISTOL))));
    assert!(!built.module.item_scripts.contains_key(&key(f::PISTOL)));
    let plan = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "items")
        .unwrap();
    // `start` and one procedure per watched item (armour, misc).
    assert_eq!(plan.procedures, ["root", "start", "it_1", "it_2"]);
    // One global script row for it.
    assert!(
        built
            .out
            .plan
            .global_scripts
            .iter()
            .any(|r| r.file == "mxitems.int")
    );
}

#[test]
fn a_layer_whose_items_have_no_item_blocks_gains_nothing() {
    let plain = build("set RtResult to player.GetItemCount RtArmor\n");
    assert!(plain.module.item_scripts.is_empty());
    assert!(plain.out.plan.programs.iter().all(|p| p.kind != "items"));
    assert!(
        plain
            .out
            .plan
            .global_scripts
            .iter()
            .all(|r| r.file != "mxitems.int")
    );
    assert!(
        plain
            .module
            .globals
            .values()
            .all(|g| g.purpose != transpile::ir::GlobalPurpose::Item)
    );
    // The same layer with an item script holding no item block: the
    // same programs, globals and files.
    let unblocked = build_with("set RtResult to player.GetItemCount RtArmor\n", |s, _| {
        s.names.push(SourceName {
            form: key(ARMOR_SCRIPT),
            sig: "SCPT".to_owned(),
            editor_id: "RtArmorScript".to_owned(),
        });
        s.names.sort();
        s.base_scripts.insert(key(f::ARMOR), key(ARMOR_SCRIPT));
        s.scripts.insert(
            key(ARMOR_SCRIPT),
            SourceScript {
                editor_id: Some("RtArmorScript".to_owned()),
                script_type: 0,
                body: SourceBody {
                    source: "scn RtArmorScript\nbegin GameMode\nend\n".to_owned(),
                    vars: Vec::new(),
                    references: Vec::new(),
                },
            },
        );
    });
    assert_eq!(unblocked.out.lowered.files, plain.out.lowered.files);
    assert_eq!(unblocked.module.globals, plain.module.globals);
}

#[test]
fn on_add_fires_for_an_item_a_script_gives() {
    // The merchant's code gives the player the misc item (`AddItem`).
    let built = world_with(
        "set RtResult to player.GetItemCount RtArmor\n\
         if RtResult2 == 0\n  player.AddItem RtMisc 1\n  set RtResult2 to 1\nendif\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    let mut watcher = load_watcher(&built, &mut world);
    poll(&mut world, &mut watcher);
    assert_eq!(world.globals[built.result(1)], 0);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.carried(DUDE).len(), 1, "AddItem gave it");
    poll(&mut world, &mut watcher);
    poll(&mut world, &mut watcher);
    assert_eq!(world.globals[built.result(1)], 1, "OnAdd once");
}

/// The merchant's `GameMode` body with the misc item as ammunition of 12
/// rounds a pack (or of no pack size known), the player holding `packs` of
/// it, after one tick; the world and the two results.
fn rounds(script: &str, known: bool, packs: usize) -> (World, i32, i32) {
    // Both result globals exist whatever the script names.
    let script = format!("set RtResult to RtResult + 0\nset RtResult2 to RtResult2 + 0\n{script}");
    let built = build_with(&script, |_, facts| {
        if known {
            facts.packs.insert(rt_support::pid(f::MISC), 12);
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    for _ in 0..packs {
        world.give(DUDE, f::MISC);
    }
    built.tick(&mut world, &mut merchant);
    let results = (
        world.globals[built.result(1)],
        world.globals[built.result(2)],
    );
    (world, results.0, results.1)
}

/// The quantity operand of each call of `word`, in order.
fn quantities(world: &World, word: &str) -> Vec<i32> {
    world.calls_of(word).iter().map(|ops| ops[2]).collect()
}

#[test]
fn scripts_give_the_packs_that_hold_the_rounds() {
    let script = "set RtResult to 25\n\
         player.AddItem RtMisc 36\n\
         player.AddItem RtMisc 37\n\
         player.AddItem RtMisc 1\n\
         player.AddItem RtMisc RtResult\n\
         player.AddItem RtArmor 3\n";
    let (world, ..) = rounds(script, true, 0);
    assert_eq!(
        quantities(&world, "add_mult_objs_to_inven"),
        [3, 4, 1, 3, 3],
        "36, 37, 1 and 25 rounds of 12 a pack; armour one for one"
    );
    let (world, ..) = rounds(script, false, 0);
    assert_eq!(
        quantities(&world, "add_mult_objs_to_inven"),
        [36, 37, 1, 25, 3],
        "an item with no pack size is counted one for one"
    );
}

#[test]
fn a_count_reads_rounds_and_takes_back_what_it_read() {
    let (world, held, few) = rounds(
        "set RtResult to player.GetItemCount RtMisc\n\
         if player.GetItemCount RtMisc < 24\n  set RtResult2 to 1\nendif\n\
         player.RemoveItem RtMisc RtResult\n",
        true,
        2,
    );
    assert_eq!((held, few), (24, 0), "two packs of 12");
    assert_eq!(
        quantities(&world, "rm_mult_objs_from_inven"),
        [2],
        "the whole count is the two packs"
    );
    let (world, ..) = rounds("player.RemoveItem RtMisc 13\n", true, 2);
    assert_eq!(quantities(&world, "rm_mult_objs_from_inven"), [2]);
    let (_, none, few) = rounds(
        "set RtResult to player.GetItemCount RtMisc\n\
         if player.GetItemCount RtMisc < 24\n  set RtResult2 to 1\nendif\n",
        true,
        0,
    );
    assert_eq!((none, few), (0, 1));
}

#[test]
fn placed_rounds_are_packs_too() {
    let (world, ..) = rounds("PlaceAtMe RtMisc 13\n", true, 0);
    assert_eq!(world.calls_of("create_object_sid").len(), 2);
}
