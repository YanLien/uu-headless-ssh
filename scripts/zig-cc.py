#!/usr/bin/env python3
"""Adapt cc-rs's Rust target argument to Zig's glibc-versioned target syntax."""
import os
import sys

arguments = []
skip = False
for argument in sys.argv[1:]:
    if skip:
        skip = False
        continue
    if argument in ["-target", "--target"]:
        skip = True
    elif not argument.startswith("--target="):
        arguments.append(argument)
os.execvp("zig", ["zig", "cc", "-target", os.environ.get("UU_ZIG_TARGET", "x86_64-linux-gnu.2.28"), *arguments])
