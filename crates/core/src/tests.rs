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

struct Polls(usize);
impl InterruptCheck for Polls {
    fn interrupted(&mut self) -> bool {
        self.0 += 1;
        self.0 == 2
    }
}

fn request(subject: &dyn Subject, pos: isize, end: isize) -> Request<'_> {
    let window = SearchWindow::new(subject.unit_count(), pos, end);
    Request {
        subject,
        window,
        next: window.pos,
        mode: MatchMode::Search,
        forbidden_empty: None,
    }
}

#[test]
fn vm_modes_and_anchors() {
    use MatchMode::*;
    for (pat, s, lo, hi, expected) in [
        ("aab", "aaab", 0, 4, [Some(1..4), None, None]),
        ("ab", "xaby", 1, 3, [Some(1..3), Some(1..3), Some(1..3)]),
        ("ab", "xaby", 1, 2, [None, None, None]),
        ("", "abc", 2, 1, [None, Some(2..2), None]),
        ("a*", "abc", 2, 1, [None, None, None]),
        ("(?:a|b)*?", "abc", 2, 1, [None, None, None]),
        ("(a)*", "abc", 2, 1, [None, Some(2..2), None]),
        ("a*|()", "abc", 2, 1, [None, Some(2..2), None]),
        ("", "abc", 9, 9, [Some(3..3), Some(3..3), Some(3..3)]),
        (r"\Ab", "a\nb", 2, 3, [None, None, None]),
        ("^b", "a\nb", 2, 3, [None, None, None]),
        (
            "(?m:^b)",
            "a\nb",
            2,
            3,
            [Some(2..3), Some(2..3), Some(2..3)],
        ),
        ("b$", "ab\nx", 1, 3, [Some(1..2), Some(1..2), None]),
        (r"b\Z", "ab\nx", 1, 3, [None, None, None]),
        (r"b\z", "ab\nx", 1, 2, [Some(1..2), Some(1..2), Some(1..2)]),
    ] {
        let points = s.chars().map(u32::from).collect::<Vec<_>>();
        for (p, subject) in [
            (ok(pat), Source::Text(&points)),
            (
                compile(profile(), Source::Bytes(pat.as_bytes()), 0)
                    .result
                    .unwrap(),
                Source::Bytes(s.as_bytes()),
            ),
        ] {
            let mut r = request(&subject, lo, hi);
            for (mode, want) in [Search, Prefix, Full].into_iter().zip(&expected) {
                r.mode = mode;
                let actual = p.find(r, &mut Polls(0)).unwrap().map(|m| m.span);
                assert_eq!(&actual, want, "{pat:?} {mode:?}");
            }
        }
    }
}

#[test]
fn only_search_accepts_a_later_candidate() {
    let subject = Source::Text(&[97, 97]);
    let mut r = request(&subject, 0, 2);
    r.next = 1;
    let p = ok("a");
    assert_eq!(p.find(r, &mut Polls(0)).unwrap().unwrap().span, 1..2);
    for mode in [MatchMode::Prefix, MatchMode::Full] {
        r.mode = mode;
        assert_eq!(p.find(r, &mut Polls(0)), Err(MatchError::InvalidWindow));
    }
}

#[test]
fn vm_empty_guard_and_errors() {
    let subject = Source::Text(&[97, 98, 99]);
    let mut r = request(&subject, 0, 3);
    let p = ok("");
    for start in [1, 3] {
        r.next = start;
        r.forbidden_empty = Some(start);
        let got = p.find(r, &mut Polls(0)).unwrap().map(|m| m.span);
        assert_eq!(got, if start == 1 { Some(2..2) } else { None });
    }
    assert_eq!(
        ok(r"x\b").find(r, &mut Polls(0)),
        Err(MatchError::Unsupported)
    );
    assert_eq!(
        p.find(request(&Source::Bytes(b""), 0, 0), &mut Polls(0)),
        Err(MatchError::WrongKind)
    );
    r.window.endpos = 4;
    assert_eq!(p.find(r, &mut Polls(0)), Err(MatchError::InvalidWindow));
}

