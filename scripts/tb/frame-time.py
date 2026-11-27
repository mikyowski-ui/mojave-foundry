#!/usr/bin/env python3
"""Frame-time and refresh check of one Target B variant, headless.

    python3 -I scripts/tb/frame-time.py run --variant NAME --dir OUT_DIR \
        --converter mojave-convert --engine vault-platform --f2 FALLOUT2_DIR
    python3 -I scripts/tb/frame-time.py table --root out/target-b

WHAT THE ENGINE EXPOSES (vault-engine at the Wave 2A pin, read from its
`docs/REFERENCE.md`, `shell/cli.rs` and `vault-render/src/map/instanced.rs`)

  * `--replay-inputs LOG` replays a recorded input log with no window and no
    audio, ticking at the logged times, and prints one JSON line:
    `{"commands", "elapsed_ms", "state_sha256"}`. `elapsed_ms` is the
    SIMULATED clock of the log, not wall time. The frame is composed on every
    tick that changes the picture (as the desktop redraws); `--replay-frame`
    writes the final one. There is NO per-frame timing, and no timing line,
    in a replay.
  * `--render-path reference|instanced` chooses the world canvas's renderer
    (SPEC-022): the CPU reference compositor, or GPU-instanced batches that
    fall back to the reference "for any refresh they cannot draw exactly (or
    for the whole run without a GPU)". A replay honours the flag and prints
    the same digest on both paths.
  * The only observation of a fallback is a WARN line on stderr (structured
    JSON, `RUST_LOG`, default `info`): "instanced path refused a refresh;
    drawn by the reference path" with a `cause` field, once per cause per
    session (causes include "atlas full", "texture limit", "no device",
    "device lost", "unexpressible draw"). The F9 overlay's Renderer page
    counts refreshes and fallbacks per cause, but only in an interactive
    session. Backdrop trouble is one more WARN family: "map backdrop
    refused; drawing without it", "map backdrop chunk unusable; the
    elevation draws without its backdrop".

WHAT THIS MEASURES

  The converter's `walkthrough` writes the full replay log of a scripted
  walk (entry, then through the references of `variants.conf`'s `walk` line,
  the player routed by the engine's bot, the camera following). This script
  replays that log cut after 1/N, 2/N, ..., N/N of its ticks, one engine
  process per cut, on each render path, REPS times, and takes the least wall
  time of the repetitions. The wall time of a process includes starting the
  engine, opening the archives, loading the layer and the map (the fixed
  part) and then ticking and composing frames. A least-squares line through
  (ticks, wall) gives:

      ms per tick   the slope: wall milliseconds per replayed 16 ms tick,
                    simulation AND frame composition together. During a
                    walk nearly every tick changes the picture, so this is
                    a close upper bound of one frame's cost. It is NOT a
                    refresh time and not a GPU time: the engine reports
                    none.
      load (s)      the intercept: the fixed cost of the process.

  Frames are composed by the engine's own path; for `instanced` the GPU is
  used when an adapter exists, else the whole run falls back (cause "no
  device"), which the table says in its `GPU` column.

  Beside it, the state digest of each path at the last cut must agree (the
  engine promises the same pixels), and every stderr line is classified:
  fallbacks by cause, atlas overflow ("atlas full"), backdrop diagnostics.

Run with `python3 -I`. Standard library only.
"""

import argparse
import collections
import glob
import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tbconf  # noqa: E402  (also puts scripts/ab on the path)
import abconf  # noqa: E402

RESULT_FILE = "tb-frame-time.json"
WALK_NAME = "ft-walk"
PATHS = ("reference", "instanced")
ENGINE_BUDGET_MS = 16.0  # one engine tick


# --------------------------------------------------------------- the log


def read_log(path):
    with open(path, encoding="utf-8") as handle:
        return [line for line in handle.read().splitlines() if line.strip()]


def tick_lines(lines):
    """Indices of the `tick` records of a replay log."""
    out = []
    for i, line in enumerate(lines):
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if record.get("kind") == "tick":
            out.append(i)
    return out


