#!/usr/bin/env python3
"""Build the pinned text-only UU controller for macOS or Linux."""
import argparse
import fcntl
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent


def run(*arguments, cwd=None):
    subprocess.run(arguments, cwd=cwd, check=True)


def known_patches(record):
    """Prefer the recorded patch, then revisions shipped in this repository."""
    if record.is_file():
        yield record.read_bytes()
    history = subprocess.run(["git", "log", "-32", "--format=%H", "--", "macos-headless.patch"],
                             cwd=ROOT, capture_output=True, text=True)
    if history.returncode == 0:
        for commit in history.stdout.splitlines():
            patch = subprocess.run(["git", "show", commit + ":macos-headless.patch"],
                                   cwd=ROOT, capture_output=True)
            if patch.returncode == 0:
                yield patch.stdout


def apply_compatibility(source, patch, record, previous):
    """Upgrade only a known patch; retain unrelated edits and roll back conflicts."""
    def matches(path, reverse=False):
        arguments = ["git", "apply", "--check"] + (["--reverse"] if reverse else []) + [str(path)]
        return subprocess.run(arguments, cwd=source, capture_output=True).returncode == 0

    contents = patch.read_bytes()
    if matches(patch):
        run("git", "apply", str(patch), cwd=source)
    elif not matches(patch, reverse=True):
        for candidate in previous:
            if candidate == contents:
                continue
            with tempfile.NamedTemporaryFile(dir=source.parent, suffix=".patch") as saved:
                saved.write(candidate)
                saved.flush()
                old = Path(saved.name)
                if not matches(old, reverse=True):
                    continue
                run("git", "apply", "--reverse", str(old), cwd=source)
                try:
                    if not matches(patch):
                        raise RuntimeError("Cached local changes conflict with the updated patch")
                    run("git", "apply", str(patch), cwd=source)
                except BaseException:
                    run("git", "apply", str(old), cwd=source)
                    raise
                break
        else:
            raise RuntimeError("Build checkout has unknown changes; it was preserved without modification")
    temporary = record.with_suffix(".new")
    temporary.write_bytes(contents)
    temporary.replace(record)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    profiles = parser.add_mutually_exclusive_group()
    profiles.add_argument("--release", action="store_true", help="Use optimized binaries (the default).")
    profiles.add_argument("--debug", action="store_true", help="Use a faster, unoptimized development build.")
    parser.add_argument("--install", action="store_true", help="Install the uu entry in ~/.local/bin.")
    parser.add_argument("--target", help="Cross-build a Rust Linux target into .build/dist/TARGET/bin.")
    args = parser.parse_args()
    if sys.platform not in ["darwin", "linux"]:
        raise RuntimeError("The build currently supports macOS and Linux controllers")
    if args.target and ("linux" not in args.target or not re.fullmatch(r"[A-Za-z0-9_.-]+", args.target)):
        raise RuntimeError("Cross-build currently supports Linux targets only")
    if args.target and args.install:
        raise RuntimeError("Cross-built files are packaged separately; omit --install")
    commands = ["git", "cargo"]
    if sys.platform == "darwin" and not args.target:
        commands.append("swiftc")
    for command in commands:
        if shutil.which(command) is None:
            raise RuntimeError(f"Required command is missing: {command}")
    cache = ROOT / ".build"
    cache.mkdir(exist_ok=True)
    with (cache / "build.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        build(not args.debug, args.target)
        if args.install:
            install_entry()


def install_entry():
    """Add the short entry without replacing an unrelated installed command."""
    directory = Path.home() / ".local/bin"
    directory.mkdir(parents=True, exist_ok=True)
    entry = directory / "uu"
    target = ROOT / "bin/uu-headless"
    if entry.is_symlink() and entry.resolve() == target.resolve():
        return
    if entry.exists() or entry.is_symlink():
        raise RuntimeError("~/.local/bin/uu already exists; it was preserved")
    entry.symlink_to(target)
    print("Installed:", entry)


def prepare_checkout(cache, repository, commit):
    """Stage a pin change without resetting an older patched checkout."""
    source = cache / "upstream"
    if source.exists():
        if source.is_symlink() or not (source / ".git").is_dir():
            raise RuntimeError("Unexpected build cache; existing files were preserved")
        current = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=source, text=True).strip()
        if current == commit:
            return source

    with tempfile.TemporaryDirectory(prefix="fetch-", dir=cache) as tmp:
        fresh = Path(tmp) / "source"
        fresh.mkdir()
        run("git", "init", "-q", cwd=fresh)
        run("git", "remote", "add", "origin", repository, cwd=fresh)
        run("git", "fetch", "--depth=1", "origin", commit, cwd=fresh)
        run("git", "checkout", "--detach", "FETCH_HEAD", cwd=fresh)
        actual = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=fresh, text=True).strip()
        if actual != commit:
            raise RuntimeError("Fetched checkout differs from the pinned upstream commit")
        if source.exists():
            backup = Path(tempfile.mkdtemp(prefix="previous-", dir=cache)) / "upstream"
            source.rename(backup)
            print("Previous upstream checkout preserved at", backup)
        fresh.rename(source)
    return source


def build(release, target=None):
    repository, commit = (ROOT / "UPSTREAM.txt").read_text().splitlines()[:2]
    if repository != "https://github.com/VallierDev/uu-remote-linux" or not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise RuntimeError("Unexpected upstream source configuration")
    source = prepare_checkout(ROOT / ".build", repository, commit)
    record = ROOT / ".build/applied-headless.patch"
    apply_compatibility(source, ROOT / "macos-headless.patch", record, known_patches(record))

    build = ["cargo", "build", "--locked", "--features", "headless-tools", "--bin", "uuremote-viewer"]
    if target:
        build.extend(["--target", target])
    if release:
        build.append("--release")
    run(*build, cwd=source)
    profile = "release" if release else "debug"
    destination = ROOT / ".build/dist" / target / "bin" if target else ROOT / "bin"
    destination.mkdir(parents=True, exist_ok=True)
    # Compile the login bridge once instead of interpreting Swift on each new
    # broker. It still reads credentials only in memory and immediately execs.
    names = []
    if sys.platform == "darwin" and not target:
        login = destination / "uu-headless-login.new"
        run("swiftc", "-O", str(ROOT / "scripts/credentials.swift"), "-o", str(login))
        names.append("uu-headless-login")
    native = ["cargo", "build", "--locked", "--manifest-path", str(ROOT / "Cargo.toml"),
              "--target-dir", str(ROOT / ".build/native")]
    if release:
        native.append("--release")
    if target:
        native.extend(["--target", target])
    run(*native, cwd=ROOT)

    # Prepare all artifacts before replacing anything. Running brokers retain
    # their executable inode and config.json is never rewritten by a build.
    backend_output = source / "target" / target if target else source / "target"
    native_output = ROOT / ".build/native" / target if target else ROOT / ".build/native"
    for name, artifact in [
        ("uuremote-viewer", backend_output / profile / "uuremote-viewer"),
        ("uu-headless", native_output / profile / "uu-headless"),
    ]:
        shutil.copy2(artifact, destination / (name + ".new"))
    for name in names + ["uuremote-viewer", "uu-headless"]:
        (destination / (name + ".new")).replace(destination / name)
        print("Built:", destination / name)
    alias = destination / "uu"
    if not alias.exists() and not alias.is_symlink():
        alias.symlink_to("uu-headless")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, OSError, subprocess.CalledProcessError) as error:
        print(f"Build failed: {error}", file=sys.stderr)
        raise SystemExit(1)
