//! `emit::backdrop`'s under-floor colour plane (plane bit 3, SPEC-022
//! section 3.17.10 at the pin): the spec's exact-byte vectors written by
//! this crate and read by the engine's own parser, and that without the
//! option every byte is that of a backdrop without the plane. Synthetic
//! planes and a synthetic palette only.

use emit::backdrop::{ElevationPlanes, WriteOptions, chunk_bytes, write, write_with};
use emit::{EmitError, ModLayer};
use vault_formats::backdrop::{
    BackdropChunk, BackdropElevation, BackdropIndex, COMPRESSION_STORED, Planes, Suppression,
    chunk_path,
};

/// The vector index: one elevation (0), stored chunks, S = 64, palette
/// hash `0123456789ABCDEF`, a 4 by 1 image at origin hex 20100 with origin
/// pixel (0, 0), colour, depth and fade planes (and the under-floor plane
/// with `under`), no suppression.
fn vector_index(under: bool) -> BackdropIndex {
    BackdropIndex {
        version: 1,
        chunk_size: 64,
        palette_hash: 0x0123_4567_89AB_CDEF,
        compression: COMPRESSION_STORED,
        elevations: vec![BackdropElevation {
            elevation: 0,
            planes: Planes {
                depth: true,
                fade: true,
                under,
            },
            origin_hex: 20100,
            origin_px: [0, 0],
            size: [4, 1],
            chunks: [1, 1],
            present: vec![true],
            suppress: Suppression::None,
        }],
    }
}

/// The under-floor plane of the vector: nothing under the floor pixels,
/// index 5 under the two faded wall pixels.
const VECTOR_UNDER: [u8; 4] = [0, 0, 5, 5];

/// The vector chunk: colour `07 07 07 07`, depth `0 0 20509 20509`, fade
/// on pixels 2 and 3, and the under-floor plane with `under`.
fn vector_chunk(under: bool) -> BackdropChunk {
    BackdropChunk {
        origin: [0, 0],
        size: [4, 1],
        colour: vec![7, 7, 7, 7],
        depth: Some(vec![0, 0, 0x501D, 0x501D]),
        fade: Some(vec![0x30]),
        under: under.then(|| VECTOR_UNDER.to_vec()),
    }
}

#[rustfmt::skip]
const VECTOR_BKD: [u8; 57] = [
    0x56, 0x42, 0x4B, 0x44, 0x00, 0x01, 0x01, 0x00, 0x00, 0x40, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF,
    // elevation record: elevation 0, planes 0x0F, suppression 0, reserved
    0x00, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x4E, 0x84,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01,
    0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
    // presence table
    0x01,
];

#[rustfmt::skip]
const VECTOR_BKC: [u8; 33] = [
    0x56, 0x42, 0x4B, 0x43, 0x00, 0x01, 0x00, 0x0F,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11,
    0x07, 0x07, 0x07, 0x07,
    0x00, 0x00, 0x00, 0x00, 0x50, 0x1D, 0x50, 0x1D,
    0x30,
    0x00, 0x00, 0x05, 0x05,
];

#[test]
fn the_vectors_are_the_bytes_written_and_the_engine_reads_them() {
    let index = vector_index(true);
    assert_eq!(index.to_bytes(), VECTOR_BKD);
    let bkc = chunk_bytes(&vector_chunk(true), &index, 0, 0, 0);
    assert_eq!(bkc, VECTOR_BKC);
    assert_eq!(BackdropIndex::parse(&VECTOR_BKD).unwrap(), index);
    assert_eq!(
        BackdropChunk::parse(&VECTOR_BKC, &index, 0).unwrap(),
        vector_chunk(true)
    );
}

#[test]
fn without_bit_3_the_vectors_are_the_plain_bytes() {
    let index = vector_index(false);
    let bkd = index.to_bytes();
    let mut want = VECTOR_BKD;
    want[25] = 0x07;
    assert_eq!(bkd, want);
    let bkc = chunk_bytes(&vector_chunk(false), &index, 0, 0, 0);
    assert_eq!(bkc, vector_chunk(false).to_bytes(&index, 0, 0, 0));
    assert_eq!(bkc.len(), 29);
    assert_eq!(bkc[7], 0x07);
    assert_eq!(&bkc[12..16], &[0, 0, 0, 0x0D]);
    assert_eq!(&bkc[16..], &VECTOR_BKC[16..29]);
    assert_eq!(
        BackdropChunk::parse(&bkc, &index, 0).unwrap(),
        vector_chunk(false)
    );
}

#[test]
fn malformed_under_floor_files_are_refused_by_the_engine() {
    let index = vector_index(true);
    // One under-floor byte short, and the declared length one short.
    let mut short = VECTOR_BKC.to_vec();
    short.pop();
    assert!(BackdropChunk::parse(&short, &index, 0).is_err());
    short[15] = 0x10;
    assert!(BackdropChunk::parse(&short, &index, 0).is_err());
    // A byte after the payload.
    let mut long = VECTOR_BKC.to_vec();
    long.push(0);
    assert!(BackdropChunk::parse(&long, &index, 0).is_err());
    // The record has bit 3, the chunk header does not (and the reverse).
    let mut clear = VECTOR_BKC.to_vec();
    clear[7] = 0x07;
    assert!(BackdropChunk::parse(&clear, &index, 0).is_err());
    assert!(BackdropChunk::parse(&VECTOR_BKC, &vector_index(false), 0).is_err());
    // Bit 3 does not excuse a clear colour bit or an unknown bit 4.
    let mut no_colour = VECTOR_BKD;
    no_colour[25] = 0x0E;
    assert!(BackdropIndex::parse(&no_colour).is_err());
    let mut bit4 = VECTOR_BKD;
    bit4[25] = 0x1F;
    assert!(BackdropIndex::parse(&bit4).is_err());
    // The zlib framing of this crate's encoder: read back, and a stream
    // that ends early is refused.
    let mut zlib = vector_index(true);
    zlib.compression = 1;
    let good = chunk_bytes(&vector_chunk(true), &zlib, 0, 0, 0);
    assert_eq!(
        BackdropChunk::parse(&good, &zlib, 0)
            .unwrap()
            .under
            .as_deref(),
        Some(&VECTOR_UNDER[..])
    );
    let mut cut = good.clone();
    cut.truncate(good.len() - 2);
    assert!(BackdropChunk::parse(&cut, &zlib, 0).is_err());
}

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
    ModLayer::new("bkd-under", "Backdrop under-floor test", "0.1.0").unwrap()
}

