//! The engine launch of `test-story` (contracts 13.6): a run directory
//! that mounts the build's layer (a mirror of hard links, so that a build
//! given with `--built` is never written to), a start layer (`ddraw.ini`'s
//! `StartingMap`, as `scripts/play.sh` writes it) and the state probe's
//! layer, then one headless replay of the plan's input log.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use emit::look::{Look, LookReader};

use super::evidence::Played;
use super::plan::{Log, RunPlan, StackLayer};
use super::play::{Engine, Hands};

/// The probe layer's id and its program's file name.
pub const PROBE_ID: &str = "story-probe";
pub const PROBE_FILE: &str = "storyprb.int";
/// The look program's file name (a run with steps played live).
pub const LOOK_FILE: &str = "storylok.int";

/// FNV-1a over bytes (the replay's manifest digest).
pub fn fnv(data: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in data {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// A manifest's top-level `key = "value"`.
fn manifest_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// Whether a manifest turns manifest scripting on (a reader, a hook or a
/// global script row), so that the replay's mod-stack record lists it.
pub fn scripted(manifest: &str) -> bool {
    manifest
        .lines()
        .any(|l| matches!(l.trim(), "[[readers]]" | "[[hooks]]" | "[[global_scripts]]"))
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// Lays out `run` (created or emptied of what this writes): `mods/mojave`
/// mirroring `layer`, `mods/play-start` with `StartingMap`, `mods/story-probe`
/// with the probe program (and the look program, with its bytes and what it
/// was made for: whether it joins the barter price hook and the turn hook), and `load_order.toml`. The scripted
/// layers of the stack, in load order.
pub fn stage(
    run: &Path,
    layer: &Path,
    start_map: &str,
    probe: &[u8],
    look: Option<(&[u8], &emit::look::LookSpec)>,
    simulated_health: bool,
) -> Result<Vec<StackLayer>, String> {
    let mods = run.join("mods");
    std::fs::create_dir_all(&mods).map_err(io(&mods))?;
    let link = mods.join("mojave");
    // The last run's mirror (links only; the build is untouched).
    if let Ok(meta) = link.symlink_metadata() {
        if meta.is_dir() {
            std::fs::remove_dir_all(&link).map_err(io(&link))?;
        } else {
            std::fs::remove_file(&link).map_err(io(&link))?;
        }
    }
    let target = std::path::absolute(layer).map_err(io(layer))?;
    link_dir(&target, &link)?;
    let start = mods.join("play-start");
    std::fs::create_dir_all(&start).map_err(io(&start))?;
    std::fs::write(
        start.join("vault-mod.toml"),
        "name = \"Play start\"\nid = \"play-start\"\napi = 1\nversion = \"1\"\n",
    )
    .map_err(io(&start))?;
    std::fs::write(
        start.join("ddraw.ini"),
        format!("[Misc]\nStartingMap={start_map}\n"),
    )
    .map_err(io(&start))?;
    let probe_dir = mods.join(PROBE_ID);
    let scripts = probe_dir.join("scripts");
    std::fs::create_dir_all(&scripts).map_err(io(&scripts))?;
    std::fs::write(scripts.join(PROBE_FILE), probe).map_err(io(&scripts))?;
    let mut probe_manifest = format!(
        "name = \"test-story state probe\"\nid = \"{PROBE_ID}\"\napi = 1\nversion = \"1\"\n\n\
         [[hooks]]\npoint = \"{}\"\nfile = \"{PROBE_FILE}\"\nprocedure = \"{}\"\n",
        emit::probe::HOOK_POINT,
        emit::probe::PROCEDURE
    );
    probe_manifest.push_str(&format!(
        "\n[[hooks]]\npoint = \"{}\"\nfile = \"{PROBE_FILE}\"\nprocedure = \"{}\"\n",
        emit::probe::DAMAGE_POINT,
        emit::probe::DAMAGE_PROCEDURE
    ));
    // Simulated health: the probe also runs every step, to heal a player a
    // stopped blow left at one hit point, and counts their turns.
    if simulated_health {
        probe_manifest.push_str(&format!(
            "\n[[hooks]]\npoint = \"{}\"\nfile = \"{PROBE_FILE}\"\nprocedure = \"{}\"\n\
             \n[[global_scripts]]\nfile = \"{PROBE_FILE}\"\nrepeat = 1\n",
            emit::probe::TURN_POINT,
            emit::probe::TURN_PROCEDURE
        ));
    }
    let look_path = scripts.join(LOOK_FILE);
    if let Some((bytes, spec)) = look {
        std::fs::write(&look_path, bytes).map_err(io(&look_path))?;
        let mut hook = |point: &str, procedure: &str| {
            probe_manifest.push_str(&format!(
                "\n[[hooks]]\npoint = \"{point}\"\nfile = \"{LOOK_FILE}\"\nprocedure = \
                 \"{procedure}\"\n"
            ));
        };
        hook(emit::probe::HOOK_POINT, emit::look::PROCEDURE);
        hook(emit::look::EXAMINE_POINT, emit::look::EXAMINE_PROCEDURE);
        if spec.barter {
            hook(emit::look::BARTER_POINT, emit::look::BARTER_PROCEDURE);
        }
        if spec.fight {
            hook(emit::look::TURN_POINT, emit::look::TURN_PROCEDURE);
            hook(emit::look::ROLL_POINT, emit::look::ROLL_PROCEDURE);
        }
    } else if look_path.is_file() {
        // An earlier run's.
        std::fs::remove_file(&look_path).map_err(io(&look_path))?;
    }
    std::fs::write(probe_dir.join("vault-mod.toml"), &probe_manifest).map_err(io(&probe_dir))?;
    std::fs::write(
        run.join("load_order.toml"),
        format!("layers = [\"mods/mojave\", \"mods/play-start\", \"mods/{PROBE_ID}\"]\n"),
    )
    .map_err(io(run))?;
    let mut stack = Vec::new();
    let layer_manifest = std::fs::read(target.join("vault-mod.toml")).map_err(io(&target))?;
    let text = String::from_utf8_lossy(&layer_manifest).into_owned();
    if scripted(&text) {
        stack.push(StackLayer {
            id: manifest_value(&text, "id").unwrap_or_else(|| "mojave".to_owned()),
            version: manifest_value(&text, "version").unwrap_or_default(),
            manifest_fnv: fnv(&layer_manifest),
        });
    }
    stack.push(StackLayer {
        id: PROBE_ID.to_owned(),
        version: "1".to_owned(),
        manifest_fnv: fnv(probe_manifest.as_bytes()),
    });
    Ok(stack)
}

/// A mirror of the directory `target` at `link`: every file hard-linked
/// (the engine refuses symbolic links inside a loose mount), copied where
/// a link cannot be made (another file system). The original is never
/// written.
fn link_dir(target: &Path, link: &Path) -> Result<(), String> {
    std::fs::create_dir_all(link).map_err(io(link))?;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(target)
        .map_err(io(target))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let dest = link.join(path.file_name().unwrap_or_default());
        if path.is_dir() {
            link_dir(&path, &dest)?;
        } else if std::fs::hard_link(&path, &dest).is_err() {
            std::fs::copy(&path, &dest).map_err(io(&path))?;
        }
    }
    Ok(())
}

/// What one engine run gave.
#[derive(Debug, Clone)]
pub struct Ran {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub seconds: f64,
}

/// What an engine run is started with.
#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    pub engine: &'a Path,
    /// The Fallout 2 install.
    pub f2: &'a Path,
    /// The run directory ([`stage`]).
    pub run: &'a Path,
    /// Where the final frame goes (PPM).
    pub frame: &'a Path,
    /// The run is stopped after this long.
    pub timeout: Duration,
}

impl Launch<'_> {
    fn out(&self) -> PathBuf {
        self.run.join("engine.out")
    }
    fn err(&self) -> PathBuf {
        self.run.join("engine.err")
    }

    /// Starts the engine on the input log at `log`.
    fn start(&self, log: &Path, stdin: Stdio) -> Result<Child, String> {
        let (out_path, err_path) = (self.out(), self.err());
        let stdout = std::fs::File::create(&out_path).map_err(io(&out_path))?;
        let stderr = std::fs::File::create(&err_path).map_err(io(&err_path))?;
        let absolute = |p: &Path| std::path::absolute(p).map_err(io(p));
        Command::new(absolute(self.engine)?)
            .current_dir(self.run)
            .env("RUST_LOG", "info,vault_debug=debug")
            .args(["--replay-inputs"])
            .arg(log)
            .arg("--replay-frame")
            .arg(absolute(self.frame)?)
            .args([
                "--game",
                "--game-profile",
                "fallout2",
                "--sfall",
                "--preset",
                "enhanced",
            ])
            .arg("--master-dat")
            .arg(self.f2.join("master.dat"))
            .arg("--critter-dat")
            .arg(self.f2.join("critter.dat"))
            .args(["--mod-list", "load_order.toml"])
            .stdin(stdin)
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .map_err(|e| format!("{}: {e}", self.engine.display()))
    }

    /// What the finished run left.
    fn ran(&self, exit_code: Option<i32>, timed_out: bool, started: Instant) -> Ran {
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
        Ran {
            exit_code,
            stdout: read(self.out()),
            stderr: read(self.err()),
            timed_out,
            seconds: started.elapsed().as_secs_f64(),
        }
    }

    /// Replays the finished log at `log`.
    pub fn replay(&self, log: &Path) -> Result<Ran, String> {
        let started = Instant::now();
        let log = std::path::absolute(log).map_err(io(log))?;
        let guard = Guard::new(
            self.start(&log, Stdio::null())?,
            self.timeout,
            self.err(),
            STUCK,
        );
        let (code, timed_out) = guard.wait();
        Ok(self.ran(code, timed_out, started))
    }

    /// Plays a plan with live steps: the engine reads its log from a pipe,
    /// one line at a time, so the planned lines go in up to a live step, that
    /// step is played by what the engine shows ([`Hands`]), and the planned
    /// lines go on after it, numbered and timed anew.
    pub fn play(&self, plan: &RunPlan) -> Result<LiveRun, String> {
        let started = Instant::now();
        let mut child = self.start(Path::new("/dev/stdin"), Stdio::piped())?;
        let stdin = child.stdin.take().ok_or("the engine has no input pipe")?;
        let err_path = self.err();
        let guard = Guard::new(child, self.timeout, err_path.clone(), STUCK);
        let mut pipe = Pipe {
            stdin,
            guard: &guard,
            stderr: std::fs::File::open(&err_path).map_err(io(&err_path))?,
            text: Vec::new(),
            reader: LookReader::default(),
            looks: VecDeque::new(),
            refusals: Vec::new(),
            answers: BTreeMap::new(),
            died: false,
        };
        let mut hands = Hands::new(Log::default(), &mut pipe);
        let mut played = BTreeMap::new();
        let mut renumbered = BTreeMap::new();
        let mut slices = BTreeMap::new();
        let mut live = plan.live.iter().peekable();
        // What the live steps so far took, and the plan's clock.
        let (mut shift, mut planned) = (0, 0);
        // The engine is gone: what is left is only written to the log.
        let mut gone = None;
        for n in 0..=plan.lines.len() {
            while let Some(step) = live.next_if(|s| s.line == n) {
                let outcome = match &gone {
                    None => hands.play(&step.play, step.wait),
                    Some(why) => Err(format!("not played: {why}")),
                };
                played.insert(step.number, Played::from(outcome));
                if matches!(step.play, super::play::Play::Fight { .. }) {
                    slices.insert(step.number, std::mem::take(&mut hands.slices));
                }
                if gone.is_none() {
                    gone = hands.flush().err();
                }
                shift = hands.log.now() - planned;
                // Nothing is left to play: the rest is only written down.
                let failed = played.get(&step.number).filter(|p| !p.ok);
                for end in [super::evidence::DIED, super::play::HUNG] {
                    if failed.is_some_and(|p| p.detail.contains(end)) {
                        gone = Some(end.to_owned());
                    }
                }
            }
            let Some(line) = plan.lines.get(n) else {
                break;
            };
            let made_up = plan.made_up.contains(&n);
            // An attack waits for the hand its live step read.
            let chosen = hands
                .hit_mode
                .and_then(|mode| super::play::with_hit_mode(line, mode));
            let line = match chosen {
                Some(line) => {
                    hands.hit_mode = None;
                    line
                }
                None => super::play::with_hit_mode(line, super::play::PUNCH_MODE)
                    .unwrap_or_else(|| line.clone()),
            };
            let id = if gone.is_none() && super::play::clicks(&line) {
                let id = hands.planned_click(&line, &mut shift);
                match id {
                    Ok(id) => id,
                    Err(why) => {
                        gone = Some(why);
                        hands.log.planned(&line, made_up, shift)?
                    }
                }
            } else {
                hands.log.planned(&line, made_up, shift)?
            };
            planned = hands.log.now() - shift;
            renumbered.insert(n as u64 + 1, id);
            if gone.is_none() && n % 256 == 0 {
                gone = hands.flush().err();
            }
        }
        if gone.is_none() {
            let _ = hands.flush();
        }
        let log = hands.log;
        // The log's end: the engine finishes.
        drop(pipe);
        let (code, timed_out) = guard.wait();
        Ok(LiveRun {
            ran: self.ran(code, timed_out, started),
            elapsed_ms: log.now(),
            lines: log.into_lines(),
            played,
            renumbered,
            slices,
        })
    }
}