def cut_points(total, count):
    """`count` tick numbers (1-based) that end at `total`, evenly spaced and
    distinct: count 3 of 90 is 30, 60, 90."""
    if total < 1:
        return []
    count = max(1, min(count, total))
    points = sorted({max(1, round(total * (i + 1) / count)) for i in range(count)})
    if points[-1] != total:
        points.append(total)
    return points


def prefix(lines, ticks, upto):
    """The log up to and including its `upto`-th tick record (1-based)."""
    index = ticks[upto - 1]
    return "\n".join(lines[: index + 1]) + "\n"


# --------------------------------------------------------------- stderr


def classify(stderr):
    """What an engine run's stderr says: dict of
    fallbacks {cause: count of log lines}, atlas_full (bool), backdrop
    [messages], errors [messages], gpu (False when the cause "no device" was
    logged, else None)."""
    info = {
        "fallbacks": collections.OrderedDict(),
        "atlas_full": False,
        "backdrop": [],
        "errors": [],
        "gpu": None,
    }
    for line in stderr.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            record = json.loads(line)
        except ValueError:
            record = {"level": "?", "fields": {"message": line}}
        fields = record.get("fields") or {}
        message = str(fields.get("message", ""))
        level = str(record.get("level", "")).upper()
        if "instanced path refused a refresh" in message:
            cause = str(fields.get("cause", "unknown"))
            info["fallbacks"][cause] = info["fallbacks"].get(cause, 0) + 1
            if "atlas" in cause.lower() or "atlas" in str(fields.get("error", "")).lower():
                info["atlas_full"] = True
            if cause == "no device":
                info["gpu"] = False
        elif "backdrop" in message.lower():
            extra = str(fields.get("reason") or fields.get("error") or "")
            info["backdrop"].append((message + (": " + extra if extra else "")).strip())
        elif level == "ERROR":
            info["errors"].append(message or line)
    return info


def merge_info(into, info):
    for cause, n in info["fallbacks"].items():
        into["fallbacks"][cause] = into["fallbacks"].get(cause, 0) + n
    into["atlas_full"] = into["atlas_full"] or info["atlas_full"]
    for key in ("backdrop", "errors"):
        for message in info[key]:
            if message not in into[key]:
                into[key].append(message)
    if info["gpu"] is False:
        into["gpu"] = False
    return into


def new_info():
    return {"fallbacks": collections.OrderedDict(), "atlas_full": False, "backdrop": [], "errors": [], "gpu": None}


# --------------------------------------------------------------- numbers


def fit(points):
    """Least-squares (slope, intercept) of [(x, y), ...]; None for fewer than
    two distinct x."""
    xs = sorted({x for x, _ in points})
    if len(xs) < 2:
        return None
    n = len(points)
    mean_x = sum(x for x, _ in points) / n
    mean_y = sum(y for _, y in points) / n
    var = sum((x - mean_x) ** 2 for x, _ in points)
    slope = sum((x - mean_x) * (y - mean_y) for x, y in points) / var
    return slope, mean_y - slope * mean_x


def summarise(runs):
    """Per render path: the least wall time of each cut, the fit, the digest of
    the last cut, the merged log information. `runs` are dicts: path, ticks,
    wall_s, ok, digest, info."""
    out = {}
    for path in PATHS:
        mine = [r for r in runs if r["path"] == path]
        if not mine:
            continue
        best = {}
        for r in mine:
            if r["ok"] and (r["ticks"] not in best or r["wall_s"] < best[r["ticks"]]):
                best[r["ticks"]] = r["wall_s"]
        info = new_info()
        for r in mine:
            merge_info(info, r["info"])
        line = fit(sorted(best.items()))
        last = max((r["ticks"] for r in mine if r["ok"]), default=None)
        digests = sorted({r["digest"] for r in mine if r["ok"] and r["ticks"] == last and r["digest"]})
        out[path] = {
            "cuts": [{"ticks": t, "wall_s": round(w, 3)} for t, w in sorted(best.items())],
            "ms_per_tick": round(line[0] * 1000.0, 3) if line else None,
            "load_s": round(line[1], 3) if line else None,
            "failed": sum(1 for r in mine if not r["ok"]),
            "runs": len(mine),
            "digest": digests[0] if len(digests) == 1 else None,
            "digest_unstable": len(digests) > 1,
            "info": {
                "fallbacks": dict(info["fallbacks"]),
                "atlas_full": info["atlas_full"],
                "backdrop": info["backdrop"][:6],
                "errors": info["errors"][:6],
                "gpu": info["gpu"],
            },
        }
    return out


