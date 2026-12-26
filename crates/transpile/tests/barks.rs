//! Ambient lines (`transpile::barks`, contracts 14.28): the source engine's
//! own topics lowered to shared programs, and run in the engine's VM with
//! the runtime test host: who says what, on which event, how often, and
//! with which clip. Everything is invented.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, f, key, object};
use transpile::barks::{self, BarkKind};
use transpile::diag::Category;
use transpile::ir::{BaseFiles, FormKey, SimConfig};
use transpile::lowered::ProgramPlan;
use transpile::source::{
    SimSource, SourceBody, SourceCondition, SourceInfo, SourceName, SourcePackage, SourceQuest,
    SourceResponse, SourceTopic,
};

const HELLO: u32 = 0x8A0;
const IDLE: u32 = 0x8A1;
const NORMAL_TO_COMBAT: u32 = 0x8A2;
const ATTACK: u32 = 0x8A3;
const HIT: u32 = 0x8A4;
const DEATH: u32 = 0x8A5;
const DEATH_RESPONSE: u32 = 0x8A6;
const COMBAT_TO_NORMAL: u32 = 0x8A7;
const STEAL: u32 = 0x8A8;
const LINE: u32 = 0x900;
const URGENT_QUEST: u32 = 0x8B0;
const PACKAGE: u32 = 0x8B8;
const VOICE_A: u32 = 0x8C0;
const VOICE_B: u32 = 0x8C1;

/// The first message id of the lines' texts and of their clips.
const TEXT: i32 = 10_000;
const CLIP: i32 = 1_000_000;

fn name(source: &mut SimSource, form: u32, sig: &str, editor_id: &str) {
    source.names.push(SourceName {
        form: key(form),
        sig: sig.to_owned(),
        editor_id: editor_id.to_owned(),
    });
    source.names.sort();
}

fn topic(source: &mut SimSource, form: u32, editor_id: &str) {
    name(source, form, "DIAL", editor_id);
    source.topics.insert(
        key(form),
        SourceTopic {
            editor_id: Some(editor_id.to_owned()),
            name: None,
            topic_type: 1,
            flags: 0,
            priority: 50.0,
        },
    );
}

/// The engine's topics this test uses, and the quest running.
fn topics(source: &mut SimSource) {
    for (form, editor_id) in [
        (HELLO, "HELLO"),
        (IDLE, "IdleChatter"),
        (NORMAL_TO_COMBAT, "NormalToCombat"),
        (ATTACK, "Attack"),
        (HIT, "Hit"),
        (DEATH, "Death"),
        (DEATH_RESPONSE, "DeathResponse"),
        (COMBAT_TO_NORMAL, "CombatToNormal"),
        (STEAL, "Steal"),
    ] {
        topic(source, form, editor_id);
    }
    source.quests.get_mut(&key(f::QUEST)).expect("quest").flags = 1;
}

/// GetIsID of `base`, run on the subject (0) or the target (1).
fn is_id(base: u32, run_on: u32) -> SourceCondition {
    SourceCondition::literal(72, "==", 1.0)
        .with_form(key(base))
        .on(run_on, None)
}

/// Line `n` of `topic`: one response per text.
fn line(
    source: &mut SimSource,
    topic: u32,
    n: u32,
    texts: &[&str],
    conditions: Vec<SourceCondition>,
) -> FormKey {
    let info = SourceInfo {
        topic: key(topic),
        quest: Some(key(f::QUEST)),
        order: (0, u64::from(n)),
        info_type: 1,
        next_speaker: 0,
        flags: 0,
        speaker: None,
        prompt: None,
        responses: texts
            .iter()
            .zip(1..)
            .map(|(text, number)| SourceResponse {
                number,
                emotion_type: 0,
                emotion_value: 0,
                text: (*text).to_owned(),
            })
            .collect(),
        conditions,
        choices: Vec::new(),
        link_from: Vec::new(),
        add_topics: Vec::new(),
        begin: None,
        end: None,
        challenge: None,
        label: None,
        knam: None,
        knam_sig: None,
        follow_up: Vec::new(),
    };
    source.infos.insert(key(LINE + n), info);
    key(LINE + n)
}

