"""Extract only the test package from an immutable CPython revision."""

import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
PINS = tomllib.loads((HERE / "versions.toml").read_text())["commits"]


def fetch(version):
    sha = PINS[version]
    dest = HERE.parents[1] / "target" / "cpython" / sha
    if dest.is_dir():
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        archive = Path(tmp) / "src.tar.gz"
        subprocess.run(
            [
                "curl",
                "-fsSL",
                "--retry",
                "3",
                "-o",
                archive,
                f"https://codeload.github.com/python/cpython/tar.gz/{sha}",
            ],
            check=True,
        )
        root = Path(tmp) / "Lib"
        with tarfile.open(archive) as source:
            for member in source:
                path = Path(member.name)
                if (
                    member.isfile()
                    and path.parts[:3] == (f"cpython-{sha}", "Lib", "test")
                    and ".." not in path.parts
                ):
                    out = root.joinpath(*path.parts[2:])
                    out.parent.mkdir(parents=True, exist_ok=True)
                    out.write_bytes(source.extractfile(member).read())
        if not (root / "test/test_re.py").exists():
            raise RuntimeError("Missing suite")
        root.rename(dest)
    return dest


if __name__ == "__main__":
    print(fetch(sys.argv[1]))
