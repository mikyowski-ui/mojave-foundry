//! Readers (SPEC-024a Revision 7, `[[readers]]`): terminals, message boxes
//! with buttons and notes, lowered to data-driven modal screens that a
//! program opens with `mod_reader_open`. Each reader is an
//! [`emit::Reader`] in the plan ([`crate::lowered::ReaderSpec`]); the `sim`
//! stage registers it (`emit::ModLayer::register_reader`).
//!
//! **Engine semantics relied on.** `mod_reader_open(id, object)` is modal:
//! the program waits at the next instruction, the world does not advance,
//! and the word gives the reader's result when it closes: a terminal's
//! closing entry's `result` (0 for Esc and `close`, -2 for a lockout), a
//! document's 1 (closed on its last page), 0 (earlier) or 2 ("take a
//! copy", which sets `copy_gvar` to 1). It gives -1 at once when it cannot
//! open: no layer registers the id, the caller is a hook member or session
//! setup, or another modal screen is open (a reader, a message box or a
//! game dialogue). `page` and `menu` entries keep the reader open; a skill
//! lock makes one skill check per try, counts failures in `attempts_gvar`
//! and keeps the unlock in `unlocked_gvar`. An entry shows only while one
//! global is at least a value. At most 9 entries make one menu.
//!
//! **Terminals.** One reader per terminal record of a terminal program
//! (the terminal, then each sub-terminal it reaches). An item whose only
//! effect is text (its result text or its note) is a `page` entry; an item
//! with a result script, a note to add or a sub-terminal is a `result`
//! entry with a code of its own: the program runs the item's script (and
//! adds the note), shows its text as a document reader, then opens the
//! sub-terminal's reader, or the same one again. Esc goes back to the
//! terminal that leads to a sub-terminal, and closes from the top. An item
//! shown under a condition gets a visibility global (keyed by the item's
//! id): the program sets it from the lowered condition just before it
//! opens the reader, and the entry shows while it is 1, so every condition
//! is exact at the moment the reader opens (the reader is modal and the
//! world does not advance while it is open). An item false at build time
//! is left out. More than 9 entries: the ninth is a
//! "More" sub-menu with the rest (recursively). A locked terminal: a
//! Science skill lock with modifier 100 minus the required skill (owner
//! decision 3: at the required skill the check passes), 4 attempts;
//! holding the password note unlocks it before it opens; a password-only
//! terminal opens only with the note (the source's password is a note
//! held, not a typed word, so the reader's typed password is not used).
//! The hack's XP is given when the unlock global turns on during a visit.
//!
//! **Message boxes with buttons.** One reader per message (layer-wide): a
//! paper-style menu with the title and text as the header and one `result`
//! entry per button (result = button index + 1; Esc counts as the last
//! button shown, never a hidden one; a conditioned button has a
//! visibility global as an item does). `ShowMessage` opens it and stores the button in the campaign
//! global `GetButtonPressed` reads (and clears to -1), with its caller in
//! a second global: the program and, in an object program, its object's
//! tile. `GetButtonPressed` gives the button only to that caller (-1 to
//! any other), as the source engine gives each script instance its own
//! message box's button: three leaking pipes polling `GetButtonPressed`
//! in their `GameMode` no longer take the bomb's button. When it cannot open
//! (a dialogue is open), the message waits in a global and the quest
//! dispatcher opens it on its next run; `GetButtonPressed` gives -1 until
//! then. A text too tall for the header keeps what fits, and a first entry
//! "Full text" (label 36) shows the whole text as a page.
//!
//! **Notes.** A note item's program opens a document reader of the note
//! (title, paragraphs; "take a copy" sets the note's holodisk global) when
//! the item is used. A voice note (a holotape) plays its topic's INFO, and
//! the source runs that INFO's result scripts when it has played: when the
//! reader closes on its last page or takes a copy (result 1 or 2), the
//! program runs the begin and end result scripts of the first INFO of the
//! topic whose conditions pass, the speaker's terms (`GetIsID`,
//! `GetIsVoiceType` and the other identity terms on the subject, which only
//! pick the voice) taken as true ([`Gen::voice_results`]).
//!
//! **Writer limits kept** (`emit::reader`): ids `[a-z0-9_-]` of at most 32
//! bytes; entry lines of 1 to 60 bytes, titles of at most 64 (longer ones
//! are cut, reported); headers of at most 12 lines and 12 wrapped rows;
//! records of at most 1,023 bytes (paragraphs are cut at spaces); bodies of
//! at most 499 blocks (the rest is cut, reported); no empty paragraph.

use emit::reader::{COLUMNS, ENTRY_TEXT_BYTES, MAX_HEADER_ROWS, wrapped_rows};
use emit::{
    Document, EntryCondition, Reader, ReaderAction, ReaderBlock, ReaderEntry, ReaderStyle,
    SkillLock, Terminal as ReaderTerminal,
};
use std::collections::BTreeMap;

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::words::{self as hw};
use crate::ir::{Cond, Module, SimId, Terminal};
use crate::lowered::{Outcome, ReaderSpec, ReaderWhat};
use crate::numbering::Numbering;

/// The SPEC-013 index of Science.
pub const SCIENCE: i32 = 12;
/// Failed hacking attempts before a lockout (the source allows four).
pub const HACK_ATTEMPTS: u8 = 4;
/// The most entries of one reader menu.
pub const MENU_ENTRIES: usize = 9;
/// The longest record written (the writer's limit is 1,023 bytes).
const RECORD_BYTES: usize = 900;
/// The part of a note item's reader id after its program's row.
const NOTE_READER: &str = "1";
/// The most blocks of a body.
const BODY_BLOCKS: usize = 499;

