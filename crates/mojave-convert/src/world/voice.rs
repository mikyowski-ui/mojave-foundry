//! Pure-Rust copy-only Ogg Vorbis speech, ending-narration & music emitter
//! (`P8.1`, `P8.3`, `P8.4` copy-only subset per parity plan §9).
//!
//! Targets `vault-engine` `0e86c7d` (Engine Wave 2B-9; SPEC-010 Revision 4),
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

use mir::{GameVariant, Mir};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vault_formats::vorbis::VorbisReader;

use crate::config::{ConvertError, Inputs};
use crate::world::slides::{
    SIM_SLIDES_MANIFEST_REL, SlideEntry, SlidesManifest, VoiceClip, VoiceSource, validate_stem,
};

/// File written under `<out>/` with the world's resolved voice sound keys and
/// per-plugin source-voiced response counts (before `sim` runs).
pub const WORLD_VOICE_FILE: &str = "world-voice.json";

/// Schema version of [`WorldVoiceIndex`].
pub const WORLD_VOICE_SCHEMA_VERSION: u32 = 1;

/// File written under `<out>/` recording emitted speech, ending-narration, and
/// music/radio audio files for a full world build.
pub const WORLD_AUDIO_FILE: &str = "world-audio.json";

/// Schema version of [`WorldAudioSummary`].
pub const WORLD_AUDIO_SCHEMA_VERSION: u32 = 1;

