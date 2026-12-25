"""The suite runner supervises these main-thread signal tests in a fresh process."""

import signal
import sys

import recurs

sentinel = RuntimeError("interrupted during matching")


def interrupt(*_):
    raise sentinel


signal.signal(signal.SIGALRM, interrupt)
# Exercise a literal scan and exponential backtracking with captures pending.
for pattern, subject, retry in [
    (b"a" * 4096 + b"b", b"a" * 250_000, b"a" * 4096 + b"b"),
    (b"^(a|aa)+b", b"a" * 48, b"aab"),
    (rb"(?!(a|aa)+b)a+|x", b"a" * 48, b"aa"),
]:
    p = recurs.compile(pattern)
    signal.setitimer(signal.ITIMER_REAL, 0.02)
    try:
        p.search(subject)
    except RuntimeError as exc:
        if exc is not sentinel:
            raise
    else:
        raise AssertionError("VM completed without delivering the pending exception")
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
    assert p.fullmatch(retry).span() == (0, len(retry))

# On Linux, bound just this child's address space after allocating the input.
# A greedy repeat must run out of scratch space with many exits pending.
if sys.platform == "linux":
    import resource
    from pathlib import Path

    p = recurs.compile(b"(a)*")
    subject = b"a" * 1_000_000
    limits = resource.getrlimit(resource.RLIMIT_AS)
    pages = int(Path("/proc/self/statm").read_text().split()[0])
    ceiling = pages * resource.getpagesize() + 32 * 1024 * 1024
    if limits[0] != resource.RLIM_INFINITY:
        ceiling = min(ceiling, limits[0])
    resource.setrlimit(resource.RLIMIT_AS, (ceiling, limits[1]))
    try:
        p.match(subject)
    except MemoryError:
        pass
    else:
        raise AssertionError("expected allocation failure during repeat")
    finally:
        resource.setrlimit(resource.RLIMIT_AS, limits)
    assert p.fullmatch(b"aa").span(1) == (1, 2)
