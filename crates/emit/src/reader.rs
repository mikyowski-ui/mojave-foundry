//! Document and terminal readers (`[[readers]]`, SPEC-024a section 2.6 at
//! the pin, owner brief `docs/terminal-and-note-modal.md` there).
//!
//! A [`Reader`] is a typed description in text, not in message ids: the
//! writer allocates the ids, writes the reader's message file and its
//! definition file, and [`crate::ModLayer::register_reader`] adds both to a
//! layer with the manifest row. The engine's own parser
//! (`vault_formats::reader::ReaderDefinition::parse`) reads the definition
//! back before anything is stored.
//!
//! **Files.** Reader `id` writes
//!
//! - `data/readers/<id>.toml` ([`definition_path`]), the manifest row's
//!   `file`;
//! - `text/<language>/game/rdr_<id>.msg` ([`messages_path`]), named by the
//!   definition's `messages`.
//!
//! **Message ids**, allocated from [`FIRST_MESSAGE_ID`] in this order, each
//! text taking the next id:
//!
//! - document: the title, then the body (one id per block, then
//!   `**END-DISK**`);
//! - terminal: the header lines, the footer, the password, the locked text,
//!   the lockout text (each only when present), then every entry's line in
//!   file order, then every `Page` entry's body (blocks and `**END-DISK**`)
//!   in file order.
//!
//! **File order of entries.** A terminal's menus are a tree
//! ([`ReaderAction::Menu`] holds its sub-menu), flattened depth first: an
//! entry, then its sub-menu's entries, then its next sibling. The engine
//! numbers a menu's entries in file order among that menu's entries, so the
//! order of each menu is the order given.
//!
//! **Text** is bytes in the game's single-byte encoding, drawn as stored.
//! Refused: a control byte (below `0x20`, or `0x7F`) and `}`, which a
//! message file cannot carry; more than [`crate::msg::MSG_FIELD_BYTES`]
//! bytes; an empty paragraph (use [`ReaderBlock::Blank`]); and a paragraph
//! that is exactly one of the engine's markers. Lines the engine would cut
//! on screen are refused too, so nothing is lost silently: a title or
//! footer over [`COLUMNS`] bytes, an entry line over
//! [`ENTRY_TEXT_BYTES`], a header over [`MAX_HEADER_ROWS`] wrapped rows,
//! and a locked or lockout text taller than the rows left below the header.

use crate::EmitError;
use crate::msg::{MSG_FIELD_BYTES, MsgEntry, write_msg};
use vault_formats::reader::{
    ATTEMPTS, HEADER_LINES, MAX_MENU_ENTRIES, MAX_READER_BYTES, ReaderDefinition, SKILL_INDEXES,
    is_message_file, is_reader_id,
};

/// The reader grid's width in bytes (SPEC-024a section 2.6.4 item 1).
pub const COLUMNS: usize = 64;
/// The most wrapped rows a terminal header shows (section 2.6.4 item 5).
pub const MAX_HEADER_ROWS: usize = 12;
/// The longest entry line shown whole: the grid less the `[n] ` prefix.
pub const ENTRY_TEXT_BYTES: usize = COLUMNS - 4;
/// The most content ids the engine reads from a body's first id, the
/// closing `**END-DISK**` included (section 2.6.4 item 3).
pub const CONTENT_IDS: usize = 500;
/// The longest password the player can type (section 2.6.5 item 6).
pub const MAX_PASSWORD_BYTES: usize = 16;
/// The first message id a reader's message file uses.
pub const FIRST_MESSAGE_ID: i32 = 100;
/// The layer folder of definition files.
pub const READER_DIRECTORY: &str = "data/readers";

/// One blank row.
const END_PARAGRAPH: &[u8] = b"**END-PAR**";
/// A page break.
const END_PAGE: &[u8] = b"**END-PAGE**";
/// The end of a body.
const END_DISK: &[u8] = b"**END-DISK**";
/// The footer row; the lock screen keeps it and the two rows above.
const FOOTER_ROW: usize = 23;

