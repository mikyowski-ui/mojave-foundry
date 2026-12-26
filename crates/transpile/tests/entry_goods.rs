//! What a map's entry gives waits on a return visit (contracts 14.212):
//! while a saved map loads the engine makes no object.

mod rt_support;

use rt_support::{Built, Instance, World, build, f, object};

/// The merchant's `OnLoad` gives the player's goods and counts its runs.
fn on_load(statement: &str) -> Built {
    build(&format!(
        "set s to 0\nend\nbegin OnLoad\n{statement}\nset RtResult to RtResult + 1"
    ))
}

struct Visit {
    built: Built,
    world: World,
    merchant: Instance,
}

impl Visit {
    fn new(statement: &str) -> Self {
        let built = on_load(statement);
        let (world, merchant) = built.run_merchant();
        Self {
            built,
            world,
            merchant,
        }
    }

    /// Runs a procedure; how often the block has run, and what is carried.
    fn run(&mut self, procedure: &str) -> (i32, usize) {
        if self.merchant.has(procedure) {
            self.world.self_obj = object(f::R_MERCHANT);
            self.merchant.call(&mut self.world, procedure);
        }
        let times = self.world.globals[self.built.result(1)];
        let carried = self.world.carried(object(f::R_MERCHANT)).len();
        (times, carried)
    }
}

/// The first visit gives at the entry. A return gives nothing there, nor at
/// the load's own update, but at the update the entry asked for, once.
#[test]
fn a_return_visit_gives_at_the_update_after_the_load() {
    let mut visit = Visit::new("AddItem RtRifle 1");
    assert_eq!(visit.run("map_enter_p_proc").0, 1, "the first visit");
    let (_, had) = visit.run("map_update_p_proc");
    assert_eq!(visit.run("map_update_p_proc"), (1, had), "not again");
    for returns in 1..3 {
        let asked = visit.world.calls_of("mod_request_map_update").len();
        assert_eq!(visit.run("map_enter_p_proc").0, returns, "the entry");
        assert_eq!(
            visit.world.calls_of("mod_request_map_update").len(),
            asked + 1,
            "it asks for an update"
        );
        assert_eq!(visit.run("map_update_p_proc").0, returns, "the load's");
        assert_eq!(visit.run("map_update_p_proc").0, returns + 1, "its own");
        assert_eq!(visit.run("map_update_p_proc").0, returns + 1, "once");
    }
}

/// A thing put on may have to be made first.
#[test]
fn a_thing_put_on_waits_as_one_given_does() {
    let mut visit = Visit::new("EquipItem RtRifle 1");
    assert_eq!(visit.run("map_enter_p_proc").0, 1);
    assert_eq!(visit.run("map_enter_p_proc").0, 1);
    visit.run("map_update_p_proc");
    assert_eq!(visit.run("map_update_p_proc").0, 2);
}

/// A block that makes nothing runs at every entry, as before, and its
/// program has no update for it.
#[test]
fn a_block_that_makes_nothing_does_not_wait() {
    let mut visit = Visit::new("set s to 1");
    for times in 1..4 {
        assert_eq!(visit.run("map_enter_p_proc").0, times);
    }
    assert!(!visit.merchant.has("map_update_p_proc"));
}
