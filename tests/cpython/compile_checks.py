"""Run in isolated mode with the host or installed 0.2 wheel."""

import sys
import unittest
import warnings
from contextlib import nullcontext

if sys.argv[1:] == ["wheel"]:
    import recurs as re
elif sys.argv[1:] == ["host"]:
    import re
else:
    raise SystemExit("expected host or wheel")

checks = unittest.TestCase()
preview = re.__name__ == "recurs"
if sys.version_info >= (3, 13):
    assert re.PatternError is re.error


def check_valid(source):
    with checks.assertRaises(re.UnsupportedFeature) if preview else nullcontext():
        pattern = re.compile(source)
    if not preview:
        assert isinstance(pattern, re.Pattern)


def check_error(source, message, pos, line=1, column=None):
    try:
        re.compile(source)
    except re.error as exc:
        assert exc.pattern == source and exc.msg == message
        assert (exc.pos, exc.lineno, exc.colno) == (pos, line, column or pos + 1)
    else:
        raise AssertionError(source)


with checks.assertRaises(ValueError):
    re.compile("a", re.LOCALE)
with checks.assertRaises(ValueError):
    re.compile(b"a", re.UNICODE)
with checks.assertRaises(OverflowError):
    re.compile("a{4294967295}")

wide = "((a{4194304}){4194304}){4194304}"
check_valid(wide)
for body, message in [
    ("a|bc", "look-behind requires fixed-width pattern"),
    ("(?:a{65536}){65536}", "looks too much behind"),
    (wide, "looks too much behind"),
]:
    with checks.assertRaises(re.error) as caught:
        re.compile(f"(?<={body})")
    exc = caught.exception
    assert exc.msg == message and exc.args == (message,)
    assert (exc.pattern, exc.pos, exc.lineno, exc.colno) == (None,) * 4

check_error("(?x)🔧\n )", "unbalanced parenthesis", 7, 2, 2)
check_error("\ud800[", "unterminated character set", 1)
check_error(b"\xff[", "unterminated character set", 1)
unclosed = "missing ), unterminated subpattern"
if sys.version_info < (3, 14):
    check_error(r"\z(", r"bad escape \z", 0)
else:
    check_error(r"\z(", unclosed, 2)

for source, check, args in [
    ("[a&&b]", check_valid, ()),
    ("[a&&b](", check_error, (unclosed, 6)),
]:
    with warnings.catch_warnings(record=True) as seen:
        warnings.simplefilter("error", FutureWarning)
        with checks.assertRaises(FutureWarning):
            re.compile(source)

        warnings.simplefilter("always")
        check(source, *args)
        assert [(w.category, str(w.message)) for w in seen] == [
            (FutureWarning, "Possible set intersection at position 2")
        ]
        assert seen[0].filename == check.__code__.co_filename
        assert seen[0].lineno == check.__code__.co_firstlineno + 2

# The same identifier rules apply to definitions, references and conditions.
check_valid("(?P<a·b>x)(?P=a·b)(?(a·b)y)")
check_error("(?P<·a>x)", "bad character in group name '·a'", 4)
legacy_name = b"(?P<a\xb7b>x)"
legacy_message = r"bad character in group name 'a\xb7b'"
if sys.version_info < (3, 12):
    with warnings.catch_warnings(record=True) as seen:
        warnings.simplefilter("always")
        check_valid(legacy_name)
        assert [(w.category, str(w.message)) for w in seen] == [
            (DeprecationWarning, legacy_message + " at position 4")
        ]
else:
    check_error(legacy_name, legacy_message, 4)

with checks.assertRaises(ValueError):
    re.compile("a)", re.LOCALE)
with checks.assertRaises(ValueError):
    re.compile(b"(?(1)a)", re.UNICODE)
with checks.assertRaises(re.error):
    re.compile(b"[", re.UNICODE)

for name in ["a'b", "a'\"b", "a\nb", "a\tb", "a\\b", "\x00", "\xad", "\ud800"]:
    check_error(f"(?P<{name}>x)", f"bad character in group name {name!r}", 4)
check_error(b"(?P<\xe9\n>x)", r"bad character in group name '\xe9\n'", 4)
check_error(r"(?P\d)", r"unknown extension ?P\d", 1)
check_error(r"(?<\d)", r"unknown extension ?<\d", 1)
check_error("(?P\ud800)", "unknown extension ?P\ud800", 1)
check_error("[\ud800-a]", "bad character range \ud800-a", 1)
check_error(b"(?\xe9)", r"unknown extension ?\xe9", 1)
check_error(b"[\xe9-a]", r"bad character range \xe9-a", 1)
for prefix in ["(?P", "(?<", "(?i", "(?P<1>", "a{2,1}", r"\11", r"\400", r"\U00110000"]:
    check_error(prefix + "\\", "bad escape (end of pattern)", len(prefix))

exc = re.error("boom", None, 3)
assert exc.args == ("boom",) and str(exc) == "boom"
assert (exc.pattern, exc.pos, exc.lineno, exc.colno) == (None, 3, None, None)

if sys.version_info < (3, 13):
    check_valid("(?tx)")
    check_error("(?t:a)", "bad inline flags: cannot turn on global flag", 3)
    check_error("(?-t:a)", "bad inline flags: cannot turn off global flag", 4)
    with checks.assertRaises(re.error) as caught:
        re.compile("(?t)a+")
    assert caught.exception.msg == "internal: unsupported template operator MAX_REPEAT"
    assert caught.exception.pos is None
else:
    check_error("(?tx)", "unknown extension ?t", 1)
