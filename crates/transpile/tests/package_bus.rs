//! What one program asks of another program's actor or of another map
//! (`transpile::package_bus`, contracts 11.3): an invented two-map town,
//! built from in-memory records and lowered, every program checked by the
//! engine's loader and stack model and run in its VM with the test host.
//!
//! - **Package bus**: a quest's stage scripts re-evaluate, give, take and
//!   reset a guard's packages; the guard's own program takes each request
//!   on its next tick, selects the script package (a slot added to its run
//!   for it) and publishes its selection, which the quest reads back with
//!   `GetIsCurrentPackage`.
//! - **Arrivals**: the player moved to a marker on the other map sets the
//!   arrival and loads that map; its map script places the player there
//!   and clears the arrival; a move on the same map stays a `move_to`.
//! - **Presence moves**: a named actor with a presence copy on the other
//!   map, moved there, hides where it stood; its copy there moves onto the
//!   marker and shows itself; back home it stays hidden.
//! - **Groups of one**: a crate and a lamp no enable parent covers, each
//!   disabled, enabled, read and deleted from the quest, across the maps.
//!
//! Everything is invented; no game data.

mod support;

use std::collections::BTreeMap;
use std::sync::OnceLock;

use support::{DUDE, Instance, Obj, World, assert_program_ok};
use transpile::audit::{Auditor, Class, Context, Forms, GroupRole, Host, Site};
use transpile::ir::{
    BaseFiles, Call, Expr, FormKey, Func, FuncId, Module, PlacedGroup, PlacedKind, PlacedObject,
    Placement, RefExpr, SimConfig, SimId, SimKind, SimSlice, quest_sub,
};
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::package_bus::{arrival_global, at, bits, bus_global, presence_global};
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceGlobal, SourceLocation, SourceLogEntry,
    SourceName, SourcePackage, SourceQuest, SourceRef, SourceScript, SourceStage,
};

const PLUGIN: &str = "bustown.esm";
const MAP_A: &str = "tbusa";
const MAP_B: &str = "tbusb";

const QUEST: u32 = 0x100;
const GLOBAL: u32 = 0x101;
const GUARD: u32 = 0x110;
const HERMIT: u32 = 0x111;
const OWN_PACKAGE: u32 = 0x120;
const SCRIPT_PACKAGE: u32 = 0x121;
const HERMIT_PACKAGE: u32 = 0x122;
const HERMIT_SCRIPT: u32 = 0x123;
const CRATE: u32 = 0x130;
const LAMP: u32 = 0x131;
const MARKER: u32 = 0x132;
const SWITCH: u32 = 0x133;
const SHELF: u32 = 0x134;
const SIGN: u32 = 0x135;
const BEAM: u32 = 0x136;
const R_GUARD: u32 = 0x200;
const R_HERMIT: u32 = 0x201;
const R_CRATE: u32 = 0x202;
const R_LAMP: u32 = 0x203;
const R_POST: u32 = 0x204;
const R_SPOT_A: u32 = 0x205;
const R_SPOT_B: u32 = 0x206;
/// A real enable group: the switch parents the shelf and the beam, and
/// the sign as an opposite child.
const R_SWITCH: u32 = 0x207;
const R_SHELF: u32 = 0x208;
const R_SIGN: u32 = 0x209;
const R_BEAM: u32 = 0x20A;
/// A second group, off at the start: the latch parents the panel.
const R_LATCH: u32 = 0x20B;
const R_PANEL: u32 = 0x20C;

/// Hexes on the maps.
const GUARD_HEX: u32 = 10_100;
const HERMIT_HEX: u32 = 10_110;
const HERMIT_COPY_HEX: u32 = 12_000;
const CRATE_HEX: u32 = 10_120;
const LAMP_HEX: u32 = 12_100;
const POST_HEX: u32 = 10_300;
const SPOT_A_HEX: u32 = 10_400;
const SPOT_B_HEX: u32 = 12_345;
const SWITCH_HEX: u32 = 10_500;
const SHELF_HEX: u32 = 10_510;
const SIGN_HEX: u32 = 10_520;
const BEAM_HEX: u32 = 12_500;

/// Local indices of a critter program (spec 5.4, 7.4).
const L_PKG: usize = 9;
const L_SCRIPTPKG: usize = 15;
const L_EVP: usize = 16;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn pid(base: u32) -> u32 {
    match base {
        CRATE => 0x0100_0301,
        LAMP => 0x0200_0302,
        _ => 0x0100_0000 + base,
    }
}

/// The stage scripts, by stage.
const STAGES: &[(i16, &str)] = &[
    (170, "BusLatchRef.Enable"),
    (171, "BusLatchRef.Disable"),
    (172, "BusPanelRef.Disable"),
    (173, "BusPanelRef.Enable"),
    (10, "BusGuardRef.EvaluatePackage"),
    (20, "BusGuardRef.AddScriptPackage BusScriptPackage"),
    (
        25,
        "set BusGlobal to BusGuardRef.GetIsCurrentPackage BusScriptPackage",
    ),
    (30, "BusGuardRef.RemoveScriptPackage"),
    (40, "BusGuardRef.ResetAI"),
    (50, "player.MoveTo BusSpotB"),
    (55, "player.MoveToMarker BusSpotA"),
    (60, "BusHermitRef.MoveTo BusSpotB"),
    (70, "BusCrateRef.Disable"),
    (72, "BusLampRef.Disable"),
    (74, "set BusGlobal to BusLampRef.GetDisabled"),
    (75, "BusCrateRef.Enable"),
    (80, "BusCrateRef.MarkForDelete"),
    (100, "BusSwitchRef.Disable"),
    (105, "BusSwitchRef.Enable"),
    (110, "BusShelfRef.Disable"),
    (115, "BusShelfRef.Enable"),
    (120, "BusSignRef.Disable"),
    (125, "BusSignRef.Enable"),
    (130, "BusBeamRef.Disable"),
    (140, "set BusGlobal to BusShelfRef.GetDisabled"),
    (145, "set BusGlobal to BusSignRef.GetDisabled"),
    (150, "BusGuardRef.Disable"),
    (155, "BusGuardRef.Enable"),
    (160, "BusCrateRef.Lock 50"),
    (165, "BusCrateRef.Unlock"),
];

