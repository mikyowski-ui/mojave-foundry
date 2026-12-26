//! Items, loot, armed and sided people: the `map_builder::Catalogue` of one
//! map, built from the records (`docs/contracts.md` 9.6).
//!
//! **Items.** Every distinct base of: a reference the slicer placed as an
//! item; an item inside a container the slicer placed (its base's
//! inventory, leveled lists drawn); an item a placed person carries (the
//! inventory of the actor that supplies it through its templates); and,
//! when the simulation stage runs (`sim = true`), the key a lock of the
//! window names and an item the slice's code names
//! (`transpile::items::named_items` over every reference of the window:
//! what its scripts, dialogue results and conditions, quest stages,
//! package conditions and terminal items give, take, count or test), so
//! that every lowered item call and every keyed lock finds a PID. Each
//! becomes an `emit::rebalance` source struct filled from the records'
//! tables (`weapons`, `armors`, `ammo`, `ingestibles` and their effects,
//! `misc_items`), then a Fallout 2 spec through the run's rebalance
//! tables, then an [`ItemDef`] with the record's name and a short
//! description generated from the converted figures (never the game's own
//! text). A weapon's default ammunition is its ammunition record, or the
//! first ammunition of its form list. Weapons, armour, ammunition, aid,
//! keys and everything else (as miscellaneous items: books, notes, caps,
//! junk) are kept. A weapon that does no damage of its own and whose
//! script has an `OnFire` block is a gadget: a miscellaneous item with the
//! use action flag, whose use runs the block (`transpile::item_events`);
//! nobody holds it in hand. One that does damage stays a weapon, and its
//! block is noted as not run.
//!
//! **Weapon classes** ([`crate::rebalance::WeaponTable`]): the record's
//! animation type gives the class (0 unarmed, 1 blunt, 2 heavy melee, 3
//! pistol, 4 energy pistol, 5 rifle, 6 assault rifle, 7 energy rifle, 8
//! minigun, 9 launcher, 10 to 12 grenade, 13 thrown); a two-hand handle
//! with the energy weapons skill is an energy heavy weapon; then the
//! first matching rule replaces the class (knives, swords and axes are
//! blades; spears; shotguns; SMGs; flamers) and the first matching rule
//! with a damage kind sets it (plasma, fire, electric, pulse; launchers,
//! grenades and mines explosive). Only a weapon with the `DNAM` automatic
//! flag (bit 1 of its first flag byte) has a burst; the animation type does
//! not say it, the two-hand automatic one is used by semi-automatic rifles
//! too (contracts 14.123).
//!
//! **Leveled item lists.** In a container, drawn per container: the draw is
//! seeded by the container reference's form key and the list's, so one
//! container always holds the same things and two containers of one base
//! may differ. A list's chance of none is rolled; a "use all" list gives
//! every entry; otherwise one entry is picked among those at or below
//! [`crate::rebalance::LootRules::level`] (the lowest-level entries when
//! none is), once, or once per unit of the count when the list says
//! "each". Counts multiply down nested lists. A person's inventory is
//! resolved by the actor documents' rule instead (the first entry at the
//! lowest level; every entry of a "use all" list), so that the weapon and
//! armour people carry are the ones they are drawn with.
//!
//! **Placed references.** A placed item lies on the map in its stack's
//! count (ammunition in packs, the front pack partly full); a container
//! gets its name, its contents (at most `max_contents` stacks), a capacity
//! that holds them, and its lock; a door its name, lock and key (when the
//! lock names a key record the catalogue holds); any other upright
//! reference whose base has a real name (activators, terminals,
//! furniture) gets that name. Fallout 2 has no lock levels: a lock is
//! locked, never jammed.
//!
//! **People.** A placed person's fighter figures come from its actor
//! document and the records of the actors its templates name (level,
//! health, attributes, skills), with the worn armour (the first body
//! armour of its inventory) folded in; the right hand holds the weapon the
//! critter stage drew it with (`ActorDoc::weapons[0]` when carried), the
//! rest of its inventory is carried (at most `max_carried` stacks). A
//! merchant also carries what its merchant container holds (`XMRC` of the
//! placed person, wherever that chest stands; at most `max_contents` more
//! stacks): the source's barter screen offers the chest, Fallout 2's the
//! merchant's own inventory. Its
//! side ([`crate::rebalance::Hostility`]) comes from its AI data and
//! factions, followed through templates by the template flags (factions
//! 0x04, AI data 0x10); hostile people share the hostile team and AI
//! packet, the rest the friendly ones.
//!
//! **Creatures** (contracts 14.58) are people here too: side, weapon and
//! goods as above. Their figures are those of the creature record that
//! supplies their statistics (`ActorDoc::creature`): attributes, combat
//! skill, blow, body, kill category and flags
//! (`emit::rebalance::creature_spec`).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use emit::objects::{ItemState, LockState};
use emit::rebalance::{
    AidStat, SourceActor, SourceAid, SourceAmmo, SourceArmor, SourceDamage, SourceEffect,
    SourceSkill, SourceWeapon, WeaponClass,
};
use emit::{AttackMode, KeySpec, MiscSpec, ProtoText, WeaponCode};
use map_builder::{
    ArtCategory, ArtImage, Catalogue, CritterLoot, GroundArt, Held, ItemDef, ItemIcon, ItemKind,
    PlacedLoot,
};
use mir::{FormKey, Mir, Records};
use quantize::PaletteMap;
use sha2::{Digest, Sha256};

use crate::config::{ConvertError, Inputs};
use crate::rebalance::{LoadedRebalance, glob};

/// Template flags (`ACBS`): the template supplies the factions, the AI
/// data, the statistics, the inventory, the body.
const USE_FACTIONS: u16 = 0x0004;
const USE_AI_DATA: u16 = 0x0010;
const USE_STATS: u16 = 0x0002;
/// The settings of what endurance and level add to such a person's health.
const NPC_HEALTH_PER_ENDURANCE: &str = "fAVDNPCHealthEnduranceMult";
const NPC_HEALTH_PER_LEVEL: &str = "fAVDNPCHealthLevelMult";
const USE_INVENTORY: u16 = 0x0100;
const USE_MODEL: u16 = 0x0040;
/// The armour slot of the body (`BMDT` biped flags).
const BODY_SLOT: i64 = 0x0004;
/// The longest template or list chain followed.
const MAX_CHAIN: usize = 32;
/// The most units of one stack.
const MAX_STACK: u32 = 100_000;
/// Item art: the inventory icon is rendered this many times larger than
/// the ground sprite.
const ICON_SCALE: f32 = 3.0;

fn stage(e: impl std::fmt::Display) -> ConvertError {
    ConvertError::stage("map", format!("catalogue: {e}"))
}

/// The source damage kind a rebalance rule names.
pub fn damage_kind(name: &str) -> Option<SourceDamage> {
    use SourceDamage as D;
    Some(match name {
        "ballistic" => D::Ballistic,
        "laser" => D::Laser,
        "plasma" => D::Plasma,
        "fire" => D::Fire,
        "electric" => D::Electric,
        "pulse" => D::Pulse,
        "explosive" => D::Explosive,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Records

/// One record's raw subrecords, its signature, plugin and names.
#[derive(Debug)]
pub(crate) struct Raw {
    pub(crate) sig: String,
    pub(crate) plugin: String,
    pub(crate) editor_id: Option<String>,
    name: Option<String>,
    subrecords: Vec<(String, Vec<u8>)>,
}

impl Raw {
    pub(crate) fn first(&self, sig: &str) -> Option<&[u8]> {
        self.subrecords
            .iter()
            .find(|(s, _)| s == sig)
            .map(|(_, d)| d.as_slice())
    }

    /// Every field, as they stand in the record.
    pub(crate) fn in_order(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.subrecords
            .iter()
            .map(|(sig, data)| (sig.as_str(), data.as_slice()))
    }

    pub(crate) fn all<'a>(&'a self, sig: &'a str) -> impl Iterator<Item = &'a [u8]> + 'a {
        self.subrecords
            .iter()
            .filter(move |(s, _)| s == sig)
            .map(|(_, d)| d.as_slice())
    }
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn i32_at(data: &[u8], at: usize) -> Option<i32> {
    u32_at(data, at).map(|v| v as i32)
}

fn f32_at(data: &[u8], at: usize) -> Option<f32> {
    u32_at(data, at).map(f32::from_bits)
}

/// Loads provable game-start `AddFormToFormList` and `AddItemToLeveledList`
/// additions from `records.sqlite` so placed containers, vendor chests, actor
/// inventories, and weapon ammo form lists see the same startup additions as
/// `transpile::source::startup` (contracts §14.12).
///
/// Only runs on multi-master builds (`plugins.len() > 1`). Returns
/// `(form_list_additions, leveled_list_additions)` in load/line order.
#[allow(clippy::type_complexity)]
fn load_startup_list_additions(
    records: &Records,
    plugins: &[String],
) -> (
    BTreeMap<FormKey, Vec<FormKey>>,
    BTreeMap<FormKey, Vec<(i16, FormKey, i16)>>,
) {
    let conn = records.connection();
    let mut start_quests: Vec<(usize, FormKey, String)> = Vec::new();
    let Ok(mut st) = conn.prepare(
        "SELECT q.form, s.source \
         FROM quests q JOIN scripts s ON q.script = s.form \
         WHERE (q.flags & 1) != 0 AND s.source IS NOT NULL \
         ORDER BY q.form",
    ) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    for row in rows.flatten() {
        let (quest_raw, source) = row;
        let low = source.to_ascii_lowercase();
        if !low.contains("addformtoformlist") && !low.contains("additemtoleveledlist") {
            continue;
        }
        let Ok(form) = quest_raw.parse::<FormKey>() else {
            continue;
        };
        let plugin = quest_raw
            .rsplit_once(':')
            .map_or("", |(p, _)| p)
            .to_ascii_lowercase();
        let order = plugins
            .iter()
            .position(|p| p == &plugin)
            .unwrap_or(usize::MAX);
        start_quests.push((order, form, source));
    }
    if start_quests.is_empty() {
        return (BTreeMap::new(), BTreeMap::new());
    }
    start_quests.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    // Unique editor id -> (FormKey, sig).
    let mut by_name: BTreeMap<String, Vec<(FormKey, String)>> = BTreeMap::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT form, sig, editor_id FROM records WHERE editor_id IS NOT NULL ORDER BY form",
    ) && let Ok(rows) = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    }) {
        for (form_raw, sig, edid) in rows.flatten() {
            if let Ok(form) = form_raw.parse::<FormKey>() {
                let key = edid.to_ascii_lowercase();
                let entry = by_name.entry(key).or_default();
                if !entry.iter().any(|(f, _)| f == &form) {
                    entry.push((form, sig));
                }
            }
        }
    }
    let one = |word: &str| -> Option<&(FormKey, String)> {
        match by_name.get(&word.to_ascii_lowercase())?.as_slice() {
            [single] => Some(single),
            _ => None,
        }
    };

    let mut form_lists: BTreeMap<FormKey, Vec<FormKey>> = BTreeMap::new();
    let mut leveled_lists: BTreeMap<FormKey, Vec<(i16, FormKey, i16)>> = BTreeMap::new();

    for (_, _, text) in start_quests {
        let mut declared: Vec<String> = Vec::new();
        let mut set: Vec<String> = Vec::new();
        let mut block: Option<(bool, bool)> = None;
        let mut guards: Vec<bool> = Vec::new();
        for raw in text.lines() {
            let line = raw.split(';').next().unwrap_or("").trim();
            let w: Vec<&str> = line
                .split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
                .filter(|s| !s.is_empty())
                .collect();
            let Some(first) = w.first().map(|f| f.to_ascii_lowercase()) else {
                continue;
            };
            match first.as_str() {
                "short" | "int" | "long" | "float" | "ref" | "reference" => {
                    if let Some(name) = w.get(1) {
                        declared.push(name.to_ascii_lowercase());
                    }
                    continue;
                }
                "begin" => {
                    let gm = w.get(1).is_some_and(|b| b.eq_ignore_ascii_case("gamemode"));
                    block = Some((gm, false));
                    guards.clear();
                    continue;
                }
                "end" => {
                    block = None;
                    guards.clear();
                    continue;
                }
                "if" => {
                    let guard = guards.is_empty()
                        && matches!(
                            w.as_slice(),
                            [_, var, "==", "0"]
                                if declared.contains(&var.to_ascii_lowercase())
                                    && !set.contains(&var.to_ascii_lowercase())
                        );
                    guards.push(guard);
                    continue;
                }
                "elseif" | "else" => {
                    if let Some(last) = guards.last_mut() {
                        *last = false;
                    }
                    continue;
                }
                "endif" => {
                    guards.pop();
                    continue;
                }
                "return" => {
                    if let Some(b) = block.as_mut() {
                        b.1 = true;
                    }
                    continue;
                }
                "set" => {
                    if let Some(var) = w.get(1) {
                        set.push(var.to_ascii_lowercase());
                    }
                    continue;
                }
                _ => {}
            }
            if first.contains('.') {
                continue;
            }
            let in_startup =
                matches!(block, Some((true, false))) && matches!(guards.as_slice(), [] | [true]);
            if !in_startup {
                continue;
            }
            if first == "addformtoformlist" {
                if w.len() != 3 {
                    continue;
                }
                let (Some((list, list_sig)), Some((member, _))) = (one(w[1]), one(w[2])) else {
                    continue;
                };
                if list_sig == "FLST" {
                    form_lists
                        .entry(list.clone())
                        .or_default()
                        .push(member.clone());
                }
            } else if first == "additemtoleveledlist" {
                if !(4..=6).contains(&w.len()) {
                    continue;
                }
                let (Some((list, list_sig)), Some((item, _))) = (one(w[1]), one(w[2])) else {
                    continue;
                };
                if !matches!(list_sig.as_str(), "LVLI" | "LVLN" | "LVLC") {
                    continue;
                }
                let Ok(level) = w[3].parse::<i16>() else {
                    continue;
                };
                let count = match w.get(4) {
                    Some(s) => match s.parse::<i16>() {
                        Ok(n) => n,
                        Err(_) => continue,
                    },
                    None => 1,
                };
                if let Some(health) = w.get(5) {
                    let Ok(h) = health.parse::<f64>() else {
                        continue;
                    };
                    if !h.is_finite() || h < 0.0 {
                        continue;
                    }
                }
                leveled_lists
                    .entry(list.clone())
                    .or_default()
                    .push((level, item.clone(), count));
            }
        }
    }

    (form_lists, leveled_lists)
}

/// The fields of a weapon that name its shot: heard by the shooter, heard
/// by others, and as long as it fires.
const SHOT_FIELDS: &[&str] = &["XNAM", "SNAM", "NAM7"];

/// Typed and raw access to `records.sqlite`, with the raw store cached.
pub(crate) struct Source<'a> {
    records: &'a Records,
    /// The plugin list, lowercase, in load order.
    plugins: Vec<String>,
    /// Each plugin's own master list (`records.plugin_masters`), lowercase,
    /// so raw form IDs decoded from `raw_subrecords` resolve through the
    /// owning plugin's own master table rather than the merged load order.
    masters: BTreeMap<String, Vec<String>>,
    /// Provable game-start `AddFormToFormList` additions (prepended at index 0
    /// in load/line order, deduplicated), populated on multi-master builds.
    startup_form_lists: BTreeMap<FormKey, Vec<FormKey>>,
    /// Provable game-start `AddItemToLeveledList` additions (`(level, form,
    /// count)`), populated on multi-master builds.
    startup_leveled_lists: BTreeMap<FormKey, Vec<(i16, FormKey, i16)>>,
    raw: RefCell<BTreeMap<FormKey, Option<Rc<Raw>>>>,
    /// The game settings read so far: finding one reads through all records.
    settings: RefCell<BTreeMap<String, Option<f32>>>,
    /// The condition functions of items' effects that nothing here can
    /// answer, with the items: such an effect counts.
    unjudged: RefCell<BTreeMap<u16, BTreeSet<String>>>,
}

impl<'a> Source<'a> {
    pub(crate) fn new(records: &'a Records, plugins: &[String]) -> Self {
        let plugins_lower: Vec<String> = plugins.iter().map(|p| p.to_lowercase()).collect();
        let masters: BTreeMap<String, Vec<String>> = records
            .plugin_masters()
            .unwrap_or_default()
            .into_iter()
            .map(|(plugin, list)| {
                (
                    plugin.to_ascii_lowercase(),
                    list.into_iter().map(|m| m.to_ascii_lowercase()).collect(),
                )
            })
            .collect();
        let (startup_form_lists, startup_leveled_lists) = if plugins_lower.len() > 1 {
            load_startup_list_additions(records, &plugins_lower)
        } else {
            (BTreeMap::new(), BTreeMap::new())
        };
        Source {
            records,
            plugins: plugins_lower,
            masters,
            startup_form_lists,
            startup_leveled_lists,
            raw: RefCell::new(BTreeMap::new()),
            settings: RefCell::new(BTreeMap::new()),
            unjudged: RefCell::new(BTreeMap::new()),
        }
    }

    pub(crate) fn raw(&self, key: &FormKey) -> Result<Option<Rc<Raw>>, ConvertError> {
        if let Some(found) = self.raw.borrow().get(key) {
            return Ok(found.clone());
        }
        let found = match self.records.record(key).map_err(stage)? {
            Some(row) => {
                let subrecords = self.records.raw_subrecords(key).map_err(stage)?;
                Some(Rc::new(Raw {
                    sig: row.sig,
                    plugin: row.plugin,
                    editor_id: row.editor_id,
                    name: row.name.filter(|n| !n.trim().is_empty()),
                    subrecords,
                }))
            }
            None => None,
        };
        self.raw.borrow_mut().insert(key.clone(), found.clone());
        Ok(found)
    }

    /// A form id as stored in a record of `plugin`, resolved through
    /// `plugin`'s own master list (`records.plugin_masters`, contracts §14.12);
    /// falls back to the plugins before `plugin` in the load order only for
    /// pre-revision-3 MIRs without `plugin_masters`.
    pub(crate) fn resolve(&self, plugin: &str, raw: u32) -> FormKey {
        let index = (raw >> 24) as usize;
        let plugin_lower = plugin.to_ascii_lowercase();
        let owner = if let Some(own_masters) = self.masters.get(&plugin_lower) {
            own_masters.get(index).cloned().unwrap_or(plugin_lower)
        } else {
            let own = self
                .plugins
                .iter()
                .position(|p| p == &plugin_lower)
                .unwrap_or(self.plugins.len().saturating_sub(1));
            if index < own {
                self.plugins[index].clone()
            } else {
                self.plugins.get(own).cloned().unwrap_or(plugin_lower)
            }
        };
        FormKey::new(&owner, raw & 0x00FF_FFFF)
    }

    /// The record decoded by `fnv_esm`'s typed decoder.
    fn decode(&self, key: &FormKey) -> Result<Option<(Rc<Raw>, fnv_esm::Record)>, ConvertError> {
        let Some(raw) = self.raw(key)? else {
            return Ok(None);
        };
        let Ok(sig) = <[u8; 4]>::try_from(raw.sig.as_bytes()) else {
            return Ok(None);
        };
        let refs: Vec<fnv_esm::SubrecordRef<'_>> = raw
            .subrecords
            .iter()
            .filter_map(|(s, data)| {
                let sig = <[u8; 4]>::try_from(s.as_bytes()).ok()?;
                Some(fnv_esm::SubrecordRef {
                    sig: fnv_esm::Sig::new(&sig),
                    data,
                    offset: 0,
                })
            })
            .collect();
        let record = fnv_esm::decode_record(
            fnv_esm::Sig::new(&sig),
            fnv_esm::RecordMeta::default(),
            &refs,
        );
        Ok(Some((raw, record)))
    }

    /// The resolved `(level, form, count)` entries of a leveled list, with any
    /// provable game-start `AddItemToLeveledList` additions merged in level
    /// order (contracts §14.12).
    fn effective_leveled_entries(
        &self,
        key: &FormKey,
        raw: &Raw,
        list: &fnv_esm::LeveledList,
    ) -> Vec<(i16, FormKey, i64)> {
        let mut entries: Vec<(i16, FormKey, i64)> = list
            .entries
            .iter()
            .map(|e| {
                (
                    e.level,
                    self.resolve(&raw.plugin, e.form.0),
                    i64::from(e.count.max(1)),
                )
            })
            .collect();
        if let Some(added) = self.startup_leveled_lists.get(key) {
            for &(level, ref form, count) in added {
                let at = entries
                    .iter()
                    .rposition(|(l, _, _)| *l <= level)
                    .map_or(0, |i| i + 1);
                entries.insert(at, (level, form.clone(), i64::from(count.max(1))));
            }
        }
        entries
    }