# --------------------------------------------------------------- engine


def find_archive(f2, name):
    for candidate in (name, name.upper()):
        path = os.path.join(f2, candidate)
        if os.path.isfile(path):
            return path
    return None


def run_engine(engine, args, log_path, work, stem, path, timeout):
    ppm = os.path.join(work, stem + ".ppm")
    command = [
        engine,
        "--replay-inputs", log_path,
        "--replay-frame", ppm,
        "--game-profile", "fallout2",
        "--master-dat", args["master"],
        "--critter-dat", args["critter"],
        "--mod-list", args["load_order"],
        "--preview-map", "maps/" + args["map"],
        "--render-path", path,
    ]
    started = time.perf_counter()
    try:
        done = subprocess.run(
            command,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            universal_newlines=True,
            timeout=timeout,
            env=dict(os.environ, RUST_LOG=os.environ.get("TB_RUST_LOG", "info")),
        )
    except subprocess.TimeoutExpired:
        return {"path": path, "ok": False, "wall_s": time.perf_counter() - started, "digest": None,
                "info": new_info(), "note": "timed out after %d s" % timeout}
    wall = time.perf_counter() - started
    digest, note = None, ""
    for line in reversed(done.stdout.splitlines()):
        try:
            report = json.loads(line)
        except ValueError:
            continue
        if isinstance(report, dict) and "state_sha256" in report:
            digest = report["state_sha256"]
            break
    ok = done.returncode == 0 and digest is not None
    if not ok:
        note = "exit %s: %s" % (done.returncode, (done.stderr.strip().splitlines() or ["no stderr"])[-1][:200])
    try:
        os.remove(ppm)
    except OSError:
        pass
    return {"path": path, "ok": ok, "wall_s": wall, "digest": digest, "info": classify(done.stderr), "note": note}


# --------------------------------------------------------------- one variant


def write_result(directory, data):
    with open(os.path.join(directory, RESULT_FILE), "w", encoding="utf-8") as handle:
        json.dump(data, handle, indent=1)
        handle.write("\n")


def skip(args, reason):
    print("frame-time: %s: skipped: %s" % (args.variant, reason), file=sys.stderr)
    write_result(args.dir, {"variant": args.variant, "skipped": reason})
    return 0


