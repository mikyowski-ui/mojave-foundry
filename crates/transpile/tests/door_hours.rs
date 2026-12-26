//! Packages that lock and unlock doors (`transpile::door_hours`, contracts
//! 14.141), on an invented street and shop: the maps' programs run in the
//! test VM, whether the keeper is on the player's map or not.
//!
//! Everything is invented; no game data.

mod support;

use support::{DUDE, Instance, Obj, World};
use transpile::ir::{
    BaseFiles, FormKey, HexAt, Module, PlacedKind, PlacedLock, PlacedObject, Placement, SimConfig,
    SimId, SimKind, SimSlice, WalkMask,
};
use transpile::lowered::{LowerFacts, LowerOutput};
use transpile::runtime_state::lock_state_global;
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceDoor, SourceLocation, SourceName,
    SourcePackage, SourceRef, SourceScript,
};

const PLUGIN: &str = "shop.esm";
const DOOR: u32 = 0x110;
const KEEPER: u32 = 0x120;
const GUILD: u32 = 0x121;
const MARKER: u32 = 0x130;
const SWITCH: u32 = 0x150;
const SCRIPT: u32 = 0x160;
const P_OPEN: u32 = 0x170;
const P_HOME: u32 = 0x171;
const CELL_SHOP: u32 = 0x180;
const CELL_STREET: u32 = 0x181;
const R_IN: u32 = 0x201;
const R_OUT: u32 = 0x202;
const R_KEEPER: u32 = 0x203;
const R_BED: u32 = 0x204;
const R_SWITCH: u32 = 0x205;
const R_ROOM: u32 = 0x206;
const STREET: (&str, u32) = ("dhstreet", 1);
const SHOP: (&str, u32) = ("dhshop", 2);
const DOOR_PID: u32 = 0x0200_0110;
const SWITCH_PID: u32 = 0x0200_0150;
const GRID_PID: i32 = 0x0500_0010;
const OUT_HEX: u32 = 20_100;
const IN_HEX: u32 = 15_100;
const ROOM_HEX: u32 = 15_140;
const BED_HEX: u32 = 15_150;
const KEEPER_HEX: u32 = 15_110;
const SWITCH_HEX: u32 = 20_140;
const O_DOOR: u32 = 304;
const O_GRID: u32 = 305;
const O_KEEPER: u32 = 306;
const O_SWITCH: u32 = 307;
const O_ROOM: u32 = 308;
const HOUR: i32 = 36_000;
const ENTERS: i32 = 15;
const LEAVES: i32 = 16;
const UPDATES: i32 = 23;

/// "Unlock where it begins"; "lock where it begins"; "lock at its place".
const OPENS: u32 = 0x40;
const SHUTS: u32 = 0x08;
const SHUTS_THERE: u32 = 0x20;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn placed(map: (&str, u32), reference: u32, base: u32, hex: u32) -> PlacedObject {
    PlacedObject {
        map: map.0.to_owned(),
        map_number: map.1,
        elevation: 0,
        hex,
        kind: match base {
            DOOR => PlacedKind::Door,
            KEEPER => PlacedKind::Critter,
            _ => PlacedKind::Scenery,
        },
        object_id: Some(reference),
        pid: Some(match base {
            DOOR => DOOR_PID,
            KEEPER => 0x0100_0000 + KEEPER,
            _ => SWITCH_PID,
        }),
        reference: Some(key(reference)),
        base: Some(key(base)),
        ..PlacedObject::default()
    }
}

/// What a case changes in the shop.
#[derive(Clone, Copy, Default)]
struct Case {
    /// What the package from 20 to 8 h does.
    home: u32,
    /// The room's door is the keeper's too.
    room: bool,
    /// The front door is nobody's.
    nobodys: bool,
    /// The front door is the guild's, and the keeper is of the guild.
    guild: bool,
    /// The packages have no place indoors.
    outdoors: bool,
}

struct Built {
    module: Module,
    out: LowerOutput,
}

