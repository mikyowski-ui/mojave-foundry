//! One pass over the game's master plugin with `fnv_esm`: every record's
//! signature, editor id and attached script, and the typed records the
//! audit reads (quests, scripts, dialogue, terminals, notes, messages,
//! globals, factions, actors, leveled lists, form lists, packages, cells,
//! worldspaces and every placed reference). Records are decoded on up to
//! `jobs` threads and merged in file order, so nothing depends on `jobs`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fnv_esm::{Event, Plugin, Record, RecordRef, Sig, sigs};
use transpile::ir::FormKey;

/// The `XMRK` subrecord: a reference that is a map marker.
const XMRK: Sig = Sig::new(b"XMRK");
/// The `EDID` subrecord.
const EDID: Sig = Sig::new(b"EDID");
/// The `SCRI` subrecord.
const SCRI: Sig = Sig::new(b"SCRI");

/// Record types whose bulk carries no editor id or script worth reading.
const SKIPPED: &[Sig] = &[sigs::LAND, sigs::NAVM, Sig::new(b"NAVI"), Sig::new(b"PGRD")];

/// Item record types (the "items" total and the reference lists).
pub const ITEM_SIGS: &[&str] = &[
    "WEAP", "ARMO", "MISC", "ALCH", "KEYM", "BOOK", "AMMO", "NOTE", "IMOD", "CHIP", "CMNY", "CCRD",
];

/// A placed reference, reduced to what the audit reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// The reference, as stored.
    pub form: u32,
    /// `REFR`, `ACHR` or `ACRE`.
    pub sig: Sig,
    /// Its base.
    pub base: Option<u32>,
    /// The cell group it is filed in.
    pub cell: Option<u32>,
    /// The worldspace group it is filed in (exteriors and the persistent
    /// cell).
    pub world: Option<u32>,
    /// Position, source units.
    pub position: [f32; 3],
    /// The destination door of a teleport door.
    pub teleport: Option<u32>,
    /// A map marker (`XMRK`).
    pub marker: bool,
    /// The enable parent (`XESP`).
    pub enable_parent: Option<u32>,
    /// Starts disabled.
    pub disabled: bool,
    /// The reference's own display name (`FULL`): a map marker's name.
    pub name: Option<String>,
    /// The lock (`XLOC`): its level and its key (`None` for no key).
    pub lock: Option<(u8, Option<u32>)>,
}

/// A cell.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CellRow {
    /// Editor id.
    pub editor_id: Option<String>,
    /// Display name (`FULL`).
    pub name: Option<String>,
    /// An interior.
    pub interior: bool,
    /// The worldspace of an exterior or persistent cell.
    pub world: Option<u32>,
    /// The grid position of an exterior cell.
    pub grid: Option<(i32, i32)>,
    /// A worldspace's persistent cell (filed outside its exterior blocks).
    pub persistent: bool,
}

/// Everything one pass read.
#[derive(Debug, Default)]
pub struct Loaded {
    /// The plugin's file name, lowercase.
    pub plugin: String,
    /// Its masters, lowercase (none for a game master).
    pub masters: Vec<String>,
    /// Records by signature.
    pub counts: BTreeMap<String, u64>,
    /// Every record's signature, by form id as stored.
    pub sigs: HashMap<u32, Sig>,
    /// Every editor id, by form id.
    pub editor_ids: HashMap<u32, String>,
    /// The attached script (`SCRI`) of every record that has one.
    pub scripts_of: HashMap<u32, u32>,
    /// The talking activators that are a radio station's sender.
    pub radio_stations: BTreeSet<u32>,
    pub quests: BTreeMap<u32, fnv_esm::Quest>,
    pub scripts: BTreeMap<u32, fnv_esm::Script>,
    pub topics: BTreeMap<u32, fnv_esm::Topic>,
    /// INFOs in file order: (form, topic, record).
    pub infos: Vec<(u32, Option<u32>, fnv_esm::Info)>,
    pub terminals: BTreeMap<u32, fnv_esm::Terminal>,
    pub notes: BTreeMap<u32, fnv_esm::Note>,
    pub messages: BTreeMap<u32, fnv_esm::Message>,
    pub globals: BTreeMap<u32, fnv_esm::Global>,
    pub factions: BTreeMap<u32, fnv_esm::Faction>,
    pub npcs: BTreeMap<u32, fnv_esm::Npc>,
    pub creatures: BTreeMap<u32, fnv_esm::Creature>,
    pub leveled: BTreeMap<u32, fnv_esm::LeveledList>,
    pub form_lists: BTreeMap<u32, fnv_esm::FormList>,
    pub packages: BTreeMap<u32, fnv_esm::Package>,
    pub cells: BTreeMap<u32, CellRow>,
    pub worlds: BTreeMap<u32, fnv_esm::World>,
    /// Every placed reference, in file order.
    pub placed: Vec<Placed>,
    /// Records that did not decode: `(signature, offset, error)`.
    pub bad: Vec<(String, usize, String)>,
}

