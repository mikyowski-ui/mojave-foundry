//! Placed references: `REFR` (objects), `ACHR` (NPCs) and `ACRE`
//! (creatures).

use serde::{Deserialize, Serialize};

use super::{Common, ScriptBody, TypedRecord};
use crate::bytes::{Rd, Wr, one_f32, one_form, one_i32, one_u8, set};
use crate::formid::FormId;
use crate::header::{RecordFlags, RecordMeta};
use crate::sig::{Sig, sigs};
use crate::subrecord::{Out, RawSubrecord, SubrecordRef};

/// Which record type a placed reference is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PlacedKind {
    /// `REFR`: a placed object.
    #[default]
    Object,
    /// `ACHR`: a placed NPC.
    Npc,
    /// `ACRE`: a placed creature.
    Creature,
}

impl PlacedKind {
    /// The record signature.
    pub fn sig(self) -> Sig {
        match self {
            Self::Object => sigs::REFR,
            Self::Npc => sigs::ACHR,
            Self::Creature => sigs::ACRE,
        }
    }
}

/// Position and rotation (`DATA`), as stored: game units and radians, in
/// the source space of `docs/contracts.md` section 1.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Placement {
    /// Position `(x, y, z)`.
    pub position: [f32; 3],
    /// Rotation `(rx, ry, rz)` in radians.
    pub rotation: [f32; 3],
}

/// A door's teleport destination (`XTEL`).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Teleport {
    /// The destination door reference.
    pub door: FormId,
    /// Where the traveller arrives.
    pub position: [f32; 3],
    /// The traveller's rotation on arrival, radians.
    pub rotation: [f32; 3],
    /// Flags, as stored; 0 when the stored form is the short 28 bytes.
    pub flags: u32,
}

/// An enable parent (`XESP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnableParent {
    /// The parent reference.
    pub reference: FormId,
    /// Flags, as stored. See [`EnableParent::FLAG_OPPOSITE`].
    pub flags: u8,
}

impl EnableParent {
    /// Enabled when the parent is disabled, and the reverse.
    pub const FLAG_OPPOSITE: u8 = 0x01;

    /// Whether the enable state is the opposite of the parent's.
    pub fn is_opposite(&self) -> bool {
        self.flags & Self::FLAG_OPPOSITE != 0
    }
}

/// An activation parent (`XAPR`, 8 bytes: the parent, then the delay as an
/// `f32`): when the parent does its default action, the reference is
/// activated after the delay. A reference may name several.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ActivateParent {
    /// The parent reference.
    pub reference: FormId,
    /// Seconds from the parent's activation to this one's.
    pub delay: f32,
}

/// The flag of `XAPD` (one byte): the reference is activated by its
/// activation parents only, not by hand. Some retail records carry other
/// bits too (leftovers of an unset byte); only this one is read.
pub const ACTIVATE_PARENT_ONLY: u8 = 0x01;

/// A lock (`XLOC`).
///
/// Checked against a retail master: levels are 0, 25, 50, 75, 100 and 255
/// (needs a key), the key field names keys, and the bytes after the flags
/// are zero. The three bytes after the level and after the flags are
/// padding and hold leftovers, not data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Lock {
    /// The lock level, as stored.
    pub level: u8,
    /// The key; null when there is none.
    pub key: FormId,
    /// Flags, as stored.
    pub flags: u8,
}

/// A primitive volume attached to a reference (`XPRM`, 32 bytes): the
/// shape of a trigger, a room marker or a portal.
///
/// Layout, little-endian: bounds (3 × `f32`, bytes 0..12), colour
/// (3 × `f32`, 12..24), an unnamed `f32` (24..28), shape (`u32`, 28..32).
/// Any other length is not decoded and stays in `unknown`.
///
/// Checked against the retail masters (2026-11-22): every `XPRM` is 32
/// bytes and decodes; colours are in 0..=1 and the unnamed float too;
/// shapes are 1, 2 and 3 only. A primitive on a reference to an activator
/// (`ACTI`) makes it a trigger volume (boxes and spheres); the same
/// activator bases are also placed without one as ordinary, visible
/// objects. Primitives also sit on room, collision and multibound marker
/// statics, acoustic spaces, sounds, and portals (shape 3, whose bounds
/// may have a zero extent: a flat portal), none of them with a model.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Primitive {
    /// Extent along the reference's local X, Y and Z, as stored, in game
    /// units and before the reference's scale. Public documentation
    /// describes these as half-extents (a box reaches from `-bounds` to
    /// `+bounds`; for a sphere the first is the radius); that reading has
    /// not been verified here.
    pub bounds: [f32; 3],
    /// Editor display colour, red, green and blue from 0 to 1.
    pub color: [f32; 3],
    /// The seventh float, as stored; between 0 and 1 wherever it occurs.
    pub unknown: f32,
    /// The shape, as stored. See the `SHAPE_*` constants.
    pub shape: u32,
}

