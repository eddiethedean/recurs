"""Run with the installed wheel on macOS or Linux. Each round uses a fresh process."""

import csv
import importlib
import json
import platform
import resource
import statistics
import subprocess
import sys
import timeit


def measure(engine, size, kind, case):
    module = importlib.import_module(engine)
    binary = kind == "bytes"
    needle = b"BUG-" if binary else "BUG-"
    fill = {"bytes": b"\xff", "ascii": "x", "utf8": "é"}[kind]
    hit = case == "late"
    subject = fill * ((size - 4 * hit) // (2 if kind == "utf8" else 1))
    if hit:
        subject += needle
    search = module.compile(needle).search
    result = search(subject)
    if hit:
        assert result.span() == (len(subject) - 4, len(subject))
    else:
        assert result is None
    timer = timeit.Timer(lambda: search(subject))
    count = {32: 5000, 4096: 100, 1048576: 2}[size]
    timer.timeit(count)
    samples = timer.repeat(5, count)
    rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    kib = rss / 1024 if sys.platform == "darwin" else rss
    return len(subject), round(statistics.median(samples) * 1e9 / count, 1), round(kib)


def report():
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "python",
            "platform",
            "engine",
            "bytes",
            "units",
            "kind",
            "case",
            "round1_ns",
            "round2_ns",
            "round3_ns",
            "median_ns",
            "range_ns",
            "peak_kib",
        ]
    )
    for size in (32, 4096, 1048576):
        for kind in ("ascii", "utf8", "bytes"):
            for case in ("late", "miss"):
                for engine in ("re", "recurs"):
                    cmd = [
                        sys.executable,
                        "-I",
                        __file__,
                        engine,
                        str(size),
                        kind,
                        case,
                    ]
                    rounds = [
                        json.loads(subprocess.check_output(cmd, timeout=30))
                        for _ in range(3)
                    ]
                    times = [row[1] for row in rounds]
                    writer.writerow(
                        [
                            platform.python_version(),
                            platform.platform(),
                            engine,
                            size,
                            rounds[0][0],
                            kind,
                            case,
                            *times,
                            statistics.median(times),
                            round(max(times) - min(times), 1),
                            max(row[2] for row in rounds),
                        ]
                    )


if __name__ == "__main__":
    if len(sys.argv) == 1:
        report()
    else:
        _, engine, size, kind, case = sys.argv
        print(json.dumps(measure(engine, int(size), kind, case)))
