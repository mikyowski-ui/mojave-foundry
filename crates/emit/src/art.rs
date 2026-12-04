//! Art lists and the FID budget.
//!
//! An art identifier (FID) holds its list index in 12 bits, so one
//! `art/<category>/<category>.lst` addresses at most 4,096 entries. A mod
//! layer cannot append to a list: a layer's copy replaces the base copy
//! whole. So an [`ArtList`] starts from the base game's list bytes, keeps
//! them unchanged, and appends.
//!
//! **Standalone lists.** For a demonstration layer the owner approved
//! (2026-11-22) a walls list and a floor-tile list that do not start from
//! the base lists: [`ArtList::standalone`] keeps only the base entries the
//! engine gives a meaning by position ([`standalone_reserved`]) and leaves
//! the rest of the 4,096 to the layer. Stock maps then show the wrong art
//! while such a layer is mounted.
//!
//! **Spill (opt in, off by default).** The engine at the pin resolves a
//! list longer than 4,096 rows: the list file as the layer ships it, then
//! `[[art]]` rows registered at explicit indexes past it, and a row of 4096
//! or more is addressed by an extended identifier ([`art_fid`];
//! `docs/extended-art-namespaces.md` section 3.2). [`ArtList::with_spill`]
//! turns that on for one list: once the list file holds 4,096 rows, a new
//! name is not appended to the file but kept as a *spilled* row (4096,
//! 4097, ... in push order), and [`ArtList::register_spilled`] writes those
//! rows as `[[art]]` entries. Critter and head lists never spill (their
//! identifiers have no room for a wider row). With spill off every byte and
//! every error is what it was.
//!
//! What a caller does, in order, for a list with spill on:
//!
//! 1. [`ArtList::push_row`] (or [`ArtList::push_fid`]) for each name,
//!    instead of [`ArtList::push`] and [`ArtList::fid`] (which never
//!    spill); a spilled name must be a single list name of 1 to 12 bytes
//!    (`mf000001.frm` is 12);
//! 2. use the returned FID ([`art_fid`] of the row: plain below 4096,
//!    extended from 4096) in every prototype art field
//!    (`proto::ProtoCommon::fid`, `ItemStats::inventory_art`) and map
//!    object art field that names the entry, exactly as a plain FID is
//!    used;
//! 3. add each art file to the layer at `art/<directory>/<name>`;
//! 4. add the list file ([`ArtList::to_bytes`], at most 4,096 rows) at
//!    [`ArtList::list_path`];
//! 5. call [`ArtList::register_spilled`] with the layer, after steps 3 and
//!    4 (registration checks that each file is in the layer and that each
//!    index is past the shipped list).
//!
//! Budgets: [`ArtList::len`] and [`ArtList::remaining`] keep describing the
//! list file; [`ArtList::rows`] counts the spilled rows too, and
//! [`ArtList::reserve`] allows rows past 4,096 when spill is on.

use crate::{EmitError, ModLayer, lst};
use vault_formats::fid::{
    ALIASED_ANIMATIONS, ART_DIRECTORIES, CRITTER_CATEGORY, HEAD_CATEGORY, MAX_EXTENDED_ROW,
    PLAIN_ROWS, critter_suffix,
};
use vault_formats::mod_manifest::{ArtRegistration, is_list_name};
use vault_formats::{ArtCatalog, Fid, LstKind, LstTable};

/// The most entries a FID can address: indexes 0 to 4,095.
pub const FID_INDEX_CAP: usize = 1 << 12;

/// The canonical art identifier of row `row` of art category `category`
/// (0 `items` to 10 `skilldex`), animation, weapon and selector 0, as the
/// engine's `ArtCatalog::canonical_fid` gives it: the plain FID
/// (`Fid::try_new`) for a row below 4096, and for a row of 4096 to
/// 16,777,215 in a category other than critters (1) and heads (8) the
/// extended FID (`Fid::extended`): `0x80000000 | category << 24 | row`.
/// Refused: a category above 10, a critter or head row of 4096 or more,
/// and a row above 16,777,215.
///
/// An extended FID resolves only while the category's resolved list (the
/// list file plus its `[[art]]` rows) has more than 4,096 rows.
pub fn art_fid(category: u8, row: u32) -> Result<Fid, EmitError> {
    let made = if row < PLAIN_ROWS {
        Fid::try_new(category, row, 0, 0, 0)
    } else {
        Fid::extended(category, row)
    };
    made.map_err(|error| EmitError::Art(format!("category {category} row {row}: {error}")))
}

