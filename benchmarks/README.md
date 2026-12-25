# Literal search benchmarks

## 0.4.0

The [0.4 results](phase-0.4.csv) use the same workloads and toolchain as the 0.3 baseline. On the six 1 MiB cases, median times were 7% to 30% lower than the previous run. The VM checks an initial exact literal before entering the backtracking loop. Searches still took 5.2 to 7.0 times as long as CPython’s `re`. Peak RSS across these cases reached 23,328 KiB for recurs and 21,872 KiB for the host. These measurements cover literal searches only.

## 0.3.0 baseline

The [raw results](phase-0.3.csv) cover 18 workloads per engine. On this macOS arm64 run, the VM took 7.4 to 8.0 times as long as CPython's `re` on the 1 MiB subjects. The largest peak RSS among those cases was 23,008 KiB for recurs and 21,872 KiB for the host. The VM checks each candidate in sequence. Optimized scans and the [1.0 performance targets](../design.md#performance-and-memory-budgets) remain future work.

## Reproduce

Use the [release wheel build](../CONTRIBUTING.md#build-and-test) with CPython 3.14.10, Rust 1.96.0 and maturin 1.14.1. From the checkout root, run

```sh
.venv/bin/python -I benchmarks/literals.py > target/literals.csv
```

Each case searches for a precompiled `BUG-` at the end of the input or absent from it. The filler is ASCII `x`, multibyte `é` or raw byte `0xff`. Sizes count UTF-8 bytes for text. The units column counts code points or raw bytes.

Each of three fresh processes validates the span or miss, warms up once and records the median of five batches. Timings include Python calls, subject conversion and result construction. The CSV reports nanoseconds per search, the median and range of the three round medians and the largest process peak resident memory in KiB, including the interpreter and input.