fn body(source: &str) -> SourceBody {
    SourceBody {
        source: source.to_owned(),
        vars: Vec::new(),
        references: Vec::new(),
    }
}

fn actor(editor_id: &str, packages: Vec<FormKey>) -> SourceActor {
    SourceActor {
        editor_id: Some(editor_id.to_owned()),
        sig: "NPC_".to_owned(),
        script: None,
        packages,
        factions: Vec::new(),
        voice: None,
        race: None,
        class: None,
        female: false,
        actor_flags: 0,
        ai: None,
    }
}

fn package(editor_id: &str, package_type: u8, near: Option<u32>) -> SourcePackage {
    SourcePackage {
        editor_id: Some(editor_id.to_owned()),
        package_type,
        flags: 0,
        behaviour_flags: 0,
        type_flags: 0,
        schedule: None,
        location: near.map(|r| SourceLocation {
            location_type: 0,
            form: Some(key(r)),
            value: 0,
            radius: 0,
        }),
        target: None,
        conditions: Vec::new(),
        events: Vec::new(),
        topic: None,
        patrol_repeats: None,
    }
}

fn placed(
    map: &str,
    reference: u32,
    base: u32,
    kind: PlacedKind,
    hex: u32,
    object_id: Option<u32>,
) -> PlacedObject {
    let marker = object_id.is_none();
    PlacedObject {
        map: map.to_owned(),
        map_number: if map == MAP_A { 1 } else { 2 },
        elevation: 0,
        hex,
        kind,
        object_id,
        pid: (!marker).then(|| pid(base)),
        reference: Some(key(reference)),
        base: Some(key(base)),
        marker,
        ..PlacedObject::default()
    }
}