/// `art/walls`.
pub const WALL_CATEGORY: u8 = 3;
/// `art/tiles`.
pub const TILE_CATEGORY: u8 = 4;
/// Floor and roof tile index 1 is the ordinary blank tile: a cleared tile
/// pair is `(1, 1)` and roof index 1 is never drawn, while floor index 1
/// is drawn like any other floor (SPEC-003 §2.8). Index 0 precedes it, so
/// the first two positions are kept.
pub const RESERVED_TILE_ENTRIES: usize = 2;

/// How many leading base entries a standalone list of `category` keeps:
/// [`RESERVED_TILE_ENTRIES`] for `art/tiles`, none for `art/walls` (the
/// engine resolves a wall FID by its list index alone and gives no wall
/// index a meaning of its own). `None` for every other list, which a
/// layer may only extend.
pub fn standalone_reserved(category: u8) -> Option<usize> {
    match category {
        WALL_CATEGORY => Some(0),
        TILE_CATEGORY => Some(RESERVED_TILE_ENTRIES),
        _ => None,
    }
}

/// One category's art list: the base bytes plus appended names, and with
/// spill on (see the module notes) the rows past the file.
#[derive(Debug, Clone)]
pub struct ArtList {
    category: u8,
    bytes: Vec<u8>,
    /// Each position's name, as the engine reads it (`None` for a line
    /// the parser withheld a name from).
    names: Vec<Option<Vec<u8>>>,
    /// Whether names past row 4,095 become spilled rows.
    spill: bool,
    /// Rows 4096 onward, lowercase, in row order.
    spilled: Vec<String>,
}

impl ArtList {
    /// An empty list for `category` (0 `items` to 10 `skilldex`).
    pub fn new(category: u8) -> Result<Self, EmitError> {
        Self::from_base(category, &[])
    }

    /// Start from the base game's list bytes, which are kept byte for
    /// byte. A base list already over the cap is an error.
    pub fn from_base(category: u8, base: &[u8]) -> Result<Self, EmitError> {
        let directory = directory(category)?;
        let table = LstTable::parse(base, LstKind::Art)?;
        let names: Vec<Option<Vec<u8>>> = table
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        if names.len() > FID_INDEX_CAP {
            return Err(EmitError::FidBudget {
                category: directory,
                cap: FID_INDEX_CAP,
                requested: names.len(),
            });
        }
        let bytes = lst::terminate_list(base, LstKind::Art, names.len())?;
        Ok(Self {
            category,
            bytes,
            names,
            spill: false,
            spilled: Vec::new(),
        })
    }

    /// This list with spill on or off (see the module notes). Refused for
    /// the critter and head lists when `spill` is true.
    pub fn with_spill(mut self, spill: bool) -> Result<Self, EmitError> {
        if spill && matches!(self.category, CRITTER_CATEGORY | HEAD_CATEGORY) {
            return Err(EmitError::Art(format!(
                "{} rows past 4,095 have no identifier; that list cannot spill",
                directory(self.category)?
            )));
        }
        if !spill && !self.spilled.is_empty() {
            return Err(EmitError::Art(format!(
                "{} already holds {} spilled rows",
                self.list_path(),
                self.spilled.len()
            )));
        }
        self.spill = spill;
        Ok(self)
    }

    /// Whether spill is on.
    pub fn spills(&self) -> bool {
        self.spill
    }