    /// One entry of a leveled list, or every entry of a "use all" item
    /// list. At level 1 the first entry at the lowest level (the actor
    /// documents' rule); above, the first at the highest level not above
    /// `level`, and the lowest again when there is none (contracts 14.59).
    fn figure_entries(
        &self,
        key: &FormKey,
        raw: &Raw,
        list: &fnv_esm::LeveledList,
        level: i32,
    ) -> Vec<(FormKey, i64)> {
        let entries = self.effective_leveled_entries(key, raw, list);
        if list.kind == fnv_esm::LeveledKind::Item && list.uses_all() {
            return entries.into_iter().map(|(_, k, c)| (k, c)).collect();
        }
        let levels = || entries.iter().map(|(l, _, _)| *l);
        let Some(low) = levels().min() else {
            return Vec::new();
        };
        let met = levels()
            .filter(|l| level > 1 && i32::from(*l) <= level)
            .max()
            .unwrap_or(low);
        entries
            .into_iter()
            .find(|(l, _, _)| *l == met)
            .map(|(_, k, c)| (k, c))
            .into_iter()
            .collect()
    }

    /// The NPC or creature that supplies the data of template flag `flag`
    /// for `start`: followed through templates whose flag is set and
    /// leveled lists (their first lowest-level entry).
    pub(crate) fn actor_supplier(
        &self,
        start: &FormKey,
        flag: u16,
    ) -> Result<Option<Supplier>, ConvertError> {
        self.actor_supplier_at(start, flag, 1)
    }

    /// [`Source::actor_supplier`], through the lists' entries at `level`.
    fn actor_supplier_at(
        &self,
        start: &FormKey,
        flag: u16,
        level: i32,
    ) -> Result<Option<Supplier>, ConvertError> {
        let mut key = start.clone();
        let mut seen = BTreeSet::new();
        for _ in 0..MAX_CHAIN {
            if !seen.insert(key.clone()) {
                return Ok(None);
            }
            let Some((raw, record)) = self.decode(&key)? else {
                return Ok(None);
            };
            let (base, template) = match &record {
                fnv_esm::Record::Npc(npc) => (&npc.base, npc.template),
                fnv_esm::Record::Creature(creature) => (&creature.base, creature.template),
                fnv_esm::Record::Leveled(list) => {
                    match self
                        .figure_entries(&key, &raw, list, level)
                        .into_iter()
                        .next()
                    {
                        Some((next, _)) => key = next,
                        None => return Ok(None),
                    }
                    continue;
                }
                _ => return Ok(None),
            };
            let flags = base.as_ref().map_or(0, |b| b.template_flags);
            match template {
                Some(template) if flags & flag != 0 && template.0 != 0 => {
                    key = self.resolve(&raw.plugin, template.0);
                }
                _ => return Ok(Some((key, raw, record))),
            }
        }
        Ok(None)
    }

    /// [`Source::actor_supplier_at`] of a person: `None` when a creature or
    /// nothing supplies it.
    fn supplier(
        &self,
        start: &FormKey,
        flag: u16,
        level: i32,
    ) -> Result<Option<(FormKey, Rc<Raw>, fnv_esm::Npc)>, ConvertError> {
        Ok(match self.actor_supplier_at(start, flag, level)? {
            Some((key, raw, fnv_esm::Record::Npc(npc))) => Some((key, raw, npc)),
            _ => None,
        })
    }

    /// The first form of a form list (with any provable game-start
    /// `AddFormToFormList` additions prepended in order).
    fn first_of_list(&self, key: &FormKey) -> Result<Option<FormKey>, ConvertError> {
        match self.decode(key)? {
            Some((raw, fnv_esm::Record::FormList(list))) => {
                let mut forms: Vec<FormKey> = list
                    .forms
                    .iter()
                    .map(|f| self.resolve(&raw.plugin, f.0))
                    .collect();
                if let Some(added) = self.startup_form_lists.get(key) {
                    for member in added {
                        if !forms.contains(member) {
                            forms.insert(0, member.clone());
                        }
                    }
                }
                Ok(forms.into_iter().next())
            }
            _ => Ok(None),
        }
    }

    /// A faction's relations (`XNAM`): the other faction, the modifier and
    /// the group combat reaction (0 neutral, 1 enemy, 2 ally, 3 friend; an
    /// 8-byte relation without one is enemy below 0 and friend above).
    fn relations(&self, faction: &FormKey) -> Result<Vec<(FormKey, i32, u32)>, ConvertError> {
        let Some(raw) = self.raw(faction)? else {
            return Ok(Vec::new());
        };
        Ok(raw
            .all("XNAM")
            .filter_map(|d| {
                let other = self.resolve(&raw.plugin, u32_at(d, 0)?);
                let modifier = i32_at(d, 4)?;
                let reaction = u32_at(d, 8).unwrap_or(match modifier {
                    m if m < 0 => 1,
                    m if m > 0 => 3,
                    _ => 0,
                });
                Some((other, modifier, reaction))
            })
            .collect())
    }

    /// One row of `table` for `key`, every column read as text (`NULL`
    /// as `None`).
    fn row(
        &self,
        table: &str,
        columns: &[&str],
        key: &FormKey,
    ) -> Result<Option<Row>, ConvertError> {
        let select: Vec<String> = columns
            .iter()
            .map(|c| format!("CAST({c} AS TEXT)"))
            .collect();
        let sql = format!("SELECT {} FROM {table} WHERE form = ?1", select.join(", "));
        let conn = self.records.connection();
        let mut statement = conn.prepare(&sql).map_err(stage)?;
        let mut rows = statement
            .query_map([key.to_string()], |r| {
                let mut out = Vec::with_capacity(columns.len());
                for i in 0..columns.len() {
                    out.push(r.get::<_, Option<String>>(i)?);
                }
                Ok(out)
            })
            .map_err(stage)?;
        match rows.next() {
            Some(row) => Ok(Some(Row(row.map_err(stage)?))),
            None => Ok(None),
        }
    }
}

/// The record that supplies an actor's data: its key, its raw form and its
/// decoded form (an NPC or a creature).
pub(crate) type Supplier = (FormKey, Rc<Raw>, fnv_esm::Record);

/// A table row read as text.
pub(crate) struct Row(Vec<Option<String>>);

impl Row {
    fn text(&self, i: usize) -> Option<String> {
        self.0
            .get(i)
            .cloned()
            .flatten()
            .filter(|t| !t.trim().is_empty())
    }
    fn num(&self, i: usize) -> f64 {
        self.text(i)
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
    }
}

// ---------------------------------------------------------------------------
// Items

/// What the catalogue knows of one item besides its definition.
#[derive(Debug, Clone)]
struct ItemInfo {
    /// Rounds per pack, for ammunition; 1 otherwise.
    pack: u32,
    /// Size units of one (a container's capacity is checked against them).
    size: i32,
    /// Key figures, for the report and the gallery.
    summary: String,
    model: Option<String>,
    /// Body armour (the armour slot of the body).
    body: bool,
    /// A converted armour's figures, for a wearer's protection.
    armor: Option<emit::ArmorSpec>,
}

/// An item definition with its facts.
#[derive(Debug, Clone)]
struct Made {
    def: ItemDef,
    info: ItemInfo,
    /// A weapon's default ammunition record.
    ammo: Option<FormKey>,
}

/// A name of a record: its display name, else its editor id with spaces
/// before inner capitals, else its form key.
fn display_name(name: Option<&str>, editor_id: Option<&str>, key: &FormKey) -> String {
    if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
        return name.trim().to_owned();
    }
    let Some(id) = editor_id.filter(|n| !n.is_empty()) else {
        return key.to_string();
    };
    let mut out = String::new();
    let mut previous_lower = false;
    for c in id.chars() {
        if c.is_ascii_uppercase() && previous_lower {
            out.push(' ');
        }
        previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        out.push(c);
    }
    out
}

/// A miscellaneous item's worth, for its description.
fn worth(cost: i32) -> String {
    if cost > 0 {
        format!(", worth {cost} caps")
    } else {
        String::new()
    }
}

/// Whether a weapon is a gadget, from its own damage and its script's text:
/// it does none and the script has an `OnFire` block, so its shot is only
/// the block. It becomes an item the player uses, and the use runs the
/// block (`transpile::item_events`).
fn is_gadget(damage: f32, script: Option<&str>) -> bool {
    damage <= 0.0 && script.is_some_and(transpile::item_events::text_has_fire_block)
}

fn round(value: f64) -> i32 {
    if value.is_finite() {
        value.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
    } else {
        0
    }
}

/// The calibre key of an ammunition record for the rebalance table: its
/// name (then editor id), letters and digits only, with a leading `ammo`
/// and trailing `round`, `rounds`, `cartridge`, `ammo` dropped until the
/// table knows it; the plain name when it never does.
fn caliber_key(
    table: &emit::rebalance::Rebalance,
    name: Option<&str>,
    editor_id: Option<&str>,
) -> String {
    const SUFFIXES: [&str; 6] = ["rounds", "round", "cartridges", "cartridge", "ammo", "box"];
    for text in [name, editor_id].into_iter().flatten() {
        let mut key = emit::rebalance::normalize_key(text);
        if let Some(rest) = key.strip_prefix("ammo") {
            key = rest.to_owned();
        }
        loop {
            if table.caliber(&key).is_some() {
                return key;
            }
            match SUFFIXES.iter().find_map(|s| key.strip_suffix(s)) {
                Some(rest) if !rest.is_empty() => key = rest.to_owned(),
                _ => break,
            }
        }
    }
    emit::rebalance::normalize_key(name.or(editor_id).unwrap_or("unknown"))
}

/// A weapon record's class and damage kind (module notes).
pub(crate) fn classify_weapon(
    rebalance: &LoadedRebalance,
    names: &[&str],
    animation: u32,
    skill: u32,
) -> (WeaponClass, SourceDamage) {
    let table = &rebalance.convert.weapons;
    let mut class = table
        .by_animation
        .get(&animation.to_string())
        .copied()
        .unwrap_or(rebalance.table.default_class);
    if skill == table.energy_skill {
        class = match class {
            WeaponClass::Pistol => WeaponClass::EnergyPistol,
            WeaponClass::Rifle | WeaponClass::AssaultRifle => WeaponClass::EnergyRifle,
            WeaponClass::Minigun => WeaponClass::EnergyHeavy,
            other => other,
        };
    }
    let mut class_set = false;
    let mut damage = None;
    for rule in &table.rules {
        let named = rule.patterns.is_empty()
            || rule
                .patterns
                .iter()
                .any(|p| names.iter().any(|n| glob(p, n)));
        let animated = rule.animations.is_empty() || rule.animations.contains(&animation);
        let skilled = rule.skills.is_empty() || rule.skills.contains(&skill);
        if !(named && animated && skilled) {
            continue;
        }
        if let (false, Some(c)) = (class_set, rule.class) {
            class = c;
            class_set = true;
        }
        if let (None, Some(d)) = (damage, rule.damage.as_deref()) {
            damage = damage_kind(d);
        }
    }
    (class, damage.unwrap_or_default())
}

const WEAPON_COLUMNS: [&str; 15] = [
    "name",
    "editor_id",
    "model",
    "value",
    "weight",
    "damage",
    "clip_size",
    "ammo",
    "animation_type",
    "skill",
    "action_points",
    "min_spread",
    "fire_rate",
    "max_range",
    "health",
];

