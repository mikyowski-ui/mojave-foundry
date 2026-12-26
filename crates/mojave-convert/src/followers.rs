//! Where somebody comes along with the one they follow (contracts 14.127).
//!
//! A person who follows another belongs on a map of that one's when the
//! follow package can hold while the leader is there. That is decided from
//! the records: the conditions of the follow package and of what brings the
//! leader there (a package, a stage's script), the packages that go before
//! each, their hours and days, and the values the scripts ever give a quest's
//! variables. What the records do not decide gives no copy and is reported.
//!
//! The question is whether a set of clauses has a solution ([`solvable`]).
//! Each clause is a choice of conjunctions, each literal limits one variable
//! ([`Var`]) and the variables are otherwise free.

use std::collections::{BTreeMap, BTreeSet};

/// What a condition asks about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Var {
    /// A quest's stage.
    Stage(String),
    /// Whether a quest's stage was ever reached.
    Done(String, u32),
    /// A quest's variable, by its index.
    Quest(String, u32),
    /// Whether a quest runs, or is completed, by the function that asks.
    Runs(String, u32),
    /// The hour, 0 to 23.
    Hour,
    /// The day of the week, 0 to 6.
    Day,
    /// Whether something is so.
    Flag(String),
    /// Any other number.
    Other(String),
}

impl Var {
    /// The quest it belongs to.
    fn quest(&self) -> Option<&str> {
        match self {
            Self::Stage(q) | Self::Done(q, _) | Self::Quest(q, _) | Self::Runs(q, _) => Some(q),
            _ => None,
        }
    }
}

/// A comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
}

impl Op {
    /// The comparison as the records spell it.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "==" => Self::Eq,
            "!=" => Self::Ne,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            _ => return None,
        })
    }

    /// Whether `a` compares so with `b`.
    pub fn holds(self, a: f64, b: f64) -> bool {
        match self {
            Self::Eq => a == b,
            Self::Ne => a != b,
            Self::Lt => a < b,
            Self::Le => a <= b,
            Self::Gt => a > b,
            Self::Ge => a >= b,
        }
    }

    fn not(self) -> Self {
        match self {
            Self::Eq => Self::Ne,
            Self::Ne => Self::Eq,
            Self::Lt => Self::Ge,
            Self::Le => Self::Gt,
            Self::Gt => Self::Le,
            Self::Ge => Self::Lt,
        }
    }
}

/// One statement about one variable.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// Known to be so, or not.
    Known(bool),
    /// A comparison with a number.
    Compare(Var, Op, f64),
    /// One of these (`true`), or none of them.
    Within(Var, BTreeSet<u32>, bool),
}

impl Literal {
    fn not(&self) -> Self {
        match self {
            Self::Known(b) => Self::Known(!b),
            Self::Compare(v, op, n) => Self::Compare(v.clone(), op.not(), *n),
            Self::Within(v, set, within) => Self::Within(v.clone(), set.clone(), !within),
        }
    }

    fn var(&self) -> Option<&Var> {
        match self {
            Self::Known(_) => None,
            Self::Compare(v, ..) | Self::Within(v, ..) => Some(v),
        }
    }

    fn allows(&self, n: f64) -> bool {
        match self {
            Self::Known(b) => *b,
            Self::Compare(_, op, x) => op.holds(n, *x),
            Self::Within(_, set, within) => set.iter().any(|x| f64::from(*x) == n) == *within,
        }
    }
}

/// One of these conjunctions holds.
pub type Clause = Vec<Vec<Literal>>;

/// What the scripts say about quests.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// A quest whose first stage only a stage of one other quest sets: that
    /// quest and its lowest such stage.
    pub begun_by: BTreeMap<String, (String, u32)>,
    /// The values scripts give a quest's variable, 0 included; a variable
    /// set to anything but a plain number is not here.
    pub values: BTreeMap<(String, u32), Vec<f64>>,
}

impl Facts {
    /// The quests of `of` and those they were begun by.
    fn roots(&self, of: &BTreeSet<String>) -> BTreeSet<String> {
        let mut all = of.clone();
        let mut open: Vec<String> = of.iter().cloned().collect();
        while let Some(q) = open.pop() {
            if let Some((by, _)) = self.begun_by.get(&q)
                && all.insert(by.clone())
            {
                open.push(by.clone());
            }
        }
        all
    }
}

