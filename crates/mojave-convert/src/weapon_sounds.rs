//! The second set of sounds: the source game's own (contracts 14.198 and
//! 14.219), as a small mod layer above `mojave` that holds only sound files.
//!
//! The main layer gives each voice of the source a sound letter
//! (`emit::rebalance::Rebalance::voices`) and Fallout 2's sounds. This layer
//! holds, under the same names, what the source plays: shot, dry fire,
//! reload, flight and hits by material (SPEC-010 3.8). The engine takes a
//! name from the highest layer that has it, so the layer switched on or off
//! in the launcher's list is the choice between the two. A name missing here
//! keeps Fallout 2's sound.
//!
//! It also holds what the figures of creatures and people cry
//! ([`crate::cries`]). A figure's name without a file here is silent: the
//! main layer has none for it.
//!
//! A WAV file is written as ACM ([`emit::sound`]); an `.ogg` is copied as it
//! is. No outside program runs.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use emit::animation::AttackMode;
use emit::items::{DamageType, WeaponSpec};
use emit::layer::ModLayer;
use emit::sound::{MIXER_RATE, Wav, acm};
use mir::{FormKey, GameVariant, Mir};
use serde::Serialize;

use crate::catalogue::{Raw, Source, u32_at};
use crate::config::ConvertError;
use crate::rebalance::LoadedRebalance;

/// The layer's id, and its folder under `mods/`.
pub const LAYER_ID: &str = "mojave-source-sounds";
/// What was made, beside the world's other reports.
pub const REPORT_FILE: &str = "source-sounds.json";

fn fail(reason: impl std::fmt::Display) -> ConvertError {
    ConvertError::stage("source sounds", reason.to_string())
}

/// How much quieter a game's sounds become, as a share of 65,536: the
/// source's shots are recorded louder than Fallout 2's, by the median over
/// the voices of the loudest 50 ms (12.1 dB in Fallout 3, 13.6 dB in New
/// Vegas). One figure for all sounds of a game.
fn gain(game: GameVariant) -> i64 {
    match game {
        GameVariant::Fallout3 => 16_272,
        GameVariant::FalloutNewVegas => 13_691,
    }
}

/// Files of the source's archives: sounds, people's hit and death cries, and
/// the animations of people.
struct Files {
    archives: Vec<fnv_bsa::BsaArchive>,
    /// Path (lowercase, `/`) to archive; a later archive's file wins.
    paths: BTreeMap<String, usize>,
    /// Those of `paths` that are voices.
    voices: BTreeSet<String>,
}

impl Files {
    fn open(data_dir: &Path) -> Result<Self, ConvertError> {
        let entries = std::fs::read_dir(data_dir)
            .map_err(|e| fail(format!("{}: {e}", data_dir.display())))?;
        let mut names: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        names.retain(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_lowercase();
            name.ends_with(".bsa") && !name.contains("texture")
        });
        names.sort();
        let mut files = Files {
            archives: Vec::new(),
            paths: BTreeMap::new(),
            voices: BTreeSet::new(),
        };
        for path in names {
            let archive = fnv_bsa::BsaArchive::open(&path)
                .map_err(|e| fail(format!("{}: {e}", path.display())))?;
            for entry in archive.entries() {
                let name = entry.path.replace('\\', "/").to_ascii_lowercase();
                if (name.starts_with("sound/") && !name.starts_with("sound/voice/"))
                    || name.starts_with(ANIMATIONS)
                {
                    files.paths.insert(name, files.archives.len());
                } else if name.starts_with("sound/voice/")
                    && (name.contains("_hit_") || name.contains("_death_"))
                {
                    files.voices.insert(name.clone());
                    files.paths.insert(name, files.archives.len());
                }
            }
            files.archives.push(archive);
        }
        Ok(files)
    }

    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, ConvertError> {
        let Some(archive) = self.paths.get(path).map(|a| &self.archives[*a]) else {
            return Ok(None);
        };
        let entry = archive.find(&path.replace('/', "\\"));
        entry
            .map(|entry| archive.read(entry))
            .transpose()
            .map_err(|e| fail(format!("{path}: {e}")))
    }

    /// The file a sound record names: itself, under another ending, or the
    /// first of a folder (the source draws one of them each time).
    fn sound(&self, name: &str) -> Option<String> {
        self.sounds(name).into_iter().next()
    }

    /// [`Files::sound`] with the others of the folder.
    fn sounds(&self, name: &str) -> Vec<String> {
        let whole = format!("sound/{}", name.trim_end_matches('/'));
        if self.paths.contains_key(&whole) {
            return vec![whole];
        }
        let folder = format!("{whole}/");
        let inside = self.paths.range(folder.clone()..);
        let inside: Vec<String> = inside
            .map(|(path, _)| path)
            .take_while(|path| path.starts_with(&folder))
            .filter(|path| !path[folder.len()..].contains('/'))
            .cloned()
            .collect();
        if !inside.is_empty() {
            return inside;
        }
        let stem = whole.rsplit_once('.').map_or(whole.as_str(), |(s, _)| s);
        [".wav", ".ogg"]
            .map(|end| format!("{stem}{end}"))
            .into_iter()
            .find(|path| self.paths.contains_key(path))
            .into_iter()
            .collect()
    }
}

/// Where people's animations are.
const ANIMATIONS: &str = "meshes/characters/_male/";

/// The fields of a weapon that name one shot: heard by the shooter, heard
/// by others.
const SINGLE_SHOT: &[&str] = &["XNAM", "SNAM"];

/// A source file in a sound.
#[derive(Debug, Clone)]
struct Part {
    /// Where it starts, in seconds.
    at: f64,
    file: String,
    /// How much of it plays; `None` for all.
    seconds: Option<f64>,
}

/// One weapon of the source as this layer needs it.
struct Weapon {
    raw: std::rc::Rc<Raw>,
    animation: u32,
    /// Shots a second; 0 when the record gives none.
    rate: f64,
    spec: WeaponSpec,
    /// Somebody can hold it (it is not a robot's or an animal's).
    hand: bool,
    /// How many placed people can carry it, and placed copies.
    carried: usize,
}

