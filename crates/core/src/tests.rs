use super::*;
use parser::{Kind, Mode};
use Bound::*;

fn profile() -> Profile {
    Profile::for_python(3, 14).unwrap()
}
fn text(s: &str) -> Compilation {
    let units: Vec<_> = s.chars().map(u32::from).collect();
    compile(profile(), Source::Text(&units), 0)
}
fn ok(s: &str) -> Program {
    text(s).result.unwrap()
}
fn err(s: &str) -> CompileError {
    text(s).result.unwrap_err()
}

#[test]
fn literal_units_and_positions() {
    for src in [Source::Text(&[0x1f527, 0xd800]), Source::Bytes(&[255, 0])] {
        let tree = parser::parse(profile(), src, 0, 4300, &mut vec![]).unwrap();
        assert_eq!(tree.root.span, 0..2);
        let p = compile(profile(), src, 0).result.unwrap();
        assert_eq!(
            p.width(),
            Width {
                min: Exact(2),
                max: Exact(2)
            }
        );
        assert_eq!(
            p.prefix(),
            if p.is_bytes() {
                [255, 0]
            } else {
                [0x1f527, 0xd800]
            }
        );
    }
    assert_eq!(err("🔧[").position, Some(1));
    assert_eq!(
        compile(profile(), Source::Text(&[0x110000]), 0)
            .result
            .unwrap_err()
            .kind,
        ErrorKind::InvalidCodePoint
    );
}

#[test]
fn alternate_and_repeat_precedence() {
    let tree = parser::parse(profile(), Source::Bytes(b"ab|c+"), 0, 4300, &mut vec![]).unwrap();
    let Kind::Alt(branches) = tree.root.kind else {
        panic!()
    };
    assert_eq!(branches.len(), 2);
    assert_eq!(branches[0].span, 0..2);
    assert_eq!(branches[1].span, 3..5);
    assert!(
        matches!(&branches[1].kind,Kind::Repeat{min:1,max:None,mode:Mode::Greedy,body} if body.span==(3..4))
    );
}

#[test]
fn groups_and_width() {
    let p = ok(r"(?P<key>BUG|BUS)-([0-9]{2,4})");
    assert_eq!(p.groups(), 2);
    assert_eq!(p.group_names()["key"], 1);
    assert_eq!(p.prefix(), [66, 85]);
    assert_eq!(
        p.width(),
        Width {
            min: Exact(6),
            max: Exact(8)
        }
    );
    assert!(!p.width().nullable());
    assert_eq!(ok(r"(?P<x>a)(?P=x)").width().min, Exact(2));
    assert_eq!(err("(?P<x>a)(?P<x>b)").position, Some(12));
}

#[test]
fn flags_and_escapes() {
    assert_eq!(ok(r"(?x:[ a]\#(?-x: ))z").width().min, Exact(4));
    assert!(ok("(?i:a)b").prefix().is_empty());
    assert_eq!(ok("(?i:a)b").flags(), 32);
    assert_eq!(ok("(?x) a #comment\n b").prefix(), [97, 98]);
    assert_eq!(ok(r"\x41\u0042\U00000043\104").prefix(), [65, 66, 67, 68]);
    assert_eq!(err("a(?i)b").position, Some(1));
    for (src, f) in [(Source::Bytes(b"a"), 32), (Source::Text(&[97]), 4)] {
        assert_eq!(
            compile(profile(), src, f).result.unwrap_err().kind,
            ErrorKind::Flags
        );
    }
    assert_eq!(err(r"\N{SPACE}").kind, ErrorKind::Unsupported);
}

#[test]
fn versions() {
    for minor in 11..=15 {
        let profile = Profile::for_python(3, minor).unwrap();
        assert_eq!(
            compile(profile, Source::Bytes(br"\z"), 0).result.is_ok(),
            minor >= 14
        );
        let named = compile(profile, Source::Bytes(b"(?P<\xf1>x)"), 0);
        assert_eq!(named.result.is_ok(), minor == 11);
        assert_eq!(named.warnings.len(), usize::from(minor == 11));
    }
}