    /// The row of `name`, appending it to the file while the file has
    /// fewer than 4,096 rows, and with spill on keeping it as the next
    /// spilled row after that. Names compare without ASCII case, the
    /// spilled rows after the file's (the last match wins, as for
    /// [`ArtList::find`]). Refused: a name the list format cannot hold, a
    /// spilled name that is not a single list name of 1 to 12 bytes, and
    /// with spill off a row past 4,095 ([`EmitError::FidBudget`], as
    /// [`ArtList::push`]).
    pub fn push_row(&mut self, name: &str) -> Result<u32, EmitError> {
        if let Some(row) = self.find_row(name) {
            return Ok(row);
        }
        if self.names.len() < FID_INDEX_CAP || !self.spill {
            return self.push(name).map(u32::from);
        }
        let row = self.rows();
        if row > MAX_EXTENDED_ROW as usize {
            return Err(EmitError::Art(format!(
                "{} would need row {row}; an extended identifier reaches {MAX_EXTENDED_ROW}",
                self.list_path()
            )));
        }
        if !is_list_name(name) {
            return Err(EmitError::Art(format!(
                "{name:?} would be spilled row {row} of {}, and an `[[art]]` file is a single \
                 list name of 1 to 12 bytes without space, comma, semicolon or TAB",
                self.list_path()
            )));
        }
        self.spilled.push(name.to_ascii_lowercase());
        Ok(row as u32)
    }

    /// [`ArtList::push_row`], returning the row's canonical FID
    /// ([`art_fid`]).
    pub fn push_fid(&mut self, name: &str) -> Result<Fid, EmitError> {
        let row = self.push_row(name)?;
        art_fid(self.category, row)
    }

    /// The canonical FID ([`art_fid`]) of a row the list holds, the file's
    /// or a spilled one.
    pub fn row_fid(&self, row: u32) -> Result<Fid, EmitError> {
        if row as usize >= self.rows() {
            return Err(EmitError::Art(format!(
                "{} has {} rows, not row {row}",
                self.list_path(),
                self.rows()
            )));
        }
        art_fid(self.category, row)
    }

    /// The last row, file or spilled, whose name equals `name` without
    /// ASCII case.
    pub fn find_row(&self, name: &str) -> Option<u32> {
        if let Some(at) = self
            .spilled
            .iter()
            .rposition(|spilled| spilled.eq_ignore_ascii_case(name))
        {
            return Some((FID_INDEX_CAP + at) as u32);
        }
        self.find(name).map(u32::from)
    }

    /// The spilled rows as `(row, name)`, ascending.
    pub fn spilled(&self) -> impl Iterator<Item = (u32, &str)> {
        self.spilled
            .iter()
            .enumerate()
            .map(|(at, name)| ((FID_INDEX_CAP + at) as u32, name.as_str()))
    }

    /// Rows of the resolved list this layer gives: the file's and the
    /// spilled ones.
    pub fn rows(&self) -> usize {
        self.names.len() + self.spilled.len()
    }

    /// The spilled rows as manifest rows.
    pub fn registrations(&self) -> Vec<ArtRegistration> {
        self.spilled()
            .map(|(index, file)| ArtRegistration {
                category: self.category,
                file: file.to_owned(),
                index,
                fidgets: [0; 3],
            })
            .collect()
    }

    /// Register every spilled row on `layer` as `[[art]]` (step 5 of the
    /// module notes). A row the layer already registers with the same file
    /// is left as it is, so calling this again after more pushes adds only
    /// the new rows.
    pub fn register_spilled(&self, layer: &mut ModLayer) -> Result<(), EmitError> {
        for row in self.registrations() {
            let known = layer.manifest().art.iter().any(|art| {
                (art.category, art.index) == (row.category, row.index) && art.file == row.file
            });
            if !known {
                layer.register_art(row.category, &row.file, row.index)?;
            }
        }
        Ok(())
    }

    /// Start from the first `keep` entries of the base list (all of them
    /// when it has fewer), kept byte for byte, and drop the rest.
    pub fn from_base_prefix(category: u8, base: &[u8], keep: usize) -> Result<Self, EmitError> {
        directory(category)?;
        let table = LstTable::parse(base, LstKind::Art)?;
        let entries = &table.entries()[..keep.min(table.entries().len())];
        // Each position's bytes in `base`: its read, plus one when a CRLF
        // ended it (the reader turns CRLF into LF; a CR before an LF always
        // goes that way).
        let mut end = 0;
        for entry in entries {
            let mut length = entry.raw.len();
            if entry.raw.ends_with(b"\n") && base.get(end + length - 1) == Some(&b'\r') {
                length += 1;
            }
            end += length;
        }
        let prefix = base.get(..end).ok_or_else(|| EmitError::Lst {
            line: entries.len(),
            message: "the base list's kept entries run past its end".into(),
        })?;
        let kept = LstTable::parse(prefix, LstKind::Art)?;
        if kept.entries() != entries {
            return Err(EmitError::Lst {
                line: entries.len(),
                message: "the base list's first entries do not read back alone".into(),
            });
        }
        Self::from_base(category, prefix)
    }

