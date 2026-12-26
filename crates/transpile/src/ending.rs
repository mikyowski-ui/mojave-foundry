//! The endgame slides (contracts 11.18): what the source's ending scripts
//! show, as the slides of the engine's endgame slideshow.
//!
//! Two shapes are found from the scripts alone, never from quest, topic or
//! form ids:
//!
//! - **A narrated chain.** A `SayToDone <topic>` block that `SayTo`s further
//!   topics links them, and a `SwapTexture` of an `interface\endgame\`
//!   texture names a slide's picture (in the block, before the `SayTo` it
//!   leads to, or in the line's own result script). A topic that starts
//!   such a chain (a `SayToDone` key no block leads to, whose chain shows a
//!   picture) gives one [`Chain`]: each topic of the walk is a [`Slot`],
//!   whose lines are the topic's INFOs, with the ways that lead to it and
//!   what each needs (the `If` arms its `SayTo` stands in). A slot comes
//!   after every slot that leads to it. Code generation lowers the `SayTo`
//!   of the start topic to walking the slots in that order: one that is
//!   reached picks its line by its speaker-folded condition into the slot's
//!   global; then the slideshow.
//! - **A video sequence.** Each `PlayBink "<name>"` is a [`Bink`] with a
//!   flag global, in first-play order; the call sets the flag, and
//!   `ExitGame` after it requests the slideshow.
//!
//! [`Endings::slides`] lists the slides in show order with their art and
//! narration stems, for `endgame.txt`, the subtitles and the art manifest.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{
    Block, Call, Expr, FormKey, Func, Global, GlobalPurpose, SimId, SimKind, Stmt, VarRef, VarTy,
    global_name,
};

/// The `sub` of a slot's global (keyed on the slot's topic).
const SLOT_SUB: u32 = 0x00e0_0001;
/// The first `sub` of a video flag (keyed on the converter's form).
const BINK_SUB: u32 = 0x00e1_0000;
/// The texture folder that marks a slide picture.
const SLIDE_FOLDER: &str = "interface\\endgame\\";

/// The endgame slides of the module. Empty when no script shows any.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Endings {
    /// Narrated chains, by start topic.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<Chain>,
    /// Played videos, in first-play order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binks: Vec<Bink>,
}

/// One narrated chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chain {
    /// The topic whose `SayTo` starts it.
    pub start: SimId,
    /// Its slots in narration order.
    pub slots: Vec<Slot>,
}

/// One topic of a chain: one of its lines is said, if the chain reaches it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// The topic.
    pub topic: SimId,
    /// Its editor id.
    pub editor_id: String,
    /// The global holding the said line's 1-based index (0: not reached,
    /// -1: reached, but no line holds).
    pub global: SimId,
    /// What leads to it (empty for the start, which is always said).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<Way>,
    /// The topic's lines, in topic order.
    pub lines: Vec<Line>,
}

/// One `SayTo` that leads to a slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Way {
    /// The slot whose `SayToDone` block says it: an earlier one of the
    /// chain.
    pub from: usize,
    /// What must hold there, in order: each test and whether it is true.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<(Expr, bool)>,
}

/// One line of a slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// The INFO.
    pub info: SimId,
    /// Its slide picture (the source texture path, lower case, `/`), or
    /// none (a placeholder still).
    pub picture: Option<String>,
}

/// One played video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bink {
    /// The file as named, lower case (`b01.bik`).
    pub file: String,
    /// Its flag global (1 once played).
    pub global: SimId,
}

/// One slide in show order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slide {
    /// The global the row tests.
    pub global: SimId,
    /// The value it must hold.
    pub value: i32,
    /// The art stem (`art/intrface/<stem>.frm`), shared by slides with the
    /// same picture.
    pub art: String,
    /// The narration stem (`sound/speech/narrator/<stem>.acm`).
    pub narration: String,
    /// The picture's source texture, when it has one.
    pub texture: Option<String>,
    /// The source video, for a played video.
    pub video: Option<String>,
    /// The line, for a chain slide.
    pub info: Option<SimId>,
}

impl Endings {
    /// Whether no script shows a slide.
    pub fn is_empty(&self) -> bool {
        self.chains.is_empty() && self.binks.is_empty()
    }

    /// The chain a `SayTo` of `topic` starts.
    pub fn chain_of(&self, topic: &SimId) -> Option<&Chain> {
        self.chains.iter().find(|c| &c.start == topic)
    }

    /// The flag of a played video, by file name (case folded).
    pub fn bink(&self, file: &str) -> Option<&Bink> {
        let file = file.to_ascii_lowercase();
        self.binks.iter().find(|b| b.file == file)
    }

