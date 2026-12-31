#!/usr/bin/env python3
"""Differential real-terminal tests for blocking readline(). Run at repo root."""
import argparse
import base64
import errno
import functools
import json
import os
from pathlib import Path
import pty
import select
import signal
import termios
import time

HERE = Path(__file__).resolve().parent
OUT = Path("target/c82")
DSR = b"\x1b[6n"
FINISH = b"\x1e"


def encode(token):
    if "," in token:
        return b"".join(map(encode, token.split(",")))
    if token.startswith("M-"):
        return b"\x1b" + encode(token[2:])
    if token.startswith("C-"):
        return bytes([ord(token[2:]) & 31])
    return {"SPC": b" ", "RET": b"\r", "DEL": b"\x7f"}.get(token, token.encode())


def cases():
    for row in (HERE / "cases.txt").read_text().splitlines():
        if row and not row.startswith("#"):
            name, *keys = row.split()
            yield name, tuple(keys)


def capture(binary, keys, delay):
    """Use a new controlling terminal and isolated ring for each case."""
    reader, writer = os.pipe()
    lines = keys.count("RET") + 1
    pid, master = pty.fork()
    if not pid:
        termios.tcsetwinsize(0, (24, 100))
        os.set_inheritable(writer, True)
        os.execve(binary, [str(binary), str(writer), str(lines)],
                  dict(TERM="xterm", LC_ALL="C.UTF-8", HOME="/nonexistent",
                       INPUTRC="/dev/null"))
    os.close(writer)
    raw = bytearray()
    status = None
    row = 0

    def pump(timeout):
        if not select.select([master], [], [], timeout)[0]:
            return True
        try:
            chunk = os.read(master, 65536)
        except OSError as exc:
            if exc.errno != errno.EIO:
                raise
            return False
        if not chunk:
            return False
        # Handle split queries and multiple requests in one read. These are
        # single-row test lines. No absolute screen location enters a verdict.
        queries = (raw[-(len(DSR)-1):] + chunk).count(DSR)
        raw.extend(chunk)
        for _ in range(queries):
            os.write(master, f"\x1b[{row+1};1R".encode())
        return True

    def wait_for(prompt=None):
        deadline = time.monotonic() + 4
        while prompt is None or prompt not in raw:
            left = deadline - time.monotonic()
            if left <= 0:
                raise TimeoutError((binary, keys, raw[-160:]))
            if not pump(left):
                if prompt is None:
                    return
                raise RuntimeError((binary, "lost prompt", keys, raw[-160:]))

    try:
        wait_for(b"ring0> ")
        for key in keys:
            os.write(master, encode(key))
            if key == "RET":
                row += 1
                wait_for(f"ring{row}> ".encode())
            # Keep answering cursor-position requests while spacing keys.
            end = time.monotonic() + delay
            while (left := end - time.monotonic()) > 0:
                if not pump(left):
                    raise RuntimeError((binary, "early exit", keys, raw[-160:]))
        os.write(master, FINISH)
        wait_for()
        _, status = os.waitpid(pid, 0)
        if status:
            raise RuntimeError((binary, status, keys, raw[-180:]))
        with os.fdopen(reader, "rb", closefd=False) as stream:
            point, data = stream.read().split(b"\n", 1)
        return dict(buffer=data.decode(), point=int(point), bells=raw.count(b"\x07"),
                    pty_b64=base64.b64encode(raw).decode())
    finally:
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(reader)
        os.close(master)


def state(side):
    return side["buffer"], side["point"], side["bells"]


def pair(keys, binary, delay):
    gnu = capture(OUT / "gnu-driver", keys, delay)
    rust = capture(binary, keys, delay)
    verdict = "MATCH" if state(gnu) == state(rust) else "DIVERGENCE"
    return dict(keys=" ".join(keys), hex=b"".join(map(encode, keys)).hex(),
                gnu=gnu, ruline=rust, verdict=verdict)


def signature(test):
    """Preserve the differing fields and bell delta. Keep exchanges of a
    nonzero yank mark distinct from exchanges of the default zero mark.
    """
    a, b = state(test["gnu"]), state(test["ruline"])
    interior_exchange = ("C-x,C-x" in test["keys"] and 0 < a[1] < len(a[0].encode()))
    return a[0] != b[0], a[1] != b[1], a[2] - b[2], interior_exchange


def minimize(keys, run):
    """Try contiguous deletions, ending with a complete single-command pass."""
    wanted = signature(run(keys))
    width = len(keys) // 2 or 1
    while width:
        for start in range(len(keys) - width + 1):
            candidate = keys[:start] + keys[start + width:]
            if signature(run(candidate)) == wanted:
                keys = candidate
                break
        else:
            width //= 2
    # Save the final deletion certificate, including other kinds of failure.
    checks = []
    for i in range(len(keys)):
        trial = run(keys[:i] + keys[i+1:])
        assert signature(trial) != wanted
        checks.append([state(trial["gnu"]), state(trial["ruline"])])
    return dict(**run(keys), deletions=checks)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("output", type=Path)
    ap.add_argument("--binary", type=Path, default=OUT / "ruline-driver")
    ap.add_argument("--delay", type=float, default=0.012)
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--minimize", action="store_true")
    mode.add_argument("--replay", type=Path, help="rerun minima from a baseline log")
    args = ap.parse_args()
    minima = {}
    if args.replay:
        for row in args.replay.read_text().splitlines():
            old = json.loads(row)
            if "minimum" in old:
                minima[old["id"]] = tuple(old["minimum"]["keys"].split())

    @functools.cache
    def run(keys):
        return pair(keys, args.binary, args.delay)

    count = failed = 0
    with args.output.open("w") as log:
        for name, keys in cases():
            test = dict(id=name, **run(keys))
            count += test["verdict"] == "DIVERGENCE"
            if args.minimize and test["verdict"] == "DIVERGENCE":
                test["minimum"] = minimize(keys, run)
            if name in minima:
                test["minimum"] = run(minima.pop(name))
                failed += test["minimum"]["verdict"] == "DIVERGENCE"
            print(name, test["verdict"], state(test["gnu"]), state(test["ruline"]),
                  test.get("minimum", {}).get("keys", ""), flush=True)
            print(json.dumps(test, separators=(",", ":")), file=log, flush=True)
    if minima:
        raise ValueError(f"Missing cases: {list(minima)}")
    print(count, "divergences;", failed, "divergent replays")
    if args.replay and (count or failed):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
