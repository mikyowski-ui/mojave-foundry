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
  is `map-13` (`map-12` before a merchant carried its chest, 14.33;
  `map-11` before the barter flag, 12.4 "Interaction";
  `map-9` before the catalogue defined the lock keys and the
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
  carried = the rest (at most `max_carried`), and a merchant's chest (14.33).
  Side by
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
    one actor's packages lead to no built map). In a world the step had nothing to
    look at until 14.95 (2026-12-25).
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
                       pub hello_barks: bool,    // owner decision 14, reversed: true (14.28)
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
PID: Megaton 72 before, 0 after. Ammunition is given and counted in rounds
(14.33).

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
| 12 | Essential NPCs: the flag is ignored and reported; New Vegas's companions are knocked out instead of killed (14.225) |
| 13 | Karma is a shadow global with no display until gap K |
| 14 | Hello barks are off in Pass 2. Reversed 2026-12-20: the source's ambient lines are floating text (14.28) |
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
  - A box that several blocks of one event open is shown once
    (2026-12-23, `fix79`): the source's `ShowMessage` does not wait for the
    answer, ours does, and the player would answer the same menu twice
    (`Gen::run_blocks`; by data ED-E's body in New Vegas alone).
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
| Presence move | `SimId(Ref, reference, 0x301)` | `MF_ACTOR_<reference>_AT` | 0 | an actor's placed reference that a `MoveTo` moves to a target on another map where the map stage placed a presence copy of it (one of several references of a base: 14.30); 0 again once a package takes it elsewhere (14.38) |
| Patrol leg | `SimId(Ref, reference, 0x302)` | `MF_ACTOR_<reference>_LEG` | 0 | a reference that walks a scripted patrol over several maps (14.69): the slot's ordinal times 256, plus the leg's number from 1, or 255 at the end |
| End of that leg | `SimId(Ref, reference, 0x303)` | `MF_ACTOR_<reference>_LEGDUE` | 0 | the same reference: the game time at which the leg is over without the player; 0: to be reckoned |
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
`GetDisabled` on (a placed reference, the linked reference of one, the
running object: the references whose base runs the script, or what a `ref`
variable can hold, 14.42) is its own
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
`MF_GRP_<reference>` (what it starts at: 14.80), beside its membership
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
| 157 | `GetOpenState` | scripts | An inner door: its open state global (14.70). `3 - 2 obj_is_open(obj)` (1 open, 3 closed) for any other door, container or critter; any other reference (no object, or an activator, terminal or other scenery: the engine opens no scenery) reads and writes its open state global `OPEN_<ref>` (`runtime_state::open_state_global`, starts 3; 2026-12-05) |
| 230 | `GetInCellParam` | `CELL` parameter, run on a reference | `GetInCell` of the reference |
| 612 | `PlayerInRegion` | `REGN` parameter | fixed 0, reported |
| 365 | `IsChild` | scripts (Fallout 3), no parameter, 0/1 | fixed 0 |
| 471, 203 | `GetDestructionStage`, `GetDestroyed` | scripts | the damage of a thing something breaks, else 0 (14.62) |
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
- **Barter.** Inside a dialogue `gdialog_barter(0)`, with the line that
  opens it (14.33). Outside, on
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
  one plus 1 (the word counts from 1), else -1; a leveled actor list stands
  for its level-1 resolution (`items::resolve_leveled`'s rule), a leveled item
  list for the module's. A form with no PID in the layer is a reported
  fallback. At a marker, and as a value: 14.162.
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
| `DamageActorValue` | Health: 14.71 and 14.73; a body-part condition below |
| Body-part conditions 25 (eyes), 27/28 (arms), 29/30 (legs) | read: `critter_state(obj)` bit 0x40 / 0x10, 0x20 / 0x04, 0x08 → 0 crippled, 100 whole (also in conditions; the torso 26 stays 100); `SetActorValue` ≤ 0, `ModActorValue` and `DamageActorValue` of 100 or more cripple it (`critter_injure(obj, bit)`); a restore or raise is a reported fallback: Fallout 2 has no script word that heals a crippled limb (engine gap) |
| `GetInSameCell r` | both objects on the running map and `elevation` equal; of somebody with presence copies the one who is there (14.174) |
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
before its options (`codegen::dialogue::plain_assignments`), and so does one
that opens the barter screen (14.33).

**A follow-up that is also a greeting** (no change). 106 New Vegas INFOs
of the `GREETING` topic are some other INFO's follow-up (of 589 follow-up
targets; Fallout 3 has no `TCFU`). The source marks the relation only on
the line that names it: the follow-up's own record (its `DATA` flags,
its subrecords, its conditions) is that of any greeting, and the MIR
keeps no `PNAM` order that would show it never comes first. So the data
cannot tell a line that is only ever a follow-up from one also meant as a
greeting, and the greeting selection still takes both.

### 11.15 Scripted activations of objects (2026-12-05)

(Corrected by 14.82 for things that keep an open state: for the player only
with `flag` 1.)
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
  place's map, the hex distance times that map's units per hex (another
  elevation: section 14.75); else 1,000,000. Counted "GetDistance to a fixed place".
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
  by the other party (by the same one when the INFO says so, 14.44): its
  follow-ups (`TCFU`) when it has them, else the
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
  walk shows a picture. Each topic of the walk (each once, after every topic
  that leads to it, else in walk order) is a **slot**. It keeps the **ways**
  that lead to it (`Way`: the slot that says it, and the tests of the `If`
  arms the `SayTo` stands in, with those of the arms before them, which must
  fail; a test that reads the script's own variables is left out). Its lines are the topic's INFOs in topic order, and a line
  without a picture shows the placeholder still.
- **Its start.** A `SayTo` (or `Say`) of the start topic, on a placed
  reference or on self, lowers to this sequence. A slot is reached when one
  of its ways holds from a slot that was reached (the start always is); one
  that is not gets 0 in its global `END_<topic>`, so that no slide tells an
  outcome the script ruled out (2026-12-23; before, every slot was filled).
  For a slot that is reached, the 1-based index of the first line whose
  condition holds goes into the global, or -1 if none holds. The condition is the one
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
   usable, talk, barter })` (default `None`: no prototype changes): a scenery
   placement in `usable` (terminals, the scripted or named `ACTI TACT
   FURN`) gets the use flag `0x800` (`emit::proto::with_use`), a critter
   in `talk` (`backdrop_stage::talkers`: every placed person, not a
   creature) the talk flag `0x4000` (`with_talk`), and a critter in
   `barter` (`backdrop_stage::traders`: a person of `talk` whose `AIDT`
   services name goods it buys and sells, any bit but training,
   recharging and repairing) the critter flag `0x2` (`with_barter`),
   without which the engine refuses
   every barter. The engine offers Use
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
its skeleton's folder). These figures are for a creature no catalogue names;
with loot on the catalogue names all of them, with its own (14.58). A creature
without a set, without figures, or of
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
  the hex distance from the subject to that hex when the current map is
  the marker's (another elevation: section 14.75), else far (1,000,000);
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
`teleport`, `goto_map`, `set_skill`, `give_xp`, `give_item`, `equip_item`,
`unequip_item`, `kill`, `injure`, `set_global`, `set_quest_stage` and
`set_area_known`.
- With `"no_shortcuts": true`, loading refuses each one with an error
  naming the step.
- The table's last line counts them: `shortcuts: <n> of <m> steps (<do>
  <count>, ...)`, or `shortcuts: none (a played run)`.
- `exit` and `travel_area` take an exit grid by a debug teleport two or
  three hexes from it, then the agent's walk onto it. In a **played run**
  (`"no_shortcuts": true`) they send no debug teleport at all: only the
  walk (the engine's own route) onto the grid, chosen on the player's
  elevation only (never another storey; an unknown elevation is 0), the
  one nearest where the plan last put the player (a teleport, a walk or
  an exit's arrival hex), else nearest the last walk or interact target;
  with neither known, the first grid in the index's order. A map with no
  such grid stops the plan. The walk's ticks are 120 plus 24 per hex of
  the straight distance (1800 when the plan does not know the distance;
  `wait` replaces them), and its result is judged by a probe press before
  and after: the map (or, for the town map and the world map, their
  screen) must have changed, else the step fails and says where the player
  stands. In a played run `travel_area` starts from a map that has an exit
  grid to the world map (or the town map) on the player's elevation, else
  the plan stops, naming the maps in between ("walk out first"): the
  scenario takes each of those with an `exit` step. In any other scenario
  nothing sent changes, but each such debug teleport that moved the player
  more than 3 hexes, or a length the plan does not know (after a use,
  talk, loot or at the start, say), is counted in the shortcuts line as
  `exit teleport <count>`, and the row names each distance.

| `do` | Fields | What it sends |
|---|---|---|
| `wait` | `wait` | ticks |
| `teleport` | `near` (REF) or `hex` [+ `elevation`] | debug teleport of the player: beside REF (a walkable neighbour, else a free neighbour, else a walkable hex within 4; never an exit grid), then Home |
| `walk` | `near` or `hex`, `may_stop` (optional), `run` (optional: at a run) | the agent's walk (the engine's route). Fails when the engine refuses it, or when it ends short of the hex, unless a fight or a dialogue follows, a later walk to the same hex arrives, it ends beside a hex the maps show as taken, or `may_stop` is set. A refused order of any step, and a talk whose approach ends without a dialogue, fail the row too; an option or Escape refused because nothing was open does not. Of `use`, `look` and `pickup` the engine says only that the order was taken |
| `use`, `talk`, `look` | `target` (REF) | the agent's interact with that verb, as a click on it. A `talk` the engine refused because a dialogue was already open is judged by who is talking (a probe press just before it reads `dialog_obj`): with the step's target it passes ("already talking (the person began it)"), with someone else it fails and names them, unless a `talk` names that person too (`or`, a second REF: two guards with one greeting) |
| `pickup` | `target` (REF) | the agent's interact with the pick-up verb: a placed item into the inventory (a note item's `pickup_p_proc` adds the note). The engine's inventory use of a carried item runs no `use_p_proc` (13.7); the item watcher opens a carried note that `use_item` uses (14.111) |
| `dialogue` | `choice` (1 to 9) or `"end": true`; `says` (optional, with `choice`) | the agent's dialogue option, or Esc. The option is taken by its number, and conditions move the numbers: `says` holds the option's words, or a piece only one option of the page has. The engine writes no option's words to its log, so the row only repeats them (`meant:`); a local tool compares them with the engine's own pictures of the finished run, and a run counts only when that passes |
| `reader` | `entry` (1 to 9) and/or `label` | the agent's reader entry (its number key); a label resolves when one reader has it and no conditional entry stands before it |
| `close` | `times` (default 1), `if_open` (default false) | played live (13.8): Esc on the screen in front. A look and a reader query come first: with no screen, dialogue or reader open, or fewer than `times`, nothing more is sent and the row fails, since what was to open it did not (14.214); `if_open` true is for a close meant as a precaution, whose row then passes and says so. Nothing is sent because an Escape over the map opens the game menu, under which time stands still. The character editor a script opened bears no mark: `key` Escape closes that one |
| `key` | `key` (winit name), `on` (`world_map`, optional) | a key press. With the game menu open (mode 0x80 or 0x8) a key other than Escape fails; with a world or town map open (mode bit 0x1, no local map: the game gives one bit to both) it fails too, unless the step says `"on": "world_map"`. A probe press just before the key reads `game_ui_is_disabled` and the game mode bits. When a script had switched the interface off and the mode shows no screen or dialogue, the row stays DONE and says it cannot tell whether the game ignored the key: the engine's own screens (the character editor) take keys while the interface is off and no mode bit marks them, so the read alone never fails a key. Where the read is missing the step is DONE as before |
| `click` | `x` (0 to 639), `y` (0 to 479), `on` (`world_map`, optional) | a left click at a point of the 640x480 screen: the pointer moves there, the left button is pressed and released (replay `pointer_moved` and `pointer_button` records). With `to_x` and `to_y` the pointer moves there before the release, a drag, as an item is put into a hand on the inventory screen. For a screen's own buttons, such as the character editor's tag, trait and S.P.E.C.I.A.L. buttons. Played, not a shortcut. Judged as `key` is: with the interface off and no screen in the mode, DONE with "cannot tell" (the character editor takes these clicks), never a failure on that read alone |
| `fight` | `expect` (`won`, `ended`, `died`, `timeout`, `no_combat`; optional), `max_ticks` (default 6000), `wait_for_combat` (default 300) | the engine's replay `fight` command (engine `3b6bc25`, SPEC-021 Revision 5): it waits for combat, then the autoplay tactician plays every player turn until combat ends. Played, not a shortcut. A check as well as an action: the engine's `fights` row for the record must have the `expect` result, or without `expect` show the player alive (`won` or `ended`); `expect` `alive` also takes `no_combat`, for a place where a patrol may or may not attack. `repeat` (1 to 50, only with `alive`) plays the step that many times, to clear a place whose enemies come one by one. `target` (REF, optional) names whom the fight is for and `target_may_live` true says that it may be alive afterwards (14.100). `end_combat` true (only with `repeat` 2 or more): after every fight but the last the player presses Enter, the engine's "end combat", which it grants when no enemy acts. A `timeout` there passes, since two sides that see but cannot reach each other would trade empty turns for ever (the tactician never asks by itself); after the last fight it still fails. The row shows the rounds, ticks, player HP and the number killed. A fight after which the player is on another map fails ("the fight left the map", naming the map; a probe press before and after reads the map). A `won` with nobody killed reads "over, nobody killed (no enemy present or reached)" and a `no_combat` "no combat began (no enemy present)"; the verdicts are as before. `heal_below` (percent, 1 to 100) with `heal_with` (an item's form key; not with `end_combat`): the player heals himself, and `mode` (`primary`, `secondary`, `punch`, `kick`): the one attack mode he uses, see below the table. The row names the limbs that are crippled after it (`attack` too) |
| `attack` | `target` (REF), `mode` (optional: `primary`, `secondary`, `punch`, `kick`, or a weapon's mode with its hand: `left_primary`, `left_secondary`, `right_primary`, `right_secondary`), and `expect`, `max_ticks`, `wait_for_combat` as for `fight` | attack a peaceful critter, then play the fight as `fight` does until combat ends. The attack is the engine's agent `attack` action, which runs the request a click in attack mode makes (`player_attack`: out of combat a request that passes the range, action point and obstruction tests starts combat); without `mode` it opens as the player's active hand does: the step looks at the screens (the live look of `loot` and `equip`) just before the attack, takes the active hand's weapon, and sends that hand's primary hit mode, a punch with an empty hand; the row says which weapon was used and what was hit (a held item that is no weapon is not told apart: the engine's refusal is the row's reason), and the engine's tactician plays the rest as it likes. With `mode` the tool plays the whole fight, every attack of it in that mode (14.214, and below the table). No pointer pixels are sent, since where the target is on screen depends on a camera the scenario cannot know when it is compiled. Played, not a shortcut, so allowed in a `no_shortcuts` scenario. Fails when the target is alive after the fight, unless `target_may_live` is true (14.100). Fails, naming why, when the target is not on the map (a probe press just before looks it up by id), is hidden (`set_obj_visibility`), or the engine refuses the attack (out of reach, blocked, too few action points, no ammunition, dead target); a fight that left the map fails as for `fight`. No `repeat` |
| `loot` | `target` (REF), and `item` (form key) with `count` (a number or `"all"`, the default) or `"everything": true`; `may_be_cut` (optional) | played live (13.8): the agent's use of the container or body, then the loot screen: the item is dragged out of the list, a part of a stack through the move-items counter, or Take All is pressed; Esc. Passes when the player carries that many more, or the list is empty after Take All. Fails, with the reason, on a locked, empty or missing target, an item or number the list does not hold (the PIDs it does hold are named), and a person who is alive and awake (a player's click talks to it). With `may_be_cut` a fight that begins before the screen is open (or runs already) is no fault: the row passes and says NOT SEARCHED, and a later step has to search again. Played once in a real fight (Bison Steve hotel, a scene test, 25 December 2026): the first search was cut, the fight won, the later search took five entries; twelve of his shots in that fight were refused, for the pistol went into his hand after the armour, and the searches do not depend on them |
| `equip` | `item` (form key), `slot` (`item1`, `item2`, `armor`; optional: the armour slot for armour, else the active hand) | played live: the inventory screen, a drag of the item into the slot, Esc. Passes when the slot holds it once the screen is closed. `equip_item` stays the shortcut |
| `use_item` | `item` (form key), `from` (`inventory`, the default, or `hand`), `only_below` (percent, optional), `if_injured` (default false) | played live, with `only_below` only when his hit points are below that share of the most he can have (else nothing is used and the row passes; the row tells the points either way): from the inventory, the item's menu and its Use entry; from the hand (`equip` it first), the bar's item button and, for a drug or an item used on something, a click on the player. Passes when a drug is one fewer. For another item (a book, a gadget) it judges only that its menu or button could be reached: when the item stays carried the row says that the effect is not judged, so an assertion of the effect belongs after it. A weapon's button attacks, so it is refused (`fight`). From the inventory, a reader the use opened lies over that screen: closing the inventory closes it unread, and the row says "reader closed"; with `if_injured` only when a limb is crippled, and the row names the crippled limbs before and after the use |
| `barter` | `buy` and `sell` (lists of `{"item": form key, "count": number or "all"}`, 1 by default; at least one list), `caps` (the form key of the money, optional) | played live, from an open dialogue or barter screen (a dialogue without one gets its Barter button, B): the goods are dragged onto the tables, `caps` evens out the price (the player's for what is owed, the merchant's as change), Offer, Esc. Passes when what the player carries changed by just the numbers given. Ammunition is counted in packs with the top one part full, and no script word reads a loose pack's rounds: on the side that receives it, one pack fewer is accepted when it already held some (two part packs joined); the side that gives must have given exactly the number. The person must trade (12.4, the barter flag) |
| `pick_lock` | `target` (REF), `tries` (1 to 50, default 5) | played live: the lockpick skill on a door or container until its lock is open. A target that is not locked fails |
| `hack` | `target` (REF of a terminal), `tries` | played live: the science skill on the terminal, then its lock screen's first choice until the terminal's `unlocked_gvar` is 1, at most as often as its lock allows |
| `use_skill` | `skill` (one of the skilldex), `target` (REF; the player when absent), and optionally `global`, `value`, `compare` and `tries` | played live: the skill until the global holds. Without a global (and with any skill but lockpick) one use, which fails when the engine refuses that use (a refusal of an earlier record, told late, is not the step's); `first_aid` and `doctor` pass only when the world's clock moved by the skill's time (18000 and 36000 ticks, SPEC-013 3.11 and 3.12: taken whenever the routine runs, not for a dead target or past the daily limit), since the message window cannot be read back |
| `goto_map` | `map` [+ `near`/`hex`] | debug map transition (the pinned engine refuses map numbers of 65 and above, 13.7) |
| `exit` | `to` (a stem, `town_map`, `world_map`), `via` (REF of a door, optional) | debug teleport two or three hexes from an exit grid of the current map that leads there (with `via`, a grid of that door's link when several lead to the same map), then the agent's walk onto it; in a played run no teleport, only the walk (13.3) |
| `town_entrance` | `label` | the agent's town map entrance (its slot in `data/city.txt`) |
| `world_click` | `area` (AREA), `wait` | with the world map open (a journey that ended beside its city): the engine's world map orders for the area, the wait, then `enter_here`, the click on the party's marker that enters; passes when the player then stands on a map of the area, else fails and says whether the orders were refused or the journey ended beside the circle. A check as `travel_area` is; it starts no walk out of a map. The engine takes no pixel click for the circle from the tool (the world map's scroll is not readable), so the orders stand for it |
| `travel_area` | `area` (AREA), `entrance` (a slot) or `entrance_label` (the entrance's label; not both, both optional), `wait` | world map travel to the area and entry into it (below); a check, not only an action. A label names the same entrance on a hub build and a whole-world build, whose slots differ; an area entered on another area's map passes when the player stands on its entrance map |
| `set_skill` | `skill` (name or 0 to 17), `value` | the probe raises the skill to at least the value |
| `give_xp` | `amount` (1 to 10,000,000) | the probe gives the player that much experience (`give_exp_points`): his levels and hit points come by the engine's rules, the skill points stay unspent; the row names points, level and maximum hit points |
| `give_item` | `item` (form key) | debug item into the inventory (`count`; ammunition in packs) |
| `equip_item` | `item` (form key), `wait` | a probe press of its own that has the player put the carried item on as a script can: the carried object of its PID (`obj_carrying_pid_obj`) wielded with `wield_obj_critter` (armour is worn, anything else goes to the active hand), unless it is on already; then the press reads its slot and count. The step passes when the item is worn or held after the press; the step's `wait` follows the press |
| `unequip_item` | `item` (form key), `wait` | the same, taking the item off: sfall's `unwield_slot` empties the slot holding it (the item stays carried, art and stats repaired as `inven_unwield` does); passes when the item is neither worn nor held after the press |
| `set_global` | `global` (name or index), `value` | debug global |
| `set_quest_stage` | `quest`, `stage`, `done` (list of stages, optional) | the quest's stage global (debug) and the done bit of `stage` and of each stage in `done`, added by a probe press; no other stage's bit changes, as `SetStage` marks only its own stage. A scenario that needs a lower stage done lists it and says why in the step's name (no stage script runs) |
| `set_area_known` | `area` (AREA) | a probe press of its own that marks the area known (`mark_area_known(0, area, 1)`, as a `ShowMap` of its marker does), then reads its state back: the step passes when it reads known (act-boundary state) |
| `assert_quest_stage` | `quest`, `stage`, `compare` (eq, ne, ge, gt, le, lt; default eq), `done` | the stage global (the highest stage set), and the stage's done bit |
| `assert_gvar` | `global`, `value`, `compare`, `mask` | a global |
| `assert_map` | `map` | the player's map |
| `assert_inventory_has` | `item`, `count` (default 1, at least) | items the player carries; ammunition in packs (14.33) |
| `assert_message_contains` | `text` | **unsupported** (13.7): fails with the reason |
| `assert_zero_refusals` | | no engine line that says something was refused so far (debug commands' refusals fail their own step; a world diagnostic of a layer script `refused at load`, which then never runs, counts) |
| `assert_visible` | `target` (REF), `hex`, `within`, `hidden` | a placed entry of the target on the player's current map is in the world, on the player's elevation, its hidden flag clear (below) |
| `assert_area_known` | `area` (AREA), `known` | whether the area is known on the world map (what `mark_area_known` sets), as `metarule(17, area)` reads it |
| `assert_hour` | `from`, `to` (whole hours 0 to 24, `from` included, `to` not; `from` above `to` goes over midnight) | the hour of the game, as `game_time_hour` gives it to scripts; the row says the time it read |
| `assert_injured` | `limbs` (a list of `left leg`, `right leg`, `left arm`, `right arm`, `eyes`; empty: all whole) | the player's crippled limbs are these and no others, by `critter_state` |
| `assert_equipped` | `item` (form key), `equipped` (default true) | whether the player wears or holds the item: its slot, the first of `critter_inven_obj(dude_obj, 0..=2)` (the worn armour and the active hand: the engine gives no other hand of the player) holding an object of its PID |

**A fight he heals himself in** (`heal_below`, `heal_with`). The engine's
tactician heals below 40 % of the most hit points and no scenario can move
that mark. Cut into slices, so that somebody can look in between, it calls
nearly every shot at the head: each slice draws anew, and the first draw is
always the called shot. So with the two fields the tool plays his turns
itself, with input and the actions a click runs, and the engine plays only
the others'. In each of his turns, in this order:

1. Below the mark he opens the inventory (`I`) and uses the item by its menu
   until he is above it or has none left. The engine takes the action points
   of the opening (4, less with Quick Pockets) and refuses it when he has
   fewer; he uses one opening a turn.
2. He shoots with the primary mode of the weapon in hand and calls no body
   part, at the nearest living enemy he can see and hit; of two as near, the
   lower object id. An enemy is one whose opponent is he or one of his team,
   or one of such a one's team who has an opponent too: nobody else is ever a
   target. One with a friend in the line, or one the engine refuses as
   obstructed, is passed over for the next.
3. When his last shot at this one had a chance that would now be below 20 %
   (4 a hex), he takes up to three steps closer first, as long as the points
   for the shot remain. No script word gives a chance before a shot, so the
   first at each enemy is fired as it stands.
4. An empty weapon is reloaded. When nothing fits it, or it does not reach, he
   takes the next loaded weapon: the other hand's (`B`), else the first in the
   inventory's list (an opening, at its price). Fists only when there is none.
5. With nobody to hit from where he stands he moves up to three hexes nearer,
   after two turns without a shot all the way; then the turn ends. With no
   enemy left he asks to end combat.

Between two uses in one opening he waits until the hit point counter of the
bar has rolled to its new value: the game is blocked so long and a click made
then is lost (SPEC-014 3.21). Before `fix191` the second look down the list
then found nothing, in 3 of 42 scene fights, and the row failed with "is not
in the list (it is empty)".

With `mode` (`primary`, `secondary`, `punch` or `kick`; not with `end_combat`)
the tool plays his turns in the same way, with or without the two healing
fields, and every attack is made with that mode of the weapon in his hand, or
with his bare hands or feet. Without `mode` nothing changes: the first mode,
or the engine's tactician, which fires nothing else either. The row names the
mode and the rounds fired. It fails when the weapon in his hand lacks the
mode, when no loaded weapon is left (he does not go on with his fists), and
when the engine refused a single shot. A punch or a kick needs an empty hand:
with something in the active one he changes hands (`B`), and with something in
both the row fails and names both.

A game menu that is open over the map when he looks (an Escape sent to no
screen opens it, and time stands still under it) is closed first, and the row
says so. When nobody's place, points or turn changes for 900 ticks (in fights
that went on the longest pause was 536), or something else than the fight (a
dialogue, a screen) stays open for 400, the row fails with "the fight is
stuck" and the rest is not played.

The look program joins three more reads for such a scenario only: his turns
(`HOOK_COMBATTURN`), his shots with chance and result (`HOOK_AFTERHITROLL`)
and the critters on his elevation. The row says how many of the item he used,
in which turn, from and to how many hit and action points; his shots, hits and
mean chance; reloads, changes of weapon and moves; and his hit points at the
start of each turn. A turn that no look saw reads `?`, and with more than
three of them the row says VOID. `max_ticks` bounds the looks at the fight,
since animations play at their own pace. A fight that ends because he stands
on another map has the result `thrown_out`, neither won nor lost, and fails
the step. Another storey of the same map ends nothing: the fight goes on as the
engine's does, the row says `changes of storey in the fight`, and since a look
shows his own storey alone, it is won only when everybody who went for him was
seen dead.

A shot the engine refuses (`attack sequence refused`: the figure lacks the
animation, mostly because it shows no weapon) is rolled, and hooks see a hit,
but it takes no hit points, no action points and no round. The row of a played
fight says `refused N of M`; with all of them refused it fails, as a fault of
the scene. A fight the engine's stand-in plays says `refused attacks N`,
whoever made them, and fails when the player's weapon was loaded and has as
many rounds as before.

After a quick load the programs' counts begin at 0 again and are brought back
by presses the tool makes up. A probe that was pressed before the load is only
counted then (`COUNT_KEY`): what its step gave, killed or injured is in the
loaded game if it stood before the save, and gone with the state that was left
if it stood after it. A probe the load itself swallowed does its deeds. The input log replays without the tool. A step without the
fields is compiled, and its look program assembled, byte for byte as before.

It is not the fight the `fight` command plays: that one calls one shot in
four, heals at 40 %, and plays without animations. The two may be compared as
series, never one to one.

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
candidate's state in the detail. With `hex` and `within` (steps,
0 when absent) it also has to stand that close to the hex, so that a walk
can be checked by where it ends. With `hidden: true` it passes when an
entry is found on that map and none is seen *(2026-12-25)*.

**`travel_area`.** Compiled as a player travels: a probe press (the
area's known state); from a map, the debug teleport beside an exit grid of
the current map (in a played run only the walk onto the grid, and only
from a map that has one on the player's elevation, 13.3) to the world map (0 or -2), else to the town map (-1),
and the agent's walk onto it; on the town map, a click on its Town/World
button (pointer records at (527.5, 446.5) of the 640 by 480 frame); on the
world map, the agent's `travel_to` the area (a journey when the party is
elsewhere, the entry when it is in the area), `wait` ticks (default 600),
`travel_to` again at least 30 times, 200 ticks apart, as a player clicks
the town again (it enters an area whose circle holds the party; outside the
circle, where the engine's 16-pixel jitter of the destination can end a
journey, a short journey to a new point; refused, so harmless, once a
screen other than the world map is in front), as many times as keep the
chance that all of them miss below one in a million for the area's circle
(`size` in `city.txt`, `emit::city::arrival_share`: a journey ends inside a
Small circle in 0.156 of the cases, a Medium one 0.505, a Large one 0.965;
82 orders for Small, 30 for the others), 60 ticks;
then the agent's `town_entrance` of the entrance's marker (the entrance
given, else the first one `On` in `city.txt`; its marker is its position
among the entrances on at the start that have one; refused when the
engine entered straight onto a map, area state 1); 240 ticks; a probe
press (the map, its area). It passes when the area was known before and
the player is then on a map whose area (`metarule3(111)`) is the area, and
on the entrance's map when the build has that map. One that ends on no map
says whether the engine took its orders (every journey ended beside the
circle) or refused them all, and that the area's map was never asked for. An entrance that is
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

**`injure`.** A precondition of a scene test (a shortcut): the probe cripples
the `limbs` named (as in `assert_injured`, at least one) of the player with
`critter_injure`, and the row reads them back.

**`kill`.** A precondition (a shortcut): the probe removes the target's placed
entries with `kill_critter`, which does not run the person's death script,
so quests do not see the death. Checked in play on Lucas Simms (never
fought): after the step and 3000 ticks his `MF_ACTOR_..._DEAD` and the
quest variable that waits for his death (`MF_QVAR_DIALOGUEMEGATON_LUCASSIMMSDEAD`)
were both still 0, with `kill_critter` and with a lethal `critter_damage`
alike, so there is no step here that makes quests notice a death; kill
the person in a `fight` or `attack` where the quest must see it. The row says so.

**Elevation unknown.** Where the plan does not know the player's elevation
(after a walk or a lift), a played `travel_area` takes the exit grids of
every elevation; this is covered by unit tests only, no played run shows it
(`fnv_beta_played_opening`, the scenario meant to, fails in planning on its
own faults).

**What a played row says of the run's state.** A map the engine loaded that
the scenario did not stand on, walk out to or enter (an encounter map such
as a cave, a click that left the world map) is named in the row of the step
after which it appeared: the engine's log gives no tick for a load, so it is
matched to the step by the probe press standing last before it. After a
fight in which the player's hit points ran out, every later row ends "the
player is dead since step N", and the `probes` row names the death as the
reason the later probes were not answered (still failed).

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
neither), `ui <n> <disabled> <game mode>` (`game_ui_is_disabled`,
`get_game_mode`) once a `key` or `click` is in the scenario, `dlg <n>
<object id>` (sfall's `dialog_obj`; 0 when no dialogue is open) once a
`talk` or `attack` is, `probe <n> end`; before its reads, a press that puts an item on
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
dialogue, the town map, the world map). The lines of a press are written
without the press number (`g <index> <value>`), which only `probe <n>
begin` and `end` carry, and `story::evidence::read` gives each the press of
the last `begin` (`emit::probe::parse_line_in`; a line with its number
still parses). The reason: the VM keeps every dynamic string it makes (a
line with `<n>` in it is a new one each press) for the program's whole
life, in 8 MiB, and a probe that reads some 1900 globals a press (the
quest watch of a New Vegas run) used it up in about 340 presses; the
engine then unloads the hook script (`hook script N: dynamic string
storage limit exceeded; unloaded`) and no later press is answered. A hook
run may also execute 100 000 instructions at most (`instruction hard limit
exceeded; unloaded`): the objects of a press are scanned once for all the
ids it looks up, not once an id. A press the engine did not answer (a hook
unloaded, a replay that ended early, a screen that took the key) leaves
its checks FAIL (`no probe output for probe N`) and the judgements that
need its read unsaid; in addition the run gets a row `probes`, FAIL,
`K of N probes were not answered, the first is probe M (step ...)`, with
the engine's own word where it gave one. `story::evidence::read` takes those lines, every `debug command
applied`/`refused` in order (the n-th is the n-th debug record), `world
diagnostic` lines, `interactive map preview loaded` (the session's first
map only), lines saying something was refused, error lines and the end
(`replay finished`); `evaluate` makes one row per step and one for the
engine (exit 0 and finished). A step's verdict: DONE (an action sent, no
debug command of it refused), PASS, FAIL, or UNSUPPORTED (counted as a
failure).

A DONE also asks the engine's own answer (`bot outcome`, `bot approach
ended`): a refused action, a talk with no dialogue and a walk that ended
short of its hex are FAIL, saying where the player stands. A walk beside a
taken hex, a walk that a talk or fight broke off, and a walk marked
`may_stop` pass. So does a walk that ended on another elevation than the
plan's, but only when the player has left the map or storey the approach
before it ended on: where a list names no elevation the plan guesses one, and
a player who never moved is not on a stair. Every step ends with a `fight`
record of no ticks, whose `fight finished` line gives the player's hit
points. When they are gone,
that step is FAIL ("the player died", and who hit last, from the probe's
`HOOK_COMBATDAMAGE` line), every later step is NOT REACHED and nothing
more is sent. A live look that gets no answer for 5 s asks the same
question, so that a death inside a step ends the run. A dead player's game
may stand waiting for a screen that never comes: an engine that showed the
death and has written nothing for 30 s is stopped.

What the engine refused is never DONE. The one refusal that is no fault, an
Escape for a talk that had ended, is PASS and says so. A click (walk,
interact, attack, item and skill use, equip) refused with "the player is
busy" is sent again after 30 ticks, up to 20 times, and then FAILs in the
engine's words; a plan with such clicks is therefore played live, the engine
reading one line at a time. A `reader` step is followed by an entry request
with a number no key has, which only an open reader answers: when the reader
is still open and the next step that is not a `wait` or an assertion needs
the world (walk, use, talk, pickup, loot, attack, exit), the row is FAIL, for
the engine takes the number key of an entry it does not offer and says
nothing. An entry named by `label` whose `condition_gvar` is under its
minimum is FAIL, naming it.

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
  holotape does not open); the `use_item` step (13.8) uses the inventory
  screen, whose Use is the same action;
- no word gives the order of an inventory list or the size of one of its
  entries in the engine's sfall mode, so a live step finds an item by
  examining the rows (13.8).

### 13.8 Steps played live

`loot`, `equip`, `use_item`, `barter`, `pick_lock`, `hack` and `use_skill`
need what is not known when a scenario is compiled: the row an item stands
on, a stack's size, whether a lock gave way. `story::play` therefore plays
them while the engine runs, as a player does, and none is a shortcut.
- **The run.** A scenario with such a step is replayed from a pipe
  (`--replay-inputs /dev/stdin`): the planned lines, and between them what
  each live step sends. `story::play::Hands` writes only input records:
  keys, pointer moves and buttons, and the agent's `interact`, `use_skill`
  and `reader_entry`. The whole log is kept as `input.jsonl` and replays the
  run by itself. A scenario without a live step runs as in 13.5.
- **The look.** The probe layer carries a second program
  (`emit::look`, `storylok.int`), only when a step is live. NumLock (scan
  69) moves it on to the next live step; ScrollLock (scan 70) has it log
  what that step needs: `look <n> begin <game mode> <active hand>
  <interface disabled>`, `x` lines (an object's PID, lock, open state, type
  and critter state), `v` (a global), `i` (an item's type and flags), `w`
  (the player's slots), `c` (how many of an item a list holds), `b` (the
  barter screen's price and offer), `look <n> end`. It changes nothing in
  the game.
- **Finding an item.** The step examines the rows from the top, as a player
  does with the arrow cursor: a press held over a row opens its menu, whose
  first entry is Look, and the engine runs `HOOK_DESCRIPTIONOBJ`, where the
  look program notes the item's PID (`d` line). It scrolls until the item is
  found or the list ends. An item whose own script overrides its description
  is not recognised.
- **The interface.** While a script holds the interface disabled (an
  opening scene) no key opens a screen; a step waits up to 1800 ticks for
  it.
- **Verdict.** The step's row says what was done or why it failed, judged
  by a look after the screen has closed (for a barter, by the one that shows
  the barter screen closed). A failed step closes its screen, and the run
  goes on.
- `scripts/story/fnv_player_abilities_smoke.json` uses every one of them.


### 13.9 Simulated health (2026-12-23)

`"simulated_health": true` in a scenario: the story goes on where the hero
would have died, and each such place is an obstacle of the run. Off by
default; refused together with `no_shortcuts`. The table starts with
`SIMULATED HEALTH` and `stages.json` says `played: false`: such a run is
never counted and no checkpoint.

- **The stop.** The probe's `HOOK_COMBATDAMAGE` row: a blow on the player
  with damage not below their hit points, or with the death flag, is
  returned as one that leaves one hit point, without that flag (the same for
  the damage of their own failed blow). The probe is also a repeating global
  script; at one hit point after a stopped blow it heals them fully and logs
  the place. The program uses sfall's `get_object_data` for the current hit
  points (`get_critter_stat` has none); it is the test tool's own, in no
  layer. A blow the engine only tries out (SPEC-024b 6.11, the AI's area
  test) changes no hit points, so it heals nobody and makes no obstacle. All
  else of the fight is the engine's: criticals cripple and knock down,
  enemies and ammunition are as in a played run.
- **The list.** `obstacles.json` and the end of the table, fight (step) after
  fight: step, number within it, map, hex, the player's turn (from
  `HOOK_COMBATTURN`), attacker, weapon (object names; `bare`: none), damage,
  hit points before and their maximum, and every blow of that step on the
  player summed by attacker and weapon (these sums include blows only tried
  out).
- **Not caught.** Damage no hook sees still kills: a script's damage or
  kill, a trap's or mine's explosion that is no attack, radiation, poison.
  The table says so and the run ends as any run does. A death the story
  wants (a script's) stays.
- A healed player is not the player of a played run: what follows the first
  obstacle shows the story and the fights' weight, not that a player gets
  there.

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
  `max_quest_windows` (96), `city_spacing` (`off`, 14.64), `[classify]` (`hub_min_covered_share` 0.08,
  `hub_min_interiors` 8, `level_gap` 160 units, `sample_spacing` 64 units),
  `[layer]` (`presence_copies`, `sim`, `close_unreached`), `[all_maps]`,
  `[[override]]` (`area` filter, `layer`, `kind`, `name`, `hold`), `[sim_options]`.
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
  about one arrival in six, Medium one in two, Large 29 in 30; `city_spacing`
  can make the room, 14.64), its pixel, its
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
  `"creatures-4"`, since 14.233 `"creatures-5"`). Rendered whole-world runs (`layer.world.is_some()` without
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
  0–2 as before (those left over stand on further maps: 14.56). Each remaining navmesh floor island (door-holding islands first,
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
- **Disabled enable-group trigger movers (`transpile::codegen::programs` `fix24`):** `OnTrigger` blocks filtered to a placed reference (`Some(RefExpr::Placed(form))`) guard `matched` against the mover's enable-group hidden state; movers without an enable group emit no extra instructions. Replaced by the rule of section 14.83.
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
  that interrupts a patrol starts it again at the first point. Points on
  another map: 14.69.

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
  another map has the global, one per reference with copies (14.30). The
  first tick after an entry keeps to this too since 14.84.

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
  nothing when either of the two is hidden (`has_trait(1, object, 666)`), and
  a hidden actor's attack on sight (`hostile_tick`, `fix30`) neither: the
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

### 14.28 Ambient lines as floating text (parity P2, 2026-12-23, `fix29`)

`transpile::barks` (the choice of lines) and `codegen::barks` (the
programs). The topics the source engine says itself, by their fixed editor
ids (`trigger_of`), are said as floating text on the target's own events. A
layer without such lines, or with `hello_barks` false, gains no program, no
global and no procedure.

- **Events.** `HELLO`: `critter_p_proc`, the player within 200 source units
  (3 to 6 hexes; 3 at 64 units a hex) and in sight, once per approach; armed
  again once the player is 2 hexes further off and the social timer has passed.
  `IdleChatter`: `critter_p_proc`, the player within 12 hexes, on the idle
  timer. `NormalToCombat`, then `AlertToCombat` (the target has no alert
  state): the first turn of its own in a fight. `Attack`: a later turn of its
  own, on the attack timer. `Hit`: `damage_p_proc` in a fight, at least the
  attack timer's least time apart. `Death`: `destroy_p_proc` in a fight.
  `DeathResponse`: the first turn after one of its team fell.
  `CombatToNormal`: the first `critter_p_proc` after the fight.
- **Timers** are the plugin's settings: `fIdleChatterCommentTimer` and
  `...Max`, `fCombatDialogueAttackMinElapsedTime` and `...Max...`,
  `fAISocialTimerForConversationsMin` between two hellos
  of one actor. The masters hold no setting for the hello's distance: the 200
  units, and the use of the social timer for hellos, are choices of ours. Two
  lines said in peace are at least 1.5 s apart on a map.
- **The running package** may forbid the lines said in peace: with general
  flag 0x1000 only the behaviours its behaviour bits name are allowed (0x01
  hellos, 0x80 idle chatter). Measured: none of the 3,940 packages without
  0x1000 has a behaviour bit. A hidden actor (14.27), a dead one and one in a
  scripted conversation say nothing.
- **Choice.** Per speaker and event: each INFO's condition with its quest's,
  folded on the speaker and on the listener, who is the player (`GetIsID`
  run on the target); ordered by topic, quest priority and file order; random
  runs drawn, each passing line as likely as another. Once-flags, given
  topics and result scripts work as in a dialogue. A line whose result script
  runs on its speaker is not said, and is counted in a note.
- **Sharing.** Terms that read the speaker are cut out of the conditions (at
  most `MAX_TERMS`, 24, an event), tested by the speaker's program and passed
  in `BARK_TERM_<k>`. Equal remainders are one `BarkProfile`, a procedure of a
  global program `mzbark<nn>` (kind `barks`, type 0, repeat 6, at most
  `PROGRAM_TERMS`, 12,000, condition terms). The request is
  `BARK_ASK` (`(voice + 1) << 16 | profile + 1`), `BARK_WHO` and `BARK_AT`.
  One request waits at a time; one older than 10 s, or made on another map, is
  dropped.
- **Messages.** `mzbark<nn>.msg`: text of line n at 10,000 + n; its clip in
  voice v at 1,000,000 + 20,000 v + n, the key in both the sound and the text
  field, so that the voice step makes the file. With the layer's files
  (`LowerFacts::voice_files`) the program reads the key with `message_str` and
  plays it with `mod_speak` after the text. A line with no words in the source
  (a hum, a cough) is its clip alone.
- **Loading.** The topics of `trigger_of` are always loaded: an INFO of
  theirs may name its speakers by faction or quest alone (New Vegas's idle
  lines were not in the module before).
- **Reasons.** A line a speaker can say counts as compiled, "ambient line
  said on its source event"; one with no event stays dropped, "bark INFO not
  lowered: no event says it". The report's "Ambient lines" section has the
  counts per topic.
- **Not said:** `GOODBYE` and the topics of events the target does not give
  (a theft or a murder seen, alert, lost and fleeing states, an observed
  fight, trespass), hellos between two actors, and the radio.

### 14.29 A door's exit grid never closes the only way (2026-12-23, `layer-40`)

- **The fault.** A walker never crosses an exit grid: the step onto it leaves
  the map. A door's grid takes every walkable hex around the door, so on
  narrow ground it could stand across the only way between two parts of a
  floor. The one-hex rule of hub maps (`exits::front_of_door`) did not cover
  whole-world maps, and no rule looked again after the passages of
  `passages::reconnect` had joined two islands across a grid hex.
- **The rule** (`ways::keep_ways`, `BuildOptions::exits_keep_ways`, set by a
  whole-world layer only). It runs once every passage is open: after
  `plan::reconnect`, the inner doors' passages, the landings and the hub
  arrivals, and before reach is judged. For each door's grid (stub exits,
  door links, town-map doors; not stairs, seams or the world-map exit) it
  compares the walkable ground off every other exit grid with and without
  the grid's hexes, over the whole elevation. The grid parts the ground when
  - a piece of at least `FAR_DOORSTEP_GROUND` (8) hexes, or one that holds an
    arrival, a return hex or the entrance, is cut off from the largest piece
    left, or
  - another exit that touched this ground has no hex left beside that piece.
- **What the door keeps.** The hexes that part nothing, as many as go
  together, taken in ascending order. It keeps at least one on every
  component its grid stood on. If it cannot, it keeps its whole grid.
  Arrivals and return hexes stay valid: they lie on no grid, and grids only
  shrink here.
- **The hexes given back** are ordinary ground on which no person is placed
  (`ElevationPlan::ways`, part of `critter_reserved`).
- **Reported** in the map's notes: "exit grid of door ... kept off the only
  way" with the hexes given back and kept, or "... parts the ground on every
  hex: kept".
- **Layer version:** `layer-40` (from `layer-39`). Tests: `ways::tests`.
- **What it does not promise.** The rule keeps a way open, not the engine's
  shortest way. Where a kept grid hex lies on the straight line past the door, one
  long click still walks onto it; short clicks around it pass. (`vault87b`: from
  19504 a click on 19308 leaves by 19505, the steps 19304, 19305 pass.)

### 14.30 People with several placed references (2026-12-23, `layer-41`, `fix31`)

A base with two or more placed references is several people who share one
program: Fallout 3's Colonel Autumn stands once in Raven Rock and once in the
purifier. Before, the map stage gave the copies of the base to whichever
reference it met first, and the simulation gave such a base no presence at
all: nobody of it was moved, shown or hidden, and a hidden copy could act.

- **Who has copies** is read from one place, the placement index: a reference
  with an entry whose `presence_of` names it. The map stage decides
  (`layer::CopyBook`), the simulation follows (`packages::
  references_with_copies`). Nothing else ("named", "placed once") is asked.
- **Which copies the map stage makes.**
  - *Packages* are the base's, so their copies stay keyed by base: one per
    map, none on a map where a reference of the base stands. A crowd of 38
    gets one copy, not 38.
  - *Scripts* (`<ref>.MoveTo`, `<ref>.AddScriptPackage`) name one reference,
    so their copies are keyed by reference: it gets one on the target's map
    even where another reference of its base stands or has a copy.
  - When scripts move some references of a base to other maps, the base's
    package-driven copies are theirs too, never a namesake's.
- **`ActorRun::references`** (`ReferencePresence`): with several placed
  references, one entry per reference with copies: its maps, idle rows and
  rows per slot, made from its own placements (and, for a package near "the
  linked reference", its own link). `presence`, `idle` and
  `RunSlot::presence` are empty then. A place on a map where the reference
  has no instance does not count for it: with none left, it is at home. The
  dead global, the presence move (`MF_ACTOR_<ref>_AT`) and the last seen map
  (`<REF>_SEEN`) are per reference.
- **Which reference an instance is.** Its slot, `L_SLOT`, found at its first
  run from the map, hex and elevation it was placed on; for such a base a
  copy finds its reference's slot the same way (no two people of a map share
  a hex). The presence rule, the presence check and the dead global test it.
  Everything already told apart by the slot (groups, the package bus, actor
  state) then serves the copies too. An instance of a reference without
  copies runs no presence rule and is always "here" (`Gen::unless_here`).
- **Groups.** `apply_self_groups` leaves a copy alone: the presence rule,
  which asks the groups first, decides. A copy whose reference is in no group
  is no longer counted as disabled; it is hidden because its reference is
  elsewhere.
- **`MoveTo` on itself** in the program of several references moves the
  reference of the instance that runs it.
- **One reference:** nothing changes, in the map stage or in the programs.
- **Limits.** When two references of a base are led to one map by a package
  alone, one has a copy. The places a package walks to were still the base's:
  see 14.50.

### 14.31 Talking activators speak (2026-12-23, `fix32`)

- **The fault.** A talking activator (`TACT`: an intercom, a radio, a
  computer with a voice) is a speaker of its own (`ActorKind::Talking`): using
  its object opens its dialogue. But `source::load::load_dialogue` kept an
  INFO only when its speaker was in `SimSource::actors`, which holds people
  and creatures. Every line said by a talking activator alone was dropped
  while loading, the build then found no line naming one, and using it only
  said "You see". The tests built their source by hand and did not see it.
- **The rule.** The speakers an INFO may name are the actors and the bases of
  the slice's placed references whose signature is `TACT`
  (`SimSource::bases`, filled by `load_refs`, which runs before
  `load_dialogue`). One that is not placed adds no lines.
- **It is no critter.** `packages::compile` makes no run for it, so it has no
  packages, team, fights or presence rows; the bark pass and the critter
  programs left it out already.
- Test: `a_placed_talking_activators_lines_are_loaded`, through the loader,
  on the new fixture `mir::fixture::talking_console`.

### 14.32 Usable objects outside a storey's height band (2026-12-23, `layer-42`)

A kept storey is one elevation, sliced in one band of height over one floor
(the cut 210 above it, `floor_band` around it, `hang_clearance`). A storey is
not that flat: joined landings, pits and merged islands belong to it and lie
outside its band, and what stood there was left off every elevation. In a
world layer `layer::hand_down_usable` (pure parts: `crate::handdown`) hands
the usable objects of an interior among them to the slicer. Scenery,
decoration and teleport doors (`doors_onto_floor`) are not its concern; the
Goodsprings and Saloon slices are not world layers and never reach it.

- **Which.** A reference with a key in the scene (`interactive`), not a
  trigger volume, that no elevation's cut keeps, and that would be missed: any
  terminal or talking activator; a container with items, a script, a lock or a
  name; an inner door; an activator or furniture whose script has
  `begin OnActivate` or a block that runs when it is touched, hit or broken,
  or that is named; an activator that gives water (`WNAM`); a loose item that
  is named (inner doors without script or lock, touch and water since
  `layer-61`).
  "Named": a quest target, or named by a script, a condition or a package
  (`Records::ref_referrals`), or the activation parent of another reference
  (14.39, since the metroc05 patch): a switch without a script opens a gate, and was
  left off without a word. The bounds are the slicer's own
  (`SlicerConfig::mesh_facts`).
- **One elevation each** (`one_elevation_each`, `layer-61`). Two floors merged
  onto two elevations (14.9) are told apart by their boxes, and what stood in
  both was built twice: two doors of which scripts, locks and the placement
  index knew one, in the Taft tunnels the one nobody reaches. A door,
  container, terminal, talking activator, activator, piece of furniture or
  item that several elevations' cuts keep now stays on its own floor's alone.
- **Which floor** (`home`). Of the navmesh triangles (connectors excepted) it
  can be used from, the nearest at or under its lowest point (16 units of
  slack), else the nearest above. "Can be used from": within 150 units of
  eyes 120 over the floor, the first 64 units off the navmesh free, since the
  navmesh keeps clear of walls and furniture. An object no floor reaches
  is had from the floor it is seen from (`home_in_sight`, `layer-61`): the
  player walks the ledge, the rubble and the pit beside the navmesh too. At
  most 300 units beside the floor, 120 over it or 240 under it, and with no
  mesh of a STAT, SCOL or DOOR between the eyes at the floor's nearest points
  (eight are tried) and the object's top (`layer::Sight`); not for inner
  doors. Else it stays off: a merchant's chest and a helper switch under the
  floor are out of the source player's reach on purpose. One whose floor's
  storey is built nowhere (14.56) stays off too.
- **Where it is** (`seat`). At its origin; but when its mesh lies wholly more
  than 150 units (a hand's reach) from there in plan, at the middle of its mesh.
  Some rooms are modelled in pieces that all keep the room's origin: the
  controls of the planetarium's desk (museum05) lie far from
  theirs, which is the middle of the dome, well under them and with no floor in
  reach. Its floor and its hex are looked for from there, and the slicer draws
  it where it was (`SlicerConfig::stands`). Only for the objects of this
  section: one that an elevation keeps by itself still stands under its origin.
- **Once.** It is handed to that storey's elevation alone, at its own height
  over its own floor (on the floor if the cut would still skip it). The other
  elevations skip it as before.
- **Which hex** (`stand`). An object on a hex nobody walks with a walked one
  beside it (a wall, a desk) stays: it closes nothing and is used from
  beside. On walked ground it stays only if it does not part the ground
  (`parts_ground`, the rule of the exit grids) and is not on or beside a
  door's hex or a stair landing; else it goes to the nearest walked hex that
  qualifies, at most `ASIDE` (300 units) and one hex away; with none left, to the
  nearest hex another object was handed to; else it stays off. An inner door
  keeps its place, in or beside walked ground, or stays off; so does an
  activator that works only by touch or a hit (a cloud of gas), which beside
  its place would only be in the way.
- **Objects that start disabled** (all kinds since `layer-52`; usable ones
  before). `apply_enable_groups` judged an interior by the scene's single cut,
  before the storeys were known, and left off a group member outside it: a
  force field or a charge that a script switches on upstairs never appeared.
  In a world layer it hands on every member that starts disabled and that the
  slicer skips only for its height, or bakes at the scene's floor, and
  `settle_hidden` asks each elevation's own slicer once the storeys are
  planned. The member is a hidden object on each elevation that makes an
  object of it. One that would bake it into its ground gets it back switched
  off. One that no elevation takes leaves `hidden` and is listed under "left
  off", with each elevation's reason. Trigger volumes, lights and markers are
  no objects, as before. In practice it adds unscripted furniture: every other
  child of an enable group counts as named, so was judged on its own floor
  already. A logic-only build hands its slicer the hidden members too.
- **Report.** The map report's "Storeys" section names each object handed
  over (height over its floor, hex from and to) and each one left off, with
  the reason: storey not built, out of reach, no hex.

### 14.33 Ammunition in rounds, and vendors (2026-12-23, `fix33`, `layer-43`, `map-13`)

**Scripts count rounds, objects are packs.** The source counts ammunition in
rounds everywhere (`AddItem Ammo 36`); one Fallout 2 ammunition object is a
pack of K rounds, K being the pack size of its prototype (SPEC-011 section
3.13).

- **Data.** The `sim` stage reads K from the prototypes the map stage wrote
  (`sim::ammo_packs`: the items of `map-sim.json`, through the layer's
  `items.lst`) into `LowerFacts::packs`, by PID. An item that is not there is
  counted one for one. No form and no pack size is in code. The packs are part
  of the stage's cache key.
- **Giving and taking.** n rounds are `ceil(n / K)` objects (`Gen::objects`):
  `AddItem`, `AddItemHealthPercent`, `RemoveItem`, a leveled list's items (the
  call's count times the list's, then rounded), `PlaceAtMe`, and the restocks
  of `AddItemToLeveledList`. A count known only at run time is rounded by the
  program.
- **Counting.** `GetItemCount`, in code and in conditions, is the packs times
  K. An inventory entry has one partly used pack at the front and the rest
  full (SPEC-011 section 3.13), but `obj_is_carrying_obj_pid` gives packs, and
  no script word gives the front pack's rounds (`get_weapon_ammo_count` answers
  for weapons only). A partly used pack therefore counts as full: a count is
  never too low, and at most K - 1 rounds too high. What a script gave for n
  reads back as at least n, and taking what was read takes it all.
- **Containers, bodies, stock, ground items** were in packs already
  (`catalogue::stack` and the placed items): there the front pack does hold
  the odd rounds, as the map file stores them.
- **Not exact:** a script gives whole packs only (40 rounds of 12 are 48), and
  the rounds loaded in a weapon are not counted.

**The barter screen opens with the line.** A result script after the line that
calls `ShowBarterMenu` (`dialogue::opens_barter`) runs, whole, just before the
last part of its line is shown, and only then; other scripts with calls still
wait for an option or the end of the talk. Until `fix33` the screen was asked
for when the player left the line, after the talk was over.

**A merchant carries its chest.** The source's barter screen offers the
merchant container of the placed person (`XMRC`), which mostly stands in a
cell of its own; the engine's offers the merchant's own inventory (SPEC-011
section 3.17). The catalogue adds the chest's contents to what the person
carries, drawn with the chest's own seed, merged with equal items, at most
`max_contents` more stacks beside `max_carried` of its own.

- A chest that stands on a built map keeps its contents too; two merchants of
  one chest each carry a copy.
- The stock is on the merchant's body when it dies, which in the source it is
  not.
- What scripts do to the chest later (`SetMerchantContainer`, restocks, items
  moved in or out) does not reach the merchant.

**Caps** are an ordinary item to the engine, so caps on the merchant's side of
the table are marked up as goods are. SPEC-011 section 3.18 leaves money out of
the markup, but the engine takes only PID 41 for money: its
`WorldRules::currency_pid` has no layer key. Open, with the engine.

### 14.34 A greeting does not activate the greeter (2026-12-23, `fix34`)

- **The fault.** A force-greet or a script's `StartConversation` with the
  player asks for its dialogue with `dialogue_system_enter`; the engine opens it
  by the talk entry, as the player's click does. `talk_p_proc` ran the actor's
  `OnActivate` blocks first and spoke only after an `Activate` there. An actor
  whose block refuses the player for a while (it returns at a quest stage) so
  refused his own greeting, which then counted as given. In the source a greeting
  activates nobody, and such a block keeps only the player from talking.
- **The rule.** In a program with a conversation with the player, `OnActivate`
  blocks and a dialogue (`Gen::greet_mark`), the greeting stores the game time in
  the program variable `d_greet` just before its request, and `talk_p_proc` goes
  straight to the dialogue for a talk opened at that moment. The player's click
  runs the blocks as before.
- **The mark never outlives its request.** The engine drops a request in
  combat, with a dialogue open or when the actor is dead. The talk clears the
  mark; the actor's next `critter_p_proc` clears it before anything else, also
  when he is hidden; and it counts only within
  `conversation::GREET_MARK_TICKS` (1) of its request. A hidden actor asks for no
  dialogue and sets none.
- Programs without all three are unchanged. Tests: `tests/conversation.rs`,
  `a_greeting_does_not_run_the_actors_on_activate` and the two after it.

### 14.35 A place nobody can travel away from has no world-map exit (2026-12-23, `layer-44`)

- A whole-world exterior gets one town-map exit beside its entrance
  (`links::world_exit`). A worldspace marked "can't fast travel" (`WRLD`
  `DATA` bit 1: the Lucky 38's upper floors, Caesar's tent, Tranquility Lane,
  Paradise Falls and four more) gets none: the source lets the player out by
  its doors only. A fight on the Lucky 38's penthouse floor had carried the
  player onto that exit and off to the world map.
- `Records::worldspace_bars_fast_travel` reads the mark,
  `BuildOptions::world_exit_barred` carries it; the map notes name the exit
  that was left out.

### 14.36 A presence copy has its original's figures and kit (2026-12-23, `layer-44`)

- A person who moves between maps stands on each of them as a copy
  (`presence_of`). The copy's reference is not in the loot catalogue, so all
  842 copies of New Vegas (475 people) had default figures, no weapon and no
  armour: the Legate in his camp had the default figures, far from
  his own. `loot_build::kit_of` now falls back to the
  original's entry, as `creature_of` did.

### 14.37 A creature's side comes from its own records (2026-12-23, `layer-44`)

- The loot catalogue looked for an actor's AI data and factions among NPC
  records only, so every creature had "no AI data" and only the editor-id
  patterns of `rebalance/*.toml` could make it hostile: 1,192 of 2,276
  creatures of Fallout 3 and 2,122 of 2,222 of New Vegas stood friendly,
  deathclaws among them.
- `Source::actor_supplier` follows the templates of NPCs and creatures alike;
  `Source::side` and the inventory of a templated creature use it. The rules
  are those of people (`Hostility`); the patterns decide only where a record
  has no AI data.

### 14.38 A move is made once, and a follower keeps company (2026-12-23, `fix35`)

- **The fault.** `MF_ACTOR_<ref>_AT` was set by a `MoveTo` to another map and
  never went back to 0, so the person stood there for good. In the source
  `MoveTo` moves once and the packages go on: a person whose package has a
  place elsewhere walks there. And a person whose package follows someone was
  shown on the home map only.
- **What ends a move** (`Gen::end_move`, `SlotPresence::leaves`): a freshly
  selected slot with a place of its own on another map, when a way leads there.
  A place is a fixed spot or the editor location; for a dialogue with no place,
  or a follow of someone who is on one map only, the maps that one stands on.
  - On the map it was moved to, while the player watches: it walks to the door
    and hides there. With no door on that way it stays until the player is
    elsewhere. The entry to the map never ends the move, so the player who
    arrives after the script meets the person.
  - On any other map: once the player has seen it where it was moved. Before
    that only when the player enters the very map its slot puts it on.
  - The global is then 0, and the presence rows decide as for anyone else.
    `<REF>_SEEN` is set to the map it was seen on.
- **What leaves it in place:** no slot; a slot with no place, with its current
  location, or whose place is on the map it was moved to or on no map with a
  copy of it; and a place no way leads to. A way is a chain of
  the exits' doors, or the open country: every exterior reaches every other
  (`SimSlice::outdoors`). A room no door joins to an exterior is closed. The
  source keeps people it has no use for in such rooms, with packages at their
  editor location: moved out of one, they do not go back.
- **A follower** (`packages::company`, `SlotPresence::with`; follow, escort and
  accompany packages):
  - of the player: shown on the player's map, when a copy stands there. When
    the player's party holds a member of the same prototype, only that object
    shows, not the copy of the map (`party_member_obj`; not for a base with
    several references).
  - of someone with copies: shown where that one is shown on the current map.
    While that one is switched off or dead, the follower is at home. A map entry
    leaves the follower as it was; the map update it ends with decides, when
    all have judged (14.201).
  - of someone on one map only: on that map.
  - The map stage makes no copies for a follow: without one on the map of the
    one it follows, it is not shown there.
- **A move to a map without a copy** is not made: the person stays, and the call
  counts as a fallback ("no presence copy"). Before, once another move had given
  a single-reference person the global, such a move hid it on every map.
- **The report** has a note per person and map: "moved to M, taken on by P".
- **Limits.** (A copy's conditions on its own whereabouts: 14.174, 14.181.) A one-way door counts both ways. A
  walled-off exterior worldspace counts as open country.

### 14.39 Activation parents (2026-12-23, `fix36`, records revision 6, `layer-55`)

A placed reference may name others whose activation activates it (`XAPR`: the
parent and a delay in seconds, any number of them; `XAPD` bit 0: "parent
activate only"). Nothing read them: a door behind a switch stayed shut.

- **Records.** `fnv-esm` decodes both (`PlacedRef::activate_parents`,
  `activate_flags`); `mir` keeps `activate_parents(reference, seq, parent,
  delay, parent_only)` (`Records::activate_parents`). `XAPD` without `XAPR`
  means nothing. A parent is a referral of its own
  (`RefReason::ActivateParent`), so an unscripted switch is a usable object
  (`activation_named`); the child is not made one by the link.
- **When children follow.** With the parent's default action, as the source's
  scripts use it: a parent with no `OnActivate` block passes on any
  activation, one with such a block only when a block calls `Activate` on
  itself. The child's blocks run with the parent as the action reference, and
  its own children follow in turn.
- **The way** (`transpile::activation_parents`, `codegen::activation`). Through
  the child's activation mailbox, which its program reads on its next tick on
  its own map: a child elsewhere waits for the player to come. Values: 1 the
  player, 2 another object, `3 + n` the child's parent `n`. One activation
  waits at a time, the first. A delay is a due time (`DUE_AV`, game ticks); it
  runs on while the player is away.
- **Doors.** An inner door activated by another object is unlocked and opened,
  or closed when open: the source has doors locked "needs a key" without a key
  that only a switch opens. The player's hand still finds the lock. The same
  now holds for any door with a program that a script activates.
- **Doors kept from the hand** (extended by `fix50`). A child marked "parent
  activate only" refuses the hand. So does an inner door whose base has no
  display name: secret doors, gates and hatches that only scripts and switches
  move (14 in both games). The rule holds when something here can open the
  door: a parent that can act, a script that activates it (`X.Activate`) or
  opens it (`X.SetOpenState`), or its own open state. With none of them it
  answers the hand and is reported. Of these doors, one the source marks open
  (`ONAM`) opens when the player first enters its map, once; a later
  activation closes it. Other doors marked open start open when 14.70 keeps
  their state, else shut. A nameless
  door with exit grids is a passage and is left as it is.
- **How a door stands.** Kept by its own program in a global (14.70).
- **Parents with no object** (under a floor, a trigger volume with no program,
  deleted): a script's `X.Activate` activates the children there and then; in a
  chain it is passed over and its delay added.
- **Loops** (field panels that name each other): each member keeps a mask of
  the members the activation passed (`WAVE_AV`), so each runs once. At most 30
  members a loop.
- **A switch that is only a parent** gets an object also when it has no script
  and nothing names it (since `metroc05`; before, the hand-down left it off
  without a word and what it opens stayed shut: five things in Fallout 3 had
  all their parents missing so, none in New Vegas). A thing no parent and no
  script can reach is never shut for good: it answers the hand, and the report
  names it, as above. That holds for gates (14.82) too.
- **Left out**, and reported: a child with no object and no children (a light,
  a sound), an activator with neither script nor children, an actor without a
  script.
- Programs on no link are unchanged but for the door rule. Tests:
  `transpile/tests/activation_parents.rs`.

### 14.40 A trigger box stays a box (2026-12-23, `fix37`, `layer-49`)

- **The fault.** A trigger volume reached the simulation as a hex and the
  radius that covers its farthest corner. A long thin box became a disc:
  over the 1,103 boxes of New Vegas's main worlds the disc has a median 4.8
  times the box's area. At Hoover Dam the boxes beside the road, which put a
  fallen player back on it, covered the road itself. The corners were also
  turned the wrong way (positive yaw is clockwise, section 1).
- **The rule.** The map stage writes a box's two pairs of sides as whole
  number inequalities over a hex's lattice coordinates (`TriggerRef.box`,
  `transpile::ir::TriggerBox`; `placements::project_box`). Each pair is
  widened by half the largest step between neighbouring hexes across it: the
  least that lets no walker step over a box thinner than a hex. The hex under
  the centre always counts.
- **The program** tests the radius first, then the sides. Spheres, and
  indexes written before this, keep the radius alone. The spatial script's
  own radius is unchanged, so a step out of the box is still seen.
- **Its own name.** `GetIsReference <itself>` in a volume's script is
  answered at build time, as `GetSelf ==` is: a volume is no object, so the
  run-time comparison never held (45 volumes in Fallout 3, 43 of them the
  gates of Liberty Prime's march).
- Tests: `a_box_covers_its_footprint_and_nothing_steps_over_it`,
  `a_box_is_entered_on_its_own_hexes_only`.

### 14.41 A place on another storey (2026-12-23, `fix38`)

- **The fault.** A walk stays on its elevation, so a slot's place on another
  one moves the actor there (`move_to`). That step was written only for an
  actor whose places on the map lie on more than one elevation. One whose
  places are all upstairs, and who stands downstairs, walked to the place's hex
  number on his own storey and stood still (Liberty Prime on `pentagon`).
- **The rule** (`Gen::storeys`): the step is there when the actor can stand on
  another elevation of the place's map: where its references and their presence
  copies are placed, where its slots' places, patrols, sandbox hexes and
  arrivals lie, and where a script's `MoveTo` puts it (`Module::moved`, only
  targets the code names).
- **Whose places:** every travel, guard, patrol, sandbox and hub exit. Before,
  only a travel or guard to a fixed spot. A patrol starts at its first point. A
  sandbox changes storey before it draws a hex.
- **Back to where the actor is placed** (the editor location): its elevation is
  that of its placements on the map, when they share one. That move waits while
  the player is within the hold distance on its storey.
- **When:** at an evaluation, never on a slot picked earlier: a `MoveTo`
  without `evp` is first judged again. The player sees the actor vanish: there
  is no walk by the stairs.
- **Limits.** A place near the current location, or near a person, has no
  storey. A force-greet with a location still starts only on that storey. An
  actor whose references stand on several elevations of one map has no known
  editor storey.

### 14.42 A reference held in a variable (2026-12-23, `fix39`, `layer-51`)

- **The fault.** `set Next to X.GetLinkedRef` stored none, and
  `Next.GetLinkedRef` read none, so a script that goes down a chain of links
  reached nobody. `Next.Enable` changed the object on the current map and no
  state. The map stage therefore wrote people the source switches off as
  shown when another reference links to them: 476 in New Vegas, 446 of them
  the reinforcements in the halls of Hoover Dam.
- **What a variable can hold** (`transpile::ref_flow`): the placed references
  that all `set`s of the module can store in it, through copies and links, to a
  fixed point. `X.var` and the script's own `var` are one variable. A program
  narrows its own script's variables to what its own references store: a
  trigger volume's chain is its own.
- **The lowering.** The variable still stores the slot number. Its linked
  reference, `Enable`, `Disable`, `MarkForDelete` and `GetDisabled` on it are
  a choice over those references, each with its own link or group. The same for
  `GetLinkedRef.Enable` in a program of several people with different links.
- **Groups of one** (11.10) also go to what such a call can reach, and the link
  chain's references get slots.
- **A program for everyone in a group:** a person with no script, package or
  dialogue had none, and only its own program shows a person.
- **The map stage:** a person the source starts off is written hidden, linked
  to or not (`actor_starts_hidden`).
- **Limits.** What only the running game knows is not followed: `GetActionRef`
  and its link, a spawned object. A chain through a marker ends there; a
  marker at its end can be switched (14.50). A `GetSelf` stored in
  another script's variable is read back as the reader's own object, as before.
  An object program with several references and different links reads none.

### 14.43 How a peaceful person fights (2026-12-23, `layer-50`)

- **The fault.** Everyone not hostile by the records took the builder's most
  careful packet, "Addict - Wimpy" of the base `ai.txt`: the engine makes its
  bearer flee at a high hit point mark, so once a script or the player made an
  enemy of a soldier, he ran. 5,539 of New Vegas's 6,035 placed people had it.
  A played fight won against such people proves nothing.
- **The rule**, for a whole world (`CatalogueInput::by_confidence`): the
  packet follows the actor's own confidence (`AIDT`, second byte, after its
  templates), by `[convert.hostility] confidence_packets`: cowardly people
  keep the careful packet, cautious ones take "Peasants", average "Caravan
  Guard", brave "Vault Guard", foolhardy "Merc Raider". Without AI data, the
  careful packet. No packet makes a person hostile; the team is unchanged.
- The rendered single-area slices keep the old packet.

### 14.44 A line can keep its speaker (2026-12-23, `fix40`)

- **The fault.** A conversation between two people changed the sayer after
  every line. The source says so itself: an INFO's "next speaker" (`DATA`,
  second byte) is 0 for the other party and 1 for the same one. 199 lines of
  Fallout 3 and 139 of New Vegas say 1; after one of them the wrong party was
  asked for the next line, had none, and the conversation ended there. In
  Raven Rock the president's talk with Autumn stopped at its second line, so
  Autumn never left the cell.
- **The rule.** `InfoFlags.same_speaker` carries the byte; the beat after such
  a line belongs to the side that said it (`conversation`).
- Tests: `a_line_that_keeps_its_speaker_is_followed_by_the_same_party`.

### 14.45 An object says what a script asks of it (2026-12-23, `fix41`)

- **The fault.** `X.Say topic` from another script leaves the request in X's
  say mailbox (`MF_RT_<BASE>_SAY`). Only the programs of people read it: an
  intercom, a radio or a loudspeaker (a talking activator with dialogue) was
  asked and stayed silent, and its `SayToDone` blocks never ran.
- **The rule.** The program of an object that has dialogue, and whose mailbox
  some script writes, reads the mailbox in its timed event, as a person's
  does, and then runs its `SayToDone` blocks. Every other object's program is
  unchanged.
- **Limits.** The mailbox belongs to the base: several references of one base
  share it. A line said as another actor (`Say topic flag Actor`) is not among
  the object's own lines and stays unsaid.
- Tests: `a_talking_activator_says_what_another_script_asks_of_it`.
- **To whom** (`fix43`). `X.SayTo Y topic` with somebody other than the player
  as Y: a line may ask who is spoken to (a condition run on the target), and
  every such term was read of the player. A line kept for Y was never said, and
  where all lines of the topic are, X was silent and its `SayToDone` blocks did
  not run: the President's eye in the hero's cell, asked to call the Colonel
  away. Now the lines are picked with the terms that say who Y is (its base,
  voice, race, class, factions, reference, whether it is a creature) decided from
  Y, by the speaker's own `SayTo` and by a request in the say mailbox alike. A
  topic whose lines ask none of this compiles as before.
- **Limits of it.** `GetIsSex` stays the player's: lines name the player's own
  sex by reference, and a compiled condition no longer tells the two apart. Other
  terms on the target (distance, health, alarm) still read the player.
- Tests: `a_line_for_one_listener_is_said_to_that_listener`,
  `a_listener_decides_who_is_spoken_to_and_nothing_else`.

### 14.46 A window holds the ground a story road needs (2026-12-23)

- **The fault.** An exterior window is centred on its marker and the quest
  content around it. Ground a road needs may lie just past its edge: north of
  the Citadel the ramp to the first gate of the last march lay 100 units
  outside its window, so there was no way from the yard to the gate.
- **The rule.** `[[override]]` takes `hold`, a list of points of the area's
  worldspace (source units). The area's window moves by the least that takes
  them inside by the marker margin, before any window is placed; its marker
  stays inside by the same margin. Windows placed later fit around it. A point
  no window with the marker can hold is an error, and so is `hold` beside
  `layer`, whose windows are fixed. Without `hold` nothing moves.
- **Data.** `slices/world/fo3.toml`: `PentagonMarker` holds (41441, -42927).
- Tests: `an_override_can_make_a_window_hold_a_point_past_its_edge`.

### 14.47 A script opens a door and sees it open (2026-12-23, `fix42`, `layer-57`)

- **The fault.** Two causes, both on the purifier's inner bulkhead, whose script
  opens it and waits until it reads open. `GetOpenState` on a door is
  `obj_is_open`, which the engine answers by the object's frame number (not 0 is
  open): the builder's art has one frame, so an open door read as closed, by hand
  or by script. And the quest locks this door before a script opens it: in the
  source a lock does not hold a script, but `obj_open` refuses a locked object.
- **The frame rule**, for a whole world: a door whose open state a script reads
  gets art of two equal frames (`BuildOptions::state_doors`). These are the doors
  a script names in `<name>.GetOpenState`, those whose own script asks, and the
  linked reference of an object whose script asks. The door looks as before.
  Every other door, and the rendered single-area slices, keep one frame.
- **The lock rule.** `SetOpenState` on a locked object lifts the lock, opens or
  closes, and locks again.
- **Since 14.70** the state itself is a global and no longer read from the art;
  the two frames only change how such a door swings.
- **Limits.** The engine has open and closed only: a script never sees
  "opening" (2) or "closing" (4).
- Tests: `a_door_whose_state_a_script_reads_has_an_open_frame`,
  `a_script_says_whose_open_state_it_reads`,
  `a_script_opens_and_closes_a_locked_object_and_leaves_it_locked`.

### 14.50 Each of several people has his own place (2026-12-23, `fix45`)

- **The fault.** People of one base share one program, and its places were
  resolved once: a sandbox near the editor location drew its hexes round the
  first of them on the map, so whole crowds and guard posts gathered there (six
  robots on one hex, one of them for ever in the only passage). A travel to
  "the linked reference", a patrol from it and a follow of it took the first
  one's link; when the first had none, everybody waited.
- **`RunSlot::own`** (`OwnPlaces`): the slots are resolved for each reference
  by itself (`packages::own_places`); references whose places or target on
  their own maps differ from the slot's are listed with theirs, equal ones
  together. The slot's own are those of the first reference that has any. An
  object that never moves is kept as its hex, so it needs no slot.
- **Which one an instance is:** the hex it was placed on, `L_ANCHOR`. Where two
  storeys of a map share that hex, its elevation too.
- **Editor sandboxes** are one behaviour for the whole crowd. Who stays put
  (no wandering, or no other open hex) goes to `L_ANCHOR`: no table. Who
  wanders draws from his own hexes: up to 16, and for a crowd on one map
  `CROWD_HEXES` (160) shared by all, at least `CROWD_LEAST` (3) each, spread
  evenly over what the place offers.
- **Going back** (14.55) is measured from the same place: `L_ANCHOR` for a
  crowd, else the first hex he can draw, the nearest to his place.
- **One reference:** nothing changes, except that a linked reference he
  follows is now known to the program.
- **A marker at the end of a chain of links** that a variable holds, when it
  is an enable parent, has a number without an object: `Last.Enable` switches
  its children.
- **Limits.** `GetActionRef.GetLinkedRef` still reads none (one script of New
  Vegas). A place in a cell for which a reference is no nearer than another is
  the same for all.

### 14.51 Who is elsewhere does nothing here (2026-12-23, `fix46`)

- **The fault.** A person with presence copies has an object on each map a
  package can bring it to, and the `GameMode` blocks ran in all of them, shown
  or hidden. A guard who stands on another map answered his officer's call
  here first and took it away, so the officer never saw it.
- **The rule.** Those blocks run in the instance the presence rule shows (7.6)
  and in no other: the source runs an object's `GameMode` while its reference
  is loaded. An instance of a reference without copies always runs them.
- **The party.** A member's own object runs them on any map, whatever the
  presence rule last said of it.
- **Time.** An absent instance keeps its clock going, so `GetSecondsPassed`
  does not count the ticks it stood hidden. Nor does it count the player's
  absence from the map (14.215).
- A person its enable groups switch off keeps the state it had: one switched
  off where it stood goes on (a script may switch its owner on again); one the
  source starts off, with copies, runs nothing before it is first shown.
- **Limits.** Blocks written for a person the player has left ("in this cell
  and the player is not", "not in the player's cell") hold only across the
  storeys or the distance of one map, before and after this change: every
  instance that runs is on the player's map.

### 14.52 Weapons people can use (2026-12-23, `layer-54`)

Three faults that together decided every fight, found by reading the written
prototypes and by striking people in play:

- **Action points.** The source's cost was divided by 4 and could reach 9; an
  average person of the target has 7. Many armed people could not use what
  they held and stood idle when struck. `[ap] source_divisor` is now 6, `min`
  3, `max` 6 (the rebalance tables and the built-in defaults).
- **Shotguns.** A weapon record's damage is that of the whole shot, all
  pellets together; it was multiplied by the pellets once more
  (`emit::rebalance::weapon_spec`). `SourceWeapon` has no pellet count now.
- **The weapon in hand** was the first of the inventory, often a knife with a
  rifle in the bag; the engine fights with what is in hand. It is now the best
  (`mir::weapon_rank`): guns before blades and fists, those before grenades
  and mines, then damage times shots a second (at least 1), the first of equal
  ones. The person is drawn holding it (`mir` records revision 5).
- **Limits.** The person's skills and combat style do not weigh in, nor
  whether the bag holds ammunition. A creature keeps its first weapon.

### 14.53 Who follows the player keeps up with him (2026-12-23, `fix47`)

- **The fault.** A follow walks on one elevation. Someone led over the stairs
  of a map stayed below, and walked about under the player's hex number (Ted
  Gunderson, led from the penthouse to his father). On a map the player came
  to, his copy stood where the map stage had put it, not with the player.
- **The stairs** (`Gen::follow`). A slot that follows the player puts the actor
  beside him when he is on another elevation: on the first free of his six
  neighbouring hexes (`critter_attempt_placement`). With none free the actor
  goes back to where he stood and tries again at his next tick.
- **The door** (`Gen::presence_row`). At map entry the copy of someone who
  follows the player is put beside him, one left on that map earlier too. The
  party's own object is placed by the engine, as before.
- **No party.** He is not made a party member: that would give him orders and a
  companion's place, scripts would not find him on a map without a copy (14.38),
  and in the engine a member who has changed maps and is then removed keeps the
  mark that leaves his script out of the saved map.
- **Who:** everyone with a follow, escort or accompany package at the player.
  Following another person is unchanged. A person switched off follows nobody.
- **Limits.** He appears beside the player: there is no walk by the stairs.
  Without a copy on a map he does not come there (14.38).
- Test: `who_follows_the_player_takes_the_stairs_and_the_door_with_him`.

### 14.54 Beside a trigger box is not in it (2026-12-23, `fix48`, `layer-58`)

- **The fault.** A box is widened to whole hexes (14.40), so someone the source
  places just outside it can stand on a hex it covers. He then counted as
  inside from the start, and `OnTriggerEnter` with his name ran at once, or
  never when the script was not ready for it. Heck Gunderson stands a little
  outside the box that waits for him; his walk into it is shorter than a hex.
- **The map stage** lists with each box the people placed on a hex it covers
  who stand outside it in the source (`TriggerRef.outside`, absent when empty;
  `PlacedObject::trigger_outside`). Heights do not count, as before.
- **The program** (`Gen::outside_at_start`). For a block that names such a
  person, he is not in the box while he stands on the hex he was placed on. He
  enters with his step to another of its hexes.
- **A walk within one hex.** When a package of his has its goal on a hex of the
  box and is fulfilled where he stands, he is in the box on that hex too, once
  he runs that package. The volume's program reads it from the package bus,
  which he gets for this (11.3).
- **Limits.** Blocks whose filter is the player, or nobody, are unchanged; whom
  a block without a filter asks for is under this rule too (14.60). For a base
  with several references only the first two rules hold. Spheres have no sides.
- **Reach.** New Vegas has four such people at a box that names them (Heck, the
  two paladins of Hidden Valley's door, the ranger at Oliver's trap), Fallout 3
  none.
- Tests: `a_box_knows_who_stands_beside_it`,
  `who_stands_beside_a_box_enters_it_when_he_goes_there`.

### 14.55 Someone away from his place goes back (2026-12-23, `fix49`)

- **The fault.** A sandboxing person starts no walk while the player is within
  `packages::HOLD_HEXES` (10), so that a click to talk does not miss. Someone a
  fight had taken from his post so stood where he was, in a passage with one
  way through, for as long as the player waited there for him to leave.
- **The rule.** The hold counts only in his place: farther than the place's
  radius and `packages::AWAY_HEXES` (2) from its anchor he goes back, however
  near the player is. In his place nothing changed.

### 14.56 An interior of more than three storeys (2026-12-23, `fix50`, `layer-61`; landings: `fix64`, `layer-64`)

- **The fault.** A map has three elevations, so an interior of four storeys or
  more lost the rest: people were set down on a floor that was not theirs, and
  objects, doors and markers up there were on no map. A stair led across.
- **The rule** (`layer::further`, a world layer's interiors that are not
  turned). The storeys `world_storeys` leaves out are built on **further maps**
  of the same interior, up to three on each, chosen by the same rule (doors
  first, then size, islands merged), until none is left that is worth it. Worth
  it: a stair chain or a teleport door leads there, and it has ground to walk
  (24 hexes) or holds a person, an item or something a player uses. The others
  stay out and are named in the report as before.
- **A landing is no storey** (`fix64`, `join_landings`, `join_rests`). The rule
  of 14.4 (under 24 hexes: walked with the storey its stair leads to) looked at
  whole storeys only. What is left of a storey whose other floors were merged
  onto kept elevations can be such a scrap too: a dip of one hex with a bottle
  in it became an elevation of its own, all of its five walkable hexes taken by
  its stairs' grids and arrivals, and no hex was free for the bottle (the
  clearance check refused the map, rightly). Now each floor of such a rest
  joins the largest kept storey a connector leads to from it, on the first map
  and on further ones, and what is left out is joined the same way before it is
  judged. A scrap no connector joins to a kept floor is treated as before.
- **The first map is as it was**: its storeys, window, hexes and number. Its
  only changes are such landings, walked with it, and what stands on a storey
  of a further map: that is gone from it. Further maps are planned after every other map of the layer and take the
  numbers behind them, as far as the layer has any left
  (`extra_map_budget`). The builder's stubs come last, as ever, so their
  numbers move up.
- **One map for each reference.** Teleport doors go by the floor the storey
  rule gave them, everything else by the floor it stands on (`home`; a built
  floor first), a trigger by its box's height. What stands on no floor stays
  with the first map, and so does a thing nobody uses that hangs higher over
  its floor than a map draws (`hang_clearance`: a speaker). Plain scenery
  (STAT, SCOL, MSTT, TREE, GRAS, LIGH with neither a name, a link nor an
  enable group) is drawn by every map whose height band holds it, and listed
  in the placement index on its own. The later stages read a map's references, so people, presence copies, patrols,
  packages, markers, triggers, quest targets, `MoveTo` and the exits of other
  maps' doors follow without a rule of their own.
- **Stairs** (`FurtherStoreys::stairs`). A connector's landings on two maps
  are joined by exit grids both ways, next landing to next. "Stairs across
  left-out storeys" now lead only across what is built nowhere. In
  `map-sim.json` such a stair is an exit of its map (`door` is the stair's
  label), so a person's way between storeys can lead through it.
- **Its window** is centred on its own floors and doors, at the default
  spacing where they fit. It is entered at its first teleport door, else its
  first stair.
- **Its name.** The stem is the first map's first four and last two characters
  and `u2`, `u3` (`hoover08`, `hoov08u2`), so an area built alone names it
  like the whole world. It stands behind the first map in the area's map list
  with the same label; it is no entrance.
- **Split interiors.** Of an interior in districts the further maps belong to
  the whole, each stair to the district that owns its landing; an independent
  wing has its own.
- **Clearance.** Items, containers and people at a stair between two maps are
  moved off its grids, ring and arrivals at both ends by the builder's one rule
  (`map_builder::clearance`), as within a map. The check
  (`verify_clearance`) names every fault of every map of a build in one error.
- Tests: `layer::further::tests`,
  `what_stands_on_a_stair_between_two_maps_is_moved_clear_at_both_ends`,
  `the_storey_a_map_leaves_out_is_a_map_behind_the_others`,
  `a_further_map_joins_its_first_ones_area_and_name`,
  `an_object_off_the_navmesh_is_had_from_where_it_is_seen`.

### 14.57 The world map puts the player where the marker says (2026-12-23, `layer-58`)

- **The fault.** Every area was entered at the middle of its map. The source
  puts a traveller at the reference his map marker links to, and stories wait
  for him there: The Fort's lies in the trigger that takes the player's
  weapons, brings Benny and tells of Caesar's illness, some 200 steps from the
  middle.
- **The rule** (`layer::arrival_place`). The area's entrance in `data/city.txt`
  gets the elevation and hex of the linked reference: the nearest walkable hex
  within `ARRIVAL_REACH` (12), inside the engine's view border, on no door's
  grid, and on ground joined to the map's own entry. On another elevation than
  the entry's, the ground must be at least half of that elevation's. A hub's
  entrance to its open map gets it too. Joined is meant as the engine walks:
  nobody goes on from a map's outermost hexes.
- **The volumes of the landing (`fix87c`).** Where the reference itself lies in
  trigger volumes, the hex is the nearest that lies in all of them, when there
  is one within the same reach; it may not lie in a volume that covers neither
  the reference nor the hex the rule above gives. Else that hex stands. The
  Fort needs it: its reference lies past the view border, inside a trigger volume.
- **Else** a satellite area is entered at its marker (section on world areas)
  and any other at the map's own entrance, as before: a marker with no link, a
  link on another map or off this one, no such hex.
- **The maps do not change.** Their own entry stays in the middle, so the
  engine loads them as before, and so does the exit to the world map beside it.
- **A landing past the view border** falls back to the map's own entrance,
  since the view cannot go there. Where a story trigger waits at the landing,
  `hold` (14.46) moves the window. `slices/world/fnv.toml`: `TheFortMapMarker`
  holds (97423, 36175), a point past the landing, because `hold` keeps to the
  marker margin and not to the view border.
- **When a trigger sees him.** The engine runs a map's enter and first update
  programs before it moves the traveller to his hex, and that move runs no
  spatial program. A trigger he lands in takes note of him at his first step
  in it, or at the next map update, at most one game minute later.
- **Limits.** The way back to that exit can be long. An area whose arrival
  point lies on another of its maps still opens on its first one: Hoover Dam
  opens on the dam itself, not on its western end.
- The world report counts and names the areas that moved.
- Tests: `every_area_has_an_arrival_point`,
  `nobody_is_put_down_on_an_island`.

### 14.58 Creatures fight with their own figures (2026-12-23, `layer-59`, records revision 7)

- **The fault.** Every placed creature had the prototype of an untrained
  person: all attributes 5, no skill points, no melee damage, a biped's body,
  the kill category "man", no flags. With loot on the catalogue makes a fighter
  for everybody placed, and it looked for attributes and skills in person
  records alone; a catalogue's fighter wins over the map stage's own creature
  (12.4), so drawn worlds were no better than `--logic-only` ones.
- **The rule.** The catalogue's fighter of a creature comes from the actor
  document's `CreatureFacts` (`emit::rebalance::creature_spec`): seven
  attributes, combat skill for every fighting skill where it is above the
  untrained base, body, kill category and flags as
  `emit::critter::creature_fighter` gives them; hit points and experience
  (`xp_base` and `xp_per_level`) by the people's rule as before; the blow by
  the weapons' `[damage] scale` (Fallout 3 1.0, New Vegas 0.6), as the target
  melee damage, so a bite does 1 to that plus 2. Side, packet, team, weapon and
  goods are the catalogue's, as before.
- **Templates and lists.** `CreatureFacts`, health and level are those of the
  record the statistics flag (0x02) leads to, through leveled lists.
- **The creature type** comes from the record that supplies the body: 37 placed
  super mutants have statistics of their own that leave the type at 0, and were
  animals by them.
- **`--logic-only`** gives a creature no catalogue names (loot off) its figures
  too, as a drawn world does. One without figures stays a plain critter there.
- **The kill category** read the skeleton's folder at `/`, but the paths have
  `\`: a dog and a brahmin were rats. Both are read now.
- **People** with no skill points at all are right: their source skills (a
  first level raider's with small guns) lie below what the engine gives
  the untrained (35 plus agility), and points cannot be negative.
- **Limits.** Resistance a creature has from its abilities (`SPLO`) and the
  effect of its attack (`EITM`: a cazador's poison) are not read. A robot or a super mutant with a gun shoots with the same
  combat skill it strikes with, as the source has only one.

### 14.59 The level an area is met at (2026-12-23, no layer bump)

- **What was.** A placed person or creature whose base leads to a leveled list
  is its first entry at the lowest level, everywhere and for good: at Hoover Dam
  the recruits of a list whose later entries are veterans.
- **The table.** `[[convert.levels]]` in `rebalance/<game>.toml`, one row an
  area; the first row that fits counts, and a place no row names stays at the
  lowest entries, byte for byte. Neither shipped file has a row. Without one the
  tables' digest, and so every cache key, is what it was.
  - `area`: the area's name in the world plan, or a map's stem (the only name
    of an isolated interior, or outside a whole-world layer); `*` stands for
    any run of characters. Hidden copies of a person have the row of the map the
    person belongs to.
  - `level` (default 1): the entry is the first at the highest level not above
    this, the lowest entry when all are above. 1 is the old rule exactly, also in
    a list that begins below 1. From that entry come attributes, skills, hit
    points and level, of a creature its combat skill and blow as well (14.58).
  - `goods` (default false): outfit, items and the weapon in hand from the
    entries at that level too, item lists included.
  - `zone_up_to` (default 0, the zone does not count): `level` is raised to the
    least level of the encounter zone the actor stands in (its own `XEZN`, else
    its cell's, else its worldspace's), but not above this.
- **Looks stay.** Body, face, name, side, AI data and factions are those of the
  lowest entry: actor documents and sprites do not know the table. So a creature
  whose entry has another body than the one drawn, and an actor whose entry is of
  the other kind, stay at level 1 altogether; the report counts them. With
  `goods` a person holds the best weapon of the level that has the art letter of
  the one drawn, and carries a better one of another letter; the report counts
  these too.
- **Not covered.** Containers and merchants' chests (`[convert.loot] level`).
  Actors whose level follows the player's keep their stored minimum. Entries
  scripts add at the start of the game (14.12) are seen by the levels above 1
  and by the goods, not by the actor documents, as before.
- Tests: `level_rules_are_read_in_order_and_leave_the_digest_alone_when_absent`,
  `a_level_picks_the_highest_entry_not_above_it`,
  `a_level_rule_picks_the_entry_and_its_switch_the_goods`.

### 14.60 A trigger without a filter finds whom it asks for (2026-12-23, `fix52`)

- **The fault.** A trigger block without a filter (`OnTriggerEnter` alone) ran
  for whoever stepped, and the looks at map entry and map update (5.7) looked
  for the player only. Someone its script asks for by name, and who came into
  the volume without a step (a `MoveTo`, a change of storey, 14.41), was never
  seen: Liberty Prime stood in the box of his first gate for good.
- **Who is asked for** (`numbering::trigger_names`): the placed people such a
  block compares the action reference with, by `IsActionRef` or through a
  variable set to `GetActionRef`. The two looks look for each of them as for a
  filter's person, and run the blocks for each by himself.
- **The action reference** of a block run by a look is the mover it found.
  Before, it was the engine's source object, which a look has not: a block that
  asked `IsActionRef player` there ran and found nobody.
- **Whose flag.** One "inside" flag served everybody, so one mover inside hid
  the next one's entry, the player's too. The player, each person named and all
  others together have a flag each.
- **Beside the box is still not in it** (14.54), for the people named here too.
  Being moved in counts: he then stands on another hex than his own.
- **Limits.** The others share a flag: two of them inside count as one. People
  asked for by base, faction or a linked reference are seen by their steps only.
- **Reach** (world n41): volumes with a block without a filter, Fallout 3 97 and
  New Vegas 162, none on a map of Goodsprings; 60 and 18 of them ask for a
  person by name (15 and 12 scripts), none of whom starts in his box.
- Tests: `a_block_without_a_filter_finds_whom_it_names`,
  `who_stands_beside_a_box_without_a_filter_enters_it_when_he_goes_there`.

### 14.61 A copy stands at the first place that is on the map (2026-12-23, `fix53`)

- **The fault.** A person gets one presence copy per map (14.30), at the first
  place its packages or scripts name there. A map also carries references that
  lie outside its window (the persistent cell of a worldspace). When the first
  place was one of those, the map stage could not place the copy and refused
  it, though a later place of the same person was on the map.
- **The rule** (`layer::Copies`). The first place holds. When it lies outside
  the map's window, the next place of the same reference on that map that is
  inside takes over, from a package or a script. Who has a copy where, and how
  many, does not change.
- **No place inside.** The copy stays at its first place, and the map report
  names it as before ("not placed: its position ... is outside the map").
- **Reach** (world n41): refused copies, Fallout 3 15 and New Vegas 32; with a
  package's place on the map 3 (Liberty Prime at Irradiated Metro, the Mechanist
  at Canterbury Commons, a servant robot at Georgetown) and 2 (two
  at the sharecropper farms).
- Test: `a_copy_whose_first_place_is_outside_takes_the_next_one_inside`.

### 14.62 Things break, and people shoot at things (2026-12-23, `fix54`)

- **The fault.** `DamageObject`, `GetDestroyed` and `UseWeapon` were dropped,
  `GetDestructionStage` read 0, `OnDestructionStageChange` blocks never ran, and
  a package that uses a weapon (type 16) left its actor standing. The buses in
  Liberty Prime's way never burst, so his quest's stages 21 to 24 never came.
- **What breaks** (`transpile::destruction`): a placed thing whose base has
  destruction data (`DEST`, `DSTD`) and that a script damages or a scripted shot
  is aimed at. Nothing else hurts a thing here; any other is whole for good,
  keeps nothing, has no clock and reads 0.
- **Damage** counts from 0 up to the record's health, in a campaign global
  (`<ref>_DAMAGE`) for a thing other code names, else in a local of its
  instance: kept in a save and across maps.
- **Stages.** One is reached when the health left, in percent, is no more than
  its own. The number `GetDestructionStage` gives and
  `OnDestructionStageChange n` asks for is the stage's *model damage stage*, not
  its place in the record: only so do the numbers of the games' own scripts
  exist. A blow stops at the first "cap damage" stage it reaches. From the first
  "destroy" stage on `GetDestroyed` is 1 (without one, at no health left).
- **Its own program**, once a second: a stage's self damage; then, when it has
  arrived at another stage, that stage's blocks, once for the stage and not for
  the blow. A stage that caps damage always runs, since no blow passes it;
  others that a second's blows pass over do not. "Disable" hides it.
- **Shots** (`transpile::shooting`, `Runner::Shoot`). The package's actor goes
  to its place, turns to the target and plays the attack animation of the
  weapon's family (a creature its one attack): the record's bursts, shots,
  pauses and repeat (`PKW3`). An automatic weapon's burst is one animation. The
  last burst completes a package that does not repeat.
- **At whom.** Things, markers, volumes; people only when the record or the call
  says "do no damage". A shot takes the weapon's damage from the thing it is
  aimed at, never from a person. A marker or volume stops no shot: the nearest
  thing at it is hit whose script has an `OnDestructionStageChange` block,
  within the volume's radius or 5 hexes of the marker.
- **`X.UseWeapon`** leaves the shot's number and its bursts in two globals of the
  shooter (`_SHOT`, `_SHOT_DUE`); his own tick fires them a second apart, before
  his packages. One he could not begin within a minute is forgotten.
- **Never** in a fight, in a dialogue, while he moves, or on another map or
  floor than the target. A tick starts one animation at most; missed shots are
  not made up for.
- **Not made**: the projectile or beam, its sound, a weapon's explosion and what
  it hurts (a stage's own: 14.193); the look of a damaged or destroyed thing, which
  goes on blocking until a script or "disable" takes it away; shooting from
  another place than where he stands; damage to a person (a script's `DamageObject`).
  Shots at people who may be hurt stay counted losses. `SetDestroyed` stays
  dropped.
- Tests: `crates/transpile/tests/breaking.rs`,
  `the_party_bus_reads_as_its_record_says`, `a_whole_thing_is_in_no_stage`.

### 14.63 A person's first four locals are the engine's (2026-12-23, `fix55`)

- **The fault.** Fallout 2 keeps a person's reaction to the player in the first
  four locals of his script (SPEC-006, "Initial NPC reaction"): 0 the number, 1
  its category, 2 whether it is worked out, 3 the sign reputation counts with.
  Our critter programs had their own there: 0 which placed person the instance
  is (`L_SLOT`), 1 `L_INIT`, 2 `L_TALKED`, 3 `L_FLAGS`.
  - When the player attacks someone the engine writes 1 to local 0 (SPEC-009
    section 3.4). He then was the person of slot 1, or nobody: his death set
    nobody's `_DEAD`, and one who survived was no longer found by name on the
    next visit. Fallout 3's Autumn died at Project Purity and his quest waited.
  - With local 2 set, which was our "has talked", the engine took the slot for
    the reaction. A price hung on the order in which people are placed.
- **The rule** (`codegen::generator::locals::ENGINE`, 4). A critter program
  counts its locals from 0 as before; the assembler puts them 4 higher
  (`ProgramAsm::reserve_locals`), in the code (dead code too) and in the
  manifest's `local_vars`; the maps do not change. Locals added later at the
  end of a critter program move with it. Programs of objects, terminals, notes and volumes keep theirs.
- **The guard** (`codegen::check_locals`). A critter program that reads or
  writes one of the four is refused, in every build.
- **Prices.** The engine now works the reaction out: 25 + 5 x Charisma, + 10 per
  rank of Presence, + reputation. With no reputation that is 30, 50 and 75 at
  Charisma 1, 5 and 10, all neutral (26 to 75), so the factor is 1.00. Nothing
  counts twice: disposition and `ShowBarterMenu`'s discount do not reach a
  price. Before, by the slots in the programs of world n41:

  | programs that open a trade | x 1.25 (slot 0 to 25) | x 1.00 (26 to 75) | x 0.85 (above 75) |
  | --- | --- | --- | --- |
  | Fallout 3, 82 | 3 | 6 | 73 |
  | New Vegas, 67 | 24 | 2 | 41 |

  Played in both worlds: the prices seen at Moira's and Flak's rose, as the
  factor says.

  Someone the player attacked before the first trade counts as bad (x 1.25)
  only if his reaction was worked out before; else the first trade works it out.
- **"Tell me about"** refuses at a reaction of 25 or less. It did so for
  everyone with a slot up to 25 once he had talked; now it opens for him.
- **Saves.** A saved map keeps the locals of the layer it was saved with; a save
  from before this change does not fit.
- **Reach** (world n41): programs that read the slot, Fallout 3 831 of 1,039
  (61 when they die), New Vegas 1,448 of 2,105 (273 when they die).
- Tests: `a_critter_program_leaves_the_engines_locals_alone`,
  `one_the_player_kills_dies_as_the_person_he_is`,
  `one_who_survives_a_fight_is_the_same_person_on_the_next_visit`,
  `the_reaction_the_engine_keeps_with_a_person_is_its_own`.

### 14.64 Room for larger circles on the world map (2026-12-23, `layer-62`)

- **The fault.** The world map heads for a city taken from the town list at a
  point up to 16 pixels a side off its centre (SPEC-019 3.12.3, four draws) and
  enters it only from inside its circle. In crowded quarters our circles are
  Small (radius 7), which hold 0.156 of the journeys (Medium, 13, 0.505; Large,
  20, 0.965; `emit::city::arrival_share`): a player presses the button again
  and again. A click on the city itself goes to its pixel and is not hit.
- **The setting.** `city_spacing` of the world file, one per game
  (`world::spacing::space`, after `project::project`). The owner chose on
  2026-12-23: `small_to_medium` for Fallout 3, `large` for New Vegas:
  - `off` (the default): every area where it was,
    the plan files byte for byte.
  - `small_to_medium`: only the areas whose circle is Small move, as far as a
    Medium one needs. Every other area keeps its place and its circle, and no
    area changes order with its nearest neighbour, north and south or east and
    west.
  - `large`: areas move, from the places the source gives, until every circle
    is Large. The main worldspace is settled first and does not move for the
    others.
- **How.** `spacing::settle` pushes two areas that are too close apart along the
  line between them. The distance asked for grows by a pixel at a time, so that
  a dense quarter swells as a whole; asked for at once, areas jump over each
  other. No two circles touch. A world with no room for that keeps its places.
  `world-report.md` says how many areas moved, and how far each is off its
  projected pixel.
- **Measured** on the plans of both games, against `off`. The hit rate is the
  share of orders from the town list that get in, mean over the areas and at
  the worst one; the last row counts the pairs within 100 pixels of each other
  that stand the other way round by 5 pixels or more on both maps.

| | Fallout 3 off | small_to_medium | large | New Vegas off | small_to_medium | large |
|---|---|---|---|---|---|---|
| Small, Medium, Large | 97, 30, 89 | 0, 127, 89 | 0, 0, 216 | 41, 33, 123 | 0, 74, 123 | 0, 0, 197 |
| hit rate, mean and worst | 0.538, 0.156 | 0.695, 0.505 | 0.965, 0.965 | 0.720, 0.156 | 0.793, 0.505 | 0.965, 0.965 |
| areas moved | 0 | 97 | 135 | 0 | 40 | 83 |
| pixels, middle and most | 0 | 9, 37 | 27, 101 | 0 | 5, 8 | 9, 28 |
| pairs the other way round | 0 | 20 of 1,161 | 93 | 0 | 0 of 497 | 5 |

### 14.66 A dead person's script goes on, in one place (2026-12-23, `fix57`)

- **What was wrong.** In the source the `GameMode` blocks of a corpse go on:
  `MQ11TeslaGoonScript` moves a variable of `MQ11` on once Autumn and both
  soldiers are dead, whoever dies last. The engine takes the script off a
  critter killed in a fight, so the last one's death was never
  seen; a corpse of a scripted death (section 14.71) keeps its script, and its
  blocks could still make it speak, walk or fight.
- **One place.** The quest dispatcher runs what is left of those blocks
  (`codegen::afterlife`), once a second, for each person whose `_DEAD` flag is
  set, while the player is on a map he is placed on (copies count) and he is
  not disabled. A person who can die by script stops his own program's tick at
  his death.
- **What is left** (`crate::afterlife`, before the quest pass): the block with
  "he is dead" filled in. `GetDead` of himself is 1, `IsInCombat` 0,
  `GetIsReference` and `GetIsID` known. What he would do himself is left out.
  An `if` that asks for anything else of his own goes; when it held a
  `return`, the rest of the block goes too. Diagnostic `AfterDeath`.
- **His variables** become globals, when he is the only one placed with the
  script. Else, and for `ref` variables, a statement with one goes.
- Someone with nothing left that anyone else could notice is not listed.

### 14.69 A scripted patrol goes on over its other maps (2026-12-23, `fix59`, `layer-63`)

- **The fault.** A place holds the points of one map (14.24), so a patrol whose
  chain goes on elsewhere ended with the points of its first map, and the
  scripts of the later ones never ran. In New Vegas, Colonel Moore and
  President Kimball never came to the podium of his speech.
- **The rule** (`patrol_legs`, `RunSlot::legs`). A patrol package's chain that
  crosses maps and has a script or topic at a point is walked leg by leg, for
  an actor that stands on at least two of its maps. A leg is a stretch on one
  storey of one map. `_LEG` says which one the person is on, and the presence
  move `_AT` puts him onto the first point of each leg on another map: he is on
  one map at a time, after a save, a rest and a journey too, and a follower
  goes with him. While he has a leg on a map, that move does not end.
- **Copies** (`layer::PatrolWays`). A named actor with such a package has a
  presence copy on every map its chain goes over.
- **It begins with its first point**, wherever the person is: from another map
  he goes there by the door as any package sends him (spec 7.6), or is there at
  once when the player is not looking. A move a script made before that ends
  then, unless no way leads back. The first leg's time begins when he is out.
- **Why a way out by the door is not enough.** The package names the first
  point only. When a script moves the person onto a later map on his way (the
  trigger at the visitor centre's door takes Moore, Kimball and his guards to
  the podium's foot), the package led him back to the first map; and from that
  map's last point it led him nowhere.
- **With the player on the leg's map** he walks it as 14.24 says. New to it, he
  begins at the point nearest to where he stands: the first one when the
  patrol brought him, perhaps another when a script moved him there; a move
  onto a map with a later leg takes him to that leg. After its last point he is
  gone from the map at that point, not at a door.
- **Without the player** the leg is over once the time of its way is (half a
  second a hex, and the waits), and the scripts of its points run then, once
  each and in order; legs that passed while he was on a third map are counted
  when he enters a map the person has an object on.
- **A leg waits for the player** when one of its scripts does something he
  should see or hear (`Leg::waits`): anything but reads, `Look`, `StopLook`,
  `EvaluatePackage`, `SetStage`, `SetObjectiveCompleted`,
  `SetObjectiveDisplayed` and the setting of variables; a topic counts. On a
  map without a copy such a script does not run.
- **Death** ends the patrol everywhere. Whoever is switched off begins the time
  of his leg anew when he is there again. A script that moves him to a map
  without a leg holds the patrol until that move ends (14.38). Another package
  keeps the leg he was on; a patrol that had ended may begin again after it.
- **Several references of one base**: those who walk the same legs share them
  (`RunSlot::leg_walkers`); one without copies walks the points of his own map.

| Chain | Player on the first map | On a later map | On neither |
|---|---|---|---|
| Moore, `VHDColonelMooreGotoPodiumPackage` (`hoover06`, `vhd`) | she walks to her last point there and is gone | she waits on `vhd`'s roof and walks to its door, where the trigger moves her and Kimball to the podium's foot; she goes on to the podium. When she comes from elsewhere, her first leg passes by the clock before | first leg over by the clock; the one with the speech waits |
| Kimball, `VHDKimballGotoPodiumPackage`, the same chain | as Moore; while she lives he follows her | as Moore | as Moore |
| Neil, `BMNeilHeadToVillagePackage` (`neilssha`, `safehous`, `blackmou`) | he walks each leg on the player's map, the others pass by the clock | the same | all legs pass; he is at the last point at Black Mountain |
| Victor, `VGSVictorCircuitPatrol` (`goodspri`, `goodsp04`, `goodsp05`) | as Neil | the same | all legs pass; `bVictorPatrol` is 0 |

  A centaur (off at first) is linked into Neil's chain and walks it
  under a common patrol package, round after round.
- **The other chains that cross maps** (no script) are as before. The player
  sees the person walk his round over the points on his first map again and
  again, never going to the door and never vanishing; with fewer than two points
  there he stands still at the first.
- **Limits.** A leg nobody watches is reckoned by the straight distance, not by
  the way. A patrol of more than 64 legs is not split.
- Tests: `transpile/tests/presence.rs` (from
  `a_scripted_patrol_goes_on_over_its_other_map` on) and
  `a_scripted_patrol_asks_for_a_copy_on_each_of_its_maps`.

### 14.70 A door keeps its open state (2026-12-23, `fix60`, `layer-66`)

- **The fault.** `GetOpenState` on a door was the engine's `obj_is_open`, which
  asks for the picture's frame. A converted door has one frame, so it always
  read closed, but for the doors 14.47 gives two. On another map it read 0. And
  the engine's use leaves an open door of one frame open: the hand never shut one.
- **The rule** (`actor_state::kept_doors`). The door's program keeps the state
  in a global (`DOOR_AV`, `<door>_OPEN`: 1 open, 3 closed), and `GetOpenState`
  reads that, from any map. The doors: every inner door that a script reads or
  sets (`GetOpenState`, `SetOpenState`; by name, its own, by a linked reference
  or a variable, `crate::ref_flow`) or a condition reads by name, that a script
  or an activation parent activates, or that is kept from the hand (14.39). Not
  a teleport door: a passage. It replaces the local of 14.39.
- **At the start** closed, or open where the source marks the door so (`ONAM`).
- **When it changes.** By hand, or by somebody who walks through: in the door's
  `use_p_proc`, when the default action runs (after the lock, and after an
  `OnActivate` block that calls `Activate`). By an activation, of a script or a
  parent. By `SetOpenState`, which writes the global and moves the door if it is
  on this map.
- **On its map** (`map_enter_p_proc`) the door takes the state of its global,
  whatever set it meanwhile. The engine leaves alone one that stands so already.
- **The hand** shuts an open door, as in the source, and gets nowhere with a
  locked one. **Walkers** open a shut door and leave an open one open; the engine
  shuts no door behind them.
- **`SetOpenState` with 2, 3 and 4.** Fallout 3 passes the states of
  `GetOpenState` in seven places: 2 (opening) opens; 3 (closed) and 4 (closing)
  close. Before, all three opened. Any other value but 0 opens.
- **At once, also in a fight.** A timer waits for the end of the round there
  (the engine adds five seconds a round and then looks at what is due), so an object no
  longer waits for its timer to answer an activation: whoever fills its mailbox
  (`X.Activate`, an activation parent with no delay) also asks for a map update
  (`mod_request_map_update`) when the object is on the map in play, and its
  `map_update_p_proc` reads the mailbox at the start of the next frame. The timer
  stays the second way: for a delay, and for an activation from another map.
  This holds for every object with a mailbox, not only for doors (a switch
  between a script and a door must not wait either). `SetOpenState` acts in the
  calling procedure. A critter still reads its mailbox at its own turn, and an
  open dialogue holds the update back until it closes.
- **Limits.** A script never sees opening (2) or closing (4). With the engine's
  `enhanced` preset the player walks through a shut door without a click only
  when it has no program or he has opened it by hand before: that now holds for
  these doors too.
- Tests: `a_door_keeps_the_open_state_scripts_read`,
  `a_door_a_script_activates_shuts_when_open`,
  `a_door_on_another_map_is_read_and_set_from_here`,
  `doors_of_one_base_each_keep_their_own_state`,
  `a_linked_door_is_read_and_set_through_a_variable`,
  `an_activation_acts_at_the_next_frame_though_time_stands_still`.

### 14.71 A death by script counts like any other (2026-12-23, `fix61`)

- **The fault.** The source's `Kill` became the engine's `kill_critter`, which
  makes a body and asks for no `destroy_p_proc`: the victim's `OnDeath` blocks
  did not run and his `_DEAD` flag stayed 0. And the filter of an `OnHit` or
  `OnDeath` block (`begin OnHit MisterBurkeRef`) was not looked at: the block ran
  on every hit, whoever struck.
- **Who** (`transpile::deaths`). Every person some script can kill, by name,
  through a variable or by his own script (`Kill`, `KillActor`,
  or a loss of Health), has the death procedures in his program: `dk_mark`
  (flag, kill count), `dk_die` (the `OnDeath` blocks), `dk_tick`,
  `timed_event_p_proc`. Whoever a script kills by name has a mailbox global, the pseudo
  actor value `KILLED_AV` (0xF7): the killer's number, `BODY`, `DONE_FREE`.
- **`X.Kill Y`, X on the player's map.** In the killer's program: flag, count and
  mailbox, out of the party, `kill_critter`, and a timer of delay 0 on the
  victim. His program runs `OnDeath` a tick later, after the killer's block. The
  source relies on that order: the trigger that drops the chandelier on Mabel
  Henderson sets its `Step` after the `Kill`, and her `OnDeath` asks for it.
  So does the operation on Caesar, which writes its outcome after the `Kill`.
  The other side: a block that raises a counter to a floor right after its Kills
  (Fallout 3, MQ05 stage 0) would be counted on top of by victims on the player's
  map. Nothing starts that stage: MQ04 200 sets MQ05 10, its log entry's next
  quest only sets MQ05 running, and the player is then in Vault 112, its eight
  victims in the memorial. That the original runs no stage 0 there either is a
  reading of the data, not proved.
- **X on another map, or here only as a hidden copy.** Flag and count at once,
  and at once in the killer's program (`dk_f<n>`) the `OnDeath` blocks that need
  nothing of X's own (`deaths::is_free`), so that no quest waits for the player to
  come by. The other blocks, and the body, where the player next meets him: he
  stands where his day has him and dies at his first tick.
- **Oneself.** The flag is set and the rest of the block runs; the death follows at
  the next tick, or at the end of `damage_p_proc` in a fight, `kill_critter`
  last, since it stops the program. A `MoveTo` in the rest of the block moves him
  before he dies, a `Disable` hides the body, and a line he is told to say is not
  heard.
- **Once.** Bit 1024 of the flags local (`locals::DIED`) guards the blocks in
  `dk_die` and in `destroy_p_proc`; the locals are saved with the map. The timer
  is only the quick way: a body without that bit runs its death at its next turn,
  also after leaving the map or loading a save. One placed dead gets the bit at
  `start` and runs nothing.
- **The killer** a block or `IsKiller` asks for: the one the source names in
  `Kill`, the engine's `source_obj` in a fight, else nobody. A script's kill
  brings the player no experience and no karma but what the blocks give.
- **A loss of Health** by script (14.73; `take_health`) lowers the hit points without a
  hit: no `OnHit` block, no message. Who has none left dies as above; the test is
  `critter_state`, since `get_critter_stat` reads 0 for current hit points.
- **Size.** Fallout 3's largest number of held values stays 130 of 160
  (`pk_tick`); the death procedures hold 9 at most, `damage_p_proc` 15 (13).
- Tests: `presence.rs`, "death by script". Played in Fallout 3 (Megaton, MS11's
  `Kill` of Simms on the player's map): his flag, his `OnDeath` once, and
  Burke's part.

### 14.72 A program many people share fits (2026-12-23, `fix62`)

- **The fault.** A procedure may hold 160 values above its frame
  (`asm::MAX_FRAME_VALUES`). The tick of a package takes a few temporaries for
  each map it has a place on, a trigger block without a filter a few for each
  person it names, and neither gave them back. The number grew with the
  people: one base with 155 raiders, on some 50 maps, came out as an empty
  program, and none of them had a script at all.
- **The rule.** In compact code (what a program that does not fit is generated
  again as) the code for one map, or for one named person, gives back all it
  took when it is complete (`Generator::free_alternative`). A program that
  fits in plain code is not touched. What compact code holds does not grow
  with the people or the maps. Code added inside such a loop needs nothing of
  its own; a new loop over people, maps or places has to do the same.
- **Mailboxes** (`fix62b`). The same holds for the requests to one of many
  people whom scripts name (`pk_bus`), which `fix62` had missed.
- **An empty program is an error.** The sim stage fails and names every one
  with its reason. `empty_programs = true` in `[sim]` turns the errors into
  warnings again. It is for fixtures; no slice file of either game may set it.
- **So is one that is too long** (`fix62b`). The engine ends a program for
  good when one call of a procedure of it takes more than 1,000,000
  instructions (vault-engine, SPEC-024a 5.3 and Decision D-32;
  `codegen::MAX_INSTRUCTIONS`). A program that could is named by the sim stage
  in the same way. The 100,000 of `vault_vm`'s `hard_instruction_limit` are not
  that limit: the engine runs a call in slices of 1,000, and only while a
  program's critical bit is set does a slice go on, up to those 100,000. Every
  program of ours clears the bit in its opening code (`critical_off`), before
  its first procedure, and nothing sets it again; the tests that load programs
  check this for each (`tests/support/critical.rs`). (`fix62` had taken the
  100,000 for the limit.)
- **Nothing is left over.** The longest path measured is 329,209 instructions
  (New Vegas, the quest dispatcher), so a run is never rationed: every stage
  set by the time the dispatcher runs has its scripts run in that run; one that
  a script of that run sets behind the place the run has reached, in the next.
- **The order of stages set in one go** stays the ascending one of spec 6.2;
  the source runs each when it is set. Read for the main quests of both games
  (scripts, results, stage scripts, choices of one conversation): few set a
  lower stage after a higher one, and their two stages change different things.
  Fallout 3: `MQ11LD` 20, 30 or 40, then 2; `CG04` 10, then 8; `CG02` 38, then
  36; `CG03` 40 sets 30, `CG04` 50 sets 38. Possible when two conditions meet:
  `CG03` 100 and 30; New Vegas `VMQ03a` 200 and 110 or 120, `VMQNCRFail` 5 and
  2. The stages 1 to 7 of `MQ01LD`, each of which sets the one below and moves
  the same people, would end elsewhere; nothing in the game sets them. Side
  quests with a lower stage after a higher one in a single script: `MS13`,
  `MS08`, `MS01`, with no difference either. Their conversations were not read.
- **The measure** (`asm::ProgramAsm::longest_run`). The longest path through
  the jumps of a procedure, with the longest path of every procedure it calls,
  over all the procedures the engine may enter. It does not know which
  conditions exclude each other, so it is an upper bound, except that the body
  of a loop counts once: a program with a loop is marked "with a loop", and
  has no proven bound.
- **Headroom.** `sim-report.md` lists the ten programs nearest to each limit:
  values held, values on the stack, variables, size, the longest string, and the
  longest path of one run.
- **Measured.** Values held by the raiders' tick (one Fallout 3 base): 158
  at 55107b9; 209 from db6190a on (`fix49`, one more temporary on each of its
  51 maps); 210 from 7b10d43 on; 10 with the rule. One New Vegas trigger: 15 at 7b10d43, 163 at 27b78bf (the persons a block
  without a filter names, 14.60), 24 with the rule (37 in `spatial_p_proc`).
- **Both games, on fc14cf1** (Fallout 3 on the maps of n41, New Vegas of n42):

| | Fallout 3 | New Vegas |
|---|---|---|
| programs | 3,521 | 4,880 |
| byte-identical | 3,510 | 4,678 |
| changed, compact before and after | 10 | 201 |
| changed, not compact | 0 | 0 |
| empty before, whole now | 1 | 1 |
| most values held by a procedure | 130 | 151 |
| most values held by a `pk_tick` | 130 | 125 |

- **Test.** `presence.rs`, `two_hundred_people_share_one_program`: 200 people
  of one base on 40 maps, with three packages, reactions and a script. Without
  the rule it is empty (165 values).
  `two_hundred_named_people_share_one_program` is the same with each of them
  named by a script. `tests/sim.rs`: an empty program and one of 1,000,001
  instructions fail the stage by name, one of 1,000,000 does not.

### 14.73 Health in the source's scale (2026-12-23, `fix63`)

- **`GetHealthPercentage` is 0 to 1.** The source function gives a fraction and
  its scripts and conditions compare it with fractions. It
  was made 0 to 100, which the VM compares with a float by value, so `< .5`
  never held and `>= .5` always did. It is now a float, current over maximum
  hit points, 0 for the dead and for one with no maximum. In the two games'
  masters and add-ons 75 script lines and 267 conditions use it. Eight
  conditions compare it with a whole percent (one of them on
  `DLC05FollowerRegen`); in the source they are always true.
  A number above 1 beside the function is read as a percent (`/ 100`), so
  these keep their meaning.
- **One read of current hit points.** `get_critter_stat(obj, 35)` is current
  hit points in Fallout 2, but the pinned engine answers 0 for every stat from
  35 on (`stats.rs`, `stat()`). Read at that value, every person was at 0
  percent and every `Health <= 10` held: the opening's low-health warning
  fired at almost full health, and the low-health test of `StockholmScript`
  killed him in every Megaton run. The helper `push_hp_now` gives 0 for the
  dead (`critter_state` bit 1), stat 35 when above 0, and else the maximum
  (stat 7): a living critter is "not known to be hurt". With today's engine a
  hurt person therefore reads whole; the answer becomes exact when the engine
  answers stat 35 (requested), with no change here.
- **In a talk, the player is lightly hurt.** With "unknown means unhurt" no
  doctor would ever offer to heal. So in the condition of a line of a
  conversation, `GetHealthPercentage` of the player that the engine does not
  answer (stat 35 at 0 for a living person) is 0.9: below 1 and below no lower
  step, so the cheapest wound topic is offered and the doctor heals fully. A
  bark (floated hello, idle or combat line) and a script outside a talk keep
  "unhurt"; when the engine answers stat 35 the true value counts. In the two
  games' masters and add-ons 162 conditions of INFO records ask it of the
  player (run on the target), 103 of them in the `DoctorMedical` and
  `DoctorMedicalSpeech` topics. At 0.9 the tests for a light wound hold and those
  for full health or a worse wound do not. A greeting that remarks on a wound
  can now do so to an unhurt player (seen in the data: one
  `DialogueBigtown` greeting); not every line was read.
- **Health by a number, in the source's scale.** The layer's hit points are
  scaled (`hp_scale`, `hp_per_level` of the rebalance table); a script's
  numbers are the source's. `GetActorValue Health` is current over `f`,
  `GetBaseActorValue` and `GetPermanentActorValue` the maximum over `f`;
  `DamageActorValue`, `ModActorValue` and `RestoreActorValue` change by the
  figure times `f` rounded, a loss at least 1 (a figure of 1000 or more is an
  instant kill and stays whole); a gain that scales below 1 is 1 with the
  chance of its fraction (`random(1, 1000) <= fraction * 1000`) and 0
  otherwise, so that regeneration of a little each tick comes to the right
  amount over time; `SetActorValue Health N` first makes a living person whole (`critter_heal` to
  the maximum, which the engine caps), then takes the maximum less `N * f`, at
  least 1 left for an N of 1 or more: a set never kills, and needs no read of
  current hit points. Percentages are not scaled. The dead are not raised.
- **The factor** `f` is our maximum over the source's. A person: the table's
  `hp_scale` (`LowerFacts::health.people`; a per-person figure would need a
  table of the source's maximum per base, not made). The player: his
  maximum (Fallout 2's own rule) over the source's for him, the player
  record's base health plus endurance times
  `fAVDHealthEnduranceMult` plus level times `fAVDHealthLevelMult`, computed at
  run time.
- **Seen.** Stockholm's maximum is small after the rebalance, and his low-health
  test held at once. Read in the source's scale it does not.

### 14.74 A marker past a map's edge is on its own floor (2026-12-23, `fix65`, `layer-65`)

- **What was wrong.** A marker that stands outside every map's window goes to
  the walkable hex nearest it on the closest map. On an exterior of several
  levels it always went to elevation 0, whatever its height: a marker on a
  bridge landed on the ground under it.
- **Rule.** It goes to the elevation whose surface it stands on, by the
  measure that places people (`LevelGeometry`): the surface under it, else the
  nearest within 320 units, and then, for a marker past the map's ground, the
  nearest at any distance, plan and height added
  (`LevelGeometry::elevation_toward`). The hex is sought there as before. The
  same holds for `outside_markers`, the package places of cells no map loads.
- **A floor nobody gets to takes no marker**, as it keeps no person: only the
  entrance's elevation and those a door or a stair leads from count
  (`layer::joined_elevations`).
- Interiors and exteriors of one level are as before.
- **Reach** (planned on the sources of world n41): 34 of Fallout 3's 751 such
  markers change floor, and 13 of New Vegas' 413. Five are on `irradiat`, all
  of the main quest (Liberty Prime's second bus: its attack place and target).

### 14.75 A distance reaches across floors (2026-12-23, `fix66`)

- **What was wrong.** The engine answers 9,999 hexes for two objects on two
  elevations (SPEC-005, `tile_distance_objs`), so `GetDistance` said "far away"
  of someone one floor up. The source measures through the air. Liberty Prime
  took the player on the bridge over him for gone (`MQ11LD.PCisAway`: farther than
  its script allows) and stood still.
- **Rule.** On one map `GetDistance` is the hexes in plan times the map's units
  per hex, and 210 units for each floor between
  (`packages::UNITS_PER_STOREY`: the converter's storey,
  `Projection::storey_units`). It holds between two objects and to a marker.
- **Far away (1,000,000)** stays the answer on another map, and, on another
  floor, for someone hidden or on no hex (carried).
- On one floor nothing changes, but for people with presence copies: 14.174.
  `IsCurrentFurnitureRef`, talks and packages keep their own test of the floor.

### 14.76 A thing set destroyed (2026-12-23, `fix67`)

- **The state.** `X.SetDestroyed n` sets it, `SetDestroyed 0` clears it, and
  `GetDestroyed` is 1 when it is set or the thing's damage has reached its
  last stage (`crate::destruction`). It is in a global of the placed thing or
  person (`actor_state::DESTROYED_AV`); when only the thing's own script
  names it (a plant that is picked: most of the 1,350 things in New Vegas), in
  a local of its instance (`Module::destroyed`). Both are saved and hold when
  the map is left. A person's, a terminal's and a talking thing's state is
  always in a global: their lines run in more than one program.
- **What it does.** The player's use of the thing is refused
  (`use_p_proc`, `script_overrides`), so is a skill used on it, and a talk
  with a person or a talking thing. A script's `Activate` still works, and a
  person who opens a door on his way passes. A thing without a script gets a
  program for this (`numbering::object_key`), attached by the sim stage: no
  map or prototype of the map stage changes.
- **A door to another map** takes the player through by its exit grids, and
  the engine fires a grid whenever the player is moved onto its hex, whatever
  the door does (SPEC-013 3.22). So while the door is destroyed its program
  (`gate_p`, at map entry and once a second) shuts it and moves its grids with
  `move_to` onto one hex of the same elevation, and back when it is whole
  (`crate::gates`, `codegen::gates`).
- **At once.** The script that sets the state moves the grids itself, on the
  door's map (`Gen::gate_at_once`). The door's own look comes by a timer, and
  in a fight that waits for the end of the round: a player could leave by a ladder
  destroyed while he fights. The door's look stays as the second line, for the entry.
- **The hex out of reach** is chosen when the layer is built: the first hex of
  the door's elevation with nothing on it that is not walkable and has no
  walkable neighbour, by the map stage's masks, another one for each door of
  the map. So no arrival, no person and not the player can be on it. A map
  without such a hex, or without a mask, fails the build with the door's and
  the map's name.
- **A script that takes the player through** such a door (`X.Activate
  player`) puts the grids back first; the door's program looks again at the
  next entry.
- **Played** (`thecitad`, the door to `lab`, its state set by the
  replay): the grid's hex does not fire; nor after leaving the map and coming
  back; nor after a save and a load; whole again while the player stands on
  the hex nothing happens until he steps on it anew, then he goes through;
  coming out of the door while it is destroyed he walks away.

### 14.77 A door that is locked, or that only a script opens, holds the player (2026-12-23, `fix68`, `layer-77`)

- **Observed.** A door to another map takes the player through by its exit
  grids, on open ground in front of it: its lock held nobody. 130 such doors
  have a lock (71 in Fallout 3, 59 in New Vegas).
- **One lock for the pair: evidence, not proof** (`transpile::lock_pairs`).
  The data lock one side only, never both, and scripts unlock ten doors that
  have no lock, whose other side is the locked one. In Fallout 3, 29 such locks
  stand on the inner side, 15 of them with a key: eight doors of Megaton have
  the lock and the house's key inside and nothing on the street side, and would
  stand open from the street if a lock counted only where it is written. So the
  lock is taken as the pair's: the other side gets the same level and key.
  Nobody who walks in is shut in by it (read by whole maps, both games): no map
  has locked ways out only and a way in without a lock.
- **Who opens it** from either side, by key, by pick or by a script, opens
  both, whatever map the player is on. The state is one
  global (`lock_state_global` of the side the data lock, 1 at the start); each
  side takes it at the entry to its map. It stays open until a script locks
  it again.
- **The door holds the player** as one set destroyed does (14.76,
  `Gate::by_lock`): its exit grids are away while it is locked and back at
  once when it opens. People go their ways as before.
- **Moved in by a script.** Where a script moves the player to the map of the
  side without a lock and no script unlocks the pair, that side holds nobody
  (`ranger02` in New Vegas: he would be shut in with a lock of 50). Where a
  script does unlock it (`thegrove` in Fallout 3), it holds until then.
- A door with a key only and nobody who opens it stays shut.
- **A door only a script opens** (`gates::never_for_the_player`): its
  `OnActivate` blocks reach no `Activate` on itself when the player is the
  action reference. They ask him something, or tell him the door opens from
  elsewhere, and a script takes him through (`player.MoveTo`) or opens it. Its
  grids led him past all that. What the build cannot know (a quest's stage)
  counts as "may open": such a door is left as it is, and its grids still lead
  past the condition. A teleport door of this kind holds always
  (`Gate::always`; `X.Activate player` takes him through as before).
- **A hatch over a stair** (`layer::hatches`, `map-sim.json` `stair_doors`,
  `SimSlice::door_stairs`): a door of the map that lies flat, less than half
  as high as wide and long, with a grid of a stair at most one hex off its
  shape. Its gate is the grids of both ends of the stair, each on its own
  elevation. It holds by its lock, or, when only scripts open it or the source
  keeps it from the hand (14.39), by the open state its program keeps (14.70,
  `Gate::by_state`), from any map and at once. A hatch the hand opens holds
  nobody. An upright door beside a stair is not judged. A `map-sim.json`
  written before this has no `stair_doors`: then no hatch holds, and all else
  is as here.

### 14.79 Doctors heal (2026-12-23, `fix70`)

- **The source's doctors.** Every doctor of both games works one way: the
  dialogue takes caps (a fee for wounds by how hurt the player is,
  one for addiction, one for radiation) and marks what was bought in a variable or the stage of the shared doctors quest (30
  radiation); the doctor's own GameMode block fades the screen and sets the
  stage. The stage results are `Player.ResetHealth`, the removal of the
  withdrawal effects and of the addiction flag, and the restoring of
  `RadiationRads`. Before this, `ResetHealth` and
  `RemoveSpell` were dropped and radiation and limbs reported dropped: a
  doctor took the caps and healed nothing.
- **`ResetHealth`** heals the critter to its maximum (`critter_heal` with the
  maximum, which the engine caps; the dead are not raised) and makes its limbs
  whole (below).
- **Radiation.** `RestoreActorValue RadiationRads N` of the player is
  `radiation_dec(dude, N * aid.radiation_scale)`, the scale a drug's rads take
  (`rebalance/*.toml`); `ModActorValue RadiationRads` by a constant is
  `radiation_inc` or `radiation_dec`. Anyone but the player is reported
  dropped. The engine clamps at 0, so a figure above what the player carries clears all.
- **Limbs.** The engine has a word for it, `mod_critter_heal_injury(critter,
  mask)` (0x8312, SPEC-024a Revision 12 section 7.3): it clears `mask & 0x7C`
  of a living critter (legs 4 and 8, arms 0x10 and 0x20, blind 0x40) and
  leaves a dead one alone. `ResetHealth` calls it with 0x7C (legs, arms and,
  since 14.171, the eyes) after the heal, and `RestoreActorValue` of a body-part condition calls
  it with that condition's bit; a set or a raise of a condition stays a
  reported fallback. No switch: the word is always written. What the player
  sees: a doctor heals wounds, radiation and crippled limbs. Fallout 2's own
  doctors (`hcdoc`, `vcdrtroy`) cripple instead of heal
  as this engine reads their call; that is requested of the engine,
  the layer does not need it.
- **Addiction** is not cured: the layer knows no script word that removes the
  withdrawal an addicting chem queues, and the layer's chems are outside the
  engine's table of seven addiction variables. By the code the topic does not
  come up (not checked in play):
  its condition is an addiction flag that the source sets only in
  the quest script `GenericScript`, from `HasMagicEffect`,
  which the transpiler does not know and reads as 0; nothing in the layer
  writes it when a chem addicts. So nobody should be asked for the fee. If
  a later change makes the layer answer it, the topic must be hidden by a
  condition while there is no cure.
- **Open.** The first-aid and doctor skills used by the hero on himself, and
  the doctor's GameMode fade, are not yet proved in play.
- **Listed only.** Fallout 3's poison cures (none found in its scripts: its
  poison is a spell on a hit, which the converter does not model), New Vegas's
  `PoisonRemovalEffectScript` and Antivenom (script effects over `RemoveSpell`,
  dropped), and the infirmary (`HD00InfirmaryScript`, whose restoring of health
  now heals to the maximum).

### 14.80 A child with a state of its own appears with its parent (2026-12-23, `fix71`)

- **The fault.** A child of an enable group that some code also switches or
  reads by itself has a state of its own (11.10). It started from the child's
  "initially disabled" flag. In the source that flag says what the parent
  makes of the child at the start: a child of a parent that starts off is
  marked disabled. So its own state was 0 for ever unless a script named it,
  and it stayed hidden when its parent came on. In New Vegas President
  Kimball's vertibird never stood on the dam, and most of the NCR's soldiers
  were missing from the Legion's battle there.
- **The rule** (`build::world`, `groups`). The own state starts at 0 only when
  the child is marked disabled although its parent's rule shows it at the
  start. The rule is that of the whole chain, with the opposite flags
  multiplied (spec 8.1).

| Parent's rule at the start | Child marked disabled | Own state |
|---|---|---|
| shows it | no | 1 |
| shows it | yes | 0 |
| hides it | yes | 1 (the parent explains it) |
| hides it | no | 1 |

- Nothing changes at the start: the child is shown when both say so, and the
  parent hides it as before. `Enable`, `Disable`, `MarkForDelete` and
  `GetDisabled` on the child mean what they did.
- **Reach.** New Vegas (n42): 60 of 120 children with a state of their own
  start at 1 now, one stays at 0 (`L38Securitron01REF`). Fallout 3 (n41): 13
  of 20, among them nine people of the last main quest on `irradiat`.
- Tests: `package_bus.rs`, `a_targeted_child_appears_with_its_parent` and
  `a_childs_own_state_starts_off_only_against_its_parent`.

### 14.81 A script's package is let go when it completes (2026-12-23, `fix72`)

- **The fault.** `AddScriptPackage` puts a package before the actor's own
  list, and it stayed there until a script removed or replaced it. The source
  takes it away when it is done, and the actor goes back to his day. So who
  was sent somewhere by a script stood there for ever: President Kimball never
  went back to his vertibird.
- **The rule** (`codegen::let_go`). A slot some script gives
  (`RunSlot::let_go`), of a kind with an end, is let go when it completes: a
  journey (also use-item-at and find) that arrives, a patrol that ends, a
  force-greet or conversation that is over, a shooter's last burst (the
  completion of `codegen::packages`). The held package is cleared on the bus
  global and in `L_SCRIPTPKG`, *before* the `End` event and the
  `OnPackageDone` blocks, which may give the next one; only while it still
  names the package that ends. The actor then selects anew. Such a slot
  completes without an `End` event too, but only while a script holds it: a
  package of the actor's own list that a script also gives has no other end
  than before.
- **What holds until it is removed or replaced.** Every kind without an end
  (follow, guard, sandbox, wander, eat, sleep, a patrol that goes round), and
  **a journey to where the actor is** (location type 2, "near the current
  location", or "at the package location"). That one is our reading, by the
  type of the location alone: a journey that is over as it begins would have
  no effect, so a script that gives it means "stay". Its `End` event, if it
  has one, runs at once as before.
- **The same package given again and again.** A script that runs all the time
  and does not look would send its actor off and back without end. The same
  package given again within 100 game ticks of its end, with no other in
  between, is held: its events do not run again, each further gift renews the
  time, and 100 ticks after the last one it is let go. Given later, or after
  another package, it is a new one. Two locals of the instance keep this.
- **A journey with a duration** ends so but holds him there for its hours (14.220).
- **While the player is elsewhere** nothing is counted (a patrol over several
  maps is reckoned on, 14.69): the journey ends when he comes back. After five
  seconds or more away the traveller is put at his goal then, by the rule for
  stuck walks, and is let go; what his `End` event does comes that late.
- **Not so.** A slot that is a counted fallback, and
  a journey that ends at the exit of a town-map hub, hold as before.
- Tests: `presence.rs`, `a_journey_a_script_gave_is_let_go_at_its_end`,
  `what_the_end_of_a_package_gives_next_is_kept`,
  `a_journey_to_where_she_is_holds_until_it_is_taken_away`,
  `the_same_package_given_all_the_time_holds_without_end`,
  `a_package_held_again_goes_at_once_when_it_is_taken_away`,
  `a_package_given_again_later_runs_again`,
  `a_package_of_her_own_ends_only_when_a_script_gave_it`,
  `a_package_without_an_end_is_not_let_go`.

### 14.82 Things that close a way (2026-12-23, `fix73`, `layer-74`)

The great door of a vault, a rock fall or a barricade stops whoever walks in
the source, for as long as it stands there. On a map it was one object on one
hex, and people walked past it.

**Which things.** The map stage names the candidates with the triangles of
their placed bodies (`BuildOptions::closers`, `mojave-convert/src/closers.rs`):
a thing with a collision object of a layer that stops a walker, that is no
door, person or item, and that

- a script takes away or puts there: `Enable`, `Disable` or `MarkForDelete` on
  it (by name, on itself, as a linked reference), or an enable group whose
  parent a script switches or names; or
- opens by itself: an activator whose mesh has two animation sequences. The
  extracted data has the number of sequences, not their names; a trap has one,
  a pod with a sitter three. The scripts tell the kinds apart: one that a
  script calls `X.PlayGroup` on by name is a gate moved by that alone
  (`played`; it opens if some script plays it `Forward` or `Open`, else it is
  none), and one whose own script plays its animation (a plant that is picked,
  a lamp, a projector, a force field) is no gate. Another activator with two
  sequences that are not "open" and "close" would be taken for one that opens.

**What closes a way** is found by shape (`map-builder/src/closers.rs`), after
every passage and exit grid is laid. The hexes of a thing are the walked hexes
where its body stands between 40 and 110 units over the floor walked there. It
closes a way when the walked ground within 14 steps falls, without them, into
more parts of six hexes or more than with them; things that stand next to each
other are judged together. A wide thing beside a way closes none.

**On the map** each closed hex gets a blocker of its own (prototype "Closed
way"; a second one where two things close the same hex), written after all
other objects, hidden when the thing is out of the way at the start. The
thing's own object blocks no more. No exit grid, arrival, entrance or door hex
is covered and nobody is placed on one. The plan and its reports take the ways
as open.

**The index** lists a reference's further objects (`parts`): its other pieces
and its closed hexes, each closed hex with the nearest hex outside (`out`), and
says whether it `opens`.

**In the scripts** a group switches every object of a child, not its first
alone (before, 88 things in Fallout 3 and 171 in New Vegas in several pieces
lost one piece only), and a child on each of its maps. A thing that opens
keeps its state in a global like a door (14.70): open, it is off the map with
its closed hexes, whatever its picture did in the source; shut, it is back. It
takes the same activations, `SetOpenState` and `GetOpenState`, and the
player's hand: its prototype can be used also when it has no script (in the
source it is barred from the hand only where it says so, 14.39, "parent
activate only"). Whoever plays
and stands on a hex that closes is put on its `out`.

**A gate a script plays.** The crane at the Citadel's gate and the gate of the
Washington Monument have the animations `Forward` and `Backward`, and nothing
moves them but `PlayGroup` calls on `CitCraneRef` in scripts, a dialogue and a
terminal; the scripts beside the calls keep a variable that says forward is
open. Such a call was dropped as a mere picture. For what is `played` it is
compiled as `SetOpenState` (`Forward` and `Open` 1, `Backward` and `Close` 0,
any other group nothing); an activation and the player's hand do nothing to
it, as in the source. `IsAnimPlaying` stays 0: it opens at once.
Which group opens is a matter of the mesh, and the extracted data keeps no
animation: the converter goes by the word. Checked by hand in the meshes of
both games, for all things of this kind that a script plays by name and that
do not play themselves (eight in Fallout 3, none in New Vegas): the two gates
rest where they stand shut, `Forward` starts there and takes the leaves away
(132 and 473 units), and `Backward` brings them back. The other six are no
gates: panels, a relay, a projector, a press and a mainframe, whose bodies do
not move, that have none, or that are narrower than a leaf; none of them closes
a way on the maps built so far. For a mesh that rests open, or whose `Forward`
shuts, the word would be wrong and nothing here would notice; so
`map-report.md` names every thing taken for such a gate ("a gate only a script
plays"), and a new one's mesh is looked at.

**What closes no way.** What starts off and is not placed, by the state of its
group (a child starts as its parent does); what has no object of its own on
the floor (the force fields have no picture yet: a wall nobody sees is worse
than an open way); and what opens but is narrower than a door leaf (96 units:
a switch on a wall).

**No passage round it.** The builder joins islands of a floor by passages
through what the navmesh leaves out. Such a passage may not join two sides of a
closed way: ground the map's own floors and stairs do join, but only through a
thing that closes a way (`closers::Sides`). It starts on the island's own side
or, where nothing else joins the island, anywhere; what it joins is one side
from then on. Where only a passage round remains, none is dug and the map's
notes say so. Vault 101 had one: 9 hexes on the upper floor, from the entrance
hall to the tunnel, round the great door.

**`X.Activate player` without the flag** does X's default action in the source
and runs none of its `OnActivate` blocks. 11.15 ran them always. The gear
doors show it: their script refuses the player, and the control pods open them
by activating the door for the player, and three loot boxes would call themselves for
ever. For every other actor, and with none named, the blocks run also without
the flag, as in 11.15: scripts count on it. Both halves are read from the
scripts, not seen in the original game. The evidence for the default action:
`GenericControlPodScript`, `MS16Vault101ControlPodScript`,
`VVault11GearDoorControlSCRIPT`, `V03ControlPodScript`, `FFER05LootBoxSCRIPT`,
`FFER15LootBoxSCRIPT`, `FFER73LootBoxSCRIPT`. The evidence for the blocks:
`MS15RotundaFloorActivatorRef`, `MQ11FieldFX04L` and `MQ11FieldFX04R`,
`RRExteriorDoor01REF`, `NtlGuardDepot06Door01REF`, `HVRangerGrenadeTrap1` to
`4`. For what keeps an open state the mailbox now holds
-1 for such a call by the player, and the default action runs alone. Every
other target still follows 11.15.

**Limits.** Other people on a closing hex are not moved. A thing that opens
cannot be shut by hand again, since it is not there. An activator that opens
and stays in the way in the source gives its way free here.

### 14.83 A hidden object is in no trigger (2026-12-23, `fix74`)

- **What was wrong.** A map keeps a hidden copy of a person who may come to it
  (presence copies). A trigger box looked at the person's enable group only,
  so once the group was on, the copy counted as the person: Liberty Prime's
  copy on `irradiat` drove past his third bus in the moment his group went on.
- **Rule.** Who is hidden, by his group or as an object, neither enters a
  trigger nor stays in it. Hidden while inside he has left: his `OnTriggerLeave`
  blocks run once. Shown while inside he enters, once. The player is never
  asked. It holds for blocks with a filter and without, for steps
  (`spatial_p_proc`) and for the looks at a map's entry and update.
- **A companion** (somebody with copies and a package that follows the player)
  has an object of his own beside the hidden copy of the map he comes to. The
  look takes the first of his objects that is shown: on his placed hexes, in
  the party (`party_member_obj`), in his slot. A step of his hidden copy is no
  step of his. For a block without a filter only the look does this.
- **"Hidden inside is left" is a reading,** not proved. The leave blocks of
  both games that name a person take back a mark "he is in here" or let
  something waiting go on; none does harm when he goes by being switched off.
- **Reach** (world n43; by distance, an upper bound: the boxes were not
  tested): 7 hidden copies in Fallout 3 and 37 in New Vegas stand near a
  trigger that names them.
- **Played** (a scene; stages 1, 10 and 20 of the march set by hand): the
  second bus takes damage twice in two seconds, from two of Prime's
  shots; stage 22 follows and the third bus is whole. Without the rule the
  third is already damaged at the arrival and the quest goes from 21 to 23.
- **If the player leaves `pentagon` early** (played as scene tests on the
  maps of `fix87`): before or between Prime's two shots at the first bus the
  march stands still, and goes on to stage 21 when he comes back; just after
  the second shot stage 21 is set. While the player is farther away than the
  march's script allows, Prime waits for him, as in the source (`MQ11LD.PCisAway`).

### 14.84 Who guards himself stays, also on the first tick (2026-12-23, `fix75`)

- **Guarding oneself.** A guard package (type 14) that names no location, and
  whose target is the very reference that runs it, means "guard where you
  are". It had no place at all, so its person counted as at home. Its place is
  now the current one (`packages::slot`), as for a package "near the current
  location" (14.25): he stays on the map and the hex he is on when the
  package begins. By data two packages do this: `VHDOliverStayAwayFromPlayerPackage`
  in New Vegas and `MQ11PrimeGuardSelfWhenPCisAway` in Fallout 3. Of several
  people of one base only the named one guards himself; for the others the
  package means another person, and nothing changes. A guard package with a
  location goes to that location, as before.
- **The first tick after an entry.** The entry of a map judges presence by a
  fresh selection; the first tick after it judged again by the slot kept from
  the actor's *last visit*. For someone who stays where he was last seen that
  slot could show him at home, and the home map was then noted as the place he
  was last seen (`_SEEN`): he had left the other map for good. For an actor
  with such a slot (`SlotPresence::stays`) the second judgement, and that of a
  scheduled map update, now selects afresh too (`Gen::judged_slot`,
  `Judged::Again`). Everybody else is judged as before.
- **Reach.** 137 people in New Vegas and 105 in Fallout 3 have a `_SEEN`
  global. How often the fault happened in play is not known.
- **Limit.** Someone the player has never seen on the other map is still at
  home (14.25), unless a script's `MoveTo` put him there.
- Tests: `presence.rs`, `who_guards_himself_stays_where_he_is`,
  `who_guards_himself_at_a_place_goes_there`, `a_namesake_does_not_guard_himself`
  and `a_package_with_no_place_of_its_own_leaves_her_where_she_was_last_seen`.

### 14.85 What the records answer (2026-12-23, `fix76`)

Four reads that gave 0 with a report now answer from the records.

| Read | Answer |
|---|---|
| `GetPCIsRace`, `GetIsRace` of the player | whether the race is that of the player's own base record (`Player`, local id `0x07` of the first plugin). Fallout 2 keeps no race, so it cannot change |
| `GetActorValue` and its variants of Aggression, Confidence, Energy, Responsibility, Mood, Assistance, SpeedMult, Fatigue, for a person known when the layer is built | the figure of his record: the AI data after its template, speed and fatigue of `ACBS` after the stats template. An aggression a script sets still reads its global. `GetActorValue Fatigue` of someone on the map who is knocked out or dead is 0 (`critter_state` bit 1). The player, a reference held in a variable and Health are as before. Setting these values is still dropped |
| `IsPlayerInRegion` (condition 612 too) | 1 where the centre of the player's exterior cell lies in one of the region's areas (`REGN` `RPLD`, in the region's worldspace `WNAM`), on a map of several cells by the player's hex; 0 in an interior. The centre of the cell stands for the cell |
| `IsPlayerMovingIntoNewSpace` | 0: nothing runs while a map changes |

### 14.90 A weapon carries the damage of its explosion (fix81, layer-69)

- **The link.** A weapon's `DNAM` names its projectile (offset 36). The `DAT2`
  of the ammunition the weapon is built with (the first of its list) may name
  another one, which then counts. The projectile's `DATA` names an explosion
  (offset 36) that counts only when the projectile's flags (offset 0) have
  0x0002: throwing hatchets, spears, spit and others name one without it. The
  explosion's `DATA` gives damage (offset 4) and radius (offset 8).
- **Damage.** The weapon record's own damage plus the explosion's, once per
  attack (whatever the number of projectiles), through `[damage]` scale and
  spread like any weapon's. Where the explosion's damage is larger than the
  weapon's own and the weapon's kind of damage is plain, the type is
  explosion; plasma, pulse, fire, electric and laser weapons keep theirs.
- **No condition.** A weapon whose record has no health (a broken one) takes
  no explosion.
- **Not made.** The radius, the explosion's object effect, the projectiles of
  further ammunition kinds, a projectile or explosion picture.

### 14.96 People just beyond a map's edge (2026-12-23, `fix87`)

- **What was wrong.** An exterior is cut into square windows, and whoever
  stands in none of them was on no map. Among them were most of the soldiers
  of the last march (MQ11), a few steps outside `irradiat` and `ppmapmar`.
- **Two windows moved,** as data in `slices/world/fo3.toml` (`hold`, 14.46):
  the Irradiated Metro 3,294 units west, up to the Citadel's window, and the
  Jefferson Memorial 280 north (4 rows of hexes). The plan has the same maps
  and areas as before. Of the two map markers without a window of their own,
  DC10a still leads to `irradiat` and DC10b, now nearer to another map, to
  `anacosti`.
- **Corrected by `fix87b`.** The memorial had moved 1,394 units (20 rows). The
  ground east of the basin hangs on the rest only by a strip along the south
  edge; with 7 rows less it is still one ground, with 8 it is two. So 2,257
  hexes were cut off, with two super mutants, the landing place of MQ05 and the
  Enclave's people of MQ05 and MQ11, and the door of the sewer pipe. With 4 rows
  the map has one ground of 28,608 hexes, and everything reached before the
  move is reached.
- **A moved window is checked for its ground,** not only for what stands in the
  strip it loses: pieces before and after, and what was reached before and is
  not now. The map stage names every piece of 500 hexes or more with somebody
  on it, hidden or not, to which neither its floor's main ground nor a link
  leads (`layer_pieces`, `LARGE_PIECE`), at the head of `map-report.md` ("Ground in more than one piece") and with a warning
  on the console. It does not know the build before: that comparison is made
  by a local tool.
- **The Fort was cut the same way** by the move of 14.57: 750 units east, the
  window lost the gate of the slave pen and the way to it, so 600
  hexes with Melody (`VFreeformTheFort`) could not be reached. It now
  moves 210 east, as far south as before. The landing is 45 columns from the
  edge, the first the view can go to, still in the trigger that takes the
  weapons. The windows next to it, `thefor02` and `hoover04`, move
  with it by the same 540 units. (`fix87b` moved it 280 east: one column too
  far, the pen hung on by the map's outermost hexes only, which nobody walks
  along.)
  Since `n45` it is 560 units, eight whole columns: 540 are 7.71, the ground
  was looked at between the old points, and the ramp up to the camp, whose
  slope lies at the limit (0.65 to 0.72, `slope_limit` 0.70), closed: 200
  steps round instead of 5.
- **A window moves by an even number of whole columns and whole rows** (70
  units each in a window of 14000, 45 in one of 9000), wherever the reason for
  the move allows it: even columns stand half a row lower, so only then every
  hex looks at the same point of the ground as before.
  A local tool lists the ways that became much longer.
- **Boats And Bait** has its door just north of the memorial's window
  and is entered from the town map of the Irradiated Metro, as before `fix87`.
- **What the player still misses:** the trigger `MQ11PostGate03TRIGb` lies in
  the gap that is left between the two maps, so the four Enclave soldiers it
  calls (BasinSpawn02a to d) never appear. One window cannot hold both it and
  the memorial's south edge (`MQ11SarahFollowTriggerRef`, by which Lyons
  follows the player in, and `MQ11PrimeVertibirdTargetFinal02REF`, the
  vertibird Prime's last throw is for), and no exit leads from the one map to the other
  on which it could be crossed.
- **Rule for the others.** A person or creature of an exterior who stands in
  no window, at most 20 hexes outside the nearest, stands at that window's
  edge: on the free hex nearest the point of the edge that is nearest to him,
  at most 6 steps from it, on ground the player reaches from where he comes
  in, 3 steps or more from every exit grid, and not within 20 steps of a
  place the player arrives at unless the source has him as near to it. At most
  6 to a map: those a script names first, then the nearest. They are placed
  after everybody else, so nobody moves for them. Whether he starts switched
  on, his packages, side and kit are the reference's own, as for anybody.
- **The dead** (14.88) count for no limit and may lie near an exit or an arrival.
- **Who never appears gets no place:** he starts switched off, has no enable
  parent, and no script, stage, package or link names him. The report says
  "never switched on in the source". So it is with 26 of New Vegas' 212 and
  none of Fallout 3's 246. The ten legionaries south of `hooverda` are never switched on by anything in the source either.
- A map takes people from outside only as the first district of a split
  exterior or the lowest level of a hub.
- Constants: `layer::edge::FURTHEST`; `map_builder::edge` `REACH`,
  `EXIT_GAP`, `LANDING`, `LIMIT`.
- Tests: `layer.rs`, `people_beyond_every_window_go_to_the_nearest_ones_edge`;
  `edge.rs`, `the_living_keep_off_exits_and_landings_and_the_dead_do_not`;
  `layer.rs`, `only_large_pieces_of_cut_off_ground_with_people_are_named`.

### 14.97 People whose hit points the source works out (2026-12-23, `fix88`, `layer-72`)

- **The fault.** An NPC with the auto-calculate flag (`ACBS` 0x10) stores a
  base health only. The source adds to it for endurance and level. We took the
  stored figure as the whole, so most people had far too few hit points: a
  level 1 raider had a small part of what the data says for him.
- **The rule** (`catalogue::Source::worked_health`). With the flag:
  base health + endurance × `fAVDNPCHealthEnduranceMult` + level ×
  `fAVDNPCHealthLevelMult`, the two settings read from the game's own records
  (the same in both games). Flag, base, endurance and level are those of the
  record that supplies the statistics at the level the map draws the person
  at (templates and leveled lists). The level is that record's, or the lowest
  level of a person whose level follows the player's: the one the fighter is
  already made with. Without the flag, or in data without the settings, the
  stored figure. Creatures' health is stored; it is not changed.
- Our scale then applies as to everybody (`hp_scale`, `hp_per_level`).
- **Where.** The catalogue's fighter; and `critters/index.json`, which keeps
  `health` as stored and says `worked_health` beside it, which a map takes
  for a bare critter's hit points.
- **Who is dead** is said by the stored figure alone (14.88), whatever would
  be worked out from it: most people of stored health 0 with the flag are
  placed with a ragdoll pose (`XRGD`), so are corpses. McMurphy in Goodsprings
  (no stored health, the flag, no pose, outdoors) is placed alive, with the worked
  figure.
- **A reading, not proved:** that the level enters as `level`, not
  `level - 1`, and the rounding (settings and endurance are whole numbers in
  both games, so rounding does not arise). The level
  reading makes a difference of 5 points of source health at most, 2 to 3 of
  ours.
- **Not widened.** Under the same flag, SPECIAL and skills are read as stored
  (`DATA`, `DNAM`), as before.
- The health factor of contracts 14.73 is one factor for everybody and holds
  no figure of a single person; it is unchanged.
- Test: `catalogue.rs`, `worked_out_health_adds_endurance_and_level_by_the_settings`.

### 14.98 Nothing that walks or is walked to is on a map's rim (2026-12-23, `fix89`)

- **What was wrong.** The engine lets a critter step onto a hex of rows and
  columns 0 and 199, but takes no step off it. A place outside a map's window
  goes to the nearest walkable hex, and that is often on the rim: whoever
  walked there, was moved there or was placed there stood still for good.
  Liberty Prime stood so on `irradiat`, hex 1399, before his third bus.
- **Rule.** Nobody and no marker is put on the rim: a creature or person (a
  presence copy as well) and a marker (a patrol point, the place of a package
  or of a `MoveTo`, in the window or outside it) go to the nearest walkable
  hex further in, on the same elevation. A sandbox chooses no place there.
  Where an elevation has no walkable hex but the rim, a marker stays and a
  person is left out as one with no free hex is.
- **What stays.** Exit grids, doors, objects and triggers keep their hexes.
  No package, link or `MoveTo` of either game names an object on the rim.
  The walkable masks are written as before.
- **Reach** (world n43): of 765 markers on the rim in Fallout 3, 753 have
  ground within 5 hexes, 6 within 20 and 6 further off; in New Vegas, of 425,
  422 within 5, 2 within 20 and one further off. 17 and 27 creatures move.
- **Which ground** (`fix87`, `layer-70`). A marker from outside the window
  goes to the part of the ground the player is on who comes in at the
  entrance (on another elevation: at a stair or a door; the largest such
  part), not to an island that is merely nearer. A marker of the map's own
  stays on the part it stands on, an island too: that is its place in the
  source. On n43, 57 markers in Fallout 3 and 60 in New Vegas would otherwise
  have gone to a part less than half as large as the largest.
- Tests: `critters.rs`, `nobody_is_placed_on_the_rim_of_the_map`;
  `placements.rs`, `a_marker_on_the_rim_moves_in_and_no_other_does`;
  `packages.rs`, `the_rim_is_the_first_and_last_row_and_column`.

### 14.99 Thrown weapons are used up; launchers show their shot (fix90)

- In the engine, a thrown weapon without a valid projectile is never taken from the thrower (SPEC-007 §3.9): every converted grenade,
  mine and knife could be thrown for ever. A weapon's prototype now names a miscellaneous prototype of the player's own Fallout 2
  files as its projectile, and takes a weapon sound letter.
- The rows are `[projectiles.<class>.<damage type>]` (`misc`, `sound`) in the rebalance table: grenade (explosion, plasma, EMP,
  normal), thrown, spear, launcher (explosion, electrical), rifle and minigun (explosion), flamer (fire). A class and type without a
  row shows nothing. A fired weapon of explosion damage takes its row only when the source projectile explodes; a thrown one always.
- A weapon of the grenade class whose source projectile does not explode (a ball) is normal damage: it lands and can be picked up.
- `[damage] blast_scale` scales the explosion's part of the damage (14.90); the weapon's own damage takes `scale`. The values
  are the owner's (2026-12-25): own damage 0.6 in both games (creatures' own attacks too), explosions 0.3 in Fallout 3 and 0.25
  in New Vegas.
- Layer version: unchanged from 14.90 (the two go in together).

### 14.100 A fight is won when its target is dead (2026-12-23, `fix91`)

The engine's replay ends a `fight` as `won` when nobody hostile to the player
is left. A creature that fights others is no foe of his, so a fight could read
`won` with the one it was for alive: played in Fallout 3, the Behemoth killed
four people of the Brotherhood and lived, and the row said `won`.

- `attack` always, and `fight` with a `target`, asks for the target's death.
  Alive, the row reads `ended, target alive (REF)` and fails.
- `target_may_live` true: the row says the same and is judged as before. In a
  repeated fight only the last one asks.
- Dead means: in the `killed` list of this fight or of an earlier one of the
  run, whoever struck. **Limit:** a death between two fights is in no list and
  reads as alive; assert the quest's stage there and set `target_may_live`.
- `expect` `died`, `timeout` and `no_combat` do not ask for it.
- A `fight` without a target is judged as before; its row now reads
  `won (no foe of the player left; no target named)`.

Played on n43: the two named attacks of `fo3_act2_rivet_to_purity_1_mq03` pass
as before (0 of 50 failed), and a scene test with a target nobody attacks fails
where it must. The case of the Behemoth itself, `won` with the target alive, is
only judged on made rows.

### 14.101 What is taken is given back (2026-12-23, `fix92`)

The source's `RemoveAll*Items` pairs take the player's things at a gate and
give them back at the way out. Three things went wrong: the form without a
type was dropped, the fifth argument (the list of items to spare) was not
read, and a container on another map read as 0, which the typed mover read as
"destroy".

Rules:

- **Only a call without a target destroys.** A target that is not found
  leaves the things where they are.
- `RemoveAllTypedItems` without a type moves everything
  (`move_obj_inven_to_obj`; the engine takes off what the player wears).
- The fifth argument's form list is flattened at build and its items are not
  moved. A list that cannot be named drops the whole call.
- A typed move goes stack by stack. Armour the player wears is taken off
  (`rm_obj_from_inven`) before it moves.
- A **store** is a reference that is not a person, that some
  `RemoveAll*Items` gives to and some takes from. Its inventory is a hidden
  object in the party (`party_add`, SPEC-019 section 3.14: the car's trunk),
  made at first use with a scenery PID of its own (`0x02000001` and up), so it
  is there on every map and in the save. `AddItem`, `RemoveItem`,
  `GetItemCount` and the `RemoveAll` calls on the reference use it; what lies
  in the container itself joins it whenever the container is at hand. The
  player who opens the container by hand does not see what the store keeps.
- A read or a taking from a store makes no hidden object; only a giving does.
- A container that is only filled (a **parcel**) stays a real container, which
  the player empties by hand. Sent to it from another map, the things wait in
  a hidden object in the party, and the script of the container's map puts them
  in when the player arrives.
- Retain ownership is not kept.

Room in a frame (160 values): in compact code a trigger volume's search and hidden tests free their temporaries, and a program
whose plain code holds more than 140 values is generated as compact code too.

### 14.102 Skill books are read (2026-12-23, `fix93`)

- **Books.** A `BOOK` whose `DATA` names one of the fourteen skills (second
  byte, from Barter) is a misc item with the use action. Its use
  (`HOOK_USEOBJ`, the item watcher `mxitems`) raises the layer's skills of
  that source skill (the rebalance table's `[skills]`; Guns and Medicine are
  two each) and destroys the book; the message window says which.
- **How much.** `fBookPerkBonus` of the source (New Vegas). Fallout 3's
  data has no such setting: 1 is the game's own default, which no record
  states (its Comprehension perk only says that it adds one). No skill goes
  above 100.
- **Perks.** A `PERK` whose entry adds a value to the book's points (entry
  point 11; Comprehension in both games) is read, and the book gives that
  much more to a player who has it (the perk's global). The layer's level-ups
  offer Fallout 2's perks, so only a script gives a source perk.
- **Survival** (actor value 44) is Outdoorsman, in reads, checks and books.
- **Points, not steps.** `critter_mod_skill` invests points and a tagged
  skill gains two for one, so points are invested one at a time and the gain
  is read back. What a tagged skill overshoots by is kept in a global per
  skill and taken from the next book, so that two books give what the source
  gives. A script's `ModActorValue` or `SetActorValue` of a skill
  (bobbleheads) invests the same way, without the carry.
- **Not done.** New Vegas' skill magazines raise a skill for a time. No
  program word lowers a skill again, so they stay items that do nothing
  (engine wish).
- **Talk conditions.** What a script is told of the player, a condition of a
  talk asks too: radiation (54, the player's only) and Survival were answered
  to scripts and folded to 0 in conditions, so no doctor offered to purge the
  rads. One list, `ActorValue::is_read`, says which values are read.
- **Engine needed for the purge.** A script reads radiation as statistic 37
  (`get_critter_stat`). Engine `0e86c7dc` answers 0 to it, so on that engine
  the doctor still does not offer the purge; `f468af9` reads it (SPEC-005,
  statistics 35 to 37). No workaround in the scripts.

### 14.106 A load door that refuses the player lets a script send him through (2026-12-23, `fix97`)

In the source `X.Activate player` without the flag does X's default action and
runs none of its `OnActivate` blocks (14.82: read from the scripts, not seen in
the original game). 14.82 did so for things that keep their open state. A load
door (one with exit grids) still ran its blocks. The two gear doors of New
Vegas's Vault 3 refuse the player there, saying they are opened
from elsewhere, and the control pod that opens them calls just that: whoever used
the pod was told the door is opened elsewhere.

- **The rule** (`codegen::activation::defaults_alone`). For the player and
  without the flag, a load door takes its default action alone, through it,
  when its blocks let the player through on no path: a branch taken only by
  somebody else does not count, a condition on anything else counts as one that
  can hold. Any other actor, or none, runs the blocks as before.
- **A door only a variable names.** The pods keep their linked reference
  in a variable and activate that for the player, and no script names the two doors. They
  have their mailbox and exits from 14.124, as every load door with a script.
- **Without an actor it is the door itself** (`Module::asked_by_nobody`, the
  mailbox value `BY_ITSELF`). The four inner doors of the Ultra-Luxe
  put the player off to
  `VGenericTimer`, which activates the door a moment later with no actor, and their
  script expects the door itself as the action reference then. A mailbox took a call without an
  actor for the player's: the blocks started the timer again each time, and he
  never left the casino. So the blocks of a load door run for the door itself
  then, and their `Activate` takes the player through. This is the only such
  call that reaches a load door with a script in New Vegas; Fallout 3 has none.
  Everything else activated without an actor is as before.
- **Who stores itself in a quest's variable is stored as the thing it is**
  (`Gen::store_as_placed`). A `ref` variable keeps a number: a slot, or -2 for
  "the running object". The door, storing itself in a variable of `VGenericTimer`, kept -2,
  and the quest's program, which has no object, read nobody there: the call
  above never reached the door. Now a quest's variable gets the slot of the
  placed reference that runs: of a person its own (a presence copy has its
  reference's), of an object by where it stands. The same goes for a copy out
  of a variable of its own (`set quest.var to rSelf`). What the quest reads is
  then what a reference by name reads: `==` with a name, a copy or `GetSelf`,
  every call on it, its linked reference. Off its map it reads as nobody, as a
  reference by name does. The value is a campaign global, so it lasts over maps
  and saves. Two on one spot keep -2 as before; so does a trigger volume,
  which has no slot (Fallout 3: the 11 radroach spawners of CG04; New Vegas:
  the dam's 25 transition volumes and 24 of the 25 squad boxes). It is a reason
  among the others of its section in the report, which lists the 12 commonest. A
  variable of its own keeps -2 too, which only its own program reads.
  Many can be stored in one variable (a battle's soldiers): in compact code the
  alternatives of a call on it share their temporaries, since one of them runs.
- **A departure on purpose.** A load door whose blocks do let the player
  through keeps running them, though by the reading of the source it should
  not. The door the Tops throws the player out by shows why. Its
  blocks give him his weapons back, clear `VDialogueTops.PlayerFrisked` and move
  `VMQTops` on, and the line that throws him out calls `X.Activate player`.
  With the default action alone he would stand in the street unarmed, with the
  greeter believing he is still searched. Do not "repair" this.
- The Silver Rush's front door is of the same kind and comes out
  alike either way: its caller, the frisking trigger, runs only when Simon has
  searched the player and has set `SimonSearched` to 1, and with that the
  blocks go straight through. Only when the bomb of `VMS29a` has gone off do
  they do more, the scene inside, which so is not lost.
- Fallout 3 calls no such load door. Talking activators follow the same rule:
  14.121.

Tests: `a_door_that_refuses_the_player_takes_him_through_for_a_script` and
`a_door_only_a_variable_names_takes_the_player_through` and
`a_door_activated_for_nobody_is_activated_for_itself` and
`what_stored_itself_in_a_quests_variable_is_found_from_there` (`vm_doors.rs`); the gate beside it, whose blocks let him through, keeps
running them.

### 14.107 A map marker the player never sees gives no area (2026-12-23, `fix98`)

- **Observed.** The world map of Fallout 3 showed 42 places called "DC17a",
  "DC10b" and the like. Their markers are the source's own working marks:
  they start switched off and nothing ever switches them on.
- **Rule.** A marker is *never shown* when it starts disabled, has no enable
  parent, and no script (stage, line and terminal scripts too) and no
  objective names it (`MarkerRow::never_shown`). Such a marker gives no area
  and no window. An override that names it makes it as good as shown.
- **Exception:** a stretch with a door that no other window holds. There it
  keeps its window, as the way in to what is behind the door, and the area is
  called after the first interior (by form) behind a door in the window.
- These markers are placed after all shown ones, so none takes ground from a
  shown marker or gives its name to an area of one.
- An interior whose nearest marker is never shown is anchored to the nearest
  shown one of the worldspace, so none loses its way in.
- A radio station's sender (a talking activator with the record flag
  0x20000) is no quest anchor (14.2): nobody goes to it, so it asks for no
  window of its own. Two of Galaxy News' would else have made a map of the
  empty ground of "DC09a".
- The plan's notes say how many there are and name them. New Vegas has none.
- Tests: `world.rs`,
  `a_marker_the_player_never_sees_gives_no_area_but_at_a_door_of_its_own`;
  `facts.rs`,
  `an_interior_is_not_anchored_to_a_marker_the_player_never_sees`.

### 14.108 A trigger box that reaches into a map counts there (2026-12-23, `fix99`)

- **Observed.** A trigger volume was on a map only when its centre was. Of
  the boxes with a script whose centre lies in no window, 51 in Fallout 3
  (46 of them random encounters, `FFETriggerScript`) and 16 in New Vegas
  reach into a map all the same, and nobody could set them off there.
- **Rule** (world layers, exteriors). A box whose centre no window of its
  worldspace holds counts on the map it covers the most hexes of, and only
  there, so that it cannot go off twice. The index has it with the covered
  hex in the middle of its part on the map, the radius from there that holds
  that part, and its own sides (14.54); the script is the same as anywhere.
- Not so a sphere (it has no sides to cut it by) and a box that covers no hex
  of any map: those stay off. A map takes boxes from outside as it takes
  people (14.96): the first district, the lowest level of a hub.
- Code: `layer::boxes::reaching`, `placements::reaching_box`; `layer-82`.
- Test: `layer.rs`, `a_box_that_reaches_into_a_window_counts_there`.

### 14.109 Triggers the player passes on his way in (2026-12-23, `fix100`)

- **Observed.** Arrivals of links are moved into the engine's view border, up
  to 64 hexes. In the source the player sets off what lies at the door on his
  way in; here he never came through it: 45 volumes in New Vegas, 18 in
  Fallout 3.
- **Which volumes** (`layer::arrivals::passed`, index field `passed`: the
  arrival hexes). The arrival stands more than 3 hexes from the source's, the
  volume does not cover it, and either
  - it holds the source's arrival point at the player's height (64 units of
    play, a step), or
  - the walkable way from there to our arrival leads through it: there is no
    way round, or one half as long again; the height may differ by half the
    way between more. No ground, no way: no.
- **Never** a volume whose trigger blocks move, hurt or kill the player or
  whoever comes in (`moves_or_hurts_the_player`: the nets under a scaffold).
- **What happens** (`codegen::programs`, `Late`). The engine loads a map with
  the player on its entrance, runs `map_enter_p_proc` and
  `map_update_p_proc`, and only then moves him to where he arrives (SPEC-013
  section 3.22). So such a volume asks for a map update at the entry
  (`mod_request_map_update`) and looks for the player in that one. When he
  stands on one of its arrival hexes he counts as inside for that pass:
  `OnTriggerEnter` and `OnTrigger` run once under the conditions of any entry
  (enabled, the filter his), and the next pass has him leave. Who comes in by
  another link sets nothing off.
- A game saved on the very arrival hex and loaded there counts as an arrival
  again, if the engine runs the entry then. Not looked at.
- `layer-83`. Tests: `triggers.rs`,
  `an_arrival_counts_where_the_player_comes_to_stand`; `layer.rs`,
  `an_arrival_passes_what_the_source_leads_it_through`.

### 14.111 Recordings run their script however the player gains them; a carried note opens (2026-12-23, `fix102`)

- **The gap.** The source runs the result script of a voice note's line when the player has played it, from his Pip-Boy. Here only the
  reader of a note lying in the world ran it (11.16, "Holotapes run their INFO's result scripts"), and a player's click never opens
  that one: a click on an item, or Use in its menu, picks it up (`pickup_p_proc`; seen with a real click in the engine). The Pip-Boy
  page of a holodisk is text and runs nothing, and the engine runs no `use_p_proc` for a carried item (13.7). Fallout 3's main quest
  stood still at such a recording when it was picked up first.
- **Which recordings** (`transpile::recordings`). A voice note whose topic is its own and has a line with a begin or end result script.
  A topic the engine speaks by itself (the greeting, the bark topics) is nobody's own: its lines are everybody's, so its scripts run
  from no note. From the data; no list of forms.
- **It opens once by itself.** The item watcher (`mxitems`) opens the reader when the player has the recording: its holodisk global is
  set (picked up, given by a script or in a talk), or he carries the item (from a container or a body; it then enters the Pip-Boy, with
  the usual line). Not in a fight (`combat_is_initialized`); a global script of kind 0 does not run in a talk, and the world
  stands still behind an open window. What cannot open is asked again on the next run.
- **The script** runs when that reader closes, wherever the player stopped reading, since a recording nobody has an item of cannot be
  read again. The reader of one in the world, or of a used one, still has to be read to its last page.
- **Once.** `MF_ITEM_<note>_PLAYED` is 0, 1 (it opened by itself) or 2 (its script ran). Every way of reading goes by it: the script never
  runs twice, and a recording read where it lies does not open again when he takes it. It is a campaign global, so a save keeps it.
- **A carried note is used** from the inventory or the hand: `item_used` on `HOOK_USEOBJ` (14.23) keeps the item and stores its PID in
  `MF_ITEM_NOTE_USED`, because a hook may not wait for a reader; the watcher opens the reader on its next run on the map. Seen in
  the engine: it opens over the inventory, which stands there again when the reader is closed. Every note with an item, not only
  recordings.
- **Loading.** The lines of these topics are loaded though a voice nobody placed has says them, and a recording that only a placed container
  or person carries is built.
- **Against the source.** Only the moment differs: there the player chooses when to listen, here the recording opens when he gains it.
  A signal from the engine that a holodisk was read would replace this (asked for in the engine requests).
- **Limits.** Reading the Pip-Boy page runs nothing. A plain note taken from a container still is no note of the Pip-Boy, and
  `GetHasNote` of it is 0. The text of a note on a topic the engine speaks is not changed.

### 14.113 A program the engine refuses is a build error (2026-12-23, `fix104`)

Since 14.85 a script can ask whether the player stands in a region. The answer
listed the hex ranges of each source cell, row by row, for every whole-world
map; one quest that asks six times came to over a million instructions, and the
engine's load check, whose step budget is one million for a whole program,
refused the program of all quests. No quest script ran, and no stage said so.

- A source cell is a span of columns (`hex % 200`) and of half rows
  (`2 * (hex / 200) - column % 2`; every other column stands half a hex
  higher, so an edge between two cells is straight in half rows and a zigzag
  in rows). Its test is now one of each, two locals per question. The hexes
  that hold are the same; the shorter of the two forms is written.
  `GetInCell` on a map of several cells gains by it too.
- The simulation stage runs the pinned engine's own load check
  (`vault_vm::stack_check`, its step budget included) over every program it
  writes, with and without the sfall words. A program that would be refused is
  a build error that names it, as an empty one is (14.72).

### 14.117 A tick asked for again after a screen (2026-12-23, `fix108`)

An object or terminal program runs its `GameMode` blocks on its own timer: each tick asks for the next. A script that opens a screen or starts a talk waits there, and the engine drops a timed event that falls due while its program waits (the queue entry is gone and the request to a waiting program is skipped). Nothing asked again, so the block never ran again on that map. Seen with Mr. House's control terminal: closing its screen on the tick's own beat, the delayed kill never fired; three ticks later it did.

- **The rule** (`transpile::codegen::generator::Gen::arm_tick`), for every program with such a tick: after each word that can wait (`mod_reader_open`, `end_dialogue`, `mod_character_editor`), at map entry, at a map update and at the end of each tick, the program asks for its next tick in 10 ticks.
- **Never two in one beat.** Each request carries a new number, held in an instance local of the program (fixed parameter `0x200000` plus the number, below the death timers of section 14.61); only the tick with the number now due runs. An older request still queued does nothing and asks for nothing. The queue is not searched or cleared: `rm_timer_event` would also drop a pending death.
- **Why after, not before.** A request made before the screen falls due while the program waits, and is lost like the old one.
- **Over save and load.** The number is a local and is saved with the object; a saved queue from an older build holds parameter 1, which no longer runs, and the map update or the next map entry asks anew.
- **What it reaches** (counted in the scripts of the `n43` worlds): programs with a self-re-arming tick: New Vegas 300, Fallout 3 268; of those, ones that open a screen or talk: 87 and 62. Terminals with a `GameMode` block: New Vegas 11, Fallout 3 4; on a main quest: `Lucky38ControlTerminal`, `Lucky38MrHouseTerminal`, `Lucky38MrHouseTerminal02` (VMQ02, VMQ05, VMQYesMan01) and `ElDoradoWallTerminal` (VMQ03a, VMQ03RangerPushCollision, VMQHouse7); Fallout 3 none.

Tests: `crates/transpile/tests/readers.rs`, `a_tick_is_asked_for_again_after_a_screen_and_only_the_newest_counts`.

### 14.119 A trigger looks again when somebody appears (2026-12-23, `fix110`)

A trigger volume looks for the people and things its blocks name at map entry and at map updates, and one who is hidden is not in it (section 14.83). But whether a person's copy is shown is decided by that person's own program, which may run after the volume's: Sunny Smiles stood in her trigger behind the Prospector Saloon, shown, and the volume had looked before that. It looked again only at the next scheduled map update, so a player who waited there saw nothing happen for more than 1,200 ticks (seen in a play).

- **Who asks** (`transpile::codegen::look_again`). The code that shows a hidden object, or puts one onto another hex without a step, asks for one map update (`mod_request_map_update`; several requests of one frame are one update). It does so only for a reference some volume waits for: one a trigger block names, by its filter or in a block without one (section 14.60), and that is placed, also as a presence copy, on the volume's map. All other programs are unchanged.
- **Only a real change asks.** Hidden before and visible now, or on another hex or elevation than before. The object's own visibility is read, not the program's flag for it, because the engine takes no visibility while it loads a saved map. Where several rules decide one after the other (the enable groups, then the presence rule), the state before the first is compared with the state after the last: a map update runs these rules itself, and a rule that shows for the next one to hide would otherwise ask for updates without end. A row of a group's table whose object is no longer on its hex asks for nothing.
- **One entry stays one entry.** The volume's own flag decides, as before: no second `OnTriggerEnter` for somebody already counted, also over saving and loading, and none for one who is hidden again or shown elsewhere.
- **Not covered.** Who is put beside the player by the follower rule or walks in is seen by the volume as before (the step itself, or the next update).

Tests: `crates/transpile/tests/presence.rs`, from `a_copy_shown_at_map_entry_is_seen_by_the_trigger_at_once_and_once` on.


- In the engine, a thrown weapon without a valid projectile is never taken from the thrower (SPEC-007 §3.9): every converted grenade,
  mine and knife could be thrown for ever. A weapon's prototype now names a miscellaneous prototype of the player's own Fallout 2
  files as its projectile, and takes a weapon sound letter.
- The rows are `[projectiles.<class>.<damage type>]` (`misc`, `sound`) in the rebalance table: grenade (explosion, plasma, EMP,
  normal), thrown, spear, launcher (explosion, electrical), rifle and minigun (explosion), flamer (fire). A class and type without a
  row shows nothing. A fired weapon of explosion damage takes its row only when the source projectile explodes; a thrown one always.
- A weapon of the grenade class whose source projectile does not explode (a ball) is normal damage: it lands and can be picked up.
- `[damage] blast_scale` scales the explosion's part of the damage (14.90); the weapon's own damage takes `scale`. The values
  are the owner's (2026-12-25): own damage 0.6 in both games (creatures' own attacks too), explosions 0.3 in Fallout 3 and 0.25
  in New Vegas.
- Layer version: unchanged from 14.90 (the two go in together).

### 14.88 People dead from the start (2026-12-23, `fix79`, `layer-76`)

- **The fault.** The source lays bodies where the story needs them: actors of
  no health. The map stage left out every one it knew to be dead (interiors,
  and all creatures) and gave the rest one hit point: they stood there alive,
  talked, fought and died again. The body a quest leads to was not there, nor
  what it carried.
- **Who is a body** (`map::placed_dead`). Base health 0 or less, after the
  statistics template, and one of: a creature; a saved pose of a body lying
  still on the reference (`XRGD`); figures the source does not work out itself
  (`ACBS` flag `0x10` clear at the supplier of the statistics). The 0 of
  someone whose figures are worked out, without a pose, says nothing about
  them: outdoors they are placed alive with the worked figure (14.97), in an
  interior left out with the reason, as before. The rule holds in every layer.
  `map::figures_worked_out` says whose figures those are; it agrees with
  14.97's reading for every person of both games
  (`the_dead_and_the_hit_points_read_the_same_figures`).
- **On the map** (`emit::map::lay_down`). The engine's dead bit `0x80` in the
  combat result word, 0 hit points, a lying picture (`ra`, else `rb`), flat and
  not blocking. Everything they carry is as for the living: their lists, at
  their level. They are placed after the living, so nobody alive stands
  elsewhere for a body, and no way or arrival is moved for one. A body the
  source hides at first is hidden, and dead when a script shows it.
- **They do not decay.** A map with a body has `dead_bodies_age=No`; otherwise
  the engine turns every corpse into remains, and drops what it carries, when
  the player comes back after six days.
- **Copies.** A body follows no package and has no copy for one; the copies
  for places a script moves it to (14.61) are bodies too.
- **For the scripts** (`transpile::bodies`). `GetDead` is 1 from the first
  moment, wherever the player is. `Kill` of a body does nothing: no count, no
  killer, no `OnDeath` (14.71). A change of its health and acts of the living
  (`Say`, `StartConversation`, `StartCombat`, `EvaluatePackage`) are dropped.
- **Its own script** runs whole when all of a base's people are bodies:
  `OnLoad`, `GameMode`, `OnActivate`. It has no talk, no fight, no packages and
  no death. When the base also has living people, a body's instance does nothing
  but answer the player's search.
- **`OnActivate` of a body** is `pickup_p_proc`, which the engine asks before
  it opens the loot window. The blocks run; the window follows only when they
  say `Activate`, as in the source. A menu halts the program, and the engine then
  looks for the override without waiting for the answer: it is given before the
  menu opens, unless `Activate` came first. An `Activate` that follows the menu
  on the same path opens no window (no body of either game has one).
- **Nobody is missing without a line.** In a whole-world layer `unplaced` in
  `map-placements.json` lists every person and creature of the source who is on
  no map: `outside_window` with the distance in hexes and the nearest map,
  `no_map` with the cell or worldspace, `skipped` with the reason, `deleted`. The
  field `map` is empty for whoever stands in no window.
- **Not covered.** Raising a body (`Resurrect`, 14.92). Five placed people have no health,
  no pose and calculated figures. Four are alive in the source until a script
  acts (three soldiers at Raven Rock's gate, whom it kills; McMurphy of the
  opening). The fifth, on `toxicdum`, is by its name a corpse, but
  nothing else in the data tells it from McMurphy.

### 14.129 A way out beside a far landing (2026-12-24, `fix120`, `layer-85`)

- **The fault.** A traveller lands where his marker says (14.57), and the exit
  to the town map stands beside the map's own entrance, in the middle. On
  `n44` 40 of New Vegas' 104 areas had more than 40 steps between the two, 9
  more than 100, some past hostile creatures (Goodsprings Source: 231, three
  geckos), and 17 of Fallout 3's 26. Nipton Road Reststop could not be left:
  its landing is on one storey, its exit on another, with no stair between.
  Those are the areas with a map of their own; of those entered on another
  area's map 4 more in New Vegas and 8 in Fallout 3 (Vault-Tec Headquarters,
  The Statesman Hotel).
- **The rule** (`map_builder::arrival_exits`, for the maps an area is entered
  on). When no exit to the town map lies within `FAR` (40) steps on foot of
  the landing on its own storey, the map gets a second one beside the landing.
  The old one stays. An area without a place of its own lands on the map's
  entrance, which can have a wall between it and the exit (Red Rock Drug Lab: 71
  steps). A map several areas are entered on is looked at for each
  landing in turn, and an exit put down for one counts for the next. Forty
  steps are two screens of 640 side by side (a step east is 32 pixels). There
  is no gap in the measured distances to take instead: it is a choice.
- **Where it stands.** Up to three hexes, the nearest of 6 to 20 steps from
  the landing (off the hexes companions take, and about a screen away) that
  are on the landing's ground, inside the view border, in no trigger volume,
  under or beside no thing, beside no arrival and no other landing, off every
  other exit, that part no ground (14.29) and that no way runs over: the ways
  of 14.110, and those from the landing to every thing of its storey, in view
  or not. It is found after everything else stands, so nothing moves for it
  but people, who are never placed on an exit.
- **It has no door**, so no lock holds it (14.77) and 14.110 does not move it.
- **Not there** where the source lets nobody travel (`world_exit_barred`), and
  where no such hex exists: the map's notes say so.
  - Chevy Chase North (`n44`): a platform of about 70 hexes, left on foot
    through another map; it stays so.
  - Dukov's Place (`n44`): nothing free within 20 steps, the old exit is 61
    steps away on foot; it stays so.
  - Lucky 38 (barred; no map marker): the elevator door's own script asks for
    a floor and moves the player; from the casino floor 85 steps lead out.
  - Tranquility Lane (barred; no map marker): the exit door the quest enables
    moves the player to the pod in Vault 112; from there 170 steps lead out.
- **Limits.** A way over bare ground can cross it, as with any exit.
- Tests: `arrival_exits::tests`,
  `a_landing_far_from_the_way_out_gets_one_beside_it`. On a finished world local
  tools check every area.

### 14.121 A talking activator a script activates for the player talks (2026-12-25, `fix112`)

Intercoms that speak for a person are covered by 14.137 (`fix128`). Added here:
`X.Activate player` without the flag is the talk itself and runs none of X's
`OnActivate` blocks, as for doors (14.106). Three calls of New Vegas need it.
Benny calls the player in the Presidential Suite by himself
(`VTopsAmbushTriggerSCRIPT`) when `BennyAmbush` is 2; the box's own
blocks refuse to answer just then, and the elevator stayed shut. The
two intercoms of REPCONN greet whoever enters. Fallout 3 has
no such call. With the flag the blocks run.

Limit: whether the person lives is asked by the box's blocks, not by its lines
nor by REPCONN's trigger. So Chris, killed before the player first walks into
the other of the two entrances, still greets him there, once. By the reading of
the source it is the same there; we have not seen it.

Test: `a_script_s_request_opens_the_talk` (`voices.rs`).

### 14.133 Things of one base each have their own linked reference (2026-12-24, `fix124`)

An object program serves every placement of its base. `GetLinkedRef` gave
"none" as soon as two of them were linked to different things: the control pods
of the vault doors, the lock terminals, traps, lamps that
change with the hour. In a world of a few areas such a base often stands there
once and worked; in the whole world it did nothing.

- **The rule** (`Gen::linked_by_spot`, `Gen::own_linked`). The running thing is
  told by where it stands: map, elevation and hex as one number, compared with
  the places of the map stage. That holds for a link stored in a variable
  (`set myLink to GetLinkedRef`), for one used directly
  (`GetLinkedRef.Disable`), and for state read or set through it. One link for
  all placements, a critter's (its slot) and a trigger volume's (a program of
  its own) are as before.
- **Never another one's link.** A thing that stands on none of the places has
  none, as before the fix: one that was moved, or is on another floor. Two on
  one hex and elevation with different links have none both; with the same link
  they have it. By data one spot in New Vegas (`repcon04` 22306) and two in
  Fallout 3 (`dclawsan` 15540 and 15541). No script of either game names a
  thing of such a base in a `MoveTo` or `SetPos`; one moved onto the exact hex
  of a twin would be taken for the twin.
- `MoveTo` a link that differs by placement stays skipped, as its place must be
  known when the program is made.

Tests: `things_of_one_base_ask_for_their_own_links` and
`a_thing_that_cannot_be_told_apart_has_no_link` (`vm_doors.rs`).

### 14.141 People lock and unlock doors by the hour (2026-12-26, `fix132`)

- **The fault.** Since 14.77 a lock holds both sides of a door to another map.
  Moira's shop in Megaton has a lock whose key lies on no map: it was shut all
  day. In the source her day package unlocks the door where it begins. Packages
  have six flags for this: they lock or unlock where they begin (`0x08`,
  `0x40`), where they end (`0x10`, `0x80`) and at their place (`0x20`,
  `0x100`). None was read.
- **Which doors** (`transpile::door_hours`). The records do not say; read is, for
  a person with one placed reference: in the interior cells where a package of
  theirs with such a flag has its place, the doors with a lock on either side
  that they or a faction of theirs own, from either side. Where they own none,
  the only lock below the key-only level on the cell's own side that nobody owns.
  - Fallout 3: Moira's shop, the houses of Billy Creel, Jericho, Lucas Simms,
    Lucy West and Nathan and Manya, the souvenir shop in Little Lamplight,
    three doors of Rivet City's hangar, an inner door at Dukov's.
  - New Vegas: the clinic (Usanagi), an inner door of the saloon in
    Boulder City (Ike), the back door of Papa Khan's cabin and its inner door,
    Nero's and Big Sal's rooms and the Omertas' doors on two floors of
    Gomorrah, the safe room for Kimball at Hoover Dam.
  - **Not covered**, for the rule finds no door that is known to be meant: the
    **Atomic Wrangler** (Caleb McCaffery's package leads to a cell with two
    locks nobody owns; the front door is the Garrets') and **Vault 21** (no
    package has a flag for it). Benny's floor has five such locks. Rivet
    City's market has a fourth door outside, the lower one: its lock has nobody
    as its owner and Harkness carries the only key, so it stays shut. The market
    is entered from the bridge by the upper door, by day.
- **When** (`Gen::door_hours_procedure`, `hours_p` in the program of a map one
  side of the door is on). The last event of the person's day holds, worked out
  from the hour and the conditions as they are now, whether the person is on
  that map or not. The program keeps the hour of its last look and the package
  that held then, goes on from there hour by hour, a day at most, at each
  entry and each minute's update: an hour waited or slept past counts, and a
  condition that changed is an event too. Of several people at one door the
  last event counts. The first look goes back a day, but not before the game's
  first midnight: a door its person only ever unlocks (the clinic) is shut on
  the first day until then, and open from there on, by night too.
- **At the place.** A lock or unlock there counts from where the package begins,
  unless the player sees the person walking: then once they are there or gone.
- **Dead or switched off** a person does nothing more: the door stays as it is.
- **A script or a hand at the lock**: whoever came last. A package writes only
  at its events, so a door the player opened stays open until the next one.
- **From inside it always opens** (`Module::inner_sides`): no lock holds on the
  side that is the person's own, or that has the lock and stands in the
  package's cell. Of a way between two of the person's places it is the side
  where they live. Of a door inside one map nobody knows which side is inside,
  so it is locked only when the player comes in from another map, by a way they
  can leave by. While they are on the map the lock waits until they have left
  (`away_global`: 1 from `map_exit_p_proc` until the next entry; loading a game
  saved there runs the entry too, but holds 0).
- **Limits.** A script's own package (`AddScriptPackage`) is not seen by this. A
  package with an hour but no length counts for one hour. Months and dates are
  today's also for the hours before midnight. An inner door does not lock
  before the player's eyes, only at their next coming.
- Tests: `door_hours.rs` (nine; an invented shop from both sides).

In 14.77, "It stays open until a script locks it again" becomes "... until a
script locks it again, or somebody by the hour (14.141)".

### 14.142 Who activates is told by name; a volume runs its OnActivate (2026-12-25, `fix133`)

`X.Activate someone` waits in X's mailbox until X's program reads it, and the
mailbox said only "the player" or "somebody else". A script that asks who it
was (`GetActionRef`, `IsActionRef`) got "nobody" for everybody but the player:
the greeter of the Tops who takes the weapons, the volume that closes Raven
Rock's door, the guard whose fight calls the radroaches. A trigger volume did
not even read its mailbox: its `OnActivate` blocks were dropped.

- **Who** (`activators.rs`, `Module::activators`). For every reference that
  some script activates in the name of somebody else than the player, and whose
  own script asks, the mailbox holds `BY_NAMED` (100,000) plus the slot number a
  `ref` variable holds for that somebody (14.106). There is no second kind of
  number: `GetActionRef` can be compared with a name, with `GetSelf` and with a
  variable, stored, moved and attacked. All other mailboxes are as before.
- **The player** is -1 and `IsActionRef player` is true for him alone. An
  activation by an actor without a number stays "somebody else".
- **Volumes.** One that a script activates by name or through a variable reads
  its mailbox at the start of its `map_update_p_proc` and then runs its
  `OnActivate` blocks; so they run only while the player is on its map. It has
  a number like a placed thing, but no object: the readers that need one
  (`MoveTo`, `GetDistance`) stay reported. References numbered only for this
  come last, so that no other number moves.
- **Two activations before the receiver runs.** The mailbox holds one: the
  last one given wins and the blocks run once, as with the voice of
  an intercom (14.137).
- **The mailbox's values** have one place, `transpile::mailbox`: each range with
  its name, and a test that no two meet. The numbers above 20,000 asked for a
  talk (14.137) and would have been named persons too. A number that does not
  fit its range stops the build instead of meaning something else.

Tests: `a_volume_is_activated_and_knows_by_whom` and
`an_object_and_a_person_know_who_activates_them` (`triggers.rs`).

### 14.128 A hidden copy puts nobody into a cell (2026-12-24, `fix119`)

The map stage stands a hidden copy of an actor on every map he may come to.
`GetInCell` and `GetInWorldspace` of a placed reference took any copy on the
current map for the actor himself. So Benny was "in the Presidential Suite"
whenever the player was: his intercom never answered, and walking in after he
had agreed to come and stayed away did not shut the elevator.

- Where the actor is at home outside the place asked for, a copy on the
  current map puts him in it only while that copy is shown (`has_trait`,
  visible). Shown is the one the presence rule (spec 7.6) has standing there,
  and his body: the dead are in the cell they lie in, as in the source.
- In the player's party he is where the player is (`party_member_obj`); the
  copy stays hidden then.
- On his home map, and on a map without a copy, the answer is as before: his
  home's. Asked from there, he counts as at home even when his day has taken
  him elsewhere.
- Conditions (function 67, 310) that run on a reference go the same way.

The presence rule decides in the actor's `map_enter_p_proc`, before any
`GameMode`, trigger, talk or stage of that visit. Only an `OnLoad` block could
ask before it; neither game has one that asks this of a person with a copy in
the place asked for.

**Limits.** An actor switched off by a script counts as away from a cell he had
come to; the source leaves him in it. By reading, the one main-quest place
where that can be noticed is Benny's suite: once he has walked out of it after
a talk there, his intercom may still find him. Asked from a map that is
neither his home nor the place, an actor who has moved still counts as at home
(as before this change): a line of `MS01` wants Red and Shorty in the police
station while the player is elsewhere, and is not said.

### 14.124 At a door with a script of its own the exit is its activation (2026-12-24, `fix115`)

- **Observed.** In the source a teleport door takes nobody through unless it
  is activated. A door with an `OnActivate` block runs that instead, and only
  the block's `Activate` leads through. Here the exit grids in front of the
  door led out and the block never ran: whoever left by the Freeside gate had
  not been to Freeside as far as the quests knew.
- **Which doors** (`gates::with_a_script`, `Gate::by_step`): teleport doors
  with exit grids whose script has an `OnActivate` block, on whatever
  condition. One whose blocks never let the player's hand through is held as
  before (14.77); his step now runs them, so that he hears why.
- **What happens.** The door's program parks its grids for good on a hex of
  their own (`Gate::park`): of those nobody can stand on or beside, on every
  floor used, the one farthest from all ground, out of sight; never hex 0. A program of its own
  (`numbering::ProgramKey::Step`, kind `step`) lies on the hexes the grids
  had. The player who comes onto one of them leaves his activation in the
  door's mailbox (`activation::BY_STEP`) and asks for a map update; the door
  runs its blocks for him, and their `Activate` puts him on the parked grid,
  whose exit is the one of today: a fight ends, the companions come along.
  His click on the door does the same at once.
- **Once per entering.** On the hexes he is asked once, until he has been off
  them. Set down on them at his arrival he counts as there already; he comes
  there only after the load's own update, so the second one looks (as `Late`,
  14.109). A script that moves him off them takes no step: the next update sees
  that he is gone. Nobody but the player sets it off.
- **One lock** with 14.77: a destroyed door stays dead, the key opens a lock,
  the blocks run, and the `Activate` of a door still locked says "It is
  locked." and holds him. An `Activate` that another script sent goes through.
- **What he sees** is as before: the red patch is painted into the floor by the
  map build where the grids are placed; the grids themselves have no picture.
- Tests: `script_doors.rs`, `a_step_is_the_hand_on_the_door`,
  `a_click_on_a_door_with_a_script_leads_through`; `vm_doors.rs`.

### 14.125 A slope the source walks is not shut by its slope alone (2026-12-24, `fix116`)

- **Observed.** A hex under the source's navmesh is no ground where the terrain
  at its centre is steeper than the limit. The navmesh itself lies over such a
  bank less steeply, and people of the source walk it. In the Legate's camp,
  the Fort, Hidden Valley, Arefu and at the Lincoln Memorial that cut parts of
  the map off, or sent the player a long way round.
- **Rule** (`map_builder::slopes::open`, before `passages::reconnect`). At most
  3 hexes in a row that the slope alone shuts are opened when they lie between
  two hexes of ground that are cut from each other or 25 steps and more apart,
  and the source's navmesh joins the two directly: at most 6 triangles sharing
  edges, none steeper than 1.2 (50 degrees), none more than 140 units (two
  hexes) aside.
- **Never** where something stands, nor round anything that closes a way
  (`closers::Sides`).
- Each is named in `map-report.md`: `slope A to B: opened [...], the source
  walks it`.
- `layer-86`. Tests: `crates/map-builder/tests/slopes.rs`.

### 14.118 A click with a weapon in hand is the hit (fix109)

- The engine attacks critters only. A thing that is no critter and has an `OnHitWith` block (or an `OnHit` block and no `OnActivate`)
  runs those blocks when the player clicks it with a weapon in the active hand that a block hears, in place of its use, or of its pickup
  for an item. An item's `OnHit` blocks and those of a thing one activates (a trap one disarms) are left to explosions.
- With no such weapon the click does what it did before. Explosions still reach `damage_p_proc`; an `OnHitWith` naming a form list
  is heard there too (the attacker carries a member).
- `IsWeaponOut` and `GetWeaponAnimType` of the player are answered inside this hit only (weapon in hand; its `DNAM` type and 1, read
  from a script that asks this of a camera). Everywhere else they stay unsupported and read 0: the engine has no holster, so
  every guard who asks would take a carried weapon for a drawn one.
- A reading, not stated by the data: a destroyed thing cannot be activated by the player. The lesson's bottles set themselves
  destroyed, so with no weapon a click takes nothing (14.76 gives the state); a script's `Activate` still frees them.
- Who else asks (base masters, script text and condition records): New Vegas 17 scripts and 4 topic lines, 5 perks and 25 idles;
  Fallout 3 4 scripts (`CRBrahmin`, `FFBaseball`, `TrapGas`, `Vault87TrapGas`) and 10 topic lines, 2 perks and 25 idles. Of the main
  quests only New Vegas's `VHDKimballSpeechSCRIPT` asks; no topic line of one does (the lines are generic chatter:
  `vDialogueGunRunnerGeneric`, `vDialogueNCRMilitaryCombat`, `GenericAdult`, `GenericBrotherhood`).
- Played (New Vegas, Sunny's lesson, real clicks): with no weapon a bottle is neither taken nor counted; with the rifle three clicks
  count three, complete objective 10, and after Sunny's line the quest stands at stage 25.

### 14.91 A finished stage is not run again (fix82)

- The source's quest flag "allow repeated stages" (`DATA` flags 0x08) is in the IR (`Quest::repeat_stages`).
- Without it, `SetStage` of a stage whose done bit is set does nothing: the stage global, the running flag, the done and pending bits
  stay, so no stage script, log entry or objective runs. With it, the stage runs again, as before.
- "Done" is the done bit, set by `SetStage` itself whether or not any log entry's condition then passes. A stage is not run again
  for an entry that did not pass the first time.
- We do not know whether the source counts a stage as done when every entry's condition was false. The only stage found where
  it would show is CG04 45 (one dialogue line that is not say-once; four entries ask whether the player carries an item).
- A lower stage that was never done still runs.
- `SetStage` of a literal stage is one procedure per quest and stage in a program (`sst_<quest>_<stage>`), for the load-time step budget.
- The story tool's `set_quest_stage` sets the done bits of every stage up to the one given, so a later `SetStage` of one of those does nothing.

### 14.110 No exit on the way to something else (2026-12-23, `fix101`)

Whoever clicks a thing is walked there by the engine, and its way does not
avoid exit grids (SPEC-007 section 3.1, SPEC-013 section 3.22): a stair's
landing between him and a switch sends him down the stair, although there is
room to walk round it. In Vault 101 the way from the inner stairs to the pod
that opens the great door led over the same stairs' own four exit hexes.

**The way** is the engine's own, modelled in `map_builder::route` from the
specification: a search by cost so far and distance on the screen, 50 a step
and 10 more a turn, in which a hex keeps the first parent that reached it.
Exit grids play no part in it, so the ways are known before the exits are
settled.

**The rule** (`ways::off_walks`, on layers with `exits_keep_ways`, after
everything stands where it stays and before the floor marks are drawn). On
each elevation the way is walked from every arrival, the entrance and every
thing used where it stands to every door, switch, terminal, container, item
and person in view (320 by 190 pixels either side: a screen of 640 by 480).
The grid of a door or a stair then, on each piece of ground it stands on,

1. keeps the hexes no such way runs over; when it has none,
2. steps aside to one hex beside it that no way runs over, on the same
   ground, no farther from its door than it was, with nothing on it, not on an
   arrival, beside one only where it already stood beside that one, that parts
   no ground (14.29); when there is none,
3. keeps the one hex the fewest ways run over (a way from an arrival counts a
   hundred times one from a thing), and the map's notes say so.

So it never goes farther than one hex, and it can always be left through from
the ground it stood on. The floor marks (`mark_links`) are drawn after
this, under the exit as it is.

The ways to a door do not count against the exit within 2 steps of it. Seams
between districts and exits to the town map without a door are left alone.
The hexes given back are ordinary ground nobody is placed on.

**Checks.** `cargo run --release -p map-builder --example exits_in_the_way`
lists the ways of a finished layer that step on an exit of something else.

**Limits.** People are counted where the source places them, not where a
package takes them. (Nobody is sent to stand on an exit: 14.177.) Longer walks, on larger screens or by the map's edge, are
not looked at. A click on bare ground beyond an exit still leads over it.

### 14.93 The script of a templated actor (2026-12-23, `fix84`, `layer-81`)

- **The fault.** An actor with the template flag `0x0200` runs the script of
  its template. The build read the actor's own record, where such a script is
  often not stored: 170 placed people of New Vegas (17 scripts) and 24 of
  Fallout 3 had none, most of them behind a levelled list. Nobody counted the
  dead Great Khans or the Legate's guards, no reinforcement followed a fallen
  legionary at the dam, and no further ant came out in Grayditch.
- **The rule** (`mir::Records::actor_scripts`). While the actor has the flag
  and names a template, go on to the template; a levelled list stands for its
  first entry at the lowest level. That is the pick for body, statistics and
  goods too (10.3), so picture and script belong to the same person. The
  actor reached supplies the script, and when it has none there is none,
  whatever the own record says. A chain that leads nowhere leaves the actor
  its own.
- **Who reads it.** The loader (`base_scripts`, `bases`), and
  `naming_facts`: what a script names that now runs on a map is no longer
  cleared away there.
- **Script lost by the rule.** 71 placed regulators of Fallout 3
  (`RegulatorSCRIPT`): they have the flag and their template has no script.
  It gave them a duster and a note, which the template's goods hold already.
- **Main quests.** New Vegas: 10 Great Khans (`VMQ05`, `VMQYesMan02`, the
  count of `VMS45`), 8 legionaries of the Fort (`VMQ02`), 31 at the dam and
  the Legate's camp (`VHDLegionBattle`), 9 guards of the Legate
  (`VLegateShowdown`). Fallout 3: none.
- **Not covered.** Two Khans of Red Rock stand 16 and 10
  hexes west of the window of `redrockc` and are on no map. The window stays:
  the count of `VMS45` needs 15, and 22 can be reached without them.

### 14.123 Only an automatic weapon fires a burst (fix114, `layer-84`)

- The source says it: bit 1 of the first flag byte of `WEAP` `DNAM` (automatic). Neither the fire rate nor the class says it, and the
  two-hand automatic animation type does not: semi-automatic rifles use it too. Before, that animation type and the class modes gave
  New Vegas 17 and Fallout 3 6 single-shot weapons a burst, and `burst.min` made it 3 rounds (a Gauss rifle: three shots a turn).
- A weapon without the flag loses a burst as second mode. Where the burst is the class's only mode (heavy weapons: Plasma Caster,
  Shoulder Missiles, Rock-It Launcher) it stays, since their art has no single shot, and fires one round at a single shot's action
  points. The class modes in the rebalance files are unchanged.
- Automatic weapons keep fire rate x `burst.seconds` within `burst.min` and `burst.max` (3 and 10, the owner's value of 2026-12-25;
  40 before). ARCHIMEDES I, a laser, carries
  the flag and keeps its burst of 3.

### 14.122 What is bolted down stays where it is (2026-12-23, `fix113`)

Turrets on floors and ceilings walked in fights: at the Securitron vault one went 19715, 18922, 18328 and on, after the player.
The engine's turn of a critter (SPEC-009 sections 3.6 to 3.12) steps nearer whenever a shot is refused for range, a barrier or poor
odds, and runs when it flees. A packet's `distance=stay` stops that for party members only.

- **Who** (`transpile::immobile`, `SimSource::immobile`). The flag `0x00800000` of the `ACBS` of the creature record that supplies the
  actor's model group (template flag `0x0040`; a list gives its first entry at the lowest level). Placed on the maps of 2026-12-23:
  Fallout 3 100 objects of 27 bases (turrets, the eyes of Raven Rock), New Vegas 61 of 17 (turrets, spore plants, Festus, the
  computers of Mr. House and Yes Man). In a person's record (`NPC_`) the bit is not read: 14 placed bases of New Vegas carry it, all but
  one of them merchants with journeys and patrols.
- **Its program** has no walk: `animate_move_obj_to_tile` is taken out of it when it is finished, so no package, patrol or conversation
  moves it, nor what a later rule adds. A package that follows somebody waits, there are no journeys of presence copies, and
  `SetPlayerTeammate` on one does nothing. `MoveTo` stays: it places a thing.
- **In a fight** the program `mzzzhold` shuts the six hexes around it at the start of its own turn (`HOOK_COMBATTURN`) and opens them at
  the end. What shuts them is the base game's unseen blocking hex (PID `0x02000043`), which stops feet and lets light, sight and shots
  through. A route finds no first step; the creature turns, shoots, reloads and strikes who stands beside it as before. A hex with
  something on it keeps that as the first answer, so a wall still stops a shot. Behind a door beside it (three in Fallout 3) the next
  hexes are shut too, because a route answers "door" there and a robot opens it. Nobody else acts during a turn, so nobody meets a
  shut hex; exit grids answer to feet only.
- **None stays.** `MF_HELD_SHUT_HEXES` says where hexes are shut before the first one is, and is cleared after the last is open. Whatever
  event comes next opens them: a turn's start or end, the fight's end (both kinds), the map's entry, also in a loaded game. While hexes
  of another map are still noted nothing new is shut.
- **No push.** A hit's knockback on one is 0 (`HOOK_COMBATDAMAGE`, return 4).
- **Limits.** With a shut, unlocked door beside it and its target on the hex right behind that door it can step onto the door's hex. One
  that flees (the packet's rules) stands and does not shoot. A layer without such a creature has neither program, hooks nor global.
- An engine that heeds `distance=stay` for everybody would replace the shut hexes (asked for in the engine requests).

### 14.130 A fight a line starts begins when the talk is over (2026-12-24, `fix121`)

- **The fault.** The engine takes no `attack_setup` while a talk window is
  open and says nothing. The source's result scripts call `StartCombat` just
  there: both the script at a line's beginning and the one at its end run
  before the program closes the window. Butch, sworn at for the sweetroll,
  went on standing there with his quest's variable set.
- **The rule** (`transpile::fights`, `codegen::fights`). The result scripts of
  the lines a speaker says in a window write whom to attack into the
  attacker's own global (`FIGHT_AV`, `0xF4`: 0 nobody, 1 the player, from 2 on
  the persons such lines name). The attacker's next `critter_p_proc` attacks;
  the engine runs none while a window is open. The attacker need not be the
  speaker, and each attacker has a global of its own.
- **Which opponent.** The last one named for the same attacker.
  `StopCombat` for that attacker, from any script, takes the request back.
- **It waits** while the attacker is on a map the player is not on, on
  another floor, out cold, hidden or kept elsewhere by the presence rule, and
  while the opponent is. The global is saved with the game.
- **It lapses** when either is dead or disabled.
- **Who began.** The attack comes from the attacker's own program, with the
  attacker as its first operand: the player did not strike first.
- **Unchanged.** A line said without a window (floated, `Say`, conversations
  between people, packages) attacks at once. A stage's script runs after the
  window has closed (`mode_changed`) and attacks at once too.
- **Not covered.** An attacker or an opponent only known at run time, or not
  placed on a map: reported in `sim-report.md` ("StartCombat in a talk by or
  against someone ...").

### 14.134 A bystander ends a fight he was asked to look at (2026-12-25, `fix125`)

- **The fault.** Butch attacks the player at the birthday. His `OnStartCombat`
  block asks Officer Gomez to look at his packages (`evp`); Gomez has a dialogue
  package for just that, with Butch, and its line stops the fight. Here nobody
  came: the engine runs no `critter_p_proc` during a fight. And
  he would have said the wrong line (14.139).
- **The rule** (`fights::stops_a_fight`). A dialogue package with a placed person
  whose opening has a line that calls `StopCombat`, of somebody whom an
  `OnStartCombat` block asks to evaluate his packages. Fallout 3 has one such
  place, this one; New Vegas has none.
- **When.** `combat_p_proc` with 5 comes once a round after the first to everybody
  on the player's floor who stands by, with 4 at a fighter's own turn. If the
  package chosen then is that one, he says its line from where he stands, by the
  line's own conditions (`Gen::speak_proc`). He does not walk up first, as he
  does outside a fight.
- **The end.** `StopCombat` in that line also ends the fight for everybody
  (`terminate_combat`), at the next change of turn.
- **Not** to a dead opponent or one who is not on the map, and not between the lines
  of another talk. The engine does not ask the dead, the hidden, those out cold or
  on another floor.
- Tests: `a_bystander_ends_the_fight_he_was_asked_to_look_at`,
  `only_who_is_asked_and_stops_it_speaks_in_a_fight`.
### 14.139 A talk between two people asks the mark it sets (2026-12-25, `fix130`)

- **The fault.** A line with the flag "say once" (4) sets its global when it is
  said, in a talk with the player, over a head and in a talk between two people.
  The first two also ask it; the third did not, so the line was said again
  each time the package ran, and stood before every line behind it. "Say once
  a day" was neither asked nor set there.
- **The rule.** The talk between two people asks and sets both marks as the
  others do (`Gen::info_passes_false`). A marked line gives way to the next one
  that passes. When none passes the talk ends, as it does today when no
  condition holds.
- **How many** (`n44`, talks with at least one such line). Fallout 3: 133 of
  200 talks, 34 speakers, 88 lines once and 14 once a day. New Vegas: 16 of 37,
  12 speakers, 54 and 3. A talk counts once for each package that opens it.
- **What changes where a talk runs again.** In 123 of the 133 and 4 of the 16
  the opening has other lines, which can come then. In 10 and 12 every opening
  line is said once: when all are said, the package has nothing to say.
  Those are, in Fallout 3, people of `CG02`, `CG03` and `CG04` in Vault 101; in
  New Vegas Veronica, Jason Bright, Argyll, Captain Parker, a paladin at Hoover
  Dam and the troopers on the Strip.
- **One mark for all.** A line said to the player is not said again to another
  person, and the other way round: the source has one flag for the line.
- **Limit.** A line said only between two people had no global: 14.154.
- Test: `a_line_said_once_is_not_said_again_between_two_people`. Once a day has
  no test of its own.

### 14.126 Who stands by the player in a fight (2026-12-24, `fix117`)

In the source an actor with "assistance" joins the fights of its allies, or of its friends too. Fallout 2's critters join for their own
team, so the first friend of New Vegas looked on while the player fought beside her.

- **Who** (`transpile::helpers`). Assistance (`AIDT`, or what a script last set: `<actor>_ASSISTANCE`) and the best tie of the actor's
  factions to the player's: ally (`XNAM` 2, either side's word) or the player's own faction from assistance 1 on, friend (`XNAM` 3) from 2
  on. While the game runs `SetAlly` (its last flag, 1, says friend: `HOSTILE_<faction>` = 4) and `SetEnemy` replace the records' word, and
  membership a script gives or takes counts. The factions a script puts the player in count like his own while he is a member
  (`MEMBER_<faction>`), by the records' word on the two factions or what a script made of them since; a faction is allied with itself only
  where the record says so. So the Brotherhood of Fallout 3 stands by him from `MQ05` stage 100 or `MQ09` stage 60 on, which put him in
  `MQPlayerBOSAllyFaction`, an ally of its three factions (`fix134`: Lyons and the Pride had looked on while a mutant shot at him).
  An enemy faction outweighs all. Children (`RACE` `DATA` flag `0x4`) and cowards
  (confidence 0) stay out.
- **Against whom.** Only against who struck first in this fight (`MF_HELD_FIGHT_STRIKER`): who attacked the player on sight, whom a
  script sent at him (`X.StartCombat player`, in a talk at its end, 14.130; within a fight only while nobody alive is noted), else the first outsider who rolled to
  hit him or his party (a miss counts); once that one is dead, the next. The helper stands
  not more than 25 hexes from him or from the striker (the engine first asks those who wait in the second round; at the second well the first
  friend of New Vegas stands 18 from him when the first creature strikes, but 24 when she is asked, 25 to 27 from the
  creatures) and sees one of the two after turning to each. The striker is
  not one of the helper's own team or prototype.
- **"Defensive combat" holds nobody back from helping.** Record: Fallout 3's own hired companions follow the player with that very
  package flag (`0x400000`: Jericho, Star Paladin Cross, Butch, Sydney). Our reading: the flag keeps them from beginning a fight (14.143),
  not from standing by him. "No combat alert" (`0x8000000`, the Pride's march) does not hold a helper back here either; what the source
  does with it when an ally is attacked is not known to us.
- **When not.** If he or his party struck first at somebody who does not attack him on sight, it is his doing
  (`MF_HELD_FIGHT_DOING`): nobody joins, and who had joined does nothing more, until that fight ends. Somebody hostile takes that back at
  its own turn, for itself and its own (team, or prototype).
- **How.** The helper is on the player's team for the fight: the engine then finds whom to fight, a stray shot among friends starts
  nothing, and the fight ends by itself. A local keeps the old team; the first tick after the fight gives it back. With no living
  striker the helper's turns are skipped. Each of its turns begins with its face to the striker: the engine lets a critter fight only whom
  it perceives, ahead five hexes a point of Perception, elsewhere two; a striker farther off than that is not fought in that turn. Its roll at somebody with no part in the fight misses.
- **A stray shot among comrades** starts no quarrel (`fix134`). Who helps is on the player's team, a comrade who does not see the striker
  stays on their own, and the engine takes a stray shot at another team for an attack: at the school Reddin's burst hit Vargas, and the
  group fought itself for a thousand rounds (played). While the fight has a striker, whoever hits somebody else than the one aimed at,
  neither of the two of the striker's team or prototype, stands on the victim's team for that blow and has the old one back at the next
  roll or turn. That holds for the player too: his stray shot made Vargas the striker, and the others killed Vargas for him (played).
  A game saved between his shot and his next step keeps the note of it, and the first roll or turn after the load puts him back. The
  records let a friend forgive hits in a fight (`iFriendHitCombatAllowed`); here strays are forgiven without a count,
  and a shot aimed at a comrade is none. Not covered: a stray of the shot with which he himself opens a fight.
  Tests: `a_stray_shot_among_comrades_starts_no_quarrel`, and for his own shot, with a save in between,
  `a_stray_shot_of_his_own_starts_no_quarrel_either` (`tests/helpers.rs`).
- **A stray shot** of the player's side at a helper ends its help for this fight without a quarrel; an outsider's blow wakes it again. A
  shot he aims at a helper is his doing: it has its own team again and defends itself.
- **Kills.** The engine credits the kills of the player's team to him (count and experience). For its own blows a helper is on team 67,
  so its kills are not his. The victim's `OnDeath` and what quests count run as for any death.
- **Cost.** The program `mzzhelp` has three hook rows (`HOOK_AFTERHITROLL`, `HOOK_COMBATDAMAGE`, `HOOK_COMBATTURN`): 20 instructions at a
  turn's start, 34 at its end, 59 at a roll. A helper asked in vain runs 47, one that joins 170. Nothing runs outside fights but one
  local's test in a helper's tick. A layer where nobody may help has neither program, hooks nor globals.
- **Limits.** One striker is kept, so a second enemy of another kind is left alone until the first is dead or it strikes next. A game
  loaded within a fight begins without the notes (the map's entry clears them): the first roll to hit
  after that, a miss included, at him or his party notes them anew, and the helpers come from there on.

### 14.131 Nothing is polled while no map is loaded (2026-12-24, `fix122`)

- **The fault.** The quest dispatcher (`mfquest`, a manifest global script of
  type 0) runs only on a map, but once more in the frame in which the player
  leaves one for the world map: the map is already unloaded and
  `cur_map_index` is -1. A quest body that asks where he is then hears "not
  there" from every cell, world space and region. At the Fort this gave him
  back the weapons taken at the gate, when the poll of
  `FortEquipmentConfiscationQuest` fell due in that very frame (one of the
  four played runs that crossed between the Fort's two maps).
- **The rule.** `start` of the dispatcher returns while `cur_map_index` is
  below 0 (`quest::only_on_a_map`). Nothing else changes: the due times stay,
  so what fell due on the way is polled in the first run on the next map, and
  stages set meanwhile are run there.
- **Who asks.** Polled quests whose body asks for the player's cell, world
  space, region or distance: New Vegas 54 of 192, Fallout 3 39 of 71.
- **The other global programs.** `mzbark01`, `mzbark02` have the same guard:
  a line chosen with nobody there would count as said, and its result script
  would run. `mfworld` has none, it only compares map numbers. `mxitems` has
  none: one item script asks for a place (`GreatKhansSupplyObjectives`, New
  Vegas), in caves whose exits lead to maps only.
- **Left as it is.** `mode_changed` runs the stages that are pending, also
  with no map. A stage script then hears -1 too. The one of New Vegas that
  asks where the player is, `VDialogueLucky38Entrance` stage 10,
  has only comments in its branches, so the answer changes nothing. In
  Fallout 3 eight stages of five quests ask for a place. Two ask whether
  somebody is away from the player (`MS02` 200 by distance, `MS11` 210 by
  cell), and "away" is the right answer for one who has left the map. The
  others ask where other people are (`MQ05` 0 and 75, `MS01` 250, `MS11` 60,
  `MS12Fin` 1 and 2); what they do with no map loaded is not looked at.

### 14.104 Ways longer than the engine's route search (2026-12-23, `fix95`)

- **The fault.** The engine looks for a route with 2,000 slots, as the original does (`vault-core`, `routing.rs`). Whoever gets no
  route stays where he is, and nothing says so. A package that sent its person farther than that did nothing, or, where the package
  completes, the person was moved to his goal in one jump after five seconds.
- **How it is measured.** `long_ways::Ground::search` is the same search (order, costs, slots, the rule of the rim) on the map
  stage's walkable hexes. In the way are: the people of the map where they are placed (not the hidden ones) and the locked doors;
  the mask leaves door hexes out, so unlocked doors are added. On open ground the search ends after 42 to 45 steps, in corridors
  after up to about 128. A way it manages with 1,500 slots is left alone.
- **Points.** Every other way (from each hex the person is placed on, comes in by, or is sent to by another package; from each
  patrol point to the next) gets points on its shortest way, laid from the goal back, each leg found with at most 1,000 slots, on
  a hex with room to pass, not in a door. With no way for the people in it, the way is looked for without them, then through the
  locked doors; with none at all the points end at the hex nearest to the goal that he can reach (`ActorRun::ways`).
- **At run time.** The walk is ordered to the goal as ever. The engine searches at once, so whoever is not busy right after the order
  has no route: then the points are tried, the nearest to the goal first, and the first with a route is taken. Standing at a point
  while no nearer one can be reached, he waits. Nothing is remembered: after a talk, a fight, a change of package or of map he goes on
  from where he stands. A point somebody stands on serves too (the engine stops one hex before it).
- **No point serves** (a fight took him elsewhere, or he follows a person): 24 or 12 hexes in the goal's direction, only to a hex nearer
  to the goal and off the rim.
- **What does not change.** Arrival, `OnPackageDone` and conditions are asked of the goal alone. The jump of a stuck walk stays the last
  resort; on wide ground it waits 25 seconds longer while the player is within 20 hexes.
- **Who gets the code.** Actors placed where some hex can be more than 36 steps away. Small rooms keep their programs.
- **Not covered.** Moves of a fight are the engine's own. A person who cannot open doors is not told apart.

### 14.116 A guard with no place named stays with whom it guards (2026-12-23, `fix107`)

- **The fault.** A guard package names a place, or only a target. Without a place it was a counted fallback, and the actor stood
  where it was placed. In New Vegas the four elite rangers and the commander who guard the player in the battle of the dam stayed
  behind, and the player met the Legion's rush alone.
- **The rule.** Of a guard with no location: when the target is the player or a placed person, the guard goes along
  (`Runner::Follow`, `RunSlot::guards`) and lets the target get as far away as the package says (`PTDT`, the distance beside the
  target, `Package::target_distance`, at each map's units per hex); with 0 it is the 2 hexes of every follower (the source has no
  setting for this). When the target is a placed thing, a marker included, that is its place, with the same distance as radius. Of
  an actor with several references each has its own link, and one may go with a person while another stands at a thing. A guard of
  itself keeps its place as before (14.84); its namesakes, whom the same package sends to it, go with it. With no target, or one that is not
  placed, it waits as before, counted "no location".
- **Doors.** A guard takes the stairs of a map with the player, but no door: the presence rule keeps it at home, unlike a
  follower. Whoever joins the party goes by the party's rule alone.
- **In a fight.** The engine lets a critter join when it was hurt, or when somebody of its own team attacks or is attacked. A guard
  has its faction's team, so it would look on. While the slot runs it has the team of the one it guards (the player's is 0); when
  the slot ends, its own again, which a saved local keeps. An enemy of his keeps its own (14.173). While that lasts, an attack on its own faction elsewhere does not call it.
- **Long ways.** They go by points, as every follower's (14.104).

### 14.137 A talking activator speaks with the voice scripts give it (2026-12-25, `fix128`)

- **The fault.** Intercoms, radios and locked doors (`TACT`) often have no
  line of their own: a script says whose voice they have
  (`X.SetTalkingActivatorActor person`), and the lines name that person. The
  person's words were used for talks between two others only; the player got
  nothing. Nor did a talking activator hear `X.StartConversation player`: the
  request was written where critters read theirs. President Eden, who has
  lines of his own, was silent in Raven Rock.
- **Whose lines** (`transpile::voices`). A placed `TACT` that some script gives
  a person says that person's lines, the identity terms folded for the person.
  Lines that name the activator itself (`GetIsID`) are said too: at Tenpenny
  Tower's gate two refusals name the intercom while the guard speaks. An
  activator with such lines whose person has no line for an activator alone
  keeps to its own (Chief Hanlon's tapes, two more in New Vegas).
  `IsActorTalkingThroughActivator` holds for the borrowed voice and for
  nobody else: 86 lines of both games are for the intercom alone (45 in
  Fallout 3, 41 in New Vegas), 50 of New Vegas for face to face alone.
- **The person's state.** The other terms on the subject read the person,
  wherever that is. A dead or absent person still answers unless a script or
  a line asks: the source's scripts do (`GetDead`, a flag) before they set
  the voice. What a line leaves behind (said once, topics given, what its
  scripts set) belongs to the line, so it counts for the person too.
- **Which voice.** The one set last, for each placed reference
  (`MF_AV_<ref>_VOICE`, state value `0xF3`: the person's place in the
  activator's list, from 1), saved with the game. 0 before any script has set
  one and after `SetTalkingActivatorActor` with no person: using it then
  opens nothing. Several persons (the control panel of Hoover Dam: House or
  Yes Man): each line also asks who speaks (`MF_RT_VOICE_NOW`, set when a
  talk opens and 0 again when it is over).
- **Asked by a script.** `X.StartConversation player [topic]` and
  `X.Activate player` of any talking activator go into its activation mailbox
  (14.27's; from 20,000 on a talk, plus the topic's number when it is not the
  greeting). Its program answers on the map's next update; in a fight the
  request waits. Used in a fight, a talking activator does nothing: the
  engine opens no talk then, and its blocks would spend their "once".
- **The player speaks first.** `player.StartConversation X` is
  `X.StartConversation player`, for actors too.
- **The places** (M main quest, S side quest or none).
  Fallout 3: Raven Rock, President Eden (M, lines of his own); Vault 87,
  Fawkes' cell (M); the birthday party's diner (M); Arefu, the doors of Ewers
  and Schenzy (S); Tenpenny Tower's gate (S).
  New Vegas: Hoover Dam's control panel (M); the Tops, Benny's intercom (M);
  Hidden Valley's intercoms (M); REPCONN's intercoms (S); Black Mountain,
  Tabitha's radio (S); the Ultra-Luxe's kitchen (S); Captain Graham's radio
  (S).
- **Talks between two.** The other side of a dialogue package is still the
  actor the scripts give the activator, now also when the activator is a
  speaker itself (Dad and Jonas at the birthday party).
- **Not covered.** An activator that is placed on no map (the NCR radio
  operator's, the Citadel armoury's) has no program and says nothing. Two
  persons on one activator are not told apart in a talk between two others
  (the argument at Tenpenny Tower's gate).

### 14.112 The mines the world laid (2026-12-25, `fix103`, `layer-88`)

- **The fault.** A placed projectile (`PGRE`) was read by nobody: New Vegas
  lost 174 mines (164 in cells of 27 maps), Fallout 3 350 (327 on 47).
- **What it is.** The projectile's `DATA` says whether a laid one waits for
  somebody (flag 0x0004), how near (offset 28), the seconds from there to the
  explosion (32), the explosion (36) and the weapon it is taken up as (64).
  `mir` gives the mine as a reference to that weapon, with the projectile's
  own model and `Reference::armed`. The factor of `fMineExteriorRadiusMult`
  counts under the sky.
- **Left out.** One whose named weapon lays another projectile: the 7 charges
  in Oliver's office (`VHDLegionOliverRangerC4Projectile`, cell
  `HooverDamIntOliverArea`), taken up as C-4, which is set off by hand.
- **On the map** it is that weapon as an item, listed in
  `map-placements.json` with `mine`: distances in hexes as a circle of the
  record's radius reaches on that map, the damage of the converted weapon
  (14.90).
- **To be seen** it is drawn four times as large as it is (`LAID_MINE_SCALE`),
  about half a hex: at its own size it is five pixels of dark metal.
- **The program** (`transpile::mines`, `mzzzz` and a number, one per kind of
  mine, owner and distances) has two sites: the item, and a spatial script
  around it. Nothing looks around in between.
  - Who steps within its reach gives it a timed event. The time runs from
    `fMinesDelayMin` at skill 0 to the record's at 100, by the skill the
    source's Explosives became (Traps). *A reading: the source has both
    figures and says that the skill gives time, not how.*
  - The player always does. Anybody else only in a fight, so nobody dies on
    his daily way. Nobody of the party: they come where the player went.
  - The owner's side does not: the owner (`XOWN`), whoever is of that
    faction, or shares one with that person. *A reading.*
  - One that is hidden (its enable parent is off) waits.
- **The explosion** hurts everybody within its radius once (at most 16 people), armour counted, less
  in equal steps to the edge (*a reading*), and credits nobody. In a fight the
  engine throws a script's explosion picture away; the damage is done.
- **Taking it up** is the hand on it. Whoever does has a plain one, without
  the program, that lies with others of its kind; the player gets
  `iMineDisarmExperience`. No skill is asked: the records name none.
- **Limits.** A mine whose time runs when the player leaves the map lies
  there unharmed when he comes back. One shot at does not go off, nor does
  one beside another's explosion. Nobody lays one (a patch of its own).
- Tests: `crates/transpile/tests/mines.rs`,
  `a_laid_mine_is_the_weapon_it_is_taken_up_as`.
### 14.138 Ground a map's window cuts off has an entrance of its own (2026-12-25, `fix129`, `layer-91`)

- **The fault.** An exterior map is a window of its worldspace. A cave's mouth
  may lie on ground that the source joins to the rest only by a way round
  outside the window. On the map that is an island: the cave's door leads onto
  it and back, and nobody ever comes to either. In Bitter Springs this shut
  the cave with Oscar Velasco and the ground before it, at Lucky Jim's mine
  Bootjack Cavern.
- **Cut-off ground** (`map_builder::cut_off`, once every exit of the layer
  stands). It is on an exterior map; it holds the exit of one door into an
  interior of the layer and no other exit (door, stair, seam, world map); no
  way leads onto it but that door's way back; and no start reaches it or what
  lies behind the door. The starts are the landings of the world map (14.57),
  every exterior's own entrance, the entrance of the map the game begins on,
  every place a script's `player.MoveTo` names (5 steps round it) and all
  ground with an exit to the world map. From there the exits of the whole
  layer are followed.
- **The way round** (`mojave_convert::layer::beyond`). The source's navmesh is
  followed from under the ground, over the links its triangles have, into the
  meshes of the next cells.
  - Joined inside the window to reached ground of the map: no entrance. A
    slope (14.125 opens those it may) or a thing shuts it there.
  - Joined outside it to reached ground of any map of the worldspace: an
    entrance.
  - Only past something that closes a way (14.82: what scripts take away, put
    there or play) or past a locked door: no entrance, the thing is named.
- **The door is open.** One with a lock (on either side), with a script of its
  own or hidden at the start gets no entrance: that would pass it by. Nor does
  ground that holds more than the door, a thing or a person: it would be lost
  (people from beyond the window, 14.96, do not count: they are put only where
  somebody arrives).
  The report names the reason.
- **The entrance.** It puts the player behind the door, where the door itself
  does, not on the ground: such ground lies at the edge of its map, beyond the
  view border (both grounds of the two games do), and there the engine lets no
  map be entered. It stands behind the area's other entrances and bears the
  name of the map behind the door.
- **When it shows.** In the source he finds such a door by walking the country
  round it. So the entrance is not known at first; the discovery program
  (14.4) shows it (`metarule3` 104) once he has been on the exterior map the
  ground lies on. `world-areas.json` names that map (`found_on` of the
  entrance); a scenario may then take it, and fails where it is not shown yet.
- **The way out.** The door that led out onto the ground leads to the world
  map, never onto the ground. One that leads to other, reached ground stays as
  it is.
- **None** in an area with a town picture of its own (it has no place for
  one), nor past the most entrances an area takes.
- **Interiors whose doors stand on no map** (`world::partition`). Such an
  interior is an entrance of its area. An area whose marker stands on another
  area's map lost them: it was given that map as its one entrance. Now that
  map stays the first, where the marker is, and the area's own such interiors
  stand behind it. Seven came back: in Fallout 3 the Robot Repair Center (the
  forge of `MS02`), the Mirelurk Nesting Hole, Willy's Grocer and the Talon
  Company Camp; in New Vegas the West Pump Station, Isaac's House and the
  Ranch House at the Whittaker farm. With only locked doors to the outside
  there is no entrance, as before: it would pass the lock.
- `map-report.md`, "World areas": `entrances for ground a window cuts off`,
  the count, and one line for every such ground with its entrance or why it
  has none. `world-areas.json` lists the entrance with the others.
- The window is not moved, and without such ground nothing changes.
- Tests: `crates/map-builder/src/cut_off.rs`,
  `crates/mojave-convert/src/layer/beyond.rs`.

### 14.140 A door that is not there takes its exit along (2026-12-25, `fix131`, `layer-93`)

- **Observed.** A teleport door that starts disabled got no exit grids. When a
  script showed it later it stood there and led nowhere: the three doors of
  Tenpenny Tower that `MS12` opens, Vault 101 at the start of `MS16`, the
  tents at Lincoln's Memorial, the hangar at Nellis, Ranger Station Charlie
  after its fall. And a door a script hides kept its exit: the player walked
  through a door that was gone.
- **In the source** a disabled door cannot be activated. Its partner is not
  asked: a door that is there leads through, whether or not the one it leads
  to is there, and he who went finds no door behind him.
- **The map stage** (`map_builder`). A hidden door that leads to another map
  of the layer is linked as any other. The doors that are there choose their
  hexes first. No patch is painted before it. Persons do not leave by it
  (`SimSlice::exits`).
- **Which doors park** (`Gate::by_presence`, the grids and the hex of 14.76 and
  14.124, no mechanism of its own): teleport doors with exit grids that start
  hidden, or that a script can hide by themselves or by an enable group. The
  grids stand in front of the door while every group shows it, else on the
  parking hex: at every map entry, and at once when a script switches the
  group on the door's map, in a fight too. Hidden again it parks them again.
  One that starts hidden and that nothing can show never leads through
  (`always`).
- **Each side for itself.** Only the door's own state counts, as in the
  source. The build names every door that is there while its way back is hidden
  at the start, and says whether another way out is open where it leads
  (`map-report.md`, notes of the map).
- **A script's own way** stays as it was: `Activate` on such a door for the
  player fetches the grids first and takes him through; a `MoveTo` asks no
  door. A door with a script of its own (14.124) keeps its grids parked for
  good; the step in front of it is no hand on it while it is hidden.
- **Two like doors on one hex.** Such doors often take turns in one place, with
  one picture. A script finds an object by hex and PID, and prototypes go by
  picture: the map's program took the two for one, and their shared program
  (the balcony at Tenpenny Tower) always led through the first one's exit. A
  hidden door on the hex of a door of its picture now has a prototype of its
  own, made after all other pictures' (three such places in Fallout 3, seven in
  New Vegas), and a program that runs both also asks for the PID
  (`Spot::pid`). Like things that are no doors, and like doors none of which is
  hidden, still share a PID.
- Tests: `script_doors.rs`, `a_door_that_is_not_there_leads_nowhere`,
  `nobody_lays_a_hand_on_a_hidden_door`,
  `like_doors_on_one_hex_lead_each_its_own_way`; `map-builder/tests/layers.rs`,
  `a_door_hidden_at_the_start_is_linked_too`,
  `a_hidden_door_in_the_place_of_a_like_one_has_its_own_prototype`.

### 14.145 A person sent to somebody goes to where that one is (2026-12-25, `fix136`)

- **The fault.** A script can add a package that names no place, only a
  target: "talk to him". The copies of 7.6 were made for the places packages
  name, so a person sent to somebody on another map never got there. The
  program was right already: such a conversation belongs on the target's maps.
- **The rule.** A package a script adds by name (`AddScriptPackage`), without
  a location of its own (none, or "near where he stands") and with a placed
  reference as its target, counts as naming the place where the source has
  that reference: one map, never those of the target's own copies.
- **Only who stays.** Nobody is sent after a target that goes about: one some
  script moves by name (`MoveTo`, wherever to), or one of whose own packages
  leads to another map. Such a target is a companion or a traveller. Where it
  is placed says nothing about where it is met.
- **Counted** (world n44): New Vegas has two such pairs on different maps, of
  which one is served (Captain Parker, sent to arrest Keith) and one is not
  (Jean-Baptiste, sent to Cass, whom the player brings along); Fallout 3 none.
- **Limits.** He is shown beside the target, not at the door he would come in
  by. Packages an actor has in the data are not read this way.
- **Played** (scene test, the proof against Keith set by hand). Parker comes
  to Keith's room and speaks the arrest there (the source's counter reaches
  its 4); then he is back at the camp and no longer in the room. Keith's end
  is not reached until `fix144` (14.153): the last package is a harmless
  shot at him, his own script waits to be hit by Parker (`OnHit`), and a
  scripted shot runs no such block yet. With both proofs found, lines of the
  arrest come twice (the limit of 14.139 for this quest).

### 14.149 A trigger volume loads with its map (2026-12-25, `fix140`)

- **Observed.** The `OnLoad` blocks of a trigger volume's script were dropped.
  What they set up was missing: at Hoover Dam the panel and the console could be
  used before their time; the vertibirds' timers stood at 0, so everything a
  landing does came at once; Hidden Valley's door was not locked behind the
  player; New Vegas' faction squads had no marks to appear at. 24 scripts have
  such blocks, 12 in each game.
- **In the source** `OnLoad` runs each time the reference is loaded, and "once"
  is the script's own guard (the Dam's has one). That it also runs after a
  loaded game, and when a disabled volume is enabled where the player is, is a
  reading, not proved.
- **The rule.** They run where an object's and an actor's do, in
  `map_enter_p_proc`, before the volume looks for anybody and before its
  `GameMode`: whoever stands in it at his arrival finds it set up. The engine
  runs that procedure at every load of a map, so after a loaded game too. A
  volume a script can switch keeps whether its blocks have run since it came up:
  hidden it runs none; switched on while its map is there, it runs them in the
  map update that comes with the switch, once for each time.
- A volume whose script has nothing but `OnLoad` gets a program too.
- Test: `triggers.rs`, `a_volume_loads_with_its_map`.

### 14.150 The hero's sex, and commands nobody converts (2026-12-25, `fix141`)

- **The fault.** At birth (Fallout 3, `CG00SCRIPT`) a message box asks for the
  hero's sex, and its answer runs `player.SexChange`. No table knew the
  command: whoever chose a girl stayed a boy, and everybody spoke to a boy.
  New Vegas has the same box in `VCG01SCRIPT`, at stage 17 of `VCG01`, but
  nothing in the source sets that stage: there the sex comes from the editor
  alone, and only the figure below was wrong.
- **The command.** `player.SexChange [Male|Female]` sets the player's stat 34
  on the character sheet, which `GetIsSex` and `GetPCIsSex` read; without a
  name it turns to the other sex. The engine's word adds to a
  base value, so the difference is added. The second argument (the face starts
  afresh) has no counterpart. The engine's character editor opens on the same
  sheet, so it shows the sex chosen, and a change made there wins.
- **The figure.** The engine renews the player's figure for the sex only when
  a character is loaded or when everything the player carries goes to somebody
  else. Its own character editor does not do it either (a wish to
  the engine; then this way round can go). So a change of the
  sex, by the command or in the editor, sets `MF_ACTOR_CHARGEN_FIGURE`, and the
  dispatcher moves everything to a hidden object and back in one run, puts the
  armor on again and clears the mark. No other script runs in between, so no
  item's block sees it. It waits while a fight is on, while a talk is open (the
  dispatcher stands still then) and while a hand holds something: no word says
  which hand is the active one, the only one a script can fill.
- **Nobody else.** `SexChange` of another person is a counted fallback: a
  prototype holds their sex. No script of either game does it.
- **Not silent.** The command had been counted as unknown, but `sim-report.md`
  listed only the eight commonest reasons of a section (twelve in the
  lowering), and it has two calls. Now "Commands and conditions the converter
  does not know" lists every one, with its calls and the quests with objectives
  that use it, the summary gives the totals, and every shortened list ends with
  how many reasons it leaves out.
- **Known limit.** Whoever has something in a hand when the sex changes keeps
  the old figure until both hands are empty, or until a saved game is loaded.
  The source's perks for one sex (Lady Killer, Black Widow) come only from a
  script, never at a level-up (11.11), so nothing asks the sex for them.

- **A door's animation (`fix168`).** The player changes sex at a door back
  into character creation with the `use` of that door still animating: the
  script runs inside it. The renewed figure lasted a few ticks, then the
  animation ended and gave back the figure it had begun with (seen at the
  vault's exit). The figure now waits while `anim_busy(dude_obj)`. The mark
  holds the map's number and 2: on another map the figure is renewed
  whatever the engine answers, so the wait has an end. After a saved game is
  loaded nothing animates. A script that changes what the player wears from
  inside a `use` meets the same behaviour and is not covered.

### 14.146 A gap in raised ground is closed where the source walks over it (2026-12-25, `fix137`)

- **The fault.** Outdoors, navmesh whose three corners all stand more than 160
  units over the terrain is no ground (`navmesh_max_height`): it belongs to
  roofs, rocks and bridges. Where a terrace is built over falling terrain the
  same limit cuts ground the source walks on one level. At the Lincoln
  Memorial Hannibal's people stood on a piece the rest of the map does not
  reach.
- **The rule** (`map_builder::raised::open`, after the slopes of 14.125 and
  before `passages::reconnect`). At most 2 such hexes in a row are opened, on
  the shortest way between two pieces of ground nothing else joins, when the
  lesser piece has 30 hexes or somebody standing on it, and when the source's
  navmesh leads over them from one to the other: over shared edges, no corner
  more than 32 units from the height at which it leaves the first.
- **Never** where something stands, round anything that closes a way
  (`closers::Sides`), or where another left-out triangle lies at another
  height over the same hex. A hex that navmesh within the limit covers is not
  touched either: it is another storey's, or shut for its slope.
- **What stays shut on purpose.** The limit itself stays. Counted by reading on
  `n44` (hexes that would become ground if left-out navmesh on the level of
  the ground beside it were taken up to so many hexes from there; an upper
  bound, and without the maps that could not be fitted):

  | Up to | New Vegas | Fallout 3 |
  |---|---|---|
  | 2 hexes | 118 | 585 |
  | 4 hexes | 1,256 | 2,083 |
  | 8 hexes | 3,753 | 4,258 |
  | no end | 6,607 | 10,634 |

  With no end whole surfaces would open (3,599 hexes on one map). The data
  does not say which of them are roofs.
- Each is named in `map-report.md`: `raised ground A to B: opened [...]`.
- **What it opens.** Of the maps counted, two of Fallout 3 and none of New
  Vegas have such a gap before a piece that qualifies. Built, it opens one hex
  at the Lincoln Memorial (`lincolnm` `18939`): the 867 hexes with Hannibal's
  people join the 145 beside them, and a passage both to the main ground. The
  other piece (`mdpl13po`, 39 hexes) is joined by a slope (14.125) before this
  rule looks. On five Fallout 3 maps that could not be counted (`arefu02`,
  `chevyc02`, `dcstreet`, `ravenr02`, `thegrove`) it opens nothing.
- **Played** (scene tests, an area build with and without the rule): the
  player walks up to Hannibal's people and down again, and without the rule
  stops below; Hannibal, sent up by the package for slavers left at the
  Memorial, climbs and comes back down, and without the rule turns round
  before the gap.
- Tests: `crates/map-builder/tests/raised.rs`.

### 14.154 A reply between two people remembers that it was said (2026-12-25, `fix145`)

- **The fault.** Since 14.139 a talk between two people asks the mark of a line
  said once. A line nobody says to the player had no mark, so it was said again
  each time. Captain Parker arrests Keith, and Keith answers each of his lines:
  he gave the same refusal every time, and his other reply never
  came. The count was right with one proof, the line was wrong.
- **The rule.** A line of such a talk that the source says once, or once a day,
  has its mark, whoever hears it (`conversation::once_marks`): the same global
  as in a talk with the player, or its own. A line without the flag has none.
- **Nobody falls silent because of it.** An answer whose mark is its own gives
  way to the others, and comes again when no other is left (`BeatLine::again`).
  Without that Keith has nothing to say to a third line, the talk ends, and
  Parker never says the line that has him shoot.
- **How many** (`n44`). Four talks, eleven lines, none in a main quest: in
  Fallout 3 Zimmer with Janice Kaplinski and with Anna Holt (`MS08`, four lines
  each) and the slaver with Bumble (one); in New Vegas Parker and Keith (two).
- **The arrest.** With one proof two of Parker's lines hold before his last,
  each of Keith's replies comes once and `ArrestConvo` ends at 4. With both
  proofs four hold: Keith's replies come twice each, 8, as before this fix.
- **Not known.** What the source's engine does when the one spoken to has no
  line left: the records do not say. Here the talk goes on, as it did.
- **Numbers.** The new globals move the ones behind them, as every new global
  does: a saved game belongs to its layer.
- Tests: `a_reply_only_between_two_people_is_said_once_too` (which line is said,
  not how many), `a_reply_comes_again_only_when_no_other_is_left`.

### 14.162 What a script makes: where, whose program, and who it is (2026-12-25, `fix153`)

- **The faults.** `X.PlaceAtMe` and `X.PlaceLeveledActorAtMe` made nothing
  when X is a marker or a trigger volume, which are places and no objects. A
  made person ran the program one row before its own, because
  `create_object_sid` counts the scripts from 1. And `set x to Y.PlaceAtMe`
  made nothing at all for a `ref` variable, and left 0 in it.
- **Where** (`codegen::made`). At a place the thing is made on its hex and
  elevation, while the player is on its map; on another map nothing is made,
  as before. One a variable or a link names has a number, after the slots'
  (`actor_state::places_by_variable`); the procedure `mp_<n>` finds its place,
  map by map. Such a marker is not 0 any more, so `marker != 0` holds, as in
  the source.
- **On a free hex.** A person goes through `critter_attempt_placement`: the
  hex, else one beside it, else the same two, four, six and eight steps off in
  each direction; never where the player or anybody else stands, never in what
  blocks. With none free nobody comes. Which side of a wall is not asked. So
  too at an object: before, a person stood in the one that called.
- **How many.** A count in a variable is read when the call runs, 16 at most (a cut is written to the engine's log);
  before, it was 1 (MQ05's waves ask for as many as fell).
- **Who.** The engine's reference is good only while the map is loaded, so the
  variable keeps a number, in the row of the slots and after them, and the
  exported variable `r<number>` the object. No second kind of number: `==`,
  `!= 0`, a copy, `StartCombat`, `Disable`, `GetDead` are those of a slot.
- **A second one is another one.** The number belongs to the variable. Where
  other variables can take a copy, the variable has one number more for each,
  and a new thing gets one that none of them holds.
- **Leaving the map.** Off its map it reads as nobody, like a named reference.
- **A save and its load.** A made person with a program is told its number by a
  timer event with a negative parameter, keeps it (`locals::SLOT`) and stores
  its object again when its map loads. Its own `OnDeath` runs in any case.
  A thing without a program is nobody after a load.
- **Limits.** Several objects that run one script share the numbers of its
  variables: the newest counts. `PlaceAtMe` with a count keeps the last one.
  In a fight a timer waits for the end of the round: saved in the round the
  thing was made in and loaded, the variable names nobody until that round ends.
- **Clocks in a fight.** `GetSecondsPassed` is game time, and the engine adds
  five seconds a round (SPEC-006 3.7), so a script that counts a wave's time
  goes on counting while the wave is fought.
- **Not here.** Most of the people scripts make stand nowhere in the world and
  have no prototype, so nothing is made: 14.163.
- Tests: `crates/transpile/tests/triggers.rs` (`a_thing_is_made_at_a_place_that_is_no_object`,
  `a_variable_keeps_what_was_made_for_it`, `a_made_person_is_found_again_after_a_load`),
  `runtime_world.rs` (the program).

### 14.163 People only scripts make: figure, prototype and goods (2026-12-25, `fix154`, `layer-99`)

- **The fault.** A PID is made for what stands on a map. Most of the people a
  script makes stand nowhere (MQ05's waves, CG04's roaches, the paladins of the
  dam), so the call had nothing to make, and those who had a PID came with
  empty hands: goods belong to the placed object, not to its prototype.
- **Who** (`mir::made_by_scripts`, from the script texts, no list): the base of
  each `PlaceAtMe` and `PlaceLeveledActorAtMe` whose place is on a map of the
  layer. The place is a named reference; or the running object, its link or who
  activated it, also by a variable the same script sets, where an object of
  the script stands on a map or is itself made by a call that counts.
- **Not these.** Made at the player, who has no place of his own. Made at a
  variable of another script (the encounters' `FFETrigger.marker`), unless the
  base stands somewhere anyway: then only its goods are new. A script nobody
  can run.
- **Its document and its figure.** `extract_world` writes an actor document for
  them, a slice does not. `layer::actor_ids` names them to the critter stage
  (one line, `ids_made_by_scripts`; a merge that changes `actor_ids` keeps it).
- **Its prototype** (`map_builder::Mould`). As for somebody placed, by the
  same rules, on the map of the first reference it is made at (level, encounter
  zone, hostility). Its number comes after everybody's who stands somewhere:
  no other PID moves. A person can be talked to, a creature cannot.
- **Its goods.** The catalogue draws them once, as for a placed one. The index
  of facts lists them (`map-sim.json`, `made`); the program that makes the
  person gives them at once: the weapon in the hand if its figure can hold it,
  the armour worn, the rest carried. A weapon comes loaded, as the engine makes
  it. Whoever finds no free hex gets nothing.
- **Its script and its ways.** A prototype alone stands still: a program was
  written only for a base with a reference on a map. The index says where each
  one is made (`map-sim.json`, `made[].at`), `SimSlice::made` carries it, and
  the module holds such a base as an actor like the others: its script (the
  `OnDeath` that counts MQ05's wave and CG04's roaches), its team, whether it
  is hostile, and its packages, on the maps it is made on. Its own place is
  where it is made (`ActorRun::made_on`): made on another storey than its
  package's place, it is moved there like anybody (14.41), but onto a free
  hex: they come several at once, and two on one hex do not see past each
  other.
- **A marker in a variable is not nobody.** `if marker1 != 0`, `if marker1 ==
  0`, the same with the 0 in front, and `if marker1` asked for an object, which
  a marker is not (14.162 numbers it): CG04's roaches and the encounters of
  Fallout 3 always found "no marker". They ask for the number now, as for a
  trigger volume (14.142), and a marker a script asks about has one. Not
  covered: `X.GetLinkedRef != 0` without a variable (one script of New Vegas,
  `VFactionSquadCodeHolderScript`).
- **All its people or none** (`codegen::made::held_back`). A script that makes
  people at places its variables hold, and one of whose people has no
  prototype, makes nothing there: half an encounter, the animals without who
  fights them, is worse than none. By this rule Fallout 3's random encounters
  stay out until their people have prototypes. Nobody has to lift the rule: it
  asks for the prototypes at each lowering, and with the last one made it holds
  nothing back. The simulation report names each held call, and under
  "Warnings" each script held, with how many of its people are missing.
- **Code.** Making one person (hex, goods) is one procedure for each kind,
  `mk_<n>`, however many calls ask for it.
- **Limits.** All of one base have the same goods. One whose document or figure
  is missing is named in the map report.
- **Made in a fight, they wait for its end.** The engine collects a fight's
  critters when it starts (SPEC-007 3.3): one made later stands by until the
  fight is over and is in the next one. CG04's roaches are made while the guards
  fight, get their opponent and stay on their markers. No stage, objective or
  other script of CG04 asks whether they or the guards died of it, so the escape
  goes on whoever wins. This is a wish to the engine.
- **Seen in the engine** (scene tests on tafttu02, engine f468af9, no played
  run). A hero of level 9 with a plasma rifle: two soldiers die, two come, then
  one; the 45 seconds are up and the wave ends, five dead in 15 rounds. Saved
  with the first two alive and loaded, the count goes on from 0 and the wave
  ends. One who does nothing gets on too. An engine older than its af28f2a shows
  no weapon in a hand a script fills, and such a person cannot shoot.
- Tests: `mir` `made.rs`; `map-builder` `loot.rs`
  (`somebody_only_scripts_make_has_a_prototype_and_a_kit`); `transpile`
  `triggers.rs` (`a_made_person_that_stands_nowhere_comes_with_its_goods`,
  `a_variable_that_holds_a_marker_is_not_empty`,
  `a_script_makes_all_its_people_or_none`), `build.rs`
  (`a_made_person_is_an_actor_of_the_module`).

### 14.151 `abs` (2026-12-25, `fix142`)

- **The fault.** `abs` was an unknown command and read 0. New Vegas writes it 67
  times (the distances of the Sunset Sarsaparilla search, VCG01).
- **The rule.** `abs x` is `x` without its sign, whole or fraction.
- **Not covered.** A parenthesised argument followed by a comparison
  (`abs (a - b) == n`) was read wrongly in a test; no script of either game
  writes it.

### 14.152 Whether a skill is tagged (2026-12-25, `fix143`)

- **The fault.** `IsPlayerTagSkill` was unknown and read 0: Doc Mitchell's lines
  never heard of a tag skill (New Vegas: 23 calls, VCG01 and its test). No
  condition of either game asks it.
- **The rule.** `metarule(40, skill)` (SPEC-017, `METARULE_SKILL_CHECK_TAG`) by
  the engine skill of the source skill:

  | Source | Engine (index) |
  |---|---|
  | Barter | Barter (15) |
  | BigGuns | Big Guns (1) |
  | EnergyWeapons | Energy Weapons (2) |
  | Explosives | Traps (11) |
  | Lockpick | Lockpick (9) |
  | Medicine | Doctor (7) |
  | MeleeWeapons | Melee Weapons (4) |
  | Repair | Repair (13) |
  | Science | Science (12) |
  | SmallGuns, Guns | Small Guns (0) |
  | Sneak | Sneak (8) |
  | Speech | Speech (14) |
  | Survival | Outdoorsman (17) |
  | Unarmed | Unarmed (3) |

- **Not covered.** Setting tag skills (`SetPlayerTagSkill`, the later
  `SetTagSkills` choice): a proposal is with the owner.

### 14.156 The doors back into character creation (2026-12-25, `fix147`)

- **The fault.** Fallout 3's vault exit and Doc Mitchell's door in New Vegas
  offer the creation menus again. The menus found creation done (11.20) and
  did nothing, but New Vegas's offer to rebuild the character still set every
  S.P.E.C.I.A.L. to 5 and removed perks first: a player who took the offer was
  left weaker with nothing to choose.
- **What such a door is.** A script that reads `GetButtonPressed` and opens a
  creation menu (or places S.P.E.C.I.A.L. points) behind a button. No form is
  named; in both games these are the two scripts above.
- **The rule.** A menu behind a button, `SetSPECIALPoints` included, opens the
  character editor although creation is done. A menu that follows by itself
  (New Vegas's tags and traits after the rebuild) stays closed: the editor has
  shown everything. In such a script, writes of the player's S.P.E.C.I.A.L. and
  skills, `RemovePerk`, and `RewardXP` of a remembered amount are dropped.
  Leaving the editor with Esc changes nothing.
- **What differs from the source.** New Vegas sets the level to 1, removes all
  experience and gives it back when the player is done, so that perks and skill points are
  chosen again. Here level, experience, perks and spent points stay; name, sex,
  age, S.P.E.C.I.A.L., tags and traits can be chosen anew. Nobody comes out
  weaker than the source makes them.
- **The editor's own effect.** Done heals to full hit points and puts the
  level-up indicator out.
- **Open, not shown by play.** The values after Esc in the reopened editor, and
  the perk chooser after it (by the engine's code Esc restores the sheet, and a
  pending perk pick and unspent points are not touched). Both need a play with
  the interface on.



### 14.143 Enemies by faction fight each other (2026-12-25, `fix134`)

The engine's people attack the player and answer who strikes them; nobody attacks anybody else unless a script says so. In the source
two people whose factions are enemies fight when they meet. So soldiers and mutants walked past each other, and a mutant beside a
soldier aimed at the player only.

- **Who** (`transpile::enemies`, `find`). Two factions are enemies when the relation of either says so, or when a script sets them so
  while the game runs (`SetEnemy`, `SetAlly` between two factions, kept in a global, so a save keeps it). Membership a script gives or
  takes counts. People who are neutral to each other never begin.
- **Who begins.** Outside a fight, once per run of his own program: his aggression is above 0 now, nothing holds him back, he sees an
  enemy by the engine's own test (`obj_can_see_obj`), and the player sees one of the two or one of the two sees the player. There is no
  distance of ours in it. Any fight on a floor draws the player in however far he is, so without the last condition he would lose turns
  to battles he knows nothing of. Within a fight the same person joins under the same conditions when the engine asks him.
- **Who is held back** neither begins nor joins: a package that says "defensive combat" or "no combat alert" (but see 14.200), a script's restraint, a
  talk of his own that runs, disabled, hidden, dead, on another floor. Struck, he strikes back: that is the engine's own.
- **The player's party** never begins and does not join by this rule: whoever travels with the player leaves the beginning to the player
  and fights as 14.126 has it. Escorts who are not in the party follow the rule like everybody else.
- **Whom he fights.** At his own turn he turns to another enemy, the player among them, when that one is within the engine's perception
  without its field of view and at least 3 hexes nearer than his present opponent, or when he does not see the present one. He turns,
  looks, and only if he then sees the other does he change; otherwise he looks back where he looked. Whoever struck him since his last
  turn stays his opponent. No word of the engine changes an opponent: he is put on his opponent's team and back, in two words that
  follow each other, and the engine then looks for the nearest it perceives.
- **When it ends.** A fight in which the player has neither aimed nor been aimed at ends after his turn when for one whole round nobody
  of it met him (neither the one whose turn it is nor his opponent, as at the beginning), or nobody of it aimed at anybody or moved.
  Whoever began a fight that stood still does not begin it again while the two stand on the hexes they stood on. Aimed at himself, the
  player is in it wherever he stands, but it still ends when it stands still. Once he aims, the fight is his, and he ends it as every
  other; so is one that somebody began by attacking him.
- **Saved within one.** The engine goes on with a saved fight, and enters the map first. So the turn hook notes the game time, and a
  map entered at just that time keeps the fight for one between others; at any other time there is none. The seats and who struck first
  are cleared, since objects have other numbers after a load.
- **Who is there.** No word of the engine lists people. Each faction somebody fights has 8 globals; its members take a seat, and who finds
  none free takes the one of the member farthest from the player when nearer than that one.
- **What the records say, and what is our reading.** Records: the relations, the aggression of a person, the packages' flags as bits, and
  that people are sent into battles no script begins with packages that carry "no warning, no attack" (Hoover Dam's power plants, the
  radio station's plaza); so that flag does not hold back. The school's mutants begin and not Lyons' group: a comment in the script of
  a Fallout 3 quest, stage 71, entry 0. Our reading: that "defensive combat" and "no combat alert" keep somebody from beginning
  (for the second the records speak against it where a script makes its owner very aggressive, 14.200),
  and what the levels of aggression mean (1: attacks enemies); no wording of the editor's was at hand. Our own choices: that the
  player must be met, that who struck last comes first, the 3 hexes, the 8 seats, the end of a standstill, the party's rule.
- **At the dam's power plants** no script and no package orders a fight. A door or a trigger enables a group of each side beside the
  other; enmity and aggression do the rest, and since the troopers' package carries "no combat alert", the legionaries begin.
- **Not here.** Neutrals of the aggressive. An enemy behind a wall who is the nearest hides a farther one for that turn. More than 8
  of a faction near him. Who runs because his chance to hit is too small runs from these enemies too (14.166).
- **Played** on the old play engine. The way to the school, five different courses with a player who shoots: Lyons, Vargas and Reddin
  live and arrive, nobody aims at a comrade; battles without him close after 7 to 11 rounds. Before this rule the group passed the
  mutants without a shot. The dam (`vhd`, 60 people): 15 rounds, no round without a shot. The NCR's way through the power plant: longest
  round 7.0 s. Tranquility Lane: quiet until the soldiers come, then 13 and 11 rounds, and nobody aims at the player. On foot out of a
  fight of others: over within 2 rounds, and none for the next 1,200 ticks.

### 14.127 Who follows somebody is there too (2026-12-25, `fix118`, `layer-92`)

The presence rule (14.38) puts a follower where the one followed is, but only on maps that hold a hidden copy of the follower. The map
stage gave copies for the places of a package and for the moves of scripts; a follow names a person and no place, so Sunny's dog, the
Pride on its last march and a trader's guards stayed behind.

- **The rule** (`mojave_convert::followers`, `add_follower_copies`). On each map where somebody has an object, whoever follows or
  accompanies them gets a hidden copy beside them, if the follow can hold while they are there. The follow package's conditions, hours
  and days, and the failure of every package before it in the follower's list, must have a solution together with one reason for the one
  followed to be there: a package that leads there, with the packages before it failing; their own map while no package leads elsewhere;
  a script's move or package whose stage, or whose line's stages, are known.
- **What the records say of quests.** A stage reached means that stage or a later one. A quest whose lowest stage is set only by a
  stage of one other quest means that stage there. A variable has the values scripts give it, when all are plain numbers. `GetInCell` and
  `GetInWorldspace` of either of the two are answered for the map in question.
- **Undecided gives no copy**, and the map report names the place as `open`: a move by a script whose moment is not known; a stay "where
  they are" of somebody with several maps, or beside somebody who has; conditions of two quests that nothing connects.
- **Chains.** A place somebody gets by this rule is a place for those who follow them.
- **Where the copy stands** (`map_builder::plan::company_apart`). Near the one followed, on the nearest hex that is not next to anybody
  followed and cuts nothing off that one's ground. A critter walks round nobody: with Lyons, Vargas and the Pride on the six hexes round
  Prime the last march stood still (played).
- **Not here.** Escorts (open: Simms on his way to Burke, MS11). Visits at set hours (Staley, Holmes, Lopez, Preston, the Youngs on Sundays): a follow package for less than a day
  gives no copy. A target that several people on the maps share.
- **Never twice.** The copy is hidden until the presence rule shows it. Somebody dead stays where the body lies; one in the player's party
  is the party's own object, whomever a package follows; somebody a script moved is there until a package takes them on; a hidden copy is in no
  cell (14.128).

### 14.158 Crippled limbs mend with a stimpak and with sleep (2026-12-25, `fix149`)

- **Observed.** Nothing but a doctor's script healed a crippled limb. Scene
  tests on both games, a leg and an arm each: one stimpak used, or six hours
  rested on the Pip-Boy, and the limb was as crippled as with neither.
- **The source.** Its help text `HelpHealingLimbs` (both games)
  names three cures: sleep in a bed, a doctor, a stimpak. A stimpak taken in
  general mends limbs a little beside the hit points; one applied to a
  chosen limb in the Pip-Boy mends that limb.
- **Stimpak.** An `ALCH` with an effect whose `MGEF` is of type 34
  (`DATA`, byte 64) mends ONE crippled limb of the critter it is used on,
  whoever uses it: legs, then arms, then eyes. In Fallout 3 that is the
  stimpak, in New Vegas the super stimpak too. It is the item watcher's
  `limb_used` on `HOOK_USEOBJON`, which leaves the return unset, so hit
  points and the item go the engine's way.
- **What is ours.** The layer has no screen to choose a limb, so the use
  mends as the source's applied one does, and the order chooses. How much that is
  has no figure in the records, and this engine knows a limb only as whole
  or crippled, so a share of a limb cannot be shown. The use also gives its
  hit points, which the engine did before.
- **Sleep.** One rest of the player's own on the Pip-Boy mends all his limbs:
  `rested` on `HOOK_RESTTIMER`, when the rest ended by itself and was of an
  hour or more. The source sleeps by whole hours; that an hour is enough is
  our reading, no record says it. Travel, time that scripts let pass, and a
  rest broken off or disturbed do not count. With a member on this hook the
  engine lets Escape stop a rest at its next step (50 ms), not at once.
- **Hardcore** (New Vegas): the layer has no such mode, so what the records
  bind to it is not converted.
- **Not done.** Beds do nothing when used (`fix151`, 14.160). Hit points are
  as before. The doctor's bag: 14.171.

### 14.169 A marker in a variable, and one that scripts move (2026-12-25, `fix160`)

- **The faults.** A marker is a place and no object. Named, it has its hex in
  the program; out of a variable it was asked for as an object, and there is
  none. So `player.GetDistance X` was "far away" for ever, and `Y.MoveTo X` did
  nothing: MS16's scene in the atrium (`AtriumStartMarker`) and MS02's battle
  (`battleRef`) wait for a distance and could not begin.
- **A number for more of them** (`actor_state::places_by_variable`, 14.162). A
  marker has one also when a script measures from it or moves somebody onto it
  through a variable or a link, and when a variable takes its own link
  (`X.GetLinkedRef`), or the chain ended there.
- **`GetDistance`**, on either side: the procedure `mp_<n>` says where the
  marker is, on the map the player is on; elsewhere it is far away. What the
  variable holds and is no marker is measured as an object, as before.
- **`MoveTo`, `MoveToMarker`, `MoveToMarkerWithFade`** (`codegen::travel`): onto
  where `mp_<n>` says the marker is, on the map the player is on. Onto another
  map go the player and whoever has a copy there, marker by marker, as to one
  named. The copies are the map stage's, which follows names only: whoever has
  none on the marker's map stays where he is. Marker by marker for everybody,
  the encounters' quests made `mfquest` three times as large (Fallout 3: 1.1 to
  3.3 MB; so 1.3).
- **A marker that scripts move** (`X.MoveTo Y`, X a marker by its name) and ask
  for by name has a global (`.._PLACE`, `package_bus::at::pack`; 0: where the
  source put it). Making, measuring and moving read it. Moved onto what is
  nowhere here, or hidden, it stays.
- **An offset** (`X.MoveTo Y east north`) of such a marker: the nearest of the
  six directions, and eight hexes at most. The source sends help from far
  away and its compass leads there; here nothing would. A thing made at
  one goes to a free hex beside it when the hex is taken. Which side of a wall
  is not asked.
- **Limits.** An offset of anything else is not read, as before. A marker moved
  out of a variable, or asked for out of one, is the one the source placed. A
  person's packages go to the place the source gave a marker. Whoever is moved
  onto a moved marker is moved on the current map only.
- **Not here.** `FireWeapon` (traps): 14.184. The crate of the NCR's radio, made
  at a marker: 14.185.
- **Not compared.** The list of changed programs was made for Fallout 3 in this
  form, and for New Vegas only in an earlier, larger one.
- Tests: `crates/transpile/tests/triggers.rs` (`a_marker_in_a_variable_has_a_place`,
  `a_marker_a_script_moves_is_there`).

### 14.167 What an item does for the player at hand, and what harms (2026-12-25, `fix158`, `layer-94`)

- **Observed.** A stimpak gave more than twice the hit points in Fallout 3 and
  four times in New Vegas that the source's figure is at
  the table's half (`aid.health_scale`). New Vegas whiskey raised
  Intelligence.
- **Cause.** The effects of a thing to eat or use (`ALCH`, `EFID` and
  `EFIT`) carry conditions (`CTDA`), and effects that exclude each other
  were all added: with a perk and without, in Hardcore and not. And whether
  a value goes up or down was read from words in the effect's name.
- **Conditions.** An effect counts when its conditions hold for a player
  without perks, outside Hardcore, who carries nothing special: HasPerk
  (449), IsHardcore (586) and GetItemCount (47) answer 0, GetIsID (72)
  whether it asks for the player. Conditions joined by "or" are one group. An
  effect that hangs on another function counts as before, and
  `map-report.md` names the function and the items.
- **Harm.** The base effect's own mark (`MGEF` `DATA`, flag 4) lowers the
  value; radiation counts upward, so there it is given. How likely an
  addiction is stands beside the effects (`ENIT`) and is as before.
- **Gaps.** A prototype has one figure for everybody, so who has the perk
  (Fast Metabolism) or the Food Sanitizer gets no more than others. Prices and weights are not touched.

### 14.136 No person's place cuts a floor in two (2026-12-25, `fix127`, `layer-95`, `layer-96`)

- **The fault.** On painted Vault 101 (`vaul15d2`, elevation 0), Paul
  stands on hex `20112` and the Overseer's party seat (a package
  to a booth chair) nudges from blocked `20110` onto hex
  `20111`. Neither hex alone cuts the floor, but together (with the west booth
  seats occupied) they close the only aisle through the diner, parting Butch
  (`19711`) from the player so Butch's party dialogue never opens. On the grey
  world (`n44`), `20110` and `20309` are free so the same list passes.
- **The rule** (`map_builder::classify_ground_cut`, `map_builder::cuts_ground`,
  `map_builder::critters::place`, and `mojave-convert` marker/seat placement).
  On each elevation's walkable ground (off the outer rim), living people and
  the places where a placed living person stays are judged one by one in
  deterministic order against the floor's walkable ground with other people's
  already-placed staying places counted as occupied:
  - A free walkable hex `h` is tested locally first: if all of `h`'s free
    walkable neighbours (`walk::neighbours`) are joined within their own
    immediate rings without `h`, `h` does not cut. Only when they are not
    joined locally is the floor searched (using a reused generation-stamped
    buffer) to split those neighbours into connected components of the
    remaining free walkable ground without `h`.
  - A split **cuts** the floor (`CutVerdict::Cuts`) only when at least two of
    those pieces hold something somebody needs: an exit, an arrival (entrance,
    link/return arrival, or player destination marker), a door or usable
    object (containers, items, and interactive scenery), or another person's
    place; adjacent occupied needed places contribute their free neighbours as
    seeds, and two distinct needed places cut when their reachability masks
    without `h` are disjoint. A split that does not part two needed pieces —
    such as a one-hex nook or a corridor end holding nothing needed — is
    **spared** (`CutVerdict::Spared`) and the place stays put.
  - **Arrivals and exits stay untouched.** `open_arrivals` is unchanged. Moved
    places never land on an exit or arrival hex, and markers scripts send the
    player to (`player_destinations`) are never moved by this rule nor counted
    as occupied places.
  - **Staying places only, one place per person at a time, respecting hours.**
    Unreferenced furniture chairs and patrol points / linked-ref patrol chains
    are left out. Only seats, beds, or spots named by a non-patrol,
    non-follower, non-flee, non-sandbox package (package types other than follow
    `1`, escort `2`, accompany `7`, flee `10`, sandbox `12`, patrol `13`) of a
    placed living person (via `actor_packages` or script `AddScriptPackage`),
    and actor `MoveTo` targets, are judged and counted. An actor whose
    `actor_packages` list reaches an unconditional, unscheduled staying-place
    marker on the same elevation before any non-dialogue current/editor-location
    package is counted at that marker rather than its raw spawn hex. When
    judging a place of person `P`, `P`'s own other places (initial placement,
    other packages, other hours) do not count as occupied; each other person
    contributes at most one place at a time (checking both the earliest and
    most-recently-decided matching place so decided staying places never seal a
    neck together), and where package schedules give known hours (`0..24` and
    duration), places at disjoint hours do not meet. A place whose hours are
    not known counts as always taken, meeting every hour.
  - Dead bodies (`CritterPlacement::dead`) lie flat, block nobody, never cut
    the ground, and are not counted as occupied places.
  - When a person's standing place or seat cuts (`CutVerdict::Cuts`), it moves
    to the nearest free walkable hex (not an exit or arrival) that does not cut
    the ground: for critters in `map-builder`, within the critter's reach by
    squared tile distance to its source point (or ring-by-ring further out when
    `place_every_critter` or on the rim, ties to the lower hex); for staying
    markers in `mojave-convert`, standalone furniture staying places (`FURN`
    with no standing person beside them) are placed first, then furniture
    staying places adjacent to a standing person, then all other markers, using
    shortest hex-step BFS (ties by squared source distance to the reference's
    position, then lower hex). Furniture staying places placed in the earlier
    passes do not take an unclaimed free walkable hex that a later-pass
    relevant marker already stands on directly. If every free candidate hex cuts, the place
    stays on its nearest free hex and is reported as kept on a cut.
- **Report and split delivery.** Three counts — `moved`, `kept`, and `spared`
  (`PlaceCutCounts`) — are recorded per map and elevation and printed in
  `map-report.md`, with each moved and kept place noted. Delivery is split into
  two commits: rescaled maps (`units_per_hex > 70`) first, then default-scale
  maps (`<= 70`) together with `map_builder::critters::place`.
- **Deterministic.** Same input, same output regardless of `--jobs`. No quest,
  map, editor, or form IDs appear in code.
- **Layer version.** `layer-95` for the maps with another scale, `layer-96`
  for all maps and for where people stand.

### 14.161 An `endif` too many (2026-12-25, `fix152`)

- **The fault.** An `elseif` with no open `if` lost its condition and its body
  ALWAYS ran. Ten scripts have one (three in Fallout 3, seven in
  New Vegas); one level down, inside an `else`, two more (Fallout 3
  `DCworld11RobotSCRIPT`, New Vegas `VCG03CampfireTriggerSCRIPT`, and
  one of the ten again). Among them Raven Rock's exterior trigger (its stages ran on by
  themselves) and the door of Paradise Falls.
- **The rule.** Where only blank lines and comments lie between the `endif` that
  closed the last `if` on that level and a stray `elseif` or `else`, that
  `endif` was one too many and the branch continues the block. A branch is
  stray when no `if` is open or the open one has had its `else`. With no such
  block a stray `elseif` starts a new `if`, and a stray `else` runs its body as
  before. `endif`s left over close nothing. The build names each stray branch.
- Why not always a new `if`: the closing `else Activate` of the Paradise Falls
  door would work it a second time.
- **In play (old against new).** Raven Rock's exterior: the wreckage of the
  blown entrance lay there on arrival, and is hidden now. The campfire of the
  tutorial: entered once without powder it was gone, and now completes the
  objective when powder is brought. Paradise Falls' door: for the player
  nothing changes, since he crosses its exit grid, which runs the same script;
  what differs is Sammy's walk through it, by reading, not played.

### 14.159 A topic can say another topic's lines (2026-12-25, `fix150`)

- **The fault.** A New Vegas topic can name lines that stand under another
  topic (`INFC` after a `QSTI`, each mostly with an `INFX`). Nothing read
  them, so a topic with only such lines counted as empty and its answer was
  never offered: Red Lucy greeted a returning visitor and let them only say
  goodbye. `FalloutNV.esm` has 2,625 rows on 1,893 topics, 2,450 of them on
  1,806 topics really borrowed; 2,680 answers in 75 quests could not be given
  at all, 656 of them in the main quest. Fallout 3 has no such row.
- **The rule** (`Records::topic_info_rows`, table `topic_lines`): a topic's
  lines are its own and the ones it borrows, in one list. `INFX` is the
  line's place among the topic's lines of the line's own quest, from 0. Lines
  go in by rising place, so where places are missing between them the order
  counts. One without a place, or before the first (two in the master, -1),
  comes last.
- **How sure.** The place is read from the records, not proven in the source
  game: Arcade's refusal over Caesar stands at 1 of a topic whose own last
  line has no condition, and could never be said behind it; Parker's plain
  answer about Keith stands at 3, behind three with conditions. That -1 means
  last, and that a gap counts for nothing, is our reading.
- **One line.** A borrowed line stays the one line it is: its conditions, its
  quest, its say-once mark, its result script, its goodbye and its voice
  file, whichever topic asks for it. Said through one topic it is said for
  all. One row files a line under a quest that is not the line's; the line's
  own quest decides.
- **The words of the player** are those of the topic that asks, unless the
  line has a prompt. Two answers of one list can lead to the same line; both
  are offered, as the source does.
- **Which order.** A topic's lines, greetings too, are asked quest by quest,
  the higher priority first, and within a quest in the order of the file (add-ons
  by `PNAM`, 14.12), never in the order of the form numbers. one of Mr House's
  greetings has a low number and stands near the end.
- **What a line links back to** (`TCLF`) stays with the topic it stands under.
- **A topic that names its own lines** (175 rows, an older form without
  `INFX`) gains nothing and keeps its order.
- **A line no plugin has** (18 rows) is left out; the topic goes without it,
  and is not offered when it has no other. `sim-report.md` names them all with
  their number.
- **Not only answers.** `HELLO` borrows 223 greetings of 14 groups (Great Khans,
  the Tops, powder gangers and others), so their people call them out in
  passing; three of the slides Cass tells at the end find their lines.
- **Answers move.** An answer that comes back moves the numbers behind it, so
  a play that chooses by number has to be read again.
- **Limits.** Of a topic several plugins write, the last one's rows count. The
  MIR needs records revision 9; an older one has no borrowed lines.
- **Played** (scene tests, each with a control on the programs before the rule):
  Red Lucy's second visit goes from a question about the place to a bet; Mr House
  gives his order for the chip, in the first talk and in the second; Benny can be
  told that he dies, and attacks. Before, House's second talk offered the refusal alone, so his order (terms 2, objective 10 of `VMQHouse1`)
  could not be had while Benny neither fled nor died; who came with the chip
  was served all the same.
- Tests: `a_borrowed_line_stands_at_its_place_in_every_topic_that_names_it`
  (`mir`), `borrowed_lines.rs` (`transpile`).

### 14.166 Who shoots at all (2026-12-25, `fix157`)

The engine asks the hit chance of a critter twice in its turn (SPEC-009 3.12). First with the distance: is it at least what his packet
asks, he shoots. Else without the distance: is that below it too, he runs, for the rest of the fight, and cornered he stands; if not, he
comes nearer. Distance is a gain up to twice his perception in hexes (four points a hex, SPEC-007 3.5), so near by he shoots all the
same; from there on he runs. Each point of the enemy's armour class takes one off. Reckoned on the maps of n44, enemies with firearms who
run from a player at 3, 5 and 10 hexes:

| Runs at 3 / 5 / 10 hexes | armour class 15 | 35 | 45 |
|---|---|---|---|
| Fallout 3 (1,409) | 9, 49, 106 | 104, 111, 444 | 127, 574, 1,126 |
| New Vegas (713) | 9, 12, 35 | 32, 41, 158 | 43, 51, 315 |

The source has no such rule: its people shoot, badly.

- **The rule** (`transpile::aim`, program `mzzzzaim`, one `[[hooks]]` row on `HOOK_TOHIT`, SPEC-024a 3.1, SPEC-024b 6.8). For everybody
  but the player:
  - *without distance* (argument 6 is 0) the answer is at least 80. The engine asks this only to decide whether to run. The packets the
    layer borrows ask less, the coward's more;
  - *with distance* (argument 6 is 1), the chance that is rolled and shown, only the penalty for a weapon too heavy, 20 for each point of
    strength, is given back, and the sum is capped at 95 again. Nothing else changes the roll. Turrets get half of it back (below).
- **Who still runs.** Cowards: friendly people by their packet, enemies, who all share one packet, by the record's confidence 0. The
  nearly dead, the crippled and the blind, by their packets: the engine asks that first. Who finds no way to come nearer.
- **Friendly people** beside the player have the same rule. Sunny, Easy Pete and Dad fired and still fire
  with the same chance; they no longer run from an enemy of armour class 32 and more. Sentinel Lyons misses one point of strength and
  has 20 more. Knight Captain Colvin and Elder Lyons, poor shots, ran from nearly everybody once out of reach and now come nearer.
  Reckoned from prototypes and packets, not played.
- **The player** keeps the engine's chance, less half its penalty for strength (14.204). He is never given the "at least 80".
- **Strength is our reading.** Fallout 3's weapons have no field for it, so its people have no penalty. New Vegas has one (`WEAP` `DNAM`,
  byte 168), which widens the shot a little for each point missed; whether it does so for people other than the player we do not know.
  Both games have one rule here: none for people. The layer's number is the weapon class's in Fallout 3 and the record's in New Vegas (14.168).
- **Turrets pay half the penalty** (`aim::TURRETS_GET_BACK`: 10 of the 20 for each point; 20 is no penalty, 0 all of it). It is a
  question of difficulty, and half is the owner's choice for now (2026-12-25), for both games. A turret is a creature of the source's kind
  "robot" that cannot move (14.122), both after its body's template; one immobile robot that is none, a broken sentry bot, misses no
  strength. Turrets have very little strength and guns that ask much more, a large loss at the full penalty. Reckoned, a Mark I turret of
  Fallout 3 at 5 hexes, hits of 100 shots, beside a raider:

  | Armour class | full penalty | half | none | raider |
  |---|---|---|---|---|
  | 15 | 15 | 55 | 95 | 47 |
  | 35 | 0 | 35 | 75 | 27 |
  | 45 | 0 | 25 | 65 | 17 |

  Half is a little above the raider, as the source has it: there a turret of the lowest mark has more combat skill than a raider and a gun
  that spreads like an assault rifle. The 95 comes from perception 10, which this engine counts as a gain over distance and the source
  does not.
- **Where the turrets are.** Fallout 3's main quest crosses three maps with enemy turrets. The four of the Museum of Technology
  (`museumte`, `museum05`, `MQ02`) are switched off by their own script until a terminal wakes them; the one of the Purifier (`ppurit02`,
  `MQ05`) is on. None of the two such maps of New Vegas (`helios04`, `vault11c`) lies on its main quest.
- **Turrets, played** (scene tests, set up with debug steps, no part of a played run). Hit points the player loses:

  | Scene | full | half | none |
  |---|---|---|---|
  | two turrets (`ntlgua05`), he shoots back, 48 HP, three waits | 0, 0, 0 | 2, 2, 2 | 6, 5, 3 |
  | the Purifier's one, the same player, three waits | 0, 0, 0 | 2, 0, 0 | 2, 4, 2 |
  | two turrets, he only ends his turns, 8 turns, one play | 0 | 9 | 18 |
  | three turrets of `helios04`, he only ends his turns, 84 HP, one play | 46 in 12 turns | 69 in 12 turns | dead in the 6th |
  | the same place and 84 HP, he shoots back with a varmint rifle, one play | not played | 34, two shot in 10 rounds | not played |

  He wears leather armour, and shoots in the engine's own turns, called shots among them, in the first two rows with a hunting rifle; all
  eighteen of those fights differ and are won in one to four rounds. The turrets of Helios fired in nearly every turn at the full penalty too;
  the third of them stands a storey higher and took no part while he shot back.
  These scenes were played with the program patched by hand to the value named. The tool's own was compared with that copy in the VM: every
  turret of both layers (6 and 10 prototypes), every weapon, strength 1 to 10, both questions, 3.3 million answers, none differs; for
  everybody else it equals, in samples, the program without a penalty.
- **People, played** (the same kind of scenes; hook muted, then live). A raiders' leader at 3 hexes: no shot in 8 turns, then 6 in 6. At
  13 hexes: he runs, then he comes nearer and fires 4 times. A super mutant of the Purifier at armour class 45: none in 8 turns, then 6 in
  8. Two super mutants before Galaxy News Radio: none in 10 turns, both running; then both walk up to him and fire 7 times in 10. A
  coward takes the same course to the hex and shot either way. Nobody was met who came near and never shot.
- **Limit.** Whoever has less than his packet asks even beside his enemy still does not shoot: he comes near. Reckoned at armour class 45:
  14 armed enemies in Fallout 3, 11 in New Vegas; at 35 one and none. They are as weak in the source, most with very little skill. In Fallout 3 all
  stand on the main quest: ten soldiers in Raven Rock (`ravenr05`), three before it (`ravenroc`), one at the Purifier (`irradiat`). In New
  Vegas seven are of the Brotherhood in Hidden Valley (`hidden03`, `hidden04`), three its scouts outside, one the convicts' leader in the
  Bison Steve hotel (`bisons02`), who also has a cleaver. (The first counts here took 106 and 19 dead bodies for enemies.)
- **Time.** The same input log replayed without the row and with it, the program running in full but its answer not read, so that both
  take the same course; processor time of the whole run, least of three: Hoover Dam's valley (`vhd`, 20 rounds) 14.9 s without, 14.4 s
  with; `hoover12` (313 rounds) 32.6 s and 31.3 s. The spread between equal runs is as large: no cost found.
- **When it is there.** A layer with weapon prototypes has the program; its script row comes after every other.
- **Tests** (`crates/transpile/tests/aim.rs`): nobody runs for a low chance; the rolled chance is the engine's; the penalty is given back
  and never above the cap; a coward runs; a turret pays half; the answer is short. Who is a turret:
  `tests/immobile.rs`.

### 14.168 The strength a New Vegas weapon asks (2026-12-25, `fix159`, `layer-102`)

- **The fault.** Every weapon asked the strength of its class (`min_strength` in the rebalance table). New Vegas names one for each weapon
  (`WEAP` `DNAM`, 4 bytes at 168; Fallout 3's block ends at 136 bytes and has none). Of 206 weapons with a prototype 16 were right, 111
  asked too much and 75 too little: so did the varmint rifle and the anti-materiel rifle, one each way.
- **The rule.** A weapon asks what its record names, at most 10 (`WeaponCombat::strength`, `SourceWeapon::strength`). Where the block is
  too short or says 0, it asks its class's, as before.
- **Why 0 is "not given".** Of the 36 with 0 nearly all are built into a creature (turrets, robots, geckos, ants) or are props (a camera,
  binoculars, a broken gun). All turret guns are among them: read as "asks nothing", they would lose the whole penalty, and the half the
  owner chose for turrets (14.166) would hold in Fallout 3 only.
- **Whom it changes.** The player, 10 points of hit chance for each point missed (14.204; the engine's number is 20). The source only
  widens the shot a little. Other people pay none (14.166), and turrets pay as before.
- **Tests.** `fnv-esm/tests/fallout3.rs` (the field in both lengths of the block), `mojave-convert/tests/mini_mart.rs` (a rifle by its
  record, a pistol by its class, in the finished prototypes).

### 14.171 The doctor's bag, and what else restores limbs (2026-12-25, `fix162`)

- **Observed.** New Vegas's doctor's bag was used up and mended nothing
  (scene test: a leg and an arm). So were the Medical Supplies and Hydra.
- **The records.** Outside Hardcore the bag has one effect that holds, of
  type 1: its script restores the condition of every body part in full when
  the effect begins. The Medical Supplies have the same. Hydra's effect is of
  type 35, over a time, bound to no condition. The
  bag's own effects of type 35 are for Hardcore alone.
- **The rule** (`source::load::load_limb_aids`, `item_events::limb_uses`). By
  the effects that hold for the player at hand (14.167, one reader for both:
  `transpile::effects`): a type 35 mends every limb; a script mends the body
  parts that its `ScriptEffectStart` restores by 100 or more, on the one it
  works on and outside any `if`. No item is named. `limb_used` (14.158) does
  it on `HOOK_USEOBJON`, on whom the item is used, at once.
- **Kept when all is whole.** An item that does nothing else is not used up
  when its target has none of those limbs crippled (return 0). This is our
  rule; what the source does was not looked up. An item that does more, as
  the stimpak does, is used as before.
- **`ResetHealth` mends the eyes too** (mask 0x7C, before 0x3C). A comment in the source's own
  script says that the word heals the player and the limbs
  (`WellRestedMessageEffectSCRIPT`), and the head's condition is one of the
  limbs that the bag's script lists.
- **What differs.** Hydra mends at once, not over a while. An item kept says
  nothing. The torso has no crippled state here.

### 14.172 What gives something when it is used (2026-12-25, `fix163`)

- **Observed.** By our build, a Nuka-Cola and a Sunset Sarsaparilla left no
  cap, and the NCR Emergency Radio, which a player keeps for the whole game,
  was gone after its first use without having called anybody: the scripts of
  used items' effects ran nowhere.
- **The records.** Such an item is an `ALCH` with an effect of type 1; when
  the effect begins, its script calls `AddItem`: a cap, for the sarsaparilla
  now and then a star cap, for the radio the radio itself, after the
  variable that its quest reads.
- **The rule** (`build::items::use_gift`, `item_events::gift_blocks`). An
  effect that holds for the player at hand (14.167), whose script gives
  something in `ScriptEffectStart` and has no variables of its own: that
  block runs whole when the player uses the item on himself, before the
  engine's own use. `AddItem` on nobody named is the player's. No item is
  named. It is the item watcher's `gv_<k>`, called by `limb_used` on
  `HOOK_USEOBJON` (14.158).
- **What gives itself back** and does nothing else is not used up (return 0)
  and not given anew: the same for the player, and no item joins the pile
  that the engine is about to take one from.
- **Not here.** Others who use such an item, or the player who uses it on
  somebody, get nothing. Scripts of effects that give nothing, and the
  `ScriptEffectUpdate` and `ScriptEffectFinish` blocks, still run nowhere
  (`fix155`, 14.164).

### 14.95 People a script fetches from a room without a map (2026-12-25, `fix86`)

- **The fault.** The source keeps people it needs later in holding rooms, and
  brings them with `MoveTo`. The world builds no map of such a room (it has no
  navmesh), and a world's extract read only rooms that become maps, so there was
  nobody to bring: the pit fighters, the men who stop Orris, the soldiers of the
  Kings' fight, the squads sent after the player. The step of 7.6 for people
  "whose own cell no map builds" looks at such rooms too; in a world it had none
  to look at and has never made a copy.
- **What is read** (`mir::WorldWindows::people`): of each interior cell the plan
  lists as not built, its persistent people, with their figure, goods, packages
  and scripts; no furniture, no floor, and nothing of a cell without any. Its
  entry in the manifest has depth 0.
- **Who gets a copy** (`mojave_convert::fetched`, read from the script texts): a
  persistent person or creature whose own place is on no map, and whom some
  `MoveTo` brings to a reference on one. The mover may be named, be a linked
  reference, or be held in a variable of the script or of a quest; the target is
  named or linked.
- **The copy** is the hidden one of 7.6, one for each map he is brought to, at
  the reference he is brought to: one person, with one dead mark (14.30). None
  for who is dead in the data, or starts switched off and is switched on by
  nothing.
- **The move** is the presence move of 7.6, also when he is brought to one map
  only, and also through a variable: a choice over those it can hold (14.42).
- **A package command through a variable** (`x.AddScriptPackage p`, `x.evp`,
  `x.ResetAI`, with `x` set to a linked reference or to the script's own object)
  now counts as said to everybody the variable can hold, for the pit's fighters
  are called so. Such a person's current package gets its global (7.6), and a
  package given so is a slot of his run. In Fallout 3 this reaches eleven people
  (vendors, caged deathclaws, Jabsco, a surgeon) although nobody there is fetched
  from a place without a map. `GetActionRef` still names nobody.
- **Sent back.** A move to a reference on no map, of someone whose own place is
  on none, hides him everywhere until the next move (`at::NOWHERE`). Someone
  whose own place is built stays where he is, as before (gap M).
- **In `map-report.md`**: each copy with the map and the script that brings it.
  Whom the scripts move is counted from the plugin records, not from the
  extract: people they fetch whom the extract did not read are a warning of the
  build.
- **Who the copy is of.** `map-placements.json` describes a copy as its
  original's twin. Of a person whose own cell no map builds there is no original
  in the index, so the base, its kind and the names come from the records
  (`placements::name_the_homeless`). A copy without a base runs its person's
  program and never learns whom it stands for: the first play of a pit fight
  found the fighters called out, and still hidden.
- **A copy nothing could show is a build error** (`package_bus::lost_copies`):
  every hidden copy with no base in the index, with a base that has no program,
  with several people of its base and no slot, or on one hex with another of its
  base is named in `sim-report.md` with person, map, hex and reason, and the
  stage fails.
- **Limits.** Who is only called to the player, or to a place a variable holds,
  gets no copy; the report counts them. So do the random encounters of Fallout 3,
  whose people stand in a worldspace of their own (14.103).

### 14.173 An enemy who guards the player is not on his side (2026-12-25, `fix164`)

- **The fault.** Who guards the player by a package has his team while the package runs (14.116). In New Vegas such packages also
  belong to his enemies: at the dam the Legion's men and the Great Khans wait for him by them. They stood on his team, and still shot
  at him; whoever stands by him took them for his own.
- **The rule.** Nobody who is his enemy has his team. Enemy is what the source says of two factions: the record (`XNAM` 1, of either
  side), or what a script made of them since (`SetEnemy`, `SetAlly`), for any faction the guard is in now, and for the player's own
  faction and those a script put him in (14.126). Aggression does not matter. It is asked whenever the guard would take the team, that
  is at each tick, and in a fight at each of the guard's turns: who becomes an enemy later has its own team again at once.
- **By data.** Nine guard packages of New Vegas mean the player and stay with him; seven of them can be an enemy's. Scripts decide it:
  `VHDIndependentBattle`, `VHDHouseBattle`, `vHDBattleController` make him the Legion's enemy, `VHDLegionBattle` its friend, and then the
  same men are rightly on his side. In Fallout 3 four packages guard a person, none of them an enemy: nothing changes there.
- **Limit.** Only who guards the player is asked. That a guard and another person it guards become enemies occurs in neither game.
- Test: `an_enemy_who_guards_him_keeps_his_own_team` (`tests/helpers.rs`).

### 14.190 "Very aggressive" by a script spares a friend (2026-12-25, `fix182`)

- **The fault.** By the records, aggression 2 ("very aggressive") attacks enemies and strangers, but no friend or ally (spec 7.5). When a
  script set the aggression, 2 attacked everybody. In Fallout 3 `MQ11EndGateSCRIPT` makes Liberty Prime very aggressive at the last gate:
  in the converted game he then shot the player, whose friend he is (`BrotherhoodMQ11Faction`), dead at a blow (played).
- **The rule.** At aggression 2 set by a script, whoever has a faction that is the player's friend or ally now, and none that is his
  enemy, does not attack him on sight. "Now" is 14.126's: the records, what scripts made of them, and the factions a script put the player
  in. At 3 ("frenzied") it attacks everybody, as before; a blow, or a script's `StartCombat`, is another matter.
- **Who.** Fallout 3 sets the aggression in 95 places, 23 of them to 2; New Vegas in 58, 19 of them to 2. The rule changes one of Fallout
  3's, Prime's, the only one in a main quest, and nine of New Vegas': eight for the Fiends of Vault 3, whom a deal makes the player's
  allies, and one for a young nightstalker with the perk that befriends animals. Reilly's Rangers are friends by record, but the same
  script makes them enemies first. All others are nobody's friend.
- **Played**, 8 landings at the memorial on the new play engine: Prime at 2 beside the player aims at him in none; before, he killed him.
  On the road (4), a soldier of the Enclave shoots at the player, and Prime, at 2, fires at the Enclave. Shot at by the player (4),
  he shoots back and kills him. No attack was refused.
- **Not here.** Prime begins no fight with the Enclave himself: eleven of his twelve packages carry "no combat alert", which by our
  reading in 14.143 keeps somebody from beginning. That a script makes him very aggressive for his last stand speaks against that reading.
- Test: `very_aggressive_spares_a_friend` (`tests/runtime_factions.rs`).

### 14.175 Drugs that make the player hit harder (2026-12-25, `fix166`)

- **Observed.** Psycho, Slasher and Yao Guai meat gave no damage in our
  build: their effect is a script, and the scripts of effects run nowhere
  (`fix155`, 14.164).
- **The records.** The effect's script lends the player a perk when the
  effect begins (`AddPerk` in `ScriptEffectStart`) and takes it away when it
  ends (`RemovePerk` in `ScriptEffectFinish`). The perk has one entry, point
  0 (the damage of a weapon), function 3 (multiply), with no condition of its
  own; Psycho and Slasher lend the same perk, the
  meat a weaker one. The effect's record has the time.
- **The rule** (`source::load::damage_percent`, `item_events::damage_aids`).
  An item with an effect of that shape that holds for the player at hand
  (14.167); factor and time come from the records, no item is named. When the
  player uses it on himself, `pw_<k>` (called by `limb_used`, 14.158) keeps
  the end of the time in the perk's global; the time is the prototype's, by
  the table's `aid.minutes_per_second`.
- **The hit.** `aided_hit` on `HOOK_COMBATDAMAGE`: for a hit by the player,
  the damage to the target times the factor of each perk whose time is not
  over, rounded to the nearest once. Another dose of the same perk lasts
  longer and does not add up; two perks multiply.
- **The last writer wins on this hook** (SPEC-024b section 6.5), for each
  return by itself, and only returns reach the engine. So the three work in
  one procedure, and nothing else may write return 0 (the damage) beside it:
  a second writer would replace this one's figure. What changes the damage
  later belongs into `aided_hit`; a member of another program that must do it
  reads argument 2 and writes argument 2 and return 0, as this one does. The
  other two members leave both alone: that of 14.122 writes return 4, that of
  14.126 none.
- **What differs.** The factor works on what is left after armour; the source
  raises the weapon's damage before it. Only the player gets it: others who
  use such an item get what its prototype has. A perk lent for good, or one
  that holds for some weapons only, is not read here.

### 14.174 A hidden copy is nowhere near (2026-12-25, `fix165`)

- **What was wrong.** Somebody with presence copies (7.6) has an object on each
  map he can come to; all but one are hidden. `GetDistance` asked whether he is
  shown only on another floor (14.75). On the same floor it measured to the
  hidden copy, so "more than X away" was never true on such a map, and "closer
  than X" was true of somebody who is elsewhere. `GetInSameCell` had the same
  fault: a hidden copy counted as being in the player's cell.
- **Rule** (`Gen::object_there`). For `GetDistance`, `GetInSameCell` and
  `IsCurrentFurnitureRef`, a person with presence copies is
  1. in the player's party the party's own object (`party_member_obj`; not for
     a base with several placed references);
  2. else the object of this map, when it is shown;
  3. else, on his own map while he is switched off, that object: the source
     measures to a disabled reference where it stands (who has copies alone
     is at home on no map);
  4. else no object: far away (1,000,000), not in the cell, not on the seat.
- It holds for a person named in the script, linked, or held in a variable
  that is saved. A variable of one procedure holds the object itself, as before.
- **Himself too.** A person's packages and scripts ask how far he is from
  something. In the program of a hidden copy he is not there (4.). Before, the
  copy answered for him: Red's package home asks whether she is already near Big
  Town, her copy there said yes, and the end of the package told the quest
  she had arrived (`MS01` 80) at the player's first visit, while she still sat
  in her cell.
- **People without copies** are as before, switched off or not, and so are
  things.
- **Asked already before**: `GetDetected`, `StartCombat` and `GetInCell` of a
  named person leave a hidden copy out; `GetDead` and `GetDisabled` read the
  person's own state, not the object; `IsInCombat` is the fight's state.
- `GetInCell` and `GetInWorldspace` of oneself: 14.181.
- Tests: `a_hidden_copy_is_far_from_everybody`,
  `a_hidden_copy_is_not_near_its_own_goal` (`presence.rs`).

### 14.177 Nobody is sent to stand on an exit (2026-12-25, `fix169`)

- **The fault.** The hero leaves a map by stepping onto an exit grid, and the
  engine lets nobody onto a taken hex. In Freeside one of the King's men leans
  beside the school's door all day; his marker lies on hex 1817, one
  of the door's two exit hexes. Since 14.110 the exit keeps only the hex that is
  on nobody's way, and that was his: nobody could enter the school. 14.110 counts
  people where the source places them, not where a package takes them.
- **The rule** (`transpile::exit_places`). A fixed place a package sends somebody
  to (its anchor, a sandbox hex, a patrol point) that is an exit hex becomes the
  nearest hex on foot, at most 10 steps off, that is no exit, has nothing placed
  on it, and leaves every exit beside it a free hex to step from; one that does
  not part the ground round it goes before one that does. Points of a patrol that
  were apart stay apart, and their order stays.
- **Only the goal moves.** The marker stays where it is for scripts, arrivals and
  distances. A place at a town-map exit by which somebody is to leave (14.30's
  hubs, `Place::exit_to`) stays, and so do the hexes a copy comes and goes by.
- **What an exit is** (`SimSlice::exit_hexes`) is read from the finished maps:
  doors, stairs, seams and town-map exits alike, after 14.110 has moved them.
- **In `sim-report.md`** ("Goals moved off an exit"): every goal moved, with the
  person, map, hex and distance, and those that find no hex and stay.
- **The check.** `cargo run --release -p map-builder --example exits_entered --
  <out>/mods/mojave [<older list>]` asks the engine's movement rule for every
  exit of a finished world. It lists the exits nobody can enter and says whether
  another exit, or the map's entrance, leads to the same piece of ground. It ends
  with 1 when more are shut between two floors than in the older list.
- **Limits.** Who only walks across an exit, follows somebody, or stops there in a
  fight is not looked at. The check sees the map as written: people a package
  takes somewhere are this rule's business, not the check's.

### 14.160 The player sleeps in his own bed (2026-12-25, `fix151`)

- **Observed.** A bed used does nothing in either game. The source's engine
  asks for the hours and mends hit points and limbs; the bed's script only
  adds "Well Rested".
- **Which beds.** A `FURN` reference whose `MNAM` flags have the bit for
  sleeping (0x80000000) and whose owner (`XOWN`) is the player's own base
  record, when it is an object with an `OnActivate` block that calls
  `Activate` (`source::load::load_own_beds`, `ir::Module::beds`). No bed is
  named. In Fallout 3 that is so for the beds of the two homes; the player's
  other own beds have no script and stay a picture, New Vegas has none with
  one. Beds of nobody, of others and rented ones do nothing, as before. The
  owner decided so on 2026-12-25, after a trial with pictures.
- **The question** (`codegen::beds`). No word opens the engine's rest page,
  so the bed asks by a reader in the paper skin (the owner's choice), which
  fills the screen: until healed, until morning, not now. "Until healed"
  takes three hours for each healing rate missing, as the engine reckons
  first on its own page, at least one hour and at most the source's 24;
  morning is 06:00. The screen goes dark, `game_time_advance` lets the time
  pass and what is due happen. A sleep of one hour or more (14.158) makes
  hit points and limbs whole, whatever its length: that is our reading of
  the source, whose records do not say it.
- **Not during a fight:** the bed says so and does not ask (tested, not
  played).
- **Played** as scene tests in the house in Megaton, also in a build with
  pictures, on foot from the ground floor and back; the suite in Tenpenny
  Tower follows the same rule and was not played.
- **More beds need the map stage too:** in a build with pictures, a bed
  without a script that no script or quest names is painted into the ground
  (12.4, "Interaction") and is no object to use.
- **Gap: enemies near.** The source refuses with enemies near; so does the
  engine's own page, by a test no script can ask. A bed lets the player
  sleep next to an enemy who has not begun a fight. The wish is in the
  engine's list.
- **Gap: "Well Rested"** (10 % more experience for a time) is not given.
- **Gap: rented beds.** They belong to a faction or a person until a script
  calls `SetOwnership`, which the converter does not carry out: the bed
  cannot tell that it was paid for.

### 14.170 Unscripted water activators are usable and share the aid drinking rule (2026-12-25, `fix161`, `layer-104`)

- **The fault.** Painted Vault 101 lost `30` unscripted water activators
  (`ACTI` records with a `WNAM` water-type subrecord: `14` toilets, `10` sinks,
  `5` water fountains, `1` water tower valve) because `backdrop_stage::interaction`
  kept `ACTI`s only when scripted or quest/script-named. In logic-only builds,
  `hand_down_usable` kept them on the map, but without a drinking program
  (`flags_ext = 0`, `sid = -1`), so using one did nothing in either target.
- **One shared water predicate.** `backdrop_stage::is_water_activator` checks
  whether a base is an `ACTI` carrying a `WNAM` subrecord; both
  `hand_down_usable` (`layer.rs`) and `backdrop_stage::interaction` call it so
  logic-only and painted builds cannot drift apart.
- **Scriptless builds stay unchanged.** `backdrop_stage::interaction` and
  `prototype_flags` take `sim_on: bool`. Only when scripts are built
  (`sim_on = true`) does an unscripted water activator stay an object and carry
  `ExtendedFlags::USE` (`0x800`). Builds without scripts (such as the Goodsprings
  and Prospector Saloon reference baselines) leave unscripted water activators
  without `USE`, keeping those baselines byte-identical.
- **One drinking program for both targets.** `transpile::effects` shares
  `EFFECT_HARMFUL`, `MAX_HEAL`, `AidEffect`, and `WaterEffect` with
  `catalogue.rs`. For every unscripted `ACTI` (`script IS NULL`),
  `source::load::load_water_sources` follows `ACTI.WNAM` -> `WATR.XNAM` ->
  `SPEL` (`EFID`/`EFIT`/`CTDA`), filtering conditions with `effects::applies`
  (the `14.167` rule: no perks, outside Hardcore, player at hand). Scripted
  water activators keep their own scripts.
- **Scaling and repeated use.** `numbering::object_program_key` gives placed
  unscripted water activators an object program whose `use_p_proc`
  (`codegen::programs::object_program`) runs `emit::rebalance::aid_spec` with
  the table's `aid.health_scale` and `aid.radiation_scale` (`HealthScale::aid_health`
  and `rads`), overrides the default action, heals the user with `critter_heal`,
  and adjusts the player's radiation with `radiation_inc` / `radiation_dec`.
  No one-shot flag is set: every water source can be drunk from repeatedly.
- **Non-water activators.** Unscripted, unnamed `ACTI`s without `WNAM` remain
  painted pictures (the `18` Vault 101 bases with sound or animation controllers
  are not listed here).
- **Layer version.** `LAYER_VERSION = "layer-104"` (number
  assigned on merge). `TRANSPILER_REVISION` moves for the new drinking
  programs.

### 14.176 The inactive: by another's word, in a fight, and at map entry (2026-12-25, `fix167`)

- **The faults.** `X.SetUnconscious` on another actor was dropped (16 places
  in Fallout 3, 5 in New Vegas), so no terminal woke a turret. A creature
  whose script switches it off on its first pass could begin a fight before
  that pass, the attack standing before the `GameMode` blocks in the tick.
  Once in a fight the engine gave it turns whatever its script said.
- **Another's word.** Every placed actor another's code names so (by name,
  link, or what a `ref` variable can hold) has a global,
  `<name>_UNCONSCIOUS`: what was asked (1 sleep, 2 wake) until his own
  program takes it up, on its next tick or at its next turn in a fight;
  from then on 4 while he is switched off and 0 while he is not. Such an
  actor has a program even with nothing else to run.
- **Another's `GetUnconscious`** (a terminal's
  items that wake and put to sleep ask the linked turret) reads that global.
- **The first pass.** Where an actor's own `GameMode` blocks switch him off,
  he takes up no package and begins no attack until those blocks have run
  once.
- **In a fight.** An inactive actor whose turn comes does not take it and
  leaves the fight: `move_to` onto his own hex on another floor and back, the
  engine's rule that a change of floor ends a critter's part in a fight
  (SPEC-005 `0x80B6`). Woken, he may begin again.
- **Not covered.** `GetUnconscious` of an actor whom nobody switches from
  outside still reads 0. A talking activator, an object or the player is not
  switched.

### 14.180 Nobody is sent to stand on a door (2026-12-25, `fix172`)

- **The fault.** A package may name a door as its place: 28 used packages of both games, 19 doors. The person was sent to the door's own
  hex, which no critter can walk onto while the door is shut. At the dam legionaries stood on such a hex and had no turn in the battle.
- **The rule** is 14.177's, with a second reason (`exit_places::Reason::Door`): the goal becomes the nearest hex on foot that is no
  exit, no door, has nothing placed on it and leaves the exits beside it a way.
- **Which side.** Most of these doors lead to another map and have ground on one side only. Of a door between two rooms he gets the
  side he comes from: what he can reach from where he is placed without passing that door, through other doors if need be; if he reaches
  both sides or none, the nearer hex.
- **Not here.** A door he is to leave by is fix135's (14.144); here he only stands before it.
- **In `sim-report.md`** the goals are listed with 14.177's ("a goal on the door's hex").
- Test: `of_a_door_he_stands_on_his_own_side` (`exit_places`).

### 14.181 A hidden copy is not in the cell itself either (2026-12-25, `fix173`)

- **What was wrong.** `GetInCell` and `GetInWorldspace` without a name (or of
  the running object) were answered by the map the program runs on. A hidden
  copy (7.6) runs on every map its actor may come to, so a package for who *is*
  in a place chose itself there and brought the actor along, and a package that
  leads into a place never began, for the copy was "in it already". Packages of
  people with copies ask this 55 times in Fallout 3 and 31 times in New Vegas;
  in 45 and 31 an object of theirs stands in the place asked for.
- **Rule** (`Gen::asks_of_a_copy`). In a program of somebody with presence
  copies the question is first whether the running object is really the actor
  (`Gen::object_there`, 14.174): a hidden copy is in no cell. Else the map
  answers, or the hex on a map of several cells, as before. Of several
  references of one base, those without copies are as before.
- **Who comes in** (`Gen::pick_as_one_who_comes`). Nobody walks between maps
  here, so a copy cannot know by the answer "not there" alone whether its actor
  would be here by now. When the packages are chosen for a hidden copy and one
  of them asks this, the copy asks first as one who is not here. If the package
  found has its place on this map, or leads into a larger place this map is
  part of (its own condition wants the actor outside that place, and it has a
  goal in it: "not in the memorial", over its two cells), then he
  comes in here, and it asks once more as one who is here. That answer counts:
  it says whether he stays. Else the first one counts.
- **The case it is made for**: `MQ05` 20 at the memorial, mutants dead. The
  father's package leads into the memorial; in the entrance hall another one
  stops him to greet the player, and in the rotunda he stays. Anna Holt and
  Garza come in by the same package and stay in the hall, Li and Janice go on.
  With mutants alive all of them wait outside.
  Stage 20 is set on the way there, before the player enters the memorial, not
  in the hall. A test that sets it while the player already stands in the hall
  asks for something else: the quest's script then finds the father not inside
  and moves him out to the shore, where he stays until the player enters that
  map (14.38).
- **Who is moved there** by a script is shown before the packages are chosen
  (`Gen::presence_check` comes first in `map_enter_p_proc`), so a package for
  who is there finds the actor.
- **Not changed.** The player, the action reference and named references
  (14.128). Of a named person at home the answer is still "at home", even when
  the day has taken that one elsewhere.
- **Limits.** A package that leads here while the next one leads away again
  shows nobody; the source has him walk to and fro. A move by a script to
  another map, made while the player is already on the map the packages lead
  to, holds until the player leaves (14.38). Asked for a place on another map
  than the running one, a hidden copy says "not there" also when its actor is
  there. A copy left visible at
  the last visit counts as the actor until its packages are chosen at the entry.
- Tests: `a_hidden_copy_does_not_put_its_own_actor_into_the_cell`,
  `who_walks_into_a_house_is_met_where_the_next_package_says` (`presence.rs`).

### 14.183 Who wanders where they stand (2026-12-25, `fix175`)

- **The fault.** A wander or sandbox package whose place is "near the current
  location" (`PLDT` type 2) had no hexes to choose from: its goal in the program
  was -1, and its people stood for ever. Every `DefaultWander...` package is of
  this type, also those named after the editor location. At ten in the morning it
  is the package of about 200 people and animals placed in Fallout 3 and 40 in New
  Vegas; a caged deathclaw whose cage was opened stayed in it.
- **The current place** is where somebody stands when the package begins (its
  first tick), kept in `L_GOAL`.
- **Whom nothing has moved** stands near their own hex then (within the package's
  radius, on their own elevation). They have hexes the build drew round it, by the
  same procedure as for "near the editor location": open ground, not the rim, not
  an exit (14.177). Like the others they start no walk while the player is within
  ten hexes, so that a click finds them.
- **Whom something moved** (a script, another package, a fight) goes ways of at
  most six hexes in one of the six directions from where the package began, drawn
  while the game runs. On a hex nobody can reach the engine starts no walk, and
  the next draw is another. They are not held by the player's nearness: nobody
  knows whether they stopped in a door.
- **The source's flags hold.** "No wandering" (type flag 0x20) and a radius of 0
  still mean standing where they are.
- **Limits.** The run-time ways know neither the map's exits nor its rim: somebody
  moved there may stand on an exit for one rest of 10 to 30 seconds.
- **Played** (scene tests, n44's maps). The Mall's deathclaw, its cage opened
  and the player away, walks out within 90 seconds; with the cage shut, or with
  the programs from before, it stays on its hex. A sergeant of the Mojave Outpost
  walks about there with nothing set by hand, and stood still before. Not
  played: somebody moved first, for whom the ways are drawn while the game runs.
- **Changed** (n44's inputs): only programs of people with such a package.
- Tests (`presence.rs`):
  `round_where_they_stand_each_of_a_crowd_wanders_round_its_own_place`,
  `who_was_moved_before_wanders_round_where_the_package_found_them`,
  `round_where_they_stand_who_does_not_wander_stands`.

### 14.153 A scripted shot that hits a person runs his `OnHit` (2026-12-25, `fix144`)

- **The fault.** A shot of a package or of `UseWeapon` (14.62) was an animation.
  In the source it hits, and the person's `OnHit` block does the rest: mostly
  it kills him. So Keith was shot at and lived, Kimball's murderers fired at
  nothing, and Boone waited in the dinosaur's mouth, because his record may
  hurt and such a package only stood there.
- **The rule.** A shot at a person whose record or call always hits (`PKW3` flag
  1, the fifth argument of `UseWeapon`) runs his `OnHit` blocks for that
  shooter: a block that names somebody else stays silent, and inside it
  `GetActionRef` and `IsActionRef` give the shooter. It is run in the person's
  own program, by a timer of delay 0, so a death in the block is the common
  one (14.30): once, with the block's own killer, nothing credited to the
  player and no quarrel started.
- **Only a shot that is made.** The shooter stands at his place, plays the
  attack, and the person is there, seen and alive; with the record's "hold fire
  when blocked" the shooter also has to see him.
- **How often.** Once for each shot, once for the burst of an automatic weapon.
- **The end.** The first shot may kill, and nobody shoots at the dead. A package
  that ends then is over at once, whatever is left of its bursts, and its end
  script runs once; else the shooter would stand there for good. While the
  person is away (hidden, on another floor) it waits for him instead.
- **Which may be made.** A package that may hurt is now carried out when the
  person has such a block. He loses no hit points by it: the damage is
  14.155. Any other package that may hurt a person still waits; the `sim`
  report names them in one warning with their number.
- Tests: `a_shot_that_hits_a_person_runs_his_block_for_the_shooter_once_a_shot`,
  `a_shot_that_may_hurt_is_made_only_for_a_block_that_waits_for_it`,
  `nobody_shoots_at_the_dead_or_blind_when_the_record_holds_fire`,
  `a_package_ends_when_the_one_it_shoots_at_is_dead_and_waits_for_one_who_is_away`
  (`breaking.rs`).
- **Played** (scenes, New Vegas): on the dam the sniper's shot kills Kimball and
  the quest goes on with stage 110; with the sniper reported in time the sniper
  and the bomber die and Kimball lives (stage 100). In Novac Boone's shot kills
  Manny Vargas when accused, and a guard beside it still talks to the player. In
  Vault 3 Parker's shot ends Keith's quest (`KeithQuestDone` 2) and Parker goes
  back to his camp. With the older programs Kimball and Vargas live and the
  quest stays at 1.

### 14.211 Who follows another person takes the stairs too (2026-12-25, `fix203`)

- **The fault.** 14.53 puts who follows the player beside him when he is on
  another storey. Who followed, escorted or guarded another person stayed
  below and walked about under that one's hex number (in Taft Tunnel Garza,
  Daniel and Alex, who follow Doctor Li, who follows the player).
- **The rule** (`Gen::follow`, `Gen::beside`). One check for all: the one who
  is followed stands on another storey of the same map, so the actor is put on
  the first free of the six hexes beside that one
  (`critter_attempt_placement`), else on a hex one farther; with none free he
  stays and tries again at his next tick. Never on an exit: nobody passes one
  that is taken (14.177), and beside stairs the free hexes are often exits. All
  that holds for who follows the player too, over stairs and at a map's door.
  Another person must live and be shown; to a dead or an unseen one
  on another storey nobody goes, nor walks under that one's hex number.
- **When.** Only while the package is the one that holds, and only at a
  different storey: on one storey everybody walks, as before. A walk cannot
  take the stairs.
- **Chains and pairs.** A follows B follows the player: all are on the
  player's storey after two turns at most, whoever's turn comes first. Two who
  guard each other meet on the storey of the one whose turn comes second. A
  ring of three could go round for ever; no record of either game has one.
- **Counts** (packages of the records, people placed on a map with walkable
  ground on several storeys together with the one they name): Fallout 3 81
  people with 87 packages on 44 maps, New Vegas 41 with 24 on 26. In 15 cases
  of Fallout 3 the two are placed on different storeys.
- **Limits.** He appears beside the other: there is no walk by the stairs.
  Who walks after somebody can still stop on an exit (14.177). Doors
  between maps are 14.53's and the presence rows', unchanged.
- Tests: `who_follows_another_person_takes_the_stairs_too`,
  `a_chain_of_followers_settles_on_the_players_storey`,
  `a_pair_guarding_each_other_does_not_swap_storeys`,
  `who_takes_the_stairs_stops_on_no_exit`.
- **Room (2026-12-26).** Each place beside somebody took five values of the
  procedure's frame and kept them. One who follows the player and is a copy
  on many maps has such a place on each, and the first whole world with this
  chapter gave one person of New Vegas an empty program (176 values of 160).
  They are given back after each, and after each row of the presence rule.
  Test: `a_follower_on_many_maps_needs_no_more_room`.

### 14.182 Merchants go from town to town (2026-12-25, `fix174`, `layer-107`)

- **The fault.** Fallout 3's four caravan merchants (Crow, Doc Hoff, Lucky
  Harith, Crazy Wolfgang) stood at the town they were placed in for good. The
  source has them walk a ring of eight posts, one patrol package for all four
  (`CaravanTravelPatrol`), and wait a while at each. 14.69 walks a chain
  over several maps only when a script or topic is at one of its points.
- **The rule** (`patrol_rounds::is_round`, one for both stages). A patrol
  package that holds at any time (no condition, no hours, not once only), whose
  chain leads back to its first point, with no script and no topic, one point
  on each of its maps and a wait of 60 seconds or more at every one, is a round
  from town to town. Other closed chains (a guard's beat over the edge of a
  map) are as before. In Fallout 3 that is the four merchants; two people of a
  random encounter (`FFEU10`) have the same ring but stand on no map. In New
  Vegas nobody.
- **Where he is** (`Gen::round_step`). The clock alone says it. Each post has
  its share of the round: its wait, and the straight way to the next post at
  `fMoveBaseSpeed`, both by the source's `TimeScale`. The four go round in some
  days. At the clock's zero each
  comes to the post on the map the source placed him on; a new game begins in the
  morning, so three of the four have gone on by then and only Crow is still at
  his first post. Nothing is saved for it: the presence move `_AT` (7.6) is set
  anew at each map entry.
- **A chosen departure from the source.** The way to the next post counts as
  staying at the last one. The source has them on the road for some four
  fifths of the time, and no map here shows the road; they would mostly be
  nowhere. So a town sees them longer than in the source, and two of them can be at
  one post together.
- **Not before the player's eyes.** The post changes at a map entry only.
  With the player there he stands, however long that takes, also through a rest.
- **Whoever follows** (guards, pack brahmin) is where he is (14.38, 14.127).
  At the first tick after an entry they are there or gone at once, and do not
  walk to a door after somebody who left hours ago.
- **Copies.** A post is a place his package leads to: he has a presence copy on
  each of its maps (`PatrolWays::posts`), and so those who follow him get one
  beside it (14.127). Everybody stands where the copy was placed, off the exits
  (14.177). Without a copy at each post (a layer from before) nothing changes.
  Fallout 3 (area build of the eight towns): twelve people, 12 on each of the
  eight maps, 77 copies more (23 to 100), none on an exit, no new prototype and
  no new art; 80 globals for the four stocks.
- **One stock** (`Gen::stock_step`). A merchant carries his chest (14.33), and
  each copy was made with the same goods. After a talk with him they are
  counted into globals (`_STOCK0` says so, `_STOCK1` on are the kinds of
  `map-placements.json`'s `goods`), and the copy the player meets next is given
  what differs. That is done at the first tick after the entry, or at a talk
  before it: while a saved map loads, the engine makes no object
  (`create_object_sid` returns 0, SPEC-005 `0x80B7`).
- **Dead or switched off** he goes nowhere. While another package holds (he
  waits for a second merchant who is at the post too) the clock does not move
  him.
- **Limits.** The stock is of the kinds he had when the layer was made: what
  the player sells him of another kind stays with the copy that bought it, and
  is there again when he comes back to that post. A theft is not counted. The
  way is the straight one. A game loaded in the middle of a visit counts as an
  entry.
- Tests: `presence.rs` (`a_merchant_and_who_follows_her_are_at_one_post_by_the_clock`,
  `a_merchant_does_not_leave_before_the_players_eyes`,
  `a_merchant_has_one_stock_for_all_the_posts`,
  `a_beat_with_short_waits_hours_or_a_script_is_no_merchants_round`),
  `layer.rs` (`a_merchants_round_asks_for_a_copy_at_each_of_its_posts`).

### 14.200 A script that makes somebody very aggressive outweighs "no combat alert" (2026-12-25, `fix192`)

- **The fault.** Liberty Prime never began a fight (14.190). 11 of his 12 packages carry "no combat alert" (`0x8000000`), and 14.143 reads
  that flag as a reason to hold somebody back.
- **What the source says.** `MQ11EndGateSCRIPT` takes his aggression away when the last gate is reached and makes him very aggressive
  some seconds later, with `MQ11LD` stage 50. The package that stage gives him, `MQ11PrimeToLastStandPatrol`, carries
  the flag like those before it. If the flag kept him from fighting, the script's order would do nothing. So it does not mean "does not
  fight" there. What it means in general no record tells.
- **The rule** (`enemies::Fighter::until_very`). A package that holds its owner back by "no combat alert" alone does so only while the
  aggression a script gave him is below 2. It is asked each time he may begin or join. "Defensive combat" holds as before, and so does
  "no combat alert" for everybody no script makes very aggressive: a 2 of the record itself is no such order.
- **Whom it changes** (records of both games). A script gives aggression 2 or more to 28 people of Fallout 3 and 14 of New Vegas. Of
  those, three in Fallout 3 and one in New Vegas have a package with the flag:
  - Liberty Prime, on the maps of `MQ11` (`irradiat`, `ppmapmar`; also `pentagon`). The only one on a main quest map.
  - Donovan of Reilly's Rangers (`MS18`), whose script makes him the player's enemy; one of 9 packages, a flight. He has record aggression 0.
  - The ant of the encounter `FFER02`, in both games; it stands on no map.
  Radroaches of `CG04` get theirs by a package's script from a target kept in a variable. The layer has no aggression of theirs that a
  script sets, so the rule does not reach them.
- **Played** on the new play engine, with the script's 2 set by hand. On the road (`irradiat`) an eyebot and a soldier of the Enclave come
  while the player stands near: Prime opens the fight in 2 of 4 plays, his first shot destroys the eyebot; in the other 2 the soldier
  shoots first and Prime joins, as he did before by 14.126. Without the rule he opened in 0 of 4, with it and without the script's 2 in
  0 of 2. At the memorial (8 plays) nobody of the Enclave came nearer to him than 100 hexes, and he began nothing. In none of the 14
  plays did he aim at the player.
- Test: `a_script_that_makes_one_very_aggressive_outweighs_no_combat_alert` (`tests/enemies.rs`).

### 14.201 Who goes with another is there before the first turn (2026-12-25, `fix193`)

- **The fault.** At the memorial Lyons and a mutant fight as soon as the player lands. On most landings Lyons' Pride was not there: all or
  some of the four stood hidden until the fight was over, and came then (played, both play engines).
- **Why.** A follower is where the one followed is (14.38). At a map's entry not everybody has judged yet, so he waited for his own first
  turn. The engine gives one critter script a turn in each pass, so with N of them it takes up to N passes, and none in a fight
  (SPEC-006, critter-script cycle step). Whoever's turn had not come when somebody opened a fight waited for its end.
- **The rule.** Every map entry ends with a map update for all scripts, after all of them have run their entry and before any critter has a
  turn (SPEC-006 3.5, steps 8 and 9). There a follower judges, by a selection of his own. He then stands where the map stage put him,
  beside the one he goes with (14.127); before, he came in by the door.
- **Chains.** The Pride goes with Vargas, Vargas with Prime. Who appears or goes in that update and leads somebody asks for one more
  (`mod_request_map_update`), which the engine serves before the next critter has a turn. Each of them judges once more, until nobody
  changes; later updates change nothing, since the first turn ends the entry.
- **Not here.** Somebody who comes to a map while the player is on it, and followers of the player, who come in with him as before.
- **Played** on the new play engine, the player's landing at the memorial in 8 plays with different waits before. Without the rule 6 of 8
  had none of the four when the fight opened; with it all four stood there in 8 of 8. With it the fight took the same course each time
  (one mutant, dead by Lyons in the third round, before it came to the Pride, who stand 23 hexes from it and 27 from the player: farther
  than 14.126 lets anybody help). With the player beside them (6 plays) Vargas, Prime and the four come into the fight on his side; Vargas
  and Prime shoot, the four walk toward the mutant, and it is dead before one of them fires. Not seen: a shot by one of the four.
- Test: `who_goes_with_another_is_there_before_the_first_turn` (`tests/presence.rs`), a chain whose last member judges first, by day and
  by night.

### 14.184 A gun a script fires (2026-12-25, `fix176`)

- **The fault.** `X.FireWeapon W` was dropped: the shotguns behind a trip wire or
  a pressure plate (Fallout 3 26 on the maps, New Vegas 23) and the flames out of
  Raven Rock's walls (9) did nothing.
- **The line** (`mojave-convert::guns`, `LowerFacts::gun_lines`). The gun points
  where its record's turn points on the turned map; one that points more than 45
  degrees up or down hits nobody. The shot starts and goes as 14.229 says, for the
  converted weapon's first range and ends before a wall: four hexes one behind the other without
  ground. Fewer are a table or a crate, and it goes over them; those the gun
  itself hangs in do not count.
- **Who** (`gun_line`). The first living one that is to be seen on that line is
  hit, the player as anybody else. He takes the weapon's own damage, between its
  least and most, of its own kind, armour counted by the engine
  (`LowerFacts::shots`, read from the prototype the map stage wrote).
- **Heard and seen.** The weapon's shot by its sound letter; a plain long gun
  without one has Fallout 2's shotgun letter. A weapon whose damage is an
  explosion shows one where it struck, outside a fight.
- **The gun** is told by its place: a named one, one its variable or its link
  holds, or the running thing. Whether it is loaded or disarmed is the script's
  own matter, and so is what the player takes out of it.
- **Limits.** Nobody is missed: a script's shot has no shooter whose skill could
  count. An explosion hurts only whom it struck, nobody beside. No flash and no
  projectile. The pitching machines (`TrapBaseball`, Fallout 3 12, New Vegas 1),
  the gas grenade and the vertibirds' guns stay silent: their weapons have no
  prototype, and the pitching machine's muzzle lies across its model.
- **Raven Rock's laser wires** (`TrapGasFire01`, 9). The flame comes a moment
  after the step and hits whoever stands on its line then (played: the
  player is hurt on two of its hexes, nothing beside it). The gas cloud the wire
  makes is there, but nothing lights it (14.229), it stays, and it blocks its hex,
  which it does not in the source. At none of the nine places does that close a way.
- Tests: `a_scripts_shot_hits_the_first_in_its_line` (`triggers.rs`),
  `a_shot_ends_at_its_range_or_at_a_wall` (`mojave-convert::guns`).

### 14.185 A container only a script makes (2026-12-25, `fix177`, `layer-125`)

- **The fault.** The NCR's emergency radio (New Vegas) sends a crate of
  supplies: it places a `VEFR01NCRSupplyCacheContainer` at a marker the script
  moves near the player. The base stands on no map, so it had no prototype, the
  call was dropped, and the quest's marker led to nothing. It is the only
  container scripts of either game make (two calls, one base).
- **Which** (`mir::containers_by_scripts`): every `CONT` base a `PlaceAtMe` or
  `PlaceLeveledActorAtMe` names, wherever the call is made: a prototype needs no
  place.
- **Its prototype** (`map_builder::Chest`): name and size from the catalogue, as
  for a placed one; its picture is that of a placed container with the same
  model. None on any map: no prototype, and the map report names it. Its number
  comes after every placed container's: no other number moves.
- **Its contents** are drawn once, like a placed one's, by the same limits
  (`map-sim.json`, `made`), and the program that makes it puts them in at
  once. A second crate holds the same.
- **Its script** runs as a placed container's does (`numbering::made_key`): the
  crate's sets the quest's stage 20 when it is opened.
- **Played** (Primm, an area world, by the radio itself): the menu, stage 10, the crate eight hexes east; it opens
  with one thing in it, stage 20; after a save and its load it stands there with
  what was in it, also with what the player had put in.
- **Not here.** Other things scripts make and no map holds have no prototype
  still: Fallout 3 has 39 calls that make an activator (artillery, falling rocks,
  gas, vertibirds), 20 a seat or a bed for an encounter, 3 a barrel, a car or a
  shell; New Vegas has 10, 0 and 1, and one that makes a `STAT`.
- Tests: `a_container_only_scripts_make_has_a_prototype_and_contents`
  (`map-builder`, `loot.rs`), `a_made_container_has_its_contents_and_its_script`
  (`transpile`, `triggers.rs`).

### 14.187 Who steps on a placed thing (2026-12-25, `fix179`)

- **The fault.** A trigger block (`OnTriggerEnter`, `OnTrigger`,
  `OnTriggerLeave`) had a spatial script only for a volume (spec 5.7). A placed
  thing with a model and such a block, a trip wire, a pressure plate, a bear
  trap, noticed a hand and a shot, never a foot.
- **Two programs, one state.** The thing's own program keeps the script's
  variables and runs the blocks. A spatial script around it
  (`ProgramKey::Tread`, `mzzzzz` and a number, one per placed thing) only sees
  who comes, by the rules of a volume (14.60, 14.83: who counts as in it, each
  block's filter, once per entry), and gives the thing a timed event that says
  which block and by the PID who. So what was disarmed, or has gone off, is so for
  hand, shot and foot alike, and a save keeps it.
- **Who.** Whom the block names: the player, one person, or everybody. Everybody
  is everybody, residents and party too, unlike the mines of 14.112: the script
  itself says what a step does. The thing looks for who stepped among the living
  that are shown, nearest first; if there is none by then, nothing happens.
- **Who passes.** The sources' traps ask three things. Light Step: `HasPerk` of
  whoever stepped reads our flag for the perk (11.11, the player's only),
  which nothing sets. No script of the games gives the perk, and Fallout 2's own
  perk of that name is not asked: so nobody has it. `armed` or `disarmed`: one
  state, above. The traps at Oliver's office let `VHDOliverRangerSniper` and
  `VHDOliverRangerTrapper` pass by `GetIsID`: that is asked by the prototype,
  which those two share with each other and with nobody else.
- **What it costs.** A bear trap's damage is a script's figure in
  the source's scale (14.73), not a weapon's: the rebalance's 0.6 and the explosions'
  scale do not touch it. It takes the share of a hero's health that it takes
  in the source. The `DamageObject` beside it is dropped for a person (14.62), so
  nothing counts twice; its loss to a leg's condition does not cripple and is
  dropped (Fallout 2 knows whole or crippled).
- **By hand.** The engine finds what the pointer is on by the drawn picture; the
  flag that lets people pass plays no part. A hand reaches a trap from beside it.
- **Where** (`LowerFacts::treads`, `mojave-convert::treads`). A thing that does
  not reach the next hex, a bear trap or a plate: its own hex only. A volume's
  box is wider by half a step, and with that the hero who came to disarm a bear
  trap stood in it. Any other: the hexes the model's bounds (`OBND`) cover,
  scaled and turned with the thing and the map, as a volume's box covers them: a
  wire a person walks across is not stepped over. What is thinner than a hex is
  one unbroken row of them (`one_row`), so four of the six beside its middle stay
  free: covering both rows it runs between, a wire went off under whoever came to
  disarm it (seen in play). Where nobody can stand on any of
  these (a desk, a closed door), or a thing has no bounds: its own hex and those
  beside it.
- **Not a bomb nobody can stand on.** One of those last that can break (`DEST`)
  and has a block for the hand (`OnActivate`) notices no step: beside it is where
  one disarms it. Its wire, a hand and a blow still set it off. For a hanging
  bunch of grenades that is the source's own way: the trigger shape in its mesh
  is a tiny box, so only who touches it sets it off.
  **Missing: baby carriages and mailboxes.** They have the same two marks, but
  their trigger shapes are large: the carriage's reaches about two
  hexes, the mailbox's about five. In the source they go off as somebody comes
  near; here nobody sets them off by coming (Fallout 3 10 and 3 on the maps, New
  Vegas 1 and 2). The size stands only in the mesh, which this stage does not
  read; the map stage would have to hand it on.
- **Low things are no obstacle.** The map stage lets every such model close its
  hex: a trip wire, a pressure plate or a bear trap stood in the way like a
  crate, so nobody could step on one. One whose model reaches no more than 32
  units above its place (a wire, a bear trap, a plate; not a terminal or a
  baby carriage) blocks nobody from now on (`Tread::low`, `MapPlan::low`,
  `emit::map::attach_scripts_and_open`): the object's own flag on the map, set
  by the simulation stage. Its prototype stays, and the map stage goes on
  counting that hex as closed.
- **When.** One tick (a tenth of a second) after the step. In a fight a timer
  waits for the end of the round.
- **Hidden** things, by their enable group or by their script, notice nobody. The
  ranger in Hidden Valley's bunker has a wire across the only way to the door,
  before five bunches. The wire starts disabled, and McNamara's lines enable it
  when the player reports back. Limit: those lines neither move nor hide the
  ranger; one still inside by then can walk into it.
- **Not here:** gas: 14.229.
  Heights do not count. Two things of one kind on one hex: the first hears.
- Tests: `a_placed_thing_notices_who_steps_on_it` (`triggers.rs`),
  `a_wire_covers_its_length_and_nobody_steps_over_it`,
  `a_low_thing_is_stepped_on_where_it_lies`,
  `a_thing_nobody_can_stand_on_is_reached_from_beside` (`mojave-convert::treads`),
  `a_low_object_blocks_no_way` (`emit`, `map_scripts.rs`).

### 14.189 Every weapon has a sound (2026-12-25, `fix181`, `layer-101`)

- **The fault.** The engine names every sound of a weapon from the sound
  letter in its prototype (SPEC-010 §3.8). Only what flies had one (14.99);
  for all the others the name ended after two characters (`WA`) and no file
  has such a name: 129 weapons in Fallout 3 and 172 in New Vegas made no
  sound at all.
- **The letter** is that of Fallout 2's own weapons of the kind, so the sounds
  are the player's own Fallout 2 files. It is the `sound` of the weapon's
  class (`[classes.<class>]` in the rebalance table); `[sounds.<class>]` has
  rows for those that differ from their class: `automatic`, a calibre key, a
  damage type. A weapon takes the first it has of: `automatic` (when the
  source weapon is: a machine pistol of the pistol class), its calibre's, its
  projectile's, its damage type's, its class's.
- **Changed letters:** a flamer has `I` and a rifle that shoots grenades `N`,
  instead of the hand grenade's `O`, which has no sound for reloading and
  none for an empty magazine.
- **The second attack mode.** Its shot, flight and hit have names of their
  own (digit 2). Fallout 2 has those files only for letters whose own weapons
  have two such modes. Where the install has the first file and lacks the
  second, the build writes the first one's bytes, unchanged, under the second
  name into the layer (`map_builder::second_mode_sounds`), for the letters of
  weapons with two modes only. They are the player's own files in the
  player's own build; none is in this repository.
- **Limits.** Clubs and hammers sound alike whatever they are made of: the
  weapon table does not know the material. Fallout 2 has no hit sound for
  flamers, and for some melee letters none on wood or stone. The source's own
  shots are a second set, in a layer of its own: 14.198.

### 14.191 Armour in Fallout 3 counts once (2026-12-25, `fix183`)

- **The fault.** The source's armour rating (percent of damage kept off) went
  into three figures of the engine at once: doubled as resistance, 0.15 of it
  as threshold and whole as armour class, so that shots missed, bounced off
  and were halved. A soldier in power armour took 42 hits of an assault rifle.
- **The rule, the owner's choice for now** after a trial of 27 fights:
  `[armor] dr_scale` 1.0, `dt_per_dr` 0.0, `ac_per_dr` 0.5. The three are
  plain settings in `rebalance/fo3.toml`; another choice is one line each.
- It holds for the armour itself and for people and creatures who wear one
  (their prototypes carry its figures, 14.58). New Vegas is unchanged.

### 14.192 A trigger volume lies where people stand in it (2026-12-25, `fix184`, `layer-108`)

- **The fault.** `pick_trigger_elevation` asked which storey's vertical span lies
  nearest the volume. The ground of an outdoor map (elevation 0) has no span of
  its own, so it always counted as one unit away, and any upper storey whose
  span reached down to the volume won with one walkable hex in its radius: the
  volume of Novac's dinosaur lay on the storey above the street.
- **The rule.** The volume lies on the elevation with the most hexes to stand on
  inside it: hexes it covers, walkable there, whose ground lies between a body's
  height (128 units) under its lower edge and its upper edge. The ground's height
  is that of the source's surfaces at the hex (`LevelGeometry::heights_at`),
  indoors that of the storey's floor. Where no storey has such a hex (a volume
  in a doorway whose door is shut), the same count without the walkable test
  decides between the storeys with a walkable hex in the volume's radius; with as
  many on two, the storey whose floor lies nearest the volume's lower edge; then
  the old order.
- **Over two storeys.** Many volumes hold the ground of two elevations: the one in
  front of Novac's dinosaur the pad the victim is sent to and the street below.
  Such a volume belongs to every elevation people stand in it on
  (`map-placements.json` `triggers[].storeys`, each with its hexes). It stays one
  volume: one program with one state, at the elevation with most hexes, whose
  test takes all of them, so nobody leaves it by going from one to the other
  inside it. Each further elevation has a watchman (`ProgramKey::Storey`), a
  spatial script that runs nothing of the source's: when somebody the volume
  waits for steps in or out there, it asks for a map update, and the volume's
  own program looks. Somebody no block names is not looked for, and so is not
  seen on a further elevation; a block that runs all the while somebody is
  inside runs there at map updates only. An arrival that passes the volume
  (14.109) counts on its first elevation.
- Tests: `a_trigger_lies_where_people_stand_in_it_though_the_ground_has_no_span`
  (`layer.rs`), `a_volume_over_two_storeys_is_one_volume` (`triggers.rs`).

### 14.220 Who a script sends somewhere for hours stays there (2026-12-25, `fix212`)

- **The fault.** 14.81 lets a journey a script gives go when it arrives. The
  accused of Boone's quest was off the place in front of his rifle two seconds
  after she had come, and the seconds her script waits for the player
  there ended with nobody in the zone.
- **The rule** (`RunSlot::stays`). A travel package with a duration is over at
  its goal as before: its `End` event and the `OnPackageDone` blocks run once.
  But it goes on holding the one who has it for its hours, counted from the
  arrival, until a script removes or replaces it. It is the state of a package
  given again (14.81), with its end that far ahead: no event runs twice.
- **The evidence** is the data's own. Of the travel packages some script gives,
  98 of 221 have a duration in New Vegas and 8 of 54 in Fallout 3: waits,
  spectators, guards at a gate, talkers in a street. The journeys that led to
  14.81 (President Kimball's) have none, and are let go on arrival.
- **Not who is sent on.** An `End` event that moves the one who has the package,
  starts him anew (`ResetAI`) or gives or removes a package of his says that
  he is done there: let go on arrival. So with the passers-by of the Strip,
  who walk to a door and come out of the next.
- **Limits.** The hours pass by the clock wherever the player is, but the person
  is let go only on the map he stays on, so a copy elsewhere learns of it when
  the player has been there, as before.
- Tests: `presence.rs` (`who_is_sent_somewhere_for_two_hours_stays_two_hours`,
  `whose_journey_ends_with_a_reset_does_not_stay`).

### 14.221 Whom a script sent to the next map comes in by the door (2026-12-25, `fix213`)

- **The fault.** At a map entry a copy stands at its place at once (spec 7.6).
  Somebody the player had just talked into going to the next map, and followed
  through the door, was there before the player, however long the way.
- **The rule** (`crate::comes_in`). For a travel package some script gives,
  the row of the map such a one leaves (`SlotPresence::sent`) notes, once, when
  they set off for the door: the game time they are through it (now, and five
  ticks for each hex between them and the door) and the map they leave
  (`DUE_IN_AV`, `CAME_FROM_AV`). The row of the map they go to has the ways in
  (`ways_in`): from each map next door with a door to it, that door's other side
  and the ticks of the shortest way from there to the place. A player who enters
  before that time is over finds them at the door, walking; later, at the place.
- **The door** is the other side of the one they leave by
  (`SimSource::door_pairs`), or, when the map has not kept it, the door to that
  map nearest to the place.
- **As before**: people their own schedule moves, a map that is not next door, a
  place on another storey than the door or without a way on foot, and one who
  was sent while the player was not there to see it.
- **Limit.** They start at the door even when part of the way's time is over.
- Test: `presence.rs` (`whom_a_script_sends_next_door_is_met_at_the_door`).

### 14.215 A person's timer of seconds stands still while the player is away (2026-12-25, `fix207`)

- **The fault.** `GetSecondsPassed` in a person's `GameMode` block is the game
  time since the block last ran (spec 5.6), so the first tick after a map entry
  added the whole absence at once. Who waits some seconds for the player at a
  meeting place had waited them before he could take a step.
- **The rule.** The source runs no script of an unloaded cell. The clock
  (`L_LAST_GM`) starts anew at each map entry of a program whose `GameMode`
  counts seconds: its first tick counts from the entry, as on the first visit.
  A trigger volume did so already (one second at the entry); a quest's clock
  runs everywhere and has no entry.
- **Who counts.** All placed people whose `GameMode` does were read (New Vegas
  95 with 52 scripts, Fallout 3 110 with 81). Every timer is one of seconds on
  the screen: lines, fades, a doctor's operation, a shot after a word. The
  longest are about a minute (the roulette dealers, the eyebot) and a few
  minutes (Confessor Cromwell's sermon). None is meant to run on over an absence; what is counts
  in `GameDaysPassed`, which this does not touch.
- **A rest on the map.** The word is the time of a frame in the source, so hours
  rested there are not in it. Here they are, as before: a timer that runs while
  the player rests ends at once. With timers this short nobody can tell.
- Tests: `presence.rs` (`a_timer_of_seconds_stands_still_while_the_player_is_away`).

### 14.210 A bare `AddScriptPackage` is for the one the script runs on (2026-12-25, `fix202`)

- **The fault.** The map stage gives a person a copy on the map a script sends
  him to (14.30, 14.145), and read only calls with a name in front. Without one
  the call is for whoever runs the script. Boone's quest sends the accused to
  the dinosaur in the result of his own line: of seven, the five who live in a
  house of their own had no copy in the street and never came, the guilty one
  among them. In Fallout 3 Private Jones never reached the flight deck.
- **The rule** (`own_packages.rs`). A bare call is for: the actors whose object
  script it stands in (a template's script too), the speaker of a line, by its
  speaker field or the actors its conditions ask the speaker to be, or whoever
  has the package whose begin or end it is, those given it by a script
  included. It is written out once more under its script with each one's name
  and from there on is the named form for everything that reads the texts:
  copies, followers and who stands on a marker.
- **A name** is the reference's editor id, or the base's when it is the only one
  placed. A line everybody can say and a script on many nameless people name
  nobody, as before.
- **His other programs hear of it** (`package_bus.rs`). A package a person gives
  himself was kept in the locals of the instance that ran the call; his copy on
  the package's map has its own and stayed hidden. An actor who does that and
  stands on more than one map gets the package bus (11.3) as if another
  program had named him, one global each. Taking it back and evaluating go
  through the bus once he has one; alone they give nobody one.
- **Not in it:** a bare `MoveTo`, and a call in the script of a patrol point.
- Tests: `own_packages.rs`, `a_package_she_gives_herself_reaches_her_copy`.
### 14.199 A fight may name its attack mode, and heals twice (2026-12-25, `fix191`)

- **Why.** Neither the tool's fighter nor the engine's own ever fired a burst,
  so played runs with automatic weapons were harder than a player's.
- **What.** `mode` of the `fight` step, and the wait for the hit point counter
  between two uses of one opening: 13.8, "A fight he heals himself in". No
  world and no kept list changes; a played fight changes only where he used
  two or more in one opening.

### 14.186 The choice of tag skills has its own editor (2026-12-25, `fix178`)

Owner decision, 2026-12-25 (the proposal of 14.152): the skill choice reopens
the character editor.

- **The rule.** `SetTagSkills` opens `mod_character_editor(0)` once, whether or
  not creation is done: the global `MF_ACTOR_CHARGEN_TAGS` is set with it, and
  a second call does nothing. Done keeps the new sheet; Esc keeps the old one,
  the choice is made and the story goes on. No form is named: it is the one
  creation menu that stands for a later step of the opening (Fallout 3 after
  the examination, New Vegas after the doctor's test). The name, face,
  S.P.E.C.I.A.L. and trait menus stay one editor, as in 11.20: the S.P.E.C.I.A.L.
  book and the trait menu find creation done.
- **In a talk.** The engine refuses the editor while a talk window is open
  (and in a fight), which is where Fallout 3's examiner asks: the global then
  stays 2 and the dispatcher, which stands still through a talk, opens the
  editor afterwards. Lines later in the same talk still read the old tags.
  A trait or other menu in between finds creation done.
- **Doors back** (14.156) open it again: a picked menu clears the global and
  sets it afterwards, so what follows by itself stays closed as before.
- **The proposal.** `SetPlayerTagSkill skill slot` keeps the skill in
  `MF_ACTOR_CHARGEN_PROPOSAL<slot>` (the engine skill and 1); before the editor
  opens, one line each says "Suggested tag skill: ...", under the engine's
  names. The engine has no word that tags a skill (a wish is filed); the
  editor opens with the sheet's own tags.
- **The editor's Done** heals to full and puts out the level-up light: at both
  places the player is unhurt and has no level to take.
- `IsPlayerTagSkill` (14.152) reads the sheet, so the new choice.

### 14.194 Line of sight: `GetLOS` (2026-12-25, `fix186`)

`a.GetLOS b` is 1 when both are placed objects of the current map on one
storey, neither is hidden, `a` lives, and the engine's `obj_can_see_obj(a, b)`
says so (the observer's perception sector, then a ray). Anything else is 0.

The ray of that word reports only what blocks movement. A dead body does not,
so for a `b` that is dead (or no critter) the answer is instead whether it is
within 10 hexes of `a`: the sources that ask this about a body also ask which
room the player is in. There is no sight through a wall for the living.

**Known limit.** A body is seen through a wall within those 10 hexes: there
is no wall test for something the ray does not report (the engine has no
`mod_` word for a line to a hex, and `obj_blocking_line` is an sfall word).

### 14.193 What breaks explodes (2026-12-25, `fix185`)

- **The fault.** A stage of a thing's destruction can name an explosion (`DSTD`
  offset 8; its `DATA` gives damage and radius, 14.90). None was made (14.62):
  the bunch of grenades behind a trip wire (45 wires of Fallout 3), the baby
  carriage, the mailbox and New Vegas's buried mines broke and hurt nobody.
- **When.** With the stage, in the thing's own tick, so within a second, and
  once: what stage a thing has reached is in its instance and in a save. A
  bunch does not go off at once: the wire's blow stops at its first stage, and
  its self damage takes it to the one that explodes some seconds later, as its
  record says. One that is hidden does not explode.
- **Whom it hurts** (`codegen::blasts`). Everybody alive and to be seen within
  the radius, once, at most 16, the nearest first; armour counts, less in
  equal steps to the edge: a laid mine's way (14.112). The damage is the
  record's by the rebalance table's rule for explosions (0.3 in Fallout 3,
  0.25 in New Vegas) and its spread; the radius is in hexes, as a circle of
  that radius reaches.
- **Who did it.** Nobody. No people turn on the player for it and there is no
  crime, no experience either. The player cannot shoot at a thing here, so no
  blast is by his shot.
- **One sets off another** (`destruction::breakables`, `Breakable::near`). The
  things with destruction data within the radius take the record's damage,
  unscaled, for their health is the record's too, by the same steps to the
  edge. What that breaks goes on by its own stages in its own tick: so a row
  goes off one after another, a second apart at least, and that is all the
  cap there is. Nor has the source one. Which things are near is settled when
  the world is built, from where the map has them.
- **Not set off so:** what can be picked up; a person or a creature; what a hit
  sets off by its own script (gas, 14.229), which hears an explosion within
  three hexes by itself.
- **A program for more things.** One without a script that breaks and has a
  stage that does something has a program now (`numbering::object_key`).
- **Limits.** Walls do not stop it, as they stop no charge of the engine's. In
  a fight there is no picture of it. An explosion without damage is not made
  at all. **Cars** stay whole but for those a script shoots at: nobody can
  shoot at a thing, and the index of placed things does not list plain
  scenery, so no bunch sets off the car beside it (in Fallout 3 6 bunches, a
  carriage and MQ11's vertibirds have one near; in New Vegas none has). Extinguishers, electric boxes and generators explode only
  beside another explosion. A laid mine (14.112) and a grenade that is thrown
  set nothing off. Eyebots and turrets, whose records have such a stage too,
  die without one.
- **Room for many things.** The gas of Fallout 3 is one program for hundreds of
  clouds. With each neighbour's values kept to the end of the procedure it held
  294 above its frame, 160 are allowed, and it fell back to an empty program:
  they are given back after each blow. Such a fall is never silent: the
  simulation stage and a whole world build end with an error, and the report
  has it under "Build errors" with program and reason. It also lists the ten
  programs nearest to each limit. Nearest to the 160 are the bear traps (138 in
  Fallout 3, 150 in New Vegas; their own script's body, which does not grow with
  the number of traps), one resident of Fallout 3 (140) and the bunch of
  grenades (128).
- Tests: `crates/transpile/tests/breaking.rs`
  (`a_stage_that_explodes_hurts_who_is_near_and_sets_off_the_next`,
  `one_program_has_room_for_the_neighbours_of_many_things`: Fallout 3's gas,
  `a_hidden_thing_does_not_explode`).

### 14.203 What a script makes and gets no prototype: a finding, no code (2026-12-25, `fix195`)

`PlaceAtMe` of a form without a PID makes nothing (14.162, 14.163, 14.185). Read
from the records and the scripts of both games; nothing here was played.

- **Things that stand on no map, Fallout 3: 62 calls.**

  | What | Calls | Where | Quest | What the player loses |
  |---|---|---|---|---|
  | `Vault87TrapGasFire` | 15 | Vault 87, five cell terminals | main (MQ08) | the gas cloud and its fire. The prisoner is killed by a trigger volume the same entry enables, not by the gas |
  | `FXFlyingRocks01` | 8 | Raven Rock, outside, while it blows up | main (MQ09) | rocks and dust, each with a little damage around it |
  | `FXFlashGrenade01` | 1 | Vault 87, the capture | main (MQ08) | a picture: the script's own timer goes on |
  | `FXArtilleryStrike01` | 4 | Jefferson Memorial and the bridge before it, Pentagon | main (MQ11) | the shells; each makes a `LargeExplosion` |
  | `FXArtilleryStrike01` | 4 | Seward Square, Takoma | none | the player's own artillery: the switch does nothing to the mutants |
  | `GenericVertibirdEncounter` | 1 | maps with an Enclave eyebot | none, from MQ05 stage 80 | the vertibird a struck eyebot calls, and the two patrols it sets down |
  | `FFER62-`, `FFER71VertibirdEncounter` | 2 | chance encounters | none | the encounter stops there: the vertibird tells the script to go on |
  | `FFEU08SmokeTrail` | 1 | chance encounter on no built map | none | nothing here. In the source the trail lets the Firelance land |
  | `FXComputerSparks` | 1 | rigged computers | none | sparks |
  | `ExplosionOffsetZ64act`, artillery rifle | 2 | a flamer's effect, a test weapon | none | a picture; nothing |
  | `FloorSleepL` | 6 | chance encounters | none | bedrolls |
  | `BarrelToxicWaste02`, `Car10` | 2 | chance encounters | none | a barrel, a car |
  | `shotgunTrapShell01` | 1 | shotgun traps | none | the empty shell |

- **The same, New Vegas: 11 calls,** without 14.185's crate.

  | What | Calls | Where | Quest | What the player loses |
  |---|---|---|---|---|
  | `FXNellisArtilleryStrike01` | 2 | the way to Nellis | the Boomers' | the bombardment: the way in is without danger |
  | `FXHooverDamHowitzerArtilleryStrike01` | 3 | Hoover Dam | main (the battle) | nothing here: the volume that runs it is on no built map |
  | `VHDBattleOptimizerTrigger` | 1 | Hoover Dam | main (the battle) | nothing: it eases the source engine's path finding |
  | `EuclidPointerStatic` | 1 | Euclid's C-Finder | side | the pointer on the ground |
  | `FFEU08SmokeTrail`, `ExplosionOffsetZ64act`, artillery rifle, sparks, shell | 5 | as above | none | as above |

- **The greater part is another kind: explosions.** An `EXPL` record never has a
  prototype, so **no explosion a script makes happens**, neither picture nor
  damage: 149 calls in 41 scripts of Fallout 3, 150 in 68 of New Vegas (`PROJ`
  counted with them; 42 and 24 calls are of scripts on no map). 87 and 81 of the
  calls do damage. On the main quest:
  - **A stage that does not come by this way.** MQ04, Mabel Henderson's oven:
    `MQ04OvenExplosion` is what kills her, and only her death
    sets stage 40 (`MabelHendersonScript`). The script's other three ways (the
    skate, the chandelier, the robot) kill by name and stay open.
  - **VMQ03b, Private Watson's rigged helmet:** `C4ExplosionNoLOS` is the only thing the detonator does to Kimball. The other ways to kill
    him are not this explosion.
  - **Damage or a picture only:** Raven Rock from outside (eight blasts and once a
    larger one) and its trap with plasma; the securitron
    vault (who dies there by name dies); the walls of Oliver's
    office, the generators, the gate and the gun of the dam: the script opens and
    breaks them itself.
  - Off the main quest: rigged computers, the ants of Nellis, the
    door traps of Vault 22, the preacher in Adams Morgan, glowing ones and
    spore carriers that burst, Miss Fortune.
  - 14.205 is to make them.
- **Not checked:** whether a volume enabled over somebody who already stands in
  it runs his `OnTriggerEnter` (Vault 87's prisoners); explosions made by an
  explosion or a weapon.

### 14.204 The player pays half for a weapon too heavy (2026-12-25, `fix196`)

- **Why.** The engine takes 20 points off the hit chance for each point of strength a weapon asks and the player lacks. The source only
  widens the shot a little. With New Vegas's own numbers (14.168) a hero of strength 5 loses 60 points with a weapon that
  asks 8. The owner's choice, 2026-12-25: the source's rule softened, half the penalty, in both games.
- **The rule** (`aim::PLAYER_GETS_BACK`: 10 of the 20; 0 is all of the penalty, 20 none). The program of 14.166 gives it back on
  `HOOK_TOHIT`, and the sum is capped at 95 again. Only for the question with distance (argument 6 is 1). The other one is the AI's.
- **Which weapon.** The one in the hand he attacks with, by the attack type (argument 5): 0 and 1 are the left hand's, 2 and 3 the
  right's. A punch (4) or a kick (5) asks no strength, so nothing is given back for a gun he holds meanwhile.
- **Shown and rolled.** The engine asks the same hook for the aimed shot's window, for the figure beside the pointer and for the roll. Its
  message about missing strength still comes: he does miss strength.
- **Reckoned**, strength 5, skill 60, armour class 10, 10 hexes, weapons that ask 6, 7 and 8: 40, 30 and 20 of 100 instead of 30, 10 and
  0. The guns of New Vegas's played way (a varmint rifle, a 9mm pistol) ask less than 5: nothing changes for them.
- **Tests.** `transpile/tests/aim.rs`: either hand, strength 1 to 10, exactly 10 a point and never above the cap; a punch, a kick and an
  empty hand get nothing; no answer without distance; turrets and other people as before.

### 14.198 Two sets of weapon sounds, by choice (2026-12-25, `fix190`, `layer-111`)

Owner decision, 2026-12-25: Fallout 1/2's weapon sounds and the source game's
own, to choose between. Fallout 2's (14.189) stay the default.

- **The choice** is one entry in the launcher's layer list.
  `mods/mojave-source-sounds` stands above `mods/mojave` in `load_order.toml`
  with `enabled = false`. It holds sound files only, under the names the
  engine asks for; no prototype, script or map differs, so a save goes with
  either. A name it lacks keeps Fallout 2's sound. A build leaves a player's
  switch as it is. `install` makes the layer; `mojave-convert source-sounds
  --game-dir DIR --out WORLD` makes it alone (seconds; report
  `source-sounds.json`).
- **A letter for each voice.** The engine names a sound by one letter of the
  prototype (SPEC-010 3.8), so weapons of one letter sound alike in both sets.
  `[voices]` of the rebalance table gives 59 voices of each game a letter of
  their own: every sign a file name may hold on every system (no small letter,
  no space, none of `< > : " / \ | ? *`). A voice is the folder of the shot (or
  of the swing) in the source and the letter of 14.189. For a new letter the
  build copies all files of the old one, unchanged, so the classic set sounds as
  before.
- **Who shares.** Creatures and robots first. In New Vegas 14 voices that a
  player can hold find no letter and keep the shared one of 14.189: among them
  the Fat Man and the grenade machine gun (with the grenade rifle), the
  recharger rifle and the multiplas rifle (laser rifle), the plasma caster
  (plasma rifle), the alien blaster, the ballistic fist and the shishkebab. A
  name per weapon is a wish to the engine. A shared letter is spoken by its own
  voice, then by a weapon somebody can hold, then by the most carried one.
- **What is heard.** Shot: the weapon's sound, of a folder the first file by
  name. Burst: the single shot laid at the weapon's own rate, as often as the
  burst has rounds, the last one ringing out; weapons of one letter with
  different bursts: the speaker's. A weapon that only has a sound that runs
  while it fires (minigun, gatling laser, flamer, ripper, chainsaw): that,
  as long as the burst, at least one second, then faded out. Reload: the parts
  at the times of the reload animation's text keys, in one file. Swing: the
  weapon's, else its attack animation's. Hit: flesh, metal, wood, stone from the
  impact set; an explosion's own sound for explosions. Flight: only for a voice
  with a projectile that has one.
- **Format.** A WAV becomes an ACM file by SPEC-010 sections 2 and 3, at level 0
  and step 1: the decoder gives back every sample (error 0). An `.ogg` is copied
  as it is. 22,050 Hz mono stays untouched; anything else is brought there by
  one filter (a sinc under a Kaiser window, 80 dB, passing up to 8,975 Hz and
  closed at 11,025 Hz, so that nothing folds back), two channels to their mean,
  the length rounded up to a whole sample. The same input gives the same bytes.
- **Loudness.** One gain for each game: -12.1 dB (Fallout 3), -13.6 dB (New
  Vegas). Measured: the loudest 50 ms of every gun's shot, the median over the
  guns, against Fallout 2's file for the same gun. It is a loss everywhere, so
  nothing clips; parts laid over each other are brought down to the peak of the
  loudest alone.
- **Limits.** The source's sound for drawing and putting away has no name in the
  engine. Converted people have no sounds of their own, hit or dying. Weapons
  whose source has no shot sound (mines) keep Fallout 2's.
- No sound file is in this repository; the tests use tones they make.
- Tests: `emit::sound`, `a_voice_of_the_source_has_its_own_sound_letter`,
  `the_sound_letters_of_the_voices_are_all_different` (`emit`),
  `a_letter_of_its_own_brings_all_its_sounds` (`map-builder`),
  `a_letter_of_its_own_sounds_like_the_one_it_stands_for`,
  `a_weapon_plays_the_sources_sounds_under_its_letter`,
  `a_layer_is_listed_switched_off_and_a_players_choice_stays`
  (`mojave-convert`).

### 14.205 Explosions a script makes (2026-12-26, `fix197`)

- **The fault.** `PlaceAtMe` of an `EXPL` record was dropped, for it has no
  prototype (14.203): 149 calls in Fallout 3, 150 in New Vegas, those of
  projectiles counted with them. So Mabel's oven did nothing, and only her
  death sets stage 40 of MQ04; the detonator did nothing to Kimball.
- **What happens now** (`Gen::explode_at`). It goes off at the hex of whatever
  the script names, a marker, a thing or a person, where that is at the
  moment; on another map than the player's nothing happens. The picture is the
  engine's `explosion`, without damage of its own. Who is hurt, how much and in
  whose name is 14.193's: the record's damage by the rebalance rule, less to the
  edge, armour counts, nobody has done it.
- **When.** At the end of the block that asks for it, for the source's explosion
  takes its time too. Mabel's oven asks for it first and only then says that the
  task is done; her `OnDeath` looks at that, so at once would be too early and
  stage 40 would not come. The place is the one at the call.
- **Things.** Those with destruction data within the radius take their blow as in
  14.193, when the script names the place or is the script of the thing it
  happens at. Where a `ref` variable says the place, only people are hurt.
- **Which one is seen.** One with a light or a sound in its record
  has its picture though it does no damage (Autumn's end, the Mall). One with
  neither and without damage only pushes things about in the source
  (`FakeForceBall…`): nothing is made, and the report counts it as folded.
- **Not made:** projectiles (`MineFragProjectile`, 7 calls of chance encounters);
  the explosions of what stands on no map (rocks, artillery: 14.203).
- **Who is not there is not hurt.** A hidden or disabled person takes nothing, nor
  does a thing that is hidden at the moment (since here for 14.193 too). Mabel's
  oven has a hidden copy of Janet Rockwell on its floor.
- **How many.** At most 48 people, the nearest first, and as many for a stage's
  explosion of 12 hexes and more; 16 for a smaller one and for a laid mine
  (14.112). The limit is ours, not the engine's: whoever is hurt is thrown
  aside, so all are noted before the first is hurt: for a stage's in variables
  of the program, for a script's in the procedure's own frame, since the
  quests' program has no variables to spare. At Kimball's speech 9 people are
  placed within the radius at Watson's own spot, 8 at the helmet's, 10 at the
  dam's gun. Beyond 48 the farthest are spared.
- **How strong.** One a quest's script sets off does everybody but the player the
  source's own damage (`[damage] quest_blast_scale` 1.0, the owner's decision of
  2026-12-25); the player takes 0.3 and 0.25 as from any other, in the same blast
  too. In points it is the source's; people have fewer hit points here (14.73), so
  it weighs more than there. Companions count as other people;
  New Vegas's do not die of it (14.225).
- **Who is credited.** Nobody. A block `OnDeath Player` does not run for a death by
  such an explosion: Captain Graham's, which fails the NCR's quests, and the first
  of Kimball's two. What the source credits, the records do not say.
- **Whose it is** (`destruction::own_blasts`). A quest's: every call in a quest's
  script, stage, line or package, and in the script of a thing or a person whose
  list of forms names a quest that has objectives. Not a quest's, and at the usual
  factor for everybody: a script that names none (a quest without objectives only
  keeps count, as the traps' `NQlvl`), so a rigged terminal, Raven Rock's plasma
  trap, artillery, the Mall and Pennsylvania Avenue; and what blows up at the thing
  itself as it dies, is hit or breaks (the ants of Nellis, whose script counts
  for a quest). A stage's explosion (14.193) is never a quest's.
  Quests' that do damage: in Fallout 3 Mabel's oven, Raven Rock's gate, the
  Statesman Hotel's roof, Betty, Button Gwinnett; in New Vegas the detonator, the
  dam's gun, generators, back gate and vertibird, Kimball's flight, the Securitron
  vault and Euclid.
- **Does it kill whom the script means?** Mabel has few hit points here: yes at
  any place in reach. Kimball dies of the helmet's at any distance but the outer
  edge, where chance decides; Watson's place on the stage is beside him. In the
  source only that blast kills him, no script does; and nobody ever finds the
  rigged helmet there. Where Watson does not wear it, it goes off where it lies.
- **Limits.** 14.193's: walls do not stop it, no picture in a fight. The radiation
  some leave is not made.
- **Not reached yet.** A marker that begins disabled has no place without 14.222:
  the back gate of the dam's power plant explodes only with it.
- **Seen in scene tests, each with a control without the fix.** Mabel dies at the
  oven and MQ04 reaches stage 40; Kimball and Watson die of the worn helmet and
  VMQ03b reaches 100 (three moments of the speech); one of Oliver's walls and the
  explosion on the Statesman Hotel's roof cost the player the reduced share.
- Tests: `crates/transpile/tests/breaking.rs`
  (`an_explosion_a_script_makes_hurts_who_is_near_its_place`,
  `an_explosion_a_script_makes_waits_for_the_end_of_the_block`,
  `a_quests_explosion_does_others_more`,
  `an_explosion_elsewhere_or_without_damage_hurts_nobody`,
  `an_explosion_does_not_reach_who_is_hidden`,
  `a_thing_that_is_switched_off_takes_no_blow`,
  `an_explosion_a_script_makes_finds_everybody_in_a_crowd`).

Two sentences of older chapters change with it:
- 14.193, "Limits": "An explosion without damage is not made at all." becomes "A stage's explosion without damage is not made at all."
- 14.203: "14.205 is to make them." becomes "14.205 makes them."

### 14.222 A disabled marker has its place (2026-12-26, `fix214`, `layer-126`)

- A reference skipped for being disabled and belonging to an enable group got
  no hex, also when it is a marker: `GetDistance` to it was far for ever
  (Kimball's alarm at Hoover Dam could not fire).
- A base the slicer's marker pattern skips anywhere in the build is a marker;
  an unplaced group member of such a base is a marker too, disabled or not,
  and gets its hex. Scenery of other bases in a group is left out as before.

### 14.228 A stair does not step aside onto the ring of a loose thing (2026-12-26, `fix220`, `layer-127`)

- **Observed.** Shalebridge's ant hive (`shaleb03`) was built on one storey
  in the full build n45: the map stage's own clearance check found a book
  beside a stair's exit grid and gave the storeys up. 48 things, a door and
  four containers were lost for one book.
- **Cause.** Loose things are moved off the ring of a stair first (13, "Link
  clearance"); after that an exit that stands on the engine's ways steps
  aside (14.110). It avoided the hexes things stand on, not the hexes beside
  them, so it could take the stair to a thing that had lain clear of it.
- **Rule.** A stair (and a town-map crossing) steps aside only to a hex with
  no ground item and no container that does not block its hex within
  `STAIRS_KEEP_CLEAR_RADIUS`, shown or hidden: exactly what
  `verify_clearance` finds there. Without such a hex the exit keeps the hex
  the fewest ways run over, as before.
- **What changes.** Only maps that failed the check: a place this rule refuses
  is one the check refused.

Test: `a_stair_that_steps_aside_keeps_clear_of_what_lies_loose` (`marks.rs`).

### 14.230 Under the open sky a thing is reached from the ground somebody arrives on (2026-12-26, `fix222`, `layer-128`)

- **Observed.** The intercom beside the door of Galaxy News Radio did nothing
  when used: no hex beside it walks, the nearest lies two steps off, and the
  engine wants the player beside a thing. Its line is what unlocks the
  building, so since 14.77 the main quest stopped there.
- **Cause.** Every usable thing gets a hex to stand on (12.4, 14.4), sought
  toward the largest walkable ground of its elevation. Under the open sky that
  can be ground nobody comes to: on the plaza the city beyond the barricades
  has 10,179 hexes, the plaza itself 5,842. No way of three hexes led there,
  and the thing was given up, two steps from the player. The last pass, which
  tries again once everything stands, ran for interiors only.
- **Rule.** The last pass runs outdoors too, painted or not, when the layer
  opens approaches (`plan::approaches_outdoors`). There it looks toward the
  largest ground that holds an arrival or the entrance, and only for what
  nobody can stand beside on any such ground: usable things, containers,
  items, doors (a locked one is opened by hand), and those a script shows
  later. At most three hexes are opened, never beside walkable ground nobody
  comes to, so the step leads nowhere else. People are not moved. The map's
  notes name each opening ("last approaches").
- **Limit.** Things farther than four steps from the ground stay out of reach
  (radio signals, windows high up, fires behind fences).

Tests: `outdoors_an_approach_leads_to_the_ground_somebody_arrives_on`
(`plan.rs`). Played: the intercom answers and the door opens; without the fix
it says nothing.

### 14.225 New Vegas's companions are knocked out, not killed (2026-12-26, `fix217`)

- **The rule.** Whoever travels with the player in New Vegas does not die: a hit
  that would kill leaves one hit point, and whoever has one hit point left lies
  (the owner's decision of 2026-12-25). Fallout 3's companions die as before; none
  of its programs changes.
- **Who** (`Deaths::hired`, `companions::compile`). Those a script takes into the
  party (`SetPlayerTeammate` with anything but a plain 0): ten people, counting
  ED-E's three forms. The rule holds for one of them only while in the
  party. Before hiring, once sent away, or turned on the player and so out of it,
  they die as anybody does. The records say the same: the companions have no
  essential flag, and the script of Cass takes her out of the party before it
  kills her, with the remark that outside hardcore mode she would not die.
- **Hardcore mode.** In the source companions die in it. The layer has no such
  mode (`IsHardcore` is 0), so the rule always holds.
- **The engine's hits** (`mzzhelp`, `spare`, on `HOOK_COMBATDAMAGE`; the program
  the helpers, those who cannot move and the items share). The hook runs once for
  each victim before hit points go: aimed shots, bursts, blasts, fire and criticals
  that kill at once. The damage becomes the hit points less one; the effects "dead",
  "knocked out" and "knocked down" go, crippled limbs stay. The same for who hurts
  himself.
- **The layer's own damage** (`hurt`, `leave_one`): explosions of scripts and
  stages (14.193, 14.205), mines, traps, shots of packages, and loss of Health by
  script. What is left behind the armour is worked out first.
- **In a fight** (`down`, on `HOOK_COMBATTURN`). At the start of the next turn,
  when nothing moves any more, he is taken out of the fight by a step to another
  storey and back (14.176) and laid down with `mod_set_sleeping`. Nobody has him for
  an enemy any more, and he has no turn. If a blow for somebody else wakes
  him, he lies again at the next turn.
- **Why not the engine's own knockout.** Its clock ends it in the middle of a
  fight, whoever has been hurt is let into the fight again before `combat_p_proc` is
  asked, and the "knocked down" it leaves is only cleared by a turn of his own.
- **Getting up.** When the fight is over; outside one after ten seconds
  (`LIES`), at his next tick; at once when he is healed. With 30 per cent of his hit
  points (`RISES_WITH`). Neither number is in the records: they are what players'
  notes give for the engine's defaults, not verified. After a fight they hardly
  matter: every companion's own script heals him fully at `OnCombatEnd`.
- **While he lies** nobody talks to him and his script does not run. `OnDeath` does
  not run and no quest counts him dead.
- **Saved and left.** Sleep and the time of the fall are saved. A player who leaves
  the map takes him along, and he gets up. One sent away while he lies gets up too.
- **Quests that want one dead** still get it: `Kill` is untouched. New Vegas has two
  places: Cass's own script (Jean-Baptiste's shot) and the bunker's explosion, which
  stands under `IsHardcore` and never holds. Both send them away first.
- **Limits.** Somebody without a picture for falling sleeps standing. The engine's own
  timed explosives ask no hook; no converted item is one of them.
- **Seen in scene tests, each with a control without the fix:** two companions
  among deathclaws, one among Fiends with guns, one at the rigged helmet
  (14.205). In the controls they die of the very blow that lays them down here.
- Tests: `crates/transpile/tests/companions.rs`; `breaking.rs`
  (`an_explosion_leaves_a_companion_one_hit_point`); `conversation.rs`
  (`nobody_talks_to_a_companion_who_lies`).

### 14.227 Water surfaces are painted in their water type's colour (2026-12-26, `fix219`, `layer-129`)

- **Placed water (`PWAT` -> `WATR`) on Target B.** `PWAT` meshes carry no diffuse
  texture in the source files, so the backdrop renderer drew them as flat white
  squares. Target B now resolves each placed water base's `DNAM` water-type
  reference to its `WATR` record and decodes its base opacity (`ANAM`) and visual
  properties block (shallow, deep, and reflection colours, reflectivity, Fresnel,
  and depth fog range) into `foundry_render::WaterLook`.
  - Outdoors, placed water is baked into translucent ground overlays clipped to
    where the terrain lies below the water plane, blending from shallow to deep
    colour by water depth with Schlick Fresnel grazing reflection and feathering
    at the shoreline.
  - Indoors, placed water is rasterized per backdrop window so submerged floor
    and static pixels below the water plane are tinted in the water colour while
    open water stays at depth zero so actors standing in the water remain
    visible.
  - Placed water adds no scenery placements, wall hexes, or blocked hexes;
    walkability and drinking (`fix161`) are unchanged.
- **Cell water (`HAS_WATER` + `XCLW` / `XCWT`) on Target B.** Cells carrying the
  `HAS_WATER` flag (`0x02`) now resolve their water height (`XCLW`, skipping
  sentinel values) and water type (`XCWT`, falling back to the worldspace water
  type and then the base default water record). Worldspace default water height
  is inherited only when the worldspace does not set the no-LOD-water flag
  (`0x10`).
  - Outdoors, `map-terrain` tints painted ground pixels strictly where the land
    lies below the cell water height before walkway/exit overlays and dithering.
  - Indoors, the backdrop renderer tints painted floor and static pixels strictly
    below the cell water height while leaving void pixels empty and skipping
    levels under the floor or at/above the storey ceiling cut, keeping standing
    actors visible at depth zero.
- **Target A unchanged.** Both reference areas (Goodsprings and Prospector
  Saloon) remain byte-identical (`0` differing files).
- **Tests:** `foundry_render::water::tests` (`2`),
  `map_terrain::tests::cell_water_tints_only_terrain_below_the_water_plane`,
  `map_slicer::tests::backdrop::{target_b_pwat_paints_coloured_translucent_water_only_where_ground_is_below, target_b_indoor_pwat_tints_submerged_floor_at_depth_zero_and_keeps_actor_visible, target_b_indoor_cell_water_ignores_levels_under_floor_or_above_cut_and_keeps_void_empty}`,
  and `mojave_convert::backdrop_stage::tests` (`8`).

### 14.231 Who takes part in a talk keeps his package until it ends (2026-12-26, `fix223`)

- **Observed.** At the Citadel Elder Lyons talks to Doctor Li and she walks off
  in the middle of it. When the talk is over she should greet the player, and
  she is not there: the main quest stopped at `MQ06`.
- **Cause.** A talk between two people (spec 7.3) held nobody. The first line
  sets the variable that Li's package asks for, so at the next choice she took
  the package after it, a day's work in the laboratory. The speaker's own lines
  ran on, but he too chose another package behind them.
- **Rule.** From the end of the approach to the last line both keep the package
  they have (`Gen::held_by_talk`, in `pk_tick`): none is chosen, and one is
  chosen at the first tick after the talk. The presence rule runs on, so a
  script's move is made; a package a script gives is taken at once.
- **Nobody is held for ever.** The one spoken to reads a global of his own
  (`..._TALK`, `package_bus::talk_global`): the game time at which the line
  after the next would be due. Each line sets it anew, the last sets it to 0. A
  talk that breaks off (a death, a fight, another storey) lets it run out within
  eight seconds, and a map entry clears it. A talk whose lines lead back to one
  another holds nobody longer than twice the time all its lines take.
- **How many** (`n45`). Talks in which a line before the last writes what a
  package condition of one of the two asks: in Fallout 3 32 of
  200 (27 pairs), the listener's in 10 of them; in New Vegas one of 37, two
  boomers' banter at Nellis. Main quests, Fallout 3: `CG02`, `CG03` (Dad and
  Jonas among them), `CG04`, `MQ04`, `MQ05` (Li and Garza, Dad and Li), `MQ07`,
  `MQ09`, and Lyons with Li at the Citadel. 50 and 4 talks can go round.
- **Not counted**: packages that change by the hour, or by what a stage's own
  script writes; the rule holds for them too.
- **Limit.** The package is kept, not the place: who wanders in his package
  wanders on while he is spoken to.

Tests (`tests/conversation.rs`):
`the_one_spoken_to_keeps_his_package_until_the_talk_ends`,
`the_speaker_keeps_his_package_until_the_talk_ends`,
`a_talk_that_breaks_off_holds_nobody`,
`a_script_takes_the_one_spoken_to_out_of_the_talk`,
`a_talk_that_goes_round_holds_nobody_for_ever`; all five fail without the rule.
Played: the list from the Citadel to Vault 87 passes; without the fix it fails
at Li's greeting.

### 14.219 Creatures and people cry in the second set of sounds (26 December 2026, `fix211` a)

The second, switchable layer of sounds (14.198) also holds what creatures and people cry. Fallout 1/2's set stays the default, the main layer does not change.

**Names.** The engine names a cry by the figure and two letters (SPEC-010 3.8) and has one file for a name, so a figure cries as the record most of its critters have (placed ones and those a script makes).

**Creatures.** From the record's own sound entries, through the template flag "use model and animation" and, when the record has none, the creature it inherits sounds from: idle `aa`, attack `aq` `ar`, hit `ao` `ap`, death `za` `zb`. Files of a folder are shared out among the two endings. A kind the record names no sound for stays silent, as without this layer (the figure names have no file in Fallout 2 or in the main layer): several source creatures (the mole rat among them) have no attack sound in the record, because their animations play it.

**People.** The `.ogg` of their voice type, copied as it is: hit and death lines of the general topic first, then the voice's own quests', never the lines about the player or friendly fire. A voice without such lines stays silent.

**Written and copied.** Creature sounds are written as ACM with our own writer, quieter by one figure per game (cries and idle sounds apart, median of the loudest 50 ms against Fallout 2's creatures). Voice is only copied. Files of equal bytes are one file under several names (hard links).

**Not converted:** punch contact (`zq` `zr`), dodge (`an`) and sounds played by animation keys. The figure names keep their prefix.

### 14.232 Who belongs to two enemies is nobody's enemy by them (2026-12-26, `fix224`, `layer-130`)

- **Observed.** Played from the beginning on the full build n45, New Vegas's
  opening ended in Caesar's tent: a fight broke out as the player came in. The
  Praetorians' `OnStartCombat` fails the Legion's quest and makes the Fort his
  enemy, and he died without having done anything.
- **Cause.** The rule of 14.143. Vulpes Inculta of the Fort belongs to the
  Legion and also to the faction of those who hate NCR armour, and the records
  call these two enemies. So the Praetorians, members of the Legion, found an
  enemy in their own officer, and he in them.
- **Rule** (`enemies::counting`). Two factions that the records call enemies
  say nothing of somebody whose own record puts him in both: neither counts
  for him here, he begins with nobody because of them and nobody with him. His
  other factions count as before, and so does a faction a script gives him.
- **How many.** By the records, 1 placed person in New Vegas and 2 in Fallout 3
  (the doctor and his creature at the Red Racer factory, who are both mutants
  and raiders).
- **Our reading**, not a wording of the source: that the officer stands beside
  the guards in peace is what the quest there needs.

Test: `who_belongs_to_two_enemies_is_nobodys_enemy_by_them` (`enemies.rs`).

### 14.234 Fast travel off keeps a town map that is the only way on (2026-12-26, `fix226`, `layer-131`)

- **Observed.** Once Caesar has given his order (`VMQ02` stage 5) the source
  switches fast travel off until it is carried out: the player walks down to
  the old building in the same worldspace. Here the Fort is two maps of one
  area, joined by the town map alone, and 14.115 takes a map's grids to it
  away. Nobody could reach the building: the main quest ended there.
- **Rule** (`sim::needs_the_town_map`). A map keeps these grids while fast
  travel is off when its area's town map holds a place that no chain of doors
  leads to from it. Everywhere else 14.115 holds as before.
- **How many.** 92 of 197 maps with such grids in New Vegas, 58 of 159 in
  Fallout 3; among them the outside of Hoover Dam, whose battles switch fast
  travel off too and whose two sides are joined the same way.
- **The price.** The town map has the engine's World button, so on these maps
  the player can still leave when the source would not let him.
- **Not covered.** A door on the chain may be locked; it counts as a way.

Test: `the_town_map_stays_open_where_no_door_leads_to_the_rest_of_the_place`
(`sim.rs`).

### 14.229 Shotguns behind plates, rigged computers, gas (2026-12-26, `fix221`, `layer-132`)

Three kinds of traps did nothing though their scripts ran.

- **A shot goes the way the gun points.** 14.184 kept a line's last hex and
  walked to it by the engine's direction to a far hex. That is one of six, so
  the walk bends: first along one side, then along the other, and it passed one
  hex beside the plate that sets the gun off. Seven of the 14 lines from guns to
  plates on Fallout 3's maps missed whoever stood on the plate; wires, wider than
  a hex, were hit all but once (one of the six in Oliver's office). The way
  is stored step by step now (`GunLine`, `codegen::guns`), ten steps a number.
- **It starts where the source has the gun.** Each thing goes to the middle of
  its own hex, and two steps from a plate that is enough to miss. The shot starts
  as far from the hex of what sets the gun off (its activation parent) as the gun
  is from it in the source, and on that thing's floor; where the two are more
  than a person's height apart, or nothing on the map sets it off, from the gun's
  own hex (`guns::start`, `guns::way`).
- **A thing only a variable names is activated.** A rigged computer is two
  things in one place. The use of the front does `set link to GetLinkedRef`,
  `link.Activate link 1`, and the back's program does the rest. A thing had a
  mailbox for that only when code named it; for a variable the engine's use was
  asked for, which it refuses to a thing that uses a thing. What a `ref` variable
  can hold in an `Activate`, and has an `OnActivate`, has a mailbox from now on,
  told by its number (`actor_state::activated_by_variable`, `held_things`).
- **Gas: a step.** 14.187 left out what a weapon sets off. A cloud now has its
  spatial script like a wire. It burns when who comes in has a weapon with a
  flame drawn (the script's own list), and not for a pistol or an empty hand:
  that is the source's rule. As there, whoever draws one while in it already
  does not light it.
- **Gas: a shot** (`shots_near`, `mzzzzzzzshot`). The engine tells no thing of a
  shot, but `HOOK_AFTERHITROLL` tells of each attack who makes it and at whom. The
  program there notes a shot with a weapon that some `OnHitWith` names, from
  where to where, and asks for a map update. In it each cloud's spatial script
  looks whether the straight line passes it, and the cloud's own program runs its
  `OnHitWith`. Everybody's shots count, those that miss too. The program and its
  four globals exist only where such a thing is placed.
- **Gas is no obstacle.** A cloud closed its hex like a crate, and the engine
  refused each shot through it as blocked. It has the flag of 14.187's low things
  (`treads::Kind::Cloud`), so people and shots go through it.
- **Limits.** A shot counts as far as whom it is aimed at, not beyond. Whether a
  burning cloud lights its neighbours is 14.193's matter.
  A script's own shot (14.184) lights nothing, nor does the cloud Raven Rock's
  laser wires make: it is not placed, so it has no spatial script and still blocks
  its hex. The burning an explosion leaves on people is not made.
- **On the maps.** Guns: Fallout 3 27 (14 behind plates), New Vegas 23 (no plate).
  Rigged computers: 12 and 3. Clouds: 436 on 42 maps, and 120 on 6, 101 of them in
  Vault 22, which has three more in its doors' way.
- **Seen in scene tests**, each with a control without the fix. Both plates of
  `fortba03` take 25 of 28 hit points; a rigged computer 15 in
  Fallout 3 and 18 in New Vegas, where a bunch of grenades near it went off too.
  A flamer lights the gas it is carried into, a pistol and an empty hand do not; a
  laser pistol's shot burns the three clouds it passes, a pistol's leaves them.
- **What else a variable's thing is.** The same rule reaches the landing controls
  of Fallout 3's vertibirds and the roulette tables of four casinos. Not played.
- Tests: `a_scripts_shot_hits_the_first_in_its_line`,
  `a_thing_in_a_variable_is_activated`, `a_shot_through_a_cloud_is_heard_by_it`
  (`triggers.rs`), `a_shot_goes_over_what_sets_the_gun_off`
  (`mojave-convert::guns`), `a_cloud_blocks_nobody` (`mojave-convert::treads`).

### 14.212 What a map's entry gives waits on a return (2026-12-26, `fix204`)

- **Observed.** Rotface in Freeside buys a hat after ten rumours: his `OnLoad`
  gives it, puts it on and notes that it is done. When the player came back
  the note was made and there was no hat, for good.
- **Cause.** While the engine puts a saved map back, `create_object_sid` makes
  nothing and returns 0 (SPEC-005, word `0x80B7`). `map_enter_p_proc` runs in
  that time, on every visit but the first.
- **Rule** (`codegen::entry_goods`). An `OnLoad` block, or a trigger volume's
  look for who stands in it, that gives, puts on or makes something
  (`AddItem`, `EquipItem`, `PlaceAtMe`, `PlaceLeveledActorAtMe`) runs at the
  entry of a first visit, as before. On a return the entry asks for a map
  update (`mod_request_map_update`) and the blocks run in it: a local counts
  two updates, the load's own and the one asked for, as for the player's
  arrival (14.109). All the blocks of such an event wait together, so their
  order stays.
- **How many** programs: 60 of 4,041 in Fallout 3 (58 volumes, 43 of them on
  Liberty Prime's march, `MQ11`; the hit squads' leader; the ballot box) and
  139 of 5,454 in New Vegas (135 volumes, most of them at Hoover Dam; Rotface,
  Veronica, the Strip's Securitrons, a Brotherhood locker). Lost before in
  play: eight places, counted one by one, none a step of a main quest.
- **Limit.** Told by the block's own words: a block that starts a stage whose
  script gives something does not wait; that script runs by itself later. In
  the moment before the update he stands there without it.

Tests: `tests/entry_goods.rs` (three) and
`a_volume_that_makes_a_thing_waits_on_a_return` (`tests/triggers.rs`); three of
the four fail without the rule, the fourth guards the blocks that make nothing.
Played: Rotface has the hat after a return; without the fix he has not.

### 14.233 Creatures of one look and two sizes no longer share their pictures (26 Dec 2026, `fix225`, `layer-133`)

**Finding.** Two builds of one area with one converter did not give the same
pictures of the fire gecko. Creatures that differ only in scale share a
skeleton, parts and animations. Each gets its own sprite set (the scale is in
the set's key), but the cache of single rendered animations under it
(`critters/anims/`) was keyed without the scale. The first set to render a clip
therefore drew it for every size. With one job that was always the same set, so
the output was equal from run to run and still wrong (the smaller creatures
drawn at the largest one's size); with several jobs it was whichever worker
came first, so it differed between runs. Looks in more than one size: 23 of 102
creature looks in New Vegas, 2 of 60 in Fallout 3.

**Rule.** The key of a creature's cached animation holds its rig and its scale.
The creature rules' version is now `creatures-5` (`CREATURE_RULES`, part of
creature set keys only), so that sets written before, which may hold another
size's frames, are not taken from an old output folder.
A person's keys
are unchanged.

Test: `a_clip_cached_at_one_scale_is_not_taken_for_another` (mojave-convert,
`tests/creatures.rs`): the synthetic beast at two scales in one output folder
is drawn as in a fresh one. It fails without the rule.

### 14.206 The Remnants arrive, companions stay (2026-12-25, `fix198`)

- `MoveToFade` is the short form of `MoveToMarkerWithFade` and was read as
  unknown: the Remnants were enabled and never moved to the dam, companions
  were not teleported for VMS21, Primm's deputy did not leave.
- `a.GetPlayerTeammate` is 1 when `a` is the object the party holds for its
  prototype (`party_member_obj`), and `a` is not the player. It read 0, so
  `GetPlayerTeammate == 0` was true of companions: at Oliver's arrival they
  were disabled and marked for deletion. The function used as a condition of
  a record is not covered.

### 14.115 Fast travel off closes the world map (2026-12-25, `fix106`, `layer-113`)

- `EnableFastTravel 0` sets one global, any other value clears it, and asks a
  map update. The second and third argument are not read.
- The map stage records each map's exit grids to the world map
  (`MapFacts::world_grids`). While the global is 1, the map's program moves
  each to a hex of its elevation that nobody walks on, and back afterwards
  (no engine word closes the world map).
- Doors, stairs and border strips to other maps stay as they are.

### 14.207 Weapons out, assault alarms, flight (2026-12-25, `fix199`)

- `IsWeaponOut`, `GetWeaponAnimType` and `IsWeaponInList` ask about the
  weapon somebody has out. Fallout 2 has no holster: the player's is what is
  in his active hand, and he puts it away by changing hands; anybody else's
  is what he holds while a fight runs. Empty hands and fists are 0.
  `GetWeaponAnimType` is the weapon record's animation type and 1. A weapon
  with no source record (one of Fallout 2's own) is not out. Inside a use
  with a weapon (14.118) the weapon used answers. One switch in
  `codegen/drawn.rs` reads all three as 0 again.
- `SendAssaultAlarm` over the player, or over the one who raises it: a named
  faction turns on the player, and the one who raises it attacks. Over
  anybody else it is not said.
- `ForceFlee` sets the engine's flight bit; a place it names is not used.
- Not answered: `IsSpellTarget` of the disguise effect (waits for fix194).

### 14.208 The player's enemies (2026-12-25, `fix200`)

- `SetPCEnemyOfFaction f 1` is `SetEnemy f PlayerFaction`; with 0 it makes
  the two neutral.
- `GetFactionRelation` with the player on one side is 0 neutral, 1 enemy,
  2 ally, 3 friend: a script's `SetEnemy`/`SetAlly` before the factions'
  records; an enemy when any faction of the other side is one. A person's
  factions are those of his record; a faction answers for itself. Without
  the player on a side it stays 0.
- `StopCombatAlarmOnActor` (`SCAOnActor`) ends the fight that runs: no alarm
  is kept here.
- `GetPlayerTeammate` is read as a condition too (14.206 left it out): two
  trade lines of New Vegas' followers asked it and were never said.

### 14.224 Helper shapes are not drawn (2026-12-25, `fix216`, `layer-119`)

- **The fault.** A shape with no texture, no shader property and no alpha
  property is one the source has nothing to draw with: the bones a cloth hangs
  on, a trap's trigger box, a collision outline. The renderer drew each with
  its white texel; the flag in Goodsprings stood in eleven white boxes.
- **What.** `skip_helper_shapes` of the slicer (`is_helper_shape`), on for both
  games: such a shape is left out of a mesh that has another shape to show,
  before the mesh is measured. In Fallout 3 that is 64 models of the 6,261 the
  world uses, in New Vegas 136 of 7,751.
- **Moves references.** Goodsprings; the owner allowed it (2026-12-25).
- **Not in it.** A mesh made of such shapes alone keeps them: the placed water
  surfaces (`PWAT`), which stay white where they are painted until water has a
  colour of its own, and one empty placeholder of a bus.
- Test: `helper_shapes_are_left_out_beside_a_shape_to_show`.

### 14.218 A door and a container sound like what they are (2026-12-25, `fix210`, `layer-112`)

- **The fault.** The engine names the sounds of a door and of a container by one
  letter of the prototype (`SODOORS?`, `IOCNTNR?`; SPEC-010 section 3.8). The
  converter wrote 0, which names no file: every door and container was silent.
- **The kind** is the source's own opening sound, by its file: the record's
  `SNAM` (nearly every door), else the start of the mesh's file name (nearly
  every container; the table follows the sounds in the meshes' own opening
  animations). 69 kinds of doors and 33 of containers, the same for both games.
- **The table** is `[openings]` of the rebalance files. A kind has two letters:
  the one of Fallout 2's doors (or containers) whose files it sounds like, and
  its own, under which the build puts copies of those files, unchanged. So a
  second set of sounds can tell the kinds apart, as with weapons (14.198). `-`
  as the first letter: none, silent (bags, as in Fallout 2). Which of Fallout 2's
  doors is most like a kind was chosen by picture and name, not by ear.
- **Who shares.** Doors have 59 letters; the ten rarest kinds (at most 12 placed)
  share the letter of Fallout 2's door.
- **What nothing tells** gets the plain wooden door, `plain_door`: 1 placed door
  in Fallout 3, 4 in New Vegas, no container. The map report counts them.
- **Prototypes.** Objects of one picture whose letters differ get a prototype
  each. Only a build with the loot stage writes letters; without it all stays 0.
- **Limits.** Fallout 2 has no locked sound for six of its doors and no unlock
  sound for seven, and neither for a grave: there it stays silent. A door with a
  picture of one frame is opened by the hand but not shut (14.70), so its closing
  sound is heard only when a script shuts it.
- Tests: `a_door_sounds_like_what_it_opens_with_in_the_source`,
  `the_openings_of_both_games_are_in_order` (`emit`),
  `doors_and_containers_bring_the_sounds_of_their_letter` (`map-builder`),
  `a_doors_own_letter_sounds_like_the_one_it_stands_for` (`mojave-convert`).

### 14.214 A step that did not happen does not pass (2026-12-25, `fix206`)

- **What was wrong.** `attack` with `mode` `punch` or `kick` sent that hit mode
  with the first request only. The engine's tactician then played the fight
  with whatever the active hand held: a pistol was fired, and the row said
  PASS. A `close` with no screen open said PASS too, so a search that opened
  nothing (the man was still alive) looked like one that had been made.
- **Attack.** An `attack` with a `mode` is played by the tool as `fight` with
  `mode` is: the attack on the target opens it, he goes on at the target while
  it stands, and every attack to the end has that mode. `left_` and `right_`
  modes make that hand the active one. The row fails when the mode cannot be
  used with what he holds, when he made no such attack, when a weapon fired in
  a fight of punches or kicks, and when the engine refused a shot. A target
  that falls to the opening blow is a fight won. Without `mode` an `attack` is
  what it was: his hand opens, the tactician goes on.
- **Blind fights.** The look program left out a step that names no item, and
  with it the people around him: a `fight` with `mode` and without
  `heal_below` saw no enemy, and he stood idle. It reads them now.
- **Close.** Fewer screens than `times` is a failure; `if_open` true says that
  none may be open. A click (`Take All`) cannot tell what it hit, so the
  `close` after it carries the check; `loot`, `barter` and `pickup` have their
  own.
- **Read back.** Of 2,200 lists none that was played used `mode`, only scenes.
  Of 1,620 result tables with 6,201 closes, 15 played runs had an empty one:
  11 searched a man who was alive (he kept his pistol and clothes), one was a
  trial, one a greeting that did not come (a case for `if_open`), and all others
  stand below a row that had failed already.
- Tests: `one_who_is_to_punch_or_kick_fires_no_weapon`,
  `an_attack_with_a_mode_keeps_to_it_and_to_the_hand_and_target_named`,
  `an_attack_with_a_mode_is_played_live_in_it_and_one_without_opens_with_his_hand`,
  `a_fight_that_names_no_item_still_reads_the_people` (`emit`).

### 14.209 Thin or rear-facing sprites and floor-spanning interactive objects (2026-12-25, `fix201`, `layer-124`)

- **Thin and rear-facing sprites (`foundry-render`, `map-slicer`).** At the default supersampled resolve threshold (`alpha_threshold = 0.5`, half of a pixel's sub-samples covered) and single-sided culling, two kinds of real meshes rendered with zero opaque pixels and were dropped as `empty render`:
  1. Sub-pixel thin props (such as cutlery, pencils, and surgical tools, ~0.7–1.1 source units wide, narrower than half a screen pixel) whose triangles cover fewer than half of the sub-samples in every pixel.
  2. Open-backed single-sided props mounted facing away from the isometric camera (such as a north-wall framed picture rotated 180° or an upturned utensil), whose visible face is backface-culled.
  - **Rule.** On Target B (`config.backdrop.is_some()`), when an item or container sprite (`Class::Sprite(Role::Item | Role::Container)`) with no floor bake produces zero opaque pixels on its normal canonical render, the slicer retries it once with `two_sided = true` and `alpha_threshold = Some(0.0)` (any pixel with at least one covered sub-sample resolves opaque at the un-premultiplied mean colour of its covered sub-samples, in both CPU and GPU backends; `CachedRenderer` hashes `alpha_threshold` only when set so normal cache keys do not change). Target A (`config.backdrop.is_none()`) reference builds keep their existing threshold unchanged. Meshes whose normal render already produces at least one opaque pixel never take the fallback, bare exit-door hit-planes (`Role::Door`) keep their `empty render` skip for `doors::exit_door_twins`, and genuinely transparent meshes (alpha-zero) still render empty and stay skipped as `empty render`.
- **Floor-spanning interactive objects (`mojave-convert`, `map-slicer`).**
  - **The fault.** An interactive object mounted on an upper storey's floor whose mesh also carries an under-floor shaft extending into the storey below (such as an animated desk covering a secret tunnel) had its bounding box span both storeys. `one_elevation_each` queried `handdown::home` with `[z_min, z_max]`, which saw `floor_z > z_min + 16` on the upper floor and assigned the object to the lower storey (dropping it from the upper run); Target B's `apply_backdrop` then computed `reference_elevation` from `transform.position` (the upper floor) and dropped it from the lower run, leaving zero copies anywhere (`not_placed`).
  - **Rule.** In `one_elevation_each`, when a reference's vertical bounds straddle its placement origin (`z[0] < origin_z && origin_z < z[1]`), its standing floor is queried from `[origin_z, z[1]]` first (falling back to `z` only if `OutOfReach`), so it stays on the storey its origin sits on and agrees with `reference_elevation`. On Target B interiors, interactive scenery sprites split indoors also drop triangles wholly below `interior.floor_band[0]` (`interior::split_between`), matching painted backdrop geometry so under-floor shafts do not hang below the upper floor.
