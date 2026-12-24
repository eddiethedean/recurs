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
