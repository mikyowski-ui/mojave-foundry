//! The activation chain of a robot guard (the testkit's synthetic office,
//! `testkit::robot`), lowered and run in the engine's VM with the test
//! host: the terminal's item shown only while the robot is off, the
//! terminal activating the robot through its linked reference, the
//! robot's `OnActivate` run with the terminal as the action reference, its
//! state value flipping, the robot leaving its inactive state, its
//! packages re-evaluating, its talk lines stepping the value, the patrol
//! target walking the marker chain, and the ID check either taking the
//! pass or starting combat with the player.

mod support;

use std::sync::OnceLock;

use emit::{Reader, ReaderAction, ReaderBlock, Terminal};
use support::{DUDE, Event, Instance, Obj, World, assert_program_ok, load_messages};
use transpile::ir::{BaseFiles, GlobalPurpose, Module, SimConfig, SimId, SimKind};
use transpile::lower_layer;
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::testkit::robot::{self, VARIABLE01, forms::*, hexes, key};

/// Local indices of a critter program (spec 5.4, 7.4).
const L_FLAGS: usize = 7;
const L_PKG: usize = 9;
const L_EVP: usize = 16;
/// The inactive bit of `L_FLAGS`.
const INACTIVE: i32 = 8;
/// The completed-package bit of `L_FLAGS`.
const DONE: i32 = 256;

const PASS_PID: u32 = 0x0000_0042;

fn pid(base: u32) -> u32 {
    match base {
        POD => 0x0200_0011,
        TERMINAL => 0x0200_0012,
        other => 0x0100_0000 + other,
    }
}

fn facts() -> LowerFacts {
    let mut facts = LowerFacts::of_slice(&robot::slice());
    for object in &mut facts.placement.objects {
        if object.marker {
            continue;
        }
        let base = object.base.as_ref().map(support::local_id).unwrap_or(0);
        object.pid = Some(pid(base));
    }
    facts.pids.insert(key(PASS), PASS_PID);
    facts
        .base_scripts
        .insert(key(POD), SimId::of(SimKind::Script, &key(POD_SCRIPT)));
    facts
}

struct Office {
    module: Module,
    out: LowerOutput,
}

fn office() -> &'static Office {
    static OFFICE: OnceLock<Office> = OnceLock::new();
    OFFICE.get_or_init(|| {
        let module = robot::module();
        let out = lower_layer(
            &module,
            &facts(),
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("the office lowers");
        Office { module, out }
    })
}

fn program(kind: &str, owner: Option<u32>) -> &'static ProgramPlan {
    office()
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == kind && owner.is_none_or(|o| p.owner == key(o).to_string()))
        .unwrap_or_else(|| panic!("no {kind} program for {owner:?}"))
}

fn bytes(plan: &ProgramPlan) -> &'static [u8] {
    &office().out.lowered.files[&format!("scripts/{}.int", plan.stem)]
}

/// The index of the robot's `Variable01` global.
fn variable01() -> usize {
    let id = transpile::actor_state::av_global(&key(R_BOT), VARIABLE01);
    office()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == id)
        .expect("the robot's Variable01 has a global")
}

/// The index of the robot's activation mailbox
/// (`transpile::actor_state::ACTIVATION_AV`).
fn mailbox() -> usize {
    let id = transpile::actor_state::av_global(&key(R_BOT), transpile::actor_state::ACTIVATION_AV);
    office()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == id)
        .expect("the robot's activation mailbox has a global")
}

/// The world object of a placed reference: its object id + 100.
fn object_of(reference: u32) -> u32 {
    facts()
        .placement
        .objects
        .iter()
        .find(|o| o.reference == Some(key(reference)))
        .and_then(|o| o.object_id)
        .expect("placed as an object")
        + 100
}

