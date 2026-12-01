//! `emit::backdrop`: `.bkd` and `.bkc` files written into a layer and read
//! back with the engine's own `vault_formats::backdrop` parsers; the
//! placement pinned with `vault_formats::geometry` directly. Synthetic
//! planes and a synthetic palette only.

use emit::backdrop::{
    BackdropStats, ElevationPlanes, image_origin, palette_hash, placement, write,
};
use emit::{EmitError, ModLayer};
use vault_formats::HexGrid;
use vault_formats::backdrop::{BackdropChunk, BackdropIndex, Planes, Suppression, chunk_path};

/// A valid 0x8300-byte palette file from arithmetic alone.
fn palette() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(0x8300);
    for i in 0..256u32 {
        bytes.extend_from_slice(&[(i % 64) as u8, (i / 4 % 64) as u8, (i * 7 % 64) as u8]);
    }
    bytes.resize(0x8300, 0);
    bytes
}

fn layer() -> ModLayer {
    ModLayer::new("bkd-test", "Backdrop test", "0.1.0").unwrap()
}

/// Owned planes for one elevation.
struct Owned {
    elevation: u8,
    origin: [i32; 2],
    width: u32,
    height: u32,
    colour: Vec<u8>,
    depth: Vec<u16>,
    fade: Vec<u8>,
    suppress: Suppression,
}

impl Owned {
    fn view(&self) -> ElevationPlanes<'_> {
        ElevationPlanes {
            elevation: self.elevation,
            origin: self.origin,
            width: self.width,
            height: self.height,
            colour: &self.colour,
            depth: &self.depth,
            fade: &self.fade,
            suppress: self.suppress.clone(),
            under_floor: &[],
        }
    }
}

/// 300 by 200 pixels: a painted band with an empty right part (so chunks
/// there are absent), depth rising with the row on the left half, fade on
/// one stripe, and depth and fade noise under colour 0 (which must vanish).
fn picture(elevation: u8) -> Owned {
    let (width, height) = (300u32, 200u32);
    let mut colour = Vec::new();
    let mut depth = Vec::new();
    let mut fade = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let painted = x < 180 && (x + y) % 17 != 0;
            colour.push(if painted {
                (1 + (x / 3 + y) % 200) as u8
            } else {
                0
            });
            depth.push(if x < 90 { 0 } else { (20000 + y) as u16 });
            fade.push(u8::from(x % 40 < 8));
        }
    }
    Owned {
        elevation,
        origin: [1000, 200],
        width,
        height,
        colour,
        depth,
        fade,
        suppress: Suppression::Walls,
    }
}

/// Reassemble the planes of `elevation` from the layer's files.
fn read_back(layer: &ModLayer, stem: &str, elevation: u8) -> (Vec<u8>, Vec<u16>, Vec<u8>) {
    let files = layer.files();
    let index = BackdropIndex::parse(&files[&format!("maps/{stem}.bkd")]).unwrap();
    let record = index.elevation(elevation).unwrap().clone();
    let [w, h] = record.size.map(|v| v as usize);
    let (mut colour, mut depth, mut fade) = (vec![0u8; w * h], vec![0u16; w * h], vec![0u8; w * h]);
    for row in 0..record.chunks[1] {
        for column in 0..record.chunks[0] {
            let path = chunk_path(stem, elevation, column, row);
            assert_eq!(
                files.contains_key(&path),
                record.is_present(column, row),
                "{path}"
            );
            let Some(bytes) = files.get(&path) else {
                continue;
            };
            let chunk = BackdropChunk::parse(bytes, &index, elevation).unwrap();
            let [cw, ch] = chunk.size.map(usize::from);
            for y in 0..ch {
                for x in 0..cw {
                    let at = (chunk.origin[1] as usize + y) * w + chunk.origin[0] as usize + x;
                    colour[at] = chunk.colour[y * cw + x];
                    if let Some(d) = &chunk.depth {
                        depth[at] = d[y * cw + x];
                    }
                    fade[at] = u8::from(chunk.fade_at(x as u16, y as u16));
                }
            }
        }
    }
    (colour, depth, fade)
}

