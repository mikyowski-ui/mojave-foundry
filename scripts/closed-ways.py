#!/usr/bin/env python3
"""What newly blocks in a finished world (contracts 14.82).

    scripts/closed-ways.py <world dir> <closed_ways binary> [out.json] [world before]

<world dir> is what `mojave-convert world --out` wrote and stays untouched.
<closed_ways binary> is the example of mojave-convert of that name:
    cargo build --release -p mojave-convert --example closed_ways

One entry per thing that closes a way: where, how many hexes, shut or open at
the start, what is reached only through it, and what opens or moves it: the
objects a player uses (and whether one stands on ground reached before the way
opens) and the scripts that name it or its enable group. SHUT FOR GOOD marks a
way that is shut at the start and that nothing found here opens; BEHIND ITSELF
one whose objects all stand where nobody comes yet. Both need a look, neither
is proof: scripts are found by the names in them, not run.

With a <world before>, the things on the maps with a way or a passage not dug
that could be reached there and cannot here, even with every way open.
"""

import json
import re
import sqlite3
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path


def ways_of(report):
    """The builder's own notes."""
    out, seen, stem = [], set(), None
    note = re.compile(
        r"- closes a way: (\S+) on elevation (\d), (open|closed) at the start: hexes ([\d, ]+)"
    )
    with open(report, encoding="utf-8", errors="replace") as lines:
        for line in lines:
            if head := re.match(r"# Map `maps/(\w+)\.map`", line):
                stem = head[1]
            elif (m := note.match(line)) and (stem, m[1], m[2]) not in seen:
                seen.add((stem, m[1], m[2]))
                hexes = [int(h) for h in m[4].split(",")]
                way = {"map": stem, "reference": m[1], "elevation": int(m[2])}
                out.append(way | {"closed": m[3] == "closed", "hexes": hexes})
    return out


def passages_kept_out(report):
    """The builder's notes on passages it did not dig round a closed way."""
    out, stem = set(), None
    note = re.compile(r"- no passage on elevation (\d) round what closes a way, to the ground of (.*)")
    with open(report, encoding="utf-8", errors="replace") as lines:
        for line in lines:
            if head := re.match(r"# Map `maps/(\w+)\.map`", line):
                stem = head[1]
            elif m := note.match(line):
                out.add((stem, int(m[1]), m[2].strip()))
    return sorted(out)


