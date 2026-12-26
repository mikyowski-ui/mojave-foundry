//! Logic-only builds (`--logic-only`, contracts 13): a layer whose maps
//! carry every placed person, item, door, container, terminal, exit link,
//! exit grid and trigger of a rendered build, and (after the simulation
//! stage) every program, reader and script row, on a blank floor and with
//! one shared placeholder picture per art list, so that quest logic can be
//! tested in the engine in seconds.
//!
//! The layer is planned exactly as a rendered build plans it (the same
//! windows, spacings, references, levels, pockets, links and open hexes:
//! `crate::layer`'s plan runs unchanged). What is left out is the drawing:
//!
//! - no mesh is rendered: each elevation's slicer run is handed only the
//!   references that become objects (doors, containers, items, the
//!   interactive set and kinds of the backdrop settings, the builder's
//!   interactive set, and the statics standing on a teleport door, the
//!   door's possible twin), and [`StubRenderer`] answers every render
//!   with one small grey box, so the slicer's own classification and its
//!   anchor rule give every object its hex;
//! - no ground, terrain, backdrop picture, lower-level context, preview or
//!   items page is made; every floor square is the blank tile;
//! - no person is rendered: the critter stage is replaced by
//!   [`critter_stage`], which writes the same actor index with one shared
//!   placeholder sprite set (a grey figure that stands and walks);
//! - the town picture of a hub is a flat frame with its markers placed by
//!   the same rule, from no geometry.
//!
//! What can differ from a rendered build of the same layer, and why, is in
//! contracts 13 ("Fidelity"): the painted walls and the sliced statics do
//! not block (no geometry is painted), so the walkable sets are supersets
//! of the rendered ones and whatever the builder derives from them (an
//! arrival hex beside a door, a ladder, a component closed as unreached)
//! may land elsewhere; an object the rendered build drops because its
//! render is empty is placed here.
//!
//! A logic-only build is marked: its map stage key starts with
//! [`KEY_TAG`] (so neither kind of build ever reuses the other's output),
//! its layer is named "... (logic-only)" in `vault-mod.toml`,
//! `map-report.md` says so on its first lines, and `<out>/logic-only.txt`
//! ([`MARKER_FILE`]) is written beside it (and removed by a rendered build
//! of the same directory). Its critter index lives in `critters-logic/`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use foundry_render::{Backend, RenderError, RenderOutput, Renderer, Scene, Window};
use mir::Mir;

use crate::config::{ConvertError, Inputs};

/// `<out>/logic-only.txt`: present exactly when the directory's map stage
/// output is a logic-only build.
pub const MARKER_FILE: &str = "logic-only.txt";

/// The first word of a logic-only map stage key.
pub const KEY_TAG: &str = "logic-only-4";

/// The directory, under `--out`, of a logic-only build's critter index
/// and placeholder set (a rendered build's is `critters/`).
pub const CRITTERS_DIR: &str = "critters-logic";

/// The key of the one shared placeholder sprite set.
pub const PLACEHOLDER_SET: &str = "placeholder";

/// The first object id of a logic-only build's first map
/// (`map_builder::LayerOptions::object_id_base`; map `m` starts
/// `m * map_builder::OBJECT_ID_STRIDE` higher). The engine numbers the
/// player and every object it makes in play from 1 and renumbers a loaded
/// map's object whose id is taken, which would shift the ids a test names
/// objects by.
pub const OBJECT_ID_BASE: u32 = 1 << 20;

/// The layer name's suffix in `vault-mod.toml`.
pub const NAME_SUFFIX: &str = " (logic-only)";

/// The placeholder box every render answers with: width, height.
const BOX: [u32; 2] = [8, 14];

/// A renderer that draws nothing: every fitted render is one small opaque
/// grey box standing on the anchor, every fixed rectangle is transparent.
/// It keeps the slicer's decisions that depend on geometry (classes,
/// anchors, hexes, skips) and drops the pictures.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubRenderer;

