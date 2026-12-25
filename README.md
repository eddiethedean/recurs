# recurs 0.3.0

recurs compiles Python regular expressions in Rust and runs literal searches on text and bytes. It follows the syntax rules of CPython 3.11 through 3.15.

```python
import recurs

p = recurs.compile("BUG")
m = p.search("🔧 BUG")
assert m.span() == (2, 5)
assert m.group() == "BUG"
assert p.fullmatch("🔧 BUG", pos=2)
assert recurs.match(rb"\A\xff", b"\xff!") is not None
```

**Literal matcher preview.** Use exact literals, escapes, noncapturing sequences and start or end anchors. More complex patterns can compile for inspection. Execution raises `UnsupportedFeature` for classes, dot, case folding, captures, alternation, repetition and advanced syntax. Iteration, splitting and replacement are still in development.

Each Python call encodes the entire `str` subject, even when `pos` and `endpos` limit the match to one character. Calling `match` at every offset can therefore take quadratic time. Immutable `bytes` are borrowed directly. Other contiguous buffers are copied.

## Choose a package

| Package | Install | What you can do in 0.3.0 |
| --- | --- | --- |
| [recurs-core for Rust](crates/core/README.md) | `cargo add recurs-core@0.3.0` | Inspect compiled programs and execute literals with an interrupt callback. |
| [recurs for Python](python/README.md) | `python -m pip install recurs==0.3.0` | Compile patterns, search subjects and inspect match spans. |

For example, the Rust compiler can tell you that `(?P<kind>BUG|BUS)-[0-9]{2,4}` has one named capture, consumes 6 to 8 units and always starts with `BU`. Both packages use the same compiler, which has no external dependencies and never calls Python’s regex engine.

## Python wheels

Version 0.3.0 ships Linux x86-64 wheels. The [next release matrix](CONTRIBUTING.md#wheel-coverage) covers CPython 3.11–3.15 on Linux and Windows (x86-64 and ARM64) and macOS (Apple Silicon only). Linux wheels target glibc 2.28+ or musl 1.2+.

## Compatibility

All nine tests assigned to 0.2 and 0.3 pass on each pinned CPython version. Most of the full `test_re` suite still requires features planned for later releases. See the [compatibility results](CONTRIBUTING.md#compatibility-baseline), [initial benchmarks](benchmarks/README.md) and [roadmap](design.md#phase-03-basic-vm-and-literals).

The parser supports up to 96 nested groups. Unicode named escapes, group identifiers beyond Latin-1 and exact `DEBUG` output remain pending.

## Upgrading from 0.1.0

The original packages were [rust-re-core](https://crates.io/crates/rust-re-core/0.1.0) and [rust-re](https://pypi.org/project/rust-re/0.1.0/). Update Rust imports from `rust_re_core` to `recurs_core` and Python imports from `rust_re` to `recurs`.

## Contributing

See the [contributor guide](CONTRIBUTING.md) for local builds, tests, compatibility checks and release instructions.

[MIT license](LICENSE)
