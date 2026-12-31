#!/usr/bin/env python3
"""Reduce failing cases on the baseline. Emit one replayable witness per ID."""
from functools import cache
from itertools import combinations
from pathlib import Path
import sys

from run import HERE, SPECIAL, cases, compare, strokes


def tokens(spec):
    for word in spec.split():
        if word in SPECIAL or word.startswith(("M-", "C-")):
            yield word
        else:
            yield from word


def signature(pair):
    g, r = pair["gnu"], pair["ruline"]
    if not pair["diffs"]:
        return None
    if g["bells"] or r["bells"]:
        return "silent" if pair["diffs"] == ["bells"] and g["bells"] > r["bells"] else None
    if g["buffer"] == r["buffer"]:
        return "right" if g["point"] > r["point"] else "left"
    if g["buffer"].startswith(r["buffer"]):
        return "extra GNU text"
    if r["buffer"].startswith(g["buffer"]):
        return "extra ruline text"
    return None


def minimize(binaries):
    @cache
    def observe(keys):
        return compare(binaries, list(strokes(" ".join(keys))))

    undo = ("C-_", "C-xC-u")
    for name, spec in cases(HERE / "cases.txt"):
        original = tuple(tokens(spec))
        if not observe(original)["diffs"]:
            continue
        # Localize to the first undo with an observable difference. This
        # also cuts off follow-up typing at a displaced cursor.
        for i, key in enumerate(original):
            if key in undo and observe(original[:i+1])["diffs"]:
                witness = original[:i+1]
                break
        else:
            raise ValueError(f"{name}: no failing undo prefix")
        target = signature(observe(witness))
        if not target:
            raise ValueError(f"{name}: mixed failure")

        def reproduces(keys):
            if not keys or keys[-1] not in undo:
                return False
            # C-d on an empty line terminates the driver.
            if "C-d" in keys and not observe(keys[:keys.index("C-d")])["gnu"]["buffer"]:
                return False
            # A failed command *before* undo mustn't substitute for undo.
            if observe(keys[:-1])["diffs"]:
                return False
            return signature(observe(keys)) == target

        while True:
            for i in range(len(witness)):
                candidate = witness[:i] + witness[i+1:]
                if reproduces(candidate):
                    witness = candidate
                    break  # restart and retest every remaining deletion
            else:
                break
        # Also try deleting multiple keys at once (e.g. an edit and
        # its undo). Exhaust all shorter subsequences of this small result.
        shorter = (s for n in range(1, len(witness)) for s in combinations(witness, n))
        result = next(filter(reproduces, shorter), witness)
        if not reproduces(result):
            raise ValueError(f"{name}: pre-undo mismatch")
        print(name, *result, flush=True)


if __name__ == "__main__":
    minimize(Path(sys.argv[1]))
