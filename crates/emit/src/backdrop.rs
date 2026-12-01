//! Pre-rendered map backdrops: `maps/<map>.bkd` and
//! `maps/<map>/e<E>/<CX>_<CY>.bkc` (SPEC-022 section 3.17 at the pin,
//! `vault_formats::backdrop`).
//!
//! **Input** is one whole elevation per [`ElevationPlanes`], in map screen
//! space (`docs/contracts.md` sections 9 and 12.1: `HexGrid::default()`,
//! origin zero): pixel (x, y) of the planes is map screen point
//! `origin + (x, y)`.
//!
//! **Placement.** The engine places image pixel (x, y) at the world point
//! `R(origin_hex) + (x - origin_px.x, y - origin_px.y)`, where `R` is a
//! hex's reference corner (`HexGrid::hex_reference`) in the view's grid. A
//! view's grid differs from map screen space only by its origin `O`, so
//! `R_view(h) = O + R0(h)` with `R0` the default grid's corner, and map
//! screen point `p` is canvas point `O + p`. Image pixel (0, 0) must land
//! on `O + origin`, so `O + R0(h) - origin_px = O + origin`, that is
//!
//! ```text
//! origin_px = R0(origin_hex) - origin
//! ```
//!
//! for any hex; `O` cancels, so the placement holds at every scroll and
//! zoom. [`placement`] takes `origin_hex` as the hex under `origin`
//! (`HexGrid::pick_hex`) when there is one, else hex 0, so that `origin_px`
//! stays small where it can; any hex would be exact.
//!
//! **What is written.**
//!
//! - The palette hash is FNV-1a 64 (SPEC-021 section 2.1) of the palette
//!   file's bytes exactly as given (`color.pal` as the map loads it);
//!   the engine refuses the backdrop when it differs from its own palette's.
//! - Compression is zlib (code 1), through this crate's own encoder
//!   (`deflate`), since the pinned engine writes stored blocks only.
//! - Planes: the depth plane is written when some painted pixel has depth
//!   1 or more, the fade plane when some painted pixel has depth 1 or more
//!   and its fade byte set. Values that cannot matter are written as 0, so
//!   that equal pictures give equal bytes: depth and fade under colour 0
//!   (transparent, in no group), and fade under depth 0.
//! - A chunk whose colour is all 0 is absent from the presence table and
//!   has no file.
//! - The header, records and chunk headers come from the engine's own
//!   `BackdropIndex::to_bytes` and `BackdropChunk::to_bytes`; every file is
//!   read back with the engine's `parse` before anything enters the layer,
//!   and must equal what was meant.
//! - Writing a backdrop for a map replaces that map's earlier `.bkd` and
//!   chunk files in the layer, so a re-write leaves no stale chunk.
//!
//! # The under-floor colour plane (plane bit 3, Engine Wave 2A.5)
//!
//! SPEC-022 section 3.17.10 at the pin: plane bit 3 in the elevation record
//! and in every chunk header of that elevation, and after the colour,
//! depth and fade planes `w × h` more bytes, one palette index per pixel:
//! what the engine shows under a faded foreground pixel (0: the floor tile
//! underneath). The engine's own types carry it (`Planes::under`,
//! `BackdropChunk::under`) and its `to_bytes` and `parse` frame and read
//! it; this module only decides the values. The plane is written with
//! [`WriteOptions::underfloor_plane`] and an elevation whose
//! [`ElevationPlanes::under_floor`] is not empty. Values that cannot matter
//! are written as 0: under-floor colour where the pixel is not a foreground
//! pixel (colour 0, depth 0 or no fade bit). An elevation whose written
//! under-floor plane would be all 0 gets no plane bit, so its bytes are
//! exactly those of a backdrop without the plane.

use crate::deflate::zlib_compress;
use crate::{EmitError, ModLayer};
use vault_formats::HexGrid;
use vault_formats::backdrop::{
    BackdropChunk, BackdropElevation, BackdropIndex, CHUNK_HEADER_LEN, CHUNK_SIZES,
    COMPRESSION_STORED, COMPRESSION_ZLIB, MAX_DEPTH, MAX_DIMENSION, MAX_PIDS, Planes, Suppression,
    VERSION, chunk_path, index_path,
};
use vault_formats::palette::Palette;

