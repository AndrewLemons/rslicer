#!/usr/bin/env python3
"""Runs a command and kills it when it uses too much memory or time.

    tools/capped.py [--gb 4] [--seconds 120] [--tests-only] command [argument...]

macOS has no working memory limit per process (`ulimit -v` is ignored), and one runaway program can take the whole
machine down with it. Memory is that of the command and all processes in its group, compressed pages included.
Exit codes: the command's own, 137 over the memory limit, 124 out of time.

`.cargo/config.toml` starts everything through this with `--tests-only`, so that no test runs without a limit. Other
programs, such as `cargo xtask`, which builds, are then started as they are.
"""

import argparse
import ctypes
import os
import re
import signal
import subprocess
import sys
import time

INTERVAL = 0.05
# Cargo adds a hash to the names of tests, but not to those of programs and examples.
TEST = re.compile(r"-[0-9a-f]{16}$")
PROC_PGRP_ONLY = 2
RUSAGE_INFO_V0 = 0


class Usage(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, ctypes.c_uint64)
        for name in ("user", "system", "idle_wakeups", "wakeups", "pageins", "wired", "resident", "footprint",
                     "started", "exited")
    ]


def group_bytes(libc, group):
    pids = (ctypes.c_int * 4096)()
    size = libc.proc_listpids(PROC_PGRP_ONLY, group, pids, ctypes.sizeof(pids))
    total = 0
    for pid in pids[: max(size, 0) // ctypes.sizeof(ctypes.c_int)]:
        usage = Usage()
        if pid and libc.proc_pid_rusage(pid, RUSAGE_INFO_V0, ctypes.byref(usage)) == 0:
            total += usage.footprint
    return total


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--gb", type=float, default=4)
    parser.add_argument("--seconds", type=float, default=120)
    parser.add_argument("--tests-only", action="store_true")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    if not options.command:
        parser.error("no command given")
    if options.tests_only and not TEST.search(options.command[0]):
        os.execvp(options.command[0], options.command)
    if sys.platform != "darwin":
        sys.exit("capped.py: only works on macOS; use `systemd-run -p MemoryMax=` on Linux")

    libc = ctypes.CDLL("/usr/lib/libSystem.dylib")
    limit, started, peak, pause = options.gb * 1e9, time.monotonic(), 0, 0.002
    child = subprocess.Popen(options.command, start_new_session=True)

    def kill():
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass

    def stop(number, _frame):
        kill()
        sys.exit(128 + number)

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, stop)
    try:
        while child.poll() is None:
            peak = max(peak, group_bytes(libc, child.pid))
            if peak > limit:
                print(f"capped.py: killed at {peak / 1e9:.1f} GB (limit {options.gb:g} GB)", file=sys.stderr)
                return 137
            if time.monotonic() - started > options.seconds:
                print(f"capped.py: killed after {options.seconds:g} s", file=sys.stderr)
                return 124
            time.sleep(pause)
            # Most tests take milliseconds.
            pause = min(2 * pause, INTERVAL)
        code = child.returncode
        return code if code >= 0 else 128 - code
    finally:
        # Also ends processes the command left behind.
        kill()


if __name__ == "__main__":
    sys.exit(main())
