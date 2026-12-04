#!/usr/bin/env python3
"""Writes <root>/summary.md of the Target B comparison.

    python3 -I scripts/tb/summarise.py --root out/target-b \
        --engine target/engine-wave2b2/target/release/vault-platform [--f2 DIR]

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
import v2 as tbv2  # noqa: E402

PLAY_FLAGS = "--viewport unlocked_widescreen --zoom 0.75 --camera-follow smooth"
SECTION_WORDS = ("backdrop", "chunk", "district", "target b")
DEFAULT_ENGINE = "target/engine-wave2b2/target/release/vault-platform"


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


def sections_named(report, words, exclude=()):
    """[(heading, body)] for every `##` or `###` section whose heading holds
    one of `words` (case-insensitive), bodies cut to 80 lines. Sub-sections
    whose heading holds one of `exclude` are left out of the bodies (they are
    listed on their own)."""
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
        skip_level = None
        for later in lines[i + 1:]:
            if later.startswith("#"):
                depth = len(later) - len(later.lstrip("#"))
                if depth <= level:
                    break
                if skip_level is not None and depth <= skip_level:
                    skip_level = None
                if skip_level is None and any(w in later.lower() for w in exclude):
                    skip_level = depth
            if skip_level is None:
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


ROUTE_WORDS = ("route", "ramp", "dead end", "dead-end", "reachab", "crossing", "destination", "coherent")
INTERACTION_WORDS = ("interaction",)
PLAY_FLAGS_V2 = "--viewport unlocked_widescreen --zoom 0.75"


def bullet_blocks(report, prefixes, limit=40):
    """[(heading, lines)] for the bullets (`- interaction: ...`, `- **routes
    ...**`) whose text starts with one of `prefixes`, with the indented lines
    under each, grouped under the nearest heading above them. This is how the
    converter writes some facts: as lines of a map's own section."""
    out = []
    heading, block, keep = "", [], False
    lines = report.splitlines()

    def flush():
        nonlocal block
        if block:
            out.append((heading, block[:limit] + (["... (%d more lines)" % (len(block) - limit)] if len(block) > limit else [])))
        block = []

    for line in lines:
        if line.startswith("#"):
            flush()
            heading, keep = line.lstrip("#").strip(), False
            continue
        text = line.lstrip("-* ").lower()
        if line.startswith("- ") and any(text.startswith(p) for p in prefixes):
            keep = True
            block.append(line)
        elif keep and line.startswith(("  ", "\t")) and line.strip():
            block.append(line)
        else:
            keep = False
    flush()
    return out


def v2provenance(data):
    return tbv2.provenance_line(data)


def total_row(report):
    """(tiles, walls, scenery) of the FID budget's total row, or None."""
    if report is None:
        return None
    rows, _ = collect.budget_rows(report)
    for label, tiles, walls, scenery in rows:
        if label.strip().lower() == "total":
            return tiles[0], walls[0], scenery[0]
    return None


def before_after_rows(found, before_root):
    """The previous pass against this one: build wall time, the FID budget's
    totals and the engine checks."""
    out = [
        "| variant | build wall (s), before / after | tiles | walls | scenery | maps loaded clean |",
        "|---|---|---|---|---|---|",
    ]
    for variant, folder in found:
        before = os.path.join(before_root, variant["name"]) if before_root else None
        have = before is not None and os.path.isdir(before)

        def pair(a, b):
            return "%s / %s" % ("-" if a is None else format(a, ","), "-" if b is None else format(b, ","))

        rows_b = total_row(read_text(os.path.join(before, "map-report.md"))) if have else None
        rows_a = total_row(read_text(os.path.join(folder, "map-report.md")))
        cols = []
        for i in range(3):
            cols.append(pair(rows_b[i] if rows_b else None, rows_a[i] if rows_a else None))

        def loaded(path):
            text = read_text(os.path.join(path, "engine-check", "summary.txt")) if path else None
            if text is None:
                return None
            loads, _ = collect.checks_of(text)
            return "%d of %d" % (len([l for l in loads if l[1] == 0 and l[3] == 0]), len(loads))

        out.append("| %s | %s / %s | %s | %s |" % (
            variant["name"],
            (done_value(before, "wall_s") or "-") if have else "-",
            done_value(folder, "wall_s") or "-",
            " | ".join(cols),
            "%s / %s" % (loaded(before if have else None) or "-", loaded(folder) or "-")))
    return out


