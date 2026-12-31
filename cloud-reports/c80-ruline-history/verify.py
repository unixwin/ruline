#!/usr/bin/env python3
"""Check saved results, or pass a directory containing four fresh JSONL runs."""
import argparse
import json
from pathlib import Path
from run import HERE
from minimize import symptom


def rows(folder, name):
    values = [json.loads(s) for s in (folder / (name + ".jsonl")).read_text().splitlines()]
    by_id = {v["id"]: v for v in values}
    if not by_id or len(values) != len(by_id):
        raise ValueError(f"{name}: empty file or duplicate id")
    return by_id


def semantics(obs):
    return {k: v for k, v in obs.items() if k not in ("tty", "version")}


def check_run(folder, name, cases):
    pairs = rows(folder, name)
    assert pairs.keys() == cases.keys(), name
    for key, p in pairs.items():
        a, b = p["gnu"], p["ruline"]
        assert a["version"] == "8.3"
        for obs in (a, b):
            assert obs["bells"] == bytes.fromhex(obs["tty"]).count(b"\a"), key
            assert obs["buffer"] == obs["accepted"], key
            assert 0 <= obs["point"] <= len(obs["buffer"].encode()), key
        assert a.keys() == b.keys(), key
        diff = sorted(k for k in semantics(a) if a[k] != b[k])
        assert p["diff"] == diff, key
        assert p["verdict"] == ("DIVERGENCE" if diff else "MATCH"), key
    return pairs


def check(folder, suffix, cases):
    before = check_run(folder, "main" + suffix, cases)
    after = check_run(folder, "patched" + suffix, cases)
    for key, case in cases.items():
        assert semantics(before[key]["gnu"]) == semantics(after[key]["gnu"]), key
        if not before[key]["diff"] or case["op"] == "load":
            assert not after[key]["diff"], key
    print(f"{len(cases)} pairs, MATCH / DIVERGENCE")
    for run in (before, after):
        count = sum(not p["diff"] for p in run.values())
        print(f"  {count} / {len(run) - count}")
    return before, after


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", nargs="?", default=HERE, type=Path)
    args = parser.parse_args()
    full = rows(HERE, "cases")
    reduced = rows(HERE, "minimized")
    before, after = check(args.folder, "", full)
    assert set(reduced) == {k for k in full if before[k]["diff"]}
    old_min, new_min = check(args.folder, "-min", reduced)
    for key in reduced:
        assert symptom(before[key]) == symptom(old_min[key]), key
        assert after[key]["verdict"] == new_min[key]["verdict"], key


if __name__ == "__main__":
    main()
