# Contributing to recurs

## Build and test

Use stable Rust, Cargo, curl, and a GIL-enabled CPython interpreter from [the version pins](tests/cpython/versions.toml). For example, with CPython 3.14.10 on macOS or Linux, run these commands from the repository root.

```sh
cargo test --locked -p recurs-core
cargo tree --locked -p recurs-core
python3.14 -m venv .venv
.venv/bin/python -m pip install maturin==1.14.1
.venv/bin/maturin build --locked --release -i .venv/bin/python
.venv/bin/python -m pip install --force-reinstall --no-deps target/wheels/recurs-0.5.0-cp314-*.whl
.venv/bin/python tests/cpython/test_harness.py
.venv/bin/python tests/cpython/run_suite.py
```

The harness self-tests deliberately crash a child and time out workers, including one whose parent waits for completion. The child traceback is expected. The first suite run downloads the corresponding CPython source archive from GitHub and caches only its test package under `target/cpython/`.

## Compatibility baseline

The runner checks [compiler diagnostics](tests/cpython/compile_checks.py), [literal matches](tests/cpython/literal_checks.py), [branches, repeats and captures](tests/cpython/capture_checks.py) and [advanced syntax](tests/cpython/advanced_checks.py) against the host and installed wheel, then executes the pinned suite twice outside the checkout in isolated processes. A separate supervised child checks signal propagation in the installed wheel. The second suite run redirects the suite's public regex imports to the installed wheel. It verifies the import and reruns a constants test with an injected fault to check failure detection. The original CPython files and the host's global module registry remain independent of the redirection.

Both isolated suite workers use `spawn` on every platform. The child receives serialized arguments instead of inheriting the profiler and live Rust objects through `fork`. In 0.5 the wheel reports `test_regression_gh94675` as unsupported when it tries to serialize a compiled pattern. Phase 0.8 includes both `test_pickling` and the substitution regression because `spawn` must serialize the bound `Pattern.sub` method. Every started child must still exit successfully within the timeout.

Local 0.5 results on macOS arm64 are shown below. Package counts exclude host-only checks and upstream skips. All required cases pass on every applicable pin. The totals are 59 on 3.11, 62 on 3.12–3.14 and 63 on 3.15. The wheel preserves skipped captures in possessive repeats on all profiles, including [the documented 3.11 exception](design.md#phase-05-advanced-syntax).

| CPython | Collected | Host only | Skipped | Package passes | Unsupported | Failed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 3.11.14 | 158 | 2 | 2 | 84/154 | 65 | 5 |
| 3.12.13 | 164 | 3 | 3 | 87/158 | 66 | 5 |
| 3.13.11 | 165 | 3 | 3 | 88/159 | 66 | 5 |
| 3.14.10 | 166 | 3 | 3 | 88/160 | 67 | 5 |
| 3.15.0 | 167 | 2 | 3 | 89/162 | 67 | 6 |

Known failures cover mutable types, missing private compiler helpers, flag formatting and the 3.15 module version warning. Each outstanding case has a [target milestone](tests/cpython/coverage.toml). The [reviewed baseline](tests/cpython/baseline.json) records outcomes by interpreter, revision and test ID.

The 0.5 check requires a package pass for every 0.2 through 0.5 target in the reviewed inventory and accepts the remaining recorded gaps. It rejects missing tests, regressions, broken host baselines, worker failures, new skips, changed skip reasons and changes to existing test ownership. Each baseline records skip reasons and lists host-only and mixed IDs under `ownership`. Other IDs belong to the package. Record new passes by moving their IDs into the pass list. The worker follows package calls through Python helpers to detect delegation to stdlib `re`. Separate probes cover flags, bytes and compiled patterns.

Pass a previous release’s baseline path to `run_suite.py` for a same-pin comparison. For older baselines without ownership data, keep that release’s `coverage.toml` beside the JSON file.

When updating a pin, change the CI matrix, `versions.toml`, ownership and the reviewed baseline together. CI checks the previous build on its original pin, rebuilds it for the new interpreter and compares both builds on the new suite. The candidate must also retain historical coverage for shared IDs. A stronger upstream assertion can fail on the reference build and pass on the candidate. If IDs change, add a `migrations` entry under the new version in `baseline.json`, keyed by the previous CPython commit. Its `added` and `removed` arrays must contain the exact sorted lists of full test IDs. The runner prints the expected lists for review.

Each run writes a Markdown dashboard, raw outcomes, subprocess logs, ownership, environment and outstanding milestones to `target/reports/<python-version>/`. [CI](.github/workflows/ci.yml) publishes the summaries, wheels and report artifacts for the five interpreters.

## Wheel coverage

Pull requests and pushes to `main` build 30 Linux and Windows wheels across five GIL-enabled CPython versions (3.11 through 3.15). Other branch pushes run the pinned Linux checks with locally built wheels. To include macOS for a branch, run the Compatibility workflow manually on that branch. Manual runs and releases require all 35 wheels. The pinned Linux checks can start while macOS builds.

| Target | x86-64 runner | ARM64 runner | Minimum runtime |
| --- | --- | --- | --- |
| Linux (glibc) | ubuntu-24.04 | ubuntu-24.04-arm | glibc 2.28 |
| Linux (musl) | ubuntu-24.04 | ubuntu-24.04-arm | musl 1.2 |
| macOS | — | macos-15 | macOS 11.0 |
| Windows | windows-2025 | windows-11-arm | Native 64-bit Python for the target CPU |

[cibuildwheel](cibuildwheel.toml) builds on the target CPU using the available CPython patch versions. Each installed wheel runs the compiler, literal, capture and advanced syntax fixtures. Linux builds use the manylinux_2_28 and musllinux_1_2 containers. The full compatibility suite installs the same manylinux x86-64 wheels on the five exact interpreter pins. This includes the Unix signal check.

Run `python3 tests/check_wheels.py dist` on the combined wheel artifacts. Use `--without-macos` for the 30-wheel commit matrix or `--sdist` for the full release directory containing the source archive. Missing targets, duplicate targets and unexpected files fail validation.

## Publishing

The [release workflow](.github/workflows/release.yml) runs on new Git tags matching `v*.*.*`. Set the version in the workspace `Cargo.toml` first. A new tag such as `v0.5.0` must match that version exactly. Only tag a reviewed commit intended for public distribution.

To publish manually, run the Release workflow from `main` and enter the workspace version. Enable `publish-crate` to publish `recurs-core` to crates.io before uploading the Python distributions to PyPI.

After `v0.1.0`, CI requires a previous release baseline. A tag qualifies only when GitHub Actions shows a successful Release push run for that tag and commit with successful `crates` and `pypi` jobs. CI stops if it cannot verify a qualifying release. Patch releases compare against the highest earlier patch on the same line. New minor releases use the highest patch of the preceding minor, and new major releases use the latest release of the preceding major.

The workflow verifies the Rust package and Python source build, runs compatibility CI, and checks all 35 wheels and the source archive. It publishes `recurs-core` to crates.io with the GitHub secret `CARGO_REGISTRY_TOKEN` and `recurs` to PyPI with `PYPI_API_TOKEN`. The PyO3 bindings are internal. Use a source install with Rust on platforms without wheels.
