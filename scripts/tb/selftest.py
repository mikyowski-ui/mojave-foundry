#!/usr/bin/env python3
"""Tests of the pure parts of the Target B comparison tooling, on small fake
inputs (no game data, no engine, no converter): the definitions file, the
resolving of viewpoints and walks, the log cutting, the fit, the stderr
classification, the table, a whole frame-time run against a fake converter
and a fake engine, the frame taker, and the summary.

    python3 -I scripts/tb/selftest.py

Fake files go under $TMPDIR (or the system temporary directory) and are
removed afterwards.
"""

import importlib.util
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tbconf  # noqa: E402
import abconf  # noqa: E402


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


frame_time = load("tb_frame_time", "frame-time.py")
summarise = load("tb_summarise", "summarise.py")
v2 = load("tb_v2", "v2.py")
interact = load("tb_interact", "interact.py")

PLACEMENTS = {
    "schema_version": 2,
    "maps": [
        {"stem": "megaton", "number": 1},
        {"stem": "megaton2", "number": 2},
        {"stem": "moriarty", "number": 3},
    ],
    "placed": [
        {"map": "megaton", "elevation": 0, "reference": "fallout3.esm:003b46", "editor_id": "LucasSimmsRef", "hex": 11},
        {"map": "megaton2", "elevation": 0, "reference": "fallout3.esm:014bc8", "editor_id": "MegatonBombRef", "hex": 22},
        {"map": "moriarty", "elevation": 0, "reference": "fallout3.esm:003b3d", "editor_id": "GobRef", "hex": 33},
    ],
}


# Both walk targets on the first district: a walk needs one map holding them.
FAKE_PLACEMENTS = dict(PLACEMENTS, placed=[dict(p, map="megaton") if p["map"] == "megaton2" else p
                                           for p in PLACEMENTS["placed"]])