/// The town's records and its placement on two maps.
fn town_source() -> (SimSource, SimSlice) {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![PLUGIN.to_owned()],
        ..SimSource::default()
    };
    let named: &[(u32, &str, &str)] = &[
        (QUEST, "QUST", "BusQuest"),
        (GLOBAL, "GLOB", "BusGlobal"),
        (GUARD, "NPC_", "BusGuard"),
        (HERMIT, "NPC_", "BusHermit"),
        (OWN_PACKAGE, "PACK", "BusOwnPackage"),
        (SCRIPT_PACKAGE, "PACK", "BusScriptPackage"),
        (HERMIT_PACKAGE, "PACK", "BusHermitPackage"),
        (HERMIT_SCRIPT, "SCPT", "BusHermitScript"),
        (CRATE, "CONT", "BusCrate"),
        (LAMP, "STAT", "BusLamp"),
        (MARKER, "STAT", "BusMarker"),
        (R_GUARD, "ACHR", "BusGuardRef"),
        (R_HERMIT, "ACHR", "BusHermitRef"),
        (R_CRATE, "REFR", "BusCrateRef"),
        (R_LAMP, "REFR", "BusLampRef"),
        (R_POST, "REFR", "BusPost"),
        (R_SPOT_A, "REFR", "BusSpotA"),
        (R_SPOT_B, "REFR", "BusSpotB"),
        (SWITCH, "STAT", "BusSwitch"),
        (SHELF, "STAT", "BusShelf"),
        (SIGN, "STAT", "BusSign"),
        (BEAM, "STAT", "BusBeam"),
        (R_SWITCH, "REFR", "BusSwitchRef"),
        (R_SHELF, "REFR", "BusShelfRef"),
        (R_SIGN, "REFR", "BusSignRef"),
        (R_BEAM, "REFR", "BusBeamRef"),
        (R_LATCH, "REFR", "BusLatchRef"),
        (R_PANEL, "REFR", "BusPanelRef"),
    ];
    for &(id, sig, name) in named {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    let refs: &[(u32, &str, u32)] = &[
        (R_GUARD, "ACHR", GUARD),
        (R_HERMIT, "ACHR", HERMIT),
        (R_CRATE, "REFR", CRATE),
        (R_LAMP, "REFR", LAMP),
        (R_POST, "REFR", MARKER),
        (R_SPOT_A, "REFR", MARKER),
        (R_SPOT_B, "REFR", MARKER),
        (R_SWITCH, "REFR", SWITCH),
        (R_SHELF, "REFR", SHELF),
        (R_SIGN, "REFR", SIGN),
        (R_BEAM, "REFR", BEAM),
        (R_LATCH, "REFR", SWITCH),
        (R_PANEL, "REFR", SHELF),
    ];
    for &(reference, sig, base) in refs {
        let editor_id = named
            .iter()
            .find(|(id, _, _)| *id == reference)
            .map(|(_, _, n)| (*n).to_owned());
        s.refs.insert(
            key(reference),
            SourceRef {
                sig: sig.to_owned(),
                editor_id,
                base: Some(key(base)),
                linked_ref: None,
                enable_parent: match reference {
                    R_SHELF | R_BEAM => Some((key(R_SWITCH), false)),
                    R_SIGN => Some((key(R_SWITCH), true)),
                    R_PANEL => Some((key(R_LATCH), false)),
                    _ => None,
                },
                // As the source has it: the child's flag says what its
                // parent makes of it at the start.
                initially_disabled: matches!(reference, R_SIGN | R_LATCH | R_PANEL),
                persistent: true,
                lock: None,
                cell: None,
                grid_cell: None,
            },
        );
        s.ref_bases.insert(key(reference), key(base));
    }
    for &(base, sig) in &[
        (GUARD, "NPC_"),
        (HERMIT, "NPC_"),
        (CRATE, "CONT"),
        (LAMP, "STAT"),
        (MARKER, "STAT"),
        (SWITCH, "STAT"),
        (SHELF, "STAT"),
        (SIGN, "STAT"),
        (BEAM, "STAT"),
    ] {
        let editor_id = named
            .iter()
            .find(|(id, _, _)| *id == base)
            .map(|(_, _, n)| (*n).to_owned());
        s.bases.insert(
            key(base),
            SourceBase {
                sig: sig.to_owned(),
                editor_id,
                script: (base == HERMIT).then(|| key(HERMIT_SCRIPT)),
            },
        );
    }
    // The hermit's script names the quest, so the build takes it.
    s.base_scripts.insert(key(HERMIT), key(HERMIT_SCRIPT));
    s.scripts.insert(
        key(HERMIT_SCRIPT),
        SourceScript {
            editor_id: Some("BusHermitScript".to_owned()),
            script_type: 0,
            body: body(
                "scn BusHermitScript\nbegin OnLoad\nif GetStage BusQuest >= 100\nendif\nend\n",
            ),
        },
    );
    s.unique_refs.insert(key(GUARD), key(R_GUARD));
    s.unique_refs.insert(key(HERMIT), key(R_HERMIT));
    s.actors
        .insert(key(GUARD), actor("BusGuard", vec![key(OWN_PACKAGE)]));
    let mut hermit = actor("BusHermit", vec![key(HERMIT_PACKAGE)]);
    hermit.script = Some(key(HERMIT_SCRIPT));
    s.actors.insert(key(HERMIT), hermit);
    // The guard's own package (guard at its post), the script package the
    // quest gives it (travel to a spot; in no actor's list: the source
    // stage loads it because a script names it), the hermit's (wait).
    s.packages
        .insert(key(OWN_PACKAGE), package("BusOwnPackage", 14, Some(R_POST)));
    s.packages.insert(
        key(SCRIPT_PACKAGE),
        package("BusScriptPackage", 6, Some(R_SPOT_A)),
    );
    s.packages
        .insert(key(HERMIT_PACKAGE), package("BusHermitPackage", 15, None));
    s.globals.insert(
        key(GLOBAL),
        SourceGlobal {
            editor_id: Some("BusGlobal".to_owned()),
            kind: 's',
            value: 0.0,
        },
    );
    s.quests.insert(
        key(QUEST),
        SourceQuest {
            editor_id: Some("BusQuest".to_owned()),
            name: Some("Bus".to_owned()),
            script: None,
            flags: 1,
            priority: 50,
            delay: None,
            stages: STAGES
                .iter()
                .map(|&(index, text)| SourceStage {
                    index,
                    entries: vec![SourceLogEntry {
                        flags: 0,
                        conditions: Vec::new(),
                        text: None,
                        script: Some(body(text)),
                        next_quest: None,
                    }],
                })
                .collect(),
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );
    let mut objects = vec![
        placed(
            MAP_A,
            R_GUARD,
            GUARD,
            PlacedKind::Critter,
            GUARD_HEX,
            Some(1),
        ),
        placed(
            MAP_A,
            R_HERMIT,
            HERMIT,
            PlacedKind::Critter,
            HERMIT_HEX,
            Some(2),
        ),
        placed(
            MAP_A,
            R_CRATE,
            CRATE,
            PlacedKind::Container,
            CRATE_HEX,
            Some(3),
        ),
        placed(MAP_A, R_POST, MARKER, PlacedKind::Scenery, POST_HEX, None),
        placed(
            MAP_A,
            R_SPOT_A,
            MARKER,
            PlacedKind::Scenery,
            SPOT_A_HEX,
            None,
        ),
        placed(MAP_B, R_LAMP, LAMP, PlacedKind::Scenery, LAMP_HEX, Some(1)),
        placed(
            MAP_B,
            R_SPOT_B,
            MARKER,
            PlacedKind::Scenery,
            SPOT_B_HEX,
            None,
        ),
    ];
    // The enable group as the map stage places it: every child, the
    // opposite one hidden while the switch is on.
    for (map, reference, base, hex, id) in [
        (MAP_A, R_SWITCH, SWITCH, SWITCH_HEX, 4),
        (MAP_A, R_SHELF, SHELF, SHELF_HEX, 5),
        (MAP_A, R_SIGN, SIGN, SIGN_HEX, 6),
        (MAP_B, R_BEAM, BEAM, BEAM_HEX, 3),
    ] {
        let mut o = placed(map, reference, base, PlacedKind::Scenery, hex, Some(id));
        let opposite = reference == R_SIGN;
        o.group = Some(PlacedGroup {
            root: key(R_SWITCH),
            opposite,
            initially_enabled: !opposite,
        });
        o.hidden = opposite;
        objects.push(o);
    }
    for (reference, base, hex, id) in [
        (R_LATCH, SWITCH, SWITCH_HEX + 2, 7),
        (R_PANEL, SHELF, SHELF_HEX + 2, 8),
    ] {
        let mut o = placed(MAP_A, reference, base, PlacedKind::Scenery, hex, Some(id));
        o.group = Some(PlacedGroup {
            root: key(R_LATCH),
            opposite: false,
            initially_enabled: false,
        });
        o.hidden = true;
        objects.push(o);
    }
    // The map stage's presence copy of the hermit on the other map,
    // written hidden.
    let mut copy = placed(
        MAP_B,
        R_HERMIT,
        HERMIT,
        PlacedKind::Critter,
        HERMIT_COPY_HEX,
        Some(2),
    );
    copy.presence = true;
    copy.hidden = true;
    objects.push(copy);
    let mut placement = Placement::new(objects);
    placement.sort();
    let slice = SimSlice {
        name: "bustown".to_owned(),
        placement,
        ..SimSlice::default()
    };
    (s, slice)
}

struct Town {
    module: Module,
    facts: LowerFacts,
    out: LowerOutput,
}

fn town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        let (source, slice) = town_source();
        let module =
            transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
        let facts = LowerFacts::of_slice(&slice);
        let out = transpile::lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        Town { module, facts, out }
    })
}

