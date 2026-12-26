//! The per-game world file (`slices/world/<game>.toml`): every name the
//! partitioner must be told (the main worldspace, the test worldspaces it
//! skips, where the game starts and what is known then, the per-area
//! overrides), and the keys of the layer file it writes. The rules
//! themselves are in `partition` and read only measurable data.
//!
//! ```toml
//! name = "fo3-world"                  # the layer's name
//! game = "fo3"                        # fo3 or fnv
//! plugins = ["Fallout3.esm"]          # the base master(s): what `masters = "base"` loads
//! dlc_plugins = ["Anchorage.esm"]     # the DLC, in load order, after `plugins`
//! masters = "base"                    # base (default) or all; MF_MASTERS overrides it
//! main_worldspace = "Wasteland"       # the world map's worldspace
//! skip_worldspaces = ["TestQA*"]      # editor id globs (`*`, `?`), case folded
//! skip_interiors = []                 # interior editor id globs
//! start = "Vault101Marker"            # area filter: where the new game starts
//! start_known = ["Vault101Marker"]    # area filters known at a new game
//! city_spacing = "off"                # off, small_to_medium or large (`spacing`)
//!
//! [classify]                          # the hub or open measure's thresholds
//! hub_min_covered_share = 0.08
//! hub_min_interiors = 8
//!
//! [layer]                             # top-level keys of the written layer file
//! presence_copies = true
//! sim = true
//!
//! [all_maps]                          # slice keys over every map
//! loot = true
//!
//! [[override]]                        # an area the data alone does not settle
//! area = "MegatonMapMarkerREF"        # area filter (below)
//! layer = "../fo3/megaton-hub.layer.toml"   # its maps, stems and dials from a hand-tuned layer
//! kind = "hub"                        # hub, open
//! name = "Megaton"                    # the area's name in city.txt
//!
//! [sim_options]                       # the written layer's [sim_options]
//! team_factions = []
//! ```
//!
//! **Load order.** `masters = "base"` loads `plugins` alone. `masters =
//! "all"` loads `plugins`, then every `dlc_plugins` entry the install
//! holds, in that order; a DLC the install lacks, or whose own masters are
//! not loaded before it, is left out and named in the report, and so is an
//! installed master the list does not name. The environment variable
//! `MF_MASTERS` (`base` or `all`) overrides `masters` for one run
//! (`rebuild-worlds.sh`'s `MASTERS=all`). The install keeps no load order
//! file of its own; `dlc_plugins` is the release order.
//!
//! An **area filter** is matched against an area's name, its markers'
//! editor ids and form keys, and its worldspace's editor id, case folded,
//! with `*` and `?` as wildcards.

use serde::{Deserialize, Serialize};

/// Thresholds of the hub or open measure (`partition`, "Kind").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Classify {
    /// The least share of the area's walkable navmesh samples that lie
    /// under another walk level for a hub.
    pub hub_min_covered_share: f64,
    /// The least number of interior cells whose door stands in the area's
    /// exterior window for a hub.
    pub hub_min_interiors: usize,
    /// The vertical gap, source units, between two walk levels at one
    /// sample point.
    pub level_gap: f32,
    /// The sample spacing, source units.
    pub sample_spacing: f32,
}

impl Default for Classify {
    fn default() -> Self {
        Self {
            hub_min_covered_share: 0.08,
            hub_min_interiors: 8,
            level_gap: 160.0,
            sample_spacing: 64.0,
        }
    }
}

/// The kind of an area (`partition`, "Kind").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Town map first: every free interior an entrance.
    Hub,
    /// An open exterior map with door-linked interiors.
    Open,
    /// No exterior map: interiors only.
    Interior,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Hub => "hub",
            Kind::Open => "open",
            Kind::Interior => "interior",
        }
    }
}

/// Which masters a world build loads (module notes, "Load order").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Masters {
    /// `plugins` alone.
    #[default]
    Base,
    /// `plugins`, then every installed `dlc_plugins` entry.
    All,
}

impl Masters {
    /// The name the world file and `MF_MASTERS` use.
    pub fn name(self) -> &'static str {
        match self {
            Masters::Base => "base",
            Masters::All => "all",
        }
    }

    /// Reads `base` or `all`, case folded.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "base" => Ok(Masters::Base),
            "all" => Ok(Masters::All),
            other => Err(format!("masters {other:?} is neither base nor all")),
        }
    }
}

