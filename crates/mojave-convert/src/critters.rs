//! The critter stage: every distinct human appearance among the slice's
//! actors is posed frame by frame, rendered in the six hex directions,
//! quantized to the Fallout 2 palette and written as one sprite set.
//!
//! Output, under `<out>/critters/`:
//!
//! - `<key>/<suffix>.frm`, one per animation, and `<key>/set.json`, written
//!   last, which marks the set complete (the incremental cache). `<key>` is
//!   the content hash of everything that determines the set.
//! - `anims/<hash>.frm`: every rendered animation by its own content key,
//!   so a set that differs from a cached one in one animation renders only
//!   that one (levels [`AnimationLevel::Combat`] and up).
//! - `index.json`: one entry per actor document, sorted by form.
//! - `report.md` (levels above minimal): one line per set, which
//!   animations are real and which are placeholders.
//!
//! A frame is the actor's parts skinned to one pose of the skeleton and
//! turned to face a hex direction. Root motion is handled per kind:
//!
//! | Kind | Motion | Frames a second |
//! |---|---|---|
//! | stand (`aa`, armed `<w>a`) | none | [`STAND_FPS`] |
//! | walk, run (`ab`, `at`, armed `<w>b`) | a cycle: travel handed to `emit`, which turns it into offsets along the facing's hex step | [`WALK_FPS`] |
//! | dodge, hit, punch, kick, reach, weapon actions | in place: the root is held | [`ACTION_FPS`] |
//! | falls (`ba`, `bb`) and get-ups (`cj`, `ch`) | baked: the body moves in the pixels, offsets stay zero | [`ACTION_FPS`] |
//! | corpses (`ra`, `rb`) | one still, the last fall frame | - |
//!
//! [`AnimationLevel::Minimal`] is the first wave's output, byte for byte:
//! a stand, a walk and nine stills. The other levels resolve the
//! animations the extract found (`mir::human_animation_slots`), fill what
//! is still required with stills (`emit::AnimationSet::fill_placeholders`)
//! and say which is which.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use emit::{Anim, AnimationSet, AttackMode, Need, WeaponCode};
use foundry_render::{Backend, Instance, Projection, Scene, Window};
use mir::{ActorDoc, ActorKind, Mir};
use quantize::{Dither, PaletteMap};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vault_formats::frm::FrmArchive;

use crate::config::{ConvertError, Inputs};
use crate::sprites::MirTextures;

/// Bumped whenever the stage's output for the same inputs would change at
/// [`AnimationLevel::Minimal`]. Kept at the first wave's value so that the
/// minimal level writes what it always wrote.
const STAGE_VERSION: &str = "critters-3";
/// The same for every other level.
const ANIMATED_STAGE_VERSION: &str = "critters-5";
/// The version of the creature rules (rig inference, rigid shapes riding
/// named bones, the fallbacks for missing animations), in a creature
/// set's key only.
/// `creatures-2` (2026-11-27): the lift keeps a creature's colour
/// ([`lift_keeping_colour`]), and a texture the renderer could not find is
/// a note in the set.
/// `creatures-3` (2026-11-30): a creature's strongly coloured pixels keep
/// most of their rendered colour through the lift and the figure tone
/// ([`creature_colour`]).
/// `creatures-4` (2026-12-15): bundled per-game creature rigs
/// (`rigs/<game>.toml`) supply ground-foot and rigid-bone rules, and a
/// creature whose generic ragdoll fails falls back to its death clip or a
/// side roll instead of static placeholders.
/// `creatures-5` (2026-12-26): the cache of rendered animations tells two
/// scales of one creature apart; before, the scale rendered first drew
/// both, so a set written earlier may be of the wrong size.
const CREATURE_RULES: &str = "creatures-5";
/// The version of `set.json` written by the levels above minimal. A set
/// written before has no `schema` field (it reads as 0).
pub const SET_SCHEMA: u32 = 2;
/// Frames a second of the stand; the idle is slow, and a set's size is
/// mostly its stand.
pub const STAND_FPS: u16 = 5;
/// Frames a second of the walk and the run: the engine's default rate.
pub const WALK_FPS: u16 = 10;
/// Frames a second of every one-shot animation (attacks, hits, falls).
pub const ACTION_FPS: u16 = 10;
/// How much wider than life a figure is drawn, about its own upright axis.
/// Fallout 2's figures are stocky; at the map's scale a true human reads
/// thin beside them (owner playtest, 2026-11-20).
pub const GIRTH: f32 = 1.15;
/// Gamma applied to a rendered figure before it is quantized; below 1
/// lifts the mid-tones. The source's outfits are dark, and at this size
/// they read as silhouettes (same playtest).
pub const LIFT_GAMMA: f32 = 0.78;
/// The stand's file suffix.
pub const STAND: &str = "aa";
/// The walk's file suffix.
pub const WALK: &str = "ab";
/// Animations a fight asks for, each one still frame of the stand at the
/// minimal level: hit, the two falls, the two get-ups, the two corpses,
/// punch and kick.
pub const PLACEHOLDERS: [&str; 9] = ["ao", "ba", "bb", "ch", "cj", "ra", "rb", "aq", "ar"];
/// The longest a get-up is allowed to take, in frames: the reversed fall
/// is thinned to it.
const GET_UP_FRAMES: usize = 12;
/// Seconds of a synthesized point (raise to aim) or unpoint.
const POINT_SECONDS: f32 = 0.3;
/// Seconds of automatic fire: the source's short fire loop repeated.
const BURST_SECONDS: f32 = 0.5;
// The bones a human's weapon rides, its upper body starts at and its
// drawn weapon is in are `nif::Rig::human`'s; a creature's are its own
// rig's (`Body::rig`).

/// How many animations a sprite set carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationLevel {
    /// The first wave: a real stand and walk, nine stills of the stand.
    /// Byte-identical to the output before the levels existed.
    Minimal,
    /// What a fight needs: every unarmed animation the source has, the
    /// armed set of the weapon the actor carries, stills for the rest of
    /// `emit::combat_requirements`.
    #[default]
    Combat,
    /// Combat, and the default pistol and rifle sets for every actor.
    Full,
}

impl std::str::FromStr for AnimationLevel {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "minimal" => Ok(Self::Minimal),
            "combat" => Ok(Self::Combat),
            "full" => Ok(Self::Full),
            other => Err(format!("{other}: expected minimal, combat or full")),
        }
    }
}

impl AnimationLevel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Combat => "combat",
            Self::Full => "full",
        }
    }
}

/// Where the falls and corpses come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathSource {
    /// The [`DeathSampler`] (the `ragdoll` crate by default); the game's
    /// knock-down animations when it fails.
    #[default]
    Ragdoll,
    /// The game's knock-down animations only.
    Game,
}

/// How a figure is drawn: the owner's readability knobs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FigureLook {
    /// Horizontal widening about the upright axis ([`GIRTH`]).
    pub girth: f32,
    /// Gamma lift before quantizing ([`LIFT_GAMMA`]).
    pub lift_gamma: f32,
    /// A tone curve applied after the lift; identity by default.
    pub tone: foundry_render::Tone,
    /// A rim around or inside the silhouette after quantizing; none by
    /// default (the owner has not chosen yet).
    pub outline: Option<quantize::RimOptions>,
}

impl Default for FigureLook {
    fn default() -> Self {
        FigureLook {
            girth: GIRTH,
            lift_gamma: LIFT_GAMMA,
            tone: foundry_render::Tone::IDENTITY,
            outline: None,
        }
    }
}

impl FigureLook {
    /// The readable variant: the figure tone of
    /// `foundry_render::ClassTones::readable()` and a dark outer rim
    /// (linear light × 0.45), for the before/after pictures.
    pub fn readable() -> Self {
        FigureLook {
            tone: foundry_render::ClassTones::readable().figures,
            outline: Some(quantize::RimOptions::outer(0.45)),
            ..FigureLook::default()
        }
    }

    fn is_default(&self) -> bool {
        *self == FigureLook::default()
    }

    fn key(&self) -> String {
        let rim = self.outline.map_or_else(
            || "-".to_owned(),
            |r| format!("{}:{}:{}", r.factor, r.width, r.outer),
        );
        let t = self.tone;
        format!(
            "girth {} lift {} tone {} {} {} {} rim {rim}",
            self.girth, self.lift_gamma, t.gain, t.gamma, t.saturation, t.contrast
        )
    }
}

/// How a walk or run cycle's travel meets the hex grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stride {
    /// The travel the animation has, not widened with the figure (the
    /// first wave's rule): the feet, drawn [`FigureLook::girth`] wider,
    /// slide back by the difference. The default: measured on the real
    /// walks, [`Stride::Matched`] gains under 1 pixel a cycle on the walk
    /// and loses 2 on the run (the source's own feet move while planted),
    /// so the first wave's rule stays.
    #[default]
    Exact,
    /// The travel widened with the figure, so a foot planted in the
    /// source keeps its place on screen; a cycle covers `girth` times the
    /// source's ground.
    Matched,
    /// [`Stride::Matched`] scaled so a cycle covers a whole number of
    /// hexes (at least one): cycles start on hex centres, the feet slide
    /// by the difference.
    WholeHexes,
}

/// A fall the death sampler is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fall {
    /// Onto the back (`ba`, corpse `ra`).
    Back,
    /// Onto the front (`bb`, corpse `rb`).
    Front,
}

/// Physics falls: from a standing pose to a pose at rest on flat ground.
pub trait DeathSampler: Send + Sync {
    /// Poses in the skeleton's root space, `sample_rate` a second, the
    /// first `start`, the last at rest; the body moves away from where it
    /// stood (the travel is in the poses, not in [`nif::Pose::travel`]).
    fn fall(
        &self,
        skeleton: &nif::Skeleton,
        start: &nif::Pose,
        fall: Fall,
        seed: u64,
        sample_rate: f32,
    ) -> Result<Vec<nif::Pose>, String>;
    /// Part of every cache key the falls go into.
    fn name(&self) -> String;
    /// [`DeathSampler::fall`] for a creature, whose skeleton may fit no
    /// human spec; the same by default.
    fn creature_fall(
        &self,
        skeleton: &nif::Skeleton,
        start: &nif::Pose,
        fall: Fall,
        seed: u64,
        sample_rate: f32,
    ) -> Result<Vec<nif::Pose>, String> {
        self.fall(skeleton, start, fall, seed, sample_rate)
    }
}

/// [`DeathSampler`] by the `ragdoll` crate: the humanoid spec, the fall
/// presets, at most 3.5 s. For a creature
/// ([`DeathSampler::creature_fall`]) a skeleton the humanoid spec does not
/// fit gets the crate's generic spec of its own bone tree
/// ([`ragdoll::RagdollSpec::generic`], at most [`GENERIC_BODIES`]
/// bodies); a human's falls are as before.
#[derive(Debug, Clone, Copy, Default)]
pub struct RagdollSampler;

impl DeathSampler for RagdollSampler {
    fn fall(
        &self,
        skeleton: &nif::Skeleton,
        start: &nif::Pose,
        fall: Fall,
        seed: u64,
        sample_rate: f32,
    ) -> Result<Vec<nif::Pose>, String> {
        let spec = ragdoll::RagdollSpec::humanoid();
        let preset = match fall {
            Fall::Back => ragdoll::Preset::FallBackward,
            Fall::Front => ragdoll::Preset::FallForward,
        };
        let impulse = ragdoll::Impulse::preset(preset);
        let clip = ragdoll::simulate(skeleton, start, &spec, &impulse, seed, 3.5, sample_rate)
            .map_err(|e| e.to_string())?;
        Ok(clip.poses)
    }

    fn creature_fall(
        &self,
        skeleton: &nif::Skeleton,
        start: &nif::Pose,
        fall: Fall,
        seed: u64,
        sample_rate: f32,
    ) -> Result<Vec<nif::Pose>, String> {
        let generic = |why: String| {
            let preset = match fall {
                Fall::Back => ragdoll::Preset::FallBackward,
                Fall::Front => ragdoll::Preset::FallForward,
            };
            let impulse = ragdoll::Impulse::preset(preset);
            let spec = ragdoll::RagdollSpec::generic(skeleton, GENERIC_BODIES)
                .map_err(|e| format!("{why}generic ragdoll: {e}"))?;
            ragdoll::simulate(skeleton, start, &spec, &impulse, seed, 3.5, sample_rate)
                .map(|clip| clip.poses)
                .map_err(|e| format!("{why}generic ragdoll: {e}"))
        };
        self.fall(skeleton, start, fall, seed, sample_rate)
            .or_else(|humanoid| generic(format!("{humanoid}; ")))
    }

    fn name(&self) -> String {
        "ragdoll humanoid 3.5s".to_owned()
    }
}

/// Whether a creature stands upright: in its stand's first pose, its
/// rig's head is further above its upper body than ahead of it or beside
/// it (a robot on two legs), not the other way (a beast on four legs, an
/// insect). Without both bones: its bones span more height than ground.
fn upright(body: &Body) -> bool {
    let pose = nif::pose(&body.skeleton, &body.stand, 0.0);
    let at = |bone: Option<u32>| {
        bone.and_then(|b| pose.world.get(b as usize))
            .map(|m| [m[0][3], m[1][3], m[2][3]])
    };
    if let (Some(head), Some(spine)) = (at(body.bones.head), at(body.bones.upper_body)) {
        let rise = head[2] - spine[2];
        let reach = ((head[0] - spine[0]).powi(2) + (head[1] - spine[1]).powi(2)).sqrt();
        return rise > reach;
    }
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for m in &pose.world {
        for k in 0..3 {
            lo[k] = lo[k].min(m[k][3]);
            hi[k] = hi[k].max(m[k][3]);
        }
    }
    let height = hi[2] - lo[2];
    let ground = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    height.is_finite() && height > ground
}

/// Seconds a creature's procedural fall takes to roll onto its side.
const ROLL_SECONDS: f32 = 0.8;

/// The most bodies a generic (creature) ragdoll has.
pub const GENERIC_BODIES: usize = 16;

/// Everything the stage takes beyond [`Inputs`]. The default is what
/// `all` does.
#[derive(Clone)]
pub struct CritterOptions {
    pub level: AnimationLevel,
    pub look: FigureLook,
    pub deaths: DeathSource,
    pub stride: Stride,
    /// The Fallout 2 weapon code and attack modes of a carried weapon, by
    /// the weapon's form key (`mir::FormKey` text), as the rebalance
    /// classifies it. A weapon not listed takes [`family_weapon`] of its
    /// animation family.
    pub weapon_codes: BTreeMap<String, (WeaponCode, [AttackMode; 2])>,
    /// Render only the actors with these editor ids (any case); empty
    /// renders all. The others are in the index with a reason.
    pub only: Vec<String>,
    /// The falls; [`RagdollSampler`] by default.
    pub sampler: Arc<dyn DeathSampler>,
    /// Rigs stated for creature skeletons, by normalised skeleton path
    /// (lowercase, `\` separators); a creature whose skeleton is not
    /// listed gets [`nif::Rig::infer`]. Humans always use
    /// [`nif::Rig::human`]. [`CritterOptions::for_run`] reads them from
    /// `rigs/<game>.toml` ([`load_rigs`]).
    pub rigs: BTreeMap<String, nif::Rig>,
}

impl Default for CritterOptions {
    fn default() -> Self {
        CritterOptions {
            level: AnimationLevel::default(),
            look: FigureLook::default(),
            deaths: DeathSource::default(),
            stride: Stride::default(),
            weapon_codes: BTreeMap::new(),
            only: Vec::new(),
            sampler: Arc::new(RagdollSampler),
            rigs: BTreeMap::new(),
        }
    }
}

impl std::fmt::Debug for CritterOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CritterOptions")
            .field("level", &self.level)
            .field("look", &self.look)
            .field("deaths", &self.deaths)
            .field("stride", &self.stride)
            .field("weapon_codes", &self.weapon_codes)
            .field("only", &self.only)
            .field("sampler", &self.sampler.name())
            .field("rigs", &self.rigs)
            .finish()
    }
}

/// The default Fallout 2 weapon code and modes of a source animation
/// family (`mir::weapon_family`), the rebalance's choices for the
/// family's usual class: pistols single shot, automatic rifles single
/// and burst, rifles (Fallout 2's rifle letter, `emit`'s
/// [`WeaponCode::Shotgun`]) single, heavy weapons burst, one-hand melee a
/// club's swing, two-hand melee a sledge's swing. `None` for hand to
/// hand, thrown weapons and mines.
pub fn family_weapon(family: &str) -> Option<(WeaponCode, [AttackMode; 2])> {
    use AttackMode as M;
    Some(match family {
        "1hm" => (WeaponCode::Club, [M::Swing, M::None]),
        "2hm" => (WeaponCode::Hammer, [M::Swing, M::None]),
        "1hp" => (WeaponCode::Pistol, [M::Single, M::None]),
        "2ha" => (WeaponCode::Smg, [M::Single, M::Burst]),
        "2hr" => (WeaponCode::Shotgun, [M::Single, M::None]),
        "2hh" => (WeaponCode::Minigun, [M::Burst, M::None]),
        "2hl" => (WeaponCode::Launcher, [M::Single, M::None]),
        _ => return None,
    })
}