/// What a run with live steps gave.
#[derive(Debug, Clone)]
pub struct LiveRun {
    pub ran: Ran,
    /// The whole input log, as the engine got it.
    pub lines: Vec<String>,
    pub elapsed_ms: u64,
    /// Per step number, how the step went.
    pub played: BTreeMap<usize, Played>,
    /// Planned record numbers to those of `lines`.
    pub renumbered: BTreeMap<u64, u64>,
    /// Per step number, the slices of a fight he healed himself in.
    pub slices: BTreeMap<usize, super::play::Slices>,
}

/// What a look gives when the engine has said nothing for [`SILENCE`].
pub(super) const SILENT: &str = "the engine is silent";

/// How long the engine may say nothing to a look before it is asked whether
/// the player lives.
const SILENCE: Duration = Duration::from_secs(5);

/// How long the engine may say nothing before a planned click is taken as
/// answered by nothing.
const ANSWER: Duration = Duration::from_secs(10);

/// How long the engine of a dead player may write nothing before it is
/// stopped: the game is over, and a replay that waits for a map or a screen
/// would stand until its time limit.
const STUCK: Duration = Duration::from_secs(30);

/// What the engine's log has shown of the player's death.
#[derive(Default)]
struct Watch {
    /// Read, not yet a whole line.
    text: Vec<u8>,
    /// A fight line showed the player alive: there is a player to die.
    lived: bool,
    died: bool,
}