/// Options of [`write_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteOptions {
    /// Write the under-floor colour plane (plane bit 3) of every elevation
    /// that gives one ([`ElevationPlanes::under_floor`]; module notes).
    /// Default off: an elevation with an under-floor plane is refused, so a
    /// caller never ships one by accident.
    pub underfloor_plane: bool,
}

/// The chunk size this pipeline uses unless told otherwise.
pub const DEFAULT_CHUNK_SIZE: u16 = 256;

/// One elevation's planes in map screen space (`docs/contracts.md` 12.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationPlanes<'a> {
    /// 0 to 2.
    pub elevation: u8,
    /// The map screen point of pixel (0, 0).
    pub origin: [i32; 2],
    /// 1 to 16384.
    pub width: u32,
    /// 1 to 16384.
    pub height: u32,
    /// Palette indexes, row-major; 0 is nothing painted.
    pub colour: &'a [u8],
    /// 0 floor, `hex + 1` (1 to 40000) upright on `hex`; one per pixel, or
    /// empty for all 0.
    pub depth: &'a [u16],
    /// 0 or 1, one byte per pixel (packed on write), or empty for all 0.
    pub fade: &'a [u8],
    /// Which objects the engine stops drawing on this elevation; PIDs are
    /// written ascending without repeats, at most 4096.
    pub suppress: Suppression,
    /// The under-floor colour plane (module notes): a palette index per
    /// pixel, 0 for nothing given, or empty for none (every byte written
    /// exactly as without the plane). Needs
    /// [`WriteOptions::underfloor_plane`].
    pub under_floor: &'a [u8],
}

/// What [`write`] wrote for one elevation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationStats {
    pub elevation: u8,
    /// Width and height.
    pub size: [u32; 2],
    pub origin_hex: i32,
    pub origin_px: [i32; 2],
    pub planes: Planes,
    /// Chunks with a file.
    pub chunks_present: usize,
    /// Columns times rows.
    pub chunks_total: usize,
    /// Decoded payload bytes of the present chunks.
    pub raw_bytes: u64,
    /// Bytes of the chunk files, headers included.
    pub written_bytes: u64,
    /// Whether the under-floor plane (plane bit 3) was written, its
    /// nonzero pixels, and its decoded bytes (part of `raw_bytes`).
    pub under_floor: bool,
    pub under_floor_pixels: u64,
    pub under_floor_bytes: u64,
}

/// What [`write`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackdropStats {
    /// `maps/<stem>.bkd`, lowercase.
    pub index_path: String,
    pub index_bytes: usize,
    pub palette_hash: u64,
    pub chunk_size: u16,
    /// Ascending by elevation.
    pub elevations: Vec<ElevationStats>,
}

impl BackdropStats {
    /// Chunk file bytes over every elevation.
    pub fn written_bytes(&self) -> u64 {
        self.elevations.iter().map(|e| e.written_bytes).sum()
    }
}

/// FNV-1a 64 (SPEC-021 section 2.1) of `bytes`: the `.bkd` palette hash
/// of a palette file.
pub fn palette_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The `.bkd` record's origin hex and origin pixel for an image whose pixel
/// (0, 0) is map screen point `origin` (see the module notes):
/// `origin_px = R0(origin_hex) - origin`. Refused when the pixel does not
/// fit 32 bits.
pub fn placement(origin: [i32; 2]) -> Result<(i32, [i32; 2]), EmitError> {
    let grid = HexGrid::default();
    let hex = grid.pick_hex(origin).unwrap_or(0);
    let reference = grid
        .hex_reference(hex)
        .map_err(|error| EmitError::Backdrop(format!("hex {hex}: {error}")))?;
    let mut px = [0i32; 2];
    for axis in 0..2 {
        px[axis] = i32::try_from(reference[axis] - i64::from(origin[axis])).map_err(|_| {
            EmitError::Backdrop(format!("origin {origin:?} is too far from the grid"))
        })?;
    }
    Ok((hex, px))
}

/// The map screen point of image pixel (0, 0) for a record's origin hex and
/// origin pixel: `R0(origin_hex) - origin_px`, the inverse of [`placement`].
pub fn image_origin(origin_hex: i32, origin_px: [i32; 2]) -> Result<[i64; 2], EmitError> {
    let reference = HexGrid::default()
        .hex_reference(origin_hex)
        .map_err(|error| EmitError::Backdrop(format!("hex {origin_hex}: {error}")))?;
    Ok([
        reference[0] - i64::from(origin_px[0]),
        reference[1] - i64::from(origin_px[1]),
    ])
}