/// A sandbox package of the merchant's with these flags.
fn package(source: &mut SimSource, flags: u32, behaviour_flags: u16) {
    name(source, PACKAGE, "PACK", "RtStay");
    source.packages.insert(
        key(PACKAGE),
        SourcePackage {
            editor_id: Some("RtStay".to_owned()),
            package_type: 12,
            flags,
            behaviour_flags,
            type_flags: 0,
            schedule: None,
            location: None,
            target: None,
            conditions: Vec::new(),
            events: Vec::new(),
            topic: None,
            patrol_repeats: None,
        },
    );
    source
        .actors
        .get_mut(&key(f::MERCHANT))
        .expect("merchant")
        .packages = vec![key(PACKAGE)];
}

fn build(edit: impl FnOnce(&mut SimSource)) -> Built {
    rt_support::build_with("set s to 0\n", |s, _| {
        topics(s);
        edit(s);
    })
}

/// The one shared program.
fn shared(built: &Built) -> &ProgramPlan {
    let mut all = built.out.plan.programs.iter().filter(|p| p.kind == "barks");
    let plan = all.next().expect("a shared program");
    assert!(all.next().is_none(), "one shared program");
    plan
}

/// A running world: both speakers' programs and the shared one.
struct Scene<'a> {
    built: &'a Built,
    world: World,
    merchant: Instance,
    guard: Option<Instance>,
    shared: Instance,
    /// The guard's locals while the merchant's are in the world.
    guard_locals: Vec<i32>,
}

impl<'a> Scene<'a> {
    /// Everyone on their places at noon of some day, the player far off.
    fn new(built: &'a Built) -> Self {
        let (mut world, merchant) = built.run_merchant();
        world.game_time = 100_000;
        let owner = key(f::GUARD).to_string();
        let plan = built.out.plan.programs.iter().find(|p| p.owner == owner);
        let guard = plan.map(|p| Instance::load(&p.stem, built.bytes(p), &mut world));
        let guard_locals = vec![0; plan.map_or(0, |p| p.local_vars as usize)];
        let plan = shared(built);
        let shared = Instance::load(&plan.stem, built.bytes(plan), &mut world);
        let mut scene = Self {
            built,
            world,
            merchant,
            guard,
            shared,
            guard_locals,
        };
        scene.player_at(20_140);
        scene
    }

    fn player_at(&mut self, hex: i32) {
        self.world.objects.get_mut(&DUDE).expect("dude").hex = hex;
    }

    /// Runs `procedure` of the merchant (or of the guard), then the shared
    /// program; the ids of the messages floated.
    fn run(&mut self, guard: bool, procedure: &str) -> Vec<i32> {
        self.world.calls.clear();
        if guard {
            std::mem::swap(&mut self.world.locals, &mut self.guard_locals);
            self.world.self_obj = object(f::R_GUARD);
            let guard = self.guard.as_mut().expect("the guard's program");
            guard.call(&mut self.world, procedure);
            std::mem::swap(&mut self.world.locals, &mut self.guard_locals);
        } else {
            self.world.self_obj = object(f::R_MERCHANT);
            self.merchant.call(&mut self.world, procedure);
        }
        self.serve()
    }

    fn serve(&mut self) -> Vec<i32> {
        let floats = self.world.floats.len();
        self.world.self_obj = 0;
        self.shared.call(&mut self.world, "start");
        let said = self.world.floats.len() - floats;
        let ids: Vec<i32> = self
            .world
            .calls_of("message_str")
            .into_iter()
            .map(|a| a[1])
            .filter(|id| (TEXT..CLIP).contains(id))
            .collect();
        assert_eq!(ids.len(), said, "one text per float");
        ids
    }

