//! Synthetic planes and the synthetic `quantize` palette only.

use super::*;
use quantize::fixture::synthetic_palette;
use vault_formats::HexGrid;
use vault_formats::backdrop::{BackdropChunk, BackdropIndex, Planes as PlaneBits, chunk_path};

fn layer() -> ModLayer {
    ModLayer::new("backdrop-test", "Backdrop test", "0.1.0").unwrap()
}

fn palette() -> Palette {
    Palette::parse(&synthetic_palette()).unwrap()
}

/// A filled rectangle of `colour` with `depth` and `fade` everywhere.
fn rect(origin: [i32; 2], width: u32, height: u32, colour: u8, depth: u16, fade: u8) -> Planes {
    let pixels = (width * height) as usize;
    Planes {
        origin,
        width,
        height,
        colour: vec![colour; pixels],
        depth: vec![depth; pixels],
        fade: vec![fade; pixels],
    }
}

fn ground(origin: [i32; 2], width: u32, height: u32, colour: u8) -> Planes {
    Planes {
        depth: Vec::new(),
        fade: Vec::new(),
        ..rect(origin, width, height, colour, 0, 0)
    }
}

/// The composed pixel at map screen point `p`: (colour, depth, fade).
fn at(planes: &Planes, p: [i32; 2]) -> (u8, u16, u8) {
    let x = (p[0] - planes.origin[0]) as usize;
    let y = (p[1] - planes.origin[1]) as usize;
    let i = y * planes.width as usize + x;
    (
        planes.colour[i],
        planes.depth.get(i).copied().unwrap_or(0),
        planes.fade.get(i).copied().unwrap_or(0),
    )
}

#[test]
fn ground_statics_and_lower_context_compose_in_order() {
    let table = lower_table(&palette(), 0.55, 0.25).unwrap();
    let g = ground([100, 100], 40, 20, 40);
    let s = rect([120, 90], 30, 15, 50, 20101, 1);
    let mut lower = ground([80, 95], 100, 40, 60);
    lower.colour[0] = 0;
    let input = ElevationInput {
        elevation: 1,
        ground: Some(&g),
        statics: Some(&s),
        lower: Some(&lower),
        under_floor: None,
    };
    let done = compose(&input, Some(&table), &Options::default())
        .unwrap()
        .unwrap();
    let p = &done.planes;
    // Cropped to every painted pixel: ground, statics and the lower box.
    assert_eq!(p.origin, [80, 90]);
    assert_eq!((p.width, p.height), (100, 45));
    // Ground alone, statics over the ground, statics alone, context from
    // below, and nothing (the lower image's one unpainted pixel, and above
    // it).
    assert_eq!(at(p, [101, 106]), (40, 0, 0));
    assert_eq!(at(p, [125, 102]), (50, 20101, 1));
    assert_eq!(at(p, [145, 102]), (50, 20101, 1));
    assert_eq!(at(p, [125, 91]), (50, 20101, 1));
    assert_eq!(at(p, [90, 110]), (table[60], 0, 0));
    assert_eq!(at(p, [80, 95]), (0, 0, 0));
    assert_eq!(at(p, [80, 90]), (0, 0, 0));
    assert_ne!(table[60], 60);
    // Ground 800, statics 450, 100 of them over the ground.
    assert_eq!(done.own_pixels, 800 + 450 - 100);
    // The lower image's 3,999 painted pixels less the 1,000 painted here.
    assert_eq!(done.context_pixels, 3999 - 1000);
    assert_eq!((done.depth_pixels, done.fade_pixels), (450, 450));

    // Fade off: no fade anywhere.
    let options = Options {
        fade: false,
        ..Options::default()
    };
    let plain = compose(&input, Some(&table), &options).unwrap().unwrap();
    assert!(plain.planes.fade.is_empty());
    assert_eq!(plain.fade_pixels, 0);
}

#[test]
fn nothing_painted_is_no_backdrop_even_with_context() {
    let lower = ground([0, 0], 10, 10, 9);
    let empty = ground([0, 0], 10, 10, 0);
    let table = lower_table(&palette(), 0.55, 0.25).unwrap();
    let input = ElevationInput {
        elevation: 1,
        ground: Some(&empty),
        statics: None,
        lower: Some(&lower),
        under_floor: None,
    };
    assert_eq!(
        compose(&input, Some(&table), &Options::default()).unwrap(),
        None
    );
    let mut layer = layer();
    assert!(
        compose_and_write(
            &mut layer,
            "none",
            &synthetic_palette(),
            &[input],
            &Options::default()
        )
        .is_err()
    );
    assert!(layer.files().is_empty());
}

