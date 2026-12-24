"""Select a regression reference and handle reviewed CPython pin migrations."""

import json
import platform
import re
import subprocess
import sys
import tomllib
from pathlib import Path

from fetch import HERE, PINS
from report import compare, historical_owners, outcomes, owner


def actions_pages(endpoint):
    output = subprocess.check_output(
        [
            "gh",
            "api",
            "--paginate",
            "--slurp",
            f"repos/{{owner}}/{{repo}}/actions/{endpoint}",
        ],
        text=True,
    )
    return json.loads(output)


def publication_check():
    """Match successful release jobs to the exact tag and its peeled commit."""
    runs = {}
    for page in actions_pages(
        "workflows/release.yml/runs?event=push&status=success&per_page=100"
    ):
        for run in page["workflow_runs"]:
            if run["event"] == "push" and run["conclusion"] == "success":
                runs.setdefault((run["head_branch"], run["head_sha"]), []).append(
                    run["id"]
                )

    def published(tag):
        sha = subprocess.check_output(
            ["git", "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}"], text=True
        ).strip()
        for run_id in runs.get((tag, sha), []):
            jobs = {
                job["name"]
                for page in actions_pages(f"runs/{run_id}/jobs?per_page=100")
                for job in page["jobs"]
                if job["conclusion"] == "success"
            }
            # A tag update can produce a successful workflow with skipped jobs.
            if {"crates", "pypi"} <= jobs:
                return True
        return False

    return published


def release_base(tag, tags, *, published):
    def parse(name):
        if re.fullmatch(r"v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", name):
            return tuple(map(int, name[1:].split(".")))

    version = parse(tag)
    if version is None:
        raise ValueError(f"Invalid release tag: {tag}")
    if version == (0, 1, 0):
        return None
    major, minor, patch = version
    earlier = [v for name in tags if (v := parse(name)) and v < version]
    if patch:
        earlier = [v for v in earlier if v[:2] == version[:2]]
    elif minor:
        earlier = [v for v in earlier if v[:2] == (major, minor - 1)]
    else:
        earlier = [v for v in earlier if v[0] == major - 1]
    for v in sorted(earlier, reverse=True):
        candidate = "v" + ".".join(map(str, v))
        if published(candidate):
            return candidate
    raise RuntimeError(f"No previous release with verified publication for {tag}")


def old_pin(version, baseline):
    line = version.rsplit(".", 1)[0]
    matches = [v for v in baseline if v.rsplit(".", 1)[0] == line]
    if len(matches) != 1:
        raise RuntimeError(f"Expected one previous pin for {line}")
    return matches[0]


def migrate(old, owners, host, wheel, reviewed, *, candidate):
    """Keep historical protection for shared IDs, then compare on identical pins."""
    prior = outcomes(old)
    added = sorted(host.keys() - prior.keys())
    removed = sorted(prior.keys() - host.keys())
    delta = {"added": added, "removed": removed}
    if (added or removed) and reviewed.get(old["commit"]) != delta:
        raise RuntimeError(f"Review test ID changes for {old['commit']}: {delta}")
    shared = host.keys() & prior.keys()
    if not shared or not (host.keys() == wheel.keys() == candidate.keys()):
        raise RuntimeError("Incomplete reference run")

    def subset(rows):
        return {k: rows[k] for k in shared}

    _, errors = compare(
        subset(host),
        # A strengthened upstream assertion can break the old build. The
        # candidate must retain historical coverage and pass that assertion.
        subset(candidate),
        subset(prior),
        ownership=owners,
        reasons=old.get("skip_reasons"),
    )
    if errors:
        raise RuntimeError("\n".join(errors))
    # Validate added tests too, including host failures and unmatched skips.
    statuses = {key: row["status"] for key, row in wheel.items()}
    _, errors = compare(host, wheel, statuses)
    if errors:
        raise RuntimeError("\n".join(errors))
    return statuses


def migrate_reference(root, version, out):
    baseline = root / "tests/cpython/baseline.json"
    history = json.loads(baseline.read_text())
    old = history[old_pin(version, history)]
    if old["commit"] == PINS[version] and version in history:
        return baseline
    ref = out / "reference"
    package = tomllib.loads((root / "pyproject.toml").read_text())["project"]["name"]
    subprocess.run(
        [root / "venv/bin/python", HERE / "reference.py", "run", ref, package],
        check=True,
    )
    host, wheel = [
        json.loads((ref / f"{mode}.json").read_text()) for mode in ("host", "wheel")
    ]
    current = json.loads((HERE / "baseline.json").read_text())[version]
    statuses = migrate(
        old,
        historical_owners(baseline, old),
        host,
        wheel,
        current.get("migrations", {}),
        candidate=json.loads((out / "wheel.json").read_text()),
    )
    cases = {}
    for key, status in statuses.items():
        cases.setdefault(status, []).append(key)
    reasons = {k: host[k]["reason"] for k in cases.get("skip", [])}
    path = ref / "baseline.json"
    path.write_text(
        json.dumps(
            {
                version: {
                    "commit": PINS[version],
                    "cases": cases,
                    "skip_reasons": reasons,
                    "ownership": {
                        k: owner(k) for k in statuses if owner(k) != "package"
                    },
                }
            },
            indent=2,
        )
    )
    return path


if __name__ == "__main__":
    if sys.argv[1] == "tag":
        tags = subprocess.check_output(["git", "tag", "--list"], text=True).splitlines()
        if sys.argv[2] != "v0.1.0":
            base = release_base(sys.argv[2], tags, published=publication_check())
            print(f"refs/tags/{base}")
    elif sys.argv[1] == "pin":
        version = platform.python_version()
        history = json.loads(Path(sys.argv[2]).read_text())
        pin = old_pin(version, history)
        if pin != version or history[pin]["commit"] != PINS[version]:
            print(pin)
    elif sys.argv[1] == "run":
        from run_suite import run

        run(Path(sys.argv[2]), package=sys.argv[3])
