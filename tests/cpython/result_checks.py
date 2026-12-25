"""Compare recurs’ captures and accessors with the host interpreter."""

import gc
import inspect
import itertools
import re
import signal
import sys
import weakref

import recurs

for name in ("span", "start", "end"):
    assert (
        inspect.signature(getattr(recurs.Match, name)).parameters["group"].default == 0
    )

count = 0


def compare(a, b, where):
    global count
    assert a == b, (where, a, b)
    count += 1


class Index:
    def __index__(self):
        return 1


class Bad:
    def __index__(self):
        raise ValueError("bad index")


class Text(str):
    def __getitem__(self, i):
        raise TypeError("overridden")


class Data(bytes):
    def __getitem__(self, i):
        raise TypeError("overridden")


def outcome(fn, *args):
    try:
        r = fn(*args)
        return type(r), r
    except (TypeError, ValueError, IndexError, OverflowError) as exc:
        return type(exc), str(exc)


def result(m):
    if m is None:
        return None
    return m.regs, m.groups(), m.groupdict(), m.lastindex, m.lastgroup, m.pos, m.endpos


# Exercise the native descriptors directly, including reentrant argument conversion.
ticket = recurs.fullmatch(r"(?P<tag>BUG)-(42)(x)?", "BUG-42")
marker = object()
assert ticket.groups(default=marker) == ticket.groups(marker) == ("BUG", "42", marker)
empty_kwargs = {}
assert ticket.groups(**empty_kwargs) == ("BUG", "42", None)
assert ticket.span() is not ticket.span()
assert str(inspect.signature(ticket.groups)) == "(default=None)"


class Reentrant:
    def __index__(self):
        assert ticket.end("tag") == 3 and ticket.span(3) == (-1, -1)
        return 2


class BrokenKey:
    def __hash__(self):
        raise ValueError("hash error")


for name in ("group", "start", "end", "span", "__getitem__"):
    method = getattr(ticket, name)
    assert method(Reentrant()) == method(2)
    assert outcome(method, BrokenKey()) == (ValueError, "hash error")
    assert outcome(method, None)[0] is IndexError
    assert outcome(getattr(recurs.Match, name), object(), 1)[0] is TypeError
assert ticket.group(1, Reentrant(), "tag", 3) == ("BUG", "42", "BUG", None)
for invalid in (
    lambda: ticket.groups(1, 2),
    lambda: ticket.groups(None, default=marker),
    lambda: ticket.groups(other=marker),
    lambda: recurs.Match.groups(object()),
    lambda: ticket.start(1, 2),
    lambda: ticket.end(group=1),
    lambda: ticket.span(other=1),
    lambda: ticket.group(group=1),
):
    assert outcome(invalid)[0] is TypeError


for s in [
    "ab",
    Text("ab"),
    "🔧λ",
    "\ud800é",
    Data(b"ab"),
    b"ab",
    bytearray(b"ab"),
    memoryview(b"ab"),
]:
    for pat in [r"(?P<z>(.))(?P<a>.)(?P<missing>x)?", r"(.)(.)()"]:
        p = pat if isinstance(s, str) else pat.encode()
        x, y = (mod.fullmatch(p, s) for mod in (re, recurs))
        compare(result(x), result(y), p)
        assert y.regs is y.regs
        assert list(x.groupdict()) == list(y.groupdict())
        for key in [
            0,
            1,
            2,
            3,
            4,
            False,
            True,
            -1,
            1 << 130,
            -(1 << 130),
            None,
            "a",
            "z",
            "bad",
            "missing",
            1.0,
            Index(),
            Bad(),
            {},
            [],
            slice(1),
            ("z",),
        ]:
            for method in ["group", "start", "end", "span", "__getitem__"]:
                compare(
                    outcome(getattr(x, method), key),
                    outcome(getattr(y, method), key),
                    (p, key, method),
                )
        default = object()
        compare(x.groups(default=default), y.groups(default=default), p)
        compare(x.groupdict(default=default), y.groupdict(default=default), p)
        for keys in [(), (1, 2, 3, 2), (1, 1, "a", 0), ("bad", 1)]:
            compare(outcome(x.group, *keys), outcome(y.group, *keys), keys)

buf = bytearray(b"abcdef")
ms = [m.search(b"(?P<slice>bc)(def)", buf) for m in (re, recurs)]
for value in [b"", b"!", b"bb", b"abcdefg", b"ghi", b"12345678"]:
    buf[:] = value
    compare(*map(result, ms), value)
    compare(ms[0][1], ms[1][1], value)
    compare(ms[0].group(1, 2), ms[1].group(1, 2), value)
    # Neither successful extraction nor a later invalid key may pin the buffer.
    assert outcome(ms[1].group, 1, 9)[0] is IndexError
    buf.append(0)
    buf.pop()


class Mutable(bytearray):
    pass