/// What `<key>/set.json` records about one sprite set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CritterSetMeta {
    /// [`SET_SCHEMA`]; absent (0) in a set of the minimal level or one
    /// written before levels existed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub schema: u32,
    pub appearance: String,
    /// The first actor that needed the set, for people reading the file.
    pub label: String,
    pub stand_frames: usize,
    pub walk_frames: usize,
    /// Source units the walk travels in one cycle.
    pub walk_cycle_units: f32,
    /// Every animation suffix written.
    pub animations: Vec<String>,
    /// Texture paths the parts name that the extraction does not hold.
    pub missing_textures: Vec<String>,
    /// The level the set was made at; absent for minimal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<AnimationLevel>,
    /// Per real animation: where it came from, its frames and action
    /// frame. Empty for minimal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub real: BTreeMap<String, AnimationNote>,
    /// Animations that are a still of the stand. Empty for minimal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placeholders: Vec<String>,
    /// The weapon codes with an armed set, and the model drawn in hand.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub weapons: BTreeMap<String, String>,
    /// Bytes of all the set's files.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub bytes: u64,
    /// A creature's rig ([`nif::Rig::key`]); absent for a human.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<String>,
    /// A creature's notes: the animations made from others, the shapes
    /// left out. Absent for a human (its notes are in the stage's lines).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// One real animation of a set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationNote {
    /// What it was made from: a source slot and file stem, `ragdoll`, or
    /// `reversed ba`.
    pub source: String,
    pub frames: usize,
    pub fps: u16,
    /// The FRM's action frame.
    pub action_frame: u16,
}

/// One row of `index.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CritterEntry {
    /// The actor base's form key.
    pub actor: String,
    pub editor_id: Option<String>,
    pub name: Option<String>,
    pub female: bool,
    pub health: i32,
    /// The hit points of a person whose figures the source works out
    /// (contracts 14.97); `None` when `health` is the whole figure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worked_health: Option<i32>,
    /// The sprite set's key; `<key>/set.json` exists when `error` is `None`.
    pub set: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrittersSummary {
    pub actors: usize,
    pub sets: usize,
    pub rendered: usize,
    pub reused: usize,
    pub failed: usize,
    /// One line per set rendered by this run: real and placeholder
    /// animations, frames, bytes and wall-clock seconds. Not written
    /// anywhere (the seconds differ run to run); `report.md` has the rest.
    pub lines: Vec<String>,
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> ConvertError + '_ {
    move |source| ConvertError::Io {
        path: path.to_owned(),
        source,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The source yaw (a reference's rotation about Z) that faces each hex
/// direction, in FRM order: NE, E, SE, SW, W, NW.
///
/// The mapping is the map builder's own, so a critter is rendered facing
/// exactly the way it is placed.
pub fn direction_yaws(inputs: &Inputs) -> Result<[f32; 6], ConvertError> {
    let stage = |e: &dyn std::fmt::Display| ConvertError::stage("critters", e);
    let projection = Projection::new(&inputs.calibration).map_err(|e| stage(&e))?;
    let window = mir::MapWindow::from_center(inputs.slice.center(), projection.tile_units());
    let frame = map_builder::walk::Frame::new(&window, &projection).map_err(|e| stage(&e))?;
    let mut yaws = [0.0f32; 6];
    for (direction, yaw) in yaws.iter_mut().enumerate() {
        *yaw = frame.yaw_of_orientation(direction as u8).ok_or_else(|| {
            stage(&format!(
                "hex direction {direction} has no ground direction"
            ))
        })?;
    }
    Ok(yaws)
}

/// The transform of a figure facing `yaw` at `scale`: widened by `girth`
/// about its upright axis, then turned.
fn figure_transform_with(yaw: f32, scale: f32, girth: f32) -> [[f32; 4]; 3] {
    let mut matrix = mir::Transform {
        position: [0.0; 3],
        rotation: [0.0, 0.0, yaw],
        scale,
    }
    .matrix();
    for row in &mut matrix {
        row[0] *= girth;
        row[1] *= girth;
    }
    matrix
}

/// [`figure_transform_with`] at [`GIRTH`].
fn figure_transform(yaw: f32, scale: f32) -> [[f32; 4]; 3] {
    figure_transform_with(yaw, scale, GIRTH)
}

/// Lifts the mid-tones of every opaque pixel by `gamma`.
fn lift_with(rgba: &mut [u8], gamma: f32) {
    let table: [u8; 256] = std::array::from_fn(|v| {
        ((v as f32 / 255.0).powf(gamma) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    });
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if pixel[3] != 0 {
            for channel in &mut pixel[..3] {
                *channel = table[usize::from(*channel)];
            }
        }
    }
}

/// One note per texture the renderer could not find or use: those faces
/// are drawn the renderer's neutral mid-grey, never a debug colour, and
/// the set says so (`set.json` `notes` of a creature, the stage's line of
/// every set).
fn missing_texture_notes(missing: &[String]) -> Vec<String> {
    missing
        .iter()
        .map(|path| format!("texture not found: {path} (drawn neutral grey)"))
        .collect()
}

/// Lifts the mid-tones of every opaque pixel by [`LIFT_GAMMA`].
fn lift(rgba: &mut [u8]) {
    lift_with(rgba, LIFT_GAMMA);
}

/// A creature's lift: the pixel's luma is lifted by `gamma` and its three
/// channels are scaled together to the new luma (each capped at 255), so
/// the hue and the channels' ratios stay the source's. [`lift_with`] lifts
/// each channel apart, which on a strongly coloured hide (a brahmin's
/// red-brown) raises the weak channels most and washes it out towards
/// pink; the people's outfits are near grey, where the two agree.
fn lift_keeping_colour(rgba: &mut [u8], gamma: f32) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if pixel[3] == 0 {
            continue;
        }
        let [r, g, b] = [0, 1, 2].map(|k| f32::from(pixel[k]) / 255.0);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if luma <= 0.0 {
            continue;
        }
        let gain = luma.powf(gamma) / luma;
        for (k, v) in [r, g, b].into_iter().enumerate() {
            pixel[k] = (v * gain * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// A creature pixel whose Oklab saturation (chroma over lightness) is at
/// most this takes the lift and the figure tone in full, as a person's
/// grey outfit does ([`creature_colour`]).
const CREATURE_GREY_SATURATION: f64 = 0.08;
/// From this saturation on a creature pixel keeps [`CREATURE_KEEP`] of
/// its rendered colour ([`creature_colour`]); between the two, a share in
/// proportion.
const CREATURE_FULL_SATURATION: f64 = 0.16;
/// The share of its rendered colour a fully saturated creature pixel
/// keeps ([`creature_colour`]).
const CREATURE_KEEP: f64 = 0.75;

/// A creature's colour after the lift and the tone: `rendered` is the
/// render before either, `lifted` the same pixels after
/// [`lift_keeping_colour`] and the look's tone, changed in place.
///
/// Both raise lightness and chroma together, so a saturated dark hide (a
/// brahmin's red-brown, Oklab lightness about 0.3) comes out a light,
/// vivid red-orange. The palette's red-brown ramp stops near lightness
/// 0.5; above it at that hue there are only the skin ramp and the pink and
/// pure-red ramps, so the hide quantizes to salmon with pink and red
/// specks. Each strongly coloured pixel is therefore pulled back towards
/// its rendered colour, by a share that grows with its saturation
/// ([`CREATURE_GREY_SATURATION`] to [`CREATURE_FULL_SATURATION`], at most
/// [`CREATURE_KEEP`]). Near-grey pixels (robots, metal, a mirelurk's
/// shell) are left exactly as lifted.
fn creature_colour(rendered: &[u8], lifted: &mut [u8]) {
    let span = CREATURE_FULL_SATURATION - CREATURE_GREY_SATURATION;
    for (source, out) in rendered
        .as_chunks::<4>()
        .0
        .iter()
        .zip(lifted.as_chunks_mut::<4>().0)
    {
        if source[3] == 0 {
            continue;
        }
        let [lightness, a, b] = quantize::oklab_from_rgb8([source[0], source[1], source[2]]);
        if lightness <= 0.0 {
            continue;
        }
        let saturation = (a * a + b * b).sqrt() / lightness;
        let keep = ((saturation - CREATURE_GREY_SATURATION) / span).clamp(0.0, 1.0) * CREATURE_KEEP;
        if keep <= 0.0 {
            continue;
        }
        for k in 0..3 {
            let (from, to) = (f64::from(out[k]), f64::from(source[k]));
            out[k] = (from + (to - from) * keep).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// The animation times of `frames` evenly spaced frames over `duration`.
fn frame_times(duration: f32, fps: u16) -> Vec<f32> {
    let count = ((duration * f32::from(fps)).round() as usize).max(1);
    (0..count)
        .map(|k| duration * k as f32 / count as f32)
        .collect()
}

/// The times of a one-shot animation: its first and its last pose
/// included, about `fps` apart.
fn once_times(duration: f32, fps: u16) -> Vec<f32> {
    let duration = if duration.is_finite() {
        duration.max(0.0)
    } else {
        0.0
    };
    let count = ((duration * f32::from(fps)).round() as usize + 1).max(2);
    (0..count)
        .map(|k| duration * k as f32 / (count - 1) as f32)
        .collect()
}

struct Shared<'a> {
    mir: &'a Mir,
    map: &'a PaletteMap,
    projection: Projection,
    yaws: [f32; 6],
    /// Everything but the actor, hashed once.
    key_prefix: Vec<u8>,
    dir: PathBuf,
}

/// The bone rigid head pieces (hair, hats) ride.
const HEAD_BONE: &str = "Bip01 Head";

/// One mesh of an actor's body.
struct Part {
    mesh: nif::StaticMesh,
    /// Drawn with the hair colour multiplied in.
    tinted: bool,
    /// How it follows the skeleton.
    ride: Ride,
}

/// How a part follows the skeleton.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ride {
    /// Through its skin; a rigid part ([`nif::RigidRule::Head`]) carried
    /// by the head, as a human's hair and hats.
    Skin,
    /// A rigid part modelled in this bone's own space
    /// ([`nif::RigidRule::NamedBone`]).
    Bone(u32),
}

/// An actor's parts, ready to pose.
struct Body {
    skeleton: nif::Skeleton,
    stand: nif::Animation,
    walk: nif::Animation,
    parts: Vec<Part>,
    head: Option<u32>,
    /// The skeleton's own pose.
    rest: nif::Pose,
    hair: Option<[u8; 3]>,
    /// Which bones play which part ([`nif::Rig::human`] for every human).
    rig: nif::Rig,
    /// `rig` as bone indexes.
    bones: nif::ResolvedRig,
    /// A creature's own scale (`BNAM`); 1 for a human.
    scale: f32,
    /// A creature: the stage's creature rules apply (fallbacks for the
    /// animations it lacks, rig in the cache keys).
    creature: bool,
    /// Rigid shapes left out because they name no bone, for the report.
    dropped: Vec<String>,
}

/// Applies a 3 × 4 matrix to a mesh's positions and normals.
fn transform_mesh(mesh: &mut nif::StaticMesh, matrix: &[[f32; 4]; 3]) {
    for primitive in &mut mesh.primitives {
        for p in &mut primitive.positions {
            *p = [0, 1, 2].map(|r| {
                matrix[r][0] * p[0] + matrix[r][1] * p[1] + matrix[r][2] * p[2] + matrix[r][3]
            });
        }
        for n in primitive.normals.iter_mut().flatten() {
            let v =
                [0, 1, 2].map(|r| matrix[r][0] * n[0] + matrix[r][1] * n[1] + matrix[r][2] * n[2]);
            let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if length > 0.0 {
                *n = v.map(|c| c / length);
            }
        }
    }
}

impl Body {
    /// Every part in `pose`: skinned parts through their skin, rigid ones
    /// (hair, hats, which are modelled around the head bone) carried by
    /// the head.
    fn posed(&self, pose: &nif::Pose) -> Vec<nif::StaticMesh> {
        self.parts
            .iter()
            .map(|part| {
                if let Ride::Bone(bone) = part.ride {
                    let mut mesh = part.mesh.clone();
                    if let Some(matrix) = pose.world.get(bone as usize) {
                        transform_mesh(&mut mesh, matrix);
                    }
                    return mesh;
                }
                if part.mesh.primitives.iter().any(|p| p.skin.is_some()) {
                    return nif::skin(&part.mesh, &self.skeleton, pose);
                }
                let Some(matrix) = self.head.and_then(|head| {
                    // A rigid piece is modelled upright around the head
                    // bone's origin, not in the bone's own turned axes:
                    // undo the bone's rest rotation, then follow the pose.
                    let posed = pose.world.get(head as usize)?;
                    let rest = self.rest.world.get(head as usize)?;
                    let mut matrix = *posed;
                    for r in 0..3 {
                        for c in 0..3 {
                            matrix[r][c] = (0..3).map(|k| posed[r][k] * rest[c][k]).sum::<f32>();
                        }
                    }
                    Some(matrix)
                }) else {
                    return part.mesh.clone();
                };
                let mut mesh = part.mesh.clone();
                transform_mesh(&mut mesh, &matrix);
                mesh
            })
            .collect()
    }

    /// The scene of `posed` parts turned by `transform`.
    fn scene<'a>(
        &self,
        posed: &'a [nif::StaticMesh],
        transform: [[f32; 4]; 3],
        plain: &'a dyn foundry_render::TextureSource,
        tinted: &'a dyn foundry_render::TextureSource,
    ) -> Scene<'a> {
        Scene {
            anchor: [0.0; 3],
            instances: posed
                .iter()
                .zip(&self.parts)
                .map(|(mesh, part)| {
                    Instance::new(mesh, transform, if part.tinted { tinted } else { plain })
                })
                .collect(),
        }
    }
}

/// Textures with a colour multiplied in: hair, which the source game
/// stores pale and tints per actor.
struct Tinted<'a> {
    inner: &'a MirTextures<'a>,
    tint: Option<[u8; 3]>,
}

impl foundry_render::TextureSource for Tinted<'_> {
    fn texture(&self, path: &str) -> Option<std::borrow::Cow<'_, foundry_render::Texture>> {
        let texture = self.inner.texture(path)?;
        let Some(tint) = self.tint else {
            return Some(texture);
        };
        let mut texture = texture.into_owned();
        for pixel in texture.rgba.as_chunks_mut::<4>().0 {
            for k in 0..3 {
                pixel[k] = (u16::from(pixel[k]) * u16::from(tint[k]) / 255) as u8;
            }
        }
        Some(std::borrow::Cow::Owned(texture))
    }
}

/// Geometry the source game hides until a limb comes off.
fn is_gore(primitive: &nif::Primitive) -> bool {
    primitive.name.to_ascii_lowercase().starts_with("meatcap")
        || primitive
            .material
            .textures
            .first()
            .is_some_and(|path| path.contains("\\gore\\"))
}

// ---------------------------------------------------------------------
// Clips: the poses of one animation, before rendering.

/// How a clip's root motion reaches the FRM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipMotion {
    /// A loop that walks: travel per frame along the hex step.
    Cycle,
    /// Root held; no travel.
    InPlace,
    /// The body moves in the pixels ([`emit::Motion::Baked`]).
    Baked,
}

/// One pose to render.
#[derive(Debug, Clone)]
struct Sample {
    pose: nif::Pose,
    /// Draw the weapon in hand.
    weapon: bool,
}

/// One animation's poses and how to write them.
#[derive(Clone)]
struct Clip {
    anim: Anim,
    weapon: WeaponCode,
    fps: u16,
    motion: ClipMotion,
    samples: Vec<Sample>,
    /// The contact sample (an attack's `Hit`), for the action frame.
    contact: Option<usize>,
    /// Raise the figure so no vertex is below the ground.
    clamp_ground: bool,
    /// What it was made from, for the report.
    source: String,
    /// Everything that determines its frames beyond the body and the
    /// look: part of its cache key.
    key: String,
    /// The weapon model drawn while `Sample::weapon` is set.
    weapon_mesh: Option<String>,
    /// The root travel of one whole cycle (walks and runs), root axes.
    cycle: [f32; 2],
}

