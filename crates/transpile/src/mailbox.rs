//! What an activation mailbox holds (`ACTIVATION_AV`): who or what asks.
//!
//! Every value has its range here, by name, and nowhere else; the ranges do
//! not meet (the test below). 0 is an empty mailbox. A value below 0 is one
//! of these with the sign turned: the default action alone.

/// Activated by the player (or no actor named). Negative for a door that
/// takes its default action alone (`Gen::defaults_alone`) when `X.Activate
/// player` without the flag asked for it: the source runs none of X's
/// `OnActivate` blocks then (a vault's gear door, whose script refuses the
/// player, opens for the control pod's `doorRef.activate player`). For any
/// other actor, or none, its scripts count on the blocks.
pub const BY_PLAYER: i32 = 1;

/// Activated by another actor.
pub const BY_OTHER: i32 = 2;

/// Activated by the child's first activation parent; its `n`th parent's is
/// `n` more ([`by_parent`]).
pub const FIRST_PARENT: i32 = 3;

/// The player walked up to a teleport door with a script of its own
/// (contracts 14.124). As his hand: a destroyed door stays dead, the key
/// opens a lock, and a door still locked after its blocks holds him.
pub const BY_STEP: i32 = 10_000;

/// A load door with a script, activated without an actor
/// (`Module::asked_by_nobody`): the door itself is the action reference, and
/// its `Activate` takes the player through.
pub const BY_ITSELF: i32 = 10_001;

/// A script asks a talking activator to talk with the player
/// (`crate::voices`); more by the number (1 and up) of the topic it opens
/// on, when that is not the greeting ([`by_talk`]).
pub const BY_TALK: i32 = 20_000;

/// From here on: activated by the reference with the number this much less,
/// the one a `ref` variable holds for it (contracts 14.142), where the
/// script asks who it was (`Module::activators`; [`by_named`]).
pub const BY_NAMED: i32 = 100_000;

/// One range of values: its name, its first value and its last.
pub type Range = (&'static str, i32, i32);

/// Every range of the mailbox, in order. A new kind of value goes in here.
pub const RANGES: [Range; 7] = [
    ("the player", BY_PLAYER, BY_PLAYER),
    ("somebody else", BY_OTHER, BY_OTHER),
    ("an activation parent", FIRST_PARENT, BY_STEP - 1),
    ("a step to the door", BY_STEP, BY_STEP),
    ("the door itself", BY_ITSELF, BY_ITSELF),
    ("a talk", BY_TALK, BY_NAMED - 1),
    ("somebody by number", BY_NAMED, i32::MAX),
];

/// `first + n`, which must stay in the range that begins with `first`.
fn within(first: i32, n: i32) -> i32 {
    let value = first.checked_add(n);
    let (name, _, last) = RANGES
        .iter()
        .find(|r| r.1 == first)
        .expect("a range begins there");
    match value {
        Some(v) if (first..=*last).contains(&v) => v,
        _ => panic!("mailbox: number {n} does not fit the range of {name}"),
    }
}

/// The value of an activation by the child's `n`th parent, from 0.
pub fn by_parent(n: i32) -> i32 {
    within(FIRST_PARENT, n)
}

/// The value of a request to talk on topic `n`, 0 the greeting.
pub fn by_talk(n: i32) -> i32 {
    within(BY_TALK, n)
}

/// The value of an activation by the reference with the number `k`.
pub fn by_named(k: i32) -> i32 {
    within(BY_NAMED, k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ranges_do_not_meet() {
        for (name, first, last) in RANGES {
            assert!(0 < first && first <= last, "{name}");
        }
        for pair in RANGES.windows(2) {
            let [(a, _, last), (b, first, _)] = pair else {
                unreachable!()
            };
            assert!(last < first, "{a} and {b}");
        }
    }

    #[test]
    fn a_number_stays_in_its_range() {
        assert_eq!(by_parent(0), FIRST_PARENT);
        assert_eq!(by_talk(7), BY_TALK + 7);
        assert_eq!(by_named(4_304), BY_NAMED + 4_304);
        for (make, n) in [
            (by_parent as fn(i32) -> i32, BY_STEP - FIRST_PARENT),
            (by_talk, BY_NAMED - BY_TALK),
            (by_talk, -1),
            (by_named, i32::MAX),
        ] {
            assert!(std::panic::catch_unwind(|| make(n)).is_err(), "{n}");
        }
    }
}
