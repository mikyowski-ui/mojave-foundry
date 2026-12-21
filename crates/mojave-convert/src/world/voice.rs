//! Pure-Rust copy-only Ogg Vorbis speech, ending-narration & music emitter
//! (`P8.1`, `P8.3`, `P8.4` copy-only subset per parity plan §9).
//!
//! Targets `vault-engine` `f4ca1e8` (Engine Wave 2B-8, SPEC-010 Revision 4),
//! which decodes Ogg Vorbis `.ogg` files, chained ones included, and MP3
//! `.mp3` files directly from mod layers (`vault_formats::vorbis`,
//! `vault_formats::mp3`). Nothing is transcoded and no outside tool runs:
//!
//! - **Dialogue & bark clips (`P8.1`):** raw `.ogg` bytes copied verbatim from
//!   `*Voices*.bsa`, `* - Main.bsa`, or loose `Sound/Voice/` (via
//!   [`VoiceSource`]) into `<layer>/sound/speech/<game>/<stem>.ogg`, returning
//!   the matching `.msg` / `mod_speak` sound key `<game>/<stem>`. Lip-sync
//!   `.lip` files are skipped (`P8.2`).
//! - **Ending narration (`P8.3`):** single-clip narrator `INFO`s are copied
//!   verbatim into `<layer>/sound/speech/narrator/<narration>.ogg`. A
//!   multi-clip narration is joined byte for byte into one chained Ogg file
//!   (RFC 3533 §4, SPEC-010 §6.14) when every clip has the first clip's
//!   channel count and sample rate; otherwise clip 1 alone is copied, with a
//!   note, since the engine refuses a chain that changes format. Video-backed
//!   slides with no `.ogg` voice clips stay unnarrated (an accepted
//!   difference: the engine does not decode audio inside videos).
//! - **Radio & music tracks (`P8.4`):** [`SoundSource`] opens `*Sound*.bsa`
//!   plus loose `Data/Sound/` and `Data/Music/`, copying `.ogg` tracks verbatim
//!   into `<layer>/sound/music/<stem>.ogg` and `.mp3` tracks verbatim into
//!   `<layer>/sound/music/<stem>.mp3` (SPEC-010 §8), each checked with the
//!   engine's own decoder first. `.wav` sources are skipped with a note: the
//!   engine plays no `.wav` from a layer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vault_formats::vorbis::VorbisReader;

use crate::config::ConvertError;
use crate::world::slides::{SlideEntry, VoiceClip, VoiceSource, validate_stem};

fn fail(reason: impl Into<String>) -> ConvertError {
    ConvertError::stage("voice", reason.into())
}

/// Validates that `bytes` is a single-stream Ogg Vorbis I file accepted by the
/// engine's portable decoder (`vault_formats::vorbis::VorbisReader`), returning
/// `(channels, sample_rate_hz)`.
pub fn validate_engine_ogg(bytes: &[u8]) -> Result<(u8, u32), ConvertError> {
    let reader =
        VorbisReader::new(bytes).map_err(|e| fail(format!("invalid engine ogg stream: {e}")))?;
    let info = reader.info();
    Ok((info.channels, info.rate))
}

/// Joins Ogg Vorbis clips byte for byte into one chained file (RFC 3533 §4)
/// that the engine plays as one sound (SPEC-010 §6.14).
///
/// Every clip must be a valid engine stream with the first clip's channel
/// count and sample rate: the engine refuses a chain that changes format, so
/// such clips are an error here rather than a silent file in the layer. The
/// joined bytes are opened once more with the engine's decoder as a check.
pub fn chain_engine_oggs(clips: &[Vec<u8>]) -> Result<Vec<u8>, ConvertError> {
    let Some(first) = clips.first() else {
        return Err(fail("no clips to chain"));
    };
    let format = validate_engine_ogg(first)?;
    for (i, clip) in clips.iter().enumerate().skip(1) {
        let other = validate_engine_ogg(clip)?;
        if other != format {
            return Err(fail(format!(
                "clip {} is {}ch {} Hz, clip 1 is {}ch {} Hz",
                i + 1,
                other.0,
                other.1,
                format.0,
                format.1
            )));
        }
    }
    let chain = clips.concat();
    if validate_engine_ogg(&chain)? != format {
        return Err(fail("the chain changed format"));
    }
    Ok(chain)
}

/// An engine decoder check returning `(channels, sample_rate_hz)`.
type EngineCheck = fn(&[u8]) -> Result<(u8, u32), ConvertError>;

/// Validates that `bytes` is an MP3 the engine's decoder plays
/// (`vault_formats::mp3`: MPEG-1 or MPEG-2 Layer III at a standard rate),
/// returning `(channels, sample_rate_hz)`.
pub fn validate_engine_mp3(bytes: &[u8]) -> Result<(u8, u32), ConvertError> {
    let reader = vault_formats::mp3::Mp3Reader::new(bytes)
        .map_err(|e| fail(format!("invalid engine mp3 stream: {e}")))?;
    let info = reader.info();
    Ok((info.channels, info.rate))
}