/// Returns the short engine speech-folder prefix (`"fo3"` or `"fnv"`) for `game`.
pub fn game_prefix(game: GameVariant) -> &'static str {
    match game {
        GameVariant::Fallout3 => "fo3",
        GameVariant::FalloutNewVegas => "fnv",
    }
}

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
    /// Unique `(info, response_index, voice_type)` requests processed.
    pub requested: usize,
    /// Requests matched to a valid engine `.ogg` clip.
    pub matched: usize,
    /// Layer `.ogg` files newly written (or updated).
    pub copied: usize,
    /// Layer `.ogg` files already up to date on disk and skipped.
    pub reused: usize,
    /// Requests with no matching or engine-decodable clip in [`VoiceSource`].
    pub missing: usize,
    /// First resolved clip per `(normalized_info_key, response_index)`.
    pub entries: BTreeMap<(String, u32), ResolvedVoice>,
    /// Resolved clips keyed by `(normalized_info_key, response_index, voice_type_lower)`.
    #[serde(default)]
    pub by_voice_type: BTreeMap<(String, u32, String), ResolvedVoice>,
    /// Unmatched or refused `(normalized_info_key, response_index)` pairs.
    pub missing_keys: Vec<(String, u32)>,
    /// Non-fatal diagnostics (e.g. a clip refused by `vault_formats::vorbis`).
    #[serde(default)]
    pub notes: Vec<String>,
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
/// Duplicate `(info, response_index, voice_type)` requests are deduplicated in
/// first-seen order so distinct speaker voice types on shared `INFO` lines each
/// get their own clip. Every clip is checked with [`validate_engine_ogg`]
/// before writing; refused streams are skipped with a note. Existing target
/// files with identical bytes are reused incrementally.
pub fn emit_voice_clips(
    source: &VoiceSource,
    game_prefix: &str,
    requests: &[VoiceRequest],
    layer_root: &Path,
) -> Result<VoiceEmitReport, ConvertError> {
    let mut dedup: BTreeMap<(String, u32, String), &VoiceRequest> = BTreeMap::new();
    for req in requests {
        let vtyp = req
            .voice_type
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let key = (normalize_info_key(&req.info), req.response_index, vtyp);
        dedup.entry(key).or_insert(req);
    }

    let mut report = VoiceEmitReport {
        requested: dedup.len(),
        ..VoiceEmitReport::default()
    };

    for ((info_key, response_index, _vtyp), req) in dedup {
        let clips = source.resolve_info(&req.info, req.voice_type.as_deref(), req.prefer_narrator);
        let Some(clip) = pick_clip(&clips, req.response_index) else {
            report.missing += 1;
            report.missing_keys.push((info_key, response_index));
            continue;
        };
        let bytes = source.read_ogg(clip)?;
        if let Err(e) = validate_engine_ogg(&bytes) {
            report.missing += 1;
            report.missing_keys.push((info_key.clone(), response_index));
            report.notes.push(format!(
                "voice {info_key} resp {response_index}: {} refused by the engine's decoder: {e}",
                clip.ogg_path
            ));
            continue;
        }
        let (sound_key, layer_rel_path) = voice_sound_key(game_prefix, &clip.ogg_path)?;
        let dest = layer_root.join(&layer_rel_path);
        if write_ogg_incremental(&dest, &bytes)? {
            report.copied += 1;
        } else {
            report.reused += 1;
        }
        report.matched += 1;
        let resolved = ResolvedVoice {
            sound_key,
            layer_rel_path,
            source_ogg_path: clip.ogg_path.clone(),
            bytes: bytes.len(),
        };
        report
            .entries
            .entry((info_key.clone(), response_index))
            .or_insert_with(|| resolved.clone());
        report.by_voice_type.insert(
            (info_key, response_index, clip.voice_type.clone()),
            resolved,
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
            if let Err(e) = validate_engine_ogg(&raw_clips[0]) {
                report.missing += 1;
                report.notes.push(format!(
                    "slide {}: narration {narration:?} refused by the engine's decoder: {e}",
                    slide.stem
                ));
                continue;
            }
            (raw_clips.swap_remove(0), false)
        } else {
            match chain_engine_oggs(&raw_clips) {
                Ok(chain) => (chain, true),
                Err(e) => {
                    if let Err(e1) = validate_engine_ogg(&raw_clips[0]) {
                        report.missing += 1;
                        report.notes.push(format!(
                            "slide {}: {narration} has {} clips that cannot be chained ({e}) and clip 1 is refused ({e1})",
                            slide.stem,
                            raw_clips.len()
                        ));
                        continue;
                    }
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

/// Per-plugin response-line counts recorded in [`WorldVoiceIndex`] (for parity
/// Dimension 7: lines with a voice file in the install vs total source
/// responses).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldVoicePluginCounts {
    /// Total `info_responses` rows belonging to this plugin in `records.sqlite`.
    pub total_responses: u64,
    /// Rows with at least one matching `.ogg` clip in the install's voice archives.
    pub voiced_responses: u64,
}

/// One indexed `(info, response_index)` entry in [`WorldVoiceIndex`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldVoiceResponse {
    /// Normalized `INFO` form key (`<plugin>:<6hex>`).
    pub info: String,
    /// 1-based response number (`info_responses.number`).
    pub response_index: u32,
    /// Default engine sound key (`<game_prefix>/v_<12hex>`), preferring the
    /// `INFO`'s explicit speaker voice type when known.
    pub default_sound: String,
    /// Engine sound key per speaker `VTYP` folder (lowercased `VTYP` editor id).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub by_voice_type: BTreeMap<String, String>,
}

/// World-level voice index written to `<out>/world-voice.json` after `extract`
/// and before `sim`, using BSA headers only (zero `.ogg` decoding or copying).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldVoiceIndex {
    pub schema_version: u32,
    pub game_prefix: String,
    pub plugins: BTreeMap<String, WorldVoicePluginCounts>,
    /// Actor base form key (lowercased) -> lowercased `VTYP` editor id.
    pub actors_voice_types: BTreeMap<String, String>,
    /// Sorted voiced `(info, response_index)` entries.
    pub responses: Vec<WorldVoiceResponse>,
}

/// Compact voice-copy summary serialized inside [`WorldAudioSummary`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldVoiceSummary {
    pub requested: usize,
    pub matched: usize,
    pub copied: usize,
    pub reused: usize,
    pub missing: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// One emitted background music or radio track recorded in [`WorldAudioSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldMusicTrack {
    /// Target `1..=8` lowercase ASCII stem (`sound/music/<stem>.{ogg,mp3}`).
    pub stem: String,
    /// `"music"` (`music/...`) or `"radio"` (`sound/songs/...`).
    pub kind: String,
    /// Normalized archive/loose source path.
    pub source_path: String,
}

/// World-level audio emission summary written to `<out>/world-audio.json` on
/// non-`--logic-only` whole-world builds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldAudioSummary {
    pub schema_version: u32,
    pub game_prefix: String,
    pub voice: WorldVoiceSummary,
    pub narration: NarrationEmitReport,
    pub music: MusicEmitReport,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub music_tracks: Vec<WorldMusicTrack>,
}

