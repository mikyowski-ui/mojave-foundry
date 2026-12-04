//! The engine launch of `test-story` (contracts 13.6): a run directory
//! that mounts the build's layer (a mirror of hard links, so that a build
//! given with `--built` is never written to), a start layer (`ddraw.ini`'s
//! `StartingMap`, as `scripts/play.sh` writes it) and the state probe's
//! layer, then one headless replay of the plan's input log.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::plan::StackLayer;

/// The probe layer's id and its program's file name.
pub const PROBE_ID: &str = "story-probe";
pub const PROBE_FILE: &str = "storyprb.int";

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
/// with the probe program, and `load_order.toml`. The scripted layers of
/// the stack, in load order.
pub fn stage(
    run: &Path,
    layer: &Path,
    start_map: &str,
    probe: &[u8],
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
    let probe_manifest = format!(
        "name = \"test-story state probe\"\nid = \"{PROBE_ID}\"\napi = 1\nversion = \"1\"\n\n\
         [[hooks]]\npoint = \"{}\"\nfile = \"{PROBE_FILE}\"\nprocedure = \"{}\"\n",
        emit::probe::HOOK_POINT,
        emit::probe::PROCEDURE
    );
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

/// Replays `log` in `run` with `engine` over the Fallout 2 install `f2`,
/// writing the final frame to `frame` (PPM); stopped after `timeout`.
pub fn replay(
    engine: &Path,
    f2: &Path,
    run: &Path,
    log: &Path,
    frame: &Path,
    timeout: Duration,
) -> Result<Ran, String> {
    let started = Instant::now();
    let out_path = run.join("engine.out");
    let err_path = run.join("engine.err");
    let stdout = std::fs::File::create(&out_path).map_err(io(&out_path))?;
    let stderr = std::fs::File::create(&err_path).map_err(io(&err_path))?;
    let absolute = |p: &Path| std::path::absolute(p).map_err(io(p));
    let mut child = Command::new(absolute(engine)?)
        .current_dir(run)
        .env("RUST_LOG", "info,vault_debug=debug")
        .args(["--replay-inputs"])
        .arg(absolute(log)?)
        .arg("--replay-frame")
        .arg(absolute(frame)?)
        .args([
            "--game",
            "--game-profile",
            "fallout2",
            "--sfall",
            "--preset",
            "enhanced",
        ])
        .arg("--master-dat")
        .arg(f2.join("master.dat"))
        .arg("--critter-dat")
        .arg(f2.join("critter.dat"))
        .args(["--mod-list", "load_order.toml"])
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .map_err(|e| format!("{}: {e}", engine.display()))?;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break Some(status),
            None if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let read = |p: &PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    Ok(Ran {
        exit_code: status.and_then(|s| s.code()),
        stdout: read(&out_path),
        stderr: read(&err_path),
        timed_out,
        seconds: started.elapsed().as_secs_f64(),
    })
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
