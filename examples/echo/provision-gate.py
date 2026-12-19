#!/usr/bin/env python3
"""Install the private Echo gate files required by the public Lift example."""
import argparse
import os
from pathlib import Path
import stat
import sys
import tempfile


def echo_root(value):
    root = Path(value).resolve(strict=True)
    if not (root / "Package.swift").is_file() or not any(
        (root / mobile / "Echo.xcodeproj/project.pbxproj").is_file()
        for mobile in ("Apps/Mobile", "Mobile")
    ):
        raise ValueError(f"{root} must be the root of an Echo checkout")
    return root


def regular_path(root, relative):
    path = root
    for part in relative.parts:
        path = path / part
        if path.is_symlink():
            raise ValueError(f"refusing to follow a symlink at {path}")
    if path.exists() and not path.is_file():
        raise ValueError(f"expected a regular file at {path}")
    return path


def install(source, destination):
    inventory = Path(__file__).with_name("gate-files.txt").read_text().splitlines()
    # rules-selftest.sh enumerates its case directories itself. A new case or
    # input outside this audited inventory must be reviewed before provisioning.
    scripts = source / "internal/scripts"
    paths = {Path(name) for name in inventory}
    fixtures = Path("fixtures/rules")
    cases = {Path(*p.parts[:4]) for p in paths if p.is_relative_to(fixtures)}
    actual_cases = {p.relative_to(scripts) for p in (scripts / fixtures).glob("*/*") if p.is_dir()}
    if cases != actual_cases:
        raise ValueError("rule cases differ from gate-files.txt; review the source gate inventory")
    for directory in [fixtures, Path("icon/Sources")]:
        for entry in (scripts / directory).rglob("*"):
            relative = entry.relative_to(scripts)
            if any(part.startswith(".") for part in relative.parts):
                continue
            if entry.is_symlink() or (entry.is_file() and relative not in paths):
                raise ValueError(f"unreviewed gate input {relative}; update gate-files.txt")
    pending = []
    for name in inventory:
        rel = Path("internal/scripts") / name
        if Path(name).is_absolute() or ".." in rel.parts:
            raise ValueError(f"invalid inventory path {name}")
        src = regular_path(source, rel)
        dst = regular_path(destination, rel)
        content = src.read_bytes()
        mode = stat.S_IMODE(src.stat().st_mode)
        if dst.exists():
            if dst.read_bytes() != content or (dst.stat().st_mode & 0o111) != (mode & 0o111):
                raise ValueError(f"existing file differs: {dst}")
        else:
            pending.append((dst, content, mode))

    # Stage complete files on the destination filesystem. link() publishes each
    # atomically and refuses to replace a file another process created meanwhile.
    for dst, content, mode in pending:
        dst.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=dst.parent) as tmp:
            tmp.write(content)
            tmp.flush()
            os.fchmod(tmp.fileno(), mode & 0o777)
            try:
                os.link(tmp.name, dst)
            except FileExistsError:
                if dst.is_symlink() or not dst.is_file() or dst.read_bytes() != content or (
                    dst.stat().st_mode & 0o111
                ) != (mode & 0o111):
                    raise ValueError(f"concurrent change at {dst}")
    print(f"Echo gate in {destination}: {len(pending)} installed, {len(inventory) - len(pending)} already present.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("maintainer_checkout")
    parser.add_argument("destination_checkout")
    args = parser.parse_args()
    try:
        install(echo_root(args.maintainer_checkout), echo_root(args.destination_checkout))
    except (OSError, ValueError) as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()
