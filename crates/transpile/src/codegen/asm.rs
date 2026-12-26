//! Assembler text with a stack discipline that makes the SPEC-017 section 8
//! stack model find nothing, by construction.
//!
//! **The discipline.** [`Proc`] counts the value-stack depth of the code it
//! emits, above the procedure's frame:
//!
//! - every expression pushes exactly one value; every statement leaves the
//!   depth where it found it (a host word's unused result is popped at
//!   once);
//! - every jump records the depth at its target, and a label placed on a
//!   reachable path must meet the same depth, so paths only ever join at
//!   equal depths (the model's merge rule never sees a conflict);
//! - jump targets are always direct `push.a` constants, so the model
//!   resolves every jump and branch;
//! - procedure temporaries are frame locals pushed right after `frame`, so
//!   the depth at statement level is the temporaries' count and nothing
//!   else;
//! - every procedure ends in the one epilogue: a result (or the placeholder
//!   0 a host call needs above its saved context, SPEC-004 section 3.6),
//!   `v_to_r drop_frame r_to_v restore_base ret`; a `return` jumps there at
//!   statement depth;
//! - local calls use the SPEC-004 section 3.6 protocol with zero arguments
//!   (`push.a back v_to_r push.i 0 push.p name call`), which the model
//!   reads as one pushed result.
//!
//! A break of the discipline is a bug of the generator and panics in
//! debug builds; the tests run every generated program through the engine's
//! own model as well.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::words::HostWord;

/// One procedure's code.
#[derive(Debug, Clone)]
pub(crate) struct Proc {
    pub name: String,
    code: Vec<String>,
    /// Depth above the temporaries.
    depth: u32,
    reachable: bool,
    /// Label to the depth its jumps arrive with.
    targets: BTreeMap<String, u32>,
    next_label: u32,
    /// Initial values of the frame temporaries (the high-water mark).
    temps: Vec<i32>,
    /// The next temporary [`Proc::temp`] hands out; below it, in use.
    next_temp: u32,
    /// Temporaries below this are never released (a result, `Temp`
    /// variables).
    floor: u32,
    /// The temporary that holds the result, for a value procedure.
    result: Option<u32>,
    /// The deepest the expression stack went above the temporaries.
    max_depth: u32,
    /// Per value above the temporaries, its constant when the code that
    /// pushed it was a `push.i` (else `None`): what the local words read
    /// their index from.
    known: Vec<Option<Known>>,
    /// Per label, the constants every jump to it arrived with (a value
    /// two paths disagree on is `None`).
    known_at_label: BTreeMap<String, Vec<Option<Known>>>,
    /// The same for labels only code that cannot run jumps to (the first
    /// jump's), so that its local words are read right as well.
    dead_at_label: BTreeMap<String, Vec<Option<Known>>>,
    /// Labels already placed: a jump arriving later is a backward one.
    placed: std::collections::BTreeSet<String>,
    /// The instance locals the procedure reads or writes.
    locals: LocalUse,
    /// The lines of `code` that push a local's index ([`Proc::move_locals`]).
    index_lines: std::collections::BTreeSet<usize>,
    /// Each local call: the procedure called, the expression depth above
    /// the temporaries when the call begins, and, for a dispatching
    /// procedure called with a known choice ([`Proc::call_via`]), the only
    /// procedures it goes on to call.
    calls: Vec<(String, u32, Option<Vec<String>>)>,
}

/// A constant on the stack: its value and the line of code that pushed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Known {
    value: i32,
    line: usize,
}

/// The instance locals (`local_var`, `set_local_var`) code uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LocalUse {
    /// The constant indices.
    pub indices: std::collections::BTreeSet<i32>,
    /// Whether some index is not a `push.i` constant (it cannot be checked
    /// against the program's slice).
    pub dynamic: bool,
}

impl LocalUse {
    /// The slice the code needs: one past the highest index.
    #[cfg(test)]
    pub fn needed(&self) -> u32 {
        self.indices
            .last()
            .map_or(0, |&i| u32::try_from(i).map_or(u32::MAX, |i| i + 1))
    }

    /// Whether every index is a constant inside `own`.
    pub fn fits(&self, own: &std::ops::Range<u32>) -> bool {
        !self.dynamic
            && self
                .indices
                .iter()
                .all(|&i| u32::try_from(i).is_ok_and(|i| own.contains(&i)))
    }

    #[cfg(test)]
    fn add(&mut self, other: &LocalUse) {
        self.indices.extend(other.indices.iter().copied());
        self.dynamic |= other.dynamic;
    }
}

/// The most values one procedure may hold above its frame base (its
/// temporaries plus its deepest expression). The value stack holds 341
/// values (SPEC-004 section 3.1, the stack model's limit); the rest is
/// left for the program variables, the saved host-call context and the
/// frames of nested local calls. A procedure the generator would make
/// larger is made again compact or split ([`super::generator`]); whether
/// a whole program fits is [`ProgramAsm::stack_peak`]'s test against
/// [`STACK_VALUES`].
pub const MAX_FRAME_VALUES: usize = 160;

