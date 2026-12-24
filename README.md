# rust-re 0.1.0

**Infrastructure preview.** The wheel provides a native Rust module, version profiles and the Python interface needed to collect CPython's regular expression tests. Pattern compilation, matching and replacement raise `rust_re.UnsupportedFeature`. There is no stdlib matching fallback. Keep using Python's `re` for applications.

See the [architecture and release plan](design.md) for the path to 1.0.

## Build and test

Use stable Rust, Cargo, curl, and a GIL-enabled CPython interpreter from [the version pins](tests/cpython/versions.toml). For example, with CPython 3.14.10 on macOS or Linux, run these commands from the repository root.

```sh
cargo test --locked -p rust-re-core
cargo tree --locked -p rust-re-core
python3.14 -m venv .venv
.venv/bin/python -m pip install maturin==1.14.1
.venv/bin/maturin build --locked --release -i .venv/bin/python
.venv/bin/python -m pip install --force-reinstall --no-deps target/wheels/rust_re-0.1.0-cp314-*.whl
.venv/bin/python tests/cpython/test_harness.py
.venv/bin/python tests/cpython/run_suite.py
```

The harness self-test deliberately raises an exception in one child and terminates a second child on timeout. The parent test must detect both. The first suite run downloads the corresponding CPython source archive from GitHub and caches only its test package under `target/cpython/`.

## Compatibility baseline

The runner executes the pinned suite twice outside the checkout in isolated processes. The second run redirects the suite's public regex imports to the installed wheel. It verifies the import and reruns a constants test with an injected fault to check failure detection. The original CPython files and the host's global module registry remain independent of the redirection.

Initial local results on macOS arm64 are shown below. Package counts exclude host-only checks and upstream skips. The passing package checks cover flag aliases and, from 3.13, the exception alias.

| CPython | Collected | Host only | Skipped | Package passes | Unsupported | Failed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 3.11.14 | 158 | 2 | 2 | 1/154 | 148 | 5 |
| 3.12.13 | 164 | 3 | 3 | 1/158 | 152 | 5 |
| 3.13.11 | 165 | 3 | 3 | 2/159 | 152 | 5 |
| 3.14.10 | 166 | 3 | 3 | 2/160 | 153 | 5 |
| 3.15.0 | 167 | 2 | 3 | 2/162 | 154 | 6 |

Known failures cover mutable placeholder types, missing private compiler helpers, flag formatting and the 3.15 module version warning. Each outstanding case has a [target milestone](tests/cpython/coverage.toml). The [reviewed baseline](tests/cpython/baseline.json) records outcomes by interpreter, revision and test ID.

The 0.1 check accepts these recorded gaps. Missing tests, regressions, broken host baselines, worker failures and unmatched skips fail the check. Record new passes by moving their IDs into the pass list. Review new IDs and ownership whenever pins change. Pass a second baseline path to the runner to compare with a previous release as well.

Each run writes a Markdown dashboard, raw outcomes, subprocess logs, ownership, environment and outstanding milestones to `target/reports/<python-version>/`. [CI](.github/workflows/ci.yml) publishes the summaries, wheels and report artifacts for the five interpreters.

## Publishing

The [release workflow](.github/workflows/release.yml) runs on new Git tags matching `v*.*.*`. Set the version in the workspace `Cargo.toml` first. A tag such as `v0.1.0` must match that version exactly. Only tag a reviewed commit intended for public distribution.

The workflow verifies the Rust package and Python source build, runs compatibility CI, and checks the five tested Linux x86-64 wheels and source archive. It publishes `rust-re-core` to crates.io with the GitHub secret `CARGO_REGISTRY_TOKEN` and `rust-re` to PyPI with `PYPI_API_TOKEN`. The PyO3 bindings are internal. Use a source install with Rust on platforms without wheels.

## License

[MIT](LICENSE)