def interaction_lines(results):
    """Markdown for the scripted interaction results (tb-interact.json)."""
    out = ["| scenario | build | steps | result |", "|---|---|---:|---|"]
    detail = []
    for r in results:
        if r["verdict"] == "SKIPPED":
            out.append("| %s | %s | - | skipped: %s |" % (r["scenario"], r.get("variant") or "-", r.get("note") or ""))
            continue
        checks = [s for s in r["steps"] if s["verdict"] in ("PASS", "FAIL")]
        bad = [s for s in checks if s["verdict"] == "FAIL"]
        out.append("| %s | %s | %d (%d checked) | %s%s |" % (
            r["scenario"], r["variant"], len(r["steps"]), len(checks), r["verdict"],
            " (%d failed)" % len(bad) if bad else ""))
        detail.append("- `%s` on `%s`, map `%s`, exit %s%s" % (
            r["scenario"], r["variant"], r.get("map"), r.get("exit"), "; " + r["note"] if r.get("note") else ""))
        for st in r["steps"]:
            detail.append("  - %s %d %s%s" % (st["verdict"], st["n"], st["label"], ": " + st["detail"] if st["detail"] else ""))
    return out + [""] + detail


FLOOR_WORDS = ("floor mode", "structure filter", "structural filter", "flattened", "under-floor budget", "under-floor tile cap", "focus fit", "default entrance", "excluded", "overhead", "support", "contributor",
               "edge-kerb", "edge kerb", "floorplate", "floor plate", "floor-plate")


def floor_lines(report):
    """[(heading, lines)] of the lines of `map-report.md` that tell the floor
    mode and the structure filter (excluded overhead and support, top
    contributors, edge-kerb and floorplate lines): a bullet with one of
    FLOOR_WORDS in it, with the indented lines under it, under the nearest
    heading above it (the map's section). Empty when the converter writes
    none."""
    out = []
    heading, block, keep = "", [], False

    def flush():
        nonlocal block
        if block:
            out.append((heading, block[:40] + (["... (%d more lines)" % (len(block) - 40)] if len(block) > 40 else [])))
        block = []

    for line in report.splitlines():
        if line.startswith("#"):
            flush()
            heading, keep = line.lstrip("#").strip(), False
            continue
        if line.startswith(("- ", "* ")):
            keep = any(w in line.lower() for w in FLOOR_WORDS)
            if keep:
                block.append(line)
        elif keep and line.startswith(("  ", "\t")) and line.strip():
            block.append(line)
        else:
            keep = False
    flush()
    return out


CAP_LINE = re.compile(r"^- elevation (\d+): fade floor: .*?, (\d+) tiles .*\(cap (\d+)\)")
USED_LINE = re.compile(r"^- under-floor tiles: (\d+) squares drawn with (\d+) tiles(?: \((\d+) new to the tile list\))?")
MAP_HEADING = re.compile(r"^### Map `(.*)`")


def under_floor(report):
    """[(map, [(elevation, fade-floor tiles, cap)], (squares, tiles, new) or
    None)] of the Target B sections of one map-report.md: the under-floor
    tiles used, against the cap of the fade floor's merge."""
    out, current = [], None
    for line in report.splitlines():
        match = MAP_HEADING.match(line)
        if match:
            current = [match.group(1), [], None]
            out.append(current)
            continue
        if line.startswith("#"):
            current = None
            continue
        if current is None:
            continue
        match = CAP_LINE.match(line)
        if match:
            current[1].append((int(match.group(1)), int(match.group(2)), int(match.group(3))))
        match = USED_LINE.match(line)
        if match:
            current[2] = (int(match.group(1)), int(match.group(2)), int(match.group(3) or 0))
    return [tuple(x) for x in out if x[1] or x[2]]


INTERACTION_COUNTS = (
    ("shown interactive objects", re.compile(r"^- interaction: (\d+) shown interactive objects")),
    ("pick clearance: objects lowered", re.compile(r"lowered \d+ painted pixels over (\d+) of them")),
    ("still partly covered", re.compile(r"; (\d+) still partly covered")),
    ("at least half hidden", re.compile(r"^- interaction: (\d+) objects at least half hidden")),
    ("interaction check problems", re.compile(r"^- \*\*interaction check: (\d+) problems?\*\*")),
    ("wall hexes opened for an approach", re.compile(r"opened for an approach (\d+)")),
)