#[test]
fn packed_prefix_retries_overlapping_hits_across_poll_boundaries() {
    let p = compile(profile(), Source::Bytes(b"aba[0-9]+"), 0)
        .result
        .unwrap();
    let mut bytes = vec![b'x'; 4094];
    bytes.extend_from_slice(b"ababa42");
    let subject = Source::Bytes(&bytes);
    let r = request(&subject, 0, isize::MAX);
    assert_eq!(p.find(r, &mut Polls(2)).unwrap().unwrap().span, 4096..4101);
    let r = request(&subject, 0, 4099);
    assert_eq!(p.find(r, &mut Polls(2)).unwrap(), None);
}

#[test]
fn interrupts_stop_scans_and_long_literals() {
    let units = vec![97; 10000];
    let subject = Source::Text(&units);
    for (p, mode, hit) in [
        (ok("b"), MatchMode::Search, false),
        (ok("abcd"), MatchMode::Search, false),
        (ok("a++"), MatchMode::Full, true),
        (ok(&"a".repeat(units.len())), MatchMode::Full, true),
    ] {
        let mut r = request(&subject, 0, isize::MAX);
        r.mode = mode;
        let mut polls = Polls(0);
        assert_eq!(p.find(r, &mut polls), Err(MatchError::Interrupted));
        assert_eq!(polls.0, 2);
        assert_eq!(p.find(r, &mut polls).unwrap().is_some(), hit);
    }
}

#[test]
#[cfg(target_pointer_width = "64")]
fn end_anchor_preserves_large_spans() {
    struct VirtualText(usize);
    impl Subject for VirtualText {
        fn unit_count(&self) -> usize {
            self.0
        }
        fn is_bytes(&self) -> bool {
            false
        }
        fn unit(&self, i: usize) -> u32 {
            assert!(i < self.0);
            97
        }
    }
    let p = ok("$");
    for n in [1usize << 31, 1usize << 32] {
        let end = n + 1;
        let subject = VirtualText(end);
        let r = request(&subject, (n - 1) as isize, isize::MAX);
        assert_eq!(p.find(r, &mut Polls(0)).unwrap().unwrap().span, end..end);
    }
}

#[test]
fn branch_order_windows_and_empty_retry() {
    let text = Source::Text(&[120, 97, 98, 33]);
    let p = ok("(a|ab)");
    let mut r = request(&text, 1, 3);
    for mode in [MatchMode::Search, MatchMode::Prefix, MatchMode::Full] {
        r.mode = mode;
        let m = p.find(r, &mut Polls(0)).unwrap().unwrap();
        let end = if mode == MatchMode::Full { 3 } else { 2 };
        assert_eq!(m.span, 1..end);
        assert_eq!(m.groups, [Some(1..end)]);
    }
    let text = Source::Text(&[97]);
    let mut r = request(&text, 0, 1);
    r.forbidden_empty = Some(0);
    let m = ok("(|a)").find(r, &mut Polls(0)).unwrap().unwrap();
    assert_eq!(m.span, 0..1);
    assert_eq!(m.groups, [Some(0..1)]);
}

