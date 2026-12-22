//! Items the player uses (contracts 11.12): a weapon's `OnFire` blocks run
//! when the player uses the item the converter made of it, from the item
//! watcher's `HOOK_USEOBJ` procedure, which ends the engine's own use with
//! the item kept. A layer without such an item registers no hook and gets
//! no procedure. Synthetic data, run in the VM.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build_with, f, key, object};
use transpile::ir::{SimId, SimKind};
use transpile::item_events::{ITEM_USED, USE_HOOK, var_global};
use transpile::lowered::ProgramPlan;
use transpile::obscript::DeclaredVar;
use transpile::source::{SourceBody, SourceName, SourceScript};
use vault_vm::WordSet;
use vault_vm::extensions::{self, PushKind};

const PISTOL_SCRIPT: u32 = 0x860;
const RIFLE_SCRIPT: u32 = 0x861;

/// The merchant's code names the pistol, the rifle and the misc item (so
/// the layer carries them); the pistol's script is `pistol`, with a
/// variable `shots`, and the rifle's is `rifle`.
fn world(pistol: &str, rifle: &str) -> Built {
    build_with(
        "set RtResult to player.GetItemCount RtPistol\n\
         set RtResult to player.GetItemCount RtRifle\n\
         set RtResult to player.GetItemCount RtMisc\n",
        |s, _| {
            for (form, base, name, body) in [
                (PISTOL_SCRIPT, f::PISTOL, "RtPistolScript", pistol),
                (RIFLE_SCRIPT, f::RIFLE, "RtRifleScript", rifle),
            ] {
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
                            source: format!("scn {name}\nshort shots\n{body}"),
                            vars: vec![DeclaredVar {
                                index: 1,
                                name: "shots".to_owned(),
                                flags: 1,
                            }],
                            references: Vec::new(),
                        },
                    },
                );
            }
            s.names.sort();
        },
    )
}

fn watcher_plan(built: &Built) -> Option<&ProgramPlan> {
    built.out.plan.programs.iter().find(|p| p.kind == "items")
}

fn watcher(built: &Built) -> (World, Instance) {
    let plan = watcher_plan(built).expect("the item watcher");
    let mut world = World::new(&built.module, 0);
    let instance = Instance::load(&plan.stem, built.bytes(plan), &mut world);
    (world, instance)
}

/// The engine's `HOOK_USEOBJ` chain for `user` using `item`: what the
/// procedure returned, `None` when it left the return unset.
fn use_item(world: &mut World, watcher: &mut Instance, user: u32, item: u32) -> Option<i32> {
    world.hook_args = vec![user as i32, item as i32];
    world.hook_returns.clear();
    watcher.call(world, ITEM_USED);
    world.hook_returns.get(&0).copied()
}

const FIRE: &str = "BEGIN onfire\n  set shots to shots + 1\n  \
                    set RtResult to RtResult + 1\nend\n";

#[test]
fn using_the_item_runs_its_on_fire_block_once_and_keeps_the_item() {
    let built = world(
        FIRE,
        "begin OnFire\n  set RtResult2 to RtResult2 + 1\n  return\nend\n",
    );
    let shots = built.global(&var_global(
        &SimId::of(SimKind::Script, &key(PISTOL_SCRIPT)),
        1,
    ));
    let (mut world, mut watcher) = watcher(&built);
    let (one, two) = (built.result(1), built.result(2));
    let pistol = world.give(DUDE, f::PISTOL);
    let rifle = world.give(DUDE, f::RIFLE);
    // Carrying it, and the watcher's polls, run nothing.
    watcher.call(&mut world, "start");
    assert_eq!((world.globals[one], world.globals[two]), (0, 0));
    // One use, one run; 0 ends the engine's action and keeps the item.
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!((world.globals[one], world.globals[two]), (1, 0));
    watcher.call(&mut world, "start");
    assert_eq!(world.globals[one], 1);
    assert_eq!(world.carried(DUDE).len(), 2);
    // Each item runs its own; a block that returns early still ends it.
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, rifle), Some(0));
    assert_eq!((world.globals[one], world.globals[two]), (1, 1));
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!(world.globals[one], 2);
    assert_eq!(world.globals[shots], 2, "the script's variable is a global");
}

