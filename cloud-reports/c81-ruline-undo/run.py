#!/usr/bin/env python3
"""Pair fresh PTYs, keep the wire bytes, compare accepted text, byte point and BEL."""
import argparse
import base64
import errno
import json
import os
from pathlib import Path
import pty
import select
import signal
import termios
import time

HERE = Path(__file__).resolve().parent
SPECIAL = {"SP": b" ", "BS": b"\x7f", "Del": b"\x1b[3~", "M-BS": b"\x1b\x7f",
           "C-xC-u": b"\x18\x15", "C-_": b"\x1f"}


def strokes(spec):
    for token in spec.split():
        if token in SPECIAL:
            yield SPECIAL[token]
        elif token.startswith("C-"):
            yield bytes([ord(token[2:]) & 31])
        elif token.startswith("M-"):
            yield b"\x1b" + token[2:].encode()
        else:
            for char in token:
                yield char.encode()


def run(exe, keys):
    reader, writer = os.pipe()
    os.set_inheritable(writer, True)
    pid, fd = pty.fork()
    if pid == 0:
        termios.tcsetwinsize(0, (24, 100))
        os.execve(exe, [str(exe), str(writer)], dict(
            TERM="xterm-256color", INPUTRC="/dev/null", LC_ALL="C.UTF-8",
            HOME="/nonexistent"))
    os.close(writer)
    wire = bytearray()
    deadline = time.monotonic() + 5

    def receive(wait):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"{exe} {keys!r}: {wire[-160:]!r}")
        if not select.select([fd], [], [], min(wait, remaining))[0]:
            return False
        old = len(wire)
        try:
            chunk = os.read(fd, 65536)
        except OSError as e:
            if e.errno != errno.EIO:
                raise
            chunk = b""
        if not chunk:
            raise EOFError
        wire.extend(chunk)
        # Crossterm asks for the prompt anchor at startup and on host calls.
        if b"\x1b[6n" in wire[max(0, old-3):]:
            os.write(fd, b"\x1b[1;1R")
        return True

    try:
        try:
            while b"u> " not in wire:
                receive(1)
            # A single write per logical key. Wait for printable echo before
            # typing on, so GNU's typeahead optimization cannot batch the run.
            for key in [*keys, b"\x1d", b"\r"]:
                while receive(0.002):
                    pass
                os.write(fd, key)
                if key.decode().isprintable():
                    while not receive(0.1):
                        pass
            while True:
                receive(1)
        except EOFError:
            pass
    finally:
        os.close(fd)
        if time.monotonic() >= deadline:
            os.kill(pid, signal.SIGKILL)
        _, status = os.waitpid(pid, 0)
        with os.fdopen(reader, "rb") as result:
            record = result.read()
    if status or not record:
        raise RuntimeError(f"{exe} {keys!r} status={status}: {wire[-160:]!r}")
    version, point, line = record.removesuffix(b"\n").decode().split(" ")
    if version != "8.3":
        raise ValueError(f"{exe} reports {version}")
    return dict(buffer=bytes.fromhex(line).decode(), point=int(point),
                bells=wire.count(7), wire64=base64.b64encode(wire).decode())


def compare(binaries, keys):
    gnu, ruline = (run(binaries / name, keys) for name in ("gnu", "ruline"))
    diffs = [field for field in ("buffer", "point", "bells") if gnu[field] != ruline[field]]
    return dict(keys_hex=b"".join(keys).hex(), gnu=gnu, ruline=ruline,
                verdict="DIVERGENCE" if diffs else "MATCH", diffs=diffs)


def cases(path):
    for line in path.read_text().splitlines():
        if line and not line.startswith("#"):
            yield line.split(maxsplit=1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    parser.add_argument("cases", nargs="?", type=Path, default=HERE / "cases.txt")
    parser.add_argument("--check", action="store_true", help="fail on any divergence")
    args = parser.parse_args()
    failures = 0
    for name, spec in cases(args.cases):
        pair = compare(args.binaries, list(strokes(spec)))
        failures += bool(pair["diffs"])
        print(json.dumps(dict(id=name, keys=spec, **pair), ensure_ascii=False), flush=True)
    if args.check and failures:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