/// The values still open to each variable.
type Open = BTreeMap<Var, Vec<f64>>;

/// How many partial solutions are looked at before the question is given up.
const TRIES: usize = 20_000;

/// Whether the clauses can hold together; `None` when that took too long.
pub fn solvable(clauses: &[Clause], facts: &Facts) -> Option<bool> {
    let mut points: BTreeMap<Var, Vec<f64>> = BTreeMap::new();
    let mut point = |v: &Var, n: f64| points.entry(v.clone()).or_default().push(n);
    let mut rules: Vec<Clause> = clauses.to_vec();
    let mut quests: Vec<String> = Vec::new();
    for literal in clauses.iter().flatten().flatten() {
        if let Literal::Compare(v, _, n) = literal {
            point(v, *n);
        }
        match literal.var() {
            Some(v @ Var::Done(q, stage)) => {
                // Who reached a stage is there or further on.
                let at = Var::Stage(q.clone());
                point(&at, f64::from(*stage));
                quests.push(q.clone());
                rules.push(vec![
                    vec![Literal::Compare(v.clone(), Op::Eq, 0.0)],
                    vec![Literal::Compare(at, Op::Ge, f64::from(*stage))],
                ]);
            }
            Some(Var::Stage(q)) => quests.push(q.clone()),
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(q) = quests.pop() {
        if !seen.insert(q.clone()) {
            continue;
        }
        if let Some((by, stage)) = facts.begun_by.get(&q) {
            let (own, theirs) = (Var::Stage(q), Var::Stage(by.clone()));
            point(&own, 0.0);
            point(&theirs, f64::from(*stage));
            rules.push(vec![
                vec![Literal::Compare(own, Op::Le, 0.0)],
                vec![Literal::Compare(theirs, Op::Ge, f64::from(*stage))],
            ]);
            quests.push(by.clone());
        }
    }
    let mut open: Open = points
        .into_iter()
        .map(|(v, compared)| {
            let values = match &v {
                Var::Done(..) | Var::Flag(_) | Var::Runs(..) => vec![0.0, 1.0],
                Var::Quest(q, i) => facts
                    .values
                    .get(&(q.clone(), *i))
                    .cloned()
                    .unwrap_or_else(|| samples(compared, false)),
                Var::Stage(_) => samples(compared, true),
                _ => samples(compared, false),
            };
            (v, values)
        })
        .collect();
    open.insert(Var::Hour, (0..24).map(f64::from).collect());
    open.insert(Var::Day, (0..7).map(f64::from).collect());
    search(&rules.iter().collect::<Vec<_>>(), open, &mut 0)
}

/// Values enough to tell every case apart: 0, the numbers compared with, one
/// between each two neighbours and one past each end. None below 0; only
/// whole ones when `whole`.
fn samples(mut compared: Vec<f64>, whole: bool) -> Vec<f64> {
    compared.push(0.0);
    compared.sort_by(f64::total_cmp);
    compared.dedup();
    let mut out = compared.clone();
    out.extend(compared.windows(2).map(|w| {
        let middle = (w[0] + w[1]) / 2.0;
        if whole { middle.floor() } else { middle }
    }));
    out.extend(compared.last().map(|n| n.floor() + 1.0));
    out.retain(|n| *n >= 0.0);
    out.sort_by(f64::total_cmp);
    out.dedup();
    out
}

/// `open` with every literal of `all` taken into account.
fn limited(open: &Open, all: &[Literal]) -> Option<Open> {
    let mut open = open.clone();
    for literal in all {
        match literal.var() {
            None if !literal.allows(0.0) => return None,
            None => {}
            Some(v) => {
                let values = open.get_mut(v)?;
                values.retain(|n| literal.allows(*n));
                if values.is_empty() {
                    return None;
                }
            }
        }
    }
    Some(open)
}

/// The clause with the fewest ways first.
fn search(rules: &[&Clause], mut open: Open, tries: &mut usize) -> Option<bool> {
    let mut left = rules.to_vec();
    loop {
        *tries += 1;
        if *tries > TRIES {
            return None;
        }
        let mut best: Option<(usize, Vec<Open>)> = None;
        let mut rest = Vec::new();
        for clause in left {
            let ways: Vec<Open> = clause.iter().filter_map(|c| limited(&open, c)).collect();
            if ways.is_empty() {
                return Some(false);
            }
            // It holds whatever the rest comes to.
            if ways.contains(&open) {
                continue;
            }
            if best.as_ref().is_none_or(|(_, w)| ways.len() < w.len()) {
                best = Some((rest.len(), ways));
            }
            rest.push(clause);
        }
        let Some((at, mut ways)) = best else {
            return Some(true);
        };
        rest.remove(at);
        left = rest;
        if ways.len() == 1 {
            open = ways.remove(0);
            continue;
        }
        for way in ways {
            match search(&left, way, tries) {
                Some(false) => {}
                other => return other,
            }
        }
        return Some(false);
    }
}

/// A condition of a package.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    /// About anything but where somebody is.
    Is(Literal),
    /// Whether `who` is on one of the maps (of a cell or a worldspace).
    On {
        /// The person's placed reference.
        who: String,
        /// The maps.
        maps: BTreeSet<usize>,
        /// Whether the condition holds when they are not on one, and when
        /// they are.
        holds: [bool; 2],
        /// What it is when that person is neither of the two.
        else_: Literal,
    },
}

/// Where a package leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leads {
    /// To these maps (none: nowhere a map shows).
    To(BTreeSet<usize>),
    /// Nowhere: they stay where they are.
    Stay,
    /// To somebody who is on several maps in turn.
    Beside(BTreeSet<usize>),
}