#[test]
fn the_dim_table_keeps_reserved_entries_and_never_targets_them() {
    let palette = palette();
    let table = lower_table(&palette, 0.55, 0.25).unwrap();
    assert_eq!(table[0], 0);
    for (index, &target) in table.iter().enumerate().skip(1) {
        if index >= 229 {
            assert_eq!(usize::from(target), index);
        } else {
            assert!((1..=228).contains(&target), "{index} -> {target}");
            assert!(palette.is_mapped(target));
        }
    }
    // No dimming and no desaturation: every mapped static entry is itself.
    let same = lower_table(&palette, 1.0, 0.0).unwrap();
    for index in 1..=224u8 {
        assert_eq!(same[usize::from(index)], index);
    }
    // Dimming never brightens a grey.
    for index in quantize::fixture::GREYS {
        let lightness = |i: u8| {
            let [r, g, b, _] = palette.rgba8()[usize::from(i)];
            quantize::oklab_from_rgb8([r, g, b])[0]
        };
        assert!(lightness(table[usize::from(index)]) <= lightness(index));
    }
    assert!(lower_table(&palette, 0.0, 1.0).is_ok());
    let options = Options {
        lower_dim: 1.5,
        ..Options::default()
    };
    let g = ground([0, 0], 2, 2, 3);
    let input = ElevationInput {
        elevation: 0,
        ground: Some(&g),
        statics: None,
        lower: None,
        under_floor: None,
    };
    assert!(compose(&input, None, &options).is_err());
    let options = Options {
        lower_desaturate: f32::NAN,
        ..Options::default()
    };
    assert!(compose(&input, None, &options).is_err());
}

/// Reassemble a written elevation from its chunk files.
fn read_back(layer: &ModLayer, stem: &str, elevation: u8) -> (BackdropIndex, Planes) {
    let index = BackdropIndex::parse(&layer.files()[&format!("maps/{stem}.bkd")]).unwrap();
    let record = index.elevation(elevation).unwrap().clone();
    let [w, h] = record.size;
    let origin = emit::backdrop::image_origin(record.origin_hex, record.origin_px).unwrap();
    let mut planes = Planes::blank([origin[0] as i32, origin[1] as i32], w, h);
    for row in 0..record.chunks[1] {
        for column in 0..record.chunks[0] {
            let Some(bytes) = layer.files().get(&chunk_path(stem, elevation, column, row)) else {
                assert!(!record.is_present(column, row));
                continue;
            };
            let chunk = BackdropChunk::parse(bytes, &index, elevation).unwrap();
            let [cw, ch] = chunk.size.map(usize::from);
            for y in 0..ch {
                for x in 0..cw {
                    let i =
                        (chunk.origin[1] as usize + y) * w as usize + chunk.origin[0] as usize + x;
                    planes.colour[i] = chunk.colour[y * cw + x];
                    planes.depth[i] = chunk.depth.as_ref().map_or(0, |d| d[y * cw + x]);
                    planes.fade[i] = u8::from(chunk.fade_at(x as u16, y as u16));
                }
            }
        }
    }
    (index, planes)
}

/// The composed planes with empty depth and fade written out in full.
fn full(planes: &Planes) -> Planes {
    let pixels = planes.colour.len();
    let mut out = planes.clone();
    out.depth.resize(pixels, 0);
    out.fade.resize(pixels, 0);
    out
}

