"""Scripted interactions with real clicks and keys, replayed headless in the
Wave 2A engine, with a PASS/FAIL line per step.

    python3 -I scripts/tb/interact.py SCENARIO.json [--layer DIR] [--out DIR]
                                      [--engine FILE] [--converter FILE]
                                      [--no-frames] [--final-only]

SCENARIO is a JSON file (scripts/tb/scenarios/*.json): the output directory
of a build (`layer`, relative to the repo root; --layer overrides it), the
map the session starts on (`map`) and a list of `steps`. The harness builds
one input log (the engine's `--replay-inputs` format: pointer moves, button
presses, keys and ticks, as a player's session records them), replays it with
`--preview-map`, and checks each step's expectations against the run:

  - the variable changes the vault-debug inspector logs (F9 is kept on, and
    turned off only around map clicks, since the open inspector takes a left
    click in the map for itself);
  - the frame at the end of the step (the log replayed up to there), saved
    as <out>/<NN>-<step>.png.

Steps (each may carry "name", "wait" ticks after it, and "expect"):

  {"do": "wait", "wait": N}
  {"do": "key", "key": "Digit1"}            press and release a key
  {"do": "click", "target": REF}            left click on an object in
        command (arrow) mode: the engine's default action (talk to a
        person, use a terminal or door, open a container). With
        "menu": "talk"|"use"|"look"|"skill", the press is held until the
        action menu opens and the pointer moves down to that entry; with
        "skill": "lockpick"|"science"|..., the Skilldex row is then clicked
        (the action-menu path is not used by the shipped scenarios and was
        not shown to work; the "skill" step below was).
        "pause": true freezes the world (debug pause) while the pointer is
        aimed and clicked, so that a walking person stays under it; the
        world runs again right after the release. A scenario's
        "pause_at_start": true holds the world from the first frame until
        the first click (people stand where the map puts them).
  {"do": "skill", "skill": "lockpick", "target": REF}
        the S key (the Skilldex), a click on the skill's row, then a left
        click on the object with the skill's cursor
  {"do": "walk", "hex": H}                  left click on a hex in movement mode
  {"do": "walk_near", "target": REF}
        clicks along the shortest open way (`probe picks --from`, every
        sixth hex) from where the player stands to an open hex 2 to 4 steps
        from REF
  {"do": "walk_to_map", "map": "moriarty.map"}
        clicks along the converter's walk waypoints (`probe walk`, 6 hexes
        apart) from where the player stands to the nearest exit grid that
        leads to that map, then on the grid itself. Not reliable yet: the
        converter's walk model and the engine's paths differ, and the camera
        is assumed to stand on each waypoint (no scenario uses it).
  {"do": "calm"}  ("all": true: every critter of the map; "except": [REF]
        leaves those form keys standing)
        NOT A CLICK: the map's hostile people (map-placements.json) put
        down through the debugger, so that no fight starts
  {"do": "set_global", "global": NAME, "value": V}
        NOT A CLICK: a campaign global set through the debugger (quest
        state a test starts from, such as a running quest)
  {"do": "recentre", "near": REF}  or  {"do": "recentre", "hex": H}
        NOT A CLICK: a debug teleport of the player (to an open hex 2 to 4
        steps from REF, or to H), used to put the camera where the harness
        knows it is (the Home key then centres the view on the player).
        REF may be `REF|REF|...` (the first one placed on the map is used)
        or `entry` (the map's entry hex); "prefer": "up" takes, of the open
        hexes near REF, the one farthest from the camera (behind a wall or
        shelf that stands in front of REF), as the before/after sheets'
        fade checks do (scripts/tb/v2.py shots)

A REF is `editor:<EditorId>` or a form key (`fallout3.esm:003b46`), looked up
in the build's map-placements.json; click points come from
`mojave-convert probe picks` (the uncovered drawn pixel nearest the middle of
the sprite's anchor column, at the object's written position and frame: a
person who has walked away from it is missed, hence "pause").

The harness tracks the cursor mode (movement or command) and the camera (the
map's entry hex, then each walked-to or recentred hex); a step that changes
either some other way (a stray digit key on the map, a walk that stops
short) puts the later clicks off.

Expectations:

  {"screen": "dialog"}   the frame shows the full-screen dialogue interface
                         (the interface bar is gone); "map": the bar shows
  {"gvar": "PATTERN"}    a global named like PATTERN (fnmatch, names from the
                         layer's vault13.gam) changed during the step;
                         "to": V checks the new value
  {"vars": N}            at least N variable changes during the step
  {"no_gvar": "PATTERN"} no such global changed

--final-only: frames only for the last step (and those with a "screen"
expectation); the sheets' frame taker uses it. A scenario's optional
"variant" names the build (a variants.conf variant) it runs on; v2.py
scenarios reads it.

Exit status 0 when every check passes, 1 otherwise, 2 on a usage error.
Install paths come from the environment or the git-ignored gate.env
(F2_DIR); the engine defaults to target/engine-wave2a5/target/release/
vault-platform, the converter to target/release/mojave-convert.
"""
import fnmatch
import json
import os
import re
import struct
import subprocess
import sys
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
VIEW = (640, 380)


