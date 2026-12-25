"""Reject missing or unexpected distributions before publication."""

import argparse
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "manylinux_2_28_x86_64",
    "manylinux_2_28_aarch64",
    "musllinux_1_2_x86_64",
    "musllinux_1_2_aarch64",
    "macosx_11_0_arm64",
    "win_amd64",
    "win_arm64",
}


def check(directory, version, sdist=False, *, without_macos=False):
    if sdist and without_macos:
        raise ValueError("Release distributions require macOS wheels")
    platforms = PLATFORMS - {"macosx_11_0_arm64"} if without_macos else PLATFORMS
    expected = {
        f"recurs-{version}-cp3{minor}-cp3{minor}-{platform}.whl"
        for minor in range(11, 16)
        for platform in platforms
    }
    if sdist:
        expected.add(f"recurs-{version}.tar.gz")
    for file in directory.iterdir():
        if not file.is_file() or file.name not in expected:
            raise ValueError(f"Unexpected distribution: {file.name}")
        expected.remove(file.name)
    if expected:
        raise ValueError(f"Missing distributions: {sorted(expected)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--sdist", action="store_true")
    parser.add_argument("--without-macos", action="store_true")
    args = parser.parse_args()
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
    check(
        args.directory,
        workspace["package"]["version"],
        args.sdist,
        without_macos=args.without_macos,
    )
