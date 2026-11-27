#!/usr/bin/env python3
"""Writes <root>/summary.md of the Target B comparison.

    python3 -I scripts/tb/summarise.py --root out/target-b \
        --engine target/engine-wave2a/target/release/vault-platform [--f2 DIR]

For each variant directory found under --root (in variants.conf order) it
reads only what is there and says so when a part is missing:

  * build: the wall time `scripts/target-b.sh` measured (tb-done), the stages
    of the converter's `timings.txt`, and a failed build's last log line;
  * the FID budget (`## FID budget` of map-report.md, or the older tables:
    the readability comparison's reading, `scripts/ab/collect.py`);
  * backdrop chunk statistics and districts: every `##` section of
    map-report.md whose heading names a backdrop, chunks or districts,
    copied as it stands (the converter writes it once Target B is wired);
  * engine checks (`engine-check/summary.txt`: loads, script refusals, plain
    and chaos autoplay);
  * the frame-time table (`scripts/tb/frame-time.py`);
  * the sheet frames that failed;
  * the `scripts/play.sh` command of each variant.

Nothing in the output names the user's home or the checkout: paths are
written repo-relative or with $HOME. Run with `python3 -I`; standard library
only.
"""

import argparse
import importlib.util
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tbconf  # noqa: E402

PLAY_FLAGS = "--viewport unlocked_widescreen --zoom 0.75 --camera-follow smooth"
SECTION_WORDS = ("backdrop", "chunk", "district", "target b")
DEFAULT_ENGINE = "target/engine-wave2a/target/release/vault-platform"