fn global_index(id: &SimId) -> usize {
    town()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == *id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn program(kind: &str, owner: Option<String>) -> &'static ProgramPlan {
    town()
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == kind && owner.as_ref().is_none_or(|o| p.owner == *o))
        .unwrap_or_else(|| panic!("no {kind} program for {owner:?}"))
}

fn bytes(plan: &ProgramPlan) -> &'static [u8] {
    &town().out.lowered.files[&format!("scripts/{}.int", plan.stem)]
}

/// The world object of a placement: map A objects 101.., map B 201...
fn object(map: &str, id: u32) -> u32 {
    if map == MAP_A { 100 + id } else { 200 + id }
}

/// The town running: the world, every program's instance, and each
/// critter instance's own locals (the test host keeps one set; they are
/// swapped around each call).
struct Run {
    world: World,
    quest: Instance,
    maps: BTreeMap<&'static str, Instance>,
    critters: BTreeMap<(u32, &'static str), (Instance, Vec<i32>)>,
}

impl Run {
    fn new() -> Self {
        let town = town();
        let mut world = World::new(town.module.globals.len(), 32);
        for (i, g) in town.module.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        for o in &town.facts.placement.objects {
            let Some(id) = o.object_id else {
                continue;
            };
            world.objects.insert(
                object(&o.map, id),
                Obj {
                    pid: o.pid.unwrap_or(0) as i32,
                    hex: o.hex as i32,
                    hidden: o.hidden,
                    ..Obj::default()
                },
            );
        }
        let quest_plan = program("dispatcher", None);
        world.self_obj = 0;
        let quest = Instance::load(&quest_plan.stem, bytes(quest_plan), &mut world);
        let mut maps = BTreeMap::new();
        for map in [MAP_A, MAP_B] {
            let plan = program("map", Some(map.to_owned()));
            world.map_index = if map == MAP_A { 1 } else { 2 };
            maps.insert(map, Instance::load(&plan.stem, bytes(plan), &mut world));
        }
        let mut run = Self {
            world,
            quest,
            maps,
            critters: BTreeMap::new(),
        };
        run.world.map_index = 1;
        for (base, map) in [(GUARD, MAP_A), (HERMIT, MAP_A), (HERMIT, MAP_B)] {
            let plan = program("critter", Some(key(base).to_string()));
            run.world.map_index = if map == MAP_A { 1 } else { 2 };
            run.world.locals = vec![0; plan.local_vars as usize];
            run.world.self_obj = object(map, if base == GUARD { 1 } else { 2 });
            let instance = Instance::load(&plan.stem, bytes(plan), &mut run.world);
            let locals = std::mem::take(&mut run.world.locals);
            run.critters.insert((base, map), (instance, locals));
        }
        run.enter(MAP_A);
        run
    }

    fn global(&self, id: &SimId) -> i32 {
        self.world.globals[global_index(id)]
    }

    /// Runs a procedure of a critter instance with its own locals.
    fn critter(&mut self, base: u32, map: &'static str, procedure: &str) -> Vec<i32> {
        let (instance, locals) = self.critters.get_mut(&(base, map)).expect("an instance");
        std::mem::swap(&mut self.world.locals, locals);
        self.world.self_obj = object(map, if base == GUARD { 1 } else { 2 });
        if instance.has(procedure) {
            instance.call(&mut self.world, procedure);
        }
        std::mem::swap(&mut self.world.locals, locals);
        locals.clone()
    }

