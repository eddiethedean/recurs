"""Run from a Python environment containing the release wheel."""

import json
import platform
import subprocess
import sys
import tempfile
from importlib import metadata

from fetch import HERE, PINS, fetch
from report import report


def run(out=None):
    version = platform.python_version()
    source = fetch(version)
    out = out or HERE.parents[1] / "target" / "reports" / version
    out.mkdir(parents=True, exist_ok=True)
    info = {
        "python": version,
        "platform": platform.platform(),
        "commit": PINS[version],
        "rustc": subprocess.check_output(["rustc", "-V"], text=True).strip(),
        "package": metadata.version("rust-re"),
        "wheel": metadata.distribution("rust-re").read_text("WHEEL"),
    }
    (out / "environment.json").write_text(json.dumps(info, indent=2))
    for mode in ["host", "wheel"]:
        with (
            tempfile.TemporaryDirectory() as cwd,
            (out / f"{mode}.log").open("w") as log,
        ):
            subprocess.run(
                [
                    sys.executable,
                    "-I",
                    HERE / "worker.py",
                    source,
                    mode,
                    out / f"{mode}.json",
                ],
                cwd=cwd,
                stderr=log,
                timeout=180,
                check=True,
            )
    return version, out


if __name__ == "__main__":
    version, out = run()
    report(version, PINS[version], out, HERE / "baseline.json")
    if len(sys.argv) > 1:
        from pathlib import Path

        from reference import migrate_reference

        path = Path(sys.argv[1]).resolve()
        baseline = migrate_reference(path, version, out) if path.is_dir() else path
        report(version, PINS[version], out, baseline, current=False)
