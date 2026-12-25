"""Render the features.py CSV as PNG bar charts and an optional PDF."""

import argparse
import csv
import math
import statistics
from collections import defaultdict
from contextlib import nullcontext
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.backends.backend_pdf import PdfPages

INK = "#182c44"
MUTED = "#50657a"
BLUE = "#345bb5"
GREEN = "#007b68"
LINE = "#dae3ed"


def read(path):
    pairs = defaultdict(dict)
    with path.open(newline="") as file:
        for row in csv.DictReader(file):
            key = row["section"], row["label"], row["kind"]
            if row["engine"] in pairs[key]:
                raise ValueError(f"Duplicate engine for {key}")
            pairs[key][row["engine"]] = row
    if not pairs or any(set(pair) != {"re", "recurs"} for pair in pairs.values()):
        raise ValueError("Expected a complete pair of rows per workload")
    return list(pairs.values())


def group(row):
    if row["section"] == "Compilation":
        return {
            "cold": "Cold compilation",
            "compile": "Repeated compilation",
            "churn": "Cache churn",
            "error": "Diagnostics",
            "warning": "Diagnostics",
        }[row["operation"]]
    if row["operation"].startswith("module."):
        return "Module calls"
    if row["section"] == "Calls and inputs":
        return "Precompiled calls and inputs"
    return (
        "PR 5 regression cases" if row["section"] == "Review cases" else row["section"]
    )


def canvas(title, note, count, meta, step):
    height = 172 + count * step
    fig = plt.figure(figsize=(11, height / 100), facecolor="white")
    ax = fig.add_axes([0, 0, 1, 1], xlim=(0, 1100), ylim=(height, 0))
    ax.axis("off")

    def label(x, y, value, size=10, color=INK, weight="normal", align="left"):
        ax.text(
            x,
            y,
            value,
            fontsize=size,
            color=color,
            fontweight=weight,
            ha=align,
            va="center",
        )

    system = meta["platform"].split("-")[0]
    machine = next(
        (arch for arch in ("arm64", "aarch64", "x86_64") if arch in meta["platform"]),
        "",
    )
    label(30, 24, "RECURS   /   PERFORMANCE", 9, GREEN, "bold")
    label(
        1070,
        24,
        f"recurs {meta['recurs']}    ·    CPython {meta['python']}    ·    {system} {machine}",
        9,
        MUTED,
        align="right",
    )
    label(30, 57, title, 20, INK, "bold")
    label(30, 89, note, 10, MUTED)
    ax.hlines(132, 30, 1070, color=LINE)
    for i in range(count):
        y = 132 + (i + 0.5) * step
        if i % 2 == 0:
            ax.axhspan(
                y - step / 2, y + step / 2, xmin=0.027, xmax=0.973, color="#f4f7fb"
            )
    return fig, ax, label, height


def overview(pairs, before=None):
    groups = defaultdict(list)
    fields = (
        "python",
        "platform",
        "section",
        "label",
        "kind",
        "operation",
        "pattern",
        "units",
        "hit",
    )
    for pair, base in zip(pairs, before or pairs, strict=True):
        ref = base["recurs" if before else "re"]
        current = pair["recurs"]
        if any(current[k] != ref[k] for k in fields):
            raise ValueError(f"Workload mismatch at {current['label']}")
        groups[group(ref)].append(float(current["median_ns"]) / float(ref["median_ns"]))
    reference = "previous recurs" if before else "re"

    ratios = [statistics.geometric_mean(values) for values in groups.values()]
    fig, ax, label, height = canvas(
        "How did optimization change recurs timings?"
        if before
        else "How long does recurs take relative to re?",
        f"{len(pairs)} workloads   /   Geometric mean of recurs time ÷ {reference} time in each group. Lower is better.",
        len(groups),
        pairs[0]["re"],
        37,
    )
    label(38, 117, "WORKLOAD", 9, MUTED, "bold")
    label(315, 117, "CASES", 9, MUTED, "bold", "right")
    label(
        350, 117, "←  Faster after" if before else "←  recurs faster", 10, GREEN, "bold"
    )
    label(
        951,
        117,
        "Slower after  →" if before else "re faster  →",
        10,
        BLUE,
        "bold",
        "right",
    )
    label(1060, 117, "RATIO", 9, MUTED, "bold", "right")
    extent = max(1, math.ceil(max(abs(math.log2(r)) for r in ratios)))
    scale = 300 / extent
    for i in range(-extent, extent + 1):
        x = 650 + i * scale
        ax.vlines(x, 132, height - 40, color=INK if i == 0 else LINE, lw=1, zorder=1)
        label(
            x,
            height - 20,
            (f"{2**i}×" if i >= 0 else f"1/{2**-i}×"),
            9,
            MUTED,
            align="center",
        )
    for i, ((name, values), ratio) in enumerate(
        zip(groups.items(), ratios, strict=True)
    ):
        y = 132 + (i + 0.5) * 37
        color = GREEN if ratio < 1 else BLUE
        label(38, y, name)
        label(315, y, len(values), 10, MUTED, align="right")
        ax.barh(y, math.log2(ratio) * scale, height=17, left=650, color=color, zorder=2)
        label(1060, y, f"{ratio:.2f}×", 11, color, "bold", "right")
    return fig


