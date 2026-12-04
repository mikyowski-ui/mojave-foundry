"""A scripted new game in a town-map hub layer (`hub = true`, docs/contracts.md
12.6), replayed headless in the engine, with a frame per named step.

    python3 -I scripts/tb/hub.py SCENARIO.json [--layer DIR] [--out DIR]
                                 [--engine FILE] [--converter FILE] [--jobs N]

Unlike interact.py (which replays a `--preview-map` session, where the engine
installs no Fallout 2 world state, so no city, town map or world map exists),
this replays a whole `--game --sfall` session: the start movies skipped with
Space, New Game (N), the first premade taken (T), the hand-off movie skipped,
and the game starting on the scenario's `map` (`StartingMap` in
`mods/play-start/ddraw.ini`, written here as scripts/play.sh writes it).

The scenario names the build (`layer`), the start map (`map`, a stem), and
optionally the window (`surface`: [w, h], default 640 by 480) and the enhanced
settings (`enhanced`: the engine's settings record, such as
{"viewport_mode": "unlocked_widescreen", "default_zoom": 0.75}); without
`enhanced` the session is Vanilla. Map clicks use the fixed 640 by 480 view's
projection; with "wide_map_clicks": true they are made in the unlocked view
too, laid out as the engine lays out its world canvas (`window_of`). Interface
clicks are scaled to the window (the interface is fitted to its height and
centred).

Every step is real input unless marked NOT A CLICK:

  {"do": "new_game"[, "premade": N]}   the keys above; N presses of Right
        on the selection screen before T take the N-th next premade
  {"do": "wait", "wait": N}             N ticks of 16 ms
  {"do": "on_map", "map": STEM, "hex": H[, "elevation": E]}
        no input: the harness's map and camera (after a load that centres
        the view on the arrival hex H; H may be "entrance", the arrival of
        the town-map entrance chosen last, "start", the start map's
        entrance, or "link:<map>:<key>", the arrival of that link in
        hub-report.md)
  {"do": "walk", "hex": H}              a left click on hex H in movement mode
  {"do": "walk_exit", "from": KEY}      a left click on the first grid hex of
        the exit KEY of the current map (`hub-report.md`'s exit list: a
        crossing label, a door or portal reference), when it is in view
  {"do": "walk_near", "target": REF}    clicks along `probe picks`' route
        (its waypoints) to a hex 2 to 4 steps from REF
  {"do": "summon", "target": REF}       NOT A CLICK: a debug teleport of REF
        back to its written hex (or "hex"), when its routine took it away
  {"do": "talk", "target": REF}         command mode, a left click on REF's
        pick point (`probe picks`), movement mode again on the next walk
  {"do": "point_at", "target": REF}     the pointer moved onto REF's body (as
        `talk` with "aim": "body" aims), no click
  {"do": "entrance", "label": TEXT}     a left click on the town map marker of
        the entrance TEXT (its anchor in the layer's data/city.txt is on
        the picture at window (20, 20); the 25 by 13 triangle is drawn at
        window anchor + (32, 26), so its middle is anchor + (44, 32))
  {"do": "hover_entrance", "label": TEXT}  the pointer over that marker
  {"do": "ui", "at": [X, Y]}            a left click at interface point (X, Y)
  {"do": "hover", "at": [X, Y]}         the pointer moved to interface (X, Y)
  {"do": "key", "key": "KeyA"}
  {"do": "combo", "keys": ["AltLeft", "KeyV"]}   keys held together
  {"do": "teleport", "hex": H} or {"do": "teleport", "near": REF}
        NOT A CLICK: a debug teleport of the player (to H, or to an open hex
        2 to 4 steps from REF), then the Home key; the camera is there after

A step with "frame": NAME saves the frame at its end as <out>/NAME.png (the
log replayed up to there, --jobs at a time). The full run's stderr is
<out>/run.err. The harness prints what each step did, and which steps were
not real input.
"""
import concurrent.futures
import json
import math
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import interact as I  # noqa: E402

ROOT = I.ROOT
# How near the player must stand to click a person whom painted geometry
# mostly covers (the fade around the player uncovers the figure).
TALK_NEAR_STEPS = 5


