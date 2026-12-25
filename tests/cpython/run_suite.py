"""Run from a Python environment containing the release wheel."""

import json
import platform
import subprocess
import sys
import tempfile
from importlib import metadata

from fetch import HERE, PINS, fetch
from report import report

PYTHON_PACKAGE = "recurs"


def run(out=None, *, package=PYTHON_PACKAGE):
    version = platform.python_version()
    source = fetch(version)
    out = out or HERE.parents[1] / "target" / "reports" / version
    out.mkdir(parents=True, exist_ok=True)
    dist = metadata.distribution(package)
    info = {
        "python": version,
        "platform": platform.platform(),
        "commit": PINS[version],
        "rustc": subprocess.check_output(["rustc", "-V"], text=True).strip(),
        "package": dist.version,
        "wheel": dist.read_text("WHEEL"),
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
                    package,
                ],
                cwd=cwd,
                stderr=log,
                timeout=180,
                check=True,
            )
    return version, out


if __name__ == "__main__":
    # Only the candidate must satisfy the matching and compiler contracts.
    with tempfile.TemporaryDirectory() as cwd:
        for fixture in (
            "compile_checks.py",
            "literal_checks.py",
            "capture_checks.py",
            "advanced_checks.py",
        ):
            for mode in ("host", "wheel"):
                subprocess.run(
                    [sys.executable, "-I", HERE / fixture, mode],
                    cwd=cwd,
                    timeout=30,
                    check=True,
                )
        for fixture in (
            "interrupt_check.py",
            "optimization_checks.py",
            "result_checks.py",
            "linear_checks.py",
        ):
            subprocess.run(
                [sys.executable, "-I", HERE / fixture],
                cwd=cwd,
                timeout=10,
                check=True,
            )
    version, out = run()
    report(version, PINS[version], out, HERE / "baseline.json")
    if len(sys.argv) > 1:
        from pathlib import Path

        from reference import migrate_reference

        path = Path(sys.argv[1]).resolve()
        baseline = migrate_reference(path, version, out) if path.is_dir() else path
        report(version, PINS[version], out, baseline, current=False)
