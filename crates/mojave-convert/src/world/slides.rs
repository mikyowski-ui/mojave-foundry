//! Character-creation premade portraits and endgame slideshow art converters.
//!
//! Pure-Rust asset pipeline for the Fallout 2 interface seam:
//!
//! - **Premade character portraits** (`art/intrface/{combat,stealth,diplomat}.frm`):
//!   one-frame interface FRMs quantized to the game's `color.pal` with index 0
//!   transparent and cycling indices excluded. Defaults to `212 × 187`
//!   ([`DEFAULT_PORTRAIT_SIZE`]) and accepts any caller-chosen `[width, height]`
//!   (for example [`RETAIL_PORTRAIT_SIZE`] `592 × 260`).
//! - **Endgame slide stills** (`art/intrface/<stem>.frm` + `art/intrface/<stem>.pal`):
//!   one-frame `640 × 480` (or `1280 × 480` pan) interface FRMs paired with a
//!   full `0x8300`-byte (`33,536`-byte) custom Fallout 2 `.pal` file (256 six-bit
//!   RGB triples plus the `32,768`-byte RGB555 lookup table, verified with
//!   `vault_formats::Palette::parse`), built deterministically by Oklab
//!   median-cut over static indices `1..=228`.
//! - **Source decoding**: reads `.dds` textures directly from loose files or
//!   `*Textures*.bsa` archives in pure Rust (`fnv_bsa` + `dds`); for Bink
//!   (`.bik`) slide videos, optionally invokes host `ffmpeg` when present on
//!   `PATH` and otherwise falls back cleanly to a framed dark placeholder still
//!   without downloading or shelling out to external installers.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use emit::frm::{FrmDirection, FrmFrameSpec, FrmSpec, write_frm};
use quantize::{ALPHA_THRESHOLD, Dither, LAST_STATIC_INDEX, PaletteMap, oklab_from_rgb8};
use serde::{Deserialize, Serialize};
use vault_formats::{Dat2Archive, Palette, Vfs};

use crate::config::ConvertError;

/// Standard still slide dimensions (`640 × 480`).
pub const SLIDE_SIZE: [u16; 2] = [640, 480];
/// Optional horizontal desert-pan slide dimensions (`1280 × 480`).
pub const PAN_SLIDE_SIZE: [u16; 2] = [1280, 480];
/// Default premade portrait dimensions (`212 × 187`, monitor cutout size).
pub const DEFAULT_PORTRAIT_SIZE: [u16; 2] = [212, 187];
/// Retail Fallout 2 `combat.frm` / `stealth.frm` / `diplomat.frm` frame size.
pub const RETAIL_PORTRAIT_SIZE: [u16; 2] = [592, 260];
/// Exact byte length of a full Fallout 2 `.pal` file (`768 + 32,768`).
pub const PALETTE_BYTES: usize = 0x8300;
/// Fixed layer stems of the three character-selection premade portraits.
pub const PORTRAIT_STEMS: [&str; 3] = ["combat", "stealth", "diplomat"];

/// Candidate BSA texture paths (tried in order) for each premade archetype.
/// All entries exist in both Fallout 3 and Fallout: New Vegas base texture BSAs.
pub const PORTRAIT_TEXTURES: [(&str, &[&str]); 3] = [
    (
        "combat",
        &[
            r"textures\interface\icons\pipboyimages\perks\perk_commando.dds",
            r"textures\interface\icons\pipboyimages\perks\perk_gunslinger.dds",
        ],
    ),
    (
        "stealth",
        &[
            r"textures\interface\icons\pipboyimages\perks\perk_silent running.dds",
            r"textures\interface\icons\pipboyimages\perks\perk_infiltrator.dds",
        ],
    ),
    (
        "diplomat",
        &[
            r"textures\interface\icons\pipboyimages\perks\perk_scoundrel.dds",
            r"textures\interface\icons\pipboyimages\stats\stat_charisma.dds",
        ],
    ),
];

/// Warm amber-cream tint applied to monochrome white-on-alpha Pip-Boy line art
/// so portraits read clearly inside Fallout 2's selection monitor.
const PORTRAIT_TINT: [u8; 3] = [232, 204, 136];

/// One endgame slide entry in the shared manifest (`cache/sim/endgame-slides.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideEntry {
    /// Interface art stem (`1..=8` lowercase ASCII `a-z`, `0-9`, `_`, `-`).
    pub stem: String,
    /// Optional narration stem (`sound/speech/narrator/<narration>.acm`).
    #[serde(default)]
    pub narration: Option<String>,
    /// Optional source `INFO` form key (e.g. `falloutnv.esm:15baff`) used to
    /// resolve voice `.ogg` / `.lip` files from `*Voices*.bsa`.
    #[serde(default)]
    pub info: Option<String>,
    /// Optional source `.dds` path (relative to `Data/` or inside `*Textures*.bsa`).
    #[serde(default)]
    pub source_texture: Option<String>,
    /// Optional source video path (relative to `Data/`, e.g. `Video/B01.bik`).
    #[serde(default)]
    pub source_video: Option<String>,
    /// Optional explicit narrator voice file paths (when empty, resolved via
    /// [`VoiceSource::resolve_info`] from `info`).
    #[serde(default)]
    pub voice_files: Vec<String>,
    /// `0`: still (`640 × 480`); non-zero (`1` or `-1`): wide pan (`1280 × 480`).
    #[serde(default)]
    pub pan: i8,
}

/// A parsed list of endgame slides (`n4-slides.json`: either a JSON array or
/// `{ "slides": [...] }`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlidesManifest {
    pub slides: Vec<SlideEntry>,
}

impl SlidesManifest {
    /// Parses either a top-level JSON array of [`SlideEntry`] or an object
    /// with a `slides` field.
    pub fn from_json_str(text: &str) -> Result<Self, ConvertError> {
        let trimmed = text.trim_start();
        let slides = if trimmed.starts_with('[') {
            serde_json::from_str::<Vec<SlideEntry>>(text)
                .map_err(|e| fail(format!("slides manifest: {e}")))?
        } else {
            serde_json::from_str::<Self>(text)
                .map_err(|e| fail(format!("slides manifest: {e}")))?
                .slides
        };
        for entry in &slides {
            validate_stem(&entry.stem)?;
        }
        Ok(Self { slides })
    }
}

/// Summary of [`build_slides_into_layer`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlidesReport {
    pub from_texture: usize,
    pub from_video: usize,
    pub placeholders: usize,
    pub notes: Vec<String>,
}

/// Summary of [`build_premade_portraits_into_layer`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortraitsReport {
    pub from_texture: usize,
    pub fallback: usize,
    pub notes: Vec<String>,
}

fn fail(reason: impl Into<String>) -> ConvertError {
    ConvertError::stage("slides", reason.into())
}

/// Checks that `stem` obeys Fallout 2's 1..=8 lowercase ASCII table stem rule.
pub fn validate_stem(stem: &str) -> Result<(), ConvertError> {
    let ok = (1..=8).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !ok {
        return Err(fail(format!(
            "stem {stem:?} must be 1..=8 lowercase ASCII letters, digits, '_' or '-'"
        )));
    }
    Ok(())
}

/// Scales an RGBA8 image into `dst_w × dst_h` preserving aspect ratio, centred
/// over `background`. Downscales with exact area box averaging and upscales
/// with bilinear interpolation. Deterministic across platforms.
pub fn fit_rgba_aspect(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u16,
    dst_h: u16,
    background: [u8; 4],
) -> Result<Vec<u8>, ConvertError> {
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| fail("source image dimensions overflow"))?;
    if src_w == 0 || src_h == 0 || src.len() != expected {
        return Err(fail(format!(
            "invalid source RGBA buffer: {src_w}x{src_h} expects {expected} bytes, got {}",
            src.len()
        )));
    }
    let (dw, dh) = (usize::from(dst_w), usize::from(dst_h));
    if dw == 0 || dh == 0 {
        return Err(fail("target image dimensions must be non-zero"));
    }
    let scale = (dw as f64 / f64::from(src_w)).min(dh as f64 / f64::from(src_h));
    let fit_w = ((f64::from(src_w) * scale).round() as usize).clamp(1, dw);
    let fit_h = ((f64::from(src_h) * scale).round() as usize).clamp(1, dh);
    let ox = (dw - fit_w) / 2;
    let oy = (dh - fit_h) / 2;

    let mut out = vec![0u8; dw * dh * 4];
    for px in out.as_chunks_mut::<4>().0 {
        *px = background;
    }

    let sw = src_w as usize;
    let sh = src_h as usize;
    let down_x = sw > fit_w;
    let down_y = sh > fit_h;

    for y in 0..fit_h {
        let sy0 = y as f64 * sh as f64 / fit_h as f64;
        let sy1 = (y + 1) as f64 * sh as f64 / fit_h as f64;
        for x in 0..fit_w {
            let sx0 = x as f64 * sw as f64 / fit_w as f64;
            let sx1 = (x + 1) as f64 * sw as f64 / fit_w as f64;

            let sampled = if down_x || down_y {
                sample_box(src, sw, sh, sx0, sy0, sx1, sy1)
            } else {
                let cx = ((x as f64 + 0.5) * sw as f64 / fit_w as f64) - 0.5;
                let cy = ((y as f64 + 0.5) * sh as f64 / fit_h as f64) - 0.5;
                sample_bilinear(src, sw, sh, cx, cy)
            };

            let dst_idx = ((oy + y) * dw + (ox + x)) * 4;
            if background[3] == 255 && sampled[3] < 255 {
                let a = f64::from(sampled[3]) / 255.0;
                for c in 0..3 {
                    let blended = f64::from(sampled[c]) * a + f64::from(background[c]) * (1.0 - a);
                    out[dst_idx + c] = blended.round().clamp(0.0, 255.0) as u8;
                }
                out[dst_idx + 3] = 255;
            } else {
                out[dst_idx..dst_idx + 4].copy_from_slice(&sampled);
            }
        }
    }
    Ok(out)
}

