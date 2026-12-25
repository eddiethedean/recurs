# recurs vs Python’s re

## 0.5.0 feature benchmarks

[View all 19 charts as a PDF](phase-0.5/recurs-vs-re.pdf) · [Optimized measurements](phase-0.5.csv) · [Earlier measurements](phase-0.5-before.csv)

Matching a text ticket and calling `groups()` took **128 ns**, down from 193 ns on the previous PR 5 wheel. Python’s `re` took 131 ns. Across 18 match-and-extract workloads, the new wheel was 1.33× faster than the previous wheel.

Both wheels ran the same 224 workloads on CPython 3.15.0. Each ratio is a geometric mean with equal weight per case. The first two columns compare each wheel with its own `re` run. The last column divides earlier recurs time by current recurs time.

| Workload | Earlier recurs ÷ re | Current recurs ÷ re | Speedup |
| --- | ---: | ---: | ---: |
| Captures and assertions | 1.26× | 1.04× | 1.27× |
| Cases with captures | 1.37× | 1.11× | 1.24× |
| Branches and repeats | 1.40× | 1.04× | 1.37× |
| Result access | 1.27× | 1.03× | 1.22× |
| Direct Match access | 1.43× | 1.27× | 1.12× |
| Match and extract | 1.46× | 1.09× | 1.33× |
| Search · 32 B | 0.89× | 0.83× | 1.07× |
| Search · 4 KiB | 0.30× | 0.15× | 2.05× |
| Search · 1 MiB | 0.18× | 0.08× | 2.51× |

The ten cases with captures are a subset of captures and assertions. They cover numbered, named and nested captures, capture inside a lookahead, and rollback on text and bytes. Direct Match access covers the eleven result operations from `group` through `lastgroup`. Those operations still take 27% longer than `re` on average. The broader result category also measures pattern equality, hashing, copying and other operations.

