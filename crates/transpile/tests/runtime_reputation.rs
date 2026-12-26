//! New Vegas reputations (contracts 11.11): fame and infamy globals per
//! reputation, written by `AddReputation`, `RemoveReputation`, their exact
//! forms and `SetReputation`, read by `GetReputation`, `GetReputationPct`
//! and `GetReputationThreshold` with thresholds from the reputation's own
//! scale; and the condition rows of the newly named function indices.
//! Synthetic data, run in the VM.

mod rt_support;

use rt_support::{build, f, key};
use transpile::cond::{self, CondUses, functions};
use transpile::ir::{Call, Cond, Expr, Func, RefExpr, SimId, SimKind};
use transpile::obscript::NameTable;
use transpile::runtime_state::{self as rt, BUMPS};
use transpile::source::SourceCondition;

#[test]
fn reputation_writes_and_reads_run() {
    let built = build(
        "AddReputation RtRep 1 3\n\
         AddReputationExact RtRep 0 12\n\
         RemoveReputation RtRep 0 1\n\
         set RtResult to GetReputation RtRep 1\n\
         set RtResult2 to GetReputationThreshold RtRep 2\n",
    );
    let fame = built.global(&rt::reputation_global(&key(f::REP), true));
    let infamy = built.global(&rt::reputation_global(&key(f::REP), false));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[fame], BUMPS[2], "AddReputation 3 is a bump");
    assert_eq!(world.globals[infamy], 12 - BUMPS[0]);
    assert_eq!(world.globals[built.result(1)], BUMPS[2]);
    // Scale 40: thresholds at 10, 20, 30. Fame 5 is level 0, infamy 11
    // level 1: the bad standing is 1 + 1 + (1 - 0) = 3.
    assert_eq!(world.globals[built.result(2)], 3);
    // Points never go below 0.
    let built = build("RemoveReputationExact RtRep 1 50\n");
    let fame = built.global(&rt::reputation_global(&key(f::REP), true));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[fame], 0);
}