fn sample_box(src: &[u8], sw: usize, sh: usize, x0: f64, y0: f64, x1: f64, y1: f64) -> [u8; 4] {
    let ix0 = (x0.floor() as isize).clamp(0, (sw - 1) as isize) as usize;
    let iy0 = (y0.floor() as isize).clamp(0, (sh - 1) as isize) as usize;
    let ix1 = ((x1.ceil() as isize) - 1).clamp(ix0 as isize, (sw - 1) as isize) as usize;
    let iy1 = ((y1.ceil() as isize) - 1).clamp(iy0 as isize, (sh - 1) as isize) as usize;

    let mut sum_rgb = [0.0f64; 3];
    let mut sum_a = 0.0f64;
    let mut w_rgb = 0.0f64;
    let mut w_total = 0.0f64;

    for sy in iy0..=iy1 {
        let wy = ((sy as f64 + 1.0).min(y1) - (sy as f64).max(y0)).max(0.0);
        if wy == 0.0 {
            continue;
        }
        for sx in ix0..=ix1 {
            let wx = ((sx as f64 + 1.0).min(x1) - (sx as f64).max(x0)).max(0.0);
            let w = wx * wy;
            if w == 0.0 {
                continue;
            }
            let at = (sy * sw + sx) * 4;
            let a = f64::from(src[at + 3]);
            sum_a += a * w;
            w_total += w;
            let wa = w * a;
            for c in 0..3 {
                sum_rgb[c] += f64::from(src[at + c]) * wa;
            }
            w_rgb += wa;
        }
    }
    if w_total <= 0.0 {
        return [0, 0, 0, 0];
    }
    let a = (sum_a / w_total).round().clamp(0.0, 255.0) as u8;
    if w_rgb <= 0.0 {
        return [0, 0, 0, a];
    }
    [
        (sum_rgb[0] / w_rgb).round().clamp(0.0, 255.0) as u8,
        (sum_rgb[1] / w_rgb).round().clamp(0.0, 255.0) as u8,
        (sum_rgb[2] / w_rgb).round().clamp(0.0, 255.0) as u8,
        a,
    ]
}

fn sample_bilinear(src: &[u8], sw: usize, sh: usize, x: f64, y: f64) -> [u8; 4] {
    let cx = x.clamp(0.0, (sw - 1) as f64);
    let cy = y.clamp(0.0, (sh - 1) as f64);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(sw - 1);
    let y1 = (y0 + 1).min(sh - 1);
    let fx = cx - x0 as f64;
    let fy = cy - y0 as f64;

    let corners = [
        ((y0 * sw + x0) * 4, (1.0 - fx) * (1.0 - fy)),
        ((y0 * sw + x1) * 4, fx * (1.0 - fy)),
        ((y1 * sw + x0) * 4, (1.0 - fx) * fy),
        ((y1 * sw + x1) * 4, fx * fy),
    ];
    let mut rgb = [0.0f64; 3];
    let mut a_sum = 0.0f64;
    let mut w_rgb = 0.0f64;
    for (at, w) in corners {
        let a = f64::from(src[at + 3]);
        a_sum += a * w;
        let wa = w * a;
        for c in 0..3 {
            rgb[c] += f64::from(src[at + c]) * wa;
        }
        w_rgb += wa;
    }
    let a = a_sum.round().clamp(0.0, 255.0) as u8;
    if w_rgb <= 0.0 {
        return [0, 0, 0, a];
    }
    [
        (rgb[0] / w_rgb).round().clamp(0.0, 255.0) as u8,
        (rgb[1] / w_rgb).round().clamp(0.0, 255.0) as u8,
        (rgb[2] / w_rgb).round().clamp(0.0, 255.0) as u8,
        a,
    ]
}

#[derive(Clone, Copy)]
struct ColorBin {
    rgb6: [u8; 3],
    lab: [f64; 3],
    count: u64,
}

/// Builds a deterministic custom `0x8300`-byte Fallout 2 `.pal` file tailored
/// to `rgba` using Oklab median-cut across static indices `1..=228`.
///
/// - Index `0`: `[0, 0, 0]` (FRM transparent key).
/// - Index `1`: `[0, 0, 0]` (opaque pure black for letterbox bars and shadows).
/// - Indices `2..=228`: up to `227` Oklab median-cut colours from `rgba`.
/// - Indices `229..=254`: `[64, 64, 64]` (unmapped so animated cycling ranges
///   are never emitted).
/// - Index `255`: `[63, 63, 63]` (pure white).
pub fn build_slide_palette(rgba: &[u8]) -> Result<(Vec<u8>, Palette, PaletteMap), ConvertError> {
    let mut hist: BTreeMap<[u8; 3], u64> = BTreeMap::new();
    for px in rgba.as_chunks::<4>().0 {
        if px[3] < ALPHA_THRESHOLD {
            continue;
        }
        let rgb6 = [px[0] >> 2, px[1] >> 2, px[2] >> 2];
        // Pure black is already pinned at index 1.
        if rgb6 == [0, 0, 0] {
            continue;
        }
        *hist.entry(rgb6).or_insert(0) += 1;
    }

    let bins: Vec<ColorBin> = hist
        .into_iter()
        .map(|(rgb6, count)| {
            let rgb8 = rgb6.map(|c| c.saturating_mul(4));
            ColorBin {
                rgb6,
                lab: oklab_from_rgb8(rgb8),
                count,
            }
        })
        .collect();

    let max_slots = usize::from(LAST_STATIC_INDEX) - 1; // indices 2..=228 (227 slots)
    let chosen = median_cut_oklab(bins, max_slots);

    let mut triples = [[0u8; 3]; 256];
    triples[0] = [0, 0, 0];
    triples[1] = [0, 0, 0];
    for (k, rgb6) in chosen.iter().enumerate() {
        triples[2 + k] = *rgb6;
    }
    // Fill any leftover static slots with a smooth grey ramp so every static
    // index 1..=228 is a valid 6-bit triple.
    let leftover = max_slots.saturating_sub(chosen.len());
    for k in 0..leftover {
        let level = ((k + 1) * 63 / (leftover + 1).max(1)).clamp(1, 63) as u8;
        triples[2 + chosen.len() + k] = [level; 3];
    }
    for triple in &mut triples[229..=254] {
        *triple = [64, 64, 64];
    }
    triples[255] = [63, 63, 63];

    let mut bytes = Vec::with_capacity(PALETTE_BYTES);
    for triple in &triples {
        bytes.extend_from_slice(triple);
    }
    // Build the 32,768-byte RGB555 lookup table over static indices 1..=228.
    let candidates: Vec<(u8, [i32; 3])> = (1..=LAST_STATIC_INDEX)
        .map(|i| (i, triples[usize::from(i)].map(i32::from)))
        .collect();
    for key in 0..32768usize {
        let target = [(key >> 10) & 31, (key >> 5) & 31, key & 31].map(|c| (2 * c) as i32);
        let mut best_d = i32::MAX;
        let mut best_i = 1u8;
        for &(idx, rgb) in &candidates {
            let dr = rgb[0] - target[0];
            let dg = rgb[1] - target[1];
            let db = rgb[2] - target[2];
            let d = dr * dr + dg * dg + db * db;
            if d < best_d {
                best_d = d;
                best_i = idx;
                if d == 0 {
                    break;
                }
            }
        }
        bytes.push(best_i);
    }

    let palette = Palette::parse(&bytes).map_err(|e| fail(format!("custom palette: {e}")))?;
    let map = PaletteMap::try_new(&palette)
        .and_then(|m| m.capped(LAST_STATIC_INDEX))
        .map_err(|e| fail(format!("palette map: {e}")))?;
    Ok((bytes, palette, map))
}