/// How a reader is drawn; pagination never depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReaderStyle {
    /// Font text on a plain panel (a document's default).
    #[default]
    Paper,
    /// A one-colour fixed-cell font on black (a terminal's default).
    Terminal,
}

impl ReaderStyle {
    fn as_str(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Terminal => "terminal",
        }
    }
}

/// One piece of a body: the engine lays each out on the 64-column grid
/// and paginates on its own (20 body rows on a document page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderBlock {
    /// A paragraph: starts a new row and wraps at the last space.
    Paragraph(Vec<u8>),
    /// One blank row (`**END-PAR**`).
    Blank,
    /// The next block starts a new page (`**END-PAGE**`); one at the start
    /// of a page makes no empty page.
    PageBreak,
}

impl ReaderBlock {
    /// A paragraph of `text`.
    pub fn paragraph(text: impl Into<Vec<u8>>) -> Self {
        Self::Paragraph(text.into())
    }
}

/// A document: a title and pages of text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Document {
    /// Drawn style; [`ReaderStyle::Paper`] by default.
    pub style: ReaderStyle,
    /// The title, on the first row of every page: at most [`COLUMNS`]
    /// bytes, may be empty.
    pub title: Vec<u8>,
    /// The body, at most [`CONTENT_IDS`]` - 1` blocks.
    pub body: Vec<ReaderBlock>,
    /// The campaign global "take a copy" sets to 1, offered on the last
    /// page; `None` offers no copy.
    pub copy_gvar: Option<u32>,
}

/// The skill check that opens a locked terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillLock {
    /// A skill index, 0 to 17 (the Fallout 2 skill order: 12 is Science,
    /// 9 is Lockpick).
    pub skill: u8,
    /// Added to the player's effective skill for the check.
    pub modifier: i32,
}

/// The condition under which an entry shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryCondition {
    /// The campaign global read.
    pub gvar: u32,
    /// The entry shows while the global is at least this.
    pub min: i32,
}

/// What choosing an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderAction {
    /// Opens a sub-menu of these entries (1 to 9, recursively).
    Menu(Vec<ReaderEntry>),
    /// Shows these blocks as pages below the header.
    Page(Vec<ReaderBlock>),
    /// Sets campaign global `gvar` to `value`; the reader stays open.
    SetGvar { gvar: u32, value: i32 },
    /// Unlocks the object the reader was opened on, then closes with
    /// `result`.
    Unlock { result: i32 },
    /// Closes with `result` (the number `mod_reader_open` gives).
    Result(i32),
    /// Closes with result 0.
    Close,
}

/// One menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderEntry {
    /// `[a-z0-9_-]`, 1 to 32 bytes, unique in the terminal; what
    /// `mod_reader_last` gives after the entry is acted on.
    pub id: String,
    /// The entry's line, at most [`ENTRY_TEXT_BYTES`] bytes, not empty.
    pub text: Vec<u8>,
    /// Shown only while this holds; `None` always shows it.
    pub condition: Option<EntryCondition>,
    pub action: ReaderAction,
}

impl ReaderEntry {
    /// An entry shown always.
    pub fn new(id: &str, text: impl Into<Vec<u8>>, action: ReaderAction) -> Self {
        Self {
            id: id.to_owned(),
            text: text.into(),
            condition: None,
            action,
        }
    }
}

