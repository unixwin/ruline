#!/usr/bin/env python3
"""Check the four captures and print a paired Markdown table without the wire dump."""
import base64
from collections import Counter
import json
from pathlib import Path
import sys

from run import HERE, cases, strokes


def load(path, specs):
    rows = {}
    with path.open() as stream:
        for (name, spec), line in zip(specs, stream, strict=True):
            row = json.loads(line)
            assert name not in rows and (row["id"], row["keys"]) == (name, spec)
            assert row["keys_hex"] == b"".join(strokes(spec)).hex()
            for side in ("gnu", "ruline"):
                obs = row[side]
                wire = base64.b64decode(obs["wire64"], validate=True)
                assert b"u> " in wire and obs["bells"] == wire.count(7)
                buf = obs["buffer"].encode()
                assert 0 <= obs["point"] <= len(buf)
                buf[:obs["point"]].decode()  # byte point must be a UTF-8 boundary
            diff = [k for k in ("buffer", "point", "bells") if row["gnu"][k] != row["ruline"][k]]
            assert row["diffs"] == diff
            assert row["verdict"] == ("DIVERGENCE" if diff else "MATCH")
            rows[name] = row
    assert rows
    return rows


def state(obs):
    return f"`{json.dumps(obs['buffer'], ensure_ascii=False)}@{obs['point']}/{obs['bells']}`"


def audit(folder, suffix, spec_file):
    specs = list(cases(HERE / spec_file))
    main = load(folder / f"main{suffix}.jsonl", specs)
    fixed = load(folder / f"fixed{suffix}.jsonl", specs)
    print("| ID | Keys | GNU 8.3 | Main | Main verdict | Branch | Branch verdict |")
    print("|---|---|---|---|---|---|---|")
    for name, old in main.items():
        new = fixed[name]
        assert state(old["gnu"]) == state(new["gnu"])
        print(f"| {name} | `{old['keys']}` | {state(old['gnu'])} | {state(old['ruline'])} | "
              f"{old['verdict']} | {state(new['ruline'])} | {new['verdict']} |")
    for title, rows in [("Main", main), ("Branch", fixed)]:
        counts = Counter(row["verdict"] for row in rows.values())
        unique = len({row["keys_hex"] for row in rows.values()})
        print(f"\n{title} — {counts['MATCH']} MATCH, {counts['DIVERGENCE']} DIVERGENCE "
              f"({unique} distinct inputs)\n")
    assert all(not row["diffs"] for row in fixed.values())
    return {key for key, row in main.items() if row["diffs"]}


if __name__ == "__main__":
    folder = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE
    failing = audit(folder, "", "cases.txt")
    witnesses = audit(folder, "-min", "minimized.txt")
    assert witnesses == failing == {name for name, _ in cases(HERE / "minimized.txt")}