impl Source<'_> {
    /// The ammunition record a weapon names (its first one, through a form
    /// list).
    fn weapon_ammo(&self, row: &Row) -> Result<Option<FormKey>, ConvertError> {
        let Some(key) = row.text(7).and_then(|t| t.parse::<FormKey>().ok()) else {
            return Ok(None);
        };
        match self.raw(&key)?.map(|r| r.sig.clone()).as_deref() {
            Some("AMMO") => Ok(Some(key)),
            Some("FLST") => Ok(self
                .first_of_list(&key)?
                .filter(|k| self.raw(k).ok().flatten().is_some_and(|r| r.sig == "AMMO"))),
            _ => Ok(None),
        }
    }

    /// The explosion a weapon's shot, throw or charge ends in, or `None`:
    /// the weapon names a projectile (the ammunition it is built with may
    /// name another one), and the projectile's flags say that it explodes.
    /// The value is the explosion's damage, 0 when it does none.
    fn weapon_blast(&self, raw: &Raw, ammo: Option<&FormKey>) -> Result<Option<f32>, ConvertError> {
        let loaded = match ammo {
            Some(ammo) => self.raw(ammo)?.and_then(|a| {
                // `DAT2`: projectiles per shot, then the projectile.
                let id = u32_at(a.first("DAT2")?, 4).filter(|&id| id != 0)?;
                Some(self.resolve(&a.plugin, id))
            }),
            None => None,
        };
        let projectile = loaded.or_else(|| {
            let combat = fnv_esm::WeaponCombat::parse(raw.first("DNAM")?)?;
            (combat.projectile.0 != 0).then(|| self.resolve(&raw.plugin, combat.projectile.0))
        });
        let Some(projectile) = projectile else {
            return Ok(None);
        };
        let Some(projectile) = self.raw(&projectile)?.filter(|p| p.sig == "PROJ") else {
            return Ok(None);
        };
        let Some(explosion) = projectile
            .first("DATA")
            .and_then(fnv_esm::ProjectileData::parse)
            .and_then(|p| p.blast())
        else {
            return Ok(None);
        };
        let explosion = self.resolve(&projectile.plugin, explosion.0);
        let damage = self
            .raw(&explosion)?
            .filter(|e| e.sig == "EXPL")
            .and_then(|e| e.first("DATA").and_then(fnv_esm::ExplosionData::parse))
            .map(|e| e.damage)
            .filter(|d| d.is_finite() && *d > 0.0);
        Ok(Some(damage.unwrap_or(0.0)))
    }

    /// The file (or folder of files) a sound record names, below `sound/`:
    /// lowercase, with `/`.
    pub(crate) fn sound_file(
        &self,
        plugin: &str,
        id: &[u8],
    ) -> Result<Option<String>, ConvertError> {
        let Some(id) = u32_at(id, 0).filter(|id| *id != 0) else {
            return Ok(None);
        };
        self.sound_of(&self.resolve(plugin, id))
    }

    fn sound_of(&self, sound: &FormKey) -> Result<Option<String>, ConvertError> {
        let sound = self.raw(sound)?.filter(|s| s.sig == "SOUN");
        Ok(sound.and_then(|s| {
            let name = String::from_utf8_lossy(s.first("FNAM")?).to_lowercase();
            Some(name.trim_end_matches('\0').replace('\\', "/"))
        }))
    }

    /// The file of the sound record with this editor id.
    pub(crate) fn sound_named(&self, editor_id: &str) -> Result<Option<String>, ConvertError> {
        let mut statement = self
            .records
            .connection()
            .prepare("SELECT form FROM records WHERE sig = 'SOUN' AND editor_id = ?1 COLLATE NOCASE ORDER BY id")
            .map_err(stage)?;
        let mut rows = statement
            .query_map([editor_id], |row| row.get::<_, String>(0))
            .map_err(stage)?;
        let Some(form) = rows.next().transpose().map_err(stage)? else {
            return Ok(None);
        };
        let Ok(key) = form.parse::<FormKey>() else {
            return Ok(None);
        };
        self.sound_of(&key)
    }

    /// The first of these fields of a record that names a sound: its file.
    pub(crate) fn weapon_sound(
        &self,
        weapon: &Raw,
        fields: &[&str],
    ) -> Result<Option<String>, ConvertError> {
        for field in fields {
            if let Some(id) = weapon.first(field)
                && let Some(file) = self.sound_file(&weapon.plugin, id)?
            {
                return Ok(Some(file));
            }
        }
        Ok(None)
    }

    /// What a weapon sounds like in the source
    /// (`emit::rebalance::SourceWeapon::voice`): the folder of its shot;
    /// without one, for fists and blades (animation types 0 to 2) that of
    /// the recorded swing; else a name for what its type's attack
    /// animations play.
    fn voice(&self, weapon: &Raw, animation: u32) -> Result<Option<String>, ConvertError> {
        let mut file = self.weapon_sound(weapon, SHOT_FIELDS)?;
        if file.is_none() && animation <= 2 {
            file = self.weapon_sound(weapon, &["TNAM"])?;
        }
        let Some(file) = file else {
            let kind = match animation {
                0 => "swing/fists",
                1 => "swing/one hand",
                2 => "swing/two hands",
                10 | 13 => "throw",
                _ => return Ok(None),
            };
            return Ok(Some(kind.to_owned()));
        };
        // Below `fx/`, which nearly every effect stands in.
        let file = file.strip_prefix("fx/").unwrap_or(&file);
        let parts: Vec<&str> = file.split('/').collect();
        Ok(Some(match parts.as_slice() {
            ["wpn", folder, ..] => (*folder).to_owned(),
            [folders @ .., last] if last.is_empty() || last.contains('.') => folders.join("/"),
            whole => whole.join("/"),
        }))
    }

    /// A weapon record as the rebalance's source and its class.
    pub(crate) fn source_weapon(
        &self,
        key: &FormKey,
        rebalance: &LoadedRebalance,
    ) -> Result<Option<(SourceWeapon, Row, Option<FormKey>)>, ConvertError> {
        let Some(row) = self.row("weapons", &WEAPON_COLUMNS, key)? else {
            return Ok(None);
        };
        let raw = self.raw(key)?;
        let name = display_name(row.text(0).as_deref(), row.text(1).as_deref(), key);
        let animation = row.num(8).max(0.0) as u32;
        let skill = row.num(9).max(0.0) as u32;
        let editor_id = row.text(1).unwrap_or_default();
        let (class, mut damage_kind) = classify_weapon(
            rebalance,
            &[editor_id.as_str(), name.as_str()],
            animation,
            skill,
        );
        // New Vegas only, and 0 for what no person holds: then the class's.
        let strength = raw
            .as_ref()
            .and_then(|r| r.first("DNAM"))
            .and_then(fnv_esm::WeaponCombat::parse)
            .map_or(0, |c| c.strength.min(10) as i32);
        // Bit 1 of the DNAM's first flag byte: automatic.
        let automatic = raw
            .as_ref()
            .and_then(|r| r.first("DNAM"))
            .and_then(|d| d.get(12))
            .is_some_and(|flags| flags & 0x02 != 0);
        let ammo = self.weapon_ammo(&row)?;
        let caliber = match &ammo {
            Some(ammo) => self
                .row("ammo", &["name", "editor_id"], ammo)?
                .map(|r| caliber_key(&rebalance.table, r.text(0).as_deref(), r.text(1).as_deref())),
            None => None,
        };
        // A weapon with no condition at all (a broken one) is never used.
        let explosion = match &raw {
            Some(raw) => self.weapon_blast(raw, ammo.as_ref())?,
            None => None,
        };
        let explodes = explosion.is_some();
        let blast = match explosion {
            Some(damage) if row.num(14) > 0.0 => damage,
            _ => 0.0,
        };
        // A grenade by its class whose projectile does not explode (a ball)
        // lands: it is not explosion damage.
        if class == WeaponClass::Grenade && !explodes && damage_kind == SourceDamage::Explosive {
            damage_kind = SourceDamage::Ballistic;
        }
        let own = row.num(5).max(0.0) as f32;
        // Where the explosion is the main part, so is its damage type; a
        // weapon of its own kind (plasma, pulse, fire) keeps that.
        if blast > own && damage_kind == SourceDamage::Ballistic {
            damage_kind = SourceDamage::Explosive;
        }
        let source = SourceWeapon {
            name,
            class: Some(class),
            damage: own,
            blast,
            explodes,
            damage_kind,
            clip: row.num(6).max(0.0) as u32,
            value: round(row.num(3)),
            weight: row.num(4) as f32,
            ap: row.num(10) as f32,
            fire_rate: row.num(12) as f32,
            automatic,
            min_spread: row.num(11) as f32,
            range: row.num(13) as f32,
            strength,
            caliber,
            two_handed: matches!(animation, 2 | 5 | 6 | 7 | 8 | 9),
            voice: match &raw {
                Some(raw) => self.voice(raw, animation)?,
                None => None,
            },
        };
        Ok(Some((source, row, ammo)))
    }

    /// The source text of a record's script, when it has one.
    fn script_text(&self, key: &FormKey) -> Result<Option<String>, ConvertError> {
        let script = self
            .row("records", &["script"], key)?
            .and_then(|row| row.text(0))
            .and_then(|text| text.parse::<FormKey>().ok());
        Ok(match script {
            Some(script) => self
                .row("scripts", &["source"], &script)?
                .and_then(|row| row.text(0)),
            None => None,
        })
    }

    /// One item definition from the records, or `None` for a form that is
    /// no item (or not in the plugin list).
    fn make_item(
        &self,
        key: &FormKey,
        rebalance: &LoadedRebalance,
    ) -> Result<Option<Made>, ConvertError> {
        let Some(raw) = self.raw(key)? else {
            return Ok(None);
        };
        let r = &rebalance.table;
        let base_name =
            |row: &Row| display_name(row.text(0).as_deref(), row.text(1).as_deref(), key);
        let made = match raw.sig.as_str() {
            "WEAP" => {
                let Some((source, row, ammo)) = self.source_weapon(key, rebalance)? else {
                    return Ok(None);
                };
                let spec = emit::rebalance::weapon_spec(&source, r);
                let name = source.name.clone();
                if is_gadget(
                    source.damage + source.blast,
                    self.script_text(key)?.as_deref(),
                ) {
                    let stats = spec.stats;
                    let mut def = ItemDef::new(
                        ItemKind::Misc(MiscSpec {
                            stats,
                            extended: vault_formats::pro::ExtendedFlags::USE,
                            ..MiscSpec::default()
                        }),
                        ProtoText::new(&name, &format!("{name}{}.", worth(stats.cost))),
                    );
                    def.material = emit::proto::Material::Metal;
                    return Ok(Some(Made {
                        def,
                        info: ItemInfo {
                            pack: 1,
                            size: stats.size,
                            summary: format!(
                                "{} caps, weight {}, used (its script's OnFire)",
                                stats.cost, stats.weight
                            ),
                            model: row.text(2),
                            body: false,
                            armor: None,
                        },
                        ammo: None,
                    }));
                }
                let mut summary = format!(
                    "{:?} {:?}, {}-{} dmg, {} AP, range {}",
                    source.class.unwrap_or(r.default_class),
                    spec.code,
                    spec.damage[0],
                    spec.damage[1],
                    spec.ap_cost[0],
                    spec.ranges[0]
                );
                let mut description = format!(
                    "{name}: {} to {} damage, {} action points an attack, range {}",
                    spec.damage[0], spec.damage[1], spec.ap_cost[0], spec.ranges[0]
                );
                if spec.capacity > 0 {
                    summary.push_str(&format!(", {} rounds", spec.capacity));
                    description.push_str(&format!(", {} rounds a load", spec.capacity));
                }
                description.push('.');
                let size = spec.stats.size;
                let mut def =
                    ItemDef::new(ItemKind::Weapon(spec), ProtoText::new(&name, &description));
                def.material = emit::proto::Material::Metal;
                Made {
                    def,
                    info: ItemInfo {
                        pack: 1,
                        size,
                        summary,
                        model: row.text(2),
                        body: false,
                        armor: None,
                    },
                    ammo,
                }
            }
            "ARMO" => {
                let Some(row) = self.row(
                    "armors",
                    &[
                        "name",
                        "editor_id",
                        "model",
                        "value",
                        "weight",
                        "armor_rating",
                        "damage_threshold",
                        "biped_flags",
                    ],
                    key,
                )?
                else {
                    return Ok(None);
                };
                let name = base_name(&row);
                let body = (row.num(7) as i64) & BODY_SLOT != 0;
                let source = SourceArmor {
                    name: name.clone(),
                    dr: (row.num(5) / 100.0) as f32,
                    dt: row.num(6) as f32,
                    value: round(row.num(3)),
                    weight: row.num(4) as f32,
                    power_armor: body
                        && [row.text(1), row.text(0)]
                            .iter()
                            .flatten()
                            .any(|n| glob("*power*armor*", n)),
                };
                let spec = emit::rebalance::armor_spec(&source, r);
                let normal = emit::DamageType::Normal.index();
                let summary = format!(
                    "AC {}, DR {}%, DT {}",
                    spec.armor_class, spec.resistances[normal], spec.thresholds[normal]
                );
                let description = format!(
                    "{name}: armor class {}, damage resistance {} percent.",
                    spec.armor_class, spec.resistances[normal]
                );
                let size = spec.stats.size;
                let mut def = ItemDef::new(
                    ItemKind::Armor(spec.clone()),
                    ProtoText::new(&name, &description),
                );
                def.material = emit::proto::Material::Leather;
                Made {
                    def,
                    info: ItemInfo {
                        pack: 1,
                        size,
                        summary,
                        model: row.text(2),
                        body,
                        armor: Some(spec),
                    },
                    ammo: None,
                }
            }
            "AMMO" => {
                let Some(row) = self.row(
                    "ammo",
                    &[
                        "name",
                        "editor_id",
                        "model",
                        "value",
                        "weight",
                        "clip_rounds",
                    ],
                    key,
                )?
                else {
                    return Ok(None);
                };
                let name = base_name(&row);
                let source = SourceAmmo {
                    name: name.clone(),
                    caliber: caliber_key(r, row.text(0).as_deref(), row.text(1).as_deref()),
                    value: row.num(3) as f32,
                    weight: row.num(4) as f32,
                    damage_mult: 0.0,
                    dr_modifier: 0,
                    ac_modifier: 0,
                    pack: row.num(5).max(0.0) as u32,
                };
                let spec = emit::rebalance::ammo_spec(&source, r);
                let pack = spec.quantity.max(1) as u32;
                let summary = format!("calibre {}, {} a pack", spec.caliber, pack);
                let description = format!("{name}: {pack} rounds a pack.");
                let size = spec.stats.size;
                let mut def =
                    ItemDef::new(ItemKind::Ammo(spec), ProtoText::new(&name, &description));
                def.material = emit::proto::Material::Metal;
                Made {
                    def,
                    info: ItemInfo {
                        pack,
                        size,
                        summary,
                        model: row.text(2),
                        body: false,
                        armor: None,
                    },
                    ammo: None,
                }
            }
            "ALCH" => {
                let Some(row) = self.row(
                    "ingestibles",
                    &["name", "editor_id", "model", "value", "weight"],
                    key,
                )?
                else {
                    return Ok(None);
                };
                let name = base_name(&row);
                let source = self.source_aid(&raw, &row, name.clone())?;
                let spec = emit::rebalance::aid_spec(&source, r);
                let summary = format!(
                    "{} hp, {} rad, {} effects",
                    source.health,
                    source.radiation,
                    source.effects.len()
                );
                let description = if source.health > 0 {
                    format!("{name}: restores hit points.")
                } else if source.radiation > 0 {
                    format!("{name}: purges radiation.")
                } else {
                    format!("{name}: something to swallow.")
                };
                let size = spec.stats.size;
                let mut def =
                    ItemDef::new(ItemKind::Drug(spec), ProtoText::new(&name, &description));
                def.material = emit::proto::Material::Glass;
                Made {
                    def,
                    info: ItemInfo {
                        pack: 1,
                        size,
                        summary,
                        model: row.text(2),
                        body: false,
                        armor: None,
                    },
                    ammo: None,
                }
            }
            "KEYM" | "MISC" | "BOOK" | "NOTE" | "CMNY" | "IMOD" | "CHIP" | "CCRD" => {
                let object = self.records.base_object(key).map_err(stage)?;
                let (value, weight, model, name) = match &object {
                    Some(o) => (
                        o.value.unwrap_or(0),
                        o.weight.unwrap_or(0.0),
                        o.model.clone(),
                        display_name(o.name.as_deref(), o.editor_id.as_deref(), key),
                    ),
                    None => (
                        0,
                        0.0,
                        None,
                        display_name(raw.name.as_deref(), raw.editor_id.as_deref(), key),
                    ),
                };
                let stats = emit::proto::ItemStats {
                    size: i32::from(weight > 0.0),
                    weight: round(f64::from(weight * r.weight_scale)).max(0),
                    cost: round(value as f64 * f64::from(r.cost_scale)).max(0),
                    ..emit::proto::ItemStats::default()
                };
                let worth = worth(stats.cost);
                let (kind, description) = if raw.sig == "KEYM" {
                    (
                        ItemKind::Key(KeySpec { stats, code: 0 }),
                        format!("{name}: it opens a lock somewhere."),
                    )
                } else {
                    (
                        ItemKind::Misc(MiscSpec {
                            stats,
                            extended: misc_extended(&raw.sig, raw.first("DATA")),
                            ..MiscSpec::default()
                        }),
                        format!("{name}{worth}."),
                    )
                };
                let summary = format!("{} caps, weight {}", stats.cost, stats.weight);
                Made {
                    def: ItemDef::new(kind, ProtoText::new(&name, &description)),
                    info: ItemInfo {
                        pack: 1,
                        size: stats.size,
                        summary,
                        model,
                        body: false,
                        armor: None,
                    },
                    ammo: None,
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(made))
    }

    /// An ingestible's effects (`EFID` and `EFIT` pairs) and addiction
    /// (`ENIT`), by the magic effects' editor ids and actor values.
    fn source_aid(&self, raw: &Raw, row: &Row, name: String) -> Result<SourceAid, ConvertError> {
        let mut aid = SourceAid {
            name,
            value: round(row.num(3)),
            weight: row.num(4) as f32,
            ..SourceAid::default()
        };
        let mut effects: Vec<AidEffect> = Vec::new();
        for (sig, data) in &raw.subrecords {
            match sig.as_str() {
                "EFID" => {
                    let made = match u32_at(data, 0) {
                        Some(id) => self.raw(&self.resolve(&raw.plugin, id))?,
                        None => None,
                    };
                    let id = made.as_ref().and_then(|r| r.editor_id.as_ref());
                    let flags = made.as_ref().and_then(|r| u32_at(r.first("DATA")?, 0));
                    effects.push(AidEffect {
                        id: id.map(|id| id.to_ascii_lowercase()),
                        harmful: flags.unwrap_or(0) & EFFECT_HARMFUL != 0,
                        ..AidEffect::default()
                    });
                }
                "EFIT" => {
                    if let Some(effect) = effects.last_mut() {
                        effect.magnitude = u32_at(data, 0).unwrap_or(0).min(10_000) as i32;
                        effect.duration = u32_at(data, 8).unwrap_or(0).min(100_000);
                        effect.actor_value = i32_at(data, 16).unwrap_or(-1);
                    }
                }
                "CTDA" => {
                    let player = u32_at(data, 12)
                        .is_some_and(|id| self.resolve(&raw.plugin, id).local_id == PLAYER_BASE);
                    if let Some(effect) = effects.last_mut() {
                        effect.asks.extend(Ask::read(data, player));
                    }
                }
                "ENIT" => {
                    aid.addiction_chance = f32_at(data, 12).unwrap_or(0.0).clamp(0.0, 1.0);
                }
                _ => {}
            }
        }
        for effect in &effects {
            match applies(&effect.asks) {
                Some(false) => continue,
                Some(true) => {}
                None => {
                    for function in effect.asks.iter().filter(|a| a.answer.is_none()) {
                        self.unjudged
                            .borrow_mut()
                            .entry(function.function)
                            .or_default()
                            .insert(aid.name.clone());
                    }
                }
            }
            add_aid_effect(effect, &mut aid);
        }
        Ok(aid)
    }
}

use transpile::effects::{AidEffect, Ask, EFFECT_HARMFUL, PLAYER_BASE, applies};

/// Adds what `effect` does to `aid` (sharing health/radiation accumulation
/// with water activators via [`AidEffect::add_health_or_rad`]).
fn add_aid_effect(effect: &AidEffect, aid: &mut SourceAid) {
    if effect.add_health_or_rad(&mut aid.health, &mut aid.radiation) {
        return;
    }
    let Some(id) = effect.id.as_deref() else {
        return;
    };
    let stat = match effect.actor_value {
        5..=11 => Some(AidStat::Special((effect.actor_value - 5) as u8)),
        12 => Some(AidStat::ActionPoints),
        13 => Some(AidStat::CarryWeight),
        14 => Some(AidStat::CriticalChance),
        15 => Some(AidStat::HealingRate),
        17 => Some(AidStat::MeleeDamage),
        18 => Some(AidStat::DamageResistance),
        19 => Some(AidStat::PoisonResistance),
        20 => Some(AidStat::RadiationResistance),
        _ if id.contains("rad") => Some(AidStat::RadiationResistance),
        _ => None,
    };
    if let Some(stat) = stat {
        aid.effects.push(SourceEffect {
            stat,
            amount: if effect.harmful {
                -effect.magnitude
            } else {
                effect.magnitude
            },
            seconds: effect.duration as f32,
        });
    }
}

// ---------------------------------------------------------------------------
// Draws

/// How a leveled item list is resolved.
#[derive(Clone, Copy)]
enum Draw<'s> {
    /// The figure's rule, one entry by level ([`Source::figure_entries`]).
    Figure,
    /// Drawn, seeded by a reference's form key.
    Seeded(&'s str),
}

/// What the draws did, for the report.
#[derive(Debug, Clone, Default)]
struct DrawTally {
    lists: usize,
    empty: usize,
    nested_too_deep: usize,
}

fn roll(seed: &str, list: &FormKey, salt: u64) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hasher.update([0]);
    hasher.update(list.to_string().as_bytes());
    hasher.update(salt.to_le_bytes());
    let digest = hasher.finalize();
    u64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

impl Source<'_> {
    /// `count` of `key` with every leveled item list in it resolved by
    /// `draw`, appended to `out` (counts multiplied down the lists).
    #[allow(clippy::too_many_arguments)]
    fn expand(
        &self,
        key: &FormKey,
        count: i64,
        draw: Draw<'_>,
        level: i32,
        depth: usize,
        out: &mut Vec<(FormKey, i64)>,
        tally: &mut DrawTally,
    ) -> Result<(), ConvertError> {
        if count <= 0 {
            return Ok(());
        }
        if depth > MAX_CHAIN {
            tally.nested_too_deep += 1;
            return Ok(());
        }
        let list = match self.decode(key)? {
            Some((raw, fnv_esm::Record::Leveled(list)))
                if list.kind == fnv_esm::LeveledKind::Item =>
            {
                (raw, list)
            }
            Some(_) => {
                out.push((key.clone(), count));
                return Ok(());
            }
            None => return Ok(()),
        };
        let (raw, list) = list;
        tally.lists += 1;
        let entries: Vec<(FormKey, i64)> = match draw {
            Draw::Figure => self
                .figure_entries(key, &raw, &list, level)
                .into_iter()
                .map(|(k, c)| (k, c.saturating_mul(count)))
                .collect(),
            Draw::Seeded(seed) => {
                let chance_none = u64::from(list.chance_none.unwrap_or(0).min(100));
                if chance_none > 0 && roll(seed, key, u64::MAX) % 100 < chance_none {
                    tally.empty += 1;
                    return Ok(());
                }
                let eff = self.effective_leveled_entries(key, &raw, &list);
                if list.uses_all() {
                    eff.into_iter()
                        .map(|(_, k, c)| (k, c.saturating_mul(count)))
                        .collect()
                } else {
                    let mut eligible: Vec<&(i16, FormKey, i64)> = eff
                        .iter()
                        .filter(|(l, _, _)| i32::from(*l) <= level)
                        .collect();
                    if eligible.is_empty() {
                        let low = eff.iter().map(|(l, _, _)| *l).min();
                        eligible = eff.iter().filter(|(l, _, _)| Some(*l) == low).collect();
                    }
                    if eligible.is_empty() {
                        tally.empty += 1;
                        return Ok(());
                    }
                    let each = list.flags.unwrap_or(0) & fnv_esm::LeveledList::FLAG_EACH != 0;
                    let picks = if each { count.min(100) } else { 1 };
                    (0..picks)
                        .map(|k| {
                            let (_, form, c) = eligible
                                [(roll(seed, key, k as u64) % eligible.len() as u64) as usize];
                            (
                                form.clone(),
                                if each { *c } else { c.saturating_mul(count) },
                            )
                        })
                        .collect()
                }
            }
        };
        for (entry, n) in entries {
            self.expand(&entry, n, draw, level, depth + 1, out, tally)?;
        }
        Ok(())
    }

    /// The merchant container of a placed person (`XMRC`): the chest's
    /// reference and its base, read from the records, as the chest mostly
    /// stands in a cell of its own that no map of the person shows.
    fn merchant_chest(&self, person: &FormKey) -> Result<Option<(FormKey, FormKey)>, ConvertError> {
        let named = |key: &FormKey, sig: &str| -> Result<Option<FormKey>, ConvertError> {
            Ok(self.raw(key)?.and_then(|raw| {
                let id = u32_at(raw.first(sig)?, 0).filter(|id| *id != 0)?;
                Some(self.resolve(&raw.plugin, id))
            }))
        };
        let Some(chest) = named(person, "XMRC")? else {
            return Ok(None);
        };
        Ok(named(&chest, "NAME")?.map(|base| (chest, base)))
    }

    /// An inventory (the `inventory` table's rows of `owner`) resolved by
    /// `draw`, equal items merged in first-seen order.
    fn inventory(
        &self,
        owner: &FormKey,
        draw: Draw<'_>,
        level: i32,
        tally: &mut DrawTally,
    ) -> Result<Vec<(FormKey, i64)>, ConvertError> {
        let mut out = Vec::new();
        for (item, count) in self.records.inventory(owner).map_err(stage)? {
            if let Some(item) = item {
                self.expand(&item, i64::from(count), draw, level, 0, &mut out, tally)?;
            }
        }
        let mut merged: Vec<(FormKey, i64)> = Vec::new();
        for (key, n) in out {
            match merged.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = slot.1.saturating_add(n),
                None => merged.push((key, n)),
            }
        }
        Ok(merged)
    }
}

// ---------------------------------------------------------------------------
// Art

/// Ground sprites and inventory icons of items no placed reference draws:
/// the item's model rendered as the sprite stage renders a prop (cached in
/// `<out>/sprites/` by the same key scheme), and an icon rendered
/// [`ICON_SCALE`] times larger from the same model.
struct ItemArt<'a> {
    inputs: &'a Inputs,
    mir: &'a Mir,
    map: &'a PaletteMap,
    prefix: Vec<u8>,
    icon_prefix: Vec<u8>,
    renderer: Option<Box<dyn foundry_render::Renderer>>,
    icon_renderer: Option<Box<dyn foundry_render::Renderer>>,
    source: Option<Option<mir::DataSource>>,
    tally: ArtTally,
}

/// Where item art came from, for the report.
#[derive(Debug, Clone, Default)]
struct ArtTally {
    from_extract: usize,
    from_install: usize,
    cached: usize,
    rendered: usize,
    placeholders: usize,
    failures: Vec<String>,
}

/// Textures by path: the extraction's, else the install's.
struct ItemTextures<'a> {
    mir: &'a Mir,
    source: Option<&'a mir::DataSource>,
    cache: RefCell<BTreeMap<String, Option<foundry_render::Texture>>>,
}

impl ItemTextures<'_> {
    fn bytes_hash(&self, path: &str) -> String {
        if let Some(hash) = self.mir.texture_hash(path) {
            return hash.to_owned();
        }
        match self.source.and_then(|s| s.read(path).ok().flatten()) {
            Some(bytes) => mir::content_hash(&bytes),
            None => "missing".to_owned(),
        }
    }
}

impl foundry_render::TextureSource for ItemTextures<'_> {
    fn texture(&self, path: &str) -> Option<std::borrow::Cow<'_, foundry_render::Texture>> {
        let mut cache = self.cache.borrow_mut();
        let slot = cache.entry(path.to_owned()).or_insert_with(|| {
            if let Some(hash) = self.mir.texture_hash(path)
                && let Ok(image) = self.mir.texture(hash)
            {
                return Some(foundry_render::Texture {
                    width: image.width,
                    height: image.height,
                    rgba: image.rgba,
                });
            }
            let bytes = self.source?.read(path).ok()??;
            let image = dds::decode(&bytes).ok()?;
            Some(foundry_render::Texture {
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            })
        });
        slot.clone().map(std::borrow::Cow::Owned)
    }
}

impl<'a> ItemArt<'a> {
    fn new(
        inputs: &'a Inputs,
        mir: &'a Mir,
        map: &'a PaletteMap,
        palette_bytes: &[u8],
    ) -> Result<Self, ConvertError> {
        let backend = match inputs.backend {
            foundry_render::Backend::Auto => foundry_render::Backend::Cpu,
            other => other,
        };
        let prefix = crate::sprites::key_prefix(inputs, backend, palette_bytes)?;
        let mut icon = Sha256::new();
        icon.update(&prefix);
        icon.update(format!("inventory icon x{ICON_SCALE}").as_bytes());
        Ok(ItemArt {
            inputs,
            mir,
            map,
            prefix,
            icon_prefix: icon.finalize().to_vec(),
            renderer: None,
            icon_renderer: None,
            source: None,
            tally: ArtTally::default(),
        })
    }

