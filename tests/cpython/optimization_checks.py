"""Differential checks for the scan, repeat and cache paths."""

import gc
import itertools
import re
import sys
import warnings
import weakref

import recurs


def result(m):
    if m is None:
        return None
    return (
        m.regs,
        m.groups(),
        m.groupdict(),
        m.lastindex,
        m.lastgroup,
        m.pos,
        m.endpos,
    )


count = 0


def check(pattern, s, start=0, stop=sys.maxsize, ops=("search", "match", "fullmatch")):
    global count
    a, b = re.compile(pattern), recurs.compile(pattern)
    for op in ops:
        x = result(getattr(a, op)(s, start, stop))
        y = result(getattr(b, op)(s, start, stop))
        assert x == y, (pattern, s[:30], start, stop, op, x, y)
        count += 1


for fill, stem in [
    ("x", "aba"),
    ("é", "àbà"),
    ("中", "λμλ"),
    ("🔧", "🔧a🔧"),
    ("\ud800", "\ud800a\ud800"),
    ("\u6100", "a"),
    ("🔧", "a"),
    ("x", "a" * 65),
]:
    for n in [63, 64, 65, 66, 4093, 4094, 4095, 4096, 4097, 8191, 8192]:
        pattern = stem + r"(?P<id>[0-9]+)(?!x)"
        text = fill * n + stem + stem[1:] + "123" + fill * 97
        for start, stop in [
            (0, len(text)),
            (1, len(text)),
            (0, n),
            (n - 1, n + 5),
            (n + 1, len(text)),
            (n, n - 1),
            (0, n + len(stem) * 2 + 1),
        ]:
            check(pattern, text, start, stop)
            if max(ord(fill), *map(ord, stem)) <= 255:
                check(pattern.encode("latin1"), text.encode("latin1"), start, stop)
for prefix in ["a", "ab", "abab", "BUG-", "bbb", "xyz"]:
    for tail in ["", "b", "(a)?", "[0-9]++", r"(?=(.))\1", r"(?!b)", "(?:(b)|c)+$"]:
        for s in [
            "x" * 195 + prefix + "1",
            prefix * 258 + "7",
            "A" * 4095 + prefix + "3",
            "ab" * 289 + prefix + "b",
        ]:
            check(prefix + tail, s)
            check((prefix + tail).encode(), s.encode())
for atom, quantifier, tail in itertools.product(
    ["a", "[ab]", "[^b]", ".", r"\w"],
    ["+", "*", "?", "{2,5}", "{4}", "++", "*+", "?+", "{2,5}+"],
    ["", "b", "a|ab", "a$"],
):
    for n in [0, 1, 2, 3, 4, 5, 6, 7, 31, 32, 33, 64, 129, 4095, 4096, 4097]:
        for end in ["b", "a", "!"]:
            s = "a" * n + end
            # Keep long misses linear in the input length.
            check(
                atom + quantifier + tail,
                s,
                ops=("match", "fullmatch")
                if n > 64
                else ("match", "fullmatch", "search"),
            )
print(count, "matching results verified")
p = recurs.compile("hot")
assert p is recurs.compile("hot")
recurs.purge()
assert p is not recurs.compile("hot") and p.match("hot")
recurs.purge()
for i in range(512):
    recurs.compile(f"cold{i}")
hot = recurs.compile("cold0")
recurs.compile("overflow")
assert recurs.compile("cold0") is hot
assert (str, "cold1", sys.get_int_max_str_digits()) not in recurs._cache
assert len(recurs._cache) == 512
limit = sys.get_int_max_str_digits()
try:
    sys.set_int_max_str_digits(0 if limit else 640)
    assert recurs.compile("cold0") is not hot
finally:
    sys.set_int_max_str_digits(limit)

match = recurs.search("(?P<first>a)(b)?", "a")
assert match.regs == ((0, 1), (0, 1), (-1, -1))
assert match.regs is match.regs
assert match.re.groupindex == {"first": 1}
with warnings.catch_warnings(record=True) as w:
    warnings.simplefilter("always")
    for i in range(2):
        recurs.compile("[a&&b]")
    assert len(w) == 2
print("cache hit, purge, size bound and warning bypass verified")


class Buffer(bytearray):
    pass


def cycle():
    subject = Buffer(b"abc")
    subject.match = recurs.search(b"a", subject)
    return weakref.ref(subject)


ref = cycle()
gc.collect()
assert ref() is None