/// The nearest sample index to `time` among `times`.
fn nearest(times: &[f32], time: f32) -> Option<usize> {
    times
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1 - time)
                .abs()
                .partial_cmp(&(b.1 - time).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
}

/// A pose with its travel moved into the matrices (root-space X and Y),
/// so the body is drawn where the root has gone.
fn baked(mut pose: nif::Pose) -> nif::Pose {
    let [x, y] = pose.travel;
    for m in &mut pose.world {
        m[0][3] += x;
        m[1][3] += y;
    }
    pose.travel = [0.0; 2];
    pose
}

/// The animations of one actor document and the body's skeleton.
struct Sources<'a> {
    mir: Option<&'a Mir>,
    hashes: &'a BTreeMap<String, String>,
    cache: RefCell<BTreeMap<String, Option<Arc<nif::Animation>>>>,
}

impl Sources<'_> {
    fn get(&self, slot: &str) -> Option<(Arc<nif::Animation>, String)> {
        let hash = self.hashes.get(slot)?;
        let mir = self.mir?;
        let mut cache = self.cache.borrow_mut();
        let entry = cache
            .entry(slot.to_owned())
            .or_insert_with(|| mir.animation(hash).ok().map(Arc::new));
        entry.clone().map(|a| (a, hash.clone()))
    }
}

/// A short name of an animation for the report: the sequence name.
fn source_name(slot: &str, animation: &nif::Animation) -> String {
    if animation.name.is_empty() {
        slot.to_owned()
    } else {
        format!("{slot} ({})", animation.name)
    }
}

/// Everything about one armed set.
#[derive(Debug, Clone)]
struct ArmedSet {
    code: WeaponCode,
    modes: [AttackMode; 2],
    family: String,
    /// Mesh hash of the model drawn in hand.
    mesh: Option<String>,
    path: String,
}

/// Builds the clips of a set. `None` entries of the result are
/// animations the source lacks.
struct ClipMaker<'a> {
    body: &'a Body,
    sources: Sources<'a>,
    options: &'a CritterOptions,
    seed: u64,
    notes: RefCell<Vec<String>>,
}

impl ClipMaker<'_> {
    fn skeleton(&self) -> &nif::Skeleton {
        &self.body.skeleton
    }

    /// A looping animation: stand-like (`InPlace`) or walking (`Cycle`).
    #[allow(clippy::too_many_arguments)]
    fn looping(
        &self,
        anim: Anim,
        weapon: WeaponCode,
        animation: &nif::Animation,
        hash: &str,
        fps: u16,
        walking: bool,
        source: String,
    ) -> Clip {
        let times = frame_times(animation.duration, fps);
        let samples = times
            .iter()
            .map(|&t| Sample {
                pose: nif::pose(self.skeleton(), animation, t),
                weapon: weapon != WeaponCode::Unarmed,
            })
            .collect();
        let cycle = nif::pose(self.skeleton(), animation, animation.duration).travel;
        Clip {
            anim,
            weapon,
            fps,
            motion: if walking {
                ClipMotion::Cycle
            } else {
                ClipMotion::InPlace
            },
            samples,
            contact: None,
            clamp_ground: false,
            source,
            key: format!("loop {hash} {fps} {walking}"),
            weapon_mesh: None,
            cycle,
        }
    }

    /// A one-shot in place, its contact at the `Hit` key or `contact`
    /// (a fraction of the length) without one.
    fn once(
        &self,
        anim: Anim,
        weapon: WeaponCode,
        slot: &str,
        contact: Option<f32>,
    ) -> Option<Clip> {
        let (animation, hash) = self.sources.get(slot)?;
        let times = once_times(animation.duration, ACTION_FPS);
        let samples = times
            .iter()
            .map(|&t| Sample {
                pose: nif::pose(self.skeleton(), &animation, t),
                weapon: weapon != WeaponCode::Unarmed,
            })
            .collect();
        let hit = animation
            .text_key_time("hit")
            .or_else(|| contact.map(|f| f * animation.duration));
        Some(Clip {
            anim,
            weapon,
            fps: ACTION_FPS,
            motion: ClipMotion::InPlace,
            samples,
            contact: hit.and_then(|t| nearest(&times, t)),
            clamp_ground: false,
            source: source_name(slot, &animation),
            key: format!("once {hash} {contact:?}"),
            weapon_mesh: None,
            cycle: [0.0; 2],
        })
    }

    /// The armed stand: the family's aim, looping.
    fn armed_stand(&self, set: &ArmedSet) -> Option<Clip> {
        let slot = format!("{}.stand", set.family);
        let (animation, hash) = self.sources.get(&slot)?;
        Some(self.looping(
            Anim::Stand,
            set.code,
            &animation,
            &hash,
            STAND_FPS,
            false,
            source_name(&slot, &animation),
        ))
    }

    /// The armed walk: the family's own forward walk, or the legs of the
    /// unarmed walk under the upper body of the family's aim (Fallout 3
    /// has armed walks for one-hand weapons only).
    fn armed_walk(&self, set: &ArmedSet, walk_hash: &str) -> Option<Clip> {
        let slot = format!("{}.walk", set.family);
        if let Some((animation, hash)) = self.sources.get(&slot) {
            return Some(self.looping(
                Anim::Walk,
                set.code,
                &animation,
                &hash,
                WALK_FPS,
                true,
                source_name(&slot, &animation),
            ));
        }
        let (aim, aim_hash) = self.sources.get(&format!("{}.stand", set.family))?;
        let walk = &self.body.walk;
        let upper = self.body.rig.upper_body.as_str();
        let mask = nif::subtree_mask(self.skeleton(), upper);
        let times = frame_times(walk.duration, WALK_FPS);
        let samples = times
            .iter()
            .map(|&t| Sample {
                pose: nif::compose(
                    self.skeleton(),
                    &nif::layer(
                        &nif::local_pose(self.skeleton(), walk, t),
                        &nif::local_pose(self.skeleton(), &aim, t),
                        &mask,
                    ),
                ),
                weapon: true,
            })
            .collect();
        let cycle = nif::pose(self.skeleton(), walk, walk.duration).travel;
        Some(Clip {
            anim: Anim::Walk,
            weapon: set.code,
            fps: WALK_FPS,
            motion: ClipMotion::Cycle,
            samples,
            contact: None,
            clamp_ground: false,
            source: format!("walk under {}.stand", set.family),
            key: format!("layer {walk_hash} {aim_hash} {upper}"),
            weapon_mesh: None,
            cycle,
        })
    }

    /// The armed dodge: the family's block, or the unarmed dodge under
    /// the aim's upper body.
    fn armed_dodge(&self, set: &ArmedSet) -> Option<Clip> {
        if let Some(clip) = self.once(
            Anim::Dodge,
            set.code,
            &format!("{}.block", set.family),
            Some(0.5),
        ) {
            return Some(clip);
        }
        // A creature without a dodge flinches as when hit.
        let (dodge, dodge_hash) = self.sources.get("dodge").or_else(|| {
            self.body
                .creature
                .then(|| self.sources.get("hit_front"))
                .flatten()
        })?;
        let (aim, aim_hash) = self.sources.get(&format!("{}.stand", set.family))?;
        let upper = self.body.rig.upper_body.as_str();
        let mask = nif::subtree_mask(self.skeleton(), upper);
        let times = once_times(dodge.duration, ACTION_FPS);
        let samples = times
            .iter()
            .map(|&t| Sample {
                pose: nif::compose(
                    self.skeleton(),
                    &nif::layer(
                        &nif::local_pose(self.skeleton(), &dodge, t),
                        &nif::local_pose(self.skeleton(), &aim, t),
                        &mask,
                    ),
                ),
                weapon: true,
            })
            .collect();
        Some(Clip {
            anim: Anim::Dodge,
            weapon: set.code,
            fps: ACTION_FPS,
            motion: ClipMotion::InPlace,
            samples,
            contact: nearest(&times, dodge.duration * 0.5),
            clamp_ground: false,
            source: format!("dodge under {}.stand", set.family),
            key: format!("layer-once {dodge_hash} {aim_hash} {upper}"),
            weapon_mesh: None,
            cycle: [0.0; 2],
        })
    }

    /// Take out or put away: the weapon shows in the hand from (take out)
    /// or until (put away) the source's parent switch to the hand.
    fn equip(&self, set: &ArmedSet, take_out: bool) -> Option<Clip> {
        let slot = format!(
            "{}.{}",
            set.family,
            if take_out { "equip" } else { "unequip" }
        );
        let anim = if take_out {
            Anim::TakeOut
        } else {
            Anim::PutAway
        };
        let mut clip = self.once(anim, set.code, &slot, Some(0.5))?;
        let (animation, _) = self.sources.get(&slot)?;
        let times = once_times(animation.duration, ACTION_FPS);
        // The switch: the source's `Attach` (take out) or `Detach` (put
        // away) key; else its parent switch into or out of the hand; half
        // way without either.
        let hand = self.body.rig.hand.as_str();
        let switch = if take_out {
            animation
                .text_key_time("attach")
                .or_else(|| animation.parent_switch_time(hand))
        } else {
            animation.text_key_time("detach").or_else(|| {
                animation.text_keys.iter().find_map(|(t, text)| {
                    let (head, rest) = text.trim().split_once(':')?;
                    (head.trim().eq_ignore_ascii_case("prn")
                        && !rest.trim().eq_ignore_ascii_case(hand))
                    .then_some(*t)
                })
            })
        }
        .unwrap_or(animation.duration * 0.5);
        for (sample, &t) in clip.samples.iter_mut().zip(&times) {
            sample.weapon = if take_out { t >= switch } else { t < switch };
        }
        clip.contact = nearest(&times, switch);
        clip.key.push_str(&format!(" switch {switch}"));
        Some(clip)
    }

    /// A ranged weapon's point (raise to aim) or unpoint: a short blend
    /// between the armed stand's first pose and the attack's first pose.
    fn point(&self, set: &ArmedSet, attack_slot: &str, raise: bool) -> Option<Clip> {
        let (stand, stand_hash) = self.sources.get(&format!("{}.stand", set.family))?;
        let (attack, attack_hash) = self.sources.get(attack_slot)?;
        let from = nif::local_pose(self.skeleton(), &stand, 0.0);
        let to = nif::local_pose(self.skeleton(), &attack, 0.0);
        let times = once_times(POINT_SECONDS, ACTION_FPS);
        let last = (times.len() - 1) as f32;
        let samples = (0..times.len())
            .map(|k| {
                let w = k as f32 / last;
                let w = if raise { w } else { 1.0 - w };
                // Ease in and out.
                let w = w * w * (3.0 - 2.0 * w);
                Sample {
                    pose: nif::compose(self.skeleton(), &nif::blend(&from, &to, w)),
                    weapon: true,
                }
            })
            .collect();
        Some(Clip {
            anim: if raise { Anim::Point } else { Anim::Unpoint },
            weapon: set.code,
            fps: ACTION_FPS,
            motion: ClipMotion::InPlace,
            samples,
            contact: Some(times.len() - 1),
            clamp_ground: false,
            source: format!(
                "blend {}.stand to {attack_slot}{}",
                set.family,
                if raise { "" } else { ", reversed" }
            ),
            key: format!("point {stand_hash} {attack_hash} {raise} {POINT_SECONDS}"),
            weapon_mesh: None,
            cycle: [0.0; 2],
        })
    }

    /// Automatic fire: the family's fire loop repeated for
    /// [`BURST_SECONDS`]; the single attack when there is no loop.
    fn burst(&self, set: &ArmedSet, anim: Anim) -> Option<Clip> {
        let slot = format!("{}.loop", set.family);
        let Some((animation, hash)) = self.sources.get(&slot) else {
            let mut clip =
                self.once(anim, set.code, &format!("{}.attack", set.family), Some(0.2))?;
            clip.source.push_str(" for want of a fire loop");
            return Some(clip);
        };
        let times = once_times(BURST_SECONDS, ACTION_FPS);
        let samples = times
            .iter()
            .map(|&t| {
                // Wrap by hand: the loop's own flag may say "clamp".
                let d = animation.duration.max(1e-3);
                let local = t - (t / d).floor() * d;
                Sample {
                    pose: nif::pose(self.skeleton(), &animation, local),
                    weapon: true,
                }
            })
            .collect();
        Some(Clip {
            anim,
            weapon: set.code,
            fps: ACTION_FPS,
            motion: ClipMotion::InPlace,
            samples,
            contact: Some(1),
            clamp_ground: false,
            source: format!("{} repeated", source_name(&slot, &animation)),
            key: format!("burst {hash} {BURST_SECONDS}"),
            weapon_mesh: None,
            cycle: [0.0; 2],
        })
    }

    /// A fall (`ba`/`bb`) from the death sampler, or the game's
    /// knock-down when the sampler is not asked or fails; the body ends
    /// lying away from its feet hex (baked).
    fn fall(&self, fall: Fall) -> Option<Clip> {
        let anim = match fall {
            Fall::Back => Anim::FallBack,
            Fall::Front => Anim::FallFront,
        };
        // A creature on four legs (or none) does not fall like a person:
        // its own knock-down, its death, else a roll onto its side.
        if self.body.creature && !upright(self.body) {
            let slot = match fall {
                Fall::Back => "fall_back",
                Fall::Front => "fall_front",
            };
            return self
                .baked_once(anim, slot)
                .or_else(|| {
                    self.baked_once(anim, "death").map(|clip| Clip {
                        source: format!("{} (no knock-down)", clip.source),
                        key: format!("{} {fall:?}", clip.key),
                        ..clip
                    })
                })
                .or_else(|| Some(self.roll(anim, fall)));
        }
        if self.options.deaths == DeathSource::Ragdoll {
            let start = nif::pose(self.skeleton(), &self.body.stand, 0.0);
            let seed = self.seed ^ (anim.code() as u64);
            let sampler = &self.options.sampler;
            let sampled = if self.body.creature {
                sampler.creature_fall(self.skeleton(), &start, fall, seed, f32::from(ACTION_FPS))
            } else {
                sampler.fall(self.skeleton(), &start, fall, seed, f32::from(ACTION_FPS))
            };
            match sampled {
                Ok(poses) if poses.len() >= 2 => {
                    return Some(Clip {
                        anim,
                        weapon: WeaponCode::Unarmed,
                        fps: ACTION_FPS,
                        motion: ClipMotion::Baked,
                        samples: poses
                            .into_iter()
                            .map(|pose| Sample {
                                pose,
                                weapon: false,
                            })
                            .collect(),
                        contact: None,
                        clamp_ground: true,
                        source: format!("{} {fall:?}", self.options.sampler.name()),
                        key: format!(
                            "ragdoll {} {fall:?} seed {seed}",
                            self.options.sampler.name()
                        ),
                        weapon_mesh: None,
                        cycle: [0.0; 2],
                    });
                }
                Ok(_) => self
                    .notes
                    .borrow_mut()
                    .push(format!("{fall:?}: the sampler gave no fall")),
                Err(e) => self.notes.borrow_mut().push(format!("{fall:?}: {e}")),
            }
        }
        let slot = match fall {
            Fall::Back => "fall_back",
            Fall::Front => "fall_front",
        };
        if let Some((animation, hash)) = self.sources.get(slot) {
            let times = once_times(animation.duration, ACTION_FPS);
            let samples = times
                .iter()
                .map(|&t| Sample {
                    pose: baked(nif::pose(self.skeleton(), &animation, t)),
                    weapon: false,
                })
                .collect();
            return Some(Clip {
                anim,
                weapon: WeaponCode::Unarmed,
                fps: ACTION_FPS,
                motion: ClipMotion::Baked,
                samples,
                contact: None,
                clamp_ground: true,
                source: source_name(slot, &animation),
                key: format!("fall {hash}"),
                weapon_mesh: None,
                cycle: [0.0; 2],
            });
        }
        if self.body.creature {
            return self
                .baked_once(anim, "death")
                .map(|clip| Clip {
                    source: format!("{} (no knock-down)", clip.source),
                    key: format!("{} {fall:?}", clip.key),
                    ..clip
                })
                .or_else(|| Some(self.roll(anim, fall)));
        }
        None
    }
}

/// Seconds of the stand a creature without a hit animation flinches with.
const HIT_SEGMENT_SECONDS: f32 = 0.6;