impl Primitive {
    /// A box.
    pub const SHAPE_BOX: u32 = 1;
    /// A sphere.
    pub const SHAPE_SPHERE: u32 = 2;
    /// A portal box.
    pub const SHAPE_PORTAL_BOX: u32 = 3;
}

/// What an actor walking a patrol does at a reference (`XPRD` and the
/// subrecords after it): the reference is a point of a chain of linked
/// references that a patrol package walks.
///
/// Measured on both retail masters: 1,877 references of Fallout 3 and
/// 1,347 of New Vegas have an `XPRD` (always 4 bytes), nearly all followed
/// by `XPPA`, `INAM`, a script header and `TNAM`, in that order, as a
/// package's event block is. 106 of New Vegas have script source and 14 a
/// topic; Fallout 3 has 5 topics and no source.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PatrolPoint {
    /// How long the actor waits there, seconds (`XPRD`).
    pub idle_time: f32,
    /// The empty marker `XPPA` is present.
    pub marker: bool,
    /// The idle played (`INAM`); null when there is none.
    pub idle: Option<FormId>,
    /// The script run with the patrolling actor as the running reference;
    /// blank when there is none.
    pub script: ScriptBody,
    /// The topic the actor says (`TNAM`); null when there is none.
    pub topic: Option<FormId>,
}

impl PatrolPoint {
    /// A point the actor waits at for `idle_time` seconds.
    pub fn new(idle_time: f32) -> Self {
        Self {
            idle_time,
            marker: true,
            ..Self::default()
        }
    }

    /// Sets the script.
    #[must_use]
    pub fn with_script(mut self, script: ScriptBody) -> Self {
        self.script = script;
        self
    }

    /// Sets the topic.
    #[must_use]
    pub fn with_topic(mut self, topic: impl Into<FormId>) -> Self {
        self.topic = Some(topic.into());
        self
    }

    /// Offers a subrecord after the `XPRD`. Returns whether it was
    /// consumed.
    fn take(&mut self, sub: &SubrecordRef<'_>) -> bool {
        let d = sub.data;
        match &sub.sig.0 {
            b"XPPA" if d.is_empty() && !self.marker => {
                self.marker = true;
                true
            }
            b"INAM" => set(&mut self.idle, one_form(d)),
            b"TNAM" => set(&mut self.topic, one_form(d)),
            _ => self.script.take(sub),
        }
    }
}