/// A terminal: a header, a menu tree and optional gates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// Drawn style; [`ReaderStyle::Terminal`] by default.
    pub style: ReaderStyle,
    /// Header paragraphs, 0 to 12, wrapping to at most [`MAX_HEADER_ROWS`]
    /// rows in all.
    pub header: Vec<Vec<u8>>,
    /// The bottom row's text, at most [`COLUMNS`] bytes.
    pub footer: Option<Vec<u8>>,
    /// A skill lock, passed before the password.
    pub skill_lock: Option<SkillLock>,
    /// A password: 1 to 16 printable ASCII bytes (`0x20` to `0x7E`),
    /// compared without ASCII case.
    pub password: Option<Vec<u8>>,
    /// Failed attempts before the lockout, 1 to 99 (default 3).
    pub attempts: u8,
    /// The campaign global failed attempts are counted in; required with a
    /// skill lock or a password.
    pub attempts_gvar: Option<u32>,
    /// The campaign global set to 1 once the gates are passed.
    pub unlocked_gvar: Option<u32>,
    /// The lock and password screens' text.
    pub locked_text: Option<Vec<u8>>,
    /// The lockout screen's text.
    pub lockout_text: Option<Vec<u8>>,
    /// The top menu, 0 to 9 entries.
    pub menu: Vec<ReaderEntry>,
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            style: ReaderStyle::Terminal,
            header: Vec::new(),
            footer: None,
            skill_lock: None,
            password: None,
            attempts: 3,
            attempts_gvar: None,
            unlocked_gvar: None,
            locked_text: None,
            lockout_text: None,
            menu: Vec::new(),
        }
    }
}

/// A reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reader {
    Document(Document),
    Terminal(Terminal),
}

/// The two files of one reader, as [`reader_files`] writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderFiles {
    /// [`definition_path`]: the manifest row's `file`.
    pub definition_path: String,
    /// The definition file, which the engine's parser accepts.
    pub definition: String,
    /// [`messages_path`].
    pub messages_path: String,
    /// The message file.
    pub messages: Vec<u8>,
}

/// The layer path of reader `id`'s definition file.
pub fn definition_path(id: &str) -> String {
    format!("{READER_DIRECTORY}/{id}.toml")
}

/// The message file name reader `id`'s definition names.
pub fn messages_file(id: &str) -> String {
    format!("rdr_{id}.msg")
}

/// The layer path of reader `id`'s message file under `language`
/// (lowercased, such as `english`).
pub fn messages_path(id: &str, language: &str) -> String {
    format!(
        "text/{}/game/{}",
        language.to_ascii_lowercase(),
        messages_file(id)
    )
}

/// The rows the engine wraps `text` into (its 64-column rule: at the last
/// space within 65 bytes, else cut at 64; at least one row).
pub fn wrapped_rows(text: &[u8]) -> usize {
    let mut rows = 1;
    let mut rest = text;
    while rest.len() > COLUMNS {
        rows += 1;
        rest = match rest[..=COLUMNS]
            .iter()
            .rposition(|byte| *byte == b' ')
            .filter(|at| *at > 0)
        {
            Some(at) => &rest[at + 1..],
            None => &rest[COLUMNS..],
        };
    }
    rows
}

/// Writes one reader's files, allocating its message ids.
struct Builder<'a> {
    id: &'a str,
    next: i32,
    messages: Vec<MsgEntry>,
}