#[test]
fn undo_restores_captures_and_repeat_slots() {
    for (pattern, text, groups, lastindex) in [
        (
            "(?P<outer>(a)(b))(?P<tail>c)?",
            "ab",
            vec![Some(0..2), Some(0..1), Some(1..2), None],
            Some(1),
        ),
        (
            "(?P<keep>a)(?P<drop>b)?b",
            "ab",
            vec![Some(0..1), None],
            Some(1),
        ),
        ("(?:(a)b|a)c", "ac", vec![None], None),
        ("(a)|ab", "ab", vec![None], None),
        ("(a(b)?)+b", "abab", vec![Some(2..3), Some(1..2)], Some(1)),
        (
            "((a|ab){1,2}){2}c",
            "abac",
            vec![Some(2..3), Some(2..3)],
            Some(1),
        ),
        ("((a)|b)*", "ab", vec![Some(1..2), Some(0..1)], Some(1)),
        (
            "(a{1,3}?)(a+)",
            "aaaa",
            vec![Some(0..1), Some(1..4)],
            Some(2),
        ),
        (
            "(a{1,3})(a+)",
            "aaaa",
            vec![Some(0..3), Some(3..4)],
            Some(2),
        ),
        ("(|a){1,2}", "a", vec![Some(0..1)], Some(1)),
        ("(|a)*", "a", vec![Some(1..1)], Some(1)),
        ("(|a)*?", "a", vec![Some(0..1)], Some(1)),
        ("((a)?){2,}", "a", vec![Some(1..1), Some(0..1)], Some(1)),
        ("(a){0}()", "", vec![None, Some(0..0)], Some(2)),
    ] {
        let p = compile(profile(), Source::Bytes(pattern.as_bytes()), 0)
            .result
            .unwrap();
        let subject = Source::Bytes(text.as_bytes());
        let mut r = request(&subject, 0, isize::MAX);
        r.mode = MatchMode::Full;
        let m = p.find(r, &mut Polls(0)).unwrap().unwrap();
        assert_eq!(m.span, 0..text.len());
        assert_eq!(m.groups, groups, "{pattern}");
        assert_eq!(m.lastindex, lastindex, "{pattern}");
    }
    let subject = Source::Text(&[97, 98]);
    let m = ok("(a)c|b")
        .find(request(&subject, 0, 2), &mut Polls(0))
        .unwrap()
        .unwrap();
    assert_eq!(m.span, 1..2);
    assert_eq!(m.groups, [None]);
    assert_eq!(m.lastindex, None);
}

#[test]
fn sets_dot_and_categories_use_local_flags() {
    for (pattern, text, expected) in [
        ("BUG-[0-9]+", "🔧 BUG-42", Ok(Some(2..8))),
        (r"[\wé]", "é", Ok(Some(0..1))),
        (r"[^\dA-Z]+", "7Z", Ok(None)),
        (r"(?s:.)(?-s:.)", "\n\r", Ok(Some(0..2))),
        (r"(?s:.)(?-s:.)", "\n\n", Ok(None)),
        (r"(?a:\W\S\D)", "é\x1c٣", Ok(Some(0..3))),
        (r"é\d\s", "é3\x1c", Ok(Some(0..3))),
        (r"[\w-]", "é", Err(MatchError::Unsupported)),
        (r"\s", "\u{a0}", Err(MatchError::Unsupported)),
    ] {
        let units = text.chars().map(u32::from).collect::<Vec<_>>();
        let subject = Source::Text(&units);
        let got = ok(pattern).find(request(&subject, 0, isize::MAX), &mut Polls(0));
        assert_eq!(got.map(|m| m.map(|v| v.span)), expected, "{pattern}");
    }
    for pattern in [r"a|(?=\b)", r"a|(b)(?i:\1)", r"a|(?i:b)", r"a|\b"] {
        let p = ok(pattern);
        for s in [&[][..], &[97][..]] {
            assert_eq!(
                p.find(request(&Source::Text(s), 0, 1), &mut Polls(0)),
                Err(MatchError::Unsupported)
            );
        }
    }
}

#[test]
fn large_repeats_use_the_heap_and_grow_on_demand() {
    let text = vec![97; 65536];
    let subject = Source::Text(&text);
    for (pattern, count) in [
        ("(a)*", 50000),
        ("(a){65535}", 65535),
        ("(a){65536}", 65536),
    ] {
        let m = ok(pattern)
            .find(request(&subject, 0, count), &mut Polls(2))
            .unwrap()
            .unwrap();
        assert_eq!(m.groups, [Some(count as usize - 1..count as usize)]);
    }
    let r = request(&Source::Text(&[]), 0, 0);
    assert_eq!(
        ok("a{0,4294967294}")
            .find(r, &mut Polls(0))
            .unwrap()
            .unwrap()
            .span,
        0..0
    );
}