def run_variant(args):
    conf = tbconf.parse(args.conf)
    variant = conf.variant(args.variant)
    walks = conf.walks_of(variant["group"])
    if not walks:
        return skip(args, "variants.conf has no walk for group %s" % variant["group"])
    layer = os.path.join(args.dir, "mods", "mojave")
    if not os.path.isfile(os.path.join(layer, "vault-mod.toml")):
        return skip(args, "no converted layer in the variant's directory (the build did not finish)")
    try:
        placements = abconf.load_placements(args.dir)
    except (OSError, ValueError, abconf.ConfError) as error:
        return skip(args, "map-placements.json: %s" % error)
    map_file, hexes, error = tbconf.resolve_walk(conf, walks[0], placements)
    if error:
        return skip(args, error)
    master = find_archive(args.f2, "master.dat")
    critter = find_archive(args.f2, "critter.dat")
    if not master or not critter:
        return skip(args, "no master.dat and critter.dat in the Fallout 2 directory")

    work = os.path.join(args.dir, "tb-frame-time")
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    load_order = os.path.join(args.dir, "load_order.toml")
    if not os.path.isfile(load_order):
        with open(load_order, "w", encoding="utf-8") as handle:
            handle.write('layers = ["mods/mojave"]\n')

    # 1. The scripted walk: the converter writes its full replay log.
    scene = {
        "name": WALK_NAME,
        "map": map_file,
        "view": args.view,
        "zoom": args.zoom,
        "through": hexes,
        "first": 1000000000,
        "frames": 1,
        "follow": args.camera == "follow",
    }
    scene_path = os.path.join(work, "scene.json")
    with open(scene_path, "w", encoding="utf-8") as handle:
        json.dump(scene, handle)
    command = [
        args.converter, "walkthrough", "--engine", args.engine, "--f2", args.f2, "--out", args.dir,
        "--scene", scene_path, "--no-gif", "--jobs", "1", "--timeout", str(args.timeout),
        "--dest", os.path.join(work, "walk"),
    ]
    with open(os.path.join(work, "walkthrough.log"), "w", encoding="utf-8") as log:
        code = subprocess.call(command, stdout=log, stderr=subprocess.STDOUT)
    logs = glob.glob(os.path.join(work, "walk", WALK_NAME, "*", "walk.jsonl"))
    if code != 0 or not logs:
        return skip(args, "the walkthrough failed (exit %d); see tb-frame-time/walkthrough.log" % code)
    lines = read_log(logs[0])
    ticks = tick_lines(lines)
    if len(ticks) < 2:
        return skip(args, "the walk's log has %d ticks" % len(ticks))
    cuts = cut_points(len(ticks), args.cuts)

    # 2. Replays of the cuts on each path.
    runs = []
    context = {"master": master, "critter": critter, "load_order": load_order, "map": map_file}
    for cut in cuts:
        log_path = os.path.join(work, "cut-%05d.jsonl" % cut)
        with open(log_path, "w", encoding="utf-8") as handle:
            handle.write(prefix(lines, ticks, cut))
        for path in args.paths:
            for rep in range(args.reps):
                result = run_engine(args.engine, context, log_path, work, "run", path, args.timeout)
                result["ticks"] = cut
                result["rep"] = rep
                runs.append(result)
                print("frame-time: %s %s cut %d/%d rep %d: %s %.2f s" % (
                    args.variant, path, cut, cuts[-1], rep + 1,
                    "ok" if result["ok"] else "FAILED (%s)" % result.get("note", ""), result["wall_s"]))
    data = {
        "variant": args.variant,
        "map": map_file,
        "walk": walks[0]["label"],
        "view": args.view,
        "zoom": args.zoom,
        "camera": args.camera,
        "ticks": len(ticks),
        "cuts": cuts,
        "reps": args.reps,
        "paths": summarise(runs),
        "failures": [r["note"] for r in runs if not r["ok"]][:4],
    }
    write_result(args.dir, data)
    shutil.rmtree(os.path.join(work, "walk"), ignore_errors=True)
    for stale in glob.glob(os.path.join(work, "cut-*.jsonl")):
        os.remove(stale)
    print("frame-time: %s: %s" % (args.variant, os.path.join(args.dir, RESULT_FILE)))
    return 0


# --------------------------------------------------------------- the table


def cell_fallbacks(info):
    if not info["fallbacks"]:
        return "none"
    return ", ".join("%s x%d" % (cause, n) for cause, n in sorted(info["fallbacks"].items()))


def gpu_cell(path, info):
    if path == "reference":
        return "n/a (CPU)"
    if info["gpu"] is False:
        return "no (reference drew every refresh)"
    if info["fallbacks"]:
        return "yes, with fallbacks"
    return "yes (no fallback logged)"


