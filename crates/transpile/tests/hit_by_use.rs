//! A click with a weapon in hand is the hit with that weapon (contracts
//! 14.118): the engine attacks critters only, so this is how an `OnHitWith`
//! block of a thing hears anything but an explosion. A target that sets
//! itself destroyed is an item here, so its click is a pickup.

mod support;

use support::{DUDE, Event, Instance, Obj, World, town_facts};
use transpile::ir::{
    BaseFiles, FormKey, PlacedKind, PlacedObject, ScriptKind, SimConfig, SimId, SimKind,
};
use transpile::lower_layer;
use transpile::obscript::{self, NameTable, ScriptInput};
use transpile::testkit;
use transpile::texts::TextTable;

const PICKUP: &str = "pickup_p_proc";
const TARGET: u32 = 40;
const RIFLE: (u32, i32) = (41, 0x0000_0777);
const KNIFE: (u32, i32) = (42, 0x0000_0778);
const SCRIPT: u32 = 43;

const SOURCE: &str = "\
scn TestBottleScript
begin OnLoad
    SetDestroyed 1
end
begin OnHitWith
    if Player.IsWeaponOut == 1 && Player.GetWeaponAnimType > 3 && Player.GetWeaponAnimType < 9
        SetStage TestQuest 10
    endif
end
begin OnHitWith TestRifles
    SetStage TestQuest 20
end
begin OnActivate
    SetDestroyed 0
    Activate
end
";

struct Bottle {
    world: World,
    program: Instance,
    stage: usize,
}

impl Bottle {
    fn new() -> Self {
        let key = |id| FormKey::new("testtown.esm", id);
        let (base, reference, script) = (key(0x9200), key(0x9201), key(0x9202));
        let (rifle, knife, list) = (key(0x9203), key(0x9204), key(0x9205));
        let script_id = SimId::of(SimKind::Script, &script);
        let quest = testkit::key(testkit::forms::QUEST);
        let mut module = testkit::town();
        let mut facts = town_facts(false);
        let mut names = NameTable::new();
        names.set_plugins(vec!["testtown.esm".into()]);
        names.add_form("TestQuest", quest.clone(), "QUST");
        names.add_form("TestRifles", list.clone(), "FLST");
        let compiled = obscript::compile(
            &ScriptInput {
                id: script_id.clone(),
                editor_id: "TestBottleScript".into(),
                kind: ScriptKind::Object,
                source: SOURCE,
                declared: &[],
                references: &[],
                quest: None,
                implicit: None,
            },
            &names,
            &mut TextTable::new(),
        );
        module.scripts.insert(script_id.clone(), compiled.script);
        module.destroyed.insert(reference.clone(), false);
        module.runtime.lists.insert(list, vec![rifle.clone()]);
        module.runtime.hit_weapons.insert(rifle.clone(), 5);
        module.runtime.hit_weapons.insert(knife.clone(), 1);
        facts.base_scripts.insert(base.clone(), script_id);
        facts.pids.insert(base.clone(), SCRIPT);
        facts.pids.insert(rifle, RIFLE.1 as u32);
        facts.pids.insert(knife, KNIFE.1 as u32);
        facts.placement.objects.push(PlacedObject {
            map: testkit::MAP.into(),
            map_number: 1,
            hex: 20_120,
            kind: PlacedKind::Item,
            reference: Some(reference),
            base: Some(base.clone()),
            pid: Some(SCRIPT),
            ..PlacedObject::default()
        });
        let out = lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("the target lowers");
        let plan = out
            .plan
            .programs
            .iter()
            .find(|p| p.owner == base.to_string())
            .expect("the target has a program");
        let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        support::assert_program_ok(&plan.stem, bytes);
        let stage = module
            .globals_in_allocation_order()
            .iter()
            .position(|g| g.name.ends_with("_STAGE") && g.id.form == quest)
            .expect("the quest has a stage global");
        let mut world = World::new(module.globals.len(), plan.local_vars as usize);
        world.self_obj = TARGET;
        for (id, pid) in [(TARGET, 0), RIFLE, KNIFE] {
            world.objects.insert(
                id,
                Obj {
                    pid,
                    ..Obj::default()
                },
            );
        }
        let mut program = Instance::load("bottle", bytes, &mut world);
        program.call(&mut world, "map_enter_p_proc");
        Self {
            world,
            program,
            stage,
        }
    }

    /// Runs `procedure` for `source` with `held` in the hand; (the quest's
    /// stage, whether the engine's default was stopped).
    fn run(&mut self, procedure: &str, source: u32, held: u32) -> (i32, bool) {
        self.world.source_obj = source;
        self.world.hands = [held, 0];
        self.world.globals[self.stage] = 0;
        self.world.transcript.clear();
        self.program.call(&mut self.world, procedure);
        (
            self.world.globals[self.stage],
            self.world.transcript.contains(&Event::Overrides),
        )
    }
}

#[test]
fn a_click_with_a_rifle_is_the_hit_on_a_destroyed_item() {
    let mut bottle = Bottle::new();
    assert_eq!(bottle.run(PICKUP, DUDE, RIFLE.0), (20, true));
}

#[test]
fn a_weapon_the_script_does_not_count_changes_nothing_and_takes_nothing() {
    let mut bottle = Bottle::new();
    assert_eq!(bottle.run(PICKUP, DUDE, KNIFE.0), (0, true));
}

#[test]
fn with_no_weapon_a_destroyed_item_stays_until_a_script_frees_it() {
    let mut bottle = Bottle::new();
    assert_eq!(bottle.run(PICKUP, DUDE, 0), (0, true), "not taken");
    // A script's `Activate` goes through, and frees it.
    bottle.run("use_p_proc", TARGET + 100, 0);
    assert_eq!(bottle.run(PICKUP, DUDE, 0), (0, false), "taken");
}
