"""Phase 0.5 contract. Run with python -I advanced_checks.py host or wheel."""

import sys
import unittest

if sys.argv[1:] == ["host"]:
    import re
elif sys.argv[1:] == ["wheel"]:
    import recurs as re
else:
    raise SystemExit("expected host or wheel")


class AdvancedChecks(unittest.TestCase):
    def check_full(self, source, text, spans=None, last=None, name=None):
        """None means failure. An empty tuple means success without captures."""
        for pattern, subject in [(source, text), (source.encode(), text.encode())]:
            with self.subTest(pattern=pattern, subject=subject):
                m = re.fullmatch(pattern, subject)
                if spans is None:
                    self.assertIsNone(m)
                    continue
                self.assertIsNotNone(m)
                self.assertEqual(m.regs, ((0, len(subject)), *spans))
                self.assertEqual((m.lastindex, m.lastgroup), (last, name))

    def test_assertion_commit(self):
        self.check_full(r"a(?=b)b", "ab", ())
        self.check_full(r"(?=(a|ab))\1", "ab")
        self.check_full(r"(?=(ab|a))\1", "ab", ((0, 2),), 1)
        self.check_full(r"(?=(?=(a)))\1", "a", ((0, 1),), 1)
        self.check_full("(?=" * 96 + "a" + ")" * 96 + "a", "a", ())
        # The inner alternation may retry until the assertion succeeds.
        self.check_full(r"(?=(a|ab)c)\1c", "abc", ((0, 2),), 1)

    def test_assertion_rollback(self):
        for branch in (r"(?=(a))b", r"(?=(a)b)", r"(?!(a))"):
            self.check_full(
                r"(?P<keep>x)(?:" + branch + "|a)", "xa", ((0, 1), (-1, -1)), 1, "keep"
            )
        self.check_full(r"(?!(a)b)a", "a", ((-1, -1),))
        self.check_full(r"(?!(?=(a))b)(?(1)b|a)", "a", ((-1, -1),))
        self.check_full(r"(?:(?=(a))a)+a", "aa", ((0, 1),), 1)
        m = re.search(r"(?=(a))x|b", "ab")
        self.assertEqual(m.regs, ((1, 2), (-1, -1)))
        self.assertIsNone(m.lastindex)

    def test_window(self):
        for source, subject in [
            (r"(?<=(?P<left>.))a(?=!)", "🔧a!"),
            (rb"(?<=(?P<left>.))a(?=!)", b"\xffa!"),
        ]:
            p = re.compile(source)
            ops = [p.match, p.search]
            if sys.version_info >= (3, 15):
                ops.append(p.prefixmatch)
            for op in ops:
                with self.subTest(source=source, op=op):
                    m = op(subject, 1, 3)
                    self.assertEqual((m.pos, m.endpos), (1, 3))
                    self.assertEqual(m.regs, ((1, 2), (0, 1)))
                    self.assertEqual(m["left"], subject[:1])
                    self.assertIsNone(op(subject, 1, 2))
        self.check_full(r"(?<=x)a", "a")
        self.check_full(r"(?<!x)a", "a", ())
        self.check_full(r"(a)a(?<=\1)b", "aab", ((0, 1),), 1)
        # Lookahead inside lookbehind can read beyond the outer cursor.
        self.check_full(r"a(?<=a(?=b))b", "ab", ())
        self.check_full(r"a(?<!b)b", "ab", ())
        self.check_full(r"a(?<!a)b", "ab")
        self.check_full(r"(?<=)a", "a", ())
        self.check_full(r"(?<!)a", "a")

    def test_backreferences(self):
        self.check_full(r"(ab)\1", "abab", ((0, 2),), 1)
        self.check_full(r"(a|ab)\1", "abab", ((0, 2),), 1)
        self.check_full(r"(a)?\1", "")
        self.check_full(r"()\1", "", ((0, 0),), 1)
        self.check_full(r"(?P<pair>ab)(?P=pair)", "abaB")
        for source, unit in [
            (r"(?P<pair>..)(?P=pair)", "🔧\ud800"),
            (rb"(?P<pair>..)(?P=pair)", b"\xff\0"),
        ]:
            p = re.compile(source)
            m = p.fullmatch(unit * 2)
            self.assertEqual(m.regs, ((0, 4), (0, 2)))
            self.assertEqual(m["pair"], unit)
            self.assertIsNone(p.match(unit * 2, 0, 3))

    def test_conditionals(self):
        self.check_full(r"(?P<x>)(?(x)a|b)", "a", ((0, 0),), 1, "x")
        self.check_full(r"(a)?(?(1)b)", "", ((-1, -1),))
        self.check_full(r"(a)?(?(1)b|a)", "a", ((-1, -1),))
        self.check_full(r"(a)(?(1)b|c)", "ac")
        self.check_full(r"(?(1)a|b)(c)", "bc", ((1, 2),), 1)
        self.check_full(r"((?(1)a|b))+", "ba", ((1, 2),), 1)

    def test_match_repr(self):
        for source, subject, expected in [
            (r"(.+)\1", "🔧" + "a" * 60, "a" * 60),
            (rb"(.+)\1", bytearray(b"!\xff\xff"), b"\xff\xff"),
        ]:
            m = re.search(source, subject)
            self.assertEqual(
                repr(m),
                f"<{re.__name__}.Match object; span={(1, len(subject))}, "
                f"match={repr(expected)[:50]}>",
            )

    def test_open_group_conditions(self):
        # Greedy single-unit and branch retries can expose an earlier close.
        self.check_full(r"((a?)(?(1)b|a))a", "aa")
        self.check_full(r"((a?)(?(1)b|a))a", "aaa", ((0, 2), (0, 1)), 1)
        self.check_full(r"((a|a(?(1)a|b)))", "aa", ((0, 2), (0, 2)), 1)
        self.check_full(r"((a|a(?(1)a|b)))", "ab")
        self.check_full(r"((a?|a(?(1)a|b)))", "aa", ((0, 2), (0, 2)), 1)
        self.check_full(r"((a?|a(?(1)a|b)))", "ab")
        # A surrounding general repeat restores the marks themselves.
        self.check_full(r"((a|a(?(1)a|b))){1}", "ab", ((0, 2), (0, 2)), 1)
        self.check_full(r"(?:((a?)(?(1)b|a))a){1}", "aa", ((0, 1), (0, 0)), 1)
        # Reopening after a gap puts the start beyond the previous end.
        self.check_full(r"(?:((?(1)a|b))x)+", "bxbx", ((2, 3),), 1)
        self.check_full(r"(?:((?(1)a|b))x)+", "bxax")
        # A failed lazy exit leaves the enclosing close visible when a
        # higher-numbered group already participated in the repeat.
        self.check_full(r"((?:(a)(?(1)b|a))+?)", "aaab", ((0, 4), (2, 3)), 1)
        self.check_full(r"((?:(a)(?(1)b|a))+?)", "aaaa")
        self.check_full(r"((?:a(?(1)b|a))+?)", "aaaa", ((0, 4),), 1)

    def test_atomic_groups(self):
        self.check_full(r"(?:a|ab)c", "abc", ())
        self.check_full(r"(?>a|ab)c", "abc")
        self.check_full(r"(?>(a|ab)c)", "abc", ((0, 2),), 1)
        self.check_full(r"(?>(a))\1", "aa", ((0, 1),), 1)
        self.check_full(r"(?:(?>(a))c|ab)", "ab", ((-1, -1),))
        self.check_full(r"(?>(?>(a))b|ac)", "ac", ((-1, -1),))

    def test_possessive_repeats(self):
        for quantifier, text in [("*", "aa"), ("+", "aa"), ("?", "a"), ("{1,2}", "aa")]:
            self.check_full("a" + quantifier + "a", text, ())
            self.check_full("a" + quantifier + "+a", text)
            self.check_full("a" + quantifier + "+b", text + "b", ())
        # A failed branch must undo every committed iteration.
        self.check_full(r"(?:(a)++b|a+)", "a" * 512, ((-1, -1),))
        # A completed possessive iteration commits even below the minimum.
        self.check_full(r"(aa|a){2}+", "aa")
        self.check_full(r"(?>(aa|a){2})", "aa", ((1, 2),), 1)
        self.check_full(r"(?:(a)b)*+a", "aba", ((0, 1),), 1)
        self.check_full(r"(?:(?:a|ab)c)++", "abc", ())
        self.check_full(r"(?:(a)++b|a+)", "aa", ((-1, -1),))
        self.check_full(r"()*+a", "a", ((0, 0),), 1)
        self.check_full(r"((a)?){2,}+", "a", ((1, 1), (0, 1)), 1)
        self.assertEqual(re.match(r"(?:.(?!D))++", "ABCDE").span(), (0, 2))

    def test_possessive_skipped_captures(self):
        # A later iteration that skips a group keeps its last completed span.
        # CPython 3.11 lacks the gh-101955 fix and moves the start of that span.
        # recurs uses the corrected result on every version.
        broken = re.__name__ == "re" and sys.version_info < (3, 12)
        kept = (1, 1) if broken else (0, 1)
        self.check_full(r"(?:(a)|(b)){2}+", "ab", (kept, (1, 2)), 2)
        if broken:
            self.check_full(r"(?:(a)|b)*+\1", "ab", ((1, 1),), 1)
        else:
            self.check_full(r"(?:(a)|b)*+\1", "ab")
            self.check_full(r"(?:(a)|(b))++", "a" + "b" * 512, ((0, 1), (512, 513)), 2)

    def test_execution_boundary(self):
        for source, text, matches in [
            (r"a|(b)(?i:\1)", "a", True),
            (r"a|(?=\b)", "", False),
            (rb"a|(?>(?L:\w))", b"a", True),
            (r"(?!\w).", "é", False),
        ]:
            with self.subTest(source=source):
                p = re.compile(source)
                if re.__name__ == "recurs":
                    with self.assertRaises(re.UnsupportedFeature):
                        p.search(text)
                else:
                    self.assertEqual(bool(p.search(text)), matches)

    def test_invalid_references(self):
        for source, message, pos in [
            (r"()(?(2)a)", "invalid group reference 2", 5),
            (r"()(?(1)a|b|c)", "conditional backref with more than two branches", 10),
            (r"(?P<a>)(?(1073741823))", "invalid group reference 1073741823", 10),
        ]:
            with self.subTest(source=source):
                with self.assertRaises(re.error) as caught:
                    re.compile(source)
                self.assertEqual(
                    (caught.exception.msg, caught.exception.pos), (message, pos)
                )


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])
