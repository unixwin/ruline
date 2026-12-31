#!/usr/bin/env python3
"""Check saved pairs and optionally replay each one against both ruline builds."""
import argparse
from collections import Counter
import json
from pathlib import Path

from run import HERE, SNAP_ACCEPT, compare, script


def state(row, side):
    return tuple(row[side][k] for k in ("buffer", "point", "bells"))


def check(name, row):
    assert bytes.fromhex(row["input_hex"]) == script(row["line"], row["keys"]) + SNAP_ACCEPT, name
    for side in ("gnu", "ruline"):
        buf, point, bells = state(row, side)
        assert 0 <= point <= len(buf.encode()), name
        assert bytes.fromhex(row[side]["wire_hex"]).count(7) == bells, name
    diff = [k for k in ("buffer", "point", "bells") if row["gnu"][k] != row["ruline"][k]]
    assert row["diff"] == diff, name
    assert row["verdict"] == ("DIVERGENCE" if diff else "MATCH"), name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--replay", nargs=3, type=Path, metavar=("GNU", "MAIN", "FIXED"))
    args = parser.parse_args()
    failing = set()
    for cases, suffix in [("cases", ""), ("minimized", "-min")]:
        inputs = json.loads((HERE / (cases + ".json")).read_text())
        expected = {name: (line, keys) for name, line, keys in inputs}
        assert len(expected) == len(inputs)
        if suffix:
            assert expected.keys() == failing
        for i, version in enumerate(("main", "fixed"), start=1):
            path = HERE / (version + suffix + ".json")
            data = json.loads(path.read_text())
            assert data["gnu"][0] == "8.3 803"
            rows = data["results"]
            assert rows.keys() == expected.keys()
            for name, row in rows.items():
                check(name, row)
                assert (row["line"], row["keys"]) == expected[name], name
                if version == "fixed":
                    assert row["verdict"] == "MATCH", name
                    assert state(row, "gnu") == state(before[name], "gnu"), name
                elif suffix:
                    assert row["verdict"] == "DIVERGENCE", name
                elif row["diff"]:
                    failing.add(name)
                if args.replay:
                    live = compare(args.replay[0].resolve(), args.replay[i].resolve(),
                                   *expected[name])
                    for side in ("gnu", "ruline"):
                        assert state(row, side) == state(live, side), (name, side)
            print(path.name, Counter(row["verdict"] for row in rows.values()),
                  len({row["input_hex"] for row in rows.values()}), "distinct inputs")
            if version == "main":
                before = rows


if __name__ == "__main__":
    main()