impl Renderer for StubRenderer {
    fn render(&mut self, scene: &Scene, window: Window) -> Result<RenderOutput, RenderError> {
        let [bw, bh] = [BOX[0] as i32, BOX[1] as i32];
        // The box on screen: standing on the anchor (screen (0, 0)).
        let anchor_box = [-bw / 2, -bh, bw - bw / 2, 0];
        let (origin, width, height, solid) = match window {
            Window::Fit if scene.instances.is_empty() => ([0, 0], 0, 0, None),
            Window::Fit => ([-bw / 2, -bh], BOX[0], BOX[1], Some(anchor_box)),
            Window::Rect {
                x,
                y,
                width,
                height,
            } => {
                let (w, h) = (width as i32, height as i32);
                let rect = [x, y, x + w, y + h];
                let meets = |b: [i32; 4]| {
                    b[0] < rect[2] && rect[0] < b[2] && b[1] < rect[3] && rect[1] < b[3]
                };
                // The anchor's box where the window shows it, else a box on
                // the window's bottom middle (a model whose origin lies
                // outside its own bounds).
                let solid = if scene.instances.is_empty() {
                    None
                } else if meets(anchor_box) {
                    Some(anchor_box)
                } else {
                    let cx = x + w / 2;
                    Some([cx - bw / 2, y + h - bh, cx - bw / 2 + bw, y + h])
                };
                ([x, y], width, height, solid)
            }
        };
        let pixels = (width as usize) * (height as usize);
        let mut rgba = vec![0u8; pixels * 4];
        let mut depth = vec![f32::INFINITY; pixels];
        if let Some(b) = solid {
            for j in 0..height as i32 {
                for i in 0..width as i32 {
                    let (sx, sy) = (origin[0] + i, origin[1] + j);
                    if sx >= b[0] && sx < b[2] && sy >= b[1] && sy < b[3] {
                        let k = (j * width as i32 + i) as usize;
                        rgba[k * 4..k * 4 + 4].copy_from_slice(&[128, 128, 128, 255]);
                        depth[k] = 0.0;
                    }
                }
            }
        }
        Ok(RenderOutput {
            origin,
            width,
            height,
            rgba,
            depth,
            backend: Backend::Cpu,
            missing_textures: Vec::new(),
            triangles: 0,
            skipped_triangles: 0,
        })
    }

    fn backend(&self) -> Backend {
        Backend::Cpu
    }
}

/// Whether `reference` can become an object of the map (rather than
/// painted or flattened geometry): an item, door or container kind; on a
/// painted map (backdrop settings) an interactive form or kind of the
/// settings, as the slicer rules; elsewhere a form of the builder's
/// interactive set or a terminal.
pub fn placeable(
    reference: &mir::Reference,
    config: &map_slicer::SlicerConfig,
    interactive: &BTreeSet<String>,
) -> bool {
    let kind = reference.base_kind.as_deref().unwrap_or("");
    let listed = |list: &[String]| list.iter().any(|k| k == kind);
    if listed(&config.item_kinds) || listed(&config.door_kinds) || listed(&config.container_kinds) {
        return true;
    }
    let form = reference.form.to_string();
    match &config.backdrop {
        // The slicer's own rule for a painted map: what is not interactive
        // there is painted, never an object.
        Some(settings) => {
            settings.interactive.contains(&form)
                || settings.interactive_kinds.iter().any(|k| k == kind)
        }
        None => interactive.contains(&form) || kind == "TERM",
    }
}

/// The references of one elevation a logic-only slicer run takes: the
/// [`placeable`] ones, and every other reference standing within the twin
/// reach of a teleport door (the exit door rule's candidates), in the
/// order they came.
pub fn run_references(
    references: &[mir::Reference],
    config: &map_slicer::SlicerConfig,
    interactive: &BTreeSet<String>,
) -> Vec<mir::Reference> {
    let doors: Vec<[f32; 3]> = references
        .iter()
        .filter(|r| r.teleport.is_some())
        .map(|r| r.transform.position)
        .collect();
    let reach = map_slicer::doors::TWIN_REACH;
    let near_door = |r: &mir::Reference| {
        let p = r.transform.position;
        doors.iter().any(|d| {
            let dx = p[0] - d[0];
            let dy = p[1] - d[1];
            let dz = p[2] - d[2];
            (dx * dx + dy * dy + dz * dz).sqrt() <= reach
        })
    };
    references
        .iter()
        .filter(|r| placeable(r, config, interactive) || near_door(r))
        .cloned()
        .collect()
}