/// What a letter plays, and whose sounds they are.
#[derive(Debug, Serialize)]
pub struct Letter {
    pub letter: char,
    /// The weapon whose sounds these are: the most carried one somebody can
    /// hold, else the most carried.
    pub weapon: String,
    /// The first in the same order with a second attack mode, for that mode.
    pub second: Option<String>,
    /// Every weapon of the letter.
    pub weapons: Vec<String>,
    /// Each sound's name with the source files in it.
    pub sounds: BTreeMap<String, Vec<String>>,
}

/// What the critters of one figure cry.
#[derive(Debug, Serialize)]
pub struct Figure {
    pub stem: String,
    /// The record whose cries these are.
    pub base: String,
    /// Each sound's name with the source file in it.
    pub sounds: BTreeMap<String, String>,
}

/// What [`build`] made.
#[derive(Debug, Serialize)]
pub struct Report {
    pub game: String,
    /// The source's sounds are multiplied by this, over 65,536.
    pub gain: i64,
    pub letters: Vec<Letter>,
    /// The same for creatures' cries and for their idle sounds.
    pub cry_gain: i64,
    pub idle_gain: i64,
    pub figures: Vec<Figure>,
    /// Sounds left out, and why.
    pub notes: Vec<String>,
}

/// Where the layer went.
#[derive(Debug)]
pub struct Summary {
    pub mod_dir: PathBuf,
    pub files: usize,
    pub bytes: usize,
    /// What they take on this disk: files that are the same are one file
    /// under several names, where the disk can do that.
    pub stored: usize,
    pub report: Report,
}

/// Builds `<out>/mods/mojave-source-sounds` for the converted world in
/// `out` (its `mir/` names the plugins) from the source's archives in
/// `data_dir`.
pub fn build(
    data_dir: &Path,
    out: &Path,
    rebalance: Option<&Path>,
) -> Result<Summary, ConvertError> {
    let mir = Mir::open(&out.join("mir")).map_err(fail)?;
    let manifest = mir.manifest();
    let game = manifest.game;
    let plugins: Vec<String> = manifest.plugins.iter().map(|p| p.name.clone()).collect();
    let records = mir.records().map_err(fail)?;
    let source = Source::new(&records, &plugins);
    let table = match rebalance {
        Some(path) => LoadedRebalance::from_file(game, path).map_err(fail)?,
        None => LoadedRebalance::built_in(game),
    };
    let files = Files::open(data_dir)?;
    let mut maker = Maker {
        source: &source,
        files: &files,
        gain: gain(game),
        swings: BTreeMap::new(),
        made: BTreeMap::new(),
        notes: BTreeSet::new(),
    };
    let mut layer = ModLayer::new(
        LAYER_ID,
        &format!("Mojave Foundry: sounds of {}", game.display_name()),
        "0.1.0",
    )
    .map_err(fail)?;
    let mut letters = Vec::new();
    for (letter, weapons) in weapons(&source, &records, &table)? {
        letters.push(maker.letter(letter, &weapons, &mut layer)?);
    }
    let voices = crate::world::voice::actors_voice_types(&records)?;
    let (cry_gain, idle_gain) = crate::cries::gains(game);
    let mut figures = Vec::new();
    for (stem, base) in crate::cries::figures(out)? {
        figures.push(maker.figure(stem, &base, &voices, (cry_gain, idle_gain), &mut layer)?);
    }
    let mod_dir = out.join("mods").join(LAYER_ID);
    layer.write(&mod_dir).map_err(fail)?;
    let stored = link_equal(&mod_dir, layer.files());
    let report = Report {
        game: game.display_name().to_owned(),
        gain: gain(game),
        letters,
        cry_gain,
        idle_gain,
        figures,
        notes: maker.notes.into_iter().collect(),
    };
    let text = serde_json::to_string_pretty(&report).map_err(fail)?;
    let path = out.join(REPORT_FILE);
    std::fs::write(&path, text).map_err(|e| fail(format!("{}: {e}", path.display())))?;
    Ok(Summary {
        mod_dir,
        files: layer.files().len(),
        bytes: layer.files().values().map(Vec::len).sum(),
        stored,
        report,
    })
}

/// The weapons by sound letter, of each letter's own voice where it has one
/// (a voice without a letter of its own plays the letter's), those somebody
/// can hold first, then the most carried.
fn weapons(
    source: &Source<'_>,
    records: &mir::Records,
    table: &LoadedRebalance,
) -> Result<BTreeMap<char, Vec<Weapon>>, ConvertError> {
    let carried = carried(source, records)?;
    let mut statement = records
        .connection()
        .prepare("SELECT form FROM weapons ORDER BY form")
        .map_err(fail)?;
    let forms = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(fail)?;
    // Whether the letter is the voice's own, and the weapon.
    let mut all: BTreeMap<char, Vec<(bool, Weapon)>> = BTreeMap::new();
    for form in forms {
        let Ok(key) = form.map_err(fail)?.parse::<FormKey>() else {
            continue;
        };
        let (Some(raw), Some((weapon, _, _))) =
            (source.raw(&key)?, source.source_weapon(&key, table)?)
        else {
            continue;
        };
        let spec = emit::rebalance::weapon_spec(&weapon, &table.table);
        let data = raw.first("DNAM").unwrap_or_default();
        all.entry(char::from(spec.sound)).or_default().push((
            table.table.has_own_sound(&weapon, char::from(spec.sound)),
            Weapon {
                animation: u32_at(data, 0).unwrap_or(0),
                rate: f64::from(weapon.fire_rate),
                hand: data.get(12).is_some_and(|flags| flags & 0x80 == 0),
                carried: carried.get(&key).copied().unwrap_or(0),
                spec,
                raw,
            },
        ));
    }
    Ok(all
        .into_iter()
        .map(|(letter, mut weapons)| {
            // Without any weapon of the letter's own voice, all speak.
            weapons.sort_by_key(|(own, w)| (!own, !w.hand, std::cmp::Reverse(w.carried)));
            (letter, weapons.into_iter().map(|(_, w)| w).collect())
        })
        .collect())
}