/// One validated elevation, before its chunks are cut.
struct Prepared<'a> {
    input: &'a ElevationPlanes<'a>,
    record: BackdropElevation,
    /// Per chunk: column, row, and the engine's chunk (its under-floor
    /// plane, `w × h` bytes, when the elevation writes one).
    chunks: Vec<(u16, u16, BackdropChunk)>,
    /// Whether the record carries plane bit 3.
    under_floor: bool,
    under_floor_pixels: u64,
}

fn check(e: &ElevationPlanes) -> Result<usize, EmitError> {
    let bad = |message: String| {
        Err(EmitError::Backdrop(format!(
            "elevation {}: {message}",
            e.elevation
        )))
    };
    if e.elevation > 2 {
        return bad("elevations are 0 to 2".into());
    }
    for (name, value) in [("width", e.width), ("height", e.height)] {
        if value == 0 || value > MAX_DIMENSION {
            return bad(format!("{name} {value} is outside 1 to {MAX_DIMENSION}"));
        }
    }
    let pixels = e.width as usize * e.height as usize;
    if e.colour.len() != pixels {
        return bad(format!(
            "{} colour bytes for {} by {} pixels",
            e.colour.len(),
            e.width,
            e.height
        ));
    }
    for (name, len) in [
        ("depth", e.depth.len()),
        ("fade", e.fade.len()),
        ("under-floor", e.under_floor.len()),
    ] {
        if len != 0 && len != pixels {
            return bad(format!("{len} {name} values for {pixels} pixels"));
        }
    }
    if let Some(at) = e.depth.iter().position(|d| *d > MAX_DEPTH) {
        return bad(format!(
            "pixel {at} has depth {}, above {MAX_DEPTH}",
            e.depth[at]
        ));
    }
    if let Some(at) = e.fade.iter().position(|f| *f > 1) {
        return bad(format!(
            "pixel {at} has fade {}, which is 0 or 1",
            e.fade[at]
        ));
    }
    let pids = e.suppress.pids();
    if pids.len() > MAX_PIDS as usize {
        return bad(format!("{} suppressed PIDs exceed {MAX_PIDS}", pids.len()));
    }
    Ok(pixels)
}