def interaction_counts(report):
    """{label: total over the report's maps} of the interaction lines."""
    totals = {}
    for line in report.splitlines():
        for label, pattern in INTERACTION_COUNTS:
            match = pattern.search(line)
            if match:
                totals[label] = totals.get(label, 0) + int(match.group(1))
    return totals


def v3_sections(found, out):
    """The third pass's parts of the summary, appended to `out`: per layer the
    floor mode and structure filter, the under-floor tiles against the cap and
    the interaction report counts."""
    out.append("## Floor mode and structure filter")
    out.append("")
    out.append("Copied from `map-report.md` as the converter wrote it: the floor mode, the structure filter's excluded overhead and support counts, its top contributors, the edge-kerb and floorplate lines.")
    out.append("")
    for variant, folder in found:
        report = read_text(os.path.join(folder, "map-report.md"))
        out.append("### %s" % variant["name"])
        out.append("")
        if report is None:
            out.append("No map-report.md.")
            out.append("")
            continue
        blocks = floor_lines(report)
        if not blocks:
            out.append("Not present in `map-report.md` (this converter does not write a floor mode or structure filter section).")
            out.append("")
            continue
        for heading, lines in blocks:
            out.append("#### %s" % heading)
            out.append("")
            out.extend(lines)
            out.append("")
    out.append("## Under-floor tiles against the cap")
    out.append("")
    out.append("The fade floor's tiles per elevation against the cap its merge was held to, and the under-floor tiles drawn (squares, tiles used, tiles new to the tile list), per map.")
    out.append("")
    out.append("| variant | map | fade-floor tiles / cap per elevation | under-floor squares | under-floor tiles | new to the list |")
    out.append("|---|---|---|---:|---:|---:|")
    for variant, folder in found:
        report = read_text(os.path.join(folder, "map-report.md"))
        rows = under_floor(report) if report is not None else []
        if not rows:
            out.append("| %s | - | none in map-report.md | - | - | - |" % variant["name"])
        for name, caps, used in rows:
            out.append("| %s | %s | %s | %s | %s | %s |" % (
                variant["name"], name, "; ".join("e%d %d / %d" % c for c in caps) or "-",
                *(("%d" % used[0], "%d" % used[1], "%d" % used[2]) if used else ("-", "-", "-"))))
    out.append("")
    out.append("## Interaction report counts")
    out.append("")
    out.append("Totals over each layer's maps, from the `interaction` lines of `map-report.md` (the lines themselves are under \"Interaction report\").")
    out.append("")
    labels = [label for label, _ in INTERACTION_COUNTS]
    out.append("| variant | " + " | ".join(labels) + " |")
    out.append("|---|" + "---:|" * len(labels))
    for variant, folder in found:
        report = read_text(os.path.join(folder, "map-report.md"))
        counts = interaction_counts(report) if report is not None else {}
        out.append("| %s | %s |" % (variant["name"], " | ".join(str(counts[l]) if l in counts else "-" for l in labels)))
    out.append("")


def maps_of(folder):
    """The layer's map stems, in manifest order (the start map first)."""
    text = read_text(os.path.join(folder, "mods", "mojave", "vault-mod.toml")) or ""
    return re.findall(r'^file = "([^"]+)\.map"', text, re.M)


