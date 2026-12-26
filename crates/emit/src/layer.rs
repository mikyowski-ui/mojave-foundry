//! The mod layer: a `vault-mod.toml` manifest and the files the layer
//! adds or replaces, written as a loose folder the engine mounts above
//! the game data (`vault_formats::mod_manifest::write_mod_folder`).
//!
//! **Re-run behaviour.** `write_mod_folder` refuses a non-empty
//! directory. [`ModLayer::write`] therefore replaces a previous output
//! only when the directory's own `vault-mod.toml` parses and carries this
//! layer's `id`; then it empties the directory and writes it afresh. Any
//! other non-empty directory (no manifest, an unreadable one, another id,
//! a symlink, a file) is refused with [`EmitError::ForeignOutput`] before
//! anything is touched. Everything that can be validated (the manifest
//! text, every path) is validated before the old output is removed.

use crate::EmitError;
use std::collections::BTreeMap;
use std::path::Path;
use vault_formats::VfsPath;
use vault_formats::fid::{ART_DIRECTORIES, CRITTER_CATEGORY, HEAD_CATEGORY};
use vault_formats::mod_manifest::{
    ART_INDEXES, ArtRegistration, CAPPED_ART_INDEXES, GlobalScriptRegistration, HookRegistration,
    MANIFEST, MAP_NUMBERS, MOD_API, MapRegistration, ModManifest, ModRegistry, PROTO_INDEXES,
    ProtoRegistration, README, ReaderRegistration, ScriptRegistration, TileRemapRegistration,
    is_list_name, write_mod_folder,
};
use vault_formats::pro::Category;
use vault_formats::reader::ReaderDefinition;
use vault_formats::tile_remap::TileRemap;
use vault_formats::{LstKind, LstTable};

/// A hub layer's `[enhanced] roof_peek` ([`ModLayer::set_hub`]).
pub const HUB_ROOF_PEEK: &str = "cursor_xray";
/// A hub layer's `[enhanced] camera_follow` ([`ModLayer::set_hub`]).
pub const HUB_CAMERA_FOLLOW: &str = "off";

/// A mod layer in memory.
#[derive(Debug, Clone)]
pub struct ModLayer {
    manifest: ModManifest,
    files: BTreeMap<String, Vec<u8>>,
    /// The hub's area number and the world size, when this is a hub layer
    /// ([`ModLayer::set_hub`]).
    hub: Option<(u32, [i32; 2])>,
}

impl ModLayer {
    /// A layer named `name` with manifest id `id` (`[a-z0-9_-]`, 1 to 32
    /// bytes) and version, at this engine's mod API ([`MOD_API`]).
    pub fn new(id: &str, name: &str, version: &str) -> Result<Self, EmitError> {
        Self::from_manifest(ModManifest {
            name: name.into(),
            id: Some(id.into()),
            api: Some(MOD_API),
            version: Some(version.into()),
            ..ModManifest::default()
        })
    }

    /// A layer from a complete manifest, which must carry an `id` (the
    /// re-run rule keys on it) and must write and parse back.
    pub fn from_manifest(manifest: ModManifest) -> Result<Self, EmitError> {
        if manifest.id.is_none() {
            return Err(EmitError::Manifest(
                "a layer needs an `id`; re-runs replace only their own output".into(),
            ));
        }
        manifest
            .to_toml()
            .map_err(|error| EmitError::Manifest(error.to_string()))?;
        Ok(Self {
            manifest,
            files: BTreeMap::new(),
            hub: None,
        })
    }