/// An entry's condition: shown while its visibility global is 1, which
/// the program sets from the source condition just before it opens the
/// reader (the reader is modal and the world does not advance while it is
/// open, so the condition cannot change under it). `Err` when the
/// condition is false at build time (the entry is left out).
fn visibility(
    numbers: &Numbering,
    cond: &Cond,
    key: &SimId,
) -> Result<Option<(EntryCondition, u32)>, ()> {
    if matches!(cond, Cond::False) {
        return Err(());
    }
    if !crate::terminals::needs_visibility(cond) {
        return Ok(None);
    }
    Ok(numbers
        .global(key)
        .map(|gvar| (EntryCondition { gvar, min: 1 }, gvar)))
}

/// A text as the game's bytes (the message writer's rules: braces as
/// parentheses, line breaks as spaces, control characters dropped).
fn bytes(text: &str) -> Vec<u8> {
    let mut changes = 0;
    crate::tables::msg_text(text, &mut changes)
}

/// `text` cut to `max` bytes (at a space when one is near); whether it was
/// cut.
fn cut(mut text: Vec<u8>, max: usize) -> (Vec<u8>, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let at = text[..max]
        .iter()
        .rposition(|b| *b == b' ')
        .filter(|at| *at > max / 2)
        .unwrap_or(max);
    text.truncate(at);
    while text.last() == Some(&b' ') {
        text.pop();
    }
    (text, true)
}

/// An entry line: 1 to 60 bytes.
fn entry_text(text: &str) -> (Vec<u8>, bool) {
    let (mut line, was_cut) = cut(bytes(text.trim()), ENTRY_TEXT_BYTES);
    if line.is_empty() {
        line = b"...".to_vec();
    }
    (line, was_cut)
}

/// Splits a text into paragraphs at its line breaks.
pub(crate) fn paragraphs(text: &str) -> Vec<String> {
    text.split(['\n', '\r'])
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

/// A paragraph's bytes cut into records of at most [`RECORD_BYTES`], at
/// spaces where it can.
fn records(paragraph: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = paragraph;
    while rest.len() > RECORD_BYTES {
        let at = rest[..RECORD_BYTES]
            .iter()
            .rposition(|b| *b == b' ')
            .filter(|at| *at > 0)
            .unwrap_or(RECORD_BYTES);
        out.push(rest[..at].to_vec());
        rest = &rest[at..];
        while rest.first() == Some(&b' ') {
            rest = &rest[1..];
        }
    }
    if !rest.is_empty() {
        out.push(rest.to_vec());
    }
    out
}

/// A body of paragraphs: a blank row between paragraphs; at most
/// [`BODY_BLOCKS`] blocks; whether it was cut.
fn body(paragraphs: &[String]) -> (Vec<ReaderBlock>, bool) {
    let mut out = Vec::new();
    for paragraph in paragraphs {
        let text = bytes(paragraph.trim());
        if text.iter().all(|b| *b == b' ') {
            continue;
        }
        if !out.is_empty() {
            out.push(ReaderBlock::Blank);
        }
        for record in records(&text) {
            // A paragraph that is exactly a marker would be read as one.
            let record = if record.starts_with(b"**END-") {
                [b" ".as_slice(), &record].concat()
            } else {
                record
            };
            out.push(ReaderBlock::Paragraph(record));
        }
    }
    let was_cut = out.len() > BODY_BLOCKS;
    out.truncate(BODY_BLOCKS);
    if matches!(out.last(), Some(ReaderBlock::Blank)) {
        out.pop();
    }
    (out, was_cut)
}

/// Header lines that fit: at most 12 lines and 12 wrapped rows in all;
/// whether any text was left out.
fn header(lines: &[String]) -> (Vec<Vec<u8>>, bool) {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut rows = 0;
    let mut left_out = false;
    for line in lines {
        let mut text = bytes(line.trim());
        if text.is_empty() {
            continue;
        }
        if out.len() == MAX_HEADER_ROWS {
            left_out = true;
            break;
        }
        let room = MAX_HEADER_ROWS - rows;
        if room == 0 {
            left_out = true;
            break;
        }
        while wrapped_rows(&text) > room {
            let (shorter, _) = cut(text, (room * COLUMNS).saturating_sub(COLUMNS / 2).max(1));
            text = shorter;
            left_out = true;
            if text.is_empty() {
                break;
            }
        }
        if text.is_empty() {
            break;
        }
        rows += wrapped_rows(&text);
        out.push(text);
    }
    (out, left_out)
}

/// A menu of more than 9 entries as 8, then a "More" sub-menu with the
/// rest (recursively).
fn fit_menu(mut entries: Vec<ReaderEntry>, more: &mut usize) -> Vec<ReaderEntry> {
    if entries.len() <= MENU_ENTRIES {
        return entries;
    }
    let rest = entries.split_off(MENU_ENTRIES - 1);
    *more += 1;
    let id = format!("more{more}");
    let sub = fit_menu(rest, more);
    entries.push(ReaderEntry::new(
        &id,
        crate::texts::label_text(crate::texts::MORE_LABEL).as_bytes(),
        ReaderAction::Menu(sub),
    ));
    entries
}

/// The readers of one program, and what they could not express.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReaderBook {
    /// The readers.
    pub readers: Vec<ReaderSpec>,
    /// What the readers could not express: (owner, what).
    pub notes: Vec<(String, String)>,
}