/// The office running: the world, the map script, the terminal and the
/// robot, each program with its own instance locals (the test host keeps
/// one set; they are swapped around each call).
struct Run {
    world: World,
    terminal: Instance,
    terminal_locals: Vec<i32>,
    bot: Instance,
    bot_locals: Vec<i32>,
}

impl Run {
    fn new(pass: bool) -> Self {
        let module = &office().module;
        let bot_plan = program("critter", Some(BOT));
        let terminal_plan = program("terminal", Some(TERMINAL));
        let mut world = World::new(module.globals.len(), bot_plan.local_vars as usize);
        world.map_index = 3;
        // The robot sees the player (its check package's `GetDetected`).
        world.can_see = true;
        for (i, g) in module.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        for object in &facts().placement.objects {
            let Some(id) = object.object_id else {
                continue;
            };
            world.objects.insert(
                id + 100,
                Obj {
                    pid: object.pid.unwrap_or(0) as i32,
                    hex: object.hex as i32,
                    ..Obj::default()
                },
            );
        }
        if pass {
            world
                .objects
                .get_mut(&DUDE)
                .unwrap()
                .inventory
                .push(PASS_PID as i32);
        }
        for plan in [bot_plan, terminal_plan] {
            let path = format!("text/english/dialog/{}.msg", plan.stem);
            if let Some(bytes) = office().out.lowered.files.get(&path) {
                load_messages(&mut world, plan.row as i32 + 1, bytes);
            }
        }
        // E4: the map script runs first and exports the slots.
        let map = program("map", None);
        world.self_obj = 0;
        let mut map_script = Instance::load(&map.stem, bytes(map), &mut world);
        map_script.call(&mut world, "map_enter_p_proc");
        // The robot: its first run, then the map entry (OnLoad).
        world.self_obj = object_of(R_BOT);
        let mut bot = Instance::load(&bot_plan.stem, bytes(bot_plan), &mut world);
        bot.call(&mut world, "map_enter_p_proc");
        let bot_locals = std::mem::take(&mut world.locals);
        world.locals = vec![0; terminal_plan.local_vars as usize];
        world.self_obj = object_of(R_TERMINAL);
        let terminal = Instance::load(&terminal_plan.stem, bytes(terminal_plan), &mut world);
        let terminal_locals = std::mem::take(&mut world.locals);
        Self {
            world,
            terminal,
            terminal_locals,
            bot,
            bot_locals,
        }
    }

    fn as_bot<T>(&mut self, f: impl FnOnce(&mut World, &mut Instance) -> T) -> T {
        std::mem::swap(&mut self.world.locals, &mut self.bot_locals);
        self.world.self_obj = object_of(R_BOT);
        let out = f(&mut self.world, &mut self.bot);
        std::mem::swap(&mut self.world.locals, &mut self.bot_locals);
        out
    }

    fn as_terminal<T>(&mut self, f: impl FnOnce(&mut World, &mut Instance) -> T) -> T {
        std::mem::swap(&mut self.world.locals, &mut self.terminal_locals);
        self.world.self_obj = object_of(R_TERMINAL);
        let out = f(&mut self.world, &mut self.terminal);
        std::mem::swap(&mut self.world.locals, &mut self.terminal_locals);
        out
    }

    fn variable01(&self) -> i32 {
        self.world.globals[variable01()]
    }

    fn inactive(&self) -> bool {
        self.bot_locals[L_FLAGS] & INACTIVE != 0
    }

