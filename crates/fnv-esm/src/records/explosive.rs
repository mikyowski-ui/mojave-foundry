//! Projectiles (`PROJ`) and explosions (`EXPL`): what a weapon's shot, or
//! the thrown or placed weapon itself, does where it arrives.
//!
//! A weapon names its projectile in its `DNAM`
//! ([`WeaponCombat::projectile`](super::WeaponCombat::projectile)); the
//! ammunition may name another one (`DAT2`, New Vegas). The projectile's
//! `DATA` names the explosion, which counts only when the projectile's
//! flags say that it explodes: records without the flag also name one.
//!
//! As with a weapon's `DNAM`, the `DATA` blocks stay whole in `unknown` and
//! are read in place, so nothing of them is lost.

use serde::{Deserialize, Serialize};

use super::{Common, typed_record};
use crate::formid::FormId;
use crate::sig::Sig;
use crate::subrecord::{Out, RawSubrecord, SubrecordRef};

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
}

fn data_of(unknown: &[RawSubrecord]) -> Option<&[u8]> {
    unknown
        .iter()
        .find(|s| s.sig == Sig::new(b"DATA"))
        .map(|s| s.data.as_slice())
}

/// The fields of a projectile's `DATA` (68 bytes, or longer) a converter
/// uses.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ProjectileData {
    /// Flags (offset 0).
    pub flags: u16,
    /// How near somebody comes to a laid one that waits
    /// ([`Self::PROXIMITY`]), game units (offset 28).
    pub proximity: f32,
    /// The seconds from there to the explosion (offset 32).
    pub timer: f32,
    /// The explosion (offset 36); null when there is none.
    pub explosion: FormId,
    /// The weapon a laid one is taken up as (offset 64); null when none is
    /// named, or the block ends before it.
    pub weapon: FormId,
}

impl ProjectileData {
    /// The flag of a projectile that explodes.
    pub const EXPLODES: u16 = 0x0002;
    /// The flag of one that does not explode where it lands but waits (its
    /// "alternative trigger"): for somebody near, or its timer.
    pub const PROXIMITY: u16 = 0x0004;

    /// Reads the fields from a `DATA` payload of at least 40 bytes.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let flags = u32_at(data, 0)? as u16;
        Some(Self {
            flags,
            proximity: f32::from_bits(u32_at(data, 28)?),
            timer: f32::from_bits(u32_at(data, 32)?),
            explosion: FormId(u32_at(data, 36)?),
            weapon: FormId(u32_at(data, 64).unwrap_or(0)),
        })
    }

    /// The explosion this projectile ends in: the one it names, when its
    /// flags say that it explodes.
    pub fn blast(&self) -> Option<FormId> {
        (self.flags & Self::EXPLODES != 0 && self.explosion.0 != 0).then_some(self.explosion)
    }

    /// Whether a laid one goes off when somebody comes near.
    pub fn waits(&self) -> bool {
        self.flags & Self::PROXIMITY != 0 && self.proximity.is_finite() && self.proximity > 0.0
    }
}

/// A projectile (`PROJ`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Projectile {
    /// The common fields.
    pub common: Common,
    /// Subrecords the decoder did not consume, `DATA` among them.
    pub unknown: Vec<RawSubrecord>,
}

impl Projectile {
    /// What [`ProjectileData`] reads of the `DATA`.
    pub fn data(&self) -> Option<ProjectileData> {
        data_of(&self.unknown).and_then(ProjectileData::parse)
    }

    fn decode_fields(&mut self, subs: &[SubrecordRef<'_>]) {
        decode_loop!(self, subs, |_s| false);
    }

    fn emit_fields(&self, _out: &mut Out) {}
}

typed_record!(Projectile, PROJ);

/// The fields of an explosion's `DATA` (52 bytes) a converter uses.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ExplosionData {
    /// Damage at the centre (offset 4).
    pub damage: f32,
    /// Radius, game units (offset 8).
    pub radius: f32,
    /// Flags, as stored (offset 20).
    pub flags: u32,
    /// It has a light or a sound (forms at offsets 28 and 32).
    pub noticed: bool,
}

impl ExplosionData {
    /// Reads the fields from a `DATA` payload of at least 24 bytes.
    pub fn parse(data: &[u8]) -> Option<Self> {
        Some(Self {
            damage: f32::from_bits(u32_at(data, 4)?),
            radius: f32::from_bits(u32_at(data, 8)?),
            flags: u32_at(data, 20)?,
            noticed: [28, 32]
                .into_iter()
                .any(|at| u32_at(data, at).is_some_and(|form| form != 0)),
        })
    }
}

/// An explosion (`EXPL`). Its object effect (`EITM`) stays in `unknown`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Explosion {
    /// The common fields.
    pub common: Common,
    /// Subrecords the decoder did not consume, `DATA` among them.
    pub unknown: Vec<RawSubrecord>,
}

impl Explosion {
    /// What [`ExplosionData`] reads of the `DATA`.
    pub fn data(&self) -> Option<ExplosionData> {
        data_of(&self.unknown).and_then(ExplosionData::parse)
    }

    fn decode_fields(&mut self, subs: &[SubrecordRef<'_>]) {
        decode_loop!(self, subs, |_s| false);
    }

    fn emit_fields(&self, _out: &mut Out) {}
}

typed_record!(Explosion, EXPL);