#[test]
fn written_elevations_read_back_as_composed() {
    let palette_file = synthetic_palette();
    let table = lower_table(&palette(), 0.55, 0.25).unwrap();
    let g0 = ground([-40, 300], 700, 300, 70);
    let mut s0 = rect([100, 350], 200, 120, 90, 0, 0);
    for (i, depth) in s0.depth.iter_mut().enumerate() {
        *depth = if i % 200 < 100 {
            0
        } else {
            15000 + (i / 200) as u16
        };
    }
    for (i, fade) in s0.fade.iter_mut().enumerate() {
        *fade = u8::from(i % 7 == 0);
    }
    let base = ElevationInput {
        elevation: 0,
        ground: Some(&g0),
        statics: Some(&s0),
        lower: None,
        under_floor: None,
    };
    let e0 = compose(&base, None, &Options::default()).unwrap().unwrap();
    let s1 = rect([150, 380], 100, 60, 120, 16000, 1);
    let upper = ElevationInput {
        elevation: 1,
        ground: None,
        statics: Some(&s1),
        lower: Some(&e0.planes),
        under_floor: None,
    };
    let e1 = compose(&upper, Some(&table), &Options::default())
        .unwrap()
        .unwrap();
    let options = Options {
        chunk_size: 128,
        ..Options::default()
    };
    let mut layer = layer();
    let report =
        compose_and_write(&mut layer, "Tower", &palette_file, &[upper, base], &options).unwrap();
    let (index, read0) = read_back(&layer, "tower", 0);
    assert_eq!(read0, full(&e0.planes));
    let (_, read1) = read_back(&layer, "tower", 1);
    assert_eq!(read1, full(&e1.planes));
    assert_eq!(index.elevations[0].suppress, Suppression::Walls);
    assert_eq!(
        index.elevations[1].planes,
        PlaneBits {
            depth: true,
            fade: true
        }
    );
    assert_eq!(
        index.palette_hash,
        emit::backdrop::palette_hash(&palette_file)
    );

    // The report.
    assert_eq!(report.map, "tower");
    assert_eq!(report.index_path, "maps/tower.bkd");
    assert_eq!(report.skipped, Vec::<u8>::new());
    let r1 = &report.elevations[1];
    assert_eq!(r1.size, [e1.planes.width, e1.planes.height]);
    assert_eq!(r1.origin, e1.planes.origin);
    assert_eq!(r1.painted_pixels, 700 * 300);
    assert_eq!(r1.context_pixels, 700 * 300 - 100 * 60);
    assert_eq!((r1.depth_pixels, r1.fade_pixels), (6000, 6000));
    let r0 = &report.elevations[0];
    assert_eq!(r0.depth_pixels, 100 * 120);
    assert_eq!(r0.chunks_total, 6 * 3);
    let markdown = report.to_markdown();
    assert!(markdown.starts_with("### Backdrop `tower`\n"), "{markdown}");
    assert!(
        markdown.contains(&format!(
            "| 1 | 700 x 300 | (-40, 300) | {} / ({}, {}) | {} / {} |",
            r1.origin_hex, r1.origin_px[0], r1.origin_px[1], r1.chunks_present, r1.chunks_total
        )),
        "{markdown}"
    );
    assert_eq!(markdown, report.to_markdown());

    // Same input, same bytes, whatever the order of the elevations.
    let mut again = layer_after(&palette_file, &[base, upper], &options);
    assert_eq!(again.files(), layer.files());
    again = layer_after(&palette_file, &[upper, base], &options);
    assert_eq!(again.files(), layer.files());
}

fn layer_after(palette: &[u8], inputs: &[ElevationInput], options: &Options) -> ModLayer {
    let mut layer = layer();
    compose_and_write(&mut layer, "tower", palette, inputs, options).unwrap();
    layer
}

