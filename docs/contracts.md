# Shared contracts

Interfaces that more than one crate relies on. The lead owns this file.
Change it first, then the code.

## 1. Source space

The source game is Fallout 3 or Fallout: New Vegas (`fnv_esm::GameVariant`,
re-exported as `mir::GameVariant` and `mojave_convert::GameVariant`). Both
use the space, the cell grid and the plugin layout below. `mojave-convert`
decides the game once, before extract (`mojave_convert::source::resolve`:
the command line, then the slice, then the install's master and its `HEDR`
version; a disagreement is an error), and passes it to
`mir::extract_for_game`; every later stage reads it from `Inputs::game` or
`Mir::game()`. A stage whose output depends on the game hashes
`GameVariant::id` into its cache key from Fallout 3 on and nothing for New
Vegas, so New Vegas keys made before both games stay valid.

Positions from the source game are kept as they are stored:

- right-handed, **X east, Y north, Z up**, in game units;
- an exterior cell is 4096 units square; cell `(cx, cy)` covers
  `x ∈ [4096·cx, 4096·(cx+1))`, `y ∈ [4096·cy, 4096·(cy+1))`;
- a cell's land grid is 33 × 33 vertices at 128-unit spacing, row 0 at the
  south edge, column 0 at the west edge (verified on real data: 99.9 % of
  neighbouring cells share their edge exactly under this reading, about
  50 % under either flip);
- land texture quadrants are 0 south-west, 1 south-east, 2 north-west,
  3 north-east; an opacity position is `row * 17 + column` within its
  quadrant, row 0 south, column 0 west (verified the same way);
- land normals are signed bytes of length about 127;
- mesh node rotations are 3 × 3 matrices whose rows act on column vectors,
  child first then parent (verified on real skinned meshes);
- rotations on placed references are Euler angles in radians, stored
  `(rx, ry, rz)`, positive clockwise looking down the axis. A point is
  transformed as `R = Rz(-rz) · Ry(-ry) · Rx(-rx)` applied to the scaled
  local position, then translated. Only `mir::Transform::matrix` implements
  this; nothing else rebuilds it. **Provisional:** the sign is settled for
  rotation about Z, which is what almost every static uses. The order of
  the three axes is a calibration item for the first real-data run.

Nothing is rescaled or re-axed at extraction time, so calibration never
needs a second extract.

## 2. Content hashes and the MIR directory

- A content hash is the lowercase hex SHA-256 of the **source file bytes**
  (the NIF as stored, the DDS as stored). It names the converted file.
- Archive paths are compared lowercase with `\` separators, as stored.

```
<mir>/
  records.sqlite                 typed core tables + lossless raw subrecords
  meshes/<hash>.glb              one per distinct source mesh
  textures/<hash>.png            one per distinct source texture, RGBA8
  cells/<worldspace>/<x>_<y>.json    exterior cells, editor id lowercase
  interiors/<editor_id>.json         interior cells, editor id lowercase
  report.md
  manifest.json                  path → hash index, the extract inputs and the game (`game`)
```

Only `crates/mir` reads or writes this directory. Other crates go through
its API, never through the files.

**Manifest fields** (2026-11-23). Besides the path index and the extract
inputs, `manifest.json` records `game` (the plugin list's game, detected
from its first plugin or given to `mir::extract_for_game`; a manifest
without it reads as New Vegas), `records_revision` (the revision of the
tables in `records.sqlite`, `mir::RECORDS_REVISION`, within one
`SCHEMA_VERSION`: extract rebuilds an older one, and a reader of a table an
older file lacks returns `MirError::MissingTable`; 0 when absent) and
`notes` (things worth knowing that are not issues: a persistent reference
in a grid cell with no cell record, a cell whose land comes from the parent
worldspace).

**Tables** of `records.sqlite` (revision 1): `records`, `worldspaces`,
`cells`, `placed_refs`, `lands`, `navmeshes`, `statics`, `doors`,
`containers`, `inventory`, `misc_items`, `weapons` (with the combat
columns), `armors`, `ingestibles`, `ammo`, `npcs`, `creatures`,
`land_textures`, `texture_sets`, `scripts`, `script_variables`,
`embedded_scripts`, `quests`, `quest_stages`, `quest_objectives`, `topics`,
`topic_quests`, `infos`, `info_responses`, `conditions`, `terminals`,
`terminal_items`, `notes`, `note_quests`, `packages`, `actor_packages`,
`script_refs`, `quest_targets`, `bad_records`, plus `meta` (the game,
`meta.game`), `plugins` and `raw_subrecords` (the lossless store). Revision
1 added the game, terminals, notes, packages, actor packages, the script
and quest-target references and the weapon combat columns.

**Versions (2026-11-24).** `mir::SCHEMA_VERSION` covers the directory layout,
the JSON documents and the SQLite schema, and is 3: version 3 added
`Reference::primitive` to the cell documents (below). A directory of another
version is refused by `Mir::open` (`MirError::SchemaVersion`) and rebuilt by
`extract`, which is how an older cache of cells is replaced. The records
revision (`mir::RECORDS_REVISION`, 2) covers only the tables of
`records.sqlite` within one schema version.

**Primitive volumes (schema 3).** A reference's `primitive` is
`{ bounds: [x, y, z], shape }`, left out of the JSON when the reference has
none or a bound is not a finite number. It comes from the `XPRM` subrecord
(32 bytes in every reference of both retail masters: bounds, an editor
colour, an unnamed float and the shape code) and is kept for every reference
that has one, not only triggers: room, collision and multibound markers,
acoustic spaces and portals carry them too. `shape` is `"box"` (code 1),
`"sphere"` (2), `"portal_box"` (3) or `{"other": code}` (any other code;
`mir::PrimitiveShape`). `bounds` are the extents along the reference's local
axes, as stored, before the reference's scale; public documentation reads them
as half-extents (a box reaches from `-bounds` to `+bounds`, and a sphere's
first is its radius), and the converter uses that reading. The colour and the
unnamed float are not kept. `trigger_volume` is unchanged: a primitive on an
`ACTI` or `TACT` base. Counts in the retail masters (2026-11-24, from
`cargo run -p fnv-esm --example triggers`): Fallout 3, 4,137 references with a
primitive (1,111 on activators: 1,101 boxes and 10 spheres, 17 of them with a
stand-in model), no `XPRM` of another size; New Vegas, 5,677 (1,266 on
activators: 1,261 boxes and 5 spheres, 66 with a stand-in model), none of
another size.

**Tables, revision 2** (`docs/simulation-layer-spec.md`, appendix A; the
queries are in `crates/mir/src/simlogic.rs` and `logic.rs`). A reader of any
of them on a file written before revision 2 returns `MirError::MissingTable`.
New tables and what reads them (all methods are on `mir::Records`):

| Table | Columns | Typed query |
|---|---|---|
| `globals` | `form`, `editor_id`, `type_code`, `kind`, `value` | `globals()`, `global(&FormKey)`, `global_by_name(&str)` return `GlobalRow { form, editor_id, kind: Option<GlobalType>, value: Option<f32> }` (the initial value, whatever the type) |
| `game_settings` | `form`, `editor_id`, `kind`, `int_value`, `float_value`, `text_value` | `game_settings()`, `game_setting(&str)`, `game_setting_f32(&str)`, `game_setting_i64(&str)`; `GameSettingRow { form, name, value: Option<GameSettingValue> }`, typed by the name's first letter |
| `messages` | `form`, `editor_id`, `title`, `text`, `icon`, `flags`, `display_time`, `buttons` | `messages()`, `message(&FormKey)` return `MessageRow { form, editor_id, title, text, icon, flags, display_time, buttons }` with `is_message_box()` and `is_auto_display()` |
| `message_buttons` | `message`, `seq`, `text`, `conditions` | the `buttons` of a `MessageRow`: `MessageButtonRow { seq, text, conditions: Vec<ConditionRow> }` |
| `factions` | `form`, `editor_id`, `name`, `flags`, `flags2`, `relations` | `factions()`, `faction(&FormKey)`, `faction_by_name(&str)` return `FactionRow { form, editor_id, name, flags, relations }` with `reaction_towards(&FormKey)`, `is_hidden_from_pc()`, `is_evil()`, `tracks_crime()` |
| `faction_relations` | `faction`, `seq`, `other`, `modifier`, `reaction` | the `relations` of a `FactionRow`: `FactionRelationRow { other, modifier, combat_reaction }` with `reaction()` |
| `actor_ai` | `actor`, `kind`, `aggression`, `confidence`, `energy_level`, `responsibility`, `mood`, `services`, `trained_skill`, `trainer_level`, `assistance`, `aggro_radius_behaviour`, `aggro_radius`, `ai_from`, `voice`, `voice_from` | `actor_ais()`, `actor_ai(&FormKey)` return `ActorAiRow { actor, kind ("npc" or "creature"), ai: Option<AiData>, ai_from, voice, voice_from }`, resolved through the template flags (AI data flag `0x0010`, traits flag `0x0001`); `ai_from` and `voice_from` name the actor read |
| `actor_factions` | `actor`, `seq`, `faction`, `rank`, `from_actor` | `actor_factions(&FormKey)` returns `[ActorFactionRow { faction: Option<FormKey>, rank, from }]`, through the factions flag (`0x0004`) |
| `info_links` | `info`, `kind`, `seq`, `topic` | read into `InfoRow`: kind `choice` (`choices`), `link_from` (`link_from`), `follow_up` (`follow_up`), `add_topic` (`add_topics`); `info(&FormKey)` and `topic_info_rows(&FormKey)` return `InfoRow`, with `data()` for the flag accessors |
| `package_events` | `package`, `event`, `idle`, `topic`, `script_source` | the `events` of a `PackageRow` (`logic.rs`): `PackageEventRow { event ("on begin", "on end" or "on change"), idle, topic, script_source }` |
| `script_contexts` | `owner`, `context`, `script_type`, `flags`, `ref_count`, `compiled_size`, `variable_count`, `has_source`, `has_compiled` | `script_contexts(&FormKey)`, `script_context(&FormKey, &str)` return `ScriptContextRow` (those columns, `source`, `references`, `locals`) with `local(&str)` and `form_at(u32)` |
| `script_ref_list` | `owner`, `context`, `seq`, `kind`, `form`, `raw` | the `references` of a `ScriptContextRow`: `ScriptRefRow { index (1-based, as compiled code names it), resolved, entry: ScriptRefKind::Form(raw id) or Local(index) }` |
| `script_locals` | `owner`, `context`, `idx`, `name`, `flags` | the `locals` of a `ScriptContextRow`: `ScriptLocalRow { index, name, flags }` with `is_integer()` (flag bit 0) |
| `decode_skips` | `area`, `reason`, `count` | `decode_skips()` returns `[DecodeSkipRow { area ("PACK/PKDT"), reason, count }]`: what the decoders could not use, over the whole plugin list |

Columns revision 2 added to older tables: `infos.flag_bytes`, `knam`,
`knam_sig` and `speech_challenge` (`InfoRow` fields of the same names);
`packages.pkdt_size`, `behaviour_flags`, `behaviour_raw` and `type_flags`
(`PackageRow::pkdt_size`, `behaviour_flags`, `behaviour_flags_raw`,
`type_flags`; the raw word keeps the uninitialised fill and the plain one is
`None` when `PKDT` stores it) and `conditions.param1_ref`, `param2_ref`
(`ConditionRow::param1_ref`, `param2_ref`: the placed reference a parameter
names, for the functions in `fnv_esm::REFERENCE_PARAMETER_FUNCTIONS`).

`Records::ref_referrals` (and `referenced_ref_reasons`, grouped by reference)
gives each reference something points at with a `RefReason`: `QuestTarget`,
`Script`, `Condition`, `LinkedRef`, `EnableParent`, `EnableChild`,
`PackageTarget`, `PackageLocation` and, new in revision 2, two more: `RefReason::ConditionParam` (a condition's parameter
names the reference) and `RefReason::TeleportDestination` (the destination
door of a teleport door). `referenced_refs()` keeps the set it always
returned: only the reasons for which `RefReason::is_legacy()` is true, so
declutter output is unchanged. `referenced_refs_all()` adds the two new
reasons, and is what a consumer that wants every reference something points
at calls.

Row counts of the retail masters are in `docs/handoff-pass-1.md`, section 13.

**Paths.** `mir` owns path normalisation, and nothing else does it:
lowercase ASCII, `/` to `\`, a leading `data\` dropped, and the root
prefix added when missing (`meshes\` for a record's model path,
`textures\` for a texture-set or mesh texture path). Archive lookups
compare normalised strings. Bytes above 0x7F are decoded as Windows-1252
on the plugin side and Latin-1 on the archive side; the two differ only in
0x80 to 0x9F, which no shipped path uses. A lookup that fails for that
reason is reported as a missing file, not an error.

**Form identity.** A form is written `"<plugin, lowercase>:<local id, 6 hex
digits>"`, for example `"falloutnv.esm:0daebb"`, resolved through the
owning plugin's master list. Raw 32-bit form ids never leave `fnv-esm`
unresolved.

**Lookup order.** A loose file under the data directory wins over any
archive. Archives are searched in a fixed, sorted order, with `Update.bsa`
first. The order is recorded in `manifest.json`.

**Numbers.** JSON carries no non-finite float. A non-finite value in a
source record is an extraction error for that record: it is reported and
the record is skipped.

**Bad records.** One undecodable record never stops an extract. It is
counted, listed in `report.md` with its form and offset, and skipped.

**Caches below the stage keys (2026-11-24).** A stage key (`cache/map.key`)
says whether a whole stage can be skipped. When it cannot, the map stage
takes units from a content-hash store under `--cache-dir` (default
`<out>/cache`): every renderer call the slicer makes, keyed by the scene's
content, the texture content hashes, the window, the calibration, the backend
and `foundry_render::OUTPUT_REVISION`; every terrain ground, keyed by its land
inputs, the sampler digest (`GroundSampler::digest`), the overlay pixels, the
options (except `jobs`) and `map_terrain::OUTPUT_REVISION`; and every
preview PNG, keyed by its pixels and palette. No key holds a path or a time.
An entry is a header (magic, kind, key, length, SHA-256 of the payload)
followed by the payload; an entry failing any check is deleted and its work
redone; entries are written under a temporary name and renamed; nothing is
evicted. Source: `crates/mojave-convert/src/cache.rs`.

## 3. Mesh interchange (`.glb`)

`.glb` is the interface between extraction and rendering. Files are valid
glTF 2.0 binary. The writer and the reader both live in `nif::glb` and are
tested as a round trip; `foundry-render` reads meshes through that reader.

- glTF is Y-up. A source point `(x, y, z)` is written as `(x, z, -y)`;
  normals likewise. Readers invert with `(x, -z, y)`.
- **Units stay game units.** `asset.extras` carries
  `{"mojave": {"units": "game", "source_up": "z"}}` so that nobody mistakes
  them for metres.
- Node transforms are baked into vertex data. A file has one scene, one
  root node, and one mesh whose primitives are the source shapes in file
  order.
- Each primitive has `POSITION`, and `NORMAL`, `TEXCOORD_0`, `COLOR_0`
  (RGBA float) when the source has them, with `u32` indices, mode
  triangles. Strips are expanded.
- Each primitive has a material. `baseColorTexture` is omitted; the texture
  is named instead in `material.extras.mojave.textures`, the list of source
  texture paths (lowercase, `\` separators, slot order: diffuse, normal,
  glow, ...), because textures live beside the meshes by hash, not inside
  them. `alphaMode` is `OPAQUE`, `MASK` (with `alphaCutoff`) or `BLEND`.
- Collision is metadata only: `nodes[0].extras.mojave.collision`.
- Output is deterministic: fixed key order, no generator timestamp.

## 4. Tile space and the projection

Fallout 2 screen geometry comes from `vault_formats::geometry::HexGrid`. A
map has 100 × 100 floor squares and 200 × 200 hexes on the same plane.

**Tile space** is continuous `(s, t, e)`: `s` and `t` in floor squares, `e`
in storeys (one storey is the roof offset). With the grid origin at zero:

```
screen_x =  48·s + 32·t
screen_y = -12·s + 24·t - 96·e
```

These are the columns `(+48, -12)`, `(+32, +24)`, `(0, -96)` of the 2 × 3
projection matrix. `foundry-render` must not hard-code them: it derives
them from `HexGrid::square_corner` differences, and a test pins the values.

Relation to the integer grids, read from `HexGrid`:

- square index `q`: `s = 99 - q % 100`, `t = q / 100`; its corner is at
  screen `(-16, -2)` plus the projection of `(s, t, 0)`;
- hex index `x`: with `h = 199 - x % 200`, `r = x / 200`, the hex reference
  is the projection of `(h/2, r/2 + (h mod 2)/4, 0)` in exact arithmetic,
  and its centre is `(+16, +8)` from the reference;
- to find the hex or square under a point, project to the screen and call
  `HexGrid::pick_hex` / `pick_square`. Do not re-derive picking.

**View direction.** The projection's null space is `d = (2, -3, -1)` in
`(s, t, e)`. Depth is the coordinate along `d`, measured in metric space
(scale the components by tile and storey size first); larger is farther.
The viewer sees faces whose outward normal has a negative component along
`d`. Depth sorting and the depth buffer both use this one definition.

**Source to tile space.** A map window is anchored at a source point
`(x_west, y_north)`:

```
s = (x - x_west) / tile_units          east  → +s
t = (y_north - y) / tile_units         south → +t
e = (z - ground_z) / storey_units
```

`ground_z` is the terrain height under the object, so the flattened map
keeps objects on the floor. Defaults, all overridable in `foundry.toml`:

| Key | Default | Meaning |
|---|---|---|
| `units_per_metre` | 70.0 | source units per metre |
| `tile_metres` | 2.0 | one floor square |
| `pixels_per_metre_vertical` | 32.0 | so one storey, 96 px, is 3 m |
| `yaw_quarter_turns` | 0 | rotates the window about Z in 90° steps |

So `tile_units = 140`, `storey_units = 210`, and one map covers 14 000
source units on a side, about 3.4 cells.

## 5. Images

Crates exchange images as plain buffers, not through a shared image type:

- RGBA8, row-major, top row first, straight (non-premultiplied) alpha,
  `width * height * 4` bytes;
- indexed, row-major, one byte per pixel, index 0 transparent;
- depth, row-major `f32`, the depth of section 4, `f32::INFINITY` where
  nothing was drawn.

Colour values in MIR textures are the stored bytes; no gamma conversion is
applied at extraction.

## 6. Determinism

- Identical inputs and configuration give byte-identical outputs.
- No hash-order iteration reaches an output. No timestamps, host names or
  absolute paths in outputs.
- `--jobs` changes speed only. Parallel work is collected and written in a
  sorted order.
- A cached unit is byte-identical to the work it replaces. Bump the crate's
  `OUTPUT_REVISION` (`foundry_render`, `map_terrain`) when its output
  changes, and the `cache` module's revision constants (`RENDER_REVISION`,
  `GROUND_REVISION`, `PREVIEW_REVISION`) when a key or an encoding changes.
- The GPU and CPU render paths agree within the tolerance stated in
  `foundry-render`. Byte-identical output across machines is guaranteed
  only for the CPU path; a cache entry records which path produced it.

## 7. Errors

Each crate has one `thiserror` error enum. Parse errors carry the byte
offset. No `unwrap` or `expect` on data that came from a file.

## 8. Sprite foundry interfaces (M2)

The four M2 crates do not depend on each other. `mojave-convert` chains
them, passing the plain buffers of section 5.

### 8.1 `foundry-render`

```rust
pub struct Calibration { /* section 4 keys, plus supersample (4), alpha_threshold (0.5),
                           contrast (1.0 = off), key light direction and intensity, ambient */ }
impl Calibration { pub fn from_toml(text: &str) -> Result<Self, RenderError>; }

pub struct Projection { /* built from a Calibration and HexGrid */ }
impl Projection {
    pub fn tile_from_source(&self, anchor: [f32; 3], p: [f32; 3]) -> [f32; 3]; // (s, t, e)
    pub fn screen(&self, ste: [f32; 3]) -> [f32; 2];
    pub fn depth(&self, ste: [f32; 3]) -> f32;
    pub fn unproject(&self, screen: [f32; 2], depth: f32) -> [f32; 3];          // inverse of the two above
}

pub struct Instance<'a> {
    pub mesh: &'a nif::StaticMesh,
    pub transform: [[f32; 4]; 3],            // source space, from mir::Transform::matrix
    pub textures: &'a dyn TextureSource,     // texture path -> RGBA8 image, None if missing
}
pub struct Scene<'a> { pub anchor: [f32; 3], pub instances: Vec<Instance<'a>> }

pub enum Window { Fit, Rect { x: i32, y: i32, width: u32, height: u32 } } // screen pixels, anchor at (0, 0)

pub struct RenderOutput {
    pub origin: [i32; 2],    // screen position of pixel (0, 0), relative to the projected anchor
    pub width: u32, pub height: u32,
    pub rgba: Vec<u8>,       // alpha is 0 or 255 after the threshold
    pub depth: Vec<f32>,
}
pub trait Renderer { fn render(&mut self, scene: &Scene, window: Window) -> Result<RenderOutput, RenderError>; }
pub struct CpuRenderer;      // reference path, deterministic everywhere
pub struct GpuRenderer;      // wgpu, headless; construction fails cleanly with no adapter
pub fn renderer(backend: Backend, calibration: &Calibration) -> Result<Box<dyn Renderer>, RenderError>; // Auto | Cpu | Gpu
```

`Window::Rect` lets a caller render a large scene in pieces. A missing
texture renders as flat mid-grey and is counted, not an error.

### 8.2 `quantize`

```rust
pub struct PaletteMap { /* allowed indices and a lookup table */ }
impl PaletteMap { pub fn new(palette: &vault_formats::Palette) -> Self; }
pub enum Dither { None, Ordered { strength: f32 } }
pub fn quantize(rgba: &[u8], width: u32, height: u32, map: &PaletteMap, dither: Dither) -> Vec<u8>;
pub fn outline(indexed: &mut [u8], width: u32, height: u32, map: &PaletteMap); // 1 px dark inner edge
pub fn to_rgba(indexed: &[u8], palette: &vault_formats::Palette) -> Vec<u8>;
```

Index 0 is produced only for alpha below 128. The colour-cycling ranges
(`palette::CYCLE_RANGES`), the red pulse index and unmapped indices are
never produced for opaque pixels.

### 8.3 `emit`

```rust
pub struct FrmSpec { pub fps: u16, pub action_frame: u16, pub directions: Vec<FrmDirection> } // 1 or 6
pub struct FrmDirection { pub shift: [i16; 2], pub frames: Vec<FrmFrameSpec> }
pub struct FrmFrameSpec { pub width: u16, pub height: u16, pub displacement: [i16; 2], pub pixels: Vec<u8> }

pub trait FormatWriters {            // the swap point for upstream writers
    fn frm(&self, spec: &FrmSpec) -> Result<Vec<u8>, EmitError>;
    fn lst(&self, lines: &[LstLine]) -> Result<Vec<u8>, EmitError>;
    fn msg(&self, entries: &[MsgEntry]) -> Result<Vec<u8>, EmitError>;
    fn gam(&self, section: GamSection, vars: &[GamVar]) -> Result<Vec<u8>, EmitError>;
    fn pro(&self, prototype: &Prototype) -> Result<Vec<u8>, EmitError>;   // wraps vault-formats
    fn map(&self, map: &MapFile) -> Result<Vec<u8>, EmitError>;           // wraps vault-formats
}
pub struct LocalWriters;             // this repository's adapters
pub struct ModLayer { /* manifest + BTreeMap<vfs path, bytes> */ }
impl ModLayer { pub fn write(&self, dir: &Path) -> Result<(), EmitError>; }
```

A sprite frame is placed by the engine with its bottom-centre at the hex
anchor plus the direction shift (`FrmFrame::world_rect`). `emit` provides
the helper that turns a `RenderOutput` origin and size into that shift.

### 8.4 `foundry-gallery`

```rust
pub struct Tile<'a> { pub label: &'a str, pub metrics: &'a [(String, String)],
                      pub rgba: &'a [u8], pub width: u32, pub height: u32,
                      pub compare: Option<(&'a [u8], u32, u32)> }
pub fn contact_sheet(tiles: &[Tile], options: &SheetOptions) -> Sheet;   // RGBA8
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Vec<u8>;
```

### 8.5 As built

Where the M2 crates differ from the sketches above, the code wins:

- every function that takes a buffer returns `Result` (bad lengths are an
  error, never a panic); `sprite_shift` too, since a shift can overflow;
- renderers are built with `::new(&Calibration)`; `TextureSource` is
  `fn texture(&self, path: &str) -> Option<Cow<'_, Texture>>`;
- the projected anchor of a sprite is the **hex centre**
  (`HexGrid::hex_center`);
- the key light direction is given in map axes `(s, t, e)`, so it stays
  upper-left whatever the yaw; yaw turns source offsets counter-clockwise
  seen from above;
- depth is the metric position projected on the unit view direction, in
  metres; a resolved pixel's depth is its nearest covered sub-sample;
- alpha 128 or more is opaque everywhere; palette white previews as 252
  because the palette's 6-bit channels are multiplied by 4;
- the pipeline's default render path is the CPU one, for byte-identical
  output on every machine; `--backend gpu` opts in.

## 9. Map pipeline interfaces (M3)

Three crates, independent of each other; `mojave-convert` chains them.
Shared, already built: `mir::MapWindow` (the square of the worldspace one
map covers; its north-west corner is the tile-space origin),
`mir::GroundSampler` (terrain height, normal, slope), and
`foundry_render::Projection`.

**Map screen space** is `HexGrid::default()`: origin zero. The engine
draws the floor tile of square `q` with its top-left at
`square_corner(q, false)`, and an object at hex `x` with its frame's
bottom-centre at `hex_center(x)` plus the FRM shift plus the object's own
displacement. `Projection::screen` of a tile-space point is in the same
space. A floor tile is 80 × 36; the pixels of it that belong to square `q`
are exactly those for which `pick_square` returns `q` (a parallelogram
that fills the box corner to corner), so tiles cut that way cover the map
with no gap and no overlap.

**Ground-relative height.** An object's storey coordinate is measured from
the terrain under its own origin: pass `[x_west, y_north, ground_z]` as the
projection anchor for that object. The map is flat; the terrain's relief
survives only as shading.

**What a mod layer can do** at the pinned revision decides the output
shape: a layer file replaces the base file whole, with no merging. So the
layer ships full copies of every list it extends (art lists, prototype
lists, prototype message files), built from the user's own base files plus
the new entries. An art list holds 4,096 entries **including** the base
game's (about 1,670 walls and 1,860 scenery in a stock install). Maps are
registered in the manifest's `[[maps]]`.

**Per-game slicer profile.** `mojave_convert::map::slicer_defaults(game)`
is the `SlicerConfig` every map run starts from: New Vegas gets
`SlicerConfig::default()` unchanged; Fallout 3 replaces the pattern lists
(`relief_patterns`, `flat_patterns`, `sprite_patterns`, `name_prefixes`)
with the Capital Wasteland's, and also sets `skip_blend_shapes` (leave out
shapes that blend onto the scene: untextured multiply planes and additive
glows, which draw as blank white planes) and `skip_flat_fills` (leave out
shapes whose texture coordinates sample one texel). Nothing else differs.

**Declutter wiring** (2026-11-23). `SlicerConfig::declutter` is `None`
unless the run's profile (`Inputs::declutter_profile`: `--declutter`,
else the slice's `[declutter] profile`, else
`mojave_convert::declutter::default_profile(game)`, `off` for both games)
is `readable`. Then it is `mojave_convert::declutter::profile`: the game's
readable preset, the slice's `[declutter]` and `[tone]` keys over it, and
`protected_refs` = `Records::referenced_refs()` (all of the plugin list's;
the slicer matches only those it is handed). `BuildOptions::interactive`
is filled in the same run only: those references, every window reference
whose base kind is in `protected_kinds` or the default list (every item kind, so an item `protect_items = false` leaves standing stays interactive), and every teleport door. The
profile name is in the map stage's key only when it is not `off`; the
slice tables are in the slice's TOML, which is in the key already.

### 9.1 `map-terrain`

```rust
pub struct Overlay<'a> { pub origin: [i32; 2], pub width: u32, pub height: u32, pub rgba: &'a [u8] } // map screen space
pub struct TerrainOptions { pub library_cap: usize, pub dither_strength: f32, pub relief: f32, pub jobs: usize }
pub struct Ground {
    pub tiles: Vec<Vec<u8>>,   // the tile library: 80 × 36 indexed images, index 0 outside the parallelogram
    pub squares: Vec<u16>,     // 10,000 entries: library index for each square, numbered as HexGrid does
    pub stats: GroundStats,
}
pub fn build_ground(mir: &Mir, worldspace: &str, window: &MapWindow, sampler: &GroundSampler,
                    projection: &Projection, calibration: &Calibration, map: &PaletteMap,
                    overlays: &[Overlay], options: &TerrainOptions) -> Result<Ground, TerrainError>;
```

Ground colour is evaluated per pixel: unproject the pixel to the ground,
blend the land texture layers there, multiply by vertex colour, shade from
the terrain normal, composite the overlays, quantize with ordered dither at
absolute coordinates, then deduplicate the 10,000 tiles into at most
`library_cap`.

### 9.2 `map-slicer`

```rust
pub enum ArtCategory { Walls, Scenery, Items }
pub enum Role { WallStrip, Scenery, Door, Container, Item }
pub struct Budget { pub walls: usize, pub scenery: usize, pub items: usize }   // free entries per list
pub struct ArtImage { pub category: ArtCategory, pub width: u32, pub height: u32, pub pixels: Vec<u8>,
                      pub shift: [i16; 2], pub source: String }
pub struct Placement { pub art: usize, pub hex: i32, pub displacement: [i32; 2], pub role: Role,
                       pub reference: String /* form key */, pub blocking: bool }
pub struct BakedOverlay { pub origin: [i32; 2], pub width: u32, pub height: u32, pub rgba: Vec<u8> }
pub struct Sliced { pub art: Vec<ArtImage>, pub placements: Vec<Placement>, pub overlays: Vec<BakedOverlay>,
                    pub blocked_hexes: Vec<i32>, pub skipped: Vec<Skipped>, pub report: BudgetReport }
pub fn slice_statics(mir: &Mir, references: &[mir::Reference], window: &MapWindow, sampler: &GroundSampler,
                     projection: &Projection, renderer: &mut dyn Renderer, map: &PaletteMap,
                     budget: &Budget, config: &SlicerConfig) -> Result<Sliced, SliceError>;
```

Every reference is classified: skipped (effects, markers, disabled, no
mesh), baked into the ground (flat meshes flattened; rocks and cliffs
rendered in relief, their footprint returned in `blocked_hexes`), a single
sprite, or sliced into per-hex strips. A strip holds the pixels whose
surface point, found through the depth buffer, stands over that hex.
Exceeding `budget` is `SliceError::FidBudget`, whose message names the
list, the cap, the demand and the largest contributors.

### 9.3 `map-builder`

```rust
pub struct BuildInput<'a> { /* map name and number, window, sampler, projection, the ground,
                              the slicer's art and placements and blocked hexes, the cells (for navmeshes
                              and teleports), the base game's files, options */ }
pub struct Built { pub layer: emit::ModLayer, pub walkable: Vec<bool> /* 40,000 */, pub report: BuildReport }
pub fn build_map(input: &BuildInput) -> Result<Built, BuildError>;
pub fn base_file_paths() -> &'static [&'static str];   // what the caller should read from the Fallout 2 install
```

A hex is walkable when a navmesh triangle covers it, the terrain there is
under the slope limit, and nothing blocks it. Hexes that are not walkable
and hold no blocking object get an invisible blocker. A teleport door
becomes a door object and an exit that leads to a stub map of its own,
standing in for the interior it opens on, and back to that same door.

### 9.4 As built

- Under Fallout 2 the engine resolves a map's number through
  `data/maps.txt`, not through the manifest, so the layer ships a full
  `maps.txt` (the base file plus the new records) and registers the maps in
  the manifest as well. Without the base file, exits cannot resolve.
- Only critter, scenery and wall art blocks movement. Containers and items
  get an invisible blocker beside them.
- Floor tile indices 0 and 1 are reserved (1 means blank); an empty tile
  list is padded so that real tiles start at 2.
- Exit grids are the misc prototypes 16 to 23.
- Objects are drawn in ascending hex number, row by row. Strip slicing and
  the map preview both rely on that order.
- Containers are item prototypes, so their art goes in the items list.
- A "flattened" ground overlay is rendered with its height scaled by 1e-3,
  since the renderer refuses a singular transform.
- Square ownership is offset from integer tile coordinates: use
  `pick_square`, never `floor(s)`.
- `MapWindow::tile` ignores `yaw_quarter_turns`; `Projection` applies it.
  The map stage has only been run at yaw 0.
- A sliced object blocks the hexes within its bounding footprint, except
  those in `SlicerConfig::open_hexes`, which also never merge into a run.
  The map stage fills them from `map_builder::walk::standable_hexes` (the
  navmesh and the slope limit, in cells that have a navmesh). A run that
  extends the base lists keeps only hexes within 6 steps of a teleporting
  door (`DOOR_APPROACH`): opened everywhere, the strips that can no longer
  merge overflow its walls list. A standalone run opens every standable
  hex (`mojave_convert::map::OpenPolicy`); its budget ladder pays for the
  extra strips. `map-report.md`'s `## Open hexes` gives the policy and the
  counts.
- The map stage hands the slicer the references whose origin lies in the
  window. A standalone run also hands it every static (`STAT`, `SCOL`)
  whose origin lies outside but whose placed bounding footprint overlaps
  the window: left out, a control tower or a hotel wing straddling the
  edge leaves the ground under it bare (at Nellis painted black in the
  source). The slicer drops their pixels off the map.
- `SlicerConfig::landmark_walkers` is every hex `map_builder::walk::verdicts`
  calls walkable with nothing blocked (navmesh and slope, and slope alone
  in cells without a navmesh), in both modes.
- `BuildOptions::protected_hexes` is every hex of the slicer's merged strip
  runs (`Placement::run`, first to last hex of its row). The slicer does
  not report a landmark's blocked core apart from relief in
  `Sliced::blocked_hexes`, so that core is left to the builder's own
  test (`cover::Cover::stands_on`).
- Walking surfaces of a sliced object near an open hex (facing up, 8 to
  80 units above the terrain) are not strip pixels. They are placed as
  `Role::FloorPiece`: scenery art with `FLAT | NONBLOCKING |
  NO_TRANSLUCENCY`, which the engine draws under every character and never
  cuts with the see-through circle. A strip keeps posts, railings, roofs.
- The engine's circle cuts scenery and wall art alike; only a
  translucency bit on the object exempts it, and `FLAT` alone does not.
- A base prototype list does not always name its files by position; a new
  prototype whose conventional name is taken gets `mfNNNNNN.pro`.

As built for the demonstration maps (2026-11-22):

- **Standalone mode** (owner decision, 2026-11-22, for demonstration
  layers only): `map_builder::BuildOptions::standalone`, set by
  `mojave-convert map --standalone` and `all --standalone`. The layer's
  `art/walls/walls.lst` starts empty and `art/tiles/tiles.lst` starts with
  its two reserved entries only, so about 4,096 and 4,094 entries are the
  map's. Every other art list, the prototype lists and the message files
  are extended as before. Stock maps draw the wrong walls and floors while
  such a layer is mounted. `verify_layer` accepts the two replaced lists
  and names them in `VerifyReport::replaced_art_lists`; any other list
  that drops base entries is still refused.
- **Budgets.** `map_builder::art_budget(base_files, standalone)` gives, per
  art list, the entries kept, free, and the builder's own share
  (`available()` is the caller's). A standalone run gives the slicer and
  the terrain library exactly `available()`. A run without the flag keeps
  the numbers it always had (free entries less 8, tiles capped at 2,000),
  computed from the same `art_budget`; a unit test pins the equality, and
  the real Goodsprings layer is byte-identical. The mode is part of the map
  stage's cache key only when set, so earlier keys stay valid.
- **Terrain method.** `TerrainOptions::library_method`: standalone runs use
  `LibraryMethod::GreedyMerge` (lower error than k-means at every cap
  measured); other runs keep the default `KMeans`, and with it their bytes.
- **Floor tile 1** is verified against the engine's rules: a cleared tile
  pair is `(1, 1)` and roof index 1 is never drawn, while floor index 1 is
  drawn like any other floor. Entries 0 and 1 are what a standalone tile
  list keeps (`emit::RESERVED_TILE_ENTRIES`).
- **Landmarks.** A mesh above `max_sliced_hexes` (2,500) that matches no
  relief or terrain pattern is a landmark, `ClassKind::Landmark`: rendered
  upright and placed as scenery **pieces** (not bands) of at most 512 x 352
  pixels, at most 160 per landmark. The engine's 640 x 480 view draws an
  object only when its anchor hex is within a margin around the screen,
  so each piece is anchored near its own pixels, at a hex late enough in
  the draw order that no walker is drawn over a wall; hexes where that
  cannot hold are sealed. `LandmarkStats` counts `pieces`, `tiles` (pieces
  of the visibility cut), `visibility_splits`, `sorting_splits`,
  `walkers`, `hidden_walkers`, `sealed_hexes` and `unresolved_pieces`;
  `map-report.md`'s `## Landmarks` lists them. A landmark that cannot be
  drawn upright falls back to relief (`LandmarkStats::fallbacks`).
- **Default land texture.** Land with no base layer, or a layer naming no
  texture, draws with the game's default land texture (`mir`,
  `map-terrain`); `GroundStats` counts `defaulted_texture_pixels`,
  `defaulted_texture_layers`, `unnamed_texture_layers` and
  `borrowed_base_layers`, summarised in `map-report.md`'s `## Ground`. It
  changed 46 of the real Goodsprings map's 10,000 squares (15 squares
  re-pointed, 6 tile images redrawn), and nothing else in its layer
  (`out/baseline-goodsprings-3.sha`).
- **Reach.** `map_builder` reports the entrance (`BuildReport::entrance`:
  hex, how a figure there is drawn, whether it is in the largest
  component, steps from the window centre), the written map's components
  (`components`, with `unreachable_exits()` and `stranded_returns()`),
  passages opened to islands holding an exit, a return or a critter
  (`passages`, `opened_hexes`), islands left with the reason
  (`islands_left`), and each exit's `grid_steps`. `map-report.md` has
  `## Entrance`, `## Components`, `## Passages` and `## Islands left`, and
  each exit line gives its grid steps and hexes.
- **Budget ladder** (`SlicerConfig::ladder`, on by default; steps taken in
  `BudgetReport::ladder`): when a list would overflow, (1) perimeter runs
  merge up to 8 hexes, (2) strips under 192 pixels join a neighbour, (3)
  the largest sliced models become landmarks, (4) the smallest
  contributors are baked into the ground. Each step re-renders the window;
  a run that fits at once is untouched. `map_slicer::estimate` is the fast
  pre-check (`mojave-convert estimate`) and never climbs the ladder.
- **Pattern rules.** Model path patterns match path segments and word
  starts, not substrings: `dir\` a whole directory, `\name` a segment
  start, `*name` anywhere, a plain `name` at a word start (also after the
  name prefixes `nv` and `scol`), `!text` an exclusion. So `rock` matches
  `nv_rocks\` but not `shamrock.nif`, and `!rocket` keeps rockets upright.
- **Trigger volumes.** A reference whose base is an invisible trigger or
  activator volume (`mir::Reference::trigger_volume`) is skipped,
  `SkipReason::TriggerVolume`; `map-report.md` lists them.
- **Report and features.** `map-report.md` gains `## Art lists` (mode,
  budget given, per list replaced, base, kept, added, free before and
  after), `## Budget ladder`, `## Landmarks` and `## Trigger volumes
  skipped`. Beside it, `map-features.json` lists the map's largest
  landmarks and wall-strip objects: the four largest landmarks first, then
  all by placed pixels (`mojave_convert::map::rank_features`, which
  `shots` also applies to a file it reads), with the hex under the centre of their drawn extent (or, when
  that centre is off the grid, as for a tower cut by the map's edge, the
  hex of the piece nearest it); `mojave-convert shots --auto` aims at
  them, and takes a model a second time only when every other model has
  had its turn. Neither file is in the layer. The map stage's cache key
  is `map-10` (`map-9` before the catalogue defined the lock keys and the
  items the scripts name with the sim on, when the key also takes
  `sim::TRANSPILER_REVISION`; `map-8` before the use and talk flags reached
  Target A, 12.4 "Interaction"; `map-7` before interior slices).

### 9.5 Interiors (2026-11-22)

An interior slice (`SliceSpec::interior`, the cell's editor id) builds one
interior cell as a standalone demo map: one layer, one map, one storey,
no exits. `mojave-convert` refuses it without `--standalone`
(`Inputs::check_mode`, before extract). The chain, in `map.rs`
(`interior_scene`):

- **Cells and references.** The one interior document
  (`Mir::interior`), every reference whose origin lies in the window (and
  statics whose footprint reaches in). `x`, `y` and `worldspace` only say
  what to extract; an unextracted room is an error naming the interiors
  that were extracted.
- **Floor.** `floor_z` from the slice, else `mir::storeys(&doc)[0]` (the
  largest storey), else `map_builder::dominant_floor_z`. The ground is
  `GroundSampler::flat(floor_z)`.
- **Window.** Centred on `map_center` (room coordinates), else
  `map_builder::navmesh_centre` of the floor band, else the centre of the
  references' origins.
- **Slicer.** `SlicerConfig::interior = SliceSpec::interior_slice(floor_z)`
  (`InteriorSlice::at` with `cut_height`, `floor_band`, `hang_clearance`
  overridden); `open_hexes` is every hex `walk::standable_hexes` gives
  with the interior build options (`OpenPolicy::Everywhere`);
  `landmark_walkers` as outdoors.
- **Terrain.** `build_ground_from(&MemoryLand::default(), ...)` with
  `blank_without_land`: the room's coordinates must never read the
  worldspace's land. Every square `Ground::is_blank` reports becomes
  `map_builder::BLANK_SQUARE` in `GroundTiles::squares`.
- **Builder.** `BuildOptions::interior = SliceSpec::interior_build(floor_z)`
  (`walk_band` `[low, high]` as `below = -low`, `above = high`;
  `clamp_levels`), `entrance_near` = the slice's `entrance`, else the
  position of the room's teleport door with the lowest form key; the
  builder's interiors map (for exits) is not filled.
- **People.** `critter_inputs`: with `place_disabled` the reference's
  `initially_disabled` flag and its enable parent are ignored (deleted
  references never place); several references to one actor each get a
  placement; an actor with fewer than 1 hit point is left out as dead in
  the data (an exterior still lifts it to 1); creatures are left out and
  reported; a name several placements share gets an article in the
  description ("You see a Powder Ganger."). Everyone left out comes back
  as `PersonSkip` (name, reference, reason).
- **Report and features.** `map-report.md` opens with `## Interior`:
  cell, floor z and its source, walk band, window centre, entrance target,
  every storey, cut settings and `BudgetReport::interior` tallies,
  `BuildReport::interior_summary()`, people placed (name, reference, hex)
  and left out (with the builder's skips). `map-features.json` gains
  `interior` (the editor id) and `people` (name, reference, hex, ranked
  by `rank_people`: names of their own first); both are absent on an
  exterior map, whose file is unchanged.
- **Shots.** On a map whose features name a room, `--auto` aims at the
  entrance, then the people (`people_features`, kind `person`, the name as
  the model), then the walls; a person's viewpoint needs only
  `PERSON_SPREAD` (1) step from the others, the rest `INTERIOR_SPREAD`
  (5) unless `--spread` is given, and the wide view is captured at
  `INTERIOR_WIDE_ZOOM` (0.75, a frame about 1138 x 507) unless
  `--wide-zoom` is given. The engine draws the wide view at its own pixel
  scale whatever the zoom: 0.5 gives 1707 x 760 pixels, 1.0 854 x 380.
- **Cache.** The slice's TOML (every new key) is in the key; an exterior
  slice serialises none of them.

### 9.6 Items, loot and sides (2026-11-23)

With loot on (`Inputs::loot_on`: `--loot on|off`, else the slice's
`loot = true`, else off) the map stage builds a `map_builder::Catalogue`
(`mojave_convert::catalogue::build`) after slicing and hands it to the
builder in `BuildOptions::catalogue`. Off, nothing below runs and the
layer is what it was. The rules are in the module notes of
`crates/mojave-convert/src/catalogue.rs`; in short:

- **Rebalance tables** (`mojave_convert::rebalance::LoadedRebalance`):
  `emit::rebalance::Rebalance::for_game(game)` and the converter's
  `ConvertTables` (`[convert.weapons]`, `[convert.hostility]`,
  `[convert.loot]`), overlaid by `--rebalance <file>`, else
  `rebalance/<game>.toml` in the slice file's directory or above (the
  working directory for a built-in slice), else built in. The repository's
  `rebalance/fo3.toml` and `fnv.toml` are full copies of the defaults
  (`MOJAVE_BLESS=1 cargo test -p mojave-convert --lib rebalance` rewrites
  them). `LoadedRebalance::digest` (the effective tables, not the file) is
  in the map stage's key when loot is on, with `loot=on`.
- **Items** (`Catalogue::items`, keyed by the base's form key): every base
  of a reference the slicer placed as an item only (`Role::Item`), of the
  contents of every reference placed as a container only, and of the
  inventory of every person the builder is given (the NPC that supplies
  inventory through its templates, flag 0x100), plus every weapon's
  ammunition. Records: `weapons` (with the `DNAM` automatic flag from the
  raw store), `armors` (armour rating in hundredths: DR = rating / 100),
  `ammo` (calibre key from the name), `ingestibles` (effects from `EFID`
  and `EFIT`, by the magic effect's editor id and actor value; addiction
  from `ENIT`), `misc_items` and the base object for keys, books, notes and
  the rest (all miscellaneous). Leveled item lists (raw `LVLO`) are drawn
  per container, seeded by the container reference's key; a person's by
  the actor documents' rule. With the sim on (`sim = true`) the catalogue
  also defines the key every lock of the window names and every item the
  slice's code names (`transpile::items::named_items` over the simulation
  module of every reference of the window, placed or not: a superset of
  the sim stage's slice, so whatever its build names is here; built with
  the default `[sim]` options so the map stage's key does not depend on
  them: what scripts, dialogue results and conditions, quest stages,
  package conditions and terminal items give, take, count or test), so
  every lowered item call and every keyed lock finds a PID;
  `ItemEntry::found` gains `lock` (a lock's key) and `code` (the code names
  it). A leveled list named by code stands for the items of its
  representative level-1 resolution (11.3, "Leveled item lists"), which the
  catalogue defines. The map stage key then also takes
  `sim::TRANSPILER_REVISION` (`fix3`), and `STAGE_VERSION` is `map-11`.
- **Hidden ground art** (2026-12-02): `GroundArt::FirstPlacement` takes the
  first visible item placement naming the item, else the first hidden one
  (an item behind an enable parent, written hidden), so an item placed only
  hidden (the frag grenades in Megaton's player house) still has ground
  art; before, the build failed.
- **Art**: `GroundArt::FirstPlacement` for an item some placed reference
  draws; otherwise `GroundArt::Sprite` of the model rendered as the sprite
  stage renders a prop (the extraction's mesh, else read from the install
  through `mir::DataSource`), cached in `<out>/sprites/` under the sprite
  stage's key scheme (`sprites::key_prefix`); the inventory icon
  (`ItemIcon::Indexed`) is the same model rendered three times larger
  (`tile_metres / 3`, `pixels_per_metre_vertical * 3`), cached the same
  way. A model that does not render gets a small placeholder box and no
  icon (reported).
- **Placed** (`Catalogue::placed`): `Item` (count from `XCNT`; ammunition
  in packs, the front pack partly full), `Container` (base name, capacity
  at least 100 and above the contents' size, `LockState { locked: lock
  present, jammed: false }`, at most `max_contents` stacks), `Door` (base
  name, lock, the lock's key when the catalogue holds that key), `Named`
  for activators, terminals, furniture, moving statics and sliced doors or
  containers with a real name.
- **People** (`Catalogue::critters`, by reference): `fighter_spec` of a
  `SourceActor` (level and health from the actor document; attributes and
  skills from the stats supplier's `DATA` and `DNAM`) with the worn armour
  (the first body armour, slot 0x4, of the inventory); right hand =
  `ActorDoc::weapons[0]` when carried (the weapon the critter stage drew);
  carried = the rest (at most `max_carried`). Side by
  `rebalance::Hostility`: AI data (`AIDT` aggression, after templates by
  flag 0x10) and factions (`SNAM`, flag 0x04) against the player's
  faction's relations (`XNAM`, both ways); patterns only when the record
  has no AI data. Hostile people get `hostile_team` (66) and the packet
  named `hostile_packet` in the base `data/ai.txt` ("Merc Raider", 136 in
  a stock install); friendly people the builder's defaults (team 99, the
  packet of `critters::choose_ai_packet`). A critter whose actor gets a
  program from the `sim` stage has its team replaced at run time by its
  faction team (section 11.4; changed 2026-11-26): the map record's 66 or
  99 holds only until that program's `start`.
- **Footprints**: the slice key `footprints = true` sets
  `SlicerConfig::furniture = Some(FurnitureRule::default())` and passes
  `Sliced::footprints` to `BuildOptions::footprints`; off by default.
- **Report**: `map-report.md` has `## Loot` (`LootReport::loot_summary`,
  `CatalogueReport::lines`, the hostile and friendly split, a table of
  people and one of items) and `## Furniture`
  (`FurnitureReport::summary`); `## Characters` lists each sprite set's
  row, files and bytes and the highest `critters.lst` row used.
  `gallery/items-NN.png` shows each item's ground sprite beside its icon.

### 9.7 Layers, links, storeys and levels (2026-11-23)

The map stage builds several maps in one layer through
`map_builder::build_layer` when the run has a layer
(`Inputs::layer_spec`: a `*.layer.toml` given to `--slice`,
`--with-interiors` on an exterior slice, or a slice with `storeys = "auto"`
or `levels = "auto"`, a layer of one map). Otherwise `map::map` is the
one-map path of 9.4 to 9.6, byte for byte. The code is
`mojave_convert::layer`; the file format, keys and commands are in
`docs/running.md` ("Layers").

- **Layer file** (`layer::LayerSpec`): `name`, `start`, `with_interiors`,
  `[all_maps]` (slice keys laid over every map) and `[[maps]]` (`slice` =
  a slice file relative to the layer file or a built-in name, or
  `interior` = an editor id taking the first exterior's keys; any other key
  overrides the slice's). Maps share one game, plugin list and worldspace;
  stems are distinct. `LayerSpec::union_slice` is what extract, sprites
  and critters see (the union of the cell ranges, the deepest interior
  depth, loot on when any map has it, the first map's critter keys).
  `layer::actor_ids` is the critter stage's `only` above minimal.
- **Plan.** One `MapRun` per map, one `Run` per elevation (one slicer
  run, one terrain run). Exterior: `map::scene`, then with levels
  `split_levels` over the window's cells (`LevelOptions::default`),
  `ElevationInput::level = exterior_level(k)`, the open hexes and landmark
  walkers from `walk::standable_hexes` / `verdicts` with
  `BuildOptions::level`. Level 0 slices every reference with the
  worldspace sampler; level `k > 0` slices the references whose
  `reference_level` is `k` (doors by `level_of_point`) with an empty
  sampler (each reference anchored on its own origin), and bakes its decks
  flat (`SlicerConfig::flat_references`: per triangle of the level, the
  reference with the smallest placed footprint, at least 8,000 units²,
  holding its centroid in plan and within 40 units in height; two or more
  triangles). Its ground is `build_ground_from(MemoryLand::default())`
  with `blank_without_land`. Interior: `map::interior_scene`, then with
  storeys `split_storeys` and floors grouped into storeys (a floor whose
  height lies in a larger floor's band joins it; the three largest kept,
  or `storey_floors`), per storey `SliceSpec::interior_build(z)` and
  `interior_slice(z)` with the cut capped 10 units under the next storey,
  `GroundSampler::flat(z)`, the storey's own open hexes. Stairs: per
  connector, its landings on two kept storeys, as `StairLink`s of the map
  with itself (labels `<stem> stairs a-b`); levels give
  `LevelSplit::stair_links`. A teleport door's placement stays on the
  elevation its height (or level) gives and is dropped on the others.
- **Entrance.** `BuildOptions::entrance_near` from an exterior's
  `entrance` key; with levels and no key, the window's first door leading
  to another worldspace; `MapInput::entrance_elevation` its level. An
  interior's entrance storey is the one nearest its first door's height.
- **Teleports.** A teleport whose cell no map of the layer is built from
  (a door filed in the worldspace's persistent cell) is pointed at the
  cell its partner door was extracted into before building
  (`normalise_teleports`); the report counts them.
- **Budget.** `map_slicer::estimate` per run; shares of
  `Budgets::slicer` in proportion (largest remainder, `layer::shares`);
  slicing order interiors, upper levels, ground levels, each run passing
  on what it leaves; tiles in proportion to each run's floor (an exterior
  ground level 10,000) smallest first with carry-over. The builder checks
  the layer's lists once.
- **Catalogue.** One `LayerOptions::catalogue` from one
  `catalogue::build` over every map's references, every run's art and
  placements (art indices offset) and every map's people. Critter sprite
  sets are shared (`map::critter_inputs_into`).
- **Checks.** The written layer is read back, `verify_layer` and
  `verify_links` (every grid onto a walkable hex of an existing elevation;
  one-way links listed) run on it; the report's `## Layer` gives both.
- **Furniture, wire, door stubs, coverage, sight.** `footprints = true`
  as 9.6 (per map, the footprints of all its elevations); `wire = true`
  sets `SlicerConfig::wire` (`map::wire_rule`: the slicer's defaults plus
  the cart and wire-basket patterns) and takes `*shoppingcart` off the
  readable preset's clutter patterns; door stubs, the cutaway wall rules
  and the roof cut are the readable preset's. `navmesh_coverage` sets
  `BuildOptions::navmesh_coverage` (`share:0.5` with footprints indoors),
  `sight` / `entrance_sight` `readability_sight` / `entrance_sight`
  (`visible` = `SightRule::VISIBLE`). All of them apply on the one-map path
  too, only when present. `[tone.floor]` with the pass on also tones the
  terrain (`TerrainOptions::tone`).
- **Report and features.** `map-report.md`: `## Layer` (maps, links both
  ways and one way, stubs, `verify_links`, the budget per map and
  elevation), the art lists, loot and characters once, then per map its
  storeys or levels and per elevation reach (components, entrance,
  islands left, passages, arrivals, readability), the slicer, ground and
  open-hex sections. `features/<stem>.json` per map (the entrance
  elevation's features and people); `map-features.json` is the start
  map's. Cache: `cache/map.key` is the layer's key (the layer file, the
  stems, and `map::cache_key` of every map's inputs); `cache/maps/<stem>.key`
  each map's.
- **Placement index.** On both paths (`layer`, and `map::map` for one map)
  the stage writes `map-placements.json` beside `map-report.md`: every placed
  critter, door, container, item and terminal with its map, elevation, hex,
  object id and PID as written, plus the references of the maps' cells that
  were left off, each with the stage's reason, and the stub maps listed with
  no references. Schema in section 11.2. The stage reuses its output only
  when this file is present (`placements::is_current`: it reads, is of this
  schema version and has origin `stage`). Each entry is joined to its object
  by the builder's exact reference-to-object map (below), not by position,
  and read back against the written maps; the file's notes count any
  disagreement.
- **Pass 2 options (2026-11-24; spec 7.6, 8.3).** Three keys, all off or
  as before by default, change what the map stage writes so that the `sim`
  stage has something to attach scripts to:
  - `enable_groups = true` (slice key, `config::SliceSpec::enable_groups`, default off;
    on a layer it applies per map, and `Inputs::enable_groups_on()` is what
    the stages ask). For every non-actor member of an enable group in the
    scene's cells (a reference with an enable parent, or one that is a
    parent; chains are flattened to their root by
    `placements::group_members`, cycles cut), `map::apply_enable_groups`
    hands the slicer the reference as the group's initial state says: a
    member that starts enabled is handed on enabled (a child follows its
    parent, its own flag is not read); one that starts disabled is handed on
    enabled too and written hidden (`BuildOptions::hidden`), but only when the
    slicer would draw it as an object (a sprite, strips or a landmark). A
    member the slicer would bake into the ground, or skip (a marker, a
    light), stays off the map and is listed (`GroupsReport::left`, reason
    "starts disabled; ..."; the index lists it as `unplaced`, reason
    `skipped`). Actors are the critter pass's: a group member that is an
    actor follows its group there (`map::` people placement): placed hidden
    when the group starts it disabled, placed as usual when the group starts
    it enabled whatever its own flag says. What the pass changed is kept in
    `GroupsReport::originals` (the source's own flag and enable parent,
    `placements::Original`), so the index keeps describing the source. The
    report has `## Enable groups`.
  - `presence_copies = true` (layer file key, `LayerSpec::presence_copies`,
    spec 7.6). A named actor whose AI packages lead to another map of the
    layer gets one hidden copy on that map (`layer::add_presence_copies`):
    from the first package of its list whose location is understood, a
    reference (type 0), a cell (type 1, near the centre of the map built from
    that cell) or the actor's own linked reference (type 6); "near the editor
    location" (3) leads nowhere. The copy shares the original's sprite set,
    name and figures, is `CritterPlacement::hidden` with
    `CritterPlacement::presence_of`, and is placed on the nearest walkable hex
    to the location, clear of every link's keep-clear hexes. None where the
    map already places a reference to the actor. The index lists the copy as
    a placed entry whose `reference` is `<original>@<map stem>` and
    `presence_of` is the original's. The key is part of the layer's cache key.
    *(2026-12-04)* A copy at a reference's location is placed on that
    reference's storey (`CritterPlacement::z`, the reference's height: the
    builder chooses the elevation by it when the copy's own key is none of
    the map's cells' references; `None`, as before, the entrance
    elevation). A named actor whose own persistent reference stands in a
    cell of the MIR that no map of the layer builds (an interior the layer
    leaves out) and that no map places gets a copy the same way on each map
    one of its packages leads to, its figure placed as the map's own people
    are (`map::critter_inputs_into`, into the layer's shared sprite sets);
    the report counts them ("of them for N named actors whose own cell no
    map builds"). Measured 2026-12-04: 0 such copies on the Rivet City hub (1
    such cell, no actor in it) and on the Megaton hub (3 such cells; their
    one actor's packages lead to no built map).
  - `hostile_packet = <n>` (slice key): the AI packet number hostile people
    take when `loot` is on, instead of the rebalance table's (the packet
    named by `convert.hostility.hostile_packet`, "Merc Raider" by default,
    then `hostile_packet_number`, 136). It must be a packet of the base
    `ai.txt`: another number is a `ConvertError::Slice` that stops the stage.
    The index marks each critter the catalogue made hostile with `hostile`.
- **Hidden objects.** `BuildOptions::hidden` names placements, by reference,
  that are written with the hidden flag `0x01`. The planner ignores a hidden
  placement entirely: it keeps its prototype's blocking and light flags (the
  engine's movement rule skips hidden objects), but it blocks no hex, opens
  no door grid, covers no figure and counts for no readability, footprint or
  reach figure. It is written after every other object of its elevation and
  is still moved off link hexes. A hidden critter
  (`CritterPlacement::hidden`) is placed after the visible critters on the
  nearest walkable hex within three times `critters::CRITTER_RADIUS` steps,
  clear of exit grids, doors, the entrance, arrivals, passages, keep-clear
  hexes and every visible critter; it takes its catalogue entry like a
  visible one (kit, side, inventory; Wave N+8), and is listed in
  `BuildReport::hidden_critters` instead of
  `BuildReport::critters`, so it is no perch, no critter lost to closing and
  no person of the map. `BuildReport::hidden_objects` lists the other hidden
  objects as (reference, elevation, hex), in write order.
- **The reference-to-object map** (`map_builder::BuiltMap::objects`, and
  `Built::objects` on the one-map path). Exactly the objects the map's
  placements and critters became, in write order: `ObjectRef { reference,
  elevation, id, hex, pid, hidden }`, where `reference` is the source
  reference (a placement's, a critter's, a presence copy's own key), `id` the
  object's id in the map file, and `hidden` whether it carries the flag. Exit
  grids, blockers and inventory records are not listed. A reference that became
  several objects (a landmark's pieces, ammunition packs) has an entry for
  each. The placement index is made from this list and read back against the
  written maps, never from positions; a mismatch is counted in the notes.
- **Reach** (`map_builder::reach`). Every walkable component of an
  elevation other than the main one is diagnosed against the elevation's own
  ground rule with nothing blocked (`reach::IslandDiagnosis`, in
  `ElevationReport::islands`): whether the ground joins it to the main
  component (and on the shortest way, each hex that is not walkable and
  what keeps it so), whether the tolerance coverage rule would, what it
  holds, and whether it is reached from the layer's start through the
  links (`reach::layer_reach`). `ElevationReport::reached` is (hexes
  reached, planned walkable hexes); `ElevationReport::closed` lists the
  components closed as unreached. `LayerOptions::close_unreached` (layer
  file `close_unreached`, default on since 2026-11-24; on a one-map build
  `BuildOptions::close_unreached` / the slice key, default on) closes every
  walkable component no walk from the first map's entrance reaches (the
  start map comes first), stepping on an exit grid continuing from its
  arrival hex, except a component a critter would stand on: before closing,
  the critters are placed by the ordinary rule on the grid as it is and any
  unreached component that receives one is kept walkable and listed as an
  occupied perch (`ElevationReport::perches`: size, lowest hex, names; the
  report line "occupied perch: N hexes at hex H, holds X (not reached from
  the start)"). A critter placed before closing is placed after it:
  `ElevationReport::lost_to_closing` is empty, and the report says so.
  Empty unreached components close; the report counts them. Both are computed from the planned grids before anything is
  written.
- **Exterior ground options.** `BuildOptions::navmesh_only` (slice key
  `navmesh_only`, exterior only, default off): a hex in a cell without a
  navmesh is not walkable when some other cell of the window has one
  (`Verdict::NoGround`), instead of the slope rule; Megaton's ground
  outside its wall. `BuildOptions::coverage_bridges` (slice key
  `coverage_bridges`, default on since 2026-11-24): under a `navmesh_coverage` stricter than
  the tolerance rule, the islands it cuts out of one floor are joined to the
  larger part through the hexes the tolerance rule covers, at most
  `walk::BRIDGE_MAX_LENGTH` (8) hexes per join (`walk::bridge_coverage`).
  `TerrainOptions::vertex_color_floor` (slice key `vertex_color_floor`, 0 to
  1, default 0): the darkest a land vertex colour may make the ground.
- **Storeys walk their own triangles.** The converter gives each storey's
  `InteriorBuild::triangles` the member triangles of the floors grouped into
  it (`Floor::members`), so walkability takes exactly those at any height
  instead of every triangle inside the band; a floor that dips at a stair
  head stays one floor. `None` keeps the band, as every earlier build.
- **Link clearance** (`map_builder::clearance`). After the walkable grids
  are final (passages opened, unreached components closed) and before
  critters and loot are placed, nothing is left on or by a link's exit
  grids: the keep-clear set of an elevation is every exit grid hex of its
  door and stair links and every arrival hex another link leads to here
  (`DOOR_KEEP_CLEAR_RADIUS` 0), plus every hex within
  `STAIRS_KEEP_CLEAR_RADIUS` (1) of a stair's grid hexes. A ground item, and
  a container that does not block its hex, in the set moves to the nearest
  free walkable hex outside it (same walkable component when it has room,
  ties to the lowest hex; `ElevationPlan::moved_off_links`, reported as
  `ElevationReport::moved_off_links` and the note "moved off link hexes:
  N"); critters are placed clear of the whole set. A container that blocks
  its hex stays. Stub exits are not links, so a layer without links is
  byte-identical. `verify_clearance` (run by `build_layer` after
  `verify_links`) checks the written maps: no category 0 or 1 object (item,
  container, critter) on a grid or arrival hex, and none but a blocking
  container within the stairs radius. *(2026-12-04)* When no walkable hex
  outside the set is free (a small room whose every walkable hex already
  holds something; a house of 9 walkable hexes with six items at its door
  failed before), an item moves to the nearest walkable hex outside the
  set that holds nothing but items: items share a hex
  (`clearance::destination`; only what failed to move before moves
  differently). A failed check names every object that breaks the rule,
  one `map <stem>: ...` part each, with its reference and the link it
  stands on (`(an exit grid of <door>)`, `(the arrival of <door> from
  <stem>)`, `(beside a stair's exit grid)`).
- **Wave N+3B rules (2026-12-04).** Each found on the whole-world builds;
  each changes only what failed or was lost before.
  - *Exclusive door grids.* In a layer of several maps (`plan_map`'s
    `single` false) no hex is two doors' grid: a door takes only the
    neighbours no door before it (placement order) took, and its doorstep
    further out avoids them too (`exits::door_grids`, `exclusive`). The
    writer places one exit grid per hex, so a door whose grid hexes another
    door held was written with fewer grids, or none: its link vanished from
    the written map while the plan kept it, and the link check failed
    ("links nobody planned"). A one-map build (the baselines) is unchanged.
  - *Entrance inside the view border.* `plan::entrance` keeps its tiers,
    but when the sought component holds no hex inside the engine's view
    border it takes a hex inside it from the other components (the largest
    first, then nearest the target) before one outside; and `reconnect`,
    when the entrance elevation's entrance is outside the border or the
    elevation has no walkable hex off its grids (a stair landing whose few
    hexes the door's grids take), moves the entrance to the first other
    elevation (the most walkable first) whose entrance lies inside it (a
    note says so). An entrance that loaded before is kept. A map with no
    walkable hex on any elevation still fails, every such map named in one
    error (`map <stem>: no walkable hex is left for the entrance (walkable
    hexes by elevation: a / b / c)`).
  - *Arrivals inside the view border* (`LayerOptions::arrivals_in_view`,
    default `false`; a whole-world layer sets it). The arrival rule ranks a
    hex inside the border before one outside; when the disc of
    `RETURN_RADIUS` around the partner door (or the landing) holds none
    inside, the arrival is the walkable hex inside the border nearest it,
    in the partner's component first, then the largest, within 64 steps
    (`links::VIEW_ARRIVAL_REACH`); else the disc's best, as before. (The
    engine never centres the view outside the border: an arrival there puts
    the player off screen.)
  - *Dead-end stairs* (`LayerOptions::prune_dead_end_stairs`): a door
    whose grid (its doorstep further out) stands in the landing's
    component is a way out too; such a landing is no dead end (the stair of
    New Vegas's weather station at The Fort was dropped so).
  - *The link check.* When the one-way links written differ from those
    planned, the error lists every difference, each naming the map whose
    exit grids differ from its plan (the destination of the pair): `one-way
    links differ from the plan: map <B>: <A>.map elevation e -> <B>.map
    elevation f is one way as written, planned with a way back; ...`.
- **Slicer addition.** `SlicerConfig::flat_references` (form keys always
  flattened onto the ground, items, doors and containers excepted; empty
  by default, nothing changes).
- **Walk tools.** `route::WalkMap::load_elevation`, `Exit::to_elevation`;
  `probe walk --elevation`; `replay::Hop::lands` (a hop ending on an exit
  grid; the camera plan re-centres after it); `sequence::walk_hops_in`.

## 10. Characters (M4)

Written 2026-11-20, before any M4 code. Engine rules below were read in
`vault-engine` at `df2bf4c` and its approved specs; source facts in the
real Goodsprings extraction.

### 10.1 What the engine requires of a critter

- **Art name.** A critter FID is category 1; bits 0 to 11 are the row in
  `art/critters/critters.lst`, bits 12 to 15 a weapon code, bits 16 to 23
  an animation code. The file is `<stem><two letters>.frm`, the stem up to
  12 ASCII bytes (6 by convention). Rows above 4,095 cannot be addressed.
- **A list line** is `stem,alias`. The alias is a row whose art is
  borrowed for a few special deaths; without one it is row 0. A new
  critter names its own row.
- **Always `.frm`, six directions in one file**, in the order NE, E, SE,
  SW, W, NW. Per-direction `.fr0` to `.fr5` files are tried only for
  fall and death animations.
- **Animations by need** (unarmed):

  | Code | Suffix | What | Without it |
  |---|---|---|---|
  | 0 | `aa` | stand, also the idle fidget | the critter is invisible |
  | 1 | `ab` | walk | invisible while walking |
  | 14 | `ao` | hit | an attack on it is thrown away |
  | 20, 21 | `ba`, `bb` | fall back, fall front | knockdown and death fail |
  | 36, 37 | `ch`, `cj` | get up | stays down |
  | 48, 49 | `ra`, `rb` | corpse | no body after an instant kill |
  | 16, 17 | `aq`, `ar` | punch, kick | it cannot fight back |
  | 13 | `an` | dodge | a missed shot from a weapon without a projectile registers the dodge without testing the art, and the whole attack fails: **required** (corrected 2026-11-23; `emit::combat_requirements` has it required, unarmed and per weapon code) |
  | 15, 19 | `ap`, `at` | hit from behind, run | engine falls back |

- **Frames.** Every direction has the same frame count. Stored fps 0
  means 10. The frame's bottom centre sits at the hex centre plus the
  direction shift plus the accumulated per-frame offsets.
- **Stand** frames carry zero offsets.
- **Walk** frames carry offsets toward that facing's neighbour hex. The
  critter moves to the next hex when the accumulated offset reaches the
  hex step on either axis; the steps are NE (16, -12), E (32, 0),
  SE (16, 12), SW (-16, 12), W (-32, 0), NW (-16, -12). A direction whose
  offsets never reach its step never finishes a walk.
- **Prototype.** `proto/critters/critters.lst` line N is PID
  `0x01000000 + N`; the file is 416 bytes and its first word is that PID.
  `vault_formats::Prototype::write` writes it. The engine reads the
  message base (name and description in `pro_crit.msg`), stats, skills,
  critter flags, body type (0 or 2 opens doors), experience, kill type.
- **Map record.** 128 bytes before inventory. A placed critter needs a
  unique id, a hex, orientation 0 to 5, frame 0, the stand FID, its PID,
  script id -1, an AI packet number, a team, last attacker -1, status 0,
  and **current HP above 0**: at 0 the engine treats it as dead.
- **Behaviour.** A critter without a script stands and fidgets. Nothing
  makes it wander; it walks only in combat or when a script moves it. It
  joins a fight only when it or its team is attacked. Team 0 is the
  player's. No packet field makes a critter hostile.
- **Layers.** List and message files are replaced whole, as for art: the
  layer ships full copies of both `critters.lst` files and `pro_crit.msg`
  with rows appended. `data/ai.txt` is shipped only if a new packet is
  needed, and then whole.

### 10.2 What the source provides

In the map window: 10 placed townsfolk (two start disabled) and 12
creatures (bighorners, ravens, two disabled mantis nymphs). The named
residents stand in interiors, which are stub maps today. The slice has 23
distinct NPC bases.

- **Present:** every placed actor with base, transform and flags; per
  NPC its race, sex, hair, eyes, template link and inventory; every raw
  subrecord (extraction runs with the raw store on); archive access to
  the one human skeleton, the body, head and hair meshes and every `.kf`.
- **Missing:** nothing reads race body parts, head-part lists, templates
  or leveled lists; `nif` skips skin and animation blocks and discards
  the bone tree; no stage renders more than one still frame.
- The human idle is `meshes\characters\_male\locomotion\mtidle.kf`
  (spline-compressed); the walk is `locomotion\male\mtforward.kf` or
  `locomotion\female\mtforward.kf` (plain keys).

### 10.3 Interfaces

`nif`
```
pub struct Skeleton { pub bones: Vec<Bone> }            // a parent precedes its children
pub struct Bone { pub name: String, pub parent: Option<u32>, pub local: BoneTransform }
pub struct BoneTransform { pub rotation: [[f32; 3]; 3], pub translation: [f32; 3], pub scale: f32 }
pub fn extract_skeleton(file: &NifFile) -> Result<Skeleton, NifError>;

pub struct Skin { pub bones: Vec<SkinBone>, pub weights: Vec<[(u16, f32); 4]> }   // one entry per vertex
pub struct SkinBone { pub name: String, pub bind_inverse: [[f32; 4]; 3] }
// Primitive gains `skin: Option<Skin>`; `skinned` stays true exactly when it is Some.

pub struct Animation { pub name: String, pub duration: f32, pub looping: bool,
                       pub tracks: Vec<Track>, pub text_keys: Vec<(f32, String)> }
pub struct Track { pub bone: String, pub rotations: Vec<(f32, [f32; 4])>,     // time, quaternion wxyz
                   pub translations: Vec<(f32, [f32; 3])>, pub scales: Vec<(f32, f32)> }
pub fn parse_animation(bytes: &[u8]) -> Result<Animation, NifError>;   // plain and B-spline tracks

pub fn pose(skeleton: &Skeleton, animation: &Animation, time: f32) -> Pose;   // world matrix per bone
pub fn skin(mesh: &StaticMesh, skeleton: &Skeleton, pose: &Pose) -> StaticMesh; // posed, no skin left
```
A bone an animation does not name keeps its skeleton transform. Bones
are matched by name. The accumulation root's horizontal translation is
returned apart from the pose (`Pose::travel`), so a walk can be rendered
in place.

As built (`nif`):
- `Animation` also carries `accum_root` (the bone whose horizontal motion
  is travel; `Bip01` in every human animation), and `Pose` is
  `{ world, travel }` with `travel` a field.
- A skinned primitive's vertices are in mesh space at bind; a bone's
  `bind_inverse` maps mesh space to that bone's space at bind. Posed
  position = sum of weight x `pose.world[bone]` x `bind_inverse` x vertex.
- The human skeleton stores `Bip01` at hip height while animations key it
  at the ground, so channels an animation does not key on the
  accumulation root are identity, not the skeleton's values.
- Spline tracks are sampled at 30 Hz into plain keys. Times start at the
  sequence's start; looping animations wrap, others clamp.
- Measured on the real files: 66 bones; the idle is 4.0 s; the male walk
  is a 1.2 s cycle that travels 102.3 units along +Y (85.3 units a
  second); a posed figure is about 127 units tall.
- Errors are `NifError::Animation`. Five `.kf` files of an older file
  version are refused; everything else under the human folder parses.

`mir`
- Skinned meshes stay `meshes/<hash>.glb`, now with standard glTF joint
  and weight attributes and a skin, round-tripped by `nif::glb`.
- `skeletons/<hash>.json` and `animations/<hash>.json` hold `Skeleton`
  and `Animation` as documents; the manifest lists them.
- `actors/<form>.json`, one per placed actor base after resolution:
  ```
  ActorDoc { form, editor_id, name, kind: npc | creature, female: bool,
             skeleton: hash, parts: [ { mesh: hash, path, role: body | outfit | head | hair,
                                        texture: path | null } ],   // a race's skin texture for the part
             animations: { stand: hash, walk: hash },
             tint: { hair: [u8; 3] | null }, appearance: String, health: i32, level: i32 }
  ```
  Templates are followed by their template flags, each group (traits,
  stats, model, base data, inventory) on its own; a leveled list resolves
  to its first entry at the lowest level, except an item list flagged
  "use all", which gives every entry, so the result never depends on a
  random draw. Files are `actors/<plugin>_<6 hex>.json`, listed in the
  manifest (`Mir::actors`, `Mir::actor`). The document also records the
  race, the template chains followed and its schema version (`mir::SCHEMA_VERSION`, 3 since 2026-11-24). `appearance` keys the sprite set: two actors with equal
  parts, texture overrides, tint and sex share one. Until the skeleton
  and animation stores exist the document names their source paths
  (`skeleton_path`, `stand_path`, `walk_path`); links that did not
  resolve are listed in its `notes`.
- A part list is: the race's body parts for the sex, minus the slots a
  worn armour covers; the worn armour's biped model for the sex; the
  race's default head; the hair model. No FaceGen morphs or textures.

`foundry-render`: unchanged. A frame is a `Scene` of posed meshes.

`emit`
```
pub struct CritterFrames { pub fps: u16, pub directions: [Vec<RenderedFrame>; 6] }
pub struct RenderedFrame { pub origin: [i32; 2], pub width: u32, pub height: u32,
                           pub pixels: Vec<u8>, pub travel: [f32; 2] }   // screen pixels walked in this frame
pub fn critter_frm(frames: &CritterFrames, action_frame: u16) -> Result<FrmSpec, EmitError>;
pub struct CritterList { .. }     // art/critters/critters.lst: from_base, append(stem) -> row, to_bytes
pub fn critter_prototype(common: ProtoCommon, spec: &CritterSpec) -> Result<Prototype, EmitError>;
```
`critter_frm` turns frame origins into one shift per direction and
frame-to-frame offsets, and spreads `travel` into whole pixels with the
remainder carried, so offsets sum exactly along the hex step.

As built (`emit::critter`, `emit::art`, `emit::proto`, `emit::map`):
- Frame `k`'s `travel` is the motion from frame `k - 1` to frame `k`;
  only its component along the facing's hex step counts. A cycle's total
  is rounded to whole units of the step (4 a hex on the diagonals, 32 a
  hex east and west), so cycles never drift. A stand has zero travel.
- Frames of one direction may differ in size; each is cropped and padded
  to the direction's common rectangle.
- `still_frm(&FrmSpec)` makes the placeholder: frame 0 of each direction.
- `CritterList` (stems of 1 to 8 ASCII letters, digits or `_`; a new
  line is `stem,row`), `critter_fid`, `CritterSpec::human`,
  `critter_prototype`, `CritterPlacement`, `critter_object`. Errors are
  `EmitError::Critter`.

`map-builder`: `BuildInput::critter_art` (`CritterArt { label, frms }`,
FRM bytes by two-letter suffix; `aa` and `ab` required) and
`BuildInput::critters` (`CritterPlacement { art, reference, name,
description, position, yaw, hit_points, female }`). Each critter goes to
the walkable hex nearest its source position, within 8 steps, that holds
no exit grid, door, entrance, return hex or other critter; one that
finds none is skipped and reported. `walk::Frame::orientation_of_yaw` and
`yaw_of_orientation` map between a reference's rotation and a hex
direction through the projection (a reference with no rotation faces
north, +Y; the walk animation travels along +Y, which confirms it).
`BuildOptions::critter_ai_packet` (`None`: chosen from the base `ai.txt`,
highest `min_hp`, then lowest `chance`, then lowest number) and
`critter_team` (99).

`mojave-convert`: a `critters` stage after `sprites`: actor documents to
sprite sets under `critters/<key>/` (cached by appearance, skeleton,
animations, calibration, palette, facing yaws), listed in
`critters/index.json`; the map stage places the humans in the window
that start enabled, by their own flag and their enable parent. Rendering
rules: gore-cap shapes are dropped; a rigid part (hair, a hat) follows
the head bone with the bone's rest rotation undone; hair is drawn with
the actor's hair colour multiplied in, and its under-a-hat copy dropped.
A figure is drawn 15 % wider than life about its upright axis and
lifted with a gamma of 0.78 before quantizing (owner playtest); the
walk's travel is not widened.
`critters --preview <editor id>` writes an enlarged picture for tuning.

### 10.4 Decisions for the first wave

- **Facing.** Direction `d` faces the ground direction whose screen step
  is hex step `d`, computed from the projection, never from a fixed angle.
- **Walk distance.** A walk frame's offset is the hex step scaled by the
  ground distance the animation travels in that frame over the ground
  length of that hex step. Feet may slide a little; steps always land.
- **Humans first.** Creatures use other skeletons and come after.
- **Exterior only.** The townsfolk in the window that start enabled, by
  their own flag and by their enable parent (the rule the slicer already
  applies to statics): at most eight of the ten, fewer if a parent keeps
  quest-only actors away. Interior residents wait for real interiors.
- **Stand and walk are real** (`aa` from the idle, `ab` from the walk).
  `ao`, `ba`, `bb`, `ch`, `cj`, `ra`, `rb`, `aq`, `ar` are placeholders
  made from the stand pose, so that a fight never breaks the engine;
  real ones come with the ragdoll work.
- **Stem** `mj` plus four base-36 digits of the sprite set's number.
- **Peaceful by construction:** no script, one shared team that is not
  the player's, an existing passive packet from the base `ai.txt`.

### 10.5 Open for the owner

1. Which base AI packet townsfolk use, and whether they share one team
   (attack one, all join) or stand apart.
2. Whether creatures (bighorners, ravens) belong in the first wave.
3. Whether townsfolk may be killed before real death art exists.

### 10.6 Critter stage options and `set.json` schema 2 (2026-11-23)

`critters::critters(inputs)` runs `critters_with(inputs,
&CritterOptions::for_run(inputs))`: the level, deaths, stride, figure look
and `--only` from the command line (`--animations`, `--deaths`,
`--stride`, `--figure-look`, `--only`), else the slice (`animations`,
`deaths`, `stride`, `figure_look`), else the first wave's: **minimal**, so
every existing slice keeps its critter art byte for byte
(`CritterOptions::default()`, the library's, stays at combat). The slice's
`[tone.figures]` is laid over the look's tone; a look other than the
default needs a level above minimal (refused by `Inputs::check_mode`
before extract). Above minimal, `CritterOptions::weapon_codes` comes from
`catalogue::weapon_codes`: each carried weapon's rebalance class gives
its code and modes, so the armed set drawn is the one the weapon
prototype's code asks for (a set without it carries the weapon:
`LootReport::skipped`). From Fallout 3 on the game is hashed into the
stage's key prefix (New Vegas keys unchanged). `CrittersSummary::lines`
are printed by `critters` and `all`.

`<key>/set.json` above minimal is schema 2 (`CritterSetMeta::schema`):
`appearance`, `label`, `stand_frames`, `walk_frames`, `walk_cycle_units`,
`animations` (every suffix written, weapon letters included: `read_set`
returns them all and the map stage ships them all), `missing_textures`,
`level`, `real` (suffix to `{ source, frames, fps, action_frame }`),
`placeholders` (stills), `weapons` (weapon letter to the model drawn in
hand) and `bytes`. A minimal set has no `schema` (it reads as 0) and the
first wave's fields only.

## 11. Simulation layer interfaces (Pass 2, settled 2026-11-24)

Task T0 of `docs/simulation-layer-spec.md` section 12. This section copies
the interfaces that spec settles; the design discussion stays there. **The
spec stays the design reference; where it differs from this section on an
interface, this section wins.** Nothing of the transpiler is built:
`crates/transpile` is a placeholder, and of the stage only the scaffold in
`crates/mojave-convert/src/sim.rs` exists (11.3). Spec section numbers are
written "spec 4.7" and so on; engine facts are the spec's E1 to E31.

### 11.1 The IR (`transpile::ir`, spec 3)

Plain data (`serde`, `BTreeMap`, sorted `Vec`), built from the MIR, checked,
then lowered. It never holds engine numbers; `emit` allocates those (11.4).
Order everywhere is `SimId` order. Texts are kept as decoded (Windows-1252)
and converted once in `emit` (spec 4.10); the converter's own labels
("[Continue]", the skill-check brackets) are `TextRole::Label` and are the
only text this repository writes.

Places (2026-12-01): `LowerFacts::map_cells` holds, per map stem, the
source cells the map's own references stand in (an interior one, a district
or hub pocket several, a stub none) and `LowerFacts::cells` what is known of
them and of the cells the code names (`CellFact`: editor id, worldspace, an
interior); `LowerFacts::add_cells` fills both from `(map stem, reference)`
pairs (every placed entry but presence copies and markers outside the map's
cells), each reference's cell being `SourceRef::standing_cell`: its
`grid_cell` (the exterior grid cell its position lies in, for a reference
filed in the worldspace's persistent cell) or its `cell`; `SimSource.cells`
holds the slice's cell rows. `GetInCell C` holds on a map when one of its
cells is `C` or has an editor id that begins with `C`'s (compared without
case); `GetInWorldspace W` when one of its cells is an exterior cell of `W`;
a cell or worldspace no map of the slice matches is a constant 0, counted as
folded ("not in the slice"), not as a fallback (`codegen::places`).

Identifiers and text:

```rust
pub struct FormKey(pub String);           // "fallout3.esm:01a2b3", the MIR's form identity (section 2)

#[derive(Ord, PartialOrd, Eq, PartialEq, Clone)]
pub struct SimId { pub kind: SimKind, pub form: FormKey, pub sub: u32 }
pub enum SimKind { Topic, Info, Quest, Stage, Objective, QuestVar, Global,
                   Script, ScriptVar, Package, Group, Terminal, MenuItem,
                   Note, Actor, Ref, Text }

pub struct TextId(pub u32);               // index into Module::texts
pub struct Text { pub owner: SimId, pub source: String, pub role: TextRole }
pub enum TextRole { Response, Prompt, TopicName, QuestName, Objective,
                    LogEntry, TerminalHeader, MenuItem, MenuResult,
                    NoteTitle, NoteBody, MessageBox, Label }
```

`sub` is a sub-index where one form makes several objects (a quest's stage
10, a terminal's menu item 2). Every lowered artifact (procedure name,
message id, global index) is derived from a `SimId`, so the report and the
debug overlay can name the source form of any number.

Expressions and conditions:

```rust
pub enum Expr {
    Int(i32), Float(f32), Str(TextId),
    Var(VarRef),
    Form(FormKey),                        // a base form: becomes a PID, a msg id, ...
    Ref(RefExpr),
    Call(Box<Call>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
}
pub enum RefExpr { Player, SelfRef, Action, Placed(FormKey), Var(VarRef), Linked(Box<RefExpr>) }
pub struct Call { pub func: Func, pub on: Option<RefExpr>, pub args: Vec<Expr> }
pub enum Func { Known(FuncId), Unsupported { name: String } }

pub enum VarRef {
    Local  { script: SimId, index: u32, ty: VarTy },   // object-script variable
    Quest  { quest: SimId, index: u32, ty: VarTy },    // quest-script variable
    Global(SimId),                                     // GLOB
    Hoisted { owner: FormKey, script: SimId, index: u32, ty: VarTy },
    Temp(u32),                                         // procedure-local
}
pub enum VarTy { Int, Float, Ref }

pub enum Cond {
    True, False,
    Not(Box<Cond>), All(Vec<Cond>), Any(Vec<Cond>),
    Cmp { lhs: Expr, op: CmpOp, rhs: Expr },
    Fallback { function: u16, name: String, value: f32, report: bool },
}
```

A `CTDA` list becomes one `Cond` by the editor's rule: a condition with the
OR flag is OR-ed with the next one, and the OR runs are AND-ed, so
`[A or, B, C or, D]` is `(A ∨ B) ∧ (C ∨ D)`. The comparison value is a
literal or a `GLOB`. `run_on` becomes the call's `on`: 0 subject, 1 target,
2 the condition's reference, 3 combat target, 4 linked reference. An
unsupported function is never silently true: it becomes `Cond::Fallback` with
a value chosen per function (spec 4.8, 4.9), and the comparison is evaluated
normally; every fallback writes one report line.

Dialogue:

```rust
pub struct Topic {
    pub id: SimId, pub editor_id: String, pub kind: TopicKind,
    pub name: Option<TextId>, pub priority: f32, pub top_level: bool,
    pub infos: Vec<SimId>,                // file order inside the topic group
}
pub enum TopicKind { Topic, Conversation, Combat, Persuasion, Detection,
                     Service, Misc, Radio }

pub struct Info {
    pub id: SimId, pub topic: SimId, pub quest: SimId,
    pub speakers: SpeakerSet,
    pub condition: Cond,                  // speaker terms folded out
    pub flags: InfoFlags,
    pub responses: Vec<Response>,
    pub prompt: Option<TextId>,           // RNAM; else the topic name
    pub choices: Vec<SimId>,              // TCLT, in order
    pub link_from: Vec<SimId>,            // TCLF
    pub add_topics: Vec<SimId>,           // NAME
    pub begin: Option<Block>, pub end: Option<Block>,   // before / after NEXT
    pub check: Option<SkillCheck>,
}
pub struct InfoFlags { pub goodbye: bool, pub random: bool, pub random_end: bool,
                       pub say_once: bool, pub say_once_a_day: bool,
                       pub run_immediately: bool, pub info_refusal: bool }
pub struct Response { pub number: u8, pub text: TextId, pub emotion: (u32, i32) }
pub enum SpeakerSet { Bases(Vec<FormKey>), Any }

pub enum SkillCheck {
    /// Fallout 3: a chance shown on the option, one roll, two branches.
    Percent { skill: Skill, difficulty: u8, label: Option<ActorValue>,
              failure: FailureRoute, remember: Remember },
    /// New Vegas, and Fallout 3 attribute/skill gates: a comparison, no roll.
    Threshold { stat: Stat, op: CmpOp, value: i32, label: Option<ActorValue>,
                shown_when_failed: bool, partner: Option<SimId> },
}
pub enum FailureRoute { SharedTopic(SimId), NextInfo }
pub enum Remember { PerSelection, Forever }
pub enum Stat { Skill(Skill), Special(u8) }
pub enum Skill { SmallGuns, BigGuns, EnergyWeapons, Unarmed, Melee, Throwing,
                 FirstAid, Doctor, Sneak, Lockpick, Steal, Traps, Science,
                 Repair, Speech, Barter, Gambling, Outdoorsman }   // Fallout 2 order
```

`Skill` is in Fallout 2 order (SPEC-006 section 3.3) because it is a lowering
target; the source actor value maps to it in `dialogue::checks` (spec 4.7).

Scripts:

```rust
pub struct Script {
    pub id: SimId, pub editor_id: String, pub kind: ScriptKind,
    pub vars: Vec<VarDecl>, pub blocks: Vec<Block>, pub diagnostics: Vec<Diag>,
}
pub enum ScriptKind { Object, Quest, Effect, Result(ResultOwner) }
pub enum ResultOwner { InfoBegin(SimId), InfoEnd(SimId), Stage(SimId),
                       MenuItem(SimId), PackageEvent(SimId, PackageEvent) }
pub struct VarDecl { pub index: u32, pub name: String, pub ty: VarTy }
pub struct Block { pub event: Event, pub body: Vec<Stmt> }
pub enum Event {
    GameMode, MenuMode, OnActivate, OnLoad, OnDeath { killer: Option<RefExpr> },
    OnHit { by: Option<RefExpr> }, OnTrigger { by: Option<RefExpr> },
    OnTriggerEnter { by: Option<RefExpr> }, OnTriggerLeave { by: Option<RefExpr> },
    OnStartCombat, OnCombatEnd, SayToDone, OnPackageStart(Option<FormKey>),
    OnPackageEnd(Option<FormKey>), OnPackageChange(Option<FormKey>),
    OnAdd { to: Option<RefExpr> }, OnEquip { by: Option<RefExpr> },
    OnUnequip { by: Option<RefExpr> }, ScriptEffectStart, ScriptEffectUpdate,
    ScriptEffectFinish, Result, Other(String),
}
pub enum Stmt {
    Set(VarRef, Expr),
    If { arms: Vec<(Expr, Vec<Stmt>)>, otherwise: Vec<Stmt> },
    Call(Call),
    Return,
}
```

Quests:

```rust
pub struct Quest {
    pub id: SimId, pub editor_id: String, pub name: Option<TextId>,
    pub start_enabled: bool, pub priority: u8,
    pub delay_seconds: Option<f32>,       // DATA delay; None or 0 = default
    pub script: Option<SimId>,
    pub vars: Vec<VarDecl>,               // the quest script's variables
    pub stages: Vec<Stage>, pub objectives: Vec<Objective>,
}
pub struct Stage { pub id: SimId, pub index: i16, pub entries: Vec<LogEntry> }
pub struct LogEntry { pub complete: bool, pub fail: bool, pub condition: Cond,
                      pub text: Option<TextId>, pub script: Option<SimId>,
                      pub next_quest: Option<SimId> }
pub struct Objective { pub id: SimId, pub index: i32, pub text: Option<TextId>,
                       pub targets: Vec<(FormKey, Cond)> }   // kept, not lowered
```

Packages (type numbers as stored: 0 Find, 1 Follow, 2 Escort, 3 Eat, 4
Sleep, 5 Wander, 6 Travel, 7 Accompany, 8 UseItemAt, 9 Ambush, 10
FleeNotCombat, 12 Sandbox, 13 Patrol, 14 Guard, 15 Dialogue, 16 UseWeapon):

```rust
pub struct Package {
    pub id: SimId, pub editor_id: String, pub kind: PackageKind,
    pub flags: u32, pub behaviour_flags: u16, pub type_flags: u16,
    pub location: Option<Location>, pub target: Option<Target>,
    pub schedule: Schedule, pub condition: Cond,
    pub events: Vec<(PackageEvent, Option<SimId>)>,   // begin, end, change scripts
    pub runner: Runner,
}
pub enum PackageKind { Find, Follow, Escort, Eat, Sleep, Wander, Travel,
                       Accompany, UseItemAt, Ambush, FleeNotCombat, Sandbox,
                       Patrol, Guard, Dialogue, UseWeapon, Other(u8) }
pub enum Location { NearRef { r: FormKey, radius: i32 }, InCell { cell: FormKey, radius: i32 },
                    NearCurrent { radius: i32 }, NearEditor { radius: i32 },
                    ObjectId(FormKey), ObjectType(u32), NearLinkedRef { radius: i32 },
                    AtPackageLocation }
pub enum Target { Ref(FormKey), Object(FormKey), ObjectType(u32), LinkedRef }
pub struct Schedule { pub month: i8, pub day_of_week: i8, pub date: u8,
                      pub hour: i8, pub duration_hours: i32 }   // -1 = any
pub enum PackageEvent { Begin, End, Change }
pub enum Runner { Travel, Sandbox, Follow, Guard, Wait, None }
```

World state, terminals, notes, references:

```rust
pub struct EnableGroup { pub id: SimId /* the parent */, pub initially_enabled: bool,
                         pub children: Vec<(FormKey, bool /* opposite */)> }

pub struct Terminal {
    pub id: SimId, pub header: Option<TextId>,
    pub difficulty: u8,                   // 0 very easy .. 4 very hard, 5 key only
    pub flags: u8, pub server: u8,
    pub password: Option<SimId>,          // a Note
    pub items: Vec<MenuItem>,
}
pub struct MenuItem { pub id: SimId, pub text: TextId, pub result: Option<TextId>,
                      pub add_note: bool, pub show_note: Option<SimId>,
                      pub submenu: Option<SimId>, pub script: Option<SimId>,
                      pub condition: Cond }

pub struct Note { pub id: SimId, pub title: Option<TextId>, pub body: NoteBody }
pub enum NoteBody { Text(TextId), Voice { topic: Option<SimId> }, Image(String), Sound(String) }

/// Every placed reference something needs at run time (spec 5.8).
pub struct RefEntry { pub form: FormKey, pub editor_id: Option<String>,
                      pub base: FormKey, pub area: String, pub mobile: bool,
                      pub why: RefUses }      // bit set: script, condition, package,
                                              // quest target, enable parent, linked
```

The module and the two entry points:

```rust
pub struct Module {
    pub texts: Vec<Text>,
    pub topics: BTreeMap<SimId, Topic>, pub infos: BTreeMap<SimId, Info>,
    pub scripts: BTreeMap<SimId, Script>, pub quests: BTreeMap<SimId, Quest>,
    pub globals: BTreeMap<SimId, Global>, pub packages: BTreeMap<SimId, Package>,
    pub groups: BTreeMap<SimId, EnableGroup>, pub terminals: BTreeMap<SimId, Terminal>,
    pub notes: BTreeMap<SimId, Note>, pub refs: BTreeMap<FormKey, RefEntry>,
    pub actors: BTreeMap<FormKey, Actor>,     // base: script, packages, factions, AI data
    pub diagnostics: Vec<Diag>,               // the report's source
}

transpile::build(mir: &mir::Mir, slice: &SimSlice, config: &SimConfig)
    -> Result<Module, TranspileError>
transpile::lower(&Module, &Placement, &BaseFiles) -> Result<Lowered, TranspileError>
```

**Helper types settled by wave S1** (2026-11-24; the code is
`crates/transpile/src/ir/` at `d3fa22f`; field lists below are copied from
it). The spec named these without defining them.

```rust
// ir/expr.rs
pub struct FuncId(&'static str);   // a function of obscript::functions::TABLE, by canonical name
                                   //   (as the public function list spells it: "GetStage").
                                   //   FuncId::named(&str) (case-insensitive) -> Option, .name(), .signature().
                                   //   Serialises as that name; reading a name the table lacks is an error.
pub enum UnOp  { Neg, Not }        // -x ; !x (1 when x is 0, else 0)
pub enum BinOp { Add, Sub, Mul, Div, Mod, And, Or, Cmp(CmpOp) }
                                   // Mod is not in the spec's grammar, kept because the source compiler accepts it;
                                   // And/Or give 1 or 0; Cmp gives 1 when it holds, else 0
pub enum CmpOp { Eq, Ne, Lt, Le, Gt, Ge }   // parse("==") / as_str() / holds(f64, f64) / negated()
// All three serialise snake_case. Func is Known(FuncId) | Unsupported { name: String }.

// ir/dialogue.rs
pub struct ActorValue(pub u32);    // a source actor value by its stored number (5..=11 SPECIAL, 16 Health,
                                   //   23 Karma, 32..=45 skills); serialised as the number (serde transparent)

// ir/world.rs
pub struct RefUses(pub u8);        // why a placed reference is needed: a bit set, serialised as the sorted
                                   //   list of the names of its bits
//   SCRIPT 0x01 "script" (its base has a script, or a script names it) | CONDITION 0x02 "condition"
//   | PACKAGE 0x04 "package" | QUEST_TARGET 0x08 "quest_target" | ENABLE_PARENT 0x10 "enable_parent"
//   | LINKED 0x20 "linked"; NONE = 0; contains / insert / is_empty / names. An unknown name is an error.
pub struct RefEntry { pub form: FormKey, pub editor_id: Option<String>, pub base: FormKey,
                      pub area: String /* the placement's map stem */, pub mobile: bool /* a critter */,
                      pub why: RefUses }

pub enum ActorKind { Npc, Creature, Leveled }  // NPC_ | CREA | LVLN or LVLC (a leveled list of actors); snake_case
pub struct AiData { pub aggression: u8, pub confidence: u8, pub energy: u8, pub responsibility: u8,
                    pub mood: u8, pub services: u32, pub assistance: u8 }   // AIDT after templates; Default is all 0
pub struct Actor {
    pub base: FormKey, pub editor_id: Option<String>, pub kind: ActorKind,
    pub script: Option<SimId>,                  // its object script (SimKind::Script)
    pub packages: Vec<SimId>,                   // in PKID order (SimKind::Package)
    pub factions: Vec<(FormKey, i8)>,           // faction and rank, in file order
    pub voice: Option<FormKey>, pub race: Option<FormKey>, pub class: Option<FormKey>,
    pub female: bool,
    pub essential: bool,                        // ignored by Pass 2 and reported (owner decision 12)
    pub ai: Option<AiData>,
    pub placements: Vec<FormKey>,               // its placed references in the slice, sorted
}

pub enum GlobalPurpose { QuestState, QuestVar, Glob, Group, Note, OnceFlag, Actor }
//   Declaration order is the allocation order of spec 10.2: by purpose, then by SimId.
//   Module::globals_in_allocation_order() returns them so.
//   QuestState: stage, flags, done and pending bits, objectives (spec 6.1); QuestVar: a quest variable (5.4);
//   Glob: a source GLOB; Group: an enable group's state (8.2); Note: a holodisk global (9.2);
//   OnceFlag: say-once and say-once-a-day flags, topics given, challenge outcomes (4.5);
//   Actor: per-actor globals (dead, faction overrides, kill counters, hoisted variables).
pub struct Global { pub id: SimId,           // the key in Module::globals: the source thing it stores
                    pub purpose: GlobalPurpose,
                    pub name: String,        // the <NAME> of MF_<KIND>_<NAME>: editor id uppercased, anything
                                             //   outside A-Z0-9_ replaced by _ (ir::global_name)
                    pub ty: VarTy,
                    pub initial: i32 }       // as stored: a float is times 1,000, rounded (ir::fixed_point)

// diag.rs
pub struct Span { pub line: u32, pub column: u32 }                 // from 1; the column counts characters
pub enum Severity { Error, Warning, Note }                         // lost something / approximated / only counted
pub enum Category { /* 40 kinds, grouped by Category::group(): "lex" (BadCharacter, UnterminatedString,
    BadNumber), "parse" (UnexpectedToken ... AssignAsCompare), "name" (UnresolvedName ... BadAssignment),
    "function" (UnknownFunction, DroppedFunction, ArgumentCount, ArgumentKind), "block" (UnsupportedBlock,
    EmptyBlock), "condition" (ConditionFallback, ConditionUnknownFunction, ConditionBadParameter,
    ConditionRunOn, ConditionComparison), "build" (MissingRecord, RefOutsideSlice, IgnoredFlag, QuestDepth) */ }
pub struct Diag { pub severity: Severity, pub category: Category,
                  pub owner: Option<SimId>,   // left out of the JSON when None
                  pub at: Option<Span>,       // left out when None
                  pub subject: String,        // the name, function or token concerned: the key the report counts by;
                                              //   left out when empty
                  pub message: String }
// Diag::{new, error, warning, note} build one; owned_by, at, about set the rest.
// Malformed source is never an error: it is a Diag.

// ir/module.rs
pub enum PlacedKind { Critter, Door, Container, Item, Terminal, Scenery }   // snake_case; as 11.2's `kind`
pub struct PlacedObject { pub map: String, pub map_number: u32, pub elevation: u8, pub hex: u32,
                          pub kind: PlacedKind, pub object_id: Option<u32>, pub pid: Option<u32>,
                          pub reference: Option<FormKey>, pub base: Option<FormKey>, pub hidden: bool,
                          /* ..., */ pub trigger: Option<u32> }   // a trigger volume's covering radius (11.14)
pub struct Placement { pub objects: Vec<PlacedObject> }   // sorted (map, elevation, object id (none last), hex,
                                                          //   reference); Placement::new, sort(), of_reference(&FormKey)
                                                          //   (a cached index by reference, not serialised, rebuilt
                                                          //   when the list's length or address changes)
pub struct SimSlice { pub name: String, pub placement: Placement }
pub struct SimConfig { pub sfall: bool,          // owner decision 6: false
                       pub hello_barks: bool,    // owner decision 14: false
                       pub quest_depth: u32,     // quests followed beyond those the slice's code names; default 1
                       pub team_factions: Vec<String>,  // faction editor ids, each one team of all its
                                                 //   members, checked in order before the default
                                                 //   team rule; default empty (2026-11-26, spec 7.5)
                       pub units_per_hex: Option<f64>,  // the layer's spacing: package radii and
                                                 //   GetDistance convert at it; None: 70
                       pub units_per_hex_maps: BTreeMap<String, f64> }  // per map stem, when a map has
                                                 //   its own spacing; others take units_per_hex
pub struct BaseFiles {                           // the base copies of spec 10.1, each file's text or None
    pub scripts_lst: Option<String>,   // scripts/scripts.lst
    pub vault13_gam: Option<String>,   // data/vault13.gam
    pub quests_txt: Option<String>,    // data/quests.txt
    pub holodisk_txt: Option<String>,  // data/holodisk.txt
    pub quests_msg: Option<String>,    // text/english/game/quests.msg
    pub pipboy_msg: Option<String>,    // text/english/game/pipboy.msg
    pub map_msg: Option<String> }      // text/english/game/map.msg
pub struct Lowered { pub files: BTreeMap<String, Vec<u8>>,   // layer path -> bytes, sorted
                     pub diagnostics: Vec<Diag> }

// error.rs
pub enum TranspileError {
    Mir(mir::MirError),                          // "reading the MIR"
    Query { query: &'static str, message: String },   // a records.sqlite table or column missing, or a row malformed
    Slice(String) }                              // inconsistent slice: a reference placed twice on one map, a
                                                 //   placement of another game
```

`SimConfig` derives `Default` and is read with `#[serde(default)]`: from a
layer file's `[sim_options]` table, with the `[sim]` table of a `--config`
file (`foundry.toml`) laid over it (section 11.3; changed 2026-11-26). `SimId` serialises as the text
`<kind>/<form>/<sub>`, for example `stage/fallout3.esm:01a2b3/10`, with the
kind as `SimKind::name()` (`topic`, `info`, `quest`, `stage`, `objective`,
`quest_var`, `global`, `script`, `script_var`, `package`, `group`,
`terminal`, `menu_item`, `note`, `actor`, `ref`, `text`), so that it can key
a JSON object; the form is split off at the last `/` when parsing, and a
text that does not read is `ir::BadSimId`. `SimKind` is declared in that
order, which is the order of `SimId` and of every numbering derived from it.

Differences from the text above and from the spec, as built:
`PlacedObject::hex` is a `u32` where 11.2's `hex` is an `i32` in the file
(the `sim` stage converts); `PlacedObject` also carries `map_number`,
`reference` and `base`, which the plain copy of "map, hex, elevation, PID,
object id, kind, hidden" did not list. `Placement` is the sorted list of
objects, and `SimSlice` is `{ name, placement }`. At `d3fa22f`
`transpile::build` and `transpile::build_module` exist; `transpile::lower`
does not yet (task T8), so `Lowered` and `BaseFiles` are defined and
unused. `ActorKind` has a third value, `Leveled` (a leveled list of actors).

### 11.2 The placement index (`map-placements.json`)

**Who writes it and who reads it.** The map stage writes it, on both paths
(`layer`, and `map::map` for one map), through
`mojave_convert::placements::write_for_stage`, beside `map-report.md` and not
inside the layer. The map stage also reads it, only to decide whether it can
reuse its output (`placements::is_current`: origin `stage`). The `sim` stage
reads it (`placements::read`); when the file is absent it makes what it can
from the written maps (`placements::reconstruct`, origin `reconstructed`) and
warns. The spec's `Placement` of `transpile::lower` is built from it
(11.1). Two builds from the same inputs give the same bytes: no time, host
or path is in the file.

**Schema, version 2** (`placements::SCHEMA_VERSION`, 2026-11-24). The text is
pretty-printed JSON with a final newline; an optional field is omitted, never
`null` (a test checks the text has no `null`); a reader treats an absent field
as its default. **A version-1 file is refused**: `PlacementIndex::from_text`
(and so `placements::read`) fails with "schema version 1 where this build
reads 2; run the map stage again", `is_current` is false for it (the map stage
does not reuse its output), and `sim` stops with that message. The fields
`key_pid` of a lock and `shape` and `radius` of a trigger were added to schema
2 as optional fields after it was first written; a reader of an earlier
schema-2 file sees them absent.

Top level, all fields always present except `triggers` and `notes`:

| Field | Type | Meaning |
|---|---|---|
| `schema_version` | integer | 2 |
| `origin` | `"stage"` or `"reconstructed"` | who made it |
| `layer` | string | the layer's name, from its manifest |
| `game` | string | `mir::GameVariant::id` (`fallout3`); `sim` refuses a MIR of another game |
| `maps` | `[MapEntry]` | the layer's maps, sorted by (stem, file, number); includes the stub maps standing in for interiors outside the build (they place no reference; a note counts them) |
| `placed` | `[PlacedRef]` | references that became objects of a written map |
| `unplaced` | `[UnplacedRef]` | references of the maps' cells that are not on them |
| `triggers` | `[TriggerRef]` | the maps' trigger volumes; left out when empty |
| `notes` | `[string]` | how it was made; left out when empty |

`MapEntry`: `stem` (the file stem), `file` (`maps/<stem>.map`), `number` (the
map's number in the layer's manifest). `sim` checks that every entry is
registered in the manifest with that number.

`PlacedRef`:

| Field | Type | Optional | Meaning |
|---|---|---|---|
| `map` | string | no | the map's stem |
| `map_number` | integer | no | the map's number |
| `elevation` | integer 0 to 2 | no | |
| `hex` | integer 0 to 39,999 | no | the written object's hex when one was found, else the builder's |
| `kind` | `critter`, `door`, `container`, `item`, `terminal`, `scenery` | no | what it is (`PlacedKind`): a critter when the source is an actor or the written object is one; else by the base's signature (`NPC_`/`CREA` critter, `DOOR`, `CONT`, `TERM`, and `WEAP ARMO AMMO MISC ALCH BOOK KEYM NOTE CLOT INGR CHIP CMNY CCRD CDCK IMOD RCPE` item); else by the written object (a door, a critter, an item-category object with an inventory or room for one a container, any other item-category object an item); else `scenery` |
| `critter` | boolean | no | `kind == critter` |
| `object_id` | integer | left out when no object was found | the object's id in the written map |
| `pid` | integer | left out when no object was found | the object's PID |
| `pieces` | integer | left out when 1 | how many objects the reference became (a landmark is several pieces, ammunition several packs); the entry describes the first |
| `piece_ids` | `[integer]` | left out for one object | every object id of such a reference, the first included, in write order |
| `reference` | string | absent in a reconstruction (except a person named by `features/<stem>.json`) | the reference's form key; for a presence copy `<original>@<map stem>` |
| `editor_id` | string | left out when unknown | |
| `base` | string | left out when unknown | the base record's form key |
| `base_kind` | string | left out when unknown | the base record's signature (`DOOR`, `NPC_`) |
| `base_editor_id` | string | left out when unknown | |
| `enable_parent` | `{ reference, opposite }` | left out when none | the source's parent; `opposite`: the child is enabled when the parent is disabled |
| `group` | `{ root, opposite, initially_enabled }` | left out when the reference is in no enable group | spec 8.1: `root` is the group's root reference (chains flattened; a cycle is cut and counts as enabled); `opposite` (left out when false) the opposite flags multiplied along the chain to the root; `initially_enabled` whether it starts enabled: the root's own flag, flipped by `opposite` for a child (a child follows its parent, not its own flag) |
| `initially_disabled` | boolean | left out when false | the source's own flag (not the group's state) |
| `hidden` | boolean | left out when false | the written object carries the hidden flag (9.7) |
| `lock` | `{ locked, level, key, key_pid }` | left out when the source has no lock | `locked`: the written object carries the lock bit (the lock is written with the catalogue, `loot = true`); `level`: the source's level as stored, 0 very easy to 255 key only; `key`: the key's base record form key, left out when the lock names none; `key_pid`: the Fallout 2 prototype id of the converted key item, when the items catalogue made one for `key` (`placements::key_pids_of`, from `LootReport::items` of kind `key`), left out when the lock names no key or the key is not in the layer |
| `linked_ref` | string | left out when none | the source's `XLKR` |
| `team` | integer | critters only, left out when unknown | the critter's team in the written map |
| `ai_packet` | integer | critters only, left out when unknown | the critter's AI packet number |
| `hostile` | boolean | left out when false | the catalogue made the critter hostile (its packet is the hostile packet, `hostile_packet` of 9.7) |
| `presence_of` | string | left out unless a presence copy | the form key of the actor the copy copies (spec 7.6) |

A presence copy is a placed entry of its own, described as its original with the
original's `enable_parent`, `group`, `initially_disabled`, `lock` and
`linked_ref` left off.

`UnplacedRef`: `map`, `reference`, `kind` and `reason` always present;
`editor_id`, `base`, `base_kind`, `base_editor_id`, `enable_parent`, `group`,
`initially_disabled` (left out when false), `lock` (`locked` is always false;
`key` and `key_pid` as above), `linked_ref` and `detail` as for `PlacedRef`
(left out when empty). `reason` is one of `skipped` (the stage names a reason in
`detail`: a critter without art, a slicer skip, an enable-group child it could
not place; the first reason given for a reference is kept), `deleted` (the
winning plugin deleted it), `disabled` (the source starts it disabled and the
stage left it out: always so with `enable_groups` off; with it on, a member
the pass could not place is `skipped`) and
`not_placed` (it is in the map's cells and nowhere on the map: pruned by
declutter, off the level, outside the window's budget, or not something the
stage places, such as items with loot off); tested in that order. A reference
the builder placed is never listed here.

`TriggerRef` (a primitive on an activator, `mir::Reference::trigger_volume`; no
object stands for it, and `sim` attaches a spatial script at its hex, spec
5.7): `map`, `map_number`, `elevation`, `hex`, `reference` always present;
`shape`, `radius`, `editor_id`, `base`, `base_kind`, `base_editor_id`,
`enable_parent`, `group` and `linked_ref` as for `PlacedRef`, left out when
unknown or none. `hex` is the hex under the volume's centre. `elevation` is the
elevation of the run whose interior band holds the volume's height (an interior
with storeys), else 0; the one-map path always gives 0. `shape` is `"box"` or
`"sphere"` (`mir::PrimitiveShape::Box` or `Sphere`; a portal box or an unknown
shape gives neither shape nor radius). `radius` is the smallest hex radius
around `hex` that covers the volume's footprint, in hexes
(`placements::project_trigger`): for a box, the largest hex distance from the
centre's hex to the hex under any of the four corners of the box, taken with
the half-extents `bounds[0]` and `bounds[1]` scaled by the reference's scale and
turned by its yaw (a corner off the map is pulled in along its line to the
centre, to the map's edge, since nothing can stand beyond it); for a sphere, the largest to the four points `bounds[0]`
(scaled) reaches along the ground axes. The height is not used. `radius` is
left out when the reference has no box or sphere primitive. A trigger of a
deleted reference, or whose centre is off the map, is not listed. The radius is a covering circle, which is what a
spatial script's range is; the box's exact footprint (half-extents and yaw) is
not in the index, so a script is not told when the player is inside the circle
but outside a thin or turned box. The bounds are read as half-extents, which is
documented publicly and not verified here.

**Who is listed.** Critters, doors, containers, items and terminals, every
presence copy, and any other reference that is an enable parent or child
(a member of a group), that is linked by `XLKR` (either end), or that the
caller names (`referenced_of`: `mir::Records::referenced_refs()`, the legacy set
of section 2: a quest objective target, a script's reference list, a condition's
run-on reference, a linked reference, an enable parent or child, a package's
target or location; not the two reasons of revision 2). Plain scenery is not listed.

**Order.** `maps` by (stem, file, number). `placed` by (map, elevation, object
id with "none" last, hex, reference). `unplaced` by (map, reference).
`triggers` by (map, elevation, hex, reference). `notes` in the order made: for
each map, `<stem>: keys_missing N: locks name a key item the layer does not
hold` (the number of placed entries whose lock names a key with no `key_pid`;
none when N is 0), `<stem>: N references name an object id the written map does
not hold` and `<stem>: N references name an object whose hex or PID the written
map does not bear out`; then, for the whole file, `N stub map(s) place no
source reference`. A reconstructed index has one note saying so.

**How an object is matched.** Exactly, not by position: the builder returns
every object each placement and critter became (`map_builder::BuiltMap::objects`,
`Built::objects`: reference, elevation, object id, hex, PID, hidden), the first
object of a reference gives the entry's `object_id`, `pid` and `hex` (taken from
the written map, which must bear them out: the notes count an id the map does
not hold and one whose hex or PID differs), and the count gives `pieces`.
Nothing is guessed from distances; the `MOVED_RADIUS` search of the first
schema is gone.

**Reconstruction** (`placements::reconstruct`, origin `reconstructed`, used by
`sim` only when the file is absent). Made from the written maps alone: every
critter, door and container or item with an inventory (or room for one) becomes
a `PlacedRef` with `map`, `map_number`, `elevation`, `hex`, `object_id`, `pid`,
`kind`, `critter`, `hidden`, and for critters `team` and `ai_packet`; no
`reference`, bases, enable data, locks or links, except that a critter on a hex
`features/<stem>.json` lists a person for gets that person's `reference`. An
item lying on the ground with no inventory is listed as an item, and a
container with room as a container, both guesses. Terminals and scenery are not
listed; `unplaced` and `triggers` are empty.

**Differences from spec 10.4.** The spec lists "map, hex, elevation, PID,
object id and whether it is a critter" per placed reference. The index adds
`map_number`, `kind`, `pieces`, `piece_ids`, the source identity (`reference`,
`editor_id`, `base`, `base_kind`, `base_editor_id`), the enable-parent and group
fields, `hidden`, `lock`, `linked_ref`, `team`, `ai_packet`, `hostile`,
`presence_of`, and the `maps`, `unplaced`, `triggers` and `notes` lists. Spec 12
names `map-builder` as the writer in T7; the writer is `mojave-convert`
(`placements.rs`), which holds the join, with the builder supplying the exact
object map.

### 11.3 The `sim` stage (`mojave_convert::sim`, spec 10)

Command: `mojave-convert sim --out <dir> [--timings]` (`docs/running.md`,
"Sim"). It is a subcommand of its own and is not part of `all` yet (task T9).
It needs no game install, renders and builds no map, and everything it reads
is under `--out`.

**Inputs** (`SimInputs::load(out) -> Result<SimInputs, SimError>`, read once):
`game`, `layer`, `index` (the placement index, from the file or
reconstructed; placed references that name a reference but no base get the
base from the MIR), `from_file`, `warnings`, `logic` (what the MIR holds for
the placed bases: scripts, packages, dialogue infos, topics, quests,
terminals, notes, the references something points at, and the whole
extract's record counts), and `key_parts`. It fails when the MIR or the
layer is missing, the index is of another game, or an indexed map is not
registered in the layer's manifest.

**Run.** `run(&SimInputs) -> SimReport` is a pure function of its inputs;
`write_report(out, &report)` writes `<out>/sim-report.md`; `cli` loads, runs,
writes and prints. Today `run` only counts. Pass 2 replaces its body with the
build (`transpile::build` then `lower`); the spec does not fix `run`'s final
signature (today it cannot fail).

**Options** (2026-11-26). A layer file's `[sim_options]` table
(`LayerSpec::sim_options`, its keys checked against `SimConfig` when the
file is read) is written by the map stage to `<out>/sim-options.toml` on
every run, cached or not, and removed when the layer has none; it is not
part of the map stage's key (`layer.rs` hashes the file's text without the
table). The `sim` stage, from `all` or as its own command, builds with that
table as the base and every key of the `--config` file's `[sim]` table
that is not at its default laid over it (`sim::effective_config`): `[sim]`
wins key by key, and a `[sim]` key set to its default does not override the
layer's. Slices that are not layers have no `[sim_options]`.

**Cache key** (spec 10.3; `SimInputs::cache_key`): `sim-1:` followed by the
content hash of the lines `<name>=<value>`, one per key part, in this order.
The version is `sim::SIM_VERSION`.

| Part | Value today |
|---|---|
| `sim` | `sim-1` |
| `transpiler` | **placeholder**: `none (Pass 2 scaffold)`; becomes the transpiler's version |
| `foundry.toml [sim]` | the `--config` file's `[sim]` table as JSON (`SimOptions::config`; all defaults without one) |
| `layer [sim_options]` | hash of `<out>/sim-options.toml`, or `absent` (2026-11-26) |
| `sim options` | the options the build runs with, as JSON (`sim::effective_config`, 2026-11-26) |
| `game` | `GameVariant::id` |
| `slice` | hash of the manifest's slice |
| `plugins` | hash of the manifest's plugin list |
| `mir rows` | hash of the MIR rows the scaffold reads (scripts of placed bases with their source, packages, terminals, notes, dialogue infos and referrals); it must grow with whatever the build reads (spec: the canonical rows of every query) |
| `base file <path>` | hash, or `absent`, for each of `scripts/scripts.lst`, `data/vault13.gam`, `data/quests.txt`, `data/holodisk.txt`, `text/english/game/quests.msg`, `pipboy.msg`, `map.msg` (spec 10.1's base copies; a layer from the map stage has none yet) |
| `map stage key` | the text of `<out>/cache/map.key`, or `absent` (the stage keys stay in `<out>/cache` whatever `--cache-dir` says) |
| `map <file> (<number>)` | hash of each registered map's bytes, in file-name order (an addition to the spec, which names only the map stage's key and the index) |
| `placement index` | hash of the index's text as read (before the base fill-in) |
| `hub area` | a hub layer's world map area (the one `[Area NN]` its `data/city.txt` adds to the install's, for `ShowMap`, 11.11), or `none` (2026-12-04) |

The spec's program cache (hash of a program's lowered IR to its `.int`
bytes) does not exist yet.

**Outputs.** Today: `<out>/sim-report.md` and the console lines (game,
layer, index source, placed and not placed per map and in all, the logic
counts, coverage, the cache key, the time); the layer is untouched. The
report has no time, host or path, so a second run on the same output is
byte-identical. Its sections today are `## Summary`, `## Warnings` (only
when there are any), `## Placed references`, `## Source logic for the placed
set`, `## Coverage`, `## Whole extract (for scale)` and `## Cache key`.

The spec's report (10.5) has these sections, each with compiled, folded,
dropped and fallback counts and the first owners by editor id: `## Summary`
(programs, rows, globals, messages, holodisks, quest rows), `## Dialogue`,
`## Conditions`, `## Scripts`, `## Quests`, `## Packages`, `## World state`,
`## Terminals and notes`, `## Locks`, `## Engine gaps hit`. Only `## Summary`
is common to both; the scaffold's other sections are replaced as the build
lands.

Files of the finished stage (spec 10.1; a base copy means the layer's
own file is read and ours appended):

| Path | Content | Base copy |
|---|---|---|
| `scripts/*.int` | every program | no |
| `data/readers/<id>.toml`, `text/english/game/rdr_<id>.msg`, `vault-mod.toml` `[[readers]]` | one reader per terminal record, terminal item text, message box with buttons and note (11.9; `emit::reader`, 11.7) | no |
| `vault-mod.toml` `[[scripts]]` | one row per program (`file`, `index`, `local_vars`; its dialogue list is index + 1) in a block of the layer's own: `transpile::numbering::script_block` (2026-12-02, gap S closed; no `scripts/scripts.lst` ships, the base one is read only to count its rows) | no |
| `text/english/dialog/<stem>.msg` | one per speaker, terminal and message-box program | no |
| `data/vault13.gam` | base globals, then ours (`MF_<KIND>_<NAME> := <value>;`) | yes |
| `data/quests.txt`, `data/holodisk.txt` | base rows, then ours | yes |
| `text/english/game/quests.msg`, `pipboy.msg`, `map.msg` | base entries, then ours | yes |
| `maps/*.map` | the map stage's maps with script records attached (the stage reads each built map, adds script records and the header's map script, writes it back) | no |
| `vault-mod.toml` | adds `id`, `api = 1`, the `[[scripts]]`, `[[global_scripts]]` and `[[hooks]]` rows | no |
| `sim-report.md` | the report, under `--out`, not in the layer | no |

**Leveled item lists** (2026-12-02, `transpile::items::resolve_leveled`,
`ir::Module::leveled`). A leveled item list (`LVLI`) an item call
(`AddItem`, `RemoveItem`, `GetItemCount` and the other `ITEM_FUNCTIONS`)
names stands for its representative level-1 draw, deterministically (the
source draws at run time; a script's call needs fixed prototypes): a list
with chance-none 100 gives nothing, any lower chance gives; a "use all"
list gives every entry; otherwise the entries at or below level 1 are
eligible, else those of the lowest level present, and the first eligible
entry in list order is given; an entry gives its count (at least 1),
multiplied down nested lists, followed to `LEVELED_DEPTH` levels (a cycle
gives nothing); equal items merge in first-seen order. The call is compiled
for each resolved item with a PID (a fallback for one without; folded when
the list gives nothing). `sim-report.md` lists each list's resolution
(`## Leveled item lists`). AddItem, RemoveItem and GetItemCount without a
PID: Megaton 72 before, 0 after.

**Clock globals** (2026-12-02, `codegen::Generator::clock_global`). The
source's game-time globals (`GameHour`, `GameDay`, `GameMonth`,
`GameDaysPassed`, a `GLOB` of that name) are read from the engine clock, not
from the campaign global that holds their initial value: `GameHour` is
`game_time_hour / 100 + (game_time_hour mod 100) / 60.0`, `GameDay`
`get_day`, `GameMonth` `get_month - 1` (the source counts months from 0),
`GameDaysPassed` `game_time / 864000.0`.

**Determinism.** Every map, list and table is iterated in `SimId` or file
order; random draws happen only at run time, in the engine; no timestamp,
host name or path in any file; `--jobs` only parallelises per-program code
generation, collected in order.

### 11.4 Identifiers and numbering (spec 10.1, 10.2, 4.10, 9.2)

| What | Rule |
|---|---|
| Program stems (8 bytes) | `mm` + 6 base-36 digits (map scripts), `md` speaker programs, `mo` object programs, `mt` terminals, `mfquest` the dispatcher; numbered by `SimId` order within each prefix |
| Script rows | `vault-mod.toml` `[[scripts]]` rows (2026-12-02): program i takes row `transpile::numbering::script_block(<layer name>, <base rows>) + i`, its dialogue list row + 1. The block: `SCRIPT_BLOCK` (4096) rows above the base list, chosen by FNV-1a (32 bits) of the layer's name, so two converted layers mounted together take distinct rows (the engine refuses one index registered twice, naming both layers, and an index the base list has); the blocks start at the first multiple of the block size at or above the base list's row count (at least one block), at most `SCRIPT_INDEX_MAX` (0xFFFFFF) less one block; a layer of more than one block's programs runs into the next block; the same name and base give the same rows on every run. Before: appended after the base list in a whole-copy `scripts.lst` |
| Globals | base count G, then ours in `SimId` order by kind: quest state, quest variables, `GLOB`s, groups, notes, once-flags, actor globals; `data/vault13.gam` is a whole copy with ours appended, which keeps every base index |
| Dialogue message ids (per speaker program) | 1 to 99 converter labels; `10000 + 10 n + r` response r (0 to 8) of the speaker's INFO ordinal n; `10000 + 10 n + 9` its prompt; `900000 + t` topic t's name; 970 to 1099 left free (the engine's Ask About lookup) |
| Pip-Boy message ids | `map.msg`, `quests.msg`, `pipboy.msg` from 100000; holodisk title `100000 + k`, text window `200000 + 500 k` for note k |
| Teams | from 100 (`transpile::packages::TEAM_BASE`), in faction `SimId` order of `Module::teams`; each critter program sets its own with `critter_add_trait(self_obj, 1, 6, team)` in `start`, once per critter (2026-11-26) |
| Reference slots | from 1, in `SimId` order; exported variable `r<k>` on its map |
| Text | written through `emit`'s MSG adapter: braces become parentheses, characters outside Windows-1252 become `?`, every change counted in the report |

A layer that grows `vault13.gam` changes the global count, so saves made
without it do not load with it and the other way round. Numbers are not kept
across rebuilds in Pass 2 (decision 9).

### 11.5 Owner decisions, locked 2026-11-23 (spec 13)

The owner accepted all 15 defaults as written. They are decisions for Pass 2.

| # | Decision |
|---|---|
| 1 | A speech challenge's outcome is remembered forever; re-asking repeats the branch |
| 2 | Fallout 3 and New Vegas skill thresholds compare 1:1 to Fallout 2 skill percentages; the percent formula uses the plugin's own settings |
| 3 | Hacking and lock picking: no minigame, automatic success at the required skill, XP from the plugin's settings |
| 4 | Notes are Pip-Boy holodisks with a message-line notice; voice notes as text |
| 5 | NPCs whose packages leave their map get presence copies; named actors only |
| 6 | sfall mode stays off (no `message_box`, plain Fallout 2 words; none of `0x8156..=0x8183`, which the engine's sfall mode, on in every run, gives to sfall's words: `inven_cmds` is never emitted; `RemoveAllTypedItems` checks the layer's item prototypes of its type one by one instead, 2026-12-15; Wave N+8: through one shared procedure per item type per program) |
| 7 | Ship a whole `scripts.lst` now (needed for dialogue files), with a brief for gap S filed. **Superseded 2026-12-02**: gap S is closed in the engine; the programs register `[[scripts]]` rows (11.3, 11.4) and no `scripts.lst` ships |
| 8 | Quest journal: objectives only |
| 9 | No `sim-ids.toml` allocation file in Pass 2 (on before long playtests) |
| 10 | `vault-vm` is a dev-dependency at the pinned revision, for tests only |
| 11 | Megaton townsfolk are one team, raiders one team. Refined 2026-11-26: teams stay faction-derived; only the members of a listed town faction (`SimConfig::team_factions`, Megaton: `MegatonResidentFaction`) are unified |
| 12 | Essential NPCs: the flag is ignored and reported |
| 13 | Karma is a shadow global with no display until gap K |
| 14 | Hello barks are off in Pass 2 |
| 15 | New Vegas failed checks are shown with a "25/50" label and can be chosen (the source's failure line) |

### 11.6 Engine gaps each interface depends on (spec 11)

Each gap has a workaround, so none blocks the build except A, which `emit`
provides locally until the engine brief lands.

| Interface | Gap | Effect on the interface |
|---|---|---|
| `emit::int` and every `scripts/*.int` | A (INT assembler in `vault-vm`) | local adapter in `emit`; the assembler source text is the stable interface |
| `Terminal`, `MenuItem`, `Note`, message boxes with buttons | T (terminal and document reader) | **closed 2026-12-03** (pin `c35b55c`): lowered to `[[readers]]` (11.9); notes are also holodisks |
| `[[scripts]]` rows, `text/english/dialog/<stem>.msg` | S (dialogue files for `[[scripts]]` rows) | **closed 2026-12-02**: the engine reads a `[[scripts]]` row's dialogue list (index + 1); the layer registers its rows there and ships no `scripts.lst` (decision 7 superseded) |
| `MoveTo` into another map; the map number and hex of the placement index | M (load a map at a hex, elevation and facing) | global plus `override_map_start` on entry |
| `Package`, `Location`, presence copies, `RefEntry::mobile` | P (a critter leaving a map) | copies sharing the actor's globals (decision 5) |
| `PackageKind::{Eat, Sleep}`, sandbox furniture | F (furniture actions) | stand in place |
| `Stmt` rewards of karma; karma conditions | K (a karma write word) | shadow global `G_KARMA` (decision 13) |
| `EnableGroup`, the `hidden` and `enable_parent` fields of the index | U (request a `map_update_p_proc` now) | a reference table in the calling program; changes can show up to 60 s late elsewhere |
| `Quest`, `Stage`, `LogEntry` | J (per-quest text page in the Pip-Boy) | objectives only; stage text is kept in the IR, not shown |
| `Objective::targets` | O (map or compass markers) | kept, not lowered |
| `SkillCheck::Threshold { shown_when_failed, partner }` | G (greyed options) | shown with a "25/50" label, selectable (decision 15) |
| `Response`, `NoteBody::Voice` | V (speech audio and lip sync) | text only; the response's sound field stays empty |
| `VarRef::Hoisted` | R (reading another instance's local) | hoisting to globals, allowed only for a persistent reference with one placement; the owner's global is read only by the program of the owner's base (`Gen::runs_owner`, 2026-12-05): another base's program with the same script (Yes Man's mainframe shares the Securitron's script) keeps the variable as its own instance local |

### 11.7 The `emit` interfaces the transpiler calls (2026-11-24)

Everything below is in `crates/emit` and re-exported at its root where noted;
`transpile` produces text and rows, `emit` writes bytes and checks them with
the engine's own parsers. Signatures are copied from `d3fa22f`.

**The INT assembler** (`emit::int`; the stand-in for the engine's own
assembler, gap A; the text format is `docs/vault-engine-briefs/int-assembler.md`
and the crate's module notes; verified against the engine's loader,
`vault_vm::IntProgram::parse_in`, by `crates/emit/tests/int_vm.rs`).

```rust
pub fn assemble(source: &str, words: &Words) -> Result<Vec<u8>, AsmError>;
pub fn procedure_names(image: &[u8]) -> Result<Vec<Vec<u8>>, AsmError>;

pub struct AsmError { pub line: usize, pub message: String }   // one-based line; 0 = the whole program (its size)
pub enum Game { Fallout1, Fallout2 }                           // host words 0x8000..=0x8155 / ..=0x8183
pub struct Words { pub game: Game, pub mods: bool, pub enhanced: bool }
impl Words {
    pub const FALLOUT1: Self;  pub const FALLOUT2: Self;       // mods and enhanced off
    pub const fn with_mods(self, mods: bool) -> Self;          // the manifest scripting words 0x8300..=0x830A and 0x8320..=0x8322
    pub const fn with_enhanced(self, enhanced: bool) -> Self;  // the enhanced range 0x8200..=0x82FF
    pub fn accepts(&self, word: u16) -> bool;                  // as the loader's WordSet does
    pub fn word_named(&self, name: &str) -> Option<u16>;
    pub fn name_of(&self, word: u16) -> Option<&'static str>;
}
```

**Manifest scripting words** (`emit::int::words`, SPEC-024a section 7.1,
with mods on): the runs `0x8300..=0x830A` and `0x8320..=0x8322`
(`MOD_RUNS`); a word in the gaps between them is refused, as the engine's
loader refuses it. Added at the pin `c35b55c` (2026-12-02):
`0x830A mod_art_fid` (category I, row I -> I; Revision 5),
`0x8320 mod_reader_open` (object O, id S -> I; the program waits until the
reader closes), `0x8321 mod_reader_last` (none -> S: the id of the entry
last acted on), `0x8322 mod_reader_exists` (id S -> I; Revision 7).

`assemble` is deterministic (the bytes depend on the source text and the word
set alone), never panics, and names the source line of a refusal; a word outside
`words` is an error at its line. The sfall word set is not supported. Source
statements: `.procedure <name> [args=<n>] [flags=<f>] [deadline=<n>]
[condition=<label>] [body=<label>]`, `.import`, `.name`, `.literal <label>
"<text>"`, `.entry <label>` (required), `<label>:`, the pushes `push.i`,
`push.f`, `push.s`, `push.n`, `push.a`, `push.p`, `push.raw`, a mnemonic (a core
word of `emit::int::CORE_WORDS` or a host word of the set) or `op <word>`.
`flags=` is a number or names joined by `|`: `timed`, `conditional`, `import`,
`export`, `critical` (`emit::int::flags`); the conditional flag is the caller's
to set. The image is the 42-byte bootstrap, the procedure records, one
identifier record per distinct name, one literal record per distinct text, then
the code. Limits: `MAX_PROCEDURES` 65,536, `MAX_ARGUMENTS` 341,
`MAX_STRING_BYTES` 65,533, `MAX_IMAGE_BYTES` 64 MiB. `procedure_names` reads
only the procedure records and identifier table, for the layer's hook check
below.

**The appenders** (`emit::append`; each keeps the base file byte for byte,
adds rows after it, re-reads the result with the engine's own parser and refuses
a base the engine would refuse). Rows are `(key, row)` and are **numbered in
ascending key order whatever order they arrive in**, so a caller keying rows by
`SimId` gets the same numbers and bytes from any input order (spec 10.2); two
rows with one key are refused (`EmitError::Append`). Every function returns
`Appended<K, N> { bytes: Vec<u8>, numbers: Vec<(K, N)> }`, `numbers` in key
order.

| Function | File | Row | Number given |
|---|---|---|---|
| `append_messages<K>(base: &[u8], first_id: i32, rows: &[(K, Vec<u8>)]) -> Result<Appended<K, i32>, EmitError>` | a `.msg` | raw text bytes in the game's encoding, no sound | `first_id + rank`; an id the base holds is refused (a collision means two layers claim one range); at most `MSG_MAX_RECORDS` rows |
| `append_message_entries(base: &[u8], entries: &[MsgEntry]) -> Result<Vec<u8>, EmitError>` | a `.msg` | `MsgEntry { id: i32, sound: Vec<u8>, text: Vec<u8> }` with chosen ids | the entry's own id, in ascending order; a base id or a repeated id is refused. Text rules are the writer's: no `}`, LF, NUL or `0x1A`, at most 1,023 bytes |
| `append_globals<K>(base: &[u8], rows: &[(K, GamVar)]) -> Result<Appended<K, usize>, EmitError>` | `data/vault13.gam` | `GamVar { name: String, value: i32 }` | the global's index, from the base's count; the base must hold the `GAME_GLOBAL_VARS` marker unless empty (an empty base gets it) |
| `append_script_rows<K>(base: &[u8], rows: &[(K, ScriptRow)]) -> Result<Appended<K, u32>, EmitError>` | `scripts/scripts.lst` | `ScriptRow { stem: String, editor_id: Option<String>, local_vars: u32 }`, written as `<stem>.int ; <editor id> # local_vars=<n>` | the row index, from the base's row count; a stem the base or another row already uses (compared without case) is refused |
| `append_quests<K>(base: &[u8], rows: &[(K, QuestRow)]) -> Result<Appended<K, usize>, EmitError>` | `data/quests.txt` | `QuestRow { location, description, global, display, completed: i32 }`, one `a, b, c, d, e` line | the ordinal among the valid records |
| `append_holodisks<K>(base: &[u8], rows: &[(K, HolodiskRow)]) -> Result<Appended<K, usize>, EmitError>` | `data/holodisk.txt` | `HolodiskRow { global, title, text: i32 }`, one `a, b, c` line | the ordinal among the valid records |

A layer that grows `vault13.gam` changes the campaign's global count, so saves
made without it do not load with it (spec 10.2).

**Attaching scripts to a built map** (`emit::map`, re-exported at the crate
root: `attach_scripts`, `attach_scripts_to`, `ScriptAttachment`, `ScriptSite`,
`ObjectScript`).

```rust
pub enum ObjectScript { Item, Critter }     // SPEC-003 section 2.9 category 3 (every object but a critter) / 4
pub enum ScriptSite {
    Object  { id: u32, kind: ObjectScript },                 // the object with this unique id, top level or in an inventory
    Spatial { hex: i32, elevation: u8, radius: i32 } }       // category 1: fires on a hex within radius
pub struct ScriptAttachment { pub site: ScriptSite, pub script_index: u32 /* 0 ..= 0x00FF_FFFF */,
                              pub local_vars: u32 /* 0 ..= 1,000,000 */ }

pub fn attach_scripts_to(map: &mut MapFile, attachments: &[ScriptAttachment],
                         map_script: Option<u32>) -> Result<(), EmitError>;
pub fn attach_scripts(map: &[u8], prototypes: &impl PrototypeLookup,
                      attachments: &[ScriptAttachment], map_script: Option<u32>)
                      -> Result<Vec<u8>, EmitError>;
```

An object attachment adds one record to category 3 or 4 with the lowest free
serial from 1 in that category, and sets the object's script id and cached
script file; a spatial attachment adds a category-1 record. Records are
appended after the map's own in a fixed order (by object id; spatial ones by
place), so the order of `attachments` does not matter. **Re-runs change
nothing**: an object that already has a record of the same script index keeps
it, a spatial record with the same hex, elevation, radius and script is not
added again, and `attach_scripts` on its own output returns the same bytes. The
map script is a script index; the header stores it plus one (SPEC-003 3.3) and
no system-category record is written. A saved map keeps a record's local count;
any other map reads it back as 0 and the engine takes the count from the script
list row. `attach_scripts` parses the bytes as a Fallout 2 map with the given
prototypes (the records need their prototypes' sizes) and writes through
`MapFile::write`. **Refused, with the map left as it was** (`EmitError::Map`):
an id on no object (named), an id on several objects, a critter category on a
non-critter or the reverse, a script index over `0x00FF_FFFF`, over 1,000,000
local variables, a spatial hex outside 0 to 39,999, an elevation above 2, a
negative radius, a map script index over `0x00FF_FFFF`, and an object that
already has a different script.

**Registering scripts in the layer** (`emit::ModLayer`; `ModLayer::new(id, name,
version)` sets the manifest's `id` and `api`). The manifest is changed through
an amend that keeps the change only if the manifest still writes to TOML and
parses back and its registrations do not conflict (`ModRegistry::build`);
otherwise `EmitError::Manifest` and the layer is as it was. File names are
lowercased.

```rust
pub fn register_script(&mut self, file: &str, index: u32, local_vars: u32) -> Result<(), EmitError>;
pub fn add_global_script(&mut self, file: &str, repeat: u32, kind: u32) -> Result<(), EmitError>;
pub fn add_hook(&mut self, point: &str, file: &str, procedure: &str) -> Result<(), EmitError>;
```

- `register_script`: `scripts/<file>` becomes script-list row `index`
  (`[[scripts]]`, `local_vars` locals) without replacing `scripts.lst`.
- `add_global_script`: a `[[global_scripts]]` entry (SPEC-024a): its `start`
  runs once at setup and then every `repeat` steps (0: never again); its
  `map_enter_p_proc`, `map_exit_p_proc` and `map_update_p_proc` run at those
  events; `kind` is 0 to 3.
- `add_hook`: `procedure` of `scripts/<file>` on the engine hook `point`
  (`[[hooks]]`, a public hook name such as `HOOK_CALCAPCOST`).

**Readers** (`emit::reader`, `ModLayer::register_reader`; SPEC-024a
section 2.6 at the pin, 2026-12-02). A `Reader` is a typed description in
text (`Document` or `Terminal`), not in message ids:

```rust
pub fn register_reader(&mut self, id: &str, reader: &emit::reader::Reader, language: &str)
    -> Result<emit::reader::ReaderFiles, EmitError>;
pub fn reader_files(id: &str, reader: &Reader, language: &str) -> Result<ReaderFiles, EmitError>;
```

- **Files**: reader `id` writes its definition `data/readers/<id>.toml`
  (`definition_path`, the manifest row's `file`) and its message file
  `text/<language>/game/rdr_<id>.msg` (`messages_path`, named by the
  definition's `messages`), and adds the `[[readers]]` row (`id`, `file`). A
  `[[readers]]` row makes the layer scripted. The engine's own parser
  (`vault_formats::reader::ReaderDefinition::parse`) reads the definition
  back before anything is stored, and again at `write` (`check_readers`:
  each row's file is in the layer, UTF-8 and parses). Refused, with the layer
  unchanged: every refusal below, an id already registered, a file already
  in the layer.
- **Message ids** from `FIRST_MESSAGE_ID` (100), each text the next id: a
  document's title, then its body (one id per block, then `**END-DISK**`); a
  terminal's header lines, footer, password, locked text and lockout text
  (each only when present), then every entry's line in file order, then
  every `Page` entry's body. A terminal's menus are a tree flattened depth
  first (an entry, its sub-menu's entries, its next sibling); the engine
  numbers a menu's entries in file order among that menu's entries.
- **Entries** (`ReaderEntry`): id `[a-z0-9_-]`, 1 to 32 bytes, unique in the
  terminal (what `mod_reader_last` gives); line text 1 to 60 bytes
  (`ENTRY_TEXT_BYTES`: the 64-column grid less the `[n] ` prefix); at most 9
  entries in a menu (`MAX_MENU_ENTRIES`), recursively; a condition only of
  the form "campaign global `gvar` at least `min`" (`EntryCondition`);
  actions `Menu` (a sub-menu), `Page` (blocks shown below the header),
  `SetGvar` (the reader stays open), `Unlock { result }` (unlocks the object
  it was opened on, then closes), `Result(n)` (closes with n, what
  `mod_reader_open` gives) and `Close` (closes with 0).
- **Terminals** (`Terminal`, style `terminal` by default): 0 to 12 header
  paragraphs wrapping to at most 12 rows (`MAX_HEADER_ROWS`, at 64 columns,
  `COLUMNS`); a footer of at most 64 bytes; an optional skill lock (skill
  index 0 to 17 in the Fallout 2 order, 12 Science, and a modifier added to
  the player's effective skill), passed before an optional password (1 to
  16 printable ASCII bytes, compared without case); attempts 1 to 99
  (default 3) counted in `attempts_gvar`, required with a lock or a
  password; `unlocked_gvar` set to 1 once the gates are passed; the locked
  and lockout texts must fit in the rows left below the header.
- **Documents** (`Document`, style `paper` by default): a title of at most
  64 bytes on the first row of every page, at most 499 body blocks
  (`CONTENT_IDS` 500 less the closing marker), each a `Paragraph` (wraps at
  the last space within 65 bytes, else cut at 64), a `Blank` row
  (`**END-PAR**`) or a `PageBreak` (`**END-PAGE**`; 20 body rows to a page);
  an optional `copy_gvar` that "take a copy", offered on the last page,
  sets to 1.
- **Text** is bytes of the game's single-byte encoding. Refused: a control
  byte (below 0x20, or 0x7F), `}`, more than a message field's bytes, an
  empty paragraph, a paragraph that is exactly an engine marker, and any
  line the engine would cut on screen (so nothing is lost silently).

**Write-time checks** (`ModLayer::write`, through `check_scripts`; a layer with
a violation is not written): every registered file (`[[scripts]]`,
`[[global_scripts]]`, `[[hooks]]`) is in the layer as `scripts/<file>`; no
`[[scripts]]` index is a row of the layer's own `scripts/scripts.lst` when it
has one (the engine refuses such an index, so a layer that ships a whole list
needs no `[[scripts]]` rows: the transpiler ships a whole list, decision 7); and
every hook's program is readable by `emit::int::procedure_names` and holds the
named procedure (compared without case). `write` replaces a previous output
directory and gives byte-identical folders for identical layers.

### 11.8 The storyline audit (`mojave-convert audit-story`, 2026-12-03)

`mojave-convert audit-story --fo3|--fnv|--game-dir <dir> [--game fo3|fnv]
--out <dir> [--jobs N]` (`mojave_convert::audit_story`) reads the game's
master plugin whole, once (`audit_story::load`): every quest, script,
dialogue topic and INFO, terminal, note, message, global, faction, NPC,
creature, cell, worldspace and placed reference. It needs no Fallout 2
install, is read-only on the install, and writes
`<out>/storyline-audit.md` and `storyline-audit.json`. They hold no path,
time or host name and are byte-identical across runs and `--jobs` values.

**What is classified** (`audit_story::analyze`, `transpile::audit`):
- every call of every script: each SCPT record and each embedded result
  script (quest stages, dialogue INFOs, terminal items, package events),
  compiled by the transpiler's own front end (lexer, parser, name
  resolution against every editor id);
- every condition term (CTDA) of quests, stage entries, objective targets,
  INFOs, terminal items, packages and message buttons, each lowered alone
  by the condition lowering (`cond::lower`).

No list of functions is kept by hand: the front end's signature table
(`obscript::functions`) and condition table (`cond::functions`) decide.
Statements that do not parse and bare names that resolve to nothing are not
counted as calls; the report gives their totals.

**The five classes** (`transpile::audit::Class`):

| Class | Meaning |
|---|---|
| `supported` | Lowered to real Fallout 2 words with no facts beyond the module (no placement index, no PIDs, no map cells), or folded by the front end into a plain expression; for a condition, also a variable read. |
| `supported_given_facts` | Lowered to real words only when a built layer's map facts are given (placed references with slots and object ids, PIDs, the cells each map stands for); without them the call reads a constant or emits nothing. |
| `fallback` | Lowered to a constant or a notice with a recorded reason, even with every fact given; for a condition, a term the condition table takes with a fixed value, or whose parameter or run-on target the lowering cannot name. |
| `dropped` | The statement is removed (counted as dropped, or nothing emitted), even with every fact given; also every call in a block type the lowering does not run (`MenuMode`, the effect blocks, an `OnAdd`, `OnEquip` or `OnUnequip` filtered on another actor or container than the player (11.12), ...). |
| `unknown` | The front end has no entry: a function not in the signature table, a call whose reference does not resolve, or a condition function index with no row in the condition table. |

`fallback`, `dropped` and `unknown` are the **blockers**.

**`cosmetic_noop`** (a report-level class, `audit_story::cosmetic`,
2026-12-04). A script call is reported as `cosmetic_noop` when all of these
hold:
- its function is in the cosmetic table (one data table, by name or alias,
  ignoring ASCII case): pure visual, audio and engine-effect functions that
  change no quest, actor, inventory, AI or world state. `PlayGroup`,
  `PlayIdle`, `PickIdle`, `Look`, `StopLook`, `SetRestrained`,
  `ApplyImageSpaceModifier` (`IMod`), `RemoveImageSpaceModifier` (`RIMod`),
  `SetCellImageSpace`, `PlayMagicShaderVisuals` (`PMS`),
  `StopMagicShaderVisuals` (`SMS`), `TriggerScreenBlood`,
  `TriggerScreenSplatter`, `ClearScreenSplatter`, `SetScreenSplatterFade`,
  `SwapTexture`, `SetSecuritronExpression` (`SetSecExp`), `PlayBink`,
  `SetLocationSpecificLoadScreensOnly`, `PlaySound`, `PlaySound3D`,
  `PlayMusic`, `FadeSFX`, `SetNoActivationSound`, `ClearNoActivationSound`,
  `AddAchievement`, `SetRumble`, `SetQuestDelay`, `PreloadMagicEffect`;
- it is **non-gating**: written as a statement, so its result is never read.
  A call used as a value (an `if`, a `set`, an argument) keeps its class
  whatever its function;
- its lowering class is a blocker. A supported call stays supported.

Condition terms are never cosmetic. The raw totals keep every call in its
lowering class; the **gameplay-effective** figures leave `cosmetic_noop`
calls out of the denominator, and the blocker tables leave them out.

**The probe** (the real lowerer, by capability).
1. A kept call's arguments are mapped to stand-ins of the same record type
   in a small synthetic module: a quest with stages, objectives and
   variables and a quest script; an actor with an object script; a dialogue
   topic, a terminal, a note, a message, a global, items, a leveled list, a
   door, a container, a cell and its worldspace; and a placed reference of
   each.
2. The call is placed as at its call site: as a statement or as a value, in
   the actor's object script, or for quest and stage scripts in the quest
   script.
3. The module is lowered by `transpile::lower_layer` twice: with
   `LowerFacts::default()` (no facts, as a whole-game lowering without built
   maps runs) and with every fact the stand-ins have.
4. The lowering's counts (compiled, folded, dropped, fallback) and asm,
   against the same module without the call, give each outcome:
   - any new fallback → `fallback`;
   - else any new drop → `dropped`;
   - else compiled or folded, or changed code → `supported`;
   - else a value read as a constant → `fallback`, a statement that emits
     nothing → `dropped`.

   The reason is the report line that grew most.
5. Supported without facts → `supported`; supported only with facts →
   `supported_given_facts` ("without map facts: <reason>"); else the
   with-facts outcome. A lowering error → `unknown`.

Probes are cached by their mapped form, so a whole game lowers a few
thousand small modules (FO3 2,577, FNV 3,449).

A condition term:
- with no row in the condition table → `unknown`;
- with a comparison code outside 0 to 5 → `fallback`;
- that the table lowers with a fixed value (or whose run-on target or
  parameter names nothing usable) → `fallback`;
- one that lowers to a function call is probed like a script call;
- else `supported` (a variable read).

**A quest's scope:** its quest script, its stage result scripts, the INFOs
whose QSTI names it (their result scripts and conditions), and its own,
stage-entry and objective-target conditions. Its references are the forms
its code and conditions name, its objective targets and its INFOs'
speakers.

**`audit_story::world`** adds:
- **creature skeletons**: per skeleton, the creatures, those via template
  lists, placements, and placements via leveled lists;
- **worldspaces**: grid cells, cells with references, persistent references,
  map markers;
- **interior clusters**: interior cells joined by teleport doors, each hung
  off the map marker nearest its doors to a worldspace;
- **engine-limit totals**: maps at one per used exterior cell and per
  interior, script records and embedded scripts by kind, the globals the
  lowering would create, dialogue, items, actors, placed references,
  terminals, notes, messages.

**The JSON's cosmetic fields** (added 2026-12-04; every older field is
kept with its meaning, `schema` stays 1):
- `scripts.shares` and `conditions.shares`: `supported_pct`,
  `supported_or_given_facts_pct`, `blocker_pct` of every call (percent,
  rounded to two decimals);
- `scripts.gameplay`: `cosmetic_noop` (calls left out), `calls` (the rest),
  `by_class` (the rest by lowering class) and `shares`; absent for
  conditions;
- per function in `scripts.functions` and `conditions.functions`:
  `cosmetic_noop_calls` (omitted when 0), `gameplay_blocker_calls`,
  `quests_gameplay_blocked` (`blocker_calls` and `quests_blocked` stay
  raw);
- per quest: `script_cosmetic_noop`, and `cosmetic_noop: true` on a
  quest function row whose calls are cosmetic (its `class` stays the
  lowering class);
- `cosmetic_noop`: `definition`, `table` (`Name (Alias, ...)`), `calls`,
  and `functions` (name, calls, calls by lowering class).

The markdown's Headline gives the raw and gameplay-effective rows; the
blocker tables count gameplay blockers; a table of the cosmetic functions
follows the script blockers.

**Results** (2026-12-03, final converter):

| | Fallout 3 | New Vegas |
|---|---|---|
| Quests | 192 | 436 |
| Script calls | 22,405 | 45,535 |
| Script calls by class (supported / given facts / fallback / dropped / unknown) | 42.7 / 16.8 / 21.1 / 11.7 / 7.6 % | 43.6 / 11.3 / 19.6 / 14.1 / 11.5 % |
| Of them, `cosmetic_noop` (2026-12-04, same lowering) | 1,119 | 2,339 |
| Gameplay-effective script calls: supported / supported + given facts / blockers | 21,286: 45.0 / 62.7 / 37.3 % | 43,196: 46.0 / 57.8 / 42.2 % |
| Condition terms | 49,429 | 64,821 |
| Condition terms by class | 81.2 / 12.1 / 4.9 / 0.0 / 1.8 % | 86.7 / 3.9 / 2.4 / 0.0 / 7.0 % |

### 11.9 Readers: terminals, message boxes and notes (2026-12-03)

The transpiler lowers terminals, message boxes with buttons and notes to the
engine's data-driven readers (SPEC-024a Revision 7, `[[readers]]`;
`transpile::codegen::readers`, `terminals`). Each reader is an
`emit::Reader` in the plan (`lowered::ReaderSpec`, with what it is:
terminal, item text, message box, note); the `sim` stage registers each
(`ModLayer::register_reader`, 11.7). `sim-report.md` has a `## Readers`
section: the counts by kind and every text the readers shortened.
`TRANSPILER_REVISION` is `fix5` (fix4 added the readers; fix5 the button owner). **Gap T is closed**: terminals are no
longer no-head dialogues, and notes are no longer only holodisks.

**Engine semantics relied on.** `mod_reader_open(id, object)` is modal: the
program waits, the world does not advance, and the word gives the reader's
result when it closes:
- a terminal gives its closing entry's `result`: 0 for Esc and `close`, -2
  for a lockout;
- a document gives 1 when closed on its last page, 0 earlier, and 2 for
  "take a copy", which sets `copy_gvar` to 1;
- it gives -1 at once when it cannot open: no layer registers the id, the
  caller is a hook member or session setup, or another modal screen is open
  (a reader, a message box or a dialogue).

**Reader ids:**
- a program's reader: `r<script row>-<what>`;
- a message box: `m<first script row>-<k>`, one per message box with
  buttons, layer-wide;
- entry ids within a reader: `i<n>` (an item), `b<n>` (a button), `more<n>`
  (a "More" sub-menu), `d<code>` (an item text's document).

**Terminals.**
- **One reader per terminal record** of a terminal program: the terminal,
  then each sub-terminal it reaches.
- **Items:**
  - An item whose only effect is text is a `page` entry.
  - An item with a result script, a note to add or a sub-terminal is a
    `result` entry with a code of its own. The program runs the item's
    script, adds the note, shows its text as a document reader, then opens
    the sub-terminal's reader, or the same one again.
  - Esc goes back from a sub-terminal and closes from the top.
- **Visibility globals.** An item shown under a condition (any condition but
  true, false or a fallback, `terminals::needs_visibility`) gets one, a
  once-flag named `<terminal editor id>_ITEM<n>` and keyed by the item's
  own id. The program sets it from the lowered condition just before it
  opens the reader, and the entry shows while it is 1 (`gvar >= 1`, the only
  condition a reader takes). So every condition is exact when the reader
  opens. An item false at build time is left out.
- **More than 9 entries:** the ninth is a "More" sub-menu (label 33) holding
  the rest, recursively.
- **Locks.** A locked terminal has a Science skill lock (skill 12):
  - its modifier is 100 minus the required skill (difficulty × 25; owner
    decision 3: at the required skill the check passes);
  - 4 attempts (`HACK_ATTEMPTS`);
  - the attempts and unlocked globals are keyed by the terminal's id (sub 1
    and 2);
  - the locked and locked-out texts are labels 34 and 35;
  - holding the password note unlocks it before it opens;
  - a password-only terminal (difficulty 5) opens only with the note (label
    34 as the notice otherwise); the reader's typed password is not used;
  - the hack's XP is given when the unlocked global turns on during a visit.

**Message boxes with buttons.**
- **The reader:** one per message, a paper-style menu with the title and
  text as its header and one `result` entry per button (result = button
  index + 1). A conditioned button gets a visibility global
  `<message editor id>_BUTTON<n>`, as an item does.
- **Too tall:** a text too tall for the header keeps what fits, and a first
  entry "Full text" (label 36) shows it whole as a page.
- **The GetButtonPressed model:**
  - `ShowMessage` opens the reader and stores the pressed button in the
    converter global `button` (`SimId::button()`): result r > 0 gives
    r - 1, and Esc counts as the last button shown when the reader
    opened (`MessageReader::esc`, 2026-12-05): from the last button back,
    the first that is always shown or whose visibility global is set, else
    the last button. Esc never presses a hidden button (the Lucky 38
    elevator's Basement button, hidden before VMQHouse1 stage 25, was the
    last one, and Esc took the player to the basement).
  - `ShowMessage` also stores the caller in `button_owner`
    (`SimId::button_owner()`): `(program + 1) * 40001`, plus
    `tile_num(self_obj) + 1` in an object program. This tells the placed
    instances of one script apart. It is set before the reader opens and is
    kept while the message waits.
  - `GetButtonPressed` gives the button only when the caller's own owner
    value matches. It then reads the global once and clears it to -1; any
    other caller gets -1. This matches the source engine, which gives each
    script its own message box's button.
  - Traced cause (2026-12-03, a real-click run on the plaza): with one shared
    global, a leaking pipe's `GameMode`, which polls `GetButtonPressed`
    every frame, took the bomb's "Attempt to disarm" (button 1) and repaired
    itself.
  - A critter that moves between showing the message and reading the button
    loses it.
- **Deferral:** when the reader cannot open (a dialogue is open), the
  message's ordinal + 1 waits in `button_pending` (`SimId::button_pending()`)
  and `button` is -1. The quest dispatcher's `msg_pend` opens it on its next
  run and stores the button, and `GetButtonPressed` gives -1 until then.

**Notes.** A note item's program opens a document reader of the note
(title, paragraphs) when the item is used; "take a copy" sets the note's
holodisk global.

**Writer limits kept** (`emit::reader`):
- ids `[a-z0-9_-]`, at most 32 bytes;
- entry lines 1 to 60 bytes;
- titles at most 64 bytes (longer ones are cut, reported);
- headers at most 12 lines and 12 wrapped rows;
- records at most 1,023 bytes (paragraphs are cut at spaces);
- bodies at most 499 blocks (the rest is cut, reported);
- no empty paragraph.

**Converter labels 33 to 36:** "More", "Terminal locked.", "Terminal
locked out.", "Full text".

### 11.10 Package bus, arrivals, presence moves and groups of one (2026-12-04)

What one program asks of an actor another program runs, or of another
map (`transpile::package_bus`, a middle pass after `actor_state`;
`codegen::package_bus`, `codegen::travel`). Spec 5.9's `MoveTo` row and
7.6, and the package rows of 5.9, become real lowerings.

**The globals** (all `GlobalPurpose::Actor`, so they are numbered with
the other actor globals, contracts 11.4):

| Global | Id | `vault13.gam` name | Initial | Who gets one |
|---|---|---|---:|---|
| Package bus | `SimId(Ref, reference, 0x300)` | `MF_ACTOR_<reference>_PKG` | 0 | a placed critter with a runner (1 to 255 package slots) that some code names from outside: a package call or read run on a placed reference or the linked reference of one, in a script, a result script or a condition |
| Presence move | `SimId(Ref, reference, 0x301)` | `MF_ACTOR_<reference>_AT` | 0 | a named actor (one placement) that a `MoveTo` moves to a target on another map where the map stage placed a presence copy of it |
| Arrival | `SimId(Global, converter, 0x100)` | `MF_ACTOR_ARRIVAL` | -1 | one per layer of two or more maps whose code moves the player to a placed target |

A layer whose code does none of this gains none of them.

**The package bus.** One global per actor packs: bit 0 "re-evaluate",
bit 1 "reset" (the running package's behaviour restarts: `L_PHASE`,
`L_STUCK` to 0, with re-evaluate), bits 2 to 9 the script package's slot
ordinal (0 none), bits 10 to 17 the slot the runner last selected.
- Writers, from any program: `EvaluatePackage` sets bit 0; `ResetAI` bits
  0 and 1; `AddScriptPackage p` stores p's ordinal in the actor's run and
  sets bit 0; `RemoveScriptPackage` clears the ordinal and sets bit 0. A
  call on the running actor uses its own global when it has one, else its
  locals (`L_SCRIPTPKG`, `L_EVP`; `ResetAI` also `L_PHASE`, `L_STUCK`), as
  before. A call on a `ref` variable matches the object against every
  actor with a bus global on the current map. An actor with no package is
  folded (nothing to change).
- The consumer `pk_bus`, in the actor's program, runs in `map_enter_p_proc`
  and first in each `critter_p_proc` tick: `L_SCRIPTPKG` from bits 2 to 9;
  a request bit sets `L_EVP` (and the reset), and the request bits are
  cleared. Several placements of one base each test `L_SLOT`.
- The runner publishes each new selection in bits 10 to 17.
  `GetIsCurrentPackage p` run on another actor reads that field against p's
  ordinal (0, folded, for a package not in the actor's run: it can never be
  current); `GetCurrentAIPackage` maps the slot to its package type number
  (-1 none).
- **Script packages.** The source stage loads every package a loaded
  script, result script or package event names (`source::load`,
  `load_script_packages`). A package `AddScriptPackage` gives an actor and
  that is not in the actor's own list is an extra slot of its run, after
  its own, with `RunSlot::script_only` (serialised only when true): the
  schedule walk skips it; it runs only while a script holds it.

**Arrivals** (spec 5.9, gap M). The player moved (`MoveTo`, `MoveToMarker`,
`MoveToMarkerWithFade`) to a target placed on another built map:
`MF_ACTOR_ARRIVAL = map * 262144 + hex * 4 + elevation`, then
`load_map(map, 0)`. Every built map has a map script when the arrival
exists; its `map_enter_p_proc` reads the arrival first: when it is at least
0 and `arrival / 262144` is the map's own number, `override_map_start(x, y,
elevation, 0)` (hex `y * 200 + x`, from `(arrival / 4) mod 65536`, elevation
`arrival mod 4`); then it sets the arrival to -1 on any map, so a stale
arrival never moves the player. On the target's own map the move stays a
`move_to`.

**Presence moves** (spec 7.6, decision 5). An actor moved to another map
where it has a presence copy: its presence global takes the same packing
(`map * 262144 + hex * 4 + elevation`), and its object on the current map
hides (or, on the target's map, moves and shows at once). The actor's
program applies the global itself in `map_enter_p_proc` (before its group
state) and first in each tick: on another map it hides; on the target map
an instance not yet there moves onto the hex, shows itself and stores
`map * 262144 + 3` (elevation 3: settled); at map entry a settled
instance shows itself. An actor with no copy on the target's map stays
where it is (a counted fallback, gap P); so does an object that is no
critter (objects do not travel). A target on a map the layer does not
build is a counted fallback (gap M); a target or a subject known only at
run time keeps the old same-map move, counted.

**Presence rows** (spec 7.6, 2026-12-04; `transpile::packages` notes,
"Presence"; `codegen::packages`, `presence_rule`). An actor with copies (a
named actor on two or more maps, or one whose own reference is on no map of
the layer) has, on each `RunSlot::presence` and on `ActorRun::idle` (no slot
selected), one `SlotPresence` per map of `ActorRun::presence`: `here`,
`enter` (the hex an instance not yet shown takes at map entry), `arrive`
(the door it appears on while watched, off the home map) and `door` (where
it leaves by, off the slot's maps); both serialised only when not empty, so
an actor without copies keeps its exact IR and code. The door paths are
breadth-first over every `SimSlice::exits` entry (`packages::first_door`):
the first door on the shortest path, of its map's entries to the first map
on it the one nearest the instance's placed hex, ties to the lower hex.
Such an actor takes no hub exit place. Its program gets `pk_pick` (the
selection walk returning the slot ordinal; `pk_tick` calls it too), runs
the rule in `map_enter_p_proc` after its group state and after every
evaluation, and keeps `L_FLAGS` bits 64 (`HERE`, shown by the rule) and 128
(`LEAVING`, walking to the door in `L_GOAL`, local 7, within
`packages::DOOR_RADIUS` or after four walks it hides). An instance saved
with `LEAVING` still set (the player left the map before it reached its
door) counts as away at the next map entry: it arrives at its row's entry
hex instead of staying where its walk out stopped (2026-12-15; before, it
kept `HERE` and stood there, on Fallout 3's Citadel laboratory stairs'
exit hex, running no package). Order: a dead
instance stays as it lies; the shared dead global or a hiding group hides;
a presence move decides alone (shown on its map, hidden elsewhere: a group
state no longer shows an instance the move has hidden); then the rows. Its
`destroy_p_proc` sets the shared dead global whichever instance dies (a
reference with no slot included). Measured 2026-12-04 (logic-only builds):
Rivet City hub, Doctor Li's copy in the Science Lab shows when the player
enters it and her original on the Upper Deck is hidden then (engine
`has_trait(1, obj, 666)` probe; before, the reverse); 1 global more (2,403
to 2,404: a copy-only actor's dead global); 31 of the 78 copies moved, 29
of them onto their location's storey. Megaton hub: globals unchanged
(2,236). The three Fallout 3 storyline scenarios pass with 0 script
refusals.

**Groups of one** (spec 8.1). Every placed reference with no enable parent
that some script or condition runs `Enable`, `Disable`, `MarkForDelete` or
`GetDisabled` on (a placed reference, the linked reference of one, or the
running object: the references whose base runs the script) is its own
group, whatever its start state (before: only one that starts disabled
and that a script enables). Its global `MF_GRP_<reference>` starts at its
enabled state; it is applied by every map script's table (`start`,
`map_enter_p_proc`, `map_update_p_proc`) and by the calling program's
`grp_<n>` exactly as other groups are, so the state holds across maps and
saves and `GetDisabled` reads it from any script. A critter switched on its
own map also shows or hides at once. `MarkForDelete` lowers as a permanent
`Disable`. Run on the running object, the call takes the group of its own
reference (a critter's instance by its slot); a linked reference the slice
knows (of a placed reference, or one the running object's placements all
share) is resolved to it.

**Children with a state of their own** (2026-12-04). A child of a real
enable-parent group that some script or condition switches or reads on
its own (the same targets as above) also gets a group of one, its own
`MF_GRP_<reference>` (initially its enabled state), beside its membership
of its parent's group; a child nothing targets gets none. Its rules are
its memberships (`codegen::world`, `memberships`): its own group, and each
group it is a child of with the opposite flag. It is hidden when any rule
hides it: `hidden = (own == 0) or (parent == 0)`, with `parent != 0` for an
opposite child. Every place that applies a group to it uses that combined
rule: each map script's table row (`start`, `map_enter_p_proc`,
`map_update_p_proc`), the calling program's `grp_<n>` of either group, a
critter's own instance (`apply_self_groups`) and a critter switched on its
own map. `GetDisabled` of such a child reads the combined rule, and so does
`GetDisabled` of the running object of a critter program with several
placements, by slot. A reference in one group only keeps exactly the code
it had.

**Measured** (2026-12-04, storyline audit, blocker calls before and
after, Fallout 3 / New Vegas): `EvaluatePackage` 842 / 1,887 to 16 / 16;
`AddScriptPackage` 209 / 904 to 3 / 34; `RemoveScriptPackage` 49 / 96 to
2 / 2; `ResetAI` 8 / 347 to 0 / 0; `MoveTo` 741 / 982 to 255 / 211;
`MoveToMarkerWithFade` (New Vegas) 225 to 36; `Enable` 162 / 428 to
96 / 181; `Disable` 476 / 1,081 to 153 / 407; `MarkForDelete` 25 / 329 to
18 / 194; `GetDisabled` (scripts) 31 / 92 to 13 / 19, (conditions) 36 / 60
to 3 / 23; `GetIsCurrentPackage` (conditions) 376 / 0 to 0 / 0. With the
children's own states and the running object by slot: `Enable` 78 / 150,
`Disable` 60 / 154, `MarkForDelete` 0 / 51, `GetDisabled` (scripts) 1 / 3,
(conditions) 3 / 18; script blockers in all 9,066 / 20,554 to
6,905 / 14,813. What stays: calls in block types the lowering does not
run; a `MoveTo`, `Enable`, `Disable` or `GetDisabled` run on, or aimed at,
a reference known only at run time (a `ref` variable, the action
reference); a quest script's call with no reference; and, in the audit
only, a linked reference whose stand-in has none. On the Megaton hub (15
maps) the
layer gains 29 globals (2,040 to 2,069): 19 groups of one, 6 package
buses, 1 presence move and 3 quest variables that the newly compiled
script packages' event scripts read; no arrival (no player `MoveTo` there
targets a reference the hub places). The Rivet City hub gains 30 (2,181
to 2,211): 12 groups of one, 14 package buses, 1 presence move and 3
quest variables. Every program of both passes the stack model.

### 11.11 Runtime state: reputations, factions, perks, markers, spawns (2026-12-04)

The source keeps state on its records that Fallout 2 does not: New Vegas
reputations, the player's perks, faction membership a script changes,
faction hostility, map marker visibility. A middle pass
(`transpile::runtime_state`, after `actor_state`) gives each a campaign
global, **only for the records the module's scripts and conditions name**;
the lowering is `transpile::codegen::runtime`, which gets the first look at
every call (`call_value`, `call_stmt`) and passes on what it does not take.

**Globals** (`GlobalPurpose::Runtime`, `vault13.gam` kind `RT`, last in
allocation order so that every other global keeps its index):

| Global | Id | Value |
|---|---|---|
| `REP_<rep>_FAME`, `REP_<rep>_INFAMY` | `SimId(Global, rep, sub::FAME / INFAMY)` | points, 0 at start, never below 0 |
| `PERK_<perk>` | `SimId(Global, perk, sub::PERK)` | the player's rank of the perk |
| `MEMBER_<faction>` | `SimId(Global, faction, sub::PLAYER_MEMBER)` | the player's rank + 1, 0 not a member |
| `<actor>_IN_<faction>` | `SimId(Actor, base, sub::ACTOR_MEMBER + ordinal)` | the base's rank + 1; initially its record's |
| `HOSTILE_<faction>` | `SimId(Global, faction, sub::HOSTILITY)` | 0 as the records say, 1 the player's enemy, 2 the player's ally, 3 neutral (only the very aggressive attack) |
| `MARKER_<marker>` | `SimId(Global, marker, sub::MARKER)` | 0 hidden, 1 visible, 2 visible and travel; initially its `FNAM` flags |
| `<actor>_BARTER` | `SimId(Actor, base, sub::BARTER)` | 1 while a barter opened outside dialogue waits |
| `<actor>_AGGRESSION` | `SimId(Actor, base, sub::AGGRESSION)` | the aggression a script sets; initially the record's `AIDT` |

A faction's ordinal is its rank among the factions some script changes
membership of, in form order (`Module::runtime.factions`). `Module::runtime`
(`RuntimeState`, left out of the JSON when empty) also keeps each named
reputation's scale, the player's faction when a `SetEnemy`/`SetAlly` names
it, the level-1 resolution of each leveled actor list a spawn names, and the
flattened members of each form list a `GetEquipped` names. Real hubs:
Megaton 130 runtime globals (63 actor memberships, 4 player memberships, 11
hostility, 28 markers, 24 perks; 2,202 layer globals in all, 2,899 with the
base), Rivet City 142 (77, 4, 12, 27, 22; 2,357 layer globals).

**Sources** (`SimSource`, `source::load`): `reputations` (`REPU`: editor id,
`DATA` value), `map_markers` (references of the `MapMarker` static: `FNAM`
flags, cell), `leveled_actors` (`LVLN`, `LVLC` entries).

**Condition rows** (`cond::functions`, each a function of the signature
table with the same index). Each index was checked against the owner's own
plugins: the compiled script data holds opcode `0x1000 + index` beside the
name in the source (the "scripts" column), or, where no script calls it,
the parameter record types and compared values of its conditions:

| Index | Name | Checked by | Lowering |
|---:|---|---|---|
| 420, 421 | `GetObjectiveCompleted`, `GetObjectiveDisplayed` | scripts (both games' `QUST` parameter) | the objective global |
| 546 | `GetQuestCompleted` (`GetQC`) | scripts | the quest's completed bit |
| 573, 574, 575 | `GetReputation`, `GetReputationPct`, `GetReputationThreshold` | scripts, `REPU` parameter | reputation globals |
| 73 | `GetFactionRank` | `FACT` parameter, ranks compared | membership global, else the record's rank |
| 80 | `GetLevel` | scripts | `get_pc_stat(1)` for the player; 1 for a critter (fallback) |
| 157 | `GetOpenState` | scripts | `3 - 2 obj_is_open(obj)` (1 open, 3 closed) for a door, container or critter; any other reference (no object, or an activator, terminal or other scenery: the engine opens no scenery) reads and writes its open state global `OPEN_<ref>` (`runtime_state::open_state_global`, starts 3; 2026-12-05) |
| 230 | `GetInCellParam` | `CELL` parameter, run on a reference | `GetInCell` of the reference |
| 612 | `PlayerInRegion` | `REGN` parameter | fixed 0, reported |
| 365 | `IsChild` | scripts (Fallout 3), no parameter, 0/1 | fixed 0 |
| 471 | `GetDestructionStage` | scripts | fixed 0 |
| 610 | `GetCasinoWinningStage` | `CSNO` parameter | fixed 0, reported |
| 288 | `GetFriendHit` | scripts | fixed 0 |
| 159 | `GetSitting` | scripts | fixed 0, reported (gap F) |
| 438 | `GetIsCreatureType` | small integer parameter on the combat target | fixed 0, reported |
| 449 | `HasPerk` | was a fixed 0 | the perk global (player) |
| 492 | `GetMapMarkerVisible` | was a fixed 0 | the marker global |

Left unknown (no script calls them and their conditions do not tell them
apart): 117, 416. Named later (tier 2, below): 144, 430, 242, and the
missing row of 5.

**Lowerings.**
- **Reputations.** Axis 1 is fame, 0 infamy (the plugins' own scripts pair
  axis 1 with positive karma). `AddReputation` and `RemoveReputation` of
  amount 1 to 5 give `BUMPS` (1, 3, 5, 10, 20 points; the source's
  `fReputationBump*` settings are not in the plugin), a larger amount is
  points; the `Exact` forms and `SetReputation` take points. A side's level
  is how many of `THRESHOLDS` (0.25, 0.5, 0.75 of the reputation's value,
  at least 1 point; the source's `fReputationThreshold*` are not in the
  plugin) it reaches. `GetReputationPct` is points × 100 / value.
  `GetReputationThreshold rep kind` is 1 to 6 on the kind's axis, as the
  games' conditions compare it (kind 0 the neutral, mixed standing, 1 the
  good, 2 the bad, from the scripts' own comments): good `1 + f + max(0,
  f - i)`, bad the same with `i`, neutral `1 + 2 min(f, i)`, at most 6. The
  converter's rule.
- **Quests.** `CompleteQuest`: the completed bit set, the running bit
  cleared, displayed objectives completed (as a log entry's "complete
  quest"). `CompleteAllObjectives`: every displayed objective completed.
- **Perks.** The player's only: `AddPerk` adds a rank, `RemovePerk` clears,
  `HasPerk` is rank > 0; on another actor a reported fallback.
- **Factions.** `AddToFaction`, `SetFactionRank` (rank + 1) and
  `RemoveFromFaction` (0) write the membership of the player, the running
  actor, a placed reference's base or a linked reference's base;
  `GetInFaction` and `GetFactionRank` read it, else the record's
  membership (also of another placed actor, folded). A critter joining a
  faction with a team takes its team (`critter_add_trait(obj, 1, 6,
  team)`, spec 7.5). Build-time folding already leaves dynamic factions
  alone (`cond::fold`).
- **Hostility.** `SetEnemy` / `SetAlly` with the player's faction set the
  other faction's `HOSTILE` global to 1 / 2. `SetEnemy A B <A neutral> <B
  neutral>` with the other faction's flag set makes peace instead: 3
  (neutral). Every critter program of a
  member of that faction (by its record) checks it on its tick
  (`Gen::faction_hostile_tick`): a member hostile by its records attacks on
  sight unless the global is 2, or 3 with a recorded aggression below 2 (the
  very aggressive attack neutrals too), or its aggression global is 0; any other
  member attacks once it is 1 (or its aggression global is at least 2).
  `SetActorValue`/`ModActorValue Aggression` write the aggression global.
  Between two other factions: a reported fallback (Fallout 2's AI keeps no
  faction relations).
- **Equipment.** `GetEquipped item`: `critter_inven_obj(obj, 0/1/2)` (armour,
  right, left hand) and `obj_pid` against the item's PID, or any member of a
  form list (nested lists flattened), or any item of a leveled list's
  level-1 resolution.
- **Barter.** Inside a dialogue `gdialog_barter(0)` as before. Outside, on
  an actor of the module, the actor's barter global is set; the actor's
  `talk_p_proc` clears it and opens the barter screen right after the
  dialogue starts (Fallout 2 barters only from a dialogue).
- **Map markers.** `ShowMap marker [travel]` raises the marker global to 1
  (2 with travel), never lowers it, and, when the marker stands in a cell of
  the layer's maps and the layer is a hub (`LowerFacts::marker_areas`, from
  `sim`: the one `[Area NN]` the layer's `data/city.txt` adds to the
  install's), `mark_area_known(0, area, 1)`. `GetMapMarkerVisible` reads the
  global.
- **Spawns.** `PlaceAtMe base [count]` and `PlaceLeveledActorAtMe list`:
  `create_object_sid(pid, tile_num(obj), elevation(obj), sid)` per object
  (count at most 16), `sid` the actor's program row where the layer has
  one, else -1; a leveled actor list stands for its level-1 resolution
  (`items::resolve_leveled`'s rule), a leveled item list for the module's.
  A form with no PID in the layer is a reported fallback. As a value the
  object is spawned and 0 is read (a `ref` variable holds placed
  references only; reported).
- **Actor values.** SPECIAL: `set_critter_stat(dude_obj, stat, delta)`
  (`delta` the amount, or the amount less `get_critter_stat` for
  `SetActorValue`); skills: `critter_mod_skill(dude_obj, skill, delta)`
  when `delta > 0`; both change the player only (on a critter a reported
  fallback). Health and `Variable01` to `Variable10` keep their lowering;
  `GetActorValue` reads every one back. `RestoreActorValue` of a stat or
  a skill, and of the torso and brain conditions (which read 100), is
  folded; body-part conditions of the eyes, arms and legs are tier 2
  (below). Other AI values (Confidence, Assistance, SpeedMult, Fatigue,
  ...) stay reported fallbacks.
- **Object state.** `GetLocked` is `obj_is_locked`; `GetOpenState` above.

**Audit stand-ins** (`transpile::audit`): a perk, a reputation, the player's
faction (local id `0x01B2A4` of the first master in both games), a leveled
actor list, map markers (the marker reference stand-ins), and the uses the
generated block cannot spell (`RUNTIME_USES`).

**Results** (`audit-story`, 2026-12-04; before → after):

| | Fallout 3 | New Vegas |
|---|---|---|
| Script calls supported / given facts / fallback / dropped / unknown | 42.7 / 16.8 / 21.1 / 11.7 / 7.6 → 47.1 / 18.7 / 18.0 / 9.1 / 7.1 % | 43.6 / 11.3 / 19.6 / 14.1 / 11.5 → 49.8 / 12.2 / 17.5 / 11.6 / 8.9 % |
| Condition terms | 81.2 / 12.1 / 4.9 / 0.0 / 1.8 → 82.9 / 12.5 / 3.8 / 0.0 / 0.8 % | 86.7 / 3.9 / 2.4 / 0.0 / 7.0 → 93.0 / 4.1 / 2.4 / 0.0 / 0.6 % |

**Spawns read as a value** (fix, 2026-12-04). `PlaceAtMe` and
`PlaceLeveledActorAtMe` emit their spawn depth-neutrally (a temporary and
a branch, not `with_object`, which asserts statement depth), so the call
is stack-correct inside an expression: `set x to PlaceAtMe ...` pushes the
store's operands first. The audit's probe runner catches a panic per probe
(`audit::guarded_verdict`): the call gets an `unknown` verdict naming the
panic and the worker's other probes run on.

**Tier 2** (2026-12-04, contracts 11.11 continued):

| Function | Lowering |
|---|---|
| `X.Say t`, `X.SayTo target t` on another actor | the request's ordinal + 1 in X's say mailbox (`<actor>_SAY`, `SimId(Actor, base, sub::SAY)`, for the topics X's dialogue holds, `RuntimeState::says`); X's critter program clears it on its tick and floats the topic (`fl_<t>`, the INFO picked at run time) |
| `StopCombat` | `critter_stop_attacking(obj)` |
| `SetPlayerTeammate 1 / 0` | `party_add(obj)` / `party_remove(obj)` |
| `EquipItem item` | `wield_obj_critter(obj, item)` of the carried item, created and given first when missing |
| `UnequipItem item` | on the running critter: worn armour of that PID out of the inventory and back (`rm_obj_from_inven`, `add_obj_to_inven`), a weapon of it in a hand `inven_unwield`; on another actor a reported fallback (the word acts on the running critter only) |
| `RemoveAllTypedItems target retain unequip type` | every item of the form type (`runtime_state::TYPED_ITEM_SIGS`: 24 armour, 25 book, 26 clothing, 31 misc, 40 weapon, 41 ammo, 46 key, 47 aid) that the layer has a prototype for is checked by PID on the subject (`obj_is_carrying_obj_pid`); each carried stack moves whole to the target (`rm_mult_objs_from_inven`, `add_mult_objs_to_inven`), or is destroyed without one. No inventory walk: `inven_cmds` is in the sfall overlap (decision 6). Retain and unequip are not kept; a type code no Fallout 2 subtype holds, or one known only at run time, is a reported fallback (2026-12-15). Wave N+8: a call stores the subject and the target in the program variables `rti_from` and `rti_to` and calls `rti_<code>`, emitted once per program and type like the `grp_<n>` procedures, because the checks grow with the item table and the engine's load-time step budget is per program (FNV's quest program had crossed it) |
| `AddItemHealthPercent` | `AddItem` of the item and count (the condition is not kept) |
| `DamageActorValue` | Health `critter_damage(obj, n, 0)`; a body-part condition below |
| Body-part conditions 25 (eyes), 27/28 (arms), 29/30 (legs) | read: `critter_state(obj)` bit 0x40 / 0x10, 0x20 / 0x04, 0x08 → 0 crippled, 100 whole (also in conditions; the torso 26 stays 100); `SetActorValue` ≤ 0, `ModActorValue` and `DamageActorValue` of 100 or more cripple it (`critter_injure(obj, bit)`); a restore or raise is a reported fallback: Fallout 2 has no script word that heals a crippled limb (engine gap) |
| `GetInSameCell r` | both objects on the running map and `elevation` equal |
| `GetOffersServicesNow` | on the speaker: its record's `AIDT` services are not 0 (folded; hours not kept); else 1, reported |
| `Exists r` (scripts) | 1 for a reference of the plugin (folded); the condition row stays a fixed 1 (every condition term of the plugins names no reference) |
| `GetIsCreature` on the player | 0 (folded) |
| `GetInFaction` on the player, whose membership no script changes | 1 only for the player's own faction (folded; `RuntimeState::player_faction` is kept when such a read exists) |
| `GetUnconscious` (index 242, scripts paired 7/7) | the running critter's inactive bit (`SetUnconscious`); another actor 0, reported |
| `GetLocked` (index 5) | the condition row the signature had and the table lacked |
| `GetQR` | the alias of `GetQuestRunning` |
| `IgnoreCrime` | dropped with a report line: Fallout 2 has no crime system |
| 144 `GetTrespassWarningLevel`, 430 `IsActorTalkingThroughActivator` | named, fixed 0, reported: every term of 144 is in the guards' trespass topic, of 430 in intercom and radio lines (checked by the topics their INFOs belong to) |

`RewardKarma` stays the shadow global (gap K): the engine shows the
player's karma from the player sheet (`get_pc_stat(4)`, the character
screen), and no Fallout 2 script word writes it (its setter is internal).

Real hubs with tier 2: Megaton 135 runtime globals (5 say mailboxes),
Rivet City 149 (7).

**Results after tier 2** (`audit-story`; raw / gameplay-effective script
calls supported + given facts; condition terms supported + given facts):
Fallout 3 77.4 / 81.5 %, conditions 96.8 %; New Vegas 77.2 / 81.4 %,
conditions 97.4 %.

### 11.12 Item events: `OnEquip`, `OnUnequip`, `OnAdd` (2026-12-04)

**What the pinned engine offers.** No item procedure runs when an item
goes on, comes off or enters an inventory by any route: an item's script
gets `pickup_p_proc` for a pickup from the ground only, and
`HOOK_INVENWIELD` runs for `wield_obj_critter`, `inven_unwield`, AI and
the removal of an equipped item but not for the player's inventory
screen, where a player equips (SPEC-024b 6.19); `HOOK_INVENTORYMOVE` runs
before a drag's validity test, so it is no proof that the move happened.
So the lowering polls.

**The IR.** `Event::OnAdd { to }`, `Event::OnEquip { by }` and
`Event::OnUnequip { by }` carry the block's filter (`player` and
`playerref` are `RefExpr::Player`); `obscript::is_supported` takes all
three.

**Watched items** (`transpile::item_events`, the build's step
`build::items`): an item base (`ITEM_SIGS`: the item record signatures)
placed in the slice, or handed by the code built so far to an item
function (`items::ITEM_FUNCTIONS`: what `AddItem` gives, what
`GetItemCount` counts, ...), whose script has an `OnAdd`, `OnEquip` or
`OnUnequip` block. The step runs before the quests are built (so that the
quests the blocks name are built) and again after the script packages
(the items the quests' code names). `Module::item_scripts` maps each to
its script (left out when empty). A block filtered on another actor or
container than the player is not run: a build diagnostic, and the
watcher's dropped count, say so; the audit counts its calls dropped ("filtered on
another actor or container than the player").

**Globals** (purpose `Item`, `MF_ITEM_*`, after every other purpose, so a
layer gaining them keeps every other index): per watched item with
`OnEquip` or `OnUnequip` blocks `<ITEM>_EQUIPPED` (`SimId(Global, base,
item_events::sub::EQUIPPED)`), with `OnAdd` blocks `<ITEM>_COUNT`
(`sub::COUNT`); per variable of a watched script `<SCRIPT>_<VAR>`
(`numbering::derived::hoisted(script form, index)`), which the watcher and
a placed item's own program both use (`Ctx::hoisted`).

**The watcher** `mxitems` (`ProgramKey::ItemWatch`, kind `items`; its
stem sorts after every other, so a layer gaining it keeps every other
script row): a `[[global_scripts]]` row (`repeat = 6`, type 0, after the
dispatcher's) when a watched item has a PID and blocks to run. Its
`start` calls one procedure `it_<k>` per such item, in item order:

- `OnEquip`/`OnUnequip`: on = some `critter_inven_obj(dude_obj, 0..=2)`
  (the worn armour, the player's active hand: the engine reads no other
  hand of the player) is non-null with the item's PID; when on differs
  from `_EQUIPPED`, the global takes it, then the `OnEquip` blocks run
  (on) or the `OnUnequip` blocks (off);
- `OnAdd`: n = `obj_is_carrying_obj_pid(dude_obj, pid)`; when n differs
  from `_COUNT`, the global takes it, and when n rose the `OnAdd` blocks
  run: once per poll in which the count rose, whatever brought the item
  (a pickup, barter, a container, a script's `AddItem`, a debug spawn).

The state is stored before the blocks run. It is in campaign globals, so
a map change, a saved game loaded, or the watcher program loaded again
fires nothing again; a new game starts at 0, so an item the player starts
with or wearing fires once at the first poll. The blocks run with no
object of their own (`has_self` false: what reads the item itself takes
the usual fallback); their calls lower by the usual rules (reputations,
messages, quest stages and objectives). A placed watched item's object
program leaves the three blocks to the watcher. A layer with no watched
item gains no code, no global and no row.

**Results** (`audit-story`, from `out/audit-n2`): New Vegas
`GetReputation` 182 dropped to 0 of 202, `SetReputation` 124 to 0 of 255,
`ShowMessage` 147 to 109 of 1,005 (58 in `OnAdd` blocks filtered on
another container, 35 in `ScriptEffectStart`); script calls supported +
given facts 78.17 to 80.03 % (gameplay-effective 82.4 to 84.36 %);
Fallout 3 78.07 to 78.67 % (82.17 to 82.8 %); conditions unchanged
(97.75 %, 97.19 %). The logic-only Megaton and Rivet City hubs watch 38
and 37 items (`MF_ITEM_*`); in the pinned engine, the `OnAdd player` block
of a key given to the player in Megaton (`give_item`) completed its
quest objective once (`test-story`).

### 11.13 Fitting the engine's value stack (2026-12-04)

**The engine's limit.** A program has one value stack of 2048 bytes, six
a value: 341 values (SPEC-004 3.1). Its program variables stay on it for
the program's life; a host-initiated call adds the saved context triple
under the called procedure (3.6); a local call leaves the caller's
temporaries and expression values under the callee's frame. The engine's
on-load stack model (SPEC-017 8) checks each procedure alone, from its
own entry, so a chain of local calls whose frames together pass 341 loads
and then overflows when it runs.

**The rule** (`codegen::program`, `asm::ProgramAsm::stack_peak`). A
program fits when no procedure holds more than `MAX_FRAME_VALUES` (160)
values above its frame base and, for every procedure taken as an entry,
the program variables + `HOST_CALL_VALUES` (3) + its peak along its
deepest chain of local calls stays within `STACK_VALUES` (341). The peak
of a procedure is the larger of its own frame and, per local call, the
caller's temporaries and expression depth at the call plus the callee's
peak. A dispatching procedure called with a known choice (a failed
challenge's `say` of its failure topic's pick) counts only the procedures
that choice reaches (`Proc::call_via`, same code). A call cycle has no
peak and does not fit.

Every program is generated once, as before. One that does not fit is
generated again as **compact code** (`Gen::compact`), counted under
`codegen::COMPACT_REASON` (compiled, scripts section, owners the stems):

- every condition test frees the temporaries it took once its branch is
  taken (`Gen::free_test`), so a frame stops growing with the number of
  conditions one statement or one dialogue selection tests (a random
  group of many INFOs, a long `elseif` chain); a freed slot is zeroed
  when taken again;
- a challenge whose failure route can lead back to it (its shared failure
  topic picks it, directly or through other challenges: a cycle of
  `ch_<n>` → `say` → `ch_<n>`, which at run time fails again, the outcome
  being remembered, and calls deeper without end) says its failure line
  without a new roll (`say_f`, dispatching to the lines `i_<n>`), counted
  as a dialogue fallback.

A program that fits in plain code keeps its bytes. A program that still
does not fit, or fails for another reason (a table limit, locals outside
its slice), **falls back alone**: an empty program (`start` only) on its
row and stem (`codegen::fallback_program`), counted under
`codegen::FALLBACK_REASON` (dropped, scripts section), an error
diagnostic `ProgramFallback` naming it, and `LoweredPlan::fallbacks`,
which the `sim` stage lists in `sim-report.md` under "Warnings" and on
stderr. The rest of the layer is written; before, the first such program
stopped the lowering and the layer got no program at all.

**Results** (logic-only whole-world builds, `mojave-convert world`):
Fallout 3 2,070 programs compiled, 0 fallen back, 8,933 layer globals,
the engine's stack model passes 2,070 of 2,070 (8 programs break a
challenge cycle); New Vegas 2,431 compiled, 0 fallen back, 10,404 layer
globals, 2,431 of 2,431 pass (670 programs compact). The Megaton and Rivet
City hubs' programs are byte-identical to the generator's before this
rule.

### 11.14 Trigger volumes and follow-up lines (2026-12-05)

**Trigger volumes** (spec 5.7). The `sim` stage passes every `TriggerRef`
of the placement index (11.2) into the slice as a `PlacedObject` with
`marker: true` and `trigger: Some(radius)` (`radius` absent: 0, the hex
alone), its `group` and `linked_ref` as for a placed reference, and in
`LowerFacts` its `hidden` set to the source's initially disabled flag
(`SourceRef::initially_disabled`) and its base's script in
`base_scripts`. `PlacedObject::trigger: Option<u32>` is serialised only
when set, so a module without triggers keeps its JSON.

- `numbering::object_key` gives a trigger object
  `ProgramKey::Trigger(reference)` (kind `trigger`, prefix `mz`, sorting
  after every other stem so that a layer gaining one keeps every other
  script row) when its base's script has a trigger block
  (`numbering::is_trigger_event`: `OnTrigger`, `OnTriggerEnter`,
  `OnTriggerLeave`), unless it is `hidden` and no enable group has it as
  root or child (it never fires); else none.
- `lower_layer` attaches the program as `emit::map::ScriptSite::Spatial
  { hex, elevation, radius: codegen::trigger_reach(radius) }`, the
  covering radius plus one (capped at 201).
- The program's procedures: `start` (the init guard),
  `spatial_p_proc` (the mover is `source_obj`), `map_enter_p_proc` and
  `map_update_p_proc` (the movers looked for); its instance locals are
  the object system locals, the script's variables, then one "inside"
  flag per distinct mover filter. `Gen::own_references` counts the
  volume as the program's own reference, so `Disable`, `GetDisabled` and
  `MarkForDelete` on self use its group.
- **Elevation and timers** (2026-12-15): a mover is inside a volume only on
  the volume's elevation (before, the map-entry and map-update passes
  tested the hex distance alone, so a mover on another elevation of a
  multi-level map could set the inside flag and hide a later entry). A
  code box's `GameMode` reads `GetSecondsPassed` as the game time since its
  last run (`L_LAST_GM`, ten ticks a second) at each map update, and one
  second at map entry; before, every run counted one second, so a
  scripted countdown (a capture scene's grenade and white-out timers)
  took many map updates instead of its seconds.
- Counts (whole-world logic-only New Vegas build): 1,157 volumes, 999
  programs, 999 spatial records.

**Follow-up lines** (`TCFU`, spec 4.1, 4.4). `info_links` rows of kind
`follow_up` name INFOs (not topics). `SourceInfo::follow_up:
Vec<FormKey>` (INFO forms, in order; serialised only when not empty)
is read by `source::load`, which also loads each follow-up's topic;
`ir::Info::follow_ups: Vec<SimId>` (kind `info`) and
`ir::Node::follow_ups: Vec<SimId>` (only the follow-ups the speaker can
say) carry them, both serialised only when not empty. The dialogue
compiler lowers a follow-up's topic with the INFO that names it. In the
program, `i_<n>` of an INFO with follow-ups offers one option, label 1
(`[Continue]`), calling `fu_<n>`: `run_end`, then the first follow-up that
passes (`i_<m>` or `ch_<m>`), else INFO n's own options (none after a
goodbye). A line's end script that only assigns variables still runs
before its options (`codegen::dialogue::plain_assignments`).

**A follow-up that is also a greeting** (no change). 106 New Vegas INFOs
of the `GREETING` topic are some other INFO's follow-up (of 589 follow-up
targets; Fallout 3 has no `TCFU`). The source marks the relation only on
the line that names it: the follow-up's own record (its `DATA` flags,
its subrecords, its conditions) is that of any greeting, and the MIR
keeps no `PNAM` order that would show it never comes first. So the data
cannot tell a line that is only ever a follow-up from one also meant as a
greeting, and the greeting selection still takes both.

### 11.15 Scripted activations of objects (2026-12-05)

The source's rule: `X.Activate actor flag` runs X's `OnActivate` blocks
with `actor` as the action reference; an object's `Activate actor flag`
on itself outside its `OnActivate` blocks does its default action, unless
`flag` is 1, when its `OnActivate` blocks run. The default action of a
teleport door activated by the player takes the player through it.
`codegen::activation` holds the rules:

- **Mailboxes** (`actor_state`): a placed object (no critter, no marker)
  whose base's script has `OnActivate` blocks and that another script names
  as the subject of `Activate` (by reference or linked reference; quest
  scripts and stage result scripts count) gets an activation mailbox, as
  a critter does (`SimId(Ref, reference, actor_sub::AV + ACTIVATION_AV)`,
  purpose `ActorState`, `<REF>_ACTIVATION`). The activating code sets it
  to 1 (the player, or no actor named) or 2 (another actor). The object's
  program then has a timer (as for `GameMode`, every second while its map
  is loaded); on a tick, the own reference the running object stands for
  (by map, hex and elevation: objects do not move) with its mailbox set
  clears it and runs `act_p` with the player (1) or no actor (2).
- **`act_p`**: the `OnActivate` blocks again, the action reference read
  from an instance local after the script's variables (`Gen::act_local`,
  only in a program with `OnActivate` blocks and a mailbox or a flag-1
  self activation); an `Activate` there does the default action after the
  blocks.
- **On itself**: flag 1 stores the actor and calls `act_p`; flag 0 does
  the default action at once.
- **Door exits** (`Module::door_exits`, left out when empty): per teleport
  door some script activates (another script naming it, or its own script
  outside `OnActivate`), its exit grid hexes on its own map: the slice's
  `door_grids` (`SimSlice::door_grids`, from `map-sim.json`'s
  `ExitFact::grids`, 2026-12-05), else (an older slice) its own hex from
  the slice's exits. Before, the door's own hex was taken: the player was
  moved onto the door and no map transition followed (the Vault 101 cave
  door). The default action for the player is `move_to(dude_obj, grid,
  elevation)` onto the first: the engine checks exit grids on every
  placement of the player, so the map transition follows. A teleport door
  with no mailbox activated by the player from another script takes the
  player through at once when the current map is the door's. Any other
  default action (another actor, an object that is no teleport door) is
  not lowered (counted folded); any other activation of an object is
  `use_obj` as before.
- **Counts.** Source calls: Fallout 3 has 3 `Activate` calls on itself
  outside `OnActivate` in door scripts (1 with flag 1) and 18 in other
  object scripts (1 with flag 1), New Vegas 1 (flag 0) and 19 (1 with
  flag 1); New Vegas has 27 `X.Activate` calls naming a door. Before,
  each self call emitted nothing. Whole-world logic-only builds: New
  Vegas 2 object mailboxes and 2 programs with `act_p` (layer globals
  11,778 to 11,780); Fallout 3 8 programs with `act_p`, the Vault 101 cave
  door's among them. `audit-story` does not see the change (457 and 559
  `Activate` calls, classes unchanged): its probe puts each call in an
  actor's or a quest's script.

### 11.16 Marker distance, objective areas, holotapes, sitting, arrivals (2026-12-05)

Fixes found by the Fallout 3 act 2 scenarios (`fo3_act2_rivet_to_purity_*`),
each general:

- **Distance to a fixed place** (`codegen::places`, `Gen::fixed_place`).
  `GetDistance` to (or from) a reference that is no object of the written
  map (a marker, a placement with no PID) has no slot and read as far
  away. It now measures from the object's hex to the place's hex: on the
  place's map and elevation, the hex distance times that map's units per
  hex; else 1,000,000. Counted "GetDistance to a fixed place".
- **A displayed objective's targets mark their areas known**
  (`codegen::calls`, `mark_target_areas`). `LowerFacts::reference_areas`
  (whole-world layers only; `sim` fills it from `world-areas.json`, the
  lowest area naming a map owning it, and the placement index's own
  placements and markers) gives each reference's area;
  `SetObjectiveDisplayed q n 1` calls `mark_area_known(0, area, 1)` for
  each target of objective n with one, as the source's world map shows a
  displayed objective's target. Empty table: nothing marked. Only areas
  with a source map marker are in the table (2026-12-15): an area built for
  a child worldspace with none (a gated district, reached through a door)
  is never found on the world map, so an objective whose target stands
  there marks nothing; the area becomes known on arriving at one of its
  own exterior maps.
- **Holotapes run their INFO's result scripts** (`codegen::readers`). A
  voice note's program, when its document reader closes on its last page
  or takes a copy (result 1 or 2), runs the begin and end result scripts
  of the first INFO of the note's topic whose condition passes, the
  speaker's identity terms taken as true (a voice note has no speaker).
  A note item's prototype carries the use flag (`catalogue`, `NOTE`), as
  the engine offers Use only with it.
- **The sitting model** (`actor_state::sit_global`, `codegen::activation`).
  When some code reads `GetSitting`, every placed furniture reference
  (base `FURN`) whose script has an `OnActivate` block is in
  `Module::furniture`, and the layer gains `MF_RT_PLAYER_SITTING` (-1):
  the furniture's default action for the player (an `Activate` in its
  `OnActivate` blocks, or a scripted activation) stores its place, packed
  as an arrival is. `GetSitting` of the player reads 3 while the player
  stands within one hex of that seat on its map and elevation, else 0
  (walking away is standing up); another actor's reads 0 (gap F). A layer
  with no reader of `GetSitting` gains nothing. The gate's byte-identity
  conversions run no simulation stage (their layers hold no program), so
  they are unchanged (6,866 and 1,117 files, checked 2026-12-05).
- **The arrival check on map update** (`codegen::travel`, `programs`).
  The pinned engine moved no player from a map script's
  `map_enter_p_proc`: an arrival (a cross-map `MoveTo` of the player) left
  the player on the entrance. Every map script now applies the arrival in
  `map_enter_p_proc` and in `map_update_p_proc`, which the engine runs
  once the load has placed the player (`override_map_start` moves it);
  the arrival is cleared on any map as before.

### 11.17 Dialogue packages and `StartConversation` (2026-12-05)

`transpile::conversation` (a middle pass after `packages`) and
`codegen::conversation`. Before, a dialogue package (type 15) was a plain
wait and `StartConversation` was dropped.

- **Two kinds**, by the package's target. With the player, a force-greet
  (`Runner::Greet`): the actor walks to the player and opens its dialogue
  once per package start, on the package's topic (its pick, through the
  program variable `d_fg` that `talk_p_proc` reads before the greeting) or,
  with none, its greeting, with `dialogue_system_enter` (the engine opens
  it on the next tick, outside the program, and drops it in combat or with
  a dialogue open; no program runs while a reader is open); never in
  combat, never with the player on another elevation. A force-greet
  package with a location (a fixed hex or a reference, not the player or
  where the actor stands) sends the actor there first: while the greeting
  is idle and the actor stands on the place's map farther than its radius
  (at least one hex), it walks there and the greeting waits
  (`Gen::greet_place_first`, 2026-12-15; a guide's "greet the player at the
  map table"). There it waits for the player: the greeting starts only
  once the player has stood within `conversation::NEAR_HEXES` (2) on its
  elevation, where its approach stops, for `packages::GREET_DWELL` (30
  game ticks, three seconds; the idle conversation's time local holds the
  moment) (2026-12-15; before, it walked off to
  the player wherever the player was, and greeted with the lines its data
  keeps for an actor away from its location). A player who walks up to
  talk starts that dialogue within the dwell, and it is the greeting (the
  engine keeps a dialogue request made just before a dialogue opens, and
  would open it after that one: a greeting at once on arrival opened a
  second dialogue after the player's own, on New Vegas' Sunny Smiles). With another actor,
  a conversation (`Runner::Converse`): the speaker walks to the target
  until within two hexes, then the two say the conversation's lines in
  turn, one every 40 ticks.
- **The beats** (`Module::conversations`, per speaker base: its dialogue
  packages' first, then its script requests; `ir::Conversation`, `Beat`,
  `BeatLine`). The first beat is the opening topic's INFOs (the package's
  topic, else `GREETING`) said by the speaker; an INFO's next beat is said
  by the other party: its follow-ups (`TCFU`) when it has them, else the
  INFOs of its choice topics (`TCLT`); a goodbye INFO, or one with
  neither, ends it. Each line's condition is rewritten for its sayer: the
  terms run on the subject are the sayer's, those run on the target (the
  player in a dialogue condition) the other party's, the identity terms
  folded for each party by its record (a line false for its side is left
  out), and what remains is read in the speaker's program (the target is
  its placed reference). At most 48 beats (`MAX_BEATS`, counted).
- **Saying a line**: the first line of the beat whose condition passes;
  its responses float over the party saying it (`float_msg`), its begin
  and end result scripts run once, in order, in the speaker's program; no
  line passing ends the conversation. At the end the packages are
  evaluated again, so that the next package can be selected; the
  conversation does not start again until the runner selects another slot.
- **State**: two instance locals after the script's variables, only in a
  program whose actor has conversations: the state (`k * 1024 + step`,
  0 idle, -1 done) and the next line's game time. A change of slot clears a
  finished conversation and abandons a package conversation still
  approaching its target (step 0); one whose lines have begun runs to its
  end, as in the source, where a conversation's lines often change what its
  package's own condition reads (`reset_slot_conversation`).
- **Never across maps**: the speaker's program runs only on its map, and
  a conversation waits while the target's object is not on the current map
  or not on the speaker's elevation. A conversation the player does not
  watch still runs its result scripts while the speaker's map is loaded.
- **`StartConversation`** (`X.StartConversation target [topic]`, now
  compiled): each distinct (speaker, target, topic) a script names is a
  request of the speaker's (the speaker a placed reference's base, or the
  running actor's own base: an object script's actors, an INFO result's one
  speaker); the speaker's mailbox `MF_RT_<ACTOR>_CONV` (the request's
  ordinal + 1, `conversation::mailbox_global`) carries it; the speaker's
  `critter_p_proc` reads and clears it and runs the conversation (a
  force-greet when the target is the player) whatever package runs.
- **Falls back** (a diagnostic, the slot waits or the call is dropped): a
  dialogue package with no target, an actor target the slice does not
  place, or no line its speaker can say first; a `StartConversation` whose
  speaker or target the lowering cannot name, or whose request has no
  conversation.
- **Elevations** (2026-12-16): a walk stays on the actor's elevation. When an
  actor's run anchors places on more than one elevation of one map (fixed
  hexes, or references that never move), a travel or guard to such a place
  first checks the actor's elevation: on another one the actor is moved to
  the place (`move_to`, as a hub exit's arrival), on the same one it walks
  as before, and its completion also needs the place's elevation. An actor
  whose places on a map share one elevation gets the same code as before.
- **Completion** (2026-12-15): a dialogue package whose package has an End
  event completes, as a travel does: a force-greet when its dialogue
  closes, a conversation with another actor when its last line is said
  (or no line passes). The package's done flag is set and its End event
  runs once (`package_conversation_completed`), so the runner moves on to
  the next package instead of greeting again, and the End script's hand-off
  (often a variable of the listener's that its next greeting reads) happens.
  A talk the player starts while a force-greet is selected and has not
  opened yet (the actor idle or walking up) is that force-greet's dialogue:
  it opens on the package's topic and completes the same way
  (`talk_completes_force_greet`). A conversation a script asked for
  (`StartConversation`) has no package and completes nothing.
- **Presence** (`packages::pinned`, 2026-12-15): a dialogue package keeps
  its actor present like any other placed package: at the package's
  location, or, with none, on the maps where its target reference (not the
  player) is placed.
- A layer with no dialogue package and no `StartConversation` gains no
  code, no local and no global.

- **Completion, Wave N+7 (2026-12-20).**
  - An `OnPackageDone` block runs right after the package's End event
    when the package completes, never when another package replaces it.
  - A once-per-day package (general flag `0x400`) completes the same
    way, with or without an End event. It stores the game day + 1 in
    `<ACTOR>_DAY<slot>`, and selection skips the slot while that holds
    today's day + 1; its change event runs.
- **Talking activators** (Wave N+7). A conversation target that is not an
  actor (an intercom) answers as the one actor scripts give it with
  `SetTalkingActivatorActor`.
- **Stuck walks** (Wave N+8, `stuck_step` in `codegen::packages`). A walk
  to a fixed place whose package must complete, that stands on one hex
  outside the place's radius for 50 ticks (five seconds), is moved there
  and completes. A converted room's one-hex aisle with a critter in it
  (often the player) leaves the engine no route, where the source's actor
  would have walked round. A walk with a route never triggers it; walks
  that do not complete, patrols and moving targets keep the plain walk.
- **Line choice by quest** (Wave N+8). A scripted conversation's beat
  checks its lines as the player's dialogue checks a topic (§4.1): higher
  quest priority first, and each line only while its quest runs. Before,
  the first line whose own condition passed was said, so a shared goodbye
  line of another running quest could take the place of the one that
  advances the scene.

### 11.18 Endgame slides (`transpile::ending`, 2026-12-15)

The source's ending scripts become the engine's endgame slideshow
(`endgame_slideshow`, `data/endgame.txt`, SPEC-018 §4.6). The rules are found
from the scripts, never from quest, topic or form ids.

- **Narrated chain.** A `SayToDone <topic>` block that `SayTo`s further
  topics links them. A `SwapTexture` whose last string argument is under
  `interface\endgame\` names a slide picture: in the block, before the
  `SayTo` it leads to, or in a line's own result script (which wins). A
  chain starts at a `SayToDone` key that no block leads to, and only if its
  walk shows a picture. Each topic of the walk (each once, in walk order)
  is a **slot**. Its lines are the topic's INFOs in topic order, and a line
  without a picture shows the placeholder still.
- **Its start.** A `SayTo` (or `Say`) of the start topic, on a placed
  reference or on self, lowers to this sequence. For each slot, the
  1-based index of the first line whose condition holds goes into the
  slot's global `END_<topic>`, or 0 if none holds. The condition is the one
  the speaker's dialogue keeps, folded for that speaker; a line folded away
  is never picked. Then `endgame_slideshow` runs. The chain is not floated.
- **Video sequence.** Each distinct `PlayBink "<file>"` in a block that also
  calls `ExitGame` gets a flag global
  `END_<file stem>`, in first-play order over the scripts. The call sets the
  flag to 1. A video played elsewhere (a mid-game time skip) is no slide and
  is dropped. `ExitGame` lowers to `endgame_slideshow` when the module has a
  video, and is dropped otherwise.
- **`data/endgame.txt`.** It has one row per slide in show order: each
  chain's slots and lines, then the videos. A row is
  `<global index>, <value>, ends<NNN>, endn<NNN>`.
  - The art stems number the distinct pictures and videos from 1: the same
    picture gives the same stem, and the placeholder takes one stem of its
    own.
  - The narration stems number the slides.
  - The file is not written when no script shows a slide.
- **Subtitles.** `text/english/cuts/endn<NNN>.txt` holds one `n:text` line
  per response of a narrated line. Stage directions (`{...}`) are left out
  and spaces folded. Videos have none.
- **Art manifest.** `sim` writes `cache/sim/endgame-slides.json` under
  `--out`: `{"slides": [...]}` with `stem`, `narration`, `source_texture`
  (`textures/<picture>.dds`) or `source_video` (`Video/<file>`), an empty
  `voice_files`, `pan` 0, and `info` (the line's form). The art command
  reads it, as do Lane B's `world::slides` builders. That command has the
  install, so it resolves a line's voice files there. Without slides the
  file is removed.

### 11.19 The new-game hand-off (`quest::new_game_openings`, 2026-12-15)

A source game can start its opening from its own new-game code, which is
not in the data. New Vegas plays an intro quest whose last stage sets the
opening quest's stage 0. The converted game starts on the layer's start
map and never plays that intro, so the opening would never begin.

- **An intro** is a quest that is not start enabled and that only its own
  code starts with `StartQuest`, `SetStage` or a log entry's next quest.
  Its own code is its quest script, its stage scripts, its INFOs'
  result scripts, and the event scripts of packages whose conditions need
  it. A package needs a quest when one of its `All` terms is
  `GetQuestRunning <q> == 1`, or a `GetStage <q>` comparison that stage 0
  fails.
- **An opening** is a start-enabled quest with a stage 0 that something
  sets with `SetStage <q> 0`, where every such setter is the code of an
  intro other than itself.
- At a new game, the quest dispatcher `mfquest` sets each opening's
  stage 0 once, in its first `start`. The stage's done bit guards it, so
  a reload does not run it again. A stage 0 that code outside every
  quest sets, or that nothing sets, is left alone, as in the source.
- **A quest only its own code starts** (2026-12-16): a quest that is not
  start enabled, has a stage 0 that its own code sets, and that nothing
  else starts from nothing (`StartQuest`, `SetStage <q> 0` or a log
  entry's next quest; code outside it may set its later stages, which
  needs it running). Its code can only run once the source's new-game
  code has started it. When no opening above lists it among its setters,
  the dispatcher sets its own stage 0 in the same way, but only when the
  game starts on the layer's start map (`LowerFacts::start_map`, a
  whole-world layer's plan `start`; the current map is read with
  `cur_map_index`). Such a stage 0 may move the player, and a run that
  starts on another map is a later point of the campaign (the act
  scenarios). A layer with no known start map sets it on any map.
- The rule is found from the data alone, with no quest ids in code. On
  the 2026-12-15 builds it picks one quest in New Vegas (the character
  creation quest) and none in Fallout 3. With the 2026-12-16 addition it
  also picks Fallout 3's birth quest; New Vegas's intro is not picked,
  since its opening follows from it.
- The intro's own effects, such as its cinematic and its stage scripts,
  are not replayed.

### 11.20 Character creation's menus (`transpile::chargen`, 2026-12-15)

Owner decision, 2026-12-15: a source campaign's character creation
menus open the engine's own character editor. The engine word is
`0x830B` `mod_character_editor(mode)` (SPEC-024a Revision 9, engine
`9f44336`). It is in the set with manifest scripting on, which every
converted layer has.

- **The calls.** `GetPlayerName`, `ShowRaceMenu`,
  `ShowLoveTesterMenuParams`, `SetTagSkills`, `ShowTraitMenu` and
  `ShowTraitSelectMenu` (and Fallout 3's S.P.E.C.I.A.L. book,
  `ShowSPECIALBookMenu`, Wave N+7) each lower to `mod_character_editor(0)`, the
  editor on the player's sheet. The selection screen's premade can be
  adjusted there, as the new game's Modify does.
  - The program waits until the editor closes.
  - A result of 1 (Done) sets the converter global `MF_ACTOR_CHARGEN_DONE`.
  - While that global is set, every later menu call does nothing. One
    editor therefore stands for the source's sequence of menus.
  - Cancel (0) and a refused open (-1) leave the global unset, so the next
    menu call opens the editor again.
  - The global exists only when some code calls one of the menus.
- **The race and sex menu's block.** `MenuMode 1036` (the source engine's
  code for the menu `ShowRaceMenu` opens) runs with the `GameMode` blocks,
  as a message box's `MenuMode 1001` does. The editor word waits, so the
  block runs on the program's next tick, after the editor closes. The
  menu codes of the other character creation menus are not used by any
  block in the converted games, so they stay unsupported.
- **Known limit.** A later call to re-edit the character finds
  `MF_ACTOR_CHARGEN_DONE` set and does nothing. In New Vegas this is Doc
  Mitchell's offer after the opening, `VCG04ActivatorScript`.

### 11.21 In the furniture (`codegen::calls`, 2026-12-15)

`ref.IsCurrentFurnitureRef seat` reads the sitting model (11.16): 1 while
both objects exist on the current map, on the same elevation, within one
hex of each other (`tile_distance_objs`), else 0. Using furniture walks
the player beside it, so a played run that uses a seat is in it; walking
away is standing up. It holds for any actor, not only the player (an
actor standing at its chair by a package counts as seated). A seat that
is no reference reads 0 (counted fallback). The condition form (function
162) is not lowered yet: the two terms that name furniture read their
fixed value as before.

## 12. Target B: painted backdrops, extended rows, districts (Pass 2.75)

Engine pin: `c35b55c` (Engine Wave 2B-2b, 2026-12-02: the data-driven
terminal and document reader modal, words 0x8320 to 0x8322 and
`[[readers]]` rows, 11.9; with Wave 2B-2a, Ogg Vorbis streaming and
talking-head voice and lip sync). Before it `92c24dc` (Engine Wave 2B.1,
2026-12-01: autoplay elevation reset, cross-visit exit memory, town-map
entrance cycling, manifest script dialogue messages, word 0x830A; no change to `vault-formats` or
`vault-vm` since `a6d8d5c`, Engine Wave 2A.5: the under-floor colour plane,
plane bit 3, and picking through faded backdrop pixels; and the town-map
markers reacting over their whole filled triangle). The engine's own description of the
files is in its checkout: `docs/prerendered-backdrop-cutaway.md`,
`docs/extended-art-namespaces.md`, SPEC-022 section 3.17, SPEC-007 sections
2.1.1 and 2.1.2, SPEC-024a section 2.4, and the modules
`vault_formats::{backdrop, tile_remap, fid, mod_manifest}`. Where a brief and
the spec differ, the spec is right.

**Target A** is everything before this section: floor tiles, wall strips,
scenery objects. It stays the default, and with no Target B key set every
output byte is what it was (the gate's two baselines).

**Target B** (`render_target = "backdrop"`): each elevation's ground, static
architecture and non-interactive props are one painted image with a hex
depth and a fade bit per pixel, shipped as `maps/<map>.bkd` and
`maps/<map>/e<E>/<CX>_<CY>.bkc`. Doors, containers, terminals, items and
critters stay map objects.

### 12.1 Planes (the shape every crate exchanges)

All in **map screen space** (section 9: `HexGrid::default()`, origin zero),
row-major, one entry per pixel:

- `colour: Vec<u8>`: palette index; 0 = nothing painted here.
- `depth: Vec<u16>`: 0 = floor (drawn under every object); `hex + 1`
  (1..=40000) = upright geometry standing on `hex`, drawn after the objects
  of that hex and before those of later hexes. A wall's pixels carry the
  hex of its own blocker, which no critter can stand on.
- `fade: Vec<u8>`: 0 or 1; meaningful only where depth >= 1.

### 12.2 Seams

```rust
// map-slicer: SlicerConfig::backdrop: Option<BackdropConfig>; None = Target A.
pub struct BackdropConfig {
    pub ceiling_cut_z: Option<f32>, // source units above the storey floor; geometry above is clipped
    pub fade: bool,
    pub fade_kerb_z: f32,           // upright geometry taller than this over/near walkable ground fades
    pub lighting: Lighting,         // ambient_lift, shadow_floor, floor_calm (foundry-render)
    pub interactive: BTreeSet<String>, // stay objects (the builder's interactive and hidden sets)
    pub interactive_kinds: Vec<String>, // ["TERM"]
    pub floor_z: Option<f32>,       // the floor the cut is measured from; None: each reference's ground
    pub dither_strength: f32,
}
pub struct BackdropStatics {
    pub origin: [i32; 2], pub width: u32, pub height: u32,
    pub colour: Vec<u8>, pub depth: Vec<u16>, pub fade: Vec<u8>,
    pub wall_hexes: Vec<i32>,       // sorted: hexes where painted upright geometry blocks movement and sight
    pub stats: BackdropStats,
}
// Sliced::backdrop: Option<BackdropStatics>. In this mode Sliced::art and
// Sliced::placements hold only the interactive roles (Door, Container, Item
// and any reference in the interactive set); no WallStrip, Scenery strip,
// landmark piece or FloorPiece is produced. Walking surfaces that Target A
// places as FloorPiece are painted with depth 0.

// map-terrain: the ground as one image instead of a tile library.
pub struct GroundImage { pub origin: [i32; 2], pub width: u32, pub height: u32, pub indexed: Vec<u8> }
pub fn build_ground_image(/* as build_ground */) -> Result<GroundImage, TerrainError>;

// map-builder: BuildOptions (and the layer's per-elevation options) gain
//   backdrop: Option<BackdropBuild { wall_hexes: Vec<i32> }>
// With it: every floor square is blank (tile 1), no tile library is shipped
// for the map, each wall hex gets one wall-category blocker object sharing a
// single placeholder art entry, and Built reports the blocker PID(s).

// backdrop (new crate): compose and write.
pub struct ElevationInput<'a> {
    pub elevation: u8,
    pub ground: Option<&'a Planes>,   // depth 0 everywhere
    pub statics: Option<&'a Planes>,  // over the ground
    pub lower: Option<&'a Planes>,    // the finished elevation below, for context where nothing is painted
}
pub fn compose_and_write(layer: &mut emit::ModLayer, map_stem: &str, palette_file: &[u8],
                         elevations: &[ElevationInput], options: &Options) -> Result<Report, Error>;

// emit: writers (round-trip through vault_formats at the pin).
emit::backdrop::write(layer, map_stem, chunk_size, palette_file, &[ElevationPlanes]) -> BackdropStats
emit::tile_remap::bytes(&[(u16, u32)]);  ModLayer::{register_art, register_proto, add_tile_remap}
emit::art_fid(category, row) -> canonical plain (< 4096) or extended identifier
```

Suppression is `Walls` on every painted elevation: the blockers keep every
world role and are never drawn.

`map_builder::verify_layer` reads `maps/<map>.bkd` back with
`vault_formats::backdrop::BackdropIndex::parse` and every
`maps/<map>/e<E>/<CX>_<CY>.bkc` with `BackdropChunk::parse` against its
map's index (plane bit 3 included: `Planes::under`, `BackdropChunk::under`
at the pin); any other file of an unknown kind is still refused.
`emit::backdrop` keeps no decoder of its own: it builds the engine's
`BackdropIndex` and `BackdropChunk` (the under-floor plane in
`BackdropChunk::under`), frames them with the engine's `to_bytes`,
compresses with its own zlib encoder (`chunk_bytes`) and reads every file
back with the engine's `parse` before it enters the layer.

### 12.3 Districts

A layer `[[maps]]` entry may carry `[[maps.districts]]`: two or more maps
built from the same slice, each owning a region of the source's ground
plane. A walkable hex belongs to exactly one district. Geometry outside a
district's region is painted for a margin as context and is not walkable.
Where walkable ground crosses a boundary, both sides get exit grids that
lead to the matching hexes of the other map, set back to a safe hex.
`split = "auto:N"` finds the cuts; `polygon = [[x, y], ...]` (source units,
before `world_yaw_deg`) states them.

A district map's `MapEntry` in the placement index (11.2) carries
`district = { split, index, of }` (left out for a map that is not one): the
split's name (the source map's stem), the district's index from 0 and the
number of districts. The references of a split source are listed only on
the district whose region holds their position: `unplaced`, markers and
`triggers` of a district name only its own, and the outside markers go on
district 0. The builder's `DistrictBuild::exclusive` is every reference a
quest or script names, every enable parent and child and both ends of a
linked reference.

### 12.4 As built (the map stage, 2026-11-27)

`mojave_convert::backdrop_stage` is the glue; `layer.rs` and `map.rs` call
it. Per map whose effective target is `backdrop` (`Inputs::backdrop`):

1. **Plan.** `layer::apply_backdrop` (after `plan`, so on every map of a
   layer) and `map::apply_backdrop` (the one-map path, also run by
   `estimate`) set `SlicerConfig::backdrop` on every elevation run:
   `interactive` = `BuildOptions::interactive` ∪ `BuildOptions::hidden`
   (computed before slicing, by `apply_declutter` and
   `apply_enable_groups`); `floor_z` = the storey floor indoors, `None`
   outdoors (the reference's own ground: the terrain under it on the ground
   level, its origin on a level above, whose decks stand at many heights).
   Target A's floor-tile lower-level context (`ContextPlan`) is turned off;
   the composer's `lower` replaces it.
2. **Slice** as Target A (same renderer cache, same budget carry).
3. **Ground.** `map_terrain::build_ground_image` (land on an exterior's
   ground level, `build_ground_image_from` a blank land elsewhere) with the
   slicer's overlays and Target A's tone; every square is
   `BLANK_SQUARE` and no tile library is built (`Run::ground` stays
   `None`).
4. **Build.** Each elevation's `ElevationInput::backdrop` (or
   `BuildOptions::backdrop`) is `BackdropBuild { wall_hexes }` from
   `Sliced::backdrop`; with `clean_descriptions`,
   `BuildOptions::display_names` holds the base record's `FULL` of every
   placed reference.
5. **Compose** (`backdrop_stage::compose`, after the build, before the
   layer is written): elevations lowest first; with `lower_level_dim` above
   0 each one's `lower` is the finished planes of the nearest painted
   elevation below; then `backdrop::compose_and_write(layer, stem,
   color.pal of the Fallout 2 install, ..)`. A district first clears every
   pixel whose hex (an upright pixel's `depth - 1`, a floor pixel's
   `pick_hex`) is outside its `district_masks(..).context`.
6. **Report.** `map-report.md` gains `## Target B`: the settings, the
   slicer's `BackdropStats` per elevation, the walkable hexes inside the
   camera box per elevation, the builder's `BackdropReport`, the district
   lines and seams, and `backdrop::Report::to_markdown`. The previews
   (`gallery/map-<stem>[-e<E>].png`) are `backdrop_stage::preview`.

**Districts** (`layer::plan_districts`): the whole source is planned once
(`plan_exterior_with`, its fitted window); the walkable masks of its runs
(`SlicerConfig::landmark_walkers`) become `WalkSamples`; `plan_split` at
the map's own projection and yaw; one `MapRun` per district from
`map::scene_in` with the district's window (no view fit, no entrance
check, no clipped-door check), the whole source's `LevelSplit`, the
district's stem and entrance (its own `entrance`, else the slice's when the
district owns it), `BuildOptions::district = Some(plan.build(k))` with
`exclusive`; the whole source's stairs through `assign_stairs`. People are
kept by `DistrictSplit::owner_of` their position. A district on the
one-map path is refused (a layer file is needed).

**Interaction (2026-11-27).** Every interactive reference of a painted map
is a clickable object with its art, its script and an approach:

1. *The set.* `layer::apply_backdrop` and `map::apply_backdrop` widen
   `BuildOptions::interactive` with `backdrop_stage::interaction`: every
   reference whose base kind is in `INTERACTIVE_KINDS` (`DOOR CONT TERM
   NPC_ CREA` and the item kinds of 11.2), and every `ACTI TACT FURN` with
   a base script or already named; the slicer's `interactive` is that set
   with the hidden one, so none of them is painted.
2. *Prototype flags.* `BuildOptions::interaction = Some(Interaction {
   usable, talk })` (default `None`: no prototype changes): a scenery
   placement in `usable` (terminals, the scripted or named `ACTI TACT
   FURN`) gets the use flag `0x800` (`emit::proto::with_use`), a critter
   in `talk` (`backdrop_stage::talkers`: every placed person, not a
   creature) the talk flag `0x4000` (`with_talk`). The engine offers Use
   on scenery and Talk on a critter only with them; without them a click
   looks at a terminal and opens the steal screen on a person. The flag
   is part of the prototype keys (`ProtoKey`, `CritterKey`).
   *Both targets (2026-12-01).* The flags are not Target B only: on a
   map of the tile target (Target A) `layer::apply_backdrop` and
   `map::apply_backdrop` set the same `Interaction` with
   `backdrop_stage::prototype_flags` (the `usable` half of
   `backdrop_stage::interaction`, the same decision), and the build
   fills `talk` with `talkers` as on Target B. Target A takes nothing
   else of this list: `BuildOptions::interactive` is not widened, and
   there are no wall blockers to skip, no approaches opened, no pick
   clearance and no interaction check. A usable reference the slicer
   does not place as a scenery object on Target A (laid flat on the
   ground, cut into wall strips) has no prototype to carry the flag.
   The map stage key is `map-9` and the layer key `layer-3` from this
   change (`map-10` and `layer-4` since the catalogue's sim items, 9.6).
3. *Wall blockers* (`plan.rs`): no blocker on the hex of a container,
   item, door or interactive scenery (`BackdropReport::skipped_on_objects`).
   After the walk verdicts, every such object and door needs a walkable
   neighbour in its elevation's largest walkable component;
   `plan::open_approaches` opens the shortest way to it through wall hexes
   nothing else blocks (a furniture footprint keeps its hexes): first
   through ones whose ground walks once the blocker goes (at most 8
   hexes), then through any on the grid (at most 3). A reference reached
   on a lower elevation is not a target again (a storey's copy of the one
   below). `opened_for_approach` counts the hexes; `unreachable` lists
   what is left, less what the layer's start reaches through links.
4. *Pick clearance* (`backdrop_stage::clear_picks`, before `compose`;
   kept at Engine Wave 2A.5, see the note after this list):
   the objects as written (`map_builder::drawn::drawn_objects`: each
   object's frame placed as the engine places it) over the elevation's
   painted statics; a pixel the engine's pick test counts as covering one
   of the objects (`covers`: a group at or past its hex, any group over a
   flat object) whose group stands level with or behind it on screen
   (`LEVEL_PIXELS`: its hex centre at most 6 pixels nearer the camera) is
   lowered to group `hex - 1` (depth 0 under a flat object). A group in
   front keeps its depth.
5. *The check* (`backdrop_stage::check_picks`, `InteractionReport`), in
   `map-report.md` under each painted map: the clearance counts, the
   blocker counts, the objects at least half hidden by geometry in front
   (with how many covering pixels fade: since Engine Wave 2A.5 the engine
   picks through a faded pixel while it is faded around the player,
   SPEC-022 3.17.7 revision 6), and
   `**interaction check: N problems**`: objects without a drawn pixel,
   unreachable ones, and slicer placements the written map does not hold.
   The stage prints a warning with the count and does not fail: some
   objects stand where the source puts them out of reach (a dumpster
   against a fence, an item on a high shelf), and the list is the place
   to look.

**Pick clearance at Engine Wave 2A.5.** Revision 6 of SPEC-022 3.17.7 lets
a backdrop pixel cover nothing only where the refresh fades it (the player's
mask with a weight other than 0, the cursor rule, the roof peek); everywhere
else, a pixel of a group at or past an object's hex still covers it. The
pixels `clear_picks` lowers are those of an object's own shelf, wall or
counter standing level with or behind it: they cover it whether the player is
near or not, so the pass is kept unchanged. What the engine change relieves
is the other case, geometry in front: inside the fade circle such an object
is now clickable, which `check_picks` reports.

`mojave-convert probe picks --f2 DIR LAYER MAP [--json] [--from HEX]`
prints each object of a written map as the pick test sees it (covered and
faded pixels, blockers around it, a reached neighbour, a pixel to click,
hexes to stand on, a route from `--from`); `scripts/tb/interact.py` uses
it (`docs/running.md`, "Target B and districts").

**Under-floor tiles (2026-11-27, `[backdrop] under_floor`, default on;
since the pin moved to Engine Wave 2A.5 only with `underfloor_plane =
false`, `target_b::Backdrop::fade_floor_tiles`).**
The slicer paints the floor-only plane (`BackdropConfig::under_floor`,
`BackdropStatics::under_floor`). In the ground pass, right after the
elevation's ground image, `backdrop_stage::fade_floor` cuts the floor under
the statics' fade plane into tiles (`map_terrain::build_fade_floor`, layers
the ground image then the floor-only plane, no `visible` plane; a district
first drops the fade pixels outside its context mask), with `library_cap`
the run's tile share plus what earlier runs left (`tile_carry`); what it
does not use passes on. `FadeFloor::library_with_blank(BLANK_SQUARE)` and
`UnderFloor::from_ground` give `BackdropBuild::under_floor`. The fade
plane is the statics' (taken before the build; the pick clearance only
ever clears fade bits). `map-report.md` gets `elevation e: fade floor: ..`
(`FadeFloorReport::to_line`) and the builder's `under-floor tiles: ..`
line. The one-map path does the same with the terrain options' cap.

**Local floor (`[backdrop] local_floor_cut`, default on).** Each painted
elevation's `BackdropConfig::floor_field` is
`FloorField::from_triangles(&triangles, 64.0).with_fallback(..)`
(`backdrop_stage::floor_field`): the triangles of an exterior level
(`ExteriorLevel::triangles`), of an interior storey
(`InteriorBuild::triangles`, else those inside its band), else every
triangle of the cells, all in the scene's turned space; the fallback is
the band's floor (`Terrain::Blank`'s height). On an exterior's ground
level (`Terrain::Land`) the field is `backdrop_stage::ground_field`
instead: the navmesh's height within `GROUND_FIELD_REACH` (64 units) of
its triangles, the terrain (the map's sampler) everywhere else, over the
window and a margin, no fallback; a field filled by the navmesh's reach
alone carried deck and rim heights out over the ground and raised the cut
there.

**Lower-level tone.** `backdrop_stage::options` passes
`lower_level_ceiling`, `lower_level_contrast` and `lower_level_cool` (new,
0 to 1, default 0) as `backdrop::Options::{lower_ceiling, lower_contrast,
lower_cool}`; `compose` builds its context table with
`lower_table_with(&palette, &LowerTone::of(&options))`, the writer's
table. `lower_level_ceiling` must be above 0.

**Routes (`[routes] coherent_routes`).** `layer::apply_routes` runs in
`plan` after `apply_backdrop`, per map with the key on (either target):
`RouteInput` with each elevation's walkable mask (the run's
`landmark_walkers`, else its open hexes), the plan's stairs, the entrance
(`entrance_near` at the entrance elevation), destinations (named people
not starting disabled, teleport doors, terminals, containers that are
locked, owned, scripted or named by a quest or script, and the other
interactive or scripted references a quest or script names) and
`occupied` (every reference of an interactive kind). A reference's
elevation is `layer::reference_elevation` (indoors the storey whose floor
is nearest under it, on a split exterior the highest level run that
holds it). The plan becomes `BuildOptions::routes`; each painted run gets
`BackdropConfig::routes = RouteTone` (`backdrop_stage::route_tone`: the
plan's corridor there, `route_floor_lift`, `off_route_calm`,
`clearance_cut_z`, thresholds the door hexes and the landings of the
canonical and foreign stairs) and the ground image the same numbers
through `build_ground_image_routed` (`GroundRoute`). `map-report.md`
gets the `[routes]` line, `RoutePlan::to_markdown` and
`RouteBuildReport::to_markdown` under the map.

**Floors the stairs join** (`routes::join_floors`, step 3b of
`plan_routes`, after the backbone and the fill; 2026-12-04). The pass judges
reach from the map's own entrance only, so a floor reached only through
another map (a door in from the next interior) was never "reached before":
its only stair was on no backbone, filled nothing and guarded nothing, and
collapsed (Rivet City's `upperdk`: the deck's one stair to the lower floor
that holds the laboratory door and Doctor Li's start, reported as
"redundant: the backbone crosses elsewhere"). Now, while two groups of the
map's elevations that the kept crossings leave apart both hold something (an
entrance, a listed destination or an occupied hex) and a crossing of the map
joins them, the best such crossing is kept (`canonical`, why `joins floors:
...`): the most landings reached from the entrance, then the most open
(clearance at both arrivals), then the lowest stair index. Reach is not
asked, and the caps (`max_crossings`) do not apply. A stair to a floor that
holds nothing still collapses; a collapsed stair none of whose landings the
entrance reaches says `unused: ...` instead of `redundant`.
`RouteReport::joined` counts them (`map-report.md`: "N kept to join floors no
other kept stair joins"). Kept, such a stair gets its landings as thresholds,
keeps its storey from `hub::drop_dead_storeys`, and is written with grids on
both floors.

**Creatures.** On a painted map `map::critter_inputs_into` takes a
`CreatureSink`: every `CREA` reference whose actor entry has a rendered set
is placed through the people's path (index entry, `read_set`,
`CritterArt`, `CritterPlacement`, described "You see a ..."), and
`BuildOptions::creatures` gets `Creature { fighter:
creature_fighter(stats, 0, 0), keep_ai: false }` (the layer's packet and
team; the stats from the actor document's `CreatureFacts`, its level and
its skeleton's folder). A creature without a set, without figures, or of
no health (a carcass) is listed under the people left out, never fatal.
`BuildOptions::knocked_out` stays empty: a switched-off robot is the sim's
inactive bit (`SetUnconscious`), which its activation clears. Target A
skips creatures as before. A marker of a multi-storey interior is on the
storey whose floor is nearest under it (`reference_elevation`), not the
highest storey (every storey holds every reference).

**Cache keys.** Unchanged for Target A: `target_b::key_text` (`target-b-3`
since the under-floor tiles, local floor, routes and creatures) is hashed
only for a painted map or one with districts, as before.

**Sim.** The map stage adds `units_per_hex` (the start map's, when not 70)
to `<out>/sim-options.toml`; `transpile::ir::SimConfig::units_per_hex`
(default `None`, 70) sets package radii (`packages::radius_hexes_at`) and
`GetDistance` (hexes times it, `codegen::Ctx::units_per_hex`).

**Library changes made while wiring the second pass (2026-11-27):** the
slicer cuts wire props too (`map_slicer::backdrop`: a wire prop is split
with no floor band, so none of its lattice is floor, and the ceiling cut
and the local floor reach it like any upright geometry; it was drawn
whole); the transpiler activates a critter through a mailbox
(`transpile::actor_state::ACTIVATION_AV`: `X.Activate` on a critter sets
the critter's `MF_AV_<ref>_ACTIVATION` global, and the critter's
`critter_p_proc` clears it and calls its `use_p_proc` before anything else
of the tick; the engine's `use_obj` on a critter loots it and never runs
its use procedure); the declutter pass keeps a cheap item whose base a
script names (`mir::Records::script_named_forms`; the ID a robot asks
for); `[sim_options]` accepts `units_per_hex`.

**Library changes made while wiring:** an indoor painted storey drops
triangles wholly below its floor band (`interior::split_between`; the
storey below is its dimmed context); outdoors the ceiling cut applies to
scenery sprites too (stilts, posts); stub map indexes count on over maps
whose stems share their first four letters (`names::next_stub_index`), so
two districts' stubs never collide; `verify_layer` reads backdrop files.

### 12.5 The backdrop profile (third pass, 2026-11-27)

`render_target = "backdrop"` now carries one profile of defaults, so a
layer file names only its maps, their stems, the world's turn (`[readability]
world_yaw_deg`), `sim`, the shared `[all_maps]` block and optional
`[sim_options]`. `target_b::Backdrop::profile(interior)` holds them (a key
of the table still wins; `map-report.md` prints the effective settings per
map under `## Target B`):

- **Lighting** `ambient_lift 0.35`, `shadow_floor 0.2`, `floor_calm 0.15`;
  **lower-level tone** `lower_level_dim 0.55`, `lower_level_desaturate 0.25`
  outdoors, and indoors `0.35`, `lower_level_ceiling 0.5`,
  `lower_level_contrast 0.1`, `lower_level_cool 0.3`.
- **Routes** `coherent_routes` on (`Routes::from_spec_for(.., true)`); the
  tile target keeps it off.
- **Map keys** (`layer::backdrop_map_defaults`, laid under a `[[maps]]`
  entry whose target is `backdrop`): an interior `footprints = true`,
  `navmesh_coverage = "share:0.5"`, `cut_height = 150`, `[readability]
  units_per_hex = 56`; an exterior `levels = "auto"`; both
  `fit_view_border = true`.
- **Flattened floors** `floor_mode = "navmesh_flat"`: per painted elevation
  `backdrop_stage::floor_reference`, a `foundry_render::FloorReference` of
  the run's walkable triangles (`run_triangles`), the band floor as
  `fallback` (a level above the ground, a storey), the terrain as far field
  on an exterior's ground level (`from_triangles_with(.., sampler.height)`).
  It goes to `BackdropConfig::floor_mode = FloorMode::NavmeshFlat(r)` and to
  the ground image (`build_ground_image_painted`, `GroundPaint::flatten`),
  the same field. The slicer bakes every painted reference lowered by it
  (`map_slicer::flat`); interactive objects stand at their height above
  `z_ref`. A visible pixel more than `map_slicer::FLAT_SINK_Z` (48 units)
  under the plane is dropped anywhere (`BackdropStats::below_plane_pixels`):
  fascias, wall feet and stilts reaching down past the floor reference no
  longer hang down the screen as dark curtains.
- **Floorplate** `[backdrop.floorplate]` `edge_strength 0.32`,
  `edge_width_px 6`, `threshold_strength 0.22` (`foundry_render`'s own):
  `layer::apply_floorplate` after the routes gives every painted run
  `BackdropConfig::floorplate` with the walk pass's walkable hexes (the
  run's `landmark_walkers`, else its open hexes, less the routes' closed
  pockets and, on a map closed to its camera box, the hexes outside it) and
  thresholds the door hexes and kept landings (`Run::thresholds`). The
  painted walls are known only after slicing, so the plate is the walk set
  before them; `map-report.md` compares it with the build's final walkable
  set (`floorplate against the build`). The ground image takes the same
  plate (`GroundPaint::floorplate`).
- **Structural filter** `structure_filter` on, `doorway_z 220`,
  `stilt_min_slenderness 3`, `stilt_max_base_area 22500` (the slicer's
  defaults, kept on the three real layers; the option defaults of the
  first draft, 128, 4 and 4096, are gone): `backdrop_stage::structure`
  with `upper_floor_fields` the `FloorField`s of the triangles of every
  elevation above. `StructureStats::to_markdown()` goes to `map-report.md`.
- **Shadow skirts** (`BackdropConfig::drop_shadow_skirts`, on): left out,
  counted per elevation.
- **Under-floor tiles**: one layer budget, `min(under_floor_tile_cap 3000,
  free - UNDER_FLOOR_TILE_RESERVE (64) - Target A ground tiles)`
  (`layer::under_floor_budget`), split over the painted runs by their fade
  pixels in ground order, what a run leaves passed on, fed as `library_cap`
  to `build_fade_floor`; `LayerOptions::under_floor_tile_cap` is the
  option and `under_floor_palette` the palette's colours; the report prints
  the budget and `UnderFloorCap::to_line()`.
- **The under-floor plane** (as built, 2026-11-30):
  `backdrop_stage::under_floor_planes` (the slicer's floor-only plane over
  the ground image, on the statics' canvas) is `ElevationInput::under_floor`
  of every painted elevation; `[backdrop] underfloor_plane` (default **on**)
  is `backdrop::Options::underfloor_plane`, written as plane bit 3 under
  every faded pixel (`map-report.md`: `written as plane bit 3`). The slicer
  paints its floor-only plane when `under_floor` or `underfloor_plane` is
  on. With the plane no fallback floor tile is cut: `layer::under_floor_budget`
  and the ground pass call `build_fade_floor` only for a map with
  `Backdrop::fade_floor_tiles()` (`under_floor` on and `underfloor_plane`
  off), so `BackdropBuild::under_floor` is `None` and the tile list keeps
  its room; `underfloor_plane = false` selects the tile path as before.
- **Per-map spacing** (`layer::focus_fit`, on an exterior whose
  `units_per_hex` nothing sets): a probe plan at the spacing at which its
  whole navmesh fits the camera box (56 to 280); the focus area is the
  destinations `route_lists` keeps with the focus filter (teleport doors
  into the layer's other maps, named people, terminals, quest objects; no
  container), anchored on the teleport doors into the layer (all of them
  when there is none): the others join nearest the anchors' centre first,
  each only while the area still fits the camera box at the readable
  maximum (the count left out is reported), then the coherent routes'
  centre lines between them, each point with `FOCUS_MARGIN_UNITS` (280)
  around it; the spacing is the smallest whole
  value at or above 56 at which that area fits the camera box
  (`view_fit::fit`), capped at `BACKDROP_MAX_UNITS_PER_HEX` (76); the
  window is centred on it, and `BuildOptions::view_box_only` closes every
  hex outside the camera box (`map_builder::inside_view_border`): off the
  grid, painted as context, the count in the map's notes. Interiors are at
  56. The sim converts at each map's own spacing:
  `<out>/sim-options.toml` gets `units_per_hex_maps` (stem to units;
  `transpile::ir::SimConfig::units_per_hex_on`, used for package radii);
  `GetDistance` converts at the units per hex of the map it is measured on
  (`codegen::places`: a constant when every map the program runs on shares
  the spacing, else the current map's, looked up from `cur_map_index`).
  `GetDistance` to a reference the build placed only as a marker (no
  object, a hex of the index: an `XMarker` a quest measures against) is
  the hex distance from the subject to that hex when the current map and
  the subject's elevation are the marker's, else far (1,000,000);
  2026-12-05: before, a marker had no object and was always far (MQ02's
  museum marker never set stage 20).
- **Default entrance** (`layer::default_entrance`, the start map with no
  `entrance`): the lowest elevation holding a teleport door, a person or a
  terminal; the point of its largest walkable component (inside the camera
  box) nearest the focus area's centre as `entrance_near`, with
  `BuildOptions::entrance_in_main`: the builder seeks the entrance in the
  largest component as built (painted walls and closed pockets change the
  walk pass's), at its hex nearest that point, never in the component of
  the nearest walkable hex (a perch).
- **Doors join their sides** (`plan.rs`, Target B): the source's navmesh
  often stops either side of a door (a door link joins the floors), so the
  room behind an interior door is an island. For each door, walkable
  ground of two components within `DOOR_JOIN_REACH` (5) steps is joined by
  the shortest way of at most `DOOR_JOIN_MAX` (6) hexes through ground
  nothing blocks, then also through painted wall hexes and, within two
  steps of the door, the slicer's wall-outline blocks; no footprint, no
  object, nothing off the grid. The count is in the map's notes. The
  components are flooded over the whole elevation without a cap (2026-12-02:
  a 4,000-hex cap split a larger component into two groups, and the join
  then opened walls between them for nothing). Known, not changed: the
  join's breadth-first way need not pass the door's own hex; with walls
  allowed it may cut through a painted wall hex beside the door instead
  (the door passages below take the frame itself).
- **Door passages** (`map_builder::exits::door_passages`, Target B, after
  `links::retarget_to_entrances`; crate notes, "Doors"; 2026-12-02): every
  inner door (one that does not teleport) of a painted elevation gets a way
  through its frame. A wall blocker on the door's own hex is taken off. Of
  the three axes through the door (a neighbour and the one opposite), the
  one whose two sides reach walkable ground of two different components is
  taken, then the fewest hexes to open, then the lowest direction; each
  side opens up to `DOOR_SIDE_MAX` (2) hexes outwards that only a painted
  wall or the sealing border keeps from walking (no object, no footprint,
  none of the slicer's blocked hexes, on the grid, owned by the district).
  The opened hexes and the door's hex become walkable in the plan; the door
  object still blocks while closed, a locked door stays locked. A door whose
  sides are one component already, or that has no two walkable sides, is
  left and reported. `map-report.md` prints `inner doors: N on painted
  elevations; J join two walkable sides (H hexes opened across their
  frames), A stand where the ground joins both sides without them, X
  connect no two walkable sides; W wall blockers taken off door hexes` and
  one audit line per door. The frame hexes beside a door are not closed
  (owner decision pending): Rivet City's `upperdk` has six cabin doors
  that can be walked around through the open frame.
- **Stair landings** (`map_builder::landings::join_landings`, Target B,
  right after the door passages; 2026-12-04): a stair link's grids on a
  painted elevation that stand on a component other than the elevation's
  largest, of at most `links::DEAD_END_HEXES` (60) hexes (a landing pocket,
  not a room), get a way onto the floor: the fewest hexes, at most
  `LANDING_PASSAGE_MAX` (4), that are painted wall hexes over navmesh ground
  (the tolerance coverage rule with nothing blocked) and nothing else keeps
  from walking (no blocking object or door, no footprint, none of the
  slicer's blocked hexes, not the border, owned by the district), from the
  pocket to the largest component. They become walkable and lose their wall
  blocker. The map's notes say `elevation E: the landing of stairs S (N
  walkable hexes) joined to the floor through K painted wall hexes [..]`, or
  that it `stays apart`. A hub ladder (both ends on one elevation of one
  map) is left alone. Cause: the stairwell's wall blockers covered the mouth
  of Rivet City's `upperdk` stair top (hex 15494 of elevation 1), so its
  12-hex landing was an island the deck never reached, closed as unreached
  once the stair collapsed; the logic-only build, whose walls do not block,
  never showed it.
- **Interior routes** take the storey entrance (`InteriorBuild::entrance_near`)
  as the routes' entrance; before, an interior planned its routes with
  none and listed every destination as unreachable.
- **Approach rules**: an `ACTI TACT FURN` reference is interactive only
  with a base script (one the sim attaches) or when a quest or script names
  it (`backdrop_stage::activation_named`: `RefReason::QuestTarget` and
  `Script`); one named only by a package or an owner is painted. An
  interactive reference other than a door is kept only on its own
  elevation (`reference_elevation`: indoors the highest storey at or under
  it whose walkable hexes lie within two steps of it, else the storey whose
  floor is nearest under it, so a box on a high shelf of the lower storey
  stays on that storey); the copies on other storeys and
  levels are left out of those runs. `BuildOptions::approach_facing` holds,
  for each teleport door, the hex direction towards its partner's arrival
  point; on the real Megaton the doors' arrival sides split 9 to 10
  between the models' local +Y and -Y, so no other object gets a facing
  from its rotation.
- **Item keep rule**: a decorative item the declutter pass would prune
  stays when it or its base is named by the logic of what the map places
  (`mir::NamingFacts::named_by_present`) or its base is a quest item
  (`Records::quest_item_forms`); a base only an unrelated script names
  keeps nothing. **Creature lift** (`critters`, key `creatures-2`): a
  creature's luma is lifted and its channels scaled together
  (`lift_keeping_colour`), so a coloured hide keeps its hue; a texture the
  renderer cannot find is drawn mid-grey and noted in the set.

The key text is `target-b-6` (`-5` when the under-floor plane became the
default, `-6` with the slope dressing rule of 12.6, `-7` with the below-deck
picture, whole buildings and the fill beyond the land; `target-b-4` before).

**Not done.** `extended_art` is parsed and keyed but not acted on: the art
lists stay plain (no spill), which the three Target B layers do not need.
(The black egg behind a faded wall is fixed by the under-floor tiles.)

### 12.6 Town-map hubs (`hub = true`, as built 2026-11-30)

A layer file with `hub = true` (default false) builds its first map, an
exterior of stacked levels (`levels = "auto"`), as a town-map hub: one
single-elevation **pocket** map per level that holds something to do, the
layer's interiors, and a city in `data/city.txt` whose town map joins them
(Fallout 2's own way between the parts of a town). Nothing is per town: every
rule reads the navmesh, the teleport doors, the named people and the
references a quest or a script names. With the key off nothing of this runs
and no output byte changes. The library is `map_builder::hub` (its module
notes hold the rules), the town picture `map_slicer::townmap`, the tables
`emit::{city, maps_table, townmap}`; the glue is
`mojave_convert::layer::hub` (`layer.rs` calls it).

**Plan** (`hub::plan_maps`, inside `layer::plan`). The exterior is planned
once at the focus fit's probe spacing (its whole navmesh in the camera box,
`layer::focus_probe`) with its levels; the layer's other maps are planned as
usual. `hub::facts` makes the `HubInput`: per level the walkable samples of
the levels pass (`WalkSamples::from_masks`) and its mean height; the
crossings (`HubCrossing::from_split`); every teleport door (its level by
`LevelSplit::level_of_point`); the content: named people (the critter
index's names; their level is the surface they stand on), creatures, and the
references a quest names (`RefReason::QuestTarget`) or a script names
(`Script`), whose level is the one whose run draws them
(`reference_level`, else the ground level); the interiors (their cells,
display name, teleport doors, named people and quest or script references);
`other_stems`; `reserved_labels` (the base `data/maps.txt` lookup names). The
hub's name is the display name most of the exterior's cells carry.
`plan_hub` measures labels with `emit::townmap::label_width` on the base
game's `font1.aaf`.

**Pockets.** One `MapRun` per `HubPlan::pockets` entry: the focus fit
(`layer::focus_fit_from`) over that level's destinations only, with the
pocket's arrival target, portals and crossing points as extra anchors, gives
its window and spacing; `plan_exterior_with` at that window with the whole
source's `LevelSplit` (the district path: no stairs, no clipped-door check)
gives its runs, of which the level's run alone is kept, renumbered to
elevation 0 (`entrance_elevation` 0, `view_box_only`, `entrance_near` and
`entrance_in_main` at the pocket's arrival target,
`BuildOptions::hub = plan.pocket_build(level)`). The level below, at the same
window and spacing, is kept as the pocket's **context run**
(`MapRun::context_run`): sliced and painted, composed alone
(`backdrop_stage::compose_alone`) and passed to `backdrop_stage::compose` as
the elevation's dimmed `lower` context; never built. Interiors take
`BuildOptions::hub = plan.interior_build(stem)`. The pockets come first in
the plan; the interiors' stairs are renumbered
behind them; the start map is the start level's pocket (`hub::start_level`:
the level of the way out, a teleport door out of the town's cells, else the
most open level of at least `START_MIN_SAMPLE_SHARE` (0.1) of the largest
level's walkable samples, the one with the smallest overhead share, then the
most samples, then the lowest), the others after it in level order
(`hub-report.md`: `start: the pocket of level N`). No stair joins two
pockets.

**Slicer settings** (`hub::configure`, after the backdrop, routes and
floorplate passes): every painted run of a hub map takes
`BackdropConfig::cut_caps` and `exit_door_twins`; a pocket's run the
counting `map_slicer::Pocket` of its walkable hexes and no structural filter
(the whole-piece overhead rule below replaces it on every pocket run: no
piece is cut into parts, no stump is left). The context run takes its own
floor reference, floor field and structural filter (the pocket's level above
it), no floorplate, routes or pocket rule.

**Hub options** (`[hub_options]` in the layer file, `hub::HubOptions`):
`exterior = "auto"` (default, hub v2, owner decision 2026-12-01),
`"vignette"`, `"full"` or `"none"`; `upper_levels = "auto"` (default, owner
decision 2026-12-01), `"relocate"` or `"pockets"`; `below_deck = "picture"`
(default) or `"none"` (pockets only).

**Exterior mode** (hub v2, owner ruling 2026-12-01: cramped multi-level
exterior roaming fails visually, so a cramped hub goes town-map first).
`hub::choose_exterior`, the first decision of `hub::plan_maps`: with
`exterior = "auto"` the **vignette** when the exterior has at least
`EXTERIOR_MIN_LEVELS` (2) walk levels (levels with walkable samples), its
ground level holds the way out and is the start level, and at least
`EXTERIOR_MIN_COVERED_SHARE` (0.1) of the ground's walkable samples lie
under another level's walk (`hub::overhead_share`): a town at the bottom of
stacked walkways; else **full** (today's pockets and relocation: a town of
flat decks, or of one level). `hub-report.md` prints the decision and its
numbers (Megaton: vignette, 3 walk levels, ground, start and way out on
level 0, 22.8 % covered; Rivet City: full, no way out, start level 1, ground
level 0, 15.5 % covered). `MF_HUB_EXTERIOR=auto|vignette|full|none`
(`hub::EXTERIOR_ENV`) overrides the file for one build (part of the layer's
cache key, as `MF_HUB_UPPER_LEVELS`). Vignette and none build no big
exterior walk map; the exterior slice is still loaded for the town picture
and the marker anchors, and they force `upper_levels = "relocate"` (one
ground pocket at most). Every door of the exterior is put on
`NOT_BUILT_LEVEL` (`u8::MAX`), so `plan_hub` treats it as on a level not
built (`DoorFate::LevelSkipped`): every configured interior is its own map
with its own town-map entrance (up to 32), its exterior-facing doors open
the town map (map -1), and doors between two built interiors stay links.
`plan_hub` accepts no pocket at all when there are interiors. **None**: no
plaza; the outdoor content is listed as dropped. **Full** keeps the rules
below unchanged.

**Plaza** (`exterior = "vignette"`, `hub::choose_plaza`, `hub::crop_to_plaza`,
`hub::plaza_fade`). Chosen by data before the upper levels are folded away:
of the start level's walkable samples, the **open** ones (no sample of a
higher level within one spacing over them) are joined into areas (samples
within 1.5 spacings); the plaza is the area holding the most outdoor
targets (the content less creatures, within `PLAZA_HOLD_SPACINGS` (2)
spacings of one of its samples), ties to the larger, or, when none holds
one, the area nearest the targets' centroid; centred on its sample nearest
the centroid of the targets it holds and cut to the samples within
`PLAZA_MAX_RADIUS` (1,400 units) of that centre. The ground pocket becomes
the plaza: label `"<hub> Plaza"` (`PLAZA_WORD`), arrival target at its
centre, window fitted to its samples alone
(`layer::focus_fit_from(.., extra_only = true)`: no destinations, no slice
entrance). Its map (`crop_to_plaza`): only the plaza's hexes walk (hex
centres within `PLAZA_WALK_SPACINGS` (1) spacing of a plaza sample,
`BuildOptions::walk_only`: every other walkable hex is closed off the grid,
as `view_box_only` does; `map-report.md`: `N walkable hexes outside the
plaza closed`); of the statics over it only ground pieces (at least
`PLAZA_GROUND_MIN_SIDE` (256) wide both ways, bottom under the floor, top at
most four props over it) and low props (at most `PLAZA_PROP_MAX_Z` (96)
tall) are painted: no building, walkway, pole or door. Every outdoor
target the plaza does not hold (an object counts as held when its box
reaches the plaza) moves to a clear spot of the plaza's main walkable part
(an inner sample, nearest its own place, at least `PLAZA_SPOT_SPACINGS` (2)
from the arrival and the other moved targets), standing on the plaza's
floor there; an object takes its short attached run (small statics it
touches within `DRESSING_TOUCH_UNITS`, at most `DRESSING_RUN_HOPS` pieces
away: the pipe a leak sits on). Other people outside are not placed.
Quest objects in the plaza keep their scripts; the exterior doors' object
programs go with the doors (Megaton: 49 programs on the older full
exterior, 45 on the first vignette; the four were the exterior doors' and
a refrigerator's, all outside the plaza). **Fade** (`MapRun::plaza`, in
the compose loop before the exit stamps): ground, under-floor and statics
planes keep full light over the plaza (its holes filled, `plaza_filled`:
a pool or a statue's foot stays lit), falling linearly over `PLAZA_FADE_PX`
(112) screen pixels beyond its edge to `PLAZA_FADE_FLOOR` (0.12), read from
a chamfer 3-4 distance field of 8-pixel cells interpolated per pixel, each
colour taken back to the nearest palette entry (never 0): a dark vignette,
no flat fill, no dark walls, so no arrival cutaway is needed. The plaza has
no door, so it gets the pocket fallback exit (below, "Arrivals").
`hub-report.md` prints the plaza's choice, what was painted and left out,
and every moved target with its distance.

**Arrivals** (`map_builder::links::settle_hub_arrivals`, hub maps only,
after the door passages; 2026-12-02). Every arrival of a hub map (the
entrance, each door link's and stair's landing) is checked: (1) a way out (a
town-map grid, a link to another map, a stub) is reached without crossing a
locked door (a door whose reference has a lock: the catalogue's locked
rule), taking the map's stairs; (2) at most `ARRIVAL_SHORTCUT_SHARE` (5) per
cent of the free ground it reaches lies sooner over an exit grid than around
it (the engine's paths walk over exit grids: an arrival behind a stair's
grids was walked back up the stair on its way anywhere, the common house's
and the church's endless stair loops); (3) at least
`ARRIVAL_EXIT_CLEARANCE` (2) steps from every grid (not on one, not beside
one). One that fails moves to the free hex within `ARRIVAL_SEARCH` (12)
steps that fails least (in that order), then nearest, then lowest, in its
own walkable part unless it has no way out; the links landing there follow,
facing away from the nearest grid. `map-report.md` prints `arrival check:
elevation E: <what> moved from hex A to B (...)` or `kept`; one still
without a way out is a problem (`arrival check: problem: ...`, also in the
map's hub notes). **Pocket fallback exit**: any hub map with no exit at all
(a plaza, whose doors and way out stand outside it; an interior whose doors
all lead to rooms the layer does not build, such as Rivet City's Muddy
Rudder behind the unbuilt stairwell) gets a town-map exit beside its
entrance (`links::town_exits`, sought near the entrance hex, else
`entrance_near`, else the exterior's `entrance_near`), off the entrance and
its ring.

**Interior marker anchors** (`hub::plan_hub`): an interior's main exterior
door; one entered only from other interiors takes the main door of the
nearest interior up that chain with one (breadth first); else an exterior
door into a room the layer does not build that a door of the chain also
leads to (lowest level, then reference). Before, an interior two rooms deep
(Rivet City's Muddy Rudder) was anchored at the world's origin and the
picture's region grew to hold it.

**Upper levels, `auto`** (`hub::choose_upper_levels`, in `hub::plan_maps`
before `plan_hub`): relocate when the ground level (`hub::ground_level`) is
the start level (`hub::start_level`: it holds the way out, or with no door
out of the town it is the most open level) and at most
`AUTO_MAX_OVERHEAD_SHARE` (0.3) of its walkable samples lie under another
level's walk (`hub::overhead_share`: a sample of a higher level within one
sample spacing in plan); else pockets. `hub-report.md` prints the choice with
the ground and start levels, the way out and the share (Megaton: relocate,
way out on level 0, 22.8 % of 3,928 samples covered; Rivet City: pockets, no
door out of the town, start on level 1, the flight deck: the top deck by the
bridge has too few samples).
**Override for one build**: `MF_HUB_UPPER_LEVELS=auto|pockets|relocate`
(`hub::UPPER_LEVELS_ENV`) replaces the file's `upper_levels` (part of the
layer's cache key), so an A/B build needs no edit of a tracked layer file.

**Play settings** (`emit::ModLayer::set_hub`): a hub layer's `vault-mod.toml`
gets `[enhanced] roof_peek = "cursor_xray"` (`emit::HUB_ROOF_PEEK`) and
`camera_follow = "off"` (`emit::HUB_CAMERA_FOLLOW`), the engine's own table,
keys and values (`vault_formats::mod_manifest::EnhancedOverrides`; a key the
manifest already sets is kept; the player's preset is not touched). With the
Enhanced preset and the unlocked view the engine's cursor X-ray removes, in
a disc around the pointer (96 pixels, a 48-pixel dithered ring, divided by
the zoom), the painted foreground pixels (fade bit) of every group in front
of the hex under the pointer, from the drawing and from the pick
(`vault_render::map::backdrop::Fade::shade`): a person behind a whole
building is seen and clicked from afar. A non-hub layer's manifest does not
change.

**Option 2, `upper_levels = "relocate"`** (`hub::relocate_input`, in
`hub::plan_maps` before `plan_hub`). The hub input keeps only its ground
level (`hub::ground_level`: the level of its way out, else the lowest level
with walkable ground), so the plan builds one pocket and no context run, and
`hub::joins` (ladders, people under perches) does not run. Every person and
quest- or script-referenced object of an upper level (creatures excepted) is
owned by the ground level instead: the ground pocket places a person on the
nearest free walkable hex to its position (the builder's critter rule) and an
object at its place projected down (the ground run draws every reference;
the builder opens an approach). Purely decorative references are not moved
(the ground run paints them as scenery). Doors of upper levels are not built
(listed); an interior whose doors were all on upper levels keeps its
town-map entrance and its doors out open the town map; an interior with a
ground-level door keeps that door both ways. Crossings to upper levels have
no exit (they lead to no built pocket); the way-out exits stay.
`hub-report.md` lists what moved (reference, name, kind, from level, to hex,
how far) and the doors not built.

**Overhead pieces** (`crate::overhead`, `layer::apply_overhead`, every hub
pocket run; owner decision 2026-12-01): buildings stay whole, except a
removable static (not interactive or hidden) whose plan box's sample points
(every `OVERHEAD_STEP`, 32 units) lie at least `OVERHEAD_SHARE` (0.3) over
the walk (a walkable hex inside the camera box on the run's own walkable
navmesh, `FloorReference::on_mesh_near`), whose bottom is more than
`OVERHEAD_CLEARANCE` (64 units) and top more than the ceiling cut height
above the highest **walk surface** under it (the run's floor reference, not
the terrain: a ground piece or a raised walkway carrying the walk has its
bottom at or under it and stays; measured from the terrain, Megaton lost
the crater floor's ground pieces, 191 removals against 77 now, and showed
the land's flat fill there). Then the **assembly**: transitively, a
removable piece touching a removed one (boxes within `ASSEMBLY_TOUCH`, 24)
goes when it hangs or rests on it (its bottom more than the clearance above
the lowest floor under it) or supports it (its top between the removed
piece's underside and top, no plan side over `ASSEMBLY_MAX_SIDE`, 256), and
it touches no kept piece but poles other than one wholly under its foot.
**Poles**: a slender piece (height at least `POLE_MIN_SLENDERNESS`, 3, times
the root of its foot, foot at most 150 by 150) that touched a removed piece
and whose top touches no kept piece but poles goes. **Way out**: a structure
holding a portal door (`hub::holders`) is never removed (the gate is
painted whole, the exit stamped in its opening). `map-report.md`: `overhead:
N pieces ... with A pieces that only held them up or hung from them and P
poles left carrying nothing; W structures holding a way out kept whole`.

**Upright structures keep their shape** (`overhead::carries_walk`,
`layer::apply_rigid`, `BackdropConfig::rigid`; every flattened hub pocket
run). Flattened, a reference that is no walk piece is lowered as one piece
by the floor reference at its own position instead of vertex by vertex. A
walk piece has at least `WALK_ON_MIN` (3) and `WALK_ON_SHARE` (0.25) of the
walkable navmesh vertices inside its box on its upward-facing triangles
(within `WALK_ON_UNITS`, 24) and at least `WALK_PIECE_MIN_UP_SHARE` (0.4) of
its surface area facing up (a ground piece, deck, ramp or stair). Traced
cause of the stretched bus and houses at the frame edges: every vertex was
lowered by the floor reference under it, which bends where the navmesh ends
and the field falls to the terrain, so a rigid body standing across the
bend was sheared. `map-report.md`: `flattened floors of <run>: W walk
pieces flattened vertex by vertex, U upright pieces lowered as one piece`
(Megaton 34 and 409). With the set empty (the default, every non-hub map)
nothing changes.

**Below the deck** (`below_deck = "picture"`, owner decision 2026-11-30). An
upper pocket's context run (the level below at the pocket's window and
spacing) is sliced uncut and unfiltered (no ceiling cut, no structural
filter, no fade, no cut caps) and never thinned by the slope dressing;
composed alone, it is laid flat (`hub::below_deck_picture`: no depth plane,
no fade: nothing below a walkway can hide a walker on it), the deck's drop
shadow darkens it `DECK_SHADOW_STRENGTH` (0.45) for `DECK_SHADOW_PX` (10)
pixels under every pixel the pocket paints, and the composer draws it as the
pocket's `lower` context where the pocket paints nothing, dimmed at
`BELOW_DECK_DIM` (0.3) instead of `lower_level_dim`. The pocket's own deck
keeps its cut, floorplate kerb and fade. Walkability, exits, objects and
scripts do not change (checked: every map's walkable set identical with
`below_deck` on and off). Traced cause of the flat grey: the lower context
did reach the composer (14.2 of 15.4 million pixels drawn from below on
`megaton1`); the grey was the ground builder's fill where the worldspace has
no land, and the crater itself was the cut, filtered, darkly dimmed level 0.

**Whole buildings** (owner decision 2026-11-30). On a pocket's terrain run
(the ground pocket) no ceiling cut and no cut caps: interiors are their own
maps, so outdoors a building keeps its walls and roof and the fade reveals a
walker behind it (a person behind a house is clicked once the player stands
near enough for the fade: checked with Lucas Simms, 959 of his 990 pixels
under faded paint). The structural filter is off on pocket runs; the
overhead rule above removes whole pieces. The pocket rule only counts
(`sealed = false`): a way up stays painted and its foot is an exit.

**No background** (`hub::fill_beyond_land`). A hub pocket's terrain ground
image, and its context run's (drawn from the land even under an upper level,
`ground_image_of(.., land = true)`), has every pixel that shows no land
(`map_terrain::GroundImage::no_land`: the land's fallback colour under no
overlay, or nothing drawn) filled with the land mirrored across the nearest
land pixel, reflected again up to `FILL_REFLECTIONS` (6) times while the
reflection falls on no land, else that pixel; the seam is feathered (the
pixels within `FILL_FEATHER_PX`, 3, of the land's edge on both sides take
their 5 by 5 mean colour). Traced cause of the flat tan areas: the
coverage test read the sampler's height at the hex centre, but the
flattened ground image samples the land at a point displaced by the land's
height below the floor reference (`map_terrain` `Flatten::land_point`), off
the worldspace's land wherever a deck's walk stands far above the terrain;
those pixels kept the fallback colour, lifted to tan on the walkway corridor
and lined by the floorplate's kerbs. **Check**: `map-report.md` prints per
elevation of every pocket `flat fill inside the camera box: N pixels (0
expected)` (`hub::flat_fill_pixels`: colour 0, or floor over a ground pixel
with no land, inside `hub::camera_box`: the hex centres inside the view
border grown by half a 1138 by 507 view, `CAMERA_HALF_VIEW`).

**Door grids in front of the leaf** (`map_builder::exits::front_of_door`,
hub maps only, `door_grids(.., front_only)`). A door next to the walk takes
only the walkable neighbours within `DOOR_FRONT_MAX_DEG` (45) of its outward
ray (towards the partner door's arrival point; without one every walkable
neighbour), else the one nearest the ray; when that grid would be the only
way between walkable hexes on its sides (a local flood, 12 steps) it shrinks
to that one hex, and a door whose grid still stands on the only walk past it
is noted (`door X: its exit grid stands on the only walk past the door`; one
on Rivet City, none on Megaton). The clinic door's grid no longer lies on
the walk to leaking pipe 02. **Inner doors** (hub maps only; a door that does
not teleport, closed in the written map; `exits::inner_doors`): the grid is
taken on the elevation's main component with the inner doors taken out
(`exits::primary_component`) when any candidate lies on it, and a door
link's arrival is sought with the inner doors splitting the components
(`ElevationPlan::inner_doors`, `links`): an arrival lands where the partner
door's grid is, never in a room behind an inner door. Cause of Megaton's
asymmetric back door: the ground pocket's door into Moriarty's office (on a
balcony) arrived at hex 21707, in the 21-hex office behind the closed inner
door, while the saloon's own doors open the town map from the main room;
autoplay and chaos froze inside the office.

**Interiors: storeys nothing arrives on** (`hub::drop_dead_storeys`, in
`hub::plan_maps`): a hub interior's storey with no entrance, no door in from
the town or another map of the layer (`InteriorPlan::{town_doors,
linked_doors}`) and no stair landing the coherent routes keep (a collapsed stair brings nobody; the routes are planned again after) (the entrance's storey by its first door's height counts only when neither is known) is not built; the kept runs are
renumbered from 0 with the entrance elevation, the stairs' landings and the
lower-storey contexts; `map-report.md` names the storeys dropped (Rivet
City's `upperdk` elevation 0: 68 walkable hexes, one dead hex for the
walker, no way in). Since the routes keep a stair that alone joins two
floors holding something ("Floors the stairs join", 2026-12-04), such a
storey is no longer dropped: Rivet City's `lowerdk` storey 0 (Belle Bonny,
Trinnie) is built again, joined by its stair to the 89-hex room of storey 1
that the entrance's 19 hexes do not reach (an existing island: the tolerance
coverage rule would join it).

**Arrival cutaway** (`hub::arrival_cutaways`, `map_slicer::ArrivalCutaway`,
the `backdrop` module's flattened cut; owner decision 2026-12-01). Per pocket
the **corridor**: the hexes within `ARRIVAL_CORRIDOR_HEXES` (1) of the
shortest walks over the pocket's walkers from its arrival hex to every way
out on its level (portal doors and crossing points) within
`ARRIVAL_CORRIDOR_STEPS` (24). Each corridor hex has a **figure box** on
screen: `ARRIVAL_FIGURE_HALF_WIDTH_PX` (18) either side of its centre, from
`ARRIVAL_FIGURE_HEIGHT_PX` (64) above it to `ARRIVAL_FIGURE_FOOT_PX` (8)
below. A painted static (not interactive or hidden) whose projected box,
where its foot lies in front of a corridor hex, covers at least
`ARRIVAL_OCCLUDER_MIN_SHARE` (0.05) of the corridor's figure pixels is an
occluder; when the occluders together cover at least `ARRIVAL_OCCLUSION_MAX`
(0.3), each is cut locally: a point whose ground lies in front of a corridor
hex within its box's columns is cut at the height at which it would rise
into the box (at least `ARRIVAL_MIN_CUT_Z`, 24 units, above the plane); over
the hex itself at that least height. Everything of the piece above that
height there goes (nothing is left hanging above the cut: the cut is a
ceiling over that ground); the opened faces are cut caps (front faces, alpha
half); the piece stands whole elsewhere, so house roofs stay. A portal's
gateway is still never removed whole (the overhead rule), only opened over
its way. `map-report.md` prints the corridor and the box estimate (`arrival
corridor of <run>: ...`) and the occlusion measured on the finished planes
(`arrival corridor occlusion: covered of total figure pixels painted by
pieces in front`). `MF_HUB_ARRIVAL_CUTAWAY=off` builds without the cutaway,
to measure the occlusion before it.

**Unreached people** (`hub::joins`): every person, quest or script object
and door its pocket's entrance does not reach is listed with an audit:
whether the levels pass joins its ground to the reached ground (navmesh),
its ground's size, how many steps across non-walkable hexes separate it from
the reached ground (a ladder spans at most 22), and whether a door of the
hub stands on it; the ladder rule joins what it can, the rest stays where it
is with the reason.

**Slope dressing** (`crate::dressing`, `layer::apply_dressing`, at the end
of `layer::plan`; owner decision 2026-11-30). On every painted exterior map
whose floors are flattened (`floor_mode = "navmesh_flat"`, the backdrop
profile's default: every hub pocket and its context run, and the non-hub
Target B exteriors `megaton-b`, `megaton-b-split`, `rivet-city-b` and
`super-duper-mart-b`), a reference is left out of its run (never painted)
when it is a static (`STAT MSTT SCOL`, not an editor marker, not hidden),
not an anchor (named by a quest or a script, `activation_named`, or an
interactive `ACTI TACT FURN TERM`), at most `DRESSING_MAX_SIDE` (512) across,
over known terrain (an exterior's ground level; a level above has none),
not a raised walk surface (when a walkable navmesh vertex of its run lies on
it, its top is at most `DRESSING_LIFT_UNITS` (128) above the highest ground
under its box), and on a slope (tilted `DRESSING_MIN_TILT_DEG` (6) or more,
or the ground across its box `DRESSING_MIN_SLOPE_DEG` (8) or more). Kept:
such a piece whose box touches an anchor within `DRESSING_TOUCH_UNITS` (8),
transitively through such pieces, at most `DRESSING_RUN_HOPS` (3) from it.
Interiors and Target A are untouched (the gate's two baselines). Boxes are
the meshes' boxes placed by each reference's transform. `map-report.md`
prints `slope dressing on <run>: N ... not painted, K kept` with the bases
under each map's level split. The town picture draws every reference as
before. The Target B key text is `target-b-7` (with the hub options' rules).
`MF_DRESSING_DEBUG=<text,...>` prints every reference whose base editor id
holds one of the texts as the rule reads it (a probe; no output changes).

**Joins** (`hub::joins`, after slicing, before the build): per pocket the
walkable set (the levels pass's walkers less the painted wall hexes, the
slicer's blocked hexes and what lies outside the camera box) is cut into
parts. A part the entrance's part does not reach that holds hub content (a
named person, a quest or script object) or a door into a built interior or
out of the hub gets a **ladder**: a `StairLink` whose two landings are on the
same map and elevation, between the nearest hexes of the two parts kept
`LADDER_INSET` (3) steps from the other side, at most `LADDER_MAX_HEXES` (16)
plus twice the inset apart (`hub::ladder_between`). The builder takes such a
stair only on a hub map; its grids are found per end by the landing nearest
them. A named person on a part no ladder reaches moves to the nearest built
pocket below whose joined ground holds its place (`hub::apply_moves`: the
plan's owner and content, every hub map's levels, every pocket's
`HubMapBuild`). `LayerOptions::prune_dead_end_stairs` is off in a hub layer
(a ladder leads to a perch, small by nature).

**People and references.** A pocket places the critters its level owns
(`HubOf::owns`: the plan's owners, else the split's level; a reference of no
level goes on the lowest pocket); presence copies find a reference on the
pocket owning it. The placement index lists each exterior reference on the
pocket owning its level only, and its `MapEntry` carries `pocket = { hub,
level, of }` (an interior `hub = <name>`); the outside markers go on the
lowest pocket. `map-sim.json` gets `HubPlan::sim_exits` in each map's
`exits` (door key `hub:<crossing or door>`), which the sim's vanish at the
exit reads (`transpile::packages`, "Hubs"): an actor whose package place is
on another pocket walks to the exit that crosses there, hides, and its
presence copy (`presence_copies = true` in the layer file) shows at the far
end while the package holds. *(2026-12-04)* An actor with copies goes by
its presence rows instead (contracts 11.10, "Presence rows"), over hub exits
and teleport doors alike.

**Exits seen** (`hub::exit_marks`, `hub::stamp`, in the compose loop). The
builder places every exit grid on its final walkable set, which the painted
walls change, so the grids are known only after the build: every grid of a
hub map (town-map exits, door and stair links, stub exits) is stamped with
`foundry_render::ExitStamp` (the slicer's and the ground image's own look)
into the elevation's ground image and under-floor plane (every painted
pixel) and the painted statics' floor pixels (depth 0), each stamped colour
taken back to the nearest palette entry, before the pick clearance and the
composer. **Exit rim** (`foundry_render::exit_mark`): an exit hex is filled
lightly towards `EXIT_FILL`; within `EXIT_HALO_PX` of the patch's outside a
solid dark halo (`EXIT_HALO`), within the next `EXIT_BORDER_PX` a solid
bright outline (`EXIT_LINE`), inner hex edges lighter; the stamp is made
with `ExitStamp::with_palette(|c| palette.colour(palette.nearest(c)))`, so
the halo and the outline are the palette entries the quantizer gives (the
halo kept `EXIT_MIN_RIM_CONTRAST` in luma under the outline, else black). `BackdropConfig::exit_marks` and
`map_terrain::build_ground_image_with_exits` stay for a caller that knows its
grids before slicing.

**Finish** (`hub::finish`, after the backdrops are composed, before the layer
is written): `plan.finish(&built.maps)`; the entrances' labels made unique
and set as `lookup_name`s (`emit::maps_table::{unique_lookup_names,
set_lookup_names}`); the start map (the start level's pocket) must be an
entrance's map, else the build fails (the engine would start in area 0); the
town picture; `emit::city::write_city` over the base `data/city.txt` the
engine mounts (`Inputs::f2_file`: a loose file, then `patch000.dat`, then
`master.dat`), every base area off, the hub known, its size Medium, its world
position chosen, the world's size from `data/worldmap.txt`
(`emit::city::world_size`), one entrance per built entrance;
`ModLayer::set_hub`.

**Town walk** (hub v2, `map_slicer::townmap::render_town_map_with_walk`,
`TownWalk`): the renderer takes the walk samples with the region (the same
samples as the region: the start pocket's reached ground; with a vignette
or none, the ground level's whole walk, since the start pocket is the plaza
and its reach would frame the plaza alone) and the sample spacing. It cuts
the walk at its necks into **town units** and frames the units holding an
entrance anchor (all samples when no unit holds one); the
`map_slicer::townmap` module notes ("Town walk") give the constants. On
Megaton the crater's ring still frames whole (region 7,536 by 6,142 units,
15 structures outlined); Rivet City's hull is over `OWNER_MAX_SIDE_UNITS`,
so only its bridge tower is outlined (2 structures). Probes:
`MF_TOWNMAP_DEBUG=1` and `MF_TOWNMAP_DEBUG_DIR`.

**Town picture** (`hub::town_picture`). The pieces are the exterior's
`STAT SCOL MSTT TREE DOOR ACTI TACT FURN LIGH` references with a mesh (no
marker, effect or disabled reference), in turned source space
(`world_yaw_deg` 0 for the renderer); the land is `map_terrain::land_raster`
over the region and the renderer's land context, 128-unit cells, with the
exterior's terrain tone. **Region rule**: the bounding box of the walkable
samples of the start pocket's level on the ground its entrance reaches (its
part and the laddered ones, `Joins::reached`), grown to hold every
entrance's anchor (pockets and interiors): the town the player arrives in
and every place the town map leads to, not a shore or a ruin another
pocket's level also walks (Rivet City's shore ruins left the frame), plus `REGION_MARGIN` (96
units, or the sample spacing when larger). The renderer frames the picture
by the region (`map_slicer::townmap` module notes, the constants named
there): **crop**, a framing pass renders the structure ids over the region
and the anchors (grown by `FRAME_SEARCH_SHARE`, doubled while a kept part
touches its edge, at most `FRAME_SEARCH_ROUNDS` times); the architecture
pixels, closed by `FOOTPRINT_CLOSE_PX`, cut into parts; the town is the
parts with at least `FRAME_MIN_INSIDE_SHARE` of their pixels over the region
and `FRAME_MIN_PART_SHARE` of the largest, plus every part within
`FRAME_ANCHOR_REACH_PX` of an anchor; the crop is their bounds and the
anchors, whole structures included. **Terrain mask**: the architecture
pixels closed by `FOOTPRINT_PERIMETER_CLOSE_PX` with their holes filled are
the footprint; other covered pixels keep their colour within
`terrain_keep_px` of it and fade into the background over `terrain_fade_px`.
**Outline rule** (the landmark rule): only an interior's entrance is
outlined (`EntranceOutline::Owner`); the renderer takes the pieces whose
plan box grown by `OWNER_REACH_UNITS` holds the anchor, `OWNER_MIN_SIDE_UNITS`
to `OWNER_MAX_SIDE_UNITS` across, drops generic pieces (a mesh placed
`OWNER_GENERIC_REPEATS` times or more), perimeter walls
(`OUTLINE_MAX_PERIMETER_SHARE` of their pixels within `PERIMETER_BAND_PX` of
the footprint's outside, `OUTLINE_WALL_ELONGATION` times longer than wide)
and pieces under `OUTLINE_MIN_PIXELS`, and keeps those of the rest within
`OWNER_AREA_FACTOR` of the smallest plan area (the building, not its deck).
`hub::holders` (the old outline rule, which could take a perimeter wall
segment for a saloon's door and left out buildings over 1,400 units) now
serves only the overhead rule's portal exemption, where keeping a wall
segment whole costs nothing. A pocket's marker has no outline. The picture is `art/intrface/twn<code>.frm`
(`<code>`: the stem's first five letters and digits) at the first free
interface row (`emit::townmap::add_town_picture`). **Markers**: the
renderer's placed position of each entrance, pulled apart to at least 26
pixels (the triangle's width) by at most 40 (`MARKER_SPACING_PX`,
`MARKER_MAX_SHIFT_PX`: entrances arrived at through one door would
otherwise sit on each other) along each anchor's long axis
(`townmap::place_markers_along`, inside the renderer: the principal axis of
the largest structure within `MARKER_STRUCTURE_RADIUS_PX` of the anchor, else
of the footprint's edge near it, else the picture's x; stacked markers in a
row along their group's axis); the `city.txt` anchor is on the picture, which the engine copies to
window (20, 20) and shows from the frame's column 2 and row 1, and the
triangle is drawn at anchor + (32, 26) in the window, so the anchor is the
placed pixel `- (22, 11)` (`hub::marker_anchor`).

**Slicer change while wiring** (`map_slicer::backdrop`, cut caps): the part
a cut opened is drawn with its front faces only and alpha tested at the usual
half (`CUT_ALPHA` 0.5, was 0.05 with both faces): on Megaton the back faces of
cut roofs, lit with their normal turned to the sky, painted large white
wedges over the crater.

**Library rules changed while wiring** (`map_builder::hub`): every
crossing between two pockets gets town-map exits (`MAX_CROSSING_EXITS` has
no cap since the owner's decision of 2026-11-30: wherever the ground ends at
a way up there is a visible exit at the pocket's edge; a cap of 2 was tried
and left ways up without exits); a pocket's
marker anchor is its arrival target (pockets stacked over one crater share
their focus); a pocket arrived at through its portal is labelled `"<hub>
Entrance"`; a pocket's `"by <interior>"` feature names only an interior no
other built pocket leads into, and is kept only with every word whole (else
the plain `"<hub> <generic>"`); `HubBuilt::content`'s reach follows links
that land on the same map and elevation (a ladder); a hub interior none of
whose doors out finds walkable ground for its grids (the Broken Bow's doors
stand off its navmesh) gets a town-map exit at its entrance, so that no
interior is a trap; an interior entered only from another interior takes
that interior's main door as its marker anchor. In `map_builder::links` a
stair's grid on one elevation is found per end by the landing nearest it
(both ends of a ladder share the elevation).

**Reports.** `hub-report.md` (also appended to `map-report.md`): the plan's
and the joins' lines, `HubReport::to_markdown()`, per hub map its town-map
exits, entrance, the links with their grids, the exit stamp's pixels, the
pocket rule (`PocketStats::to_markdown`), the cut caps and the exit door
twins, the context run; the town picture's lines
(`TownMapStats::to_markdown`), the city line and every entrance with its
label width in the label font. The gallery gets `townmap-<stem>.png` and
`townmap-<stem>-3x.png` (the engine's triangles drawn on it).

## 13. Logic-only builds and scripted storyline tests (2026-12-04)

Quest logic tested end to end in the headless engine in seconds:
`--logic-only` builds a layer without drawing it (`mojave_convert::logic_only`),
and `mojave-convert test-story` plays a declarative scenario over it
(`mojave_convert::story`).

### 13.1 The logic-only build

`--logic-only` on `map` and `all` (`Inputs::logic_only`; a layer file only,
a one-map slice is refused). The layer is **planned exactly as a rendered
build** (`layer::plan`: windows, spacings, references, levels, hub pockets,
links, open hexes, routes). Then:

- **Objects.** Each elevation's slicer run (`map_slicer::slice_with`) gets
  only the references that can be objects (`logic_only::run_references`:
  the item, door and container kinds; on a painted map the backdrop
  settings' interactive forms and kinds, which is the slicer's own rule;
  elsewhere the builder's interactive set and terminals; and every static
  within the twin reach of a teleport door), and a renderer that draws
  nothing (`logic_only::StubRenderer`: one 8 by 14 grey box standing on
  the anchor). The slicer's own classification, skips and anchor rule give
  every object its hex; the art is one placeholder entry per list.
  With the declutter pass off (the New Vegas default, so the builder's
  interactive set would be empty), a logic-only build hands the builder
  as interactive every activator or furniture reference (`ACTI`, `TACT`,
  `FURN`, not a trigger volume) that a quest target or a script names
  (`map::logic_only_usable` over `backdrop_stage::activation_named`, in
  `map::apply_declutter`): a console a quest sends the player to stays an
  object to use. A rendered build with the pass off is unchanged.
- **Skipped:** the estimate (each run gets the whole budget), the
  lower-level context, the ground and terrain (every square is the blank
  tile), the backdrop composition (no backdrop rows), previews, the items
  page, the town picture's models and land (a flat frame; the markers are
  placed by the same rule), item renders (every item takes the catalogue's
  placeholder).
- **People.** `all` replaces the critter stage with
  `logic_only::critter_stage`: the same actor index (an actor the rendered
  stage would draw at its level and `only` selection, `critters::
  placeholder_index`) pointing at one placeholder set (a grey figure; stand,
  a two-hex walk, every combat animation filled from the stand, 14.21), under
  `<out>/critters-logic/`. A creature selected by `only` gets the set
  whatever its art and the level (`placeholder_index`), and the map stage
  places it as a plain critter (no fighter figures) on every map, not only
  on painted ones (`map::critter_inputs_into`): a talking robot or a
  terminal screen that speaks has its dialogue program.
- **Object ids.** `map_builder::LayerOptions::object_id_base =
  Some(logic_only::OBJECT_ID_BASE)` (2^20, map `m` from `m * 2^16` higher;
  default `None`: ids from 1 as before). The engine numbers the player and
  every object it makes in play from 1 and renumbers a loaded map's object
  whose id is taken, so ids from 1 shift on load.
- **The code's items** (`catalogue::code_items`, the simulation module's
  build) are kept in `<out>/cache/code-items/<key>.json` (key: the
  extract's manifest, `sim::TRANSPILER_REVISION`, every reference's form,
  base and kind); a rendered build neither reads nor writes it.
- **Marked:** the map stage key and every per-map key start with
  `logic_only::KEY_TAG` (`logic-only-3`), so neither kind of build ever
  takes the other's output; `vault-mod.toml` names the layer
  `"Mojave Foundry: <name> (logic-only)"`; `map-report.md` says so after its
  first lines; `<out>/logic-only.txt` is written (and removed by a rendered
  build of the same directory). The simulation stage's key holds the map
  key, so it differs too.
- **Unchanged when off:** with the flag off no code path changes (the
  Goodsprings and Prospector Saloon baselines stay byte-identical). The
  plan's whole-records questions are now asked once per process
  (`cache::records_memo`: the referenced set, the naming facts, the quest
  items), the same answers faster.

**Fidelity** (what a logic-only build has that a rendered build of the
same layer has): every placed person, item, door, container, terminal,
exit grid, link, ladder, trigger, marker, and after the simulation stage
every program, `[[readers]]` and `[[scripts]]` row, with the same hexes
for what stands where its reference stands (doors, containers, terminals,
activators, items). What differs:

- the painted walls and sliced statics do not block (no geometry is
  painted): the walkable sets are supersets of the rendered ones (Megaton
  1,047 against 1,037 hexes on the plaza), so what the builder derives from
  walkable hexes can land elsewhere: a town-map entrance's arrival hex (6 of
  15 in Megaton, all into interiors), a presence copy's or an item's hex
  where the builder moves it to walkable ground (11 objects in Megaton, 38
  in Rivet City), a ladder or a component closed as unreached;
- an object the rendered build drops because its render is empty (small
  items, wall posters seen edge on; 48 in Megaton, 26 in Rivet City) is
  placed;
- PIDs, object ids and global indices are the build's own (the index below
  names them).

### 13.2 `test-story`

```
mojave-convert test-story --layer <layer.toml> --scenario <story.json> --engine <vault-platform>
  --fo3|--fnv|--game-dir <dir> --f2 <dir> --out <dir> [--built <dir>] [--standalone]
  [--keep-sim] [--jobs N] [--timeout SECONDS]
```

Without `--built` it builds the layer logic-only into `--out` (`all
--logic-only`, then the simulation stage again unless `--keep-sim`); with
it, the given build is only read. It writes `<out>/story-index.json`
(13.4) and `<out>/story/<scenario name>/`: `table.txt`, `story-report.md`,
`evidence.json` (every probe value and outcome), `input.jsonl` (the input
log), `probe.asm`, `engine.err` and `engine.out`, `final.png`, and `run/`
(the run directory). It prints the checklist and exits non-zero when any
check fails, the engine fails or the scenario does not parse or resolve.

### 13.3 The scenario

JSON: `name` (required), `description`, `game` (`fo3`/`fnv`, checked),
`start_map` (a stem; the layer's start map when absent), `premade` (0 to
2, the selection screen's Right presses), `no_shortcuts` (a played run,
2026-12-15), `steps`. Each step: `do`, an optional `name`, an optional
`wait` (ticks of 16 ms after it). Unknown keys, wrong types and values out
of range are errors naming the step.

**Shortcuts** (`docs/beta.md`) are the steps a player cannot take:
`teleport`, `goto_map`, `set_skill`, `give_item`, `equip_item`,
`unequip_item`, `kill`, `set_global`, `set_quest_stage` and
`set_area_known`.
- With `"no_shortcuts": true`, loading refuses each one with an error
  naming the step.
- The table's last line counts them: `shortcuts: <n> of <m> steps (<do>
  <count>, ...)`, or `shortcuts: none (a played run)`.
- `exit` is not counted, but its debug teleport sets the player two or
  three hexes from the grid. A played run therefore walks to the grid
  first, so the teleport moves the player only a step.

| `do` | Fields | What it sends |
|---|---|---|
| `wait` | `wait` | ticks |
| `teleport` | `near` (REF) or `hex` [+ `elevation`] | debug teleport of the player: beside REF (a walkable neighbour, else a free neighbour, else a walkable hex within 4; never an exit grid), then Home |
| `walk` | `near` or `hex` | the agent's walk (the engine's route) |
| `use`, `talk`, `look` | `target` (REF) | the agent's interact with that verb, as a click on it |
| `pickup` | `target` (REF) | the agent's interact with the pick-up verb: a placed item into the inventory (a note item's `pickup_p_proc` adds the note). Using a carried item from the inventory is not offered: the pinned engine's inventory use of a carried item runs no `use_p_proc` (13.7); a note is read by `use` on it where it lies |
| `dialogue` | `choice` (1 to 9) or `"end": true` | the agent's dialogue option, or Esc |
| `reader` | `entry` (1 to 9) and/or `label` | the agent's reader entry (its number key); a label resolves when one reader has it and no conditional entry stands before it |
| `close` | `times` (default 1) | the agent's Esc |
| `key` | `key` (winit name) | a key press |
| `click` | `x` (0 to 639), `y` (0 to 479) | a left click at a point of the 640x480 screen: the pointer moves there, the left button is pressed and released (replay `pointer_moved` and `pointer_button` records). With `to_x` and `to_y` the pointer moves there before the release, a drag, as an item is put into a hand on the inventory screen. For a screen's own buttons, such as the character editor's tag, trait and S.P.E.C.I.A.L. buttons. Played, not a shortcut |
| `fight` | `expect` (`won`, `ended`, `died`, `timeout`, `no_combat`; optional), `max_ticks` (default 6000), `wait_for_combat` (default 300) | the engine's replay `fight` command (engine `3b6bc25`, SPEC-021 Revision 5): it waits for combat, then the autoplay tactician plays every player turn until combat ends. Played, not a shortcut. A check as well as an action: the engine's `fights` row for the record must have the `expect` result, or without `expect` show the player alive (`won` or `ended`); `expect` `alive` also takes `no_combat`, for a place where a patrol may or may not attack. `repeat` (1 to 50, only with `alive`) plays the step that many times, to clear a place whose enemies come one by one. `end_combat` true (only with `repeat` 2 or more): after every fight but the last the player presses Enter, the engine's "end combat", which it grants when no enemy acts. A `timeout` there passes, since two sides that see but cannot reach each other would trade empty turns for ever (the tactician never asks by itself); after the last fight it still fails. The row shows the rounds, ticks, player HP and the number killed |
| `goto_map` | `map` [+ `near`/`hex`] | debug map transition (the pinned engine refuses map numbers of 65 and above, 13.7) |
| `exit` | `to` (a stem, `town_map`, `world_map`), `via` (REF of a door, optional) | debug teleport two or three hexes from an exit grid of the current map that leads there (with `via`, a grid of that door's link when several lead to the same map), then the agent's walk onto it |
| `town_entrance` | `label` | the agent's town map entrance (its slot in `data/city.txt`) |
| `travel_area` | `area` (AREA), `entrance` (a slot) or `entrance_label` (the entrance's label; not both, both optional), `wait` | world map travel to the area and entry into it (below); a check, not only an action. A label names the same entrance on a hub build and a whole-world build, whose slots differ; an area entered on another area's map passes when the player stands on its entrance map |
| `set_skill` | `skill` (name or 0 to 17), `value` | the probe raises the skill to at least the value |
| `give_item` | `item` (form key) | debug item into the inventory (`count`) |
| `equip_item` | `item` (form key), `wait` | a probe press of its own that has the player put the carried item on as a script can: the carried object of its PID (`obj_carrying_pid_obj`) wielded with `wield_obj_critter` (armour is worn, anything else goes to the active hand), unless it is on already; then the press reads its slot and count. The step passes when the item is worn or held after the press; the step's `wait` follows the press |
| `unequip_item` | `item` (form key), `wait` | the same, taking the item off: sfall's `unwield_slot` empties the slot holding it (the item stays carried, art and stats repaired as `inven_unwield` does); passes when the item is neither worn nor held after the press |
| `set_global` | `global` (name or index), `value` | debug global |
| `set_quest_stage` | `quest`, `stage` | debug: the quest's stage global, and its done bits of every stage up to it (no stage script runs) |
| `set_area_known` | `area` (AREA) | a probe press of its own that marks the area known (`mark_area_known(0, area, 1)`, as a `ShowMap` of its marker does), then reads its state back: the step passes when it reads known (act-boundary state) |
| `assert_quest_stage` | `quest`, `stage`, `compare` (eq, ne, ge, gt, le, lt; default eq), `done` | the stage global (the highest stage set), and the stage's done bit |
| `assert_gvar` | `global`, `value`, `compare`, `mask` | a global |
| `assert_map` | `map` | the player's map |
| `assert_inventory_has` | `item`, `count` (default 1, at least) | items the player carries |
| `assert_message_contains` | `text` | **unsupported** (13.7): fails with the reason |
| `assert_zero_refusals` | | no engine line that says something was refused so far (debug commands' refusals fail their own step; a world diagnostic of a layer script `refused at load`, which then never runs, counts) |
| `assert_visible` | `target` (REF) | a placed entry of the target on the player's current map is in the world, on the player's elevation, its hidden flag clear (below) |
| `assert_area_known` | `area` (AREA), `known` | whether the area is known on the world map (what `mark_area_known` sets), as `metarule(17, area)` reads it |
| `assert_equipped` | `item` (form key), `equipped` (default true) | whether the player wears or holds the item: its slot, the first of `critter_inven_obj(dude_obj, 0..=2)` (the worn armour and the active hand: the engine gives no other hand of the player) holding an object of its PID |

A REF is a form key (`fallout3.esm:003f91`; it also matches a presence
copy `<form>@<map>`), `editor:<EditorId>` or `base:<EditorId>`, resolved in
the index preferring the current map, then a shown object. Consecutive
assertions share one checkpoint. An AREA is an area number of the layer's
`data/city.txt`, or a name: its `area_name`, or, when the build directory
holds a `world-areas.json` (the whole-world partitioner's table, schema 1),
an area's map marker editor id (with or without `editor:`) or form key. A
name that is not on the world map, or names two areas, stops the plan.

**`assert_visible`.** Every placed entry the REF names (an original and
its presence copies, `presence_of`) is a candidate; the probe looks each
candidate's engine id up among the world's placed objects (13.6) and the
check keeps the candidates of the map the probe found the player on. It
passes when one of them is found with its PID, stands on the player's
elevation and has the hidden flag (0x01, which `set_obj_visibility` sets)
clear: the engine neither draws nor picks a hidden object, while the
autoplay agent's `interact` reaches it all the same, so a `talk` alone
does not show that a player could click it. A target with no entry on
the player's map, an id no placed object holds, an id held by an object
of another PID, a hidden one or one on another elevation fails, with each
candidate's state in the detail.

**`travel_area`.** Compiled as a player travels: a probe press (the
area's known state); from a map, the debug teleport beside an exit grid of
the current map to the world map (0 or -2), else to the town map (-1),
and the agent's walk onto it; on the town map, a click on its Town/World
button (pointer records at (527.5, 446.5) of the 640 by 480 frame); on the
world map, the agent's `travel_to` the area (a journey when the party is
elsewhere, the entry when it is in the area), `wait` ticks (default 600),
`travel_to` again 30 times, 200 ticks apart, as a player clicks the town
again (it enters an area whose circle holds the party; outside the
circle, where the engine's 16-pixel jitter of the destination can end a
journey, a short journey to a new point; refused, so harmless, once a
screen other than the world map is in front), 60 ticks;
then the agent's `town_entrance` of the entrance's marker (the entrance
given, else the first one `On` in `city.txt`; its marker is its position
among the entrances on at the start that have one; refused when the
engine entered straight onto a map, area state 1); 240 ticks; a probe
press (the map, its area). It passes when the area was known before and
the player is then on a map whose area (`metarule3(111)`) is the area, and
on the entrance's map when the build has that map. An entrance that is
not in `city.txt`, is `Off` at the start or has no marker stops the plan.
A map with no exit grid to the world map or the town map is left first
through its doors (`story::plan::way_out`, 2026-12-05): along the fewest
exit grids (the index's order breaking ties, at most 4 maps) to a map
that has one, each taken as an `exit` step takes it (the detail names
each); a map from which no such way leads stops the plan. A whole-world
build's interiors have no town-map exit, so a travel from one walks out
to its exterior first. The engine loads an area's first entrance
directly the first time it is entered from the world map (area state 1)
and shows the town map afterwards (state 2).

### 13.4 `story-index.json`

Schema 1, from the build's own files: `game`, `logic_only`, `layer`,
`start_map` (the manifest's first `[[maps]]` row); `maps` (stem, number,
file); `globals` (every `data/vault13.gam` name: index, initial value);
`quests` (per quest editor id: `stage`, `flags`, `done`, `pend` global
indices of `MF_QUEST_<Q>_*`, and `stages`, the quest record's stages
decoded from the MIR as the transpiler reads them; a stage's done bit is
its position in that list, 31 to a global); `references` (every placed
reference of `map-placements.json`: map, elevation, hex, object id, PID,
kind, hidden, presence copy); `items` (`map-sim.json`'s item PIDs); `exits`
(every exit grid of the written maps, read back with the engine's map
parser: map, elevation, hex, destination map, stem, hex, elevation; -1 is
the town map, 0 and -2 the world map); `town_entrances` (the hub area of
`data/city.txt`: slot, label, map, elevation, hex); `areas` (every area of
`data/city.txt`: number, `area_name`, `start_known`, entrances with slot,
on, label, map stem, elevation, hex and whether it has a town map marker;
`marker` and `editor_id` from `world-areas.json` when the build has one); `readers` (every
`data/readers/*.toml`: kind, entries with label and whether conditional);
`first_load_ids` (per map, the engine's ids of its objects when it is the
first map loaded after the new game: `story::index::engine_ids`); `notes`.
The walkable hexes of `map-sim.json` are read but not written, and so
are the **occupied hexes**: per map and elevation, the hex of every object
of the written map (read back with the engine's parser) that is not flat,
not marked non-blocking and not an exit grid. A teleport beside an object
(`teleport near`, the setup of `use`/`talk`) takes a walkable neighbour
that is no exit grid and no placed or occupied hex first, then a walkable
hex within 4 steps that is no exit grid and not occupied (2026-12-15: the
engine refuses a teleport onto a hex a blocking object stands on, such as
a person beside the target), then a walkable neighbour that is no exit
grid, then a free neighbour; never an exit grid (the engine takes the
player off the map at once). `exit` starts two or three
steps from the grid on a free hex (walkable, no grid, not occupied), at
two steps with a free hex between it and the grid first; with `via`, the
grids nearest that door first; when the player's elevation has no grid
that leads there, a grid of the map's other elevations (the detail names
it). An `assert_map` makes the asserted map the plan's current map, so
that the steps after a transition the plan does not make (a script's
`MoveTo`, an elevator's menu) act on it.

**Object ids in a rendered build.** The engine inserts a loaded map's
objects in elevation and file order, each followed by its inventory, and
gives an object whose id is taken (the player holds 1) the next free id.
The runner replays that rule for the map the game starts on, with only the
player in the world; on later maps it uses the ids as written, except 1.
An object the player picked up earlier that holds an id a later map uses
would shift that map's ids, which the runner cannot know. A logic-only
build's ids never meet the engine's own.

### 13.5 Driving

`story::plan::compile` (pure) makes one input log in the engine's
`--replay-inputs` format: a 640 by 480 surface, the `mod_stack` record (the
layers whose manifests turn scripting on: the build's and the probe's, with
their manifests' FNV-1a), the enhanced settings (fixed 640 by 480 view), the
new game's keys (Space, Space, N, Right per premade, T, Space, 100 ticks
apart, then 300), then each step's records: the autoplay agent's logged
actions (`kind: bot`: `walk`, `interact`, `dialogue`, `reader_entry`,
`close_screen`, `town_entrance`, `travel_to`), pointer records (the town
map's Town/World button), debug commands (`teleport_object` of the
player, object 1; `teleport_map`; `spawn_item`; `set_global_var`), keys, and
F8 at each checkpoint and skill setting. One replay: `--replay-inputs
input.jsonl --replay-frame final.ppm --game --game-profile fallout2
--sfall --preset enhanced --master-dat --critter-dat --mod-list
load_order.toml`, `RUST_LOG=info,vault_debug=debug`, in `run/` where
`mods/mojave` mirrors the build's layer with hard links (the engine refuses
symbolic links in a loose mount; the build is never written),
`mods/play-start` holds `ddraw.ini`'s `StartingMap` and
`mods/story-probe` the probe.

### 13.6 Observing

A replay keeps its saves in memory (no saved game reaches the disk), and
the engine dumps no state but a digest. So a generated manifest-scripting
layer (`story-probe`, SPEC-024a) puts `emit::probe`'s program on
`HOOK_KEYPRESS`: on each F8 press (scan 66, no game action) it counts the
press, raises the skills that press sets, marks known the world map areas
that press marks (`set_area_known`), and writes to the mod log, which
the engine prints on stderr (target `vault_debug`, prefixed
`story-probe: `): `probe <n> begin`, `set <n> <skill> <before> <after>`,
`map <n> <map> <elevation> <hex>` (`cur_map_index`, the player's
`elevation` and `tile_num`), `g <n> <index> <value>` (`global_var`) per
global an assertion names, `p <n> <pid> <count>`
(`obj_is_carrying_obj_pid`) per item, `s <n> <skill> <value>`, `a <n>
<area> <0|1>` (`metarule(17, area)`) per area an assertion or travel
names, `w <n> <area>` (`metarule3(111)`, the current map's area) once a
travel is in the scenario, `o <n> <id> <found> <pid> <flags> <elevation>
<hex>` per object id the press looks up, `e <n> <pid> <slot>` per item
an `assert_equipped` or equip step names (0 worn, 1 or 2 held, -1
neither), `probe <n> end`; before its reads, a press that puts an item on
or takes it off writes `eq <n> <pid> <on> <slot before> <slot after>` (a
probe that takes an item off uses sfall's `unwield_slot` and, like one
that looks up objects, loads only in the engine's sfall mode). An object is
looked up with sfall's words (`list_begin(9)`, `list_next`, `list_end`,
and `get_object_data` at 0x00, 0x64, 0x24, 0x28, 0x04: the engine's own
object record, so the flags are what `set_obj_visibility` left); the world
holds the current map's objects only. A probe with objects to look up is
assembled with the range those words stand in and loads only in the
engine's sfall mode, which every run has (`--sfall`); one without is as
before. The key reaches the hook whatever screen is open (a reader, a
dialogue, the town map, the world map). `story::evidence::read` takes those lines, every `debug command
applied`/`refused` in order (the n-th is the n-th debug record), `world
diagnostic` lines, `interactive map preview loaded` (the session's first
map only), lines saying something was refused, error lines and the end
(`replay finished`); `evaluate` makes one row per step and one for the
engine (exit 0 and finished). A step's verdict: DONE (an action sent, no
debug command of it refused), PASS, FAIL, or UNSUPPORTED (counted as a
failure).

### 13.7 What the pinned engine (`73a02a7`) does not offer headless

- no message-window text in any output (`assert_message_contains` is
  unsupported);
- no outcome of an agent action in a replay (a refused walk or interact
  leaves no line; only its effects show), and no state of the screen in
  front (whether a reader or dialogue is open, its page);
- the debug map transition accepts map numbers 1 to 64 only (a Fallout 1
  bound), so a converted map (150 and above) is reached through its exit
  grids or the town map;
- map object ids are not stable: an id taken by an object of the world
  (the player is 1, its starting inventory, what it carries) is
  renumbered when the map loads;
- no saved game from a replay (saves stay in memory);
- no way for a script to tell the town map from the world map (both set
  `get_game_mode`'s world map bit): `travel_area` cannot show by itself
  that its Town/World click reached the world map (a run that stops there
  shows it in `final.png`; it did on the Megaton hub);
- no debug command or key opens the world map, and no agent action
  presses a screen's button: the town map's Town/World button is clicked
  with pointer records;
- a journey on the world map can meet a random encounter, which takes the
  party to an encounter map (the travel then fails: not in the area; a
  whole-world layer turns every encounter off, 14); an
  agent action's refusal (an area not known, a screen not open) leaves no
  line, so the travel's probes judge it;
- the autoplay agent's `interact` does not refuse a hidden object (a
  player's click cannot reach one), hence `assert_visible`;
- no agent action equips an item (the inventory screen is the player's
  way, and it runs no item procedure): `equip_item` and `unequip_item` do
  it as a script does, through the probe;
- the agent's `use_item` of a carried object does the engine's default
  action and runs no `use_p_proc` (measured 2026-12-05: a carried
  holotape does not open), so the scenario has no step for it.


## 14. Whole-world layers (`mojave-convert world`, 2026-12-04)

One layer per game with no hand-written layer file: `mojave_convert::world`
partitions the whole world of the master plugin into map windows, interior
maps and world map areas, writes a layer file, and builds it with the
ordinary stages. The module notes of `world` (and of `world::partition`,
`world::project`) are the rules in full; this section is the interface.

### 14.1 Inputs

- **The world file** (`slices/world/<game>.toml`, `world::WorldConfig`,
  unknown keys refused): `name`, `game`, `plugins`, `main_worldspace` (the
  world map's worldspace), `skip_worldspaces` and `skip_interiors` (editor
  id globs, `*` and `?`, case folded), `start` and `start_known` (area
  filters), `max_windows_per_worldspace` (4), `quest_window_min_points` (4),
  `quest_anchor_min_points` (1), `discovery_radius` (16384),
  `max_quest_windows` (96), `[classify]` (`hub_min_covered_share` 0.08,
  `hub_min_interiors` 8, `level_gap` 160 units, `sample_spacing` 64 units),
  `[layer]` (`presence_copies`, `sim`, `close_unreached`), `[all_maps]`,
  `[[override]]` (`area` filter, `layer`, `kind`, `name`), `[sim_options]`.
  No town, quest or form id is in code: every name the partition needs is
  here, and the kind of an area is measured unless `kind` says otherwise.
- **An area filter** matches an area's name, its markers' editor ids, form
  keys and names, and its worldspace's editor id.
- **The facts** (`world::facts::WorldFacts`, plain data): worldspaces
  (editor id, name, parent, `MNAM` world map cells), map markers (`XMRK`
  references with their `FULL` name), interior cells (with the extract's
  interior id, reference and navmesh counts), clusters from the storyline
  audit's door graph (`audit_story::world::door_graph`, now shared: interior
  cells joined by teleport doors, each cluster's doors to a worldspace with
  their locks, the anchor marker), doors between worldspaces, exterior
  references (quest: named by a script's `SCRO` or an objective target;
  named person: a named NPC or creature base placed once; door; `quests`:
  the editor ids of the quests whose own data names it, below), and every
  kept exterior cell's navmesh triangles.
- **Quest anchors** (`world::facts::quest_anchors`, 2026-12-04): a
  reference a quest itself names: a result script of one of its stages, a
  target of one of its objectives, its own attached script, a result script
  of its dialogue (an INFO's quest, else its topic's quests), or the place
  or target of a package any of those names. An object's own script does
  not make one (it makes a "quest" reference, as before).
- **The limits** (`world::partition::Limits`, from the Fallout 2 install):
  the first map number a layer may use (the base `maps.txt`'s highest record
  plus one, at least 66: 151 here), the base `city.txt`'s area numbers (49),
  the map window's side for the default dials.

### 14.2 The partition (`world::partition::partition`, pure)

- **Windows.** One per map marker of a kept worldspace, centred half way
  from the marker to the mean of the doors, quest references and named people
  within a window of it, the marker at least 8 % of the side from every
  edge; placed in order of importance (clusters anchored to the marker, then
  content, then form). A window never overlaps one placed before: it moves
  to the nearest centre abutting the placed windows that keeps its marker
  inside; else its marker joins the placed window holding it (else the
  nearest) as an alias (one area; every alias's `ShowMap` marks it). An
  override's layer windows are placed first and never moved. A worldspace
  without a marker gets windows over its quest content (each on the most
  content no earlier window holds). **Quest windows**: then, in every kept
  worldspace, while some window would hold at least
  `quest_window_min_points` content points no window holds, a window there
  joins the area of the nearest marker window. **Anchor windows**
  (2026-12-04): then, in every kept worldspace, while quest anchors stand
  that no window holds and windows remain (`max_quest_windows` counts both
  kinds): the seed is the anchor whose window holds the most anchors, then
  the most other content; its window is centred on the anchors around it,
  else at the centre (abutting the windows it meets, or on a lattice of
  quarter reaches about the seed) that holds the seed by the marker margin,
  overlaps no window and holds the most anchors; else the nearest window
  that is not an override's **moves** to take it (at most half its side on
  each axis, `partition::NUDGE_SHARE`, keeping every marker it held,
  inside and by the margin when it was, every door, quest reference, named
  person and anchor it held unless another window holds it, and meeting no
  window); else a window holding the seed near its edge (a fiftieth of the
  side in); else the seed is spent. A window needs
  `quest_anchor_min_points` anchors (0: none). Each joins the nearest marker
  window's area; a quest or anchor window that holds doors into interiors
  joins the area of the marker those interiors anchor to instead (most
  doors; 2026-12-22, `layer-32`: the Fort's weather station had been Lake
  Mead Cave's, out of reach on foot and by the Fort's town map). Nothing else: no map is ever made for wilderness. The
  report lists every anchor still outside, with its quests, and the count
  by quest (`LeftOut::quest_anchors`). Measured (2026-12-04): Fallout 3
  26 anchors outside every window before, 8 after (one of a main quest);
  New Vegas 181 before, 104 after (most stand in gaps narrower than a
  window between windows that cannot move).
- **Areas.** One per marker window (named after its named marker with the
  most anchored clusters, then nearest the centre), one per worldspace
  without a marker (its windows its maps). An area with no entrance is no
  city (its maps stay, of no area).
- **Interiors.** Every cell of every cluster is a map, except a cell with no
  navmesh (left out: the map stage has no floor) and `skip_interiors`. A
  cluster with a door standing in a window is that window's area's
  (`Entry::Door`, linked by its doors); one whose doors all stand outside
  every window is its anchor marker's area's (`Entry::Remote`, entered from
  the town map); one with no door to a kept worldspace is **isolated**
  (built and registered so that a script's `MoveTo` resolves; no area).
- **Kind** (`world::partition::measure`): on the area's first exterior
  window, sample points every `sample_spacing` units; a point is walkable
  when a navmesh triangle covers it, covered when the heights over it hold
  two or more walk levels (more than `level_gap` apart). **Hub** when the
  covered share is at least `hub_min_covered_share` and at least
  `hub_min_interiors` interior cells have a door in the window; else
  **open**; **interior** without an exterior window. Measured (FO3, FNV):
  Megaton 10.2 % covered, 17 interiors (hub); Rivet City 6.8 %, 4 (open);
  Goodsprings 0.0 %, 9 (open); Novac 0.8 %, 16 (open).
- **Entrances** (at most 32): every exterior map of the area; a hub adds
  every interior with a door to the outside, an open area every remote
  interior; never an interior whose doors out are all locked or keyed (a
  town-map entrance would pass the lock). The rest are reached by their
  doors.
- **Overrides.** `kind` wins over the measure. `layer` plugs a hand-tuned
  layer file in: its exteriors' windows, keys and stems (fixed windows), its
  interiors' stems and keys, its `[readability]` and `[all_maps]`, its
  `[sim_options] team_factions` (merged); its `hub`, `render_target`,
  `[backdrop]`, `[routes]`, `hub_options` and layer keys are not applied (one
  town-map hub per layer is the hub machinery's limit, 12.6), and never the
  kind.
- **Subset** (`--areas`): the areas the filters match and their maps; no
  isolated map; a door into a map left out is a stub map of the layer (no
  dangling map number); a start outside the subset falls back to its first
  area.
- **Caps** (`world::partition::check_caps`): the maps plus the estimated
  stub maps (doors of built maps into cells no map is built from) within
  `MAX_MAP` (999) from the first map; the areas within the free area numbers
  (`MAX_AREA` 999); 32 entrances an area. Over a cap the partition fails
  with `PartitionError::Cap` naming the limit, its constant, what is needed
  and what is available.

**Nudges and narrower anchor windows** (`world::partition::nudge`,
`fit_smaller_anchor_window`, `PlannedMap::window_side`, 2026-12-15): when a
full-side anchor window does not fit with the marker margin, `nudge` tries
edge clearances of 8%, 2% and 0.5% of the window's side: first moving one
window that is not an override's without meeting any other, then shifting
one movable neighbour out of its way when both stay within `NUDGE_SHARE`
(half their side), meet no third window, and keep every marker, door,
quest reference, named person and anchor they held. When no full-side
placement or nudge holds the anchor, `fit_smaller_anchor_window` fits the
largest square window that overlaps none, down to
`MIN_ANCHOR_WINDOW_SIDE` (4,000 source units, in steps of 200 so that
`units_per_hex = side / 200` is exact, between 20 and 280), and
`world::layer_text` writes that map's `readability.units_per_hex`.
A moved window also keeps each exterior teleport door that sat within
`DOOR_KEEP_SHARE` (16% of the side, rows and columns 32 to 168 of 200, in
camera reach) of its edge-free middle inside that margin, so a nudge never
pushes a door into the outer border where the player cannot click its
grid.

### 14.3 The world map (`world::project`)

Each worldspace's offset onto the main one: the median displacement of
the doors between them (breadth first through other worldspaces), else of
an interior cluster's doors into both, else its parent's; none leaves its
areas unplaced (drawn along the bottom edge, listed). The main worldspace's
`MNAM` cell rectangle (else the areas' extent) maps onto the world's pixels
(`data/worldmap.txt`'s size) at one scale, north up, inside a 60-pixel margin;
an area beyond the rectangle is drawn on its edge (listed). Each area sits
at its first marker (or its first window's centre), moved to the nearest
free pixel (rings of 2 pixels, at most 240) when its circle (Small, radius 7)
would meet another's; `world::finish` then grows each circle as far as its
neighbours allow (14.4, Finish).

### 14.4 Outputs and the build

In `--out`: `world.layer.toml` (generated; `world = "world-plan.json"`,
`close_unreached = false`: a world is reached through the world map, not
from the start map's links), `world-plan.json` (the partition, serde of
`Partition`), `world-areas.json`, `world-report.md`. Without `--plan-only`
the layer is built as `all` builds a layer file, with the mode flags given.

- **One area per marker** (owner decision, 2026-12-04). A marker standing
  in another marker's window (it shares that window: the placement could not
  give it its own) still gets its own area: named after it, at its own
  projected place on the world map, its `ShowMap` marking it, after every
  window's primary area in the table (`Area::satellite_of`). Its one
  entrance is the window's exterior map at the marker
  (`Area::entrance_marker`): the walkable hex nearest the marker inside the
  engine's view border, on the marker's elevation (`layer` computes it before
  `world::finish`; without one, the map's own entrance). The window's
  interiors stay with its primary area (the area the window was placed for);
  no interior is split between the areas of one window. The map belongs to
  the primary (the lowest area naming a map owns it, SPEC-018 §5.2:
  arriving there puts the party at the primary's world position);
  `emit::city::write_cities` allows such a shared entrance map for a city
  marked `shared`. A subset keeps a kept satellite's primary.
- **Generated maps.** An exterior: its window's centre (`map_center`),
  its cells with one cell of margin (`x`, `y`), `levels = "auto"` (a deck
  over a shore, walkways over a crater: each walk its own elevation, so
  that every door finds its ground), `world_exit = true` (slice key,
  `map_builder::BuildOptions::world_exit`, default off elsewhere: one
  town-map exit beside the entrance, the way off the map that
  `test-story`'s `travel_area` takes; the town map's Town/World button leads
  to the world map) and `entrance` at the window's centre (a
  door on the window's edge can lie outside the engine's view border, and a
  map whose entry hex does is refused at load). An interior: `interior` (the
  extract's interior id), `storeys = "auto"`, `place_disabled`, and
  `[readability] fit_view_border = true` (its walkable extent centred in the
  view border: a big cave's entrance by its first door otherwise lies
  outside it; ten such maps did not load before). An
  override's keys go over these; never its window, cells, stem or
  worldspace.
- **The world's storey rule** (`layer::world_storeys`, 2026-12-04; a
  world layer's interiors without `storey_floors`): a storey of less than
  `layer::LANDING_HEXES` (24) hexes of the window joins the storey a
  connector leads to from it (the largest such, repeatedly): a stair head or
  a door's step is walked with the floor it serves (a storey walks its
  floors' triangles at any height; a map left with one storey walks them
  too), never an elevation of its own whose few hexes the door's grids take
  (Big Town's clinic basement and Tranquility Lane's Rockwell basement
  failed so). Each teleport door belongs to the storey holding the floor
  nearest its height; at most three storeys are kept, those holding a door
  first, then the largest, in height order (a door on a storey left out
  left its link one way: Raven Rock's level 3 had both its doors on storeys
  left out); a door's elevation is its storey's when kept, else the kept
  storey nearest its height; the entrance storey is the first door's. A
  kept storey's ceiling cut stops under the next *kept* storey only (a
  storey left out between them is sliced with the one below), and a door of
  the storey standing outside its slice's height band (on a joined landing,
  above the cut or under the floor) is handed to the slicer on the storey's
  floor (`layer::doors_onto_floor`; its source height stays in every other
  use), so that it is placed and linked: a door the slicer left above the
  cut had no exit, and its partner's link was one way. Other layers keep
  the three largest, as before.
- **Arrivals** (`LayerOptions::arrivals_in_view`, set by a world layer):
  every link's arrival inside the engine's view border when one can be
  (9.7, "Wave N+3B rules").
- **Usable objects** (`layer::world_objects`, 2026-12-04; a world layer's
  interiors, and its exteriors, whose slices carry `world_exit`): whatever
  the declutter table says (a generated slice has none: the profile is
  off, and the interactive set was empty), every reference of the scene
  that a script, quest, terminal or package names
  (`Records::referenced_refs_all`), whose base carries a script, or whose
  base is an activator, talking activator, terminal, container or
  furniture, or an item or door kind, joins `BuildOptions::interactive` (a logic-only build
  places exactly that set as objects), and every such reference of a
  usable kind or carrying a script that is not an item, door or container
  is always one scenery sprite
  (`map_slicer::SlicerConfig::object_references`, default empty: never
  flattened, sliced into wall strips or cut into landmark pieces; a
  reference a script only names, a marker or a static, is not pinned and
  the slicer's rules keep a marker off the map), so it gets its own usable scenery
  prototype, as a hub build's backdrop rule gives it (the Megaton bomb and
  a Securitron vault console were wall prototypes, which never run `use`);
  every teleport door is pinned too, and a pinned reference (a door, or
  since 2026-12-05 any usable object: the Tranquility Lane exit's
  activator lives under `effects\`) is never dropped by
  a model path skip pattern (New Vegas lost 44 doors to the
  `effects\` pattern, among them the gates of Freeside, the Strip and the
  Old Mormon Fort). `## World areas` counts the pinned references still
  written with a wall prototype (none of the usable kinds or scripted
  references on either world; a static a script only names, to enable or
  disable it, may stay wall strips: 294 Fallout 3, 269 New Vegas). A world exterior also
  places the people the data starts disabled, hidden (`map::critter_inputs_into`;
  an interior's `place_disabled` keeps placing them shown).
- **A marker no window holds** (it joined the nearest window) standing
  within half a window of a door to another worldspace (a town's gate,
  `WorldFacts::crossings`) enters on the map holding that door's far side,
  at the map's own entrance, not on the far window it joined (New Vegas's
  Freeside North Gate entered 10,000 units off).
  A teleport door that carries a script or that a script names is a
  **door stand** (`BuildOptions::door_stands`, default empty): when its
  exit grid takes every walkable neighbour, its last hex is left off (a
  grid of one hex moves to the walkable hexes one step beyond it), a hex
  to stand on and use the door from.
- **People** (`BuildOptions::place_every_critter`, default `false`; a world
  layer sets it): a critter with no free walkable hex within its search
  radius takes the nearest free walkable hex further out on its elevation,
  ring by ring; the report lists anyone still skipped (no walkable hex at
  all, dead, another elevation).
- **Doorsteps** (a layer of several maps): a door with no doorstep on its
  outer side within `door_reach` takes the nearest walkable ground on any
  side within four times the reach, at least 16 steps
  (`exits::door_grids`); and with `arrivals_in_view`, an arrival whose disc
  around the partner door holds no walkable hex takes the nearest one
  within 64 steps (the Museum of Technology's front door had none, and its
  link was lost).
- **Cells of a hex** (`map-sim.json`, `MapFacts::cells`,
  `placements::cell_runs`; a world layer's exteriors): per source cell of
  the map (form key, editor id, grid x and y), the hexes whose centre's
  source point lies in it, as walkable runs are written (`"a-b c d-e"`,
  every elevation alike): what `GetInCell` asks of the player's hex on a
  map made of many cells. Optional (serde default), schema 1 unchanged.
  The `sim` stage passes them to the lowering (`LowerFacts::cell_hexes`,
  2026-12-05): `GetInCell C` of the player, the running object or the
  action reference on such a map, when some of its cells are `C` (or begin
  with `C`'s editor id) and some not, compares the subject's `tile_num`
  with the matching cells' hex ranges (`codegen::places`); a placed
  reference's answer there is that of the hex it is placed on. Counted as
  "GetInCell, the subject's hex on a map of several cells".
- **Script holders** (2026-12-05): a trigger volume whose base's script
  runs no trigger block (`OnTrigger`, `OnTriggerEnter`, `OnTriggerLeave`)
  but code of its own (`GameMode`, `OnLoad`, `OnActivate`: a code box;
  New Vegas 123, among them the Lucky 38 penthouse's, which enables Yes
  Man's mainframe after the upload) got no program, so its script never
  ran. `layer::world_objects` names each one in
  `SlicerConfig::holder_references`; the slicer places it as one scenery
  object on the hex under its origin, drawn as one transparent pixel
  (`map_slicer::HOLDER_SOURCE`, one art entry a run), non-blocking; it
  stays listed among the skipped references as a trigger volume, and the
  layer leaves a placed holder out of the index's triggers. It gets an
  ordinary object program (a timer for `GameMode`).
  Since 2026-12-15 holders also include a scripted usable reference with
  no model that is no trigger volume, and on maps of several elevations
  each holder is placed on one elevation only (the one nearest its height).
- **Interior height clamping** (`InteriorBuild::clamp_levels`, set for
  whole-world interiors, 2026-12-15): people and scripted fixtures standing
  a little above a storey's walk band are clamped onto the nearest kept
  storey instead of being dropped.
- **Trigger elevation** (`layer::pick_trigger_elevation`, 2026-12-15): on a
  map of several elevations a trigger volume takes the elevation whose
  walkable ground meets its footprint (within its radius) and whose
  vertical slice span `[floor_z + floor_band[0], floor_z + cut_height]`,
  widened by half the volume's height, is nearest its origin; before, one
  above the walk band fell to elevation 0.
- **Approaches to usable objects** (`BuildOptions::open_object_approaches`,
  set by a world layer, 2026-12-15): maps not on the painted-backdrop target
  also run the bounded `plan::open_approaches` (`APPROACH_GROUND_MAX`, then
  an `APPROACH_MAX` pass for scripted doors still unreached), so a recessed
  console or teleport door gets at least one walkable neighbour in its
  elevation's main component.
- **Storey connectors and link islands** (`SplitOptions::floor_edge_connectors`,
  `BuildOptions::bridge_link_islands`, set by a world layer, 2026-12-15):
  `storeys::split_storeys` emits one connector for each connected
  boundary between two floors split at a height-band edge with no steep
  ramp between them; `layer::bridge_storeys` keeps every connector between
  a pair of storeys and picks the landing nearest a teleport door on each
  kept end; `passages::reconnect` falls back to
  `passages::relaxed_open_costs` (a minimal one-hex in-view path across an
  off-navmesh gap or non-door scenery) when strict passages fail; and
  `links::prune_dead_end_stairs` judges a dead end across components within
  `passage_max_length` hexes, so a stair whose landing reaches a nearby door
  or used island is kept.
- **Presence copies from script moves** (`script_actor_moves`, 2026-12-15):
  a named actor that a script moves (`MoveTo`) or gives a package
  (`AddScriptPackage`) toward a map of the layer gets a presence copy there,
  written hidden, like a copy from its own packages.
- **Usable objects never close a way** (`BuildOptions::open_pinch_objects`,
  set by a world layer, 2026-12-05): an interactive scenery object whose
  blocking hex is the only way between walkable ground on its sides, the
  source hexes of the map's people counted as taken, is written
  non-blocking (`plan::pinch_objects`; the notes name each). A chair in
  Doc Mitchell's one-hex aisle cut the house in two, so the player never
  left the exit trigger's reach. New Vegas: 27 objects.
- **Discovery guard** (2026-12-05): `mfworld.int` marks an area known only
  while `metarule(17, area)` reads 0. `mark_area_known(0, area, 1)` sets
  the state, and state 1 again on an area entered before (2) made every
  later entry from the world map load its first entrance directly instead
  of showing the town map.
- **The world's storey rule, 2026-12-05**: a teleport door belongs to the
  storey holding its floor: among the floors from 64 units above its
  origin to 256 below it (`layer::DOOR_BELOW`, `DOOR_ABOVE`: a door's
  origin can be the middle of its frame), the one whose plan box lies
  nearest the door, then the nearest in height; with none in that band,
  the nearest in height as before (the Museum of Technology's front door
  went to a gallery storey with no floor near it, and its link was one
  way). Kept storeys no stair joins, because the storeys between them on
  the connectors' way were left out, get a stair across them
  (`layer::bridge_storeys`: by the fewest connectors through left-out
  storeys, from the first connector's landing on the kept storey it
  leaves to the last one's on the kept storey it reaches; repeated until
  no such way is left; each named in the notes). A dead-end stair pocket
  (`LayerOptions::prune_dead_end_stairs`) that holds a usable object, a
  container or a person keeps its stair (`BuildOptions::keep_used_pockets`,
  set by a world layer).
- **Every usable reference is in the index** (2026-12-05): a world
  layer's placement index lists every reference `world_objects` named
  usable (the builder's interactive set) whatever its kind, placed or
  unplaced with its reason. Before, a scripted activator that no other
  script named was placed but left out of `map-placements.json` (the
  index listed scenery only when named, grouped or linked), so the `sim`
  stage attached no program to it (Fallout 3: 860 of 1,605 scripted
  activators in built interiors, among them the MQ04 failsafe objects).
- **Usable objects that start disabled** (2026-12-05): a world layer's
  usable object (`SlicerConfig::object_references`) that starts disabled
  with no enable group is a group of one (`map::apply_enable_groups`):
  handed to the slicer enabled and written hidden, so that the script
  that enables it finds it (the Tranquility Lane exit door's activator).
  Since 2026-12-23 (`layer-39`) so is an item, door or container that a
  script, quest, terminal or package names (`Scene::named_objects`): a chest
  a quest stage enables was never placed before. One that nothing names stays
  off the map, since nobody could show it.
- **Far doorsteps stand on ground** (2026-12-05): a doorstep sought beyond
  the door's reach (the four-times fallback of the doorsteps rule) only
  stands on a walkable component of at least
  `exits::FAR_DOORSTEP_GROUND` (8) hexes; a one-hex island took the
  Lucky 38's front door, whose grid then had no hex beside it.
- **Subsets keep script-reached isolated maps** (2026-12-05):
  `WorldFacts::script_links` lists, for each placed reference whose own
  script names a reference standing in another interior cell, where it
  stands and that cell; `--areas` keeps every isolated cluster a kept
  map's link leads to, repeatedly (a kept isolated map's own links too;
  `partition::isolated_reached`): the Lucky 38 control room and basement,
  Tranquility Lane. A cell reached only by a quest's or a dialogue's
  script (Raven Rock) is not followed.
- **Discovery** (`world::discovery`, `world::DISCOVERY_SCRIPT`
  `mfworld.int`, 2026-12-04): the pinned engine makes an area known only
  by a script's `mark_area_known`, and nothing on a main path need mark the
  next town. `world::finish` writes a global script (`[[global_scripts]]`,
  repeat `world::DISCOVERY_REPEAT`, 30: a new game's first map loads before
  the global scripts) whose `start` and `map_enter_p_proc` compare `cur_map_index` with every
  built exterior map and calls `mark_area_known(0, area, 1)` for every area
  having that map among its entrances (or owning it) and every area with
  a source map marker whose world position lies within the world file's
  `discovery_radius` (source units, default 16384, four cells; 0: the
  map's own areas only) of such an area's; an area with no source marker (a
  child worldspace reached through a door) is marked only from its own
  exterior maps, never by nearness (2026-12-15). `map-report.md`'s `## World areas` says how many maps and pairs.
  A quest objective's target could mark its area known when the objective
  is displayed: that is the lowering's (`SetObjectiveDisplayed`), from data
  the build has (the objective's targets in the MIR, each target reference's
  map in `map-placements.json`, each map's area in `world-areas.json`, and
  `LowerFacts::marker_areas` for a marker target); not done here.
- **Unbuildable maps.** In a world layer `layer::prune_unwalkable` leaves
  out every planned elevation with no walkable hex (`runs[..].open.walkers`,
  the builder's own walk rule) and renumbers the rest (entrance, stair
  landings, lower contexts follow), and a map with none is not built
  (`world::drop_unbuilt` drops it from its area; an area left with no
  entrance is dropped). A builder error that names a map (`map <stem>:`,
  `map <stem>,`, `maps/<stem>.map`, or a one-way link check whose written
  and planned sets differ: the first differing link's non-stub end;
  `world::failing_map`), and `world::finish`'s own check (every built map's
  entry hex inside the engine's view border,
  `map_builder::inside_view_border`: the engine refuses to load a map whose
  entry hex is not; every such map named at once, `world::failing_maps`),
  makes `world` build that map on one elevation (`storeys = "one"` with
  `clamp_levels` and the entrance sought at its navmesh's centre, or
  `levels = "one"`) and, when
  that fails too, leave it out (`world::drop_failed`), then build again (at
  most 40 times); both lists are kept in `<out>/world-excluded.json`
  (`world::Retries`) and reported. *(2026-12-04)* Every check lists every
  map it refuses in one error, one `; `-separated part each (the entrance
  check, `verify_clearance`, the link check, `finish`'s view border), and
  `world::failing_maps` takes the first map of the partition each part
  names (`map <stem>:`, `map <stem>,`, `maps/<stem>.map`), so one retry
  takes every map a check refused: a retry costs one build per failing
  check, not one per failing map.
- **Layer file** (`layer::LayerSpec::world`, 9.7): with `world = "<file>"`
  every `[[maps]]` entry is a whole slice table (no `slice` file), maps may be
  of any worldspaces (the one-worldspace check is off), and the plan file's
  text is part of the map stage's key. Without the key nothing changes.
- **Extract** (`mir::extract_world`, `mir::WorldWindows`): every exterior
  map's window (its cells with one cell of margin) in its own worldspace,
  no interior followed from them, and every interior map's cell named by its
  interior id; everything else as `mir::extract_for_game`, which is now the
  same code with one window (`cells::build` split into `exteriors_in` and
  `interiors_from`; its output is unchanged).
- **Finish** (`world::finish`, called by `layer::map_layer` after the hub
  step): each entrance map's `lookup_name` (the area's name for an exterior,
  the cell's name for an interior, made unique); one flat town picture
  shared by every area (`art/intrface/twnworld.frm`); `data/city.txt` by
  `emit::city::write_cities`: every base area hidden and **parked** (its
  `world_pos` set to its radius, twice: its circle in the top-left corner,
  where it can win containment over no area of the layer), then one
  `[Area NN]` per area at the next free numbers, its size
  (`project::area_sizes`: the largest circle whose radius is at most half,
  less one pixel, the distance to the nearest other area, clear of the
  parked corner by `CIRCLE_GAP` and inside the world, else Small; the
  engine heads for a city at a point jittered by up to 16 pixels a side
  and enters it only when the journey ends inside the circle: Small holds
  about one arrival in six, Large about 29 in 30), its pixel, its
  `start_state` (`start_known`), its entrances with marker anchors in rows of
  four and hex -1 (the map header's entrance); read back through the
  engine's parser. `data/worldmap.txt` by `emit::worldmap::without_encounters`
  (SPEC-018 §4.4): the base game's table with every random encounter off,
  so that a journey ends in the area travelled to (a Fallout 2 encounter
  map in a converted world is noise, and 13.7: a met encounter fails the
  travel): every percentage key of `[Data]` but `terrain_types` set to
  `0%`, a `0%` key added for each default frequency name the file lacks
  (`Forced`, `Frequent`, `Common`, `Uncommon`, `Rare`; `None` is 0
  already), and every tile's `walk_mask_name` emptied (the key and its
  line stay; 2026-12-05): a tile's walk mask blocks the base game's
  coastline and ocean, which mean nothing to a converted world whose areas
  are projected by their own coordinates, and an area projected onto the
  base ocean was never reached (Smith Casey's Garage and Tranquility Lane
  on the Fallout 3 world; `Quiet::unmasked` lists the tiles); nothing else
  changed byte for byte; read back through the
  engine's parser over the layer's `data/maps.txt` (the world's size
  unchanged, every frequency and every subtile's three chances 0, no tile
  with a walk mask, no diagnostic the base file lacks). The map stage's check
  (`map_builder::verify_layer`, `WORLDMAP_TXT`) reads it again and refuses
  a subtile with a chance; only `world::finish` writes the file, so a hub
  or single-map layer is unchanged. Then `<out>/world-areas.json` with
  each entrance's built map number, elevation and hex. `map-report.md`
  gets `## World areas`.
- **`world-areas.json`** (schema 1): `game`, `layer`, `start_map`,
  `built`, `areas[]` (`area` number, `name`, `marker` (first marker or
  null), `markers`, `editor_id`, `worldspace`, `kind`, `maps`,
  `entrances[]` (`index`, `map` stem, `elevation`, `hex`, `label`,
  `number`; -1 before the build), `world_xy`, `map_xy`, `start_known`),
  `isolated_maps`.
- **`ShowMap`** (`sim`): the simulation stage reads `world-areas.json`
  (`world::marker_areas`) into `LowerFacts::marker_areas`, so `ShowMap
  <marker>` lowers to `mark_area_known` of that marker's own area
  (`transpile` already reads the table; no change there). The table's hash
  is a key part of the stage only when the file exists.
- **Determinism**: sorted iteration everywhere, no path or time in any
  output; `--jobs` changes no byte.

### 14.5 Wave N+4: creature rigs, multi-hub plazas, chargen portraits and endgame slides (2026-12-15)

- **Creature rigs, animation fallbacks and death frames** (`rigs/<game>.toml`,
  `critters.rs`, `mir::actors`, 2026-12-15): `rigs/fo3.toml` and `rigs/fnv.toml`
  define per-skeleton `[rigs.<skeleton_stem>]` tables carrying all six
  `nif::Rig` fields (`pelvis`, `chest`, `head`, `feet`, `hands`, `rigid`);
  `feet = []` disables foot-slide measurement on hover, wheeled, flying and
  stationary skeletons, and `rigid = "<bone>"` pins rigid-body hulls.
  `critters::find_rig_file` walks the slice file's ancestors and then
  `current_dir()`'s ancestors for `rigs/<game>.toml`; a missing rig file or an
  unlisted skeleton falls back cleanly to `nif::Rig::biped()`.
  `mir::actors::assign_creature_animations` accepts `*foward.kf` /
  `*fastfoward.kf` locomotion clip names and falls back `walk -> run -> stand`
  when a creature lacks a separate walk or run clip. `critters::fall` falls
  back to a creature's native `death` clip or a side `roll` when generic
  ragdoll fails, eliminating death/corpse placeholders (`CREATURE_RULES` is
  `"creatures-4"`). Rendered whole-world runs (`layer.world.is_some()` without
  `--logic-only`) default `CritterOptions::for_run` to `AnimationLevel::Combat`
  when neither CLI nor slice sets `animations`.
- **Multi-hub rendered world plazas** (`world::partition`, `world::mod`,
  `layer::hub`, `layer.rs`, 2026-12-15): `world::override_layer` retains
  top-level `hub`, `[hub_options]`, `render_target`, `[backdrop]` and
  `[routes]` on override layers, and `world::layer_text` emits per-map
  `hub = true` and `[hub_options]` on `Kind::Hub` override exteriors.
  `layer::LayerSpec::resolve` strips `hub` and Target B keys on whole-world
  layers under `--logic-only` (keeping `--logic-only` output unchanged) and
  keeps them in rendered whole-world runs; rendered non-backdrop whole-world
  maps also populate `CreatureSink`. `layer::hub::Plan` holds
  `hubs: Vec<HubState>`: `plan_world_maps` splices each hub's pocket maps in
  place scoped to its own area (falling back cleanly if the exterior has one
  level), and `finish_world_hubs` hands `WorldHubFinish` records to
  `world::finish`, which writes each hub's painted town picture
  (`art/intrface/twn<code>.frm`) and exact marker pixel anchors into
  `data/city.txt`, `world-areas.json` and `mfworld.int` while keeping non-hub
  areas on the shared `twnworld.frm`.
- **Chargen portraits and endgame slides** (`mojave_convert::world::slides`,
  2026-12-15): **callable only, not hooked into `world::finish`** (invoked by
  the `sim` stage writer alongside premade sheets, `endgame.txt` and
  subtitles). `SlidesManifest::from_json_str` reads a JSON array or
  `{"slides": [...]}` of `SlideEntry` (`stem` 1..=8 lowercase ASCII, optional
  `narration`, `source_texture`, `source_video`, `voice_files`, `pan`).
  `build_slides_files`, `build_slides_into_layer` and `build_slides_into_dir`
  decode `.dds` stills from loose files or `*Textures*.bsa` (`TextureSource`),
  extract a frame from `.bik` videos via host `ffmpeg` when on `PATH` (falling
  back to a framed placeholder still otherwise), aspect-fit to `640 × 480`
  (`SLIDE_SIZE`) or `1280 × 480` (`PAN_SLIDE_SIZE` when `pan != 0`), build a
  deterministic Oklab median-cut `0x8300`-byte (`33,536`-byte, `768 + 32,768`
  RGB555 LUT, checked with `vault_formats::Palette::parse`) `.pal` over static
  indices `1..=228`, quantize with ordered dithering, deduplicate repeated
  stems (upgrading a placeholder if a later entry decodes), and emit
  `art/intrface/<stem>.frm` and `.pal`. `build_premade_portraits_files`,
  `build_premade_portraits_into_layer` and `build_premade_portraits_into_dir`
  emit `art/intrface/{combat,stealth,diplomat}.frm` at caller-chosen `[w, h]`
  (default `DEFAULT_PORTRAIT_SIZE = [212, 187]`), amber-tinting monochrome
  Pip-Boy perk icons from `*Textures*.bsa` (with procedural silhouette
  fallback) over transparent index `0` quantized to `color.pal` static indices
  `1..=228`.

### 14.6 Wave N+5: optional HD world map, regional encounters, slides command (2026-12-15)

Lane B's text, as posted:

- **Optional HD world map and regional encounters** (`mojave-convert hd-worldmap`,
  `world::hd_worldmap`, `world::encounters`, 2026-12-15): builds an additive
  optional layer (`mods/<game>-hd-worldmap`, mounted above `mods/mojave` via
  `load_order.toml`; base `mods/mojave` is untouched). `world::hd_worldmap`
  upgrades the main worldspace's `WRLD.ICON` (`_1024_` -> `_2048_`) to the
  source install's `2048 × 2048` world-map `.dds` texture, aligns it 1-to-1 with
  `world::project::project`'s `[60..1340] × [110..1390]` active rectangle inside
  `1400 × 1500` (keeping existing `data/city.txt` positions unchanged), applies
  a percentile-normalized sepia-parchment ramp (`WorldMapStyle::Parchment`, or
  `Raw`), and slices into 20 opaque `350 × 300` `art/intrface/wrldmp00..19.frm`
  tiles quantized to `color.pal` static indices `1..=228` (larger grids register
  `hdwmNN.frm` via `[[art]]`). When `--world-out` is supplied without
  `--no-encounters`, `world::encounters::sample_world_encounters` samples
  exterior hostile `ACRE`/`ACHR` placements and `TPLT -> LVLC/LVLN` chains from
  the master plugin onto Fallout 2's `7 × 6`-per-tile subtile grid, carves
  `None` safe halos around peaceful settlements, clusters active subtiles into
  up to 20 regional `[Encounter Table N]` sections bound strictly to hostile
  critter PIDs present in `map-placements.json`, and emits a
  `WorldmapTable::parse`-validated `data/worldmap.txt` with zero diagnostics and
  empty walk masks. By default (`build_biome_arenas = true`, opt out via
  `--stock-encounter-maps`), `build_biome_arenas_into_layer` also ships three
  self-contained Target B backdrop encounter arenas (`mfencdes`, `mfencmnt`,
  `mfenccty`) using `blank_tiles()`, source `textures\landscape\*.dds` ground
  backdrops (`emit::backdrop::write`), a closed radius-16 world-map exit ring
  (`map = -2`, `EXIT_GRID_PID` `0x0500_0010`), `[[maps]]` registration and
  appended `[Map NNN]` records in `data/maps.txt`, avoiding `tiles.lst`
  collisions above `--standalone` rendered world layers.
- **Endgame slides and premade portraits CLI** (`mojave-convert slides`,
  `world::slides::{SIM_SLIDES_MANIFEST_REL, populate_mod_dir_from_manifest, run_cli}`,
  2026-12-15): post-`sim` command reading `<out>/cache/sim/endgame-slides.json`
  (written by `sim`, or an explicit `--manifest <FILE>`) and the source install
  (`--fo3`, `--fnv`, or `--game-dir`) to decode `.dds` / `.bik` slide stills
  into `<out>/mods/mojave/art/intrface/<stem>.{frm,pal}` and, when `--f2` is
  provided without `--skip-portraits`, write the three `212 × 187` premade
  portraits (`art/intrface/{combat,stealth,diplomat}.frm`) quantized to
  `color.pal`. Narration `.acm` encoding is reported as deferred (slides display
  stills and subtitles until an ACM encoder or engine `.ogg` support lands).

### 14.7 Wave N+6: extended art spill, voice source lookup, one-command install (2026-12-15)

- **Extended art spill in `map-builder`** (`BuildOptions::extended_art`,
  `LayerOptions::extended_art`, `budget::art_budget_with`, `layer::Lists`,
  `verify`, 2026-12-15): when `extended_art = true` (enabled by `mojave-convert`
  only for non-`--logic-only` Target B backdrop builds with
  `backdrop.extended_art = true`; `false` on Target A baselines and logic-only
  layers), `map-builder` opens `items`, `scenery`, `walls`, `misc` and
  `inven` lists with `emit::ArtList::with_spill` (keeping `tiles` and `critters`
  capped at `4,096`), checks uniqueness across spilled rows via `find_row`,
  allocates via `push_fid`, registers spilled rows `>= 4,096` into
  `vault-mod.toml` `[[art]]` via `register_spilled`, and updates `verify` to
  register `layer.manifest().art` onto `ArtCatalog` and treat extended FIDs
  (`(fid.0 & 0x8000_0000) != 0`) as layer-added.
- **Slide voice resolution and case-insensitive video lookup**
  (`mojave_convert::world::slides::{VoiceSource, VoiceClip, run_portraits_only}`,
  2026-12-15): `SlideEntry` gains optional `info` (`plugin:hex`), and
  `VoiceSource::open(data_dir)` indexes every `*Voices*.bsa` archive and loose
  `sound/voice/` `.ogg` file by 8-hex lowercase form id, resolving multi-part
  dialogue clips in part order with narrator-folder preference (falling back to
  explicit `voice_files` when present). `TextureSource::find_video` resolves
  `source_video` paths segment-by-segment case-insensitively on disk so
  lowercase manifest paths match mixed-case install files. `SlidesCliSummary`
  reports `resolved_voice_clips`; `.acm` encoding remains deferred.
- **One-command install (`mojave-convert install`, beta B2.7)** (`main.rs`,
  2026-12-15): chains whole-world build (`slices/world/<game>.toml`
  auto-discovered when `--world` is omitted; Target B `--render-target backdrop`
  by default for rendered runs, or `--logic-only` for fast quest-logic builds),
  `sim`, `slides` (automatically falling back to `run_portraits_only` when no
  endgame slide manifest is present), and optional `--with-hd-worldmap`, then
  writes `<out>/load_order.toml` and prints the exact `vault-platform` launch
  command.

### 14.8 Wave N+6 Mode 1: `SPEC-025` seamless borders and optional overland layer (2026-12-16)

- **`map-builder` seamless borders (`BuildOptions::seamless_borders`):**
  - Each `SeamlessBorder { side, to_map, to_elevation }` names a cardinal side (`North`, `South`, `East`, `West`) joined to an adjacent map on elevation 0.
  - When `seamless_borders` is non-empty, elevation 0 clips walkability to the engine's `col 45..=155 × row 45..=154` view-border box while keeping walkable 1-hex-outside cardinal exit strips (`row 44` North, `row 155` South, `col 44` East, `col 156` West) adjacent to walkable inside hexes, blanks outer skirt floor squares (`sq_row < 22 | > 77`, `sq_col < 22 | > 77`) for seamless neighbor floor stitching, reserves strip hexes from actor placement, chains strip exits into `reach::close_unreached`, stamps `EXIT_GRID_PID` objects with `to_hex = 0`, and writes matching `[[seamless_edges]]` rows into `vault-mod.toml` validated by `ModManifest::parse`.
  - `verify_links` accepts `to_hex == 0` on declared `[[seamless_edges]]` border strips while preserving two-way link checking. When `seamless_borders` is empty (the default), map output is unchanged.
- **Optional stacked overland layer (`mods/<game>-overland`, `mojave-convert overland`):**
  - Builds a contiguous `cols × rows` lattice of `ovXXYY.map` exterior tiles stepped by `112` hex columns × `110` hex rows (`7,840 × 7,700` source units at `70` units/hex), joined along reciprocal cardinal `[[seamless_edges]]` borders (`arrival_inset = 2`, `preload_margin = 18`, `skirt_hexes = 12`), with optional Target B landscape ground backdrops (`maps/ovXXYY.bkd`).
  - Reads the highest-numbered `<world_out>/mods/*/data/maps.txt` (excluding `*-overland`) so map numbers stack cleanly above both `mods/mojave` and `mods/<game>-hd-worldmap`, links any base-world exterior map whose centre falls inside a tile via a radius-2 entrance exit-grid ring, and leaves `mods/mojave` untouched.

### 14.9 Disjoint multi-storey merging, conditional interior view-box fitting, and rescaled-map marker nudging (Wave N+6)

- **Disjoint storey merging (`layer.rs::world_storeys`):** When an interior cell
  splits into more than three storeys, the three primary storeys keep elevations
  0–2 as before. Each remaining navmesh floor island (door-holding islands first,
  then largest area) is checked against the existing XY boxes on each kept
  elevation with a clearance margin of 2 hexes (`DISJOINT_MARGIN_HEXES = 2.0`).
  If at least one elevation clears the island by `>= 2` hexes in XY, the island
  merges onto the clearing elevation whose primary `floor_z` is closest, carrying
  its own local `floor_z` (`map_builder::InteriorIsland`) for ceiling cuts,
  in-band object/critter placement, and trigger/reference elevation lookup.
  Islands that overlap every kept elevation within 2 hexes stay left out and are
  reported in `map-report.md`.
- **Conditional interior view-box fit (`layer.rs::plan_interior_inner`):** Only
  on whole-world interiors where at least one disjoint island merged, no explicit
  `map_center` or `units_per_hex` override was given, and the combined kept +
  merged navmesh corners fall outside the engine's view border, the interior
  recentres `map_center` and raises `units_per_hex` (up to 280) to the smallest
  integer scale that keeps all corners inside the view border. Non-default
  per-map scales are written under `[units_per_hex_maps]` in `<out>/sim-options.toml`
  for the simulation stage. Maps without merged disjoint islands (and all
  default-scale slices) keep their exact `units_per_hex` and layout unchanged.
- **Rescaled-map marker nudging (`layer.rs::nudge_rescaled_markers`):** On maps
  built at `units_per_hex > 70.0`, active cell markers (matching the placement
  index's marker eligibility) are checked in ascending reference-id order. Any
  marker whose projected hex is unwalkable, holds an exit grid or a non-hidden
  non-item placed object, or collides with an earlier marker is moved to the
  nearest free, walkable hex on the same elevation (same-room walkable BFS first,
  grid fallback if entombed, ties broken deterministically by exact source-space
  distance to the hex centre and hex index). Every move is recorded under
  `## Markers` in `map-report.md`. Maps at `<= 70.0` units per hex are never
  modified.
- **Far-doorstep outward and main-component preference** (`exits::main_doorstep_ground`, `exits::far_doorstep_fallback`, `plan::plan_map`, 2026-12-16): when a multi-map layer's door (`exclusive`) finds no walkable neighbour and no doorstep on its outer side within `door_reach` and extends its search to four times that reach over components of at least `exits::FAR_DOORSTEP_GROUND` (8) hexes, it searches the door's outward half-plane on the largest qualifying walkable component first, then the outward half-plane on any qualifying component, and drops `outward` only when neither holds walkable ground within that reach. Every door whose extended doorstep differs from an undirected search is reported in `map-report.md` (`door <ref>: far doorstep placed on <tier> ...`). Doors within `door_reach` and single-map baselines are unchanged.
- **Layer version:** `layer-13` covers both.

### 14.10 Gameplay objects on multi-level exteriors, and arrivals on ground that reaches a door (Wave N+6, `layer-14`)

- **One level per gameplay object** (`levels.rs`, `layer.rs`): on an exterior
  built with `levels = "auto"` that splits into more than one level, a point
  belongs to a level's surface under it only when that surface lies within the
  split's vertical clearance (120 units) of it. With no such surface, the level
  is the nearest in height plus plan distance among surfaces under the point
  or within 320 units of it (a surface under the point first, then the lower
  level); with no surface near, the level of the markers of the object's own
  cell (else of the window) that is nearest in height. Gameplay references
  (doors, terminals, talking activators, containers, items, script holders,
  and activators or furniture that have a script or that a script, quest,
  terminal or package names) are placed on that one level only: one on a
  level above 0 is no longer also placed on level 0, and leaves no blocking
  hexes there. Scenery, and activators or furniture nothing uses, keep their
  level-0 placement. Every gameplay object whose placement changed is
  reported under `## Levels` in `map-report.md`, as is every critter, door
  arrival and hub door whose level the height bound changed. One-level
  exteriors and interiors are unchanged.
- **Arrival on ground that reaches an exit** (`plan.rs`,
  `entrance_in_exit_component`): on a whole-world exterior placed by its
  entrance point (the `world_exit` option on, not a hub map), when the
  walkable component of the default arrival reaches no exit on its elevation
  (teleporting door grids, links, town exits other than the world-map exit;
  components joined through an openable inner door count as one), the arrival
  moves to the component of at least 8 hexes, inside the view border, that
  reaches the most exits (ties: the larger, then the one nearest the centre),
  at its clearest hex nearest the centre, and the world-map exit is placed
  again beside it on that component (or the note says it stayed). Each move
  is reported in `map-report.md` (`entrance component moved on elevation
  ...`). Interiors, single maps, hubs and arrivals that already reach an exit
  are unchanged.
- **The world-map exit off the arrival's ring** (`plan.rs`, after the
  arrival is chosen; Wave N+7, `layer-15`): `links::world_exit` places the
  world-map exit before the arrival is known, so on a whole-world exterior
  whose arrival did not move, a world-map exit grid on the arrival hex or
  one of its six neighbours is placed again beside the arrival, off its
  ring, as a moved arrival's is (`follow_world_exit`). The first step off
  the arrival no longer leaves the map. Reported in `map-report.md`
  (`world-map exit moved off the arrival's ring on elevation ...`).
- **Doors the height cut would skip** (§14.9's storeys; Wave N+7,
  `layer-16`): a teleport door whose reference stands inside the storey's
  height band, but whose placed mesh the height cut would skip (above the
  cut, below the floor band, or hanging), is handed to the slicer with its
  mesh's lowest point on the storey floor. The report says "N doors stand
  in the slice's height band but the height cut skips their mesh".
- **Objects with no surface near, and unlinked levels** (Wave N+7,
  `layer-16`): a gameplay reference with no surface near takes the upper
  level whose surface is highest under it, when its cell's markers stand
  on that level (`over-deck`). A level that no transition joins to the
  entrance's, and that holds no teleport door, keeps no gameplay
  reference: each goes to the linked level nearest its height
  (`unlinked level k, <reason> there`).
- **No arrival in a pocket** (Wave N+7, `layer-16`): an arrival never
  lands in a component that no exit grid of its elevation holds or
  touches, while such a grid exists; the in-view tier skips the largest
  component when it is such a pocket.
- **Hidden people carry their kit** (Wave N+8, `layer-17`): a person
  placed hidden (one a script enables later) takes its catalogue entry
  like a shown one: its fighter prototype, side, hands, armour and
  carried items. A condition that counts an item it carries (a debtor's
  bag of caps, `GetItemCount` on the speaker) holds as in the source.
  Presence copies have no catalogue entry and stay bare.
- **Layer version:** `layer-14`; `layer-15` with the world-map exit rule;
  `layer-16` with the three rules above (review:
  `out/collab/n7-map-review.md`); `layer-17` with hidden people's kit.

### 14.11 Parity wave P0 to P1: stairs, pinches, door grids, hidden instances (2026-12-21, `layer-19`)

- **A flight between two walked floors** (`storeys::enclosed_connectors`):
  a stair flight that joins two walked floors of one elevation is walked
  with them, and no other flight is.
- **Used pockets keep their stair** (`links::keep_used_pockets`): a
  dead-end pocket holding something used (a gameplay reference, a critter,
  an item) keeps the stair that reaches it.
- **Approaches after passages** (`plan::last_approaches`): an object beside
  an island that the passage step later joins to the map gets its approach
  then.
- **People in one-hex ways** (`plan::people_off_pinches`): a person placed
  in a one-hex passage, or off the ground, is moved to the nearest free hex
  in the same region. A hidden person is not moved.
- **Exit grids beside ordinary doors** (`exits::off_doorsteps`): a teleport
  door's exit grid never covers the doorsteps of an ordinary door beside it
  that is a way through (one whose two sides would otherwise be cut off
  from each other). If every grid hex is such a doorstep, the grid stays
  whole. A door leaf with ground on one side only keeps its grid.
- **Hidden at start** (`map::actor_starts_hidden`): an actor that starts
  disabled and belongs to no enable group starts hidden. The target of a
  linked-reference chain is exempt until the transpiler lowers those
  chains.
- **Presence copies whatever the hidden state** (`layer::copies_allowed`):
  a hidden actor keeps its presence copies when something can show it;
  only an actor that nothing ever shows (class c of the hidden diff) has
  none.
- **Disabled instances and the player** (transpiler,
  `TRANSPILER_REVISION` fix16): a critter instance its groups hide does not
  greet the player, walk up to the player, or run any package aimed at the
  player (a player target, or a place anchored on the player). Which
  reference an instance belongs to comes from its slot, or for a presence
  copy from its map and placed hex. A presence copy of a reference in no
  group counts as hidden. An actor whose presence rule runs must also be
  shown on the current map to greet.
- **Sandbox places are open hexes** (transpiler, `packages::sample`): a
  sandbox package picks its places only among hexes whose six neighbours
  are all walkable (the actor's own anchor is always kept; a place with no
  open hex keeps all its hexes), 16 at most, spread evenly. An actor at
  rest never stands beside blocking scenery that would cut the engine's
  talk line to it.
- **No-wandering sandboxes stay put** (transpiler,
  `packages::sandbox_wanders`): the sandbox type-specific flags are "no
  ..." bits (measured on both masters: default sandboxes 0, `NoSleep`
  0x02, `NoSleepNoWander` 0x22, `NoMove` 0x3F). A sandbox with bit 0x20
  (no wandering) has its anchor hex as its only candidate, so its actor
  stays at its own place, as in the source.
- **Layer version:** `layer-18` with the map rules above; `layer-19` at
  integration with the engine `4fd9999` pin, the DLC load-order code
  (base-only by default) and the transpiler's fix16.

### 14.12 DLC load order: records, world masters, base windows, stable stems (parity P1, 2026-12-21)

**Records and load order** (extends §2):
- `records.sqlite` revision 3 adds `plugin_masters(plugin, master,
  position)`. Every installed master the world file loads is indexed in
  load order.
- A form's key is `<owning file>:<6-hex id>`, where the owning file is the
  plugin at the load index in the id's high byte. That byte is remapped
  from each plugin's own master list to the load order.
- A later plugin's record of a form replaces the earlier one's (last
  override wins). A placed reference or an INFO keeps the place of its
  first version.
- Archives are read in load order, and a later archive's file wins.
- Dialogue order: a topic's infos are in the first plugin's file order. An
  info that a later plugin adds (not overrides) follows its
  `previous_info` when that info is in the topic, several following in
  their own file order. An info whose previous info is absent or in a
  cycle goes at the end.
- With one plugin, every output is byte-for-byte what a single-master
  build gives.

**World masters** (extends §14.1):
- A world file's `masters` is `"base"` (the default: `plugins` only) or
  `"all"` (`plugins`, then every installed `dlc_plugins` entry whose own
  masters load before it). `MF_MASTERS=base|all` overrides it.
- **Base windows:** loading more masters never removes, merges or moves an
  exterior window of the base master.
  - The base master's facts are partitioned alone first, exactly as a
    base-only build does. The merged partition starts from those windows:
    same windows, centres, sides and order, each area named after its base
    marker.
  - Other masters' markers and quest content take windows only where no
    base window stands. A marker standing in a base marker window joins it
    as a satellite area, the window unmoved.
  - No window is moved to take another master's anchor. The quest-window
    cap counts the base windows.
- **Stable stems:** a base map's stem does not depend on which masters
  load.
  - Every map that the base-only plan also has keeps its base-only stem.
    Interiors are matched by cell form key. Exteriors are matched by
    worldspace, the area's first marker and the window's place among the
    area's windows, each base map to one map at most.
  - Every other map keeps its own stem unless a base-only stem or an
    earlier map holds it; then it takes the next free stem (`auto_stem`).
- A build check fails if any base map, interior or exterior, is missing
  from the merged plan or has a different cell or window, or if two maps
  share a stem.

**Start-up and runtime lists, and multi-master item reach (P1.3):**
- **Per-plugin catalogue resolution** (`mojave_convert::catalogue::Source::resolve`):
  raw form ids inside an item, leveled list, container inventory or actor
  record resolve their high byte through the owning plugin's master list
  (`records.plugin_masters()`), mapped into the merged load order, and fold
  build-time start-up list additions (`AddFormToFormList` and 3..=5-operand
  `AddItemToLeveledList`) before resolving leveled-list draws and form-list
  lookups.
- **Start-up lists** (`transpile::source::startup`): `AddFormToFormList` and
  `AddItemToLeveledList` (3 to 5 operands: list, item, integer level, optional
  integer count, optional non-negative float health) are applied at build time
  when they provably run once at game start in a start-game-enabled quest's
  `GameMode` block before any `Return`, unconditionally or in the first branch
  of `if <var> == 0` with that variable unset earlier. A form-list entry goes
  at index 0 without duplicates; a leveled entry goes after the last entry
  whose level is at most its own. Startup-applied calls compile as zero-global,
  zero-instruction no-ops.
- **Multi-master start-game quests and item collection** (`build::records`,
  `source::load`, `items.rs`): when more than one plugin is loaded, start-game-
  enabled quests whose winning plugin is an add-on (`owner > 0` or non-base
  form key) are seeded into the module even without placed references;
  `AddItemHealthPercent` and the item operand of `AddItemToLeveledList` are
  collected as named items. Single-master builds are unchanged.
- **Runtime list injection** (`transpile::list_injection`, `cond`, `codegen`):
  non-startup `AddFormToFormList` calls (quest stages, dialogue results,
  conditional scripts) allocate a runtime flag global (`0x0003_0000` range)
  checked alongside static members in `IsInList` conditions (inactive flags are
  pruned back to `Cond::False` so slices without callers stay unchanged).
  Non-startup `AddItemToLeveledList` calls allocate a trigger global
  (`0x0003_4000` range) and a 31-bit-packed applied bitset (`0x0003_8000`
  range) per matching placed container whose base transitively draws the target
  leveled list; on map entry/update (`codegen::travel::apply_list_restocks`),
  once the trigger is set, each matching container is stocked once via
  `TILE_CONTAINS_PID_OBJ` + `CREATE_OBJECT_SID` + `ADD_MULT_OBJS_TO_INVEN`.
  Maps with restocks allocate a map script; maps without emit no instructions.
- Every other start-up call shape is reported as a fallback and not applied.

### 14.13 Voice, narration and music files (parity P8, 2026-12-21, engine `f4ca1e8`)

- **Copy only.** Every voice, narration and music file is copied byte for
  byte from the install's archives or loose files. No audio is transcoded
  and no outside tool runs (owner decision, 2026-12-21). Each file is first
  opened with the engine's own decoder (`vault_formats::vorbis`,
  `vault_formats::mp3`); a file the engine refuses is not written, and the
  report says why.
- **Chained narration.** A narration made of several clips is written as
  one `.ogg`: the clips joined byte for byte in response order, a chained
  Ogg file (RFC 3533 §4) that engine `f4ca1e8` plays as one sound
  (SPEC-010 §6.14). Every clip must have the first clip's channel count and
  sample rate; otherwise clip 1 alone is written and the report says so.
- **MP3 music.** An `.mp3` music or radio track is copied to
  `sound/music/<stem>.mp3` (SPEC-010 §8). Within one layer the engine plays
  `.acm`, then `.ogg`, then `.mp3`, so writing one extension removes the
  other's file left by an earlier run. `.wav` sources are skipped: the
  engine plays none from a layer.
- **Not decoded.** Narration that exists only inside an ending video stays
  unnarrated (an accepted difference, plan §7).
- **World voice index (`world-voice.json`):** on every whole-world build (`--logic-only` included), after `extract` and before `sim`, `world::voice::index_world_voices` scans `records.sqlite` (`info_responses`, `infos`, `actor_ai`/`npcs`, `VTYP`) against `VoiceSource` BSA headers only and writes `<out>/world-voice.json` (`schema_version = 1`) with per-plugin `total_responses`/`voiced_responses` counts, `actors_voice_types`, and per-`VTYP` `<game>/v_<12hex>` sound keys.
- **World audio emission (`world-audio.json`):** on non-`--logic-only` whole-world builds, after `sim`, `world::voice::emit_world_audio` calls `emit_voice_clips` (scoped to placed actors' `VTYP`s, narrator folders, and sound keys referenced in `text/english/dialog/*.msg`), `emit_slide_narrations` (when `cache/sim/endgame-slides.json` exists), and `emit_music_tracks` (`music/` as `m_<6hex>`, `sound/songs/` as `r_<6hex>`), and records counts and track stems in `<out>/world-audio.json` and `world-report.md`. `mojave-convert slides` and `mojave-convert install` also call `emit_slide_narrations` directly. Non-world slices do not run either step.
- **Proof:** on both installs every `.mp3` track (Fallout 3: 124; New
  Vegas: 252) opens in the engine's decoder, and a three-clip New Vegas
  narration chains to 380,654 mixer samples, the sum of its clips.

### 14.14 Interior view-box cap and automatic district split (parity F1.3, 2026-12-21, `layer-21`)

Owner decision (2026-12-21): split oversized interiors into districts.
Written by Lane B; lead review.

- **Fit first.** On a whole-world layer, when an interior cell's kept
  storeys or its active teleport doors fall outside the engine's 110 × 110
  view border, the window is fitted up to 127 source units per hex on one
  map. Storeys off the window with no connector path to the entrance
  storey do not count.
- **Then split.** When one map would need more than 127 units per hex, the
  cell becomes the fewest linked district maps (2 to 8, within the
  remaining 999-map budget), at the smallest whole units per hex of at most
  127 where every district fits inside the view border with no clipped
  walkable ground, owns at least 16 walkable hexes, and touches another
  district by a seam or a stair (contracts 12.3). Every district keeps the
  whole cell's storey selection; a stair landing goes to the district that
  owns each end. A district's stem is the next free automatic stem.
- **Seams both ways.** On whole-world layers, a district seam retries a
  narrow corridor without the two-hex clearance offset, and an uncrossable
  or one-way boundary sliver is dropped with a report note, so every seam
  returns both ways. Explicit districts outside whole-world layers keep the
  strict errors.
- **Unchanged:** Goodsprings and the Prospector Saloon (byte identity),
  the 25 story-pinned maps; Vault 115 stays one map at 127 units per hex.
- **Layer version:** `layer-20` with Lane B's five patches (world-map skips
  and markers, DLC rigs, copy-only voice, F1.2's rest, sandbox flag names);
  `layer-21` with this split.

### 14.15 Enable groups switched mid-map (gap U, 2026-12-21, engine `4fd9999` word `0x8311`)

- **Critters re-apply at map entry and at each map update.** A critter
  program whose base has a placement belonging to an enable group — as an
  enable child or as the group's own parent — applies its full group
  memberships (`memberships`, covering both its own group and any parent
  groups) at map entry and in `map_update_p_proc` (along with the presence
  rule, by the slot its entry selected), and checks the same memberships
  when gating combat and packages. Thus a critter enable-parent switched
  from another map shows or hides on map entry just like its children.
- **A switch asks for a map update.** After `Enable` or `Disable` changes
  a group's state, when a critter other than the one shown or hidden at
  once is a child of that group, the code calls `mod_request_map_update`:
  the engine runs the map-update scripts once the running procedure
  returns, so the critter shows or hides on the current map without a new
  map entry. Two switches in one frame run one update. A group with no
  other critter child asks for nothing.
- **Unchanged:** objects that are not critters still change at once
  through the group's applier procedure; the scheduled map update is not
  moved.
- **Cross-map arrival preserved across map update (`fix19`).** Because a
  queued `mod_request_map_update` broadcast runs on the current map before
  a queued `load_map` transition enters the destination map, `map_update_p_proc`
  preserves `MF_ACTOR_ARRIVAL` when it names another map; `map_enter_p_proc`
  still clears any mismatched arrival to `-1`.

### 14.16 The player never arrives closed in by people (2026-12-22)

- **The rule** (`map_builder::critters::open_arrivals`). On a map rescaled
  above 70 units per hex of a whole-world layer, take each marker a
  script's `player.MoveTo` names. Where people stand on some of its
  neighbours and none is free, one of them moves to a free hex within the
  critter radius that closes in no such marker.
- **Who moves.** Someone placement already shifted off the hex under their
  own source position before someone standing on it; then the move that
  leaves the player the most people to walk up to from the marker; then
  the one that takes its person least further from their source position;
  ties to the lower new hex, then to the earlier person. With no such move
  everyone stays.
- **Unchanged.** The marker keeps its hex: scripted scenes depend on where
  the player stands. Nobody else moves. Maps at the default scale are not
  touched.

### 14.17 Crowded void-separated interior wings and overhead activators (parity F1.1, 2026-12-21, `layer-31`, `fix19`)

- **Crowding cap and void-separated wing split.** On a whole-world layer,
  when a rescaled interior floor (`units_per_hex > 70`) holds a connected
  navmesh component with at least 4 actors and fewer than 12 raw navmesh
  hexes per actor, the cell's crowding cap lowers its target scale so that
  component gets at least 12 navmesh hexes per actor (floored at 70). If
  that scale exceeds the single-map view box, automatic district splitting
  (§14.14) also accepts void-separated cuts (disjoint wings of a merged
  cell, no boundary contact and no cross-wing stairs). Pure void-separated
  districts each compute their own per-wing storey layout and stairs so
  neither wing loses an elevation slot to another wing's storeys, and
  prefer external teleport doors when choosing `entrance_elevation`.
- **Deterministic district stems for numbered collision stems.** When a
  parent stem ends in digits (`vault115`), automatic districts take
  `<prefix><digits>d<k>` (`vaul15d2`, 8 chars) so stems are independent of
  build subset.
- **District-aware presence copies.** `add_presence_copies` resolves
  references to the district that owns them and keeps "In Cell" packages
  on an actor's own district of a split cell rather than pulling actors to
  district 0.
- **Per-storey `cut_height` and overhead unscripted activators.** On
  whole-world interiors, a kept storey's `cut_height` is capped only by
  kept storeys whose XY bounds overlap it, and unscripted, unreferenced
  `ACTI` fixtures whose placed mesh hangs wholly above `hang_clearance`
  (160 units above the storey floor) are left off the floor so ceiling
  lamps in rooms under a 210-unit cut do not block walkable aisles.
- **Hidden-critter marker reservation.** On rescaled maps
  (`nudge_rescaled_markers`), initially-hidden critters reserve their hex
  so nudged markers never land on top of an actor that scripts enable
  later.
- **Whole-world `FURN` aligned with Target B (`contracts 12.4`).** In
  `world_objects`, `FURN` joins the interactive/pinned set only when its
  base carries a script or a quest or script names it (`activation_named`),
  matching `backdrop_stage::interaction`. Unscripted decorative or
  AI-package-only seating (chairs, stools, beds) stays off the blocking
  object list in `--logic-only` and rendered builds alike while its
  projected hex remains in `map-placements.json` `markers` for AI packages.
- **Unchanged:** Goodsprings (6,866 files) and the Prospector Saloon
  (1,117 files) are byte-identical; `golden.rs` pins are unchanged.
- **Cache versions:** `layer-31` and `transpile pass-2 fix19`.

### 14.18 Nooks behind doors, and the source's text codes (2026-12-22, `layer-34`, `fix23`)

- **Detached floor regions** (`map_builder::levels::split_levels`, step 4). A
  floor region that shares no navmesh edge with any other took level 0
  whatever its height, so a nook behind a door stood on another elevation
  than the room before it (Mr. House's private lift stood on the lounge's
  elevation, out of the antechamber's reach). It now takes the level of the
  nearest larger region at its height (`step_z`) within `link_radius`, when
  every conflict stays ordered.
- **Text codes** (`emit::text::plain_codes`, used by `fold_text` and
  `transpile::tables::msg_text`). The source's `&sUActn<Action>;` (a control,
  with its verb), `&-sUActn<Action>;` (the key alone), `&sKB<Key>;`,
  `&sMouse...;` and `&sXB...;` become Fallout 2's controls in words;
  `&PCName;` becomes "you" ("Stranger" in the player's own lines), `&PCRace;`, `&PCSex;` and `&PCClass;` a dash. An
  unknown code stays as it is.

### 14.19 Full-load fixes (parity P1.5, 2026-12-22, `fix22`)

- **Enable parents in other cells** (`mir::Records::placed_enable_state`,
  `placements::build_with_ancestors`). When a placed reference's enable parent
  stands outside the map's cells, its state and its own parents are read from
  the records; before, a missing parent counted as enabled.
- **Quest polls** (`codegen::quest`). With several quest buckets each one is
  first due 5 seconds after the new game plus `(3 * i) % step`, `step` being
  its own period, so a quest that runs every tenth of a second is never held
  back by the bucket the load order puts it in. One bucket polls at once.
- **Discovery between worldspaces** (`world::discovery`). An area makes a near
  area of another worldspace known only when both worldspaces come from the
  same plugin, or one master is loaded.
- **The probe's log lines** (`emit::probe::value_line`) are built from the
  right with static key texts, so the engine's string store grows about 2.75
  times slower: about 340 probes on a base world, 245 with every DLC. The
  lines are the same.
- **Measured:** all 25 scenarios pass on worlds with every DLC loaded (Fallout
  3 16, New Vegas 9) and on the default worlds.

### 14.20 A way out of every interior entered from the town map (2026-12-22, `layer-36`)

- An interior whose doors out lead into land no window holds is entered from
  the town map (`Entry::Remote`, 14.2). Its doors have nowhere to lead, so 8
  such maps in New Vegas and 9 in Fallout 3 had no exit at all: whoever went
  in could never leave. The slice key `town_exit = true` (`world::layer_text`,
  for each such interior that is an entrance of an area) puts a town-map exit
  beside the entrance, as `world_exit` does on an exterior
  (`BuildOptions::world_exit`).

### 14.21 Armed stand-ins in a logic-only build (2026-12-22, `logic-only-3`)

- The placeholder critter set (13.1) had only the unarmed animations. The
  engine refuses an attack whose animation the figure lacks, so nobody with a
  weapon in hand could hurt the player, and a fight against one that could
  not come close never ended. `logic_only::placeholder_set` now fills
  standing, walking and every attack mode for every weapon letter
  (`combat_requirements`).
- Rendered builds draw their own animations and are unchanged.
- Fights in the played runs before this date were easier than they should
  have been.

### 14.22 Multi-wing interiors, `OnHitWith`, and cross-elevation `MoveTo` (parity F3.1, 2026-12-22, `layer-37`, `fix24`)

- **Co-planar sibling floors (`mojave_convert::layer::world_storeys`):** When an interior has more than three storeys and an unchosen storey holds several adjacent co-planar floors, each sibling prefers the elevation already holding a sibling of its own storey and does not treat co-planar floors of the same storey as XY blockers.
- **Interior reference elevation on dipped flights (`mojave_convert::layer::interior_reference_elevation`):** When a reference sits below `fz - below` on a dipped stair/landing flight, elevation choice prefers a walkable elevation within two hexes nearest in height before falling back to nearest floor height.
- **Separate-wing overlapping bands (`map_builder::plan::pick_interior_band`):** When multiple interior storeys' height bands overlap at `(x, y, z)`, the critter keeps the first matching elevation in elevation order that has walkable ground within `band.clamp_radius.max(4 * CRITTER_RADIUS)` (`32` hexes) — preserving split-level rooms with sunken pits (`<= 31` hexes) while placing critters in separate wings (`>= 33` hexes from the lower wing) onto their own wing's elevation.
- **Secondary entry wings (`map_builder::plan`, `passages`):** On interior elevations with `bridge_link_islands` that hold a disconnected secondary entry wing (a stair/door grid or arrival on a walkable component distinct from `main`), local non-foreign hidden critters within `CRITTER_RADIUS` are registered and small pockets beside the secondary wing may bridge across narrow gaps into that wing. Single-wing interiors and exterior maps are unchanged.
- **`begin OnHitWith [weapon]` (`transpile` `fix24`):** `OnHitWith` blocks lower into `damage_p_proc` (and `use_p_proc` for non-critter target activators when the player wields/carries the required weapon or no weapon is named).
- **Cross-elevation cached package guard (`transpile::codegen::packages` `fix24`):** For actors with a fixed-place cross-elevation `Travel`/`Guard` slot, a cached un-evaluated slot that finds the actor on another elevation sets `EVP = 1` and returns instead of calling `move_to`, so a script `MoveTo` onto another elevation without `evp` is not undone on the next tick. Single-elevation actors emit no extra instructions.
- **Disabled enable-group trigger movers (`transpile::codegen::programs` `fix24`):** `OnTrigger` blocks filtered to a placed reference (`Some(RefExpr::Placed(form))`) guard `matched` against the mover's enable-group hidden state; movers without an enable group emit no extra instructions.
- **Fallout 3 hostile radroaches (`rebalance/fo3.toml`, `rebalance.rs`):** Adds `"*radroach*"` to `Fallout3` `hostile_patterns`.

### 14.23 Objects that switch themselves, and gadgets (2026-12-22, `fix25`, `catalogue-4`)

- **An object with several placements that runs `Enable`, `Disable` or
  `MarkForDelete` on itself** switches the group of the placement that runs
  (`Gen::own_spots`: found by map, hex and elevation, since objects do not
  move), and `GetDisabled` of itself reads that group. Before, only the
  object on screen changed, its group kept the old state, and the map's next
  update undid it. Two placements on one hex keep the old fallback.
- **`OnFire`: gadgets the player uses.** The engine runs no script at a
  shot. A `WEAP` base that does no damage of its own and whose script has an
  `OnFire` block becomes a miscellaneous item with the use action flag (its
  name, worth, weight and art; no ammunition), used from the pack or from
  either hand. It is watched as in 11.12, its script's variables campaign
  globals. The watcher gets a procedure `fi_<k>` per gadget and `item_used`,
  registered by a `[[hooks]]` row on `HOOK_USEOBJ` (SPEC-024b 6.15): when the
  user is the player and the item a gadget, it returns 0 (the action ends,
  the item is kept) and runs the blocks. What a watched item's script
  activates gets its activation mailbox, as with quest scripts. The
  procedures and the row exist only in a layer that has
  such an item. New Vegas has three, Fallout 3 none.
- **Limits.** A weapon that does damage stays a weapon and its `OnFire` is
  not run; the catalogue notes it. A gadget only ever carried by a person,
  named by no code and placed nowhere, is not watched. No box with buttons
  can open from the block.

### 14.24 Patrol points (2026-12-22, `fix26`, records revision 4)

A placed reference with an `XPRD` is a patrol point: a wait in seconds, then
optionally `XPPA`, an idle (`INAM`, stored but not played), an embedded script
and a topic (`TNAM`). `mir` keeps it in `patrol_points(reference, idle_time,
idle, topic, script_source)` (`Records::patrol_point`, `patrol_points`), with
the script under context `"patrol"` in the script tables, and `PKPT` in
`packages.patrol_repeats`.

- **Build.** The points on the chains of each patrol package are compiled
  (`build::patrols`, `Package::points`, `script_sub::PATROL_POINT`); a topic
  becomes a `Say` block after the script, so its lines are built like any
  said topic's. A place with data carries one `PatrolPoint { idle, script }`
  per point.
- **Run.** On arrival within one hex, once per arrival, the runner runs the
  script with the actor as the running reference, says the topic, waits the
  idle time and goes on; a point with no data is passed as before. `L_PHASE`
  is `i` on the way to point `i` and `count + i` once there, and `L_STUCK`
  holds the end of the wait. A walk of a scripted chain that stands on one hex
  for five seconds is moved to its point.
- **`SetRestrained`** sets a global (`actor_state::RESTRAINED_AV`) for an actor
  whose patrol runs a script or topic and whom some code restrains; while it
  is set the patrol waits, and any program may clear it (typically the
  actor's `SayToDone`). On any other actor the call has no effect.
- **Ends.** A chain that runs a script or topic and whose package does not
  repeat ends at its last point (`PatrolEnd`): the package completes there.
  A chain of one scripted point runs it once. Every other chain loops.
- **Counts.** New Vegas: 1,347 points, 106 scripts, 14 topics, 1,173 with a
  wait. Fallout 3: 1,877 points, no script, 5 topics, 1,845 with a wait.
- **Limits.** Only Patrol packages run points. `Look`, `PlayIdle`, `GetLOS`
  and a few single calls in the scripts still do not lower. Another package
  that interrupts a patrol starts it again at the first point.

### 14.25 Coming back to a map, and staying put (2026-12-22, `fix26`)

- **A map entered again** (`fixed_param` 0). The engine changes no visibility
  until the load has ended (SPEC-005 `0x80E3`), so what scripts switched on
  that map while the player was away stayed as it was until the next
  scheduled map update. Every map script asks for one update then
  (`mod_request_map_update`), from its `start` (14.27).
- **A package that names no place** (none, or "near the current location": a
  wander, a force-greet of the player) leaves an actor with presence copies
  on the map the player last saw it on (`SlotPresence::stays`,
  `actor_state::SEEN_AV`, `<REF>_SEEN`: the map's number and one). Before, it
  counted as home, and the actor vanished under the player's eyes. Until it
  was seen once, it is at home. Only an actor that some package takes to
  another map, with one placement, has the global.

### 14.26 Raised single-level exteriors and world exits that split a room (2026-12-23, `layer-38`)

- **A raised single-level exterior** (`is_elevated_single_level`, in
  `layer.rs`). With `levels = "auto"`, a split that has one level, has
  regions, and whose regions all stand more than `navmesh_max_height` above
  the terrain (`above_terrain`) counts as elevated: a sky deck, a rooftop, a
  raised road with no ground navmesh under it. A region with no terrain
  sample does not count, nor does a split with a ground-level region.
- **Where it is used.** `plan_exterior_with` took the per-level path only for
  a split of more than one level. It now takes it also for an elevated
  single level, so the map is built with `BuildOptions::level` set to level
  0 and not "one level: built as before", whose walkability pass drops every
  triangle above `navmesh_max_height` and leaves the whole cell off the
  navmesh. The summary gets the line "one elevated level above
  navmesh_max_height: built with level 0 navmesh". A single level with a
  ground-level region is built as before.
- **A world-map exit that does not split a room**
  (`non_splitting_world_exit`, in `links.rs`). `exits::splits` (a hex-set
  check that the walkable neighbours outside it fall into more than one
  component, within 12 steps) is now `pub(crate)`. The function takes the
  `landing_grids` result as it was when it is one hex or does not split the
  walkable ground. Otherwise it keeps the single hex of that cluster nearest
  the exit point that does not split. If none does, it searches the rings
  `2..=reach` around the point for the nearest usable hex that does not
  split (walkable, not excluded, not on the border), and only if every
  candidate splits it falls back to the cluster's nearest hex.
- **Callers.** `world_exit` and `world_exit_beside` place the exit through
  it, in place of `landing_grids`. An exit in open ground keeps its
  multi-hex grid; one that would run wall to wall across a narrow room
  becomes one hex.
- **Layer version:** `layer-38` (from `layer-37`). Tests:
  `elevated_single_level_exterior_detects_sky_decks_only` and
  `world_exit_beside_shrinks_when_cluster_splits_a_narrow_room`.

### 14.27 What the engine runs at a map's entry, who is there, and clocks (2026-12-23, `fix28`, `layer-39`)

- **A map script's entry.** The map script's `map_enter_p_proc` request is
  its first request, and a first request runs `start` alone (SPEC-006 section
  3.5, "First request"); its `map_enter_p_proc` is never called. The work of
  the entry, the lock states scripts set while the player was away and the
  map update of a map entered again (14.25), is done in `start` when
  `script_action` is 15. Both were in `map_enter_p_proc` before and never
  ran.
- **Someone hidden is not there.** `GetDetected` is 0 and `StartCombat` does
  nothing when either of the two is hidden (`has_trait(1, object, 666)`): the
  engine's own perception does not look at the hidden flag, so a presence
  copy or a switched-off actor near the player saw and attacked them.
- **`GetSecondsPassed` in an `OnTrigger` block** is the game time since the
  volume's last pass, 0 on the pass its mover comes in. It was always 0, so
  no timer there ended. A mover who stands still is seen at map updates only,
  so such a timer ends at the next step or map update.
- **`set X to GetActionRef`** stored "none", so `X.GetIsReference player` was
  never true. A `ref` variable written only so, and in every block that names
  it before it is read, is now a temporary of the procedure that holds the
  object itself (`passing_refs`, `Ctx::passing`): it can be anyone. Any other
  one keeps a stored code: -1 for the player, 0 for anyone else
  (`Gen::player_code`).
  `GetInFaction`, `GetFactionRank` and `HasPerk` of such a person are asked of
  the player when it is the player, and else answered by PID among the people
  placed on the program's maps (`Gen::value_of_whoever`); they read "none"
  before, which made the Strip gate's guards attack a player they had
  cleared.
- **`%`** takes the remainder of whole numbers: both sides are truncated (the
  engine's word takes no float).
- **Presence copies** stand on the map whose window holds their place: a
  worldspace's persistent references are all in one cell, which every map of
  that worldspace carries, and the first such map was taken.