    /// The player enters a map: its map script, then its critters' map
    /// entries (E4).
    fn enter(&mut self, map: &'static str) {
        self.world.map_index = if map == MAP_A { 1 } else { 2 };
        self.world.self_obj = 0;
        let instance = self.maps.get_mut(map).expect("a map script");
        instance.call(&mut self.world, "map_enter_p_proc");
        let here: Vec<(u32, &'static str)> = self
            .critters
            .keys()
            .filter(|(_, m)| *m == map)
            .copied()
            .collect();
        for (base, m) in here {
            self.critter(base, m, "map_enter_p_proc");
        }
    }

    /// Runs one stage's scripts through the dispatcher (spec 6.2).
    fn stage(&mut self, index: i16) {
        let town = town();
        let quest = &town.module.quests[&SimId::of(SimKind::Quest, &key(QUEST))];
        let (word, bit) = transpile::quest::stage_bit(quest, index).expect("a stage");
        let pend = global_index(&SimId::quest_state(&key(QUEST), quest_sub::PEND + word));
        self.world.globals[pend] |= 1 << bit;
        self.world.self_obj = 0;
        self.quest.call(&mut self.world, "pend");
    }

    fn hidden(&self, map: &str, id: u32) -> bool {
        self.world.objects[&object(map, id)].hidden
    }
}

#[test]
fn every_program_passes_the_engines_loader_and_stack_model() {
    let files = &town().out.lowered.files;
    let mut count = 0;
    for (path, bytes) in files.iter().filter(|(p, _)| p.ends_with(".int")) {
        assert_program_ok(path, bytes);
        count += 1;
    }
    assert!(count >= 5, "{count} programs");
    // Deterministic.
    let (source, slice) = town_source();
    let again = transpile::build_module(&source, &slice, &SimConfig::default()).unwrap();
    let out = transpile::lower_layer(
        &again,
        &town().facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();
    assert_eq!(out.lowered.files, *files);
}

#[test]
fn travel_words_are_the_engines() {
    use vault_vm::WordSet;
    use vault_vm::extensions::{self, PushKind};
    for word in transpile::codegen::travel::WORDS {
        let number = emit::int::Words::FALLOUT2
            .word_named(word.name)
            .unwrap_or_else(|| panic!("{} does not assemble", word.name));
        let spec = extensions::opcode_in(&WordSet::FALLOUT2, number).expect("a Fallout 2 row");
        assert_eq!(spec.name, word.name);
        assert_eq!(spec.operands.len(), usize::from(word.args), "{}", word.name);
        assert_eq!(spec.push != PushKind::None, word.push, "{}", word.name);
    }
}

#[test]
fn the_bus_globals_go_only_where_something_names_them() {
    let m = &town().module;
    assert!(m.globals.contains_key(&bus_global(&key(R_GUARD))));
    // The hermit's packages are never named from outside.
    assert!(!m.globals.contains_key(&bus_global(&key(R_HERMIT))));
    assert!(m.globals.contains_key(&presence_global(&key(R_HERMIT))));
    assert!(!m.globals.contains_key(&presence_global(&key(R_GUARD))));
    assert!(m.globals.contains_key(&arrival_global()));
    assert_eq!(m.globals[&arrival_global()].initial, -1);
    // The script package is a slot of the guard's run, after its own.
    let slots = &m.runs[&key(GUARD)].slots;
    let packages: Vec<(FormKey, bool)> = slots
        .iter()
        .map(|s| (s.package.form.clone(), s.script_only))
        .collect();
    assert_eq!(
        packages,
        vec![(key(OWN_PACKAGE), false), (key(SCRIPT_PACKAGE), true)]
    );
    // Groups of one for the crate and the lamp (no enable parent).
    for r in [R_CRATE, R_LAMP] {
        let group = SimId::of(SimKind::Group, &key(r));
        assert!(m.groups.contains_key(&group), "{r:x}");
        assert_eq!(m.globals[&group].initial, 1);
    }
    // Every map has a map script with the arrival.
    for map in [MAP_A, MAP_B] {
        let plan = program("map", Some(map.to_owned()));
        assert!(plan.procedures.iter().any(|p| p == "map_enter_p_proc"));
    }
}

#[test]
fn a_quest_drives_another_actors_packages_through_the_bus() {
    let mut run = Run::new();
    let bus = bus_global(&key(R_GUARD));
    // First tick: the guard's own package, published.
    let locals = run.critter(GUARD, MAP_A, "critter_p_proc");
    assert_eq!(locals[L_PKG], 1);
    assert_eq!(run.global(&bus), bits::CURRENT_UNIT);

    // Re-evaluate: a request bit, taken and cleared on the next tick.
    run.stage(10);
    assert_eq!(run.global(&bus) & bits::REQUESTS, bits::EVALUATE);
    let locals = run.critter(GUARD, MAP_A, "critter_p_proc");
    assert_eq!(run.global(&bus) & bits::REQUESTS, 0);
    assert_eq!(locals[L_EVP], 0);
    assert_eq!(locals[L_PKG], 1);

    // A script package: slot 2, selected on the next tick, published,
    // and read back by the quest.
    run.stage(20);
    assert_eq!(
        run.global(&bus),
        2 * bits::SCRIPT_UNIT + bits::EVALUATE + bits::CURRENT_UNIT
    );
    let locals = run.critter(GUARD, MAP_A, "critter_p_proc");
    assert_eq!(locals[L_SCRIPTPKG], 2);
    assert_eq!(locals[L_PKG], 2);
    assert_eq!(
        run.global(&bus),
        2 * bits::SCRIPT_UNIT + 2 * bits::CURRENT_UNIT
    );
    run.stage(25);
    assert_eq!(run.global(&SimId::of(SimKind::Global, &key(GLOBAL))), 1);

    // Removed: back to its own package.
    run.stage(30);
    let locals = run.critter(GUARD, MAP_A, "critter_p_proc");
    assert_eq!(locals[L_SCRIPTPKG], 0);
    assert_eq!(locals[L_PKG], 1);
    assert_eq!(run.global(&bus), bits::CURRENT_UNIT);
    run.stage(25);
    assert_eq!(run.global(&SimId::of(SimKind::Global, &key(GLOBAL))), 0);

    // Reset: the runner restarts and selects again.
    run.stage(40);
    assert_eq!(run.global(&bus) & bits::REQUESTS, bits::REQUESTS);
    let locals = run.critter(GUARD, MAP_A, "critter_p_proc");
    assert_eq!(run.global(&bus) & bits::REQUESTS, 0);
    assert_eq!(locals[L_PKG], 1);

    // A request left while the guard's map is not loaded is taken at its
    // map entry.
    run.stage(10);
    run.enter(MAP_A);
    assert_eq!(run.global(&bus) & bits::REQUESTS, 0);
}

#[test]
fn the_player_moved_to_another_map_arrives_on_the_marker() {
    let mut run = Run::new();
    let arrival = arrival_global();
    // On map A, a marker of map B: the arrival and a load of map B.
    run.stage(50);
    assert_eq!(run.global(&arrival), at::pack(2, SPOT_B_HEX, 0));
    assert_eq!(run.world.map_loads, vec![(2, 0)]);
    run.enter(MAP_B);
    assert_eq!(
        run.world.map_starts,
        vec![((SPOT_B_HEX % 200) as i32, (SPOT_B_HEX / 200) as i32, 0, 0)]
    );
    assert_eq!(run.world.objects[&DUDE].hex, SPOT_B_HEX as i32);
    assert_eq!(run.global(&arrival), -1);

    // The map update after the load applies an arrival too (the engine
    // runs it once the player is placed).
    run.world.objects.get_mut(&DUDE).unwrap().hex = 1;
    run.world.globals[global_index(&arrival)] = at::pack(2, SPOT_B_HEX, 0);
    run.world.map_index = 2;
    run.maps
        .get_mut(MAP_B)
        .unwrap()
        .call(&mut run.world, "map_update_p_proc");
    assert_eq!(run.world.objects[&DUDE].hex, SPOT_B_HEX as i32);
    assert_eq!(run.global(&arrival), -1);
    run.world.map_starts.clear();
    run.world
        .map_starts
        .push(((SPOT_B_HEX % 200) as i32, (SPOT_B_HEX / 200) as i32, 0, 0));

    // A stale arrival for another map is cleared without a move.
    run.world.globals[global_index(&arrival)] = at::pack(1, SPOT_A_HEX, 0);
    run.enter(MAP_B);
    assert_eq!(run.world.map_starts.len(), 1);
    assert_eq!(run.global(&arrival), -1);

    // Back on map A, a marker of map A: a plain move, no load.
    run.enter(MAP_A);
    run.stage(55);
    assert_eq!(run.world.objects[&DUDE].hex, SPOT_A_HEX as i32);
    assert_eq!(run.world.map_loads.len(), 1);
    assert_eq!(run.global(&arrival), -1);
}

#[test]
fn a_named_actor_moved_to_another_map_shows_there_as_its_presence_copy() {
    let mut run = Run::new();
    let presence = presence_global(&key(R_HERMIT));
    assert!(!run.hidden(MAP_A, 2));
    assert!(run.hidden(MAP_B, 2));
    // On map A: the hermit hides where it stands.
    run.stage(60);
    assert_eq!(run.global(&presence), at::pack(2, SPOT_B_HEX, 0));
    assert!(run.hidden(MAP_A, 2));
    // On map B: its copy moves onto the marker and shows itself.
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 2));
    assert_eq!(run.world.objects[&object(MAP_B, 2)].hex, SPOT_B_HEX as i32);
    assert_eq!(run.global(&presence), 2 * at::MAP_UNIT + at::SETTLED);
    // Its ticks there change nothing more.
    run.critter(HERMIT, MAP_B, "critter_p_proc");
    assert!(!run.hidden(MAP_B, 2));
    // Back on map A it stays hidden.
    run.world.objects.get_mut(&object(MAP_A, 2)).unwrap().hidden = false;
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 2));
}