/// Contract 12.1 planes live in map screen space; a pixel painted at a hex
/// centre must land on that hex in the engine's scrolled views, through the
/// record's origin hex and origin pixel (module notes, "Placement").
#[test]
fn map_screen_space_maps_to_the_record_origin_exactly() {
    let grid = HexGrid::default();
    let target = 23456;
    let centre = grid.hex_center(target).unwrap();
    let centre = [centre[0] as i32, centre[1] as i32];
    let mut statics = Planes::blank([centre[0] - 3, centre[1] - 2], 7, 5);
    statics.colour[2 * 7 + 3] = 77;
    statics.depth[2 * 7 + 3] = target as u16 + 1;
    // A ground pixel far away widens the box, so the image does not start
    // at the statics.
    let g = ground([centre[0] - 500, centre[1] - 400], 1, 1, 12);
    let input = ElevationInput {
        elevation: 2,
        ground: Some(&g),
        statics: Some(&statics),
        lower: None,
        under_floor: None,
    };
    let mut layer = layer();
    let report = compose_and_write(
        &mut layer,
        "place",
        &synthetic_palette(),
        &[input],
        &Options::default(),
    )
    .unwrap();
    let e = &report.elevations[0];
    assert_eq!(e.origin, [centre[0] - 500, centre[1] - 400]);
    // origin_px = R0(origin_hex) - origin, with R0 the default grid's
    // reference corner.
    let r0 = grid.hex_reference(e.origin_hex).unwrap();
    assert_eq!(
        [
            r0[0] - i64::from(e.origin_px[0]),
            r0[1] - i64::from(e.origin_px[1])
        ],
        [i64::from(e.origin[0]), i64::from(e.origin[1])]
    );
    let index = BackdropIndex::parse(&layer.files()["maps/place.bkd"]).unwrap();
    let record = index.elevation(2).unwrap();
    // The painted pixel's place in the image.
    let image = [500i64, 400];
    for camera in [0, 23456, 39999, 10101] {
        let view = HexGrid::centered(camera, 1280, 720).unwrap();
        let corner = view.hex_reference(record.origin_hex).unwrap();
        let canvas = [
            corner[0] - i64::from(record.origin_px[0]) + image[0],
            corner[1] - i64::from(record.origin_px[1]) + image[1],
        ];
        assert_eq!(
            view.pick_hex([canvas[0] as i32, canvas[1] as i32]),
            Some(target),
            "camera {camera}"
        );
        assert_eq!(
            [canvas[0], canvas[1]],
            [
                view.hex_center(target).unwrap()[0],
                view.hex_center(target).unwrap()[1]
            ]
        );
    }
    let (_, read) = read_back(&layer, "place", 2);
    assert_eq!(at(&read, centre), (77, target as u16 + 1, 0));
}

#[test]
fn bad_input_is_refused() {
    let palette_file = synthetic_palette();
    let good = ground([0, 0], 4, 4, 5);
    let input = ElevationInput {
        elevation: 0,
        ground: Some(&good),
        statics: None,
        lower: None,
        under_floor: None,
    };
    let mut layer = layer();
    let options = Options::default();
    // Twice the same elevation; a bad palette; a bad chunk size.
    assert!(compose_and_write(&mut layer, "m", &palette_file, &[input, input], &options).is_err());
    assert!(matches!(
        compose_and_write(&mut layer, "m", &palette_file[..10], &[input], &options),
        Err(Error::Palette(_))
    ));
    let odd = Options {
        chunk_size: 100,
        ..Options::default()
    };
    assert!(matches!(
        compose_and_write(&mut layer, "m", &palette_file, &[input], &odd),
        Err(Error::Emit(_))
    ));
    // A ground with depth; statics with a bad depth or length; elevation 3.
    let deep_ground = rect([0, 0], 2, 2, 5, 1, 0);
    let bad_depth = rect([0, 0], 2, 2, 5, 40001, 0);
    let mut short = rect([0, 0], 2, 2, 5, 1, 0);
    short.depth.pop();
    for (ground, statics, elevation) in [
        (Some(&deep_ground), None, 0),
        (None, Some(&bad_depth), 0),
        (None, Some(&short), 0),
        (Some(&good), None, 3),
    ] {
        let input = ElevationInput {
            elevation,
            ground,
            statics,
            lower: None,
            under_floor: None,
        };
        assert!(matches!(
            compose_and_write(&mut layer, "m", &palette_file, &[input], &options),
            Err(Error::Input(_))
        ));
    }
    // Too wide once composed.
    let left = ground([0, 0], 1, 1, 5);
    let right = ground([16384, 0], 1, 1, 5);
    let input = ElevationInput {
        elevation: 0,
        ground: Some(&left),
        statics: Some(&right),
        lower: None,
        under_floor: None,
    };
    assert!(compose_and_write(&mut layer, "m", &palette_file, &[input], &options).is_err());
    assert!(layer.files().is_empty());
    // Skipped elevations are reported.
    let empty = ground([0, 0], 3, 3, 0);
    let skipped = ElevationInput {
        elevation: 1,
        ground: Some(&empty),
        statics: None,
        lower: None,
        under_floor: None,
    };
    let good_input = ElevationInput {
        elevation: 0,
        ground: Some(&good),
        statics: None,
        lower: None,
        under_floor: None,
    };
    let report = compose_and_write(
        &mut layer,
        "m",
        &palette_file,
        &[skipped, good_input],
        &options,
    )
    .unwrap();
    assert_eq!(report.skipped, [1]);
    assert!(
        report
            .to_markdown()
            .contains("nothing painted (no backdrop): 1.")
    );
}