/// 300 by 80 pixels: a floor band, a wall band (depth 20101) of which the
/// left half fades, and an under-floor plane of index 9 everywhere (also
/// under the floor and the unfaded wall, where it must vanish).
struct Picture {
    colour: Vec<u8>,
    depth: Vec<u16>,
    fade: Vec<u8>,
    under: Vec<u8>,
}

fn picture() -> Picture {
    let (w, h) = (300usize, 80usize);
    let mut p = Picture {
        colour: vec![0; w * h],
        depth: vec![0; w * h],
        fade: vec![0; w * h],
        under: vec![9; w * h],
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            p.colour[i] = if x < 280 { 40 } else { 0 };
            if y >= 40 && x < 280 {
                p.depth[i] = 20101;
                p.fade[i] = u8::from(x < 140);
            }
        }
    }
    p
}

fn planes(p: &Picture, under: bool) -> ElevationPlanes<'_> {
    ElevationPlanes {
        elevation: 0,
        origin: [100, 200],
        width: 300,
        height: 80,
        colour: &p.colour,
        depth: &p.depth,
        fade: &p.fade,
        suppress: Suppression::Walls,
        under_floor: if under { &p.under } else { &[] },
    }
}

#[test]
fn the_option_off_or_an_empty_plane_writes_todays_bytes() {
    let p = picture();
    let mut today = layer();
    let stats = write(&mut today, "m", 64, &palette(), &[planes(&p, false)]).unwrap();
    assert!(!stats.elevations[0].under_floor);
    // The option on but no plane given: the same bytes.
    let mut on = layer();
    let options = WriteOptions {
        underfloor_plane: true,
    };
    let again = write_with(&mut on, "m", 64, &palette(), &[planes(&p, false)], &options).unwrap();
    assert_eq!(again, stats);
    assert_eq!(on.files(), today.files());
    // A plane given without the option is refused, the layer unchanged.
    let mut refused = layer();
    let err = write(&mut refused, "m", 64, &palette(), &[planes(&p, true)]).unwrap_err();
    assert!(matches!(err, EmitError::Backdrop(ref m) if m.contains("underfloor_plane")));
    assert_eq!(refused.files(), layer().files());
    // A plane that only lies under unfaded or floor pixels writes no bit.
    let mut quiet = picture();
    for i in 0..quiet.fade.len() {
        if quiet.fade[i] == 1 {
            quiet.under[i] = 0;
        }
    }
    let mut none = layer();
    let stats = write_with(
        &mut none,
        "m",
        64,
        &palette(),
        &[planes(&quiet, true)],
        &options,
    )
    .unwrap();
    assert!(!stats.elevations[0].under_floor);
    assert_eq!(none.files(), today.files());
}

#[test]
fn the_plane_is_written_under_faded_pixels_only_and_reads_back() {
    let p = picture();
    let options = WriteOptions {
        underfloor_plane: true,
    };
    let mut l = layer();
    let stats = write_with(&mut l, "m", 64, &palette(), &[planes(&p, true)], &options).unwrap();
    let e = &stats.elevations[0];
    assert!(e.under_floor);
    assert_eq!(e.under_floor_pixels, 140 * 40);
    let files = l.files();
    let index = BackdropIndex::parse(&files["maps/m.bkd"]).unwrap();
    let record = index.elevation(0).unwrap().clone();
    assert!(record.planes.under);
    let mut under = vec![0u8; 300 * 80];
    let mut decoded = 0u64;
    for row in 0..record.chunks[1] {
        for column in 0..record.chunks[0] {
            if !record.is_present(column, row) {
                continue;
            }
            let bytes = &files[&chunk_path("m", 0, column, row)];
            assert_eq!(bytes[7], 0x0F);
            let chunk = BackdropChunk::parse(bytes, &index, 0).unwrap();
            let plane = chunk.under.clone().unwrap();
            let w = usize::from(chunk.size[0]);
            decoded += plane.len() as u64;
            for (k, value) in plane.iter().enumerate() {
                let x = chunk.origin[0] as usize + k % w;
                let y = chunk.origin[1] as usize + k / w;
                under[y * 300 + x] = *value;
            }
        }
    }
    assert_eq!(decoded, e.under_floor_bytes);
    for y in 0..80 {
        for x in 0..300 {
            let want = u8::from(y >= 40 && x < 140) * 9;
            assert_eq!(under[y * 300 + x], want, "pixel ({x}, {y})");
        }
    }
    // Deterministic.
    let mut again = layer();
    write_with(
        &mut again,
        "m",
        64,
        &palette(),
        &[planes(&p, true)],
        &options,
    )
    .unwrap();
    assert_eq!(again.files(), l.files());
    // A plane of the wrong length is refused.
    let mut bad = planes(&p, true);
    let short = vec![9u8; 10];
    bad.under_floor = &short;
    assert!(write_with(&mut layer(), "m", 64, &palette(), &[bad], &options).is_err());
}
