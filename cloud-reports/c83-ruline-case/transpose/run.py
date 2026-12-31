#!/usr/bin/env python3
"""Paired, fresh-PTY probes of the two blocking readline() implementations."""
import argparse
import collections
import errno
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import subprocess
import tempfile
import termios
import time

HERE = Path(__file__).resolve().parent
ENV = dict(LC_ALL="C.UTF-8", TERM="xterm", INPUTRC="/dev/null", HOME="/nonexistent")
SNAP_ACCEPT = b"\x1d\r"


def encode(key):
    if key.startswith("M-"):
        return b"\x1b" + key[2:].encode()
    if key.startswith("C-"):
        return bytes([ord(key[2:]) & 31])
    return key.encode()


def script(line, keys):
    left, right = line.split("|")
    # Use only single-character motion for setup. No word movement under test.
    motion = b"\x02" * len(right)
    if len(left) + 1 < len(motion):
        motion = b"\x01" + b"\x06" * len(left)
    return (left + right).encode() + motion + b"".join(map(encode, keys.split()))


def drive(binary, keys):
    master, slave = pty.openpty()
    termios.tcsetwinsize(slave, (24, 100))
    wire = bytearray()
    try:
        with tempfile.TemporaryFile() as state:
            fd = state.fileno()
            proc = subprocess.Popen([binary, str(fd)], stdin=slave, stdout=slave,
                                    stderr=slave, pass_fds=(fd,), env=ENV)
            os.close(slave)
            slave = None
            try:
                deadline = time.monotonic() + 5
                sent = False
                responses = 0
                while True:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                        raise TimeoutError((binary, keys, wire))
                    try:
                        data = os.read(master, 65536)
                    except OSError as error:
                        if error.errno == errno.EIO:  # last PTY slave closed on Linux
                            break
                        raise
                    if not data:
                        break
                    wire.extend(data)
                    # Answer cursor queries at home, then just past the blank prompt.
                    while responses < wire.count(b"\x1b[6n"):
                        os.write(master, b"\x1b[1;8R" if sent else b"\x1b[1;1R")
                        responses += 1
                    if not sent and b"probe> " in wire:
                        sent = True
                        packet = keys + SNAP_ACCEPT
                        if os.write(master, packet) != len(packet):
                            raise RuntimeError("short write")
                if proc.wait(timeout=2):
                    raise RuntimeError((binary, keys, proc.returncode, wire))
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
            state.seek(0)
            records = state.read().decode().splitlines()
    finally:
        os.close(master)
        if slave is not None:
            os.close(slave)
    if len(records) != 2:
        raise ValueError((binary, keys, records, wire))
    label, point, text = records[0].split(" ")
    if label != "live" or records[1] != "accepted -1 " + text:
        raise ValueError((binary, keys, records, wire))
    return dict(buffer=bytes.fromhex(text).decode(), point=int(point),
                bells=wire.count(7), wire_hex=wire.hex())


def compare(gnu, ruline, line, keys):
    data = script(line, keys)
    g = drive(gnu, data)
    r = drive(ruline, data)
    diff = [k for k in ("buffer", "point", "bells") if g[k] != r[k]]
    return dict(line=line, keys=keys, input_hex=(data + SNAP_ACCEPT).hex(),
                gnu=g, ruline=r, diff=diff, verdict="DIVERGENCE" if diff else "MATCH")


def brief(item):
    return f"{item['buffer']!r}@{item['point']}+{item['bells']}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gnu", type=Path)
    parser.add_argument("ruline", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--check", action="store_true", help="exit 1 on a divergence")
    parser.add_argument("--cases", type=Path, default=HERE / "cases.json")
    args = parser.parse_args()
    bins = [args.gnu.resolve(), args.ruline.resolve()]
    info = [subprocess.check_output([b, "--info"], env=ENV, text=True).splitlines()
            for b in bins]
    if info[0][0] != "8.3 803":
        raise ValueError(info[0])
    cases = json.loads(args.cases.read_text())
    hashes = [hashlib.sha256(b.read_bytes()).hexdigest() for b in bins]
    if hashes[0] == hashes[1]:
        raise ValueError("identical probes")
    results = {}
    for name, line, keys in cases:
        if name in results:
            raise ValueError(name)
        result = compare(*bins, line, keys)
        results[name] = result
        print(name, result["verdict"], brief(result["gnu"]), brief(result["ruline"]))
    print(collections.Counter(r["verdict"] for r in results.values()))
    args.output.write_text(json.dumps(dict(gnu=info[0], ruline=info[1], sha256=hashes,
                                           results=results),
                                      ensure_ascii=False, indent=2) + "\n")
    if args.check and any(r["diff"] for r in results.values()):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