def gate_env():
    env = {}
    path = os.path.join(ROOT, "gate.env")
    if os.path.exists(path):
        for line in open(path, encoding="utf-8"):
            if "=" in line and not line.lstrip().startswith("#"):
                k, v = line.rstrip("\n").split("=", 1)
                env[k.strip()] = v.strip().strip('"')
    return env


def fnv(data):
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def hex_ref(h):
    c, r = h % 200, h // 200
    x = 199 - c
    return (48 * (x // 2) + 32 * (x % 2) + 16 * r, -12 * (x // 2) + 12 * r)


def screen_of(point, camera):
    rx, ry = hex_ref(camera)
    return (point[0] - rx + (VIEW[0] - 32) // 2, point[1] - ry + (VIEW[1] - 16) // 2)


def hex_screen(h, camera):
    rx, ry = hex_ref(h)
    return screen_of((rx + 16, ry + 8), camera)


def read_ppm(path):
    data = open(path, "rb").read()
    fields, i = [], 0
    while len(fields) < 4:
        while data[i:i + 1].isspace():
            i += 1
        j = i
        while not data[j:j + 1].isspace():
            j += 1
        fields.append(data[i:j])
        i = j
    w, h = int(fields[1]), int(fields[2])
    return w, h, data[i + 1:i + 1 + w * h * 3]


def write_png(path, w, h, rgb):
    raw = b"".join(b"\x00" + rgb[y * w * 3:(y + 1) * w * 3] for y in range(h))

    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body))

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
    open(path, "wb").write(png)


class Harness:
    def __init__(self, spec, layer, out, engine, converter, frames):
        self.spec, self.layer, self.out = spec, layer, out
        self.engine, self.converter, self.frames = engine, converter, frames
        env = gate_env()
        self.f2 = os.environ.get("F2_DIR") or env.get("F2_DIR")
        if not self.f2:
            raise SystemExit("error: F2_DIR is not set (gate.env or the environment)")
        self.mod = os.path.join(layer, "mods", "mojave")
        self.index = json.load(open(os.path.join(layer, "map-placements.json")))
        self.numbers = {m["number"]: m["stem"] for m in self.index["maps"]}
        self.gvars = []
        for line in open(os.path.join(self.mod, "data", "vault13.gam"), encoding="latin-1"):
            m = re.match(r"\s*([A-Za-z_][A-Za-z_0-9]*)\s*:?=\s*(-?\d+)\s*;", line)
            if m:
                self.gvars.append(m.group(1))
        self.picks_cache = {}
        self.lines, self.now, self.markers = [], 0, 0
        self.map = spec["map"]
        # The elevation the session's teleports and lookups use ("elevation"
        # in the scenario; the player is teleported onto it by `recentre`).
        self.elevation = int(spec.get("elevation", 0))
        self.camera = None
        # The elevation the engine's view shows: the map's entry elevation
        # at the start (`entry_elevation`); a debug teleport onto another
        # leaves it, so `recentre` presses the view's elevation keys
        # (PageUp, PageDown) once per level of difference.
        self.view_elevation = None
        self.mode = "move"
        self.f9 = False
        self.paused = False
        self.notes = []

    # ---- the log
    def push(self, rec):
        self.lines.append(json.dumps({"command_id": len(self.lines) + 1, **rec}, separators=(",", ":")))

    def ticks(self, n):
        for _ in range(n):
            self.now += 16
            self.push({"kind": "tick", "now_ms": self.now})

    def key(self, name):
        for pressed in (True, False):
            self.push({"kind": "key", "physical_key": name, "pressed": pressed, "repeat": False})

    def move(self, x, y):
        self.push({"kind": "pointer_moved", "x": x + 0.5, "y": y + 0.5})

    def button(self, name, pressed):
        self.push({"kind": "pointer_button", "button": name, "pressed": pressed})

    def debug(self, command):
        self.push({"kind": "debug", "command": command})
        self.markers += 1
        if command.get("op") == "set_paused":
            self.paused = command["on"]

    def marker(self):
        # A debug record the replay logs ("debug command applied") that
        # changes nothing: the pause as it stands.
        self.debug({"op": "set_paused", "on": self.paused})
        return self.markers

    def set_f9(self, on):
        if self.f9 != on:
            self.key("F9")
            self.f9 = on
            self.ticks(1)

    def set_mode(self, mode):
        # Out of combat a right click toggles movement and command mode.
        if self.mode != mode:
            self.button("Right", True)
            self.button("Right", False)
            self.ticks(1)
            self.mode = mode

    # ---- lookups
    def stem(self):
        return self.map[:-4]

    def picks(self, start=None):
        key = (self.map, start)
        if key not in self.picks_cache:
            cmd = [self.converter, "probe", "picks", "--f2", self.f2, "--json", self.mod, self.map]
            if start is not None:
                cmd += ["--from", str(start)]
            out = subprocess.run(cmd, capture_output=True, text=True, check=True).stdout
            self.picks_cache[key] = {(o["elevation"], o["id"]): o for o in map(json.loads, out.splitlines())}
        return self.picks_cache[key]

    def resolve(self, ref, start=None):
        stem = self.stem()
        for p in self.index["placed"]:
            if p["map"] != stem or p.get("hidden"):
                continue
            hit = (ref.startswith("editor:") and ref[7:] in (p.get("editor_id"), p.get("base_editor_id"))) \
                or p.get("reference") == ref
            if not hit:
                continue
            ids = p.get("piece_ids") or [p.get("object_id")]
            for i in ids:
                o = self.picks(start).get((self.elevation, i))
                if o:
                    return p, o
        raise LookupError(f"{ref} is not placed on {self.map} elevation {self.elevation}")

    def near_hex(self, near, prefer="first"):
        """An open hex 2 to 4 steps from the first of `REF|REF|...` that is
        placed on the map (`entry`: the map's entry hex). prefer "up": of
        those hexes the one highest on the screen, i.e. farthest from the
        camera, which is behind what stands in front of the reference."""
        problems = []
        for ref in near.split("|"):
            if ref == "entry":
                return self.entry_hex()
            try:
                _, obj = self.resolve(ref)
            except LookupError as e:
                problems.append(str(e))
                continue
            if obj["stand"]:
                if prefer == "up":
                    return min(obj["stand"], key=lambda h: (hex_ref(h)[1], h))
                return obj["stand"][0]
            problems.append(f"{ref}: no open hex near it")
        raise LookupError("; ".join(problems))

    # ---- steps
    def click(self, step):
        placed, obj = self.resolve(step["target"])
        if obj["click"] is None:
            raise LookupError(f"{step['target']}: no drawn pixel the pick test takes")
        x, y = screen_of(obj["click"], self.camera)
        if not (0 <= x < VIEW[0] and 0 <= y < VIEW[1] - 1):
            raise LookupError(f"{step['target']}: click point ({x}, {y}) is off the view; recentre first")
        self.notes.append(f"click on {step['target']} (object {obj['id']}, hex {obj['hex']}) at ({x}, {y})")
        pause = step.get("pause") or self.held
        if step.get("pause") and not self.held:
            self.debug({"op": "set_paused", "on": True})
        self.held = False
        self.set_f9(False)
        # The pointer is over the map before the right click that sets the
        # mode (a right click elsewhere does not reach the map).
        self.move(x, y)
        self.ticks(1)
        self.set_mode("arrow")
        self.button("Left", True)
        menu = step.get("menu")
        if menu:
            # The action menu opens after a 250 ms hold; each move of more
            # than 10 pixels down highlights the next entry.
            self.ticks(20)
            entries = {"critter": ["talk", "look", "inventory", "skill", "cancel"]}.get(
                placed["kind"], ["use", "look", "inventory", "skill", "cancel"])
            for k in range(entries.index(menu)):
                self.move(x, y + 11 * (k + 1))
                self.ticks(2)
        self.button("Left", False)
        self.ticks(1)
        if pause:
            self.debug({"op": "set_paused", "on": False})
        if menu == "skill":
            rows = ["sneak", "lockpick", "steal", "traps", "first aid", "doctor", "science", "repair"]
            row = rows.index(step["skill"])
            self.ticks(10)
            self.move(509, 66 + 36 * row)
            self.ticks(1)
            self.button("Left", True)
            self.button("Left", False)
        self.set_f9(True)

    def skill(self, step):
        """The Skilldex (the S key), the skill's row, then the target."""
        placed, obj = self.resolve(step["target"])
        if obj["click"] is None:
            raise LookupError(f"{step['target']}: no drawn pixel the pick test takes")
        x, y = screen_of(obj["click"], self.camera)
        if not (0 <= x < VIEW[0] and 0 <= y < VIEW[1] - 1):
            raise LookupError(f"{step['target']}: click point ({x}, {y}) is off the view; recentre first")
        rows = ["sneak", "lockpick", "steal", "traps", "first aid", "doctor", "science", "repair"]
        row = rows.index(step["skill"])
        self.notes.append(f"Skilldex {step['skill']} on {step['target']} (object {obj['id']}) at ({x}, {y})")
        self.set_f9(False)
        # S opens the Skilldex (as its bar button does); then the row.
        self.key("KeyS")
        self.ticks(10)
        self.move(509, 66 + 36 * row)
        self.ticks(2)
        self.button("Left", True)
        self.button("Left", False)
        self.ticks(30)
        self.move(x, y)
        self.ticks(2)
        self.button("Left", True)
        self.button("Left", False)
        self.ticks(1)
        # An accepted skill use returns the cursor to movement.
        self.mode = "move"
        self.set_f9(True)

    def walk(self, hex_):
        x, y = hex_screen(hex_, self.camera)
        if not (0 <= x < VIEW[0] and 0 <= y < VIEW[1] - 1):
            raise LookupError(f"hex {hex_} at ({x}, {y}) is off the view")
        self.set_f9(False)
        self.move(x, y)
        self.ticks(1)
        self.set_mode("move")
        self.button("Left", True)
        self.button("Left", False)
        self.ticks(1)
        self.set_f9(True)

    def walk_to_map(self, step, wait_per_hex=50):
        target = step["map"][:-4]
        out = subprocess.run([self.converter, "probe", "walk", self.mod, self.map, "--elevation",
                              str(self.elevation), "--hop", "6", "--from", str(self.camera)],
                             capture_output=True, text=True, check=True).stdout
        best = None
        for line in out.splitlines():
            m = re.match(r"exit (\d+) -> map (\d+) hex (\d+)(?: elevation (\d))?: (\d+) steps, waypoints \[(.*)\]", line)
            if m and self.numbers.get(int(m.group(2))) == target:
                cand = (int(m.group(5)), int(m.group(1)), int(m.group(3)), int(m.group(4) or 0),
                        [int(w) for w in m.group(6).split(",") if w.strip()])
                best = min(best, cand) if best else cand
        if not best:
            raise LookupError(f"no walk from {self.map} elevation {self.elevation} to {step['map']}")
        _, grid, arrival, elevation, waypoints = best
        # The waypoints run from the map's entry; start at the one nearest
        # the player (the camera), which the recentre put on the route.
        start = waypoints.index(self.camera) + 1 if self.camera in waypoints else 0
        for w in waypoints[start:]:
            self.walk(w)
            self.ticks(6 * wait_per_hex)
            self.camera = w
        self.notes.append(f"walked {len(waypoints[start:])} waypoints to exit grid {grid}")
        self.walk(grid)
        self.ticks(240)
        self.map, self.camera, self.elevation = step["map"], arrival, elevation
        # The engine shows the elevation the player arrives on.
        self.view_elevation = elevation
        self.picks_cache.pop(self.map, None)

    def walk_near(self, step, wait_per_hex=50):
        _, obj = self.resolve(step["target"], self.camera)
        if not obj.get("route"):
            raise LookupError(f"{step['target']}: no open way from hex {self.camera} to a hex near it")
        for w in obj["route"]:
            self.walk(w)
            self.ticks(6 * wait_per_hex)
            self.camera = w
        self.notes.append(f"walked {len(obj['route'])} waypoints to hex {self.camera} near {step['target']}")

    def entry_elevation(self):
        """The elevation whose walk report names the entry hex."""
        for e in range(3):
            out = subprocess.run([self.converter, "probe", "walk", self.mod, self.map, "--elevation", str(e)],
                                 capture_output=True, text=True).stdout
            if re.search(r"entry hex \d+", out):
                return e
        return 0

    def view_to(self, elevation):
        """Presses PageUp or PageDown until the view shows `elevation`."""
        if self.view_elevation is None:
            self.view_elevation = self.entry_elevation()
        diff = elevation - self.view_elevation
        for _ in range(abs(diff)):
            self.key("PageUp" if diff > 0 else "PageDown")
            self.ticks(2)
        if diff:
            self.notes.append(f"view elevation {self.view_elevation} -> {elevation} ({abs(diff)} x "
                              f"{'PageUp' if diff > 0 else 'PageDown'})")
        self.view_elevation = elevation

    def recentre(self, step):
        if "near" in step:
            hex_ = self.near_hex(step["near"], step.get("prefer", "first"))
        else:
            hex_ = step["hex"]
        self.debug({"op": "teleport_object", "object": 1, "hex": hex_, "elevation": self.elevation})
        self.ticks(2)
        self.view_to(self.elevation)
        # A debug teleport leaves the view; Home walks it to the player.
        self.key("Home")
        self.ticks(2)
        self.camera = hex_
        self.notes.append(f"recentre (debug teleport, not a click; then the Home key) to hex {hex_}")

    # ---- run
    def build(self):
        manifest = open(os.path.join(self.mod, "vault-mod.toml"), "rb").read()
        self.push({"kind": "surface", "width": 640, "height": 480})
        self.push({"kind": "mod_stack", "api": 1, "mods": [{"id": "mojave", "version": "0.1.0",
                   "manifest": "%016X" % fnv(manifest), "settings": {}}]})
        # "pause_at_start": the world held from the first frame, so that the
        # people stand where the map puts them until the first click.
        self.held = bool(self.spec.get("pause_at_start"))
        if self.held:
            self.debug({"op": "set_paused", "on": True})
        self.ticks(2)
        self.set_f9(True)
        self.ticks(int(self.spec.get("settle", 20)))
        self.camera = self.spec.get("camera") or self.entry_hex()
        plan = []
        for n, step in enumerate(self.spec["steps"]):
            begin = len(self.lines)
            start = self.marker()
            self.notes = []
            error = None
            try:
                kind = step["do"]
                if kind == "wait":
                    pass
                elif kind == "key":
                    self.key(step["key"])
                elif kind == "click":
                    self.click(step)
                elif kind == "skill":
                    self.skill(step)
                elif kind == "walk":
                    self.walk(step["hex"])
                    self.camera = step["hex"]
                elif kind == "walk_to_map":
                    self.walk_to_map(step)
                elif kind == "walk_near":
                    self.walk_near(step)
                elif kind == "recentre":
                    self.recentre(step)
                elif kind == "calm":
                    # NOT A CLICK: the map's hostile people put down through
                    # the debugger, so that no fight starts (a fight changes
                    # what a click does).
                    stem = self.stem()
                    every = step.get("all", False)
                    spared = set(step.get("except", []))
                    ids = sorted({i for p in self.index["placed"] if p["map"] == stem and "object_id" in p
                                  and p["reference"] not in spared
                                  and (p.get("hostile") or (every and p["kind"] == "critter"))
                                  for i in (p.get("piece_ids") or [p["object_id"]])})
                    for i in ids:
                        self.debug({"op": "set_hit_points", "object": i, "value": 0})
                    self.notes.append(f"{len(ids)} hostile people put down (debug, not a click)")
                elif kind == "set_global":
                    # NOT A CLICK: quest state set up through the debugger.
                    self.debug({"op": "set_global_var", "index": self.gvars.index(step["global"]),
                                "value": int(step["value"])})
                    self.notes.append(f"set {step['global']} = {step['value']} (debug, not a click)")
                else:
                    raise LookupError(f"unknown step kind {kind}")
            except (LookupError, ValueError, subprocess.CalledProcessError) as e:
                error = str(e)
            self.ticks(int(step.get("wait", 60)))
            end = self.marker()
            plan.append({"n": n, "step": step, "start": start, "end": end, "cut": len(self.lines), "begin": begin,
                         "f9": self.f9, "now": self.now,
                         "error": error, "notes": list(self.notes)})
        return plan

    def entry_hex(self):
        o = next(iter(self.picks().values()), None)
        out = subprocess.run([self.converter, "probe", "walk", self.mod, self.map], capture_output=True, text=True).stdout
        m = re.search(r"entry hex (\d+)", out)
        return int(m.group(1)) if m else (o["hex"] if o else 20100)

    def replay(self, lines, stem):
        log = os.path.join(self.out, stem + ".jsonl")
        open(log, "w").write("\n".join(lines) + "\n")
        open(os.path.join(self.layer, "load_order.toml"), "w").write('layers = ["mods/mojave"]\n')
        env = dict(os.environ)
        env["RUST_LOG"] = "info,vault_debug=debug"
        ppm = os.path.join(self.out, stem + ".ppm")
        r = subprocess.run([self.engine, "--replay-inputs", log, "--replay-frame", ppm, "--game-profile",
                            "fallout2", "--master-dat", os.path.join(self.f2, "master.dat"), "--critter-dat",
                            os.path.join(self.f2, "critter.dat"), "--mod-list", "load_order.toml",
                            "--preview-map", "maps/" + self.spec["map"], "--seed", str(self.spec.get("seed", 1))],
                           cwd=self.layer, env=env, capture_output=True, text=True, timeout=1800)
        open(os.path.join(self.out, stem + ".err"), "w").write(r.stderr)
        frame = None
        if os.path.exists(ppm):
            frame = read_ppm(ppm)
            write_png(os.path.join(self.out, stem + ".png"), *frame)
            os.remove(ppm)
        return r.returncode, r.stderr, frame


def segments(stderr, names):
    """Variable changes between debug markers: a list per marker gap."""
    out = [[]]
    for line in stderr.splitlines():
        try:
            rec = json.loads(line)
        except ValueError:
            continue
        msg = rec.get("fields", {}).get("message", "")
        if msg in ("debug command applied", "debug command refused"):
            out.append([])
        elif rec.get("target") == "vault_debug" and msg.startswith("tick"):
            for part in msg.splitlines()[1:]:
                m = re.match(r"\s*GVAR\[(\d+)\]: (-?\d+) -> (-?\d+)", part)
                if m:
                    i = int(m.group(1))
                    out[-1].append(("GVAR", names[i] if i < len(names) else f"GVAR{i}", int(m.group(2)), int(m.group(3))))
                elif re.match(r"\s*[LM]VAR\[", part):
                    out[-1].append(("VAR", part.strip(), 0, 0))
    return out


def screen_kind(frame, reference):
    if frame is None or reference is None:
        return "unknown"
    w, _, rgb = frame
    _, _, ref = reference
    start, end = 380 * w * 3, 480 * w * 3
    same = sum(1 for i in range(start, end, 9) if rgb[i:i + 3] == ref[i:i + 3])
    return "map" if same >= 0.8 * ((end - start) // 9) else "dialog"


def main():
    args = sys.argv[1:]
    if not args or args[0] in ("-h", "--help"):
        print(__doc__)
        return 2
    opt = {}
    rest = []
    i = 0
    while i < len(args):
        if args[i] in ("--layer", "--out", "--engine", "--converter"):
            opt[args[i][2:]] = args[i + 1]
            i += 2
        elif args[i] == "--no-frames":
            opt["no-frames"] = True
            i += 1
        elif args[i] == "--final-only":
            opt["final-only"] = True
            i += 1
        else:
            rest.append(args[i])
            i += 1
    spec = json.load(open(rest[0]))
    name = os.path.splitext(os.path.basename(rest[0]))[0]
    layer = os.path.join(ROOT, opt.get("layer") or spec["layer"])
    out = os.path.join(ROOT, opt.get("out") or os.path.join("out", "tb-interact", name))
    os.makedirs(out, exist_ok=True)
    env = gate_env()
    engine = opt.get("engine") or os.environ.get("TB_ENGINE") or env.get("TB_ENGINE") \
        or os.path.join(ROOT, "target/engine-wave2a5/target/release/vault-platform")
    converter = opt.get("converter") or os.path.join(ROOT, "target/release/mojave-convert")
    h = Harness(spec, layer, out, os.path.join(ROOT, engine), os.path.join(ROOT, converter),
                not opt.get("no-frames"))
    plan = h.build()
    code, stderr, _ = h.replay(h.lines, "run")
    finished = "replay finished" in stderr
    print(f"{name}: {len(h.lines)} input records, engine exit {code}{'' if finished else ', replay NOT finished'}")
    segs = segments(stderr, h.gvars)
    # The reference bar: the frame after the first settle.
    _, _, reference = h.replay(h.lines[:plan[0]["begin"]] if plan else h.lines, "00-start")
    failed = 0 if (code == 0 and finished) else 1
    for p in plan:
        step = p["step"]
        label = step.get("name") or step["do"]
        changes = [c for seg in segs[p["start"]:p["end"]] for c in seg]
        frame = None
        last = p is plan[-1]
        if (h.frames and (last or not opt.get("final-only"))) or any("screen" in e for e in step.get("expect", [])):
            # The frame without the inspector's panel: F9 off, one frame.
            cut = h.lines[:p["cut"]]
            if p["f9"]:
                k = len(cut)
                cut = cut + [
                    json.dumps({"command_id": k + 1, "kind": "key", "physical_key": "F9", "pressed": True, "repeat": False}),
                    json.dumps({"command_id": k + 2, "kind": "key", "physical_key": "F9", "pressed": False, "repeat": False}),
                    json.dumps({"command_id": k + 3, "kind": "tick", "now_ms": p["now"] + 16}),
                ]
            _, _, frame = h.replay(cut, f"{p['n'] + 1:02d}-{re.sub(r'[^a-z0-9]+', '-', label.lower())[:40]}")
        results = []
        if p["error"]:
            results.append((False, p["error"]))
        for e in step.get("expect", []):
            if "screen" in e:
                got = screen_kind(frame, reference)
                results.append((got == e["screen"], f"screen {got} (want {e['screen']})"))
            if "gvar" in e:
                hits = [c for c in changes if c[0] == "GVAR" and fnmatch.fnmatch(c[1], e["gvar"])
                        and ("to" not in e or c[3] == e["to"])]
                results.append((bool(hits), f"gvar {e['gvar']}: " + (", ".join(f"{c[1]} {c[2]}->{c[3]}" for c in hits[:4]) or "no change")))
            if "no_gvar" in e:
                hits = [c for c in changes if c[0] == "GVAR" and fnmatch.fnmatch(c[1], e["no_gvar"])]
                results.append((not hits, f"no gvar {e['no_gvar']}: " + (", ".join(c[1] for c in hits[:4]) or "none")))
            if "vars" in e:
                results.append((len(changes) >= e["vars"], f"{len(changes)} variable changes (want {e['vars']})"))
        ok = all(r[0] for r in results)
        failed += 0 if ok else 1
        verdict = "PASS" if ok else "FAIL"
        if not results:
            verdict = "DONE"
        print(f"{verdict} {p['n'] + 1:2d} {label}: " + "; ".join(r[1] for r in results))
        for note in p["notes"]:
            print(f"        {note}")
        globals_ = [f"{c[1]} {c[2]}->{c[3]}" for c in changes if c[0] == "GVAR"]
        if globals_:
            print(f"        globals: {', '.join(globals_[:8])}{' ...' if len(globals_) > 8 else ''}")
    print(f"{name}: {'FAIL' if failed else 'PASS'} ({failed} failed); frames and logs in {os.path.relpath(out, ROOT)}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