/// A package, as far as it matters here.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    /// Its editor id or form, for the report.
    pub name: String,
    /// Whom it follows or keeps company, by placed reference.
    pub follows: Option<String>,
    /// Its conditions: every group holds, by one of its members.
    pub conditions: Vec<Vec<Condition>>,
    /// The hours it is for; none means any.
    pub hours: Option<BTreeSet<u32>>,
    /// The days it is for; none means any.
    pub days: Option<BTreeSet<u32>>,
    /// Where it leads.
    pub leads: Leads,
}

/// A script's move of a person.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    /// Who moves them, for the report.
    pub name: String,
    /// The maps.
    pub to: BTreeSet<usize>,
    /// What is known to hold then; `None` when nothing is.
    pub when: Option<Vec<Clause>>,
    /// The package a script gives them, when it is that.
    pub package: Option<Package>,
}

/// A placed person.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    /// The placed reference.
    pub reference: String,
    /// The map they were placed on.
    pub home: Option<usize>,
    /// The maps they have an object on.
    pub maps: BTreeSet<usize>,
    /// Their packages, the first that holds is run.
    pub packages: Vec<Package>,
    /// Scripts' moves.
    pub moves: Vec<Move>,
}

/// What the records say about a follower at a place of the leader's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// They can be there together.
    Along,
    /// Not decided.
    Open,
    /// Never.
    Never,
    /// A visit at set hours.
    Visit,
}

/// One answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The follower.
    pub who: String,
    /// The leader.
    pub leader: String,
    /// The map.
    pub map: usize,
    /// The answer.
    pub verdict: Verdict,
    /// Why, for the report.
    pub because: String,
}

/// The clauses of a package with `pair` together on `map`.
fn holds(package: &Package, map: usize, pair: [&str; 2]) -> Vec<Clause> {
    let mut out: Vec<Clause> = package
        .conditions
        .iter()
        .map(|group| {
            group
                .iter()
                .map(|c| {
                    vec![match c {
                        Condition::Is(l) => l.clone(),
                        Condition::On {
                            who, maps, holds, ..
                        } if pair.contains(&who.as_str()) => {
                            Literal::Known(holds[usize::from(maps.contains(&map))])
                        }
                        Condition::On { else_, .. } => else_.clone(),
                    }]
                })
                .collect()
        })
        .collect();
    for (var, set) in [(Var::Hour, &package.hours), (Var::Day, &package.days)] {
        if let Some(set) = set {
            out.push(vec![vec![Literal::Within(var, set.clone(), true)]]);
        }
    }
    out
}