#[test]
fn nullable_and_prefixes() {
    let p = ok("(?:ab|)*");
    assert!(p.width().nullable());
    assert_eq!(p.width().max, Unbounded);
    assert!(p.prefix().is_empty());
    let p = ok("a{0}b");
    assert_eq!(
        p.width(),
        Width {
            min: Exact(1),
            max: Exact(1)
        }
    );
    assert_eq!(p.prefix(), [98]);
    assert_eq!(ok("(?:ab|ac)z").prefix(), [97]);
    assert_eq!(ok("abc(?i:d)e").prefix(), [97, 98, 99]);
    assert_eq!(ok("(?=x)*").width().max, Exact(0));
}

#[test]
fn lookbehind_and_references() {
    assert_eq!(
        ok(r"(?P<id>ab)(?<=\1)c").width(),
        Width {
            min: Exact(3),
            max: Exact(3)
        }
    );
    assert_eq!(
        err("(?<=a|bc)c").message,
        "look-behind requires fixed-width pattern"
    );
    assert_eq!(err(r"(?<=(a)\1)b").position, Some(9));
    assert_eq!(err(r"(a\1)").position, Some(2));
    assert_eq!(ok("(?(1)a|b)(c)").groups(), 1);
    assert_eq!(err(r"\1(c)").position, Some(1));
    assert_eq!(err("(?(2)a)(c)").position, Some(3));
    assert_eq!(err("(?(0)a)").message, "bad group number");
}

#[test]
fn repeat_and_width_limits() {
    let small = ok("a{2}");
    let large = ok("a{4294967294}");
    assert_eq!(small.instruction_count(), large.instruction_count());
    assert_eq!(large.counter_slots(), 1);
    assert_eq!(small.prefix(), large.prefix());
    assert_eq!(err("a{4294967295}").kind, ErrorKind::Overflow);
    assert_eq!(err("a{99999999999999999}").kind, ErrorKind::Overflow);
    ok("(?<=a{4294967294}a)");
    for (body, bound) in [
        ("(?:a{65536}){65536}", Exact(1 << 32)),
        ("((a{4194304}){4194304}){4194304}", Overflow),
    ] {
        assert_eq!(
            ok(body).width(),
            Width {
                min: bound,
                max: bound
            }
        );
        let e = err(&format!("(?<={body})"));
        assert_eq!(e.message, "looks too much behind");
        assert_eq!(e.position, None);
        assert_eq!(ok(&format!("(?:{body}){{0}}")).width().max, Exact(0));
    }
}

#[test]
fn warnings_survive_errors() {
    let good = text("[a&&b]");
    assert!(good.result.is_ok());
    assert_eq!(good.warnings[0].position, 2);
    let bad = text("[a&&b][y||z](");
    assert_eq!(bad.warnings[0], good.warnings[0]);
    assert_eq!(bad.warnings[1].position, 8);
    assert_eq!(bad.result.unwrap_err().position, Some(12));
}

#[test]
fn depth_limit() {
    let nested = |n| format!("{}x{}", "(".repeat(n), ")".repeat(n));
    ok(&nested(96));
    assert_eq!(err(&nested(97)).kind, ErrorKind::Recursion);
}

#[test]
fn diagnostic_order_and_offsets() {
    for (pattern, message, at) in [
        ("[z-a\\", "bad escape (end of pattern)", 4),
        ("*\\", "bad escape (end of pattern)", 1),
        ("(?x)#note\\", "bad escape (end of pattern)", 9),
        ("(?i-i:a)", "bad inline flags: flag turned on and off", 5),
        ("(?ié)", "unknown flag", 3),
        ("(?i-字:a)", "unknown flag", 4),
        ("(?i1)", "missing -, : or )", 3),
        ("(?<=a(?(1)b))(c)", "cannot refer to an open group", 10),
        (r"(?P<x\>y)", "missing >, unterminated name", 4),
    ] {
        let failure = err(pattern);
        assert_eq!(failure.message, message);
        assert_eq!(failure.position, Some(at));
    }
}