def load(name, filename, folder):
    spec = importlib.util.spec_from_file_location(name, os.path.join(folder, filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


collect = load("ab_collect", "collect.py", tbconf.AB)
frame_time = load("tb_frame_time", "frame-time.py", HERE)


def scrub(text, root=None, home=None):
    """No absolute path of this checkout or of the home directory in output."""
    root = root or tbconf.ROOT
    home = home if home is not None else os.path.expanduser("~")
    if root:
        text = text.replace(root.rstrip("/") + "/", "").replace(root, ".")
    if home and home != "/":
        text = text.replace(home.rstrip("/") + "/", "$HOME/").replace(home, "$HOME")
    return text


def shown(path, root=None, home=None):
    """A path as written in a command: repo-relative, else $HOME-relative,
    else as given."""
    root = root or tbconf.ROOT
    home = home if home is not None else os.path.expanduser("~")
    path = os.path.abspath(path) if not path.startswith(("$", "<")) else path
    if path.startswith(root.rstrip("/") + "/"):
        return os.path.relpath(path, root)
    return scrub(path, root, home)


def sections_named(report, words):
    """[(heading, body)] for every `##` or `###` section whose heading holds
    one of `words` (case-insensitive), bodies cut to 80 lines."""
    out = []
    lines = report.splitlines()
    for i, line in enumerate(lines):
        if not line.startswith("#"):
            continue
        heading = line.lstrip("#").strip()
        if not any(w in heading.lower() for w in words):
            continue
        level = len(line) - len(line.lstrip("#"))
        body = []
        for later in lines[i + 1:]:
            if later.startswith("#") and len(later) - len(later.lstrip("#")) <= level:
                break
            body.append(later)
        while body and not body[0].strip():
            body.pop(0)
        while body and not body[-1].strip():
            body.pop()
        if len(body) > 80:
            body = body[:80] + ["... (%d more lines in map-report.md)" % (len(body) - 80)]
        out.append((heading, "\n".join(body)))
    return out


def read_text(path):
    return collect.read(path)


def done_value(folder, key):
    text = read_text(os.path.join(folder, "tb-done")) or read_text(os.path.join(folder, "tb-built")) or ""
    match = re.search(r"^%s=(.*)$" % re.escape(key), text, re.M)
    return match.group(1).strip() if match else None


def failure_line(folder):
    failed = read_text(os.path.join(folder, "tb-failed"))
    if failed is None:
        return None
    lines = [l for l in failed.splitlines() if l.strip()]
    return lines[-1] if lines else "failed"


def build(conf, root, engine, f2, play_f2, repo=None, home=None):
    found = []
    for variant in conf.variants:
        folder = os.path.join(root, variant["name"])
        if os.path.isdir(folder):
            found.append((variant, folder))
    out = ["# Target B comparison: summary", ""]
    out.append("Variants found: %s." % (", ".join(v["name"] for v, _ in found) or "none"))
    out.append("")
    missing = [v["name"] for v in conf.variants if v["name"] not in [f[0]["name"] for f in found]]
    if missing:
        out.append("Not built (no directory): %s." % ", ".join(missing))
        out.append("")

    out.append("## Variants")
    out.append("")
    out.append("| variant | target | layer file | build |")
    out.append("|---|---|---|---|")
    for variant, folder in found:
        failed = failure_line(folder)
        state = "FAILED: " + failed if failed else ("built" if done_value(folder, "wall_s") else "not built")
        out.append("| %s | %s | `%s` | %s |" % (
            variant["name"], "A (tiles)" if variant["target"] == "a" else "B (backdrop)", variant["layer"], state))
    out.append("")

    out.append("## Build timings")
    out.append("")
    out.append("Warm caches: the extract, sprite and critter stages reuse the Target A base's cache (`out/fix3/...`); the map stage is rebuilt for every variant (its key files are dropped from the copy), so the times compare. Wall time is what `scripts/target-b.sh` measured around `mojave-convert all`; the stages are the converter's own `timings.txt`.")
    out.append("")
    stage_names = []
    per = {}
    for variant, folder in found:
        stages = collect.timings_of(read_text(os.path.join(folder, "timings.txt")))
        per[variant["name"]] = (done_value(folder, "wall_s") or "-", dict(stages))
        for name, _ in stages:
            if name not in stage_names and name != "total":
                stage_names.append(name)
    out.append("| variant | wall (s) | converter total (s) | " + " | ".join(stage_names) + " |")
    out.append("|---|---:|---:|" + "---:|" * len(stage_names))
    for variant, _ in found:
        wall, stages = per[variant["name"]]
        out.append("| %s | %s | %s | %s |" % (
            variant["name"], wall, stages.get("total", "-"),
            " | ".join(str(stages.get(n, "-")) for n in stage_names)))
    out.append("")

    out.append("## FID budget")
    out.append("")
    out.append("Entries used against the format's 4,096. Under Target B the tiles column is expected to drop to what the lower-level context and the placeholder art need, and walls and scenery to the interactive objects.")
    out.append("")
    for variant, folder in found:
        report = read_text(os.path.join(folder, "map-report.md"))
        out.append("### %s" % variant["name"])
        out.append("")
        if report is None:
            out.append("No map-report.md.")
            out.append("")
            continue
        rows, note = collect.budget_rows(report)
        out.append("Read from %s." % note)
        out.append("")
        if rows:
            out.append("| map, elevation | tiles | walls | scenery |")
            out.append("|---|---:|---:|---:|")
            for label, tiles, walls, scenery in rows:
                out.append("| %s | %s | %s | %s |" % (
                    label, collect.fmt(tiles), collect.fmt(walls), collect.fmt(scenery)))
            out.append("")
        lists = collect.list_rows(report)
        if lists:
            out.append("List totals (entries in the shipped lists, of the list's cap): " + "; ".join(
                "%s %s / %s" % (n, format(u, ","), format(c, ",")) for n, u, c in lists) + ".")
            out.append("")

    out.append("## Backdrop chunks and districts")
    out.append("")
    out.append("The sections of `map-report.md` whose heading names a backdrop, its chunks or districts, as the converter wrote them.")
    out.append("")
    for variant, folder in found:
        report = read_text(os.path.join(folder, "map-report.md"))
        out.append("### %s" % variant["name"])
        out.append("")
        if report is None:
            out.append("No map-report.md.")
            out.append("")
            continue
        sections = sections_named(report, SECTION_WORDS)
        if not sections:
            out.append("No backdrop or district section in map-report.md" + (
                " (Target A has none)." if variant["target"] == "a" else
                " (the converter writes it once Target B is wired into the pipeline)."))
            out.append("")
            continue
        for heading, body in sections:
            out.append("#### %s" % heading)
            out.append("")
            out.append(body)
            out.append("")

    out.append("## Engine checks")
    out.append("")
    out.append("`scripts/layer-check.sh`: every map loads headless, every elevation is walked, a 2,000-tick autoplay and a `--chaos-doors-c4` autoplay run from the start map.")
    out.append("")
    out.append("| variant | maps loaded clean (exit 0, 0 script refusals) | bot run results |")
    out.append("|---|---|---|")
    details = []
    for variant, folder in found:
        text = read_text(os.path.join(folder, "engine-check", "summary.txt"))
        if text is None:
            out.append("| %s | not run | not run |" % variant["name"])
            continue
        loads, runs = collect.checks_of(text)
        good = [l for l in loads if l[1] == 0 and l[3] == 0]
        bad = [l[0] for l in loads if not (l[1] == 0 and l[3] == 0)]
        load_text = "%d of %d" % (len(good), len(loads))
        if bad:
            load_text += " (not clean: %s)" % ", ".join(bad)
        run_text = "; ".join("%s: exit %d, result %s" % (r["name"], r["exit"], r["result"]) for r in runs) or "no run found"
        out.append("| %s | %s | %s |" % (variant["name"], load_text, run_text))
        for r in runs:
            details.append("- %s, %s: %s; %s" % (variant["name"], r["name"], r["ticks"] or "no tick line", r["bot"] or "no bot line"))
    out.append("")
    if details:
        out.extend(details)
        out.append("")

    out.append("## Frame time and refresh")
    out.append("")
    out.extend(frame_time.explain())
    out.append("")
    results = frame_time.load_results(root, conf)
    if results:
        out.extend(frame_time.table_rows(results))
    else:
        out.append("No frame-time results (`tb-frame-time.json`): the check was not run, or no variant got far enough.")
    out.append("")

    out.append("## Sheet frames")
    out.append("")
    for variant, folder in found:
        text = read_text(os.path.join(folder, "ab-shots", "shots.json"))
        if text is None:
            out.append("- %s: no frames taken." % variant["name"])
            continue
        try:
            shots = json.loads(text)
        except ValueError:
            out.append("- %s: shots.json unreadable." % variant["name"])
            continue
        bad = ["%s (%s)" % (s["id"], s["error"]) for s in shots if not s["file"]]
        out.append("- %s: %d of %d frames%s" % (
            variant["name"], len(shots) - len(bad), len(shots), "; missing: " + "; ".join(bad) if bad else "."))
    out.append("")
    sheets = [g for g in conf.groups if os.path.isfile(os.path.join(root, "target-b-%s.png" % g))]
    if sheets:
        out.append("Side-by-side sheets: " + ", ".join("`target-b-%s.png`" % g for g in sheets) + " (columns: the variants of the group, rows: the viewpoints; rows marked `[fade check]` put the player behind a tall wall or shelf).")
        out.append("")

    out.append("## Play commands")
    out.append("")
    out.append("The Wave 2A engine draws the backdrops (an older engine draws the maps without them). `scripts/play.sh` takes the engine, the Fallout 2 directory, the output directory and the start map, then passes the rest to the engine. Add `--render-path instanced` to draw the world canvas on the GPU (it falls back to the CPU path by itself, and logs why).")
    out.append("")
    out.append("```sh")
    for variant, folder in found:
        if variant["target"] != "b":
            continue
        start = collect.start_map(folder) or "<start map>"
        out.append('scripts/play.sh %s %s %s %s %s' % (
            shown(engine, repo, home), play_f2, shown(folder, repo, home), start, PLAY_FLAGS))
    out.append("```")
    out.append("")
    out.append("Target A, for comparison, with the same engine:")
    out.append("")
    out.append("```sh")
    for variant, folder in found:
        if variant["target"] != "a":
            continue
        start = collect.start_map(folder) or "<start map>"
        out.append('scripts/play.sh %s %s %s %s %s' % (
            shown(engine, repo, home), play_f2, shown(folder, repo, home), start, PLAY_FLAGS))
    out.append("```")
    out.append("")
    return scrub("\n".join(out), repo, home)


def main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--conf", default=tbconf.DEFAULT_CONF)
    parser.add_argument("--root", required=True)
    parser.add_argument("--engine", default=DEFAULT_ENGINE)
    parser.add_argument("--f2", default="", help="shown as $F2_DIR unless under $HOME")
    parser.add_argument("--output")
    args = parser.parse_args(argv[1:])
    conf = tbconf.parse(args.conf)
    play_f2 = '"$F2_DIR"'
    if args.f2:
        home = os.path.expanduser("~")
        if os.path.abspath(args.f2).startswith(home.rstrip("/") + "/"):
            play_f2 = '"%s"' % scrub(os.path.abspath(args.f2))
    text = build(conf, os.path.abspath(args.root), args.engine, args.f2, play_f2)
    path = args.output or os.path.join(args.root, "summary.md")
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)
    print("summarise: %s" % path)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