    /// The terminal's top reader in the plan.
    fn terminal_reader() -> &'static Terminal {
        let plan = program("terminal", Some(TERMINAL));
        let id = format!("r{}-1", plan.row);
        let spec = office()
            .out
            .plan
            .readers
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("no reader {id}"));
        let Reader::Terminal(t) = &spec.reader else {
            panic!("{id} is no terminal")
        };
        t
    }

    /// The top menu's entries the reader shows now: text and result.
    fn visible(&self) -> Vec<(String, ReaderAction)> {
        Self::terminal_reader()
            .menu
            .iter()
            .filter(|e| {
                e.condition
                    .is_none_or(|c| self.world.globals[c.gvar as usize] >= c.min)
            })
            .map(|e| {
                (
                    String::from_utf8_lossy(&e.text).into_owned(),
                    e.action.clone(),
                )
            })
            .collect()
    }

    /// Opens the terminal (left at once: Esc) and returns its options.
    fn open_terminal(&mut self) -> Vec<String> {
        self.world.source_obj = DUDE;
        self.world.reader_results = [0].into();
        self.world.readers_opened.clear();
        self.as_terminal(|w, t| t.call(w, "use_p_proc"));
        assert_eq!(
            self.world.readers_opened.len(),
            1,
            "the terminal reader opened"
        );
        self.visible().into_iter().map(|(t, _)| t).collect()
    }

    /// Chooses the terminal's shown item, reads the text its document
    /// reader shows, leaves.
    fn run_item(&mut self) -> String {
        let first_paragraph = |blocks: &[ReaderBlock]| {
            blocks
                .iter()
                .find_map(|b| match b {
                    ReaderBlock::Paragraph(t) => Some(String::from_utf8_lossy(t).into_owned()),
                    _ => None,
                })
                .unwrap_or_default()
        };
        let (_, action) = self
            .visible()
            .into_iter()
            .find(|(t, _)| t == "Run the service cycle")
            .expect("the item is shown");
        let code = match action {
            // Text only: the reader shows it as a page and stays open.
            ReaderAction::Page(blocks) => return first_paragraph(&blocks),
            ReaderAction::Result(code) => code,
            other => panic!("unexpected action {other:?}"),
        };
        // The terminal (the item), its text (closed on the last page), the
        // terminal again (Esc).
        self.world.reader_results = [code, 1, 0].into();
        self.world.readers_opened.clear();
        self.as_terminal(|w, t| t.call(w, "use_p_proc"));
        let opened: Vec<String> = self
            .world
            .readers_opened
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(opened.len(), 3, "{opened:?}");
        let doc = office()
            .out
            .plan
            .readers
            .iter()
            .find(|r| r.id == opened[1])
            .unwrap_or_else(|| {
                panic!(
                    "the item's text reader: {opened:?} {:?}",
                    office()
                        .out
                        .plan
                        .readers
                        .iter()
                        .map(|r| &r.id)
                        .collect::<Vec<_>>()
                )
            });
        let Reader::Document(d) = &doc.reader else {
            panic!("the item's text is a document")
        };
        first_paragraph(&d.body)
    }

    /// The terminal leaves the activation in the robot's mailbox (the
    /// engine's `use_obj` on a critter would loot it); the robot's next
    /// tick takes it and runs its `OnActivate`, the source object no player.
    fn deliver_uses(&mut self) {
        assert!(self.world.used.is_empty(), "no use_obj on a critter");
        assert_eq!(self.world.globals[mailbox()], 1, "the mailbox is set");
        self.world.source_obj = 0;
        self.as_bot(|w, b| b.call(w, "critter_p_proc"));
        assert_eq!(self.world.globals[mailbox()], 0, "and taken");
    }

    /// One turn of the robot, `ticks` later.
    fn turn(&mut self, ticks: i32) {
        self.world.game_time += ticks;
        self.as_bot(|w, b| b.call(w, "critter_p_proc"));
    }

    fn floats(&self) -> Vec<String> {
        self.world
            .transcript
            .iter()
            .filter_map(|e| match e {
                Event::Float(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn moves(&self) -> Vec<i32> {
        self.world
            .transcript
            .iter()
            .filter_map(|e| match e {
                Event::Move(h) => Some(*h),
                _ => None,
            })
            .collect()
    }

    /// Turns until `done` holds (at most `limit` turns of 10 ticks).
    fn until(&mut self, limit: usize, done: impl Fn(&Self) -> bool) {
        for _ in 0..limit {
            if done(self) {
                return;
            }
            self.turn(10);
        }
        assert!(
            done(self),
            "not reached in {limit} turns: {:?}",
            self.world.transcript
        );
    }

    /// Turns the robot on from the terminal and runs it until its talk
    /// reaches `Variable01 == 4`.
    fn switch_on_and_talk(&mut self) {
        let options = self.open_terminal();
        assert_eq!(options, ["Run the service cycle"]);
        assert_eq!(self.run_item(), "...starting");
        self.deliver_uses();
        self.until(60, |r| r.variable01() == 4);
    }
}

#[test]
fn every_program_loads_and_passes_the_stack_model() {
    let out = &office().out;
    let mut count = 0;
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
            count += 1;
        }
    }
    // The map script, the robot, the raider, the terminal, the pod, the
    // quest dispatcher (the dialogue's quest) and the helpers' program.
    assert_eq!(count, 7, "{:?}", out.plan.programs);
    let bot = program("critter", Some(BOT));
    for procedure in ["use_p_proc", "talk_p_proc", "critter_p_proc", "pk_tick"] {
        assert!(
            bot.procedures.iter().any(|p| p == procedure),
            "{procedure} in {:?}",
            bot.procedures
        );
    }
    assert!(bot.procedures.iter().any(|p| p.starts_with("fl_")));
    program("object", Some(POD));
}

#[test]
fn the_module_and_the_layer_are_deterministic() {
    let again = robot::module();
    assert_eq!(again.to_json(), office().module.to_json());
    let out = lower_layer(
        &again,
        &facts(),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    assert_eq!(out.lowered.files, office().out.lowered.files);
    assert_eq!(out.plan, office().out.plan);
}

#[test]
fn the_build_resolves_links_state_values_and_the_patrol() {
    let module = &office().module;
    assert_eq!(module.linked.get(&key(R_TERMINAL)), Some(&key(R_BOT)));
    let global = &module.globals[&transpile::actor_state::av_global(&key(R_BOT), VARIABLE01)];
    assert_eq!(global.purpose, GlobalPurpose::ActorState);
    assert_eq!(global.initial, 0);
    let run = &module.runs[&key(BOT)];
    let patrol = &run.slots[1].places[0];
    let hexes: Vec<u32> = patrol.patrol.iter().map(|at| at.hex).collect();
    assert_eq!(hexes, [hexes::M1, hexes::M2, hexes::M3, hexes::M4]);
    assert_eq!(
        patrol.patrol_loop, 1,
        "the chain loops back to its second point"
    );
    assert_eq!(run.slots[0].places[0].anchor, transpile::ir::Anchor::Player);
    // The robot is a friend of the player (its faction); the raider is
    // hostile and on its faction's team; the robot has no team of its own.
    assert!(!run.combat.hostile);
    assert_eq!(run.combat.team, None);
    assert!(module.runs[&key(RAIDER)].combat.hostile);
}

#[test]
fn the_robot_starts_inactive_and_neither_moves_nor_talks() {
    let mut run = Run::new(false);
    assert!(run.inactive(), "OnLoad with Variable01 0 makes it inactive");
    for _ in 0..5 {
        run.turn(400);
    }
    assert!(run.moves().is_empty(), "{:?}", run.world.transcript);
    assert_eq!(run.bot_locals[L_PKG], 0, "no package is selected");
    // The player talking to it: its OnActivate lets the default happen,
    // and an inactive actor does not talk.
    run.world.source_obj = DUDE;
    run.as_bot(|w, b| b.call(w, "talk_p_proc"));
    assert!(!run.world.transcript.contains(&Event::StartDialogue));
}

#[test]
fn the_terminal_turns_the_robot_on_through_its_linked_reference() {
    let mut run = Run::new(false);
    // Off: only the first item is shown.
    let options = run.open_terminal();
    assert_eq!(options, ["Run the service cycle"]);
    assert_eq!(run.run_item(), "...starting");
    assert!(run.world.used.is_empty(), "no use_obj on the robot");
    assert_eq!(
        run.world.globals[mailbox()],
        1,
        "the activation waits in the linked robot's mailbox"
    );
    run.deliver_uses();
    // The OnActivate block ran on the robot's tick, not as the player's.
    assert_eq!(run.variable01(), 1);
    assert!(!run.inactive(), "SetUnconscious 0 wakes it");
    // Waking re-evaluates its packages, in the same tick here.
    assert_eq!(run.bot_locals[L_EVP], 0, "the re-evaluation was taken");
    assert_ne!(run.bot_locals[L_PKG], 0, "a package is selected");
    assert!(run.world.transcript.contains(&Event::Overrides));
    // On: the second item only, which says the cycle is running.
    run.world.transcript.clear();
    let options = run.open_terminal();
    assert_eq!(options, ["Run the service cycle"]);
    assert_eq!(run.run_item(), "Service already running");
    assert!(run.world.used.is_empty());
    // Awake, the robot talks to the player.
    run.world.transcript.clear();
    run.world.source_obj = DUDE;
    run.as_bot(|w, b| b.call(w, "talk_p_proc"));
    assert!(run.world.transcript.contains(&Event::StartDialogue));
}

#[test]
fn awake_it_talks_through_its_steps_then_checks_the_player() {
    let mut run = Run::new(false);
    run.switch_on_and_talk();
    assert_eq!(
        run.floats(),
        ["Unit online.", "Running checks.", "Checks complete."]
    );
    // The wake package first (it stands at its own hex), then at 4 the
    // check near the player: it walks to the player.
    run.until(5, |r| !r.moves().is_empty());
    assert_eq!(run.moves()[0], 0, "toward the player's hex");
    assert_eq!(run.bot_locals[L_PKG], 1, "the check package");
}

#[test]
fn without_a_pass_the_check_ends_in_combat_with_the_player() {
    let mut run = Run::new(false);
    run.switch_on_and_talk();
    run.until(60, |r| !r.world.attacks.is_empty());
    let floats = run.floats();
    assert_eq!(
        &floats[3..],
        ["Show your pass.", "Show your pass now.", "Intruder."]
    );
    assert_eq!(run.variable01(), 9);
    assert_eq!(run.world.attacks, [(object_of(R_BOT), DUDE)]);
}

#[test]
fn with_a_pass_it_takes_it_and_patrols_the_marker_chain() {
    let mut run = Run::new(true);
    run.switch_on_and_talk();
    run.until(60, |r| r.variable01() == 9);
    assert_eq!(run.floats().last().unwrap(), "Pass accepted.");
    assert!(
        run.world.objects[&DUDE].inventory.is_empty(),
        "the pass was taken"
    );
    assert!(run.world.attacks.is_empty());
    // EVP: the patrol, toward the first marker; each arrival moves the
    // target to the next, and the last goes back to the second.
    run.world.transcript.clear();
    run.turn(10);
    assert_eq!(run.bot_locals[L_PKG], 2, "the patrol package");
    let mut targets = Vec::new();
    for _ in 0..5 {
        let target = *run.moves().last().expect("it walks");
        targets.push(target);
        run.world.objects.get_mut(&object_of(R_BOT)).unwrap().hex = target;
        run.world.transcript.clear();
        run.turn(10);
    }
    assert_eq!(
        targets,
        [
            hexes::M1 as i32,
            hexes::M2 as i32,
            hexes::M3 as i32,
            hexes::M4 as i32,
            hexes::M2 as i32
        ]
    );
}

#[test]
fn not_seeing_the_player_at_four_it_patrols_instead() {
    let mut run = Run::new(false);
    run.switch_on_and_talk();
    run.world.can_see = false;
    run.world.transcript.clear();
    run.until(5, |r| !r.moves().is_empty());
    assert_eq!(run.bot_locals[L_PKG], 2, "the patrol package");
    assert_eq!(run.moves()[0], hexes::M1 as i32);
    // Seen again, at the next evaluation: the check.
    run.world.can_see = true;
    run.turn(300);
    assert_eq!(run.bot_locals[L_PKG], 1, "the check package");
}

/// Someone hidden (a presence copy, a switched-off actor) is not there: the
/// engine's own perception does not look at the hidden flag.
#[test]
fn a_hidden_robot_does_not_see_the_player() {
    let mut run = Run::new(false);
    run.switch_on_and_talk();
    run.world
        .objects
        .get_mut(&object_of(R_BOT))
        .expect("the robot")
        .hidden = true;
    assert!(run.world.can_see);
    run.world.transcript.clear();
    run.until(5, |r| [1, 2].contains(&r.bot_locals[L_PKG]));
    assert_eq!(run.bot_locals[L_PKG], 2, "the patrol, not the check");
}

#[test]
fn the_raider_is_on_its_team_and_attacks_on_sight() {
    let plan = program("critter", Some(RAIDER));
    let mut world = World::new(office().module.globals.len(), plan.local_vars as usize);
    world.map_index = 3;
    world.self_obj = object_of(R_RAIDER);
    let mut raider = Instance::load(&plan.stem, bytes(plan), &mut world);
    assert_eq!(world.teams.get(&object_of(R_RAIDER)), Some(&100));
    world.can_see = true;
    // Hidden, it is not here: it attacks no one, seen or not.
    let raider_object = object_of(R_RAIDER);
    world.objects.entry(raider_object).or_default().hidden = true;
    raider.call(&mut world, "critter_p_proc");
    assert!(world.attacks.is_empty(), "{:?}", world.attacks);
    world.objects.entry(raider_object).or_default().hidden = false;
    raider.call(&mut world, "critter_p_proc");
    assert_eq!(world.attacks, [(object_of(R_RAIDER), DUDE)]);
}

#[test]
fn the_report_counts_the_pod_as_a_fallback() {
    let counts = &office().out.plan.counts;
    let reasons: Vec<&String> = counts
        .scripts
        .reasons
        .keys()
        .chain(counts.packages.reasons.keys())
        .collect();
    assert!(
        reasons.iter().any(|r| r.contains("activation children")),
        "{reasons:?}"
    );
}

#[test]
fn a_travel_package_runs_its_end_event_once_when_it_arrives() {
    // Awake but with Variable01 at 0, only the idle package holds: a travel
    // to its own placed hex, where it stands. Arriving completes it: its
    // OnPackageEnd block runs in the tick, without any switch to another
    // package (activate, then SetUnconscious 1).
    let mut run = Run::new(false);
    run.bot_locals[L_FLAGS] &= !INACTIVE;
    run.bot_locals[L_EVP] = 1;
    run.turn(10);
    assert_eq!(run.bot_locals[L_PKG], 4, "the idle package");
    assert_ne!(run.bot_locals[L_FLAGS] & DONE, 0, "it completed");
    assert!(run.inactive(), "its end block ran on arrival");
    // A second evaluation that keeps it selected does not run it again.
    run.bot_locals[L_FLAGS] &= !INACTIVE;
    run.bot_locals[L_EVP] = 1;
    run.turn(10);
    assert_eq!(run.bot_locals[L_PKG], 4);
    assert!(!run.inactive(), "the end ran once");
    // Variable01 1: the wake package replaces it, and the switch clears
    // the bit.
    run.world.globals[variable01()] = 1;
    run.bot_locals[L_EVP] = 1;
    run.turn(10);
    assert_eq!(run.bot_locals[L_PKG], 3, "the wake package");
    assert!(!run.inactive());
    assert_eq!(run.bot_locals[L_FLAGS] & DONE, 0, "cleared by the switch");
}
