//! The condition function table of spec 4.8, with the package-condition
//! additions of the same section, the speaker terms of 4.2 and the
//! threshold reads of 4.7. One row per function index; the lowering says
//! what [`super::lower`] makes of a term.

use std::collections::HashMap;
use std::sync::OnceLock;

/// How a condition function lowers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lowering {
    /// A runtime call of the signature table's function (spec 4.8's
    /// engine column is task T8's).
    Runtime,
    /// Folded at build time on the subject when the facts are known
    /// (spec 4.2, [`super::fold`]); a runtime call otherwise.
    Static,
    /// A variable read: `GetGlobalValue`, `GetQuestVariable`,
    /// `GetScriptVariable`.
    Variable,
    /// An actor value read (spec 4.7): a runtime call for the values with
    /// an engine read, 100 for the body-part conditions, else a reported
    /// fallback of 0.
    ActorValue,
    /// `IsInList`: whether the run-on's base is a member of a form list,
    /// written as one `GetIsID` term per member (nested lists flattened),
    /// so that the subject's terms fold like any speaker term (spec 4.2)
    /// and the others are base compares at run time.
    FormList,
    /// Not evaluable: the term takes `value`.
    Fallback {
        /// The value the function is taken to return.
        value: f32,
        /// Whether the report lists it as a loss.
        report: bool,
    },
}

/// One row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CondFunction {
    /// The function index.
    pub index: u16,
    /// The public name, or `"(index n)"`.
    pub name: &'static str,
    /// How it lowers.
    pub lowering: Lowering,
}

const fn row(index: u16, name: &'static str, lowering: Lowering) -> CondFunction {
    CondFunction {
        index,
        name,
        lowering,
    }
}

const fn fallback(index: u16, name: &'static str, value: f32, report: bool) -> CondFunction {
    row(index, name, Lowering::Fallback { value, report })
}

use Lowering::{ActorValue, FormList, Runtime, Static, Variable};