#[test]
fn groups_of_one_hold_their_state_across_maps() {
    let mut run = Run::new();
    let crate_group = SimId::of(SimKind::Group, &key(R_CRATE));
    let lamp_group = SimId::of(SimKind::Group, &key(R_LAMP));
    // The crate, here: hidden at once.
    run.stage(70);
    assert_eq!(run.global(&crate_group), 0);
    assert!(run.hidden(MAP_A, 3));
    // The lamp, on the other map: the state now, the object at entry.
    run.stage(72);
    assert_eq!(run.global(&lamp_group), 0);
    assert!(!run.hidden(MAP_B, 1));
    run.stage(74);
    assert_eq!(run.global(&SimId::of(SimKind::Global, &key(GLOBAL))), 1);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    // Back on map A: the crate is still hidden, then enabled.
    run.world.objects.get_mut(&object(MAP_A, 3)).unwrap().hidden = false;
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 3));
    run.stage(75);
    assert_eq!(run.global(&crate_group), 1);
    assert!(!run.hidden(MAP_A, 3));
    // Deleted for good.
    run.stage(80);
    assert_eq!(run.global(&crate_group), 0);
    assert!(run.hidden(MAP_A, 3));
}

#[test]
fn a_targeted_child_keeps_a_state_of_its_own_beside_its_parents() {
    let m = &town().module;
    // Each child some code names gets its own group; the parent keeps its
    // children.
    for r in [R_SHELF, R_SIGN, R_BEAM] {
        assert!(
            m.groups.contains_key(&SimId::of(SimKind::Group, &key(r))),
            "{r:x}"
        );
    }
    let parent = &m.groups[&SimId::of(SimKind::Group, &key(R_SWITCH))];
    let children: Vec<FormKey> = parent.children.iter().map(|(c, _)| c.clone()).collect();
    assert_eq!(children, vec![key(R_SHELF), key(R_SIGN), key(R_BEAM)]);

    let mut run = Run::new();
    let global = SimId::of(SimKind::Global, &key(GLOBAL));
    // At map entry: the switch and the shelf shown, the opposite sign
    // hidden.
    assert!(!run.hidden(MAP_A, 4));
    assert!(!run.hidden(MAP_A, 5));
    assert!(run.hidden(MAP_A, 6));

    // The shelf disabled alone while the switch is on.
    run.stage(110);
    assert!(run.hidden(MAP_A, 5));
    assert!(!run.hidden(MAP_A, 4));
    run.stage(140);
    assert_eq!(run.global(&global), 1);

    // The switch off, then on: the shelf stays disabled; the opposite
    // sign shows while the switch is off.
    run.stage(100);
    assert!(run.hidden(MAP_A, 4));
    assert!(run.hidden(MAP_A, 5));
    assert!(!run.hidden(MAP_A, 6));
    run.stage(145);
    assert_eq!(run.global(&global), 0);
    run.stage(105);
    assert!(!run.hidden(MAP_A, 4));
    assert!(run.hidden(MAP_A, 5));
    assert!(run.hidden(MAP_A, 6));
    // Enabled again: shown, the switch being on.
    run.stage(115);
    assert!(!run.hidden(MAP_A, 5));
    run.stage(140);
    assert_eq!(run.global(&global), 0);
    // Disabled while the switch is off, enabled while still off: hidden
    // until the switch comes back on.
    run.stage(110);
    run.stage(100);
    run.stage(115);
    assert!(run.hidden(MAP_A, 5));
    run.stage(140);
    assert_eq!(run.global(&global), 1);
    run.stage(105);
    assert!(!run.hidden(MAP_A, 5));

    // The opposite sign: shown while the switch is off unless disabled
    // itself.
    run.stage(100);
    assert!(!run.hidden(MAP_A, 6));
    run.stage(120);
    assert!(run.hidden(MAP_A, 6));
    run.stage(145);
    assert_eq!(run.global(&global), 1);
    run.stage(125);
    assert!(!run.hidden(MAP_A, 6));
    run.stage(145);
    assert_eq!(run.global(&global), 0);
    run.stage(105);
    assert!(run.hidden(MAP_A, 6));
    run.stage(145);
    assert_eq!(run.global(&global), 1);
}

