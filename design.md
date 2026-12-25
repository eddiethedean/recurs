# recurs design — A Python-compatible regex engine written in Rust

**Status** — [0.5.0 matcher preview](README.md). The standalone VM and Python wheel execute literals, classes, anchors, alternatives, repeats, captures, lookaround, backreferences, conditionals and atomic groups. Case folding, word boundaries, complete Unicode classification, locale-dependent matching, iteration, splitting and replacement remain planned. The examples below also describe those features, which currently require CPython.

## 1. What callers can expect

The migration target is a one-line import change. The same code must work with either import on the same interpreter.

```python
import re  # Change to "import recurs as re" to use the package.

ticket = re.compile(r"BUG-[0-9]+")
match = ticket.search("🔧 BUG-42")
assert match.group() == "BUG-42"
assert match.span() == (2, 8)
assert match.re is ticket
```

**Compatibility comes first.** Implement Python regex semantics in our own Rust core. Use CPython's `re` as the reference in tests and benchmarks. No runtime pattern validation, matching or replacement depends on the host regex engine. Python still provides the interpreter, objects and user callbacks.

**Performance is a release criterion.** The first workloads are repeated searches and token extraction from logs, including long misses. Measure end-to-end Python calls, including compilation, conversion and result construction. Compare the baseline Rust VM, optimized Rust execution and stdlib `re` separately.

### Proposed support matrix

**CPython's official `Lib/test/test_re.py` is the primary compatibility suite for `recurs`.** Run it on GIL-enabled CPython 3.11, 3.12, 3.13, 3.14 and 3.15. Each interpreter defines its own expected behavior. Track regressions through the 0.x milestones. **Release 1.0.0 requires the full official suite to pass on all five versions** under the [release criteria](#7-verification-and-release-gates).