/// One elevation's slicer run without rendering ([`run_references`],
/// [`StubRenderer`]).
#[allow(clippy::too_many_arguments)]
pub fn slice_run(
    assets: &dyn map_slicer::Assets,
    references: &[mir::Reference],
    interactive: &BTreeSet<String>,
    window: &mir::MapWindow,
    sampler: &mir::GroundSampler,
    projection: &foundry_render::Projection,
    palette: &quantize::PaletteMap,
    budget: &map_slicer::Budget,
    config: &map_slicer::SlicerConfig,
) -> Result<map_slicer::Sliced, map_slicer::SliceError> {
    let kept = run_references(references, config, interactive);
    let mut stub = StubRenderer;
    map_slicer::slice_with(
        assets, &kept, window, sampler, projection, &mut stub, palette, budget, config,
    )
}

/// Writes or removes `<out>/logic-only.txt`.
pub fn mark(out: &Path, logic_only: bool, layer: &str) -> Result<(), ConvertError> {
    let path = out.join(MARKER_FILE);
    if logic_only {
        let text = format!(
            "logic-only build of the layer {layer}\n\
             The maps carry every placed person, item, door, container, terminal, exit and \
             trigger on a blank floor with placeholder art; nothing was rendered.\n\
             Map stage key tag: {KEY_TAG}\n"
        );
        std::fs::write(&path, text).map_err(|source| ConvertError::Io { path, source })
    } else {
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(ConvertError::Io { path, source }),
        }
    }
}

/// Whether `<out>` holds a logic-only build (its marker file).
pub fn is_logic_only(out: &Path) -> bool {
    out.join(MARKER_FILE).is_file()
}

// ---- People --------------------------------------------------------------

/// The six hex steps on screen, north-east first (a walk cycle travels
/// along its facing's step).
const HEX_STEPS: [[f32; 2]; 6] = [
    [16.0, -12.0],
    [32.0, 0.0],
    [16.0, 12.0],
    [-16.0, 12.0],
    [-32.0, 0.0],
    [-16.0, -12.0],
];

/// Frames of the placeholder walk; the cycle travels two hex steps.
const WALK_FRAMES: usize = 8;

/// The placeholder figure: `width × height` of one palette index.
fn figure(index: u8, width: u32, height: u32) -> emit::critter::RenderedFrame {
    emit::critter::RenderedFrame {
        origin: [-(width as i32) / 2, -(height as i32)],
        width,
        height,
        pixels: vec![index; (width * height) as usize],
        travel: [0.0, 0.0],
    }
}

/// The placeholder sprite set: a grey figure that stands (one frame per
/// facing) and walks (two hex steps a cycle), every animation a fighter
/// needs, bare-handed or with any weapon in any attack mode, filled from the
/// stand. Without the armed ones the engine refuses every shot, and nobody
/// with a gun could hurt the player. Suffix to FRM bytes.
pub fn placeholder_set(index: u8) -> Result<BTreeMap<String, Vec<u8>>, String> {
    use emit::animation::{Anim, AnimationSet, AttackMode, Need, WeaponCode};
    let stand = emit::critter::CritterFrames {
        fps: 0,
        directions: std::array::from_fn(|_| vec![figure(index, 10, 30)]),
    };
    let walk = emit::critter::CritterFrames {
        fps: 0,
        directions: std::array::from_fn(|d| {
            (0..WALK_FRAMES)
                .map(|_| {
                    let mut f = figure(index, 10, 30);
                    let share = 2.0 / WALK_FRAMES as f32;
                    f.travel = [HEX_STEPS[d][0] * share, HEX_STEPS[d][1] * share];
                    f
                })
                .collect()
        }),
    };
    let mut set = AnimationSet::new();
    for code in WeaponCode::ALL {
        for (anim, frames) in [(Anim::Stand, &stand), (Anim::Walk, &walk)] {
            let frm = emit::critter::critter_frm(frames, 0).map_err(|e| e.to_string())?;
            set.insert(anim, code, frm).map_err(|e| e.to_string())?;
        }
    }
    let modes: Vec<AttackMode> = (0..=u8::MAX).filter_map(AttackMode::from_code).collect();
    let weapons: Vec<(WeaponCode, [AttackMode; 2])> = WeaponCode::ALL
        .iter()
        .flat_map(|code| modes.iter().map(move |mode| (*code, [*mode; 2])))
        .collect();
    set.fill_placeholders(
        &emit::animation::combat_requirements(&weapons),
        Need::Required,
    )
    .map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for (suffix, spec) in set.by_suffix().map_err(|e| e.to_string())? {
        let bytes = emit::FormatWriters::frm(&emit::LocalWriters, spec)
            .map_err(|e| format!("{suffix}: {e}"))?;
        out.insert(suffix, bytes);
    }
    Ok(out)
}