/// The room the world map's areas are given (`super::spacing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitySpacing {
    /// Each at its place on the source's map, circles as large as that
    /// allows.
    #[default]
    Off,
    /// Areas with a Small circle move as far as a Medium one needs.
    SmallToMedium,
    /// Areas move until every circle is Large.
    Large,
}

impl CitySpacing {
    /// The name the world file uses.
    pub fn name(self) -> &'static str {
        match self {
            CitySpacing::Off => "off",
            CitySpacing::SmallToMedium => "small_to_medium",
            CitySpacing::Large => "large",
        }
    }
}

/// The environment variable that overrides a world file's `masters` for
/// one run.
pub const MASTERS_ENV: &str = "MF_MASTERS";

/// One `[[override]]` entry.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    /// The area filter.
    pub area: String,
    /// A layer file (relative to the world file) whose maps the area
    /// takes: its exteriors' windows and keys, its interiors and stems, its
    /// `[readability]`, `[all_maps]` and `[sim_options]` team factions.
    #[serde(default)]
    pub layer: Option<String>,
    #[serde(default)]
    pub kind: Option<Kind>,
    #[serde(default)]
    pub name: Option<String>,
    /// Points of its worldspace (source units) the area's window must hold,
    /// clear of its edges by the marker margin: ground a story road needs
    /// that lies past the window's own edge. The window moves by the least
    /// that takes them, before any window is placed; its marker stays
    /// inside.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hold: Vec<[f32; 2]>,
}

/// The world file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldConfig {
    pub name: String,
    pub game: String,
    pub plugins: Vec<String>,
    /// The DLC masters, in load order, that `masters = "all"` loads after
    /// `plugins` (those the install holds).
    #[serde(default)]
    pub dlc_plugins: Vec<String>,
    /// Which masters a build loads; `MF_MASTERS` overrides it.
    #[serde(default)]
    pub masters: Masters,
    pub main_worldspace: String,
    #[serde(default)]
    pub skip_worldspaces: Vec<String>,
    #[serde(default)]
    pub skip_interiors: Vec<String>,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub start_known: Vec<String>,
    /// The most exterior maps a worldspace without a map marker gets
    /// (each over the quest content no earlier one covers). Default 4.
    #[serde(default = "four")]
    pub max_windows_per_worldspace: usize,
    /// A quest window (an exterior map over content no marker window
    /// holds, joining the nearest area) needs at least this many doors,
    /// quest references and unique named people in its window; 0 makes
    /// none. Default 4.
    #[serde(default = "four")]
    pub quest_window_min_points: usize,
    /// A quest window is also made where its window holds at least this
    /// many quest anchors no window holds (references a quest's own
    /// stages, objectives, script, dialogue or packages name,
    /// `facts::quest_anchors`), after the windows of
    /// `quest_window_min_points`; 0 makes none. Default 1: no reference a
    /// quest itself names is left outside every window while windows
    /// remain.
    #[serde(default = "one")]
    pub quest_anchor_min_points: usize,
    /// Discovery: arriving on an exterior map makes its own areas and every
    /// area within this many source units of the map's area on the world
    /// known (the program `world::DISCOVERY_SCRIPT`), as walking the
    /// source's world reveals the markers near it. 0 makes only the map's
    /// own areas known. Default 16384 (four cells).
    #[serde(default = "discovery_default")]
    pub discovery_radius: f32,
    /// The most quest windows of the world (both kinds). Default 96.
    #[serde(default = "ninety_six")]
    pub max_quest_windows: usize,
    /// Whether crowded areas are moved apart on the world map for larger
    /// circles. Default off.
    #[serde(default)]
    pub city_spacing: CitySpacing,
    #[serde(default)]
    pub classify: Classify,
    /// Top-level keys of the written layer file (`presence_copies`, `sim`,
    /// `close_unreached`).
    #[serde(default)]
    pub layer: toml::Table,
    #[serde(default)]
    pub all_maps: toml::Table,
    #[serde(default, rename = "override")]
    pub overrides: Vec<Override>,
    #[serde(default)]
    pub sim_options: Option<toml::Table>,
}

fn four() -> usize {
    4
}

fn discovery_default() -> f32 {
    16_384.0
}

fn one() -> usize {
    1
}

fn ninety_six() -> usize {
    96
}

