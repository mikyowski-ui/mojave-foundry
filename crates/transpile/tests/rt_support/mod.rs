//! A small synthetic world for the runtime-state tests (contracts 11.11):
//! a plugin of invented records built in memory as a [`SimSource`] (no
//! MIR, no game data), lowered by the real lowering, and a VM host that
//! runs the generated programs with the engine's own loader, machine and
//! stack model, keeping what the words this lowering uses change.

#![allow(dead_code)]

#[path = "../support/critical.rs"]
pub mod critical;

use std::collections::{BTreeMap, BTreeSet};

use transpile::ir::{
    BaseFiles, FormKey, Module, PlacedKind, PlacedObject, Placement, SimConfig, SimId, SimKind,
    SimSlice,
};
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::obscript::DeclaredVar;
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceFaction, SourceGlobal, SourceLeveled,
    SourceLogEntry, SourceMarker, SourceName, SourceObjective, SourceQuest, SourceRef,
    SourceReputation, SourceScript, SourceStage,
};
use transpile::{build_module, lower_layer};
use vault_vm::extensions::{self, PushKind};
use vault_vm::stack_check::{self, Table};
use vault_vm::{ExternalValue, IntProgram, RunOutcome, Value, Vm, VmError, VmHost, WordSet};

pub const PLUGIN: &str = "RtTest.esm";
pub const MAP: &str = "rttest";

pub mod f {
    #![allow(missing_docs)]
    pub const MERCHANT: u32 = 0x800;
    pub const MERCHANT_SCRIPT: u32 = 0x801;
    pub const GUARD: u32 = 0x802;
    pub const PLAYER_FACTION: u32 = 0x810;
    pub const TOWN_FACTION: u32 = 0x811;
    pub const GANG_FACTION: u32 = 0x812;
    pub const REP: u32 = 0x820;
    pub const PERK: u32 = 0x821;
    pub const ARMOR: u32 = 0x830;
    pub const RIFLE: u32 = 0x831;
    pub const PISTOL: u32 = 0x832;
    pub const GUNS: u32 = 0x833;
    pub const GUN_LIST_NESTED: u32 = 0x834;
    pub const LEVELED: u32 = 0x835;
    pub const MISC: u32 = 0x836;
    pub const QUEST: u32 = 0x840;
    pub const RESULT: u32 = 0x850;
    pub const RESULT2: u32 = 0x851;
    pub const R_MERCHANT: u32 = 0xC00;
    pub const R_GUARD: u32 = 0xC01;
    pub const R_MARKER: u32 = 0xC02;
    pub const R_HIDDEN_MARKER: u32 = 0xC03;
}

pub fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

pub fn pid(base: u32) -> u32 {
    match base {
        f::ARMOR => 0x0000_0201,
        f::RIFLE => 0x0000_0202,
        f::PISTOL => 0x0000_0203,
        f::MISC => 0x0000_0204,
        f::MERCHANT => 0x0100_0001,
        f::GUARD => 0x0100_0002,
        _ => 0,
    }
}

/// The world object id of a placed reference.
pub fn object(reference: u32) -> u32 {
    match reference {
        f::R_MERCHANT => 101,
        f::R_GUARD => 102,
        _ => 103,
    }
}

