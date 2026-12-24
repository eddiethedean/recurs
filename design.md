# rust_re design — Python regular expressions with Rust acceleration

**Status** — Proposed architecture. This repository contains a design only. The examples below run against CPython and define expected behavior for the future package.

## 1. What callers can expect

The migration target is a one-line import change. The same code must work with either import on the same interpreter.

```python
import re  # Change to "import rust_re as re" to use the package.

ticket = re.compile(r"BUG-[0-9]+")
match = ticket.search("🔧 BUG-42")
assert match.group() == "BUG-42"
assert match.span() == (2, 8)
assert match.re is ticket
```

**Compatibility comes first.** Use the host's `re` to validate every new pattern. Accelerate an operation only when its pattern, flags, input and requested result fit a tested subset. Keep the validated Python pattern available for all other calls. This costs an extra compilation on a cold Rust path and lets us ship a useful subset without implementing a second Python parser.

**Performance is a release criterion.** The first workloads are repeated searches and token extraction from logs, including long misses. Measure end-to-end Python calls, including compilation, conversion and result construction. Publish results separately for each backend.

### Proposed support matrix

Target GIL-enabled CPython 3.11–3.15. Each minor version supplies its own reference behavior. Only advertise a version after its installed wheel passes the release checks in [section 7](#7-verification-and-release-gates).

| Runtime | Behavior to preserve |
| --- | --- |
| 3.11–3.12 | Export `re.error`, retain the host's legacy `template` and `TEMPLATE` names, and reject misplaced global flags such as `a(?i)b`. |
| 3.13 | Expose `PatternError` with `error` as an alias. Follow the [removal of the template API](https://docs.python.org/3.13/whatsnew/3.13.html#removed) and positional argument warnings for `split`, `sub` and `subn`. |
| 3.14 | Accept the end anchor `\z` and allow `\B` to match empty input, as specified by [Python 3.14](https://docs.python.org/3.14/library/re.html#regular-expression-syntax). |
| 3.15 | Expose [`prefixmatch`](https://docs.python.org/3.15/library/re.html#re.prefixmatch) on the module and compiled patterns. Retain `match`. |

The application-facing contract covers the documented module functions, flags, exceptions, compiled patterns and matches. Delegate utilities such as `escape` directly to the host. Preserve the host's exports, signatures, keyword handling and warnings. Do not patch `sys.modules` or depend on private `_sre` entry points.

**Compatibility boundary.** A package wrapper cannot satisfy every native `re.Pattern` or `re.Match` identity check. Libraries that require those exact types remain an interoperability risk. Test and document this boundary before claiming drop-in compatibility. Private cache layout, free-threaded builds, other Python implementations and bulk APIs are outside the first release.

## 2. How a call reaches an engine

### Compile once, choose per operation

1. **Bind arguments.** Preserve Python's validation order. Accept the package's own compiled patterns and host `re.Pattern` objects. Recompiling a package pattern with zero flags returns that object. Supplying nonzero flags with a compiled pattern raises the host's error.
2. **Validate the source.** On a cache miss call the saved stdlib `re.compile` with the original source and flags. Propagate its errors and warnings. Read effective flags, group counts and names from the compiled object. Preserve the original source separately from any Rust translation.
3. **Build a plan.** Recognize only the grammar below. Generate Rust syntax from recognized tokens. If recognition is incomplete or the Rust compiler rejects a valid Python pattern or exceeds its compile budget, keep a Python-only plan.
4. **Choose at call time.** Check the operation, input type, bounds and required captures before execution. A single compiled pattern can run `search` in Rust and `sub` in Python. Record the chosen backend and reason in test builds.
5. **Return one consistent API.** Wrap results from either engine. Commit to one backend before yielding an item or calling user code. Never restart an observable operation, repeat a callback or treat an engine failure as a failed match.

| Backend | Eligibility | Release policy |
| --- | --- | --- |
| Tier 1 · Rust `regex` | A recognized pattern and a supported operation on an eligible subject | Enable each combination after differential and performance checks. |
| Tier 2 · Rust `fancy-regex` | Candidate for selected lookarounds and backreferences | Experimental and disabled by default. Require separate correctness, runtime-limit and performance evidence. |
| Tier 3 · CPython `re` | All other valid combinations, including locale-sensitive matching, unsupported flags and replacements | Required from the first build. Keep the original compiled pattern alive. |

A Rust syntax error cannot identify which engine should run. For example, Rust accepts `\p{L}` while Python rejects it. Both engines accept `\w`, yet their Unicode definitions differ. Python validation catches the first case. The allowlist below handles the second.

### First Rust subset

Start with exact built-in `str` patterns and subjects, no explicit flags, and only the implicit Unicode flag. Admit one or more consecutive atoms from this grammar. Brackets and the plus sign inside quotes denote literal pattern syntax.

```text
pattern  ::= atom+
atom     ::= literal | "[0-9]+" | "[A-Za-z0-9_]+"
literal  ::= one ASCII letter, digit, space, underscore, slash, colon or hyphen
```

Escape literal runs before emitting Rust syntax. Require complete consumption of the source. Reject every other token, including escapes, anchors, capture groups and inline flags, from this path. For `match` and `fullmatch` on the default window, generate a noncapturing group with a Rust `\A` start assertion and, for `fullmatch`, a strict `\z` end assertion. These generated assertions never enter the Python parser. Every admitted match consumes at least one character. This makes iteration straightforward and avoids accidental support for nullable patterns.

| Call | Initial route | Reason |
| --- | --- | --- |
| `search(r"BUG-[0-9]+", "🔧 BUG-42")` | Rust text | Literal prefix and an explicit ASCII digit class. |
| `findall(r"[0-9]+", "id=12, rev=3")` | Rust text after iteration tests pass | No empty matches or capture reshaping. |
| `sub(r"[0-9]+", callback, text)` | CPython | Callback ordering and exception behavior are observable. |
| `search(r"\d+", "١٢")` | CPython | Unicode decimal digits extend beyond ASCII. |
| `search(r"(?<=id=)[0-9]+", text)` | CPython | Lookbehind requires context outside the candidate match. |
| `compile(r"\p{L}")` | Python exception | Invalid Python syntax. No Rust compilation. |

Add bytes support separately using `regex::bytes::Regex` with Unicode mode disabled for the admitted ASCII syntax. Test arbitrary bytes, including invalid UTF-8. The [Rust bytes API](https://docs.rs/regex/latest/regex/bytes/struct.Regex.html) can otherwise apply Unicode matching.

## 3. Python behavior that constrains the implementation

### Search windows and offsets

- **`search`** returns the first permitted match at or after `pos`. **`match`** must start at `pos`. **`fullmatch`** must consume the entire window. Enforce the end condition during matching. Checking the first search result afterward would reject `fullmatch("a|ab", "ab")`.
- Preserve the subject before `pos` for anchors, boundaries and lookbehind. Treat `endpos` as the effective end. Slicing away the prefix changes the meaning of `^`. Keep non-default bounds on Python until normalization, clipping and reversed ranges pass tests.
- For `str`, report Python code-point indices. Rust supplies UTF-8 byte offsets. ASCII offsets coincide. For non-ASCII text, translate sorted endpoints in one forward scan or retain a monotonic cursor across matches. Repeatedly counting from the start can turn dense matches into quadratic work.
- Preserve original `string`, `pos` and `endpos` on each match. For `bytes`, offsets are byte indices. Route mutable buffers, memory views, subclasses and mixed types to CPython for its buffer and error semantics.
- Python strings can contain lone surrogates. If [UTF-8 extraction](https://docs.python.org/3.14/c-api/unicode.html#c.PyUnicode_AsUTF8AndSize) fails for that reason, use CPython with the original string. Propagate unrelated failures such as `MemoryError`.

### Flags and syntax

Re-export the host's `RegexFlag`, constants and aliases. Let Python resolve defaults, scoped overrides and invalid combinations. These cases must stay on Python until equivalent handling is demonstrated.

| Feature | Regression case |
| --- | --- |
| `ASCII`, `UNICODE`, `LOCALE` | ASCII classes restrict `\w` but `.` still consumes a complete Unicode character. Locale-sensitive bytes matching depends on the locale at match time. |
| `IGNORECASE` | Check `[a-z]` against `İ`, `ı`, `ſ` and `K`, with and without `ASCII`. |
| `MULTILINE`, `DOTALL` | Check `$` before a final newline, `^` at nonzero offsets and `.` across newlines. |
| `VERBOSE`, scoped flags | Preserve whitespace inside `[ a]`, escaped comments and local changes such as `(?i:a)b`. |
| `DEBUG` | Preserve compiler output on every invocation. Bypass the package cache. |
| Advanced syntax | Test lookarounds, named backreferences, conditionals, atomic groups and possessive quantifiers independently. |

### Patterns, matches and captures

Both backends return the package's `Pattern` and `Match` wrappers. A pattern holds the canonical Python pattern and optional Rust plan. A match owns its parent and subject, plus either a native match or Rust spans. Preserve `m.re is pattern` and `m.string is subject` on both paths, including callable replacements.

- Expose `pattern`, effective `flags`, `groups` and read-only `groupindex`. Exercise copying, pickling of patterns, generic aliases, representation and equality against the host.
- Support `group`, indexing, `groups(default)`, `groupdict(default)`, `start`, `end`, `span`, `regs`, `lastindex`, `lastgroup` and `expand`. Materialize substrings on demand.
- Keep an unmatched capture distinct from a matched empty string. An unmatched capture has span `(-1, -1)` and defaults to `None` in `group()`. The same capture contributes an empty string to `findall` and `None` to `split`. Check all three `findall` result shapes using whole matches for zero groups, individual captures for one group and tuples for multiple groups.
- `lastindex` reflects capture completion order. In `((a)(b))` the outer group closes last. Final offsets alone cannot reliably recover that order. Keep captures on Python until the backend supplies sufficient information.

### Empty matches and replacements

After an empty match at offset `i`, suppress only another empty match at `i`. A consuming alternative may still start there. After a consuming match, an empty match at its endpoint is legal. Advancing unconditionally skips results. Delegate the entire iteration for nullable patterns until a native cursor can enforce [Python's iteration rules](https://docs.python.org/3.14/library/re.html#re.finditer).

Use the canonical pattern for `split`, `sub` and `subn` initially. For callable replacements, adapt each native match to the package wrapper and propagate exceptions immediately. For a Rust-backed match, implement `expand` by recovering the equivalent native match at its start with the original effective end, verifying its spans, then calling native `expand`. Restrict this replay to the initial context-free, nonempty subset.

A future template parser must validate even when no match occurs. Distinguish `\20` from `\g<2>0`, check octal ranges, preserve literal dollar signs and test invalid group names, unknown escapes, unmatched captures and bytes templates. Keep replacement parsing separate from pattern parsing.

### Errors and warnings

Reuse the host's exception classes. Compare exception type, `args`, message, `msg`, `pattern`, `pos`, `lineno` and `colno` where present. Check warning category, text, count and caller location. Include invalid syntax, incompatible flags, mixed subject types, out-of-range groups and invalid replacement templates. Preserve when an error occurs, including iterator construction versus consumption.

## 4. Resource use and concurrency

**Limits of the speed guarantee.** A single [Rust regex search](https://docs.rs/regex/latest/regex/#iterating-over-matches) has worst-case cost `O(m × n)` for expanded pattern size `m` and subject length in bytes `n`. Repeated searches can cost `O(m × n²)`. [Backtracking](https://docs.rs/fancy-regex/latest/fancy_regex/) can take exponential time. The compatibility API offers no universal time bound or protection against pathological inputs.

- **Compilation.** Bound native program size and cache memory. An over-budget plan uses the validated Python pattern. Keep a distinct reason for this decision so benchmarks show when the workload leaves Rust.
- **Caching.** Start with a per-interpreter LRU of at most 512 plans, keyed by exact source type, value and requested flags. Cache Python-only plans too. Bypass unusual argument types and debug mode. `purge()` clears package caches and calls the host's `re.purge()`, which also affects other users of that module. Existing patterns and matches remain valid.
- **Ownership.** Keep Python owners alive for every borrowed buffer. Never retain a borrowed Rust slice in an escaping match or iterator. Measure cold UTF-8 conversion separately from reuse of an existing representation.
- **Parallelism.** Start attached to Python. Benchmark [PyO3 detachment](https://pyo3.rs/main/parallelism) only for pure Rust work on data safe to access while detached. Evaluate 4 KiB as a candidate threshold. Reattach before creating Python objects, invoking callbacks or raising exceptions. Hold no cache lock across Python calls, object destruction or matching.

## 5. Proposed repository layout

Use maturin to build a mixed Python and Rust package. Keep dispatch visible in Python and restrict the extension to recognition, compilation, matching and offset conversion. Pin tested build dependencies in project metadata and lockfiles when scaffolding.

```text
.
├── Cargo.toml                 # PyO3 and regex, experimental fancy-regex feature
├── pyproject.toml             # maturin, module-name = "rust_re._native"
├── python/rust_re/
│   ├── __init__.py            # Public exports and version-specific signatures
│   ├── __init__.pyi           # Type stubs
│   ├── _dispatch.py           # Host validation, cache and per-call routing
│   └── _objects.py            # Pattern, Match and iterator adapters
├── src/
│   ├── lib.rs                 # PyO3 boundary
│   ├── plan.rs                # Grammar recognition and bounded compilation
│   ├── engine.rs              # Text and bytes execution
│   └── offsets.rs             # Byte and code-point conversion
├── tests/
│   ├── test_contract.py       # Fixed public API examples
│   ├── test_differential.py   # Generated comparisons with the host
│   ├── test_routing.py        # Assert which backend executed
│   └── cpython/               # Version-matched test_re adapter and exclusions
└── benchmarks/                # Reproducible workloads and baseline reports
```

## 6. Executable compatibility examples

Run this block once with the standard library and again with `import rust_re as re` when the package exists. These cases exercise behavior that a successful compilation alone cannot establish.

```python
import re
import sys

# Preserve the original search window and allow alternatives to reach the end.
assert re.compile("^a").search("ba", 1) is None
assert re.compile("a$").search("ab", 0, 1).span() == (0, 1)
assert re.compile("(?<=b)a").search("ba", 1).span() == (1, 2)
assert re.fullmatch("a|ab", "ab").span() == (0, 2)

# An empty match can precede or follow a consuming match at the same boundary.
assert [m.span() for m in re.finditer(r"|a", "a")] == [(0, 0), (0, 1), (1, 1)]
assert re.subn(r"x*", "-", "abxd") == ("-a-b--d-", 5)

# Capture participation and order affect several APIs differently.
m = re.match(r"(?P<outer>(a)(b))(c)?", "ab")
assert (m.lastindex, m.lastgroup) == (1, "outer")
assert (m[4], m.span(4)) == (None, (-1, -1))
assert m.expand(r"\g<outer>-\4") == "ab-"
assert re.findall(r"(a)?b", "b ab") == ["", "a"]
assert re.findall(r"([a-z])([0-9])", "a1b2") == [("a", "1"), ("b", "2")]
assert re.split(r"(,)|;", "a;b,c") == ["a", None, "b", ",", "c"]

# Count code points in text and individual bytes in binary subjects.
assert [m.span() for m in re.finditer("[0-9]+", "é1🔧23")] == [(1, 2), (3, 5)]
assert re.search("x", "\ud800x").span() == (1, 2)
assert re.search(b"[0-9]+", b"\xff42").span() == (1, 3)
assert re.search(rb".", b"\xff").group() == b"\xff"

# Callback matches must refer back to the caller's compiled pattern.
p = re.compile("[0-9]+")
seen = []

def replace(match):
    assert match.re is p
    seen.append(match.span())
    return "#"

assert p.sub(replace, "1a23") == "#a#"
assert seen == [(0, 1), (2, 4)]

# Invalid replacements raise even on a miss.
try:
    re.sub(r"a", r"\g<2>", "bbb")
except re.error as exc:
    assert exc.pos == 3
else:
    raise AssertionError("invalid group reference accepted")

assert bool(re.search(r"\B", "")) == (sys.version_info >= (3, 14))
if sys.version_info >= (3, 13):
    assert re.PatternError is re.error
if sys.version_info >= (3, 15):
    assert re.prefixmatch("a", "ab").span() == (0, 1)
```

## 7. Verification and release gates

### Prove parity and routing independently

1. Run the examples and the host's matching [CPython `test_re` suite](https://github.com/python/cpython/blob/3.14/Lib/test/test_re.py) in isolated processes. Pin the source revision for each interpreter. Redirect the suite's imports explicitly and verify the module under test. Keep the host reference untouched. Record exclusions for private internals with the test name and reason.
2. Generate valid and invalid patterns, subjects, flags, bounds and replacements with a reproducible seed. Compare values, types, spans, metadata, warnings, exceptions and callback traces. Save minimized failures as deterministic fixtures.
3. Run the same eligible cases with automatic dispatch, forced Python and forced Rust. Forced Rust must fail the test on fallback. Assert the fallback reason for ineligible cases. Exercise cache eviction, `purge()`, concurrent use and callbacks that re-enter the module.
4. Test the installed release wheel from outside the source tree. Record Python patch version, platform, Rust toolchain, dependency lockfile and enabled features. Block release on any unexplained public API difference or unexpected route.

### Measure the whole Python call

Use `pytest-benchmark` or an equivalent repeatable harness. Compare host `re`, forced Python wrappers and automatic dispatch on the same machine. Validate outputs before timing. Report backend counts separately with instrumentation disabled during timing.

| Dimension | Required cases |
| --- | --- |
| Setup | Cold compile, warm cache hit, precompiled pattern, cache churn beyond capacity |
| Inputs | 32 B, 4 KiB and 1 MiB subjects with ASCII, multibyte text and arbitrary bytes |
| Match density | Early hit, late hit, miss and many short matches |
| API cost | Search only, reading groups and spans, fully consumed iterators, substitution callbacks |
| Concurrency | One and multiple threads, shared and independent compiled patterns |

**Proposed promotion rule.** For each candidate route, preselect a representative workload and record its baseline. Require at least a 10% median improvement over stdlib on that workload and no more than a 5% median regression on its short-input controls across three independent runs. Report spread, peak memory and cold compile cost separately. If noise obscures the decision, repeat on a stable runner. Keep routes that miss the target disabled or narrow their eligibility. Require at least one enabled Rust route to ship an accelerated release.

## 8. Delivery sequence

| Phase | Deliverable | Exit condition |
| --- | --- | --- |
| 1. Reference behavior | Build the mixed package, Python wrappers, diagnostics and test adapter. Delegate matching to CPython. | A wheel passes the public contract on each target runtime. Identify any wrapper incompatibilities before adding acceleration. |
| 2. Text search | Implement the grammar, plan cache, Rust `search`, `match` and `fullmatch`, and offset mapping. | Forced Rust passes eligible text cases. Unsupported patterns and bounds take the expected Python route. Benchmark each operation. |
| 3. Iteration and bytes | Add nonempty `finditer` and `findall`, then independent byte plans. | Verify complete iterator consumption, subject lifetimes, multibyte offsets and invalid UTF-8. Apply the promotion rule per route. |
| 4. Release | Run the version matrix, publish benchmark methodology and document limitations. | All advertised wheels pass section 7. Report which operations actually ran in Rust. |

After release, evaluate captures, nullable iteration, native replacement parsing and Tier 2 independently. Consider `findall_many` and `sub_many` only when profiling shows that crossing the Python boundary dominates the workload.