/// The clause that the package does not hold: all of one group fail.
fn fails(package: &Package, map: usize, pair: [&str; 2]) -> Clause {
    holds(package, map, pair)
        .iter()
        .map(|group| group.iter().flatten().map(Literal::not).collect())
        .collect()
}

/// The quests clauses speak of.
fn quests(clauses: &[Clause]) -> BTreeSet<String> {
    let literals = clauses.iter().flatten().flatten();
    literals
        .filter_map(|l| l.var()?.quest().map(str::to_owned))
        .collect()
}

/// A reason for somebody to be on a map.
#[derive(Debug, Clone)]
struct Reason {
    /// What holds then; `None` when that is not known.
    when: Option<Vec<Clause>>,
    /// The quests that bring them there.
    quests: BTreeSet<String>,
    text: String,
}

/// Why `person` can be on `map`, `other` with them.
fn reasons(person: &Person, map: usize, other: &str) -> Vec<Reason> {
    let pair = [person.reference.as_str(), other];
    let before = |i: usize| person.packages[..i].iter().map(|p| fails(p, map, pair));
    let at_home = person.home == Some(map);
    let known = |own: Vec<Clause>, rest: Vec<Clause>, text: String| Reason {
        quests: quests(&own),
        when: Some(own.into_iter().chain(rest).collect()),
        text,
    };
    let unknown = |text: String| Reason {
        when: None,
        quests: BTreeSet::new(),
        text,
    };
    let mut out = Vec::new();
    for (i, package) in person.packages.iter().enumerate() {
        if package.follows.is_some() {
            continue;
        }
        let name = &package.name;
        match &package.leads {
            Leads::To(maps) if maps.contains(&map) => out.push(known(
                holds(package, map, pair),
                before(i).collect(),
                name.clone(),
            )),
            Leads::Stay if at_home && person.maps.len() > 1 => {
                out.push(unknown(format!("{name}, stays where they are")));
            }
            Leads::Stay if at_home => out.push(known(
                holds(package, map, pair),
                before(i).collect(),
                format!("at home, {name}"),
            )),
            Leads::Beside(maps) if maps.contains(&map) => {
                out.push(unknown(format!("{name}, beside somebody who moves")));
            }
            _ => {}
        }
    }
    if at_home {
        out.push(known(
            Vec::new(),
            before(person.packages.len()).collect(),
            "at home, no package".to_owned(),
        ));
    }
    for m in person.moves.iter().filter(|m| m.to.contains(&map)) {
        let Some(when) = &m.when else {
            out.push(unknown(format!("moved by {}", m.name)));
            continue;
        };
        let mut own = when.clone();
        let rest = match &m.package {
            Some(p) => {
                own.extend(holds(p, map, pair));
                Vec::new()
            }
            // A package that leads elsewhere takes them away again.
            None => person
                .packages
                .iter()
                .filter(
                    |p| matches!(&p.leads, Leads::To(to) if !to.is_empty() && !to.contains(&map)),
                )
                .map(|p| fails(p, map, pair))
                .collect(),
        };
        out.push(known(own, rest, format!("moved by {}", m.name)));
    }
    out
}

/// How many reasons of a leader's are handed on to those who follow the
/// follower.
const HANDED_ON: usize = 3;

