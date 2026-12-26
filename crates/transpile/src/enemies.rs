//! People whose factions are enemies fight each other (contracts 14.143).
//!
//! In the source an actor with "aggression" from 1 on attacks its enemies on
//! sight, whoever they are. Fallout 2's critters begin a fight only with the
//! player, or when a script says so, so the layer asks for it:
//!
//! - **Whom** is the records' and the scripts' word: two factions whose
//!   relation says "enemy" on either side, `SetEnemy` and `SetAlly` between
//!   two factions while the game runs ([`pair_global`]), and membership a
//!   script gives or takes.
//! - **Who is there** no word of the engine tells. Each faction somebody
//!   fights has a list of [`SLOTS`] globals ([`seat_global`]); its members
//!   that may meet an enemy take a seat in their own programs.
//! - **When**: only where the player sees one of the two, or one of the two
//!   sees him, because a fight anywhere on his floor draws him in.
//! - **Who is held back** neither begins nor joins ([`HOLDS_BACK`]); struck,
//!   he strikes back, which is the engine's own. "No combat alert" holds
//!   nobody a script has made very aggressive (contracts 14.200).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{FormKey, Global, GlobalPurpose, PlacedKind, SimId, SimKind, VarTy};
use crate::runtime_state as rt;

/// The seats of one faction's list. Who finds none free takes the one of the
/// member farthest from the player, when it is nearer than that.
pub const SLOTS: usize = 8;

/// The package flags of somebody who does not fight on his own account:
/// defensive combat, no combat alert. "Pretend in combat", "continue during
/// combat" and "no warning, no attack" (0x1000_0000) are not among them: the
/// source gives them to people it lets attack, the last to both sides of
/// battles that no script begins.
pub const HOLDS_BACK: u32 = DEFENSIVE | NO_ALERT;

/// Defensive combat.
const DEFENSIVE: u32 = 0x0040_0000;

/// No combat alert.
const NO_ALERT: u32 = 0x0800_0000;

/// The aggression from which on an actor is "very aggressive": it attacks
/// neutrals too.
pub const VERY: u8 = 2;

/// The reaction "enemy" of a faction's relation.
const ENEMY: u32 = 1;

fn global(sub: u32) -> SimId {
    SimId::new(SimKind::Global, FormKey::new("layer", 0), sub)
}

/// A seat of a list: the object that sits there, 0 nobody.
pub fn seat_global(list: usize, seat: usize) -> SimId {
    global(0x0005_0000 + (list * SLOTS + seat) as u32)
}

/// What scripts made of the relation of two factions, by the pair's place in
/// [`Enemies::pairs`]: the values of [`rt::hostility`].
pub fn pair_global(pair: usize) -> SimId {
    global(0x0006_0000 + pair as u32)
}

/// Whether the fight is one between others: 1 from its beginning by this rule
/// until the player himself aims at somebody or is aimed at.
pub fn others_global() -> SimId {
    global(0x0002_0313)
}

/// What this round of that fight has had: 1 somebody of it met the player,
/// 2 somebody of it aimed or moved.
pub fn met_global() -> SimId {
    global(0x0002_0314)
}

/// The global that says the last fight between others ended in a standstill:
/// for a whole round nobody of it had aimed at anybody nor moved.
pub fn still_global() -> SimId {
    global(0x0002_0315)
}

/// The game time of the last turn of a fight between others. A game loaded
/// within that fight goes on with it at that time; a map entered does not.
pub fn time_global() -> SimId {
    global(0x0002_0319)
}

/// Two factions, the lesser id first.
pub type Pair = (FormKey, FormKey);

/// The pair of `a` and `b`.
pub fn pair(a: &FormKey, b: &FormKey) -> Pair {
    if a <= b {
        (a.clone(), b.clone())
    } else {
        (b.clone(), a.clone())
    }
}

/// A faction the actor belongs to, or may.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    /// The faction.
    pub faction: FormKey,
    /// Whether the actor is a member by its record.
    pub member: bool,
    /// The faction's own list, when somebody fights it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<usize>,
    /// The lists of its enemies.
    pub foes: Vec<Foe>,
}

/// An enemy faction of a [`Side`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Foe {
    /// Its list.
    pub list: usize,
    /// Whether the records call the two enemies.
    pub enemy: bool,
    /// The pair's place in [`Enemies::pairs`], when a script changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<usize>,
}

/// Somebody who may meet an enemy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fighter {
    /// The aggression of the record.
    pub aggression: u8,
    /// Its factions that count, sorted.
    pub sides: Vec<Side>,
    /// The places in its packages of those that hold it back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<usize>,
    /// Those that do so only until a script makes it very aggressive
    /// ([`VERY`]), not among `held`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub until_very: Vec<usize>,
}