[Short searches](phase-0.5/short-changes.png) improved in all 12 cases and all 12 met the [1.05× latency target](../design.md#performance-and-memory-budgets). For eligible one-byte inputs, the matcher scans for the first literal byte in chunks bounded by the interrupt budget. A false prefix with more than 64 candidate starts remaining switches the scan to a full substring finder. This avoids repeated first-byte checks on dense inputs while keeping short searches inexpensive.

All workloads passed the result checks. The median range across rounds was 2.5% of the median for recurs and 4.7% for `re`. Treat small differences as inconclusive.

![Time ratios for optimized recurs versus the earlier wheel](phase-0.5/changes.png)

![Time ratios by workload for recurs and re](phase-0.5/overview.png)

The overview uses a logarithmic scale centered on equal time. Each step doubles or halves the ratio. Group values are geometric means with equal weight per workload. The detailed timing charts scale each pair independently so short operations remain visible. Use the printed times to compare across rows.

| Workloads | Bar graphs |
| --- | --- |
| Compilation, repeated calls, cache churn, errors and warnings | [Compilation](phase-0.5/compilation.png) |
| Precompiled and module calls, buffers, Unicode, windows and zero-width matches | [Calls and inputs](phase-0.5/calls-and-inputs.png) |
| Literals, escapes, sets, categories, dot, anchors and scoped flags | [Atoms and flags](phase-0.5/atoms-and-flags.png) |
| Alternatives, greedy and lazy quantifiers, empty matches and backtracking | [Branches and repeats](phase-0.5/branches-and-repeats.png) |
| Numbered and named captures, lookaround and rollback | [Captures and assertions](phase-0.5/captures-and-assertions.png) |
| Backreferences, conditions, atomic groups and possessive repeats | [References and atomicity](phase-0.5/references-and-atomicity.png) |
| Literal and repeated captures, delimiter misses and retries | [Capture runs](phase-0.5/capture-runs.png) |
| Fresh matches on text, bytes and bytearray followed by extraction | [Match and extract](phase-0.5/match-and-extract.png) |
| Unicode groups, unmatched defaults, multiple keys and large name tables | [Extra access](phase-0.5/extra-access.png) |
| Groups, spans, attributes, formatting and pattern operations | [Result access](phase-0.5/result-access.png) |
| PR 5 regressions with a greedy conditional, 5,000 skipped captures and million-byte possessive matches | [Time](phase-0.5/review-cases.png) · [Peak RSS](phase-0.5/review-memory.png) |
| Literal and ticket searches across ASCII, multibyte text and bytes | [32 B](phase-0.5/search-32-b.png) · [4 KiB](phase-0.5/search-4-kib.png) · [1 MiB](phase-0.5/search-1-mib.png) · [Peak RSS](phase-0.5/memory.png) |

### Reproduce the comparison

The [CSV](phase-0.5.csv) was measured on macOS arm64 with CPython 3.15.0, recurs commit 908bffc (earlier wheel 21dd25e), Rust 1.96.0 and maturin 1.14.1. The release profile uses full link-time optimization and one code generation unit. The installed release wheel runs outside the checkout’s import path. The runner uses only the standard library and the wheel. Use a GIL-enabled Python on macOS or Linux. Earlier supported interpreters skip unavailable features such as 3.15’s `prefixmatch` and 3.14’s strict end anchor.

```sh
python3.15 -m venv .venv
.venv/bin/python -m pip install maturin==1.14.1
.venv/bin/maturin build --locked --release -i .venv/bin/python
.venv/bin/python -m pip install --force-reinstall --no-deps target/wheels/recurs-0.5.0-cp315-*.whl
.venv/bin/python -I benchmarks/features.py --check
.venv/bin/python -I benchmarks/features.py > target/features.csv
```

Render the charts with a separate plotting environment if needed. The checked-in graphs use Matplotlib 3.11.2.

```sh
python3 -m venv target/plots
target/plots/bin/python -m pip install matplotlib==3.11.2
target/plots/bin/python benchmarks/charts.py target/features.csv target/charts --before benchmarks/phase-0.5-before.csv --pdf target/recurs-vs-re.pdf
```

### What the measurements include

- The [workload definitions](features.py) compare results before timing. Match checks include success or failure, spans, captured values, last group and window. The representation check normalizes the module name. Hash checks verify stability within an engine. Unsupported operations such as iteration, replacement and case-insensitive matching have no timing entries.
- Each engine runs in three fresh processes per case. The order alternates. After calibration and warmup each worker takes the median of five timed batches. The CSV reports the three round medians, their median and their range in nanoseconds per operation. The Python callable overhead is included, which matters for very small operations. Process startup and input construction are outside timed batches.
- Cold batches clear the cache before timing 128 distinct patterns. The churn case cycles through 2,048 patterns without clearing. Both append a four-digit suffix to the listed base pattern. Repeated compilation and module calls use the same pattern after warmup. Both engines can reuse cached programs. Diagnostics include clearing the cache and collecting warnings. Inline case folding is benchmarked only at compile time.
- Matching includes Python dispatch, input conversion and result construction. Result access and extra access start with an existing match or compiled pattern. Match and extract creates a fresh match each time using a precompiled pattern. Ticket searches use `BUG-[0-9]+` with `BUG-42` at the end for hits. Literal searches use `BUG-`. Text sizes count UTF-8 bytes. The CSV units column counts code points or raw bytes.
- Peak RSS is the maximum over the three workers in KiB and includes the interpreter, imports, setup and input. The charts convert it to MiB. It is a whole-process measurement. Small differences can reflect allocator and operating system behavior.

## Historical literal search benchmarks

### 0.4.0

The [0.4 results](phase-0.4.csv) use the same workloads and toolchain as the 0.3 baseline. On the six 1 MiB cases, median times were 7% to 30% lower than the previous run. The VM checks an initial exact literal before entering the backtracking loop. Searches still took 5.2 to 7.0 times as long as CPython’s `re`. Peak RSS across these cases reached 23,328 KiB for recurs and 21,872 KiB for the host. These measurements cover literal searches only.

### 0.3.0 baseline

The [raw results](phase-0.3.csv) cover 18 workloads per engine. On this macOS arm64 run, the VM took 7.4 to 8.0 times as long as CPython's `re` on the 1 MiB subjects. The largest peak RSS among those cases was 23,008 KiB for recurs and 21,872 KiB for the host. The VM checks each candidate in sequence. Optimized scans and the [1.0 performance targets](../design.md#performance-and-memory-budgets) remain future work.

### Reproduce the historical benchmark

Use the [release wheel build](../CONTRIBUTING.md#build-and-test) with CPython 3.14.10, Rust 1.96.0 and maturin 1.14.1. From the checkout root, run

```sh
.venv/bin/python -I benchmarks/literals.py > target/literals.csv
```

Each case searches for a precompiled `BUG-` at the end of the input or absent from it. The filler is ASCII `x`, multibyte `é` or raw byte `0xff`. Sizes count UTF-8 bytes for text. The units column counts code points or raw bytes.

Each of three fresh processes validates the span or miss, warms up once and records the median of five batches. Timings include Python calls, subject conversion and result construction. The CSV reports nanoseconds per search, the median and range of the three round medians and the largest process peak resident memory in KiB, including the interpreter and input.