/// The source: a merchant (object script `script`) and a guard, three
/// factions (the player's, the town's with a team, a gang), a reputation
/// of scale 40, a perk, armour and two guns in a nested form list, a
/// leveled NPC list, a quest with two objectives, two map markers (one
/// visible from the start) and two result globals.
pub fn source(script: &str) -> (SimSource, SimSlice) {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![PLUGIN.to_ascii_lowercase()],
        ..SimSource::default()
    };
    let named: &[(u32, &str, &str)] = &[
        (f::MERCHANT, "NPC_", "RtMerchant"),
        (f::MERCHANT_SCRIPT, "SCPT", "RtMerchantScript"),
        (f::GUARD, "NPC_", "RtGuard"),
        (f::PLAYER_FACTION, "FACT", "PlayerFaction"),
        (f::TOWN_FACTION, "FACT", "RtTownFaction"),
        (f::GANG_FACTION, "FACT", "RtGangFaction"),
        (f::REP, "REPU", "RtRep"),
        (f::PERK, "PERK", "RtPerk"),
        (f::ARMOR, "ARMO", "RtArmor"),
        (f::RIFLE, "WEAP", "RtRifle"),
        (f::PISTOL, "WEAP", "RtPistol"),
        (f::GUNS, "FLST", "RtGuns"),
        (f::GUN_LIST_NESTED, "FLST", "RtAllGear"),
        (f::LEVELED, "LVLN", "RtLeveledGuard"),
        (f::MISC, "MISC", "RtMisc"),
        (f::QUEST, "QUST", "RtQuest"),
        (f::RESULT, "GLOB", "RtResult"),
        (f::RESULT2, "GLOB", "RtResult2"),
        (f::R_MERCHANT, "ACHR", "RtMerchantRef"),
        (f::R_GUARD, "ACHR", "RtGuardRef"),
        (f::R_MARKER, "REFR", "RtMarkerRef"),
        (f::R_HIDDEN_MARKER, "REFR", "RtHiddenMarkerRef"),
    ];
    for &(id, sig, name) in named {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    for (r, base) in [(f::R_MERCHANT, f::MERCHANT), (f::R_GUARD, f::GUARD)] {
        s.refs.insert(
            key(r),
            SourceRef {
                sig: "ACHR".to_owned(),
                editor_id: named.iter().find(|n| n.0 == r).map(|n| n.2.to_owned()),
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
        s.ref_bases.insert(key(r), key(base));
        s.unique_refs.insert(key(base), key(r));
        s.bases.insert(
            key(base),
            SourceBase {
                sig: "NPC_".to_owned(),
                editor_id: None,
                script: (base == f::MERCHANT).then(|| key(f::MERCHANT_SCRIPT)),
            },
        );
    }
    s.base_scripts
        .insert(key(f::MERCHANT), key(f::MERCHANT_SCRIPT));
    s.actors.insert(
        key(f::MERCHANT),
        SourceActor {
            editor_id: Some("RtMerchant".to_owned()),
            sig: "NPC_".to_owned(),
            script: Some(key(f::MERCHANT_SCRIPT)),
            packages: Vec::new(),
            factions: vec![(key(f::TOWN_FACTION), 1)],
            voice: None,
            race: None,
            class: None,
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    s.actors.insert(
        key(f::GUARD),
        SourceActor {
            editor_id: Some("RtGuard".to_owned()),
            sig: "NPC_".to_owned(),
            script: None,
            packages: Vec::new(),
            factions: vec![(key(f::GANG_FACTION), 0)],
            voice: None,
            race: None,
            class: None,
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    s.scripts.insert(
        key(f::MERCHANT_SCRIPT),
        SourceScript {
            editor_id: Some("RtMerchantScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: format!("scn RtMerchantScript\nshort s\nbegin GameMode\n{script}\nend\n"),
                vars: vec![DeclaredVar {
                    index: 1,
                    name: "s".to_owned(),
                    flags: 1,
                }],
                references: Vec::new(),
            },
        },
    );
    for faction in [f::PLAYER_FACTION, f::TOWN_FACTION, f::GANG_FACTION] {
        s.factions.insert(
            key(faction),
            SourceFaction {
                editor_id: named
                    .iter()
                    .find(|n| n.0 == faction)
                    .map(|n| n.2.to_owned()),
                flags: 0,
                flags2: 0,
                relations: Vec::new(),
            },
        );
    }
    s.reputations.insert(
        key(f::REP),
        SourceReputation {
            editor_id: Some("RtRep".to_owned()),
            value: 40.0,
        },
    );
    s.form_lists
        .insert(key(f::GUNS), vec![key(f::RIFLE), key(f::PISTOL)]);
    s.form_lists
        .insert(key(f::GUN_LIST_NESTED), vec![key(f::ARMOR), key(f::GUNS)]);
    s.leveled_actors.insert(
        key(f::LEVELED),
        SourceLeveled {
            chance_none: 0,
            flags: 0,
            entries: vec![(5, key(f::MERCHANT), 1), (1, key(f::GUARD), 2)],
        },
    );
    for (marker, flags) in [(f::R_MARKER, 0u8), (f::R_HIDDEN_MARKER, 0x01)] {
        s.map_markers.insert(
            key(marker),
            SourceMarker {
                editor_id: None,
                flags,
                cell: None,
            },
        );
    }
    for global in [f::RESULT, f::RESULT2] {
        s.globals.insert(
            key(global),
            SourceGlobal {
                editor_id: named.iter().find(|n| n.0 == global).map(|n| n.2.to_owned()),
                kind: 'l',
                value: 0.0,
            },
        );
    }
    let entry = SourceLogEntry {
        flags: 0,
        conditions: Vec::new(),
        text: Some("Stage.".to_owned()),
        script: None,
        next_quest: None,
    };
    s.quests.insert(
        key(f::QUEST),
        SourceQuest {
            editor_id: Some("RtQuest".to_owned()),
            name: Some("Quest".to_owned()),
            script: None,
            flags: 0,
            priority: 50,
            delay: None,
            stages: vec![SourceStage {
                index: 10,
                entries: vec![entry],
            }],
            objectives: [10, 20]
                .into_iter()
                .map(|index| SourceObjective {
                    index,
                    text: Some("Objective.".to_owned()),
                    targets: Vec::new(),
                })
                .collect(),
            conditions: Vec::new(),
        },
    );
    let objects = vec![
        PlacedObject {
            map: MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex: 20_100,
            kind: PlacedKind::Critter,
            object_id: Some(object(f::R_MERCHANT) - 100),
            pid: Some(pid(f::MERCHANT)),
            reference: Some(key(f::R_MERCHANT)),
            base: Some(key(f::MERCHANT)),
            ..PlacedObject::default()
        },
        PlacedObject {
            map: MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex: 20_104,
            kind: PlacedKind::Critter,
            object_id: Some(object(f::R_GUARD) - 100),
            pid: Some(pid(f::GUARD)),
            reference: Some(key(f::R_GUARD)),
            base: Some(key(f::GUARD)),
            ..PlacedObject::default()
        },
    ];
    let slice = SimSlice {
        name: MAP.to_owned(),
        placement: Placement::new(objects),
        ..SimSlice::default()
    };
    (s, slice)
}

/// A built and lowered world.
pub struct Built {
    pub module: Module,
    pub out: LowerOutput,
}

/// The facts: the placement and the items' PIDs; `marker_areas` as given.
pub fn facts(slice: &SimSlice) -> LowerFacts {
    let mut facts = LowerFacts {
        placement: slice.placement.clone(),
        ..LowerFacts::default()
    };
    for item in [f::ARMOR, f::RIFLE, f::PISTOL, f::MISC] {
        facts.pids.insert(key(item), pid(item));
    }
    facts
}

/// Builds and lowers the world with the merchant's `GameMode` body.
pub fn build_with(script: &str, edit: impl FnOnce(&mut SimSource, &mut LowerFacts)) -> Built {
    let (mut source, slice) = source(script);
    let mut facts = facts(&slice);
    edit(&mut source, &mut facts);
    let module = build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
        }
    }
    Built { module, out }
}

pub fn build(script: &str) -> Built {
    build_with(script, |_, _| {})
}

/// [`build`] with `extra` placed too (in the slice and the facts).
pub fn build_placing(script: &str, extra: PlacedObject) -> Built {
    let (source, mut slice) = source(script);
    slice.placement.objects.push(extra);
    let facts = facts(&slice);
    let module = build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    Built { module, out }
}

impl Built {
    /// The index of a global.
    pub fn global(&self, id: &SimId) -> usize {
        self.module
            .globals_in_allocation_order()
            .iter()
            .position(|g| &g.id == id)
            .unwrap_or_else(|| panic!("no global {id}"))
    }

    pub fn has_global(&self, id: &SimId) -> bool {
        self.module.globals.contains_key(id)
    }

    /// A result global (`RtResult` 1, `RtResult2` 2).
    pub fn result(&self, which: u32) -> usize {
        let form = if which == 1 { f::RESULT } else { f::RESULT2 };
        self.global(&SimId::of(SimKind::Global, &key(form)))
    }

    pub fn program(&self, kind: &str, owner: u32) -> &ProgramPlan {
        self.out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == kind && p.owner == key(owner).to_string())
            .unwrap_or_else(|| panic!("no {kind} program for {owner:#x}"))
    }

    pub fn bytes(&self, plan: &ProgramPlan) -> &[u8] {
        &self.out.lowered.files[&format!("scripts/{}.int", plan.stem)]
    }

    pub fn asm(&self, plan: &ProgramPlan) -> &str {
        &self.out.plan.sources[&plan.stem]
    }

    /// The reason lines of the lowering (folded, dropped and fallback).
    pub fn fallbacks(&self) -> Vec<String> {
        let c = &self.out.plan.counts;
        let mut out = Vec::new();
        for section in [
            &c.dialogue,
            &c.scripts,
            &c.quests,
            &c.state,
            &c.terminals,
            &c.packages,
        ] {
            out.extend(section.reasons.keys().cloned());
        }
        out
    }

    /// A world with every global at its initial value and the merchant's
    /// program loaded (its `start` run).
    pub fn run_merchant(&self) -> (World, Instance) {
        let plan = self.program("critter", f::MERCHANT);
        let mut world = World::new(&self.module, plan.local_vars as usize);
        world.self_obj = object(f::R_MERCHANT);
        let instance = Instance::load(&plan.stem, self.bytes(plan), &mut world);
        (world, instance)
    }

    /// Runs the merchant's `GameMode` once (its `critter_p_proc`, ten
    /// ticks after the last run).
    pub fn tick(&self, world: &mut World, merchant: &mut Instance) {
        world.game_time += 100;
        world.self_obj = object(f::R_MERCHANT);
        merchant.call(world, "critter_p_proc");
    }
}

/// The word set of a converted layer.
pub fn words() -> WordSet {
    WordSet::FALLOUT2.with_mods(true)
}

/// Both the loader and the engine's stack model accept the program, under
/// the Fallout 2 word set and under sfall mode's (`--sfall`, every engine
/// run of a converted layer), as the engine checks a layer's script at load.
pub fn assert_program_ok(name: &str, bytes: &[u8]) -> IntProgram {
    let sfall = WordSet::FALLOUT2_SFALL.with_mods(true);
    IntProgram::parse_in(bytes, &sfall, false)
        .unwrap_or_else(|e| panic!("{name}: the sfall mode loader refuses it: {e}"));
    let program = IntProgram::parse_in(bytes, &words(), false)
        .unwrap_or_else(|e| panic!("{name}: the loader refuses it: {e}"));
    for set in [words(), sfall] {
        let findings = stack_check::check(
            name,
            &program,
            &Table::new(set.clone()),
            stack_check::exceptions(&set),
        );
        assert!(
            findings.is_empty(),
            "{name}: stack model findings (sfall {}): {}",
            set.sfall(),
            stack_check::summary(&findings)
        );
    }
    assert_eq!(critical::critical_fault(&program), None, "{name}");
    program
}

/// A world object.
#[derive(Debug, Clone, Default)]
pub struct Obj {
    pub pid: i32,
    pub hex: i32,
    pub elevation: i32,
    pub open: bool,
    pub locked: bool,
    /// Worn armour, right hand, left hand: item object ids (0 none).
    pub slots: [u32; 3],
    /// Carried item objects, in order.
    pub inventory: Vec<u32>,
    /// `critter_state`'s damage bits (crippled limbs, blind).
    pub damage: i32,
}

/// The Fallout 2 item subtype of a test PID (0 armour, 3 weapon, 5 misc).
pub fn subtype(pid: i32) -> i32 {
    match pid as u32 {
        p if p == self::pid(f::ARMOR) => 0,
        p if p == self::pid(f::RIFLE) || p == self::pid(f::PISTOL) => 3,
        p if p == self::pid(f::MISC) => 5,
        _ => -1,
    }
}

/// The player object.
pub const DUDE: u32 = 1;

/// The test host.
#[derive(Debug, Default)]
pub struct World {
    pub globals: Vec<i32>,
    pub locals: Vec<i32>,
    pub objects: BTreeMap<u32, Obj>,
    pub self_obj: u32,
    pub game_time: i32,
    /// What `game_time_hour` gives; noon when not set.
    pub hour: Option<i32>,
    pub exports: BTreeMap<Vec<u8>, i32>,
    /// The player's level, SPECIAL stats (Fallout 2 numbers) and skills.
    pub level: i32,
    pub stats: BTreeMap<i32, i32>,
    /// What the engine answers for stat 35 (current hit points) by object:
    /// a missing one answers 0, as the engine does today (contracts 14.73).
    pub hp_now: BTreeMap<u32, i32>,
    /// Stat 7 (maximum hit points) by object; a missing one answers 5 (the
    /// player's `stats[7]`).
    pub hp_max: BTreeMap<u32, i32>,
    /// The state of `random` (a fixed sequence: tests count outcomes).
    pub rng: Option<u64>,
    pub skills: BTreeMap<i32, i32>,
    /// The player's tagged skills: two points of skill for one invested.
    pub tagged: BTreeSet<i32>,
    /// What each `mod_character_editor` gives, in order; 1 (Done) when it
    /// runs out.
    pub editor_results: std::collections::VecDeque<i32>,
    /// Every host call: (word, operands in call order).
    pub calls: Vec<(String, Vec<i32>)>,
    /// `critter_add_trait(obj, 1, 6, team)`: team by object.
    pub teams: BTreeMap<u32, i32>,
    /// `create_object_sid`: (pid, tile, elevation, sid).
    pub created: Vec<(i32, i32, i32, i32)>,
    /// `mark_area_known(0, area, state)`: (area, state).
    pub areas: Vec<(i32, i32)>,
    pub barters: u32,
    /// A talk window is open: the engine takes no attack then.
    pub in_dialogue: bool,
    pub attacks: Vec<(u32, u32)>,
    /// `critter_set_flee_state`.
    pub fleeing: Vec<u32>,
    /// `party_add` / `party_remove`: the party.
    pub party: std::collections::BTreeSet<u32>,
    /// `critter_stop_attacking`: the critters told to stop.
    pub stopped: Vec<u32>,
    /// What `source_obj` gives (0: none).
    pub source_obj: u32,
    /// What `fixed_param` gives (a timer event's number).
    pub fixed_param: i32,
    /// What `mod_get_hook_arg` gives, by index (0 past the end).
    pub hook_args: Vec<i32>,
    /// The strength of people other than the player, else 5.
    pub strengths: BTreeMap<u32, i32>,
    /// `mod_set_hook_return`: the value of each return set, by index.
    pub hook_returns: BTreeMap<i32, i32>,
    /// What `cur_map_index` gives (1 unless a test moves the player).
    pub map_index: i32,
    /// `animate_move_obj_to_tile`: (object, hex); the object moves at once.
    pub moves: Vec<(u32, i32)>,
    /// Objects `animate_move_obj_to_tile` finds no route for: they stay
    /// where they stand (a critter fills the only aisle).
    pub no_route: std::collections::BTreeSet<u32>,
    /// The ground, for the engine's own search of 2,000 slots: who gets no
    /// route on it stays, who gets one is busy in that tick (`anim_busy`).
    pub ground: Option<transpile::long_ways::Ground>,
    /// With a ground: who set off, and at what game time.
    pub set_off: BTreeMap<u32, i32>,
    /// `float_msg`: the objects a line floated over, in order.
    pub floats: Vec<u32>,
    /// What the message window was told (`display_msg`).
    pub displayed: Vec<String>,
    /// `dialogue_system_enter`: the objects that asked, in order.
    pub dialogue_requests: Vec<u32>,
    /// The objects whose hidden flag is set.
    pub hidden: std::collections::BTreeSet<u32>,
    /// Who does not see whom.
    pub unseen: std::collections::BTreeSet<(u32, u32)>,
    /// Who turned which way, in order.
    pub turned: Vec<(u32, i32)>,
    /// What `combat_is_initialized` gives.
    pub combat: bool,
    /// What each `mod_reader_open` gives, in order; -1 (cannot open) when
    /// it runs out.
    pub reader_results: std::collections::VecDeque<i32>,
    /// The readers that opened, in order.
    pub readers_opened: Vec<String>,
    /// Whom `critter_damage` hurts is thrown so: direction and hexes.
    pub thrown: Option<(u8, i32)>,
    /// Who sleeps (`mod_set_sleeping`), and who may not lie down because he
    /// is on the fight's list.
    pub sleepers: std::collections::BTreeSet<u32>,
    pub listed: std::collections::BTreeSet<u32>,
    next_object: u32,
}

/// The direction (0 to 5) whose first step comes nearest to the hex.
pub fn direction(from: i32, to: i32) -> i32 {
    use vault_formats::geometry::HexGrid;
    let left = |d: &i32| {
        let next = HexGrid::step(from, *d as u8, 20).unwrap_or(from);
        HexGrid::lattice_distance(next, to).unwrap_or(9999)
    };
    (0..6).min_by_key(left).unwrap_or(0)
}

impl World {
    pub fn new(module: &Module, locals: usize) -> Self {
        let globals = module
            .globals_in_allocation_order()
            .iter()
            .map(|g| g.initial)
            .collect();
        let mut world = Self {
            globals,
            locals: vec![0; locals],
            level: 1,
            map_index: 1,
            next_object: 1000,
            ..Self::default()
        };
        world.objects.insert(DUDE, Obj::default());
        for (r, base) in [(f::R_MERCHANT, f::MERCHANT), (f::R_GUARD, f::GUARD)] {
            world.objects.insert(
                object(r),
                Obj {
                    pid: pid(base) as i32,
                    hex: 20_100 + (object(r) as i32 - 101) * 4,
                    ..Obj::default()
                },
            );
        }
        world
    }

    /// Puts an item of `base` in a slot of `who` (0 armour, 1 right, 2 left).
    pub fn equip(&mut self, who: u32, slot: usize, base: u32) {
        self.next_object += 1;
        let item = self.next_object;
        self.objects.insert(
            item,
            Obj {
                pid: pid(base) as i32,
                ..Obj::default()
            },
        );
        if let Some(o) = self.objects.get_mut(&who) {
            o.slots[slot] = item;
        }
    }

    /// Gives `who` a carried item of `base`; returns its object.
    pub fn give(&mut self, who: u32, base: u32) -> u32 {
        self.next_object += 1;
        let item = self.next_object;
        self.objects.insert(
            item,
            Obj {
                pid: pid(base) as i32,
                ..Obj::default()
            },
        );
        if let Some(o) = self.objects.get_mut(&who) {
            o.inventory.push(item);
        }
        item
    }

    /// The bases of what `who` carries.
    pub fn carried(&self, who: u32) -> Vec<i32> {
        self.objects.get(&who).map_or_else(Vec::new, |o| {
            o.inventory
                .iter()
                .map(|i| self.objects.get(i).map_or(0, |x| x.pid))
                .collect()
        })
    }

    /// The calls of one word.
    pub fn calls_of(&self, word: &str) -> Vec<Vec<i32>> {
        self.calls
            .iter()
            .filter(|(w, _)| w == word)
            .map(|(_, a)| a.clone())
            .collect()
    }
}

impl VmHost for World {
    fn extension(&mut self, opcode: u16, vm: &mut Vm) -> Result<(), VmError> {
        let call = extensions::decode_in(vm, &words(), opcode)?;
        let name = call.spec.name;
        let n = call.args.len();
        // Operands in call order (the first pushed first).
        let ops: Vec<i32> = (0..n).rev().map(|i| call.int(i)).collect();
        self.calls.push((name.to_owned(), ops.clone()));
        let obj = |i: usize| ops[i] as u32;
        if name == "display_msg"
            && let Some(text) = vm.host_string(call.args[0].value)?
        {
            let text = String::from_utf8_lossy(text).into_owned();
            self.displayed.push(text);
        }
        let value: Option<i32> = match name {
            "global_var" => Some(self.globals[ops[0] as usize]),
            "set_global_var" => {
                self.globals[ops[0] as usize] = ops[1];
                None
            }
            "local_var" => Some(self.locals[ops[0] as usize]),
            "set_local_var" => {
                self.locals[ops[0] as usize] = ops[1];
                None
            }
            "self_obj" => Some(self.self_obj as i32),
            // `METARULE_SKILL_CHECK_TAG`.
            "metarule" if ops[0] == 40 => Some(i32::from(self.tagged.contains(&ops[1]))),
            // The player leaves the character editor with Done, unless a
            // test queued another answer.
            "mod_character_editor" => Some(self.editor_results.pop_front().unwrap_or(1)),
            "source_obj" => Some(self.source_obj as i32),
            "fixed_param" => Some(self.fixed_param),
            "mod_get_hook_arg" => Some(self.hook_args.get(ops[0] as usize).copied().unwrap_or(0)),
            "mod_set_hook_arg" => {
                self.hook_args[ops[0] as usize] = ops[1];
                None
            }
            "mod_set_hook_return" => {
                self.hook_returns.insert(ops[0], ops[1]);
                None
            }
            "dude_obj" => Some(DUDE as i32),
            "tile_distance" => Some(
                vault_formats::geometry::HexGrid::lattice_distance(ops[0], ops[1]).unwrap_or(9999),
            ),
            "anim_busy" => Some(i32::from(
                self.set_off.get(&obj(0)) == Some(&self.game_time),
            )),
            "rotation_to_tile" => Some(direction(ops[0], ops[1])),
            "game_time" => Some(self.game_time),
            "game_time_hour" => Some(self.hour.unwrap_or(1200)),
            "cur_map_index" => Some(self.map_index),
            "combat_is_initialized" => Some(i32::from(self.combat)),
            "mod_reader_open" => {
                let id = match call.text(1) {
                    Some(text) => text.to_vec(),
                    None => vm
                        .host_string(call.args[1].value)?
                        .map(<[u8]>::to_vec)
                        .unwrap_or_default(),
                };
                let result = self.reader_results.pop_front().unwrap_or(-1);
                if result >= 0 {
                    self.readers_opened
                        .push(String::from_utf8_lossy(&id).into_owned());
                }
                Some(result)
            }
            "dialogue_system_enter" => {
                self.dialogue_requests.push(self.self_obj);
                None
            }
            "float_msg" => {
                self.floats.push(obj(0));
                None
            }
            "animate_move_obj_to_tile" => {
                self.moves.push((obj(0), ops[1]));
                let from = self.objects.get(&obj(0)).map_or(0, |o| o.hex);
                let found = self.ground.as_ref().is_none_or(|ground| {
                    let slots = transpile::long_ways::SLOTS;
                    let steps = ground.search(from as u32, ops[1] as u32, slots);
                    steps.is_some_and(|steps| steps > 0)
                });
                if found && self.ground.is_some() {
                    self.set_off.insert(obj(0), self.game_time);
                }
                if found
                    && !self.no_route.contains(&obj(0))
                    && let Some(o) = self.objects.get_mut(&obj(0))
                {
                    o.hex = ops[1];
                }
                None
            }
            "move_to" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    if o.elevation != ops[2] {
                        self.listed.remove(&obj(0));
                    }
                    o.hex = ops[1];
                    o.elevation = ops[2];
                }
                Some(0)
            }
            "tile_distance_objs" => {
                let (a, b) = (self.objects.get(&obj(0)), self.objects.get(&obj(1)));
                Some(match (a, b) {
                    (Some(a), Some(b)) if a.elevation == b.elevation => {
                        vault_formats::geometry::HexGrid::lattice_distance(a.hex, b.hex)
                            .unwrap_or(9999)
                    }
                    _ => 9999,
                })
            }
            "get_pc_stat" => Some(if ops[0] == 1 { self.level } else { 0 }),
            "random" if self.rng.is_some() => {
                let next = self
                    .rng
                    .unwrap_or(0)
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                self.rng = Some(next);
                let span = (ops[1] - ops[0] + 1).max(1) as u64;
                Some(ops[0] + ((next >> 33) % span) as i32)
            }
            "get_critter_stat" if ops[1] == 35 => {
                Some(self.hp_now.get(&obj(0)).copied().unwrap_or(0))
            }
            "get_critter_stat" if ops[1] == 7 && self.hp_max.contains_key(&obj(0)) => {
                Some(self.hp_max[&obj(0)])
            }
            "get_critter_stat" => Some(if obj(0) == DUDE {
                *self.stats.get(&ops[1]).unwrap_or(&5)
            } else if ops[1] == 0 {
                self.strengths.get(&obj(0)).copied().unwrap_or(5)
            } else {
                5
            }),
            "has_skill" => Some(if obj(0) == DUDE {
                *self.skills.get(&ops[1]).unwrap_or(&10)
            } else {
                10
            }),
            "set_critter_stat" => {
                if obj(0) == DUDE {
                    *self.stats.entry(ops[1]).or_insert(5) += ops[2];
                    Some(0)
                } else {
                    Some(-1)
                }
            }
            "critter_mod_skill" => {
                if obj(0) == DUDE && ops[2] > 0 {
                    let each = if self.tagged.contains(&ops[1]) { 2 } else { 1 };
                    *self.skills.entry(ops[1]).or_insert(10) += ops[2] * each;
                }
                Some(0)
            }
            "critter_inven_obj" if ops[1] == -2 => {
                Some(self.objects.get(&obj(0)).map_or(0, |o| o.inventory.len()) as i32)
            }
            "critter_inven_obj" => Some(
                self.objects
                    .get(&obj(0))
                    .and_then(|o| o.slots.get(ops[1] as usize).copied())
                    .unwrap_or(0) as i32,
            ),
            "obj_pid" => Some(self.objects.get(&obj(0)).map_or(-1, |o| o.pid)),
            "obj_is_open" => Some(i32::from(self.objects.get(&obj(0)).is_some_and(|o| o.open))),
            "obj_is_locked" => Some(i32::from(
                self.objects.get(&obj(0)).is_some_and(|o| o.locked),
            )),
            "obj_lock" | "obj_unlock" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.locked = name == "obj_lock";
                }
                None
            }
            // A locked one is refused, as the engine refuses it.
            "obj_open" | "obj_close" => {
                if let Some(o) = self.objects.get_mut(&obj(0)).filter(|o| !o.locked) {
                    o.open = name == "obj_open";
                }
                None
            }
            "tile_num_in_direction" => Some(
                vault_formats::geometry::HexGrid::step(ops[0], ops[1] as u8, ops[2]).unwrap_or(-1),
            ),
            "tile_contains_pid_obj" => Some(
                self.objects
                    .iter()
                    .find(|(_, o)| (o.hex, o.elevation, o.pid) == (ops[0], ops[1], ops[2]))
                    .map_or(0, |(id, _)| *id as i32),
            ),
            // The next critter on a hex, in the objects' order.
            "metarule3" if ops[0] == 106 => Some(
                self.objects
                    .iter()
                    .filter(|(id, o)| **id == DUDE || o.pid >> 24 == 1)
                    .filter(|(_, o)| (o.hex, o.elevation) == (ops[1], ops[2]))
                    .map(|(id, _)| *id as i32)
                    .find(|id| *id > ops[3])
                    .unwrap_or(0),
            ),
            "tile_num" => Some(self.objects.get(&obj(0)).map_or(-1, |o| o.hex)),
            "elevation" => Some(self.objects.get(&obj(0)).map_or(0, |o| o.elevation)),
            "critter_add_trait" => {
                if (ops[1], ops[2]) == (1, 6) {
                    self.teams.insert(obj(0), ops[3]);
                }
                Some(-1)
            }
            "create_object_sid" => {
                self.created.push((ops[0], ops[1], ops[2], ops[3]));
                self.next_object += 1;
                let id = self.next_object;
                self.objects.insert(
                    id,
                    Obj {
                        pid: ops[0],
                        hex: ops[1],
                        elevation: ops[2],
                        ..Obj::default()
                    },
                );
                Some(id as i32)
            }
            "mark_area_known" => {
                if ops[0] == 0 {
                    self.areas.push((ops[1], ops[2]));
                }
                None
            }
            "gdialog_barter" => {
                self.barters += 1;
                None
            }
            "start_gdialog" | "end_dialogue" => {
                self.in_dialogue = name == "start_gdialog";
                None
            }
            "attack_setup" if self.in_dialogue => None,
            "attack_setup" => {
                self.attacks.push((obj(0), obj(1)));
                None
            }
            "obj_can_see_obj" => Some(i32::from(!self.unseen.contains(&(obj(0), obj(1))))),
            "anim" if ops[1] == 1000 => {
                self.turned.push((obj(0), ops[2]));
                None
            }
            // The team: the player's 0, others' as given, else the default.
            "has_trait" if (ops[0], ops[2]) == (1, 6) => Some(
                self.teams
                    .get(&obj(1))
                    .copied()
                    .unwrap_or(if obj(1) == DUDE { 0 } else { 99 }),
            ),
            // No test object here is hidden.
            "has_trait" if (ops[0], ops[2]) == (1, 666) => {
                Some(i32::from(!self.hidden.contains(&obj(1))))
            }
            "script_action" => Some(0),
            "critter_state" => Some(self.objects.get(&obj(0)).map_or(1, |o| o.damage)),
            "mod_is_sleeping" => Some(i32::from(self.sleepers.contains(&obj(0)))),
            "mod_set_sleeping" => {
                let lies = ops[1] != 0;
                if lies && self.combat && self.listed.contains(&obj(0)) {
                    Some(0)
                } else if lies {
                    Some(i32::from(self.sleepers.insert(obj(0))))
                } else {
                    Some(i32::from(self.sleepers.remove(&obj(0))))
                }
            }
            // As the engine has it, where a test keeps hit points: off the
            // armour (threshold 5, resistance 5 here) unless past it.
            "critter_damage" => {
                if let Some(hp) = self.hp_now.get_mut(&obj(0)) {
                    let mut net = ops[1];
                    if ops[2] & 0x100 == 0 {
                        net -= 5;
                        net -= net * 5 / 100;
                    }
                    *hp -= net.max(0);
                }
                if let (Some((side, far)), Some(o)) = (self.thrown, self.objects.get_mut(&obj(0)))
                    && let Ok(hex) = vault_formats::geometry::HexGrid::step(o.hex, side, far)
                {
                    o.hex = hex;
                }
                None
            }
            // Its answer is what the engine gives, a status.
            "critter_heal" if self.hp_now.contains_key(&obj(0)) => {
                let full = self.hp_max.get(&obj(0)).copied().unwrap_or(i32::MAX);
                let hp = self.hp_now.entry(obj(0)).or_default();
                *hp = (*hp).saturating_add(ops[1]).min(full);
                Some(0)
            }
            "mod_critter_heal_injury" => {
                let mut cleared = 0;
                if let Some(o) = self.objects.get_mut(&obj(0))
                    && o.damage & 1 == 0
                {
                    cleared = o.damage & ops[1] & 0x7c;
                    o.damage &= !cleared;
                }
                Some(cleared)
            }
            "critter_injure" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.damage |= ops[1] & 0x7c;
                }
                None
            }
            "rm_obj_from_inven" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.inventory.retain(|i| *i != obj(1));
                    for slot in &mut o.slots {
                        if *slot == obj(1) {
                            *slot = 0;
                        }
                    }
                }
                None
            }
            "add_obj_to_inven" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.inventory.push(obj(1));
                }
                None
            }
            "inven_unwield" => {
                let me = self.self_obj;
                if let Some(o) = self.objects.get_mut(&me) {
                    o.slots[1] = 0;
                    o.slots[2] = 0;
                }
                None
            }
            "party_add" => {
                self.party.insert(obj(0));
                None
            }
            "party_remove" => {
                self.party.remove(&obj(0));
                None
            }
            "critter_set_flee_state" => {
                self.fleeing.push(obj(0));
                None
            }
            "critter_stop_attacking" => {
                self.stopped.push(obj(0));
                None
            }
            "terminate_combat" => {
                self.combat = false;
                None
            }
            "inven_cmds" => Some(
                self.objects
                    .get(&obj(0))
                    .and_then(|o| o.inventory.get(ops[2] as usize).copied())
                    .unwrap_or(0) as i32,
            ),
            "party_member_obj" => Some(
                self.party
                    .iter()
                    .find(|m| self.objects.get(m).is_some_and(|o| o.pid == ops[0]))
                    .map_or(0, |m| *m as i32),
            ),
            "move_obj_inven_to_obj" => {
                if self.objects.contains_key(&obj(1)) && obj(0) != obj(1) {
                    let moved = self
                        .objects
                        .get_mut(&obj(0))
                        .map(|o| {
                            o.slots = Default::default();
                            std::mem::take(&mut o.inventory)
                        })
                        .unwrap_or_default();
                    if let Some(o) = self.objects.get_mut(&obj(1)) {
                        o.inventory.extend(moved);
                    }
                }
                None
            }
            "destroy_object" => {
                for o in self.objects.values_mut() {
                    o.inventory.retain(|i| *i != obj(0));
                }
                self.objects.remove(&obj(0));
                None
            }
            "obj_item_subtype" => Some(self.objects.get(&obj(0)).map_or(-1, |o| subtype(o.pid))),
            "obj_is_carrying_obj_pid" => {
                let n = self
                    .carried(obj(0))
                    .iter()
                    .filter(|p| **p == ops[1])
                    .count();
                Some(n as i32)
            }
            "obj_carrying_pid_obj" => {
                let found = self.objects.get(&obj(0)).and_then(|o| {
                    o.inventory
                        .iter()
                        .find(|i| self.objects.get(i).is_some_and(|x| x.pid == ops[1]))
                        .copied()
                });
                Some(found.unwrap_or(0) as i32)
            }
            "rm_mult_objs_from_inven" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.inventory.retain(|i| *i != obj(1));
                }
                Some(ops[2])
            }
            "add_mult_objs_to_inven" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.inventory.push(obj(1));
                }
                None
            }
            "wield_obj_critter" => {
                let kind = self.objects.get(&obj(1)).map_or(-1, |o| subtype(o.pid));
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    match kind {
                        0 => o.slots[0] = obj(1),
                        3 => o.slots[1] = obj(1),
                        _ => {}
                    }
                }
                None
            }
            _ => None,
        };
        match (call.spec.push, value) {
            (PushKind::None, _) => {}
            (PushKind::Text, _) => {
                let v = vm.intern(b"")?;
                vm.value_stack.push(v)?;
            }
            (_, v) => vm.value_stack.push(Value::integer(v.unwrap_or(0)))?,
        }
        Ok(())
    }

    fn export_variable(&mut self, _owner: u32, name: &[u8]) -> Result<(), VmError> {
        self.exports.entry(name.to_ascii_lowercase()).or_insert(0);
        Ok(())
    }

    fn fetch_variable(&mut self, name: &[u8]) -> Result<ExternalValue, VmError> {
        let v = self
            .exports
            .get(&name.to_ascii_lowercase())
            .copied()
            .unwrap_or(0);
        Ok(ExternalValue::Value(Value::integer(v)))
    }

    fn store_variable(&mut self, name: &[u8], value: ExternalValue) -> Result<(), VmError> {
        if let ExternalValue::Value(v) = value {
            self.exports
                .insert(name.to_ascii_lowercase(), v.payload as i32);
        }
        Ok(())
    }
}

