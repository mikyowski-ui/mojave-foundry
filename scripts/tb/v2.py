#!/usr/bin/env python3
"""The second Target B pass's QA tooling (Python 3 standard library only).

Run with `python3 -I`; `scripts/target-b.sh --v2` calls these in order.

    v2.py provenance --out FILE [--converter FILE]
        the commit, whether the tracked tree is clean, and whether the
        converter binary is older than the commit (a stale binary), written
        as JSON (summarise_v2 reads it back)
    v2.py scenarios --root DIR [--only VARIANT]... [--converter F] [--engine F]
        every scripts/tb/scenarios/*.json through scripts/tb/interact.py on
        the build its "variant" names (<root>/<variant>); the log, the
        engine's stderr and a frame per step go to
        <root>/<variant>/tb-interact/<scenario>/, the per-step PASS/FAIL to
        <root>/tb-interact.json
    v2.py shots --root DIR --before-root DIR [--only VARIANT]...
        one frame per `shot` of the v2 conf and column (before: <before-root>,
        after: <root>), taken by the interaction harness (a debug teleport,
        the Home key, a pause), into <root>/sheet-frames/
    v2.py sheets --root DIR
        the sheets of the v2 conf from those frames (`mojave-convert
        contact`), a labelled grey cell where a column has no frame

The v2 conf is scripts/tb/variants-v2.conf (--conf FILE).
"""

import argparse
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tbconf  # noqa: E402  (also puts scripts/ab on the path)
import abconf  # noqa: E402

ROOT = tbconf.ROOT
V2_CONF = os.path.join(HERE, "variants-v2.conf")
SCENARIOS = os.path.join(HERE, "scenarios")
DEFAULT_ENGINE = "target/engine-wave2a5/target/release/vault-platform"
COLUMNS = ("before", "after")


def absolute(path, base=ROOT):
    return path if os.path.isabs(path) else os.path.join(base, path)


def gate_env():
    env = {}
    path = os.path.join(ROOT, "gate.env")
    if os.path.exists(path):
        with open(path, encoding="utf-8") as handle:
            for line in handle:
                if "=" in line and not line.lstrip().startswith("#"):
                    key, value = line.rstrip("\n").split("=", 1)
                    env[key.strip()] = value.strip().strip('"')
    return env


def tools(args):
    """(converter, engine, f2) from the options, the environment, gate.env."""
    env = gate_env()

    def pick(option, key, default):
        value = option or os.environ.get(key) or env.get(key) or default
        return absolute(value) if value else value

    return (
        pick(getattr(args, "converter", None), "AB_BIN", "target/debug/mojave-convert"),
        pick(getattr(args, "engine", None), "TB_ENGINE", DEFAULT_ENGINE),
        pick(None, "F2_DIR", ""),
    )


# ------------------------------------------------------------- provenance


def git(repo, *words):
    done = subprocess.run(["git"] + list(words), cwd=repo, capture_output=True, text=True)
    return done.stdout.rstrip("\n") if done.returncode == 0 else None


def provenance(repo, converter):
    """What the build was made from. `tree_clean` looks at tracked files
    only; `stale` is true when the converter binary is older than the commit
    (it cannot have been built from it) or missing."""
    commit = git(repo, "rev-parse", "HEAD")
    status = git(repo, "status", "--porcelain", "--untracked-files=no")
    stamp = git(repo, "show", "-s", "--format=%ct", "HEAD")
    commit_time = int(stamp) if stamp and stamp.isdigit() else None
    built = None
    if converter and os.path.isfile(converter):
        built = int(os.stat(converter).st_mtime)
    dirty = [line[3:] for line in (status or "").splitlines()]
    return {
        "commit": commit,
        "commit_time": commit_time,
        "tree_clean": status == "" if status is not None else None,
        "dirty": dirty,
        "converter": os.path.relpath(converter, repo) if converter and converter.startswith(repo) else
        (os.path.basename(converter) if converter else None),
        "converter_built": built,
        "stale": built is None or (commit_time is not None and built < commit_time),
    }


