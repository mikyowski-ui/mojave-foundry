//! The function signature table (spec 5.2, 5.3, 5.9, 4.8): every function
//! the spec says is compiled, folded or dropped, with its arguments.
//!
//! Names are the public function list's; aliases are its short forms.
//! `index` is the public condition-function index, given only for the
//! functions a condition can use (spec 4.8 and the package conditions);
//! the script-only functions have none here, because nothing in Pass 2
//! needs their opcode.
//!
//! The parser asks this table how many arguments a call inside an
//! expression takes (spec 5.2); the resolver asks it what kind each
//! argument is; the report counts calls by [`Status`].

use std::collections::HashMap;
use std::sync::OnceLock;

/// What Pass 2 does with a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    /// Lowered to engine words (spec 5.9, 4.8).
    Compiled,
    /// Evaluated by the front end into a plain expression (`GetSelf` is
    /// the running object, `GetGlobalValue g` the global's variable).
    Folded,
    /// Known, and dropped with a report line (spec 5.3, 5.9's last row,
    /// the fallback functions of 4.8).
    Dropped,
}

impl Status {
    /// Lowercase name for the report.
    pub fn name(self) -> &'static str {
        match self {
            Self::Compiled => "compiled",
            Self::Folded => "folded",
            Self::Dropped => "dropped",
        }
    }
}

/// The kind of one argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arg {
    /// An integer.
    Int,
    /// A float.
    Float,
    /// A number of either kind.
    Number,
    /// A string literal.
    Str,
    /// A base form (item, actor base, message, note, package, faction,
    /// cell, ...).
    Form,
    /// A placed reference, `player`, or a `ref` variable.
    Ref,
    /// A quest.
    Quest,
    /// A `GLOB`.
    Global,
    /// An actor value name (`Health`, `Speech`).
    ActorValue,
    /// A variable name of another script (`GetQuestVariable q var`).
    Var,
    /// A bare word the function takes as is: an animation group, an axis
    /// (`X`, `Y`, `Z`), a sex (`Male`, `Female`), a game setting name.
    Keyword,
    /// Anything.
    Any,
}

/// One function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signature {
    /// The canonical name.
    pub name: &'static str,
    /// Other spellings.
    pub aliases: &'static [&'static str],
    /// The public condition-function index, for the condition functions.
    pub index: Option<u16>,
    /// The arguments, in order; the first `min` are required.
    pub args: &'static [Arg],
    /// How many arguments are required.
    pub min: u8,
    /// What Pass 2 does with it.
    pub status: Status,
}

impl Signature {
    /// The most arguments it takes.
    pub fn max(&self) -> usize {
        self.args.len()
    }

