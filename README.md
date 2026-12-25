# recurs 0.5.0

**recurs** stands for **R**egular **E**xpressions **C**ompiled **U**sing **R**u**s**t.

recurs compiles Python regular expressions in Rust and matches text and bytes with a backtracking VM. It follows the syntax rules of CPython 3.11 through 3.15.

```python
import recurs

p = recurs.compile(r"BUG-(?P<id>[0-9]+)")
m = p.search("🔧 BUG-42")
assert m.span() == (2, 8)
assert m.group() == "BUG-42"
assert m["id"] == "42"
assert recurs.search(r"(?<=BUG-)([0-9]+)-\1", "BUG-42-42").span() == (4, 9)
assert p.fullmatch("🔧 BUG-42", pos=2)
assert recurs.match(rb"\A\xff", b"\xff!") is not None
```

**Matcher preview.** Version 0.5 adds lookahead, fixed-width lookbehind, backreferences, conditionals, atomic groups and possessive repeats. Default text categories such as `\d` raise `UnsupportedFeature` when they need to classify a non-ASCII character. Explicit ranges work on all code points. Use `re.ASCII` semantics through `recurs.ASCII` when appropriate.

Case folding, word boundaries and locale-dependent matching remain unsupported. Iteration, splitting and replacement are still in development. Ambiguous nested repeats can take exponential time.

On little-endian x86-64 and ARM64, matching reads CPython’s immutable string data directly. Other architectures use a copy for text. Immutable `bytes` are borrowed directly. Other contiguous buffers are copied.

Module calls cache up to 512 recently used compiled patterns for plain `str` and `bytes` with default flags. Patterns that emit warnings bypass the cache. Use `recurs.purge()` to clear it.

## Choose a package

| Package | Install | What you can do in 0.5.0 |
| --- | --- | --- |
| [recurs-core for Rust](crates/core/README.md) | `cargo add recurs-core@0.5.0` | Inspect compiled programs and match with an interrupt callback. |
| [recurs for Python](python/README.md) | `python -m pip install recurs==0.5.0` | Compile patterns, search subjects and inspect captures and spans. |

For example, the Rust compiler can tell you that `(?P<kind>BUG|BUS)-[0-9]{2,4}` has one named capture, consumes 6 to 8 units and always starts with `BU`. Both packages use the same compiler, which never calls Python’s regex engine.

## Python wheels

The [0.5.0 release matrix](CONTRIBUTING.md#wheel-coverage) covers CPython 3.11–3.15 on Linux and Windows (x86-64 and ARM64) and macOS (Apple Silicon only). Linux wheels target glibc 2.28+ or musl 1.2+.

## Compatibility

All 59–63 required package tests through 0.5 pass on each applicable CPython pin on macOS arm64. The full `test_re` suite still has known failures and unsupported cases. See the [compatibility results](CONTRIBUTING.md#compatibility-baseline), [benchmark charts](benchmarks/README.md) and [roadmap](design.md#phase-05-advanced-syntax).

The parser supports up to 96 nested groups. Unicode named escapes, group identifiers beyond Latin-1 and exact `DEBUG` output remain pending.

## Upgrading from 0.1.0

The original packages were [rust-re-core](https://crates.io/crates/rust-re-core/0.1.0) and [rust-re](https://pypi.org/project/rust-re/0.1.0/). Update Rust imports from `rust_re_core` to `recurs_core` and Python imports from `rust_re` to `recurs`.

## Contributing

See the [contributor guide](CONTRIBUTING.md) for local builds, tests, compatibility checks and release instructions.

[MIT license](LICENSE)
