# recurs 0.3.0

Compile Python regular expressions with a Rust core. Search for exact text and byte sequences, including escapes, noncapturing groups and start or end anchors.

```python
import recurs

p = recurs.compile(r"BUG-$")
m = p.search("🔧 BUG-")
assert m.re is p
assert m.span() == (2, 6)
assert m.group(0) == "BUG-"
assert p.match("🔧 BUG-") is None
assert recurs.fullmatch(b"abc", b"abc")
```

Use `search` for the first match, `match` for a match at the start and `fullmatch` for the entire window. Compiled methods accept `pos` and `endpos` in Python code points or bytes. On CPython 3.15, `prefixmatch` is also available.

## Install

```sh
python -m pip install recurs==0.3.0
```

Use GIL-enabled CPython 3.11 through 3.15. Version 0.3.0 provides Linux x86-64 wheels for glibc 2.34 or later. The next release targets x86-64 and ARM64 on Linux (glibc 2.28+ or musl 1.2+) and Windows. macOS wheels target Apple Silicon only. On platforms without a compatible wheel, pip builds from source and needs a Rust toolchain with Cargo.

If you used `rust-re` 0.1.0, install `recurs` and change `import rust_re` to `import recurs`.

## Inspect a syntax error

```python
import recurs

try:
    recurs.compile("[")
except recurs.error as exc:
    print(exc.msg)  # unterminated character set
    print(exc.pos)  # 0
```

Catch `recurs.error` across all supported versions. On Python 3.13 and later, `recurs.PatternError` is the same class. Positions are zero-based and count characters for text or bytes for byte patterns. Some errors have no position.

## Capture a warning

The compiler reports possible set intersections during compilation. This example captures the warning for `&&`.

```python
import warnings
import recurs

with warnings.catch_warnings(record=True) as notices:
    warnings.simplefilter("always", FutureWarning)
    recurs.compile(r"[a&&b]")
    print(notices[0].message)  # Possible set intersection at position 2
```

**Preview limits.** A pattern such as `(?P<id>[0-9]+)` compiles and exposes its group metadata. Matching raises `UnsupportedFeature` for classes, captures, repeats, branches, dot, case folding and advanced constructs. Iteration, splitting and replacement also raise this exception. Compilation itself can raise it for named Unicode escapes or `DEBUG`.

Each Python call encodes the entire `str` subject, even when `pos` and `endpos` limit the match to one character. Calling `match` at every offset can therefore take quadratic time. Immutable `bytes` are borrowed directly. Other contiguous buffers are copied.

The parser limits nesting to 96 groups. Group identifiers beyond Latin-1 and exact `DEBUG` output are also pending. The compiler never delegates to the standard library’s regex engine.

[Compatibility results](https://github.com/eddiethedean/recurs/blob/v0.3.0/CONTRIBUTING.md#compatibility-baseline) · [Roadmap](https://github.com/eddiethedean/recurs/blob/v0.3.0/design.md#phase-03-basic-vm-and-literals) · [MIT license](https://github.com/eddiethedean/recurs/blob/v0.3.0/LICENSE)