    /// Mark this as a hub layer whose `data/city.txt` holds the hub as area
    /// `area` ([`crate::city::write_city`]'s `CityWritten::area`), in a
    /// world of `world` pixels. [`ModLayer::write`] then refuses the layer
    /// unless the layer's `data/city.txt` and `data/maps.txt` parse, every
    /// entrance of that area names a `lookup_name` of a record whose map
    /// file is in the layer, each entrance's hex is 0 to 39999 (or -1, the
    /// header's entrance), and the area's picture row is registered.
    ///
    /// A hub layer also carries its play settings in the manifest's
    /// `[enhanced]` table ([`HUB_ROOF_PEEK`], [`HUB_CAMERA_FOLLOW`]): with
    /// the Enhanced preset and the unlocked view, the cursor X-ray dissolves
    /// the painted foreground (fade-bit pixels) of the groups in front of
    /// the hex under the pointer and lets the pick through them, so a person
    /// behind a whole building is seen and clicked from afar; the view does
    /// not jump to the player at every step. A key the manifest already
    /// sets is kept. Only a hub layer's manifest changes.
    pub fn set_hub(&mut self, area: u32, world: [i32; 2]) {
        self.hub = Some((area, world));
        let enhanced = self.manifest.enhanced.get_or_insert_with(Default::default);
        enhanced
            .roof_peek
            .get_or_insert_with(|| HUB_ROOF_PEEK.to_owned());
        enhanced
            .camera_follow
            .get_or_insert_with(|| HUB_CAMERA_FOLLOW.to_owned());
    }

    /// The hub area and world size [`ModLayer::set_hub`] recorded.
    pub fn hub(&self) -> Option<(u32, [i32; 2])> {
        self.hub
    }

    pub fn manifest(&self) -> &ModManifest {
        &self.manifest
    }

    /// The manifest's `id`.
    pub fn id(&self) -> &str {
        self.manifest.id.as_deref().unwrap_or_default()
    }

    /// Add or replace a file at `path` (any slash style or case; stored in
    /// the canonical lowercase form). The folder's own manifest and README
    /// cannot be added.
    pub fn insert(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), EmitError> {
        let canonical = self.check_insert(path)?;
        self.files.insert(canonical, bytes);
        Ok(())
    }

    /// What [`ModLayer::insert`] checks, without inserting: the canonical
    /// path, or the refusal `insert` would give.
    pub(crate) fn check_insert(&self, path: &str) -> Result<String, EmitError> {
        let canonical = VfsPath::new(path).map_err(|error| EmitError::Path {
            path: path.into(),
            message: error.to_string(),
        })?;
        let canonical = canonical.as_str().to_owned();
        // Compared without case: `README.txt` is not lowercase, and the
        // canonical path is.
        if [MANIFEST, README]
            .iter()
            .any(|own| own.eq_ignore_ascii_case(&canonical))
        {
            return Err(EmitError::Path {
                path: path.into(),
                message: "the folder's own file".into(),
            });
        }
        // A path that is also another path's folder cannot be written.
        if let Some(other) = self.folder_clash(&canonical) {
            return Err(EmitError::Path {
                path: path.into(),
                message: format!("{other} needs it as a file and a folder"),
            });
        }
        Ok(canonical)
    }

    /// The first file, in path order, that is a folder of `canonical` or
    /// that `canonical` is a folder of. Both kinds are found by lookup, not
    /// by scanning every file: a folder of `canonical` is one of its
    /// prefixes cut at a `/` (shortest first, which is also path order),
    /// and a file inside `canonical` is the first key from `canonical/` on,
    /// if it starts with it. Folders sort before files inside them, so the
    /// first folder found is the first clash in path order.
    fn folder_clash(&self, canonical: &str) -> Option<&str> {
        for (at, _) in canonical.match_indices('/') {
            if let Some((key, _)) = self.files.get_key_value(&canonical[..at]) {
                return Some(key);
            }
        }
        let inside = format!("{canonical}/");
        self.files
            .range(inside.clone()..)
            .next()
            .map(|(key, _)| key.as_str())
            .filter(|key| key.starts_with(&inside))
    }

    /// The layer's files, by canonical path.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }

    /// Register `maps/<file>` as map `number` (`[[maps]]`): the engine's
    /// allowed numbers are 66 to 65535, and under Fallout 2 at least the
    /// base map table's record count (SPEC-018 §4.8). The file need not be
    /// added first, but [`ModLayer::write`] requires it.
    pub fn register_map(&mut self, file: &str, number: u32) -> Result<(), EmitError> {
        if !MAP_NUMBERS.contains(&number) {
            return Err(EmitError::Manifest(format!(
                "map number {number} is outside {} to {}",
                MAP_NUMBERS.start(),
                MAP_NUMBERS.end()
            )));
        }
        let file = file.to_ascii_lowercase();
        if self
            .manifest
            .maps
            .iter()
            .any(|map| map.number == number || map.file == file)
        {
            return Err(EmitError::Manifest(format!(
                "map {file} or number {number} is already registered"
            )));
        }
        let mut manifest = self.manifest.clone();
        manifest.maps.push(MapRegistration { file, number });
        manifest
            .to_toml()
            .map_err(|error| EmitError::Manifest(error.to_string()))?;
        self.manifest = manifest;
        Ok(())
    }

    /// Replace the manifest with `manifest` extended by `change`, kept only
    /// if the result writes and parses back (`ModManifest::to_toml` does
    /// that) and its registrations do not conflict
    /// (`ModRegistry::build`).
    fn amend(&mut self, change: impl FnOnce(&mut ModManifest)) -> Result<(), EmitError> {
        let mut manifest = self.manifest.clone();
        change(&mut manifest);
        manifest
            .to_toml()
            .map_err(|error| EmitError::Manifest(error.to_string()))?;
        ModRegistry::build([&manifest]).map_err(EmitError::Manifest)?;
        self.manifest = manifest;
        Ok(())
    }

    /// Register `scripts/<file>` as script list row `index` (`[[scripts]]`)
    /// with `local_vars` local variables, without replacing `scripts.lst`.
    /// **The engine refuses an index that is also a row of the
    /// `scripts.lst` it reads**, so [`ModLayer::write`] checks the layer's
    /// own `scripts/scripts.lst`, when it has one, and refuses such an
    /// index; a layer that ships a whole list needs no `[[scripts]]` rows.
    /// The file must be in the layer when it is written.
    pub fn register_script(
        &mut self,
        file: &str,
        index: u32,
        local_vars: u32,
    ) -> Result<(), EmitError> {
        let file = file.to_ascii_lowercase();
        self.amend(|manifest| {
            manifest.scripts.push(ScriptRegistration {
                file,
                index,
                local_vars,
            });
        })
    }

    /// Register `scripts/<file>` as a global script (`[[global_scripts]]`,
    /// SPEC-024a): its `start` runs once at setup and then every `repeat`
    /// steps (0 never again), and its `map_enter_p_proc`, `map_exit_p_proc`
    /// and `map_update_p_proc` run at those events. `kind` is 0 to 3. The
    /// manifest needs an `id` and an `api` (which [`ModLayer::new`] sets);
    /// the file must be in the layer when it is written.
    pub fn add_global_script(
        &mut self,
        file: &str,
        repeat: u32,
        kind: u32,
    ) -> Result<(), EmitError> {
        let file = file.to_ascii_lowercase();
        self.amend(|manifest| {
            manifest
                .global_scripts
                .push(GlobalScriptRegistration { file, repeat, kind });
        })
    }

    /// Attach `procedure` of `scripts/<file>` to the engine hook `point`
    /// (`[[hooks]]`, a public hook name such as `HOOK_CALCAPCOST`). The
    /// program must be in the layer when it is written, with a readable
    /// identifier table that holds the procedure (compared without case).
    pub fn add_hook(&mut self, point: &str, file: &str, procedure: &str) -> Result<(), EmitError> {
        let (point, file, procedure) = (
            point.to_owned(),
            file.to_ascii_lowercase(),
            procedure.to_owned(),
        );
        self.amend(|manifest| {
            manifest.hooks.push(HookRegistration {
                point,
                file,
                procedure,
            });
        })
    }

