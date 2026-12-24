"""0.2 compiler preview. Matching is not implemented yet."""

import sys
import warnings
from enum import IntFlag

from . import _native
from ._native import __version__ as __version__


class UnsupportedFeature(NotImplementedError):
    """An operation scheduled for a later milestone."""


def _pending(*args, **kwargs):
    raise UnsupportedFeature("recurs 0.2 does not implement matching")


class Pattern:
    __new__ = _pending


class Match:
    __new__ = _pending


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


def compile(pattern, flags=0):
    """Compile in Rust and deliver diagnostics before the preview boundary."""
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
    notices, failure = _native.compile(
        data, binary, flags & 0xFFFFFFFF, sys.get_int_max_str_digits()
    )
    for message, position, deprecated in notices:
        warnings.warn(
            f"{message} at position {position}",
            DeprecationWarning if deprecated else FutureWarning,
            stacklevel=2,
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
    raise UnsupportedFeature("compiled Pattern objects are planned for recurs 0.3")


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
search = match = fullmatch = findall = finditer = _pending
split = sub = subn = escape = _pending
if sys.version_info >= (3, 15):
    prefixmatch = match


def purge():
    """There are no cached programs in this preview."""