fn median_cut_oklab(bins: Vec<ColorBin>, target_boxes: usize) -> Vec<[u8; 3]> {
    if bins.is_empty() || target_boxes == 0 {
        return Vec::new();
    }
    if bins.len() <= target_boxes {
        return bins.into_iter().map(|b| b.rgb6).collect();
    }

    struct ColorBox {
        bins: Vec<ColorBin>,
        total: u64,
        span: [f64; 3],
        widest_axis: usize,
        score: f64,
    }

    fn make_box(bins: Vec<ColorBin>) -> ColorBox {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut total = 0u64;
        for b in &bins {
            total += b.count;
            for c in 0..3 {
                lo[c] = lo[c].min(b.lab[c]);
                hi[c] = hi[c].max(b.lab[c]);
            }
        }
        let span = [
            (hi[0] - lo[0]).max(0.0),
            (hi[1] - lo[1]).max(0.0),
            (hi[2] - lo[2]).max(0.0),
        ];
        // Weight chroma slightly higher so subtle hue ramps stay separated.
        let weighted = [span[0], span[1] * 1.25, span[2] * 1.25];
        let mut widest_axis = 0usize;
        if weighted[1] > weighted[widest_axis] {
            widest_axis = 1;
        }
        if weighted[2] > weighted[widest_axis] {
            widest_axis = 2;
        }
        let score = if bins.len() <= 1 {
            0.0
        } else {
            weighted[widest_axis] * (total as f64).sqrt()
        };
        ColorBox {
            bins,
            total,
            span,
            widest_axis,
            score,
        }
    }

    let mut boxes = vec![make_box(bins)];
    while boxes.len() < target_boxes {
        let Some((best_idx, _)) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.bins.len() > 1 && b.score > 0.0)
            .max_by(|(ia, a), (ib, b)| {
                a.score
                    .total_cmp(&b.score)
                    .then_with(|| a.total.cmp(&b.total))
                    .then_with(|| ib.cmp(ia))
            })
        else {
            break;
        };
        let mut chosen = boxes.swap_remove(best_idx);
        let axis = chosen.widest_axis;
        let _ = chosen.span;
        chosen.bins.sort_by(|a, b| {
            a.lab[axis]
                .total_cmp(&b.lab[axis])
                .then_with(|| a.rgb6.cmp(&b.rgb6))
        });
        let half = chosen.total / 2;
        let mut acc = 0u64;
        let mut split = 1usize;
        for (i, b) in chosen.bins.iter().enumerate() {
            acc += b.count;
            if acc >= half && i + 1 < chosen.bins.len() {
                split = (i + 1).max(1);
                break;
            }
        }
        let right = chosen.bins.split_off(split);
        boxes.push(make_box(chosen.bins));
        boxes.push(make_box(right));
    }

    let mut out: Vec<[u8; 3]> = boxes
        .into_iter()
        .map(|b| {
            let mut sum = [0.0f64; 3];
            let mut w = 0.0f64;
            for bin in &b.bins {
                let c = bin.count as f64;
                w += c;
                for ch in 0..3 {
                    sum[ch] += f64::from(bin.rgb6[ch]) * c;
                }
            }
            if w <= 0.0 {
                [0, 0, 0]
            } else {
                [
                    (sum[0] / w).round().clamp(0.0, 63.0) as u8,
                    (sum[1] / w).round().clamp(0.0, 63.0) as u8,
                    (sum[2] / w).round().clamp(0.0, 63.0) as u8,
                ]
            }
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Aspect-fits `rgba` to `target` (`640 × 480` or `1280 × 480`) over opaque
/// black letterbox bars, builds a tailored `0x8300`-byte `.pal`, quantizes
/// with ordered dithering, and returns `(frm_bytes, pal_bytes)`.
pub fn encode_slide_frm_and_pal(
    rgba: &[u8],
    width: u32,
    height: u32,
    target: [u16; 2],
) -> Result<(Vec<u8>, Vec<u8>), ConvertError> {
    let fitted = fit_rgba_aspect(rgba, width, height, target[0], target[1], [0, 0, 0, 255])?;
    let (pal_bytes, _palette, map) = build_slide_palette(&fitted)?;
    let indexed = quantize::quantize(
        &fitted,
        u32::from(target[0]),
        u32::from(target[1]),
        &map,
        Dither::ordered(),
    )
    .map_err(|e| fail(format!("quantize slide: {e}")))?;
    let frm_bytes = write_single_frame_frm(target[0], target[1], indexed)?;
    Ok((frm_bytes, pal_bytes))
}

/// Encodes one premade character portrait `.frm` quantized to the game's
/// `color.pal` (`palette_map` should be capped to [`LAST_STATIC_INDEX`]), with
/// transparent index `0` outside the figure.
pub fn encode_portrait_frm(
    rgba: &[u8],
    width: u32,
    height: u32,
    target: [u16; 2],
    palette_map: &PaletteMap,
) -> Result<Vec<u8>, ConvertError> {
    let tinted = tint_if_monochrome(rgba);
    // Keep a small transparent margin around the icon so it sits cleanly inside
    // the selection screen's monitor bezel.
    let pad_x = (usize::from(target[0]) / 16).min(12) as u16;
    let pad_y = (usize::from(target[1]) / 16).min(12) as u16;
    let inner_w = target[0].saturating_sub(pad_x * 2).max(1);
    let inner_h = target[1].saturating_sub(pad_y * 2).max(1);
    let inner = fit_rgba_aspect(&tinted, width, height, inner_w, inner_h, [0, 0, 0, 0])?;

    let (tw, th) = (usize::from(target[0]), usize::from(target[1]));
    let (iw, ih) = (usize::from(inner_w), usize::from(inner_h));
    let mut canvas = vec![0u8; tw * th * 4];
    let ox = (tw - iw) / 2;
    let oy = (th - ih) / 2;
    for y in 0..ih {
        let src_row = y * iw * 4;
        let dst_row = ((oy + y) * tw + ox) * 4;
        canvas[dst_row..dst_row + iw * 4].copy_from_slice(&inner[src_row..src_row + iw * 4]);
    }
    let indexed = quantize::quantize(
        &canvas,
        u32::from(target[0]),
        u32::from(target[1]),
        palette_map,
        Dither::None,
    )
    .map_err(|e| fail(format!("quantize portrait: {e}")))?;
    write_single_frame_frm(target[0], target[1], indexed)
}

/// If an icon's visible pixels are monochrome grey/white (like Pip-Boy line
/// art), multiplies them by [`PORTRAIT_TINT`] while keeping alpha intact.
fn tint_if_monochrome(rgba: &[u8]) -> Vec<u8> {
    let mut visible = 0usize;
    let mut chroma_pixels = 0usize;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] < ALPHA_THRESHOLD {
            continue;
        }
        visible += 1;
        let max_c = px[0].max(px[1]).max(px[2]);
        let min_c = px[0].min(px[1]).min(px[2]);
        if max_c - min_c > 18 {
            chroma_pixels += 1;
        }
    }
    if visible == 0 || chroma_pixels * 10 > visible {
        return rgba.to_vec();
    }
    let mut out = rgba.to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        for c in 0..3 {
            px[c] = ((u16::from(px[c]) * u16::from(PORTRAIT_TINT[c])) / 255) as u8;
        }
    }
    out
}

fn write_single_frame_frm(
    width: u16,
    height: u16,
    pixels: Vec<u8>,
) -> Result<Vec<u8>, ConvertError> {
    write_frm(&FrmSpec {
        fps: 0,
        action_frame: 0,
        directions: vec![FrmDirection {
            shift: [0, 0],
            frames: vec![FrmFrameSpec {
                width,
                height,
                displacement: [0, 0],
                pixels,
            }],
        }],
    })
    .map_err(|e| fail(format!("write frm: {e}")))
}