impl Loaded {
    /// The form key of a form id as stored.
    pub fn key(&self, id: u32) -> FormKey {
        let index = (id >> 24) as usize;
        let plugin = self.masters.get(index).unwrap_or(&self.plugin);
        FormKey::new(plugin, id)
    }

    /// The form id of a form key of this plugin list.
    pub fn id_of(&self, key: &FormKey) -> Option<u32> {
        let (plugin, local) = key.as_str().rsplit_once(':')?;
        let local = u32::from_str_radix(local, 16).ok()?;
        let index = match self.masters.iter().position(|m| m == plugin) {
            Some(i) => i,
            None if plugin == self.plugin => self.masters.len(),
            None => return None,
        };
        Some(((index as u32) << 24) | (local & 0x00FF_FFFF))
    }

    /// A record's signature as text.
    pub fn sig(&self, id: u32) -> Option<String> {
        self.sigs.get(&id).map(|s| s.to_string())
    }
}

/// Where a record sits.
#[derive(Debug, Clone, Copy, Default)]
struct Where {
    world: Option<u32>,
    cell: Option<u32>,
    topic: Option<u32>,
    /// Inside an exterior block.
    in_block: bool,
}

/// What decoding one record gave.
enum Decoded {
    /// A record read only for its editor id and script.
    Named {
        editor_id: Option<String>,
        script: Option<u32>,
    },
    /// A typed record.
    Typed(Box<Record>),
    /// A placed reference.
    Placed(Placed, Option<String>),
    /// Not read.
    Skipped,
    /// It did not decode.
    Bad(String),
}

fn typed(sig: Sig) -> bool {
    [
        sigs::QUST,
        sigs::SCPT,
        sigs::DIAL,
        sigs::INFO,
        sigs::TERM,
        sigs::NOTE,
        sigs::MESG,
        sigs::GLOB,
        sigs::FACT,
        sigs::NPC_,
        sigs::CREA,
        sigs::CELL,
        sigs::WRLD,
        sigs::LVLI,
        sigs::LVLN,
        sigs::LVLC,
        sigs::FLST,
        sigs::PACK,
    ]
    .contains(&sig)
}

fn decode_one(record: &RecordRef<'_>, at: Where) -> Decoded {
    let sig = record.sig();
    if SKIPPED.contains(&sig) {
        return Decoded::Skipped;
    }
    let data = match record.data() {
        Ok(data) => data,
        Err(e) => return Decoded::Bad(e.to_string()),
    };
    if sig == sigs::REFR || sig == sigs::ACHR || sig == sigs::ACRE {
        return match data.decode() {
            Ok(Record::Placed(r)) => {
                let marker = r.unknown.iter().any(|s| s.sig == XMRK);
                let placed = Placed {
                    form: record.form_id().0,
                    sig,
                    base: r.base.map(|b| b.0),
                    cell: at.cell,
                    world: at.world,
                    position: r.placement.map_or([0.0; 3], |p| p.position),
                    teleport: r.teleport.map(|t| t.door.0).filter(|d| *d != 0),
                    marker,
                    enable_parent: r.enable_parent.map(|e| e.reference.0).filter(|e| *e != 0),
                    disabled: r.is_initially_disabled(),
                    name: r.common.full_name.clone().filter(|n| !n.trim().is_empty()),
                    lock: r.lock.map(|l| (l.level, Some(l.key.0).filter(|k| *k != 0))),
                };
                Decoded::Placed(placed, r.common.editor_id.clone())
            }
            Ok(_) => Decoded::Bad("a placed reference that did not decode as one".to_owned()),
            Err(e) => Decoded::Bad(e.to_string()),
        };
    }
    if typed(sig) {
        return match data.decode() {
            Ok(record) => Decoded::Typed(Box::new(record)),
            Err(e) => Decoded::Bad(e.to_string()),
        };
    }
    let mut editor_id = None;
    let mut script = None;
    for sub in data.subrecords() {
        let Ok(sub) = sub else {
            break;
        };
        if sub.sig == EDID && editor_id.is_none() {
            editor_id = Some(fnv_esm::strings::decode_zstring(sub.data)).filter(|e| !e.is_empty());
        } else if sub.sig == SCRI
            && let Ok(bytes) = <[u8; 4]>::try_from(sub.data)
        {
            script = Some(u32::from_le_bytes(bytes)).filter(|s| *s != 0);
        }
    }
    Decoded::Named { editor_id, script }
}

