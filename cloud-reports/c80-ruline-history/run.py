#!/usr/bin/env python3
"""Run one interactive process per case and library. Linux, Python 3.11+."""
import argparse
import collections
import errno
import json
import os
from pathlib import Path
import pty
import select
import signal
import tempfile
import termios
import time

HERE = Path(__file__).resolve().parent
PROMPT = b"c80> "
DSR = b"\x1b[6n"


def tty_run(binary, case):
    with tempfile.TemporaryDirectory() as temp:
        hist = Path(temp, "hist")
        if "file" in case:
            hist.write_bytes(case["file"].encode())
        env = dict(HOME=temp, INPUTRC="/dev/null", LC_ALL="C", TERM="xterm")
        env.update({k: str(v) for k, v in case.get("options", {}).items()})
        argv = [str(binary), case["op"], *case.get("seed", [])]
        pid, master = pty.fork()
        if pid == 0:
            os.chdir(temp)
            termios.tcsetwinsize(0, (24, 80))
            os.execve(binary, argv, env)

        raw = bytearray()
        sent = False
        deadline = time.monotonic() + 4
        try:
            while True:
                left = deadline - time.monotonic()
                if left <= 0 or not select.select([master], [], [], left)[0]:
                    raise TimeoutError(f"{binary} {case}: {raw!r}")
                try:
                    block = os.read(master, 65536)
                except OSError as exc:
                    if exc.errno == errno.EIO:
                        break
                    raise
                if not block:
                    break
                old = len(raw)
                raw.extend(block)
                for _ in range(raw.count(DSR, max(0, old - len(DSR) + 1))):
                    os.write(master, b"\x1b[1;1R")
                if not sent and PROMPT in raw:
                    sent = True
                    for stroke in [*case["keys"], "\x1d"]:
                        os.write(master, stroke.encode())
                        time.sleep(0.003)
        except BaseException:
            os.kill(pid, signal.SIGKILL)
            raise
        finally:
            os.close(master)
            _, status = os.waitpid(pid, 0)
        if status:
            raise RuntimeError(f"{binary} {case}: status={status} {raw!r}")
        obs = json.loads(Path(temp, "result").read_text())
        for key in ("buffer", "accepted", "expansion"):
            if obs.get(key) is not None:
                obs[key] = bytes.fromhex(obs[key]).decode()
        for key in ("entries", "timestamps"):
            if key in obs:
                obs[key] = [bytes.fromhex(v).decode() if v is not None else None
                            for v in obs[key]]
        if "point" not in obs or obs["accepted"] != obs["buffer"]:
            raise RuntimeError(f"missing or stale snapshot: {case} {obs}")
        if case["op"] in ("append", "write", "truncate"):
            obs["saved"] = hist.read_bytes().decode() if hist.exists() else None
        return dict(obs, bells=raw.count(b"\a"), tty=raw.hex())


def compare(gnu, ru, case):
    a, b = tty_run(gnu, case), tty_run(ru, case)
    if a["version"] != "8.3":
        raise RuntimeError(f"expected GNU 8.3, got {a['version']}")
    fields = sorted(k for k in a.keys() | b.keys()
                    if k not in ("version", "tty") and a.get(k) != b.get(k))
    return dict(id=case["id"], verdict="DIVERGENCE" if fields else "MATCH",
                diff=fields, gnu=a, ruline=b)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("gnu", type=Path)
    parser.add_argument("ruline", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cases", type=Path, default=HERE / "cases.jsonl")
    args = parser.parse_args()
    counts = collections.Counter()
    with args.output.open("w") as out:
        for row in args.cases.read_text().splitlines():
            case = json.loads(row)
            pair = compare(args.gnu.resolve(), args.ruline.resolve(), case)
            counts[pair["verdict"]] += 1
            print(json.dumps(pair, separators=(",", ":")), file=out, flush=True)
            print(pair["id"], pair["verdict"], {k: [pair[side].get(k) for side in
                  ("gnu", "ruline")] for k in pair["diff"]})
    print(dict(counts))


if __name__ == "__main__":
    main()