/// A message box with buttons as the layer's reader.
#[derive(Debug, Clone)]
pub(crate) struct MessageReader {
    /// The reader id.
    pub id: String,
    /// Its ordinal among the layer's message readers (from 0).
    pub ordinal: usize,
    /// The index of its last button (Esc's when no button is shown).
    pub last: i32,
    /// Esc's button: the buttons the reader holds from the last one back
    /// to the last that is always shown, each with its visibility global
    /// (`None`: always shown). Esc counts as the last button shown when
    /// the reader opened, never a hidden one.
    pub esc: Vec<(i32, Option<u32>)>,
    /// The visibility global of each conditioned button, with its
    /// condition, set before the reader opens.
    pub visibility: Vec<(u32, Cond)>,
}

/// The layer's message readers: one per message box with buttons the
/// module holds, ids `m<first script row>-<k>`.
pub(crate) fn message_book(
    module: &Module,
    numbers: &Numbering,
) -> (BTreeMap<SimId, MessageReader>, ReaderBook) {
    let first = numbers.programs.first().map_or(0, |p| p.row);
    let mut book = ReaderBook::default();
    let mut readers = BTreeMap::new();
    let text = |id: crate::ir::TextId| {
        module
            .texts
            .get(id.0 as usize)
            .map(|t| t.source.clone())
            .unwrap_or_default()
    };
    for (id, message) in &module.messages {
        if message.buttons.is_empty() {
            continue;
        }
        let ordinal = readers.len();
        let reader = format!("m{first}-{}", ordinal + 1);
        let owner = message.editor_id.clone();
        let mut lines: Vec<String> = Vec::new();
        if let Some(title) = message.title {
            lines.push(text(title));
        }
        if let Some(t) = message.text {
            lines.extend(paragraphs(&text(t)));
        }
        if lines.is_empty() {
            lines.push(message.editor_id.clone());
        }
        let (head, left_out) = header(&lines);
        let mut entries = Vec::new();
        let mut shown = Vec::new();
        let mut esc = Vec::new();
        let mut full: Vec<String> = Vec::new();
        for (index, (label, cond)) in message.buttons.iter().enumerate() {
            let Ok(gate) = visibility(numbers, cond, &id.with_sub(index as u32 + 1)) else {
                continue;
            };
            esc.push((index as i32, gate.as_ref().map(|(_, g)| *g)));
            let condition = gate.map(|(c, g)| {
                shown.push((g, cond.clone()));
                c
            });
            let label = text(*label);
            let (line, was_cut) = entry_text(&label);
            if was_cut {
                full.push(format!("[{}] {}", entries.len() + 1, label.trim()));
            }
            entries.push(ReaderEntry {
                id: format!("b{}", index + 1),
                text: line,
                condition,
                action: ReaderAction::Result(index as i32 + 1),
            });
        }
        if left_out || !full.is_empty() {
            // The whole text and the buttons' full lines, as a page before
            // the buttons.
            let mut page_lines = if left_out { lines.clone() } else { Vec::new() };
            page_lines.extend(full.iter().cloned());
            let (page, _) = body(&page_lines);
            entries.insert(
                0,
                ReaderEntry::new(
                    "text",
                    crate::texts::label_text(crate::texts::FULL_TEXT_LABEL).as_bytes(),
                    ReaderAction::Page(page),
                ),
            );
            if left_out {
                book.notes.push((
                    owner.clone(),
                    "text taller than the header: the whole text on a page".to_owned(),
                ));
            }
            if !full.is_empty() {
                book.notes.push((
                    owner.clone(),
                    format!(
                        "{} button line(s) over 60 bytes: cut, the full lines on a page",
                        full.len()
                    ),
                ));
            }
        }
        // Esc's order: from the last button back to the last always shown.
        esc.reverse();
        if let Some(keep) = esc.iter().position(|(_, g)| g.is_none()) {
            esc.truncate(keep + 1);
        }
        let mut more = 0;
        let menu = fit_menu(entries, &mut more);
        book.readers.push(ReaderSpec {
            id: reader.clone(),
            owner,
            what: ReaderWhat::MessageBox,
            reader: Reader::Terminal(ReaderTerminal {
                style: ReaderStyle::Paper,
                header: head,
                menu,
                ..ReaderTerminal::default()
            }),
        });
        readers.insert(
            id.clone(),
            MessageReader {
                id: reader,
                ordinal,
                last: message.buttons.len() as i32 - 1,
                esc,
                visibility: shown,
            },
        );
    }
    (readers, book)
}

/// Visibility globals with the conditions that set them before a reader
/// opens.
type Gates = Vec<(u32, Cond)>;

/// One terminal item that the program handles when its reader closes.
#[derive(Debug, Clone)]
struct ItemAction {
    /// The reader result that names it.
    code: i32,
    /// The procedure that runs its script and adds its note.
    procedure: Option<String>,
    /// A document reader showing its text after it ran.
    doc: Option<String>,
    /// The reader (node index) to open next.
    next: usize,
}

impl Gen<'_, '_> {
    /// A reader id of this program, from its script row.
    pub(crate) fn reader_id(&self, what: &str) -> String {
        format!("r{}-{what}", self.list - 1)
    }

    /// The program's readers, made on first use.
    pub(crate) fn book(&mut self) -> &mut ReaderBook {
        self.book.get_or_insert_with(ReaderBook::default)
    }

