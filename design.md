# Design Document: Drop-In Rust Replacement for Python `re`

## 1. Objective & Scope

Build a high-performance, 100% API-compatible drop-in replacement for Python's standard library `re` module backed by Rust (PyO3 + maturin), such that existing codebases can execute `import rust_re as re` with zero behavioral regressions.

### Core Goals

- **Strict `re` Parity:** Pass CPython's `Lib/test/test_re.py` test suite, matching exception types, attributes, flag semantics, zero-width match stepping, and `str` / `bytes` duality.
- **Linear-Time Speed by Default:** Route standard regular expressions through Rust's finite-automata `regex` engine (`O(m · n)` worst-case guarantee, immune to ReDoS).
- **Full Feature Support:** Seamlessly handle backtracking constructs (lookarounds, backreferences) via an automatic fallback tier without user intervention.
- **Minimal FFI Overhead:** Match or beat CPython's C-based `_sre` engine even on short strings through zero-copy UTF-8 access and lazy `Match` object materialization.

## 2. System Architecture: Tiered Dispatch Engine

Because Rust's flagship `regex` crate intentionally omits backtracking features to guarantee linear-time execution, patterns are compiled through a three-tier dispatch pipeline:

### Tier Breakdown

#### Tier 1 — Linear Automata (`regex` crate)

- Handles literals, character classes, standard quantifiers, Unicode properties, and named/numbered capture groups.
- Used for both `str` (`regex::Regex`) and `bytes` (`regex::bytes::Regex`).

#### Tier 2 — Backtracking Engine (`fancy-regex` crate)

- Automatically selected when Tier 1 rejects a pattern due to lookaheads (`(?=...)`, `(?!...)`), lookbehinds (`(?<=...)`, `(?<!...)`), backreferences (`\1`, `\k<name>`), or atomic groups.
- `fancy-regex` internally delegates non-backtracking sub-expressions back to `regex`, keeping overhead low.

#### Tier 3 — Stdlib `re` Safety Net (Optional/Configurable)

Delegates obscure Python-specific regex syntax (e.g., conditional groups `(?(id)yes|no)`, locale-dependent `re.LOCALE` byte matching, or rare inline flag scoping discrepancies) to CPython's internal `_sre` engine so 100% compatibility is preserved from day one.

## 3. Repository & Crate Layout

```text
rust-re/
├── Cargo.toml
├── pyproject.toml
├── src/
│   ├── lib.rs              # PyO3 module init, top-level API functions, LRU cache
│   ├── error.rs            # Custom `re.error` exception with pos/lineno/colno
│   ├── flags.rs            # RegexFlag bitmask constants & inline flag extractor
│   ├── normalizer.rs       # Python-to-Rust regex syntax & flag translator
│   ├── compiler.rs         # Tier 1 / Tier 2 / Tier 3 compilation router
│   ├── pattern.rs          # #[pyclass] Pattern implementation
│   ├── match_obj.rs        # #[pyclass] Match with lazy char-offset calculation
│   ├── cursor.rs           # Python-exact zero-width match stepping state machine
│   └── replace.rs          # Python replacement template (\1, \g<name>) parser
├── python/
│   └── rust_re/
│       ├── __init__.py     # IntFlag RegexFlag wrapper, re-exports, __all__
│       └── __init__.pyi    # PEP 484 type stubs matching typeshed's re.pyi
└── tests/
    ├── test_cpython_re.py  # Vendored CPython Lib/test/test_re.py
    └── test_benchmarks.py  # pytest-benchmark suite comparing vs stdlib re
```

### Key Dependencies (`Cargo.toml`)

```toml
pyo3 = { version = "0.24", features = ["extension-module"] }
regex = "1.11"
fancy-regex = "0.14"
smallvec = "1.13"    # stack-allocated capture group spans
lru = "0.12"         # thread-safe 512-entry pattern cache
parking_lot = "0.12" # thread-safe 512-entry pattern cache
memchr = "2.7"       # fast SIMD byte scanning
```

## 4. Compatibility & Semantics Specification

### 4.1 `RegexFlag` & Inline Flag Normalization

Python's `re` allows inline flags anywhere in a pattern (e.g., `a(?i)b` in older Python or scoped `(?i:b)` in modern Python) and enforces specific flag interactions:

| Python flag | Alias | Rust `regex` | Behavior |
| --- | --- | --- | --- |
| `re.ASCII` | `re.A` | `(?-u)` | `\w`, `\d`, `\s`, `\b` match ASCII only. |
| `re.IGNORECASE` | `re.I` | `(?i)` | Verify Unicode case-folding edge cases (e.g., `ſ` / `K`). |
| `re.MULTILINE` | `re.M` | `(?m)` | `^` and `$` match line boundaries. |
| `re.DOTALL` | `re.S` | `(?s)` | `.` matches `\n`. |
| `re.VERBOSE` | `re.X` | `(?x)` | Ignores unescaped whitespace and `#` comments. |

**Validation Rules:** Raise `ValueError` if `re.ASCII` and `re.UNICODE` are combined, or if `re.LOCALE` is used with a `str` pattern.

### 4.2 `str` vs. `bytes` Duality

Every `Pattern` stores an internal enum:

```rust
enum CompiledEngine {
    StrTier1(regex::Regex),
    BytesTier1(regex::bytes::Regex),
    StrTier2(fancy_regex::Regex),
    Fallback(Py<PyAny>), // Compiled stdlib re.Pattern
}
```

- Enforce strict type matching: passing `bytes` to a `str` `Pattern` (or vice versa) must raise `TypeError: cannot use a string pattern on a bytes-like object` (and its inverse).
- Accept `bytes`, `bytearray`, and `memoryview` via PyO3's `PyBuffer` / `&[u8]` extraction for `bytes` patterns.

### 4.3 UTF-8 Byte Offsets vs. Python Character Indices

Rust regex engines return UTF-8 byte offsets, whereas Python's `Match.start()`, `Match.end()`, `Match.span()`, `pos`, and `endpos` operate on Unicode code-point (character) indices.

- **Input (`pos`, `endpos`):** Convert Python character slice bounds `[pos, endpos]` to UTF-8 byte offsets before passing to Rust.
- **Output (Lazy Conversion):** Store raw UTF-8 byte spans `(start_byte, end_byte)` inside `PyMatch`. Only convert byte offsets to character offsets when `.start()`, `.end()`, or `.span()` is explicitly called:
  - **Fast path:** If `haystack.len() == haystack_char_len` (pure ASCII), byte offset == char offset (`O(1)`).
  - **General path:** Count UTF-8 continuation bytes (`(b & 0xC0) != 0x80`) up to the target offset.

### 4.4 Replacement String Transpiler (`sub`, `subn`, `Match.expand`)

Python replacement strings differ significantly from Rust's `$1` / `${name}` syntax:

#### Supported Python Syntax

- **Numeric backreferences:** `\1` through `\99` (resolving longest valid group index up to 2 digits, or octal escapes `\0`–`\777` where applicable).
- **Bracketed references:** `\g<0>`, `\g<1>`, `\g<name>`.
- **Character escapes:** `\n`, `\r`, `\t`, `\v`, `\f`, `\a`, `\b`, `\\`.
- Invalid escape sequences (e.g., `\z`) must raise `re.error("bad escape ...")` in Python 3.7+.

#### Implementation

Parse replacement templates into a pre-compiled `Vec<ReplaceToken>`:

```rust
enum ReplaceToken {
    Literal(String),
    GroupIndex(usize),
    GroupName(String),
}
```

Cache parsed replacement templates alongside the pattern cache or compile on demand. If `repl` is a Python callable, invoke `repl(py_match)` via PyO3 and splice the returned `str` / `bytes`.

### 4.5 Zero-Width Match Cursor Stepping (`findall`, `finditer`, `sub`, `split`)

Python's cursor advancement rules after matching an empty string (e.g., `re.sub(r'x*', '-', 'ab') -> '-a-b-'`) have subtle edge cases around adjacent empty matches:

- Do not rely directly on `regex::Regex::replace_all` or `split`.
- Implement a dedicated `CursorStepper` in Rust mirroring CPython's `_sre` loop:
  1. Track `search_start` (byte index) and `last_match_end`.
  2. When a zero-width match occurs at `search_start == last_match_end` (immediately following a non-empty match), advance `search_start` by one Unicode code point (or 1 byte for `bytes` patterns) before searching again, while preserving the skipped slice in `sub` / `split` output.

