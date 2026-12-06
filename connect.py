#!/usr/bin/env python3
"""Compatibility entry for a direct UU connection or a metadata check."""
import os
from pathlib import Path
import sys


def main():
    executable = Path(__file__).resolve().parent / "bin/uu-headless"
    arguments = sys.argv[1:]
    mode = "check" if "--check" in arguments else "connect"
    arguments = [argument for argument in arguments if argument != "--check"]
    try:
        os.execv(str(executable), [str(executable), mode, *arguments])
    except OSError:
        print("Build the native client first: python3 scripts/build.py", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