/// The values a program's value stack holds (SPEC-004 section 3.1: 2048
/// bytes, a push that would end at or beyond byte 2048 fails, six bytes a
/// value).
pub const STACK_VALUES: usize = 341;

/// What a host-initiated call leaves on the value stack below the called
/// procedure's frame (SPEC-004 section 3.6): the saved context triple. Its
/// argument count (zero) is consumed by the procedure's `frame`.
pub const HOST_CALL_VALUES: usize = 3;

impl Proc {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            code: Vec::new(),
            depth: 0,
            reachable: true,
            targets: BTreeMap::new(),
            next_label: 0,
            temps: Vec::new(),
            next_temp: 0,
            floor: 0,
            result: None,
            max_depth: 0,
            known: Vec::new(),
            known_at_label: BTreeMap::new(),
            dead_at_label: BTreeMap::new(),
            placed: std::collections::BTreeSet::new(),
            locals: LocalUse::default(),
            index_lines: std::collections::BTreeSet::new(),
            calls: Vec::new(),
        }
    }

    /// A procedure whose result is its first temporary (initially `0`).
    pub fn with_result(name: &str) -> Self {
        let mut proc = Self::new(name);
        let slot = proc.temp();
        proc.result = Some(slot);
        proc.keep(slot);
        proc
    }

    /// The temporary holding the result.
    pub fn result_slot(&self) -> Option<u32> {
        self.result
    }

    /// A frame temporary, 0 when handed out. A slot freed by
    /// [`Proc::release`] is reused (and zeroed here), so a procedure holds
    /// only as many temporaries as one statement needs at once: they sit on
    /// the value stack above the frame, and the stack holds 341 values
    /// (SPEC-004 section 3.1, the stack model's `MAX_DEPTH`).
    pub fn temp(&mut self) -> u32 {
        let slot = self.next_temp;
        self.next_temp += 1;
        if (slot as usize) < self.temps.len() {
            self.push_i(0);
            self.store_local(slot);
        } else {
            self.temps.push(0);
        }
        slot
    }

    /// The allocation point, for [`Proc::release`].
    pub fn mark(&self) -> u32 {
        self.next_temp
    }

    /// Frees the temporaries handed out since `mark` (not below the kept
    /// ones): the code that used them is complete.
    pub fn release(&mut self, mark: u32) {
        self.next_temp = mark.max(self.floor).min(self.next_temp.max(self.floor));
    }

    /// The allocation point with what is kept, for [`Proc::release_all`].
    pub fn mark_all(&self) -> (u32, u32) {
        (self.next_temp, self.floor)
    }

    /// Frees every temporary handed out since `mark`, the kept ones too:
    /// the code that used them is one of several alternatives, and nothing
    /// after it reads them.
    pub fn release_all(&mut self, (mark, floor): (u32, u32)) {
        self.floor = floor;
        self.release(mark);
    }

    /// Never releases `slot` (or anything below it).
    pub fn keep(&mut self, slot: u32) {
        self.floor = self.floor.max(slot + 1);
    }

    /// The instance locals the procedure uses.
    pub fn locals(&self) -> &LocalUse {
        &self.locals
    }

    /// Moves every instance local the procedure uses up by `by`: the
    /// `push.i` of each index, and the indices recorded.
    fn move_locals(&mut self, by: u32) {
        let by = by as i32;
        for &line in &self.index_lines {
            let text = &mut self.code[line];
            let index: i32 = text
                .trim_start()
                .strip_prefix("push.i ")
                .and_then(|n| n.parse().ok())
                .expect("a local's index is a push.i");
            *text = format!("    push.i {}", index + by);
        }
        self.locals.indices = self.locals.indices.iter().map(|i| i + by).collect();
    }

    /// The most values the procedure holds above its frame base.
    pub fn frame_values(&self) -> usize {
        self.temps.len() + self.max_depth as usize
    }

    /// Whether code emitted now can run.
    pub fn reachable(&self) -> bool {
        self.reachable
    }

    /// A fresh label of this procedure.
    pub fn label(&mut self) -> String {
        self.next_label += 1;
        format!("{}.{}", self.name, self.next_label)
    }

    /// The epilogue's label.
    pub fn end_label(&self) -> String {
        format!("{}.end", self.name)
    }

    fn line(&mut self, text: impl Into<String>) {
        self.code.push(format!("    {}", text.into()));
    }

    fn change(&mut self, pops: u32, pushes: u32) {
        if self.reachable {
            debug_assert!(
                self.depth >= pops,
                "{}: stack underflow in generated code ({} < {pops}) at {:?}",
                self.name,
                self.depth,
                self.code.last()
            );
            self.depth = self.depth.saturating_sub(pops) + pushes;
            self.max_depth = self.max_depth.max(self.depth);
        }
        // Dead code too: its local words carry indices like any other.
        let keep = self.known.len().saturating_sub(pops as usize);
        self.known.truncate(keep);
        self.known.extend((0..pushes).map(|_| None));
    }

    /// The constant `below` values under the top, when it is one.
    fn known_at(&self, below: usize) -> Option<Known> {
        self.known
            .len()
            .checked_sub(below + 1)
            .and_then(|at| self.known[at])
    }

    pub fn push_i(&mut self, value: i32) {
        self.line(format!("push.i {value}"));
        self.change(0, 1);
        if let Some(top) = self.known.last_mut() {
            *top = Some(Known {
                value,
                line: self.code.len() - 1,
            });
        }
    }

    pub fn push_f(&mut self, value: f32) {
        let value = if value.is_finite() { value } else { 0.0 };
        let mut text = format!("{value:?}");
        if !text.contains(['.', 'e', 'E']) {
            text.push_str(".0");
        }
        self.line(format!("push.f {text}"));
        self.change(0, 1);
    }

    pub fn push_a(&mut self, label: &str) {
        self.line(format!("push.a {label}"));
        self.change(0, 1);
    }

    pub fn push_p(&mut self, procedure: &str) {
        self.line(format!("push.p {procedure}"));
        self.change(0, 1);
    }

    /// Pushes a string literal ([`ProgramAsm::literal`]'s label).
    pub fn push_s(&mut self, label: &str) {
        self.line(format!("push.s {label}"));
        self.change(0, 1);
    }

    pub fn push_n(&mut self, name: &str) {
        self.line(format!("push.n {name}"));
        self.change(0, 1);
    }

    /// A core word with its stack effect.
    pub fn core(&mut self, mnemonic: &str, pops: u32, pushes: u32) {
        self.line(mnemonic);
        self.change(pops, pushes);
    }

    /// A host word; its operands must be on the stack.
    pub fn host(&mut self, word: HostWord) {
        // The index is the first operand: under the value for a write.
        let index = match word.name {
            "local_var" => Some(0),
            "set_local_var" => Some(1),
            _ => None,
        };
        if let Some(below) = index {
            match self.known_at(below) {
                Some(index) => {
                    self.locals.indices.insert(index.value);
                    self.index_lines.insert(index.line);
                }
                None => self.locals.dynamic = true,
            }
        }
        self.line(word.name);
        self.change(u32::from(word.args), u32::from(word.push));
    }

    /// A host word as a statement: an unused result is popped.
    pub fn host_stmt(&mut self, word: HostWord) {
        self.host(word);
        if word.push {
            self.pop();
        }
    }

    pub fn pop(&mut self) {
        self.core("pop", 1, 0);
    }

    /// `a, b -> a op b` for a binary core word.
    pub fn binary(&mut self, mnemonic: &str) {
        self.core(mnemonic, 2, 1);
    }

    /// `a -> op a` for a unary core word.
    pub fn unary(&mut self, mnemonic: &str) {
        self.core(mnemonic, 1, 1);
    }

    fn arrive(&mut self, label: &str) {
        let known = self.known.clone();
        if !self.reachable {
            self.dead_at_label.entry(label.to_owned()).or_insert(known);
            return;
        }
        if self.placed.contains(label) {
            // A backward jump: the code after the label was read with the
            // constants recorded there; if this path disagrees, no index
            // read under them can be trusted.
            if self.known_at_label.get(label) != Some(&known) {
                self.locals.dynamic = true;
            }
        } else {
            self.known_at_label
                .entry(label.to_owned())
                .and_modify(|seen| *seen = merge_known(seen, &known))
                .or_insert(known);
        }
        let depth = self.depth;
        let recorded = *self.targets.entry(label.to_owned()).or_insert(depth);
        debug_assert_eq!(
            recorded, depth,
            "{}: paths meet at {label} with depths {recorded} and {depth}",
            self.name
        );
    }

    /// An unconditional jump.
    pub fn jump(&mut self, label: &str) {
        self.push_a(label);
        self.core("jmp", 1, 0);
        self.arrive(label);
        self.reachable = false;
    }

    /// `bz` to `label`: the caller pushed `push.a label` and then the
    /// condition (see [`Proc::branch_false`]).
    fn bz(&mut self, label: &str) {
        self.core("bz", 2, 0);
        self.arrive(label);
    }

    /// Jump to `label` when the value `condition` pushes is zero.
    pub fn branch_false(&mut self, label: &str, condition: impl FnOnce(&mut Self)) {
        self.push_a(label);
        let before = self.depth;
        condition(self);
        debug_assert!(
            !self.reachable || self.depth == before + 1,
            "{}: a condition pushed {} values",
            self.name,
            self.depth as i64 - before as i64
        );
        self.bz(label);
    }

    /// Places a label.
    pub fn place(&mut self, label: &str) {
        match self.targets.get(label) {
            Some(&recorded) => {
                if self.reachable {
                    debug_assert_eq!(
                        recorded, self.depth,
                        "{}: fall-through meets {label} at depth {} (recorded {recorded})",
                        self.name, self.depth
                    );
                }
                // Paths join here: a constant all of them carry stays known.
                let arrived = self
                    .known_at_label
                    .get(label)
                    .cloned()
                    .unwrap_or_else(|| vec![None; recorded as usize]);
                self.known = if self.reachable {
                    merge_known(&arrived, &self.known)
                } else {
                    arrived
                };
                self.depth = recorded;
                self.reachable = true;
            }
            None => {
                if self.reachable {
                    self.targets.insert(label.to_owned(), self.depth);
                    self.known_at_label
                        .insert(label.to_owned(), self.known.clone());
                } else if let Some(known) = self.dead_at_label.get(label) {
                    self.known.clone_from(known);
                }
            }
        }
        self.placed.insert(label.to_owned());
        self.code.push(format!("{label}:"));
    }

    /// A local call of a procedure of this program (no arguments); pushes
    /// its result.
    pub fn call(&mut self, procedure: &str) {
        self.call_reaching(procedure, None);
    }

    /// [`Proc::call`] of a dispatching procedure (one that calls one of
    /// several procedures by a program variable the caller set) that
    /// reaches only `reaches` from here: the same code, recorded so that
    /// [`ProgramAsm::stack_peak`] follows only those calls of it.
    pub fn call_via(&mut self, procedure: &str, reaches: Vec<String>) {
        self.call_reaching(procedure, Some(reaches));
    }

    fn call_reaching(&mut self, procedure: &str, reaches: Option<Vec<String>>) {
        if self.reachable {
            self.calls.push((procedure.to_owned(), self.depth, reaches));
        }
        let back = self.label();
        self.push_a(&back);
        self.core("v_to_r", 1, 0);
        self.push_i(0);
        self.push_p(procedure);
        // The model reads `call` as popping the count and index, then the
        // counted arguments, and pushing one result.
        self.core("call", 2, 1);
        self.code.push(format!("{back}:"));
    }

    /// A local call as a statement.
    pub fn call_stmt(&mut self, procedure: &str) {
        self.call(procedure);
        self.pop();
    }

    /// [`Proc::call_via`] as a statement.
    pub fn call_via_stmt(&mut self, procedure: &str, reaches: Vec<String>) {
        self.call_via(procedure, reaches);
        self.pop();
    }

    pub fn fetch_local(&mut self, slot: u32) {
        self.push_i(slot as i32);
        self.core("fetch_local", 1, 1);
    }

    /// Stores the value on top into a temporary.
    pub fn store_local(&mut self, slot: u32) {
        self.push_i(slot as i32);
        self.core("store_local", 2, 0);
    }

    pub fn fetch_global(&mut self, index: u32) {
        self.push_i(index as i32);
        self.core("fetch_global", 1, 1);
    }

    /// Stores the value on top into a program variable.
    pub fn store_global(&mut self, index: u32) {
        self.push_i(index as i32);
        self.core("store_global", 2, 0);
    }

    /// `return`: to the epilogue, at statement depth.
    pub fn ret(&mut self) {
        debug_assert!(
            !self.reachable || self.depth == 0,
            "{}: return at depth {}",
            self.name,
            self.depth
        );
        let end = self.end_label();
        self.jump(&end);
    }

    /// Checks the statement-level invariant.
    pub fn at_statement(&self) {
        debug_assert!(
            !self.reachable || self.depth == 0,
            "{}: a statement left {} values",
            self.name,
            self.depth
        );
    }

    /// The procedure's text: label, frame, temporaries, body, epilogue.
    pub fn finish(mut self) -> Vec<String> {
        self.at_statement();
        let end = self.end_label();
        self.place(&end);
        match self.result {
            Some(slot) => {
                self.fetch_local(slot);
            }
            None => self.push_i(0),
        }
        for word in ["v_to_r", "drop_frame", "r_to_v", "restore_base", "ret"] {
            self.line(word);
        }
        let mut out = vec![format!("{}:", self.name), "    frame".to_owned()];
        for value in &self.temps {
            out.push(format!("    push.i {value}"));
        }
        out.extend(self.code);
        out
    }
}

