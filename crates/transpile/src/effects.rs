//! The effects of things to eat or use (`ALCH`: `EFID`, `EFIT`, `CTDA`, and
//! water activators' `SPEL` records): which of them hold for the player at
//! hand (contracts 14.167, 14.170). The items stage and the scripts read them
//! the same way.

use serde::{Deserialize, Serialize};

/// The player's base form.
pub const PLAYER_BASE: u32 = 0x7;

/// The flag of a base effect (`MGEF` `DATA`) that harms who gets it.
pub const EFFECT_HARMFUL: u32 = 0x4;

/// The most hit points one aid item's effects restore in total.
pub const MAX_HEAL: i32 = 500;

/// What drinking from an unscripted water activator gives (`ACTI` `WNAM` ->
/// `WATR` `XNAM` -> `SPEL`, contracts 14.170): same sign convention as
/// `emit::rebalance::SourceAid` (health restored positive; radiation removed
/// positive, given negative).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaterEffect {
    /// Hit points restored, in total (source scale).
    pub health: i32,
    /// Radiation removed (positive) or given (negative), source scale.
    pub radiation: i32,
}

/// One effect of a thing to eat, drink or use.
#[derive(Debug, Clone, Default)]
pub struct AidEffect {
    /// The base effect's editor id, in small letters.
    pub id: Option<String>,
    /// The records' own mark ([`EFFECT_HARMFUL`]).
    pub harmful: bool,
    pub magnitude: i32,
    /// Seconds.
    pub duration: u32,
    pub actor_value: i32,
    pub asks: Vec<Ask>,
}

impl AidEffect {
    /// Adds a health or radiation effect to `(health, radiation)`. Returns
    /// `true` if the effect was handled as health or radiation (harm lowers a
    /// value, except radiation which counts upward).
    pub fn add_health_or_rad(&self, health: &mut i32, radiation: &mut i32) -> bool {
        let Some(id) = self.id.as_deref() else {
            return false;
        };
        let total = self
            .magnitude
            .saturating_mul(self.duration.max(1).min(i32::MAX as u32) as i32);
        if id.contains("health") {
            // Raising the maximum, or harm: no Fallout 2 slot.
            let maximum = ["fortify", "max", "inchealth", "increase"];
            if !self.harmful && !maximum.iter().any(|w| id.contains(w)) {
                *health = health.saturating_add(total.min(MAX_HEAL));
            }
            true
        } else if id.contains("rad") && !id.contains("resist") {
            if self.harmful {
                *radiation = radiation.saturating_sub(total);
            } else {
                *radiation = radiation.saturating_add(self.magnitude);
            }
            true
        } else {
            false
        }
    }
}

/// Filters `effects` by [`applies`] (skipping effects whose conditions fail
/// for the player at hand) and sums their health and radiation effects.
pub fn water_effect(effects: &[AidEffect]) -> WaterEffect {
    let mut out = WaterEffect::default();
    for effect in effects {
        if applies(&effect.asks) == Some(false) {
            continue;
        }
        effect.add_health_or_rad(&mut out.health, &mut out.radiation);
    }
    out
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn f32_at(data: &[u8], at: usize) -> Option<f32> {
    u32_at(data, at).map(f32::from_bits)
}

/// One condition of an item's effect (`CTDA`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ask {
    /// The condition function.
    pub function: u16,
    /// Whether it holds for a player without perks, outside Hardcore, who
    /// carries nothing special; `None` when that does not tell.
    pub answer: Option<bool>,
    /// Joined with the next one by "or".
    pub or: bool,
}

impl Ask {
    /// `player`: the first parameter is the player's base form
    /// ([`PLAYER_BASE`]). `None` for data too short to be one.
    pub fn read(data: &[u8], player: bool) -> Option<Self> {
        let kind = *data.first()?;
        let value = f32_at(data, 4)?;
        let function = u32_at(data, 8)? as u16;
        let on_himself = u32_at(data, 20).unwrap_or(0) == 0;
        let is = match function {
            // GetItemCount, HasPerk, IsHardcore.
            47 | 449 | 586 => Some(0.0),
            // GetIsID.
            72 => Some(if player { 1.0 } else { 0.0 }),
            _ => None,
        };
        // Compared with a global (4), or asked of another (2): not known.
        let is = is.filter(|_| kind & 0x6 == 0 && on_himself);
        let answer = is.and_then(|is: f32| match kind >> 5 {
            0 => Some(is == value),
            1 => Some(is != value),
            2 => Some(is > value),
            3 => Some(is >= value),
            4 => Some(is < value),
            5 => Some(is <= value),
            _ => None,
        });
        Some(Self {
            function,
            answer,
            or: kind & 1 != 0,
        })
    }
}

/// Whether an effect applies: every group of conditions joined by "or" has
/// one that holds. `None` when one that is not known decides.
pub fn applies(asks: &[Ask]) -> Option<bool> {
    let mut all = Some(true);
    let mut any = Some(false);
    for (k, ask) in asks.iter().enumerate() {
        any = match (any, ask.answer) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (None, _) | (_, None) => None,
            _ => Some(false),
        };
        if ask.or && k + 1 < asks.len() {
            continue;
        }
        all = match (all, any) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (None, _) | (_, None) => None,
            _ => Some(true),
        };
        any = Some(false);
    }
    all
}