def read_json(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def write(path, text, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)
    if mode:
        os.chmod(path, mode)


class Conf(unittest.TestCase):
    def test_the_checked_in_file_parses(self):
        conf = tbconf.parse()
        self.assertEqual(
            [v["name"] for v in conf.variants],
            ["mart-target-a", "megaton-target-a", "mart-target-b",
             "megaton-target-b-single", "megaton-target-b-split"],
        )
        self.assertEqual({v["target"] for v in conf.variants}, {"a", "b"})
        for v in conf.variants:
            layer = os.path.join(tbconf.ROOT, v["layer"])
            self.assertTrue(os.path.isfile(layer), layer)
        fades = [p["id"] for p in conf.viewpoints if p["fade"]]
        self.assertEqual(fades, ["gate", "moriarty", "aisles"])
        self.assertTrue(all("[fade check]" in p["label"] for p in conf.viewpoints if p["fade"]))
        self.assertEqual(len(conf.walks_of("megaton")), 1)
        self.assertEqual(conf.walks_of("megaton")[0]["targets"][0], "fallout3.esm:003b46|editor:LucasSimmsRef")

    def test_errors_name_the_line(self):
        for text, needle in [
            ("variant a group=g layer=x target=a", "unknown group g"),
            ("group g base=x\nvariant a group=g layer=x target=c", "target= is a or b"),
            ("group g base=x\nvariant a group=g target=a", "needs layer="),
            ("group g\n", "needs base="),
            ("bogus x", "unknown definition"),
            ("group g base=${NOPE}", "unknown variable"),
            ("group g base=x\nviewpoint g v map=a.map", "needs elev="),
        ]:
            with self.assertRaises(tbconf.ConfError) as raised:
                tbconf.parse_text(text, "t.conf")
            self.assertIn(needle, str(raised.exception))
            self.assertIn("t.conf:", str(raised.exception))

    def test_variants_table_for_the_shell(self):
        out = subprocess.run(
            [sys.executable, "-I", os.path.join(HERE, "tbconf.py"), "variants"],
            stdout=subprocess.PIPE, universal_newlines=True, check=True,
        ).stdout.splitlines()
        self.assertEqual(len(out), 5)
        fields = out[0].split("\t")
        self.assertEqual(len(fields), 6)
        self.assertEqual(fields[0], "mart-target-a")
        self.assertEqual(fields[5], "-")


class Resolving(unittest.TestCase):
    def test_a_viewpoint_is_found_in_whichever_district_holds_it(self):
        text = (
            "group megaton base=b\n"
            "variant v group=megaton layer=l target=b\n"
            "viewpoint megaton gate map=megaton.map|megaton2.map elev=0 target=editor:LucasSimmsRef label=gate\n"
            "viewpoint megaton bomb map=megaton.map|megaton2.map elev=0 target=editor:MegatonBombRef label=bomb fade=yes\n"
            "viewpoint megaton nobody map=megaton.map|megaton2.map elev=0 target=editor:Nobody label=none\n"
            "viewpoint megaton entry map=megaton2.map|megaton.map elev=0 target=entry label=entry\n"
        )
        conf = tbconf.parse_text(text)
        with tempfile.TemporaryDirectory() as tmp:
            write(os.path.join(tmp, "map-placements.json"), json.dumps(PLACEMENTS))
            rows = tbconf.resolve(conf, "v", tmp, "no-converter")
        by = {r["id"]: r for r in rows}
        self.assertEqual((by["gate"]["map"], by["gate"]["hex"]), ("megaton.map", 11))
        self.assertEqual((by["bomb"]["map"], by["bomb"]["hex"]), ("megaton2.map", 22))
        self.assertTrue(by["bomb"]["fade"] and not by["gate"]["fade"])
        self.assertIn("no reference of editor:Nobody", by["nobody"]["error"])
        self.assertTrue(by["entry"]["entry"])
        self.assertEqual(by["entry"]["map"], "megaton2.map")

    def test_a_walk_needs_one_map_with_every_target(self):
        walk = {"map": "megaton.map|megaton2.map", "elev": 0,
                "targets": ["editor:LucasSimmsRef", "editor:MegatonBombRef"]}
        map_file, hexes, error = tbconf.resolve_walk(None, walk, PLACEMENTS)
        self.assertIsNone(map_file)
        self.assertIn("no reference of editor:MegatonBombRef", error)
        both = dict(PLACEMENTS)
        both["placed"] = [dict(p, map="megaton2") for p in PLACEMENTS["placed"][:2]]
        map_file, hexes, error = tbconf.resolve_walk(None, walk, both)
        self.assertEqual((map_file, hexes, error), ("megaton2.map", [11, 22], None))


class Numbers(unittest.TestCase):
    def test_cuts_end_at_the_total_and_are_distinct(self):
        self.assertEqual(frame_time.cut_points(90, 3), [30, 60, 90])
        self.assertEqual(frame_time.cut_points(2, 5), [1, 2])
        self.assertEqual(frame_time.cut_points(7, 1), [7])
        self.assertEqual(frame_time.cut_points(0, 3), [])

    def test_prefix_cuts_after_the_tick_record(self):
        lines = [
            '{"command_id":1,"kind":"surface","width":10,"height":10}',
            '{"command_id":2,"kind":"tick","now_ms":16}',
            '{"command_id":3,"kind":"bot","action":{}}',
            '{"command_id":4,"kind":"tick","now_ms":32}',
            '{"command_id":5,"kind":"tick","now_ms":48}',
        ]
        ticks = frame_time.tick_lines(lines)
        self.assertEqual(ticks, [1, 3, 4])
        self.assertEqual(frame_time.prefix(lines, ticks, 1).count("\n"), 2)
        self.assertEqual(frame_time.prefix(lines, ticks, 2).count("\n"), 4)
        self.assertEqual(frame_time.prefix(lines, ticks, 3).count("\n"), 5)

    def test_fit_recovers_a_line(self):
        slope, intercept = frame_time.fit([(10, 2.5), (20, 3.0), (40, 4.0)])
        self.assertAlmostEqual(slope, 0.05)
        self.assertAlmostEqual(intercept, 2.0)
        self.assertIsNone(frame_time.fit([(10, 1.0), (10, 2.0)]))
        self.assertIsNone(frame_time.fit([]))

    def test_stderr_is_classified(self):
        stderr = "\n".join([
            json.dumps({"level": "INFO", "fields": {"message": "started"}}),
            json.dumps({"level": "WARN", "fields": {
                "message": "instanced path refused a refresh; drawn by the reference path",
                "cause": "atlas full", "error": "the atlas is full"}}),
            json.dumps({"level": "WARN", "fields": {
                "message": "instanced path refused a refresh; drawn by the reference path",
                "cause": "no device", "error": "no GPU adapter"}}),
            json.dumps({"level": "WARN", "fields": {
                "message": "map backdrop refused; drawing without it", "reason": "palette mismatch"}}),
            json.dumps({"level": "ERROR", "fields": {"message": "exiting"}}),
            "not json at all",
        ])
        info = frame_time.classify(stderr)
        self.assertEqual(dict(info["fallbacks"]), {"atlas full": 1, "no device": 1})
        self.assertTrue(info["atlas_full"])
        self.assertIs(info["gpu"], False)
        self.assertEqual(info["backdrop"], ["map backdrop refused; drawing without it: palette mismatch"])
        self.assertEqual(info["errors"], ["exiting"])
        clean = frame_time.classify(json.dumps({"level": "INFO", "fields": {"message": "ok"}}))
        self.assertEqual((dict(clean["fallbacks"]), clean["atlas_full"], clean["gpu"]), ({}, False, None))

    def test_summarise_and_table(self):
        def run(path, ticks, wall, digest="d1", info=None):
            return {"path": path, "ticks": ticks, "wall_s": wall, "ok": True, "digest": digest,
                    "info": info or frame_time.new_info()}
        runs = [run("reference", 10, 2.0), run("reference", 10, 2.4), run("reference", 20, 3.0),
                run("instanced", 10, 1.5), run("instanced", 20, 1.7)]
        runs[-1]["info"]["fallbacks"]["atlas full"] = 2
        runs[-1]["info"]["atlas_full"] = True
        runs.append({"path": "instanced", "ticks": 20, "wall_s": 9.0, "ok": False, "digest": None,
                     "info": frame_time.new_info()})
        summary = frame_time.summarise(runs)
        self.assertEqual(summary["reference"]["cuts"], [{"ticks": 10, "wall_s": 2.0}, {"ticks": 20, "wall_s": 3.0}])
        self.assertAlmostEqual(summary["reference"]["ms_per_tick"], 100.0)
        self.assertAlmostEqual(summary["reference"]["load_s"], 1.0)
        self.assertEqual(summary["instanced"]["failed"], 1)
        data = {"variant": "v", "map": "m.map", "paths": summary}
        text = "\n".join(frame_time.table_rows([data, {"variant": "w", "skipped": "no layer"}]))
        self.assertIn("| v | m.map | reference | 100.00 | 1.00 | n/a (CPU) | none | no | none | same on both paths |", text)
        self.assertIn("atlas full x2", text)
        self.assertIn("YES", text)
        self.assertIn("(1 of 3 runs failed)", text)
        self.assertIn("skipped: no layer", text)


FAKE_CONVERTER = """#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if args[0] == "walkthrough":
    dest = args[args.index("--dest") + 1]
    scene = json.load(open(args[args.index("--scene") + 1]))
    if os.environ.get("FAKE_FAIL"):
        sys.exit(3)
    folder = os.path.join(dest, scene["name"], scene["view"])
    os.makedirs(folder)
    lines = ['{"command_id":1,"kind":"surface","width":640,"height":480}']
    for i in range(60):
        lines.append('{"command_id":%d,"kind":"tick","now_ms":%d}' % (i + 2, (i + 1) * 16))
    open(os.path.join(folder, "walk.jsonl"), "w").write("\\n".join(lines) + "\\n")
    open(os.path.join(dest, "scene-seen.json"), "w").write(json.dumps(scene))
elif args[0] == "shots":
    dest = args[args.index("--dest") + 1]
    os.makedirs(dest, exist_ok=True)
    wanted = [int(args[i + 1]) for i, a in enumerate(args) if a == "--at"]
    shots = []
    for hexn in [100] + wanted:
        name = "s%d.png" % hexn
        open(os.path.join(dest, name), "wb").write(b"png")
        shots.append({"requested_hex": hexn, "hex": hexn, "view": "classic", "file": name, "error": None})
    json.dump({"entry_hex": 100, "shots": shots}, open(os.path.join(dest, "index.json"), "w"))
elif args[0] == "probe":
    print("walk")
"""

FAKE_ENGINE = """#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
log = open(args[args.index("--replay-inputs") + 1]).read().splitlines()
path = args[args.index("--render-path") + 1]
ticks = sum(1 for l in log if '"tick"' in l)
if path == "instanced":
    print(json.dumps({"level": "WARN", "fields": {
        "message": "instanced path refused a refresh; drawn by the reference path",
        "cause": "no device", "error": "no GPU adapter"}}), file=sys.stderr)
open(args[args.index("--replay-frame") + 1], "wb").write(b"P6\\n1 1\\n255\\n\\0\\0\\0")
print(json.dumps({"commands": len(log), "elapsed_ms": ticks * 16, "state_sha256": "ab" * 32}))
"""


def fake_variant(tmp, with_layer=True):
    out = os.path.join(tmp, "out", "megaton-target-b-single")
    if with_layer:
        write(os.path.join(out, "mods", "mojave", "vault-mod.toml"), '[[maps]]\nfile = "megaton.map"\n')
    write(os.path.join(out, "map-placements.json"), json.dumps(FAKE_PLACEMENTS))
    f2 = os.path.join(tmp, "f2")
    for name in ("master.dat", "critter.dat"):
        write(os.path.join(f2, name), "x")
    converter = os.path.join(tmp, "converter")
    engine = os.path.join(tmp, "engine")
    write(converter, FAKE_CONVERTER, 0o755)
    write(engine, FAKE_ENGINE, 0o755)
    return out, f2, converter, engine


class Run(unittest.TestCase):
    def run_frame_time(self, tmp, extra=(), env=None):
        out, f2, converter, engine = fake_variant(tmp)
        argv = ["frame-time.py", "run", "--variant", "megaton-target-b-single", "--dir", out,
                "--converter", converter, "--engine", engine, "--f2", f2, "--cuts", "3", "--reps", "2"]
        old = dict(os.environ)
        os.environ.update(env or {})
        try:
            code = frame_time.main(argv + list(extra))
        finally:
            os.environ.clear()
            os.environ.update(old)
        return code, out

    def test_a_whole_run_against_fakes(self):
        with tempfile.TemporaryDirectory() as tmp:
            code, out = self.run_frame_time(tmp)
            self.assertEqual(code, 0)
            data = read_json(os.path.join(out, frame_time.RESULT_FILE))
            self.assertNotIn("skipped", data)
            self.assertEqual(data["map"], "megaton.map")
            self.assertEqual(data["cuts"], [20, 40, 60])
            self.assertEqual(sorted(data["paths"]), ["instanced", "reference"])
            ref, inst = data["paths"]["reference"], data["paths"]["instanced"]
            self.assertEqual([c["ticks"] for c in ref["cuts"]], [20, 40, 60])
            self.assertEqual(ref["digest"], "ab" * 32)
            self.assertEqual(inst["info"]["fallbacks"], {"no device": 6})
            self.assertIs(inst["info"]["gpu"], False)
            self.assertEqual(ref["info"]["fallbacks"], {})
            table = "\n".join(frame_time.table_rows([data]))
            self.assertIn("no (reference drew every refresh)", table)
            self.assertIn("same on both paths", table)
            # And the `table` subcommand finds it.
            root = os.path.dirname(out)
            conf = tbconf.parse()
            self.assertEqual(len(frame_time.load_results(root, conf)), 1)

    def test_the_scene_asks_for_the_walk_by_reference(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, f2, converter, engine = fake_variant(tmp)
            code = frame_time.main(["frame-time.py", "run", "--variant", "megaton-target-b-single",
                                    "--dir", out, "--converter", converter, "--engine", engine, "--f2", f2,
                                    "--cuts", "1", "--reps", "1", "--paths", "reference"])
            self.assertEqual(code, 0)
            scene = read_json(os.path.join(out, "tb-frame-time", "scene.json"))
            self.assertEqual(scene["map"], "megaton.map")
            self.assertEqual(scene["through"], [11, 22])
            self.assertEqual((scene["view"], scene["zoom"], scene["frames"]), ("wide", 0.75, 1))
            self.assertTrue(scene["follow"])

    def test_a_failed_walkthrough_is_a_skip_not_a_crash(self):
        with tempfile.TemporaryDirectory() as tmp:
            code, out = self.run_frame_time(tmp, env={"FAKE_FAIL": "1"})
            self.assertEqual(code, 0)
            data = read_json(os.path.join(out, frame_time.RESULT_FILE))
            self.assertIn("the walkthrough failed", data["skipped"])

    def test_a_variant_without_a_layer_is_skipped(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, f2, converter, engine = fake_variant(tmp, with_layer=False)
            code = frame_time.main(["frame-time.py", "run", "--variant", "megaton-target-b-single",
                                    "--dir", out, "--converter", converter, "--engine", engine, "--f2", f2])
            self.assertEqual(code, 0)
            data = read_json(os.path.join(out, frame_time.RESULT_FILE))
            self.assertIn("no converted layer", data["skipped"])

    def test_the_frame_taker_runs_over_the_tb_definitions(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, f2, converter, engine = fake_variant(tmp)
            code = subprocess.call(
                [sys.executable, "-I", os.path.join(HERE, "abwrap.py"), "take-shots.py",
                 "--variant", "megaton-target-b-single", "--dir", out, "--converter", converter,
                 "--engine", engine, "--f2", f2],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            # Some viewpoints have no reference in the fake placements: exit 1, frames still listed.
            self.assertEqual(code, 1)
            shots = read_json(os.path.join(out, "ab-shots", "shots.json"))
            ids = [s["id"] for s in shots]
            self.assertEqual(ids, ["gate", "bomb", "crater", "level1", "moriarty"])
            by = {s["id"]: s for s in shots}
            self.assertEqual(by["gate"]["file"], "gate.png")
            self.assertEqual(by["gate"]["map"], "megaton.map")
            self.assertEqual(by["bomb"]["map"], "megaton.map")
            self.assertEqual(by["moriarty"]["file"], "moriarty.png")
            self.assertIsNone(by["crater"]["file"])
            self.assertTrue(os.path.isfile(os.path.join(out, "ab-shots", "gate.png")))


class Summary(unittest.TestCase):
    def test_the_summary_reads_what_is_there_and_names_no_home(self):
        home = os.path.expanduser("~")
        with tempfile.TemporaryDirectory() as tmp:
            root = os.path.join(tmp, "target-b")
            b = os.path.join(root, "megaton-target-b-single")
            a = os.path.join(root, "megaton-target-a")
            write(os.path.join(b, "tb-done"), "wall_s=12.5\nstages=build,engine,shots,frame-time\n")
            write(os.path.join(b, "timings.txt"), "total 3.0\n  1.5s map\n  2.0s total\n")
            write(os.path.join(b, "map-report.md"),
                  "# R\n\n## FID budget\n\n| map | tiles | walls | scenery |\n|---|---|---|---|\n"
                  "| megaton e0 | 12 / 4096 | 30 / 4096 | 40 / 4096 |\n\n"
                  "## Backdrop\n\n- elevation 0: 12 chunks of 256, 3.1 MiB\n\n## Other\n\nx\n")
            write(os.path.join(b, "mods", "mojave", "vault-mod.toml"), 'file = "megaton.map"\n')
            write(os.path.join(b, "engine-check", "summary.txt"),
                  "load megaton.map: exit 0; result: ok; script refusals 0; world diagnostics 0\n")
            write(os.path.join(b, "tb-frame-time.json"), json.dumps({
                "variant": "megaton-target-b-single", "map": "megaton.map", "paths": {
                    "reference": {"cuts": [], "ms_per_tick": 4.5, "load_s": 1.2, "failed": 0, "runs": 4,
                                  "digest": "d", "digest_unstable": False,
                                  "info": {"fallbacks": {}, "atlas_full": False, "backdrop": [], "errors": [], "gpu": None}}}}))
            write(os.path.join(a, "tb-failed"), "boom in %s/x\n" % tmp)
            write(os.path.join(a, "map-report.md"), "# R\n")
            engine = os.path.join(tmp, "engine-wave2a", "vault-platform")
            text = summarise.build(tbconf.parse(), root, engine, "", '"$F2_DIR"', repo=tmp, home=home)
            self.assertIn("| megaton-target-b-single | B (backdrop) |", text)
            self.assertIn("| megaton-target-b-single | 12.5 | 2.0 |", text)
            self.assertIn("| megaton e0 | 12 / 4,096 |", text)
            self.assertIn("#### Backdrop", text)
            self.assertIn("12 chunks of 256", text)
            self.assertNotIn("#### Other", text)
            self.assertIn("No backdrop or district section in map-report.md (Target A has none).", text)
            self.assertIn("FAILED: boom in", text)
            self.assertIn("| megaton-target-b-single | megaton.map | reference | 4.50 | 1.20 |", text)
            self.assertIn(
                'scripts/play.sh engine-wave2a/vault-platform "$F2_DIR" target-b/megaton-target-b-single '
                "megaton --viewport unlocked_widescreen",
                text,
            )
            self.assertNotIn(tmp, text)
            if home not in ("/", ""):
                self.assertNotIn(home, text)

    def test_scrub_and_shown(self):
        self.assertEqual(summarise.scrub("/r/x /r /h/a/b", "/r", "/h/a"), "x . $HOME/b")
        self.assertEqual(summarise.shown("/r/out/v", "/r", "/h/a"), "out/v")
        self.assertEqual(summarise.shown("/h/a/f2", "/r", "/h/a"), "$HOME/f2")
        self.assertEqual(summarise.shown("$F2_DIR", "/r", "/h/a"), "$F2_DIR")

    def test_sections_are_found_by_heading(self):
        report = "# T\n## A\nx\n## Backdrop chunks\nrow\n### sub\nmore\n## Districts\nd\n"
        found = summarise.sections_named(report, summarise.SECTION_WORDS)
        self.assertEqual([h for h, _ in found], ["Backdrop chunks", "Districts"])
        self.assertIn("### sub", found[0][1])
        self.assertEqual(found[1][1], "d")


V2_TEXT = (
    "group g base=b\n"
    "variant va group=g layer=l target=b\n"
    "variant vb group=g layer=l target=b\n"
    "sheet s file=s.png title=\"A sheet\"\n"
)


class V2Conf(unittest.TestCase):
    def test_the_checked_in_v2_file_builds_only_the_two_single_map_layers(self):
        conf = tbconf.parse(v2.V2_CONF)
        self.assertEqual([v["name"] for v in conf.variants], ["mart-target-b", "megaton-target-b-single"])
        self.assertEqual({v["target"] for v in conf.variants}, {"b"})
        for v_ in conf.variants:
            self.assertTrue(os.path.isfile(os.path.join(tbconf.ROOT, v_["layer"])), v_["layer"])
        self.assertEqual([x["file"] for x in conf.sheets],
                         ["megaton-fade-and-gate.png", "mart-fade-kerb-protectron.png"])
        rows = {x["name"]: [shot["id"] for shot in conf.shots if shot["sheet"] == x["name"]] for x in conf.sheets}
        self.assertEqual(rows["megaton-fade-and-gate"], ["bar", "gate", "crater", "ramp"])
        self.assertEqual(rows["mart-fade-kerb-protectron"], ["shelf", "kerb", "upper", "pod", "active"])
        fades = [shot["id"] for shot in conf.shots if shot["fade"]]
        self.assertEqual(fades, ["bar", "shelf"])
        self.assertTrue(all(shot["prefer"] == "up" for shot in conf.shots if shot["fade"]))
        for shot in conf.shots:
            if shot["prelude"]:
                self.assertTrue(os.path.isfile(os.path.join(tbconf.ROOT, shot["prelude"])))
        self.assertTrue(conf.walks_of("megaton") and conf.walks_of("mart"))
        # every scenario names a variant of the file
        for path in v2.scenario_files():
            spec = read_json(path)
            # (the Rivet City scenario belongs to the third pass: skipped here)
            if spec["variant"] != "rivet-city-b":
                self.assertIn(spec["variant"], [v_["name"] for v_ in conf.variants], path)

    def test_the_split_layer_is_kept_but_not_in_the_v2_file(self):
        self.assertTrue(os.path.isfile(os.path.join(tbconf.ROOT, "slices", "fo3", "megaton-b-split.layer.toml")))
        self.assertNotIn("megaton-target-b-split", [v_["name"] for v_ in tbconf.parse(v2.V2_CONF).variants])

    def test_shot_errors_name_the_line(self):
        for extra, needle in [
            ("shot s a variant=va map=m.map elev=0 label=x", "exactly one of near= and hex="),
            ("shot s a variant=va map=m.map elev=0 near=x hex=1", "exactly one of near= and hex="),
            ("shot s a variant=va map=m.map near=x", "needs elev="),
            ("shot s a variant=va map=m.map elev=0 near=x prefer=left", "prefer= is first or up"),
            ("shot zz a variant=va map=m.map elev=0 near=x", "unknown sheet zz"),
            ("shot s a variant=nope map=m.map elev=0 near=x", "unknown variant nope"),
            ("sheet s2", "needs file="),
        ]:
            with self.assertRaises(tbconf.ConfError) as raised:
                tbconf.parse_text(V2_TEXT + extra + "\n", "t.conf")
            self.assertIn(needle, str(raised.exception))
        conf = tbconf.parse_text(V2_TEXT + "shot s a variant=va map=m.map elev=1 hex=77 label=L fade=yes\n")
        self.assertEqual((conf.shots[0]["hex"], conf.shots[0]["near"], conf.shots[0]["label"]), (77, None, "L [fade check]"))

    def test_the_variants_table_takes_a_conf(self):
        out = subprocess.run(
            [sys.executable, "-I", os.path.join(HERE, "tbconf.py"), "variants", "--conf", "scripts/tb/variants-v2.conf"],
            stdout=subprocess.PIPE, universal_newlines=True, check=True,
        ).stdout.splitlines()
        self.assertEqual([l.split("\t")[0] for l in out], ["mart-target-b", "megaton-target-b-single"])
        self.assertEqual(out[0].split("\t")[3], "out/fix3/mart")


class V2Tools(unittest.TestCase):
    def test_parse_interact_keeps_colons_in_step_names(self):
        text = (
            "moriarty: 90 input records, engine exit 0\n"
            "DONE  1 setup: \n"
            "PASS  2 terminal: Exit: screen map (want map)\n"
            "FAIL  3 talk to Gob: gvar X: no change\n"
            "        click on x at (1, 2)\n"
            "moriarty: FAIL (1 failed); frames and logs in out/x\n"
        )
        got = v2.parse_interact(text, ["setup", "terminal: Exit", "talk to Gob"])
        self.assertEqual([(x["verdict"], x["n"], x["label"]) for x in got["steps"]],
                         [("DONE", 1, "setup"), ("PASS", 2, "terminal: Exit"), ("FAIL", 3, "talk to Gob")])
        self.assertEqual(got["steps"][1]["detail"], "screen map (want map)")
        self.assertEqual((got["verdict"], got["failed"]), ("FAIL", 1))
        # Without the names the first colon splits.
        self.assertEqual(v2.parse_interact(text)["steps"][1]["label"], "terminal")

    def test_scenarios_run_on_the_build_they_name_and_skip_the_rest(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = os.path.join(tmp, "v2")
            write(os.path.join(root, "megaton-target-b-single", "map-placements.json"), "{}")
            files = []
            for name, variant in [("one", "megaton-target-b-single"), ("two", "mart-target-b"), ("three", None)]:
                path = os.path.join(tmp, name + ".json")
                spec = {"map": "a.map", "steps": [{"name": "s1", "do": "wait"}]}
                if variant:
                    spec["variant"] = variant
                write(path, json.dumps(spec))
                files.append(path)
            seen = []

            def runner(command):
                seen.append(command)
                return 1, "x: 3 input records, engine exit 0\nPASS  1 s1: ok\nx: FAIL (1 failed); frames\n"

            results = v2.run_scenarios(root, [], "conv", "eng", files, runner)
            by = {r["scenario"]: r for r in results}
            self.assertEqual(by["one"]["verdict"], "FAIL")
            self.assertEqual(by["one"]["steps"][0]["verdict"], "PASS")
            self.assertEqual(by["two"]["verdict"], "SKIPPED")
            self.assertIn("not built", by["two"]["note"])
            self.assertEqual(by["three"]["verdict"], "SKIPPED")
            self.assertEqual(len(seen), 1)
            self.assertIn("--layer", seen[0])
            self.assertTrue(os.path.isfile(os.path.join(root, "megaton-target-b-single", "tb-interact", "one.log")))
            # A second call for the other variant keeps the first's result.
            write(os.path.join(root, "mart-target-b", "map-placements.json"), "{}")
            again = v2.run_scenarios(root, ["mart-target-b"], "conv", "eng", files,
                                     lambda c: (0, "x: PASS (0 failed)\nPASS  1 s1: ok\n"))
            by = {r["scenario"]: r for r in again}
            self.assertEqual((by["one"]["verdict"], by["two"]["verdict"]), ("FAIL", "PASS"))
            self.assertEqual(len(by["two"]["steps"]), 1)
            on_disk = read_json(os.path.join(root, "tb-interact.json"))
            self.assertEqual(len(on_disk), 3)
            # Steps but no total line (the harness died) is a failure, not a pass.
            died = v2.run_scenarios(root, ["mart-target-b"], "conv", "eng", files,
                                    lambda c: (0, "PASS  1 s1: ok\n"))
            two = {r["scenario"]: r for r in died}["two"]
            self.assertEqual(two["verdict"], "FAIL")
            self.assertIn("no verdict line", two["note"])

    def test_a_shot_is_a_teleport_scenario_with_the_prelude_first(self):
        shot = {"map": "m.map", "elev": 1, "near": "a|b", "hex": None, "prefer": "up"}
        spec = v2.shot_scenario(shot, [{"do": "calm"}])
        self.assertEqual((spec["map"], spec["elevation"], spec["pause_at_start"]), ("m.map", 1, True))
        self.assertEqual(spec["steps"][0], {"do": "calm"})
        self.assertEqual((spec["steps"][-1]["do"], spec["steps"][-1]["near"], spec["steps"][-1]["prefer"]),
                         ("recentre", "a|b", "up"))
        by_hex = v2.shot_scenario(dict(shot, near=None, hex=77), [])
        self.assertEqual(by_hex["steps"][0]["hex"], 77)
        self.assertNotIn("near", by_hex["steps"][0])

    def test_frames_are_taken_where_the_reference_is_placed_and_cells_are_labelled_where_not(self):
        conf = tbconf.parse_text(
            V2_TEXT
            + "shot s here variant=va map=megaton.map elev=0 near=editor:LucasSimmsRef label=Here\n"
            + "shot s gone variant=va map=megaton.map elev=0 near=fallout3.esm:ffffff needs=fallout3.esm:ffffff label=Gone\n"
            + "shot s hexed variant=va map=megaton.map elev=0 hex=5 label=Hexed\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            before, after = os.path.join(tmp, "before"), os.path.join(tmp, "after")
            write(os.path.join(after, "va", "map-placements.json"), json.dumps(FAKE_PLACEMENTS))
            # `before` has no build of va at all.

            def runner(command):
                out = command[command.index("--out") + 1]
                write(os.path.join(out, "01-stand-for-the-frame.png"), "png")
                write(os.path.join(out, "00-start.png"), "png")
                return 0, "DONE  1 stand for the frame: \n"

            results = v2.run_shots(conf, after, before, [], "conv", "eng", runner)
            by = {(r["id"], r["column"]): r for r in results}
            self.assertEqual(by[("here", "after")]["file"], os.path.join("sheet-frames", "s", "here-after.png"))
            self.assertTrue(os.path.isfile(os.path.join(after, by[("here", "after")]["file"])))
            self.assertEqual(by[("here", "before")]["error"], "not built")
            self.assertIn("not placed in this build", by[("gone", "after")]["error"])
            self.assertIsNone(by[("hexed", "after")]["error"])
            # Sheets: rows in order, before then after, grey labelled cells.
            title, pictures = v2.contact_arguments(conf, conf.sheets[0], after, results)
            self.assertEqual(title, "A sheet")
            labels = [p.split("=", 1)[0] for p in pictures]
            self.assertEqual(labels, [
                "before | Here (no frame)", "after | Here",
                "before | Gone (no frame)", "after | Gone (not placed)",
                "before | Hexed (no frame)", "after | Hexed"])
            commands = []
            code = v2.run_sheets(conf, after, "conv", lambda c: (commands.append(c) or (0, "")))
            self.assertEqual(code, 0)
            self.assertEqual(commands[0][:2], ["conv", "contact"])
            self.assertIn("2", commands[0])
            self.assertEqual(commands[0][commands[0].index("--out") + 1], os.path.join(after, "s.png"))
            # --only leaves the others' results in shots.json.
            v2.run_shots(conf, after, before, ["nope"], "conv", "eng", runner)
            self.assertEqual(len(read_json(os.path.join(after, "sheet-frames", "shots.json"))), 6)

    def test_a_failed_teleport_is_no_frame(self):
        conf = tbconf.parse_text(V2_TEXT + "shot s a variant=va map=m.map elev=0 hex=5 label=A\n")
        with tempfile.TemporaryDirectory() as tmp:
            write(os.path.join(tmp, "va", "map-placements.json"), json.dumps(FAKE_PLACEMENTS))
            results = v2.run_shots(conf, tmp, os.path.join(tmp, "none"), [], "c", "e",
                                   lambda c: (1, "FAIL  1 stand for the frame: no open hex near it\n"))
            after = [r for r in results if r["column"] == "after"][0]
            self.assertIsNone(after["file"])
            self.assertIn("could not stand there", after["error"])

    def test_provenance_flags_a_dirty_tree_and_a_stale_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*words):
                subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid"] + list(words),
                               cwd=tmp, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

            git("init", "-q")
            write(os.path.join(tmp, "a.txt"), "one")
            git("add", "a.txt")
            git("commit", "-q", "-m", "first")
            binary = os.path.join(tmp, "conv")
            write(binary, "x")
            now = int(subprocess.run(["git", "show", "-s", "--format=%ct", "HEAD"], cwd=tmp,
                                     stdout=subprocess.PIPE, universal_newlines=True).stdout)
            os.utime(binary, (now + 60, now + 60))
            data = v2.provenance(tmp, binary)
            self.assertTrue(data["tree_clean"])
            self.assertFalse(data["stale"])
            line = v2.provenance_line(data)
            self.assertIn("Built from commit %s, tree clean: yes." % data["commit"], line)
            self.assertNotIn("STALE", line)
            # An untracked file does not dirty it; a modified tracked one does.
            write(os.path.join(tmp, "untracked.txt"), "u")
            self.assertTrue(v2.provenance(tmp, binary)["tree_clean"])
            write(os.path.join(tmp, "a.txt"), "two")
            dirty = v2.provenance(tmp, binary)
            self.assertFalse(dirty["tree_clean"])
            self.assertEqual(dirty["dirty"], ["a.txt"])
            self.assertIn("tree clean: no. tracked files modified: a.txt", v2.provenance_line(dirty))
            # A binary older than the commit is stale; a missing one too.
            os.utime(binary, (now - 3600, now - 3600))
            stale = v2.provenance(tmp, binary)
            self.assertTrue(stale["stale"])
            self.assertIn("STALE BINARY", v2.provenance_line(stale))
            self.assertTrue(v2.provenance(tmp, os.path.join(tmp, "missing"))["stale"])
            # Not a repository.
        self.assertIn("unknown", v2.provenance_line({"commit": None}))

    def test_recentre_prefers_the_hex_farthest_from_the_camera(self):
        harness = interact.Harness.__new__(interact.Harness)
        # stand hexes: hex_ref y is -12 * (x // 2) + 12 * r with x = 199 - h % 200
        near, far = 20100, 20100 - 200 * 3
        harness.resolve = lambda ref: ({}, {"stand": [near, far]}) if ref == "a" else (_ for _ in ()).throw(LookupError("no " + ref))
        harness.entry_hex = lambda: 4242
        self.assertEqual(harness.near_hex("a"), near)
        self.assertEqual(harness.near_hex("a", "up"), far)
        self.assertEqual(harness.near_hex("zz|a", "first"), near)
        self.assertEqual(harness.near_hex("entry"), 4242)
        with self.assertRaises(LookupError) as raised:
            harness.near_hex("x|y")
        self.assertIn("no x", str(raised.exception))
        self.assertIn("no y", str(raised.exception))


class V2Summary(unittest.TestCase):
    def test_the_v2_summary_has_every_part_and_no_camera_follow(self):
        home = os.path.expanduser("~")
        conf = tbconf.parse(v2.V2_CONF)
        with tempfile.TemporaryDirectory() as tmp:
            root, before = os.path.join(tmp, "target-b-v2"), os.path.join(tmp, "target-b")
            report = (
                "# R\n\n## FID budget\n\n| map | tiles | walls | scenery |\n|---|---|---|---|\n"
                "| megaton e0 | 12 / 4096 | 30 / 4096 | 40 / 4096 |\n| total | 12 / 4096 | 30 / 4096 | 40 / 4096 |\n\n"
                "## Target B\n\n### Map `maps/megaton.map`\n\n- elevation 0: painted 3 references\n"
                "- interaction: 4 shown interactive objects\n- **interaction check: 1 problems**\n  - ref 1: no approach\n"
                "- routes: 9 destinations connected, 2 canonical ramps, 1 collapsed\n\n"
                "### Backdrop `megaton`\n\n12 chunks\n\n## Routes check\n\nreachable 100 %\n\n## Other\n\nx\n")
            after_dir = os.path.join(root, "megaton-target-b-single")
            write(os.path.join(after_dir, "map-report.md"), report)
            write(os.path.join(after_dir, "tb-done"), "wall_s=60.0\nstages=build,engine\n")
            write(os.path.join(after_dir, "mods", "mojave", "vault-mod.toml"),
                  '[[maps]]\nfile = "megaton.map"\n[[maps]]\nfile = "crater.map"\n')
            write(os.path.join(before, "megaton-target-b-single", "map-report.md"),
                  report.replace("12 / 4096", "0 / 4096"))
            write(os.path.join(before, "megaton-target-b-single", "tb-done"), "wall_s=48.0\n")
            interact_results = [
                {"scenario": "moriarty", "variant": "megaton-target-b-single", "map": "moriarty.map", "exit": 0,
                 "verdict": "FAIL", "failed": 1, "note": "",
                 "steps": [{"verdict": "PASS", "n": 1, "label": "talk", "detail": "screen dialog"},
                           {"verdict": "FAIL", "n": 2, "label": "reply: one", "detail": "no change"}]},
                {"scenario": "mart", "variant": "mart-target-b", "map": "sdmartin.map", "exit": None,
                 "verdict": "SKIPPED", "failed": None, "note": "mart-target-b is not built under target-b-v2", "steps": []},
            ]
            shots = [{"sheet": "megaton-fade-and-gate", "id": "bar", "column": "before", "file": "f.png", "error": None},
                     {"sheet": "megaton-fade-and-gate", "id": "bar", "column": "after", "file": None,
                      "error": "could not stand there"}]
            prov = {"commit": "a" * 40, "commit_time": 100, "tree_clean": True, "dirty": [],
                    "converter": "target/debug/mojave-convert", "converter_built": 200, "stale": False}
            engine = os.path.join(tmp, "target", "engine-wave2a", "vault-platform")
            text = summarise.build(conf, root, engine, "", '"$HOME/games/fallout2"', repo=tmp, home=home,
                                   v2={"provenance": prov, "interact": interact_results, "shots": shots,
                                       "before_root": before})
            self.assertIn("Built from commit %s, tree clean: yes." % ("a" * 40), text)
            self.assertIn("| megaton-target-b-single | 48.0 / 60.0 | 0 / 12 | 30 / 30 | 40 / 40 |", text)
            self.assertIn("## Routes", text)
            self.assertIn("- routes: 9 destinations connected, 2 canonical ramps, 1 collapsed", text)
            self.assertIn("#### Routes check", text)
            self.assertIn("## Interaction report", text)
            self.assertIn("- **interaction check: 1 problems**", text)
            self.assertIn("| moriarty | megaton-target-b-single | 2 (2 checked) | FAIL (1 failed) |", text)
            self.assertIn("  - FAIL 2 reply: one: no change", text)
            self.assertIn("skipped: mart-target-b is not built", text)
            self.assertIn("after: empty (could not stand there)", text)
            play = [l for l in text.splitlines() if l.startswith("scripts/play.sh")]
            self.assertEqual(play, [
                'scripts/play.sh target/engine-wave2a/vault-platform "$HOME/games/fallout2" '
                "target-b-v2/megaton-target-b-single megaton --viewport unlocked_widescreen --zoom 0.75"])
            self.assertIn("Other maps of `megaton-target-b-single`", text)
            self.assertNotIn("--camera-follow", text)
            self.assertNotIn(tmp, text)
            if home not in ("/", ""):
                self.assertNotIn(home, text)
            # A stale binary and a dirty tree are on the line.
            prov.update(tree_clean=False, dirty=["x.rs"], stale=True)
            text = summarise.build(conf, root, engine, "", '"$F2_DIR"', repo=tmp, home=home,
                                   v2={"provenance": prov, "interact": [], "shots": [], "before_root": None})
            self.assertIn("tree clean: no. tracked files modified: x.rs", text)
            self.assertIn("STALE BINARY", text)
            self.assertIn("No scripted interaction results", text)

    def test_bullet_blocks_group_the_lines_under_their_heading(self):
        report = "## A\n- routes: 1\n  - sub\n- other\n## B\n- routes: 2\n"
        self.assertEqual(summarise.bullet_blocks(report, ("route",)),
                         [("A", ["- routes: 1", "  - sub"]), ("B", ["- routes: 2"])])


V3_CONF = os.path.join(HERE, "variants-v3.conf")

V3_REPORT = (
    "# R\n\n## FID budget\n\n| map | tiles | walls | scenery |\n|---|---|---|---|\n"
    "| rivet e0 | 12 / 4096 | 30 / 4096 | 40 / 4096 |\n| total | 12 / 4096 | 30 / 4096 | 40 / 4096 |\n\n"
    "## Target B\n\n### Map `maps/rivet.map`\n\n"
    "- elevation 0: floor mode: structure filter, 5 overhead and 3 support references excluded\n"
    "  - top contributors: deck plate 4, girder 2\n"
    "- elevation 0: edge-kerb lines 12, floorplate lines 3\n"
    "- elevation 0: fade floor: 900 fade pixels on 10 squares, 20 squares covered, 18 tiles (merged from 20 distinct) (cap 30)\n"
    "- elevation 1: fade floor: 90 fade pixels on 2 squares, 3 squares covered, 3 tiles (no merge) (cap 9)\n"
    "- under-floor tiles: 23 squares drawn with 21 tiles (20 new to the tile list)\n"
    "- interaction: 7 shown interactive objects; the pick clearance lowered 100 painted pixels over 2 of them (x); 1 still partly covered by painted geometry in front of them\n"
    "- interaction: wall hexes left to interactive objects 4, opened for an approach 3\n"
    "- **interaction check: 2 problems**\n  - ref 1: no approach\n\n"
    "### Map `maps/market.map`\n\n"
    "- elevation 0: fade floor: 5 fade pixels on 1 squares, 1 squares covered, 1 tiles (no merge) (cap 4)\n"
    "- under-floor tiles: 2 squares drawn with 2 tiles (2 new to the tile list)\n"
    "- interaction: 3 shown interactive objects; the pick clearance lowered 0 painted pixels over 0 of them (x); 0 still partly covered by painted geometry in front of them\n"
    "- interaction: 1 objects at least half hidden by painted geometry in front of them; x:\n\n"
    "## Other\n\nx\n")


class V3Conf(unittest.TestCase):
    def test_the_checked_in_v3_file_builds_the_three_layers(self):
        conf = tbconf.parse(V3_CONF)
        self.assertEqual([v["name"] for v in conf.variants],
                         ["megaton-target-b-single", "mart-target-b", "rivet-city-b"])
        for v_ in conf.variants:
            self.assertTrue(os.path.isfile(os.path.join(tbconf.ROOT, v_["layer"])), v_["layer"])
            self.assertEqual(v_["target"], "b")
        self.assertEqual([x["file"] for x in conf.sheets], ["megaton-v3.png", "mart-v3.png", "rivet-city-v3.png"])
        # Rivet City has no earlier build: one column; the other two compare.
        self.assertEqual([x["columns"] for x in conf.sheets],
                         [("before", "after"), ("before", "after"), ("after",)])
        rows = {x["name"]: [shot["id"] for shot in conf.shots if shot["sheet"] == x["name"]] for x in conf.sheets}
        self.assertEqual(rows["megaton-v3"], ["gate", "ramp", "crater", "catwalk", "bar", "supply"])
        self.assertEqual(rows["mart-v3"], ["shelf", "lower", "protectron"])
        self.assertEqual(rows["rivet-city-v3"], ["market", "middeck", "upperdk", "flight"])
        for shot in conf.shots:
            self.assertTrue(shot["near"] or shot["hex"] is not None, shot["id"])
        self.assertTrue(conf.walks_of("megaton") and conf.walks_of("mart"))
        for group in conf.groups:
            self.assertTrue(conf.groups[group]["base"])
        for path in v2.scenario_files():
            spec = read_json(path)
            self.assertIn(spec["variant"], [v_["name"] for v_ in conf.variants], path)

    def test_a_sheet_may_have_one_column(self):
        conf = tbconf.parse_text(V2_TEXT.replace('title="A sheet"', 'title="A sheet" columns=after'))
        self.assertEqual(conf.sheets[0]["columns"], ("after",))
        with self.assertRaises(tbconf.ConfError):
            tbconf.parse_text(V2_TEXT.replace('title="A sheet"', "columns=left"))

    def test_a_one_column_sheet_takes_only_the_after_frames(self):
        conf = tbconf.parse_text(
            V2_TEXT.replace('title="A sheet"', 'title="A sheet" columns=after')
            + "shot s here variant=va map=megaton.map elev=0 near=editor:LucasSimmsRef label=Here\n"
            + "shot s hexed variant=va map=megaton.map elev=0 hex=5 label=Hexed\n")
        with tempfile.TemporaryDirectory() as tmp:
            before, after = os.path.join(tmp, "before"), os.path.join(tmp, "after")
            write(os.path.join(after, "va", "map-placements.json"), json.dumps(FAKE_PLACEMENTS))
            seen = []

            def runner(command):
                seen.append(command)
                out = command[command.index("--out") + 1]
                write(os.path.join(out, "01-stand-for-the-frame.png"), "png")
                return 0, "DONE  1 stand for the frame: \n"

            results = v2.run_shots(conf, after, before, [], "conv", "eng", runner)
            self.assertEqual({r["column"] for r in results}, {"after"})
            self.assertEqual(len(seen), 2)
            title, pictures = v2.contact_arguments(conf, conf.sheets[0], after, results)
            self.assertEqual([p.split("=", 1)[0] for p in pictures], ["Here", "Hexed"])
            commands = []
            v2.run_sheets(conf, after, "conv", lambda c: (commands.append(c) or (0, "")))
            self.assertEqual(commands[0][commands[0].index("--columns") + 1], "1")

    def test_the_shell_script_takes_v3(self):
        shell = os.path.join(tbconf.ROOT, "scripts", "target-b.sh")
        done = subprocess.run(["bash", shell, "--v3", "--dry-run", "--force", "--skip-engine"], capture_output=True, text=True,
                              env=dict(os.environ, AB_BIN="/nowhere/mojave-convert"), timeout=60, cwd=tbconf.ROOT)
        self.assertEqual(done.returncode, 0, done.stderr)
        for name in ("megaton-target-b-single", "mart-target-b", "rivet-city-b"):
            self.assertIn("== %s (target b): out/target-b-v3/%s" % (name, name), done.stdout)
        self.assertIn("summarise.py", done.stdout)
        self.assertIn("--v3", done.stdout)
        self.assertIn("--before-root", done.stdout)
        self.assertIn("out/target-b-v2", done.stdout)
        self.assertNotIn("v2.py provenance", done.stdout)
        # --v2 still means the second pass.
        done = subprocess.run(["bash", shell, "--v2", "--dry-run", "--force", "--skip-engine"], capture_output=True, text=True,
                              env=dict(os.environ, AB_BIN="/nowhere/mojave-convert"), timeout=60, cwd=tbconf.ROOT)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("v2.py provenance", done.stdout)
        self.assertNotIn("rivet-city-b", done.stdout)


class V3Summary(unittest.TestCase):
    def test_floor_lines_under_floor_and_interaction_counts(self):
        blocks = summarise.floor_lines(V3_REPORT)
        self.assertEqual([h for h, _ in blocks], ["Map `maps/rivet.map`"])
        text = "\n".join(blocks[0][1])
        self.assertIn("structure filter, 5 overhead and 3 support", text)
        self.assertIn("  - top contributors: deck plate 4", text)
        self.assertIn("edge-kerb lines 12", text)
        self.assertNotIn("fade floor", text)
        self.assertEqual(summarise.floor_lines("# R\n- nothing here\n"), [])
        rows = summarise.under_floor(V3_REPORT)
        self.assertEqual(rows[0], ("maps/rivet.map", [(0, 18, 30), (1, 3, 9)], (23, 21, 20)))
        self.assertEqual(rows[1], ("maps/market.map", [(0, 1, 4)], (2, 2, 2)))
        counts = summarise.interaction_counts(V3_REPORT)
        self.assertEqual(counts["shown interactive objects"], 10)
        self.assertEqual(counts["still partly covered"], 1)
        self.assertEqual(counts["at least half hidden"], 1)
        self.assertEqual(counts["interaction check problems"], 2)
        self.assertEqual(counts["wall hexes opened for an approach"], 3)

    def test_the_v3_summary_has_its_sections_and_the_three_play_commands(self):
        home = os.path.expanduser("~")
        conf = tbconf.parse(V3_CONF)
        with tempfile.TemporaryDirectory() as tmp:
            root, before = os.path.join(tmp, "target-b-v3"), os.path.join(tmp, "target-b-v2")
            for name, stem in (("rivet-city-b", "rivet"), ("megaton-target-b-single", "megaton"), ("mart-target-b", "sdmart")):
                write(os.path.join(root, name, "mods", "mojave", "vault-mod.toml"),
                      '[[maps]]\nfile = "%s.map"\n[[maps]]\nfile = "other.map"\n' % stem)
            write(os.path.join(root, "rivet-city-b", "map-report.md"), V3_REPORT)
            write(os.path.join(root, "rivet-city-b", "tb-done"), "wall_s=100.0\n")
            write(os.path.join(root, "mart-target-b", "map-report.md"), "# R\n\n## Target B\n\n### Map `maps/a.map`\n\n- x\n")
            prov = {"commit": "b" * 40, "commit_time": 100, "tree_clean": True, "dirty": [],
                    "converter": "target/release/mojave-convert", "converter_built": 200, "stale": False}
            engine = os.path.join(tmp, "target", "engine-wave2a", "target", "release", "vault-platform")
            f2 = '"$HOME/games/fallout2"'
            text = summarise.build(conf, root, engine, "", f2, repo=tmp, home=home,
                                   v2={"provenance": prov, "interact": [], "shots": [], "before_root": before, "v3": True})
            self.assertTrue(text.startswith("# Target B, third pass: summary"))
            self.assertIn("Built from commit %s, tree clean: yes." % ("b" * 40), text)
            self.assertIn("## Floor mode and structure filter", text)
            self.assertIn("top contributors: deck plate 4", text)
            self.assertIn("Not present in `map-report.md`", text)  # the Mart's report has none
            self.assertIn("| rivet-city-b | maps/rivet.map | e0 18 / 30; e1 3 / 9 | 23 | 21 | 20 |", text)
            self.assertIn("| rivet-city-b | maps/market.map | e0 1 / 4 | 2 | 2 | 2 |", text)
            self.assertIn("## Interaction report counts", text)
            self.assertIn("| rivet-city-b | 10 | 2 | 1 | 1 | 2 | 3 |", text)
            self.assertIn("columns before / after", text)
            self.assertIn("columns after", text)
            play = [l for l in text.splitlines() if l.startswith("scripts/play.sh")]
            self.assertEqual(len(play), 3)
            for l, stem, name in zip(play, ("megaton", "sdmart", "rivet"),
                                     ("megaton-target-b-single", "mart-target-b", "rivet-city-b")):
                self.assertEqual(l, 'scripts/play.sh target/engine-wave2a/target/release/vault-platform '
                                    '"$HOME/games/fallout2" target-b-v3/%s %s --viewport unlocked_widescreen --zoom 0.75' % (name, stem))
            self.assertNotIn(tmp, text)
            if home not in ("/", ""):
                self.assertNotIn(home, text)
            # The second pass's summary is unchanged by all this.
            old = summarise.build(tbconf.parse(v2.V2_CONF), root, engine, "", f2, repo=tmp, home=home,
                                  v2={"provenance": prov, "interact": [], "shots": [], "before_root": None})
            self.assertTrue(old.startswith("# Target B, second pass: summary"))
            self.assertNotIn("## Floor mode and structure filter", old)

    def test_refresh_provenance_rewrites_only_that_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "summary.md")
            original = "# T\n\nBuilt from commit %s, tree clean: no. old words.\n\n## A\n\nBuilt from commit not on its own line\nrest\n" % ("c" * 40)
            write(path, original)
            self.assertEqual(summarise.refresh_provenance(path, os.path.join(tmp, "nothing")), 0)
            text = read_text_of(path)
            lines = text.split("\n")
            self.assertEqual([l for i, l in enumerate(lines) if i != 2], [l for i, l in enumerate(original.split("\n")) if i != 2])
            self.assertTrue(lines[2].startswith("Built from commit "))
            self.assertNotIn("old words", lines[2])
            self.assertIn("STALE BINARY", lines[2])  # the converter is missing
            self.assertEqual(summarise.refresh_provenance(os.path.join(tmp, "none.md"), None), 1)
            write(path, "no such line\n")
            self.assertEqual(summarise.refresh_provenance(path, None), 1)


def read_text_of(path):
    with open(path, encoding="utf-8") as handle:
        return handle.read()


if __name__ == "__main__":
    unittest.main()