/// A gadget's script that activates somebody or something placed reaches
/// their own program, through the activation mailbox.
#[test]
fn the_block_may_activate_a_placed_reference() {
    let built = world(
        "begin OnFire\n  RtGuardRef.Activate player 1\nend\n",
        "begin GameMode\nend\n",
    );
    let mailbox = built.global(&transpile::actor_state::av_global(
        &key(f::R_GUARD),
        transpile::actor_state::ACTIVATION_AV,
    ));
    let (mut world, mut watcher) = watcher(&built);
    let pistol = world.give(DUDE, f::PISTOL);
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!(world.globals[mailbox], 1, "activated by the player");
}

#[test]
fn another_item_or_another_user_is_left_to_the_engine() {
    let built = world(FIRE, "begin GameMode\nend\n");
    let (mut world, mut watcher) = watcher(&built);
    let pistol = world.give(DUDE, f::PISTOL);
    for (user, item) in [
        (DUDE, world.give(DUDE, f::MISC)),
        (DUDE, world.give(DUDE, f::RIFLE)),
        (object(f::R_GUARD), pistol),
    ] {
        assert_eq!(use_item(&mut world, &mut watcher, user, item), None);
    }
    assert_eq!(world.globals[built.result(1)], 0);
}

#[test]
fn only_a_layer_with_an_on_fire_item_has_the_procedure_and_the_hook() {
    let use_rows = |built: &Built| -> Vec<(String, String)> {
        built
            .out
            .plan
            .hooks
            .iter()
            .filter(|h| h.point == USE_HOOK)
            .map(|h| (h.file.clone(), h.procedure.clone()))
            .collect()
    };
    // With one: the row names the watcher's procedure; the equip half of
    // the same script is polled as before.
    let equip = "begin OnEquip player\n  set RtResult2 to 1\nend\n";
    let with = world(&format!("{FIRE}{equip}"), "begin GameMode\nend\n");
    assert_eq!(
        use_rows(&with),
        [("mxitems.int".to_owned(), ITEM_USED.to_owned())]
    );
    assert_eq!(
        watcher_plan(&with).unwrap().procedures,
        ["root", "start", "it_1", "fi_1", ITEM_USED]
    );
    // A watched item without the block: the watcher as before.
    let without = world(equip, "begin GameMode\nend\n");
    assert!(use_rows(&without).is_empty());
    let plan = watcher_plan(&without).unwrap();
    assert_eq!(plan.procedures, ["root", "start", "it_1"]);
    assert!(!without.asm(plan).contains("hook"));
    // No watched item: no watcher.
    let none = world("begin GameMode\nend\n", "begin GameMode\nend\n");
    assert!(use_rows(&none).is_empty());
    assert!(watcher_plan(&none).is_none());
}

#[test]
fn an_unknown_call_in_the_block_is_reported_and_the_rest_runs() {
    let built = world(
        "begin OnFire\n  RtNoSuchCall\n  set RtResult to 5\nend\n",
        "begin GameMode\nend\n",
    );
    let about: Vec<String> = built.module.scripts[&SimId::of(SimKind::Script, &key(PISTOL_SCRIPT))]
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect();
    assert!(
        about.iter().any(|m| m.contains("RtNoSuchCall")),
        "{about:?}"
    );
    assert!(
        about.iter().all(|m| !m.contains("is not run in Pass 2")),
        "{about:?}"
    );
    let (mut world, mut watcher) = watcher(&built);
    let pistol = world.give(DUDE, f::PISTOL);
    assert_eq!(use_item(&mut world, &mut watcher, DUDE, pistol), Some(0));
    assert_eq!(world.globals[built.result(1)], 5);
}

#[test]
fn the_hook_words_are_the_engines() {
    let words = WordSet::FALLOUT2.with_mods(true);
    for (word, number) in transpile::codegen::words::HOOK.iter().zip([0x8306, 0x8308]) {
        assert_eq!(
            transpile::codegen::WORDS.word_named(word.name),
            Some(number)
        );
        let spec = extensions::opcode_in(&words, number).expect("a manifest word");
        assert_eq!(spec.name, word.name);
        assert_eq!(spec.operands.len(), usize::from(word.args));
        assert_eq!(spec.push != PushKind::None, word.push);
    }
    // The engine's point: (user, object used), one return.
    let point = vault_vm::sfall::hook_row(18).expect("the hook");
    assert_eq!(point.name, USE_HOOK);
}