impl ClipMaker<'_> {
    /// The first `seconds` of `animation` as a one-shot in place, its
    /// contact half way: a creature's stand-in for an animation its
    /// source lacks.
    fn segment(
        &self,
        anim: Anim,
        animation: &nif::Animation,
        hash: &str,
        seconds: f32,
        source: String,
    ) -> Clip {
        let duration = seconds.min(animation.duration).max(0.0);
        let times = once_times(duration, ACTION_FPS);
        let samples = times
            .iter()
            .map(|&t| Sample {
                pose: nif::pose(self.skeleton(), animation, t),
                weapon: false,
            })
            .collect();
        Clip {
            anim,
            weapon: WeaponCode::Unarmed,
            fps: ACTION_FPS,
            motion: ClipMotion::InPlace,
            samples,
            contact: nearest(&times, duration * 0.5),
            clamp_ground: false,
            source,
            key: format!("segment {hash} {duration}"),
            weapon_mesh: None,
            cycle: [0.0; 2],
        }
    }

    /// A one-shot whose body moves in the pixels (a creature's death as a
    /// fall), held to the ground.
    fn baked_once(&self, anim: Anim, slot: &str) -> Option<Clip> {
        let (animation, hash) = self.sources.get(slot)?;
        let times = once_times(animation.duration, ACTION_FPS);
        let samples = times
            .iter()
            .map(|&t| Sample {
                pose: baked(nif::pose(self.skeleton(), &animation, t)),
                weapon: false,
            })
            .collect();
        Some(Clip {
            anim,
            weapon: WeaponCode::Unarmed,
            fps: ACTION_FPS,
            motion: ClipMotion::Baked,
            samples,
            contact: None,
            clamp_ground: true,
            source: source_name(slot, &animation),
            key: format!("fall {hash}"),
            weapon_mesh: None,
            cycle: [0.0; 2],
        })
    }

    /// A creature's fall made from its stand: the first pose rolled about
    /// its forward axis onto its side (to its right for a fall back, its
    /// left for a fall front) over [`ROLL_SECONDS`], faster as it goes,
    /// held to the ground; its last frame is the corpse.
    fn roll(&self, anim: Anim, fall: Fall) -> Clip {
        let start = nif::pose(self.skeleton(), &self.body.stand, 0.0);
        let times = once_times(ROLL_SECONDS, ACTION_FPS);
        let last = (times.len() - 1) as f32;
        let side = match fall {
            Fall::Back => 1.0f32,
            Fall::Front => -1.0,
        };
        let samples = (0..times.len())
            .map(|k| {
                let w = k as f32 / last;
                let angle = side * std::f32::consts::FRAC_PI_2 * w * w;
                let (sin, cos) = angle.sin_cos();
                // About +Y (forward): x' = x cos + z sin, z' = -x sin + z cos.
                let turn = [
                    [cos, 0.0, sin, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [-sin, 0.0, cos, 0.0],
                ];
                let mut pose = start.clone();
                for m in &mut pose.world {
                    *m = std::array::from_fn(|r| {
                        std::array::from_fn(|c| {
                            (0..3).map(|i| turn[r][i] * m[i][c]).sum::<f32>()
                                + if c == 3 { turn[r][3] } else { 0.0 }
                        })
                    });
                }
                pose.travel = [0.0; 2];
                Sample {
                    pose,
                    weapon: false,
                }
            })
            .collect();
        self.notes.borrow_mut().push(format!(
            "{fall:?} fall: no knock-down or death; the stand rolls onto its side"
        ));
        Clip {
            anim,
            weapon: WeaponCode::Unarmed,
            fps: ACTION_FPS,
            motion: ClipMotion::Baked,
            samples,
            contact: None,
            clamp_ground: true,
            source: format!("stand rolled onto its side ({fall:?})"),
            key: format!("roll {} {fall:?} {ROLL_SECONDS}", self.body.stand.name),
            weapon_mesh: None,
            cycle: [0.0; 2],
        }
    }

    /// The unarmed animations a creature's source lacks, made from what it
    /// has, each one noted: a hit from the first
    /// [`HIT_SEGMENT_SECONDS`] of the stand; a dodge from the hit; a punch
    /// from the kick, the carried weapon's attack or the stand; a kick from
    /// the punch; a fall (with its get-up and corpse) from the death.
    /// What is still missing after these becomes a still of the stand, as
    /// for a human.
    fn creature_fallbacks(
        &self,
        clips: &[Clip],
        armed: &[ArmedSet],
        stand_hash: &str,
    ) -> Vec<Clip> {
        let has = |list: &[Clip], anim: Anim| {
            list.iter()
                .any(|c| c.anim == anim && c.weapon == WeaponCode::Unarmed)
        };
        let find = |list: &[Clip], anim: Anim| {
            list.iter()
                .find(|c| c.anim == anim && c.weapon == WeaponCode::Unarmed)
                .cloned()
        };
        let mut out: Vec<Clip> = Vec::new();
        let note = |text: String| self.notes.borrow_mut().push(text);
        let renamed = |clip: Clip, anim: Anim, why: &str| Clip {
            anim,
            source: format!("{} ({why})", clip.source),
            key: format!("as {} {}", anim.code(), clip.key),
            ..clip
        };
        let all = |out: &[Clip]| -> Vec<Clip> { clips.iter().chain(out).cloned().collect() };

        if !has(clips, Anim::HitFront) {
            let clip = self.segment(
                Anim::HitFront,
                &self.body.stand,
                stand_hash,
                HIT_SEGMENT_SECONDS,
                format!("first {HIT_SEGMENT_SECONDS} s of the stand (no hit animation)"),
            );
            note("ao: the source has no hit; the first seconds of the stand stand in".to_owned());
            out.push(clip);
        }
        let now = all(&out);
        if !has(&now, Anim::Dodge)
            && let Some(hit) = find(&now, Anim::HitFront)
        {
            note("an: the source has no dodge; the hit stands in".to_owned());
            out.push(renamed(hit, Anim::Dodge, "no dodge animation"));
        }
        let now = all(&out);
        if !has(&now, Anim::Punch) {
            let made = find(&now, Anim::Kick)
                .map(|kick| renamed(kick, Anim::Punch, "no punch animation"))
                .or_else(|| {
                    armed.iter().find_map(|set| {
                        self.once(
                            Anim::Punch,
                            WeaponCode::Unarmed,
                            &format!("{}.attack", set.family),
                            Some(0.3),
                        )
                    })
                })
                .unwrap_or_else(|| {
                    self.segment(
                        Anim::Punch,
                        &self.body.stand,
                        stand_hash,
                        HIT_SEGMENT_SECONDS,
                        "first seconds of the stand (no attack animation)".to_owned(),
                    )
                });
            note(format!(
                "aq: the source has no unarmed attack; {}",
                made.source
            ));
            out.push(made);
        }
        let now = all(&out);
        if !has(&now, Anim::Kick)
            && let Some(punch) = find(&now, Anim::Punch)
        {
            note("ar: the source has one unarmed attack; the punch stands in".to_owned());
            out.push(renamed(punch, Anim::Kick, "no second attack"));
        }
        let now = all(&out);
        for (fall, anim) in [(Fall::Back, Anim::FallBack), (Fall::Front, Anim::FallFront)] {
            if has(&now, anim) {
                continue;
            }
            if let Some(clip) = self.baked_once(anim, "death") {
                note(format!(
                    "{fall:?} fall: no physics fall or knock-down; the death stands in"
                ));
                let clip = Clip {
                    source: format!("{} (no fall {fall:?})", clip.source),
                    key: format!("{} {fall:?}", clip.key),
                    ..clip
                };
                out.push(get_up(&clip));
                out.push(corpse(&clip));
                out.push(clip);
            }
        }
        out
    }
}

/// A get-up from a fall: its poses reversed, from where it lies back to
/// where it stood, thinned to at most [`GET_UP_FRAMES`]; the still at
/// rest that ends a fall is mostly dropped first.
fn get_up(fall: &Clip) -> Clip {
    let anim = match fall.anim {
        Anim::FallFront => Anim::GetUpFront,
        _ => Anim::GetUpBack,
    };
    // Drop the trailing frames the body no longer moves in, but one.
    let moved = |a: &nif::Pose, b: &nif::Pose| {
        a.world
            .iter()
            .zip(&b.world)
            .any(|(x, y)| (0..3).any(|r| (x[r][3] - y[r][3]).abs() > 0.5))
    };
    let mut end = fall.samples.len();
    while end > 2 && !moved(&fall.samples[end - 2].pose, &fall.samples[end - 1].pose) {
        end -= 1;
    }
    let kept: Vec<&Sample> = fall.samples[..end].iter().rev().collect();
    let count = kept.len().clamp(2, GET_UP_FRAMES);
    let samples = (0..count)
        .map(|k| {
            let at = (k * (kept.len() - 1)) / (count - 1);
            kept[at].clone()
        })
        .collect();
    Clip {
        anim,
        weapon: WeaponCode::Unarmed,
        fps: fall.fps,
        motion: ClipMotion::Baked,
        samples,
        contact: None,
        clamp_ground: true,
        source: format!(
            "{} reversed",
            fall.anim
                .suffix_str(WeaponCode::Unarmed)
                .unwrap_or_default()
        ),
        key: format!("reversed {} {GET_UP_FRAMES}", fall.key),
        weapon_mesh: None,
        cycle: [0.0; 2],
    }
}

/// The corpse still of a fall: its last pose.
fn corpse(fall: &Clip) -> Clip {
    let anim = match fall.anim {
        Anim::FallFront => Anim::DeadFallFront,
        _ => Anim::DeadFallBack,
    };
    Clip {
        anim,
        weapon: WeaponCode::Unarmed,
        fps: fall.fps,
        motion: ClipMotion::Baked,
        samples: fall.samples.last().cloned().into_iter().collect(),
        contact: None,
        clamp_ground: true,
        source: format!(
            "last frame of {}",
            fall.anim
                .suffix_str(WeaponCode::Unarmed)
                .unwrap_or_default()
        ),
        key: format!("corpse {}", fall.key),
        weapon_mesh: None,
        cycle: [0.0; 2],
    }
}

/// Rebuilds an [`emit::FrmSpec`] from FRM bytes (a cached animation).
fn spec_from_frm(bytes: &[u8]) -> Result<emit::FrmSpec, String> {
    let archive = FrmArchive::parse(bytes).map_err(|e| e.to_string())?;
    let count = archive.frame_count();
    let mut directions = Vec::with_capacity(6);
    for direction in 0..6 {
        let mut frames = Vec::with_capacity(count);
        for k in 0..count {
            let frame = archive
                .frame(direction, k)
                .ok_or_else(|| format!("direction {direction} lacks frame {k}"))?;
            frames.push(emit::FrmFrameSpec {
                width: frame.width,
                height: frame.height,
                displacement: frame.displacement,
                pixels: frame.pixels().to_vec(),
            });
        }
        directions.push(emit::FrmDirection {
            shift: archive.shifts[direction],
            frames,
        });
    }
    Ok(emit::FrmSpec {
        fps: u16::try_from(archive.fps).unwrap_or(0),
        action_frame: u16::try_from(archive.action_frame).unwrap_or(0),
        directions,
    })
}

/// Walk measurements of one direction: hexes a cycle covers and how far
/// the planted foot slides on screen per cycle.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StrideMeasure {
    /// Hexes a cycle covers with [`Stride::Matched`].
    pub hexes_per_cycle: f32,
    /// Pixels the planted foot moves per cycle with [`Stride::Exact`].
    pub slide_exact: f32,
    /// The same with [`Stride::Matched`].
    pub slide_matched: f32,
    /// The same with [`Stride::WholeHexes`].
    pub slide_whole: f32,
}

/// Screen travel per frame of one direction scaled to whole hexes for
/// [`Stride::WholeHexes`] (the widening of [`Stride::Matched`] is applied
/// before), and the cycle's hexes along the step before scaling.
fn stride_travel(direction: usize, travel: &[[f32; 2]], stride: Stride) -> (Vec<[f32; 2]>, f32) {
    let step = emit::HEX_STEPS[direction];
    let length2 = (step[0] * step[0] + step[1] * step[1]) as f32;
    let hexes: f32 = travel
        .iter()
        .map(|t| (t[0] * step[0] as f32 + t[1] * step[1] as f32) / length2)
        .sum();
    let scaled = match stride {
        Stride::Exact | Stride::Matched => travel.to_vec(),
        Stride::WholeHexes if hexes > 0.0 => {
            let factor = hexes.round().max(1.0) / hexes;
            travel
                .iter()
                .map(|t| [t[0] * factor, t[1] * factor])
                .collect()
        }
        Stride::WholeHexes => travel.to_vec(),
    };
    (scaled, hexes)
}

/// The feet of one frame: screen position (in place) and height, one per
/// foot of the rig.
type Feet = Vec<([f32; 2], f32)>;

/// The slide of the planted feet over one cycle: `feet` the screen
/// positions (in place) and heights of the feet per frame, `offsets` the
/// frame offsets the engine adds. A foot is planted over a frame step when
/// it is near the ground in both frames and, for a biped, the lower of the
/// two in both; a creature of more feet has several planted at once.
fn foot_slide(feet: &[Feet], offsets: &[[i16; 2]]) -> f32 {
    if feet.len() < 2 || offsets.len() != feet.len() {
        return 0.0;
    }
    let lowest = feet
        .iter()
        .flat_map(|f| f.iter().map(|(_, z)| *z))
        .fold(f32::INFINITY, f32::min);
    let mut accumulated = [0.0f32; 2];
    let mut positions = Vec::with_capacity(feet.len());
    for (frame, offset) in feet.iter().zip(offsets) {
        accumulated[0] += f32::from(offset[0]);
        accumulated[1] += f32::from(offset[1]);
        positions.push(
            frame
                .iter()
                .map(|&(p, z)| ([p[0] + accumulated[0], p[1] + accumulated[1]], z))
                .collect::<Vec<_>>(),
        );
    }
    let mut slide = 0.0;
    for pair in positions.windows(2) {
        let count = pair[0].len().min(pair[1].len());
        for foot in 0..count {
            let (a, za) = pair[0][foot];
            let (b, zb) = pair[1][foot];
            // A biped's planted foot is the lower one in both frames.
            let lower = count != 2 || {
                let other = 1 - foot;
                za <= pair[0][other].1 && zb <= pair[1][other].1
            };
            if lower && za.max(zb) < lowest + 3.0 {
                slide += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            }
        }
    }
    slide
}