    /// Sets each visibility global from its condition (1 when it holds).
    fn set_visibility(&mut self, p: &mut Proc, gates: &[(u32, Cond)]) {
        for (g, cond) in gates {
            self.set_global_with(p, *g, |gw, p| {
                gw.test_value(p, |g2, p, fail| g2.cond_false(p, cond, fail));
            });
        }
    }

    /// Pushes `mod_reader_open(id, self_obj or 0)`'s result.
    pub(crate) fn open_reader(&mut self, p: &mut Proc, id: &str, on_self: bool) {
        let label = self.asm.literal(id);
        p.push_s(&label);
        if on_self {
            self.self_obj(p);
        } else {
            p.push_i(0);
        }
        p.host(hw::MOD_READER_OPEN);
        self.arm_tick(p);
    }

    /// A document reader of this program.
    fn document_reader(
        &mut self,
        what: &str,
        kind: ReaderWhat,
        title: &str,
        paragraphs: &[String],
        copy: Option<u32>,
        owner: &str,
    ) -> String {
        let id = self.reader_id(what);
        let (title, title_cut) = cut(bytes(title.trim()), COLUMNS);
        let (body, body_cut) = body(paragraphs);
        let book = self.book();
        if title_cut {
            book.notes
                .push((owner.to_owned(), "document title cut".to_owned()));
        }
        if body_cut {
            book.notes.push((
                owner.to_owned(),
                "document text cut to 499 blocks".to_owned(),
            ));
        }
        book.readers.push(ReaderSpec {
            id: id.clone(),
            owner: owner.to_owned(),
            what: kind,
            reader: Reader::Document(Document {
                style: ReaderStyle::Terminal,
                title,
                body,
                copy_gvar: copy,
            }),
        });
        id
    }

    /// A note's title and paragraphs (its holodisk's).
    fn note_paragraphs(&self, note: &SimId) -> (String, Vec<String>) {
        let module = self.ctx.module;
        let title = module
            .notes
            .get(note)
            .and_then(|n| n.title)
            .map(|t| self.text(t))
            .unwrap_or_default();
        let body = match module.holodisks.get(note) {
            Some(disk) => disk.paragraphs.iter().map(|t| self.text(*t)).collect(),
            None => self
                .note_text(note)
                .map(|t| paragraphs(&t))
                .unwrap_or_default(),
        };
        (title, body)
    }

    /// A note item's program (spec 9.2): picking it up adds the note;
    /// using it (in the world or from the inventory) opens it as a
    /// document reader whose "take a copy" adds it too.
    pub fn note_reader_program(&mut self, note: &SimId) {
        self.scope.section = Some(Section::Terminals);
        let mut p = Proc::new("pickup_p_proc");
        self.add_note(&mut p, note);
        self.asm.add(p);
        let (title, body) = self.note_paragraphs(note);
        let copy = self.ctx.numbers.global(note);
        let owner = note.form.to_string();
        let id = self.document_reader(NOTE_READER, ReaderWhat::Note, &title, &body, copy, &owner);
        let mut p = Proc::new("use_p_proc");
        self.open_reader(&mut p, &id, true);
        self.results_when_read(&mut p, note);
        p.host(hw::SCRIPT_OVERRIDES);
        self.asm.add(p);
        self.count_in(
            Section::Terminals,
            Outcome::Compiled,
            "note as a document reader",
        );
    }

    /// Takes a reader's result from the stack: when `note` is a recording
    /// with a result script and was read to its last page (or a copy taken),
    /// the script runs ([`Self::play_results`]).
    pub(crate) fn results_when_read(&mut self, p: &mut Proc, note: &SimId) {
        if crate::recordings::scripted_lines(self.ctx.module, note).is_empty() {
            p.pop();
            return;
        }
        let r = p.temp();
        p.store_local(r);
        let end = p.label();
        p.branch_false(&end, |p| {
            p.fetch_local(r);
            p.push_i(1);
            p.binary("ge");
        });
        self.play_results(p, note);
        p.place(&end);
        self.count_in(
            Section::Terminals,
            Outcome::Compiled,
            "voice note: its INFO's result scripts run when it has played",
        );
    }

