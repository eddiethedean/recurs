# recurs 0.5.0

Compile Python regular expressions with a Rust core. Match text and bytes using character classes, dot, anchors, ordered alternatives, greedy and lazy repeats, and named or numbered captures.

```python
import recurs

p = recurs.compile(r"(?P<kind>BUG|BUS)-(?P<id>[0-9]+)")
m = p.search("🔧 BUG-42")
assert m.re is p
assert m.span() == (2, 8)
assert m.group(0) == "BUG-42"
assert m.groups() == ("BUG", "42")
assert m["id"] == "42"
assert m.span("id") == (6, 8)
assert p.match("🔧 BUG-42") is None
assert recurs.fullmatch(b"abc", b"abc")
```

Use `search` for the first match, `match` for a match at the start and `fullmatch` for the entire window. Compiled methods accept `pos` and `endpos` in Python code points or bytes. On CPython 3.15, `prefixmatch` is also available.

## Match repeated text

A lookbehind can read before `pos`. The backreference below matches the exact text captured by `id`. The conditional requires a closing bracket only when the opening bracket participated.

```python
import recurs

p = recurs.compile(r"(?<=BUG-)(\[)?(?P<id>[0-9]++)-(?P=id)(?(1)\])")
assert p.fullmatch("BUG-[42-42]", pos=4)["id"] == "42"
assert p.fullmatch("BUG-42-42", pos=4)
assert p.fullmatch("BUG-[42-43]", pos=4) is None
assert p.fullmatch("BUG-[42-42", pos=4) is None
```

Atomic groups commit when the group succeeds. Possessive repeats commit each completed iteration. On all supported versions, a later iteration that skips a capture preserves its last successful span. This follows the fix in CPython 3.12 for a 3.11 capture bug.

## Install

```sh
python -m pip install recurs==0.5.0
```

Use GIL-enabled CPython 3.11 through 3.15. Version 0.5.0 targets x86-64 and ARM64 on Linux (glibc 2.28+ or musl 1.2+) and Windows. macOS wheels target Apple Silicon only. On platforms without a compatible wheel, pip builds from source and needs a Rust toolchain with Cargo.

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

## Preview limits

For text, the default `\w`, `\d` and `\s` categories and their complements raise `UnsupportedFeature` if they need to classify a non-ASCII character. Explicit literals, ranges, dot and ASCII-mode categories work on all code points. For example, `recurs.fullmatch(r"é\d", "é3")` succeeds.

Matching raises `UnsupportedFeature` for case folding, word boundaries and locale-dependent categories. Iteration, splitting and replacement also raise this exception. Compilation can raise it for named Unicode escapes or `DEBUG`. Ambiguous nested repeats can take exponential time.

On little-endian x86-64 and ARM64, matching reads CPython’s immutable string data directly. Other architectures use a copy for text. Immutable `bytes` are borrowed directly. Other contiguous buffers are copied.

Match objects keep their own capture spans. Reading a group slices the current subject, so edits to a bytearray can change the extracted bytes while the original span stays fixed. The full `regs` tuple is built on first access.

Module calls cache up to 512 recently used compiled patterns for plain `str` and `bytes` with default flags. Patterns that emit warnings bypass the cache. Use `recurs.purge()` to clear it.

The parser limits nesting to 96 groups. Group identifiers beyond Latin-1 and exact `DEBUG` output are also pending. The compiler never delegates to the standard library’s regex engine.

[Compatibility results](https://github.com/eddiethedean/recurs/blob/v0.5.0/CONTRIBUTING.md#compatibility-baseline) · [Roadmap](https://github.com/eddiethedean/recurs/blob/v0.5.0/design.md#phase-05-advanced-syntax) · [MIT license](https://github.com/eddiethedean/recurs/blob/v0.5.0/LICENSE)