impl Shared<'_> {
    /// Whether the stage renders this actor: a skeleton, both animations
    /// and every part converted. A creature is rendered above
    /// [`AnimationLevel::Minimal`] only (the minimal level is the first
    /// wave's output, which had humans alone).
    fn renderable(doc: &ActorDoc, level: AnimationLevel) -> Result<(), String> {
        if doc.kind != ActorKind::Npc && level == AnimationLevel::Minimal {
            return Err("not a human: creatures are not rendered yet".to_owned());
        }
        if doc.skeleton.is_none() {
            return Err("no skeleton".to_owned());
        }
        if doc.animations.is_none() {
            return Err("no stand and walk animation".to_owned());
        }
        if doc.parts.is_empty() {
            return Err("no body parts".to_owned());
        }
        if let Some(part) = doc.parts.iter().find(|p| p.mesh.is_none()) {
            return Err(format!("part {} was not converted", part.path));
        }
        Ok(())
    }

    fn key(&self, doc: &ActorDoc) -> String {
        let mut hasher = Sha256::new();
        hasher.update(&self.key_prefix);
        hasher.update(doc.appearance.as_bytes());
        hasher.update([0]);
        hasher.update(doc.skeleton.as_deref().unwrap_or("").as_bytes());
        hasher.update([0]);
        if let Some(animations) = &doc.animations {
            hasher.update(animations.stand.as_bytes());
            hasher.update([0]);
            hasher.update(animations.walk.as_bytes());
            hasher.update([0]);
        }
        hex(&hasher.finalize())
    }

    /// The key of a set above the minimal level: [`Shared::key`]'s inputs,
    /// every further animation and the armed sets.
    fn animated_key(
        &self,
        doc: &ActorDoc,
        armed: &[ArmedSet],
        rigs: &BTreeMap<String, nif::Rig>,
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.key(doc).as_bytes());
        if let Some(animations) = &doc.animations {
            for (slot, hash) in &animations.more {
                hasher.update(format!("{slot}={hash};").as_bytes());
            }
        }
        for set in armed {
            hasher.update(
                format!(
                    "armed {:?} {:?} {} {}|",
                    set.code,
                    set.modes,
                    set.family,
                    set.mesh.as_deref().unwrap_or("-")
                )
                .as_bytes(),
            );
        }
        // A creature: the creature rules' version, its stated rig (an
        // inferred one follows from the skeleton, already in the key) and
        // its scale. Nothing is added for a human.
        if doc.kind == ActorKind::Creature {
            let stated = doc
                .skeleton_path
                .as_deref()
                .and_then(|p| rigs.get(&p.to_ascii_lowercase()))
                .map_or_else(|| "inferred".to_owned(), nif::Rig::key);
            let scale = doc.creature.map_or(1.0, |c| c.scale);
            hasher.update(format!("{CREATURE_RULES} rig {stated} scale {scale}").as_bytes());
        }
        hex(&hasher.finalize())
    }

    /// Loads the skeleton, the animations and the parts, with each part's
    /// skin texture override applied to its materials.
    fn body(&self, doc: &ActorDoc) -> Result<Body, String> {
        self.body_with(doc, &BTreeMap::new())
    }

    /// [`Shared::body`] with the rigs stated for creature skeletons, by
    /// skeleton path ([`CritterOptions::rigs`]). A human always has
    /// [`nif::Rig::human`]; a creature its stated rig, else
    /// [`nif::Rig::infer`]. A creature's rigid shapes ride the bone their
    /// name names ([`nif::RigidRule::NamedBone`]), one part per shape; a
    /// shape that names none is left out and listed in `Body::dropped`.
    fn body_with(&self, doc: &ActorDoc, rigs: &BTreeMap<String, nif::Rig>) -> Result<Body, String> {
        let skeleton = doc.skeleton.as_deref().ok_or("no skeleton")?;
        let animations = doc.animations.as_ref().ok_or("no animations")?;
        let skeleton = self
            .mir
            .skeleton(skeleton)
            .map_err(|e| format!("skeleton: {e}"))?;
        let stand = self
            .mir
            .animation(&animations.stand)
            .map_err(|e| format!("stand animation: {e}"))?;
        let walk = self
            .mir
            .animation(&animations.walk)
            .map_err(|e| format!("walk animation: {e}"))?;
        let creature = doc.kind == ActorKind::Creature;
        let rig = if creature {
            doc.skeleton_path
                .as_deref()
                .and_then(|path| rigs.get(&path.to_ascii_lowercase()))
                .cloned()
                .unwrap_or_else(|| nif::Rig::infer(&skeleton))
        } else {
            nif::Rig::human()
        };
        let mut parts = Vec::with_capacity(doc.parts.len());
        let mut dropped = Vec::new();
        for part in &doc.parts {
            let hash = part.mesh.as_deref().ok_or("an unconverted part")?;
            let mut mesh = self
                .mir
                .mesh(hash)
                .map_err(|e| format!("part {}: {e}", part.path))?;
            if let Some(texture) = &part.texture {
                for primitive in &mut mesh.primitives {
                    match primitive.material.textures.first_mut() {
                        Some(diffuse) => diffuse.clone_from(texture),
                        None => primitive.material.textures.push(texture.clone()),
                    }
                }
            }
            let hair = part.role == mir::PartRole::Hair;
            // A hair file holds the hair twice: whole, and cut down to
            // sit under a hat. An actor whose hat hides the hair has no
            // hair part at all, so the whole one is the one to draw.
            mesh.primitives.retain(|primitive| {
                !is_gore(primitive) && !(hair && primitive.name.eq_ignore_ascii_case("hat"))
            });
            if mesh.primitives.is_empty() {
                continue;
            }
            if rig.rigid == nif::RigidRule::NamedBone {
                // Skinned shapes stay together; each rigid shape rides
                // its own bone.
                let (skinned, rigid): (Vec<_>, Vec<_>) = std::mem::take(&mut mesh.primitives)
                    .into_iter()
                    .partition(|p| p.skin.is_some());
                if !skinned.is_empty() {
                    parts.push(Part {
                        mesh: nif::StaticMesh {
                            primitives: skinned,
                            ..mesh.clone()
                        },
                        tinted: hair,
                        ride: Ride::Skin,
                    });
                }
                for primitive in rigid {
                    match nif::bone_of_shape(&skeleton, &primitive.name) {
                        Some(bone) => parts.push(Part {
                            mesh: nif::StaticMesh {
                                primitives: vec![primitive],
                                ..mesh.clone()
                            },
                            tinted: hair,
                            ride: Ride::Bone(bone),
                        }),
                        None => dropped.push(format!("{} in {}", primitive.name, part.path)),
                    }
                }
                continue;
            }
            parts.push(Part {
                mesh,
                tinted: hair,
                ride: Ride::Skin,
            });
        }
        if parts.is_empty() {
            return Err("no visible geometry".to_owned());
        }
        let bones = rig.resolve(&skeleton);
        Ok(Body {
            head: skeleton.find(HEAD_BONE),
            rest: nif::Pose::rest(&skeleton),
            scale: doc
                .creature
                .map(|c| c.scale)
                .filter(|s| creature && s.is_finite() && *s > 0.0)
                .unwrap_or(1.0),
            skeleton,
            stand,
            walk,
            parts,
            hair: doc.tint.hair,
            rig,
            bones,
            creature,
            dropped,
        })
    }

    /// Renders one animation: every frame in all six directions. `walking`
    /// hands each frame's travel to the frame; a stand has none.
    #[allow(clippy::too_many_arguments)]
    fn animate(
        &self,
        body: &Body,
        animation: &nif::Animation,
        fps: u16,
        walking: bool,
        renderer: &mut dyn foundry_render::Renderer,
        textures: &MirTextures<'_>,
        missing: &mut std::collections::BTreeSet<String>,
    ) -> Result<(emit::CritterFrames, f32), String> {
        let times = frame_times(animation.duration, fps);
        let tinted = Tinted {
            inner: textures,
            tint: body.hair,
        };
        let mut directions: [Vec<emit::RenderedFrame>; 6] = Default::default();
        // Travel since the previous frame, in the root's own axes; frame 0
        // follows the cycle's last frame.
        let travel_at = |time: f32| nif::pose(&body.skeleton, animation, time).travel;
        let cycle = travel_at(animation.duration);
        let mut previous = travel_at(times[times.len() - 1]);
        previous = [previous[0] - cycle[0], previous[1] - cycle[1]];
        for &time in &times {
            let pose = nif::pose(&body.skeleton, animation, time);
            let step = if walking {
                [pose.travel[0] - previous[0], pose.travel[1] - previous[1]]
            } else {
                [0.0, 0.0]
            };
            previous = pose.travel;
            let posed = body.posed(&pose);
            for (direction, frames) in directions.iter_mut().enumerate() {
                // The walk's travel turns with the figure but is not
                // widened with it.
                let transform = mir::Transform {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, self.yaws[direction]],
                    scale: 1.0,
                }
                .matrix();
                let figure = figure_transform(self.yaws[direction], 1.0);
                let scene = body.scene(&posed, figure, textures, &tinted);
                let mut output = renderer
                    .render(&scene, Window::Fit)
                    .map_err(|e| format!("render: {e}"))?;
                lift(&mut output.rgba);
                missing.extend(output.missing_textures.iter().cloned());
                let pixels = quantize::quantize(
                    &output.rgba,
                    output.width,
                    output.height,
                    self.map,
                    Dither::None,
                )
                .map_err(|e| format!("quantize: {e}"))?;
                // The step, turned with the figure, on the screen.
                let ground = [
                    transform[0][0] * step[0] + transform[0][1] * step[1],
                    transform[1][0] * step[0] + transform[1][1] * step[1],
                    0.0,
                ];
                let travel = self
                    .projection
                    .screen(self.projection.tile_from_source([0.0; 3], ground));
                frames.push(emit::RenderedFrame {
                    origin: output.origin,
                    width: output.width,
                    height: output.height,
                    pixels,
                    travel,
                });
            }
        }
        let length = (cycle[0] * cycle[0] + cycle[1] * cycle[1]).sqrt();
        Ok((emit::CritterFrames { fps, directions }, length))
    }

    /// Renders and writes one sprite set at the minimal level. `Ok(true)`
    /// when it was rendered, `Ok(false)` when the cache already had it.
    fn build(
        &self,
        doc: &ActorDoc,
        key: &str,
        renderer: &mut dyn foundry_render::Renderer,
        textures: &MirTextures<'_>,
    ) -> Result<bool, String> {
        let dir = self.dir.join(key);
        let meta_path = dir.join("set.json");
        if meta_path.is_file() {
            return Ok(false);
        }
        let body = self.body(doc)?;
        let mut missing = std::collections::BTreeSet::new();
        let (stand, _) = self.animate(
            &body,
            &body.stand,
            STAND_FPS,
            false,
            renderer,
            textures,
            &mut missing,
        )?;
        let (walk, cycle) = self.animate(
            &body,
            &body.walk,
            WALK_FPS,
            true,
            renderer,
            textures,
            &mut missing,
        )?;
        let stand_spec = emit::critter_frm(&stand, 0).map_err(|e| format!("stand: {e}"))?;
        let walk_spec = emit::critter_frm(&walk, 0).map_err(|e| format!("walk: {e}"))?;
        let still = emit::still_frm(&stand_spec).map_err(|e| format!("still: {e}"))?;
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (STAND.to_owned(), encode(&stand_spec, "stand")?),
            (WALK.to_owned(), encode(&walk_spec, "walk")?),
        ];
        let still_bytes = encode(&still, "still")?;
        for suffix in PLACEHOLDERS {
            files.push((suffix.to_owned(), still_bytes.clone()));
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for (suffix, bytes) in &files {
            let path = dir.join(format!("{suffix}.frm"));
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let meta = CritterSetMeta {
            schema: 0,
            appearance: doc.appearance.clone(),
            label: doc
                .editor_id
                .clone()
                .unwrap_or_else(|| doc.form.to_string()),
            stand_frames: stand.directions[0].len(),
            walk_frames: walk.directions[0].len(),
            walk_cycle_units: cycle,
            animations: files.iter().map(|(suffix, _)| suffix.clone()).collect(),
            missing_textures: missing.into_iter().collect(),
            level: None,
            real: BTreeMap::new(),
            placeholders: Vec::new(),
            weapons: BTreeMap::new(),
            bytes: 0,
            rig: None,
            notes: Vec::new(),
        };
        let text = serde_json::to_string_pretty(&meta).expect("plain data");
        std::fs::write(&meta_path, text + "\n")
            .map_err(|e| format!("{}: {e}", meta_path.display()))?;
        Ok(true)
    }
}

/// FRM bytes of a spec, checked to parse back.
fn encode(spec: &emit::FrmSpec, what: &str) -> Result<Vec<u8>, String> {
    let bytes =
        emit::FormatWriters::frm(&emit::LocalWriters, spec).map_err(|e| format!("{what}: {e}"))?;
    // Never leave a file the engine's own parser would refuse.
    FrmArchive::parse(&bytes).map_err(|e| format!("{what} does not parse back: {e}"))?;
    Ok(bytes)
}

/// Renders clips for one set; holds what all its clips share.
struct SetRenderer<'r, 'a> {
    shared: &'r Shared<'a>,
    body: &'r Body,
    look: FigureLook,
    stride: Stride,
    renderer: &'r mut dyn foundry_render::Renderer,
    textures: &'r MirTextures<'a>,
    /// Weapon meshes by hash.
    weapons: BTreeMap<String, nif::StaticMesh>,
    weapon_bone: Option<u32>,
    /// The rig's feet, for the stride measure.
    feet: Vec<u32>,
    missing: BTreeSet<String>,
    /// Everything of the set's cache key but the clip.
    key_prefix: String,
    /// Walk measurements, by suffix.
    strides: BTreeMap<String, [StrideMeasure; 6]>,
}

impl SetRenderer<'_, '_> {
    /// The cache path of a clip.
    fn cache_path(&self, clip: &Clip) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(self.key_prefix.as_bytes());
        hasher.update(
            format!(
                "|{} {:?} {} {:?} {} {} {}|",
                clip.anim.code(),
                clip.weapon,
                clip.fps,
                clip.motion,
                clip.clamp_ground,
                clip.weapon_mesh.as_deref().unwrap_or("-"),
                clip.key
            )
            .as_bytes(),
        );
        let marks: Vec<u8> = clip.samples.iter().map(|s| u8::from(s.weapon)).collect();
        hasher.update(&marks);
        hasher.update(format!("{:?}", clip.contact).as_bytes());
        self.shared
            .dir
            .join("anims")
            .join(format!("{}.frm", hex(&hasher.finalize())))
    }

    /// The posed meshes of one sample, the weapon included when it shows.
    fn posed(&self, clip: &Clip, sample: &Sample) -> Vec<(nif::StaticMesh, bool)> {
        let mut meshes: Vec<(nif::StaticMesh, bool)> = self
            .body
            .posed(&sample.pose)
            .into_iter()
            .zip(&self.body.parts)
            .map(|(mesh, part)| (mesh, part.tinted))
            .collect();
        if sample.weapon
            && let (Some(hash), Some(bone)) = (&clip.weapon_mesh, self.weapon_bone)
            && let (Some(mesh), Some(matrix)) =
                (self.weapons.get(hash), sample.pose.world.get(bone as usize))
        {
            let mut mesh = mesh.clone();
            transform_mesh(&mut mesh, matrix);
            meshes.push((mesh, false));
        }
        if clip.clamp_ground {
            let lowest = meshes
                .iter()
                .flat_map(|(m, _)| m.primitives.iter().flat_map(|p| p.positions.iter()))
                .map(|p| p[2])
                .fold(f32::INFINITY, f32::min);
            if lowest.is_finite() && lowest < 0.0 {
                let up = [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, -lowest],
                ];
                for (mesh, _) in &mut meshes {
                    transform_mesh(mesh, &up);
                }
            }
        }
        meshes
    }

    /// The screen position (in place) and height of each foot.
    fn feet(&self, pose: &nif::Pose, direction: usize) -> Feet {
        let figure = figure_transform_with(
            self.shared.yaws[direction],
            self.body.scale,
            self.look.girth,
        );
        self.feet
            .iter()
            .map(|&bone| {
                let Some(m) = pose.world.get(bone as usize) else {
                    return ([0.0; 2], 0.0);
                };
                let p = [m[0][3], m[1][3], m[2][3]];
                let w: [f32; 3] = std::array::from_fn(|r| {
                    figure[r][0] * p[0] + figure[r][1] * p[1] + figure[r][2] * p[2] + figure[r][3]
                });
                let screen = self
                    .shared
                    .projection
                    .screen(self.shared.projection.tile_from_source([0.0; 3], w));
                (screen, p[2] * self.body.scale)
            })
            .collect()
    }

    /// Renders a clip to an FRM spec, or takes it from the cache.
    fn render(&mut self, clip: &Clip) -> Result<(emit::FrmSpec, bool), String> {
        let path = self.cache_path(clip);
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(spec) = spec_from_frm(&bytes)
        {
            return Ok((spec, false));
        }
        let tinted = Tinted {
            inner: self.textures,
            tint: self.body.hair,
        };
        // Travel since the previous frame, root axes; a cycle's frame 0
        // follows its last frame.
        let count = clip.samples.len();
        let steps: Vec<[f32; 2]> = match clip.motion {
            ClipMotion::Cycle => {
                let last = clip.samples[count - 1].pose.travel;
                // The cycle's total, as the walk's own end pose gives it.
                let total = clip.cycle;
                let mut previous = [last[0] - total[0], last[1] - total[1]];
                clip.samples
                    .iter()
                    .map(|s| {
                        let step = [
                            s.pose.travel[0] - previous[0],
                            s.pose.travel[1] - previous[1],
                        ];
                        previous = s.pose.travel;
                        step
                    })
                    .collect()
            }
            _ => vec![[0.0; 2]; count],
        };
        let mut directions: [Vec<emit::RenderedFrame>; 6] = Default::default();
        let mut feet: [Vec<Feet>; 6] = Default::default();
        for (sample, step) in clip.samples.iter().zip(&steps) {
            let posed = self.posed(clip, sample);
            let meshes: Vec<nif::StaticMesh> = posed.iter().map(|(m, _)| m.clone()).collect();
            for (direction, frames) in directions.iter_mut().enumerate() {
                let yaw = self.shared.yaws[direction];
                let turn = mir::Transform {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, yaw],
                    scale: 1.0,
                }
                .matrix();
                let figure = figure_transform_with(yaw, self.body.scale, self.look.girth);
                let scene = Scene {
                    anchor: [0.0; 3],
                    instances: meshes
                        .iter()
                        .zip(&posed)
                        .map(|(mesh, (_, is_tinted))| {
                            Instance::new(
                                mesh,
                                figure,
                                if *is_tinted {
                                    &tinted as &dyn foundry_render::TextureSource
                                } else {
                                    self.textures
                                },
                            )
                        })
                        .collect(),
                };
                let mut output = self
                    .renderer
                    .render(&scene, Window::Fit)
                    .map_err(|e| format!("render: {e}"))?;
                let rendered = self.body.creature.then(|| output.rgba.clone());
                if self.body.creature {
                    lift_keeping_colour(&mut output.rgba, self.look.lift_gamma);
                } else {
                    lift_with(&mut output.rgba, self.look.lift_gamma);
                }
                if !self.look.tone.is_identity() {
                    self.look.tone.apply(&mut output.rgba);
                }
                if let Some(rendered) = &rendered {
                    creature_colour(rendered, &mut output.rgba);
                }
                self.missing.extend(output.missing_textures.iter().cloned());
                let mut pixels = quantize::quantize(
                    &output.rgba,
                    output.width,
                    output.height,
                    self.shared.map,
                    Dither::None,
                )
                .map_err(|e| format!("quantize: {e}"))?;
                let (mut width, mut height, mut origin) =
                    (output.width, output.height, output.origin);
                if let Some(rim) = &self.look.outline {
                    let rimmed = quantize::rim(&pixels, width, height, self.shared.map, rim)
                        .map_err(|e| format!("outline: {e}"))?;
                    pixels = rimmed.pixels;
                    width = rimmed.width;
                    height = rimmed.height;
                    origin = [origin[0] + rimmed.offset[0], origin[1] + rimmed.offset[1]];
                }
                // The step, turned with the figure; widened with it
                // unless the stride is the source's own.
                let widen = if self.stride == Stride::Exact {
                    1.0
                } else {
                    self.look.girth
                } * self.body.scale;
                let ground = [
                    (turn[0][0] * step[0] + turn[0][1] * step[1]) * widen,
                    (turn[1][0] * step[0] + turn[1][1] * step[1]) * widen,
                    0.0,
                ];
                let travel = self
                    .shared
                    .projection
                    .screen(self.shared.projection.tile_from_source([0.0; 3], ground));
                frames.push(emit::RenderedFrame {
                    origin,
                    width,
                    height,
                    pixels,
                    travel,
                });
                if clip.motion == ClipMotion::Cycle {
                    feet[direction].push(self.feet(&sample.pose, direction));
                }
            }
        }
        if clip.motion == ClipMotion::Cycle {
            let mut measures = [StrideMeasure::default(); 6];
            // The frames carry the travel of the chosen stride; measure all
            // three from the unwidened one.
            let widen = if self.stride == Stride::Exact {
                1.0
            } else {
                self.look.girth
            };
            for (direction, frames) in directions.iter_mut().enumerate() {
                let travel: Vec<[f32; 2]> = frames.iter().map(|f| f.travel).collect();
                let exact: Vec<[f32; 2]> = travel
                    .iter()
                    .map(|t| [t[0] / widen, t[1] / widen])
                    .collect();
                let matched: Vec<[f32; 2]> = exact
                    .iter()
                    .map(|t| [t[0] * self.look.girth, t[1] * self.look.girth])
                    .collect();
                let (whole, hexes) = stride_travel(direction, &matched, Stride::WholeHexes);
                let offsets = |t: &[[f32; 2]]| emit::critter::travel_offsets(direction, t);
                let slide =
                    |t: &[[f32; 2]]| offsets(t).map_or(0.0, |o| foot_slide(&feet[direction], &o));
                measures[direction] = StrideMeasure {
                    hexes_per_cycle: hexes,
                    slide_exact: slide(&exact),
                    slide_matched: slide(&matched),
                    slide_whole: slide(&whole),
                };
                let (chosen, _) = stride_travel(direction, &travel, self.stride);
                for (frame, t) in frames.iter_mut().zip(chosen) {
                    frame.travel = t;
                }
            }
            if let Ok(suffix) = clip.anim.suffix_str(clip.weapon) {
                self.strides.insert(suffix, measures);
            }
        }
        let frames = emit::CritterFrames {
            fps: clip.fps,
            directions,
        };
        let action_frame = match clip.contact {
            Some(contact) => emit::critter::action_frame_for_contact(contact.min(count - 1), count)
                .map_err(|e| e.to_string())?,
            None => 0,
        };
        let motion = match clip.motion {
            ClipMotion::Cycle | ClipMotion::InPlace => emit::Motion::Cycle,
            ClipMotion::Baked => emit::Motion::Baked,
        };
        let spec = emit::critter_frm_with(
            &frames,
            &emit::FrmOptions {
                action_frame,
                motion,
            },
        )
        .map_err(|e| e.to_string())?;
        let bytes = encode(&spec, &clip.source)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok((spec, true))
    }
}