def out_of_reach(world, walker, maps):
    """The things on `maps` nobody reaches with every way open, and all."""
    index = json.loads((world / "map-placements.json").read_text())
    areas = json.loads((world / "world-areas.json").read_text())["areas"]
    things = [
        {k: p[k] for k in ("map", "elevation", "hex", "reference")}
        | {"name": f"{p.get('base_editor_id')} ({p.get('kind', 'trigger')})"}
        for p in index["placed"] + index.get("triggers", [])
        if p.get("reference") and p.get("hex") is not None and p["map"] in maps
    ]
    inputs = {
        "ways": ways_of(world / "map-report.md"),
        "roots": [e for a in areas for e in a.get("entrances", []) if e.get("index") == 0],
        "things": things,
    }
    with tempfile.TemporaryDirectory() as tmp:
        files = []
        for name, data in inputs.items():
            files.append(Path(tmp) / f"{name}.json")
            files[-1].write_text(json.dumps(data))
        run = subprocess.run(
            [walker, str(world / "mods/mojave"), *map(str, files)], stdout=subprocess.PIPE, check=True
        )
    return set(json.loads(run.stdout)["things_unreached"]), {t["reference"]: t for t in things}


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    world, walker = Path(sys.argv[1]), sys.argv[2]
    ways = ways_of(world / "map-report.md")
    index = json.loads((world / "map-placements.json").read_text())
    areas = json.loads((world / "world-areas.json").read_text())["areas"]
    db = sqlite3.connect(f"file:{world}/mir/records.sqlite?mode=ro&immutable=1", uri=True)
    one = lambda sql, *a: (db.execute(sql, a).fetchone() or (None,))[0]
    placed, things = defaultdict(list), defaultdict(list)
    for p in index["placed"] + index.get("triggers", []):
        reference = p.get("reference", "")
        if "@" in reference or p.get("hex") is None:
            continue
        spot = {k: p[k] for k in ("map", "elevation", "hex")}
        placed[reference].append(spot)
        things[p["map"], p["elevation"]].append((p["hex"], p.get("kind", "trigger"), p))
    users = {}

    def named(form):
        """Who names a form in a script: placed users, and all by name."""
        for owner, context in db.execute(
            "select distinct owner, context from script_refs where form=?", (form,)
        ).fetchall():
            name = (
                one("select editor_id from scripts where form=?", owner)
                or one("select editor_id from quests where form=?", owner)
                or owner
            )
            yield owner, f"{name} ({context})"

    def carriers(owner):
        """The placed references that run a script or are of a base (a terminal)."""
        if owner not in users:
            users[owner] = {
                ref
                for (ref,) in db.execute(
                    "select p.form from placed_refs p join records b on b.form = p.base"
                    " where b.script = ? or b.form = ?",
                    (owner, owner),
                )
            }
        return users[owner]

    linked = defaultdict(set)
    for form, link in db.execute("select form, linked_ref from placed_refs where linked_ref is not null"):
        linked[link].add(form)
    for way in ways:
        ref = way["reference"]
        base, parent = db.execute(
            "select base, enable_parent from placed_refs where form=?", (ref,)
        ).fetchone() or (None, None)
        way["opens"] = any(
            p.get("opens") for p in index["placed"] if p.get("reference") == ref
        )
        # Only a script moves it, by its animation: no hand, no switch.
        way["played"] = any(
            p.get("played") for p in index["placed"] if p.get("reference") == ref
        )
        way["base"] = next(
            (p.get("base_editor_id") for p in index["placed"] if p.get("reference") == ref), base
        )
        group = [ref]
        while parent and parent not in group:
            group.append(parent)
            parent = one("select enable_parent from placed_refs where form=?", parent)
        by, objects = set(), set()
        for form in group:
            for owner, text in named(form):
                by.add(text)
                objects |= carriers(owner)
        for (up,) in db.execute("select parent from activate_parents where reference=?", (ref,)):
            if way["played"]:
                break
            by.add(f"activated by {up}")
            objects.add(up)
        for other in linked.get(ref, ()):
            by.add(f"linked from {other}")
            objects.add(other)
        script = one("select script from records where form=?", base)
        if not script and way["opens"] and not way["played"]:
            by.add("used by hand (no script)")
            objects.add(ref)
        if script:
            by.add(f"its own script {one('select editor_id from scripts where form=?', script)}")
            objects.add(ref)
        way["by"] = sorted(by)
        way["openers"] = [s for o in sorted(objects) for s in placed.get(o, ())]
        way["opener_names"] = [o for o in sorted(objects) for _ in placed.get(o, ())]
    roots = [e for a in areas for e in a.get("entrances", []) if e.get("index") == 0]
    with tempfile.TemporaryDirectory() as tmp:
        files = [Path(tmp) / "ways.json", Path(tmp) / "roots.json"]
        files[0].write_text(json.dumps(ways))
        files[1].write_text(json.dumps(roots))
        run = subprocess.run(
            [walker, str(world / "mods/mojave"), *map(str, files)], stdout=subprocess.PIPE, check=True
        )
    walked = json.loads(run.stdout)
    print(f"{len(ways)} ways closed by {len({w['reference'] for w in ways})} things, "
          f"{sum(w['closed'] for w in ways)} shut at the start; {len(roots)} entrances walked from")
    print(f"hexes reached at the start {walked['reached_at_the_start']}, "
          f"with every way open {walked['reached_with_every_way_open']}")
    if walked["by_script"]:
        print("no journey reaches (entered at their own entrance): " + ", ".join(walked["by_script"]))
    kept_out = passages_kept_out(world / "map-report.md")
    print(f"passages not dug round a closed way: {len(kept_out)}")
    lost = defaultdict(set)
    for stem, e, hex in walked["exits_unreached"]:
        lost[stem, e].add(hex)
    for stem, e, what in kept_out:
        gone = sorted(lost.get((stem, e), ()))
        print(f"  {stem} e{e}: to {what}; exit hexes there not reached with every way open: "
              + (", ".join(map(str, gone)) or "none"))
    for way, seen in zip(ways, walked["ways"]):
        gained = defaultdict(set)
        for stem, e, hex in seen["gained"]:
            gained[stem, e].add(hex)
        behind = Counter()
        for place, hexes in gained.items():
            for hex, kind, _ in things.get(place, ()):
                if hex in hexes or any(abs(hex - h) in (1, 199, 200, 201) for h in hexes):
                    behind[kind] += 1
        way["gained"] = {f"{m} e{e}": len(h) for (m, e), h in sorted(gained.items())}
        way["behind"] = dict(behind)
        way["openers_reached"] = seen["openers_reached"]
        marks = []
        if way["closed"] and not way["by"]:
            marks.append("SHUT FOR GOOD")
        if way["closed"] and way["openers"] and not any(seen["openers_reached"]):
            marks.append("BEHIND ITSELF")
        way["marks"] = marks
        print(f"\n{way['map']} e{way['elevation']} {way['reference']} {way['base']}: "
              f"{len(way['hexes'])} hexes, {'SHUT' if way['closed'] else 'open'} at the start"
              + "".join(f"  <<< {m}" for m in marks))
        total = sum(way["gained"].values())
        print("  only through it: " + (f"{total} hexes on {', '.join(way['gained'])}; "
              + ", ".join(f"{n} {k}" for k, n in behind.most_common()) if total
              else "nothing (another way round, or shut off by a second thing)"))
        print("  moved by: " + ("; ".join(way["by"][:8]) or "nothing found"))
        spots = [f"{n} on {o['map']} e{o['elevation']} {o['hex']}{'' if r else ' (NOT reached yet)'}"
                 for n, o, r in zip(way["opener_names"], way["openers"], seen["openers_reached"])]
        print("  objects: " + ("; ".join(spots[:8]) or "none placed"))
    if len(sys.argv) > 4:
        maps = {w["map"] for w in ways} | {stem for stem, _, _ in kept_out}
        now, here = out_of_reach(world, walker, maps)
        then, there = out_of_reach(Path(sys.argv[4]), walker, maps)
        gone = sorted((now - then) & set(there))
        print(f"\nout of reach on {len(maps)} maps: {len(now)} of {len(here)} things, "
              f"before {len(then)} of {len(there)}; reached before and not now: {len(gone)}")
        for reference in gone:
            t = here[reference]
            print(f"  {t['map']} e{t['elevation']} {t['hex']} {reference} {t['name']}")
    if len(sys.argv) > 3:
        Path(sys.argv[3]).write_text(json.dumps(ways, indent=1))


if __name__ == "__main__":
    main()
