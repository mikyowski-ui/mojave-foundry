//! The report-level `cosmetic_noop` class: script calls of pure visual,
//! audio or engine-effect functions that never gate quest state, which the
//! lowering drops, falls back on or does not know.
//!
//! A call is `cosmetic_noop` when all of these hold:
//! - it is a script call (condition terms are never cosmetic);
//! - its function is in [`TABLE`] (by name or alias, ignoring ASCII case);
//! - it is **non-gating**: written as a statement, so its result is never
//!   read (a call used as a value, in an `if`, a `set` or an argument, is
//!   left in its lowering class whatever its function);
//! - its lowering class is a blocker (`fallback`, `dropped` or `unknown`).
//!   A call the lowering supports stays `supported` or
//!   `supported_given_facts`.
//!
//! The class is the report's alone: `transpile::audit` still classifies
//! the call, and the raw totals keep it in its lowering class.

use transpile::audit::{Class, Context, Site};

use super::analyze::Kind;

/// The class name.
pub const NAME: &str = "cosmetic_noop";

/// What the class means, for the report.
pub const DEFINITION: &str = "a script call, written as a statement (its result never read), of a \
     function in the cosmetic table (pure visual, audio or engine effects that change no quest, \
     actor, inventory, AI or world state), whose lowering class is fallback, dropped or unknown; \
     counted in its lowering class in the raw totals and left out of the gameplay-effective \
     figures and the blocker tables";

/// One row of the cosmetic table.
#[derive(Debug, Clone, Copy)]
pub struct Cosmetic {
    /// The function's name.
    pub name: &'static str,
    /// Short names the scripts use for it.
    pub aliases: &'static [&'static str],
    /// What it does.
    pub effect: &'static str,
}

const fn row(
    name: &'static str,
    aliases: &'static [&'static str],
    effect: &'static str,
) -> Cosmetic {
    Cosmetic {
        name,
        aliases,
        effect,
    }
}

/// The pure visual, audio and engine-effect functions. Nothing here
/// changes quest, actor, inventory, AI or world state.
pub const TABLE: &[Cosmetic] = &[
    // Animation.
    row("PlayGroup", &[], "plays an animation group"),
    row("PlayIdle", &[], "plays an idle animation"),
    row("PickIdle", &[], "re-picks the idle animation"),
    row("Look", &[], "turns the head to track a reference"),
    row("StopLook", &[], "stops head tracking"),
    row(
        "SetRestrained",
        &[],
        "holds the actor in place for a scene (owner's table)",
    ),
    // Screen effects.
    row(
        "ApplyImageSpaceModifier",
        &["IMod"],
        "starts a screen colour effect",
    ),
    row(
        "RemoveImageSpaceModifier",
        &["RIMod"],
        "stops a screen colour effect",
    ),
    row(
        "SetCellImageSpace",
        &[],
        "sets a cell's screen colour grading",
    ),
    row(
        "PlayMagicShaderVisuals",
        &["PMS"],
        "starts a shader effect on a reference",
    ),
    row(
        "StopMagicShaderVisuals",
        &["SMS"],
        "stops a shader effect on a reference",
    ),
    row("TriggerScreenBlood", &[], "shows a blood overlay"),
    row("TriggerScreenSplatter", &[], "shows a splatter overlay"),
    row("ClearScreenSplatter", &[], "clears the splatter overlay"),
    row(
        "SetScreenSplatterFade",
        &[],
        "sets the splatter overlay's fade",
    ),
    row("SwapTexture", &[], "swaps a texture on a reference's model"),
    row(
        "SetSecuritronExpression",
        &["SetSecExp"],
        "sets the face image on a robot's screen",
    ),
    row("PlayBink", &[], "plays a video"),
    row(
        "SetLocationSpecificLoadScreensOnly",
        &[],
        "chooses the loading-screen images",
    ),
    // Sound.
    row("PlaySound", &[], "plays a sound"),
    row("PlaySound3D", &[], "plays a positional sound"),
    row("PlayMusic", &[], "plays a music track"),
    row("FadeSFX", &[], "fades sound effects"),
    row(
        "SetNoActivationSound",
        &[],
        "sets the sound a reference plays when activated",
    ),
    row(
        "ClearNoActivationSound",
        &[],
        "clears the sound a reference plays when activated",
    ),
    // Platform and engine effects.
    row("AddAchievement", &[], "unlocks a platform achievement"),
    row("SetRumble", &[], "rumbles the controller"),
    row(
        "SetQuestDelay",
        &[],
        "sets how often the quest script runs (the dispatcher has its own cadence)",
    ),
    row("PreloadMagicEffect", &[], "preloads an effect's art"),
];