#[test]
fn reputation_thresholds_and_percent_follow_the_scale() {
    let built = build(
        "SetReputation RtRep 1 30\n\
         set RtResult to GetReputationThreshold RtRep 1\n\
         set RtResult2 to GetReputationPct RtRep 1\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    // Fame 30 of 40 reaches all three thresholds and leads: the top step.
    assert_eq!(world.globals[built.result(1)], 6);
    assert_eq!(world.globals[built.result(2)], 75);
    for (f_level, i_level) in [(0, 0), (1, 0), (2, 1), (3, 3), (1, 2)] {
        for kind in 0..3 {
            let t = rt::threshold(kind, f_level, i_level);
            assert!((1..=6).contains(&t));
        }
    }
    let neutral = build(
        "SetReputation RtRep 1 20\n\
         SetReputation RtRep 0 25\n\
         set RtResult to GetReputationThreshold RtRep 0\n\
         set RtResult2 to GetReputationThreshold RtRep 1\n",
    );
    let (mut world, mut merchant) = neutral.run_merchant();
    neutral.tick(&mut world, &mut merchant);
    // Fame and infamy both at level 2: mixed 1 + 2 * 2, good 1 + 2.
    assert_eq!(world.globals[neutral.result(1)], 5);
    assert_eq!(world.globals[neutral.result(2)], 3);
    assert!(
        neutral
            .fallbacks()
            .iter()
            .all(|r| !r.contains("reputation"))
    );
}

#[test]
fn reputation_globals_are_only_for_named_reputations() {
    let none = build("set RtResult to 1\n");
    assert!(!none.has_global(&rt::reputation_global(&key(f::REP), true)));
    let named = build("set RtResult to GetReputation RtRep 0\n");
    let g = &named.module.globals[&rt::reputation_global(&key(f::REP), false)];
    assert_eq!(g.name, "REP_RTREP_INFAMY");
    assert_eq!(named.module.runtime.reputations[&key(f::REP)], 40.0);
}

fn lower(condition: SourceCondition) -> (Cond, CondUses) {
    let mut names = NameTable::new();
    names.add_form("RtRep", key(f::REP), "REPU");
    names.add_form("RtQuest", key(f::QUEST), "QUST");
    let mut uses = CondUses::default();
    let owner = SimId::of(SimKind::Info, &key(0x900));
    let cond = cond::lower(&[condition], &owner, &names, &mut uses);
    (cond, uses)
}

fn call_of(cond: &Cond) -> Option<Call> {
    let mut found = None;
    transpile::ir::visit::exprs_in_cond(cond, &mut |e| {
        if let Expr::Call(call) = e
            && found.is_none()
        {
            found = Some((**call).clone());
        }
    });
    found
}

fn name(call: &Call) -> &str {
    match &call.func {
        Func::Known(id) => id.name(),
        Func::Unsupported { name } => name,
    }
}

#[test]
fn newly_named_condition_indices_lower_by_name() {
    // Runtime rows: a call of the named function with typed parameters.
    let cases: &[(u16, &str, Option<u32>, u32)] = &[
        (575, "GetReputationThreshold", Some(f::REP), 2),
        (573, "GetReputation", Some(f::REP), 1),
        (574, "GetReputationPct", Some(f::REP), 1),
        (420, "GetObjectiveCompleted", Some(f::QUEST), 10),
        (421, "GetObjectiveDisplayed", Some(f::QUEST), 20),
        (546, "GetQuestCompleted", Some(f::QUEST), 0),
        (80, "GetLevel", None, 0),
        (157, "GetOpenState", None, 0),
        (242, "GetUnconscious", None, 0),
        (5, "GetLocked", None, 0),
        (255, "GetOffersServicesNow", None, 0),
        (471, "GetDestructionStage", None, 0),
        (203, "GetDestroyed", None, 0),
        // The player's sitting state (the sitting model).
        (159, "GetSitting", None, 0),
        // Whether a talking activator speaks with this person's voice.
        (430, "IsActorTalkingThroughActivator", None, 0),
    ];
    for &(index, expected, form, param2) in cases {
        let mut c = SourceCondition::literal(index, "==", 1.0).with_params(0, param2);
        if let Some(form) = form {
            c = c.with_form(key(form));
        }
        let (cond, uses) = lower(c);
        assert!(uses.diags.is_empty(), "{index}: {:?}", uses.diags);
        let call = call_of(&cond).unwrap_or_else(|| panic!("{index}: no call in {cond:?}"));
        assert_eq!(name(&call), expected, "{index}");
        assert_eq!(call.on, Some(RefExpr::SelfRef));
        if let Some(form) = form {
            assert_eq!(call.args[0], Expr::Form(key(form)), "{index}");
        }
        if index == 575 || index == 420 || index == 421 {
            assert_eq!(call.args[1], Expr::Int(param2 as i32), "{index}");
        }
    }
    // Named rows with a documented fixed value: a reported fallback by
    // name, never "no table entry".
    for index in [612u16, 365, 610, 288, 438, 144] {
        let row = functions::by_index(index).expect("a row");
        assert!(!row.name.starts_with('('), "{index}");
        let (cond, uses) = lower(SourceCondition::literal(index, "==", 1.0));
        assert!(
            uses.diags
                .iter()
                .all(|d| d.category != transpile::diag::Category::ConditionUnknownFunction),
            "{index}"
        );
        assert!(
            matches!(cond, Cond::Not(_) | Cond::Fallback { .. }),
            "{index}: {cond:?}"
        );
    }
    // Left unknown: no row, so a reported unknown function.
    for index in [117u16, 416] {
        assert!(
            functions::by_index(index).is_none_or(|r| r.name.starts_with('(')),
            "{index}"
        );
    }
}

#[test]
fn objective_and_quest_completion_reads_run() {
    let built = build(
        "SetObjectiveDisplayed RtQuest 10 1\n\
         SetObjectiveDisplayed RtQuest 20 1\n\
         CompleteAllObjectives RtQuest\n\
         set RtResult to GetObjectiveCompleted RtQuest 20\n\
         CompleteQuest RtQuest\n\
         set RtResult2 to GetQuestCompleted RtQuest\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    let flags = built.global(&SimId::quest_state(
        &key(f::QUEST),
        transpile::ir::quest_sub::FLAGS,
    ));
    world.globals[flags] = 1;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1);
    assert_eq!(world.globals[built.result(2)], 1);
    assert_eq!(world.globals[flags] & 3, 2, "completed, not running");
    let objective = built.global(&SimId::objective(&key(f::QUEST), 10));
    assert_eq!(world.globals[objective], 2);
}

#[test]
fn showing_an_objective_starts_its_quest() {
    let built = build(
        "SetObjectiveDisplayed RtQuest 10 1\n\
         set RtResult to GetQuestRunning RtQuest\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    let flags = built.global(&SimId::quest_state(
        &key(f::QUEST),
        transpile::ir::quest_sub::FLAGS,
    ));
    world.globals[flags] = 0;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[flags] & 1, 1, "running");
    assert_eq!(
        world.globals[built.result(1)],
        1,
        "GetQuestRunning reads it"
    );
}

#[test]
fn karma_writes_are_kept_in_the_shadow_and_read_back() {
    // The player sheet's karma reads 0 in the test host, so a karma read is
    // the shadow alone: RewardKarma and ModActorValue add to it, and
    // SetActorValue stores the wanted value minus the sheet's.
    let built = build(
        "RewardKarma 10\n\
         player.ModActorValue Karma 5\n\
         set RtResult to player.GetActorValue Karma\n\
         player.SetActorValue Karma 40\n\
         set RtResult2 to player.GetActorValue Karma\n",
    );
    let karma = built.global(&SimId::karma());
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 15);
    assert_eq!(world.globals[built.result(2)], 40);
    assert_eq!(world.globals[karma], 40);
}