impl Watch {
    fn read(&mut self, more: &[u8]) {
        self.text.extend_from_slice(more);
        let Some(end) = self.text.iter().rposition(|b| *b == b'\n') else {
            return;
        };
        let rest = self.text.split_off(end + 1);
        for line in String::from_utf8_lossy(&std::mem::replace(&mut self.text, rest)).lines() {
            match super::evidence::fight_hp(line) {
                Some(hp) if hp > 0 => self.lived = true,
                Some(_) => self.died |= self.lived,
                None => {}
            }
        }
    }
}

/// The engine's process, stopped when its time is up, or when the player is
/// dead and it writes nothing any more.
struct Guard {
    child: Arc<Mutex<Child>>,
    /// Whether the run is over, and whether its time ran out.
    state: Arc<(Mutex<(bool, bool)>, Condvar)>,
    timer: std::thread::JoinHandle<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Guard {
    fn new(child: Child, timeout: Duration, err: PathBuf, stuck: Duration) -> Self {
        let child = Arc::new(Mutex::new(child));
        let state = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let timer = {
            let (child, state) = (Arc::clone(&child), Arc::clone(&state));
            std::thread::spawn(move || {
                let (over, bell) = &*state;
                let started = Instant::now();
                let mut watch = Watch::default();
                let mut log = None;
                let mut quiet_since = Instant::now();
                let mut now = lock(over);
                while !now.0 {
                    let left = timeout.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        now.1 = true;
                        let _ = lock(&child).kill();
                        break;
                    }
                    now = bell
                        .wait_timeout(now, left.min(Duration::from_millis(200)))
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0;
                    let mut more = Vec::new();
                    log = log.or_else(|| std::fs::File::open(&err).ok());
                    if let Some(file) = &mut log {
                        let _ = file.read_to_end(&mut more);
                    }
                    if !more.is_empty() {
                        quiet_since = Instant::now();
                        watch.read(&more);
                    } else if watch.died && quiet_since.elapsed() >= stuck {
                        let _ = lock(&child).kill();
                        break;
                    }
                }
            })
        };
        Self {
            child,
            state,
            timer,
        }
    }
    /// The exit code once the engine has ended.
    fn ended(&self) -> Option<Option<i32>> {
        lock(&self.child)
            .try_wait()
            .ok()
            .flatten()
            .map(|status| status.code())
    }
    /// Waits for the end: the exit code, and whether time ran out.
    fn wait(self) -> (Option<i32>, bool) {
        let code = loop {
            if let Some(code) = self.ended() {
                break code;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let (over, bell) = &*self.state;
        lock(over).0 = true;
        bell.notify_all();
        let _ = self.timer.join();
        (code, lock(over).1)
    }
}

/// The live end of a run: the input log's pipe and the engine's stderr as it
/// grows.
struct Pipe<'a> {
    stdin: ChildStdin,
    guard: &'a Guard,
    stderr: std::fs::File,
    /// Read, not yet a whole line.
    text: Vec<u8>,
    reader: LookReader,
    looks: VecDeque<Look>,
    /// The refusals heard and not asked for, by record number.
    refusals: Vec<(u64, String)>,
    /// The engine's answers to agent actions, by record number.
    answers: BTreeMap<u64, Option<String>>,
    /// A fight line said the player has no hit points left.
    died: bool,
}

impl Pipe<'_> {
    /// Reads what the engine wrote since; whether there was anything.
    fn read(&mut self) -> Result<bool, String> {
        let before = self.text.len();
        self.stderr
            .read_to_end(&mut self.text)
            .map_err(|e| format!("engine.err: {e}"))?;
        if self.text.len() == before {
            return Ok(false);
        }
        let Some(end) = self.text.iter().rposition(|b| *b == b'\n') else {
            return Ok(true);
        };
        let rest = self.text.split_off(end + 1);
        let whole = std::mem::replace(&mut self.text, rest);
        for line in String::from_utf8_lossy(&whole).lines() {
            if line.contains(LOOK_FILE) && line.contains("refused") {
                return Err(format!("the engine refused the look program: {line}"));
            }
            match super::evidence::live_line(line) {
                Some(super::evidence::LiveLine::Probe(text)) => {
                    self.looks.extend(self.reader.line(&text));
                }
                Some(super::evidence::LiveLine::Died) => self.died = true,
                Some(super::evidence::LiveLine::Answered(id, why)) => {
                    if let Some(why) = &why {
                        self.refusals.push((id, why.clone()));
                    }
                    self.answers.insert(id, why);
                }
                None => {}
            }
        }
        Ok(true)
    }
}

