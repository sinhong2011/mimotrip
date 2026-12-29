"""Compare two AppKit host/probe pairs in alternating order with private homes."""
import argparse
import json
from pathlib import Path
import shutil
import tempfile

from compare import interact


def run(builds, rounds, reopen):
    for turn in range(rounds):
        for name, (host, probe) in builds[::(-1 if turn % 2 else 1)]:
            with tempfile.TemporaryDirectory(prefix="mimo-clicks-") as tmp:
                work = Path(tmp).resolve()
                exe = Path(shutil.copy(host, work / "MimoTrip"))
                shutil.copy(probe, work / "MimoTrip-ui")
                for attempt in range(1 + int(reopen)):
                    result = interact(exe, work, False)
                    print(json.dumps(dict(build=name, round=turn + 1,
                                          launch=attempt + 1, **result)), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for label in ("old", "new"):
        parser.add_argument("--" + label, nargs=2, metavar=("HOST", "PROBE"), required=True, type=Path)
    parser.add_argument("--rounds", default=3, type=int)
    parser.add_argument("--reopen", action="store_true", help="Run twice in each home, keeping the glyph cache.")
    args = parser.parse_args()
    if not 1 <= args.rounds <= 20:
        parser.error("Choose 1–20 rounds.")
    run([("old", args.old), ("new", args.new)], args.rounds, args.reopen)