def describe_time(seconds):
    if seconds is None:
        return "unknown"
    import datetime

    return datetime.datetime.fromtimestamp(seconds, datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")


def provenance_line(data):
    """The summary's one line (and, after it, what is wrong)."""
    if not data or not data.get("commit"):
        return "Built from commit unknown (not a git checkout), tree clean: unknown."
    clean = {True: "yes", False: "no", None: "unknown"}[data["tree_clean"]]
    text = "Built from commit %s, tree clean: %s." % (data["commit"], clean)
    notes = []
    if data["tree_clean"] is False:
        names = data["dirty"]
        notes.append("tracked files modified: %s%s" % (", ".join(names[:12]), " ..." if len(names) > 12 else ""))
    binary = data.get("converter") or "the converter"
    if data.get("converter_built") is None:
        notes.append("STALE BINARY: %s is missing, so the build cannot be tied to this commit" % binary)
    else:
        relation = "older than" if data["stale"] else "not older than"
        notes.append("converter binary %s built %s, %s the commit (%s)%s" % (
            binary, describe_time(data["converter_built"]), relation, describe_time(data["commit_time"]),
            ": STALE BINARY, rebuild it" if data["stale"] else ""))
    return text + " " + "; ".join(notes) + "."


# -------------------------------------------------------------- scenarios

STEP = re.compile(r"^(PASS|FAIL|DONE)\s+(\d+) (.*?): ?(.*)$")
TOTAL = re.compile(r"^(\S+): (PASS|FAIL) \((\d+) failed\)")


def parse_interact(text, labels=()):
    """The steps and the verdict of one `interact.py` run's output. A step's
    line is `VERDICT NN label: detail`; the label may hold a colon itself, so
    the scenario's own step names (`labels`) are tried first."""
    steps, verdict, failed = [], None, None
    for line in text.splitlines():
        match = STEP.match(line)
        if match:
            number, rest = int(match.group(2)), line.split(None, 2)[2] if len(line.split(None, 2)) > 2 else ""
            label, detail = match.group(3), match.group(4)
            known = [l for l in labels if rest.startswith(l + ":") or rest == l]
            if known:
                label = max(known, key=len)
                detail = rest[len(label) + 1:].strip()
            steps.append({"verdict": match.group(1), "n": number, "label": label, "detail": detail})
            continue
        match = TOTAL.match(line)
        if match:
            verdict, failed = match.group(2), int(match.group(3))
    return {"steps": steps, "verdict": verdict, "failed": failed}


def scenario_files(folder=SCENARIOS):
    return sorted(os.path.join(folder, n) for n in os.listdir(folder) if n.endswith(".json"))


def run_scenarios(root, only, converter, engine, files=None, runner=None, timeout=3600):
    """Runs the scenarios; returns the results (also written to
    <root>/tb-interact.json). `runner(command) -> (exit, output)` is a test
    seam."""
    results = []
    for path in files if files is not None else scenario_files():
        name = os.path.splitext(os.path.basename(path))[0]
        with open(path, encoding="utf-8") as handle:
            spec = json.load(handle)
        variant = spec.get("variant")
        entry = {"scenario": name, "variant": variant, "map": spec.get("map"), "exit": None,
                 "verdict": "SKIPPED", "failed": None, "steps": [], "note": ""}
        results.append(entry)
        if not variant:
            entry["note"] = "the scenario names no variant"
            continue
        if only and variant not in only:
            entry["note"] = "variant %s not selected" % variant
            continue
        layer = os.path.join(root, variant)
        if not os.path.isfile(os.path.join(layer, "map-placements.json")):
            entry["note"] = "%s is not built under %s" % (variant, os.path.basename(root.rstrip("/")))
            continue
        out = os.path.join(layer, "tb-interact", name)
        shutil.rmtree(out, ignore_errors=True)
        os.makedirs(out)
        command = [sys.executable, "-I", os.path.join(HERE, "interact.py"), path, "--layer", layer,
                   "--out", out, "--converter", converter, "--engine", engine]
        if runner:
            code, text = runner(command)
        else:
            try:
                done = subprocess.run(command, capture_output=True, text=True, timeout=timeout)
                code, text = done.returncode, done.stdout + (("\n" + done.stderr) if done.returncode else "")
            except subprocess.TimeoutExpired:
                code, text = 124, "timed out\n"
        with open(os.path.join(layer, "tb-interact", name + ".log"), "w", encoding="utf-8") as handle:
            handle.write(text)
        parsed = parse_interact(text, [st.get("name") or st["do"] for st in spec.get("steps", [])])
        entry.update(parsed)
        entry["exit"] = code
        if parsed["verdict"] is None:
            entry["verdict"] = "FAIL"
            entry["note"] = "no verdict line (exit %d): see tb-interact/%s.log" % (code, name)
        else:
            entry["verdict"] = parsed["verdict"]
        if code != 0 and entry["verdict"] == "PASS":
            entry["verdict"] = "FAIL"
    path = os.path.join(root, "tb-interact.json")
    existing = []
    if os.path.isfile(path):
        try:
            with open(path, encoding="utf-8") as handle:
                existing = json.load(handle)
        except ValueError:
            existing = []
    # A scenario skipped this time keeps its earlier result (one run per
    # variant: the other variant's results are already there).
    by_name = {r["scenario"]: r for r in existing}
    for r in results:
        old = by_name.get(r["scenario"])
        if r["verdict"] != "SKIPPED" or old is None or old["verdict"] == "SKIPPED":
            by_name[r["scenario"]] = r
    merged = list(by_name.values())
    merged.sort(key=lambda r: r["scenario"])
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(merged, handle, indent=1)
        handle.write("\n")
    return merged


# ------------------------------------------------------------------ shots


def shot_scenario(shot, prelude):
    """The scenario of one shot: the prelude's steps, then the teleport."""
    step = {"name": "stand for the frame", "do": "recentre", "wait": 90}
    if shot["near"]:
        step["near"] = shot["near"]
        step["prefer"] = shot["prefer"]
    else:
        step["hex"] = shot["hex"]
    return {
        "map": shot["map"],
        "elevation": shot["elev"],
        "settle": 0,
        "pause_at_start": True,
        "steps": list(prelude) + [step],
    }


def placed_here(layer, shot):
    """None when the shot can be taken in this build, else why not."""
    index = os.path.join(layer, "map-placements.json")
    if not os.path.isfile(index):
        return "not built"
    if not shot["needs"]:
        return None
    try:
        placements = abconf.load_placements(layer)
    except (OSError, ValueError, abconf.ConfError):
        return "no readable map-placements.json"
    stem = shot["map"][:-4] if shot["map"].endswith(".map") else shot["map"]
    if abconf.find_reference(placements, stem, shot["elev"], shot["needs"]):
        return None
    return "%s not placed in this build" % shot["needs"].split("|")[0]


def newest_frame(folder):
    """The last step's frame: the highest-numbered NN-*.png."""
    names = sorted(n for n in os.listdir(folder) if re.match(r"^\d\d-.*\.png$", n) and not n.startswith("00-"))
    return os.path.join(folder, names[-1]) if names else None


def take_shot(shot, layer, destination, converter, engine, work, runner=None, timeout=900):
    """Takes one frame into `destination`. Returns None, or the reason there
    is none."""
    reason = placed_here(layer, shot)
    if reason:
        return reason
    prelude = []
    if shot["prelude"]:
        with open(absolute(shot["prelude"]), encoding="utf-8") as handle:
            prelude = json.load(handle)
    spec = shot_scenario(shot, prelude)
    os.makedirs(work, exist_ok=True)
    scenario = os.path.join(work, "scenario.json")
    with open(scenario, "w", encoding="utf-8") as handle:
        json.dump(spec, handle)
    out = os.path.join(work, "out")
    shutil.rmtree(out, ignore_errors=True)
    command = [sys.executable, "-I", os.path.join(HERE, "interact.py"), scenario, "--layer", layer,
               "--out", out, "--converter", converter, "--engine", engine, "--final-only"]
    if runner:
        code, text = runner(command)
    else:
        try:
            done = subprocess.run(command, capture_output=True, text=True, timeout=timeout)
            code, text = done.returncode, done.stdout + done.stderr
        except subprocess.TimeoutExpired:
            return "timed out"
    frame = newest_frame(out) if os.path.isdir(out) else None
    if code != 0 or frame is None:
        last = [l for l in text.splitlines() if l.startswith(("FAIL", "error"))]
        return ("could not stand there: " + last[-1][:150]) if last else "no frame (exit %d)" % code
    os.makedirs(os.path.dirname(destination), exist_ok=True)
    shutil.copyfile(frame, destination)
    return None


def run_shots(conf, root, before_root, only, converter, engine, runner=None):
    """Every shot of the conf in both columns; JSON of what exists."""
    frames = os.path.join(root, "sheet-frames")
    results = []
    columns_of = {x["name"]: x.get("columns", COLUMNS) for x in conf.sheets}
    scratch = tempfile.mkdtemp(prefix="tb-shot-", dir=os.environ.get("TMPDIR") or None)
    try:
        for shot in conf.shots:
            if only and shot["variant"] not in only:
                continue
            for column, base in (("before", before_root), ("after", root)):
                if column not in columns_of.get(shot["sheet"], COLUMNS):
                    continue
                destination = os.path.join(frames, shot["sheet"], "%s-%s.png" % (shot["id"], column))
                if os.path.exists(destination):
                    os.remove(destination)
                layer = os.path.join(base, shot["variant"])
                work = os.path.join(scratch, "%s-%s-%s" % (shot["sheet"], shot["id"], column))
                error = take_shot(shot, layer, destination, converter, engine, work, runner)
                results.append({"sheet": shot["sheet"], "id": shot["id"], "column": column,
                                "file": None if error else os.path.relpath(destination, root),
                                "error": error})
                print("shots: %s %s %s: %s" % (shot["sheet"], shot["id"], column, error or "frame"))
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    os.makedirs(frames, exist_ok=True)
    path = os.path.join(frames, "shots.json")
    kept = []
    if os.path.isfile(path):
        # `--only`: the other variants' earlier results stay.
        try:
            with open(path, encoding="utf-8") as handle:
                kept = [r for r in json.load(handle)
                        if (r["sheet"], r["id"], r["column"]) not in {(n["sheet"], n["id"], n["column"]) for n in results}]
        except (ValueError, KeyError):
            kept = []
    results = kept + results
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(results, handle, indent=1)
        handle.write("\n")
    return results


# ----------------------------------------------------------------- sheets


def grey_png(path, width=640, height=480):
    raw = (b"\x00" + bytes([60, 60, 60]) * width) * height

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    with open(path, "wb") as handle:
        handle.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def contact_arguments(conf, sheet, root, results):
    """(title, [LABEL=PATH, ...]) of one sheet, rows in conf order, the two
    columns before and after; a missing frame is a grey cell whose label says
    why."""
    by = {(r["sheet"], r["id"], r["column"]): r for r in results}
    scratch = os.path.join(root, "sheet-frames", sheet["name"])
    os.makedirs(scratch, exist_ok=True)
    grey = os.path.join(scratch, "empty.png")
    grey_png(grey)
    pictures = []
    for shot in conf.shots:
        if shot["sheet"] != sheet["name"]:
            continue
        for column in sheet.get("columns", COLUMNS):
            found = by.get((sheet["name"], shot["id"], column))
            label = "%s | %s" % (column, shot["label"]) if len(sheet.get("columns", COLUMNS)) > 1 else shot["label"]
            if found and found["file"] and os.path.isfile(os.path.join(root, found["file"])):
                path = os.path.join(root, found["file"])
            else:
                # The reason is in shots.json and the summary: a long label
                # would widen the column and shrink every frame.
                why = found["error"] if found and found["error"] else ""
                short = "not placed" if "not placed" in why else "no frame"
                path, label = grey, "%s (%s)" % (label, short)
            pictures.append("%s=%s" % (label.replace("=", ":"), path))
    return sheet["title"], pictures


def run_sheets(conf, root, converter, runner=None):
    path = os.path.join(root, "sheet-frames", "shots.json")
    results = []
    if os.path.isfile(path):
        with open(path, encoding="utf-8") as handle:
            results = json.load(handle)
    code = 0
    for sheet in conf.sheets:
        title, pictures = contact_arguments(conf, sheet, root, results)
        if not pictures:
            continue
        output = os.path.join(root, sheet["file"])
        width = len(sheet.get("columns", COLUMNS))
        command = [converter, "contact", "--out", output, "--title", title, "--columns", str(width),
                   "--cell", "640x480"] + pictures
        done = runner(command)[0] if runner else subprocess.call(command)
        print("sheets: %s (%d rows x %d columns, exit %d)" % (sheet["file"], len(pictures) // width, width, done))
        code = code or done
    return code


# ------------------------------------------------------------------- main


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("provenance", "scenarios", "shots", "sheets"))
    parser.add_argument("--conf", default=V2_CONF)
    parser.add_argument("--root", help="the v2 output root")
    parser.add_argument("--before-root", help="the previous pass's output root")
    parser.add_argument("--only", action="append", default=[])
    parser.add_argument("--converter")
    parser.add_argument("--engine")
    parser.add_argument("--out")
    args = parser.parse_args(argv[1:])
    converter, engine, _ = tools(args)
    if args.command == "provenance":
        if not args.out:
            parser.error("provenance needs --out")
        data = provenance(ROOT, converter)
        with open(absolute(args.out), "w", encoding="utf-8") as handle:
            json.dump(data, handle, indent=1)
            handle.write("\n")
        print("provenance: " + provenance_line(data))
        return 0
    if not args.root:
        parser.error("%s needs --root" % args.command)
    root = absolute(args.root)
    if args.command == "scenarios":
        results = run_scenarios(root, args.only, converter, engine)
        for r in results:
            print("scenario %s: %s%s" % (r["scenario"], r["verdict"], " (%s)" % r["note"] if r["note"] else ""))
        return 1 if any(r["verdict"] == "FAIL" for r in results) else 0
    conf = tbconf.parse(absolute(args.conf))
    if args.command == "shots":
        before = absolute(args.before_root or "out/target-b")
        run_shots(conf, root, before, args.only, converter, engine)
        return 0
    return run_sheets(conf, root, converter)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