/// Everybody who may meet an enemy, and the lists.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Enemies {
    /// The factions with a list, sorted.
    pub lists: Vec<FormKey>,
    /// The pairs of factions a script sets, sorted.
    pub pairs: Vec<Pair>,
    /// By actor base.
    pub fighters: BTreeMap<FormKey, Fighter>,
}

impl Enemies {
    /// Whether nobody meets an enemy.
    pub fn is_empty(&self) -> bool {
        self.fighters.is_empty()
    }

    /// The place of the pair of `a` and `b`, when a script sets it.
    pub fn pair_of(&self, a: &FormKey, b: &FormKey) -> Option<usize> {
        self.pairs.binary_search(&pair(a, b)).ok()
    }
}

/// What the rule needs to know of one actor base.
#[derive(Debug, Clone, Default)]
pub struct Person {
    /// The aggression of the record.
    pub aggression: u8,
    /// Whether a script sets it.
    pub by_script: bool,
    /// Its factions, and whether the record says so.
    pub factions: BTreeSet<(FormKey, bool)>,
    /// The packages that hold it back.
    pub held: Vec<usize>,
    /// Those that do so until a script makes it very aggressive.
    pub until_very: Vec<usize>,
    /// The floors it stands on: map and elevation.
    pub floors: BTreeSet<(String, u8)>,
}

/// The factions of `person` that count here. Two that the records call enemies
/// say nothing of somebody who belongs to both: he would be the enemy of his
/// own people, and they stand beside him in peace.
fn counting<'a>(person: &'a Person, records: &BTreeSet<Pair>) -> Vec<&'a (FormKey, bool)> {
    let torn = |f: &FormKey| {
        person
            .factions
            .iter()
            .any(|(e, member)| *member && e != f && records.contains(&pair(f, e)))
    };
    person
        .factions
        .iter()
        .filter(|(f, member)| !(*member && torn(f)))
        .collect()
}

/// Who meets an enemy, from everybody placed, the records' enemy pairs and
/// the pairs a script sets. The pairs somebody else asks for are kept too.
pub fn find(
    people: &BTreeMap<FormKey, Person>,
    records: &BTreeSet<Pair>,
    scripted: &BTreeSet<Pair>,
    asked: &BTreeSet<Pair>,
) -> Enemies {
    let begins = |p: &Person| p.aggression > 0 || p.by_script;
    let enemies = |a: &FormKey, b: &FormKey| {
        let both = pair(a, b);
        records.contains(&both) || scripted.contains(&both)
    };
    let sides_of: BTreeMap<&FormKey, Vec<&(FormKey, bool)>> = people
        .iter()
        .map(|(base, person)| (base, counting(person, records)))
        .collect();
    let mut floors: BTreeMap<&(String, u8), Vec<&FormKey>> = BTreeMap::new();
    for (base, person) in people {
        for floor in &person.floors {
            floors.entry(floor).or_default().push(base);
        }
    }
    // Pairs of factions that meet, by who has them.
    let mut meets: BTreeMap<&FormKey, BTreeSet<Pair>> = BTreeMap::new();
    for bases in floors.values() {
        for (n, &a) in bases.iter().enumerate() {
            for &b in &bases[n + 1..] {
                let (one, two) = (&people[a], &people[b]);
                if !begins(one) && !begins(two) {
                    continue;
                }
                for (f, _) in &sides_of[a] {
                    for (e, _) in &sides_of[b] {
                        if f != e && enemies(f, e) {
                            meets.entry(a).or_default().insert(pair(f, e));
                            meets.entry(b).or_default().insert(pair(f, e));
                        }
                    }
                }
            }
        }
    }
    let met: BTreeSet<&Pair> = meets.values().flatten().collect();
    let lists: Vec<FormKey> = met
        .iter()
        .flat_map(|(a, b)| [a, b])
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let pairs: Vec<Pair> = scripted
        .iter()
        .filter(|p| met.contains(p) || asked.contains(p))
        .cloned()
        .collect();
    let place = |f: &FormKey| lists.binary_search(f).ok();
    let mut fighters = BTreeMap::new();
    for (&base, own) in &meets {
        let person = &people[base];
        let sides = sides_of[base]
            .iter()
            .filter_map(|(faction, member)| {
                let foes: Vec<Foe> = own
                    .iter()
                    .filter_map(|both| {
                        let other = match both {
                            (a, b) if a == faction => b,
                            (a, b) if b == faction => a,
                            _ => return None,
                        };
                        Some(Foe {
                            list: place(other)?,
                            enemy: records.contains(both),
                            pair: pairs.binary_search(both).ok(),
                        })
                    })
                    .collect();
                (!foes.is_empty()).then(|| Side {
                    faction: faction.clone(),
                    member: *member,
                    list: place(faction),
                    foes,
                })
            })
            .collect();
        fighters.insert(
            base.clone(),
            Fighter {
                aggression: person.aggression,
                sides,
                held: person.held.clone(),
                until_very: person.until_very.clone(),
            },
        );
    }
    Enemies {
        lists,
        pairs,
        fighters,
    }
}