/// How many placed people can carry each weapon (their own things, their
/// templates' and what lists can give them), with its placed copies.
fn carried(
    source: &Source<'_>,
    records: &mir::Records,
) -> Result<BTreeMap<FormKey, usize>, ConvertError> {
    let mut statement = records
        .connection()
        .prepare("SELECT base, COUNT(*) FROM placed_refs WHERE deleted = 0 AND base_sig IN ('NPC_', 'CREA', 'LVLN', 'LVLC', 'WEAP') GROUP BY base ORDER BY base")
        .map_err(fail)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, usize>(1)?))
        })
        .map_err(fail)?;
    let mut count = BTreeMap::new();
    for row in rows {
        let (base, placed) = row.map_err(fail)?;
        let Ok(base) = base.parse::<FormKey>() else {
            continue;
        };
        let mut seen = BTreeSet::from([base.clone()]);
        let mut open = vec![base];
        while let Some(key) = open.pop() {
            let Some(raw) = source.raw(&key)? else {
                continue;
            };
            if raw.sig == "WEAP" {
                *count.entry(key).or_insert(0) += placed;
                continue;
            }
            let things = raw.all("CNTO").filter_map(|d| u32_at(d, 0));
            let lists = raw.all("LVLO").filter_map(|d| u32_at(d, 4));
            let template = raw.all("TPLT").filter_map(|d| u32_at(d, 0));
            for id in things.chain(lists).chain(template) {
                let next = source.resolve(&raw.plugin, id);
                if id != 0 && seen.insert(next.clone()) {
                    open.push(next);
                }
            }
        }
    }
    Ok(count)
}

/// The rows of an impact data set (`IPDS`), in the record's order, that
/// stand for a material of SPEC-010 3.8.
const MATERIALS: [(char, &[usize]); 4] = [('F', &[6]), ('M', &[4]), ('S', &[0, 1]), ('W', &[5])];

struct Maker<'a> {
    source: &'a Source<'a>,
    files: &'a Files,
    gain: i64,
    /// What an animation type's attacks play.
    swings: BTreeMap<u32, Option<String>>,
    /// Sounds made so far, by their parts.
    made: BTreeMap<String, Option<(&'static str, Vec<u8>)>>,
    notes: BTreeSet<String>,
}

