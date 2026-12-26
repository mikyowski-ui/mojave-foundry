//! Slopes the source's navmesh leads over (contracts 14.125).

mod common;

use common::*;
use map_builder::{Built, PassageReport, build_map};

/// The town with a bank through the middle of its ground: `rise` units up
/// over 128. The navmesh follows it, and `apart` is a gap between the
/// bank's triangles and the ground's beside it.
fn banked(rise: f32, apart: f32) -> Scene {
    let mut scene = town();
    let (low, high) = (2048.0, 2176.0);
    let height = move |x: f32| 100.0 + ((x - low) / (high - low)).clamp(0.0, 1.0) * rise;
    scene.sampler = sampler(&scene.window, |x, _| height(x));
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
    let mut triangles = rectangle(x0, y0, low, y1).to_vec();
    triangles.extend(rectangle(low + apart, y0, high - apart, y1));
    triangles.extend(rectangle(high, y0, x1, y1));
    *ground = navmesh(0x2000, &triangles, 0.0);
    for v in &mut ground.vertices {
        v[2] = height(v[0]);
    }
    scene
}

fn slopes(built: &Built) -> Vec<&PassageReport> {
    let all = built.report.passages.iter();
    all.filter(|p| p.island_size == 0).collect()
}

#[test]
fn a_bank_the_navmesh_leads_over_is_walked() {
    let built = build_map(&banked(110.0, 0.0).input()).unwrap();
    let found = slopes(&built);
    assert!(!found.is_empty(), "{:?}", built.report.passages);
    for slope in &found {
        assert!((1..=3).contains(&slope.opened.len()), "{slope:?}");
        for hex in slope.opened.iter().chain([&slope.from, &slope.to]) {
            assert!(built.walkable[*hex as usize], "{slope:?}");
        }
    }
    // One way joins the two sides; more only where the next is far.
    assert!(found.len() <= 4, "{found:?}");
    // The same map twice.
    let again = build_map(&banked(110.0, 0.0).input()).unwrap();
    assert_eq!(again.report.passages, built.report.passages);
}

#[test]
fn a_bank_the_source_does_not_walk_stays_shut() {
    // The bank's navmesh hangs on neither side.
    let built = build_map(&banked(110.0, 4.0).input()).unwrap();
    assert!(slopes(&built).is_empty(), "{:?}", built.report.passages);
    // Too steep for anybody.
    let built = build_map(&banked(158.0, 0.0).input()).unwrap();
    assert!(slopes(&built).is_empty(), "{:?}", built.report.passages);
    // A bank below the limit was ground already.
    let built = build_map(&banked(60.0, 0.0).input()).unwrap();
    assert!(slopes(&built).is_empty(), "{:?}", built.report.passages);
}