    /// The merchant's turn in peace, `later` ticks after the last.
    fn tick(&mut self, later: i32) -> Vec<String> {
        self.world.game_time += later;
        let ids = self.run(false, "critter_p_proc");
        self.texts(&ids)
    }

    /// The merchant's own turn in a fight, `later` ticks after the last.
    fn turn(&mut self, later: i32) -> Vec<String> {
        self.world.game_time += later;
        self.world.combat = true;
        self.world.fixed_param = 4;
        let ids = self.run(false, "combat_p_proc");
        self.texts(&ids)
    }

    fn texts(&self, ids: &[i32]) -> Vec<String> {
        ids.iter()
            .map(|id| message(self.built, *id).expect("the line's text").1)
            .collect()
    }
}

/// The sound field and the text of a message of the shared program.
fn message(built: &Built, id: i32) -> Option<(String, String)> {
    let path = format!("text/english/dialog/{}.msg", shared(built).stem);
    let file = String::from_utf8_lossy(&built.out.lowered.files[&path]).into_owned();
    let row = file
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{{{id}}}{{")))?
        .strip_suffix('}')?
        .to_owned();
    let (sound, text) = row.split_once("}{")?;
    Some((sound.to_owned(), text.to_owned()))
}

const NEAR: i32 = 20_102;
const FAR: i32 = 20_140;

#[test]
fn a_hello_is_said_once_as_the_player_comes_near() {
    let built = build(|s| {
        line(
            s,
            HELLO,
            1,
            &["Well met.", "Stay a while."],
            vec![is_id(f::MERCHANT, 0)],
        );
    });
    let mut scene = Scene::new(&built);
    assert!(scene.tick(100).is_empty(), "far off");
    scene.player_at(NEAR);
    // Every response of the INFO, in one float over the speaker.
    assert_eq!(scene.tick(100), ["Well met. Stay a while."]);
    assert_eq!(scene.world.floats, [object(f::R_MERCHANT)]);
    // While the player stays, nothing more; nor when it comes back early.
    for _ in 0..10 {
        assert!(scene.tick(100).is_empty(), "the player stays");
    }
    let gap = built.module.barks.timing.hello_gap;
    scene.player_at(FAR);
    scene.tick(100);
    scene.player_at(NEAR);
    assert_eq!(scene.tick(100).len(), 1, "the gap had passed long ago");
    scene.player_at(FAR);
    scene.tick(gap / 3);
    scene.player_at(NEAR);
    assert!(scene.tick(gap / 3).is_empty(), "back too soon");
}

#[test]
fn a_hello_about_a_wound_is_not_said_to_an_unhurt_player() {
    // In a talk an unanswered health reads lightly hurt; a bark does not.
    let built = build(|s| {
        let hurt = SourceCondition::literal(431, "<", 1.0).on(1, None);
        line(
            s,
            HELLO,
            1,
            &["You are wounded."],
            vec![is_id(f::MERCHANT, 0), hurt],
        );
    });
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    assert!(scene.tick(100).is_empty());
}

#[test]
fn an_idle_line_waits_for_the_source_timer() {
    let built = build(|s| {
        line(s, IDLE, 1, &["Hm hm."], vec![is_id(f::MERCHANT, 0)]);
    });
    assert_eq!(built.module.barks.timing.idle, (150, 600));
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR + 6);
    assert!(
        scene.tick(100).is_empty(),
        "the first turn starts the timer"
    );
    // The host's `random` gives 0: the timer is what the program adds.
    assert_eq!(scene.world.calls_of("random"), [[150, 600]]);
    assert_eq!(scene.tick(100), ["Hm hm."]);
    assert_eq!(scene.world.calls_of("random"), [[150, 600]], "drawn again");
    // Nobody hears it from across the map: the timer runs on, unsaid.
    scene.player_at(FAR);
    assert!(scene.tick(100).is_empty());
    assert_eq!(scene.world.calls_of("random"), [[150, 600]]);
}

#[test]
fn the_running_package_may_forbid_the_lines_said_in_peace() {
    use fnv_esm::PackageData as P;
    let said = |flags: u32, behaviour: u16| {
        let built = build(|s| {
            line(s, HELLO, 1, &["Well met."], vec![is_id(f::MERCHANT, 0)]);
            package(s, flags, behaviour);
        });
        let mut scene = Scene::new(&built);
        scene.player_at(NEAR);
        (0..4).map(|_| scene.tick(100).len()).sum::<usize>()
    };
    assert_eq!(said(0, 0), 1, "the default behaviour greets");
    assert_eq!(said(P::SKIP_FALLOUT_BEHAVIOUR, 0), 0);
    assert_eq!(said(P::SKIP_FALLOUT_BEHAVIOUR, P::ALLOW_IDLE_CHATTER), 0);
    assert_eq!(said(P::SKIP_FALLOUT_BEHAVIOUR, P::HELLOS_TO_PLAYER), 1);
}

#[test]
fn speakers_share_one_choice_and_pass_what_only_they_can_test() {
    // Any speaker that carries an item of the misc kind.
    let carries = || SourceCondition::literal(47, ">=", 1.0).with_form(key(f::MISC));
    let built = build(|s| {
        line(s, HELLO, 1, &["Look what I have."], vec![carries()]);
        line(s, HELLO, 2, &["Nothing on me."], Vec::new());
    });
    let barks = &built.module.barks;
    assert_eq!(barks.speakers.len(), 2);
    assert_eq!(barks.profiles.len(), 1, "one choice for both");
    for base in [f::MERCHANT, f::GUARD] {
        assert_eq!(
            barks.speakers[&key(base)].asks[&BarkKind::Hello]
                .terms
                .len(),
            1
        );
        // The texts are the shared program's alone.
        let plan = built.program("critter", base);
        assert!(!built.asm(plan).contains("Look what I have."));
        let own = format!("text/english/dialog/{}.msg", plan.stem);
        if let Some(own) = built.out.lowered.files.get(&own) {
            assert!(!String::from_utf8_lossy(own).contains("Look what I have."));
        }
    }
    let mut scene = Scene::new(&built);
    scene.world.give(object(f::R_GUARD), f::MISC);
    scene.player_at(NEAR);
    assert_eq!(scene.tick(100), ["Nothing on me."], "the merchant");
    scene.world.game_time += 100;
    let ids = scene.run(true, "critter_p_proc");
    assert_eq!(scene.texts(&ids), ["Look what I have."], "the guard");
    assert_eq!(
        scene.world.floats,
        [object(f::R_MERCHANT), object(f::R_GUARD)]
    );
}

#[test]
fn a_line_for_another_actors_ears_is_not_said_to_the_player() {
    let built = build(|s| {
        line(
            s,
            HELLO,
            1,
            &["Morning, guard."],
            vec![is_id(f::MERCHANT, 0), is_id(f::GUARD, 1)],
        );
        line(s, HELLO, 2, &["Morning."], vec![is_id(f::MERCHANT, 0)]);
    });
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    assert_eq!(scene.tick(100), ["Morning."]);
    assert_eq!(built.module.barks.speakers[&key(f::MERCHANT)].lines, 1);
}

#[test]
fn the_quest_of_higher_priority_speaks_first_while_it_runs() {
    let with_flags = |flags: u8| {
        build(|s| {
            name(s, URGENT_QUEST, "QUST", "RtUrgent");
            let quest = SourceQuest {
                editor_id: Some("RtUrgent".to_owned()),
                flags,
                priority: 90,
                stages: Vec::new(),
                objectives: Vec::new(),
                ..s.quests[&key(f::QUEST)].clone()
            };
            s.quests.insert(key(URGENT_QUEST), quest);
            line(s, HELLO, 1, &["Any day."], vec![is_id(f::MERCHANT, 0)]);
            let urgent = line(s, HELLO, 2, &["At last!"], vec![is_id(f::MERCHANT, 0)]);
            s.infos.get_mut(&urgent).expect("info").quest = Some(key(URGENT_QUEST));
        })
    };
    for (flags, text) in [(1, "At last!"), (0, "Any day.")] {
        let built = with_flags(flags);
        let mut scene = Scene::new(&built);
        scene.player_at(NEAR);
        assert_eq!(scene.tick(100), [text]);
    }
}

#[test]
fn a_fight_has_its_lines_on_its_events_and_timers() {
    let built = build(|s| {
        for (n, topic, text) in [
            (1, NORMAL_TO_COMBAT, "To arms!"),
            (2, ATTACK, "Take that!"),
            (3, HIT, "Ow!"),
            (4, DEATH, "Argh."),
            (5, COMBAT_TO_NORMAL, "That is that."),
        ] {
            line(s, topic, n, &[text], vec![is_id(f::MERCHANT, 0)]);
        }
    });
    assert_eq!(built.module.barks.timing.attack, (50, 300));
    let mut scene = Scene::new(&built);
    assert!(scene.tick(100).is_empty(), "peace");
    // The timers draw the least time: the host's `random` gives 0, so the
    // draw is checked by its operands.
    assert_eq!(scene.turn(50), ["To arms!"]);
    assert_eq!(scene.world.calls_of("random"), [[50, 300]]);
    assert_eq!(scene.turn(50), ["Take that!"]);
    assert_eq!(scene.world.calls_of("random"), [[50, 300]]);
    // Not on another's turn, nor on a join test.
    scene.world.fixed_param = 5;
    assert!(scene.run(false, "combat_p_proc").is_empty());
    // Hit twice in one round: one cry.
    let ids = scene.run(false, "damage_p_proc");
    assert_eq!(scene.texts(&ids), ["Ow!"]);
    assert!(scene.run(false, "damage_p_proc").is_empty());
    // The fight is over: said once.
    scene.world.combat = false;
    assert_eq!(scene.tick(50), ["That is that."]);
    assert!(scene.tick(50).is_empty());
    // It dies in a fight; out of one it falls silent.
    assert!(scene.run(false, "destroy_p_proc").is_empty());
    scene.world.combat = true;
    let ids = scene.run(false, "destroy_p_proc");
    assert_eq!(scene.texts(&ids), ["Argh."]);
}

#[test]
fn a_friends_death_is_answered_by_its_team_alone() {
    // Both in the town's faction, or the guard in the gang's.
    for (together, said) in [(true, 1), (false, 0)] {
        let built = build(|s| {
            line(s, DEATH_RESPONSE, 1, &["No!"], vec![is_id(f::MERCHANT, 0)]);
            line(s, ATTACK, 2, &["Hah!"], vec![is_id(f::GUARD, 0)]);
            if together {
                s.actors.get_mut(&key(f::GUARD)).expect("guard").factions =
                    vec![(key(f::TOWN_FACTION), 1)];
            }
        });
        let mut scene = Scene::new(&built);
        scene.turn(50);
        scene.run(true, "destroy_p_proc");
        assert_eq!(scene.turn(50).len(), said, "together: {together}");
        assert!(scene.turn(50).is_empty(), "answered once");
    }
}

#[test]
fn each_line_names_the_clip_of_its_speakers_voice() {
    let build = |files: bool| {
        rt_support::build_with("set s to 0\n", |s, facts| {
            topics(s);
            line(s, HELLO, 1, &["Well met."], Vec::new());
            for (base, voice) in [(f::MERCHANT, VOICE_A), (f::GUARD, VOICE_B)] {
                s.actors.get_mut(&key(base)).expect("actor").voice = Some(key(voice));
            }
            // Only the merchant's voice has a recording.
            facts.voices.insert(
                (key(LINE + 1), 1),
                [(key(VOICE_A), "test/v_0123456789ab".to_owned())].into(),
            );
            facts.voice_files = files;
        })
    };
    let built = build(true);
    let clip = "test/v_0123456789ab".to_owned();
    assert_eq!(
        message(&built, CLIP + 1),
        Some((clip.clone(), clip.clone()))
    );
    assert_eq!(
        message(&built, TEXT + 1),
        Some((String::new(), "Well met.".to_owned()))
    );
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    assert_eq!(scene.tick(100), ["Well met."]);
    let words: Vec<&str> = scene.world.calls.iter().map(|(w, _)| w.as_str()).collect();
    let float = words.iter().position(|w| *w == "float_msg");
    let speak = words.iter().position(|w| *w == "mod_speak");
    assert!(float.is_some() && float < speak, "the text, then the voice");
    assert_eq!(
        scene.world.calls_of("mod_speak")[0][0],
        object(f::R_MERCHANT) as i32
    );
    let ids: Vec<i32> = scene
        .world
        .calls_of("message_str")
        .iter()
        .map(|a| a[1])
        .collect();
    assert_eq!(ids, [TEXT + 1, CLIP + 1]);
    // The guard asks in its own voice.
    scene.world.game_time += 100;
    scene.run(true, "critter_p_proc");
    let ids = scene.world.calls_of("message_str");
    assert_eq!(ids[1][1], CLIP + 20_000 + 1);
    assert_eq!(message(&built, CLIP + 20_000 + 1), None);

    // A build without audio files names the clip and plays nothing.
    let built = build(false);
    assert_eq!(message(&built, CLIP + 1), Some((clip.clone(), clip)));
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    assert_eq!(scene.tick(100), ["Well met."]);
    assert!(scene.world.calls_of("mod_speak").is_empty());
}

#[test]
fn a_line_said_once_runs_its_script_and_gives_way() {
    let built = build(|s| {
        let once = line(s, IDLE, 1, &["Psst."], vec![is_id(f::MERCHANT, 0)]);
        let info = s.infos.get_mut(&once).expect("info");
        info.flags = 0x04;
        info.end = Some(SourceBody {
            source: "set RtResult to RtResult + 1\n".to_owned(),
            vars: Vec::new(),
            references: Vec::new(),
        });
        // A random pair after it, its last one the end of the group.
        for (n, flags) in [(2, 0x02), (3, 0x22)] {
            let text = format!("Hm {n}.");
            let info = line(s, IDLE, n, &[&text], vec![is_id(f::MERCHANT, 0)]);
            s.infos.get_mut(&info).expect("info").flags = flags;
        }
    });
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    scene.tick(100);
    assert_eq!(scene.tick(100), ["Psst."]);
    assert_eq!(scene.world.globals[built.result(1)], 1);
    // One of the pair from now on: the second is drawn against the first.
    for _ in 0..3 {
        assert_eq!(scene.tick(100), ["Hm 2."]);
        assert!(scene.world.calls_of("random").contains(&vec![1, 2]));
    }
    assert_eq!(scene.world.globals[built.result(1)], 1);
}

#[test]
fn someone_who_is_not_here_says_nothing() {
    let built = build(|s| {
        line(s, HELLO, 1, &["Well met."], vec![is_id(f::MERCHANT, 0)]);
        line(
            s,
            NORMAL_TO_COMBAT,
            2,
            &["To arms!"],
            vec![is_id(f::MERCHANT, 0)],
        );
    });
    let mut scene = Scene::new(&built);
    scene.world.hidden.insert(object(f::R_MERCHANT));
    scene.player_at(NEAR);
    assert!(scene.tick(100).is_empty());
    assert!(scene.turn(100).is_empty());
    scene.world.hidden.clear();
    scene.world.combat = false;
    scene.tick(100);
    assert_eq!(scene.tick(100), ["Well met."], "it is shown again");
}

#[test]
fn a_stale_request_is_dropped() {
    let built = build(|s| {
        line(s, HELLO, 1, &["Well met."], vec![is_id(f::MERCHANT, 0)]);
    });
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    scene.world.game_time += 100;
    scene.world.self_obj = object(f::R_MERCHANT);
    scene.merchant.call(&mut scene.world, "critter_p_proc");
    let ask = built.global(&barks::ask_global());
    assert_ne!(scene.world.globals[ask], 0, "asked");
    // A dialogue held the shared program back.
    scene.world.game_time += 1000;
    assert!(scene.serve().is_empty());
    assert_eq!(scene.world.globals[ask], 0);
    // Another map: a request made on the last one is forgotten.
    scene.world.globals[ask] = 1;
    scene.shared.call(&mut scene.world, "map_enter_p_proc");
    assert_eq!(scene.world.globals[ask], 0);
}

#[test]
fn a_line_is_not_spent_while_no_map_is_loaded() {
    // Contracts 14.131: the shared program runs once more as he leaves.
    let built = build(|s| {
        line(s, HELLO, 1, &["Well met."], vec![is_id(f::MERCHANT, 0)]);
    });
    let mut scene = Scene::new(&built);
    scene.player_at(NEAR);
    scene.world.game_time += 100;
    scene.world.self_obj = object(f::R_MERCHANT);
    scene.merchant.call(&mut scene.world, "critter_p_proc");
    let ask = built.global(&barks::ask_global());
    let asked = scene.world.globals[ask];
    assert_ne!(asked, 0, "asked");
    scene.world.map_index = -1;
    assert!(scene.serve().is_empty(), "nobody is there to say it");
    assert_eq!(scene.world.globals[ask], asked, "the request waits");
    scene.world.map_index = 1;
    let ids = scene.serve();
    assert_eq!(scene.texts(&ids), ["Well met."]);
}

#[test]
fn a_topic_with_no_event_stays_counted() {
    let built = build(|s| {
        line(s, STEAL, 1, &["Thief!"], vec![is_id(f::MERCHANT, 0)]);
        line(s, STEAL, 2, &["Hands off!"], vec![is_id(f::MERCHANT, 0)]);
        line(s, HELLO, 3, &["Well met."], vec![is_id(f::MERCHANT, 0)]);
    });
    let barks = &built.module.barks;
    assert_eq!(barks.speakers[&key(f::MERCHANT)].lines, 1);
    let notes: Vec<&str> = built
        .module
        .diagnostics
        .iter()
        .filter(|d| d.category == Category::DialogueBark)
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(notes, ["2 bark INFOs not lowered (no event says them)"]);
}

/// A layer without such lines, or with them switched off, has no shared
/// program, no request globals and no procedure of theirs.
#[test]
fn a_layer_without_ambient_lines_gains_nothing() {
    let without = rt_support::build("set s to 0\n");
    let (mut source, slice) = rt_support::source("set s to 0\n");
    topics(&mut source);
    line(&mut source, HELLO, 1, &["Well met."], Vec::new());
    let config = SimConfig {
        hello_barks: false,
        ..SimConfig::default()
    };
    let module = transpile::build_module(&source, &slice, &config).expect("builds");
    let facts = rt_support::facts(&slice);
    let out =
        transpile::lower_layer(&module, &facts, &BaseFiles::default(), &config).expect("lowers");
    for built in [without, Built { module, out }] {
        assert!(built.module.barks.is_empty());
        assert!(!built.has_global(&barks::ask_global()));
        assert!(built.out.plan.programs.iter().all(|p| p.kind != "barks"));
        assert!(built.out.plan.sources.values().all(|s| !s.contains("bk_")));
    }
}