/// One dialogue or bark response line requesting a layer `.ogg` voice clip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceRequest {
    /// Source `INFO` form key (e.g. `plugin.esm:0012ab`).
    pub info: String,
    /// 1-based response number (`info_responses.number`). `0` selects the first
    /// clip of the `INFO`.
    pub response_index: u32,
    /// Optional preferred speaker `VTYP` editor id (case-insensitive).
    #[serde(default)]
    pub voice_type: Option<String>,
    /// Prefer a narrator voice folder when multiple folders exist and
    /// `voice_type` is absent or unmatched.
    #[serde(default)]
    pub prefer_narrator: bool,
}

/// One emitted voice clip, linking a `(info, response_index)` request to its
/// layer path and engine sound key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedVoice {
    /// Sound key written into `.msg` sound fields and `mod_speak(obj, sound)`
    /// (e.g. `fnv/v_0123456789ab`).
    pub sound_key: String,
    /// Layer-relative path written under the mod root
    /// (e.g. `sound/speech/fnv/v_0123456789ab.ogg`).
    pub layer_rel_path: String,
    /// Matched archive/loose source path (`sound/voice/...`).
    pub source_ogg_path: String,
    /// Byte length of the `.ogg` payload.
    pub bytes: usize,
}

/// Summary of [`emit_voice_clips`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceEmitReport {
    /// Unique `(info, response_index)` requests processed.
    pub requested: usize,
    /// Requests matched to a source `.ogg` clip.
    pub matched: usize,
    /// Layer `.ogg` files newly written (or updated).
    pub copied: usize,
    /// Layer `.ogg` files already up to date on disk and skipped.
    pub reused: usize,
    /// Requests with no matching clip in [`VoiceSource`].
    pub missing: usize,
    /// Resolved clips keyed by `(normalized_info_key, response_index)`.
    pub entries: BTreeMap<(String, u32), ResolvedVoice>,
    /// Unmatched `(normalized_info_key, response_index)` pairs.
    pub missing_keys: Vec<(String, u32)>,
}

/// Summary of [`emit_slide_narrations`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarrationEmitReport {
    /// Slides naming a `narration` stem.
    pub requested: usize,
    /// Slides written by direct raw `.ogg` copy of one clip.
    pub copied_single: usize,
    /// Slides written as a chain of several same-format clips.
    #[serde(default)]
    pub chained: usize,
    /// Slides already present on disk with identical bytes and reused.
    pub reused: usize,
    /// Slides whose narration could not be resolved without transcoding.
    pub missing: usize,
    /// Non-fatal diagnostics (e.g. multi-clip fallback or video-only slide).
    pub notes: Vec<String>,
}

/// One radio or background music track requesting `<layer>/sound/music/<stem>.ogg`
/// (or `.mp3` for an MP3 source).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusicTrackRequest {
    /// Target `1..=8` lowercase ASCII stem for `sound/music/<stem>.ogg` and
    /// `data/maps.txt` `music=<stem>`.
    pub stem: String,
    /// Relative source path under `Data/` or `*Sound*.bsa` (e.g.
    /// `sound/songs/radio/track.ogg` or `music/explore/track.ogg`).
    pub source_path: String,
}

/// Summary of [`emit_music_tracks`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusicEmitReport {
    /// Unique requested music stems.
    pub requested: usize,
    /// Tracks copied verbatim from `.ogg` without transcoding.
    pub copied_ogg: usize,
    /// Tracks copied verbatim from `.mp3` without transcoding.
    #[serde(default)]
    pub copied_mp3: usize,
    /// Existing `.ogg` files already present on disk and reused.
    pub reused: usize,
    /// Tracks absent, refused by the engine's decoder, or `.wav` (skipped).
    pub missing: usize,
    /// Non-fatal diagnostics.
    pub notes: Vec<String>,
}

/// Archive + loose-file reader for `*Sound*.bsa`, loose `Data/Sound/`, and
/// loose `Data/Music/` (`P8.4` radio playlists and map music).
pub struct SoundSource {
    data_dir: PathBuf,
    archives: Vec<fnv_bsa::BsaArchive>,
    /// Normalized lowercase forward-slash paths indexed across archives + disk.
    paths: BTreeSet<String>,
}