/// Generates a clean deterministic framed dark sepia still (`target[0] × target[1]`)
/// with subtle CRT scanlines and a bevelled border (no text or prose) for use
/// when a Bink slide video cannot be decoded on a host without `ffmpeg`.
pub fn placeholder_slide_rgba(target: [u16; 2]) -> Vec<u8> {
    let (w, h) = (usize::from(target[0]), usize::from(target[1]));
    let mut rgba = vec![0u8; w * h * 4];
    let cx = w as f64 * 0.5;
    let cy = h as f64 * 0.5;
    let bx = (w / 16).max(8);
    let by = (h / 12).max(8);

    for y in 0..h {
        let dy = (y as f64 - cy) / cy.max(1.0);
        let scan = if y % 3 == 0 { 0.88 } else { 1.0 };
        for x in 0..w {
            let dx = (x as f64 - cx) / cx.max(1.0);
            let radial = (1.0 - 0.55 * (dx * dx + dy * dy)).clamp(0.18, 1.0);
            let on_outer = (x == bx || x + 1 + bx == w) && (by..h.saturating_sub(by)).contains(&y)
                || (y == by || y + 1 + by == h) && (bx..w.saturating_sub(bx)).contains(&x);
            let on_inner = (x == bx + 4 || x + 5 + bx == w)
                && (by + 4..h.saturating_sub(by + 4)).contains(&y)
                || (y == by + 4 || y + 5 + by == h)
                    && (bx + 4..w.saturating_sub(bx + 4)).contains(&x);
            let (r, g, b) = if on_outer {
                (148.0, 120.0, 72.0)
            } else if on_inner {
                (84.0, 68.0, 40.0)
            } else {
                (
                    38.0 * radial * scan,
                    31.0 * radial * scan,
                    22.0 * radial * scan,
                )
            };
            let at = (y * w + x) * 4;
            rgba[at] = r.round().clamp(0.0, 255.0) as u8;
            rgba[at + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[at + 2] = b.round().clamp(0.0, 255.0) as u8;
            rgba[at + 3] = 255;
        }
    }
    rgba
}

/// Generates a deterministic silhouette bust fallback for a premade archetype
/// (`0` = combat, `1` = stealth, `2` = diplomat) when no source texture archive
/// is available (for example in synthetic tests).
pub fn fallback_portrait_rgba(archetype: usize, target: [u16; 2]) -> Vec<u8> {
    let (w, h) = (usize::from(target[0]), usize::from(target[1]));
    let mut rgba = vec![0u8; w * h * 4];
    let tone: [u8; 3] = match archetype % 3 {
        0 => [216, 172, 108],
        1 => [140, 188, 132],
        _ => [180, 196, 212],
    };
    let cx = w as f64 * 0.5;
    let head_cy = h as f64 * 0.34;
    let head_r = (w.min(h) as f64) * 0.19;
    let shoulder_cy = h as f64 * 0.86;
    let shoulder_rx = w as f64 * 0.34;
    let shoulder_ry = h as f64 * 0.34;

    for y in 0..h {
        for x in 0..w {
            let dx = x as f64 - cx;
            let in_head = (dx * dx + (y as f64 - head_cy).powi(2)) <= head_r * head_r;
            let in_torso = (dx / shoulder_rx).powi(2)
                + ((y as f64 - shoulder_cy) / shoulder_ry).powi(2)
                <= 1.0
                && y as f64 >= h as f64 * 0.52;
            if in_head || in_torso {
                let shade = (1.0 - (dx.abs() / (w as f64 * 0.6))).clamp(0.55, 1.0);
                let at = (y * w + x) * 4;
                rgba[at] = (f64::from(tone[0]) * shade).round() as u8;
                rgba[at + 1] = (f64::from(tone[1]) * shade).round() as u8;
                rgba[at + 2] = (f64::from(tone[2]) * shade).round() as u8;
                rgba[at + 3] = 255;
            }
        }
    }
    rgba
}

/// Optional host `ffmpeg` frame extractor for Bink (`.bik`) videos. Returns
/// `Ok(None)` when `ffmpeg` is not installed on `PATH` or fails to decode.
pub fn extract_bik_frame_rgba(video_path: &Path, target: [u16; 2]) -> Option<Vec<u8>> {
    if !video_path.is_file() {
        return None;
    }
    let expected = usize::from(target[0]) * usize::from(target[1]) * 4;
    let filter = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2:black",
        target[0], target[1], target[0], target[1]
    );
    for seek in ["1.0", "0.0"] {
        let output = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-ss", seek, "-i"])
            .arg(video_path)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &filter,
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-",
            ])
            .output()
            .ok()?;
        if output.status.success() && output.stdout.len() == expected {
            return Some(output.stdout);
        }
    }
    None
}

/// Read-only lookup over a game `Data/` directory and its `*Textures*.bsa`
/// archives for decoding `.dds` textures in pure Rust.
pub struct TextureSource {
    data_dir: PathBuf,
    archives: Vec<fnv_bsa::BsaArchive>,
}