impl Builder<'_> {
    fn fail<T>(&self, message: impl Into<String>) -> Result<T, EmitError> {
        Err(EmitError::Reader {
            id: self.id.to_owned(),
            message: message.into(),
        })
    }

    /// Bytes a message can carry and the grid draws.
    fn check_text(&self, what: &str, text: &[u8]) -> Result<(), EmitError> {
        if text.len() > MSG_FIELD_BYTES {
            return self.fail(format!(
                "{what}: {} bytes; a message holds at most {MSG_FIELD_BYTES}",
                text.len()
            ));
        }
        if let Some(byte) = text
            .iter()
            .find(|byte| **byte < 0x20 || **byte == 0x7f || **byte == b'}')
        {
            return self.fail(format!(
                "{what}: byte {byte:#04x} cannot be carried (a control byte or `}}`)"
            ));
        }
        Ok(())
    }

    /// Text at most `width` bytes.
    fn check_line(&self, what: &str, text: &[u8], width: usize) -> Result<(), EmitError> {
        self.check_text(what, text)?;
        if text.len() > width {
            return self.fail(format!(
                "{what}: {} bytes; the reader shows at most {width} on its row",
                text.len()
            ));
        }
        Ok(())
    }

    fn push(&mut self, text: &[u8]) -> i32 {
        let id = self.next;
        self.messages.push(MsgEntry::new(id, text));
        self.next += 1;
        id
    }

    /// A body's blocks and its closing marker; the first content id.
    fn body(&mut self, what: &str, blocks: &[ReaderBlock]) -> Result<i32, EmitError> {
        if blocks.len() >= CONTENT_IDS {
            return self.fail(format!(
                "{what}: {} blocks; the engine reads {CONTENT_IDS} ids, the end marker included",
                blocks.len()
            ));
        }
        for (index, block) in blocks.iter().enumerate() {
            if let ReaderBlock::Paragraph(text) = block {
                let at = format!("{what} block {index}");
                self.check_text(&at, text)?;
                if text.is_empty() {
                    return self.fail(format!("{at}: an empty paragraph (use a blank row)"));
                }
                if [END_PARAGRAPH, END_PAGE, END_DISK].contains(&text.as_slice()) {
                    return self.fail(format!("{at}: a paragraph that is a reader marker"));
                }
            }
        }
        let first = self.next;
        for block in blocks {
            match block {
                ReaderBlock::Paragraph(text) => self.push(text),
                ReaderBlock::Blank => self.push(END_PARAGRAPH),
                ReaderBlock::PageBreak => self.push(END_PAGE),
            };
        }
        self.push(END_DISK);
        Ok(first)
    }

    fn global(&self, key: &str, global: u32) -> Result<String, EmitError> {
        if i32::try_from(global).is_err() {
            return self.fail(format!("{key} {global} is above {}", i32::MAX));
        }
        Ok(format!("{key} = {global}\n"))
    }

    fn document(&mut self, document: &Document, out: &mut String) -> Result<(), EmitError> {
        self.check_line("title", &document.title, COLUMNS)?;
        let title = self.push(&document.title);
        let first = self.body("body", &document.body)?;
        out.push_str(&format!("title = {title}\nfirst = {first}\n"));
        if let Some(global) = document.copy_gvar {
            out.push_str(&self.global("copy_gvar", global)?);
        }
        Ok(())
    }

    fn terminal(&mut self, terminal: &Terminal, out: &mut String) -> Result<(), EmitError> {
        // Gates and their numbers.
        if !HEADER_LINES.contains(&(terminal.header.len() as i32)) {
            return self.fail(format!(
                "{} header lines; a terminal has {} to {}",
                terminal.header.len(),
                HEADER_LINES.start(),
                HEADER_LINES.end()
            ));
        }
        let mut header_rows = 0;
        for (index, line) in terminal.header.iter().enumerate() {
            self.check_text(&format!("header line {index}"), line)?;
            header_rows += wrapped_rows(line);
        }
        if header_rows > MAX_HEADER_ROWS {
            return self.fail(format!(
                "the header wraps to {header_rows} rows; a terminal shows {MAX_HEADER_ROWS}"
            ));
        }
        if let Some(footer) = &terminal.footer {
            self.check_line("footer", footer, COLUMNS)?;
        }
        if let Some(lock) = terminal.skill_lock
            && !SKILL_INDEXES.contains(&i32::from(lock.skill))
        {
            return self.fail(format!(
                "skill {} is outside {} to {}",
                lock.skill,
                SKILL_INDEXES.start(),
                SKILL_INDEXES.end()
            ));
        }
        if let Some(password) = &terminal.password
            && (password.is_empty()
                || password.len() > MAX_PASSWORD_BYTES
                || !password.iter().all(|byte| (0x20..=0x7e).contains(byte)))
        {
            return self.fail(format!(
                "a password is 1 to {MAX_PASSWORD_BYTES} printable ASCII bytes, which the \
                 player can type"
            ));
        }
        if !ATTEMPTS.contains(&i32::from(terminal.attempts)) {
            return self.fail(format!(
                "{} attempts; a terminal allows {} to {}",
                terminal.attempts,
                ATTEMPTS.start(),
                ATTEMPTS.end()
            ));
        }
        let gated = terminal.skill_lock.is_some() || terminal.password.is_some();
        if gated && terminal.attempts_gvar.is_none() {
            return self.fail("a skill lock or a password needs an attempts global");
        }
        let room = FOOTER_ROW.saturating_sub(header_rows + 1 + 3);
        for (what, text) in [
            ("locked text", &terminal.locked_text),
            ("lockout text", &terminal.lockout_text),
        ] {
            if let Some(text) = text {
                self.check_text(what, text)?;
                let rows = wrapped_rows(text);
                if rows > room {
                    return self.fail(format!(
                        "{what} wraps to {rows} rows; {room} fit below this header"
                    ));
                }
            }
        }

        // Entries, flattened depth first, and their checks.
        let mut flat: Vec<(&ReaderEntry, &str)> = Vec::new();
        self.flatten(&terminal.menu, "", &mut flat)?;
        for (index, (entry, _)) in flat.iter().enumerate() {
            if !is_reader_id(&entry.id) {
                return self.fail(format!(
                    "entry id {:?} is not 1 to 32 of a-z, 0-9, `_` and `-`",
                    entry.id
                ));
            }
            if flat[..index].iter().any(|(other, _)| other.id == entry.id) {
                return self.fail(format!("two entries have id {:?}", entry.id));
            }
            self.check_line(
                &format!("entry {}", entry.id),
                &entry.text,
                ENTRY_TEXT_BYTES,
            )?;
            if entry.text.is_empty() {
                return self.fail(format!("entry {}: an empty line", entry.id));
            }
            if let Some(condition) = entry.condition {
                self.global("condition_gvar", condition.gvar)?;
            }
            if let ReaderAction::SetGvar { gvar, .. } = entry.action {
                self.global("gvar", gvar)?;
            }
        }
        for global in [terminal.attempts_gvar, terminal.unlocked_gvar]
            .into_iter()
            .flatten()
        {
            self.global("global", global)?;
        }

        // Messages and keys, in the module's order.
        let header = self.next;
        for line in &terminal.header {
            self.push(line);
        }
        out.push_str(&format!(
            "header = {header}\nheader_lines = {}\n",
            terminal.header.len()
        ));
        if let Some(footer) = &terminal.footer {
            let footer = self.push(footer);
            out.push_str(&format!("footer = {footer}\n"));
        }
        if let Some(lock) = terminal.skill_lock {
            out.push_str(&format!(
                "lock_skill = {}\nlock_modifier = {}\n",
                lock.skill, lock.modifier
            ));
        }
        out.push_str(&format!("attempts = {}\n", terminal.attempts));
        if let Some(global) = terminal.attempts_gvar {
            out.push_str(&self.global("attempts_gvar", global)?);
        }
        if let Some(global) = terminal.unlocked_gvar {
            out.push_str(&self.global("unlocked_gvar", global)?);
        }
        for (key, text) in [
            ("password", &terminal.password),
            ("locked_text", &terminal.locked_text),
            ("lockout_text", &terminal.lockout_text),
        ] {
            if let Some(text) = text {
                let id = self.push(text);
                out.push_str(&format!("{key} = {id}\n"));
            }
        }
        let texts: Vec<i32> = flat
            .iter()
            .map(|(entry, _)| self.push(&entry.text))
            .collect();
        for ((entry, menu), text) in flat.iter().zip(texts) {
            out.push_str(&format!("\n[[entry]]\nid = \"{}\"\n", entry.id));
            if !menu.is_empty() {
                out.push_str(&format!("menu = \"{menu}\"\n"));
            }
            out.push_str(&format!("text = {text}\n"));
            if let Some(condition) = entry.condition {
                out.push_str(&format!(
                    "condition_gvar = {}\ncondition_min = {}\n",
                    condition.gvar, condition.min
                ));
            }
            match &entry.action {
                ReaderAction::Menu(_) => out.push_str("action = \"menu\"\n"),
                ReaderAction::Page(blocks) => {
                    let first = self.body(&format!("entry {} page", entry.id), blocks)?;
                    out.push_str(&format!("action = \"page\"\npage = {first}\n"));
                }
                ReaderAction::SetGvar { gvar, value } => out.push_str(&format!(
                    "action = \"set_gvar\"\ngvar = {gvar}\nvalue = {value}\n"
                )),
                ReaderAction::Unlock { result } => {
                    out.push_str(&format!("action = \"unlock\"\nresult = {result}\n"))
                }
                ReaderAction::Result(result) => {
                    out.push_str(&format!("action = \"result\"\nresult = {result}\n"))
                }
                ReaderAction::Close => out.push_str("action = \"close\"\n"),
            }
        }
        Ok(())
    }

    /// Depth first: an entry with its menu's id, then its sub-menu.
    fn flatten<'e>(
        &self,
        menu: &'e [ReaderEntry],
        parent: &'e str,
        out: &mut Vec<(&'e ReaderEntry, &'e str)>,
    ) -> Result<(), EmitError> {
        if menu.len() > MAX_MENU_ENTRIES {
            let shown = if parent.is_empty() {
                "the top menu".to_owned()
            } else {
                format!("menu {parent}")
            };
            return self.fail(format!(
                "{shown} has {} entries; a menu holds at most {MAX_MENU_ENTRIES}",
                menu.len()
            ));
        }
        for entry in menu {
            out.push((entry, parent));
            if let ReaderAction::Menu(children) = &entry.action {
                if children.is_empty() {
                    return self.fail(format!("menu {} has no entries", entry.id));
                }
                self.flatten(children, &entry.id, out)?;
            }
        }
        Ok(())
    }
}