/// [`ProgramAsm::longest_run`]'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LongestRun {
    pub steps: usize,
    pub loops: bool,
    pub entry: String,
}

/// One instruction, as far as a path through it goes.
enum Step {
    Plain,
    /// An unconditional jump to a step.
    Jump(usize),
    /// A jump to a step or on to the next.
    Branch(usize),
    /// The end of the procedure.
    End,
    Call(String),
}

/// The instructions of a finished procedure ([`Proc::finish`]).
fn steps(lines: &[String]) -> Vec<Step> {
    let mut labels = BTreeMap::new();
    let mut count = 0;
    for line in lines {
        match line.strip_suffix(':') {
            Some(label) if !line.starts_with(' ') => {
                labels.insert(label, count);
            }
            _ => count += 1,
        }
    }
    // The addresses pushed and not yet used. A condition is generated whole
    // between its address and its `bz`, so in the order of the text the last
    // one pushed is the first one used.
    let mut pushed = Vec::new();
    let mut procedure = "";
    let mut out = Vec::with_capacity(count);
    for line in lines.iter().filter(|l| l.starts_with(' ')) {
        let line = line.trim();
        if let Some(label) = line.strip_prefix("push.a ") {
            pushed.push(labels[label]);
        } else if let Some(name) = line.strip_prefix("push.p ") {
            procedure = name;
        }
        out.push(match line {
            "jmp" => Step::Jump(pushed.pop().expect("a jump's address")),
            "bz" => Step::Branch(pushed.pop().expect("a branch's address")),
            "call" => {
                pushed.pop().expect("a call's way back");
                Step::Call(procedure.to_owned())
            }
            "ret" => Step::End,
            _ => Step::Plain,
        });
    }
    out
}