    fn icon_calibration(&self) -> foundry_render::Calibration {
        let mut c = self.inputs.calibration.clone();
        c.tile_metres /= ICON_SCALE;
        c.pixels_per_metre_vertical *= ICON_SCALE;
        c
    }

    fn data_source(&mut self) -> Option<&mir::DataSource> {
        if self.source.is_none() {
            self.source =
                Some(mir::DataSource::new(&self.inputs.data_dir, &self.inputs.slice.plugins).ok());
        }
        self.source.as_ref().and_then(Option::as_ref)
    }

    /// The mesh of a model: the extraction's, else read and parsed from the
    /// install; and a stable id of its bytes.
    fn mesh(&mut self, model: &str) -> Option<(nif::StaticMesh, String)> {
        if let Some(hash) = self.mir.mesh_hash(model).map(str::to_owned)
            && let Ok(mesh) = self.mir.mesh(&hash)
        {
            self.tally.from_extract += 1;
            return Some((mesh, hash));
        }
        let path = mir::normalize_mesh_path(model);
        let bytes = self.data_source()?.read(&path).ok()??;
        let mesh = nif::parse(&bytes)
            .and_then(|f| nif::extract_mesh(&f))
            .ok()?;
        self.tally.from_install += 1;
        Some((mesh, mir::content_hash(&bytes)))
    }

    /// One still of `mesh` through `renderer`, cached under `key`:
    /// `(pixels, width, height, shift)`.
    fn still(
        &mut self,
        key: &str,
        mesh: &nif::StaticMesh,
        icon: bool,
    ) -> Result<(Vec<u8>, u32, u32, [i16; 2]), String> {
        let dir = self.inputs.sprites_dir();
        let frm_path = dir.join(format!("{key}.frm"));
        if let Ok(bytes) = std::fs::read(&frm_path)
            && let Ok(archive) = vault_formats::frm::FrmArchive::parse(&bytes)
            && let Some(frame) = archive.frame(0, 0)
        {
            self.tally.cached += 1;
            return Ok((
                frame.pixels().to_vec(),
                u32::from(frame.width),
                u32::from(frame.height),
                archive.shifts[0],
            ));
        }
        if mesh.primitives.is_empty() {
            return Err("the mesh has no geometry".to_owned());
        }
        let calibration = if icon {
            self.icon_calibration()
        } else {
            self.inputs.calibration.clone()
        };
        let slot = if icon {
            &mut self.icon_renderer
        } else {
            &mut self.renderer
        };
        if slot.is_none() {
            *slot = Some(
                foundry_render::renderer(self.inputs.backend, &calibration)
                    .map_err(|e| e.to_string())?,
            );
        }
        let source = self.source.as_ref().and_then(Option::as_ref);
        let textures = ItemTextures {
            mir: self.mir,
            source,
            cache: RefCell::new(BTreeMap::new()),
        };
        let scene = foundry_render::Scene {
            anchor: [0.0; 3],
            instances: vec![foundry_render::Instance::new(
                mesh,
                foundry_render::Instance::IDENTITY,
                &textures,
            )],
        };
        let renderer = slot.as_mut().expect("made above");
        let output = renderer
            .render(&scene, foundry_render::Window::Fit)
            .map_err(|e| e.to_string())?;
        let indexed = quantize::quantize(
            &output.rgba,
            output.width,
            output.height,
            self.map,
            quantize::Dither::None,
        )
        .map_err(|e| e.to_string())?;
        if indexed.iter().all(|p| *p == 0) {
            return Err("the render is empty".to_owned());
        }
        let placed = emit::placed_frame(&indexed, output.width, output.height, output.origin)
            .map_err(|e| e.to_string())?;
        let spec = emit::FrmSpec {
            fps: 0,
            action_frame: 0,
            directions: vec![emit::FrmDirection {
                shift: placed.shift,
                frames: vec![placed.frame.clone()],
            }],
        };
        let bytes =
            emit::FormatWriters::frm(&emit::LocalWriters, &spec).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&frm_path, bytes).map_err(|e| e.to_string())?;
        self.tally.rendered += 1;
        Ok((
            placed.frame.pixels,
            u32::from(placed.frame.width),
            u32::from(placed.frame.height),
            placed.shift,
        ))
    }

    /// A ground sprite and an inventory icon for an item of `kind` drawn
    /// by `model`; a small placeholder (no icon) when the model cannot be
    /// rendered.
    fn art(
        &mut self,
        model: Option<&str>,
        kind: &str,
        label: &str,
    ) -> (ArtImage, Option<ItemIcon>) {
        // A logic-only build renders nothing: every item takes the
        // placeholder (`crate::logic_only`).
        let logic_only = self.inputs.logic_only;
        let rendered = model.filter(|_| !logic_only).and_then(|model| {
            let (mesh, id) = self.mesh(model)?;
            let textures = ItemTextures {
                mir: self.mir,
                source: self.source.as_ref().and_then(Option::as_ref),
                cache: RefCell::new(BTreeMap::new()),
            };
            let key_for = |prefix: &[u8]| {
                let mut hasher = Sha256::new();
                hasher.update(prefix);
                hasher.update(id.as_bytes());
                for path in mesh.texture_paths() {
                    hasher.update(path.as_bytes());
                    hasher.update([0]);
                    hasher.update(textures.bytes_hash(&path).as_bytes());
                    hasher.update([0]);
                }
                hasher
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            };
            let (sprite_key, icon_key) = (
                key_for(&self.prefix.clone()),
                key_for(&self.icon_prefix.clone()),
            );
            drop(textures);
            let ground = match self.still(&sprite_key, &mesh, false) {
                Ok(g) => g,
                Err(e) => {
                    self.tally.failures.push(format!("{label}: {e}"));
                    return None;
                }
            };
            let icon = self.still(&icon_key, &mesh, true).ok();
            Some((ground, icon))
        });
        match rendered {
            Some(((pixels, width, height, shift), icon)) => (
                ArtImage {
                    category: ArtCategory::Items,
                    width,
                    height,
                    pixels,
                    shift,
                    source: model.unwrap_or_default().to_owned(),
                },
                icon.map(|(pixels, width, height, _)| ItemIcon::Indexed {
                    width,
                    height,
                    pixels,
                }),
            ),
            None => {
                self.tally.placeholders += 1;
                (placeholder(self.map, kind, label), None)
            }
        }
    }
}

/// A small box in a colour per kind, with a dark rim, standing on its hex.
fn placeholder(map: &PaletteMap, kind: &str, label: &str) -> ArtImage {
    let (width, height) = (12u32, 8u32);
    let colour: [u8; 3] = match kind {
        "weapon" => [120, 120, 130],
        "armor" => [140, 100, 60],
        "ammo" => [180, 150, 60],
        "drug" => [200, 60, 60],
        "key" => [210, 190, 80],
        _ => [150, 140, 120],
    };
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let rim = x == 0 || y == 0 || x == width - 1 || y == height - 1;
            let c = if rim { [40, 36, 30] } else { colour };
            rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let pixels = quantize::quantize(&rgba, width, height, map, quantize::Dither::None)
        .unwrap_or_else(|_| vec![1; (width * height) as usize])
        .into_iter()
        .map(|p| p.max(1))
        .collect();
    ArtImage {
        category: ArtCategory::Items,
        width,
        height,
        pixels,
        shift: [0, 0],
        source: format!("placeholder {label}"),
    }
}

// ---------------------------------------------------------------------------
// Sides

/// A placed person's side and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub hostile: bool,
    pub reason: String,
    /// Whether the actor's AI data was found (else the patterns decided).
    pub from_records: bool,
    /// The AI data's confidence, 0 (cowardly) to 4 (foolhardy).
    pub confidence: Option<u8>,
}

/// The player's faction and its relations, read once.
struct PlayerFaction {
    key: Option<FormKey>,
    relations: Vec<(FormKey, i32, u32)>,
}

impl Source<'_> {
    fn player_faction(&self, editor_id: &str) -> Result<PlayerFaction, ConvertError> {
        let key = self
            .records
            .find_editor_id(editor_id)
            .map_err(stage)?
            .into_iter()
            .find(|k| self.raw(k).ok().flatten().is_some_and(|r| r.sig == "FACT"));
        let relations = match &key {
            Some(k) => self.relations(k)?,
            None => Vec::new(),
        };
        Ok(PlayerFaction { key, relations })
    }

    /// The side of an actor (module notes; [`crate::rebalance::Hostility`])
    /// and its confidence.
    fn side(
        &self,
        actor: &FormKey,
        actor_editor_id: Option<&str>,
        player: &PlayerFaction,
        rules: &crate::rebalance::Hostility,
    ) -> Result<Side, ConvertError> {
        let mut side = self.side_of(actor, actor_editor_id, player, rules)?;
        side.confidence = self
            .actor_supplier(actor, USE_AI_DATA)?
            .and_then(|(_, raw, _)| raw.first("AIDT").and_then(|d| d.get(1).copied()));
        Ok(side)
    }

    fn side_of(
        &self,
        actor: &FormKey,
        actor_editor_id: Option<&str>,
        player: &PlayerFaction,
        rules: &crate::rebalance::Hostility,
    ) -> Result<Side, ConvertError> {
        let factions: Vec<FormKey> = match self.actor_supplier(actor, USE_FACTIONS)? {
            Some((_, raw, record)) => match &record {
                fnv_esm::Record::Npc(npc) => npc.factions.as_slice(),
                fnv_esm::Record::Creature(creature) => creature.factions.as_slice(),
                _ => &[],
            }
            .iter()
            .map(|f| self.resolve(&raw.plugin, f.faction.0))
            .collect(),
            None => Vec::new(),
        };
        let mut names: Vec<String> = actor_editor_id.map(str::to_owned).into_iter().collect();
        for faction in &factions {
            if let Some(raw) = self.raw(faction)?
                && let Some(id) = &raw.editor_id
            {
                names.push(id.clone());
            }
        }
        if let Some(pattern) = rules
            .friendly_patterns
            .iter()
            .find(|p| names.iter().any(|n| glob(p, n)))
        {
            return Ok(Side {
                hostile: false,
                reason: format!("friendly pattern {pattern}"),
                from_records: false,
                confidence: None,
            });
        }
        let aggression = match self.actor_supplier(actor, USE_AI_DATA)? {
            Some((_, raw, _)) => raw.first("AIDT").and_then(|d| d.first().copied()),
            None => None,
        };
        let Some(aggression) = aggression else {
            let hostile = rules
                .hostile_patterns
                .iter()
                .find(|p| names.iter().any(|n| glob(p, n)));
            return Ok(Side {
                hostile: hostile.is_some(),
                reason: match hostile {
                    Some(p) => format!("no AI data; hostile pattern {p}"),
                    None => "no AI data; no hostile pattern".to_owned(),
                },
                from_records: false,
                confidence: None,
            });
        };
        // The relation between one of the actor's factions and the
        // player's, either way round: enemy (1), or friend or ally (2, 3).
        let mut enemy = None;
        let mut friend = None;
        if let Some(player_key) = &player.key {
            for faction in &factions {
                let mut reactions: Vec<u32> = player
                    .relations
                    .iter()
                    .filter(|(other, _, _)| other == faction)
                    .map(|(_, _, r)| *r)
                    .collect();
                reactions.extend(
                    self.relations(faction)?
                        .iter()
                        .filter(|(other, _, _)| other == player_key)
                        .map(|(_, _, r)| *r),
                );
                let label = self
                    .raw(faction)?
                    .and_then(|r| r.editor_id.clone())
                    .unwrap_or_else(|| faction.to_string());
                if reactions.contains(&1) && enemy.is_none() {
                    enemy = Some(label.clone());
                }
                if reactions.iter().any(|r| *r == 2 || *r == 3) && friend.is_none() {
                    friend = Some(label);
                }
            }
        }
        let side = if aggression >= rules.hostile_aggression {
            match &friend {
                Some(f) => Side {
                    hostile: false,
                    reason: format!("aggression {aggression}, but {f} is the player's friend"),
                    from_records: true,
                    confidence: None,
                },
                None => Side {
                    hostile: true,
                    reason: format!("aggression {aggression} (attacks on sight)"),
                    from_records: true,
                    confidence: None,
                },
            }
        } else if aggression >= rules.enemy_aggression
            && let Some(e) = &enemy
        {
            Side {
                hostile: true,
                reason: format!("aggression {aggression}, {e} is the player's enemy"),
                from_records: true,
                confidence: None,
            }
        } else {
            Side {
                hostile: false,
                reason: format!(
                    "aggression {aggression}{}",
                    match &enemy {
                        Some(e) => format!(", {e} an enemy, but it attacks only when attacked"),
                        None => String::new(),
                    }
                ),
                from_records: true,
                confidence: None,
            }
        };
        Ok(side)
    }

    /// An actor's attributes and skills (`DATA`, `DNAM` of the NPC that
    /// supplies its stats at `level`).
    fn actor_figures(&self, actor: &FormKey, level: i32) -> Result<Figures, ConvertError> {
        let Some((_, _, npc)) = self.supplier(actor, USE_STATS, level)? else {
            return Ok(([5; 7], Vec::new()));
        };
        let special = npc
            .stats
            .map_or([5; 7], |s| s.attributes.map(|a| i32::from(a).clamp(1, 10)));
        let mut skills = Vec::new();
        if let Some(dnam) = npc.skills {
            // The fourteen skills in actor value order, from Barter (32).
            let game_skills: [Option<SourceSkill>; 14] = [
                Some(SourceSkill::Barter),
                Some(SourceSkill::BigGuns),
                Some(SourceSkill::EnergyWeapons),
                Some(SourceSkill::Explosives),
                Some(SourceSkill::Lockpick),
                Some(SourceSkill::Medicine),
                Some(SourceSkill::MeleeWeapons),
                Some(SourceSkill::Repair),
                Some(SourceSkill::Science),
                Some(SourceSkill::SmallGuns),
                Some(SourceSkill::Sneak),
                Some(SourceSkill::Speech),
                None,
                Some(SourceSkill::Unarmed),
            ];
            for (i, skill) in game_skills.iter().enumerate() {
                if let Some(skill) = skill {
                    let value = i32::from(dnam.values[i]) + i32::from(dnam.offsets[i]);
                    skills.push((*skill, value.clamp(0, 100)));
                }
            }
        }
        Ok((special, skills))
    }

    /// `doc` with the statistics of its list's entry at `level`, and the
    /// level they are of: `doc` as it is, at level 1, when the entry is
    /// another kind of actor, or a creature with another body than the one
    /// drawn (its looks stay those of the lowest entry).
    fn actor_at(
        &self,
        doc: &mir::ActorDoc,
        level: i32,
    ) -> Result<(mir::ActorDoc, i32), ConvertError> {
        let mut at = doc.clone();
        if level <= 1 {
            return Ok((at, 1));
        }
        match (
            self.actor_supplier_at(&doc.form, USE_STATS, level)?,
            &mut at.creature,
        ) {
            (Some((_, _, fnv_esm::Record::Npc(npc))), None) => {
                let Some(stats) = npc.stats else {
                    return Ok((at, 1));
                };
                at.health = stats.base_health;
                at.level = stored_level(npc.base);
            }
            (Some((_, _, fnv_esm::Record::Creature(creature))), Some(facts)) => {
                let body = |level| -> Result<_, ConvertError> {
                    Ok(match self.actor_supplier_at(&doc.form, USE_MODEL, level)? {
                        Some((_, _, fnv_esm::Record::Creature(c))) => {
                            Some((c.common.model, c.model_list))
                        }
                        _ => None,
                    })
                };
                let Some(data) = creature.data else {
                    return Ok((at, 1));
                };
                if body(level)? != body(1)? {
                    return Ok((at, 1));
                }
                at.health = i32::from(data.health);
                at.level = stored_level(creature.base);
                facts.combat_skill = data.combat_skill;
                facts.magic_skill = data.magic_skill;
                facts.stealth_skill = data.stealth_skill;
                facts.damage = data.damage;
                facts.attributes = data.attributes;
            }
            _ => return Ok((at, 1)),
        }
        Ok((at, level))
    }

    /// A game setting's number, by its editor id.
    fn setting(&self, editor_id: &str) -> Result<Option<f32>, ConvertError> {
        if let Some(known) = self.settings.borrow().get(editor_id) {
            return Ok(*known);
        }
        let mut value = None;
        for key in self.records.find_editor_id(editor_id).map_err(stage)? {
            if let Some((_, fnv_esm::Record::GameSetting(setting))) = self.decode(&key)? {
                value = setting.value.and_then(|v| v.as_f32()).or(value);
            }
        }
        self.settings
            .borrow_mut()
            .insert(editor_id.to_owned(), value);
        Ok(value)
    }

    /// The hit points the source gives a person whose figures it works out
    /// (contracts 14.97): the stored base health, plus endurance and level
    /// by the game's own settings, of the record that supplies the
    /// statistics at `level`. `None` for anyone else (the stored health is
    /// the whole figure), and when the data lacks a setting.
    pub(crate) fn worked_health(
        &self,
        actor: &FormKey,
        level: i32,
    ) -> Result<Option<i32>, ConvertError> {
        let Some((_, _, npc)) = self.supplier(actor, USE_STATS, level)? else {
            return Ok(None);
        };
        let (Some(base), Some(stats)) = (npc.base, npc.stats) else {
            return Ok(None);
        };
        if base.flags & crate::map::AUTO_FIGURES == 0 {
            return Ok(None);
        }
        let (Some(per_endurance), Some(per_level)) = (
            self.setting(NPC_HEALTH_PER_ENDURANCE)?,
            self.setting(NPC_HEALTH_PER_LEVEL)?,
        ) else {
            return Ok(None);
        };
        let added = f32::from(stats.attributes[2]) * per_endurance
            + stored_level(Some(base)) as f32 * per_level;
        Ok(Some(stats.base_health.saturating_add(added.round() as i32)))
    }

    /// The least level of the encounter zone a placed actor stands in: its
    /// own (`XEZN`), else its cell's, else its worldspace's; 0 without one.
    fn zone_level(&self, reference: &FormKey) -> Result<i32, ConvertError> {
        let zone_of = |key: &FormKey| -> Result<Option<FormKey>, ConvertError> {
            Ok(self.raw(key)?.and_then(|raw| {
                let id = u32_at(raw.first("XEZN")?, 0).filter(|id| *id != 0)?;
                Some(self.resolve(&raw.plugin, id))
            }))
        };
        let mut zone = zone_of(reference)?;
        if zone.is_none()
            && let Some(row) = self.records.placed_ref(reference).map_err(stage)?
        {
            // A persistent reference is filed in its worldspace's own cell,
            // not in the one it stands in.
            let cell = match (&row.worldspace, row.position) {
                (Some(world), Some([x, y, _])) => self
                    .records
                    .exterior_cell(
                        world,
                        (x / CELL_SIDE).floor() as i32,
                        (y / CELL_SIDE).floor() as i32,
                    )
                    .map_err(stage)?,
                _ => row.cell,
            };
            for place in [cell, row.worldspace].into_iter().flatten() {
                if zone.is_none() {
                    zone = zone_of(&place)?;
                }
            }
        }
        // ECZN DATA: the owner (4 bytes), a rank, the least level.
        Ok(match zone {
            Some(zone) => self
                .raw(&zone)?
                .and_then(|raw| raw.first("DATA")?.get(5).copied())
                .map_or(0, |level| i32::from(level as i8)),
            None => 0,
        })
    }

    /// The best weapon of an inventory by the actor documents' rank
    /// ([`mir::weapon_rank`]; the first of equal ones), of those `usable`.
    fn best_weapon(
        &self,
        inventory: &[(FormKey, i64)],
        usable: impl Fn(&FormKey) -> bool,
    ) -> Result<Option<FormKey>, ConvertError> {
        let mut best: Option<((u8, f32), &FormKey)> = None;
        for (key, _) in inventory {
            let Some((_, fnv_esm::Record::Weapon(weapon))) = self.decode(key)? else {
                continue;
            };
            if weapon.common.model.as_deref().is_none_or(str::is_empty) || !usable(key) {
                continue;
            }
            let combat = weapon.combat().unwrap_or_default();
            let damage = weapon.data.map_or(0.0, |d| f32::from(d.damage));
            let rank = mir::weapon_rank(combat.animation_type, damage, combat.fire_rate);
            if best.is_none_or(|(held, _)| held < rank) {
                best = Some((rank, key));
            }
        }
        Ok(best.map(|(_, key)| key.clone()))
    }
}

