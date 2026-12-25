"""Rust regex compiler and backtracking matcher preview."""

import operator
import sys
import warnings
from collections import OrderedDict
from enum import IntFlag

from . import _native
from ._native import __version__ as __version__

UnsupportedFeature = _native.UnsupportedFeature


def _pending(*args, **kwargs):
    raise UnsupportedFeature("operation unavailable in recurs 0.5")


# Keep secondary Python operations on the native types so the hot
# match calls and result construction need no Python wrapper object.
class _PatternMethods:
    __reduce_ex__ = _pending
    findall = finditer = split = sub = subn = scanner = _pending

    def __repr__(self):
        bits = self.flags & 0xFFFFFFFF
        if isinstance(self.pattern, str):
            bits &= ~int(RegexFlag.UNICODE)
        parts = []
        for name in (
            "TEMPLATE",
            "IGNORECASE",
            "LOCALE",
            "MULTILINE",
            "DOTALL",
            "UNICODE",
            "VERBOSE",
            "DEBUG",
            "ASCII",
        ):
            flag = _flags.get(name, 0)
            if bits & flag:
                parts.append("re." + name)
                bits &= ~flag
        if bits:
            parts.append(hex(bits))
        suffix = ", " + "|".join(parts) if parts else ""
        return f"re.compile({repr(self.pattern)[:200]}{suffix})"

    def __eq__(self, other):
        if not isinstance(other, Pattern):
            return NotImplemented
        return self.flags == other.flags and self.pattern == other.pattern

    def __hash__(self):
        return hash((self.pattern, self.flags))

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        return self

    def _buffer(self, string):
        try:
            buffer = memoryview(string)
        except TypeError:
            raise TypeError(
                f"expected string or bytes-like object, got '{type(string).__name__}'"
            ) from None
        with buffer:
            if not isinstance(self.pattern, bytes):
                raise TypeError("cannot use a string pattern on a bytes-like object")
            if not buffer.c_contiguous:
                raise TypeError("expected contiguous buffer")
            return buffer.tobytes()


Pattern = _native.Pattern
for _key in (
    "__reduce_ex__",
    "__copy__",
    "__deepcopy__",
    "__repr__",
    "__eq__",
    "__hash__",
    "findall",
    "finditer",
    "split",
    "sub",
    "subn",
    "scanner",
    "_buffer",
):
    setattr(Pattern, _key, vars(_PatternMethods)[_key])
if sys.version_info >= (3, 15):
    Pattern.prefixmatch = Pattern.match


class _MatchMethods:
    expand = _pending

    def __repr__(self):
        return f"<recurs.Match object; span={self.span()}, match={repr(self[0])[:50]}>"

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        return self

    @property
    def lastgroup(self):
        if self.lastindex is not None:
            for name, index in self.re.groupindex.items():
                if index == self.lastindex:
                    return name
        return None

    def start(self, group=0, /):
        return self.span(group)[0]

    def end(self, group=0, /):
        return self.span(group)[1]

    def span(self, group=0, /):
        if type(group) is int and group == 0:
            return self._span(0)
        if hasattr(type(group), "__index__"):
            index = operator.index(group)
        elif self.re.groupindex:
            index = self.re.groupindex.get(group, -1)
        else:
            index = -1
        if not 0 <= index <= self.re.groups:
            raise IndexError("no such group")
        return self._span(index)

    def __getitem__(self, group):
        return self._value(self.span(group), None)

    def _value(self, span, default):
        if span[0] == -1:
            return default
        text = self.string
        if type(text) is str or type(text) is bytes:
            return text[span[0] : span[1]]
        bounds = slice(*span)
        if isinstance(self.string, str):
            return str.__getitem__(self.string, bounds)
        if isinstance(self.string, bytes):
            return bytes.__getitem__(self.string, bounds)
        with memoryview(self.string) as view:
            if not view.nbytes:
                return b""
            with view.cast("B") as raw:
                return raw[bounds].tobytes()

    def group(self, *groups):
        if len(groups) <= 1:
            return self[groups[0] if groups else 0]
        return tuple(self[g] for g in groups)

    def groups(self, default=None):
        return tuple(self._value(span, default) for span in self.regs[1:])

    def groupdict(self, default=None):
        return {
            name: self._value(self.regs[index], default)
            for name, index in self.re.groupindex.items()
        }


Match = _native.Match
for _key in (
    "__repr__",
    "__copy__",
    "__deepcopy__",
    "__getitem__",
    "expand",
    "lastgroup",
    "start",
    "end",
    "span",
    "_value",
    "group",
    "groups",
    "groupdict",
):
    setattr(Match, _key, vars(_MatchMethods)[_key])