impl Maker<'_> {
    fn letter(
        &mut self,
        letter: char,
        weapons: &[Weapon],
        layer: &mut ModLayer,
    ) -> Result<Letter, ConvertError> {
        let name = |w: &Weapon| w.raw.editor_id.clone().unwrap_or_default();
        let first = &weapons[0];
        let second = weapons.iter().find(|w| w.spec.modes[1] != AttackMode::None);
        let mut sounds: BTreeMap<String, Vec<Part>> = BTreeMap::new();
        let mut put = |stem: String, parts: Vec<Part>| {
            if !parts.is_empty() {
                sounds.insert(stem.to_ascii_lowercase(), parts);
            }
        };
        put(format!("wa{letter}1xxx1"), self.attack(first, 0)?);
        if let Some(second) = second {
            put(format!("wa{letter}2xxx1"), self.attack(second, 1)?);
        }
        put(format!("wr{letter}1xxx1"), self.reload(first)?);
        if first.animation > 2 {
            let dry = self.source.weapon_sound(&first.raw, &["TNAM"])?;
            put(format!("wo{letter}1xxx1"), at_once(self.found(dry)));
        }
        let (flight, blast) = self.projectile(first)?;
        let hits = self.hits(first)?;
        for digit in ['1', '2'] {
            if digit == '2' && second.is_none() {
                continue;
            }
            // Only what flies as an object of its own asks for this.
            if weapons.iter().any(|w| w.spec.projectile.is_some()) {
                put(format!("wf{letter}{digit}xxx1"), at_once(flight.clone()));
            }
            // Plasma, pulse and explosions ask for no material.
            let plain = match first.spec.damage_type {
                DamageType::Explosion => blast.clone(),
                _ => hits.get(&'F').cloned(),
            };
            put(format!("wh{letter}{digit}xxx1"), at_once(plain));
            for (material, sound) in &hits {
                put(
                    format!("wh{letter}{digit}{material}xx1"),
                    at_once(Some(sound.clone())),
                );
            }
        }
        for (stem, parts) in &sounds {
            if let Some((end, bytes)) = self.make(parts)? {
                let path = format!("sound/sfx/{stem}{end}");
                layer.insert(&path, bytes).map_err(fail)?;
            }
        }
        Ok(Letter {
            letter,
            weapon: name(first),
            second: second.map(name),
            weapons: weapons.iter().map(name).collect(),
            sounds: sounds
                .into_iter()
                .map(|(stem, parts)| {
                    let text = |part: Part| match part.seconds {
                        Some(long) => format!("{:.3} for {long:.3} {}", part.at, part.file),
                        None => format!("{:.3} {}", part.at, part.file),
                    };
                    (stem, parts.into_iter().map(text).collect())
                })
                .collect(),
        })
    }

    /// The cries of a figure: a creature's from its record; a person's from
    /// the voice they have, copied as they are.
    fn figure(
        &mut self,
        stem: String,
        base: &FormKey,
        voices: &BTreeMap<String, String>,
        (cry, idle): (i64, i64),
        layer: &mut ModLayer,
    ) -> Result<Figure, ConvertError> {
        // Endings of names with the files to share out among them.
        let mut wanted: Vec<(&[&str], Vec<String>, i64)> = Vec::new();
        match crate::cries::creature(self.source, base)? {
            Some(sounds) => {
                for (kind, ends, quiet) in crate::cries::CREATURE {
                    if let Some(name) = sounds.get(&kind) {
                        let gain = if quiet { idle } else { cry };
                        wanted.push((ends, self.files.sounds(name), gain));
                    }
                }
            }
            None => {
                // Whose traits they have: the first of a list, a template.
                let who = self.source.actor_supplier(base, 0x01)?;
                let who = who.map_or_else(|| base.to_string(), |(key, _, _)| key.to_string());
                let voice = voices.get(&who.to_ascii_lowercase());
                for (topic, ends) in crate::cries::PEOPLE {
                    let files = voice
                        .map(|voice| crate::cries::voice_files(&self.files.voices, voice, topic));
                    wanted.push((ends, files.unwrap_or_default(), cry));
                }
            }
        }
        let mut sounds = BTreeMap::new();
        let weapons = self.gain;
        for (ends, files, gain) in wanted {
            self.gain = gain;
            for (end, file) in ends.iter().zip(files.iter().cycle()) {
                if let Some((kind, bytes)) = self.make(&at_once(Some(file.clone())))? {
                    let name = format!("{stem}{end}");
                    let path = format!("sound/sfx/{name}{kind}");
                    layer.insert(&path, bytes).map_err(fail)?;
                    sounds.insert(name, file.clone());
                }
            }
        }
        self.gain = weapons;
        Ok(Figure {
            stem,
            base: base.to_string(),
            sounds,
        })
    }

    fn found(&self, sound: Option<String>) -> Option<String> {
        self.files.sound(&sound?)
    }

    /// One attack in the mode of `slot`: the weapon's own shot or swing,
    /// else what the attack animations of its type play. A burst is the
    /// single shot as often as it has rounds, at the weapon's own rate. A
    /// weapon that only has the sound it makes for as long as it fires plays
    /// that for as long as the burst takes, and a second at least.
    fn attack(&mut self, weapon: &Weapon, slot: usize) -> Result<Vec<Part>, ConvertError> {
        let burst = matches!(
            weapon.spec.modes[slot],
            AttackMode::Burst | AttackMode::Continuous
        ) && weapon.rate > 0.0;
        let rounds = if burst { weapon.spec.burst.max(1) } else { 1 };
        let mut sound = self.source.weapon_sound(&weapon.raw, SINGLE_SHOT)?;
        if sound.is_none() {
            let running = self.source.weapon_sound(&weapon.raw, &["NAM7"])?;
            if let Some(file) = self.found(running) {
                let burst = f64::from(rounds) / weapon.rate.max(1.0);
                return Ok(vec![Part {
                    at: 0.0,
                    file,
                    seconds: Some(burst.max(1.0)),
                }]);
            }
            if weapon.animation <= 2 {
                sound = self.source.weapon_sound(&weapon.raw, &["TNAM"])?;
            }
        }
        let mut file = self.found(sound);
        if file.is_none() {
            file = self.swing(weapon.animation)?;
        }
        let Some(file) = file else {
            return Ok(Vec::new());
        };
        // An .ogg is copied, never laid together with anything.
        let rounds = if file.ends_with(".ogg") { 1 } else { rounds };
        Ok((0..rounds)
            .map(|n| Part {
                at: f64::from(n) / weapon.rate.max(1.0),
                file: file.clone(),
                seconds: None,
            })
            .collect())
    }

    /// What the attack animations of a type play: the first sound of the
    /// first of them, by name, that has one.
    fn swing(&mut self, animation: u32) -> Result<Option<String>, ConvertError> {
        if let Some(known) = self.swings.get(&animation) {
            return Ok(known.clone());
        }
        let start = match animation {
            0 => "h2hattack",
            1 => "1hmattack",
            2 => "2hmattack",
            10 | 13 => "1gtattackthrow",
            _ => return Ok(None),
        };
        let start = format!("{ANIMATIONS}{start}");
        let mut found = None;
        let names = self.files.paths.range(start.clone()..);
        for (path, _) in names.take_while(|(path, _)| path.starts_with(&start)) {
            // A fist weapon's own attack is numbered.
            if animation == 0 && !path.contains("left") && !path.contains("right") {
                continue;
            }
            if let Some(cue) = self.cues(path)?.0.into_iter().next() {
                found = Some(cue.file);
                break;
            }
        }
        self.swings.insert(animation, found.clone());
        Ok(found)
    }

    /// The sounds of an animation at their times, and how long it is.
    fn cues(&self, path: &str) -> Result<(Vec<Part>, f64), ConvertError> {
        let Some(bytes) = self.files.read(path)? else {
            return Ok((Vec::new(), 0.0));
        };
        let animation = nif::parse_animation(&bytes).map_err(|e| fail(format!("{path}: {e}")))?;
        let mut cues = Vec::new();
        for (time, text) in &animation.text_keys {
            for line in text.lines() {
                let Some((word, name)) = line.split_once(':') else {
                    continue;
                };
                if !word.trim().eq_ignore_ascii_case("sound") {
                    continue;
                }
                if let Some(file) = self.found(self.source.sound_named(name.trim())?) {
                    cues.push(Part {
                        at: f64::from(*time),
                        file,
                        seconds: None,
                    });
                }
            }
        }
        cues.sort_by(|a, b| a.at.total_cmp(&b.at));
        Ok((cues, f64::from(animation.duration)))
    }

    /// The sounds of the reload animation the record names, at their times
    /// from the first one on. The last four animations of the list put in
    /// one round after another: their beginning, then one round.
    fn reload(&self, weapon: &Weapon) -> Result<Vec<Part>, ConvertError> {
        let start = match weapon.animation {
            3 | 4 => "1hp",
            5 | 7 => "2hr",
            6 => "2ha",
            8 => "2hh",
            9 => "2hl",
            _ => return Ok(Vec::new()),
        };
        let data = weapon.raw.first("DNAM").unwrap_or_default();
        let Some(which) = data.get(15).filter(|n| **n < 26) else {
            return Ok(Vec::new());
        };
        // `a` to `s`, then `w` to `z`.
        let which = char::from(b'a' + if *which < 19 { *which } else { which + 3 });
        if !which.is_ascii_lowercase() {
            return Ok(Vec::new());
        }
        let path = format!("{ANIMATIONS}{start}reload{which}");
        let (mut cues, length) = self.cues(&format!("{path}start.kf"))?;
        for mut cue in self.cues(&format!("{path}.kf"))?.0 {
            cue.at += length;
            cues.push(cue);
        }
        let from = cues.first().map_or(0.0, |cue| cue.at);
        for cue in &mut cues {
            cue.at -= from;
        }
        Ok(cues)
    }

    /// The sound a projectile makes in flight and that of its explosion.
    fn projectile(
        &self,
        weapon: &Weapon,
    ) -> Result<(Option<String>, Option<String>), ConvertError> {
        let none = Ok((None, None));
        let combat = weapon
            .raw
            .first("DNAM")
            .and_then(fnv_esm::WeaponCombat::parse);
        let Some(id) = combat.map(|c| c.projectile.0).filter(|id| *id != 0) else {
            return none;
        };
        let key = self.source.resolve(&weapon.raw.plugin, id);
        let Some(projectile) = self.source.raw(&key)?.filter(|p| p.sig == "PROJ") else {
            return none;
        };
        let data = projectile.first("DATA").unwrap_or_default();
        let part = |data: &[u8], at: usize| data.get(at..at + 4).map(<[u8]>::to_vec);
        let sound = |plugin: &str, id: Option<Vec<u8>>| -> Result<Option<String>, ConvertError> {
            let Some(id) = id else { return Ok(None) };
            Ok(self.found(self.source.sound_file(plugin, &id)?))
        };
        let flight = sound(&projectile.plugin, part(data, 40))?;
        let blast = fnv_esm::ProjectileData::parse(data).and_then(|p| p.blast());
        let Some(blast) = blast else {
            return Ok((flight, None));
        };
        let key = self.source.resolve(&projectile.plugin, blast.0);
        let Some(explosion) = self.source.raw(&key)?.filter(|e| e.sig == "EXPL") else {
            return Ok((flight, None));
        };
        let data = explosion.first("DATA").unwrap_or_default();
        Ok((flight, sound(&explosion.plugin, part(data, 16))?))
    }

    /// The hit on each material, from the weapon's impact data set.
    fn hits(&self, weapon: &Weapon) -> Result<BTreeMap<char, String>, ConvertError> {
        let mut hits = BTreeMap::new();
        let set = weapon.raw.first("INAM").and_then(|d| u32_at(d, 0));
        let Some(set) = set.filter(|id| *id != 0) else {
            return Ok(hits);
        };
        let set = self
            .source
            .raw(&self.source.resolve(&weapon.raw.plugin, set))?;
        let Some(set) = set.filter(|s| s.sig == "IPDS") else {
            return Ok(hits);
        };
        let rows = set.first("DATA").unwrap_or_default();
        for (material, places) in MATERIALS {
            for place in places {
                let Some(id) = u32_at(rows, 4 * place).filter(|id| *id != 0) else {
                    continue;
                };
                let impact = self.source.raw(&self.source.resolve(&set.plugin, id))?;
                let Some(impact) = impact.filter(|i| i.sig == "IPCT") else {
                    continue;
                };
                let sound = self.source.weapon_sound(&impact, &["SNAM", "NAM1"])?;
                if let Some(file) = self.found(sound) {
                    hits.insert(material, file);
                    break;
                }
            }
        }
        Ok(hits)
    }

    /// The file for these parts and its ending. One `.ogg` alone is copied;
    /// among others it is left out, with a note.
    fn make(&mut self, parts: &[Part]) -> Result<Option<(&'static str, Vec<u8>)>, ConvertError> {
        let key = format!("{} {parts:?}", self.gain);
        if let Some(made) = self.made.get(&key) {
            return Ok(made.clone());
        }
        let made = self.lay(parts)?;
        self.made.insert(key, made.clone());
        Ok(made)
    }

    fn lay(&mut self, parts: &[Part]) -> Result<Option<(&'static str, Vec<u8>)>, ConvertError> {
        let mut sounds: BTreeMap<&str, Vec<i16>> = BTreeMap::new();
        for Part { file, .. } in parts {
            if sounds.contains_key(file.as_str()) {
                continue;
            }
            let bytes = self.files.read(file)?.unwrap_or_default();
            if file.ends_with(".ogg") {
                if parts.len() == 1 {
                    crate::world::voice::validate_engine_ogg(&bytes)?;
                    return Ok(Some((".ogg", bytes)));
                }
                self.notes.insert(format!(
                    "{file}: one of several parts, and .ogg is only copied"
                ));
                continue;
            }
            match Wav::parse(&bytes) {
                Ok(wav) => {
                    sounds.insert(file, wav.mixed());
                }
                Err(reason) => {
                    self.notes.insert(format!("{file}: {reason}"));
                }
            }
        }
        let samples = |seconds: f64| (seconds * f64::from(MIXER_RATE)).round() as usize;
        let parts: Vec<(usize, Cow<'_, [i16]>)> = parts
            .iter()
            .filter_map(|part| {
                let sound = sounds.get(part.file.as_str())?;
                let sound = match part.seconds {
                    Some(long) => Cow::Owned(emit::sound::cut(sound, samples(long))),
                    None => Cow::Borrowed(sound.as_slice()),
                };
                Some((samples(part.at), sound))
            })
            .collect();
        if parts.is_empty() {
            return Ok(None);
        }
        let samples = emit::sound::lay(&parts, self.gain);
        Ok(Some((".acm", acm(&samples).map_err(fail)?)))
    }
}