/// An exterior cell's side, source units.
const CELL_SIDE: f64 = 4096.0;

/// An actor's stored level, or the least one when it follows the player's
/// (as the actor documents have it).
fn stored_level(base: Option<fnv_esm::ActorBase>) -> i32 {
    const FOLLOWS_PLAYER: u32 = 0x80;
    match base {
        Some(b) if b.flags & FOLLOWS_PLAYER != 0 => i32::from(b.calc_min).max(1),
        Some(b) => i32::from(b.level),
        None => 0,
    }
}

// ---------------------------------------------------------------------------
// The catalogue

/// An actor's attributes and skills.
type Figures = ([i32; 7], Vec<(SourceSkill, i32)>);
/// An AI packet's number and what it is.
type Packet = (i32, String);
/// A person to equip.
struct Person<'a> {
    placement: &'a map_builder::CritterPlacement,
    reference: &'a mir::Reference,
    /// The actor document, with the statistics of `level`.
    doc: mir::ActorDoc,
    /// The level its statistics are met at (contracts 14.59).
    level: i32,
    /// Its goods and weapon are of that level too.
    goods: bool,
    inventory: Vec<(FormKey, i64)>,
    /// What the merchant container holds.
    stock: Vec<(FormKey, i64)>,
}

/// What the level rules did, for the report.
#[derive(Debug, Default)]
struct LevelTally {
    /// By rule: actors, those of a level above 1, those whose statistics
    /// changed, those whose entry has another body.
    rules: BTreeMap<String, [usize; 4]>,
    /// People whose best weapon their sprite cannot hold.
    other_weapon: usize,
}

impl LevelTally {
    fn count(&mut self, area: &str, wished: i32, level: i32, changed: bool) {
        let row = self.rules.entry(area.to_owned()).or_default();
        row[0] += 1;
        row[1] += usize::from(wished > 1);
        row[2] += usize::from(changed);
        row[3] += usize::from(level < wished);
    }

    fn report(&self, rules: &[crate::rebalance::LevelRule], notes: &mut Vec<String>) {
        for rule in rules {
            let [actors, above, changed, kept] =
                self.rules.get(&rule.area).copied().unwrap_or_default();
            notes.push(format!(
                "levels of {:?} (level {}, zone up to {}, goods {}): {actors} actors, {above} above \
                 level 1, {changed} with other statistics, {kept} kept at level 1 as the entry is \
                 another kind or body",
                rule.area, rule.level, rule.zone_up_to, rule.goods
            ));
        }
        if self.other_weapon > 0 {
            notes.push(format!(
                "levels: {} people carry a better weapon of their level that their sprite cannot \
                 hold; they hold one it can",
                self.other_weapon
            ));
        }
    }
}

/// What the map stage hands the catalogue.
pub struct CatalogueInput<'a> {
    pub inputs: &'a Inputs,
    pub mir: &'a Mir,
    pub rebalance: &'a LoadedRebalance,
    /// The window's references.
    pub references: &'a [mir::Reference],
    /// The slicer's art and placements.
    pub art: &'a [map_slicer::ArtImage],
    pub placements: &'a [map_slicer::Placement],
    /// The people the builder will place.
    pub critters: &'a [map_builder::CritterPlacement],
    /// Where each of them belongs, by reference: its map's stem and the
    /// area's name, for the level rules (contracts 14.59).
    pub homes: &'a BTreeMap<String, Vec<String>>,
    /// For somebody no record places (a script makes it), a reference at
    /// the place: its encounter zone counts.
    pub stand_ins: &'a BTreeMap<String, FormKey>,
    /// A whole world: friendly people take the packet of their confidence
    /// ([`crate::rebalance::Hostility::confidence_packets`]).
    pub by_confidence: bool,
    /// The base game's files (`data/ai.txt`).
    pub base: &'a BTreeMap<String, Vec<u8>>,
    pub palette_map: &'a PaletteMap,
    pub palette_bytes: &'a [u8],
}

/// One person's side and kit, for the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonLoot {
    pub name: String,
    pub reference: String,
    pub side: Side,
    pub ai_packet: i32,
    pub team: i32,
    pub weapon: Option<String>,
    pub armor: Option<String>,
    pub carried: usize,
    pub dropped: usize,
}

/// One item for the gallery and the report.
#[derive(Debug, Clone)]
pub struct ItemEntry {
    pub key: String,
    pub name: String,
    pub kind: &'static str,
    pub summary: String,
    /// Where it was found: `placed`, `container`, `person`, `ammunition`,
    /// `lock` (a lock's key), `merchant` (a merchant's chest), `code` (the
    /// slice's code names it).
    pub found: String,
    /// The ground art (indexed, shift) and the icon, when known.
    pub ground: Option<(Vec<u8>, u32, u32)>,
    pub icon: Option<(Vec<u8>, u32, u32)>,
}

/// What the catalogue made, beside it.
#[derive(Debug, Clone, Default)]
pub struct CatalogueReport {
    pub rebalance: String,
    pub items: Vec<ItemEntry>,
    pub placed_items: usize,
    pub containers: usize,
    pub filled_containers: usize,
    pub container_stacks: usize,
    pub truncated_containers: usize,
    pub locked: usize,
    pub doors: usize,
    pub keyed_doors: usize,
    /// Doors and containers with a sound letter, and those of them whose
    /// kind nothing told (contracts 14.218).
    pub openings: usize,
    pub plain_openings: usize,
    pub named: usize,
    pub people: Vec<PersonLoot>,
    /// People who carry the stock of their merchant container.
    pub merchants: usize,
    pub hostile_packet: (i32, String),
    pub friendly_packet: (i32, String),
    pub leveled_lists: usize,
    pub empty_draws: usize,
    pub art: String,
    pub notes: Vec<String>,
    pub footprints: usize,
}

impl CatalogueReport {
    /// Plain lines for `map-report.md`.
    pub fn lines(&self) -> Vec<String> {
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for item in &self.items {
            *kinds.entry(item.kind).or_default() += 1;
        }
        let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{n} {k}")).collect();
        let hostile = self.people.iter().filter(|p| p.side.hostile).count();
        let armed = self.people.iter().filter(|p| p.weapon.is_some()).count();
        let from_records = self.people.iter().filter(|p| p.side.from_records).count();
        let mut lines = vec![
            format!("rebalance tables: {}", self.rebalance),
            format!(
                "items defined: {} ({})",
                self.items.len(),
                if kinds.is_empty() {
                    "none".to_owned()
                } else {
                    kinds.join(", ")
                }
            ),
            format!(
                "placed: {} item references on the ground; {} containers ({} filled, {} stacks, {} cut to \
                 the stack limit); {} doors ({} keyed); {} locked; {} named references",
                self.placed_items,
                self.containers,
                self.filled_containers,
                self.container_stacks,
                self.truncated_containers,
                self.doors,
                self.keyed_doors,
                self.locked,
                self.named
            ),
            format!(
                "sounds of doors and containers: {}, {} of them the plain ones",
                self.openings, self.plain_openings
            ),
            format!(
                "leveled item lists drawn: {}, {} gave nothing",
                self.leveled_lists, self.empty_draws
            ),
            format!(
                "people: {} ({hostile} hostile, {} friendly; {armed} armed); sides from the \
                 records' AI data and factions for {from_records} of them",
                self.people.len(),
                self.people.len() - hostile
            ),
            format!(
                "hostile: team and AI packet {} ({}); friendly: packet {} ({})",
                self.hostile_packet.0,
                self.hostile_packet.1,
                self.friendly_packet.0,
                self.friendly_packet.1
            ),
            format!("item art: {}", self.art),
        ];
        if self.merchants > 0 {
            lines.push(format!(
                "merchants who carry the stock of their chest: {}",
                self.merchants
            ));
        }
        if self.footprints > 0 {
            lines.push(format!(
                "furniture footprints handed to the builder: {}",
                self.footprints
            ));
        }
        for note in &self.notes {
            lines.push(format!("note: {note}"));
        }
        lines
    }

    /// `| name | reference | side | why | packet | team | weapon | armour | carried |`
    pub fn people_table(&self) -> String {
        let mut out = String::from(
            "| person | reference | side | why | packet | team | right hand | worn | carried |\n\
             |---|---|---|---|---:|---:|---|---|---:|\n",
        );
        for p in &self.people {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {}{} |\n",
                p.name,
                p.reference,
                if p.side.hostile {
                    "hostile"
                } else {
                    "friendly"
                },
                p.side.reason,
                p.ai_packet,
                p.team,
                p.weapon.as_deref().unwrap_or("-"),
                p.armor.as_deref().unwrap_or("-"),
                p.carried,
                if p.dropped > 0 {
                    format!(" ({} dropped)", p.dropped)
                } else {
                    String::new()
                }
            ));
        }
        out
    }
}

/// The catalogue and its report.
pub struct Built {
    pub catalogue: Catalogue,
    pub report: CatalogueReport,
}

/// The AI packets of each side, from the base `data/ai.txt` by name.
fn packets(
    input: &CatalogueInput<'_>,
    notes: &mut Vec<String>,
) -> Result<(Packet, Packet, Vec<Packet>), ConvertError> {
    let rules = &input.rebalance.convert.hostility;
    let table = input
        .base
        .get(map_builder::critters::AI_TXT)
        .and_then(|bytes| {
            vault_formats::ai::Packets::parse_for(bytes, vault_formats::GameProfile::Fallout2).ok()
        });
    let by_name = |name: &str| -> Option<(i32, String)> {
        let table = table.as_ref()?;
        table
            .packets
            .iter()
            .find(|p| {
                String::from_utf8_lossy(&p.name)
                    .trim()
                    .eq_ignore_ascii_case(name.trim())
            })
            .map(|p| (p.packet_num, String::from_utf8_lossy(&p.name).into_owned()))
    };
    let default_packet = match input.base.get(map_builder::critters::AI_TXT) {
        Some(bytes) => map_builder::critters::choose_ai_packet(bytes).map_err(stage)?,
        None => map_builder::critters::FALLBACK_AI_PACKET,
    };
    let hostile = match (
        input.inputs.slice.hostile_packet,
        by_name(&rules.hostile_packet),
    ) {
        (Some(number), _) => {
            let known = table
                .as_ref()
                .is_none_or(|t| t.packets.iter().any(|p| p.packet_num == number));
            if !known {
                return Err(ConvertError::Slice {
                    name: input.inputs.slice.name.clone(),
                    reason: format!("hostile_packet = {number} is not a packet of the base ai.txt"),
                });
            }
            let named = table.as_ref().and_then(|t| {
                t.packets
                    .iter()
                    .find(|p| p.packet_num == number)
                    .map(|p| String::from_utf8_lossy(&p.name).into_owned())
            });
            (number, named.unwrap_or_else(|| format!("packet {number}")))
        }
        (None, Some(found)) => found,
        (None, None) => {
            let number = rules.hostile_packet_number;
            let known = table
                .as_ref()
                .is_none_or(|t| t.packets.iter().any(|p| p.packet_num == number));
            if known {
                if table.is_some() {
                    notes.push(format!(
                        "the base ai.txt has no packet named {:?}; hostile people take packet {number}",
                        rules.hostile_packet
                    ));
                }
                (number, format!("packet {number}"))
            } else {
                notes.push(format!(
                    "the base ai.txt has neither a packet named {:?} nor packet {number}; hostile \
                     people take the friendly default",
                    rules.hostile_packet
                ));
                (default_packet, "the builder's default".to_owned())
            }
        }
    };
    let friendly = if rules.friendly_packet.trim().is_empty() {
        (default_packet, "the builder's default".to_owned())
    } else {
        by_name(&rules.friendly_packet)
            .unwrap_or((default_packet, "the builder's default".to_owned()))
    };
    let by_confidence = if input.by_confidence {
        rules
            .confidence_packets
            .iter()
            .map(|name| by_name(name).unwrap_or_else(|| friendly.clone()))
            .collect()
    } else {
        Vec::new()
    };
    Ok((hostile, friendly, by_confidence))
}

/// The Fallout 2 weapon code and attack modes of every weapon an actor
/// document names, by the weapon's form key, as the run's rebalance
/// classifies it: what the critter stage draws in hand
/// (`crate::critters::CritterOptions::weapon_codes`).
pub fn weapon_codes(
    mir: &Mir,
    rebalance: &LoadedRebalance,
) -> Result<BTreeMap<String, (WeaponCode, [AttackMode; 2])>, ConvertError> {
    let records = mir.records().map_err(stage)?;
    let plugins: Vec<String> = mir
        .manifest()
        .plugins
        .iter()
        .map(|p| p.name.clone())
        .collect();
    let source = Source::new(&records, &plugins);
    let mut out = BTreeMap::new();
    for entry in mir.actors() {
        let Some(doc) = mir.actor(&entry.form).map_err(stage)? else {
            continue;
        };
        for weapon in &doc.weapons {
            let Some(form) = &weapon.form else { continue };
            if out.contains_key(&form.to_string()) {
                continue;
            }
            if let Some((weapon_source, _, _)) = source.source_weapon(form, rebalance)? {
                let spec = emit::rebalance::weapon_spec(&weapon_source, &rebalance.table);
                out.insert(form.to_string(), (spec.code, spec.modes));
            }
        }
    }
    Ok(out)
}

/// The kind the simulation build gives a placed reference, by its base's
/// signature (contracts 11.2 `kind`).
fn placed_kind(base_kind: Option<&str>) -> transpile::ir::PlacedKind {
    use transpile::ir::PlacedKind as K;
    match base_kind {
        Some("NPC_" | "CREA" | "LVLN" | "LVLC") => K::Critter,
        Some("DOOR") => K::Door,
        Some("CONT") => K::Container,
        Some("TERM") => K::Terminal,
        Some(
            "WEAP" | "ARMO" | "AMMO" | "MISC" | "ALCH" | "BOOK" | "KEYM" | "NOTE" | "CLOT" | "INGR"
            | "CHIP" | "CMNY" | "CCRD" | "CDCK" | "IMOD" | "RCPE",
        ) => K::Item,
        _ => K::Scenery,
    }
}

/// Static base signatures whose plain, unscripted, temporary references no
/// quest, dialogue, package or script can name.
const UNNAMEABLE_STATIC_KINDS: &[&str] = &[
    "STAT", "SCOL", "MSTT", "TREE", "GRAS", "PWAT", "LIGH", "SOUN", "TXST", "IDLM",
];

/// Filters `references` down to those that simulation code can name or act on:
/// leaves out only plain static references (no script on the base, no editor
/// id, not persistent, no enable parent or child, no linked reference, and not
/// referenced by any record in the MIR).
fn code_nameable_references<'a>(
    mir: &Mir,
    references: &[&'a mir::Reference],
) -> Vec<&'a mir::Reference> {
    let Ok(referenced_all) = crate::cache::records_memo(
        mir,
        "referenced_refs_all",
        mir::Records::referenced_refs_all,
    ) else {
        return references.to_vec();
    };
    let Ok(records) = mir.records() else {
        return references.to_vec();
    };
    let mut scripted_base: BTreeMap<FormKey, bool> = BTreeMap::new();
    references
        .iter()
        .copied()
        .filter(|r| {
            let is_static = r
                .base_kind
                .as_deref()
                .is_some_and(|k| UNNAMEABLE_STATIC_KINDS.contains(&k));
            if !is_static
                || r.editor_id.is_some()
                || r.flags.persistent
                || matches!(
                    r.group,
                    mir::RefGroup::Persistent | mir::RefGroup::WorldPersistent
                )
                || r.enable_parent.is_some()
                || r.linked_ref.is_some()
                || referenced_all.contains(&r.form)
            {
                return true;
            }
            *scripted_base.entry(r.base.clone()).or_insert_with(|| {
                match records.base_object(&r.base) {
                    Ok(Some(o)) => o.script.is_some(),
                    Ok(None) => false,
                    Err(_) => true,
                }
            })
        })
        .collect()
}

/// The items the slice's code names (`transpile::items::named_items`):
/// the simulation module of `references` (every code-nameable reference of the
/// window), built
/// with the default `[sim]` options so that the map stage's key does not
/// depend on them, and every base its scripts, dialogue results and
/// conditions, quest stages, package conditions and terminal items give,
/// take, count or test, and every key its locks name. A build that fails
/// adds a note and no item.
fn code_items(mir: &Mir, references: &[&mir::Reference], notes: &mut Vec<String>) -> Vec<FormKey> {
    use transpile::ir::{FormKey as IrKey, PlacedObject, Placement, SimConfig, SimSlice};
    if references.is_empty() {
        return Vec::new();
    }
    let _t = crate::timings::span("items the slice's code names");
    let kept = code_nameable_references(mir, references);
    let mut placement = Placement::new(
        kept.iter()
            .map(|r| PlacedObject {
                map: "layer".to_owned(),
                kind: placed_kind(r.base_kind.as_deref()),
                reference: Some(IrKey::from(&r.form)),
                base: Some(IrKey::from(&r.base)),
                ..PlacedObject::default()
            })
            .collect(),
    );
    placement.sort();
    let slice = SimSlice {
        name: "items".to_owned(),
        placement,
        ..SimSlice::default()
    };
    match transpile::items::named_items(mir, &slice, &SimConfig::default()) {
        Ok(items) => items
            .iter()
            .filter_map(|k| k.as_str().parse::<FormKey>().ok())
            .collect(),
        Err(e) => {
            notes.push(format!(
                "items the slice's code names: the simulation build failed ({e}); none added"
            ));
            Vec::new()
        }
    }
}

/// [`code_items`] for a logic-only build (`crate::logic_only`), kept in
/// `<out>/cache/code-items/<key>.json`: the key hashes the extract's
/// manifest, the transpiler revision (`crate::sim::TRANSPILER_REVISION`)
/// and every reference's form, base and kind, so that a forced rebuild of
/// the same layer skips the simulation module's build. A rendered build
/// never reads or writes it.
fn logic_only_code_items(
    inputs: &Inputs,
    mir: &Mir,
    references: &[&mir::Reference],
    notes: &mut Vec<String>,
) -> Vec<FormKey> {
    let mut hasher = Sha256::new();
    hasher.update(b"code-items-1\0");
    hasher.update(crate::sim::TRANSPILER_REVISION.as_bytes());
    hasher.update([0]);
    if let Ok(digest) = crate::map::manifest_digest(inputs) {
        hasher.update(digest.as_bytes());
    }
    let mut rows: Vec<String> = references
        .iter()
        .map(|r| {
            format!(
                "{} {} {}",
                r.form,
                r.base,
                r.base_kind.as_deref().unwrap_or("")
            )
        })
        .collect();
    rows.sort();
    for row in &rows {
        hasher.update(row.as_bytes());
        hasher.update([0]);
    }
    let key: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = inputs
        .out
        .join("cache")
        .join("code-items")
        .join(format!("{key}.json"));
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(list) = serde_json::from_str::<Vec<String>>(&text)
    {
        return list
            .iter()
            .filter_map(|k| k.parse::<FormKey>().ok())
            .collect();
    }
    let found = code_items(mir, references, notes);
    let list: Vec<String> = found.iter().map(ToString::to_string).collect();
    if let Some(dir) = path.parent()
        && std::fs::create_dir_all(dir).is_ok()
        && let Ok(text) = serde_json::to_string(&list)
    {
        let _ = std::fs::write(&path, text);
    }
    found
}

