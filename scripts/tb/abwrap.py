"""Runs one of the readability helpers of scripts/ab over the Target B
definitions: `abwrap.py take-shots.py ARGS...` or `abwrap.py make-sheet.py
ARGS...`.

The ab helpers read `variants.conf` through `abconf.parse` and resolve
viewpoints with `abconf.resolve`; both are replaced here by the tb versions
(`tbconf`), so the frames and sheets are made by the very code of the
readability comparison. Run with `python3 -I`.
"""

import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tbconf  # noqa: E402  (also puts scripts/ab on the path)
import abconf  # noqa: E402


def main(argv):
    if len(argv) < 2 or argv[1] not in ("take-shots.py", "make-sheet.py"):
        print("usage: abwrap.py take-shots.py|make-sheet.py ARGS...", file=sys.stderr)
        return 2
    abconf.parse = tbconf.parse
    abconf.resolve = tbconf.resolve
    abconf.DEFAULT_CONF = tbconf.DEFAULT_CONF
    path = os.path.join(tbconf.AB, argv[1])
    spec = importlib.util.spec_from_file_location("ab_helper", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    sys.argv = [path] + argv[2:]
    return module.main()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