### 4.6 Exception Parity (`re.error`)

Define `PatternError` inheriting from Python's `Exception` with exact attributes:

- `msg: str`
- `pattern: Optional[str | bytes]`
- `pos: Optional[int]` (character offset)
- `lineno: Optional[int]` (1-indexed line number)
- `colno: Optional[int]` (1-indexed column number)

**Formatted string representation:** `f"{msg} at position {pos}"` (or `f"{msg} at position {pos} (line {lineno}, column {colno})"` for multiline patterns).

## 5. Performance & FFI Optimization Strategy

To beat CPython's C-implemented `_sre` module across both short strings and large text blobs:

### Zero-Copy UTF-8 Extraction

Use `PyStr::to_str()` in PyO3. On Python 3.12+, CPython caches UTF-8 representations on `PyUnicodeObject`, allowing Rust to borrow `&str` directly without heap allocation or re-encoding.

### Lazy Match Object Materialization

`#[pyclass(frozen)] struct PyMatch` stores only:

- `pattern: Py<PyPattern>`
- `haystack: Py<PyAny>`
- `pos: usize`, `endpos: usize`
- `spans: SmallVec<[Option<(usize, usize)>; 8]>` (byte offsets)

Substrings are never allocated until `.group(i)` or `.groups()` is called.

### Adaptive GIL Release

- Keep the GIL held for short haystacks (`byte_len < 4096`) to avoid OS thread-scheduling overhead.
- Release the GIL (`py.detach(|| ...)`) when scanning haystacks `>= 4096` bytes so multi-threaded Python workloads scale linearly across cores.

### Module-Level LRU Cache

- Mirror `re._cache` (max capacity: 512 compiled patterns, keyed by `(pattern_bytes_or_str, flags)`).
- Expose `re.purge()` to clear the cache.

### Optional Bulk Extension APIs (Non-Breaking Additions)

Provide `findall_many(pattern, texts)` and `sub_many(pattern, repl, texts)` to process entire lists/iterators in a single FFI crossing with the GIL released.

## 6. Phased Implementation Plan (For Codex)

### Phase 1: Core Engine, Flags, & Single-Match API

- [ ] Scaffold project with maturin (`pyo3` bindings) and `python/rust_re/__init__.py` + `.pyi`.
- [ ] Implement `RegexFlag` (`IntFlag` subclass in Python, `u32` bitmask in Rust) and `re.error`.
- [ ] Implement `compile()`, `search()`, `match()`, `fullmatch()`, `escape()`, and `purge()`.
- [ ] Implement `Pattern` and `Match` (`group`, `groups`, `groupdict`, `start`, `end`, `span`, `pos`, `endpos`, `lastindex`, `lastgroup`, `re`, `string`).

### Phase 2: Iterative Methods & Replacement Transpiler

- [ ] Implement `CursorStepper` for Python-accurate zero-width match advancement.
- [ ] Implement `findall()` (handling 0, 1, and >1 capture group tuple return conventions) and `finditer()` (returning a Rust `#[pyclass]` iterator).
- [ ] Implement `split()` (handling `maxsplit` and retaining captured delimiter groups in output list).
- [ ] Implement `replace.rs` (`\1`, `\g<name>`, escapes, callable replacers) and wire up `sub()`, `subn()`, and `Match.expand()`.

### Phase 3: `bytes` Support & Tier 2 Backtracking Fallback

- [ ] Add `regex::bytes::Regex` compilation path and enforce `str` vs `bytes` type checks.
- [ ] Integrate `fancy-regex` as Tier 2 fallback when Tier 1 returns `regex::Error::Syntax` due to lookarounds or backreferences.
- [ ] Implement `normalizer.rs` for Python-specific inline flag scoping (`(?i)`, `(?Lmsuxa)`).

### Phase 4: CPython Test Suite Verification & Tier 3 Safety Net

- [ ] Vendor CPython's `Lib/test/test_re.py` into `tests/`.
- [ ] Run `pytest` against the vendored suite; triage any remaining syntax or edge-case failures.
- [ ] Route any unsupported CPython edge cases to Tier 3 (stdlib `re` fallback) and add `pytest-benchmark` regression tests.