#[test]
fn interrupt_backtracking_and_class_scans() {
    for (p, units) in [
        (ok("^(a|aa)+b"), vec![97; 16]),
        (ok(&format!("[{}]", "b".repeat(5000))), vec![97]),
    ] {
        let subject = Source::Text(&units);
        let r = request(&subject, 0, isize::MAX);
        let mut polls = Polls(0);
        assert_eq!(p.find(r, &mut polls), Err(MatchError::Interrupted));
        assert_eq!(polls.0, 2);
        assert_eq!(p.find(r, &mut polls), Ok(None));
    }
}

#[test]
fn failed_candidates_only_reset_touched_groups() {
    let p = ok(&format!("(?:{}){{0}}(b)", "()".repeat(5000)));
    let mut polls = Polls(0);
    let subject = Source::Text(&[97; 128]);
    assert_eq!(
        p.find(request(&subject, 0, isize::MAX), &mut polls),
        Ok(None)
    );
    assert_eq!(polls.0, 1);
}

#[test]
fn advanced_full_matches_commit_locally_and_restore_outer_captures() {
    for (pattern, input, groups, lastindex) in [
        (r"(?=(ab|a))\1", "ab", vec![Some(0..2)], Some(1)),
        (r"(?=(?=(a)))\1", "a", vec![Some(0..1)], Some(1)),
        (r"(?!(?=(a))b)(?(1)b|a)", "a", vec![None], None),
        (r"(?:(?=(a))a)+a", "aa", vec![Some(0..1)], Some(1)),
        (
            r"(?P<x>x)(?:(?=(a))b|a)",
            "xa",
            vec![Some(0..1), None],
            Some(1),
        ),
        (r"(?:(?!(a))b|a)", "a", vec![None], None),
        (r"(?<!b)a(?<=a(?=b))b", "ab", vec![], None),
        (r"(a)a(?<=\1)b", "aab", vec![Some(0..1)], Some(1)),
        (r"(?P<x>)(?P=x)(?(x)a|b)", "a", vec![Some(0..0)], Some(1)),
        (r"(a)?(?(1)b|a)", "a", vec![None], None),
        (r"(?(1)a|b)(c)", "bc", vec![Some(1..2)], Some(1)),
        (
            r"((a|a(?(1)a|b)))",
            "aa",
            vec![Some(0..2), Some(0..2)],
            Some(1),
        ),
        (
            r"((a|a(?(1)a|b))){1}",
            "ab",
            vec![Some(0..2), Some(0..2)],
            Some(1),
        ),
        (r"((?(1)a|b))+", "ba", vec![Some(1..2)], Some(1)),
        (r"(?:((?(1)a|b))x)+", "bxbx", vec![Some(2..3)], Some(1)),
        (
            r"((?:(a)(?(1)b|a))+?)",
            "aaab",
            vec![Some(0..4), Some(2..3)],
            Some(1),
        ),
        (r"(?>(a|ab)c)", "abc", vec![Some(0..2)], Some(1)),
        (r"(?>(?>(a))b|ac)", "ac", vec![None], None),
        (r"(?>(aa|a){2})", "aa", vec![Some(1..2)], Some(1)),
        (r"(?:(a)b)*+a", "aba", vec![Some(0..1)], Some(1)),
        (r"(?:(a)++b|a+)", "aa", vec![None], None),
        (r"((a)?){2,}+", "a", vec![Some(1..1), Some(0..1)], Some(1)),
        (
            r"(?:(a)|(b)){2}+",
            "ab",
            vec![Some(0..1), Some(1..2)],
            Some(2),
        ),
    ] {
        let points = input.chars().map(u32::from).collect::<Vec<_>>();
        let bytes = compile(profile(), Source::Bytes(pattern.as_bytes()), 0)
            .result
            .unwrap();
        for (program, subject) in [
            (ok(pattern), Source::Text(&points)),
            (bytes, Source::Bytes(input.as_bytes())),
        ] {
            let mut r = request(&subject, 0, isize::MAX);
            r.mode = MatchMode::Full;
            let m = program.find(r, &mut Polls(0)).unwrap().unwrap();
            assert_eq!(m.span, 0..input.len(), "{pattern}");
            assert_eq!(m.groups, groups, "{pattern}");
            assert_eq!(m.lastindex, lastindex, "{pattern}");
        }
    }
}

