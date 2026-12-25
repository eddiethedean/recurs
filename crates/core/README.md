# recurs-core 0.5.0

Compile Python regular expressions in Rust and inspect their structure without running a Python interpreter. The matcher uses `memchr` for literal scans. Choose a CPython profile from 3.11 through 3.15 to select the syntax rules.

**Matcher preview.** Version 0.5 adds nested lookaround, case-sensitive backreferences, conditionals, atomic groups and possessive repeats. Lookbehind requires a fixed width. Unsupported operations such as case folding and word boundaries return `MatchError::Unsupported` before scanning. Default text categories such as `\w` also return that error when they need to classify a non-ASCII character. Explicit ranges work on all code points.

## Install

```sh
cargo add recurs-core@0.5.0
```

## Search a byte subject

```rust
use recurs_core::{compile, InterruptCheck, MatchMode, Profile, Request, SearchWindow, Source};

struct Run;
impl InterruptCheck for Run {
    fn interrupted(&mut self) -> bool { false }
}

fn main() {
    let profile = Profile::for_python(3, 14).unwrap();
    let program = compile(profile, Source::Bytes(br"(?<=BUG-)([0-9]++)-\1"), 0).result.unwrap();
    let input = b"X BUG-42-42";
    let request = Request {
        subject: &Source::Bytes(input),
        window: SearchWindow::new(input.len(), 0, isize::MAX),
        next: 0,
        mode: MatchMode::Search,
        forbidden_empty: None,
    };
    let found = program.find(request, &mut Run).unwrap().unwrap();
    assert_eq!(found.span, 6..11);
    assert_eq!(found.groups, [Some(6..8)]);
    assert_eq!(found.lastindex, Some(1));
}
```

Use `MatchMode::Prefix` or `MatchMode::Full` to start only at the window's lower bound. Both modes require `next == window.pos` and return `MatchError::InvalidWindow` otherwise. The VM polls for interruptions during scanning, matching and backtracking. An interrupted operation returns `MatchError::Interrupted`. Scratch allocation failure returns `MatchError::Memory`. The program remains reusable.

For small capture patterns the VM can reuse temporary buffers on the calling thread. It keeps at most 64 KiB of vector capacity after a normal return. Nested searches use independent buffers, and each result owns its spans. The compiler can also select a one-pass path for anchored matches with unambiguous capture boundaries. Short one-byte searches for a literal with an optional terminal run can skip VM setup.

`MatchRecord.span` holds group zero, `groups[i - 1]` holds the optional span of capture `i`, and `lastindex` identifies the last group closed. Ambiguous nested repeats can take exponential time. Use the interrupt callback to enforce a work budget.

## Inspect a byte pattern

The alternatives `BUG` and `BUS` share the prefix `BU`. The digit count sets the range of possible match lengths.

```rust
use recurs_core::{compile, Bound, Profile, Source};

fn main() {
    let profile = Profile::for_python(3, 14).unwrap();
    let pattern = Source::Bytes(b"(?P<kind>BUG|BUS)-[0-9]{2,4}");
    let output = compile(profile, pattern, 0);
    assert!(output.warnings.is_empty());

    let program = output.result.unwrap();
    assert_eq!(program.groups(), 1);
    assert_eq!(program.group_names()["kind"], 1);
    assert_eq!(program.prefix(), &[u32::from(b'B'), u32::from(b'U')]);
    assert_eq!(program.width().min, Bound::Exact(6));
    assert_eq!(program.width().max, Bound::Exact(8));
    assert!(!program.width().nullable());
}
```

The final argument to `compile` is a bitmask of Python regex flags. Pass `0` for the defaults. Counted repeats use counters, so increasing a repeat bound does not duplicate the repeated instructions.

## Diagnose a text pattern

Pass Python code points as `u32` values. Positions count code points for text and bytes for byte patterns. The emoji below occupies one position.

```rust
use recurs_core::{compile, ErrorKind, Profile, Source};

fn main() {
    let profile = Profile::for_python(3, 14).unwrap();
    let units: Vec<u32> = "🔧[".chars().map(u32::from).collect();
    let output = compile(profile, Source::Text(&units), 0);
    let error = output.result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Syntax);
    assert_eq!(error.position, Some(1));
    assert_eq!(error.message, "unterminated character set");
}
```

Read `output.warnings` even when compilation fails. Warnings retain their source order. Some errors, including variable-width lookbehind, have no source position.

## Limits

- Width bounds distinguish an exact `u64`, finite overflow and unbounded repetition. Prefix hints include at most 128 units and may be empty.
- The parser accepts up to 96 nested groups. `compile` uses a 4,300-digit decimal conversion limit. Use `compile_with_digit_limit` to change it or pass `0` to disable that limit.
- Unicode named escapes and group identifiers beyond Latin-1 require future Unicode tables. Exact Python `DEBUG` output is pending.

The crate was called `rust-re-core` in 0.1.0. Use `recurs_core` in Rust imports.

[API documentation](https://docs.rs/recurs-core/0.5.0/recurs_core/) · [Compatibility results](https://github.com/eddiethedean/recurs/blob/v0.5.0/CONTRIBUTING.md#compatibility-baseline) · [MIT license](https://github.com/eddiethedean/recurs/blob/v0.5.0/LICENSE)