| Runtime | Behavior to preserve |
| --- | --- |
| 3.11–3.12 | Export `re.error`, retain the host's legacy `template` and `TEMPLATE` names, and reject misplaced global flags such as `a(?i)b`. |
| 3.13 | Expose `PatternError` with `error` as an alias. Follow the [removal of the template API](https://docs.python.org/3.13/whatsnew/3.13.html#removed) and positional argument warnings for `split`, `sub` and `subn`. |
| 3.14 | Accept the end anchor `\z` and allow `\B` to match empty input, as specified by [Python 3.14](https://docs.python.org/3.14/library/re.html#regular-expression-syntax). |
| 3.15 | Expose [`prefixmatch`](https://docs.python.org/3.15/library/re.html#re.prefixmatch) on the module and compiled patterns. Retain `match`. |

The application-facing contract covers the documented module functions, flags, exceptions, compiled patterns and matches. Implement utilities such as `escape` in Rust. Preserve the host's exports, signatures, keyword handling and warnings. Do not patch `sys.modules` or depend on private `_sre` entry points.

**Compatibility boundary.** A package-defined type cannot satisfy every native `re.Pattern` or `re.Match` identity check. Libraries that require those exact types remain an interoperability risk. Test and document this boundary before claiming drop-in compatibility. Private cache layout, free-threaded builds, other Python implementations and bulk APIs are outside the 1.0 scope.

## 2. SOLID architecture for the Rust engine

### Dependency policy

Build the parser, compiler, matcher, search optimizations and replacement engine in this repository. The core must build and run its Rust tests without Python or an external regex engine. PyO3 provides the Python interface and maturin builds wheels. Use other crates selectively for well-defined utilities such as byte search when measurements justify them. Keep a simple Rust implementation to test each optimized primitive against.

Neither the `regex` family, `fancy-regex` nor RustPython's SRE engine is required for matching. They can serve as engineering references or benchmark comparisons. The package must never hand a pattern to another engine for validation, compilation or execution.

### Component boundaries

Use two workspace crates. `recurs-bindings` depends on `recurs-core`. The core defines the rules for compilation, matching and iteration. The bindings manage interpreter access, Python object lifetimes and calls into Python. Only the bindings depend on PyO3.

The diagram traces a pattern from compilation through one operation. The core returns owned match data so the bindings can safely create a Python object after the search ends.

```text
Compile    Bindings → Parser → Analyzer → Compiler → Program
Plan       Program + operation + input kind → Planner → Matcher
Search     Bindings → Operation → Cursor → Matcher (VM or optimized)
Return     Matcher → MatchRecord → Cursor → Operation → Bindings
```

| SOLID principle | Design decision | How to verify it |
| --- | --- | --- |
| Single responsibility | The parser owns syntax, the analyzer proves properties, the compiler emits instructions, the VM explores choices and the cursor advances between matches. | Test each stage from its inputs and outputs. A change to empty-match iteration belongs in the cursor tests. |
| Open/closed | Each search optimization supplies an eligibility check and a matcher. Register it in the planner. Version differences live in compatibility profiles. | Add a prefix scan without changing the parser, cursor, Python API or baseline VM. |
| Liskov substitution | Every selected matcher honors the same search contract over its admitted inputs. | Compare each eligible implementation against the VM on identical requests, including misses, capture order and failures. |
| Interface segregation | A cursor asks for one match. Template expansion reads capture data. Interrupt checks answer one question. | Test the cursor with a scripted matcher and expansion with saved captures, without starting Python or compiling a pattern. |
| Dependency inversion | The core defines the interfaces it consumes. The bindings supply host services at the call boundary. | Build and test the core without Python. Inject a deterministic interrupt check in Rust tests. |

### What each component owns

| Owner | Input and output | Lifetime |
| --- | --- | --- |
| Binding module | Select the profile, translate arguments, manage caches and map diagnostics to Python exceptions and warnings. | One instance per interpreter. |
| Compilation pipeline | Turn original source and flags into a syntax tree, analyzed intermediate representation and immutable `Program`. The debug formatter reads compiler metadata. | Discard temporary structures after compilation. Patterns and caches may share the program. |
| Planner | Select an execution strategy from proven pattern properties, operation mode, input kind and flags. | Choose once per operation, before observable work. |
| Matcher | Execute one request using private scratch space. Return a match, a miss or an error. | One execution context per active operation. Choices, captures and repeat counters never enter the program cache. |
| Cursor | Track the original window, next candidate and suppression of a repeated empty match. | One per iterator or consuming operation. |
| Output operations | Turn ordered matches into split fields, template pieces or replacement requests. Track output boundaries and counts independently of search progress. | One per call. The bindings own Python return objects and perform the final join for callable replacements. |

### Search contract and extension points

Use concrete Rust types for the fixed compilation stages. Keep traits at boundaries with interchangeable behavior. The internal matcher is bound to its program at construction. Its only operation searches for one result. Expose `InterruptCheck` to the bindings so the core can poll without importing Python.

```rust
pub(crate) trait Matcher {
    fn find(
        &mut self,
        request: Request<'_>,
        interrupts: &mut dyn InterruptCheck,
    ) -> Result<Option<MatchRecord>, MatchError>;
}

pub trait InterruptCheck {
    fn interrupted(&mut self) -> bool;
}
```

- **Request.** Borrow the subject for this call. Carry the original normalized window, next candidate, mode (`Search`, `Prefix` or `Full`) and optional offset where an empty result is forbidden. Supply current byte classification data for locale-dependent matching. Never retain the borrowed view in a returned record.
- **Result.** `Ok(Some(record))` carries the first permitted match in Python order, optional spans for all captures and the last group closed. `Ok(None)` means the requested search is exhausted. `Err` propagates failures such as interruption or allocation failure. The cursor advances only on a successful match and stops on exhaustion or error.
- **Eligibility.** The planner selects the VM if no optimization proves eligibility. Once selected, a matcher must handle every subsequent cursor position in that operation, including an empty-match restriction. A runtime error must never trigger a retry. Use static dispatch for matching instructions and keep strategy selection outside the loop.
- **Extension example.** A prefix matcher can propose candidate starts and use the VM to check each one. It must preserve the original window and stop at the first valid match. Register this composition as one strategy. A failed candidate continues the search, while a VM error ends it.
- **Host services.** The bindings provide the interrupt check and current locale data. Poll at bounded work intervals, including during long scans. Preserve a pending Python exception in the adapter and restore it when Rust reports interruption. The core receives only Rust values. Use a no-op check or a check that interrupts on a chosen poll in core tests.

For example, `pattern.sub(callback, text)` creates a cursor and matcher. The Rust replacement operation yields a match record to the binding, which creates a `Match` and invokes the callback. Resume with fresh access to the subject only if the callback returns. A recursive call on the same pattern shares its immutable program and allocates independent execution state. No Python callback runs inside the VM.

### From source to a match

1. **Bind arguments.** Select a compatibility profile for the running Python minor version. Preserve argument validation order. Recompiling a package pattern with zero flags returns the same object. Reject extra flags on compiled patterns. For interoperability with a host `re.Pattern`, read its source and flags and compile them locally. Never call its matching methods.
2. **Parse Python syntax.** Use separate text and byte readers with a common parser. Track source positions, scoped flags, capture numbers, group names and references. Emit diagnostics in original source units. For example, reject `\p{L}` and accept `\z` only on profiles that support it.
3. **Analyze the pattern.** Compute minimum and maximum width, whether a match can be empty, and any literal prefix required at the start of every match. Check fixed-width lookbehind, group references and flag conflicts. Treat unknown optimization properties conservatively.
4. **Compile an immutable program.** Lower the syntax tree to our own instructions. Retain group metadata, effective flags and source spans for diagnostics. Represent large bounded repetitions with counters. Keep compiled programs shareable and execution state local to each search or iterator.
5. **Execute in Rust.** Every supported pattern has a complete virtual machine (VM) program. Optional search optimizations may narrow candidate positions or handle a proven subset directly. Choose before yielding results or invoking callbacks. Propagate execution failures without replay.

During development, mark valid but unimplemented features explicitly in test reports. They block compatibility sign-off. An unsupported feature must never masquerade as invalid syntax, an ordinary miss or a successful run through a different engine.

### Backtracking virtual machine

Use an iterative interpreter with an explicit stack. Each choice point records the next instruction, subject position and checkpoints for restoring captures and repeat state. On failure, undo changes since that checkpoint and resume the next alternative. Keep the original window and current candidate start distinct.

| Instruction family | Required behavior |
| --- | --- |
| Literal, class, dot, anchor | Consume input in the subject's units or inspect a boundary without consuming it. |
| Branch, jump, repeat | Try alternatives in source order. Reverse repeat priority for lazy quantifiers. Guard zero-progress loops without discarding consuming alternatives. |
| Open and close capture | Record spans and the last group closed. Restore both when a branch fails. |
| Backreference, conditional | Read the current branch's capture state. Distinguish an empty capture from an absent one. |
| Lookaround | Enter an assertion frame. Resolve it atomically and resume at the outer cursor. |
| Atomic group, possessive repeat | Discard internal choices on success while preserving choices made before entry. |
| Accept | Apply the operation's end and empty-match constraints only at the top level. If acceptance fails, try remaining choices at this candidate. |

For example, `fullmatch("a|ab", "ab")` first reaches acceptance after `a`. The subject has a remaining character, so the VM retries `ab` at the original start and succeeds. The same program returns `a` for `match`.

### Nested assertions and rollback

Each assertion frame saves its return instruction, outer cursor, choice stack depth, repeat state and capture log position. Use the VM stack for nested assertions so nesting does not consume the native call stack.

1. Start lookahead at the current cursor. For lookbehind, subtract its fixed width in subject units. Insufficient preceding input makes the inner pattern fail. The original subject prefix remains visible before `pos`.
2. Resolve the inner pattern independently of the outer `fullmatch` end condition and empty-match guard. Try inner alternatives until the first success or until the frame exhausts its choices.
3. Restore the outer cursor and repeat state. Discard every choice created inside the assertion. A successful positive assertion keeps its captures and `lastindex` in the outer undo log. A failed positive assertion and both outcomes of a negative assertion restore the entry captures. Invert the inner result for a negative assertion.
4. If a later instruction fails, an older outer choice can undo those retained captures. It cannot retry alternatives inside a completed assertion. For example, `fullmatch(r"(?=(a|ab))\1", "ab")` fails because the lookahead committed to `a`.

Atomic groups commit at group exit. Possessive repeats commit after each completed iteration. Both retain consumed input on success and preserve choices made before entry. See the [0.5 examples](#phase-05-advanced-syntax). For nullable repeats, honor mandatory iterations before suppressing another zero-progress iteration at the same position. In greedy and lazy repeats, preserve remaining alternatives that can consume input.

### Optimize one behavior at a time

Start with a direct literal search and a required-prefix scan. For `BUG-[0-9]+`, scan for `BUG-` and let the VM verify the digits at each candidate. On failure, resume at the next possible start, including overlapping prefixes. For `BUG-|FIX-` neither prefix alone is safe. Disable the optimization when flags, locale or case folding invalidate the proof.

If profiles show repeated backtracking dominates regular patterns, evaluate a project-owned ordered finite automaton over the same intermediate representation. Admit a pattern only when the automaton preserves branch priority, captures and empty-match behavior for the requested operation. Keep the VM available for every case, including backreferences and conditionals. The [verification rules](#7-verification-and-release-gates) apply to each optimization.

### Private compiler compatibility

By milestone 0.9, expose `recurs._compiler` both as a package attribute and as an importable submodule. Keep this interface private and separate from the public exports. The bindings expose the following Rust implementations even when optimizations are disabled.

| Interface | Owner and behavior | Acceptance check |
| --- | --- | --- |
| `_compiler._generate_overlap_table(prefix)` | The core computes the length of the longest proper prefix that is also a suffix at each position, in linear time. Share the routine with prefix search. | Pass `ImplementationTest.test_overlap_table`. Compare empty, repeated and overlapping text and byte prefixes with the pinned host. |
| `_compiler.MAXREPEAT` | Expose the repeat limit from the same target profile used by the parser and compiler. | Pass `ImplementationTest.test_signedness` and compare the numeric value and representation with the host. Test repeat counts at the boundary. |
| `_compiler.MAXGROUPS` | Expose the profile's capture group limit and use it for group validation. | Compare its value with the target interpreter and test boundary validation without allocating billions of groups. |

Use host values only as test references. The installed wheel must provide these names without importing the host compiler or calling `_sre`. Test direct attribute access before importing the submodule explicitly so the runner cannot hide a missing package attribute.

## 3. Python behavior that constrains the implementation

### Search windows and offsets

- `search` tries candidate starts in order from `pos`. `match` starts only at `pos`. `fullmatch` must also reach `endpos`. Normalize and clip bounds as the host does, including reversed windows. Preserve the prefix before `pos` for anchors, word boundaries and lookbehind.
- Represent text as a sequence of Python code points. Use an ASCII view when possible and a code-point buffer for the general case. A `u32` can represent lone surrogates that Rust `char` and [strict UTF-8 extraction](https://docs.python.org/3.14/c-api/unicode.html#c.PyUnicode_AsUTF8AndSize) cannot. Apply the same rule to patterns and replacement text. Keep public offsets in code points throughout.
- Read binary subjects as bytes, including invalid UTF-8. Hold the buffer export while an iterator needs it so resizing a `bytearray` raises `BufferError`. A standalone match stores spans and the subject, releasing the search export so later group reads can observe mutations and clip to the current length. Test mutation during callbacks and iteration. Never hold a Rust slice into mutable storage across a Python call.
- Retain the original subject, normalized `pos` and `endpos` on each match. Test subclasses, mixed types and error ordering at the binding boundary.

### Flags and syntax

Expose a compatible `RegexFlag`, constants and aliases. Resolve defaults, scoped overrides and invalid combinations in Rust. Select Unicode data by interpreter profile and verify the tables against the target runtime. Isolate locale-sensitive byte classification behind a match-time interface.

| Feature | Regression case |
| --- | --- |
| `ASCII`, `UNICODE`, `LOCALE` | ASCII classes restrict `\w` but `.` still consumes a complete Unicode character. Locale-sensitive bytes matching depends on the locale at match time. |
| `IGNORECASE` | Check `[a-z]` against `İ`, `ı`, `ſ` and `K`, with and without `ASCII`. |
| `MULTILINE`, `DOTALL` | Check `$` before a final newline, `^` at nonzero offsets and `.` across newlines. |
| `VERBOSE`, scoped flags | Preserve whitespace inside `[ a]`, escaped comments and local changes such as `(?i:a)b`. |
| `DEBUG` | Bypass the cache. Render the target CPython version's parse tree and disassembly on every invocation, including repeated compilation. |
| Advanced syntax | Test lookarounds, named backreferences, conditionals, atomic groups and possessive quantifiers independently. |

### Versioned Unicode data

Generate immutable tables offline from the [Unicode Character Database](https://www.unicode.org/reports/tr44/). Record the release, source URLs and checksums in a manifest. The runtime selects a bundled profile and requires no downloads. Verify each mapping against the pinned interpreter's `unicodedata.unidata_version` in CI.

| CPython | 3.11 | 3.12 | 3.13 | 3.14 | 3.15 |
| --- | --- | --- | --- | --- | --- |
| Unicode database | 14.0.0 | 15.0.0 | 15.1.0 | 16.0.0 | 17.0.0 |

- Generate character categories, numeric properties, whitespace, identifier properties, simple case mappings and Unicode names, including aliases and algorithmic names. Derive `\d` from decimal digits, `\w` from Python alphanumeric characters plus underscore, and `\s` from Python whitespace rules.
- Model the target version's [extra case equivalences](https://raw.githubusercontent.com/python/cpython/3.14/Lib/re/_casefix.py) for case-insensitive literals and sets. Check backreferences separately. Full case folding can expand a single character into multiple code points and would change match lengths.
- Regenerate twice and compare outputs. Check every code point against the pinned interpreter's `isdecimal`, `isalnum` and `isspace` predicates. Compare named escapes, case pairs, boundary cases and characters that changed between profiles against stdlib `re`. Keep ASCII and locale-dependent byte behavior separate.

### Patterns, matches and captures

The bindings expose `Pattern` and `Match` objects. A pattern owns its original source and compiled Rust program. A match owns its parent, subject, finalized spans and capture completion metadata. Preserve `m.re is pattern` and `m.string is subject`, including for callable replacements.

- Expose `pattern`, effective `flags`, `groups` and read-only `groupindex`. Exercise copying, pickling of patterns, generic aliases, representation and equality against the host.
- Support `group`, indexing, `groups(default)`, `groupdict(default)`, `start`, `end`, `span`, `regs`, `lastindex`, `lastgroup` and `expand`. Materialize substrings on demand.
- Keep an unmatched capture distinct from a matched empty string. An unmatched capture has span `(-1, -1)` and defaults to `None` in `group()`. The same capture contributes an empty string to `findall` and `None` to `split`. Check all three `findall` result shapes using whole matches for zero groups, individual captures for one group and tuples for multiple groups.
- `lastindex` reflects capture completion order. In `((a)(b))` the outer group closes last. Final offsets alone cannot reliably recover that order. Update `lastindex` on each group close and restore its prior value on backtracking.

### Empty matches and replacements

After an empty match at offset `i`, suppress only another empty match at `i`. A consuming alternative may still start there. After a consuming match, an empty match at its endpoint is legal. Advancing unconditionally skips results. Implement [Python’s iteration rules](https://docs.python.org/3.14/library/re.html#re.finditer) once in the Rust cursor shared by `finditer`, `findall`, `split`, `sub` and `subn`. Keep the last emitted slice boundary separate from the next search position.

Parse replacement templates in Rust before searching, including when the subject has no match. Share the expansion logic across `sub`, `subn` and `Match.expand`, reading saved captures directly. Test `count`, `maxsplit` and captured delimiters.

For callable replacements, preserve [CPython's evaluation order](https://raw.githubusercontent.com/python/cpython/3.14/Modules/_sre/sre.c). Invoke Python exactly once per selected match, in order. Propagate a raised exception immediately. A returned `None` removes the match and still increments the substitution count. Retain other returned objects alongside unmatched slices until the final text or bytes join. Defer result-type errors to that join so later callbacks still run and their exceptions take precedence. Never coerce a result to text or replay a callback.

Distinguish `\20` from `\g<2>0`, check octal ranges, preserve literal dollar signs and test invalid group names, unknown escapes, unmatched captures and bytes templates. Keep replacement parsing separate from pattern parsing.

### Errors and warnings

Map Rust diagnostics to the target version's Python exception types and aliases at the binding boundary. Compare exception type, `args`, message, `msg`, `pattern`, `pos`, `lineno` and `colno` where present. Check warning category, text, count and caller location. Include invalid syntax, incompatible flags, mixed subject types, out-of-range groups and invalid replacement templates. Preserve when an error occurs, including iterator construction versus consumption.

## 4. Resource use and concurrency

**Worst-case behavior.** A backtracking VM can take exponential time. An explicit stack protects the native call stack but consumes heap memory. Prefix scanning can reduce candidate starts without improving the worst case. Publish bounds only for algorithms and operations that have been analyzed, including repeated searches.

- **Resource handling.** Check arithmetic for widths, repeat counts and buffer sizes. Bound parser recursion and use fallible allocation for growing VM state. If an optional accelerator exceeds its budget, discard it before execution and use the VM. Propagate allocation failures and interrupts. Test expensive cases in isolated processes with timeouts.
- **Caching.** Start with a per-interpreter LRU of up to 512 programs keyed by exact source type, value, requested flags and profile. Bypass unusual argument types and debug mode. `purge()` clears package program and template caches. Existing matches, patterns and unrelated stdlib caches remain valid.
- **Ownership.** Keep Python owners alive for borrowed data. Never retain a borrowed Rust slice in an escaping match or iterator. Measure text conversion and copying separately from execution.
- **Parallelism.** Start attached to Python. Benchmark [PyO3 detachment](https://pyo3.rs/main/parallelism) for pure Rust work on owned or safely shared immutable data. Check for interrupts during long searches. Reattach before creating Python objects, invoking callbacks or raising exceptions. Hold no cache lock across Python calls, object destruction or matching.

## 5. Proposed repository layout

Use a Cargo workspace to enforce the [component boundaries](#component-boundaries). Pin tested dependencies when scaffolding. Expose compilation, operations, opaque programs, result types and host interfaces from the core. Keep the syntax tree, instructions, planner and VM state private. The binding crate constructs the adapters and passes them to core operations.

```text
.
├── Cargo.toml                 # Workspace and shared build settings
├── pyproject.toml             # maturin, module-name = "recurs._native"
├── tools/unicode/             # Pinned UCD manifest and deterministic generator
├── crates/
│   ├── core/src/
│   │   ├── lib.rs             # Public core API and opaque program handle
│   │   ├── parser.rs          # Python grammar, flags and source diagnostics
│   │   ├── analysis.rs        # Width, nullability and required prefixes
│   │   ├── prefix.rs          # Shared prefix overlap computation
│   │   ├── compiler.rs        # Instruction generation and program metadata
│   │   ├── planner.rs         # Eligibility checks and matcher construction
│   │   ├── matcher.rs         # Matcher, Request, MatchRecord and MatchError
│   │   ├── interrupts.rs      # InterruptCheck contract
│   │   ├── vm.rs              # Choices, repeats, assertions and captures
│   │   ├── subject.rs         # Code-point and byte readers
│   │   ├── window.rs          # Bound clipping and candidate positions
│   │   ├── profile.rs         # Version rules and character data
│   │   ├── unicode/           # Generated tables for each supported profile
│   │   ├── debug.rs           # Version-specific CPython debug formatting
│   │   ├── cursor.rs          # Search windows and empty-match progression
│   │   ├── operations.rs      # Search, iteration, split and output sequencing
│   │   ├── replace.rs         # Template parsing and expansion
│   │   └── optimize.rs        # Optional literal and prefix search
│   └── bindings/src/
│       ├── lib.rs             # PyO3 module and adapter construction
│       ├── api.rs             # Arguments, result conversion and diagnostics
│       ├── compiler_api.rs    # Private compiler helpers and profile constants
│       ├── cache.rs           # Interpreter-local program and template caches
│       ├── host.rs            # Subject owners, locale data and interrupt checks
│       ├── objects.rs         # Pattern, Match and iterator types
│       ├── scanner.rs         # Scanner and Pattern.scanner adapters
│       └── callbacks.rs       # Python replacement calls and result assembly
├── python/recurs/
│   ├── __init__.py            # Public exports and version-specific aliases
│   ├── _compiler.py           # Re-export Rust compiler helpers and limits
│   └── __init__.pyi           # Type stubs
├── tests/
│   ├── cpython/
│   │   ├── versions.toml      # CPython patch versions and source revisions
│   │   ├── run_suite.py       # Run official test_re against re or recurs
│   │   ├── subprocess_checks.py # Child exit checks and failure probes
│   │   ├── coverage.toml      # Test ownership by pinned revision and ID
│   │   ├── report.py          # Per-version results and regression dashboard
│   │   └── baseline.json      # Per-version outcomes and open cases
│   ├── test_contract.py       # Fixed public API examples
│   ├── test_differential.py   # Generated comparisons with the host
│   └── test_routing.py        # Compare VM and optimized execution
└── benchmarks/                # Reproducible workloads and baseline reports
```

## 6. Executable compatibility examples

These examples supplement the official suite. Run this block once with the standard library and again with `import recurs as re` when the package exists.

```python
import re
import sys

# The official suite accesses private compiler attributes through the package.
assert re._compiler._generate_overlap_table("") == []
assert re._compiler._generate_overlap_table("ababba") == [0, 0, 1, 2, 0, 1]
assert re._compiler._generate_overlap_table(b"aaaa") == [0, 1, 2, 3]
assert re._compiler.MAXREPEAT >= 0
assert re._compiler.MAXGROUPS >= 0

# Preserve the original search window and allow alternatives to reach the end.
assert re.compile("^a").search("ba", 1) is None
assert re.compile("a$").search("ab", 0, 1).span() == (0, 1)
assert re.compile("(?<=b)a").search("ba", 1).span() == (1, 2)
assert re.fullmatch("a|ab", "ab").span() == (0, 2)

# A failed alternative must restore captures. A failed prefix may overlap a hit.
assert re.fullmatch(r"(?:(a)b|a)c", "ac").groups() == (None,)
assert re.search(r"aba[0-9]+", "ababa42").span() == (2, 7)
assert re.fullmatch(r"(?>a|ab)c", "abc") is None
assert re.fullmatch(r"(ab)\1", "abab").group(1) == "ab"

# Assertion success is local and atomic. Outer backtracking undoes its captures.
assert re.fullmatch(r"a(?=b)b", "ab") is not None
assert re.fullmatch(r"(?=(a|ab))\1", "ab") is None
assert re.fullmatch(r"(?=(ab|a))\1", "ab").group(1) == "ab"
assert re.fullmatch(r"(?:(?=(a))b|a)", "a").groups() == (None,)
assert re.fullmatch(r"(?!(a)b)a", "a").groups() == (None,)
assert re.fullmatch(r"(?=(?=(a)))\1", "a").group(1) == "a"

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

# A callback can delete a match. A bad return type is detected at the join.
assert re.subn("a", lambda m: None, "aa") == ("", 2)
assert re.subn(b"a", lambda m: None, b"aa") == (b"", 2)

for data in ("aa", b"aa"):
    for fail_later in (False, True):
        calls = []

        def invalid_result(match):
            calls.append(match.start())
            if fail_later and len(calls) == 2:
                raise RuntimeError("second callback")
            return 42

        try:
            re.sub(data[:1], invalid_result, data)
        except (TypeError, RuntimeError) as exc:
            assert type(exc) is (RuntimeError if fail_later else TypeError)
            assert calls == [0, 1]
        else:
            raise AssertionError("invalid callback result accepted")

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

### Primary compatibility gate — official CPython tests

Starting with milestone 0.1, run one required CI job per supported minor version on every pull request and release. The upstream suites for [3.11](https://github.com/python/cpython/blob/3.11/Lib/test/test_re.py), [3.12](https://github.com/python/cpython/blob/3.12/Lib/test/test_re.py), [3.13](https://github.com/python/cpython/blob/3.13/Lib/test/test_re.py), [3.14](https://github.com/python/cpython/blob/3.14/Lib/test/test_re.py) and [3.15](https://github.com/python/cpython/blob/v3.15.0/Lib/test/test_re.py) evolve independently. Use the following procedure for each job.

1. **Pin the inputs.** Record the interpreter's exact patch version and matching CPython release commit in `tests/cpython/versions.toml`. Load `Lib/test` from that commit, including `test.support` and `test.re_tests`, even when the interpreter distribution omits the test package. Expose only the pinned `test` package to the runner so the rest of the standard library comes from the installed interpreter. Verify the loaded source paths.
2. **Establish a baseline.** Run the unmodified `test.test_re` with `unittest` against stdlib `re`. Capture test IDs, outcomes and skip reasons. Fail the job if the suite is missing, collects no tests or fails on the reference interpreter.
3. **Exercise the installed wheel.** In a fresh process outside the source tree, redirect the suite's `import re` and public `from re import …` bindings to `recurs` before executing the test module. Preserve assertions, fixtures, source locations and test IDs. Leave `sys.modules["re"]` and test helpers bound to stdlib `re`. Check the wheel path, verify redirected bindings and trace an actual test call into the package.
4. **Compare by test ID.** Pair each result with its stdlib baseline on the same runner and preserve upstream platform and resource skips with reasons. Reject missing IDs, unexpected skips, collection errors, crashes, timeouts and accidental use of the host engine at every milestone. Apply the version-specific criteria below to package failures.

### Suite adapter requirements

- **Collection.** Audit imports and module-level decorators on every pin. The suite imports `Scanner` directly even though `re.__all__` omits it. Bind it explicitly to `recurs.Scanner`. Provide the types needed at import time, including `Pattern`. During development, unfinished operations raise a recognizable unsupported-feature error when called. Keep those tests in the results and remove all placeholders by milestone 0.9.
- **Scanner behavior.** Implement `Pattern.scanner(string, pos, endpos)` over the Rust cursor, including its `pattern` attribute and sequential `match` and `search` methods. Build `Scanner.scan` on top, preserving rule order, action callbacks, ignored tokens and the unmatched remainder. Test both direct imports and the suite's mixed keyword-argument cases.
- **Private imports.** Inventory dependencies such as `re._constants.MAXGROUPS`, `re._compile` and `_sre` per revision. Allow reference constants and import-only checks in the runner. Resolve `re._compiler` through the [package's Rust implementations](#private-compiler-compatibility). Never supply missing package attributes from stdlib. For mixed tests, retain the public assertions and verify that pickling reconstructs a package pattern.
- **Debug output.** The official `DebugTests` compare exact opcode names, offsets and formatting. Generate this display from the Rust compiler's intermediate representation using a version-specific formatter. Keep the execution bytecode independent. Require exact output on repeated calls and verify that debug compilation bypasses caches.

### Test ownership and subprocess checks

Starting in 0.1, classify each pinned test ID in `coverage.toml`. Run every ID and record ownership separately from its outcome.

| Ownership | Evidence required | Reporting |
| --- | --- | --- |
| Package | Verify the tested call or attribute resolves to the installed wheel. | Count toward package coverage. |
| Mixed | Identify the package assertions and verify their bindings independently of host setup or helpers. | Include in the package denominator. Credit a pass only when the package assertions run and the test passes. |
| Host only | Confirm that the test exercises CPython alone, such as a direct `_sre` case-helper test. | Include in the full suite result and list separately. Omit from both sides of the package coverage fraction. |

Review classifications when updating a pin. Fail CI on unclassified IDs or unexpected host routing. A missing package implementation stays assigned to the package and counts as incomplete. The adapter's self-test must show that a passing host-only check cannot improve the package score.

For subprocess tests such as `ReTests.test_regression_gh94675`, verify the child outcome independently of the parent assertion. A worker that exits after an exception can satisfy a timeout-only assertion.

1. Track children launched by the case, associate them with the parent test ID and capture exit status, elapsed time and stderr. Use the same supervision for the reference and wheel runs. Keep upstream assertions unchanged.
2. Require a successful exit for workers expected to complete normally. Fail the case on an unexpected nonzero exit, signal, missing status or timeout, even if the parent reports success. Terminate and reap timed-out workers. Preserve child diagnostics in the report.
3. Add a supplemental check that runs the regression's substitution in a fresh worker, verifies the installed wheel path and returns a completion record with the result. Compare with the host in a separate worker. Treat absent completion as a failure. Run this check once substitution is implemented in 0.8 and require it for 1.0.
4. In 0.1, test the supervisor with a successful child, a child that raises while its parent reports success, and a child that times out. The harness must reject both faulty runs and leave no workers behind.

### Development and release criteria

**Regression protection applies to every milestone and patch release.** Establish the first baseline in 0.1.0. From then on, compare each pull request with its target branch and each release candidate with the previous release on its release line. For a new milestone, use the latest release of the preceding milestone. For example, compare `0.1.1` with `0.1.0` and `0.2.0` with the latest `0.1.x`.

Use identical interpreter pins and runner settings. Block newly failing or unsupported cases, missing IDs, new skips and loss of package coverage. Compare individual outcomes so gains elsewhere cannot offset a regression. A patch must also satisfy its milestone's exit criteria. Never replace the reference report with the candidate's results before the checks pass.

| Milestone | Required result |
| --- | --- |
| 0.1 | Build and import the wheel on all five runtimes. Run the standalone Rust tests. Establish a reviewed baseline for each official suite. Verify detection of a deliberate package failure, a hidden child failure and incorrect host-only attribution. Assign each incomplete case a target milestone. |
| 0.2 | Pass the [compiler fixtures and release checks](#phase-02-parser-and-compiler) and all five assigned diagnostic tests on every pin. |
| 0.3 | Pass the [literal VM fixtures and release checks](#phase-03-basic-vm-and-literals) and the four assigned package tests on every pin. |
| 0.4 | Pass the [branch, repeat and capture checks](#phase-04-branches-repeats-and-captures) and every assigned package test present in each pinned suite. |
| 0.5 | Pass the [advanced syntax checks](#phase-05-advanced-syntax) and every assigned package test present in each pinned suite. |
| 0.6–0.8 | Pass each milestone's fixtures and close its assigned cases before tagging the release. |
| 0.9 | Complete public API, private compiler and robustness checks. Publish any remaining failing test IDs and their causes as blockers for 1.0. |
| **1.0 and later** | **Pass the full official CPython `test_re` suite on 3.11–3.15** with both the baseline Rust VM and the default optimized wheels. Pass the supplemental tests and meet the performance and memory budgets. |

**From 1.0.0 onward, the release gate applies independently to each interpreter and execution mode.** Require the same collected IDs as the pinned host suite and a pass for every test that passes on the host. Allow only upstream skips reproduced by the host on the same runner for the same reason. Report them separately. Any failure, error, unsupported case, project exclusion, project-added expected failure or extra skip blocks release.

Publish a dashboard per Python version showing collected IDs, passes, failures, unsupported features, upstream skips and regressions. Count each test in one outcome category and list regressions separately with the previous and current outcomes. Show two fractions. The full suite uses all host-passing IDs as its denominator. Package coverage uses only host-passing IDs classified as package or mixed. Count verified passes in each corresponding numerator. Report an empty denominator as unavailable.

Archive machine-readable results, subtest details, skip reasons, Python patch version, CPython commit, platform, wheel, Rust toolchain, lockfile and enabled features. When a pin changes, run the old and new pins against the reference build, review added or removed tests and compare both builds on the new pins. Require all five reports before each release.

### Supplemental tests for parity and routing

- Run the examples in section 6 and generate valid and invalid patterns, subjects, flags, bounds and replacements with a reproducible seed. Compare values, types, spans, metadata, warnings, exceptions and callback traces. Save minimized failures as deterministic fixtures.
- Run the official cases against the baseline VM as well as the default build when adding an optimization. For eligible generated cases, force the optimization and fail if it silently takes the baseline path. Check that ineligible inputs stay on the VM. Exercise cache eviction, `purge()`, concurrent use and callbacks that re-enter the module.
- Test the core independently with `cargo test`. Include malformed patterns, deep nesting, rollback of captures, zero-progress repeats and overlapping literal prefixes. Fuzz the parser and VM with bounded inputs. In an isolated wheel test, make calls to stdlib regex compilation and matching fail during representative package operations to detect accidental delegation.

### Architecture checks

Run these checks in CI as the relevant components land. They complement the official suite by checking which code executed and which state it could access.

| Boundary | Test | Failure condition |
| --- | --- | --- |
| Workspace | Run `cargo test -p recurs-core` without Python. Inspect the resolved core dependency graph with `cargo tree -p recurs-core`, including build dependencies. | Core requires Python, the binding crate, PyO3 or another regex engine. |
| Compiler | Feed analyzed fixtures directly to the emitter and check the resulting instructions and diagnostics. | Emission requires Python objects, an interpreter cache or a live matcher. |
| Cursor | Script the matches for `finditer(r"\|a", "a")` with a test matcher. Inspect each request and inject an error on a separate run. | The cursor skips the consuming alternative at offset zero, repeats an empty match or retries an error. |
| Matcher | Use one Rust contract suite for the VM and every eligible optimized matcher. Check all modes, windows, misses, empty-match restrictions, capture spans and `lastindex`. | Results differ, a forced route silently uses another implementation or an injected interrupt becomes a miss. |
| Bindings | Re-enter a cached pattern from a replacement callback, purge the cache and raise from the callback. | The outer cursor changes unexpectedly, a callback runs twice, a lock blocks re-entry or the original exception is lost. |

### Measure the whole Python call

Use `pytest-benchmark` or an equivalent repeatable harness. Compare host `re`, the baseline Rust VM and default Rust execution on the same machine. Validate outputs before timing. Report optimization counts separately with instrumentation disabled during timing.

| Dimension | Required cases |
| --- | --- |
| Setup | Cold compile, warm cache hit, precompiled pattern, cache churn beyond capacity |
| Inputs | 32 B, 4 KiB and 1 MiB subjects with ASCII, multibyte text and arbitrary bytes |
| Match density | Early hit, late hit, miss and many short matches |
| API cost | Search only, reading groups and spans, fully consumed iterators, substitution callbacks |
| Concurrency | One and multiple threads, shared and independent compiled patterns |

### Performance and memory budgets

The following budgets are proposed targets. Establish the first measurements in milestone 0.3. Freeze the fixtures, runner configuration and thresholds by the end of 0.9. Publish all results, including misses. Changes to the budgets require a documented rationale and a new comparison on the same fixtures.

Use a dedicated runner for each interpreter comparison. Run three independent rounds per implementation with warmup and identical inputs. For each implementation take the median of its three round medians, then divide the candidate time by the reference time. Record dispersion and rerun noisy comparisons before making a release decision.

| Decision | Proposed pass condition |
| --- | --- |
| Enable an optimization | Reduce median time by at least 10% against the unoptimized VM on its declared workload. No more than 5% slowdown against that VM on any 32 B control. Otherwise disable it or narrow its scope. |
| Release throughput | For each Python version, require a geometric mean of package / stdlib elapsed-time ratios at most 0.90 across the fixed large-input cases. No individual case may exceed 1.20. |
| Release latency | On each 32 B precompiled control, median package time must be at most 1.05 times stdlib time. Report cold compilation and cache churn separately. |
| Release memory | In fresh, matched processes, peak resident memory per fixed case must be at most 1.25 times the stdlib peak plus 8 MiB. Include a cache-churn run with 2,048 distinct short patterns. Require no outstanding buffer exports after all iterators and matches are released. |

The fixed cases use precompiled `BUG-[0-9]+` searches with a late hit or a miss, and fully consumed `[0-9]+` iteration over repeated log records. Run each on 1 MiB ASCII, multibyte text and raw bytes, with matching 32 B controls. Size text fixtures by UTF-8 length and record code-point counts. Check results before timing. Apply the release budgets to default wheels from 1.0.0 onward even if no optimization qualifies.

## 8. Versioned implementation roadmap

Each milestone uses a major and minor number. Its first release adds patch number zero. **Milestone 0.1 ships as `0.1.0`.** Patch releases such as `0.1.1` inherit their milestone's requirements and the [regression checks](#development-and-release-criteria). The 0.x releases are development previews and must disclose incomplete features and outstanding test failures.

| Milestone | First release | Scope | Exit condition |
| --- | --- | --- | --- |
| 0.1 | `0.1.0` | **Workspace, CI and CPython harness.** Set up the standalone Rust core, PyO3 bindings, maturin, five-version CI matrix, pinned official suites, adapter and dashboard. | Core tests and dependency checks pass without Python. Installed wheels import outside the checkout. Classify all host test IDs, verify package and subprocess failure detection, and publish separate suite and package baselines. |
| 0.2 | `0.2.0` | **[Parser and compiler](#phase-02-parser-and-compiler).** Compile text and bytes to an immutable Rust program. Surface compile diagnostics through the wheel. | Verify syntax, analysis and instruction targets independently. Bound the cost of counted repeats and pass the five assigned CPython tests on every pin. |
| 0.3 | `0.3.0` | **[Basic VM and literals](#phase-03-basic-vm-and-literals).** Implement the matcher contract, VM, interrupt adapter, subject readers and minimal pattern and match objects. | Literal searches, anchored matches and full matches pass on text and bytes. Inject an interrupt and verify propagation. Record initial timing and memory baselines. |
| 0.4 | `0.4.0` | **[Branches, repeats and captures](#phase-04-branches-repeats-and-captures).** Execute dot, classes, ordered alternation and greedy and lazy repeats. Restore captures on backtracking. | Pass the opening example, alternative retry, nested capture, unmatched group and zero-progress repeat fixtures. |
| 0.5 | `0.5.0` | **[Advanced syntax](#phase-05-advanced-syntax).** Implement nested assertions, backreferences, conditionals, atomic groups and possessive repeats. | Verify assertion commitment, outer rollback and atomic boundaries using the section 6 examples and targeted official tests. |
| 0.6 | `0.6.0` | **Unicode, bytes and locale.** Generate versioned tables. Borrow immutable text storage for matching and complete case handling, named escapes, bytes-like inputs and match-time locale behavior. | Reproduce the tables, pass the profile checks and verify lone surrogates, invalid UTF-8, buffer lifetime and locale changes. |
| 0.7 | `0.7.0` | **Iteration and splitting.** Share the cursor across `finditer`, `findall`, `split`, `Pattern.scanner` and `Scanner`. | Test the cursor with a scripted matcher. Check adjacent empty and consuming matches, captured delimiters, scanner actions, mutation and buffer release. |
| 0.8 | `0.8.0` | **Replacements.** Implement template parsing, `expand`, `sub`, `subn` and callable replacements. | Pass text and bytes cases for invalid templates on misses, deletion, callback order, deferred type errors, exceptions and re-entry. Pass `test_pickling` for compiled patterns so `spawn` can serialize the bound method. Then verify substitution in a supervised child process with `test_regression_gh94675`. |
| 0.9 | `0.9.0` | **API parity and robustness.** Finish exports, signatures, errors, warnings, debug formatting, object protocols, caching and the private `_compiler` interface. Fuzz the parser and VM and check memory and interrupts. | Pass `test_overlap_table` and `test_signedness` using Rust helpers. Resolve public API differences, remove placeholders and fix crashes and buffer leaks. Freeze benchmark fixtures and publish any remaining 1.0 blockers. |
| 1.0 | `1.0.0` | **Full compatibility and optimization.** Close all remaining test gaps. Register literal and prefix scans in the planner, enable only qualifying optimizations and publish results and limitations. | Pass the full official CPython `re` suite on 3.11–3.15 in both execution modes and meet every [release criterion](#7-verification-and-release-gates). |

Consider `findall_many` and `sub_many` only when profiling shows that crossing the Python boundary dominates the workload.

### Phase 0.2 (parser and compiler)

**Deliverable.** The standalone Rust core can compile a pattern without a subject or a matcher. The five official tests assigned to 0.2 all use invalid patterns. Require successful compilation in Rust as a separate release check so an implementation that rejects every pattern cannot pass.

The wheel routes `recurs.compile` through the same pipeline. It emits warnings and raises the appropriate Python exception on failure. After successful Rust compilation, the 0.2 wheel raises `UnsupportedFeature` until 0.3 introduces the Python `Pattern` object and literal execution. Keep matching, iteration and replacement explicitly unsupported. Never invoke stdlib `re` to validate a pattern.

#### Implementation order

Use the [proposed module boundaries](#5-proposed-repository-layout). Test each stage independently before connecting it to the next.

1. **Core interface (`lib.rs`, `profile.rs`).** Accept a `Profile`, requested flags and either borrowed code points (`&[u32]`) or bytes (`&[u8]`). Return ordered warnings alongside an owned, opaque `Program` or a typed error. Preserve warnings even when a later token fails. Keep syntax differences such as `\z` support and numeric limits in the profile.
2. **Syntax tree (`parser.rs`).** Tokenize in context for sets, escapes, comments and verbose scopes. Record half-open source spans in code points or bytes and effective flags on each node. Restore outer flags on group exit. Number captures at opening parentheses, record names and distinguish open, closed and unresolved references. Validate numeric conditionals after all groups are known. Bound nesting and test both sides of the limit.
3. **Analyzed tree (`analysis.rs`).** Compute width bounds, nullability and a guaranteed literal prefix bottom up. Add widths for sequences, take the smallest minimum and largest maximum across branches and multiply by repeat bounds with checked arithmetic. Distinguish unbounded repetition from arithmetic overflow. Assertions consume zero units in the enclosing pattern. Validate lookbehind against its body's width, including references to previously closed groups. Keep only prefixes shared by every branch and stop at uncertain or case-dependent input.
4. **Program (`compiler.rs`).** Lower the analyzed tree to the [VM instruction families](#backtracking-virtual-machine). Resolve branch, jump, repeat and assertion targets. Retain source spans, effective flags, capture metadata and repeat modes for later debugging. Store bounds and counter slots in the program, leaving live counters to the VM. Feed analyzed fixtures directly to the emitter and verify that every target is an instruction boundary and every slot is valid.
5. **Python diagnostics (bindings and `recurs.compile`).** Retain the original Python source object. Map syntax errors to `error` on 3.11–3.12 and `PatternError` with the `error` alias from 3.13. Preserve distinct flag, overflow and recursion errors. Compare [exception fields and warnings](#errors-and-warnings) against each host, including absent positions. A warning promoted to an exception must take precedence over a later syntax error.

Parse and lower branches, captures, assertions, backreferences, conditionals, atomic groups and greedy, lazy and possessive repeats now. Execution follows in 0.3–0.5. Defer Unicode name lookup and full character tables to 0.6 and exact `DEBUG` formatting to 0.9. Report valid constructs that need unavailable data as `UnsupportedFeature`.

#### Width limits

Check each repeat count against the profile's repeat limit during parsing. During analysis, keep exact finite bounds through `u64::MAX`. If checked addition or multiplication overflows, mark that bound as finite but too large to represent. Keep this state distinct from an unbounded maximum. A zero repeat count still gives width zero. Never wrap a bound, infer fixed width from two overflow markers or reject an ordinary pattern solely because its total width exceeds `u64`.

For lookbehind, check the minimum first. If it exceeds the profile's lookbehind limit (2³² − 1 on these pins), including a finite overflow, report `looks too much behind`. Otherwise require an equal, finite maximum or report `look-behind requires fixed-width pattern`. Both diagnostics omit the source position.

#### Standalone Rust fixtures

| Pattern or input | Required observation |
| --- | --- |
| Code points `[0x1F527, 0xD800]` and bytes `[0xFF, 0x00]` | Both compile to two literal units with source span `[0, 2)`. Preserve the lone surrogate, non-UTF-8 byte and NUL. |
| `ab\|c+` | The root alternation has two branches in source order. The repeat applies only to `c` and spans `[3, 5)`. |
| `(?P<key>BUG\|BUS)-([0-9]{2,4})` | Capture 1 is named `key`, capture 2 is unnamed. Width is 6–8, the pattern cannot match empty input and the common prefix is `BU`. Both branches rejoin before the hyphen. |
| `(?x:[ a]\#(?-x: ))z` and `(?i:a)b` | Keep the space inside the set, escaped hash and literal space in the inner scope. Only `a` is case insensitive in the second pattern. Its exact prefix is empty. |
| `a(?i)b`, text with `LOCALE`, bytes with `UNICODE` | Misplaced global flags give a syntax error at position 1. Return a typed flag conflict for each incompatible source and flag combination. |
| `(?:ab\|)*` and `a{0}b` | The first has minimum zero, unbounded maximum and no required prefix. The second has width one and cannot match empty input. |
| `(?P<id>ab)(?<=\1)c` and `(?<=a\|bc)c` | Emit a two-unit lookbehind and total width three for the first. Reject unequal branch widths in the second. Reject references to groups defined inside the same lookbehind. |
| `(?(1)a\|b)(c)` and `\1(c)` | Resolve the forward numeric condition to capture 1. Reject the forward backreference at position 1. |
| `(?>a\|ab)c`, `a+?` and `a++` | Preserve branch order, atomic boundaries and distinct lazy and possessive control flow. |
| `a{2}` and `a{4294967294}` | Same instruction count and counter slots. Neither instruction storage nor prefix materialization may scale with the repeat count. Return a repeat-count overflow diagnostic for `a{4294967295}`. |
| `(?:a{65536}){65536}` | Represent width 2³² without wrapping. Inside `(?<=…)` report `looks too much behind` with no source position. |
| `((a{4194304}){4194304}){4194304}` | Compile successfully with both bounds marked as finite overflow (2⁶⁶). Inside `(?<=…)` report `looks too much behind`. |
| `[a&&b]` | Return a program and one set intersection warning at position 2. |

#### Wheel checks and release evidence

The [suite runner](tests/cpython/run_suite.py) runs the [compiler fixture](tests/cpython/compile_checks.py) on each [pinned interpreter](tests/cpython/versions.toml) with stdlib `re`, then against the installed 0.2 wheel. The trailing `(` in `\z(` lets us verify that 3.14 and later accept the anchor and continue parsing. For valid patterns, the host returns a pattern and the preview wheel raises `UnsupportedFeature` after delivering any warnings.

The fixture covers code point and byte positions, multiline errors, flag conflicts, repeat overflow, lookbehind diagnostics without source positions and the 2⁶⁶ width case. It checks warning location and promotion to an exception for both `[a&&b]` and `[a&&b](`.

Before tagging `0.2.0`, run the [build and test procedure](CONTRIBUTING.md#build-and-test) with the candidate wheel. Require all of the following.

- Pass the standalone fixtures under `cargo test --locked -p recurs-core` and retain the [dependency checks](#architecture-checks).
- In every full suite report, require a package pass for each [0.2 target](tests/cpython/coverage.toml) under `ReTests` — `test_character_set_errors`, `test_error`, `test_misc_errors`, `test_multiple_repeat` and `test_nothing_to_repeat`. The [reporter](tests/cpython/report.py) enforces these passes independently of the regression comparison.
- Compare against the latest qualifying 0.1.x release under the [regression rules](#development-and-release-criteria). Record verified gains in [the reviewed baseline](tests/cpython/baseline.json). Publish all five reports and disclose remaining unsupported operations in the preview README.

### Phase 0.3 (basic VM and literals)

**Deliverable.** Run one search, prefix match or full match through the Rust VM on `str` and `bytes`. For example, `compile("BUG").search("🔧 BUG")` returns a match spanning `(2, 5)`. The same pattern and subject give `None` for `match` and `fullmatch`. Calling either method with `pos=2` succeeds.

#### Execution boundary

Compile every pattern the 0.2 compiler accepts. Deliver its warnings and errors in the same order. On success, return a Python `Pattern` holding the immutable `Program`, even when execution needs a later milestone. Keep the source object, effective flags, capture count and name mapping available through `pattern`, `flags`, `groups` and `groupindex`. Recompiling a package pattern with zero flags returns it by identity. Extra flags raise `ValueError`.

Decide whether the VM supports the entire program before trying a candidate. Execute empty sequences, exact literals (including escapes), noncapturing sequences, start and end anchors and `Accept`. Honor scoped `MULTILINE` on anchors and the compiler's handling of `VERBOSE`. Reject instructions that require case folding, classes, dot, word boundaries, captures, branching, repeats or advanced syntax with a typed execution error. The wheel maps it to `UnsupportedFeature`, even on a subject too short to match or when an earlier literal would fail. For example, `compile("x[ab]").search("")` must raise. Keep iteration, splitting and substitution explicitly unsupported.

#### Implementation order

1. **Subject readers and requests.** Borrow bytes or Python code points for one call. Keep byte patterns distinct from ASCII text even if both use byte storage. Preserve lone surrogates and NUL. Convert each bound using Python's index protocol before inspecting the subject. Raise `OverflowError` if either value falls outside the `Py_ssize_t` range. Then reject mixed pattern and subject kinds with `TypeError`. Pass the signed bounds to [`SearchWindow::new`](crates/core/src/window.rs) to clip each independently to `[0, subject_len]`. Keep offsets in `usize` throughout the core. Carry the original window separately from the next candidate and forbidden empty offset in the [matcher request](#search-contract-and-extension-points).
2. **Baseline VM.** Interpret the emitted instructions iteratively with a program counter and a subject offset. Reset both for each candidate. Search tries overlapping starts while the program's minimum width still fits before or at `endpos`. A zero-width pattern can start at `endpos`. If the program's first instruction is `\A`, or `^` without `MULTILINE`, search tries only its first candidate, because these anchors can match only at offset 0. Check the anchor's own scoped flags. A program that begins with a branch or repeat gets no early stop. Prefix and full match try only `pos` and return `MatchError::InvalidWindow` if `next` differs from `pos`. At `Accept`, enforce the full-match end and empty-result restriction. A rejected empty result in search allows the next start. Keep scratch state private to the operation. Defer choice stacks and capture rollback to 0.4 and optimized scans to 1.0.
3. **Interrupts.** Poll `InterruptCheck` at a bounded work interval across candidate changes and within long instruction sequences. Count failed comparisons as work. On interruption stop immediately and return `MatchError::Interrupted`. The PyO3 adapter saves the exception from the interpreter's signal check and re-raises that same exception. Propagate allocation failures as `MemoryError`. Never retry either failure.
4. **Python operations.** Route module and compiled `search`, `match` and `fullmatch` through the same core operation. Add `prefixmatch` on both surfaces on 3.15. A miss returns `None`. A hit returns a `Match` holding `re`, `string`, `pos`, `endpos` and an owned group-zero span. Support `group`, `start`, `end` and `span` with omitted group or group zero. Reject missing groups with `IndexError`. Both `lastindex` and `lastgroup` are `None`. No borrowed view escapes the call.

#### Acceptance cases

Use the same expected spans in core tests and the [isolated Python fixture](tests/cpython/literal_checks.py). Exercise text and bytes, including invalid UTF-8 bytes and supplementary code points.

| Case | Required observation |
| --- | --- |
| Search for `aab` in `aaab` | Retry at offset 1 after the partial match fails. Return `(1, 4)`. Prefix and full match miss. |
| Match `ab` in `xaby` with bounds `(1, 3)` | All three modes give `(1, 3)`. Shortening the window to `(1, 2)` makes all three miss. |
| Either bound outside `[-sys.maxsize - 1, sys.maxsize]` | All compiled matching methods raise `OverflowError` for text and bytes, even when the subject has the wrong kind. The two representable extremes clip to zero and the subject length. |
| Search across 2³¹ and 2³² on a 64-bit target | For each boundary `n`, use a logical length of `n + 1` and start at `n - 1`. The [Rust window tests](crates/core/src/window.rs) require all three starts through `n + 1` without allocating the subject. The [synthetic reader test](crates/core/src/tests.rs) verifies that `$` returns the span `(n + 1, n + 1)`. |
| Empty pattern on `abc` with bounds `(2, 1)` | Prefix match returns `(2, 2)` and keeps both bounds. Search and full match miss. Clipping `(9, 9)` gives `(3, 3)` in all modes. |
| Search for an empty pattern on `abc` starting at 1 with an empty result forbidden at 1 | The core returns `(2, 2)`. Forbidding the only candidate at the end of the subject exhausts search. |
| Start anchors at offset 2 in `a\nb` | `\Ab` and `^b` miss. `(?m:^b)` can see the preceding newline and succeeds. |
| Search for `\Ay` and `^y` in a long run of `x` | Both miss after one candidate. Count candidates in the core test. `(?m:^y)` still tries later starts and finds `y` after a newline. |
| End anchors on `ab\nx` with bounds `(1, 3)` | `b$` matches before the final visible newline but fails full match. `b\Z` misses until `endpos=2`. On 3.14 and later, `b\z` also misses before the newline and succeeds at `endpos=2`. |
| Interrupt a long miss and a long single-candidate match | Force a later poll to fail in each Rust test. Confirm no further polls, no partial record and successful reuse of the same program. In a supervised Python child, raise a distinctive exception from a signal handler during matching and verify its identity and normal child completion. |

#### Release checks and measurements

The [suite runner](tests/cpython/run_suite.py) runs compiler and literal fixtures on the host and installed wheel outside the checkout, then checks [signal propagation](tests/cpython/interrupt_check.py) in a supervised child. The [reporter](tests/cpython/report.py) requires all five 0.2 targets and these four [0.3 targets](tests/cpython/coverage.toml) on every pin. A missing, skipped, unsupported or failing target blocks release.

| Official case under `ReTests` | What it verifies |
| --- | --- |
| `test_compile` | Pattern type, recompilation identity and invalid input |
| `test_large_search` | Zero-width `$` at the subject end. The default upstream memory decorator uses 5,147 characters on all five pins, so this run cannot detect 32-bit truncation. Record the actual input size for large-memory runs. |
| `test_sre_character_literals` | Text literals, escaped code points and invalid escape diagnostics |
| `test_sre_byte_literals` | Raw bytes, octal and hexadecimal escapes and invalid escape diagnostics |

Keep running the complete suite under the [regression rules](#development-and-release-criteria) against the latest qualifying 0.2.x release. Two tests cover more than their names suggest. `test_search_coverage` needs `\s` and a capturing group in 0.4. The timed `test_search_anchor_at_beginning` also exercises splitting, iteration and substitution through 0.8. It allows 0.1 seconds for ten operations on 10 million characters, so it depends on the early stop for start anchors in the baseline VM. Both remain package tests. Publish all five reports and record verified gains in the reviewed baseline.

See the [recorded baseline](benchmarks/README.md). For the first [performance measurements](#performance-and-memory-budgets), use precompiled `BUG-` on 32 B, 4 KiB and 1 MiB ASCII, multibyte text and raw bytes. Put the literal at the end or omit it. Verify spans before timing. Compare stdlib and the VM in fresh processes, including Python conversion and match construction. Report three round medians, dispersion, peak resident memory, input sizes, interpreter, platform, build and reproduction command. Default execution uses the VM in 0.3. Record these measurements as a baseline and retain the 1.0 workloads and thresholds for release qualification.

### Phase 0.4 (branches, repeats and captures)

**Deliverable.** Run the [opening example](#1-what-callers-can-expect) through the standalone Rust VM and the installed wheel. Searching for `BUG-[0-9]+` in `🔧 BUG-42` returns `BUG-42` at `(2, 8)`. Support the same instructions in search, prefix and full matches, including `prefixmatch` on Python 3.15. Keep offsets in code points for text and bytes for binary subjects.

#### Execution boundary

- Execute explicit sets, inclusive ranges, negated sets and dot on all subject units. Dot excludes only LF unless its own scope enables `DOTALL`. Combine set members before applying outer negation.
- Support `\d`, `\s`, `\w` and their complements inside and outside sets for ordinary bytes and ASCII-mode text. For default Unicode categories, cover ASCII input, including the additional whitespace characters U+001C–U+001F. If a default category needs to classify a non-ASCII code point, propagate `MatchError::Unsupported` as `UnsupportedFeature` until 0.6 supplies versioned tables. Explicit ranges such as `[0-9]` never need those tables.
- Extend the [0.3 execution check](#phase-03-basic-vm-and-literals) to admit ordered branches, captures and greedy and lazy repeats. Check the whole program before matching. Even an unreachable assertion, backreference, conditional, atomic group or possessive repeat requires 0.5. Leave case folding, word boundaries and locale-dependent matching to 0.6. Keep iteration, splitting and replacement on their existing milestones.

#### Implementation order

1. **Choice stack.** Give the [VM](crates/core/src/vm.rs) an instruction pointer. At `Split`, save the target, subject offset and undo log position, then take the fall-through branch. Follow `Jump` to the join. On a mismatch, restore and resume the most recent choice. Treat a premature full match or a forbidden empty result at `Accept` as a mismatch. Only search may advance to a new start, and only after exhausting and clearing this candidate's state.
2. **Capture log.** Give each group an opening offset and an optional completed span. Log overwritten values, including the previous `lastindex` on `Close`. Undo writes in reverse order. A later iteration that skips a group leaves its previous successful capture intact. Return an owned `MatchRecord` containing group zero, all optional spans in group order and the last group closed. Keep the [compiled program](crates/core/src/compiler.rs) immutable.
3. **Repeat state.** On fresh entry initialize the slot for `Repeat`. On `Next` count a completed body and return to the repeat decision. Enforce the minimum before offering an exit and the maximum before entering the body. When both are legal, prefer the body for greedy repeats and the exit for lazy repeats. Save the other choice. Restore counts and iteration start offsets with the same checkpoints as captures, including when an outer loop reuses an inner slot.
4. **Empty iterations.** Allow every mandatory iteration. Once the minimum is met, prevent a second consecutive optional iteration at the same offset after an empty one. Scope this guard to the active repeat and restore it on backtracking. Keep choices inside the empty iteration available so a later failure can select a consuming branch.
5. **Python match access.** Resolve names through the pattern and numbers through the index protocol. Support `m[key]`, multi-argument `group`, `groups`, `groupdict`, `start`, `end`, `span` and `regs`. Include group zero in `regs`. Derive `lastgroup` from `lastindex`. Apply supplied defaults only to absent groups. Slice the original subject at access time, preserving byte offsets and releasing the buffer after each read.

#### Acceptance cases

Run `python -I tests/cpython/capture_checks.py host` on each [pin](tests/cpython/versions.toml). The [fixture](tests/cpython/capture_checks.py) checks spans as well as values so it can distinguish identical captures from different iterations. Mirror these cases in the standalone Rust tests.

| Case | Expected result |
| --- | --- |
| `(a\|ab)` on `xab!` within `[1, 3)` | Search and prefix capture `a`. Full match retries at 1 and captures `ab`. All spans are absolute. |
| Search for `(a)c\|b` in `ab` | Return `(1, 2)` with group 1 absent and no last group. |
| `(?P<outer>(a)(b))(?P<tail>c)?` on `ab` | Group 1 closes last. Group 4 has span `(-1, -1)`. An empty participating group instead has equal, nonnegative offsets. |
| Full match `(?P<keep>a)(?P<drop>b)?b` on `ab` | Giving back the optional `b` restores `lastindex=1` and `lastgroup="keep"`. |
| Full match `(a(b)?)+b` on `abab` | Group 1 spans `(2, 3)`. Group 2 recovers its earlier span `(1, 2)` after the suffix forces a retry. |
| Full match `(\|a)*` and `(\|a)*?` on `a` | Both consume the subject. The greedy repeat captures the final empty string at 1. The lazy repeat retains `a` at `(0, 1)`. |
| Core search for `(\|a)` in `a` with `forbidden_empty=Some(0)` | Retry the consuming alternative at 0. Both group zero and group 1 span `0..1`. |

Exercise the stack with 50,000 captured iterations and check counts of 65,535 and 65,536. Use checked arithmetic and fallible growth. Allocate for work performed, never for a declared maximum such as `a{0,4294967294}` on empty input. Count class scans, retries and undo operations toward the interrupt interval. Inject an interrupt during backtracking and a growth failure with choices pending. Both must abort immediately, leave the program reusable and reach Python as the original exception or `MemoryError`. Run potentially unbounded cases in a child with a timeout.

#### Release checks

[CI](.github/workflows/ci.yml) runs the capture fixture against both host and candidate in the [suite runner](tests/cpython/run_suite.py) and against each [platform wheel](cibuildwheel.toml). The [literal fixture](tests/cpython/literal_checks.py) and capture checks retain rejection tests for later syntax, including when the first branch matches or the subject is too short.

The [reporter](tests/cpython/report.py) and its [self-tests](tests/cpython/test_harness.py) require the nine earlier cases plus the [0.4 targets](tests/cpython/coverage.toml) in the reviewed inventory for each pin. The 0.4 targets add 31 required cases on 3.11, 32 on 3.12–3.14 and 33 on 3.15. Upstream adds `test_character_set_none` in 3.12 and `test_prefixmatch_getitem` in 3.15. A missing, skipped, unsupported or failing required ID blocks release. Check IDs against the inventory independently of what the candidate collects.

Keep the full upstream cases intact. `test_re_fullmatch` and both `REPEAT_ONE` mark regressions exercise assertions in 0.5. The fixture already checks the retries that work without assertions. `test_symbolic_groups` needs both conditional execution and Unicode identifiers in 0.6. Run every suite under the [regression rules](#development-and-release-criteria) against the latest qualifying 0.3.x release. Record verified gains in the [baseline](tests/cpython/baseline.json) and publish all five reports.

### Phase 0.5 (advanced syntax)

**Deliverable.** Execute the [compiler’s existing instructions](crates/core/src/compiler.rs) for lookahead, fixed-width lookbehind, backreferences, conditionals, atomic groups and possessive repeats. Support search, prefix and full matches in the standalone Rust VM and installed wheel for both text and bytes, including `prefixmatch` on 3.15.

#### Execution boundary

Extend `Instruction::supported` in the [VM](crates/core/src/vm.rs) to cover these operations. Keep checking the whole program before matching. Case-insensitive references such as `(a)(?i:\1)`, word boundaries and locale-dependent operations still require 0.6, even inside an unused branch. Preserve the [0.4 category rules](#phase-04-branches-repeats-and-captures). A classification error inside a negative assertion must propagate to the caller. Iteration, splitting and replacement keep their own milestones.

#### Implementation order

1. **Capture reads.** Resolve numbered and named references through the same completed span. `Atom::Ref` fails for an absent group and succeeds without advancing for an empty one. Check remaining input against `endpos` and compare subject units directly. Advance only on complete equality. `Test` takes the yes branch for any participating group, including an empty one. Otherwise jump to the no branch, which can be empty. Never save the unselected branch as a retry. Re-evaluate participation on re-entry.
2. **Local rollback.** Save the outer cursor, choice depth and undo checkpoint on a VM frame. In 0.4, `State::record` skips logging when the choice stack is empty. Log changes whenever a frame can restore them, even with no pending alternative. Retry only choices above the innermost frame’s saved depth. On exhaustion, resolve that frame before touching older choices. Committing discards local choices while preserving the undo entries needed by outer frames and alternatives.
3. **Assertions.** Follow the [assertion rules](#nested-assertions-and-rollback) at `Assert` and `EndAssert`. Start lookbehind with checked subtraction from the current position, including before `pos`. Insufficient history fails the inner match. Keep the original `endpos` visible to nested lookahead. Restore the cursor and repeat state on either outcome. Only positive success retains captures and last-group metadata. Apply `fullmatch` and `forbidden_empty` only at the outer `Accept`.
4. **Atomic groups.** At `EnterAtomic`, save the choice boundary. Permit retries inside the group until `LeaveAtomic`, then commit the consumed interval and captures. A later mismatch may still retry an enclosing branch or repeat. Restore entry state when the group exhausts its choices.
5. **Possessive repeats.** Try each body greedily, allowing retries within the current attempt. At `Next`, commit that iteration even if the minimum has yet to be reached. On a failed attempt, undo its partial consumption and writes. Exit if the minimum is satisfied, otherwise fail the repeat. Respect the maximum and the [0.4 empty-iteration guard](#phase-04-branches-repeats-and-captures). Keep the last completed captures when a final attempt fails.

**Conditions on open groups.** A repeated group can test itself. Its previous closing offset must reach the new opening offset. In `(?:((?(1)a|b))x)+`, the intervening `x` makes the condition false again. A failed lazy exit can leave an enclosing close visible to a condition when a higher-numbered capture already participated. Track that visibility separately from completed spans and `lastindex`. The [advanced fixture](tests/cpython/advanced_checks.py) checks both cases.

**Known gap.** Results can differ from CPython when a condition tests a group that is still open and backtracking has abandoned an earlier close of that group. The VM reproduces the visible close for lazy repeats but not for every other retry, including ordered alternatives. For example, full match `((a|a(?(1)a|b)))` succeeds on `aa` and fails on `ab` in all five pinned hosts, while recurs does the opposite. Conditions on groups that have already closed are unaffected. The fixture does not cover this gap.

**CPython 3.11 exception.** Use the corrected possessive capture behavior on every profile. CPython 3.11 lacks the [gh-101955](https://github.com/python/cpython/issues/101955) fix. When a later possessive iteration skips a group captured earlier, 3.11.14 can report a wrong span, accept a wrong match or raise `SystemError`. For example, `((x)|y|z)*+` on `xyz` raises there and returns the groups `('z', 'x')` on the other pins. This is a deliberate exception to [host-defined behavior](#proposed-support-matrix). The 3.11 suite has no upstream test for it, so the fixture records the 3.11 host results separately and requires the corrected results from the wheel.

#### Acceptance cases

Run `python -I tests/cpython/advanced_checks.py host` on each [pin](tests/cpython/versions.toml). The [fixture](tests/cpython/advanced_checks.py) checks absolute spans, participation, last-group metadata and diagnostics. Mirror the cases in Rust and include the core-only empty-match guard below.

| Case | Expected result |
| --- | --- |
| Search `(?<=(?P<left>.))a(?=!)` in `🔧a!` from 1 | Group zero spans `(1, 2)` and `left` spans `(0, 1)`. Setting `endpos=2` hides the exclamation mark and prevents the match. |
| Full match `(?=(a\|ab))\1` on `ab` | The assertion commits to `a`. Full match fails. Reversing the alternatives captures `ab` and succeeds. |
| Full match `(?!(?=(a))b)(?(1)b\|a)` on `a` | Failure at `b` makes the negative assertion succeed. Group 1 is absent, so the conditional takes the second branch. |
| Full match `(?:(?=(a))a)+a` on `aa` | Giving back an iteration restores group 1 to `(0, 1)`. |
| Full match `(a)?(?(1)b\|a)` on `a` | Giving back the optional capture changes the condition. Group 1 is absent and `lastindex` is `None`. |
| Full match `(?>a\|ab)c` and `(?>(a\|ab)c)` on `abc` | The first fails. The second retries inside the group and captures `ab`. |
| Full match `(aa\|a){2}+` and `(?>(aa\|a){2})` on `aa` | The possessive repeat commits to `aa` and cannot meet its minimum. The ordinary repeat inside the atomic group can retry and capture the second `a` at `(1, 2)`. |
| Full match `(?:(a)\|(b)){2}+` on `ab` | The second iteration skips group 1, which keeps `(0, 1)`. The 3.11 host reports `(1, 1)`. |
| Full match `(?:(a)\|b)*+\1` on `ab` | Group 1 keeps `a`, so the reference fails at the end. The 3.11 host matches. |
| Core search for `(?=a)\|a` on `a` with `forbidden_empty=Some(0)` | Reject the empty result at the outer accept and retry the consuming branch at 0. |

Exercise nested frames up to the parser limit without native recursion. Check the pinned large lookbehind case at width `2**21` and avoid allocating scratch space proportional to the declared width on short input. Poll for interrupts during long reference comparisons, retries and undo. Inject interruption and frame allocation failure with outer choices pending. Both must abort the request immediately, preserve the Python exception or raise `MemoryError`, and leave the program reusable.

#### Release checks

[CI](.github/workflows/ci.yml) runs the advanced fixture against both host and wheel on every pin through the [suite runner](tests/cpython/run_suite.py). The [platform wheel checks](cibuildwheel.toml) run it on each installed wheel. The [literal](tests/cpython/literal_checks.py) and [capture](tests/cpython/capture_checks.py) fixtures check that an unused branch containing new syntax can execute while later features still raise `UnsupportedFeature`.

The [reporter](tests/cpython/report.py) and [harness tests](tests/cpython/test_harness.py) require every [0.5 target](tests/cpython/coverage.toml) present in the reviewed inventory, alongside all earlier requirements. Reject missing, skipped, unsupported or failing required IDs.

| CPython | Through 0.4 | Assigned to 0.5 | Required through 0.5 |
| --- | ---: | ---: | ---: |
| 3.11 | 40 | 19 | 59 |
| 3.12–3.14 | 41 | 21 | 62 |
| 3.15 | 42 | 21 | 63 |

Three assigned compiler tests already pass on each pin. The 3.12 suite adds `test_fail` and `test_bug_gh101955`. The atomic and possessive regression runs as `test_bug_gh106052` through 3.12 and `test_bug_gh100061` thereafter.

Keep upstream cases intact. The fixture covers invalid numeric conditions and group overflow now. The complete `test_re_groupref_exists_errors` needs Unicode identifier and digit handling in 0.6. The mixed `test_re_groupref_overflow` also checks replacement templates in 0.8. Compare all five suites with the latest qualifying 0.4.x release under the [regression rules](#development-and-release-criteria), publish the reports and record verified gains in the [baseline](tests/cpython/baseline.json).