#[test]
fn planes_round_trip_through_the_engine_parsers() {
    let palette = palette();
    let input = picture(1);
    let mut layer = layer();
    let stats = write(&mut layer, "Synth", 128, &palette, &[input.view()]).unwrap();

    let index = BackdropIndex::parse(&layer.files()["maps/synth.bkd"]).unwrap();
    assert_eq!(index.chunk_size, 128);
    assert_eq!(index.compression, 1);
    assert_eq!(index.palette_hash, palette_hash(&palette));
    let record = &index.elevations[0];
    assert_eq!(record.elevation, 1);
    assert_eq!(record.size, [300, 200]);
    assert_eq!(record.chunks, [3, 2]);
    assert_eq!(
        record.planes,
        Planes {
            depth: true,
            fade: true,
            under: false
        }
    );
    assert_eq!(record.suppress, Suppression::Walls);
    // Column 2 starts at x = 256, past the painted band.
    assert_eq!(record.present, vec![true, true, false, true, true, false]);

    let (colour, depth, fade) = read_back(&layer, "synth", 1);
    assert_eq!(colour, input.colour);
    for at in 0..colour.len() {
        let painted = input.colour[at] != 0;
        let expect_depth = if painted { input.depth[at] } else { 0 };
        assert_eq!(depth[at], expect_depth, "depth at {at}");
        let expect_fade = painted && input.depth[at] >= 1 && input.fade[at] == 1;
        assert_eq!(fade[at] == 1, expect_fade, "fade at {at}");
    }

    let e = &stats.elevations[0];
    assert_eq!((e.chunks_present, e.chunks_total), (4, 6));
    assert_eq!((e.origin_hex, e.origin_px), placement([1000, 200]).unwrap());
    // Colour, depth and fade bytes of the four present chunks.
    let raw: u64 = [(128, 128), (128, 128), (128, 72), (128, 72)]
        .iter()
        .map(|&(w, h): &(u64, u64)| w * h * 3 + h * w.div_ceil(8))
        .sum();
    assert_eq!(e.raw_bytes, raw);
    let written: u64 = layer
        .files()
        .iter()
        .filter(|(path, _)| path.ends_with(".bkc"))
        .map(|(_, bytes)| bytes.len() as u64)
        .sum();
    assert_eq!(e.written_bytes, written);
    assert!(
        e.written_bytes < e.raw_bytes,
        "zlib must compress this picture"
    );
    assert_eq!(stats.index_bytes, layer.files()["maps/synth.bkd"].len());
    // 24 + 32 + 6 presence bytes, no PIDs.
    assert_eq!(stats.index_bytes, 62);
}