impl Clip {
    /// Source units a cycle travels.
    fn cycle_units(&self) -> f32 {
        (self.cycle[0] * self.cycle[0] + self.cycle[1] * self.cycle[1]).sqrt()
    }
}

impl Shared<'_> {
    /// The armed sets a document gets at `level`.
    fn armed_sets(doc: &ActorDoc, options: &CritterOptions) -> Vec<ArmedSet> {
        let mut out: Vec<ArmedSet> = Vec::new();
        let mut push = |set: ArmedSet| {
            if !out.iter().any(|s| s.code == set.code) {
                out.push(set);
            }
        };
        for weapon in &doc.weapons {
            if !weapon.carried && options.level != AnimationLevel::Full {
                continue;
            }
            let chosen = weapon
                .form
                .as_ref()
                .and_then(|f| options.weapon_codes.get(&f.to_string()).copied())
                .or_else(|| family_weapon(&weapon.family));
            let Some((code, modes)) = chosen else {
                continue;
            };
            if code == WeaponCode::Unarmed {
                continue;
            }
            push(ArmedSet {
                code,
                modes,
                family: weapon.family.clone(),
                mesh: weapon.mesh.clone(),
                path: weapon.path.clone(),
            });
        }
        out.sort_by_key(|s| s.code);
        out
    }

    /// Renders and writes one sprite set above the minimal level.
    fn build_animated(
        &self,
        doc: &ActorDoc,
        key: &str,
        options: &CritterOptions,
        renderer: &mut dyn foundry_render::Renderer,
        textures: &MirTextures<'_>,
    ) -> Result<Option<String>, String> {
        let started = Instant::now();
        let dir = self.dir.join(key);
        let meta_path = dir.join("set.json");
        if meta_path.is_file() {
            return Ok(None);
        }
        let body = self.body_with(doc, &options.rigs)?;
        let animations = doc.animations.as_ref().ok_or("no animations")?;
        let armed = Shared::armed_sets(doc, options);
        // The falls' seed: the body's content only (appearance, skeleton,
        // stand), so the same person falls the same way whatever the look,
        // level or weapons.
        let mut seed_bytes = [0u8; 8];
        let body_key = format!(
            "{} {} {}",
            doc.appearance,
            doc.skeleton.as_deref().unwrap_or(""),
            animations.stand
        );
        seed_bytes.copy_from_slice(&Sha256::digest(body_key.as_bytes())[..8]);
        let maker = ClipMaker {
            body: &body,
            sources: Sources {
                mir: Some(self.mir),
                hashes: &animations.more,
                cache: RefCell::new(BTreeMap::new()),
            },
            options,
            seed: u64::from_le_bytes(seed_bytes),
            notes: RefCell::new(Vec::new()),
        };

        // The clips, in a fixed order.
        let mut clips: Vec<Clip> = vec![
            maker.looping(
                Anim::Stand,
                WeaponCode::Unarmed,
                &body.stand,
                &animations.stand,
                STAND_FPS,
                false,
                "stand".to_owned(),
            ),
            maker.looping(
                Anim::Walk,
                WeaponCode::Unarmed,
                &body.walk,
                &animations.walk,
                WALK_FPS,
                true,
                "walk".to_owned(),
            ),
        ];
        if let Some((run, hash)) = maker.sources.get("run") {
            clips.push(maker.looping(
                Anim::Run,
                WeaponCode::Unarmed,
                &run,
                &hash,
                WALK_FPS,
                true,
                source_name("run", &run),
            ));
        }
        let unarmed = WeaponCode::Unarmed;
        for (anim, slot, contact) in [
            (Anim::Dodge, "dodge", Some(0.5)),
            (Anim::HitFront, "hit_front", None),
            (Anim::Punch, "punch", Some(0.5)),
            (Anim::Kick, "kick", Some(0.5)),
            (Anim::GroundReach, "reach_ground", Some(0.5)),
            (Anim::MiddleReach, "reach_middle", Some(0.5)),
        ] {
            clips.extend(maker.once(anim, unarmed, slot, contact));
        }
        for fall in [Fall::Back, Fall::Front] {
            if let Some(clip) = maker.fall(fall) {
                let up = get_up(&clip);
                let dead = corpse(&clip);
                clips.push(clip);
                clips.push(up);
                clips.push(dead);
            }
        }
        if body.creature {
            let more = maker.creature_fallbacks(&clips, &armed, &animations.stand);
            clips.extend(more);
        }
        let mut weapon_meshes = BTreeMap::new();
        for set in &armed {
            let start = clips.len();
            clips.extend(maker.armed_stand(set));
            clips.extend(maker.armed_walk(set, &animations.walk));
            clips.extend(maker.armed_dodge(set));
            clips.extend(maker.equip(set, true));
            clips.extend(maker.equip(set, false));
            let attack = format!("{}.attack", set.family);
            let mut ranged = false;
            for mode in set.modes {
                let Some(anim) = mode.animation() else {
                    continue;
                };
                match mode {
                    AttackMode::Burst | AttackMode::Continuous => {
                        clips.extend(maker.burst(set, anim));
                    }
                    AttackMode::Throw | AttackMode::Punch | AttackMode::Kick => {}
                    _ => clips.extend(maker.once(anim, set.code, &attack, Some(0.3))),
                }
                ranged |= mode.is_ranged_fire();
            }
            if ranged {
                clips.extend(maker.point(set, &attack, true));
                clips.extend(maker.point(set, &attack, false));
            }
            for clip in &mut clips[start..] {
                clip.weapon_mesh.clone_from(&set.mesh);
            }
            if let Some(hash) = &set.mesh {
                let mesh = self
                    .mir
                    .mesh(hash)
                    .map_err(|e| format!("weapon {}: {e}", set.path))?;
                weapon_meshes.insert(hash.clone(), mesh);
            }
        }

        let weapon_bone = body.bones.weapon;
        if weapon_bone.is_none() && !armed.is_empty() {
            maker
                .notes
                .borrow_mut()
                .push("the skeleton has no weapon bone: weapons are not drawn".to_owned());
        }
        let feet = body.bones.feet.clone();
        let mut render = SetRenderer {
            shared: self,
            body: &body,
            look: options.look,
            stride: options.stride,
            renderer,
            textures,
            weapons: weapon_meshes,
            weapon_bone,
            feet,
            missing: BTreeSet::new(),
            key_prefix: format!(
                "{} {} {}",
                hex(&self.key_prefix),
                self.key(doc),
                options.look.key()
            ) + &format!(" stride {:?}", options.stride)
                + &if body.creature {
                    // A creature's clips also follow the creature rules,
                    // its rig and its scale (the set's own key has the
                    // scale, but the clips are cached by this one, and
                    // creatures of one look come in several sizes); a
                    // human's key is as before.
                    format!(" {CREATURE_RULES} {} scale {}", body.rig.key(), body.scale)
                } else {
                    String::new()
                },
            strides: BTreeMap::new(),
        };

        let mut set = AnimationSet::new();
        let mut real: BTreeMap<String, AnimationNote> = BTreeMap::new();
        let mut rendered = 0usize;
        let mut stand_frames = 0;
        let mut walk_frames = 0;
        let mut walk_units = 0.0;
        for clip in &clips {
            if set.contains(clip.anim, clip.weapon) {
                continue;
            }
            let (spec, fresh) = render.render(clip)?;
            rendered += usize::from(fresh);
            let suffix = clip
                .anim
                .suffix_str(clip.weapon)
                .map_err(|e| e.to_string())?;
            let frames = spec.directions[0].frames.len();
            if clip.anim == Anim::Stand && clip.weapon == unarmed {
                stand_frames = frames;
            }
            if clip.anim == Anim::Walk && clip.weapon == unarmed {
                walk_frames = frames;
                walk_units = clip.cycle_units();
            }
            real.insert(
                suffix,
                AnimationNote {
                    source: clip.source.clone(),
                    frames,
                    fps: spec.fps,
                    action_frame: spec.action_frame,
                },
            );
            set.insert(clip.anim, clip.weapon, spec)
                .map_err(|e| e.to_string())?;
        }
        let weapons: Vec<(WeaponCode, [AttackMode; 2])> =
            armed.iter().map(|s| (s.code, s.modes)).collect();
        let requirements = emit::animation::combat_requirements(&weapons);
        let filled = set
            .fill_placeholders(&requirements, Need::Required)
            .map_err(|e| e.to_string())?;
        let placeholders: Vec<String> = filled.iter().filter_map(|r| r.suffix().ok()).collect();
        let missing_required = set.missing(&requirements, Need::Required);
        if !missing_required.is_empty() {
            return Err(format!(
                "the set still lacks {} required animations",
                missing_required.len()
            ));
        }

        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut bytes_total = 0u64;
        let mut suffixes = Vec::new();
        for (suffix, spec) in set.by_suffix().map_err(|e| e.to_string())? {
            let bytes = encode(spec, &suffix)?;
            bytes_total += bytes.len() as u64;
            let path = dir.join(format!("{suffix}.frm"));
            std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            suffixes.push(suffix);
        }
        let mut meta = CritterSetMeta {
            schema: SET_SCHEMA,
            appearance: doc.appearance.clone(),
            label: doc
                .editor_id
                .clone()
                .unwrap_or_else(|| doc.form.to_string()),
            stand_frames,
            walk_frames,
            walk_cycle_units: walk_units,
            animations: suffixes,
            missing_textures: std::mem::take(&mut render.missing).into_iter().collect(),
            level: Some(options.level),
            real: real.clone(),
            placeholders: placeholders.clone(),
            weapons: armed
                .iter()
                .map(|s| {
                    (
                        s.code
                            .letter()
                            .map_or_else(|| "-".to_owned(), |l| char::from(l).to_string()),
                        s.path.clone(),
                    )
                })
                .collect(),
            bytes: bytes_total,
            rig: body.creature.then(|| body.rig.key()),
            notes: Vec::new(),
        };
        if body.creature {
            let mut notes = maker.notes.borrow().clone();
            notes.extend(
                body.dropped
                    .iter()
                    .map(|shape| format!("left out: {shape} (names no bone)")),
            );
            notes.extend(missing_texture_notes(&meta.missing_textures));
            meta.notes = notes;
        }
        let text = serde_json::to_string_pretty(&meta).expect("plain data");
        std::fs::write(&meta_path, text + "\n")
            .map_err(|e| format!("{}: {e}", meta_path.display()))?;
        let frames: usize = real.values().map(|n| n.frames).sum();
        let mut line = format!(
            "{} ({}): {} real [{}], {} placeholders [{}], {} frames x 6 ({} rendered now), {} bytes, {:.1} s",
            meta.label,
            &key[..12],
            real.len(),
            real.keys().cloned().collect::<Vec<_>>().join(" "),
            placeholders.len(),
            placeholders.join(" "),
            frames,
            rendered,
            bytes_total,
            started.elapsed().as_secs_f32()
        );
        for (suffix, measures) in &render.strides {
            let hexes: f32 = measures.iter().map(|m| m.hexes_per_cycle).sum::<f32>() / 6.0;
            let exact: f32 = measures.iter().map(|m| m.slide_exact).sum::<f32>() / 6.0;
            let matched: f32 = measures.iter().map(|m| m.slide_matched).sum::<f32>() / 6.0;
            let whole: f32 = measures.iter().map(|m| m.slide_whole).sum::<f32>() / 6.0;
            line.push_str(&format!(
                "; {suffix}: {hexes:.2} hexes a cycle, foot slide per cycle {exact:.1} px exact, \
                 {matched:.1} px matched, {whole:.1} px whole-hex"
            ));
        }
        for note in maker.notes.borrow().iter() {
            line.push_str(&format!("; note: {note}"));
        }
        // A person's set keeps its `set.json` as before; the line says it
        // for both kinds.
        for note in missing_texture_notes(&meta.missing_textures) {
            line.push_str(&format!("; WARNING {note}"));
        }
        Ok(Some(line))
    }
}

/// Renders a sprite set for every distinct human appearance in the slice
/// to `<out>/critters/`, with the run's options
/// ([`CritterOptions::for_run`]: the command line's and the slice's keys,
/// [`AnimationLevel::Minimal`] when neither names a level).
pub fn critters(inputs: &Inputs) -> Result<CrittersSummary, ConvertError> {
    critters_with(inputs, &CritterOptions::for_run(inputs)?)
}