    /// A standalone list (see the module notes): the base entries
    /// [`standalone_reserved`] names, then the layer's own. Refused for a
    /// list that has no standalone form.
    pub fn standalone(category: u8, base: &[u8]) -> Result<Self, EmitError> {
        let name = directory(category)?;
        let keep = standalone_reserved(category).ok_or_else(|| EmitError::Path {
            path: format!("art/{name}/{name}.lst"),
            message: "only the walls and tiles lists have a standalone form".into(),
        })?;
        Self::from_base_prefix(category, base, keep)
    }

    pub fn category(&self) -> u8 {
        self.category
    }

    /// `art/<directory>/<directory>.lst`.
    pub fn list_path(&self) -> String {
        let directory = ART_DIRECTORIES[usize::from(self.category)];
        format!("art/{directory}/{directory}.lst")
    }

    /// The index of `name`, appending it when the list lacks it. Names
    /// compare without ASCII case, as the engine's file lookup does; when
    /// the base holds a name more than once, the last row is returned
    /// (`ArtCatalog::last_row`). Appending past 4,096 entries is
    /// [`EmitError::FidBudget`].
    pub fn push(&mut self, name: &str) -> Result<u16, EmitError> {
        if let Some(index) = self.find(name) {
            return Ok(index);
        }
        let line =
            lst::encode_line(&lst::LstLine::art(name)).map_err(|message| EmitError::Lst {
                line: self.names.len() + 1,
                message,
            })?;
        if self.names.len() >= FID_INDEX_CAP {
            return Err(EmitError::FidBudget {
                category: directory(self.category)?,
                cap: FID_INDEX_CAP,
                requested: self.names.len() + 1,
            });
        }
        self.bytes.extend_from_slice(&line);
        self.names.push(Some(name.as_bytes().to_vec()));
        Ok((self.names.len() - 1) as u16)
    }

    /// Check up front that `count` more names would fit, so a caller can
    /// fail before doing any work. With spill on, rows past 4,096 fit up to
    /// the extended identifier's last row.
    pub fn reserve(&self, count: usize) -> Result<(), EmitError> {
        if self.spill {
            let requested = self.rows().saturating_add(count);
            if requested > MAX_EXTENDED_ROW as usize + 1 {
                return Err(EmitError::FidBudget {
                    category: directory(self.category)?,
                    cap: MAX_EXTENDED_ROW as usize + 1,
                    requested,
                });
            }
            return Ok(());
        }
        let requested = self.names.len().saturating_add(count);
        if requested > FID_INDEX_CAP {
            return Err(EmitError::FidBudget {
                category: directory(self.category)?,
                cap: FID_INDEX_CAP,
                requested,
            });
        }
        Ok(())
    }

    /// The last index whose name equals `name` without ASCII case.
    pub fn find(&self, name: &str) -> Option<u16> {
        self.names
            .iter()
            .rposition(|entry| {
                entry
                    .as_deref()
                    .is_some_and(|entry| entry.eq_ignore_ascii_case(name.as_bytes()))
            })
            .map(|index| index as u16)
    }

    /// Entries of the list file, base and appended (spilled rows are
    /// [`ArtList::rows`]).
    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// How many more entries fit under the cap.
    pub fn remaining(&self) -> usize {
        FID_INDEX_CAP.saturating_sub(self.names.len())
    }

    /// The list file's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    /// The plain FID of entry `index` (animation, weapon and selector 0),
    /// through `Fid::new`.
    pub fn fid(&self, index: u16) -> Fid {
        Fid::new(self.category, index, 0, 0, 0)
    }