    /// Runs a recording's result scripts, those of its first line whose
    /// conditions pass, unless they have run (`crate::recordings`). The
    /// global is set before they run: a script that ends its procedure or
    /// opens a box of its own does not run again.
    pub(crate) fn play_results(&mut self, p: &mut Proc, note: &SimId) {
        let played = self.global(&crate::recordings::played_global(note));
        let end = p.label();
        if let Some(played) = played {
            p.branch_false(&end, |p| {
                p.push_i(played as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(crate::recordings::PLAYED);
                p.binary("ne");
            });
        }
        for (cond, body) in self.voice_results(note) {
            let next = p.label();
            self.cond_false(p, &cond, &next);
            if let Some(played) = played {
                self.set_global(p, played, crate::recordings::PLAYED);
            }
            self.block(p, &body);
            p.at_statement();
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
    }

    /// The program of a note's item, when one is placed.
    fn note_program(&self, note: &SimId) -> Option<&crate::numbering::ProgramNumber> {
        self.ctx
            .numbers
            .program(&crate::numbering::ProgramKey::Note(note.clone()))
    }

    /// The id [`Self::note_reader`] gives the note's reader.
    pub(crate) fn note_reader_id(&self, note: &SimId, n: usize) -> String {
        match self.note_program(note) {
            Some(program) => format!("r{}-{NOTE_READER}", program.row),
            None => self.reader_id(&format!("n{n}")),
        }
    }

    /// The reader of a note for the item watcher: the one its item's
    /// program has, else one of this program, `n` telling them apart.
    pub(crate) fn note_reader(&mut self, note: &SimId, n: usize) -> String {
        if self.note_program(note).is_some() {
            return self.note_reader_id(note, n);
        }
        let (title, body) = self.note_paragraphs(note);
        let owner = note.form.to_string();
        self.document_reader(
            &format!("n{n}"),
            ReaderWhat::Note,
            &title,
            &body,
            None,
            &owner,
        )
    }

    /// A voice note's INFOs with a result script, in topic order: each
    /// INFO's condition with the speaker's identity terms taken as true,
    /// and its begin then end result script (module notes). Empty for any
    /// other note.
    fn voice_results(&self, note: &SimId) -> Vec<(Cond, Vec<crate::ir::Stmt>)> {
        crate::recordings::scripted_lines(self.ctx.module, note)
            .into_iter()
            .map(|info| {
                let body: Vec<crate::ir::Stmt> = info
                    .begin
                    .iter()
                    .chain(info.end.iter())
                    .flat_map(|b| b.body.iter().cloned())
                    .collect();
                (without_speaker(&info.condition), body)
            })
            .collect()
    }

    /// A terminal program's readers and procedures (module notes); the
    /// base script's `OnActivate` bodies (`activate`) run first on use, and
    /// the terminal opens only when one calls `Activate`.
    pub fn terminal_readers(&mut self, root: &SimId, activate: &[Vec<crate::ir::Stmt>]) {
        let program = self.ctx.module.terminal_programs.get(root).cloned();
        let nodes = match &program {
            Some(program) => self.menu_nodes(&program.menus),
            None => self.terminal_nodes(root),
        };
        let hack = program.as_ref().and_then(|p| p.hack.clone());
        if !self.ctx.module.terminals.contains_key(root) {
            return;
        }
        self.scope.section = Some(Section::Terminals);
        let unlocked = self
            .ctx
            .numbers
            .global(&root.with_sub(crate::terminals::TERMINAL_UNLOCKED));
        let attempts = self
            .ctx
            .numbers
            .global(&root.with_sub(crate::terminals::TERMINAL_ATTEMPTS));

        // The readers, one per terminal record, and what each item does.
        let mut actions: Vec<ItemAction> = Vec::new();
        let mut readers: Vec<Option<(String, Gates)>> = Vec::new();
        for (n, (id, _)) in nodes.iter().enumerate() {
            let Some(terminal) = self.ctx.module.terminals.get(id).cloned() else {
                readers.push(None);
                continue;
            };
            let lock = if n == 0 { hack.as_ref() } else { None };
            let mut gates = Vec::new();
            let reader = self.terminal_reader(
                n,
                &terminal,
                &nodes,
                lock,
                unlocked,
                attempts,
                &mut actions,
                &mut gates,
            );
            readers.push(Some((reader, gates)));
        }

        // The item procedures.
        for (node, (id, _)) in nodes.iter().enumerate() {
            let Some(terminal) = self.ctx.module.terminals.get(id).cloned() else {
                continue;
            };
            for (i, item) in terminal.items.iter().enumerate() {
                let name = format!("ti_{}_{}", node + 1, i + 1);
                if !actions
                    .iter()
                    .any(|a| a.procedure.as_deref() == Some(name.as_str()))
                {
                    continue;
                }
                let mut p = Proc::new(&name);
                self.scope.temps.clear();
                if let Some(body) = item
                    .script
                    .as_ref()
                    .and_then(|s| self.ctx.module.scripts.get(s))
                    .and_then(|s| s.blocks.first())
                    .map(|b| b.body.clone())
                {
                    self.block(&mut p, &body);
                }
                if let Some(note) = &item.show_note
                    && item.add_note
                {
                    self.add_note(&mut p, note);
                }
                self.asm.add(p);
            }
        }

        // The run: open, act on the result, open the next.
        let mut p = Proc::new("t_run");
        self.scope.temps.clear();
        let end = p.label();
        let before = p.temp();
        p.keep(before);
        p.push_i(1);
        p.store_local(before);
        if let Some(hack) = &hack {
            if let (Some(note), Some(g)) = (&hack.password, unlocked)
                && let Some(n) = self.ctx.numbers.global(note)
            {
                // Holding the password note unlocks it.
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.push_i(n as i32);
                    p.host(hw::GLOBAL_VAR);
                });
                self.set_global(&mut p, g, 1);
                p.place(&skip);
            }
            if hack.science.is_none() {
                // Password only: closed without the note.
                let open = p.label();
                if let Some(g) = unlocked {
                    p.branch_false(&open, |p| {
                        p.push_i(g as i32);
                        p.host(hw::GLOBAL_VAR);
                        p.push_i(0);
                        p.binary("eq");
                    });
                }
                let label = self.label(crate::texts::LOCKED_LABEL);
                self.message_str(&mut p, label);
                p.host(hw::DISPLAY_MSG);
                p.jump(&end);
                p.place(&open);
            }
            if let Some(g) = unlocked {
                p.push_i(g as i32);
                p.host(hw::GLOBAL_VAR);
                p.store_local(before);
            }
        }
        let cur = p.temp();
        p.keep(cur);
        let result = p.temp();
        p.keep(result);
        p.push_i(1);
        p.store_local(cur);
        p.push_i(-1);
        p.store_local(result);
        let top = p.label();
        p.place(&top);
        for (n, reader) in readers.iter().enumerate() {
            let Some((reader, gates)) = reader else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(cur);
                p.push_i(n as i32 + 1);
                p.binary("eq");
            });
            self.set_visibility(&mut p, gates);
            self.open_reader(&mut p, reader, true);
            p.store_local(result);
            p.place(&next);
        }
        if let Some(hack) = &hack
            && hack.xp > 0
            && let Some(g) = unlocked
        {
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.fetch_local(before);
                p.push_i(0);
                p.binary("eq");
            });
            p.branch_false(&skip, |p| {
                p.push_i(g as i32);
                p.host(hw::GLOBAL_VAR);
            });
            p.push_i(hack.xp);
            p.host(hw::GIVE_EXP_POINTS);
            p.push_i(1);
            p.store_local(before);
            p.place(&skip);
        }
        // Esc: back to the terminal that leads here, or out.
        let chosen = p.label();
        p.branch_false(&chosen, |p| {
            p.fetch_local(result);
            p.push_i(0);
            p.binary("eq");
        });
        for (n, (_, parent)) in nodes.iter().enumerate() {
            let Some(parent) = parent else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(cur);
                p.push_i(n as i32 + 1);
                p.binary("eq");
            });
            p.push_i(*parent as i32 + 1);
            p.store_local(cur);
            p.jump(&top);
            p.place(&next);
        }
        p.jump(&end);
        p.place(&chosen);
        // -1 (did not open) or -2 (locked out): out.
        p.branch_false(&end, |p| {
            p.fetch_local(result);
            p.push_i(0);
            p.binary("gt");
        });
        for action in &actions {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(result);
                p.push_i(action.code);
                p.binary("eq");
            });
            if let Some(procedure) = &action.procedure {
                p.call_stmt(procedure);
            }
            if let Some(doc) = &action.doc {
                self.open_reader(&mut p, doc, true);
                p.pop();
            }
            p.push_i(action.next as i32 + 1);
            p.store_local(cur);
            p.jump(&top);
            p.place(&next);
        }
        p.jump(&top);
        p.place(&end);
        self.asm.add(p);

        for (proc_name, skill) in [("use_p_proc", false), ("use_skill_on_p_proc", true)] {
            let mut p = Proc::new(proc_name);
            self.scope.temps.clear();
            let skip = p.label();
            let closed = p.label();
            if skill {
                p.branch_false(&skip, |p| {
                    p.host(hw::ACTION_BEING_USED);
                    p.push_i(SCIENCE);
                    p.binary("eq");
                });
            }
            self.unless_destroyed(&mut p, &closed);
            if !skill && !activate.is_empty() {
                // The script's activation: the terminal opens only when it
                // calls `Activate`.
                let flag = p.temp();
                self.scope.activation = Some(flag);
                let saved = self.scope.section;
                self.scope.section = Some(Section::Scripts);
                for body in activate {
                    self.block(&mut p, body);
                    self.count_in(Section::Scripts, Outcome::Compiled, "block");
                }
                self.scope.section = saved;
                self.scope.activation = None;
                p.branch_false(&closed, |p| p.fetch_local(flag));
            } else if !skill {
                // Its activation children (`crate::activation_parents`).
                self.pass_on(&mut p);
            }
            p.call_stmt("t_run");
            p.place(&closed);
            p.host(hw::SCRIPT_OVERRIDES);
            p.place(&skip);
            self.asm.add(p);
        }
        self.count_in(Section::Terminals, Outcome::Compiled, "terminal as readers");
    }

    /// One terminal record's reader; appends what its items do.
    #[allow(clippy::too_many_arguments)]
    fn terminal_reader(
        &mut self,
        n: usize,
        terminal: &Terminal,
        nodes: &[(SimId, Option<usize>)],
        lock: Option<&crate::ir::Hack>,
        unlocked: Option<u32>,
        attempts: Option<u32>,
        actions: &mut Vec<ItemAction>,
        gates: &mut Vec<(u32, Cond)>,
    ) -> String {
        let id = self.reader_id(&(n + 1).to_string());
        let owner = terminal.id.form.to_string();
        let header_text = terminal.header.map(|t| self.text(t)).unwrap_or_default();
        let (head, left_out) = header(&paragraphs(&header_text));
        let mut entries = Vec::new();
        if left_out {
            let (page, _) = body(&paragraphs(&header_text));
            entries.push(ReaderEntry::new(
                "header",
                crate::texts::label_text(crate::texts::FULL_TEXT_LABEL).as_bytes(),
                ReaderAction::Page(page),
            ));
            self.book().notes.push((
                owner.clone(),
                "header taller than 12 rows: the rest on a page".to_owned(),
            ));
        }
        for (i, item) in terminal.items.iter().enumerate() {
            let Ok(gate) = visibility(self.ctx.numbers, &item.condition, &item.id) else {
                self.count(
                    Outcome::Folded,
                    "terminal item false at build time: left out",
                );
                continue;
            };
            let condition = gate.map(|(c, g)| {
                gates.push((g, item.condition.clone()));
                c
            });
            let sub = item.submenu.as_ref();
            let next = match sub {
                Some(sub) => match nodes.iter().position(|(m, _)| m == sub) {
                    Some(m) => m,
                    // A sub-terminal not in the MIR: the item is dropped.
                    None => continue,
                },
                None => n,
            };
            let text = self.text(item.text);
            let (line, was_cut) = entry_text(&text);
            if was_cut {
                self.book().notes.push((
                    owner.clone(),
                    format!("item {} text cut to 60 bytes", i + 1),
                ));
            }
            let mut page_text: Vec<String> = item
                .result
                .map(|t| paragraphs(&self.text(t)))
                .unwrap_or_default();
            let mut title = text.clone();
            if page_text.is_empty()
                && let Some(note) = &item.show_note
            {
                let (t, b) = self.note_paragraphs(note);
                if !t.is_empty() {
                    title = t;
                }
                page_text = b;
            }
            let adds = item.show_note.is_some() && item.add_note;
            let runs = item.script.is_some() || adds || sub.is_some();
            let action = if !runs && !page_text.is_empty() {
                let (page, page_cut) = body(&page_text);
                if page_cut {
                    self.book()
                        .notes
                        .push((owner.clone(), format!("item {} page cut", i + 1)));
                }
                ReaderAction::Page(page)
            } else {
                let code = actions.len() as i32 + 1;
                let doc = (!page_text.is_empty()).then(|| {
                    self.document_reader(
                        &format!("d{code}"),
                        ReaderWhat::ItemText,
                        &title,
                        &page_text,
                        None,
                        &owner,
                    )
                });
                let procedure =
                    (item.script.is_some() || adds).then(|| format!("ti_{}_{}", n + 1, i + 1));
                actions.push(ItemAction {
                    code,
                    procedure,
                    doc,
                    next,
                });
                ReaderAction::Result(code)
            };
            entries.push(ReaderEntry {
                id: format!("i{}", i + 1),
                text: line,
                condition,
                action,
            });
        }
        let mut more = 0;
        let menu = fit_menu(entries, &mut more);
        let mut reader = ReaderTerminal {
            style: ReaderStyle::Terminal,
            header: head,
            menu,
            ..ReaderTerminal::default()
        };
        if let (Some(hack), Some(unlocked), Some(attempts)) = (lock, unlocked, attempts)
            && let Some(science) = hack.science
        {
            reader.skill_lock = Some(SkillLock {
                skill: SCIENCE as u8,
                modifier: 100 - i32::from(science),
            });
            reader.attempts = HACK_ATTEMPTS;
            reader.attempts_gvar = Some(attempts);
            reader.unlocked_gvar = Some(unlocked);
            reader.locked_text = Some(
                crate::texts::label_text(crate::texts::LOCKED_LABEL)
                    .as_bytes()
                    .to_vec(),
            );
            reader.lockout_text = Some(
                crate::texts::label_text(crate::texts::LOCKED_OUT_LABEL)
                    .as_bytes()
                    .to_vec(),
            );
        }
        self.book().readers.push(ReaderSpec {
            id: id.clone(),
            owner,
            what: ReaderWhat::Terminal,
            reader: Reader::Terminal(reader),
        });
        id
    }

    /// `ShowMessage` of a message box with buttons (module notes): opens
    /// its reader and stores the button `GetButtonPressed` gives.
    pub(crate) fn show_message_reader(&mut self, p: &mut Proc, message: &SimId) -> bool {
        let Some(reader) = self.ctx.message_readers.get(message).cloned() else {
            return false;
        };
        let (Some(button), Some(pending)) = (
            self.ctx.numbers.global(&SimId::button()),
            self.ctx.numbers.global(&SimId::button_pending()),
        ) else {
            return false;
        };
        let deferred = self
            .ctx
            .numbers
            .program(&crate::numbering::ProgramKey::Dispatcher)
            .is_some();
        let r = p.temp();
        let again = self.scope.shown.get(message).map(|&shown| {
            let again = p.label();
            p.branch_false(&again, |p| {
                p.fetch_local(shown);
                p.unary("not");
            });
            p.push_i(1);
            p.store_local(shown);
            again
        });
        // The caller the button is for, kept while the message waits too.
        if let Some(owner) = self.ctx.numbers.global(&SimId::button_owner()) {
            self.set_global_with(p, owner, |g, p| g.push_button_owner(p));
        }
        self.set_visibility(p, &reader.visibility);
        self.hold_the_search(p);
        self.open_reader(p, &reader.id, false);
        p.store_local(r);
        let opened = p.label();
        let end = p.label();
        p.branch_false(&opened, |p| {
            p.fetch_local(r);
            p.push_i(-1);
            p.binary("eq");
        });
        if deferred {
            // It could not open now (a dialogue is open): the dispatcher
            // shows it on its next run; until then no button is pressed.
            self.set_global(p, button, -1);
            self.set_global(p, pending, reader.ordinal as i32 + 1);
        } else {
            self.set_esc_button(p, button, &reader);
        }
        p.jump(&end);
        p.place(&opened);
        self.store_button(p, button, r, &reader);
        p.place(&end);
        if let Some(again) = again {
            p.place(&again);
        }
        true
    }

    /// `button := r > 0 ? r - 1 : Esc's` (Esc counts as the last button
    /// shown, [`MessageReader::esc`]).
    fn store_button(&mut self, p: &mut Proc, button: u32, r: u32, reader: &MessageReader) {
        let esc = p.label();
        let end = p.label();
        p.branch_false(&esc, |p| {
            p.fetch_local(r);
            p.push_i(0);
            p.binary("gt");
        });
        self.set_global_with(p, button, |_, p| {
            p.fetch_local(r);
            p.push_i(1);
            p.binary("sub");
        });
        p.jump(&end);
        p.place(&esc);
        self.set_esc_button(p, button, reader);
        p.place(&end);
    }

    /// `button :=` the last button shown: the first of
    /// [`MessageReader::esc`] that is always shown or whose visibility
    /// global is set, else the last button.
    fn set_esc_button(&mut self, p: &mut Proc, button: u32, reader: &MessageReader) {
        let end = p.label();
        let mut fallback = reader.last;
        for (index, gate) in &reader.esc {
            let Some(global) = gate else {
                fallback = *index;
                break;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(*global as i32);
                p.host(hw::GLOBAL_VAR);
            });
            self.set_global(p, button, *index);
            p.jump(&end);
            p.place(&next);
        }
        self.set_global(p, button, fallback);
        p.place(&end);
    }

    /// The dispatcher's `msg_pend`: a message box that could not open is
    /// opened now, and its button stored. `None` when the layer has none.
    pub(crate) fn pending_messages(&mut self) -> Option<Proc> {
        let readers: Vec<MessageReader> = self.ctx.message_readers.values().cloned().collect();
        let (Some(button), Some(pending)) = (
            self.ctx.numbers.global(&SimId::button()),
            self.ctx.numbers.global(&SimId::button_pending()),
        ) else {
            return None;
        };
        if readers.is_empty() {
            return None;
        }
        let mut p = Proc::new("msg_pend");
        let r = p.temp();
        let end = p.label();
        for reader in readers {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(pending as i32);
                p.host(hw::GLOBAL_VAR);
                p.push_i(reader.ordinal as i32 + 1);
                p.binary("eq");
            });
            self.set_visibility(&mut p, &reader.visibility);
            self.open_reader(&mut p, &reader.id, false);
            p.store_local(r);
            p.branch_false(&end, |p| {
                p.fetch_local(r);
                p.push_i(-1);
                p.binary("ne");
            });
            self.set_global(&mut p, pending, 0);
            self.store_button(&mut p, button, r, &reader);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        Some(p)
    }

    /// Pushes this caller's [`SimId::button_owner`] value: the program's
    /// index plus 1, times 40001, plus `tile_num(self_obj) + 1` in a
    /// program with an object, so each placed instance of one script is
    /// told apart.
    fn push_button_owner(&mut self, p: &mut Proc) {
        let first = self
            .ctx
            .numbers
            .programs
            .first()
            .map_or(0, |n| n.row as i32);
        let program = (self.list - 1 - first).max(0);
        p.push_i((program + 1) * 40_001);
        if self.scope.has_self {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.push_i(1);
            p.binary("add");
            p.binary("add");
        }
    }

    /// `GetButtonPressed`: the stored button, read once, by the caller that
    /// showed the message (`BUTTON_OWNER`); -1 for any other caller.
    /// Whether the layer has a message box with buttons.
    pub(crate) fn button_pressed(&mut self, p: &mut Proc) -> bool {
        let Some(button) = self.ctx.numbers.global(&SimId::button()) else {
            return false;
        };
        let t = p.temp();
        p.push_i(-1);
        p.store_local(t);
        let skip = p.label();
        if let Some(owner) = self.ctx.numbers.global(&SimId::button_owner()) {
            p.branch_false(&skip, |p| {
                p.push_i(owner as i32);
                p.host(hw::GLOBAL_VAR);
                self.push_button_owner(p);
                p.binary("eq");
            });
        }
        self.get_global(p, button);
        p.store_local(t);
        self.set_global(p, button, -1);
        p.place(&skip);
        p.fetch_local(t);
        true
    }
}