impl CritterOptions {
    /// The options of a run: the level, deaths, stride, look and `--only`
    /// from the command line, else the slice (`animations`, `deaths`,
    /// `stride`, `figure_look`), else the first wave's (minimal level,
    /// default look). The slice's `[tone.figures]` is laid over the look's
    /// tone. Above minimal, every carried weapon's code and modes come from
    /// its rebalance class (`crate::catalogue::weapon_codes`), so that the
    /// armed set drawn is the one the map stage's weapon prototype asks
    /// for.
    pub fn for_run(inputs: &Inputs) -> Result<Self, ConvertError> {
        let settings = inputs.critter_settings()?;
        let level = settings.level.unwrap_or_else(|| {
            if inputs.layer_spec().is_some_and(|l| l.world.is_some()) {
                AnimationLevel::Combat
            } else {
                AnimationLevel::Minimal
            }
        });
        let mut look = if settings.look == Some(true) {
            FigureLook::readable()
        } else {
            FigureLook::default()
        };
        if let Some(curve) = inputs.slice.tone.as_ref().and_then(|t| t.figures) {
            look.tone.gain = curve.gain.unwrap_or(look.tone.gain);
            look.tone.gamma = curve.gamma.unwrap_or(look.tone.gamma);
            look.tone.saturation = curve.saturation.unwrap_or(look.tone.saturation);
            look.tone.contrast = curve.contrast.unwrap_or(look.tone.contrast);
        }
        if level == AnimationLevel::Minimal && !look.is_default() {
            return Err(ConvertError::Slice {
                name: inputs.slice.name.clone(),
                reason: "the figure look (figure_look, [tone.figures]) needs animations =                          \"combat\" or \"full\": the minimal level draws figures as the \
                         first wave did"
                    .to_owned(),
            });
        }
        let mut only = settings.only;
        let weapon_codes = if level == AnimationLevel::Minimal {
            BTreeMap::new()
        } else {
            let mir =
                Mir::open(&inputs.mir_dir()).map_err(|e| ConvertError::stage("critters", e))?;
            // An interior demo above minimal renders only the people its
            // room places: a combat set takes about 20 s, and the extract
            // holds every actor of the town around it.
            if only.is_empty()
                && let Some(id) = &inputs.slice.interior
                && let Some(doc) = mir
                    .interior(id)
                    .map_err(|e| ConvertError::stage("critters", e))?
            {
                let placed: BTreeSet<String> = doc
                    .references
                    .iter()
                    .filter(|r| {
                        matches!(
                            r.base_kind.as_deref(),
                            Some("NPC_" | "CREA" | "LVLN" | "LVLC")
                        )
                    })
                    .filter_map(|r| r.base_editor_id.clone())
                    .collect();
                only = if placed.is_empty() {
                    vec![String::new()]
                } else {
                    placed.into_iter().collect()
                };
            }
            // A layer above minimal renders the people its maps place: its
            // exterior windows and its interiors (`crate::layer`).
            if only.is_empty() && inputs.layer_spec().is_some() {
                let placed = crate::layer::actor_ids(inputs, &mir)?;
                only = if placed.is_empty() {
                    vec![String::new()]
                } else {
                    placed
                };
            }
            let rebalance = inputs.rebalance()?;
            crate::catalogue::weapon_codes(&mir, &rebalance)?
        };
        Ok(CritterOptions {
            level,
            look,
            deaths: settings.deaths.unwrap_or_default(),
            stride: settings.stride.unwrap_or_default(),
            weapon_codes,
            only,
            sampler: Arc::new(RagdollSampler),
            rigs: load_rigs(inputs)?,
        })
    }
}

/// The name of the rig file of a game: `rigs/fo3.toml` or `rigs/fnv.toml`.
pub fn rig_file_name(game: mir::GameVariant) -> String {
    crate::rebalance::file_name(game).to_owned()
}

/// The rigs stated for creature skeletons: `rigs/<game>.toml` in the slice
/// file's directory or any directory above it (as for the rebalance
/// tables), else none. The file is one table per skeleton, keyed by its
/// path as the extract writes it, each field of [`nif::Rig`] optional
/// (the human rig's value when left out), for example:
///
/// ```toml
/// ['meshes\creatures\dog\skeleton.nif']
/// feet = ["Bip01 L Foot", "Bip01 R Foot", "Bip01 L Finger0", "Bip01 R Finger0"]
/// head = "Bip01 Head"
/// rigid = "named_bone"
/// ```
pub fn load_rigs(inputs: &Inputs) -> Result<BTreeMap<String, nif::Rig>, ConvertError> {
    let start = inputs
        .slice_file
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let start = if start.is_absolute() {
        start
    } else {
        match std::env::current_dir() {
            Ok(dir) => dir.join(start),
            Err(_) => return Ok(BTreeMap::new()),
        }
    };
    let name = rig_file_name(inputs.game);
    let cwd = std::env::current_dir().ok();
    let Some(path) = find_rig_file(&start, cwd.as_deref(), &name) else {
        return Ok(BTreeMap::new());
    };
    let text = std::fs::read_to_string(&path).map_err(io(&path))?;
    parse_rigs(&text)
        .map_err(|e| ConvertError::stage("critters", format!("{}: {e}", path.display())))
}

/// Finds `rigs/<name>` walking up from `start`, then `fallback` when `start`
/// lies outside the repository tree.
fn find_rig_file(start: &Path, fallback: Option<&Path>, name: &str) -> Option<PathBuf> {
    let in_ancestors = |dir: &Path| {
        dir.ancestors()
            .map(|d| d.join("rigs").join(name))
            .find(|path| path.is_file())
    };
    in_ancestors(start).or_else(|| fallback.and_then(in_ancestors))
}

/// Parses a rig file ([`load_rigs`]); keys are lowercased.
pub fn parse_rigs(text: &str) -> Result<BTreeMap<String, nif::Rig>, String> {
    let table: BTreeMap<String, nif::Rig> = toml::from_str(text).map_err(|e| e.to_string())?;
    Ok(table
        .into_iter()
        .map(|(k, v)| (k.to_ascii_lowercase().replace('/', "\\"), v))
        .collect())
}

/// [`critters`] with options.
pub fn critters_with(
    inputs: &Inputs,
    options: &CritterOptions,
) -> Result<CrittersSummary, ConvertError> {
    let stage = |e: &dyn std::fmt::Display| ConvertError::stage("critters", e);
    let mir = Mir::open(&inputs.mir_dir()).map_err(|e| stage(&e))?;
    let palette_bytes = inputs.f2_file("color.pal")?;
    let palette = inputs.palette()?;
    let map = PaletteMap::try_new(&palette).map_err(|e| stage(&e))?;
    let dir = inputs.critters_dir();
    std::fs::create_dir_all(&dir).map_err(io(&dir))?;
    let yaws = direction_yaws(inputs)?;
    let minimal = options.level == AnimationLevel::Minimal;
    if minimal && !options.look.is_default() {
        return Err(stage(
            &"the minimal level draws figures as the first wave did; tone and outline need another level",
        ));
    }

    // The render path is part of the key, as for sprites.
    let backend = match inputs.backend {
        Backend::Auto => foundry_render::renderer(Backend::Auto, &inputs.calibration)
            .map_err(|e| stage(&e))?
            .backend(),
        other => other,
    };
    let mut prefix = Sha256::new();
    prefix.update(if minimal {
        STAGE_VERSION.as_bytes()
    } else {
        ANIMATED_STAGE_VERSION.as_bytes()
    });
    prefix.update(
        inputs
            .calibration
            .to_toml()
            .map_err(|e| stage(&e))?
            .as_bytes(),
    );
    prefix.update(Sha256::digest(&palette_bytes));
    prefix.update(crate::sprites::backend_name(backend).as_bytes());
    prefix.update(STAND_FPS.to_le_bytes());
    prefix.update(WALK_FPS.to_le_bytes());
    for yaw in yaws {
        prefix.update(yaw.to_le_bytes());
    }
    // The game from Fallout 3 on; New Vegas keys stay what they were.
    if inputs.game != mir::GameVariant::FalloutNewVegas {
        prefix.update(inputs.game.id().as_bytes());
    }
    if !minimal {
        prefix.update(
            format!(
                "level {} look {} deaths {:?} {} stride {:?} action {ACTION_FPS}",
                options.level.name(),
                options.look.key(),
                options.deaths,
                options.sampler.name(),
                options.stride
            )
            .as_bytes(),
        );
    }
    let shared = Shared {
        mir: &mir,
        map: &map,
        projection: Projection::new(&inputs.calibration).map_err(|e| stage(&e))?,
        yaws,
        key_prefix: prefix.finalize().to_vec(),
        dir: dir.clone(),
    };

    // Every actor document, in form order; one job per distinct set.
    let mut docs = Vec::new();
    for entry in mir.actors() {
        if let Some(doc) = mir.actor(&entry.form).map_err(|e| stage(&e))? {
            docs.push(doc);
        }
    }
    docs.sort_by(|a, b| a.form.cmp(&b.form));
    let selected = |doc: &ActorDoc| {
        options.only.is_empty()
            || doc.editor_id.as_deref().is_some_and(|id| {
                options
                    .only
                    .iter()
                    .any(|wanted| wanted.eq_ignore_ascii_case(id))
            })
    };
    let mut keys: Vec<Result<String, String>> = Vec::with_capacity(docs.len());
    let mut jobs: BTreeMap<String, usize> = BTreeMap::new();
    for (index, doc) in docs.iter().enumerate() {
        let key = Shared::renderable(doc, options.level)
            .and_then(|()| {
                if selected(doc) {
                    Ok(())
                } else {
                    Err("not selected for this run".to_owned())
                }
            })
            .map(|()| {
                if minimal {
                    shared.key(doc)
                } else {
                    shared.animated_key(doc, &Shared::armed_sets(doc, options), &options.rigs)
                }
            });
        if let Ok(key) = &key {
            jobs.entry(key.clone()).or_insert(index);
        }
        keys.push(key);
    }
    let jobs: Vec<(String, usize)> = jobs.into_iter().collect();

    let workers = if backend == Backend::Gpu {
        1
    } else {
        inputs.jobs.clamp(1, jobs.len().max(1))
    };
    let chunk = jobs.len().div_ceil(workers).max(1);
    let docs_ref = &docs;
    let shared_ref = &shared;
    type Outcome = Result<Option<String>, String>;
    let run = |slice: &[(String, usize)]| -> Result<Vec<Outcome>, String> {
        let mut renderer =
            foundry_render::renderer(backend, &inputs.calibration).map_err(|e| e.to_string())?;
        let textures = MirTextures {
            mir: &mir,
            cache: RefCell::new(BTreeMap::new()),
        };
        Ok(slice
            .iter()
            .map(|(key, index)| {
                let doc = &docs_ref[*index];
                if minimal {
                    shared_ref
                        .build(doc, key, renderer.as_mut(), &textures)
                        .map(|fresh| fresh.then(String::new))
                } else {
                    shared_ref.build_animated(doc, key, options, renderer.as_mut(), &textures)
                }
            })
            .collect())
    };
    let results: Vec<Outcome> = std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .chunks(chunk)
            .map(|slice| scope.spawn(move || run(slice)))
            .collect();
        let mut all = Vec::with_capacity(jobs.len());
        for handle in handles {
            let part = handle
                .join()
                .map_err(|_| "a render worker panicked".to_owned())
                .and_then(|r| r)
                .map_err(|e| stage(&e))?;
            all.extend(part);
        }
        Ok::<_, ConvertError>(all)
    })?;

    let mut summary = CrittersSummary {
        actors: docs.len(),
        sets: jobs.len(),
        ..CrittersSummary::default()
    };
    let mut outcome: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for ((key, _), result) in jobs.iter().zip(&results) {
        match result {
            Ok(Some(line)) => {
                summary.rendered += 1;
                if !line.is_empty() {
                    summary.lines.push(line.clone());
                }
            }
            Ok(None) => summary.reused += 1,
            Err(_) => summary.failed += 1,
        }
        outcome.insert(key, result.as_ref().err().map(String::as_str));
    }
    let mut index: Vec<CritterEntry> = docs
        .iter()
        .zip(&keys)
        .map(|(doc, key)| {
            let (set, error) = match key {
                Ok(key) => match outcome.get(key.as_str()).copied().flatten() {
                    Some(reason) => (None, Some(reason.to_owned())),
                    None => (Some(key.clone()), None),
                },
                Err(reason) => (None, Some(reason.clone())),
            };
            CritterEntry {
                actor: doc.form.to_string(),
                editor_id: doc.editor_id.clone(),
                name: doc.name.clone(),
                female: doc.female,
                health: doc.health,
                worked_health: None,
                set,
                error,
            }
        })
        .collect();
    let records = mir.records().map_err(|e| stage(&e))?;
    crate::catalogue::work_out_health(&records, &inputs.slice.plugins, &docs, &mut index)?;
    let index_path = dir.join("index.json");
    let text = serde_json::to_string_pretty(&index).expect("plain data");
    std::fs::write(&index_path, text + "\n").map_err(io(&index_path))?;
    if !minimal {
        write_report(inputs, &index)?;
    }
    Ok(summary)
}

/// `report.md`: per set, real and placeholder animations, from the sets'
/// own `set.json`, so it holds for reused sets too.
fn write_report(inputs: &Inputs, index: &[CritterEntry]) -> Result<(), ConvertError> {
    let mut seen = BTreeSet::new();
    let mut text = String::from(
        "# Critter sets\n\nOne line per sprite set: the animations rendered from the source \
         (with where each came from) and those that are a still of the stand.\n\n",
    );
    for entry in index {
        let Some(key) = &entry.set else { continue };
        if !seen.insert(key.clone()) {
            continue;
        }
        let meta = read_meta(inputs, key)?;
        text.push_str(&format!(
            "- **{}** `{}`: {} real, {} placeholders [{}]; {} bytes\n",
            meta.label,
            &key[..12.min(key.len())],
            meta.real.len(),
            meta.placeholders.len(),
            meta.placeholders.join(" "),
            meta.bytes
        ));
        for (suffix, note) in &meta.real {
            text.push_str(&format!(
                "  - `{suffix}` {} frames at {} fps, action frame {}: {}\n",
                note.frames, note.fps, note.action_frame, note.source
            ));
        }
    }
    let path = inputs.critters_dir().join("report.md");
    std::fs::write(&path, text).map_err(io(&path))
}

/// Reads `index.json` back; empty when the stage has not run.
pub fn read_index(inputs: &Inputs) -> Result<Vec<CritterEntry>, ConvertError> {
    let path = inputs.critters_dir().join("index.json");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(io(&path))?;
    serde_json::from_str(&text).map_err(|e| ConvertError::stage("critters", e))
}

/// The `set.json` of a logic-only build's placeholder set
/// (`crate::logic_only`): `animations` written, `bytes` in all.
pub fn placeholder_meta(animations: Vec<String>, bytes: u64) -> CritterSetMeta {
    CritterSetMeta {
        schema: SET_SCHEMA,
        appearance: "placeholder".to_owned(),
        label: "logic-only placeholder".to_owned(),
        stand_frames: 1,
        walk_frames: 8,
        walk_cycle_units: 0.0,
        animations,
        missing_textures: Vec::new(),
        level: None,
        real: BTreeMap::new(),
        placeholders: Vec::new(),
        weapons: BTreeMap::new(),
        bytes,
        rig: None,
        notes: Vec::new(),
    }
}

/// The actor index of a logic-only build (`crate::logic_only`): each actor
/// the rendered stage would draw under `options` (renderable at its level
/// and selected by `only`) gets the set `key`; the others keep the reason
/// the rendered stage gives. A creature selected by `only` gets the set
/// whatever its art and the level: nothing is drawn, and a creature's
/// logic (a talking robot, a terminal screen that speaks, a script that
/// moves or enables it) needs it placed.
pub fn placeholder_index(
    docs: &[ActorDoc],
    options: &CritterOptions,
    key: &str,
) -> Vec<CritterEntry> {
    let selected = |doc: &ActorDoc| {
        options.only.is_empty()
            || doc.editor_id.as_deref().is_some_and(|id| {
                options
                    .only
                    .iter()
                    .any(|wanted| wanted.eq_ignore_ascii_case(id))
            })
    };
    docs.iter()
        .map(|doc| {
            let drawable = if doc.kind == ActorKind::Npc {
                Shared::renderable(doc, options.level)
            } else {
                Ok(())
            };
            let verdict = drawable.and_then(|()| {
                if selected(doc) {
                    Ok(())
                } else {
                    Err("not selected for this run".to_owned())
                }
            });
            let (set, error) = match verdict {
                Ok(()) => (Some(key.to_owned()), None),
                Err(reason) => (None, Some(reason)),
            };
            CritterEntry {
                actor: doc.form.to_string(),
                editor_id: doc.editor_id.clone(),
                name: doc.name.clone(),
                female: doc.female,
                health: doc.health,
                worked_health: None,
                set,
                error,
            }
        })
        .collect()
}