def city_entrances(mod):
    """The hub area's entrances of the layer's data/city.txt: label ->
    (anchor x, anchor y, elevation, hex)."""
    out = {}
    text = open(os.path.join(mod, "data", "city.txt"), encoding="latin-1").read()
    section = text.rsplit("[Area", 1)[-1]
    for m in re.finditer(r"^entrance_\d+\s*=\s*On,(\d+),(\d+),([^,]+),(-?\d+),(-?\d+),(-?\d+)", section, re.M):
        out[m.group(3).strip()] = (int(m.group(1)), int(m.group(2)), int(m.group(4)), int(m.group(5)))
    return out


def lookup_maps(mod):
    """lookup_name -> map stem from the layer's data/maps.txt."""
    out = {}
    text = open(os.path.join(mod, "data", "maps.txt"), encoding="latin-1").read()
    for block in re.split(r"^\[Map \d+\]", text, flags=re.M)[1:]:
        name = re.search(r"^lookup_name\s*=\s*(.+)$", block, re.M)
        path = re.search(r"^map_name\s*=\s*(\S+)", block, re.M)
        if name and path:
            out[name.group(1).strip()] = path.group(1).strip().lower().replace(".map", "")
    return out


def hub_exits(layer):
    """(map stem, key) -> grid hexes, from hub-report.md's exit list."""
    out = {}
    path = os.path.join(layer, "hub-report.md")
    for line in open(path):
        m = re.match(r"- `([^`]+)` elevation \d+: (?:crossing |door |portal |link )?(.+?)(?: on hex \d+)?: grids \[([\d, ]+)\]", line)
        if m:
            out[(m.group(1), m.group(2))] = [int(h) for h in m.group(3).split(",")]
    return out


def hub_links(layer):
    """(map stem, link key) -> (destination stem, arrival hex), from
    hub-report.md's link lines."""
    out = {}
    for line in open(os.path.join(layer, "hub-report.md")):
        m = re.match(r"- `([^`]+)` elevation \d+: link (.+?): grids \[[\d, ]*\] -> `maps/([^.]+)\.map` elevation \d+ hex (\d+)", line)
        if m:
            out[(m.group(1), m.group(2))] = (m.group(3), int(m.group(4)))
    return out


