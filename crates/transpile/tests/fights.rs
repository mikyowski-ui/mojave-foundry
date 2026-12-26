//! `StartCombat` of a line (`transpile::fights`, contracts 14.130): the
//! engine takes no attack while a talk window is open, so the line leaves
//! whom to attack, and the attacker's next tick attacks. Run in the
//! engine's VM with the runtime test host. Everything is invented.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build_with, f, key, object};
use transpile::actor_state::av_global;
use transpile::fights::FIGHT_AV;
use transpile::helpers::striker_global;
use transpile::ir::{AiData, BaseFiles, SimConfig};
use transpile::source::{
    SimSource, SourceBody, SourceInfo, SourceName, SourceRelation, SourceResponse, SourceTopic,
};
use transpile::{build_module, lower_layer};

const TOPIC: u32 = 0x870;
const INFO: u32 = 0x871;

/// When a line's script runs.
#[derive(Clone, Copy, PartialEq)]
enum When {
    Begin,
    End,
}

/// The merchant's one line in the topic `editor_id`.
fn line(source: &mut SimSource, editor_id: &str, when: When, script: &str) {
    source.quests.get_mut(&key(f::QUEST)).expect("quest").flags = 1;
    source.names.push(SourceName {
        form: key(TOPIC),
        sig: "DIAL".to_owned(),
        editor_id: editor_id.to_owned(),
    });
    source.names.sort();
    source.topics.insert(
        key(TOPIC),
        SourceTopic {
            editor_id: Some(editor_id.to_owned()),
            name: Some("Topic".to_owned()),
            topic_type: 0,
            flags: 0,
            priority: 50.0,
        },
    );
    let body = |at: When| {
        (at == when).then(|| SourceBody {
            source: script.to_owned(),
            vars: Vec::new(),
            references: Vec::new(),
        })
    };
    source.infos.insert(
        key(INFO),
        SourceInfo {
            topic: key(TOPIC),
            quest: Some(key(f::QUEST)),
            order: (0, 0),
            info_type: 0,
            next_speaker: 0,
            flags: 0,
            speaker: Some(key(f::MERCHANT)),
            prompt: None,
            responses: vec![SourceResponse {
                number: 1,
                emotion_type: 0,
                emotion_value: 0,
                text: "You asked for it.".to_owned(),
            }],
            conditions: Vec::new(),
            choices: Vec::new(),
            link_from: Vec::new(),
            add_topics: Vec::new(),
            begin: body(When::Begin),
            end: body(When::End),
            challenge: None,
            label: None,
            knam: None,
            knam_sig: None,
            follow_up: Vec::new(),
        },
    );
}

struct Play {
    built: Built,
    world: World,
    merchant: Instance,
    guard: Option<(Instance, Vec<i32>)>,
}

impl Play {
    fn new(built: Built) -> Self {
        let (mut world, merchant) = built.run_merchant();
        // The persons' objects, as the map script exports them.
        for (k, form) in built.module.refs.keys().enumerate() {
            if let Some(r) = [f::R_MERCHANT, f::R_GUARD]
                .iter()
                .find(|r| key(**r) == *form)
            {
                let name = format!("r{}", k + 1).into_bytes();
                world.exports.insert(name, object(*r) as i32);
            }
        }
        let guard = built
            .out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "critter" && p.owner == key(f::GUARD).to_string())
            .map(|plan| {
                let own = vec![0; plan.local_vars as usize];
                let theirs = std::mem::replace(&mut world.locals, own);
                world.self_obj = object(f::R_GUARD);
                let program = Instance::load(&plan.stem, built.bytes(plan), &mut world);
                (program, std::mem::replace(&mut world.locals, theirs))
            });
        Self {
            built,
            world,
            merchant,
            guard,
        }
    }

    /// The merchant greets with a line whose script is `script`.
    fn greeting(when: When, script: &str) -> Self {
        Self::new(build_with("", |s, _| line(s, "GREETING", when, script)))
    }

    /// The player talks to the merchant and leaves.
    fn talk(&mut self) {
        self.world.self_obj = object(f::R_MERCHANT);
        self.merchant.call(&mut self.world, "talk_p_proc");
        assert!(!self.world.calls_of("start_gdialog").is_empty());
        assert!(!self.world.in_dialogue, "the window is closed");
    }

    fn tick(&mut self) {
        self.built.tick(&mut self.world, &mut self.merchant);
        if let Some((guard, locals)) = &mut self.guard {
            std::mem::swap(&mut self.world.locals, locals);
            self.world.self_obj = object(f::R_GUARD);
            guard.call(&mut self.world, "critter_p_proc");
            std::mem::swap(&mut self.world.locals, locals);
        }
    }

    fn asked(&self, who: u32) -> i32 {
        self.world.globals[self.built.global(&av_global(&key(who), FIGHT_AV))]
    }
}

const MERCHANT: u32 = 101;
const GUARD: u32 = 102;

#[test]
fn a_line_in_a_window_attacks_at_the_next_tick_and_once() {
    for when in [When::Begin, When::End] {
        let mut play = Play::greeting(when, "StartCombat player\n");
        play.tick();
        assert_eq!(play.world.attacks, [], "nobody asked yet");
        play.talk();
        assert_eq!(play.world.attacks, [], "not in the window");
        assert_eq!(play.asked(f::R_MERCHANT), 1);
        play.tick();
        assert_eq!(play.world.attacks, [(MERCHANT, DUDE)]);
        assert_eq!(play.asked(f::R_MERCHANT), 0);
        play.tick();
        assert_eq!(play.world.attacks.len(), 1, "one line, one attack");
    }
}