/// Reads `<key>/set.json`.
pub fn read_meta(inputs: &Inputs, key: &str) -> Result<CritterSetMeta, ConvertError> {
    let meta_path = inputs.critters_dir().join(key).join("set.json");
    let text = std::fs::read_to_string(&meta_path).map_err(io(&meta_path))?;
    serde_json::from_str(&text).map_err(|e| ConvertError::stage("critters", e))
}

/// The animation files of sprite set `key`, by suffix.
pub fn read_set(inputs: &Inputs, key: &str) -> Result<BTreeMap<String, Vec<u8>>, ConvertError> {
    let dir = inputs.critters_dir().join(key);
    let meta = read_meta(inputs, key)?;
    let mut files = BTreeMap::new();
    for suffix in meta.animations {
        let path = dir.join(format!("{suffix}.frm"));
        files.insert(suffix, std::fs::read(&path).map_err(io(&path))?);
    }
    Ok(files)
}

/// A large look at one actor, for tuning: its stand pose at `scale` times
/// the map's size, facing each of `directions`, side by side on a mid-grey
/// ground, as RGBA. The actor is named by editor id.
pub fn preview(
    inputs: &Inputs,
    editor_id: &str,
    scale: f32,
    directions: &[usize],
) -> Result<(Vec<u8>, u32, u32), ConvertError> {
    let stage = |e: &dyn std::fmt::Display| ConvertError::stage("critters", e);
    let mir = Mir::open(&inputs.mir_dir()).map_err(|e| stage(&e))?;
    let palette = inputs.palette()?;
    let map = PaletteMap::try_new(&palette).map_err(|e| stage(&e))?;
    let mut found = None;
    for entry in mir.actors() {
        if let Some(doc) = mir.actor(&entry.form).map_err(|e| stage(&e))?
            && doc
                .editor_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(editor_id))
        {
            found = Some(doc);
            break;
        }
    }
    let doc = found.ok_or_else(|| stage(&format!("no actor named {editor_id}")))?;
    Shared::renderable(&doc, AnimationLevel::Combat).map_err(|e| stage(&e))?;
    let shared = Shared {
        mir: &mir,
        map: &map,
        projection: Projection::new(&inputs.calibration).map_err(|e| stage(&e))?,
        yaws: direction_yaws(inputs)?,
        key_prefix: Vec::new(),
        dir: inputs.critters_dir(),
    };
    let body = shared.body(&doc).map_err(|e| stage(&e))?;
    let pose = nif::pose(&body.skeleton, &body.stand, 0.0);
    let posed = body.posed(&pose);
    let textures = MirTextures {
        mir: &mir,
        cache: RefCell::new(BTreeMap::new()),
    };
    let tinted = Tinted {
        inner: &textures,
        tint: body.hair,
    };
    let mut renderer =
        foundry_render::renderer(inputs.backend, &inputs.calibration).map_err(|e| stage(&e))?;
    let mut outputs = Vec::new();
    for &direction in directions {
        let yaw = *shared
            .yaws
            .get(direction)
            .ok_or_else(|| stage(&format!("no hex direction {direction}")))?;
        let scene = body.scene(&posed, figure_transform(yaw, scale), &textures, &tinted);
        let mut output = renderer
            .render(&scene, Window::Fit)
            .map_err(|e| stage(&e))?;
        if body.creature {
            let rendered = output.rgba.clone();
            lift_keeping_colour(&mut output.rgba, LIFT_GAMMA);
            creature_colour(&rendered, &mut output.rgba);
        } else {
            lift(&mut output.rgba);
        }
        outputs.push(output);
    }
    let width: u32 = outputs.iter().map(|o| o.width + 8).sum();
    let height = outputs.iter().map(|o| o.height).max().unwrap_or(1);
    let mut rgba = vec![128u8; (width * height * 4) as usize];
    for alpha in rgba.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
    let mut left = 4u32;
    for output in &outputs {
        let top = height - output.height;
        for y in 0..output.height {
            for x in 0..output.width {
                let from = ((y * output.width + x) * 4) as usize;
                if output.rgba[from + 3] == 0 {
                    continue;
                }
                let to = (((top + y) * width + left + x) * 4) as usize;
                rgba[to..to + 3].copy_from_slice(&output.rgba[from..from + 3]);
            }
        }
        left += output.width + 8;
    }
    Ok((rgba, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_creature_lift_keeps_the_hue_and_a_grey_lifts_as_a_person() {
        // A red-brown hide: the people's lift washes it towards pink (the
        // weak channels rise most); the creature's keeps the ratios.
        let hide = [97u8, 43, 30, 255];
        let mut person = hide;
        lift_with(&mut person, LIFT_GAMMA);
        let mut creature = hide;
        lift_keeping_colour(&mut creature, LIFT_GAMMA);
        let ratio = |p: [u8; 4]| f32::from(p[1]) / f32::from(p[0]);
        assert!(ratio(person) > ratio(hide) + 0.05, "{person:?}");
        assert!((ratio(creature) - ratio(hide)).abs() < 0.02, "{creature:?}");
        // Both lift: the creature's luma rises as the person's does.
        let luma = |p: [u8; 4]| {
            0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
        };
        assert!(luma(creature) > luma(hide) * 1.2);
        // A grey is lifted alike by both, within rounding.
        let mut a = [90u8, 90, 90, 255];
        let mut b = a;
        lift_with(&mut a, LIFT_GAMMA);
        lift_keeping_colour(&mut b, LIFT_GAMMA);
        assert!(
            a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 1),
            "{a:?} {b:?}"
        );
        // Transparent and black pixels are left alone; a bright one caps at 255.
        let mut clear = [10u8, 200, 30, 0];
        lift_keeping_colour(&mut clear, LIFT_GAMMA);
        assert_eq!(clear, [10, 200, 30, 0]);
        let mut black = [0u8, 0, 0, 255];
        lift_keeping_colour(&mut black, LIFT_GAMMA);
        assert_eq!(black, [0, 0, 0, 255]);
        let mut hot = [250u8, 40, 20, 255];
        lift_keeping_colour(&mut hot, LIFT_GAMMA);
        assert_eq!(hot[0], 255);
    }

    #[test]
    fn a_saturated_creature_hide_keeps_its_rendered_colour_and_grey_lifts_in_full() {
        let lifted_and_toned = |pixel: [u8; 4]| {
            let mut p = pixel;
            lift_keeping_colour(&mut p, LIFT_GAMMA);
            FigureLook::readable().tone.apply(&mut p);
            p
        };
        let oklab = |p: [u8; 4]| quantize::oklab_from_rgb8([p[0], p[1], p[2]]);
        // A dark red-brown hide (synthetic, saturation about 0.19).
        let hide = [74u8, 36, 27, 255];
        let mut out = lifted_and_toned(hide);
        let before = out;
        creature_colour(&hide, &mut out);
        // The lift and tone alone take it well up in lightness (to salmon);
        // the rule keeps it within a quarter of that rise.
        let (l0, l1, l2) = (oklab(hide)[0], oklab(before)[0], oklab(out)[0]);
        assert!(l1 > l0 + 0.1, "{before:?}");
        assert!(
            l2 > l0 && l2 - l0 <= (l1 - l0) * 0.3,
            "{hide:?} {before:?} {out:?}"
        );
        // Its hue stays the hide's (within two degrees).
        let hue = |p: [u8; 4]| {
            let [_, a, b] = oklab(p);
            b.atan2(a).to_degrees()
        };
        assert!((hue(out) - hue(hide)).abs() < 2.0, "{out:?}");
        // A near-grey (a robot's metal) is left exactly as lifted.
        let metal = [60u8, 64, 61, 255];
        let mut grey = lifted_and_toned(metal);
        let lifted = grey;
        creature_colour(&metal, &mut grey);
        assert_eq!(grey, lifted);
        // Between the two thresholds the pull is partial.
        let fur = [90u8, 66, 50, 255];
        let mut part = lifted_and_toned(fur);
        let full = part;
        creature_colour(&fur, &mut part);
        assert!(oklab(part)[0] < oklab(full)[0] && oklab(part)[0] > oklab(fur)[0]);
        // Transparent and black pixels are untouched.
        let mut clear = [9u8, 9, 9, 0];
        creature_colour(&[200, 10, 10, 0], &mut clear);
        assert_eq!(clear, [9, 9, 9, 0]);
        let mut black = [5u8, 5, 5, 255];
        creature_colour(&[0, 0, 0, 255], &mut black);
        assert_eq!(black, [5, 5, 5, 255]);
    }

    #[test]
    fn a_missing_texture_is_a_note_naming_the_grey_fallback() {
        let notes = missing_texture_notes(&["textures\\creatures\\x.dds".to_owned()]);
        assert_eq!(notes.len(), 1);
        assert!(
            notes[0].contains("x.dds") && notes[0].contains("neutral grey"),
            "{notes:?}"
        );
        assert!(missing_texture_notes(&[]).is_empty());
    }

    #[test]
    fn levels_parse_and_default_to_combat() {
        assert_eq!(AnimationLevel::default(), AnimationLevel::Combat);
        for level in [
            AnimationLevel::Minimal,
            AnimationLevel::Combat,
            AnimationLevel::Full,
        ] {
            assert_eq!(level.name().parse::<AnimationLevel>(), Ok(level));
        }
        assert!("most".parse::<AnimationLevel>().is_err());
    }

    #[test]
    fn once_times_include_both_ends() {
        let times = once_times(1.0, 10);
        assert_eq!(times.len(), 11);
        assert_eq!(times[0], 0.0);
        assert_eq!(*times.last().unwrap(), 1.0);
        assert_eq!(once_times(0.0, 10), [0.0, 0.0]);
    }

    #[test]
    fn whole_hex_stride_lands_cycles_on_hexes() {
        // East: a hex is 32 pixels. 1.4 hexes in 4 frames rounds to 1.
        let travel = vec![[11.2f32, 0.0]; 4];
        let (exact, hexes) = stride_travel(1, &travel, Stride::Exact);
        assert!((hexes - 1.4).abs() < 1e-5);
        assert_eq!(exact, travel);
        let (whole, _) = stride_travel(1, &travel, Stride::WholeHexes);
        let total: f32 = whole.iter().map(|t| t[0]).sum();
        assert!((total - 32.0).abs() < 1e-3, "{total}");
        let offsets = emit::critter::travel_offsets(1, &whole).unwrap();
        assert_eq!(offsets.iter().map(|o| i32::from(o[0])).sum::<i32>(), 32);
    }

    #[test]
    fn a_planted_foot_that_moves_with_the_offsets_does_not_slide() {
        // The foot drawn in place moves back 8 pixels a frame while the
        // offsets carry the figure forward 8: it stays put.
        let feet: Vec<Feet> = (0..4)
            .map(|k| vec![([-8.0 * k as f32, 0.0], 0.0), ([0.0, 0.0], 10.0)])
            .collect();
        assert_eq!(foot_slide(&feet, &[[0, 0], [8, 0], [8, 0], [8, 0]]), 0.0);
        // Offsets a quarter too long: 2 pixels a frame of slide.
        let slide = foot_slide(&feet, &[[0, 0], [10, 0], [10, 0], [10, 0]]);
        assert!((slide - 6.0).abs() < 1e-4, "{slide}");
        // Four feet: every foot near the ground is planted.
        let four: Vec<Feet> = (0..4)
            .map(|k| vec![([-8.0 * k as f32, 0.0], 0.0); 4])
            .collect();
        assert_eq!(foot_slide(&four, &[[0, 0], [8, 0], [8, 0], [8, 0]]), 0.0);
        let slide = foot_slide(&four, &[[0, 0], [10, 0], [10, 0], [10, 0]]);
        assert!((slide - 24.0).abs() < 1e-4, "{slide}");
    }

    #[test]
    fn family_weapons_have_codes_and_modes() {
        assert_eq!(
            family_weapon("1hp"),
            Some((WeaponCode::Pistol, [AttackMode::Single, AttackMode::None]))
        );
        assert_eq!(
            family_weapon("2ha").map(|w| w.1[1]),
            Some(AttackMode::Burst)
        );
        assert_eq!(family_weapon("h2h"), None);
        assert_eq!(family_weapon("1gt"), None);
        for family in mir::ARMED_FAMILIES {
            assert!(family_weapon(family).is_some(), "{family}");
        }
    }

    #[test]
    fn empty_feet_has_zero_foot_slide() {
        let hover: Vec<Feet> = vec![Vec::new(); 4];
        assert_eq!(foot_slide(&hover, &[[0, 0], [8, 0], [8, 0], [8, 0]]), 0.0);
    }

    #[test]
    fn bundled_creature_rigs_parse_cleanly() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        for game in [
            mir::GameVariant::Fallout3,
            mir::GameVariant::FalloutNewVegas,
        ] {
            let path = root.join("rigs").join(rig_file_name(game));
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            let rigs =
                parse_rigs(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
            assert!(!rigs.is_empty(), "{} has no rigs", path.display());
            for (key, rig) in &rigs {
                assert_eq!(
                    rig.rigid,
                    nif::RigidRule::NamedBone,
                    "{} entry {key} must use named_bone rigid attachment",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn find_rig_file_falls_back_to_second_root_when_slice_is_outside_repo() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let outside = std::env::temp_dir();
        for game in [
            mir::GameVariant::Fallout3,
            mir::GameVariant::FalloutNewVegas,
        ] {
            let name = rig_file_name(game);
            let found = find_rig_file(&outside, Some(root), &name);
            assert_eq!(found, Some(root.join("rigs").join(&name)));
        }
    }

    #[test]
    fn creature_fall_falls_back_to_roll_when_ragdoll_fails() {
        struct FailingSampler;
        impl DeathSampler for FailingSampler {
            fn fall(
                &self,
                _: &nif::Skeleton,
                _: &nif::Pose,
                _: Fall,
                _: u64,
                _: f32,
            ) -> Result<Vec<nif::Pose>, String> {
                Err("simulated ragdoll explosion".to_owned())
            }
            fn name(&self) -> String {
                "failing".to_owned()
            }
        }
        let skeleton = nif::Skeleton {
            bones: vec![
                nif::Bone {
                    name: "Root".to_owned(),
                    parent: None,
                    local: nif::BoneTransform::default(),
                },
                nif::Bone {
                    name: "Head".to_owned(),
                    parent: Some(0),
                    local: nif::BoneTransform {
                        translation: [0.0, 0.0, 100.0],
                        ..nif::BoneTransform::default()
                    },
                },
            ],
        };
        let stand = nif::Animation {
            name: "Idle".to_owned(),
            duration: 1.0,
            looping: true,
            tracks: Vec::new(),
            text_keys: Vec::new(),
            accum_root: String::new(),
        };
        let rig = nif::Rig {
            feet: Vec::new(),
            weapon: Vec::new(),
            hand: String::new(),
            head: String::new(),
            upper_body: String::new(),
            rigid: nif::RigidRule::NamedBone,
        };
        let bones = rig.resolve(&skeleton);
        let rest = nif::pose(&skeleton, &stand, 0.0);
        let body = Body {
            skeleton,
            stand: stand.clone(),
            walk: stand,
            parts: Vec::new(),
            head: None,
            rest,
            hair: None,
            rig,
            bones,
            scale: 1.0,
            creature: true,
            dropped: Vec::new(),
        };
        let hashes = BTreeMap::new();
        let options = CritterOptions {
            deaths: DeathSource::Ragdoll,
            sampler: Arc::new(FailingSampler),
            ..CritterOptions::default()
        };
        let maker = ClipMaker {
            body: &body,
            sources: Sources {
                mir: None,
                hashes: &hashes,
                cache: RefCell::new(BTreeMap::new()),
            },
            options: &options,
            seed: 42,
            notes: RefCell::new(Vec::new()),
        };
        let clip = maker
            .fall(Fall::Back)
            .expect("creature fall must fall back to roll when ragdoll fails");
        assert_eq!(clip.anim, Anim::FallBack);
        assert!(clip.samples.len() >= 2);
        assert!(
            maker
                .notes
                .borrow()
                .iter()
                .any(|n| n.contains("simulated ragdoll explosion")),
            "ragdoll error note should still be recorded"
        );
    }
}