def detail(section, pairs, memory=False, previous=None):
    field = "peak_kib" if memory else "median_ns"
    step = 34
    note = (
        "Peak process RSS in MiB, including the interpreter and input. All bars start at zero and share a scale."
        if memory
        else "Median time per operation. Each pair uses its own scale. Shorter bars are faster. The ratio is recurs time ÷ re time."
    )
    if previous:
        note = "Median recurs time per operation on a common scale. Shorter bars are faster. The ratio is after ÷ before."
    title = "PR 5 regression cases" if section == "Review cases" else section
    fig, ax, label, height = canvas(title, note, len(pairs), pairs[0]["re"], step)
    for x, text, color in [
        (38, "WORKLOAD", MUTED),
        (307, "INPUT", MUTED),
        (794, "Before" if previous else "re", BLUE),
        (920, "After" if previous else "recurs", GREEN),
        (1060, "RATIO", MUTED),
    ]:
        label(x, 117, text, 10, color, "bold", "right" if x > 700 else "left")
    label(408, 117, "PEAK MEMORY" if memory else "ELAPSED TIME", 9, MUTED, "bold")
    maximum = max(float(row[field]) for pair in pairs for row in pair.values())
    if previous:
        maximum = max(float(pair["recurs"][field]) for pair in previous + pairs)
    for i, pair in enumerate(pairs):
        ref = pair["re"]
        y = 132 + (i + 0.5) * step
        label(38, y, ref["label"])
        kind = ref["kind"]
        if ref["section"].startswith("Search"):
            kind = {"text": "ASCII", "utf8": "Unicode", "bytes": "bytes"}[kind]
        if ref["section"] == "Review cases" and kind == "bytes":
            kind = f"{int(ref['units']):,} B"
        label(307, y, kind, 9, MUTED)
        a, b = (float(pair[e][field]) for e in ["re", "recurs"])
        if previous:
            a = float(previous[i]["recurs"][field])
        limit = maximum if memory or previous else max(a, b)
        unit, divisor = (
            ("MiB", 1024)
            if memory
            else ("ms", 1e6)
            if maximum >= 1e6 and (section != "Review cases" or limit >= 1e6)
            else ("µs", 1000)
            if maximum >= 1000
            else ("ns", 1)
        )
        for value, color, offset, x in [(a, BLUE, -5, 794), (b, GREEN, 5, 920)]:
            ax.barh(y + offset, 270 * value / limit, left=408, height=7, color=color)
            label(
                x,
                y,
                f"{value / divisor:,.3f} {unit}"
                if divisor >= 1000 and not memory
                else f"{value / divisor:,.2f} {unit}",
                10,
                color,
                align="right",
            )
        ratio = f"{b / a:.4f}×" if b / a < 0.01 else f"{b / a:.2f}×"
        label(1060, y, ratio, 10, GREEN if b < a else BLUE, "bold", "right")
    label(
        38,
        height - 20,
        "Maximum across three fresh processes per engine"
        if memory
        else "Three independent rounds per engine   /   Five timed batches per round",
        9,
        MUTED,
    )
    return fig


def render(source, output, pdf, before=None):
    pairs = read(source)
    output.mkdir(parents=True, exist_ok=True)
    sections = defaultdict(list)
    for pair in pairs:
        sections[pair["re"]["section"]].append(pair)
    with PdfPages(pdf) if pdf else nullcontext() as pages:

        def save(name, fig):
            fig.savefig(output / f"{name}.png", dpi=140)
            if pages:
                pages.savefig(fig)
            plt.close(fig)

        save("overview", overview(pairs))
        if before:
            baseline = read(before)
            save("changes", overview(pairs, baseline))
            if "Indexed access" in sections:
                # Exclude formatting, copying and pattern operations from the
                # direct Match comparison. overview already checked row alignment.
                def direct(rows):
                    return [
                        pair
                        for pair in rows
                        if pair["re"]["section"] == "Indexed access"
                        or (
                            pair["re"]["section"] == "Result access"
                            and pair["re"]["operation"]
                            in {
                                "group",
                                "named",
                                "getitem",
                                "groups",
                                "groupdict",
                                "start",
                                "end",
                                "span",
                                "regs",
                                "lastindex",
                                "lastgroup",
                            }
                        )
                    ]

                save(
                    "match-changes",
                    detail(
                        "Match access before and after optimization",
                        direct(pairs),
                        previous=direct(baseline),
                    ),
                )
            short = "Search · 32 B"
            if short in sections:
                prior = [p for p in baseline if p["re"]["section"] == short]
                save(
                    "short-changes",
                    detail(
                        "32 B searches before and after optimization",
                        sections[short],
                        previous=prior,
                    ),
                )
        for section, rows in sections.items():
            name = "-".join(section.lower().replace("·", "").split())
            save(name, detail(section, rows))
        if "Review cases" in sections:
            save(
                "review-memory",
                detail(
                    "Peak memory for PR 5 regression cases",
                    sections["Review cases"],
                    True,
                ),
            )
        if "Search · 1 MiB" in sections:
            save(
                "memory",
                detail(
                    "Peak memory for 1 MiB searches", sections["Search · 1 MiB"], True
                ),
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pdf", type=Path)
    parser.add_argument(
        "--before", type=Path, help="Previous CSV with identical workloads"
    )
    args = parser.parse_args()
    render(args.csv, args.output, args.pdf, args.before)