/// Contracts 14.126: whom a line sends at the player began the fight, in a
/// world where somebody may help him.
#[test]
fn whom_a_line_sends_at_him_began_it() {
    for (script, began) in [
        ("StartCombat player\n", MERCHANT),
        ("StartCombat RtGuardRef\n", 0),
    ] {
        let mut play = Play::new(build_with("", |s, _| {
            s.actors.get_mut(&key(f::MERCHANT)).unwrap().ai = Some(AiData {
                aggression: 1,
                confidence: 3,
                assistance: 2,
                ..AiData::default()
            });
            let town = s.factions.get_mut(&key(f::TOWN_FACTION)).unwrap();
            town.relations.push(SourceRelation {
                other: key(f::PLAYER_FACTION),
                modifier: 0,
                reaction: Some(2),
            });
            line(s, "GREETING", When::End, script);
        }));
        play.talk();
        let striker = play.built.global(&striker_global());
        assert_eq!(play.world.globals[striker], 0, "not before the attack");
        play.tick();
        assert_eq!(play.world.attacks.len(), 1);
        assert_eq!(play.world.globals[striker], began as i32, "{script}");
    }
}

#[test]
fn another_person_attacks_and_several_do() {
    let script = "RtGuardRef.StartCombat player\nStartCombat player\n";
    let mut play = Play::greeting(When::End, script);
    play.talk();
    play.tick();
    assert_eq!(play.world.attacks, [(MERCHANT, DUDE), (GUARD, DUDE)]);
}

#[test]
fn the_last_opponent_named_counts() {
    let script = "StartCombat player\nStartCombat RtGuardRef\n";
    let mut play = Play::greeting(When::End, script);
    play.talk();
    play.tick();
    assert_eq!(play.world.attacks, [(MERCHANT, GUARD)]);
}

#[test]
fn a_stop_after_it_takes_it_back_and_one_before_it_does_not() {
    for (script, fights) in [
        ("StartCombat player\nStopCombat\n", 0),
        ("StopCombat\nStartCombat player\n", 1),
    ] {
        let mut play = Play::greeting(When::End, script);
        play.talk();
        play.tick();
        assert_eq!(play.world.attacks.len(), fights, "{script}");
    }
}

#[test]
fn an_actor_placed_many_times_has_the_code_once() {
    // Every place has a global of its own; the procedure's locals must not
    // grow with them (the engine takes 160 at most).
    let (mut source, mut slice) = rt_support::source("");
    line(
        &mut source,
        "GREETING",
        When::End,
        "StartCombat RtGuardRef\n",
    );
    for n in 0..200 {
        let r = key(0xD00 + n);
        let first = source.refs[&key(f::R_MERCHANT)].clone();
        source.refs.insert(r.clone(), first);
        source.ref_bases.insert(r.clone(), key(f::MERCHANT));
        let mut object = slice.placement.objects[0].clone();
        object.reference = Some(r);
        object.object_id = Some(200 + n);
        object.hex += 2 * n;
        slice.placement.objects.push(object);
    }
    let config = SimConfig::default();
    let module = build_module(&source, &slice, &config).expect("the world builds");
    assert_eq!(module.talk_fights.len(), 201, "each place may be told");
    let facts = rt_support::facts(&slice);
    let out = lower_layer(&module, &facts, &BaseFiles::default(), &config)
        .expect("within the engine's limits");
    let built = Built { module, out };
    let plan = built.program("critter", f::MERCHANT);
    let asm = built.asm(plan);
    assert_eq!(asm.matches("attack_setup").count(), 1, "{asm}");
}

#[test]
fn it_lapses_with_the_dead_and_waits_for_the_absent() {
    let against_guard = || Play::greeting(When::End, "StartCombat RtGuardRef\n");
    for dead in [MERCHANT, GUARD] {
        let mut play = against_guard();
        play.talk();
        play.world.objects.get_mut(&dead).unwrap().damage = 0x80 | 1;
        play.tick();
        play.world.objects.get_mut(&dead).unwrap().damage = 0;
        play.tick();
        assert_eq!(play.world.attacks, [], "{dead} was dead");
    }
    // On another floor than the player, either of the two.
    for away in [MERCHANT, GUARD] {
        let mut play = against_guard();
        play.talk();
        play.world.objects.get_mut(&away).unwrap().elevation = 1;
        play.tick();
        assert_eq!(play.world.attacks, [], "{away} is upstairs");
        play.world.objects.get_mut(&away).unwrap().elevation = 0;
        play.tick();
        assert_eq!(play.world.attacks, [(MERCHANT, GUARD)]);
    }
}

#[test]
fn a_line_without_a_window_attacks_at_once() {
    let script = "if RtResult == 0\nset RtResult to 1\nSay RtNews\nendif\n";
    let built = build_with(script, |s, _| {
        line(s, "RtNews", When::End, "StartCombat player\n");
    });
    let mut play = Play::new(built);
    play.tick();
    play.tick();
    assert_eq!(play.world.calls_of("float_msg").len(), 1, "it was said");
    assert_eq!(play.world.attacks, [(MERCHANT, DUDE)]);
    // The topic is offered in the talk too; saying it here asks nothing.
    assert_eq!(play.asked(f::R_MERCHANT), 0);
}

#[test]
fn a_talk_without_a_fight_has_no_state_for_one() {
    let play = Play::greeting(When::End, "set RtResult to 1\n");
    assert!(play.built.module.talk_fights.is_empty());
    let id = av_global(&key(f::R_MERCHANT), FIGHT_AV);
    assert!(!play.built.has_global(&id));
}