impl SoundSource {
    /// Opens every `*Sound*.bsa` archive under `data_dir` and indexes loose
    /// audio files (`.ogg`, `.mp3`, `.wav`) under `Sound/` and `Music/`.
    pub fn open(data_dir: &Path) -> Result<Self, ConvertError> {
        let mut bsa_paths = Vec::new();
        if let Ok(entries) = std::fs::read_dir(data_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".bsa") && lower.contains("sound") {
                        bsa_paths.push(path);
                    }
                }
            }
        }
        bsa_paths.sort();

        let mut archives = Vec::with_capacity(bsa_paths.len());
        let mut paths = BTreeSet::new();

        for path in bsa_paths {
            let archive = fnv_bsa::BsaArchive::open(&path)
                .map_err(|e| fail(format!("open {}: {e}", path.display())))?;
            for entry in archive.entries() {
                let norm = entry.path.replace('\\', "/").to_ascii_lowercase();
                if is_audio_ext(&norm) {
                    paths.insert(norm);
                }
            }
            archives.push(archive);
        }

        for subdir in ["sound", "music"] {
            if let Some(dir) = find_rel_path_ci(data_dir, subdir).filter(|p| p.is_dir()) {
                collect_loose_audio_paths(&dir, subdir, &mut paths);
            }
        }

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            archives,
            paths,
        })
    }

    /// Number of opened `*Sound*.bsa` archives.
    pub fn archive_count(&self) -> usize {
        self.archives.len()
    }

    /// All indexed audio paths (lowercase, forward-slash separated).
    pub fn paths(&self) -> &BTreeSet<String> {
        &self.paths
    }

    /// Reads raw bytes for `rel_path` (loose disk wins over BSA archives).
    pub fn read_audio(&self, rel_path: &str) -> Result<Option<Vec<u8>>, ConvertError> {
        let norm = rel_path.replace('\\', "/").to_ascii_lowercase();
        if let Some(loose) = find_rel_path_ci(&self.data_dir, &norm).filter(|p| p.is_file()) {
            return std::fs::read(&loose)
                .map(Some)
                .map_err(|e| fail(format!("read {}: {e}", loose.display())));
        }
        let bsa_key = norm.replace('/', "\\");
        for archive in &self.archives {
            if let Some(entry) = archive.find(&bsa_key) {
                let bytes = archive
                    .read(entry)
                    .map_err(|e| fail(format!("read {bsa_key} from sound BSA: {e}")))?;
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

fn is_audio_ext(path: &str) -> bool {
    path.ends_with(".ogg") || path.ends_with(".mp3") || path.ends_with(".wav")
}

fn collect_loose_audio_paths(dir: &Path, prefix: &str, out: &mut BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let child = format!("{prefix}/{}", name.to_ascii_lowercase());
        if path.is_dir() {
            collect_loose_audio_paths(&path, &child, out);
        } else if path.is_file() && is_audio_ext(&child) {
            out.insert(child);
        }
    }
}

fn find_rel_path_ci(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = root.to_path_buf();
    for seg in rel.replace('\\', "/").split('/').filter(|s| !s.is_empty()) {
        let direct = cur.join(seg);
        if direct.exists() {
            cur = direct;
            continue;
        }
        let want = seg.to_ascii_lowercase();
        let mut matched = None;
        if let Ok(entries) = std::fs::read_dir(&cur) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && name.to_ascii_lowercase() == want
                {
                    matched = Some(entry.path());
                    break;
                }
            }
        }
        cur = matched?;
    }
    Some(cur)
}

/// Deterministic, collision-free engine sound key and layer-relative `.ogg`
/// path for a normalized source voice path (`sound/voice/...`).
///
/// `game_prefix` must be a non-empty lowercase ASCII tag (e.g. `"fnv"` or
/// `"fo3"`). Returns `(sound_key, layer_rel_path)`, e.g.:
/// `("fnv/v_a1b2c3d4e5f6", "sound/speech/fnv/v_a1b2c3d4e5f6.ogg")`.
pub fn voice_sound_key(
    game_prefix: &str,
    source_ogg_path: &str,
) -> Result<(String, String), ConvertError> {
    let prefix = game_prefix.trim().to_ascii_lowercase();
    let valid_prefix = !prefix.is_empty()
        && prefix.len() <= 8
        && prefix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !valid_prefix {
        return Err(fail(format!(
            "game prefix {game_prefix:?} must be 1..=8 lowercase ASCII letters, digits, or '_'"
        )));
    }
    let norm = source_ogg_path.replace('\\', "/").to_ascii_lowercase();
    let digest = Sha256::digest(norm.as_bytes());
    let mut hex12 = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex12, "{byte:02x}");
    }
    let stem = format!("v_{hex12}");
    let sound_key = format!("{prefix}/{stem}");
    let layer_rel_path = format!("sound/speech/{prefix}/{stem}.ogg");
    Ok((sound_key, layer_rel_path))
}

fn normalize_info_key(info: &str) -> String {
    info.trim().to_ascii_lowercase()
}

fn pick_clip(clips: &[VoiceClip], response_index: u32) -> Option<&VoiceClip> {
    if response_index == 0 {
        clips.first()
    } else {
        clips
            .iter()
            .find(|c| c.response_index == response_index)
            .or_else(|| (response_index == 1 && clips.len() == 1).then(|| &clips[0]))
    }
}

