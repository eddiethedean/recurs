# recurs 0.2.0

**Parser and compiler preview.** The standalone Rust core compiles text and bytes into immutable programs. It exposes capture metadata, width bounds and a conservative literal prefix. The Python wheel reports compilation errors and warnings. After successful compilation, `recurs.compile` raises `recurs.UnsupportedFeature` until Python pattern objects arrive in 0.3. Matching, iteration and replacements remain unsupported. Keep using Python's `re` for applications.

```rust
use recurs_core::{compile, Bound, Profile, Source};

let profile = Profile::for_python(3, 14).unwrap();
let output = compile(profile, Source::Bytes(b"BUG-[0-9]{2,4}"), 0);
assert!(output.warnings.is_empty());
let program = output.result.unwrap();
assert_eq!(program.width().min, Bound::Exact(6));
assert_eq!(program.width().max, Bound::Exact(8));
```

For text, pass Python code points as `Source::Text(&[u32])`. The preview limits nested groups to 96 levels and prefix hints to 128 units. Unicode named escapes and group identifiers beyond Latin-1 await versioned tables. Exact `DEBUG` output is pending. No operation delegates to the host regex engine.

The Python distribution and import are both named `recurs`. The Rust crate is `recurs-core` (`recurs_core` in Rust code). The internal `recurs-bindings` crate builds the `recurs._native` extension.

The original `v0.1.0` tag predates the rename. It published [rust-re](https://pypi.org/project/rust-re/0.1.0/) (imported as `rust_re`) and [rust-re-core](https://crates.io/crates/rust-re-core/0.1.0). To try the renamed packages from this checkout, follow the build instructions below.

See the [architecture and release plan](design.md) for the path to 1.0.

## Build and test

Use stable Rust, Cargo, curl, and a GIL-enabled CPython interpreter from [the version pins](tests/cpython/versions.toml). For example, with CPython 3.14.10 on macOS or Linux, run these commands from the repository root.

```sh
cargo test --locked -p recurs-core
cargo tree --locked -p recurs-core
python3.14 -m venv .venv
.venv/bin/python -m pip install maturin==1.14.1
.venv/bin/maturin build --locked --release -i .venv/bin/python
.venv/bin/python -m pip install --force-reinstall --no-deps target/wheels/recurs-0.2.0-cp314-*.whl
.venv/bin/python tests/cpython/test_harness.py
.venv/bin/python tests/cpython/run_suite.py
```

The harness self-tests deliberately crash a child and time out workers, including one whose parent waits for completion. The child traceback is expected. The first suite run downloads the corresponding CPython source archive from GitHub and caches only its test package under `target/cpython/`.

## Compatibility baseline

The runner checks [compiler diagnostics](tests/cpython/compile_checks.py) against the host and installed wheel, then executes the pinned suite twice outside the checkout in isolated processes. The second run redirects the suite's public regex imports to the installed wheel. It verifies the import and reruns a constants test with an injected fault to check failure detection. The original CPython files and the host's global module registry remain independent of the redirection.

Local 0.2 results on macOS arm64 are shown below. Package counts exclude host-only checks and upstream skips. Every pin passes the five assigned compiler cases, the group name exception checks and the previously passing cases. The symbolic group error test also passes from 3.12.

| CPython | Collected | Host only | Skipped | Package passes | Unsupported | Failed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 3.11.14 | 158 | 2 | 2 | 8/154 | 141 | 5 |
| 3.12.13 | 164 | 3 | 3 | 9/158 | 144 | 5 |
| 3.13.11 | 165 | 3 | 3 | 10/159 | 144 | 5 |
| 3.14.10 | 166 | 3 | 3 | 10/160 | 145 | 5 |
| 3.15.0 | 167 | 2 | 3 | 10/162 | 146 | 6 |

Known failures cover mutable placeholder types, missing private compiler helpers, flag formatting and the 3.15 module version warning. Each outstanding case has a [target milestone](tests/cpython/coverage.toml). The [reviewed baseline](tests/cpython/baseline.json) records outcomes by interpreter, revision and test ID.

The 0.2 check requires a package pass for every 0.2 target and accepts the remaining recorded gaps. It rejects missing tests, regressions, broken host baselines, worker failures, new skips, changed skip reasons and changes to existing test ownership. Each baseline records skip reasons and lists host-only and mixed IDs under `ownership`. Other IDs belong to the package. Record new passes by moving their IDs into the pass list. The worker follows package calls through Python helpers to detect delegation to stdlib `re`. Separate probes cover flags, bytes and compiled patterns.

Pass a previous release’s baseline path to `run_suite.py` for a same-pin comparison. For older baselines without ownership data, keep that release’s `coverage.toml` beside the JSON file.

When updating a pin, change the CI matrix, `versions.toml`, ownership and the reviewed baseline together. CI checks the previous build on its original pin, rebuilds it for the new interpreter and compares both builds on the new suite. The candidate must also retain historical coverage for shared IDs. A stronger upstream assertion can fail on the reference build and pass on the candidate. If IDs change, add a `migrations` entry under the new version in `baseline.json`, keyed by the previous CPython commit. Its `added` and `removed` arrays must contain the exact sorted lists of full test IDs. The runner prints the expected lists for review.

Each run writes a Markdown dashboard, raw outcomes, subprocess logs, ownership, environment and outstanding milestones to `target/reports/<python-version>/`. [CI](.github/workflows/ci.yml) publishes the summaries, wheels and report artifacts for the five interpreters.

## Publishing

The [release workflow](.github/workflows/release.yml) runs on new Git tags matching `v*.*.*`. Set the version in the workspace `Cargo.toml` first. A new tag such as `v0.1.1` must match that version exactly. Only tag a reviewed commit intended for public distribution.

To publish manually, run the Release workflow from `main` and enter the workspace version. Enable `publish-crate` to publish `recurs-core` to crates.io before uploading the Python distributions to PyPI.

After `v0.1.0`, CI requires a previous release baseline. A tag qualifies only when GitHub Actions shows a successful Release push run for that tag and commit with successful `crates` and `pypi` jobs. CI stops if it cannot verify a qualifying release. Patch releases compare against the highest earlier patch on the same line. New minor releases use the highest patch of the preceding minor, and new major releases use the latest release of the preceding major.

The workflow verifies the Rust package and Python source build, runs compatibility CI, and checks the five tested Linux x86-64 wheels and source archive. It publishes `recurs-core` to crates.io with the GitHub secret `CARGO_REGISTRY_TOKEN` and `recurs` to PyPI with `PYPI_API_TOKEN`. The PyO3 bindings are internal. Use a source install with Rust on platforms without wheels.

## License

[MIT](LICENSE)