/// The longest runs worked out so far, by procedure and what it was asked for.
type Runs = BTreeMap<(String, Option<Vec<String>>), (usize, bool)>;

/// The longest path through procedure `name`, and whether a loop is on it or
/// in what it calls. `only`: the procedures a dispatching procedure reaches
/// from here ([`Proc::call_via`]). No procedure calls itself
/// ([`ProgramAsm::stack_peak`] refuses that before).
fn run_of(
    name: &str,
    only: Option<&Vec<String>>,
    asm: &ProgramAsm,
    code: &BTreeMap<&str, Vec<Step>>,
    memo: &mut Runs,
) -> (usize, bool) {
    let key = (name.to_owned(), only.cloned());
    if let Some(&known) = memo.get(&key) {
        return known;
    }
    let steps = &code[name];
    let mut calls = asm.proc_stack[name].calls.iter();
    let inner: Vec<(usize, bool)> = steps
        .iter()
        .map(|step| match step {
            Step::Call(callee) => {
                // Calls in unreachable code are not recorded.
                let reaches = (calls.clone().next())
                    .filter(|(recorded, ..)| recorded == callee)
                    .and_then(|_| calls.next())
                    .and_then(|(_, _, reaches)| reaches.as_ref());
                match only {
                    Some(only) if !only.contains(callee) => (0, false),
                    _ => run_of(callee, reaches, asm, code, memo),
                }
            }
            _ => (0, false),
        })
        .collect();
    // From the end: every step but a loop's way back goes forward.
    let mut from = vec![(0, false); steps.len() + 1];
    for (at, step) in steps.iter().enumerate().rev() {
        let to = |next: usize| {
            if next > at { from[next] } else { (0, true) }
        };
        let (rest, loops) = match step {
            Step::End => (0, false),
            Step::Jump(next) => to(*next),
            Step::Branch(next) => {
                let (a, b) = (to(*next), to(at + 1));
                (a.0.max(b.0), a.1 || b.1)
            }
            Step::Plain | Step::Call(_) => to(at + 1),
        };
        from[at] = (1 + inner[at].0 + rest, loops || inner[at].1);
    }
    memo.insert(key, from[0]);
    from[0]
}