    /// Register reader `id` (`[[readers]]`, SPEC-024a section 2.6): write
    /// its definition file at `data/readers/<id>.toml` and its message file
    /// at `text/<language>/game/rdr_<id>.msg` ([`crate::reader`] notes the
    /// ids, the order and the rules), add both to the layer, and add the
    /// manifest row. A script opens it with `mod_reader_open`. A
    /// `[[readers]]` row makes the layer scripted, so the manifest scripting
    /// words load for every program of the layer.
    ///
    /// Refused (`EmitError::Reader` or `EmitError::Manifest`, the layer
    /// unchanged): every refusal of [`crate::reader::reader_files`], an id
    /// already registered, and either file already in the layer. Layers
    /// that register no reader are unchanged by this method's existence.
    pub fn register_reader(
        &mut self,
        id: &str,
        reader: &crate::reader::Reader,
        language: &str,
    ) -> Result<crate::reader::ReaderFiles, EmitError> {
        let files = crate::reader::reader_files(id, reader, language)?;
        if self.manifest.readers.iter().any(|row| row.id == id) {
            return Err(EmitError::Reader {
                id: id.to_owned(),
                message: "already registered".into(),
            });
        }
        let mut paths = Vec::new();
        for path in [&files.definition_path, &files.messages_path] {
            let canonical = self.check_insert(path)?;
            if self.files.contains_key(&canonical) {
                return Err(EmitError::Reader {
                    id: id.to_owned(),
                    message: format!("{canonical} is already in the layer"),
                });
            }
            paths.push(canonical);
        }
        let row = ReaderRegistration {
            id: id.to_owned(),
            file: paths[0].clone(),
        };
        self.amend(|manifest| manifest.readers.push(row))?;
        self.files
            .insert(paths[0].clone(), files.definition.clone().into_bytes());
        self.files.insert(paths[1].clone(), files.messages.clone());
        Ok(files)
    }

    /// What [`ModLayer::write`] checks about `[[readers]]`: each row's file
    /// is in the layer and the engine's parser accepts it.
    fn check_readers(&self) -> Result<(), EmitError> {
        for row in &self.manifest.readers {
            let bad = |message: String| {
                Err(EmitError::Reader {
                    id: row.id.clone(),
                    message,
                })
            };
            let Some(bytes) = self.files.get(&row.file) else {
                return bad(format!(
                    "{} is registered and is not in the layer",
                    row.file
                ));
            };
            let Ok(text) = std::str::from_utf8(bytes) else {
                return bad(format!("{} is not UTF-8 text", row.file));
            };
            if let Err(error) = ReaderDefinition::parse(text) {
                return bad(format!("{}: {error}", row.file));
            }
        }
        Ok(())
    }

    /// Remove every file whose canonical path `drop` selects (a writer
    /// replacing its own earlier output, such as `backdrop::write`).
    pub(crate) fn remove_where(&mut self, drop: impl Fn(&str) -> bool) {
        self.files.retain(|path, _| !drop(path));
    }

    /// Register `art/<directory>/<file>` as row `index` of art category
    /// `category`'s resolved list (`[[art]]`, `docs/extended-art-namespaces.md`
    /// section 3.4 at the pin), without replacing the list file. The FID of
    /// the row is [`crate::art_fid`]`(category, index)`.
    ///
    /// Refused (`EmitError::Manifest`, the layer unchanged): a category
    /// above 10; a `file` that is not a single list name of 1 to 12 bytes
    /// without space, comma, semicolon, TAB or folder (`mf000001.frm` is
    /// exactly 12); an index above 16,777,215, or above 4095 for critters
    /// and heads; a file not yet in the layer (add it first); an index
    /// inside the layer's own `art/<directory>/<directory>.lst` when it
    /// ships one (the engine wants an index at least the served list's
    /// length; a base list the layer does not replace is not known here);
    /// and a (category, index) registered twice. File names are
    /// lowercased. [`ModLayer::write`] checks the same again.
    pub fn register_art(&mut self, category: u8, file: &str, index: u32) -> Result<(), EmitError> {
        let row = ArtRegistration {
            category,
            file: file.to_ascii_lowercase(),
            index,
            fidgets: [0; 3],
        };
        self.check_art(&row)?;
        self.amend(|manifest| manifest.art.push(row))
    }

