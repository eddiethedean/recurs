"""0.1 infrastructure preview. Matching is not implemented yet."""

import sys
from enum import IntFlag

from ._native import __version__ as __version__


class UnsupportedFeature(NotImplementedError):
    """An operation scheduled for a later milestone."""


def _pending(*args, **kwargs):
    raise UnsupportedFeature("rust_re 0.1 does not implement matching")


class Pattern:
    __new__ = _pending


class Match:
    __new__ = _pending


class Scanner:
    __new__ = _pending


class error(Exception):
    pass


if sys.version_info >= (3, 13):
    PatternError = error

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
compile = search = match = fullmatch = findall = finditer = _pending
split = sub = subn = escape = _pending
if sys.version_info >= (3, 15):
    prefixmatch = match


def purge():
    """There are no cached programs in this preview."""