/// The constants two paths agree on, value by value.
fn merge_known(a: &[Option<Known>], b: &[Option<Known>]) -> Vec<Option<Known>> {
    debug_assert_eq!(a.len(), b.len(), "paths meet at different depths");
    a.iter()
        .zip(b)
        .map(|(x, y)| if x == y { *x } else { None })
        .collect()
}

/// One program's assembler source.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProgramAsm {
    /// Procedures in record order (`start` is record 1; record 0 shares
    /// its body).
    procs: Vec<(String, Vec<String>)>,
    /// Program variables (the global area): name and initial value.
    pvars: Vec<(String, i32)>,
    /// External variable names (`.name`).
    names: Vec<String>,
    /// Names exported in the initial stream.
    exports: Vec<String>,
    /// String literals (`.literal`): label and text, ASCII.
    literals: Vec<(String, String)>,
    /// The largest [`Proc::frame_values`] of the procedures, and whose.
    deepest: (usize, String),
    /// Each procedure's instance locals, by name.
    proc_locals: Vec<(String, LocalUse)>,
    /// The instance locals before the program's own ([`Self::reserve_locals`]).
    reserved_locals: u32,
    /// Each procedure's stack use, by name: its frame values, its
    /// temporaries, and its local calls ([`Proc`]'s `calls`).
    proc_stack: BTreeMap<String, ProcStack>,
}

/// One procedure's stack use, for [`ProgramAsm::stack_peak`].
#[derive(Debug, Clone, Default)]
struct ProcStack {
    frame: usize,
    temps: usize,
    calls: Vec<(String, u32, Option<Vec<String>>)>,
}

impl ProgramAsm {
    /// A program variable's index, added on first use.
    pub fn pvar(&mut self, name: &str, initial: i32) -> u32 {
        if let Some(index) = self.pvars.iter().position(|(n, _)| n == name) {
            return index as u32;
        }
        self.pvars.push((name.to_owned(), initial));
        (self.pvars.len() - 1) as u32
    }

    /// Whether a program variable of that name is in use.
    pub fn has_pvar(&self, name: &str) -> bool {
        self.pvars.iter().any(|(n, _)| n == name)
    }

    /// Declares an external variable name.
    pub fn name(&mut self, name: &str) {
        if !self.names.iter().any(|n| n == name) {
            self.names.push(name.to_owned());
        }
    }