impl TextureSource {
    /// Opens every `*Textures*.bsa` file found directly under `data_dir` in
    /// sorted order. Missing or unreadable non-texture BSAs are ignored.
    pub fn open(data_dir: &Path) -> Result<Self, ConvertError> {
        let mut bsa_paths = Vec::new();
        if let Ok(entries) = std::fs::read_dir(data_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".bsa") && lower.contains("texture") {
                        bsa_paths.push(path);
                    }
                }
            }
        }
        bsa_paths.sort();
        let mut archives = Vec::with_capacity(bsa_paths.len());
        for path in bsa_paths {
            let archive = fnv_bsa::BsaArchive::open(&path)
                .map_err(|e| fail(format!("open {}: {e}", path.display())))?;
            archives.push(archive);
        }
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            archives,
        })
    }

    /// Reads raw bytes for `rel_path` (either `/` or `\` separated) from loose
    /// files under `data_dir` first, then from the opened texture BSAs.
    pub fn read_bytes(&self, rel_path: &str) -> Result<Option<Vec<u8>>, ConvertError> {
        let loose = self
            .data_dir
            .join(rel_path.replace('\\', std::path::MAIN_SEPARATOR_STR));
        if loose.is_file() {
            return std::fs::read(&loose)
                .map(Some)
                .map_err(|e| fail(format!("read {}: {e}", loose.display())));
        }
        let bsa_key = rel_path.replace('/', "\\").to_ascii_lowercase();
        for archive in &self.archives {
            if let Some(entry) = archive.find(&bsa_key) {
                let bytes = archive
                    .read(entry)
                    .map_err(|e| fail(format!("read {bsa_key} from BSA: {e}")))?;
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    /// Reads and decodes a `.dds` texture to RGBA8.
    pub fn decode_dds(&self, rel_path: &str) -> Result<Option<dds::Image>, ConvertError> {
        let Some(bytes) = self.read_bytes(rel_path)? else {
            return Ok(None);
        };
        let image = dds::decode(&bytes).map_err(|e| fail(format!("decode {rel_path}: {e}")))?;
        Ok(Some(image))
    }

    /// Resolves a loose video path under `data_dir`, matching every path
    /// segment case-insensitively on disk (so `Video/b02.bik` and
    /// `video/b02.bik` both find `Data/Video/B02.bik`).
    pub fn find_video(&self, rel_path: &str) -> Option<PathBuf> {
        let direct = self
            .data_dir
            .join(rel_path.replace('\\', std::path::MAIN_SEPARATOR_STR));
        if direct.is_file() {
            return Some(direct);
        }
        find_rel_path_ci(&self.data_dir, rel_path).filter(|p| p.is_file())
    }

    /// Returns sorted deduplicated BSA entry paths matching `predicate`.
    pub fn matching_archive_paths(&self, predicate: impl Fn(&str) -> bool) -> Vec<String> {
        let mut matches = std::collections::BTreeSet::new();
        for archive in &self.archives {
            for entry in archive.entries() {
                if predicate(&entry.path) {
                    matches.insert(entry.path.clone());
                }
            }
        }
        matches.into_iter().collect()
    }
}

/// One resolved dialogue voice clip under `sound/voice/<plugin>/<voice_type>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceClip {
    /// Lowercase voice-type folder name (e.g. `maleuniquenarrator`).
    pub voice_type: String,
    /// Numeric response index (`1`, `2`, ...) parsed from `..._<8hex>_<idx>.ogg`.
    pub response_index: u32,
    /// Canonical slash-separated relative path (`sound/voice/.../*.ogg`).
    pub ogg_path: String,
    /// Canonical slash-separated paired `.lip` path when present alongside `.ogg`.
    pub lip_path: Option<String>,
}

/// Read-only index over loose `Data/Sound/Voice/` and `*Voices*.bsa` (plus
/// `<DLC> - Main.bsa`) archives for resolving `INFO` form keys (`<plugin>:<hex>`)
/// to voice `.ogg` and `.lip` files.
pub struct VoiceSource {
    data_dir: PathBuf,
    archives: Vec<fnv_bsa::BsaArchive>,
    index: BTreeMap<(String, u32), Vec<VoiceClip>>,
}

impl VoiceSource {
    /// Opens every `*Voices*.bsa` and `* - Main.bsa` archive under `data_dir`
    /// plus any loose `Sound/Voice/` tree, indexing all `.ogg` clips by
    /// `(plugin_lower, local_form_id_24bit)`.
    pub fn open(data_dir: &Path) -> Result<Self, ConvertError> {
        let mut bsa_paths = Vec::new();
        if let Ok(entries) = std::fs::read_dir(data_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".bsa")
                        && (lower.contains("voices") || lower.ends_with(" - main.bsa"))
                    {
                        bsa_paths.push(path);
                    }
                }
            }
        }
        bsa_paths.sort();

        let mut archives = Vec::with_capacity(bsa_paths.len());
        let mut ogg_paths: BTreeSet<String> = BTreeSet::new();
        let mut lip_paths: BTreeSet<String> = BTreeSet::new();

        for path in bsa_paths {
            let archive = fnv_bsa::BsaArchive::open(&path)
                .map_err(|e| fail(format!("open {}: {e}", path.display())))?;
            for entry in archive.entries() {
                let norm = entry.path.replace('\\', "/").to_ascii_lowercase();
                if !norm.starts_with("sound/voice/") {
                    continue;
                }
                if norm.ends_with(".ogg") {
                    ogg_paths.insert(norm);
                } else if norm.ends_with(".lip") {
                    lip_paths.insert(norm);
                }
            }
            archives.push(archive);
        }

        if let Some(voice_dir) = find_rel_path_ci(data_dir, "sound/voice")
            && voice_dir.is_dir()
        {
            collect_loose_voice_paths(&voice_dir, "sound/voice", &mut ogg_paths, &mut lip_paths);
        }

        let mut index: BTreeMap<(String, u32), Vec<VoiceClip>> = BTreeMap::new();
        for ogg_path in ogg_paths {
            let Some((plugin, voice_type, form_id, response_index)) =
                parse_voice_ogg_path(&ogg_path)
            else {
                continue;
            };
            let lip_candidate = format!("{}.lip", &ogg_path[..ogg_path.len() - 4]);
            let lip_path = lip_paths.contains(&lip_candidate).then_some(lip_candidate);
            index.entry((plugin, form_id)).or_default().push(VoiceClip {
                voice_type,
                response_index,
                ogg_path,
                lip_path,
            });
        }

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            archives,
            index,
        })
    }

    /// Root `Data/` directory opened by this voice source.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Number of opened voice-bearing BSA archives.
    pub fn archive_count(&self) -> usize {
        self.archives.len()
    }

    /// Number of indexed `(plugin, form_id)` keys.
    pub fn indexed_forms(&self) -> usize {
        self.index.len()
    }

    /// Iterates indexed `(plugin_lower, local_form_id_24bit)` keys in sorted order.
    pub fn indexed_keys(&self) -> impl Iterator<Item = (&str, u32)> {
        self.index.keys().map(|(p, id)| (p.as_str(), *id))
    }

    /// Returns every indexed clip across all `VTYP` folders for an `INFO` form
    /// key (e.g. `falloutnv.esm:15baff`), sorted by `(voice_type,
    /// response_index, ogg_path)`.
    pub fn all_clips_for_info(&self, info_form_key: &str) -> Vec<VoiceClip> {
        let Some((plugin, hex)) = info_form_key.split_once(':') else {
            return Vec::new();
        };
        let clean_hex = hex
            .trim()
            .strip_prefix("0x")
            .or_else(|| hex.trim().strip_prefix("0X"))
            .unwrap_or(hex.trim());
        let Ok(raw_id) = u32::from_str_radix(clean_hex, 16) else {
            return Vec::new();
        };
        let key = (plugin.trim().to_ascii_lowercase(), raw_id & 0x00ff_ffff);
        let Some(cands) = self.index.get(&key) else {
            return Vec::new();
        };
        let mut clips = cands.clone();
        clips.sort_by(|a, b| {
            a.voice_type
                .cmp(&b.voice_type)
                .then_with(|| a.response_index.cmp(&b.response_index))
                .then_with(|| a.ogg_path.cmp(&b.ogg_path))
        });
        clips.dedup_by(|a, b| a.ogg_path == b.ogg_path);
        clips
    }

    /// Resolves an `INFO` form key (e.g. `falloutnv.esm:15baff`) to its ordered
    /// `.ogg` response clips.
    ///
    /// Folder precedence when an `INFO` line exists under multiple voice types:
    /// 1. `preferred_voice_type` (case-insensitive exact match),
    /// 2. any folder whose name contains `"narrator"` when `prefer_narrator` is true,
    /// 3. lexicographically first folder.
    pub fn resolve_info(
        &self,
        info_form_key: &str,
        preferred_voice_type: Option<&str>,
        prefer_narrator: bool,
    ) -> Vec<VoiceClip> {
        let Some((plugin, hex)) = info_form_key.split_once(':') else {
            return Vec::new();
        };
        let clean_hex = hex
            .trim()
            .strip_prefix("0x")
            .or_else(|| hex.trim().strip_prefix("0X"))
            .unwrap_or(hex.trim());
        let Ok(raw_id) = u32::from_str_radix(clean_hex, 16) else {
            return Vec::new();
        };
        let key = (plugin.trim().to_ascii_lowercase(), raw_id & 0x00ff_ffff);
        let Some(cands) = self.index.get(&key) else {
            return Vec::new();
        };

        let mut by_folder: BTreeMap<&str, Vec<&VoiceClip>> = BTreeMap::new();
        for clip in cands {
            by_folder
                .entry(clip.voice_type.as_str())
                .or_default()
                .push(clip);
        }

        let preferred_lower = preferred_voice_type.map(str::to_ascii_lowercase);
        let chosen_folder = preferred_lower
            .as_deref()
            .and_then(|want| by_folder.keys().copied().find(|k| *k == want))
            .or_else(|| {
                if prefer_narrator {
                    by_folder.keys().copied().find(|k| k.contains("narrator"))
                } else {
                    None
                }
            })
            .or_else(|| by_folder.keys().copied().next());

        let Some(folder) = chosen_folder else {
            return Vec::new();
        };
        let mut clips: Vec<VoiceClip> = by_folder[folder].iter().map(|c| (*c).clone()).collect();
        clips.sort_by(|a, b| {
            a.response_index
                .cmp(&b.response_index)
                .then_with(|| a.ogg_path.cmp(&b.ogg_path))
        });
        clips.dedup_by(|a, b| a.ogg_path == b.ogg_path);
        clips
    }

    /// Reads raw `.ogg` bytes for `clip` from loose disk first, then from the
    /// opened voice BSAs.
    pub fn read_ogg(&self, clip: &VoiceClip) -> Result<Vec<u8>, ConvertError> {
        self.read_voice_path(&clip.ogg_path)?
            .ok_or_else(|| fail(format!("voice clip missing: {}", clip.ogg_path)))
    }

    /// Reads raw bytes for a voice path (`sound/voice/...`) from loose disk
    /// first, then from the opened BSAs.
    pub fn read_voice_path(&self, rel_path: &str) -> Result<Option<Vec<u8>>, ConvertError> {
        if let Some(loose) = find_rel_path_ci(&self.data_dir, rel_path).filter(|p| p.is_file()) {
            return std::fs::read(&loose)
                .map(Some)
                .map_err(|e| fail(format!("read {}: {e}", loose.display())));
        }
        let bsa_key = rel_path.replace('/', "\\").to_ascii_lowercase();
        for archive in &self.archives {
            if let Some(entry) = archive.find(&bsa_key) {
                let bytes = archive
                    .read(entry)
                    .map_err(|e| fail(format!("read {bsa_key} from voice BSA: {e}")))?;
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

fn collect_loose_voice_paths(
    dir: &Path,
    prefix: &str,
    ogg_paths: &mut BTreeSet<String>,
    lip_paths: &mut BTreeSet<String>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let rel = format!("{prefix}/{lower}");
        if path.is_dir() {
            collect_loose_voice_paths(&path, &rel, ogg_paths, lip_paths);
        } else if lower.ends_with(".ogg") {
            ogg_paths.insert(rel);
        } else if lower.ends_with(".lip") {
            lip_paths.insert(rel);
        }
    }
}

fn parse_voice_ogg_path(norm: &str) -> Option<(String, String, u32, u32)> {
    let mut parts = norm.split('/');
    if parts.next()? != "sound" || parts.next()? != "voice" {
        return None;
    }
    let plugin = parts.next()?.to_owned();
    let voice_type = parts.next()?.to_owned();
    let file = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let stem = file.strip_suffix(".ogg")?;
    let (before_idx, idx_str) = stem.rsplit_once('_')?;
    let response_index = idx_str.parse::<u32>().ok()?;
    let (_, hex_str) = before_idx.rsplit_once('_')?;
    if hex_str.len() != 8 || !hex_str.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let form_id = u32::from_str_radix(hex_str, 16).ok()? & 0x00ff_ffff;
    Some((plugin, voice_type, form_id, response_index))
}

fn find_rel_path_ci(base: &Path, rel_path: &str) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for seg in rel_path.replace('\\', "/").split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        let exact = cur.join(seg);
        if exact.exists() {
            cur = exact;
            continue;
        }
        let mut found = None;
        let entries = std::fs::read_dir(&cur).ok()?;
        let mut matches: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(seg))
            })
            .map(|e| e.path())
            .collect();
        matches.sort();
        if let Some(first) = matches.into_iter().next() {
            found = Some(first);
        }
        cur = found?;
    }
    Some(cur)
}

