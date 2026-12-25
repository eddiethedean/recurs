"""Benchmark installed recurs against the same interpreter's re on macOS/Linux."""

import copy
import csv
import importlib
import json
import platform
import resource
import statistics
import subprocess
import sys
import timeit
import warnings
from typing import NamedTuple


class Case(NamedTuple):
    section: str
    label: str
    pattern: str
    text: str = ""
    op: str = "fullmatch"
    kind: str = "text"
    window: tuple = ()
    hit: bool = True
    size: int = 0
    copies: int = 1
    key: int | str | None = None

    def subject(self):
        if not self.size:
            return self.text * self.copies
        fill = {"text": "x", "utf8": "é", "bytes": "ÿ"}[self.kind]
        width = 2 if self.kind == "utf8" else 1
        return fill * ((self.size - len(self.text)) // width) + self.text


def cases():
    section = "Compilation"
    for name, pattern, op in [
        ("Cold literal", "BUG-", "cold"),
        ("Cold named capture", r"BUG-(?P<id>[0-9]+)", "cold"),
        ("Cold advanced syntax", r"(?<=:)([a-z]++)-\1(?![a-z])", "cold"),
        ("Cold inline flags", r"(?i:bug)-[0-9]+", "cold"),
        ("Repeated pattern", "BUG-[0-9]+", "compile"),
        ("2,048 distinct patterns", "BUG-[0-9]+", "churn"),
        ("Syntax error", "([abc]", "error"),
        ("Ambiguous set warning", "[a&&b]", "warning"),
    ]:
        yield Case(section, name, pattern, op=op)
    section = "Calls and inputs"
    for method in ["search", "match", "fullmatch", "prefixmatch"]:
        if method == "prefixmatch" and sys.version_info < (3, 15):
            continue
        for prefix in ["", "module."]:
            yield Case(
                section, prefix + method, "BUG-[0-9]+", "BUG-42", prefix + method
            )
    for kind in ["bytes", "bytearray", "memoryview"]:
        yield Case(section, kind, "BUG-[0-9]+", "BUG-42", kind=kind)
    yield Case(section, "Bounded window", "BUG-[0-9]+", "xxBUG-42!", window=(2, 8))
    yield Case(section, "Unicode literal", "🔧é", "🔧é")
    yield Case(section, "ASCII mode on Unicode", r"(?a:\W+)", "é🔧")
    if sys.version_info >= (3, 14):
        yield Case(section, "Strict end anchor", r"abc\z", "abc")
    yield Case(section, "Unicode range", "[α-ω]+", "αβγ")
    yield Case(section, "High byte range", r"[\x80-\xff]+", "ÿþ", kind="bytes")
    yield Case(section, "Lookbehind before pos", r"(?<=:)a", ":a!", window=(1, 2))
    yield Case(section, "Zero-width search", "(?=a)", "ba", "search")
    for section, rows in [
        (
            "Atoms and flags",
            [
                ("Literal and escapes", r"a\.\x62\143", "a.bc"),
                ("Dot", "a.c", "abc"),
                ("Dot with DOTALL", "(?s:a.c)", "a\nc"),
                ("Positive set and range", "[a-f0-9]+", "a97c4b"),
                ("Negated set", "[^,]+", "abcdef"),
                ("Categories", r"\w+\s\d+", "abc_ 123"),
                ("Complement categories", r"\W\D\S", "!a5"),
                ("Start and end", "^abc$", "abc"),
                ("Absolute anchors", r"\Aabc\Z", "abc"),
                ("Multiline search", "(?m)^abc$", "ab\nabc\nx", "search"),
                ("Verbose and scoped flags", "(?x) a (?s:.) (?-x: b)", "a\n b"),
            ],
        ),
        (
            "Branches and repeats",
            [
                ("Ordered alternatives", "abc|abd|abe", "abe"),
                ("Noncapturing group", "(?:ab)+", "ababab"),
                ("Greedy star", "a*b", "aaaaab"),
                ("Greedy plus", "a+b", "aaaaab"),
                ("Optional", "a?b", "b"),
                ("Exact count", "a{5}", "aaaaa"),
                ("Bounded greedy", "a{2,6}a", "aaaaa"),
                ("Lazy star", "a*?b", "aaaaab"),
                ("Bounded lazy", "a{2,6}?b", "aaaaab"),
                ("Empty iteration", "(?:a?)*", "aaa"),
                ("Repeat backtracking", "(ab|a)+b", "aab"),
                ("Ambiguous miss", "^(a|aa)+b", "a" * 12, "fullmatch", False),
            ],
        ),
        (
            "Captures and assertions",
            [
                ("Numbered groups", "([A-Z]+)-([0-9]+)", "BUG-42"),
                ("Named groups", "(?P<tag>[A-Z]+)-(?P<id>[0-9]+)", "BUG-42"),
                ("Nested captures", "((ab)+)(c)?", "abab"),
                ("Positive lookahead", r"(?=(ab))\1", "ab"),
                ("Negative lookahead", "(?!abc)abd", "abd"),
                ("Positive lookbehind", "(?<=BUG-)[0-9]+", "BUG-42", "search"),
                ("Negative lookbehind", "(?<!x)ab", "yab", "search"),
                ("Nested assertions", "(?=(?=ab)a)ab", "ab"),
                ("Capture rollback", "(?:(?=(a))b|a)", "a"),
                ("Rejected assertion", "(?!abc)abc", "abc", "fullmatch", False),
            ],
        ),
        (
            "References and atomicity",
            [
                ("Numbered reference", r"([a-z]+)-\1", "abc-abc"),
                ("Named reference", r"(?P<x>[a-z]+)-(?P=x)", "abc-abc"),
                ("Reference mismatch", r"([a-z]+)-\1", "abc-abd", "fullmatch", False),
                ("Numbered condition", r"(\[)?x(?(1)\])", "[x]"),
                ("Named condition", "(?P<x>a)?(?(x)b|c)", "c"),
                ("Open group retry", "((a|a(?(1)a|b)))", "aa"),
                ("Atomic group", "(?>ab|a)c", "abc"),
                ("Atomic rejection", "(?>a|ab)c", "abc", "fullmatch", False),
                ("Possessive star", "a*+b", "aaaaab"),
                ("Possessive plus", "a++b", "aaaaab"),
                ("Possessive optional", "a?+b", "ab"),
                ("Possessive range", "a{2,5}+b", "aaaaab"),
                ("Possessive fallback", "(a)++b|a+", "a" * 64),
            ],
        ),
    ]:
        for label, pattern, text, *options in rows:
            op = options[0] if options else "fullmatch"
            hit = options[1] if len(options) > 1 else True
            for kind in ["text", "bytes"]:
                yield Case(section, label, pattern, text, op, kind, hit=hit)
    for op in [
        "group",
        "named",
        "getitem",
        "groups",
        "groupdict",
        "start",
        "end",
        "span",
        "regs",
        "lastindex",
        "lastgroup",
        "repr",
        "metadata",
        "match info",
        "pattern repr",
        "copy match",
        "copy pattern",
        "pattern equality",
        "pattern hash",
        "compiled input",
    ]:
        yield Case(
            "Result access", op, r"(?P<tag>[A-Z]+)-(?P<id>\d+)(x)?", "BUG-42", op
        )
    for method in ("start", "end", "span"):
        for key in (0, 1, "id", 3):
            yield Case(
                "Indexed access",
                f"{method}({key!r})",
                r"(?P<tag>[A-Z]+)-(?P<id>\d+)(x)?",
                "BUG-42",
                method,
                key=key,
            )
    for op in ("m[1]", "m['id']"):
        yield Case(
            "Indexed access", op, r"(?P<tag>[A-Z]+)-(?P<id>\d+)(x)?", "BUG-42", op
        )
    yield Case("Review cases", "Greedy retry miss", "((a?)(?(1)b|a))a", "aa", hit=False)
    yield Case(
        "Review cases",
        "5,000 skipped groups",
        "(?:" + "()" * 5000 + "){0}(b)",
        "a",
        "search",
        "bytes",
        hit=False,
        copies=20000,
    )
    for label, pattern in [
        ("Possessive", "a++"),
        ("Possessive with fallback", "a++|b"),
        ("Captured repeat", "(a)++"),
        ("Capture with fallback", "(a)++|b"),
    ]:
        yield Case("Review cases", label, pattern, "a", kind="bytes", copies=1_000_000)
    for size, title in [(32, "32 B"), (4096, "4 KiB"), (1048576, "1 MiB")]:
        for kind in ["text", "utf8", "bytes"]:
            for needle in ["BUG-", "BUG-[0-9]+"]:
                for hit in [True, False]:
                    suffix = ("BUG-" if needle == "BUG-" else "BUG-42") if hit else ""
                    label = ("Literal" if needle == "BUG-" else "Ticket") + (
                        " hit" if hit else " miss"
                    )
                    yield Case(
                        "Search · " + title,
                        label,
                        needle,
                        suffix,
                        "search",
                        kind,
                        hit=hit,
                        size=size,
                    )

    for kind in ["text", "bytes"]:
        for label, pattern, text in [
            ("Literal", "BUG-42", "BUG-42"),
            ("Literal in two captures", "(BUG)-(42)", "BUG-42"),
            ("Two runs", "[A-Z]+-[0-9]+", "BUG-42"),
            ("Single token captured", "([A-Z]+)", "BUG"),
            ("Retry required", "([A-Z]+)([A-Z])", "ABCDE"),
            ("Long run", "([a-z]+):([0-9]+)", "a" * 4096 + ":123"),
            ("Missing delimiter", "([a-z]+):([0-9]+)", "a" * 4096),
            ("Long literal retry", "(a+)ab", "a" * 256 + "b"),
            ("Repeated range capture", "([a-z])++!", "x" * 4096 + "!"),
        ]:
            yield Case(
                "Capture runs",
                label,
                pattern,
                text,
                kind=kind,
                hit=label != "Missing delimiter",
            )
    for kind in ("text", "bytes", "bytearray"):
        for label, op in [
            ("First group", "m[1]"),
            ("By name", 'm.group("id")'),
            ("All groups", "m.groups()"),
            ("Dictionary", "m.groupdict()"),
            ("All spans", "m.regs"),
            ("Span and last name", "(m.span(1),m.lastgroup)"),
        ]:
            yield Case(
                "Match and extract",
                label,
                r"(?P<tag>[A-Z]+)-(?P<id>\d+)(x)?",
                "BUG-42",
                kind=kind,
                op=op,
            )
    for label, p, t, op in [
        ("Wide Unicode", "(🔧+)(λ+)", "🔧🔧λ", "m.groups()"),
        ("Unmatched default", "(a)?(b)", "b", "m.groups('fallback')"),
        ("Multiple keys", "(?P<tag>BUG)-(?P<id>42)", "BUG-42", "m.group(0,1,'id')"),
        (
            "64 names",
            "".join(f"(?P<g{i}>a)" for i in range(64)),
            "a" * 64,
            "m.lastgroup",
        ),
        (
            "64 named groups",
            "".join(f"(?P<g{i}>a)" for i in range(64)),
            "a" * 64,
            "m.groupdict()",
        ),
        ("Named start", "(?P<a>a)(?P<b>b)", "ab", "m.start('b')"),
        ("Numeric end", "(a)(b)", "ab", "m.end(1)"),
    ]:
        yield Case("Extra access", label, p, t, op)


def prepare(engine, case):
    """Return a callable and an optional per-batch setup, both outside timing."""
    m = importlib.import_module(engine)
    op, pattern, text = case.op, case.pattern, case.subject()
    if case.kind in ("bytes", "bytearray", "memoryview"):
        pattern = pattern.encode("latin1")
        text = {"bytes": bytes, "bytearray": bytearray, "memoryview": memoryview}[
            case.kind
        ](text.encode("latin1"))
    if op in ("cold", "churn"):
        count = 128 if op == "cold" else 2048
        patterns = [pattern + f"{n:04d}" for n in range(count)]

        def batch():
            for source in patterns:
                last = m.compile(source)
            return last

        return batch, m.purge if op == "cold" else None, count
    if op == "compile":
        return lambda: m.compile(pattern), None, 1
    if op in ("error", "warning"):

        def diagnose():
            m.purge()
            with warnings.catch_warnings(record=True) as notes:
                warnings.simplefilter("always")
                try:
                    m.compile(pattern)
                except m.error as exc:
                    return exc.msg, exc.pos
                return tuple(str(n.message) for n in notes)

        return diagnose, None, 1
    if op.startswith("module."):
        method = getattr(m, op.split(".")[1])
        return lambda: method(pattern, text), None, 1
    compiled = m.compile(pattern)
    if case.section in ("Match and extract", "Extra access"):
        return extraction(compiled.fullmatch, text, case)
    if case.section == "Indexed access":
        match = compiled.fullmatch(text)
        if op == "m[1]":
            return lambda: match[1], None, 1
        if op == "m['id']":
            return lambda: match["id"], None, 1
        method = getattr(match, op)
        key = case.key
        return lambda: method(key), None, 1
    if case.section == "Result access":
        match = compiled.fullmatch(text)
        if op == "pattern equality":
            m.purge()
            other = m.compile(pattern)
            return lambda: compiled == other, None, 1
        return (
            {
                "group": lambda: match.group(1),
                "named": lambda: match.group("id"),
                "getitem": lambda: match["id"],
                "groups": match.groups,
                "groupdict": match.groupdict,
                "start": match.start,
                "end": match.end,
                "span": match.span,
                "regs": lambda: match.regs,
                "lastindex": lambda: match.lastindex,
                "lastgroup": lambda: match.lastgroup,
                "repr": lambda: repr(match),
                "match info": lambda: (
                    match.string,
                    match.pos,
                    match.endpos,
                    match.re.pattern,
                ),
                "pattern repr": lambda: repr(compiled),
                "copy match": lambda: copy.copy(match) is match,
                "copy pattern": lambda: copy.copy(compiled) is compiled,
                "pattern hash": lambda: hash(compiled),
                "compiled input": lambda: m.compile(compiled) is compiled,
                "metadata": lambda: (
                    compiled.flags,
                    compiled.groups,
                    compiled.groupindex,
                ),
            }[op],
            None,
            1,
        )
    method = getattr(compiled, op)
    if case.window:
        return lambda: method(text, *case.window), None, 1
    return lambda: method(text), None, 1


def extraction(fn, text, c):
    def span_and_last():
        m = fn(text)
        return (m.span(1), m.lastgroup)

    if c.section == "Match and extract":
        call = {
            "First group": lambda: fn(text)[1],
            "By name": lambda: fn(text).group("id"),
            "All groups": lambda: fn(text).groups(),
            "Dictionary": lambda: fn(text).groupdict(),
            "All spans": lambda: fn(text).regs,
            "Span and last name": span_and_last,
        }[c.label]
    else:
        m = fn(text)
        call = {
            "Wide Unicode": lambda: m.groups(),
            "Unmatched default": lambda: m.groups("fallback"),
            "Multiple keys": lambda: m.group(0, 1, "id"),
            "64 names": lambda: m.lastgroup,
            "64 named groups": lambda: m.groupdict(),
            "Named start": lambda: m.start("b"),
            "Numeric end": lambda: m.end(1),
        }[c.label]
    return call, None, 1


def validate(case):
    def outcome(engine):
        fn, _, _ = prepare(engine, case)
        value = fn()
        if case.op in ("cold", "churn", "compile"):
            p = value
            return p.pattern, p.flags, p.groups, dict(p.groupindex)
        if case.op == "pattern hash":
            return isinstance(value, int) and value == fn()
        if case.op == "repr":
            return value.replace("<recurs.Match", "<re.Match")
        if case.section in (
            "Result access",
            "Indexed access",
            "Compilation",
            "Match and extract",
            "Extra access",
        ):
            if value is None or (case.op == "warning" and not value):
                raise ValueError(case.label)
            return value
        if (value is not None) != case.hit:
            raise ValueError((engine, case.label, case.kind, value))
        if value is not None:
            return (
                value.regs,
                value.groups(),
                value.lastindex,
                value.lastgroup,
                value.pos,
                value.endpos,
            )
        return None

    a, b = outcome("re"), outcome("recurs")
    if a != b:
        raise ValueError((case.label, a, b))


def measure(engine, case):
    fn, setup, units = prepare(engine, case)
    timer = timeit.Timer(fn, setup or "pass")
    count = 1
    elapsed = timer.timeit(count)
    if units == 1:
        while elapsed < 0.0004:
            count *= 4
            elapsed = timer.timeit(count)
        count = max(1, round(count * 0.003 / elapsed))
    timer.timeit(count)
    samples = timer.repeat(5, count)
    rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return statistics.median(samples) * 1e9 / (count * units), round(
        rss / 1024 if sys.platform == "darwin" else rss
    )


def report():
    import recurs

    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "python",
            "platform",
            "recurs",
            "section",
            "label",
            "kind",
            "operation",
            "pattern",
            "units",
            "hit",
            "engine",
            "round1_ns",
            "round2_ns",
            "round3_ns",
            "median_ns",
            "range_ns",
            "peak_kib",
        ]
    )
    for i, case in enumerate(cases()):
        validate(case)
        if "--check" in sys.argv:
            continue
        print(i, case.label, case.kind, file=sys.stderr)
        results = {"re": [], "recurs": []}
        for n in range(3):
            for engine in ["re", "recurs"] if (n + i) % 2 == 0 else ["recurs", "re"]:
                cmd = [sys.executable, "-I", __file__, engine, str(i)]
                results[engine].append(
                    json.loads(subprocess.check_output(cmd, timeout=60))
                )
        for engine, rounds in results.items():
            times = [round(t, 2) for t, _ in rounds]
            writer.writerow(
                [
                    platform.python_version(),
                    platform.platform(),
                    recurs.__version__,
                    case.section,
                    case.label,
                    case.kind,
                    case.op,
                    case.pattern,
                    len(case.subject()),
                    case.hit
                    if case.section not in ("Compilation", "Result access")
                    else "",
                    engine,
                    *times,
                    statistics.median(times),
                    round(max(times) - min(times), 2),
                    max(rss for _, rss in rounds),
                ]
            )
        sys.stdout.flush()


if __name__ == "__main__":
    if len(sys.argv) == 3:
        from itertools import islice

        print(
            json.dumps(
                measure(sys.argv[1], next(islice(cases(), int(sys.argv[2]), None)))
            )
        )
    else:
        report()