class Run:
    def __init__(self, spec, layer, converter):
        self.spec = spec
        self.surface = spec.get("surface", [640, 480])
        enhanced = spec.get("enhanced") or {}
        # Map clicks: the harness knows the fixed 640 by 480 view only.
        self.vanilla = enhanced.get("viewport_mode", "fixed_640x480") == "fixed_640x480"
        self.enhanced = "enhanced" in spec
        self.scale = self.surface[1] / 480.0
        self.offset = (self.surface[0] - 640 * self.scale) / 2.0
        # interact.Harness gives the log, the cursor mode and the lookups.
        self.s = I.Harness({"map": spec["map"] + ".map"}, layer, None, None, converter, False)
        self.s.push({"kind": "surface", "width": self.surface[0], "height": self.surface[1]})
        manifest = open(os.path.join(self.s.mod, "vault-mod.toml"), "rb").read()
        self.s.push({"kind": "mod_stack", "api": 1, "mods": [{"id": "mojave", "version": "0.1.0",
                     "manifest": "%016X" % I.fnv(manifest), "settings": {}}]})
        if self.enhanced:
            self.s.push({"kind": "enhanced", "settings": spec["enhanced"]})
        self.entrances = city_entrances(self.s.mod)
        self.maps = lookup_maps(self.s.mod)
        self.exits = hub_exits(layer)
        self.links = hub_links(layer)
        self.start_map = spec["map"]
        self.chosen = None
        self.notes = []
        self.not_input = []

    def ui(self, x, y):
        return (self.offset + x * self.scale, y * self.scale)

    def move_ui(self, x, y):
        sx, sy = self.ui(x, y)
        self.s.push({"kind": "pointer_moved", "x": sx + 0.5, "y": sy + 0.5})
        self.s.ticks(2)

    def press(self):
        self.s.button("Left", True)
        self.s.ticks(2)
        self.s.button("Left", False)
        self.s.ticks(1)

    def map_point(self, h):
        """Hex h on the window (`window_of` its fixed-view pixel)."""
        x, y = I.hex_screen(h, self.s.camera)
        if self.vanilla:
            return x, y
        return self.window_of(x, y)

    def window_of(self, x, y):
        """A pixel of the fixed 640 by 380 map view (camera hex centre at
        (320, 190)) on the window. In the unlocked view, as the engine lays
        it out: the world canvas fills the window above the interface bar
        (100 interface pixels high) at `per = ui_scale * zoom` window
        pixels per world pixel, `ceil(side / per)` world pixels on a side,
        the camera's centre at the canvas pixel (width / 2, height / 2)."""
        if self.vanilla:
            if self.surface == [640, 480]:
                return x, y
            return tuple(round(v) for v in self.ui(x, y))
        per = self.scale * float(self.spec["enhanced"].get("default_zoom", 1.0))
        width = math.ceil(self.surface[0] / per)
        height = math.ceil((self.surface[1] - 100 * self.scale) / per)
        cx = width // 2 + (x - 320)
        cy = height // 2 + (y - 190)
        return (round((cx + 0.5) * per), round((cy + 0.5) * per))

    def click_map(self, h):
        if not self.vanilla and not self.spec.get("wide_map_clicks"):
            raise SystemExit("map clicks need the fixed 640 by 480 view (or wide_map_clicks)")
        x, y = self.map_point(h)
        if self.vanilla and self.surface != [640, 480]:
            # The fixed view's frame fitted to the window.
            x, y = (round(v) for v in self.ui(x, y))
        if not self.vanilla or self.surface != [640, 480]:
            self.s.set_mode("move")
            self.s.move(x, y)
            self.s.ticks(2)
            self.press()
            return x, y
        if not (0 <= x < I.VIEW[0] and 0 <= y < I.VIEW[1] - 1):
            raise LookupError(f"hex {h} is at ({x}, {y}), off the view from hex {self.s.camera}")
        self.s.set_mode("move")
        self.s.move(x, y)
        self.s.ticks(2)
        self.press()
        return x, y

    def step(self, n, step):
        kind = step["do"]
        label = f"{n + 1:2d} {step.get('name', kind)}"
        s = self.s
        if kind == "new_game":
            # "premade": N presses Right on the selection screen first (the
            # engine's premades in order: combat, stealth, diplomat).
            nexts = ["ArrowRight"] * int(step.get("premade", 0))
            keys = ["Space", "Space", "KeyN", *nexts, "KeyT", "Space"]
            for k in keys:
                s.ticks(100)
                s.key(k)
                s.ticks(1)
            self.notes.append(f"{label}: keys {', '.join(k.removeprefix('Key') for k in keys)}")
        elif kind == "wait":
            self.notes.append(f"{label}: wait")
        elif kind == "on_map":
            s.map = step["map"] + ".map"
            h = self.hex_of(step["hex"])
            s.camera = int(h)
            s.mode = "move"
            # The elevation lookups and teleports use from here on (an
            # interior entered on its upper storey).
            s.elevation = int(step.get("elevation", 0))
            self.notes.append(f"{label}: (no input) on {s.map}, camera at hex {s.camera}")
        elif kind == "walk":
            x, y = self.click_map(step["hex"])
            self.notes.append(f"{label}: real click on hex {step['hex']} at ({x}, {y})")
            s.camera = step["hex"]
        elif kind == "walk_exit":
            key = (s.map[:-4], step["from"])
            grids = self.exits.get(key)
            if not grids:
                raise LookupError(f"no exit {key} in hub-report.md")
            visible = [h for h in grids if self.in_view(h)]
            if not visible and step.get("teleport_if_far"):
                # NOT A CLICK: the camera put near the exit (a walkable hex
                # 2 to 5 steps from its first grid hex), then the real click.
                near = self.walkable_near(grids, step.get("elevation", s.elevation))
                if near is None:
                    raise LookupError(f"exit {key}: no walkable hex near {grids}")
                s.debug({"op": "teleport_object", "object": 1, "hex": near, "elevation": step.get("elevation", s.elevation)})
                s.ticks(2)
                s.key("Home")
                s.ticks(30)
                s.camera = near
                self.notes.append(f"{label}: NOT A CLICK: debug teleport to hex {near} near the exit, then Home")
                self.not_input.append(f"{label} (teleport near the exit)")
                visible = [h for h in grids if self.in_view(h)]
            if not visible:
                raise LookupError(f"exit {key}: no grid hex {grids} in view from hex {s.camera}")
            h = visible[0]
            x, y = self.click_map(h)
            self.notes.append(f"{label}: real click on exit grid hex {h} of {step['from']} at ({x}, {y})")
            s.camera = h
        elif kind == "walk_near":
            _, obj = s.resolve(step["target"], start=s.camera)
            route = obj.get("route") or []
            stand = obj["stand"][0] if obj.get("stand") else None
            # `probe picks --from` gives the way as waypoints a few hexes
            # apart; each is clicked in turn.
            grids = {h for (stem, _), hexes in self.exits.items() if stem == s.map[:-4] for h in hexes}
            hops = [h for h in route if h != s.camera and h not in grids]
            if stand is not None and (not hops or hops[-1] != stand):
                hops.append(stand)
            for h in hops:
                x, y = self.click_map(h)
                s.ticks(int(step.get("wait_per_hop", 120)))
                s.camera = h
            self.notes.append(f"{label}: real clicks on hexes {hops}")
        elif kind == "summon":
            # NOT A CLICK: a person whose routine has taken it away from its
            # written place is put on hex H, so a real click can find it.
            _, obj = s.resolve(step["target"])
            h = step.get("hex", obj["hex"])
            if step.get("pause") and not s.paused:
                s.debug({"op": "set_paused", "on": True})
            s.debug({"op": "teleport_object", "object": obj["id"], "hex": h,
                     "elevation": step.get("elevation", 0)})
            s.ticks(2)
            self.notes.append(f"{label}: NOT A CLICK: debug teleport of {step['target']} (object {obj['id']}) to hex {h}")
            self.not_input.append(label)
        elif kind == "talk":
            placed, obj = s.resolve(step["target"])
            if obj["click"] is None:
                raise LookupError(f"{step['target']}: no pick point")
            x, y = I.screen_of(obj["click"], s.camera)
            if step.get("aim") == "body":
                # The middle of a standing figure over its hex.
                hx, hy = I.hex_screen(obj["hex"], s.camera)
                x, y = hx, hy - int(step.get("lift", 30))
            # A click that cannot reach the person stops the run here, so
            # that no later key (Escape to leave the dialogue) lands on the
            # map instead (where Escape opens the quit dialog): the person
            # must be in view, and when painted geometry covers most of the
            # figure the player must stand near enough for the fade around
            # the player to uncover it (the engine picks through faded
            # pixels only while they are faded, SPEC-022 3.17.7 revision 6).
            if not self.in_view(obj["hex"]):
                raise LookupError(f"talk {step['target']}: hex {obj['hex']} is not in view from {s.camera}")
            if self.vanilla and not (0 <= x < I.VIEW[0] and 0 <= y < I.VIEW[1] - 100):
                raise LookupError(f"talk {step['target']}: click ({x}, {y}) is off the world view")
            x, y = self.window_of(x, y)
            if not (0 <= x < self.surface[0] and 0 <= y < self.surface[1] - 100 * self.scale):
                raise LookupError(f"talk {step['target']}: click ({x}, {y}) is off the world view")
            px, covered = obj.get("opaque", 0), obj.get("covered", 0)
            ax, ay = I.hex_ref(obj["hex"])
            bx, by = I.hex_ref(s.camera)
            steps = ((ax - bx) ** 2 + (ay - by) ** 2) ** 0.5 / 32.0
            # The cursor X-ray (unlocked view) dissolves the painted front
            # around the pointer and lets the pick through it.
            xray = not self.vanilla and (self.spec.get("enhanced") or {}).get("roof_peek") == "cursor_xray"
            if px and covered * 2 > px and steps > TALK_NEAR_STEPS and not xray:
                raise LookupError(
                    f"talk {step['target']}: {covered} of {px} pixels covered by painted geometry and the "
                    f"player {steps:.0f} steps away (more than {TALK_NEAR_STEPS}): walk near first"
                )
            if step.get("pause"):
                # The world held while the pointer is aimed (people stand
                # where the map put them); no state changes.
                if not s.paused:
                    s.debug({"op": "set_paused", "on": True})
                self.not_input.append(f"{label} (debug pause while aiming)")
            s.move(x, y)
            s.ticks(1)
            s.set_mode("arrow")
            self.press()
            if s.paused:
                s.debug({"op": "set_paused", "on": False})
            s.mode = "arrow"
            self.notes.append(f"{label}: real click (command mode) on {step['target']} at ({x}, {y})")
        elif kind == "point_at":
            # The pointer on a person's body (as `talk` aims), no click: in
            # the unlocked view with the cursor X-ray the painted front
            # dissolves around it.
            placed, obj = s.resolve(step["target"])
            hx, hy = I.hex_screen(obj["hex"], s.camera)
            x, y = self.window_of(hx, hy - int(step.get("lift", 30)))
            s.move(x, y)
            s.ticks(2)
            self.notes.append(f"{label}: real pointer over {step['target']} at ({x}, {y})")
        elif kind in ("entrance", "hover_entrance"):
            e = self.entrances[step["label"]]
            cx, cy = e[0] + 44, e[1] + 32
            self.move_ui(cx, cy)
            s.ticks(4)
            if kind == "entrance":
                self.chosen = e
                self.press()
            what = "click on" if kind == "entrance" else "pointer over"
            self.notes.append(f"{label}: real {what} the marker of \"{step['label']}\" at interface ({cx}, {cy})")
        elif kind in ("ui", "hover"):
            self.move_ui(*step["at"])
            if kind == "ui":
                self.press()
            self.notes.append(f"{label}: real {'click' if kind == 'ui' else 'pointer move'} at interface {tuple(step['at'])}")
        elif kind == "combo":
            # Keys held together (a modifier first), such as Alt+V, which
            # toggles the fixed and the unlocked view in play.
            for k in step["keys"]:
                s.push({"kind": "key", "physical_key": k, "pressed": True, "repeat": False})
            for k in reversed(step["keys"]):
                s.push({"kind": "key", "physical_key": k, "pressed": False, "repeat": False})
            s.ticks(1)
            self.notes.append(f"{label}: keys {'+'.join(step['keys'])}")
        elif kind == "key":
            s.key(step["key"])
            s.ticks(1)
            self.notes.append(f"{label}: key {step['key']}")
        elif kind == "teleport":
            if "elevation" in step:
                s.elevation = int(step["elevation"])
            h = step.get("hex")
            h = s.near_hex(step["near"]) if h is None else self.hex_of(h)
            s.debug({"op": "teleport_object", "object": 1, "hex": h, "elevation": s.elevation})
            s.ticks(2)
            s.key("Home")
            s.ticks(1)
            s.camera = h
            self.notes.append(f"{label}: NOT A CLICK: debug teleport to hex {h}, then Home")
            self.not_input.append(label)
        else:
            raise SystemExit(f"unknown step {kind}")
        s.ticks(int(step.get("wait", 60)))

    def hex_of(self, h):
        """A hex: a number; "entrance" (the arrival of the last entrance
        chosen); "start" (the start map's entrance in data/city.txt);
        "link:<map>:<key>" (the arrival of that link)."""
        if h == "entrance":
            return self.chosen[3]
        if h == "start":
            label = next(lb for lb, stem in self.maps.items()
                         if stem == self.start_map and lb in self.entrances)
            return self.entrances[label][3]
        if isinstance(h, str) and h.startswith("link:"):
            _, stem, key = h.split(":", 2)
            return self.links[(stem, key)][1]
        return int(h)

    def walkable_near(self, grids, elevation):
        """A walkable hex of the current map (map-sim.json) 2 to 5 hexes
        (screen distance) from the first grid hex, not a grid hex."""
        sim = json.load(open(os.path.join(self.s.layer, "map-sim.json")))
        stem = self.s.map[:-4]
        runs = next((e["runs"] for m in sim["maps"] if m["stem"] == stem
                     for e in m["walkable"] if e["elevation"] == elevation), "")
        open_ = set()
        for part in runs.split():
            a, _, b = part.partition("-")
            open_.update(range(int(a), int(b or a) + 1))
        gx, gy = I.hex_ref(grids[0])
        best = None
        for h in sorted(open_ - set(grids)):
            x, y = I.hex_ref(h)
            d = ((x - gx) ** 2 + (y - gy) ** 2) ** 0.5 / 32.0
            if 2.0 <= d <= 5.0 and (best is None or d < best[0]):
                best = (d, h)
        return best[1] if best else None

    def in_view(self, h):
        if not self.vanilla:
            x, y = self.map_point(h)
            return 0 <= x < self.surface[0] and 0 <= y < self.surface[1] - 120 * self.scale
        x, y = I.hex_screen(h, self.s.camera)
        return 0 <= x < I.VIEW[0] and 0 <= y < I.VIEW[1] - 1