#[test]
fn the_palette_hash_is_fnv1a_64() {
    // The public FNV-1a 64 test values.
    assert_eq!(palette_hash(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(palette_hash(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(palette_hash(b"foobar"), 0x8594_4171_f739_67e8);
}

#[test]
fn placement_matches_the_engine_geometry() {
    let grid = HexGrid::default();
    for origin in [
        [0, 0],
        [1000, 200],
        [-37, -1500],
        [4784, -1188],
        [7983, 2403],
    ] {
        let (hex, px) = placement(origin).unwrap();
        assert!((0..40000).contains(&hex));
        let reference = grid.hex_reference(hex).unwrap();
        assert_eq!(
            [
                reference[0] - i64::from(px[0]),
                reference[1] - i64::from(px[1])
            ],
            origin.map(i64::from)
        );
        assert_eq!(image_origin(hex, px).unwrap(), origin.map(i64::from));
        if let Some(under) = grid.pick_hex(origin) {
            assert_eq!(hex, under);
        } else {
            assert_eq!(hex, 0);
        }
    }
    // An image starting at hex 20100's centre: the hex under it, with its
    // reference corner 16 left of and 8 above the image's pixel (0, 0).
    let centre = grid.hex_center(20100).unwrap();
    let centre = [centre[0] as i32, centre[1] as i32];
    assert_eq!(placement(centre).unwrap(), (20100, [-16, -8]));
    // A hex's reference corner lies outside that hex: the corner of 20100
    // is picked as 19900, whose own corner is 16 left of and 12 above it.
    let corner = grid.hex_reference(20100).unwrap();
    let corner = [corner[0] as i32, corner[1] as i32];
    assert_eq!(placement(corner).unwrap(), (19900, [-16, -12]));
}

/// A pixel painted at a hex centre in map screen space lands on that hex
/// in a scrolled view, as the engine places the image: image pixel (0, 0)
/// at `R_view(origin_hex) - origin_px`.
#[test]
fn a_painted_hex_centre_picks_its_hex_in_any_view() {
    let palette = palette();
    let target = 20304;
    let centre = HexGrid::default().hex_center(target).unwrap();
    let origin = [centre[0] as i32 - 50, centre[1] as i32 - 30];
    let mut colour = vec![0u8; 100 * 60];
    colour[30 * 100 + 50] = 9;
    let planes = ElevationPlanes {
        elevation: 0,
        origin,
        width: 100,
        height: 60,
        colour: &colour,
        depth: &[],
        fade: &[],
        suppress: Suppression::None,
        under_floor: &[],
    };
    let mut layer = layer();
    write(&mut layer, "pick", 64, &palette, &[planes]).unwrap();
    let index = BackdropIndex::parse(&layer.files()["maps/pick.bkd"]).unwrap();
    let record = &index.elevations[0];
    for camera in [20100, 12345, 30007] {
        let view = HexGrid::centered(camera, 640, 480).unwrap();
        let reference = view.hex_reference(record.origin_hex).unwrap();
        let offset = [
            reference[0] - i64::from(record.origin_px[0]),
            reference[1] - i64::from(record.origin_px[1]),
        ];
        let canvas = [(offset[0] + 50) as i32, (offset[1] + 30) as i32];
        assert_eq!(view.pick_hex(canvas), Some(target), "camera {camera}");
        // And map screen point `origin` is canvas `view.origin + origin`.
        assert_eq!(
            offset,
            [
                view.origin[0] + i64::from(origin[0]),
                view.origin[1] + i64::from(origin[1])
            ]
        );
    }
}

#[test]
fn colour_only_planes_and_empty_chunks() {
    let palette = palette();
    let mut colour = vec![0u8; 130 * 70];
    colour[0] = 5;
    // Depth everywhere but under the one painted pixel: no depth plane.
    let mut depth = vec![7u16; 130 * 70];
    depth[0] = 0;
    let planes = ElevationPlanes {
        elevation: 2,
        origin: [10, 10],
        width: 130,
        height: 70,
        colour: &colour,
        depth: &depth,
        fade: &[],
        suppress: Suppression::Pids(vec![0x0200_0005, 0x0200_0001, 0x0200_0005]),
        under_floor: &[],
    };
    let blank = vec![0u8; 64 * 64];
    let empty = ElevationPlanes {
        elevation: 0,
        origin: [0, 0],
        width: 64,
        height: 64,
        colour: &blank,
        depth: &[],
        fade: &[],
        suppress: Suppression::None,
        under_floor: &[],
    };
    let mut layer = layer();
    let stats = write(&mut layer, "two", 64, &palette, &[planes, empty]).unwrap();
    let index = BackdropIndex::parse(&layer.files()["maps/two.bkd"]).unwrap();
    assert_eq!(
        index
            .elevations
            .iter()
            .map(|e| e.elevation)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(index.elevations[0].present, vec![false]);
    let top = &index.elevations[1];
    assert_eq!(top.planes, Planes::default());
    assert_eq!(
        top.suppress,
        Suppression::Pids(vec![0x0200_0001, 0x0200_0005])
    );
    assert_eq!(top.present, vec![true, false, false, false, false, false]);
    let chunk = BackdropChunk::parse(&layer.files()["maps/two/e2/0_0.bkc"], &index, 2).unwrap();
    assert_eq!((chunk.depth.as_ref(), chunk.fade.as_ref()), (None, None));
    assert_eq!(
        layer
            .files()
            .keys()
            .filter(|path| path.ends_with(".bkc"))
            .count(),
        1
    );
    assert_eq!(stats.elevations[0].chunks_present, 0);
    assert_eq!(stats.elevations[1].raw_bytes, 64 * 64);
}

#[test]
fn writes_are_deterministic_and_replace_the_maps_earlier_backdrop() {
    let palette = palette();
    let big = picture(0);
    let mut a = layer();
    let mut b = layer();
    write(&mut a, "same", 64, &palette, &[big.view()]).unwrap();
    write(&mut b, "same", 64, &palette, &[big.view()]).unwrap();
    assert_eq!(a.files(), b.files());
    let before = a.files().keys().filter(|p| p.ends_with(".bkc")).count();

    let mut small = picture(0);
    small.width = 10;
    small.height = 10;
    small.colour = vec![3; 100];
    small.depth = Vec::new();
    small.fade = Vec::new();
    a.insert("maps/other/e0/0_0.bkc", vec![1]).unwrap();
    let stats: BackdropStats = write(&mut a, "same", 64, &palette, &[small.view()]).unwrap();
    let chunks: Vec<&String> = a.files().keys().filter(|p| p.ends_with(".bkc")).collect();
    assert!(before > 1);
    assert_eq!(chunks, ["maps/other/e0/0_0.bkc", "maps/same/e0/0_0.bkc"]);
    assert_eq!(stats.elevations[0].chunks_total, 1);
}

/// `write` refuses, leaving the layer as it was.
fn refuse(
    layer: &mut ModLayer,
    chunk: u16,
    palette: &[u8],
    planes: &[ElevationPlanes],
) -> EmitError {
    let before = layer.files().clone();
    let error = write(layer, "bad", chunk, palette, planes).unwrap_err();
    assert_eq!(layer.files(), &before);
    error
}

#[test]
fn invalid_input_is_refused_and_the_layer_kept() {
    let palette = palette();
    let good = picture(0);
    let mut layer = layer();
    assert!(matches!(
        refuse(&mut layer, 100, &palette, &[good.view()]),
        EmitError::Backdrop(_)
    ));
    assert!(matches!(
        refuse(&mut layer, 64, &palette[..100], &[good.view()]),
        EmitError::Format(_)
    ));
    refuse(&mut layer, 64, &palette, &[]);
    refuse(&mut layer, 64, &palette, &[good.view(), good.view()]);

    let mut deep = picture(0);
    deep.depth[5] = 40001;
    let message = refuse(&mut layer, 64, &palette, &[deep.view()]).to_string();
    assert!(message.contains("40001"), "{message}");
    let mut fade = picture(0);
    fade.fade[7] = 2;
    refuse(&mut layer, 64, &palette, &[fade.view()]);
    let mut short = picture(0);
    short.colour.pop();
    refuse(&mut layer, 64, &palette, &[short.view()]);
    let mut high = picture(3);
    high.elevation = 3;
    refuse(&mut layer, 64, &palette, &[high.view()]);
    for (width, height) in [(0, 1), (16385, 1), (1, 16385)] {
        let colour = vec![1u8; width as usize * height as usize];
        let planes = ElevationPlanes {
            elevation: 0,
            origin: [0, 0],
            width,
            height,
            colour: &colour,
            depth: &[],
            fade: &[],
            suppress: Suppression::None,
            under_floor: &[],
        };
        refuse(&mut layer, 512, &palette, &[planes]);
    }
    let mut pids = picture(0);
    pids.suppress = Suppression::Pids((0..4097).collect());
    refuse(&mut layer, 64, &palette, &[pids.view()]);
    // The largest valid depth is accepted.
    let mut deepest = picture(0);
    deepest.depth[200] = 40000;
    write(&mut layer, "ok", 512, &palette, &[deepest.view()]).unwrap();
    // A stem with a folder or a dot.
    let before = layer.files().clone();
    assert!(write(&mut layer, "a/b", 64, &palette, &[good.view()]).is_err());
    assert!(write(&mut layer, "a.map", 64, &palette, &[good.view()]).is_err());
    assert_eq!(layer.files(), &before);
}

#[test]
fn every_chunk_size_reads_back() {
    let palette = palette();
    let input = picture(0);
    for size in [64u16, 128, 256, 512] {
        let mut layer = layer();
        let stats = write(&mut layer, "sizes", size, &palette, &[input.view()]).unwrap();
        let (colour, _, _) = read_back(&layer, "sizes", 0);
        assert_eq!(colour, input.colour, "chunk size {size}");
        let s = u32::from(size);
        assert_eq!(
            stats.elevations[0].chunks_total,
            (300u32.div_ceil(s) * 200u32.div_ceil(s)) as usize
        );
    }
}