/// The critter stage of a logic-only build: the actor index the map stage
/// reads (`crate::critters::read_index`), every actor the rendered stage
/// would draw given the one placeholder set, and the set itself, under
/// [`CRITTERS_DIR`]. Renders nothing.
pub fn critter_stage(inputs: &Inputs) -> Result<crate::critters::CrittersSummary, ConvertError> {
    let stage = |e: &dyn std::fmt::Display| ConvertError::stage("critters (logic-only)", e);
    let mir = Mir::open(&inputs.mir_dir()).map_err(|e| stage(&e))?;
    let options = crate::critters::CritterOptions::for_run(inputs)?;
    let palette = inputs.palette()?;
    let map = quantize::PaletteMap::try_new(&palette).map_err(|e| stage(&e))?;
    let grey = map.nearest([150, 150, 150]).max(1);
    let dir = inputs.critters_dir();
    let set_dir = dir.join(PLACEHOLDER_SET);
    std::fs::create_dir_all(&set_dir).map_err(|source| ConvertError::Io {
        path: set_dir.clone(),
        source,
    })?;
    let files = placeholder_set(grey).map_err(|e| stage(&e))?;
    let mut bytes = 0u64;
    for (suffix, frm) in &files {
        let path = set_dir.join(format!("{suffix}.frm"));
        bytes += frm.len() as u64;
        std::fs::write(&path, frm).map_err(|source| ConvertError::Io { path, source })?;
    }
    let meta = crate::critters::placeholder_meta(files.keys().cloned().collect(), bytes);
    let text = serde_json::to_string_pretty(&meta).map_err(|e| stage(&e))?;
    let meta_path = set_dir.join("set.json");
    std::fs::write(&meta_path, text + "\n").map_err(|source| ConvertError::Io {
        path: meta_path,
        source,
    })?;
    let mut docs = Vec::new();
    for entry in mir.actors() {
        if let Some(doc) = mir.actor(&entry.form).map_err(|e| stage(&e))? {
            docs.push(doc);
        }
    }
    docs.sort_by(|a, b| a.form.cmp(&b.form));
    let mut index = crate::critters::placeholder_index(&docs, &options, PLACEHOLDER_SET);
    let records = mir.records().map_err(|e| stage(&e))?;
    crate::catalogue::work_out_health(&records, &inputs.slice.plugins, &docs, &mut index)?;
    let drawn = index.iter().filter(|e| e.set.is_some()).count();
    let index_path = dir.join("index.json");
    let text = serde_json::to_string_pretty(&index).map_err(|e| stage(&e))?;
    std::fs::write(&index_path, text + "\n").map_err(|source| ConvertError::Io {
        path: index_path,
        source,
    })?;
    Ok(crate::critters::CrittersSummary {
        actors: docs.len(),
        sets: 1,
        rendered: 0,
        reused: drawn,
        failed: docs.len() - drawn,
        lines: vec![format!(
            "logic-only: {drawn} of {} actors given the placeholder set ({} files)",
            docs.len(),
            files.len()
        )],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stub_renders_a_box_or_nothing() {
        let mut stub = StubRenderer;
        let empty = Scene {
            anchor: [0.0; 3],
            instances: Vec::new(),
        };
        let out = stub.render(&empty, Window::Fit).unwrap();
        assert_eq!((out.width, out.height), (0, 0));
        let rect = stub
            .render(
                &empty,
                Window::Rect {
                    x: -3,
                    y: -4,
                    width: 5,
                    height: 2,
                },
            )
            .unwrap();
        assert_eq!((rect.origin, rect.width, rect.height), ([-3, -4], 5, 2));
        assert!(rect.rgba.iter().all(|b| *b == 0));
    }

    #[test]
    fn the_placeholder_set_stands_and_walks() {
        let set = placeholder_set(7).unwrap();
        assert!(set.contains_key("aa"));
        assert!(set.contains_key("ab"));
        // Armed too: standing, walking and firing, single and burst.
        for suffix in ["ha", "hb", "hj", "ia", "ib", "ik", "jj", "mj", "dg"] {
            assert!(set.contains_key(suffix), "{suffix}: {:?}", set.keys());
        }
        assert_ne!(set["ha"], set["hb"], "the armed walk travels");
        for bytes in set.values() {
            vault_formats::frm::FrmArchive::parse(bytes).unwrap();
        }
        // Deterministic.
        assert_eq!(set, placeholder_set(7).unwrap());
    }
}