    const fn alias(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    const fn cond(mut self, index: u16) -> Self {
        self.index = Some(index);
        self
    }
}

const fn row(name: &'static str, args: &'static [Arg], min: u8, status: Status) -> Signature {
    Signature {
        name,
        aliases: &[],
        index: None,
        args,
        min,
        status,
    }
}

/// Compiled, all arguments required.
const fn c(name: &'static str, args: &'static [Arg]) -> Signature {
    row(name, args, args.len() as u8, Status::Compiled)
}

/// Compiled, the first `min` arguments required.
const fn co(name: &'static str, args: &'static [Arg], min: u8) -> Signature {
    row(name, args, min, Status::Compiled)
}

/// Folded, all arguments required.
const fn f(name: &'static str, args: &'static [Arg]) -> Signature {
    row(name, args, args.len() as u8, Status::Folded)
}

/// Dropped, the first `min` arguments required.
const fn d(name: &'static str, args: &'static [Arg], min: u8) -> Signature {
    row(name, args, min, Status::Dropped)
}

use Arg::{ActorValue as Av, Any, Float, Form, Global, Int, Keyword, Number, Quest, Ref, Str, Var};

const NINE: &[Arg] = &[Any, Any, Any, Any, Any, Any, Any, Any, Any];
const SHOW_MESSAGE: &[Arg] = &[Form, Any, Any, Any, Any, Any, Any, Any, Any, Any];
const MESSAGE_BOX: &[Arg] = &[Str, Any, Any, Any, Any, Any, Any, Any, Any, Any];
const CONTROLS: &[Arg] = &[Int, Int, Int, Int, Int, Int, Int];

/// The table. Order is irrelevant to lookups; it is grouped by the spec's
/// sections for reading.
pub static TABLE: &[Signature] = &[
    // ---- spec 5.9: quests
    c("SetStage", &[Quest, Int]),
    c("GetStage", &[Quest]).cond(58),
    c("GetStageDone", &[Quest, Int]).cond(59),
    c("StartQuest", &[Quest]),
    c("StopQuest", &[Quest]),
    c("GetQuestRunning", &[Quest]).alias(&["GetQR"]).cond(56),
    co("SetObjectiveDisplayed", &[Quest, Int, Int], 2),
    co("SetObjectiveCompleted", &[Quest, Int, Int], 2),
    c("GetObjectiveDisplayed", &[Quest, Int]).cond(421),
    c("GetObjectiveCompleted", &[Quest, Int]).cond(420),
    // ---- world state
    co("Enable", &[Int], 0),
    co("Disable", &[Int], 0),
    c("GetDisabled", &[]).cond(35),
    // A permanent `Disable` (`crate::package_bus`).
    c("MarkForDelete", &[]),
    // ---- items and notes
    co("AddItem", &[Form, Int, Int], 2),
    co("RemoveItem", &[Form, Int, Int], 2),
    c("GetItemCount", &[Form]).cond(47),
    co("RemoveAllItems", &[Ref, Int], 0),
    c("AddNote", &[Form]),
    c("GetHasNote", &[Form]).cond(382),
    c("RemoveNote", &[Form]),
    // ---- form lists and leveled lists (`crate::list_injection`)
    c("AddFormToFormList", &[Form, Form]),
    co("AddItemToLeveledList", &[Form, Form, Int, Int, Float], 3),
    // ---- messages
    co("ShowMessage", SHOW_MESSAGE, 1),
    c("GetButtonPressed", &[]),
    // ---- movement, death, AI
    co("MoveTo", &[Ref, Float, Float, Float], 1),
    // `MoveTo` of a marker; the fade is not shown.
    co("MoveToMarker", &[Ref, Float, Float, Float], 1),
    co("MoveToMarkerWithFade", &[Ref, Float, Float, Float], 1).alias(&["MoveToFade"]),
    co("Kill", &[Ref, Int, Int], 0).alias(&["KillActor"]),
    c("GetDead", &[]).cond(46),
    // Inside an `OnDeath` block only (`codegen::deaths`).
    c("IsKiller", &[Ref]),
    c("GetDeadCount", &[Form]).cond(84),
    c("EvaluatePackage", &[]).alias(&["EVP"]),
    c("AddScriptPackage", &[Form]),
    co("RemoveScriptPackage", &[Form], 0),
    c("ResetAI", &[]),
    c("GetCurrentAIPackage", &[]),
    co("StartCombat", &[Ref], 0),
    co("SendAssaultAlarm", &[Ref, Form], 0),
    co("ForceFlee", &[Ref], 0),
    c("IsWeaponOut", &[]),
    c("GetWeaponAnimType", &[]),
    c("IsWeaponInList", &[Form]),
    c("SetPCEnemyOfFaction", &[Form, Int]),
    co("StopCombatAlarmOnActor", &[], 0).alias(&["SCAOnActor"]),
    c("GetFactionRelation", &[Ref]),
    // The inactive state of a critter program (spec 5.9 lists it as
    // unsupported; `crate::actor_state` and `codegen` lower it as "stands
    // still and does nothing until woken": the engine has no script word
    // that knocks a critter out).
    c("SetUnconscious", &[Int]),
    // ---- actor values
    c("SetActorValue", &[Av, Number]).alias(&["SetAV"]),
    c("ModActorValue", &[Av, Number]).alias(&["ModAV"]),
    c("RestoreActorValue", &[Av, Number]).alias(&["RestoreAV"]),
    c("ResetHealth", &[]),
    c("GetActorValue", &[Av]).alias(&["GetAV"]).cond(14),
    c("GetBaseActorValue", &[Av])
        .alias(&["GetBaseAV"])
        .cond(277),
    c("GetPermanentActorValue", &[Av]).cond(495),
    // ---- rewards, barter, locks, doors
    c("RewardXP", &[Int]),
    c("RewardKarma", &[Int]),
    co("ShowBarterMenu", &[Int], 0),
    // Character creation's menus: each opens the engine's character
    // editor (contracts 11.20).
    c("GetPlayerName", &[]),
    c("ShowRaceMenu", &[]),
    // The sex to be (none: the other one), then whether the face starts
    // afresh, which has no counterpart (contracts 14.150).
    co("SexChange", &[Keyword, Int], 0),
    co("ShowLoveTesterMenuParams", &[Number], 0),
    co("SetTagSkills", &[Int, Int], 0),
    c("ShowTraitMenu", &[]),
    c("ShowTraitSelectMenu", &[]),
    // Fallout 3's S.P.E.C.I.A.L. book (the source passes a number).
    co("ShowSPECIALBookMenu", &[Int], 0).alias(&["ssbmp"]),
    co("Lock", &[Int, Int], 0),
    co("Unlock", &[Int], 0),
    c("GetLocked", &[]).cond(5),
    c("SetOpenState", &[Int]),
    co("Activate", &[Ref, Int], 0),
    // ---- time and chance
    c("GetSecondsPassed", &[]).cond(12),
    c("GetCurrentTime", &[]).cond(18),
    c("GetRandomPercent", &[]).cond(77),
    // ---- actors
    co("PlaceLeveledActorAtMe", &[Form, Int], 1),
    c("AddToFaction", &[Form, Int]),
    c("RemoveFromFaction", &[Form]),
    c("SetFactionRank", &[Form, Int]),
    co("DisablePlayerControls", CONTROLS, 0),
    co("EnablePlayerControls", CONTROLS, 0),
    co("Say", &[Form, Int, Ref, Int], 1),
    co("SayTo", &[Ref, Form, Int, Int], 2),
    co("PlayBink", &[Str, Int, Int, Int], 1),
    c("ExitGame", &[]),
    d("SwapTexture", &[Ref, Str, Str], 3),
    // ---- dialogue state (spec 4.5)
    c("AddTopic", &[Form]),
    // ---- spec 4.8: condition functions with a runtime lowering
    c("GetIsID", &[Form]).cond(72),
    c("GetInCell", &[Form]).cond(67),
    c("GetTalkedToPC", &[]).cond(50),
    c("GetPCIsSex", &[Keyword]).cond(131),
    c("GetScriptVariable", &[Ref, Var]).cond(53),
    c("GetIsSex", &[Keyword]).cond(70),
    c("GetEquipped", &[Form]).cond(182),
    c("GetInFaction", &[Form]).cond(71),
    c("GetIsCurrentPackage", &[Form]).cond(161),
    c("GetHealthPercentage", &[]).cond(431),
    c("GetDistance", &[Ref]).cond(1),
    c("IsInInterior", &[]).cond(300),
    c("IsInCombat", &[]).cond(289),
    c("GetInWorldspace", &[Form]).cond(310),
    c("GetInSameCell", &[Ref]).cond(32),
    c("GetIsReference", &[Ref]).cond(136),
    c("GetDetected", &[Ref]).cond(45),
    c("GetLOS", &[Ref]).cond(27),
    // Static on the speaker (spec 4.2); at run time a comparison of the
    // base record's fields, which the dialogue compiler folds.
    c("GetIsVoiceType", &[Form]).cond(427),
    c("GetIsRace", &[Form]).cond(69),
    c("GetIsClass", &[Form]).cond(68),
    c("GetIsCreature", &[]).cond(64),
    // ---- runtime state (`crate::runtime_state`): quests, reputations,
    // factions, perks, map markers, spawns, object state. The indices are
    // the public condition-function list's, each checked against how the
    // games' own compiled scripts and conditions use it (contracts 11.11).
    c("GetQuestCompleted", &[Quest]).alias(&["GetQC"]).cond(546),
    c("CompleteQuest", &[Quest]),
    c("CompleteAllObjectives", &[Quest]),
    c("GetReputation", &[Form, Int]).cond(573),
    c("GetReputationPct", &[Form, Int]).cond(574),
    c("GetReputationThreshold", &[Form, Int]).cond(575),
    c("AddReputation", &[Form, Int, Number]),
    c("AddReputationExact", &[Form, Int, Number]),
    c("RemoveReputation", &[Form, Int, Number]),
    c("RemoveReputationExact", &[Form, Int, Number]),
    c("SetReputation", &[Form, Int, Number]),
    c("GetFactionRank", &[Form]).cond(73),
    c("GetLevel", &[]).cond(80),
    c("GetOpenState", &[]).cond(157),
    c("GetInCellParam", &[Form, Any]).cond(230),
    co("PlaceAtMe", &[Form, Int, Int, Int], 1),
    c("RemoveAllTypedItems", &[Ref, Int, Int, Int]),
    c("FireWeapon", &[Form]),
    co("EquipItem", &[Form, Int, Int], 1),
    co("UnequipItem", &[Form, Int, Int], 1),
    co("AddItemHealthPercent", &[Form, Int, Float, Int], 3),
    // No crime system in Fallout 2: dropped with a report line.
    d("IgnoreCrime", &[Int], 0),
    // Named condition functions with a documented fixed value: nothing
    // in Fallout 2 holds what they read (contracts 11.11).
    // By the region's areas and the cells' grid (`codegen::places`).
    c("PlayerInRegion", &[Form])
        .alias(&["IsPlayerInRegion"])
        .cond(612),
    // A script never runs while the player is on his way between two
    // places: 0.
    c("IsPlayerMovingIntoNewSpace", &[]),
    // The player's race is that of his own base record.
    c("GetPCIsRace", &[Form]),
    d("IsChild", &[], 0).cond(365),
    // Things that break (`crate::destruction`).
    c("GetDestructionStage", &[]).alias(&["GDS"]).cond(471),
    c("GetDestroyed", &[]).cond(203),
    c("SetDestroyed", &[Int]),
    c("DamageObject", &[Number]).alias(&["DO"]),
    // A scripted shot (`crate::shooting`): weapon, from where, at
    // whom, bursts, hold fire when blocked, crouch, always hit, no damage.
    co("UseWeapon", &[Form, Ref, Ref, Int, Int, Int, Int, Int], 3),
    d("GetCasinoWinningStage", &[Form], 1).cond(610),
    d("GetFriendHit", &[Ref], 0).cond(288),
    c("GetSitting", &[]).cond(159),
    c("IsCurrentFurnitureRef", &[Ref]),
    d("GetIsCreatureType", &[Int], 1).cond(438),
    d("GetTrespassWarningLevel", &[], 0).cond(144),
    d("IsActorTalkingThroughActivator", &[], 0).cond(430),
    c("GetUnconscious", &[]).cond(242),
    // The magnitude (14.151) and the player's tag skills (14.152).
    c("IsPlayerTagSkill", &[Av]),
    c("SetPlayerTagSkill", &[Av, Int]),
    c("abs", &[Number]),
    // ---- folded by the front end
    f("GetSelf", &[]).alias(&["This"]),
    f("GetActionRef", &[]),
    f("IsActionRef", &[Ref]),
    f("GetLinkedRef", &[]),
    f("GetGlobalValue", &[Global]).cond(74),
    f("GetQuestVariable", &[Quest, Var]).cond(79),
    // ---- spec 4.8: condition functions with a fallback value
    d("GetInZone", &[Form], 1).cond(446),
    c("GetOffersServicesNow", &[]).cond(255),
    co("HasPerk", &[Form, Int], 1).cond(449),
    c("GetMapMarkerVisible", &[]).cond(492),
    d("GetDisposition", &[Ref], 1).cond(76),
    c("Exists", &[Form]).cond(415),
    d("HasFriendDisposition", &[], 0).cond(403),
    d("IsCombatTarget", &[Ref], 0).cond(515),
    d("GetSleeping", &[], 0).cond(49),
    d("WhichServiceMenu", &[], 0).cond(323),
    d("IsRaining", &[], 0).cond(62),
    // ---- spec 5.9's unsupported row, and 5.9 "dropped until the audio
    // brief"
    d("PlaySound", &[Form, Int], 1),
    d("PlaySound3D", &[Form], 1),
    co("AddPerk", &[Form, Int], 1),
    c("RemovePerk", &[Form]),
    d("AddSpell", &[Form], 1),
    d("RemoveSpell", &[Form], 1),
    d("AddAchievement", &[Int], 1),
    d("ApplyImageSpaceModifier", &[Form, Float], 1).alias(&["IMod"]),
    d("RemoveImageSpaceModifier", &[Form], 1).alias(&["RIMod"]),
    d("SetCellImageSpace", &[Form, Form], 2),
    d("SetEssential", &[Form, Int], 2),
    d("SetOwnership", &[Form], 0),
    d("ModPCMiscStat", &[Any, Int], 2),
    d("PlayIdle", &[Form], 1),
    c("SetPlayerTeammate", &[Int]),
    c("GetPlayerTeammate", &[]).cond(454),
    co("EnableFastTravel", &[Int, Int, Int], 1),
    d("SetCombatStyle", &[Form], 1),
    co("ShowMap", &[Form, Int], 1),
    d("MatchRace", &[Ref], 1),
    d("MatchFaceGeometry", &[Ref, Int], 1),
    // ---- known and not in spec 5.9: dropped with a report line
    c("DamageActorValue", &[Av, Number]).alias(&["DamageAV"]),
    d("ForceActorValue", &[Av, Number], 2).alias(&["ForceAV"]),
    d("ModPCSkill", &[Av, Number], 2),
    co("StopCombat", &[Ref], 0),
    d("PushActorAway", &[Ref, Number], 2),
    d("PlayGroup", &[Keyword, Int], 1),
    d("IsAnimPlaying", &[Keyword], 0),
    d("GetGameSetting", &[Keyword], 1).alias(&["GetGS"]),
    d("GetPos", &[Keyword], 1),
    d("SetPos", &[Keyword, Float], 2),
    d("GetAngle", &[Keyword], 1),
    d("SetAngle", &[Keyword, Float], 2),
    d("GetStartingPos", &[Keyword], 1),
    d("GetStartingAngle", &[Keyword], 1),
    co("StartConversation", &[Ref, Form, Ref, Ref, Int, Int], 1),
    co("SetTalkingActivatorActor", &[Ref], 0),
    d("MessageBox", MESSAGE_BOX, 1),
    // Holds a patrolling actor at its point (`crate::actor_state`); no
    // effect on any other.
    c("SetRestrained", &[Int]),
    d("SetGhost", &[Int], 1),
    d("SetAlert", &[Int], 1),
    co("SetAlly", &[Form, Form, Int, Int], 2),
    co("SetEnemy", &[Form, Form, Int, Int], 2),
    d("CastImmediateOnSelf", &[Form], 1).alias(&["CIOS"]),
    d("Dispel", &[Form], 1),
    d("Resurrect", &[Int], 0),
    d("MenuMode", &[Int], 0).cond(36),
    d("PrintC", NINE, 0).alias(&["PrintToConsole"]),
];

/// Every name and alias, lowercase, to its row.
fn names() -> &'static HashMap<String, &'static Signature> {
    static NAMES: OnceLock<HashMap<String, &'static Signature>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut map = HashMap::new();
        for sig in TABLE {
            map.insert(sig.name.to_ascii_lowercase(), sig);
            for alias in sig.aliases {
                map.insert(alias.to_ascii_lowercase(), sig);
            }
        }
        map
    })
}