fn prepare<'a>(
    e: &'a ElevationPlanes<'a>,
    chunk_size: u16,
    options: &WriteOptions,
) -> Result<Prepared<'a>, EmitError> {
    let pixels = check(e)?;
    if !e.under_floor.is_empty() && !options.underfloor_plane {
        return Err(EmitError::Backdrop(format!(
            "elevation {}: an under-floor plane needs WriteOptions::underfloor_plane",
            e.elevation
        )));
    }
    let depth_at = |at: usize| e.depth.get(at).copied().unwrap_or(0);
    let fade_at = |at: usize| e.fade.get(at).copied().unwrap_or(0) == 1;
    let upright = |at: usize| e.colour[at] != 0 && depth_at(at) >= 1;
    let depth = (0..pixels).any(upright);
    let fade = depth && (0..pixels).any(|at| upright(at) && fade_at(at));
    // The under-floor colour that can matter: under a foreground pixel.
    let under_at = |at: usize| {
        let value = e.under_floor.get(at).copied().unwrap_or(0);
        if upright(at) && fade_at(at) { value } else { 0 }
    };
    let under_floor_pixels = if options.underfloor_plane && !e.under_floor.is_empty() {
        (0..pixels).filter(|at| under_at(*at) != 0).count() as u64
    } else {
        0
    };
    let under_floor = under_floor_pixels > 0;
    let planes = Planes {
        depth,
        fade,
        under: under_floor,
    };
    let (origin_hex, origin_px) = placement(e.origin)?;
    let s = u32::from(chunk_size);
    let columns = e.width.div_ceil(s) as u16;
    let rows = e.height.div_ceil(s) as u16;
    let suppress = match &e.suppress {
        Suppression::Pids(pids) | Suppression::WallsAndPids(pids) => {
            let mut sorted = pids.clone();
            sorted.sort_unstable();
            sorted.dedup();
            if e.suppress.walls() {
                Suppression::WallsAndPids(sorted)
            } else {
                Suppression::Pids(sorted)
            }
        }
        other => other.clone(),
    };
    let mut record = BackdropElevation {
        elevation: e.elevation,
        planes,
        origin_hex,
        origin_px,
        size: [e.width, e.height],
        chunks: [columns, rows],
        present: vec![false; usize::from(columns) * usize::from(rows)],
        suppress,
    };
    let width = e.width as usize;
    let mut chunks = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let (origin, size) = record
                .chunk_rect(chunk_size, column, row)
                .ok_or_else(|| EmitError::Backdrop("a chunk outside its own table".into()))?;
            let (x0, y0) = (origin[0] as usize, origin[1] as usize);
            let (w, h) = (usize::from(size[0]), usize::from(size[1]));
            let mut colour = Vec::with_capacity(w * h);
            for y in y0..y0 + h {
                colour.extend_from_slice(&e.colour[y * width + x0..y * width + x0 + w]);
            }
            if colour.iter().all(|c| *c == 0) {
                continue;
            }
            let at = |x: usize, y: usize| (y0 + y) * width + x0 + x;
            let depth_plane = planes.depth.then(|| {
                let mut plane = Vec::with_capacity(w * h);
                for y in 0..h {
                    for x in 0..w {
                        let i = at(x, y);
                        plane.push(if e.colour[i] == 0 { 0 } else { depth_at(i) });
                    }
                }
                plane
            });
            let fade_plane = planes.fade.then(|| {
                let stride = w.div_ceil(8);
                let mut plane = vec![0u8; stride * h];
                for y in 0..h {
                    for x in 0..w {
                        let i = at(x, y);
                        if upright(i) && fade_at(i) {
                            plane[y * stride + x / 8] |= 0x80 >> (x % 8);
                        }
                    }
                }
                plane
            });
            let under_plane = under_floor.then(|| {
                let mut plane = Vec::with_capacity(w * h);
                for y in 0..h {
                    for x in 0..w {
                        plane.push(under_at(at(x, y)));
                    }
                }
                plane
            });
            record.present[usize::from(row) * usize::from(columns) + usize::from(column)] = true;
            chunks.push((
                column,
                row,
                BackdropChunk {
                    origin,
                    size,
                    colour,
                    depth: depth_plane,
                    fade: fade_plane,
                    under: under_plane,
                },
            ));
        }
    }
    Ok(Prepared {
        input: e,
        record,
        chunks,
        under_floor,
        under_floor_pixels,
    })
}

/// The `.bkc` bytes of `chunk` (column `column`, row `row` of
/// `elevation`): the engine's own framing (`BackdropChunk::to_bytes`, every
/// plane the index's record declares, plane bit 3 included), compressed as
/// `index` says through this crate's zlib encoder (the engine writes stored
/// blocks only).
pub fn chunk_bytes(
    chunk: &BackdropChunk,
    index: &BackdropIndex,
    elevation: u8,
    column: u16,
    row: u16,
) -> Vec<u8> {
    let stored = BackdropIndex {
        compression: COMPRESSION_STORED,
        ..index.clone()
    };
    let framed = chunk.to_bytes(&stored, elevation, column, row);
    let (header, payload) = framed.split_at(CHUNK_HEADER_LEN);
    let mut out = header.to_vec();
    if index.compression == COMPRESSION_ZLIB {
        out.extend_from_slice(&zlib_compress(payload));
    } else {
        out.extend_from_slice(payload);
    }
    out
}

/// Write the backdrop of map `map_stem` into `layer`: `maps/<stem>.bkd`
/// and one `.bkc` per chunk with any painted pixel. `chunk_size` is 64,
/// 128, 256 or 512; `palette_file` is the palette file's bytes (it must
/// parse as a palette); `elevations` holds one to three distinct
/// elevations in any order (written ascending).
///
/// Refused, with the layer unchanged ([`EmitError::Backdrop`], or the
/// engine's parse error should a file not read back): a bad chunk size, no
/// elevation or one twice, an elevation above 2, a width or height of 0 or
/// above 16384, plane lengths that do not match the size, a depth above
/// 40000, a fade value other than 0 and 1, more than 4096 suppressed PIDs,
/// an origin too far from the grid, a palette file that does not parse,
/// and a stem that is empty or holds a folder separator or a dot.
pub fn write(
    layer: &mut ModLayer,
    map_stem: &str,
    chunk_size: u16,
    palette_file: &[u8],
    elevations: &[ElevationPlanes],
) -> Result<BackdropStats, EmitError> {
    write_with(
        layer,
        map_stem,
        chunk_size,
        palette_file,
        elevations,
        &WriteOptions::default(),
    )
}

