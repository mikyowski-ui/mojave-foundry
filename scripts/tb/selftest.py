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


if __name__ == "__main__":
    unittest.main()
