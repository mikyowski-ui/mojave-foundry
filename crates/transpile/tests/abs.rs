//! `abs` (contracts 14.151). Synthetic data, run in the VM.

mod rt_support;

use rt_support::build_with;

#[test]
fn abs_is_the_value_without_its_sign() {
    // The forms the games write: `abs variable`, the variable either sign.
    let script = "set RtResult to 0 - 5\n\
         set RtResult to abs RtResult\n\
         set RtResult2 to abs RtResult\n\
         if RtResult2 == 5\n set RtResult2 to 3\n endif\n";
    let built = build_with(script, |_, _| {});
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 5);
    assert_eq!(world.globals[built.result(2)], 3);
}
