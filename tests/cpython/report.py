"""Compare the full suite by ID. Host-only successes never earn package credit."""

import json
import tomllib
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
OWNERS = tomllib.loads((HERE / "coverage.toml").read_text())
TARGETS = OWNERS.pop("targets")


def owner(key):
    short = key.removeprefix("test.test_re.")
    groups = [kind for kind, ids in OWNERS.items() if short in ids]
    if len(groups) != 1:
        raise ValueError(f"Review ownership for {key}")
    return groups[0]


def compare(host, wheel, previous):
    if not host or host.keys() != wheel.keys() or host.keys() != previous.keys():
        raise RuntimeError("Missing or unreviewed test IDs")
    counts = Counter()
    errors = []
    for key, reference in host.items():
        group = owner(key)
        candidate = wheel[key]
        status = candidate["status"]
        prior = previous[key]
        if reference["status"] == "skip":
            if status != "skip" or reference["reason"] != candidate.get("reason"):
                errors.append(f"{key}: inconsistent skip")
            counts["skip"] += 1
            continue
        if reference["status"] != "pass":
            errors.append(f"{key}: broken host baseline")
        if status not in ("pass", "fail", "unsupported"):
            errors.append(f"{key}: unexpected {status}")
        if group == "host":
            counts["host_only"] += 1
            if status != "pass":
                errors.append(f"{key}: host-only check failed")
        else:
            counts[status] += 1
        if status != "pass" and status != prior:
            errors.append(f"{key}: {prior} -> {status}")
    return counts, errors


def report(version, sha, out, baseline, *, current=True):
    expected = json.loads(Path(baseline).read_text())[version]
    if expected["commit"] != sha:
        raise RuntimeError("Test revision changed. Review pins and baseline together.")
    host, wheel = [
        json.loads((out / f"{mode}.json").read_text()) for mode in ("host", "wheel")
    ]
    previous = {
        case: status for status, ids in expected["cases"].items() for case in ids
    }
    counts, errors = compare(host, wheel, previous)
    if current:
        for key, row in wheel.items():
            if row["status"] == "pass" and previous[key] in ("unsupported", "fail"):
                errors.append(f"{key}: record the new pass in baseline.json")
    open_cases = {
        k: TARGETS[k.removeprefix("test.test_re.")]
        for k, row in wheel.items()
        if owner(k) != "host" and row["status"] in ("unsupported", "fail")
    }
    (out / "ownership.json").write_text(
        json.dumps({key: owner(key) for key in wheel}, indent=2)
    )
    (out / "milestones.json").write_text(json.dumps(open_cases, indent=2))
    passed = counts["pass"]
    total = passed + counts["unsupported"] + counts["fail"]
    suite_passed = sum(r["status"] == "pass" for r in wheel.values())
    summary = f"""### CPython {version} • rust-re 0.1.0

| Suite IDs | Suite passes | Host only | Upstream skips | Package passes | Unsupported | Failed | Gate errors |
| --- | --- | --- | --- | --- | --- | --- | --- |
| {len(host)} | {suite_passed}/{len(host) - counts["skip"]} | {counts["host_only"]} | {counts["skip"]} | {passed}/{total} | {counts["unsupported"]} | {counts["fail"]} | {len(errors)} |

Suite commit `{sha}`
"""
    (out / "summary.md").write_text(summary + "\n".join(errors))
    print(summary)
    if errors:
        raise SystemExit("\n".join(errors))