    /// The label of a string literal, added on first use (ASCII; a byte
    /// outside printable ASCII is written as `?`).
    pub fn literal(&mut self, text: &str) -> String {
        if let Some((label, _)) = self.literals.iter().find(|(_, t)| t == text) {
            return label.clone();
        }
        let label = format!("s_{}", self.literals.len() + 1);
        self.literals.push((label.clone(), text.to_owned()));
        label
    }

    /// Exports `name` in the initial stream.
    pub fn export(&mut self, name: &str) {
        self.name(name);
        if !self.exports.iter().any(|n| n == name) {
            self.exports.push(name.to_owned());
        }
    }

    /// Whether a procedure is declared.
    pub fn has(&self, name: &str) -> bool {
        self.procs.iter().any(|(n, _)| n == name)
    }

    /// Leaves the first `count` instance locals to the engine: the
    /// generator goes on counting the program's own from 0, and every
    /// procedure added reads and writes them `count` higher. Before the
    /// first procedure.
    pub fn reserve_locals(&mut self, count: u32) {
        debug_assert!(self.procs.is_empty(), "locals reserved too late");
        self.reserved_locals = count;
    }

    /// The instance locals the program leaves to the engine.
    pub fn reserved_locals(&self) -> u32 {
        self.reserved_locals
    }

    /// Adds a finished procedure (replacing none: names are unique).
    pub fn add(&mut self, mut proc: Proc) {
        debug_assert!(!self.has(&proc.name), "procedure {} twice", proc.name);
        if self.reserved_locals > 0 {
            proc.move_locals(self.reserved_locals);
        }
        let name = proc.name.clone();
        if proc.frame_values() > self.deepest.0 {
            self.deepest = (proc.frame_values(), name.clone());
        }
        self.proc_locals.push((name.clone(), proc.locals().clone()));
        self.proc_stack.insert(
            name.clone(),
            ProcStack {
                frame: proc.frame_values(),
                temps: proc.temps.len(),
                calls: proc.calls.clone(),
            },
        );
        self.procs.push((name, proc.finish()));
    }

    /// Takes a word without a result out of every procedure: its operands
    /// are popped instead, so the stack is as it was.
    pub fn leave_out(&mut self, word: HostWord) {
        debug_assert!(!word.push, "{} has a result", word.name);
        let line = format!("    {}", word.name);
        for (_, lines) in &mut self.procs {
            *lines = std::mem::take(lines)
                .into_iter()
                .flat_map(|l| {
                    if l == line {
                        vec!["    pop".to_owned(); usize::from(word.args)]
                    } else {
                        vec![l]
                    }
                })
                .collect();
        }
    }

    /// The largest frame of the procedures, and whose.
    pub fn deepest(&self) -> &(usize, String) {
        &self.deepest
    }

    /// The most instructions one run of the program can execute, over every
    /// procedure the host may enter: the longest path through its jumps and
    /// local calls. Two conditions that never hold together are not known
    /// to exclude each other, so this is an upper bound; a loop's body
    /// counts once, and `loops` says that one is on the way.
    pub fn longest_run(&self) -> LongestRun {
        let code: BTreeMap<&str, Vec<Step>> = (self.procs.iter())
            .map(|(name, lines)| (name.as_str(), steps(lines)))
            .collect();
        let mut memo = BTreeMap::new();
        let mut most = LongestRun::default();
        for (name, _) in &self.procs {
            let (steps, loops) = run_of(name, None, self, &code, &mut memo);
            if steps > most.steps {
                most = LongestRun {
                    steps,
                    loops,
                    entry: name.clone(),
                };
            }
        }
        most
    }

    /// The bytes of the longest string.
    pub fn longest_text(&self) -> usize {
        let texts = self.literals.iter().map(|(_, text)| text.len());
        texts.max().unwrap_or(0)
    }

    /// The instance locals of all procedures.
    #[cfg(test)]
    pub fn locals(&self) -> LocalUse {
        let mut all = LocalUse::default();
        for (_, used) in &self.proc_locals {
            all.add(used);
        }
        all
    }

    /// The first procedure whose locals do not all lie in `own`, with what
    /// it uses.
    pub fn local_offender(&self, own: &std::ops::Range<u32>) -> Option<&(String, LocalUse)> {
        self.proc_locals.iter().find(|(_, u)| !u.fits(own))
    }

