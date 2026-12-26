//! Rounds from town to town by the clock (contracts 14.182).
//!
//! The source's caravan merchants walk a ring of posts, one on each of
//! several maps, and wait a while at each. Nobody walks between maps here,
//! and such a patrol has no script at its points that could be run in his
//! place (contracts 14.69), so the merchant stood at one town for good.
//!
//! Where he is, is a matter of the game's clock alone: each post has its
//! share of the round, its wait and the way to the next one. His presence
//! move ([`crate::package_bus::presence_global`]) is set by it when the
//! player enters a map (`codegen::patrol_rounds`), so he never comes or goes
//! before the player's eyes, and whoever follows him goes with him.

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::ir::{Cond, FormKey, HexAt, Package, PlacedObject, Round, RoundWalker, Schedule};

/// The least wait at each post, in seconds: a guard's pause between two
/// points of his beat is no stay in a town.
pub const LEAST_STOP: f64 = 60.0;

/// Game ticks of a second on the game's clock.
const TICKS: f64 = 10.0;

/// The time scale and the walking speed of a source that does not say.
const TIME_SCALE: f64 = 30.0;
const SPEED: f64 = 77.0;

/// The most kinds of goods that one stock is kept of.
const MOST_GOODS: usize = 200;

/// The longest round: a month. The clock's remainder stays a number.
const LONGEST: f64 = 30.0 * 864_000.0;

/// Whether a closed chain of points, each with its map and its wait in
/// seconds, is such a round: one post on each map, a stay at every one.
pub fn is_round<M: Ord>(posts: &[(M, f64)]) -> bool {
    let maps: BTreeSet<&M> = posts.iter().map(|(m, _)| m).collect();
    posts.len() >= 2
        && maps.len() == posts.len()
        && posts.iter().all(|(_, wait)| *wait >= LEAST_STOP)
}

/// The round of a patrol package's `chain`, for those of `objects` (the
/// placements of its actor) who have an object at every post. `closed`: the
/// chain leads back to its first point.
pub fn plan(
    pass: &Pass<'_>,
    package: &Package,
    chain: &[FormKey],
    closed: bool,
    objects: &[PlacedObject],
) -> Option<Round> {
    let free = match &package.condition {
        Cond::True => true,
        Cond::All(items) => items.is_empty(),
        _ => false,
    };
    let always = free
        && package.schedule.hour < 0
        && package.schedule.day_of_week == Schedule::ANY.day_of_week
        && package.schedule.month == Schedule::ANY.month
        && package.schedule.date == Schedule::ANY.date;
    let scripted = |r: &FormKey| package.points.get(r).is_some_and(|p| p.script.is_some());
    if !closed || !always || package.patrol_once || chain.iter().any(scripted) {
        return None;
    }
    let mut own: BTreeMap<&FormKey, Vec<&PlacedObject>> = BTreeMap::new();
    for object in objects {
        if let Some(reference) = &object.reference {
            own.entry(reference).or_default().push(object);
        }
    }
    let mut walkers = Vec::new();
    let until = shares(pass, chain)?;
    for (reference, theirs) in own {
        let post = |r: &FormKey| -> Option<(&PlacedObject, f64)> {
            let point = pass.placed.get(r)?;
            let here = theirs
                .iter()
                .find(|o| point.iter().any(|p| p.map == o.map))?;
            Some((here, pass.source.patrol_points.get(r)?.idle_time))
        };
        let Some(posts) = chain.iter().map(post).collect::<Option<Vec<_>>>() else {
            continue;
        };
        let stops: Vec<(&str, f64)> = posts.iter().map(|(o, w)| (o.map.as_str(), *w)).collect();
        if !is_round(&stops) {
            continue;
        }
        // At the beginning of time each is where the source put them.
        let first = posts.iter().position(|(o, _)| !o.presence);
        let from = first.and_then(|n| n.checked_sub(1)).map_or(0, |n| until[n]);
        let goods: BTreeSet<u32> = theirs.iter().flat_map(|o| o.goods.clone()).collect();
        walkers.push(RoundWalker {
            reference: reference.clone(),
            goods: goods.into_iter().take(MOST_GOODS).collect(),
            from,
            posts: posts
                .iter()
                .map(|(o, _)| {
                    let at = HexAt {
                        elevation: o.elevation,
                        hex: o.hex,
                    };
                    (o.map.clone(), at)
                })
                .collect(),
        });
    }
    (!walkers.is_empty()).then_some(Round { until, walkers })
}

/// When the share of each post is over, in game ticks from the beginning of
/// the round: its wait, and the straight way to the next post.
fn shares(pass: &Pass<'_>, chain: &[FormKey]) -> Option<Vec<u32>> {
    let scale = pass
        .source
        .globals
        .values()
        .find(|g| {
            g.editor_id
                .as_ref()
                .is_some_and(|e| e.eq_ignore_ascii_case("TimeScale"))
        })
        .map(|g| f64::from(g.value))
        .filter(|v| *v >= 1.0)
        .unwrap_or(TIME_SCALE);
    let speed = pass.source.settings.get("fMoveBaseSpeed").copied();
    let speed = speed.filter(|v| *v >= 1.0).unwrap_or(SPEED);
    let point = |r: &FormKey| pass.source.patrol_points.get(r);
    let mut over = 0.0;
    let mut out = Vec::new();
    for (i, reference) in chain.iter().enumerate() {
        let here = point(reference)?;
        let next = point(&chain[(i + 1) % chain.len()])?;
        // Between two worlds nobody can say how far it is: the wait alone.
        let way = match (&here.position, &next.position) {
            (Some(a), Some(b)) if a.world == b.world => {
                (a.at[0] - b.at[0]).hypot(a.at[1] - b.at[1])
            }
            _ => 0.0,
        };
        over += (here.idle_time + way / speed) * scale * TICKS;
        out.push(over);
    }
    (over.is_finite() && over <= LONGEST).then(|| out.iter().map(|t| t.round() as u32).collect())
}

/// The placed references that go such a round, and how many kinds of goods
/// each trades with.
pub fn walkers(pass: &Pass<'_>) -> BTreeMap<FormKey, usize> {
    pass.module
        .runs
        .values()
        .flat_map(|run| &run.slots)
        .filter_map(|slot| slot.round.as_ref())
        .flat_map(|round| {
            let walkers = round.walkers.iter();
            walkers.map(|w| (w.reference.clone(), w.goods.len()))
        })
        .collect()
}