/// Builds the catalogue (module notes).
pub fn build(input: &CatalogueInput<'_>) -> Result<Built, ConvertError> {
    let records = input.mir.records().map_err(stage)?;
    let plugins: Vec<String> = input.inputs.slice.plugins.clone();
    let source = Source::new(&records, &plugins);
    let rebalance = input.rebalance;
    let loot = &rebalance.convert.loot;
    let mut report = CatalogueReport {
        rebalance: format!(
            "{} (digest {})",
            rebalance.source,
            &rebalance.digest()[..12]
        ),
        ..CatalogueReport::default()
    };
    let mut tally = DrawTally::default();
    let mut art = ItemArt::new(
        input.inputs,
        input.mir,
        input.palette_map,
        input.palette_bytes,
    )?;

    let by_key: BTreeMap<String, &mir::Reference> = input
        .references
        .iter()
        .map(|r| (r.form.to_string(), r))
        .collect();
    let mut roles: BTreeMap<&str, BTreeSet<map_slicer::Role>> = BTreeMap::new();
    let mut first_art: BTreeMap<&str, usize> = BTreeMap::new();
    for p in input.placements {
        roles
            .entry(p.reference.as_str())
            .or_default()
            .insert(p.role);
        first_art.entry(p.reference.as_str()).or_insert(p.art);
    }
    let only = |reference: &str, role: map_slicer::Role| {
        roles
            .get(reference)
            .is_some_and(|r| r.len() == 1 && r.contains(&role))
    };

    // Items wanted, in first-seen order, and where.
    let mut wanted: Vec<(FormKey, &'static str)> = Vec::new();
    let want = |key: &FormKey, found: &'static str, wanted: &mut Vec<(FormKey, &'static str)>| {
        if !wanted.iter().any(|(k, _)| k == key) {
            wanted.push((key.clone(), found));
        }
    };
    // Placed items.
    let mut placed_items: Vec<(&mir::Reference, FormKey)> = Vec::new();
    for (key, reference) in &by_key {
        if only(key, map_slicer::Role::Item) {
            placed_items.push((reference, reference.base.clone()));
            want(&reference.base, "placed", &mut wanted);
        }
    }
    // Containers.
    let mut containers: Vec<(&mir::Reference, Vec<(FormKey, i64)>)> = Vec::new();
    for (key, reference) in &by_key {
        if !only(key, map_slicer::Role::Container) {
            continue;
        }
        let contents =
            source.inventory(&reference.base, Draw::Seeded(key), loot.level, &mut tally)?;
        for (item, _) in &contents {
            want(item, "container", &mut wanted);
        }
        containers.push((reference, contents));
    }
    // People: the inventory of the actor that supplies it.
    let critter_refs: BTreeMap<&str, &map_builder::CritterPlacement> = input
        .critters
        .iter()
        .map(|c| (c.reference.as_str(), c))
        .collect();
    let mut people: Vec<Person<'_>> = Vec::new();
    let mut levels = LevelTally::default();
    for (reference_key, placement) in &critter_refs {
        let Some(reference) = by_key.get(*reference_key) else {
            continue;
        };
        let Some(doc) = input.mir.actor(&reference.base).map_err(stage)? else {
            report
                .notes
                .push(format!("{reference_key}: no actor document"));
            continue;
        };
        let rule = input
            .homes
            .get(*reference_key)
            .and_then(|places| rebalance.convert.level_rule(places));
        let wished = match rule {
            Some(rule) if rule.zone_up_to > 0 => {
                let at = input.stand_ins.get(*reference_key);
                rule.level_in(source.zone_level(at.unwrap_or(&reference.form))?)
            }
            Some(rule) => rule.level,
            None => 1,
        };
        let (at, level) = source.actor_at(&doc, wished)?;
        let goods = level > 1 && rule.is_some_and(|rule| rule.goods);
        if let Some(rule) = rule {
            levels.count(&rule.area, wished, level, at != doc);
        }
        let doc = at;
        let goods_level = if goods { level } else { 1 };
        let supplier = source
            .actor_supplier_at(&doc.form, USE_INVENTORY, goods_level)?
            .map(|(k, _, _)| k)
            .unwrap_or_else(|| doc.form.clone());
        let inventory = source.inventory(&supplier, Draw::Figure, goods_level, &mut tally)?;
        for (item, _) in &inventory {
            want(item, "person", &mut wanted);
        }
        if let Some(weapon) = doc
            .weapons
            .first()
            .filter(|w| w.carried)
            .and_then(|w| w.form.clone())
        {
            want(&weapon, "person", &mut wanted);
        }
        let stock = match source.merchant_chest(&reference.form)? {
            Some((chest, base)) => source.inventory(
                &base,
                Draw::Seeded(&chest.to_string()),
                loot.level,
                &mut tally,
            )?,
            None => Vec::new(),
        };
        for (item, _) in &stock {
            want(item, "merchant", &mut wanted);
        }
        report.merchants += usize::from(!stock.is_empty());
        people.push(Person {
            placement,
            reference,
            doc,
            level,
            goods,
            inventory,
            stock,
        });
    }
    // With the simulation stage on (`sim = true`), what its code needs: the
    // key every lock of the window names, wherever the key lies (often in
    // no container of the window, or nowhere in it at all), and the items
    // the slice's code gives, takes, counts or tests. A layer without the
    // stage keeps the catalogue it had.
    if input.inputs.sim_on() {
        for reference in by_key.values() {
            if let Some(key) = reference.lock.as_ref().and_then(|l| l.key.as_ref()) {
                want(key, "lock", &mut wanted);
            }
        }
        // Every reference of the window, placed or not: a superset of the
        // simulation stage's slice (its placed entries and the markers of
        // the maps' cells), so that whatever its build names is here.
        let code_refs: Vec<&mir::Reference> = by_key.values().copied().collect();
        let items = if input.inputs.logic_only {
            logic_only_code_items(input.inputs, input.mir, &code_refs, &mut report.notes)
        } else {
            code_items(input.mir, &code_refs, &mut report.notes)
        };
        for item in items {
            want(&item, "code", &mut wanted);
        }
    }
    report.leveled_lists = tally.lists;
    report.empty_draws = tally.empty;
    if tally.nested_too_deep > 0 {
        report.notes.push(format!(
            "{} leveled lists nested too deep were left out",
            tally.nested_too_deep
        ));
    }

    // Item definitions; ammunition a weapon names joins the list.
    let mut made: BTreeMap<String, Made> = BTreeMap::new();
    let mut found: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut not_items: BTreeSet<String> = BTreeSet::new();
    let mut queue = wanted.clone();
    let mut i = 0;
    while i < queue.len() {
        let (key, how) = queue[i].clone();
        i += 1;
        let text = key.to_string();
        if made.contains_key(&text) || not_items.contains(&text) {
            continue;
        }
        match source.make_item(&key, rebalance)? {
            Some(item) => {
                if let Some(ammo) = &item.ammo
                    && !queue.iter().any(|(k, _)| k == ammo)
                {
                    queue.push((ammo.clone(), "ammunition"));
                }
                if matches!(item.def.kind, ItemKind::Weapon(_))
                    && source
                        .script_text(&key)?
                        .is_some_and(|text| transpile::item_events::text_has_fire_block(&text))
                {
                    report.notes.push(format!(
                        "{key} ({}): the OnFire block of its script is not run: the weapon does \
                         damage, so it stays a weapon, and the engine runs no script at a shot",
                        String::from_utf8_lossy(&item.def.text.name)
                    ));
                }
                found.insert(text.clone(), how);
                made.insert(text, item);
            }
            None => {
                not_items.insert(text);
            }
        }
    }
    if !not_items.is_empty() {
        report.notes.push(format!(
            "{} forms named as items are not items the converter knows (or not in the plugin list)",
            not_items.len()
        ));
    }

    for (function, items) in source.unjudged.borrow().iter() {
        let items: Vec<&str> = items.iter().map(String::as_str).collect();
        report.notes.push(format!(
            "effects that depend on condition function {function}, which cannot be judged \
             beforehand, count always: {}",
            items.join(", ")
        ));
    }

    // Placed loot.
    let mut placed: BTreeMap<String, PlacedLoot> = BTreeMap::new();
    for (reference, base) in &placed_items {
        let key = base.to_string();
        let Some(item) = made.get(&key) else { continue };
        let units = reference.count.unwrap_or(1).max(1) as u32;
        let (count, state) = if matches!(item.def.kind, ItemKind::Ammo(_)) {
            let pack = item.info.pack.max(1);
            let rounds = if reference.count.is_some() {
                units
            } else {
                pack
            };
            let packs = rounds.div_ceil(pack).clamp(1, 100);
            let front = rounds - (packs - 1) * pack;
            (
                packs,
                ItemState {
                    rounds: (front < pack).then_some(front as i32),
                    ..ItemState::default()
                },
            )
        } else {
            (units.min(100), ItemState::default())
        };
        placed.insert(
            reference.form.to_string(),
            PlacedLoot::Item {
                item: key,
                count,
                state,
            },
        );
        report.placed_items += 1;
    }
    let lock_of = |reference: &mir::Reference| LockState {
        locked: reference.lock.is_some(),
        jammed: false,
    };
    let base_name = |key: &FormKey| -> Result<Option<String>, ConvertError> {
        Ok(source.raw(key)?.and_then(|r| r.name.clone()))
    };
    for (reference, contents) in &containers {
        let mut held: Vec<Held> = Vec::new();
        let mut size: i64 = 0;
        let mut kinds_cut = false;
        for (item, n) in contents {
            let Some(made) = made.get(&item.to_string()) else {
                continue;
            };
            if held.len() >= loot.max_contents {
                kinds_cut = true;
                break;
            }
            held.push(stack(&item.to_string(), *n, made));
            size +=
                i64::from(made.info.size.max(0)) * i64::from(held.last().map_or(0, |h| h.quantity));
        }
        report.truncated_containers += usize::from(kinds_cut);
        report.containers += 1;
        report.filled_containers += usize::from(!held.is_empty());
        report.container_stacks += held.len();
        let lock = lock_of(reference);
        report.locked += usize::from(lock.locked);
        let name = base_name(&reference.base)?.unwrap_or_else(|| "Container".to_owned());
        let capacity = i32::try_from(size + 1).unwrap_or(i32::MAX).max(100);
        let description = if lock.locked {
            format!("{name}. It is locked.")
        } else {
            format!("{name}.")
        };
        placed.insert(
            reference.form.to_string(),
            PlacedLoot::Container {
                text: Some(ProtoText::new(&name, &description)),
                capacity: Some(capacity),
                lock,
                contents: held,
            },
        );
    }
    for (key, reference) in &by_key {
        if placed.contains_key(key.as_str()) || !roles.contains_key(key.as_str()) {
            continue;
        }
        let name = base_name(&reference.base)?;
        if only(key, map_slicer::Role::Door) {
            let lock = lock_of(reference);
            let key_item = reference
                .lock
                .as_ref()
                .and_then(|l| l.key.as_ref())
                .map(ToString::to_string)
                .filter(|k| {
                    made.get(k)
                        .is_some_and(|m| matches!(m.def.kind, ItemKind::Key(_)))
                });
            if name.is_none() && !lock.locked {
                continue;
            }
            let name = name.unwrap_or_else(|| "Door".to_owned());
            report.doors += 1;
            report.locked += usize::from(lock.locked);
            report.keyed_doors += usize::from(key_item.is_some());
            placed.insert(
                (*key).clone(),
                PlacedLoot::Door {
                    text: Some(ProtoText::new(
                        &name,
                        &if lock.locked {
                            format!("{name}. It is locked.")
                        } else {
                            format!("{name}.")
                        },
                    )),
                    lock,
                    key: key_item,
                },
            );
        } else if let Some(name) = name
            && roles[key.as_str()]
                .iter()
                .all(|r| *r != map_slicer::Role::Item)
            && matches!(
                reference.base_kind.as_deref(),
                Some("ACTI" | "TACT" | "TERM" | "FURN" | "MSTT" | "CONT" | "DOOR")
            )
        {
            report.named += 1;
            placed.insert(
                (*key).clone(),
                PlacedLoot::Named(ProtoText::new(&name, &format!("{name}."))),
            );
        }
    }

    // What doors and containers sound like (contracts 14.218).
    let mut openings: BTreeMap<String, u8> = BTreeMap::new();
    for (key, reference) in &by_key {
        let Some(roles) = roles.get(key.as_str()) else {
            continue;
        };
        let door = roles.contains(&map_slicer::Role::Door);
        if !door && !roles.contains(&map_slicer::Role::Container) {
            continue;
        }
        let Some(base) = source.raw(&reference.base)? else {
            continue;
        };
        let file = match base.first("SNAM") {
            Some(id) => source.sound_file(&base.plugin, id)?,
            None => None,
        };
        let mesh = base.first("MODL").map(|m| {
            let mesh = String::from_utf8_lossy(m);
            mesh.trim_end_matches('\0').to_owned()
        });
        let rules = &rebalance.table.openings;
        let sound = rules.sound(door, file.as_deref(), mesh.as_deref());
        report.openings += 1;
        report.plain_openings += usize::from(!sound.known);
        openings.insert(key.clone(), sound.letter as u8);
    }

    // People. How a friendly person fights, once a script or the player
    // makes them an enemy, follows their confidence.
    let (hostile_packet, friendly_packet, by_confidence) = packets(input, &mut report.notes)?;
    report.hostile_packet = hostile_packet.clone();
    report.friendly_packet = friendly_packet.clone();
    let rules = &rebalance.convert.hostility;
    let friendly_team = if rules.friendly_team > 0 {
        rules.friendly_team
    } else {
        map_builder::critters::DEFAULT_CRITTER_TEAM
    };
    let player = source.player_faction(&rules.player_faction)?;
    if player.key.is_none() {
        report.notes.push(format!(
            "no faction {} in the records: sides rest on aggression alone",
            rules.player_faction
        ));
    }
    let mut critters: BTreeMap<String, CritterLoot> = BTreeMap::new();
    for person in &people {
        let Person {
            placement,
            reference,
            doc,
            inventory,
            stock,
            ..
        } = person;
        let side = source.side(&doc.form, doc.editor_id.as_deref(), &player, rules)?;
        let (ai_packet, team) = if side.hostile {
            (hostile_packet.0, rules.hostile_team)
        } else {
            let packet = side
                .confidence
                .and_then(|c| by_confidence.get(usize::from(c)))
                .unwrap_or(&friendly_packet);
            (packet.0, friendly_team)
        };
        let mut right = doc
            .weapons
            .first()
            .filter(|w| w.carried)
            .and_then(|w| w.form.as_ref())
            .map(ToString::to_string)
            .filter(|k| {
                made.get(k)
                    .is_some_and(|m| matches!(m.def.kind, ItemKind::Weapon(_)))
            });
        if person.goods && doc.kind == mir::ActorKind::Npc {
            // The best weapon of the level that the sprite, drawn with the
            // lowest entry's, can hold.
            let code = |key: &str| match &made.get(key)?.def.kind {
                ItemKind::Weapon(weapon) => Some(weapon.code),
                _ => None,
            };
            let drawn = right.as_deref().and_then(code);
            let best = source.best_weapon(inventory, |_| true)?;
            let held = source.best_weapon(inventory, |key| {
                drawn.is_some() && code(&key.to_string()) == drawn
            })?;
            levels.other_weapon += usize::from(best.is_some() && best != held);
            right = held.map(|key| key.to_string()).or(right);
        }
        let worn = inventory
            .iter()
            .map(|(k, _)| k.to_string())
            .find(|k| made.get(k).is_some_and(|m| m.info.body));
        let mut units: Vec<(String, i64)> = Vec::new();
        let mut dropped = 0;
        let mut skipped_right = false;
        let mut skipped_worn = false;
        for (item, n) in inventory {
            let text = item.to_string();
            if !made.contains_key(&text) {
                continue;
            }
            let mut n = *n;
            if Some(&text) == right.as_ref() && !skipped_right {
                skipped_right = true;
                n -= 1;
            }
            if Some(&text) == worn.as_ref() && !skipped_worn {
                skipped_worn = true;
                n -= 1;
            }
            if n <= 0 {
                continue;
            }
            if units.len() >= loot.max_carried {
                dropped += 1;
                continue;
            }
            units.push((text, n));
        }
        // The stock of the merchant container, beside what is its own.
        let own = units.len();
        for (item, n) in stock {
            let text = item.to_string();
            if !made.contains_key(&text) || *n <= 0 {
                continue;
            }
            if let Some(held) = units.iter_mut().find(|(k, _)| *k == text) {
                held.1 = held.1.saturating_add(*n);
            } else if units.len() - own >= loot.max_contents {
                dropped += 1;
            } else {
                units.push((text, *n));
            }
        }
        let carried: Vec<Held> = units
            .iter()
            .filter_map(|(key, n)| Some(stack(key, *n, made.get(key)?)))
            .collect();
        let worn_spec = worn
            .as_ref()
            .and_then(|k| made.get(k))
            .and_then(|m| m.info.armor.as_ref());
        let fighter = if let Some(stats) = crate::map::creature_stats(doc, doc.health) {
            let table = &rebalance.table;
            emit::rebalance::creature_spec(&stats, doc.female, worn_spec, table, ai_packet, team)
        } else {
            let (special, skills) = source.actor_figures(&doc.form, person.level)?;
            let actor = SourceActor {
                name: placement.name.clone(),
                level: doc.level,
                health: source
                    .worked_health(&doc.form, person.level)?
                    .unwrap_or(doc.health)
                    .max(1),
                special,
                skills,
                action_points: 0,
                female: doc.female,
            };
            emit::rebalance::fighter_spec(&actor, worn_spec, &rebalance.table, ai_packet, team)
        };
        let name_of = |k: &Option<String>| {
            k.as_ref()
                .and_then(|k| made.get(k))
                .map(|m| String::from_utf8_lossy(&m.def.text.name).into_owned())
        };
        report.people.push(PersonLoot {
            name: placement.name.clone(),
            reference: reference.form.to_string(),
            side,
            ai_packet,
            team,
            weapon: name_of(&right),
            armor: name_of(&worn),
            carried: carried.len(),
            dropped,
        });
        critters.insert(
            placement.reference.clone(),
            CritterLoot {
                fighter: Some(fighter),
                ai_packet: Some(ai_packet),
                team: Some(team),
                right_hand: right.map(|k| Held::new(&k, 1)),
                left_hand: None,
                worn: worn.map(|k| Held::new(&k, 1)),
                carried,
            },
        );
    }
    levels.report(&rebalance.convert.levels, &mut report.notes);
    report.people.sort_by(|a, b| {
        (a.name.as_str(), a.reference.as_str()).cmp(&(b.name.as_str(), b.reference.as_str()))
    });

    // Art, and the definitions.
    let placed_bases: BTreeSet<String> = placed_items.iter().map(|(_, b)| b.to_string()).collect();
    let mut items: BTreeMap<String, ItemDef> = BTreeMap::new();
    for (key, m) in made {
        let mut def = m.def;
        def.ammo = m
            .ammo
            .as_ref()
            .map(ToString::to_string)
            .filter(|_| matches!(def.kind, ItemKind::Weapon(_)));
        let label = String::from_utf8_lossy(&def.text.name).into_owned();
        let kind = def.kind.label();
        let (ground, icon) = if placed_bases.contains(&key) {
            def.ground = GroundArt::FirstPlacement;
            // The ground art is the slicer's sprite of its first placed
            // reference; the icon is rendered larger when the model allows.
            let first = placed_items
                .iter()
                .find(|(_, b)| b.to_string() == key)
                .and_then(|(r, _)| first_art.get(r.form.to_string().as_str()).copied())
                .and_then(|a| input.art.get(a));
            let (_, icon) = art.art(m.info.model.as_deref(), kind, &label);
            def.icon = icon.clone();
            (first.map(|a| (a.pixels.clone(), a.width, a.height)), icon)
        } else {
            let (sprite, icon) = art.art(m.info.model.as_deref(), kind, &label);
            let ground = (sprite.pixels.clone(), sprite.width, sprite.height);
            def.ground = GroundArt::Sprite(sprite);
            def.icon = icon.clone();
            (Some(ground), icon)
        };
        report.items.push(ItemEntry {
            key: key.clone(),
            name: label,
            kind,
            summary: m.info.summary.clone(),
            found: found.get(&key).copied().unwrap_or("?").to_owned(),
            ground,
            icon: icon.map(|i| match i {
                ItemIcon::Indexed {
                    width,
                    height,
                    pixels,
                } => (pixels, width, height),
                ItemIcon::Rgba {
                    width,
                    height,
                    rgba,
                } => (rgba, width, height),
            }),
        });
        items.insert(key, def);
    }
    let t = &art.tally;
    report.art = format!(
        "{} meshes from the extract, {} read from the install; {} renders, {} from the sprite \
         cache, {} placeholders",
        t.from_extract, t.from_install, t.rendered, t.cached, t.placeholders
    );
    for failure in t.failures.iter().take(8) {
        report.notes.push(format!("item art: {failure}"));
    }

    // Placed entries naming an item the catalogue lost are dropped.
    placed.retain(|_, loot| match loot {
        PlacedLoot::Item { item, .. } => items.contains_key(item),
        _ => true,
    });
    Ok(Built {
        catalogue: Catalogue {
            items,
            placed,
            critters,
            openings,
            icon_palette: Vec::new(),
        },
        report,
    })
}

/// `n` units of an item as held: ammunition in packs (the front pack
/// partly full), anything else as it is, at most [`MAX_STACK`].
fn stack(key: &str, n: i64, made: &Made) -> Held {
    let n = n.clamp(1, i64::from(MAX_STACK)) as u32;
    if matches!(made.def.kind, ItemKind::Ammo(_)) {
        let pack = made.info.pack.max(1);
        let packs = n.div_ceil(pack).max(1);
        let front = n - (packs - 1) * pack;
        Held {
            item: key.to_owned(),
            quantity: packs,
            state: ItemState {
                rounds: (front < pack).then_some(front as i32),
                ..ItemState::default()
            },
        }
    } else {
        Held::new(key, n)
    }
}