    /// The most values the program's value stack can hold while one of its
    /// procedures runs, and the procedure entered: the program variables,
    /// a host call's saved context, then the entered procedure's frame,
    /// and for each local call on the way the caller's temporaries and
    /// expression values under the callee's frame, along the deepest chain
    /// (SPEC-004 sections 3.1 and 3.6). Every procedure counts as an entry
    /// point (the host may call any by name). `Err` for a call cycle or a
    /// call of a procedure the program does not have.
    pub fn stack_peak(&self) -> Result<(usize, String), String> {
        fn peak(
            name: &str,
            all: &BTreeMap<String, ProcStack>,
            memo: &mut BTreeMap<String, usize>,
            on_path: &mut Vec<String>,
        ) -> Result<usize, String> {
            if let Some(&v) = memo.get(name) {
                return Ok(v);
            }
            if on_path.iter().any(|n| n == name) {
                return Err(format!(
                    "procedure {name} calls itself through {}",
                    on_path.join(" -> ")
                ));
            }
            let Some(p) = all.get(name) else {
                return Err(format!(
                    "a call of procedure {name}, which the program does not have"
                ));
            };
            on_path.push(name.to_owned());
            let mut best = p.frame;
            for (callee, depth, reaches) in &p.calls {
                let under = p.temps + *depth as usize;
                let inner = match reaches {
                    None => peak(callee, all, memo, on_path)?,
                    Some(only) => {
                        // The dispatcher's own frame, and its calls of the
                        // procedures this call can reach.
                        let Some(d) = all.get(callee) else {
                            return Err(format!(
                                "a call of procedure {callee}, which the program does not have"
                            ));
                        };
                        on_path.push(callee.clone());
                        let mut most = d.frame;
                        for (target, at, _) in d.calls.iter().filter(|c| only.contains(&c.0)) {
                            let below = d.temps + *at as usize;
                            most = most.max(below + peak(target, all, memo, on_path)?);
                        }
                        on_path.pop();
                        most
                    }
                };
                best = best.max(under + inner);
            }
            on_path.pop();
            memo.insert(name.to_owned(), best);
            Ok(best)
        }
        let mut memo = BTreeMap::new();
        let mut worst = (0, String::new());
        for name in self.proc_stack.keys() {
            let v = peak(name, &self.proc_stack, &mut memo, &mut Vec::new())?;
            if v > worst.0 {
                worst = (v, name.clone());
            }
        }
        Ok((self.pvars.len() + HOST_CALL_VALUES + worst.0, worst.1))
    }

    /// How many program variables (values of the global area) it has.
    pub fn pvar_count(&self) -> usize {
        self.pvars.len()
    }

    /// The procedure names in record order, `root` first.
    pub fn procedure_names(&self) -> Vec<String> {
        let mut out = vec!["root".to_owned()];
        out.extend(self.procs.iter().map(|(n, _)| n.clone()));
        out
    }