def build(conf, root, engine, f2, play_f2, repo=None, home=None, v2=None):
    """The summary text. `v2`, for the second pass: {"provenance": dict,
    "interact": [result], "before_root": dir, "shots": [result]}; it adds the
    provenance line, the before/after table, the routes and interaction
    report sections, the scripted interaction results, the sheets, and plays
    with the classic static camera."""
    found = []
    for variant in conf.variants:
        folder = os.path.join(root, variant["name"])
        if os.path.isdir(folder):
            found.append((variant, folder))
    third = bool(v2 and v2.get("v3"))
    out = ["# Target B comparison: summary" if v2 is None else
           ("# Target B, third pass: summary" if third else "# Target B, second pass: summary"), ""]
    if v2 is not None:
        out.append(v2provenance(v2.get("provenance")))
        out.append("")
        out.append("Before: the previous pass's build under `%s`; after: this run." % (
            shown(v2["before_root"], repo, home) if v2.get("before_root") else "(none given)"))
        out.append("")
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

    if v2 is not None:
        out.append("## Before and after")
        out.append("")
        out.append("Wall time, the FID budget's totals (entries used, tiles / walls / scenery) and the maps that load clean, the previous pass / this pass.")
        out.append("")
        out.extend(before_after_rows(found, v2.get("before_root")))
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
    if v2 is not None:
        out.append("Entries used against the format's 4,096, tiles, walls and scenery. The floor is painted under the faded paint now, so the tiles column is no longer 0 (the floor tiles that show where paint fades).")
    else:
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
        sections = sections_named(report, SECTION_WORDS, ROUTE_WORDS + INTERACTION_WORDS if v2 is not None else ())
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

    if v2 is not None:
        for title, words, none_text in (
            ("Routes", ROUTE_WORDS, "No routes section in map-report.md (coherent routes are off, or the converter does not write one yet)."),
            ("Interaction report", INTERACTION_WORDS, "No interaction section in map-report.md."),
        ):
            out.append("## %s" % title)
            out.append("")
            out.append("Copied from `map-report.md` as the converter wrote it." + (
                " Look here for the destinations connected, canonical versus collapsed ramps, closed dead-end hexes and reachability." if title == "Routes" else
                " What is left under `interaction check` (objects with no walkable approach, pixels still covering an object)."))
            out.append("")
            for variant, folder in found:
                report = read_text(os.path.join(folder, "map-report.md"))
                out.append("### %s" % variant["name"])
                out.append("")
                sections = sections_named(report, words) if report is not None else []
                blocks = bullet_blocks(report, words) if report is not None else []
                if not sections and not blocks:
                    out.append(none_text if report is not None else "No map-report.md.")
                    out.append("")
                    continue
                for heading, lines in blocks:
                    out.append("#### %s" % heading)
                    out.append("")
                    out.extend(lines)
                    out.append("")
                seen = set()
                for heading, body in sections:
                    if (heading, body) in seen:
                        continue
                    seen.add((heading, body))
                    out.append("#### %s" % heading)
                    out.append("")
                    out.append(body)
                    out.append("")

    if third:
        v3_sections(found, out)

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

    if v2 is not None:
        out.append("## Scripted interaction")
        out.append("")
        out.append("`scripts/tb/interact.py` replays each scenario of `scripts/tb/scenarios/` headless with real clicks and keys; PASS or FAIL per checked step, DONE for a step with nothing to check (a setup step, or a key press whose effect a later step checks). Setup steps that are not clicks (debug teleport, pause, quest globals) are marked in the scenario.")
        out.append("")
        if v2.get("interact"):
            out.extend(interaction_lines(v2["interact"]))
        else:
            out.append("No scripted interaction results (`tb-interact.json`): the scenarios were not run.")
        out.append("")
        before = v2.get("before_root")
        if before:
            old = frame_time.load_results(before, conf)
            if old:
                out.append("### Frame time of the previous pass")
                out.append("")
                out.extend(frame_time.table_rows(old))
                out.append("")

    out.append("## Sheet frames")
    out.append("")
    if v2 is not None:
        shots = v2.get("shots") or []
        for sheet in conf.sheets:
            path = os.path.join(root, sheet["file"])
            rows = [x for x in conf.shots if x["sheet"] == sheet["name"]]
            columns = sheet.get("columns", tbv2.COLUMNS)
            out.append("- `%s` (%s): %d rows, columns %s" % (
                sheet["file"], "made" if os.path.isfile(path) else "NOT MADE", len(rows), " / ".join(columns)))
            for shot in rows:
                cells = []
                for column in columns:
                    found_shot = [r for r in shots if (r["sheet"], r["id"], r["column"]) == (sheet["name"], shot["id"], column)]
                    if not found_shot:
                        cells.append("%s: not taken" % column)
                    elif found_shot[0]["file"]:
                        cells.append("%s: frame" % column)
                    else:
                        cells.append("%s: empty (%s)" % (column, found_shot[0]["error"]))
                out.append("  - %s: %s" % (shot["label"], "; ".join(cells)))
        out.append("")
        out.append("The fade rows put the player behind a tall wall, counter or shelf by a debug teleport to the open hex farthest from the camera near the named reference (the harness's `recentre`, then the Home key), after a pause: the front wall should be dissolved around the figure.")
        out.append("")
    else:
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
    if v2 is not None:
        out.append("The Wave 2A engine draws the backdrops. The classic static camera (the view stays where it is put, it does not follow the player), one command per layer, for its start map; the engine, the Fallout 2 directory, the output directory and the start map come first, the rest goes to the engine. Add `--render-path instanced` to draw the world canvas on the GPU.")
        out.append("")
        out.append("```sh")
        others = []
        for variant, folder in found:
            stems = maps_of(folder) or ["<start map>"]
            out.append("scripts/play.sh %s %s %s %s %s" % (
                shown(engine, repo, home), play_f2, shown(folder, repo, home), stems[0], PLAY_FLAGS_V2))
            others.append((variant["name"], stems[1:]))
        out.append("```")
        out.append("")
        for name, rest in others:
            if rest:
                out.append("Other maps of `%s` (replace the start map in the command): %s." % (name, ", ".join(rest)))
        out.append("")
        return scrub("\n".join(out), repo, home)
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