impl Engine for Pipe<'_> {
    fn send(&mut self, lines: Vec<String>) -> Result<(), String> {
        if lines.is_empty() {
            return Ok(());
        }
        let mut text = lines.join("\n");
        text.push('\n');
        self.stdin
            .write_all(text.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("the engine stopped reading its input ({e})"))
    }
    fn look(&mut self) -> Result<Look, String> {
        let mut silent_since = Instant::now();
        loop {
            if let Some(look) = self.looks.pop_front() {
                return Ok(look);
            }
            // Asked before the read, so that its last lines are read too.
            let ended = self.guard.ended().is_some();
            let read = self.read()?;
            if self.died {
                return Err(super::evidence::DIED.to_owned());
            }
            if read {
                silent_since = Instant::now();
            } else {
                // A dead player's game answers no key: ask whether he lives.
                if silent_since.elapsed() >= SILENCE {
                    return Err(SILENT.to_owned());
                }
                if ended {
                    return Err("the engine ended".to_owned());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    fn answer(&mut self, id: u64) -> Option<Option<String>> {
        let mut silent_since = Instant::now();
        while silent_since.elapsed() < ANSWER && !self.died {
            if let Some(answer) = self.answers.remove(&id) {
                return Some(answer);
            }
            let ended = self.guard.ended().is_some();
            match self.read() {
                Ok(true) => silent_since = Instant::now(),
                Ok(false) if !ended => std::thread::sleep(Duration::from_millis(1)),
                _ => break,
            }
        }
        self.answers.remove(&id)
    }
    fn refusal(&mut self, since: u64) -> Option<String> {
        let found = self.refusals.drain(..).rfind(|(id, _)| *id >= since);
        found.map(|(_, why)| why)
    }
}

/// A binary PPM (`P6`) as RGBA, or `None` when it does not parse.
pub fn ppm_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while bytes.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while !bytes.get(i)?.is_ascii_whitespace() {
            i += 1;
        }
        fields.push(std::str::from_utf8(&bytes[start..i]).ok()?.to_owned());
    }
    if fields[0] != "P6" || fields[3] != "255" {
        return None;
    }
    let (w, h): (u32, u32) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let data = bytes.get(i + 1..i + 1 + (w * h * 3) as usize)?;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in data.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Some((rgba, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fight(hp: i32) -> String {
        format!(
            "{{\"fields\":{{\"message\":\"fight finished\",\"command_id\":7,\"player_hp\":{hp}}}}}\n"
        )
    }

    /// An engine that writes a death and then nothing is stopped long before
    /// its time is up; one whose player lives, or was never there, is not.
    #[test]
    fn a_dead_players_silent_engine_is_stopped() {
        let dir = std::env::temp_dir().join(format!("story-stuck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        for (name, log, stopped) in [
            ("dead", fight(40) + &fight(0), true),
            ("alive", fight(40), false),
            ("no-player-yet", fight(0), false),
        ] {
            let err = dir.join(name);
            std::fs::write(&err, log).expect("a log");
            let child = Command::new("sleep").arg("2").spawn().expect("a child");
            let started = Instant::now();
            let guard = Guard::new(
                child,
                Duration::from_secs(60),
                err,
                Duration::from_millis(300),
            );
            let (code, timed_out) = guard.wait();
            assert!(!timed_out, "{name}");
            assert_eq!(code.is_none(), stopped, "{name}: {code:?}");
            assert_eq!(
                started.elapsed() < Duration::from_secs(2),
                stopped,
                "{name}"
            );
        }
        std::fs::remove_dir_all(dir).expect("removed");
    }

    #[test]
    fn manifests_are_read_for_the_stack() {
        let m = "name = \"x\"\nid = \"mojave\"\nversion = \"0.1.0\"\n\n[[readers]]\nid = \"a\"\n";
        assert!(scripted(m));
        assert_eq!(manifest_value(m, "version").as_deref(), Some("0.1.0"));
        assert!(!scripted("id = \"x\"\n[[maps]]\n"));
        assert_eq!(fnv(b""), 0xCBF2_9CE4_8422_2325);
    }

    #[test]
    fn a_ppm_reads_back() {
        let mut ppm = b"P6\n2 1\n255\n".to_vec();
        ppm.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        let (rgba, w, h) = ppm_rgba(&ppm).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(ppm_rgba(b"P5\n1 1\n255\n\0").is_none());
    }
}