/// Whether a function name (as the site carries it: the signature table's
/// canonical name, or as written) is in the table, ignoring ASCII case.
pub fn in_table(name: &str) -> bool {
    TABLE.iter().any(|c| {
        c.name.eq_ignore_ascii_case(name) || c.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
    })
}

/// Whether a call of `kind`, written as `context`, of function `name`,
/// in lowering class `class`, is `cosmetic_noop`.
pub fn is_cosmetic(kind: Kind, context: Context, name: &str, class: Class) -> bool {
    kind == Kind::Script && context == Context::Statement && class.is_blocker() && in_table(name)
}

/// Whether a site is `cosmetic_noop`.
pub fn site_is_cosmetic(kind: Kind, site: &Site) -> bool {
    is_cosmetic(
        kind,
        site.context,
        &site.name,
        super::analyze::class_of(site),
    )
}

/// The table as the report lists it: `Name (Alias, ...)`, in table order.
pub fn listing() -> Vec<String> {
    TABLE
        .iter()
        .map(|c| {
            if c.aliases.is_empty() {
                c.name.to_owned()
            } else {
                format!("{} ({})", c.name, c.aliases.join(", "))
            }
        })
        .collect()
}

/// The rule, for the report's method lines.
pub fn rule() -> String {
    format!(
        "Cosmetic no-ops: a script call is reported as {NAME} when its function is in the \
         cosmetic table ({}), it is written as a statement (non-gating: its result is never \
         read; a call used as a value keeps its class), and its lowering class is fallback, \
         dropped or unknown. Supported calls stay supported. Condition terms are never \
         cosmetic. The raw totals keep every call in its lowering class; the gameplay-effective \
         figures leave {NAME} calls out of the denominator, and the blocker tables leave them \
         out.",
        listing().join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_aliases_match_without_case() {
        assert!(in_table("PlayGroup"));
        assert!(in_table("imod"));
        assert!(in_table("RIMOD"));
        assert!(in_table("sms"));
        assert!(in_table("pms"));
        assert!(in_table("stoplook"));
        assert!(!in_table("SetStage"));
        assert!(!in_table("MoveTo"));
    }

    #[test]
    fn only_statement_blockers_of_scripts_are_cosmetic() {
        let dropped = Class::Dropped;
        assert!(is_cosmetic(
            Kind::Script,
            Context::Statement,
            "PlaySound",
            dropped
        ));
        assert!(!is_cosmetic(
            Kind::Script,
            Context::Value,
            "PlaySound",
            dropped
        ));
        assert!(!is_cosmetic(
            Kind::Condition,
            Context::Statement,
            "PlaySound",
            dropped
        ));
        assert!(!is_cosmetic(
            Kind::Script,
            Context::Statement,
            "PlaySound",
            Class::Supported
        ));
        assert!(!is_cosmetic(
            Kind::Script,
            Context::Statement,
            "MoveTo",
            Class::Fallback
        ));
    }

    #[test]
    fn the_table_has_no_duplicate_names() {
        let mut all: Vec<String> = TABLE
            .iter()
            .flat_map(|c| std::iter::once(c.name).chain(c.aliases.iter().copied()))
            .map(str::to_ascii_lowercase)
            .collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }
}
