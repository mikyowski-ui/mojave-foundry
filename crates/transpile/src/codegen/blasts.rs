//! The explosion a stage of a thing's destruction begins with (contracts
//! 14.193, [`crate::destruction`]): the thing's own tick finds that the stage
//! is reached, once, and everybody within the radius is hurt, once; the
//! things near take their blow, and their own ticks go on from there.

use std::collections::BTreeSet;

use super::asm::Proc;
use super::generator::Gen;
use super::treads::rings;
use super::words::{self as hw};
use crate::destruction::Stage;
use crate::ir::{FormKey, RefExpr};
use crate::lowered::Outcome;
use crate::numbering::ProgramKey;

/// The most people one explosion hurts, the nearest first. Ours, not the
/// engine's: a program keeps each in a variable of its own while the others are
/// looked for, and has room for few.
const VICTIMS: u32 = 16;
/// The most a wide one hurts, and one a script makes, where a crowd may stand
/// around whom it is meant for.
const CROWD: u32 = 48;
/// From this radius on it is a wide one.
const WIDE: i32 = 12;
/// `metarule3`'s "the next critter on a hex".
const NEXT_CRITTER: i32 = 106;
/// `critter_state`'s bit of the dead.
const DEAD: i32 = 1;
/// The damage type explosion.
const EXPLOSION: i32 = 6;
/// The program variable with the place of an explosion a script makes: its
/// hex * 4 + storey.
const PLACE: &str = "b_at";

/// A `PlaceAtMe` of an explosion in the program.
#[derive(Debug, Clone)]
pub struct BlastSite {
    /// Its place in the module's explosions.
    blast: usize,
    form: FormKey,
    on: Option<RefExpr>,
    times: i32,
    /// A quest set it off.
    quest: bool,
}

/// The program variable with the place a site noted, -1 for none.
fn site_name(site: usize) -> String {
    format!("b_site{site}")
}