/// The display Oklab lightness of a palette entry.
fn lightness(palette: &Palette, index: u8) -> f64 {
    let [r, g, b, _] = palette.rgba8()[usize::from(index)];
    quantize::oklab_from_rgb8([r, g, b])[0]
}

#[test]
fn the_extra_dials_at_their_defaults_are_today_s_table() {
    let palette = palette();
    for (dim, desaturate) in [(0.55, 0.25), (0.3, 0.0), (1.0, 1.0)] {
        let today = lower_table(&palette, dim, desaturate).unwrap();
        let options = Options {
            lower_dim: dim,
            lower_desaturate: desaturate,
            ..Options::default()
        };
        assert_eq!(
            lower_table_with(&palette, &LowerTone::of(&options)).unwrap(),
            today
        );
    }
    assert_eq!(
        LowerTone::of(&Options::default()),
        LowerTone::new(0.55, 0.25)
    );
}

#[test]
fn a_lightness_ceiling_presses_bright_greys_down_and_keeps_dark_ones() {
    let palette = palette();
    let plain = lower_table(&palette, 0.55, 0.25).unwrap();
    let tone = LowerTone {
        ceiling: 0.5,
        cool: 0.3,
        contrast: 0.1,
        ..LowerTone::new(0.55, 0.35)
    };
    let capped = lower_table_with(&palette, &tone).unwrap();
    let greys: Vec<u8> = quantize::fixture::GREYS.collect();
    let (brightest, darkest) = greys.iter().fold((greys[0], greys[0]), |(hi, lo), &g| {
        (
            if lightness(&palette, g) > lightness(&palette, hi) {
                g
            } else {
                hi
            },
            if lightness(&palette, g) < lightness(&palette, lo) {
                g
            } else {
                lo
            },
        )
    });
    let (b, d) = (usize::from(brightest), usize::from(darkest));
    // The brightest grey comes down well under the ceiling's reach.
    assert!(
        lightness(&palette, capped[b]) < lightness(&palette, plain[b]) - 0.08,
        "{} -> {} (plain {})",
        lightness(&palette, brightest),
        lightness(&palette, capped[b]),
        lightness(&palette, plain[b])
    );
    assert!(lightness(&palette, capped[b]) <= 0.52);
    // The darkest stays where it was, within a step of the palette.
    assert!((lightness(&palette, capped[d]) - lightness(&palette, plain[d])).abs() < 0.08);
    // The order of the greys survives (monotonic, never brighter).
    let mut sorted = greys.clone();
    sorted.sort_by(|a, b| lightness(&palette, *a).total_cmp(&lightness(&palette, *b)));
    for pair in sorted.windows(2) {
        let (lo, hi) = (capped[usize::from(pair[0])], capped[usize::from(pair[1])]);
        assert!(lightness(&palette, lo) <= lightness(&palette, hi) + 0.03);
    }
    // Reserved entries still map to themselves; nothing maps to 0.
    for (index, &target) in capped.iter().enumerate().skip(229) {
        assert_eq!(usize::from(target), index);
    }
    assert!(capped[1..229].iter().all(|&t| (1..=228).contains(&t)));
    // Out of range dials are refused, by the table and by compose.
    for bad in [
        LowerTone {
            ceiling: 0.0,
            ..tone
        },
        LowerTone { cool: 1.5, ..tone },
        LowerTone {
            contrast: f32::NAN,
            ..tone
        },
    ] {
        assert!(lower_table_with(&palette, &bad).is_err(), "{bad:?}");
    }
    let g = ground([0, 0], 2, 2, 3);
    let input = ElevationInput {
        elevation: 0,
        ground: Some(&g),
        statics: None,
        lower: None,
        under_floor: None,
    };
    let options = Options {
        lower_ceiling: 1.2,
        ..Options::default()
    };
    assert!(compose(&input, None, &options).is_err());
}

