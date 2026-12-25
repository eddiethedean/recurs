"""Check common deterministic captures and ineligible patterns sharing prefixes."""

import itertools
import re

import recurs

count = 0


def observe(m):
    if m is None:
        return None
    return m.regs, m.lastindex, m.lastgroup, m.groups(), m.groupdict()


def check(pattern, text):
    global count
    a, b = re.compile(pattern), recurs.compile(pattern)
    for left, right in [(0, len(text)), (1, len(text)), (0, len(text) - 1), (1, 0)]:
        for op in ["match", "fullmatch", "search"]:
            x = observe(getattr(a, op)(text, left, right))
            y = observe(getattr(b, op)(text, left, right))
            assert x == y, (pattern, text, left, right, op, x, y)
            count += 1


for atom, quantifier, suffix in itertools.product(
    ["a", "[ab]", "[a-b]", "[a-z]", "[^b]", ".", r"\w"],
    ["*", "+", "{1,3}", "{0,2}"],
    ["", ":(b+)", "(a)?", "(.+)?", r"\1", "b", "(?P<tail>b)?", "(b)+", "(?=b)"],
):
    p = f"((?P<inner>{atom}{quantifier}))" + suffix
    for t in (
        "",
        "a",
        "b",
        "ab",
        "abc",
        "aaa:b",
        "abab",
        "baaaa",
        "aabbb",
        "a" * 32 + ":bbb",
    ):
        check(p, t)
        check(p.encode(), t.encode())
for c in ("🔧", "λ", "é", "\ud800"):
    for p in (f"({c}+)(a)?", f"({c}+)a(a*)", "((.))", "()()", "()(.)?"):
        for t in (c * 32 + "a", c, c + "aa", c * 17, c + "b"):
            check(p, t)
print(count, "comparisons passed")
