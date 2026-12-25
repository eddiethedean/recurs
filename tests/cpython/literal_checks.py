"""Phase 0.3 contract. Run with python -I literal_checks.py host or wheel."""

import copy
import linecache
import sys
import tracemalloc
import unittest
import warnings
from contextlib import suppress

if sys.argv[1:] == ["host"]:
    import re
elif sys.argv[1:] == ["wheel"]:
    import recurs as re
else:
    raise SystemExit("expected host or wheel")


class LiteralChecks(unittest.TestCase):
    def test_group_index_errors(self):
        marker = TypeError("index conversion failed")

        class BrokenIndex:
            def __index__(self):
                raise marker

        m = re.match("a", "a")
        for op in (m.group, m.start, m.end, m.span, m.__getitem__):
            with self.subTest(op=op):
                with self.assertRaises(TypeError) as caught:
                    op(BrokenIndex())
                self.assertIs(caught.exception, marker)
                with self.assertRaises(IndexError):
                    op("missing")

    def test_group_copies_only_matched_bytes(self):
        data = bytearray(1024 * 1024)
        data[5:7] = b"ab"
        with memoryview(data).cast("I") as subject:
            m = re.search(b"ab", subject)
            self.assertEqual(m.span(), (5, 7))
            data[5:7] = b"cd"
            # Measure extraction alone. The search may copy the input.
            tracemalloc.start()
            try:
                group = m.group()
                peak = tracemalloc.get_traced_memory()[1]
            finally:
                tracemalloc.stop()
            self.assertEqual(group, b"cd")
            self.assertLess(peak, len(data) // 2)
        self.assertEqual(re.match(b"", bytearray()).group(), b"")

    def test_pattern(self):
        for source, flags in [("ab", re.UNICODE), (b"ab", 0)]:
            p = re.compile(source)
            self.assertIsInstance(p, re.Pattern)
            self.assertIs(p.pattern, source)
            self.assertEqual((p.flags, p.groups, p.groupindex), (flags, 0, {}))
            self.assertIs(re.compile(p), p)
            self.assertIs(re.search(p, source).re, p)
            with self.assertRaises(ValueError):
                re.compile(p, re.M)
        # Compilation still exposes metadata for programs with captures.
        p = re.compile(r"(?P<word>ab)+")
        self.assertEqual((p.groups, p.groupindex), (1, {"word": 1}))
        # Names keep their definition order, including nested groups.
        p = re.compile("(?P<z>(?P<b>a))(c)(?P<m>d)")
        self.assertEqual(list(p.groupindex.items()), [("z", 1), ("b", 2), ("m", 4)])

    def test_match_copy(self):
        for pattern, subject in [("ab", "xab"), (b"ab", b"xab")]:
            match = re.search(pattern, subject)
            self.assertIsInstance(match, re.Match)
            self.assertIs(copy.copy(match), match)
            self.assertIs(copy.deepcopy(match), match)

    def test_warning_location(self):
        names = ["search", "match", "fullmatch"]
        if sys.version_info >= (3, 15):
            names.append("prefixmatch")
        unsupported = getattr(re, "UnsupportedFeature", ())
        for name in names:
            # A distinct source avoids the host's pattern cache.
            source = f"[a&&b]{name}"
            op = getattr(re, name)
            with self.subTest(name=name), warnings.catch_warnings(record=True) as seen:
                warnings.simplefilter("always")
                with suppress(unsupported):
                    op(source, "")
                self.assertEqual([w.category for w in seen], [FutureWarning])
                self.assertEqual(seen[0].filename, __file__)
                line = linecache.getline(__file__, seen[0].lineno)
                self.assertEqual(line.strip(), 'op(source, "")')

    def test_module(self):
        for source, subject in [("ab", "xab"), (b"ab", b"xab")]:
            self.assertEqual(re.search(source, subject).span(), (1, 3))
            self.assertIsNone(re.match(source, subject))
            self.assertEqual(re.match(source, source + subject).span(), (0, 2))
            self.assertIsNone(re.fullmatch(source, source + subject))
            self.assertEqual(re.fullmatch(source, source).span(), (0, 2))
        for obj in (re, re.Pattern):
            self.assertEqual(hasattr(obj, "prefixmatch"), sys.version_info >= (3, 15))
        if sys.version_info >= (3, 15):
            self.assertEqual(re.prefixmatch("a", "ab").span(), (0, 1))
            self.assertIsNone(re.compile("a").prefixmatch("ba"))

    def test_bound_overflow(self):
        for source, wrong_kind in [("ab", b"ab"), (b"ab", "ab")]:
            p = re.compile(source)
            operations = [p.search, p.match, p.fullmatch]
            if sys.version_info >= (3, 15):
                operations.append(p.prefixmatch)
            for op in operations:
                with self.subTest(op=op):
                    # The two representable extremes clip to the whole subject.
                    m = op(source, -sys.maxsize - 1, sys.maxsize)
                    self.assertEqual((m.pos, m.endpos), (0, 2))
                    for value in (-sys.maxsize - 2, sys.maxsize + 1):
                        with self.assertRaises(OverflowError):
                            op(source, value)
                        with self.assertRaises(OverflowError):
                            op(source, 0, value)
                        # Bounds are converted before the subject is inspected.
                        for subject in (wrong_kind, None):
                            with self.assertRaises(OverflowError):
                                op(subject, value)
                            with self.assertRaises(OverflowError):
                                op(subject, 0, value)
                    with self.assertRaises(TypeError):
                        op(wrong_kind, 0, 2)

    def test_windows(self):
        # Each row specifies search, match and fullmatch spans in that order.
        cases = [
            ("aab", "aaab", 0, 4, (1, 4), None, None),
            ("ab", "xaby", 1, 3, (1, 3), (1, 3), (1, 3)),
            ("ab", "xaby", 1, 2, None, None, None),
            ("ab", "ab", -5, 99, (0, 2), (0, 2), (0, 2)),
            ("", "abc", 1, 2, (1, 1), (1, 1), None),
            ("", "abc", 9, 9, (3, 3), (3, 3), (3, 3)),
            ("", "abc", 2, 1, None, (2, 2), None),
            (r"\Ab", "ab", 1, 2, None, None, None),
            (r"\Ab", "a\nb", 2, 3, None, None, None),
            (r"\Ab", "ba", 0, 2, (0, 1), (0, 1), None),
            ("^b", "a\nb", 2, 3, None, None, None),
            ("(?m:^b)", "a\nb", 2, 3, (2, 3), (2, 3), (2, 3)),
            # Only anchors without MULTILINE let search stop after the first start.
            ("^b", "a\nb", 0, 3, None, None, None),
            ("(?m:^b)", "a\nb", 0, 3, (2, 3), None, None),
            ("b$", "ab\nx", 1, 3, (1, 2), (1, 2), None),
            ("(?m)$", "a\n", 1, 0, None, (1, 1), None),
            ("(?m)b$", "ab\nx", 0, 4, (1, 2), None, None),
            (r"b\Z", "ab\nx", 1, 3, None, None, None),
            (r"b\Z", "ab\nx", 1, 2, (1, 2), (1, 2), (1, 2)),
        ]
        if sys.version_info >= (3, 14):
            cases.append((r"b\z", "ab\nx", 1, 2, (1, 2), (1, 2), (1, 2)))
            cases.append((r"b\z", "ab\nx", 1, 3, None, None, None))
            cases.append((r"b\z", "ab\n", 1, 3, None, None, None))
        for source, text, lo, hi, *expected in cases:
            for pattern, subject in [(source, text), (source.encode(), text.encode())]:
                p = re.compile(pattern)
                for op, span in zip(
                    (p.search, p.match, p.fullmatch), expected, strict=True
                ):
                    with self.subTest(pattern=pattern, bounds=(lo, hi), op=op):
                        m = op(subject, lo, hi)
                        if span is None:
                            self.assertIsNone(m)
                            continue
                        self.assertIsInstance(m, re.Match)
                        self.assertIs(m.re, p)
                        self.assertIs(m.string, subject)
                        self.assertEqual(m.pos, min(max(lo, 0), len(subject)))
                        self.assertEqual(m.endpos, min(max(hi, 0), len(subject)))
                        self.assertEqual(m.span(), span)
                        self.assertEqual((m.start(0), m.end(0)), span)
                        self.assertEqual(m.group(), subject[slice(*span)])
                        self.assertEqual(m.group(0), m.group())
                        self.assertEqual((m.lastindex, m.lastgroup), (None, None))

    def test_execution_boundary(self):
        self.assertEqual(re.search(r"(?x:a \# b)", "xa#b").span(), (1, 4))
        self.assertEqual(re.search("a", "aaa").span(), (0, 1))
        self.assertEqual(re.search("x(?=a)", "xa").span(), (0, 1))
        if re.__name__ == "recurs":
            for source in ("x(?i:a)", r"x\b"):
                p = re.compile(source)
                for subject in ("", "y", "xa"):
                    with (
                        self.subTest(source=source, subject=subject),
                        self.assertRaises(re.UnsupportedFeature),
                    ):
                        p.search(subject)

    def test_subject_units(self):
        for pattern, subject in [("🔧\ud800", "é🔧\ud800!"), (b"\xff\0", b"x\xff\0!")]:
            m = re.search(pattern, subject)
            self.assertEqual(m.span(), (1, 3))
            self.assertEqual(m.group(), pattern)
            with self.assertRaises(IndexError):
                m.group(1)
        for pattern, subject in [("x", b"x"), (b"x", "x")]:
            with self.assertRaises(TypeError):
                re.search(pattern, subject)


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])