/// The source marks a child as disabled when its parent starts off. That
/// is the parent's doing: once the parent is on, the child is there
/// (contracts 14.80; Kimball's vertibird, the legion at Hoover Dam).
#[test]
fn a_targeted_child_appears_with_its_parent() {
    let mut run = Run::new();
    assert!(run.hidden(MAP_A, 7));
    assert!(run.hidden(MAP_A, 8));
    run.stage(170);
    assert!(!run.hidden(MAP_A, 7));
    assert!(!run.hidden(MAP_A, 8));
    // Its own switch still counts, and is kept.
    run.stage(172);
    assert!(run.hidden(MAP_A, 8));
    run.stage(171);
    run.stage(170);
    assert!(run.hidden(MAP_A, 8));
    run.stage(173);
    assert!(!run.hidden(MAP_A, 8));
    // Disabled before the parent comes on: it stays away.
    let mut run = Run::new();
    run.stage(172);
    run.stage(170);
    assert!(!run.hidden(MAP_A, 7));
    assert!(run.hidden(MAP_A, 8));
}

/// Where a child's own state starts, by the parent's flag, the child's and
/// the opposite flag.
#[test]
fn a_childs_own_state_starts_off_only_against_its_parent() {
    // Parent disabled, child disabled, opposite, the child's own state.
    let cases = [
        (false, false, false, 1),
        (true, true, false, 1),
        (false, true, false, 0),
        (true, false, false, 1),
        (false, true, true, 1),
        // `L38Securitron01REF` in the Lucky 38: marked disabled though its
        // parent, off itself, shows it as an opposite child.
        (true, true, true, 0),
        (false, false, true, 1),
        (true, false, true, 1),
    ];
    let own = |change: &dyn Fn(&mut SimSource)| {
        let (mut source, slice) = town_source();
        change(&mut source);
        let module =
            transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
        module.globals[&SimId::of(SimKind::Group, &key(R_BEAM))].initial
    };
    for (parent, child, opposite, wanted) in cases {
        let plain = own(&|s| {
            s.refs.get_mut(&key(R_SWITCH)).unwrap().initially_disabled = parent;
            let beam = s.refs.get_mut(&key(R_BEAM)).unwrap();
            beam.initially_disabled = child;
            beam.enable_parent = Some((key(R_SWITCH), opposite));
        });
        assert_eq!(plain, wanted, "{parent} {child} {opposite}");
        // The same through a chain: the lamp's opposite between the two
        // turns the rule round once more.
        for turned in [false, true] {
            let chained = own(&|s| {
                s.refs.get_mut(&key(R_SWITCH)).unwrap().initially_disabled = parent;
                s.refs.get_mut(&key(R_LAMP)).unwrap().enable_parent = Some((key(R_SWITCH), turned));
                let beam = s.refs.get_mut(&key(R_BEAM)).unwrap();
                beam.initially_disabled = child;
                beam.enable_parent = Some((key(R_LAMP), opposite ^ turned));
            });
            assert_eq!(chained, wanted, "{parent} {child} {opposite} by {turned}");
        }
    }
}

#[test]
fn a_targeted_child_on_another_map_holds_its_state_there() {
    let mut run = Run::new();
    // The beam disabled while the player is on map A.
    run.stage(130);
    assert_eq!(
        run.global(&SimId::of(SimKind::Group, &key(R_BEAM))),
        0,
        "its own state"
    );
    assert!(
        !run.hidden(MAP_B, 3),
        "not on the loaded map: applied at entry"
    );
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 3));
    // The switch off and on again elsewhere: still hidden on map B.
    run.world.objects.get_mut(&object(MAP_B, 3)).unwrap().hidden = false;
    run.enter(MAP_A);
    run.stage(100);
    run.stage(105);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 3));
}

/// Signatures of the records the audit sites below name.
struct AuditForms(BTreeMap<FormKey, (&'static str, Option<&'static str>)>);

impl Forms for AuditForms {
    fn sig(&self, form: &FormKey) -> Option<&str> {
        self.0.get(form).map(|(sig, _)| *sig)
    }
    fn base_sig(&self, reference: &FormKey) -> Option<&str> {
        self.0.get(reference).and_then(|(_, base)| *base)
    }
    fn group_role(&self, reference: &FormKey) -> GroupRole {
        if *reference == key(0x904) {
            GroupRole::Child
        } else {
            GroupRole::None
        }
    }
}

fn site(name: &str, host: Host, context: Context, on: Option<RefExpr>, args: Vec<Expr>) -> Site {
    Site {
        name: name.to_owned(),
        context,
        host,
        verdict: None,
        call: Some(Call {
            func: Func::Known(FuncId::named(name).expect("a table function")),
            on,
            args,
        }),
    }
}