/// Reader `id`'s definition and message files, its text under `language`.
/// Refused ([`EmitError::Reader`]): an id that is not 1 to 32 of
/// `[a-z0-9_-]`, and every rule of the module notes and of the engine's
/// definition format (the definition is parsed back by the engine).
pub fn reader_files(id: &str, reader: &Reader, language: &str) -> Result<ReaderFiles, EmitError> {
    let mut builder = Builder {
        id,
        next: FIRST_MESSAGE_ID,
        messages: Vec::new(),
    };
    if !is_reader_id(id) {
        return builder.fail("a reader id is 1 to 32 of a-z, 0-9, `_` and `-`");
    }
    let language = language.to_ascii_lowercase();
    if language.is_empty()
        || !language
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return builder.fail(format!("language {language:?} is not a plain folder name"));
    }
    let file = messages_file(id);
    debug_assert!(is_message_file(&file));
    let (kind, style) = match reader {
        Reader::Document(document) => ("document", document.style),
        Reader::Terminal(terminal) => ("terminal", terminal.style),
    };
    let mut definition = format!(
        "# Reader {id} (SPEC-024a section 2.6).\nkind = \"{kind}\"\nmessages = \"{file}\"\n\
         style = \"{}\"\n",
        style.as_str()
    );
    match reader {
        Reader::Document(document) => builder.document(document, &mut definition)?,
        Reader::Terminal(terminal) => builder.terminal(terminal, &mut definition)?,
    }
    if definition.len() > MAX_READER_BYTES {
        return builder.fail(format!(
            "the definition is {} bytes; the engine reads at most {MAX_READER_BYTES}",
            definition.len()
        ));
    }
    if let Err(error) = ReaderDefinition::parse(&definition) {
        return builder.fail(format!("the engine refuses the definition: {error}"));
    }
    let messages = write_msg(&builder.messages)?;
    Ok(ReaderFiles {
        definition_path: definition_path(id),
        definition,
        messages_path: messages_path(id, &language),
        messages,
    })
}
