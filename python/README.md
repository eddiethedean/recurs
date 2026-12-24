# recurs 0.2.0

Inspect errors and warnings from a Rust compiler for Python regular expressions. It accepts `str` and `bytes` patterns and selects syntax rules for the running CPython version.

**Compiler preview.** In 0.2.0, `recurs.compile()` always raises an exception. Python pattern objects are planned for 0.3. Keep using the standard library’s `re` for matching, iteration and replacement.

## Install

```sh
python -m pip install recurs==0.2.0
```

Use GIL-enabled CPython 3.11 through 3.15. The release provides Linux x86-64 wheels. On platforms without a compatible wheel, pip builds from source and needs a Rust toolchain with Cargo.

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

The compiler reports possible set intersections before it raises an exception. This example captures the warning for `&&`.

```python
import warnings
import recurs

with warnings.catch_warnings(record=True) as notices:
    warnings.simplefilter("always", FutureWarning)
    try:
        recurs.compile(r"[a&&b]")
    except recurs.UnsupportedFeature:
        pass
    print(notices[0].message)  # Possible set intersection at position 2
```

**Do not use `UnsupportedFeature` as a validity check.** A valid pattern such as `abc` raises it after compilation because the preview cannot return a pattern object. A construct such as `\N{SPACE}` raises it during parsing because Unicode name lookup is pending. In that case, later errors may go undetected.

The parser limits nesting to 96 groups. Group identifiers beyond Latin-1 and exact `DEBUG` output are also pending. The compiler never delegates to the standard library’s regex engine.

[Compatibility results](https://github.com/eddiethedean/recurs/blob/v0.2.0/CONTRIBUTING.md#compatibility-baseline) · [Roadmap](https://github.com/eddiethedean/recurs/blob/v0.2.0/design.md#phase-02-parser-and-compiler) · [MIT license](https://github.com/eddiethedean/recurs/blob/v0.2.0/LICENSE)