/// The table, in the order of spec 4.8 (by count in the slice), then the
/// package additions, the speaker terms and the threshold reads.
pub static TABLE: &[CondFunction] = &[
    row(72, "GetIsID", Static),
    row(79, "GetQuestVariable", Variable),
    row(58, "GetStage", Runtime),
    row(14, "GetActorValue", ActorValue),
    row(47, "GetItemCount", Runtime),
    row(67, "GetInCell", Runtime),
    row(50, "GetTalkedToPC", Runtime),
    row(59, "GetStageDone", Runtime),
    row(131, "GetPCIsSex", Runtime),
    row(53, "GetScriptVariable", Variable),
    row(70, "GetIsSex", Static),
    row(182, "GetEquipped", Runtime),
    row(74, "GetGlobalValue", Variable),
    row(71, "GetInFaction", Static),
    row(161, "GetIsCurrentPackage", Runtime),
    row(431, "GetHealthPercentage", Runtime),
    row(1, "GetDistance", Runtime),
    row(35, "GetDisabled", Runtime),
    fallback(446, "GetInZone", 0.0, true),
    row(300, "IsInInterior", Static),
    row(84, "GetDeadCount", Runtime),
    fallback(117, "(index 117)", 0.0, true),
    row(255, "GetOffersServicesNow", Runtime),
    row(449, "HasPerk", Runtime),
    row(492, "GetMapMarkerVisible", Runtime),
    row(56, "GetQuestRunning", Runtime),
    row(289, "IsInCombat", Runtime),
    row(46, "GetDead", Runtime),
    // Contracts 14.208: in two trade lines of the followers.
    row(454, "GetPlayerTeammate", Runtime),
    fallback(76, "GetDisposition", 50.0, false),
    // Every condition term of the plugins names no reference: kept at 1.
    fallback(415, "Exists", 1.0, false),
    fallback(403, "HasFriendDisposition", 1.0, false),
    row(18, "GetCurrentTime", Runtime),
    row(77, "GetRandomPercent", Runtime),
    row(382, "GetHasNote", Runtime),
    fallback(515, "IsCombatTarget", 0.0, true),
    fallback(49, "GetSleeping", 0.0, true),
    fallback(323, "WhichServiceMenu", 0.0, true),
    // Package conditions (spec 4.8, last paragraph).
    fallback(62, "IsRaining", 0.0, true),
    row(310, "GetInWorldspace", Runtime),
    row(32, "GetInSameCell", Runtime),
    row(136, "GetIsReference", Static),
    row(45, "GetDetected", Runtime),
    // Speaker terms (spec 4.2).
    row(427, "GetIsVoiceType", Static),
    row(69, "GetIsRace", Static),
    row(68, "GetIsClass", Static),
    row(64, "GetIsCreature", Static),
    row(372, "IsInList", FormList),
    // Threshold reads (spec 4.7).
    row(277, "GetBaseActorValue", ActorValue),
    row(495, "GetPermanentActorValue", ActorValue),
    // Runtime state (contracts 11.11): each index checked against the
    // games' own compiled scripts (the opcode `0x1000 + index` beside the
    // name in the source) or, where no script calls it, against what its
    // conditions compare and the record types of their parameters.
    row(420, "GetObjectiveCompleted", Runtime),
    row(421, "GetObjectiveDisplayed", Runtime),
    row(546, "GetQuestCompleted", Runtime),
    row(573, "GetReputation", Runtime),
    row(574, "GetReputationPct", Runtime),
    row(575, "GetReputationThreshold", Runtime),
    row(73, "GetFactionRank", Runtime),
    row(80, "GetLevel", Runtime),
    row(157, "GetOpenState", Runtime),
    row(230, "GetInCellParam", Runtime),
    // Named, with a fixed value: Fallout 2 keeps nothing they read.
    row(612, "PlayerInRegion", Runtime),
    fallback(365, "IsChild", 0.0, false),
    row(471, "GetDestructionStage", Runtime),
    row(203, "GetDestroyed", Runtime),
    fallback(610, "GetCasinoWinningStage", 0.0, true),
    fallback(288, "GetFriendHit", 0.0, false),
    row(159, "GetSitting", Runtime),
    fallback(438, "GetIsCreatureType", 0.0, true),
    // Checked by the topics that use it: every term is in the guards'
    // trespass topic.
    fallback(144, "GetTrespassWarningLevel", 0.0, true),
    // In intercom and radio lines, and in what a person says face to face
    // when an intercom has other words for it (`crate::voices`).
    row(430, "IsActorTalkingThroughActivator", Static),
    row(242, "GetUnconscious", Runtime),
    row(5, "GetLocked", Runtime),
];

/// The row of an index.
pub fn by_index(index: u16) -> Option<&'static CondFunction> {
    static INDEX: OnceLock<HashMap<u16, &'static CondFunction>> = OnceLock::new();
    INDEX
        .get_or_init(|| TABLE.iter().map(|f| (f.index, f)).collect())
        .get(&index)
        .copied()
}

/// The name of an index: the table's, or `"(index n)"`.
pub fn name_of(index: u16) -> String {
    by_index(index).map_or_else(|| format!("(index {index})"), |f| f.name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obscript::functions;

    #[test]
    fn indices_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for f in TABLE {
            assert!(seen.insert(f.index), "index {}", f.index);
        }
    }

    /// Every evaluable row is a function of the signature table with the
    /// same index, so that its call has a `FuncId`.
    #[test]
    fn evaluable_rows_are_in_the_signature_table() {
        for f in TABLE {
            if matches!(f.lowering, Lowering::Fallback { .. }) && f.name.starts_with('(')
                || f.lowering == Lowering::FormList
            {
                continue;
            }
            let sig = functions::lookup(f.name).unwrap_or_else(|| panic!("{} missing", f.name));
            assert_eq!(sig.index, Some(f.index), "{}", f.name);
            assert_eq!(functions::by_index(f.index).map(|s| s.name), Some(sig.name));
        }
    }
}