/// A placed object, NPC or creature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacedRef {
    /// The common fields. The record flags carry persistent and initially
    /// disabled.
    pub common: Common,
    /// Which of the three record types this is.
    pub kind: PlacedKind,
    /// The base form being placed (`NAME`).
    pub base: Option<FormId>,
    /// Position and rotation (`DATA`).
    pub placement: Option<Placement>,
    /// Scale (`XSCL`); 1.0 when the record has none.
    pub scale: f32,
    /// Teleport destination (`XTEL`).
    pub teleport: Option<Teleport>,
    /// Enable parent (`XESP`).
    pub enable_parent: Option<EnableParent>,
    /// Lock (`XLOC`).
    pub lock: Option<Lock>,
    /// Item count (`XCNT`).
    pub count: Option<i32>,
    /// Linked reference (`XLKR`).
    pub linked_ref: Option<FormId>,
    /// Activation parents (`XAPR`), in file order.
    pub activate_parents: Vec<ActivateParent>,
    /// The activation parents' flags (`XAPD`), as stored; some references
    /// have flags and no parent. See [`PlacedRef::is_parent_activate_only`].
    pub activate_flags: Option<u8>,
    /// Owner (`XOWN`).
    pub owner: Option<FormId>,
    /// The owner's required faction rank (`XRNK`).
    pub owner_rank: Option<i32>,
    /// Encounter zone (`XEZN`).
    pub encounter_zone: Option<FormId>,
    /// Radius (`XRDS`), as stored. On a reference to a light it is often
    /// negative, which fits an adjustment to the base light's radius rather
    /// than a radius of its own; elsewhere it is positive.
    pub radius: Option<f32>,
    /// Primitive volume (`XPRM`).
    pub primitive: Option<Primitive>,
    /// Emittance source (`XEMI`): a light or a region.
    pub emittance: Option<FormId>,
    /// What a patrolling actor does here (`XPRD` and what follows it).
    pub patrol: Option<Box<PatrolPoint>>,
    /// Subrecords the decoder did not consume.
    pub unknown: Vec<RawSubrecord>,
}

impl Default for PlacedRef {
    fn default() -> Self {
        Self {
            common: Common::default(),
            kind: PlacedKind::default(),
            base: None,
            placement: None,
            scale: 1.0,
            teleport: None,
            enable_parent: None,
            lock: None,
            count: None,
            linked_ref: None,
            activate_parents: Vec::new(),
            activate_flags: None,
            owner: None,
            owner_rank: None,
            encounter_zone: None,
            radius: None,
            primitive: None,
            emittance: None,
            patrol: None,
            unknown: Vec::new(),
        }
    }
}

impl PlacedRef {
    /// A reference placing `base` at a position with a rotation in radians.
    pub fn new(
        kind: PlacedKind,
        form_id: impl Into<FormId>,
        base: impl Into<FormId>,
        position: [f32; 3],
        rotation: [f32; 3],
    ) -> Self {
        Self {
            common: Common::new(form_id),
            kind,
            base: Some(base.into()),
            placement: Some(Placement { position, rotation }),
            ..Self::default()
        }
    }

    /// Sets the scale.
    #[must_use]
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Sets the teleport destination.
    #[must_use]
    pub fn with_teleport(
        mut self,
        door: impl Into<FormId>,
        position: [f32; 3],
        rotation: [f32; 3],
    ) -> Self {
        self.teleport = Some(Teleport {
            door: door.into(),
            position,
            rotation,
            flags: 0,
        });
        self
    }

    /// Sets the primitive volume.
    #[must_use]
    pub fn with_primitive(mut self, primitive: Primitive) -> Self {
        self.primitive = Some(primitive);
        self
    }

    /// Sets the enable parent.
    #[must_use]
    pub fn with_enable_parent(mut self, reference: impl Into<FormId>, opposite: bool) -> Self {
        self.enable_parent = Some(EnableParent {
            reference: reference.into(),
            flags: if opposite {
                EnableParent::FLAG_OPPOSITE
            } else {
                0
            },
        });
        self
    }

    /// Adds an activation parent with its delay in seconds.
    #[must_use]
    pub fn with_activate_parent(mut self, reference: impl Into<FormId>, delay: f32) -> Self {
        self.activate_parents.push(ActivateParent {
            reference: reference.into(),
            delay,
        });
        self
    }

    /// Sets the activation parents' flags to "parent activate only".
    #[must_use]
    pub fn parent_activate_only(mut self) -> Self {
        self.activate_flags = Some(ACTIVATE_PARENT_ONLY);
        self
    }

    /// Whether only its activation parents activate the reference
    /// ([`ACTIVATE_PARENT_ONLY`]).
    pub fn is_parent_activate_only(&self) -> bool {
        self.activate_flags
            .is_some_and(|f| f & ACTIVATE_PARENT_ONLY != 0)
    }

    /// Sets the patrol data.
    #[must_use]
    pub fn with_patrol(mut self, patrol: PatrolPoint) -> Self {
        self.patrol = Some(Box::new(patrol));
        self
    }