/// Makes files of the same bytes one file under several names, and gives how
/// many bytes are stored then. A disk that cannot keeps the copies.
fn link_equal(dir: &Path, files: &BTreeMap<String, Vec<u8>>) -> usize {
    let mut first: BTreeMap<&[u8], PathBuf> = BTreeMap::new();
    let mut stored = 0;
    for (path, bytes) in files {
        let here = dir.join(path);
        let Some(there) = first.get(bytes.as_slice()) else {
            first.insert(bytes, here);
            stored += bytes.len();
            continue;
        };
        let new = here.with_extension("linking");
        let linked = std::fs::hard_link(there, &new).and_then(|()| std::fs::rename(&new, &here));
        if linked.is_err() {
            let _ = std::fs::remove_file(&new);
            stored += bytes.len();
        }
    }
    stored
}

/// One sound from the start.
fn at_once(file: Option<String>) -> Vec<Part> {
    let part = file.map(|file| Part {
        at: 0.0,
        file,
        seconds: None,
    });
    part.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_esm::fixture::{PluginBuilder, WorldSpec};
    use fnv_esm::records::Common;
    use fnv_esm::{RawRecord, RawSubrecord, RecordMeta, Sig, Weapon as Record, WeaponData, World};

    /// A made-up tone as a mono WAV file at the mixer's rate.
    fn wav(samples: &[i16]) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        b.extend(MIXER_RATE.to_le_bytes());
        b.extend((2 * MIXER_RATE).to_le_bytes());
        b.extend(b"\x02\0\x10\0data");
        b.extend((2 * samples.len() as u32).to_le_bytes());
        b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        b
    }

    fn tone(hertz: f64, count: usize) -> Vec<i16> {
        let step = std::f64::consts::TAU * hertz / f64::from(MIXER_RATE);
        (0..count)
            .map(|n| (20_000.0 * (step * n as f64).sin()) as i16)
            .collect()
    }

    #[test]
    fn a_weapon_plays_the_sources_sounds_under_its_letter() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, out) = (tmp.path().join("Data"), tmp.path().join("out"));
        std::fs::create_dir_all(&data).unwrap();
        let mut plugin = PluginBuilder::new();
        plugin.master_file(true).version(1.34);
        for (id, name, file) in [
            (0x900u32, "TestShot", "fx\\wpn\\test\\shot\\"),
            (0x901, "TestClick", "fx\\wpn\\test\\click.wav"),
            (0x902, "TestOut", "fx\\wpn\\test\\out.wav"),
            (0x903, "TestIn", "fx\\wpn\\test\\in.wav"),
            (0x904, "TestOther", "fx\\wpn\\test\\other.wav"),
            (0x905, "TestSwing", "fx\\swing\\test.ogg"),
        ] {
            plugin.add_raw(RawRecord {
                sig: Sig::new(b"SOUN"),
                meta: RecordMeta::new(id),
                subrecords: vec![
                    RawSubrecord::new(b"EDID", format!("{name}\0").into_bytes()),
                    RawSubrecord::new(b"FNAM", format!("{file}\0").into_bytes()),
                ],
            });
        }
        let mut weapon =
            |id: u32, name: &str, animation: u32, flags: u8, sounds: &[(&[u8; 4], u32)]| {
                let mut dnam = vec![0u8; 204];
                dnam[0..4].copy_from_slice(&animation.to_le_bytes());
                dnam[12] = flags;
                dnam[15] = 1; // reload "b"
                dnam[64..68].copy_from_slice(&10.0f32.to_le_bytes());
                let mut unknown = vec![RawSubrecord::new(b"DNAM", dnam)];
                unknown.extend(
                    sounds
                        .iter()
                        .map(|(sig, id)| RawSubrecord::new(sig, id.to_le_bytes().to_vec())),
                );
                plugin.add(Record {
                    common: Common {
                        editor_id: Some(name.to_owned()),
                        full_name: Some(name.to_owned()),
                        ..Common::new(id)
                    },
                    data: Some(WeaponData {
                        value: 40,
                        health: 100,
                        weight: 2.0,
                        damage: 10,
                        clip_size: 12,
                    }),
                    unknown,
                    ..Record::default()
                });
            };
        // An automatic one; a robot's, which no one can hold.
        weapon(
            0x800,
            "TestGun",
            3,
            0x02,
            &[(b"SNAM", 0x900), (b"TNAM", 0x901)],
        );
        weapon(0x801, "RobotGun", 3, 0x82, &[(b"SNAM", 0x904)]);
        weapon(0x802, "TestKnife", 1, 0, &[(b"TNAM", 0x905)]);
        weapon(0x803, "TestClub", 2, 0, &[]);
        plugin.world(WorldSpec::new(World::new(0x810, "TestWorld")));
        std::fs::write(data.join("Test.esm"), plugin.build()).unwrap();

        let (shot, click) = (tone(400.0, 3_000), tone(900.0, 500));
        let (first, second) = (tone(300.0, 700), tone(600.0, 900));
        let mut reload = nif::fixture::KfDesc::new("Reload", 1.0);
        reload.text_keys = vec![
            (0.0, "start".to_owned()),
            (0.25, "Sound: TestOut".to_owned()),
            (0.75, "Sound: TestIn".to_owned()),
            (1.0, "end".to_owned()),
        ];
        // The repository's own made-up tone, as offsets and bytes.
        let text = include_str!("../tests/fixtures/audio/tone-a-mono-22050.ogg.hex");
        let words = text.lines().filter_map(|line| line.split_once(':'));
        let words = words.flat_map(|(_, bytes)| bytes.split_whitespace());
        let ogg: Vec<u8> = words.map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        let archive = fnv_bsa::fixture::BsaBuilder::new()
            .add("sound/fx/wpn/test/shot/b.wav", &wav(&tone(100.0, 50)))
            .add("sound/fx/wpn/test/shot/a.wav", &wav(&shot))
            .add("sound/fx/wpn/test/click.wav", &wav(&click))
            .add("sound/fx/wpn/test/out.wav", &wav(&first))
            .add("sound/fx/wpn/test/in.wav", &wav(&second))
            .add("sound/fx/wpn/test/other.wav", &wav(&click))
            .add("sound/fx/swing/test.ogg", &ogg)
            .add("meshes/characters/_male/1hpreloadb.kf", &reload.to_kf())
            .build();
        std::fs::write(data.join("Test - Main.bsa"), archive).unwrap();
        mir::extract(&mir::ExtractOptions {
            data_dir: data.clone(),
            plugins: vec!["Test.esm".to_owned()],
            out: out.join("mir"),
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

        let made = build(&data, &out, None).unwrap();
        assert!(made.report.notes.is_empty(), "{:?}", made.report.notes);
        let [knife, club, gun] = made.report.letters.as_slice() else {
            panic!("{:?}", made.report.letters);
        };
        assert_eq!((knife.letter, club.letter), ('3', '7'));
        // Its type's attack animations have no sound here either.
        assert!(club.sounds.is_empty());
        assert_eq!((gun.letter, gun.weapon.as_str()), ('D', "TestGun"));
        assert_eq!(gun.weapons, ["TestGun", "RobotGun"]);
        let folder = made.mod_dir.join("sound/sfx");
        let heard = |name: &str| -> Vec<i16> {
            let file = std::fs::read(folder.join(name)).expect(name);
            let decoded = vault_formats::acm::decode(&file).expect("the engine reads it");
            let pcm = decoded.pcm();
            let (pairs, _) = pcm.as_chunks::<2>();
            pairs.iter().map(|b| i16::from_le_bytes(*b)).collect()
        };
        let quiet = |s: i16| ((i64::from(s) * made.report.gain + (1 << 15)) >> 16) as i16;
        let whole = |sound: &[i16]| sound.iter().map(|s| quiet(*s)).collect::<Vec<_>>();
        assert_eq!(heard("wad1xxx1.acm"), whole(&shot));
        assert_eq!(heard("wod1xxx1.acm"), whole(&click));
        // Ten shots a second: the burst's rounds a tenth of a second apart.
        let rounds = gun.sounds["wad2xxx1"].len();
        assert!(rounds > 1);
        let tenth = MIXER_RATE as usize / 10;
        let burst = heard("wad2xxx1.acm");
        assert_eq!(burst.len(), (rounds - 1) * tenth + shot.len());
        let peak = |s: &[i16]| s.iter().map(|s| s.unsigned_abs()).max().unwrap();
        let (together, alone) = (peak(&burst), peak(&whole(&shot)));
        assert!(together <= alone && together + 2 >= alone);
        // The reload's parts half a second apart, from the first one on.
        let reload = heard("wrd1xxx1.acm");
        let half = MIXER_RATE as usize / 2;
        assert_eq!(reload[..700], whole(&first));
        assert!(reload[700..half].iter().all(|s| *s == 0));
        assert_eq!(reload[half..], whole(&second));
        let files = std::fs::read_dir(&folder).unwrap().count();
        // The knife's swing in both its modes, copied as it is.
        assert_eq!((files, made.files), (6, 6));
        for swing in ["wa31xxx1.ogg", "wa32xxx1.ogg"] {
            assert_eq!(std::fs::read(folder.join(swing)).unwrap(), ogg);
        }
        // The same again, to the byte.
        let before = std::fs::read(folder.join("wad2xxx1.acm")).unwrap();
        build(&data, &out, None).unwrap();
        assert_eq!(std::fs::read(folder.join("wad2xxx1.acm")).unwrap(), before);
    }

    #[test]
    fn a_figure_cries_as_the_record_most_of_its_critters_have() {
        use fnv_esm::{Creature, FormId, Npc, records::ActorBase};

        let tmp = tempfile::tempdir().unwrap();
        let (data, out) = (tmp.path().join("Data"), tmp.path().join("out"));
        std::fs::create_dir_all(&data).unwrap();
        let mut plugin = PluginBuilder::new();
        plugin.master_file(true).version(1.34);
        let text =
            |sig: &[u8; 4], value: &str| RawSubrecord::new(sig, format!("{value}\0").into_bytes());
        for (id, name, file) in [
            (0x900u32, "BeastHit", "fx\\npc\\beast\\hit\\"),
            (0x901, "BeastDeath", "fx\\npc\\beast\\death.wav"),
            (0x902, "BeastGone", "fx\\npc\\beast\\gone.wav"),
            (0x903, "BeastAttack", "fx\\npc\\beast\\attack.wav"),
            (0x904, "BeastIdle", "fx\\npc\\beast\\idle.wav"),
        ] {
            plugin.add_raw(RawRecord {
                sig: Sig::new(b"SOUN"),
                meta: RecordMeta::new(id),
                subrecords: vec![text(b"EDID", name), text(b"FNAM", file)],
            });
        }
        plugin.add_raw(RawRecord {
            sig: Sig::new(b"VTYP"),
            meta: RecordMeta::new(0x910),
            subrecords: vec![text(b"EDID", "MaleTest")],
        });
        let creature = |id: u32, name: &str, sounds: &[(u32, u32)], template: Option<u32>| {
            let mut unknown = Vec::new();
            for (kind, sound) in sounds {
                unknown.push(RawSubrecord::new(b"CSDT", kind.to_le_bytes().to_vec()));
                unknown.push(RawSubrecord::new(b"CSDI", sound.to_le_bytes().to_vec()));
            }
            Creature {
                common: Common {
                    editor_id: Some(name.to_owned()),
                    ..Common::new(id)
                },
                base: Some(ActorBase {
                    template_flags: if template.is_some() { 0x40 } else { 0 },
                    ..ActorBase::default()
                }),
                template: template.map(FormId),
                unknown,
                ..Creature::default()
            }
        };
        let all = [(4, 0x904), (6, 0x903), (7, 0x900), (8, 0x901)];
        plugin.add(creature(0xa00, "Beast", &all, None));
        // Its own sound is not asked: the template flag gives the Beast's.
        plugin.add(creature(0xa01, "Pup", &[(8, 0x903)], Some(0xa00)));
        plugin.add(creature(0xa02, "Mute", &[(7, 0x902)], None));
        plugin.add(Npc {
            common: Common {
                editor_id: Some("Man".to_owned()),
                ..Common::new(0xa03)
            },
            base: Some(ActorBase::default()),
            voice: Some(FormId(0x910)),
            ..Npc::default()
        });
        plugin.world(WorldSpec::new(World::new(0x810, "TestWorld")));
        std::fs::write(data.join("Test.esm"), plugin.build()).unwrap();

        let hits = [tone(400.0, 900), tone(500.0, 800)];
        let (death, attack) = (tone(200.0, 700), tone(600.0, 600));
        let idle = tone(800.0, 500);
        let hex = include_str!("../tests/fixtures/audio/tone-a-mono-22050.ogg.hex");
        let words = hex.lines().filter_map(|line| line.split_once(':'));
        let words = words.flat_map(|(_, bytes)| bytes.split_whitespace());
        let ogg: Vec<u8> = words.map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        let archive = fnv_bsa::fixture::BsaBuilder::new()
            .add("sound/fx/npc/beast/hit/a.wav", &wav(&hits[0]))
            .add("sound/fx/npc/beast/hit/b.wav", &wav(&hits[1]))
            .add("sound/fx/npc/beast/death.wav", &wav(&death))
            .add("sound/fx/npc/beast/attack.wav", &wav(&attack))
            .add("sound/fx/npc/beast/idle.wav", &wav(&idle))
            .build();
        std::fs::write(data.join("Test - Main.bsa"), archive).unwrap();
        let cry = "sound/voice/test.esm/maletest/generic_hit_00000001_1.ogg";
        let archive = fnv_bsa::fixture::BsaBuilder::new().add(cry, &ogg).build();
        std::fs::write(data.join("Test - Voices.bsa"), archive).unwrap();
        mir::extract(&mir::ExtractOptions {
            data_dir: data.clone(),
            plugins: vec!["Test.esm".to_owned()],
            out: out.join("mir"),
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

        // Four figures; the first is mostly the Beast's, once a Mute's.
        let layer = out.join("mods/mojave");
        std::fs::create_dir_all(layer.join("art/critters")).unwrap();
        std::fs::create_dir_all(layer.join("proto/critters")).unwrap();
        std::fs::write(
            layer.join("art/critters/critters.lst"),
            "mjaaaa,0\r\nmjaaab,0\r\nmjaaac,0\r\nmjaaad,0\r\n",
        )
        .unwrap();
        let mut placed = Vec::new();
        for (number, (figure, base)) in [
            (0u32, 0xa00u32),
            (0, 0xa00),
            (0, 0xa02),
            (1, 0xa01),
            (2, 0xa02),
            (3, 0xa03),
        ]
        .into_iter()
        .enumerate()
        {
            let number = number as u32 + 1;
            let mut proto = vec![0u8; 12];
            proto[8..12].copy_from_slice(&(0x0100_0000 | figure).to_be_bytes());
            std::fs::write(layer.join(format!("proto/critters/{number:08}.pro")), proto).unwrap();
            let base = FormKey::new("test.esm", base).to_string();
            placed.push(serde_json::json!({
                "pid": 0x0100_0000 | number, "base": base, "critter": true,
            }));
        }
        let placed = serde_json::json!({ "placed": placed }).to_string();
        std::fs::write(out.join("map-placements.json"), placed).unwrap();

        let made = build(&data, &out, None).unwrap();
        assert!(made.report.notes.is_empty(), "{:?}", made.report.notes);
        let names: Vec<(&str, Vec<&str>)> = made
            .report
            .figures
            .iter()
            .map(|f| {
                let sounds = f.sounds.keys().map(String::as_str).collect();
                (f.stem.as_str(), sounds)
            })
            .collect();
        let beast = ["aa", "ao", "ap", "aq", "ar", "za", "zb"];
        for (at, stem) in ["mjaaaa", "mjaaab"].into_iter().enumerate() {
            let expected: Vec<String> = beast.iter().map(|end| format!("{stem}{end}")).collect();
            assert_eq!(names[at].0, stem);
            assert_eq!(names[at].1, expected);
        }
        // A sound whose file is not there gets no file of its name.
        assert_eq!(names[2], ("mjaaac", Vec::new()));
        assert_eq!(
            names[3],
            ("mjaaad", vec!["mjaaadao", "mjaaadap"]),
            "a person with a hit cry and no death cry"
        );

        let folder = made.mod_dir.join("sound/sfx");
        let heard = |name: &str| -> Vec<i16> {
            let file = std::fs::read(folder.join(name)).expect(name);
            let decoded = vault_formats::acm::decode(&file).expect("the engine reads it");
            let pcm = decoded.pcm();
            let (pairs, _) = pcm.as_chunks::<2>();
            pairs.iter().map(|b| i16::from_le_bytes(*b)).collect()
        };
        let at = |sound: &[i16], gain: i64| -> Vec<i16> {
            sound
                .iter()
                .map(|s| ((i64::from(*s) * gain + (1 << 15)) >> 16) as i16)
                .collect()
        };
        let (cry_gain, idle_gain) = (made.report.cry_gain, made.report.idle_gain);
        assert_eq!(heard("mjaaaaao.acm"), at(&hits[0], cry_gain));
        assert_eq!(heard("mjaaaaap.acm"), at(&hits[1], cry_gain));
        assert_eq!(heard("mjaaaaza.acm"), at(&death, cry_gain));
        assert_eq!(heard("mjaaaazb.acm"), at(&death, cry_gain));
        assert_eq!(heard("mjaaaaaq.acm"), at(&attack, cry_gain));
        assert_eq!(heard("mjaaaaaa.acm"), at(&idle, idle_gain));
        // The template's creature cries the Beast's death, not its own.
        assert_eq!(heard("mjaaabza.acm"), at(&death, cry_gain));
        assert_eq!(std::fs::read(folder.join("mjaaadao.ogg")).unwrap(), ogg);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 16);
        assert_eq!(made.files, 16);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let inode = |name: &str| std::fs::metadata(folder.join(name)).unwrap().ino();
            assert_eq!(inode("mjaaaaza.acm"), inode("mjaaaazb.acm"));
            assert_eq!(inode("mjaaaaza.acm"), inode("mjaaabza.acm"));
            assert_eq!(inode("mjaaadao.ogg"), inode("mjaaadap.ogg"));
            assert_ne!(inode("mjaaaaao.acm"), inode("mjaaaaap.acm"));
            assert!(made.stored < made.bytes);
        }
        // Again over linked files: the same bytes.
        build(&data, &out, None).unwrap();
        assert_eq!(heard("mjaaaaap.acm"), at(&hits[1], cry_gain));
        assert_eq!(heard("mjaaabza.acm"), at(&death, cry_gain));
    }
}
