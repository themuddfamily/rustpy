#!/usr/bin/env python3
"""Cargo target runner for CI: run one test binary with a time limit.

    ci-test-binary-timeout.py <seconds> <test binary> [arguments...]

Cargo runs every test binary through the configured runner. A binary that is
still running after the limit is stopped and reported by name, with the stacks
of its threads where the runner can take them (Linux with gdb), so one hung test
fails its binary in minutes instead of holding the job until the job timeout.
libtest itself names the test that is hanging ("has been running for over 60
seconds"). The exit status is the binary's own, or 124 after a timeout.
"""

import os
import shutil
import subprocess
import sys


def stacks(pid):
    """Prints the threads' stacks of the hung binary, best effort."""
    gdb = shutil.which("gdb")
    if not sys.platform.startswith("linux") or gdb is None:
        return
    command = [gdb, "-p", str(pid), "-batch", "-ex", "thread apply all bt"]
    # Yama's ptrace scope lets only an ancestor attach; CI runners allow sudo.
    if shutil.which("sudo"):
        command = ["sudo", "-n"] + command
    try:
        subprocess.run(command, stdin=subprocess.DEVNULL, timeout=120, check=False)
    except (OSError, subprocess.SubprocessError) as error:
        print(f"cannot take the stacks: {error}", file=sys.stderr, flush=True)


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    limit = float(sys.argv[1])
    command = sys.argv[2:]
    child = subprocess.Popen(command)
    try:
        status = child.wait(timeout=limit)
    except subprocess.TimeoutExpired:
        name = os.path.basename(command[0])
        message = f"{name} was still running after {limit:g} s and was stopped"
        print(f"::error title=Test binary timed out::{message}", flush=True)
        print(message, file=sys.stderr, flush=True)
        stacks(child.pid)
        child.kill()
        child.wait()
        return 124
    # A binary killed by a signal reports it as a shell would.
    return 128 - status if status < 0 else status


if __name__ == "__main__":
    sys.exit(main())
