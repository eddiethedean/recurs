"""Compare the full suite by ID. Host-only successes never earn package credit."""

import json
import tomllib
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
OWNERS = tomllib.loads((HERE / "coverage.toml").read_text())
TARGETS = OWNERS.pop("targets")


def owner(key, groups_by_kind=OWNERS):
    short = key.removeprefix("test.test_re.")
    groups = [kind for kind, ids in groups_by_kind.items() if short in ids]
    if len(groups) != 1:
        raise ValueError(f"Review ownership for {key}")
    return groups[0]


def compare(host, wheel, previous, *, ownership=None, reasons=None):
    if not host or host.keys() != wheel.keys() or host.keys() != previous.keys():
        raise RuntimeError("Missing or unreviewed test IDs")
    counts = Counter()
    errors = []
    for key, reference in host.items():
        group = owner(key)
        if ownership is not None and group != owner(key, ownership):
            errors.append(
                f"{key}: ownership changed from {owner(key, ownership)} to {group}"
            )
        candidate = wheel[key]
        status = candidate["status"]
        prior = previous[key]
        if reference["status"] == "skip":
            if prior != "skip":
                errors.append(f"{key}: {prior} -> skip")
            elif reasons is not None and reasons.get(key) != reference["reason"]:
                errors.append(f"{key}: skip reason changed")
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


def outcomes(expected):
    return {case: status for status, ids in expected["cases"].items() for case in ids}


def historical_owners(baseline, expected):
    # Package is the default. Older releases kept only a coverage.toml file.
    if "ownership" in expected:
        groups = {"package": [], "mixed": [], "host": []}
        for key in outcomes(expected):
            group = expected["ownership"].get(key, "package")
            groups[group].append(key.removeprefix("test.test_re."))
        return groups
    groups = tomllib.loads(Path(baseline).with_name("coverage.toml").read_text())
    groups.pop("targets", None)
    return groups


def milestone_errors(wheel, inventory):
    """Select version-specific targets from the reviewed IDs, never the candidate."""
    errors = []
    for short, milestone in TARGETS.items():
        if milestone not in ("0.2", "0.3", "0.4", "0.5"):
            continue
        key = f"test.test_re.{short}"
        if milestone in ("0.4", "0.5") and key not in inventory:
            continue
        status = wheel.get(key, {}).get("status", "missing")
        if owner(key) != "package" or status != "pass":
            errors.append(f"{key}: required {milestone} package pass, got {status}")
    return errors


def report(version, sha, out, baseline, *, current=True):
    expected = json.loads(Path(baseline).read_text())[version]
    if expected["commit"] != sha:
        raise RuntimeError("Test revision changed. Review pins and baseline together.")
    host, wheel = [
        json.loads((out / f"{mode}.json").read_text()) for mode in ("host", "wheel")
    ]
    previous = outcomes(expected)
    counts, errors = compare(
        host,
        wheel,
        previous,
        ownership=historical_owners(baseline, expected),
        reasons=expected["skip_reasons"] if current else expected.get("skip_reasons"),
    )
    if current:
        errors.extend(milestone_errors(wheel, previous))
        for key, row in wheel.items():
            if row["status"] == "pass" and previous[key] != "pass":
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
    package_version = json.loads((out / "environment.json").read_text())["package"]
    summary = f"""### CPython {version} • recurs {package_version}

| Suite IDs | Suite passes | Host only | Upstream skips | Package passes | Unsupported | Failed | Gate errors |
| --- | --- | --- | --- | --- | --- | --- | --- |
| {len(host)} | {suite_passed}/{len(host) - counts["skip"]} | {counts["host_only"]} | {counts["skip"]} | {passed}/{total} | {counts["unsupported"]} | {counts["fail"]} | {len(errors)} |

Suite commit `{sha}`
"""
    (out / "summary.md").write_text(summary + "\n".join(errors))
    print(summary)
    if errors:
        raise SystemExit("\n".join(errors))