/// Every place a leader has and a follower lacks, with the answer. A place
/// somebody gets here counts for those who follow them.
pub fn along(people: &[Person], facts: &Facts) -> Vec<Answer> {
    let by_reference: BTreeMap<&str, usize> = people
        .iter()
        .enumerate()
        .map(|(i, p)| (p.reference.as_str(), i))
        .collect();
    let mut gained: Vec<BTreeMap<usize, Vec<Reason>>> = vec![BTreeMap::new(); people.len()];
    let mut answers: BTreeMap<(usize, usize), Answer> = BTreeMap::new();
    loop {
        let mut grown = false;
        for (w, person) in people.iter().enumerate() {
            for (i, package) in person.packages.iter().enumerate() {
                let Some(&l) = package
                    .follows
                    .as_deref()
                    .and_then(|r| by_reference.get(r))
                    .filter(|l| **l != w)
                else {
                    continue;
                };
                let leader = &people[l];
                let mut maps = leader.maps.clone();
                maps.extend(gained[l].keys());
                for map in maps {
                    let key = (w, map);
                    let known = answers.get(&key).map(|a| a.verdict);
                    if person.maps.contains(&map) || known == Some(Verdict::Along) {
                        continue;
                    }
                    let (verdict, because, reason) = if package.hours.is_some() {
                        (Verdict::Visit, package.name.clone(), Vec::new())
                    } else {
                        together(person, i, leader, map, gained[l].get(&map), facts)
                    };
                    if known.is_some_and(|k| k <= verdict) {
                        continue;
                    }
                    if verdict == Verdict::Along {
                        gained[w].insert(map, reason);
                        grown = true;
                    }
                    answers.insert(
                        key,
                        Answer {
                            who: person.reference.clone(),
                            leader: leader.reference.clone(),
                            map,
                            verdict,
                            because: format!("{}: {because}", package.name),
                        },
                    );
                }
            }
        }
        if !grown {
            break;
        }
    }
    answers.into_values().collect()
}

