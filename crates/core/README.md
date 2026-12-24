# recurs-core 0.2.0

Compile Python regular expressions in Rust and inspect their structure without running a Python interpreter. The crate has zero external dependencies. Choose a CPython profile from 3.11 through 3.15 to select the syntax rules.

**Compiler preview.** This release produces immutable programs and diagnostics. It does not execute matches.

## Install

```sh
cargo add recurs-core@0.2.0
```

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

[API documentation](https://docs.rs/recurs-core/0.2.0/recurs_core/) · [Compatibility results](https://github.com/eddiethedean/recurs/blob/v0.2.0/CONTRIBUTING.md#compatibility-baseline) · [MIT license](https://github.com/eddiethedean/recurs/blob/v0.2.0/LICENSE)
