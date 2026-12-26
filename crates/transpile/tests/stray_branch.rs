//! An `elseif` or `else` with no open `if` (contracts 14.161): an `endif`
//! written one too often must not turn a branch into code that always runs.
//! Run in the engine's VM with the runtime test host. Everything is invented.

mod rt_support;

use rt_support::{f, key};
use transpile::ir::{SimId, SimKind};

/// Runs `script` once with `RtResult2` at `given`; returns `RtResult`.
fn run(script: &str, given: i32) -> i32 {
    let built = rt_support::build(script);
    let result = built.global(&SimId::of(SimKind::Global, &key(f::RESULT)));
    let result2 = built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)));
    let (mut world, mut merchant) = built.run_merchant();
    world.globals[result2] = given;
    built.tick(&mut world, &mut merchant);
    world.globals[result]
}

/// Only blank lines and comments after the `endif`: the branch is the
/// block's own, asked only when the branches before it did not hold.
#[test]
fn a_branch_after_an_endif_too_many_continues_the_block() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
set RtResult to 10\n\
endif\n\
\n\
; a comment\n\
elseif RtResult2 == 2\n\
set RtResult to 20\n\
else\n\
set RtResult to 30\n\
endif\n\
end\n";
    assert_eq!(run(script, 1), 10);
    assert_eq!(run(script, 2), 20);
    assert_eq!(run(script, 3), 30);
}

/// No block to continue (straight after `begin`): a new `if`.
#[test]
fn a_stray_elseif_with_no_block_before_it_is_a_new_if() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
elseif RtResult2 == 2\n\
set RtResult to 20\n\
elseif RtResult2 == 3\n\
set RtResult to 30\n\
endif\n\
end\n";
    assert_eq!(run(script, 1), 0);
    assert_eq!(run(script, 2), 20);
    assert_eq!(run(script, 3), 30);
}

/// A door's shape: one activation for the player and for the other one,
/// though an `endif` too many stands before the other's branch. A final
/// `else` that became a block of its own would activate a second time.
#[test]
fn the_closing_else_of_a_reopened_block_does_not_activate_twice() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
if RtResult == 0\n\
set RtResult to RtResult + 1\n\
endif\n\
endif\n\
elseif RtResult2 == 2\n\
set RtResult to RtResult + 1\n\
else\n\
set RtResult to RtResult + 1\n\
endif\n\
endif\n\
end\n";
    assert_eq!(run(script, 1), 1, "the player");
    assert_eq!(run(script, 2), 1, "the other");
    assert_eq!(run(script, 3), 1, "anybody else");
}

/// One level down: the `endif` too many stands inside an outer `else`, which
/// can take no further branch, so it was the inner block's.
#[test]
fn the_same_inside_an_outer_else() {
    let script = "scn RtMerchantScript\n\
begin GameMode\n\
if RtResult2 == 1\n\
set RtResult to 10\n\
else\n\
if RtResult2 == 2\n\
set RtResult to 20\n\
endif\n\
elseif RtResult2 == 3\n\
set RtResult to 30\n\
endif\n\
endif\n\
end\n";
    assert_eq!(run(script, 1), 10);
    assert_eq!(run(script, 2), 20);
    assert_eq!(run(script, 3), 30);
    assert_eq!(run(script, 4), 0);
}