/// A condition with the terms that pick the speaker (identity terms run on
/// the subject: `GetIsID`, `GetIsVoiceType`, `GetIsSex`, `GetIsRace`,
/// `GetIsClass`, `GetIsCreature`, `GetIsReference`) taken as true: a voice
/// note has no speaker, its voice is the one the INFO names.
fn without_speaker(cond: &Cond) -> Cond {
    use crate::ir::{Expr, Func, RefExpr};
    const SPEAKER: &[&str] = &[
        "GetIsID",
        "GetIsVoiceType",
        "GetIsSex",
        "GetIsRace",
        "GetIsClass",
        "GetIsCreature",
        "GetIsReference",
    ];
    let mapped = match cond {
        Cond::Not(inner) => Cond::Not(Box::new(without_speaker(inner))),
        Cond::All(items) => Cond::All(items.iter().map(without_speaker).collect()),
        Cond::Any(items) => Cond::Any(items.iter().map(without_speaker).collect()),
        Cond::Cmp {
            lhs: Expr::Call(call),
            ..
        } if matches!(call.on, None | Some(RefExpr::SelfRef))
            && matches!(&call.func, Func::Known(id) if SPEAKER.contains(&id.name())) =>
        {
            Cond::True
        }
        other => other.clone(),
    };
    crate::cond::fold::simplify(&mapped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_kept() {
        let (line, was_cut) = entry_text(&"word ".repeat(30));
        assert!(was_cut && line.len() <= ENTRY_TEXT_BYTES && !line.is_empty());
        let (head, left_out) = header(&["x ".repeat(600)]);
        assert!(left_out);
        assert!(head.iter().map(|l| wrapped_rows(l)).sum::<usize>() <= MAX_HEADER_ROWS);
        let (blocks, was_cut) = body(&vec!["a".to_owned(); 600]);
        assert!(was_cut && blocks.len() <= BODY_BLOCKS);
        let long = "y".repeat(2000);
        assert!(
            records(long.as_bytes())
                .iter()
                .all(|r| r.len() <= RECORD_BYTES)
        );
        let mut more = 0;
        let menu = fit_menu(
            (0..20)
                .map(|i| ReaderEntry::new(&format!("e{i}"), b"x".as_slice(), ReaderAction::Close))
                .collect(),
            &mut more,
        );
        assert_eq!(menu.len(), 9);
        let ReaderAction::Menu(sub) = &menu[8].action else {
            panic!()
        };
        assert_eq!(sub.len(), 9);
    }
}
