#!/usr/bin/env python3
"""Compatibility entry; the native Rust client owns connection and forwarding."""
import os
from pathlib import Path
import sys


def main():
    executable = Path(__file__).resolve().parent.parent / "bin/uu-headless"
    try:
        os.execv(str(executable), [str(executable), "terminal", *sys.argv[1:]])
    except OSError:
        print("Build the native client first: python3 scripts/build.py", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