/// Writes `bytes` to `path` unless `path` already exists with identical content.
/// Returns `Ok(true)` when written, `Ok(false)` when reused.
fn write_ogg_incremental(path: &Path, bytes: &[u8]) -> Result<bool, ConvertError> {
    if let Ok(existing) = std::fs::read(path)
        && existing == bytes
    {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| fail(format!("mkdir {}: {e}", parent.display())))?;
    }
    std::fs::write(path, bytes).map_err(|e| fail(format!("write {}: {e}", path.display())))?;
    Ok(true)
}

/// Resolves and copies requested `.ogg` dialogue/bark clips into `layer_root`
/// without transcoding (`P8.1`).
///
/// Duplicate `(info, response_index)` requests are deduplicated in first-seen
/// order. Existing target files with identical bytes are reused incrementally.
pub fn emit_voice_clips(
    source: &VoiceSource,
    game_prefix: &str,
    requests: &[VoiceRequest],
    layer_root: &Path,
) -> Result<VoiceEmitReport, ConvertError> {
    let mut dedup: BTreeMap<(String, u32), &VoiceRequest> = BTreeMap::new();
    for req in requests {
        let key = (normalize_info_key(&req.info), req.response_index);
        dedup.entry(key).or_insert(req);
    }

    let mut report = VoiceEmitReport {
        requested: dedup.len(),
        ..VoiceEmitReport::default()
    };

    for (key, req) in dedup {
        let clips = source.resolve_info(&req.info, req.voice_type.as_deref(), req.prefer_narrator);
        let Some(clip) = pick_clip(&clips, req.response_index) else {
            report.missing += 1;
            report.missing_keys.push(key);
            continue;
        };
        let bytes = source.read_ogg(clip)?;
        let (sound_key, layer_rel_path) = voice_sound_key(game_prefix, &clip.ogg_path)?;
        let dest = layer_root.join(&layer_rel_path);
        if write_ogg_incremental(&dest, &bytes)? {
            report.copied += 1;
        } else {
            report.reused += 1;
        }
        report.matched += 1;
        report.entries.insert(
            key,
            ResolvedVoice {
                sound_key,
                layer_rel_path,
                source_ogg_path: clip.ogg_path.clone(),
                bytes: bytes.len(),
            },
        );
    }

    Ok(report)
}

/// Emits ending-slide narration `.ogg` files into
/// `<layer_root>/sound/speech/narrator/<narration>.ogg` without transcoding
/// (`P8.3`).
///
/// - Single-clip voice `INFO`s are copied verbatim.
/// - Multi-clip voice `INFO`s are joined byte for byte into one chained Ogg
///   file when every clip has the first clip's channel count and sample rate
///   ([`chain_engine_oggs`]); otherwise clip 1 is copied and a note records why.
/// - Video-backed slides with no `.ogg` clips are recorded as missing with a
///   note (audio inside videos is not decoded).
pub fn emit_slide_narrations(
    source: &VoiceSource,
    slides: &[SlideEntry],
    layer_root: &Path,
) -> Result<NarrationEmitReport, ConvertError> {
    let mut report = NarrationEmitReport::default();
    let mut seen_stems: BTreeMap<String, ()> = BTreeMap::new();

    for slide in slides {
        let Some(narration) = slide.narration.as_deref() else {
            continue;
        };
        validate_stem(narration)?;
        if seen_stems.insert(narration.to_owned(), ()).is_some() {
            continue;
        }
        report.requested += 1;

        let dest = layer_root
            .join("sound/speech/narrator")
            .join(format!("{narration}.ogg"));

        let mut raw_clips: Vec<Vec<u8>> = Vec::new();
        if !slide.voice_files.is_empty() {
            for rel in &slide.voice_files {
                if let Some(bytes) = source.read_voice_path(rel)? {
                    raw_clips.push(bytes);
                }
            }
        } else if let Some(info) = slide.info.as_deref() {
            for clip in source.resolve_info(info, None, true) {
                raw_clips.push(source.read_ogg(&clip)?);
            }
        }

        if raw_clips.is_empty() {
            report.missing += 1;
            if let Some(video_rel) = slide.source_video.as_deref() {
                report.notes.push(format!(
                    "slide {}: video narration {video_rel} not decoded (audio inside videos is an accepted difference)",
                    slide.stem
                ));
            } else {
                report.notes.push(format!(
                    "slide {}: narration {narration:?} matched no voice clip",
                    slide.stem
                ));
            }
            continue;
        }

        let (bytes, chained) = if raw_clips.len() == 1 {
            (raw_clips.swap_remove(0), false)
        } else {
            match chain_engine_oggs(&raw_clips) {
                Ok(chain) => (chain, true),
                Err(e) => {
                    report.notes.push(format!(
                        "slide {}: {narration} has {} clips that cannot be chained ({e}); copied clip 1",
                        slide.stem,
                        raw_clips.len()
                    ));
                    (raw_clips.swap_remove(0), false)
                }
            }
        };
        if write_ogg_incremental(&dest, &bytes)? {
            if chained {
                report.chained += 1;
            } else {
                report.copied_single += 1;
            }
        } else {
            report.reused += 1;
        }
    }

    Ok(report)
}

