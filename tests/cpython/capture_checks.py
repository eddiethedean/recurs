"""Phase 0.4 contract. Run with python -I capture_checks.py host or wheel."""

import sys
import unittest

if sys.argv[1:] == ["host"]:
    import re
elif sys.argv[1:] == ["wheel"]:
    import recurs as re
else:
    raise SystemExit("expected host or wheel")


class CaptureChecks(unittest.TestCase):
    def test_ticket(self):
        for pattern, subject in [
            (r"BUG-[0-9]+", "🔧 BUG-42"),
            (rb"BUG-[0-9]+", b"\xff BUG-42"),
        ]:
            ticket = re.compile(pattern)
            m = ticket.search(subject)
            self.assertIs(m.re, ticket)
            self.assertIs(m.string, subject)
            self.assertEqual(m.span(), (2, 8))
            self.assertEqual(m.group(), subject[2:8])
            self.assertIsNone(ticket.match(subject))
            self.assertIsNone(ticket.search(subject, 2, 6))
            self.assertEqual(ticket.fullmatch(subject, 2, 7).span(), (2, 7))
        self.assertEqual(re.search(r"aba[0-9]+", "ababa42").span(), (2, 7))

    def test_classes_and_dot(self):
        for pattern, subject in [
            (r"[\U0001F527-\U0001F529].", "🔧\ud800"),
            (rb"[\x80-\xff].", b"\xff\0"),
            (r"[^\dA-Z]+", "a_"),
            (r"[\w-]+\s\D", "a_3-\x1c!"),
            (rb"[\w-]+\s\D", b"a_3-\v\xff"),
            (r"(?a:\W\S\D)", "é\x1c٣"),
            (rb"\W\S\D", b"\xff\x1c\x80"),
            (r"(?s:.)(?-s:.)", "\n\r"),
        ]:
            with self.subTest(pattern=pattern, subject=subject):
                self.assertEqual(
                    re.fullmatch(pattern, subject).span(), (0, len(subject))
                )
        self.assertIsNone(re.search(r"[^\dA-Z]+", "7Z"))
        self.assertIsNone(re.fullmatch(r"(?s:.)(?-s:.)", "\n\n"))
        self.assertIsNone(re.match(rb"\s", b"\x1c"))

    def test_unicode_categories(self):
        # Only the unit inspected by a category needs classification.
        self.assertEqual(re.fullmatch(r"é\d", "é3").span(), (0, 2))
        self.assertEqual(re.compile(r"\d").search("é3", 1).span(), (1, 2))
        self.assertEqual(re.fullmatch(r"[\wé]", "é").span(), (0, 1))
        # ASCII mode is explicit. Default categories need Unicode data here.
        for category, unit in [(r"\w", "é"), (r"\d", "٣"), (r"\s", "\u00a0")]:
            with self.subTest(category=category):
                self.assertIsNone(re.fullmatch(f"(?a:{category})", unit))
                p = re.compile(category)
                if re.__name__ == "recurs":
                    with self.assertRaises(re.UnsupportedFeature):
                        p.fullmatch(unit)
                else:
                    self.assertEqual(p.fullmatch(unit).span(), (0, 1))

    def test_branch_order_and_window(self):
        for source, subject in [(r"(a|ab)", "xab!"), (rb"(a|ab)", b"xab!")]:
            p = re.compile(source)
            ops = [p.search, p.match]
            if sys.version_info >= (3, 15):
                ops.append(p.prefixmatch)
            for op in ops:
                self.assertEqual(op(subject, 1, 3).regs, ((1, 2), (1, 2)))
            m = p.fullmatch(subject, 1, 3)
            self.assertEqual((m.pos, m.endpos), (1, 3))
            self.assertEqual(m.regs, ((1, 3), (1, 3)))
            self.assertIsNone(p.fullmatch(subject, 1, 4))
        self.assertEqual(re.fullmatch("a.*?b", "abb").span(), (0, 3))

    def test_reversed_repeat_window(self):
        # A single-unit repeat checks the remaining width even with minimum zero.
        for source, expected in [
            ("a*", None),
            (".*?", None),
            ("[ab]?", None),
            ("(?:a|b)*", None),
            ("(a)*", ((2, 2), (-1, -1))),
            ("(?:ab)*", ((2, 2),)),
            ("a*|()", ((2, 2), (2, 2))),
        ]:
            for pattern, subject in [(source, "ab"), (source.encode(), b"ab")]:
                with self.subTest(pattern=pattern):
                    p = re.compile(pattern)
                    m = p.match(subject, 2, 1)
                    self.assertEqual(m and m.regs, expected)
                    self.assertIsNone(p.search(subject, 2, 1))
                    self.assertIsNone(p.fullmatch(subject, 2, 1))

    def test_capture_rollback(self):
        # Failure at a suffix, at Accept, and at an earlier search candidate.
        for m, span in (
            (re.fullmatch(r"(?:(a)b|a)c", "ac"), (0, 2)),
            (re.fullmatch(r"(a)|ab", "ab"), (0, 2)),
            (re.search(r"(a)c|b", "ab"), (1, 2)),
        ):
            self.assertEqual(m.span(), span)
            self.assertEqual(m.groups(), (None,))
            self.assertEqual(m.span(1), (-1, -1))
            self.assertEqual((m.lastindex, m.lastgroup), (None, None))
        m = re.fullmatch(r"(?P<keep>a)(?P<drop>b)?b", "ab")
        self.assertEqual(m.groups(), ("a", None))
        self.assertEqual((m.lastindex, m.lastgroup), (1, "keep"))

    def test_group_access(self):
        source = r"(?P<outer>(a)(b))(?P<tail>c)?"
        for pattern, subject in [(source, "ab"), (source.encode(), b"ab")]:
            m = re.match(pattern, subject)
            self.assertEqual((m.lastindex, m.lastgroup), (1, "outer"))
            self.assertEqual(
                m.group("outer", 2, 2, 4), (subject, subject[:1], subject[:1], None)
            )
            self.assertEqual(m["outer"], m[0])
            self.assertIsNone(m["tail"])
            self.assertEqual(m.regs, ((0, 2), (0, 2), (0, 1), (1, 2), (-1, -1)))
            self.assertEqual((m.start("tail"), m.end(4)), (-1, -1))
            default = object()
            self.assertIs(m.groups(default)[3], default)
            self.assertEqual(m.groupdict(default), {"outer": subject, "tail": default})
            with self.assertRaises(IndexError):
                m.group(1, "missing")
        m = re.fullmatch(r"(?P<empty>)(?P<absent>x)?", "")
        self.assertEqual(m.regs, ((0, 0), (0, 0), (-1, -1)))
        self.assertEqual(m.groups("missing"), ("", "missing"))
        self.assertEqual(m.groupdict(), {"empty": "", "absent": None})

    def test_buffer_captures(self):
        subject = bytearray(b"xyz")
        m = re.search(rb"(?P<pair>yz)", subject)
        subject[1:] = b"p"
        self.assertEqual(m.span("pair"), (1, 3))
        self.assertIsInstance(m[1], bytes)
        self.assertEqual(m[1], b"p")

    def test_repeated_captures(self):
        # Compare spans too. Equal substrings may come from different iterations.
        for source, text, spans in [
            (r"(a{1,3})(a+)", "aaaa", ((0, 3), (3, 4))),
            (r"(a{1,3}?)(a+)", "aaaa", ((0, 1), (1, 4))),
            (r"((a|ab){1,2}){2}c", "abac", ((2, 3), (2, 3))),
            (r"((a)|b)*", "ab", ((1, 2), (0, 1))),
            (r"(a(b)?)+b", "abab", ((2, 3), (1, 2))),
            (r"(ab?)*?b", "ab", ((0, 1),)),
            (r"(?:a*?(xx)??z)*", "axxzaz", ((1, 3),)),
            (r"(a){0}", "", ((-1, -1),)),
            (r"((a)?){2,}", "a", ((1, 1), (0, 1))),
            # A mandatory empty iteration must not block the first optional one.
            (r"(|a){1,2}", "a", ((0, 1),)),
            (r"(|a)*", "a", ((1, 1),)),
            (r"(|a)*?", "a", ((0, 1),)),
        ]:
            for pattern, subject in [(source, text), (source.encode(), text.encode())]:
                with self.subTest(pattern=pattern):
                    m = re.fullmatch(pattern, subject)
                    self.assertEqual(m.regs, ((0, len(subject)), *spans))
        for mode in ("", "?"):
            self.assertIsNone(re.match(r"(?:a?){2,}" + mode + "y", "z"))

    def test_repeat_limits(self):
        self.assertEqual(re.match("a{0,4294967294}", "").span(), (0, 0))
        subject = "a" * 65536
        for count in (65535, 65536):
            m = re.match(f"(a){{{count}}}", subject)
            self.assertEqual(m.regs, ((0, count), (count - 1, count)))

    def test_execution_boundary(self):
        for source in (
            r"a|(?=b)",
            r"a|(b)\1",
            r"a|(b)(?(1)c)",
            r"a|(?>b)",
            r"a|b++",
        ):
            self.assertEqual(re.search(source, "a").span(), (0, 1))
            self.assertIsNone(re.search(source, ""))
        # All patterns compile. The preview must check even the unused branch.
        for source in (
            rb"a|(?L:\w)",
            rb"a|(?L:[\w])",
            r"a|(?i:b)",
            r"a|\b",
        ):
            p = re.compile(source)
            for subject in (b"", b"a") if isinstance(source, bytes) else ("", "a"):
                with self.subTest(source=source, subject=subject):
                    if re.__name__ == "recurs":
                        with self.assertRaises(re.UnsupportedFeature):
                            p.search(subject)
                    else:
                        self.assertEqual(bool(p.search(subject)), bool(subject))


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])