/// Reads the plugin.
///
/// # Errors
///
/// When the plugin's header or group structure does not parse.
pub fn load(bytes: &[u8], plugin_name: &str, jobs: usize) -> Result<Loaded, String> {
    let plugin = Plugin::parse(bytes).map_err(|e| format!("{plugin_name}: {e}"))?;
    let mut loaded = Loaded {
        plugin: plugin_name.to_ascii_lowercase(),
        masters: plugin
            .header()
            .masters
            .iter()
            .map(|m| m.to_ascii_lowercase())
            .collect(),
        ..Loaded::default()
    };
    let mut items: Vec<(RecordRef<'_>, Where)> = Vec::new();
    let mut walker = plugin.walk();
    while let Some(event) = walker
        .next_event()
        .map_err(|e| format!("{plugin_name}: {e}"))?
    {
        if let Event::Record(record) = event {
            let context = walker.context();
            let at = Where {
                world: context.worldspace().map(|f| f.0),
                cell: context.cell().map(|f| f.0),
                topic: context.topic().map(|f| f.0),
                in_block: context.exterior_block().is_some(),
            };
            items.push((record, at));
        }
    }
    let jobs = jobs.max(1);
    let chunk = items.len().div_ceil(jobs).max(1);
    let decoded: Vec<Decoded> = std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|(record, at)| decode_one(record, *at))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    if decoded.len() != items.len() {
        return Err(format!("{plugin_name}: a decoding thread failed"));
    }
    for ((record, at), decoded) in items.iter().zip(decoded) {
        let sig = record.sig();
        let id = record.form_id().0;
        *loaded.counts.entry(sig.to_string()).or_default() += 1;
        loaded.sigs.insert(id, sig);
        if sig.0 == *b"TACT"
            && record
                .header
                .meta
                .flags
                .has(fnv_esm::RecordFlags::RADIO_STATION)
        {
            loaded.radio_stations.insert(id);
        }
        match decoded {
            Decoded::Skipped => {}
            Decoded::Bad(error) => loaded.bad.push((sig.to_string(), record.offset, error)),
            Decoded::Named { editor_id, script } => {
                if let Some(e) = editor_id {
                    loaded.editor_ids.insert(id, e);
                }
                if let Some(s) = script {
                    loaded.scripts_of.insert(id, s);
                }
            }
            Decoded::Placed(placed, editor_id) => {
                if let Some(e) = editor_id {
                    loaded.editor_ids.insert(id, e);
                }
                loaded.placed.push(placed);
            }
            Decoded::Typed(record) => absorb(&mut loaded, id, *record, *at),
        }
    }
    Ok(loaded)
}

fn absorb(loaded: &mut Loaded, id: u32, record: Record, at: Where) {
    if let Some(e) = record.editor_id().filter(|e| !e.is_empty()) {
        loaded.editor_ids.insert(id, e.to_owned());
    }
    if let Some(script) = record
        .common()
        .and_then(|c| c.script)
        .filter(|s| !s.is_null())
    {
        loaded.scripts_of.insert(id, script.0);
    }
    match record {
        Record::Quest(r) => {
            loaded.quests.insert(id, r);
        }
        Record::Script(r) => {
            loaded.scripts.insert(id, r);
        }
        Record::Topic(r) => {
            loaded.topics.insert(id, r);
        }
        Record::Info(r) => {
            let topic = at.topic.or(r.topic.map(|t| t.0));
            loaded.infos.push((id, topic, r));
        }
        Record::Terminal(r) => {
            loaded.terminals.insert(id, r);
        }
        Record::Note(r) => {
            loaded.notes.insert(id, r);
        }
        Record::Message(r) => {
            loaded.messages.insert(id, r);
        }
        Record::Global(r) => {
            loaded.globals.insert(id, r);
        }
        Record::Faction(r) => {
            loaded.factions.insert(id, r);
        }
        Record::Npc(r) => {
            loaded.npcs.insert(id, r);
        }
        Record::Creature(r) => {
            loaded.creatures.insert(id, r);
        }
        Record::Leveled(r) => {
            loaded.leveled.insert(id, r);
        }
        Record::FormList(r) => {
            loaded.form_lists.insert(id, r);
        }
        Record::Package(r) => {
            loaded.packages.insert(id, r);
        }
        Record::World(r) => {
            loaded.worlds.insert(id, r);
        }
        Record::Cell(r) => {
            let interior = r
                .flags
                .is_some_and(|f| f & fnv_esm::Cell::FLAG_INTERIOR != 0)
                || at.world.is_none();
            let persistent = !interior && !at.in_block;
            loaded.cells.insert(
                id,
                CellRow {
                    editor_id: r.common.editor_id.clone().filter(|e| !e.is_empty()),
                    name: r.common.full_name.clone().filter(|n| !n.trim().is_empty()),
                    interior,
                    world: if interior { None } else { at.world },
                    grid: if interior || persistent {
                        None
                    } else {
                        r.grid.map(|g| (g.x, g.y))
                    },
                    persistent,
                },
            );
        }
        _ => {}
    }
}