    /// Every slide in show order: each chain's slots and lines, then the
    /// videos. Art stems `ends<n>` number the distinct pictures (and
    /// videos) from 1, narration stems `endn<n>` the slides.
    pub fn slides(&self) -> Vec<Slide> {
        let mut out = Vec::new();
        let mut arts: BTreeMap<String, String> = BTreeMap::new();
        let mut art_of = |key: String| -> String {
            let next = format!("ends{:03}", arts.len() + 1);
            arts.entry(key).or_insert(next).clone()
        };
        let mut placeholder = None;
        for chain in &self.chains {
            for slot in &chain.slots {
                for (k, line) in slot.lines.iter().enumerate() {
                    let art = match &line.picture {
                        Some(p) => art_of(format!("t:{p}")),
                        None => placeholder
                            .get_or_insert_with(|| art_of("placeholder".to_owned()))
                            .clone(),
                    };
                    out.push(Slide {
                        global: slot.global.clone(),
                        value: k as i32 + 1,
                        art,
                        narration: String::new(),
                        texture: line.picture.clone(),
                        video: None,
                        info: Some(line.info.clone()),
                    });
                }
            }
        }
        for bink in &self.binks {
            out.push(Slide {
                global: bink.global.clone(),
                value: 1,
                art: art_of(format!("v:{}", bink.file)),
                narration: String::new(),
                texture: None,
                video: Some(bink.file.clone()),
                info: None,
            });
        }
        for (n, slide) in out.iter_mut().enumerate() {
            slide.narration = format!("endn{:03}", n + 1);
        }
        out
    }
}

/// A slide picture a `SwapTexture` call names, if it names one.
fn slide_picture(call: &Call, text: &dyn Fn(&Expr) -> Option<String>) -> Option<String> {
    if !is_named(call, "SwapTexture") {
        return None;
    }
    let path = call.args.iter().rev().find_map(text)?;
    let lower = path.to_ascii_lowercase().replace('/', "\\");
    lower
        .starts_with(SLIDE_FOLDER)
        .then(|| lower.replace('\\', "/"))
}

fn is_named(call: &Call, name: &str) -> bool {
    match &call.func {
        Func::Known(id) => id.name().eq_ignore_ascii_case(name),
        Func::Unsupported { name: n } => n.eq_ignore_ascii_case(name),
    }
}

/// The topic a `SayTo` (or `Say`) names.
fn said_topic(call: &Call) -> Option<FormKey> {
    let index = if is_named(call, "SayTo") {
        1
    } else if is_named(call, "Say") {
        0
    } else {
        return None;
    };
    match call.args.get(index) {
        Some(Expr::Form(t)) => Some(t.clone()),
        _ => None,
    }
}

/// A `SayTo` of a `SayToDone` block.
#[derive(Debug, Clone)]
struct Edge {
    to: FormKey,
    /// The slide picture named before it on its path (an arm's own, else
    /// the enclosing one).
    picture: Option<String>,
    /// The tests of the arms it stands in, and those of the arms before
    /// them, which must fail.
    when: Vec<(Expr, bool)>,
}

/// The `SayTo`s of a body in order.
fn edges(
    body: &[Stmt],
    picture: Option<String>,
    when: &[(Expr, bool)],
    text: &dyn Fn(&Expr) -> Option<String>,
    out: &mut Vec<Edge>,
) {
    let mut picture = picture;
    for stmt in body {
        match stmt {
            Stmt::Call(call) => {
                if let Some(p) = slide_picture(call, text) {
                    picture = Some(p);
                } else if let Some(to) = said_topic(call) {
                    out.push(Edge {
                        to,
                        picture: picture.take(),
                        when: when.to_vec(),
                    });
                }
            }
            Stmt::If { arms, otherwise } => {
                let mut when = when.to_vec();
                for (cond, arm) in arms {
                    when.push((cond.clone(), true));
                    edges(arm, picture.clone(), &when, text, out);
                    if let Some(last) = when.last_mut() {
                        last.1 = false;
                    }
                }
                edges(otherwise, picture.clone(), &when, text, out);
            }
            Stmt::Set(..) | Stmt::Return => {}
        }
    }
}

/// Whether another program can judge a test of a script: it reads none of
/// the script's own variables.
fn judged_elsewhere(test: &Expr) -> bool {
    let mut own = false;
    crate::ir::visit::vars_in_expr(test, &mut |v| own |= matches!(v, VarRef::Local { .. }));
    !own
}

/// The topics a chain reaches from `start`, each after every topic that
/// leads to it (a link back into its own walk aside), else in walk order.
fn walk_order(start: &FormKey, links: &BTreeMap<FormKey, Vec<Edge>>) -> Vec<FormKey> {
    fn visit(
        at: &FormKey,
        links: &BTreeMap<FormKey, Vec<Edge>>,
        seen: &mut BTreeSet<FormKey>,
        done: &mut Vec<FormKey>,
    ) {
        if !seen.insert(at.clone()) {
            return;
        }
        // Last link first: the list is turned round at the end.
        for edge in links.get(at).into_iter().flatten().rev() {
            visit(&edge.to, links, seen, done);
        }
        done.push(at.clone());
    }
    let mut done = Vec::new();
    visit(start, links, &mut BTreeSet::new(), &mut done);
    done.reverse();
    done
}