fn write_json_incremental<T: Serialize>(path: &Path, value: &T) -> Result<(), ConvertError> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|e| fail(format!("serialize {}: {e}", path.display())))?;
    text.push('\n');
    let bytes = text.as_bytes();
    if let Ok(existing) = std::fs::read(path)
        && existing == bytes
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| fail(format!("mkdir {}: {e}", parent.display())))?;
    }
    std::fs::write(path, bytes).map_err(|e| fail(format!("write {}: {e}", path.display())))?;
    Ok(())
}

/// The voice type (lowercase editor id) of each actor base form (lowercase),
/// through its templates.
pub(crate) fn actors_voice_types(
    records: &mir::Records,
) -> Result<BTreeMap<String, String>, ConvertError> {
    let conn = records.connection();

    // 1. VTYP form -> lowercased editor id.
    let mut vtyp_names: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut st = conn
            .prepare(
                "SELECT form, editor_id FROM records WHERE sig = 'VTYP' AND editor_id IS NOT NULL ORDER BY form",
            )
            .map_err(|e| fail(format!("query VTYP records: {e}")))?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| fail(format!("read VTYP records: {e}")))?;
        for row in rows {
            let (form, editor_id) = row.map_err(|e| fail(format!("row VTYP: {e}")))?;
            let folded = editor_id.trim().to_ascii_lowercase();
            if !folded.is_empty() {
                vtyp_names.insert(form.to_ascii_lowercase(), folded);
            }
        }
    }

    // 2. Actor base form -> lowercased VTYP editor id (actor_ai resolved via templates, plus npcs fallback).
    let mut actors_voice_types: BTreeMap<String, String> = BTreeMap::new();
    for query in [
        "SELECT actor, voice FROM actor_ai WHERE voice IS NOT NULL ORDER BY actor",
        "SELECT form, voice FROM npcs WHERE voice IS NOT NULL ORDER BY form",
    ] {
        let mut st = conn
            .prepare(query)
            .map_err(|e| fail(format!("query actor voice types: {e}")))?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| fail(format!("read actor voice types: {e}")))?;
        for row in rows {
            let (actor, voice_form) = row.map_err(|e| fail(format!("row actor voice: {e}")))?;
            if let Some(vtyp) = vtyp_names.get(&voice_form.to_ascii_lowercase()) {
                actors_voice_types
                    .entry(actor.to_ascii_lowercase())
                    .or_insert_with(|| vtyp.clone());
            }
        }
    }
    Ok(actors_voice_types)
}

