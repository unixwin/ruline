#!/usr/bin/env python3
"""Reduce failing scripts, keeping the terminal command and failure signature."""
import argparse
from functools import cache
import json
from pathlib import Path

from run import HERE, brief, compare, script


def signature(row, run):
    before = row["line"].replace("|", "")
    g, r = row["gnu"], row["ruline"]
    # Keep a nested Meta digit only when it actually selects a different
    # GNU span from the plain digit. Otherwise a simple negative command
    # could hide a second, independent argument parsing defect.
    tokens = row["keys"].split()
    nested = False
    if tokens[0] == "M--" and tokens[1].startswith("M-") and tokens[1][2:].isdigit():
        plain = " ".join([tokens[0], tokens[1][2:], *tokens[2:]])
        nested = g["buffer"] != run(row["line"], plain)["gnu"]["buffer"]
    # Distinguish a digit inserted as text from a signed edit of existing text.
    return (row["diff"], nested, g["bells"], r["bells"], len(r["buffer"]) > len(before),
            g["buffer"] == before, r["buffer"] == before)


def smaller(line, keys):
    # Drop chunks, including across point, or reduce the positioning keys.
    left, right = line.split("|")
    text = left + right
    for i in range(len(text)):
        for j in range(i + 1, len(text) + 1):
            point = len(left) - max(0, min(len(left), j) - i)
            after = text[:i] + text[j:]
            yield after[:point] + "|" + after[point:], keys
    for pos in range(len(text) + 1):
        alternative = text[:pos] + "|" + text[pos:]
        if len(script(alternative, keys)) < len(script(line, keys)):
            yield alternative, keys
    tokens = keys.split()
    # Keep the case/transpose key and any trailing undo together.
    prefix = len(tokens) - (2 if tokens[-1] == "C-_" else 1)
    for i in range(prefix):
        for j in range(i + 1, prefix + 1):
            yield line, " ".join(tokens[:i] + tokens[j:])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gnu", type=Path)
    parser.add_argument("ruline", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()

    @cache
    def run(line, keys):
        return compare(args.gnu.resolve(), args.ruline.resolve(), line, keys)

    minima = []
    for name, line, keys in json.loads((HERE / "cases.json").read_text()):
        original = run(line, keys)
        if not original["diff"]:
            continue
        while True:
            candidates = sorted(smaller(line, keys), key=lambda pair: len(script(*pair)))
            for candidate in candidates:
                if signature(run(*candidate), run) == signature(original, run):
                    line, keys = candidate
                    break
            else:
                break
        row = run(line, keys)
        print(name, repr(line), keys, brief(row["gnu"]), brief(row["ruline"]))
        minima.append([name, line, keys])
    args.output.write_text("[\n" + ",\n".join(
        "  " + json.dumps(case, ensure_ascii=False) for case in minima) + "\n]\n")


if __name__ == "__main__":
    main()
