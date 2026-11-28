"""Shared code of the Target B comparison helpers (Python 3 standard library
only): parses scripts/tb/variants.conf and resolves viewpoints and walks.

The helpers are run with `python3 -I`, which keeps the script directory off
the import path, so each adds this directory (and scripts/ab, whose
`abconf` it builds on) itself before importing this module.
"""

import os
import re
import shlex
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
AB = os.path.join(ROOT, "scripts", "ab")
DEFAULT_CONF = os.path.join(HERE, "variants.conf")

if AB not in sys.path:
    sys.path.insert(0, AB)
import abconf  # noqa: E402

ConfError = abconf.ConfError
# The readability comparison's resolver, kept before `abwrap` replaces
# `abconf.resolve` with the one below.
_ab_resolve = abconf.resolve


class TbConf(abconf.Conf):
    """abconf.Conf plus the walks."""

    def __init__(self):
        super().__init__()
        self.walks = []  # dicts: group, map, elev, targets (list), label
        self.sheets = []  # dicts: name, file, title (the v2 before/after sheets)
        self.shots = []  # dicts: sheet, id, variant, map, elev, ... (see `shot`)

    def walks_of(self, group):
        return [w for w in self.walks if w["group"] == group]


def fields_of(words, fail):
    out = {}
    for word in words:
        if "=" not in word:
            fail("not KEY=VALUE: %s" % word)
        key, value = word.split("=", 1)
        out[key] = value
    return out


def parse_text(text, path="<conf>"):
    conf = TbConf()
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue

        def fail(message, number=number):
            raise ConfError("%s:%d: %s" % (path, number, message))

        match = re.match(r"^([A-Z][A-Z0-9_]*)=(.*)$", line)
        if match:
            conf.variables[match.group(1)] = match.group(2).split("#", 1)[0].strip()
            continue
        for name in re.findall(r"\$\{([A-Z][A-Z0-9_]*)\}", line):
            if name not in conf.variables:
                fail("unknown variable ${%s}" % name)
            line = line.replace("${%s}" % name, conf.variables[name])
        try:
            words = shlex.split(line, comments=True)
        except ValueError as error:
            fail(str(error))
        keyword, rest = words[0], words[1:]
        if keyword == "group":
            if not rest:
                fail("group needs a name")
            fields = fields_of(rest[1:], fail)
            if "base" not in fields:
                fail("group %s needs base=" % rest[0])
            conf.groups[rest[0]] = fields
        elif keyword == "variant":
            if not rest:
                fail("variant NAME group=G layer=FILE target=a|b")
            fields = fields_of(rest[1:], fail)
            for key in ("group", "layer", "target"):
                if key not in fields:
                    fail("variant %s needs %s=" % (rest[0], key))
            if fields["group"] not in conf.groups:
                fail("variant %s: unknown group %s" % (rest[0], fields["group"]))
            if fields["target"] not in ("a", "b"):
                fail("variant %s: target= is a or b" % rest[0])
            if any(v["name"] == rest[0] for v in conf.variants):
                fail("variant %s is defined twice" % rest[0])
            conf.variants.append(
                {
                    "name": rest[0],
                    "group": fields["group"],
                    "layer": fields["layer"],
                    "target": fields["target"],
                    "args": shlex.split(fields.get("args", "")),
                    # abconf's own field, unused here
                    "readability": [],
                    "needs": [],
                }
            )
        elif keyword == "viewpoint":
            if len(rest) < 2:
                fail("viewpoint GROUP ID map=.. elev=.. target=.. label=..")
            fields = fields_of(rest[2:], fail)
            for key in ("map", "elev", "target"):
                if key not in fields:
                    fail("viewpoint %s needs %s=" % (rest[1], key))
            label = fields.get("label", rest[1])
            fade = fields.get("fade", "no") == "yes"
            conf.viewpoints.append(
                {
                    "group": rest[0],
                    "id": rest[1],
                    "map": fields["map"],
                    "elev": int(fields["elev"]),
                    "target": fields["target"],
                    "label": label + (" [fade check]" if fade else ""),
                    "fade": fade,
                }
            )
        elif keyword == "walk":
            if not rest:
                fail("walk GROUP map=.. elev=.. targets=..")
            fields = fields_of(rest[1:], fail)
            for key in ("map", "targets"):
                if key not in fields:
                    fail("walk %s needs %s=" % (rest[0], key))
            conf.walks.append(
                {
                    "group": rest[0],
                    "map": fields["map"],
                    "elev": int(fields.get("elev", "0")),
                    "targets": fields["targets"].split(","),
                    "label": fields.get("label", rest[0]),
                }
            )
        elif keyword == "sheet":
            if not rest:
                fail("sheet NAME file=NAME.png title=...")
            fields = fields_of(rest[1:], fail)
            if "file" not in fields:
                fail("sheet %s needs file=" % rest[0])
            if any(x["name"] == rest[0] for x in conf.sheets):
                fail("sheet %s is defined twice" % rest[0])
            if fields.get("columns", "both") not in ("both", "after"):
                fail("sheet %s: columns= is both or after" % rest[0])
            conf.sheets.append(
                {
                    "name": rest[0],
                    "file": fields["file"],
                    "title": fields.get("title", rest[0]),
                    # "after": a layer with no earlier build has one column
                    "columns": ("before", "after") if fields.get("columns", "both") == "both" else ("after",),
                }
            )
        elif keyword == "shot":
            if len(rest) < 2:
                fail("shot SHEET ID variant=.. map=.. elev=.. near=REF|hex=N label=..")
            fields = fields_of(rest[2:], fail)
            for key in ("variant", "map", "elev"):
                if key not in fields:
                    fail("shot %s needs %s=" % (rest[1], key))
            if ("near" in fields) == ("hex" in fields):
                fail("shot %s needs exactly one of near= and hex=" % rest[1])
            if fields.get("prefer", "first") not in ("first", "up"):
                fail("shot %s: prefer= is first or up" % rest[1])
            fade = fields.get("fade", "no") == "yes"
            label = fields.get("label", rest[1])
            conf.shots.append(
                {
                    "sheet": rest[0],
                    "id": rest[1],
                    "variant": fields["variant"],
                    "map": fields["map"],
                    "elev": int(fields["elev"]),
                    "near": fields.get("near"),
                    "hex": int(fields["hex"]) if "hex" in fields else None,
                    "prefer": fields.get("prefer", "first"),
                    # REF[|REF]: the frame exists only where one of them is
                    # placed on the map (else a labelled empty cell)
                    "needs": fields.get("needs"),
                    # JSON file of scenario steps run first (repo-relative)
                    "prelude": fields.get("prelude"),
                    "label": label + (" [fade check]" if fade else ""),
                    "fade": fade,
                }
            )
        else:
            fail("unknown definition %r" % keyword)
    for sheet_shot in conf.shots:
        if not any(x["name"] == sheet_shot["sheet"] for x in conf.sheets):
            raise ConfError("%s: shot %s: unknown sheet %s" % (path, sheet_shot["id"], sheet_shot["sheet"]))
        if not any(v["name"] == sheet_shot["variant"] for v in conf.variants):
            raise ConfError("%s: shot %s: unknown variant %s" % (path, sheet_shot["id"], sheet_shot["variant"]))
    for view in conf.viewpoints:
        if view["group"] not in conf.groups:
            raise ConfError("%s: viewpoint %s: unknown group %s" % (path, view["id"], view["group"]))
    for walk in conf.walks:
        if walk["group"] not in conf.groups:
            raise ConfError("%s: walk: unknown group %s" % (path, walk["group"]))
    return conf