fn package(name: &str, flags: u32, hours: Option<(i8, i32)>) -> SourcePackage {
    SourcePackage {
        editor_id: Some(name.to_owned()),
        package_type: 6,
        flags,
        behaviour_flags: 0,
        type_flags: 0,
        schedule: hours.map(|(hour, lasts)| (-1, -1, 0, hour, lasts)),
        location: Some(SourceLocation {
            location_type: 0,
            form: Some(key(R_BED)),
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

/// The shop is open from 8 to 20 h; the lock stands on its inner side.
fn build(case: Case) -> Built {
    let mut s = SimSource {
        game: "fallout3".to_owned(),
        plugins: vec![PLUGIN.to_owned()],
        ..SimSource::default()
    };
    for (id, sig, name) in [
        (DOOR, "DOOR", "DhDoor"),
        (KEEPER, "NPC_", "DhKeeper"),
        (GUILD, "FACT", "DhGuild"),
        (MARKER, "STAT", "DhMarker"),
        (SWITCH, "ACTI", "DhSwitch"),
        (SCRIPT, "SCPT", "DhSwitchScript"),
        (P_OPEN, "PACK", "DhOpen"),
        (P_HOME, "PACK", "DhHome"),
        (R_IN, "REFR", "DhInRef"),
        (R_OUT, "REFR", "DhOutRef"),
        (R_KEEPER, "ACHR", "DhKeeperRef"),
        (R_BED, "REFR", "DhBed"),
        (R_SWITCH, "REFR", "DhSwitchRef"),
        (R_ROOM, "REFR", "DhRoomRef"),
    ] {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    let lock = Some((50, None));
    for (reference, base, lock, cell) in [
        (R_IN, DOOR, lock.clone(), CELL_SHOP),
        (R_OUT, DOOR, None, CELL_STREET),
        (R_ROOM, DOOR, lock, CELL_SHOP),
        (R_KEEPER, KEEPER, None, CELL_SHOP),
        (R_BED, MARKER, None, CELL_SHOP),
        (R_SWITCH, SWITCH, None, CELL_STREET),
    ] {
        s.refs.insert(
            key(reference),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: s
                    .names
                    .iter()
                    .find(|n| n.form == key(reference))
                    .map(|n| n.editor_id.clone()),
                base: Some(key(base)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: false,
                persistent: true,
                lock,
                cell: Some(key(cell)),
                grid_cell: None,
            },
        );
        s.ref_bases.insert(key(reference), key(base));
    }
    for (base, sig, script) in [
        (DOOR, "DOOR", None),
        (KEEPER, "NPC_", None),
        (MARKER, "STAT", None),
        (SWITCH, "ACTI", Some(key(SCRIPT))),
    ] {
        s.bases.insert(
            key(base),
            SourceBase {
                sig: sig.to_owned(),
                editor_id: None,
                script,
            },
        );
    }
    s.lock_pairs.insert(key(R_IN), key(R_OUT));
    let whose = match case {
        Case { nobodys: true, .. } => None,
        Case { guild: true, .. } => Some(key(GUILD)),
        _ => Some(key(KEEPER)),
    };
    s.cell_doors.insert(
        key(R_IN),
        SourceDoor {
            cell: key(CELL_SHOP),
            owner: whose,
            lock: Some(50),
            other: Some(key(R_OUT)),
            other_owner: None,
        },
    );
    s.cell_doors.insert(
        key(R_ROOM),
        SourceDoor {
            cell: key(CELL_SHOP),
            owner: case.room.then(|| key(KEEPER)),
            lock: Some(50),
            other: None,
            other_owner: None,
        },
    );
    for id in [P_OPEN, P_HOME] {
        let cell = (!case.outdoors).then(|| key(CELL_SHOP));
        s.package_cells.insert(key(id), cell);
    }
    s.unique_refs.insert(key(KEEPER), key(R_KEEPER));
    s.actors.insert(
        key(KEEPER),
        SourceActor {
            editor_id: Some("DhKeeper".to_owned()),
            sig: "NPC_".to_owned(),
            script: None,
            packages: vec![key(P_OPEN), key(P_HOME)],
            factions: vec![(key(GUILD), 0)],
            voice: None,
            race: None,
            class: None,
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    s.packages
        .insert(key(P_OPEN), package("DhOpen", OPENS, Some((8, 12))));
    s.packages
        .insert(key(P_HOME), package("DhHome", case.home, None));
    s.base_scripts.insert(key(SWITCH), key(SCRIPT));
    s.scripts.insert(
        key(SCRIPT),
        SourceScript {
            editor_id: Some("DhSwitchScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: "scn DhSwitchScript\nbegin OnActivate\nDhInRef.Unlock\nend\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    let locked = |mut o: PlacedObject| {
        o.lock = Some(PlacedLock {
            locked: true,
            level: 50,
            key: None,
            key_pid: None,
        });
        o
    };
    let mut bed = placed(SHOP, R_BED, MARKER, BED_HEX);
    bed.marker = true;
    bed.object_id = None;
    let mut placement = Placement::new(vec![
        locked(placed(SHOP, R_IN, DOOR, IN_HEX)),
        locked(placed(SHOP, R_ROOM, DOOR, ROOM_HEX)),
        placed(STREET, R_OUT, DOOR, OUT_HEX),
        placed(SHOP, R_KEEPER, KEEPER, KEEPER_HEX),
        placed(STREET, R_SWITCH, SWITCH, SWITCH_HEX),
        bed,
    ]);
    placement.sort();
    let mut slice = SimSlice {
        name: "shop".to_owned(),
        placement,
        ..SimSlice::default()
    };
    for (map, door, hex) in [(STREET.0, R_OUT, OUT_HEX), (SHOP.0, R_IN, IN_HEX)] {
        let grid = HexAt {
            elevation: 0,
            hex: hex + 2,
        };
        slice
            .door_grids
            .insert(map.to_owned(), vec![(key(door), grid)]);
        slice.walkable.insert(
            map.to_owned(),
            vec![WalkMask {
                elevation: 0,
                hexes: (14_000..22_000).collect(),
            }],
        );
    }
    let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
    let mut facts = LowerFacts::of_slice(&slice);
    facts
        .base_scripts
        .insert(key(SWITCH), SimId::of(SimKind::Script, &key(SCRIPT)));
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    Built { module, out }
}

struct Run<'a> {
    built: &'a Built,
    world: World,
    map: Option<Instance>,
}

impl<'a> Run<'a> {
    fn new(built: &'a Built) -> Self {
        let all = built.module.globals_in_allocation_order();
        let mut world = World::new(all.len() + 8, 64);
        for (i, g) in all.iter().enumerate() {
            world.globals[i] = g.initial;
        }
        Self {
            built,
            world,
            map: None,
        }
    }

    fn global(&self, id: &SimId) -> usize {
        let all = self.built.module.globals_in_allocation_order();
        all.iter().position(|g| g.id == *id).expect("the global")
    }

    /// The state of a door's lock.
    fn lock(&self, door: u32) -> bool {
        self.world.globals[self.global(&lock_state_global(&key(door)))] == 1
    }

    fn program(&mut self, kind: &str, owner: &str) -> Instance {
        let programs = &self.built.out.plan.programs;
        let plan = programs
            .iter()
            .find(|p| p.kind == kind && p.owner == owner)
            .unwrap_or_else(|| panic!("no {kind} {owner}"));
        let bytes = &self.built.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        Instance::load("one", bytes, &mut self.world)
    }

    fn time(&mut self, day: i32, hour: i32) {
        self.world.game_time = (day * 24 + hour) * HOUR;
    }

    /// The player leaves the map they are on for another.
    fn go(&mut self, map: (&str, u32)) {
        if let Some(mut program) = self.map.take() {
            self.world.event = LEAVES;
            program.call(&mut self.world, "map_exit_p_proc");
        }
        self.enter(map);
    }

    /// A map is loaded, by coming to it or with a saved game: its program,
    /// and the update after it.
    fn enter(&mut self, map: (&str, u32)) {
        self.world.map_index = map.1 as i32;
        let shop = map == SHOP;
        for id in [O_DOOR, O_GRID, O_KEEPER, O_SWITCH, O_ROOM] {
            self.world.objects.remove(&id);
        }
        let hex = if shop { IN_HEX } else { OUT_HEX };
        let mut put = |id: u32, pid: u32, hex: u32, locked: bool| {
            let object = Obj {
                pid: pid as i32,
                hex: hex as i32,
                locked,
                ..Obj::default()
            };
            self.world.objects.insert(id, object);
        };
        put(O_DOOR, DOOR_PID, hex, shop);
        put(O_GRID, GRID_PID as u32, hex + 2, false);
        if shop {
            put(O_KEEPER, 0x0100_0000 + KEEPER, KEEPER_HEX, false);
            put(O_ROOM, DOOR_PID, ROOM_HEX, true);
        } else {
            put(O_SWITCH, SWITCH_PID, SWITCH_HEX, false);
        }
        let mut program = self.program("map", map.0);
        self.world.event = ENTERS;
        program.call(&mut self.world, "map_enter_p_proc");
        self.map = Some(program);
        if shop {
            // The keeper's own program says which object is theirs.
            let slots = self.built.module.refs.keys();
            let slot = slots.take_while(|r| **r != key(R_KEEPER)).count();
            let name = format!("r{}", slot + 1).into_bytes();
            self.world.exports.insert(name, O_KEEPER as i32);
        }
        self.update();
    }

    /// The minute's update of the map.
    fn update(&mut self) {
        self.world.event = UPDATES;
        let mut program = self.map.take().expect("on a map");
        program.call(&mut self.world, "map_update_p_proc");
        self.map = Some(program);
    }

    /// Whether the door lets the player through on this map.
    fn passes(&self) -> bool {
        let door = &self.world.objects[&O_DOOR];
        let grid = &self.world.objects[&O_GRID];
        assert_eq!(door.locked, grid.hex != door.hex + 2, "lock and grid agree");
        !door.locked
    }

    fn player_at(&mut self, hex: u32) {
        self.world.objects.get_mut(&DUDE).unwrap().hex = hex as i32;
    }
}

fn shop() -> Case {
    Case {
        home: SHUTS,
        ..Case::default()
    }
}

#[test]
fn the_shop_is_open_by_day_though_the_keeper_is_not_there() {
    let built = build(shop());
    let mut run = Run::new(&built);
    for day in 1..3 {
        for (hour, open) in [(7, false), (8, true), (9, true), (19, true), (20, false)] {
            run.time(day, hour);
            run.go(STREET);
            assert_eq!(run.passes(), open, "{hour} h, day {day}");
        }
    }
    // Days later: the last event of the day counts.
    run.time(9, 12);
    run.go(STREET);
    assert!(run.passes());
}

#[test]
fn the_hour_passes_before_the_players_eyes() {
    let built = build(shop());
    let mut run = Run::new(&built);
    run.time(1, 7);
    run.go(STREET);
    assert!(!run.passes());
    run.time(1, 8);
    run.update();
    assert!(run.passes());
    run.time(1, 21);
    run.update();
    assert!(!run.passes(), "slept past the evening");
}

#[test]
fn from_inside_it_always_opens() {
    let built = build(shop());
    assert!(built.module.inner_sides.contains(&key(R_IN)));
    let mut run = Run::new(&built);
    for hour in [7, 9, 21] {
        run.time(1, hour);
        run.go(SHOP);
        assert!(run.passes(), "{hour} h");
        assert_eq!(run.lock(R_IN), hour != 9, "the street's side, {hour} h");
    }
}

#[test]
fn who_opened_it_last_wins_until_the_next_event() {
    let built = build(shop());
    let mut run = Run::new(&built);
    run.time(1, 21);
    run.go(STREET);
    assert!(!run.passes());
    let mut switch = run.program("object", &key(SWITCH).to_string());
    run.world.self_obj = O_SWITCH;
    run.world.source_obj = DUDE;
    switch.call(&mut run.world, "use_p_proc");
    assert!(run.passes(), "the switch");
    run.time(1, 23);
    run.update();
    assert!(run.passes(), "no package writes between its events");
    run.time(2, 21);
    run.update();
    assert!(!run.passes(), "the next evening");
}

#[test]
fn the_dead_lock_nothing() {
    let built = build(shop());
    let mut run = Run::new(&built);
    run.time(1, 12);
    run.go(STREET);
    assert!(run.passes());
    let dead = built
        .module
        .globals
        .values()
        .find(|g| g.name.ends_with("KEEPERREF_DEAD"))
        .expect("the keeper's death")
        .id
        .clone();
    let dead = run.global(&dead);
    run.world.globals[dead] = 1;
    run.time(1, 22);
    run.update();
    assert!(run.passes(), "it stays as it was");
}

#[test]
fn a_lock_at_the_place_waits_while_the_player_sees_the_way() {
    let built = build(Case {
        home: SHUTS_THERE,
        ..Case::default()
    });
    let mut run = Run::new(&built);
    // Not seen: it counts from the package's beginning.
    run.time(1, 20);
    run.go(STREET);
    assert!(!run.passes());
    run.time(2, 12);
    run.go(SHOP);
    assert!(!run.lock(R_IN));
    run.time(2, 20);
    run.update();
    assert!(!run.lock(R_IN), "still on the way");
    run.world.objects.get_mut(&O_KEEPER).unwrap().hex = BED_HEX as i32;
    run.update();
    assert!(run.lock(R_IN));
}

#[test]
fn nobody_is_locked_in_behind_an_inner_door() {
    let built = build(Case {
        room: true,
        ..shop()
    });
    let mut run = Run::new(&built);
    let room = |run: &Run<'_>| run.world.objects[&O_ROOM].locked;
    run.time(1, 12);
    run.go(SHOP);
    assert!(!room(&run));
    // Wherever they are on the map: nobody knows which side is inside.
    for hex in [BED_HEX + 1, IN_HEX + 1, KEEPER_HEX + 1] {
        run.player_at(hex);
        run.time(1, 20);
        run.update();
        assert!(!room(&run), "the player is on the map");
        assert!(!run.lock(R_ROOM));
    }
    // A game saved here and loaded, also one saved before the last look.
    run.enter(SHOP);
    assert!(!run.lock(R_ROOM), "a load is no coming in");
    run.time(1, 21);
    run.update();
    assert!(!run.lock(R_ROOM));
    // Out and in again: they came by a way they can leave by.
    run.go(STREET);
    run.go(SHOP);
    assert!(run.lock(R_ROOM));
    run.enter(SHOP);
    assert!(run.lock(R_ROOM), "and a load leaves it so");
    run.time(2, 8);
    run.update();
    assert!(!run.lock(R_ROOM), "opened before their eyes");
}

#[test]
fn an_hour_that_strikes_between_save_and_load_locks_nobody_in() {
    let built = build(Case {
        room: true,
        ..shop()
    });
    let mut run = Run::new(&built);
    run.time(1, 19);
    run.go(SHOP);
    run.time(1, 20);
    run.enter(SHOP);
    assert!(!run.lock(R_ROOM));
    run.go(STREET);
    run.go(SHOP);
    assert!(run.lock(R_ROOM));
}

#[test]
fn whose_door_it_is() {
    // Their faction's.
    let built = build(Case {
        guild: true,
        ..shop()
    });
    assert_eq!(built.module.door_hours.len(), 1);
    // Nobody's: two locks in the cell, so none is known to be meant.
    let built = build(Case {
        nobodys: true,
        ..shop()
    });
    assert!(built.module.door_hours.is_empty());
    assert!(built.module.inner_sides.is_empty());
    // The room's is theirs: the front door is not.
    let built = build(Case {
        nobodys: true,
        room: true,
        ..shop()
    });
    let doors: Vec<_> = built.module.door_hours.iter().map(|h| &h.door).collect();
    assert_eq!(doors, [&key(R_ROOM)]);
    // No place, or one outdoors: not the doors of where they live.
    let built = build(Case {
        outdoors: true,
        ..shop()
    });
    assert!(built.module.door_hours.is_empty());
}