/// [`write`] with [`WriteOptions`]: with
/// [`WriteOptions::underfloor_plane`], the under-floor plane of each
/// elevation that gives one (module notes). Also refused: an under-floor
/// plane without that option, or of the wrong length.
pub fn write_with(
    layer: &mut ModLayer,
    map_stem: &str,
    chunk_size: u16,
    palette_file: &[u8],
    elevations: &[ElevationPlanes],
    options: &WriteOptions,
) -> Result<BackdropStats, EmitError> {
    let bad = |message: String| Err(EmitError::Backdrop(message));
    if !CHUNK_SIZES.contains(&chunk_size) {
        return bad(format!(
            "chunk size {chunk_size} is not one of {CHUNK_SIZES:?}"
        ));
    }
    if map_stem.is_empty() || map_stem.contains(['/', '\\', '.']) {
        return bad(format!("{map_stem:?} is not a map file stem"));
    }
    if elevations.is_empty() {
        return bad("a backdrop needs at least one elevation".into());
    }
    Palette::parse(palette_file)?;
    let mut order: Vec<&ElevationPlanes> = elevations.iter().collect();
    order.sort_by_key(|e| e.elevation);
    if let Some(pair) = order
        .windows(2)
        .find(|pair| pair[0].elevation == pair[1].elevation)
    {
        return bad(format!("elevation {} is given twice", pair[0].elevation));
    }
    let prepared = order
        .into_iter()
        .map(|e| prepare(e, chunk_size, options))
        .collect::<Result<Vec<_>, _>>()?;
    let hash = palette_hash(palette_file);
    let index = BackdropIndex {
        version: VERSION,
        chunk_size,
        palette_hash: hash,
        compression: COMPRESSION_ZLIB,
        elevations: prepared.iter().map(|p| p.record.clone()).collect(),
    };
    let index_bytes = index.to_bytes();
    if BackdropIndex::parse(&index_bytes)? != index {
        return bad("the index does not read back".into());
    }
    let stem = map_stem.to_ascii_lowercase();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut stats = Vec::new();
    for p in &prepared {
        let elevation = p.input.elevation;
        let (mut raw_bytes, mut written_bytes, mut under_bytes) = (0u64, 0u64, 0u64);
        for (column, row, chunk) in &p.chunks {
            let bytes = chunk_bytes(chunk, &index, elevation, *column, *row);
            if BackdropChunk::parse(&bytes, &index, elevation)? != *chunk {
                return bad(format!(
                    "elevation {elevation} chunk ({column}, {row}) does not read back"
                ));
            }
            let declared = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
            raw_bytes += u64::from(declared);
            under_bytes += chunk.under.as_ref().map_or(0, |u| u.len() as u64);
            written_bytes += bytes.len() as u64;
            files.push((chunk_path(&stem, elevation, *column, *row), bytes));
        }
        stats.push(ElevationStats {
            elevation,
            size: p.record.size,
            origin_hex: p.record.origin_hex,
            origin_px: p.record.origin_px,
            planes: p.record.planes,
            chunks_present: p.chunks.len(),
            chunks_total: p.record.present.len(),
            raw_bytes,
            written_bytes,
            under_floor: p.under_floor,
            under_floor_pixels: p.under_floor_pixels,
            under_floor_bytes: under_bytes,
        });
    }
    let index_file = index_path(&stem);
    // Every path is checked before the layer changes; the files removed
    // below (this map's earlier backdrop) are never a folder of these.
    layer.check_insert(&index_file)?;
    for (path, _) in &files {
        layer.check_insert(path)?;
    }
    let folder = format!("maps/{stem}/e");
    layer.remove_where(|path| {
        path == index_file || (path.starts_with(&folder) && path.ends_with(".bkc"))
    });
    layer.insert(&index_file, index_bytes.clone())?;
    for (path, bytes) in files {
        layer.insert(&path, bytes)?;
    }
    Ok(BackdropStats {
        index_path: index_file,
        index_bytes: index_bytes.len(),
        palette_hash: hash,
        chunk_size,
        elevations: stats,
    })
}