/// Indexes every voiced `INFO` response in `<mir_dir>/records.sqlite` against
/// the install's voice archives (`VoiceSource::open`) and writes deterministic
/// `<out>/world-voice.json`.
///
/// Reads BSA directory headers only (zero `.ogg` decompression or disk copy),
/// so it runs fast on both full and `--logic-only` world builds before `sim`.
pub fn index_world_voices(
    data_dir: &Path,
    mir_dir: &Path,
    game: GameVariant,
    out: &Path,
) -> Result<WorldVoiceIndex, ConvertError> {
    let prefix = game_prefix(game);
    let voice_source = VoiceSource::open(data_dir)?;
    let mir =
        Mir::open(mir_dir).map_err(|e| fail(format!("open MIR {}: {e}", mir_dir.display())))?;
    let records = mir
        .records()
        .map_err(|e| fail(format!("open records.sqlite: {e}")))?;
    let conn = records.connection();

    // 1, 2. Actor base form -> lowercased VTYP editor id.
    let actors_voice_types = actors_voice_types(&records)?;

    // 3. INFO explicit speaker (ANAM) -> speaker's VTYP editor id when known.
    let mut info_speaker_vtyp: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut st = conn
            .prepare("SELECT form, speaker FROM infos WHERE speaker IS NOT NULL ORDER BY form")
            .map_err(|e| fail(format!("query info speakers: {e}")))?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| fail(format!("read info speakers: {e}")))?;
        for row in rows {
            let (info, speaker) = row.map_err(|e| fail(format!("row info speaker: {e}")))?;
            if let Some(vtyp) = actors_voice_types.get(&speaker.to_ascii_lowercase()) {
                info_speaker_vtyp.insert(info.to_ascii_lowercase(), vtyp.clone());
            }
        }
    }

    // 4. Enumerate all info_responses and match against VoiceSource headers.
    let mut plugins: BTreeMap<String, WorldVoicePluginCounts> = BTreeMap::new();
    let mut responses: Vec<WorldVoiceResponse> = Vec::new();
    let mut seen_response_keys: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut cached_info: Option<(String, Vec<VoiceClip>)> = None;

    {
        let mut st = conn
            .prepare("SELECT info, seq, number FROM info_responses ORDER BY info, seq")
            .map_err(|e| fail(format!("query info_responses: {e}")))?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(|e| fail(format!("read info_responses: {e}")))?;
        for row in rows {
            let (info_raw, seq, number) =
                row.map_err(|e| fail(format!("row info_responses: {e}")))?;
            let info_lower = normalize_info_key(&info_raw);
            let response_index = number
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 0)
                .unwrap_or_else(|| u32::try_from(seq.max(0)).unwrap_or(0) + 1);
            let plugin = info_lower
                .split_once(':')
                .map(|(p, _)| p.to_owned())
                .unwrap_or_default();
            let counts = plugins.entry(plugin).or_default();
            counts.total_responses += 1;

            let clips: &[VoiceClip] = match &cached_info {
                Some((prev, clips)) if prev == &info_lower => clips.as_slice(),
                _ => {
                    let loaded = voice_source.all_clips_for_info(&info_lower);
                    cached_info = Some((info_lower.clone(), loaded));
                    cached_info
                        .as_ref()
                        .map(|(_, c)| c.as_slice())
                        .unwrap_or(&[])
                }
            };

            if clips.is_empty() {
                continue;
            }

            // Group clips by voice_type so pick_clip semantics match emit_voice_clips.
            let mut per_vtyp: BTreeMap<&str, Vec<&VoiceClip>> = BTreeMap::new();
            for clip in clips {
                per_vtyp
                    .entry(clip.voice_type.as_str())
                    .or_default()
                    .push(clip);
            }

            let mut by_voice_type: BTreeMap<String, String> = BTreeMap::new();
            for (vtyp, vclips) in per_vtyp {
                let chosen = vclips
                    .iter()
                    .copied()
                    .find(|c| c.response_index == response_index)
                    .or_else(|| (response_index == 1 && vclips.len() == 1).then(|| vclips[0]));
                if let Some(clip) = chosen {
                    let (sound_key, _) = voice_sound_key(prefix, &clip.ogg_path)?;
                    by_voice_type.insert(vtyp.to_owned(), sound_key);
                }
            }

            if by_voice_type.is_empty() {
                continue;
            }
            counts.voiced_responses += 1;

            if !seen_response_keys.insert((info_lower.clone(), response_index)) {
                continue;
            }

            let default_sound = info_speaker_vtyp
                .get(&info_lower)
                .and_then(|vtyp| by_voice_type.get(vtyp))
                .or_else(|| by_voice_type.values().next())
                .cloned()
                .unwrap_or_default();

            responses.push(WorldVoiceResponse {
                info: info_lower,
                response_index,
                default_sound,
                by_voice_type,
            });
        }
    }

    responses.sort_by(|a, b| {
        a.info
            .cmp(&b.info)
            .then_with(|| a.response_index.cmp(&b.response_index))
    });

    let index = WorldVoiceIndex {
        schema_version: WORLD_VOICE_SCHEMA_VERSION,
        game_prefix: prefix.to_owned(),
        plugins,
        actors_voice_types,
        responses,
    };
    write_json_incremental(&out.join(WORLD_VOICE_FILE), &index)?;
    Ok(index)
}