/// Converts every slide in `manifest` into `art/intrface/<stem>.frm` and
/// `art/intrface/<stem>.pal` bytes keyed by canonical layer-relative path.
///
/// Repeated stems in `manifest` are deduplicated: once a stem has been encoded
/// from a real texture or video, later entries with the same stem are skipped.
/// If an earlier entry fell back to a placeholder and a later entry carries a
/// decodable source, the placeholder is upgraded cleanly.
pub fn build_slides_files(
    source: &TextureSource,
    manifest: &SlidesManifest,
) -> Result<(BTreeMap<String, Vec<u8>>, SlidesReport), ConvertError> {
    let mut files = BTreeMap::new();
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    let mut report = SlidesReport::default();
    for entry in &manifest.slides {
        validate_stem(&entry.stem)?;
        if seen.get(&entry.stem) == Some(&true) {
            continue;
        }
        let target = if entry.pan != 0 {
            PAN_SLIDE_SIZE
        } else {
            SLIDE_SIZE
        };
        let decoded = if let Some(tex) = entry.source_texture.as_deref()
            && let Some(img) = source.decode_dds(tex)?
        {
            Some((
                true,
                encode_slide_frm_and_pal(&img.rgba, img.width, img.height, target)?,
                true,
            ))
        } else if let Some(vid) = entry.source_video.as_deref()
            && let Some(path) = source.find_video(vid)
            && let Some(rgba) = extract_bik_frame_rgba(&path, target)
        {
            Some((
                false,
                encode_slide_frm_and_pal(
                    &rgba,
                    u32::from(target[0]),
                    u32::from(target[1]),
                    target,
                )?,
                true,
            ))
        } else {
            None
        };

        let (frm, pal, is_real) = match decoded {
            Some((from_tex, pair, _)) => {
                if seen.get(&entry.stem) == Some(&false) {
                    report.placeholders = report.placeholders.saturating_sub(1);
                }
                if from_tex {
                    report.from_texture += 1;
                } else {
                    report.from_video += 1;
                }
                (pair.0, pair.1, true)
            }
            None => {
                if seen.contains_key(&entry.stem) {
                    continue;
                }
                report.placeholders += 1;
                let reason = if entry.source_video.is_some() {
                    "Bink decoder (ffmpeg) unavailable; wrote framed placeholder still"
                } else {
                    "source texture missing; wrote framed placeholder still"
                };
                report.notes.push(format!("{}: {reason}", entry.stem));
                let rgba = placeholder_slide_rgba(target);
                let (frm, pal) = encode_slide_frm_and_pal(
                    &rgba,
                    u32::from(target[0]),
                    u32::from(target[1]),
                    target,
                )?;
                (frm, pal, false)
            }
        };

        seen.insert(entry.stem.clone(), is_real);
        files.insert(format!("art/intrface/{}.frm", entry.stem), frm);
        files.insert(format!("art/intrface/{}.pal", entry.stem), pal);
    }
    Ok((files, report))
}

/// Converts every slide in `manifest` into `art/intrface/<stem>.frm` and
/// `art/intrface/<stem>.pal` inside `layer`.
pub fn build_slides_into_layer(
    source: &TextureSource,
    manifest: &SlidesManifest,
    layer: &mut emit::ModLayer,
) -> Result<SlidesReport, ConvertError> {
    let (files, report) = build_slides_files(source, manifest)?;
    for (rel, bytes) in files {
        layer
            .insert(&rel, bytes)
            .map_err(|e| fail(format!("insert {rel}: {e}")))?;
    }
    Ok(report)
}

/// Converts every slide in `manifest` and writes each `art/intrface/<stem>.frm`
/// and `.pal` directly under `mod_dir`.
pub fn build_slides_into_dir(
    source: &TextureSource,
    manifest: &SlidesManifest,
    mod_dir: &Path,
) -> Result<SlidesReport, ConvertError> {
    let (files, report) = build_slides_files(source, manifest)?;
    write_files_into_dir(mod_dir, &files)?;
    Ok(report)
}

/// Renders the three premade character-selection portraits
/// (`art/intrface/{combat,stealth,diplomat}.frm`) as a map of layer-relative
/// paths to `.frm` bytes, using the game's `color.pal` (`palette_map` capped to
/// static indices `1..=228`).
pub fn build_premade_portraits_files(
    source: Option<&TextureSource>,
    palette_map: &PaletteMap,
    size: [u16; 2],
) -> Result<(BTreeMap<String, Vec<u8>>, PortraitsReport), ConvertError> {
    let static_map = palette_map
        .capped(LAST_STATIC_INDEX)
        .map_err(|e| fail(format!("cap palette map: {e}")))?;
    let mut files = BTreeMap::new();
    let mut report = PortraitsReport::default();
    for (idx, &(stem, candidates)) in PORTRAIT_TEXTURES.iter().enumerate() {
        let mut decoded = None;
        if let Some(src) = source {
            for &path in candidates {
                if let Some(img) = src.decode_dds(path)? {
                    decoded = Some((path, img));
                    break;
                }
            }
        }
        let frm = match decoded {
            Some((path, img)) => {
                report.from_texture += 1;
                report.notes.push(format!("{stem}: {path}"));
                encode_portrait_frm(&img.rgba, img.width, img.height, size, &static_map)?
            }
            None => {
                report.fallback += 1;
                report
                    .notes
                    .push(format!("{stem}: procedural silhouette fallback"));
                let rgba = fallback_portrait_rgba(idx, size);
                encode_portrait_frm(
                    &rgba,
                    u32::from(size[0]),
                    u32::from(size[1]),
                    size,
                    &static_map,
                )?
            }
        };
        files.insert(format!("art/intrface/{stem}.frm"), frm);
    }
    Ok((files, report))
}

/// Renders the three premade character-selection portraits
/// (`art/intrface/{combat,stealth,diplomat}.frm`) into `layer`, using the game's
/// `color.pal` (`palette_map` capped to static indices `1..=228`).
pub fn build_premade_portraits_into_layer(
    source: Option<&TextureSource>,
    palette_map: &PaletteMap,
    size: [u16; 2],
    layer: &mut emit::ModLayer,
) -> Result<PortraitsReport, ConvertError> {
    let (files, report) = build_premade_portraits_files(source, palette_map, size)?;
    for (rel, bytes) in files {
        layer
            .insert(&rel, bytes)
            .map_err(|e| fail(format!("insert {rel}: {e}")))?;
    }
    Ok(report)
}

/// Renders the three premade character-selection portraits and writes them
/// directly under `mod_dir/art/intrface/`.
pub fn build_premade_portraits_into_dir(
    source: Option<&TextureSource>,
    palette_map: &PaletteMap,
    size: [u16; 2],
    mod_dir: &Path,
) -> Result<PortraitsReport, ConvertError> {
    let (files, report) = build_premade_portraits_files(source, palette_map, size)?;
    write_files_into_dir(mod_dir, &files)?;
    Ok(report)
}

/// Relative path under `--out` where the `sim` stage writes the derived
/// endgame slide manifest (`<out>/cache/sim/endgame-slides.json`).
pub const SIM_SLIDES_MANIFEST_REL: &str = "cache/sim/endgame-slides.json";

/// CLI options for `mojave-convert slides`.
#[derive(Debug, Clone)]
pub struct SlidesCliOptions {
    /// Source game install (`--game-dir`, `--fnv`, or `--fo3`).
    pub install: crate::source::Install,
    /// Output directory of a converted build (holding `mods/mojave` and
    /// `cache/sim/endgame-slides.json`).
    pub out: PathBuf,
    /// Optional Fallout 2 install directory (holding `master.dat`) for
    /// quantizing premade character portraits to `color.pal`.
    pub f2: Option<PathBuf>,
    /// Optional explicit slide manifest JSON path. Defaults to
    /// `<out>/cache/sim/endgame-slides.json`.
    pub manifest: Option<PathBuf>,
    /// Target dimensions for premade portraits (defaults to
    /// [`DEFAULT_PORTRAIT_SIZE`], `212 × 187`).
    pub portrait_size: [u16; 2],
    /// When `true`, write endgame slides only and skip premade portraits even
    /// if `--f2` is provided.
    pub skip_portraits: bool,
}

/// Summary returned by [`populate_mod_dir_from_manifest`] and [`run_cli`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlidesCliSummary {
    pub mod_dir: PathBuf,
    pub manifest_path: PathBuf,
    pub manifest_entries: usize,
    pub distinct_stems: usize,
    pub slides_report: SlidesReport,
    pub portraits_report: Option<PortraitsReport>,
    /// Total `.ogg` voice clips resolved across the manifest (from explicit
    /// `voice_files` or via [`VoiceSource::resolve_info`] on `info`).
    pub resolved_voice_clips: usize,
    /// Distinct narration stems that could not be emitted without transcoding
    /// (video-only or absent in the install's voice archives).
    pub narration_stems_deferred: usize,
    /// Summary of emitted ending-slide narration `.ogg` files
    /// (`sound/speech/narrator/<narration>.ogg`, single-clip or chained).
    pub narration_report: crate::world::voice::NarrationEmitReport,
}

