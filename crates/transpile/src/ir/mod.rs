//! The IR (`transpile::ir`): plain data, built from the MIR by
//! [`crate::build`], checked, then lowered. It never holds engine numbers
//! (contracts 11.1, spec 3). Every map is a `BTreeMap` and every list is in
//! source or [`SimId`] order, so [`Module::to_json`] is a stable snapshot.

mod dialogue;
mod expr;
mod id;
mod module;
mod package;
mod quest;
mod script;
pub mod visit;
mod world;

pub use dialogue::{
    ActorValue, CheckSettings, Dialogue, DialogueCounts, FailureRoute, HubEntry, Info, InfoFlags,
    Node, Pick, Remember, Response, Skill, SkillCheck, SpeakerSet, SpeakerTopic, Stat, Talker,
    Topic, TopicKind, Voice,
};
pub use expr::{BinOp, Call, CmpOp, Cond, Expr, Func, FuncId, RefExpr, UnOp, VarRef, VarTy};
pub use id::{
    BadSimId, FormKey, SimId, SimKind, Text, TextId, TextRole, actor_sub, once_sub, quest_sub,
    script_sub,
};
pub use module::{
    BaseFiles, DamageAid, LimbUse, Lowered, Module, PlacedGroup, PlacedKind, PlacedLock,
    PlacedMine, PlacedObject, PlacedPart, Placement, SimConfig, SimSlice, TriggerBox, UseGift,
    WalkMask,
};
pub use package::{
    ActorRun, Aim, Anchor, Beat, BeatLine, Combat, Company, Conversation, DoorHours, HexAt, Leg,
    Location, LockEvents, LongWay, OwnPlaces, Package, PackageEvent, PackageKind, PatrolEnd,
    PatrolPoint, Place, ReferencePresence, Round, RoundWalker, RunSlot, RunTarget, Runner,
    Schedule, ScriptedShot, Shift, ShiftPlace, Shooting, SlotPresence, Strike, Target, WayIn,
};
pub use quest::{
    Journal, JournalRow, LogEntry, Objective, Quest, Stage, objective_state, quest_flags,
};
pub use script::{Block, Event, ResultOwner, Script, ScriptKind, Stmt, VarDecl};
pub use world::{
    Actor, ActorKind, AiData, EnableGroup, Global, GlobalPurpose, Hack, Holodisk, HolodiskSource,
    Lock, MenuItem, MessageBox, Note, NoteBody, RecordStats, RefEntry, RefUses, Region, StateChild,
    Terminal, TerminalProgram, fixed_point, global_name,
};