def parse(path=DEFAULT_CONF):
    with open(path, encoding="utf-8") as handle:
        return parse_text(handle.read(), path)


# --------------------------------------------------------------- resolving


class One:
    """The slice of a Conf that abconf.resolve reads, for one viewpoint."""

    def __init__(self, conf, views):
        self.conf = conf
        self.views = views

    def variant(self, name):
        return self.conf.variant(name)

    def viewpoints_of(self, group):
        return self.views


def resolve(conf, variant_name, out_dir, converter):
    """abconf.resolve over a variant's group, where a viewpoint's `map` may
    list several (`a.map|b.map`): the first that places the target wins, so a
    split town's reference is found in whichever district holds it. Each row
    also carries `fade`."""
    variant = conf.variant(variant_name)
    rows = []
    for view in conf.viewpoints_of(variant["group"]):
        chosen = None
        for candidate in view["map"].split("|"):
            single = dict(view, map=candidate)
            row = _ab_resolve(One(conf, [single]), variant_name, out_dir, converter)[0]
            if chosen is None:
                chosen = row
            if not row["error"]:
                chosen = row
                break
        chosen["fade"] = view.get("fade", False)
        rows.append(chosen)
    return rows


def resolve_walk(conf, walk, placements):
    """(map file, [hex, ...], error) of a walk: the first listed map that
    places every target; the entry is not a target (the walk starts there)."""
    problems = []
    for candidate in walk["map"].split("|"):
        stem = candidate[:-4] if candidate.endswith(".map") else candidate
        hexes = []
        for target in walk["targets"]:
            found = abconf.find_reference(placements, stem, walk["elev"], target)
            if not found:
                problems.append("no reference of %s placed on %s elevation %d" % (
                    target, candidate, walk["elev"]))
                break
            hexes.append(found[0])
        else:
            return candidate, hexes, None
    return None, [], "; ".join(problems) or "no map listed"


def main(argv):
    """`variants [--conf FILE]`: one tab-separated line per variant for the
    shell script: name, group, layer, base, target, args (or -; words joined
    by a space)."""
    rest = argv[1:]
    path = DEFAULT_CONF
    if len(rest) == 3 and rest[1] == "--conf":
        path = rest[2] if os.path.isabs(rest[2]) else os.path.join(ROOT, rest[2])
        rest = rest[:1]
    if rest != ["variants"]:
        print("usage: tbconf.py variants [--conf FILE]", file=sys.stderr)
        return 2
    try:
        conf = parse(path)
    except (ConfError, OSError) as error:
        print("variants.conf: %s" % error, file=sys.stderr)
        return 1
    for v in conf.variants:
        print(
            "\t".join(
                [
                    v["name"],
                    v["group"],
                    v["layer"],
                    conf.groups[v["group"]]["base"],
                    v["target"],
                    " ".join(v["args"]) or "-",
                ]
            )
        )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