def table_rows(results):
    """Markdown lines of the frame-time table for a list of result dicts."""
    out = [
        "| variant | map | path | ms per tick | load (s) | GPU | fallbacks | atlas full | backdrop warnings | state digest |",
        "|---|---|---|---:|---:|---|---|---|---|---|",
    ]
    for data in results:
        if data.get("skipped"):
            out.append("| %s | - | - | - | - | - | skipped: %s | - | - | - |" % (data["variant"], data["skipped"]))
            continue
        digests = {p: d["digest"] for p, d in data["paths"].items()}
        agree = "-"
        if len(digests) == 2 and all(digests.values()):
            agree = "same on both paths" if len(set(digests.values())) == 1 else "DIFFERS between paths"
        for path, d in data["paths"].items():
            ms = "-" if d["ms_per_tick"] is None else "%.2f" % d["ms_per_tick"]
            load = "-" if d["load_s"] is None else "%.2f" % d["load_s"]
            if d["failed"]:
                ms += " (%d of %d runs failed)" % (d["failed"], d["runs"])
            out.append(
                "| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |"
                % (
                    data["variant"],
                    data["map"],
                    path,
                    ms,
                    load,
                    gpu_cell(path, d["info"]),
                    cell_fallbacks(d["info"]),
                    "YES" if d["info"]["atlas_full"] else "no",
                    "; ".join(d["info"]["backdrop"]) or "none",
                    (agree if d["digest"] else "unstable" if d["digest_unstable"] else "-"),
                )
            )
    return out


def load_results(root, conf):
    results = []
    for variant in conf.variants:
        path = os.path.join(root, variant["name"], RESULT_FILE)
        try:
            with open(path, encoding="utf-8") as handle:
                results.append(json.load(handle))
        except (OSError, ValueError):
            continue
    return results


def explain():
    return [
        "Wall time of a headless engine replay (`--replay-inputs`) of one scripted walk (the player routed by the bot through the references of the `walk` line of `scripts/tb/variants.conf`, the camera following), cut after 1/N, 2/N ... N/N of its 16 ms ticks, the least of several repetitions per cut. **ms per tick** is the slope of wall time against ticks (simulation and the frame composed on each tick that changes the picture, together), **load** its intercept (starting the engine, opening the archives, loading the layer and the map). The engine exposes no per-frame or per-refresh timing, no GPU timing and no timing line in a replay (its `elapsed_ms` is the simulated clock), so these are upper bounds on one frame's cost and are not a refresh time. `GPU`, `fallbacks` and `atlas full` come from the engine's own stderr warnings (\"instanced path refused a refresh\", with the cause); a run without a GPU adapter falls back for the whole run and says `no device`.",
    ]


def run_table(args):
    conf = tbconf.parse(args.conf)
    results = load_results(args.root, conf)
    if not results:
        print("no %s under %s" % (RESULT_FILE, args.root))
        return 0
    print("\n".join(table_rows(results)))
    return 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run", help="measure one variant")
    run.add_argument("--conf", default=tbconf.DEFAULT_CONF)
    run.add_argument("--variant", required=True)
    run.add_argument("--dir", required=True)
    run.add_argument("--converter", required=True)
    run.add_argument("--engine", required=True)
    run.add_argument("--f2", required=True)
    run.add_argument("--paths", default=",".join(PATHS), help="render paths, comma separated")
    run.add_argument("--cuts", type=int, default=3, help="replays of 1/N, 2/N .. N/N of the walk")
    run.add_argument("--reps", type=int, default=2, help="repetitions per cut and path; the least is kept")
    run.add_argument("--view", default="wide", choices=("classic", "wide", "game"))
    run.add_argument("--zoom", type=float, default=0.75)
    run.add_argument("--camera", default="follow", choices=("follow", "still"))
    run.add_argument("--timeout", type=int, default=600)
    table = sub.add_parser("table", help="print the table of the results under a root")
    table.add_argument("--conf", default=tbconf.DEFAULT_CONF)
    table.add_argument("--root", required=True)
    args = parser.parse_args(argv[1:])
    if args.command == "table":
        return run_table(args)
    args.paths = [p for p in args.paths.split(",") if p]
    bad = [p for p in args.paths if p not in PATHS]
    if bad or args.cuts < 1 or args.reps < 1:
        print("frame-time: --paths are reference and instanced; --cuts and --reps at least 1", file=sys.stderr)
        return 2
    return run_variant(args)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