/// Reads `manifest_path`, decodes source textures/videos from `data_dir`, and
/// writes `art/intrface/<stem>.{frm,pal}`, `sound/speech/narrator/<narration>.ogg`
/// (and, when `color_pal_bytes` is supplied,
/// `art/intrface/{combat,stealth,diplomat}.frm`) into `mod_dir`.
pub fn populate_mod_dir_from_manifest(
    data_dir: &Path,
    manifest_path: &Path,
    mod_dir: &Path,
    color_pal_bytes: Option<&[u8]>,
    portrait_size: [u16; 2],
) -> Result<SlidesCliSummary, ConvertError> {
    let text = std::fs::read_to_string(manifest_path).map_err(|e| {
        fail(format!(
            "read manifest {}: {e} (run `mojave-convert sim` first or pass --manifest)",
            manifest_path.display()
        ))
    })?;
    let manifest = SlidesManifest::from_json_str(&text)?;
    let distinct_stems = manifest
        .slides
        .iter()
        .map(|s| s.stem.as_str())
        .collect::<BTreeSet<_>>()
        .len();

    let source = TextureSource::open(data_dir)?;
    let voice_source = VoiceSource::open(data_dir)?;
    let mut resolved_voice_clips = 0usize;
    for entry in &manifest.slides {
        let clips = if !entry.voice_files.is_empty() {
            entry.voice_files.len()
        } else if let Some(info) = entry.info.as_deref() {
            voice_source.resolve_info(info, None, true).len()
        } else {
            0
        };
        resolved_voice_clips += clips;
    }

    let slides_report = build_slides_into_dir(&source, &manifest, mod_dir)?;
    let narration_report =
        crate::world::voice::emit_slide_narrations(&voice_source, &manifest.slides, mod_dir)?;
    let narration_stems_deferred = narration_report.missing;
    let portraits_report = if let Some(pal_bytes) = color_pal_bytes {
        let palette = Palette::parse(pal_bytes).map_err(|e| fail(format!("color.pal: {e}")))?;
        let palette_map =
            PaletteMap::try_new(&palette).map_err(|e| fail(format!("palette map: {e}")))?;
        Some(build_premade_portraits_into_dir(
            Some(&source),
            &palette_map,
            portrait_size,
            mod_dir,
        )?)
    } else {
        None
    };

    Ok(SlidesCliSummary {
        mod_dir: mod_dir.to_path_buf(),
        manifest_path: manifest_path.to_path_buf(),
        manifest_entries: manifest.slides.len(),
        distinct_stems,
        slides_report,
        portraits_report,
        resolved_voice_clips,
        narration_stems_deferred,
        narration_report,
    })
}

/// Runs the `mojave-convert slides` CLI workflow: resolves `opts.install`,
/// reads `<out>/cache/sim/endgame-slides.json` (or `opts.manifest`), and
/// populates `<out>/mods/mojave/art/intrface/` with endgame slide stills and
/// (when `opts.f2` is given and `!opts.skip_portraits`) premade portraits.
pub fn run_cli(opts: &SlidesCliOptions) -> Result<SlidesCliSummary, ConvertError> {
    let resolved = crate::source::resolve(&opts.install, None)?;
    let manifest_path = opts
        .manifest
        .clone()
        .unwrap_or_else(|| opts.out.join(SIM_SLIDES_MANIFEST_REL));
    let mod_dir = opts.out.join("mods").join("mojave");
    let pal_bytes = if !opts.skip_portraits
        && let Some(f2_dir) = &opts.f2
    {
        let master_path = find_file_ci(f2_dir, "master.dat").ok_or_else(|| {
            fail(format!(
                "no master.dat found under --f2 {}",
                f2_dir.display()
            ))
        })?;
        let master = Dat2Archive::open(&master_path)
            .map_err(|e| fail(format!("open {}: {e}", master_path.display())))?;
        let bytes = master.read("color.pal").map_err(|e| {
            fail(format!(
                "read color.pal from {}: {e}",
                master_path.display()
            ))
        })?;
        Some(bytes)
    } else {
        None
    };
    populate_mod_dir_from_manifest(
        &resolved.data_dir,
        &manifest_path,
        &mod_dir,
        pal_bytes.as_deref(),
        opts.portrait_size,
    )
}

/// Writes only the three premade character-selection portraits
/// (`art/intrface/{combat,stealth,diplomat}.frm`) into `<out>/mods/mojave/`
/// when a build has no endgame slides manifest yet.
pub fn run_portraits_only(
    install: &crate::source::Install,
    f2_dir: &Path,
    out: &Path,
    portrait_size: [u16; 2],
) -> Result<PortraitsReport, ConvertError> {
    let resolved = crate::source::resolve(install, None)?;
    let master_path = find_file_ci(f2_dir, "master.dat").ok_or_else(|| {
        fail(format!(
            "no master.dat found under --f2 {}",
            f2_dir.display()
        ))
    })?;
    let master = Dat2Archive::open(&master_path)
        .map_err(|e| fail(format!("open {}: {e}", master_path.display())))?;
    let pal_bytes = master.read("color.pal").map_err(|e| {
        fail(format!(
            "read color.pal from {}: {e}",
            master_path.display()
        ))
    })?;
    let palette = Palette::parse(&pal_bytes).map_err(|e| fail(format!("color.pal: {e}")))?;
    let palette_map =
        PaletteMap::try_new(&palette).map_err(|e| fail(format!("palette map: {e}")))?;
    let source = TextureSource::open(&resolved.data_dir)?;
    let mod_dir = out.join("mods").join("mojave");
    build_premade_portraits_into_dir(Some(&source), &palette_map, portrait_size, &mod_dir)
}

fn find_file_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let mut matches: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    matches.sort();
    matches.into_iter().next()
}

