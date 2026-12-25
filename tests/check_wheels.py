"""Reject missing, duplicate or unexpected distributions before publication."""

import argparse
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "manylinux_2_28_x86_64",
    "manylinux_2_28_aarch64",
    "musllinux_1_2_x86_64",
    "musllinux_1_2_aarch64",
    "macosx_x86_64",
    "macosx_arm64",
    "win_amd64",
    "win_arm64",
}


def check(directory, version, sdist=False):
    expected = {
        f"recurs-{version}-cp3{minor}-cp3{minor}-{platform}.whl"
        for minor in range(11, 16)
        for platform in PLATFORMS
    }
    if sdist:
        expected.add(f"recurs-{version}.tar.gz")
    for file in directory.iterdir():
        # macOS deployment targets vary by interpreter and CPU.
        key = re.sub(r"-macosx_\d+_\d+_", "-macosx_", file.name)
        if (
            not file.is_file()
            or key not in expected
            or (key == file.name and "-macosx_" in key)
        ):
            raise ValueError(f"Unexpected or duplicate distribution: {file.name}")
        expected.remove(key)
    if expected:
        raise ValueError(f"Missing distributions: {sorted(expected)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--sdist", action="store_true")
    args = parser.parse_args()
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
    check(args.directory, workspace["package"]["version"], args.sdist)
