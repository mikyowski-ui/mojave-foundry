//! Raised ground between two pieces of a map (contracts 14.146).

mod common;

use common::*;
use map_builder::{Built, PassageReport, build_map};

/// A terrace over the town's ground: the terrain falls away under a flat
/// navmesh and comes back, so that a strip in the middle stands more than
/// 160 units over it.
struct Terrace {
    /// Where the strip that is left out begins and ends, source units.
    strip: [f32; 2],
    /// How far the strip's triangles hang from the ground's beside them.
    apart: f32,
    /// How far the strip rises to its middle, its two edges on the ground's
    /// level.
    hump: f32,
    /// How far the ground beyond reaches, in a band of [`BAND`], if not to
    /// the end.
    beyond: Option<f32>,
}

/// The width of the middle band: three hexes.
const BAND: f32 = 210.0;

const PLAIN: Terrace = Terrace {
    strip: [2048.0, 2176.0],
    apart: 0.0,
    hump: 0.0,
    beyond: None,
};

fn scene(terrace: &Terrace) -> Scene {
    let mut scene = town();
    let [low, high] = terrace.strip;
    let level = 100.0;
    // 230 units down at the strip, at a slope of 0.6.
    scene.sampler = sampler(&scene.window, move |x, _| {
        let into = (x - (low - 384.0)).min(high + 384.0 - x);
        level - 0.6 * into.clamp(0.0, 384.0)
    });
    let ground = scene
        .cells
        .iter_mut()
        .flat_map(|c| &mut c.navmeshes)
        .find(|n| n.form.to_string().ends_with("002000"))
        .expect("the town's navmesh");
    let of = |i: usize, f: fn(f32, f32) -> f32| {
        let all = ground.vertices.iter().map(|v| v[i]);
        all.reduce(f).expect("corners")
    };
    let (x0, x1) = (of(0, f32::min), of(0, f32::max));
    let (y0, y1) = (of(1, f32::min), of(1, f32::max));
    let (from, to) = (low + terrace.apart, high - terrace.apart);
    // Three bands from north to south, so that the edges meet: the ground
    // beyond may be there in the middle one only.
    let middle = ((y0 + y1) / 2.0).round();
    let bands = [
        (y0, middle, false),
        (middle, middle + BAND, true),
        (middle + BAND, y1, false),
    ];
    let mut triangles = Vec::new();
    for (south, north, whole) in bands {
        triangles.extend(rectangle(x0, south, low, north));
        let top = (from + to) / 2.0;
        triangles.extend(rectangle(from, south, top, north));
        triangles.extend(rectangle(top, south, to, north));
        match terrace.beyond {
            Some(wide) if whole => {
                triangles.extend(rectangle(high, south, high + wide, north));
            }
            Some(_) => {}
            None => triangles.extend(rectangle(high, south, x1, north)),
        }
    }
    *ground = navmesh(0x2000, &triangles, level);
    for v in &mut ground.vertices {
        if v[0] == (from + to) / 2.0 {
            v[2] += terrace.hump;
        }
    }
    scene
}

fn raised(built: &Built) -> Vec<&PassageReport> {
    let all = built.report.passages.iter();
    all.filter(|p| p.is_raised()).collect()
}

#[test]
fn a_strip_of_a_terrace_joins_its_two_sides() {
    let built = build_map(&scene(&PLAIN).input()).unwrap();
    let found = raised(&built);
    // One way: after it the two sides are one piece.
    assert_eq!(found.len(), 1, "{:?}", built.report.passages);
    let way = found[0];
    assert!((1..=2).contains(&way.opened.len()), "{way:?}");
    assert!(way.island_size >= 30, "{way:?}");
    for hex in way.opened.iter().chain([&way.from, &way.to]) {
        assert!(built.walkable[*hex as usize], "{way:?}");
    }
    let again = build_map(&scene(&PLAIN).input()).unwrap();
    assert_eq!(again.report.passages, built.report.passages);
}

#[test]
fn what_the_source_does_not_join_on_one_level_stays_shut() {
    let shut = |terrace: Terrace| {
        let built = build_map(&scene(&terrace).input()).unwrap();
        assert!(raised(&built).is_empty(), "{:?}", built.report.passages);
    };
    // The strip hangs on neither side.
    shut(Terrace {
        apart: 4.0,
        ..PLAIN
    });
    // It hangs on both, and leads over a roof.
    shut(Terrace {
        hump: 60.0,
        ..PLAIN
    });
    // More than two hexes wide.
    shut(Terrace {
        strip: [2048.0, 2432.0],
        ..PLAIN
    });
}

#[test]
fn a_scrap_of_ground_is_not_worth_a_way() {
    let ways = |beyond: f32| {
        let terrace = Terrace {
            beyond: Some(beyond),
            ..PLAIN
        };
        let built = build_map(&scene(&terrace).input()).unwrap();
        raised(&built).len()
    };
    assert_eq!(ways(210.0), 0);
    // The same ground, longer.
    assert_eq!(ways(1400.0), 1);
}

#[test]
fn a_scrap_somebody_stands_on_is() {
    let small = Terrace {
        beyond: Some(210.0),
        ..PLAIN
    };
    let mut scene = scene(&small);
    let ground = &scene.cells.iter().flat_map(|c| &c.navmeshes);
    let far = ground
        .clone()
        .flat_map(|n| n.vertices.iter())
        .filter(|v| v[0] == small.strip[1] + 210.0);
    let (count, sum) = far.fold((0.0, 0.0), |(n, y), v| (n + 1.0, y + v[1]));
    let there = [small.strip[1] + 105.0, sum / count];
    scene.critter_art = vec![sprite_set("one", 1)];
    scene.critters = vec![critter(0, "synthetic.esm:00c001", "Ann", there, 0.0)];
    scene.base = common::scenes::full_base();
    let built = build_map(&scene.input()).unwrap();
    let found = raised(&built);
    assert_eq!(found.len(), 1, "{:?}", built.report.passages);
    assert!(found[0].island_size < 30, "{found:?}");
    assert!(
        found[0].holds.iter().any(|h| h.contains("00c001")),
        "{found:?}"
    );
}