/// The enemy pairs of the records, of either side's word.
fn records(pass: &Pass<'_>) -> BTreeSet<Pair> {
    pass.source
        .factions
        .iter()
        .flat_map(|(f, row)| {
            row.relations
                .iter()
                .filter(move |r| r.reaction == Some(ENEMY) && &r.other != f)
                .map(move |r| pair(f, &r.other))
        })
        .collect()
}

fn person(pass: &Pass<'_>, base: &FormKey) -> Option<Person> {
    let module = &*pass.module;
    let actor = module.actors.get(base)?;
    let mut factions: BTreeSet<(FormKey, bool)> = actor
        .factions
        .iter()
        .map(|(f, _)| (f.clone(), true))
        .collect();
    for (ordinal, faction) in module.runtime.factions.iter().enumerate() {
        if module
            .globals
            .contains_key(&rt::actor_member_global(base, ordinal))
            && !factions.contains(&(faction.clone(), true))
        {
            factions.insert((faction.clone(), false));
        }
    }
    let aggression = actor.ai.map_or(0, |ai| ai.aggression);
    let by_script = module.globals.contains_key(&rt::aggression_global(base));
    let (mut held, mut until_very) = (Vec::new(), Vec::new());
    let slots = module.runs.get(base).into_iter().flat_map(|run| &run.slots);
    for (n, slot) in slots.enumerate() {
        let flags = module.packages.get(&slot.package).map_or(0, |p| p.flags);
        if flags & HOLDS_BACK == 0 {
            continue;
        }
        // Very aggressive by its record is nobody's order to fight.
        if flags & DEFENSIVE == 0 && by_script && aggression < VERY {
            until_very.push(n);
        } else {
            held.push(n);
        }
    }
    Some(Person {
        aggression,
        by_script,
        factions,
        held,
        until_very,
        floors: BTreeSet::new(),
    })
}