impl Gen<'_, '_> {
    /// The explosion of the running thing's stage, if it has one that hurts:
    /// not of a hidden thing.
    pub(super) fn go_off(&mut self, p: &mut Proc, index: usize, stage: &Stage) {
        let module = self.ctx.module;
        let Some(form) = &stage.explosion else {
            return;
        };
        let mut blasts = module.blasts.iter();
        let Some(n) = blasts.position(|(k, blast)| k == form && blast.damage > 0) else {
            return;
        };
        let hidden = p.label();
        p.branch_false(&hidden, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.host(hw::SELF_OBJ);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
        let name = format!("boom_{n}");
        self.pending_procs.insert(name.clone());
        p.call_stmt(&name);
        for reference in self.own_references() {
            let Some(thing) = module.breakables.get(&reference) else {
                continue;
            };
            let near: Vec<_> = thing.near.iter().filter(|(at, ..)| *at == index).collect();
            let Some(at) = self.spot_of(&reference).filter(|_| !near.is_empty()) else {
                continue;
            };
            let next = p.label();
            Self::unless_self_at(p, &at, &next);
            for (_, other, blow) in near {
                // One program can have hundreds of things (the gas).
                let mark = p.mark();
                self.break_seen(p, other, *blow);
                p.release(mark);
            }
            p.place(&next);
        }
        p.place(&hidden);
        self.count(Outcome::Compiled, "");
    }

    /// `PlaceAtMe` of an explosion (contracts 14.205): the place of `on`, if
    /// that is here, is noted, and it goes off when the running block has
    /// ended ([`Gen::set_off`]). False when `form` is no explosion.
    ///
    /// In the source it takes its time too: what the block does after the
    /// call is done when somebody dies of it (Mabel's oven).
    pub(super) fn explode_at(
        &mut self,
        p: &mut Proc,
        form: &FormKey,
        on: &Option<RefExpr>,
        times: i32,
    ) -> bool {
        let mut blasts = self.ctx.module.blasts.iter().enumerate();
        let Some((blast, (_, data))) = blasts.find(|(_, (k, _))| *k == form) else {
            return false;
        };
        if data.damage <= 0 && !data.noticed {
            self.count(
                Outcome::Folded,
                "PlaceAtMe of an explosion that only pushes things about",
            );
            return true;
        }
        let mark = p.mark();
        let at = self.where_there(p, on);
        let site = self.blast_sites.len();
        self.blast_sites.push(BlastSite {
            blast,
            form: form.clone(),
            on: on.clone(),
            times,
            quest: data.others.is_some() && self.a_quests(form, on),
        });
        let noted = self.asm.pvar(&site_name(site), -1);
        p.fetch_local(at);
        p.store_global(noted);
        p.release(mark);
        self.count(Outcome::Compiled, "");
        true
    }

    /// Whether a quest sets off the explosion this program makes at `on`, and
    /// no trap or creature ([`crate::destruction::own_blasts`]).
    fn a_quests(&self, form: &FormKey, on: &Option<RefExpr>) -> bool {
        let mut running: BTreeSet<FormKey> = self.own_references().into_iter().collect();
        match &self.key {
            ProgramKey::Critter(base) | ProgramKey::Object { base, .. } => {
                running.insert(base.clone());
            }
            ProgramKey::Dispatcher => return true,
            _ => {}
        }
        let watcher = self.key == ProgramKey::ItemWatch;
        !self.ctx.module.own_blasts.iter().any(|own| {
            own.explosion == *form
                && own.on == *on
                && (watcher || !own.owners.is_disjoint(&running))
        })
    }

    /// At the end of a block: the explosions it asked for, those from the
    /// `first` on.
    pub(super) fn set_off(&mut self, p: &mut Proc, first: usize) {
        for site in first..self.blast_sites.len() {
            let name = format!("boomsite_{site}");
            self.pending_procs.insert(name.clone());
            p.call_stmt(&name);
        }
    }

    /// The body of `boomsite_<site>`: the explosion of one call, when the block
    /// got to it, and what it does to the things near.
    pub(super) fn site_body(&mut self, p: &mut Proc, site: usize) {
        let Some(BlastSite {
            blast,
            form,
            on,
            times,
            quest,
        }) = self.blast_sites.get(site).cloned()
        else {
            return;
        };
        let module = self.ctx.module;
        let noted = self.asm.pvar(&site_name(site), -1);
        let place = self.asm.pvar(PLACE, -1);
        p.fetch_global(noted);
        p.store_global(place);
        p.push_i(-1);
        p.store_global(noted);
        let away = p.label();
        p.branch_false(&away, |p| {
            p.fetch_global(place);
            p.push_i(0);
            p.binary("ge");
        });
        let kind = if quest { "boomqu" } else { "boomat" };
        let name = format!("{kind}_{blast}");
        self.pending_procs.insert(name.clone());
        for _ in 0..times {
            p.call_stmt(&name);
        }
        let own = self.own_references();
        for blown in module.blown.iter().filter(|b| b.explosion == form) {
            let next = p.label();
            match &on {
                Some(RefExpr::Placed(reference)) if *reference == blown.at => {}
                None | Some(RefExpr::SelfRef) if own.contains(&blown.at) => {
                    let Some(spot) = self.spot_of(&blown.at) else {
                        continue;
                    };
                    Self::unless_self_at(p, &spot, &next);
                }
                _ => continue,
            }
            for (other, blow) in &blown.near {
                let mark = p.mark();
                self.break_seen(p, other, blow.saturating_mul(times));
                p.release(mark);
            }
            p.place(&next);
        }
        p.place(&away);
    }

    /// A blow to a thing near, unless it is hidden: what is switched off is not
    /// there. Asked only of things that can be.
    fn break_seen(&mut self, p: &mut Proc, other: &FormKey, blow: i32) {
        let placement = &self.ctx.facts.placement;
        let object = placement.of_reference(other).find(|o| !o.presence);
        let can_hide = |o: &&crate::ir::PlacedObject| {
            o.hidden || crate::numbering::grouped(self.ctx.module, other)
        };
        let Some((pid, hex, elevation)) = object
            .filter(can_hide)
            .and_then(|o| Some((o.pid?, o.hex, o.elevation)))
        else {
            self.break_thing(p, other, blow);
            return;
        };
        let hidden = p.label();
        let thing = p.temp();
        p.push_i(hex as i32);
        p.push_i(i32::from(elevation));
        p.push_i(pid as i32);
        p.host(hw::TILE_CONTAINS_PID_OBJ);
        p.store_local(thing);
        p.branch_false(&hidden, |p| p.fetch_local(thing));
        p.branch_false(&hidden, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(thing);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
        self.break_thing(p, other, blow);
        p.place(&hidden);
    }

    /// The body of `boom_<n>`, `boomat_<n>` and `boomqu_<n>`: the module's
    /// `n`th explosion where the running thing is, or (`at_place`) at the place
    /// the caller noted, or there as a `quest`'s. In a fight the engine shows
    /// none a script asks for; the damage is done all the same, and credits
    /// nobody.
    pub(super) fn blast_body(&mut self, p: &mut Proc, n: usize, at_place: bool, quest: bool) {
        let Some(blast) = self.ctx.module.blasts.values().nth(n) else {
            return;
        };
        let (radius, own) = (blast.radius as i32, blast.people);
        let others = blast.others.filter(|_| quest);
        let (hex, elevation, far, who) = (p.temp(), p.temp(), p.temp(), p.temp());
        if at_place {
            let place = self.asm.pvar(PLACE, -1);
            for (part, to) in [("div", hex), ("mod", elevation)] {
                p.fetch_global(place);
                p.push_i(4);
                p.binary(part);
                p.store_local(to);
            }
        } else {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.store_local(hex);
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.store_local(elevation);
        }
        let fight = p.label();
        p.branch_false(&fight, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        p.fetch_local(hex);
        p.fetch_local(elevation);
        p.push_i(0);
        p.host(hw::EXPLOSION);
        p.place(&fight);
        if blast.damage <= 0 {
            return;
        }
        // Who is hurt is thrown to another hex at once, so everybody near is
        // noted before anybody is hurt.
        let most_hurt = if at_place || radius >= WIDE {
            CROWD
        } else {
            VICTIMS
        };
        // One a script makes keeps them in its own frame: the quests' program
        // has no variables to spare for a crowd.
        let near: Vec<u32> = (1..=most_hurt)
            .map(|n| match at_place {
                true => p.temp(),
                false => self.asm.pvar(&format!("b_who{n}"), 0),
            })
            .collect();
        let fetch = |p: &mut Proc, slot: u32| match at_place {
            true => p.fetch_local(slot),
            false => p.fetch_global(slot),
        };
        let store = |p: &mut Proc, slot: u32| match at_place {
            true => p.store_local(slot),
            false => p.store_global(slot),
        };
        for slot in &near {
            p.push_i(0);
            store(p, *slot);
        }
        let look = |p: &mut Proc| {
            p.push_i(0);
            p.store_local(who);
            let (again, done) = (p.label(), p.label());
            p.place(&again);
            p.push_i(NEXT_CRITTER);
            p.fetch_local(hex);
            p.fetch_local(elevation);
            p.fetch_local(who);
            p.host(hw::METARULE3);
            p.store_local(who);
            p.branch_false(&done, |p| p.fetch_local(who));
            p.branch_false(&again, |p| {
                p.fetch_local(who);
                p.host(hw::CRITTER_STATE);
                p.push_i(DEAD);
                p.binary("band");
                p.unary("not");
            });
            p.branch_false(&again, |p| {
                p.push_i(hw::OBJECT_TRAIT);
                p.fetch_local(who);
                p.push_i(hw::VISIBLE);
                p.host(hw::HAS_TRAIT);
            });
            for slot in &near {
                // At the edge of the map a ring can come to a hex twice.
                p.branch_false(&again, |p| {
                    fetch(p, *slot);
                    p.fetch_local(who);
                    p.binary("ne");
                });
                let taken = p.label();
                p.branch_false(&taken, |p| {
                    fetch(p, *slot);
                    p.unary("not");
                });
                p.fetch_local(who);
                store(p, *slot);
                p.jump(&again);
                p.place(&taken);
            }
            p.jump(&again);
            p.place(&done);
        };
        let centre = p.temp();
        p.fetch_local(hex);
        p.store_local(centre);
        look(p);
        let all = p.label();
        rings(p, hex, far, radius, &all, &look);
        p.place(&all);
        // Nobody moves before he is hurt himself, so how far off he stands is
        // still to be seen.
        for slot in &near {
            let nobody = p.label();
            p.branch_false(&nobody, |p| fetch(p, *slot));
            fetch(p, *slot);
            let between = |p: &mut Proc, [least, most]: [i32; 2]| {
                p.push_i(least);
                p.push_i(most);
                p.host(hw::RANDOM);
            };
            if let Some(others) = others {
                let (player, known) = (p.label(), p.label());
                p.branch_false(&player, |p| {
                    fetch(p, *slot);
                    p.host(hw::DUDE_OBJ);
                    p.binary("ne");
                });
                between(p, others);
                p.jump(&known);
                p.place(&player);
                between(p, own);
                p.place(&known);
            } else {
                between(p, own);
            }
            p.push_i(radius + 1);
            p.fetch_local(centre);
            fetch(p, *slot);
            p.host(hw::TILE_NUM);
            p.host(hw::TILE_DISTANCE);
            p.binary("sub");
            p.binary("mul");
            p.push_i(radius + 1);
            p.binary("div");
            p.push_i(EXPLOSION);
            self.hurt(p);
            p.place(&nobody);
        }
    }
}