/// Reads `<out>/world-voice.json` if present and valid.
pub fn read_world_voice_index(out: &Path) -> Option<WorldVoiceIndex> {
    let text = std::fs::read_to_string(out.join(WORLD_VOICE_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Reads `<out>/world-audio.json` if present and valid.
pub fn read_world_audio_summary(out: &Path) -> Option<WorldAudioSummary> {
    let text = std::fs::read_to_string(out.join(WORLD_AUDIO_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Discovers background music (`music/...`) and radio tracks (`sound/songs/...`)
/// in `source` whose extension the engine plays (`.ogg` or `.mp3`), assigning
/// deterministic `1..=8` lowercase ASCII stems (`m_<6hex>` / `r_<6hex>`).
pub fn discover_music_tracks(
    source: &SoundSource,
) -> Result<Vec<(WorldMusicTrack, MusicTrackRequest)>, ConvertError> {
    let mut used_stems: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for path in source.paths() {
        if !(path.ends_with(".ogg") || path.ends_with(".mp3")) {
            continue;
        }
        let (kind, prefix) = if path.starts_with("music/") {
            ("music", 'm')
        } else if path.starts_with("sound/songs/") {
            ("radio", 'r')
        } else {
            continue;
        };
        let digest = Sha256::digest(path.as_bytes());
        let mut stem = format!(
            "{prefix}_{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2]
        );
        if !used_stems.insert(stem.clone()) {
            let mut bump = 1u32;
            loop {
                let candidate = format!(
                    "{prefix}{:02x}{:02x}{:03x}",
                    digest[0],
                    digest[1],
                    bump & 0xfff
                );
                if used_stems.insert(candidate.clone()) {
                    stem = candidate;
                    break;
                }
                bump += 1;
            }
        }
        validate_stem(&stem)?;
        out.push((
            WorldMusicTrack {
                stem: stem.clone(),
                kind: kind.to_owned(),
                source_path: path.clone(),
            },
            MusicTrackRequest {
                stem,
                source_path: path.clone(),
            },
        ));
    }
    Ok(out)
}

/// Scans `<layer_root>/text/english/dialog/*.msg` for sound keys matching
/// `<game_prefix>/v_<12hex>` in `{number}{sound}{text}` lines.
fn scan_referenced_msg_sound_keys(layer_root: &Path, prefix: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let dialog_dir = layer_root.join("text/english/dialog");
    let Ok(entries) = std::fs::read_dir(&dialog_dir) else {
        return keys;
    };
    let needle = format!("{prefix}/v_");
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("msg"))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let trimmed = line.trim();
            let Some(after_first) = trimmed
                .strip_prefix('{')
                .and_then(|s| s.split_once('}'))
                .map(|(_, rest)| rest)
            else {
                continue;
            };
            let Some((sound_field, _)) = after_first
                .strip_prefix('{')
                .and_then(|s| s.split_once('}'))
            else {
                continue;
            };
            let folded = sound_field.trim().to_ascii_lowercase();
            if folded.starts_with(&needle) {
                keys.insert(folded);
            }
        }
    }
    keys
}

/// Emits world speech (`.ogg`), ending-slide narration (`.ogg`, single and
/// chained), and music/radio (`.ogg`/`.mp3`) files into `inputs.mod_dir()` and
/// writes `<out>/world-audio.json`.
pub fn emit_world_audio(inputs: &Inputs) -> Result<WorldAudioSummary, ConvertError> {
    emit_world_audio_at(
        &inputs.data_dir,
        &inputs.mir_dir(),
        inputs.game,
        &inputs.out,
        &inputs.mod_dir(),
    )
}

/// Inner worker for [`emit_world_audio`], callable directly on synthetic
/// fixtures without requiring a full Fallout 2 install.
pub fn emit_world_audio_at(
    data_dir: &Path,
    mir_dir: &Path,
    game: GameVariant,
    out: &Path,
    layer_root: &Path,
) -> Result<WorldAudioSummary, ConvertError> {
    let prefix = game_prefix(game);
    let voice_index = match read_world_voice_index(out) {
        Some(existing) if existing.schema_version == WORLD_VOICE_SCHEMA_VERSION => existing,
        _ => index_world_voices(data_dir, mir_dir, game, out)?,
    };

    let voice_source = VoiceSource::open(data_dir)?;

    // Scope emitted speech clips to voice types of actors placed in the built
    // world (plus narrator folders and any sound key already referenced by
    // lowered `.msg` files), falling back to all indexed voice types when no
    // placement index exists yet.
    let mut active_vtyps: BTreeSet<String> = BTreeSet::new();
    if let Ok(Some(placements)) = crate::placements::read(out) {
        for placed in &placements.placed {
            if let Some(base) = placed.base.as_deref()
                && let Some(vtyp) = voice_index
                    .actors_voice_types
                    .get(&base.to_ascii_lowercase())
            {
                active_vtyps.insert(vtyp.clone());
            }
        }
    }
    let referenced_keys = scan_referenced_msg_sound_keys(layer_root, prefix);
    let scope_by_vtyp = !active_vtyps.is_empty();

    let mut voice_requests: Vec<VoiceRequest> = Vec::new();
    for entry in &voice_index.responses {
        for (vtyp, sound_key) in &entry.by_voice_type {
            if !scope_by_vtyp
                || active_vtyps.contains(vtyp)
                || vtyp.contains("narrator")
                || referenced_keys.contains(sound_key)
            {
                voice_requests.push(VoiceRequest {
                    info: entry.info.clone(),
                    response_index: entry.response_index,
                    voice_type: Some(vtyp.clone()),
                    prefer_narrator: false,
                });
            }
        }
    }

    let voice_report = emit_voice_clips(&voice_source, prefix, &voice_requests, layer_root)?;

    let manifest_path = out.join(SIM_SLIDES_MANIFEST_REL);
    let narration = if manifest_path.is_file() {
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| fail(format!("read {}: {e}", manifest_path.display())))?;
        let manifest = SlidesManifest::from_json_str(&text)?;
        emit_slide_narrations(&voice_source, &manifest.slides, layer_root)?
    } else {
        NarrationEmitReport::default()
    };

    let sound_source = SoundSource::open(data_dir)?;
    let discovered = discover_music_tracks(&sound_source)?;
    let music_tracks: Vec<WorldMusicTrack> = discovered.iter().map(|(m, _)| m.clone()).collect();
    let music_requests: Vec<MusicTrackRequest> =
        discovered.into_iter().map(|(_, req)| req).collect();
    let music = emit_music_tracks(&sound_source, &music_requests, layer_root)?;

    let summary = WorldAudioSummary {
        schema_version: WORLD_AUDIO_SCHEMA_VERSION,
        game_prefix: prefix.to_owned(),
        voice: WorldVoiceSummary {
            requested: voice_report.requested,
            matched: voice_report.matched,
            copied: voice_report.copied,
            reused: voice_report.reused,
            missing: voice_report.missing,
            notes: voice_report.notes,
        },
        narration,
        music,
        music_tracks,
    };
    write_json_incremental(&out.join(WORLD_AUDIO_FILE), &summary)?;
    Ok(summary)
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
        let (a, c) = (tone_a(), click());

        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceAlpha/Quest_Topic_00000100_1.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceBeta/Quest_Topic_00000100_1.ogg",
            &c,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceBeta/Quest_Topic_00000100_2.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/VoiceBeta/Quest_Topic_00000101_1.ogg",
            b"OggS-not-valid-vorbis",
        );

        let source = VoiceSource::open(&data).unwrap();
        let reqs = vec![
            VoiceRequest {
                info: "sample.esm:000100".to_owned(),
                response_index: 1,
                voice_type: Some("VoiceBeta".to_owned()),
                prefer_narrator: false,
            },
            // Duplicate (info, resp, voice_type) request must deduplicate cleanly.
            VoiceRequest {
                info: "SAMPLE.ESM:000100".to_owned(),
                response_index: 1,
                voice_type: Some("VoiceBeta".to_owned()),
                prefer_narrator: false,
            },
            // Same (info, resp) with a distinct VTYP emits its own clip too.
            VoiceRequest {
                info: "sample.esm:000100".to_owned(),
                response_index: 1,
                voice_type: Some("VoiceAlpha".to_owned()),
                prefer_narrator: false,
            },
            VoiceRequest {
                info: "sample.esm:000100".to_owned(),
                response_index: 2,
                voice_type: Some("VoiceBeta".to_owned()),
                prefer_narrator: false,
            },
            // Corrupted stream is refused by validate_engine_ogg and not written.
            VoiceRequest {
                info: "sample.esm:000101".to_owned(),
                response_index: 1,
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
        assert_eq!(first.requested, 5);
        assert_eq!(first.matched, 3);
        assert_eq!(first.copied, 3);
        assert_eq!(first.reused, 0);
        assert_eq!(first.missing, 2);
        assert!(
            first
                .notes
                .iter()
                .any(|n| n.contains("sample.esm:000101") && n.contains("refused")),
            "refused ogg must be noted: {:?}",
            first.notes
        );

        let r_alpha =
            &first.by_voice_type[&("sample.esm:000100".to_owned(), 1, "voicealpha".to_owned())];
        let r_beta =
            &first.by_voice_type[&("sample.esm:000100".to_owned(), 1, "voicebeta".to_owned())];
        assert_ne!(r_alpha.sound_key, r_beta.sound_key);
        assert_eq!(
            std::fs::read(layer.join(&r_alpha.layer_rel_path)).unwrap(),
            a
        );
        assert_eq!(
            std::fs::read(layer.join(&r_beta.layer_rel_path)).unwrap(),
            c
        );

        let r2 = &first.entries[&("sample.esm:000100".to_owned(), 2)];
        assert_eq!(std::fs::read(layer.join(&r2.layer_rel_path)).unwrap(), a);

        // Second run reuses all three written files incrementally.
        let second = emit_voice_clips(&source, "fo3", &reqs, &layer).unwrap();
        assert_eq!(second.copied, 0);
        assert_eq!(second.reused, 3);
        assert_eq!(second.by_voice_type, first.by_voice_type);
    }

    #[test]
    fn world_voice_index_and_audio_orchestrator_emit_speech_narration_and_music() {
        let tmp = tempfile::tempdir().unwrap();
        let fixture_dir = tmp.path().join("fixture");
        let out = tmp.path().join("out");
        let mir_dir = out.join("mir");
        let layer = out.join("mods/mojave");

        let town = mir::fixture::mini_town(&fixture_dir);
        mir::extract(&town.options(&mir_dir, 1)).unwrap();

        let (a, c, mp3) = (tone_a(), click(), tone_c_mp3());
        let data = &town.data_dir;
        // `mini_town` places a 14-byte placeholder `MiniTown - Sounds.bsa` to
        // test that MIR skips sound BSAs; remove it so `SoundSource` scans the
        // loose synthetic tracks below cleanly.
        let _ = std::fs::remove_file(data.join("MiniTown - Sounds.bsa"));
        // INFO 0x867 in minitown.esm has response 1 ("Welcome to town.").
        write_loose_file(
            data,
            "Sound/Voice/minitown.esm/VoiceOne/MTGreeting_00000867_1.ogg",
            &a,
        );
        write_loose_file(
            data,
            "Sound/Voice/minitown.esm/VoiceTwo/MTGreeting_00000867_1.ogg",
            &c,
        );
        // Synthetic ending-slide narrations (1 single-clip + 1 two-clip chain).
        write_loose_file(
            data,
            "Sound/Voice/minitown.esm/UniqueNarrator/End_00000901_1.ogg",
            &a,
        );
        write_loose_file(
            data,
            "Sound/Voice/minitown.esm/UniqueNarrator/End_00000902_1.ogg",
            &a,
        );
        write_loose_file(
            data,
            "Sound/Voice/minitown.esm/UniqueNarrator/End_00000902_2.ogg",
            &c,
        );
        // Synthetic map music (.mp3) and radio song (.ogg).
        write_loose_file(data, "Music/Explore/synth_theme.mp3", &mp3);
        write_loose_file(data, "Sound/Songs/Radio/synth_ballad.ogg", &a);
        write_loose_file(data, "Sound/Songs/Radio/synth_skip.wav", b"RIFF-skip");

        let slides_manifest = out.join(SIM_SLIDES_MANIFEST_REL);
        std::fs::create_dir_all(slides_manifest.parent().unwrap()).unwrap();
        std::fs::write(
            &slides_manifest,
            r#"{
                "slides": [
                    {"stem": "s001", "narration": "n001", "info": "minitown.esm:000901"},
                    {"stem": "s002", "narration": "n002", "info": "minitown.esm:000902"}
                ]
            }"#,
        )
        .unwrap();

        // 1. Voice index runs before sim (header-only, no audio bytes written yet).
        let vidx = index_world_voices(data, &mir_dir, GameVariant::FalloutNewVegas, &out).unwrap();
        assert_eq!(vidx.schema_version, WORLD_VOICE_SCHEMA_VERSION);
        assert_eq!(vidx.game_prefix, "fnv");
        let counts = &vidx.plugins["minitown.esm"];
        assert!(counts.total_responses >= 1);
        assert_eq!(counts.voiced_responses, 1);
        let resp = vidx
            .responses
            .iter()
            .find(|r| r.info == "minitown.esm:000867" && r.response_index == 1)
            .expect("indexed mini_town INFO 0x867");
        assert_eq!(resp.by_voice_type.len(), 2);
        assert!(resp.by_voice_type.contains_key("voiceone"));
        assert!(resp.by_voice_type.contains_key("voicetwo"));
        assert!(read_world_voice_index(&out).is_some());
        assert!(
            !layer.join("sound").exists(),
            "index_world_voices must not copy audio bytes"
        );

        // 2. World audio emitter copies speech, chains narrations, and copies music/radio.
        let summary =
            emit_world_audio_at(data, &mir_dir, GameVariant::FalloutNewVegas, &out, &layer)
                .unwrap();
        assert_eq!(summary.voice.matched, 2);
        assert_eq!(summary.voice.copied, 2);
        assert_eq!(summary.narration.copied_single, 1);
        assert_eq!(summary.narration.chained, 1);
        assert_eq!(summary.music.copied_ogg, 1);
        assert_eq!(summary.music.copied_mp3, 1);
        assert_eq!(summary.music_tracks.len(), 2);
        assert!(read_world_audio_summary(&out).is_some());

        // Verify emitted files decode cleanly with the engine's decoders.
        let n1 = std::fs::read(layer.join("sound/speech/narrator/n001.ogg")).unwrap();
        let n2 = std::fs::read(layer.join("sound/speech/narrator/n002.ogg")).unwrap();
        assert_eq!(n1, a);
        assert_eq!(n2, [a.as_slice(), c.as_slice()].concat());
        assert!(
            !vault_formats::vorbis::decode_to_mixer(&n2, 1)
                .unwrap()
                .is_empty()
        );

        for trk in &summary.music_tracks {
            if trk.kind == "music" {
                assert!(trk.stem.starts_with("m_"));
                let bytes =
                    std::fs::read(layer.join(format!("sound/music/{}.mp3", trk.stem))).unwrap();
                assert_eq!(validate_engine_mp3(&bytes).unwrap(), (1, 22050));
            } else {
                assert_eq!(trk.kind, "radio");
                assert!(trk.stem.starts_with("r_"));
                let bytes =
                    std::fs::read(layer.join(format!("sound/music/{}.ogg", trk.stem))).unwrap();
                assert_eq!(validate_engine_ogg(&bytes).unwrap(), (1, 22050));
            }
        }

        // 3. Re-running reuses every emitted audio file incrementally.
        let second =
            emit_world_audio_at(data, &mir_dir, GameVariant::FalloutNewVegas, &out, &layer)
                .unwrap();
        assert_eq!(second.voice.copied, 0);
        assert_eq!(second.voice.reused, 2);
        assert_eq!(second.narration.copied_single, 0);
        assert_eq!(second.narration.chained, 0);
        assert_eq!(second.narration.reused, 2);
        assert_eq!(second.music.copied_ogg, 0);
        assert_eq!(second.music.copied_mp3, 0);
        assert_eq!(second.music.reused, 2);
    }

    #[test]
    fn slides_populate_mod_dir_emits_single_and_chained_narrator_oggs() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let mod_dir = tmp.path().join("mod");
        let manifest_path = tmp.path().join("endgame-slides.json");
        let (a, c) = (tone_a(), click());

        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_00000301_1.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_00000302_1.ogg",
            &a,
        );
        write_loose_file(
            &data,
            "Sound/Voice/sample.esm/UniqueNarrator/End_00000302_2.ogg",
            &c,
        );
        std::fs::write(
            &manifest_path,
            r#"{
                "slides": [
                    {"stem": "s301", "narration": "n301", "info": "sample.esm:000301"},
                    {"stem": "s302", "narration": "n302", "info": "sample.esm:000302"},
                    {"stem": "s303", "narration": "n303", "source_video": "Video/missing.bik"}
                ]
            }"#,
        )
        .unwrap();

        let summary = crate::world::slides::populate_mod_dir_from_manifest(
            &data,
            &manifest_path,
            &mod_dir,
            None,
            crate::world::slides::DEFAULT_PORTRAIT_SIZE,
        )
        .unwrap();
        assert_eq!(summary.narration_report.requested, 3);
        assert_eq!(summary.narration_report.copied_single, 1);
        assert_eq!(summary.narration_report.chained, 1);
        assert_eq!(summary.narration_report.missing, 1);
        assert_eq!(summary.narration_stems_deferred, 1);
        assert!(mod_dir.join("art/intrface/s301.frm").is_file());
        assert_eq!(
            std::fs::read(mod_dir.join("sound/speech/narrator/n301.ogg")).unwrap(),
            a
        );
        assert_eq!(
            std::fs::read(mod_dir.join("sound/speech/narrator/n302.ogg")).unwrap(),
            [a.as_slice(), c.as_slice()].concat()
        );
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