    /// Register `proto/<directory>/<file>` as prototype entry `index`
    /// (one-based) of `category` (`[[protos]]`), without replacing the
    /// prototype list; its PID is `category << 24 | index`
    /// ([`crate::proto::pid`]).
    ///
    /// Refused (`EmitError::Manifest`, the layer unchanged): a `file` that
    /// is not a `.pro` name without a space or folder; an index of 0 or
    /// above 16,777,215; a file not yet in the layer; a file whose stored
    /// PID (its first four bytes, big-endian) is not that PID; an index at
    /// or below the row count of the layer's own
    /// `proto/<directory>/<directory>.lst` when it ships one; and a
    /// (category, index) registered twice. [`ModLayer::write`] checks the
    /// same again.
    pub fn register_proto(
        &mut self,
        category: Category,
        file: &str,
        index: u32,
    ) -> Result<(), EmitError> {
        let row = ProtoRegistration {
            category: category as u8,
            file: file.to_ascii_lowercase(),
            index,
        };
        self.check_proto(&row)?;
        self.amend(|manifest| manifest.protos.push(row))
    }

    /// Register the `VTLX` sidecar at layer path `file` as the tile remap of
    /// `maps/<map>` (`[[tile_remap]]`). Both must already be in the layer,
    /// and the sidecar must read back through the engine's
    /// `TileRemap::parse` ([`crate::tile_remap::bytes`] writes one).
    /// Refused (`EmitError::Manifest`, the layer unchanged): a `map` that
    /// is not a `.map` file name without a folder, either file missing, a
    /// sidecar that does not parse, and a second remap for one map.
    /// [`ModLayer::write`] checks the same again.
    pub fn add_tile_remap(&mut self, map: &str, file: &str) -> Result<(), EmitError> {
        let path = VfsPath::new(file).map_err(|error| EmitError::Path {
            path: file.into(),
            message: error.to_string(),
        })?;
        let row = TileRemapRegistration {
            map: map.to_ascii_lowercase(),
            file: path.as_str().to_owned(),
        };
        self.check_tile_remap(&row)?;
        self.amend(|manifest| manifest.tile_remaps.push(row))
    }

    /// The rows of the layer's own list file at `path`, if it ships one.
    fn own_rows(&self, path: &str, kind: LstKind) -> Result<Option<usize>, EmitError> {
        self.files
            .get(path)
            .map(|bytes| Ok(LstTable::parse(bytes, kind)?.entries().len()))
            .transpose()
    }

    fn check_art(&self, row: &ArtRegistration) -> Result<(), EmitError> {
        let bad = |message: String| Err(EmitError::Manifest(format!("[[art]]: {message}")));
        let Some(directory) = ART_DIRECTORIES.get(usize::from(row.category)) else {
            return bad(format!("art category {} is outside 0 to 10", row.category));
        };
        if !is_list_name(&row.file) {
            return bad(format!(
                "{:?} is not a single list name of 1 to 12 bytes without space, comma, \
                 semicolon, TAB or folder",
                row.file
            ));
        }
        let capped = matches!(row.category, CRITTER_CATEGORY | HEAD_CATEGORY);
        let range = if capped {
            CAPPED_ART_INDEXES
        } else {
            ART_INDEXES
        };
        if !range.contains(&row.index) {
            return bad(format!(
                "{directory} row {} is outside {} to {}",
                row.index,
                range.start(),
                range.end()
            ));
        }
        let path = format!("art/{directory}/{}", row.file);
        if !self.files.contains_key(&path) {
            return bad(format!(
                "{directory} row {} names {path}, which is not in the layer",
                row.index
            ));
        }
        let list = format!("art/{directory}/{directory}.lst");
        if let Some(rows) = self.own_rows(&list, LstKind::Art)?
            && (row.index as usize) < rows
        {
            return bad(format!(
                "{directory} row {} is inside the layer's {list} ({rows} rows)",
                row.index
            ));
        }
        Ok(())
    }