/// One program instance.
pub struct Instance {
    pub vm: Vm,
}

fn run(vm: &mut Vm, world: &mut World) -> RunOutcome {
    for _ in 0..10_000 {
        match vm.run(world, 1000) {
            Ok(RunOutcome::Budget) => {}
            Ok(outcome) => return outcome,
            Err(error) => panic!("VM error: {error}"),
        }
    }
    panic!("the program did not finish");
}

impl Instance {
    pub fn load(name: &str, bytes: &[u8], world: &mut World) -> Self {
        let program = assert_program_ok(name, bytes);
        let mut vm = Vm::new(program);
        let outcome = run(&mut vm, world);
        assert_eq!(outcome, RunOutcome::Ended, "{name}: the initial stream");
        Self { vm }
    }

    pub fn has(&self, name: &str) -> bool {
        self.vm
            .program
            .find_procedure(name.as_bytes(), true)
            .is_some()
    }

    pub fn call(&mut self, world: &mut World, name: &str) -> RunOutcome {
        let index = self
            .vm
            .program
            .find_procedure(name.as_bytes(), true)
            .unwrap_or_else(|| panic!("no procedure {name}"));
        self.vm.prepare_host_call(index, true).expect("host call");
        // A test's `fixed_param = 1` stands for the tick now due: the newest
        // one this object asked for, or the first number.
        let fixed = world.fixed_param;
        if name == "timed_event_p_proc" && fixed == 1 {
            let own = world.self_obj as i32;
            let asked = world.calls.iter().rev();
            let mut asked = asked.filter(|(w, a)| w == "add_timer_event" && a[0] == own);
            world.fixed_param = asked.next().map_or(0x20_0000, |(_, a)| a[2]);
        }
        let outcome = run(&mut self.vm, world);
        world.fixed_param = fixed;
        outcome
    }
}