/// The row of a function, by name or alias (case does not matter).
pub fn lookup(name: &str) -> Option<&'static Signature> {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        names().get(&name.to_ascii_lowercase()).copied()
    } else {
        names().get(name).copied()
    }
}

/// The row of a condition function, by its index.
pub fn by_index(index: u16) -> Option<&'static Signature> {
    static INDEX: OnceLock<HashMap<u16, &'static Signature>> = OnceLock::new();
    INDEX
        .get_or_init(|| {
            TABLE
                .iter()
                .filter_map(|sig| sig.index.map(|i| (i, sig)))
                .collect()
        })
        .get(&index)
        .copied()
}

/// How many rows have each status.
pub fn status_counts() -> [(Status, usize); 3] {
    let count = |s: Status| TABLE.iter().filter(|sig| sig.status == s).count();
    [
        (Status::Compiled, count(Status::Compiled)),
        (Status::Folded, count(Status::Folded)),
        (Status::Dropped, count(Status::Dropped)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_aliases_and_indices_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for sig in TABLE {
            assert!(seen.insert(sig.name.to_ascii_lowercase()), "{}", sig.name);
            for alias in sig.aliases {
                assert!(seen.insert(alias.to_ascii_lowercase()), "{alias}");
            }
            assert!(usize::from(sig.min) <= sig.max(), "{}", sig.name);
        }
        let mut indices = std::collections::HashSet::new();
        for sig in TABLE.iter().filter_map(|s| s.index) {
            assert!(indices.insert(sig), "index {sig}");
        }
    }

    #[test]
    fn lookups_ignore_case_and_take_aliases() {
        assert_eq!(lookup("setav").map(|s| s.name), Some("SetActorValue"));
        assert_eq!(lookup("GETSTAGE").map(|s| s.name), Some("GetStage"));
        assert_eq!(lookup("evp").map(|s| s.status), Some(Status::Compiled));
        assert_eq!(by_index(72).map(|s| s.name), Some("GetIsID"));
        assert_eq!(lookup("NoSuchFunction"), None);
        let counts = status_counts();
        assert_eq!(counts.iter().map(|(_, n)| n).sum::<usize>(), TABLE.len());
    }
}