/// Finds who meets an enemy, and allocates the lists and the pairs.
pub fn compile(pass: &mut Pass<'_>) {
    let player = rt::player_faction(pass);
    let mut people: BTreeMap<FormKey, Person> = BTreeMap::new();
    for object in pass.placed.values().flatten() {
        let (PlacedKind::Critter, Some(_), Some(base), false) =
            (object.kind, object.object_id, &object.base, object.body)
        else {
            continue;
        };
        if !people.contains_key(base) {
            let Some(found) = person(pass, base) else {
                continue;
            };
            people.insert(base.clone(), found);
        }
        if let Some(found) = people.get_mut(base) {
            found.floors.insert((object.map.clone(), object.elevation));
        }
    }
    // The player's own faction is the hostility rule's (spec 7.5).
    for found in people.values_mut() {
        found.factions.retain(|(f, _)| Some(f) != player.as_ref());
    }
    let scripted: BTreeSet<Pair> = pass.module.runtime.faction_pairs.iter().cloned().collect();
    // Who stands by the player asks for the ties to the factions he joins.
    let asked: BTreeSet<Pair> = pass
        .module
        .helpers
        .values()
        .flat_map(|h| &h.bonds)
        .chain(pass.module.guards.values().flatten())
        .chain(pass.module.tempers.values().flatten())
        .flat_map(|b| b.through.iter().map(|(his, _)| pair(&b.faction, his)))
        .collect();
    let found = find(&people, &records(pass), &scripted, &asked);
    if found.is_empty() && found.pairs.is_empty() {
        return;
    }
    let name = |pass: &Pass<'_>, f: &FormKey| {
        pass.source
            .factions
            .get(f)
            .and_then(|x| x.editor_id.clone())
            .unwrap_or_else(|| f.to_string())
    };
    let add = |pass: &mut Pass<'_>, id: SimId, name: String| {
        pass.module.globals.insert(
            id.clone(),
            Global {
                id,
                purpose: GlobalPurpose::Held,
                name,
                ty: VarTy::Int,
                initial: 0,
            },
        );
    };
    for (n, faction) in found.lists.iter().enumerate() {
        let label = name(pass, faction);
        for seat in 0..SLOTS {
            add(pass, seat_global(n, seat), format!("NEAR_{label}_{seat}"));
        }
    }
    for (n, (a, b)) in found.pairs.iter().enumerate() {
        let label = format!("BETWEEN_{}_{}", name(pass, a), name(pass, b));
        add(pass, pair_global(n), label);
    }
    if found.is_empty() {
        pass.module.enemies = found;
        return;
    }
    add(pass, others_global(), "FIGHT_OTHERS".to_owned());
    add(pass, met_global(), "FIGHT_MET".to_owned());
    add(pass, still_global(), "FIGHT_STILL".to_owned());
    add(pass, time_global(), "FIGHT_TIME".to_owned());
    crate::helpers::fight_globals(pass);
    pass.module.enemies = found;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(id: u32) -> FormKey {
        FormKey::new("t.esm", id)
    }

    fn who(aggression: u8, faction: u32, floor: (&str, u8)) -> Person {
        Person {
            aggression,
            factions: BTreeSet::from([(form(faction), true)]),
            floors: BTreeSet::from([(floor.0.to_owned(), floor.1)]),
            ..Person::default()
        }
    }

    fn enemies(people: Vec<Person>, records: &[(u32, u32)], scripted: &[(u32, u32)]) -> Enemies {
        let people = people
            .into_iter()
            .enumerate()
            .map(|(n, p)| (form(100 + n as u32), p))
            .collect();
        let pairs = |all: &[(u32, u32)]| {
            all.iter()
                .map(|(a, b)| pair(&form(*a), &form(*b)))
                .collect()
        };
        find(&people, &pairs(records), &pairs(scripted), &BTreeSet::new())
    }

    #[test]
    fn two_enemies_on_one_floor_meet() {
        let e = enemies(
            vec![who(1, 1, ("a", 0)), who(0, 2, ("a", 0))],
            &[(2, 1)],
            &[],
        );
        assert_eq!(e.lists, [form(1), form(2)]);
        assert!(e.pairs.is_empty());
        // Who never begins sits in a list too: it is somebody to fight.
        let calm = &e.fighters[&form(101)];
        assert_eq!(calm.sides[0].list, Some(1));
        assert_eq!(calm.sides[0].foes[0].list, 0);
        assert!(calm.sides[0].foes[0].enemy);
    }

    #[test]
    fn nobody_meets_on_another_floor_or_map() {
        for other in [("a", 1), ("b", 0)] {
            let e = enemies(vec![who(1, 1, ("a", 0)), who(1, 2, other)], &[(1, 2)], &[]);
            assert!(e.is_empty(), "{other:?}");
        }
    }

    #[test]
    fn neutrals_and_two_who_never_begin_stay_out() {
        let floor = ("a", 0);
        assert!(enemies(vec![who(3, 1, floor), who(3, 2, floor)], &[], &[]).is_empty());
        let calm = || vec![who(0, 1, floor), who(0, 2, floor)];
        assert!(enemies(calm(), &[(1, 2)], &[]).is_empty());
        // Unless a script gives one of them aggression.
        let mut one = calm();
        one[0].by_script = true;
        assert_eq!(enemies(one, &[(1, 2)], &[]).fighters.len(), 2);
    }

    #[test]
    fn a_pair_a_script_sets_counts_though_the_records_are_silent() {
        let floor = ("a", 0);
        let e = enemies(
            vec![who(1, 1, floor), who(1, 2, floor)],
            &[],
            &[(2, 1), (8, 9)],
        );
        // The pair nobody meets by has no global.
        assert_eq!(e.pairs, [pair(&form(1), &form(2))]);
        let foe = &e.fighters[&form(100)].sides[0].foes[0];
        assert!(!foe.enemy);
        assert_eq!(foe.pair, Some(0));
        assert_eq!(e.pair_of(&form(2), &form(1)), Some(0));
        assert_eq!(e.pair_of(&form(8), &form(9)), None);
    }

    #[test]
    fn who_belongs_to_two_enemies_is_nobodys_enemy_by_them() {
        // An officer among his own, in a second faction that is their enemy.
        let floor = ("a", 0);
        let officer = |by_record| {
            let mut one = who(1, 1, floor);
            one.factions.insert((form(2), by_record));
            one.factions.insert((form(4), true));
            one
        };
        let all = [(1, 2), (3, 4)];
        assert!(enemies(vec![who(1, 1, floor), officer(true)], &all, &[]).is_empty());
        // His other factions count as before.
        let e = enemies(vec![who(1, 3, floor), officer(true)], &all, &[]);
        assert_eq!(e.fighters[&form(101)].sides.len(), 1);
        // A faction he joins only while the game runs is no slip of the record.
        let e = enemies(vec![who(1, 1, floor), officer(false)], &all, &[]);
        assert_eq!(e.fighters.len(), 2);
    }

    #[test]
    fn who_pretends_to_fight_is_not_held_back() {
        assert_eq!(HOLDS_BACK & (0x0200_0000 | 0x0400_0000 | 0x1000_0000), 0);
        for flag in [0x0040_0000, 0x0800_0000] {
            assert_ne!(HOLDS_BACK & flag, 0);
        }
    }

    #[test]
    fn the_numbers_of_seats_and_pairs_do_not_meet() {
        assert!(seat_global(200, SLOTS - 1) < pair_global(0));
        assert!(still_global() < seat_global(0, 0));
    }
}