def read_json(path):
    text = read_text(path)
    try:
        return json.loads(text) if text else None
    except ValueError:
        return None


PROVENANCE_PREFIX = "Built from commit "


def converter_path(option):
    """The converter binary: --converter, AB_BIN, gate.env's AB_BIN, else the
    debug binary."""
    value = option or os.environ.get("AB_BIN") or tbv2.gate_env().get("AB_BIN") or "target/debug/mojave-convert"
    return tbv2.absolute(value)


def refresh_provenance(path, converter):
    """Rewrites only the provenance line of a written summary: the one that
    starts `Built from commit`. Nothing else in the file changes."""
    text = read_text(path)
    if text is None:
        print("summarise: %s is not there" % path, file=sys.stderr)
        return 1
    lines = text.split("\n")
    where = [i for i, line in enumerate(lines) if line.startswith(PROVENANCE_PREFIX)]
    if not where:
        print("summarise: no provenance line in %s" % path, file=sys.stderr)
        return 1
    line = scrub(tbv2.provenance_line(tbv2.provenance(tbconf.ROOT, converter_path(converter))))
    lines[where[0]] = line
    with open(path, "w", encoding="utf-8") as handle:
        handle.write("\n".join(lines))
    print("summarise: %s: %s" % (path, line))
    return 0


def main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--conf", default=tbconf.DEFAULT_CONF)
    parser.add_argument("--root", required=True)
    parser.add_argument("--engine", default=DEFAULT_ENGINE)
    parser.add_argument("--f2", default="", help="shown as $F2_DIR unless under $HOME")
    parser.add_argument("--output")
    parser.add_argument("--v2", action="store_true", help="the second pass's summary (see build)")
    parser.add_argument("--before-root", help="--v2: the previous pass's output root")
    parser.add_argument("--v3", action="store_true", help="with --v2: the third pass's summary (the floor mode, under-floor and interaction sections; the provenance line computed now)")
    parser.add_argument("--converter", help="the mojave-convert whose age the provenance line compares with the commit (default AB_BIN, gate.env, target/debug/mojave-convert)")
    parser.add_argument("--refresh-provenance", action="store_true", help="rewrite only the provenance line of <root>/summary.md (or --output) for the commit and the tree as they are now")
    args = parser.parse_args(argv[1:])
    if args.refresh_provenance:
        return refresh_provenance(args.output or os.path.join(args.root, "summary.md"), args.converter)
    conf = tbconf.parse(args.conf)
    play_f2 = '"$F2_DIR"'
    if args.f2:
        home = os.path.expanduser("~")
        if os.path.abspath(args.f2).startswith(home.rstrip("/") + "/"):
            play_f2 = '"%s"' % scrub(os.path.abspath(args.f2))
    extras = None
    if args.v2:
        root = os.path.abspath(args.root)
        extras = {"provenance": read_json(os.path.join(root, "tb-provenance.json")),
                  "interact": read_json(os.path.join(root, "tb-interact.json")) or [],
                  "shots": read_json(os.path.join(root, "sheet-frames", "shots.json")) or [],
                  "before_root": os.path.abspath(args.before_root) if args.before_root else None}
        if args.v3:
            # Computed now, as the summary is written (not at the start of
            # the run), and again by --refresh-provenance after a commit.
            extras["v3"] = True
            extras["provenance"] = tbv2.provenance(tbconf.ROOT, converter_path(args.converter))
        elif extras["provenance"] is None:
            extras["provenance"] = tbv2.provenance(tbconf.ROOT, os.path.join(tbconf.ROOT, "target/debug/mojave-convert"))
    text = build(conf, os.path.abspath(args.root), args.engine, args.f2, play_f2, v2=extras)
    path = args.output or os.path.join(args.root, "summary.md")
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)
    print("summarise: %s" % path)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