#[test]
fn advanced_mismatches_do_not_reopen_committed_choices() {
    for (pat, s) in [
        (r"(?=(a|ab))\1", "ab"),
        (r"(?<=x)a", "a"),
        (r"(a)?\1", ""),
        (r"(a)(?(1)b|c)", "ac"),
        (r"((a?)(?(1)b|a))a", "aa"),
        (r"((a|a(?(1)a|b)))", "ab"),
        (r"(?>a|ab)c", "abc"),
        (r"(aa|a){2}+", "aa"),
        (r"(?:(a)|b)*+\1", "ab"),
        (r"a++a", "aa"),
    ] {
        let units: Vec<_> = s.chars().map(u32::from).collect();
        let subject = Source::Text(&units);
        let mut r = request(&subject, 0, isize::MAX);
        r.mode = MatchMode::Full;
        assert_eq!(ok(pat).find(r, &mut Polls(0)), Ok(None), "{pat}");
    }
}

#[test]
fn assertion_windows_and_empty_guard() {
    let subject = Source::Text(&[0x1f527, 97, 33]);
    let p = ok("(?<=(?P<left>.))a(?=!)");
    let r = request(&subject, 1, 3);
    let m = p.find(r, &mut Polls(0)).unwrap().unwrap();
    assert_eq!(m.span, 1..2);
    assert_eq!(m.groups, [Some(0..1)]);
    assert_eq!(p.find(request(&subject, 1, 2), &mut Polls(0)), Ok(None));
    let mut r = request(&subject, 1, 2);
    r.forbidden_empty = Some(1);
    for pat in ["(?=a)|a", "(?=)a"] {
        assert_eq!(ok(pat).find(r, &mut Polls(0)).unwrap().unwrap().span, 1..2);
    }
    let nested = format!("{}a{}a", "(?=".repeat(96), ")".repeat(96));
    assert_eq!(
        ok(&nested).find(r, &mut Polls(0)).unwrap().unwrap().span,
        1..2
    );
    assert_eq!(ok("(?<=a{4294967294})a").find(r, &mut Polls(0)), Ok(None));
    assert_eq!(
        ok(r"(?!\w).").find(request(&subject, 0, 3), &mut Polls(0)),
        Err(MatchError::Unsupported)
    );
}

#[test]
fn interrupts_inside_frames_preserve_program_reuse() {
    // The first 4096 work units expire inside reference comparison or undo.
    let long = vec![97; 3600];
    let input = Source::Text(&long);
    for pat in [r"(?=(.{1800})\1).|b", r"(?!(a){900}b).|b"] {
        let p = ok(pat);
        let r = request(&input, 0, isize::MAX);
        let mut polls = Polls(0);
        assert_eq!(p.find(r, &mut polls), Err(MatchError::Interrupted));
        assert_eq!(p.find(r, &mut polls).unwrap().unwrap().span, 0..1);
    }
    let units = vec![97; 48];
    let subject = Source::Text(&units);
    let p = ok("(?!(a|aa)+b)a+|x");
    let r = request(&subject, 0, isize::MAX);
    let mut polls = Polls(0);
    assert_eq!(p.find(r, &mut polls), Err(MatchError::Interrupted));
    assert_eq!(
        p.find(request(&subject, 0, 2), &mut polls)
            .unwrap()
            .unwrap()
            .span,
        0..2
    );
}