    /// The art file's VFS path for `fid`, through `ArtCatalog::path` over
    /// this list and its spilled rows (registered as the engine registers
    /// `[[art]]` rows), so an extended FID resolves as it will at run time.
    pub fn path(&self, fid: Fid) -> Result<String, EmitError> {
        let mut catalog = ArtCatalog::default();
        catalog.insert(self.category, LstTable::parse(&self.bytes, LstKind::Art)?);
        catalog
            .register(&self.registrations())
            .map_err(EmitError::Art)?;
        catalog.path(fid).map_err(|error| EmitError::Path {
            path: format!("{fid:?}"),
            message: error.to_string(),
        })
    }
}

/// `art/critters/critters.lst`.
pub const CRITTER_LIST_PATH: &str = "art/critters/critters.lst";
/// The longest stem [`CritterList::append`] accepts: with a two-letter
/// animation suffix and `.frm` the file name stays within 14 bytes.
pub const CRITTER_STEM_BYTES: usize = 8;

/// What a critter FID resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CritterArt {
    pub fid: Fid,
    /// `<stem><two letters>.frm`, as `ArtCatalog::filename` gives it.
    pub file_name: String,
    /// `art/critters/<file_name>`, as `ArtCatalog::path` gives it.
    pub path: String,
}

/// The FID of critter art row `row` for `animation` (0 stand, 1 walk, ...)
/// with weapon code `weapon` (0 unarmed, up to 10), through `Fid::new`.
/// Refused: a row above 4,095, and an animation and weapon pair that
/// `critter_suffix` has no file name for.
pub fn critter_fid(row: u16, animation: u8, weapon: u8) -> Result<Fid, EmitError> {
    if usize::from(row) >= FID_INDEX_CAP {
        return Err(EmitError::Critter(format!(
            "art row {row} is past the last row a FID addresses, {}",
            FID_INDEX_CAP - 1
        )));
    }
    critter_suffix(animation, weapon).map_err(|error| EmitError::Critter(error.to_string()))?;
    let fid = Fid::new(CRITTER_CATEGORY, row, animation, weapon, 0);
    debug_assert_eq!(
        (fid.base(), fid.animation(), fid.weapon(), fid.category()),
        (row, animation, weapon, CRITTER_CATEGORY)
    );
    Ok(fid)
}

/// Why `stem` cannot be a new critter's stem, if it cannot.
fn check_stem(stem: &str) -> Result<(), String> {
    if stem.is_empty() || stem.len() > CRITTER_STEM_BYTES {
        return Err(format!(
            "critter stem {stem:?} has {} bytes; a stem has 1 to {CRITTER_STEM_BYTES}",
            stem.len()
        ));
    }
    if !stem
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err(format!(
            "critter stem {stem:?} is not ASCII letters, digits and `_`"
        ));
    }
    Ok(())
}

/// `art/critters/critters.lst`: the base file's bytes, kept byte for byte,
/// then one `stem,alias` line per new critter, whose alias is its own row
/// (the engine borrows the alias row's art for a few special deaths, and a
/// line without one borrows row 0's).
#[derive(Debug, Clone, Default)]
pub struct CritterList {
    bytes: Vec<u8>,
    names: Vec<Option<Vec<u8>>>,
}

impl CritterList {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Start from the base game's list. A base list over 4,096 rows is
    /// [`EmitError::FidBudget`].
    pub fn from_base(base: &[u8]) -> Result<Self, EmitError> {
        let table = LstTable::parse(base, LstKind::Art)?;
        let names: Vec<Option<Vec<u8>>> = table
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        if names.len() > FID_INDEX_CAP {
            return Err(EmitError::FidBudget {
                category: "critters",
                cap: FID_INDEX_CAP,
                requested: names.len(),
            });
        }
        let bytes = lst::terminate_list(base, LstKind::Art, names.len())?;
        Ok(Self { bytes, names })
    }