    fn check_proto(&self, row: &ProtoRegistration) -> Result<(), EmitError> {
        let bad = |message: String| Err(EmitError::Manifest(format!("[[protos]]: {message}")));
        let category = Category::from_pid(u32::from(row.category) << 24)
            .map_err(|error| EmitError::Manifest(format!("[[protos]]: {error}")))?;
        let directory = category.directory();
        let valid = row.file.ends_with(".pro")
            && !row.file.contains(['/', '\\', ' '])
            && VfsPath::new(&row.file).is_ok();
        if !valid {
            return bad(format!(
                "{:?} is not a .pro file name without a space or folder",
                row.file
            ));
        }
        if !PROTO_INDEXES.contains(&row.index) {
            return bad(format!(
                "{directory} entry {} is outside {} to {}",
                row.index,
                PROTO_INDEXES.start(),
                PROTO_INDEXES.end()
            ));
        }
        let pid = (u32::from(row.category) << 24) | row.index;
        let path = format!("proto/{directory}/{}", row.file);
        let Some(bytes) = self.files.get(&path) else {
            return bad(format!(
                "{directory} entry {} names {path}, which is not in the layer",
                row.index
            ));
        };
        let stored = bytes
            .get(..4)
            .map(|word| u32::from_be_bytes([word[0], word[1], word[2], word[3]]));
        if stored != Some(pid) {
            return bad(format!(
                "{path} stores PID {}, and entry {} of {directory} is {pid:#010x}",
                stored.map_or("none".into(), |pid| format!("{pid:#010x}")),
                row.index
            ));
        }
        let list = format!("proto/{directory}/{directory}.lst");
        if let Some(rows) = self.own_rows(&list, LstKind::Prototype)?
            && (row.index as usize) <= rows
        {
            return bad(format!(
                "{directory} entry {} is inside the layer's {list} ({rows} rows)",
                row.index
            ));
        }
        Ok(())
    }

    fn check_tile_remap(&self, row: &TileRemapRegistration) -> Result<(), EmitError> {
        let bad = |message: String| Err(EmitError::Manifest(format!("[[tile_remap]]: {message}")));
        let valid = row.map.ends_with(".map")
            && !row.map.contains(['/', '\\'])
            && VfsPath::new(&row.map).is_ok();
        if !valid {
            return bad(format!(
                "{:?} is not a .map file name without a folder",
                row.map
            ));
        }
        let map = format!("maps/{}", row.map);
        if !self.files.contains_key(&map) {
            return bad(format!("{map} is not in the layer"));
        }
        let Some(sidecar) = self.files.get(&row.file) else {
            return bad(format!(
                "the remap of {map}, {}, is not in the layer",
                row.file
            ));
        };
        TileRemap::parse(sidecar).map_err(|error| {
            EmitError::Manifest(format!("[[tile_remap]]: {}: {error}", row.file))
        })?;
        Ok(())
    }

    /// What [`ModLayer::write`] checks about `[[art]]`, `[[protos]]` and
    /// `[[tile_remap]]`: what registration checked, against the files the
    /// layer holds now.
    fn check_rows(&self) -> Result<(), EmitError> {
        for row in &self.manifest.art {
            self.check_art(row)?;
        }
        for row in &self.manifest.protos {
            self.check_proto(row)?;
        }
        for row in &self.manifest.tile_remaps {
            self.check_tile_remap(row)?;
        }
        Ok(())
    }