impl WorldConfig {
    /// Parses a world file.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.name.is_empty()
            || !config
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("name must be letters, digits, '-' or '_'".to_owned());
        }
        if !matches!(config.game.as_str(), "fo3" | "fnv") {
            return Err(format!("game {:?} is neither fo3 nor fnv", config.game));
        }
        if config.plugins.is_empty() {
            return Err("plugins is empty".to_owned());
        }
        for dlc in &config.dlc_plugins {
            if config.plugins.iter().any(|p| p.eq_ignore_ascii_case(dlc)) {
                return Err(format!("dlc_plugins names {dlc}, which plugins loads"));
            }
        }
        if config.main_worldspace.trim().is_empty() {
            return Err("main_worldspace is empty".to_owned());
        }
        for over in &config.overrides {
            if over.hold.iter().flatten().any(|v| !v.is_finite()) {
                return Err(format!("override {}: hold is not a number", over.area));
            }
            if over.layer.is_some() && !over.hold.is_empty() {
                return Err(format!(
                    "override {}: hold moves a computed window; the windows of layer {} are fixed",
                    over.area,
                    over.layer.as_deref().unwrap_or_default()
                ));
            }
        }
        for key in config.layer.keys() {
            if !["presence_copies", "sim", "close_unreached"].contains(&key.as_str()) {
                return Err(format!(
                    "[layer] key {key:?} is not one of presence_copies, sim, close_unreached"
                ));
            }
        }
        Ok(config)
    }

    /// Whether a worldspace (editor id) is a skipped test space.
    pub fn skips_world(&self, editor_id: &str) -> bool {
        self.skip_worldspaces.iter().any(|g| glob(g, editor_id))
    }

    /// Whether an interior (editor id) is skipped.
    pub fn skips_interior(&self, editor_id: Option<&str>) -> bool {
        editor_id.is_some_and(|e| self.skip_interiors.iter().any(|g| glob(g, e)))
    }
}

/// `text` against `pattern`, case folded: `*` any run, `?` one character.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let t: Vec<char> = text.to_ascii_lowercase().chars().collect();
    // Iterative matcher with one backtrack point per star.
    let (mut i, mut j) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_case_folded() {
        assert!(glob("TestQA*", "testqahl"));
        assert!(glob("*World", "MegatonWorld"));
        assert!(glob("DC?orld*", "DCworld09"));
        assert!(!glob("TestQA*", "Wasteland"));
        assert!(glob("abc", "ABC"));
        assert!(!glob("abc", "abcd"));
        assert!(glob("*", ""));
    }

    #[test]
    fn the_world_file_is_checked() {
        let ok = "name = \"w\"\ngame = \"fo3\"\nplugins = [\"A.esm\"]\nmain_worldspace = \"W\"\n";
        let c = WorldConfig::from_toml(ok).unwrap();
        assert_eq!(c.max_windows_per_worldspace, 4);
        assert!(WorldConfig::from_toml(&ok.replace("fo3", "fo4")).is_err());
        assert!(WorldConfig::from_toml(&format!("{ok}bogus = 1\n")).is_err());
        assert!(WorldConfig::from_toml(&format!("{ok}[layer]\nhub = true\n")).is_err());
        assert_eq!(c.masters, Masters::Base);
        assert!(c.dlc_plugins.is_empty());
        assert_eq!(c.city_spacing, CitySpacing::Off);
        for want in [
            CitySpacing::Off,
            CitySpacing::SmallToMedium,
            CitySpacing::Large,
        ] {
            let text = format!("{ok}city_spacing = \"{}\"\n", want.name());
            assert_eq!(WorldConfig::from_toml(&text).unwrap().city_spacing, want);
        }
        assert!(WorldConfig::from_toml(&format!("{ok}city_spacing = \"wide\"\n")).is_err());
    }

    #[test]
    fn the_load_order_keys_are_read_and_checked() {
        let ok =
            "name = \"w\"\ngame = \"fnv\"\nplugins = [\"Base.esm\"]\nmain_worldspace = \"W\"\n";
        let c = WorldConfig::from_toml(&format!(
            "{ok}dlc_plugins = [\"A.esm\", \"B.esm\"]\nmasters = \"all\"\n"
        ))
        .unwrap();
        assert_eq!(c.masters, Masters::All);
        assert_eq!(c.dlc_plugins, ["A.esm", "B.esm"]);
        assert!(WorldConfig::from_toml(&format!("{ok}masters = \"some\"\n")).is_err());
        assert!(WorldConfig::from_toml(&format!("{ok}dlc_plugins = [\"base.ESM\"]\n")).is_err());
        assert_eq!(Masters::parse(" ALL "), Ok(Masters::All));
        assert_eq!(Masters::parse("base"), Ok(Masters::Base));
        assert!(Masters::parse("").is_err());
    }
}