#[test]
fn middle_dot_continues_identifiers() {
    for minor in 11..=15 {
        let profile = Profile::for_python(3, minor).unwrap();
        let units: Vec<_> = "(?P<a·b>x)(?P=a·b)(?(a·b)y)"
            .chars()
            .map(u32::from)
            .collect();
        let p = compile(profile, Source::Text(&units), 0).result.unwrap();
        assert_eq!(p.group_names()["a·b"], 1);
        let output = compile(profile, Source::Bytes(b"(?P<a\xb7b>x)"), 0);
        if minor == 11 {
            assert_eq!(output.result.unwrap().group_names()["a·b"], 1);
            assert_eq!(output.warnings.len(), 1);
            assert!(output.warnings[0].deprecated);
            assert_eq!(
                output.warnings[0].message,
                r"bad character in group name 'a\xb7b'"
            );
        } else {
            assert_eq!(output.result.unwrap_err().position, Some(4));
            assert!(output.warnings.is_empty());
        }
    }
    assert_eq!(err("(?P<·a>x)").position, Some(4));
}

#[test]
fn flag_conflicts_precede_deferred_errors() {
    let pattern = [97, 41];
    for (src, flags) in [(Source::Text(&pattern), 4), (Source::Bytes(b"(?(1)a)"), 32)] {
        assert_eq!(
            compile(profile(), src, flags).result.unwrap_err().kind,
            ErrorKind::Flags
        );
    }
    assert_eq!(
        compile(profile(), Source::Bytes(b"["), 32)
            .result
            .unwrap_err()
            .kind,
        ErrorKind::Syntax
    );
}

#[test]
fn preserve_diagnostic_tokens() {
    assert_eq!(err(r"(?P\d)").message, r"unknown extension ?P\d");
    assert_eq!(
        err("(?P<a'b>x)").message,
        r#"bad character in group name "a'b""#
    );
    assert_eq!(
        err("(?P<a\nb>x)").message,
        r"bad character in group name 'a\nb'"
    );
    let e = compile(profile(), Source::Text(&[40, 63, 0xd800, 41]), 0)
        .result
        .unwrap_err();
    assert_eq!(e.message, r"unknown extension ?\ud800");
    assert_eq!(e.message_codepoints.unwrap().last(), Some(&0xd800));
    for prefix in [
        "(?P",
        "(?<",
        "(?i",
        "(?P<1>",
        "a{2,1}",
        r"\11",
        r"\400",
        r"\U00110000",
    ] {
        let e = err(&format!("{prefix}\\"));
        assert_eq!(e.message, "bad escape (end of pattern)");
        assert_eq!(e.position, Some(prefix.len()));
    }
}

#[test]
fn legacy_template_flag_is_profile_specific() {
    for minor in 11..=15 {
        let profile = Profile::for_python(3, minor).unwrap();
        let output = compile(profile, Source::Bytes(b"(?tx)"), 0);
        if minor < 13 {
            assert_eq!(output.result.unwrap().flags(), 65);
        } else {
            assert_eq!(output.result.unwrap_err().message, "unknown extension ?t");
        }
    }
}

#[test]
fn decimal_limit_and_range_tokens() {
    let pattern = format!("a{{{}1}}", "0".repeat(4300));
    assert_eq!(err(&pattern).kind, ErrorKind::DigitLimit);
    let p = compile_with_digit_limit(profile(), Source::Bytes(pattern.as_bytes()), 0, 0)
        .result
        .unwrap();
    assert_eq!(p.width().min, Exact(1));
    let e = err(r"[\x7a-a]");
    assert_eq!(e.message, r"bad character range \x-a");
    assert_eq!(e.position, Some(3));
}