/// The under-floor plane (module notes): composed under upright pixels
/// only, cropped with the rest; with the option off nothing of it is
/// written and the files are today's; with it on, plane bit 3 reads back.
#[test]
fn the_under_floor_plane_is_composed_under_upright_pixels_and_written_only_on_request() {
    let table = lower_table(&palette(), 0.55, 0.25).unwrap();
    let g = ground([100, 100], 40, 20, 40);
    // A wall over the right half of the ground (fades), one past it.
    let s = rect([120, 100], 30, 20, 50, 20101, 1);
    let lower = ground([90, 100], 70, 30, 60);
    // The floor under the wall, wider than everything.
    let under = ground([80, 90], 100, 50, 33);
    let input = ElevationInput {
        elevation: 1,
        ground: Some(&g),
        statics: Some(&s),
        lower: Some(&lower),
        under_floor: Some(&under),
    };
    let done = compose(&input, Some(&table), &Options::default())
        .unwrap()
        .unwrap();
    let p = &done.planes;
    // The crop is that of the planes, not of the under-floor input.
    assert_eq!(p.origin, [90, 100]);
    assert_eq!((p.width, p.height), (70, 30));
    assert_eq!(done.under_floor.len(), p.colour.len());
    let under_at = |q: [i32; 2]| {
        let i = (q[1] - p.origin[1]) as usize * p.width as usize + (q[0] - p.origin[0]) as usize;
        done.under_floor[i]
    };
    // Under the wall: the floor colour; under the ground (depth 0), the
    // lower context and nothing: 0.
    assert_eq!(under_at([125, 105]), 33);
    assert_eq!(under_at([145, 119]), 33);
    assert_eq!(under_at([105, 105]), 0);
    assert_eq!(under_at([95, 125]), 0);
    assert_eq!(done.under_floor_pixels, 30 * 20);
    // Without the input: empty, everything else equal.
    let plain = compose(
        &ElevationInput {
            under_floor: None,
            ..input
        },
        Some(&table),
        &Options::default(),
    )
    .unwrap()
    .unwrap();
    assert!(plain.under_floor.is_empty());
    assert_eq!(plain.planes, done.planes);
    // Depth or fade on the under-floor input is refused.
    let mut bad = under.clone();
    bad.depth = vec![1; bad.colour.len()];
    assert!(
        compose(
            &ElevationInput {
                under_floor: Some(&bad),
                ..input
            },
            Some(&table),
            &Options::default()
        )
        .is_err()
    );

    // Written: off (default) gives exactly the bytes of no under-floor.
    let palette_file = synthetic_palette();
    let write = |under: Option<&Planes>, options: &Options| {
        let mut layer = layer();
        let report = compose_and_write(
            &mut layer,
            "Room",
            &palette_file,
            &[ElevationInput {
                elevation: 0,
                ground: Some(&g),
                statics: Some(&s),
                lower: None,
                under_floor: under,
            }],
            options,
        )
        .unwrap();
        (layer, report)
    };
    let (today, today_report) = write(None, &Options::default());
    let (off, off_report) = write(Some(&under), &Options::default());
    assert_eq!(off.files(), today.files());
    assert!(!off_report.elevations[0].under_floor_written);
    assert_eq!(off_report.elevations[0].under_floor_pixels, 600);
    assert_eq!(off_report.elevations[0].under_floor_bytes, 0);
    assert!(off_report.to_markdown().contains("not written"));
    assert!(!today_report.to_markdown().contains("under-floor"));
    // On: plane bit 3, read back with emit's own decoder.
    let on_options = Options {
        underfloor_plane: true,
        ..Options::default()
    };
    let (on, on_report) = write(Some(&under), &on_options);
    let e = &on_report.elevations[0];
    assert!(e.under_floor_written);
    assert_eq!(e.under_floor_written_pixels, 600);
    assert!(e.under_floor_bytes > 0);
    let files = on.files();
    assert!(BackdropIndex::parse(&files["maps/room.bkd"]).is_err());
    let read = emit::backdrop::parse_index(&files["maps/room.bkd"]).unwrap();
    assert_eq!(read.under_floor, vec![0]);
    let record = read.index.elevation(0).unwrap();
    let mut seen = 0;
    for row in 0..record.chunks[1] {
        for column in 0..record.chunks[0] {
            if let Some(bytes) = files.get(&chunk_path("room", 0, column, row)) {
                let chunk = emit::backdrop::parse_chunk(bytes, &read, 0).unwrap();
                seen += chunk
                    .under_floor
                    .unwrap()
                    .iter()
                    .filter(|u| **u == 33)
                    .count();
            }
        }
    }
    assert_eq!(seen, 600);
}
