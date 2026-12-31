#!/usr/bin/env python3
"""Reduce failing PTY pairs on main to a single-deletion fixed point."""
from pathlib import Path
import argparse
import json
import re

from run import HERE, compare


def file_features(text):
    # A torn write, CRLF, an empty record and a timestamp are distinct inputs.
    return (text.endswith("\n"), "\r\n" in text,
            bool(re.search(r"(^|\n)\r?\n", text)),
            bool(re.search(r"(^|\n)[#@]\d", text)))


def deletions(c):
    for key in ("keys", "file", "seed"):
        data = c.get(key, "")
        for i in range(len(data)):
            value = data[:i] + data[i+1:]
            if key == "file" and file_features(value) != file_features(data):
                continue
            yield {**c, key: value}
    for i, item in enumerate(c.get("seed", [])):
        if len(item) > 1:
            for j in range(len(item)):
                seed = c["seed"].copy()
                seed[i] = item[:j] + item[j+1:]
                yield dict(c, seed=seed)
    # At a traversal boundary, deleting a seed and its matching step
    # together can keep exactly one failing keystroke.
    if c["op"] == "nav" and c.get("seed") and c["keys"].startswith("\x10"):
        yield dict(c, seed=c["seed"][1:], keys=c["keys"][1:])
    stamp = c.get("options", {}).get("STAMP", "")
    for i in range(len(stamp)):
        yield dict(c, options=dict(c["options"], STAMP=stamp[:i] + stamp[i+1:]))


def sign(n):
    return (n > 0) - (n < 0)


def symptom(pair):
    # Retain the failing observations and polarity. A point difference due
    # solely to two different buffers may disappear as text is shortened.
    a, b = pair["gnu"], pair["ruline"]
    fields = set(pair["diff"])
    if "buffer" in fields:
        fields.discard("point")
    return (fields, a["bells"], b["bells"],
            (bool(a["buffer"]), bool(b["buffer"])) if "buffer" in fields or "bells" in fields else (),
            sign(len(a.get("entries", [])) - len(b.get("entries", []))),
            sign(a.get("read", 0) - b.get("read", 0)),
            sign(sum(a.get("seconds", [])) - sum(b.get("seconds", []))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gnu", type=Path)
    parser.add_argument("ruline_main", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    gnu, ru = args.gnu.resolve(), args.ruline_main.resolve()
    baseline = {p["id"]: p for p in map(json.loads, (HERE / "main.jsonl").read_text().splitlines())}
    with args.output.open("w") as out:
        for case in map(json.loads, (HERE / "cases.jsonl").read_text().splitlines()):
            pair = baseline[case["id"]]
            if not pair["diff"]:
                continue
            target = symptom(pair)
            if symptom(compare(gnu, ru, case)) != target:
                raise ValueError(f"cannot reproduce {case}")
            while True:
                for candidate in deletions(case):
                    if symptom(compare(gnu, ru, candidate)) == target:
                        case = candidate
                        break
                else:
                    break
            print(json.dumps(case, separators=(",", ":")), file=out, flush=True)


if __name__ == "__main__":
    main()