/// The extended flags of a miscellaneous item by its record signature: a
/// note (a holotape, a paper note) carries the use flag, as the engine
/// offers Use (in the world and from the inventory) only with it; its
/// program's `use_p_proc` opens it as a reader. Any other item none.
fn misc_extended(sig: &str, data: Option<&[u8]>) -> vault_formats::pro::ExtendedFlags {
    // A skill book (`DATA`'s second byte names one of the fourteen skills)
    // is used to read it (contracts 14.102).
    let skill_book = sig == "BOOK" && data.and_then(|d| d.get(1)).is_some_and(|&n| n < 14);
    if sig == "NOTE" || skill_book {
        vault_formats::pro::ExtendedFlags::USE
    } else {
        vault_formats::pro::ExtendedFlags(0)
    }
}

/// Fills [`CritterEntry::worked_health`] of the critter index: the people
/// whose hit points the source works out ([`Source::worked_health`], at the
/// lowest entry of their lists, as the index's `health` is).
pub(crate) fn work_out_health(
    records: &Records,
    plugins: &[String],
    docs: &[mir::ActorDoc],
    index: &mut [crate::critters::CritterEntry],
) -> Result<(), ConvertError> {
    let source = Source::new(records, plugins);
    // The index has one row for each document, in their order.
    for (doc, entry) in docs.iter().zip(index) {
        entry.worked_health = source.worked_health(&doc.form, 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `CTDA` of `function`: its first byte and the value compared with.
    fn ask(kind: u8, function: u16, value: f32) -> Ask {
        let mut data = vec![0u8; 28];
        data[0] = kind;
        data[4..8].copy_from_slice(&value.to_le_bytes());
        data[8..10].copy_from_slice(&function.to_le_bytes());
        Ask::read(&data, function == 72).unwrap()
    }

    fn aid(effects: &[(&str, bool, i32, u32, i32)]) -> SourceAid {
        let mut aid = SourceAid::default();
        for &(id, harmful, magnitude, duration, actor_value) in effects {
            let effect = AidEffect {
                id: Some(id.to_owned()),
                harmful,
                magnitude,
                duration,
                actor_value,
                asks: Vec::new(),
            };
            add_aid_effect(&effect, &mut aid);
        }
        aid
    }

    #[test]
    fn an_effect_counts_for_a_player_without_perks_outside_hardcore() {
        const EQUAL: u8 = 0;
        const OTHER: u8 = 0x20;
        const LEAST: u8 = 0x60;
        // The stimpak's four: with or without the perk, Hardcore or not.
        let four =
            |perk: f32, hardcore: f32| applies(&[ask(EQUAL, 449, perk), ask(EQUAL, 586, hardcore)]);
        assert_eq!(four(0.0, 0.0), Some(true));
        for (perk, hardcore) in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            assert_eq!(four(perk, hardcore), Some(false));
        }
        assert_eq!(applies(&[]), Some(true));
        assert_eq!(applies(&[ask(OTHER, 449, 1.0)]), Some(true));
        assert_eq!(applies(&[ask(LEAST, 47, 1.0)]), Some(false));
        assert_eq!(applies(&[ask(EQUAL, 72, 1.0)]), Some(true), "the player");
        // Not known: alone it stays open, beside a "no" it does not matter.
        assert_eq!(applies(&[ask(EQUAL, 136, 1.0)]), None);
        assert_eq!(
            applies(&[ask(EQUAL, 449, 1.0), ask(EQUAL, 136, 1.0)]),
            Some(false)
        );
        // Joined by "or" (1): one is enough, but a "no" after them decides.
        let either = [ask(EQUAL | 1, 449, 1.0), ask(EQUAL, 586, 0.0)];
        assert_eq!(applies(&either), Some(true));
        assert_eq!(
            applies(&[either[0], either[1], ask(EQUAL, 586, 1.0)]),
            Some(false)
        );
        // Compared with a global, or asked of another: not known.
        assert_eq!(ask(4, 449, 0.0).answer, None);
        assert_eq!(ask(2, 449, 0.0).answer, None);
    }

    #[test]
    fn harm_is_what_the_records_mark_not_what_the_name_says() {
        let stats = aid(&[
            ("chemredinalcohol", true, 1, 240, 9),
            ("chemincstalcohol", false, 1, 240, 5),
            ("increasedamageresistance", false, 25, 240, 18),
        ]);
        let amounts: Vec<i32> = stats.effects.iter().map(|e| e.amount).collect();
        assert_eq!(amounts, [-1, 1, 25]);
        // Radiation counts upward: harm gives it (negative: given).
        assert_eq!(
            aid(&[("damageradiationlevel", true, 3, 0, 54)]).radiation,
            -3
        );
        assert_eq!(
            aid(&[("restoreradiationlevel", false, 50, 0, 54)]).radiation,
            50
        );
        // Hit points: harm and a higher maximum have no slot.
        let health = aid(&[
            ("restorehealth", false, 5, 6, 16),
            ("damagehealth", true, 10, 5, 16),
            ("cheminchealthbuffout", false, 60, 240, 16),
        ]);
        assert_eq!((health.health, health.effects.len()), (30, 0));
    }

    /// A weapon whose script has `OnFire` and that does no damage becomes a
    /// miscellaneous item with the use flag, its name, worth and weight as
    /// the weapon's; one that does damage, or without the block, stays a
    /// weapon.
    #[test]
    fn a_harmless_weapon_with_an_on_fire_block_is_a_usable_item() {
        use fnv_esm::fixture::{PluginBuilder, WorldSpec};
        use fnv_esm::records::Common;
        use fnv_esm::{FormId, Script, Weapon, WeaponData, World};

        assert!(is_gadget(0.0, Some("scn A\nBEGIN onfire\nend\n")));
        assert!(!is_gadget(1.0, Some("begin OnFire\nend\n")));
        assert!(!is_gadget(0.0, Some("begin OnEquip\nend\n")));
        assert!(!is_gadget(0.0, None));

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Data");
        let mir_dir = tmp.path().join("mir");
        std::fs::create_dir_all(&data).unwrap();
        let mut plugin = PluginBuilder::new();
        plugin.master_file(true).version(1.34);
        plugin.add(Script::new(
            0x900,
            "TestFireScript",
            "scn TestFireScript\nbegin OnFire\nend\n",
        ));
        plugin.add(Script::new(
            0x901,
            "TestEquipScript",
            "scn TestEquipScript\nbegin OnEquip\nend\n",
        ));
        let weapon = |id: u32, name: &str, script: Option<u32>, damage: i16| Weapon {
            common: Common {
                editor_id: Some(format!("Test{id:x}")),
                full_name: Some(name.to_owned()),
                model: Some("test\\gadget.nif".to_owned()),
                script: script.map(FormId),
                ..Common::new(id)
            },
            data: Some(WeaponData {
                value: 40,
                health: 100,
                weight: 2.0,
                damage,
                clip_size: 0,
            }),
            ..Weapon::default()
        };
        plugin.add(weapon(0x800, "Remote Trigger", Some(0x900), 0));
        plugin.add(weapon(0x801, "Loud Pistol", Some(0x900), 12));
        plugin.add(weapon(0x802, "Prop Pistol", Some(0x901), 0));
        plugin.add(weapon(0x803, "Toy Pistol", None, 0));
        plugin.world(WorldSpec::new(World::new(0x810, "TestWorld")));
        std::fs::write(data.join("Test.esm"), plugin.build()).unwrap();
        let plugins = vec!["Test.esm".to_owned()];
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: plugins.clone(),
            out: mir_dir.clone(),
            slice: mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();
        let mir = Mir::open(&mir_dir).unwrap();
        let records = mir.records().unwrap();
        let source = Source::new(&records, &plugins);
        let rebalance = LoadedRebalance::built_in(mir::GameVariant::FalloutNewVegas);
        let made = |id: u32| {
            source
                .make_item(&FormKey::new("test.esm", id), &rebalance)
                .unwrap()
                .unwrap()
        };
        let gadget = made(0x800);
        let pistol = made(0x801);
        let (ItemKind::Misc(used), ItemKind::Weapon(shot)) = (&gadget.def.kind, &pistol.def.kind)
        else {
            panic!("{:?} / {:?}", gadget.def.kind, pistol.def.kind);
        };
        assert_eq!(used.extended, vault_formats::pro::ExtendedFlags::USE);
        assert_eq!(used.stats.weight, shot.stats.weight);
        assert!(used.stats.cost > 0);
        assert_eq!(
            String::from_utf8_lossy(&gadget.def.text.name),
            "Remote Trigger"
        );
        assert_eq!(gadget.info.model, pistol.info.model);
        assert!(gadget.ammo.is_none());
        for other in [0x802, 0x803] {
            assert!(matches!(made(other).def.kind, ItemKind::Weapon(_)));
        }
    }

    /// A weapon's damage is its own and that of the explosion its
    /// projectile ends in (contracts 14.90).
    #[test]
    fn a_weapon_carries_the_damage_of_its_explosion() {
        use fnv_esm::fixture::{PluginBuilder, WorldSpec};
        use fnv_esm::records::Common;
        use fnv_esm::{Ammo, AmmoData2, FormId, RawRecord, RawSubrecord, RecordMeta, sigs};
        use fnv_esm::{Weapon, WeaponData, World};
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Data");
        let mir_dir = tmp.path().join("mir");
        std::fs::create_dir_all(&data).unwrap();
        let mut plugin = PluginBuilder::new();
        plugin.master_file(true).version(1.34);
        let raw = |sig, id: u32, data: Vec<u8>| RawRecord {
            sig,
            meta: RecordMeta::new(id),
            subrecords: vec![RawSubrecord::new(b"DATA", data)],
        };
        for (id, damage) in [(0x900u32, 100.0f32), (0x901, 8.0), (0x902, 300.0)] {
            let mut d = vec![0u8; 52];
            d[4..8].copy_from_slice(&damage.to_le_bytes());
            plugin.add_raw(raw(sigs::EXPL, id, d));
        }
        // Projectile, its flags, the explosion it names.
        for (id, flags, explosion) in [
            (0x910u32, 0x0006u16, 0x900u32),
            (0x911, 0x0144, 0x900),
            (0x912, 0x0002, 0x901),
            (0x913, 0x000A, 0x902),
        ] {
            let mut d = vec![0u8; 68];
            d[0..2].copy_from_slice(&flags.to_le_bytes());
            d[36..40].copy_from_slice(&explosion.to_le_bytes());
            plugin.add_raw(raw(sigs::PROJ, id, d));
        }
        plugin.add(Ammo {
            common: Common {
                editor_id: Some("TestShell".to_owned()),
                ..Common::new(0x920u32)
            },
            data2: Some(AmmoData2 {
                projectiles_per_shot: 1,
                projectile: FormId(0x913),
                ..AmmoData2::default()
            }),
            ..Ammo::default()
        });
        let weapon = |id: u32, name: &str, projectile: u32, damage: i16, health: i32| {
            let mut dnam = vec![0u8; 204];
            dnam[0..4].copy_from_slice(&3u32.to_le_bytes());
            dnam[36..40].copy_from_slice(&projectile.to_le_bytes());
            dnam[104..108].copy_from_slice(&41u32.to_le_bytes());
            Weapon {
                common: Common {
                    editor_id: Some(format!("Test{id:x}")),
                    full_name: Some(name.to_owned()),
                    ..Common::new(id)
                },
                data: Some(WeaponData {
                    value: 40,
                    health,
                    weight: 2.0,
                    damage,
                    clip_size: 1,
                }),
                unknown: vec![RawSubrecord::new(b"DNAM", dnam)],
                ..Weapon::default()
            }
        };
        plugin.add(weapon(0x800, "Bomb", 0x910, 1, 100));
        plugin.add(weapon(0x801, "Spear", 0x911, 50, 100));
        plugin.add(weapon(0x802, "Hot Pistol", 0x912, 20, 100));
        let mut loaded = weapon(0x803, "Shell Gun", 0x910, 2, 100);
        loaded.ammo = Some(FormId(0x920));
        plugin.add(loaded);
        plugin.add(weapon(0x804, "Broken Bomb", 0x910, 1, 0));
        plugin.add(weapon(0x805, "Plasma Bomb", 0x910, 1, 100));
        for (id, name, projectile, animation) in [
            (0x806, "Test Grenade", 0x910, 10u32),
            (0x807, "Test Ball", 0x911, 10),
            (0x808, "Test Tube", 0x910, 9),
            (0x809, "Test Shriek", 0x911, 9),
        ] {
            let mut made = weapon(id, name, projectile, 1, 100);
            made.unknown[0].data[0..4].copy_from_slice(&animation.to_le_bytes());
            plugin.add(made);
        }
        plugin.world(WorldSpec::new(World::new(0x810, "TestWorld")));
        std::fs::write(data.join("Test.esm"), plugin.build()).unwrap();
        let plugins = vec!["Test.esm".to_owned()];
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: plugins.clone(),
            out: mir_dir.clone(),
            slice: mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();
        let mir = Mir::open(&mir_dir).unwrap();
        let records = mir.records().unwrap();
        let source = Source::new(&records, &plugins);
        let rebalance = LoadedRebalance::built_in(mir::GameVariant::Fallout3);
        let made = |id: u32| {
            let (source, ..) = source
                .source_weapon(&FormKey::new("test.esm", id), &rebalance)
                .unwrap()
                .unwrap();
            (source.damage + source.blast, source.damage_kind)
        };
        // What the built weapon throws or shoots, and its sound letter.
        let flies = |id: u32| {
            let (source, ..) = source
                .source_weapon(&FormKey::new("test.esm", id), &rebalance)
                .unwrap()
                .unwrap();
            let spec = emit::rebalance::weapon_spec(&source, &rebalance.table);
            (spec.damage_type, spec.projectile, spec.sound)
        };
        // Its own 1 and the explosion's 100.
        assert_eq!(made(0x800), (101.0, SourceDamage::Explosive));
        // A projectile that names an explosion without the flag.
        assert_eq!(made(0x801), (50.0, SourceDamage::Ballistic));
        // A small explosion beside a larger own damage keeps the type.
        assert_eq!(made(0x802), (28.0, SourceDamage::Ballistic));
        // The ammunition's projectile replaces the weapon's.
        assert_eq!(made(0x803), (302.0, SourceDamage::Explosive));
        // No condition at all: never fired.
        assert_eq!(made(0x804), (1.0, SourceDamage::Ballistic));
        // A weapon of its own kind of damage keeps it.
        assert_eq!(made(0x805), (101.0, SourceDamage::Plasma));
        // A grenade flies and explodes; a ball of the same class lands, as
        // normal damage, and can be picked up (contracts 14.99).
        use emit::DamageType as D;
        assert_eq!(flies(0x806), (D::Explosion, Some(0x0500_0019), b'O'));
        assert_eq!(flies(0x807), (D::Normal, Some(0x0500_001a), b'2'));
        // A launcher sends a rocket only when the source shot explodes.
        assert_eq!(flies(0x808), (D::Explosion, Some(0x0500_0001), b'N'));
        assert_eq!(flies(0x809), (D::Explosion, None, b'N'));
        // A pistol shows nothing, and sounds like one (contracts 14.189).
        assert_eq!(flies(0x802), (D::Normal, None, b'A'));
    }

    #[test]
    fn a_note_item_permits_use() {
        assert_eq!(
            misc_extended("NOTE", None).0,
            vault_formats::pro::ExtendedFlags::USE.0
        );
        assert_eq!(misc_extended("MISC", None).0, 0);
        assert_eq!(misc_extended("BOOK", None).0, 0);
        // A book that teaches Medicine is used; one that teaches none is not.
        assert_ne!(misc_extended("BOOK", Some(&[0, 5])).0, 0);
        assert_eq!(misc_extended("BOOK", Some(&[0, 0xFF])).0, 0);
    }

    #[test]
    fn calibre_keys_come_from_ammunition_names() {
        let table = emit::rebalance::Rebalance::fallout3_default();
        for (name, key) in [
            ("5.56mm Round", "556mm"),
            (".32 Caliber Round", "32caliber"),
            ("10mm Round", "10mm"),
            ("Energy Cell", "energycell"),
            ("Microfusion Cell", "microfusioncell"),
            ("Mini Nuke", "mininuke"),
            ("Shotgun Shell", "shotgunshell"),
            (".44 Round", "44"),
        ] {
            assert_eq!(caliber_key(&table, Some(name), None), key, "{name}");
            assert!(table.caliber(key).is_some(), "{key}");
        }
        assert_eq!(caliber_key(&table, Some("Odd Pellets"), None), "oddpellets");
        assert_eq!(caliber_key(&table, None, Some("Ammo10mm")), "10mm");
    }

    #[test]
    fn weapon_classes_follow_the_table() {
        for game in [
            mir::GameVariant::Fallout3,
            mir::GameVariant::FalloutNewVegas,
        ] {
            let r = LoadedRebalance::built_in(game);
            let class = |names: &[&str], anim, skill| classify_weapon(&r, names, anim, skill);
            assert_eq!(
                class(&["Weap32CaliberPistol"], 3, 41).0,
                WeaponClass::Pistol
            );
            assert_eq!(
                class(&["WeapLaserPistol"], 4, 34).0,
                WeaponClass::EnergyPistol
            );
            assert_eq!(class(&["WeapHuntingRifle"], 5, 41).0, WeaponClass::Rifle);
            assert_eq!(class(&["WeapCombatShotgun"], 5, 41).0, WeaponClass::Shotgun);
            assert_eq!(class(&["Weap10mmSMG"], 6, 41).0, WeaponClass::Smg);
            assert_eq!(
                class(&["WeapAssaultRifle"], 6, 41).0,
                WeaponClass::AssaultRifle
            );
            assert_eq!(class(&["WeapMinigun"], 8, 33).0, WeaponClass::Minigun);
            assert_eq!(
                class(&["WeapGatlingLaser"], 8, 34).0,
                WeaponClass::EnergyHeavy
            );
            assert_eq!(
                class(&["WeapFlamer"], 8, 33),
                (WeaponClass::Flamer, SourceDamage::Fire)
            );
            assert_eq!(
                class(&["WeapPlasmaRifle"], 7, 34),
                (WeaponClass::EnergyRifle, SourceDamage::Plasma)
            );
            assert_eq!(class(&["WeapCombatKnife"], 1, 38).0, WeaponClass::Blade);
            assert_eq!(class(&["WeapPoolCue"], 1, 38).0, WeaponClass::Blunt);
            assert_eq!(
                class(&["WeapBaseballBat"], 2, 38).0,
                WeaponClass::HeavyMelee
            );
            assert_eq!(class(&["WeapBrassKnuckles"], 0, 45).0, WeaponClass::Unarmed);
            assert_eq!(
                class(&["WeapMissileLauncher"], 9, 33),
                (WeaponClass::Launcher, SourceDamage::Explosive)
            );
            assert_eq!(
                class(&["WeapFragGrenade"], 10, 35),
                (WeaponClass::Grenade, SourceDamage::Explosive)
            );
            // Searchlights and arcades are not electric.
            assert_eq!(
                class(&["WeapSearchlightRifle"], 5, 41).1,
                SourceDamage::Ballistic
            );
        }
    }

    #[test]
    fn names_fall_back_to_spaced_editor_ids() {
        let key = FormKey::new("a.esm", 1);
        assert_eq!(display_name(Some(" Stimpak "), Some("x"), &key), "Stimpak");
        assert_eq!(display_name(None, Some("MTTinCan"), &key), "MTTin Can");
        assert_eq!(display_name(Some(""), None, &key), "a.esm:000001");
    }

    #[test]
    fn draws_depend_only_on_their_seed() {
        let list = FormKey::new("a.esm", 0x77);
        let a: Vec<u64> = (0..8).map(|k| roll("a.esm:000100", &list, k)).collect();
        let b: Vec<u64> = (0..8).map(|k| roll("a.esm:000100", &list, k)).collect();
        let c: Vec<u64> = (0..8).map(|k| roll("a.esm:000101", &list, k)).collect();
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn a_creatures_side_comes_from_its_records() {
        use fnv_esm::fixture::{PluginBuilder, WorldSpec};
        use fnv_esm::{
            ActorBase, AiData, ContainerItem, Creature, Faction, FactionRank, FactionRelation,
            FormId, MiscItem, World,
        };

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Data");
        let mir_dir = tmp.path().join("mir");
        std::fs::create_dir_all(&data).unwrap();
        let mut plugin = PluginBuilder::new();
        plugin.master_file(true).version(1.34);
        let mut player = Faction::new(0x700, "PlayerFaction");
        for (faction, reaction) in [(0x701, 1), (0x702, 3)] {
            player.relations.push(FactionRelation {
                faction: FormId(faction),
                modifier: 0,
                combat_reaction: Some(reaction),
            });
        }
        plugin.add(player);
        plugin.add(Faction::new(0x701, "BeastFaction"));
        plugin.add(Faction::new(0x702, "PetFaction"));
        plugin.add(MiscItem::new(0x710, "Hide", "Hide", "hide.nif", 1, 1.0));
        let beast = |id: u32, name: &str, aggression: u8, faction: u32| Creature {
            common: fnv_esm::Common::new(id).with_editor_id(name),
            base: Some(ActorBase::default()),
            ai: Some(AiData {
                aggression,
                confidence: aggression + 1,
                ..AiData::default()
            }),
            factions: vec![FactionRank {
                faction: FormId(faction),
                rank: 0,
            }],
            ..Creature::default()
        };
        let mut wild = beast(0x800, "Wild", 2, 0x701);
        wild.inventory.push(ContainerItem {
            item: FormId(0x710),
            count: 1,
        });
        plugin.add(wild);
        // Its own data say peaceful; its template supplies all three.
        let mut placed = beast(0x801, "Placed", 0, 0x702);
        placed.template = Some(FormId(0x800));
        placed.base = Some(ActorBase {
            template_flags: USE_FACTIONS | USE_AI_DATA | USE_INVENTORY,
            ..ActorBase::default()
        });
        plugin.add(placed);
        plugin.add(beast(0x802, "Wary", 1, 0x701));
        plugin.add(beast(0x803, "Grazer", 0, 0x701));
        plugin.add(beast(0x804, "Pet", 2, 0x702));
        plugin.world(WorldSpec::new(World::new(0x810, "TestWorld")));
        std::fs::write(data.join("Beasts.esm"), plugin.build()).unwrap();
        let plugins = vec!["Beasts.esm".to_owned()];
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: plugins.clone(),
            out: mir_dir.clone(),
            slice: mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();
        let mir = Mir::open(&mir_dir).unwrap();
        let records = mir.records().unwrap();
        let source = Source::new(&records, &plugins);
        let player = source.player_faction("PlayerFaction").unwrap();
        let rules = crate::rebalance::Hostility::default();
        for (id, hostile) in [
            (0x800, true),
            (0x801, true),
            (0x802, true),
            (0x803, false),
            (0x804, false),
        ] {
            let key = FormKey::new("beasts.esm", id);
            let side = source.side(&key, None, &player, &rules).unwrap();
            assert!(side.from_records, "{id:x}: {}", side.reason);
            assert_eq!(side.hostile, hostile, "{id:x}: {}", side.reason);
            // The template's aggression for 0x801, as its confidence.
            let aggression = [2, 2, 1, 0, 2][id as usize - 0x800];
            assert_eq!(side.confidence, Some(aggression + 1), "{id:x}");
        }
        let (from, ..) = source
            .actor_supplier(&FormKey::new("beasts.esm", 0x801), USE_INVENTORY)
            .unwrap()
            .unwrap();
        assert_eq!(from, FormKey::new("beasts.esm", 0x800));
    }

    /// Contracts 14.97: who has his figures worked out has the stored health
    /// plus endurance and level by the game's settings; anyone else the
    /// stored health.
    #[test]
    fn worked_out_health_adds_endurance_and_level_by_the_settings() {
        use fnv_esm::fixture::{CellSpec, PluginBuilder, WorldSpec};
        use fnv_esm::records::Common;
        use fnv_esm::{
            ActorBase, Cell, FormId, GameSetting, GameSettingValue, Npc, NpcStats, PlacedKind,
            PlacedRef, World,
        };

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Data");
        std::fs::create_dir_all(&data).unwrap();
        // flags, base health, level, template, template flags
        let npc =
            |id: u32, flags: u32, health: i32, level: i16, template: Option<(u32, u16)>| Npc {
                common: Common {
                    editor_id: Some(format!("P{id:x}")),
                    ..Common::new(id)
                },
                base: Some(ActorBase {
                    flags,
                    level,
                    template_flags: template.map_or(0, |t| t.1),
                    ..ActorBase::default()
                }),
                template: template.map(|t| FormId(t.0)),
                stats: Some(NpcStats {
                    base_health: health,
                    attributes: [6, 5, 4, 3, 3, 7, 5],
                }),
                ..Npc::default()
            };
        let plugins = vec!["P.esm".to_owned()];
        let build = |settings: bool, at: &str| {
            let mut plugin = PluginBuilder::new();
            plugin.master_file(true).version(1.34);
            if settings {
                // Figures of this test's own: nothing is taken from code.
                for (id, name, value) in [
                    (0x700u32, "fAVDNPCHealthEnduranceMult", 3.0),
                    (0x701, "fAVDNPCHealthLevelMult", 7.0),
                ] {
                    plugin.add(GameSetting::new(id, name, GameSettingValue::Float(value)));
                }
            }
            plugin.add(npc(0x800, 0x10, 10, 1, None));
            plugin.add(npc(0x801, 0, 10, 1, None));
            plugin.add(npc(0x802, 0x10, 0, 8, None));
            // Statistics of the template 0x800, flag and level with them.
            plugin.add(npc(0x803, 0, 99, 20, Some((0x800, 0x0002))));
            // They stand on the map: only then has each a document.
            let mut cell = CellSpec::new(Cell::exterior(0x811u32, 0, 0));
            for n in 0..4u32 {
                let at = [100.0 * (n + 1) as f32, 100.0, 0.0];
                let person = PlacedRef::new(PlacedKind::Npc, 0x820 + n, 0x800 + n, at, [0.0; 3]);
                cell = cell.with_temporary(person);
            }
            plugin.world(WorldSpec::new(World::new(0x810, "TestWorld")).with_cell(cell));
            std::fs::write(data.join("P.esm"), plugin.build()).unwrap();
            let mir_dir = tmp.path().join(at);
            mir::extract(&mir::ExtractOptions {
                data_dir: data.clone(),
                plugins: plugins.clone(),
                out: mir_dir.clone(),
                slice: mir::Slice {
                    name: "test".to_owned(),
                    worldspace: "TestWorld".to_owned(),
                    x: 0..=0,
                    y: 0..=0,
                    interior_depth: 0,
                },
                jobs: 1,
                raw_store: mir::RawStore::All,
            })
            .unwrap();
            Mir::open(&mir_dir).unwrap()
        };
        let figures = |mir: Mir| {
            let records = mir.records().unwrap();
            let source = Source::new(&records, &plugins);
            let keys = [0x800u32, 0x801, 0x802, 0x803].map(|id| FormKey::new("p.esm", id));
            // The rule for the dead reads the same flag (contracts 14.88).
            let flags = keys.clone().map(|key| {
                let doc = mir.actor(&key).unwrap().expect("placed");
                crate::map::figures_worked_out(&records, Some(&doc), &key).unwrap()
            });
            assert_eq!(flags, [Some(true), Some(false), Some(true), Some(true)]);
            keys.map(|key| source.worked_health(&key, 1).unwrap())
        };
        assert_eq!(
            figures(build(true, "mir")),
            [
                Some(10 + 4 * 3 + 7),
                None,
                Some(4 * 3 + 8 * 7),
                Some(10 + 4 * 3 + 7)
            ]
        );
        // Data without the settings: the stored figure stays.
        assert_eq!(figures(build(false, "mir-bare")), [None; 4]);
    }

    /// The rule for the dead (`map::figures_worked_out`, contracts 14.88) and
    /// the hit points ([`Source::worked_health`], 14.97) read the same people
    /// as worked out: every person of an extraction, at level 1.
    #[test]
    #[ignore = "reads real extractions: MF_MIR_DIRS=<mir dir>[:<mir dir>...]"]
    fn the_dead_and_the_hit_points_read_the_same_figures() {
        let dirs = std::env::var("MF_MIR_DIRS").expect("MF_MIR_DIRS");
        for dir in dirs.split(':') {
            let mir = Mir::open(std::path::Path::new(dir)).unwrap();
            let records = mir.records().unwrap();
            let plugins: Vec<String> = records
                .plugin_masters()
                .unwrap()
                .into_iter()
                .map(|(plugin, _)| plugin)
                .collect();
            let source = Source::new(&records, &plugins);
            let (mut worked, mut stored) = (0, 0);
            let mut unlike = Vec::new();
            for entry in mir.actors() {
                let doc = mir.actor(&entry.form).unwrap();
                let flag =
                    crate::map::figures_worked_out(&records, doc.as_ref(), &entry.form).unwrap();
                let health = source.worked_health(&entry.form, 1).unwrap();
                if flag.unwrap_or(false) != health.is_some() {
                    unlike.push((entry.form.to_string(), flag, health));
                }
                *(if health.is_some() {
                    &mut worked
                } else {
                    &mut stored
                }) += 1;
            }
            println!(
                "{dir}: {} plugins, {worked} worked out, {stored} stored",
                plugins.len()
            );
            assert!(worked > 0 && stored > 0, "{dir}: the check saw nobody");
            assert!(
                unlike.is_empty(),
                "{dir}: {} unlike: {unlike:?}",
                unlike.len()
            );
        }
    }

    #[test]
    fn a_level_picks_the_highest_entry_not_above_it() {
        use fnv_esm::fixture::{PluginBuilder, WorldSpec};
        use fnv_esm::{LeveledEntry, LeveledKind, LeveledList, RawRecord, World};

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Data");
        let mir_dir = tmp.path().join("mir");
        std::fs::create_dir_all(&data).unwrap();
        let mut plugin = PluginBuilder::new();
        plugin.master_file(true).version(1.34);
        // 0x800 to 0x803: weapons of rising damage, the third a launcher.
        for (id, animation, damage) in [
            (0x800u32, 3u32, 8i16),
            (0x801, 3, 12),
            (0x802, 9, 90),
            (0x803, 3, 20),
        ] {
            let mut data = [0u8; 15];
            data[12..14].copy_from_slice(&damage.to_le_bytes());
            let mut dnam = vec![0u8; 136];
            dnam[..4].copy_from_slice(&animation.to_le_bytes());
            plugin.add_raw(
                RawRecord::new(b"WEAP", id)
                    .with(b"EDID", format!("Gun{id:x}\0").into_bytes())
                    .with(b"MODL", b"gun.nif\0".to_vec())
                    .with(b"DATA", data.to_vec())
                    .with(b"DNAM", dnam),
            );
        }
        let entry = |level: i16, form: u32| LeveledEntry::new(level, form, 1);
        plugin.add(LeveledList::new(
            LeveledKind::Item,
            0x810,
            "Guns",
            // Out of order, two at one level: the first of them counts.
            vec![
                entry(8, 0x802),
                entry(2, 0x800),
                entry(8, 0x803),
                entry(5, 0x801),
            ],
        ));
        plugin.world(WorldSpec::new(World::new(0x820, "TestWorld")));
        std::fs::write(data.join("Guns.esm"), plugin.build()).unwrap();
        let plugins = vec!["Guns.esm".to_owned()];
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: plugins.clone(),
            out: mir_dir.clone(),
            slice: mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();
        let mir = Mir::open(&mir_dir).unwrap();
        let records = mir.records().unwrap();
        let source = Source::new(&records, &plugins);
        let key = |id: u32| FormKey::new("guns.esm", id);
        let Some((raw, fnv_esm::Record::Leveled(list))) = source.decode(&key(0x810)).unwrap()
        else {
            panic!("a list")
        };
        for (level, picked) in [
            (0, 0x800),
            (1, 0x800),
            (4, 0x800),
            (5, 0x801),
            (7, 0x801),
            (8, 0x802),
            (50, 0x802),
        ] {
            assert_eq!(
                source.figure_entries(&key(0x810), &raw, &list, level),
                [(key(picked), 1)],
                "level {level}"
            );
        }
        let all: Vec<(FormKey, i64)> = (0x800..0x804).map(|id| (key(id), 1)).collect();
        let best = |usable: &dyn Fn(&FormKey) -> bool| source.best_weapon(&all, usable).unwrap();
        assert_eq!(best(&|_| true), Some(key(0x802)));
        assert_eq!(best(&|k| *k != key(0x802)), Some(key(0x803)));
        assert_eq!(best(&|_| false), None);
    }

    #[test]
    fn multi_master_resolve_uses_owning_plugins_master_list_and_startup_additions() {
        use fnv_esm::fixture::{PluginBuilder, WorldSpec};
        use fnv_esm::{
            FormId, FormList, LeveledEntry, LeveledKind, LeveledList, MiscItem, Quest, QuestData,
            Script, World,
        };

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Data");
        let mir_dir = tmp.path().join("mir");
        std::fs::create_dir_all(&data).unwrap();

        // Base master defines a base item (0x800), a base LVLI (0x801), and a
        // base FLST (0x802).
        let mut base = PluginBuilder::new();
        base.master_file(true).version(1.34);
        base.add(MiscItem::new(
            0x800,
            "BaseToken",
            "Base Token",
            "base\\tok.nif",
            1,
            0.1,
        ));
        let mut base_lvli = LeveledList::new(
            LeveledKind::Item,
            0x801,
            "BaseLootList",
            vec![LeveledEntry::new(1, 0x800, 1)],
        );
        base_lvli.flags = Some(LeveledList::FLAG_USE_ALL);
        base.add(base_lvli);
        base.add(FormList::new(0x802, "BaseAmmoList", vec![FormId(0x800)]));
        base.world(WorldSpec::new(World::new(0x803, "TestWorld")));
        std::fs::write(data.join("BaseMaster.esm"), base.build()).unwrap();

        // Add-on A depends only on BaseMaster.esm (load slot 1).
        let mut addon_a = PluginBuilder::new();
        addon_a
            .master_file(true)
            .version(1.34)
            .master("BaseMaster.esm");
        addon_a.add(MiscItem::new(
            0x0100_0900,
            "AddonAToken",
            "Addon A Token",
            "addona\\tok.nif",
            1,
            0.1,
        ));
        std::fs::write(data.join("AddonA.esm"), addon_a.build()).unwrap();

        // Add-on B also depends ONLY on BaseMaster.esm (load slot 2, own master
        // index 1 == AddonB.esm, NOT AddonA.esm!).
        let mut addon_b = PluginBuilder::new();
        addon_b
            .master_file(true)
            .version(1.34)
            .master("BaseMaster.esm");
        addon_b.add(MiscItem::new(
            0x0100_0900,
            "AddonBToken",
            "Addon B Token",
            "addonb\\tok.nif",
            1,
            0.1,
        ));
        addon_b.add(MiscItem::new(
            0x0100_0901,
            "AddonBAmmo",
            "Addon B Ammo",
            "addonb\\ammo.nif",
            1,
            0.1,
        ));
        addon_b.add(MiscItem::new(
            0x0100_0902,
            "AddonBPunga",
            "Addon B Punga",
            "addonb\\punga.nif",
            1,
            0.1,
        ));
        // AddonB's own LVLI referencing its own 0x0100_0900 item!
        let mut addon_b_lvli = LeveledList::new(
            LeveledKind::Item,
            0x0100_0910,
            "AddonBLoot",
            vec![LeveledEntry::new(1, 0x0100_0900, 2)],
        );
        addon_b_lvli.flags = Some(LeveledList::FLAG_USE_ALL);
        addon_b.add(addon_b_lvli);
        // Start-game-enabled quest adding AddonBAmmo to BaseAmmoList and
        // AddonBPunga (5-operand float health .25) to BaseLootList.
        addon_b.add(Script::new(
            0x0100_0920,
            "AddonBStartScript",
            "scn AddonBStartScript\n\
             short done\n\
             begin GameMode\n\
             \x20 if done == 0\n\
             \x20   AddFormToFormList BaseAmmoList AddonBAmmo\n\
             \x20   AddItemToLeveledList BaseLootList AddonBPunga 1 3 .25\n\
             \x20   set done to 1\n\
             \x20 endif\n\
             end\n",
        ));
        let mut q = Quest::new(0x0100_0921, "AddonBStartQuest", "Addon B Start");
        q.common.script = Some(FormId(0x0100_0920));
        q.data = Some(QuestData {
            flags: 0x01,
            priority: 50,
            delay: None,
        });
        addon_b.add(q);
        std::fs::write(data.join("AddonB.esm"), addon_b.build()).unwrap();

        let plugins = vec![
            "BaseMaster.esm".to_owned(),
            "AddonA.esm".to_owned(),
            "AddonB.esm".to_owned(),
        ];
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: plugins.clone(),
            out: mir_dir.clone(),
            slice: mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();

        let mir = Mir::open(&mir_dir).unwrap();
        let records = mir.records().unwrap();
        let source = Source::new(&records, &plugins);

        // 1. AddonB's LVLI entry 0x0100_0900 must resolve to addonb.esm:000900,
        // NOT addona.esm:000900!
        let mut out = Vec::new();
        let mut tally = DrawTally::default();
        source
            .expand(
                &FormKey::new("addonb.esm", 0x910),
                1,
                Draw::Seeded("seed"),
                1,
                0,
                &mut out,
                &mut tally,
            )
            .unwrap();
        assert_eq!(out, vec![(FormKey::new("addonb.esm", 0x900), 2)]);

        // 2. Startup 5-operand AddItemToLeveledList reaches BaseLootList in catalogue!
        let mut base_out = Vec::new();
        source
            .expand(
                &FormKey::new("basemaster.esm", 0x801),
                1,
                Draw::Seeded("seed"),
                1,
                0,
                &mut base_out,
                &mut tally,
            )
            .unwrap();
        assert_eq!(
            base_out,
            vec![
                (FormKey::new("basemaster.esm", 0x800), 1),
                (FormKey::new("addonb.esm", 0x902), 3),
            ]
        );

        // 3. Startup AddFormToFormList prepends AddonBAmmo at index 0 of BaseAmmoList!
        assert_eq!(
            source
                .first_of_list(&FormKey::new("basemaster.esm", 0x802))
                .unwrap(),
            Some(FormKey::new("addonb.esm", 0x901))
        );
    }

    #[test]
    fn code_nameable_references_drops_plain_statics_and_keeps_nameable_refs() {
        use fnv_esm::World;
        use fnv_esm::fixture::{PluginBuilder, WorldSpec};

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let mir_dir = tmp.path().join("mir");

        let mut b = PluginBuilder::new();
        b.master_file(true).version(1.34);
        b.world(WorldSpec::new(World::new(0x803, "TestWorld")));
        std::fs::write(data.join("Test.esm"), b.build()).unwrap();

        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: vec!["Test.esm".to_owned()],
            out: mir_dir.clone(),
            slice: mir::Slice {
                name: "test".to_owned(),
                worldspace: "TestWorld".to_owned(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .unwrap();

        let mir = Mir::open(&mir_dir).unwrap();
        let make = |id: u32, kind: &str| mir::Reference {
            form: FormKey::new("test.esm", id),
            editor_id: None,
            kind: mir::RefKind::Object,
            group: mir::RefGroup::Temporary,
            base: FormKey::new("test.esm", 0x1000 + id),
            base_kind: Some(kind.to_owned()),
            base_editor_id: None,
            model: None,
            mesh: None,
            transform: mir::Transform {
                position: [0.0; 3],
                rotation: [0.0; 3],
                scale: 1.0,
            },
            flags: mir::RefFlags::default(),
            teleport: None,
            enable_parent: None,
            lock: None,
            count: None,
            linked_ref: None,
            owner: None,
            trigger_volume: false,
            primitive: None,
            armed: None,
        };

        let plain_wall = make(1, "STAT");
        let plain_light = make(2, "LIGH");
        let mut named_wall = make(3, "STAT");
        named_wall.editor_id = Some("NamedWallREF".to_owned());
        let mut persistent_wall = make(4, "STAT");
        persistent_wall.flags.persistent = true;
        let mut child_wall = make(5, "STAT");
        child_wall.enable_parent = Some(mir::EnableParentDoc {
            reference: FormKey::new("test.esm", 0x99),
            opposite: false,
        });
        let door = make(6, "DOOR");
        let actor = make(7, "NPC_");

        let all = [
            &plain_wall,
            &plain_light,
            &named_wall,
            &persistent_wall,
            &child_wall,
            &door,
            &actor,
        ];
        let kept: Vec<FormKey> = code_nameable_references(&mir, &all)
            .into_iter()
            .map(|r| r.form.clone())
            .collect();
        assert_eq!(
            kept,
            vec![
                named_wall.form,
                persistent_wall.form,
                child_wall.form,
                door.form,
                actor.form,
            ]
        );
    }
}