    /// What [`ModLayer::write`] checks about scripts: every registered file
    /// is in the layer, no registered index is a row of the layer's own
    /// `scripts/scripts.lst`, and every hook's procedure is in its program.
    fn check_scripts(&self) -> Result<(), EmitError> {
        let bad = |message: String| Err(EmitError::Manifest(message));
        let manifest = &self.manifest;
        let files = manifest
            .scripts
            .iter()
            .map(|script| &script.file)
            .chain(manifest.global_scripts.iter().map(|script| &script.file))
            .chain(manifest.hooks.iter().map(|hook| &hook.file));
        for file in files {
            let path = format!("scripts/{file}");
            if !self.files.contains_key(&path) {
                return bad(format!("{path} is registered and is not in the layer"));
            }
        }
        if !manifest.scripts.is_empty()
            && let Some(list) = self.files.get("scripts/scripts.lst")
        {
            let rows = LstTable::parse(list, LstKind::Script)?.entries().len();
            for script in &manifest.scripts {
                if (script.index as usize) < rows {
                    return bad(format!(
                        "script index {} is a row of the layer's scripts.lst ({rows} rows); \
                         the engine refuses it",
                        script.index
                    ));
                }
            }
        }
        for hook in &manifest.hooks {
            let program = &self.files[&format!("scripts/{}", hook.file)];
            let names = crate::int::procedure_names(program).map_err(|error| {
                EmitError::Manifest(format!(
                    "hook {}: scripts/{} is not a readable program: {}",
                    hook.point, hook.file, error.message
                ))
            })?;
            if !names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(hook.procedure.as_bytes()))
            {
                return bad(format!(
                    "hook {} names procedure {} and scripts/{} has no such procedure",
                    hook.point, hook.procedure, hook.file
                ));
            }
        }
        Ok(())
    }

    /// The manifest text `write` stores.
    pub fn manifest_text(&self) -> Result<String, EmitError> {
        self.manifest
            .to_toml()
            .map_err(|error| EmitError::Manifest(error.to_string()))
    }

    /// Write the folder at `dir` (see the module notes for re-runs).
    /// Identical layers give byte-identical folders.
    pub fn write(&self, dir: &Path) -> Result<(), EmitError> {
        self.manifest_text()?;
        for map in &self.manifest.maps {
            let path = format!("maps/{}", map.file);
            if !self.files.contains_key(&path) {
                return Err(EmitError::Manifest(format!(
                    "map {} is registered and {path} is not in the layer",
                    map.number
                )));
            }
        }
        let files: Vec<(String, Vec<u8>)> = self
            .files
            .iter()
            .map(|(path, bytes)| (path.clone(), bytes.clone()))
            .collect();
        self.check_scripts()?;
        self.check_rows()?;
        self.check_readers()?;
        if let Some((area, world)) = self.hub {
            crate::city::check_layer(&self.files, &self.manifest.art, area, world)?;
        }
        self.prepare(dir)?;
        write_mod_folder(dir, &self.manifest, &files).map_err(|error| EmitError::io(dir, error))
    }

    /// Verify that `dir` is safe to write a layer with `expected_id` into,
    /// without removing or modifying any files: passes when `dir` is absent,
    /// an empty directory, or a directory whose `vault-mod.toml` carries
    /// `expected_id`; refuses anything else with [`EmitError::ForeignOutput`].
    pub fn check_output_dir(dir: &Path, expected_id: &str) -> Result<(), EmitError> {
        let foreign = |reason: String| EmitError::ForeignOutput {
            dir: dir.to_path_buf(),
            reason,
        };
        let metadata = match std::fs::symlink_metadata(dir) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(EmitError::io(dir, error)),
        };
        if !metadata.is_dir() {
            return Err(foreign("it is not a plain directory".into()));
        }
        let mut entries = std::fs::read_dir(dir).map_err(|error| EmitError::io(dir, error))?;
        if entries
            .next()
            .transpose()
            .map_err(|error| EmitError::io(dir, error))?
            .is_none()
        {
            return Ok(());
        }
        let manifest_path = dir.join(MANIFEST);
        let text = match std::fs::read_to_string(&manifest_path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(foreign(format!("it is not empty and holds no {MANIFEST}")));
            }
            Err(error) => return Err(EmitError::io(manifest_path, error)),
        };
        let existing = ModManifest::parse(&text)
            .map_err(|error| foreign(format!("its {MANIFEST} does not parse: {error}")))?;
        if existing.id.as_deref() != Some(expected_id) {
            return Err(foreign(format!(
                "its {MANIFEST} has id {:?}, and this layer is {:?}",
                existing.id, expected_id
            )));
        }
        Ok(())
    }

    /// Leave `dir` absent or empty, or refuse it.
    fn prepare(&self, dir: &Path) -> Result<(), EmitError> {
        Self::check_output_dir(dir, self.id())?;
        let entries: Vec<_> = match std::fs::read_dir(dir) {
            Ok(rd) => rd
                .collect::<Result<_, _>>()
                .map_err(|error| EmitError::io(dir, error))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(EmitError::io(dir, error)),
        };
        // Ours: empty it, in sorted order.
        let mut paths: Vec<_> = entries.into_iter().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            let kind =
                std::fs::symlink_metadata(&path).map_err(|error| EmitError::io(&path, error))?;
            let removed = if kind.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            removed.map_err(|error| EmitError::io(&path, error))?;
        }
        Ok(())
    }
}