def main():
    args = sys.argv[1:]
    if not args or args[0] in ("-h", "--help"):
        print(__doc__)
        return 2
    opt, rest, i = {}, [], 0
    while i < len(args):
        if args[i] in ("--layer", "--out", "--engine", "--converter", "--jobs"):
            opt[args[i][2:]] = args[i + 1]
            i += 2
        else:
            rest.append(args[i])
            i += 1
    spec = json.load(open(rest[0]))
    layer = os.path.join(ROOT, opt.get("layer") or spec["layer"])
    name = os.path.splitext(os.path.basename(rest[0]))[0]
    out = os.path.join(ROOT, opt.get("out") or os.path.join("out", "hub-v1", "frames", name))
    os.makedirs(out, exist_ok=True)
    env = I.gate_env()
    f2 = os.environ.get("F2_DIR") or env.get("F2_DIR")
    engine = os.path.join(ROOT, opt.get("engine") or "target/engine-wave2b2/target/release/vault-platform")
    converter = os.path.join(ROOT, opt.get("converter") or "target/release/mojave-convert")
    mod = os.path.join(layer, "mods", "mojave")
    start = os.path.join(layer, "mods", "play-start")
    os.makedirs(start, exist_ok=True)
    open(os.path.join(start, "vault-mod.toml"), "w").write(
        'name = "Play start"\nid = "play-start"\napi = 1\nversion = "1"\n')
    open(os.path.join(start, "ddraw.ini"), "w").write("[Misc]\nStartingMap=%s\n" % spec["map"])
    run = Run(spec, layer, converter)
    frames = []
    failed = None
    for n, step in enumerate(spec["steps"]):
        try:
            run.step(n, step)
        except LookupError as e:
            failed = f"{n + 1:2d} {step.get('name', step['do'])}: FAILED: {e}"
            break
        if step.get("frame"):
            frames.append((step["frame"], len(run.s.lines)))
    lines = run.s.lines

    def replay(cut, stem):
        path = os.path.join(out, stem + ".jsonl")
        open(path, "w").write("\n".join(lines[:cut]) + "\n")
        open(os.path.join(layer, "load_order.toml"), "w").write('layers = ["mods/mojave", "mods/play-start"]\n')
        ppm = os.path.join(out, stem + ".ppm")
        e = dict(os.environ)
        e["RUST_LOG"] = "info"
        preset = ["--preset", spec["preset"]] if spec.get("preset") else []
        r = subprocess.run([engine, "--replay-inputs", path, "--replay-frame", ppm, "--game", "--game-profile",
                            "fallout2", "--sfall"] + preset + ["--master-dat", os.path.join(f2, "master.dat"),
                            "--critter-dat", os.path.join(f2, "critter.dat"), "--mod-list", "load_order.toml",
                            "--save-dir", os.path.join(layer, "saves-hub", stem)],
                           cwd=layer, env=e, capture_output=True, text=True, timeout=3600)
        open(os.path.join(out, stem + ".err"), "w").write(r.stderr)
        if os.path.exists(ppm):
            I.write_png(os.path.join(out, stem + ".png"), *I.read_ppm(ppm))
            os.remove(ppm)
        return r

    r = replay(len(lines), "run")
    print(f"run: {len(lines)} records, engine exit {r.returncode}, "
          f"{'finished' if 'replay finished' in r.stderr else 'NOT finished'}")
    for line in run.notes:
        print(line)
    if failed:
        print(failed)
    print("not real input: " + (", ".join(run.not_input) if run.not_input else "none"))
    jobs = int(opt.get("jobs", 3))
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        results = list(pool.map(lambda f: (f[0], replay(f[1], f[0])), frames))
    for frame, res in results:
        print(f"frame {frame}: exit {res.returncode}")
    return 0 if r.returncode == 0 and not failed else 1


if __name__ == "__main__":
    sys.exit(main())
