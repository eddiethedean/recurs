# recurs 0.2.0

recurs is a Rust compiler for Python regular expressions. It parses text and byte patterns using the syntax rules of CPython 3.11 through 3.15. The Rust crate exposes the compiled program and its properties. The Python package exposes compiler diagnostics.

**This release is a compiler preview.** Matching, iteration and replacement are still in development. Use Python’s `re` for applications that need to run patterns.

## Choose a package

| Package | Install | What you can do in 0.2.0 |
| --- | --- | --- |
| [recurs-core for Rust](crates/core/README.md) | `cargo add recurs-core@0.2.0` | Inspect captures, width bounds and required literal prefixes without a Python interpreter. |
| [recurs for Python](python/README.md) | `python -m pip install recurs==0.2.0` | Inspect syntax errors and warnings for the running interpreter. |

For example, the Rust compiler can tell you that `(?P<kind>BUG|BUS)-[0-9]{2,4}` has one named capture, consumes 6 to 8 units and always starts with `BU`. Both packages use the same compiler, which has no external dependencies and never calls Python’s regex engine.

In Python, `recurs.compile()` raises `UnsupportedFeature` after successful compilation because Python pattern objects are planned for 0.3. Unsupported syntax can raise the same exception, so it cannot confirm validity.

## Compatibility

All five compiler tests assigned to 0.2 pass on each pinned CPython version. Most of the full `test_re` suite still requires features planned for later releases. See the [compatibility results](CONTRIBUTING.md#compatibility-baseline) and [roadmap](design.md#phase-02-parser-and-compiler).

The parser supports up to 96 nested groups. Unicode named escapes, group identifiers beyond Latin-1 and exact `DEBUG` output remain pending.

## Upgrading from 0.1.0

The original packages were [rust-re-core](https://crates.io/crates/rust-re-core/0.1.0) and [rust-re](https://pypi.org/project/rust-re/0.1.0/). Update Rust imports from `rust_re_core` to `recurs_core` and Python imports from `rust_re` to `recurs`.

## Contributing

See the [contributor guide](CONTRIBUTING.md) for local builds, tests, compatibility checks and release instructions.

[MIT license](LICENSE)