#[test]
fn the_audit_classes_the_lowered_calls_as_supported() {
    let auditor = Auditor::new(&Default::default(), &Default::default()).expect("probe module");
    let actor_ref = key(0x900);
    let package = key(0x901);
    let marker = key(0x902);
    let door = key(0x903);
    // A child of a real enable group, as the plugin has it.
    let child = key(0x904);
    let forms = AuditForms(
        [
            (child.clone(), ("REFR", Some("DOOR"))),
            (actor_ref.clone(), ("ACHR", Some("NPC_"))),
            (package.clone(), ("PACK", None)),
            (marker.clone(), ("REFR", Some("STAT"))),
            (door.clone(), ("REFR", Some("DOOR"))),
        ]
        .into_iter()
        .collect(),
    );
    let on_actor = Some(RefExpr::Placed(actor_ref.clone()));
    let on_door = Some(RefExpr::Placed(door.clone()));
    let on_child = Some(RefExpr::Placed(child.clone()));
    let mut sites = vec![
        site(
            "Disable",
            Host::Quest,
            Context::Statement,
            on_child.clone(),
            vec![],
        ),
        site(
            "Enable",
            Host::Quest,
            Context::Statement,
            on_child.clone(),
            vec![],
        ),
        site(
            "MarkForDelete",
            Host::Quest,
            Context::Statement,
            on_child.clone(),
            vec![],
        ),
        site(
            "GetDisabled",
            Host::Quest,
            Context::Value,
            on_child.clone(),
            vec![],
        ),
        // Run on the running object (the object stand-in also runs a
        // child placement).
        site("Disable", Host::Object, Context::Statement, None, vec![]),
        site(
            "MarkForDelete",
            Host::Object,
            Context::Statement,
            None,
            vec![],
        ),
        site("GetDisabled", Host::Object, Context::Value, None, vec![]),
        site(
            "EvaluatePackage",
            Host::Quest,
            Context::Statement,
            on_actor.clone(),
            vec![],
        ),
        site(
            "AddScriptPackage",
            Host::Quest,
            Context::Statement,
            on_actor.clone(),
            vec![Expr::Form(package.clone())],
        ),
        site(
            "RemoveScriptPackage",
            Host::Quest,
            Context::Statement,
            on_actor.clone(),
            vec![],
        ),
        site(
            "ResetAI",
            Host::Quest,
            Context::Statement,
            on_actor.clone(),
            vec![],
        ),
        site(
            "GetIsCurrentPackage",
            Host::Object,
            Context::Value,
            on_actor.clone(),
            vec![Expr::Form(package.clone())],
        ),
        site(
            "Disable",
            Host::Quest,
            Context::Statement,
            on_door.clone(),
            vec![],
        ),
        site(
            "Enable",
            Host::Quest,
            Context::Statement,
            on_door.clone(),
            vec![],
        ),
        site(
            "MarkForDelete",
            Host::Quest,
            Context::Statement,
            on_door.clone(),
            vec![],
        ),
        site(
            "GetDisabled",
            Host::Quest,
            Context::Value,
            on_door.clone(),
            vec![],
        ),
        site(
            "MoveTo",
            Host::Quest,
            Context::Statement,
            Some(RefExpr::Player),
            vec![Expr::Ref(RefExpr::Placed(marker.clone()))],
        ),
        site(
            "MoveToMarkerWithFade",
            Host::Quest,
            Context::Statement,
            Some(RefExpr::Player),
            vec![Expr::Ref(RefExpr::Placed(marker.clone()))],
        ),
        site(
            "MoveTo",
            Host::Quest,
            Context::Statement,
            on_actor.clone(),
            vec![Expr::Ref(RefExpr::Placed(marker.clone()))],
        ),
    ];
    auditor.classify(&mut sites, &forms, 2);
    for s in &sites {
        let verdict = s.verdict.as_ref().expect("classified");
        assert!(
            matches!(verdict.class, Class::Supported | Class::SupportedGivenFacts),
            "{} on {:?}: {:?}",
            s.name,
            s.call.as_ref().and_then(|c| c.on.clone()),
            verdict
        );
    }
}

#[test]
fn a_critter_enabled_while_away_shows_after_a_restored_entry() {
    let mut run = Run::new();
    let guard_group = SimId::of(SimKind::Group, &key(R_GUARD));
    // Disabled on its own map: hidden at once.
    run.stage(150);
    assert_eq!(run.global(&guard_group), 0);
    assert!(run.hidden(MAP_A, 1));
    // Enabled while the player is on the other map.
    run.enter(MAP_B);
    run.stage(155);
    assert_eq!(run.global(&guard_group), 1);
    // Back on map A, loaded from its saved state: the entry's
    // `set_obj_visibility` is ignored, so the guard is still hidden ...
    run.world.restoring = true;
    run.enter(MAP_A);
    run.world.restoring = false;
    assert!(run.hidden(MAP_A, 1));
    // ... until its first tick, which applies its group again.
    run.critter(GUARD, MAP_A, "critter_p_proc");
    assert!(!run.hidden(MAP_A, 1), "shown at its first tick");
    // Later ticks keep it so.
    run.critter(GUARD, MAP_A, "critter_p_proc");
    assert!(!run.hidden(MAP_A, 1));
}

#[test]
fn a_lock_given_from_another_map_holds_when_its_map_loads() {
    let mut run = Run::new();
    let lock = transpile::runtime_state::lock_state_global(&key(R_CRATE));
    assert_eq!(run.global(&lock), -1, "no script has locked it yet");
    // Locked while the player is on map A: at once, and kept.
    run.stage(160);
    assert_eq!(run.global(&lock), 1);
    assert!(run.world.objects[&object(MAP_A, 3)].locked);
    // Unlocked from map B: the object is not loaded; map A's entry applies
    // the state.
    run.enter(MAP_B);
    run.stage(165);
    assert_eq!(run.global(&lock), 0);
    assert!(
        run.world.objects[&object(MAP_A, 3)].locked,
        "not loaded yet"
    );
    run.enter(MAP_A);
    assert!(
        !run.world.objects[&object(MAP_A, 3)].locked,
        "unlocked at entry"
    );
}