def cycle():
    subject = Mutable(b"ab")
    subject.match = recurs.match(b"(?P<g>ab)", subject)
    assert subject.match.lastgroup == "g" and subject.match.regs[1] == (0, 2)
    return weakref.ref(subject)


ref = cycle()
gc.collect()
assert ref() is None


def check(p, s, windows):
    host, trial = re.compile(p), recurs.compile(p)
    for left, right in windows:
        for op in ["fullmatch", "match", "search"]:
            x = result(getattr(host, op)(s, left, right))
            y = result(getattr(trial, op)(s, left, right))
            compare(x, y, (p, s[:40], left, right, op))


samples = ["".join(row) for n in range(6) for row in itertools.product("ab", repeat=n)]
for pat in [
    r"(a+)(a+)",
    r"(?P<x>a+)(b)?(?(2)a|b)",
    r"(?:(a+)b|a+)",
    r"((a*)(?(1)b|a))a",
    r"(?=(a+))\1",
    r"(?!(a+)b)a+",
    r"((a+)b?)*c|a+",
    r"(?>((a+)b|a))a",
    r"(a+)\1",
    r"([a-b]+)b\1",
    r"(?<=(a))([ab]+)",
    r"([a-z]+):([0-9]+)",
    r"(a)*+b|a+",
    r"(?:(a)*+b)+",
    r"(?:(a)++b|a+)",
    r"(?P<keep>a)(?P<last>b)?+(?(2)a|b)",
    r"(?:(a){0,2}+b)*",
    r"(?:(a)++|b)++a|a+",
    r"(?:(a)*+b)*+a",
    r"(?:((a)*+)b)?a+",
    r"(.?)(a+)\2",
    r"(?:(a+)|b)*a",
    r"([a-z]+)(a*)b",
    r"((?:a+|a)(b)*)a",
    r"(?:(a+)a)*ab",
    r"((a+)(?(1)b|a))a",
    r"((a+)(?(2)b|a))a",
]:
    for s in samples:
        windows = [(0, len(s)), (1, len(s)), (len(s), 0)]
        check(pat, s, windows)
        check(pat.encode(), s.encode(), windows)

for atom, c in [
    ("a", "a"),
    ("[a-z]", "a"),
    ("[^b]", "a"),
    (".", "a"),
    (r"\w", "a"),
    ("🔧", "🔧"),
    ("[α-ω]", "λ"),
]:
    for opt in ["*+", "++", "?+", "{2,5}+", "{0,0}+", "{3,}+"]:
        for n in [0, 1, 2, 5, 15, 16, 17, 31, 32, 33, 4095, 4096, 4097]:
            s = c * n + "!"
            p = f"(?P<a>{atom}){opt}(!)|(.+)"
            check(p, s, [(0, len(s)), (0, n), (1, n)])
            if c == "a":
                check(p.encode(), s.encode(), [(0, len(s)), (0, n), (1, n)])

# Alternate retained results with short-lived matches across the spare slot limit.
retained = []
for n in [1, 2, 32, 33, 3, 1] * 5:
    pattern = "(a)" * n + "(b)?"
    text = "a" * n
    retained.append(
        (result(re.fullmatch(pattern, text)), recurs.fullmatch(pattern, text))
    )
    assert recurs.fullmatch(pattern, text + "b").group(n + 1) == "b"
for expected, match in retained:
    compare(expected, result(match), match.re.pattern)

for pattern in [
    "ab|ac",
    "(ab|ac)+b",
    "ab|abc",
    "a*?b",
    "a*?a",
    "[a-b]*?c",
    "(a*?)b",
    "(a*?b)(c)?",
]:
    for text in ["", "a", "ab", "ac", "abc", "aab", "abacb", "a" * 4097 + "b"]:
        check(pattern, text, [(0, len(text)), (1, len(text)), (0, len(text) - 1)])


class ChangingHash(str):
    salt = 0

    def __hash__(self):
        return self.salt


source = ChangingHash("abc")
compiled = recurs.compile(source)
for source.salt in (3, 7):
    assert hash(compiled) == hash((source, compiled.flags))
for source in ("a", b"a"):
    first = recurs.compile(source)
    recurs.purge()
    second = recurs.compile(source)
    assert first is not second and first == second and hash(first) == hash(second)
    assert first != recurs.compile(source, recurs.M)


# Re-enter the same pattern while the outer search is interrupted.
pat = recurs.compile(b"^(a|aa)+b")
called = False


def callback(*_):
    global called
    assert pat.fullmatch(b"aab").span(1) == (1, 2)
    called = True
    raise InterruptedError("stop")


if hasattr(signal, "setitimer"):
    signal.signal(signal.SIGALRM, callback)
    signal.setitimer(signal.ITIMER_REAL, 0.01)
    try:
        pat.fullmatch(b"a" * 48)
    except InterruptedError:
        pass
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
    assert called
    assert pat.fullmatch(b"ab").groups() == (b"a",)

print(
    sys.version.split()[0],
    count,
    "comparisons passed",
)