fn write_files_into_dir(
    mod_dir: &Path,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), ConvertError> {
    for (rel, bytes) in files {
        let path = mod_dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| fail(format!("create {}: {e}", parent.display())))?;
        }
        std::fs::write(&path, bytes).map_err(|e| fail(format!("write {}: {e}", path.display())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::frm::FrmArchive;

    fn synthetic_gradient(w: u32, h: u32) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = ((x * 255) / w.max(1)) as u8;
                let g = ((y * 255) / h.max(1)) as u8;
                let b = (((x + y) * 127) / (w + h).max(1)) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        rgba
    }

    #[test]
    fn custom_slide_palette_and_frm_round_trip_at_640x480_with_letterbox() {
        // 1024x512 (2:1, matching FNV endgame .dds slides) fits to 640x320
        // centered vertically in 640x480 with 80px black letterbox bars.
        let src = synthetic_gradient(1024, 512);
        let (frm_bytes, pal_bytes) = encode_slide_frm_and_pal(&src, 1024, 512, SLIDE_SIZE).unwrap();
        assert_eq!(pal_bytes.len(), PALETTE_BYTES);
        let palette = Palette::parse(&pal_bytes).expect("valid 0x8300 palette");
        assert_eq!(
            palette.rgba8()[1],
            [0, 0, 0, 255],
            "index 1 is opaque black"
        );

        let frm = FrmArchive::parse(&frm_bytes).expect("valid FRM archive");
        let frame = frm.frame(0, 0).expect("frame 0 present");
        let pixels = frame.pixels();
        assert_eq!((frame.width, frame.height), (640, 480));
        assert_eq!(pixels.len(), 640 * 480);
        // No transparent (0) or animated colour-cycle (229..=254) pixels.
        assert!(
            pixels.iter().all(|&p| (1..=LAST_STATIC_INDEX).contains(&p)),
            "slide pixels must stay within static indices 1..={LAST_STATIC_INDEX}"
        );
        // Top and bottom 80-row letterbox bars are solid opaque black (index 1).
        for y in (0..80).chain(400..480) {
            assert_eq!(
                pixels[y * 640 + 320],
                1,
                "row {y} should be letterbox black"
            );
        }
        // Centre carries rich colour variety.
        let unique: std::collections::BTreeSet<u8> =
            pixels[80 * 640..400 * 640].iter().copied().collect();
        assert!(
            unique.len() > 64,
            "expected rich custom palette, got {}",
            unique.len()
        );
    }

    #[test]
    fn premade_portraits_use_game_palette_and_keep_transparent_border() {
        let pal_bytes = quantize::fixture::synthetic_palette();
        let palette = Palette::parse(&pal_bytes).unwrap();
        let map = PaletteMap::new(&palette);
        let mut layer = emit::ModLayer::new("test-portraits", "Test Portraits", "0.1.0").unwrap();
        let report =
            build_premade_portraits_into_layer(None, &map, DEFAULT_PORTRAIT_SIZE, &mut layer)
                .unwrap();
        assert_eq!(report.fallback, 3);
        for stem in PORTRAIT_STEMS {
            let bytes = layer
                .files()
                .get(&format!("art/intrface/{stem}.frm"))
                .expect("portrait FRM present");
            let frm = FrmArchive::parse(bytes).expect("portrait FRM parses");
            let frame = frm.frame(0, 0).expect("frame 0 present");
            let pixels = frame.pixels();
            assert_eq!(
                (frame.width, frame.height),
                (DEFAULT_PORTRAIT_SIZE[0], DEFAULT_PORTRAIT_SIZE[1])
            );
            assert_eq!(pixels[0], 0, "top-left corner must be transparent index 0");
            assert!(
                pixels.iter().any(|&p| p != 0),
                "portrait {stem} must draw visible pixels"
            );
            assert!(
                pixels.iter().all(|&p| p == 0 || p <= LAST_STATIC_INDEX),
                "portrait {stem} must never emit animated colour-cycle indices"
            );
        }
    }

    #[test]
    fn manifest_parses_array_or_object_and_placeholder_fallback_works() {
        let array_json = r#"[
            {"stem": "f3s001", "narration": "f3n001", "source_video": "Video/DoesNotExist.bik"}
        ]"#;
        let m = SlidesManifest::from_json_str(array_json).unwrap();
        assert_eq!(m.slides.len(), 1);
        assert_eq!(m.slides[0].stem, "f3s001");

        let obj_json =
            r#"{"slides": [{"stem": "nvs001", "source_texture": "textures/missing.dds"}]}"#;
        let m2 = SlidesManifest::from_json_str(obj_json).unwrap();
        assert_eq!(m2.slides.len(), 1);

        // Invalid stems (>8 chars or uppercase) are rejected cleanly.
        assert!(SlidesManifest::from_json_str(r#"[{"stem": "TooLongName"}]"#).is_err());

        // Missing video/texture produces a valid 640x480 placeholder .frm + .pal.
        let src = TextureSource::open(Path::new("/nonexistent-dir-for-test")).unwrap();
        let mut layer = emit::ModLayer::new("test-slides", "Test Slides", "0.1.0").unwrap();
        let report = build_slides_into_layer(&src, &m, &mut layer).unwrap();
        assert_eq!(report.placeholders, 1);
        let frm = FrmArchive::parse(layer.files().get("art/intrface/f3s001.frm").unwrap()).unwrap();
        let frame = frm.frame(0, 0).expect("frame 0 present");
        assert_eq!((frame.width, frame.height), (640, 480));
        let pal = Palette::parse(layer.files().get("art/intrface/f3s001.pal").unwrap()).unwrap();
        assert_eq!(pal.rgba8()[1], [0, 0, 0, 255]);
    }

    #[test]
    fn build_slides_files_deduplicates_repeated_stems_and_writes_dir() {
        let base =
            std::env::temp_dir().join(format!("mojave-slides-dedup-test-{}", std::process::id()));
        let data_dir = base.join("data");
        let mod_dir = base.join("mod");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(data_dir.join("textures")).unwrap();

        let rgba = synthetic_gradient(32, 16);
        let dds_bytes = dds::fixture::encode_uncompressed(
            32,
            16,
            &rgba,
            dds::fixture::UncompressedLayout::Rgba8,
        );
        std::fs::write(data_dir.join("textures/real_slide.dds"), &dds_bytes).unwrap();

        let src = TextureSource::open(&data_dir).unwrap();
        let manifest = SlidesManifest {
            slides: vec![
                // First entry for "s01" is missing -> placeholder.
                SlideEntry {
                    stem: "s01".into(),
                    source_texture: Some("textures/missing.dds".into()),
                    ..SlideEntry::default()
                },
                // Second entry for "s01" provides a real DDS -> upgrades placeholder.
                SlideEntry {
                    stem: "s01".into(),
                    source_texture: Some("textures/real_slide.dds".into()),
                    ..SlideEntry::default()
                },
                // Third entry for "s01" is skipped because "s01" already has a real source.
                SlideEntry {
                    stem: "s01".into(),
                    source_texture: Some("textures/real_slide.dds".into()),
                    ..SlideEntry::default()
                },
                // Two missing entries for "s02" -> single placeholder.
                SlideEntry {
                    stem: "s02".into(),
                    source_texture: Some("textures/nope.dds".into()),
                    ..SlideEntry::default()
                },
                SlideEntry {
                    stem: "s02".into(),
                    source_texture: Some("textures/still_nope.dds".into()),
                    ..SlideEntry::default()
                },
            ],
        };

        let (files, report) = build_slides_files(&src, &manifest).unwrap();
        assert_eq!(report.from_texture, 1);
        assert_eq!(report.from_video, 0);
        assert_eq!(report.placeholders, 1);
        assert_eq!(files.len(), 4);

        let dir_report = build_slides_into_dir(&src, &manifest, &mod_dir).unwrap();
        assert_eq!(dir_report.from_texture, 1);
        assert_eq!(dir_report.placeholders, 1);
        for stem in ["s01", "s02"] {
            let frm_b = std::fs::read(mod_dir.join(format!("art/intrface/{stem}.frm"))).unwrap();
            let pal_b = std::fs::read(mod_dir.join(format!("art/intrface/{stem}.pal"))).unwrap();
            assert_eq!(pal_b.len(), PALETTE_BYTES);
            let _ = Palette::parse(&pal_b).unwrap();
            let frm = FrmArchive::parse(&frm_b).unwrap();
            let frame = frm.frame(0, 0).unwrap();
            assert_eq!((frame.width, frame.height), (SLIDE_SIZE[0], SLIDE_SIZE[1]));
        }

        let pal_bytes = quantize::fixture::synthetic_palette();
        let palette = Palette::parse(&pal_bytes).unwrap();
        let map = PaletteMap::new(&palette);
        let prep =
            build_premade_portraits_into_dir(None, &map, DEFAULT_PORTRAIT_SIZE, &mod_dir).unwrap();
        assert_eq!(prep.fallback, 3);
        for stem in PORTRAIT_STEMS {
            let frm_b = std::fs::read(mod_dir.join(format!("art/intrface/{stem}.frm"))).unwrap();
            let frm = FrmArchive::parse(&frm_b).unwrap();
            let frame = frm.frame(0, 0).unwrap();
            assert_eq!(
                (frame.width, frame.height),
                (DEFAULT_PORTRAIT_SIZE[0], DEFAULT_PORTRAIT_SIZE[1])
            );
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn voice_source_resolves_info_with_narrator_preference_and_case_insensitive_video() {
        let base =
            std::env::temp_dir().join(format!("mojave-voice-source-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data_dir = base.join("Data");
        let npc_dir = data_dir.join("Sound/Voice/TestGame.esm/AdultSpeaker");
        let narr_dir = data_dir.join("Sound/Voice/TestGame.esm/UniqueNarrator");
        let vid_dir = data_dir.join("Video");
        std::fs::create_dir_all(&npc_dir).unwrap();
        std::fs::create_dir_all(&narr_dir).unwrap();
        std::fs::create_dir_all(&vid_dir).unwrap();

        std::fs::write(npc_dir.join("q_topic_000123ab_1.ogg"), b"npc-1").unwrap();
        std::fs::write(narr_dir.join("q_topic_000123ab_2.ogg"), b"narr-2").unwrap();
        std::fs::write(narr_dir.join("q_topic_000123ab_1.ogg"), b"narr-1").unwrap();
        std::fs::write(narr_dir.join("q_topic_000123ab_1.lip"), b"lip-1").unwrap();
        std::fs::write(vid_dir.join("B02.bik"), b"bik").unwrap();

        // Segment-by-segment case-insensitive video lookup.
        let tex_src = TextureSource::open(&data_dir).unwrap();
        assert_eq!(
            tex_src.find_video("video/b02.bik"),
            Some(vid_dir.join("B02.bik"))
        );
        assert_eq!(
            tex_src.find_video("Video/b02.bik"),
            Some(vid_dir.join("B02.bik"))
        );

        let voice = VoiceSource::open(&data_dir).unwrap();
        assert_eq!(voice.indexed_forms(), 1);

        // Narrator preference picks UniqueNarrator and orders _1 before _2.
        let narr_clips = voice.resolve_info("testgame.esm:123ab", None, true);
        assert_eq!(narr_clips.len(), 2);
        assert_eq!(narr_clips[0].voice_type, "uniquenarrator");
        assert_eq!(narr_clips[0].response_index, 1);
        assert!(narr_clips[0].lip_path.is_some());
        assert_eq!(narr_clips[1].response_index, 2);
        assert!(narr_clips[1].lip_path.is_none());
        assert_eq!(voice.read_ogg(&narr_clips[0]).unwrap(), b"narr-1");
        assert_eq!(voice.read_ogg(&narr_clips[1]).unwrap(), b"narr-2");

        // Explicit voice_type override selects the non-narrator speaker.
        let npc_clips = voice.resolve_info("testgame.esm:000123ab", Some("AdultSpeaker"), true);
        assert_eq!(npc_clips.len(), 1);
        assert_eq!(npc_clips[0].voice_type, "adultspeaker");
        assert_eq!(voice.read_ogg(&npc_clips[0]).unwrap(), b"npc-1");

        let _ = std::fs::remove_dir_all(&base);
    }
}