    /// The source text. `start` must have been added first.
    pub fn text(&self, title: &str) -> String {
        debug_assert_eq!(self.procs.first().map(|(n, _)| n.as_str()), Some("start"));
        let mut out = String::new();
        let _ = writeln!(out, "; {title}");
        let _ = writeln!(out, ".procedure root body=start");
        for (name, _) in &self.procs {
            let _ = writeln!(out, ".procedure {name}");
        }
        for name in &self.names {
            let _ = writeln!(out, ".name {name}");
        }
        for (label, text) in &self.literals {
            let text: String = text
                .chars()
                .map(|c| match c {
                    '"' => "\\\"".to_owned(),
                    '\\' => "\\\\".to_owned(),
                    ' '..='~' => c.to_string(),
                    _ => "?".to_owned(),
                })
                .collect();
            let _ = writeln!(out, ".literal {label} \"{text}\"");
        }
        let _ = writeln!(out, ".entry init");
        let _ = writeln!(out, "init:");
        let _ = writeln!(out, "    global_area");
        for (name, value) in &self.pvars {
            let _ = writeln!(out, "    push.i {value} ; {name}");
        }
        for name in &self.exports {
            let _ = writeln!(out, "    push.n {name}");
            let _ = writeln!(out, "    export_var");
        }
        let _ = writeln!(out, "    push.i 0");
        let _ = writeln!(out, "    critical_off");
        let _ = writeln!(out, "    push.a start");
        let _ = writeln!(out, "    jmp");
        for (_, lines) in &self.procs {
            for line in lines {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }
}

#[cfg(test)]
mod stack_tests {
    use super::*;
    use vault_vm::stack_check::{self, Table};
    use vault_vm::{ExternalValue, IntProgram, RunOutcome, Value, Vm, VmError, VmHost, WordSet};

    /// A procedure holding `temps` temporaries that calls `next`.
    fn proc_with(name: &str, temps: usize, next: Option<&str>) -> Proc {
        let mut p = Proc::new(name);
        for _ in 0..temps {
            p.temp();
        }
        if let Some(next) = next {
            p.call_stmt(next);
        }
        p
    }

    /// `start` -> `a` -> `b` -> `c`, each holding `temps` values.
    fn chain(temps: usize) -> ProgramAsm {
        let mut asm = ProgramAsm::default();
        asm.add(proc_with("start", 1, Some("a")));
        asm.add(proc_with("a", temps, Some("b")));
        asm.add(proc_with("b", temps, Some("c")));
        asm.add(proc_with("c", temps, None));
        asm
    }

    struct NoHost;
    impl VmHost for NoHost {
        fn extension(&mut self, opcode: u16, _vm: &mut Vm) -> Result<(), VmError> {
            Err(VmError::Opcode(opcode))
        }
        fn export_variable(&mut self, _owner: u32, _name: &[u8]) -> Result<(), VmError> {
            Ok(())
        }
        fn fetch_variable(&mut self, _name: &[u8]) -> Result<ExternalValue, VmError> {
            Ok(ExternalValue::Value(Value::integer(0)))
        }
        fn store_variable(&mut self, _name: &[u8], _value: ExternalValue) -> Result<(), VmError> {
            Ok(())
        }
    }

    /// The program's initial stream run in the engine's machine (`start`
    /// runs there, calling down the chain).
    fn run(asm: &ProgramAsm) -> (Result<(), VmError>, usize) {
        let source = asm.text("chain");
        let words = WordSet::FALLOUT2.with_mods(true);
        let bytes = emit::int::assemble(&source, &super::super::WORDS).expect("assembles");
        let program = IntProgram::parse_in(&bytes, &words, false).expect("loads");
        let findings = stack_check::check("chain.int", &program, &Table::new(words), &[]);
        let mut vm = Vm::new(program);
        let mut outcome = Ok(());
        for _ in 0..1000 {
            match vm.run(&mut NoHost, 1000) {
                Ok(RunOutcome::Budget) => {}
                Ok(_) => break,
                Err(e) => {
                    outcome = Err(e);
                    break;
                }
            }
        }
        (outcome, findings.len())
    }

    #[test]
    fn the_stack_peak_adds_the_frames_of_a_call_chain() {
        let asm = chain(120);
        // Every frame is under the per-procedure limit...
        assert!(asm.deepest().0 <= MAX_FRAME_VALUES);
        // ...but `a`, `b` and `c` hold 120 each on top of one another,
        // under the saved host context.
        let (peak, entry) = asm.stack_peak().unwrap();
        assert_eq!(entry, "start");
        assert!(peak > STACK_VALUES, "{peak}");
        // The engine's stack model checks each procedure alone and finds
        // nothing; the machine overflows when the chain runs.
        let (outcome, findings) = run(&asm);
        assert_eq!(findings, 0);
        assert!(matches!(outcome, Err(VmError::Overflow)), "{outcome:?}");
        // A chain within the bound runs.
        let small = chain(60);
        let (peak, _) = small.stack_peak().unwrap();
        assert!(peak <= STACK_VALUES, "{peak}");
        let (outcome, findings) = run(&small);
        assert_eq!((outcome, findings), (Ok(()), 0));
    }

    #[test]
    fn the_longest_run_is_what_the_machine_executes() {
        // A dear arm behind a condition, a cheap one, then a call.
        let program = |taken: i32| {
            let mut start = Proc::new("start");
            let slot = start.temp();
            let (other, done) = (start.label(), start.label());
            start.branch_false(&other, |p| {
                p.push_i(taken);
                p.push_i(1);
                p.binary("eq");
            });
            for value in 0..20 {
                start.push_i(value);
                start.store_local(slot);
            }
            start.jump(&done);
            start.place(&other);
            start.push_i(7);
            start.store_local(slot);
            start.place(&done);
            start.call_stmt("a");
            let mut asm = ProgramAsm::default();
            asm.add(start);
            asm.add(proc_with("a", 3, None));
            asm
        };
        let executed = |asm: &ProgramAsm| {
            let words = WordSet::FALLOUT2.with_mods(true);
            let bytes = emit::int::assemble(&asm.text("t"), &super::super::WORDS).unwrap();
            let mut vm = Vm::new(IntProgram::parse_in(&bytes, &words, false).unwrap());
            let mut count = 0;
            while matches!(vm.step(&mut NoHost).unwrap(), RunOutcome::Budget) {
                count += 1;
            }
            count
        };
        let (dear, cheap) = (executed(&program(1)), executed(&program(0)));
        // Both runs have the same start and end round the procedure; the
        // dear arm is what the longest path takes.
        let longest = program(0).longest_run();
        assert_eq!((longest.entry.as_str(), longest.loops), ("start", false));
        assert_eq!(program(1).longest_run(), longest);
        assert!(cheap < longest.steps && longest.steps <= dear);
        assert!(dear - longest.steps < 12, "{dear} {longest:?}");
    }

    #[test]
    fn a_loop_on_the_longest_path_is_told() {
        let mut p = Proc::new("start");
        let (head, out) = (p.label(), p.label());
        p.place(&head);
        p.branch_false(&out, |p| p.push_i(0));
        p.jump(&head);
        p.place(&out);
        let mut asm = ProgramAsm::default();
        asm.add(p);
        assert!(asm.longest_run().loops);
    }

    #[test]
    fn a_call_cycle_or_a_missing_procedure_has_no_peak() {
        let mut asm = ProgramAsm::default();
        asm.add(proc_with("start", 0, Some("a")));
        asm.add(proc_with("a", 0, Some("start")));
        assert!(asm.stack_peak().unwrap_err().contains("calls itself"));
        let mut asm = ProgramAsm::default();
        asm.add(proc_with("start", 0, Some("gone")));
        assert!(asm.stack_peak().unwrap_err().contains("does not have"));
    }
}