/// Whether the follow package `i` of `person` can hold while `leader` is on
/// `map`; why; and the reasons of `person` to be there then.
fn together(
    person: &Person,
    i: usize,
    leader: &Person,
    map: usize,
    gained: Option<&Vec<Reason>>,
    facts: &Facts,
) -> (Verdict, String, Vec<Reason>) {
    let pair = [person.reference.as_str(), leader.reference.as_str()];
    let follow = holds(&person.packages[i], map, pair);
    let about = quests(&follow);
    let mut mine = follow;
    mine.extend(person.packages[..i].iter().map(|p| fails(p, map, pair)));
    if solvable(&mine, facts) == Some(false) {
        return (Verdict::Never, "never holds there".to_owned(), Vec::new());
    }
    let (mut yes, mut open, mut never) = (Vec::new(), Vec::new(), Vec::new());
    let mut all = reasons(leader, map, &person.reference);
    all.extend(gained.into_iter().flatten().cloned());
    for reason in all {
        let Some(when) = &reason.when else {
            open.push(reason.text);
            continue;
        };
        let both: Vec<Clause> = when.iter().chain(&mine).cloned().collect();
        // Two quests that nothing connects may run at the same time or not.
        let apart = !about.is_empty()
            && facts.roots(&about).is_disjoint(&reason.quests)
            && facts.roots(&reason.quests).is_disjoint(&about);
        match solvable(&both, facts) {
            Some(false) => never.push(reason.text),
            Some(true) if !apart => yes.push(Reason {
                when: Some(both),
                quests: reason.quests.union(&about).cloned().collect(),
                text: reason.text,
            }),
            _ => open.push(format!("{} (another quest)", reason.text)),
        }
    }
    let some = |mut list: Vec<String>| {
        list.dedup();
        list.truncate(HANDED_ON);
        list.join("; ")
    };
    if !yes.is_empty() {
        yes.truncate(HANDED_ON);
        let texts = yes.iter().map(|r| r.text.clone()).collect();
        (Verdict::Along, some(texts), yes)
    } else if !open.is_empty() || never.is_empty() {
        (Verdict::Open, some(open), Vec::new())
    } else {
        (Verdict::Never, some(never), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(quest: &str, op: Op, n: f64) -> Literal {
        Literal::Compare(Var::Stage(quest.to_owned()), op, n)
    }

    fn done(quest: &str, n: u32, so: f64) -> Literal {
        Literal::Compare(Var::Done(quest.to_owned(), n), Op::Eq, so)
    }

    fn one(literal: Literal) -> Clause {
        vec![vec![literal]]
    }

    fn can(clauses: &[Clause]) -> bool {
        solvable(clauses, &Facts::default()).unwrap()
    }

    /// A package with no condition that leads to `maps`.
    fn to(name: &str, maps: &[usize]) -> Package {
        Package {
            name: name.to_owned(),
            follows: None,
            conditions: Vec::new(),
            hours: None,
            days: None,
            leads: Leads::To(maps.iter().copied().collect()),
        }
    }

    fn follow(whom: &str) -> Package {
        Package {
            follows: Some(whom.to_owned()),
            leads: Leads::Stay,
            ..to("follow", &[])
        }
    }

    fn when(mut package: Package, literals: &[Literal]) -> Package {
        package
            .conditions
            .extend(literals.iter().map(|l| vec![Condition::Is(l.clone())]));
        package
    }

    /// Somebody of map `home` with objects on `maps`.
    fn person(who: &str, home: usize, maps: &[usize], packages: Vec<Package>) -> Person {
        Person {
            reference: who.to_owned(),
            home: Some(home),
            maps: maps.iter().copied().collect(),
            packages,
            moves: Vec::new(),
        }
    }

    fn verdict(people: &[Person], facts: &Facts, who: &str, map: usize) -> Option<Verdict> {
        along(people, facts)
            .into_iter()
            .find(|a| a.who == who && a.map == map)
            .map(|a| a.verdict)
    }

    #[test]
    fn a_stage_is_a_whole_number_and_done_means_there_or_further() {
        assert!(can(&[
            one(stage("q", Op::Gt, 10.0)),
            one(stage("q", Op::Lt, 12.0))
        ]));
        assert!(!can(&[
            one(stage("q", Op::Gt, 10.0)),
            one(stage("q", Op::Lt, 11.0))
        ]));
        assert!(!can(&[
            one(done("q", 30, 1.0)),
            one(stage("q", Op::Lt, 30.0))
        ]));
        assert!(can(&[
            one(done("q", 30, 0.0)),
            one(stage("q", Op::Lt, 30.0))
        ]));
        // A variable that is no stage may lie between.
        let timer = |op, n| one(Literal::Compare(Var::Other("t".into()), op, n));
        assert!(can(&[timer(Op::Gt, 10.0), timer(Op::Lt, 11.0)]));
    }

    #[test]
    fn a_variable_has_only_the_values_scripts_give_it() {
        let is = |n| one(Literal::Compare(Var::Quest("q".into(), 1), Op::Eq, n));
        let mut facts = Facts::default();
        assert_eq!(solvable(&[is(3.0)], &facts), Some(true));
        facts.values.insert(("q".into(), 1), vec![0.0, 1.0]);
        assert_eq!(solvable(&[is(3.0)], &facts), Some(false));
        assert_eq!(solvable(&[is(1.0)], &facts), Some(true));
    }

    #[test]
    fn a_begun_quest_says_how_far_the_one_before_it_is() {
        let both = [
            one(stage("late", Op::Ge, 10.0)),
            one(stage("early", Op::Lt, 50.0)),
        ];
        let mut facts = Facts::default();
        assert_eq!(solvable(&both, &facts), Some(true));
        facts.begun_by.insert("late".into(), ("early".into(), 50));
        assert_eq!(solvable(&both, &facts), Some(false));
    }

    #[test]
    fn he_comes_along_where_both_can_hold() {
        let q = |op, n| stage("q", op, n);
        let leader = |at| person("l", 0, &[0, 1], vec![when(to("there", &[1]), &[at])]);
        let him = person("f", 0, &[0], vec![when(follow("l"), &[q(Op::Ge, 20.0)])]);
        let none = Facts::default();
        let people = [him.clone(), leader(q(Op::Eq, 30.0))];
        assert_eq!(verdict(&people, &none, "f", 1), Some(Verdict::Along));
        let people = [him, leader(q(Op::Lt, 20.0))];
        assert_eq!(verdict(&people, &none, "f", 1), Some(Verdict::Never));
    }

    #[test]
    fn a_package_before_it_that_always_holds_keeps_him() {
        let leader = person("l", 0, &[0, 1], vec![to("there", &[1])]);
        let him = person("f", 0, &[0], vec![to("guard", &[0]), follow("l")]);
        let people = [him, leader];
        assert_eq!(
            verdict(&people, &Facts::default(), "f", 1),
            Some(Verdict::Never)
        );
    }

    #[test]
    fn a_leader_whose_place_never_comes_up_takes_nobody_there() {
        let leader = person("l", 0, &[0, 1], vec![to("home", &[0]), to("there", &[1])]);
        let people = [person("f", 0, &[0], vec![follow("l")]), leader];
        assert_eq!(
            verdict(&people, &Facts::default(), "f", 1),
            Some(Verdict::Never)
        );
    }

    #[test]
    fn quests_nothing_connects_leave_it_open() {
        let leader = person(
            "l",
            0,
            &[0, 1],
            vec![when(to("t", &[1]), &[stage("a", Op::Ge, 1.0)])],
        );
        let him = person(
            "f",
            0,
            &[0],
            vec![when(follow("l"), &[stage("b", Op::Ge, 1.0)])],
        );
        let people = [him, leader];
        let mut facts = Facts::default();
        assert_eq!(verdict(&people, &facts, "f", 1), Some(Verdict::Open));
        // One begun by the other is a connection.
        facts.begun_by.insert("b".into(), ("a".into(), 5));
        assert_eq!(verdict(&people, &facts, "f", 1), Some(Verdict::Along));
    }

    #[test]
    fn a_visit_at_set_hours_is_no_company() {
        let leader = person("l", 0, &[0, 1], vec![to("there", &[1])]);
        let mut visit = follow("l");
        visit.hours = Some((8..12).collect());
        let people = [person("f", 0, &[0], vec![visit]), leader];
        assert_eq!(
            verdict(&people, &Facts::default(), "f", 1),
            Some(Verdict::Visit)
        );
    }

    #[test]
    fn who_follows_a_follower_comes_too() {
        let leader = person("l", 0, &[0, 1], vec![to("there", &[1])]);
        let second = person("s", 0, &[0], vec![follow("l")]);
        let third = person("a", 0, &[0], vec![follow("s")]);
        let people = [third, second, leader];
        let none = Facts::default();
        assert_eq!(verdict(&people, &none, "s", 1), Some(Verdict::Along));
        assert_eq!(verdict(&people, &none, "a", 1), Some(Verdict::Along));
    }

    #[test]
    fn a_condition_on_the_place_is_asked_of_that_place() {
        let mut only = follow("l");
        only.conditions.push(vec![Condition::On {
            who: "l".into(),
            maps: BTreeSet::from([1]),
            holds: [false, true],
            else_: Literal::Known(true),
        }]);
        let leader = person("l", 0, &[0, 1, 2], vec![to("both", &[1, 2])]);
        let people = [person("f", 0, &[0], vec![only]), leader];
        let none = Facts::default();
        assert_eq!(verdict(&people, &none, "f", 1), Some(Verdict::Along));
        assert_eq!(verdict(&people, &none, "f", 2), Some(Verdict::Never));
    }

    #[test]
    fn a_script_without_a_stage_or_somebody_who_moves_leaves_it_open() {
        let him = person("f", 0, &[0], vec![follow("l")]);
        let mut leader = person("l", 0, &[0, 1], vec![to("home", &[0])]);
        leader.moves.push(Move {
            name: "a timer".into(),
            to: BTreeSet::from([1]),
            when: None,
            package: None,
        });
        let none = Facts::default();
        let people = [him.clone(), leader];
        assert_eq!(verdict(&people, &none, "f", 1), Some(Verdict::Open));
        let mut beside = to("beside", &[]);
        beside.leads = Leads::Beside(BTreeSet::from([0, 1]));
        let people = [him, person("l", 0, &[0, 1], vec![beside])];
        assert_eq!(verdict(&people, &none, "f", 1), Some(Verdict::Open));
    }

    #[test]
    fn a_stage_that_moves_the_leader_counts_unless_a_package_takes_them_off() {
        let him = person("f", 0, &[0], vec![follow("l")]);
        let moved = |packages| {
            let mut leader = person("l", 0, &[0, 1], packages);
            leader.moves.push(Move {
                name: "stage 40".into(),
                to: BTreeSet::from([1]),
                when: Some(vec![one(stage("q", Op::Ge, 40.0))]),
                package: None,
            });
            [him.clone(), leader]
        };
        let none = Facts::default();
        let stay = Package {
            leads: Leads::Stay,
            ..to("wait", &[])
        };
        assert_eq!(
            verdict(&moved(vec![stay]), &none, "f", 1),
            Some(Verdict::Along)
        );
        assert_eq!(
            verdict(&moved(vec![to("home", &[0])]), &none, "f", 1),
            Some(Verdict::Never)
        );
    }
}
