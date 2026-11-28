//! `emit::backdrop`'s opt-in under-floor colour plane (plane bit 3,
//! `docs/vault-engine-briefs/backdrop-underfloor-plane.md`): the brief's
//! exact-byte vectors, this crate's own decoder (the pinned engine refuses
//! bit 3), and that without the option every byte is today's. Synthetic
//! planes and a synthetic palette only.

use emit::backdrop::{
    ElevationPlanes, ReadIndex, UNDER_FLOOR_BIT, WriteOptions, chunk_bytes, index_bytes,
    parse_chunk, parse_index, write, write_with,
};
use emit::{EmitError, ModLayer};
use vault_formats::backdrop::{
    BackdropChunk, BackdropElevation, BackdropIndex, COMPRESSION_STORED, Planes, Suppression,
    chunk_path,
};

/// The brief's vector index: one elevation (0), stored chunks, S = 64,
/// palette hash `0123456789ABCDEF`, a 4 by 1 image at origin hex 20100 with
/// origin pixel (0, 0), colour, depth and fade planes, no suppression.
fn vector_index() -> BackdropIndex {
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

/// The vector chunk: colour `07 07 07 07`, depth `0 0 20509 20509`, fade
/// on pixels 2 and 3.
fn vector_chunk() -> BackdropChunk {
    BackdropChunk {
        origin: [0, 0],
        size: [4, 1],
        colour: vec![7, 7, 7, 7],
        depth: Some(vec![0, 0, 0x501D, 0x501D]),
        fade: Some(vec![0x30]),
    }
}

/// The under-floor plane of the vector: nothing under the floor pixels,
/// index 5 under the two faded wall pixels.
const VECTOR_UNDER: [u8; 4] = [0, 0, 5, 5];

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
fn the_brief_vectors_are_the_bytes_written_and_read() {
    let index = vector_index();
    let bkd = index_bytes(&index, &[0]);
    assert_eq!(bkd, VECTOR_BKD);
    let bkc = chunk_bytes(&vector_chunk(), &index, 0, 0, 0, Some(&VECTOR_UNDER));
    assert_eq!(bkc, VECTOR_BKC);

    let read = parse_index(&VECTOR_BKD).unwrap();
    assert_eq!(
        read,
        ReadIndex {
            index: index.clone(),
            under_floor: vec![0]
        }
    );
    let chunk = parse_chunk(&VECTOR_BKC, &read, 0).unwrap();
    assert_eq!(chunk.chunk, vector_chunk());
    assert_eq!(chunk.under_floor.as_deref(), Some(&VECTOR_UNDER[..]));

    // The pinned engine refuses both files: plane bit 3 is unknown to it.
    assert!(BackdropIndex::parse(&VECTOR_BKD).is_err());
    let plain_index = BackdropIndex::parse(&index.to_bytes()).unwrap();
    assert!(BackdropChunk::parse(&VECTOR_BKC, &plain_index, 0).is_err());
}

#[test]
fn without_bit_3_the_vectors_are_the_engine_s_own_bytes() {
    let index = vector_index();
    let bkd = index_bytes(&index, &[]);
    assert_eq!(bkd, index.to_bytes());
    let mut want = VECTOR_BKD;
    want[25] = 0x07;
    assert_eq!(bkd, want);
    let bkc = chunk_bytes(&vector_chunk(), &index, 0, 0, 0, None);
    assert_eq!(bkc, vector_chunk().to_bytes(&index, 0, 0, 0));
    assert_eq!(bkc.len(), 29);
    assert_eq!(bkc[7], 0x07);
    assert_eq!(&bkc[12..16], &[0, 0, 0, 0x0D]);
    assert_eq!(&bkc[16..], &VECTOR_BKC[16..29]);
    // Our decoder reads them exactly as the engine does.
    let read = parse_index(&bkd).unwrap();
    assert!(read.under_floor.is_empty());
    let chunk = parse_chunk(&bkc, &read, 0).unwrap();
    assert_eq!(chunk.chunk, vector_chunk());
    assert_eq!(chunk.under_floor, None);
}

#[test]
fn malformed_under_floor_files_are_refused() {
    let read = parse_index(&VECTOR_BKD).unwrap();
    // One under-floor byte short, and the declared length one short.
    let mut short = VECTOR_BKC.to_vec();
    short.pop();
    assert!(parse_chunk(&short, &read, 0).is_err());
    short[15] = 0x10;
    assert!(parse_chunk(&short, &read, 0).is_err());
    // A byte after the payload.
    let mut long = VECTOR_BKC.to_vec();
    long.push(0);
    assert!(parse_chunk(&long, &read, 0).is_err());
    // The record has bit 3, the chunk header does not (and the reverse).
    let mut clear = VECTOR_BKC.to_vec();
    clear[7] = 0x07;
    assert!(parse_chunk(&clear, &read, 0).is_err());
    let plain = parse_index(&index_bytes(&vector_index(), &[])).unwrap();
    assert!(parse_chunk(&VECTOR_BKC, &plain, 0).is_err());
    // Bit 3 does not excuse a clear colour bit or an unknown bit 4.
    let mut no_colour = VECTOR_BKD;
    no_colour[25] = 0x0E;
    assert!(parse_index(&no_colour).is_err());
    let mut bit4 = VECTOR_BKD;
    bit4[25] = 0x1F;
    assert!(parse_index(&bit4).is_err());
    // The zlib framing: a stream that ends early.
    let mut zlib = vector_index();
    zlib.compression = 1;
    let read = parse_index(&index_bytes(&zlib, &[0])).unwrap();
    let good = chunk_bytes(&vector_chunk(), &zlib, 0, 0, 0, Some(&VECTOR_UNDER));
    assert_eq!(
        parse_chunk(&good, &read, 0).unwrap().under_floor.as_deref(),
        Some(&VECTOR_UNDER[..])
    );
    let mut cut = good.clone();
    cut.truncate(good.len() - 2);
    assert!(parse_chunk(&cut, &read, 0).is_err());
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
    let read = parse_index(&files["maps/m.bkd"]).unwrap();
    assert_eq!(read.under_floor, vec![0]);
    let record = read.index.elevation(0).unwrap().clone();
    let mut under = vec![0u8; 300 * 80];
    let mut decoded = 0u64;
    for row in 0..record.chunks[1] {
        for column in 0..record.chunks[0] {
            if !record.is_present(column, row) {
                continue;
            }
            let bytes = &files[&chunk_path("m", 0, column, row)];
            assert_eq!(bytes[7], 0x07 | UNDER_FLOOR_BIT);
            let chunk = parse_chunk(bytes, &read, 0).unwrap();
            let plane = chunk.under_floor.unwrap();
            let w = usize::from(chunk.chunk.size[0]);
            decoded += plane.len() as u64;
            for (k, value) in plane.iter().enumerate() {
                let x = chunk.chunk.origin[0] as usize + k % w;
                let y = chunk.chunk.origin[1] as usize + k / w;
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
