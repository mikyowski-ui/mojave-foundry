//! A bed's default action (contracts 14.160): the player is asked
//! how long to sleep, the time passes in the dark, and a sleep that is long
//! enough mends hit points and limbs. The engine's own rest page cannot be
//! opened by a script, so the question is a reader of the layer.
//!
//! Emitted only for the beds of [`crate::ir::Module::beds`].

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::item_events::SLEEP_HOURS;
use crate::lowered::{Outcome, ReaderSpec, ReaderWhat};
use emit::{Reader, ReaderAction, ReaderEntry, ReaderStyle, Terminal};

/// The procedure of a bed's program that asks and sleeps.
const SLEEP: &str = "sleep";
/// Its reader's answers: until healed, until morning. Anything else is no.
const UNTIL_HEALED: i32 = 1;
const UNTIL_MORNING: i32 = 2;
/// The minute of the day "morning" is: 06:00, as on the engine's own page.
const MORNING: i32 = 6 * 60;
const DAY: i32 = 24 * 60;
/// Ticks of game time in a minute.
const MINUTE: i32 = 600;
/// The longest sleep in hours, the source's.
const LONGEST: i32 = 24;
/// Fallout 2's stat of the hit points a rest of three hours gives.
const HEALING_RATE: i32 = 14;

impl Gen<'_, '_> {
    /// Whether the running object program runs a bed the player may sleep
    /// in ([`crate::ir::Module::beds`]).
    pub fn runs_bed(&self) -> bool {
        self.actor.is_none()
            && self.scope.has_self
            && !self.ctx.module.beds.is_empty()
            && (self.own_references().iter()).any(|r| self.ctx.module.beds.contains(r))
    }

    /// The default action of a bed for a use by the player: [`SLEEP`].
    pub fn sleep_default(&mut self, p: &mut Proc) {
        p.host(hw::SCRIPT_OVERRIDES);
        let other = p.label();
        p.branch_false(&other, |p| {
            p.host(hw::SOURCE_OBJ);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        p.call_stmt(SLEEP);
        p.place(&other);
        self.count(
            Outcome::Compiled,
            "bed's default action: the player is asked how long to sleep",
        );
    }

    /// [`SLEEP`], and its reader.
    pub fn sleep_procedure(&mut self) {
        let id = self.reader_id("bed");
        let owner = self.scope.owner.clone();
        let entry = |id, text, result| ReaderEntry::new(id, text, ReaderAction::Result(result));
        self.book().readers.push(ReaderSpec {
            id: id.clone(),
            owner,
            what: ReaderWhat::Bed,
            reader: Reader::Terminal(Terminal {
                style: ReaderStyle::Paper,
                header: vec![b"How long do you want to sleep?".to_vec()],
                menu: vec![
                    entry("healed", "Sleep until healed", UNTIL_HEALED),
                    entry("morning", "Sleep until morning", UNTIL_MORNING),
                    ReaderEntry::new("no", "Not now", ReaderAction::Close),
                ],
                ..Terminal::default()
            }),
        });

        let mut p = Proc::new(SLEEP);
        self.scope.temps.clear();
        let (end, peace) = (p.label(), p.label());
        let (dude, answer, minutes) = (p.temp(), p.temp(), p.temp());
        p.branch_false(&peace, |p| p.host(hw::COMBAT_IS_INITIALIZED));
        let refusal = self.asm.literal("You cannot sleep during a fight.");
        p.push_s(&refusal);
        p.host_stmt(hw::DISPLAY_MSG);
        p.jump(&end);
        p.place(&peace);
        p.host(hw::DUDE_OBJ);
        p.store_local(dude);
        self.open_reader(&mut p, &id, true);
        p.store_local(answer);
        p.branch_false(&end, |p| {
            p.fetch_local(answer);
            p.push_i(0);
            p.binary("gt");
        });
        let (morning, asleep) = (p.label(), p.label());
        p.branch_false(&morning, |p| {
            p.fetch_local(answer);
            p.push_i(UNTIL_HEALED);
            p.binary("eq");
        });
        self.hours_to_heal(&mut p, dude, minutes);
        p.push_i(60);
        p.fetch_local(minutes);
        p.binary("mul");
        p.store_local(minutes);
        p.jump(&asleep);
        p.place(&morning);
        Self::minutes_to_morning(&mut p, minutes);
        p.place(&asleep);

        p.push_i(1);
        p.host_stmt(hw::GFADE_OUT);
        p.fetch_local(minutes);
        p.push_i(MINUTE);
        p.binary("mul");
        p.host_stmt(hw::GAME_TIME_ADVANCE);
        let awake = p.label();
        p.branch_false(&awake, |p| {
            p.fetch_local(minutes);
            p.push_i(SLEEP_HOURS * 60);
            p.binary("ge");
        });
        // What was due in that time (poison) may have killed the sleeper:
        // then nothing is mended.
        self.make_whole(&mut p, dude);
        p.place(&awake);
        // The hour changed: who keeps hours looks at the clock.
        p.host_stmt(hw::MOD_REQUEST_MAP_UPDATE);
        p.push_i(1);
        p.host_stmt(hw::GFADE_IN);
        p.place(&end);
        self.asm.add(p);
    }

    /// `hours :=` what the engine's own rest until healed reckons first,
    /// three hours for each healing rate missing, from [`SLEEP_HOURS`] to
    /// [`LONGEST`].
    fn hours_to_heal(&mut self, p: &mut Proc, dude: u32, hours: u32) {
        let rate = p.temp();
        p.fetch_local(dude);
        p.push_i(HEALING_RATE);
        p.host(hw::GET_CRITTER_STAT);
        p.store_local(rate);
        Self::clamp(p, rate, "ge", 1);
        self.push_hp_max(p, dude);
        self.push_hp_now(p, dude);
        p.binary("sub");
        p.push_i(3);
        p.binary("mul");
        p.fetch_local(rate);
        p.binary("div");
        p.store_local(hours);
        Self::clamp(p, hours, "ge", SLEEP_HOURS);
        Self::clamp(p, hours, "le", LONGEST);
    }

    /// `minutes :=` those from now to the next [`MORNING`].
    fn minutes_to_morning(p: &mut Proc, minutes: u32) {
        // The clock reads 100 for each hour.
        p.push_i(MORNING);
        p.host(hw::GAME_TIME_HOUR);
        p.push_i(100);
        p.binary("div");
        p.push_i(60);
        p.binary("mul");
        p.binary("sub");
        p.host(hw::GAME_TIME_HOUR);
        p.push_i(100);
        p.binary("mod");
        p.binary("sub");
        p.store_local(minutes);
        let later = p.label();
        p.branch_false(&later, |p| {
            p.fetch_local(minutes);
            p.push_i(0);
            p.binary("le");
        });
        p.fetch_local(minutes);
        p.push_i(DAY);
        p.binary("add");
        p.store_local(minutes);
        p.place(&later);
    }

    /// `t := limit` unless `t word limit`.
    fn clamp(p: &mut Proc, t: u32, word: &'static str, limit: i32) {
        let (set, end) = (p.label(), p.label());
        p.branch_false(&set, |p| {
            p.fetch_local(t);
            p.push_i(limit);
            p.binary(word);
        });
        p.jump(&end);
        p.place(&set);
        p.push_i(limit);
        p.store_local(t);
        p.place(&end);
    }
}