    /// Whether the persistent record flag is set.
    pub fn is_persistent(&self) -> bool {
        self.common.meta.flags.is_persistent()
    }

    /// Whether the reference starts disabled (the initially-disabled record
    /// flag). An enable parent may still switch it on.
    pub fn is_initially_disabled(&self) -> bool {
        self.common.meta.flags.is_initially_disabled()
    }

    /// Whether the record is marked deleted: a plugin removing a reference
    /// that one of its masters placed.
    pub fn is_deleted(&self) -> bool {
        self.common.meta.flags.is_deleted()
    }

    /// Sets the persistent record flag.
    #[must_use]
    pub fn persistent(mut self) -> Self {
        self.common.meta.flags.0 |= RecordFlags::PERSISTENT;
        self
    }

    /// Sets the initially-disabled record flag.
    #[must_use]
    pub fn initially_disabled(mut self) -> Self {
        self.common.meta.flags.0 |= RecordFlags::INITIALLY_DISABLED;
        self
    }

    fn decode_fields(&mut self, subs: &[SubrecordRef<'_>]) {
        let mut scale = None;
        decode_loop!(self, subs, |s| {
            let d = s.data;
            match &s.sig.0 {
                b"NAME" => set(&mut self.base, one_form(d)),
                b"DATA" => set(&mut self.placement, parse_data(d)),
                b"XSCL" => set(&mut scale, one_f32(d)),
                b"XTEL" => set(&mut self.teleport, parse_xtel(d)),
                b"XESP" => set(&mut self.enable_parent, parse_xesp(d)),
                b"XLOC" => set(&mut self.lock, parse_xloc(d)),
                b"XCNT" => set(&mut self.count, one_i32(d)),
                b"XLKR" => set(&mut self.linked_ref, one_form(d)),
                b"XAPD" => set(&mut self.activate_flags, one_u8(d)),
                b"XAPR" => parse_xapr(d)
                    .map(|p| self.activate_parents.push(p))
                    .is_some(),
                b"XOWN" => set(&mut self.owner, one_form(d)),
                b"XRNK" => set(&mut self.owner_rank, one_i32(d)),
                b"XEZN" => set(&mut self.encounter_zone, one_form(d)),
                b"XRDS" => set(&mut self.radius, one_f32(d)),
                b"XPRM" => set(&mut self.primitive, parse_xprm(d)),
                b"XEMI" => set(&mut self.emittance, one_form(d)),
                b"XPRD" => set(
                    &mut self.patrol,
                    one_f32(d).map(|idle_time| {
                        Box::new(PatrolPoint {
                            idle_time,
                            ..PatrolPoint::default()
                        })
                    }),
                ),
                // Only after an `XPRD`: a map marker has a `TNAM` of its own.
                b"XPPA" | b"INAM" | b"TNAM" | b"SCHR" | b"SCDA" | b"SCTX" | b"SLSD" | b"SCVR"
                | b"SCRO" | b"SCRV" => self.patrol.as_mut().is_some_and(|p| p.take(s)),
                _ => false,
            }
        });
        self.scale = scale.unwrap_or(1.0);
    }

    fn emit_fields(&self, out: &mut Out) {
        out.form(b"NAME", self.base);
        out.form(b"XEZN", self.encounter_zone);
        out.opt(
            b"XPRM",
            self.primitive.map(|p| {
                Wr::default()
                    .f32x3(p.bounds)
                    .f32x3(p.color)
                    .f32(p.unknown)
                    .u32(p.shape)
                    .done()
            }),
        );
        out.f32(b"XRDS", self.radius);
        out.form(b"XEMI", self.emittance);
        out.opt(
            b"XTEL",
            self.teleport.map(|t| {
                Wr::default()
                    .form(t.door)
                    .f32x3(t.position)
                    .f32x3(t.rotation)
                    .u32(t.flags)
                    .done()
            }),
        );
        if let Some(patrol) = &self.patrol {
            out.f32(b"XPRD", Some(patrol.idle_time));
            if patrol.marker {
                out.raw(b"XPPA", Vec::new());
            }
            out.form(b"INAM", patrol.idle);
            patrol.script.emit(out);
            out.form(b"TNAM", patrol.topic);
        }
        out.form(b"XOWN", self.owner);
        out.i32(b"XRNK", self.owner_rank);
        out.opt(
            b"XLOC",
            self.lock.map(|l| {
                Wr::default()
                    .u8(l.level)
                    .zeros(3)
                    .form(l.key)
                    .u8(l.flags)
                    .zeros(11)
                    .done()
            }),
        );
        out.i32(b"XCNT", self.count);
        out.form(b"XLKR", self.linked_ref);
        out.opt(b"XAPD", self.activate_flags.map(|f| vec![f]));
        for parent in &self.activate_parents {
            out.opt(
                b"XAPR",
                Some(
                    Wr::default()
                        .form(parent.reference)
                        .f32(parent.delay)
                        .done(),
                ),
            );
        }
        out.opt(
            b"XESP",
            self.enable_parent
                .map(|p| Wr::default().form(p.reference).u8(p.flags).zeros(3).done()),
        );
        // Bit comparison, so that a NaN scale is still written.
        if self.scale.to_bits() != 1.0f32.to_bits() {
            out.f32(b"XSCL", Some(self.scale));
        }
        out.opt(
            b"DATA",
            self.placement
                .map(|p| Wr::default().f32x3(p.position).f32x3(p.rotation).done()),
        );
    }
}

impl TypedRecord for PlacedRef {
    fn decode(sig: Sig, meta: RecordMeta, subrecords: &[SubrecordRef<'_>]) -> Self {
        let kind = if sig == sigs::ACHR {
            PlacedKind::Npc
        } else if sig == sigs::ACRE {
            PlacedKind::Creature
        } else {
            PlacedKind::Object
        };
        let mut record = Self {
            common: Common::from_meta(meta),
            kind,
            ..Self::default()
        };
        record.decode_fields(subrecords);
        record
    }

    fn sig(&self) -> Sig {
        self.kind.sig()
    }

    fn common(&self) -> &Common {
        &self.common
    }

    fn unknown(&self) -> &[RawSubrecord] {
        &self.unknown
    }

    fn encode(&self) -> Vec<RawSubrecord> {
        let mut out = Out::default();
        self.common.emit(&mut out);
        self.emit_fields(&mut out);
        out.finish(&self.unknown)
    }
}

fn parse_data(data: &[u8]) -> Option<Placement> {
    let mut rd = Rd::exact(data, 24)?;
    Some(Placement {
        position: rd.f32x3()?,
        rotation: rd.f32x3()?,
    })
}

fn parse_xapr(data: &[u8]) -> Option<ActivateParent> {
    let mut rd = Rd::exact(data, 8)?;
    Some(ActivateParent {
        reference: rd.form()?,
        delay: rd.f32()?,
    })
}

fn parse_xtel(data: &[u8]) -> Option<Teleport> {
    if !matches!(data.len(), 28 | 32) {
        return None;
    }
    let mut rd = Rd::new(data);
    Some(Teleport {
        door: rd.form()?,
        position: rd.f32x3()?,
        rotation: rd.f32x3()?,
        flags: rd.u32().unwrap_or(0),
    })
}

fn parse_xesp(data: &[u8]) -> Option<EnableParent> {
    let mut rd = Rd::exact(data, 8)?;
    Some(EnableParent {
        reference: rd.form()?,
        flags: rd.u8()?,
    })
}

fn parse_xprm(data: &[u8]) -> Option<Primitive> {
    let mut rd = Rd::exact(data, 32)?;
    Some(Primitive {
        bounds: rd.f32x3()?,
        color: rd.f32x3()?,
        unknown: rd.f32()?,
        shape: rd.u32()?,
    })
}

/// `XLOC` is 20 bytes; the shorter 12- and 16-byte forms share its first
/// 12: level, three unused, key, flags, three unused.
fn parse_xloc(data: &[u8]) -> Option<Lock> {
    if !matches!(data.len(), 12 | 16 | 20) {
        return None;
    }
    let mut rd = Rd::new(data);
    let level = rd.u8()?;
    rd.skip(3)?;
    Some(Lock {
        level,
        key: rd.form()?,
        flags: rd.u8()?,
    })
}