/// Every call of a body, nested ones included, in order.
fn calls<'a>(body: &'a [Stmt], out: &mut Vec<&'a Call>) {
    for stmt in body {
        match stmt {
            Stmt::Call(call) => out.push(call),
            Stmt::If { arms, otherwise } => {
                for (_, arm) in arms {
                    calls(arm, out);
                }
                calls(otherwise, out);
            }
            Stmt::Set(..) | Stmt::Return => {}
        }
    }
}

/// The slide picture a line's own result script names.
fn own_picture(block: Option<&Block>, text: &dyn Fn(&Expr) -> Option<String>) -> Option<String> {
    let mut found = Vec::new();
    calls(&block?.body, &mut found);
    found.iter().find_map(|c| slide_picture(c, text))
}

/// Finds the endgame slides and adds their globals (build pass).
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let texts = &*pass.texts;
    let text = |e: &Expr| match e {
        Expr::Str(id) => texts.source(*id).map(str::to_owned),
        _ => None,
    };
    let module = &*pass.module;
    // The links of every `SayToDone` block, and the videos in order.
    let mut links: BTreeMap<FormKey, Vec<Edge>> = BTreeMap::new();
    let mut targets: BTreeSet<FormKey> = BTreeSet::new();
    let mut binks: Vec<String> = Vec::new();
    for script in module.scripts.values() {
        for block in &script.blocks {
            if let crate::ir::Event::SayToDone(Some(topic)) = &block.event {
                let mut out = Vec::new();
                edges(&block.body, None, &[], &text, &mut out);
                targets.extend(out.iter().map(|e| e.to.clone()));
                links.entry(topic.clone()).or_default().extend(out);
            }
            // Videos count only in a block that also ends the game: a
            // video played mid-game (a time skip) is no ending slide.
            let mut found = Vec::new();
            calls(&block.body, &mut found);
            if !found.iter().any(|c| is_named(c, "ExitGame")) {
                continue;
            }
            for call in found {
                if is_named(call, "PlayBink")
                    && let Some(file) = call.args.first().and_then(&text)
                {
                    let file = file.to_ascii_lowercase();
                    if !binks.contains(&file) {
                        binks.push(file);
                    }
                }
            }
        }
    }
    let topic_id = |form: &FormKey| SimId::of(SimKind::Topic, form);
    let line_picture = |info: &SimId| {
        module.infos.get(info).and_then(|i| {
            own_picture(i.begin.as_ref(), &text).or_else(|| own_picture(i.end.as_ref(), &text))
        })
    };
    let mut chains = Vec::new();
    for start in links.keys().filter(|k| !targets.contains(*k)) {
        let order = walk_order(start, &links);
        let mut slots: Vec<Slot> = Vec::new();
        let mut slot_of: BTreeMap<&FormKey, usize> = BTreeMap::new();
        let mut shows = false;
        for form in &order {
            // What leads here, from the slots before it.
            let mut into: Option<String> = None;
            let mut ways = Vec::new();
            for (&source, &from) in &slot_of {
                for edge in links.get(source).into_iter().flatten() {
                    if edge.to == *form {
                        let mut when = edge.when.clone();
                        when.retain(|(test, _)| judged_elsewhere(test));
                        ways.push((from, when, edge.picture.clone()));
                    }
                }
            }
            ways.sort_by_key(|(from, ..)| *from);
            let ways: Vec<Way> = ways
                .into_iter()
                .map(|(from, when, picture)| {
                    into = into.take().or(picture);
                    Way { from, when }
                })
                .collect();
            let topic = module.topics.get(&topic_id(form));
            let lines: Vec<Line> = topic
                .iter()
                .flat_map(|t| &t.infos)
                .map(|info| {
                    let picture = line_picture(info).or_else(|| into.clone());
                    shows |= picture.is_some();
                    Line {
                        info: info.clone(),
                        picture,
                    }
                })
                .collect();
            // One with nothing to say still passes the chain on.
            if lines.is_empty() && !links.contains_key(form) {
                continue;
            }
            slot_of.insert(form, slots.len());
            slots.push(Slot {
                topic: topic_id(form),
                editor_id: topic.map_or_else(|| form.to_string(), |t| t.editor_id.clone()),
                global: SimId::new(SimKind::Global, form.clone(), SLOT_SUB),
                ways,
                lines,
            });
        }
        if shows {
            chains.push(Chain {
                start: topic_id(start),
                slots,
            });
        }
    }
    let binks: Vec<Bink> = binks
        .into_iter()
        .enumerate()
        .map(|(k, file)| Bink {
            global: SimId::new(SimKind::Global, FormKey::converter(), BINK_SUB + k as u32),
            file,
        })
        .collect();
    let endings = Endings { chains, binks };
    let mut globals = Vec::new();
    for chain in &endings.chains {
        for slot in &chain.slots {
            globals.push((slot.global.clone(), format!("END_{}", slot.editor_id)));
        }
    }
    for bink in &endings.binks {
        let stem = bink.file.trim_end_matches(".bik");
        globals.push((bink.global.clone(), format!("END_{stem}")));
    }
    for (id, name) in globals {
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name: global_name(&name),
            ty: VarTy::Int,
            initial: 0,
        });
    }
    pass.module.endings = endings;
}