class Scanner:
    __new__ = _pending


class error(Exception):
    def __init__(self, msg, pattern=None, pos=None):
        self.msg, self.pattern, self.pos = msg, pattern, pos
        self.lineno = self.colno = None
        if pattern is not None and pos is not None:
            newline = b"\n" if isinstance(pattern, bytes) else "\n"
            self.lineno = pattern.count(newline, 0, pos) + 1
            self.colno = pos - pattern.rfind(newline, 0, pos)
            msg += f" at position {pos}"
            if newline in pattern:
                msg += f" (line {self.lineno}, column {self.colno})"
        super().__init__(msg)


if sys.version_info >= (3, 13):
    error.__name__ = error.__qualname__ = "PatternError"
    PatternError = error


_CACHE_SIZE = 512
_cache = OrderedDict()


def _compile(pattern, flags):
    """Every public caller must call this directly so warnings name the user's line."""
    key = None
    if (
        (type(pattern) is str or type(pattern) is bytes)
        and type(flags) is int
        and flags == 0
    ):
        key = (type(pattern), pattern, sys.get_int_max_str_digits())
        item = _cache.get(key)
        if item is not None:
            try:
                _cache.move_to_end(key)
            except KeyError:
                pass  # A signal handler or another thread purged the cache.
            return item
    if isinstance(pattern, Pattern):
        if flags:
            raise ValueError("cannot process flags argument with a compiled pattern")
        return pattern
    host = sys.modules.get("re")
    if isinstance(pattern, getattr(host, "Pattern", ())):
        if flags:
            raise ValueError("cannot process flags argument with a compiled pattern")
        pattern, flags = pattern.pattern, pattern.flags
    binary = isinstance(pattern, bytes)
    if not binary and not isinstance(pattern, str):
        raise TypeError("first argument must be string or compiled pattern")
    if sys.version_info < (3, 13) and flags & RegexFlag.TEMPLATE:
        warnings.warn(
            "The re.TEMPLATE/re.T flag is deprecated as it is an undocumented "
            "flag without an obvious purpose. Don't use it.",
            DeprecationWarning,
        )
    data = pattern if binary else str.encode(pattern, "utf-32-le", "surrogatepass")
    # CPython parses with the low bits before converting flags to a signed C int.
    notices, failure, program = _native.compile(
        data, binary, flags & 0xFFFFFFFF, sys.get_int_max_str_digits(), pattern
    )
    for message, position, deprecated in notices:
        warnings.warn(
            f"{message} at position {position}",
            DeprecationWarning if deprecated else FutureWarning,
            stacklevel=3,
        )
    if failure is not None:
        kind, message, pos, codepoints = failure
        if codepoints is not None:
            message = "".join(map(chr, codepoints))
        if kind == "syntax":
            raise error(message, pattern if pos is not None else None, pos)
        raise {
            "overflow": OverflowError,
            "value": ValueError,
            "recursion": RecursionError,
            "unsupported": UnsupportedFeature,
        }[kind](message)
    if not -(1 << 31) <= flags < (1 << 31):
        raise OverflowError("Python int too large to convert to C int")
    if flags & RegexFlag.DEBUG:
        raise UnsupportedFeature("DEBUG output is unavailable")
    result = program
    if key is not None and not notices:
        _cache[key] = result
        if len(_cache) > _CACHE_SIZE:
            try:
                _cache.popitem(last=False)
            except KeyError:
                pass  # Concurrent purge.
    return result


def compile(pattern, flags=0):
    """Compile in Rust and retain the original pattern."""
    return _compile(pattern, flags)


def search(pattern, string, flags=0):
    return _compile(pattern, flags).search(string)


def match(pattern, string, flags=0):
    return _compile(pattern, flags).match(string)


def fullmatch(pattern, string, flags=0):
    return _compile(pattern, flags).fullmatch(string)


_flags = {
    "NOFLAG": 0,
    "I": 2,
    "IGNORECASE": 2,
    "L": 4,
    "LOCALE": 4,
    "M": 8,
    "MULTILINE": 8,
    "S": 16,
    "DOTALL": 16,
    "U": 32,
    "UNICODE": 32,
    "X": 64,
    "VERBOSE": 64,
    "DEBUG": 128,
    "A": 256,
    "ASCII": 256,
}
if sys.version_info < (3, 13):
    _flags.update(T=1, TEMPLATE=1)
    template = _pending
RegexFlag = IntFlag("RegexFlag", _flags)
globals().update(RegexFlag.__members__)
findall = finditer = _pending
split = sub = subn = escape = _pending
if sys.version_info >= (3, 15):
    prefixmatch = match


def purge():
    _cache.clear()