/// Emits radio or map music tracks into `<layer_root>/sound/music/<stem>.ogg`
/// or `<stem>.mp3` without transcoding (`P8.4`).
///
/// `.ogg` and `.mp3` sources are checked with the engine's decoder and copied
/// verbatim; a source the decoder refuses, and any `.wav`, is skipped with a
/// note.
pub fn emit_music_tracks(
    source: &SoundSource,
    tracks: &[MusicTrackRequest],
    layer_root: &Path,
) -> Result<MusicEmitReport, ConvertError> {
    let mut report = MusicEmitReport::default();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for track in tracks {
        validate_stem(&track.stem)?;
        if !seen.insert(track.stem.clone()) {
            continue;
        }
        report.requested += 1;

        let music_dir = layer_root.join("sound/music");

        let Some(raw) = source.read_audio(&track.source_path)? else {
            report.missing += 1;
            report.notes.push(format!(
                "music {}: source {} not found",
                track.stem, track.source_path
            ));
            continue;
        };

        let lower = track.source_path.to_ascii_lowercase();
        let (ext, check): (&str, EngineCheck) = if lower.ends_with(".ogg") {
            ("ogg", validate_engine_ogg)
        } else if lower.ends_with(".mp3") {
            ("mp3", validate_engine_mp3)
        } else {
            report.missing += 1;
            report.notes.push(format!(
                "music {}: source {} skipped (the engine plays no .wav from a layer)",
                track.stem, track.source_path
            ));
            continue;
        };
        if let Err(e) = check(&raw) {
            report.missing += 1;
            report.notes.push(format!(
                "music {}: source {} refused by the engine's decoder: {e}",
                track.stem, track.source_path
            ));
            continue;
        }
        // Within one layer the engine prefers `.ogg` over `.mp3`: remove the
        // other extension's file left by an earlier run so it cannot shadow.
        let other = if ext == "ogg" { "mp3" } else { "ogg" };
        let stale = music_dir.join(format!("{}.{other}", track.stem));
        if stale.exists() {
            std::fs::remove_file(&stale)
                .map_err(|e| fail(format!("remove {}: {e}", stale.display())))?;
        }
        let dest = music_dir.join(format!("{}.{ext}", track.stem));
        if write_ogg_incremental(&dest, &raw)? {
            if ext == "ogg" {
                report.copied_ogg += 1;
            } else {
                report.copied_mp3 += 1;
            }
        } else {
            report.reused += 1;
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_loose_file(root: &Path, rel: &str, payload: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, payload).unwrap();
    }

    #[test]
    fn voice_sound_key_is_deterministic_ascii_and_collision_free() {
        let (k1, p1) = voice_sound_key(
            "fnv",
            r"Sound\Voice\Base.esm\VoiceAlpha\Topic_000012ab_1.ogg",
        )
        .unwrap();
        let (k2, p2) = voice_sound_key(
            "FNV",
            "sound/voice/base.esm/voicealpha/topic_000012ab_1.ogg",
        )
        .unwrap();
        assert_eq!(k1, k2);
        assert_eq!(p1, p2);
        assert!(k1.starts_with("fnv/v_"));
        assert_eq!(p1, format!("sound/speech/{k1}.ogg"));

        let (k3, _) = voice_sound_key(
            "fnv",
            "sound/voice/base.esm/voicealpha/topic_000012ab_2.ogg",
        )
        .unwrap();
        assert_ne!(k1, k3);
        assert!(voice_sound_key("../bad", "sound/voice/a.ogg").is_err());
    }

    #[test]
    fn emit_voice_clips_resolves_vtyp_copies_oggs_and_reuses_on_second_run() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let layer = tmp.path().join("layer");

        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceAlpha/Quest_Topic_00000100_1.ogg",
            b"OggS-alpha-1",
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceBeta/Quest_Topic_00000100_1.ogg",
            b"OggS-beta-1",
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceBeta/Quest_Topic_00000100_2.ogg",
            b"OggS-beta-2",
        );

        let source = VoiceSource::open(&data).unwrap();
        let reqs = vec![
            VoiceRequest {
                info: "sample.esm:000100".to_owned(),
                response_index: 1,
                voice_type: Some("VoiceBeta".to_owned()),
                prefer_narrator: false,
            },
            // Duplicate request must deduplicate cleanly.
            VoiceRequest {
                info: "SAMPLE.ESM:000100".to_owned(),
                response_index: 1,
                voice_type: Some("VoiceBeta".to_owned()),
                prefer_narrator: false,
            },
            VoiceRequest {
                info: "sample.esm:000100".to_owned(),
                response_index: 2,
                voice_type: Some("VoiceBeta".to_owned()),
                prefer_narrator: false,
            },
            VoiceRequest {
                info: "sample.esm:000999".to_owned(),
                response_index: 1,
                voice_type: None,
                prefer_narrator: false,
            },
        ];

        let first = emit_voice_clips(&source, "fo3", &reqs, &layer).unwrap();
        assert_eq!(first.requested, 3);
        assert_eq!(first.matched, 2);
        assert_eq!(first.copied, 2);
        assert_eq!(first.reused, 0);
        assert_eq!(first.missing, 1);
        assert_eq!(
            first.missing_keys,
            vec![("sample.esm:000999".to_owned(), 1)]
        );

        let r1 = &first.entries[&("sample.esm:000100".to_owned(), 1)];
        assert!(r1.source_ogg_path.contains("/voicebeta/"));
        assert_eq!(
            std::fs::read(layer.join(&r1.layer_rel_path)).unwrap(),
            b"OggS-beta-1"
        );

        let r2 = &first.entries[&("sample.esm:000100".to_owned(), 2)];
        assert_eq!(
            std::fs::read(layer.join(&r2.layer_rel_path)).unwrap(),
            b"OggS-beta-2"
        );

        // Second run reuses both written files incrementally.
        let second = emit_voice_clips(&source, "fo3", &reqs, &layer).unwrap();
        assert_eq!(second.copied, 0);
        assert_eq!(second.reused, 2);
        assert_eq!(second.entries, first.entries);
    }

    /// Offset-addressed hex (`<offset>: <bytes>`) of a synthetic fixture.
    fn hex_fixture(text: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let (address, payload) = line.split_once(':').unwrap();
            assert_eq!(usize::from_str_radix(address, 16).unwrap(), bytes.len());
            bytes.extend(
                payload
                    .split_whitespace()
                    .map(|byte| u8::from_str_radix(byte, 16).unwrap()),
            );
        }
        bytes
    }

    fn tone_a() -> Vec<u8> {
        hex_fixture(include_str!(
            "../../tests/fixtures/audio/tone-a-mono-22050.ogg.hex"
        ))
    }

    fn click() -> Vec<u8> {
        hex_fixture(include_str!(
            "../../tests/fixtures/audio/click-mono-22050.ogg.hex"
        ))
    }

    fn tone_b_44100() -> Vec<u8> {
        hex_fixture(include_str!(
            "../../tests/fixtures/audio/tone-b-mono-44100.ogg.hex"
        ))
    }

    fn tone_c_mp3() -> Vec<u8> {
        hex_fixture(include_str!(
            "../../tests/fixtures/audio/tone-c-mono-22050.mp3.hex"
        ))
    }

    #[test]
    fn same_format_clips_chain_into_one_engine_sound_and_a_format_change_is_refused() {
        let (a, c) = (tone_a(), click());
        assert_eq!(validate_engine_ogg(&a).unwrap(), (1, 22050));
        assert_eq!(validate_engine_ogg(&c).unwrap(), (1, 22050));

        let chain = chain_engine_oggs(&[a.clone(), c.clone()]).unwrap();
        assert_eq!(chain, [a.as_slice(), c.as_slice()].concat());
        let whole = vault_formats::vorbis::decode_to_mixer(&chain, 1).unwrap();
        let parts = vault_formats::vorbis::decode_to_mixer(&a, 1).unwrap().len()
            + vault_formats::vorbis::decode_to_mixer(&c, 1).unwrap().len();
        assert_eq!(
            whole.len(),
            parts,
            "the chain plays both clips, no gap or overlap"
        );

        let refused = chain_engine_oggs(&[a.clone(), tone_b_44100()]).unwrap_err();
        assert!(refused.to_string().contains("44100 Hz"), "{refused}");
        assert!(chain_engine_oggs(&[a, b"OggS-not-a-stream".to_vec()]).is_err());
        assert!(chain_engine_oggs(&[]).is_err());
    }

    #[test]
    fn emit_slide_narrations_copies_single_chains_multi_and_notes_mismatch_or_video() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let layer = tmp.path().join("layer");
        let (a, c, b) = (tone_a(), click(), tone_b_44100());

        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceAlpha/End_Topic_00000200_1.ogg",
            &c,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_Topic_00000200_1.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_Topic_00000202_1.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_Topic_00000202_2.ogg",
            &c,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_Topic_00000203_1.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_Topic_00000203_2.ogg",
            &b,
        );

        let source = VoiceSource::open(&data).unwrap();
        let slide =
            |stem: &str, narration: &str, info: Option<&str>, video: Option<&str>| SlideEntry {
                stem: stem.to_owned(),
                narration: Some(narration.to_owned()),
                info: info.map(str::to_owned),
                source_video: video.map(str::to_owned),
                ..SlideEntry::default()
            };
        let slides = vec![
            slide("s001", "n001", Some("sample.esm:000200"), None),
            slide("s002", "n002", Some("sample.esm:000201"), None),
            slide("s003", "n003", Some("sample.esm:000202"), None),
            slide("s004", "n004", None, Some("Video/ending.bik")),
            slide("s005", "n005", Some("sample.esm:000203"), None),
        ];

        let rep = emit_slide_narrations(&source, &slides, &layer).unwrap();
        assert_eq!(rep.requested, 5);
        assert_eq!(rep.copied_single, 2, "n001 and the mismatched n005");
        assert_eq!(rep.chained, 1, "n003");
        assert_eq!(rep.missing, 2, "n002 has no clip, n004 is video only");
        let read =
            |n: &str| std::fs::read(layer.join(format!("sound/speech/narrator/{n}.ogg"))).unwrap();
        assert_eq!(read("n001"), a, "the narrator folder is preferred");
        assert_eq!(read("n003"), [a.as_slice(), c.as_slice()].concat());
        assert_eq!(read("n005"), a);
        assert!(
            rep.notes
                .iter()
                .any(|n| n.contains("s005") && n.contains("cannot be chained"))
        );
        assert!(
            rep.notes
                .iter()
                .any(|n| n.contains("s004") && n.contains("accepted difference"))
        );

        let rep2 = emit_slide_narrations(&source, &slides, &layer).unwrap();
        assert_eq!((rep2.copied_single, rep2.chained, rep2.reused), (0, 0, 3));
    }

    #[test]
    fn sound_source_and_emit_music_tracks_copy_ogg_and_mp3_and_skip_what_the_engine_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let layer = tmp.path().join("layer");
        let (ogg, mp3) = (tone_a(), tone_c_mp3());
        assert_eq!(validate_engine_mp3(&mp3).unwrap(), (1, 22050));

        write_loose_file(&data, "Music/Explore/theme01.ogg", &ogg);
        write_loose_file(&data, "Music/Explore/theme02.mp3", &mp3);
        write_loose_file(&data, "Music/Explore/theme03.mp3", b"ID3-fake-mp3");
        write_loose_file(&data, "Music/Explore/theme04.wav", b"RIFF-fake-wav");
        // An earlier run's `.ogg` for an MP3 stem would shadow it in the engine.
        write_loose_file(&layer, "sound/music/trk02.ogg", b"OggS-stale");
        let source = SoundSource::open(&data).unwrap();
        assert!(source.paths().contains("music/explore/theme01.ogg"));
        assert!(source.paths().contains("music/explore/theme02.mp3"));

        let track = |stem: &str, path: &str| MusicTrackRequest {
            stem: stem.to_owned(),
            source_path: path.to_owned(),
        };
        let reqs = vec![
            track("trk01", "Music/Explore/theme01.ogg"),
            track("trk02", "Music/Explore/theme02.mp3"),
            track("trk03", "Music/Explore/theme03.mp3"),
            track("trk04", "Music/Explore/theme04.wav"),
            track("missing1", "Music/Explore/absent.ogg"),
        ];

        let first = emit_music_tracks(&source, &reqs, &layer).unwrap();
        assert_eq!(first.requested, 5);
        assert_eq!((first.copied_ogg, first.copied_mp3), (1, 1));
        assert_eq!(first.missing, 3);
        let music = layer.join("sound/music");
        assert_eq!(std::fs::read(music.join("trk01.ogg")).unwrap(), ogg);
        assert_eq!(std::fs::read(music.join("trk02.mp3")).unwrap(), mp3);
        assert!(
            !music.join("trk02.ogg").exists(),
            "the stale .ogg is removed"
        );
        assert!(!music.join("trk03.mp3").exists());
        assert!(
            first
                .notes
                .iter()
                .any(|n| n.contains("trk03") && n.contains("refused"))
        );
        assert!(
            first
                .notes
                .iter()
                .any(|n| n.contains("trk04") && n.contains(".wav"))
        );

        let second = emit_music_tracks(&source, &reqs, &layer).unwrap();
        assert_eq!(
            (second.copied_ogg, second.copied_mp3, second.reused),
            (0, 0, 2)
        );
    }

    /// Real-install end-to-end verification against `vault_formats::vorbis`
    /// (100% pure-Rust copy-only, zero external tools):
    /// set `MOJAVE_FO3_DATA` and `MOJAVE_FNV_DATA` to the retail `Data/`
    /// folders and run with `--ignored --nocapture`.
    #[test]
    #[ignore = "real-install P8 decode check: set MOJAVE_FO3_DATA and/or MOJAVE_FNV_DATA"]
    fn real_install_p8_voice_narration_and_music_decode_in_the_engine() {
        let tmp = tempfile::tempdir().unwrap();

        for (env_var, prefix) in [("MOJAVE_FO3_DATA", "fo3"), ("MOJAVE_FNV_DATA", "fnv")] {
            let Ok(dir_str) = std::env::var(env_var) else {
                continue;
            };
            let data_dir = PathBuf::from(&dir_str);
            assert!(data_dir.is_dir(), "{env_var}={dir_str} is not a directory");
            let layer = tmp.path().join(prefix);

            // 1. P8.1: resolve & copy real dialogue `.ogg` clips verbatim, decode via vault_formats::vorbis.
            let voice = VoiceSource::open(&data_dir).unwrap();
            assert!(voice.indexed_forms() > 10_000);
            let sample_reqs: Vec<VoiceRequest> = voice
                .indexed_keys()
                .take(5)
                .map(|(plugin, id)| VoiceRequest {
                    info: format!("{plugin}:{id:06x}"),
                    response_index: 0,
                    voice_type: None,
                    prefer_narrator: false,
                })
                .collect();
            let vrep = emit_voice_clips(&voice, prefix, &sample_reqs, &layer).unwrap();
            assert_eq!(vrep.matched, 5);
            for resolved in vrep.entries.values() {
                let bytes = std::fs::read(layer.join(&resolved.layer_rel_path)).unwrap();
                let (ch, rate) = validate_engine_ogg(&bytes).unwrap();
                let pcm = vault_formats::vorbis::decode_to_mixer(&bytes, 1).unwrap();
                assert!(!pcm.is_empty(), "empty PCM for {}", resolved.sound_key);
                println!(
                    "[{prefix}] P8.1 copy-only voice {} ({ch}ch {rate}Hz) -> {} mixer samples OK",
                    resolved.sound_key,
                    pcm.len()
                );
            }

            // 2. P8.3: single-clip narrator `.ogg` copy-only (if present in this install).
            for (plugin, id) in voice.indexed_keys() {
                let info = format!("{plugin}:{id:06x}");
                let clips = voice.resolve_info(&info, None, true);
                if clips.len() == 1 && clips[0].voice_type.contains("narrator") {
                    let slides = vec![SlideEntry {
                        stem: "s_single".to_owned(),
                        narration: Some("n_single".to_owned()),
                        info: Some(info),
                        ..SlideEntry::default()
                    }];
                    let nrep = emit_slide_narrations(&voice, &slides, &layer).unwrap();
                    assert_eq!(nrep.copied_single, 1, "notes: {:?}", nrep.notes);
                    let bytes =
                        std::fs::read(layer.join("sound/speech/narrator/n_single.ogg")).unwrap();
                    let (ch, rate) = validate_engine_ogg(&bytes).unwrap();
                    let pcm = vault_formats::vorbis::decode_to_mixer(&bytes, 1).unwrap();
                    assert!(!pcm.is_empty());
                    println!(
                        "[{prefix}] P8.3 copy-only narration n_single ({ch}ch {rate}Hz) -> {} mixer samples OK",
                        pcm.len()
                    );
                    break;
                }
            }

            // 3. P8.3: a multi-clip narrator `INFO` chains into one engine sound.
            for (plugin, id) in voice.indexed_keys() {
                let info = format!("{plugin}:{id:06x}");
                let clips = voice.resolve_info(&info, None, true);
                if clips.len() > 1 && clips[0].voice_type.contains("narrator") {
                    let raw: Vec<Vec<u8>> =
                        clips.iter().map(|c| voice.read_ogg(c).unwrap()).collect();
                    let Ok(chain) = chain_engine_oggs(&raw) else {
                        continue;
                    };
                    let whole = vault_formats::vorbis::decode_to_mixer(&chain, 1).unwrap();
                    let parts: usize = raw
                        .iter()
                        .map(|c| vault_formats::vorbis::decode_to_mixer(c, 1).unwrap().len())
                        .sum();
                    assert_eq!(whole.len(), parts);
                    println!(
                        "[{prefix}] P8.3 chained narration {info}: {} clips -> {} mixer samples OK",
                        raw.len(),
                        whole.len()
                    );
                    break;
                }
            }

            // 4. P8.4: every `.mp3` music or radio track is one the engine plays.
            let sound = SoundSource::open(&data_dir).unwrap();
            let mp3s: Vec<String> = sound
                .paths()
                .iter()
                .filter(|p| p.ends_with(".mp3"))
                .cloned()
                .collect();
            let mut refused = Vec::new();
            for path in &mp3s {
                let bytes = sound.read_audio(path).unwrap().unwrap();
                if let Err(e) = validate_engine_mp3(&bytes) {
                    refused.push(format!("{path}: {e}"));
                }
            }
            println!(
                "[{prefix}] P8.4 {} .mp3 tracks, {} refused by the engine's decoder",
                mp3s.len(),
                refused.len()
            );
            assert!(refused.is_empty(), "{refused:#?}");
        }
    }
}