    /// [`CRITTER_LIST_PATH`].
    pub fn list_path(&self) -> &'static str {
        CRITTER_LIST_PATH
    }

    /// Append `stem` as a new critter; returns its row. Refused: a stem
    /// that is not 1 to 8 ASCII letters, digits or `_`, or that a row
    /// already names (without ASCII case) as [`EmitError::Critter`]; a row
    /// past 4,095 as [`EmitError::FidBudget`].
    pub fn append(&mut self, stem: &str) -> Result<u16, EmitError> {
        check_stem(stem).map_err(EmitError::Critter)?;
        if let Some(row) = self.find(stem) {
            return Err(EmitError::Critter(format!(
                "critter stem {stem:?} is already row {row}"
            )));
        }
        let row = self.names.len();
        if row >= FID_INDEX_CAP {
            return Err(EmitError::FidBudget {
                category: "critters",
                cap: FID_INDEX_CAP,
                requested: row + 1,
            });
        }
        let line = lst::encode_line(&lst::LstLine::Art {
            name: stem.into(),
            numbers: vec![row as i32],
        })
        .map_err(|message| EmitError::Lst {
            line: row + 1,
            message,
        })?;
        self.bytes.extend_from_slice(&line);
        self.names.push(Some(stem.as_bytes().to_vec()));
        Ok(row as u16)
    }

    /// The last row whose stem equals `stem` without ASCII case.
    pub fn find(&self, stem: &str) -> Option<u16> {
        self.names
            .iter()
            .rposition(|name| {
                name.as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(stem.as_bytes()))
            })
            .map(|row| row as u16)
    }

    /// Rows, base and appended.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// How many more rows a FID can address.
    pub fn remaining(&self) -> usize {
        FID_INDEX_CAP.saturating_sub(self.names.len())
    }

    /// The list file's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    /// The engine's art catalog over this list alone (default alias 0).
    pub fn catalog(&self) -> Result<ArtCatalog, EmitError> {
        let mut catalog = ArtCatalog::default();
        catalog.insert(
            CRITTER_CATEGORY,
            LstTable::parse(&self.bytes, LstKind::Art)?,
        );
        Ok(catalog)
    }

    /// The FID of `row`, `animation` and `weapon` ([`critter_fid`]) and the
    /// file the engine asks for, from `ArtCatalog::filename` and
    /// `ArtCatalog::path` over this list. That name is checked against the
    /// one the row's stem gives (the alias row's stem for the animations
    /// the engine aliases), so a row the engine would read under another
    /// name is an error rather than a missing file at run time.
    pub fn art(&self, row: u16, animation: u8, weapon: u8) -> Result<CritterArt, EmitError> {
        let fid = critter_fid(row, animation, weapon)?;
        let table = LstTable::parse(&self.bytes, LstKind::Art)?;
        let entry = |row: u16| {
            table.art_id(u32::from(row)).ok_or_else(|| {
                EmitError::Critter(format!("the list has {} rows, not row {row}", self.len()))
            })
        };
        let mut source = row;
        if ALIASED_ANIMATIONS.contains(&animation) {
            source = (entry(row)?.critter_alias(0) as u32 & 0xfff) as u16;
        }
        let stem = entry(source)?.name.clone().unwrap_or_default();
        let suffix = critter_suffix(animation, weapon)
            .map_err(|error| EmitError::Critter(error.to_string()))?;
        let mut expected = stem;
        expected.extend_from_slice(&suffix);
        expected.extend_from_slice(b".frm");
        let mut catalog = ArtCatalog::default();
        catalog.insert(CRITTER_CATEGORY, table.clone());
        let resolve = |result: Result<String, vault_formats::FidError>| {
            result.map_err(|error| EmitError::Path {
                path: format!("{fid:?}"),
                message: error.to_string(),
            })
        };
        let file_name = resolve(catalog.filename(fid))?;
        let path = resolve(catalog.path(fid))?;
        if file_name.as_bytes() != expected.as_slice() {
            return Err(EmitError::Critter(format!(
                "row {row} resolves to {file_name:?}, not {:?}",
                String::from_utf8_lossy(&expected)
            )));
        }
        Ok(CritterArt {
            fid,
            file_name,
            path,
        })
    }
}

fn directory(category: u8) -> Result<&'static str, EmitError> {
    ART_DIRECTORIES
        .get(usize::from(category))
        .copied()
        .ok_or_else(|| EmitError::Path {
            path: format!("art category {category}"),
            message: "art categories are 0 to 10".into(),
        })
}
